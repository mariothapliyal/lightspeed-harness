---
title: "Harness: FieldCraft analysis (proposed)"
status: Proposed
last_updated_utc: "2026-11-30"
---

# FieldCraft analysis (proposed)

**Status: proposed, not approved by Mario.** Nothing here is built in the harness. One spike was run by hand (below); everything else comes from reading FieldCraft's documentation at commit `255ba9b` and its v0.9.0 release.

[FieldCraft](https://github.com/tangency-labs/fieldcraft) is an open-source finite element, heat transfer and lattice Boltzmann flow application in pure Rust, from the team behind SolidCraft. It is MIT or Apache-2.0. It opens STEP, meshes it (tet4, tet10, hex), solves linear static, frequency, nonlinear static, buckling, heat and explicit dynamics with its own solvers, and is driven by the same commands from a CLI, scripts and an MCP server. Every solver capability is checked against closed forms and published benchmarks; its oracle reports 500 of 510 quantities passing in 120 cases ([oracle](https://github.com/tangency-labs/fieldcraft/blob/develop/docs/oracle.md)).

The harness has no structural analysis today. `crates/harness-cutting` estimates tool tip deflection with a stepped-cantilever formula; nothing estimates how the **part** or its **workholding** moves under the cut. FieldCraft can fill that gap as a source of **simulated evidence**, without becoming a gate.

## Use

| Where | What FieldCraft computes | What it becomes in the harness |
|---|---|---|
| [R&D harness](16-rnd-harness.md) | Static deflection and stress of a declared wall, floor or fixture under a declared cutting force; first natural frequencies | A **simulated** trial source beside `simulate-stock`, so experiments on wall finishing order, step-down, stock left for finishing or fixture layout can run before the X1 machines arrive |
| DFM ([phase 2](08-customer-agents.md#phase-2-shop-data-and-quotes) checks, then phase 4) | Thin-wall and thin-floor deflection under the peak cutting force from `harness-cutting`; first natural frequency against the tooth-passing frequency | An **advisory** finding with its numbers (for the spike part below: "upright leg moves 0.044 mm under 100 N; first mode 3.1 kHz"). Never a blocking check until measured cuts back it |
| Job manifest ([phase 4](06-cam-and-verification.md)) | Part stiffness at the declared fixture points; clamp distortion with clamps as fixed or prescribed-displacement supports | A note on the plan, labelled simulated, for staff to review |

Every result is stored as a hashed artifact with the FieldCraft version, the binary's SHA-256, the mesh settings and the full command script, so a trial or finding can be replayed.

## How it connects

- **Agent side, not linked into the hub.** A Python worker in `python/lightspeed_agent` runs a pinned `fieldcraft-cli mcp` over stdio, as the [SolidCraft prototype](../python/README.md#solidcraft-edit-prototype-opt-in) runs `solidcraft-cli`: binary hash checked before running, `--automation-read-root` and `--automation-write-root` limited to the job folder, `max_dofs` lowered, a wall-clock timeout, no network. The Rust hub only stores and replays what the worker returns. This keeps FieldCraft's release cadence (nightly builds, a release every few days), its GPU and UI dependencies and its SolidCraft kernel out of the hub's build.
- **Faces are chosen by geometry, not by name.** FieldCraft names imported STEP faces `F1:face:0`, `F1:face:1`, … in file order. These are not stable across revisions, so the worker picks faces from the harness's own feature records (normal and centroid) and checks them with `geometry.centre` before building sets.
- **Loads come from the harness.** Cutting force from `harness-cutting`, material from the declared material record, supports from the job manifest's fixtures. FieldCraft gets no defaults.
- **Our own oracle first.** Before any result is recorded, the worker passes harness test cases with closed-form answers (a cantilevered wall, a clamped plate, a cantilever's first frequency) and a mesh-refinement check that the reported number has converged.

## Spike (run by hand, not committed)

FieldCraft v0.9.0 Linux CLI (`fieldcraft-0.9.0-linux-x86_64.tar.gz`, SHA-256 `f8b3b434…0693dd7`, checksum file verified), driven over MCP on the harness fixture [`l_bracket.step`](../crates/harness-geometry/tests/fixtures/l_bracket.step): 60 × 25 × 50 mm, 8 mm legs, 6061 aluminium (E 69 GPa, ν 0.33). Base underside fixed, 100 N along X on the top of the upright leg, tet10 with 2 mm target size (15,349 elements).

| Quantity | FieldCraft | Hand estimate (rigid-root cantilever, 42 mm) |
|---|---|---|
| Maximum displacement | 0.0439 mm | 0.0346 mm (bending and shear) |
| First natural frequency | 3,093 Hz | 3,702 Hz |
| Reaction total | −100.000 N | −100 N |

FieldCraft's leg is softer than the rigid-root estimate, as expected when the base flexes at the root. Mesh, static solve and frequency solve each took under 4 s. No convergence study was run, so these numbers are not a reference.

## Do not use yet

- **Contact.** Implicit contact and friction are still being built upstream (milestone M7). Clamps and vises are supports, not contact pairs.
- **Cutting dynamics.** No time-domain chatter or stability-lobe prediction. A first natural frequency near the tooth-passing frequency is a warning, not a stability result.
- **Flow and explicit dynamics.** Coolant flow (lattice Boltzmann) and explicit impact have no harness use now.
- **Deck writers.** Abaqus, Nastran and LS-DYNA decks are not needed.
- **Gates.** No FieldCraft result blocks or releases a program. A practice built on it stays labelled simulated (R&D rule 3).
- **Customer access.** Customer agents never reach FieldCraft directly.

## Order

Each step is one pull request with tests. They follow the R&D work already in flight, one session at a time, and need no machine.

1. **Worker and oracle.** Pinned, hash-checked `fieldcraft-cli` worker; three closed-form cases and a mesh-refinement check as tests.
2. **Simulated R&D trial.** `lsh research simulate-fea <id> --arm <arm> <fea.json>`: declared part revision, wall or fixture, material, force and supports in; deflection, peak von Mises and first frequency recorded as a simulated trial with the script and result as evidence.
3. **Advisory DFM finding.** Thin walls and floors found by the phase 1 reader are checked against the peak force for the declared tool; the finding carries its numbers and the label "simulated, not qualified".
4. **Compare with measured cuts.** After the X1 machines arrive (March 2027): measure wall deflection on the phase 5 test part and decide, from the R&D verdict rule, whether the DFM finding may ever block.

## Decisions for Mario

| Question | Default if no answer |
|---|---|
| Adopt FieldCraft as a simulated evidence source, agent side only? | Yes, as above |
| First experiment it serves | Thin-wall finishing (deflection against step-down and stock left) |
| Pin policy | Pin a release; move it only through a pull request that re-runs the oracle cases |
