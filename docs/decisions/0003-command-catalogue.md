---
title: "0003: schema/commands.json is checked in, and CI checks clients against it"
status: Approved
last_updated_utc: "2026-12-22"
---

# 0003: schema/commands.json is checked in, and CI checks clients against it

**Raised:** 2026-12-22, in [agent-first codebase](../26-agent-first-codebase.md#6-a-command-catalogue-built-first-part).
**Approved:** 2026-12-22, by Mario.

## Decision

`lsh commands` prints every `lsh` command and flag, every hub command name and every gateway tool with its input schema, read from the code. Its answer is checked in as `schema/commands.json`. A test fails when the file is stale, and `scripts/check_clients.py` fails when the Python agent or the Mac app calls a command or flag that is not in it.

## Why

The Python agent and the Mac app call `lsh` with hand-written words. A renamed flag failed only when someone ran that screen or script.

## Considered

- Generate typed Swift and Python clients from JSON Schema now. Deferred to step 13: it changes how the Mac app reads every answer and needs a Mac to land safely.
- Check at run time only. Rejected: the failure reaches a person, not CI.

## Consequences

A change to a command or flag also changes `schema/commands.json`, so reviewers see it. The client check reads source as text, so a call whose words are built at run time is not checked.
