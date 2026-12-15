# Validation

Results of the checks made against a real network, on Ubuntu 26.04, GNOME 50,
NetworkManager 1.54, systemd 259 and OpenVPN 2.7. Everything ran as the normal
user and nothing asked for a password.

## Assumptions behind the design (2026-12-15)

| Question | Result |
|---|---|
| Can the saved VPN profile get `never-default` and reconnect unattended? | Yes. The VPN's default route is gone and unlisted traffic goes out directly. |
| Can routes be added and removed on the live VPN device? | Yes, with `Device.Reapply`. With `gateway` removed there are no leftover routes or addresses. |
| Does that work from a `systemd --user` unit? | Yes. |
| Does a negative `dns-priority` win over the same domain and its subdomains on another link? | Yes. NetworkManager withdraws them from the other link. |
| Where is the VPN's DNS server without the default route? | Only in `NameserverData` of the active connection's `Ip4Config`. systemd-resolved no longer lists it for the device. |
| Does the VPN's DNS server answer through a /32 route? | Yes, both with an on-link route and with the peer as next hop. NetworkManager stores the same on-link route for both. |
| Does a listed host use the VPN while the rest does not? | Yes. The listed host was reached from the VPN's address. An unlisted download left through the physical interface at full line speed. |

A route without a next hop is enough on a point-to-point device, so Splitway
uses that form.

## Still to be checked with the finished service

- Suspend and resume.
- Changing routes while the screen is locked.
- The DNS responder on a real tun device, over UDP and TCP.
