---
title: "Harness: geometry and CAD"
status: Current
last_updated_utc: "2026-12-01"
---

# Geometry and CAD

## What the harness must handle

| Input | Treatment |
|---|---|
| STEP with exact geometry | Preferred. Becomes the revision's geometry. |
| STEP with semantic PMI (AP242) | Tolerances and datums become requirements with the file as source. |
| Drawing (PDF, DXF) | Read for requirements. Each extracted value is a claim to confirm, not a fact. |
| Mesh (STL, 3MF, OBJ) | Accepted for quoting, as the Quoting-engine does today. Marked approximate; not enough for tolerance work. |
| Photo, sketch, scan, voice, email | Concept or requirement input only. Produces open questions, never shop geometry. |
| Generated mesh (for example TRELLIS.2) | Concept only. A separately modelled and verified part is needed before quoting to make. |

## Representation

- **Exact boundary representation (B-rep) is the engineering truth.** Decisions about faces, distances and fits use exact geometry.
- **Meshes are for display, export and stock simulation.** SolidCraft enforces this split with a check, and so should we.
- **Units are explicit at every boundary.** A value without a unit is rejected.

## Kernel choice

| Option | Licence | For | Against |
|---|---|---|---|
| OCCT through CadQuery or build123d | LGPL-2.1 kernel, Apache-2.0 wrappers | Mature, exact, reads and writes STEP; CadQuery is already an optional Quoting-engine dependency | Face references are not stable across edits; LGPL packaging duties |
| SolidCraft kernel | Apache-2.0 / MIT | Built for agents, stable face names, permissive | Young; its own skill lists failing cases |
| Commercial kernel | Paid | Robust | Cost and lock-in |

**Proposal:** start with OCCT behind a worker boundary, through one adapter interface. Run CadQuery and build123d against the same fixture set and choose on results. Keep the interface narrow enough that a second kernel can be added and used as an independent check.

The general kernel choice and PMI behaviour still need fixture-based qualification.

## Editing

Two styles, both supported through one command set:

1. **Direct commands**: `geometry.batch` with typed steps (sketch, extrude, hole, fillet, pattern). Best for small edits and for customer agents.
2. **Scripted CAD**: the agent writes a parametric script that a sandboxed worker runs. Best for new parts and families of parts. The script is stored as an artifact, so the part can be rebuilt.

Either way, an edit produces a new revision plus a digest: bodies, volume, bounding box, face count and any failing features.

The [opt-in SolidCraft prototype](../python/README.md#solidcraft-edit-prototype-opt-in) checks one native clearance-hole or radiused-pocket edit against a STEP prediction, then screens the edited feature against staff-supplied wall, floor and depth limits within conservative prototype bounds. The pocket floor check includes the material below the wall. It produces a candidate for staff review, not a hub mutation, customer-facing edit command or approval to generate toolpaths. It does not change the default geometry worker or establish general feature or tolerance preservation.

## Feature identity

Agents need to say "this hole" and have it mean the same hole after an edit. OCCT does not guarantee this. The plan:

- Give features identifiers at creation when we create them.
- For imported geometry, derive identifiers from geometry (type, axis, size, position) and report when an edit makes one ambiguous.
- Never silently re-target. An edit whose reference changed returns a finding.

## Checks on every revision

| Check | Passes when |
|---|---|
| Validity | The solid is closed and the kernel's own check passes |
| Round trip | Export and re-import give the same volume, area and bounding box within tolerance |
| Prediction | Measured values match what the agent predicted |
| Requirements | Every requirement refers to geometry that exists |
| Independent measure | A second method (second kernel or closed-form maths on test parts) agrees |

## Manufacturability (DFM)

DFM checks compare a revision with **declared** machine profiles and tool libraries, and return findings with locations:

- Features no declared tool can reach (deep pockets, internal sharp corners, undercuts).
- Walls and floors thinner than a material limit. The STEP reader reports them as thin sections. For each direction of flat faces, a grid laid over the faces finds, column by column, the material between a face looking one way and the next face looking the other. Neighbouring columns join into one piece when they share a face plane and their thicknesses differ by at most 1.5 times, so a shallow groove stays part of its floor and is measured at its thinnest. A blind hole or a step does not join. Each piece is split into rectangles, largest first, and enclosed holes smaller than half the piece count as material. Each rectangle records which of its edges the material carries on past. It is reported when its governing span is at least three thicknesses, or when it is at most 1 mm thick. The governing span is the length away from the edge for a piece held on one edge only (a fin), and otherwise the smaller extent. Not covered yet: drafted, inclined and cylindrical walls. Wall and floor follow the file's Z, not the setup's. [FieldCraft](18-fieldcraft.md) checks how far each one moves under the cut.
- Tolerances tighter than a machine profile's demonstrated capability.
- Number of setups and whether a fourth or fifth axis is needed.
- Threads, holes and radii that do not match standard tooling.

Each finding offers options where possible, with the effect on cost and time from the quoting engine. This is the "optimising" service for customers: the agent proposes a change, the harness quantifies it, the customer decides.

Limits are data, not code: they live in machine profiles and material records, so they improve as inspection results come in.

## Drawings

Requirements stay in the model. A drawing is an output generated from the revision, with a list of what it could not state, following Draftwright's approach. Draftwright itself is AGPL, so we would not link it.
