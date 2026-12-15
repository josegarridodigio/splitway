---
title: "Change: the first version (2026-12-15)"
tags: [splitway, change, v1]
---

# Change: the first version (2026-12-15)

Built from [[splitway/plan/v1-plan.md]] in one branch: `splitway-core` (rules and route
planning, no I/O), `splitway-nm`, `splitway-dns`, `splitway-tailscale`, `splitway-api`,
`splitway-mcp` and the binary, the extension and the scripts. `docs/architecture.md`
says how they fit.

Departures from the plan, all in the ADRs: the API crate (0005), TCP in the responder
(0002), failures of a VPN as events instead of states, because NetworkManager deletes
the object, and two-step checks of suspend and lock done once at the end.

Proof on a real network: `docs/validation.md`.
