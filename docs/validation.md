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
| Turning the VPN off from GNOME's menu | It stays off. The first try found a bug, now fixed: a VPN that was already up when the daemon started was connected again after 5 s |
| Turning it on from GNOME's menu | It carries all traffic, and a notice says so |
| Locking and unlocking the screen | The VPN and its rules went on working, and the menu came back |
| Going to sleep and waking up | NetworkManager went through the whole cycle and the VPN was back 8 s after waking. The computer itself stayed asleep for only a second, because of its graphics driver |
| Turning Tailscale on with each of two accounts, beside the VPN | Their devices answer and the VPN's rules keep working |
| Sending all traffic through the VPN, and back | 0.3 s each way, without reconnecting. Every site and every name used the VPN meanwhile, and the local network stayed reachable |

It also found more defects that the tests had missed, because the simulated
NetworkManager was kinder than the real one. They are fixed, and the simulation
now behaves the same:

- the VPN and its device share one `Ip4Config`, so the daemon saw its own routes
  as the server's;
- the DNS device's connection says "activating" for seconds after it works.

## Two VPNs, on another machine

Ubuntu 26.04, GNOME 50.1, NetworkManager 1.54, OpenVPN 2.7, 42 network devices, most
of them Docker's, and Tailscale running. Two OpenVPN servers in the local network,
each with its internal network, its DNS and `redirect-gateway`. Ten rounds of each,
with the code of 0.1.1:

| Check | Result |
|---|---|
| Manage a VPN and turn it on at once | 10 of 10, connected in 0.7 s |
| Turn on two VPNs, one right after the other | 10 of 10, each site through its own VPN. With 0.1.0, not connected after 25 s |
| "Only for chosen sites" on a VPN that is on and carries everything | 10 of 10, and only the chosen sites use it |
| All traffic through a VPN whose server is in the local network, and back | Works. With 0.1.0 it never did |
| The VPN's server stops for 40 s | Noticed after 40 s, with a notice. Everything else goes on directly. Back by itself when the server is, with another notice |
| A command right after the service starts | 10 of 10 |
| Stop the service with both connected, and while one connects | 0.05 s. With 0.1.0, up to 90 s and killed |

## Still to be checked

- A suspension of several minutes: on the test machine the graphics driver cut it
  short.
- An AI agent of a user driving the MCP server on a real network.
- Cutting the VPN's traffic without disconnecting it. That needs administrator
  rights on the test machine, so only the simulation covers it.
