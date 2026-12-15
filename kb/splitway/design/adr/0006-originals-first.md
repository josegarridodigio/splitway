---
title: "ADR-0006: The user's original settings are saved before anything changes"
tags: [splitway, adr, profile, uninstall]
---

# ADR-0006: The user's original settings are saved before anything changes

Status: accepted (2026-12-15).

## Context

Managing a VPN changes its saved profile. If the original is lost, uninstalling
leaves the VPN without its default route for ever.

## Decision

- The original is written to disk first. If that fails, nothing is changed.
- If it is missing and the profile is already split, that is our own change: the
  original is recorded as NetworkManager's default.
- `cleanup` gives profiles back even if the configuration cannot be read, and the
  uninstaller removes nothing until that has worked (`--force` apart).
- An invalid configuration stops the daemon (exit 78) instead of being replaced by
  the defaults.

## Consequences

Uninstalling works in a broken installation, and can be repeated.
