---
title: "Harness: architecture"
status: Current
last_updated_utc: "2026-12-10"
---

# Architecture

## Overview

![The harness in layers: callers, gateway, hub, workers and stores](assets/architecture-layers.svg)

Solid boxes are built and tested on `main`; dashed boxes are on the roadmap. The same structure as text:

```
 Callers        Lightspeed engineers | customer agents | Lightspeed OS | UI
                         |  MCP / HTTP API / (later) A2A
 ------------------------+---------------------------------------------
 Gateway        identity, tenant, scopes, quotas, rate limits
 ------------------------+---------------------------------------------
 Hub            command router | policy engine | sessions | event log
                         |
        +----------------+----------------+-----------------+
        |                |                |                 |
 Agent runtime     Engineering       Operations         Device layer
 (model loop,      workers           (quote, schedule,  (MHS adapters,
  context, skills,  (geometry, DFM,   cost, inventory)   release queue)
  subagents)        handoff,
                    drawing)
        |                |                |                 |
 ------------------------+---------------------------------------------
 Stores          artifact store (content-addressed) | revision graph |
                 evidence ledger | event log | memory
```

## The parts

| Part | Job | Why it is separate |
|---|---|---|
| **Gateway** | Works out who is calling, for which tenant, with which permissions. | Customer agents are untrusted. Trust is decided before any command runs. |
| **Hub** | Routes every command, applies policy, owns sessions and writes the event log. | One place for rules. Follows Backplane's hub. |
| **Agent runtime** | Runs the model loop: builds context, calls the model, sends tool calls to the hub. | The model is swappable. The runtime never touches a store or a device directly. |
| **Engineering workers** | Do the deterministic work: geometry, DFM, handoff packages, drawings. They do not make or check machine programs; a person makes those in vendor CAM ([Vendor CAM and handoff](20-vendor-cam-and-handoff.md)). | Each is a pinned, sandboxed process, so a crash or licence boundary stays contained. |
| **Operations** | Quoting, job costing, scheduling, inventory. | These are separate Lightspeed OS systems. The harness runs first: the job is costed from the quote estimate, and from the recorded program's cycle time once a person has made the program, then scheduled. They connect through versioned contracts and never share code or a database. |
| **Device layer** | Reads machines and sensors and delivers released programs. | Built on MHS. No other part can reach a device. |
| **Stores** | Keep artifacts, revisions, evidence, events and memory. | Nothing is overwritten. |

## Rules of the architecture

1. **Every action is a typed command through the hub.** The UI, our agents, customer agents and scripts all use the same commands. There is no private path.
2. **The agent runtime has no authority.** It can only ask the hub. A model that is tricked can only request things the caller was already allowed.
3. **Workers are pure.** Given the same inputs and versions, a worker gives the same output. Inputs and outputs are artifacts with hashes.
4. **Workers run out of process.** This contains crashes, lets us enforce time budgets, and keeps LGPL components replaceable.
5. **Only the device layer talks to machines**, and only for programs that carry a release record.
6. **The event log is append-only**, and old events stay readable forever.
7. **Clients decide nothing.** The UI displays what the hub says.

## One job, end to end

![One job from request to inspected part, in eleven steps](assets/architecture-one-job.svg)

1. A caller sends a request with files and requirements.
2. Intake stores the files as artifacts and creates revision 1 of a part.
3. Geometry workers check validity and extract features. Unknowns are recorded as open items, not guessed.
4. DFM workers check the part against declared machine capabilities and return findings.
5. The agent proposes changes or options. Each accepted change creates a new revision.
6. Operations quotes the chosen revision. The quote names the revision hash.
7. On acceptance, agents prepare the [handoff package](20-vendor-cam-and-handoff.md#handoff-package) for the revision.
8. A person makes the program in vendor CAM, attaches the vendor software's simulation result and records the program in the harness.
9. The [release gate](09-safety-and-release.md#the-release-gate) checks that every required record exists for these exact hashes, then asks a named person to sign the release.
10. The device layer delivers the program. Machine events flow back through MHS.
11. Inspection results are attached to the same revision and program. Designed, programmed, cut and measured are now linked.

Steps 1 to 6 are open to customer agents. Steps 7 to 11 are Lightspeed-side. Step 8 happens outside the harness, except for the program record. None of steps 7 to 11 is built.

## A standalone product

The harness is its own repository and its own product. It does not live inside the quoting engine or any other Lightspeed OS system.

| Boundary | Rule |
|---|---|
| Code | No shared source tree. Shared ideas are re-implemented or published as versioned packages. |
| Data | The harness owns its stores. Other systems read and write through commands, never through the database. |
| Contracts | Quoting, scheduling and costing are reached through versioned interfaces. Either side can be replaced. |
| MHS | The device standard is specified here as a contract with a conformance suite, so any system can implement it. |
| Releases | The harness has its own versions, tests and release notes. |

The quoting engine is the first system to integrate. It is a client of the harness for geometry understanding and manufacturability, and a provider of prices and lead times.

## Language and runtime

Decided by Mario: a Rust core with a Python agent side.

| Part | Language | Reason |
|---|---|---|
| Hub, policy engine, stores, release gate | Rust | These are the safety boundary. Strong types, no garbage-collection pauses, one static binary. Backplane's hub and camlib's engine are both Rust. |
| Archived machining engine code (`crates/harness-kinematics`, `crates/harness-cutting`) | Rust | Archived on 2026-12-10. The built code stays in the repository, frozen ([What stays in the repository](20-vendor-cam-and-handoff.md#what-stays-in-the-repository)) |
| Other engineering workers | Whatever each engine needs, for example `solidcraft-cli` for CAD, and Python on OCCT for the build123d check | Workers are separate processes behind one contract |
| Agent runtime, skills, evaluation | Python | Fast to change; where model tooling lives |
| Contracts | One schema source that generates types for every language | No drift between hub, workers and clients |
| Storage | An embedded database first, behind a store interface that a server database can replace | One site first, many later |

Python throughout was the alternative. It is faster to start, but the safety boundary benefits most from compile-time checks. The other reason given then, native speed for the machining engine's stock simulation and collision checks, lapsed when the engine was archived on 2026-12-10.

## Prior art inside Lightspeed

The quoting engine already proves several ideas in working code: a customer agent surface over MCP and HTTP, records that carry source and uncertainty, a device layer with a permission ladder, swappable model slots and an append-only log. See [existing Lightspeed assets](research/existing-lightspeed-assets.md).

The harness takes those ideas as proven patterns and builds them fresh to its own contracts. The hub, artifact store, revision graph, geometry workers, release gate and tenant boundary are new.
