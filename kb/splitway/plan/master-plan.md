---
title: "Master plan: where Splitway is and what comes next"
tags: [splitway, plan]
---

# Master plan: where Splitway is and what comes next

Read this before any task. The binding requirements are in
[[splitway/design/spec.md]]; decisions are in `kb/splitway/design/adr/`.

## Done

- [x] First version: daemon, CLI, MCP server, GNOME 50 extension, installer
  ([[splitway/plan/v1-plan.md]], [[splitway/changes/first-version.md]]).
- [x] All traffic through one VPN, and back ([[splitway/changes/all-traffic-mode.md]]).
- [x] Independent review of the whole ([[splitway/changes/final-review.md]]).
- [x] Releases that can be rehearsed and traced; 0.1.0 published
  ([[splitway/changes/release-pipeline.md]]).
- [x] The menu is used by a test in a real GNOME Shell on every change
  ([[splitway/changes/menu-test-in-ci.md]]).
- [x] 0.1.1 released: the connection hang and what its tests uncovered
  ([[splitway/changes/0.1.1.md]]).
- [x] GNOME 49 accepted, and tested on every change ([[splitway/changes/gnome-49.md]]).

## Next

- [ ] A suspension of several minutes on a real machine.
- [ ] An AI agent of a user driving the MCP server on a real network.
- [ ] extensions.gnome.org: its author has to read and be able to explain every
  file first (`docs/publishing.md`).

Open questions: [[splitway/questions/open-questions.md]].
