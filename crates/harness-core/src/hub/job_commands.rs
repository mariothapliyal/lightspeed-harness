//! Machining jobs on the hub: import, the pipeline run and recheck, and the reads.
//!
//! `job.run` and `job.recheck` run the engine, which can take minutes. So
//! they plan on snapshots of the workspace and the shop with no file lock
//! held, then take the locks and commit. At commit the hub resolves the
//! library tools again and requires the same resolved manifest; it does not
//! refuse on the workspace's sequence alone, because a run's events name
//! only the job version, the revision and artifacts, none of which can be
//! removed.

use std::collections::BTreeMap;

use serde_json::json;

use super::person_keys::Try;
use super::{Command, Context, Hub, Plan, Role};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{Digest, JobId, TenantId};
use crate::job::editor::StoredVersion;
use crate::job::reads::{self, ReadEnv};
use crate::job::release_gate::{self, GateEnv};
use crate::job::reports::{self, Outputs};
use crate::job::sheet;
use crate::job::{
    bounded_text, library_change_text, tool_check, CamEngine, EngineRun, FindingCounts, JobCommand,
    JobEvent, JobFile, ManifestSummary, PipelineResult, Stage, StageRecord, Stopped, WorkRecord,
    GRID_CAP, MAX_RECORDED_FINDINGS, NO_SHOP, NO_SHOP_HINT, WORK_CAP,
};
use crate::research::Number;
use crate::result::ToolResult;
use crate::shop::MachineProfile;
use crate::state::{TenantState, MAX_STATEMENT_LEN};

/// The refusal when the engine's own summary disagrees with its reports.
pub const SUMMARY_MISMATCH: &str =
    "The engine's summary does not match its own reports. Nothing was recorded.";

pub(super) fn staff_only() -> ToolResult {
    ToolResult::refusal(
        "Machining jobs are staff-only.",
        "Ask an authorised staff member to run it.",
    )
}

pub(super) fn no_engine() -> ToolResult {
    ToolResult::refusal(
        "This hub has no CAM engine, so jobs cannot be read or run.",
        "Run the command with lsh, which has the engine. Nothing was changed.",
    )
}

fn no_shop() -> ToolResult {
    ToolResult::refusal(NO_SHOP, NO_SHOP_HINT)
}

/// What a checked engine run gives the hub, before the commit.
struct Checked {
    stages: Vec<StageRecord>,
    stopped: Option<Stopped>,
    derived: reports::Derived,
    outputs: Vec<(Vec<u8>, &'static str)>,
    summary: Vec<u8>,
}

/// Checks an engine run against its own reports. `Err(refusal)` when it does not hold.
fn check_run(
    manifest: &Digest,
    mut run: EngineRun,
) -> Result<std::result::Result<Checked, ToolResult>> {
    let stopped_at = run.stopped.as_ref().map(|stopped| stopped.stage);
    let done = |stage: Stage| stopped_at.is_none_or(|at| stage < at);
    let consistent = run.plan.is_some() == done(Stage::Plan)
        && run.stage5.is_some() == done(Stage::Verify)
        && run.program_digest.is_some() == done(Stage::Post)
        && run.agreement.is_some() == done(Stage::Compare)
        && run.stage8.is_some() == done(Stage::Reverify);
    if !consistent {
        return Ok(Err(ToolResult::refusal(
            "The engine's outputs do not match the stage it stopped at. Nothing was recorded.",
            "This is a fault in the engine. Ask a person to look at it; do not retry.",
        )));
    }
    let derived = match reports::derive(manifest, run.program_digest.as_ref(), &run.outputs()) {
        Ok(derived) => derived,
        Err(error) => {
            return Ok(Err(ToolResult::refusal(
                format!(
                    "The engine's reports do not hold together: {error}. Nothing was recorded."
                ),
                "This is a fault in the engine. Ask a person to look at it; do not retry.",
            )))
        }
    };
    if derived.findings != run.findings || derived.facts != run.facts {
        return Ok(Err(ToolResult::refusal(
            SUMMARY_MISMATCH,
            "This is a fault in the engine. Ask a person to look at it; do not retry.",
        )));
    }
    let mut outputs = Vec::new();
    let mut stages = Vec::new();
    for stage in Stage::ALL {
        let output = match stage {
            Stage::Compile if done(stage) => Some(manifest.clone()),
            _ => run.output(stage).map(Digest::of),
        };
        // The bytes move into the commit; nothing is copied.
        if let (Some(name), Some(bytes)) = (stage.stored_name(), run.take_output(stage)) {
            outputs.push((bytes, name));
        }
        stages.push(StageRecord {
            stage,
            done: done(stage),
            output,
        });
    }
    let summary = serde_json::to_vec(&json!({
        "operations": run.operations,
        "reports": derived.display,
    }))?;
    let stopped = run.stopped.map(|stopped| Stopped {
        stage: stopped.stage,
        error: bounded_text(
            if stopped.error.trim().is_empty() {
                "the engine gave no text"
            } else {
                &stopped.error
            },
            MAX_STATEMENT_LEN,
        ),
    });
    Ok(Ok(Checked {
        stages,
        stopped,
        derived,
        outputs,
        summary,
    }))
}

impl Hub {
    pub(super) fn cam(&self) -> Option<&dyn CamEngine> {
        self.cam.as_deref()
    }

