---
title: "Harness: vendor CAM and handoff"
status: "Current. Design only; nothing on this page is built."
last_updated_utc: "2026-12-10"
---

# Vendor CAM and handoff

The harness does not make machine programs. A person makes them in the machine maker's CAM software. This page says what the harness does before and after that step.

It replaces [CAM and verification](06-cam-and-verification.md) and [Multi-axis machining engine](15-multi-axis-engine.md), which are archived.

## Decision

| Decision | Who and when |
|---|---|
| The in-house machining engine is archived. No toolpath planner, post or decoder will be built. | Mario, 2026-12-10 |
| The engine code already built stays in the repository, frozen. See [What stays in the repository](#what-stays-in-the-repository). | Mario, 2026-12-10 |
| Release of a program rests on the vendor's check plus people. The harness does not independently verify a program. See [Release rule](#release-rule). | Mario, 2026-12-10 |
| The two engine documents stay as archived pages. | Mario, 2026-12-10 |
| The harness does everything on the CAD side. The finished part then goes to ToolDance Studio for CAM. So the agents' work stops at a handoff package, and a person does CAM. | Mario, 2026-12-10 |
| After CAM, the harness records the program, the release, the run and the measurements. | Follows from the release rule Mario chose on 2026-12-10 |
| An agent that controls the screen may later take the CAM seat. It earns the seat one class of part at a time, by the test in [An agent in the CAM seat](#an-agent-in-the-cam-seat). | Mario, 2026-12-10. Planned; nothing is built |

## Reason

Mario's reason: the ToolDance X1 has its own CAM software, ToolDance Studio.

ToolDance's statement about Studio, shared by Mario on 2026-12-10 and not independently verified:

> AutoCAM currently supports simultaneous 4-axis and 5-axis toolpaths for reliefs and sculptures. For precision mechanical parts, Interactive Programming supports 3+2 positional machining. Fully automated 3+2 programming is still in development.

What this means for our work, which is precision mechanical parts:

- A person programs 3+2 work in Studio. It is not automatic.
- The statement does not offer simultaneous 5-axis toolpaths for mechanical parts.
- Automatic programming of 3+2 work does not exist yet.

## What is publicly claimed about ToolDance Studio

These points come from a web search on 2026-12-10. They are vendor and reviewer claims. The X1 has not shipped, and we have not used Studio.

- Studio takes STEP and STL models, and its AutoCAM writes 3-axis toolpaths and clamping arrangements for supported parts.
- Studio simulates the program and reports collisions, gouges and remaining stock.
- Programs from Fusion 360, Siemens NX or Mastercam are to reach the X1 through ToolDance plugins or posts. Sources disagree on whether these exist yet or are planned.
- No source describes an API or a command line for Studio. So the only known way for an agent to drive it is through its screens ([An agent in the CAM seat](#an-agent-in-the-cam-seat)).

Sources found by that search: the [Kickstarter FAQ](https://www.kickstarter.com/projects/147449099/tooldance-x1-smart-desktop-cnc-with-industrial-capability/faqs), [GizmoCrowd](https://www.gizmocrowd.com/post/tooldance-x1-review) and [CNCRouterInfo](https://cncrouterinfo.com/routers/tooldance-x1/).

The machine facts for the X1 are in [Devices and MHS](07-devices-and-mhs.md#tooldance-x1).

## The flow

| Stage | Who | Output |
|---|---|---|
| 1. Design, check and quote | Agents, in the harness | A revision with its geometry checks, DFM findings and quote |
| 2. Prepare the handoff | Agents, in the harness | A handoff package for that revision |
| 3. Program | A person, in vendor CAM | A machine program |
| 4. Vendor check | A person, in vendor CAM | The vendor software's simulation result for that program |
| 5. Record | A person, in the harness | A program record: the file's hash, the revision it was made for, the CAM software and its version, and who made it |
| 6. Release | A named person, through the release gate | A release record |
| 7. Run | A person at the machine | A run record |
| 8. Measure | A person or a measuring device | Inspection records linked to the revision and the program |

Stages 1 and 2 are the agents' part. Stages 3 and 4 happen outside the harness. A person does them today; [an agent may do them later](#an-agent-in-the-cam-seat). Stages 5 to 8 are records the harness keeps so that a finished part can be traced back to its quote.

## Handoff package

The handoff package is what the person doing CAM receives. It is bound to one revision hash.

| Item | Source |
|---|---|
| The model, as STEP | The revision |
| Requirements and tolerances that affect machining | Requirement records |
| DFM findings and their state | The DFM report for that revision |
| Declared stock: material, form and size | The shop declaration |
| Declared tools the DFM check assumed | The shop declaration |
| Setup notes: the setups the DFM check assumed, and any workholding note | The DFM report and FieldCraft findings, where they exist |
| The quote the job was accepted on | The quote record |

The package is advice to a person. It is not a job manifest, and the person may plan the job differently.

## Release rule

A program may be delivered to a device only if all of these are recorded for that exact program file:

1. The revision has no open blocking requirement or question.
2. A program record exists, with the file's hash and the revision it was made for.
3. The vendor software's simulation result for that program is attached. It is labelled vendor evidence.
4. Tool, stock and fixture records exist for the job.
5. A dry run in air, with a person at the machine, is recorded before the first cutting run of that program.
6. A named person has signed the release.

If the program file changes, its hash changes, and every record above must be made again.

What this rule does not do:

- **The harness does not check the program.** It does not decode G-code, replay moves or test for collisions. The vendor's simulation is the only software check, and the harness cannot confirm what that simulation covers.
- **The harness cannot tell whether the program matches the revision.** A person states that it does.
- **No agent can release a program.** Every release needs a named person. This holds even if an agent made the program.

The steps [at the machine](09-safety-and-release.md#at-the-machine) still apply.

## An agent in the CAM seat

Stages 3 and 4 of [the flow](#the-flow) are one seat: someone takes a handoff package, works in the vendor CAM software and returns a program with its simulation result. A person sits in that seat today. The plan is that an agent that controls the screen (a "computer-use" agent) can take the seat later. The agent would operate ToolDance Studio through its normal screens, as a person does. It needs no API from ToolDance.

This section is a plan. Nothing in it is built. No agent has operated Studio, and Studio is not available to us yet.

### Why this is the plan

- The business does not launch for about six months, and the X1 is due in the first quarter of 2027. Models will change in that time.
- Mario expects screen-control agents to be reliable enough for this work within two or three model generations. This is an expectation, not a measured result. The test below is how it gets measured.
- The seat has a fixed input and a fixed output. Swapping a person for an agent changes nothing else in the harness.
- The agent does not plan the job from nothing. The handoff package already carries the DFM findings, the setups, the tools and the workholding advice.

### The test

The test is: give the agent the same job a person already did, and compare.

1. **A person programs a real part.** They start from a handoff package and work in Studio.
2. **The harness keeps a reference case.** It holds the handoff package, the program the person made, the vendor's simulation result, and the outcome of the cut where there was one: the measured part, the cycle time and any problem.
3. **The agent gets the same handoff package.** It does not see the person's program.
4. **The agent does the same job in Studio.**
5. **The two results are compared**, by the checks below.

Every part a person programs for a real job becomes a reference case. So the set grows without extra work.

### What is compared

The checks are in order. A failure at one check ends the case.

| # | Check | Passes when | Needs the machine |
|---|---|---|---|
| 1 | Finished | The agent produced a complete program and ran the simulation, with no stuck step and no help | No |
| 2 | Vendor simulation | Studio's simulation reports no collision and no gouge, and the stock left is as expected | No |
| 3 | Choices | Setups, tools, depths, feeds and speeds match the person's, or a machinist accepts each difference | No |
| 4 | Efficiency | Cycle time and tool-change count are no worse than the person's by more than a set margin | No |
| 5 | Cut | The program passes a dry run in air, cuts the part, and the part measures within tolerance | Yes |

Checks 1 to 4 run in software, so they can run on every model change. Check 5 runs only on cases chosen for a real cut.

The margin in check 4 and the size of the reference set are not chosen yet.

### How an agent earns the seat

The seat is earned per **class of part**, not all at once. A class is a family of similar jobs, for example simple 3-axis brackets in aluminium.

| Step | Who programs | Who reviews |
|---|---|---|
| 0. Today | A person | A person |
| 1. Watch | A person. Their sessions become reference cases | A person |
| 2. Draft | The agent drafts the program. A person finishes it | A person checks every value |
| 3. Program | The agent programs jobs in a class it has passed | A person reviews and signs each release |

A class moves up a step only when the agent passes the reference cases for that class, and a named person decides it. A serious finding on a real job moves the class back down. Each new model is run against the whole reference set before it takes any seat an older model held.

The expected order of classes is 3-axis parts first, then routine 3+2 parts, then new or awkward 3+2 parts. That order is a guess until cases exist.

### What does not change

- **A named person signs every release.** The [release rule](#release-rule) is the same whoever made the program.
- **A dry run in air comes before the first cutting run of any program.**
- **The harness still does not check the program.** With an agent in the seat, the vendor's simulation is still the only software check, and the same agent reads it off the same screen. This is the main weakness of the plan. The review by a person and the dry run are what cover it.
- **The agent has no authority.** It returns a program and a simulation result. It cannot record a release or deliver to a machine.

### What the harness needs for this

None of these is built.

- A stored reference case: handoff package, person's program, simulation result and outcome, linked by hash.
- A way to run an agent in Studio in a sandbox and capture what it did, so a case can be reviewed.
- The comparison in checks 1 to 4, and a record of each result per model and per class.
- A label on every program record that says whether a person or an agent made it, and which model.

### Not known about an agent in the seat

- Whether Studio's licence terms allow an agent to operate it.
- Whether Studio's screens are stable enough between versions for an agent to learn them.
- Whether the same job driven twice gives the same program.
- How many reference cases a class needs before a pass means anything.
- How well any current model does at this. No model has been tried.

## Qualifying a machine and its CAM

A machine and the CAM setup used for it are untrusted until they pass, in order:

1. A dry run in air with a person at the machine.
2. Cutting a standard test part in soft material.
3. Measuring that part and recording the result against the machine profile.

A change of CAM software version, post or machine configuration goes back to step 1.

## What the harness no longer claims

- It does not plan toolpaths, simulate stock removal for a program, post G-code or decode it.
- It does not verify a program independently of the software that wrote it.
- Its agents do not plan machining today. They prepare the handoff. An agent may later operate the vendor CAM software in a person's place ([An agent in the CAM seat](#an-agent-in-the-cam-seat)).
- Job costing no longer reads a verified plan from the harness. It reads the quote estimate first. It can read the cycle time of the recorded program once a person has made one.
- The R&D harness gets no new simulated machining trials from an engine of ours. Measured trials from real cuts are unchanged.

## What stays in the repository

These are frozen. They still build and run in the workspace tests. No further work is planned on them.

| Code | What it is |
|---|---|
| `crates/harness-kinematics` | Steps 1 to 3 of the archived engine: kinematic model and solver, stock bounds, collision and limit verifier |
| `crates/harness-cutting` | Cutting arithmetic: speeds, chip thickness, power, torque and tool deflection |
| `lsh research simulate-stock` and `harness-core`'s `research/stock_model.rs` | Stock-model trials for the [R&D harness](16-rnd-harness.md#stock-model-trials) |

None of this code has been checked against a real machine, an outside simulator or a controller. None of it reads or writes G-code.

## Research kept as a record

The reviews of [camlib](research/code-reviews/camlib.md), [FreeCAD CAM](research/code-reviews/freecad-cam.md) and [OpenCAMLib](research/code-reviews/opencamlib.md) stay as written. Their roles as models or comparators for our engine have lapsed with the engine.

## Not known

- Whether Studio's simulation covers the holder, the fixtures and the machine bodies, and how it reports a result that can be attached to a record.
- Whether Studio can export its simulation result as a file.
- How Studio or the X1 identifies a program, and whether the X1 reports which program it ran.
- Whether simultaneous 5-axis work on mechanical parts is possible on the X1 through third-party CAM.
- The X1's G-code dialect. It is no longer needed for a post or a decoder of ours.
- Which CAM software is used for any machine other than the X1.
