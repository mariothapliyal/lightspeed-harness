---
title: "Code review: camlib"
status: Current
last_updated_utc: "2026-12-10"
---

# camlib

| | |
|---|---|
| Source | [stevecad/camlib](https://github.com/stevecad/camlib) |
| Commit reviewed | `0251488093ff628371470387089e6d6b69d81722` |
| Licence | MIT |
| Language | Rust engine (about 74,000 lines in `src/`), Python API, PyO3 bindings |
| What we ran | The Rust test suite: 513 passed, 5 ignored, in about 4 minutes. Python tests and examples were not run. |
| Decision | **Adopt the design. Evaluate the code as the CAM core behind an isolation boundary.** Superseded on 2026-12-10: Mario archived the in-house machining engine ([Vendor CAM and handoff](../../20-vendor-cam-and-handoff.md)), so this role has lapsed. |

## What it is

A headless CAM engine for 3-axis milling, turning and plasma/laser cutting. It plans toolpaths, simulates stock removal move by move, checks its own output and writes G-code through postprocessors. Its README says it is experimental and that its toolpaths and G-code have not been proven on real machines.

It is the single most relevant code base in the archive for the manufacturing half of our harness, because it was built around one rule: "camlib drives real machine tools, so it must not be wrong."

## How a run flows

1. **Declare.** `camlib.jobs.Job(id, revision, setups)`. A setup holds stock, fixtures, tools, a machine and operations.
2. **Compile.** `Job.compile()` produces a manifest. Its canonical bytes are hashed with SHA-256, and that digest identifies the run.
3. **Run.** A separate process, `cam-sim-stream`, plans the operations and streams moves. Every move carries the stock it removes and its check results.
4. **Receive.** Stock receivers check each frame again before committing it.
5. **Keep.** `RecordedRun`, `Player` and checkpoints give replay, seek, pause, cancel, save and reopen.
6. **Post.** `Job.post_nc` writes G-code. The posted text is then decoded by independent code, compared with the planned motion and replayed through stock verification.
7. **Gate.** Export is refused while any finding is unaccepted or any result is uncertain.

## Architecture decisions

`docs/DECISIONS.md` records 17 decisions. The ones that matter most to us:

| Decision | Why it matters for Lightspeed |
|---|---|
| Headless engine, no UI in the repo | The engine stays testable. Our UI, agents and customer portal are all just callers. |
| Rust engine with an ordinary Python API | Fast core, easy scripting. Agents can write Python jobs. |
| One `Setup` and one stream for every machine type | Mill, lathe and laser share one contract, so adding a machine type does not fork the harness. |
| No assumed machine, tool or cutting data | There is no default machine, feed or speed. A missing value is an error, not a guess. |
| Refuse rather than approximate | No silent fallback. A refusal names the problem and the fix. |
| Independent verification, including decoding posted output | The checker does not trust the code it checks. |
| Export gate on check results | Unsafe output cannot leave by accident. Acceptances are explicit and recorded. |
| Stock held as certain and possible bounds | Uncertainty is a first-class value, not hidden. |
| Wear compensation is controller compensation | The path does not change for tool wear. |
| No arbitrary count caps | Only transport limits. |
| Public benchmarks with frozen geometry | Performance claims come from measurement. |
| Correctness before optimisation | |
| Multi-axis waits for stock and kinematics foundations | 4/5-axis is not half-added. |

## What works

- The declare, compile, stream, verify, post, decode, gate pipeline exists end to end and is covered by a large test suite that passes.
- Machine definitions state dialect, units, precision, limits, tools and capabilities.
- Three stock models: height field, tri-dexel and turning.
- Checks cover fixtures and protected parts, stock contact, machine limits, leftover material, gouges and comparison with the target.
- Examples refuse export unless run with `--accept-unchecked-machine`, and the agent instructions require confirming that refusal leaves no NC file.

## What does not work, or is not proven

- **No real machine has run its output.** This is the README's own warning.
- **No 4-axis or 5-axis.** Our ToolDance X1 has a 5-axis kit, so camlib cannot cover it today.
- **No machine connection.** It writes files only. Sending a program is our job.
- **No CAD kernel and no STEP parsing.** Geometry comes from the caller, optionally through a CadQuery adapter.
- **It cannot know the physical setup.** Work offsets, tool lengths and clamp positions are premises. A probing cycle records a premise; it does not feed the measured value back.
- **A straight rapid check does not cover a controller's dog-leg rapid.**
- **Tolerance proof has a floor.** G-code decimal places, tessellation error, stock cell size and chord error all limit it. Different CadQuery/OCP versions can tessellate the same solid differently.
- One squashed public commit, one maintainer, pre-1.0, with a stated "no legacy code before 1.0" policy. The API will change.

## Lessons for the Lightspeed harness

1. Make the **job manifest and its digest** the unit of identity. Quote, schedule, program and inspection record all point at it.
2. Build the **release gate into the export path**, so it cannot be skipped by a prompt.
3. **Decode what you post.** A postprocessor is not trusted until an independent reader agrees with the plan.
4. **Declare machines, never assume them.** This is the same idea as an MHS capability declaration.
5. Keep **display data and verification data separate.** A rendering proves nothing.
6. Record **what is proven and what is not** in the product's own documents.
7. Their agent workflow is worth copying: one issue per change, claim before starting, tests that fail without the change, never weaken a test to pass.
