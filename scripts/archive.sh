#!/bin/bash
# Makes the files of a release. The same commit gives the same bytes, so anyone
# can check them.
#
#   scripts/archive.sh program <binary> <target> <directory>
#   scripts/archive.sh extension <directory>
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
version=$("$root/scripts/version.sh")
date="@${SOURCE_DATE_EPOCH:-$(git -C "$root" log -1 --format=%ct)}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

case "${1:-}:$#" in
program:4)
    name=splitway-$version-$3
    mkdir -p "$4"
    "$root/scripts/package.sh" "$2" "$work/$name"
    tar --sort=name --mtime="$date" --owner=0 --group=0 --numeric-owner --mode=u+rwX,go+rX,go-w \
        -C "$work" -cf - "$name" | gzip -9n >"$4/$name.tar.gz"
    ;;
extension:2)
    mkdir -p "$2"
    out=$(cd "$2" && pwd)/splitway-$version-extension.zip
    "$root/scripts/build-extension.sh" "$work/extension"
    cd "$work/extension"
    # Not those of whoever makes it.
    chmod -R u=rwX,go=rX .
    find . -exec touch -h -d "$date" {} +
    rm -f "$out"
    find . -type f -printf '%P\n' | LC_ALL=C sort | TZ=UTC zip -X -q -@ "$out"
    ;;
*)
    sed -n '2,7s/^# \{0,1\}//p' "$0" >&2
    exit 2
    ;;
esac
