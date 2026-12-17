---
title: "Fix: managing a VPN over PPP took its default route away"
tags: [splitway, fixes, networkmanager, l2tp, ppp]
---

# Fix: managing a VPN over PPP took its default route away

## Problem

An L2TP VPN that carried all traffic was managed. Splitway set `never-default` and
reconnected it, so its default route went away, but no route for the listed
destinations was ever added. A site that only answers from the VPN's address stopped
working, and the VPN looked "connecting" for as long as it was up. Unmanaging it put
everything back.

## Cause

The tunnel of an L2TP VPN is a `ppp` device. NetworkManager reports the VPN as
activated, but leaves that device "disconnected", with an empty `IpInterface` and no
applied connection ([[splitway/research/networkmanager.md]]). `tunnel()` skipped the
device for its empty interface, so the state stayed `Connecting`, and `Device.Reapply`
would have refused it anyway. The same holds for every plugin that runs over pppd:
PPTP, SSTP and Fortinet SSL. Nothing checked the kind of VPN before managing it.

## Change

- `splitway-nm`: `VpnProfile.routable` is false for the PPP plugins, known from
  `vpn.service-type` before the VPN is ever connected.
- `daemon/commands.rs`: managing one, by `vpn set` or by `config apply`, is refused
  with the new error `Unsupported`, before its profile is touched.
- `daemon/engine.rs`: one managed by an earlier version is not prepared at start, so
  it keeps its default route until the user stops managing it.
- `daemon/vpn.rs`: while it is on its health is `unsupported`, in the menu, the
  command line and MCP. `splitway doctor` fails while one is managed.
- The README and the troubleshooting guide say so. The guide also explains the
  `data-ciphers` change that older OpenVPN servers need, which is what replaced the
  L2TP VPN in the case that found this.

## Tests and proof

- `a_vpn_over_ppp_is_not_routable` (`splitway-nm/tests/fake_nm.rs`),
  `a_vpn_over_ppp_is_never_managed` and
  `a_vpn_over_ppp_managed_by_an_older_version_is_left_alone`
  (`splitway/tests/daemon.rs`). The simulated VPN over PPP stays `Connecting` when up,
  as the real one did.
- Found on Fedora 43, NetworkManager 1.54 and NetworkManager-l2tp 1.52, with an L2TP
  VPN and an OpenConnect one side by side. The OpenVPN profile of the same server was
  then managed with Splitway and worked: listed sites through the VPN, the rest
  direct.
