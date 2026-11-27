---
title: "Harness: CAM and verification"
status: Current
last_updated_utc: "2026-11-27"
---

# CAM and verification

This is where a mistake costs a cutter, a spindle or an injury. The design follows camlib closely because it is the only code in the archive built around that fact.

## Pipeline

| Stage | Output | Gate |
|---|---|---|
| 1. Declare | Job manifest: revision, machine profile, stock, fixtures, tool assemblies, operations, feeds and speeds | Every value present. No defaults. |
| 2. Compile | Canonical manifest and its digest | Deterministic: same inputs, same digest |
| 3. Plan | Toolpaths per operation | Planner refuses what it cannot do exactly |
| 4. Simulate | Stock state after every move | Each move checked as it is produced |
| 5. Verify | Findings: collisions, gouges, limits, leftover material, target comparison | No unaccepted finding |
| 6. Post | Machine program for a declared controller dialect | Only words the controller needs |
| 7. Decode | Motion recovered from the posted text by independent code | Matches the plan within stated tolerance |
| 8. Re-verify | The decoded motion replayed through stock checks | Same result as stage 5 |
| 9. Export | Program plus setup sheet plus evidence bundle | Refused unless stages 1 to 8 passed for these hashes |

## Rules

1. **No assumed machine, tool or cutting data.** If the manifest lacks a tool length or a feed, the job does not compile.
2. **Refuse rather than approximate.** No check is relaxed to get a pass.
3. **The post is not trusted.** The decoder is separate code.
4. **Uncertainty is carried.** Stock is held as "certainly present" and "possibly present". A check that cannot decide returns "uncertain", which blocks export like a failure.
5. **Display is not proof.** An animation or a rendering never counts as verification.
6. **Acceptances are explicit.** A person may accept a specific finding; the acceptance is recorded with their name and the hash it applies to.

## What verification can and cannot prove

| Can prove (within stated tolerance) | Cannot prove |
|---|---|
| The planned moves do not hit declared fixtures or protected surfaces | That the real fixture is where the manifest says |
| The planned moves stay inside declared machine limits | That real work offsets and tool lengths match |
| The stock ends close to the target | That the real stock matches the declared stock |
| The posted program matches the plan | How a real controller handles rapids, look-ahead or modal state it was not modelled for |

The right-hand column is closed by the device layer and by physical steps: probing, tool measurement, setup confirmation and a first-article inspection. See [Safety and release](09-safety-and-release.md).

Stated tolerance has a floor set by program decimal places, mesh error and stock cell size. The evidence bundle reports that floor.

## Engine choice

| Option | Licence | For | Against |
|---|---|---|---|
| camlib | MIT | Built for verification; 513 tests pass here; Python API; 3-axis milling, turning, laser | Experimental; unproven on machines; no 4/5-axis; one maintainer |
| FreeCAD CAM | LGPL | Many operations and about 45 post scripts; some rotary support | Tied to the FreeCAD document; no independent verification |
| OpenCAMLib | LGPL-2.1 | Well-defined cutter-location primitives | Primitives only |
| Commercial CAM | Paid | Mature 5-axis | Cost, lock-in, hard for agents to drive |
| Write our own | Ours | Full control | Years of work |

**Proposal:** build the pipeline contract above as ours. Put camlib behind it for 3-axis first, pinned to a commit, and qualify it on our machines. Use FreeCAD CAM or OpenCAMLib as offline comparators. Treat 5-axis as a later phase needing either camlib's planned multi-axis work, a commercial engine behind the same contract, or our own development.

This means the 5-axis kit on the first ToolDance is **not covered** by the first version of the harness.

## Qualifying a machine and post

A machine profile and its post are untrusted until they pass, in order:

1. Decoder agreement on a fixed set of test programs.
2. A dry run in air with a person at the machine.
3. Cutting a standard test part in soft material.
4. Measuring that part and recording the result against the profile.

Each step produces evidence stored against the profile version. A changed profile or post goes back to step 1.

## Feeds, speeds and tool life

Cutting data is declared per tool, material and machine, with its source: maker's data, our own trial, or inferred. Measured results from MHS (spindle load, cycle time, tool wear) and inspection update the data through a reviewed process, not automatically. The Quoting-engine's learning modules already separate real from simulated evidence; this extends that.
