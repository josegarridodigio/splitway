# Changelog

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Daemon that sends listed addresses, ranges, domains and wildcards through a
  VPN and everything else directly, without an administrator password.
- Direct fallback with a notice when a VPN drops or stops answering, and
  reconnection by itself.
- Each VPN carries the chosen destinations or all traffic, changed at once and
  without reconnecting. Turning it on from the system's menu means all traffic.
- Tailscale beside it: state, several profiles, and rules it would take first.
- Destinations that use a Tailscale account. Opening one turns Tailscale on, and
  an account in use is never replaced without asking.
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

[Unreleased]: https://github.com/josegarridodigio/splitway/commits/main
