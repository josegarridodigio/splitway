---
title: "Facts: what the tailscale command really does"
tags: [splitway, research, tailscale]
---

# Facts: what the tailscale command really does

Observed with 1.102.

- `tailscale debug prefs` prints private keys. `tailscale get --json` does not.
- `tailscale up` with any option refuses networks that have their own login server, unless
  every setting is repeated. Without options it works.
- `tailscale switch` ends with status 1 and no message when the new profile is off,
  although it has changed. What counts is the profile it ended on.
- A profile can lead to another one: `tailscale up --login-server=…` on the active account
  changes that profile instead of making a new one, and leaves a mixed leftover.
- Two profiles can share account and tailnet name and be different networks. The
  MagicDNS suffix tells them apart, and is only known for the active one.
- It says "running" at once, and the route to a peer is there about half a second later.
