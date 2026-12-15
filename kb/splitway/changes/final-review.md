---
title: "Change: what the independent review found (2026-12-15)"
tags: [splitway, change, review]
---

# Change: what the independent review found (2026-12-15)

A reviewer without the history of the work read the whole branch. No critical finding,
2 important and 10 minor. All were fixed or documented:

| Finding | Outcome |
|---|---|
| `config apply` could send all traffic without confirmation | Risks come from the whole configuration |
| A connection that negotiates again became "all traffic" | Fixed; later by identity (ADR-0004) |
| The original of a profile could be lost | Saved first (ADR-0006) |
| "Direct" shown while another VPN carries it | The state `other-vpn`, from the kernel |
| Uninstalling left the extension disabled for a new installation | Both lists of GNOME are cleaned |
| A broken configuration blocked uninstalling | Profiles are given back regardless |
| One write to disk for each DNS answer | Expiry moves in steps of an hour |
| A pasted link with another link in its query | The host before the first `/` counts |
| A restart of the daemon turned on a VPN that was turned off | Remembered for the session |
| A refused attempt changed who began the next connection | Fixed |
| Listed names do not use encrypted DNS of systemd-resolved | Documented as a limit |
| `doctor` ignored VPNs shared by every user | Said in its detail |

Set aside: a stale route set after NetworkManager restarts with the daemon stopped, which
the kernel check repairs within a minute.
