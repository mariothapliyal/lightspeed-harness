//! Which approvals of a result count.
//!
//! An approval names a manifest and a program. It also rests on what the
//! named person could read about the part when they gave it: the part's
//! requirements and answered questions, the geometry inspection and the
//! requirements check that counted, and the findings accepted. It counts
//! while those are what they were and its maker is still an approver. Once
//! the tenant's approvers sign, only a signed approval counts: the findings
//! accepted before are among what it rests on, so signing it covers them.
//!
//! A named person may take the approvals of a manifest and program back, with
//! a reason. They never count again; someone must approve anew.
//!
//! What it rests on is worked out from the state the log had reached when
//! the approval was recorded, so an approval made before this rule is held to
//! it too. The entry says it as well, so that the person signs it: an
//! approval written behind something they had not seen, or moved there, is
//! refused.

use serde::{Deserialize, Serialize};

use super::records::{Approval, PipelineResult};
use super::release_gate::accepted_here;
use crate::canonical;
use crate::error::Result;
use crate::evidence::EvidenceContent;
use crate::hub::REQUIREMENTS_CHECK;
use crate::ids::Digest;
use crate::state::TenantState;

/// What an approval rests on beside the manifest and program it names, each
/// as a digest of its contents, so recording the same inspection or check
/// again changes nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalBasis {
    /// The shop machine the job is for. It is in the job file and not in the
    /// manifest, so two jobs with one program can differ in it.
    machine: Option<String>,
    requirements: Option<Digest>,
    questions: Option<Digest>,
    inspection: Option<Digest>,
    requirements_check: Option<Digest>,
    findings: Option<Digest>,
    /// Every time an approval of this manifest and program was taken back.
    /// None when none was, as in entries from before that could be done. So
    /// nobody approves again without having seen why it was taken back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    withdrawn: Option<Digest>,
}

impl ApprovalBasis {
    /// What the tenant's records say now about what `content` was run for.
    pub fn of(state: &TenantState, content: &PipelineResult) -> Result<Self> {
        let revision = &content.revision;
        let withdrawals: Vec<_> = content
            .digests
            .program
            .iter()
            .flat_map(|program| state.jobs.approvals_of(&content.manifest, program))
            .filter_map(|found| found.withdrawn.as_ref())
            .collect();
        let withdrawn = (!withdrawals.is_empty())
            .then(|| canonical::digest(&withdrawals))
            .transpose()?;
        let machine = state.jobs.machine_of(content)?.map(str::to_owned);
        let Some(part) = state.revisions.get(revision).map(|found| &found.part) else {
            return Ok(Self {
                machine,
                withdrawn,
                ..Self::default()
            });
        };
        // What was measured and found, not which build of a worker did it.
        let evidence = |found: Option<&EvidenceContent>| {
            found
                .map(|e| canonical::digest(&(&e.inputs, &e.report, e.passed)))
                .transpose()
        };
        let requirements: Vec<_> = state
            .requirements_of(part)
            .map(|(id, record)| (id, record.confirmed_by.is_some(), &record.feature))
            .collect();
        let questions: Vec<_> = state
            .questions
            .iter()
            .filter(|(_, record)| &record.content.part == part)
            .map(|(id, record)| (id, record.answer.as_ref().map(|answer| &answer.text)))
            .collect();
        let mut findings: Vec<&Digest> = accepted_here(state, content)
            .map(|found| &found.finding)
            .collect();
        findings.sort();
        Ok(Self {
            machine,
            requirements: Some(canonical::digest(&requirements)?),
            questions: Some(canonical::digest(&questions)?),
            inspection: evidence(state.counted_inspection(revision).map(|(_, found)| found))?,
            requirements_check: evidence(state.latest_check(revision, REQUIREMENTS_CHECK))?,
            findings: Some(canonical::digest(&findings)?),
            withdrawn,
        })
    }

    /// What differs between what an approval rested on and `now`, in words.
    fn changes(&self, now: &Self) -> Vec<&'static str> {
        [
            (
                self.machine != now.machine,
                "the job is for another shop machine",
            ),
            (
                self.requirements != now.requirements,
                "a requirement of the part was recorded or confirmed",
            ),
            (
                self.questions != now.questions,
                "a question about the part was raised or answered",
            ),
            (
                self.inspection != now.inspection,
                "another geometry inspection counts",
            ),
            (
                self.requirements_check != now.requirements_check,
                "the part's requirements were checked with another outcome",
            ),
            (
                self.findings != now.findings,
                "a finding of the result was accepted",
            ),
        ]
        .into_iter()
        .filter_map(|(changed, words)| changed.then_some(words))
        .collect()
    }
}

/// An approval of a result's manifest and program, and why it does not
/// count; none when it does.
pub struct Judged<'a> {
    pub approval: &'a Approval,
    pub why_not: Option<String>,
}

/// Every approval of a result's manifest and program, oldest first, each
/// judged against the records as they are now.
pub fn judged<'a>(state: &'a TenantState, content: &PipelineResult) -> Result<Vec<Judged<'a>>> {
    let Some(program) = &content.digests.program else {
        return Ok(Vec::new());
    };
    let now = ApprovalBasis::of(state, content)?;
    let sourcing = &state.products.sourcing;
    Ok(state
        .jobs
        .approvals
        .iter()
        .filter(|found| found.manifest == content.manifest && &found.program == program)
        .map(|approval| {
            let changes = approval.basis.changes(&now);
            let by = &approval.by;
            let why_not = if let Some(taken) = &approval.withdrawn {
                Some(taken.text())
            } else if sourcing.signing && !approval.signed {
                Some(format!(
                    "it was recorded in {by}'s name before approvers signed here, so nothing shows that {by} gave it"
                ))
            } else if !sourcing.is_declared(by) {
                Some(format!(
                    "{by} is no longer an approver in the sourcing policy"
                ))
            } else if !sourcing.is_approver(by) {
                Some(format!(
                    "{by} has no signing key, and another approver has one"
                ))
            } else if !changes.is_empty() {
                Some(format!("since {by} gave it, {}", changes.join("; ")))
            } else {
                None
            };
            Judged { approval, why_not }
        })
        .collect())
}

/// The approvals that count.
pub fn counted<'a>(state: &'a TenantState, content: &PipelineResult) -> Result<Vec<&'a Approval>> {
    Ok(judged(state, content)?
        .into_iter()
        .filter(|found| found.why_not.is_none())
        .map(|found| found.approval)
        .collect())
}
