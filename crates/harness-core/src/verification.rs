//! Product requirements, how each is verified, and the assumptions work
//! rests on.
//!
//! A requirement counts only when a named person has confirmed it. It is
//! verified only by a result for the exact product revision, and the hub
//! computes the matrix. An assumption lets work continue on a labelled
//! guess; a different answer marks what rested on it as stale. See
//! `docs/19-product-development.md`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assembly::SignedDecimal;
pub use crate::build::Signed;
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, BuildId, Digest, ProductId};
use crate::product::{Decimal, Item, ProductEvent, ProductState};
use crate::result::ToolResult;
use crate::sourcing::{ex_incl_text, BuildCost, Env};
use crate::state::{statement, TenantState, MAX_STATEMENT_LEN};

/// How a requirement is verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// A geometry, cost or simulation check.
    Analysis,
    /// A measured dimension of a built unit.
    Inspection,
    /// A recorded trial on a built unit.
    Test,
    /// A named person witnessed it work.
    Demonstration,
}

impl Method {
    /// The name a record writes for it.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Analysis => "analysis",
            Self::Inspection => "inspection",
            Self::Test => "test",
            Self::Demonstration => "demonstration",
        }
    }

    /// The kind of truth a result by this method is, when no hub check
    /// decides it.
    fn truth(self) -> Truth {
        match self {
            Self::Analysis => Truth::Simulated,
            Self::Inspection | Self::Test => Truth::Measured,
            Self::Demonstration => Truth::Reported,
        }
    }
}

/// A check the hub can run by itself on a product revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum Check {
    /// The complete cost to buy, ex GST, at a build quantity.
    CostAtMost {
        build_quantity: u32,
        cents_ex_gst: u64,
    },
    /// The longest stated lead time, when every line states one.
    LeadTimeAtMost { build_quantity: u32, days: u32 },
    /// The number of different items, through all sub-assemblies.
    DistinctItemsAtMost { count: u32 },
    /// The latest assembly check of the revision found no two items sharing volume.
    NoInterference,
    /// The latest assembly check found every interface and screwed joint sound.
    InterfacesMatch,
    /// The mass from the latest assembly check, when every line's mass is known.
    MassAtMost { grams: Decimal },
    /// The size of the deflection of a feature in the latest structural record
    /// for the revision, read from a stored FieldCraft report.
    DeflectionAtMost { feature: String, mm: Decimal },
    /// The first natural frequency of a feature in the latest structural record
    /// for the revision, read from a stored FieldCraft report.
    FirstFrequencyAtLeast { feature: String, hz: Decimal },
}

impl Check {
    /// The kind of truth a result of this check is.
    pub fn truth(&self) -> Truth {
        match self {
            Self::DeflectionAtMost { .. } | Self::FirstFrequencyAtLeast { .. } => Truth::Simulated,
            Self::CostAtMost { .. }
            | Self::LeadTimeAtMost { .. }
            | Self::DistinctItemsAtMost { .. }
            | Self::NoInterference
            | Self::InterfacesMatch
            | Self::MassAtMost { .. } => Truth::Inferred,
        }
    }
}

/// The engine that produced a structural report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Engine {
    pub name: String,
    pub version: String,
    pub sha256: String,
}

/// The numbers of a structural report, held exactly to six decimal places.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuralMeasurements {
    /// How far the loaded face that moved most moved. In records made before
    /// the worker judged each face, the mean over the loaded faces along the
    /// net force, whose sign said which way.
    pub deflection_mm: SignedDecimal,
    pub max_displacement_mm: Decimal,
    /// Reported for reference only: it is not held to the mesh check.
    pub peak_von_mises_mpa: Decimal,
    pub mesh_change_percent: Decimal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_frequency_hz: Option<Decimal>,
}

/// What the hub read from a stored FieldCraft report about one part of one
/// product revision. The results are simulated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuralContent {
    pub product_revision: Digest,
    pub part_revision: Digest,
    pub feature: String,
    /// The stored report the record was read from.
    pub report: Digest,
    pub engine: Engine,
    /// False when the mesh did not converge; then no check decides from it.
    pub converged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub measurements: StructuralMeasurements,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuralRecord {
    pub content: StructuralContent,
    pub recorded: Signed,
}

/// The parts of a FieldCraft report the hub reads. Other fields are kept in
/// the stored file and ignored here.
#[derive(Deserialize)]
struct Report {
    evidence: String,
    engine: Engine,
    spec: ReportSpec,
    measurements: ReportMeasurements,
    failed: Option<String>,
    known_answers: KnownAnswers,
}

#[derive(Deserialize)]
struct ReportSpec {
    revision: String,
    feature: String,
}

#[derive(Deserialize)]
struct ReportMeasurements {
    deflection_mm: f64,
    max_displacement_mm: f64,
    peak_von_mises_mpa: f64,
    mesh_change_percent: f64,
    #[serde(default)]
    first_frequency_hz: Option<f64>,
}

#[derive(Deserialize)]
struct KnownAnswers {
    passed: Value,
    #[serde(default)]
    cases: Vec<Value>,
}

fn exact(what: &str, value: f64) -> Result<Decimal> {
    let refuse = || {
        Error::invalid(
            "structural report",
            format!("{what} is not a finite number of zero or more"),
        )
    };
    if !value.is_finite() || value < 0.0 {
        return Err(refuse());
    }
    Decimal::parse(&format!("{:.6}", value.abs())).map_err(|_| refuse())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequirementContent {
    pub product: ProductId,
    pub statement: String,
    /// Where the requirement came from: a brief, a person, a standard.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<Method>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
}

impl RequirementContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementRecord {
    pub content: RequirementContent,
    pub added: Signed,
    /// Until a named person confirms it, it is a proposal and counts for nothing.
    pub confirmed: Option<Signed>,
    pub withdrawn: Option<(Signed, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    Failed,
    /// The check could not decide. It blocks like a failure.
    Uncertain,
}

impl Outcome {
    /// Passed when `passed`, else failed.
    pub(crate) fn of(passed: bool) -> Self {
        if passed {
            Self::Passed
        } else {
            Self::Failed
        }
    }
}

/// The kind of truth a result is. Kinds are never mixed silently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Truth {
    Inferred,
    Simulated,
    Measured,
    Reported,
}

/// What a hub-run check was computed from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bound {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sourcing_policy: Option<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<Digest>,
    /// The stored report of the structural record a structural check read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_report: Option<Digest>,
    /// The stored facts of the assembly check an assembly check read. Results
    /// recorded before `assembly_check` was kept name only this; such a
    /// result is no longer current once an assembly check exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly_facts: Option<Digest>,
    /// The digest of the whole content of the assembly check an assembly
    /// check read: facts, price book, outcomes, mass and interfaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly_check: Option<Digest>,
}

/// Why a requirement's latest result no longer counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stale {
    /// It rests on an assumption that was answered differently.
    RestsOnRejected,
    /// A hub result whose offers, quotes, policy or read record changed,
    /// with each cause.
    Superseded(Vec<String>),
}

impl Stale {
    /// What a reader is told about a stale result: each cause, then the
    /// result's own finding when it was not a pass, since that may name a
    /// remedy that running the check again would not.
    pub(crate) fn reason(&self, result: &ResultContent) -> String {
        match self {
            Stale::RestsOnRejected => {
                "the result rests on an assumption that was answered differently".to_owned()
            }
            Stale::Superseded(causes) => {
                let mut reason = format!(
                    "what the check used has changed: {}; run verification.check again",
                    causes.join("; ")
                );
                if result.outcome != Outcome::Passed {
                    reason.push_str(&format!(". The stale result said: {}", result.finding));
                }
                reason
            }
        }
    }
}

