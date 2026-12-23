---
title: "Harness: jobs and setup sheets"
status: Proposed
last_updated_utc: "2026-12-23"
---

# Jobs and setup sheets: spec and plan

A job is one machining job file: the `harness-cam` job manifest for one part revision, written by an agent or exported from elsewhere. This page plans how jobs become hub records, how the hub runs the CAM pipeline on them, how the release gate decides whether G-code may leave, and how the person sees and acts on all of it in the Mac app. It also plans the setup sheet for the person at the machine, and the Mac app forms for the tool records that were `lsh` only (built as step D).

**Status: steps A1, A2, B, C and D are built (see [built so far](#built-so-far)); the decisions are pending.** The Mac app's Jobs section imports, runs, stops, rechecks and reads jobs. Its Gate tab reads the release gate condition by condition, offers the actions the hub allows (accept a finding, approve, record a qualification step, declare stock or a fixture), and exports the G-code through `lsh job export` to a file the person chooses, only when the gate passes. The Setup sheet tab shows, prints and saves the sheet: marked "Not released: do not run" before release, and the stored released sheet after. No program has been run on a machine, and the qualification steps are the person's statements with a stored file; the hub does not check what the file shows. Its Tools section has forms to define cutters and holders, declare a tool capacity, record cutting data and attach evidence to a measurement. This page was written on 2026-12-12 from the documents and code on `main` at `d85ba19` (the merge of the tool management work), read in the worktree for branch `feat/jobs-mac-app`. It was revised the same day after a review. Each review point was checked against the code at that commit before the design changed. The `harness-cam` and `harness-cutting` tests (14 and 20 passed) and the run times quoted below come from a mapping pass on 2026-12-12 at that commit: the times were measured in a throwaway probe crate outside the repository, which called the `harness-cam` stages directly. Neither was repeated by the writer of this page. No design decision here is final until Mario approves it. Each [decision below](#decisions-for-mario) has a default that holds until Mario says otherwise.

Mario works only through the Mac app. `lsh` is the engine the app calls and the surface for agents and tests. So every action a person takes on this page has a place in the app, and the app decides nothing: every verdict, reason, number and allowed action comes from the hub as JSON.

Nothing on this page talks to a machine. The G-code text is not stored in the hub until the release gate passes. Before that, the hub keeps the plan, the reports and the program's digest, but not the program. So no hub interface (`lsh get-artifact`, the gateway's `artifact.get`, a job read, or the app) can hand out the program of a run that was not released. The only path that produces it is export, which runs the gate. The gate has no bypass. The gate governs the hub's interfaces. Files under the data root on disk are outside it ([limits](#limits)).

In this page "tool" means a cutting tool, as in [tool management](20-tool-management.md). The word "run" alone is kept for the [run ledger](17-run-ledger.md); one execution of the CAM stages on a job is a **pipeline result**.

## What the person can do in the app

1. Import a job file with an open panel.
2. See every job with the state the hub gives it.
3. Open a job and read its declaration: revision, machine, stock, fixtures, tools and operations.
4. Press Run to run the pipeline: compile, plan, verify, post, decode, compare and re-verify. Then read every finding, the cutting numbers per operation, and the tool check against the tool library.
5. Accept a blocking finding with a reason, approve a result, and record a machine qualification step, each as a named person.
6. Read the release gate's answer condition by condition.
7. Export the G-code to a file with a save panel, only when the gate passed.
8. Open the setup sheet, print it, or save it as PDF.
9. Declare stock and fixture records, and use the tool forms that were `lsh` only (built in step D): define a cutter, define a holder, declare tool capacity, record cutting data, and attach evidence to a measurement.

Not in this plan: a form-based job editor, any 3D viewer, feed optimisation, machine connection, and MCP or HTTP tools. The job editor has its own page, [job editor](22-job-editor.md), and is built on branch `feat/job-editor`.

## The gap at the start

This table is the state of `main` at `d85ba19`, before any of this work, and is kept as the record the plan started from. Some rows are no longer true on this branch: `harness-cli` depends on `harness-cam` and `lsh job` exists, the Mac app prints and saves the setup sheet, the sample job files are in `crates/harness-cli/tests/fixtures/`, and the Tools section has the forms. [Built so far](#built-so-far) says what was built.

| What exists | Where | What it lacks |
|---|---|---|
| The job manifest, stages 1 to 8, and the release gate, as pure functions | `crates/harness-cam` (`manifest.rs`, `plan.rs`, `verify.rs`, `post.rs`, `decode.rs`, `gate.rs`) | Any caller. No crate depends on `harness-cam`, and `lsh` has no CAM command |
| The gate's evidence inputs as typed structs | `crates/harness-cam/src/gate.rs` | Any hub source. Nothing builds revision clearance, geometry evidence, qualification, shop records, acceptances or approvals from hub state |
| Gate failures | `GateFailure` in `gate.rs` | A condition number. Some kinds are pushed for more than one condition ([below](#the-answer-condition-by-condition)) |
| A setup sheet | `gate.rs` (`SetupSheet`) | It exists only after the gate passes, and holds no stick-out, holder, measured length, stock material, work zero position or time per operation |
| A bridge from a library tool assembly to a manifest tool | `ToolDeclaration::from_library` (`manifest.rs`), fed by `ToolingState::engine_tool` | Any record that says which manifest tool is which assembly. Tool number and station are not tied |
| A tool check for a list of assemblies | `tooling.check_job` (`crates/harness-core/src/tooling/lookup.rs`) | A job to check. Nothing in the pipeline or the gate calls it |
| An engine version | `harness-cam`'s crate version | Meaning. It is the workspace version, 0.1.0, and it did not change across the two commits that changed `harness-cam` (`5555a5a`, `3b830b0`) |
| The Mac app's Tools section | `macos/App/Tool*.swift` | Forms to define cutters and holders, declare capacity, record cutting data, attach evidence |
| Printing | Nowhere in `macos/` or `lsh` | Any print or PDF path |

There is no JSON job manifest in the repository. The one sample is the Rust function `sample_facing_manifest()` in `crates/harness-cam/tests/common/mod.rs`.

## Design rules

1. **The hub runs the pipeline and records what it found.** The app and agents do not run stages and hand in results. The hub calls the engine in process, stores the stage outputs it needs as artifacts, and records the digests.
2. **The hub reads the reports itself.** Findings, severities and facts on a result come from the stored report bytes, read by the hub. The engine's own summary must agree with them, or nothing is recorded.
3. **A result is tied to exact bytes and an exact engine.** Every pipeline result names the resolved manifest digest, the program digest, each report's digest, the tool library state it used, and the engine revision. Change any of them and the result no longer counts for export.
4. **The hub checks what it can, and can repeat the rest.** It checks the digest chain and the report contents itself. It cannot re-run the engine on replay, so a recheck command re-runs it on demand and compares.
5. **No G-code before release.** The program text is never stored before the gate passes. Export makes it again from the stored plan and must get the recorded digest.
6. **The gate has no bypass.** Export calls `export_release` with evidence the hub builds from its own records. There is no force option on any command, read or form.
7. **The app decides nothing.** State words, condition titles, condition numbers, finding text, formatted numbers, which buttons are allowed and which sheet a gate failure opens all come from Rust.
8. **No defaults.** A station, a spindle nose, a stock size or a structural section is stated or it is absent. An absent value is not filled in.
9. **Nothing is edited in place.** A new job file with the same job id is a new version. A new stock or fixture is a new id.

## Where the pipeline runs

`harness-cam` depends on `harness-core`, `harness-cutting` and `harness-kinematics`. `harness-core` depends only on `harness-kinematics`. So the hub, which is in `harness-core`, cannot call `harness-cam`: that would be a Cargo cycle. The pattern the hub already uses for the geometry worker fits:

1. `harness-core` defines a trait, `CamEngine`, in a new module `crates/harness-core/src/job/engine.rs`. Its inputs and outputs are bytes and types that core owns.
2. `harness-cam` implements it as `LocalCamEngine` in a new module `crates/harness-cam/src/engine.rs`. It calls the stage functions one by one, not `execute_cam_stages`, so that a stage that stops still leaves the outputs of the stages before it.
3. `harness-cli` gains a path dependency on `harness-cam`. It is a workspace crate whose own dependencies are already in the workspace, so no external crate is added. `main.rs` wires `Hub::with_cam(...)` next to `with_geometry`.
4. The Mac app gets it with no change to its build, because `scripts/build_mac_app.sh` builds `-p harness-cli` and bundles `lsh`.

The trait:

| Method | Does | Cost |
|---|---|---|
| `revision()` | The engine revision ([below](#the-engine-revision)), recorded on every result | None |
| `read(job file bytes)` | Parses the manifest and returns a `ManifestSummary`: tenant, job id, revision, machine profile id and version, the profile's linear axis travel, dialect and post version, stock, fixture, tool and operation ids, material name, and display rows for the declaration | Milliseconds |
| `resolve(manifest bytes, library tools)` | Adds the library tools to the manifest with `ToolDeclaration::from_library` and returns its canonical bytes | Milliseconds |
| `estimate(resolved bytes)` | Compiles and plans the moves, and returns the work estimate ([below](#what-a-run-costs-and-where-it-waits)): stock divisions, an upper bound on the refined cell count, total planned moves, verification subdivisions, and the work figure | Milliseconds to seconds; the plan is not kept |
| `run(resolved bytes)` | Stages 1 to 8. Returns the outputs the hub stores (not the program text), the program digest, the digests, a summary of findings and facts, the stage that stopped (if any) with its error text, and the cutting numbers and time per operation. The program text is decoded in memory in stage 6 and dropped | Seconds to minutes |
| `post(resolved bytes, plan bytes)` | Compiles the stored manifest (about 1 ms) and calls `post_program` on the stored plan. Returns the program text | Milliseconds |
| `release(input)` | Compiles the stored manifest, reads the stored reports, takes the program text from `post`, and calls `export_release` | Milliseconds |
| `sheet(resolved bytes, plan bytes)` | The engine part of the setup sheet ([below](#the-setup-sheet)) | Milliseconds |

The gate's evidence structs (`RevisionClearanceEvidence`, `GeometryCheckEvidence`, `FindingAcceptance`, `QualificationRecord`, `ShopInventoryRecords`, `ReleaseApproval`, `AutonomyPolicy` and its parts) and `GateFailure` use only core types. They move to a new module `crates/harness-core/src/job/release.rs`, and `harness-cam`'s `gate.rs` re-exports them under the same names, so its API and its tests do not change. The hub then builds the real structs, and nothing crosses the crate boundary as hand-written JSON. The module is not named `gate`, because `harness_core::gate` is the product maturity gate.

### The engine revision

The crate version cannot say whether the engine changed. So `harness-cam` gets its own identity:

- A const list `ENGINE_REVISIONS` in its own file, `crates/harness-cam/src/engine_revision.rs`: pairs of a revision number and a source digest, newest last. `ENGINE_REVISION` is the newest number.
- A `harness-cam` test reads every `.rs` file under `src/`, recursively, of `harness-cam`, `harness-cutting` and `harness-kinematics` (which has subfolders), in sorted path order, and hashes the paths and bytes with `harness_core` `Digest::of`. It leaves out `engine_revision.rs` by exact path, because adding an entry changes that file. It fails unless the digest equals the newest entry's digest, the revision numbers rise strictly, and no digest appears twice. So a code change in any of the three crates cannot pass the tests until a new revision is added. The failure message says what to add.
- It adds no dependency: the test reads files from `CARGO_MANIFEST_DIR`.
- `harness-core` is left out. Including it would change the engine revision on every hub change. The engine uses it for ids, digests, canonical JSON and the tool types that `from_library` reads; a change there that alters output shows as a digest change, which the digest checks catch. A change there that alters nothing visible is not caught ([limits](#limits)).
- A formatting-only change in the three crates also needs a new revision. That is the price of a rule that needs no judgement.

### What a run costs, and where it waits

Measured in the probe, release build, on this Mac: the sample facing job (37 moves, grid 16 by 12 by 6) runs stages 1 to 8 in about 0.4 s. A 100 by 80 by 20 mm face job with 373 moves took 48.5 s at a grid of 100 by 80 by 20, and 268 s at 200 by 160 by 40. Stage 5 verify and stage 8 re-verify take nearly all of it. The debug build is about 13 times slower. Memory was not measured. Pocket, contour and drill jobs at scale were not measured.

The grid alone does not bound the work. `TargetRefinementSpec` (`band_mm`, `max_cell_mm`) adds cells beyond the divisions (`Stock::box_with_refined_target` in `build_verification_grids`). `verification_subdivisions` (1 to 1024) multiplies the sampling of every move in verify and re-verify. The move count grows as step-over and step-down shrink.

The engine has no progress report and no cancel. So:

- **Two caps, before stage 5.** First, a cap on the stock divisions, checked on the summary from `read` with no allocation. Second, after compile, the work estimate from `estimate`: the refined cell count bound, times the total planned moves, times `verification_subdivisions`, times 2 for stage 8, plus the work of finding the metal each move meets. The cell count bound is computed from the divisions, the target box, `band_mm` and `max_cell_mm`, without building the grid, so a job the cap exists to stop cannot exhaust memory while it is being estimated. The move count is bounded the same way: before planning, the engine works out an upper bound on the moves from each operation's declared levels, passes, rings and holes. When that bound already puts the run over the cap, the engine does not plan and gives the bound, so a tiny step-over or step-down is refused without planning millions of moves. The figure is a proxy, not a time prediction. Its cap is set by measurement in step A, so that the largest allowed job finishes within 10 minutes in a release build on an Apple silicon Mac ([decision 10](#decisions-for-mario)). Each refusal states the numbers and the cap, for example "Work estimate 4.1e12 (cells 812000, moves 2520, subdivisions 1000, twice for stage 8, and 2.0e6 to find the metal each move meets) is over the cap of 1.2e11. Nothing was run." and "Coarsen the grid, lower verification_subdivisions, widen the step-over or split the job, then import it again." When finding the metal is most of the work, the refusal says to widen the step-over or cut in fewer levels instead.
- **A shop is required.** `job.run` and `job.export` refuse when no shop tenant is configured: "No shop is set, so the tool library, stock and fixtures cannot be checked. Set the shop tenant, then run the job again." In the app the shop tenant is set in Settings; for `lsh` it is `--shop`.
- **The run happens outside every file lock.** `job.run` does not use `run_shop_bound` and is not added to `records_shop_bindings`, so the quote commands do not change. It has its own path. It plans on cloned snapshots of the workspace and the shop, with no file lock held. Then it takes the file locks in tenant order, or one lock when the shop is the workspace tenant (taking the same tenant's lock twice would deadlock), and commits. Other `lsh` calls on either tenant do not wait for a run. This answers [open question 3af](14-open-questions.md#for-mario) for jobs only.
- **What the commit checks.** At commit, under the locks, the hub resolves the library tools again against the current shop (milliseconds) and requires the same resolved manifest digest. It runs the tool check again and records the commit-time answer. Unrelated changes, such as another tool loaded or another stock declared, do not void the run. When the resolved digest differs, the run is refused: "The tool library changed while the job ran: em10-a was measured again. Run it again." There is no retry.
- **Another command does not void a run.** A run's events name only the job version, the revision and artifacts, none of which can be removed. So the commit does not refuse on the workspace's sequence alone. It rebuilds the list of `ArtifactAdded` events against the commit-time state, dropping any artifact now recorded (by another run of the same version, for example), then checks the events through the usual `check_limits` and `apply_entry` on a cloned state.
- **Two runs of one version.** Both can finish. The second records its own result event; it is not refused for an artifact the first stored.
- **Export is short.** `job.export` re-posts and runs the gate in milliseconds, so it plans and commits while holding the locks, in tenant order or as one lock. It needs no comparison at commit.
- **Stop.** The app passes a `ProcessCancelToken` to this one call and shows a Stop button. Stop ends `lsh`. Nothing is written to the log before the commit, so a stopped run records nothing; at most it leaves unreferenced artifacts, which are harmless. This answers [open question 3t](14-open-questions.md#for-mario) for job runs only.

## The job file

`JobManifest` refuses unknown fields. The shop machine, the spindle nose and the library tools are not manifest fields, so the job file wraps the manifest:

```json
{
  "format": "lightspeed-job-1",
  "machine": "example-mill",
  "spindle_nose_mm": [{"z_mm": 0, "radius_mm": 24}, {"z_mm": 20, "radius_mm": 24}],
  "library_tools": [
    {"assembly": "em10-a", "station": 1, "structural_sections": [{"length_mm": 16, "diameter_mm": 8, "youngs_modulus_gpa": 600, "poissons_ratio": 0.22}, {"length_mm": 19, "diameter_mm": 10, "youngs_modulus_gpa": 600, "poissons_ratio": 0.22}], "structural_sections_from": "tip"}
  ],
  "manifest": { "tenant": "workspace", "job_id": "face-plate-01", "revision": "…", "tools": [], "operations": [ … ], … }
}
```

| Field | Rule |
|---|---|
| `format` | Exactly `lightspeed-job-1`. Any other field in the wrapper is refused |
| `machine` | Required. A machine profile declared in the shop. Used for the tool check and the machine checks before the gate. It is not the manifest's `machine_profile`, which is a kinematics profile embedded in the manifest |
| `spindle_nose_mm` | The spindle nose profile from the gauge line, as `ToolingState::engine_tool` needs. Required when `library_tools` is not empty. Its first point must be at z 0 |
| `library_tools` | Each entry names a tool assembly and the station (tool number) the job expects. `structural_sections` is optional, because the library holds no stiffness. Without it, an operation with `max_deflection_mm` is refused at compile. The sections run from the tip up to the holder face, so their lengths add up to the stick-out within 0.5 mm, or compile refuses. When they would read differently from the other end, the entry must say `"structural_sections_from": "tip"`, or the import is refused. Files stored before 2026-12-22 cannot say: the form then asked for the sections from the gauge line down, while the check read them from the tip, so what was meant is not known. Such a job still reads and runs, its deflection is that of the worse of the two orders, and a new version made from it leaves the sections out and lists them in a note for the person to enter again. `centre_cutting` is optional: whether the cutter cuts at its centre, for a cutter whose record in the tool library does not say. An entry that contradicts the record is refused. At most a number of entries step A sets, so the import event stays small |
| `manifest` | A `JobManifest`. Its `tenant` must be the importing tenant, its `job_id` must be a hub id (a to z, 0 to 9, `-`, `_`, up to 64), and its `revision` must be a revision recorded in that tenant. A library tool's record id in the manifest is its assembly id. Operations name library tools by assembly id; `manifest.tools` holds only typed tools |

A bare `JobManifest` with no wrapper is also accepted ([decision 13](#decisions-for-mario)). It has no shop machine and no library tools, so it can run but can never export.

The file limit is 1 MiB, the CLI's configuration file limit. A fixture job file, built from `sample_facing_manifest()` with its tool moved to `library_tools`, is added in step A as `crates/harness-cli/tests/fixtures/job-face-plate.json`. Tests set its `tenant` and `revision` to the records they create.

## Records

Jobs live in the workspace tenant, beside the part revision they are for ([decision 1](#decisions-for-mario)). Stock and fixture records live in the shop tenant, beside the tools and machines. Qualification lives in the job's tenant, because the gate requires every evidence record to carry the release tenant, and the kinematics profile it qualifies is not a shop record.

| Record | Tenant | What it is | Key rule |
|---|---|---|---|
| **Job** | Workspace | A job id and its versions, newest last | The id is the manifest's `job_id`. A version is an imported job file, stored as an artifact and named by its digest |
| **Pipeline result** | Workspace | One execution of stages 1 to 8 on one resolved manifest | Identified by the digest of its contents. Names every artifact and digest it rests on. Recorded even when a stage stopped |
| **Recheck** | Workspace | The engine run again on a result's stored manifest, and whether every digest agreed | Appended; never changes the result |
| **Finding acceptance** | Workspace | A named person accepts one blocking finding of one manifest, with a reason | Bound to the manifest digest and finding id, as the gate requires. An uncertain finding cannot be accepted. The reason must not be empty |
| **Release approval** | Workspace | A named person approves one manifest and program | Bound to the manifest digest and program digest |
| **Qualification step** | Workspace | One of the four steps for one shop machine, one machine profile id, version and digest, dialect and post version, one set of controller settings and one spindle nose outline, with an evidence artifact | Steps in strict order 1 to 4, each once. Named person only. Each step is that person's attestation; the hub checks only that the evidence file is stored ([decision 17](#decisions-for-mario)) |
| **Release** | Workspace | The gate passed and the program was written to a file | Stores the program text, the release record, the evidence bundle and the setup sheet as artifacts, in the same commit. Recorded each time it is exported |
| **Stock** | Shop | A blank: material, shape and size | Immutable. A changed blank is a new id |
| **Fixture** | Shop | A piece of workholding: kind and description | Immutable, as for stock |

### Job

Event `job_imported`: `job`, `version` (the job file's artifact digest), `revision`, `machine` (or none), the library tool list (assembly and station only), and `summary`, the digest of an artifact that holds the manifest summary from `read` and its display rows, and (in records made since it was added) `index`, the digests the job editor compares versions by. The importer and time are the event's. A drill operation with many holes can make the display rows large, so they are never put in the event. Recording the bytes of the job's latest version again is refused ("this version is already imported"), unless this hub reads more of the file than the one that imported it did, so its `summary` differs. The bytes of an earlier version may be imported again: that makes it the latest, and the results, approvals and qualification steps of that job file count again as they did. The job's part is the revision's part.

### Pipeline result

Event `job_pipeline_recorded`. Its content, hashed to give the result id:

| Field | What it holds |
|---|---|
| `job`, `version`, `revision` | What was run |
| `manifest` | The resolved manifest digest. It equals the digest of the stored canonical bytes, because `harness-cam` takes the manifest digest as SHA-256 of those bytes |
| `library` | For each library tool: assembly, expected station, the assembly record digest, the cutter and holder definition digests, the latest measurement's position and time, the measured gauge length, the stick-out and the status at run time. Plus `library_digest`, the canonical digest of that list. The setup sheet prints these values |
| `tool_check` | The `check_job` answer at commit time, with the expected stations: passed, and each tool's reasons. A tool need not be loaded to run. `not_applicable` when the job has no library tools; `check_job` is then not called, because it refuses an empty tool list |
| `engine` | The engine revision |
| `stages` | For each of compile, plan, verify, post, decode, compare and re-verify: done or not, and its stored output artifact where one is stored |
| `stopped` | The stage that stopped and its error text, or none |
| `digests` | Plan, verification, program, agreement and re-verification digests, each where its stage ran |
| `facts` | Stage 5 and stage 8 simulation completed, decode matched, re-verification agreed, estimated cycle time. Read by the hub from the stored reports |
| `findings` | Every finding from stage 5 and stage 8: id, stage, severity, code, operation and move, up to a cap; beyond it, counts only ([limits](#limits)). Read by the hub from the stored reports. Step A sets the cap so that the largest possible event, with the library list and stages, stays well under the 256 KiB event line limit |
| `work` | The work estimate the run was allowed under |
| `summary` | An artifact with finding detail text, cutting numbers and time per operation, volumes and the tolerance floor |

Artifacts stored with it: the resolved manifest (canonical JSON), the plan, the stage 5 bundle, the agreement report, the stage 8 report and the summary. The posted program text and the decoded program are not stored. The decoded program is G-code in all but syntax, and `ReleaseRequest` does not need it.

### Recheck, acceptance, approval, qualification, release

| Event | Fields |
|---|---|
| `job_pipeline_rechecked` | Result, the engine revision used, agreed, each digest that differed, and whether the engine revision differs from the result's. So a disagreement names its likely cause |
| `job_finding_accepted` | Result it was read from, manifest digest, finding id, reason. The person and time are the event's |
| `job_approved` | Result, manifest digest, program digest |
| `job_approval_withdrawn` | Result, manifest digest, program digest, reason |
| `job_qualification_recorded` | Shop machine, machine profile id, version and digest, dialect id, post version, the digest of the controller settings (the dialect without its work coordinate) and of the spindle nose outline, step (1 to 4), evidence artifact, note. The two digests are absent in a step recorded before they were kept |
| `job_released` | Result, release digest, program digest, and the artifacts for the program text, release record, evidence bundle and setup sheet; the shop tenant the release was judged against and the engine revision that exported it. No file path is recorded |

The gate wants times as UTC text. The hub writes the event's time in RFC 3339 form.

### Stock and fixture

| Record | Fields |
|---|---|
| Stock | `material` (required text); `shape`: `{"kind": "box", "size_mm": [x, y, z]}` or `{"kind": "round_bar", "diameter_mm": d, "length_mm": l}`; optional `supplier`, `note` |
| Fixture | `kind`: `vise`, `clamps`, `fixture_plate`, `chuck` or `other`; `description` (required text); optional `note` |

Ids follow the hub's id rule. A manifest's `stock.record_id` and fixture `record_id`s must follow it too, or import is refused, because they could never match a record.

## What the hub checks before it records a result

When it plans `job.run`, before calling the engine:

1. A shop tenant is configured.
2. The job and version exist. The revision is still recorded in this tenant.
3. Each library tool resolves against the shop as it is now ([below](#how-library-tools-are-resolved)). A tool that cannot be resolved refuses the run with the hub's reason.
4. The stock divisions are within the grid cap. Then the work estimate is within the work cap.

After the engine returns, before recording:

1. The resolved manifest's digest equals SHA-256 of the bytes about to be stored.
2. The engine hashed the program text in memory. The hub checks that this digest equals the `program_digest` named in the agreement report and the stage 8 report. The text itself is not handed to the hub.
3. The digest chain holds. Each stored report names the one before it: `manifest_digest`, `plan_digest`, `verification_digest`, `program_digest`, `agreement_digest`, `stage5_verification_digest`, `reverification_digest`.
4. **The hub reads the reports itself.** `crates/harness-core/src/job/reports.rs` holds a minimal serde view of the stored stage 5 `VerificationBundle`, the `DecodeAgreementReport` and the stage 8 `ReverificationReport`: findings with id, stage, severity, code, operation and move, and `simulation_completed`, `matched` and `agreed_with_stage5`. The `harness-cam` structs already derive `Deserialize`, and the views read only those fields. The hub derives the event's `findings` and `facts` from the stored bytes. If the engine's summary differs from them in any finding or fact, the run is refused: "The engine's summary does not match its own reports. Nothing was recorded." Every later decision (the `job.list` state, `allowed`, the uncertain-finding refusal in `job.accept_finding`, the `job.run` exit code, the Run tab) reads the hub's derived values.
5. Finding ids are unique and every severity and code is one of the known words.

On replay, `check` cannot call the engine. It checks that every named artifact is recorded in the tenant, that the manifest artifact digest equals the recorded digest, that the result id is the digest of its content, and that the job and version exist. `lsh verify` re-hashes every stored artifact, and for job results also derives the findings and facts from the stored reports again and compares them with the event. `job.recheck` runs the engine again on the stored manifest and records whether every digest agreed. The pipeline is deterministic, so a disagreement means the engine or its inputs changed; the recheck says whether the engine revision changed.

## How library tools are resolved

1. For each library tool, the hub refuses an unknown or dismantled assembly itself (`engine_tool` does not check dismantling). Then it builds the engine tool with `ToolingState::engine_tool(assembly, spindle nose)` on the shop's state, which refuses an assembly whose latest measurement is outside its tolerance, and a spindle nose whose first point is not at z 0, with the tooling module's reason word for word. An assembly never measured resolves with no measured gauge length; the tool check then reports it as not usable.
2. `CamEngine::resolve` turns each into a `ToolDeclaration` with `from_library`, using the job file's station as the tool number and adding the job file's structural sections if given. It refuses a library tool whose assembly id is also a typed tool in the manifest, and two tools on one station. Import runs the same checks, so these are found when the file is imported.
3. The resolved manifest is what runs. Its digest is the job's identity for everything after: the result, acceptances, approvals and the gate.

`from_library` copies the latest measured gauge length into the declaration. So re-measuring a tool changes the resolved manifest and its digest. That is intended:

- **A re-measure voids the result for release.** At export the hub resolves again from the current library. If the digest differs from the result's, export is refused: "The tool library changed since this result: em10-a was measured again. Run the job again." No extra pinning is needed.
- **A re-measure voids acceptances and approvals.** The gate binds both to the manifest digest. The person accepts and approves again on the new result. The Gate tab says why.

The tool check (`check_job`) runs at commit time and is recorded, but does not refuse: a job can be simulated before its tools are loaded. At export it runs again, and a tool that does not pass is left out of the gate's shop records, so condition 7 fails for it ([below](#the-release-gate-and-export)). When the job has no library tools, the tool check is recorded as not applicable and `check_job` is not called.

A typed tool (in `manifest.tools`, not from the library) runs, but has no shop record, so condition 7 always fails for it. A job with a typed tool can be checked but never exported ([decision 4](#decisions-for-mario)).

## The release gate and export

### When an approval counts

An approval names one manifest and one program. It also rests on what the person could read about the part when they gave it. It counts only while all of these hold (`crates/harness-core/src/job/approval.rs`):

- **Nobody has taken it back** ([below](#taking-an-approval-back)).
- **Nothing it rests on has changed**: the shop machine the job names, the part's requirements and which are confirmed, its questions and answers, the geometry inspection that counts, the outcome of the requirements check, and which of the result's findings are accepted. The same inspection or check recorded again changes nothing.
- **Its maker is still an approver** in the sourcing policy, with a signing key if another approver has one.
- **It is signed**, once the tenant's approvers sign ([decision 0004](decisions/0004-named-person-identity.md)). One recorded before the first key stops counting then.

An approval that does not count stays in the log and in `approvals`, with `counts` false and `why_not` in words, and condition 8 gives the reason. The same person may then approve again. What an approval rests on is worked out from the log up to that approval, so approvals made before this rule are held to it. The approval's entry names it too, and does not read where the log says otherwise: it cannot be written, or moved, behind something its maker had not seen. An earlier job file imported again brings back the approval it was given, as long as nothing else has changed. A release already made is judged by the approvals recorded by then, so it still verifies.

#### Taking an approval back

Any named person can take back the approvals of a manifest and program with `job.withdraw_approval` and a reason ([decision 0008](decisions/0008-qualification-export.md)). It takes back every approval still standing, whoever gave it, so condition 8 fails until someone approves again. The same person may.

- **What was released stays released.** The release, its stored sheet and `lsh verify` do not change, and a dispatched order is not touched. The gate, the release's line and the setup sheet's findings say that the approval behind it no longer stands, and not to run the program.
- **A file that has left the hub is not stopped.** The answer lists each release and each qualification export of that program, so a person can find them.
- **A program saved for a dry run or test cut** goes back to a sheet that says "do not run" until someone approves again.
- **Nobody undoes it unseen.** What an approval rests on includes the times it was taken back, so an approval being signed meanwhile is asked for again.

Acceptances of findings and qualification steps are not held to the rule that their maker is still an approver: they count when the person who made them is no longer an approver.

### Where each gate input comes from

| # | Condition ([safety and release](09-safety-and-release.md#the-release-gate)) | What the hub builds the input from |
|---|---|---|
| 1 | Revision clear | `RevisionClearanceEvidence` from the workspace: requirements of the part not yet confirmed count as open blocking requirements; unanswered questions on the part count as open questions; conflicts are 0, because the hub has no conflict record ([limits](#limits)) |
| 2 | Geometry passed | `GeometryCheckEvidence` from `TenantState::counted_inspection`: the latest `geometry.inspect` of the revision's file in the role `geometry`, its evidence id and `passed`. An inspection of another file of the revision does not count. A cross-check that failed stands until a cross-check passes, so measuring by one method again does not undo a disagreement. None recorded is a failure. The answer names the file and whether two methods measured it. The part size check, the job editor and `requirements.check` read the same inspection |
| 3 | Manifest compiled and intact | The stored resolved manifest, compiled again by `release`, which also re-checks its canonical bytes |
| 4 | Verification passed | The stored stage 5 and stage 8 reports, and every `job_finding_accepted` for this manifest digest whose finding this result has. An acceptance of a finding only an earlier run of the manifest had, under another engine, is left out |
| 5 | Program decoded and matched | The program text made again by `post` from the stored manifest and plan, the stored agreement report and the stored stage 8 report. The gate re-hashes the text |
| 6 | Machine and post qualified | `QualificationRecord` from the qualification steps recorded for this job's shop machine and this manifest's profile id, version and digest, dialect id and post version, with the same controller settings (every dialect field but the work coordinate) and the same spindle nose outline. A step recorded for another shop machine does not count. A step from before the key held the settings counts only when its own result's manifest and job file have this job's (`crates/harness-core/src/job/qualified.rs`). The failure names each setting that differs |
| 7 | Tool, stock and fixture records exist | `ShopInventoryRecords` from the shop: a library tool is included only if `check_job` passes for it on the job's machine at its expected station; stock and fixtures by id with their record digests |
| 8 | Approvals | Every `job_approved` for this manifest and program digest that [still counts](#when-an-approval-counts). Autonomy is fixed at A1 ([decision 7](#decisions-for-mario)) |

The gate refuses any evidence record whose tenant is not the manifest's. The shop records for condition 7 are built from the shop tenant and stamped with the job's tenant. The `job_released` event and the setup sheet stored on release name the shop tenant, and the sheet names the record digests the gate was given, so the stamp is traceable ([limits](#limits)). The engine's evidence bundle does not name them: changing it would change the engine.

### Hub checks before the gate

These are not in `export_release`. The hub refuses export when any fails, and the gate answer lists them beside the eight conditions, each with its refusal text:

| Check | Refused when |
|---|---|
| Shop set | No shop tenant is configured |
| Finished | The result stopped before stage 8, so there is no program |
| Latest version | A newer version of the job was imported. Importing this one's job file again makes it the latest |
| Latest revision | A newer revision of the part was recorded. The job editor says so on the revision field, and import and run in their findings, before a person waits for a run |
| Requirements met | The part has recorded requirements and the latest `requirements.check` of the revision says one is not met, there is no such check, or it does not count: since it was made a requirement was added, confirmed or withdrawn, a question that was open then was answered, one raised since is still open, or another geometry inspection counts in condition 2. The production gate of a product uses the same rule (`crates/harness-core/src/currency.rs`). A question the check did not know of, raised and answered since, does not undo it; one that was open when it ran does, once it is answered. Either way the answer ends the quotes and approvals given before it. A part with no recorded requirement passes, and the check says so. A requirement the hub cannot check (a thread, a finish, a note, a dimension tied to no feature) does not fail: the check names it, the reply to `job.approve` and `requirements_not_checked` in the gate's answer list it, and so do the app's Approve sheet and the setup sheet, so whoever approves covers it knowingly. Not checked while condition 1 or 2 names what is missing (`crates/harness-core/src/job/requirements.rs`) |
| Shop machine | The job has no shop machine (a bare manifest), or the machine is no longer declared |
| Library unchanged | Resolving again gives a different manifest digest |
| Engine unchanged | The result's engine revision is not the current one, and the latest `job.recheck` under the current revision did not agree or there is none: "This result was made by an older engine. Run the job again." Or the result was made by the current engine and the latest recheck under it did not agree, so the result does not reproduce |
| Program unchanged | The SHA-256 of the program made again by `post` is not the recorded program digest: "The program made again does not match the verified program. Nothing was exported." |
| Travel | A linear axis of the manifest profile is not named X, Y or Z, or its span (max minus min) is longer than the shop machine's `travel_mm` for the axis of that name. Axes are matched by name, not by their order in the profile |
| Machine material | The stock record's material is not in the shop machine's `materials` |
| Cutting material | The manifest gives `material_cutting`, and its `name` is not the stock record's material, compared as text |
| Part material | The part's revision names a material, and it is not the stock record's, compared as text without regard to case or outer spaces, as `requirements.check` compares a material requirement |
| Stock size | The manifest's outer stock box (or round bar diameter and length) differs from the stock record's size by more than 0.01 mm ([decision 9](#decisions-for-mario)) |
| Part size | The inspected part does not fit the job's finished part envelope: the three sizes of the bounding box in the geometry inspection that counts (condition 2), and of the envelope's inner and outer boxes, are each sorted largest to smallest, and some part size is more than 0.01 mm below the inner box's size or above the outer box's at the same place in that order, or the outer box is more than 0.1 mm larger than the part there, because stock left inside the outer box passes the leftover check (the sample jobs leave 0.08 mm). The inner box may be any amount smaller, because a pocket or hole needs it to be. Only sizes are compared, never positions, because the CAD file's frame is not the job's part frame, so a turned part still fits. Both boxes apply whatever `check_leftover` says. When it passes, the check says that nothing compares the finished shape with the part's model, and whether the job checked for leftover stock. The envelope is the stored resolved manifest's `target`, read where `job.toolpath` reads it, so a version imported before this check needs no new import. Not checked, saying why, while the revision has no inspection or its latest inspection did not pass; condition 2 names those. A passed inspection that gives no usable size (no bounding box with three sizes above zero, read by `GeometryReport::bbox_size_mm`, as the DFM check reads it) fails this check, because nothing else would name the cause ([decision 28](#decisions-for-mario)) |

### The answer, condition by condition

`GateFailure` carries no condition number, and the condition cannot be worked out afterwards from the kind:

- `TenantMismatch` and `StaleOrMismatchedHash` are pushed for several conditions.
- `UnqualifiedMachineOrPost` is pushed for condition 6 and also in the condition 5 block, when the posted `dialect_id` or `post_version` does not match the manifest. That push has no component, only detail text.
- `StaleOrMismatchedHash` with component `plan.manifest_digest` sits between conditions 2 and 4.
- `ManifestIntegrityFailed` is pushed for condition 3 and also when the release record's canonical digest fails.

So `gate.rs` was changed (built in the second part of step A2, [below](#step-a2-second-part-the-gate-read)) so that every push site sets its condition. Nothing parses detail or component text. The change is chosen so that every existing `release_gate.rs` test compiles and passes unchanged (they match with `{ .. }` patterns and compare `GateFailure::AutonomyDraftOnly` by value):

- `TenantMismatch` and `StaleOrMismatchedHash` gain a field `condition: u8`, set at each push site. `plan.manifest_digest` is condition 4, because the plan is what stage 5 verified.
- A new kind, `PostedDialectMismatch { detail }`, for the condition 5 post mismatch. `UnqualifiedMachineOrPost` stays for condition 6 only.
- A new kind, `ReleaseRecordDigestFailed`, for the release record's canonical digest. It is condition 8, because the release record is what the approvals sign.
- Every other kind belongs to one condition. `GateFailure::condition()` returns the field where there is one, and the kind's fixed number otherwise.

A new test per push site asserts its condition number. The answer gives each condition its number, title from [safety and release](09-safety-and-release.md#the-release-gate), passed or not, and its failures. The app shows them in order and maps nothing.

### Export

`lsh job export <result> --out <file>` uses the CLI's existing export path (`Request::Export` in `main.rs`): the file is opened before the hub is asked, without emptying it; a refusal leaves an existing file untouched and removes a file it created. Holding the locks, the hub runs the checks above, makes the program text again with `post` from the stored manifest and plan, requires its SHA-256 to equal the recorded program digest, builds the gate inputs and calls `release`. On a pass it stores the program text, the release record, the evidence bundle and the setup sheet as artifacts, records `job_released` in the same commit, and returns the program text, which the CLI writes. The CLI then reads the file back and reports its SHA-256 beside the program digest. On a refusal it returns `ok: false` with every failure, no G-code is written anywhere, and nothing is stored.

After release the program artifact is an ordinary stored artifact: `lsh get-artifact` and the gateway's `artifact.get` return it like any other. That is correct, because it passed the gate. Before release there is nothing to return.

There is no flag, read, form or environment variable that skips a check. The release record is deterministic: the same inputs give the same release digest.

### A program for one qualification step

Event `job_qualification_exported`: the result, the key of a qualification step, the step (2 or 3), the approved program's digest, the marked file, its setup sheet, the shop and the engine revision. `job.qualification_export` goes the way of export, under the same locks, and differs in five things ([decision 0008](decisions/0008-qualification-export.md)):

- Only a named person may run it, signed as an approval is.
- The step must be the machine's next one, and one that runs a program.
- Condition 6 may fail for want of the remaining steps, and for nothing else. Every other check and condition must pass.
- The file is the approved program with comment lines added. `CamEngine::check_marked` reads it back and compares its moves with the plan. The approved program itself is not stored.
- It is not a release. The job does not read as released, no order can be dispatched on it, and `job.export` stays refused.

Until the step is recorded, `job.setup_sheet` gives the sheet stored with the file. `job.qualify` refuses step 2 or 3 when no program was saved for it from that result, and names the file in `job_qualification_recorded` as `export`. Steps recorded before this rule name none and still count. `lsh verify` takes the marks out of each stored file and requires the approved program's digest.

## Commands and reads

All are staff only. Customers are refused, like tooling. None is on the gateway. Each returns the standard [result shape](04-tools-and-agent-loop.md#result-shape).

| Command | `lsh` form | Tenant | Who |
|---|---|---|---|
| `job.import` | `lsh job import <file>` | Workspace | Staff |
| `job.run` | `lsh job run <job> [--version <digest>]` | Workspace | Staff |
| `job.recheck` | `lsh job recheck <result>` | Workspace | Staff |
| `job.accept_finding` | `lsh job accept-finding <result> <finding> --reason <text>` | Workspace | Named person |
| `job.approve` | `lsh job approve <result>` | Workspace | Named person |
| `job.withdraw_approval` | `lsh job withdraw-approval <result> --reason <text>` | Workspace | Named person |
| `job.qualify` | `lsh job qualify <result> --step <1-4> --evidence <digest> [--note <text>]` | Workspace | Named person |
| `job.export` | `lsh job export <result> --out <file>` | Workspace | Staff |
| `job.qualification_export` | `lsh job qualification-export <result> --step <2-3> --out <file>` | Workspace | Named person |
| `job.declare_stock` | `lsh job declare-stock <id> <spec.json>` | Shop | Staff |
| `job.declare_fixture` | `lsh job declare-fixture <id> <spec.json>` | Shop | Staff |
| `job.shop_records` | `lsh job shop-records` | Shop | Staff |
| `job.setup_form` | `lsh job setup-form [<draft file>] [--from <setup>]` | Shop | Staff |
| `job.declare_setup` | `lsh job setup-form <draft file> --declare` | Shop | Staff |
| `job.material_form` | `lsh job material-form [<draft file>]` | Shop | Staff |
| `job.declare_material_forces` | `lsh job material-form <draft file> --declare` | Shop | Staff |
| `job.list` | `lsh job list` | Workspace | Staff |
| `job.show` | `lsh job show <job> [--version <digest>]` | Workspace | Staff |
| `job.result` | `lsh job result <result>` | Workspace | Staff |
| `job.gate` | `lsh job gate <result>` | Workspace | Staff |
| `job.setup_sheet` | `lsh job setup-sheet <result>` | Workspace | Staff |
| `job.toolpath` | `lsh job toolpath <result>` | Workspace | Staff |

Which commands see the shop: `job.run` and `job.export` use the job path [above](#what-a-run-costs-and-where-it-waits). `job.result` (the tool check now), `job.gate` and `job.setup_sheet` read a shop snapshot (`reads_shop`). `run_shop_bound` and its price book and machine profile comparison stay as they are for `CheckDfm` and `RequestQuote`.

A named person is an approver in the tenant's sourcing policy, the only list of named persons the hub has. The app can declare that policy on the Products screen (`PolicyPanel` in `macos/App/ProductTabs.swift`). `job.qualify` takes the shop machine from the job version, and the machine profile id, version and digest, dialect and post version from the result's manifest, so nobody types a digest. It refuses a job with no shop machine. Its evidence is an artifact already stored in the workspace.

`job.run` exits 3 when the result did not pass (a stage stopped, a finding, no match or no agreement), as derived by the hub. `job.gate` exits 3 when the gate did not pass. The reads write nothing.

### What the reads return

All values the app shows are in the JSON. Numbers come as `{value, unit, text}`, where `text` is the hub's formatted value. States are words the app maps to a colour.

| Read | `metadata` holds |
|---|---|
| `job.list` | `jobs`: id, part id and name, revision, number of versions, machine, `state` (`imported`, `stopped`, `findings`, `clean`, `released`) with `state_text`, the latest result (id, time, actor, finding counts by severity) and the latest release (time, actor) |
| `job.show` | `header` rows (job, part, revision, machine profile and version, dialect, post version, work coordinate); `stock` (record id, shape, size, whether a shop record exists); `fixtures`; `tools` (record id, library assembly or "typed", station, diameter, flutes, gauge length, cutting length); `operations` in order, each with strategy kind and its key settings as label and value rows, read from the summary artifact; `versions`; `results` |
| `job.result` | `stages` (each done, stopped with its text, or not reached, with its digest; a stop the hub knows is `text` in plain words, such as an operation that leaves the machine's travel, with the engine's own words in `engine_text`); `findings` (severity, code, operation, move, detail, accepted by whom and why, or `cannot_accept` for uncertain ones); `operations` (time and cutting numbers: passes, step-down, radial engagement, surface speed, chip load, chip thickness, removal rate, power, torque, forces and deflection where computed, each with the spindle limit beside it); `tool_check` at run time and now; the work estimate; volumes; tolerance floor; engine revision and whether it is current; `recheck` history; `allowed` actions |
| `job.gate` | `passed`; `before_gate` checks; `conditions` 1 to 8 with number, title, passed, failures and the inputs used (for example the qualification steps present); `approvals`; `acceptances`; `allowed` actions: export, approve, record the next qualification step, and `declare_stock` and `declare_fixture`, each with the record id the gate wants and the reason, and `inspect_geometry` with the part and revision while condition 2 fails because no inspection is recorded and the job's revision is the part's newest (the part's page shows the newest); `reader_is_approver`, whether the sourcing policy names the person reading (false when no policy is declared); `approvers`, the people the policy names (null when no policy is declared) |
| `job.setup_sheet` | The sheet ([below](#the-setup-sheet)) |
| `job.toolpath` | The planned toolpath in part coordinates ([below](#the-toolpath-tab-and-its-read)) |

`job.gate` needs the program text to check "Program unchanged" and to run `release`, whose `ExportBundle` holds the program. It makes the text in memory with `post`, uses it, and drops it. Neither the text nor the bundle is ever put in its JSON, and nothing is stored.

`allowed` lists the actions the hub would accept now, each with the reason when not, as `tooling.show` does for status changes. The app enables buttons from it, and opens a Declare stock or Declare fixture sheet only from a `declare_stock` or `declare_fixture` entry, prefilled with its record id. `approve`, `qualify`, `declare_stock` and `declare_fixture` carry `done`, true when there is nothing left to do. For `approve` it is about the reader: this person has already approved this manifest and program and that approval still counts (another named person still may). For the others it holds for every reader: all four qualification steps are recorded, or the record is declared in the shop. `accept_finding` is never `done`: its refusal covers no findings, accepted ones and uncertain ones alike.

## The setup sheet

One printable page, or more when the job is long, for the person at the machine. The engine part comes from `CamEngine::sheet` (stock geometry, work offset, fixtures, operations and times from the manifest and plan). The hub adds the library and record facts and the hashes.

Before release the sheet is built from a result at read time and every page says "Not released: do not run". At release (from step C on), `job.export` builds the full sheet and stores it as an artifact named by `job_released`. After release the Setup sheet tab shows that stored sheet, so its `sheet_digest` matches the artifact the release names. The stored sheet never changes, so its measurements are those of the release: `job.setup_sheet` names in its findings each library tool that is not as the sheet has it now (gauge length, diameter, status, or no longer usable). The app shows those lines, asks before it prints or saves such a sheet, and prints them under the release.

| Section | Content | From |
|---|---|---|
| Header | Job, part and revision, machine (shop name and manifest profile id and version), dialect and post version, released or not, release time and approver | Job, manifest, release |
| Controller | In the header: how the program takes tool length (`G43` with each tool's own H, or NONE, set the work offset Z with this tool's tip), the safe retract height the program moves to first, how rapids were taken to move, and the home position | Manifest dialect |
| Accepted findings | In the header, one row each: the operation, what the finding says, who accepted it and the reason they gave | Result, `job_finding_accepted` |
| Stock | Record id; the stock record's material and the manifest's cutting material name, side by side; declared size; the manifest's stock box size; whether they agree | Stock record, manifest |
| Work zero | The work coordinate code. What the controller's G54 to G59 register must hold, in X, Y and Z, and what that figure assumes: the planned origin less the gauge line point on each axis, so that register plus program word plus H is the axis position the plan has. Apart from it, the planned origin and X and Z axes as `manifest.work_offset` states them, with what they are measured from: the machine's frame (or the table's at rotary zero), where the gauge line is at the profile's point when every axis reads 0. Where the part origin is on the stock, in words and numbers. The rule: the probed register must match the printed one, or the job must be run again with the measured value, because travel and collision were verified for the planned one. A profile whose X, Y or Z does not move the tool along its own axis has no one register value, and the sheet says why | Manifest work offset, machine profile and stock |
| Fixtures | Record id, kind, description, and its min and max corners in its declared frame, with the frame named (machine, part, head linear, table linear, table rotary or head rotary). Converted to the work offset's frame (the machine's, or the table's at rotary zero) only where the frame is the part frame, as the bounds of its eight corners | Fixture records, manifest |
| Tools | Per tool: station, `G43 H<n>` or that there is none, assembly, cutter (kind, diameter, flutes), holder, stick-out, declared gauge length, the measured gauge length, diameter and status the program was verified with (from the result's `library` list), the current values beside them, and a hub-supplied "changed since run" flag with its reason. As at the gate, only what goes into the manifest is a change: a new measurement of the same length is "Measured again, same length" | Result, library, `check_job` |
| Operations | In order: id, tool station, strategy, depth and step-down, step-over, speed, feed, plunge, clearance and retract heights, estimated time | Manifest, plan |
| Time | Total estimated time, labelled as a model estimate that leaves out tool changes, spindle ramp, probing and operator steps | Plan |
| At the machine | The five checks from [safety and release](09-safety-and-release.md#at-the-machine), then each tool's H value (or, without compensation, that Z was set with this tool's tip), then each tool with less life left than the plan's time with it, then one for each requirement of the part the hub could not check, with a tick box each | Fixed text in Rust, the manifest, the shop's tool records and the requirements check |
| Footer, every page | Job version digest, resolved manifest digest, program digest, result id, engine revision, release digest or "Not released", and `sheet_digest`, the canonical digest of the sheet's own content | Hub |

## The toolpath tab and its read

Built on 2026-12-18 on branch `feat/job-toolpath-preview`. The job page has a Toolpath tab after Run. It shows the planned tool tip path of the result on show, so a person can see where the tool goes before anything is released.

### What a person sees

- **Top view** (X right, Y up) and **side view from the front** (X right, Z up), beside each other at one scale. Each draws the stock box, the finished part envelope (the band between its inner and outer boxes lightly filled, the boxes dashed), each fixture declared in the part frame (hatched), part zero, and the tool tip path: feed cuts as solid accent lines, rapids dashed and lighter. Each has its title, an axis key and a 1, 2 or 5 mm scale bar. The side view adds the clearance, retract, top and floor heights of the operation shown as thin lines, labelled in its right margin and pushed apart when they are close.
- **Height strip** under the views: tool tip Z against program time for the whole program, a feed band under it (feed or rapid), operation boundaries labelled where there is room, findings ticked, and time ticks. Hovering writes the feed under the pointer above the band.
- **One marked move** shared by all three: a click or drag on the strip, a finding row's Mark, or "Show on toolpath" on a Run tab finding marks it. The views draw it heavy with the cutter at its end (a circle of the cutter diameter in the top view, an outline one diameter wide and one and a half tall in the side view). A readout line gives the operation, the move number, its kind, start and end, feed, and when it runs.
- **Findings on the toolpath**: every recorded finding, with severity, code, operation, move, stage and detail. One that names a move of the plan is a triangle on that move in both views (when its operation is shown) and a tick on the strip; one that does not says why it is not marked.
- **Operation filter**: all operations, or one. The views show its moves and the findings on them (and fit to them); the strip still shows the whole program, with the other operations lighter. Marking a move of another operation, from the strip, a finding or the Run tab, sets the filter back to all operations.
- **A result with no plan** shows "No toolpath" with the hub's sentence naming the stage it stopped at and the engine's error.

The launch option takes `-openTab toolpath` on `job/<id>`, and the run skill's driver passes it as `launch --open job/<id> --tab toolpath`.

### The read

`job.toolpath` (`lsh job toolpath <result>`, `crates/harness-core/src/job/toolpath.rs`) reads the result's stored plan and resolved manifest through the artifact store, which refuses a file that no longer hashes to its digest. It refuses a plan that names another manifest or a plan digest other than the one the result recorded. It plans nothing and changes no number. It writes nothing.

`metadata` holds `format` (`lightspeed-toolpath-1`), `planned`, `frame` (`part`) and `frame_text`; `stock` (record id, `kind` box or round bar, `outer` and `inner` boxes); `envelope` (`inner` and `outer`); `fixtures` (record id, frame, `drawn`, `box` or the reason it is not drawn); `operations` in order (id, tool record id and number, cutter diameter, spindle speed, largest feed and plunge feed, the declared heights, `start_s`, time, and `moves`: index, kind `rapid` or `feed`, `start`, `end`, `feed_mm_min` or null, `duration_s`); `move_count` and `move_cap`; `cycle_time` (the plan's estimate) and `moves_time` (the sum of the move durations); `findings` (as `job.result` names them, with `placed` and `placed_text`); `findings_truncated`. A result with no plan answers `planned: false` with `stopped_stage`, `stopped_stage_title`, `stopped_error` (in plain words where the hub knows the engine's text), `stopped_engine_error` (the engine's words) and `text`. Boxes are `{min, max}` in millimetres.

Tests: `crates/harness-cli/tests/job_toolpath.rs` (the sample job's moves against the stored plan, move for move; another tenant refused; a stored plan damaged on disk refused; a result stopped at compile; a clamp in the cutter's path placed on move 4 from both stage 5 and stage 8), unit tests in `toolpath.rs` (placing, an operation id holding a dot, the bound, a round bar's box), and `toolpathRules` plus a read against the packaged `lsh` in `macos/HarnessSmokeTest.swift` (parsing, bounds, strip mapping, move lookup with moves of no duration, the readout, marks and the filter they reset, a mark kept for its own result only, label spreading).

### Decisions on the toolpath tab

Each holds until Mario says otherwise.

1. **The hub reads the plan and manifest itself**, through private views in `harness-core`, not through a new `CamEngine` method, so `harness-cam` and the engine revision do not change. The cost: if the engine's plan format changes, this read must change with it.
2. **The bound is 20000 planned moves** across all operations (`MAX_TOOLPATH_MOVES`). Past it the read is refused whole with a plain message; no move is ever left out of a toolpath that is shown.
3. **A result with no plan is a plain answer, not a refusal**: `planned: false` and the stage, so the tab can say it without an error.
4. **Fixtures in a frame other than the part frame are not drawn** (they move with the machine); the tab lists each with its frame.
5. **A round bar is drawn as the box around it**, worked out exactly from its axis and radius.
6. **Stage 8 findings are placed by counting back**: the finding's stage, not the text of the operation id (which may hold a dot), says which way it is placed. Stage 8 names `decoded.<operation>` and the move's place in the whole decoded program, so the hub subtracts the moves of the operations before it. A finding that names no move, or one the plan does not have, is listed but not marked.
7. **Moves are numbered as the plan and the findings number them**, from 0 in each operation, so the readout and the Run tab's findings agree.
8. **The strip draws each move as a straight line** from its start Z to its end Z over its duration, which is exact for linear moves; a plunge reads as a slope, not a step.
9. **The strip's time is the sum of the plan's move durations.** The plan's own cycle time estimate is shown beside it, as the engine stored it.
10. **Top and side views sit beside each other at one scale**, not stacked, so both and the strip fit at the default window size; the views fit to the operation filter.
11. **The side view's heights are the shown operation's**, or the first operation's when all are shown.
12. **Colour only for meaning**: the toolpath in the theme accent, findings in the severity colours, everything else in the theme's ink and greys.
13. **The marked move is kept on the job page**: every way of marking (the strip, a finding's Mark, "Show on toolpath") writes it to the job page with the result it was made on, so leaving the tab and coming back shows the same move marked, and the latest mark wins. Each act of marking shows the move, setting the operation filter back to all operations when it hides the move, even when that move was marked already. The operation filter and the hover start afresh for each result shown. While another result or version is shown, the mark marks nothing, so a move is never marked by its operation and index in a result it was not made on.
14. **The strip takes the mouse through a small AppKit view**, so the first click marks a move and the run skill's posted clicks reach it.

Not done: no clicking in the top or side view to mark a move, no zoom or pan in the views, no 3D view, no tool holder or shank drawn, no stock removal shown.

## The tool forms

Each form sends one hub command and shows the hub's refusal word for word, like the existing Tools sheets. The app checks syntax only (numbers, ids, required fields); every other rule is the hub's.

| Form | Where in the app | Command | Notes |
|---|---|---|---|
| Define cutter | Tools, Library tab | `tooling.define_cutter` | Kind picker. Fields for point angle, corner radius and tip diameter appear for the kinds that take them; the hub still decides |
| Define holder | Tools, Library tab | `tooling.define_holder` | The body is a table of z and radius rows, 2 to 64, with add and remove |
| Declare tool capacity | Tools, Machines tab, per machine | `tooling.declare_capacity` | Changer, stations, and each optional limit, left blank to leave it undeclared. The reply's findings for undeclared limits are shown |
| Record cutting data | A tool's page, cutting data panel | `tooling.record_cutting_data` | Truth label, source, speeds; optional machine and practice. Practices are picked from `lsh research practices`. Since Step C of the [job editor](22-job-editor.md), the material is a choice of the shop's stock and machine materials from the tools overview, or "Other…" to type one |
| Attach evidence | The existing Measure sheet | `add-artifact` in the shop, then `tooling.measure --evidence` | Both in one store action, as the part import does |

The text that names `lsh` for these actions in the Tools section is removed when the form exists.

## The Mac app

A Jobs section after Tools in the sidebar, Command-9, in `NavItem.all` and the sidebar list, with a detail route `.job(id)` added to the breadcrumb, status bar and settings reset, as `.tool(id)` is. Jobs read and write the workspace tenant; stock and fixture forms run as the shop, like tools. It is built in Studio light and dark first, from the existing components and tokens: `PageScaffold`, `Panel`, `TableHeader` rows in `.card`, `StatusPill`, `Segmented`, `EmptyState`, `CommandButton`, `SheetActions`. No new colour, glow or gradient.

| Screen | Shows | Actions |
|---|---|---|
| Jobs list | Every job: id, part and revision, machine, versions, last result, state pill with the hub's state text, finding counts | Import job (open panel, JSON); open a job |
| Job page, header | Job, part, revision, state, version picker | Run (with Stop and elapsed time while running), Export G-code (enabled only when `job.gate` says passed), Recheck, Import new version |
| Declaration tab | Header, stock, fixtures, tools and operations as tables from `job.show` | None |
| Run tab | The seven stages with their state and digest; findings with severity, code, operation, move, detail and acceptance; cutting numbers per operation; work estimate, volumes and tolerance floor; engine revision | Accept finding (sheet with reason), offered only where `allowed` says |
| Tools tab | Each tool: expected station, station now, usable now, the hub's reasons, and the answer at run time; a link to the tool's page | None |
| Gate tab | Hub checks, then conditions 1 to 8 in order, each passed or failed with its failures word for word | Approve (sheet), Record qualification step (sheet with evidence file), Declare stock or Declare fixture (sheet, opened only from a `declare_stock` or `declare_fixture` entry in `allowed`, prefilled with its record id), Export G-code |
| Setup sheet tab | The sheet as it will print: the stored released sheet after release, with what the hub names as changed since; the live sheet marked "Not released" before | Print, Save as PDF |
| History tab | Versions, results, rechecks, acceptances, approvals, qualification steps and releases, each with who and when | None |

The app never builds an artifact path (`HarnessClient.artifactURL`, `WorkspaceStore.artifactURL`) for a job's stored outputs, and never reveals them in Finder. There is no program artifact before release in any case.

Export opens a save panel, then sends `lsh job export --out`; `lsh` writes the file, as product export does. Swift never writes G-code. The banner shows where it was written and the digest read back.

`HarnessClient` already has a `cancelToken` that it passes to the process run, and `with(tenant:)` copies it. So `JobStore` builds a separate `HarnessClient` for each run, with its own `ProcessCancelToken`, and derives no other client from it. Stop then ends only the run, not other calls that share a client.

Print and PDF use `NSPrintOperation` on a print layout of the sheet, drawn in a fixed black-on-white palette whatever the theme. Save as PDF uses the same operation with the save job disposition and a path from a save panel; the macOS print system writes the PDF. This is the one file the app has written for it by the system, and its content is the hub's, tied back by the digests in its footer.

The Activity page gets titles for the job events. The smoke test cannot compile `macos/App`, so every draft, argument builder and JSON model the forms and pages use lives in `macos/Harness.swift` or `macos/HarnessModels.swift`, where the smoke test reaches it.

## Built so far

Step A1 was built on 2026-12-12 on branch `feat/jobs-mac-app`, in the commits after the design. What it does:

- **Records.** `crates/harness-core/src/job.rs` and `job/`: the `JobId`, `StockId` and `FixtureId` ids; the events `job_imported`, `job_pipeline_recorded` and `job_pipeline_rechecked`; the job state, its checks on write and on replay. The release gate's evidence types and `GateFailure` moved from `harness-cam` to `harness_core::job::release`; `harness-cam` re-exports them, and its release gate tests pass unchanged.
- **The engine.** `harness_core::job::CamEngine` is the trait; `harness_cam::LocalCamEngine` implements it. It runs the stages one at a time, stops at the first that fails, and returns each report as JSON bytes. It never returns the program text. Its resolved manifest is the canonical bytes, so their SHA-256 is the compiled manifest digest.
- **The engine revision.** `crates/harness-cam/src/engine_revision.rs` held revision 1; step C added revision 2, and the review fixes added revision 3 (the move bound and the saturating cell bound). The test `engine_revision_names_the_source` hashes the `src/` folders of the three engine crates and fails until a new revision is added.
- **The hub.** `Hub::with_cam`. `job.import`, `job.run`, `job.recheck`, `job.list`, `job.show` and `job.result`, all staff-only. `job.run` and `job.recheck` run the engine with no file lock held, then take the locks in tenant order (one lock when the shop is the workspace) and commit. At commit the run resolves the library tools again and refuses if the resolved manifest changed. The hub reads findings and facts from the stored reports itself, refuses a run whose engine summary disagrees, and `lsh verify` derives every result again.
- **The caps.** The grid cap is 2,000,000 cells (the product of the divisions). The work cap is 1.2e11. It was set from release-build face jobs on this Mac. The worst rate measured was about 3.9 ns per unit of work: 1.68e11 took 649 s, with the workspace tests running at the same time. So the cap gives about 8 minutes at that rate. Pocket, contour and drill jobs were not measured. The timing test is `measure_the_work_cap` in `crates/harness-cam/tests/engine.rs`. It is ignored by default; run it by hand in release.
- **`lsh job`.** `import`, `run`, `recheck`, `list`, `show` and `result`. A run or read of a result that did not pass exits 3, like every check.
- **Sample files.** In `crates/harness-cli/tests/fixtures/`: `job-face-plate.json` (runs clean), `job-face-plate-weak-spindle.json` (the same job on a 0.05 kW spindle: a blocking `spindle_power_exceeded` finding), `job-shop-records.json` (the cutter, holder, assembly and measurement they name) and `job-plate-geometry.txt` (the stand-in geometry of the revision they name: text, never inspected). Part `plate` with that file, material `6061-T6` and quantity 1 gives the revision in the fixtures, because a revision id is the hash of its content. `the_job_fixtures_are_current` checks the files. To write them again, run it with `LSH_WRITE_FIXTURES=1`.

What was checked, on 2026-12-12: `crates/harness-core/tests/job.rs` (17 tests, a stand-in engine), `crates/harness-cam/tests/engine.rs` (6 tests and the ignored timing test, the real engine) and `crates/harness-cli/tests/job.rs` (one end-to-end test through `lsh`, ending in `lsh verify`).

How A1 differs from the plan:

- The JSON read of a result is `job result` (`job.result` on the hub), as planned. The hub command for it is `JobCommand::ShowResult` in Rust.
- Proof 4 is covered with the stand-in engine: a divisions product over the grid cap, and a work estimate over the cap, are refused before the engine runs. On the real engine, a face job with a step-over of 0.00001 mm, which the grid cap lets through, is refused on the work cap by `lsh job run` and by the smoke test (added with the review fixes). No refined-grid job was built to show the work cap catching what the grid cap misses.
- The engine's `estimate` compiles and, unless the move bound is already over the cap, plans the moves. It does not find the metal they meet: the run does that, once. Compile builds the stock grid, which the grid code itself bounds at 4,194,304 cells. The cell bound is computed from the declaration, as planned, and is capped at that number.
- A tool check with no machine-level answer (for example a machine with no declared capacity) records a failed check with the hub's reason, not a refusal.

### Step B, the half that needs only A1

Built on 2026-12-12 on branch `feat/jobs-mac-app`, in the commits after A1. Step A2 is not built, so nothing in this half reads a gate, records an acceptance or exports.

- **Client and models.** In `macos/Harness.swift`: `jobImport`, `jobRun`, `jobRecheck`, `jobList`, `jobShow` and `jobResult`, and `withOwnCancelToken`, which copies a client's identity with a new `ProcessCancelToken`. `jobRun`, `jobRecheck` and `jobResult` accept exit 3, so a result that did not pass is read, not thrown. In `macos/HarnessModels.swift`: the job list, declaration, result, stage, finding, tool check and `allowed` models, and Activity titles for the three job events. A `job_imported` event counts as design on the Overview chart; a run or recheck counts as evidence.
- **Store.** `macos/App/JobStore.swift`. Reads go through the hub cache with keys that name the tenant (`jobs:`, `job:` and `job-result:`). Import, Run and Recheck go through `perform`. Each Run or Recheck builds its own client with `withOwnCancelToken`, so Stop ends that run only, and reads on the workspace client go on while it runs. A stopped run shows "Stopped the run of" the job, and says the hub records a run only when it finishes.
- **Navigation.** Jobs after Tools in the sidebar, the top tabs, the rail and the View menu, Command-9. The `.job(id)` route is in the breadcrumb, the status bar, the Watch station theme's path line (`watchPath` in `macos/App/LightspeedHarness.swift`) and the settings reset, as `.tool(id)` is.
- **List.** `macos/App/JobPages.swift`: four tiles (jobs, clean, with findings, stopped or not run), then a row per job with part and revision, machine, versions, the latest result's time and actor, its finding counts, and the hub's state and state text. Import job opens an open panel for a JSON file. With no jobs, an empty state says what a job file is.
- **Job page.** `macos/App/JobDetail.swift`. The header has Import new version, Recheck (shown when the result's `allowed` list has a `recheck` entry, and disabled with the hub's reason when it is not allowed) and Run (disabled when `allowed` says no, with the hub's reason as its help). While a run goes on, Run becomes Stop with a spinner and the time so far, and a strip says the engine gives no progress. Pickers choose the version and the result. Four tabs:
  - **Declaration:** the hub's header rows, the stock, the fixtures, the tools and the operations from `job show`.
  - **Run:** the headline with the hub's state text, result id, time, actor and engine revision; the seven stages with state and output digest; the findings in the hub's words, with severity, code, operation, stage, move and why one cannot be accepted; the cutting numbers per operation; the stage 5 and stage 8 volumes and checks; the tolerance floor; and the work estimate against the cap.
  - **Tools:** the tool check now and at run time, each with the hub's status and reasons per tool and a link to the tool's page, and the library tools as run.
  - **History:** versions, results (each with Show) and the shown result's rechecks.
- **Smoke test.** `scripts/test_mac_app.sh` passes the fixtures folder to `macos/HarnessSmokeTest.swift`. Its job flow seeds a shop as `crates/harness-cli/tests/job.rs` does, then drives every client call against the packaged `lsh`: an empty list; import; the exact re-import refusal; another tenant refused; the weak job imported; list and show checked; the clean run and its result (seven stages done, tool check passed, engine current, `allowed` run and recheck); the weak run (exit 3, one blocking `spindle_power_exceeded` finding with its detail); a recheck that agrees and is listed; an unknown job refused. Then a slow copy of the job (512 subdivisions, about 9 s in release) runs on its own client on a background queue. After 1 s a read on the workspace client returns while the run goes on; the run is stopped by its token, answers "cancelled", records no result, and the client still works. `lsh verify` passes on both tenants at the end. Pure model checks cover the text rules and the `allowed` lookup.

How this half differs from the plan:

- There is no `JobSheets.swift`. Import uses an open panel, as planned, and every other sheet (accept finding, approve, qualify, declare stock, declare fixture, export) needs A2.
- The Gate tab, Export G-code and the refusals for each sheet are not built, and the smoke test has no gate, export or refused export, because there are no `lsh job gate` or `lsh job export` commands to drive.
- The Declaration tab shows a fixture's frame as "—", because A1's `job show` returns an empty `frame`. Operations show strategy, tool and deflection limit only: A1 returns no key settings for them.
- Some numbers come from the hub without text (library lengths, stock volumes, the tolerance floor and fixture corners). The app first printed them with its millimetre format, which rounds to 3 decimals. Since the review fixes it prints them exactly as sent, with no rounding or grouping. It works nothing out from them.
- The top tabs bar changed for every page. Nine tabs did not fit in the top tabs shell (Drawing) at 1080 by 680: every tab was cut to a letter and "…". `TopTabsBar` in `macos/App/Shells.swift` now drops the "Lightspeed Harness" name first, then the tenant label, before it cuts any tab. This changes the bar on every page in that theme, not only Jobs.

Looked at on screen, on 2026-12-12. The screenshots were taken with `screencapture -l` of the app's own window, in a separately signed test copy (bundle id `com.lightspeedmetal.harness.test`) on a copy of a workspace seeded with a passing job, a failing job, a slow job and the shop's tools. **No real button was clicked.** Each click sent by the computer-use tool came back "Click aborted (user interrupt)", three times, and its View menu item was disabled. So the test copy was given a scratch hook, never committed, that opens a route, a tab, a scroll offset, a window size or a run from its settings when it starts. The screenshots are under `.claude/review/jobs-section/` in the worktree and are not committed.

Opened after the last change to the screen they show:

- At 1440 by 864: the list in Studio dark; a job before a run in Studio dark; a clean run and the History tab in Studio dark; the findings, cutting numbers, verification and work panels of a failed run in Studio light; the list in Drawing light (all nine tabs, the name and the tenant label).
- At 1080 by 680, the minimum: the list in Studio light and Drawing light (the bar without the name and tenant label); the Tools tab top and lower, the Declaration tab's tools and operations, and the History tab, in Studio light.

Opened from an earlier build of the same screen, before the list's and tables' column widths were changed: the empty list, the list, the Declaration tab, a job before and after a run, a failed run (top), the Tools tab and a running job with Stop, the time so far and the strip, in Studio light; a failed run in Studio dark; a failed run in Drawing light; the list in Report light (rail) at both sizes.

Fixed from the screenshots: the list's finding counts were cut off and are now two lines; the job column was squeezed to a few letters at the minimum size, so the other list columns are narrower and the state text may wrap; the tool table's gauge columns were cut off and are renamed; power and torque with their limits wrapped, and are now four rows; dates with the actor were cut off in History and the library table, so the actor is a second line; the top tabs fix above.

Not looked at: the other three themes; an import through the open panel; a refusal banner and the success banner; Stop pressed by hand; the Recheck banner. The Stop path is proven by the smoke test, not on screen. At the minimum size, a result's summary in the History table and the Assembly header in the library table are cut short, and the list's tile captions are cut off, as on other pages.

### Step C, the half that needs no A2

Built on 2026-12-12 on branch `feat/jobs-mac-app`, in the commits after step B's half. A2 is not built, so there is no release: every sheet is built at read time and says "Not released: do not run".

- **The engine.** `CamEngine::sheet(resolved, plan)` in `crates/harness-core/src/job/engine.rs`; `harness-cam` builds it in `crates/harness-cam/src/sheet.rs`. It refuses a plan whose manifest digest, or whose operation ids and order, are not the manifest's. It returns the header (profile, dialect, post version, work coordinate code), the stock (size and its text, "40 by 30 by 12 mm" for the fixture), the cutting material, the work zero (planned origin and X and Z axes with their frame, the part origin at the stock's lower corner, and the rule to probe and compare), the fixtures, the tools by station, the operations in order with their settings as label and value rows and the time of each, and the total time with its note. Every number has a text beside it, so the app formats nothing.
- **The engine revision.** `sheet.rs` is engine source, so `ENGINE_REVISIONS` has revision 2. Results run under revision 1 read as an older engine, as A1 designed.
- **The hub.** `job.setup_sheet` (`JobCommand::SetupSheet`, `crates/harness-core/src/job/sheet.rs`), staff-only, reading a shop snapshot. It refuses a result that stopped before the plan, with the stage named. It adds the header rows, the stock and fixture record fields (null, with the reason: the hub holds no stock or fixture records yet), each library tool's values at the run beside its values now (from `job::library_entry`, also used by the run), the "changed since the run" flag and its reason, the five checks from [safety and release](09-safety-and-release.md#at-the-machine), and the footer: job version, resolved manifest, program, result, engine revision and "Not released". `sheet_digest` is the canonical digest of the sheet. A tool changed since the run adds a finding. A result with a blocking finding still has a sheet: it is not released either way.
- **`lsh job setup-sheet <result>`.** Exits 0, with the sheet in `metadata.sheet`, its digest in `metadata.sheet_digest`, and `released` false.
- **The app.** A Setup sheet tab on the job page, between Tools and History (`macos/App/JobSetupSheetTab.swift`). A strip has Print… and Save as PDF…, a "NOT RELEASED" pill with the hub's text, the sheet digest and the hub's findings. Below it is the sheet as white paper. `macos/App/SetupSheetPrint.swift` lays it out once as text tables in an `NSTextView`, black on white whatever the theme; the screen shows that view and Print uses it, so they match. Print and Save as PDF ask the hub for the sheet again first, print nothing if it refuses, and put the time it was read at the head of every page. Print and Save as PDF use `NSPrintOperation` on A4. Every page has the job and "NOT RELEASED: DO NOT RUN" with "Page n of m" at the top, and the footer digests and the sheet digest at the foot. Pages break between lines, so no line is cut. Save as PDF uses a save panel and the save job disposition; the print system writes the file. The client call is `jobSetupSheet` in `macos/Harness.swift`, and the model is `JobSetupSheet` in `macos/HarnessModels.swift`.

What was checked, on 2026-12-12:

- `crates/harness-cam/tests/engine.rs`: the fixture's sheet against hand-checked values (stock, work zero, fixtures, tool T1, the face settings, total time equal to the plan's cycle time and to the sum of the operation times, the same sheet twice); a part-frame fixture through an offset at X 20 Y 10 Z -5 with X along machine Y, converted to "X 20 Y 5 Z -10 mm" to "X 32 Y 55 Z 2 mm", and machine-frame and head-frame fixtures named but not converted; a plan of another manifest refused.
- `crates/harness-core/tests/job.rs`, with the stand-in engine: the footer and digest, the same digest twice, a re-measure (run-time values kept, values now differ, flag and finding set), then the tool unloaded and dismantled (the reason is the hub's); a refusal before a plan, for a customer and in another tenant.
- `crates/harness-cli/tests/job.rs`: the sample job's sheet through `lsh`, with its hand-checked values, the total time equal to the result's cycle time, the same digest twice, then a re-measure to 75.03 mm ("75.03 mm (measurement 2)", changed, a new digest) and `lsh verify`.
- The smoke test reads the sheet through the client before release: the hand-checked values, the same digest twice, an unknown result refused, and the flag after a re-measure.

How this half differs from the plan:

- There is no release, so there is no stored sheet, `job.export` does not store it, and nothing ties `sheet_digest` to a `job_released` artifact. The smoke test reads the sheet before release only.
- With no stock or fixture records, the sheet shows the manifest's stock and fixtures only. The record material, the size agreement, and a fixture's kind and description are null with the reason. The header has no release time or approver.
- "Converted to part coordinates" in the plan meant the other way round: a fixture given in the part frame is shown in the work offset's frame (machine coordinates, or table coordinates at rotary zero), as the bounds of its eight corners. A fixture in a frame that moves with an axis is named and not converted.
- The station of an operation is the plan's tool number, as in the rest of A1.

Looked at on 2026-12-12, by the same scratch hook in a separately signed test copy as step B (no real button was clicked; the hook opens the route, the tab and a scroll offset). The screenshots are under `.claude/review/jobs-section/` in the worktree and are not committed:

- The tab in Studio light and dark at 1080 by 712, top and scrolled to the tools and operations, after the last change to the tab (`setup-sheet-studio-light.png`, `setup-sheet-studio-dark.png`, `setup-sheet-lower-studio-light.png`, `setup-sheet-lower-studio-dark.png`); and after a re-measure, with the hub's finding in the strip (`setup-sheet-remeasured-studio-light.png`).
- A PDF of the sample job's sheet, two pages (`setup-sheet-job-face-plate-01.pdf`, and its pages as `setup-sheet-pdf-page1.png` and `setup-sheet-pdf-page2.png`), and of a six-operation copy, three pages (`setup-sheet-six-operations.pdf`). They were written by a scratch program that calls `SetupSheetPrinter.savePDF`, the code behind Save as PDF, not through the save panel. They are black on white. A third, written with the app's appearance set to dark (`setup-sheet-dark-appearance.pdf`), is black on white too. They were not printed on paper.

Fixed from the PDFs: the text sat over the footer on the first page while the top and bottom margins differed (54 and 96 pt). With both at 92 pt it does not. The cause was not found. Two more faults were fixed from the PDFs: a blank last page, and lines cut across a page break. Pages now break between lines. Fixed from the screenshots: the strip said "one page", and the sheet is two.

Not looked at: the print panel and the save panel; a printout on paper; the other themes (the paper is the same in all, by design); the minimum window size.

### Step D, the tool forms

Built on 2026-12-12 on branch `feat/jobs-mac-app`, in the commits after step C's half. Mario said the tool forms belong in the Mac app, because he works only through it. That settles the open question on [tool management](20-tool-management.md#the-mac-apps-tools-section). Every form sends one existing hub command, except evidence in the Measure sheet, which sends two: `add-artifact`, then the measurement. No Rust changed in step D itself; the review fixes later added the form facts to `tooling overview`.

- **Drafts.** In `macos/HarnessModels.swift`: `CutterDraft`, `HolderDraft` with its `HolderBodyRow`s, `CapacityDraft` and `CuttingDataDraft`, on a small `SpecFields` helper. Each gives the exact spec JSON, or its problems in plain words. They check syntax only: a number reads, a count is whole, an identifier has 1 to 64 characters from a to z, 0 to 9, - and _, and each required field is filled. A corner radius, point angle or tip diameter is sent only for a kind that takes it. Since the review fixes, which kinds take which field, and the fewest and most body rows, come from the hub as `forms` in `lsh tooling overview`; without them a form sends nothing and says why. Body rows are sent in the order typed. `CapacityDraft(current:)` starts from the capacity in force. `ToolMeasureDraft` has an `evidence` digest. `PracticeChoice.list` reads the answer of `lsh research practices`.
- **Client calls.** In `macos/Harness.swift`: `defineCutter`, `defineHolder`, `declareCapacity`, `recordCuttingData`, `researchPractices`, and `measureTool(_:_:evidence:)`, which stores the file with `add-artifact` and then measures with `--evidence <digest>`. All run as the shop.
- **The app.** `macos/App/ToolFormSheets.swift` has four sheets. Define a cutter and Define a holder open from the Library tab. Declare tool capacity opens from each machine on the Machines tab ("Declare again…" when one is in force). Record cutting data opens from the cutting data panel of a tool's page, and from the Library tab with a cutter picker. Fields are grouped and units are in the labels. Each example is placeholder text that starts "e.g.", never a value filled in. The cutter sheet shows the tip fields for the kinds that take them. The holder's body is a table of z and radius rows, 2 to 64, with add and remove. The cutting data sheet picks a practice from the shop's practices in force, shown by id, evidence and statement, and says so when there are none or the read was refused. The Measure sheet has an evidence chooser. The store actions are in `macos/App/ToolStore.swift`; each spec goes through a temporary file, as an assembly's does. A sheet shows the hub's refusal word for word, and on success the banner shows the hub's summary and findings. No text in the Tools screens names `lsh` now; `grep lsh macos/App/Tool*.swift` finds code comments only.
- **Fixed from the screenshots.** At the default window width the holder's clamping labels were cut, the Machines panel squeezed its stations table until tool names and "Empty" wrapped a letter to a line, the tool page cut its right column, and the Library wrapped a cutter identifier. The clamping fields now take two rows. The Machines panel and the tool page put their two columns one above the other when the window is narrow (`ViewThatFits`). The Library's material column is narrower and the identifier stays on one line. A measurement's evidence digest has its own line on the tool page.

What was checked, on 2026-12-12, by the smoke test (`macos/HarnessSmokeTest.swift`, run by `scripts/test_mac_app.sh`):

- `toolDefinitionRules`: each draft's problems and spec JSON exactly, as sorted-key text. A point angle typed for a drill is not sent for a flat cutter, and comes back when the kind is changed back. Holder rows are sent as typed. A capacity starts from the one in force. Cutting data with and without its optional fields. Practices sorted by id. The measure arguments with `--evidence`, and an evidence file's media type (`.pdf` gives `application/pdf`; no extension gives `application/octet-stream`).
- The tool flow sends each form's command to a real hub through the client, with one refusal each, compared with the hub's words: a bull-nose with no corner radius ("Refused: cutter corner_radius_mm is not valid: a bull-nose must declare its corner radius."), then defined with one; `em6` defined with the hub's summary, then refused when defined again; a holder body that ends short of the gauge line refused, then defined; a manual capacity of 4 stations, with the hub's three findings for the undeclared limits, then the same capacity refused; declared cutting data that names a practice refused, then recorded without one; the shop's practices read (none), and a read as a tenant whose id is not valid ("Bad Tenant") refused. A read as a valid tenant that does not exist is not refused: `lsh research practices` answers `{}` and exits 0, so the picker shows no practices (checked by hand on a scratch root on 2026-12-12). These replace the raw spec files the tool flow sent before.
- A measurement with evidence: the digest `add-artifact` gives for the file (the same bytes give the same digest) is the one the measurement names, and `tooling show` lists it on that measurement. A measurement of an unknown tool with evidence is refused.
- The smoke test calls drafts and client methods that did not exist before, so it does not build without the change.

How D differs from the plan:

- Record cutting data is on the Library tab too, with a cutter picker, not only on a tool's page.
- The capacity sheet starts from the capacity in force, when there is one.
- Define cutter and Define holder do not check whether the identifier is already defined, though the new assembly and product sheets do. A second definition goes to the hub, which refuses it; the smoke test shows the refusal, and so does `tool-form-define-cutter-redefined`.

Looked at on 2026-12-12, by the same scratch hook in a separately signed test copy as steps B and C, on a seeded review workspace (machine `mill-1` with a capacity, cutter `em10`, holder `bt30-er`, and tool `em10-a`, measured and loaded in T1). The hook opens the route, the tab and the sheet and fills the fields; for the refusal and the results it also presses the sheet's action itself. No real button was clicked. The screen was in use, so the app drew its windows offscreen (`cacheDisplay`) and each sheet was placed over its window afterwards. The screenshots are under `.claude/review/jobs-section/` in the worktree and are not committed. Each is in Studio light and dark (`-studio-light.png` and `-studio-dark.png`) unless one is named:

- Each sheet: `tool-form-define-cutter`, `tool-form-define-holder`, `tool-form-capacity`, `tool-form-cutting-data` and `tool-form-measure-evidence`.
- A refusal in a sheet: `tool-form-define-cutter-refusal`, with the hub's corner radius refusal under the form, and `tool-form-define-cutter-redefined`, with the hub's refusal of `em6` defined a second time.
- After sending: `tools-library-cutter-defined-studio-light.png` (the banner "Defined cutter em6: flat 6 mm, 3 flute(s)." and `em6` in the table); `tool-page-evidence-recorded` (measurement 2 with "Evidence 3daa993be4bb8ebf", the first 16 characters of the file's SHA-256); `tool-page-cutting-data-studio-dark.png` (the recorded entry, labelled declared, on the tool page).
- The tabs after the fixes: `tools-tab`, `tools-library`, `tools-machines`, and `tools-machines-lower-studio-light.png`.

Not looked at: the evidence chooser's file panel; the practice picker with a practice in force (the review shop has none); a holder with many rows; the other themes; the minimum window size.

### Review fixes

Made on 2026-12-12 on branch `feat/jobs-mac-app`, after a review of steps A1 to D. Each fix comes with a test that fails without it, where a test can reach it.

- **The work cap now bounds planning.** `estimate` planned the job in full to count its moves, and the planner sizes its loops from the declared step sizes, which have no lower limit. It now works out an upper bound on the moves first (`harness_cam::move_bound`) and does not plan when that bound is already over the cap. The cell bound saturates instead of overflowing. Engine revision 3. Tests: `a_job_too_large_to_plan_is_estimated_over_the_work_cap_without_planning` and `a_refined_cell_too_small_to_count_gives_the_largest_bound_and_no_overflow` in `crates/harness-cam/tests/engine.rs` (the first timed out and the second panicked with "attempt to add with overflow" before the fix), and `a_job_too_large_to_plan_is_refused_on_the_work_cap_before_it_is_planned` in `crates/harness-cli/tests/job.rs`. `the_move_bound_is_never_below_the_planned_moves_for_any_strategy` in `crates/harness-cam/tests/manifest_and_plan.rs` plans 220 face, pocket, contour and drill operations with varied step sizes, depths, passes, pecks and directions, and checks that the bound is never below the planned moves. The largest bound was 3.68 times the plan, for a small square pocket with a 0.3 mm step-over.
- **Tests for rules no test reached**, in `crates/harness-core/tests/job.rs`: an uncertain finding cannot be accepted; a result made by another engine revision reads as not current; an engine whose outputs do not match its stopped stage, or whose reports do not hold together, records nothing; each replay rule of a hand-written import and result; an attempt finished, or the run's action rejected, while the engine works records nothing; a declared approver cannot run or recheck through the gateway. Each was checked by changing the rule so it never fires and seeing its test fail. One finding was not as reported: with the commit-time link check removed, a run whose attempt was finished during the run was still refused, by the ledger when the event is applied. A rejected action is caught only by the commit-time check, so the test now covers that too.
- **The form rules come from the hub.** See step D above. `crates/harness-core/tests/tooling.rs` checks each kind's facts against what the hub accepts.
- **The job page.** The tool check shows the hub's reasons when it failed as a whole. Program mismatches and stage 8 disagreements read as a dash, not 0, when the run never reached them. Run shows the result it records. Rechecks list which digests differed. Plain numbers print exactly. Save as PDF says when the file was not written. A tool page shows a measurement's evidence file in Finder, from the shop's folder. Runs are kept per workspace, and a run that ends after a workspace switch says which workspace it was in.
- **The smoke test** now reads a stopped result, a cut finding list, an uncertain finding, an older engine's result and a whole-check reason from hub-shaped JSON. On the real hub it runs a job that stops at compile, and the grid cap and work cap refusals.

Not tested: that Run clears the picked result, that Save as PDF reports a failed write, and the per-workspace runs. These live in `macos/App`, which the smoke test does not compile. The changed screens were built but not looked at on screen.

### Step A2, first part: the records the gate reads

Built on 2026-12-12 on branch `feat/jobs-release-gate`, cut from `main` after PR 96. The gate, export and every Mac app screen for these records are not built. No record here holds or makes program text.

- **Stock and fixtures.** `crates/harness-core/src/job/stock.rs`: `StockSpec` (material; a box `size_mm` or a round bar's `diameter_mm` and `length_mm`; optional supplier and note) and `FixtureSpec` (kind `vise`, `clamps`, `fixture_plate`, `chuck` or `other`; description; optional note). Unknown fields and kinds are refused when the spec is read. The events `stock_declared` and `fixture_declared` carry the id, the spec and its canonical digest, which condition 7 will name. Each is checked on write and on replay: an id declared once only ("a changed blank needs a new id"), the digest equal to the hash of the spec, the material and description not blank, every size more than zero. `job.declare_stock` and `job.declare_fixture` are refused unless the tenant is the configured shop, and say which tenant is the shop. `job.shop_records` lists both, each with its digest, the size in words and who declared it.
- **Acceptance.** `job_finding_accepted`: result, manifest, finding and reason. Refused when the manifest is not the result's, the finding is not one of the result's recorded findings, the finding is uncertain ("an uncertain finding cannot be accepted"), the reason is blank, the finding of this manifest is already accepted (by whom is named), or the result has more findings than the cap records ("cannot be accepted one by one and it cannot be released"). Acceptances are bound to the manifest digest, as the gate binds them, so a rerun of the same manifest keeps them and a re-measured tool (a new manifest) does not.
- **Approval.** `job_approved`: result, manifest and program digests. Refused for a result that stopped, or one with no program, and when the manifest or program is not the result's. The same person cannot approve the same manifest and program twice while [what the approval rests on](#when-an-approval-counts) is unchanged; a second named person can.
- **Qualification.** `job_qualification_recorded`: the result it was read from, the key (shop machine, machine profile id, version and digest, dialect id, post version), the step, the evidence artifact and an optional note. `job.qualify` takes the shop machine from the result's job version and the rest from the result's stored manifest through a new engine method, `CamEngine::profile`, so nobody types a digest. Steps are recorded in strict order 1 to 4 for one key, each once. Every reply says that a step is the person's attestation, that the hub checks only the order and the stored file, and that no step should be recorded for real work before a machine is qualified in phase 5 ([decision 3](#decisions-for-mario)). Refused for a job with no shop machine (a bare manifest), a key whose machine is not the job version's, a step outside 1 to 4, a step out of order or already recorded, and evidence that is not a stored artifact of the tenant. The evidence file is re-hashed at commit and by `lsh verify`. A step recorded for one shop machine, or one profile digest, does not count for another.
- **Named persons.** Accept, approve and qualify need an approver in the tenant's sourcing policy. The hub refuses anyone else when the command is planned ("bob is not a declared approver in this tenant's sourcing policy, so cannot approve a job for release; ask a person named in the policy"), and `TenantState::apply_entry` checks the person who made each record again on write and on replay, against the policy in force then. Customers are refused, as for every job command, and a declared approver is refused through the gateway, as for every command.
- **The engine.** `CamEngine::profile` returns the profile id, version and digest, dialect and post version of a manifest without compiling it. The digest comes from `JobManifest::machine_profile_digest`, which compile now calls too, so the two cannot differ. This is engine source, so `ENGINE_REVISIONS` has revision 4. No output of a run changed, but results made under revision 3 now read as made by an older engine.
- **Reads.** `job.result` fills each finding's `acceptance` (who, when, why), lists `approvals` of its manifest and program, and gives `qualification`: the key, the four steps with who recorded each, its evidence and note, and the next step. Its `allowed` list now has `accept_finding`, `approve` and `qualify` (with the next step), each with the reason when the reader may not, as well as `run` and `recheck`. When the engine cannot read the profile of a result's manifest, the read still answers, with the qualification `unknown` and the engine's reason. The setup sheet looks up the stock and fixture records in the shop: the record's material, digest, and a fixture's kind and description, or "No stock record ... in the shop" when there is none.
- **`lsh job`.** `accept-finding <result> <finding> --reason <text>`, `approve <result>`, `qualify <result> --step <1-4> --evidence <digest> [--note <text>]`, `declare-stock <id> <spec.json>`, `declare-fixture <id> <spec.json>` and `shop-records`.

What was checked, on 2026-12-12:

- `crates/harness-core/tests/job.rs`, with the stand-in engine (12 new tests, 38 in all): stock and fixtures declared, read, shown on the setup sheet, replayed and verified; each stock and fixture refusal, in the workspace, with no shop and for a customer, with nothing written; each hand-written stock or fixture record refused on replay; an acceptance and its read, kept across a rerun of the same manifest; each acceptance refusal (not a named person, customer, blank reason, unknown finding or result, through the gateway, accepted twice, uncertain, past the finding cap); approval once per person, a second approver, a stopped result refused; hand-written acceptances and approvals refused on replay by each rule, and an acceptance written to the log by a staff member the policy does not name stops the replay; the four qualification steps in order, each refusal, a changed profile with its own steps, and a damaged evidence file found by verify; a qualification on `mill-1` not counting for a job on `mill-2`, and a bare manifest refused; hand-written qualification steps refused on replay by each rule; a reason or note over its length limit, a blank supplier or note, an over-long material, and `job.qualify` on a hub with no engine, each refused with nothing written; a manifest whose profile the engine cannot read, which leaves the result read standing with the qualification `unknown` and refuses `job.qualify`. With the `apply_entry` check removed, two of these fail.
- `crates/harness-cam/tests/engine.rs`: `the_profile_a_qualification_is_keyed_to_is_the_one_compile_gives` compares `CamEngine::profile` with the compiled manifest on the sample job, and shows that the weak-spindle job has another profile digest.
- `crates/harness-cli/tests/job.rs`: `the_records_the_gate_reads_are_made_and_read_through_lsh_and_lsh_verify_passes` declares the sample job's stock and both fixtures, reads them, sees them on the setup sheet, accepts the weak-spindle job's blocking finding, approves the clean result, records the four qualification steps with stored evidence (keyed to `mill-1`, `mill-3x-v1` and `iso-rs274-g54`), checks one refusal each through `lsh`, finds no program artifact, and ends in `lsh verify` on the workspace and the shop.
- `bash scripts/build_mac_app.sh` and `bash scripts/test_mac_app.sh` pass. The app was not changed and the smoke test does not drive these commands.

How this part differs from the plan:

- `job.shop_records` (`lsh job shop-records`) is a read the plan did not name. It reads the tenant it runs in, so it is run as the shop.
- Machine setups are shop records too, built as Step S of the [job editor](22-job-editor.md#part-1-machine-setups) on branch `feat/job-machine-setups`: `job.declare_setup` (sent by `lsh job setup-form --declare`) records `machine_setup_declared` in the shop, refused outside the shop tenant and checked on write and on replay like stock and fixtures, and `job.shop_records` lists them under `setups`, each marked not current once its machine is declared again. The job file, the gate and the qualification key do not change: a job made from a declared setup is the same file as one made from an imported setup.
- Material force data (kc1.1, mc, the radial ratio and the edge force of a material) is a shop record too, built as Step C of the [job editor](22-job-editor.md#cutting-force-data-of-a-material) on branch `feat/job-machine-setups`: `job.declare_material_forces` (sent by `lsh job material-form --declare`) records `material_forces_declared` in the shop, refused outside the shop tenant, for a material no stock record names, and past compile's limits on write and on replay. `job.shop_records` lists the records under `material_forces`. The job file and the gate do not change: the editor writes the chosen record's numbers into the job's `material_cutting`, and the gate compares its name with the stock's material as before.
- `job_qualification_recorded` also names the result it was read from, so replay can check that the shop machine is the job's. Replay cannot check the profile fields against the manifest, because it cannot call the engine.
- The trait has a method the plan did not list, `profile`, and the engine revision changed for it.
- `job.declare_stock` and `job.declare_fixture` are refused outside the shop tenant. The plan said only that they run as the shop.
- The same finding of one manifest is accepted once, and the same person approves one manifest and program once. The plan did not say.
- The setup sheet's size agreement was not compared in this part: it said "Not compared on this sheet" when a record existed. The second part compares it.

### Step A2, second part: the gate read

Built on 2026-12-12 on branch `feat/jobs-release-gate`, after the first part. Export, `job_released` and every Mac app screen for the gate are not built, so nothing can leave the hub yet. No program text is stored, and no read returns it.

- **Conditions on every failure.** `crates/harness-cam/src/gate.rs`: `TenantMismatch` and `StaleOrMismatchedHash` carry `condition`, set at each push site; `PostedDialectMismatch` and `ReleaseRecordDigestFailed` are new kinds. `GateFailure::condition()`, `kind()` and `text()` are in `crates/harness-core/src/job/release.rs`, with `CONDITIONS`, the eight titles from [safety and release](09-safety-and-release.md#the-release-gate). Engine revision 5.
- **The engine.** `CamEngine::post` makes the program text in memory from a stored resolved manifest and plan, and refuses a manifest that is not in canonical form or a plan of another manifest. `Program` has no `Serialize`, and its `Debug` shows only the digest and the line count. `CamEngine::release` compiles the stored manifest, reads the stored reports, posts again and refuses a program that is not the one the stored plan posts, then calls `export_release`. On a pass it returns the release digest, the release record, the evidence bundle and `gate.rs`'s setup sheet, and drops the bundle's copy of the program text. `read` now gives the manifest's outer stock size (`ManifestSummary.stock_size`). Engine revision 6.
- **The checks before the gate.** `crates/harness-core/src/job/release_gate.rs` makes every check in the [table above](#hub-checks-before-the-gate), each `passed`, `failed` or `not_checked` with the hub's text. A check that needs something missing (no shop, no stock record, no shop machine) is `not_checked` and says what is missing; the check that names that thing fails instead. Travel matches the profile's axes to `travel_mm` by name, X, Y and Z. The stock size comparison (`size_agreement` in `stock.rs`) is shared with the setup sheet.
- **The evidence.** Built from the workspace and the shop as the [table above](#where-each-gate-input-comes-from) says. A library tool is in `ShopInventoryRecords` only when the tool check passes for it now. Acceptance and approval times are RFC 3339 from the hub's clock. The qualification steps are those keyed to the job version's shop machine and the manifest's profile.
- **`job.gate`.** A read (`reads_shop`), staff only, not on the gateway. `metadata` holds `passed`, `before_gate`, `conditions` 1 to 8 (number, title, `state` `passed`, `failed` or `not_run`, text, each failure with its `kind`, the hub's `text` and the gate's own record, and the inputs used), `approvals`, `acceptances`, `qualification`, `allowed`, `program` (the digest), `release_digest` when the gate passed, and `released: false`. Where the hub knows more than the gate's detail, it words the failure itself: open requirements and questions counted, no geometry inspection recorded, a typed tool, a tool that fails the tool check now, a missing stock or fixture record, no approval, and the qualification steps recorded and the next one. `allowed` has `accept_finding`, `approve` and `qualify` (as `job.result` gives them), `declare_stock` and one `declare_fixture` per fixture, each with its `record_id` and the shop `tenant`, and `export`.
- **The setup sheet.** The stock's `agreement` is `true` or `false` with the same text as the gate's stock size check, or `null` with the reason when there is no record or no recorded size.
- **`lsh job gate <result>`.** Exits 3 when the gate does not pass.

What was checked, on 2026-12-12:

- `crates/harness-cam/tests/release_gate_conditions.rs` (48 tests): each push site in `gate.rs` driven, one test each, asserting its condition; `ManifestIntegrityFailed` and `ReleaseRecordDigestFailed` through `condition()` only, because neither can be driven; every condition has a title, every failure text ends in a full stop and has no em dash. `crates/harness-cam/tests/release_gate.rs` passes unchanged.
- `crates/harness-cam/tests/engine.rs` (2 new tests): `post` gives the program the run verified, by digest, twice the same, with a `Debug` that holds no line of it; `release` passes with every record, its outputs hold no program line, the same inputs give the same release digest, no approval is refused on condition 8, a program that is not the stored plan's is refused, and a plan of another manifest is not posted; `read` gives the outer stock size.
- `crates/harness-core/tests/job.rs`, with the stand-in engine (18 new tests, 56 in all): the gate passing with every record, the evidence the hub built checked field by field, nothing written to either tenant and no program text in the answer; each record missing, worded, with its `declare_stock` or `declare_fixture` entry, then declared; each check before the gate failing with its text (a stopped result, a newer job version, a newer revision, a bare manifest, a re-measured tool, an older engine and then an agreeing recheck, a program posted differently, an axis longer than the travel or not named X, Y or Z, a material the machine does not take, a cutting material that is not the stock's, a stock size 0.011 mm off and 0.009 mm off, a round bar against a box, a version with no recorded size, no shop); a gate not run when the profile cannot be read or the program cannot be made again, with no gate call made; an open question, no geometry inspection and a failed one; a blocking finding before and after acceptance, and an uncertain one; a qualification on `mill-2` not counting for `mill-1`; a typed tool; a tool that no longer passes the tool check; a rerun after a re-measure that the old approval does not cover; the setup sheet's size agreement.
- `crates/harness-cli/tests/job.rs`: `lsh_job_gate_answers_condition_by_condition_and_passes_once_every_record_is_in_place`. A STEP revision of part plate is inspected, the sample job is imported for it and run on the real engine, and `lsh job gate` exits 3 with conditions 2, 6, 7 and 8 and the `declare_stock` and `declare_fixture` entries; after the records, the policy, four qualification steps and an approval, it exits 0 with every check and condition passed. The program made again with `LocalCamEngine::post` has the gate's program digest, and none of its lines is in the gate's JSON. `lsh verify` gives the same answer before and after the read, and the program is still not an artifact.

How this part differs from the plan:

- `export` in `allowed` is always `allowed: false`: "Export is not built in this hub yet" when the gate passed, the failures otherwise.
- A typed tool is not a check before the gate. It fails condition 7, and the hub's text says it is typed in the manifest and cannot be exported.
- The trait method that runs the gate is `release`, and it takes the program from `post` rather than holding the `ExportBundle`. `SimulationIncomplete` also carries a condition.
- `ManifestIntegrityFailed` (condition 3) and `ReleaseRecordDigestFailed` cannot be driven through the hub or `export_release`; they are tested through `condition()` only.
- A job version imported before this part has no recorded stock size, so its stock size check fails, with "Import the job file again", until the job file is imported again.
- Engine revisions 5 and 6 change no output of a run, but every result made before them reads as made by an older engine until it is rechecked or run again.
- With no geometry inspection recorded, the gate is given a placeholder evidence digest with `passed` false. That digest names no record and is never stored.
- The engine unchanged text names both revisions and offers a recheck: "This result was made by an older engine (revision 1; revision 2 is in force). Run the job again, or recheck it under the engine in force."
- `job.gate` compiles the stored manifest twice (in `post` and in `release`) while the workspace lock is held, as the setup sheet read does.
- `allowed` also has `accept_finding`, which the plan did not list for this read.

### Step A2, last part, and step C's Rust half: export

Built on 2026-12-12 on branch `feat/jobs-release-gate`, after the gate read. Nothing in the Mac app changed in this part; its gate and export screens came in the next part.

- **`job.export`** (`JobCommand::Export`, `crates/harness-core/src/hub/job_export.rs`). Staff only, refused to a declared approver through the gateway, as every command is. It takes the workspace's and the shop's file locks, in tenant order or as one lock, and holds them through the commit, with one clock read for the commit and the release time. Under them it runs the checks before the gate and the gate (`release_gate::evaluate`) on the state as it is now, makes the program text again with `post` and requires its SHA-256 to be the recorded program digest. Since the fix pass it also refuses when the clock reads earlier than an approval or acceptance of the manifest ("The hub's clock reads ..., earlier than when mario approved at .... A release cannot be older than the records it rests on. Nothing was exported or stored."), because `lsh verify` requires every approver to have approved by the release time and the log does not order times. Then it builds the full setup sheet with the release in it and, in one commit, stores the program text (`text/plain`, named `<job>.nc`), the engine's release record, the evidence bundle and the sheet in canonical JSON, followed by `job_released`. The answer holds the program text in `metadata.text` for the CLI to write, and `program`, `release_digest`, `evidence`, `sheet`, `sheet_digest`, `released_at` and `by`. Before storing anything it refuses when the release record does not hash to the release digest, when no approval of the manifest and program is recorded, or when a stored file would not hash to the digest the release names: each is an engine fault, and says so.
- **Every refusal stores nothing.** A refused export says which checks and conditions failed ("Export refused for result ... : conditions failed: 2, 6, 7, 8. Nothing was exported or stored."), with each failed check and each failure of a failed condition as a finding in the gate's words, and the gate's `before_gate`, `conditions`, `not_run` and `allowed`. The text is dropped before the refusal is worded. Nothing is written to either tenant.
- **`job_released`** (`crates/harness-core/src/job/records.rs`): result, release, program, evidence and sheet digests, and (since the fix pass) the shop tenant and the engine revision. Checked on write and on replay: the result has a program and did not stop, the program is the result's, the job version names a shop machine, a named person has approved the manifest and program, the four files are different, and each is a recorded artifact. `JobState.releases` keeps every export, oldest first. An export can be repeated; each is recorded, with its own sheet, because the release time differs.
- **The released sheet.** `sheet::build` builds the sheet with or without a release. With one, `released` is true, `release` holds the digest, time, the person who exported it, the approvers with their times, and (since the fix pass) the shop tenant and the tool, stock and fixture record digests the gate was given (`shop`, `shop_records`), a "Shop records from" header row, `release_text` is "Released <time> by <person>, approved by <approvers>", the header adds "Released at", "Released by" and "Approved by", and the footer's Release row is the release digest. After release `job.setup_sheet` returns the sheet stored by the latest export, with that artifact in `artifacts`, and fails with an error when the stored sheet is not in canonical form. Its `sheet_digest` is the digest of the artifact `job_released` names.
- **Reads.** `job.gate` gives `released` from the recorded releases, `releases` (each with release, program, evidence, sheet, by, time, shop and engine), `state` (`passed`, `failed` or `not_run`: the gate now, whatever was released before) with `state_text`, `failed_text` (null when the gate passes), and `export` in `allowed` is `allowed: true` with no reason when the gate passed. `job.result` adds `releases`. `job.list` gives the state `released` with "Released <time> by <person>" and fills `latest_release`.
- **`lsh verify`** re-derives each release (`crates/harness-core/src/job/export.rs`). The release record must be in canonical form and hash to the release digest, and name the tenant, revision, manifest, program and the stage 5, decode agreement and stage 8 digests of the result. Every approver it names must have approved that manifest and program by the release time. The evidence bundle must name the same and the plan digest. The sheet must be in canonical form, hash to its digest, be released, and name the result, release (digest, time, person and shop), manifest and program. The stored program must hash to the program digest. When the engine in force is the revision that exported the release, verify posts the stored plan again and requires exactly the stored program bytes; a later engine is not asked, because it may word the same toolpath differently.
- **`lsh job export <result> --out <path>`** (`crates/harness-cli/src/job.rs`) uses `Request::Export`, as product export does: the file is opened before the hub is asked, without emptying it; a refusal exits 1, leaves an existing file unchanged and removes a file it created. On a pass it writes the text, then reads the file back and reports its SHA-256 as `read_back_digest` beside `program`, with a finding in its own words ("Written to ... and read back: SHA-256 ... is the released program."). A mismatch exits 1 with a finding that says not to run it; the release stays recorded. Since the fix pass, a write that fails part way (a full disk) or a file that does not read back as the released program is cleared: removed when the export created it, emptied when it was there before, and the finding says which and to export again. A path that is not a regular file (a pipe) is not read back, and the answer says so. The text is never in the printed answer, also when the write fails.
- **Fixtures**, written by `the_job_fixtures_are_current` in `crates/harness-cam/tests/engine.rs`: `job-plate.step` (a 40 by 30 by 10 mm box centred on the origin, so the geometry inspection passes and the part fits the sample job's finished part envelope; it is the source, which the test reads rather than writes), `job-face-plate-release.json` (the sample job for the revision part `plate` gets with that STEP file), `job-release-records.json` (shop machine `mill-1` with travel 400 by 300 by 300 mm, its tool capacity, the stock, both vise jaws and the sourcing policy naming `mario`) and `job-face-plate-typed-tool.json` (the same job with its tool typed in the manifest, so condition 7 always fails and export is always refused).

What was checked, on 2026-12-12:

- `crates/harness-core/tests/job.rs`, with the stand-in engine (7 new tests, 63 in all; the stand-in's release record is now a canonical record shaped like the real gate's). Before release, `job.gate`, `job.list`, `job.show`, `job.result` and `job.setup_sheet` are read; after export none of those answers holds the program text. Export succeeds in one commit of five events at one time (four `artifact_added`, then `job_released`), and writes nothing to the shop; the program artifact is readable after release and not before; the stored release record hashes to the release digest; the stored sheet is the one the read returns, released, with its header rows, and apart from the release the same as the sheet read before; the gate, `job.list` and `job.result` show the release and hold no program text; replay and verify give the same state; a second export is recorded. Export is refused for a customer and to an approver through the gateway, with nothing written. Hand-written `job_released` records are refused on replay for an unknown result, a program that is not the result's, a program that is not stored, the same file named twice, and no approval. Verify refuses a release whose evidence bundle and sheet do not describe it, and the sheet read then fails on its sheet, which is not canonical; verify also refuses a stored program that the stored plan no longer posts. A release record that does not hash to its release digest is refused as an engine fault, with nothing stored. A refused export, asserting that the summary or a finding names the failure, that no text is in the answer and that neither tenant changed, was added to each gate test: every check before the gate in proof 3 (no shop, a stopped result, a newer version, a newer revision, a bare manifest, a re-measured tool, an older engine, then a recheck under the new engine that does not agree, then the same result exported after an agreeing recheck, a re-posted program, travel, both materials, stock size), conditions 1, 2, 4 (unaccepted and uncertain), 6, 7 (missing records, a typed tool, a tool that fails the tool check) and 8, a profile that cannot be read, a program that cannot be made again, and a rerun after a re-measure that the old approval does not cover, exported once it is approved.
- `crates/harness-cli/tests/job.rs`: `a_job_goes_from_import_to_release_and_lsh_job_export_writes_the_program`. On the real engine, the release fixture is imported and run for the STEP revision; `lsh job export` is refused with conditions 2, 6, 7 and 8 and the new file is not left; an existing file is left byte for byte; it is refused again after the records and the policy (6 and 8) and after the qualification steps (8). With every record in place, `lsh get-artifact` and `artifact.get` through `serve-mcp` (as a staff member who is not an approver) refuse the program, and no line of the program written later is in `lsh job gate`, `setup-sheet`, `list`, `show`, `result` or `lsh state` read before export. Export writes the file; its SHA-256 equals the program digest and the `read_back_digest`. After it both readers return the program bytes, the setup sheet is released with the stored sheet's digest and header rows, `job list` says released, and `lsh verify` re-derives the release with the real engine. The typed-tool fixture fails only condition 7, and its export is refused with no file left. The existing gate test now expects `export` allowed.
- `crates/harness-cli/src/main.rs`: a unit test of the read back (agreeing, a mismatch, and a path that is not a file), and, since the fix pass, a unit test of a write that fails part way into a new and an existing file, and of wrong bytes on read back: each file is removed or emptied, and no program text is in the answer.

How this part differs from the plan:

- Export stores the hub's full setup sheet, not `gate.rs`'s `SetupSheet`, which is dropped: step C's sheet was built first, so the plan's interim step was skipped.
- With no shop, export is refused by the gate's "Shop set" check, in the same words as the plan's refusal, not before the gate.
- The CLI read back reports a mismatch, but the release is already recorded by then; it cannot be undone, only exported again.
- Three of export's engine-fault refusals cannot be reached through the hub, because the gate refuses first: no program or no release on a pass, no approval on a pass, and a stored file that would not hash to the digest the release names. They are not tested. The made-again program check is the gate's "Program unchanged" check again, and is tested through it.
- `job.gate`'s refusal text and its parts (`release_gate::answer`, `failure_lines`) are shared with export, so a refused export and the gate read say the same thing.

### Step B's gate, record and export screens, and the rest of step C

Built on 2026-12-12 on branch `feat/jobs-release-gate`, after export. Every person-facing action on this page now has a place in the Mac app; the records the gate reads from other pages also do (the sourcing policy that names approvers in the Products section, and geometry inspection on a part's revision). The app sends one hub command per action and shows what the hub answers; no rule or wording was added in Swift.

- **What the hub gives the app.** Three small additions in Rust, so the app decides nothing. Each finding in `job.result` carries `acceptable` and `acceptable_text`: whether the hub's record leaves it open to acceptance, and the hub's refusal text when not (already accepted, or uncertain). `job.gate` carries `needed`: each failed check and each failure of a failed condition as one line, the same lines a refused export gives as findings. `job.shop_records` carries `forms`: the stock shapes and fixture kinds the hub accepts, with their titles, so the forms offer only those (`crates/harness-core/src/job/stock.rs`, `form_facts`). Tests in `crates/harness-core/tests/job.rs`.
- **Client calls and models** (`macos/Harness.swift`, `macos/HarnessModels.swift`): `jobGate`, `jobAcceptFinding`, `jobApprove`, `jobQualify` (and a form that stores the evidence file in the workspace first, then names its digest), `jobDeclareStock`, `jobDeclareFixture` (run as the shop), `jobShopRecords` and `jobExport`. `jobExport` removes any `metadata.text` from the answer before it goes further, so no program text reaches the app's models, and it returns the reply even when `lsh` exits 1 after the hub released (a file that did not read back), so that finding is shown. A refusal now keeps the hub's findings (`HarnessError.refused` carries them, and so does `Banner`). Models: `JobGate` (checks, conditions with failures, `needed`, qualification with its key and steps, approvals, acceptances, releases, `allowed`), `JobExported`, `JobRecordFormFacts`, `StockDraft` and `FixtureDraft`. The drafts check syntax only (a number in each size field, a shape and a kind the hub listed) and send nothing without the hub's facts. Activity gives the four new job events titles.
- **The Gate tab** (`macos/App/JobGateTab.swift`), between Tools and Setup sheet. A headline with the gate's state now from the hub's `state` word and `state_text` (since the fix pass; before it the app chose "Released" over "Gate not passed"), a separate neutral RELEASED pill when the result was exported before, the hub's `failed_text` (what did not pass, once, with each condition's number and title, pointing to the lists below; the summary when the gate passes) and Export G-code, whose refusal by condition number is its help. "Still needed" lists `needed` word for word, then one button per entry of the gate's `allowed` (Accept a finding, which opens the Run tab; Approve; Record qualification step N; Declare stock or fixture with the record id the entry names), each enabled only when the hub allows it, with the hub's reason as help and as a line under the buttons. Then the checks before the gate, conditions 1 to 8 with each failure, qualification (key and the four steps with who, when and evidence), approvals and acceptances, and every release.
- **Export G-code…** is shown only when the gate's `allowed` has `export`, enabled only when it is allowed, with the reason as help. It opens a save panel and sends `lsh job export --out`; `lsh` writes the file. The answer is shown under "Last export" on the Gate tab: the hub's summary and `lsh`'s findings (where it wrote, what it read back, or that it cleared the file), with no text of the app's own since the fix pass; on a refusal the hub's summary, each failure and the hint, word for word.
- **The sheets** (`macos/App/JobSheets.swift`): Accept this finding (the finding and a reason), Approve this result for release (result, manifest and program digests and who is recorded), Record qualification step N of 4 (the step's title and the hub's key, a required evidence file and a note), Declare stock (id fixed from the hub's entry; material, a shape from the hub's list, its sizes, supplier and note, with no value filled in) and Declare fixture (id fixed; a kind from the hub's list, description and note). Each sends one hub command (two for a qualification step: store the evidence, then the step). A refusal stays in the sheet: the hub's summary, each finding and the hint.
- **The Run tab** offers Accept… beside a blocking finding when the result's `allowed` names `accept_finding`, enabled when it is allowed and the finding is `acceptable`, with the hub's text as help and shown beside it when not. An accepted finding shows who, when and why.
- **The Setup sheet tab** after release shows the stored sheet with RELEASED, the hub's release text (time, person and approvers), the sheet digest and the release digest.
- **Smoke test** (`macos/HarnessSmokeTest.swift`, run by `scripts/test_mac_app.sh` against the packaged `lsh`). Pure checks of the new models: program text is dropped by the client; the gate, its entries and the qualification key read as the hub sent them; acceptance fields; the drafts send exactly what was typed in the hub's shapes and kinds, and nothing without the hub's facts; the Activity titles. Then a release flow on a fresh data root, through the client calls the app makes: import and run the release fixture; the gate fails conditions 2, 6, 7 and 8, names each missing record and offers to declare it; export is refused with the hub's summary and with `needed` as its findings, and leaves no new file, and an existing file byte for byte; one refusal for each sheet in the hub's words (approve and qualify by a person the policy does not name, a finding that does not exist, a stock size of zero, stock declared outside the shop, a fixture declared twice, a step out of order, a second approval); the records made as the sheets make them, with the step numbers taken from the hub's `qualify` entry; the gate passes with export allowed; no line of the exported file is in the gate, result, setup sheet, list, show or state answers read before export; export writes the file, its SHA-256 equals the program and the read back, and the reply holds no text; after release the setup sheet read is released, with the release text, header rows, footer release digest and the sheet digest the gate's release names, and the list says released; the typed-tool job fails only condition 7 and its export is refused with no file left; both logs verify.
- **Screens looked at**, in a review copy of the app built from a patched copy of the sources in a scratch folder (the patch only opens a screen, fills a sheet, presses its default button and captures the window; it is not in the repository), at the default window size of 1440 by 900 points. Every screen below was captured in Studio light and dark; screenshots are in `.claude/review/release-gate/` (not committed). Opened and looked at, in the appearance named: the Gate tab with nothing recorded, top to bottom (light, and the conditions in dark); with the records and policy declared (dark); passed before export (light, top); after release (dark top, light lower half with qualification, approvals and releases); Export refused (light) and Export written (light and dark) under Last export; the Setup sheet tab after release (light); page 1 of the released sheet saved as PDF; the Activity page after release (light); the Declare stock sheet empty (dark), filled, and with the hub's refusal of a zero size (light and dark); the Declare fixture sheet filled (light), and sent, with the gate updating behind it (light); the Approve sheet (light and dark); the Record qualification step sheet with no file chosen (light and dark); the Accept finding sheet filled (light), and sent, with the gate behind it (light); the Run tab with Accept… (light) and with an accepted finding (dark). Fixed after looking: the action buttons wrapped their titles in a grid (now a row that wraps at each button's width), the reasons for disabled actions were only in help (now also a line each), the export answer was repeated in a large banner over the page (now shown once, on the Gate tab), "Still needed" listed every disabled action after release (now shown only while something is needed), digests broke mid-word in the Approve and qualification sheets (now on their own line), and release times were raw timestamps on the Gate tab (now the app's date format). Not looked at: the minimum window size, the other five themes, a Print dialog, a refusal in any sheet other than Declare stock, Approve and Record step sent from their sheets (the smoke test sends both through the same client calls), the qualification sheet with an evidence file chosen (the hook cannot drive the open panel), an export whose file does not read back (no way to cause it from the app), and the "another command is still running" notice.

What was checked, on 2026-12-12, all passing: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `python3 scripts/check_docs.py`, the Python tests after `cargo build -p harness-cli`, `bash scripts/build_mac_app.sh` and `bash scripts/test_mac_app.sh`.

How this part differs from the plan:

- Export G-code is on the Gate tab's headline, beside the gate's answer, not in the page header.
- The export answer is shown on the Gate tab under Last export, not in the banner.
- A Declare stock or Declare fixture sheet shows the record id the hub's entry names and does not let it be changed, rather than prefilling an editable field.
- The History tab is unchanged: acceptances, approvals, qualification steps and releases are on the Gate tab (and acceptances on the Run tab), not in History.
- The smoke test checks refusals against the hub's text for the summaries the app shows; it checks that a refusal names the record or step where the hub's full text is tested in Rust.

### Fix pass after the review of A2, B and C

Made on 2026-12-12 on branch `feat/jobs-release-gate`, after a review of A2's export and the Mac app screens. Each fix has a test that fails without it, checked by removing the fix and running the test, except where it says otherwise.

- **The shop a release was judged against is recorded.** `job_released` has `shop` and `engine`; the released sheet's `release` has `shop` and `shop_records` (the tool, stock and fixture record digests the gate was given) and a "Shop records from" header row; the export answer has `shop` and `engine`. `lsh verify` requires the sheet to name the release's shop. The engine's evidence bundle is unchanged. Tests: `export_stores_the_program_release_evidence_and_sheet_in_one_commit` (the event, the sheet's digests against the shop's records, the answer) and `verify_finds_a_release_naming_an_approver_who_had_not_approved_by_then_or_another_shop`.
- **A clock behind an approval.** Export is refused, with nothing stored, when the clock reads earlier than an approval or acceptance of the manifest. Test: `an_export_is_refused_when_the_clock_reads_earlier_than_an_approval`, with a clock set back 500 ms.
- **Verify across engine revisions.** Verify posts the stored plan again only under the engine revision that exported the release, and always checks that the stored program hashes to its digest. Test: `verify_posts_the_stored_plan_again_and_finds_a_different_program`, which now also verifies under revision 2 with a post that words the program differently.
- **A partial or wrong file.** See `lsh job export` above. The program text is no longer put back in the answer when the write fails. Test: `a_program_written_part_way_or_wrongly_is_cleared_and_its_text_is_not_printed` in `crates/harness-cli/src/main.rs`. A real full disk was not tried.
- **The gate's state now.** `job.gate` gives `state` and `state_text`, and the app's headline shows them; a result released before and failing now reads as failing. Test: `the_gate_says_its_state_now_and_an_earlier_release_never_makes_a_failing_gate_read_as_good` (the tool unloaded after release). The headline no longer shows `release_digest`, which is the digest an export now would record, not a stored release; the Releases panel shows the stored ones.
- **The stand-in gate is as strict as the real one on acceptances and approvals.** It fails an acceptance of another manifest (condition 4) and an approval of another manifest or program (condition 8), and names only the approvals that count. With that, a program that posts differently fails condition 8 as well as 5, as it does in the real gate, and the test now says so.
- **Tests for rules no test reached.** Each was checked by removing the rule: only acceptances of this manifest reach the gate (`only_the_acceptances_of_this_manifest_reach_the_gate`, and in `lsh_job_gate_answers_condition_by_condition_and_passes_once_every_record_is_in_place` on the real engine, which fails condition 4 without the filter); verify's approver check and its timing (`verify_finds_a_release_naming_an_approver_who_had_not_approved_by_then_or_another_shop`: an approver who never approved, no approver, and an approval a millisecond after the release); an approval binds its program (`an_approval_counts_only_for_the_program_it_names`: the same manifest with another program fails condition 8, a hand-written release is refused on replay, and the same person may approve again); a hand-written release of a bare manifest is refused on replay (`a_bare_manifest_names_no_shop_machine_and_can_never_pass`).
- **The Mac app.** The Releases list identifies each export by its place in the hub's list, because two exports with the same approvers have the same release digest; each row names its shop. The Last export panel shows the hub's summary and `lsh`'s findings only. A Declare stock or Declare fixture sheet that cannot send (no bundled harness, an incomplete form, a temporary file that cannot be written) now shows its own reason, not the previous command's refusal: `WorkspaceStore.noteFailure` sets it, and `writeDeclaration` uses it for every form. The smoke test checks the models (state word, two exports with one digest, a cleared export in `lsh`'s words) and, against the packaged `lsh`, the state words before and after export, the release's shop and the read back finding. The sheet failure path lives in `macos/App`, which the smoke test does not compile, so it is not tested. The changed screens were built but not looked at on screen.
- **A doc comment** in `crates/harness-cli/src/main.rs` that had moved onto `read_back` is back on `export_or_command`.

### Fixes after the gate-to-export walkthrough

Made on 2026-12-19 on branch `fix/gate-to-export-walkthrough`, after clicking through the Gate tab from a fresh sample workspace to export.

- **Declaring approvers from the Gate tab.** The approvers are named in the workspace's sourcing policy, whose form was reachable only from a product's Sourcing tab, and a product shows no tabs until a parts list is imported. So a person who only machines parts could not become an approver in the app. Now, when the gate's `reader_is_approver` is false and a named person's act (accept a finding, approve, record a qualification step) is still listed and not done (`JobGate.approverRoute`), "Still needed" does one of two things. With no policy declared (`approvers` null), it shows Declare approvers…, which opens the Sourcing tab's own form (`PolicyForm` in `macos/App/ProductTabs.swift`, factored out of `PolicyPanel`) in a sheet (`DeclareApproversSheet` in `macos/App/JobSheets.swift`). It sends the same command (`declareSourcingPolicy`); the hub decides as before, and the gate is read again once it is recorded. With a policy that does not name the reader, only a person it names may change it, so the tab shows no button but one line naming those people: one of them can add the reader on a product's Sourcing tab, or the reader can change their actor name in Settings. In the sheet, with no policy the days and GST fields start empty with the form's examples as placeholders; opened for a named reader through the launch option, the form starts from the policy. A refusal stays in the sheet. The launch option takes `-openSheet declare-approvers` on `job/<id>`, which opens the Gate tab.
- **What is done is not offered.** "Still needed" leaves out an entry the hub marks `done` (stock or a fixture already declared, all qualification steps recorded, an approval already given), with its line of explanation. An entry the person could still unlock stays, disabled, with the hub's reason.
- **Inspect from the gate.** While condition 2 fails because no inspection is recorded, "Still needed" offers Inspect on the part's page…, from the hub's `inspect_geometry` entry, which opens the part. The hub leaves the entry out when the job's revision is no longer the part's newest (the gate still runs then, and the part's page would show the newer revision) or when the job names no part it can find. On the part page the button reads Inspect until an inspection of the revision is recorded, passed or not, then Re-inspect.
- **Local times on screen.** The Gate tab's headline, the Setup sheet tab's release line and the Jobs list's state line ("Released … by …", and its accessibility label) show every RFC 3339 UTC time in the hub's sentence in local time, in the one format the app uses for times (`JobText.localTimes` and `JobText.localTime` in `macos/HarnessModels.swift`, which `ToolText.date` also uses). A sentence with no such time, or one that does not parse, is shown as the hub sent it. Where the text changed, the hub's UTC sentence is the help on hover. The stored and printed sheet keep the hub's text.
- **Qualification examples.** The note's example in the Record qualification step sheet now fits each step (decoder agreement, dry run, test cut, inspection).

Tests: `the_gate_says_whether_the_reader_is_an_approver_and_marks_actions_already_done` (no policy, a policy naming someone else, then named; done for stock, fixture, qualification and approval; qualification done for every reader, approval only for the person who gave it; `approvers` null, then the names) and the condition 2 test (the inspect entry before inspection and not after, and not for a revision the part has superseded) in `crates/harness-core/tests/job.rs`; in the smoke test, the models read the new fields, `approverRoute` (declare with no policy, the names with one, nothing once named or done), the time helper (a time mid-sentence, with and without fractional seconds, none, and one that does not parse), the packaged hub's gate through the release flow, and the launch option opens the new sheet. A cleanup pass the same day replaced a per-entry approver flag with `reader_is_approver`, and a gate field for the last export's time with the sentence helper, and made the gate look up the revision's latest inspection once per read. Looked at in the test copy on a fresh `seed`, in Studio light: the Gate tab before (Declare approvers…, Inspect on the part's page…, no stock or fixture lines), the sheet empty and filled, the Gate tab after declaring (Approve and Record qualification step 1 enabled), the part page before and after Inspect, the Gate tab with qualification complete (no qualification button), the step 1 and step 2 sheets, and the Gate and Setup sheet tabs after release in local time; in Studio dark, the Gate tab and the sheet. Steps 1 to 4, the approval and the export were recorded through `lsh` (the evidence chooser and save panel are system dialogs the driver cannot press). Not looked at: the sheet's refusal (a policy that does not name the person, which only a named person may change), the other five themes and the smallest window.

### Part size check

Built on branch `feat/gate-part-size-check`: the check before the gate Part size (`part_size_check` in `crates/harness-core/src/job/release_gate.rs`, `part_size_agreement` in `crates/harness-core/src/job/stock.rs`, [decision 28](#decisions-for-mario)), and the same sentence on the job editor's Finished part envelope section ([decision 29](#decisions-for-mario)). The sample part was 40 by 30 by 20 mm for a job that makes a 10 mm plate, and the gate passed it; the job fixtures and the run skill's seed now use a 40 by 30 by 10 mm STEP file. The geometry worker reports that plate's 10 mm floor as a thin section, because it spans 30 mm, three times its thickness; that finding is advisory. No setup sheet row was added.

## Build order

Four steps, each one or more commits, each ending in a proof. Step A is built in two halves, A1 and A2, each with its own proof. Every step's tests include its refusals, each with a useful message, and should fail without the change. That was not true of A2 as first built: a review found five rules whose removal left every test passing, because the stand-in engine's gate was looser than the real one. The fix pass ([below](#fix-pass-after-the-review-of-a2-b-and-c)) closed those five and checked each by removing the rule. Other rules were not all checked that way.

| Step | Depends on |
|---|---|
| A1 | Nothing new. Start first |
| A2 | A1 |
| B | A1 for the list, Declaration, Run and Tools tabs, import, Run, Stop and Recheck. A2 for Accept finding, the Gate tab and its sheets, and Export |
| C | A2 for its Rust half; B for its Mac half, which adds a tab to B's job page |
| D | Nothing new: it sends existing `tooling` commands and `add-artifact`. It can start now, beside A |

### Step A: Rust records, the run, the gate and the JSON reads

#### A1: the engine, import, run and reads

Build:

- `crates/harness-core/src/job.rs` and `job/` (`engine.rs` with the `CamEngine` trait and its core types; `release.rs` with the gate evidence types and `GateFailure` moved from `harness-cam`; `reports.rs` with the minimal report views; `records.rs`; `reads.rs`). The `JobId` id. The job events `job_imported`, `job_pipeline_recorded` and `job_pipeline_rechecked`, `COMMAND_KINDS`, `TenantState` field, `check_limits`, `check`, `apply`, hub dispatch, the staff-only refusal, the hub's kind list test.
- `harness-cam`: `pub use` of the moved types in `gate.rs`; `LocalCamEngine` in `engine.rs`, calling the stages one by one and never returning the program text from `run`; `ENGINE_REVISIONS`, `ENGINE_REVISION` and the source digest test.
- The hub: `Hub::with_cam`; the job path for `job.run` (no shop refused, snapshots with no file lock, one lock when the shop is the workspace, re-resolve and tool check at commit, `ArtifactAdded` rebuilt at commit, no refusal on sequence alone); the grid cap and the work cap, set by measuring release-build runs of face, pocket, contour and drill jobs; findings and facts derived from the stored reports; `lsh verify` deriving them again.
- `harness-cli`: the path dependency on `harness-cam`, `Hub::with_cam` in `main.rs`, `crates/harness-cli/src/job.rs` with `job import`, `job run`, `job recheck`, `job list`, `job show` and `job result`.
- The fixture job file.

Tests: `crates/harness-core/tests/job.rs` with a stand-in `CamEngine` that returns fixed outputs fast; `crates/harness-cam/tests/engine.rs` with the real engine; `crates/harness-cli/tests/job.rs` end to end with `lsh`.

Proof:

1. A CLI test imports the fixture, declares the tools, runs the job, and reads the result: every stage done, the findings and facts as the stored reports say, the tool check passed, the engine revision current.
2. Import refusals, each with its message: wrong format; an unknown wrapper field; wrong tenant; unknown revision; bad job, stock or fixture ids; unknown machine; unknown, dismantled or out-of-tolerance assembly; two library tools on one station; an assembly id that is also a typed tool; library tools with no spindle nose; a spindle nose whose first point is not at z 0; too many library tools; file too large. The same bytes imported twice. A customer is refused.
3. A maximum-size job file (1 MiB, a drill operation with many holes) imports, and its `job_imported` event stays under the line limit.
4. `job.run` with no shop configured is refused with its reason. A job whose divisions are over the grid cap is refused before compile. A refined-grid job and a high-subdivision job that the grid cap alone would have let through are refused on the work estimate, with the numbers in the message.
5. A bare manifest and a wrapper with only typed tools both run, and record the tool check as not applicable.
6. A stopped stage is recorded with its text.
7. In a core test, the stand-in engine returns a summary that says clean over a stored stage 5 report holding a blocking finding. The run is refused and nothing is recorded. A second test disagrees on `matched`, and is refused the same way.
8. No program text is stored by a run: after a run, no recorded artifact hashes to the program digest, so `lsh get-artifact` and the gateway's `artifact.get` with that digest both answer not found.
9. A command committed in the workspace while a run is planning does not void the run. A tool loaded on an unrelated assembly during a run leaves the run valid. A re-measure of one of the job's tools during a run refuses it with the library-changed reason. A run with the shop equal to the workspace tenant plans without holding the file lock: another write completes while it plans.
10. Two overlapping runs of one version both record a result; the second is not refused for an artifact the first stored.
11. `lsh verify` replays every job record; `job recheck` agrees; a tampered stored report is found by `lsh verify`; another tenant sees nothing.
12. The source digest test fails when a byte in `harness-cam`, `harness-cutting` or `harness-kinematics` `src/` (a subfolder file included) changes without a new `ENGINE_REVISIONS` entry, and when a revision number is reused. A change to `engine_revision.rs` alone does not need a new revision.
13. The largest result the finding cap allows is recorded, and its event stays under the line limit.

At the end of A1, jobs can be imported, run, rechecked and read through `lsh`. Nothing can be exported.

#### A2: records, the gate and export

Build:

- In core: `stock.rs` with the `StockId` and `FixtureId` ids and their records; the events `job_finding_accepted`, `job_approved`, `job_qualification_recorded` and `job_released`; the stock and fixture events in the shop.
- `gate.rs`: the `condition` field on `TenantMismatch` and `StaleOrMismatchedHash`, the kinds `PostedDialectMismatch` and `ReleaseRecordDigestFailed`, and `GateFailure::condition()`.
- The hub: the gate input builders; the checks before the gate; `CamEngine::post` and `release`; `job.export` under the locks, storing the program text, the release record, the evidence bundle and `gate.rs`'s `SetupSheet` (the full sheet comes in step C) with `job_released` in one commit; the `allowed` lists with `declare_stock` and `declare_fixture`.
- `harness-cli`: `job accept-finding`, `job approve`, `job qualify`, `job declare-stock`, `job declare-fixture`, `job gate`, and `job export` on `Request::Export` with the read-back digest.

Proof:

1. A CLI test imports the fixture, declares the stock, fixture and tools, records the four qualification steps and an approval as a named person, runs the job, reads the gate as passed, exports, and the written file's SHA-256 equals the result's program digest. After export, `lsh get-artifact` returns the program.
2. Before each of those records exists, `job gate` exits 3 and names the failing condition with its number, and lists a `declare_stock` or `declare_fixture` entry where the record is missing; `job export` is refused, and the chosen file is not created, or is left unchanged if it existed. No program artifact is stored by a refused export.
3. Each check before the gate refuses with its message: no shop; a result that stopped; an older job version; a superseded revision; a bare manifest; a job with a typed tool; a re-measured tool (library changed); an older engine revision with no agreeing recheck, then the same result exported after an agreeing recheck under the current revision; a re-posted program whose digest differs (forced through the stand-in engine); a profile axis longer than the shop machine's travel; a stock material not in the shop machine's materials; a `material_cutting` name that is not the stock material; a stock size mismatch over 0.01 mm.
4. Running again after a re-measure gives a new manifest digest, and the old approval no longer counts.
5. A result with a blocking finding needs an acceptance; an uncertain finding cannot be accepted; an acceptance with an empty reason is refused.
6. A staff actor who is not an approver is refused for accept, approve and qualify, each with its message.
7. Qualification refusals: a step out of order, a step recorded twice, an evidence digest that is not stored, a job with no shop machine. A qualification recorded for one shop machine does not count for a job on another.
8. A stopped result cannot be approved or exported.
9. Every `GateFailure` push site in `gate.rs` has a test that asserts its condition number. The existing `release_gate.rs` tests pass unchanged.
10. A `job.gate` answer for a passing result holds no program text: no line of the program appears anywhere in its JSON, and no artifact is stored by the read.

At the end of A, nothing is in the app. An export can pass only through `lsh`.

### Step B: the Mac app Jobs section

Build: `macos/App/JobStore.swift` (reads through the hub cache with tenant-keyed keys, writes through `perform`, a run on its own `HarnessClient` with its own `ProcessCancelToken`), `JobPages.swift` (list), `JobDetail.swift` (header and tabs), `JobSheets.swift` (import, accept finding, approve, record qualification step with an evidence file, declare stock, declare fixture, export with a save panel). In `macos/Harness.swift`: every `lsh job` client call. In `macos/HarnessModels.swift`: the JSON models and drafts, including the stock and fixture drafts. Navigation in both lists, Command-9, routes, breadcrumbs, Activity titles. `scripts/test_mac_app.sh` passes the fixture job file to the smoke test.

The list, Declaration, Run and Tools tabs, import, Run, Stop and Recheck can be built on A1. Accept finding, the Gate tab, its sheets and Export wait for A2.

Proof:

1. `bash scripts/build_mac_app.sh` and `bash scripts/test_mac_app.sh` pass. The smoke test's job flow drives every job client call against the packaged `lsh`: import, run, result, accept, approve, qualify with an evidence file, declare stock and a fixture, gate, export to a scratch file whose digest matches; a refusal for each sheet, shown as the hub's text; a run stopped by its cancel token records nothing, and a read on another client during the run is not stopped.
2. Looked at on screen, by clicking the real buttons in a foreground window: the list (empty and filled), each tab, each sheet, a refusal in a sheet, the success banner, in Studio light and dark; the list and a job page in the other five themes; the nine navigation items at the 1080 by 680 minimum in the top tabs and rail shells. Each look is listed in the docs with what was seen and what was not.

At the end of B, an export can pass from the app only if the cutters, holders and tool capacity the tools need were made with `lsh`.

### Step C: the setup sheet

Build: `CamEngine::sheet` in `harness-cam` (stock size, the planned work offset, fixtures in their declared frames, operations with key settings and time per operation); the `job.setup_sheet` read in core (the result's library values with the current values and the "changed since run" flag, records, hashes, `sheet_digest`); `job.export` building and storing the full sheet in place of `gate.rs`'s `SetupSheet`; after release, `job.setup_sheet` returning the stored sheet; `lsh job setup-sheet`. In the app: the Setup sheet tab, a print layout, Print and Save as PDF through `NSPrintOperation`.

Proof:

1. Rust tests on the fixture: stock 40 by 30 by 12 mm and its material from the record, beside the manifest's cutting material name; the planned work offset origin and axes, and the rule to match it; part origin at the stock's lower corner; each fixture's corners in its declared frame with the frame named, and a part-frame fixture converted; the total time equals the plan's estimated cycle time and the sum of the operation times; tool rows carry station, stick-out, holder, declared gauge length, and the run-time measured length and status; after a re-measure, the run-time values are unchanged, the current values differ, and the "changed since run" flag is set; the sheet says "Not released" before a release; after release the read returns the stored sheet, whose `sheet_digest` equals that of the artifact `job_released` names; the same inputs give the same `sheet_digest`.
2. The smoke test reads the sheet through the client before and after release.
3. Looked at on screen: the tab in Studio light and dark, and a PDF saved from it, which prints black on white from both.

At the end of C, cutters, holders and tool capacity still need `lsh` unless D is in.

### Step D: the tool forms

Build: in `macos/HarnessModels.swift`, drafts for cutter, holder (with its body rows), capacity and cutting data, each producing the exact spec JSON, and an evidence option on the measure draft; in `macos/Harness.swift`, the client calls; in `macos/App`, the four sheets, the evidence chooser in the Measure sheet, and the practice picker. Remove the "`lsh` only" text in the Tools section.

Proof:

1. The smoke test checks each draft's spec JSON and problems exactly, then sends each form's command against a real hub with one refusal each, and a measurement with evidence whose digest the tool's page then shows.
2. Looked at on screen: each sheet, and a refusal in one, in Studio light and dark.

At the end of D, with A to C in, a person can go from an empty tool library to an exported program in the app alone.

## Limits

These would hold for what is designed here.

- **The gate governs the hub's interfaces, not the disk.** Files under the data root are outside it. The stored plan is a full toolpath, and anyone with the data root and the engine could post it themselves. After release the program is an ordinary artifact.
- **The engine revision covers three crates.** It does not cover `harness-core`. A change there that alters the engine's output without changing a digest is not caught.
- **The work estimate is a proxy.** It bounds cells, moves and subdivisions, and the metal the force checks look for, not seconds. The metal's part is counted from the planned moves: each place looked at along a move, and each earlier cut near it. On 2026-12-22 twelve jobs of up to 17,204 moves, with steps down to 0.02 mm, took 0.5 to 1.7 of the time it gives at 3.9 ns a unit, in a release build on a shared Linux machine. A 98 mm square pocket cut with a 6 mm cutter in 0.02 mm steps counts 3.2e9, under 3% of the cap, and the count grows about four times for each halving of the step. The cap comes from measured runs of face jobs on one Mac, one of them while other tests ran. Pocket, contour and drill jobs were not measured. A debug build is about 13 times slower.
- **No conflict record.** Condition 1 counts conflicts as 0, because the hub records no conflict between part requirements.
- **Unconfirmed requirements block release.** A requirement nobody confirmed counts as open.
- **Shop records are stamped with the job's tenant.** The gate requires one tenant. The `job_released` event and the stored released sheet name the shop tenant, and the sheet names the record digests; the engine's evidence bundle names neither.
- **"Released" on the list and the sheet is a record, not the gate now.** `job.list` says `released`, and the Setup sheet tab shows RELEASED, once a release is recorded, even if the gate fails now (a tool unloaded since). Only the Gate tab's headline gives the gate's state now. The clock refusal is not in `allowed`: Export is offered, and the hub refuses with its text.
- **A release time is the hub's clock.** Export refuses when the clock reads earlier than an approval or acceptance the release rests on. It cannot tell a clock that is wrong but later.
- **Two machine profiles, tied by checks only.** The job file names a shop machine; the manifest embeds a kinematics profile. Export checks that the profile's axes fit the shop machine's travel and that the material is one the machine takes, and qualification is keyed to both. Nothing proves the kinematics profile describes that machine.
- **Qualification is attestation.** Each step is a named person's statement with a stored file. The hub checks the order and that the file is stored, not what it shows. No decoder test suite exists for the hub to run for step 1.
- **The work offset is planned, not measured.** The sheet prints the planned offset; the person at the machine must match it.
- **A station is the tool number.** The job file states it; the tool check compares it with the loading.
- **The spindle nose comes from the job file.** No machine record holds it.
- **No stiffness in the library.** Deflection is checked only where the job file gives structural sections.
- **Only the first tool's assembly is used for the gouge and leftover comparison** in `harness-cam` today.
- **Findings per result are capped** by the event line limit. A result with more than the cap has counts only, cannot be accepted finding by finding, and so cannot be released.
- **Time is a model estimate.** It leaves out tool changes, spindle ramp, probing and operator steps, and was never checked against a machine.
- **A sheet before release is not a record.** It is built at read time from the result, the manifest and the library now. Its digest changes when a tool's values change. Nothing stores it.
- **The printed sheet is as legible as A4 allows.** The digests at the foot are 6.3 pt monospaced text. A long job prints on more pages, and a table may break across a page.
- **No progress.** A run shows elapsed time only. Stop ends it and records nothing.
- **Only Stop cancels a run.** If the app process ends during a run, the `lsh` child goes on and the hub records the run when it finishes. This was seen when the test copy was killed with `kill` during a run: `pgrep` showed the `lsh job run` process still running, and the job later showed a clean result. Quitting with Command-Q was not tried.
- **Phase 4 limits of `harness-cam` stand:** the tool axis is +Z, four 3-axis strategies, ISO dialect only, no coolant, canned cycles, arcs or dwell, no check against a real controller.
- **Compile stops at the first problem**, so an imported job with several mistakes shows one at a time.
- **Every edit means a full run.** Any change gives a new manifest digest, and verification is most of the cost.
- **Evidence is two hub commands.** The Measure sheet stores the file, then sends the measurement with its digest. If the hub refuses the measurement, the stored file stays in the shop and nothing names it. Storing the same file again gives the same digest.
- **The tool forms check syntax only.** Which kinds take a corner radius, point angle or tip diameter, and how many body rows a holder has, come from the hub's `forms` facts; the hub still decides when the command is sent. A tip field hidden for a kind is not sent.
- **The work cap does not bound a tiny grid.** The cap is cells times moves times subdivisions. With a grid of a few cells and few subdivisions, a job of up to about 6e10 moves passes the cap and is planned in full, and its run time and memory were not measured. No sample job comes near this. A cap on the moves alone would close it; it is not built ([open question 3au](14-open-questions.md#for-mario)).
- **The move bound can refuse a job the work cap would allow.** When the bound on the moves puts the run over the cap, the job is refused without planning, and the bound can be up to about 3.7 times the moves the plan would have (measured on 220 operations). So a job whose planned work is between about a quarter of the cap and the cap may be refused. The refusal gives the bound's numbers, and a coarser step-over, a larger step-down or a coarser grid brings it under.
- **Run shows the newest result.** Pressing Run clears a result picked in History or the Result picker, so the page shows what the run records.
- **The practice picker is not filtered.** It lists every practice in force in the shop, whatever the cutter, material or machine. The hub checks the one named.

## Not built

| Piece | Depends on |
|---|---|
| Acceptances, approvals, qualification steps and releases in the job page's History tab (they are on the Gate tab) | A small change to the tab |
| The job screens looked at in the five themes other than Studio, and at the minimum window size | Nothing |
| Key settings per operation and a fixture's frame on the Declaration tab | A small change to `job show` and the tab |
| A form-based job editor | Out of scope here; planned in [job editor](22-job-editor.md) and built in PR 99 |
| A 3D viewer, feed optimisation | Out of scope |
| Sending a program to a machine | Phase 5 and the device ladder |
| MCP and HTTP job tools | A decision to expose jobs to agents through the gateway |
| Autonomy levels A2 and A3 for jobs | Proven run and inspection records, phase 5 and 7 |
| A spindle nose and kinematics profile per shop machine | A decision on where machine geometry lives in the hub |
| A conflict record for part requirements | A design for recording conflicts |
| Progress and cancel inside the engine | A change to `harness-cam`'s stage functions |
| The engine's evidence bundle naming the shop tenant and the shop record digests (the event and the released sheet name them) | A change to `harness-cam`'s `EvidenceBundle` and a new engine revision |
| A decoder test suite the hub runs itself for qualification step 1 | A fixed suite of test programs per profile and post ([decision 17](#decisions-for-mario)) |

## Decisions for Mario

Each has a default that holds until Mario says otherwise. They are also listed in [open questions](14-open-questions.md#for-mario).

| # | Decision | Default |
|---|---|---|
| 1 | Where do jobs live: the workspace tenant beside the part, or the shop tenant beside the tools? | Workspace. The revision, geometry evidence, requirements and named persons are there. The shop is read for tools, stock and fixtures |
| 2 | Where do qualification steps live? | The job's tenant, because the gate requires it and the profile qualified is embedded in the manifest. The alternative is the shop tenant, shared by every tenant, stamped like the shop records |
| 3 | Who may record a qualification step, and may the app offer it before phase 5 qualifies the first machine? | A named person, with a stored evidence file for each step, in strict order. Offered in the app. Before phase 5 there is no machine to qualify, so no step should be recorded for real work |
| 4 | May a job with a typed tool (not from the library) be exported? | No. It can run and be checked; condition 7 always fails for it |
| 5 | Is a failed run recorded? | Yes. A stopped stage is evidence too |
| 6 | Who may accept a finding and approve a release? | A named person: an approver in the tenant's sourcing policy |
| 7 | Which autonomy levels are offered for jobs? | A1 only: a named person approves every release |
| 8 | May an older job version, or a job for a superseded revision, be exported? | No |
| 9 | Must the manifest's stock size match the stock record? | Yes, within 0.01 mm, or export is refused |
| 10 | How long may a run take, and how is it stopped? | A grid cap and a work estimate cap (cells times moves times subdivisions, twice), set by measurement so the largest allowed job takes at most 10 minutes in a release build; a Stop button that ends `lsh` |
| 11 | May the setup sheet be shown and printed before release? | Yes, built live and marked "Not released: do not run" on every page. After release the stored released sheet is shown |
| 12 | Where does a library tool's spindle nose and stiffness come from? | The job file, until a machine record holds them |
| 13 | Is a bare manifest, with no wrapper, accepted? | Yes. It can run, but never export |
| 14 | Should job commands be staff only and off the gateway? | Yes |
| 15 | Does a part requirement nobody has confirmed block release (condition 1)? | Yes, it counts as open. Intake creates unconfirmed requirements, so a part read from a request cannot be released until a person confirms every one |
| 16 | Is the G-code text stored before release? | No. The hub keeps its digest and the reports; export makes the text again from the stored plan and requires the same digest |
| 17 | Is qualification step 1 (decoder agreement) a person's attestation, or a decoder suite the hub runs? | An attestation with a stored file, like steps 2 to 4. A hub-run suite is not built |
| 18 | Does a change of engine revision void a result for export? | Yes, unless a recheck under the current revision agreed |
| 19 | Must the shop machine fit the manifest's kinematics profile and the stock material? | Yes: axis spans within the machine's travel, the stock material in the machine's materials, and the cutting material name equal to the stock material. Qualification counts only for the shop machine it was recorded on |
| 20 | May a job run or export with no shop configured? | No. Both are refused with a reason |
| 21 | The toolpath tab's choices | The fourteen numbered in [decisions on the toolpath tab](#decisions-on-the-toolpath-tab) |
| 22 | How is a stop the engine words in its own terms shown? | The hub turns the texts it knows (today: an operation whose tool would leave a machine axis's travel, or a pose the machine cannot reach) into a plain sentence when it is read (`crates/harness-core/src/job/plain.rs`), by reading the engine's text, since the engine's source is hashed into its revision. The stored record keeps the engine's words, which the read gives beside the sentence and the Run tab shows on hover. A text it does not know is shown as the engine wrote it. The cost: if the engine's wording changes, the sentence falls back to the engine's words until this is changed with it |
| 23 | Where does a person who only machines parts declare approvers? | On the Gate tab: Declare approvers… opens the sourcing policy's form in a sheet when no policy is declared. Once one is, only a person it names may change it, so the tab names those people instead of offering a form that would be refused. Machining approvals stay in the sourcing policy (decision 6); this is a route to it, not a second list |
| 24 | Does that sheet fill in offer validity and GST when no policy exists? | No. The form says nothing in it has a default and that 30 and 15 are examples, so the fields start empty with those as placeholders. The approvers field, left empty, names the person acting, as on the Sourcing tab |
| 25 | How does the app know an action is done, or that the reader needs declaring as an approver? | From the hub, never from the reason's words: `done` on each `allowed` entry (for approval, done means this person has approved) and `reader_is_approver` and `approvers` (null when no policy is declared) on the gate read. While the reader is not an approver and a named person's act is still listed and not done, Declare approvers… shows with no policy, and a line naming the approvers with one. Finding acceptance is never marked done |
| 26 | Where is Inspect offered from the gate? | Only while condition 2 fails because the revision was never inspected, as a button that opens the part's page (its latest revision). A failed inspection is not offered there |
| 27 | How are release times shown on screen? | In the app's local date format: every RFC 3339 UTC time in the hub's sentence is shown in local time on the Gate headline, the Setup sheet tab's release line and the Jobs list, with the UTC sentence on hover. The stored and printed sheet keep UTC |
| 28 | Must the inspected part fit the job's finished part envelope? | Yes, or export is refused: the check before the gate Part size, right after Stock size. Each of the part's three sizes, sorted largest to smallest, lies between the inner and outer box sizes at the same place in that order, within 0.01 mm, and the outer box is at most 0.1 mm larger than the part. A job for a first setup, which leaves stock for a second, therefore declares the finished part's envelope with `check_leftover` off. Sorting makes it blind to which way the part is turned, so any swap of axes of a true fit passes; it also means a part that fits only when turned in a way the setup does not hold still passes. Both boxes apply whatever `check_leftover` says. No inspection, or a failed one, leaves it not checked, which also blocks export, and condition 2 names the cause. A passed inspection that gives no usable size fails it, with "Inspect the part again", because no other check would fail |
| 29 | Does the job editor say so before the job is recorded? | Yes. When the part's latest inspection passed and the draft's envelope does not fit it, the gate's sentence is placed on the Finished part envelope section, and like every editor problem it must be fixed before the draft can be recorded. `lsh job import` of a file made by hand is not refused for it; the gate refuses its export. With no passed inspection the editor says nothing about the size |
