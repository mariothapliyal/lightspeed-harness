//! The records the release gate reads: acceptances, approvals and
//! qualification steps in the workspace, and stock and fixtures in the shop.
//!
//! Accept, approve and qualify are a named person's acts: an approver in the
//! tenant's sourcing policy. The rule is checked here, so the refusal comes
//! first, and again by `TenantState::apply_entry` on write and on replay.
//! None of these records holds or makes program text.

use serde_json::Value;

use super::{Context, Hub, Plan};
use crate::canonical;
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{ActorId, Digest, TenantId};
use crate::job::approval::ApprovalBasis;
use crate::job::qualification_export;
use crate::job::qualified::{self, QualifiedEnv};
use crate::job::records::{
    not_named, ACCEPT_FINDING, APPROVE_RELEASE, RECORD_QUALIFICATION, WITHDRAW_APPROVAL,
};
use crate::job::requirements;
use crate::job::{
    FindingCounts, JobCommand, JobEvent, PipelineResult, QUALIFICATION_STEPS,
    QUALIFY_BEFORE_PHASE_5,
};
use crate::result::ToolResult;
use crate::state::TenantState;
use crate::study::rfc3339;

/// The refusal when stock, a fixture or a machine setup is declared outside the shop.
pub(super) fn not_the_shop(what: &str, shop: Option<&TenantId>, tenant: &TenantId) -> ToolResult {
    match shop {
        None => ToolResult::refusal(
            format!("{what} is declared in the shop tenant, and no shop is set. Nothing was recorded."),
            "Set the shop tenant in the app's Settings, or pass --shop to lsh, then declare it as the shop.",
        ),
        Some(shop) => ToolResult::refusal(
            format!("{what} is declared in the shop tenant, {shop}, not in {tenant}. Nothing was recorded."),
            format!("Declare it as tenant {shop}, where the tools and machines are."),
        ),
    }
}

fn named(state: &TenantState, actor: &ActorId, action: &str) -> Result<()> {
    if state.products.sourcing.is_approver(actor) {
        Ok(())
    } else {
        Err(not_named(actor, action))
    }
}

/// What is still open on a result, in words, from its open finding counts.
fn still_open(open: FindingCounts) -> Vec<String> {
    let mut words = Vec::new();
    if open.blocking > 0 {
        words.push(format!(
            "{} blocking finding(s) of this manifest are not accepted.",
            open.blocking
        ));
    }
    if open.uncertain > 0 {
        words.push(format!(
            "{} uncertain finding(s) cannot be accepted, so this manifest cannot be released.",
            open.uncertain
        ));
    }
    words
}

/// The finding counts of a result not yet accepted for its manifest.
pub(crate) fn open_counts(state: &TenantState, content: &PipelineResult) -> FindingCounts {
    let accepted = content
        .findings
        .iter()
        .filter(|row| state.jobs.acceptance(&content.manifest, &row.id).is_some())
        .count() as u64;
    FindingCounts {
        blocking: content.finding_counts.blocking.saturating_sub(accepted),
        uncertain: content.finding_counts.uncertain,
    }
}

