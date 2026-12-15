---
title: "ADR-0004: Turning a VPN on from GNOME's menu means all traffic"
tags: [splitway, adr, vpn, desktop]
---

# ADR-0004: Turning a VPN on from GNOME's menu means all traffic

Status: accepted (2026-12-15).

## Context

Both switches act on the same profile. A user who turns the VPN on in GNOME's menu
expects what it meant before Splitway: everything through it. Splitway's own
switch, login and reconnection must keep the last choice.

## Decision

- A connection that Splitway did not begin sets that VPN to all traffic, with a
  notice.
- Each connection is known by its identity (the path of NetworkManager's active
  connection). `connect` says which one it began, and the end of a connection says
  which one ended.
- Turned off there, it is off by hand: no notice and no reconnection, until the
  next login. That is remembered across restarts of the daemon in one session.

## Consequences

- Guessing from a sequence of states was tried and failed twice
  ([[splitway/fixes/own-connection-taken-for-anothers.md]]): news of one connection
  arrives while the next is on its way.
