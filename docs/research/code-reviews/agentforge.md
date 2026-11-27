---
title: "Code review: AgentForge"
status: Current
last_updated_utc: "2026-11-27"
---

# AgentForge

| | |
|---|---|
| Source | [MohitGoyal09/AgentForge](https://github.com/MohitGoyal09/AgentForge) |
| Commit reviewed | `19ac59ab0fc8b2fb0a25a2849ea72add2e21f76f` |
| Licence | MIT |
| Language | Python |
| What we ran | Nothing. Findings come from reading code and docs. |
| Decision | **Use its tool-reliability standard as a checklist. Not a dependency.** |

## What it is

A terminal coding-agent harness built as a learning project. It is not about engineering or CAD. It is in the archive as a worked example of the generic parts of a harness: agent loop, schema-first tool registry, context compaction, approval and risk classes, hooks, skills, MCP tools, subagents, loop detection, memory and secret redaction.

Its README links a write-up, "I Built an Agentic Harness From Scratch". We have not opened that page, and we have not confirmed that it is the fifth article shown in the archive screenshots.

## The part worth copying

`docs/tool-reliability.md` sets a bar for every tool:

- A narrow, schema-first input.
- A one-line success summary.
- Artifacts: paths or identifiers to inspect.
- Safe next actions.
- A recovery hint on failure.
- Output cleaned and capped before it enters the model's context.
- Secrets removed before output reaches the model, hooks, UI or storage.

A tool error must answer three questions: what probably went wrong, what the safe retry is, and when to stop instead of retrying.

Changing tools must show affected paths before approval, reject paths outside the workspace, avoid partial writes when validation fails, and return enough for the model to verify the result.

This matches what Backplane does in practice with `{error, recovery, next}`.

## Lessons for the Lightspeed harness

1. Adopt one result shape for every tool: `summary`, `artifacts`, `next_actions`, `recovery_hint`, `metadata`.
2. Test tools against bad inputs before giving them to a model.
3. Treat tool output as untrusted text, and cap it.
