---
title: "ADR-0002: Listed domains are answered by our own responder"
tags: [splitway, adr, dns]
---

# ADR-0002: Listed domains are answered by our own responder

Status: accepted (2026-12-15).

## Context

Routes are by address and rules are by name, so the daemon has to see every answer
for a listed name before the program that asked for it, or the first connection
goes the wrong way. Port 53 and the system's DNS settings need root.

## Decision

NetworkManager creates `splitway0`, a tun device owned by the user. systemd-resolved
sends it only the listed domains (`~example.com`, or `~.` with all traffic). The
responder behind it (UDP and TCP, through smoltcp) forwards the question, has the
route installed and only then answers, for at most 500 ms.

## Consequences

- Only listed names depend on the daemon. If it dies, `ExecStopPost` removes the
  device and names resolve as usual.
- TCP was added to the plan: trimming answers to fit UDP loses records.
- Names that reach the responder are asked to the servers of the connection or of
  the VPN. A user's encrypted DNS in systemd-resolved is not used for them.
- AAAA answers are empty for a VPN without IPv6, and HTTPS records are too for a
  rule: both would lead around the route.
