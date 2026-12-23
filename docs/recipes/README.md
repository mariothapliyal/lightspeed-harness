---
title: "Recipes"
status: Current
last_updated_utc: "2026-12-22"
---

# Recipes

Short how-tos for the changes agents make most often. Each names the files to touch, the test to add and the check to run, so you can make the change without reading the long design documents first. Words you do not know are in the [glossary](../glossary.md).

| Recipe | Use it when you |
|---|---|
| [Add a hub command](add-a-hub-command.md) | add a command that the hub plans, records and answers, with its `lsh` subcommand |
| [Add an event kind](add-an-event-kind.md) | add a record to a tenant's event log, and keep every old log readable |
| [Expose a command to outside agents](expose-to-outside-agents.md) | make a hub command a tool on the MCP and HTTP gateway |
| [Add a Mac screen](add-a-mac-screen.md) | add a page, tab or sheet to the Mac app |
| [Add a worker](add-a-worker.md) | run an outside program (CAD, analysis, PMI) for the hub or the agent |
| [Run tests fast](run-tests-fast.md) | want to run one test, one file or one crate while you work |
| [Work in parallel](work-in-parallel.md) | have several agents change the repository at once, and merge what they did |

Every recipe ends with the same check: `bash scripts/check.sh`, which runs what the `rust` and `docs` workflows run on Linux.

The plan these pages belong to is [Agent-first codebase](../26-agent-first-codebase.md).
