//! Checks a part's requirements against one revision.
//!
//! Each requirement comes out one of three ways: met, not met, or not
//! checked, when the hub has nothing to compare it with. What the hub cannot
//! check does not stop a quote, but the quote names it, so nobody reads
//! silence as a yes.

use serde_json::json;

use super::{Context, Hub, InspectionReport, Plan, REQUIREMENTS_CHECK};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::evidence::EvidenceContent;
use crate::geometry::GeometryReport;
use crate::ids::Digest;
use crate::requirement::{Measure, RequirementKind};
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::state::{RequirementRecord, TenantState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Met,
    NotMet,
    NotChecked,
}

impl Verdict {
    /// The word a stored report uses.
    fn as_str(self) -> &'static str {
        match self {
            Self::Met => "met",
            Self::NotMet => "not_met",
            Self::NotChecked => "unchecked",
        }
    }
}

/// How one requirement came out.
pub(super) struct Outcome {
    pub requirement: Digest,
    pub record: RequirementRecord,
    pub met: Verdict,
    pub detail: String,
}

impl Outcome {
    /// The requirement in words, such as "thread M6".
    pub fn what(&self) -> String {
        self.record.content.requirement.describe()
    }

    fn confirmed(&self) -> bool {
        self.record.confirmed_by.is_some()
    }

    /// A diameter is always some hole's or boss's, so the hub can check it
    /// once a person says which.
    fn untied_diameter(&self) -> bool {
        self.record.feature.is_none()
            && matches!(
                self.record.content.requirement,
                RequirementKind::Dimension {
                    measure: Some(Measure::Diameter),
                    ..
                }
            )
    }
}

/// The check of every requirement and open question of a part.
pub(super) struct RequirementsCheck {
    pub outcomes: Vec<Outcome>,
    open_questions: Vec<Digest>,
    pub evidence: EvidenceContent,
    report: Vec<u8>,
}

impl RequirementsCheck {
    /// Why this revision cannot be quoted, one line each. Empty when it can be.
    pub fn blockers(&self) -> Vec<String> {
        blockers(&self.outcomes, &self.open_questions)
    }

    /// The requirements a quote must name as neither checked nor priced. A
    /// quantity is not one: the quote is for a quantity, and refuses another.
    pub fn not_checked(&self) -> impl Iterator<Item = &Outcome> {
        self.outcomes.iter().filter(|outcome| {
            outcome.met == Verdict::NotChecked
                && !matches!(
                    outcome.record.content.requirement,
                    RequirementKind::Quantity { .. }
                )
        })
    }

    /// The dimensions the model is drawn to. That is all the check shows: the
    /// price has nothing in it for holding a tolerance.
    pub fn drawn(&self) -> impl Iterator<Item = &Outcome> {
        self.outcomes.iter().filter(|outcome| {
            outcome.met == Verdict::Met
                && matches!(
                    outcome.record.content.requirement,
                    RequirementKind::Dimension { .. }
                )
        })
    }

    /// Adds the evidence of this check to `plan`.
    pub fn record(&self, state: &TenantState, plan: &mut Plan) -> Result<Digest> {
        plan.add_artifact(
            state,
            self.report.clone(),
            "application/json",
            "requirements-check.json",
        );
        let evidence = self.evidence.id()?;
        plan.kinds.push(EventKind::EvidenceRecorded {
            evidence: evidence.clone(),
            content: self.evidence.clone(),
        });
        Ok(evidence)
    }
}

/// What stops a quote, one line each: a requirement that is not met, not
/// confirmed or could be checked but is not, or an open question.
fn blockers(outcomes: &[Outcome], open_questions: &[Digest]) -> Vec<String> {
    let mut blockers: Vec<String> = outcomes
        .iter()
        .filter_map(|outcome| {
            let why = if outcome.met == Verdict::NotMet {
                format!("is not met: {}", outcome.detail)
            } else if !outcome.confirmed() {
                "is not confirmed; a person confirms it with confirm_requirement".to_owned()
            } else if outcome.untied_diameter() {
                "names no hole or boss, so it was not checked; a person ties it to one with confirm_requirement".to_owned()
            } else {
                return None;
            };
            Some(format!(
                "Requirement {} ({}) {why}.",
                outcome.requirement,
                outcome.what()
            ))
        })
        .collect();
    if !open_questions.is_empty() {
        blockers.push(format!(
            "{} question(s) about the part are still open.",
            open_questions.len()
        ));
    }
    blockers
}

