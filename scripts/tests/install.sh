#!/bin/bash
# Installs, upgrades and uninstalls in an imaginary home, with programs that
# only write down what they were asked.
# shellcheck disable=SC2016 # `expect` evaluates its condition later, on purpose.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
uuid=splitway@josegarridodigio.github.io

fail() {
    echo "FAILED: $*" >&2
    [ -f "$work/output" ] && cat "$work/output" >&2
    exit 1
}
expect() { eval "$2" || fail "$1"; }

mkdir -p "$work/home" "$work/stubs" "$work/release"
for name in systemctl gnome-extensions sudo pkexec su; do
    printf '#!/bin/sh\necho "%s $*" >>"%s/calls"\n' "$name" "$work" >"$work/stubs/$name"
done
# Remembers the settings, as the real one would.
cat >"$work/stubs/gsettings" <<EOF
#!/bin/sh
echo "gsettings \$*" >>"$work/calls"
if [ "\$1" = get ]; then cat "$work/\$3"; else echo "\$4" >"$work/\$3"; fi
EOF
# GNOME keeps a second list for what was disabled, and it wins over the first.
cat >"$work/stubs/gnome-extensions" <<EOF
#!/bin/sh
echo "gnome-extensions \$*" >>"$work/calls"
[ "\$1" != disable ] || echo "['old@example.com', '\$2']" >"$work/disabled-extensions"
EOF
echo 50.1 >"$work/shell"
printf '#!/bin/sh\necho "GNOME Shell $(cat "%s/shell")"\n' "$work" >"$work/stubs/gnome-shell"
chmod +x "$work"/stubs/*
echo "['other@example.com']" >"$work/enabled-extensions"
echo "['old@example.com']" >"$work/disabled-extensions"

# A release whose program only writes down its arguments.
release() {
    printf '#!/bin/sh\necho "splitway $*" >>"%s/calls"\n[ "$1" = --version ] && echo "splitway %s"\n[ ! -f "%s/cleanup-fails" ] || [ "$1" != cleanup ]\n' \
        "$work" "$1" "$work" >"$work/program"
    rm -rf "$work/release"
    local name
    name=splitway-$1-$(uname -m)-unknown-linux-musl
    "$root/scripts/package.sh" "$work/program" "$work/release/$name"
    (cd "$work/release" && tar -czf "$name.tar.gz" "$name" && rm -r "$name" && sha256sum -- *.tar.gz >SHA256SUMS)
}
run() {
    : >"$work/calls"
    env -i PATH="$work/stubs:$PATH" HOME="$work/home" SPLITWAY_BASE_URL="file://$work/release" \
        "$@" >"$work/output" 2>&1
}
home=$work/home
extension=$home/.local/share/gnome-shell/extensions/$uuid

# The shell ignores an extension that is not for its version, and then the test
# of the menu waits for one that never comes.
versions() { grep '"shell-version"' "$1" | tr -d ' ,'; }
expect "the test of the menu for the same GNOME" \
    '[ "$(versions "$root/extension/metadata.json")" = "$(versions "$root/extension/tests/driver/metadata.json")" ]'

release 0.0.1
# Not for this GNOME, or cut short on its way: nothing is touched.
echo 48.3 >"$work/shell"
if run sh "$root/scripts/install.sh"; then fail "installed in a GNOME it is not for"; fi
expect "which GNOME it needs" 'grep -q "for GNOME 49 or 50, and you have GNOME 48" "$work/output"'
echo 50.1 >"$work/shell"
length=$(wc -l <"$root/scripts/install.sh")
for part in 40 80 $((length - 2)); do
    head -n "$part" "$root/scripts/install.sh" >"$work/cut.sh"
    run sh "$work/cut.sh" || true
    expect "nothing done by $part lines of $length" '[ ! -s "$work/calls" ]'
done
expect "nothing installed yet" '[ -z "$(find "$home" -type f)" ]'
run sh "$root/scripts/install.sh" || fail "the installation"
expect "the program" '[ -x "$home/.local/bin/splitway" ]'
expect "the service" '[ -f "$home/.config/systemd/user/splitway.service" ]'
expect "the extension" '[ -f "$extension/extension.js" ]'
expect "the translation" '[ -f "$extension/locale/es/LC_MESSAGES/splitway.mo" ]'
expect "no tests or tools in the extension" '[ ! -e "$extension/tests" ] && [ ! -e "$extension/node_modules" ]'
expect "the service to start" 'grep -q "systemctl --user restart splitway.service" "$work/calls"'
expect "both extensions enabled" '[ "$(cat "$work/enabled-extensions")" = "['"'other@example.com', '$uuid'"']" ]'
expect "to say what comes next" 'grep -q "Log out and in once" "$work/output"'
expect "no password" '! grep -qE "^(sudo|pkexec|su) " "$work/calls"'

# Again, with a newer version and a file that no longer exists in it.
touch "$extension/old.js"
release 0.0.2
run sh "$root/scripts/install.sh" || fail "the upgrade"
expect "the new version" 'grep -qF "Installed: splitway 0.0.2 (before: 0.0.1)" "$work/output"'
expect "the old files gone" '[ ! -e "$extension/old.js" ]'
expect "the extension listed once" '[ "$(grep -o "$uuid" "$work/enabled-extensions" | wc -l)" = 1 ]'
expect "nothing half done" '! find "$home" -name "*.new" | grep -q .'

# A download that is not what it should be.
echo tampered >>"$(echo "$work"/release/*.tar.gz)"
if run sh "$root/scripts/install.sh"; then fail "accepted a wrong checksum"; fi
expect "the reason" 'grep -q "checksum mismatch" "$work/output"'
expect "the installed version untouched" '"$home/.local/bin/splitway" --version | grep -q 0.0.2'

mkdir -p "$home/.config/splitway" "$home/.local/state/splitway"
touch "$home/.config/splitway/config.toml"
uninstall=$home/.local/share/splitway/uninstall.sh
cp "$uninstall" "$work/uninstall.sh"

# If the VPNs cannot be restored, what knows how to do it must stay.
touch "$work/cleanup-fails"
if run sh "$uninstall"; then fail "went on without restoring the VPNs"; fi
expect "everything still there" '[ -x "$home/.local/bin/splitway" ] && [ -d "$extension" ]'
rm "$work/cleanup-fails"

run sh "$uninstall" || fail "the uninstallation"
expect "the service stopped before the cleanup" \
    '[ "$(grep -nE "disable --now|splitway cleanup" "$work/calls" | head -n 1 | grep -c disable)" = 1 ]'
expect "the cleanup" 'grep -q "^splitway cleanup" "$work/calls"'
expect "nothing left in the lists of GNOME" '! grep -q "$uuid" "$work/enabled-extensions" "$work/disabled-extensions"'
expect "the other extensions as they were" \
    'grep -q other@example.com "$work/enabled-extensions" && grep -q old@example.com "$work/disabled-extensions"'
expect "nothing left" '! find "$home/.local/bin" "$home/.config/systemd" "$home/.local/share" -iname "*splitway*" | grep -q .'
expect "the destinations kept" '[ -f "$home/.config/splitway/config.toml" ]'
run sh "$work/uninstall.sh" --purge || fail "a second uninstallation"
expect "the destinations gone" '[ ! -e "$home/.config/splitway" ] && [ ! -e "$home/.local/state/splitway" ]'
expect "no password" '! grep -qE "^(sudo|pkexec|su) " "$work/calls"'

# And back, after someone disabled it by hand.
echo "['$uuid', 'old@example.com']" >"$work/disabled-extensions"
release 0.0.3
run sh "$root/scripts/install.sh" || fail "installing again"
expect "it enabled again" 'grep -q "$uuid" "$work/enabled-extensions" && ! grep -q "$uuid" "$work/disabled-extensions"'
expect "the other one still disabled" '[ "$(cat "$work/disabled-extensions")" = "['"'old@example.com'"']" ]'
echo "passed"
