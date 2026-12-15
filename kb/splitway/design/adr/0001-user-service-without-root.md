---
title: "ADR-0001: A user service that drives NetworkManager, without a password"
tags: [splitway, adr, permissions, networkmanager]
---

# ADR-0001: A user service that drives NetworkManager, without a password

Status: accepted (2026-12-15).

## Context

The product owner requires that nothing ever asks for a password, at install or
at run time. A root service would be simpler, and an extension alone could not
keep routing when the shell restarts.

## Decision

A systemd user service talks to NetworkManager over D-Bus with the permissions of
a desktop user. Routes are changed on the live tunnel with `Device.Reapply`, and
`never-default` is set in the saved profile so that the VPN stops carrying
everything. Nothing is written outside the home directory.

## Consequences

- It only works where polkit grants `network-control` and `settings.modify.own`
  to the active user. `splitway doctor` checks it, by asking the daemon: over SSH
  polkit answers something else.
- NetworkManager's behaviour is part of ours. What was learned about it is in
  [[splitway/research/networkmanager.md]].
