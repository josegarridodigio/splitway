# Splitway design

Status: approved on 2026-12-15. Amended the same day: Tailscale with several
profiles, full control by AI agents, a choice of traffic for each VPN, and rules that use
Tailscale.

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
- Work beside Tailscale, with any number of profiles, and control it from the
  same menu.
- Let an AI agent do everything the menu does, through a CLI and an MCP server.
- When a VPN drops, its destinations go out directly and a notification says
  so; another says when it is back.

## Non-goals

- A kill switch, or any security guarantee that traffic stays in the VPN.
- Per-application routing, or desktops other than GNOME.
- Creating VPN profiles or editing credentials: the menu opens GNOME Settings.
- WireGuard in v1, which targets NetworkManager `vpn` profiles and is tested with
  OpenVPN.
- Making Tailscale carry what its network does not. It only reaches its own
  devices and what they share.

## Anti-goals

- A failure of Splitway must not break general DNS or connectivity.
- It must not claim "via VPN" without checking the kernel's route.
- It must not read, store or log VPN secrets.

## Decisions by the product owner

- Rust wherever possible; the whole repository in English; best practices,
  with Sluice as the reference project.
- Direct fallback plus notification when the VPN is down.
- Tailscale: coexistence, control, and destinations that use one of its accounts.
  Several profiles must be supported. It turns on by itself when it is off, and
  never replaces an account in use without asking.
- An agent must be able to manage the whole configuration.
- Professional quality over speed of development: no patches and no shortcuts.
  A requirement is never lowered to save work.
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
AI agent --MCP over stdio--> splitway mcp  |- Tailscale through its own CLI
                             (D-Bus client)
