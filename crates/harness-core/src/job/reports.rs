//! Minimal views of the engine's stored reports, read by the hub itself.
//!
//! The views read only the fields the hub decides on, so they ignore every
//! other field. The hub derives a result's findings and facts from the stored
//! bytes, and checks that each report names the one before it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::engine::Stage;
use crate::error::{Error, Result};
use crate::ids::Digest;
use crate::research::Number;

/// Finding severities the engine may report.
pub const SEVERITIES: &[&str] = &["blocking", "uncertain"];
/// Finding codes the engine may report.
pub const CODES: &[&str] = &[
    "stock_collision",
    "target_collision",
    "fixture_collision",
    "machine_limit",
    "target_gouge",
    "target_leftover",
    "spindle_power_exceeded",
    "spindle_torque_exceeded",
    "tool_deflection_exceeded",
    "near_orientation_pole",
];
/// The verification passes a finding may come from.
pub const FINDING_STAGES: &[&str] = &["stage5_plan", "stage8_decoded"];

/// One finding as a result records it. The detail text is kept in the
/// result's summary artifact, not in the event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingRow {
    pub id: Digest,
    pub stage: String,
    pub severity: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_index: Option<u64>,
}

/// What the reports say, as facts. Absent where the stage did not run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage5_completed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decode_matched: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage8_completed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverify_agreed: Option<bool>,
    /// The plan's estimated cycle time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle_time_s: Option<Number>,
}

impl Facts {
    /// Whether every check that ran passed and all of them ran.
    pub fn all_passed(&self) -> bool {
        self.stage5_completed == Some(true)
            && self.decode_matched == Some(true)
            && self.stage8_completed == Some(true)
            && self.reverify_agreed == Some(true)
    }
}

/// The digests the reports carry inside them, where each stage ran.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDigests {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreement: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverification: Option<Digest>,
}

#[derive(Deserialize)]
struct FindingView {
    id: Digest,
    stage: String,
    severity: String,
    code: String,
    #[serde(default)]
    operation_id: Option<String>,
    #[serde(default)]
    move_index: Option<u64>,
    #[serde(default)]
    detail: String,
}

#[derive(Deserialize)]
struct PlanView {
    manifest_digest: Digest,
    plan_digest: Digest,
    estimated_cycle_time_s: f64,
}

#[derive(Deserialize)]
struct VerificationView {
    manifest_digest: Digest,
    plan_digest: Digest,
    verification_digest: Digest,
    simulation_completed: bool,
    findings: Vec<FindingView>,
    #[serde(default)]
    scope: Value,
    #[serde(default)]
    initial_stock_volume: Value,
    #[serde(default)]
    final_stock_volume: Value,
    #[serde(default)]
    tolerance_floor: Value,
}

#[derive(Deserialize)]
struct AgreementView {
    manifest_digest: Digest,
    plan_digest: Digest,
    program_digest: Digest,
    agreement_digest: Digest,
    matched: bool,
    #[serde(default)]
    mismatches: Vec<String>,
}

#[derive(Deserialize)]
struct ReverificationView {
    manifest_digest: Digest,
    program_digest: Digest,
    stage5_verification_digest: Digest,
    reverification_digest: Digest,
    simulation_completed: bool,
    agreed_with_stage5: bool,
    findings: Vec<FindingView>,
    #[serde(default)]
    final_stock_volume: Value,
    #[serde(default)]
    disagreements: Vec<String>,
}

/// The stored report bytes of one result, where each stage ran.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outputs<'a> {
    pub plan: Option<&'a [u8]>,
    pub stage5: Option<&'a [u8]>,
    pub agreement: Option<&'a [u8]>,
    pub stage8: Option<&'a [u8]>,
}

impl<'a> Outputs<'a> {
    /// The outputs from the stored report of each stage.
    pub fn from_fn(report: impl Fn(Stage) -> Option<&'a [u8]>) -> Self {
        Self {
            plan: report(Stage::Plan),
            stage5: report(Stage::Verify),
            agreement: report(Stage::Compare),
            stage8: report(Stage::Reverify),
        }
    }
}

/// What the hub reads from the reports.
#[derive(Clone, Debug, PartialEq)]
pub struct Derived {
    pub digests: ReportDigests,
    pub facts: Facts,
    /// Every finding, stage 5 first, in report order.
    pub findings: Vec<FindingRow>,
    /// Display facts: finding detail text by id, volumes, tolerance floor,
    /// mismatches and disagreements.
    pub display: Value,
}

fn view<'a, T: Deserialize<'a>>(what: &'static str, bytes: &'a [u8]) -> Result<T> {
    serde_json::from_slice(bytes)
        .map_err(|error| Error::invalid(what, format!("it cannot be read: {error}")))
}

fn same(what: &'static str, named: &Digest, expected: &Digest) -> Result<()> {
    if named == expected {
        Ok(())
    } else {
        Err(Error::invalid(
            what,
            format!("it names {named}, but the report before it is {expected}"),
        ))
    }
}

