---
title: "Harness: geometry and CAD"
status: Current
last_updated_utc: "2026-12-22"
---

# Geometry and CAD

## What the harness must handle

| Input | Treatment |
|---|---|
| STEP with exact geometry | Preferred. Becomes the revision's geometry. |
| STEP with semantic PMI (AP242) | Tolerances and datums become requirements with the file as source, read by the [PMI worker](#manufacturing-intent-pmi). |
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
| OCCT through build123d (CadQuery is the alternative wrapper) | LGPL-2.1 kernel, Apache-2.0 wrappers | Mature, exact, reads and writes STEP; build123d is the OCCT library the harness checks use; CadQuery is already an optional Quoting-engine dependency | Face references are not stable across edits; LGPL packaging duties |
| SolidCraft kernel | Apache-2.0 / MIT | Built for agents, stable face names, permissive | Young; its own skill lists failing cases |
| Commercial kernel | Paid | Robust | Cost and lock-in |

**Decision (Mario, 2026-12-07):** SolidCraft is the default CAD engine for making and changing parts: phase 3 edits, scripted design and the product-development design worker. It runs as a pinned, hash-checked `solidcraft-cli` worker process, never linked into the hub. OCCT through build123d stays as the independent second kernel the checks use, and the hub's own Rust STEP reader stays its measure, so SolidCraft's output is never checked only by SolidCraft.

On 2026-12-08 Mario replaced CadQuery with build123d as the OCCT library the checks use, so the harness pins one OCCT library and one kernel version; CadQuery is kept for a later look, and for porting useful features, in [issue 87](https://github.com/mariothapliyal/lightspeed-harness/issues/87). The checker is pinned to build123d 0.15.0 on OCCT 8.0.2 (`nanocct` 8.0.2.2). `scripts/make_geometry_fixtures.py`, which is run once by hand, still uses CadQuery, and the committed STEP fixtures were written by CadQuery 2.7.0 on OCCT 7.8.1. The two libraries were not run side by side: the ported checker was tested against hand maths, and the real-engine tests run in CI.

An imported STEP part has no feature parameters. On v0.57.0, resizing a bore in an imported plate adds an offset-face feature, not a hole parameter. `inspect.holes` traces imported blind holes to the imported body, but for an imported through bore in a 10 mm plate it gave the entry at Z = 190.7 with no source feature. Hole positions and heights from SolidCraft therefore never set a drilling start height or a predicted hole position on customer STEP; the hub's own reader measures them. Edits to customer STEP are checked against a prediction like any other. SolidCraft's STEP import and PMI behaviour still need fixture-based qualification.

## Editing

Two styles, both supported through one command set:

1. **Direct commands**: `geometry.batch` with typed steps (sketch, extrude, hole, fillet, pattern). Best for small edits and for customer agents.
2. **Scripted CAD**: the agent writes a parametric script, a SolidCraft command script by default, that a sandboxed worker runs. Best for new parts and families of parts. The script is stored as an artifact, so the part can be rebuilt.

Either way, an edit produces a new revision plus a digest: bodies, volume, bounding box, face count and any failing features.

The SolidCraft [edit worker](../python/README.md#solidcraft-edit-worker) checks one native clearance-hole or radiused-pocket edit against a STEP prediction made by build123d/OCCT, then screens the edited feature against staff-supplied wall, floor and depth limits within conservative bounds. The pocket floor check includes the material below the wall. Given a parent revision, it records the checked candidate through the hub as a child revision, and the hub's own STEP reader measures that revision against the prediction. It is not a customer-facing edit command or approval to generate toolpaths. Two edit kinds on native parts do not qualify SolidCraft or establish general feature or tolerance preservation.

## Feature identity

Agents need to say "this hole" and have it mean the same hole after an edit. SolidCraft names the faces of parts it builds; imported geometry arrives without those names or any feature history. The plan:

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
| Independent measure | A second method (OCCT through build123d, the Rust STEP reader, or closed-form maths on test parts) agrees |

## Manufacturability (DFM)

DFM checks compare a revision with **declared** machine profiles and tool libraries, and return findings with locations:

- Holes no declared tool can drill, and inside corners no declared tool can cut. An inside corner is where two flat walls meet with air between them, or part of a cylinder that joins them. It is reported only when it is closed off, so that a tool can come in just along it: a pocket's corners, not an open step's, and not the fillet along a pocket's or a slot's floor, which is open upward. The check blocks it unless a declared tool has a radius no larger than the corner's and reaches along it (half its depth when both ends are open), and names the smallest radius that works. A corner closed at both ends is an undercut. Rays decide what is in the way, as if a tool had no width, so a corner a thin tool could only just reach from the side is not reported.
- Not looked at yet, and said so in every check and quote: slots and pockets narrower than a tool, walls taller than a tool reaches, whether a tool gets down to a hole or a pocket at the bottom of a deeper pocket, fillets along a floor or an open side, and sharp corners where a flat wall meets a round one. Reach is compared with the length of the hole or corner itself: how far a tool must stand out to get there depends on the holder and the room around it, which a machine profile does not declare. Thin walls or floors are named too when the machine declares no limit for them.
- Walls and floors thinner than a material limit. The STEP reader reports them as thin sections. For each direction of flat faces, a grid laid over the faces finds, column by column, the material between a face looking one way and the next face looking the other. Neighbouring columns join into one piece when they share a face plane and their thicknesses differ by at most 1.5 times, so a shallow groove stays part of its floor and is measured at its thinnest. A long strip too narrow to bend on its own, such as the web under a deeper groove, also joins material up to 4 times its thickness on a shared face, so the floor is measured at the web. A blind hole or a step does not join. Each piece is split into rectangles, largest first, and enclosed holes smaller than half the piece count as material. Each rectangle's spans are how far the piece reaches through its middle row and column, over cells no larger rectangle has taken, so a round floor or a slanted gusset is measured across its full width rather than the rectangle inside it. A smaller rectangle reaching no further than a larger one, and no thinner, is dropped as the same piece. An edge is attached where other material carries on past it in the same direction, where a larger rectangle of the same piece does, or where a flat face in another direction faces back across it beside the section, such as the top of a round base a turned fin stands on. A rectangle is reported when its governing span is at least three thicknesses, or when it is at most 1 mm thick. The governing span is the length away from its holds for a piece held along one direction only (a fin, or a strut between two bodies), the length of a loose bar slender across both its sides, and otherwise the smaller extent. Not covered yet: drafted, inclined and cylindrical walls. A thin piece cut into rectangles can still leave small slivers beside its largest one. Wall and floor follow the file's Z, not the setup's. [FieldCraft](18-fieldcraft.md) checks how far each one moves under the cut.
- Tolerances tighter than a machine profile's demonstrated capability.
- Number of setups and whether a fourth or fifth axis is needed.
- Threads, holes and radii that do not match standard tooling.

Each finding offers options where possible, with the effect on cost and time from the quoting engine. This is the "optimising" service for customers: the agent proposes a change, the harness quantifies it, the customer decides.

**Independent geometry verification (planned, Mario 2026-12-07):** [runout](https://github.com/Axial-Compute/runout), pinned, runs as a second, advisory check beside the reader. It measures wall thickness by casting rays inward from the surface, so it sees drafted, inclined and curved walls the reader does not cover yet; a wall it finds thinner than the limit that the reader did not report is a finding to look at, and the reader still supplies the sections FieldCraft solves. Its clearance and swept-removal checks are a second check of tool holder, fixture and part clearance beside the machining verifier, and of fit and disassembly for product assemblies. It works on a triangle mesh of the part, never decides on its own, and does not replace FieldCraft or SolidCraft.

Limits are data, not code: they live in machine profiles and material records, so they improve as inspection results come in.

## Manufacturing intent (PMI)

**Decision (Mario, 2026-12-07):** [Specify PMI](https://github.com/pzfreo/specify-pmi) (Apache-2.0, Rust) is adopted as the PMI worker, built to production grade. It runs as a pinned, hash-checked `specify-pmi` process with a timeout, size limits and no network, never linked into the hub, like the SolidCraft and FieldCraft workers.

- **Read.** Each uploaded STEP is analysed for its features (holes, steps, plates) and any semantic PMI it already carries. Existing PMI becomes requirements with the file as source.
- **Ask.** What a drawing would answer and the file does not (material, general tolerance, fits, finish, coating, hole function) becomes open questions to the customer. The worker's suggested answers (such as ISO 2768-m or Ra 3.2) are recorded as suggestions, never as requirements, until a named person confirms them.
- **Write.** Confirmed requirements are written as AP242 semantic PMI into a new child revision through the hub; the original revision is never changed. The hub's own STEP reader then checks that the geometry is unchanged, and the worker reads the new file back to check every confirmed requirement is in it. A mismatch refuses the revision.
- **Cross-check.** The worker's features are compared with the reader's on every part. A hole or size on which they disagree is a finding to resolve, never a value either one supplies alone.
- **Upgrades.** A new release moves the pin only after it passes the known-answer parts in CI (holes, steps and plates with known sizes, and parts with known PMI), run against the real release.

**Built so far:** the pinned worker and the read and cross-check steps (`python/lightspeed_agent/specify_pmi.py`). `python -m lightspeed_agent.specify_pmi analyse` returns the part's holes, the PMI it states as unconfirmed requirements from the file, and its open questions with any suggestion marked as the tool's; with `--root` it also checks the holes against the hub's reader. `record REVISION STEP` stores that PMI in the hub as unconfirmed requirements, each quoting the one STEP line that states it (`lsh add-file-requirement`), and raises open questions (`lsh raise-question`) for missing part-wide intent, hole functions, fits, PMI it cannot quote to a single line, and holes the reader disagrees on. Feature tolerances and datums (a fit such as Ø20 H7, a flatness) are recorded as notes quoting their callout, or asked about when no callout can be quoted. A hole question names the hole's size and place, so a revision that changes the hole asks again; a material, finish or general tolerance that differs from one the part already requires is asked about, not recorded beside it. A suggestion goes only into the question's stated reason, never into a requirement, and running it again records nothing new. Writing PMI into a child revision comes next. CI runs it against the real v0.5.1 release (`specify-pmi` job).

It records intent; it does not judge manufacturability, which stays with the DFM checks above.

## Mechanism motion and rigid-body dynamics

**Planned (deferred, Mario 2026-12-08):** [Steel](https://github.com/skild-ai/steel) (`SolverSteel` in Newton, Apache-2.0; [overview](https://steel.skild.ai/start/overview/)) is the planned advisory rigid-body and articulated-mechanism dynamics worker once mechanism and joint definitions exist in the harness.

- **In scope:** mechanism and assembly motion checks across joint travel (revolute, prismatic and ball joints, mimic gears, closed-loop linkages, joint limits, contact/friction, joint reaction forces and assembly insertion/fit), parallel batch evaluation of heterogeneous mechanism candidates in design studies, future robotic tending, gripper manipulation and dynamic part-seating simulation, and optional Apple Silicon playback (Steel on Metal / WebGPU).
- **Out of scope:** does not replace `harness-kinematics` (conservative machining and toolpath collision verification), [FieldCraft](18-fieldcraft.md) (structural FEA stress, deflection, modal response and static workholding/clamping distortion), or exact B-rep geometry, PMI and wall-thickness checks (`SolidCraft`, OCCT, the Rust STEP reader, `Specify PMI` and `runout`).
- **Limits and gating:** `SolverSteel` is marked experimental in Newton 1.8 and targets NVIDIA CUDA (with a separate Metal build for Apple Silicon), so adoption is deferred until mechanism records exist and the solver API stabilizes. When wired in, it runs as a pinned, sandboxed worker checked against known-answer scenes; its results are recorded as simulated evidence only, never decide or gate release on their own, and physical builds and measurements still close the loop.

## Drawings

Requirements stay in the model. A drawing is an output generated from the revision, with a list of what it could not state, following Draftwright's approach. Draftwright itself is AGPL, so we would not link it.
