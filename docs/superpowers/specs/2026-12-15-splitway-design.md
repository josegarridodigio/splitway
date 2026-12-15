# Splitway design

Status: approved on 2026-12-15.

## Intent

A full-tunnel VPN sends all traffic through a slow path, although only a few
destinations need it. On the reference machine the direct line downloads about
ten times faster or more. Splitway is an always-on router with a GNOME top-bar
menu: listed IPs and domains go through a chosen VPN, everything else goes out
directly.

## Goals

- Add and remove IPs, CIDR ranges, domains and wildcards (`*.example.com`)
  from the top bar, effective at once, without reconnecting the VPN.
- Show, for each rule, its addresses and the path it really takes.
- Turn each VPN on and off, choose which connect at login, reconnect them.
- Never ask for an administrator password, including during installation.
- When a VPN drops, its destinations go out directly and a notification says
  so; another says when it is back.

## Non-goals

- A kill switch, or any security guarantee that traffic stays in the VPN.
- Per-application routing, or desktops other than GNOME.
- Creating VPN profiles or editing credentials: the menu opens GNOME Settings.
- WireGuard and Tailscale as rule targets in v1. v1 targets NetworkManager
  `vpn` profiles and is tested with OpenVPN.

## Anti-goals

- A failure of Splitway must not break general DNS or connectivity.
- It must not claim "via VPN" without checking the kernel's route.
- It must not read, store or log VPN secrets.

## Decisions by the product owner

- Rust wherever possible; the whole repository in English; best practices,
  with Sluice as the reference project.
- Direct fallback plus notification when the VPN is down.
- No password at any time. This rules out a root service and system packages.

## Approaches considered

| Approach | Trade-off |
|---|---|
| Extension only | No service, but routing stops with the extension; GJS only |
| Extension + user service (**chosen**) | No password, survives the extension; depends on NetworkManager permissions |
| Extension + root service | Simplest routing and DNS observation; needs a password to install, rejected |

## Evidence from the spike

Run as the normal user on Ubuntu 26.04, GNOME 50, NetworkManager 1.54,
systemd 259, against a live OpenVPN connection. None of it asked for a password.

- `Device.Reapply` on the VPN's externally managed `tun` device adds and
  removes a /32 route in about 40 ms, without dropping the VPN.
- If the applied settings keep `gateway`, Reapply adds a duplicate default
  route at metric 450. Clearing `gateway` and setting `never-default` avoids it.
- Reapply leaves a second copy of the local address, without its peer. It was
  harmless in the spike. The plan must test whether it can be avoided.
- systemd-resolved received a `dns+udp://` server without its port, and a user
  cannot bind port 53, so a plain local DNS listener does not work.
- A NetworkManager `tun` connection owned by the user does work: the process
  attaches to it, reads raw DNS packets and answers. systemd-resolved sent it
  only the configured routing domain; other names were unaffected.

Not yet tested: the user service under systemd, `never-default` on the saved
profile across a reconnect, the `dns-priority` behaviour, suspend and resume, and any VPN besides OpenVPN.

## Architecture

```
GNOME extension (GJS) --session D-Bus--> splitway daemon (Rust, systemd --user)
splitway CLI ---------------------------> |- rules and reconciler
                                          |- NetworkManager client (system D-Bus)
systemd-resolved --listed domains only--> |- DNS responder on the splitway0 tun
```

Cargo workspace, mirroring Sluice:

- `splitway-core`: rule parsing, matching, address lifetimes, desired-state
  computation. Pure, no I/O.
- `splitway-dns`: DNS packets, tun I/O, forwarding.
- `splitway-nm`: NetworkManager over D-Bus, behind a trait so it can be faked.
- `splitway`: the binary, with `daemon`, `status`, `list`, `add`, `remove`,
  `doctor` and `cleanup`.
- `extension/`: menu, preferences and notifications. No routing logic.

`unsafe_code` stays forbidden in our crates.

## Behaviour

### Rules

- A rule is a target plus a VPN profile UUID, and can be disabled.
- `example.com` matches only itself. `*.example.com` matches every subdomain
  at any depth, not the apex. International names are stored as punycode.
- For names, an exact domain beats a wildcard, and a longer wildcard beats a
  shorter one. For addresses, the longest prefix wins, and an address learned
  from a domain counts as a /32. Only equal prefixes for different VPNs are a
  conflict: the earlier rule wins and the other is marked.
- When the winning rule's VPN is down, the destination goes out directly. It
  never moves to another rule's VPN.
- Rejected: default routes, loopback, multicast, and ranges containing the
  local gateway or a VPN server. A domain that resolves to one of those gets no
  route and shows a warning. Overlap with a local subnet warns.

### VPN profiles

