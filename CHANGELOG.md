# Changelog

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

### Changed

### Fixed

## [0.1.3] - 2026-12-17

### Added

- GNOME 49: the menu and the preferences work there, so the extension and the
  installer accept it.

### Changed

- A VPN that runs over PPP (L2TP, PPTP, SSTP, Fortinet SSL) can no longer be
  managed: Splitway refuses with the new error `Unsupported`, and shows it as
  *unsupported* while it is on. The menu does not offer it, and the preferences
  say why. `status` tells it with `supported`.

### Fixed

- Managing a VPN over PPP took its default route away and added no route, so
  its destinations stopped working and it looked "connecting" for ever. One
  managed by an earlier version gets its original settings back when the new one
  starts, and reconnects if it is on.

## [0.1.2] - 2026-12-15

### Added

- New releases are announced through Shipcast (`.github/launch.yml`), with every
  piece waiting for approval.

## [0.1.1] - 2026-12-15

### Changed

- `splitway` and the MCP server shorten the e-mail addresses of Tailscale's
  accounts: `a…@example.com`. The shortened name also works to change account.
- `splitway doctor` asks the running service what it may do in the network, so it
  no longer reports a false problem over SSH.

### Fixed

- A VPN could stay "connecting", and then nothing else worked, when it was turned
  on right after choosing to manage it or right after another VPN. The daemon no
  longer stops hearing NetworkManager while a VPN connects.
- The service stops within seconds even if NetworkManager does not answer.
- Choosing "only for chosen sites" for a VPN that was on could leave it carrying
  all traffic.
- A VPN whose server is in the local network can carry all traffic, and its rules
  no longer stay waiting.
- The menu scrolls to a destination that was just added, or that was already in the
  list.
- The service says it is ready once it knows the VPNs. A command sent right after
  starting it could answer that there was no such VPN.
- The DNS device is not made several times over when the service starts.

## [0.1.0] - 2026-12-15

### Added

- Daemon that sends listed addresses, ranges, domains and wildcards through a
  VPN and everything else directly, without an administrator password.
- Direct fallback with a notice when a VPN drops or stops answering, and
  reconnection by itself.
- Each VPN carries the chosen destinations or all traffic, changed at once and
  without reconnecting. Turning it on from the system's menu means all traffic.
- Tailscale beside it: state, several profiles, and rules it would take first.
- The activity can be cleared, and forgets what is older than 30 days.
- `splitway` command with JSON output, rehearsals and stable exit codes.
- MCP server and agent plugin, with the same checks and answers as the command
  line.
- Top-bar menu for GNOME 50: VPNs, destinations with the path they really take,
  Tailscale and its profiles, undo and notifications.
- Preferences for VPNs, destinations, notifications, activity and diagnostics,
  and a Spanish translation.
- Installer and uninstaller that work under the home directory and need no
  password.

[Unreleased]: https://github.com/josegarridodigio/splitway/compare/v0.1.3...HEAD
[0.1.3]: https://github.com/josegarridodigio/splitway/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/josegarridodigio/splitway/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/josegarridodigio/splitway/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/josegarridodigio/splitway/releases/tag/v0.1.0
