---
title: "Harness: CAM and verification"
status: Current
last_updated_utc: "2026-12-23"
---

# CAM and verification

This is where a mistake costs a cutter, a spindle or an injury. The pipeline follows camlib's design because it is the only code in the archive built around that fact. It applies to every axis mode, from 3-axis to simultaneous 5-axis.

**Built so far (`crates/harness-cam`):** Stages 1 through 9 are implemented as a pure-Rust library crate on top of `harness-kinematics` and `harness-cutting`: canonical `JobManifest` compilation with zero defaults (`manifest.rs`), 3-axis `Face`, `PocketRect`, `ContourRect` and single/peck `Drill` planners with separated Z/XY rapids (`plan.rs`), move-by-move stock and collision/limit/cutting-physics verification (`verify.rs`), explicit ISO 6983 / RS-274 G-code posting with embedded recipe digests (`post.rs`), an independent G-code lexer/modal decoder, plan comparator and Stage 8 stock re-verifier (`decode.rs`), and the eight-condition hard release gate (`gate.rs`). The hub runs these stages in process through `crates/harness-cam/src/engine.rs`: `lsh job run` records each stage's report, `lsh job export` runs the gate on the hub's own records, and the Mac app shows both ([jobs and setup sheets](21-jobs-and-setup-sheets.md)). Not built yet: side-by-side camlib comparator jobs, 4/5-axis strategies (steps 5–8), and real machine or controller qualification.

## Pipeline

| Stage | Output | Gate |
|---|---|---|
| 1. Declare | Job manifest: revision, machine profile, stock, fixtures, tool assemblies, operations, feeds and speeds | Every value present. No defaults. |
| 2. Compile | Canonical manifest and its digest | Deterministic: same inputs, same digest |
| 3. Plan | Toolpaths per operation | Planner refuses what it cannot do exactly |
| 4. Simulate | Stock state after every move | Each move checked as it is produced |
| 5. Verify | Findings: collisions, gouges, limits, leftover material, target comparison | No unaccepted finding |
| 6. Post | Machine program for a declared controller dialect | Only words the controller needs |
| 7. Decode | Motion recovered from the posted text by independent code | Matches the plan within stated tolerance |
| 8. Re-verify | The decoded motion replayed through stock checks | Same result as stage 5 |
| 9. Export | Program plus setup sheet plus evidence bundle | Refused unless stages 1 to 8 passed for these hashes |

## Rules

1. **No assumed machine, tool or cutting data.** If the manifest lacks a tool length or a feed, the job does not compile.
2. **Refuse rather than approximate.** No check is relaxed to get a pass.
3. **The post is not trusted.** The decoder is separate code.
4. **Uncertainty is carried.** Stock is held as "certainly present" and "possibly present". A check that cannot decide returns "uncertain", which blocks export like a failure.
5. **Display is not proof.** An animation or a rendering never counts as verification.
6. **Acceptances are explicit.** A person may accept a specific finding; the acceptance is recorded with their name and the hash it applies to.

## What verification can and cannot prove

| Can prove (within stated tolerance) | Cannot prove |
|---|---|
| The planned moves do not hit declared fixtures or protected surfaces | That the real fixture is where the manifest says |
| The planned moves stay inside declared machine limits | That real work offsets and tool lengths match |
| The stock ends close to the target | That the real stock matches the declared stock |
| The posted program matches the plan | How a real controller handles rapids, look-ahead or modal state it was not modelled for |

The right-hand column is closed by the device layer and by physical steps: probing, tool measurement, setup confirmation and a first-article inspection. See [Safety and release](09-safety-and-release.md).

