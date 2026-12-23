---
title: "Harness: run ledger (spec and plan)"
status: Current
last_updated_utc: "2026-11-29T10:50:38Z"
---

# Run ledger: spec and plan

The run ledger records what an agent or person actually did in one run of a workflow: the procedure it followed, each step and each retry, the hub commands that ran, the artifacts that came out and the approvals given. It adds the as-run record that sits beside the plan, the way an as-built BOM sits beside an engineering BOM.

**Status: steps 1–7 and step 8 tooling are built; the measures experiment is pending.** The hub can register versioned procedures, start and finish runs, record attempts, deviations and approval decisions, validate command links, and store receipts. The `lsh run` commands expose these operations, receipts and reverse lookups. The R&D runner can opt in from a plan file. Each [decision below](#decisions-for-mario) has a default that holds until Mario says otherwise.

## Where the idea comes from

Stoke Space built an internal shop-floor system, first called Fusion and now sold as [Boltline](https://boltline.com/). Its question is *what did we actually build, with which parts, following which procedure, and what happened when we tested it?* The public record, as summarised in a research note Mario supplied on 27 November 2026 (not stored in this repository; its other links were not reopened here), shows four ideas that apply to the harness:

| Boltline idea | What it means here |
|---|---|
| Engineering BOM versus as-built BOM | A plan is not proof that a step ran. Keep the intended procedure and the observed run as separate records, linked by hash |
| Work Plan versus Work Plan Run | A procedure is versioned and reused. Each execution is its own record that pins the procedure version it started with |
| Stable designator versus installed serial | A step keeps a stable identifier in the procedure. Every retry of it gets a new attempt number |
| Lot and serial genealogy | Look up runs both ways: from a run to everything it used, and from a bad input or version to every run that used it |

Stoke's own principles, from Brent Bradbury's [January 2025 article](https://www.stokespace.com/news/investing-in-a-new-era-of-engineering-productivity) and his [Hardware FYI interview](https://www.hardwarefyi.com/from-rocket-shop-to-software-startup-inside-boltline/), add two rules this design follows: **traceability must come from the work itself, not from a second documentation step**, and **dependencies should be visible but enforced only where a gate is really needed**.

Boltline is a hardware MES. The harness does not copy it. It borrows the as-planned/as-run split for agent and operator runs, on top of the hub and event log that already exist.

## Design rules

1. **One record, not two.** The ledger is not a second store. Its records are new event kinds in the existing hash-chained, per-tenant event log, written through the hub like every other state change, and its files are artifacts in the existing store. A run's view is a projection replayed from that log.
2. **Reuse what is recorded already.** A step's evidence is the existing event it caused: an artifact added, a trial recorded, an experiment concluded. The ledger links to those events and digests. It never copies a trial, a measurement or a file.
3. **Measure with the R&D harness.** The measures of whether the ledger works are run as an R&D experiment, with trials and stored evidence, not as a separate metrics system.

## What exists today

Read at commit `3908f62`:

| Piece | Today | Gap the ledger fills |
|---|---|---|
| Event log (`event.rs`) | Every hub command is one hash-chained event with tenant, actor and time | No event says which run, step or retry it belonged to |
| Hub (`hub.rs`) | Checks, logs, then applies. A refused command writes nothing | Nothing ties a sequence of commands into one run with a planned shape |
| R&D harness (`research.rs`) | Experiments, trials, verdicts, practices | The procedure an agent followed to run an experiment is not recorded |
| Skills ([tools and agent loop](04-tools-and-agent-loop.md#skills)) | Designed to be versioned and pinned | No record names the skill version a run used |
| Observability ([security doc](12-security-tenancy-observability.md#observability)) | "Trace of a session" is designed, not built | This is the first piece of it |

Two prerequisite pull requests (now merged) established what the ledger builds on:

| Pull request | What it changes | Effect on this plan |
|---|---|---|
| [#4, phase 1 part understanding](https://github.com/mariothapliyal/lightspeed-harness/pull/4) (merged) | Rewrote event-log writing in `event.rs`: a cross-process per-tenant lock file and `append_all` for commands that write several events, checked on a cloned state first. Also updated `hub.rs` and `state.rs` and added `EvidenceRecorded` | Built on top of #4 after merge. The run link uses `append_all` so every event of one command carries the same link |
| [#14, R&D Python runner](https://github.com/mariothapliyal/lightspeed-harness/pull/14) (merged) | `python/lightspeed_agent`: `ExperimentRunner` drives an experiment through `lsh`, storing evidence with `add-artifact` and recording trials, and counts attempts per arm | Step 7 instrumented this runner after #14 merged, reusing its trials, evidence digests and attempt counts |

## Scope

In scope for the first version:

1. Procedure records: a versioned, hash-identified list of steps.
2. Run records: start, attempts per step, deviations from the procedure, finish.
3. A run link on hub events, so a command run inside a run is recorded as part of it by the hub itself.
4. Approvals bound to an exact action and the state the approver saw.
5. A run receipt computed by the hub, and reverse lookups.
6. `lsh run` commands.
7. One workflow dogfooded end to end, and four measures with baselines.

Out of scope: model-call capture and worker executions (they need the Python agent runtime and workers, which are not built), a dashboard or UI, cross-tenant views, hardware runs (phase 5 run records stay separate, see [devices and MHS](07-devices-and-mhs.md)).

## Records

| Record | What it is | Key rule |
|---|---|---|
| **Procedure** | A named, versioned list of steps. Each step has a stable step id, a title, the command kinds it expects and whether it is required | Identified by the hash of its contents, like a revision. A new version names its parent. Never edited |
| **Run** | One execution of one procedure version | Pins the procedure digest at start. Carries the run's environment (below) and its named inputs as digests |
| **Attempt** | One try at one step of a run | Numbered by the hub, 1, 2, 3 per step. A retry is a new attempt; an old one is never reopened |
| **Linked event** | Any existing hub event (create part, add artifact, record trial and so on) written while an attempt is open | The hub writes the link; the caller cannot attach a link to an event after the fact |
| **Deviation** | An intentional departure from the procedure: an extra step, a skipped step or a changed input | Records the step, what changed and a reason. Without one, the hub refuses a command for a step not in the procedure |
| **Approval** | A person's decision on one exact proposed action | Names the digest of the proposed command and the run's last event seq the approver saw. Stale if the run has moved on |
| **Receipt** | What the run did compared with its procedure | Computed by the hub from the log. The caller supplies nothing |

### Run environment

Recorded once at run start, so the run says what it ran on. Every entry is an identifier or a digest, never a secret or a raw payload.

| Field | Example | Source |
|---|---|---|
| `harness_version` | crate version | The hub binary; the git commit is not yet recorded |
| `procedure` | digest | Pinned at start |
| `skills` | `{"run-experiment": "3"}` | Caller, checked against registered skill digests once skills are records |
| `models` | `{"planner": "provider/model@date"}` | Caller; labelled `reported` |
| `tools` | `{"lsh": "0.1.0"}` | Caller; labelled `reported` |
| `inputs` | `{"spec": <digest>}` | Caller; every digest must be a stored artifact |

### Observed versus reported

Following principle 2 (a tool reporting success is not evidence) and the truth kinds of the [data model](03-data-model.md#rules), every ledger entry is labelled:

- **observed**: written by the hub as a side effect of running a command. Linked events, attempt numbers, the receipt.
- **reported**: stated by the caller. Model names, tool versions, a step finished outside the hub, a reason.

The receipt counts a required step as done only when it has a completed attempt with an observed linked event. A reported "done" is shown, never counted.

## How events are linked

`EventBody` gains one optional field:

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub run: Option<RunLink>, // { run: RunId, step: StepId, attempt: u32 }
```

Because the field is left out when empty, every event already on disk keeps exactly the bytes, and so the digest, it was written with. The replay test uses a log written before step 1. This is the same rule #4 uses for its new optional revision `units`.

When one command writes several events (`append_all` in #4), every event of that command carries the same link, and all of them are checked before any is written.

`Context` has `run: Option<RunLink>`. When set, the hub checks before executing the command that the run is open in this tenant, the link names the step's open attempt, and the step expects the command kind. An `added` or `changed` deviation on that step also permits the command; only `added` lets an unplanned step start an attempt. The link is part of each hashed event, with no separate write. Older links written before their run exists still replay, but do not count as attempt evidence.

Refused commands keep today's rule and write nothing. The refusal comes back to the caller, which records it with `finish_attempt` as outcome `refused` and the refusal's digest, labelled reported. See [decision 3](#decisions-for-mario).

A linked `add_artifact` for bytes already recorded by this tenant writes an observed `artifact_referenced` event rather than a second artifact record. An unlinked re-upload still writes no event. The receipt lists each linked upload or reference by event position and artifact digest.

To link a hub command from the CLI, pass the global `--link <run>/<step>/<attempt>` option, for example `lsh --link demo/upload/1 add-artifact evidence.txt --media-type text/plain`. Read-only queries do not write link evidence.

## Lifecycle

```
register_procedure
start_run -> start_attempt(step) -> linked hub commands -> finish_attempt -> ... -> finish_run
                     |                                                              |
               record_deviation                                    receipt computed by the hub
               decide_approval
```

A finished run takes no more attempts. To continue, start a new run; it may name the old run as its `resumes` parent.

## Commands

All go through the hub and return the standard result shape.

The typed Rust hub and `lsh run` implement the commands below. The CLI reads procedure and environment JSON files up to 128 KiB each. The hub identifies the open attempt for `lsh run done`; the caller does not supply an attempt number.

| Command | `lsh` form | Refused when |
|---|---|---|
| `register_procedure` | `lsh run procedure <file.json>` | Duplicate step ids, no steps, more than 64 steps, unknown command kind, parent not found in this tenant, identical content already registered |
| `start_run` | `lsh run start <run> --procedure <digest> --env <file.json> [--resumes <run>]` | Run id taken, procedure or named resume parent unknown in this tenant, an input digest not stored, or environment violates the limits below |
| `start_attempt` | `lsh run attempt <run> <step>` | Run finished, step not in procedure and no `added` deviation, another attempt of that step still open, or the step has reached its attempt limit |
| `finish_attempt` | `lsh run done <run> <step> --outcome completed\|failed\|refused [--reason <text>] [--result <digest>]` | No open attempt; `completed` with no observed linked event |
| `record_deviation` | `lsh run deviate <run> <step> --kind added\|skipped\|changed --reason <text>` | Run finished, empty reason |
| `decide_approval` | `lsh run approve <run> --action <digest> --seen <seq> --decision approve\|reject --reason <text>` | Run unknown or finished, `seen` older than the run's last event (stale) or ahead of it, or the reason is blank or over the size limit |
| `finish_run` | `lsh run finish <run>` | Run unknown or already finished, or an attempt still open |

`finish_run` takes no outcome from the caller. The hub sets it: **completed** if every required step has a completed attempt with observed linked evidence, each required step that expects `decide_approval` has a current linked approval in such an attempt, and no required step was skipped; otherwise **incomplete**, with the steps and reasons listed. A skipped required step points to its deviation in the receipt. The hub still closes an incomplete run.

The approver is the event actor. An open run's `last_event_seq` advances for events naming that run or carrying its link, not for unrelated tenant activity. A decision must cite that exact sequence. For command admission, the latest decision for an action digest wins: a rejection blocks that exact command when linked to the run. For step completion, a later rejection revokes earlier linked approvals for that action. Only a new linked approval can satisfy the step again.

`lsh run action-digest -- <command arguments>` builds one proposed hub command without executing it, for example `lsh run action-digest -- create-part plate Plate`. It hashes the typed command's kind and arguments as canonical JSON, with artifact bytes represented by their content digest. Read-only queries and the CLI's stock-trial simulation helper are not direct hub commands and are not accepted as proposals.

Read-only queries, from replayed state:

`show` prints the stored receipt for a finished run or its current state marked `open`, without an outcome. `find` takes exactly one filter and returns matching run IDs in sorted order within the selected tenant. Model and tool matches have `provenance: reported`.

| Query | `lsh` form | Answers |
|---|---|---|
| Receipt | `lsh run show <run>` | Planned steps against attempts; deviations; what blocked; which approvals; what was produced |
| Runs by procedure | `lsh run find --procedure <digest>` | Every run of one procedure version |
| Runs by skill | `lsh run find --skill <name>@<version>` | "All runs using skill X at version Y" |
| Runs by input or output | `lsh run find --artifact <digest>` | Every run that read or produced a file: the genealogy lookup |
| Runs by model or tool | `lsh run find --model <id>` / `--tool <id>` | Reported values, labelled as such |

## The receipt

The receipt answers four questions, from the log alone:

1. **What was planned?** The procedure version and its steps.
2. **What actually ran?** Per step, every attempt with its outcome and the linked events.
3. **What differed or blocked?** Deviations, refused and failed attempts, missing required steps, and approval decisions. Stale decision requests are refused and do not enter the receipt.
4. **Why was the result accepted?** The run outcome rule and the observed events behind each required step.

It includes the pinned run environment and any approval decisions and is stored as a tenant artifact in canonical JSON when the run finishes, so its digest can be cited as evidence by later records, such as a release. Replay recomputes the receipt and rejects a finish record whose digest or outcome does not match. Receipts omit an empty approval list, and earlier finish records replay under their original outcome rule.

## Limits and data handling

| Rule | Value |
|---|---|
| Steps per procedure | 64 |
| Attempts per step | 2,000 (twice the R&D experiment trial limit) |
| Environment entries | 32 caller entries across all maps, each key and value together at most 256 bytes |
| Reason text | 2,000 bytes |
| Payloads | Never in the log. Large or private content goes in the artifact store and the ledger keeps its digest |
| Secrets | Never accepted. Environment values, reasons, a trial's failure reason and note, and a practice's statement are checked against a short deny-list of credential patterns when they arrive, and refused on a match. The Python runner takes such text out before it asks. A key of another shape, or one inside an evidence file, is not seen |
| Tenant | Every record is in its tenant's log. No query crosses tenants |
| Retention | The log is append-only; tenant export and deletion follow [security, tenancy and observability](12-security-tenancy-observability.md#tenancy). See [decision 5](#decisions-for-mario) |

## First workflow: running an R&D experiment

The ledger is proven on one frequent workflow before it is generalised. The default is running an [R&D experiment](16-rnd-harness.md): it is the busiest built workflow, it already has a fixed shape, and its trials already carry evidence.

Procedure `run-experiment`, version 1:

| Step id | Expects | Required |
|---|---|---|
| `store-spec` | `add_artifact` | Yes |
| `open` | `research.open_experiment` | Yes |
| `trial` | `add_artifact`, `research.record_trial` (repeats) | Yes |
| `conclude` | `research.conclude_experiment` | Yes |
| `approve-promotion` | `decide_approval` on the promote command | No in v1; conditional requirement not modelled |
| `promote` | `research.promote_practice` | No |

This reuses the R&D records end to end:

| Run piece | Existing record it reuses |
|---|---|
| Run inputs | The experiment spec, stored as an artifact |
| `trial` attempt | One call of the trial source by `ExperimentRunner`; the ledger counts these across all arms without changing the experiment's per-arm counters |
| Attempt evidence | The `add_artifact` events for the trial's evidence files and the `record_trial` event, linked; the runner already checks the hub's digest against its own SHA-256 |
| Run outcome evidence | The hub's conclusion from `conclude_experiment` |

The plan's optional `"run": {"id": "run-1"}` enables the ledger. The runner stores the spec as an input and links its re-upload, then links the open, trial, conclude and promotion commands to their attempts. It does not recompute experiment results. It closes the run even when a trial raises and reports the ledger outcome and receipt digest separately from the experiment result. A finished run ID cannot be reused; supply a new ID and optionally set `"resumes": "run-1"` in the run object. Picking up an existing experiment records a skipped `open` deviation rather than claiming a new open event, so that receipt is incomplete. Plans without a run behave as before. Dogfooding uses the plan-file command on internal experiments; the release-evidence alternative waits for the phase 4 release gate.

## Measures

Taken from the research note's "measure whether it works". They are measured as an R&D experiment (`ledger-value`), so they use the same records as everything else: arm `baseline` answers each question from the raw log and shell history, arm `ledger` answers it with `lsh run`. Each timed attempt is a trial with `measured` truth and its notes stored as evidence; the hub's verdict decides, against a criterion fixed when the experiment is opened:

| Measure | How | Baseline |
|---|---|---|
| Time to reconstruct a failed run | A person answers "what ran, with what, and why did it fail" for a seeded failure; timed | Same task from the raw event log and shell history |
| Runs with evidence for every required step | Share of finished runs that come out `completed` | First 20 dogfood runs |
| Time to find runs affected by a bad version | Timed `lsh run find` for a named skill or input | Same question answered by hand from the log |
| Approval wait | Time from the event cited by the decision's `seen` sequence to the decision event | First 20 approvals |

Mario set Silver at **20% faster**, Gold at **30% faster**, with **three measured trials per arm**. The [plan template](../python/plans/ledger-value.json) uses reconstruction time as the primary metric and fixes the hub's pass criterion at Silver. The `measure` tool reports Gold only if the hub supported the ledger arm on measured trials of reconstruction time and its recorded improvement is at least 30%, and Silver from 20% up to that. An experiment opened with a weaker rule (simulated trials, another metric, a lower bar) earns no tier, even if the hub supported it. A concluded result the hub did not support earns neither tier; if the conclusion has no improvement figure at all, `measure` reports an error rather than deriving one. A human timing command must still be supplied. Stoke's business figures are not used as targets.

The [ledger-value tools](../python/README.md#ledger-value-tools) seed a reproducible failed trial in a fresh root and report measures 2 and 4 from one committed, tenant-scoped event snapshot. The run sample is the first 20 finished runs in start order; open runs are excluded. Approval decisions are sampled in event order. The hub does not record a proposal timestamp, so the timestamp of the event cited by `seen` is a proxy, not a measured proposal-to-decision latency. If the clock moved backwards, the sample's wait is `null`. People time reconstruction and affected-run lookup; the tools do not supply those times.

## Plan

Each step lands as its own pull request, ends in a proof, and comes with tests that fail without it. Every step runs the four repository checks.

**Order constraint (historical):** steps 1 to 6 touched `event.rs`, `hub.rs` and `state.rs` and were built after [#4](https://github.com/mariothapliyal/lightspeed-harness/pull/4) merged; step 7 instrumented the Python runner after [#14](https://github.com/mariothapliyal/lightspeed-harness/pull/14) merged.

| # | Build | Proof |
|---|---|---|
| 0 | This spec, approved by Mario | Approval on the pull request |
| 1 | Built after #4 merged: `RunLink` on `EventBody` and `Context`; ids `ProcedureId`, `RunId`, `StepId` | A log written before the change replays with identical digests; an event with a link is chained and verified; a multi-event command's events all carry the link |
| 2 | Built: `ledger.rs` procedure records and `register_procedure` | Same content gives the same digest; a new version names its parent; bad procedures are refused and write nothing |
| 3 | Built: `start_run`, `start_attempt`, `finish_attempt`, `record_deviation`; the hub check on linked commands | A command for an unknown step or a closed attempt is refused; a retry gets attempt 2; a deviation allows an extra step |
| 4 | Built: `finish_run` and the receipt | A run missing a required step is `incomplete` with the step named; a reported-only step is not counted; the receipt artifact's digest is stable on replay |
| 5 | Built: reverse lookups and `lsh run` | Every `find` form returns exactly the runs seeded for it, and none from another tenant |
| 6 | Built: `decide_approval` and staleness | An approval seen before a later event is refused as stale; a rejected action cannot be linked |
| 7 | Built: `run-experiment` procedure and opt-in ledger recording in the R&D runner | A fresh successful experiment gives a `completed` receipt; a seeded failed trial gives an `incomplete` receipt naming the failed step; no trial or evidence is recorded twice |
| 8 | Tooling built: `ledger-value` plan, seeded failure, completion and approval-wait measures, and tier reporting. Hub criterion: Silver (20%) with three trials per arm; Gold reported at 30% | Seeded receipts, tenant-scoped measures and tiers tested; human trials recording the four measures and the dogfood conclusion are still pending |

Steps 1 to 6 change `harness-core` and `harness-cli`; step 7 connects `python/lightspeed_agent` and exposes `lsh run start --resumes`. Step 1 changes `Context`, so every caller that builds a `Context` gains `run: None`; that is mechanical and is the only breaking change.

## Decisions for Mario

| # | Decision | Default until decided |
|---|---|---|
| 1 | Is running an R&D experiment the right first workflow, or should it be a different one? | R&D experiment |
| 2 | Must a run's procedure be registered first, or may a run start without one (ad-hoc runs)? | Registered first; an ad-hoc run uses a one-step procedure |
| 3 | Should a refused command inside a run be written to the log by the hub (observed), which changes today's "a refused command writes nothing" rule? | No; the caller reports it |
| 4 | Who may approve an action in a run: any actor, or only a person other than the run's actor? | Any actor, recorded by name, until identity and permissions exist |
| 5 | How long are run records kept, given the log is append-only? | Kept with the tenant's log; removed only with tenant deletion |
| 6 | Should `finish_run` refuse to close a run that would be `incomplete`, instead of recording it as incomplete? | Record it as incomplete; never refuse to close |

## What is and is not proven

| Proven | Not proven |
|---|---|
| A two-event log written at `78d4808` replays with the same digests, and an unlinked rewrite produces the same bytes | |
| Both events from one intake command carry the same link; each link affects its event's digest and the resulting chain verifies | |
| The three IDs and run links round-trip through JSON and malformed IDs are rejected | Whether the four measures improve |
| The R&D procedure and a child version register and replay with stable content digests and the parent link intact; invalid registrations (including a parent in another tenant) leave the log unchanged | |
| Unknown steps, closed attempts and unexpected command kinds are refused without an event; retries get fresh numbers, and a deviation permits an extra step. Replay retains each attempt's observed event positions; completion requires at least one | Recording the binary's git commit, validating skill digests against a skill registry, and detecting credentials outside the environment deny-list |
| Finishing stores a receipt and closes the run; open attempts block finish, and later attempts, deviations and linked commands are refused. Missing, skipped and reported-only required steps give an incomplete receipt; replay checks the digest | |
| An explicit linked re-upload produces observed evidence and appears in the receipt; an unlinked re-upload still writes no event | |
| Every CLI `find` form returns exact, tenant-scoped matches. A linked CLI upload flows through to the stored receipt shown by `lsh run show`; invalid environments and unknown procedures write nothing | |
| Stale decisions and rejected linked actions write nothing. Current linked approvals can satisfy a required step; rejection or no linked approval cannot. CLI approvals appear in receipts, and earlier approval-free receipts replay with their original digest | Identity and permission enforcement for approvers |
| Runner tests against the real hub prove complete and incomplete receipts, skipped open on pickup, one record per trial and evidence file, evidence reverse lookup, and refusal before writes when a finished run ID is reused | Conditional approval before promotion, internal dogfood measurements, and concurrent plans sharing a run ID |
| Unset plan criteria write nothing; a seeded failure names the failed step; samples report exact completion shares and elapsed times from cited events without including another tenant. Synthetic trials exercise Silver, Gold and no tier using real hub conclusions | Actual proposal-to-decision latency, human task timings and the dogfood experiment's result |
| | Any behaviour of Boltline beyond its public pages |
