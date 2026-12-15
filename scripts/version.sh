#!/bin/sh
# Prints the version of this checkout, after making sure that everything that
# carries one agrees.
#
#   scripts/version.sh            print it
#   scripts/version.sh vX.Y.Z     also fail unless it is the one of this tag
set -eu
cd "$(dirname "$0")/.."

json() { sed -n "s/^ *\"$2\": *\"\([^\"]*\)\".*/\1/p" "$1" | head -n 1; }
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
extension="$(json extension/metadata.json version-name)"
plugin="$(json plugin/.claude-plugin/plugin.json version)"
if [ -z "$version" ] || [ "$extension" != "$version" ] || [ "$plugin" != "$version" ]; then
    echo "version: Cargo.toml has '$version', the extension '$extension' and the plugin '$plugin'" >&2
    exit 1
fi
if [ $# -gt 0 ] && [ "$1" != "v$version" ]; then
    echo "version: the tag is $1, but this is $version" >&2
    exit 1
fi
echo "$version"
