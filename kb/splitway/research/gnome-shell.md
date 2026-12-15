---
title: "Facts: what GNOME Shell 50 really does"
tags: [splitway, research, extension]
---

# Facts: what GNOME Shell 50 really does

- On Wayland a new or changed extension loads only at the next login.
- `gnome-extensions disable` adds the extension to `disabled-extensions`, which wins over
  `enabled-extensions`.
- The animation of a submenu counts its CSS margin twice.
- The shell draws a missing character with a taller font, and the row grows.
- `ensureActorVisibleInScrollView` (`misc/animationUtils.js`) knows about the fade.
- GLib translates an extension only if the shell itself has a catalogue for the language.
- In a machine without a graphics card animations are off unless `--force-animations`.
