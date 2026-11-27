---
title: "Harness: roadmap"
status: Current
last_updated_utc: "2026-11-27"
---

# Roadmap

Phases are ordered by dependency and each ends with a proof, not a date. Durations depend on who is building and are not estimated here.

The harness is a standalone product in its own repository. It sits alongside the Lightspeed OS build order (quoting, then scheduling, then job costing) and integrates with those systems through contracts.

## Phases

| Phase | Build | Exit proof |
|---|---|---|
| **0. Foundations** | Artifact store, revision graph, event log, command router with the standard result shape, tenant field on every record | A file goes in, gets a hash and revision, and every action on it is replayable from the log |
| **1. Understand a part** | Geometry worker (validity, measure, features), render tool, requirement records, intake reader, stand-in model tests | Fixed set of parts measured correctly against hand maths and a second method |
| **2. Advise and quote** | DFM checks against declared machine profiles, options with cost effect, quote bound to revision hash, customer MCP and API extended | A scripted outside agent submits a part, gets findings, tries a change and receives a quote that changes correctly |
| **3. Edit** | Typed edit commands, scripted CAD in a sandbox, predict-then-measure, checkpoints, subagents | Agent task suite passing on two different models |
| **4. Plan and verify** | Job manifest, CAM engine behind our contract, stock simulation, verification, post and independent decode, export gate | Frozen jobs produce the expected findings; a bad job is refused; no program exports without evidence |
| **5. First machine** | Machine profile and post for one mill, adapter (file drop first), qualification steps, setup confirmation, run records | A standard test part cut, measured and linked to its manifest |
| **6. Close the loop** | Inspection records, measured data back into limits and cutting data, quote-versus-actual | Yield and quote accuracy reported from real jobs |
| **7. Customer ordering** | Identity, mandates, order confirmation, status, hand-over to a person | An outside agent places and tracks a real order end to end |
| **8. Widen** | Second machine type, 5-axis, turning, further adapters, autonomy levels above A1 | The fixed suite passes on a second machine profile |

Evaluation, security controls and the ratchet run through every phase.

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
| Geometry kernel | **Adopt** OCCT through CadQuery or build123d, behind a worker | Mature; replaceable boundary |
| CAM engine | **Adopt and qualify** camlib for 3-axis behind our contract | Best verification design found; MIT |
| 5-axis CAM | **Undecided** | See [Open questions](14-open-questions.md) |
| Model runtime | **Adopt** providers and local runtimes behind slots | Swappable by rule |
| Protocols | **Adopt** MCP, STEP AP242, MTConnect, OPC UA | Open standards at the edges |
| Backplane, SolidCraft, Draftwright, FreeCAD CAM | **Learn** | Patterns, comparators; licence or maturity limits |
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
| camlib is experimental and has one maintainer | Our own contract in front of it; pin a commit; keep comparators; be ready to fork under MIT |
| No 5-axis path in open code | Decide early between waiting, a commercial engine behind the contract, or building |
| OCCT feature identity is weak | Our own identifiers and "reference changed" findings; consider a second kernel |
| Scope is large for a small team | Each phase ends in a demonstrable proof and is useful on its own |
| Models change quickly | Slots, evaluation sets and a second model kept passing |
| Safety incident | Gates in code, people at the machine, autonomy earned by evidence |
| Licence mistake | Licence check in CI; legal review before shipping any LGPL, GPL or AGPL component |
