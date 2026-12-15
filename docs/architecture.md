# Architecture

```
GNOME extension (GJS) ──session bus──► splitway daemon ──system bus──► NetworkManager
splitway command      ──session bus──►   │       │
splitway mcp          ──session bus──►   │       └──netlink, read only──► kernel
                                         │
systemd-resolved ──listed names only──► responder on the splitway0 tun
```

Everything runs as the user. Nothing needs a password, because NetworkManager
lets the user of a desktop session change its own connections.

## Crates

| Crate | Responsibility |
|---|---|
| `splitway-core` | Rules, name matching, address lifetimes and the route plan. No I/O on the network |
| `splitway-nm` | NetworkManager: state, profiles and live routes |
| `splitway-dns` | The DNS responder: raw packets in, answers out |
| `splitway-tailscale` | Tailscale's state, profiles and switches, through its own command |
| `splitway-api` | The JSON types, error codes and D-Bus client that everyone shares |
| `splitway-mcp` | The MCP server, a thin client of the daemon |
| `splitway` | The daemon, the command line and `doctor` |
| `extension/` | The menu and the preferences. They decide nothing |

## The engine

One task owns all the daemon's state, so there are no locks around decisions.
Requests, events and deadlines change what is wanted; `apply` then brings the
system in line with it and publishes what it finds. Anything slow that could
hang, such as Tailscale's command, runs outside.

Every request is planned before it is carried out. A rehearsal stops after the
plan, and so does a risky request that nobody confirmed. This is why the menu,
the command line and MCP cannot disagree.

## Routes

`Device.Reapply` changes the routes of a live tunnel without dropping it. Three
details matter, found in [the validation](validation.md):

- the applied gateway has to go, or NetworkManager makes a second default route;
- a managed profile gets `never-default`, and the original value is kept to be
  restored;
- the daemon remembers which routes are its own and never removes another.

When a VPN is down and another one carries a wider range, the range is split so
that the destination goes out directly. The pieces are narrower than the range
was, so they also leave out every other VPN's routes inside it.

For all traffic the daemon adds two halves of the internet instead of touching
the default route. NetworkManager pins the way to the VPN server with a host
route; without it the halves are not added.

## DNS

systemd-resolved sends the listed domains to `198.18.53.2`, an address behind a
tun device that belongs to the user. Port 53 is privileged, but reading packets
from one's own device is not. A small TCP/IP stack answers there.

For a listed name, the responder asks the VPN's own server, waits for the route
and then answers. If the route takes more than half a second, it answers anyway:
late routing is better than a page that does not load. It gives no IPv6 address
when the VPN has no IPv6, because that traffic would go around it.

If the daemon dies, systemd removes the device and names resolve as usual.

## What is shown

A rule is "through the VPN" only if the kernel, asked over netlink, names the
VPN's interface for every known address. If a route vanishes it is put back, at
most once a minute, so as not to fight another program.
