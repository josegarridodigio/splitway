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
would have refused it anyway. PPTP, SSTP and Fortinet SSL run over pppd too, so they
are taken to be the same; only L2TP was seen. Nothing checked the kind of VPN before managing it.

## Change

- `splitway-nm`: `VpnProfile.routable` is false for the PPP plugins, known from
  `vpn.service-type` before the VPN is ever connected.
- `daemon/commands.rs`: managing one, by `vpn set` or by `config apply`, is refused
  with the new error `Unsupported`, before its profile is touched.
- `Engine::release`: one managed by an earlier version had lost its default route
  already, so leaving it alone would leave it broken. At start it gets its original
  settings back, is no longer managed, and reconnects if it is on. The history says so.
- `VpnState::Activated`: NetworkManager says it is connected, but there is no device to
  use. For a VPN over PPP that is `unsupported`; for any other, still "connecting". While
  it connects or waits for a password it says that, as any VPN does.
- `supported` in the status of each VPN, on or off. The menu offers only those, the
  preferences disable the switch and say why, and `splitway doctor` fails if one that is
  not is still managed, because NetworkManager refused to give its settings back.
- The README and the troubleshooting guide say so. The guide also explains the
  `data-ciphers` change that older OpenVPN servers need, which is what replaced the
  L2TP VPN in the case that found this.

## Tests and proof

- `a_vpn_over_ppp_is_not_routable` (`splitway-nm/tests/fake_nm.rs`),
  `a_vpn_over_ppp_is_never_managed`,
  `a_vpn_over_ppp_managed_by_an_older_version_gets_its_settings_back`,
  `a_vpn_over_ppp_that_is_off_gets_its_settings_back_too`,
  `a_profile_over_ppp_that_was_never_changed_is_not_reconnected` and
  `a_vpn_over_ppp_says_how_far_its_connection_is` (`splitway/tests/daemon.rs`),
  `a_managed_vpn_over_ppp_is_a_problem_even_when_it_is_off` (`splitway/src/doctor.rs`).
- `scripts/test-extension.sh`: the menu and the preferences with one VPN over PPP.
- The way back from an earlier version was tested on the simulated network only.
- Found on Fedora 43, NetworkManager 1.54 and NetworkManager-l2tp 1.52, with an L2TP
  VPN and an OpenConnect one side by side. The OpenVPN profile of the same server was
  then managed with Splitway and worked: listed sites through the VPN, the rest
  direct.
