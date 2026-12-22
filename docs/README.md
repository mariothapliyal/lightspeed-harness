---
title: "Lightspeed engineering harness"
status: Current
last_updated_utc: "2026-12-20"
---

# Design documentation

Want to run the harness? Start with [Getting started](getting-started.md).

These documents plan the engineering-agent harness for Lightspeed OS: the software that lets AI agents design, check, quote, plan and release machined parts, and develop whole products, for our own R&D and for customers' agents.

## Status

The build status of every area is kept in one file, [status.toml](status.toml), and copied into this table by `scripts/status.py`. No real machine, controller, model or FieldCraft run has been used.

<!-- status:begin -->
<!-- Written by scripts/status.py from docs/status.toml: edit that file, not this table. -->

| Area | State | Built | Not built | Decisions |
|---|---|---|---|---|
| [Foundations (phase 0)](13-roadmap.md) | built | Artifact store, hash-chained event log per tenant, revision graph, hub, units | - | not stated |
| [Part understanding (phase 1)](05-geometry-and-cad.md) | built | STEP and STL reading, measurement, features, SVG views, requirements and intake | Faces other than planes and cylinders; drawings and AP242 PMI intake | not stated |
| [Advise and quote (phase 2)](08-customer-agents.md) | built | DFM against declared shop capability (size, material, holes, thin sections, inside corners), options, revision-bound quotes over MCP and HTTP | DFM of slots and pockets narrower than a tool, holes and pockets at the bottom of a deeper pocket, walls taller than a tool reaches and fillets along a floor; prices for threads, finishes, tolerances and inspection | not stated |
| [Multi-axis engine](15-multi-axis-engine.md) | partly built | Steps 1-3 (stock model, kinematics, move verifier) and step 4 (3-axis CAM, ISO post, independent reader, release gate) | 4-axis, 3+2 and simultaneous 5-axis programs | not stated |
| [Cutting maths](15-multi-axis-engine.md) | built | Chip thickness, Kienzle forces, spindle power and torque, tool deflection | - | not stated |
| [R&D harness](16-rnd-harness.md) | built | Experiments, trials with evidence, hub-computed verdicts, promoted practices | - | not stated |
| [Run ledger](17-run-ledger.md) | partly built | Steps 1-7 and the step 8 tooling | The ledger-value (measures) experiment has not been run | not stated |
| [FieldCraft analysis](18-fieldcraft.md) | partly built | Steps 1-3: the worker, known-answer cases, simulated block trials, advisory thin-section DFM | Later steps; no real FieldCraft run has been used | approved |
| [Product development](19-product-development.md) | partly built | Steps 1-10, 3b and 11 (gateway tools for staff, Mac app Products screens) | Steps 12 and 13 | not stated |
| [Tool management](20-tool-management.md) | built | Steps 1-9: hub records, lsh tooling, the harness-cam bridge, Mac app Tools section | - | pending |
| [Jobs and setup sheets](21-jobs-and-setup-sheets.md) | built | Steps A1, A2, B, C and D: job records, the release gate, export, setup sheets, Mac app Jobs and Gate tab | - | pending |
| [Job editor](22-job-editor.md) | built | Steps M1, M2, S, C and O: new jobs and versions, machine setups, cutting and force data, launch options | - | pending |
| [Toolpath tab](21-jobs-and-setup-sheets.md) | built | The job.toolpath read and the Mac app's top, side and height views | - | pending |
| [Design tab](23-design-tab.md) | built | Steps D1-D4.6: SolidCraft editor, saves through the hub, proposals from staff and customer agents, inboxes, design requests, the Design agent prompt bar | - | not stated |
| [Live ordering and agent conversion](24-live-ordering-and-agent-conversion.md) | built | Orders, mandates with totals, lead times, the shop queue and inbox, and fulfillment over serve-mcp and serve-http; per-address connection limits and a header deadline | - | pending |
| [Preflight, onboarding and physics quotes](25-preflight-onboarding-and-physics-quotes.md) | built | Stateless preflight, atomic quote submission, trial onboarding with per-address sign-up and per-token call and storage limits, thin-wall physics DFM and pricing | - | pending |
| [Signed acts](decisions/0004-named-person-identity.md) | built | Person and recovery keys; every entry in an approver's name signed over its content and checked on replay; lsh --sign-key and --sign-with-caller; Mac Secure Enclave signing | SSH keys and hardware keys other than the Secure Enclave | approved |
| [Agent-first codebase](26-agent-first-codebase.md) | partly built | Steps 1-12, 14 and 18: status file, AGENTS.md map, one check command, docs checks, command catalogue, recipes, glossary, Swift checks on Linux, working in parallel | Steps 13 and 15-17: generated clients, smaller documents, the rest of the hand-kept lists, .mailmap | pending |