fn rows(
    findings: Vec<FindingView>,
    stage: &'static str,
    details: &mut BTreeMap<String, String>,
) -> Result<Vec<FindingRow>> {
    let mut rows = Vec::with_capacity(findings.len());
    for finding in findings {
        if finding.stage != stage {
            return Err(Error::invalid(
                "finding",
                format!(
                    "{} is from {}, in the {stage} report",
                    finding.id, finding.stage
                ),
            ));
        }
        if !SEVERITIES.contains(&finding.severity.as_str()) {
            return Err(Error::invalid(
                "finding",
                format!(
                    "{} has an unknown severity {}",
                    finding.id, finding.severity
                ),
            ));
        }
        if !CODES.contains(&finding.code.as_str()) {
            return Err(Error::invalid(
                "finding",
                format!("{} has an unknown code {}", finding.id, finding.code),
            ));
        }
        details.insert(finding.id.to_string(), finding.detail);
        rows.push(FindingRow {
            id: finding.id,
            stage: finding.stage,
            severity: finding.severity,
            code: finding.code,
            operation: finding.operation_id,
            move_index: finding.move_index,
        });
    }
    Ok(rows)
}

/// Reads the stored reports of one result. `manifest` is the digest of the
/// resolved manifest; `program` the program digest the engine computed (or,
/// on replay, the one recorded). Each report must name the one before it,
/// and each report needs the ones before it.
pub fn derive(manifest: &Digest, program: Option<&Digest>, outputs: &Outputs) -> Result<Derived> {
    let mut digests = ReportDigests::default();
    let mut facts = Facts::default();
    let mut findings = Vec::new();
    let mut details = BTreeMap::new();
    let mut display = serde_json::Map::new();

    let plan = outputs
        .plan
        .map(|bytes| view::<PlanView>("plan", bytes))
        .transpose()?;
    if let Some(plan) = &plan {
        same("plan", &plan.manifest_digest, manifest)?;
        digests.plan = Some(plan.plan_digest.clone());
        facts.cycle_time_s = Some(Number::new(plan.estimated_cycle_time_s)?);
    }
    let stage5 = match outputs.stage5 {
        Some(bytes) => {
            let Some(plan) = &plan else {
                return Err(Error::invalid(
                    "stage 5 report",
                    "it is stored without a plan",
                ));
            };
            let report: VerificationView = view("stage 5 report", bytes)?;
            same("stage 5 report", &report.manifest_digest, manifest)?;
            same("stage 5 report", &report.plan_digest, &plan.plan_digest)?;
            digests.verification = Some(report.verification_digest.clone());
            facts.stage5_completed = Some(report.simulation_completed);
            findings.extend(rows(report.findings, "stage5_plan", &mut details)?);
            display.insert(
                "stage5".into(),
                json!({
                    "scope": report.scope,
                    "initial_stock_volume": report.initial_stock_volume,
                    "final_stock_volume": report.final_stock_volume,
                    "tolerance_floor": report.tolerance_floor,
                }),
            );
            Some(report.verification_digest)
        }
        None => None,
    };
    if let Some(bytes) = outputs.agreement {
        let (Some(plan), Some(_)) = (&plan, &stage5) else {
            return Err(Error::invalid(
                "decode agreement report",
                "it is stored without the plan and stage 5 report",
            ));
        };
        let Some(program) = program else {
            return Err(Error::invalid(
                "decode agreement report",
                "it is stored without a program digest",
            ));
        };
        let report: AgreementView = view("decode agreement report", bytes)?;
        same("decode agreement report", &report.manifest_digest, manifest)?;
        same(
            "decode agreement report",
            &report.plan_digest,
            &plan.plan_digest,
        )?;
        same("decode agreement report", &report.program_digest, program)?;
        digests.agreement = Some(report.agreement_digest);
        facts.decode_matched = Some(report.matched);
        display.insert("mismatches".into(), json!(report.mismatches));
    }
    if program.is_some() {
        digests.program = program.cloned();
    }
    if let Some(bytes) = outputs.stage8 {
        let (Some(stage5), Some(_)) = (&stage5, &digests.agreement) else {
            return Err(Error::invalid(
                "stage 8 report",
                "it is stored without the stage 5 and decode agreement reports",
            ));
        };
        let report: ReverificationView = view("stage 8 report", bytes)?;
        same("stage 8 report", &report.manifest_digest, manifest)?;
        if let Some(program) = program {
            same("stage 8 report", &report.program_digest, program)?;
        }
        same("stage 8 report", &report.stage5_verification_digest, stage5)?;
        digests.reverification = Some(report.reverification_digest);
        facts.stage8_completed = Some(report.simulation_completed);
        facts.reverify_agreed = Some(report.agreed_with_stage5);
        findings.extend(rows(report.findings, "stage8_decoded", &mut details)?);
        display.insert(
            "stage8".into(),
            json!({
                "final_stock_volume": report.final_stock_volume,
                "disagreements": report.disagreements,
            }),
        );
    }
    let mut seen = BTreeSet::new();
    for finding in &findings {
        if !seen.insert(&finding.id) {
            return Err(Error::invalid(
                "finding",
                format!("{} is reported twice", finding.id),
            ));
        }
    }
    display.insert("finding_details".into(), json!(details));
    Ok(Derived {
        digests,
        facts,
        findings,
        display: Value::Object(display),
    })
}
