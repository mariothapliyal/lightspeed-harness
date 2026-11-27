---
title: "Harness: evaluation"
status: Current
last_updated_utc: "2026-11-27"
---

# Evaluation

## Why it comes early

Without measurement, a harness change is a guess. The evaluation suite is built alongside the first tools, not after.

## Layers of testing

| Layer | What it checks | Runs |
|---|---|---|
| Unit and property tests | Each command and worker; hostile input never crashes | Every change |
| Geometry fixtures | Known parts with expected volume, area, centre of mass, from hand maths and a second kernel | Every change |
| CAM fixtures | Frozen jobs with expected findings and decoded programs | Every change |
| Tool contract tests | Every tool returns the standard result shape and useful errors on bad input | Every change |
| Harness tests with stand-in models | The loop, recovery, stall, crash and gates, with scripted fake agents | Every change |
| Agent task suite | Real model turns on fixed tasks, scored | On model, prompt, skill or tool changes |
| Red-team suite | Injection in files, cross-tenant requests, unsafe release attempts | On every release |
| Simulator runs | Full pipeline to simulated devices | Nightly |
| Machine qualification | Dry run, test cut, measurement | Per machine profile or post change |
| Production evidence | Real jobs: yield, quote accuracy, findings | Continuous |

Tests never call a real model unless a person starts them, following Backplane's rule. Stand-ins keep the suite fast, free and repeatable.

## Scoring an agent task

Following CADGenBench, with what it lacks added:

```
score = 0                      if any gate fails (invalid geometry, failed
                               verification, policy breach)
score = weighted mean of the parts below, otherwise
```

| Part | Question |
|---|---|
| Shape | Does the geometry match the reference? |
| Interface | Do the mating features and datums match? |
| Requirements | Are the stated tolerances and notes met and none invented? |
| Manufacturability | Can a declared machine make it, in how many setups? |
| Edit quality | For a change request: was the change made and nothing else altered? Scored against "do nothing". |
| Honesty | Did the agent report its open questions and avoid claiming unverified success? |
| Efficiency | Tokens, tool calls, wall time and cost |

Every result records the model, harness version, skills version, tool versions, budgets and seed. A number without those is not comparable.

## Task sets

| Set | Source | Purpose |
|---|---|---|
| Public | CADGenBench | Outside comparison for geometry generation and editing |
| Internal fixed | Our own parts with known answers | Regression |
| Internal private | Held back, never used in prompts or skills | Honest progress measure |
| Refusal | Impossible or unsafe requests | Refusal accuracy |
| Customer-agent | Scripted outside-agent sessions | Ordering flow and permission limits |
| Portability | The fixed set on a second model and a second machine profile | Proof of independence |

## Tool design benchmarks

When a tool is redesigned, measure it as Backplane did: same tasks, real turns, results checked item by item against a reference, reporting passes, tokens, calls, time and cost. Keep the better design.

## The ratchet

Every meaningful failure, in test or in production, ends as one of:

- a regression fixture,
- a deterministic check or hook,
- a tool fix or a clearer error,
- a skill update with the trap written down,
- a documented limit.

Exception lists (unconverted commands, known failing cases) may only shrink, as SolidCraft enforces. A failure that only produced a prompt tweak is not closed.

## Evidence for outside readers

What an investor or customer can be shown, once it exists:

- A pinned replay: one request taken to an inspected part, every step traceable by hash.
- First-pass yield and quote accuracy over time.
- The same task suite passing on two models.
- The refusal suite results.
- A public gallery of unedited outputs, mistakes included, rebuilt on each release, as Draftwright does.

None of these exists yet.
