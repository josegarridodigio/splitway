---
title: "Change: GNOME 49 is accepted (2026-12-17)"
tags: [splitway, change, extension, installer]
---

# Change: GNOME 49 is accepted (2026-12-17)

`extension/metadata.json` lists GNOME 49 next to 50, so the installer and the shell accept
the extension there. Before, `scripts/install.sh` refused GNOME 49, and the extension had to
be changed by hand to try it.

The installer's message names every supported version ("for GNOME 49 or 50"), and
`scripts/tests/install.sh` checks it with GNOME 48, which is still refused.

## How it was verified

By hand, on Fedora 43 with GNOME Shell 49, after a new login: the menu, its VPNs and
destinations, and the preferences opened from the menu, with the daemon managing a real
OpenVPN connection. The shell logged no error of the extension.

`scripts/test-extension.sh` passes there too, all three scenarios, on GNOME Shell 49.10 in
a Fedora 43 container. At first none finished in time: the extension that drives the test
declared only GNOME 50 in its own `metadata.json`, so the shell never loaded it and nothing
happened until the time ran out. A version added to `extension/metadata.json` has to be
added to `extension/tests/driver/metadata.json` as well; `scripts/tests/install.sh` checks
that both say the same.

`.github/workflows/menu.yml` runs it on GNOME 49 for every change and before every release,
in English; Ubuntu 26.04 does it on GNOME 50 in both languages.

What GNOME 49 does differently is in [[splitway/research/gnome-shell.md]].
