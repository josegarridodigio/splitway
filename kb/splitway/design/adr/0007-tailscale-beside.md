---
title: "ADR-0007: Tailscale is shown and controlled, but is not a destination"
tags: [splitway, adr, tailscale]
---

# ADR-0007: Tailscale is shown and controlled, but is not a destination

Status: accepted (2026-12-15).

## Context

Several profiles have to be supported. Rules that use a Tailscale account were
built, worked on a real network and were removed the same day: Tailscale uses one
account at a time and routes everything that account allows, so a rule suggested a
choice that does not exist.

## Decision

- The menu has its switch and the choice of account, apart from the destinations.
  Without Tailscale nothing about it is shown.
- Adding an address that only Tailscale reaches is refused, saying it is not needed.
- Everything goes through the `tailscale` command, never `debug prefs`, which
  prints private keys.

## Consequences

What the command really does is in [[splitway/research/tailscale-cli.md]].
