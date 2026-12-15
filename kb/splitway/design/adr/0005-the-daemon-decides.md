---
title: "ADR-0005: Checks, rehearsals and confirmations live in the daemon"
tags: [splitway, adr, api, agents]
---

# ADR-0005: Checks, rehearsals and confirmations live in the daemon

Status: accepted (2026-12-15).

## Context

A menu, a command line and an MCP server ask for the same changes. An agent must not
be able to cut the user's connection, its own included, without the user agreeing.

## Decision

Every request is planned first, which changes nothing. The plan says what it would
do and its risk. A rehearsal stops there, and so does a risky request that nobody
confirmed. The JSON types, error codes and the client are one crate
(`splitway-api`) used by all.

## Consequences

- A risk is computed from the whole configuration, so `config apply` cannot slip
  one in.
- Rules carry a structured `cause` besides the English `detail`: the menu
  translates it and agents branch on it.
- It is a record and a guard against accidents, not access control: any program of
  the user can call the daemon.
