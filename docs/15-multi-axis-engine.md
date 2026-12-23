---
title: "Harness: multi-axis machining engine"
status: Current
last_updated_utc: "2026-12-22"
---

# Multi-axis machining engine

The harness includes its own machining engine covering 3-axis, 4-axis, 3+2 (positional 5-axis) and full simultaneous 5-axis. This is in scope from the start, by Mario's decision. It is built in-house.

Steps 1–3 are built in `crates/harness-kinematics` and step 4's 3-axis CAM pipeline, ISO postprocessor, independent G-code decoder and release gate are built in `crates/harness-cam` (camlib comparator runs remain). The hub and `lsh` run it ([jobs and setup sheets](21-jobs-and-setup-sheets.md)). They have not been checked against a real machine, external simulator or controller. Steps 5 onward are design only.

## Why build it

| Finding from the code review | Consequence |
|---|---|
| camlib has the best verification design reviewed, and covers 3-axis milling, turning and laser only. Its own rules forbid partial rotary work. | It cannot be the engine. It is the model for how to verify. |
| FreeCAD CAM has some rotary support, tied to the FreeCAD document, with no independent verification. | Useful as a comparator only. |
| OpenCAMLib gives cutter-location primitives for 3-axis. | Useful as a comparator only. |
| No reviewed open code plans or verifies simultaneous 5-axis. | There is nothing to adopt. |
| Commercial 5-axis engines exist. | They would put the core of the product outside our control and are hard for agents to drive. |

Adding rotary axes to a 3-axis design later means replacing its stock model, collision checks, post and decoder. So the engine is designed for five axes from the first line, and 3-axis is the simplest case of it.

## Axis modes

| Mode | Meaning | What it needs beyond 3-axis |
|---|---|---|
| 3-axis | Tool axis fixed along Z | Baseline |
| 4-axis indexed | One rotary axis moves between cuts, locked while cutting | Kinematic model, work-offset transform per index |
| 4-axis continuous | Rotary axis moves while cutting | Feed handling for rotary moves, wrapped toolpaths |
| 3+2 | Two rotary axes position the tool, then 3-axis cutting in a tilted plane | Tilted work plane, reach and collision checks at each orientation |
| 5-axis simultaneous | All five axes move while cutting | Tool-axis control, tool-centre-point handling, singularity handling, full swept collision checks |

All five modes run through the same pipeline in [CAM and verification](06-cam-and-verification.md): declare, compile, plan, simulate, verify, post, decode, re-verify, export.

## Engine parts

| Part | Responsibility |
|---|---|
| **Kinematic model** | A declared chain of linear and rotary axes per machine: table-table, head-table or head-head, axis directions, pivot offsets, travel limits, rotary limits. Forward and inverse solutions. No built-in machine. |
| **Tool model** | Cutter, shank, holder and spindle nose as revolved meridians. Gauge length is measured from the tip to the holder/spindle-nose junction. The cutter can declare inner and outer radius bounds for non-linear profiles. All of the assembly is in scope for collision, not only the cutter. |
| **Stock model** | Material that is certainly present and possibly present, updated for a tool at any orientation. A height map is not enough once the tool tilts; the model must hold undercuts. |
| **Access analysis** | For each face or feature: from which directions a given tool can reach it without collision. This drives setup count and 3+2 orientations. |
| **Planner** | Toolpath strategies per mode. Outputs tool-tip position and tool-axis direction in part coordinates, independent of any machine. |
| **Tool-axis control** | How the axis direction is chosen: fixed, normal to surface, lead and tilt, towards a point or line, or interpolated between set directions. Smoothed so rotary axes do not reverse sharply. |
| **Machine solver** | Turns tip and axis into axis positions for one declared machine. Chooses between the two inverse solutions, handles rotary wind-up and limits, and detects singular positions. |
| **Motion simulator** | Moves the declared machine model through every block, including rotary motion between points. |
| **Verifier** | Collision of cutter, holder and head against stock, part, fixtures and machine; gouge and leftover checks against the target; travel and rotary limits; feed and axis-speed limits. |
| **Post** | Writes the program for a declared controller dialect. |
| **Decoder** | Separate code that reads the posted program back into machine motion, for comparison with the plan. |

## Hazards specific to rotary axes

Each of these is a known way multi-axis machining goes wrong. Each needs an explicit check that blocks export.

