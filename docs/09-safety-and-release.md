---
title: "Harness: safety and release"
status: Current
last_updated_utc: "2026-12-10"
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
| R3 Internal engineering | Prepare a handoff package, record a program made in vendor CAM | Lightspeed roles | None; gated by checks |
| R4 Release | Release a program to a device | Lightspeed roles | Named person, until a job class has earned automatic release |
| R5 Physical action | Any device write | MHS only | Device ladder rung plus named person |

## The release gate

The harness does not make machine programs and does not verify them. A person makes each program in the machine maker's CAM software ([Vendor CAM and handoff](20-vendor-cam-and-handoff.md), Mario's decision of 2026-12-10). The gate therefore checks that the required records exist. It does not check the program itself.

A program can be delivered to a device only if **all** of these hold for the exact program file and revision hashes involved:

1. The revision has no open blocking requirement or question.
2. Geometry checks passed for that revision.
3. A program record exists: the file's hash, the revision it was made for, the CAM software and its version, and who made it.
4. The vendor software's simulation result for that program is attached, labelled as vendor evidence.
5. Tool, stock and fixture records exist for the job.
6. A dry run in air, with a person at the machine, is recorded before the first cutting run of that program.
7. A named person has signed the release.

If anything changes after a record is made, that record no longer counts and the gate closes again.

The gate is code in the delivery path. No prompt, tool or caller can bypass it, and there is no "force" option. No agent can sign a release.

**What the gate cannot show.** It cannot show that the program is safe, that it matches the revision, or what the vendor's simulation covered. Those rest on the vendor software and on the people who sign. The earlier design had the harness decode and re-check every program with its own code; that was archived with the machining engine.

The gate is not built.

## At the machine

Software checks cannot see the physical setup. Before a first run of a program:

- Tool lengths and diameters are measured and compared with the tool list of the program.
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

Under the release gate above, every release needs a named person, and "the work" an agent does stops at the handoff package. So no job class can reach A2 or A3 today. Whether any job may ever be released without a person's review is still [open question 3](14-open-questions.md), and it now also depends on a way to check a vendor program that the harness does not have. An agent may later make the program in a person's place ([An agent in the CAM seat](20-vendor-cam-and-handoff.md#an-agent-in-the-cam-seat)); a named person still signs every release.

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
