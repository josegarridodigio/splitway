#!/bin/bash
# Puts in a directory the extension as it is installed: only what it needs to
# run, with its translations compiled.
#
#   scripts/build-extension.sh <directory>
set -euo pipefail
target=${1:?usage: $0 <directory>}
source=$(cd "$(dirname "$0")/../extension" && pwd)

mkdir -p "$target"
for item in metadata.json extension.js prefs.js stylesheet.css icons lib; do
    cp -R "$source/$item" "$target/"
done
cp "$source/../LICENSE" "$target/"
while read -r language; do
    mkdir -p "$target/locale/$language/LC_MESSAGES"
    msgfmt --output-file="$target/locale/$language/LC_MESSAGES/splitway.mo" "$source/po/$language.po"
done <"$source/po/LINGUAS"