/// Checks the requirements of `content`'s part against `revision`, as
/// `inspection` measured it in `geometry`.
pub(super) fn check(
    state: &TenantState,
    revision: &Digest,
    content: &RevisionContent,
    inspection: &EvidenceContent,
    geometry: &GeometryReport,
) -> Result<RequirementsCheck> {
    let mut outcomes = Vec::new();
    // What the hub can never check, and whether anything else is not met.
    let mut never = Vec::new();
    let mut blocked = false;
    for (id, record) in state.requirements_of(&content.part) {
        let (met, detail) = requirement_outcome(record, content, geometry);
        if record.confirmed_by.is_none() {
            blocked = true;
        } else if met != Verdict::Met {
            if never_checkable(&record.content.requirement, content) {
                never.push(format!(
                    "{} (requirement {id}): {detail}",
                    record.content.requirement.describe()
                ));
            } else {
                blocked = true;
            }
        }
        outcomes.push(Outcome {
            requirement: id.clone(),
            record: record.clone(),
            met,
            detail,
        });
    }
    let open_questions: Vec<Digest> = state
        .open_questions(&content.part)
        .map(|(id, _)| id.clone())
        .collect();
    let mut findings: Vec<String> = outcomes
        .iter()
        .filter(|outcome| outcome.met != Verdict::Met || !outcome.confirmed())
        .map(|outcome| {
            format!(
                "Requirement {}{} ({}): {}{}",
                outcome.requirement,
                if outcome.confirmed() {
                    ""
                } else {
                    " (unconfirmed)"
                },
                outcome.what(),
                match outcome.met {
                    Verdict::NotChecked => "not checked: ",
                    Verdict::Met | Verdict::NotMet => "",
                },
                outcome.detail,
            )
        })
        .collect();
    if !open_questions.is_empty() {
        findings.push(format!(
            "{} questions about the part are still open.",
            open_questions.len()
        ));
    }
    if outcomes.is_empty() {
        findings.push("The part has no requirements to check.".to_owned());
        never.push("The part has no requirements to check.".to_owned());
    }
    let passed = !outcomes.is_empty()
        && open_questions.is_empty()
        && outcomes
            .iter()
            .all(|outcome| outcome.confirmed() && outcome.met == Verdict::Met);
    let report = serde_json::to_vec_pretty(&json!({
        "revision": revision.as_str(),
        "inspection": inspection.report.as_str(),
        "inspection_evidence": inspection.id()?,
        "outcomes": outcome_rows(&outcomes),
        "counts": counts(&outcomes),
        "blockers": blockers(&outcomes, &open_questions),
        "open_questions": open_questions,
    }))?;
    let evidence = EvidenceContent {
        revision: revision.clone(),
        check: REQUIREMENTS_CHECK.to_owned(),
        worker: "harness-core".to_owned(),
        worker_version: env!("CARGO_PKG_VERSION").to_owned(),
        inputs: vec![inspection.report.clone()],
        report: Digest::of(&report),
        passed,
        findings,
        features: Vec::new(),
        unchecked: if passed || blocked || !open_questions.is_empty() {
            Vec::new()
        } else {
            never
        },
    };
    Ok(RequirementsCheck {
        outcomes,
        open_questions,
        evidence,
        report,
    })
}

fn outcome_rows(outcomes: &[Outcome]) -> Vec<serde_json::Value> {
    outcomes
        .iter()
        .map(|outcome| {
            json!({
                "requirement": outcome.requirement,
                "what": outcome.what(),
                "confirmed": outcome.confirmed(),
                "status": outcome.met.as_str(),
                "detail": outcome.detail,
            })
        })
        .collect()
}

/// How many requirements came out each way.
fn counts(outcomes: &[Outcome]) -> serde_json::Value {
    let of = |met: Verdict| outcomes.iter().filter(|o| o.met == met).count();
    json!({
        "met": of(Verdict::Met),
        "not_met": of(Verdict::NotMet),
        "not_checked": of(Verdict::NotChecked),
    })
}

impl Hub {
    pub(super) fn plan_requirements(
        &self,
        context: &Context,
        state: &TenantState,
        revision: Digest,
    ) -> Result<Plan> {
        let check = self.requirements_check(context, state, &revision)?;
        let part = state
            .revisions
            .get(&revision)
            .map(|content| content.part.to_string())
            .unwrap_or_default();
        let not_checked = check.not_checked().count();
        let blockers = check.blockers();
        let mut plan = Plan::new(ToolResult::success(""));
        let evidence = check.record(state, &mut plan)?;
        let passed = check.evidence.passed;
        let mut result = ToolResult::success(if passed {
            format!("Revision {revision} meets every confirmed requirement of part {part}.")
        } else if check.outcomes.is_empty() {
            format!("Part {part} has no requirements to check revision {revision} against.")
        } else if blockers.is_empty() {
            format!(
                "Revision {revision} meets every requirement of part {part} the hub can check; {not_checked} cannot be checked here."
            )
        } else {
            format!("Revision {revision} does not yet meet the requirements of part {part}.")
        })
        .artifact(check.evidence.report.clone())
        .meta("evidence", evidence.as_str())
        .meta("passed", passed)
        .meta("counts", counts(&check.outcomes))
        .meta("outcomes", outcome_rows(&check.outcomes));
        result.findings = check.evidence.findings.clone();
        if !blockers.is_empty() {
            result = result.next(
                "Confirm or correct the requirements, answer the open questions, or change the model, then check again.",
            );
        } else if not_checked > 0 {
            result = result.next(
                "Run request_quote. The quote names each requirement that was not checked, and does not price it.",
            );
        }
        plan.result = result;
        Ok(plan)
    }

