---
title: "ADR-0008: NetworkManager's signals are always taken at once"
tags: [splitway, adr, networkmanager, dbus]
---

# ADR-0008: NetworkManager's signals are always taken at once

Status: accepted (2026-12-15).

## Context

Signals and answers share one D-Bus connection. zbus queues 64 messages for a
stream and then stops reading the connection, answers included
([[splitway/fixes/networkmanager-calls-hang.md]]).

## Decision

- One task only takes messages and keeps the few that matter. Another finds out
  which VPN each is about. The engine reads the result when it can.
- "Something changed" is merged: one waiting says as much as a hundred.
- Stopping does not queue behind other work. It interrupts it and takes 3 s at
  most.

## Consequences

No code may hold a `MessageStream` that it does not poll all the time.
