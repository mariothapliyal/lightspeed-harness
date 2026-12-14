---
title: "Harness: roadmap"
status: Current
last_updated_utc: "2026-12-15"
---

# Roadmap

Phases are ordered by dependency and each ends with a proof, not a date. Durations depend on who is building and are not estimated here.

![The roadmap: ten phases with their proofs and build status, the tracks that run alongside, what comes next and what is not proven](assets/roadmap.svg)

The drawing shows what was merged on `main` on 2026-12-10. The tables below are the source; when they change, the drawing is redrawn.

The harness is a standalone product in its own repository.

Its place in Lightspeed OS is fixed: **the harness runs first, the job is costed from the harness's output, and then everything is scheduled.** Job costing and scheduling consume the harness's verified plan (operations, setups, tools, stock and cycle times) through contracts.

## Phases

Phases 0–2 are built and tested. Phase 1 reads STEP (planes and cylinders) and STL in-process rather than through an OCCT worker; drawing and PDF intake are not built. Phase 2 implements [shop declarations, DFM, options and quotes](08-customer-agents.md#phase-2-shop-data-and-quotes) in `crates/harness-core`, serves the customer tools in `crates/harness-gateway`, and adds staff commands and server launchers in `crates/harness-cli`.

The workspace tests were run on the rebased phase 2 implementation at `9245a07`. The [MCP exit proof](../crates/harness-gateway/tests/exit_proof.rs) exercises a blocking finding, quote refusals with callable recovery hints, revised geometry, hand-calculated quotes, and voiding the earlier quote. HTTP tests exercise [bearer authentication and tenant isolation](../crates/harness-gateway/tests/http.rs) and [progress while another tenant waits on a lock](../crates/harness-gateway/src/http.rs). These are software tests, not evidence from a real machine or a live model.

| Phase | Build | Exit proof |
|---|---|---|
| **0. Foundations** | Artifact store, revision graph, event log, command router with the standard result shape, tenant field on every record | A file goes in, gets a hash and revision, and every action on it is replayable from the log |
| **1. Understand a part** | Geometry worker (validity, measure, features), render tool, requirement records, intake reader, stand-in model tests | Fixed set of parts measured correctly against hand maths and a second method |
| **2. Advise and quote** | DFM against declared machine profiles, options with estimated cost effects, quotes bound to revision hashes, customer MCP and HTTP | A scripted outside agent submits a part, gets findings, tries a change and receives a quote that changes correctly |
| **3. Edit** | Typed edit commands and scripted CAD on SolidCraft in a sandbox, predict-then-measure, checkpoints, subagents | Agent task suite passing on two different models |
| **4. Plan and verify** | Job manifest, our machining engine with five-axis foundations from the start (kinematics, stock model, verifier) and 3-axis strategies, post and independent decode, export gate | Frozen jobs produce the expected findings; a bad job is refused; no program exports without evidence |
| **5. First machine** | Machine profile and post for one mill, adapter (file drop first), qualification steps, setup confirmation, run records | A standard test part cut, measured and linked to its manifest |
| **6. Multi-axis** | Access analysis, 4-axis indexed, 3+2, 4-axis continuous, simultaneous 5-axis, in the order set out in [Multi-axis machining engine](15-multi-axis-engine.md) | Test parts cut and measured in each mode |
| **7. Close the loop** | Inspection records, measured data back into limits and cutting data, quote-versus-actual | Yield and quote accuracy reported from real jobs |
| **8. Customer ordering** | Identity, mandates, order confirmation, status, hand-over to a person | An outside agent places and tracks a real order end to end |
| **9. Widen** | Second machine type, turning, further adapters, autonomy levels above A1 | The fixed suite passes on a second machine profile |

Evaluation, security controls and the ratchet run through every phase.

The [first three multi-axis engine steps](15-multi-axis-engine.md#build-order) are built as library components. Step 4's job manifest, 3-axis planner, verifier, ISO post, independent decoder and release gate are built as a library in `crates/harness-cam`, with cutting maths in `crates/harness-cutting`. Phase 4 still needs that library wired into the hub and `lsh`, and comparator runs against camlib.

The [R&D harness](16-rnd-harness.md) runs alongside the phases. Its records and verdict rule are built on phase 0. It gains simulated trials with the machining engine and part and fixture deflection from [FieldCraft](18-fieldcraft.md), measured trials from phase 5, and planners that read its practices from phase 4.

[Product development](19-product-development.md) also runs alongside the phases. Its steps 1 to 10, 3b and both halves of step 11 (the gateway tools and the Mac app Products screens) are built; steps 12 and 13 are not started. [Built so far](19-product-development.md#built-so-far) lists what exists and [Limits](19-product-development.md#limits) lists what it does not do; no real model and no real FieldCraft run has been used ([limits of proof](19-product-development.md#limits-of-proof)). The design worker contract and its macOS sandbox are the first piece of phase 3's scripted CAD. Its first four steps (products and bills of materials, sourcing and cost, builds, product requirements) need only phases 0 to 2 and the run ledger. Design submissions need the phase 3 sandboxed CAD worker, assembly checks need an exact-geometry worker, and a first real product needs a machine or an outside supplier.

[Tool management](20-tool-management.md) is the shop's record of its cutting tools: definitions, assemblies, measurements, machine loading, life and cutting data. Steps 1 to 9 are built, with the hub records, `lsh tooling` commands and a `harness-cam` bridge, and so is a Tools section in the Mac app; its decisions are pending. It needs only phase 0 and the declared machine profiles of phase 2. Phase 4's job manifest and export gate will read it, phase 5 will feed it measurements and minutes of use, and phase 7 will set cutting data and life limits from measured results ([how it connects](20-tool-management.md#how-it-connects-to-the-rest)).

[Jobs and setup sheets](21-jobs-and-setup-sheets.md) is the design for the rest of phase 4's hub wiring: job files as hub records, the `harness-cam` pipeline run by the hub, the release gate fed from hub records with no bypass, export of G-code to a file the person chooses, a setup sheet, and the Mac app screens for all of it, plus the tool forms that were `lsh` only. Step A1 of its four build steps is built on a branch: jobs are imported, run, rechecked and read through `lsh`. So are the halves of steps B (the Mac app) and C (the setup sheet) that need only A1: a Jobs section that imports, runs, stops, rechecks and reads jobs, and a setup sheet from `lsh job setup-sheet`, shown, printed and saved as PDF in the app, marked "Not released: do not run". So is step D: the forms to define cutters and holders, declare a tool capacity, record cutting data and attach evidence, so no tool record needs `lsh` now. The first two parts of step A2 are built in `lsh`: stock and fixture records in the shop, a named person's finding acceptances, approvals and qualification steps, and the release gate read (`lsh job gate`), which answers condition by condition and never returns the program text. So is export, the last part of A2, in `lsh job export`: it runs the gate again under the locks and, only when it passes, stores the program, release record, evidence bundle and released setup sheet in one commit and writes the program to the chosen file. The Mac app has the rest of step B and step C: a Gate tab, sheets for each of those records, Export G-code (only when the gate passes; `lsh` writes the file) and the stored released sheet after release, with a smoke test from import to export. A fix pass after review made a release name its shop tenant and engine revision, refused an export when the clock reads earlier than an approval, cleared a partly written file, and gave the Gate tab the hub's state of the gate now. Its decisions are pending. It needs tool management and the `harness-cam` library, both built ([build order](21-jobs-and-setup-sheets.md#build-order)). The [job editor](22-job-editor.md), steps M1 and M2, is built on branch `feat/job-editor`: a new job or the next version of one made in the Mac app and recorded through the job import, with a fix pass after review; its design is pending. Its step S, machine setups declared in the shop and offered by the editor, so a first job needs no job file, is built on branch `feat/job-machine-setups`, and so is step C, cutting numbers filled from the tool library and material force data declared in the shop and so is step O, a launch option that opens the Mac app at a page, tab and sheet for the run skill, with which the screens of S and C were looked at in Studio light and dark, and again after a fix pass after review of the three steps.

## Build, adopt or learn

| Area | Decision | Reason |
|---|---|---|
| Hub, command contracts, policy, release gate | **Build** | This is the product and the safety boundary |
| Data model, evidence ledger | **Build** | The long-term asset |
| Customer agent surface | **Build** | The pattern is proven in the quoting engine's portal |
| MHS contract, conformance suite and adapters | **Build** | Native by Mario's rule; the quoting engine's layer proves the permission ladder |
| DFM rules and machine profiles | **Build** | Our shop knowledge |
| Skills | **Build**, hand-written | Our shop practice |
| Evaluation suite | **Build**, plus CADGenBench as an outside check | No public benchmark covers machining |
| CAD engine | **Adopt** SolidCraft as the default, behind a pinned worker (Mario, 2026-12-07); OCCT through build123d kept as the independent check | Built for agents with one command set, permissive licence; the checker does not trust what it checks |
| Machining engine: 3-axis, 4-axis, 3+2 and 5-axis | **Build** | Mario's decision; no reviewed open code covers 4 or 5-axis |
| camlib | **Learn**, and use as a 3-axis comparator | Best verification design found; MIT |
| Model runtime | **Adopt** providers and local runtimes behind slots | Swappable by rule |
| Protocols | **Adopt** MCP, STEP AP242, MTConnect, OPC UA | Open standards at the edges |
| Backplane, Draftwright, FreeCAD CAM | **Learn** | Patterns, comparators; licence or maturity limits |
| FieldCraft (FEA) | **Adopt** for part and fixture analysis, agent side, planned as mature by March 2027 | Pure Rust, MIT or Apache-2.0, verified against closed forms and benchmarks; simulated evidence first, gates once X1 cuts qualify it |
| runout (geometry verification) | **Adopt** as an independent, advisory check beside the Rust STEP reader and the machining verifier (Mario, 2026-12-07) | Apache-2.0, Python, runs on CPU without a GPU; checks clearance, swept removal and wall thickness on a triangle mesh, so its accuracy follows the tessellation; v0.1.0, so pinned and never the only check |
| Specify PMI (manufacturing intent) | **Adopt** as the AP242 PMI worker, built to production grade (Mario, 2026-12-07) | Apache-2.0, pure Rust, deterministic; reads and writes AP242 semantic PMI, with a CLI, a JSON-lines host and an MCP server. v0.4.0 with one maintainer, so pinned, read back after every write and cross-checked against the hub's reader |
| Steel (rigid-body & mechanism dynamics) | **Adopt (deferred)** as a pinned, advisory motion and dynamics worker for mechanisms, heterogeneous design studies and robotic tending/manipulation (Mario, 2026-12-08) | Apache-2.0 GPU solver (`SolverSteel`) in Newton, plus an Apple Silicon Metal build; handles articulated joints, closed-loop linkages, contact/friction and mixed-morphology batches. Experimental in Newton 1.8 and GPU-bound, so deferred until mechanism definitions exist and pinned behind known-answer scenes; simulated evidence only, never replaces `harness-kinematics`, FieldCraft (FEA and static workholding) or exact B-rep checks |
| Closed products in the landscape | **Watch** | No verifiable detail |

## Engineering practice

Taken from the reviewed projects:

- Every change starts from a written issue with acceptance criteria.
- Tests come with the change and fail without it. No test is weakened to pass.
- Each rule is paired with the command that checks it.
- Main branch is protected; changes land through pull requests with green checks.
- Tests use stand-in models; real model turns need a person's go.
- Pin every dependency, engine and skill by version or commit.
- Each release states what is proven and what is not.

## Main risks

| Risk | Response |
|---|---|
| Building a multi-axis engine is a large, hard piece of work | Fixed build order where each step ends in a proof; five-axis foundations first; comparators at every step |
| Multi-axis errors are costly on a real machine | Hazard checks that block export; qualification by cutting and measuring; people at the machine |
| SolidCraft's kernel is young, and imported STEP has no feature history | Pinned versions; every edit checked against a prediction by OCCT and the STEP reader before it is recorded (today the edit worker has two edit kinds on native parts, and the reader measures planes and cylinders only, so other faces rest on OCCT); our own identifiers and "reference changed" findings |
| Scope is large for a small team | Each phase ends in a demonstrable proof and is useful on its own |
| Models change quickly | Slots, evaluation sets and a second model kept passing |
| Safety incident | Gates in code, people at the machine, autonomy earned by evidence |
| Licence mistake | Licence check in CI; legal review before shipping any LGPL, GPL or AGPL component |
