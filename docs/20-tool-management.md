---
title: "Harness: tool management"
status: Proposed
last_updated_utc: "2026-12-22"
---

# Tool management: spec and plan

Tool management is the shop's record of its cutting tools. The hub holds it like every other record, so that planning, posting, simulation and machine set-up all agree on which tool is which. It is a module of this repository, `crates/harness-core/src/tooling.rs`, on the same hub, event log, artifact store and tenant boundary as everything else.

**Status: steps 1 to 9 and a Tools section in the Mac app built on branch `feat/tool-management`, merged into `main` at `d85ba19`. The Mac app forms to define cutters and holders, declare a tool capacity, record cutting data and attach evidence are built as [step D of jobs and setup sheets](21-jobs-and-setup-sheets.md#step-d-the-tool-forms), merged into `main` by PR 96.** This page was written on 2026-12-10 from the documents and code on `main` at `afedbfb`, then corrected to match what was built. No design decision here is final until Mario approves it. Each [decision below](#decisions-for-mario) has a default that holds until Mario says otherwise, and the code follows those defaults. [Built so far](#built-so-far) says what exists, and [Limits](#limits) says what it does not do.

This is records, rules and commands only. Nothing here writes G-code, talks to a machine or changes the machining engine.

In this page "tool" means a cutting tool. The tools an agent calls are called commands here, to keep the two apart ([tools and agent loop](04-tools-and-agent-loop.md) uses "tool" for those).

## The gap today

| What exists | Where | What it lacks |
|---|---|---|
| A tool model: cutter, shank, holder and spindle nose as revolved profiles, cutting length, measured gauge length with a tolerance, cutter radial tolerance | `crates/harness-kinematics/src/tool.rs` ([engine step 1](15-multi-axis-engine.md#step-1-machining-review-follow-up)) | Any record of which real tool it describes. Every job declares its tools from scratch |
| A job manifest tool declaration with a tool number, flute count and nominal diameter | `crates/harness-cam/src/manifest.rs` ([CAM step 4](15-multi-axis-engine.md#step-4-3-axis-cam-pipeline-iso-post-independent-decoder-and-release-gate)) | Any link to a measured, loaded tool |
| Shop machine profiles with a list of tool diameters and reaches, for DFM | `crates/harness-core/src/shop.rs` | Tool numbers, stations, tool length, diameter or mass limits |
| Cutting data labelled by source in a manifest (`maker_data`, `measured_trial`, `inferred`) | `crates/harness-cam/src/manifest.rs` | A library to take it from |
| Promoted practices with measured or simulated evidence | `crates/harness-core/src/research.rs` ([R&D harness](16-rnd-harness.md)) | A place where a practice becomes a feed and speed for a tool |

So today nothing says that tool 3 on a machine is a particular 6 mm carbide flat in a particular collet chuck, measured at a particular gauge length by a named person, with so many minutes of cutting on it.

## Design rules

1. **The library is the record; the engine model is built from it.** The hub stores typed definitions. It builds the engine's `ToolAssembly` on demand, and the engine's own checks decide whether the result is valid. No engine type is stored.
2. **Declared and measured stay apart.** A definition states nominal sizes. A measurement is a separate, appended record with who, when and how. Nothing is overwritten.
3. **A measurement is a fact, not a request.** A value outside its tolerance is recorded and reported as a finding. It is never refused. What it blocks is later use.
4. **No defaults.** A tolerance, a stick-out or a machine limit is declared or it is absent. An absent limit is not checked and the reply says so.
5. **Nothing moves on its own.** Passing a life limit gives a finding; it does not change a tool's status. A person changes status, with a reason.
6. **Wear belongs to the physical cutter.** A cutter keeps its serial, its use and its status when it moves to a new holder or a new stick-out.
7. **Machine limits are declared beside the machine profile, not in it.** A shop machine profile is hashed and bound into DFM evidence and quotes. Adding tool capacity to it would make every existing quote stale. See [decision 1](#decisions-for-mario).

## Records

| Record | What it is | Key rule |
|---|---|---|
| **Cutter definition** | A kind of cutter: type, sizes, flutes, substrate, coating, maker and part number | Identified by an id and the hash of its contents. A changed definition is a new id |
| **Holder definition** | A kind of holder: type, spindle interface, clamp range, projection below the gauge line, body profile, mass | As for a cutter definition |
| **Tool assembly** | One physical cutter, by serial, in one holder at a declared stick-out, with declared tolerances. The thing that goes in the spindle | Its declared gauge length is the holder projection plus the stick-out. A new stick-out is a new assembly |
| **Cutter serial** | One physical cutter: its definition, life limits, use and status history | Created by the first assembly that names it. In at most one assembly that is not dismantled |
| **Measurement** | Gauge length, and optionally diameter, measured for one assembly, with method, instrument, machine, evidence, who and when | Appended, never overwritten. The latest one counts |
| **Tool capacity** | For one declared machine: automatic or manual change, the number of stations, and optional limits on gauge length, tool diameter, mass and spindle interface | Names the machine profile and pins its digest. A later re-declared profile makes it stale |
| **Loading** | Which assembly is in which station of which machine | One assembly per station, one station per assembly |
| **Cutting data** | Spindle speed, feed and plunge (and optionally step-down and step-over) for a cutter definition in a material, optionally on one machine | Labelled declared, simulated or measured. A simulated or measured entry may name the R&D practice it came from |

### Cutter definition fields

| Field | Rule |
|---|---|
| `kind` | `flat`, `ball`, `bull_nose`, `drill`, `spot_drill`, `chamfer` or `engraving` |
| `diameter_mm` | The cutting diameter. Positive. This is not the shank: real libraries keep a 0.5 mm cutter on a 3.175 mm shank |
| `shank_diameter_mm` | Positive |
| `flutes` | 1 to 128, as the CAM compiler accepts |
| `cutting_length_mm` | Positive. For a ball, at least the radius; for a bull-nose, at least the corner radius; for a pointed kind, at least the length of the point |
| `reach_mm`, `neck_diameter_mm` | Optional. Reach is from the tip to the end of a reduced neck. If reach is longer than the cutting length, the neck diameter is required and no larger than the cutting diameter |
| `overall_length_mm` | Longer than the reach (or the cutting length) |
| `corner_radius_mm` | Required for `bull_nose`, more than zero and less than the radius. Not allowed for other kinds |
| `point_angle_deg` | Required for `drill`, `spot_drill`, `chamfer` and `engraving`: the included angle, more than 0 and less than 180 |
| `tip_diameter_mm` | Optional for `chamfer` and `engraving`, at least 0 and less than the diameter |
| `centre_cutting` | Optional, true or false: whether the end cuts right across to the centre, so the tool can go straight down into metal. The maker says. Left out, it is not known, and the job may say. When neither says, the shape of the end decides: a cutter whose edges run to a point on its axis (a ball, or a chamfer or engraving cutter with no flat at its tip) may be sent straight down into metal, and any other is not. So say false for a ball that the maker says cannot be plunged. A drill or spot drill always cuts at its centre, so false is refused for it |
| `substrate`, `coating`, `maker`, `part_number`, `note` | Text. Substrate is required, the rest optional |
| `mass_g` | Optional |

### Holder definition fields

| Field | Rule |
|---|---|
| `kind` | `collet_chuck`, `side_lock`, `shrink_fit`, `hydraulic`, `milling_chuck` or `other` |
| `interface` | Text, for example a taper name. Compared exactly with a machine's declared spindle interface |
| `clamp_min_mm`, `clamp_max_mm` | The shank diameters it holds. A shank outside the range is refused |
| `projection_mm` | From the holder face (where the cutter comes out) to the gauge line |
| `body` | Revolved profile from the holder face (z = 0) to the gauge line (z = projection), as radius at each z |
| `min_grip_mm` | Optional. The least shank length it must hold |
| `maker`, `part_number`, `mass_g` | Optional |

### Tool assembly fields

| Field | Rule |
|---|---|
| `cutter`, `serial`, `holder` | The cutter definition, the physical cutter's serial and the holder definition |
| `stick_out_mm` | Longer than the cutter's reach, so no flute or neck is inside the holder. At most the overall length less the holder's minimum grip (or less than the overall length when no grip is declared) |
| `gauge_tolerance_mm` | Required. How far a measured gauge length may be from the declared one |
| `diameter_tolerance_mm` | Required. How far a measured diameter may be from the nominal one |
| `mass_g` | Optional. Needed only to load into a machine that declares a mass limit |

## Rules the hub enforces

Every rule is checked when the command is planned. Replay checks each rule again, except size and text limits: the most flutes, stations and holder body points, and how long or blank a note or reason may be. Those are checked when planned only, so a tighter limit never stops an older log from reading.

| Command | Refused when |
|---|---|
| Define a cutter or holder | The id exists; a size is not positive and finite; a kind-specific field is missing or not allowed; the lengths are out of order; a clamp range or body profile is malformed |
| Assemble | The id exists; the cutter or holder is unknown; the shank is outside the holder's clamp range; the stick-out is not longer than the reach, or leaves less than the minimum grip; a tolerance is negative; the serial is in another assembly that is not dismantled; the serial belongs to another cutter definition; the serial is broken or retired |
| Measure | The assembly is unknown or dismantled; a value is not positive and finite; the evidence is not a stored artifact; the machine is named and not declared. An out-of-tolerance value is recorded with a finding |
| Dismantle | The assembly is loaded or already dismantled |
| Declare tool capacity | The machine profile is not declared in this tenant; the station count is 0 or above 1,000; a limit is not positive; a tool already loaded would break the new declaration (a station beyond the new count, or a limit it exceeds); the same declaration is already in force |
| Load | No tool capacity for the machine; the machine profile was declared again after the capacity, so the capacity is stale; the station is out of range or occupied; the assembly is dismantled or already loaded anywhere; its cutter is not in service; it is longer, wider or heavier than a declared limit; a mass limit is declared and the assembly states no mass; a spindle interface is declared and the holder's differs |
| Unload | The assembly is not loaded |
| Set life | Neither minutes nor a count is given; a value is not positive; the serial is unknown; the reason is blank |
| Record use | Neither minutes nor a count is given; a value is not positive; the serial is unknown |
| Set status | The serial is unknown; the reason is blank; the change is not allowed: in service to worn, broken or retired; worn to in service, broken or retired; broken to retired; retired to nothing |
| Record cutting data | The cutter definition is unknown; a value is not positive; a named machine is not declared; a `declared` entry names a practice; a named practice is unknown, retired, or of the other evidence kind |

A loaded tool can still be marked worn, broken or retired, because that is what happened. Lookups then report it as not usable, and a new load of it is refused.

## How it connects to the engine's tool model

The hub builds a `harness_kinematics::ToolAssembly` from an assembly record. The caller supplies the spindle nose profile, measured from the gauge line, because that belongs to the machine and is declared in the job manifest, not in the library.

| Engine member | Built from |
|---|---|
| Cutter segment | The cutting profile from the tip to the cutting length, then the neck to the reach |
| Cutting length | The definition's cutting length |
| Shank segment | The shank diameter from the reach to the stick-out |
| Holder segment | The holder body profile, moved up by the stick-out |
| Spindle nose segment | The caller's profile, moved up by the declared gauge length |
| Gauge length | Holder projection plus stick-out |
| Measured gauge and its tolerance | The latest measurement and the assembly's gauge tolerance |
| Cutter radial tolerance | Half the diameter tolerance inward; half the diameter tolerance plus the largest chord gap outward |

Cutting profiles by kind:

| Kind | Profile from the tip |
|---|---|
| `flat` | Full radius at the tip, straight up |
| `ball` | A quarter circle drawn as chords from the tip to the full radius, then straight up |
| `bull_nose` | A flat bottom out to the radius less the corner radius, a quarter circle drawn as chords, then straight up |
| `drill`, `spot_drill` | A cone of the point angle from a sharp tip to the full radius, then straight up |
| `chamfer`, `engraving` | A cone of the point angle from the tip diameter to the full radius, then straight up |

The arc is split into chords until each chord's gap to the arc is at most 0.001 mm, with at most 256 chords. Equal chords would not do: near the tip of a ball the radius changes fastest, and 32 equal chords left a gap of about 0.037 mm there on a 6 mm ball. A chord lies inside its arc, so a chorded profile is never larger than the real one. The largest gap at one height between a chord and its arc is at the chord's middle angle, where the arc's tangent is parallel to the chord. The hub computes that gap exactly for every chord and adds the largest to the outward tolerance, as [engine step 2](15-multi-axis-engine.md#step-2-stock-proof) requires for a curved cutter drawn as a polyline. The full radius is a vertex, so the compiled cutter's largest radius equals the nominal diameter, as `harness-cam` checks.

Where a neck or shank is wider than the cutter, the change of diameter is drawn as a step at the lower end. The real taper lies inside that step, so collision checks see more tool, not less.

If the latest measurement is outside the gauge tolerance, the hub refuses to build the engine assembly and says which measurement. The engine would refuse it anyway (`MeasuredGauge`). It does not fall back to the nominal length, because the measurement says the nominal length is wrong.

`harness-cam` turns the engine assembly into its `ToolDeclaration` with a tool number (`ToolDeclaration::from_library`), so a job manifest can name library tools instead of typing them out ([build step 9](#build-order)). The library holds no material stiffness, so the declaration has no structural sections; a job operation with a deflection limit is refused until the job states them.

## How it connects to the rest

| Part | Connection | When |
|---|---|---|
| Machine profiles (`shop.rs`) | Tool capacity names a declared profile by name and pins its digest. The profile itself is unchanged. Its DFM tool list stays as declared | This plan |
| [R&D harness](16-rnd-harness.md) | A cutting data entry labelled simulated or measured may name the practice it came from. The hub checks the practice is in force and of that evidence kind. Cutting data copies the numbers; the practice stays the evidence. Nothing here repeats the verdict rule | This plan |
| [Run ledger](17-run-ledger.md) | A command run with `--link` is tied to a run attempt like any other, so use recorded during a run names that run | This plan, through the existing link |
| Phase 4: plan and verify ([roadmap](13-roadmap.md)) | The job manifest names library assemblies and tool numbers. The planner gets cutter geometry and cutting data from the library. The export gate can require that every tool the job names is loaded and usable, by the lookup below | Later. No job manifest record exists in the hub yet |
| Phase 5: first machine | Tool measurements from the machine's setter or a presetter become setup evidence. Run records give the minutes of use. The first machine gets a tool capacity declaration | Later |
| Phase 7: close the loop | Measured cutting data and measured wear come back through R&D experiments and become practices. Tool life limits are set from measured wear | Later |

## Lookups

Both are pure functions over the tenant's state, so they give the same answer live and after replay. Both are commands that write nothing.

A tool is **usable** on a machine when it is loaded there, its cutter is in service, its use is under every declared life limit, its latest measurement is inside its tolerances, and the machine's tool capacity is not stale. With the defaults below, a tool that has never been measured is not usable ([decision 4](#decisions-for-mario)).

| Lookup | Question | Answer |
|---|---|---|
| `tooling.find` | Which loaded tools on machine M can do X? X is any mix of kind, smallest and largest diameter, least reach, and a material with cutting data | The usable tools that fit, with station, gauge length and cutting data; then the loaded tools that fit but are not usable, each with why |
| `tooling.check_job` | Is every tool this job names loaded on machine M and usable, optionally in the station it expects? | Per tool: loaded or not, station, status, life, measurement and capacity, and `passed` true only if every tool passes |

There is no job manifest record yet, so `check_job` takes a plain list of assemblies (and optional stations). It does not build a job manifest.

## Commands

All are staff only. Each returns the standard [result shape](04-tools-and-agent-loop.md#result-shape).

| Command | `lsh` form |
|---|---|
| `tooling.define_cutter` | `lsh tooling define-cutter <id> <spec.json>` |
| `tooling.define_holder` | `lsh tooling define-holder <id> <spec.json>` |
| `tooling.assemble` | `lsh tooling assemble <id> <spec.json>` |
| `tooling.measure` | `lsh tooling measure <assembly> --gauge-length <mm> [--diameter <mm>] --method <presetter\|on_machine_setter\|touch_probe\|manual> --instrument <text> [--machine <name>] [--evidence <digest>] [--note <text>]` |
| `tooling.dismantle` | `lsh tooling dismantle <assembly> --reason <text>` |
| `tooling.declare_capacity` | `lsh tooling declare-capacity <machine> <spec.json>` |
| `tooling.load` | `lsh tooling load <assembly> --machine <name> --station <n>` |
| `tooling.unload` | `lsh tooling unload <assembly>` |
| `tooling.set_life` | `lsh tooling set-life <serial> [--minutes <n>] [--count <n>] --reason <text>` |
| `tooling.record_use` | `lsh tooling record-use <serial> [--minutes <n>] [--count <n>] [--note <text>]` |
| `tooling.set_status` | `lsh tooling set-status <serial> --status <in_service\|worn\|broken\|retired> --reason <text>` |
| `tooling.record_cutting_data` | `lsh tooling record-cutting-data <cutter> <spec.json>` |
| `tooling.cutting_data` | `lsh tooling cutting-data <cutter> [--material <text>] [--machine <name>]` |
| `tooling.show` | `lsh tooling show <assembly>` |
| `tooling.find` | `lsh tooling find --machine <name> [--kind <kind>] [--min-diameter <mm>] [--max-diameter <mm>] [--min-reach <mm>] [--material <text>]` |
| `tooling.check_job` | `lsh tooling check-job --machine <name> --tool <assembly>[@<station>] ...` |
| `tooling.overview` | `lsh tooling overview` |

`check-job` exits with code 3, as a check that did not pass, when `passed` is false, like the other checks.

`overview` reads the whole library in one reply, for a screen: every assembly with its station, status, use, life limit, latest measurement and whether it is usable where it is now (with each reason when not); every declared machine with its capacity, whether that capacity is stale, and every station from 1, empty ones included; every cutter and holder definition; and every serial, with the assembly it is in now or none. A tool in no machine is never usable, and its reasons say so without naming a machine. `show` also gives each measurement with the hub's verdict on it (inside tolerance or not, and by how much), the statuses the cutter may move to, the life limit and how far past it the cutter is, every cutting data entry for the cutter, and the same standing as `overview`.

MCP and HTTP tools are not part of this plan. Research commands are not on the gateway either. They are listed under [not built](#not-built). The Mac app has a Tools section; see [the Mac app's Tools section](#the-mac-apps-tools-section).

## Build order

Each step ends with a proof, is one commit, and comes with tests that fail without it. Every step's tests include its refusals, each with a useful message, and a replay check.

| Step | Build | Proof |
|---|---|---|
| 1 | Plumbing (event, state, command, ids), cutter and holder definitions, cutter profiles for the engine | Every kind builds an engine cutter the engine accepts; the chorded ball and bull-nose profiles stay inside the exact arc and within the reported tolerance of it; each bad definition is refused; the state replays from the log; another tenant sees nothing; customers are refused |
| 2 | Tool assemblies and the engine assembly | The declared gauge length is projection plus stick-out; the engine accepts the built assembly with a supplied spindle nose; each assembly rule is refused |
| 3 | Measurements | History kept in order; the latest counts; an out-of-tolerance value is recorded with a finding, and the engine assembly is then refused; a value inside tolerance reaches the engine as its measured gauge |
| 4 | Tool capacity, loading, unloading, dismantling | Two assemblies in one station, one assembly in two machines, an unknown machine, a station out of range, too long, too wide, too heavy, no mass, the wrong interface and a capacity that would orphan a loaded tool are each refused |
| 5 | Life and status | Use adds up; passing a limit is a finding and not a status change; each disallowed status change is refused; a worn, broken or retired cutter cannot be loaded or assembled again; life and status follow the serial into a new assembly |
| 6 | Cutting data | Entries keep their label and are never averaged; a practice is checked for existence, retirement and evidence kind |
| 7 | Lookups | `find` and `check_job` give the expected answers for loaded, unloaded, worn, over-life, unmeasured, out-of-tolerance, wrong-station and stale-capacity tools, and the same answers after replay |
| 8 | `lsh tooling` commands | A CLI test takes a tool from definition to a passing job check, shows a refusal's exit code and message, and `lsh verify` replays it |
| 9 | `harness-cam` bridge from a library assembly to a `ToolDeclaration` | A job manifest built from library tools compiles; an out-of-tolerance one is refused |

Steps 1 to 5 are a clean stopping point if the work runs long.

## Limits

These hold for what is built.

- **Machines are in the shop tenant only.** Machine profiles can only be declared in the configured shop tenant, so tool capacity and loading work only there.
- **A station is the tool number.** Programs call a tool by the station it is loaded in. A random-pocket changer, where a tool number and a pocket differ, is not modelled ([decision 2](#decisions-for-mario)).
- **A manual machine's stations are its tool table.** "Loaded" means it has an entry in the tool table. Which one tool is in the spindle now is not recorded.
- **Neighbouring stations are not checked.** A large tool that needs its neighbours empty is not refused.
- **Holders do not wear.** Only the cutter has use, a life limit and a status. A holder is not tracked as a physical item.
- **No regrind.** A reground cutter has new sizes, so it is a new definition and a new serial. The link between them is not recorded.
- **Kinds outside the seven are not recorded.** Taps, thread mills, reamers, face mills with inserts and form tools need their own profiles first.
- **Cutting data is copied, not computed.** It is not checked against the spindle limits, the cutting maths or the practice's conditions.
- **The DFM tool list in a machine profile is separate.** DFM does not read the library ([decision 6](#decisions-for-mario)).
- **Use is what someone records.** Nothing counts minutes from a machine yet; that needs phase 5 run records.
- **The spindle nose comes from the caller.** The engine assembly and the `harness-cam` declaration need a spindle nose profile, which no record holds yet.
- **No stiffness in the library.** A `ToolDeclaration` built from the library has no structural sections, so deflection is not checked until the job states them.
- **`find` matches a material only through cutting data.** A tool with no cutting data for the material is not listed for it, even if it could cut it.
- **A tool is usable only where it is loaded.** `show` and `overview` judge a loaded tool on the machine it is in, and say a tool in no machine is not usable. In the Mac app, the Job check tab asks about another machine (`check-job`). `find`, which lists tools that could do a job, has no screen in the app: it is `lsh` only.
- **Tooling events are not in the Mac app's Activity page.** Activity reads the workspace tenant's log, and tooling is recorded in the shop tenant.
- **Evidence is stored first, then named.** The Mac app stores an evidence file in the shop with `add-artifact`, then sends the measurement with its digest. If the hub refuses the measurement, the stored file stays in the shop and nothing names it. `lsh` callers store the file themselves.
- **A capacity is replaced, not edited.** A new declaration replaces the last in force; both stay recorded.

## Not built

| Piece | Depends on |
|---|---|
| A job manifest record in the hub that names library tools, and an export gate that runs `check_job` | Phase 4 hub wiring of `harness-cam` |
| Use counted from machine run records | Phase 5 |
| Tool measurements read from a machine's tool setter | Phase 5 device adapters |
| Cutting data and life limits set from measured wear | Phase 7 and R&D experiments |
| MCP and HTTP tooling commands | A decision to expose shop records to agents through the gateway |
| A spindle nose record per machine, so callers need not supply it | A decision on where machine geometry lives in the hub |

## Decisions for Mario

Each has a default that holds until Mario says otherwise. They are also listed in [open questions](14-open-questions.md#for-mario).

| # | Decision | Default |
|---|---|---|
| 1 | Should tool capacity (stations and limits) live in the machine profile instead of beside it? | Beside it. Changing a profile would make every quote and DFM result bound to it stale |
| 2 | Should a tool number and a pocket be separate, for random-pocket changers? | No. One number, the station, at least 1 |
| 3 | Should life and status sit on the physical cutter (serial) or on the assembly? | On the serial, so re-holding a cutter does not reset its wear |
| 4 | Must a tool be measured before it is usable? | Yes. A declared-only tool is listed as not usable, with the reason |
| 5 | Must every tool declare a life limit before it is usable? | No. A tool with no limit is usable, and lookups say no limit is declared |
| 6 | Should DFM and quotes read tools from the library instead of the profile's declared tool list? | No, not yet. They keep the profile's list until a job manifest uses the library |
| 7 | May a worn tool be loaded? | No. Only an in-service cutter can be loaded. A tool already loaded can be marked worn |
| 8 | Who may set a cutter's status back to in service after it was marked worn? | Any staff actor, with a reason. No named-person rule yet |

## Built so far

All nine steps, one commit each, and the Mac app Tools section, on `feat/tool-management`.

| Step | Built | Where | Tests |
|---|---|---|---|
| 1 | Ids `CutterId`, `HolderId`, `ToolAssemblyId`, `CutterSerial`; the `Tooling` event and command; cutter and holder definitions with their hashes; cutter profiles for the engine with an exact chord gap | `crates/harness-core/src/tooling.rs`, `tooling/engine.rs` | `crates/harness-core/tests/tooling.rs` |
| 2 | Tool assemblies, the declared gauge length, the serial record, and the engine `ToolAssembly` built on demand | `tooling/assembly.rs`, `tooling/engine.rs` | As above |
| 3 | Measurements kept in order; out of tolerance is a finding, and the engine assembly is then refused | `tooling/assembly.rs` | As above |
| 4 | Tool capacity beside the machine profile, loading, unloading and dismantling | `tooling/loading.rs` | As above |
| 5 | Life limits, use and status on the serial | `tooling/life.rs` | As above |
| 6 | Cutting data labelled declared, simulated or measured, checked against R&D practices | `tooling/cutting.rs` | As above |
| 7 | `tooling.find`, `tooling.check_job` and `tooling.show` as pure reads; the replay test checks they answer the same after reopening | `tooling/lookup.rs` | As above |
| 8 | `lsh tooling` subcommands | `crates/harness-cli/src/tooling.rs` | `crates/harness-cli/tests/cli.rs` |
| 9 | `ToolDeclaration::from_library` | `crates/harness-cam/src/manifest.rs` | `crates/harness-cam/tests/library_tools.rs` |
| Mac app | `tooling.overview` and a fuller `tooling.show`; a Tools section with its records, forms and sheets | `tooling/overview.rs`, `tooling/lookup.rs`; `macos/App/ToolPages.swift`, `ToolDetail.swift`, `ToolSheets.swift`, `ToolStore.swift`; `macos/Harness.swift`, `macos/HarnessModels.swift` | `crates/harness-core/tests/tooling.rs`, `crates/harness-cli/tests/cli.rs`, the tool flow in `macos/HarnessSmokeTest.swift` |

Not built: see [Not built](#not-built).

### The Mac app's Tools section

The Tools section is in the sidebar after Shop (Command-8). It reads the shop tenant, because tooling is recorded there. Like the Products section, it shows what the hub returns and decides nothing: every verdict, reason, finding and allowed status comes from `lsh tooling overview` or `lsh tooling show`.

- **Tools tab.** Every assembly, grouped by machine, then "Not loaded", then "Dismantled" (hidden until asked for). Filters by machine, usable or not, and status. Each row shows the station, cutter, holder, stick-out, measured and declared gauge length, status, whether it is usable, and the hub's reasons when it is not. An empty library shows an empty state that says what to declare first.
- **Machines tab.** Each declared machine with its tool capacity or a note that it has none, its limits ("Not declared" where a limit is not set), whether the capacity is stale, the hub's findings, and every station from 1, empty ones included. A loaded station has an Unload button. An empty station has a Load button, which is disabled with the reason when the capacity is stale.
- **Library tab.** Cutter and holder definitions, and serials that are in no holder. Define cutter, Define holder and Record cutting data buttons open the step D forms. The cutting data form's material is a choice of the shop's stock and machine materials, which the tools overview sends in `forms.materials`, or "Other…" to type one; the job editor opens the same form with the cutter, material and machine set. Built on branch `feat/job-machine-setups` with Step C of the [job editor](22-job-editor.md), the tab also has a "Material force data" panel, whose records the job editor offers for a stock of that material.
- **Job check tab.** Pick a machine and the tools a job names, with an expected station where the job sets one. The hub's answer is shown per tool. There is no job record yet, so the job is the list picked here.
- **A tool's page.** The hub's verdict and its reasons, then the station, gauge length, cutter status and use. Below these: the measurement history (newest first, each with the hub's verdict and deviation), status history with reasons, life limits and use, and cutting data labelled declared, simulated or measured. The cutter, holder and assembly definitions are beside them.
- **Sheets.** Measure, load, unload, change status, record use, set a life limit, dismantle, and a new assembly. Each sheet sends one `lsh tooling` command. A refusal is shown in the sheet word for word. On success the banner shows the hub's summary and any finding, for example out of tolerance or past a life limit. An action the hub would always refuse is disabled, with the reason as help text: measuring or loading a dismantled tool, dismantling a loaded tool, or a status change the hub does not allow from the current status (the sheet offers only the statuses `show` lists).
- **Tool forms.** Built later, as step D of [jobs and setup sheets](21-jobs-and-setup-sheets.md#step-d-the-tool-forms): define a cutter, define a holder, declare a tool capacity (on each machine of the Machines tab), record cutting data (on a tool's page and the Library tab), and evidence in the Measure sheet. Each sends one existing command, except evidence, which sends two (`add-artifact`, then the measurement; see the limits below), and shows the hub's refusal word for word, like the other sheets. Which tip fields a cutter kind takes, and how many body rows a holder has, come from the hub as `forms` in `overview`. Mario decided on 2026-12-12 that these forms belong in the Mac app, because he works only through it. That settles the question this page left open. No text in the Tools section names `lsh` any more.

Proof: the tool flow in `macos/HarnessSmokeTest.swift`, run by `scripts/test_mac_app.sh`, drives every client command against a real hub, including its refusals and findings. Code under `macos/App` is not compiled into the smoke test, so the screens and sheets are shown only by the build and by eye. On 2026-12-11 these were looked at on screen, with a copy of the app's sample workspace with tools added, and rendered correctly. In Studio light: the four tabs, two tool pages, the empty Tools tab, and the measure, load and status sheets. In Studio dark: the Tools and Machines tabs, a tool page, the empty Machines tab and the new assembly sheet. In Drawing sheet light: the Tools tab and a tool page. In Workstation dark: the Tools tab. The sheets were opened by a launch setting in a copy of the app built only for this look; no button was clicked and no command was sent from the app by hand. The use, life limit and dismantle sheets, a refusal shown in a sheet, the success banner, and the Field console, Inspection report and Watch station themes were not looked at. The tool forms were checked and looked at later, in Studio light and dark, with a refusal in a sheet in both and the success banner in Studio light only; [step D](21-jobs-and-setup-sheets.md#step-d-the-tool-forms) says how.