| Hazard | What goes wrong | Check |
|---|---|---|
| Motion between points | With rotary axes moving, the tool tip does not travel in a straight line between two programmed points unless the controller compensates. | Simulate the real interpolated path per controller mode; bound the deviation; split moves until within tolerance. |
| Singular positions | Near the pole of a rotary axis, a small change in tool direction needs a very large rotary move. | Detect and report; re-plan the tool axis or refuse. |
| Solution flips | The inverse solution switches branch mid-cut and an axis swings through a large angle. | Track the branch along the path; any flip while in the cut is a finding. |
| Rotary limits and wind-up | An axis reaches its limit and must unwind. | Plan retract, unwind and re-engage as explicit, verified moves. |
| Pivot and offset errors | A wrong pivot distance or tool length shifts every tilted cut. | Kinematic values come from the declared, qualified machine profile only; measured on the machine during qualification. |
| Tool-centre-point mode | Whether the controller or the post compensates for rotation changes what the same program does. | Declared per controller; the decoder models the same mode; a mismatch is a refusal. |
| Tilted work plane | 3+2 depends on the controller's plane-rotation convention and rotation order. | Declared per controller; proven during qualification by cutting and measuring a test part. |
| Feed on rotary moves | Feed in mm per minute is not meaningful when rotary axes dominate a move. | Use the feed mode the controller declares; check resulting axis speeds against limits. |
| Holder and head collisions | The cutter clears while the holder or spindle does not. | Full tool assembly and machine bodies in every check. |
| Fixture reach | The table tilts the fixture into the spindle or the enclosure. | Fixtures and machine bodies are part of the collision model. |

Controller behaviour for each of these must come from the controller's own documentation, not from assumption. The ToolDance X1's G-code behaviour remains unverified; see [Open questions](14-open-questions.md).

## Verification for five axes

The rule from [CAM and verification](06-cam-and-verification.md) stands: the checker does not trust what it checks. For multi-axis this means:

1. The planner works in part coordinates. The verifier works in machine coordinates, from the solved axis positions.
2. The decoder is separate code from the post, and reconstructs tip and axis from the program using the declared kinematics.
3. The decoded motion is replayed through the same stock and collision checks as the plan.
4. A second, simpler stock method cross-checks the main one on a fixed set of jobs.
5. Uncertain results block export, exactly as failures do.

## Build order

Each step ends with a proof, and nothing later starts without it.

| Step | Build | Proof |
|---|---|---|
| 1 | Kinematic model, tool model, machine solver | Forward then inverse returns the starting pose across the whole travel, for all three machine layouts |
| 2 | Stock model that holds undercuts, with certain and possible material | Matches hand-calculated volumes; agrees with a second method |
| 3 | Collision and limit verifier for a tool at any orientation | A fixed set of known-bad moves is all caught; known-good moves pass |
| 4 | 3-axis strategies, post and decoder | Results agree with camlib on shared test jobs |
| 5 | Access analysis and 4-axis indexed | Setup orientations for test parts match hand analysis |
| 6 | 3+2 | A test part cut on five faces in one setup, measured |
| 7 | 4-axis continuous | A wrapped feature cut and measured |
| 8 | 5-axis simultaneous: tool-axis control, singularity handling, tool-centre-point | A standard 5-axis test piece cut and measured |

Steps 6 to 8 need a real machine and are subject to the qualification steps in [CAM and verification](06-cam-and-verification.md) and the release rules in [Safety and release](09-safety-and-release.md).

### Step 1: machining review follow-up

The solver accepts a per-setup work offset and a declared tool control point, and uses the measured gauge length when it passes the declared tolerance. The tool model distinguishes cutting length from cutter geometry. Machine profiles declare rotary direction using the right-hand rule for the moving body; table directions are reversed when qualifying a machine that uses the ISO 841 tool-relative convention.

Inverse solving reports near-pole orientations, uses travel margins and supports continuous rotary axes without enumerating every turn. Solution selection can refuse a move that would exceed a linear or rotary step limit. The model also checks rounded direction inputs, estimates minimum joint-move time from declared rates and accelerations, and checks workpiece size, mass and static gravity torque against declared rotary limits.

The step 3 verifier encloses the joint-linear path between poses. Deviation from a programmed tool-centre-point path and the controller's tool-centre-point behavior are not checked. Cutting-force torque needs a cutting model in steps 4–5. Controller rollover and posting behavior are for the step 4 post.

