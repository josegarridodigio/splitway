---
title: "Change: all traffic through one VPN (2026-12-15)"
tags: [splitway, change, vpn, menu]
---

# Change: all traffic through one VPN (2026-12-15)

Asked by the user, who expected GNOME's switch to send everything. `Traffic` in the
configuration, `SetVpnAllTraffic` on the bus, `splitway vpn traffic`, `vpn_set_traffic` in
MCP, a choice under each VPN's switch and an icon of its own.
Decisions: [[splitway/design/adr/0003-routes-and-all-traffic.md]],
[[splitway/design/adr/0004-who-began-a-connection.md]]. The change takes 0.3 s each way.
