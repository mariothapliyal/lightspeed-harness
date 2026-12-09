---
title: "Lightspeed engineering harness"
status: Current
last_updated_utc: "2026-12-10"
---

# Design documentation

Want to run the harness? Start with [Getting started](getting-started.md).

These documents plan the engineering-agent harness for Lightspeed OS: the software that lets AI agents design, check and quote machined parts, hand each finished part to a person who makes the machine program in the machine maker's CAM software, and develop whole products, for our own R&D and for customers' agents.

**Status: phases 0–2, multi-axis engine steps 1–3 and cutting maths (built, now frozen; the engine they belonged to was archived on 2026-12-10), the R&D harness records, run ledger steps 1–7 (plus step 8 tooling), FieldCraft steps 1–3, the Python runner and workers, and product development steps 1–10, 3b and 11 (the gateway tools and the Mac app Products screens) are built. Product development steps 12 and 13 are not started. No real model and no real FieldCraft run has been used ([limits of proof](19-product-development.md#limits-of-proof)).** No design decision here is final until Mario approves it.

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
| 6 | [CAM and verification](06-cam-and-verification.md) | Archived on 2026-12-10. How the in-house machining engine would have made a checked machine program. |
| 7 | [Devices and MHS](07-devices-and-mhs.md) | How do we stay independent of any machine? |
| 8 | [Customer agents](08-customer-agents.md) | How do outside agents order and optimise parts? |
| 9 | [Safety and release](09-safety-and-release.md) | What stops a bad program reaching a machine? |
| 10 | [Memory, context and models](10-memory-context-models.md) | What do agents know, and how do we swap models? |
| 11 | [Evaluation](11-evaluation.md) | How do we know it works and keeps improving? |
| 12 | [Security, tenancy and observability](12-security-tenancy-observability.md) | How is customer IP protected and every action recorded? |
| 13 | [Roadmap](13-roadmap.md) | What do we build first, and what do we adopt? |
| 14 | [Open questions](14-open-questions.md) | What needs Mario's decision or more evidence? |
| 15 | [Multi-axis machining engine](15-multi-axis-engine.md) | Archived on 2026-12-10. How the in-house engine would have planned and verified 4-axis, 3+2 and 5-axis work. |
| 16 | [R&D harness](16-rnd-harness.md) | How are machining experiments run, judged and turned into practices? |
| 17 | [Run ledger](17-run-ledger.md) | How is what a run actually did recorded beside what it planned to do? |
| 18 | [FieldCraft analysis](18-fieldcraft.md) | How does part and fixture analysis feed R&D, DFM, workholding and the handoff package? |
| 19 | [Product development](19-product-development.md) | How does a whole product go from an idea, through text-to-CAD, sourcing and cost, to a built and tested unit? |
| 20 | [Vendor CAM and handoff](20-vendor-cam-and-handoff.md) | How does a finished part get to the machine when a person does CAM in the maker's software? |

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
