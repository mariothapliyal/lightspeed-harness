---
title: "Harness: job editor"
status: "Steps M1 and M2 built on branch feat/job-editor, with a fix pass after review: a job editor in the hub, lsh and the Mac app; design pending Mario's approval"
last_updated_utc: "2026-12-15"
---

# Job editor: spec and plan

The job editor lets a person make a machining job in the Mac app instead of importing a job file written elsewhere. It makes a new job from nothing, or the next version of a job already imported. The person chooses the part and revision, the shop machine and its setup, the stock, the work offset, the fixtures, the library tools per station and the operations with their cutting numbers. The hub shows each problem against its field as they type. Record puts the job into the hub through the existing job import, and through nothing else.

**Status: steps M1 and M2 are built on branch `feat/job-editor`, with a fix pass after review (see [built so far](#built-so-far)); the design is pending Mario's approval.** This page was written on 2026-12-14 from the code on `main` at `385df25` (the merge of PR 97, the release gate screens), read in the worktree for branch `feat/job-editor`. No design decision here is final until Mario approves it. Each [decision below](#decisions-for-mario) has a default that holds until Mario says otherwise.

Mario works only through the Mac app. `lsh` is the engine the app calls and the surface for agents and tests. The app decides nothing: every section, field, choice, unit, limit, default and word of the editor comes from the hub as JSON, and the app sends back only what was typed and chosen, as text.

This page continues [jobs and setup sheets](21-jobs-and-setup-sheets.md), which left a form-based job editor out of its plan. A job made here is a `lightspeed-job-1` file like any other: it is run, gated, exported and printed as that page describes.

## What the person can do in the app

1. On the Jobs page, press **New job…** to open the editor on an empty draft.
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

`from` is there only for a new version. Every value is text. The hub reads every number, choice and toggle (`true`, `false` or blank), and a value it cannot read becomes a problem on its field, never a refusal of the whole read. A key inside `values` that is not a field of the form is ignored, as a value left over from another strategy is.

The whole read is refused for: a format other than `lightspeed-job-draft-1`, a key the draft or an item does not have, a `from` that names no stored version, more than 32 fixtures, more than 64 operations, and a draft file over 8 MiB (`MAX_DRAFT_BYTES`; a draft holds every value as text, so it is larger than the job file it makes). These are problems, not refusals: more than 16 tools, more than 2000 rows in one list, and a composed job file over the 1 MiB a job file may be ("Use fewer holes or operations.").

The hub also sends its words for the editor's own parts: the sheet's title ("New job" or "New version of job X"), the mark of an optional field, the empty choice, the line for an item it has not read yet, and each toggle's on and off values. The app adds no word of its own to the editor except Cancel, which every sheet in the app has.

### What the hub checks, and in what order

1. Each field: present when required, a number or whole number where one is asked for, inside its limits, one of the choices offered.
2. Each section's own rules: a job id the hub accepts, an existing job for the same part, a stock grid under the run's cap of 2,000,000 cells, each fixture record and each tool assembly named once, each station used once.
3. The composed job file, through the same function `job.import` runs (`check_import` in `crates/harness-core/src/job.rs`): the file is parsed, read by the engine, checked against the tenant, the revision and the shop's records, and resolved against the tool library. `check_import` stops at its first problem, and that one problem is placed against the section it names (machine, tools, stock, fixtures, or else job), not against a field. Steps 1 and 2 catch what the person can type wrong first, so this step is a backstop.
4. A job file with the same meaning as a stored version is a problem: "This is the same job file as version N of job X: nothing has changed." The two are compared with every number read as a float, so spacing, key order and the spelling of a number (35 or 35.0) do not count as a change.
5. Compile, as a run's first stage does, when the hub has a manifest checker (`lsh` gives it one). Its first problem is placed against the section, operation or field it names.

Only when all five find nothing is the draft ready.

### Sections and fields

| Section | Fields | Where the choices come from |
|---|---|---|
| Job | Job id, part, revision | The tenant's parts and their revisions |
| Machine and controller | Shop machine, machine setup | The shop's declared machines; setups from job versions already imported for that machine ([decision 1](#decisions-for-mario)) |
| Work offset | Work coordinate (G54 to G59), origin, X and Z directions, home position | Fixed list from the hub |
| Stock and grid | Stock record, lower corner, inner margin, grid divisions, refinement, verification subdivisions, cutting data of the material | The shop's stock records (box stock only); cutting data from imported versions, or none. The boxes are worked in decimals from what was typed: a blank 12.7 tall with its corner at -12 tops out at 0.7, not 0.6999999999999993 |
| Finished part envelope | Protected box, outer box, whether to report leftover stock | Typed |
| Fixtures | Fixture record, frame, lower and upper corner, whether the stock may touch it | The shop's fixture records; frames from the setup |
| Tools | Tool assembly, station, structural sections (rows) | The shop's assembled tools |
| Operations | Id, tool, kind, cutting data source, spindle speed, feed, plunge feed, deflection limit, top, retract and clearance heights, then the kind's own fields | Kinds: face, rectangular pocket, rectangular contour, drill. Tools from the Tools section |

A face operation takes its area, bottom, step-down, step-over and overhang. A pocket or contour takes its corners, bottom, step-down, step-over or radial passes, direction and stock to leave. A drill takes its holes (rows), bottom, retract (rapid or at a feed) and an optional peck depth. Rapid is offered for every tool, and its choice says the rule compile holds it to: only a cutter of one radius with no diameter tolerance. A library tool with a diameter tolerance is refused by compile, and the problem is placed on the retract.

## Decisions for Mario

None of these is final until Mario approves it.

1. **Where a machine setup comes from.** The job file carries a machine profile (axes, limits), spindle limits, a controller dialect and the spindle nose length. The hub has no record of these apart from imported job files. Default (option b): the editor offers the setups of job versions already imported for the chosen shop machine, identified by the digest of their content, and the first job on a machine must still be imported once. Option a: a new shop record of machine setups, declared once, which the editor and the release gate would read. Option c: let the person type the profile in the editor, which the task ruled out. Option a is the clean end state and needs a new record and its screens.
2. **Cutting data of the material** is offered the same way, from imported versions, or "none" (no force, power or torque check).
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

On branch `feat/job-editor`, not merged:

- `crates/harness-core/src/job/editor.rs`: the draft, its sections and fields, each problem placed against its field, the composed job file and its checks through `check_import` (in `crates/harness-core/src/job.rs`, shared with `job.import`), and the draft filled from a stored version.
- `crates/harness-core/src/hub/job_editor.rs`: the two reads; `crates/harness-core/src/hub/job_commands.rs`: import calls the shared check.
- `crates/harness-cli/src/job.rs` and `main.rs`: `lsh job draft`, `--from`, `--version`, `--record`; `crates/harness-cli/src/job_check.rs`: the compile check.
- Tests in `crates/harness-cli/tests/job_editor.rs`: a job from nothing whose composed file equals the sample job file (with a new job id), recorded, run clean on the engine and refused the second time; a new version filled from a stored version that equals the draft that made it, recorded as version 2; a job with a typed tool whose new version says what it leaves out; and 35 changes to a ready draft, each placed against its own section, item and field with nothing recorded, plus the refusals of a wrong format, too many operations, an unknown key and no shop. `crates/harness-core/tests/job.rs`: both reads are staff only, need the engine and write nothing.
- The Mac app: `macos/App/JobEditor.swift` (the editor sheet), New job… on the Jobs page, New version… on a job's page, the client calls in `macos/Harness.swift`, the models in `macos/HarnessModels.swift` and the store calls in `macos/App/JobStore.swift`. The sheet draws every section, field, choice and row from the hub's answer and asks the hub again 0.35 s after each change. Record is enabled only for the draft the hub last answered ready.
- A fix pass after review (on the branch, after the screens below were first looked at): the stock boxes are worked in decimals; a new version is compared with the stored ones by meaning, so 35 and 35.0 are the same; a toggle the hub cannot read is a problem on its field; the notes of a new version stay on every answer (the draft names its source in `from`); the sheet's title, the optional mark, the empty choice and each toggle's values are the hub's; which sections are lists is the hub's; a draft file may be up to 8 MiB, so a draft whose job file is too large gets the hub's "Use fewer holes or operations" and not a refusal of the read; a rapid hole retract refusal is on the retract, and the retract choice states the rule; the per-field library check that the assembly choices already made was removed, and the tool build check stays. In the app: each list item finds its form and problems by its own identity, so removing one item does not draw another with its neighbour's form; a failed check is shown in the footer in place of the ready words, and while a change is waiting for the hub's answer the header and footer show the hub's "Asking the hub about the draft as it is now…" in place of its words on the earlier draft; a check overtaken by a newer one is cancelled, which stops its `lsh` call, and only the newest hides the spinner; the sheet asks again when the workspace or shop log moves, and Record needs an answer for the log as it is; fields and Cancel are off while Record runs; Escape no longer closes the sheet; the draft is written compact, off the main thread; holes and sections are in a lazy stack (whether it draws only the rows in view inside the sheet's other stacks, and how fast typing is with many holes, was not measured); after Record the job's page shows the version just recorded.
- Tests added in the fix pass, in `crates/harness-cli/tests/job_editor.rs`: a stored file with integer numbers and a new version that changes nothing; a flush target on a 12.7 mm blank and a 0.3 mm inner margin; toggles read as "True", "yes" and "1"; an assembly and a station used twice; 17 tools, 2001 rows, 33 fixtures, a composed job file over 1 MiB from a draft over 1 MiB, a draft at every limit (64 drills of 2000 holes and 16 tools of 2000 sections) read under 8 MiB, and a draft file over 8 MiB refused; a tool whose latest measurement is out of tolerance; a rapid drill retract placed on the retract; a drill with a peck depth, a pocket and a contour each ready, compiled and composed key for key; the notes kept after a change; a `from` that names no version; and a hub with no compile check, whose ready words say so. `jobEditorModelRules` in the smoke test covers the hub's words and toggle values, a list section the app does not know, an item's form after another is removed, and the Record rule and when the ready words show (`JobEditorCheck` in `macos/HarnessModels.swift`).
- Smoke test steps in `macos/HarnessSmokeTest.swift`, against the packaged `lsh`: how the app reads the answer; the empty draft; a draft from nothing whose setup the hub asks for; a refused Record that writes nothing; the draft made ready, recorded, refused the second time and run clean; and the next version filled from the stored one and recorded.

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

## Not built

- A shop record of machine setups ([decision 1](#decisions-for-mario), option a). Until then the first job on a machine is imported as a file.
- Round bar stock, rotary workpieces, allowed body contacts, a tool axis other than +Z, typed tools, and operation kinds other than the four above.
- Any check of a draft against the release gate. The gate runs on a pipeline result, after Run, as before.
- Gateway (MCP or HTTP) tools for the editor.
- Saving a draft that is not ready. Closing the editor drops it, with no question first ([decision 7](#decisions-for-mario)).
- Offering a rapid hole retract only for tools that qualify ([decision 7](#decisions-for-mario)).

## Limits

- The editor proves that a draft becomes a job file import accepts and compile accepts. It does not prove the job is a good one: the pipeline run and the release gate still decide that.
- Compile problems come one at a time: compile stops at its first problem. So do import-check problems, placed against a section only.
- Compile has one refusal for the stock and the finished part envelope together ("invalid stock or target declaration"), and it names the blank. The editor shows it against the Stock and grid section with no field, even when the field to change is in the envelope.
- The sheet asks the hub again when the app reads a new log position: after any command the app runs, or when the app is brought forward. A change made elsewhere while the app stays in front shows when the app next reads the log; `lsh` reads the hub again before it imports, so a stale sheet gives a refusal, not a wrong record.
- The sheet's own view code (the footer on a failed check, the fields held while Record runs, the cancelled check) is not in the smoke test, which cannot build `macos/App`; the rules under it (`JobEditorCheck` and the item lookup) are.
- A problem compile reports is placed by matching words in its text to the manifest's field names. A text that names no field is shown against its section.
