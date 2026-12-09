---
title: "Harness: tools and agent loop"
status: Current
last_updated_utc: "2026-12-10"
---

# Tools and agent loop

## The loop

1. **Assemble context**: the task, the part's current digest, open findings, relevant skills and memory.
2. **Call the model.**
3. **Receive tool calls.** Each goes to the hub as a typed command.
4. **The hub wraps and runs each call** (below).
5. **Return a structured result** to the model.
6. **Repeat** until the model finishes, a budget runs out or a gate stops it.

The work follows explore, plan, act: read-only inspection first, then a written plan with predicted numbers, then changes.

## What the hub does around every call

This is the wrapper Backplane puts around CAD calls, generalised.

| Step | Rule |
|---|---|
| Authorise | Check caller, tenant, scope and the command's risk class. |
| Validate | Reject input that does not match the schema. |
| Scope | Paths and identifiers must sit inside the caller's project. |
| Checkpoint | Before a change, record the current revision. |
| Budget | Each command class has a time limit. |
| Run | In a worker process, never in the hub. |
| Recover | On stall or crash: stop the worker, start a new one, restore the last good state. **Reads may be retried. Changes are never retried automatically.** |
| Record | Write the event with input hashes, output hashes, versions and duration. |
| Digest | Return a compact summary of what changed. |
| Guide | Return `next_actions`, and `recovery_hint` on failure. |
| Detect loops | The same call failing three times returns a "stuck" signal and stops retries. |

## Result shape

Every tool returns the same fields (from AgentForge's reliability standard and Backplane's practice):

| Field | Content |
|---|---|
| `summary` | One line: what happened. |
| `artifacts` | Identifiers of anything created or changed. |
| `findings` | Problems found, with severity. |
| `next_actions` | What the caller should do next. |
| `recovery_hint` | On failure: likely cause, safe retry, and when to stop. |
| `metadata` | Hashes, versions and timings for the log. |

Output is capped in size before it reaches a model. Full detail stays in an artifact the agent can ask for.

## Tool families

Tools are small and single-purpose. Names are indicative.

| Family | Examples | Risk class |
|---|---|---|
| Intake | `part.create`, `file.attach`, `requirement.add` | Low |
| Inspect | `geometry.summary`, `geometry.measure`, `geometry.look`, `feature.list` | Read-only |
| Edit | `geometry.batch` (all-or-nothing), `parameter.set`, `parameter.try` | Change, reversible |
| Check | `dfm.check`, `tolerance.check`, `drawing.findings` | Read-only |
| Quote | `quote.request`, `quote.get`, `quote.compare` | Low |
| Order | `order.intent`, `order.confirm` | Commitment |
| Handoff | `handoff.prepare`, `program.record` (proposed names; not built) | Change, internal |
| Release | `release.request`, `release.approve` | High; every release needs a named person ([release gate](09-safety-and-release.md#the-release-gate)) |
| Device | `device.read`, `device.deliver` | Read-only / highest |
| Evidence | `evidence.list`, `finding.accept` | `accept` needs a named person |

There are no CAM, simulation or post tools. `cam.plan`, `cam.simulate`, `cam.verify`, `post.write` and `post.decode` were archived with the machining engine on 2026-12-10 ([Vendor CAM and handoff](20-vendor-cam-and-handoff.md#what-the-harness-no-longer-claims)).

## Design rules for tools

1. **Semantic, not raw.** Tools express engineering actions. Backplane measured 91% fewer context tokens and 195 → 17 calls moving from raw commands to a semantic tool.
2. **Predict, then measure.** Before a change the agent states expected results (volume, bounding box, hole positions). The hub compares after and flags a mismatch. SolidCraft's skill shows why: a cut that leaves the volume unchanged has missed even though it reported success.
3. **Batches are all-or-nothing** and report the failing step.
4. **Tools appear when relevant.** A session with no geometry does not see handoff or release tools. This saves context and reduces mistakes.
5. **No tool takes a free-text command line.** Scripted CAD (SolidCraft command scripts by default, or build123d code) runs only inside a sandboxed worker with no network and a fixed file area.
6. **Tool output is untrusted text.** A customer's file name, drawing note or email can contain instructions. They are data, never commands.
7. **Reply size is a budget.** Each tool documents its typical reply size.

## Subagents

Use separate, isolated contexts for separate jobs:

| Subagent | Sees | Returns |
|---|---|---|
| Intake reader | Customer files and messages | Requirements with sources and open questions |
| Designer | Part digest, requirements, skills | Proposed edits with predictions |
| DFM reviewer | Revision and machine profiles | Findings |
| Checker | Outputs only, not the maker's reasoning | Pass or fail with evidence |

The checker never sees the maker's explanation, so it cannot be talked into agreeing. Independent subtasks can run in parallel and be joined.

## Skills

A skill is a short, hand-written procedure for one job stage, loaded only when needed. Following KiStack and SolidCraft:

- Written by people who do the work, from our own shop practice.
- Versioned and pinned like code; a skill change runs the evaluation suite.
- Each records known traps.
- There are skills for reviewing outputs as well as making them.

## Hooks

Deterministic code runs at fixed points regardless of what the model says: before any change (checkpoint), after any geometry change (validity check), before any quote (requirements complete), before any release (required records complete), and at session end (summary to memory, failures to the ratchet list).
