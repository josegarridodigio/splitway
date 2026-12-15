---
title: "Fix: a connection of ours was taken for one made in GNOME's menu"
tags: [splitway, fixes, vpn, 0.1.1]
---

# Fix: a connection of ours was taken for one made in GNOME's menu

## Problem

"Only for chosen sites" on a VPN that was on ended, about two times in three, with the VPN
set to all traffic. A variant, found by the review before, happened when a connection
negotiated again.

## Cause

To split a VPN it is disconnected and connected again. The end of the old connection was
heard when the new one was on its way, and the daemon forgot that it had begun the new
one itself.

## Change

Connections have an identity (`ConnectionId`). `Network::connect` returns it,
`Network::status` says which one a state is about and `NmEvent::VpnStopped` which one
ended ([[splitway/design/adr/0004-who-began-a-connection.md]]).

## Tests and proof

`managing_a_connected_vpn_and_turning_it_on_connects_it_once` and
`a_connection_that_negotiates_again_keeps_its_traffic`. On a real network, 10 of 10.

The first explanation, two connections asked for at once, was wrong: its test passed
without any fix. The activity and NetworkManager's log, side by side, showed the real
one.
