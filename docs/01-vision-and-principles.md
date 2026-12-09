---
title: "Harness: vision and principles"
status: Current
last_updated_utc: "2026-12-10"
---

# Vision and principles

## Goal

One harness that takes a part from intent to an inspected, delivered component, used by three kinds of caller on equal terms:

1. Lightspeed's own engineers and their agents, for in-house R&D. This has two sides: developing whole products of our own, from a written idea through text-to-CAD design, sourcing and cost to a built and tested unit ([product development](19-product-development.md), steps 1–10, 3b and 11 built; [limits of proof](19-product-development.md#limits-of-proof)), and running machining experiments ([R&D harness](16-rnd-harness.md)).
2. Customers' agents, for ordering and optimising CNC parts. The harness is customer-agnostic: the same contracts serve anyone from a hobbyist to an industry professional.
3. Lightspeed OS itself. The harness runs first; job costing works from its output, and scheduling follows.

It must not depend on any one AI model, CAD program, CAM engine or machine.

## Why this is defensible

The landscape review found many products that generate geometry and few that prove a result is correct. The open code confirms it: Backplane and SolidCraft give agents good CAD tools but check with digests and pictures; CADGenBench scores shape but not tolerances or machining; camlib checks toolpaths rigorously but has never run on a real machine.

The gap is a single chain of evidence from the customer's requirement to the measured part. A shop that owns machines can close that chain; a software-only company cannot. Every job we run adds to a record of what was designed, which program a person made for it, what was cut and what was measured, tied to exact revisions. That record is the long-term asset.

## Principles

Each principle names the evidence it came from.

| # | Principle | Source |
|---|---|---|
| 1 | **The model proposes; deterministic code decides.** No safety or quality rule lives only in a prompt. | Bibryam (lifecycle hooks), camlib export gate |
| 2 | **Nothing is true without evidence.** A tool reporting success is not evidence. | Backplane benchmark: all three failed runs reported success |
| 3 | **Refuse instead of guessing.** A missing value is an error that says how to fix it. | camlib decisions 4 and 5 |
| 4 | **Every result is tied to exact revisions by hash.** | camlib manifest digest, Backplane DFM hashes |
| 5 | **The checker does not trust what it checks.** | camlib posted-output decode, SolidCraft two-source oracle |
| 6 | **One set of typed commands behind every surface.** | SolidCraft "everything is a command" |
| 7 | **Machines are declared, never assumed.** | camlib machine definitions, MHS |
| 8 | **Real, simulated, provisional and inferred facts stay labelled.** | Quoting-engine claim model |
| 9 | **Customer agents are first-class, and the harness is customer-agnostic.** Same commands, narrower permissions, for a hobbyist or an industry professional alike. | Mario's instruction |
| 10 | **Memory and data belong to us and our customers, not to a model vendor.** | Harrison Chase article |
| 11 | **Every failure becomes a permanent test, rule or tool fix.** | Addy Osmani's ratchet |
| 12 | **Say what is not proven.** Each release states its limits. | camlib "what is proven and what is not", Draftwright findings |

**One stated exception, since 2026-12-10.** Principles 1, 3 and 5 do not reach inside a machine program. A person makes each program in the machine maker's CAM software, and the harness does not check it. The release gate checks that the required records exist, and a named person signs. Principle 12 applies instead: the docs and each release say that the program was not independently verified. See [Vendor CAM and handoff](20-vendor-cam-and-handoff.md#release-rule).

## What the harness is not

- Not a chat window on top of a CAD program.
- Not a mesh generator. Generated meshes are concept input only. Text-to-CAD in the harness means an agent producing exact, rebuildable geometry that the harness's own workers rebuild and check.
- Not a machine controller. It hands a controller programs that a person made in the machine maker's CAM software, through an adapter and a release gate that checks the program's records ([Vendor CAM and handoff](20-vendor-cam-and-handoff.md#release-rule)).
- Not a CAM system. It does not plan toolpaths, post programs or verify them. The in-house machining engine was archived on 2026-12-10.
- Not a replacement for an engineer's sign-off on release, until evidence says a class of job can be released without one.

## Measures of success

| Measure | Meaning |
|---|---|
| Time to verified output | From request to a result that passed every gate |
| First-pass yield | Share of parts that pass inspection on the first run |
| Refusal accuracy | Share of unsafe or impossible requests correctly refused, and of valid ones correctly accepted |
| Quote accuracy | Quoted time and cost against actual |
| Portability | Same job suite passing on a second model and a second machine |
| Cost per verified part | Model spend and compute per result that passed |

Targets for these are set once there is a baseline. None is claimed today.