    /// The declared record of a shop machine, or none when no shop is set or
    /// the machine is not declared there.
    pub(super) fn machine_record(
        &self,
        shop: Option<(&TenantId, &TenantState)>,
        name: &str,
    ) -> Result<Option<MachineProfile>> {
        let Some((shop_tenant, shop_state)) = shop else {
            return Ok(None);
        };
        let Some(digest) = shop_state.machine_profiles.get(name) else {
            return Ok(None);
        };
        let profile: MachineProfile = self.read_record(shop_tenant, digest)?;
        profile.validate()?;
        Ok(Some(profile))
    }

    /// Plans the job commands that do not run the engine.
    pub(super) fn plan_job(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        command: JobCommand,
    ) -> Result<Plan> {
        let artifact = |digest: &Digest| self.stored_report(context, state, digest);
        let env = ReadEnv {
            state,
            shop: shop.map(|(_, shop)| shop),
            artifact: &artifact,
            engine: self.cam().map(CamEngine::revision),
            cam: self.cam(),
            actor: &context.actor,
        };
        Ok(Plan::new(match command {
            JobCommand::Import { bytes } => {
                return self.plan_job_import(context, state, shop, bytes);
            }
            JobCommand::Draft { draft } => self.job_draft(context, state, shop, &draft)?,
            JobCommand::SetupForm { draft, from } => {
                self.job_setup_form(context, shop, &draft, from.as_ref())?
            }
            JobCommand::DeclareSetup {
                setup,
                machine,
                spec,
            } => {
                return self.plan_declare_setup(context, state, shop, setup, machine, spec);
            }
            JobCommand::MaterialForm { draft } => self.job_material_form(context, shop, &draft)?,
            JobCommand::DeclareMaterialForces { forces, spec } => {
                return self.plan_declare_material_forces(context, state, forces, spec);
            }
            JobCommand::DraftFrom { job, version } => {
                self.job_draft_from(context, state, shop, &job, version.as_ref())?
            }
            JobCommand::List => reads::list(&env)?,
            JobCommand::Show { job, version } => reads::show(&env, &job, version.as_ref())?,
            JobCommand::ShowResult { result } => reads::result(&env, &result)?,
            JobCommand::SetupSheet { result } => match self.cam() {
                Some(cam) => sheet::setup_sheet(&env, cam, &result)?,
                None => no_engine(),
            },
            JobCommand::Toolpath { result } => crate::job::toolpath::toolpath(&env, &result)?,
            JobCommand::Gate { result } => match self.cam() {
                Some(cam) => {
                    let machine = |name: &str| self.machine_record(shop, name);
                    let gate_env = GateEnv {
                        read: &env,
                        tenant: &context.tenant,
                        shop_tenant: shop.map(|(tenant, _)| tenant),
                        machine: &machine,
                    };
                    release_gate::gate(&gate_env, cam, &result)?
                }
                None => no_engine(),
            },
            JobCommand::Run { .. }
            | JobCommand::Recheck { .. }
            | JobCommand::Export { .. }
            | JobCommand::QualificationExport { .. } => {
                return Err(Error::invalid("job command", "it runs on the engine path"));
            }
            command @ (JobCommand::AcceptFinding { .. }
            | JobCommand::Approve { .. }
            | JobCommand::WithdrawApproval { .. }
            | JobCommand::Qualify { .. }
            | JobCommand::DeclareStock { .. }
            | JobCommand::DeclareFixture { .. }
            | JobCommand::ShopRecords) => {
                return self.plan_job_record(context, state, command);
            }
        }))
    }

