---
title: "Code review: SolidCraft"
status: Current
last_updated_utc: "2026-12-07"
---

# SolidCraft

| | |
|---|---|
| Source | [tangency-labs/solidcraft](https://github.com/tangency-labs/solidcraft) |
| Commit reviewed | `41c56c9d3156259c30b913f0d1fa51ea1786ee83` |
| Licence | Apache-2.0 and MIT for code, plus a separate brand and interface licence |
| Language | Rust throughout, including its own B-rep kernel (`solidcore/`) and sketch solver |
| What we ran | Nothing. Findings come from reading code, skills and docs. |
| Decision | **Learn from the command and skill design. Do not depend on the kernel yet.** Superseded on 2026-12-07: Mario made SolidCraft the default CAD engine ([Geometry and CAD](../../05-geometry-and-cad.md#kernel-choice)). |

## What it is

A parametric CAD program written from scratch in Rust: sketches with constraints, a feature timeline, assemblies, sheet metal, and STEP, IGES, 3MF, STL import and export. It runs as a desktop app, in the browser, as a headless CLI and as an MCP server. Backplane embeds it.

The README's own assessment is "early but usable for simple parts".

## Architecture decisions

| Decision | How it is enforced |
|---|---|
| Everything is a command; programmatic calls never open dialogs | Desktop, browser, CLI and MCP run the same commands. Commands need input and output schemas, tracked by a list of unconverted commands that may only shrink. |
| Model decisions use exact geometry; meshes are for display and export only | `cargo xtask mesh-decisions`, also a shrink-only list |
| Never crash; input is hostile | No `unwrap`, `expect`, `panic` or `unsafe` outside tests; a `hostile_params_never_panic` test |
| No GPL or LGPL code, "not even reading it" | `cargo xtask licences --check` |
| Kernel maths lives in one layer | `cargo xtask layers` |

The pattern worth noting: each rule in `AGENTS.md` is paired with the command that checks it. Rules without a check are rare.

## The reference tests ("oracle")

Each case is a recipe replayed through the command engine and compared with expected body count, volume, area, centre of mass and bounding box, at a relative tolerance of 1e-3.

Expected values come from two independent places: closed-form geometry worked by hand, or the same recipe built in FreeCAD run as an external program. No expected value comes from a commercial CAD product.

`docs/oracle.md` reports 90 of 90 passing (69 analytic, 21 FreeCAD). The README says 75 of 76. The two documents disagree, and the oracle page itself notes one reference was corrected after the run.

## How an agent is told to model

`skills/solidcraft-modeling/SKILL.md` is the best single piece of agent CAD guidance in the archive:

1. **Work the part out as numbers first**: parameters, placement, every feature with its pick point, and the expected volume and bounding box.
2. **Build in 3 to 4 large batches.** A batch is all-or-nothing and reports the failed step. A clean part takes about 10 to 13 calls.
3. **Put a risky step in its own batch**, so a failure does not undo the work around it.
4. **Check each stage against your own numbers.** "A cut or hole that leaves the volume unchanged has missed, even though it reported success."
5. **Test the parameters.** `check_parameters` tries values and puts the design back.
6. **Watch reply sizes.** A measure is about 0.9 KB per body; the full topology is 25 to 45 KB and is called a last resort.

Other details worth copying:

- Faces have stable names, and a pick is resolved once and then follows its edge when parameters change.
- A pick further than 5% of the body size from any edge is refused instead of snapped.
- The user's current selection is added to every reply, so "this face" works.
- Known traps are written into the skill (fillet before shell, with stated exceptions).
- A `skill_reference` tool serves the reference file, so the agent does not explore the command catalogue.

## What does not work for us

- The kernel is young. The skill itself lists failures: shell fails on some curved fillets, and offset supports only planes, cylinders, cones, spheres and tori.
- No CAM, no GD&T or PMI, no manufacturability checks.
- Checking relies on the agent's arithmetic and screenshots.
- The brand licence restricts reuse of the name and interface.

## Lessons for the Lightspeed harness

1. **One command set behind every surface.** Our internal agents, customer agents, UI and API must call the same typed commands.
2. **Predict, then measure.** Make the agent state expected volume, bounding box and hole positions before building, and have the harness compare.
3. **Batches with all-or-nothing semantics** cut calls and keep the model consistent.
4. **Stable geometry names** are required before agents can edit existing parts safely.
5. **Engineer reply sizes** like any other budget.
6. **Two independent oracles** (hand maths and a second kernel) for geometry tests.
7. **Shrink-only lists** are a simple way to ratchet quality.
