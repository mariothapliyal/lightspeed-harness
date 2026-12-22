//! `job.export`: the one path by which a program leaves the hub
//! (`docs/21-jobs-and-setup-sheets.md`, export).
//!
//! It takes the workspace's and the shop's file locks, in tenant order or as
//! one lock, and holds them through the commit. Under them it runs the checks
//! before the gate and the gate on the state as it is now, makes the program
//! text again from the stored manifest and plan, and requires its SHA-256 to
//! be the digest the run recorded. Only then does it store the program, the
//! release record, the evidence bundle and the full setup sheet, with
//! `job_released`, in one commit, and return the program text for the file
//! the person chose. A refusal stores nothing and never holds the text.

use super::person_keys::Try;
use super::{Command, Context, Hub, Plan};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{ActorId, Digest, TenantId};
use crate::job::export;
use crate::job::reads::ReadEnv;
use crate::job::release_gate::{self, GateEnv};
use crate::job::sheet::{self, ReleaseHeader};
use crate::job::{CamEngine, GateOutcome, JobCommand, JobEvent, Release, Stage};
use crate::result::ToolResult;
use crate::state::TenantState;
use crate::study::rfc3339;

/// The refusal when the engine answers in a way the hub cannot release.
fn engine_fault(what: &str) -> ToolResult {
    ToolResult::refusal(
        format!("{what} Nothing was exported or stored."),
        "This is a fault in the engine. Ask a person to look at it; do not retry.",
    )
}

/// The keys of the gate's answer a refused export repeats.
const ANSWER_KEYS: [&str; 9] = [
    "result",
    "job",
    "manifest",
    "program",
    "passed",
    "before_gate",
    "conditions",
    "not_run",
    "allowed",
];

impl Hub {
    pub(super) fn job_export(
        &self,
        context: &Context,
        cam: &dyn CamEngine,
        result: Digest,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        let command = Command::Job(JobCommand::Export {
            result: result.clone(),
        });
        let shop = self.shop.clone();
        self.can_sign(context, &self.state(&context.tenant)?)?;
        // A person who must sign the release is asked with no lock held, and
        // then the gate runs again on the state as it is by then.
        self.signing(|given| {
            // Held through the commit, so neither tenant changes under the gate.
            let (writer, _shop_lock) = match &shop {
                Some(shop) => self.lock_pair(&context.tenant, shop)?,
                None => (self.log.lock_tenant(&context.tenant)?, None),
            };
            // One clock read: the release time on the sheet is the commit's.
            let at_ms = given.map_or_else(|| self.clock.now_ms(), |given| given.at_ms);
            let shop_now = match &shop {
                Some(shop) => self.shop_snapshot(&context.tenant, shop)?,
                None => None,
            };
            // The gate runs the engine, so it reads a copy: the file locks keep
            // the log still, and readers of the tenant do not wait on the engine.
            let (state, head) = self.snapshot(&context.tenant)?;
            if via_gateway && state.products.sourcing.is_declared(&context.actor) {
                return Ok(Try::Done(Self::gateway_approver_refusal(
                    &context.tenant,
                    &context.actor,
                )));
            }
            self.checked_link(context, &state, &command)?;
            let plan = {
                let state: &TenantState = &state;
                let shop_view = match (&shop, &shop_now) {
                    (Some(tenant), Some(found)) => Some((tenant, found)),
                    (Some(tenant), None) => Some((tenant, state)),
                    (None, _) => None,
                };
                match self.plan_export(context, cam, state, shop_view, &result, at_ms)? {
                    Ok(plan) => plan,
                    Err(refusal) => return Ok(Try::Done(refusal)),
                }
            };
            let slot = self.slot(&context.tenant)?;
            let mut cached = Self::lock(&slot)?;
            self.loaded(&mut cached, &context.tenant)?;
            if cached
                .as_ref()
                .is_none_or(|entry| entry.head_digest != head)
            {
                return Err(Error::invalid(
                    "event log",
                    "it changed while its lock was held; read it again and retry",
                ));
            }
            self.commit_plan(&mut cached, context, &writer, at_ms, plan, given)
        })
    }