### Step 2: stock proof

Stock starts as a rectangular blank or round bar on a 3-D Cartesian grid in part coordinates. Declare an inner shape guaranteed to be filled and an outer envelope guaranteed to contain the blank. Account for dimensional variation (including oversize) and setup-position error in both declarations. A round bar uses two coaxial cylinders around a declared direction. Cells inside only the outer bound are possible, not certain. Cells outside the outer bound are empty.

For a cut, a cell is removed from the upper bound only when the inner cutter covers it at a sampled joint pose, or when it lies inside the slot of a straight cut (below). A cell is retained in the lower bound only when the outer cutter can be ruled out across the move. A measured or specified radial error bound is required when using a polyline to represent a curved cutter (for example, an outward tolerance covering the gap between a ball-nose arc and its chords). Zero cutter tolerance declares the polyline as exact. This bounds radius; removal is limited to the declared cutting length. The rest of the tool assembly does not remove stock.

`Stock::cut_at` takes an exact, caller-supplied tool control-point pose in the part frame. For a solver-derived stationary cut, use `Stock::cut_at_joints` with the machine, tool, work offset and joint pose. Do not pass the rounded pose from `Machine::forward` to `cut_at`: it has lost the error bounds needed to place the physical tip conservatively.

Joint-based cuts use the setup's work offset to express the motion in stock coordinates. All cuts subtract the axial control-point offset toward the physical tip before placing the cutter profile. Sweeps linearly interpolate the declared machine's joints (unwrapped rotary angles and linear travel). Outward-rounded interval forward kinematics encloses the stationary pose or each sweep subspan, including motion between samples. This does not model tool-centre-point compensation or establish how a particular controller moves. Finer cells and more subdivisions can tighten bounds at additional cost; boundary cells can remain uncertain.

The verifier's replay of a cut (step 3) removes more than its samples when the tool stands along Z of the part and no rotary axis moves. The tip then follows a straight line, so the cutter clears a slot, and a cell inside the slot cut so far is removed even when no single sampled pose covers it. How long the move is and how many subdivisions it has no longer matter for what such a cut leaves; the cell size still does. A ramp gets this only where the cutter spans the cell for the whole of the move, and arcs and tilted tools keep the sampled rule. `Stock::cut_sweep`, which recorded stock trials use, also keeps the sampled rule. On a machine whose table or head turns about Z, its bounds can be slightly tighter from engine revision 14 on, because the tool axis is no longer rounded there; bounds from before and after both hold the true volume.

`cargo test -p harness-kinematics --test stock -- --nocapture` shows volume bounds for a lateral blind bore, a tilted tapered cut and a translated sweep. The tests bracket the hand-calculated volumes with a second method (section integration) and require the stock bounds to contain those results within fixed gap limits. The suite also checks that stock remains above an undercut, that a 30° table move follows the arc rather than its chord, and that round bar and oversize blanks are bounded.

### Step 3: collision and limit proof

`verify::VerificationSetup::verify_move` takes solved joints, duration in seconds, cut or traverse intent, and an independent rapid or feed mode. It also takes the work offset, remaining stock and a protected target. It does not use the planner's tip poses. Axes use their declared travel and margins, including bounded rotary axes; continuous rotary axes use unwrapped deltas. Moving axes need a declared speed. Where acceleration is declared, duration must also allow a rest-to-rest move on a shared progress curve under every moving axis's limits. Where a rotary profile declares load limits, the verifier requires workpiece data and checks size, mass and worst-case static gravity torque.

A cut in rapid mode always blocks; its collision check runs as a traverse. Cuts in feed mode require finite, positive declared maximum cutting feed and plunge rates. These constrain tool-tip motion relative to the part along the swept path, including rotary arcs. Plunge is motion toward the tool tip along the current tool axis, not machine Z. The verifier uses conservative bounds on how much the tip can move per unit of joint progress to check that the declared duration can respect those rates and any declared joint acceleration limits. It cannot prove the actual velocity trace or infer the controller's modal state.

