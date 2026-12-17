<h1 align="center">Splitway</h1>

<p align="center">
  <strong>Only what needs the VPN goes through the VPN.</strong><br>
  An always-on split-tunnel router for GNOME, managed from the top bar.
</p>

<p align="center">
  <a href="https://github.com/josegarridodigio/splitway/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/josegarridodigio/splitway/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
  <img alt="GNOME 49 and 50" src="https://img.shields.io/badge/GNOME-49%20%7C%2050-blue.svg">
  <img alt="Status: alpha" src="https://img.shields.io/badge/status-alpha-orange.svg">
</p>

<p align="center">
  <img src="docs/assets/demo.gif" width="430" alt="The menu in use: it opens on a VPN, the destinations with the path each one takes and Tailscale with its profile; a new domain is typed and added to the list; then the VPN is switched to carry all traffic and back to only the chosen destinations.">
</p>

Many company VPNs carry all your traffic, although only a few internal sites
need them. Everything else gets slower for nothing. With Splitway you list those
sites, and the rest goes out through your own connection.

## Features

- **Addresses, ranges, domains and wildcards** like `*.example.com`. Paste a
  link and it keeps the host. Changes take effect at once, without reconnecting.
- **It shows the path that is really taken.** "Through the VPN" means that the
  kernel said so, not that a rule exists.
- **No password.** Not to install it, not to use it. It runs as your own user.
- **Everything, when you want it.** One choice in the menu sends all traffic
  through the VPN and back, without reconnecting. Turning the VPN on from GNOME's
  own menu means everything too, as always.
- **When the VPN drops**, its destinations go out directly and you are told. A
  VPN that is connected but does not answer counts as down. It reconnects.
- **Beside Tailscale.** Its state and profiles are in the same menu, and you see
  which of your destinations it takes first.
- **Ready for AI agents.** A command line with JSON and an MCP server do all the
  menu does. What can cut your connection needs a confirmation.

## Install

GNOME 49 or 50, NetworkManager 1.42 or newer and systemd-resolved, as in Ubuntu 26.04
or Fedora 43.

```sh
curl -fsSL https://github.com/josegarridodigio/splitway/releases/latest/download/install.sh | sh
```

Log out and in once. Nothing changes in your network until you open the menu and
choose a VPN. The same command updates it. `SPLITWAY_VERSION=vX.Y.Z` before `sh`
chooses a version, and `gh attestation verify FILE -R josegarridodigio/splitway`
proves that a file of a release was built here.

From a checkout, with Rust and gettext: `scripts/install.sh --from-source`.

Everything goes under your home directory. To remove it and give your VPNs their
original settings back:

```sh
~/.local/share/splitway/uninstall.sh
```

## Use

1. Open the menu and choose *Use … only for chosen sites*. The VPN reconnects
   without carrying all traffic.
2. Add the sites that need it.

The same from a terminal:

```sh
splitway rule add build.example.com
splitway check build.example.com     # where it goes, and why
splitway status
splitway vpn traffic office all --yes # everything, until you say `chosen`
splitway --dry-run vpn off office    # what would happen
```

**Before you start:** internal sites that work today only because the VPN
carries everything need a rule too. And if the VPN is your employer's, ask
whether they allow split tunnelling: some rely on seeing all traffic.

Agents: see [docs/agents.md](docs/agents.md).

## How it works

A daemon under your systemd session asks NetworkManager for routes to the listed
addresses. For domains, systemd-resolved sends only those names to a responder
inside the daemon, which puts the route in place *before* it answers. The menu
only shows what the daemon says. More in
[docs/architecture.md](docs/architecture.md).

## Known limits

- **It is not a kill switch.** When a VPN is down, its destinations go out
  directly.
- Routes are by address: sites that share one with a listed domain also use the
  VPN.
- Names under a listed domain that have no rule of their own, and all names while
  a VPN carries everything, are asked to the DNS servers of your connection or of
  the VPN. If you set up encrypted DNS in systemd-resolved, it is not used for
  them.
- Programs with their own encrypted DNS do not show their names to Splitway.
  Wildcards miss them, and exact domains work if both get the same address.
- A connection that is already open may have to reconnect when its route changes.
- Sending chosen destinations through Tailscale is not supported, and neither is
  WireGuard. Splitway manages NetworkManager's VPN profiles, and OpenVPN is the
  one it is tested with.
- VPNs that run over PPP (L2TP, PPTP, SSTP, Fortinet SSL) cannot be managed:
  NetworkManager does not let their routes be changed while they are up.

Something does not work? See [docs/troubleshooting.md](docs/troubleshooting.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). MIT licensed.