    /// The gate on the state under the locks, then the export's records.
    /// `Err(refusal)` stores nothing.
    fn plan_export(
        &self,
        context: &Context,
        cam: &dyn CamEngine,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        id: &Digest,
        at_ms: u64,
    ) -> Result<std::result::Result<Plan, ToolResult>> {
        let artifact = |digest: &Digest| self.stored_report(context, state, digest);
        let read = ReadEnv {
            state,
            shop: shop.map(|(_, found)| found),
            artifact: &artifact,
            engine: Some(cam.revision()),
            cam: Some(cam),
            actor: &context.actor,
        };
        let machine = |name: &str| self.machine_record(shop, name);
        let env = GateEnv {
            read: &read,
            tenant: &context.tenant,
            shop_tenant: shop.map(|(tenant, _)| tenant),
            machine: &machine,
        };
        let mut evaluation = release_gate::evaluate(&env, cam, id)?;
        let program = evaluation.program.take();
        let content = &state.jobs.result(id)?.content;
        if !evaluation.passed() {
            // The text is dropped before the refusal is worded.
            let made_again = program.map(|program| program.digest().clone());
            let (answer, why) = release_gate::answer(&env, id, &evaluation, made_again.as_ref())?;
            let mut refusal = ToolResult::refusal(
                format!(
                    "Export refused for result {id} of job {}: {}. Nothing was exported or stored.",
                    content.job,
                    why.as_deref().unwrap_or("the release gate did not pass")
                ),
                "Read the gate with job.gate, put right each failure it names, then export again.",
            );
            refusal.findings = release_gate::failure_lines(&answer);
            for key in ANSWER_KEYS {
                if let Some(value) = answer.metadata.get(key) {
                    refusal.metadata.insert(key.to_owned(), value.clone());
                }
            }
            return Ok(Err(refusal));
        }
        let (Some(program), Some(GateOutcome::Passed(released)), Some(evidence), Some(shop)) = (
            program,
            evaluation.outcome,
            evaluation.evidence,
            env.shop_tenant,
        ) else {
            return Ok(Err(engine_fault(
                "The gate passed with no program, no release, no evidence or no shop.",
            )));
        };
        // Checked by "Program unchanged" already; checked again where it is used.
        if Some(program.digest()) != content.digests.program.as_ref() {
            return Ok(Err(ToolResult::refusal(
                "The program made again does not match the verified program. Nothing was exported.",
                "Run the job again with job.run, then read the gate again.",
            )));
        }
        if Digest::of(&released.release_record) != released.release_digest {
            return Ok(Err(engine_fault(
                "The engine's release record does not hash to its release digest.",
            )));
        }
        let approvers: Vec<_> = state
            .jobs
            .approvals_of(&content.manifest, program.digest())
            .map(|found| (found.by.clone(), found.at_ms))
            .collect();
        if approvers.is_empty() {
            return Ok(Err(engine_fault(
                "The gate passed with no approval of this manifest and program.",
            )));
        }
        // A release cannot be older than an approval or acceptance it rests
        // on. The log does not order times, so a clock set back is caught here.
        let later = approvers
            .iter()
            .map(|(by, at)| ("approved", by, *at))
            .chain(
                state
                    .jobs
                    .acceptances_of(&content.manifest)
                    .map(|found| ("accepted a finding", &found.by, found.at_ms)),
            )
            .filter(|(_, _, at)| *at > at_ms)
            .max_by_key(|(_, _, at)| *at);
        if let Some((what, by, at)) = later {
            return Ok(Err(ToolResult::refusal(
                format!(
                    "The hub's clock reads {}, earlier than when {by} {what} at {}. A release cannot be older than the records it rests on. Nothing was exported or stored.",
                    rfc3339(at_ms),
                    rfc3339(at)
                ),
                "Check this computer's clock, then export again.",
            )));
        }
        let header = ReleaseHeader {
            digest: released.release_digest.clone(),
            at_ms,
            by: context.actor.clone(),
            approvers,
            shop: shop.clone(),
            shop_records: evidence.shop_records,
        };
        let built = match sheet::build(&read, cam, id, Some(&header))? {
            Ok(built) => built,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let mut plan = Plan::new(ToolResult::success(""));
        let digest = program.digest().clone();
        let text = program.into_text();
        let lines = text.lines().count();
        let program_artifact = plan.add_artifact(
            state,
            text.clone().into_bytes(),
            "text/plain",
            &format!("{}.nc", content.job),
        );
        let release = plan.add_artifact(
            state,
            released.release_record,
            "application/json",
            "job-release-record.json",
        );
        let evidence = plan.add_artifact(
            state,
            released.evidence_bundle,
            "application/json",
            "job-evidence-bundle.json",
        );
        let sheet_artifact = plan.add_artifact(
            state,
            built.bytes,
            "application/json",
            "job-setup-sheet.json",
        );
        if program_artifact != digest
            || release != released.release_digest
            || sheet_artifact != built.digest
        {
            return Ok(Err(engine_fault(
                "The stored files do not hash to the digests the release names.",
            )));
        }
        let mut reply = ToolResult::success(format!(
            "Released job {}, result {id}: program {} ({lines} lines), release {release}, at {}.",
            content.job,
            digest,
            rfc3339(at_ms)
        ))
        .artifact(program_artifact.clone())
        .artifact(sheet_artifact.clone())
        .meta("result", id.as_str())
        .meta("job", content.job.as_str())
        .meta("version", content.version.as_str())
        .meta("manifest", content.manifest.as_str())
        .meta("program", digest.as_str())
        .meta("lines", lines)
        .meta("release_digest", release.as_str())
        .meta("evidence", evidence.as_str())
        .meta("sheet", sheet_artifact.as_str())
        .meta("sheet_digest", built.digest.as_str())
        .meta("released", true)
        .meta("released_at", rfc3339(at_ms))
        .meta("by", context.actor.as_str())
        .meta("shop", shop.as_str())
        .meta("engine", cam.revision())
        .next("Print the released setup sheet with job.setup_sheet, and make the checks at the machine before the first run.");
        reply.findings.push(format!(
            "The program is stored in the hub as artifact {}. Run it only on shop machine {} with the setup sheet's checks made.",
            digest,
            env.read
                .state
                .jobs
                .machine_of(content)?
                .unwrap_or("named on the sheet")
        ));
        // The text is in this answer only for the file the person chose.
        plan.result = reply.meta("text", text);
        plan.kinds.push(EventKind::Job {
            record: JobEvent::JobReleased {
                result: id.clone(),
                release,
                program: program_artifact,
                evidence,
                sheet: sheet_artifact,
                shop: shop.clone(),
                engine: cam.revision(),
            },
        });
        Ok(Ok(plan))
    }

    /// Re-derives one recorded release from its stored files, for `verify`:
    /// the release record, evidence bundle and setup sheet describe the
    /// result and program, every approver had approved them by the release,
    /// and the stored program hashes to its digest. With the engine revision
    /// that exported it, the stored program is exactly the text the stored
    /// plan posts; a later engine may word the same toolpath differently.
    pub(super) fn rederive_job_release(
        &self,
        tenant: &TenantId,
        state: &TenantState,
        release: &Release,
    ) -> Result<()> {
        let content = &state.jobs.result(&release.result)?.content;
        let record = self.artifacts.get(tenant, &release.release)?;
        let evidence = self.artifacts.get(tenant, &release.evidence)?;
        let sheet = self.artifacts.get(tenant, &release.sheet)?;
        let approved = |by: &ActorId| {
            state
                .jobs
                .approvals_of(&content.manifest, &release.program)
                .any(|found| &found.by == by && found.at_ms <= release.at_ms)
        };
        export::check_files(
            tenant,
            content,
            release,
            &export::ReleaseFiles {
                record: &record,
                evidence: &evidence,
                sheet: &sheet,
            },
            &approved,
        )?;
        let stored = self.artifacts.get(tenant, &release.program)?;
        if Digest::of(&stored) != release.program {
            return Err(Error::invalid(
                "job release",
                format!(
                    "release {}: the stored program does not hash to its program digest",
                    release.release
                ),
            ));
        }
        // The post is made again only by the engine revision that made it at
        // export: a later engine may word the same toolpath differently.
        let same_engine = self.cam().filter(|cam| cam.revision() == release.engine);
        if let (Some(cam), Some(plan)) = (same_engine, content.output(Stage::Plan)) {
            let manifest = self.artifacts.get(tenant, &content.manifest)?;
            let plan = self.artifacts.get(tenant, plan)?;
            if cam.post(&manifest, &plan)?.text().as_bytes() != stored.as_slice() {
                return Err(Error::invalid(
                    "job release",
                    format!(
                        "release {}: the stored program is not the text the stored plan posts",
                        release.release
                    ),
                ));
            }
        }
        Ok(())
    }
}
