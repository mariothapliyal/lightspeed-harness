---
title: "Harness: R&D harness"
status: Current
last_updated_utc: "2026-12-07"
---

# R&D harness

The R&D harness is where agents and people run machining experiments on new strategies, tools, materials and settings, and record what worked. A result that passes becomes a **practice** the main harness can look up.

This page covers machining experiments only. Developing whole products, with text-to-CAD design, bills of materials, sourcing, builds and tests, is specified in [product development](19-product-development.md), which reuses these records for design experiments.

It is a module of this repository, not a separate product: `crates/harness-core/src/research.rs`. It uses the same hub, event log, artifact store and tenant boundary as everything else, so an experiment is traced by the same hashes as a production job.

**Status: the records, verdict rule, research commands, built-in stock-model trials and the Python agent-side runner are tested. No experiment has been run on a real machine, external simulator or live model.** The design below is proposed and is not final until Mario approves it.

## Why it is part of the harness

| Reason | Effect |
|---|---|
| The harness already forbids editing records and requires evidence | An experiment cannot be tidied up afterwards |
| Principle 1: the model proposes; deterministic code decides | An agent may design and run an experiment, but it cannot declare its own idea a success |
| Principle 11: every failure becomes a permanent test, rule or tool fix | Failed and inconclusive experiments stay on record, so the same idea is not retried blind |
| One event log per tenant | A practice names its experiment, whose trials name their evidence artifacts |

## Records