    fn plan_job_import(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        bytes: Vec<u8>,
    ) -> Result<Plan> {
        let Some(cam) = self.cam() else {
            return Ok(Plan::new(no_engine()));
        };
        let Some(checked) = crate::job::check_import(
            cam,
            &context.tenant,
            state,
            shop.map(|(_, shop)| shop),
            &bytes,
        )?
        else {
            return Ok(Plan::new(no_shop()));
        };
        let crate::job::ImportCheck { file, summary, .. } = checked;
        let job = JobId::parse(&summary.job_id)?;
        let version = Digest::of(&bytes);
        let record = state.jobs.jobs.get(&job);
        let versions = record.map_or(0, |record| record.versions.len()) + 1;
        let again = record
            .and_then(|record| record.number(&version))
            .map(|number| format!(" It is the job file of version {number} again."))
            .unwrap_or_default();
        let index = StoredVersion::read(job.clone(), versions, version.clone(), &bytes)?.index()?;
        let mut plan = Plan::new(ToolResult::success(""));
        plan.add_artifact(state, bytes, "application/json", "job-file.json");
        let summary_digest = plan.add_artifact(
            state,
            serde_json::to_vec(&summary)?,
            "application/json",
            "job-summary.json",
        );
        state
            .jobs
            .check_new_version(&job, &version, &summary_digest)?;
        let mut result = ToolResult::success(format!(
            "Imported job {job}, version {versions}, for revision {}.{again}",
            summary.revision
        ))
        .artifact(version.clone())
        .meta("job", job.as_str())
        .meta("version", version.as_str())
        .meta("versions", versions)
        .meta("revision", summary.revision.as_str())
        .meta("machine", file.machine.clone())
        .meta("library_tools", serde_json::to_value(file.tool_refs())?)
        .next("Run it with job.run.");
        result
            .findings
            .extend(state.superseded_text(&summary.revision));
        if file.machine.is_none() {
            result.findings.push(
                "This is a bare manifest: it names no shop machine, so it can run but can never be exported."
                    .to_owned(),
            );
        }
        for typed in &summary.typed_tools {
            result.findings.push(format!(
                "Tool {} is typed in the manifest, not taken from the tool library, so it has no shop record and the job cannot be exported.",
                typed.record_id
            ));
        }
        plan.result = result;
        plan.kinds.push(EventKind::Job {
            record: JobEvent::JobImported {
                job,
                version,
                revision: summary.revision,
                machine: file.machine.clone(),
                library_tools: file.tool_refs(),
                summary: summary_digest,
                index: Some(index),
            },
        });
        Ok(plan)
    }

    /// `job.run` and `job.recheck`: the checks before the engine runs, then
    /// `run`, which plans with no lock and commits under the locks.
    pub(super) fn run_job_engine(
        &self,
        context: &Context,
        via_gateway: bool,
        run: impl FnOnce(&dyn CamEngine, TenantState) -> Result<ToolResult>,
    ) -> Result<ToolResult> {
        if context.role != Role::Staff {
            return Ok(staff_only());
        }
        let Some(cam) = self.cam() else {
            return Ok(no_engine());
        };
        let state = self.state(&context.tenant)?;
        if via_gateway && state.products.sourcing.is_declared(&context.actor) {
            return Ok(Self::gateway_approver_refusal(
                &context.tenant,
                &context.actor,
            ));
        }
        self.can_sign(context, &state)?;
        run(cam, state)
    }

