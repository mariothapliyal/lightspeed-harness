---
title: "Harness: R&D harness"
status: Current
last_updated_utc: "2026-11-27"
---

# R&D harness

The R&D harness is where agents and people run machining experiments on new strategies, tools, materials and settings, and record what worked. A result that passes becomes a **practice** the main harness can look up.

It is a module of this repository, not a separate product: `crates/harness-core/src/research.rs`. It uses the same hub, event log, artifact store and tenant boundary as everything else, so an experiment is traced by the same hashes as a production job.

**Status: the records, the hub commands, the verdict rule, the `lsh research` commands and the Python agent-side runner are built and tested. No experiment has been run on a real machine, simulator or live model.** The design below is proposed and is not final until Mario approves it.

## Why it is part of the harness

| Reason | Effect |
|---|---|
| The harness already forbids editing records and requires evidence | An experiment cannot be tidied up afterwards |
| Principle 1: the model proposes; deterministic code decides | An agent may design and run an experiment, but it cannot declare its own idea a success |
| Principle 8: every failure becomes permanent | Failed and inconclusive experiments stay on record, so the same idea is not retried blind |
| One event log per tenant | A practice names its experiment, whose trials name their evidence artifacts |

## Records

| Record | What it is | Key rule |
|---|---|---|
| **Experiment** | A question, the arms to compare, the conditions held fixed, the metrics and the pass rule | The pass rule is fixed when the experiment is opened and cannot be changed |
| **Arm** | One option under test, as named parameters. One arm is the baseline | Two arms may not have the same parameters |
| **Trial** | One run of one arm, with its numbers | A completed trial names at least one stored artifact as evidence. It is labelled measured or simulated |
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

The rule is named `mean-threshold-2se/1` and its name is stored in every conclusion, so older conclusions stay readable when the rule changes. For each candidate arm, in this order:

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

Only trials of the kind the experiment declared (measured or simulated) are counted. Trials of the other kind are kept and reported as excluded. A simulated result and a measured result are never averaged, following rule 3 of the [data model](03-data-model.md#rules).

## How results feed the main harness

A practice carries its subject (strategy, tool, material or setting), the conditions it was proven under, its parameters, whether its evidence was measured or simulated, and the baseline and candidate numbers. `ResearchState::active_practices` returns the practices in force for a subject and a set of conditions; `lsh research practices` prints them.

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
| `open_experiment` | `lsh research open <id> <spec.json>` | No baseline, fewer than two arms, undeclared metric, fewer than 3 trials per arm, no conditions |
| `record_trial` | `lsh research trial <id> --arm <arm> --truth measured\|simulated --measure <metric>=<value> --evidence <digest>` | Unknown arm or metric, missing required metric, no evidence, evidence not stored or damaged, experiment concluded |
| `conclude_experiment` | `lsh research conclude <id>` | Already concluded |
| `promote_practice` | `lsh research promote <id> --arm <arm> --practice <id> --statement <text>` | Not concluded, arm not supported, result already in force |
| `retire_practice` | `lsh research retire <practice> --reason <text>` | Unknown or already retired |

A failed trial is recorded with `--failed <reason>` and needs no measurements.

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

`python/lightspeed_agent` is the Python piece an agent uses to drive an experiment: open it, record trials with stored evidence, have the hub conclude, and promote the supported arm. It reaches the hub only through `lsh` and never reads or writes the data directory. Run one runner per tenant at a time: the event log has no cross-process lock yet, and two runners writing at once damaged it in testing. See its [README](../python/README.md).

| Rule | Effect |
|---|---|
| The runner computes no verdict | It reads the conclusion the hub returns and promotes only by asking the hub |
| Numbers and evidence come from a trial source the caller supplies | The runner ships no source, so it cannot invent a result |
| A trial source must say measured or simulated | There is no default kind |
| Each evidence file is hashed by the runner and compared with the digest the hub returns | A trial is not recorded against evidence stored under another digest |
| Progress is read from the hub | A stopped run is picked up without repeating trials |
| An arm short of trials leaves the experiment open | The runner does not close an experiment early |

The runner drives an experiment. It does not design one: the caller writes the specification.

## What is and is not proven

| Proven by tests | Not proven |
|---|---|
| A clear win is supported, promoted and found by lookup | Any experiment on a real machine, simulator or live model |
| A gain below the threshold, a gain inside the scatter, a breached limit, a failed trial and too few trials are each not promoted | That two standard errors is the right noise test for small trial counts |
| Simulated trials do not count towards a measured experiment | That the condition keys people choose will match between experiments and planners |
| Bad experiments and trials are refused and change nothing | Behaviour under concurrent writers |
| The whole record replays from the log, stays inside its tenant, and an edited measurement is detected | |
| The Python runner takes an experiment from open to a promoted practice through `lsh`, with made-up numbers, and stops instead of promoting anything the hub did not support | The runner with a real trial source, a long run, or two runners on one experiment |

## Not built yet

| Piece | Depends on |
|---|---|
| An agent that designs experiments: proposes the arms, metrics and pass rule | The Python agent runtime and a live model |
| Trials produced by the stock model and verifier | Multi-axis engine steps 2 and later |
| Research commands over MCP and HTTP | The customer agent surface of phase 2 |
| Measured trials from machine and inspection records | Phases 5 and 7 |
| Planners that consult practices | Phase 4 |
| Who may promote or retire a practice | Identity and permissions |

Open design questions are listed under [open questions](14-open-questions.md#for-mario).
