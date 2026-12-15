# Splitway: instructions for coding agents working on this repository

- Everything is in English: code, comments, commits, docs, knowledge base. The
  only exception is `extension/po/es.po`.
- Read `kb/splitway/plan/master-plan.md` and `kb/splitway/design/spec.md` before
  starting a task, and search the Pando knowledge base (`kb_search_documents`) for
  prior context: much of it was learned from a real network.
- After every change, add or update a document under `kb/splitway/changes/` or
  `kb/splitway/fixes/`: what changed, why, the cause if it was a bug, and how it was
  verified. Decisions go to `kb/splitway/design/adr/`, facts about other programs
  to `kb/splitway/research/`, what is undecided to `kb/splitway/questions/`. Keep
  the master plan and the spec true.
- Professional quality comes before speed. No patches and no shortcuts: fix the
  cause, and never lower a requirement of the spec to save work. If one cannot
  be met, stop and ask.
- Nothing may ask for an administrator password, at install or at run time.
- Never read, store or log VPN secrets.
- Never commit personal or environment data: no home paths, user, host, client
  or VPN names, and no real addresses. Use `example.com` and the documentation
  ranges (`192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24`, `2001:db8::/32`).
- Anything that changes the machine's network needs the user's approval first.
  Read `agents/skills/live-network-test/SKILL.md` before it.
- The gates in `.sluice.toml` run through Sluice, never by hand. Run the full
  suite once at the end of a task, not after every edit.
- After changing the extension, also run `scripts/test-extension.sh`.
- Do not push or publish anything without the user's approval.