    pub(super) fn checked_link(
        &self,
        context: &Context,
        state: &TenantState,
        command: &Command,
    ) -> Result<()> {
        if let Some(link) = &context.run {
            state.ledger.check_link(link, command.kind())?;
            state.ledger.check_action(&link.run, command)?;
        }
        Ok(())
    }

    pub(super) fn job_run(
        &self,
        context: &Context,
        cam: &dyn CamEngine,
        state: TenantState,
        job: JobId,
        version: Option<Digest>,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        let command = Command::Job(JobCommand::Run {
            job: job.clone(),
            version: version.clone(),
        });
        let Some(shop) = self.shop.clone() else {
            return Ok(no_shop());
        };
        self.checked_link(context, &state, &command)?;
        let shop_snapshot = if shop == context.tenant {
            None
        } else {
            Some(self.state(&shop)?)
        };
        let shop_view = shop_snapshot.as_ref().unwrap_or(&state);
        let record = state.jobs.job(&job)?;
        let found = record.chosen(&job, version.as_ref())?.clone();
        if !state.revisions.contains_key(&found.revision) {
            return Err(Error::not_found("revision", &found.revision));
        }
        let file = JobFile::parse(&self.artifacts.get(&context.tenant, &found.version)?)?;
        let summary: ManifestSummary =
            serde_json::from_slice(&self.artifacts.get(&context.tenant, &found.summary)?)?;
        let [x, y, z] = summary.divisions;
        let grid = u64::from(x)
            .saturating_mul(u64::from(y))
            .saturating_mul(u64::from(z));
        if grid > GRID_CAP {
            return Ok(ToolResult::refusal(
                format!(
                    "The stock grid has {grid} cells ({x} by {y} by {z} divisions), over the cap of {GRID_CAP}. Nothing was run."
                ),
                "Coarsen the stock divisions or split the job, then import it again.",
            ));
        }
        let resolution = file.resolve_library(shop_view)?;
        let resolved = cam.resolve(&file.manifest, &resolution.tools)?;
        let manifest = Digest::of(&resolved);
        let work = match cam.estimate(&resolved)? {
            Some(estimate) => {
                let work = estimate.work();
                if work > WORK_CAP {
                    // What to change is what makes most of the work.
                    let hint = if estimate.metal as f64 > estimate.simulation() {
                        "Widen the step-over (stepover_mm), or cut in fewer levels: the passes lie so close together that finding the metal each one meets takes most of the work. Then import the job again."
                    } else {
                        "Coarsen the grid, lower verification_subdivisions, widen the step-over or split the job, then import it again."
                    };
                    return Ok(ToolResult::refusal(
                        format!(
                            "Work estimate {work:.2e} (cells {}, moves {}, subdivisions {}, twice for stage 8, and {:.2e} to find the metal each move meets) is over the cap of {WORK_CAP:.2e}. Nothing was run.",
                            estimate.cells, estimate.moves, estimate.subdivisions, estimate.metal as f64
                        ),
                        hint,
                    ));
                }
                Some(WorkRecord {
                    divisions: summary.divisions,
                    cells: estimate.cells,
                    moves: estimate.moves,
                    subdivisions: estimate.subdivisions,
                    metal: Some(estimate.metal),
                    work: Number::new(work)?,
                })
            }
            None => None,
        };
        let run = cam.run(&resolved)?;
        let checked = match check_run(&manifest, run)? {
            Ok(checked) => checked,
            Err(refusal) => return Ok(refusal),
        };

        // Commit: under the locks, against the state as it is now. When the
        // person must sign what the run found, they are asked with no lock
        // held and this part is done again; the engine is not.
        self.signing(|given| {
        let (writer, _shop_lock) = self.lock_pair(&context.tenant, &shop)?;
        let at_ms = given.map_or_else(|| self.clock.now_ms(), |given| given.at_ms);
        let shop_now = self.shop_snapshot(&context.tenant, &shop)?;
        let slot = self.slot(&context.tenant)?;
        let mut cached = Self::lock(&slot)?;
        let state_now = self.loaded(&mut cached, &context.tenant)?;
        if via_gateway && state_now.products.sourcing.is_declared(&context.actor) {
            return Ok(Try::Done(Self::gateway_approver_refusal(
                &context.tenant,
                &context.actor,
            )));
        }
        self.checked_link(context, state_now, &command)?;
        let shop_view_now = shop_now.as_ref().unwrap_or(state_now);
        let changed = |reason: String| {
            ToolResult::refusal(
                format!("The tool library changed while the job ran: {reason}. Run it again."),
                "Run the job again with job.run. Nothing was recorded.",
            )
        };
        let now = match file.resolve_library(shop_view_now) {
            Ok(now) => now,
            Err(error) => return Ok(Try::Done(changed(error.to_string()))),
        };
        if Digest::of(&cam.resolve(&file.manifest, &now.tools)?) != manifest {
            return Ok(Try::Done(changed(library_change_text(
                &resolution.entries,
                &now.entries,
            ))));
        }
        let check = tool_check(shop_view_now, file.machine.as_deref(), &found.library_tools);
        let counts = FindingCounts::of(&checked.derived.findings);
        let content = PipelineResult {
            job: job.clone(),
            version: found.version.clone(),
            revision: found.revision.clone(),
            manifest: manifest.clone(),
            library_digest: now.digest()?,
            library: now.entries,
            tool_check: check,
            engine: cam.revision(),
            stages: checked.stages.clone(),
            stopped: checked.stopped.clone(),
            digests: checked.derived.digests.clone(),
            facts: checked.derived.facts,
            findings: checked
                .derived
                .findings
                .iter()
                .take(MAX_RECORDED_FINDINGS)
                .cloned()
                .collect(),
            finding_counts: counts,
            work,
            summary: Digest::of(&checked.summary),
        };
        let id = content.id()?;
        let (word, text) = reads::state_text(&content);
        let passed = content.passed();
        let mut result = ToolResult::success(format!("Ran job {job}: {text}."))
            .meta("result", id.as_str())
            .meta("job", job.as_str())
            .meta("version", found.version.as_str())
            .meta("manifest", manifest.as_str())
            .meta("passed", passed)
            .meta("state", word)
            .meta("state_text", text)
            .meta(
                "finding_counts",
                serde_json::to_value(content.finding_counts)?,
            )
            .meta("facts", serde_json::to_value(content.facts)?)
            .meta("tool_check", content.tool_check.word())
            .meta("engine", content.engine)
            .next("Read every stage, finding and number with job.result.");
        result
            .findings
            .extend(state_now.superseded_text(&content.revision));
        if let Some(stopped) = &content.stopped {
            result.findings.push(format!(
                "Stopped at {}: {}",
                stopped.stage.title().to_lowercase(),
                stopped.error
            ));
        }
        if counts.total() > content.findings.len() as u64 {
            result.findings.push(format!(
                "{} findings; the first {MAX_RECORDED_FINDINGS} are recorded one by one and the rest as counts only, so this result cannot be released.",
                counts.total()
            ));
        }
        let mut plan = Plan::new(result);
        plan.add_artifact(state_now, resolved.clone(), "application/json", "job-manifest.json");
        for (bytes, name) in &checked.outputs {
            plan.add_artifact(state_now, bytes.clone(), "application/json", name);
        }
        plan.add_artifact(
            state_now,
            checked.summary.clone(),
            "application/json",
            "job-result-summary.json",
        );
        plan.kinds.push(EventKind::Job {
            record: JobEvent::JobPipelineRecorded {
                result: id,
                content: Box::new(content),
            },
        });
        self.commit_plan(&mut cached, context, &writer, at_ms, plan, given)
        })
    }