The posted program can only shift the work zero. The ISO RS-274 post writes part coordinates under G54 to G59 and no rotation, tilted-plane or tool-centre-point command, so the reader reads X, Y and Z the same way. That reading is true only while the part's axes are the machine's axes. So compile refuses a work offset that turns the part (its X or Z direction away from the machine's), and the post and the reader each refuse a pose with a rotary away from 0. A control moves the axis *named* X by the X word. So compile also refuses a machine profile whose linear axes are not named X, Y and Z, or whose axis moves the tool another way than its own word means, and the refusal names the axis. The reader refuses the same profiles in its own code. Without this, a profile with X the wrong way round would be planned, read back and checked as one part, and cut as its mirror image. A dialect that declares how its controller applies rotation, with the post writing that command and the reader modelling it, is the way to lift this ([tool-centre-point mode](15-multi-axis-engine.md)).

The plan places each tool's tip from that tool's declared gauge length. The controller does the same only with tool length compensation (G43 H with the tool number). So when the dialect does not use it, compile refuses a job whose operations use more than one tool, and names the tools. Without it, every tool after the first would cut off by the difference in gauge length. The editor shows this on the machine setup.

A rectangular pocket is cut in rings with square corners, and so is a rectangular contour with more than one pass. Two rings a stepover apart leave a pin at a corner when a point there is farther than the cutter's floor radius from both. That happens once the stepover is above about 0.8536 of the floor diameter. So compile caps the stepover of both at 0.85 of the cutter's certain floor diameter: twice its radius at the tip less its undersize tolerance. The refusal gives the largest stepover it accepts. The leftover check cannot see such a pin: the target is a box, which says nothing about the inside of a pocket, and a boss that stands on a plate needs a box that takes in the plate. A face's stepover is capped at the certain floor diameter itself: straight passes farther apart than the flat of the cutter leave ridges as high as its corner radius.

A milling cutter leaves each level it has finished at feed, not in a rapid. It still stands on the floor and against the wall it has just cut, and its real radius is known only within its tolerance, so a rapid straight up could rub. Verification allows such a rapid only for a cylinder of exactly known radius, and a library cutter always has a diameter tolerance. So the plan leads the cutter off the wall, lifts it at feed to the retract plane, and only then goes up in a rapid. The lead is both radial tolerances plus 0.2 mm, in X and in Y. In a pocket it goes from the corner towards the middle, and no further than the middle. On a contour it goes towards the corner of the boss, at most 0.146 of the cutter's least radius, which keeps it inside the slot it has cut and clear of the boss. Where there is no room, as in a slot as wide as the cutter, it lifts at feed where it stands. A face has no wall, so it only lifts. A cutter that ends wholly off the blank has nothing to leave and goes up in one rapid. The lead-off and the lift are cuts, checked like any other move. A lead-off alone would not be enough: the floor under the cutter is stock too.

Before each spindle stop, tool change and the program end, the spindle goes straight up to a safe machine height. The dialect declares it as `safe_retract_machine_z_mm`: a machine Z position, in the frame of the travel. It has no default, so a job whose dialect has none does not compile. Compile also refuses a height outside the Z travel less its margin, one with more decimals than the program writes, and a Z axis that does not move the tool straight up. The plan refuses a height that is not above the job's home position. The post writes the retract as `G53 G49 G00 Z` with the declared number. `G53` was chosen over `G91 G28 Z0`: it is one block that leaves `G90` and the work offset as they were, and it goes to a number that the post, the reader and the verifier all know. `G28` goes to a reference point stored in the controller, which the harness cannot see, and needs `G91` and `G90` around it. The retract is the last planned move of each operation that a tool change or the end follows, so the stock and collision checks follow it up. The reader decodes it as a machine move and compares it with the plan. It refuses `M05`, `M06` and the program end unless a retract came first, and any other `G53` block. Between two operations with the same tool there is no stop, so no retract. The post also writes the retract once at the start, from wherever the spindle stands; that move is not checked, because where it starts is not known. Two things are taken on trust from the controller and are proven only at qualification: that `G53` goes to the machine position it names whatever the tool length offset, and that a tool change leaves the spindle inside the travel at or above the safe height. The setup form asks for the height and fills it from the top of the Z travel less its margin. Setups declared before it was asked for still replay, but their jobs are refused until a new setup declares it.

The program writes each number with the decimals its dialect declares. So compile refuses a spindle speed, feed, plunge feed, drill retract feed or floor height with more decimals than that, and gives the rounded number to use instead. Without it the program would run a number that verification did not check and the setup sheet did not print. Positions in X and Y are not held to it, because a hole on a circle has no short decimal; the program is read back and verified as written.

Many controllers move each axis of a `G00` rapid at its own fastest rate, so the axes do not finish together and the tool leaves the straight line. The dialect declares this as `rapid_motion`: `independent` or `interpolated`. Left out, it reads as `independent`, the safe reading, and it is written only when `interpolated`, so a manifest that leaves it out keeps its digest. With `independent`, verification checks each rapid over the whole box between its ends, in one enclosure, with only the two ends as witnesses: a contact anywhere else in the box is uncertain, which blocks. The plan already moves Z and X Y apart, so most rapids are a line or a flat rectangle and the box costs little. A machine setup does not ask: the template's setups are read as `independent`.

Controls differ on what a `G53` move does to the tool length offset: some keep it in force, and some cancel it until the next `H` word. Some also move Z by the offset at once when `G43` or `G49` stands on a block with no Z word. The program does not depend on either. `G49` is written on the retract block, whose own target fixes where Z goes, so the offset is off afterwards on every control. `G43 H` is written on the next block that moves Z in work coordinates, which is the descent to home after each tool change. The reader follows the offset both ways at once, kept and cancelled, and refuses a move in work coordinates while the two differ. It also refuses `G43` with no Z word and `G49` anywhere but on a retract. None of these behaviours was confirmed on a named control: a search on 2026-12-22 found no maker's page that settles what `G53` does to the offset, which is why the program is written to be right either way. A test runs the posted program through a small control of its own, in every combination of these behaviours, and holds it to the planned axis positions.

A tool change macro may leave any mode changed, and an operator may start a program again from a tool change. So after each tool change the post writes the whole modal state again (`G90 G21 G17 G94 G40 G80` and the work coordinate), and the reader takes none of it as still in force.

Where a tool change leaves the spindle is not known, so the post does not go straight to home after it. It writes `G53 G49 G00 Z` to the safe machine Z, then `G00 X Y` across to over home, then `G43 H G00 Z` down to home (`G00 Z` when the dialect does not use tool length compensation). The reader requires exactly that order, and the approach is not one of the moves it compares with the plan. Verification checks the new tool anywhere in the travel at or above the safe machine Z, with the rotaries at their home angles, then the descent to home. A fixture or part that stands above the tip at the safe machine Z anywhere in the travel blocks the job. This is used in place of a declared tool-change position, which no setup records.

The reader shares no motion maths with the planner. The planner places the tool with the machine's pose solver and times each move with its own model. The reader turns X, Y and Z words into axis positions from the declared axis directions and sides, the spindle nose, the tool axis, the work offset and each tool's gauge length, by its own three by three solve, and refuses a position outside the travel less its margin. It also refuses a position or feed written with no decimal point, which many controls read in their smallest unit. Every rotary stays at 0, so that solve is the whole reading. It times each move itself, from the declared axis rates and accelerations and the programmed feed. The comparison then checks the plan's axis positions against the reader's. A test fails if the reader's source names the planner's solver or timing. Stage 8 still replays the decoded moves through the same stock and collision verifier as stage 5. Separating that is out of reach for now: it is most of the engine. So a fault in that verifier would show in both stages alike.

Stated tolerance has a floor set by program decimal places, mesh error and stock cell size. The evidence bundle reports that floor.

## Engine

The harness builds its own machining engine, covering 3-axis, 4-axis, 3+2 and simultaneous 5-axis. See [Multi-axis machining engine](15-multi-axis-engine.md).

| Option | Licence | Role |
|---|---|---|
| Our own engine | Ours | **The engine.** Designed for five axes from the start; 3-axis is its simplest case. |
| camlib | MIT | The model for verification design, and an independent comparator for 3-axis results. 513 tests pass here. Experimental, unproven on machines, no 4 or 5-axis. |
| FreeCAD CAM | LGPL | Offline comparator. Many operations and about 45 post scripts; no independent verification. |
| OpenCAMLib | LGPL-2.1 | Offline comparator for cutter-location results. |
| Commercial CAM | Paid | Not used as the engine. May serve as an outside comparison during qualification. |

No reviewed open code plans or verifies 4-axis or 5-axis work, so there is nothing to adopt for it.

## Qualifying a machine and post

A machine profile and its post are untrusted until they pass, in order:

1. Decoder agreement on a fixed set of test programs.
2. A dry run in air with a person at the machine.
3. Cutting a standard test part in soft material.
4. Measuring that part and recording the result against the profile.

Steps 2 and 3 need the program, which the release gate holds back until the machine is qualified. So a named person can save it for the next of those steps only, with `lsh job qualification-export` or from the Gate tab. Everything else the gate asks must pass, an approval included. The file is the approved program with four comment lines added at the top ("QUALIFICATION STEP 2 ONLY: DRY RUN", "NO STOCK IN THE MACHINE"), and the independent reader checks that no move changed. Its setup sheet says the same on every page. It is not a release, and step 2 or 3 cannot be recorded until its program was saved. Step 4 measures the part cut in step 3, so it needs no program ([decision 0008](decisions/0008-qualification-export.md)). The comments are words: nothing stops a person loading metal for a dry run, and not every control shows them.

Each step produces evidence stored against the profile version, the post version, the controller settings and the spindle nose outline. A change to any of them goes back to step 1. The hub holds it to that: a job file that keeps the same names but, say, turns off tool length compensation or claims straight-line rapids does not inherit the steps.

The post has a version of its own, `POST_VERSION` in `crates/harness-cam/src/post.rs`, raised whenever the program text for the same plan changes. A test keeps a whole program for each version and fails when the text changes without a new one. The setup of a machine names the post version, the qualification steps are recorded for it, and compile refuses a job whose setup names another. So steps recorded for older programs never count for the ones the engine writes now. Post 0.2.0 (2026-12-22) cancels the tool length offset on every retract and turns it on again after it; a setup declared for 0.1.0 has to be declared again.

## Feeds, speeds and tool life

Cutting data is declared per tool, material and machine, with its source: maker's data, our own trial, or inferred. Measured results from MHS (spindle load, cycle time, tool wear) and inspection update the data through a reviewed process, not automatically. The quoting engine's learning modules already separate real from simulated evidence; the harness keeps that separation.

The arithmetic that links these values is built in `crates/harness-cutting`: surface speed, chip load, maximum and mean chip thickness, material removal rate, cutting power, spindle torque, and tool tip deflection as a stepped cantilever. It keeps the revolution-averaged force (for power and torque) apart from the per-tooth peak force (for deflection and holding loads), and it accepts a specific cutting force only once it is corrected to the cut's chip thickness. The peak force is summed over the teeth in the cut, each at its own chip, as vectors. An edge force the material declares counts in the peak force, the power and the torque. A corner radius, a taper or a ball end is priced in short lengths of its edge (`crates/harness-cutting/src/edge.rs`): each stands at its own radius, takes a thinner chip that needs more force for its size, and is longer than it is high. Each length is taken at its widest, so the sum is never less than that of finer slices. The force of a pass beside the last came out 0.2% to 1.6% above 400 slices worked apart, on a 10 mm cutter with a 2 mm corner; its power 11% to 39% above, because the width of cut is measured at the cutter's side. `crates/harness-cam` evaluates these checks per operation against declared spindle power, spindle torque and optional tool deflection limits.

The width and depth of each cut come from the metal the tool meets, not from what the job types. The planned moves are followed in order over the largest shape the stock may have. At places a fifth of the cutter's radius apart along every move (at most 512 places), 32 points of the cutter's leading half are asked whether they stand in metal that no earlier move, level or operation has taken away (`crates/harness-cam/src/engagement.rs`). So the outermost pass of a contour counts as the slot it is, the first pass of a face as half the cutter, and stock above the declared top as deeper metal. Moves straight down, in a drill or a plunge, are checked for power and torque by the published drilling formula, with the edge force the material declares acting along every lip. Each finding names the move, the width and depth of its cut, and says that they were worked out from the toolpath.

This is geometry on the path rather than a reading of the simulated stock. The verifier's grid is as coarse as the job declares it, often a quarter of the cutter, which is too coarse to measure a width of cut and would refuse good jobs. A width is measured from the side of the cutter it reaches from, so a cut in the middle counts as wider than it is. A sliver of metal that lies between the places and points looked at can be missed. Among 4001 random operations, compared with a separate simulation on 0.2 mm posts, three met one the plan did not count: less than 1 mm² over an operation, seen from above, such as a corner 0.6 by 0.8 mm left standing. Otherwise the plan was never less, to the size of a post. A short run of the same comparison is among the tests.

Many end mills have no edge at their centre and break if they are sent straight down into metal. A pocket starts that way, and so can a contour, a face or a hole. So the plan refuses a move straight down that meets metal under the middle half of the cutter, unless the tool is declared to cut at its centre (`centre_cutting`) or its edges run to a point on its axis, as a drill's do. The refusal gives the move and the depth, and says what to do: declare it when the maker says so, use another tool, or drill a hole first where the cutter goes down. There is no ramped entry yet.

Deflection needs the tool's structural sections, from the tip up to the holder face. Compile refuses a list that does not add up to the stick-out within 0.5 mm. A stored list that does not say which end it starts from is checked in the worse of the two orders, and the finding says so.

The cutting maths holds no material or tool data, and it has not been checked against a measured cut.
