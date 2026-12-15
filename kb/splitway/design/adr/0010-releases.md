---
title: "ADR-0010: A release is rehearsed, complete and traceable"
tags: [splitway, adr, release, ci]
---

# ADR-0010: A release is rehearsed, complete and traceable

Status: accepted (2026-12-15).

## Context

The first release workflow could only be tried by publishing, and would have
failed.

## Decision

- Every change to the release path runs all of it except publishing. Only a tag
  publishes.
- Each package is built on its own architecture, installed in an imaginary home and
  run before and after publishing.
- Files are uploaded to a draft that is published at once, with a signed origin.
  They depend only on the commit.
- Actions are pinned to a commit, and no cache reaches a release.

## Consequences

How to: `docs/releasing.md`. A published file is never replaced.
