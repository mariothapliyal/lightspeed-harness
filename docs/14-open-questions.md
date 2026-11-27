---
title: "Harness: open questions"
status: Current
last_updated_utc: "2026-11-27"
---

# Open questions

Items that need Mario's decision, outside advice or more evidence. Nothing here is assumed in the design.

## Decided by Mario

| Decision | Recorded in |
|---|---|
| The harness is a standalone product in its own repository. | [Architecture](02-architecture.md) |
| It is customer-agnostic, from hobbyists to industry professionals. | [Customer agents](08-customer-agents.md) |
| It includes its own engine for 3-axis, 4-axis, 3+2 and simultaneous 5-axis. | [Multi-axis machining engine](15-multi-axis-engine.md) |
| The harness runs first, the job is costed from its output, then everything is scheduled. | [Roadmap](13-roadmap.md) |
| It is proprietary for now. Open sourcing will be considered later. | This page |

## For Mario

| # | Question | Why it matters |
|---|---|---|
| 1 | Core language: Rust for the hub, gates and machining engine with Python for agents, or Python throughout? | Sets hiring, speed of first build and how hard the safety boundary is |
| 2 | What default mandates and limits apply to a new account? | Sets how much an agent may commit without a person confirming |
| 3 | Is a product name wanted for the harness? | The documents use a plain description |
| 4 | Which jobs, if any, may ever be released without a person's review? | Sets the top autonomy level |

## Needs evidence

| # | Unknown | How to find out |
|---|---|---|
| 5 | The ToolDance X1's controller and interfaces: program format, network access, probing, status output | Maker's documentation, then the machine itself |
| 6 | The X1's 5-axis kit: axis layout, pivot values, tool-centre-point and tilted-plane support | Maker's documentation, then measurement on the machine |
| 7 | Which stock representation is accurate and fast enough for tilted tools | A measured comparison on fixed jobs |
| 8 | Whether CadQuery or build123d reads AP242 PMI well enough | Run both on NIST test files |
| 9 | How stable feature references are across edits in OCCT | A fixture set of edits |
| 10 | Which models are good enough for each slot | The agent task suite |
| 11 | Real cost per verified part | Measure once phase 3 runs |
| 12 | The fifth article shown in the archive screenshots (@ByteMohit) | Not confirmed. AgentForge's README links a write-up that may be it; that page was not opened. |
| 13 | Full contents of the Rownd5X data sheet in the archive | The PDF text extraction tool was not available here |

## Needs outside advice

| # | Topic | Adviser |
|---|---|---|
| 14 | LGPL duties for OCCT; whether any AGPL or GPL tool may be used as a separate process | Lawyer |
| 15 | Workshop hazard analysis, guarding and health and safety duties | Safety professional |
| 16 | Customer data terms: ownership, deletion, training opt-in | Lawyer |
| 17 | Export or defence rules for certain parts | Lawyer |
| 18 | Liability when an agent-suggested design change causes a part to fail in use | Lawyer and insurer |

## Limits of this research

- Closed products were judged from screenshots and public pages only.
- Of the reviewed code, only camlib's tests were run. The rest was read.
- Vendor benchmark numbers were not reproduced.
- No real machine, controller, live model or customer agent was involved.
- The landscape reflects one archive collected at one point in time.
