---
title: "Fix: a VPN whose server is in the local network never carried everything"
tags: [splitway, fixes, routes, 0.1.1]
---

# Fix: a VPN whose server is in the local network never carried everything

## Problem

All traffic was never applied, and the rules of that VPN stayed "pending" although they
worked.

## Cause

The halves are added only when the way to the server is known, which was read from the
host route that NetworkManager pins. For a server in the local network there is none.
Besides, not knowing it marked every rule of the VPN as not in place.

## Change

`servers_in` (`splitway-nm/src/client.rs`) reads `remote` from the profiles of the
connected VPNs and takes the addresses inside the local networks. The rules no longer
depend on it. A server given by name is still only known by its host route.

## Tests and proof

`physical_is_found_behind_a_full_tunnel` and `the_tunnel_never_carries_itself`. Checked on
a real network, there and back.
