# Splitway: instructions for coding agents working on this repository

- Everything is in English: code, comments, commits, docs. The only exception
  is `extension/po/es.po`.
- Read the spec in `docs/superpowers/specs/` before starting a task.
- Professional quality comes before speed. No patches and no shortcuts: fix the
  cause, and never lower a requirement of the spec to save work. If one cannot
  be met, stop and ask.
- Nothing may ask for an administrator password, at install or at run time.
- Never read, store or log VPN secrets.
- Never commit personal or environment data: no home paths, user, host, client
  or VPN names, and no real addresses. Use `example.com` and the documentation
  ranges (`192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24`, `2001:db8::/32`).
- Anything that changes the machine's network needs the user's approval first.
- The gates in `.sluice.toml` run through Sluice, never by hand. Run the full
  suite once at the end of a task, not after every edit.
- After changing the extension, also run `scripts/test-extension.sh`.
- Do not push or publish anything without the user's approval.
