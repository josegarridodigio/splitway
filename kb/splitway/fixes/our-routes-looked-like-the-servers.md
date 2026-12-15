---
title: "Fix: routes were added and removed three times a second"
tags: [splitway, fixes, routes, networkmanager]
---

# Fix: routes were added and removed three times a second

## Problem

On the real network the daemon changed the same routes in a loop.

## Cause

NetworkManager keeps one `Ip4Config` for a VPN and its device, so our own routes came back
among those of the server.

## Change

What we applied is remembered for each device, and what the server pushed is the rest.
Routes that vanish are put back at most once a minute, so as not to fight another
program.

## Tests and proof

`routes_are_applied_once_and_then_left_alone`, `routes_of_the_server_are_never_touched`.
