//! Machining jobs on the hub: import, the pipeline run and recheck, and the reads.
//!
//! `job.run` and `job.recheck` run the engine, which can take minutes. So
//! they plan on snapshots of the workspace and the shop with no file lock
//! held, then take the locks and commit. At commit the hub resolves the
//! library tools again and requires the same resolved manifest; it does not
//! refuse on the workspace's sequence alone, because a run's events name
//! only the job version, the revision and artifacts, none of which can be
//! removed.

use serde_json::json;

use super::{Command, Context, Hub, Plan, Role};
use crate::error::{Error, Result};
use crate::event::{EventKind, TenantLock};
use crate::ids::{Digest, JobId, TenantId};
use crate::job::reads::{self, ReadEnv};
use crate::job::reports::{self, Outputs};
use crate::job::sheet;
use crate::job::{
    bounded_text, library_changes, tool_check, CamEngine, EngineRun, FindingCounts, JobCommand,
    JobEvent, JobFile, ManifestSummary, PipelineResult, Resolution, Stage, StageRecord, Stopped,
    WorkRecord, GRID_CAP, MAX_RECORDED_FINDINGS, NO_SHOP, NO_SHOP_HINT, WORK_CAP,
};
use crate::research::Number;
use crate::result::ToolResult;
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

fn no_engine() -> ToolResult {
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

fn stage_index(stage: Stage) -> usize {
    Stage::ALL.iter().position(|&s| s == stage).unwrap_or(0)
}

/// Checks an engine run against its own reports. `Err(refusal)` when it does not hold.
fn check_run(
    manifest: &Digest,
    run: EngineRun,
) -> Result<std::result::Result<Checked, ToolResult>> {
    let reached = run
        .stopped
        .as_ref()
        .map_or(Stage::ALL.len(), |stopped| stage_index(stopped.stage));
    let done = |stage: Stage| stage_index(stage) < reached;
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
    let derived = match reports::derive(
        manifest,
        run.program_digest.as_ref(),
        &Outputs {
            plan: run.plan.as_deref(),
            stage5: run.stage5.as_deref(),
            agreement: run.agreement.as_deref(),
            stage8: run.stage8.as_deref(),
        },
    ) {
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
        let stored = match stage {
            Stage::Plan => run.plan.clone().map(|bytes| (bytes, "job-plan.json")),
            Stage::Verify => run.stage5.clone().map(|bytes| (bytes, "job-stage5.json")),
            Stage::Compare => run
                .agreement
                .clone()
                .map(|bytes| (bytes, "job-decode-agreement.json")),
            Stage::Reverify => run.stage8.clone().map(|bytes| (bytes, "job-stage8.json")),
            Stage::Compile | Stage::Post | Stage::Decode => None,
        };
        let output = match (stage, &stored) {
            (Stage::Compile, _) if done(stage) => Some(manifest.clone()),
            (_, Some((bytes, _))) => Some(Digest::of(bytes)),
            _ => None,
        };
        if let Some(stored) = stored {
            outputs.push(stored);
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
    fn cam(&self) -> Option<&dyn CamEngine> {
        self.cam.as_deref()
    }

    fn read_env<'a>(
        &'a self,
        context: &'a Context,
        state: &'a TenantState,
        shop: Option<(&TenantId, &'a TenantState)>,
        artifact: &'a dyn Fn(&Digest) -> Result<Vec<u8>>,
    ) -> ReadEnv<'a> {
        let _ = context;
        ReadEnv {
            state,
            shop: shop.map(|(_, shop)| shop),
            artifact,
            engine: self.cam().map(CamEngine::revision),
        }
    }

    /// Plans the job commands that do not run the engine.
    pub(super) fn plan_job(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        command: JobCommand,
    ) -> Result<Plan> {
        let artifact = |digest: &Digest| -> Result<Vec<u8>> {
            if !state.artifacts.contains_key(digest) {
                return Err(Error::not_found("artifact", digest));
            }
            self.artifacts.get(&context.tenant, digest)
        };
        let env = self.read_env(context, state, shop, &artifact);
        Ok(Plan::new(match command {
            JobCommand::Import { bytes } => {
                return self.plan_job_import(context, state, shop, bytes);
            }
            JobCommand::List => reads::list(&env)?,
            JobCommand::Show { job, version } => reads::show(&env, &job, version.as_ref())?,
            JobCommand::ShowResult { result } => reads::result(&env, &result)?,
            JobCommand::SetupSheet { result } => match self.cam() {
                Some(cam) => sheet::setup_sheet(&env, cam, &result)?,
                None => no_engine(),
            },
            JobCommand::Run { .. } | JobCommand::Recheck { .. } => {
                return Err(Error::invalid("job command", "it runs on the engine path"));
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
        let file = JobFile::parse(&bytes)?;
        let summary = cam.read(&file.manifest)?;
        if summary.tenant != context.tenant {
            return Err(Error::invalid(
                "job manifest",
                format!(
                    "its tenant is {}, not {}; a job is imported into the tenant it names",
                    summary.tenant, context.tenant
                ),
            ));
        }
        if !state.revisions.contains_key(&summary.revision) {
            return Err(Error::not_found("revision", &summary.revision));
        }
        file.check_against(&summary)?;
        let job = JobId::parse(&summary.job_id)?;
        let resolution = match (&file.machine, shop) {
            (None, _) => Resolution::default(),
            (Some(_), None) => return Ok(Plan::new(no_shop())),
            (Some(_), Some((_, shop))) => file.resolve_library(shop)?,
        };
        cam.resolve(&file.manifest, &resolution.tools)?;
        let version = Digest::of(&bytes);
        if let Some(owner) = state.jobs.version_owner(&version) {
            return Err(Error::invalid(
                "job file",
                format!("this version is already imported, as a version of job {owner}"),
            ));
        }
        let versions = state
            .jobs
            .jobs
            .get(&job)
            .map_or(0, |record| record.versions.len())
            + 1;
        let mut plan = Plan::new(ToolResult::success(""));
        plan.add_artifact(state, bytes, "application/json", "job-file.json");
        let summary_digest = plan.add_artifact(
            state,
            serde_json::to_vec(&summary)?,
            "application/json",
            "job-summary.json",
        );
        let mut result = ToolResult::success(format!(
            "Imported job {job}, version {versions}, for revision {}.",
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
            },
        });
        Ok(plan)
    }

    /// `job.run` and `job.recheck`: plan with no lock, then commit under the locks.
    pub(super) fn run_job_engine(
        &self,
        context: &Context,
        command: JobCommand,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        if context.role != Role::Staff {
            return Ok(staff_only());
        }
        let Some(cam) = self.cam() else {
            return Ok(no_engine());
        };
        let state = self.state(&context.tenant)?;
        if via_gateway && state.products.sourcing.is_approver(&context.actor) {
            return Ok(Self::gateway_approver_refusal(
                &context.tenant,
                &context.actor,
            ));
        }
        match command {
            JobCommand::Run { job, version } => self.job_run(context, cam, state, job, version),
            JobCommand::Recheck { result } => self.job_recheck(context, cam, &state, result),
            other => self.run_planned(context, Command::Job(other), via_gateway),
        }
    }

    /// Takes the file locks of the workspace and the shop in tenant order,
    /// or one lock when they are the same tenant.
    fn lock_job_tenants(
        &self,
        tenant: &TenantId,
        shop: &TenantId,
    ) -> Result<(TenantLock, Option<TenantLock>)> {
        if tenant == shop {
            Ok((self.log.lock_tenant(tenant)?, None))
        } else if tenant < shop {
            let writer = self.log.lock_tenant(tenant)?;
            Ok((writer, Some(self.log.lock_tenant(shop)?)))
        } else {
            let reader = self.log.lock_tenant(shop)?;
            Ok((self.log.lock_tenant(tenant)?, Some(reader)))
        }
    }

    fn checked_link(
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

    fn job_run(
        &self,
        context: &Context,
        cam: &dyn CamEngine,
        state: TenantState,
        job: JobId,
        version: Option<Digest>,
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
        let found = match &version {
            Some(version) => record
                .version(version)
                .ok_or_else(|| Error::not_found("job version", format!("{version} of {job}")))?,
            None => record
                .latest()
                .ok_or_else(|| Error::not_found("job version", &job))?,
        }
        .clone();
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
                let work = estimate.cells as f64
                    * estimate.moves as f64
                    * f64::from(estimate.subdivisions)
                    * 2.0;
                if work > WORK_CAP {
                    return Ok(ToolResult::refusal(
                        format!(
                            "Work estimate {work:.2e} (cells {}, moves {}, subdivisions {}, twice for stage 8) is over the cap of {WORK_CAP:.2e}. Nothing was run.",
                            estimate.cells, estimate.moves, estimate.subdivisions
                        ),
                        "Coarsen the grid, lower verification_subdivisions or split the job, then import it again.",
                    ));
                }
                Some(WorkRecord {
                    divisions: summary.divisions,
                    cells: estimate.cells,
                    moves: estimate.moves,
                    subdivisions: estimate.subdivisions,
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

        // Commit: under the locks, against the state as it is now.
        let (writer, _shop_lock) = self.lock_job_tenants(&context.tenant, &shop)?;
        let at_ms = self.clock.now_ms();
        let shop_now = if shop == context.tenant {
            None
        } else {
            let slot = self.slot(&shop)?;
            let mut cached = Self::lock(&slot)?;
            Some(self.loaded(&mut cached, &shop)?.clone())
        };
        let slot = self.slot(&context.tenant)?;
        let mut cached = Self::lock(&slot)?;
        let state_now = self.loaded(&mut cached, &context.tenant)?;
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
            Err(error) => return Ok(changed(error.to_string())),
        };
        if Digest::of(&cam.resolve(&file.manifest, &now.tools)?) != manifest {
            let changes = library_changes(&resolution.entries, &now.entries);
            return Ok(changed(if changes.is_empty() {
                "a library tool changed".to_owned()
            } else {
                changes.join("; ")
            }));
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
            stages: checked.stages,
            stopped: checked.stopped,
            digests: checked.derived.digests,
            facts: checked.derived.facts,
            findings: checked
                .derived
                .findings
                .into_iter()
                .take(MAX_RECORDED_FINDINGS)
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
        plan.add_artifact(state_now, resolved, "application/json", "job-manifest.json");
        for (bytes, name) in checked.outputs {
            plan.add_artifact(state_now, bytes, "application/json", name);
        }
        plan.add_artifact(
            state_now,
            checked.summary,
            "application/json",
            "job-result-summary.json",
        );
        plan.kinds.push(EventKind::Job {
            record: JobEvent::JobPipelineRecorded {
                result: id,
                content: Box::new(content),
            },
        });
        self.commit_plan(&mut cached, context, &writer, at_ms, plan)
    }

    fn job_recheck(
        &self,
        context: &Context,
        cam: &dyn CamEngine,
        state: &TenantState,
        result: Digest,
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
        let writer = self.log.lock_tenant(&context.tenant)?;
        let at_ms = self.clock.now_ms();
        let slot = self.slot(&context.tenant)?;
        let mut cached = Self::lock(&slot)?;
        let state_now = self.loaded(&mut cached, &context.tenant)?;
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
                result,
                engine,
                agreed,
                differed,
                engine_changed,
            },
        });
        self.commit_plan(&mut cached, context, &writer, at_ms, plan)
    }

    /// Derives a recorded result's findings and facts from its stored
    /// reports again, for `verify`.
    pub(super) fn rederive_job_result(
        &self,
        tenant: &TenantId,
        id: &Digest,
        content: &PipelineResult,
    ) -> Result<()> {
        let read = |stage: Stage| -> Result<Option<Vec<u8>>> {
            content
                .output(stage)
                .map(|digest| self.artifacts.get(tenant, digest))
                .transpose()
        };
        let (plan, stage5, agreement, stage8) = (
            read(Stage::Plan)?,
            read(Stage::Verify)?,
            read(Stage::Compare)?,
            read(Stage::Reverify)?,
        );
        let derived = reports::derive(
            &content.manifest,
            content.digests.program.as_ref(),
            &Outputs {
                plan: plan.as_deref(),
                stage5: stage5.as_deref(),
                agreement: agreement.as_deref(),
                stage8: stage8.as_deref(),
            },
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
