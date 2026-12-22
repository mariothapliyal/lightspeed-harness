//! Maturity gates and change impact.
//!
//! A product revision moves up through `concept`, `prototype`, `pilot` and
//! `production`, in order. Each level is held by one exact revision and never
//! carries to another. The hub computes every condition of a gate from
//! records for these exact hashes and lists what is missing. There is no
//! force option: the only override is a named person accepting one specific
//! finding the hub marks acceptable. Once a product is baselined, a new
//! revision is a change with a reason, and the hub computes what the change
//! makes stale. See `docs/19-product-development.md`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assembly::{CheckResult, ASSEMBLY_RULES};
use crate::build::BuildRecord;
use crate::canonical;
use crate::currency::Stale;
use crate::design::{SourceKind, SubmissionRecord};
use crate::error::{Error, Result};
use crate::evidence::EvidenceContent;
use crate::hub::{INSPECT_CHECK, REQUIREMENTS_CHECK};
use crate::ids::{ActorId, BuildId, Digest, ProductId};
use crate::product::{Item, Line, ProductEvent, ProductRevisionContent, ProductState, Route};
use crate::result::ToolResult;
use crate::shop::DFM_CHECK;
use crate::sourcing::{dollars_text, Env};
use crate::state::{statement, TenantState, MAX_FIELD_LEN};
use crate::verification::{
    AssumptionRecord, Check, Method, Outcome, RequirementRecord, ResultContent, Signed, Truth,
};

#[cfg(test)]
mod later_rules;

/// The number of the rules gates are judged by now. A pass records it, and
/// replay judges the pass by the rules it records, so a new rule never makes
/// an older pass unreadable. A pass with none was judged by the first rules
/// (0). Whether a pass still stands is always judged by the rules of now.
///
/// Rules 1 judge the evidence of the levels below again, look into
/// sub-assemblies, count the assumptions a result names, report every
/// substitution in a unit that was measured, hold a part requirements check
/// to the requirements of now, count only an inspection of the part's own
/// geometry file, and refuse a design proposal nobody adopted.
pub const GATE_RULES: u32 = 1;

/// The assembly rules each number of the gate rules holds an assembly check
/// to. A new number of either kind adds an entry, so that an older pass is
/// read by the assembly rules of its time.
const ASSEMBLY_RULES_OF: [u32; GATE_RULES as usize + 1] = [0, 1];
const _: () = assert!(ASSEMBLY_RULES_OF[GATE_RULES as usize] == ASSEMBLY_RULES);

/// `GATE_RULES`, or in a test the number of a later build.
fn rules_now() -> u32 {
    GATE_RULES + crate::rules::later()
}

/// Whether a gate rules number is that of the first rules, left out of a record.
#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
pub(crate) fn is_first_rules(rules: &u32) -> bool {
    *rules == 0
}

/// Most findings one change may name as closed.
pub const MAX_CLOSES: usize = 64;

/// The longest time between deciding a gate (its basis's `as_of_ms`) and
/// recording the pass. Planning and the commit now share one clock read, so
/// a pass the hub writes has no lag; the allowance is kept so that passes
/// recorded by earlier builds, whose planning read the clock before the
/// commit did, still replay. A hand-written pass may use it to be judged up
/// to this much earlier than it was recorded.
pub const MAX_DECISION_LAG_MS: u64 = 10 * 60_000;

/// How far a product revision has been proven.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// An idea worth detailing.
    Concept,
    /// Worth building one.
    Prototype,
    /// Worth building several.
    Pilot,
    /// Released for making. It never releases anything to a machine.
    Production,
}

impl Level {
    pub const ALL: [Self; 4] = [
        Self::Concept,
        Self::Prototype,
        Self::Pilot,
        Self::Production,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Concept => "concept",
            Self::Prototype => "prototype",
            Self::Pilot => "pilot",
            Self::Production => "production",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|level| level.as_str() == text)
            .ok_or_else(|| {
                Error::invalid(
                    "gate level",
                    format!("{text} is not concept, prototype, pilot or production"),
                )
            })
    }

    /// The level that must be held first.
    pub fn previous(self) -> Option<Self> {
        match self {
            Self::Concept => None,
            Self::Prototype => Some(Self::Concept),
            Self::Pilot => Some(Self::Prototype),
            Self::Production => Some(Self::Pilot),
        }
    }
}

/// One condition of a gate, met or missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Condition {
    /// A stable identifier the hub computes, such as `assembly:not_checked`.
    pub key: String,
    /// What holds, or what to do next.
    pub text: String,
    /// Whether a named person may accept it when it is missing.
    pub acceptable: bool,
    /// For an acceptable finding, the digest of what an acceptance of it
    /// accepts: the assembly check content, the result (or, with no result,
    /// the requirement), the requirements check evidence, or the
    /// substitution. An acceptance counts only while this is unchanged, or a
    /// check run again says the same (`accepted_alike`).
    /// Not part of the reply; the acceptance records it.
    #[serde(skip)]
    pub about: Option<Digest>,
}

/// What a gate decision rested on, by hash.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Basis {
    /// The hub's clock when the gate was decided. On replay, offers and
    /// quotes are judged at this time.
    pub as_of_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requirements: Vec<Digest>,
    /// Hashes of the result contents relied on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<Digest>,
    /// Assumptions under the revision that a named person confirmed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumptions: Vec<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub submissions: Vec<Digest>,
    /// Design proposals its made parts came from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<Digest>,
    /// The stored facts of the latest assembly check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly_check: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sourcing_policy: Option<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotes: Vec<Digest>,
    /// Part pipeline evidence: inspections, DFM and part requirement checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptances: Vec<Digest>,
    /// The units the measured results relied on were measured on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measured_builds: Vec<BuildId>,
    /// The number of the gate rules it was judged by; left out for the first.
    #[serde(default, skip_serializing_if = "is_first_rules")]
    pub rules: u32,
}

/// How a gate is judged.
#[derive(Clone, Copy)]
pub(crate) struct Judge<'a> {
    /// The rules of now, or on replay those a pass records.
    rules: u32,
    /// The clock and quotes that prices are judged by. `None` asks whether
    /// a level that was passed still stands: each gate judges prices itself,
    /// so prices take no level back.
    prices: Option<&'a Env<'a>>,
}

impl<'a> Judge<'a> {
    pub(crate) fn now(env: &'a Env<'a>) -> Self {
        Self {
            rules: rules_now(),
            prices: Some(env),
        }
    }

    /// Whether a level passed earlier stands now, or what was recorded counts.
    pub(crate) fn standing_now() -> Self {
        Self {
            rules: rules_now(),
            prices: None,
        }
    }

    /// Whether a level passed earlier stands by the same rules: a pass read
    /// back from the log judges the levels below it as they were judged then.
    fn standing(self) -> Self {
        Self {
            prices: None,
            ..self
        }
    }

    /// An acceptance, which has no clock and names no rules: judged as far
    /// as every rule set agrees. Planning judged the rest, and a pass does again.
    const ACCEPTANCE: Judge<'static> = Judge {
        rules: 0,
        prices: None,
    };

    pub(crate) fn first_rules(self) -> bool {
        self.rules == 0
    }

    pub(crate) fn prices(self) -> Option<&'a Env<'a>> {
        self.prices
    }

    /// The number of the assembly rules an assembly check is held to.
    pub(crate) fn assembly_rules(self) -> u32 {
        ASSEMBLY_RULES_OF
            .get(self.rules as usize)
            .copied()
            .unwrap_or_else(crate::assembly::rules_now)
    }
}

/// A named person accepts one missing finding of one gate of one revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptanceContent {
    pub product_revision: Digest,
    pub level: Level,
    pub key: String,
    pub reason: String,
    /// What was accepted: the `about` digest of the finding when it was
    /// accepted. An acceptance counts only while the finding with its key is
    /// about the same thing; one recorded without it does not count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Digest>,
}

impl AcceptanceContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceRecord {
    pub content: AcceptanceContent,
    pub accepted: Signed,
}

/// A new product revision recorded as a change, with its reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeContent {
    pub product: ProductId,
    /// The revision the change starts from: the new revision's parent.
    pub from: Digest,
    /// The new revision.
    pub to: Digest,
    pub reason: String,
    /// Gate finding keys or requirement hashes the change says it closes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRecord {
    pub content: ChangeContent,
    pub recorded: Signed,
}

/// What a caller gives with a command that makes a product revision.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRequest {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassRecord {
    pub product_revision: Digest,
    pub level: Level,
    pub basis: Basis,
    pub passed: Signed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "gate_event", rename_all = "snake_case")]
pub enum GateEvent {
    Accepted {
        acceptance: Digest,
        content: AcceptanceContent,
    },
    Passed {
        product_revision: Digest,
        level: Level,
        /// Who passed the gate: a named person, or since step 10 an agent at
        /// design autonomy D3 or above for `concept` and `prototype`. The
        /// serialised name is kept so stored logs hash the same. It must be
        /// the event's actor.
        approver: ActorId,
        basis: Box<Basis>,
    },
    /// Recorded just before the new revision it names.
    ChangeRecorded { content: ChangeContent },
}