/// One result for one requirement on one exact product revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultContent {
    pub requirement: Digest,
    pub product_revision: Digest,
    pub method: Method,
    pub outcome: Outcome,
    pub truth: Truth,
    /// The hub computed it. A caller cannot set this.
    pub by_hub: bool,
    /// What was found, in words: a figure and its limit.
    pub finding: String,
    #[serde(default)]
    pub bound: Bound,
    /// The built unit that was measured or tested.
    pub build: Option<BuildId>,
    /// The stored data behind a measured, simulated or witnessed result.
    pub artifact: Option<Digest>,
    /// Assumptions the result rests on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumptions: Vec<Digest>,
}

impl ResultContent {
    /// The result of a hub check of `revision`, as `run_check` gives it.
    pub(crate) fn by_hub(
        requirement: Digest,
        revision: Digest,
        check: &Check,
        (outcome, finding, bound): (Outcome, String, Bound),
        assumptions: Vec<Digest>,
    ) -> Self {
        Self {
            requirement,
            product_revision: revision,
            method: Method::Analysis,
            outcome,
            truth: check.truth(),
            by_hub: true,
            finding,
            bound,
            build: None,
            artifact: None,
            assumptions,
        }
    }
}

/// A result a caller states. The hub fills in the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultInput {
    pub requirement: Digest,
    pub product_revision: Digest,
    pub passed: bool,
    pub finding: String,
    #[serde(default)]
    pub build: Option<BuildId>,
    #[serde(default)]
    pub artifact: Option<Digest>,
    #[serde(default)]
    pub assumptions: Vec<Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultRecord {
    pub content: ResultContent,
    pub recorded: Signed,
}

/// Something assumed so that work can continue, with the question it stands in for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssumptionContent {
    pub product: ProductId,
    pub question: String,
    pub assumed: String,
}

impl AssumptionContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssumptionAnswer {
    /// The person's answer agrees with what was assumed.
    pub confirmed: bool,
    /// The answer, when it differs.
    pub answer: Option<String>,
    pub signed: Signed,
    /// How many revisions the product had when it was answered. A different
    /// answer applies only to those; a revision recorded later is free of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revisions_then: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssumptionRecord {
    pub content: AssumptionContent,
    pub recorded: Signed,
    /// Product revisions that rest on it.
    pub rests: BTreeSet<Digest>,
    pub answer: Option<AssumptionAnswer>,
}

impl AssumptionRecord {
    pub(crate) fn is_open(&self) -> bool {
        self.answer.is_none()
    }

