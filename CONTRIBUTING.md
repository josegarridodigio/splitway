# Contributing to Splitway

## Quality bar

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
git config core.hooksPath .githooks   # runs them on commit and push
```

Clippy runs with `pedantic`. If a lint is wrong for a specific case, allow it
locally with a one-line reason.

## Rules of the house

- Everything in English: code, comments, commits, docs.
- Every bug fix comes with a regression test.
- Tests never touch the real network configuration. Live checks are opt-in.
- Commits follow Conventional Commits, with subjects under 72 characters.
- Every user-visible change adds a line under `[Unreleased]` in `CHANGELOG.md`.
