---
title: "Harness: roadmap"
status: Current
last_updated_utc: "2026-12-10"
---

# Roadmap

Phases are ordered by dependency and each ends with a proof, not a date. Durations depend on who is building and are not estimated here.

The harness is a standalone product in its own repository.

Its place in Lightspeed OS is fixed: **the harness runs first, the job is costed from the harness's output, and then everything is scheduled.** Job costing and scheduling consume the harness's output through contracts: the quote estimate first, and the recorded program's cycle time once a person has made the program in vendor CAM. The harness no longer produces a verified machining plan ([Vendor CAM and handoff](20-vendor-cam-and-handoff.md)).

## Phases

Phases 0–2 are built and tested. Phase 1 reads STEP (planes and cylinders) and STL in-process rather than through an OCCT worker; drawing and PDF intake are not built. Phase 2 implements [shop declarations, DFM, options and quotes](08-customer-agents.md#phase-2-shop-data-and-quotes) in `crates/harness-core`, serves the customer tools in `crates/harness-gateway`, and adds staff commands and server launchers in `crates/harness-cli`.

The workspace tests were run on the rebased phase 2 implementation at `9245a07`. The [MCP exit proof](../crates/harness-gateway/tests/exit_proof.rs) exercises a blocking finding, quote refusals with callable recovery hints, revised geometry, hand-calculated quotes, and voiding the earlier quote. HTTP tests exercise [bearer authentication and tenant isolation](../crates/harness-gateway/tests/http.rs) and [progress while another tenant waits on a lock](../crates/harness-gateway/src/http.rs). These are software tests, not evidence from a real machine or a live model.

| Phase | Build | Exit proof |
|---|---|---|
| **0. Foundations** | Artifact store, revision graph, event log, command router with the standard result shape, tenant field on every record | A file goes in, gets a hash and revision, and every action on it is replayable from the log |
| **1. Understand a part** | Geometry worker (validity, measure, features), render tool, requirement records, intake reader, stand-in model tests | Fixed set of parts measured correctly against hand maths and a second method |
| **2. Advise and quote** | DFM against declared machine profiles, options with estimated cost effects, quotes bound to revision hashes, customer MCP and HTTP | A scripted outside agent submits a part, gets findings, tries a change and receives a quote that changes correctly |
| **3. Edit** | Typed edit commands and scripted CAD on SolidCraft in a sandbox, predict-then-measure, checkpoints, subagents | Agent task suite passing on two different models |
| **4. Hand off and release** | Handoff package for a revision, program records for programs a person makes in vendor CAM, and the release gate that checks records exist ([Vendor CAM and handoff](20-vendor-cam-and-handoff.md)). The in-house machining engine that this phase used to hold was archived on 2026-12-10 | A program with a missing record is refused delivery; one with every record is accepted; both shown against a simulator |
| **5. First machine** | Machine profile for one mill, adapter (file drop first), qualification steps, setup confirmation, run records | A standard test part programmed in vendor CAM, cut, measured and linked to its program record |
| **6. Multi-axis** | Archived with the engine on 2026-12-10. Multi-axis programs come from vendor CAM through phases 4 and 5. The archived plan is in [Multi-axis machining engine](15-multi-axis-engine.md) | None |
| **7. Close the loop** | Inspection records, measured data back into limits and cutting data, quote-versus-actual | Yield and quote accuracy reported from real jobs |
| **8. Customer ordering** | Identity, mandates, order confirmation, status, hand-over to a person | An outside agent places and tracks a real order end to end |
| **9. Widen** | Second machine type, turning, further adapters, autonomy levels above A1 (not reachable under today's release gate; see [Safety and release](09-safety-and-release.md#earning-autonomy)) | The fixed suite passes on a second machine profile |

Evaluation, security controls and the ratchet run through every phase.

The [first three steps of the archived machining engine](15-multi-axis-engine.md#build-order) are built as library components. That code is frozen and no later step will be built. Phase 4 is not started.

The [R&D harness](16-rnd-harness.md) runs alongside the phases. Its records and verdict rule are built on phase 0. It has stock-model trials from the frozen engine code, and it gains part and fixture deflection from [FieldCraft](18-fieldcraft.md) and measured trials from phase 5. No planner of ours will read its practices; a person doing CAM can.

[Product development](19-product-development.md) also runs alongside the phases. Its steps 1 to 10, 3b and both halves of step 11 (the gateway tools and the Mac app Products screens) are built; steps 12 and 13 are not started. [Built so far](19-product-development.md#built-so-far) lists what exists and [Limits](19-product-development.md#limits) lists what it does not do; no real model and no real FieldCraft run has been used ([limits of proof](19-product-development.md#limits-of-proof)). The design worker contract and its macOS sandbox are the first piece of phase 3's scripted CAD. Its first four steps (products and bills of materials, sourcing and cost, builds, product requirements) need only phases 0 to 2 and the run ledger. Design submissions need the phase 3 sandboxed CAD worker, assembly checks need an exact-geometry worker, and a first real product needs a machine or an outside supplier.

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
| Machining engine: 3-axis, 4-axis, 3+2 and 5-axis | **Archived** (Mario, 2026-12-10). Built code kept, frozen | The ToolDance X1 has its own CAM software; see [Vendor CAM and handoff](20-vendor-cam-and-handoff.md) |
| CAM | **Use the machine maker's CAM**, operated by a person: ToolDance Studio for the X1 (Mario, 2026-12-10) | The harness does everything on the CAD side, and the finished part goes to Studio |
| camlib | **Learn**. Its role as a 3-axis comparator lapsed with the engine | Best verification design found; MIT |
| Model runtime | **Adopt** providers and local runtimes behind slots | Swappable by rule |
| Protocols | **Adopt** MCP, STEP AP242, MTConnect, OPC UA | Open standards at the edges |
| Backplane, Draftwright, FreeCAD CAM | **Learn** | Patterns; licence or maturity limits. FreeCAD CAM's comparator role lapsed with the engine |
| FieldCraft (FEA) | **Adopt** for part and fixture analysis, agent side, planned as mature by March 2027 | Pure Rust, MIT or Apache-2.0, verified against closed forms and benchmarks; simulated evidence first, gates once X1 cuts qualify it |
| runout (geometry verification) | **Adopt** as an independent, advisory check beside the Rust STEP reader (Mario, 2026-12-07). The machining verifier it was also to sit beside was archived on 2026-12-10 | Apache-2.0, Python, runs on CPU without a GPU; checks clearance, swept removal and wall thickness on a triangle mesh, so its accuracy follows the tessellation; v0.1.0, so pinned and never the only check |
| Specify PMI (manufacturing intent) | **Adopt** as the AP242 PMI worker, built to production grade (Mario, 2026-12-07) | Apache-2.0, pure Rust, deterministic; reads and writes AP242 semantic PMI, with a CLI, a JSON-lines host and an MCP server. v0.4.0 with one maintainer, so pinned, read back after every write and cross-checked against the hub's reader |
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
| The harness does not check the programs it releases | The release gate requires the vendor's simulation result, a dry run in air and a named person's sign-off; the docs say plainly that this is not independent verification |
| A person must program every job in vendor CAM | Planned: a screen-control agent takes that seat one class of part at a time, after passing [reference cases](20-vendor-cam-and-handoff.md#the-test) made from a person's work; a named person still signs each release |
| ToolDance Studio is unproven: the X1 has not shipped, and by ToolDance's own statement automatic 3+2 programming does not exist yet | Qualification by cutting and measuring a test part; a person programs each job |
| Multi-axis errors are costly on a real machine | Qualification by cutting and measuring; a dry run in air before a first cut; people at the machine |
| SolidCraft's kernel is young, and imported STEP has no feature history | Pinned versions; every edit checked against a prediction by OCCT and the STEP reader before it is recorded (today the edit worker has two edit kinds on native parts, and the reader measures planes and cylinders only, so other faces rest on OCCT); our own identifiers and "reference changed" findings |
| Scope is large for a small team | Each phase ends in a demonstrable proof and is useful on its own |
| Models change quickly | Slots, evaluation sets and a second model kept passing |
| Safety incident | Gates in code, people at the machine, autonomy earned by evidence |
| Licence mistake | Licence check in CI; legal review before shipping any LGPL, GPL or AGPL component |