/// What `gate.show` reads.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GateTarget {
    Product(ProductId),
    Revision(Digest),
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum GateCommand {
    /// Lists every condition of a gate, met and missing. Reads only.
    Check {
        revision: Digest,
        level: Level,
    },
    /// A named person accepts one missing finding that the hub marks acceptable.
    Accept {
        revision: Digest,
        level: Level,
        key: String,
        reason: String,
    },
    /// Records the gate as passed when nothing is missing. A named person only.
    Pass {
        revision: Digest,
        level: Level,
    },
    Show {
        target: GateTarget,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateState {
    /// Passed gates in the order they were recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub passes: Vec<PassRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub acceptances: BTreeMap<Digest, AcceptanceRecord>,
    /// Changes by the new revision they made.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub changes: BTreeMap<Digest, ChangeRecord>,
}

impl GateState {
    pub fn is_empty(&self) -> bool {
        self.passes.is_empty() && self.acceptances.is_empty() && self.changes.is_empty()
    }

    pub fn holds(&self, revision: &Digest, level: Level) -> bool {
        self.passes
            .iter()
            .any(|pass| &pass.product_revision == revision && pass.level == level)
    }

    /// The highest level a revision holds.
    pub fn top(&self, revision: &Digest) -> Option<Level> {
        self.passes
            .iter()
            .filter(|pass| &pass.product_revision == revision)
            .map(|pass| pass.level)
            .max()
    }

    pub fn apply(&mut self, record: &GateEvent, actor: &ActorId, at_ms: u64) {
        let signed = || Signed {
            by: actor.clone(),
            at_ms,
        };
        match record {
            GateEvent::Accepted {
                acceptance,
                content,
            } => {
                self.acceptances.insert(
                    acceptance.clone(),
                    AcceptanceRecord {
                        content: content.clone(),
                        accepted: signed(),
                    },
                );
            }
            GateEvent::Passed {
                product_revision,
                level,
                basis,
                ..
            } => self.passes.push(PassRecord {
                product_revision: product_revision.clone(),
                level: *level,
                basis: (**basis).clone(),
                passed: signed(),
            }),
            GateEvent::ChangeRecorded { content } => {
                self.changes.insert(
                    content.to.clone(),
                    ChangeRecord {
                        content: content.clone(),
                        recorded: signed(),
                    },
                );
            }
        }
    }
}

/// The hub's view of one gate for one revision.
#[derive(Clone, Debug, Default)]
pub(crate) struct GateEvaluation {
    pub met: Vec<Condition>,
    pub missing: Vec<Condition>,
    pub basis: Basis,
}

#[derive(Default)]
struct Collect {
    met: Vec<Condition>,
    missing: Vec<Condition>,
    requirements: BTreeSet<Digest>,
    results: BTreeSet<Digest>,
    assumptions: BTreeSet<Digest>,
    submissions: BTreeSet<Digest>,
    proposals: BTreeSet<Digest>,
    assembly_check: Option<Digest>,
    build: Option<BuildId>,
    measured_builds: BTreeSet<BuildId>,
    sourcing_policy: Option<Digest>,
    offers: BTreeSet<Digest>,
    quotes: BTreeSet<Digest>,
    evidence: BTreeSet<Digest>,
}

/// One confirmed requirement as `pilot` judges it.
struct AtPilot<'a> {
    condition: Condition,
    met: bool,
    /// The digest of the latest result for the revision, and the result.
    result: Option<(Digest, &'a ResultContent)>,
    /// Quotes a current hub result used.
    quotes: Vec<Digest>,
}

impl Collect {
    fn met(&mut self, key: impl Into<String>, text: impl Into<String>) {
        self.met.push(Condition {
            key: key.into(),
            text: text.into(),
            acceptable: false,
            about: None,
        });
    }

    fn missing(&mut self, key: impl Into<String>, text: impl Into<String>) {
        self.missing.push(Condition {
            key: key.into(),
            text: text.into(),
            acceptable: false,
            about: None,
        });
    }
}

/// A made part's latest requirements check that did not pass only because of
/// what the hub can never check: a finding a named person may accept, listing
/// what was not checked.
fn part_unchecked(
    part: &Digest,
    label: &str,
    evidence: &EvidenceContent,
) -> Result<Option<Condition>> {
    if evidence.passed || evidence.unchecked.is_empty() {
        return Ok(None);
    }
    Ok(Some(Condition {
        key: format!("part:{part}:unchecked"),
        text: format!(
            "Made part {label}: the hub cannot check these, so the latest part requirements check did not pass: {}. A named person may accept them with gate.accept.",
            evidence.unchecked.join("; ")
        ),
        acceptable: true,
        about: Some(evidence.id()?),
    }))
}

/// The findings that keep a passed level from standing, on one line, cut to
/// a length a reader takes in.
fn lapsed_text(causes: &[Condition]) -> String {
    const SHOWN: usize = 3;
    let mut text = causes
        .iter()
        .take(SHOWN)
        .map(|cause| cause.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if causes.len() > SHOWN {
        text.push_str(&format!(" And {} more.", causes.len() - SHOWN));
    }
    text
}

fn outcome_word(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Passed => "passed",
        Outcome::Failed => "failed",
        Outcome::Uncertain => "uncertain",
    }
}

fn truth_word(truth: Truth) -> &'static str {
    match truth {
        Truth::Inferred => "inferred analysis",
        Truth::Simulated => "simulated analysis",
        Truth::Measured => "measurement",
        Truth::Reported => "a reported demonstration",
    }
}

/// Whether a requirement's check moves with offers and quotes.
fn reads_prices(record: &RequirementRecord) -> bool {
    record
        .content
        .check
        .as_ref()
        .is_some_and(Check::reads_prices)
}

/// The key of the only finding a person may accept: a requirement not
/// verified by measurement at `pilot`.
pub(crate) fn not_measured_key(requirement: &Digest) -> String {
    format!("requirement:{requirement}:not_measured")
}

const CLOSABLE_PREFIXES: [&str; 11] = [
    "level:",
    "assumption:",
    "requirements:",
    "requirement:",
    "submission:",
    "proposal:",
    "assembly:",
    "cost:",
    "build:",
    "offer:",
    "part:",
];

impl ProductState {
    fn confirmed_requirements(&self, product: &ProductId) -> Vec<(&Digest, &RequirementRecord)> {
        self.verification
            .requirements
            .iter()
            .filter(|(_, record)| {
                &record.content.product == product
                    && record.confirmed.is_some()
                    && record.withdrawn.is_none()
            })
            .collect()
    }

    /// One confirmed requirement at `pilot`: met by a measured pass on this
    /// exact revision, or missing with the reason. A result that no longer
    /// counts is stale, judged as `verification.matrix` judges it (see
    /// [`crate::currency`]).
    fn requirement_at_pilot(
        &self,
        revision: &Digest,
        requirement: &Digest,
        record: &RequirementRecord,
        judge: Judge<'_>,
    ) -> Result<AtPilot<'_>> {
        let statement = &record.content.statement;
        let latest = self.verification.latest_result(requirement, revision);
        let not_measured = |why: String, about: &Digest| {
            Condition {
            key: not_measured_key(requirement),
            text: format!("Requirement \"{statement}\" {why}. Record an inspection or test of a built unit of this revision, or a named person accepts it with gate.accept."),
            acceptable: true,
            about: Some(about.clone()),
        }
        };
        let Some(result) = latest else {
            return Ok(AtPilot {
                condition: not_measured("has no result for this revision".to_owned(), requirement),
                met: false,
                result: None,
                quotes: Vec::new(),
            });
        };
        let digest = canonical::digest(&result.content)?;
        let content = &result.content;
        let stale = self.result_stale(record.content.check.as_ref(), result, judge)?;
        let condition = |key: &str, text: String| Condition {
            key: format!("requirement:{requirement}:{key}"),
            text,
            acceptable: false,
            about: None,
        };
        let (condition, met) = match &stale {
            Some(Stale::RestsOnRejected) => (
                condition("stale", format!("Requirement \"{statement}\": its latest result rests on an assumption that was answered differently. Verify it again.")),
                false,
            ),
            Some(superseded @ Stale::Superseded { .. }) => (
                condition("stale", {
                    let reason = superseded.reason(content);
                    let stop = if reason.ends_with('.') { "" } else { "." };
                    format!("Requirement \"{statement}\": {reason}{stop}")
                }),
                false,
            ),
            None => match (content.outcome, content.truth) {
                (Outcome::Failed, _) => (
                    condition("failed", format!("Requirement \"{statement}\" failed on this revision: {} Change the design and verify the new revision.", content.finding)),
                    false,
                ),
                (Outcome::Uncertain, _) => (
                    condition("uncertain", format!("Requirement \"{statement}\" could not be decided on this revision: {} An uncertain result blocks like a failure.", content.finding)),
                    false,
                ),
                (Outcome::Passed, Truth::Measured) => (
                    condition(
                        "measured",
                        format!(
                            "Requirement \"{statement}\" is verified by measurement on build {}.",
                            content.build.as_ref().map_or("(none named)", |build| build.as_str())
                        ),
                    ),
                    true,
                ),
                (Outcome::Passed, truth) => (
                    not_measured(format!("is verified by {} only, not by measurement", truth_word(truth)), &digest),
                    false,
                ),
            },
        };
        // A stale result's quotes are not what the gate rests on.
        let quotes = if content.by_hub && stale.is_none() {
            content.bound.quotes.clone()
        } else {
            Vec::new()
        };
        Ok(AtPilot {
            condition,
            met,
            result: Some((digest, content)),
            quotes,
        })
    }

    /// One condition per assumption the revision rests on, itself or, except
    /// under the first rules, through a sub-assembly.
    fn gate_assumptions(
        &self,
        content: &ProductRevisionContent,
        revision: &Digest,
        judge: Judge<'_>,
        out: &mut Collect,
    ) {
        let under = if judge.first_rules() {
            self.own_assumptions(revision)
        } else {
            self.assumptions_under(revision)
        };
        for (digest, record) in under {
            let who = if record.content.product == content.product {
                "The revision".to_owned()
            } else {
                format!("Its sub-assembly {}", record.content.product)
            };
            Self::assumption_condition(&who, digest, record, out);
        }
    }

    /// The condition of one assumption that `who` rests on.
    fn assumption_condition(
        who: &str,
        digest: &Digest,
        record: &AssumptionRecord,
        out: &mut Collect,
    ) {
        match &record.answer {
            None => out.missing(
                format!("assumption:{digest}:open"),
                format!("{who} rests on an open assumption: {} (assumed: {}). No gate passes with an open assumption; a named person answers it with assumption.answer.", record.content.question, record.content.assumed),
            ),
            Some(answer) if !answer.confirmed => out.missing(
                format!("assumption:{digest}:answered_differently"),
                format!("{who} rests on an assumption that was answered differently: {} Revise the product for the real answer.", record.content.question),
            ),
            Some(_) => {
                out.assumptions.insert(digest.clone());
                out.met(
                    format!("assumption:{digest}"),
                    format!("Assumption confirmed by a named person: {}", record.content.question),
                );
            }
        }
    }

    /// Costs the revision at a build quantity of one and records what it used.
    fn gate_cost(
        &self,
        revision: &Digest,
        allow_estimates: bool,
        tenant: &TenantState,
        env: &Env<'_>,
        out: &mut Collect,
    ) {
        let (build, bound) = match self.sourcing.cost_at(revision, 1, self, tenant, env) {
            Ok(costed) => costed,
            Err(error) => {
                out.missing(
                    "cost:not_computed",
                    format!("The cost at a build quantity of 1 could not be computed: {error}."),
                );
                return;
            }
        };
        out.sourcing_policy = Some(bound.sourcing_policy);
        out.offers.extend(bound.offers);
        out.quotes.extend(bound.quotes);
        let missing_list = build.missing.join("; ");
        let (unpriced, estimated, stale) = (
            build.unpriced_lines,
            build.estimated_lines,
            build.stale_lines,
        );
        if unpriced > 0 {
            out.missing("cost:unpriced", format!("{unpriced} line(s) have no price at a build quantity of 1 ({missing_list}). Record an offer, request a quote or record an estimate."));
        }
        if stale > 0 {
            out.missing("cost:stale", format!("{stale} line(s) are costed from an offer past its validity period. Record a current offer."));
        }
        if estimated > 0 {
            if allow_estimates {
                out.met(
                    "cost:estimated",
                    format!("{estimated} line(s) are costed from a declared estimate, which this level allows."),
                );
            } else {
                out.missing("cost:estimated", format!("{estimated} line(s) are costed from an estimate, not a quote or an offer. Record an offer or request a quote."));
            }
        }
        if unpriced == 0 && stale == 0 {
            out.met(
                "cost:known",
                format!(
                    "The cost to buy one is {} ex GST, {} incl GST{}.",
                    dollars_text(build.priced_to_buy.ex_gst_cents),
                    dollars_text(build.priced_to_buy.incl_gst_cents),
                    if estimated > 0 {
                        ", partly estimated"
                    } else {
                        ""
                    }
                ),
            );
        }
    }

    fn gate_concept(
        &self,
        content: &ProductRevisionContent,
        revision: &Digest,
        tenant: &TenantState,
        judge: Judge<'_>,
        out: &mut Collect,
    ) -> Result<()> {
        let confirmed = self.confirmed_requirements(&content.product);
        if confirmed.is_empty() {
            out.missing("requirements:none_confirmed", format!("Product {} has no confirmed requirement. Propose one with product.requirement.add; a named person confirms it with product.requirement.confirm.", content.product));
        } else {
            out.requirements
                .extend(confirmed.iter().map(|(digest, _)| (*digest).clone()));
            out.met(
                "requirements:confirmed",
                format!("{} confirmed requirement(s).", confirmed.len()),
            );
        }
        out.met(
            "revision:lines",
            format!("The revision has {} line(s).", content.lines.len()),
        );
        let parts: BTreeSet<Digest> = self
            .flatten(revision)?
            .into_iter()
            .filter_map(|(item, _, _)| match item {
                Item::PartRevision(part) => Some(part),
                _ => None,
            })
            .collect();
        // Each output revision with the submissions that made it, in
        // submission order; a submission is listed once per revision.
        let mut made_by: BTreeMap<&Digest, Vec<(&Digest, &SubmissionRecord)>> = BTreeMap::new();
        for (digest, record) in &self.designs.submissions {
            let outputs: BTreeSet<&Digest> = record
                .content
                .outputs
                .values()
                .map(|output| &output.revision)
                .collect();
            for output in outputs {
                made_by.entry(output).or_default().push((digest, record));
            }
        }
        for part in &parts {
            if let Some(why) = tenant.not_adopted(part).filter(|_| !judge.first_rules()) {
                out.missing(
                    format!("part:{part}:not_adopted"),
                    format!("Part revision {} is a design proposal that {why}. Move the line to a revision of the part with product.update or product.revise.", part.short()),
                );
                continue;
            }
            // What built it, or built the revision it was derived from.
            let mut made = part;
            if !judge.first_rules() {
                while !made_by.contains_key(made) && !tenant.design_proposals.contains_key(made) {
                    let Some(before) = tenant.same_design_before(made) else {
                        break;
                    };
                    made = before;
                }
                if tenant.design_proposals.contains_key(made) {
                    out.proposals.insert(made.clone());
                    let rebuilds = self.designs.proposal_rebuilds.get(made);
                    match rebuilds.and_then(|rebuilds| rebuilds.last()) {
                        Some(last) if !last.reproduced => out.missing(
                            format!("proposal:{made}:rebuild_differs"),
                            format!("The latest rebuild of design proposal {} (part revision {}) gave a different file. Find why, then run design.rebuild again.", made.short(), part.short()),
                        ),
                        Some(_) => out.met(
                            format!("proposal:{made}:rebuilt"),
                            format!("The latest rebuild of design proposal {} gave the same file.", made.short()),
                        ),
                        None => out.met(
                            format!("proposal:{made}:rebuilt"),
                            format!("Design proposal {} was built by the hub's worker when it was made; no later rebuild is recorded.", made.short()),
                        ),
                    }
                    continue;
                }
            }
            let submissions = made_by.get(made).map_or(&[][..], Vec::as_slice);
            if submissions.is_empty() {
                out.met(
                    format!("part:{part}:imported"),
                    format!(
                        "Part revision {} has no design submission: imported, not rebuilt.",
                        part.short()
                    ),
                );
            }
            for &(digest, record) in submissions {
                out.submissions.insert(digest.clone());
                match (record.content.kind, record.rebuilds.last()) {
                    (SourceKind::Exact, _) => out.met(
                        format!("submission:{digest}:exact"),
                        format!("Part revision {} is exact geometry from submission {}: it has no recipe, so it is not rebuilt.", part.short(), digest.short()),
                    ),
                    (SourceKind::Script, Some(last)) if !last.reproduced => out.missing(
                        format!("submission:{digest}:rebuild_differs"),
                        format!("The latest rebuild of design submission {} (part revision {}) gave different files. Find why, then run design.rebuild again.", digest.short(), part.short()),
                    ),
                    (SourceKind::Script, Some(_)) => out.met(
                        format!("submission:{digest}:rebuilt"),
                        format!("The latest rebuild of design submission {} gave the same files.", digest.short()),
                    ),
                    (SourceKind::Script, None) => out.met(
                        format!("submission:{digest}:rebuilt"),
                        format!("Design submission {} was rebuilt by the hub's worker when it was made; no later rebuild is recorded.", digest.short()),
                    ),
                }
            }
        }
        Ok(())
    }

    /// Whether a person may accept an uncertain assembly check at
    /// `prototype`: only where the hub cannot open a line, or knows no mass
    /// for one. Decided from the reasons the check recorded, not from the
    /// finding's words: `completeness` and `interference` only when the only
    /// reason is lines the hub cannot open and something was placed and
    /// checked; `mass` only when the only reason is lines with no known mass;
    /// an interface or a fastener never. A check recorded with no reasons
    /// (before they were kept) never.
    fn assembly_uncertain_acceptable(check: &CheckResult) -> bool {
        if check.outcome != Outcome::Uncertain {
            return false;
        }
        let Some(because) = &check.because else {
            return false;
        };
        match check.check.as_str() {
            "mass" => because.only_unknown_masses(),
            "completeness" | "interference" => because.only_lines_the_hub_cannot_open(),
            _ => false,
        }
    }

    /// What the latest assembly check of `revision` adds to a prototype
    /// gate: met when every check passed, else one finding per check that did
    /// not, marked acceptable when a person may accept it.
    fn gate_assembly(
        &self,
        content: &ProductRevisionContent,
        revision: &Digest,
        judge: Judge<'_>,
        out: &mut Collect,
    ) {
        let outdated =
            self.assembly
                .out_of_date_by(revision, &content.product, judge.assembly_rules());
        match self.assembly.latest(revision) {
            None => out.missing(
                "assembly:not_checked",
                "No assembly check is recorded for this exact revision. Run assembly.check on it.",
            ),
            Some(record) => {
                out.assembly_check = Some(record.content.facts.clone());
                if let Some(why) = outdated {
                    return out.missing(
                        "assembly:out_of_date",
                        format!(
                            "The assembly check no longer counts: {why}. Run assembly.check again."
                        ),
                    );
                }
                let check_digest = canonical::digest(&record.content).ok();
                let mut all = true;
                for check in &record.content.checks {
                    if check.outcome != Outcome::Passed {
                        all = false;
                        let acceptable = Self::assembly_uncertain_acceptable(check);
                        out.missing.push(Condition {
                            key: format!("assembly:{}:{}", check.check, outcome_word(check.outcome)),
                            text: if acceptable {
                                format!(
                                    "Assembly check {} is uncertain: {} {}; a named person may accept it with gate.accept.",
                                    check.check,
                                    check.finding,
                                    if check.check == "mass" {
                                        "The hub knows no mass for a line"
                                    } else {
                                        "The hub cannot open a line"
                                    }
                                )
                            } else {
                                format!(
                                    "Assembly check {} is {}: {} Fix it and run assembly.check again.",
                                    check.check,
                                    outcome_word(check.outcome),
                                    check.finding
                                )
                            },
                            acceptable,
                            about: if acceptable { check_digest.clone() } else { None },
                        });
                    }
                }
                if all {
                    out.met(
                        "assembly:passed",
                        format!(
                            "All {} check(s) of the latest assembly check passed.",
                            record.content.checks.len()
                        ),
                    );
                }
            }
        }
    }

    fn gate_prototype(
        &self,
        content: &ProductRevisionContent,
        revision: &Digest,
        tenant: &TenantState,
        judge: Judge<'_>,
        out: &mut Collect,
    ) {
        self.gate_assembly(content, revision, judge, out);
        if let Some(env) = judge.prices {
            self.gate_cost(revision, true, tenant, env, out);
        }
        let confirmed = self.confirmed_requirements(&content.product);
        out.requirements
            .extend(confirmed.iter().map(|(digest, _)| (*digest).clone()));
        let mut all = true;
        for (digest, record) in &confirmed {
            if record.content.method.is_none() {
                all = false;
                out.missing(
                    format!("requirement:{digest}:no_method"),
                    format!("Requirement \"{}\" names no verification method. Withdraw it and propose it again with a method.", record.content.statement),
                );
            }
        }
        if all {
            out.met(
                "requirements:methods",
                format!(
                    "Every one of {} confirmed requirement(s) names a method.",
                    confirmed.len()
                ),
            );
        }
        out.met(
            "lines:routes",
            "Every line has a route: a line cannot be recorded without one.",
        );
    }

    fn gate_pilot(
        &self,
        content: &ProductRevisionContent,
        revision: &Digest,
        tenant: &TenantState,
        judge: Judge<'_>,
        out: &mut Collect,
    ) -> Result<()> {
        // The units whose substitutions are reported: the finished build,
        // and every unit a result relied on was measured on.
        let mut units: BTreeMap<&BuildId, &BuildRecord> = BTreeMap::new();
        match self.pilot_build(revision, judge) {
            Some((id, build)) => {
                out.build = Some(id.clone());
                out.met(
                    "build:finished",
                    format!("Build {id} of this exact revision is finished."),
                );
                units.insert(id, build);
            }
            None => {
                let short = self
                    .builds
                    .builds
                    .iter()
                    .filter(|(_, build)| &build.product_revision == revision)
                    .find_map(|(id, build)| Some((id, build.short_since_finished()?)));
                out.missing(
                    "build:none_finished",
                    match short {
                        Some((id, short)) => format!("No finished build of this exact revision has all it needs: in build {id}, {short}. Record what did arrive with build.receive and a reason, or finish another build."),
                        None => "No finished build of this exact revision exists. Start one with build.start and close it with build.finish.".to_owned(),
                    },
                );
            }
        }
        let confirmed = self.confirmed_requirements(&content.product);
        out.requirements
            .extend(confirmed.iter().map(|(digest, _)| (*digest).clone()));
        let mut relied: Vec<&ResultContent> = Vec::new();
        for (digest, record) in confirmed {
            let found = self.requirement_at_pilot(revision, digest, record, judge)?;
            if let Some((result, content)) = found.result {
                out.results.insert(result);
                relied.push(content);
            }
            // Prices take no level back: a limit on cost or lead time that
            // no longer holds is for the next gate to judge.
            if judge.prices.is_none() && self.price_limit_judged(revision, digest, record) {
                continue;
            }
            // A pass is checked again on replay with only the quotes in its
            // basis, so the quotes a current hub result used go in it too.
            out.quotes.extend(found.quotes);
            if found.met {
                out.met.push(found.condition);
                if !judge.first_rules() {
                    out.missing
                        .extend(self.failed_on_another_unit(revision, digest, record)?);
                }
            } else {
                out.missing.push(found.condition);
            }
        }
        if !judge.first_rules() {
            out.missing
                .extend(self.withdrawn_unmet(&content.product, revision, judge)?);
            for (id, build) in relied
                .iter()
                .filter_map(|result| self.builds.builds.get_key_value(result.build.as_ref()?))
            {
                out.measured_builds.insert(id.clone());
                units.insert(id, build);
            }
            let under = self.assumptions_under(revision);
            for (digest, record) in self.open_in_results(relied, &under) {
                Self::assumption_condition("A result it relies on", digest, record, out);
            }
        }
        for (id, build) in units {
            if let Some(short) = build
                .short_since_finished()
                .filter(|_| !judge.first_rules())
            {
                out.missing(
                    format!("build:{id}:short"),
                    format!("Build {id}, which was measured, is finished but short of what it needs: {short}. Record what did arrive with build.receive and a reason, or measure another unit."),
                );
            }
            out.missing
                .extend(self.substitutions_at_pilot(id, build, tenant));
        }
        if let Some(env) = judge.prices {
            self.gate_cost(revision, false, tenant, env, out);
        }
        Ok(())
    }

    /// Whether a requirement is a limit on cost or lead time that `pilot` was
    /// passed over for this revision, or a named person accepted there since.
    /// One confirmed after the pass and not yet looked at is no such limit.
    fn price_limit_judged(
        &self,
        revision: &Digest,
        requirement: &Digest,
        record: &RequirementRecord,
    ) -> bool {
        let pilot = |of: &Digest, level: Level| of == revision && level == Level::Pilot;
        reads_prices(record)
            && (self.gates.passes.iter().any(|pass| {
                pilot(&pass.product_revision, pass.level)
                    && pass.basis.requirements.contains(requirement)
            }) || self.gates.acceptances.values().any(|given| {
                pilot(&given.content.product_revision, given.content.level)
                    && given.content.key == not_measured_key(requirement)
            }))
    }

    /// Each limit on cost or lead time whose latest result on the revision is
    /// not a pass. What moved a price since `pilot` does not take `pilot`
    /// back, so `production` judges it.
    fn price_limits_not_held(
        &self,
        revision: &Digest,
        judge: Judge<'_>,
        out: &mut Collect,
    ) -> Result<()> {
        let product = &self.revision(revision)?.product;
        for (digest, record) in self.confirmed_requirements(product) {
            if !reads_prices(record) {
                continue;
            }
            let found = self.requirement_at_pilot(revision, digest, record, judge)?;
            if found
                .result
                .is_some_and(|(_, content)| content.outcome != Outcome::Passed)
            {
                out.missing.push(found.condition);
            }
        }
        Ok(())
    }

    /// Units of `revision` on which a requirement measured as passed on
    /// another was last measured as failed. A pass on the same unit replaces
    /// its failure; one on another unit does not say the first is sound.
    fn failed_on_another_unit(
        &self,
        revision: &Digest,
        requirement: &Digest,
        record: &RequirementRecord,
    ) -> Result<Vec<Condition>> {
        self.units_failing(revision, requirement)
            .map(|(build, content)| {
                Ok(Condition {
                    key: format!("requirement:{requirement}:failed_on:{build}"),
                    text: format!(
                        "Requirement \"{}\" passed on another unit, but build {build} last failed it: {} Measure that unit again, or a named person accepts it with gate.accept.",
                        record.content.statement, content.finding
                    ),
                    acceptable: true,
                    about: Some(canonical::digest(content)?),
                })
            })
            .collect()
    }

    /// Each requirement of the product that was withdrawn when what was last
    /// known of this revision was that it does not meet it. Withdrawing a
    /// requirement does not make the design better, so a named person says
    /// that the revision may go on without it.
    /// Asked whether a level still stands, limits on prices judged for it are
    /// left out.
    fn withdrawn_unmet(
        &self,
        product: &ProductId,
        revision: &Digest,
        judge: Judge<'_>,
    ) -> Result<Vec<Condition>> {
        let mut out = Vec::new();
        for (requirement, record) in &self.verification.requirements {
            let Some((by, reason)) = &record.withdrawn else {
                continue;
            };
            if &record.content.product != product
                || (judge.prices.is_none()
                    && !judge.first_rules()
                    && self.price_limit_judged(revision, requirement, record))
            {
                continue;
            }
            let unmet = self
                .verification
                .latest_result(requirement, revision)
                .map(|result| &result.content)
                .filter(|content| content.outcome != Outcome::Passed)
                .or_else(|| {
                    let unit = self.units_failing(revision, requirement).next();
                    unit.map(|(_, content)| content)
                });
            if let Some(content) = unmet {
                out.push(Condition {
                    key: format!("requirement:{requirement}:withdrawn_unmet"),
                    text: format!(
                        "Requirement \"{}\" was withdrawn by {} ({reason}) after its last result on this revision was {}: {} A named person accepts going on without it with gate.accept, or it is added and confirmed again.",
                        record.content.statement,
                        by.by,
                        if content.outcome == Outcome::Failed {
                            "a failure"
                        } else {
                            "uncertain"
                        },
                        content.finding
                    ),
                    acceptable: true,
                    about: Some(canonical::digest(&(content, reason))?),
                });
            }
        }
        Ok(out)
    }

    /// Units of `revision` whose last result for a requirement is a failure.
    fn units_failing<'a>(
        &'a self,
        revision: &Digest,
        requirement: &Digest,
    ) -> impl Iterator<Item = (&'a BuildId, &'a ResultContent)> {
        let mut last: BTreeMap<&BuildId, &ResultContent> = BTreeMap::new();
        for result in &self.verification.results {
            let content = &result.content;
            if &content.requirement == requirement && &content.product_revision == revision {
                if let Some(build) = &content.build {
                    last.insert(build, content);
                }
            }
        }
        last.into_iter()
            .filter(|(_, content)| content.outcome == Outcome::Failed)
    }

    /// The finished build of `revision` that `pilot` names, of those that have
    /// all they need: one built as designed where there is one. Under the
    /// first rules, the first finished one by id.
    fn pilot_build(&self, revision: &Digest, judge: Judge<'_>) -> Option<(&BuildId, &BuildRecord)> {
        let finished = || {
            self.builds.builds.iter().filter(|(_, build)| {
                &build.product_revision == revision && build.finished.is_some()
            })
        };
        let as_designed =
            |build: &BuildRecord| build.lines.iter().all(|line| line.substitution.is_none());
        if judge.first_rules() {
            return finished().next();
        }
        let whole = || finished().filter(|(_, build)| build.short_since_finished().is_none());
        whole()
            .find(|(_, build)| as_designed(build))
            .or_else(|| whole().next())
    }

    /// Each substituted line of a unit `pilot` rests on: what was built is
    /// not the revision as designed, which a named person may accept.
    fn substitutions_at_pilot(
        &self,
        id: &BuildId,
        build: &BuildRecord,
        tenant: &TenantState,
    ) -> Vec<Condition> {
        build
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| {
                let substitution = line.substitution.as_ref()?;
                let name = |item: &Item| Self::label(&self.describe(item, tenant), item);
                Some(Condition {
                    key: format!("build:{id}:substituted:{index}"),
                    text: format!(
                        "Build {id} line {index} used {} in place of the designed {} ({}), so the build is not this revision as designed. A named person may accept it with gate.accept.",
                        name(&substitution.item),
                        name(&line.planned.item),
                        substitution.reason
                    ),
                    acceptable: true,
                    about: canonical::digest(substitution).ok(),
                })
            })
            .collect()
    }

    fn gate_production(
        &self,
        revision: &Digest,
        tenant: &TenantState,
        judge: Judge<'_>,
        out: &mut Collect,
    ) -> Result<()> {
        if judge.prices.is_some() && !judge.first_rules() {
            self.price_limits_not_held(revision, judge, out)?;
        }
        for (item, route, quantity) in self.flatten(revision)? {
            let reference = item.reference();
            let label = Self::label(&self.describe(&item, tenant), &item);
            match route {
                Route::Buy | Route::BuyCustom => {
                    let Some(env) = judge.prices else { continue };
                    // The offer the cost roll-up would price this line from,
                    // when it is current: the same filter, rate and overflow
                    // checks, not a second copy of them.
                    let usable = self
                        .sourcing
                        .policy()
                        .ok()
                        .and_then(|policy| {
                            self.sourcing
                                .offered(
                                    &item,
                                    u128::from(quantity.value.micro()),
                                    quantity.unit,
                                    policy,
                                    env.now_ms,
                                )
                                .ok()
                        })
                        .filter(|cost| cost.basis == "offered" && !cost.stale)
                        .and_then(|cost| self.sourcing.offers.get_key_value(cost.offer.as_ref()?));
                    match usable {
                        Some((offer, record)) => {
                            out.offers.insert(offer.clone());
                            out.met(
                                format!("offer:{reference}"),
                                format!("Bought line {label} has a usable current offer {} from {} ({}).", offer.short(), record.content.spec.supplier, self.sourcing.standing(record).replace('_', " ")),
                            );
                        }
                        None => out.missing(
                            format!("offer:{reference}:none_usable"),
                            format!("Bought line {label} has no usable current offer: a full match, or an alternate a named approver accepted, with a price and a pack size, inside its validity period. Record one with offer.record."),
                        ),
                    }
                }
                Route::Make => {
                    let Item::PartRevision(part) = &item else {
                        out.missing(
                            format!("part:{reference}:not_a_part"),
                            format!("Line {label} is routed make but is not a part revision, so the part pipeline cannot check it."),
                        );
                        continue;
                    };
                    for (check, name, command) in [
                        (INSPECT_CHECK, "geometry inspection", "inspect_geometry"),
                        (DFM_CHECK, "DFM check", "check_dfm"),
                        (
                            REQUIREMENTS_CHECK,
                            "part requirements check",
                            "check_requirements",
                        ),
                    ] {
                        let latest = if check == INSPECT_CHECK && !judge.first_rules() {
                            tenant.counted_inspection(part).map(|(_, found)| found)
                        } else {
                            tenant.latest_check(part, check)
                        };
                        match latest {
                            Some(evidence) if check == REQUIREMENTS_CHECK => {
                                let changes = if judge.first_rules() {
                                    Vec::new()
                                } else {
                                    tenant.requirements_check_changes(&evidence.id()?, evidence)
                                };
                                if !changes.is_empty() {
                                    out.missing(
                                        format!("part:{part}:{check}:out_of_date"),
                                        format!("Made part {label}: its latest {name} no longer counts: {}. Run {command} again.", changes.join("; ")),
                                    );
                                } else if let Some(unchecked) = part_unchecked(part, &label, evidence)? {
                                    out.evidence.insert(evidence.id()?);
                                    out.missing.push(unchecked);
                                } else if evidence.passed {
                                    out.evidence.insert(evidence.id()?);
                                    out.met(
                                        format!("part:{part}:{check}"),
                                        format!("Made part {label}: the latest {name} passed."),
                                    );
                                } else {
                                    out.missing(
                                        format!("part:{part}:{check}:failed"),
                                        format!("Made part {label}: the latest {name} did not pass ({}). Fix it and run {command} again.", evidence.findings.join("; ")),
                                    );
                                }
                            }
                            Some(evidence) if evidence.passed => {
                                out.evidence.insert(evidence.id()?);
                                out.met(
                                    format!("part:{part}:{check}"),
                                    format!("Made part {label}: the latest {name} passed."),
                                );
                            }
                            Some(evidence) => out.missing(
                                format!("part:{part}:{check}:failed"),
                                format!("Made part {label}: the latest {name} did not pass ({}). Fix it and run {command} again.", evidence.findings.join("; ")),
                            ),
                            None => out.missing(
                                format!("part:{part}:{check}:missing"),
                                format!("Made part {label} has no {name}. Run {command} on part revision {part}."),
                            ),
                        }
                    }
                    let Some(env) = judge.prices else { continue };
                    let quote = env
                        .valid_quotes
                        .iter()
                        .filter(|(_, content)| &content.revision == part)
                        .map(|(digest, _)| *digest)
                        .min();
                    match quote {
                        Some(quote) => {
                            out.quotes.insert(quote.clone());
                            out.met(
                                format!("part:{part}:quote"),
                                format!("Made part {label} has a valid quote {}.", quote.short()),
                            );
                        }
                        None if tenant.is_superseded(part) => out.missing(
                            format!("part:{part}:no_quote"),
                            format!("Made part {label} has no valid quote, and part revision {part} is superseded, so the hub will not quote it. Move the product to the latest part revision with product.update."),
                        ),
                        None => out.missing(
                            format!("part:{part}:no_quote"),
                            format!("Made part {label} has no valid quote. Run request_quote for part revision {part}."),
                        ),
                    }
                }
            }
        }
        Ok(())
    }

    /// Why `revision`, which passed `level`, would not pass it now: every
    /// condition that is missing, prices aside. Empty while it still stands.
    pub(crate) fn lapsed(
        &self,
        revision: &Digest,
        level: Level,
        tenant: &TenantState,
        judge: Judge<'_>,
    ) -> Result<Vec<Condition>> {
        Ok(self
            .evaluate_gate(revision, level, tenant, judge.standing())?
            .missing)
    }

    /// The condition that the level before is held, and still stands.
    fn gate_previous(
        &self,
        revision: &Digest,
        previous: Level,
        tenant: &TenantState,
        judge: Judge<'_>,
        out: &mut Collect,
    ) -> Result<()> {
        let name = previous.as_str();
        if !self.gates.holds(revision, previous) {
            out.missing(
                format!("level:{name}:not_passed"),
                format!("This revision does not hold {name}. Pass {name} for this exact revision first; a level never carries over from another revision."),
            );
            return Ok(());
        }
        let mut causes = if judge.first_rules() {
            Vec::new()
        } else {
            self.lapsed(revision, previous, tenant, judge)?
        };
        // What this gate reports itself is not told twice.
        let whole = causes.is_empty();
        causes.retain(|cause| out.missing.iter().all(|own| own.key != cause.key));
        if whole {
            out.met(
                format!("level:{name}"),
                format!("This exact revision holds {name}."),
            );
        } else if judge.prices.is_none() {
            // Asked of a level above: its reader is told the causes
            // themselves, not each level they pass through.
            out.missing.extend(causes);
        } else if !causes.is_empty() {
            out.missing(
                format!("level:{name}:lapsed"),
                format!("This revision passed {name} but would not pass it now: {} Put that right and it holds again; run gate.check for {name} to see each finding.", lapsed_text(&causes)),
            );
        }
        Ok(())
    }

    /// Computes every condition of one gate for one exact revision.
    pub(crate) fn evaluate_gate(
        &self,
        revision: &Digest,
        level: Level,
        tenant: &TenantState,
        judge: Judge<'_>,
    ) -> Result<GateEvaluation> {
        let content = self.revision(revision)?;
        let mut out = Collect::default();
        self.gate_assumptions(content, revision, judge, &mut out);
        match level {
            Level::Concept => self.gate_concept(content, revision, tenant, judge, &mut out)?,
            Level::Prototype => self.gate_prototype(content, revision, tenant, judge, &mut out),
            Level::Pilot => self.gate_pilot(content, revision, tenant, judge, &mut out)?,
            Level::Production => self.gate_production(revision, tenant, judge, &mut out)?,
        }
        if let Some(previous) = level.previous() {
            // Judged last, since it leaves out what is said above; listed
            // first, since the level below comes before this one.
            let (met, missing) = (out.met.len(), out.missing.len());
            self.gate_previous(revision, previous, tenant, judge, &mut out)?;
            out.met.rotate_left(met);
            out.missing.rotate_left(missing);
        }
        // An acceptance counts only for a finding about what it accepted;
        // one recorded without `about` counts for nothing.
        let mut accepted: BTreeMap<&str, Vec<(&Digest, &Digest, &AcceptanceRecord)>> =
            BTreeMap::new();
        for (digest, record) in &self.gates.acceptances {
            let content = &record.content;
            if &content.product_revision != revision || content.level != level {
                continue;
            }
            if let Some(about) = &content.about {
                accepted
                    .entry(&content.key)
                    .or_default()
                    .push((about, digest, record));
            }
        }
        // The one given for exactly this, else the latest for a finding that
        // says the same: the first rules knew the first kind only.
        let acceptance_of =
            |condition: &Condition| -> Result<Option<(&Digest, &AcceptanceRecord)>> {
                let (Some(about), Some(given)) =
                    (&condition.about, accepted.get(condition.key.as_str()))
                else {
                    return Ok(None);
                };
                let mut best = None;
                for (what, digest, record) in given {
                    if *what == about {
                        return Ok(Some((*digest, *record)));
                    }
                    if !judge.first_rules()
                        && best.is_none_or(|(at_ms, id, _)| {
                            (at_ms, id) < (record.accepted.at_ms, *digest)
                        })
                        && self.accepted_alike(revision, &condition.key, what, about)?
                    {
                        best = Some((record.accepted.at_ms, *digest, *record));
                    }
                }
                Ok(best.map(|(_, digest, record)| (digest, record)))
            };
        let mut acceptances = BTreeSet::new();
        let mut missing = Vec::new();
        for condition in out.missing {
            let found = if condition.acceptable {
                acceptance_of(&condition)?
            } else {
                None
            };
            match found {
                Some((digest, record)) => {
                    acceptances.insert(digest.clone());
                    out.met.push(Condition {
                        text: format!(
                            "Accepted by {} (acceptance {}): {} The finding was: {}",
                            record.accepted.by,
                            digest.short(),
                            record.content.reason,
                            condition.text
                        ),
                        ..condition
                    });
                }
                None => missing.push(condition),
            }
        }
        let sorted = |set: BTreeSet<Digest>| set.into_iter().collect::<Vec<_>>();
        Ok(GateEvaluation {
            met: out.met,
            missing,
            basis: Basis {
                as_of_ms: judge.prices.map_or(0, |env| env.now_ms),
                requirements: sorted(out.requirements),
                results: sorted(out.results),
                assumptions: sorted(out.assumptions),
                submissions: sorted(out.submissions),
                proposals: sorted(out.proposals),
                assembly_check: out.assembly_check,
                build: out.build,
                sourcing_policy: out.sourcing_policy,
                offers: sorted(out.offers),
                quotes: sorted(out.quotes),
                evidence: sorted(out.evidence),
                acceptances: sorted(acceptances),
                measured_builds: out.measured_builds.into_iter().collect(),
                rules: judge.rules,
            },
        })
    }

    /// The revision and level that make a new revision of this content a
    /// change: the product's latest revision or the parent holds a level; or
    /// a revision the parent came from does, with no change recorded in
    /// between; or, where the parent came from no baseline, any revision of
    /// the product does. Only the first is asked on replay, since an older
    /// log may hold a revision recorded with no reason past the others.
    pub(crate) fn baseline_for(&self, content: &ProductRevisionContent) -> Option<(Digest, Level)> {
        let held = |revision: &Digest| Some((revision.clone(), self.gates.top(revision)?));
        let revisions = self
            .products
            .get(&content.product)
            .map_or(&[][..], |product| product.revisions.as_slice());
        let found = [revisions.last(), content.parent.as_ref()]
            .into_iter()
            .flatten()
            .find_map(held);
        if found.is_some() || !crate::rules::admitting() {
            return found;
        }
        for earlier in self.lineage(content.parent.as_ref()?) {
            if let Some(found) = held(&earlier) {
                return Some(found);
            }
            if self.gates.changes.contains_key(&earlier) {
                return None;
            }
        }
        revisions.iter().rev().find_map(held)
    }

    /// Refuses a new revision of `product` with no change reason when the
    /// product is baselined, as `check_change` would, before the revision's
    /// lines are known.
    pub(crate) fn require_reason_if_baselined(
        &self,
        product: &ProductId,
        change: Option<&ChangeRequest>,
    ) -> Result<()> {
        if change.is_some() {
            return Ok(());
        }
        let stub = ProductRevisionContent {
            product: product.clone(),
            parent: self.head(product).cloned(),
            lines: Vec::new(),
        };
        match self.baseline_for(&stub) {
            Some((held, level)) => Err(Error::invalid(
                "change",
                format!("product {product} is baselined: revision {held} holds {}, so a new revision is a change and needs a reason; give it with --reason, and name what it closes with --closes", level.as_str()),
            )),
            None => Ok(()),
        }
    }

    /// A new revision of a baselined product must come with its change record.
    pub(crate) fn check_change(
        &self,
        revision: &Digest,
        content: &ProductRevisionContent,
    ) -> Result<()> {
        match self.gates.changes.get(revision) {
            Some(change) => {
                if change.content.product != content.product
                    || Some(&change.content.from) != content.parent.as_ref()
                {
                    return Err(Error::invalid(
                        "change",
                        format!("the change recorded for {revision} does not name its product and parent"),
                    ));
                }
                Ok(())
            }
            None => match self.baseline_for(content) {
                Some((held, level)) => Err(Error::invalid(
                    "change",
                    format!("product {} is baselined: revision {held} holds {}, so a new revision is a change and needs a reason; give it with --reason, and name what it closes with --closes", content.product, level.as_str()),
                )),
                None => Ok(()),
            },
        }
    }

    /// Every finding key the hub reports for a revision at any level, and the
    /// requirements whose latest result on it failed.
    fn closable(
        &self,
        revision: &Digest,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<BTreeSet<String>> {
        let mut keys = BTreeSet::new();
        for level in Level::ALL {
            for condition in self
                .evaluate_gate(revision, level, tenant, Judge::now(env))?
                .missing
            {
                keys.insert(condition.key);
            }
        }
        // Each requirement's latest result for this revision, in one
        // backward pass: a requirement whose latest result failed.
        let mut seen = BTreeSet::new();
        for result in self.verification.results.iter().rev() {
            let content = &result.content;
            if &content.product_revision != revision || !seen.insert(&content.requirement) {
                continue;
            }
            if content.outcome == Outcome::Failed
                && self
                    .verification
                    .requirements
                    .contains_key(&content.requirement)
            {
                keys.insert(content.requirement.to_string());
            }
        }
        Ok(keys)
    }

    /// Puts a change record before the product revision a command makes, or
    /// refuses when the product is baselined and no reason is given.
    pub(crate) fn with_change(
        &self,
        mut events: Vec<ProductEvent>,
        change: Option<ChangeRequest>,
        result: &mut ToolResult,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<Vec<ProductEvent>> {
        let Some((index, revision, content)) =
            events
                .iter()
                .enumerate()
                .find_map(|(index, event)| match event {
                    ProductEvent::RevisionCreated { revision, content } => {
                        Some((index, revision.clone(), content.clone()))
                    }
                    _ => None,
                })
        else {
            return Ok(events);
        };
        if let Some((study, chosen)) = self.chosen_variant(&content.product) {
            result.findings.push(format!(
                "This goes on from revision {}, which study {study} chose. The variants recorded after it stay on record.",
                chosen.short()
            ));
        }
        let Some(change) = change else {
            self.check_change(&revision, &content)?;
            return Ok(events);
        };
        let from = content.parent.clone().ok_or_else(|| {
            Error::invalid(
                "change",
                "a product's first revision has no parent, so it is not a change",
            )
        })?;
        statement("change reason", &change.reason)?;
        if change.closes.len() > MAX_CLOSES {
            return Err(Error::invalid(
                "change",
                format!("name at most {MAX_CLOSES} findings it closes"),
            ));
        }
        // Four gate evaluations: only when the change names something it closes.
        let open = if change.closes.is_empty() {
            BTreeSet::new()
        } else {
            self.closable(&from, tenant, env)?
        };
        for key in &change.closes {
            if !open.contains(key) {
                return Err(Error::invalid(
                    "change",
                    format!("{key} is not a finding the hub reports for revision {from}, nor a requirement that failed on it; run gate.check to see the keys"),
                ));
            }
        }
        let baseline = self.baseline_for(&content);
        let record = ChangeContent {
            product: content.product.clone(),
            from: from.clone(),
            to: revision.clone(),
            reason: change.reason,
            closes: change.closes,
        };
        result
            .metadata
            .insert("change".to_owned(), serde_json::to_value(&record)?);
        result.next_actions.push(format!(
            "Read what the change makes stale with product.impact {from} {revision}."
        ));
        if let Some((held, level)) = baseline {
            result.findings.push(format!(
                "This is a change from a baseline: revision {} holds {}. No level carries to the new revision.",
                held.short(),
                level.as_str()
            ));
        }
        events.insert(
            index,
            ProductEvent::Gate {
                record: GateEvent::ChangeRecorded { content: record },
            },
        );
        Ok(events)
    }

    /// Checks a product event against the time it is recorded, before it is
    /// written (the commit's trial uses the same time it writes) and on
    /// replay: a study candidate after the study's time, and a gate pass
    /// whose basis was decided at another time, are refused.
    pub(crate) fn check_at(&self, record: &ProductEvent, at_ms: u64) -> Result<()> {
        match record {
            ProductEvent::Study { record } => self.studies.check_at(record, at_ms),
            ProductEvent::Gate {
                record: GateEvent::Passed { basis, .. },
            } => {
                let lag = at_ms.checked_sub(basis.as_of_ms);
                if lag.is_none_or(|lag| lag > MAX_DECISION_LAG_MS) {
                    return Err(Error::invalid(
                        "gate",
                        format!(
                            "the basis was decided at {} but the pass is recorded at {at_ms}; a pass is recorded within {} s after its gate is decided",
                            basis.as_of_ms,
                            MAX_DECISION_LAG_MS / 1000
                        ),
                    ));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub(crate) fn check_gate(&self, record: &GateEvent, tenant: &TenantState) -> Result<()> {
        match record {
            GateEvent::ChangeRecorded { content } => {
                self.revision_of(&content.from, &content.product, "change")?;
                if self.revisions.contains_key(&content.to)
                    || self.gates.changes.contains_key(&content.to)
                {
                    return Err(Error::invalid(
                        "change",
                        format!(
                            "revision {} already exists or already has a change",
                            content.to
                        ),
                    ));
                }
                statement("change reason", &content.reason)?;
                if crate::rules::over(content.closes.len(), MAX_CLOSES) {
                    return Err(Error::invalid(
                        "change",
                        format!("it names more than {MAX_CLOSES} findings"),
                    ));
                }
                for key in &content.closes {
                    let known = CLOSABLE_PREFIXES
                        .iter()
                        .any(|prefix| key.starts_with(prefix))
                        || Digest::parse(key).is_ok_and(|digest| {
                            self.verification.requirements.contains_key(&digest)
                        });
                    if !known || crate::rules::over(key.len(), MAX_FIELD_LEN) {
                        return Err(Error::invalid(
                            "change",
                            format!("{key} is not a gate finding key or a requirement"),
                        ));
                    }
                }
                Ok(())
            }
            GateEvent::Accepted {
                acceptance,
                content,
            } => {
                if &content.id()? != acceptance {
                    return Err(Error::invalid(
                        "acceptance",
                        "its identifier is not the hash of its contents",
                    ));
                }
                // The same finding about the same thing is accepted once; a
                // changed finding with the same key needs a new acceptance.
                if self.gates.acceptances.values().any(|record| {
                    record.content.product_revision == content.product_revision
                        && record.content.level == content.level
                        && record.content.key == content.key
                        && record.content.about == content.about
                }) {
                    return Err(Error::invalid(
                        "acceptance",
                        format!(
                            "{} is already accepted for this revision and level",
                            content.key
                        ),
                    ));
                }
                statement("reason", &content.reason)?;
                let revision = self.revision(&content.product_revision)?;
                // A level that no longer stands may need a finding accepted
                // again before it does. Asked only of a new acceptance: it
                // names no rules, so replay cannot tell what stood then.
                if crate::rules::admitting()
                    && self.gates.holds(&content.product_revision, content.level)
                    && self
                        .lapsed(
                            &content.product_revision,
                            content.level,
                            tenant,
                            Judge::standing_now(),
                        )?
                        .is_empty()
                {
                    return Err(Error::invalid(
                        "acceptance",
                        format!("the revision already holds {}", content.level.as_str()),
                    ));
                }
                let refuse = || {
                    Error::invalid(
                        "acceptance",
                        format!("{} is not a finding a person may accept: only a requirement not verified by measurement, withdrawn after it was not met or failed on another unit, or a substituted build line at pilot, an assembly check at prototype that is uncertain because the hub cannot check a line or knows no mass for it, or a made part's requirements the hub cannot check at production, can be accepted, and only while the hub reports it", content.key),
                    )
                };
                // The acceptable finding the gate reports for this key now,
                // judged as planning judges it: the first condition with the
                // key.
                let reported: Option<Condition> = match content.level {
                    Level::Concept => None,
                    Level::Prototype => {
                        let mut out = Collect::default();
                        self.gate_assembly(
                            revision,
                            &content.product_revision,
                            Judge::ACCEPTANCE,
                            &mut out,
                        );
                        out.missing
                            .into_iter()
                            .find(|condition| condition.key == content.key)
                    }
                    Level::Production => {
                        // A made part whose latest requirements check the
                        // production gate reports as unchecked.
                        let part = content
                            .key
                            .strip_prefix("part:")
                            .and_then(|rest| rest.strip_suffix(":unchecked"))
                            .and_then(|text| Digest::parse(text).ok())
                            .ok_or_else(refuse)?;
                        let made = self.flatten(&content.product_revision)?.into_iter().any(
                            |(item, route, _)| {
                                route == Route::Make && item == Item::PartRevision(part.clone())
                            },
                        );
                        match tenant.latest_check(&part, REQUIREMENTS_CHECK) {
                            Some(evidence) if made => part_unchecked(&part, "", evidence)?,
                            _ => None,
                        }
                    }
                    Level::Pilot if content.key.starts_with("build:") => {
                        // A substitution in a unit of this revision. Whether
                        // the pilot gate rests on that unit is judged when
                        // the acceptance is planned and when it is used.
                        self.builds
                            .builds
                            .iter()
                            .filter(|(_, build)| build.product_revision == content.product_revision)
                            .flat_map(|(id, build)| self.substitutions_at_pilot(id, build, tenant))
                            .find(|condition| condition.key == content.key)
                    }
                    Level::Pilot if content.key.ends_with(":withdrawn_unmet") => self
                        .withdrawn_unmet(
                            &revision.product,
                            &content.product_revision,
                            Judge::ACCEPTANCE,
                        )?
                        .into_iter()
                        .find(|condition| condition.key == content.key),
                    Level::Pilot if content.key.contains(":failed_on:") => {
                        let mut found = None;
                        for (digest, record) in self.confirmed_requirements(&revision.product) {
                            found = found.or(self
                                .failed_on_another_unit(&content.product_revision, digest, record)?
                                .into_iter()
                                .find(|condition| condition.key == content.key));
                        }
                        found
                    }
                    Level::Pilot => {
                        let requirement = content
                            .key
                            .strip_prefix("requirement:")
                            .and_then(|rest| rest.strip_suffix(":not_measured"))
                            .and_then(|text| Digest::parse(text).ok())
                            .ok_or_else(refuse)?;
                        let record = self
                            .confirmed_requirements(&revision.product)
                            .into_iter()
                            .find(|(digest, _)| **digest == requirement)
                            .map(|(_, record)| record)
                            .ok_or_else(refuse)?;
                        let found = self.requirement_at_pilot(
                            &content.product_revision,
                            &requirement,
                            record,
                            Judge::ACCEPTANCE,
                        )?;
                        (!found.met).then_some(found.condition)
                    }
                };
                // An acceptance an earlier build recorded without `about`
                // still replays where the finding was acceptable, but counts
                // for nothing (see `evaluate_gate`).
                match reported {
                    Some(condition)
                        if condition.acceptable
                            && condition.key == content.key
                            && (content.about.is_none() || condition.about == content.about) =>
                    {
                        Ok(())
                    }
                    _ => Err(refuse()),
                }
            }
            GateEvent::Passed {
                product_revision,
                level,
                approver,
                basis,
            } => {
                if self.gates.holds(product_revision, *level) {
                    return Err(Error::invalid(
                        "gate",
                        format!(
                            "revision {product_revision} already holds {}",
                            level.as_str()
                        ),
                    ));
                }
                // Who may pass (a named person, or an agent at design
                // autonomy D3 or above for `concept` and `prototype`) and
                // that `approver` is the event's actor are checked in
                // `check_actor`, which runs before this on replay and when
                // planned.
                let now = rules_now();
                if basis.rules > now || (crate::rules::admitting() && basis.rules != now) {
                    return Err(Error::invalid(
                        "gate",
                        format!("the pass was judged by gate rules {}, and this hub knows rules up to {now}; use the hub that wrote it or a newer one", basis.rules),
                    ));
                }
                let mut valid_quotes = Vec::new();
                for quote in &basis.quotes {
                    let (digest, content) = tenant
                        .quotes
                        .get_key_value(quote)
                        .ok_or_else(|| Error::not_found("quote", quote))?;
                    if content.expires_at_ms <= basis.as_of_ms {
                        return Err(Error::invalid(
                            "gate",
                            format!("quote {quote} had expired when the gate was decided"),
                        ));
                    }
                    valid_quotes.push((digest, content));
                }
                let env = Env {
                    now_ms: basis.as_of_ms,
                    actor: approver,
                    run: None,
                    valid_quotes,
                };
                let judge = Judge {
                    rules: basis.rules,
                    prices: Some(&env),
                };
                let evaluation = self.evaluate_gate(product_revision, *level, tenant, judge)?;
                if !evaluation.missing.is_empty() {
                    let keys: Vec<&str> =
                        evaluation.missing.iter().map(|c| c.key.as_str()).collect();
                    return Err(Error::invalid(
                        "gate",
                        format!("{} was not met for revision {product_revision} when it was recorded; missing: {}", level.as_str(), keys.join(", ")),
                    ));
                }
                if evaluation.basis != **basis {
                    return Err(Error::invalid(
                        "gate",
                        "the basis recorded with the pass is not what the records give",
                    ));
                }
                Ok(())
            }
        }
    }

    fn gate_result(
        &self,
        revision: &Digest,
        level: Level,
        evaluation: &GateEvaluation,
    ) -> ToolResult {
        let passed = evaluation.missing.is_empty();
        let held = self.gates.holds(revision, level);
        let mut result = ToolResult::success(format!(
            "Gate {} for revision {}: {}; {} condition(s) met, {} missing.",
            level.as_str(),
            revision.short(),
            match (held, passed) {
                (true, true) => "already passed",
                (true, false) => "passed earlier, and would not pass now",
                (false, true) => "nothing is missing",
                (false, false) => "not met",
            },
            evaluation.met.len(),
            evaluation.missing.len()
        ))
        .meta("product_revision", revision.as_str())
        .meta("level", level.as_str())
        .meta("passed", passed)
        .meta("held", held)
        .meta("missing", json!(evaluation.missing))
        .meta("met", json!(evaluation.met))
        .meta("basis", json!(evaluation.basis));
        result.findings = evaluation
            .missing
            .iter()
            .map(|condition| condition.text.clone())
            .collect();
        if passed && !held {
            result = result.next(format!(
                "A named person records it with gate.pass {revision} {}.",
                level.as_str()
            ));
        }
        if evaluation
            .missing
            .iter()
            .any(|condition| condition.acceptable)
        {
            result = result.next("A named person may accept a finding marked acceptable with gate.accept, giving a reason.");
        }
        result
    }

    /// Works out what a gate command will record and what it replies.
    pub(crate) fn plan_gate(
        &self,
        command: GateCommand,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Vec<ProductEvent>, ToolResult)> {
        let event = |record| ProductEvent::Gate { record };
        match command {
            GateCommand::Check { revision, level } => {
                let evaluation = self.evaluate_gate(&revision, level, tenant, Judge::now(env))?;
                Ok((Vec::new(), self.gate_result(&revision, level, &evaluation)))
            }
            GateCommand::Accept {
                revision,
                level,
                key,
                reason,
            } => {
                self.sourcing
                    .require_approver(env.actor, "accept a gate finding")?;
                let evaluation = self.evaluate_gate(&revision, level, tenant, Judge::now(env))?;
                let reported = evaluation
                    .missing
                    .iter()
                    .find(|condition| condition.key == key)
                    .ok_or_else(|| {
                        Error::invalid(
                            "acceptance",
                            format!("{key} is not a finding the hub reports now for revision {revision} at {}; run gate.check to see the keys", level.as_str()),
                        )
                    })?;
                if !reported.acceptable {
                    return Err(Error::invalid(
                        "acceptance",
                        format!(
                            "{key} is not a finding a person may accept: it has to be put right"
                        ),
                    ));
                }
                let content = AcceptanceContent {
                    product_revision: revision.clone(),
                    level,
                    key,
                    reason,
                    about: reported.about.clone(),
                };
                let acceptance = content.id()?;
                let result = ToolResult::success(format!(
                    "Accepted {} for gate {} of revision {}. The acceptance is recorded with your name and reason.",
                    content.key,
                    level.as_str(),
                    revision.short()
                ))
                .meta("acceptance", acceptance.as_str())
                .meta("product_revision", revision.as_str())
                .meta("level", level.as_str())
                .meta("key", content.key.as_str())
                .next("Run gate.check again to see what is still missing.");
                Ok((
                    vec![event(GateEvent::Accepted {
                        acceptance,
                        content,
                    })],
                    result,
                ))
            }
            GateCommand::Pass { revision, level } => {
                self.may_pass(env.actor, &revision, level)?;
                if self.gates.holds(&revision, level) {
                    return Err(Error::invalid(
                        "gate",
                        format!("revision {revision} already holds {}", level.as_str()),
                    ));
                }
                let evaluation = self.evaluate_gate(&revision, level, tenant, Judge::now(env))?;
                if !evaluation.missing.is_empty() {
                    let keys: Vec<&str> = evaluation
                        .missing
                        .iter()
                        .map(|condition| condition.key.as_str())
                        .collect();
                    return Err(Error::invalid(
                        "gate",
                        format!(
                            "{} is not met for revision {revision}; missing: {}. Run gate.check for what to do next",
                            level.as_str(),
                            keys.join(", ")
                        ),
                    ));
                }
                let result = ToolResult::success(format!(
                    "Revision {} now holds {}. The level belongs to this exact revision only.",
                    revision.short(),
                    level.as_str()
                ))
                .meta("product_revision", revision.as_str())
                .meta("level", level.as_str())
                .meta("met", json!(evaluation.met))
                .meta("basis", json!(evaluation.basis))
                .next("A new revision of this product is now a change: give --reason with it.");
                Ok((
                    vec![event(GateEvent::Passed {
                        product_revision: revision,
                        level,
                        approver: env.actor.clone(),
                        basis: Box::new(evaluation.basis),
                    })],
                    result,
                ))
            }
            GateCommand::Show { target } => Ok((Vec::new(), self.show_gates(&target, tenant)?)),
        }
    }

    /// The levels each revision passed, whether each still stands and why
    /// not, the acceptances and the change that made the revision.
    fn show_gates(&self, target: &GateTarget, tenant: &TenantState) -> Result<ToolResult> {
        let (product, revisions): (ProductId, Vec<Digest>) = match target {
            GateTarget::Product(product) => {
                (product.clone(), self.product(product)?.revisions.clone())
            }
            GateTarget::Revision(revision) => (
                self.revision(revision)?.product.clone(),
                vec![revision.clone()],
            ),
        };
        let mut rows = Vec::new();
        let mut findings = Vec::new();
        let mut baselined = 0;
        for revision in &revisions {
            let mut levels = Vec::new();
            let mut standing = None;
            for pass in self
                .gates
                .passes
                .iter()
                .filter(|pass| &pass.product_revision == revision)
            {
                let causes = self.lapsed(revision, pass.level, tenant, Judge::standing_now())?;
                if causes.is_empty() {
                    standing = standing.max(Some(pass.level));
                } else {
                    findings.push(format!(
                        "Revision {} passed {} but would not pass it now: {}",
                        revision.short(),
                        pass.level.as_str(),
                        lapsed_text(&causes)
                    ));
                }
                levels.push(json!({
                    "level": pass.level, "by": pass.passed.by, "at_ms": pass.passed.at_ms, "basis": pass.basis,
                    "stands": causes.is_empty(), "lapsed_because": causes,
                }));
            }
            let acceptances: Vec<Value> = self
                .gates
                .acceptances
                .iter()
                .filter(|(_, record)| &record.content.product_revision == revision)
                .map(|(digest, record)| json!({ "acceptance": digest, "level": record.content.level, "key": record.content.key, "reason": record.content.reason, "by": record.accepted.by, "at_ms": record.accepted.at_ms }))
                .collect();
            let holds = self.gates.top(revision);
            baselined += usize::from(holds.is_some());
            rows.push(json!({
                "product_revision": revision,
                "holds": holds,
                "stands_at": standing,
                "levels": levels,
                "acceptances": acceptances,
                "change": self.gates.changes.get(revision),
            }));
        }
        let mut result = ToolResult::success(format!(
            "Product {product}: {} revision(s), {baselined} holding a gate level.",
            revisions.len()
        ))
        .meta("product", product.as_str())
        .meta("revisions", rows);
        if !findings.is_empty() {
            result = result
                .next("Run gate.check on a level that no longer stands to see what to put right.");
        }
        result.findings = findings;
        Ok(result)
    }

    /// What a change from one revision to another makes stale. Computed from
    /// hashes; the caller states nothing.
    pub(crate) fn impact(&self, from: &Digest, to: &Digest, env: &Env<'_>) -> Result<ToolResult> {
        let old = self.revision(from)?;
        let new = self.revision(to)?;
        if old.product != new.product || from == to {
            return Err(Error::invalid(
                "impact",
                "give two different revisions of one product",
            ));
        }
        let by_designator = |content: &ProductRevisionContent| -> BTreeMap<String, Line> {
            content
                .lines
                .iter()
                .map(|line| (line.designator.to_string(), line.clone()))
                .collect()
        };
        let (before, after) = (by_designator(old), by_designator(new));
        let describe = |line: &Line| json!({ "designator": line.designator, "item": line.item, "quantity": line.quantity, "route": line.route });
        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut changed = Vec::new();
        // Designator to the fields that differ; added and removed lines differ in everything.
        let mut differs: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
        let everything: BTreeSet<&'static str> = ["item", "quantity", "route", "placement"]
            .into_iter()
            .collect();
        for (designator, line) in &after {
            match before.get(designator) {
                None => {
                    added.push(describe(line));
                    differs.insert(designator.clone(), everything.clone());
                }
                Some(was) => {
                    let mut fields = BTreeSet::new();
                    if was.item != line.item {
                        fields.insert("item");
                    }
                    if was.quantity != line.quantity {
                        fields.insert("quantity");
                    }
                    if was.route != line.route {
                        fields.insert("route");
                    }
                    if was.placements != line.placements {
                        fields.insert("placement");
                    }
                    let note = was.note != line.note;
                    if !fields.is_empty() || note {
                        let mut listed: Vec<&str> = fields.iter().copied().collect();
                        if note {
                            listed.push("note");
                        }
                        changed.push(json!({ "designator": designator, "fields": listed, "from": describe(was), "to": describe(line) }));
                    }
                    if !fields.is_empty() {
                        differs.insert(designator.clone(), fields);
                    }
                }
            }
        }
        for (designator, line) in &before {
            if !after.contains_key(designator) {
                removed.push(describe(line));
                differs.insert(designator.clone(), everything.clone());
            }
        }
        let touching = |wanted: &[&str]| -> Vec<String> {
            differs
                .iter()
                .filter(|(_, fields)| wanted.iter().any(|field| fields.contains(field)))
                .map(|(designator, fields)| {
                    format!(
                        "line {designator} ({})",
                        fields
                            .iter()
                            .filter(|field| wanted.contains(field))
                            .copied()
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
                .collect()
        };
        let cost_void: Vec<String> = differs
            .iter()
            .filter(|(_, fields)| {
                ["item", "quantity", "route"]
                    .iter()
                    .any(|f| fields.contains(f))
            })
            .map(|(designator, _)| designator.clone())
            .collect();
        let items_of = |revision: &Digest| -> Result<BTreeSet<Item>> {
            Ok(self
                .flatten(revision)?
                .into_iter()
                .map(|(item, _, _)| item)
                .collect())
        };
        let (old_items, new_items) = (items_of(from)?, items_of(to)?);

        let mut requirements = Vec::new();
        let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
        for (requirement, record) in self.confirmed_requirements(&old.product) {
            let latest = self.verification.latest_result(requirement, from);
            let (class, causes, reason): (&str, Vec<String>, String) = match latest {
                None => (
                    "no_result",
                    Vec::new(),
                    "No result is recorded on the old revision, so there is nothing to carry over. Verify it on the new revision.".to_owned(),
                ),
                Some(result) if !result.content.by_hub => (
                    "basis_unknown",
                    Vec::new(),
                    format!(
                        "This {} result rests on {}. Requirements are not tied to items, so the hub cannot tell which changed lines it depends on. It must be verified again on the new revision.",
                        match result.content.method {
                            Method::Analysis => "outside analysis",
                            Method::Inspection => "inspection",
                            Method::Test => "test",
                            Method::Demonstration => "demonstration",
                        },
                        match (&result.content.build, &result.content.artifact) {
                            (Some(build), _) => format!("build {build} of the old revision"),
                            (None, Some(artifact)) => format!("the stored report {}", artifact.short()),
                            (None, None) => "what a named person witnessed".to_owned(),
                        }
                    ),
                ),
                Some(result) => {
                    let mut causes = match &record.content.check {
                        Some(Check::CostAtMost { .. } | Check::LeadTimeAtMost { .. }) => {
                            let mut causes = touching(&["item", "quantity", "route"]);
                            causes.extend(self.sourcing_changes(&result.content.bound, env)?);
                            causes.extend(self.pick_changes(record.content.check.as_ref(), from, &result.content.bound, env));
                            causes
                        }
                        Some(Check::DistinctItemsAtMost { .. }) => old_items
                            .symmetric_difference(&new_items)
                            .map(|item| format!("item {} is {} the new revision", item.reference(), if new_items.contains(item) { "added in" } else { "not on" }))
                            .collect(),
                        Some(Check::NoInterference | Check::InterfacesMatch | Check::MassAtMost { .. }) => {
                            let mut causes = touching(&["item", "quantity", "placement"]);
                            causes.extend(self.read_changes(record.content.check.as_ref(), from, &result.content.bound, Judge::standing_now())?);
                            causes
                        }
                        Some(Check::DeflectionAtMost { feature, .. } | Check::FirstFrequencyAtLeast { feature, .. }) => {
                            let parts = self.verification.structural_parts(from, feature);
                            let latest = self.verification.latest_structural(from, feature);
                            let mut causes: Vec<String> = match latest {
                                Some(_) if parts.len() > 1 => vec![format!(
                                    "structural records for feature \"{feature}\" on the old revision name more than one part revision ({}), so the hub cannot tell which part the result rests on",
                                    parts.iter().map(|part| part.as_str()).collect::<Vec<_>>().join(", ")
                                )],
                                Some(structural) if !new_items.contains(&Item::PartRevision(structural.content.part_revision.clone())) => vec![format!(
                                    "part revision {} that the structural record names is not on the new revision",
                                    structural.content.part_revision
                                )],
                                _ => Vec::new(),
                            };
                            causes.extend(self.read_changes(record.content.check.as_ref(), from, &result.content.bound, Judge::standing_now())?);
                            causes
                        }
                        None => Vec::new(),
                    };
                    for assumption in &result.content.assumptions {
                        if self.verification.assumptions.get(assumption).is_some_and(AssumptionRecord::is_rejected) {
                            causes.push(format!("assumption {assumption} was answered differently"));
                        }
                    }
                    if causes.is_empty() {
                        (
                            "basis_unchanged",
                            causes,
                            "Must be recorded again for the new revision; nothing it rests on changed.".to_owned(),
                        )
                    } else {
                        let reason = format!("Must be verified again: {}.", causes.join("; "));
                        ("basis_changed", causes, reason)
                    }
                }
            };
            *counts.entry(class).or_default() += 1;
            requirements.push(json!({
                "requirement": requirement,
                "statement": record.content.statement,
                "check": record.content.check,
                "old_result": latest.map(|result| json!({ "outcome": result.content.outcome, "truth": result.content.truth, "finding": result.content.finding })),
                "can_rely_on": false,
                "class": class,
                "causes": causes,
                "reason": reason,
            }));
        }
        let builds: Vec<Value> = self
            .builds
            .builds
            .iter()
            .filter(|(_, build)| &build.product_revision == from)
            .map(|(id, build)| json!({ "build": id, "quantity": build.quantity, "finished": build.finished.is_some() }))
            .collect();
        let levels: Vec<Value> = self
            .gates
            .passes
            .iter()
            .filter(|pass| &pass.product_revision == from)
            .map(|pass| json!({ "level": pass.level, "by": pass.passed.by, "at_ms": pass.passed.at_ms }))
            .collect();
        let under_new: BTreeSet<&Digest> = self
            .assumptions_under(to)
            .into_iter()
            .map(|(digest, _)| digest)
            .collect();
        let assumptions: Vec<Value> = self
            .assumptions_under(from)
            .into_iter()
            .filter(|(_, record)| record.is_open())
            .map(|(digest, record)| json!({ "assumption": digest, "question": record.content.question, "also_under_new_revision": under_new.contains(digest) }))
            .collect();
        // The new revision's change record, only when it starts from `from`.
        let change = self
            .gates
            .changes
            .get(to)
            .filter(|change| &change.content.from == from);
        // What depends on the old revision: products that hold it as a
        // sub-assembly (at any depth), studies that name it, and its own
        // assembly check and structural records.
        let holders: Vec<Value> = self
            .holders(&BTreeSet::from([from.clone()]))
            .into_iter()
            .map(|holder| {
                let unfinished: Vec<&BuildId> = self
                    .builds
                    .builds
                    .iter()
                    .filter(|(_, build)| {
                        &build.product_revision == holder && build.finished.is_none()
                    })
                    .map(|(id, _)| id)
                    .collect();
                json!({
                    "product_revision": holder,
                    "product": self.revisions.get(holder).map(|content| &content.product),
                    "holds": self.gates.top(holder),
                    "unfinished_builds": unfinished,
                })
            })
            .collect();
        let studies: Vec<Value> = self
            .studies
            .studies
            .iter()
            .filter(|(_, record)| record.candidates.iter().any(|candidate| &candidate.revision == from))
            .map(|(study, record)| {
                json!({
                    "study": study,
                    "concluded": record.conclusion.is_some(),
                    "finalist": record.conclusion.as_ref().is_some_and(|conclusion| conclusion.finalists.contains(from)),
                    "chosen": record.choice.as_ref().is_some_and(|(chosen, _)| chosen == from),
                })
            })
            .collect();
        let assembly = self.assembly.latest(from).map(|record| {
            json!({
                "facts": record.content.facts,
                "at_ms": record.at_ms,
                "checks": record.content.checks.iter().map(|check| json!({ "check": check.check, "outcome": check.outcome })).collect::<Vec<_>>(),
            })
        });
        let structural: Vec<Value> = self
            .verification
            .structural
            .iter()
            .filter(|record| &record.content.product_revision == from)
            .map(|record| json!({ "feature": record.content.feature, "part_revision": record.content.part_revision, "report": record.content.report, "converged": record.content.converged }))
            .collect();
        let again = requirements
            .iter()
            .filter(|row| row["class"] != "no_result")
            .count();
        let mut result = ToolResult::success(format!(
            "From {} to {}: {} line(s) added, {} removed, {} changed; {again} requirement result(s) must be verified again ({} with a changed basis); {} line cost(s) void; {} build(s) of the old revision; the old revision held {} level(s), none of which carry over.",
            from.short(),
            to.short(),
            added.len(),
            removed.len(),
            changed.len(),
            counts.get("basis_changed").copied().unwrap_or(0),
            cost_void.len(),
            builds.len(),
            levels.len()
        ))
        .meta("product", old.product.as_str())
        .meta("from", from.as_str())
        .meta("to", to.as_str())
        .meta("lines", json!({ "added": added, "removed": removed, "changed": changed }))
        .meta("requirements", requirements)
        .meta("requirement_counts", json!(counts))
        .meta("costs_void", json!(cost_void))
        .meta("builds_of_old_revision", builds)
        .meta("old_revision_levels", levels)
        .meta("open_assumptions_on_old_revision", assumptions)
        .meta("holders_of_old_revision", holders)
        .meta("studies_naming_old_revision", studies)
        .meta("assembly_check_of_old_revision", json!(assembly))
        .meta("structural_records_of_old_revision", structural)
        .meta("change", json!(change));
        result.findings.push(
            "A result counts only for the exact revision it was recorded on, so no result of the old revision verifies the new one."
                .to_owned(),
        );
        if counts.get("basis_unknown").is_some_and(|count| *count > 0) {
            result.findings.push("Some results were measured, witnessed or read from an outside report. Requirements are not tied to items, so the hub cannot say which changed lines they depend on.".to_owned());
        }
        Ok(result)
    }
}
