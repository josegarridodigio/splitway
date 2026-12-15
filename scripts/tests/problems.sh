#!/bin/bash
# Which lines of a log of GNOME Shell count as our problem.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
log=$(mktemp)
trap 'rm -f "$log"' EXIT
fail() {
    echo "FAILED: $*" >&2
    exit 1
}
counts() { printf '%s\n' "$@" >"$log" && ! "$here/shell-problems.py" "$log" >/dev/null; }

shell="_redisplay@resource:///org/gnome/shell/ui/dash.js:791:14"
ours="_update@file:///home/x/extensions/splitway@example.com/lib/menu.js:10:3"
error="(gnome-shell:1): Gjs-CRITICAL **: 16:25:34.022: JS ERROR: TypeError: icon is null"
counts "$error" "$shell" "$ours" "the next line" || fail "missed an error that went through our files"
counts "$error" "$ours" || fail "missed an error that began in our files"
counts "$error" "the next line" || fail "missed an error without frames"
counts "(gnome-shell:1): St-CRITICAL **: something" || fail "missed a critical warning"
counts "Splitway: the daemon speaks another version" || fail "missed what the extension itself says"
counts "x: Object Foo (0x1), has been already disposed, Gjs-CRITICAL: already disposed" || fail "missed the use of something gone"
if counts "$error" "$shell" "$shell" "Splitway test driver says hello"; then fail "blamed us for an error of the shell"; fi
if counts "GNOME Shell-Message: 15:20:25.123: step: picture menu"; then fail "blamed us for nothing"; fi
echo "passed"
