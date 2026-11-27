---
title: "Harness: open questions"
status: Current
last_updated_utc: "2026-11-27"
---

# Open questions

Items that need Mario's decision, outside advice or more evidence. Nothing here is assumed in the design.

## For Mario

| # | Question | Why it matters |
|---|---|---|
| 1 | Core language: Rust for the hub and gates with Python for agents, or Python throughout? | Sets hiring, speed of first build and how hard the safety boundary is |
| 2 | Does the harness move ahead of scheduling and job costing in the Lightspeed OS build order, or run beside them? | The stated order is quoting, scheduling, job costing |
| 3 | What default mandates and limits apply to a new account, given the harness serves everyone from hobbyists to industry professionals? | Sets how much an agent may commit without a person confirming |
| 4 | Is a name wanted for the harness? | This section uses a plain description |
| 5 | Which jobs, if any, may ever be released without a person's review? | Sets the top autonomy level |
| 6 | Should any part of it be open-sourced (for example the benchmark or adapter contract)? | Affects licences chosen and outside trust |
| 7 | How is 5-axis handled: wait, buy an engine, or build? | The first machine has a 5-axis kit; no reviewed open code supports it |

## Needs evidence

| # | Unknown | How to find out |
|---|---|---|
| 8 | What controller and interfaces the ToolDance X1 has (program format, network access, probing, status output) | Maker's documentation, then the machine itself |
| 9 | Whether CadQuery or build123d reads AP242 PMI well enough | Run both on NIST test files |
| 10 | Whether camlib's output is right on a real machine | The qualification steps in [CAM and verification](06-cam-and-verification.md) |
| 11 | How stable feature references are across edits in OCCT | A fixture set of edits |
| 12 | Which models are good enough for each slot | The agent task suite |
| 13 | Real cost per verified part | Measure once phase 3 runs |
| 14 | The fifth article shown in the archive screenshots (@ByteMohit) | Not confirmed. AgentForge's README links a write-up that may be it; that page was not opened. |
| 15 | Full contents of the Rownd5X data sheet in the archive | The PDF text extraction tool was not available here |

## Needs outside advice

| # | Topic | Adviser |
|---|---|---|
| 16 | LGPL duties for OCCT; whether any AGPL or GPL tool may be used as a separate process | Lawyer |
| 17 | Workshop hazard analysis, guarding and health and safety duties | Safety professional |
| 18 | Customer data terms: ownership, deletion, training opt-in | Lawyer |
| 19 | Export or defence rules for certain parts | Lawyer |
| 20 | Liability when an agent-suggested design change causes a part to fail in use | Lawyer and insurer |

## Limits of this research

- Closed products were judged from screenshots and public pages only.
- Of the reviewed code, only camlib's tests were run. The rest was read.
- Vendor benchmark numbers were not reproduced.
- No real machine, controller, live model or customer agent was involved.
- The landscape reflects one archive collected at one point in time.
