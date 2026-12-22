---
title: "Harness: job editor"
status: Proposed
last_updated_utc: "2026-12-22"
---

# Job editor: spec and plan

The job editor lets a person make a machining job in the Mac app instead of importing a job file written elsewhere. It makes a new job from nothing, or the next version of a job already imported. The person chooses the part and revision, the shop machine and its setup, the stock, the work offset, the fixtures, the library tools per station and the operations with their cutting numbers. The hub shows each problem against its field as they type. Record puts the job into the hub through the existing job import, and through nothing else.

**Status: steps M1 and M2 are built on branch `feat/job-editor`, with a fix pass after review (see [built so far](#built-so-far)), and merged into `main` by PR 99; the design is pending Mario's approval. Step S, [machine setups](#part-1-machine-setups), and Step C, [cutting numbers from the tool library](#part-2-cutting-numbers-from-the-tool-library) and material force data, are built and merged into `main` by PR 100 (see [built so far](#built-so-far)). So is Step O, [opening at a page](#part-3-opening-the-app-at-a-page), with which the screens of Steps S and C were looked at in Studio light and dark ([screens reviewed](#screens-reviewed)). A fix pass after review of the three steps followed ([fix pass](#built-so-far)).** This page was written on 2026-12-14 from the code on `main` at `385df25` (the merge of PR 97, the release gate screens), read in the worktree for branch `feat/job-editor`. No design decision here is final until Mario approves it. Each [decision below](#decisions-for-mario) has a default that holds until Mario says otherwise.

Mario works only through the Mac app. `lsh` is the engine the app calls and the surface for agents and tests. The app decides nothing: every section, field, choice, unit, limit, default and word of the editor comes from the hub as JSON, and the app sends back only what was typed and chosen, as text.

This page continues [jobs and setup sheets](21-jobs-and-setup-sheets.md), which left a form-based job editor out of its plan. A job made here is a `lightspeed-job-1` file like any other: it is run, gated, exported and printed as that page describes.

## What the person can do in the app

1. On the Jobs page, press **New job…** to open the editor on a new draft, with the work offset at the origin along the machine's X and Z and the stock corner at the origin already filled ([decision 27](#decisions-for-mario-1)).
2. On a job's page, press **New version…** to open the editor filled from the version shown.
3. Fill in each section: job, machine and controller, work offset, stock and grid, finished part envelope, fixtures, tools and operations. Each section lists the hub's choices (parts, revisions, shop machines, setups, stock records, fixture records, tool assemblies, cutting data, operation kinds) and its units.
4. Read each problem under the field it is about, in the hub's words, a moment after each change. The list of sections on the left shows how many problems each section has.
5. Press **Record** when the hub says the draft is ready. The job opens on its page. A refusal stays in the editor, word for word.

Not in this plan: a 3D or toolpath viewer, feed optimisation, machine connection, gateway (MCP or HTTP) job tools, and editing a machine profile or controller dialect field by field.

## How it works

The hub has two new reads, both staff only, both needing the CAM engine, and both writing nothing. Without the engine they refuse. Without a shop set they still answer, with the problem "No shop is set" against the machine section, so nothing is ready:

| Read | `lsh` | What it answers |
|---|---|---|
| `job.draft` | `lsh job draft [<draft file>]` | The form for the draft (an empty draft when no file is given): every section with its fields and choices, every problem placed against its section, item and field, whether it is ready, the button's words, and, when ready, the job file the hub composed |
| `job.draft_from` | `lsh job draft --from <job> [--version <digest>]` | The same answer for a draft the hub fills from a stored job version (the latest when no version is given). The draft names that version in `from`, and every later answer for it reads the version again, so its notes (the version it was filled from, and what the new version leaves out) stay on every answer |

Record is `lsh job draft <draft file> --record`. `lsh` reads the draft as `job.draft` does. Only when the hub says it is ready does `lsh` send exactly the composed job file bytes to `job.import`, which runs every check it runs on an imported file. When the draft is not ready, `lsh` refuses with "The draft is not ready to record, so nothing was recorded." and every problem, and writes nothing. There is no second way into the hub.

The draft is a small file the app writes to a temporary folder for each read:

```json
{"format": "lightspeed-job-draft-1",
 "from": {"job": "job-plate-editor", "version": "<digest of the stored version>"},
 "values": {"job_id": "job-plate-editor", "part": "plate", "...": "..."},
 "fixtures": [{"values": {"record": "vise-jaw-front", "...": "..."}}],
 "tools": [{"values": {"assembly": "em10-a", "station": "1"}, "rows": [["35", "8", "600", "0.22"]]}],
 "operations": [{"values": {"id": "op1-face-top", "kind": "face", "...": "..."}}]}
```

`from` is there only for a new version. Every value is text. The hub reads every number, choice and toggle (`true`, `false` or blank), and a value it cannot read becomes a problem on its field, never a refusal of the whole read. A key inside `values` that no field of the form has is a problem on its section or item; a value left over from another strategy is a note.

The whole read is refused for: a format other than `lightspeed-job-draft-1`, a key the draft or an item does not have, a `from` that names no stored version, more than 32 fixtures, more than 64 operations, and a draft file over 8 MiB (`MAX_DRAFT_BYTES`; a draft holds every value as text, so it is larger than the job file it makes). These are problems, not refusals: more than 16 tools, more than 2000 rows in one list, and a composed job file over the 1 MiB a job file may be ("Use fewer holes or operations.").

The hub also sends its words for the editor's own parts: the sheet's title ("New job" or "New version of job X"), the mark of an optional field, the empty choice, the line for an item it has not read yet, and each toggle's on and off values. The app adds no word of its own to the editor except Cancel, which every sheet in the app has.

### What the hub checks, and in what order

1. Each field: present when required, a number or whole number where one is asked for, inside its limits, one of the choices offered. A value under a key no field has is a problem, in this draft and in the setup and force data forms, so a mistyped key is never dropped without a word. A value left from another kind of operation, or from a refinement turned off, is a note, because the app keeps what was typed when a choice changes. So is a word on cutting at the centre for a tool whose cutter's record says it, or that is a drill: the note says what decides.
2. Each section's own rules: a job id the hub accepts, an existing job for the same part, a stock grid under the run's cap of 2,000,000 cells, each fixture record and each tool assembly named once, each station used once. When the chosen revision's latest geometry inspection passed, the gate's Part size check is made on the envelope: a part that does not fit gets the gate's own sentence on the Finished part envelope section ([page 21, decisions 28 and 29](21-jobs-and-setup-sheets.md#decisions-for-mario)). With no passed inspection nothing is said about the size.
3. The composed job file, through the same function `job.import` runs (`check_import` in `crates/harness-core/src/job.rs`): the file is parsed, read by the engine, checked against the tenant, the revision and the shop's records, and resolved against the tool library. `check_import` stops at its first problem, and that one problem is placed against the section it names (machine, tools, stock, fixtures, or else job), not against a field. Steps 1 and 2 catch what the person can type wrong first, so this step is a backstop.
4. A job file with the same meaning as its job's latest version is a problem: "This is the same job file as version N of job X: nothing has changed." The two are compared with every number read as a float, so spacing, key order and the spelling of a number (35 or 35.0) do not count as a change. One that means the same as an earlier version is not: recording it is how a person goes back to that version.
5. Compile, as a run's first stage does, when the hub has a manifest checker (`lsh` gives it one), and then, when the job is small enough, plan its toolpaths as the second stage does, which finds a move outside the machine's travel ([decision 26](#decisions-for-mario-1)). The first problem is placed against the section, operation or field it names; a planning problem is in the plain words the Run tab uses. The ready line says whether the toolpaths were planned, and that collisions with the stock and fixtures are checked when the job runs.

Only when all five find nothing is the draft ready.

In the app, the help of fields that share a row (an axis's travel, rate and margin; the gauge line's X, Y and Z) is shown under the row at the row's width, once when the fields share it and else one line per field led by its label, so narrow fields are not stacked with long text. The setup form's axis help is the same for X, Y and Z, so the hub gives it on the X axis row only.

### Sections and fields

| Section | Fields | Where the choices come from |
|---|---|---|
| Job | Job id, part, revision | The tenant's parts and their revisions |
| Machine and controller | Shop machine, machine setup | The shop's declared machines; the setups declared in the shop for that machine, then those of job versions already imported for it, each once for each machine ([decision 1](#decisions-for-mario)) |
| Work offset | Work coordinate (G54 to G59), origin, X and Z directions, home position | Fixed list from the hub |
| Stock and grid | Stock record, lower corner, inner margin, grid divisions, refinement, verification subdivisions, cutting data of the material | The shop's stock records (box stock only); the force data declared in the shop for the stock's material, then that of imported versions, or none. The boxes are worked in decimals from what was typed: a blank 12.7 tall with its corner at -12 tops out at 0.7, not 0.6999999999999993 |
| Finished part envelope | Protected box, outer box, whether to report leftover stock | Typed |
| Fixtures | Fixture record, frame, lower and upper corner, whether the stock may touch it | The shop's fixture records; frames from the setup |
| Tools | Tool assembly, station, structural sections (rows, from the tip up to the holder face), and "Cuts at its centre" when the cutter's record does not say: yes, no, or not said, with what holds then | The shop's assembled tools |
| Operations | Id, tool, kind, cutting data source, spindle speed, feed, plunge feed, deflection limit, top, retract and clearance heights, then the kind's own fields | Kinds: face, rectangular pocket, rectangular contour, drill. Tools from the Tools section |

A face operation takes its area, bottom, step-down, step-over and overhang. A pocket or contour takes its corners, bottom, step-down, step-over or radial passes, direction and stock to leave. A drill takes its holes (rows), bottom, retract (rapid or at a feed) and an optional peck depth. Rapid is offered for every tool, and its choice says the rule compile holds it to: only a cutter of one radius with no diameter tolerance. A library tool with a diameter tolerance is refused by compile, and the problem is placed on the retract.

## Decisions for Mario

None of these is final until Mario approves it.

1. **Where a machine setup comes from.** The job file carries a machine profile (axes, limits), spindle limits, a controller dialect and the spindle nose length. The hub has no record of these apart from imported job files. Default (option b): the editor offers the setups of job versions already imported for the chosen shop machine, identified by the digest of their content, and the first job on a machine must still be imported once. Option a: a new shop record of machine setups, declared once, which the editor and the release gate would read. Option c: let the person type the profile in the editor, which the task ruled out. Option a is the clean end state and needs a new record and its screens; it is built as Step S of [machine setups, cutting numbers and opening at a page](#machine-setups-cutting-numbers-and-opening-at-a-page), on branch `feat/job-machine-setups`. The editor now offers declared setups first and imported ones after, and the first job on a machine no longer has to be imported.
2. **Cutting data of the material** is offered the same way, from imported versions, or "none" (no force, power or torque check). A declared shop record of it, material force data, is built in Step C of [machine setups, cutting numbers and opening at a page](#machine-setups-cutting-numbers-and-opening-at-a-page), on branch `feat/job-machine-setups`. The editor now offers the declared force data of the stock's material first and imported ones after.
3. **Box stock only.** A round bar stock record gives a problem on the stock field. The blank's size comes from the stock record. The inner box is the outer box less one uniform inner margin on every face.
4. **Fixed and left out.** The tool axis is fixed at +Z. Allowed body contacts and rotary workpieces are not offered and are not carried into a new version. Typed (not library) tools are not offered; a new version of a job with typed tools says what it leaves out in a note.
5. **Compile is checked outside the engine crates.** The hub defines a `ManifestCheck` trait; `lsh` implements it in `crates/harness-cli/src/job_check.rs` with `harness_cam::manifest::JobManifest::compile`. No `.rs` file in `harness-cam`, `harness-cutting` or `harness-kinematics` changed, so the engine revision is unchanged. A hub without the checker says so in the ready text.
6. **Record is a read, then an import.** `lsh` reads the draft and imports the composed bytes. There is no `job.record_draft` command in the hub's log; the log shows `job_imported` as for any import.
7. **What the app does not ask.** Closing the editor drops the draft without a question; the Escape key no longer closes it, so one key press cannot. Whether Cancel should ask first, or a draft should be kept, is for Mario (see [not built](#not-built)). Rapid retract is offered for every tool and refused by compile for one that does not qualify; offering it only for tools that qualify would need the hub to read each tool's tolerance per operation, and is for Mario.

## Build order

| Step | What | State |
|---|---|---|
| M1 | The hub reads `job.draft` and `job.draft_from` with every section but operations, the shared import check, `lsh job draft`, `--from`, `--record`, and the tests that a draft's job file is the one import accepts | Built on the branch |
| M2 | The operations section (face, pocket, contour, drill), the compile check, the Mac app editor (New job and New version), a new job from nothing end to end, and the smoke test steps against the packaged `lsh` | Built on the branch |

The two steps were built together in one pass, so there is no commit between them.

## Built so far

On branch `feat/job-editor`, merged into `main` by PR 99 (merge commit `7551c7f`):

- `crates/harness-core/src/job/editor.rs`: the draft, its sections and fields, each problem placed against its field, the composed job file and its checks through `check_import` (in `crates/harness-core/src/job.rs`, shared with `job.import`), and the draft filled from a stored version.
- `crates/harness-core/src/hub/job_editor.rs`: the two reads; `crates/harness-core/src/hub/job_commands.rs`: import calls the shared check.
- `crates/harness-cli/src/job.rs` and `main.rs`: `lsh job draft`, `--from`, `--version`, `--record`; `crates/harness-cli/src/job_check.rs`: the compile check.
- Tests in `crates/harness-cli/tests/job_editor.rs`: a job from nothing whose composed file equals the sample job file (with a new job id), recorded, run clean on the engine and refused the second time; a new version filled from a stored version that equals the draft that made it, recorded as version 2; a job with a typed tool whose new version says what it leaves out; and 35 changes to a ready draft, each placed against its own section, item and field with nothing recorded, plus the refusals of a wrong format, too many operations, an unknown key and no shop. `crates/harness-core/tests/job.rs`: both reads are staff only, need the engine and write nothing.
- The Mac app: `macos/App/JobEditor.swift` (the editor sheet), New job… on the Jobs page, New version… on a job's page, the client calls in `macos/Harness.swift`, the models in `macos/HarnessModels.swift` and the store calls in `macos/App/JobStore.swift`. The sheet draws every section, field, choice and row from the hub's answer and asks the hub again 0.35 s after each change. Record is enabled only for the draft the hub last answered ready.
- A fix pass after review (on the branch, after the screens below were first looked at): the stock boxes are worked in decimals; a new version is compared with the stored ones by meaning, so 35 and 35.0 are the same; a toggle the hub cannot read is a problem on its field; the notes of a new version stay on every answer (the draft names its source in `from`); the sheet's title, the optional mark, the empty choice and each toggle's values are the hub's; which sections are lists is the hub's; a draft file may be up to 8 MiB, so a draft whose job file is too large gets the hub's "Use fewer holes or operations" and not a refusal of the read; a rapid hole retract refusal is on the retract, and the retract choice states the rule; the per-field library check that the assembly choices already made was removed, and the tool build check stays. In the app: each list item finds its form and problems by its own identity, so removing one item does not draw another with its neighbour's form; a failed check is shown in the footer in place of the ready words, and while a change is waiting for the hub's answer the header and footer show the hub's "Asking the hub about the draft as it is now…" in place of its words on the earlier draft; a check overtaken by a newer one is cancelled, which stops its `lsh` call, and only the newest hides the spinner; the sheet asks again when the workspace or shop log moves, and Record needs an answer for the log as it is; fields and Cancel are off while Record runs; Escape no longer closes the sheet; the draft is written compact, off the main thread; holes and sections are in a lazy stack (whether it draws only the rows in view inside the sheet's other stacks, and how fast typing is with many holes, was not measured); after Record the job's page shows the version just recorded.
- Tests added in the fix pass, in `crates/harness-cli/tests/job_editor.rs`: a stored file with integer numbers and a new version that changes nothing; a flush target on a 12.7 mm blank and a 0.3 mm inner margin; toggles read as "True", "yes" and "1"; an assembly and a station used twice; 17 tools, 2001 rows, 33 fixtures, a composed job file over 1 MiB from a draft over 1 MiB, a draft at every limit (64 drills of 2000 holes and 16 tools of 2000 sections) read under 8 MiB, and a draft file over 8 MiB refused; a tool whose latest measurement is out of tolerance; a rapid drill retract placed on the retract; a drill with a peck depth, a pocket and a contour each ready, compiled and composed key for key; the notes kept after a change; a `from` that names no version; and a hub with no compile check, whose ready words say so. `jobEditorModelRules` in the smoke test covers the hub's words and toggle values, a list section the app does not know, an item's form after another is removed, and the Record rule and when the ready words show (`JobEditorCheck` in `macos/HarnessModels.swift`).
- Smoke test steps in `macos/HarnessSmokeTest.swift`, against the packaged `lsh`: how the app reads the answer; the empty draft; a draft from nothing whose setup the hub asks for; a refused Record that writes nothing; the draft made ready, recorded, refused the second time and run clean; and the next version filled from the stored one and recorded.

**Step S, machine setups**, on branch `feat/job-machine-setups`, as designed in [part 1](#part-1-machine-setups):

- `crates/harness-core/src/job/setup.rs`: the template `vmc-3-axis-iso` (versions 1 and 2), `SetupSpec`, `SetupDialect`, `SetupSpindleLimits`, `SetupRecord` and its view, the setup draft and form (`job.setup_form`), and the rules: `structural` (template, fixed values, compile's identifiers, spindle limits and decimals, the profile's structure, the nose outline), `ranges` and `kinematics` (on write only, in `JobState::check_limits`), `travel` (on write and in the form), and `check_record` (id, digest, machine record in force, structure, one meaning per profile id and version; on write and on replay). `SetupId` is in `crates/harness-core/src/ids.rs`; `JobEvent::MachineSetupDeclared`, `JobState::setups` and `JobEnv::machine_profiles` are in `crates/harness-core/src/job/records.rs` and `crates/harness-core/src/state.rs`.
- `crates/harness-core/src/hub/job_setup.rs`: `job.setup_form` and `job.declare_setup`, which checks everything again and does not trust the form. `job.shop_records` gains `setups` and `no_setup_text`.
- `crates/harness-core/src/job/editor.rs`: the field's `fill`, `facts` and `action`, a section's own `rows`, declared setups offered first as `shop:<id>`, an imported setup that means the same not listed again, `draft_from` choosing the declared setup that means the same, with its note, the travel problem for a declared setup, the note on a profile id and version an imported version uses with other values, the setup, stock and fixture actions, and the new words when there is nothing to offer. The work offset origin's help names the frame.
- `crates/harness-cli/src/job.rs` and `main.rs`: `lsh job setup-form [<draft file>] [--from <setup>] [--declare]`. `--declare` sends the ready answer's `declare` object as `job.declare_setup`, and refuses a draft that is not ready with every problem.
- Tests in `crates/harness-cli/tests/job_setup.rs` (the editor's test helpers moved to `crates/harness-cli/tests/common/editor.rs` so both files share them): the empty form, staff and shop words; the sample's typed values giving a spec equal to the sample's machine fields, `--from`, the same id refused and a second id with the same values allowed; the key end to end (the sample imported, run and qualified, the same setup declared, a job made from it in the editor, recorded and run clean, with the same key and the four steps not recorded again); a first job from an empty workspace with no job file imported; 28 field problems and 6 nose problems, each on its field with nothing declared, and the spans too long for `shop()`; the hub's copies held to `JobManifest::compile`, `ControllerDialect` and `SpindleLimits`; the editor's offers, `draft_from`, the travel problem, "Not current" and the actions; the clash note; and a stored version without `pole_cone_deg`. In `crates/harness-core/tests/job.rs`: the declare and read, the form staff only with no engine and writing nothing, each refusal of `job.declare_setup`, each replay refusal of a record edited by hand (through `job_env()`), and the profiles the structure refuses that `MachineProfile::validate` refuses too.
- The Mac app: `macos/App/HubForm.swift` (the editor's field, row and problem views, moved there, now drawing a fill, field facts and an action button), `macos/App/MachineSetupSheet.swift` (the declare sheet, in `ToolSheetFrame`, asking the hub again 0.35 s after each change, with Declare carrying the hub's `record_title`), the Machines tab's "Machine setups" block with Declare setup…, Declare from this… and a Not current pill, and the setup count in the Machines tile (`macos/App/ToolPages.swift`), and the editor's action buttons opening the setup, stock and fixture sheets on top of it (`macos/App/JobEditor.swift`; the stock and fixture sheets in `macos/App/JobSheets.swift` take a typed id there). The client calls are in `macos/Harness.swift`, the models in `macos/HarnessModels.swift` (`JobEditorFill`, `JobEditorAction`, `JobEditorActionTarget`, section rows, draft rows, `MachineSetupRow`) and the store calls, run as the shop, in `macos/App/JobStore.swift`.
- Smoke test steps (`setupModelRules` and `setupFlow`), with mill-1 at 400 by 300 by 300 mm: the setup answer read by the shared model with a fill, field facts and an action; the nose rows sent back as rows; the empty form; a refused declare that writes nothing; the sample's values declared; the same id refused word for word; and a job made in the editor from an empty shop, with the setup, stock and fixtures declared through the calls the sheets make, recorded and run clean.
- Where the build differs from the design: the setup id follows the stock id rule (lowercase `a-z 0-9 - _`), as the record section says, not the identifier rule the template table gave. The kinematics' own check runs only when the structure and the hub's ranges hold, so one mistake is not reported twice. A nose outline with fewer than 2 rows is a problem on the rows in the form. The stock and fixture fields name their declare action whenever the shop has no record to offer, even with a value typed. "Every profile the structural check refuses, `validate` refuses too" is tested for the profile's own rules (travel, margin, rate, acceleration); a value the template fixes is the hub's rule, not the kinematics'. So the kinematics' own check on write (`kinematics` in `setup.rs`) is a backstop with no reachable case for this template: every profile `MachineProfile::validate` refuses is refused first by the structure or the template's fixed values, and no test fails if that call is taken out. Item 5 of the tests ("a profile the kinematics refuse") is covered by the structural refusals of the same profiles, not by this call.
- Screens looked at in Step O, as [decision 23](#decisions-for-mario-1) says (see [screens reviewed](#screens-reviewed)). When Step S was built, the run skill's driver found no window on screen ("the app started no window in 20 s"): the screen was locked, and the driver looked only for windows on screen. Step O fixed the driver.

**Step C, cutting numbers and material force data**, on branch `feat/job-machine-setups`, as designed in [part 2](#part-2-cutting-numbers-from-the-tool-library):

- `crates/harness-core/src/job/editor.rs`: the lookup (`Lookup`, built from the draft's raw tool, stock and machine values, with `ToolingState::cutting_data_for`), entries ordered measured, simulated, declared, then this machine before any machine, then newest first, each named by the canonical digest of its record. Each operation has the optional `cutting_data` field after its strategy, with the entries and "None: type the numbers", a fill to the first entry, the help when nothing is found or the tool, stock or machine is not chosen, and the `record_cutting_data` action with the cutter, material and machine. The speed, feed and plunge fields, the step-down and step-over for face, pocket and contour, and the source get fills from one entry, with `fill.from` naming it. Truth becomes the source as decision 17 says, and each source choice has its detail. A typed number that differs from the fill (compared as numbers) carries `typed_over` and `use`; a typed-over speed or feed leaves the source to the person. Numbers typed for another cutter are a problem on each typed number, the cutter read from `from` in a new version and from `numbers_cutter` otherwise, and each operation carries the `stamp` (one `numbers_cutter` per operation; the fix pass replaced it with a stamp per number, see [the fix pass](#built-so-far)). An entry chosen by hand that no longer fits is a problem on `cutting_data`. The stock section's material field offers declared force data of the stock's material (`shop:<id>`) before imported ones, without an imported one that means the same (the fix pass keeps it offered to a draft that names it), and carries the `declare_material_forces` action; `draft_from` chooses the declared force data that means the same, with a note.
- `crates/harness-core/src/job/forces.rs`: `MaterialForcesSpec`, `MaterialForcesRecord` and its view, the force data draft and form (`job.material_form`), the rules (`structural`, on write and replay: a material, a reference, compile's limits on kc1.1, mc, the ratio and the edge force; `ranges`, on write only: kc1.1 at most 10000 N/mm², the ratio at most 10, the edge force at most 1000 N/mm; the material must be one of the shop's stock records; `check_record`: id, digest, structure and stock). `MaterialForcesId` is in `crates/harness-core/src/ids.rs`; `JobEvent::MaterialForcesDeclared` and `JobState::material_forces` are in `crates/harness-core/src/job/records.rs`.
- `crates/harness-core/src/hub/job_setup.rs`: `job.material_form` and `job.declare_material_forces`, which checks everything again; `job.shop_records` gains `material_forces` and `no_forces_text`. The tools overview's `forms` gains `materials` (the shop's stock materials, then its machines' materials, each once) and `other_material` ("Other…").
- `crates/harness-cli/src/job.rs` and `main.rs`: `lsh job material-form [<draft file>] [--declare]`. `--declare` sends the ready answer's `declare` object as `job.declare_material_forces`, and refuses a draft that is not ready with every problem.
- Tests in a new `crates/harness-cli/tests/job_cutting.rs` (10 tests): measured data filling every number and the source, the same job file as the numbers typed, recorded and run clean; the order of five entries with no numbers mixed and the source each truth gives; a typed number noted with its Use words, 10000.0 not noted, a typed step-over leaving the source filled, the source left to the person after a typed-over speed, and blank numbers following a change of stock or machine with the help naming the data the library has; numbers typed for another cutter in a new job (`numbers_cutter`, now a stamp per number) and in a new version (`from`), and stamped again; an entry chosen by hand that no longer fits, and `none`; an entry without steps, and a drill; the force data form, its problems one past each limit, a declare refused when not ready and from a workspace that is not the shop; the hub's force data rules against `JobManifest::compile`; the editor offering only the stock's material, the mismatch problem, `draft_from` choosing declared data, and a job with declared force data recorded, run clean and passing the gate's `cutting_material` check; and `forms.materials` from the stock records and the machines. In `crates/harness-core/tests/job.rs`: force data declared, read and replayed, its form staff only and writing nothing; each refusal of `job.declare_material_forces` from its own rule; and each replay refusal of a record edited by hand.
- The Mac app: `macos/App/HubForm.swift` shows a fill's `typed_over` note under a typed field with a button carrying the hub's `use` words, which clears the field. `macos/App/JobEditor.swift` writes an item's `stamp` when one of its fields changes, and opens the cutting data sheet (with the cutter, material and machine set) and the force data sheet (with the material set) from the fields' actions. `macos/App/MachineSetupSheet.swift` draws both the setup and the force data form (`ShopForm`), and opens the stock sheet from the force data form's material field. The cutting data sheet (`macos/App/ToolFormSheets.swift`) offers the hub's materials and its "Other…", which shows a text field. The Library tab (`macos/App/ToolPages.swift`) has a "Material force data" panel with Declare force data… and each record's facts. The client calls are in `macos/Harness.swift`, the models in `macos/HarnessModels.swift` (`JobEditorFill.typedOver` and `use`, `JobEditorStamp`, the action's cutter and material, `ToolFormFacts.materials`, `CuttingDataDraft`'s material choice, `MaterialForcesRow`) and the store calls, run as the shop, in `macos/App/JobStore.swift`.
- Smoke test steps (`cuttingModelRules` and `cuttingFlow`): the fill's note and Use words, the stamp written on a typed number and not on another field, the sheets the two new actions open, the material picker's rule, and the force data rows; then, against the packaged `lsh`, the shop's materials in the overview, cutting data recorded as the sheet sends it, force data refused when mc is 1 (writing nothing) and declared, a second job with its numbers blank read back filled with the source named, a typed-over speed noted with the stamp written, and the job recorded with the declared force data and run clean.
- Where the build differs from the design: the materials are added to the tools overview by the hub (`add_form_materials` in `crates/harness-core/src/hub/job_setup.rs`), not in `form_facts` in `crates/harness-core/src/tooling.rs`, because the tooling reads have no machine records. The "no longer fits" problem names the material and machine of both sides. The mismatch problem on the material field also names the action: "Choose force data of 6061-T6, or declare it with Declare force data… under this field." Use clears a typed number, and so writes the stamp too. The Library tab has no cutting data panel, so the force data panel is after the holder definitions. The force data sheet is the setup sheet with another form, not a new sheet. The tests are in a new file, not in `job_editor.rs`, whose tests pass unchanged.
- Screens looked at in Step O, as [decision 23](#decisions-for-mario-1) says (see [screens reviewed](#screens-reviewed)).

**Step O, opening the app at a page**, on branch `feat/job-machine-setups`, as designed in [part 3](#part-3-opening-the-app-at-a-page):

- `macos/HarnessModels.swift`: `LaunchTarget`, with its `Page` (every route, which take an id, and the tabs of the job, tools and product pages), `Sheet` (`new-job`, `new-version`, `declare-setup/<machine>`, `declare-material-forces`, `declare-approvers`, the pages each opens on and the tab it needs) and `parse(route:tab:sheet:)`, which returns the target and its problems, each starting "Lightspeed Harness launch option:". It does not use `Route`, because the smoke test builds without `macos/App`; `macos/App/Store.swift` maps a target to its `Route`.
- `macos/App/Store.swift`: the keys `openRoute`, `openTab` and `openSheet` in `SettingsKey`; `start()` reads them once per process (a theme change runs `start()` again and opens nothing), writes each problem to standard error and, after the first refresh, sets `route`. `takeLaunchTab(for:)` and `takeLaunchSheet(for:)` hand a page its tab and sheet once.
- The pages take them on appear: the Jobs page opens the editor on `new-job` (`macos/App/JobPages.swift`); a job's page takes its tab and opens the editor on `new-job` or `new-version` (`macos/App/JobDetail.swift`, with `JobTab` now named by its raw value); the Tools page takes its tab and opens the setup or force data sheet (`macos/App/ToolPages.swift`); a product's page takes its tab (`macos/App/ProductPages.swift`, its body now wrapped so it can take the tab on appear).
- `launchTargetRules` in `macos/HarnessSmokeTest.swift`: nothing given and blank values give no target; every page by its route, every tab of each page, a tab on a page with no tabs, the tab lists and the gate example; every sheet on each of its pages with the tab it needs; a sheet on the wrong page and a word that is no sheet, left out with a problem; a tab that is not the sheet's tab, left out with a problem; a wrong tab; three unknown routes giving the overview with a problem each; and a tab with no route.
- The Tools page width. Seen with the run skill's screenshots: at the true default window, 1440 points wide, every Tools tab fitted. The page was cut off at both edges only at 1080 points, because the window that looked like the default was a 1080 by 712 window macOS restored from saved state. Adding up the code's fixed column widths, the Tools tab's table needs about 860 points plus the Tool column, and a 1080 window leaves it about 795 (a sum from the code, not a measurement), so the wider content was centred and both edges cut. The table now lays out wide when it fits and otherwise narrow (`ViewThatFits`): the narrow one drops the Cutter and Holder columns and shows them as a third line under the tool, headed "Tool · cutter · holder". On the Job check tab at 1080 the tool row cut off "Expects station" and the tool's place; the label now sits over its field and the place wraps to a second line. The Machines and Library tabs fitted at both sizes.
- The job editor's row tables (`EditorRows` in `macos/App/HubForm.swift`): a new version's tool sections table was wider than the sheet at its smallest width, 940 points. Its cells now take 84 to 150 points, not 150, and the headings leave room for the remove buttons so they line up with the rows.
- The run skill (`.claude/skills/run-lightspeed-harness/`, committed, not part of the app): `driver.py launch` takes `--open`, `--tab`, `--sheet` and `--size WxH`, starts the copy with `-ApplePersistenceIgnoreState YES` and its standard error in `target/run-skill/app-stderr.log`, and prints the launch option lines. `seed` declares the stock and both fixtures, the setup `mill-1-setup-1` through `lsh job setup-form --declare`, measured cutting data for `em10` in 6061-T6 on `mill-1`, and force data `al6061-t6-maker` through `lsh job material-form --declare`; the seeded gate now fails conditions 2, 6 and 8, not 7. `hid.swift` finds the app's window and an open sheet while the screen is locked. `inside.swift`, loaded into the test copy only, draws a window that `screencapture` cannot read and clicks, chooses in pop-ups, focuses text fields and scrolls from inside the app; the driver's `ss`, `click`, `pick`, `focus`, `scroll` and `controls` use it. SKILL.md lists only commands that were run.
- Where the build differs from the design: the stock and fixtures come from `job-release-records.json`, which holds them, not `job-shop-records.json`, which holds the tool records; the seed also declares the fixtures. A tab that is not the tab the sheet needs is left out with a problem, and the sheet's tab is used (the design did not say). The smallest window the driver makes is 1080 by 712 (`--size 1080x680` gave a 1080 by 712 window), and the default is 1440 by 900 cut to the screen's visible area, 1440 by 864 on the screen used. The Tools page was not too wide at the default size, as the design read from SKILL.md; it was at the smallest. The run skill clicks through its in-app helper, which the design did not foresee: clicks posted from outside did not register.

**Fix pass after review of Steps S, C and O**, on branch `feat/job-machine-setups`. Each fix has a test that fails without it; each was checked by taking the fix out and running the test.

- The clash note (`imported_clash` in `crates/harness-core/src/job/editor.rs`) said "Their qualification steps are counted apart" whenever the raw JSON differed, which was false when only the spindle nose outline or the decimals differed: the key holds neither, so the steps recorded for the imported version would count for the declared setup. It also fired when the only difference was a missing `pole_cone_deg` or `max_accel` key. The editor now asks the engine for both qualification keys (`CamEngine::profile` on the stored manifest and on the same manifest with the declared setup in place), notes a different key, makes the same key with another nose or other controller settings a problem on the setup field, and says nothing when the two mean the same to the engine and the sheet. Tests in `crates/harness-cli/tests/job_setup.rs`: another nose and other decimals each a problem with no note, and a stored version with no `pole_cone_deg` and no accelerations against a declared setup with `null` ready with nothing said.
- An imported setup or force data that means the same as a declared one was dropped from the choices, so a draft that had chosen it (for example before Declare setup… on top of the editor) got "not one of the choices". It now stays offered to a draft that names it, its detail naming the declared twin. Test: a ready draft stays ready after both twins are declared, and a draft that names neither is offered the declared ones only.
- The stamp. One `numbers_cutter` per operation covered all five numbers, the app took its value from the last answer rather than the draft, and a number typed while the operation had no cutter got no stamp. So retyping one number after a tool change cleared the problem on the other four, a number typed just after a tool change was stamped with the old cutter, and numbers typed before the first tool carried over to any later tool with no problem. Now each number has its own stamp key, the app writes the operation's tool as the draft holds it at that moment (or the hub's word for none), and the hub reads each number on its own, as [typing over](#typing-over-and-what-happens-when-the-tool-material-or-machine-changes) says. `JobEditorStamp` in `macos/HarnessModels.swift` and its smoke test rules changed with it. Tests in `crates/harness-cli/tests/job_cutting.rs`: one number retyped and one cleared, with the other numbers still problems; a number typed before any tool; a stamp naming an assembly the library does not hold; the new version, one number at a time.
- The order test recorded the data for any machine before the data for mill-1, so newest first alone gave the asserted order and taking out the machine rule failed nothing. It now records them the other way round, and a newer measured entry for any machine still comes after mill-1's.
- The setup form's 28 field cases checked only that their problem was among the findings. They now check that it is the only one, so running the kinematics check after a structural problem fails the test. That showed one more case said twice: Travel from -10001 mm also gave the span problem on Travel to. The span against the shop machine is now checked only for an axis whose travel from and to have no problem already (`checks_against` in `crates/harness-core/src/job/setup.rs`, used by the form and by `job.declare_setup`).
- `macos/App/HubForm.swift`: a pop-up left blank showed "Choose…" although the hub read its fill. A fill on a choice field now carries the hub's `title` ("Filled: Measured trial", built in `Field::fill`), which the pop-up shows as its empty choice; every choice is still listed under its own title, so the hub's first cutting data entry can be chosen and stays chosen when a newer one is recorded. Tests: the titles in `job_setup.rs` and `job_cutting.rs`, and `JobEditorFill.title` in the smoke test. In a row of fields the labels wrap to three lines and the inputs line up (`VerticalAlignment.fieldTop` in `macos/App/Components.swift`), so "Acceleration · mm/s² · optional" in the setup sheet's axis rows is no longer cut off.
- This section's opening line said Part 3 was not built and that no code had been run; it now says what is built. SKILL.md said everything the driver makes is under `target/run-skill/`; it now names the zip, the test copy's settings and its saved state, which are written elsewhere.

## Screens reviewed

Looked at on 2026-12-14, in a separately signed test copy of the app (bundle id `com.lightspeedmetal.harness.test`; nothing under `/Applications` was touched), on a copy of the workspace the smoke test leaves behind: machine `mill-1`, tool `em10-a` in T1, stock `stock-al6061-40x30x12`, fixtures `vise-jaw-front` and `vise-jaw-rear`, part `plate`, the sample job and job `job-plate-editor`. **No real button was clicked and no field was typed into by hand.** The computer-use tool did not connect in this session. The test copy was given a scratch hook, never committed, that draws the editor sheet and the main window offscreen (`cacheDisplay`), fills the draft, scrolls to a section and, for the Record screens, calls the sheet's own record action. The screenshots are under `.claude/review/job-editor/` in the worktree and are not committed. Each is in Studio light and dark (`-studio-light.png` and `-studio-dark.png`).

- The empty new job: `editor-new-empty`. Every section with its count of problems, each problem under its field, Record off.
- Each section filled, from nothing, ready to record: `editor-filled-job` (job, and the machine setup with its facts), `editor-filled-work_offset`, `editor-filled-stock`, `editor-filled-target`, `editor-filled-fixtures`, `editor-filled-tools` (with a structural section row) and `editor-filled-operations` (a face and a drill operation).
- A draft with problems shown against their fields: `editor-findings-top` (a number typed with a comma), `editor-findings-stock` (a grid over the cap), `editor-findings-tools` (an assembly and a station used twice) and `editor-findings-operations` (no spindle speed).
- A refused Record: `editor-refused-record`. The draft was ready; the same job file was then recorded from outside the sheet, and Record was pressed. The refusal shows in the sheet in the hub's words, and the sheet asks the hub again, so Record turns off and the job field shows "nothing has changed".
- A recorded job: `editor-before-record` (the ready draft) and `job-recorded` (the job's page after Record, with the new version latest).
- The Jobs page with Import job… and New job…: `jobs-page`.
- New version of an existing job: `editor-new-version` (the note naming the version it was filled from, and "nothing has changed" until something changes) and `editor-new-version-operations`.

Fixed after looking: "1 revisions" now reads "1 revision"; a refused Record left "Ready to record" and Record on, and now asks the hub again; the Young's modulus column heading was cut off and now fits; each fixture's title names its record. `editor-filled-fixtures` was drawn again after the title change.

Looked at again after the fix pass, on 2026-12-15, in Studio light and dark. The computer-use tool did not connect, so no test copy of the app was opened. A scratch program, never committed, built the app's own `macos/App` sources with a hook that edits the sheet's draft and scrolls it, drew `JobEditorSheet` offscreen against the packaged `lsh` on a scratch workspace (machine `mill-1`, tool `em10-a`, the sample job `job-face-plate-01`), and saved each screen with `cacheDisplay`. The screenshots are in the same folder:

- `editor-new-empty`: the title "New job" and "Choose…" from the hub.
- `editor-new-version-edited`: after one spindle speed is changed, the note "Filled from version 1 of job job-face-plate-01" is still shown, with the title from the hub and Record on. `editor-new-version-stock`: the refine toggle drawn from the hub's on value.
- `editor-drill-retract-rapid`: a rapid retract on the library end mill; the compile problem is under Retract, and the choice states the rule. Row labels such as "Peck depth · mm · optional" fit on one line.
- `editor-check-failed`: a check the hub refused (a draft naming a version the hub does not hold). The refusal is in the footer in place of the ready words, and Record is off.
- `editor-two-operations`, `editor-item-removed-before-answer` and `editor-item-removed-answered`: with a face and a drill operation, the face is removed. Before the hub answers, the drill keeps its own drill form and holes, titled "Operation 2" from the earlier answer, with Record off and the footer saying the hub is being asked; after the answer it is "Operation 1".

Not seen in the fix pass: a Record pressed, the fields while Record runs, the job's page after Record from an older version, and typing by hand. The speed of a drill with many holes was not measured.

Not seen in the first look: the editor at the smallest window size; a sheet opened by the real New job and New version buttons (the buttons themselves were seen, in `jobs-page` and `job-recorded`); the success banner after Record (it had gone by the time the page was drawn); the other five themes; a pocket or contour operation; a round bar stock refusal on screen (it is covered by a test); typing in a field and the re-check after it.

### Steps S, C and O

Looked at on 2026-12-15 with the run skill (`driver.py`), in its separately signed test copy (bundle id `com.lightspeedmetal.harness.test`; nothing under `/Applications` was touched), on the sample workspace its `seed` makes, every screen in Studio light and dark. The app was opened at each page, tab and sheet by the launch option. The screen was locked, so the person's screen was not used: keys were posted to the app's process, and fields, pop-ups, two buttons ("Add an operation" and "Add a tool") and scrolling were driven by the skill's in-app helper, which acts as a person's choice in the menu or a click does. With a sheet open, `screencapture` could not read the app's windows, so those screens were drawn from inside the app (`cacheDisplay`) as two images, the window and the sheet. The screenshots are under `.claude/review/job-setups/` in the worktree and are not committed, each `-studio-light` and `-studio-dark`:

- A job's Gate tab opened by `--open job/job-face-plate-01 --tab gate`: `o-gate`. The gate fails 2, 6 and 8, each with the hub's words and the actions still needed.
- Each Tools tab at the default window (1440 by 864 on this screen) and at the smallest (1080 by 712): `o-tools-tools-default`, `o-tools-tools-1080x712`, and the same for `machines`, `library` and `check`. Both edges show on every one. At 1080 the Tools tab shows the narrow table.
- The setup declared, on the Machines tab: `o-machines-setups`, with "Machine setups 1", `mill-1-setup-1` with its profile and post, who declared it and when, and Declare from this…; the Machines tile counts "1 setup".
- The declare setup sheet opened by `--sheet declare-setup/mill-1`: `o-setup-sheet-empty`, with the hub's next free id `mill-1-setup-2` filled and 17 problems; and `o-setup-sheet-refused`, with `mill-1-setup-1` typed: "Setup mill-1-setup-1 is already declared; a changed setup needs a new id." under the field.
- The setup sheet opened from the editor's own Declare setup… button: `o-editor-setup-sheet-on-top` (the image is the sheet; the editor under it is not drawn).
- The editor for a new job with the declared setup chosen: `o-editor-new-setup-chosen`. Part, revision, shop machine `mill-1` and machine setup `mill-1-setup-1: mill-3x-v1 version 1.0.0, iso-rs274-g54 post 0.1.0`, "Declared by mario on 2026-12-14", and the setup's facts (axes, spindle, nose, decimals).
- An operation with its numbers from the library: `o-editor-operation-filled`, a new job with tool `em10-a` and a face operation. Spindle speed 10000, feed 1200 and plunge 300, each with "Tool library: measured, em10 in 6061-T6 on mill-1, Trial T-12 on the plate fixture, recorded 2026-12-14 by mario"; the source "Measured trial" with its reason; and the cutting data field naming the hub's first choice.
- A number typed over: `o-editor-typed-over`, a new version with spindle speed 9000: "You typed 9000; the tool library gives 10000." and Use 10000.
- The Library tab with force data: `o-library-forces`, `al6061-t6-maker: 6061-T6: kc1.1 750 N/mm², mc 0.23, radial ratio 0.35, edge force 5 N/mm`; and the force data sheet opened by `--sheet declare-material-forces`: `o-forces-sheet`.

Fixed after looking: the Job check tab's tool row at 1080 ("EXPECTS STA…" and the place cut off); and the force data sheet's problem "Choose the where the numbers come from.", from the hub's label for the source field, which is now "Source of the numbers" (`crates/harness-core/src/job/forces.rs`), so the problem reads "Choose the source of the numbers." (`o-forces-sheet` was drawn again after it). The Tools tab at 1080 and the new version's tool sections were fixed before these screenshots, after earlier ones showed them cut off.

Not seen: the editor opened by `--open job/<id> --sheet new-job` (only from `jobs`; `new-version` was opened from a job page); the stock and fixture sheets opened on top of the editor; a setup sheet filled ready to declare, and Declare pressed; Record pressed from these screens; the product page opened at a tab; the other five themes; a person's own clicks (every action was sent by the helper or as a posted key).

Looked at again after the fix pass, on 2026-12-15, with the run skill on its seeded sample, each in Studio light and dark, saved under `.claude/review/job-setups/` (not committed):

- `f-setup-top` and `f-setup-axes`: the setup sheet opened by `--sheet declare-setup/mill-1`. The Template pop-up reads "Filled: 3-axis vertical mill, ISO RS-274 (G-code) controller", with "The only template the hub ships" under it. In each axis row "Fastest rate · mm/min" and "Acceleration · mm/s² · optional" wrap to two lines and the five inputs line up.
- `f-editor-typed-before-tool`: a new job with the declared setup, a face operation, spindle speed 18000 and feed 1500 typed before the operation's tool was chosen, then tool `em10-a` chosen. Both numbers show "This number was typed before a tool was chosen; the tool is now em10. Type it again or clear it to use the tool library."; plunge shows the library's 300. The Cutting data pop-up reads "Filled: Measured: 10000 rpm, …", not "Choose…".
- `f-editor-one-retyped`: spindle speed typed again as 9000. Its problem is gone and it shows "You typed 9000; the tool library gives 10000." with Use 10000; the feed's problem stays.
- `f-editor-filled`: both numbers cleared. They show 10000 and 1200 from the library, and the source pop-up reads "Filled: Measured trial" with "Tool library: measured on mill-1, so it is a measured trial".
- Not saved as a screen, read with the driver's `controls`: the Cutting data pop-up lists the measured entry under its own title too; `pick` chose it, and after newer measured data (11000 rpm) was recorded through `lsh` and the app refreshed, the pop-up still showed the 10000 rpm entry while its empty choice read "Filled: Measured: 11000 rpm, …".

Not seen after the fix pass: the clash problem and the twin choice on screen (both are covered by the Rust tests), and a new version with one number typed again.

## Not built

- Round bar stock, rotary workpieces, allowed body contacts, a tool axis other than +Z, typed tools, and operation kinds other than the four above.
- Any check of a draft against the release gate. The gate runs on a pipeline result, after Run, as before.
- Gateway (MCP or HTTP) tools for the editor or for machine setups.
- Saving a draft that is not ready. Closing the editor drops it, with no question first ([decision 7](#decisions-for-mario)).
- Offering a rapid hole retract only for tools that qualify ([decision 7](#decisions-for-mario)).

## Limits

- **Old job files are not opened.** `job_imported` records the digests of the file's meaning, its machine setup and its force data (`VersionIndex` in `crates/harness-core/src/job/records.rs`), and `lsh verify` works them out from the file again. An answer opens one file for each different setup or force data it offers, and the version a draft was filled from. A version imported before the index was recorded is still opened on every answer. A file that cannot be read is a note naming its job and version, and stops no draft.
- The editor proves that a draft becomes a job file import accepts and compile accepts. It does not prove the job is a good one: the pipeline run and the release gate still decide that.
- Compile problems come one at a time: compile stops at its first problem. So do import-check problems, placed against a section only.
- Compile has one refusal for the stock and the finished part envelope together ("invalid stock or target declaration"), and it names the blank. The editor shows it against the Stock and grid section with no field, even when the field to change is in the envelope.
- The sheet asks the hub again when the app reads a new log position: after any command the app runs, and within a second or so of anyone else writing to the workspace's log or the shop's, which the app watches. `lsh` reads the hub again before it imports, so what is no longer there is refused. A draft filled from a version that is no longer the latest can still be recorded, because that is how a person goes back; its first note names the versions recorded since and who recorded the last.
- The launch option's pages taking their tab and sheet, and the narrow Tools table, are view code: the smoke test covers `LaunchTarget.parse`, and the run skill's screenshots showed the rest.
- The run skill's in-app helper is loaded only into its test copy and reaches the app as a person would not: it chooses through a pop-up's menu, clicks at a point and draws windows itself. A screen it drives proves the screen draws and answers; it does not prove a person can reach every control by pointer and keyboard.
- The sheet's own view code (the footer on a failed check, the fields held while Record runs, the cancelled check) is not in the smoke test, which cannot build `macos/App`; the rules under it (`JobEditorCheck` and the item lookup) are. The same holds for the machine setup and force data sheet, the Machines tab's setups block, the Library tab's force data panel, the cutting data sheet's material picker, the typed-over note and its Use button, and the editor's action buttons: the smoke test covers the model they read (fills, typed-over notes, stamps, field facts, actions, section and draft rows, the material choice) and the client calls they make, not the views.
- A problem compile reports is placed by matching words in its text to the manifest's field names. A text that names no field is shown against its section.

## Machine setups, cutting numbers and opening at a page

**All three parts (Steps S, C and O) are built, with a fix pass after review, and merged into `main` by PR 100; see [built so far](#built-so-far).** This section was written as the design on 2026-12-15 from the code on `main` at `7551c7f` (the merge of PR 99, the job editor), before any of it was built, and revised the same day after a review against the code. Where the build differs from it, [built so far](#built-so-far) says so under each step, and the fix pass changed the rules on the clash note, imported setups and force data that mean the same as declared ones, and the stamp, as each place below now says. Nothing here is final until Mario approves it; each [decision](#decisions-for-mario-1) has a default that holds until he says otherwise.

Three parts:

1. **Machine setups.** A machine setup becomes a record of the shop tenant, declared in the Mac app from a template the hub ships. The person types only what the template cannot know, and never writes JSON or chooses a file. The editor then offers declared setups as well as those of imported job versions. It also opens the sheets that declare a setup, a stock record and a fixture record on top of itself ([decision 22](#decisions-for-mario-1)), so a job can be made from an empty shop and the first job on a machine no longer has to be imported as a file. This is option a of [decision 1](#decisions-for-mario).
2. **Cutting numbers from the tool library.** When an operation names a tool, the hub looks up the tool library's cutting data for that cutter, the stock's material and the machine. It fills the spindle speed, feed, plunge, step-down and step-over, and names where each number came from. The person may type over any of them. The material's cutting force data for the force, power and torque checks becomes a declared shop record too, offered beside what imported versions carried.
3. **Opening the app at a page.** A launch option opens the Mac app at a route, a tab and a sheet, so agents and the run skill can see any screen without a scratch hook. The Tools page is fixed so it fits the default window.

The rule of the editor holds for every new screen: the hub sends every field, unit, limit, default, choice and word as JSON, and the app sends back only what was typed and chosen, as text, plus a value the hub sends for it to write when a field is typed (the `stamp` of Part 2).

### What the code does today

These facts, read in the code, decide the shape of the design:

- **What a job file carries for the machine.** `JobManifest` (`crates/harness-cam/src/manifest.rs`) carries `machine_profile_id`, `machine_profile_version`, `machine_profile` (`harness_kinematics::MachineProfile`: three linear axes, rotary axes, `spindle_nose_mm` as a point, `tool_axis` and `pole_cone_deg`), `spindle_limits` (minimum and maximum rpm, kW, N·m) and `dialect` (`dialect_id`, `family`, `post_version`, `work_coordinate_code`, four decimals and `use_tool_length_comp`). The job file's wrapper (`JobFile` in `crates/harness-core/src/job.rs`) adds the shop machine's name and `spindle_nose_mm` as a list of profile points from the gauge line. `ToolDeclaration::from_library` puts that list on every library tool as its spindle nose segment.
- **There are two spindle noses.** `machine_profile.spindle_nose_mm` is a point: where the gauge line is with every linear axis at 0, in the machine frame (`[0, 0, 90]` in the sample job). The solver (`forward_in_frame` in `crates/harness-kinematics/src/solver.rs`) starts from it and adds each axis position along that axis's tool-relative direction. Axis 0 is not the controller's home position: with travel -150 to 150, 0 is mid-travel. The travel limits and the editor's work offset origin are in the same frame. The wrapper's `spindle_nose_mm` is the nose's outline: points of height and radius above the gauge line (`[{z 0, r 24}, {z 20, r 24}]` in the sample). Both are specific to the machine, so the person types both.
- **How the editor fills them today.** `setup_of` in `crates/harness-core/src/job/editor.rs` takes the profile id and version, the profile, the spindle limits, the dialect without its work coordinate, and the nose outline from each stored job version that names a shop machine. It names that setup by the canonical digest of the JSON. `compose` writes them back into the job file, with the work coordinate the person chose. The editor offers only these.
- **What compile checks.** `JobManifest::compile` checks the four identifiers (1 to 64 of `A-Z a-z 0-9 - _ .`, not starting with a point). It calls `Machine::new`, which validates the profile, and it needs a `max_rate` on every axis. It checks that the spindle limits are positive and finite with the minimum no more than the maximum, that the work coordinate is G54 to G59, that linear and rotary decimals are 3 to 6 (rotary decimals too, with no rotary axis), that feed decimals are 1 to 4 and spindle decimals 0 to 2. `MachineProfile::validate` (`crates/harness-kinematics/src/machine.rs`) checks the axis names, the unit directions, that travel is finite and increasing, that the margin is from 0 to less than half the range, that rates and accelerations are positive when given, and the home point and tool axis. `ToolAssembly::new` needs at least two nose points, the first at z 0 (the gauge line), z never falling, the last above the first, and no negative radius.
- **The qualification key.** `QualificationKey` (`crates/harness-core/src/job/records.rs`) is the shop machine, `machine_profile_id`, `machine_profile_version`, `machine_profile_digest`, `dialect_id` and `post_version`. `CamEngine::profile` takes the digest from `JobManifest::machine_profile_digest`, the canonical digest of the parsed `(machine_profile, spindle_limits)`. So the spelling of a number does not change the digest, but every identifier string does. The key also holds the digest of the whole dialect without its work coordinate (`ControllerDialect::settings_digest`) and the digest of the job file's spindle nose outline, since 2026-12-22.
- **How shop records are declared.** Stock and fixtures are `JobEvent::StockDeclared` and `FixtureDeclared`, in the shop tenant's `JobState`. They are sent by `job.declare_stock` and `job.declare_fixture`, staff only (the router refuses any job command from anyone else), and refused outside the shop tenant (`not_the_shop` in `crates/harness-core/src/hub/job_record_commands.rs`). They are checked on write and on replay by `JobState::check` through `check_declaration`: the id is new, the digest is the hash of the specification, and the specification validates. A changed record needs a new id. Tool capacity is `ToolingEvent::CapacityDeclared`, which names the shop machine and the digest of its machine record. Its check fails, on write and on replay, when that record is not the one in force (`check_capacity`), and the overview marks a capacity stale when the machine is declared again. None of these needs a named person. Only finding acceptance, approval and qualification steps do (`JobEvent::named_action`, checked by `JobState::check_actor` on write and on replay). The shop's stock and fixtures are read with `job.shop_records`, which also sends the forms' facts. In the Mac app, stock and fixtures are declared only from a job's Gate tab (`JobGateTab.swift`), and the hub offers that only for the record ids an existing job names (`crates/harness-core/src/job/release_gate.rs`). So in a shop with no job, the app has no way to declare the stock the editor's Stock field needs.
- **The editor is a modal sheet.** `JobPages.swift` and `JobDetail.swift` show it with `.sheet`. While it is open the person reaches another page only through the menu, which asks before it drops the draft; Cancel drops it without asking ([decision 7](#decisions-for-mario)).
- **Where the engine types live.** `ControllerDialect`, `DialectFamily` and `SpindleLimits` are in `crates/harness-cam/src/manifest.rs`. `harness-cam` depends on `harness-core`, so `harness-core` cannot name them. `harness-core` does depend on `harness-kinematics`, so it can name `MachineProfile`.
- **What the hub can read beside a record.** `JobEnv` holds only the revisions and the artifacts' info. It is built in two places in `crates/harness-core/src/state.rs`: `TenantState::job_env()`, which `check` uses on write and on replay, and inline in `apply_kind_with_context`, where `self.jobs` is borrowed mutably to apply the event. `ToolingEnv` also holds `machine_profiles`, the name and record digest of each shop machine. Replay has no artifact bytes and no engine: a rule that needs the shop machine's travel or a compile can run only on write.
- **Cutting data in the tool library.** `CuttingDataSpec` (`crates/harness-core/src/tooling/cutting.rs`) is one cutter definition in one material, for one machine or any machine. It has a truth (`declared`, `simulated` or `measured`), a `source` in words, an optional R&D practice, `spindle_rpm`, `feed_mm_min` and `plunge_mm_min`, and optional `stepdown_mm` and `stepover_mm`. Records are kept per cutter, never changed and never averaged. `ToolingState::cutting_data_for(cutter, material, machine)` gives them newest first. A machine filter also matches data stated for any machine. The material is compared as text.
- **Cutting force data of a material.** The hub has no record of it. The words `kc1_1` and `kienzle` appear in `harness-core` only in the editor's offer of what imported versions carried. The job manifest's `material_cutting` (name, source, kc1.1, mc, radial ratio, optional edge force) is the only place it lives. The release gate's "Cutting material" condition needs its `name` to equal the stock record's material, compared as text.
- **How the app reads its settings.** `WorkspaceStore` reads `dataRoot`, `tenant`, `actor` and `shopTenant`, and the app reads `interfaceTheme` and `appearance`, from `UserDefaults.standard` (keys in `SettingsKey`, `macos/App/Store.swift`). Launch arguments such as `-dataRoot <path>` override them for that launch. `Route` is an app enum in `macos/App/Store.swift`. The tabs `JobTab`, `ToolsTab` and `ProductTab`, and the editor sheet, are each page's own `@State`, so nothing outside a page can set them today. The smoke test cannot build `macos/App`, so a rule it should test must live in `macos/HarnessModels.swift`.

### Part 1: machine setups

#### The record

A machine setup is a `JobEvent` in the shop tenant's `JobState`, beside stock and fixtures:

```json
{"kind": "machine_setup_declared",
 "setup": "mill-1-setup-1",
 "machine": "mill-1",
 "machine_record": "<digest of mill-1's machine record in force>",
 "digest": "<canonical digest of spec>",
 "spec": {
   "template": "vmc-3-axis-iso",
   "template_version": 2,
   "machine_profile_id": "mill-3x-v1",
   "machine_profile_version": "1.0.0",
   "machine_profile": {"linear": [
       {"name": "X", "side": "table", "direction": [-1.0, 0.0, 0.0], "travel_mm": {"min": -150.0, "max": 150.0, "margin": 2.0}, "max_rate": 6000.0, "max_accel": 500.0},
       {"name": "Y", "side": "table", "direction": [0.0, -1.0, 0.0], "travel_mm": {"min": -150.0, "max": 150.0, "margin": 2.0}, "max_rate": 6000.0, "max_accel": 500.0},
       {"name": "Z", "direction": [0.0, 0.0, 1.0], "travel_mm": {"min": -120.0, "max": 120.0, "margin": 2.0}, "max_rate": 4000.0, "max_accel": 400.0}],
     "rotary": [], "spindle_nose_mm": [0.0, 0.0, 90.0], "tool_axis": [0.0, 0.0, 1.0], "pole_cone_deg": null},
   "spindle_limits": {"min_rpm": 1000.0, "max_rpm": 18000.0, "max_power_kw": 3.5, "max_torque_nm": 4.5},
   "dialect": {"dialect_id": "iso-rs274-g54", "family": "iso_rs274", "post_version": "0.2.0",
               "linear_decimals": 4, "rotary_decimals": 4, "feed_decimals": 1, "spindle_decimals": 0,
               "use_tool_length_comp": true, "safe_retract_machine_z_mm": 118.0},
   "spindle_nose_mm": [{"z_mm": 0.0, "radius_mm": 24.0}, {"z_mm": 20.0, "radius_mm": 24.0}],
   "note": "Optional, in words"}}
```

- `setup` is a new id type, `SetupId` in `crates/harness-core/src/ids.rs`, with the same rules as a stock id. It is never reused: a changed setup is declared under a new id.
- `spec` holds the setup in full, exactly as a job file carries it, except the work coordinate, which each job chooses. It is not stored as a template id plus typed values. A template changed by a later hub then cannot move a stored setup's profile digest, and every qualification step recorded for it keeps counting. `template` and `template_version` record where it came from, for the reads.
- `machine_profile` is stored as JSON (`Value`), in the shape the sample job file spells it: `side` only on an axis that moves the table, `pole_cone_deg` written as `null`, and `max_accel` written as `null` when it is left blank. The digest is taken over that JSON. It is not stored as `harness_kinematics::MachineProfile`, so a later change to that type's serialised shape cannot change a stored setup's digest, and a later tightening of `MachineProfile::validate` cannot stop the shop's log replaying. On write the hub also reads it as `MachineProfile` and runs `validate`; on replay it runs only the hub's own checks (see the rules below).
- `spindle_limits` is `SetupSpindleLimits {min_rpm, max_rpm, max_power_kw, max_torque_nm}`, four `Number`s. `dialect` is `SetupDialect {dialect_id, family, post_version, linear_decimals, rotary_decimals, feed_decimals, spindle_decimals, use_tool_length_comp, safe_retract_machine_z_mm}`: the dialect without `work_coordinate_code`, with `family` a `String` the template fixes (`iso_rs274`). Both are types of `setup.rs`, because `harness-core` cannot name harness-cam's `SpindleLimits`, `ControllerDialect` or `DialectFamily`. Test 7 holds them to harness-cam's types. `safe_retract_machine_z_mm` is required on write. A setup declared before it was asked for has none and still replays, with its digest unchanged, but compile refuses its jobs ([CAM and verification](06-cam-and-verification.md#what-verification-can-and-cannot-prove)). `spindle_nose_mm` is the wrapper's list of `{z_mm, radius_mm}`.
- `machine_record` is the digest of the shop machine's record in force when it was declared, as tool capacity names it.

`JobState` gains `setups: BTreeMap<SetupId, SetupRecord>` (`SetupRecord` is the spec, its digest, the machine, the machine record, `by` and `at_ms`). `JobEnv` gains `machine_profiles: &BTreeMap<String, Digest>`, filled from the tenant's state as `ToolingEnv` is, in both places it is built: `TenantState::job_env()`, which the checks on write and on replay use, and the inline `JobEnv` in `apply_kind_with_context`, which stays inline because `self.jobs` is borrowed mutably there. The new code lives in a new module, `crates/harness-core/src/job/setup.rs`.

**The job file does not change.** It does not name the setup. The editor composes the same `lightspeed-job-1` file from a declared setup as from an imported one, so `job.import`, the run, the gate and the qualification key cannot tell the two apart ([decision 8](#decisions-for-mario-1)).

#### The template the hub ships

One template, `vmc-3-axis-iso` version 2, titled "3-axis vertical mill, ISO RS-274 (G-code) controller". It is a constant in `setup.rs`. Version 1 differs only in its post version, 0.1.0: the form no longer offers it, setups made from it still replay, and compile refuses their jobs, because the engine now writes programs with post 0.2.0 ([CAM and verification](06-cam-and-verification.md#qualifying-a-machine-and-post)). Templates are only added, never changed or removed: a changed template is a new version, so a stored setup's template and version always name one the hub still knows. Other templates are [decision 9](#decisions-for-mario-1).

**Fixed by the template** (shown as facts on the form, never typed):

| What | Value |
|---|---|
| Axes | Three linear axes named X, Y and Z. No rotary axis, so no pole cone |
| X | +X moves the tool to the right relative to the work (stored as the table moving, direction (-1, 0, 0)) |
| Y | +Y moves the tool away from the operator relative to the work (stored as the table moving, direction (0, -1, 0)) |
| Z | +Z moves the tool up, away from the work (stored as the head moving, direction (0, 0, 1)) |
| Fits | Table-moving mills and gantry routers alike: the hub uses only each linear axis's motion of the tool relative to the work |
| Tool axis | +Z, (0, 0, 1) |
| Controller family | ISO RS-274 (`iso_rs274`) |
| Dialect id and post version | `iso-rs274-g54`, post `0.2.0`. The dialect id names the controller dialect, not the work coordinate: the post writes it into every program header, so a G57 job's program also reads `iso-rs274-g54` |
| Reading the numbers | Travel and the gauge line point are machine positions, in the frame where every axis reads 0. Jog to each end of an axis and read its machine position from the controller |
| Rotary decimals | 4 (compile needs 3 to 6 even with no rotary axis) |
| Tool length compensation | Used (G43 Hn) |
| Rapid moves | Each axis at its own rate: each rapid is checked over the whole box between its ends. The setup does not carry `rapid_motion`, so the engine reads `independent` ([CAM and verification](06-cam-and-verification.md#what-verification-can-and-cannot-prove)) |
| Work coordinate | Not part of the setup: each job chooses G54 to G59 in the editor, as today |

These are the values of the sample job file `crates/harness-cli/tests/fixtures/job-face-plate.json`, so a setup declared with that file's typed values composes the same machine fields, key for key. "Fits" was checked in the code: `side` on a linear axis is read only by `LinearAxis::tool_relative_direction` (`crates/harness-kinematics/src/machine.rs`); every other read of `side` in the engine crates is of a rotary axis.

**Typed by the person.** "Required" means blank is a problem on the field. The limits are the hub's own range checks; the "Why" column says which come from compile or the kinematics and which are the hub's ranges for a plausible machine ([decision 12](#decisions-for-mario-1)):

| Section | Field (key) | Unit | Limits | Default | Why |
|---|---|---|---|---|---|
| Setup | Setup id (`setup_id`) | | 1 to 64 of `a-z 0-9 - _` (the stock id rule); not already declared | fill: `<machine>-setup-<n>`, the next number not declared | Id rule. The help says it names the setup only and is not part of the qualification key |
| Setup | Shop machine (`machine`) | | One of the shop's declared machines | none; set in the draft when the sheet is opened from a machine's panel or from the editor | |
| Setup | Template (`template`) | | One of the hub's templates | the only one, while there is one | |
| Setup | Note (`note`) | | Optional; at most 1024 bytes | blank | Statement length |
| Machine profile | Profile id (`profile_id`), Profile version (`profile_version`) | | Compile's identifier rule; the same id and version as a setup already declared for this machine only with the same values | fill: id `<machine>-3x`; version `1`, or the next whole number not declared for that id on this machine | They are part of the qualification key, so the person names them ([decision 10](#decisions-for-mario-1)). The help says: "These name this machine's kinematics in the qualification key. A new version needs the four qualification steps again." |
| Axes, a row per axis X, Y, Z | Travel from (`x_min`), Travel to (`x_max`) | mm | -10 000 to 10 000; from is less than to | none | Kinematics needs finite, increasing travel. The row shows the shop machine's declared travel on that axis as a fact ("mill-1 declares 400 mm"), and the help says the numbers are machine positions, the same frame as the job's work offset origin |
| | Margin (`x_margin`) | mm | 0 to less than half of (to minus from) | 0 | Kinematics |
| | Fastest rate (`x_rate`) | mm/min | more than 0, at most 200 000 | none | Compile needs a rate on every axis |
| | Acceleration (`x_accel`) | mm/s² | Optional; more than 0, at most 50 000 | blank, written as `null` | Compile needs only the rate, and the engine uses the acceleration only when it is given, for the time of each move (`crates/harness-cam/src/motion.rs`). The help: "Optional. Leave it blank if you do not know it: move times are then worked from the rates alone, so they are shorter than the machine takes. It is part of the profile digest, so a later change is a new profile version." |
| | And for each axis: its span (to minus from) | mm | no longer than the shop machine's declared travel on that axis | | The release gate's travel condition compares the same numbers |
| Spindle | Slowest speed (`min_rpm`), Fastest speed (`max_rpm`) | rpm | more than 0, at most 200 000; slowest no more than fastest | none | Compile |
| | Power (`max_power_kw`) | kW | more than 0, at most 1000 | none | Compile needs it positive |
| | Torque (`max_torque_nm`) | N·m | more than 0, at most 10 000 | none | Compile needs it positive |
| | Gauge line with every axis at 0 (`gauge_x`, `gauge_y`, `gauge_z`) | mm | -10 000 to 10 000 | none | The profile's `spindle_nose_mm` point: where the gauge line is with every linear axis at 0, in the same machine frame as the travel and the work offset origin. Not the controller's home position. One help, shared by X, Y and Z, says the gauge line is the spindle's reference point that tool lengths are measured from |
| Spindle nose outline | Rows of height above the gauge line and radius (`nose`) | mm, mm | 2 to 64 rows; the first at height 0; heights never fall; the last above 0; radius more than 0, at most 1000; height at most 1000 | none | `ToolAssembly::new` and the import's "starts at z 0" rule |
| Controller | Linear decimals (`linear_decimals`) | | 3 to 6 | 4 | Compile |
| | Feed decimals (`feed_decimals`) | | 1 to 4 | 1 | Compile |
| | Spindle decimals (`spindle_decimals`) | | 0 to 2 | 0 | Compile |
| | Safe retract height (machine Z) (`safe_retract_z`) | mm | Required; inside the Z travel less its margin; at most the linear decimals | fill: Z Travel to less its margin, "The top of the Z travel inside its margin" | Compile. The post lifts the spindle straight up to it with `G53 G00 Z` before every spindle stop, tool change and the program end. The help says it must clear every fixture and the work at any X and Y, and be above the home position of every job |

Defaults are given only where the template can know a value: the margins and the three decimals. The setup id, profile id, profile version and safe retract height get a `fill` the person may type over. Travel, rates, spindle numbers, the gauge line point and the nose outline are blank and required; accelerations are blank and optional ([decision 11](#decisions-for-mario-1)). Each field's limits and unit are in its `help`, in the hub's words: rates in mm/min, accelerations in mm/s². The app checks nothing.

The Axes section's note is a worked example in the hub's words: "Travel and the gauge line are machine positions, in the frame where every axis reads 0. On the sample machine X runs from -150 to 150 mm, a 300 mm span centred on 0, and the gauge line is at X 0, Y 0, Z 90 mm with every axis at 0. Jog to each end of an axis and read its machine position from the controller. The job's work offset origin is given in the same frame." The editor's Work offset origin help gains the same frame: "In machine positions, the same frame as the setup's travel."

#### The form, the command and the reads

The form follows the job editor. A draft holds text; the hub reads it and answers with sections, fields, problems and words; and declaring is a read, then one command.

| Hub | `lsh` | What it does |
|---|---|---|
| `job.setup_form` (read; staff only; writes nothing; no engine needed) | `lsh job setup-form [<draft file>] [--from <setup>]` | The form for the draft (an empty one when no file is given), every problem against its section and field, the hub's words, and, when ready, the setup it would declare. `--from` fills a draft from a declared setup, with the setup id and profile version left blank, so they take their fills, and the note "Filled from setup mill-1-setup-1. A changed setup is declared under a new id." |
| `job.declare_setup` (command; staff only; shop tenant only) | `lsh job setup-form <draft file> --declare` | `lsh` reads the draft with `job.setup_form`. Only when the hub says it is ready does it send the answer's `declare` object unchanged as `job.declare_setup`. Otherwise it refuses with "The setup is not ready to declare, so nothing was declared." and every problem, and writes nothing |
| `job.shop_records` (existing read) | `lsh job shop-records` | Gains `setups`, a list of each declared setup's view, beside `stock` and `fixtures` |

The draft:

```json
{"format": "lightspeed-setup-draft-1",
 "values": {"setup_id": "mill-1-setup-1", "machine": "mill-1", "template": "vmc-3-axis-iso",
            "profile_id": "mill-3x-v1", "profile_version": "1.0.0",
            "x_min": "-150", "x_max": "150", "x_margin": "2", "x_rate": "6000", "x_accel": "500",
            "...": "...", "linear_decimals": ""},
 "nose": [["0", "24"], ["20", "24"]]}
```

A blank value with a default takes the default. A key that is not a field of the form is ignored. A wrong format, an unknown top-level key or a draft file over 64 KiB refuses the whole read. Anything else wrong is a problem on its field.

The answer uses the editor's keys, so the app reads both with one model (`JobEditorAnswer` in `macos/HarnessModels.swift`):

```json
{"words": {"title": "Declare a machine setup", "optional": "optional", "choose": "Choose…",
           "checking": "Asking the hub about the setup as it is now…"},
 "draft": {"...": "the draft as read"},
 "sections": [
   {"key": "setup", "title": "Setup", "note": "…", "fields": [
      {"key": "setup_id", "label": "Setup id", "kind": "text", "required": true, "help": "…"},
      {"key": "machine", "label": "Shop machine", "kind": "choice", "required": true,
       "choices": [{"value": "mill-1", "title": "mill-1", "detail": "Travel 400 by 300 by 300 mm"}]},
      {"key": "template", "label": "Template", "kind": "choice", "required": true,
       "choices": [{"value": "vmc-3-axis-iso", "title": "3-axis vertical mill, ISO RS-274 (G-code) controller",
                    "detail": "X, Y and Z move the tool relative to the work; fits table-moving mills and gantry routers; the work coordinate is chosen per job; post 0.2.0"}]}]},
   {"key": "axes", "title": "Axes",
    "note": "Travel and the gauge line are machine positions, in the frame where every axis reads 0. …",
    "facts": [{"label": "X", "value": "+X moves the tool to the right relative to the work"}, "…"],
    "fields": [{"key": "x_margin", "label": "Margin", "kind": "number", "unit": "mm", "row": "X axis",
                "required": true, "help": "0 to less than half the travel.",
                "fill": {"value": "0", "from": "The template's default"}},
               {"key": "x_max", "label": "Travel to", "kind": "number", "unit": "mm", "row": "X axis",
                "required": true, "facts": [{"label": "mill-1", "value": "declares 400 mm of X travel"}], "help": "…"}, "…"]},
   {"key": "nose", "title": "Spindle nose outline",
    "rows": {"key": "nose", "title": "Points from the gauge line", "add_title": "Add a point",
             "columns": [{"key": "z", "label": "Height", "unit": "mm"}, {"key": "radius", "label": "Radius", "unit": "mm"}],
             "max": 64}}],
 "findings": [{"section": "axes", "field": "y_max", "text": "Y spans 400 mm, longer than mill-1's Y travel of 300 mm."}],
 "notes": [],
 "ready": false,
 "ready_text": "3 problems to fix before the setup can be declared.",
 "record_title": "Declare setup mill-1-setup-1",
 "declare": null}
```

When ready, `declare` is `{"setup": "mill-1-setup-1", "machine": "mill-1", "spec": {...}}`, the exact arguments of `job.declare_setup`, and `ready_text` is "Ready to declare. Jobs for mill-1 can use this setup once it is declared." A section with rows and no list is new: it reuses the editor's `Rows` shape on the section itself.

`fill` is new on a field, and Part 2 uses it too. When the draft's value is blank, the hub reads the field as `fill.value`, and `fill.from` names where that value came from. The app shows `fill.value` in the field while the draft's value is blank: in a text field as its placeholder, and in a pop-up as the empty choice titled with the hub's `fill.title` ("Filled: " and the fill's choice), which a fill on a choice field carries. Every choice is still listed under its own title, so the fill's own choice can be chosen, which pins it. Typing or choosing replaces the fill; clearing the field, or choosing the first item, brings it back. `facts` on a field is new too: label and value pairs the app shows beside the field, as it shows a section's facts. The hub sends no fill for Travel to: a span worked from Travel from and the machine's travel would be a guess, and a profile may span less than the machine.

A setup's view in `job.shop_records`:

```json
{"setup": "mill-1-setup-1", "machine": "mill-1", "digest": "…",
 "title": "mill-1-setup-1: mill-3x-v1 version 1.0.0, iso-rs274-g54 post 0.2.0",
 "template": "3-axis vertical mill, ISO RS-274 (G-code) controller, version 1",
 "facts": [{"label": "Linear axes", "value": "X -150 to 150 mm (margin 2 mm), 6000 mm/min, 500 mm/s²; …"},
           {"label": "Spindle", "value": "1000 to 18000 rpm, 3.5 kW, 4.5 N·m"},
           {"label": "Gauge line with every axis at 0", "value": "X 0, Y 0, Z 90 mm"},
           {"label": "Spindle nose outline", "value": "2 points, 0 to 20 mm above the gauge line, radius 24 mm"},
           {"label": "Decimals", "value": "linear 4, rotary 4, feed 1, spindle 0"},
           {"label": "Tool length compensation", "value": "Used"},
           {"label": "Rapid moves", "value": "Each axis at its own rate: each rapid is checked over the whole box between its ends"},
           {"label": "Safe retract height", "value": "machine Z 118 mm (G53 G49 G00 Z)"}],
 "current": true,
 "current_text": "Declared against mill-1 as it is declared now.",
 "note": null, "by": "mario", "at_ms": 0}
```

`current` is false when the shop machine has been declared again since. `current_text` then reads "Declared against an earlier record of mill-1. Jobs still use it; its travel is checked against mill-1 as declared now." ([decision 13](#decisions-for-mario-1)).

#### Rules, and where each is checked

On write the hub checks everything below, in `Hub::plan_job_record`, before any event. On replay `JobState::check` checks what replay can see, so a log edited by hand does not replay.

| Rule | Write | Replay | Refusal (hub's words) |
|---|---|---|---|
| The actor is staff | yes (the router) | no: the log does not keep the role, as for stock and fixtures | "Machining jobs are staff-only." |
| The tenant is the configured shop | yes | no: as for stock | "A machine setup is declared in the shop tenant, shop, not in acme. Nothing was recorded." |
| The setup id is new | yes | yes | "setup mill-1-setup-1 is already declared; a changed setup needs a new id" |
| No setup declared earlier for the same machine has the same profile id and version with other values (any of the six compared parts: profile id, profile version, profile, spindle limits, dialect, nose outline, numbers read as floats) | yes | yes, against `JobState::setups` | "profile mill-3x-v1 version 1.0.0 is already declared for mill-1 with other values; give a new profile version" |
| The digest is the hash of the spec | yes | yes | "its digest is not the hash of its specification" |
| The shop machine is declared, and `machine_record` is its record in force | yes | yes, against `JobEnv::machine_profiles` | "it names a record of mill-1 that is no longer current" |
| The template and version are the hub's, and every value it fixes is in the spec | yes | yes | "the X axis of template vmc-3-axis-iso version 1 moves the table in direction (-1, 0, 0); this setup says otherwise" |
| The profile reads as `harness_kinematics::MachineProfile` and validates (`MachineProfile::validate`) | yes | no: the engine crate's rules may change, and replay must not depend on them | the kinematics error, worded for the field |
| The hub's own structural check of the stored profile JSON: three linear axes named X, Y and Z in that order, every value the template fixes, travel finite and increasing, the margin from 0 to less than half the range, a rate on every axis, positive and finite, an acceleration positive and finite or `null`, the gauge line point finite | yes | yes | worded for the field |
| Compile's own rules: identifiers, spindle limits, decimals | yes | yes | as in compile, worded for the field |
| The nose outline: 2 or more points, the first at 0, heights never falling, the last above 0, radius not negative | yes | yes | "the spindle nose outline must start at height 0, the gauge line" and so on |
| The hub's ranges (the limits above that are not compile's) and the note's length | yes | no: in `check_limits`, so a later change to a range does not stop old records replaying | worded for the field |
| Each axis span fits the shop machine's travel | yes | no: replay has no artifact bytes | "Y spans 400 mm, longer than mill-1's Y travel of 300 mm" |

The hub's structural check is its own copy, in `setup.rs`, of the parts of `MachineProfile::validate` a 3-axis template setup can break. Test 7 holds it to `validate`: every case the copy refuses, `validate` refuses too, so a setup that replays was also valid when written.

No named person is needed: setups follow stock, fixtures and tool capacity ([decision 14](#decisions-for-mario-1)). A setup qualifies nothing. A new profile digest needs its own four qualification steps, as any new profile does. The qualification key holds digests of the controller settings and of the nose outline, so a second setup with another nose or other settings starts its own steps. The rule on the same profile id and version keeps one name to one set of values, because the gate's words name a profile by those two. It cannot see job versions imported into other tenants: in the editor, a declared setup whose profile id and version an imported version of the same machine uses with other values gets a note (see below).

`harness-core` cannot call `JobManifest::compile` (`harness-cam` depends on `harness-core`), and replay has no `ManifestCheck`. So the hub keeps its own copy of compile's rules on identifiers, spindle limits and decimals. A test in `crates/harness-cli/tests`, which sees both crates, holds the copy to compile (see the tests below). No `.rs` file in `harness-cam`, `harness-cutting` or `harness-kinematics` changes, so the engine revision stays at 6.

#### How the editor offers setups

- The machine section's setup choices, for the chosen shop machine, are first the shop's declared setups, then those of imported job versions as today. A declared setup's choice value is `shop:<setup id>`, which no digest can equal. Its title is the setup's `title`, and its detail is "Declared by mario on 2026-12-15", plus "Declared against an earlier record of mill-1" when it is not current. An imported setup keeps its digest as its value.
- An imported setup that means the same as a declared one is not listed again, unless the draft already names it: then it stays offered, its detail ending "the same as declared setup mill-1-setup-1", so declaring the twin from the editor does not turn a choice made earlier into a problem. "Means the same" compares only the six things `setup_of` takes from a job file: the profile id, the profile version, the profile, the spindle limits, the dialect without its work coordinate, and the nose outline. It does not compare the declared spec's `template`, `template_version` or `note`. The six are compared as raw JSON, with no typed round trip: the existing `setup_of` value with every number read as a float (the editor's `numbers_as_floats`), against the declared spec's six parts read the same way. So 150 and 150.0 are the same, but a stored profile with no `pole_cone_deg` key differs from a declared one with `"pole_cone_deg": null`. This is the same test the editor's "nothing has changed" check uses (`meaning`), so a new version composed from a declared setup that means the same as the stored one still reads "nothing has changed" when nothing else changed, and keeps its manifest digest.
- A declared setup is composed into the job file from the same JSON keys `setup_of` gives an imported one: the spec's profile, limits and dialect, with the job's work coordinate added, and the nose outline on the wrapper. `compose` does not change.
- A declared setup whose axis span is longer than the shop machine's travel as declared now is a problem on the setup field, so the job is not ready. It uses the sentence of the gate's travel check (`travel_check` in `crates/harness-core/src/job/release_gate.rs`), for example "axis Y of profile mill-3x-v1 spans 300 mm, longer than the machine's Y travel of 200 mm". The problem is for declared setups only. An imported setup is left as today: import accepted it, and the gate checks its travel after a run. So no existing editor test changes, although their shop's mill-1 (300 by 200 by 150 mm in `common::shop()`) is shorter than the sample profile's spans (X 300, Y 300, Z 240 mm).
- A declared setup whose profile id and version an imported version of the same machine uses with other values is compared by the qualification key the engine gives each. The hub puts the declared setup's six parts into the stored version's manifest, keeping its work coordinate, and asks the engine for the profile identity of both (`CamEngine::profile`, the digest compile gives), so no copy of the digest rule is needed.
  - The keys differ (another profile, other spindle limits, any other controller setting but the work coordinate, or another spindle nose outline): a note on the setup field, "Version 1 of job job-face-plate-01 uses profile mill-3x-v1 version 1.0.0 with other values. Their qualification steps are counted apart, but the gate and the qualification words name both the same."
  - The keys are the same, as when the two differ only in a missing `pole_cone_deg` or `max_accel` key against `null`: nothing is said.
- A new version filled from a stored version (`draft_from`) chooses the declared setup that means the same as the version's setup, by the test above, when there is one, and says so in a note: "The setup of version 1 is the same as declared setup mill-1-setup-1, so that one is chosen." Otherwise it chooses the imported setup as today, and the imported setup stays offered.
- The setup field carries an `action` from the hub: `{"kind": "declare_setup", "title": "Declare setup…", "machine": "mill-1"}`. The app opens the setup sheet on top of the editor with that machine in its draft ([decision 22](#decisions-for-mario-1)). When the declare is recorded the log moves, and the editor asks the hub again, as it already does, so the new setup is offered with the draft kept.
- With no setup to offer, the problem on the setup field reads: "No machine setup is declared for mill-1, and no job version imported for it declares one. Declare one with Declare setup… under this field." The section's note reads: "The machine profile, spindle limits, controller and spindle nose are not typed here. The hub offers the setups declared for the chosen shop machine, and those of job versions already imported."

#### Stock and fixtures from the editor

A job can be made from an empty shop only if its stock and fixtures can be declared without a job. So the editor's Stock record field and each fixture's Fixture record field carry an `action` too: `{"kind": "declare_stock", "title": "Declare stock…"}` and `{"kind": "declare_fixture", "title": "Declare fixture…"}`. The app opens the existing `DeclareStockSheet` or `DeclareFixtureSheet` on top of the editor, with an id field the person types (from the Gate tab the id stays fixed, as today). The sheets send `job.declare_stock` and `job.declare_fixture` with the same checks. The problems on those fields with nothing to offer name the action: "No stock record is declared in the shop. Declare one with Declare stock… under this field." This is part of Step S.

#### The Mac screens

- **Where a setup is declared and seen: the Tools page, Machines tab** ([decision 15](#decisions-for-mario-1)). Each machine's panel, which today shows its tool capacity and stations, gains a "Machine setups" block below them. It has one row per declared setup of that machine, with the hub's title, who declared it and when, and a "Not current" pill when `current` is false. A disclosure opens the hub's facts as key and value rows. The panel's header gains "Declare setup…" beside "Declare tool capacity…", and each row has "Declare from this…" (`--from`). Opened from a machine's panel, the sheet's draft has that machine set. With no setup, the block says, in the hub's words from the read, that a job for this machine needs one. The page's Machines tile caption adds the number of setups. The Tools page reads `job.shop_records` as the shop, as the Gate tab's stock sheet already does (`jobShopRecordsAnswer`).
- **The declare sheet** uses the Tools sheets' frame (`ToolSheetFrame`). Its fields come from the job editor's field, row and problem views. Step S moves them from `macos/App/JobEditor.swift` into a shared `macos/App/HubForm.swift`, so the editor and this sheet draw the same way. It asks the hub again 0.35 s after each change, as the editor does. "Declare" carries the hub's `record_title` and is on only for the draft the hub last answered ready. A refusal stays in the sheet word for word. A field with a `fill` shows its value (a pop-up shows the hub's `fill.title` as its empty choice) and, under it, `fill.from` in the caption style. In a row of fields, such as an axis's five, the labels wrap and the inputs line up, so a unit or the optional mark is not cut off.
- **The job editor** shows the new choices in its existing setup field. A field with an `action` shows a button with the hub's title under it (Declare setup…, Declare stock…, Declare fixture…, and in Step C Record cutting data… and Declare force data…). The button opens the matching sheet on top of the editor; the editor and its draft stay as they are under it.
- The Shop page does not change. Its Revise confirmation does not say which setups a new record of the machine makes not current (see [limits](#limits-1)).

### Part 2: cutting numbers from the tool library

#### The lookup

For each operation, the hub looks up cutting data when the draft names all of these:

- the operation's tool, an assembly of the Tools section, whose record gives the cutter id (`AssemblySpec::cutter`);
- the stock record, whose `StockSpec::material` is the material;
- the shop machine.

It calls `ToolingState::cutting_data_for(cutter, Some(material), Some(machine))` on the shop's tool library. That gives the entries for this machine or for any machine, newest first. The hub orders them as the person would trust them: measured before simulated before declared, then data stated for this machine before data for any machine, then newest first ([decision 16](#decisions-for-mario-1)). It never averages entries and never mixes numbers from two entries.

An entry is named by the canonical digest of its `CuttingDataRecord` (its specification, who recorded it and when), which no later record changes.

#### The fields

Each operation gains one field, before the cutting numbers:

```json
{"key": "cutting_data", "label": "Cutting data", "kind": "choice", "required": false,
 "choices": [
   {"value": "<entry digest>", "title": "Measured: 10000 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm",
    "detail": "em10 in 6061-T6 on mill-1 · Trial T-12 on the plate fixture · recorded 2026-12-10 by mario"},
   {"value": "none", "title": "None: type the numbers"}],
 "fill": {"value": "<entry digest>",
          "from": "The hub's first choice: measured data before simulated before declared, data for this machine before data for any machine, the newest first"}}
```

A blank `cutting_data` means the hub's first choice. A chosen entry means that entry. `none` means no lookup. When nothing is found, the only choice is `none`, and the field's `help` says why, for example "The tool library has no cutting data for cutter em10 in 6061-T6 on mill-1 or on any machine. It has data for em10 in 7075-T6. Record it with Record cutting data… under this field." The field's `action` is `{"kind": "record_cutting_data", "title": "Record cutting data…", "cutter": "em10", "material": "6061-T6", "machine": "mill-1"}`: the app opens the Library tab's cutting data sheet on top of the editor with those three set, and the editor asks the hub again when it is recorded. When the tool, the stock or the machine is not chosen yet, the help says which: "Choose the tool, the stock and the shop machine first: cutting data is looked up by cutter, material and machine."

From the entry in force, each of these fields gets a `fill` when the entry has the number and the operation's strategy has the field:

| Field (key) | From the entry | Strategies |
|---|---|---|
| Spindle speed (`spindle_rpm`) | `spindle_rpm` | all four |
| Feed (`feed`) | `feed_mm_min` | all four |
| Plunge feed (`plunge_feed`) | `plunge_mm_min` | all four |
| Step-down (`max_stepdown`) | `stepdown_mm`, when recorded | face, pocket, contour |
| Step-over (`stepover`) | `stepover_mm`, when recorded | face, pocket, contour |
| Cutting data from (`source`) | the entry's truth, as in the next paragraph | all four |

`fill.from` names the entry in words, for example "Tool library: measured, em10 in 6061-T6 on mill-1, Trial T-12 on the plate fixture, recorded 2026-12-10 by mario". The truth becomes the job file's `source` like this ([decision 17](#decisions-for-mario-1)):

- measured on this machine becomes `measured_trial`;
- measured for any machine (no `machine` on the entry) becomes `inferred`, and `fill.from` says so: "Tool library: measured, but not on mill-1, so it is given as inferred";
- simulated becomes `inferred`;
- declared becomes `inferred`. `DataTruth::Declared` is "stated by a person or a maker's catalogue" (`crates/harness-core/src/tooling/cutting.rs`), and the job's `source` is printed on the shop-floor setup sheet ("Maker data" in `crates/harness-cam/src/sheet.rs`), so a person's own figure must not reach the operator as a maker's.

The `source` field's three choices each carry a hub `detail`: Maker's data, "from the maker's catalogue or table for this cutter"; Measured trial, "cut and checked on this machine"; Inferred, "your own or a worked figure, not a trial on this machine or the maker's table".

#### Typing over, and what happens when the tool, material or machine changes

The draft holds only what the person typed. The hub works out the filled values on every read; it never writes them into the draft ([decision 18](#decisions-for-mario-1)). So:

- **A blank field follows the lookup.** If the person changes the tool, the stock (and so the material) or the machine, every blank field takes the new entry's number on the next answer, or loses its fill when nothing is found, which leaves a required field blank: a problem, "Enter the spindle speed." `compose` uses the typed value, or else the fill.
- **A typed value stays.** If it is a different number from the fill (compared as numbers, so 10000 and 10000.0 are the same), the field's `fill` carries `typed_over`, for example "You typed 9000; the tool library gives 10000." It also carries `use`, the words of a button that clears the typed text: "Use 10000". This is a note, not a problem: a person may run slower than the library.
- **Numbers typed for another cutter are a problem.** A typed number stays, but it was typed for one cutter. When the operation's cutter is no longer that one, every typed cutting number (spindle speed, feed, plunge feed, step-down, step-over) is a problem on its field: "This number was typed for cutter em10; the tool is now em6. Type it again or clear it to use the tool library." A `typed_over` note is given only for numbers typed for the cutter in place now. The hub knows which cutter the numbers were typed for in two ways:
  - In a new version, from `from`: the hub reads the stored version again on every answer and compares each operation's cutter with the cutter of the stored operation of the same id. The draft format does not change.
  - Otherwise, from a stamp per number, a value in the operation's `values`. The hub sends with every operation, with or without a cutter, `stamp: {"from": "tool", "none": "(none)", "keys": {"spindle_rpm": "spindle_rpm_typed_for", "feed": "feed_typed_for", "plunge_feed": "plunge_feed_typed_for", "max_stepdown": "max_stepdown_typed_for", "stepover": "stepover_typed_for"}}`. When the person types into one of those fields, or clears it, the app writes the operation's `tool` as the draft holds it at that moment (the assembly) under that field's key, or `none` when no tool is chosen; it copies and decides nothing. The hub reads each number on its own: its stamp's assembly gives its cutter. So typing one number again for the new cutter clears the problem on that number only, a number typed just after the tool changed is stamped with the new tool before the hub answers, and a number typed before any tool was chosen is a problem once one is: "This number was typed before a tool was chosen; the tool is now em10. Type it again or clear it to use the tool library." ([decision 25](#decisions-for-mario-1)). A stamp that names an assembly the library does not hold is a problem too. A number with no stamp was typed for the cutter in place now (or, in a new version, for the stored operation's cutter), so a draft written before this rule reads as today.
- **One source for the numbers.** If any of spindle speed, feed or plunge feed is typed over, `source` loses its fill, so the field shows empty beside its problem when it is blank: "You typed over the tool library's numbers, so choose where these numbers come from." A typed `source` always wins.
- **An entry chosen by hand that no longer fits** (the tool, material or machine changed) is a problem on `cutting_data`: "The cutting data chosen is for cutter em6 in 6061-T6 on any machine, not for this operation's cutter em10. Choose again, or leave it blank for the hub's first choice." The hub does not choose for the person, because they chose.
- **Recording composes what the hub reads at that moment.** The editor already needs an answer for the log as it is before Record (`JobEditorCheck`). So cutting data recorded while the editor is open, through Record cutting data… on top of it or by `lsh`, changes the answer before it can be recorded.
- **A new version** filled from a stored version types every number, as today, so nothing follows the library. Each number the library now gives differently shows its `typed_over` note. If the person then changes an operation's tool, the numbers of that operation are a problem, as above.
- **Drafts with every value typed** read exactly as today. The tests that need a problem on a blank spindle speed use a shop with no cutting data, as they do now.

#### The material in the cutting data sheet

The lookup and the gate compare the material as text, and today the person types it three times: on the shop machine, on the stock record and in the Library tab's cutting data sheet, where it is free text (`ToolFormSheets.swift`). So in Step C the cutting data sheet's Material field becomes a choice the hub sends: the materials of the shop's stock records, then the shop machines' materials, each once, and "Other…", which shows a text field. The choices are sent in the tools overview's `forms` meta (from `form_facts` in `crates/harness-core/src/tooling.rs`), which gains `materials`, read from the same tenant's stock records and machines, so the app adds no words of its own. A test checks that the choices come from the stock records and the machines. With the sheet opened from the editor, the material is already set to the stock's material.

#### Cutting force data of a material

The hub has no record of a material's cutting force coefficients (kc1.1, mc, the radial ratio, the edge force), so "what the hub has" needs a new shop record ([decision 19](#decisions-for-mario-1)). The design adds `JobEvent::MaterialForcesDeclared {forces, digest, spec}` in the shop's `JobState`:

```json
{"kind": "material_forces_declared", "forces": "al6061-t6-maker", "digest": "…",
 "spec": {"material": "6061-T6", "source": "maker_data",
          "reference": "Where the numbers come from, in words",
          "kc1_1_n_mm2": 750.0, "kienzle_mc": 0.23, "radial_to_tangential_ratio": 0.35,
          "edge_force_n_per_mm": 5.0}}
```

- **Id.** `forces` is a new id type, `MaterialForcesId`, with the same rules as a stock id.
- **Declaring.** It is declared through `job.material_form` (`lsh job material-form [<draft file>] [--declare]`) and then `job.declare_material_forces`, with the same flow as a setup. It is staff only, in the shop tenant, and needs no named person.
- **The form's fields:**
  - Id.
  - Material: a choice of the materials of the shop's stock records, because the gate compares the name with the stock's material as text. With no stock record, this is a problem: "Declare a stock record of the material first, with Declare stock… under this field." The field carries the `declare_stock` action, which opens the stock sheet on top of this one.
  - Source: maker's data, measured trial or inferred.
  - Reference: a statement.
  - kc1.1: N/mm², more than 0, at most 10 000.
  - mc: 0 to less than 1, as compile.
  - Radial ratio: 0 to 10.
  - Edge force: N/mm, optional, 0 to 1000.
- **Defaults and limits.** Nothing has a default. Compile's own limits (kc1.1 more than 0, mc from 0 to less than 1, ratio and edge force not negative) are checked on write and on replay. The hub's ranges are checked on write only.
- **Where it is seen.** `job.shop_records` lists the records under `material_forces`.
- **In the Mac app.** A "Material force data" panel on the Tools page, Library tab, below the cutting data. Its "Declare force data…" opens the same kind of sheet as a setup. The editor's "Cutting data of the material" field carries a `declare_material_forces` action that opens the same sheet on top of the editor, with the stock's material set.
- **In the editor.** The stock section's "Cutting data of the material" offers "Not declared: cutting forces, power and torque are not checked", then the declared records whose material is the chosen stock's material (value `shop:<id>`), then the imported ones whose name is the stock's material, without the imported ones that mean the same as a declared one unless the draft already names one, which then stays offered, its detail ending "the same as declared force data al6061-maker". Both are named by their meaning (numbers read as floats). A choice whose name is not the stock's material is a problem on the field: "Its name, 7075-T6, is not the stock record's material, 6061-T6; the release gate compares them." The field has no fill: whether the force checks run is the person's choice ([decision 20](#decisions-for-mario-1)).

### Part 3: opening the app at a page

#### The launch option

Three new keys, read once when the app starts, as `-dataRoot` and `-interfaceTheme` are, from `UserDefaults.standard`, so a launch argument sets them for that launch. The app never writes them. Given none of them, the app does exactly what it does today.

| Argument | Values |
|---|---|
| `-openRoute <route>` | `overview`, `parts`, `part/<part id>`, `products`, `product/<product id>`, `quotes`, `shop`, `tools`, `tool/<assembly id>`, `jobs`, `job/<job id>`, `research`, `activity`: every `Route` |
| `-openTab <tab>` | On `job/<id>`: `declaration`, `run`, `tools`, `gate`, `sheet`, `history`. On `tools`: `tools`, `machines`, `library`, `check`. On `product/<id>`: `bom`, `cost`, `sourcing`, `build`, `requirements` |
| `-openSheet <sheet>` | `new-job` (on `jobs` or `job/<id>`): the job editor on an empty draft. `new-version` (on `job/<id>`): the editor filled from the version the page shows, the latest. `declare-setup/<machine>` (on `tools`; opens the Machines tab): the setup sheet for that machine. `declare-material-forces` (on `tools`; opens the Library tab): the force data sheet. `declare-approvers` (on `job/<id>`; opens the Gate tab): the sourcing policy's form, to name approvers |

For example: `-openRoute job/job-face-plate-01 -openTab gate`, or `-openRoute jobs -openSheet new-job`.

How it works:

- **Parsing.** `LaunchTarget.parse(route:tab:sheet:)` in `macos/HarnessModels.swift` turns the three texts into a target (page, id, tab, sheet) and a list of problems, so the smoke test can test it. It returns no target when all three are absent.
- **Reading.** `WorkspaceStore.start()` reads the keys once and keeps the target. After the first refresh it sets `route`. The page that opens takes its tab and sheet from the store once, on appear (`store.takeLaunchTab(for:)` and `takeLaunchSheet(for:)`), and the store forgets them. So going to another page and back does not open them again, and Settings changes do not either.
- **A value that does not fit** (an unknown page, a tab the page does not have, a sheet on the wrong page) is left out. The app opens as far as the rest allows: an unknown route opens the default page. Each problem is one line on standard error, starting "Lightspeed Harness launch option:". These lines are for agents and the run skill, not the person. The app shows no window or banner for them, and they are the only words the app writes itself in this design ([decision 21](#decisions-for-mario-1)).
- **A record that does not exist** (`job/no-such-job`) opens its page, which shows the hub's refusal as any page does.

#### The run skill

`.claude/skills/run-lightspeed-harness/driver.py`:

- **Launch.** `launch [light|dark] [theme] [--open <route>] [--tab <tab>] [--sheet <sheet>]` passes the three arguments. It starts the copy with `open --stderr target/run-skill/app-stderr.log` and prints any "launch option" line after the window appears. Example: `launch light studio --open job/job-face-plate-01 --tab gate`.
- **Seed.** `seed` also declares, as the shop and through `lsh` only:
  - stock `stock-al6061-40x30x12` from `job-shop-records.json`;
  - setup `mill-1-setup-1` with the sample job's values, through a setup draft and `lsh job setup-form <draft> --declare`;
  - measured cutting data for `em10` in 6061-T6 on `mill-1` with the sample's numbers, through `lsh tooling record-cutting-data`;
  - force data `al6061-t6-maker` with the sample's numbers, through `lsh job material-form <draft> --declare`.

  Step C is built, so `lsh job material-form` exists for the seed.
- **SKILL.md** gets the new `launch` options and seed records, and drops the "No clicks" gotcha's advice to write a scratch hook. It lists only commands that were run. The gotcha about the Tools page goes once it is fixed.

#### The Tools page width

Today the Tools page is wider than the default window (1440 by 900), so its screenshot is cut off at both edges (SKILL.md, Gotchas). Reading the code does not show which view is too wide: the fixed column widths of the tool list add up to less than the room there is. Step O finds the widest view by measurement and fixes it in place, without fixed widths that add up past the room. It then checks that every Tools tab shows both edges at 1440 by 900 and at the smallest window, 1080 by 680, in Studio light and dark.

### Tests

Each refusal has a test that fails without its rule. Rust tests run the real `lsh` where the editor's tests do.

**Step S**, in a new `crates/harness-cli/tests/job_setup.rs` and in `crates/harness-core/tests/job.rs`. The sample profile spans X 300, Y 300 and Z 240 mm, longer than mill-1 in `common::shop()` and `shop_floor_in` (300 by 200 by 150 mm). So every Step S test that declares the sample's values declares mill-1 with `shop_with_travel(&lsh, [400, 300, 300])`, as the gate test in `crates/harness-cli/tests/job.rs` does, or the same travel in `crates/harness-core/tests/job.rs`. The tests of a span that is too long use `shop()`. The existing tests keep their shop.

1. The empty form: every section, field, unit, help, choice and default from the hub. Its words, and the template's fixed values as facts. Staff only, writes nothing, needs no engine.
2. A setup declared with the sample job file's typed values gives a `spec` equal to the sample's machine fields key for key, with numbers read as floats.
3. **The key holds end to end.**
   - Import the sample job file, run it, and record the four qualification steps on its result.
   - Declare that setup, make a job from nothing in the editor with it (`shop:mill-1-setup-1`), record it through `job.import`, and run it clean.
   - Its gate shows the same qualification key (profile id, version, digest, dialect id and post version) and counts the same four steps, with none recorded again.
4. A draft with each field blank, mistyped and one past each limit: one problem on that field, and nothing declared by `--declare`.
5. Each refusal of `job.declare_setup`:
   - a workspace that is not the shop;
   - no shop set;
   - not staff;
   - a machine not declared;
   - an id already declared;
   - the same machine, profile id and version as a declared setup, with another nose outline, and again with other decimals;
   - an unknown template;
   - a value the template fixes, changed;
   - a profile the kinematics refuse;
   - a nose outline not starting at 0;
   - an axis span longer than the machine's travel.
6. Replay: a log with a declared setup replays. A log edited by hand fails to replay, once for each of these: a wrong digest, a changed fixed value, a duplicate id, the same profile id and version with other values, a machine never declared, a machine record not in force (through `job_env()`, which replay's check uses), decreasing travel, a missing rate, and decimals outside compile's range.
7. The hub's copies agree with the engine. A setup at every limit of decimals, spindle limits and identifiers composes a manifest that `JobManifest::compile` accepts. One past each limit is a problem in the form, and `compile` refuses that manifest too. For every template, a declared setup's `SetupDialect` with the job's work coordinate parses as harness-cam's `ControllerDialect` and its `SetupSpindleLimits` as `SpindleLimits`. Every profile the hub's structural check refuses, `MachineProfile::validate` refuses too.
8. The editor:
   - offers a declared setup only for its machine;
   - does not list an imported setup that means the same twice;
   - makes a draft from a stored version choose the declared setup that means the same, with the note;
   - places a declared setup longer than the machine's travel as a problem on the setup field, in the travel check's sentence, and places none on an imported setup;
   - a stored version with no `pole_cone_deg` key and a declared setup with `"pole_cone_deg": null`: both are offered, `draft_from` keeps the imported one, and "New version" with nothing changed still reports "nothing has changed";
   - a declared setup whose profile id and version an imported version uses with other values gets the note;
   - the setup, stock and fixture fields carry their actions;
   - gives the new wording when there is no setup, no stock record or no fixture record.
9. `job.shop_records` lists the setup with its facts. The setup becomes "Not current" after the machine is declared again, and the editor still offers it.
10. Smoke test against the packaged `lsh`. Its mill-1 (`prepareJobShop` in `macos/HarnessSmokeTest.swift`) moves from 300 by 200 by 150 to 400 by 300 by 300 mm, so the sample's values can be declared:
    - the setup answer read by the shared model, with `fill`, field `facts` and `action`;
    - the empty form;
    - a refused declare that writes nothing;
    - the sample's values declared;
    - the same id refused word for word;
    - a job made in the editor from an empty shop: the setup, the stock and the fixtures declared through the same calls the sheets opened from the editor make, then the job recorded and run clean.

**Step C**, built in a new `crates/harness-cli/tests/job_cutting.rs` and in `crates/harness-core/tests/job.rs` (see [built so far](#built-so-far)):

1. Measured cutting data for em10 in 6061-T6 on mill-1 fills spindle speed, feed, plunge, step-down, step-over and the source (`measured_trial`), each with its words. The composed job file uses them.
2. The order: measured before simulated before declared, this machine before any machine, newest first. No numbers are mixed from two entries. Data for any machine recorded after data for this machine still comes after it, so the machine rule, not newest first, decides.
3. A typed value stays when the stock or the machine changes. Its `typed_over` note appears when the library differs and not when the numbers only differ in spelling. A typed-over number with a blank source is a problem on the source, and the source has no fill. When the cutter changes, numbers typed for the old one are problems: in a new version (from `from`) and in a new job with each number's stamp set, each number on its own, so typing one again leaves the others' problems. A number typed before a tool was chosen is a problem once one is. A number with no stamp reads as today.
4. Changing the tool, the stock or the machine moves every blank field to the new entry. With nothing found, the help says why, and the blank required fields are problems.
5. An entry chosen by hand that no longer fits is a problem on `cutting_data`. `none` turns the lookup off.
6. An entry without step-down or step-over fills only what it has. A drill gets no step fields.
7. Each truth maps to its source as the decision says: measured on this machine to `measured_trial`; measured for any machine to `inferred`, with `fill.from` saying so; simulated and declared to `inferred`. Each source choice has its `detail`.
8. Material force data:
   - the form and each refusal (shop, staff, id, digest, mc of 1, a material with no stock record);
   - replay of a log edited by hand;
   - the editor offers only records of the stock's material, without the imported ones that mean the same;
   - a name that is not the stock's material is a problem;
   - a job with declared force data compiles, runs, and passes the gate's "Cutting material" condition.
9. The cutting data sheet's material choices come from the stock records and the machines, with "Other…".
10. Every existing editor test passes unchanged.
11. Smoke test: a draft whose numbers come from the library, read and recorded against the packaged `lsh`. The model rules for `fill`, `typed_over`, `use` and `stamp`.

**Step O:**

1. `launchTargetRules` in the smoke test checks the following:
   - every route, tab and sheet value;
   - nothing given gives no target;
   - a tab or sheet on the wrong page is left out with its problem;
   - an unknown route gives the default page.
2. `driver.py launch` with each option, run by hand. The screenshots below are taken with it.
3. Screenshots in Studio light and dark, under `target/run-skill/screenshots/`, not committed:
   - each Tools tab at both window sizes;
   - the Machines tab with a setup;
   - the declare setup sheet, empty and ready;
   - the setup and stock sheets open on top of the job editor;
   - the Library tab with force data;
   - the job editor's machine section with a declared setup;
   - an operation with filled numbers and one typed over;
   - a job's Gate tab opened by `--open job/job-face-plate-01 --tab gate`.

### Limits

- A setup is 3-axis only, from the one template. 4 and 5 axis setups and typing a kinematic chain by hand are out of scope.
- A setup is never edited: a change is a new setup under a new id. Its profile digest then changes when a number of the profile or spindle limits changes, and that profile needs its own qualification steps.
- Two declared setups of one machine cannot share a profile id and version with other values. An imported job version can share them with a declared setup, and two imported versions with each other. Their qualification steps are counted apart, because the key also holds digests of the controller settings and the spindle nose outline; the editor notes the shared name for a declared setup only.
- The dialect id names the controller dialect, not the work coordinate. The post writes it into every program header, so a G57 job's program reads `iso-rs274-g54`.
- The hub's ranges for a plausible machine (travel within 10 m, rates, accelerations, power and torque) are not facts about any machine. They catch typing mistakes only.
- The travel check against the shop machine runs when a setup is declared and when a job is drafted from a declared setup, not on replay, because replay cannot read the machine's record. A job drafted from an imported setup gets no travel problem in the editor; the gate checks it after a run, as today.
- Replay checks the stored profile with the hub's own structural rules, not with `MachineProfile::validate`. A test keeps the two in step for the template's setups.
- The Shop page's Revise confirmation does not say which setups a new record of the machine makes not current. The setups block on the Tools page shows it after the fact.
- Closing the job editor still drops its draft ([decision 7](#decisions-for-mario)). The sheets the editor opens on top of itself keep the draft; going to another page asks first, then drops it.
- The hub holds its own copy of compile's rules on identifiers, spindle limits and decimals. A test keeps the copy equal to compile; it is not shared code.
- Cutting data and force data are matched to the stock's material as text, as the tool library and the gate already match it: "6061-T6" and "6061 T6" are different materials. The cutting data sheet's material choice makes a mismatch less likely; "Other…" still allows one.
- One cutting data entry gives one source for spindle speed, feed and plunge. Step-down and step-over have no source in the job file, so a typed step-over does not change the source.
- A stamp names the assembly, and the hub compares cutters, so moving numbers to another assembly of the same cutter is not a problem. A number typed before a tool was chosen must be typed again (or cleared) once one is.
- The launch option is read only at start, and its problems are written only to standard error.

### Decisions for Mario

None of these is final until Mario approves it. The numbers continue from [the decisions above](#decisions-for-mario).

8. **The job file does not name the setup.** Default: a job made from a declared setup is the same `lightspeed-job-1` file as one made from an imported setup, so import, run, gate and key are unchanged. A job file cannot say which declared setup it came from; the machine fields say what it is.
9. **Which templates ship.** Default: one, the 3-axis vertical mill with an ISO controller, matching the sample job. It fits a gantry router too, because the hub uses only each linear axis's motion of the tool relative to the work. Its dialect id is `iso-rs274-g54`, so a setup's key matches the sample's. A later template version may use a dialect id without the work coordinate, at the cost of a new qualification key for every setup declared from it.
10. **Who names the profile.** Default: the person types the profile id and version, because they are part of the qualification key and must match the machine's documents. The hub fills `<machine>-3x` and the next free version, and the person may type over them. Other option: the hub derives them from the setup id with no typing.
11. **Defaults.** Default: only the margins (0) and the decimals (4, 1 and 0) have defaults, and the three identifiers have fills. Everything else that depends on the machine is blank and required, except acceleration, which is optional because the engine needs only the rate. Other option: acceleration required, read from the controller's acceleration setting.
12. **The hub's ranges.** Default: the ranges in the template table above. Any of them can change without breaking old records, because replay does not check them.
13. **A shop machine declared again.** Default: its setups stay offered and are marked "Not current" in the reads, and the editor checks their travel against the machine as declared now. Other option: make them stale, as tool capacity is, so each must be declared again.
14. **Who may declare a setup or force data.** Default: staff in the shop tenant, like stock, fixtures and tool capacity, with no named person. Other option: only a named approver, because a setup sets the spindle limits the gate checks.
15. **Where setups are declared.** Default: the Tools page, Machines tab, beside tool capacity. Other option: the Shop page's machine cards.
16. **Which cutting data comes first.** Default: measured, then simulated, then declared; this machine before any machine; newest first.
17. **Truth to source.** Default: measured on this machine becomes measured trial; measured for any machine, simulated and declared become inferred. Declared data may be a person's own figure, and the setup sheet prints the source for the operator. Other option: declared becomes maker's data, which would print a person's figure as "Maker data".
18. **Filled, not copied.** Default: the hub works out filled values on every read and the draft holds only what was typed, so blank fields follow a change of tool, material or machine and typed ones stay. Other option: copy the numbers into the draft once, which would make them stale silently.
19. **Material force data as a new shop record.** Default: build it in Step C, because the hub has nothing else to offer. Other option: keep offering only what imported versions carried, which leaves the first job on a material without force checks unless it is imported.
20. **No default for the material's force data.** Default: the person chooses it or "Not declared", because that choice decides whether the force, power and torque checks run.
21. **The launch option's own words.** Default: problems with the launch option go to standard error only, in the app's words, because they are for agents and never reach a person.
22. **Declaring from inside the editor.** Default: the setup, stock, fixture, cutting data and force data sheets open on top of the job editor from the field that needs them, and the editor asks the hub again when the log moves, so the draft is kept. This is also how stock and fixtures are declared without a job. Other option: keep the editor's draft in the store across Cancel and page changes until Record or an explicit Discard, and declare stock and fixtures from a panel on the Tools or Shop page.
23. **The order of the steps.** Default: S, then C, then O, as the task set them. Until O is built, the screens of S and C are looked at in Step O's screenshots, not as each step ends. Other option: build O first, so each step's screens can be opened with `-openRoute` and `-openSheet` as it is built.
24. **A declared setup that shares an imported version's profile id and version with another nose or other controller settings.** It was a problem on the setup field, because the steps recorded for the imported version would have counted for it. Since 2026-12-22 the qualification key holds both, so the steps are counted apart. Default: a note that the gate's words name both the same. Other option: keep it a problem until the setup is declared again under a new profile version.
25. **A number typed before the operation's tool is chosen.** Default: once a tool is chosen, it is a problem until it is typed again or cleared, because the hub cannot tell which tool the person meant it for. Other option: the app stamps it with the first tool chosen, which needs a rule in the app about when to rewrite a stamp.
26. **The draft check plans the toolpaths.** Default: after compile, `lsh`'s checker (`crates/harness-cli/src/job_check.rs`) plans the draft with `harness_cam::plan_job` when the engine's own move bound, worked out from the declarations before anything is planned, is at most 20000 moves (the toolpath read's bound), so a move outside the machine's travel is a problem on its operation before the job is recorded. Larger drafts are compiled only, and the ready line says travel and collisions are checked when the job runs. A draft whose passes lie so close together that finding the metal between them would take more than about a second has its moves planned, so its travel is checked, and the ready line says the same. Other option: compile only and say so in the ready line.
27. **A new job starts with the obvious values.** Default: `lsh job draft` with no file starts from `Draft::new_job` (`NEW_JOB_VALUES` in `crates/harness-core/src/job/editor.rs`): work-offset origin 0, 0, 0, X direction 1, 0, 0, Z direction 0, 0, 1, and stock corner 0, 0, 0, each typed over freely. Sizes, heights, grid divisions and envelopes are left blank. A new version starts from its stored version, never from these. Other option: fills shown beside empty fields, as cutting numbers are.

### Build order

Exactly three steps, in this order ([decision 23](#decisions-for-mario-1)). Each ends with the checks in `AGENTS.md`, and the steps that touch `macos/` or the CLI also run the Python tests, `scripts/build_mac_app.sh` and `scripts/test_mac_app.sh`.

| Step | What | State |
|---|---|---|
| S | Setups. Rust first: `SetupId`, `JobEvent::MachineSetupDeclared`, `JobState::setups`, `JobEnv::machine_profiles`, the template, `SetupDialect`, `SetupSpindleLimits` and the checks in `crates/harness-core/src/job/setup.rs`, the `fill`, field `facts` and `action` on a field, `job.setup_form`, `job.declare_setup` and the setups in `job.shop_records`, and the editor offering declared setups with the setup, stock and fixture actions. Then `lsh job setup-form`, `--from` and `--declare`. Then the Rust tests of Step S. Then the Mac screens: the shared form views in `macos/App/HubForm.swift`, the Machines tab's setups block, the declare sheet, the editor's action buttons opening the setup, stock and fixture sheets on top of it (the stock and fixture sheets with an id field), the client calls and models, and the smoke test steps with mill-1 at 400 by 300 by 300 mm | Built on branch `feat/job-machine-setups`; screens looked at in Step O |
| C | Cutting numbers. Rust: the lookup, the `cutting_data` field, fills, `typed_over`, `use` and `stamp` on the operation fields, the numbers typed for another cutter, the source mapping and details, the materials in the tools overview's `forms`, `MaterialForcesId`, `JobEvent::MaterialForcesDeclared`, `job.material_form`, `job.declare_material_forces`, the force data in `job.shop_records` and in the editor's material choice, and `lsh job material-form`. Then the Rust tests of Step C. Then the editor showing fills, `typed_over` and `use` and writing `stamp`, the cutting data sheet's material choice and its opening from the editor, the force data panel and sheet on the Library tab and from the editor, and the smoke test steps | Built on branch `feat/job-machine-setups`; screens looked at in Step O |
| O | Opening at a page. `LaunchTarget` in `macos/HarnessModels.swift` with its smoke test rules, the three keys read at start, and each page taking its tab and sheet once. Then the run skill: `driver.py launch --open --tab --sheet`, the seed's stock, setup, cutting data and force data, and SKILL.md with only commands that were run. Then the Tools page width. Then the screenshots in Studio light and dark | Built on branch `feat/job-machine-setups` |