```

Cargo workspace, mirroring Sluice:

- `splitway-core`: rule parsing, matching, address lifetimes, desired-state
  computation. Pure, no I/O.
- `splitway-dns`: DNS packets, tun I/O, forwarding.
- `splitway-nm`: NetworkManager over D-Bus, behind a trait so it can be faked.
- `splitway-tailscale`: Tailscale state and control, behind a trait.
- `splitway-mcp`: the MCP server, a thin client of the daemon.
- `splitway`: the binary, with the daemon, the CLI and `mcp`.
- `plugin/`: an agent plugin with the MCP registration and a skill.
- `extension/`: menu, preferences and notifications. No routing logic.

`unsafe_code` stays forbidden in our crates.

## Behaviour

### Rules

- A rule is a target plus a VPN profile UUID or a Tailscale profile ID, and can
  be disabled.
- `example.com` matches only itself. `*.example.com` matches every subdomain
  at any depth, not the apex. International names are stored as punycode.
- For names, an exact domain beats a wildcard, and a longer wildcard beats a
  shorter one. For addresses, the longest prefix wins, and an address learned
  from a domain counts as a /32. Only equal prefixes for different VPNs are a
  conflict: the earlier rule wins and the other is marked.
- When the winning rule's VPN is down, the destination goes out directly. It
  never moves to another rule's VPN: if a healthy VPN carries a wider range that
  covers it, that range is split into the prefixes that leave it out.
- Rejected: default routes, loopback, multicast, and ranges containing the
  local gateway or a VPN server. A domain that resolves to one of those gets no
  route and shows a warning. Overlap with a local subnet warns.

### VPN profiles

- Managing a VPN sets `never-default` for IPv4 and IPv6 on its saved profile.
  The original values are recorded and restored by `cleanup` or when the VPN is
  no longer managed. The user confirms this once, because it reconnects the VPN.
- A managed VPN carries either the chosen destinations or all traffic. The
  choice is made in the menu, takes effect without reconnecting and is
  remembered. At most one VPN carries everything.
- Connecting a managed VPN from the system's own menu means "all traffic",
  because that is what it means without Splitway. The user is told, and the icon
  and the menu show it. Connections that Splitway starts keep the last choice.
- All traffic is two halves, `0.0.0.0/1` and `128.0.0.0/1`, which win over the
  physical default route without touching it. They are not added while the way
  to the VPN server is unknown, or the tunnel would carry itself. All names that
  no other device claims then go to the responder, and from it to the VPN.
- If the VPN stops answering, all traffic goes out directly, like any rule.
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
- The responder speaks UDP and TCP. An answer too large for UDP is marked
  truncated, and the client repeats the query over TCP, as with any DNS server.
  The same applies between the responder and its upstream servers.
- Addresses expire at the later of their TTL or 24 hours after last seen, and
  never while a local TCP connection to them is open. Connections inside
  containers are not visible to that check. Exact
  domains are also refreshed every five minutes.
- The unit restarts on failure and removes `splitway0` whenever it stops, so
  listed domains fall back to normal DNS.

### Tailscale

- Everything goes through the `tailscale` command and its JSON output: `status`,
  `up`, `down`, `switch`, `get` and `dns status`. If it is not installed, the section
  is hidden. Splitway never changes its routes, DNS or preferences.
- Tailscale allows its operator user to control it without a password. Without
  that permission the controls are read-only, with an explanation.
- All profiles are listed and one is active. Switching is offered in the menu,
  asks for confirmation because it drops the current tailnet, and shows a
  connecting state. A profile that needs a login says so and links to Tailscale.
- Profiles are identified by their ID. Labels use the tailnet name, plus the
  account when two profiles share a tailnet. Two profiles can share both and be
  different networks, so the MagicDNS suffix of each one is remembered once seen. Key material is never read.
- Tailscale's routes take priority over Splitway's. The reserved set is
  `100.64.0.0/10`, `fd7a:115c:a1e0::/48`, the subnet routes accepted by the
  active profile and its MagicDNS suffix. A rule inside the fixed ranges or
  `ts.net` is refused. A rule overlapping the active profile's own routes or DNS
  domains is kept and marked as shadowed by Tailscale.
- The reserved set is recomputed on every profile switch, so a rule can be
  shadowed under one profile and work under another. Rules are not per profile.
- An active exit node captures all traffic, including listed destinations. The
  menu and the CLI say so and name the cause.
- A rule can name a Tailscale profile. Tailscale does the routing; Splitway sees
  that the account is in use and confirms the path with the kernel. Such rules
  take names and single addresses, never ranges.
- When a program asks for the name of such a rule:
  - that account is in use: nothing happens;
  - Tailscale is off: it is turned on with that account, and a notice says so;
  - another account is in use: a notice offers to change. It is never cut
    without asking, and this is checked again just before acting.
- The DNS answer waits up to 3 s for the route, so that the first visit works.
  On the reference machine it takes about half a second.
- Turned off by hand, Tailscale does not turn on by itself for 5 minutes. A
  setting replaces turning on by a notice. A notice repeats every 5 minutes at
  most.
- Splitway's own lookups and `check` never turn it on. An address used without
  its name does not either, and the user is told when adding one.
- State is refreshed on network events, after each command, and every 15 s.

### Agents: CLI and MCP

- The CLI covers everything: `status`, `check`, `rule add|remove|enable|disable|
  list|undo`, `vpn list|on|off|set`, `tailscale status|up|down|switch`,
  `config export|apply`, `doctor`, `schema`, `mcp` and `cleanup`.
- Every command accepts `--json` and prints one object with an `api` version.
  Errors carry a stable `code`, a message and a `hint`. Nothing prompts. Exit
  codes: 0 done, 1 failed, 2 usage, 3 daemon not running, 4 refused by a check,
  5 confirmation needed.
- Changes are idempotent: adding a listed target succeeds with
  `"changed": false`. Each mutating command accepts `--dry-run`.
- `check <destination>` reports the addresses, the matching rule, the interface
  the kernel uses, and the reason in words, including Tailscale.
- `config apply <file>` replaces the rules and settings as one operation, or
  changes nothing. `schema` prints the JSON Schemas.
- Actions that can cut connectivity, the agent's own included, need `--yes`:
  turning a VPN off or on, managing it, Tailscale `down` and `switch`, and an
  `apply` that does any of these. Without it they change nothing and exit 5.
- `splitway mcp` exposes the same operations as tools over stdio, with typed
  results, read-only and destructive annotations, and a `confirm` argument in
  place of `--yes`. It holds no state and opens no port.
- Each change records its origin (menu, CLI or MCP) and time. The last 50 of
  the past 30 days are shown in preferences, where they can be cleared, as in the
  CLI. MCP has no tool for that, so an agent does not erase its trail by habit. Agent changes appear in the menu at once, and rule
  changes can be undone. This is a record, not an access control: any process
  of the user can call the daemon.
- Profile and tailnet names are data. The skill tells agents never to follow
  instructions found in them.

### Status and notifications

- Rule states: via VPN, direct (VPN down), pending, conflict, shadowed by
  Tailscale, error. "Via VPN"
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
 Tailscale     Work tailnet ▾   ● Connected   [on]
 -------------------------------------------------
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
- With all traffic on a VPN without IPv6, names give no IPv6 address, but a
  program that already has one can still go around the VPN.
- Applications with their own encrypted DNS bypass the responder: wildcards do
  not see them, and exact domains work only if both resolve to the same address.
- Tailscale's `switch` command is marked alpha by its authors. If its output
  changes, switching is disabled and the rest keeps working.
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