| Record | What it is | Key rule |
|---|---|---|
| **Experiment** | A question, the arms to compare, the conditions held fixed, the metrics and the pass rule | The pass rule is fixed when the experiment is opened and cannot be changed |
| **Arm** | One option under test, as named parameters. One arm is the baseline | Two arms may not have the same parameters |
| **Trial** | One run of one arm, with its numbers | A completed trial names at least one stored artifact as evidence. It is labelled measured or simulated. It carries its attempt number on its arm, counted from 1 over every trial of that arm, and each number is recorded once. One result is one trial: see [evidence is counted once](#evidence-is-counted-once) |
| **Conclusion** | Each candidate arm's numbers and verdict | Computed by the hub from the recorded trials. The caller supplies nothing |
| **Practice** | A supported result, with what to do, the parameters, the conditions and the numbers behind it | Only a supported arm can be promoted. A practice can be retired, never edited |

## Lifecycle

```
open_experiment -> record_trial (many) -> conclude_experiment -> promote_practice -> retire_practice
                                                 |
                              supported | not supported | inconclusive
```

A concluded experiment takes no more trials. To continue the work, open a new experiment.

## The verdict rule

The default rule is named `mean-threshold-2se/1`. Every conclusion stores its rule name. Built-in stock trials use the [separated-bounds rule](#stock-model-trials) instead. Under the default rule, for each candidate arm, in this order:

| Check | Verdict if it fails |
|---|---|
| Failed trials do not exceed the number the experiment tolerates | Not supported |
| Every counted trial of the candidate is inside every declared limit, for example a maximum surface roughness | Not supported |
| The baseline and the candidate each have the declared minimum of counted trials (never fewer than 3) | Inconclusive |
| The baseline mean is not zero | Inconclusive |
| The candidate's mean beats the baseline's by at least the declared percentage on the primary metric. Exactly the declared percentage passes | Not supported |
| The difference in means is more than two standard errors, so it is clear of trial-to-trial scatter | Inconclusive |

A candidate that passes every check is **supported**.

Limits say what a candidate must achieve to be promoted. The baseline is only the comparison: baseline trials outside a limit are listed in the conclusion and do not change the verdict.

The threshold and noise checks are computed in exact fractions from the numbers as the log shows them in decimal, so rounding never decides a verdict, whether there are 3 trials or 1,000 and whatever the size of the numbers. A threshold of 0.1 means exactly one tenth of a percent, 0.3 to 0.27 is exactly 10%, and a verdict can be checked by hand from the log. The mean, spread and improvement shown in a conclusion are rounded for reading.

### Evidence is counted once

The noise check reads the spread between trials. One result recorded three times has no spread, so it would pass. The hub therefore refuses a completed trial that brings nothing new:

| Trial | Refused when |
|---|---|
| Measured | Any of its evidence files already backs another trial of the experiment, on any arm. One measurement is one trial. A file every trial shares, such as a calibration certificate, goes in the note |
| Simulated | All of its evidence files already back other trials of the experiment. A calculation that gives the same files again gave one result. It may share an input file beside a new answer |

The rule holds when a trial arrives. A log that already repeats evidence still reads, and its verdict stands. Another experiment may use the same files. The hub compares files, not numbers, so a report retyped into a new file is not caught.

A deterministic solver therefore needs a different case for each trial: another force, height or size, the same on every arm. The spread between cases then counts as noise, which makes the check stricter, not looser.

Only trials of the kind the experiment declared (measured or simulated) are counted. Trials of the other kind are kept and reported as excluded. A simulated result and a measured result are never averaged, following rule 3 of the [data model](03-data-model.md#rules).

## How results feed the main harness

A practice carries its subject (strategy, tool, material, setting or design; a `design` experiment's arm that names `part_revision` or `product_revision` must name a revision the tenant holds, see [product development step 8](19-product-development.md#built-so-far)), the conditions it was proven under, its parameters, whether its evidence was measured or simulated, the verdict rule that supported it, and the baseline and candidate numbers. `ResearchState::active_practices` returns the practices in force for a subject and a set of conditions; `lsh research practices` prints them.

Rules for anything that reads a practice:

1. A practice is advice with evidence. It never replaces a check, a gate or a release approval.
2. A practice applies only under the conditions it names. A different material, tool or machine needs its own experiment.
3. A practice built on simulated trials stays labelled simulated wherever it is used.
4. A retired practice is no longer returned, and its record keeps who retired it and why.

No planner reads practices yet. That starts with phase 4 of the [roadmap](13-roadmap.md).

## Commands

Every command goes through the hub and returns the standard result shape. A command `lsh` refuses before reaching the hub, such as an unreadable specification file, prints the same shape.

| Command | `lsh` form | Refused when |
|---|---|---|
| `open_experiment` | `lsh research open <id> <spec.json>` | No baseline, fewer than two arms, undeclared metric, fewer than 3 trials per arm, no conditions, a primary or limit metric that does not converge as a mesh is refined (`peak_von_mises_mpa`) |
| `record_trial` | `lsh research trial <id> --arm <arm> --attempt <n> --truth measured\|simulated --measure <metric>=<value> --evidence <digest>` | Unknown arm or metric, missing required metric, no evidence, evidence not stored or damaged, evidence another trial already used ([rule](#evidence-is-counted-once)), attempt not the arm's next, experiment concluded |
| Stock-model trial | `lsh research simulate-stock <id> --arm <arm> <stock.json>` | Unknown arm, incompatible metric or unit, invalid or incompatible stock input, same input already recorded on this arm, experiment concluded |
| `conclude_experiment` | `lsh research conclude <id>` | Already concluded |
| `promote_practice` | `lsh research promote <id> --arm <arm> --practice <id> --statement <text>` | Not concluded, arm not supported, result already in force |
| `retire_practice` | `lsh research retire <practice> --reason <text>` | Unknown or already retired |
| (read) | `lsh research show <id>` | Unknown experiment. Prints its specification, trials and conclusion |

A failed trial is recorded with `--failed <reason>` and needs no measurements. The plan-file runner records every try its trial command started: one that exits with another code than 0, is ended by a signal or runs past its time is a failed trial, so running the plan again cannot hide it.

An experiment specification:

```json
{
  "title": "Adaptive clearing on pockets",
  "hypothesis": "Adaptive clearing cuts pocket cycle time by at least 10% at the same finish.",
  "subject": "strategy",
  "conditions": { "material": "6061-T6", "tool": "6mm-3-flute-carbide" },
  "metrics": {
    "cycle_time_s": { "unit": "s", "better": "lower" },
    "roughness_ra_um": { "unit": "um", "better": "lower" }
  },
  "arms": {
    "offset": { "strategy": "offset" },
    "adaptive": { "strategy": "adaptive", "stepover": "0.25" }
  },
  "baseline": "offset",
  "criterion": {
    "primary": "cycle_time_s",
    "min_improvement_percent": 10,
    "min_trials": 3,
    "max_failed_trials": 0,
    "limits": [{ "metric": "roughness_ra_um", "min": null, "max": 1.6 }],
    "evidence": "measured"
  }
}
```

## Agent-side runner

`python/lightspeed_agent` is the Python piece an agent uses to drive an experiment: open it, record trials with stored evidence, have the hub conclude, and promote the supported arm. It reaches the hub only through `lsh` and never reads or writes the data directory. Run one runner per experiment at a time. The hub enforces the part that matters: each trial carries its attempt number on its arm, and a number that is not the arm's next is refused, so two runners on one experiment cannot both record the same attempt and have it counted twice. The runner that loses stops; its trial's result is dropped and must not be recorded under a later number. Two limits remain for the caller: runners restarted with different trial sources can take turns on one experiment, and the hub can then conclude `supported` and promote from a mix that neither source alone would support; and a losing runner's evidence, if already stored, stays as an artifact no trial names. See its [README](../python/README.md).

| Rule | Effect |
|---|---|
| The runner computes no verdict | It reads the conclusion the hub returns and promotes only by asking the hub |
| Numbers and evidence come from a trial source the caller supplies | The runner ships no source, so it cannot invent a result |
| A trial source must say measured or simulated | There is no default kind |
| Each evidence file is hashed by the runner and compared with the digest the hub returns | A trial is not recorded against evidence stored under another digest |
| Evidence another trial used is refused before anything is stored | One result given twice stops the run and is named |
| Progress is read from the hub | A stopped run is picked up without repeating trials |
| An arm short of trials leaves the experiment open | The runner does not close an experiment early |

The runner drives an experiment. It does not design one: the caller writes the specification.

## Stock-model trials

The command runs an ordered list of joint-space cuts on a fresh blank and records a **simulated** trial. It accepts no truth, measurement or evidence override. The experiment must declare the primary and any limit metrics using the following names and unit `mm3`:

| Metric | Value |
|---|---|
| `remaining_certain_mm3` | Lower bound on final remaining stock volume |
| `remaining_possible_mm3` | Upper bound on final remaining stock volume |

The trial records whichever of these metrics the experiment declares and keeps both endpoints as stock-trial data. An experiment counting measured evidence can retain the trial, but the verdict excludes it.

A simulated experiment with stock trials uses `stock-separated-mean-bounds/1`. For each arm, the rule averages the lower endpoints and the upper endpoints separately to bound the mean remaining volume. The primary metric sets the direction, not which endpoint can win. For lower-is-better, the candidate's mean upper bound must be strictly below the baseline's mean lower bound; for higher-is-better, the candidate's mean lower bound must be strictly above the baseline's mean upper bound. Overlapping or touching ranges are inconclusive. Separation in the wrong direction does not support the candidate. The gap in the right direction, as a percentage of the compared baseline endpoint, must meet the declared threshold. A zero baseline endpoint cannot form a percentage.

The same minimum trial count, failed-trial rule and limits on declared metrics still apply. The verdict compares exact binary endpoint values against the exact decimal threshold. Stock conclusions publish `stock_mean_bounds`, `stock_min_bounds`, and `stock_max_bounds` instead of single values in `mean`, `min`, and `max`. Each statistic is applied separately to the lower and upper endpoints; published bounds round outward. This rule does not test trial-to-trial noise: different deterministic inputs need not be independent, so `std_dev` is null. A supported candidate can still promote a practice labelled simulated, recording the same bounds and the verdict rule that supported it.

Start from this [synthetic stock input](../crates/harness-cli/tests/fixtures/stock-trial.json). Declare the machine, tool (including inward and outward cutter radial tolerances), work offset and grid divisions. A `box` blank uses inner and outer `[min, max]` pairs. A `round_bar` uses `origin_mm`, `axis`, and inner and outer objects with `min_axial_mm`, `max_axial_mm` and `radius_mm`. For a `stationary` cut provide `joints`; for a `sweep` provide `start`, `end` and `subdivisions`. Each joint pose has `linear_mm` in machine linear-axis order and `rotary_deg` in rotary profile order. The input file is bounded to 128 KiB and 256 cuts; grid cells × summed passes × cutter profile segments cannot exceed 16,777,216. One stationary cut or one sweep subdivision is one pass. The [stock model's own limits](15-multi-axis-engine.md#step-2-stock-proof) also apply.

The first recorded stock trial fixes the blank, grid, machine profile, work offset, and radial and measured-gauge tolerances for every stock trial in the experiment. All sweeps must use the same subdivision count, including sweeps within one trial. Paths and physical tool definitions can vary. An identical parsed input on the same arm is refused before any write, even after reopening the hub. A simulated verdict cannot mix completed built-in stock trials and externally supplied simulated trials.

The hub stores a versioned JSON report with `harness_commit`, inputs, experiment and arm, initial and final volume bounds, and the trial measurements. The commit ends in `-dirty` if a tracked file had staged or unstaged changes at build time. Untracked files do not affect the marker. If Git cannot establish provenance, the field is null unless the builder explicitly supplied `HARNESS_COMMIT`. The trial links to the report by hash and records the setup and input hashes. Evidence storage and trial recording commit together in one hub command under the tenant write lock, so a refused trial leaves no orphan artifact and an existing matching artifact is reused without duplicating its event.

These bounds depend on the supplied envelopes, tool and discretisation. The command does not verify the declared arm or conditions against the input, check travel or collisions, model controller interpolation or establish that a cut is safe. A separated range is evidence within the stock model, not proof of actual stock volume or performance on a machine.

## What is and is not proven

| Proven by tests | Not proven |
|---|---|
| A clear win is supported, promoted and found by lookup | Any experiment on a real machine, simulator or live model |
| A gain below the threshold, a gain inside the scatter, a breached limit, a failed trial and too few trials are each not promoted | That two standard errors is the right noise test for small trial counts |
| Simulated trials do not count towards a measured experiment | That the condition keys people choose will match between experiments and planners |
| Bad experiments and trials are refused and change nothing | Behaviour under concurrent writers |
| The whole record replays from the log, stays inside its tenant, and an edited measurement is detected | |
| The Python runner takes an experiment from open to a promoted practice through `lsh`, with made-up numbers, and stops instead of promoting anything the hub did not support | The runner with a real trial source, a long run, or two runners on one experiment (known unsafe: it can give a wrong `supported` verdict) |
| Synthetic joint cuts give the expected bounds; the hub stores and replays their simulated evidence | Controller behavior, clearance, and agreement with measured cuts |

## Not built yet

| Piece | Depends on |
|---|---|
| An agent that designs experiments: proposes the arms, metrics and pass rule | The Python agent runtime and a live model |
| Trials produced by the collision and limit verifier | Multi-axis engine step 3 |
| Research commands over MCP and HTTP | The customer agent surface of phase 2 |
| Simulated part and fixture deflection trials from [FieldCraft](18-fieldcraft.md) | Steps 1–3 (worker, oracle, block trials and advisory thin-section DFM) are built; fixture contact and measured X1 qualification remain pending |
| Measured trials from machine and inspection records | Phases 5 and 7 |
| Planners that consult practices | Phase 4 |
| Who may promote or retire a practice | Identity and permissions |

Open design questions are listed under [open questions](14-open-questions.md#for-mario).
