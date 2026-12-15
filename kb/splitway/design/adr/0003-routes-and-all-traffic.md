---
title: "ADR-0003: Splitting ranges, and all traffic in two halves"
tags: [splitway, adr, routes]
---

# ADR-0003: Splitting ranges, and all traffic in two halves

Status: accepted (2026-12-15).

## Context

Two VPNs can list overlapping ranges, any of them can be down, and one VPN can be
asked to carry everything without reconnecting.

## Decision

- The narrowest range wins, then the order of the list. If a VPN is down, its
  destinations are cut out of the wider ranges of the healthy ones, so they go out
  directly (`effective` in `splitway-core/src/plan.rs`, with property tests).
- All traffic is `0.0.0.0/1` and `128.0.0.0/1` on the tunnel: they win over the
  default route without touching it. They are added only once the way to the VPN
  server is known, or the tunnel would carry itself.
- The way to the server is NetworkManager's host route. A server in the local
  network has none, so its address is read from the profile.

## Consequences

- At most one VPN carries all traffic, and that includes the destinations of
  another VPN that is down. They are shown as carried by it, never as direct.
- A rule says "via VPN" only if the kernel answers so.
