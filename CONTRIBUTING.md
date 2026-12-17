# Contributing to Splitway

## Quality bar

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm ci --prefix extension            # once, for ESLint
npm --prefix extension run lint
gjs -m extension/tests/format.test.js
git config core.hooksPath .githooks   # runs them on commit and push
```

Clippy runs with `pedantic`. If a lint is wrong for a specific case, allow it
locally with a one-line reason.

## Working on the extension

```sh
scripts/test-extension.sh screenshots/
```

It runs the menu in a GNOME Shell of its own, with no window and on private
buses, against the real daemon on an imaginary network. It checks what a person
would do and leaves pictures. Run it after changing the extension; it needs
GNOME Shell 49 or 50, so the hooks do not.

## Why things are as they are

`kb/splitway/` keeps the spec, the decisions (`design/adr/`), every bug with its cause
(`fixes/`) and what was learned about NetworkManager, Tailscale and GNOME
(`research/`). Start with `plan/master-plan.md`. They are plain Markdown; with
[Pando](https://github.com/josegarridodigio/pando) an agent can search them.

## Rules of the house

- Everything in English: code, comments, commits, docs.
- Every bug fix comes with a regression test.
- Tests never touch the real network configuration. Live checks are opt-in.
- Commits follow Conventional Commits, with subjects under 72 characters.
- Every user-visible change adds a line under `[Unreleased]` in `CHANGELOG.md`.
  [docs/releasing.md](docs/releasing.md) says how it becomes a release.