- Managing a VPN sets `never-default` for IPv4 and IPv6 on its saved profile.
  The original values are recorded and restored by `cleanup` or when the VPN is
  no longer managed. The user confirms this once, because it reconnects the VPN.
- If enabled, the daemon connects at login and reconnects with backoff (5 s
  doubling to 5 min). Turning a VPN off by hand pauses this until it is turned
  on by hand or the next login.
- A VPN counts as down when NetworkManager says so, or when its health check
  fails. The check sends a DNS query to the VPN's own server every 15 s. Three
  failures in a row withdraw the routes, so destinations go out directly; two
  successes restore them. It applies only once that server has answered in the
  current connection. A VPN without a DNS server relies on NetworkManager alone.
- Missing credentials are requested by GNOME's own agent, not by Splitway.
  After a credentials failure, automatic retries stop.

### Routes

- The daemon owns the full desired set per VPN and reconciles on rule, DNS,
  VPN, network and resume events. It uses the applied connection's version id
  and retries on a mismatch. It never removes a route it did not add.
- Routes pushed by the VPN server are kept and listed read-only in preferences
  as "also routed by this VPN". The reference VPN pushes only a default route.
- At most 1000 addresses per VPN; beyond that, new ones are refused visibly.

### DNS

- All enabled domain rules become routing domains on `splitway0`. A wildcard's
  routing domain also captures its apex, which is forwarded without a route.
- `splitway0` gets a negative `dns-priority`, intended to make NetworkManager
  prefer it over the same domains, or their subdomains, pushed by a VPN. This
  needs a live test; if it fails, the overlap is shown as a warning. The
  reference VPN pushes no domains.
- Names that match a rule go to that VPN's DNS server when it is up, through a
  managed route to that server, with the physical connection's servers as the
  fallback. Captured names that match no rule always use the physical
  connection's servers, like any other unlisted name.
- For a match, the route is installed before the answer is sent. After 500 ms
  the answer is sent anyway and the rule is shown as pending.
- If the VPN has no IPv6, AAAA answers for matches are empty, so that traffic
  does not bypass it. HTTPS/SVCB answers for matches are also empty.
- The responder is UDP only. Address answers are trimmed to fit 1232 bytes.
- Addresses expire at the later of their TTL or 24 hours after last seen, and
  never while a local TCP connection to them is open. Connections inside
  containers are not visible to that check. Exact
  domains are also refreshed every five minutes.
- The unit restarts on failure and removes `splitway0` whenever it stops, so
  listed domains fall back to normal DNS.

### Status and notifications

- Rule states: via VPN, direct (VPN down), pending, conflict, error. "Via VPN"
  requires a kernel route lookup returning that VPN's interface.
- One notification per drop and per recovery, after a 5 s grace period. None
  when the user turned the VPN off or the machine is suspending.

### Interface

```
 Office VPN                     ● Connected   [on]
 -------------------------------------------------
 build.example.com    203.0.113.10        ✓ VPN
 *.example.com        3 addresses         ✓ VPN
 -------------------------------------------------
 + Add domain or IP…
 ⚙ Settings
```

- A top-bar icon with distinct connected, degraded and disconnected states.
- Adding accepts a pasted URL and keeps its host. Removing offers undo.
- Preferences (libadwaita): VPNs, rules, startup, notifications, diagnostics.
- If the daemon is missing, the menu says so and offers to start it.
- English source strings with a Spanish translation. Keyboard accessible.

### Configuration

- `~/.config/splitway/config.toml`, versioned and written atomically, only by
  the daemon. An invalid file is kept and reported, never overwritten.
- Learned addresses and original profile values live under
  `~/.local/state/splitway/`.

## Installation

A user-level script installs the binary, the systemd user unit and the
extension under the home directory. GNOME on Wayland needs one log out and in
to load it. Uninstalling runs `cleanup` first. Release binaries are static musl
builds with checksums.

## Known limits

- Routing is by IP: sites sharing an address with a listed domain also use the
  VPN.
- Applications with their own encrypted DNS bypass the responder: wildcards do
  not see them, and exact domains work only if both resolve to the same address.
- Connections already open when a route changes may have to reconnect.
- Internal hosts reachable, or names resolvable, today only because of the full
  tunnel need a rule.

## Quality

- Sluice's conventions: edition 2024, Clippy pedantic with `-D warnings`,
  rustfmt, `.sluice.toml`, git hooks, Conventional Commits, Keep a Changelog,
  MIT, CI and release workflows. ESLint covers the extension.
- Unit and property tests for rules, matching and DNS parsing; daemon tests
  against a fake NetworkManager on a private bus; an opt-in live test.
- Documentation and fixtures use reserved example names and addresses only.

## Left to the builder

Crate choices, the D-Bus interface's exact shape, file layout, icon drawing and
the order of work, starting with the untested items above. Only GNOME 50 is
declared supported until others are tested.
