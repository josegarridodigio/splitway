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

## The finished service (2026-12-15)

Installed without a password on the same machine, with two listed sites.

| Check | Result |
|---|---|
| Managing the VPN and connecting it | Healthy in about 5 s |
| A listed site, once a second for a minute | 60 of 60 requests through the VPN, with a single change of routes |
| An unlisted download | Direct, at full line speed |
| A new subdomain of a wildcard | Through the VPN from its first connection |
| Adding and removing a rule | Under 0.2 s |
| `kill -9` on the daemon | The DNS device is back within 3 s; the site kept answering |
| Stopping the service | Names resolve as usual |
| Opening a destination of a Tailscale account while Tailscale is off | It turns on and the first visit works: 0.9 s in all, 0.5 s of them waiting for the route. SSH works too, and the VPN's rules keep working |
| Opening it while another account is in use | A notice with a button. The other account keeps its connections |
| Opening it just after turning Tailscale off | It stays off, and a notice offers to turn it on |
| Sending all traffic through the VPN, and back | 0.3 s each way, without reconnecting. Every site and every name used the VPN meanwhile, and the local network stayed reachable |

It also found two defects that the tests had missed, because the simulated
NetworkManager was kinder than the real one. Both are fixed, and the simulation
now behaves the same:

- the VPN and its device share one `Ip4Config`, so the daemon saw its own routes
  as the server's;
- the DNS device's connection says "activating" for seconds after it works.

## Still to be checked

- The menu in a real session.
- Suspend and resume, and changing routes while the screen is locked.
- Changing the Tailscale profile with the VPN's rules in place.
- Cutting the VPN's traffic without disconnecting it. That needs administrator
  rights on the test machine, so only the simulation covers it.
