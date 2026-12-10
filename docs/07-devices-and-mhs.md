---
title: "Harness: devices and MHS"
status: Current
last_updated_utc: "2026-11-27"
---

# Devices and MHS

## Aim

The harness must not care which machine is on the other end. A CNC mill, a lathe, a laser, a robot arm, a probe or a scanner is a **device** with a declared profile, reached through an adapter. The Model Hardware Standard (MHS) is that layer, and it is native, not added later.

## Prior art

The quoting engine's `panacea/mhs/layer.py` proves the core of this in working code:

- `Adapter`: "the thin piece written per machine type. It only translates; it holds no rules."
- Device descriptions listing what a device measures, what can be set and which limits are enforced.
- A four-rung permission ladder: `read_only` → `advise` → `code_rules_may_pause` → `gated_agent_writes`. Every device starts at `read_only`.
- `check_write`: "The safety gate. Plain code, no model in the path." An agent's write needs the top rung and a named person's approval.
- `set_permission`: only a named person moves a device along the ladder, and it is logged.
- Readings recorded to the shop log against job operation IDs.

No real machine or controller has been connected. The engine currently never writes to a machine.

In the harness, MHS is specified as a contract with a conformance suite, and implemented fresh.

## What the harness adds

| Addition | Purpose |
|---|---|
| **Capability profile** | A versioned declaration per device: kinematics, travel, spindle, tool changer, controller dialect, supported cycles, accuracy shown by test |
| **Program delivery** | One narrow command, `device.deliver`, that accepts only a program with a valid release record for that device and profile version |
| **Qualification evidence** | Test results stored against the profile version (see [CAM and verification](06-cam-and-verification.md)) |
| **Setup confirmation** | Probe results, tool measurements and operator confirmations recorded as evidence before a run |
| **Run record** | What the machine reported, linked to the manifest digest |
| **Adapter conformance tests** | A standard suite every adapter must pass against a simulator before it touches hardware |

## Adapter contract

An adapter does five things and nothing else:

1. **Describe**: return the device's identity and raw capabilities.
2. **Read**: return tagged values with units and timestamps.
3. **Deliver**: place a released program where the controller can load it.
4. **Command**: a small set of declared actions (for example pause), each with a required ladder rung.
5. **Report**: stream state changes and alarms.

Adapters hold no rules. All policy is in the MHS layer and the release gate, so a new machine cannot bring its own shortcuts.

## Starting cycle is a human action

In the first versions the harness delivers a program and a setup sheet. A person at the machine loads it, confirms the setup and presses start. Remote cycle start is a later ladder rung that a device reaches only with evidence, and with physical interlocks in place.

**Software policy is not a physical interlock.** Emergency stops, door locks, enabling devices and guarding are hardware, independent of this software, and are required whatever the harness does.

## Protocols

| Protocol | Use | Note |
|---|---|---|
| MTConnect | Reading machine state | Read-only by design |
| OPC UA | Reading and limited writing on industrial controllers | Needs careful permission mapping |
| LinuxCNC, grbl interfaces | Open controllers | Useful for a test rig |
| Vendor interfaces | Whatever each machine supports | Wrapped in an adapter |
| File drop | Program transfer when nothing else exists | The simplest safe start |

Which of these the ToolDance X1 supports is not known to us yet. See [Open questions](14-open-questions.md).

## Input devices

"Device-agnostic" covers inputs too. A scanner, camera, probe, microphone or CAD file source is an adapter that produces artifacts and claims with a stated kind (measured, approximate, inferred). A scan is evidence about a real object; a photo is a hint. The label travels with the data.

## Robots

Machine tending by a robot arm is in the business plan as a later step. In this design a robot is another device with a profile, a ladder rung and adapters. Learned robot policies (such as Praxis-1 in the archive) produce **proposed** motions; they get no authority over a cell without an independent safety controller and their own qualification. Nothing in the first phases depends on a robot.

## Simulators first

Every device type gets a simulator adapter that implements the same contract. The whole pipeline, including delivery and run records, is exercised against simulators in CI. The Quoting-engine already has a shop simulator (`panacea/sim/shop.py`) to build on. Simulated results are labelled simulated everywhere.
