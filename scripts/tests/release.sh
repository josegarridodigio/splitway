#!/bin/bash
# Cuts two releases in a copy of the repository.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() {
    echo "FAILED: $*" >&2
    [ -f "$work/output" ] && cat "$work/output" >&2
    exit 1
}

mkdir -p "$work/repo" "$work/stubs"
printf '#!/bin/sh\necho "$*" >>"%s/gates"\n' "$work" >"$work/stubs/sluice"
chmod +x "$work/stubs/sluice"
(cd "$root" && git ls-files -z --cached --others --exclude-standard | tar --null --ignore-failed-read -T - -cf -) | tar -xf - -C "$work/repo"
cd "$work/repo"
export PATH="$work/stubs:$PATH" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.com GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.com
commit() { git add -A && git commit -q -m "$1"; }
release() { scripts/release.sh "$1" >"$work/output" 2>&1; }
git init -q -b main
# From the beginning, whatever has been released since.
sed -i "s|^\[Unreleased\]: .*|[Unreleased]: https://example.com/splitway/commits/main|; /^\[[0-9]/d" CHANGELOG.md
python3 - <<'PYTHON'
import re
text = open("CHANGELOG.md", encoding="utf-8").read()
head = text[: text.index("## [Unreleased]")]
links = text[text.index("\n[Unreleased]: ") :]
open("CHANGELOG.md", "w", encoding="utf-8").write(f"{head}## [Unreleased]\n\n### Added\n\n- The first thing.\n{links}")
PYTHON
commit "start"

first=$(scripts/version.sh)
release "$first" || fail "the first release, of the version there is"
[ "$(git describe --exact-match)" = "v$first" ] || fail "no tag"
[ "$(python3 scripts/changelog-release.py extract "$first")" = "### Added

- The first thing." ] || fail "the notes of the first release"
grep -qF "[$first]: https://example.com/splitway/releases/tag/v$first" CHANGELOG.md || fail "the link of the first release"
grep -q "^run test$" "$work/gates" || fail "released without running the tests"

if release 99.0.0; then fail "released without changes to tell"; fi
[ -z "$(git status --porcelain)" ] || fail "a refused release left changes behind"
sed -i "0,/^### Fixed$/s//### Fixed\n\n- The second thing./" CHANGELOG.md
commit "fix"
release 99.0.0 || fail "the second release"
[ "$(scripts/version.sh v99.0.0)" = 99.0.0 ] || fail "the versions do not agree"
grep -A1 'name = "splitway"' Cargo.lock | grep '"99.0.0"' >/dev/null || fail "Cargo.lock is out of date"
grep -qF "[99.0.0]: https://example.com/splitway/compare/v$first...v99.0.0" CHANGELOG.md || fail "the link of the second release"
[ -z "$(git status --porcelain)" ] || fail "something was left out of the commit"
if scripts/version.sh v1.2.3 2>/dev/null; then fail "accepted the tag of another version"; fi

# The same files from the same commit.
for mask in 022 077; do
    (
        umask "$mask"
        git clone -q . "$work/$mask"
        cd "$work/$mask"
        scripts/archive.sh program /bin/true test-target "$work/made-$mask"
        scripts/archive.sh extension "$work/made-$mask"
    )
    sleep 1
done
diff -r "$work/made-022" "$work/made-077" || fail "the packages depend on when or by whom they are made"
tar -tzf "$work/made-022/splitway-99.0.0-test-target.tar.gz" | grep "^splitway-99.0.0-test-target/splitway$" >/dev/null || fail "the package lacks the program"
echo "passed"
