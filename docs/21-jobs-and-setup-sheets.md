---
title: "Harness: jobs and setup sheets"
status: Design only; decisions pending
last_updated_utc: "2026-12-12"
---

# Jobs and setup sheets: spec and plan

A job is one machining job file: the `harness-cam` job manifest for one part revision, written by an agent or exported from elsewhere. This page plans how jobs become hub records, how the hub runs the CAM pipeline on them, how the release gate decides whether G-code may leave, and how the person sees and acts on all of it in the Mac app. It also plans the setup sheet for the person at the machine, and the Mac app forms for the tool records that are `lsh` only today.

**Status: design only. Nothing on this page is built.** It was written on 2026-12-12 from the documents and code on `main` at `d85ba19` (the merge of the tool management work), read in the worktree for branch `feat/jobs-mac-app`. The `harness-cam` and `harness-cutting` tests (14 and 20 passed) and the run times quoted below come from a mapping pass on 2026-12-12 at that commit: the times were measured in a throwaway probe crate outside the repository, which called the `harness-cam` stages directly. Neither was repeated by the writer of this page. No design decision here is final until Mario approves it. Each [decision below](#decisions-for-mario) has a default that holds until Mario says otherwise.

Mario works only through the Mac app. `lsh` is the engine the app calls and the surface for agents and tests. So every action a person takes on this page has a place in the app, and the app decides nothing: every verdict, reason, number and allowed action comes from the hub as JSON.

Nothing on this page talks to a machine. The only file of G-code that leaves the hub is one the person chooses with a save panel, and only after the release gate passes. The gate has no bypass.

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
9. Declare stock and fixture records, and use the tool forms that are `lsh` only today: define a cutter, define a holder, declare tool capacity, record cutting data, and attach evidence to a measurement.

Not in this plan: a form-based job editor, any 3D viewer, feed optimisation, machine connection, and MCP or HTTP tools.

## The gap today

| What exists | Where | What it lacks |
|---|---|---|
| The job manifest, stages 1 to 8, and the release gate, as pure functions | `crates/harness-cam` (`manifest.rs`, `plan.rs`, `verify.rs`, `post.rs`, `decode.rs`, `gate.rs`) | Any caller. No crate depends on `harness-cam`, and `lsh` has no CAM command |
| The gate's evidence inputs as typed structs | `crates/harness-cam/src/gate.rs` | Any hub source. Nothing builds revision clearance, geometry evidence, qualification, shop records, acceptances or approvals from hub state |
| A setup sheet | `gate.rs` (`SetupSheet`) | It exists only after the gate passes, and holds no stick-out, holder, measured length, stock material, work zero position or time per operation |
| A bridge from a library tool assembly to a manifest tool | `ToolDeclaration::from_library` (`manifest.rs`), fed by `ToolingState::engine_tool` | Any record that says which manifest tool is which assembly. Tool number and station are not tied |
| A tool check for a list of assemblies | `tooling.check_job` (`crates/harness-core/src/tooling/lookup.rs`) | A job to check. Nothing in the pipeline or the gate calls it |
| The Mac app's Tools section | `macos/App/Tool*.swift` | Forms to define cutters and holders, declare capacity, record cutting data, attach evidence |
| Printing | Nowhere in `macos/` or `lsh` | Any print or PDF path |

There is no JSON job manifest in the repository. The one sample is the Rust function `sample_facing_manifest()` in `crates/harness-cam/tests/common/mod.rs`.

## Design rules

1. **The hub runs the pipeline and records what it found.** The app and agents do not run stages and hand in results. The hub calls the engine in process, stores every stage output as an artifact, and records the digests.
2. **A result is tied to exact bytes.** Every pipeline result names the resolved manifest digest, the program digest, each report's digest, the tool library state it used, and the engine's name and version. Change any of them and the result no longer counts.
3. **The hub checks what it can, and can repeat the rest.** It checks the digest chain itself. It cannot re-run the engine on replay, so a recheck command re-runs it on demand and compares.
4. **The gate has no bypass.** Export calls `export_release` with evidence the hub builds from its own records. There is no force option on any command, read or form.
5. **The app decides nothing.** State words, condition titles, condition numbers, finding text, formatted numbers and which buttons are allowed all come from Rust.
6. **No defaults.** A station, a spindle nose, a stock size or a structural section is stated or it is absent. An absent value is not filled in.
7. **Nothing is edited in place.** A new job file with the same job id is a new version. A new stock or fixture is a new id.

## Where the pipeline runs

`harness-cam` depends on `harness-core`, `harness-cutting` and `harness-kinematics`. `harness-core` depends only on `harness-kinematics`. So the hub, which is in `harness-core`, cannot call `harness-cam`: that would be a Cargo cycle. The pattern the hub already uses for the geometry worker fits:

1. `harness-core` defines a trait, `CamEngine`, in a new module `crates/harness-core/src/job/engine.rs`. Its inputs and outputs are bytes and types that core owns.
2. `harness-cam` implements it as `LocalCamEngine` in a new module `crates/harness-cam/src/engine.rs`. It calls the stage functions one by one, not `execute_cam_stages`, so that a stage that stops still leaves the outputs of the stages before it.
3. `harness-cli` gains a path dependency on `harness-cam`. It is a workspace crate whose own dependencies are already in the workspace, so no external crate is added. `main.rs` wires `Hub::with_cam(...)` next to `with_geometry`.
4. The Mac app gets it with no change to its build, because `scripts/build_mac_app.sh` builds `-p harness-cli` and bundles `lsh`.

The trait:

| Method | Does | Cost |
|---|---|---|
| `name()`, `version()` | `harness-cam` and its crate version, recorded on every result | None |
| `read(job file bytes)` | Parses the manifest and returns a `ManifestSummary`: tenant, job id, revision, machine profile id and version, dialect and post version, stock, fixture, tool and operation ids, and display rows for the declaration | Milliseconds |
| `resolve(manifest bytes, library tools)` | Adds the library tools to the manifest with `ToolDeclaration::from_library` and returns its canonical bytes | Milliseconds |
| `run(resolved bytes)` | Stages 1 to 8. Returns every stage output as bytes, the digests, the findings, the stage that stopped (if any) with its error text, and a summary with the cutting numbers and time per operation | Seconds to minutes |
| `release(input)` | Rebuilds the compiled manifest from the stored bytes (compile takes about 1 ms), reads the stored reports, and calls `export_release` | Milliseconds |
| `sheet(resolved bytes, plan bytes)` | The engine part of the setup sheet ([below](#the-setup-sheet)) | Milliseconds |

The gate's evidence structs (`RevisionClearanceEvidence`, `GeometryCheckEvidence`, `FindingAcceptance`, `QualificationRecord`, `ShopInventoryRecords`, `ReleaseApproval`, `AutonomyPolicy` and its parts) and `GateFailure` use only core types. They move to a new module `crates/harness-core/src/job/release.rs`, and `harness-cam`'s `gate.rs` re-exports them under the same names, so its API and its tests do not change. The hub then builds the real structs, and nothing crosses the crate boundary as hand-written JSON. The module is not named `gate`, because `harness_core::gate` is the product maturity gate.

### What a run costs, and where it waits

Measured in the probe, release build, on this Mac: the sample facing job (37 moves, grid 16 by 12 by 6) runs stages 1 to 8 in about 0.4 s. A 100 by 80 by 20 mm face job with 373 moves took 48.5 s at a grid of 100 by 80 by 20, and 268 s at 200 by 160 by 40. Stage 5 verify and stage 8 re-verify take nearly all of it. The debug build is about 13 times slower. Memory was not measured. Pocket, contour and drill jobs at scale were not measured.

The engine has no progress report and no cancel. So:

- **The run happens outside the tenant's file lock.** `job.run` takes the shop-bound path the quote commands use (`run_shop_bound` in `hub.rs`), which plans before it takes the file locks. Other `lsh` calls on the tenant do not wait for a run. This answers [open question 3af](14-open-questions.md#for-mario) for jobs only.
- **No retry.** The shop-bound path plans twice when the shop changed. For `job.run` it plans once. If the shop's tooling, stock or fixtures changed during the run, the result is refused: "The tool library changed while the job ran. Run it again."
- **Another command does not void a run.** The shop-bound path refuses when the tenant's sequence moved. A run's events name only the job version, the revision and artifacts, none of which can be removed. So for `job.run` the commit checks the events again against the state at commit time, through the usual `check_limits` and `apply_entry` on a cloned state, and does not refuse on the sequence alone.
- **A work cap.** The hub refuses a manifest whose stock grid is larger than a cap, before running it. The cap is set in step A by measurement, so that the largest allowed job finishes within 10 minutes in a release build on an Apple silicon Mac ([decision 10](#decisions-for-mario)). The refusal states the grid size and the cap.
- **Stop.** The app passes a `ProcessCancelToken` to this one call and shows a Stop button. Stop ends `lsh`. Nothing is written to the log before the commit, so a stopped run records nothing; at most it leaves unreferenced artifacts, which are harmless. This answers [open question 3t](14-open-questions.md#for-mario) for job runs only.

## The job file

`JobManifest` refuses unknown fields. The shop machine, the spindle nose and the library tools are not manifest fields, so the job file wraps the manifest:

```json
{
  "format": "lightspeed-job-1",
  "machine": "example-mill",
  "spindle_nose_mm": [{"z_mm": 0, "radius_mm": 24}, {"z_mm": 20, "radius_mm": 24}],
  "library_tools": [
    {"assembly": "em10-a", "station": 1, "structural_sections": [{"length_mm": 16, "diameter_mm": 8, "youngs_modulus_gpa": 600, "poissons_ratio": 0.22}]}
  ],
  "manifest": { "tenant": "workspace", "job_id": "face-plate-01", "revision": "…", "tools": [], "operations": [ … ], … }
}
```

| Field | Rule |
|---|---|
| `format` | Exactly `lightspeed-job-1` |
| `machine` | A machine profile declared in the shop. Used for the tool check. It is not the manifest's `machine_profile`, which is a kinematics profile embedded in the manifest |
| `spindle_nose_mm` | The spindle nose profile from the gauge line, as `ToolingState::engine_tool` needs. Required when `library_tools` is not empty |
| `library_tools` | Each entry names a tool assembly and the station (tool number) the job expects. `structural_sections` is optional, because the library holds no stiffness. Without it, an operation with `max_deflection_mm` is refused at compile |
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
| **Finding acceptance** | Workspace | A named person accepts one blocking finding of one manifest, with a reason | Bound to the manifest digest and finding id, as the gate requires. An uncertain finding cannot be accepted |
| **Release approval** | Workspace | A named person approves one manifest and program | Bound to the manifest digest and program digest |
| **Qualification step** | Workspace | One of the four steps for one machine profile id, version and digest, dialect and post version, with an evidence artifact | Steps in strict order 1 to 4. Named person only |
| **Release** | Workspace | The gate passed and the program was written to a file | Stores the release record, evidence bundle and setup sheet as artifacts. Recorded each time it is exported |
| **Stock** | Shop | A blank: material, shape and size | Immutable. A changed blank is a new id |
| **Fixture** | Shop | A piece of workholding: kind and description | Immutable, as for stock |

### Job

Event `job_imported`: `job`, `version` (the job file's artifact digest), `revision`, `machine` (or none), the library tool list, the manifest summary from `read`, and the importer and time from the event. Recording the same bytes again is refused ("this version is already imported"). The job's part is the revision's part.

### Pipeline result

Event `job_pipeline_recorded`. Its content, hashed to give the result id:

| Field | What it holds |
|---|---|
| `job`, `version`, `revision` | What was run |
| `manifest` | The resolved manifest digest. It equals the digest of the stored canonical bytes, because `harness-cam` takes the manifest digest as SHA-256 of those bytes |
| `library` | For each library tool: assembly, expected station, the assembly record digest, the cutter and holder definition digests, and the latest measurement's position and time. Plus `library_digest`, the canonical digest of that list |
| `tool_check` | The `check_job` answer at run time, with the expected stations: passed, and each tool's reasons. A tool need not be loaded to run |
| `engine` | Name and version |
| `stages` | For each of compile, plan, verify, post, decode, compare and re-verify: done or not, and its output artifact |
| `stopped` | The stage that stopped and its error text, or none |
| `digests` | Plan, verification, program, agreement and re-verification digests, each where its stage ran |
| `facts` | Stage 5 and stage 8 simulation completed, decode matched, re-verification agreed, estimated cycle time |
| `findings` | Every finding from stage 5 and stage 8: id, stage, severity, code, operation and move, up to a cap; beyond it, counts only ([limits](#limits)). Step A sets the cap so that the largest possible event, with the library list and stages, stays well under the 256 KiB event line limit |
| `summary` | An artifact with finding detail text, cutting numbers and time per operation, volumes and the tolerance floor |

Artifacts stored with it: the resolved manifest (canonical JSON), the plan, the stage 5 bundle, the posted program text (its artifact digest equals the program digest, which is SHA-256 of the text), the decoded program, the agreement report, the stage 8 report and the summary.

### Recheck, acceptance, approval, qualification, release

| Event | Fields |
|---|---|
| `job_pipeline_rechecked` | Result, engine name and version, agreed, and each digest that differed |
| `job_finding_accepted` | Result it was read from, manifest digest, finding id, reason. The person and time are the event's |
| `job_approved` | Result, manifest digest, program digest |
| `job_qualification_recorded` | Machine profile id, version and digest, dialect id, post version, step (1 to 4), evidence artifact, note |
| `job_released` | Result, release digest, program digest, and the artifacts for the release record, evidence bundle and setup sheet. No file path is recorded |

The gate wants times as UTC text. The hub writes the event's time in RFC 3339 form.

### Stock and fixture

| Record | Fields |
|---|---|
| Stock | `material` (required text); `shape`: `{"kind": "box", "size_mm": [x, y, z]}` or `{"kind": "round_bar", "diameter_mm": d, "length_mm": l}`; optional `supplier`, `note` |
| Fixture | `kind`: `vise`, `clamps`, `fixture_plate`, `chuck` or `other`; `description` (required text); optional `note` |

Ids follow the hub's id rule. A manifest's `stock.record_id` and fixture `record_id`s must follow it too, or import is refused, because they could never match a record.

## What the hub checks before it records a result

When it plans `job.run`, before calling the engine:

1. The job and version exist. The revision is still recorded in this tenant.
2. Each library tool resolves against the shop as it is now ([below](#how-library-tools-are-resolved)). A tool that cannot be resolved refuses the run with the hub's reason.
3. The stock grid is within the work cap.

After the engine returns, before recording:

1. The resolved manifest's digest equals SHA-256 of the bytes about to be stored.
2. The program digest equals SHA-256 of the program text about to be stored.
3. The digest chain holds. The hub reads only the digest fields of each stored report (`manifest_digest`, `plan_digest`, `verification_digest`, `program_digest`, `agreement_digest`, `stage5_verification_digest`, `reverification_digest`) and checks each names the one before it. This reads field names; it judges nothing.
4. Finding ids are unique and every severity and code is one of the known words.

On replay, `check` cannot call the engine. It checks that every named artifact is recorded in the tenant, that the manifest and program artifact digests equal the recorded digests, that the result id is the digest of its content, and that the job and version exist. `lsh verify` re-hashes every stored artifact. `job.recheck` runs the engine again on the stored manifest and records whether every digest agreed. The pipeline is deterministic, so a disagreement means the engine or its inputs changed.

## How library tools are resolved

1. For each library tool, the hub refuses an unknown or dismantled assembly itself (`engine_tool` does not check dismantling). Then it builds the engine tool with `ToolingState::engine_tool(assembly, spindle nose)` on the shop's state, which refuses an assembly whose latest measurement is outside its tolerance, with the tooling module's reason word for word. An assembly never measured resolves with no measured gauge length; the tool check then reports it as not usable.
2. `CamEngine::resolve` turns each into a `ToolDeclaration` with `from_library`, using the job file's station as the tool number and adding the job file's structural sections if given. It refuses a library tool whose assembly id is also a typed tool in the manifest, and two tools on one station.
3. The resolved manifest is what runs. Its digest is the job's identity for everything after: the result, acceptances, approvals and the gate.

`from_library` copies the latest measured gauge length into the declaration. So re-measuring a tool changes the resolved manifest and its digest. That is intended:

- **A re-measure voids the result for release.** At export the hub resolves again from the current library. If the digest differs from the result's, export is refused: "The tool library changed since this result: em10-a was measured again. Run the job again." No extra pinning is needed.
- **A re-measure voids acceptances and approvals.** The gate binds both to the manifest digest. The person accepts and approves again on the new result. The Gate tab says why.

The tool check (`check_job`) runs at run time and is recorded, but does not refuse: a job can be simulated before its tools are loaded. At export it runs again, and a tool that does not pass is left out of the gate's shop records, so condition 7 fails for it ([below](#the-release-gate-and-export)).

A typed tool (in `manifest.tools`, not from the library) runs, but has no shop record, so condition 7 always fails for it. A job with a typed tool can be checked but never exported ([decision 4](#decisions-for-mario)).

## The release gate and export

### Where each gate input comes from

| # | Condition ([safety and release](09-safety-and-release.md#the-release-gate)) | What the hub builds the input from |
|---|---|---|
| 1 | Revision clear | `RevisionClearanceEvidence` from the workspace: requirements of the part not yet confirmed count as open blocking requirements; unanswered questions on the part count as open questions; conflicts are 0, because the hub has no conflict record ([limits](#limits)) |
| 2 | Geometry passed | `GeometryCheckEvidence` from `latest_check(revision, "geometry.inspect")`: its evidence id and `passed`. None recorded is a failure |
| 3 | Manifest compiled and intact | The stored resolved manifest, compiled again by `release`, which also re-checks its canonical bytes |
| 4 | Verification passed | The stored stage 5 and stage 8 reports, and every `job_finding_accepted` for this manifest digest |
| 5 | Program decoded and matched | The stored program text, agreement report and stage 8 report. The gate re-hashes the text |
| 6 | Machine and post qualified | `QualificationRecord` from the qualification steps recorded for this manifest's profile id, version and digest, dialect id and post version |
| 7 | Tool, stock and fixture records exist | `ShopInventoryRecords` from the shop: a library tool is included only if `check_job` passes for it on the job's machine at its expected station; stock and fixtures by id with their record digests |
| 8 | Approvals | Every `job_approved` for this manifest and program digest. Autonomy is fixed at A1 ([decision 7](#decisions-for-mario)) |

The gate refuses any evidence record whose tenant is not the manifest's. The shop records for condition 7 are built from the shop tenant and stamped with the job's tenant. The evidence bundle stored on release names the shop tenant and the record digests, so the stamp is traceable ([limits](#limits)).

### Hub checks before the gate

These are not in `export_release`. The hub refuses export when any fails, and the gate answer lists them beside the eight conditions:

| Check | Refused when |
|---|---|
| Finished | The result stopped before stage 8, so there is no program |
| Latest version | A newer version of the job was imported |
| Latest revision | A newer revision of the part was recorded |
| Library unchanged | Resolving again gives a different manifest digest |
| Stock size | The manifest's outer stock box (or round bar diameter and length) differs from the stock record's size by more than 0.01 mm ([decision 9](#decisions-for-mario)) |

### The answer, condition by condition

`GateFailure` carries no condition number, and two of its kinds (`tenant_mismatch`, `stale_or_mismatched_hash`) belong to a condition by their `component` text. Step A adds `GateFailure::condition()` in Rust, with a test that covers every kind and every component the gate emits. The answer gives each condition its number, title from [safety and release](09-safety-and-release.md#the-release-gate), passed or not, and its failures. The app shows them in order and maps nothing.

### Export

`lsh job export <result> --out <file>` uses the CLI's existing export path (`Request::Export` in `main.rs`): the file is opened before the hub is asked, without emptying it; a refusal leaves an existing file untouched and removes a file it created. The hub runs the checks above, builds the gate inputs and calls `release`. On a pass it stores the release record, evidence bundle and setup sheet as artifacts, records `job_released`, and returns the program text, which the CLI writes. The CLI then reads the file back and reports its SHA-256 beside the program digest. On a refusal it returns `ok: false` with every failure, and no G-code is written anywhere.

There is no flag, read, form or environment variable that skips a check. The release record is deterministic: the same inputs give the same release digest.

## Commands and reads

All are staff only. Customers are refused, like tooling. None is on the gateway. Each returns the standard [result shape](04-tools-and-agent-loop.md#result-shape).

| Command | `lsh` form | Tenant | Who |
|---|---|---|---|
| `job.import` | `lsh job import <file>` | Workspace | Staff |
| `job.run` | `lsh job run <job> [--version <digest>]` | Workspace | Staff |
| `job.recheck` | `lsh job recheck <result>` | Workspace | Staff |
| `job.accept_finding` | `lsh job accept-finding <result> <finding> --reason <text>` | Workspace | Named person |
| `job.approve` | `lsh job approve <result>` | Workspace | Named person |
| `job.qualify` | `lsh job qualify <result> --step <1-4> --evidence <digest> [--note <text>]` | Workspace | Named person |
| `job.export` | `lsh job export <result> --out <file>` | Workspace | Staff |
| `job.declare_stock` | `lsh job declare-stock <id> <spec.json>` | Shop | Staff |
| `job.declare_fixture` | `lsh job declare-fixture <id> <spec.json>` | Shop | Staff |
| `job.list` | `lsh job list` | Workspace | Staff |
| `job.show` | `lsh job show <job> [--version <digest>]` | Workspace | Staff |
| `job.result` | `lsh job result <result>` | Workspace | Staff |
| `job.gate` | `lsh job gate <result>` | Workspace | Staff |
| `job.setup_sheet` | `lsh job setup-sheet <result>` | Workspace | Staff |

Which commands see the shop: `job.run` and `job.export` take the shop-bound path (`records_shop_bindings`), so the shop cannot change between the hub's checks and the commit; `job.export` re-resolves the tools, runs `check_job` and reads the stock and fixture records. `job.result` (the tool check now), `job.gate` and `job.setup_sheet` read a shop snapshot (`reads_shop`). The shop comparison at commit covers tooling, stock and fixtures as well as the price book and machine profiles.

A named person is an approver in the tenant's sourcing policy, the only list of named persons the hub has. The app can declare that policy in Settings. `job.qualify` takes the machine profile id, version and digest, dialect and post version from the result's manifest, so nobody types a digest. Its evidence is an artifact already stored in the workspace.

`job.run` exits 3 when the result did not pass (a stage stopped, a finding, no match or no agreement). `job.gate` exits 3 when the gate did not pass. The reads write nothing.

### What the reads return

All values the app shows are in the JSON. Numbers come as `{value, unit, text}`, where `text` is the hub's formatted value. States are words the app maps to a colour.

| Read | `metadata` holds |
|---|---|
| `job.list` | `jobs`: id, part id and name, revision, number of versions, machine, `state` (`imported`, `stopped`, `findings`, `clean`, `gate_passed`, `released`) with `state_text`, the latest result (id, time, actor, finding counts by severity) and the latest release (time, actor) |
| `job.show` | `header` rows (job, part, revision, machine profile and version, dialect, post version, work coordinate); `stock` (record id, shape, size, whether a shop record exists); `fixtures`; `tools` (record id, library assembly or "typed", station, diameter, flutes, gauge length, cutting length); `operations` in order, each with strategy kind and its key settings as label and value rows; `versions`; `results` |
| `job.result` | `stages` (each done, stopped with its text, or not reached, with its digest); `findings` (severity, code, operation, move, detail, accepted by whom and why, or `cannot_accept` for uncertain ones); `operations` (time and cutting numbers: passes, step-down, radial engagement, surface speed, chip load, chip thickness, removal rate, power, torque, forces and deflection where computed, each with the spindle limit beside it); `tool_check` at run time and now; volumes; tolerance floor; `recheck` history; `allowed` actions |
| `job.gate` | `passed`; `before_gate` checks; `conditions` 1 to 8 with number, title, passed, failures and the inputs used (for example the qualification steps present); `approvals`; `acceptances`; `allowed` actions (export, approve, record the next qualification step) |
| `job.setup_sheet` | The sheet ([below](#the-setup-sheet)) |

`allowed` lists the actions the hub would accept now, each with the reason when not, as `tooling.show` does for status changes. The app enables buttons from it.

## The setup sheet

One printable page, or more when the job is long, for the person at the machine. The engine part comes from `CamEngine::sheet` (stock geometry, work zero, operations and times from the manifest and plan). The hub adds the library and record facts and the hashes. It is built from a result at read time, so it is available before release; until a release is recorded, every page says "Not released: do not run".

| Section | Content | From |
|---|---|---|
| Header | Job, part and revision, machine (shop name and manifest profile id and version), dialect and post version, released or not, release time and approver | Job, manifest, release |
| Stock | Record id, material, declared size; the manifest's stock box size; whether they agree | Stock record, manifest |
| Work zero | The work coordinate code. Where the part origin is, in words and numbers, from the stock's lower X, Y and Z corner (or the bar axis for round bar). The work offset's axes when they are not the machine's | Manifest stock and work offset |
| Fixtures | Record id, kind, description, and its box in the part frame | Fixture records, manifest |
| Tools | Per tool: station, assembly, cutter (kind, diameter, flutes), holder, stick-out, declared gauge length, latest measured gauge length and when, status, usable now with the hub's reasons | Library, `check_job` |
| Operations | In order: id, tool station, strategy, depth and step-down, step-over, speed, feed, plunge, clearance and retract heights, estimated time | Manifest, plan |
| Time | Total estimated time, labelled as a model estimate that leaves out tool changes, spindle ramp, probing and operator steps | Plan |
| At the machine | The five checks from [safety and release](09-safety-and-release.md#at-the-machine), with a tick box each | Fixed text in Rust |
| Footer, every page | Job version digest, resolved manifest digest, program digest, result id, release digest or "Not released", and `sheet_digest`, the canonical digest of the sheet's own content | Hub |

The physical G54 register value is not on the sheet: the manifest states the part frame, not the register. The sheet says to probe or confirm it.

## The tool forms

Each form sends one hub command and shows the hub's refusal word for word, like the existing Tools sheets. The app checks syntax only (numbers, ids, required fields); every other rule is the hub's.

| Form | Where in the app | Command | Notes |
|---|---|---|---|
| Define cutter | Tools, Library tab | `tooling.define_cutter` | Kind picker. Fields for point angle, corner radius and tip diameter appear for the kinds that take them; the hub still decides |
| Define holder | Tools, Library tab | `tooling.define_holder` | The body is a table of z and radius rows, 2 to 64, with add and remove |
| Declare tool capacity | Tools, Machines tab, per machine | `tooling.declare_capacity` | Changer, stations, and each optional limit, left blank to leave it undeclared. The reply's findings for undeclared limits are shown |
| Record cutting data | A tool's page, cutting data panel | `tooling.record_cutting_data` | Truth label, source, speeds; optional machine and practice. Practices are picked from `lsh research practices` |
| Attach evidence | The existing Measure sheet | `add-artifact` in the shop, then `tooling.measure --evidence` | Both in one store action, as the part import does |

The text that names `lsh` for these actions in the Tools section is removed when the form exists.

## The Mac app

A Jobs section after Tools in the sidebar, Command-9, in `NavItem.all` and the sidebar list, with a detail route `.job(id)` added to the breadcrumb, status bar and settings reset, as `.tool(id)` is. Jobs read and write the workspace tenant; stock and fixture forms run as the shop, like tools. It is built in Studio light and dark first, from the existing components and tokens: `PageScaffold`, `Panel`, `TableHeader` rows in `.card`, `StatusPill`, `Segmented`, `EmptyState`, `CommandButton`, `SheetActions`. No new colour, glow or gradient.

| Screen | Shows | Actions |
|---|---|---|
| Jobs list | Every job: id, part and revision, machine, versions, last result, state pill with the hub's state text, finding counts | Import job (open panel, JSON); open a job |
| Job page, header | Job, part, revision, state, version picker | Run (with Stop and elapsed time while running), Export G-code (enabled only when `job.gate` says passed), Recheck, Import new version |
| Declaration tab | Header, stock, fixtures, tools and operations as tables from `job.show` | None |
| Run tab | The seven stages with their state and digest; findings with severity, code, operation, move, detail and acceptance; cutting numbers per operation; volumes and tolerance floor | Accept finding (sheet with reason), offered only where `allowed` says |
| Tools tab | Each tool: expected station, station now, usable now, the hub's reasons, and the answer at run time; a link to the tool's page | None |
| Gate tab | Hub checks, then conditions 1 to 8 in order, each passed or failed with its failures word for word | Approve (sheet), Record qualification step (sheet with evidence file), Declare stock or fixture (sheet, prefilled with the id the gate names), Export G-code |
| Setup sheet tab | The sheet as it will print | Print, Save as PDF |
| History tab | Versions, results, rechecks, acceptances, approvals, qualification steps and releases, each with who and when | None |

Export opens a save panel, then sends `lsh job export --out`; `lsh` writes the file, as product export does. Swift never writes G-code. The banner shows where it was written and the digest read back.

Print and PDF use `NSPrintOperation` on a print layout of the sheet, drawn in a fixed black-on-white palette whatever the theme. Save as PDF uses the same operation with the save job disposition and a path from a save panel; the macOS print system writes the PDF. This is the one file the app has written for it by the system, and its content is the hub's, tied back by the digests in its footer.

The Activity page gets titles for the job events. The smoke test cannot compile `macos/App`, so every draft, argument builder and JSON model the forms and pages use lives in `macos/Harness.swift` or `macos/HarnessModels.swift`, where the smoke test reaches it.

## Build order

Four steps, each one or more commits, each ending in a proof. Every step's tests include its refusals, each with a useful message, and fail without the change.

| Step | Depends on |
|---|---|
| A | Nothing new. Start first |
| B | A |
| C | A for its Rust half; B for its Mac half, which adds a tab and sheets to B's job page |
| D | Nothing new: it sends existing `tooling` commands and `add-artifact`. It can start now, beside A |

### Step A: Rust records, the run and the JSON reads

Build:

- `crates/harness-core/src/job.rs` and `job/` (`engine.rs` with the `CamEngine` trait and its core types; `release.rs` with the gate evidence types and `GateFailure` moved from `harness-cam`, plus `GateFailure::condition()`; `records.rs`; `stock.rs`; `reads.rs`). The `JobId`, `StockId` and `FixtureId` ids. The `Job` event and command families, `COMMAND_KINDS`, `TenantState` field, `check_limits`, `check`, `apply`, hub dispatch, the staff-only refusal, the hub's kind list test.
- `harness-cam`: `pub use` of the moved types in `gate.rs`; `LocalCamEngine` in `engine.rs`, calling the stages one by one.
- The hub: `Hub::with_cam`; `job.run` on the shop-bound path with no retry and commit by re-check, the shop comparison extended to tooling, stock and fixtures; the work cap, set by measuring release-build runs; the gate input builders; the commit branch that re-verifies the artifacts a job record names.
- `harness-cli`: the path dependency on `harness-cam`, `Hub::with_cam` in `main.rs`, `crates/harness-cli/src/job.rs` with every command in the table, `job export` on `Request::Export` with the read-back digest.
- The fixture job file.

Tests: `crates/harness-core/tests/job.rs` with a stand-in `CamEngine` that returns fixed outputs fast; `crates/harness-cam/tests/engine.rs` with the real engine; `crates/harness-cli/tests/job.rs` end to end with `lsh`.

Proof:

1. A CLI test imports the fixture, declares the stock, fixture and tools, records the four qualification steps and an approval as a named person, runs the job, reads the gate as passed, exports, and the written file's SHA-256 equals the result's program digest.
2. Before each of those records exists, `job gate` exits 3 and names the failing condition with its number; `job export` is refused, and the chosen file is not created, or is left unchanged if it existed.
3. Re-measuring a tool after the run refuses export with the library-changed reason; running again gives a new manifest digest; the old approval no longer counts.
4. A result with a blocking finding needs an acceptance; an uncertain finding cannot be accepted.
5. Each import refusal: wrong format, wrong tenant, unknown revision, bad ids, unknown machine, unknown or out-of-tolerance assembly, file too large. A grid over the cap is refused before running. A customer is refused.
6. A stopped stage is recorded with its text, and its result cannot be approved or exported.
7. `lsh verify` replays every job record; `job recheck` agrees; a tampered stored report is found by `lsh verify`; another tenant sees nothing.
8. A command committed in the workspace while a run is planning does not void the run. A change to the shop's tooling during a run or an export refuses it.
9. `GateFailure::condition()` covers every kind and component, tested exhaustively.
10. The largest result the finding cap allows is recorded, and its event stays under the line limit.

At the end of A, nothing is in the app. An export can pass only through `lsh`.

### Step B: the Mac app Jobs section

Build: `macos/App/JobStore.swift` (reads through the hub cache with tenant-keyed keys, writes through `perform`, a cancellable run), `JobPages.swift` (list), `JobDetail.swift` (header and tabs), `JobSheets.swift` (import, accept finding, approve, record qualification step with an evidence file, export with a save panel). In `macos/Harness.swift`: every `lsh job` client call, and a cancel token on `HarnessClient.command`. In `macos/HarnessModels.swift`: the JSON models and drafts. Navigation in both lists, Command-9, routes, breadcrumbs, Activity titles. `scripts/test_mac_app.sh` passes the fixture job file to the smoke test.

Proof:

1. `bash scripts/build_mac_app.sh` and `bash scripts/test_mac_app.sh` pass. The smoke test's job flow drives every job client call against the packaged `lsh`: import, run, result, accept, approve, qualify with an evidence file, gate, export to a scratch file whose digest matches; a refusal for each sheet, shown as the hub's text; a run stopped by its cancel token records nothing.
2. Looked at on screen, by clicking the real buttons in a foreground window: the list (empty and filled), each tab, each sheet, a refusal in a sheet, the success banner, in Studio light and dark; the list and a job page in the other five themes; the nine navigation items at the 1080 by 680 minimum in the top tabs and rail shells. Each look is listed in the docs with what was seen and what was not.

At the end of B, an export can pass from the app only if the stock and fixture records, and the cutters, holders and tool capacity the tools need, were made with `lsh`.

### Step C: the setup sheet

Build: `CamEngine::sheet` in `harness-cam` (stock size, work zero in words and numbers, operations with key settings and time per operation); the `job.setup_sheet` read in core (library facts, records, hashes, `sheet_digest`); `lsh job setup-sheet`. In the app: the Setup sheet tab, a print layout, Print and Save as PDF through `NSPrintOperation`; the Declare stock and Declare fixture sheets, prefilled from the gate.

Proof:

1. Rust tests on the fixture: stock 40 by 30 by 12 mm and its material from the record; part origin at the stock's lower corner; the total time equals the plan's estimated cycle time and the sum of the operation times; tool rows carry station, stick-out, holder, declared and measured gauge length and status from the library; the sheet says "Not released" before a release and carries the release digest after; the same inputs give the same `sheet_digest`; a re-measure changes the measured length and the usable state.
2. The smoke test reads the sheet through the client and declares stock and a fixture through the new drafts, with a refusal each.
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

- **No conflict record.** Condition 1 counts conflicts as 0, because the hub records no conflict between part requirements.
- **Unconfirmed requirements block release.** A requirement nobody confirmed counts as open.
- **Shop records are stamped with the job's tenant.** The gate requires one tenant; the evidence bundle names the shop tenant and the record digests.
- **Two machine profiles.** The job file names a shop machine for the tool check; the manifest embeds a kinematics profile for planning and qualification. Nothing ties them.
- **A station is the tool number.** The job file states it; the tool check compares it with the loading.
- **The spindle nose comes from the job file.** No machine record holds it.
- **No stiffness in the library.** Deflection is checked only where the job file gives structural sections.
- **Only the first tool's assembly is used for the gouge and leftover comparison** in `harness-cam` today.
- **Findings per result are capped** by the event line limit. A result with more than the cap has counts only, cannot be accepted finding by finding, and so cannot be released.
- **Time is a model estimate.** It leaves out tool changes, spindle ramp, probing and operator steps, and was never checked against a machine.
- **No progress.** A run shows elapsed time only. Stop ends it and records nothing.
- **The work cap is a guess until measured.** Only facing jobs were timed.
- **Phase 4 limits of `harness-cam` stand:** the tool axis is +Z, four 3-axis strategies, ISO dialect only, no coolant, canned cycles, arcs or dwell, no check against a real controller.
- **Compile stops at the first problem**, so an imported job with several mistakes shows one at a time.
- **Every edit means a full run.** Any change gives a new manifest digest, and verification is most of the cost.

## Not built

| Piece | Depends on |
|---|---|
| Everything on this page | Mario's approval of this design |
| A form-based job editor, a 3D viewer, feed optimisation | Out of scope |
| Sending a program to a machine | Phase 5 and the device ladder |
| MCP and HTTP job tools | A decision to expose jobs to agents through the gateway |
| Autonomy levels A2 and A3 for jobs | Proven run and inspection records, phase 5 and 7 |
| A spindle nose and kinematics profile per shop machine | A decision on where machine geometry lives in the hub |
| A conflict record for part requirements | A design for recording conflicts |
| Progress and cancel inside the engine | A change to `harness-cam`'s stage functions |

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
| 10 | How long may a run take, and how is it stopped? | A grid cap set so the largest allowed job takes at most 10 minutes in a release build; a Stop button that ends `lsh` |
| 11 | May the setup sheet be shown and printed before release? | The sheet is available before release, marked "Not released: do not run" on every page |
| 12 | Where does a library tool's spindle nose and stiffness come from? | The job file, until a machine record holds them |
| 13 | Is a bare manifest, with no wrapper, accepted? | Yes. It can run, but never export |
| 14 | Should job commands be staff only and off the gateway? | Yes |
| 15 | Does a part requirement nobody has confirmed block release (condition 1)? | Yes, it counts as open. Intake creates unconfirmed requirements, so a part read from a request cannot be released until a person confirms every one |
