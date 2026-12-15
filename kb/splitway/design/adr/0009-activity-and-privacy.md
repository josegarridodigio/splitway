---
title: "ADR-0009: What is remembered and what is printed"
tags: [splitway, adr, privacy, activity]
---

# ADR-0009: What is remembered and what is printed

Status: accepted (2026-12-15).

## Context

The activity says whether the user, the command line or an agent made each change.
What the command line prints ends up in screenshots, issues and conversations with
agents.

## Decision

- The last 50 changes of the past 30 days are kept. They can be cleared from the
  preferences and the command line. MCP has no tool for it, so an agent does not
  erase its trail by habit.
- The client shared by the command line and the MCP server shortens e-mail
  addresses (`a…@example.com`), and accepts them back. The menu shows them whole,
  because it has to tell accounts apart for their owner.
- The report of `splitway doctor` is always in English and has no personal data: it
  is meant to be pasted.

## Consequences

New output that can hold a name of the user goes through the same function.