Declare each linear axis's `side` as `head` or `table`; its direction follows positive motion of that body, in the machine base frame. The ISO RS-274 post needs positive X, Y and Z to move the *tool* toward part +X, +Y and +Z, so a table axis named X is declared with direction (-1, 0, 0): the table moves toward -X. Compile refuses any other arrangement and names the axis. Omitted sides retain the original head-moving model. A box in `BodyFrame::Machine` stays on the base even when the head and table move. Other boxes may ride the head or table linear chain, follow an indexed rotary link, or be defined in the part frame. Shared rotary motion cancels when comparing attachments on the same chain. The verifier bisects inconclusive tool–body box checks within a fixed budget; a possible contact still blocks if the budget runs out. Declare all relevant bodies, tolerances and intentional body-body or body-stock contacts. A witnessed contact is with declared geometry, not proof of physical contact.

Only the cutter's declared cutting length may enter stock on a cut. The start-of-subspan stock upper bound is used for clearance before replaying removal. A traverse never removes stock. Any violation or unresolved possible contact withholds the next stock state. A rapid traverse starting exactly where the previous verified cut ended can withdraw axially with no rotary motion. For a constant-radius cutter with zero declared radial tolerance and unchanged setup geometry, the cutter's motion below the previous cut's upper cap stays in the already cut bore, so touching the cut wall there is not a collision. Above that cap and for every other tool member, normal stock checks still apply.

A body declared in the part frame with intentional stock contact may rest against the outside of the protected target envelope if the two envelopes are separated by a plane or meet on it. Overlapping envelopes still go through the target penetration check. Tool–body checks do not use this permission.

For a rectangular blank and protected target, use `Stock::box_with_refined_target` before replaying the first cut. It returns the blank and target on the same grid. Declare inner and outer boxes for each, a coarse division count, and `TargetRefinement` with a band half-width and maximum cell edge length in mm. The declared target faces are exact grid planes. Subdivision is limited to Cartesian slabs near those faces, including where slabs cross, and declarations exceeding the total cell budget are refused. The move report describes this coverage as `TargetRefinedGrid`; otherwise it reports `UnrefinedGrid`, where close clear passes may still block on whole-cell uncertainty. A solid or bounded rectangular blank can use refinement; round stock retains the uniform grid.

Use the refined check to reject gouges into the declared protected region, not to certify net shape or tolerance. Exact tool–target contact still blocks. If a nominal finishing pass needs to touch the finished surface, declare where cutting is allowed within the job's tolerance; any material outside the protected region is not checked for gouges. Choose the grid and motion subdivisions for the declared clearances, and do not interpret a cell edge length as a physical error bound. `compare_target` reports grid-level missing and leftover material on matching grids, not part conformance.

`cargo test -p harness-kinematics --test random_moves` compares the verifier with a second model of the machine, tool and stock that shares no code with it. It places random machines at sampled moments and fails when a point lies inside two things and the verifier reported no contact, when a cell called certain was cut, or when a cell was removed that the cutter never covered. The seed is fixed and it takes a few seconds; `RANDOM_MOVES=100` with a release build searches a hundred times further. It finds overlaps by sampling points, so a graze thinner than its samples can pass it.

`cargo test -p harness-kinematics --test verify` uses synthetic declarations, not X1 specifications. A Ø6 mm cutter sweeping a 60 × 40 × 20 mm blank clears the rectangular protected face at 0.1 mm and witnesses a 0.1 mm gouge with a 0.08 mm cell limit in a 0.25 mm band; a 2.5 mm uniform grid reports both as possible contact. The suite also checks rotary collisions between clear endpoints, body clearances under tilt and shared rotation, rapid and excessive-feed cuts, and a translating table fixture contacting a fixed base body. It does not establish actual X1 axis sides, limits, geometry or work offsets, any simulator or controller behaviour, controller feed modes or TCP, fixture compliance, cutting loads, general CAD target ingestion, or an integrated export gate.

### Step 4: 3-axis CAM pipeline, ISO post, independent decoder and release gate

`crates/harness-cam` implements Stages 1 through 9 of [CAM and verification](06-cam-and-verification.md) and the eight-condition [release gate](09-safety-and-release.md) as a standalone Rust crate over `harness-kinematics` and `harness-cutting`:

