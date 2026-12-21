---
title: "Lightspeed engineering harness"
status: Current
last_updated_utc: "2026-12-20"
---

# Design documentation

Want to run the harness? Start with [Getting started](getting-started.md).

These documents plan the engineering-agent harness for Lightspeed OS: the software that lets AI agents design, check, quote, plan and release machined parts, and develop whole products, for our own R&D and for customers' agents.

**Status: phases 0–2, multi-axis engine steps 1–3 (`crates/harness-kinematics`), the phase 4 / step 4 3-axis CAM, ISO post/decode and release-gate library (`crates/harness-cam`), cutting maths, the R&D harness records, run ledger steps 1–7 (plus step 8 tooling), FieldCraft steps 1–3, the Python runner and workers, and product development steps 1–10, 3b and 11 (the gateway tools and the Mac app Products screens) are built. Product development steps 12 and 13 are not started. [Tool management](20-tool-management.md) steps 1 to 9 and a Mac app Tools section are built and merged into `main`, with its decisions pending. [Jobs and setup sheets](21-jobs-and-setup-sheets.md), which puts `harness-cam` jobs, the release gate and setup sheets into the hub and the Mac app, has step A1 built on a branch: jobs can be imported, run on the engine, rechecked and read through `lsh`, and from a Mac app Jobs section, which also shows, prints and saves a setup sheet marked "Not released: do not run". Its step D, the Mac app forms for tool records that were `lsh` only, is built on the same branch. So are the first two parts of its step A2: stock and fixture records in the shop, a named person's finding acceptances, approvals and qualification steps, and the release gate read (`lsh job gate`), which answers condition by condition and never returns the program text. Export is built in `lsh job export`, which the app calls: it runs the gate again, and only when it passes stores the program and a released setup sheet and writes the program to a file. The Mac app now has those screens too: a Gate tab with the gate's answer and what is still needed, sheets for each record, Export G-code (only when the gate passes; `lsh` writes the file) and the stored released sheet, so jobs need no `lsh` for a person. A fix pass after review made a release name its shop tenant and engine revision, refused an export when the clock reads earlier than an approval, cleared a partly written file, and gave the Gate tab the hub's state of the gate now. A [job editor](22-job-editor.md) (steps M1 and M2) is built on branch `feat/job-editor`: a person makes a new job, or the next version of one, in the Mac app, with every field, choice and problem from the hub, and Record goes through the job import, with a fix pass after review; its design is pending. Its step S, machine setups, is built on branch `feat/job-machine-setups`: a setup of a shop machine is declared once in the Mac app (Tools, Machines tab, or from the editor) from a template the hub ships, and the editor offers it, so a first job can be made and run with no job file imported. Its step C is built on the same branch: the editor fills each operation's cutting numbers from the tool library with their source named, and a material's cutting force data is declared once in the shop and offered by the editor. Its step O is built on the same branch: a launch option opens the Mac app at a page, tab and sheet for the run skill, the Tools page fits the smallest window, and the screens of steps S and C were looked at in Studio light and dark, and again after a fix pass after review of the three steps. [Live ordering and agent conversion](24-live-ordering-and-agent-conversion.md) is built: `lsh serve-mcp` and `lsh serve-http` ship MCP `2025-06-18` (stdio + Streamable HTTP `POST /mcp`), public unauthenticated agent discovery, spending mandates, queue-aware live lead times, structured 3D DFM remediation, append-only fulfillment milestones and handoffs, plus a deterministic and pluggable live-model agent conversion suite. [3-turn preflight, onboarding and physics quotes](25-preflight-onboarding-and-physics-quotes.md) is built on top of it: stateless zero-commit `part.preflight` (`POST /v1/preflight`), single-commit atomic `quote.submit`, append-only hub-backed credentials (`lsh auth`) with zero-restart revocation, opt-in OAuth 2.1 Dynamic Client Registration (`POST /oauth/register` for isolated `$0`-mandate trial tenants), thin-wall/floor 3D DFM and optional physics-based cycle-time pricing, and auto-drafted shop CAM job briefs (`lsh order job-draft`). No real model and no real FieldCraft run has been used ([limits of proof](19-product-development.md#limits-of-proof)).** No design decision here is final until Mario approves it.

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
| 25 | [3-turn preflight, onboarding and physics quotes](25-preflight-onboarding-and-physics-quotes.md) | How do stateless preflight, atomic quote submission, OAuth 2.1 trial onboarding, thin-wall physics DFM/pricing and auto-drafted shop CAM jobs work? |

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
