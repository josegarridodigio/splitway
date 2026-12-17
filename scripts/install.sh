#!/bin/sh
# Splitway installer: everything goes under your home directory, and no
# password is needed.
#
#   curl -fsSL https://github.com/josegarridodigio/splitway/releases/latest/download/install.sh | sh
#   scripts/install.sh --from-source     build and install this checkout
#
# Environment:
#   SPLITWAY_VERSION   pin a release tag, e.g. v0.1.0 (default: latest)
#   SPLITWAY_BASE_URL  fetch the release from somewhere else
set -eu

repo="josegarridodigio/splitway"
uuid="splitway@josegarridodigio.github.io"

say() { printf '%s\n' "$*"; }
die() {
    printf 'splitway-install: %s\n' "$*" >&2
    exit 1
}

# All inside a function, so that a download cut short does nothing.
main() {
    [ "$(uname -s)" = "Linux" ] || die "only Linux is supported"
    [ "$(id -u)" -ne 0 ] || die "run it as your own user, not as root"
    [ -n "${HOME:-}" ] || die "HOME is not set"
    command -v systemctl >/dev/null 2>&1 || die "systemd is required"
    command -v gnome-extensions >/dev/null 2>&1 || die "GNOME Shell is required"

    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    config="${XDG_CONFIG_HOME:-$HOME/.config}"
    bin="$HOME/.local/bin"

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT INT TERM

    build() {
        root="$(cd "$(dirname "$0")/.." && pwd)"
        [ -f "$root/Cargo.toml" ] || die "--from-source needs a checkout of the repository"
        command -v cargo >/dev/null 2>&1 || die "a Rust toolchain is required to build"
        command -v msgfmt >/dev/null 2>&1 || die "gettext is required to build"
        say "Building"
        cargo build --release --locked --quiet --manifest-path "$root/Cargo.toml" -p splitway
        target="$(cargo metadata --manifest-path "$root/Cargo.toml" --format-version 1 --no-deps |
            sed 's/.*"target_directory":"\([^"]*\)".*/\1/')"
        package="$tmp/package"
        "$root/scripts/package.sh" "$target/release/splitway" "$package"
    }

    download() {
        case "$(uname -m)" in
        x86_64 | amd64) target="x86_64-unknown-linux-musl" ;;
        aarch64 | arm64) target="aarch64-unknown-linux-musl" ;;
        *) die "unsupported architecture: $(uname -m)" ;;
        esac
        if [ -n "${SPLITWAY_BASE_URL:-}" ]; then
            base="$SPLITWAY_BASE_URL"
        elif [ -n "${SPLITWAY_VERSION:-}" ]; then
            base="https://github.com/$repo/releases/download/$SPLITWAY_VERSION"
        else
            base="https://github.com/$repo/releases/latest/download"
        fi
        if command -v curl >/dev/null 2>&1; then
            fetch() { curl -fsSL -o "$2" "$1"; }
        elif command -v wget >/dev/null 2>&1; then
            fetch() { wget -q -O "$2" "$1"; }
        else
            die "curl or wget is required"
        fi
        command -v sha256sum >/dev/null 2>&1 || die "sha256sum is required to check the download"

        say "Fetching checksums"
        fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "could not download SHA256SUMS (does the release exist?)"
        # Asset names embed the version, so the list tells the name.
        line="$(grep -E "[ *]splitway-[^/]*-$target\\.tar\\.gz\$" "$tmp/SHA256SUMS" | head -n 1 || true)"
        [ -n "$line" ] || die "no asset for $target in SHA256SUMS"
        asset="${line##* }"
        asset="${asset#\*}"
        say "Downloading $asset"
        fetch "$base/$asset" "$tmp/$asset" || die "could not download $asset"
        (cd "$tmp" && printf '%s\n' "$line" | sha256sum -c - >/dev/null 2>&1) || die "checksum mismatch for $asset"
        tar -xzf "$tmp/$asset" -C "$tmp"
        package="$tmp/${asset%.tar.gz}"
    }

    case "${1:-}" in
    --from-source) build ;;
    "") download ;;
    *) die "unknown option: $1" ;;
    esac
    for part in splitway splitway.service uninstall.sh extension/metadata.json; do
        [ -f "$package/$part" ] || die "the package lacks $part"
    done

    # The menu only loads in the versions of GNOME it was made for.
    shell="$(gnome-shell --version 2>/dev/null | sed -n 's/^GNOME Shell \([0-9]*\).*/\1/p')"
    supported="$(sed -n 's/.*"shell-version": *\[\(.*\)\].*/\1/p' "$package/extension/metadata.json" | tr -d '" ')"
    case ",$supported," in
    *",$shell,"*) ;;
    *) [ -z "$shell" ] || die "this release is for GNOME $(echo "$supported" | sed 's/,/ or /g'), and you have GNOME $shell" ;;
    esac
    before=""
    [ ! -x "$bin/splitway" ] || before="$("$bin/splitway" --version 2>/dev/null || true)"

    # Each part is put in place whole, so that an interrupted upgrade leaves the
    # old one working.
    mkdir -p "$bin" "$config/systemd/user" "$data/splitway" "$data/gnome-shell/extensions"
    install -m 755 "$package/splitway" "$bin/splitway.new"
    mv -f "$bin/splitway.new" "$bin/splitway"
    install -m 644 "$package/splitway.service" "$config/systemd/user/splitway.service.new"
    mv -f "$config/systemd/user/splitway.service.new" "$config/systemd/user/splitway.service"
    install -m 755 "$package/uninstall.sh" "$data/splitway/uninstall.sh"
    extension="$data/gnome-shell/extensions/$uuid"
    rm -rf "$extension.new"
    cp -R "$package/extension" "$extension.new"
    rm -rf "$extension"
    mv "$extension.new" "$extension"

    systemctl --user daemon-reload
    systemctl --user --quiet enable splitway.service
    systemctl --user restart splitway.service || die "the service did not start: see journalctl --user -u splitway"

    # Disabling it, as uninstalling does, puts it in a list that wins over the other.
    disabled="$(gsettings get org.gnome.shell disabled-extensions 2>/dev/null || echo unknown)"
    case "$disabled" in
    *"'$uuid'"*)
        gsettings set org.gnome.shell disabled-extensions "$(printf '%s' "$disabled" |
            sed -e "s/'$uuid', //" -e "s/, '$uuid'//" -e "s/'$uuid'//")"
        ;;
    esac

    # GNOME on Wayland learns about new extensions only at login. Until then it can
    # only be told to enable it.
    enabled="$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || echo unknown)"
    case "$enabled" in
    *"'$uuid'"*) ;;
    unknown) say "Enable the extension later with: gnome-extensions enable $uuid" ;;
    "@as []" | "[]") gsettings set org.gnome.shell enabled-extensions "['$uuid']" ;;
    *) gsettings set org.gnome.shell enabled-extensions "${enabled%]}, '$uuid']" ;;
    esac

    say "Installed: $("$bin/splitway" --version)${before:+ (before: ${before#splitway })}"
    say ""
    if [ -n "$before" ]; then
        say "Log out and in once to load the new menu."
    else
        say "Log out and in once to see Splitway in the top bar."
    fi
    [ -n "$before" ] || say "Nothing changes in your network until you choose a VPN there."
    say "To uninstall: $data/splitway/uninstall.sh"
    case ":$PATH:" in
    *":$bin:"*) ;;
    *) say "Note: $bin is not in your PATH, which the splitway command needs." ;;
    esac
}

main "$@"
