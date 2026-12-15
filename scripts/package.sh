#!/bin/sh
# Gathers in a directory what the installer needs.
#
#   scripts/package.sh <binary> <directory>
set -eu
[ $# -eq 2 ] || {
    echo "usage: $0 <binary> <directory>" >&2
    exit 2
}
root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$2"
install -m 755 "$1" "$2/splitway"
install -m 755 "$root/scripts/uninstall.sh" "$2/uninstall.sh"
install -m 644 "$root/packaging/splitway.service" "$root/README.md" "$root/LICENSE" "$2/"
"$root/scripts/build-extension.sh" "$2/extension"
