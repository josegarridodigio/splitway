---
title: "Facts: what NetworkManager really does"
tags: [splitway, research, networkmanager]
---

# Facts: what NetworkManager really does

Observed with 1.54 on Ubuntu 26.04. Each cost a bug or a spike.

- `Device.Reapply` works on the tun of a VPN and changes routes without reconnecting. It
  fails with `VersionIdMismatch` if someone else changed the device: read and try again.
- A VPN and its device share one `Ip4Config`. Our routes come back as if pushed.
- The device of a VPN has its own external connection, `tun0`. Find it by its address.
- NetworkManager pins the VPN server with a host route through the router, in split mode
  too. Not for a server in the local network.
- The active connection is deleted before the signal about its end is read. Its path is
  the identity of that connection.
- Connecting a VPN brings hundreds of signals with many devices.
- A VPN over PPP (L2TP, PPTP, SSTP, Fortinet SSL) has a `ppp` device that stays
  "disconnected", with an empty `IpInterface` and no applied connection, although the VPN
  is activated (`VpnState` 5) and the device holds its address. `Device.Reapply` and
  `GetAppliedConnection` fail with "Device is not activated". Seen with 1.54 on Fedora 43
  and L2TP only: the others are taken to be the same because they run over pppd too.
  OpenConnect's `vpn0` is "connected (externally)" and can be reapplied. Not known: VPNs
  with no device of their own for another reason, such as IPsec.
- A tun created for DNS says "activating" for seconds after it works, and takes some
  milliseconds to be in the list of devices.
- Disconnecting from any desktop menu gives reason 2, "user disconnected".
- polkit answers by session: `GetPermissions` over SSH differs from the daemon's.
- `Update` without secrets keeps the saved ones.