<!-- status:end -->

## What a harness is

A model on its own only produces text. A harness is everything around it that turns text into work: the tools, the rules for calling them, what the model is shown, what is remembered, what is checked, and what is allowed. The harness is separate from the model and from the user interface, so either can be swapped.

## Reading order

| # | Document | Question it answers |
|---|---|---|
| 1 | [Vision and principles](01-vision-and-principles.md) | What are we building and what rules does it never break? |
| 2 | [Architecture](02-architecture.md) | What are the parts and how do they connect? |
| 3 | [Data model](03-data-model.md) | What is stored, and how is every result traced? |
| 4 | [Tools and agent loop](04-tools-and-agent-loop.md) | What can an agent call, and how is each call wrapped? |
| 5 | [Geometry and CAD](05-geometry-and-cad.md) | How are parts represented, edited and checked? |
| 6 | [CAM and verification](06-cam-and-verification.md) | How does a part become a checked machine program? |
| 7 | [Devices and MHS](07-devices-and-mhs.md) | How do we stay independent of any machine? |
| 8 | [Customer agents](08-customer-agents.md) | How do outside agents order and optimise parts? |
| 9 | [Safety and release](09-safety-and-release.md) | What stops a bad program reaching a machine? |
| 10 | [Memory, context and models](10-memory-context-models.md) | What do agents know, and how do we swap models? |
| 11 | [Evaluation](11-evaluation.md) | How do we know it works and keeps improving? |
| 12 | [Security, tenancy and observability](12-security-tenancy-observability.md) | How is customer IP protected and every action recorded? |
| 13 | [Roadmap](13-roadmap.md) | What do we build first, and what do we adopt? |
| 14 | [Open questions](14-open-questions.md) | What needs Mario's decision or more evidence? |
| 15 | [Multi-axis machining engine](15-multi-axis-engine.md) | How are 4-axis, 3+2 and 5-axis planned and verified? |
| 16 | [R&D harness](16-rnd-harness.md) | How are machining experiments run, judged and turned into practices? |
| 17 | [Run ledger](17-run-ledger.md) | How is what a run actually did recorded beside what it planned to do? |
| 18 | [FieldCraft analysis](18-fieldcraft.md) | How does part and fixture analysis feed R&D, DFM, workholding and planning? |
| 19 | [Product development](19-product-development.md) | How does a whole product go from an idea, through text-to-CAD, sourcing and cost, to a built and tested unit? |
| 20 | [Tool management](20-tool-management.md) | Which cutting tools does the shop hold, how are they measured, loaded and worn, and how does the engine get them? |
| 21 | [Jobs and setup sheets](21-jobs-and-setup-sheets.md) | How does a job file become a checked, released program and a setup sheet, from the Mac app? |
| 22 | [Job editor](22-job-editor.md) | How does a person make a new job, or the next version of one, in the Mac app? |
| 23 | [Design tab](23-design-tab.md) | How does a person design a part with SolidCraft inside the Mac app, and save it to the hub? |
| 24 | [Live ordering and agent conversion](24-live-ordering-and-agent-conversion.md) | How do `lsh serve-mcp` and `lsh serve-http` ship live ordering, lead times and fulfillment, and how is agent conversion measured? |
| 25 | [3-turn preflight, onboarding and physics quotes](25-preflight-onboarding-and-physics-quotes.md) | How do stateless preflight, atomic quote submission, proprietary trial onboarding, thin-wall physics DFM/pricing and auto-drafted shop CAM jobs work? |
| 26 | [Agent-first codebase](26-agent-first-codebase.md) | How does an agent find its way around this repository, change it and check it? |

## Research behind the design

| Document | Contents |
|---|---|
| [Landscape](research/landscape.md) | Every system named in the Panacea archive, with confirmed links |
| [Code reviews](research/code-reviews/README.md) | 18 public code bases read at pinned commits |
| [Harness lessons](research/harness-lessons.md) | The four harness articles and what they mean for us |
| [Existing Lightspeed assets](research/existing-lightspeed-assets.md) | Patterns the quoting engine already proves |

## What has been verified

| Item | Evidence |
|---|---|
| Quoting-engine test suite | 340 tests passed |
| camlib Rust test suite | 513 passed, 5 ignored |
| 23 repositories cloned and read | Commit of each is on its review page |
| Four harness articles | Retrieved and read in full |

Not verified: any behaviour of a closed product, any vendor benchmark, any real machine, any live model. Those gaps are stated on each page.

## Rules these documents follow

It is customer-agnostic, contains no costings, and shares only links that were opened.
