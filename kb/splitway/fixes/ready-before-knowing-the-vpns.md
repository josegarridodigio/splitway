---
title: "Fix: a command right after starting answered that there was no such VPN"
tags: [splitway, fixes, service, 0.1.1]
---

# Fix: a command right after starting answered that there was no such VPN

## Problem

`systemctl --user start splitway && splitway vpn on Office` answered `there is no VPN called
"Office"`.

## Cause

The service took its name on the bus, which for systemd means "ready", before its first
look at NetworkManager.

## Change

`Handle::started` waits for that first look, 15 s at most: without NetworkManager it has
to be there to say what is wrong.

## Tests and proof

`it_is_ready_once_it_knows_the_vpns`. On a real machine, 10 starts with a command at once.
