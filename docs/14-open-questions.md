---
title: "Harness: open questions"
status: Current
last_updated_utc: "2026-12-08"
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
| Rust for the hub, gates and machining engine; Python for the agent side. | [Architecture](02-architecture.md) |

## For Mario

| # | Question | Why it matters |
|---|---|---|
| 1 | What default mandates and limits apply to a new account? | Sets how much an agent may commit without a person confirming |
| 2 | Is a product name wanted for the harness? | The documents use a plain description |
| 3 | Which jobs, if any, may ever be released without a person's review? | Sets the top autonomy level |
| 3a | Who may promote or retire an [R&D practice](16-rnd-harness.md): any actor, or only a person other than the one who ran the trials? | Today any actor may; there is no permission check yet |
| 3b | May a practice proven only by simulated trials be used by planners, or must it be measured first? | Today it may be promoted and stays labelled simulated |
| 3c | Is the R&D verdict rule acceptable: at least 3 trials per arm, the declared improvement, and a difference above two standard errors? | Sets how easily a new strategy, tool, material or setting is accepted |
| 3d | The six [run ledger decisions](17-run-ledger.md#decisions-for-mario): first workflow, ad-hoc runs, logging refusals, who approves, retention, closing incomplete runs | Steps 1–7 and step 8 tooling are built under the listed defaults; decisions remain open until Mario approves or changes them |

## Needs evidence

| # | Unknown | How to find out |
|---|---|---|
| 4 | The ToolDance X1's G-code dialect, tool-centre-point behaviour in G-code, tilted-work-plane support, network access, probing and status output. See [public controller claims](15-multi-axis-engine.md#tooldance-x1-public-claims-development-preview-not-verified). | Maker's documentation, then the machine itself |
| 5 | The X1's 5-axis kit axis names, trunnion design, pivot values and rotary limits. The [updated 4-axis kit](15-multi-axis-engine.md#tooldance-x1-4-axis-kit) has stated torque, work sizes and maximum load. | Maker's documentation, then measurement on the machine |
| 5a | The X1's rotary sign convention, linear and rotary rates and accelerations, pole warning cone, travel margins and rotary centre height; whether the updated 4-axis kit's 6 N·m is holding or drive torque. | Maker's documentation, then qualification on the machine |
| 6 | Which stock representation is accurate and fast enough for tilted tools | A measured comparison on fixed jobs |
| 7 | How AP242 PMI is read across real STEP models: the Specify PMI worker is built and tested against v0.4.0, while SolidCraft had no PMI support at the reviewed commit and PMI coverage through OCCT with build123d has not been benchmarked | Run Specify PMI and OCCT through build123d against NIST AP242 test files |
| 8 | How stable SolidCraft's face and feature references are across edits, on parts it built and on imported STEP | A fixture set of edits |
| 9 | Which models are good enough for each slot | The agent task suite |
| 10 | Real cost per verified part | Measure once phase 3 runs |
| 11 | The fifth article shown in the archive screenshots (@ByteMohit) | Not confirmed. AgentForge's README links a write-up that may be it; that page was not opened. |
| 12 | Full contents of the Rownd5X data sheet in the archive | The PDF text extraction tool was not available here |
| 12a | Whether to return to CadQuery or port its features (assembly and sketch constraint solvers, script parameter discovery) into the harness. In force: build123d, pinned at 0.11.1, is the OCCT library the checks use (Mario, 2026-12-08). | Tracked in [issue 87](https://github.com/mariothapliyal/lightspeed-harness/issues/87); decide when a task needs one of those features |

## Needs review or specialist check

| # | Topic | Review path |
|---|---|---|
| 13 | LGPL duties for OCCT; whether any AGPL or GPL tool may be used as a separate process | In-house licence & compliance review (Mario + primary licence texts) |
| 14 | Workshop hazard analysis, guarding and health and safety duties | Safety professional |
| 15 | Customer data terms: ownership, deletion, training opt-in | In-house terms & NZ Privacy Act review (Mario) |
| 16 | Export or defence rules for certain parts | In-house export-control review against MFAT Strategic Goods List (Mario) |
| 17 | Liability when an agent-suggested design change causes a part to fail in use | In-house terms review and insurer |

## Limits of this research

- Closed products were judged from screenshots and public pages only.
- Of the reviewed code, only camlib's tests were run. The rest was read.
- Vendor benchmark numbers were not reproduced.
- No real machine, controller, live model or customer agent was involved.
- The landscape reflects one archive collected at one point in time.
