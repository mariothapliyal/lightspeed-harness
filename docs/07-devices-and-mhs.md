---
title: "Harness: devices and MHS"
status: Current
last_updated_utc: "2026-12-10"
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
| **Capability profile** | A versioned declaration per device: travel, spindle, tool changer, axes, the CAM software used for it, accuracy shown by test |
| **Program delivery** | One narrow command, `device.deliver`, that accepts only a program with a valid release record for that device and profile version. The program comes from vendor CAM, not from the harness |
| **Qualification evidence** | Test results stored against the profile version (see [Vendor CAM and handoff](20-vendor-cam-and-handoff.md#qualifying-a-machine-and-its-cam)) |
| **Setup confirmation** | Probe results, tool measurements and operator confirmations recorded as evidence before a run |
| **Run record** | What the machine reported, linked to the program record's hash |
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

In the first versions the harness delivers a released program, which a person made in vendor CAM. A person at the machine loads it, confirms the setup and presses start. Remote cycle start is a later ladder rung that a device reaches only with evidence, and with physical interlocks in place.

**Software policy is not a physical interlock.** Emergency stops, door locks, enabling devices and guarding are hardware, independent of this software, and are required whatever the harness does.

## Protocols

| Protocol | Use | Note |
|---|---|---|
| MTConnect | Reading machine state | Read-only by design |
| OPC UA | Reading and limited writing on industrial controllers | Needs careful permission mapping |
| LinuxCNC, grbl interfaces | Open controllers | Useful for a test rig |
| Vendor interfaces | Whatever each machine supports | Wrapped in an adapter |
| File drop | Program transfer when nothing else exists | The simplest safe start |

Which of these the ToolDance X1 supports is not known to us yet. See [ToolDance X1](#tooldance-x1) and [Open questions](14-open-questions.md).

## ToolDance X1

The X1 is the first machine planned for the harness. It has not shipped; public coverage gives a delivery target of the first quarter of 2027. Everything below is a maker's or reviewer's claim, not something we have measured.

Programs for the X1 are made by a person in ToolDance Studio, the maker's CAM software. The harness does not write them. See [Vendor CAM and handoff](20-vendor-cam-and-handoff.md).

### 4-axis kit

Mario shared the updated figures from a screenshot of ToolDance's X1 FAQ Part 7 post, under "The Upgraded 4-Axis Module". The figures have not been independently verified. Work sizes are diameter x length.

| Item | Reported value |
|---|---|
| Rotary torque | 6 N·m |
| Work size with tailstock | Stated as 120 x 180 mm |
| Work size without tailstock | Stated as 50 x 250 mm |
| Maximum load | 12 kg |

Public figures for the earlier kit were dia 120 x 160 mm with tailstock and dia 50 x 230 mm without, with no published torque figure. The updated figures above supersede them.

These figures remain unconfirmed. No X1 profile is built in.

### Workholding

ToolDance's X1 FAQ Part 7 post, from a screenshot Mario shared, describes up to four low-profile vise sets, giving eight clamping positions.

| Fixture setup | Maximum workpiece size (length x width) |
|---|---|
| Single workpiece | 300 x 240 mm |
| Dual station | 350 x 70 mm |
| Eight stations | 110 x 30 mm per station |

Vise counts and workpiece sizes depend on the fixture arrangement.

### Public claims (development preview, not verified)

- **Work envelope:** Up to 160 x 160 x 105 mm for 3+2 positional work. For simultaneous 5-axis work, 110 x 110 x 105 mm square or dia 140 x 105 mm round. Older listings quote 80 x 114 x 92 mm and 80 x 80 x 80 mm.
- **5-axis module:** A table-side rotary on a tilt, RTCP (rotary tool-centre-point control), and calibration against an included sphere. No public axis names, trunnion design or angle limits; the profile must declare the actual geometry and limits.
- **Controller:** ToolDance's own RTOS motion controller with 2 kHz interpolation, 200+ block lookahead, and closed-loop NEMA 23 motors with 14-bit absolute encoders. Both rotary modules plug into it. Programs enter via ToolDance Studio or posts for Fusion 360, NX or Mastercam. No public controller manual or G-code dialect was found.

Public coverage: [GizmoCrowd](https://www.gizmocrowd.com/post/tooldance-x1-review) and [CNCRouterInfo](https://cncrouterinfo.com/routers/tooldance-x1/).

### Not known

- Which device protocols the X1 supports: network access, probing and status output.
- The 5-axis kit's axis names, trunnion design, pivot values and rotary limits.
- The rotary sign convention, the linear and rotary rates and accelerations, and whether the 4-axis kit's 6 N·m is holding or drive torque.
- The G-code dialect. No public controller manual was found. The harness no longer needs it to write or decode programs.

## Input devices

"Device-agnostic" covers inputs too. A scanner, camera, probe, microphone or CAD file source is an adapter that produces artifacts and claims with a stated kind (measured, approximate, inferred). A scan is evidence about a real object; a photo is a hint. The label travels with the data.

## Robots

Machine tending by a robot arm is in the business plan as a later step. In this design a robot is another device with a profile, a ladder rung and adapters. Learned robot policies (such as Praxis-1 in the archive) produce **proposed** motions; they get no authority over a cell without an independent safety controller and their own qualification. Nothing in the first phases depends on a robot.

## Simulators first

Every device type gets a simulator adapter that implements the same contract. The flow from program record to delivery and run record is to be exercised against simulators in CI. The Quoting-engine already has a shop simulator (`panacea/sim/shop.py`) to build on. Simulated results are labelled simulated everywhere.
