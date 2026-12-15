#!/bin/bash
# Installs a real package in an imaginary home and runs the program in it.
#
#   scripts/tests/package.sh <directory>    the files of a release
#   scripts/tests/package.sh vX.Y.Z         a published one, as a user would
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() {
    echo "FAILED: $*" >&2
    exit 1
}

# There is no desktop here: these only have to exist.
mkdir -p "$work/stubs" "$work/home"
for name in systemctl gnome-extensions; do
    printf '#!/bin/sh\n' >"$work/stubs/$name"
done
printf '#!/bin/sh\necho "GNOME Shell 50.1"\n' >"$work/stubs/gnome-shell"
# shellcheck disable=SC2016 # The stub expands it.
printf '#!/bin/sh\n[ "$1" = set ] || echo "@as []"\n' >"$work/stubs/gsettings"
chmod +x "$work"/stubs/*

if [ -d "$1" ]; then
    version=$("$root/scripts/version.sh")
    # Everything in it gets published.
    extra=$(find "$1" -mindepth 1 -maxdepth 1 ! -name SHA256SUMS ! -name install.sh \
        ! -name "splitway-$version-extension.zip" ! -name "splitway-$version-*-linux-musl.tar.gz" -printf '%f ')
    [ -z "$extra" ] || fail "not part of a release: $extra"
    installer=$root/scripts/install.sh
    base="file://$(cd "$1" && pwd)"
else
    version=${1#v}
    installer=$work/install.sh
    base=https://github.com/josegarridodigio/splitway/releases/download/$1
    curl -fsSL -o "$installer" "$base/install.sh"
fi
env -i PATH="$work/stubs:$PATH" HOME="$work/home" SPLITWAY_BASE_URL="$base" sh "$installer"

program=$work/home/.local/bin/splitway
[ "$("$program" --version)" = "splitway $version" ] || fail "the program has another version"
"$program" --json schema | python3 -c 'import json, sys; assert json.load(sys.stdin)["schemas"]' || fail "the program does not run"
if readelf -l "$program" | grep INTERP >/dev/null; then fail "the program needs libraries of the system"; fi
extension=$work/home/.local/share/gnome-shell/extensions/splitway@josegarridodigio.github.io
grep -q "\"version-name\": \"$version\"" "$extension/metadata.json" || fail "the extension has another version"
[ -f "$extension/locale/es/LC_MESSAGES/splitway.mo" ] || fail "the translations are missing"
echo "passed: splitway $version on $(uname -m)"
