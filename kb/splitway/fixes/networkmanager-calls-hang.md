---
title: "Fix: the daemon stopped hearing NetworkManager while a VPN connected"
tags: [splitway, fixes, networkmanager, dbus, 0.1.1]
---

# Fix: the daemon stopped hearing NetworkManager while a VPN connected

## Problem

In 0.1.0 a VPN stayed "connecting" when it was turned on right after being managed, or
right after another VPN. Every call ended in "NetworkManager did not answer in time"
after 10 s, although `nmcli` answered at once and NetworkManager's audit log showed
that the calls never arrived. Rules could be lost and the service ignored SIGTERM until
systemd killed it, 90 s later. About one in two on a machine with 40 network devices;
never seen on the one it was developed on.

## Cause

The engine polled the stream of signals only between its own steps. While it waited for
an answer nobody took the signals. A VPN that connects brings hundreds with many
devices; at 64 zbus stops reading the socket, and the answer is behind them. Its
documentation warns of it. Each call then ran into its limit, one after another, and
the request to stop waited in the same queue.

## Change

- `splitway-nm/src/events.rs`: a task takes every message at once, and another
  translates them ([[splitway/design/adr/0008-signals-have-their-own-task.md]]).
- `daemon/engine.rs`: stopping has its own channel and interrupts pending work.
- `ensure_dns_tun` waits until the new device is listed. Before, the next look found
  none and made it again, up to three times at each start.

## Tests and proof

- `calls_are_answered_while_the_signals_of_a_vpn_pile_up`,
  `a_dns_tun_that_takes_a_moment_is_not_made_again` (`splitway-nm/tests/fake_nm.rs`)
  and `it_stops_at_once_while_networkmanager_does_not_answer`. All failed first.
- On the machine that showed it: 10 of 10 for each sequence, 0.7 s each; with 0.1.0 the
  second one failed the first time. Stopping takes 0.05 s.

Lesson: the simulated NetworkManager was kinder than the real one. It now sends bursts,
delivers late news and takes a moment to list a device.
