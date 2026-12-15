---
title: "Fix: the menu jumped when a list opened or a VPN changed"
tags: [splitway, fixes, extension]
---

# Fix: the menu jumped when a list opened or a VPN changed

## Problem

Everything under a list moved 6 pixels too far and came back; rows changed height with
their state; switches went back for a moment.

## Cause

- The theme's margin under a submenu is counted twice by the shell's animation.
- The menu shares spare pixels out among its rows, a different one in each frame.
- The switch followed the old state until the answer arrived.

## Change

No margin for submenus in our menu, rows of two lines and fixed height, no vertical
expansion, and switches that hold while there is no answer.

## Tests and proof

The driver compares every frame, not only the first and the last (`_glides`, `_still`,
`_straight`). The first version of the test only looked above the list, and missed what
the user saw below it. A recording of the screen, measured frame by frame, found it.