impl Hub {
    pub(super) fn plan_job_record(
        &self,
        context: &Context,
        state: &TenantState,
        command: JobCommand,
    ) -> Result<Plan> {
        let actor = &context.actor;
        match command {
            JobCommand::AcceptFinding {
                result,
                finding,
                reason,
            } => {
                named(state, actor, ACCEPT_FINDING)?;
                let content = &state.jobs.result(&result)?.content;
                let row = state.jobs.acceptable(&result, &finding)?;
                let record = JobEvent::JobFindingAccepted {
                    result: result.clone(),
                    manifest: content.manifest.clone(),
                    finding: finding.clone(),
                    reason: reason.clone(),
                };
                let mut reply = ToolResult::success(format!(
                    "Accepted finding {finding} ({} {}) of job {} for manifest {}, as {actor}: {}",
                    row.severity,
                    row.code,
                    content.job,
                    content.manifest,
                    reason.trim()
                ))
                .meta("result", result.as_str())
                .meta("manifest", content.manifest.as_str())
                .meta("finding", finding.as_str())
                .meta("by", actor.as_str())
                .next("The acceptance holds for this manifest only. A new run with a changed manifest needs its findings accepted again.");
                // Counted with this acceptance, which is not recorded yet.
                let mut open = open_counts(state, content);
                open.blocking = open.blocking.saturating_sub(1);
                reply.findings = still_open(open);
                Ok(Plan::new(reply).event(EventKind::Job { record }))
            }
            JobCommand::Approve { result } => {
                named(state, actor, APPROVE_RELEASE)?;
                let content = &state.jobs.result(&result)?.content;
                let Some(program) = content
                    .digests
                    .program
                    .clone()
                    .filter(|_| content.stopped.is_none())
                else {
                    return Err(Error::invalid(
                        "approval",
                        format!(
                            "result {result} stopped at {}, so it has no program to approve",
                            content
                                .stopped
                                .as_ref()
                                .map_or("post", |stopped| stopped.stage.as_str())
                        ),
                    ));
                };
                let record = JobEvent::JobApproved {
                    result: result.clone(),
                    manifest: content.manifest.clone(),
                    program: program.clone(),
                    basis: Some(Box::new(ApprovalBasis::of(state, content)?)),
                };
                let mut reply = ToolResult::success(format!(
                    "Approved job {}: manifest {} and program {}, as {actor}.",
                    content.job, content.manifest, program
                ))
                .meta("result", result.as_str())
                .meta("manifest", content.manifest.as_str())
                .meta("program", program.as_str())
                .meta("by", actor.as_str())
                .next("The approval holds for this manifest and program on this shop machine only, and stops counting when something it rests on changes: a requirement or answer about the part, its geometry inspection or requirements check, or an accepted finding.");
                reply.findings = still_open(open_counts(state, content));
                // What the approval covers that no check does.
                let artifact = |digest: &Digest| self.stored_report(context, state, digest);
                let requirements = requirements::read(state, content, &artifact);
                reply.findings.extend(
                    requirements
                        .not_checked
                        .iter()
                        .map(|found| format!("The hub cannot check this requirement, so your approval covers it: {found}.")),
                );
                Ok(Plan::new(reply).event(EventKind::Job { record }))
            }
            JobCommand::WithdrawApproval { result, reason } => {
                named(state, actor, WITHDRAW_APPROVAL)?;
                let content = &state.jobs.result(&result)?.content;
                let Some(program) = content.digests.program.clone() else {
                    return Err(Error::invalid(
                        "approval withdrawal",
                        format!(
                            "result {result} has no program, so it has no approval to take back"
                        ),
                    ));
                };
                let mut givers: Vec<&str> = state
                    .jobs
                    .standing_approvals(&content.manifest, &program)
                    .map(|found| found.by.as_str())
                    .collect();
                givers.sort_unstable();
                givers.dedup();
                let mut reply = ToolResult::success(format!(
                    "Took back the approval of job {} given by {}, as {actor}: {}. Its program cannot be exported until a named person approves it again.",
                    content.job,
                    givers.join(" and "),
                    reason.trim_end_matches('.')
                ))
                .meta("result", result.as_str())
                .meta("manifest", content.manifest.as_str())
                .meta("program", program.as_str())
                .meta("given_by", serde_json::json!(givers))
                .meta("reason", reason.as_str())
                .meta("by", actor.as_str())
                .next("When the reason is dealt with, a named person can approve it again with job.approve.");
                // The hub cannot reach a file that has already left it.
                let mut copies: Vec<String> = state
                    .jobs
                    .releases
                    .iter()
                    .filter(|found| found.program == program)
                    .map(|found| format!("released at {} by {}", rfc3339(found.at_ms), found.by))
                    .collect();
                copies.extend(
                    state
                        .jobs
                        .qualification_exports
                        .iter()
                        .filter(|found| found.program == program)
                        .map(|found| {
                            format!(
                                "saved for qualification step {} at {} by {}",
                                found.step,
                                rfc3339(found.at_ms),
                                found.by
                            )
                        }),
                );
                if !copies.is_empty() {
                    reply.findings.push(format!(
                        "This program has already left the hub, and taking the approval back does not stop those files: {}. Find each one and take it off the machine.",
                        copies.join("; ")
                    ));
                }
                let record = JobEvent::JobApprovalWithdrawn {
                    result,
                    manifest: content.manifest.clone(),
                    program,
                    reason,
                };
                Ok(Plan::new(reply).event(EventKind::Job { record }))
            }
            JobCommand::Qualify {
                result,
                step,
                evidence,
                note,
            } => {
                named(state, actor, RECORD_QUALIFICATION)?;
                let Some(cam) = self.cam.as_deref() else {
                    return Ok(Plan::new(super::job_commands::no_engine()));
                };
                let content = &state.jobs.result(&result)?.content;
                let manifest = self.stored_report(context, state, &content.manifest)?;
                let artifact = |digest: &Digest| self.stored_report(context, state, digest);
                let steps = QualifiedEnv {
                    state,
                    cam,
                    artifact: &artifact,
                };
                let found = qualified::qualified(&steps, content, &manifest)?;
                qualified::check_next(&found, step)?;
                // A dry run or a test cut that nobody had the program for
                // cannot have happened.
                let export = if qualification_export::runs_program(step) {
                    match state.jobs.exported_for(&result, step).next_back() {
                        Some(found) => Some(found.file.clone()),
                        None => {
                            return Err(Error::invalid(
                                "qualification step",
                                qualification_export::not_exported(step, content),
                            ))
                        }
                    }
                } else {
                    None
                };
                let key = found.key;
                let title = usize::from(step)
                    .checked_sub(1)
                    .and_then(|index| QUALIFICATION_STEPS.get(index))
                    .copied()
                    .unwrap_or("not a step");
                let next = match step {
                    1 | 2 => format!(
                        "Save the program for step {} with job.qualification_export, run it at the machine, then record the step: {}.",
                        step + 1,
                        QUALIFICATION_STEPS[usize::from(step)]
                    ),
                    3 => format!(
                        "Record step {} next: {}.",
                        step + 1,
                        QUALIFICATION_STEPS[usize::from(step)]
                    ),
                    _ => {
                        "All four steps are recorded for this machine, profile and post.".to_owned()
                    }
                };
                let mut reply = ToolResult::success(format!(
                    "Recorded qualification step {step} of 4 ({title}) for shop machine {} with profile {} version {} and post {} {}, as {actor}.",
                    key.machine,
                    key.machine_profile_id,
                    key.machine_profile_version,
                    key.dialect_id,
                    key.post_version
                ))
                .artifact(evidence.clone())
                .meta("result", result.as_str())
                .meta("step", step)
                .meta("evidence", evidence.as_str())
                .meta("key", serde_json::to_value(&key)?)
                .meta("export", export.as_ref().map(Digest::as_str))
                .meta("by", actor.as_str())
                .next(next);
                reply.findings.push(QUALIFY_BEFORE_PHASE_5.to_owned());
                let record = JobEvent::JobQualificationRecorded {
                    result,
                    key,
                    step,
                    evidence,
                    note,
                    export,
                };
                Ok(Plan::new(reply).event(EventKind::Job { record }))
            }
            JobCommand::DeclareStock { stock, spec } => {
                if self.shop.as_ref() != Some(&context.tenant) {
                    return Ok(Plan::new(not_the_shop(
                        "Stock",
                        self.shop.as_ref(),
                        &context.tenant,
                    )));
                }
                spec.validate()?;
                let digest = canonical::digest(&spec)?;
                let reply = ToolResult::success(format!(
                    "Declared stock {stock}: {}, {}.",
                    spec.material,
                    spec.shape.text()
                ))
                .meta("stock", stock.as_str())
                .meta("digest", digest.as_str())
                .next("A job names it by this id as its stock record_id.");
                Ok(Plan::new(reply).event(EventKind::Job {
                    record: JobEvent::StockDeclared {
                        stock,
                        digest,
                        spec,
                    },
                }))
            }
            JobCommand::DeclareFixture { fixture, spec } => {
                if self.shop.as_ref() != Some(&context.tenant) {
                    return Ok(Plan::new(not_the_shop(
                        "A fixture",
                        self.shop.as_ref(),
                        &context.tenant,
                    )));
                }
                spec.validate()?;
                let digest = canonical::digest(&spec)?;
                let reply = ToolResult::success(format!(
                    "Declared fixture {fixture}: {}, {}.",
                    spec.kind.title(),
                    spec.description
                ))
                .meta("fixture", fixture.as_str())
                .meta("digest", digest.as_str())
                .next("A job names it by this id as a fixture record_id.");
                Ok(Plan::new(reply).event(EventKind::Job {
                    record: JobEvent::FixtureDeclared {
                        fixture,
                        digest,
                        spec,
                    },
                }))
            }
            JobCommand::ShopRecords => {
                let stock: Vec<Value> = state
                    .jobs
                    .stock
                    .iter()
                    .map(|(id, record)| record.view(id.as_str()))
                    .collect();
                let fixtures: Vec<Value> = state
                    .jobs
                    .fixtures
                    .iter()
                    .map(|(id, record)| record.view(id.as_str()))
                    .collect();
                let setups = state
                    .jobs
                    .setups
                    .iter()
                    .map(|(id, record)| record.view(id, record.current(&state.machine_profiles)))
                    .collect::<Result<Vec<Value>>>()?;
                let material_forces = state
                    .jobs
                    .material_forces
                    .iter()
                    .map(|(id, record)| record.view(id))
                    .collect::<Result<Vec<Value>>>()?;
                Ok(Plan::new(
                    ToolResult::success(format!(
                        "{} stock record(s), {} fixture record(s), {} machine setup(s) and {} material force record(s) in {}.",
                        stock.len(),
                        fixtures.len(),
                        setups.len(),
                        material_forces.len(),
                        context.tenant
                    ))
                    .meta("tenant", context.tenant.as_str())
                    .meta("is_shop", self.shop.as_ref() == Some(&context.tenant))
                    .meta("stock", stock)
                    .meta("fixtures", fixtures)
                    .meta("setups", setups)
                    .meta("material_forces", material_forces)
                    .meta("no_forces_text", crate::job::forces::NO_FORCES_TEXT)
                    .meta("no_setup_text", crate::job::setup::NO_SETUP_TEXT)
                    .meta("forms", crate::job::stock::form_facts()),
                ))
            }
            other => Err(Error::invalid(
                "job command",
                format!("{} is not a record command", other.kind()),
            )),
        }
    }
}
