---
title: "Facts: what GNOME Shell really does"
tags: [splitway, research, extension]
---

# Facts: what GNOME Shell really does

- On Wayland a new or changed extension loads only at the next login.
- `gnome-extensions disable` adds the extension to `disabled-extensions`, which wins over
  `enabled-extensions`.
- The animation of a submenu counts its CSS margin twice.
- The shell draws a missing character with a taller font, and the row grows.
- `ensureActorVisibleInScrollView` (`misc/animationUtils.js`) knows about the fade.
- GLib translates an extension only if the shell itself has a catalogue for the language.
- In a machine without a graphics card animations are off unless `--force-animations`.
- GJS warns that `Adw.PreferencesWindow::visible-page` falls back to a slow path, in 49 and
  in 50; it is harmless.
- An extension that does not declare the running version is not loaded, and only its state
  in the shell says so.

## GNOME 49

- The window of the preferences, opened from the menu, can appear behind the other windows,
  without the focus.
- If the service of the preferences (`org.gnome.Shell.Extensions`) believes a window is still
  open, the shell refuses to open another with "Already showing a prefs dialog", and the
  menu's button seems to do nothing.
