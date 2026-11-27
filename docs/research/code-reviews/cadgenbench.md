---
title: "Code review: CADGenBench"
status: Current
last_updated_utc: "2026-11-27"
---

# CADGenBench

| | |
|---|---|
| Source | [huggingface/cadgenbench](https://github.com/huggingface/cadgenbench) |
| Commit reviewed | `33304cf771fc5639144b1df9611e347251052cf8` (leaderboard Space source: `06ba2de266ba0e7886cb51abda2ba48298af80ca`) |
| Licence | Apache-2.0 |
| Language | Python 3.12+ |
| What we ran | Nothing. The geometry dependencies are heavy. Findings come from reading code and docs. |
| Decision | **Adopt the scoring ideas. Use it as one outside benchmark. Build our own on top.** |

## What it is

A benchmark for AI systems that produce mechanical CAD. Two tasks: generate a part from an engineering drawing, and edit an existing STEP file to a requested change. It does not care which tool made the part: a submission is one `output.step` per sample. The ground truth is held privately and scoring runs on the leaderboard server.

## How it scores

```
cad_score = 0                                                      if the solid is not valid
cad_score = 0.4·shape + 0.4·interface + 0.2·topology               otherwise
```

| Part | Question it asks |
|---|---|
| Validity (gate) | Is it a watertight, meshable solid? |
| Shape similarity | Does the bulk geometry match? |
| Interface match | Does it bolt up to the same fixture? |
| Topology match | Same components, holes and voids? |

Design choices worth copying:

- **Validity is a gate, not a weighted term.** An invalid solid scores zero.
- **Interface is scored separately from overall shape.** A part can look right and still not fit.
- **Editing is scored against the unchanged input.** Doing nothing scores zero, not high.
- **Alignment is deterministic.** The candidate is rotated and moved, never scaled, from a pool of 25 start poses refined by ICP, with a fixed tie-break.

## The baseline agent

`src/cadgenbench/baseline/agent.py` (970 lines) is a plain loop: the model writes Python (build123d or CadQuery), the harness runs it in a subprocess, validates and renders the STEP, and feeds back output, validation and images until the model signals it is done.

Budgets sit in one file, `default_config.yaml`, which is also the source of the command-line defaults:

| Setting | Value |
|---|---|
| Temperature | 0 |
| Tokens per call | 16,384 |
| Total tokens | 1,000,000 |
| Iterations | 1,000 ("wall-clock timeout is the real guardrail") |
| Wall clock | 1,800 s |
| Script timeout | 120 s |
| Model call timeout | 300 s |

## What it does not cover

- No tolerances, GD&T or PMI.
- No measure of whether the feature tree is editable or the design intent survived.
- No manufacturability, cost or machining.
- The baseline runs model-written Python in a subprocess with a timeout. That is not a sandbox.
- The archive screenshot shows a leaderboard entry "SMC Harness v1.2 + Fable 5.2 Max" at 0.866. We found no public source for that harness, so its claimed design is unverified.

## Lessons for the Lightspeed harness

1. **Gate first, score second.** Invalid geometry, failed verification or a failed safety check is a zero.
2. **Score fit separately from shape.** For machined parts, mating features and datums matter most.
3. **Always score an edit against "do nothing".**
4. **Keep some ground truth private**, so scores cannot be tuned to it.
5. **Pin every budget in one config file** and record it with every result.
6. Our own benchmark must add what this one lacks: tolerances, machinability on our declared machines, cycle time, cost and inspection results.
