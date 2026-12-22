//! The part's own requirements, as the release gate reads them.
//!
//! The gate rests on the latest `requirements.check` of the job's revision
//! and reads each outcome in its report. A requirement that is not met keeps
//! the program in. One the hub cannot check, such as a thread, a finish or a
//! note, does not: it is named on the gate, to the approver and on the setup
//! sheet, so whoever approves covers it knowingly.

use serde_json::Value;

use super::records::PipelineResult;
use super::release_gate::CheckState;
use crate::error::Result;
use crate::hub::REQUIREMENTS_CHECK;
use crate::ids::Digest;
use crate::requirement::RequirementKind;
use crate::state::TenantState;

/// What the requirements check of a job's revision says.
pub struct PartRequirements {
    pub state: CheckState,
    pub text: String,
    /// Each requirement the hub could not check, in words, with why.
    pub not_checked: Vec<String>,
}

impl PartRequirements {
    fn new(state: CheckState, text: impl Into<String>) -> Self {
        Self {
            state,
            text: text.into(),
            not_checked: Vec::new(),
        }
    }
}

/// A requirement as people read it.
fn words(kind: &RequirementKind) -> String {
    match kind {
        RequirementKind::Dimension {
            nominal,
            upper,
            lower,
            ..
        } => format!("dimension {nominal}, {upper} upper and {lower} lower deviation"),
        RequirementKind::SurfaceFinish { ra_max } => format!("surface finish Ra at most {ra_max}"),
        RequirementKind::Thread { designation } => format!("thread {designation}"),
        RequirementKind::Material { spec } => format!("material {spec}"),
        RequirementKind::Quantity { count } => format!("quantity {count}"),
        RequirementKind::Note { text } => format!("note \"{text}\""),
    }
}

/// Reads the requirements check that counts for a job's revision. `artifact`
/// reads a stored artifact of the tenant.
pub fn read(
    state: &TenantState,
    content: &PipelineResult,
    artifact: &dyn Fn(&Digest) -> Result<Vec<u8>>,
) -> PartRequirements {
    use CheckState::{Failed, NotChecked, Passed};
    let revision = &content.revision;
    let Some(part) = state.revisions.get(revision).map(|found| &found.part) else {
        return PartRequirements::new(Failed, format!("Revision {revision} is not recorded."));
    };
    let recorded = state.requirements_of(part).count();
    if recorded == 0 {
        return PartRequirements::new(
            Passed,
            format!(
                "Part {part} has no recorded requirement, so there is nothing to check it against."
            ),
        );
    }
    let unconfirmed = state
        .requirements_of(part)
        .any(|(_, record)| record.confirmed_by.is_none());
    if unconfirmed || state.open_questions(part).next().is_some() {
        return PartRequirements::new(
            NotChecked,
            "Not checked: a requirement is not confirmed or a question is not answered. Condition 1 says so; put that right, then check the requirements.",
        );
    }
    let inspection = match state.counted_inspection(revision) {
        Some((_, inspection)) if inspection.passed => inspection,
        _ => {
            return PartRequirements::new(
                NotChecked,
                "Not checked: requirements are checked against a geometry inspection that passed, and there is none. Condition 2 says why.",
            )
        }
    };
    let again = format!("Run it with lsh check-requirements {revision}.");
    let Some((id, check)) = state.latest_check_with_id(revision, REQUIREMENTS_CHECK) else {
        return PartRequirements::new(
            Failed,
            format!("Part {part} has {recorded} requirement(s), and none was checked against this revision. {again}"),
        );
    };
    if state.older_than_the_facts(id, part) {
        return PartRequirements::new(
            Failed,
            format!("The latest requirements check is older than the newest requirement, confirmation or answer about part {part}, so it does not count. {again}"),
        );
    }
    if check.inputs.first() != Some(&inspection.report) {
        return PartRequirements::new(
            Failed,
            format!("The latest requirements check rests on another geometry inspection than the one that counts now. {again}"),
        );
    }
    let report: Value = match artifact(&check.report)
        .and_then(|bytes| Ok(serde_json::from_slice::<Value>(&bytes)?))
    {
        Ok(report) => report,
        Err(error) => {
            return PartRequirements::new(
                Failed,
                format!("The report of the latest requirements check cannot be read: {error}."),
            )
        }
    };
    let mut not_met = Vec::new();
    let mut not_checked = Vec::new();
    for outcome in report["outcomes"].as_array().into_iter().flatten() {
        let detail = outcome["detail"]
            .as_str()
            .unwrap_or("the check gives no detail");
        let what = outcome["requirement"]
            .as_str()
            .and_then(|id| Digest::parse(id).ok())
            .and_then(|id| state.requirements.get(&id))
            .map_or_else(
                || "a requirement".to_owned(),
                |record| words(&record.content.requirement),
            );
        match outcome["status"].as_str() {
            Some("met") => {}
            Some("not_met") => not_met.push(format!("{what}: {detail}")),
            // Whatever else the check says, it does not say the part meets it.
            _ => not_checked.push(format!("{what}: {detail}")),
        }
    }
    let mut out = if not_met.is_empty() {
        PartRequirements::new(
            Passed,
            if not_checked.len() < recorded {
                format!("Part {part} meets every requirement the hub can check.")
            } else {
                format!("The hub can check none of part {part}'s requirements.")
            },
        )
    } else {
        PartRequirements::new(
            Failed,
            format!(
                "The part does not meet {} of its requirements. {}. Record a revision that meets them, then check it.",
                not_met.len(),
                not_met.join("; ")
            ),
        )
    };
    if !not_checked.is_empty() {
        out.text.push_str(&format!(
            " The hub cannot check {}, so whoever approves the release covers them: {}.",
            not_checked.len(),
            not_checked.join("; ")
        ));
    }
    out.not_checked = not_checked;
    out
}
