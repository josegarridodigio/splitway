---
title: "Change: releases that can be rehearsed and traced (2026-12-15)"
tags: [splitway, change, release, ci]
---

# Change: releases that can be rehearsed and traced (2026-12-15)

`scripts/version.sh`, `archive.sh`, `tests/package.sh` and `tests/release.sh`, a new
release workflow and an installer that does nothing if its download is cut short or the
GNOME is not the right one. Decision: [[splitway/design/adr/0010-releases.md]].

Found on the way: the first release could not be cut (its version was already there, and
the changelog had no earlier one to compare with); the archives depended on the
permissions of whoever made them; GitHub's machines add package servers of other vendors,
and one of them stopped a run.
