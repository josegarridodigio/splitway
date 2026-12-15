---
title: "Fix: the pictures of the menu test were published with 0.1.1"
tags: [splitway, fixes, release, ci]
---

# Fix: the pictures of the menu test were published with 0.1.1

## Problem

The release 0.1.1 has 45 files instead of 5: the pictures and logs of the menu test came
with it, signed like the rest. They hold invented data only, and the packages are right.

## Cause

`assemble` downloaded every artifact of the run. That was right until the menu test
joined the workflow and kept its pictures there. The check counted the lines of
`SHA256SUMS`, which is made from the names it expects, so it could not see the rest. The
rehearsals passed for the same reason.

## Change

Only the artifacts of the packages are downloaded, and `scripts/tests/package.sh` refuses
a directory with anything that is not part of a release.

## Tests and proof

The new check refuses the files that were published as 0.1.1, and accepts them without
the pictures. The rehearsal runs it on every change to this path.