- **Manifest compiler (`manifest.rs`):** requires explicit tenant, revision digest, machine profile and axis speed limits, spindle limits, controller dialect (`IsoRs274`, `G54`–`G59`, decimal precisions, `G43` policy), work offset, box or round-bar stock blank, minimum-material (`inner`) and maximum-material (`outer`) target envelopes, fixture envelopes, tool assemblies and operations, producing a canonical SHA-256 `CompiledManifest`.
- **3-axis planners (`plan.rs`):** multi-depth facing (`Face`), center-outward offset-ring rectangular pocketing (`PocketRect`), outside-inward boss contouring (`ContourRect`), and single-pass or peck drilling (`Drill`) with separated safe-plane XY and vertical Z rapids, and a lead-off and lift at feed out of each milled level ([why](06-cam-and-verification.md#what-verification-can-and-cannot-prove)), paired with `harness-cutting` force, power, torque and Timoshenko tool-deflection metrics.
- **Simulation, post, independent decode & Stage 8 re-verify (`verify.rs`, `post.rs`, `decode.rs`):** replays planned moves through `VerificationSetup`, posts explicit ISO 6983 / RS-274 G-code with no canned cycles, parses the posted G-code back with a separate lexer and modal interpreter, verifies plan agreement within the declared quantization floor, and replays the decoded motion through stock and collision verification.
- **Release gate (`gate.rs`):** enforces all eight release conditions against exact hashes, permits named-person finding acceptances only for non-uncertain findings, enforces `A0`–`A3` autonomy rules and four-step ordered machine/post qualification, and outputs the NC program, setup sheet and evidence bundle only when every condition holds.

`cargo test -p harness-cam` exercises canonical hashing, zero-default refusals, all four 3-axis strategies, cutting-physics findings, hand-calculated facing stock volume on a refined target grid, multi-tool and indexed 5-axis jobs, tampered G-code coordinates and feed rates, planted fixture collisions and target gouges, and all eight release gate conditions. It also runs random jobs from a fixed seed, each judged from its program text alone by a small control that shares nothing with the crate. Side-by-side camlib comparator jobs are not built yet.

## ToolDance X1 4-axis kit

Mario shared the updated figures from a screenshot of ToolDance's X1 FAQ Part 7 post, under "The Upgraded 4-Axis Module". The figures have not been independently verified. Work sizes are diameter x length.

| Item | Reported value |
|---|---|
| Rotary torque | 6 N·m |
| Work size with tailstock | Stated as 120 x 180 mm |
| Work size without tailstock | Stated as 50 x 250 mm |
| Maximum load | 12 kg |

Public figures for the earlier kit were dia 120 x 160 mm with tailstock and dia 50 x 230 mm without, with no published torque figure. The updated figures above supersede them.

These figures remain unconfirmed. No X1 profile is built in. Step 3 runs the workpiece checks when a supplied profile declares load limits.

## ToolDance X1 workholding

ToolDance's X1 FAQ Part 7 post, from a screenshot Mario shared, describes up to four low-profile vise sets, giving eight clamping positions.

| Fixture setup | Maximum workpiece size (length x width) |
|---|---|
| Single workpiece | 300 x 240 mm |
| Dual station | 350 x 70 mm |
| Eight stations | 110 x 30 mm per station |

Vise counts and workpiece sizes depend on the fixture arrangement. Declare fixture envelopes per job to include them in the step 3 collision model.

## ToolDance X1 public claims (development preview, not verified)

- **Work envelope:** Up to 160 x 160 x 105 mm for 3+2 positional work. For simultaneous 5-axis work, 110 x 110 x 105 mm square or dia 140 x 105 mm round. Older listings quote 80 x 114 x 92 mm and 80 x 80 x 80 mm.
- **5-axis module:** A table-side rotary on a tilt, RTCP (rotary tool-centre-point control), and calibration against an included sphere. No public axis names, trunnion design or angle limits; the profile must declare the actual geometry and limits.
- **Controller:** ToolDance's own RTOS motion controller with 2 kHz interpolation, 200+ block lookahead, and closed-loop NEMA 23 motors with 14-bit absolute encoders. Both rotary modules plug into it. Programs enter via ToolDance Studio or posts for Fusion 360, NX or Mastercam. No public controller manual or G-code dialect was found.

Public coverage: [GizmoCrowd](https://www.gizmocrowd.com/post/tooldance-x1-review) and [CNCRouterInfo](https://cncrouterinfo.com/routers/tooldance-x1/).

## What is not known yet

- The ToolDance X1's G-code dialect, tool-centre-point behaviour in G-code, and tilted-work-plane support; the 5-axis kit's axis names, trunnion design, pivot values and rotary limits.
- Whether this stock representation gives enough accuracy at acceptable speed on larger jobs. This needs a measured comparison.
- How long each step takes. No estimate is given here.