    /// The check of a recorded revision against its latest passing inspection.
    pub(super) fn requirements_check(
        &self,
        context: &Context,
        state: &TenantState,
        revision: &Digest,
    ) -> Result<RequirementsCheck> {
        let content = state
            .revisions
            .get(revision)
            .ok_or_else(|| Error::not_found("revision", revision))?;
        let inspection = state
            .passed_inspection(revision)
            .map_err(|why| Error::invalid("revision", why))?;
        let report: InspectionReport =
            serde_json::from_slice(&self.artifacts.get(&context.tenant, &inspection.report)?)?;
        check(state, revision, content, inspection, &report.primary)
    }
}

/// Whether the hub can never check this requirement on this revision: a
/// thread, a surface finish, a note, or a quantity on a revision that names
/// none.
fn never_checkable(requirement: &RequirementKind, revision: &RevisionContent) -> bool {
    match requirement {
        RequirementKind::SurfaceFinish { .. }
        | RequirementKind::Thread { .. }
        | RequirementKind::Note { .. } => true,
        RequirementKind::Quantity { .. } => revision.quantity.is_none(),
        RequirementKind::Dimension { .. } | RequirementKind::Material { .. } => false,
    }
}

/// How one requirement comes out on `revision`, and why.
fn requirement_outcome(
    record: &RequirementRecord,
    revision: &RevisionContent,
    geometry: &GeometryReport,
) -> (Verdict, String) {
    let feature = match &record.feature {
        Some(id) => match geometry.features.iter().find(|f| &f.id == id) {
            Some(feature) => Some(feature),
            None => {
                return (
                    Verdict::NotMet,
                    format!("feature {id} is not in this revision's geometry"),
                )
            }
        },
        None => None,
    };
    match (&record.content.requirement, feature) {
        (
            RequirementKind::Dimension {
                nominal,
                upper,
                lower,
                measure,
            },
            Some(feature),
        ) => {
            let size = match measure {
                Some(Measure::Diameter) => feature.diameter_mm,
                Some(Measure::Length) => feature.length_mm,
                None => {
                    return (
                        Verdict::NotChecked,
                        "it does not say whether it is a diameter or a length".to_owned(),
                    )
                }
            };
            let low = nominal.to_mm() + lower.to_mm();
            let high = nominal.to_mm() + upper.to_mm();
            // Allow for floating-point rounding in the model, not for machining.
            let slack = 1e-6 * high.abs().max(1.0);
            if size >= low - slack && size <= high + slack {
                (
                    Verdict::Met,
                    format!(
                        "feature {} is {size:.6} mm, within {low:.6} to {high:.6} mm",
                        feature.id
                    ),
                )
            } else {
                (
                    Verdict::NotMet,
                    format!(
                        "feature {} is {size:.6} mm, outside {low:.6} to {high:.6} mm",
                        feature.id
                    ),
                )
            }
        }
        (RequirementKind::Dimension { .. }, None) => (
            Verdict::NotChecked,
            "it is not tied to a feature, so it cannot be checked against the geometry".to_owned(),
        ),
        (RequirementKind::Material { spec }, _) => match &revision.material {
            Some(material) if material.trim().eq_ignore_ascii_case(spec.trim()) => (
                Verdict::Met,
                format!("the revision's material is {material}"),
            ),
            Some(material) => (
                Verdict::NotMet,
                format!("the revision's material is {material}, not {spec}"),
            ),
            None => (
                Verdict::NotMet,
                format!("the revision names no material; {spec} is required"),
            ),
        },
        (RequirementKind::Quantity { count }, _) => match revision.quantity {
            Some(quantity) if quantity == *count => {
                (Verdict::Met, format!("the revision is for {quantity} off"))
            }
            Some(quantity) => (
                Verdict::NotMet,
                format!("the revision is for {quantity} off, not {count}"),
            ),
            None => (
                Verdict::NotChecked,
                format!("the revision names no quantity, so {count} off cannot be checked"),
            ),
        },
        (
            RequirementKind::SurfaceFinish { .. }
            | RequirementKind::Thread { .. }
            | RequirementKind::Note { .. },
            _,
        ) => (
            Verdict::NotChecked,
            "the geometry does not carry this; it is checked at planning or inspection".to_owned(),
        ),
    }
}
