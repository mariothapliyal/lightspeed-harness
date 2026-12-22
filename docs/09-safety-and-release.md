---
title: "Harness: safety and release"
status: Current
last_updated_utc: "2026-12-22"
---

# Safety and release

## Position

An AI agent can be wrong, and can be manipulated by text in a file. The harness assumes both. Safety comes from deterministic gates, evidence and people, not from the model behaving well.

## Risk classes

Every command has a class, fixed in code.

| Class | Examples | Who may call | Approval |
|---|---|---|---|
| R0 Read | Inspect, measure, list | Any authorised caller | None |
| R1 Reversible change | Edit geometry, add requirement | Owner of the part | None; checkpointed |
| R2 Commitment | Confirm order, accept quote | Authorised account | Customer confirmation or mandate |
| R3 Internal engineering | Declare job, plan, post | Lightspeed roles | None; gated by checks |
| R4 Release | Release a program to a device | Lightspeed roles | Named person, until a job class has earned automatic release |
| R5 Physical action | Any device write | MHS only | Device ladder rung plus named person |

## The release gate

A program can be delivered to a device only if **all** of these hold for the exact hashes involved:

1. The revision has no open blocking requirement or question.
2. Geometry checks passed.
3. The job manifest compiled with no missing values.
4. Simulation and verification passed with no unaccepted finding and no "uncertain" result.
5. The posted program decoded and matched the plan.
6. The machine profile version and post version are qualified.
7. Tool, stock and fixture records exist for what the manifest names.
8. Required approvals are recorded.

If anything changes after a check, that check's evidence no longer counts and the gate closes again.

The gate is code in the delivery path (`crates/harness-cam/src/gate.rs`, tested in `crates/harness-cam/tests/release_gate.rs`). The hub calls it on every export, with evidence it reads from its own records and none that a caller hands it ([jobs and setup sheets](21-jobs-and-setup-sheets.md)). No prompt, tool or caller can bypass it, and there is no "force" option. An acceptance of a specific finding by a named person is the only override for a deterministic blocking finding (`Uncertain` findings block export unconditionally), and it is recorded.

## At the machine

Software checks cannot see the physical setup. Before a first run of a program:

- Tool lengths and diameters are measured and compared with the manifest.
- The work offset is probed or confirmed.
- Stock size and fixture position are confirmed.
- The first run is supervised, at reduced feed where practical.
- The first part is inspected before more are made.

Each step produces evidence on the run record. As MHS readings and inspections build up, policy can relax specific steps for specific job classes, by a named person's decision, with the evidence listed.

## Earning autonomy

The device ladder in MHS (`read_only` → `advise` → `code_rules_may_pause` → `gated_agent_writes`) applies per device. The harness adds a similar idea per **job class**:

| Level | Meaning |
|---|---|
| A0 | Agent drafts; a person does the work |
| A1 | Agent does the work; a person reviews every release |
| A2 | Agent releases repeat jobs unchanged from a proven run; a person reviews anything new |
| A3 | Agent releases a defined class of new jobs; a person samples |

A class moves up only on recorded evidence (runs, first-pass yield, no safety findings) and a named person's decision. It moves down automatically after a serious finding. Everything starts at A0 or A1.

## Failure handling

| Failure | Response |
|---|---|
| Worker stalls or crashes | Stop, replace, restore last good state. Never auto-retry a change. |
| Evidence missing or stale | Gate stays closed; the agent is told which evidence |
| Model loops | Stuck signal after three identical failures; hand to a person |
| Device disconnects mid-run | No automatic resume. A person decides. |
| Conflicting requirements | Recorded as a conflict; blocks quote or release until resolved |
| Suspected prompt injection | Content treated as data; the event is logged |

## What this does not replace

Machine guarding, emergency stops, electrical safety, operator training and New Zealand health and safety duties are outside this software and are required regardless. This document is a software design, not a safety case. A formal hazard analysis for the workshop is a separate piece of work.