    pub(crate) fn is_rejected(&self) -> bool {
        self.answer.as_ref().is_some_and(|answer| !answer.confirmed)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verification", rename_all = "snake_case")]
pub enum VerificationEvent {
    RequirementAdded {
        requirement: Digest,
        content: RequirementContent,
    },
    RequirementConfirmed {
        requirement: Digest,
    },
    RequirementWithdrawn {
        requirement: Digest,
        reason: String,
    },
    ResultRecorded {
        content: ResultContent,
    },
    AssumptionRecorded {
        assumption: Digest,
        content: AssumptionContent,
    },
    AssumptionRestedOn {
        assumption: Digest,
        revision: Digest,
    },
    AssumptionAnswered {
        assumption: Digest,
        confirmed: bool,
        answer: Option<String>,
    },
    /// What the hub read from a stored FieldCraft report.
    StructuralRecorded {
        content: StructuralContent,
    },
}

impl VerificationEvent {
    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Self::ResultRecorded { content } => content.artifact.as_ref(),
            Self::StructuralRecorded { content } => Some(&content.report),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum VerificationCommand {
    AddRequirement {
        content: RequirementContent,
    },
    ConfirmRequirement {
        requirement: Digest,
    },
    WithdrawRequirement {
        requirement: Digest,
        reason: String,
    },
    /// Runs every hub check of the product's confirmed requirements on a revision.
    RunChecks {
        revision: Digest,
    },
    /// Records an inspection, a test, a demonstration or an outside analysis.
    RecordResult {
        content: ResultInput,
    },
    /// Reads each requirement's state for a product revision.
    Matrix {
        revision: Digest,
    },
    RecordAssumption {
        content: AssumptionContent,
        revisions: Vec<Digest>,
    },
    /// Records that a product revision rests on an assumption.
    RestOn {
        assumption: Digest,
        revision: Digest,
    },
    /// A named person confirms the assumption, or gives a different answer.
    AnswerAssumption {
        assumption: Digest,
        answer: Option<String>,
    },
    /// The batch of questions for a person: a product's assumptions.
    ListAssumptions {
        product: ProductId,
        open_only: bool,
    },
    /// The hub reads a stored FieldCraft report about a part of a product
    /// revision and records what it found. The hub reads the file; the caller
    /// states nothing about the result.
    RecordStructural {
        product_revision: Digest,
        report: Digest,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationState {
    pub requirements: BTreeMap<Digest, RequirementRecord>,
    /// Results in the order they were recorded.
    pub results: Vec<ResultRecord>,
    pub assumptions: BTreeMap<Digest, AssumptionRecord>,
    /// Structural records in the order they were recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structural: Vec<StructuralRecord>,
}

/// The longest text field of a verification record, in bytes.
const MAX_FINDING_LEN: usize = MAX_STATEMENT_LEN;

/// Cuts a finding the hub wrote to at most `max` bytes, on a character
/// boundary, ending with how many bytes were left out.
/// `interfaces_match` from an assembly check's results: failed when any joint
/// failed, uncertain when none failed and any is uncertain, naming every
/// joint that did not pass, the failed ones first.
fn decide_joints(checks: &[crate::assembly::CheckResult]) -> (Outcome, String) {
    let joints: Vec<_> = checks
        .iter()
        .filter(|result| {
            result.check.starts_with("interface:") || result.check.starts_with("fastener:")
        })
        .collect();
    if joints.is_empty() {
        return (
            Outcome::Uncertain,
            "The product has no interface that names lines of this revision.".to_owned(),
        );
    }
    let mut not_passed: Vec<_> = joints
        .iter()
        .filter(|result| result.outcome != Outcome::Passed)
        .collect();
    if not_passed.is_empty() {
        return (
            Outcome::Passed,
            format!("All {} interface and joint check(s) passed.", joints.len()),
        );
    }
    not_passed.sort_by_key(|result| result.outcome != Outcome::Failed);
    let outcome = if not_passed
        .iter()
        .any(|result| result.outcome == Outcome::Failed)
    {
        Outcome::Failed
    } else {
        Outcome::Uncertain
    };
    let named: Vec<String> = not_passed
        .iter()
        .map(|result| {
            format!(
                "{} {}: {}",
                result.check,
                outcome_word(result.outcome),
                result.finding
            )
        })
        .collect();
    (outcome, named.join("; "))
}

fn outcome_word(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Passed => "passed",
        Outcome::Failed => "failed",
        Outcome::Uncertain => "uncertain",
    }
}

fn cut_finding(text: String, max: usize) -> String {
    if text.len() <= max {
        return text;
    }
    let budget = max.saturating_sub(32);
    let cut = text
        .char_indices()
        .map(|(at, _)| at)
        .take_while(|at| *at <= budget)
        .last()
        .unwrap_or(0);
    format!(
        "{}… ({} more bytes)",
        text.get(..cut).unwrap_or_default(),
        text.len().saturating_sub(cut)
    )
}

impl VerificationState {
    pub fn is_empty(&self) -> bool {
        self.requirements.is_empty()
            && self.results.is_empty()
            && self.assumptions.is_empty()
            && self.structural.is_empty()
    }

    /// The latest result for a requirement on one exact product revision.
    pub(crate) fn latest_result(
        &self,
        requirement: &Digest,
        revision: &Digest,
    ) -> Option<&ResultRecord> {
        self.results.iter().rev().find(|result| {
            &result.content.requirement == requirement
                && &result.content.product_revision == revision
        })
    }

    /// The latest structural record for a product revision and a feature.
    pub(crate) fn latest_structural(
        &self,
        revision: &Digest,
        feature: &str,
    ) -> Option<&StructuralRecord> {
        self.structural.iter().rev().find(|record| {
            &record.content.product_revision == revision && record.content.feature == feature
        })
    }

    /// The part revisions that structural records for a feature on a
    /// product revision name. A check names only the feature, so with more
    /// than one it cannot tell which part is meant.
    pub(crate) fn structural_parts(&self, revision: &Digest, feature: &str) -> BTreeSet<&Digest> {
        self.structural
            .iter()
            .filter(|record| {
                &record.content.product_revision == revision && record.content.feature == feature
            })
            .map(|record| &record.content.part_revision)
            .collect()
    }

    fn requirement(&self, requirement: &Digest) -> Result<&RequirementRecord> {
        self.requirements
            .get(requirement)
            .ok_or_else(|| Error::not_found("product requirement", requirement))
    }

    fn assumption(&self, assumption: &Digest) -> Result<&AssumptionRecord> {
        self.assumptions
            .get(assumption)
            .ok_or_else(|| Error::not_found("assumption", assumption))
    }

    /// A requirement that is confirmed and not withdrawn.
    fn in_force(&self, requirement: &Digest) -> Result<&RequirementRecord> {
        let record = self.requirement(requirement)?;
        if record.withdrawn.is_some() {
            return Err(Error::invalid(
                "product requirement",
                format!("{requirement} was withdrawn"),
            ));
        }
        if record.confirmed.is_none() {
            return Err(Error::invalid(
                "product requirement",
                format!("{requirement} is a proposal until a named person confirms it"),
            ));
        }
        Ok(record)
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub fn check(
        &self,
        record: &VerificationEvent,
        products: &ProductState,
        tenant: &TenantState,
    ) -> Result<()> {
        let revision_of = |revision: &Digest, product: &ProductId| {
            products
                .revision_of(revision, product, "product revision")
                .map(|_| ())
        };
        match record {
            VerificationEvent::RequirementAdded {
                requirement,
                content,
            } => {
                if &content.id()? != requirement {
                    return Err(Error::invalid(
                        "product requirement",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.requirements.contains_key(requirement) {
                    return Err(Error::invalid(
                        "product requirement",
                        format!("an identical requirement {requirement} already exists"),
                    ));
                }
                products.product(&content.product)?;
                statement("requirement statement", &content.statement)?;
                statement("requirement source", &content.source)?;
                match (&content.check, content.method) {
                    (Some(_), Some(Method::Analysis)) | (None, _) => {}
                    (Some(_), _) => {
                        return Err(Error::invalid(
                            "product requirement",
                            "a check the hub runs is verified by analysis; set method to analysis",
                        ))
                    }
                }
                match &content.check {
                    Some(
                        Check::CostAtMost { build_quantity, .. }
                        | Check::LeadTimeAtMost { build_quantity, .. },
                    ) if *build_quantity == 0 => {
                        Err(Error::invalid("check", "its build quantity is zero"))
                    }
                    Some(
                        Check::DeflectionAtMost { feature, .. }
                        | Check::FirstFrequencyAtLeast { feature, .. },
                    ) => statement("check feature", feature),
                    _ => Ok(()),
                }
            }
            VerificationEvent::StructuralRecorded { content } => {
                if !products.revisions.contains_key(&content.product_revision) {
                    return Err(Error::not_found(
                        "product revision",
                        &content.product_revision,
                    ));
                }
                if !products.has_part(&content.product_revision, &content.part_revision)? {
                    return Err(Error::invalid(
                        "structural report",
                        format!(
                            "part revision {} is not an item of product revision {}",
                            content.part_revision, content.product_revision
                        ),
                    ));
                }
                if !tenant.artifacts.contains_key(&content.report) {
                    return Err(Error::not_found("artifact", &content.report));
                }
                // Recording a report again would make it the latest again, so a
                // result bound to it would read current although another
                // part's record came in between.
                if self.structural.iter().any(|record| {
                    record.content.product_revision == content.product_revision
                        && record.content.report == content.report
                }) {
                    return Err(Error::invalid(
                        "structural report",
                        format!(
                            "report {} is already recorded for product revision {}; record a new run of the worker instead",
                            content.report, content.product_revision
                        ),
                    ));
                }
                statement("feature", &content.feature)?;
                statement("engine name", &content.engine.name)?;
                statement("engine version", &content.engine.version)?;
                statement("engine sha256", &content.engine.sha256)?;
                if content.converged != content.failure.is_none() {
                    return Err(Error::invalid(
                        "structural report",
                        "a record is converged exactly when it names no failure",
                    ));
                }
                if let Some(failure) = &content.failure {
                    statement("failure", failure)?;
                }
                Ok(())
            }
            VerificationEvent::RequirementConfirmed { requirement } => {
                let record = self.requirement(requirement)?;
                if record.confirmed.is_some() || record.withdrawn.is_some() {
                    return Err(Error::invalid(
                        "product requirement",
                        format!("{requirement} is already confirmed or withdrawn"),
                    ));
                }
                Ok(())
            }
            VerificationEvent::RequirementWithdrawn {
                requirement,
                reason,
            } => {
                if self.requirement(requirement)?.withdrawn.is_some() {
                    return Err(Error::invalid(
                        "product requirement",
                        format!("{requirement} is already withdrawn"),
                    ));
                }
                statement("reason", reason)
            }
            VerificationEvent::ResultRecorded { content } => {
                let requirement = self.in_force(&content.requirement)?;
                revision_of(&content.product_revision, &requirement.content.product)?;
                statement("finding", &content.finding)?;
                match requirement.content.method {
                    Some(method) if method == content.method => {}
                    Some(method) => {
                        return Err(Error::invalid(
                            "result",
                            format!(
                                "the requirement is verified by {method:?}, not {:?}",
                                content.method
                            ),
                        ))
                    }
                    None => {
                        return Err(Error::invalid(
                            "result",
                            "the requirement names no verification method yet",
                        ))
                    }
                }
                if requirement.content.check.is_some() != content.by_hub {
                    return Err(Error::invalid(
                        "result",
                        "a requirement with a hub check is verified by running verification.check, and only such a requirement is",
                    ));
                }
                // The kind of truth follows from the check or the method, as planning sets it.
                let truth = match (&requirement.content.check, content.method) {
                    (Some(check), _) => check.truth(),
                    (None, method) => method.truth(),
                };
                if content.truth != truth {
                    return Err(Error::invalid(
                        "result",
                        format!(
                            "its kind of truth is {:?}, but a result of this requirement is {truth:?}",
                            content.truth
                        ),
                    ));
                }
                if !content.by_hub && content.outcome == Outcome::Uncertain {
                    return Err(Error::invalid(
                        "result",
                        "a recorded result passes or fails; only a hub check is uncertain",
                    ));
                }
                if let Some(artifact) = &content.artifact {
                    if !tenant.artifacts.contains_key(artifact) {
                        return Err(Error::not_found("artifact", artifact));
                    }
                }
                if let Some(build) = &content.build {
                    let record = products
                        .builds
                        .builds
                        .get(build)
                        .ok_or_else(|| Error::not_found("build", build))?;
                    if record.product_revision != content.product_revision {
                        return Err(Error::invalid(
                            "result",
                            format!("build {build} is of a different product revision"),
                        ));
                    }
                }
                let measured = matches!(content.method, Method::Inspection | Method::Test);
                if measured && (content.build.is_none() || content.artifact.is_none()) {
                    return Err(Error::invalid(
                        "result",
                        "an inspection or a test names the built unit and the stored data behind it",
                    ));
                }
                if content.method == Method::Analysis
                    && !content.by_hub
                    && content.artifact.is_none()
                {
                    return Err(Error::invalid(
                        "result",
                        "an outside analysis names the stored report behind it",
                    ));
                }
                for assumption in &content.assumptions {
                    let named = &self.assumption(assumption)?.content.product;
                    if named != &requirement.content.product {
                        return Err(Error::invalid(
                            "result",
                            format!(
                                "assumption {assumption} is about product {named}, not {}; name only assumptions about the requirement's product",
                                requirement.content.product
                            ),
                        ));
                    }
                }
                Ok(())
            }
            VerificationEvent::AssumptionRecorded {
                assumption,
                content,
            } => {
                if &content.id()? != assumption {
                    return Err(Error::invalid(
                        "assumption",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.assumptions.contains_key(assumption) {
                    return Err(Error::invalid(
                        "assumption",
                        format!("an identical assumption {assumption} already exists"),
                    ));
                }
                products.product(&content.product)?;
                statement("question", &content.question)?;
                statement("assumed answer", &content.assumed)
            }
            VerificationEvent::AssumptionRestedOn {
                assumption,
                revision,
            } => {
                let record = self.assumption(assumption)?;
                revision_of(revision, &record.content.product)?;
                if record.rests.contains(revision) {
                    return Err(Error::invalid(
                        "assumption",
                        "that product revision already rests on it",
                    ));
                }
                if record.is_rejected() {
                    return Err(Error::invalid(
                        "assumption",
                        format!("{assumption} was answered differently, so nothing new rests on it; record a new assumption if one is needed"),
                    ));
                }
                Ok(())
            }
            VerificationEvent::AssumptionAnswered {
                assumption,
                confirmed,
                answer,
            } => {
                if !self.assumption(assumption)?.is_open() {
                    return Err(Error::invalid(
                        "assumption",
                        format!("{assumption} is already answered"),
                    ));
                }
                match (confirmed, answer) {
                    (true, None) => Ok(()),
                    (false, Some(answer)) => statement("answer", answer),
                    _ => Err(Error::invalid(
                        "answer",
                        "confirm the assumption, or give the different answer",
                    )),
                }
            }
        }
    }

    pub fn apply(&mut self, record: &VerificationEvent, actor: &ActorId, at_ms: u64) {
        let signed = || Signed {
            by: actor.clone(),
            at_ms,
        };
        match record {
            VerificationEvent::RequirementAdded {
                requirement,
                content,
            } => {
                self.requirements.insert(
                    requirement.clone(),
                    RequirementRecord {
                        content: content.clone(),
                        added: signed(),
                        confirmed: None,
                        withdrawn: None,
                    },
                );
            }
            VerificationEvent::RequirementConfirmed { requirement } => {
                if let Some(record) = self.requirements.get_mut(requirement) {
                    record.confirmed = Some(signed());
                }
            }
            VerificationEvent::RequirementWithdrawn {
                requirement,
                reason,
            } => {
                if let Some(record) = self.requirements.get_mut(requirement) {
                    record.withdrawn = Some((signed(), reason.clone()));
                }
            }
            VerificationEvent::ResultRecorded { content } => self.results.push(ResultRecord {
                content: content.clone(),
                recorded: signed(),
            }),
            VerificationEvent::AssumptionRecorded {
                assumption,
                content,
            } => {
                self.assumptions.insert(
                    assumption.clone(),
                    AssumptionRecord {
                        content: content.clone(),
                        recorded: signed(),
                        rests: BTreeSet::new(),
                        answer: None,
                    },
                );
            }
            VerificationEvent::AssumptionRestedOn {
                assumption,
                revision,
            } => {
                if let Some(record) = self.assumptions.get_mut(assumption) {
                    record.rests.insert(revision.clone());
                }
            }
            VerificationEvent::AssumptionAnswered {
                assumption,
                confirmed,
                answer,
            } => {
                if let Some(record) = self.assumptions.get_mut(assumption) {
                    record.answer = Some(AssumptionAnswer {
                        confirmed: *confirmed,
                        answer: answer.clone(),
                        signed: signed(),
                        revisions_then: None,
                    });
                }
            }
            VerificationEvent::StructuralRecorded { content } => {
                self.structural.push(StructuralRecord {
                    content: content.clone(),
                    recorded: signed(),
                });
            }
        }
    }
}

impl ProductState {
    /// Whether a part revision is an item of a product revision, through all sub-assemblies.
    fn has_part(&self, revision: &Digest, part: &Digest) -> Result<bool> {
        Ok(self
            .flatten(revision)?
            .iter()
            .any(|(item, _, _)| matches!(item, Item::PartRevision(found) if found == part)))
    }

    /// `revision` and every revision it replaced, newest first.
    fn lineage(&self, revision: &Digest) -> Vec<Digest> {
        let mut chain = Vec::new();
        let mut current = Some(revision.clone());
        while let Some(digest) = current {
            current = self
                .revisions
                .get(&digest)
                .and_then(|content| content.parent.clone());
            chain.push(digest);
        }
        chain
    }

    /// Notes, once an assumption is answered, how many revisions its product
    /// had then. Called after the event is applied.
    pub(crate) fn note_answer(&mut self, record: &VerificationEvent) {
        let VerificationEvent::AssumptionAnswered { assumption, .. } = record else {
            return;
        };
        let Some(found) = self.verification.assumptions.get_mut(assumption) else {
            return;
        };
        let count = self
            .products
            .get(&found.content.product)
            .map_or(0, |product| product.revisions.len());
        if let Some(answer) = &mut found.answer {
            answer.revisions_then = Some(count);
        }
    }

    /// Assumptions a product revision rests on, itself or through a revision it
    /// replaced. An assumption answered differently stops at the first revision
    /// recorded after the answer.
    pub(crate) fn assumptions_under(
        &self,
        revision: &Digest,
    ) -> Vec<(&Digest, &crate::verification::AssumptionRecord)> {
        let chain = self.lineage(revision);
        self.verification
            .assumptions
            .iter()
            .filter(|(_, record)| chain.iter().any(|digest| record.rests.contains(digest)))
            .filter(|(_, record)| {
                let Some(then) = record
                    .answer
                    .as_ref()
                    .filter(|answer| !answer.confirmed)
                    .and_then(|answer| answer.revisions_then)
                else {
                    return true;
                };
                self.products
                    .get(&record.content.product)
                    .and_then(|product| {
                        product.revisions.iter().position(|known| known == revision)
                    })
                    .is_some_and(|position| position < then)
            })
            .collect()
    }

    /// Runs one hub check. A check that cannot decide is uncertain. The
    /// finding is cut to the length a result's finding may have.
    pub(crate) fn run_check(
        &self,
        check: &Check,
        revision: &Digest,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Outcome, String, Bound)> {
        let (outcome, finding, bound) = self.run_check_uncut(check, revision, tenant, env)?;
        Ok((outcome, cut_finding(finding, MAX_FINDING_LEN), bound))
    }

    fn run_check_uncut(
        &self,
        check: &Check,
        revision: &Digest,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Outcome, String, Bound)> {
        let costed = |build: u32| -> std::result::Result<(BuildCost, Bound), String> {
            let (build, read) = self
                .sourcing
                .cost_at(revision, build, self, tenant, env)
                .map_err(|error| error.to_string())?;
            let bound = Bound {
                sourcing_policy: Some(read.sourcing_policy),
                offers: read.offers.into_iter().collect(),
                quotes: read.quotes.into_iter().collect(),
                ..Bound::default()
            };
            Ok((build, bound))
        };
        Ok(match check {
            Check::CostAtMost {
                build_quantity,
                cents_ex_gst,
            } => match costed(*build_quantity) {
                Err(reason) => (
                    Outcome::Uncertain,
                    format!("The cost could not be computed: {reason}."),
                    Bound::default(),
                ),
                Ok((build, bound)) => {
                    let total = build.priced_to_buy.ex_gst_cents;
                    // The roll-up succeeded, so a policy is declared.
                    let rate = self.sourcing.policy().map_or(0, |policy| policy.gst_basis_points);
                    let money = |cents: u64| ex_incl_text(cents, rate);
                    if build.complete {
                        (
                            Outcome::of(total <= *cents_ex_gst),
                            format!("Cost to buy {build_quantity} is {}; the limit is {}.", money(total), money(*cents_ex_gst)),
                            bound,
                        )
                    } else {
                        (
                            Outcome::Uncertain,
                            format!("The cost is incomplete: {} is priced so far, so it cannot be compared with the limit of {}.", money(total), money(*cents_ex_gst)),
                            bound,
                        )
                    }
                }
            },
            Check::LeadTimeAtMost {
                build_quantity,
                days,
            } => match costed(*build_quantity) {
                Err(reason) => (
                    Outcome::Uncertain,
                    format!("The lead time could not be computed: {reason}."),
                    Bound::default(),
                ),
                Ok((build, bound)) => {
                    let not_stated = build.lead_not_stated.len();
                    let stale = build.stale_lines;
                    match build.longest_stated_days.map(u64::from) {
                        _ if stale > 0 => (
                            Outcome::Uncertain,
                            format!("{stale} line(s) use a stale offer, so the lead time cannot be compared with {days} day(s); record current offers."),
                            bound,
                        ),
                        Some(longest) if not_stated == 0 => (
                            Outcome::of(longest <= u64::from(*days)),
                            format!("The longest lead time is {longest} day(s); the limit is {days}."),
                            bound,
                        ),
                        _ => (
                            Outcome::Uncertain,
                            format!("{not_stated} line(s) state no lead time, so the longest cannot be compared with {days} day(s)."),
                            bound,
                        ),
                    }
                }
            },
            Check::NoInterference => self.decide_from_assembly(revision, |record| {
                record
                    .content
                    .checks
                    .iter()
                    .find(|result| result.check == "interference")
                    .map_or((Outcome::Uncertain, "The assembly check did not report on interference.".to_owned()), |result| {
                        (result.outcome, result.finding.clone())
                    })
            })?,
            Check::InterfacesMatch => {
                self.decide_from_assembly(revision, |record| decide_joints(&record.content.checks))?
            }
            Check::MassAtMost { grams } => self.decide_from_assembly(revision, |record| match record.content.mass_mg {
                Some(mg) => (
                    Outcome::of(u128::from(mg) * 1000 <= u128::from(grams.micro())),
                    format!("The assembly weighs {:.3} g; the limit is {grams} g.", mg as f64 / 1000.0),
                ),
                None => (
                    Outcome::Uncertain,
                    "The assembly's mass is not known for every line, so it cannot be compared with the limit.".to_owned(),
                ),
            })?,
            Check::DeflectionAtMost { feature, mm } => self.decide_from_structural(revision, feature, |measured, label| (
                Outcome::of(measured.deflection_mm.unsigned_abs_micro() <= mm.micro()),
                format!(
                    "{label}: deflection {} mm; the limit is {mm} mm either way.",
                    measured.deflection_mm
                ),
            )),
            Check::FirstFrequencyAtLeast { feature, hz } => self.decide_from_structural(revision, feature, |measured, label| match measured.first_frequency_hz {
                Some(found) => (
                    Outcome::of(found.micro() >= hz.micro()),
                    format!("{label}: first natural frequency {found} Hz; the least allowed is {hz} Hz."),
                ),
                None => (
                    Outcome::Uncertain,
                    format!("{label}: the report has no natural frequency; run the worker with modes of 1 or more."),
                ),
            }),
            Check::DistinctItemsAtMost { count } => {
                let items: BTreeSet<_> = self
                    .flatten(revision)?
                    .into_iter()
                    .map(|(item, _, _)| item)
                    .collect();
                (
                    Outcome::of(items.len() <= *count as usize),
                    format!(
                        "The product has {} different item(s); the limit is {count}.",
                        items.len()
                    ),
                    Bound::default(),
                )
            }
        })
    }

    /// An assembly-family check, decided from the revision's latest assembly check.
    fn decide_from_assembly(
        &self,
        revision: &Digest,
        decide: impl FnOnce(&crate::assembly::AssemblyCheckRecord) -> (Outcome, String),
    ) -> Result<(Outcome, String, Bound)> {
        let Some(record) = self.assembly.latest(revision) else {
            return Ok((
                Outcome::Uncertain,
                "No assembly check is recorded for this product revision; run assembly.check first.".to_owned(),
                Bound::default(),
            ));
        };
        let check = canonical::digest(&record.content)?;
        let (outcome, finding) = decide(record);
        let suffix = format!(" (assembly facts {})", record.content.facts);
        Ok((
            outcome,
            format!(
                "{}{suffix}",
                cut_finding(finding, MAX_FINDING_LEN.saturating_sub(suffix.len()))
            ),
            Bound {
                assembly_facts: Some(record.content.facts.clone()),
                assembly_check: Some(check),
                ..Bound::default()
            },
        ))
    }

    /// A structural-family check, decided from the latest converged structural
    /// record for the revision and feature, given its measurements and a label.
    fn decide_from_structural(
        &self,
        revision: &Digest,
        feature: &str,
        decide: impl FnOnce(&StructuralMeasurements, &str) -> (Outcome, String),
    ) -> (Outcome, String, Bound) {
        let Some(record) = self.verification.latest_structural(revision, feature) else {
            return (
                Outcome::Uncertain,
                format!("No structural record names feature \"{feature}\" on this product revision; run the FieldCraft worker (python -m lightspeed_agent.fieldcraft structure) first."),
                Bound::default(),
            );
        };
        let content = &record.content;
        let bound = Bound {
            structural_report: Some(content.report.clone()),
            ..Bound::default()
        };
        // The check names only the feature: when records for it name
        // more than one part, it cannot tell which part is meant.
        let parts = self.verification.structural_parts(revision, feature);
        if parts.len() > 1 {
            let names: Vec<&str> = parts.iter().map(|part| part.as_str()).collect();
            return (
                Outcome::Uncertain,
                format!(
                    "Structural records for feature \"{feature}\" on this product revision name more than one part revision ({}), so the check cannot tell which part it means. Give each part's feature its own name.",
                    names.join(", ")
                ),
                bound,
            );
        }
        let label = format!(
            "{} {} result for \"{feature}\" on part revision {}, simulated and not yet qualified against a measured cut (report {})",
            content.engine.name, content.engine.version, content.part_revision, content.report
        );
        if !content.converged {
            return (
                Outcome::Uncertain,
                format!(
                    "{label}: the mesh did not converge ({}), so it cannot decide.",
                    content.failure.as_deref().unwrap_or("no reason given")
                ),
                bound,
            );
        }
        let (outcome, finding) = decide(&content.measurements, &label);
        (outcome, finding, bound)
    }

    /// Whether the assembly check a result read is the latest one of
    /// `revision`. A result that read no check is current only while there is
    /// none.
    pub(crate) fn read_latest_assembly_check(
        &self,
        revision: &Digest,
        bound: &Bound,
    ) -> Result<bool> {
        let latest = self.assembly.latest(revision);
        Ok(latest
            .map(|record| canonical::digest(&record.content))
            .transpose()?
            == bound.assembly_check)
    }

    /// Why a requirement's latest result no longer counts, tested in this
    /// order: it rests on an assumption answered differently, or it is a hub
    /// result whose bound is not current. With no `env` (a gate acceptance on
    /// replay) only the first is tested.
    pub(crate) fn result_stale(
        &self,
        check: Option<&Check>,
        revision: &Digest,
        result: &ResultContent,
        env: Option<&Env<'_>>,
    ) -> Result<Option<Stale>> {
        let rests_on_rejected = result.assumptions.iter().any(|assumption| {
            self.verification
                .assumptions
                .get(assumption)
                .is_some_and(AssumptionRecord::is_rejected)
        });
        if rests_on_rejected {
            return Ok(Some(Stale::RestsOnRejected));
        }
        Ok(match env {
            Some(env) if result.by_hub => {
                let causes = self.bound_changes(check, revision, &result.bound, env)?;
                (!causes.is_empty()).then_some(Stale::Superseded(causes))
            }
            _ => None,
        })
    }

    /// What a hub result was computed from that is no longer current:
    /// everything `read_changes` and `sourcing_changes` list.
    pub(crate) fn bound_changes(
        &self,
        check: Option<&Check>,
        revision: &Digest,
        bound: &Bound,
        env: &Env<'_>,
    ) -> Result<Vec<String>> {
        let mut causes = self.read_changes(check, revision, bound)?;
        causes.extend(self.sourcing_changes(bound, env)?);
        causes.extend(self.pick_changes(check, revision, bound, env));
        Ok(causes)
    }

    /// Whether the roll-up, run again now for a cost or lead-time check's
    /// revision and quantity, would use other offers or quotes than the
    /// result's bound. A result whose bound names no policy came from a
    /// roll-up that failed; it changed only if the roll-up now succeeds.
    pub(crate) fn pick_changes(
        &self,
        check: Option<&Check>,
        revision: &Digest,
        bound: &Bound,
        env: &Env<'_>,
    ) -> Vec<String> {
        let (Some(Check::CostAtMost { build_quantity, .. })
        | Some(Check::LeadTimeAtMost { build_quantity, .. })) = check
        else {
            return Vec::new();
        };
        let now = self.sourcing.picks_at(revision, *build_quantity, self, env);
        let same = match (&bound.sourcing_policy, now) {
            (Some(_), Ok((offers, quotes))) => {
                offers == bound.offers.iter().cloned().collect::<BTreeSet<_>>()
                    && quotes == bound.quotes.iter().cloned().collect::<BTreeSet<_>>()
            }
            (Some(_), Err(_)) => false,
            (None, now) => now.is_err(),
        };
        if same {
            Vec::new()
        } else {
            vec!["the cost would now be worked out from other offers or quotes".to_owned()]
        }
    }

    /// Why the record a structural or assembly check result read no longer
    /// stands for `revision`: a newer structural record or assembly check is
    /// recorded, or the product's interfaces changed since the latest
    /// assembly check.
    pub(crate) fn read_changes(
        &self,
        check: Option<&Check>,
        revision: &Digest,
        bound: &Bound,
    ) -> Result<Vec<String>> {
        let mut causes = Vec::new();
        match check {
            Some(
                Check::DeflectionAtMost { feature, .. }
                | Check::FirstFrequencyAtLeast { feature, .. },
            ) => {
                let latest = self
                    .verification
                    .latest_structural(revision, feature)
                    .map(|record| &record.content.report);
                if latest != bound.structural_report.as_ref() {
                    causes.push(format!("a newer structural record for feature \"{feature}\" on the old revision is recorded than the one the result read"));
                }
            }
            Some(Check::NoInterference | Check::InterfacesMatch | Check::MassAtMost { .. }) => {
                if !self.read_latest_assembly_check(revision, bound)? {
                    causes.push(
                        "a newer assembly check of the old revision is recorded than the one the result read"
                            .to_owned(),
                    );
                }
                // A check judged against interfaces that have changed since is not current.
                if self.assembly.latest(revision).is_some()
                    && !self
                        .revisions
                        .get(revision)
                        .is_some_and(|content| self.assembly.is_current(revision, &content.product))
                {
                    causes.push(
                        "the product's interfaces changed after the latest assembly check of the old revision"
                            .to_owned(),
                    );
                }
            }
            Some(
                Check::CostAtMost { .. }
                | Check::LeadTimeAtMost { .. }
                | Check::DistinctItemsAtMost { .. },
            )
            | None => {}
        }
        Ok(causes)
    }

    /// The offers, quotes and policy a hub check used that are no longer current.
    pub(crate) fn sourcing_changes(&self, bound: &Bound, env: &Env<'_>) -> Result<Vec<String>> {
        let mut causes = Vec::new();
        if let Some(policy) = &bound.sourcing_policy {
            let current = self
                .sourcing
                .policy
                .as_ref()
                .map(crate::sourcing::SourcingPolicy::id)
                .transpose()?;
            if current.as_ref() != Some(policy) {
                causes.push(format!(
                    "the sourcing policy {} it used was replaced",
                    policy.short()
                ));
            }
        }
        for offer in &bound.offers {
            match self.sourcing.offers.get(offer) {
                Some(record) if record.rejected.is_some() => {
                    causes.push(format!("offer {} it used was rejected", offer.short()));
                }
                Some(record) if self.sourcing.is_stale(record, env.now_ms) => {
                    causes.push(format!(
                        "offer {} it used is past its validity period",
                        offer.short()
                    ));
                }
                Some(_) => {}
                None => causes.push(format!("offer {} it used is not recorded", offer.short())),
            }
        }
        for quote in &bound.quotes {
            if !env.valid_quotes.iter().any(|(digest, _)| *digest == quote) {
                causes.push(format!(
                    "quote {} it used is no longer valid",
                    quote.short()
                ));
            }
        }
        Ok(causes)
    }

    /// Works out what a verification command will record and what it replies.
    pub(crate) fn plan_verification(
        &self,
        command: VerificationCommand,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Vec<ProductEvent>, ToolResult)> {
        let event = |record| ProductEvent::Verification { record };
        let state = &self.verification;
        match command {
            VerificationCommand::AddRequirement { content } => {
                let requirement = content.id()?;
                let mut result = ToolResult::success(format!(
                    "Added product requirement {requirement} as a proposal. It counts once a named person confirms it."
                ))
                .meta("requirement", requirement.as_str());
                if content.method.is_none() {
                    result
                        .findings
                        .push("It names no verification method, so it is an open item.".to_owned());
                }
                Ok((
                    vec![event(VerificationEvent::RequirementAdded {
                        requirement,
                        content,
                    })],
                    result,
                ))
            }
            VerificationCommand::ConfirmRequirement { requirement } => {
                let result =
                    ToolResult::success(format!("Confirmed product requirement {requirement}."))
                        .meta("requirement", requirement.as_str());
                Ok((
                    vec![event(VerificationEvent::RequirementConfirmed {
                        requirement,
                    })],
                    result,
                ))
            }
            VerificationCommand::WithdrawRequirement {
                requirement,
                reason,
            } => {
                let result =
                    ToolResult::success(format!("Withdrew product requirement {requirement}."));
                Ok((
                    vec![event(VerificationEvent::RequirementWithdrawn {
                        requirement,
                        reason,
                    })],
                    result,
                ))
            }
            VerificationCommand::RunChecks { revision } => {
                let content = self.revision(&revision)?;
                let assumptions: Vec<Digest> = self
                    .assumptions_under(&revision)
                    .into_iter()
                    .map(|(digest, _)| digest.clone())
                    .collect();
                let mut events = Vec::new();
                let mut ran = Vec::new();
                let mut all_passed = true;
                for (requirement, record) in &state.requirements {
                    let Some(check) = &record.content.check else {
                        continue;
                    };
                    if record.content.product != content.product
                        || record.confirmed.is_none()
                        || record.withdrawn.is_some()
                    {
                        continue;
                    }
                    let (outcome, finding, bound) =
                        self.run_check(check, &revision, tenant, env)?;
                    all_passed &= outcome == Outcome::Passed;
                    ran.push(json!({ "requirement": requirement, "statement": record.content.statement, "outcome": outcome, "finding": finding }));
                    events.push(event(VerificationEvent::ResultRecorded {
                        content: ResultContent::by_hub(
                            requirement.clone(),
                            revision.clone(),
                            check,
                            (outcome, finding, bound),
                            assumptions.clone(),
                        ),
                    }));
                }
                if events.is_empty() {
                    return Err(Error::invalid(
                        "verification",
                        "the product has no confirmed requirement with a hub check",
                    ));
                }
                let result = ToolResult::success(format!(
                    "Ran {} check(s) on product revision {revision}: {}.",
                    ran.len(),
                    if all_passed {
                        "all passed"
                    } else {
                        "not all passed"
                    }
                ))
                .meta("product_revision", revision.as_str())
                .meta("passed", all_passed)
                .meta("checks", ran)
                .next("Read every requirement's state with verification.matrix.");
                Ok((events, result))
            }
            VerificationCommand::RecordResult { content } => {
                let requirement = state.in_force(&content.requirement)?;
                let method = requirement.content.method.ok_or_else(|| {
                    Error::invalid("result", "the requirement names no verification method yet")
                })?;
                if method == Method::Demonstration {
                    self.sourcing
                        .require_approver(env.actor, "witness a demonstration")?;
                }
                let truth = method.truth();
                let outcome = Outcome::of(content.passed);
                let result = ToolResult::success(format!(
                    "Recorded a {truth:?} result for requirement {}: {outcome:?}.",
                    content.requirement
                ))
                .meta("requirement", content.requirement.as_str())
                .meta("passed", content.passed);
                Ok((
                    vec![event(VerificationEvent::ResultRecorded {
                        content: ResultContent {
                            requirement: content.requirement,
                            product_revision: content.product_revision,
                            method,
                            outcome,
                            truth,
                            by_hub: false,
                            finding: content.finding,
                            bound: Bound::default(),
                            build: content.build,
                            artifact: content.artifact,
                            assumptions: content.assumptions,
                        },
                    })],
                    result,
                ))
            }
            VerificationCommand::Matrix { revision } => {
                Ok((Vec::new(), self.matrix(&revision, env)?))
            }
            VerificationCommand::RecordStructural { .. } => Err(Error::invalid(
                "product command",
                "a structural report is read by the hub, which plans it separately",
            )),
            VerificationCommand::RecordAssumption { content, revisions } => {
                let assumption = content.id()?;
                let mut events = vec![event(VerificationEvent::AssumptionRecorded {
                    assumption: assumption.clone(),
                    content,
                })];
                let mut seen = BTreeSet::new();
                for revision in revisions {
                    if seen.insert(revision.clone()) {
                        events.push(event(VerificationEvent::AssumptionRestedOn {
                            assumption: assumption.clone(),
                            revision,
                        }));
                    }
                }
                let result = ToolResult::success(format!(
                    "Recorded assumption {assumption}. Work may continue on it; no gate passes until a named person answers."
                ))
                .meta("assumption", assumption.as_str());
                Ok((events, result))
            }
            VerificationCommand::RestOn {
                assumption,
                revision,
            } => {
                let result = ToolResult::success(format!(
                    "Product revision {revision} now rests on assumption {assumption}."
                ));
                Ok((
                    vec![event(VerificationEvent::AssumptionRestedOn {
                        assumption,
                        revision,
                    })],
                    result,
                ))
            }
            VerificationCommand::AnswerAssumption { assumption, answer } => {
                self.sourcing
                    .require_approver(env.actor, "answer an assumption")?;
                let record = state.assumption(&assumption)?;
                let confirmed = answer.is_none();
                // Every revision recorded so far that rests on it, itself or
                // through a revision it replaced, oldest first.
                let stale: Vec<&Digest> = self
                    .products
                    .get(&record.content.product)
                    .map(|product| product.revisions.as_slice())
                    .unwrap_or_default()
                    .iter()
                    .filter(|revision| {
                        self.lineage(revision)
                            .iter()
                            .any(|digest| record.rests.contains(digest))
                    })
                    .collect();
                let mut result = ToolResult::success(if confirmed {
                    format!("Confirmed assumption {assumption}. It is now a fact.")
                } else {
                    format!(
                        "Assumption {assumption} was answered differently. {} product revision(s) that rest on it are now stale.",
                        stale.len()
                    )
                })
                .meta("assumption", assumption.as_str())
                .meta("confirmed", confirmed);
                if !confirmed {
                    result = result.meta("stale_product_revisions", json!(stale)).next(
                        "Revise the product for the real answer, then verify the new revision.",
                    );
                }
                Ok((
                    vec![event(VerificationEvent::AssumptionAnswered {
                        assumption,
                        confirmed,
                        answer,
                    })],
                    result,
                ))
            }
            VerificationCommand::ListAssumptions { product, open_only } => {
                self.product(&product)?;
                let listed: Vec<Value> = state
                    .assumptions
                    .iter()
                    .filter(|(_, record)| {
                        record.content.product == product && (!open_only || record.is_open())
                    })
                    .map(|(digest, record)| json!({ "assumption": digest, "record": record }))
                    .collect();
                Ok((
                    Vec::new(),
                    ToolResult::success(format!(
                        "Found {} assumption(s) for product {product}.",
                        listed.len()
                    ))
                    .meta("product", product.as_str())
                    .meta("assumptions", listed),
                ))
            }
        }
    }

    /// Reads a stored FieldCraft report about a part of a product revision and
    /// works out the structural record. The hub decides what the file says;
    /// a refusal records nothing.
    pub(crate) fn plan_structural(
        &self,
        product_revision: Digest,
        report: Digest,
        bytes: &[u8],
    ) -> Result<(Vec<ProductEvent>, ToolResult)> {
        self.revision(&product_revision)?;
        let parsed: Report = serde_json::from_slice(bytes).map_err(|error| {
            Error::invalid(
                "structural report",
                format!("{report} is not a FieldCraft report: {error}"),
            )
        })?;
        if parsed.evidence != "simulated" {
            return Err(Error::invalid(
                "structural report",
                format!(
                    "its evidence is {:?}; only a simulated FieldCraft report is read here",
                    parsed.evidence
                ),
            ));
        }
        if parsed.known_answers.passed != Value::Bool(true) {
            return Err(Error::invalid(
                "structural report",
                "the known-answer checks did not pass; nothing is recorded",
            ));
        }
        if parsed.known_answers.cases.is_empty() {
            return Err(Error::invalid(
                "structural report",
                "it names no known-answer case, so nothing shows the engine was checked; run the worker's known-answer checks and record their report",
            ));
        }
        let part_revision = Digest::parse(&parsed.spec.revision).map_err(|_| {
            Error::invalid(
                "structural report",
                format!(
                    "its spec.revision {:?} is not a part revision digest",
                    parsed.spec.revision
                ),
            )
        })?;
        if !self.has_part(&product_revision, &part_revision)? {
            return Err(Error::invalid(
                "structural report",
                format!(
                    "part revision {part_revision} is not an item of product revision {product_revision}"
                ),
            ));
        }
        let measured = &parsed.measurements;
        let deflection_mm = if measured.deflection_mm.is_finite() {
            SignedDecimal::from_f64(measured.deflection_mm)
        } else {
            None
        }
        .ok_or_else(|| {
            Error::invalid("structural report", "deflection_mm is not a finite number")
        })?;
        let measurements = StructuralMeasurements {
            deflection_mm,
            max_displacement_mm: exact("max_displacement_mm", measured.max_displacement_mm)?,
            peak_von_mises_mpa: exact("peak_von_mises_mpa", measured.peak_von_mises_mpa)?,
            mesh_change_percent: exact("mesh_change_percent", measured.mesh_change_percent)?,
            first_frequency_hz: measured
                .first_frequency_hz
                .map(|value| exact("first_frequency_hz", value))
                .transpose()?,
        };
        let converged = parsed.failed.is_none();
        let content = StructuralContent {
            product_revision: product_revision.clone(),
            part_revision: part_revision.clone(),
            feature: parsed.spec.feature,
            report: report.clone(),
            engine: parsed.engine,
            converged,
            failure: parsed.failed,
            measurements,
        };
        let mut result = ToolResult::success(format!(
            "Recorded a simulated {} {} result for \"{}\" on part revision {part_revision} of product revision {product_revision}{}.",
            content.engine.name,
            content.engine.version,
            content.feature,
            if converged { "" } else { "; the mesh did not converge, so no check decides from it" }
        ))
        .artifact(report.clone())
        .meta("product_revision", product_revision.as_str())
        .meta("part_revision", part_revision.as_str())
        .meta("feature", content.feature.as_str())
        .meta("converged", converged)
        .meta("evidence", "simulated")
        .meta("measurements", serde_json::to_value(&content.measurements)?)
        .next("Run the product's hub checks with verification.check.");
        result.findings.push(
            "The result is simulated and not yet qualified against a measured cut.".to_owned(),
        );
        Ok((
            vec![ProductEvent::Verification {
                record: VerificationEvent::StructuralRecorded { content },
            }],
            result,
        ))
    }

    /// Each confirmed requirement's state for one exact product revision.
    pub(crate) fn matrix(&self, revision: &Digest, env: &Env<'_>) -> Result<ToolResult> {
        Ok(self.matrix_rows(revision, env)?.into_result())
    }

    /// The matrix as typed rows, read by `matrix` and the review packet.
    pub(crate) fn matrix_rows<'a>(
        &'a self,
        revision: &'a Digest,
        env: &Env<'_>,
    ) -> Result<Matrix<'a>> {
        let content = self.revision(revision)?;
        let state = &self.verification;
        let under = self.assumptions_under(revision);
        let rejected: Vec<&Digest> = under
            .iter()
            .filter(|(_, record)| record.is_rejected())
            .map(|(digest, _)| *digest)
            .collect();
        let open: Vec<(&Digest, &AssumptionRecord)> = under
            .iter()
            .filter(|(_, record)| record.is_open())
            .copied()
            .collect();
        // The latest result of each requirement, and its latest for this
        // revision, found in one pass.
        let mut last: BTreeMap<&Digest, &ResultRecord> = BTreeMap::new();
        let mut for_revision: BTreeMap<&Digest, &ResultRecord> = BTreeMap::new();
        for result in &state.results {
            last.insert(&result.content.requirement, result);
            if &result.content.product_revision == revision {
                for_revision.insert(&result.content.requirement, result);
            }
        }
        let mut rows = Vec::new();
        let mut proposals = Vec::new();
        let mut counts: BTreeMap<&'static str, u32> = BTreeMap::new();
        for (requirement, record) in &state.requirements {
            if record.content.product != content.product || record.withdrawn.is_some() {
                continue;
            }
            if record.confirmed.is_none() {
                proposals.push((requirement, record));
                continue;
            }
            let latest = for_revision.get(requirement).copied();
            let (status, reason): (&str, String) = if !rejected.is_empty() {
                (
                    "stale",
                    "the product revision rests on an assumption that was answered differently"
                        .to_owned(),
                )
            } else if record.content.method.is_none() {
                (
                    "no_method",
                    "the requirement names no verification method".to_owned(),
                )
            } else if let Some(result) = latest {
                let result = &result.content;
                match self.result_stale(
                    record.content.check.as_ref(),
                    revision,
                    result,
                    Some(env),
                )? {
                    Some(stale) => ("stale", stale.reason(result)),
                    None => {
                        let status = match (result.outcome, result.truth) {
                            (Outcome::Failed, _) => "failed",
                            (Outcome::Uncertain, _) => "uncertain",
                            (Outcome::Passed, Truth::Measured) => "verified_by_measurement",
                            (Outcome::Passed, Truth::Reported) => "verified_by_demonstration",
                            (Outcome::Passed, Truth::Inferred | Truth::Simulated) => {
                                "verified_by_analysis"
                            }
                        };
                        (status, result.finding.clone())
                    }
                }
            } else if let Some(other) = last.get(requirement) {
                (
                    "stale",
                    format!(
                        "the latest result is for product revision {}, not this one",
                        other.content.product_revision
                    ),
                )
            } else {
                ("not_verified", "no result is recorded".to_owned())
            };
            *counts.entry(status).or_default() += 1;
            rows.push(MatrixRow {
                requirement,
                record,
                state: status,
                reason,
                latest,
            });
        }
        Ok(Matrix {
            product: &content.product,
            revision,
            rows,
            proposals,
            counts,
            open,
            rejected,
        })
    }
}

/// One confirmed requirement's row of the matrix.
pub(crate) struct MatrixRow<'a> {
    pub(crate) requirement: &'a Digest,
    pub(crate) record: &'a RequirementRecord,
    pub(crate) state: &'static str,
    pub(crate) reason: String,
    /// Its latest result for this revision.
    pub(crate) latest: Option<&'a ResultRecord>,
}

/// The verification matrix of one product revision.
pub(crate) struct Matrix<'a> {
    pub(crate) product: &'a ProductId,
    pub(crate) revision: &'a Digest,
    pub(crate) rows: Vec<MatrixRow<'a>>,
    /// Requirements not yet confirmed.
    pub(crate) proposals: Vec<(&'a Digest, &'a RequirementRecord)>,
    pub(crate) counts: BTreeMap<&'static str, u32>,
    /// Open assumptions the revision rests on.
    pub(crate) open: Vec<(&'a Digest, &'a AssumptionRecord)>,
    /// Assumptions it rests on that were answered differently.
    pub(crate) rejected: Vec<&'a Digest>,
}

impl Matrix<'_> {
    /// Every row is verified, and there is at least one.
    pub(crate) fn all_verified(&self) -> bool {
        !self.rows.is_empty()
            && self
                .rows
                .iter()
                .all(|row| row.state.starts_with("verified"))
    }

    /// The matrix as the hub replies with it.
    pub(crate) fn into_result(self) -> ToolResult {
        let all_verified = self.all_verified();
        let Matrix {
            product,
            revision,
            rows,
            proposals,
            counts,
            open,
            rejected,
        } = self;
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let record = row.record;
                json!({
                    "requirement": row.requirement,
                    "statement": record.content.statement,
                    "source": record.content.source,
                    "method": record.content.method,
                    "check": record.content.check,
                    "state": row.state,
                    "reason": row.reason,
                    "result": row.latest.map(|result| json!({ "content": result.content, "recorded": result.recorded })),
                })
            })
            .collect();
        let proposals: Vec<Value> = proposals
            .iter()
            .map(|(requirement, record)| json!({ "requirement": requirement, "statement": record.content.statement }))
            .collect();
        let open: Vec<Value> = open
            .iter()
            .map(|(digest, record)| json!({ "assumption": digest, "question": record.content.question, "assumed": record.content.assumed }))
            .collect();
        let mut result = ToolResult::success(format!(
            "Product {} revision {revision}: {} confirmed requirement(s), {}.",
            product,
            rows.len(),
            if all_verified {
                "all verified"
            } else {
                "not all verified"
            }
        ))
        .meta("product", product.as_str())
        .meta("product_revision", revision.as_str())
        .meta("all_verified", all_verified)
        .meta("counts", json!(counts))
        .meta("requirements", rows)
        .meta("proposals", json!(proposals))
        .meta("open_assumptions", json!(open))
        .meta("rejected_assumptions", json!(rejected));
        if !open.is_empty() {
            result.findings.push(format!(
                "{} assumption(s) are open. No gate passes with an open assumption.",
                open.len()
            ));
        }
        if !rejected.is_empty() {
            result.findings.push("An assumption this revision rests on was answered differently. Revise the product and verify the new revision.".to_owned());
        }
        if !proposals.is_empty() {
            result.findings.push(format!(
                "{} requirement(s) are proposals and count for nothing until confirmed.",
                proposals.len()
            ));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{decide_joints, Outcome};
    use crate::assembly::CheckResult;

    fn joint(check: &str, outcome: Outcome, finding: &str) -> CheckResult {
        CheckResult {
            check: check.to_owned(),
            outcome,
            finding: finding.to_owned(),
            because: None,
        }
    }

    #[test]
    fn interfaces_match_fails_on_a_failed_joint_listed_after_an_uncertain_one() {
        let (outcome, finding) = decide_joints(&[
            joint("interface:a", Outcome::Uncertain, "no hole size is listed"),
            joint("fastener:b", Outcome::Failed, "the screw is too short"),
            joint("interface:c", Outcome::Passed, "holes line up"),
        ]);
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(
            finding,
            "fastener:b failed: the screw is too short; interface:a uncertain: no hole size is listed"
        );
    }
}