    pub(super) fn job_recheck(
        &self,
        context: &Context,
        cam: &dyn CamEngine,
        state: &TenantState,
        result: Digest,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        let command = Command::Job(JobCommand::Recheck {
            result: result.clone(),
        });
        self.checked_link(context, state, &command)?;
        let content = state.jobs.result(&result)?.content.clone();
        let resolved = self.artifacts.get(&context.tenant, &content.manifest)?;
        let run = cam.run(&resolved)?;
        let checked = match check_run(&content.manifest, run)? {
            Ok(checked) => checked,
            Err(refusal) => return Ok(refusal),
        };
        let mut differed = Vec::new();
        if checked.stopped.as_ref().map(|s| s.stage) != content.stopped.as_ref().map(|s| s.stage) {
            differed.push("stopped stage".to_owned());
        }
        for (name, before, now) in [
            ("plan", &content.digests.plan, &checked.derived.digests.plan),
            (
                "verification",
                &content.digests.verification,
                &checked.derived.digests.verification,
            ),
            (
                "program",
                &content.digests.program,
                &checked.derived.digests.program,
            ),
            (
                "agreement",
                &content.digests.agreement,
                &checked.derived.digests.agreement,
            ),
            (
                "reverification",
                &content.digests.reverification,
                &checked.derived.digests.reverification,
            ),
        ] {
            if before != now {
                differed.push(format!("{name} digest"));
            }
        }
        for (before, now) in content.stages.iter().zip(&checked.stages) {
            if before.output != now.output {
                differed.push(format!("{} output", before.stage.as_str()));
            }
        }
        let agreed = differed.is_empty();
        let engine = cam.revision();
        let engine_changed = engine != content.engine;
        self.signing(|given| {
        let writer = self.log.lock_tenant(&context.tenant)?;
        let at_ms = given.map_or_else(|| self.clock.now_ms(), |given| given.at_ms);
        let slot = self.slot(&context.tenant)?;
        let mut cached = Self::lock(&slot)?;
        let state_now = self.loaded(&mut cached, &context.tenant)?;
        if via_gateway && state_now.products.sourcing.is_declared(&context.actor) {
            return Ok(Try::Done(Self::gateway_approver_refusal(
                &context.tenant,
                &context.actor,
            )));
        }
        self.checked_link(context, state_now, &command)?;
        let summary = match (agreed, engine_changed) {
            (true, _) => format!(
                "Recheck of result {result} under engine revision {engine}: every digest agreed."
            ),
            (false, true) => format!(
                "Recheck of result {result} under engine revision {engine}: {} differed. The result was made by engine revision {}, so the engine change is the likely cause.",
                differed.join(", "),
                content.engine
            ),
            (false, false) => format!(
                "Recheck of result {result} under the same engine revision {engine}: {} differed, so its inputs or the engine's environment changed.",
                differed.join(", ")
            ),
        };
        let plan = Plan::new(
            ToolResult::success(summary)
                .meta("result", result.as_str())
                .meta("agreed", agreed)
                .meta("passed", agreed)
                .meta("engine", engine)
                .meta("engine_changed", engine_changed)
                .meta("differed", differed.clone()),
        )
        .event(EventKind::Job {
            record: JobEvent::JobPipelineRechecked {
                result: result.clone(),
                engine,
                agreed,
                differed: differed.clone(),
                engine_changed,
            },
        });
        self.commit_plan(&mut cached, context, &writer, at_ms, plan, given)
        })
    }

    /// Derives a recorded result's findings and facts from its stored
    /// reports again, for `verify`.
    pub(super) fn rederive_job_result(
        &self,
        tenant: &TenantId,
        id: &Digest,
        content: &PipelineResult,
    ) -> Result<()> {
        let mut stored = BTreeMap::new();
        for stage in Stage::ALL {
            if let (Some(_), Some(digest)) = (stage.stored_name(), content.output(stage)) {
                stored.insert(stage, self.artifacts.get(tenant, digest)?);
            }
        }
        let derived = reports::derive(
            &content.manifest,
            content.digests.program.as_ref(),
            &Outputs::from_fn(|stage| stored.get(&stage).map(Vec::as_slice)),
        )?;
        let listed: Vec<_> = derived
            .findings
            .iter()
            .take(MAX_RECORDED_FINDINGS)
            .cloned()
            .collect();
        if derived.digests != content.digests
            || derived.facts != content.facts
            || FindingCounts::of(&derived.findings) != content.finding_counts
            || listed != content.findings
        {
            return Err(Error::invalid(
                "job result",
                format!("{id}: its stored reports do not give the findings and facts it records"),
            ));
        }
        Ok(())
    }
}
