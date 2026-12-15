---
title: "Change: the menu is used in a real GNOME Shell on every change (2026-12-15)"
tags: [splitway, change, extension, ci]
---

# Change: the menu is used in a real GNOME Shell on every change (2026-12-15)

`.github/workflows/menu.yml` runs `scripts/test-extension.sh` on Ubuntu 26.04, in English
and in Spanish, for every change and before every release.

It needed, each learned by a failure:

- `--force-animations`: without a graphics card the shell turns animations off, and they
  are what the test watches.
- Leaving the overview only once the shell has started.
- The shell's language pack. Without it GLib translates nothing of an extension, and the
  "Spanish" run passed in English. Now the test demands the language.
- Waiting for answers, not only for news: on a slow machine they come apart.
- Telling the shell's own errors from ours (`scripts/tests/shell-problems.py`): its dash
  fails with the window of the preferences.
