---
title: "Fix: a destination added to a long list was not seen"
tags: [splitway, fixes, extension, 0.1.1]
---

# Fix: a destination added to a long list was not seen

## Problem

With five or more rules the new one was hidden under the fade at the bottom.

## Cause

New rows go to the end, and nothing scrolled the list.

## Change

`RuleList.reveal` uses the shell's own `ensureActorVisibleInScrollView` once the row has
its place. A destination that was already listed is shown too.

## Tests and proof

"The new rule in sight" in the driver, which failed first.
