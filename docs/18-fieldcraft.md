---
title: "Harness: FieldCraft analysis"
status: Approved
last_updated_utc: "2026-12-20"
---

# FieldCraft analysis

**Status: approved by Mario on 2026-12-01, with the defaults below.** Mario's instruction: plan for FieldCraft as a mature, proven product by the time the X1 machines arrive (March 2027), not as a young tool. Steps 1 to 3 (the worker, its known-answer cases, simulated trials of a declared block and the advisory thin-section DFM check) are built in `python/lightspeed_agent/fieldcraft.py`; the rest is design only. One spike was run by hand (below); everything else comes from reading FieldCraft's documentation and roadmap at commit `255ba9b` and its v0.9.0 release.

[FieldCraft](https://github.com/tangency-labs/fieldcraft) is an open-source finite element, heat transfer and lattice Boltzmann flow application in pure Rust, from the team behind SolidCraft. It is MIT or Apache-2.0. It opens STEP, meshes it (tet4, tet10, hex), solves linear static, frequency, nonlinear static, buckling, heat and explicit dynamics with its own solvers, and is driven by the same commands from a CLI, scripts and an MCP server. Every solver capability is checked against closed forms and published benchmarks; its oracle reports 500 of 510 quantities passing in 120 cases ([oracle](https://github.com/tangency-labs/fieldcraft/blob/develop/docs/oracle.md)).

The harness has no structural analysis today. `crates/harness-cutting` estimates tool tip deflection with a stepped-cantilever formula; nothing estimates how the **part** or its **workholding** moves under the cut. FieldCraft fills that gap. It starts as simulated evidence and becomes a planning input and a gate once X1 cuts confirm it.

## Use

| Where | What FieldCraft computes | What it becomes in the harness |
|---|---|---|
| [R&D harness](16-rnd-harness.md) | Deflection, stress and natural frequencies of the part and fixture under the declared cut; later harmonic response, thermal growth and parameter studies | A **simulated** trial source beside `simulate-stock`, so experiments on wall finishing, step-down, stock left, tool choice and fixture layout run now, and are re-run as measured trials on the X1 |
| DFM checks ([phase 2](08-customer-agents.md#phase-2-shop-data-and-quotes), then phase 4) | Thin-wall and thin-floor deflection under the peak cutting force from `harness-cutting`; frequency response near the tooth-passing frequency | A finding with its numbers. Advisory until qualified, then **blocking** when the predicted deflection exceeds the feature's tolerance |
| Workholding in the job manifest ([phase 4](06-cam-and-verification.md)) | Vise and clamp contact with friction, clamping distortion, part slip and the stiffness at each fixture point | A checked fixture plan: clamp force, positions and the predicted distortion on release |
| Machining engine planners ([multi-axis engine](15-multi-axis-engine.md)) | Allowed step-down and stock left per wall from the deflection limit; finishing order on thin features | Strategy parameters chosen from FieldCraft results instead of fixed rules of thumb |
| Closing the loop (phase 7) | The same model with measured spindle load and inspection data | Measured versus predicted deflection recorded per job, feeding the R&D verdict rule |

Every result is stored as a hashed artifact with the FieldCraft version, the binary's SHA-256, the mesh settings and the full command script, so a trial or finding can be replayed.

## How it connects

- **Agent side, not linked into the hub.** A Python worker in `python/lightspeed_agent` runs a pinned `fieldcraft-cli mcp` over stdio, as the [SolidCraft edit worker](../python/README.md#solidcraft-edit-worker) runs `solidcraft-cli`: binary hash checked before running, `--automation-read-root` and `--automation-write-root` limited to the job folder, `max_dofs` lowered, a wall-clock timeout, no network. The Rust hub only stores and replays what the worker returns. This keeps FieldCraft's release cadence, GPU and UI dependencies and SolidCraft kernel out of the hub's build, and lets the pin move as new capabilities ship.
- **Faces are chosen by geometry, not by name.** FieldCraft names imported STEP faces `F1:face:0`, `F1:face:1`, … in file order. These are not stable across revisions, so the worker picks faces from the harness's own feature records (normal and centroid) and checks them with `geometry.centre` before building sets.
- **Loads come from the harness.** Cutting force from `harness-cutting`, material from the declared material record, supports from the job manifest's fixtures. FieldCraft gets no defaults.
- **Our own oracle first.** Before any result is recorded, the worker passes harness test cases with closed-form answers (a cantilevered wall, a clamped plate, a cantilever's first frequency) and a mesh-refinement check that the reported number has converged.

## FieldCraft capabilities we plan around

The plan assumes these land upstream by March 2027. Each harness step that needs one is built behind a capability check: it runs when the pinned FieldCraft reports the command, and the work before it does not wait.

| Capability | FieldCraft milestone | Harness use | Today |
|---|---|---|---|
| Linear static, frequency, buckling | M4, done | Wall and floor deflection, first modes | Available, used in the spike |
| Nonlinear implicit core | M15, in progress | Large clamp loads, plastic clamping marks | Solids, plasticity done |
| Contact and friction | M7, planned after M15 | Vise jaws, clamps, part slip | Explicit contact started; implicit planned |
| Harmonic response and damping | M16, planned | Frequency response at the tooth-passing frequency, for chatter-prone walls | Complex solver started |
| Steady and transient heat, thermal stress | done | Thermal growth during long cuts | Available |
| Design studies (parameter sweeps) | M22, planned | Sweep wall thickness, clamp force or step-down in one call | First slice in progress |

## Gates

A FieldCraft result becomes a gate in two stages, following [the release gate](09-safety-and-release.md#the-release-gate) and the R&D verdict rule:

1. **Advisory** until the phase 5 test part is cut on an X1 and measured.
2. **Blocking** for a check once its measured deflections fall inside the stated tolerance of the prediction across the R&D experiment's trials. A check that fails qualification stays advisory.

These stages are for the shop floor: programs and the release gate. Product gates are separate. Mario decided on 2026-12-20 that a simulated FieldCraft result may pass the `concept` and `prototype` product gates when it is clearly labelled simulated ("Allow, labelled simulated"); `pilot` still needs measurement ([maturity gates](19-product-development.md#maturity-gates-and-change)).

Customer agents see the findings and their numbers, never FieldCraft itself.

## Spike (run by hand, not committed)

FieldCraft v0.9.0 Linux CLI (`fieldcraft-0.9.0-linux-x86_64.tar.gz`, SHA-256 `f8b3b434…0693dd7`, checksum file verified), driven over MCP on the harness fixture [`l_bracket.step`](../crates/harness-geometry/tests/fixtures/l_bracket.step): 60 × 25 × 50 mm, 8 mm legs, 6061 aluminium (E 69 GPa, ν 0.33). Base underside fixed, 100 N along X on the top of the upright leg, tet10 with 2 mm target size (15,349 elements).

| Quantity | FieldCraft | Hand estimate (rigid-root cantilever, 42 mm) |
|---|---|---|
| Maximum displacement | 0.0439 mm | 0.0346 mm (bending and shear) |
| First natural frequency | 3,093 Hz | 3,702 Hz |
| Reaction total | −100.000 N | −100 N |

FieldCraft's leg is softer than the rigid-root estimate, as expected when the base flexes at the root. Mesh, static solve and frequency solve each took under 4 s. No convergence study was run, so these numbers are not a reference.

Not used: lattice Boltzmann flow, explicit impact and the Abaqus, Nastran and LS-DYNA deck writers have no harness use.

## Order

Each step is one pull request with tests, after the R&D work in flight, one session at a time. Steps 1–5 need no machine, so the harness is ready to qualify against X1 cuts when they arrive.

1. **Worker and oracle.** Pinned, hash-checked `fieldcraft-cli` worker with a capability check; closed-form cases (cantilevered wall, clamped plate, a cantilever's first frequency) and a mesh-refinement check as tests.
2. **Simulated R&D trial.** `python -m lightspeed_agent.fieldcraft simulate <id> --arm <arm> <fea.json>`: declared revision, feature or fixture (a box), material, force and supports in; deflection, peak von Mises and first frequency recorded as a simulated trial through the hub. The block must be the one the arm names, one not yet solved on that arm, and the same case as the other arms are solved for ([evidence is counted once](16-rnd-harness.md#evidence-is-counted-once)). It runs on the agent side because FieldCraft is not linked into the hub. Before it records results, the known-answer cases run on tet10 as well as hex20, check peak and bending stress, and compare signed deflections. Before step 3, a clamped thin-floor case is added and experiments may not use peak stress, which is not mesh-converged, as a primary metric or limit. The same run can instead be stored for a product: `python -m lightspeed_agent.fieldcraft structure <product-revision> <fea.json>` runs the known-answer cases, stores the report, and asks the hub to read it as a structural record for that part of the product revision ([product development, step 8](19-product-development.md#built-so-far)). That path was tested with the stand-in engine only ([limits of proof](19-product-development.md#limits-of-proof)).
3. **DFM finding.** The phase 1 reader reports thin sections (`thin_sections` on the geometry report and in `inspect_geometry`'s result; [how they are found](05-geometry-and-cad.md)). `python -m lightspeed_agent.fieldcraft dfm` opens the uploaded STEP part itself in FieldCraft, holds it on its lowest flat faces (a round base too: a face whose corners and area centroid all lie at the lowest Z, bounded by the circle of its widest round rim, so a hole off its centre does not shift it; a face with no round rim takes the circle round its centroid; a round floor or web above the base is found the same way, so it is pushed and its support seen), and pushes the declared peak cutting force on a tool-sized patch of each section's face in turn, split out of the face at the section's free edge with `geometry.face.split`, so a fin or wall held at its foot is pushed at its tip as a cutter would push it (a 2 × 5 × 40 mm fin moves about 7.6 mm under 100 N, where spreading the force over the face read 1.5 mm). The meshes are tet10, fine on the section's faces and coarser elsewhere. The fine size is a twelfth of the thickness or of a quarter of the narrower span, whichever is larger, since a thin plate's bending is carried by its span; a small piece the reader split off a slanted or L-shaped plate is sized by the plate's widest piece, since the fine mesh covers the plate's whole faces (the gusset's five pieces solve in about 250 s, not 525 s); away from the section the mesh is never finer than on the 6-division mesh. With these, a 1 mm wall 20 mm square and a 1 mm floor 30 mm square both solve and converge within 1%. Each section is solved on the two finest of 12, 9, 6, 4, 3 and 2 divisions of that size that FieldCraft takes; one past the solver's limits or the timeout steps down to the next, on a fresh FieldCraft process, and the section is reported as not checked only when fewer than two solve. A deflection is converged when its two meshes differ by at most 1% or by at most a micrometre, which no machining decision turns on (under a declared tolerance, by at most a tenth of it, if that is less), and the finer one is farther from the tolerance than the meshes are from each other, so a finer mesh could not cross it; a pair reached past a finer mesh that ran out of time is never converged, since that mesh fits the solver and could have shown otherwise, while one past meshes too big for the solver's limits is the finest it can check. The finding says which finer mesh did not solve (`finer_unsolved`). A section resting on the held base, or whose only flat face is that base, is skipped, and one FieldCraft cannot solve or probe is reported as not checked, never as a failure of the run. The reader's sections only say where to push and probe; the deflection comes from the whole part, so round, slanted, grooved and thick sections are solved as they are rather than as the reader's rectangles. The clamped-floor known answer is plate theory, which holds only for floors whose span is at least 20 times their thickness; it checks the solver, not the finding. The finding is simulated and advisory: it never blocks or releases a program until step 6 qualifies it, and nothing gates on `thin_sections`. Not checked yet, and listed in every finding: drafted, inclined and cylindrical walls, and anything else the reader does not report. The hub refuses an experiment that uses peak stress, which is not mesh-converged, as its primary metric or a limit when it is opened.
4. **Workholding model.** Fixtures from the job manifest as supports now, as contact pairs with friction when FieldCraft ships M7.
5. **Planner inputs.** Step-down and stock-left limits per wall from the deflection limit; harmonic response when M16 ships.
6. **Qualify on the X1** (March 2027). Cut and measure the phase 5 test part; checks that pass become blocking.

## Decisions

| Question | Decision |
|---|---|
| First experiment it serves | Thin-wall finishing (deflection against step-down and stock left) |
| Pin policy | Pin a release; move it only through a pull request that re-runs the oracle cases |
| Rust link instead of the CLI worker, once FieldCraft publishes its crates | Keep the worker; revisit at phase 5 |
