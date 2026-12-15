---
title: "Fix: a VPN turned off from GNOME's menu was connected again"
tags: [splitway, fixes, vpn]
---

# Fix: a VPN turned off from GNOME's menu was connected again

## Problem

Five seconds after turning it off there, Splitway turned it on again. Only if the VPN was
already up when the daemon started.

## Cause

NetworkManager has deleted the connection by the time the signal about its end is read.
Without having seen it begin, the daemon could not tell which VPN it was, dropped the
news and took the change for a drop to repair.

## Change

The active connections are read when subscribing (`active_ids`), and again when
NetworkManager restarts.

## Tests and proof

`the_end_of_a_vpn_that_was_already_up_is_recognised`. Checked on the real desktop.
