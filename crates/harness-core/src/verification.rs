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

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, BuildId, Digest, ProductId};
use crate::product::{ProductEvent, ProductState};
use crate::result::ToolResult;
use crate::sourcing::Env;
use crate::state::{TenantState, MAX_FIELD_LEN};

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
    MassAtMost { grams: crate::product::Decimal },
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
pub struct Signed {
    pub by: ActorId,
    pub at_ms: u64,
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
    fn is_open(&self) -> bool {
        self.answer.is_none()
    }

    fn is_rejected(&self) -> bool {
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
}

impl VerificationEvent {
    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Self::ResultRecorded { content } => content.artifact.as_ref(),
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationState {
    pub requirements: BTreeMap<Digest, RequirementRecord>,
    /// Results in the order they were recorded.
    pub results: Vec<ResultRecord>,
    pub assumptions: BTreeMap<Digest, AssumptionRecord>,
}

fn nonblank(what: &'static str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(Error::invalid(what, "it is empty"));
    }
    if value.len() > MAX_FIELD_LEN * 4 {
        return Err(Error::invalid(
            what,
            format!("exceeds maximum length of {} bytes", MAX_FIELD_LEN * 4),
        ));
    }
    Ok(())
}

impl VerificationState {
    pub fn is_empty(&self) -> bool {
        self.requirements.is_empty() && self.results.is_empty() && self.assumptions.is_empty()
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
            let content = products
                .revisions
                .get(revision)
                .ok_or_else(|| Error::not_found("product revision", revision))?;
            if &content.product == product {
                Ok(())
            } else {
                Err(Error::invalid(
                    "product revision",
                    format!("{revision} is not a revision of product {product}"),
                ))
            }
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
                if !products.products.contains_key(&content.product) {
                    return Err(Error::not_found("product", &content.product));
                }
                nonblank("requirement statement", &content.statement)?;
                nonblank("requirement source", &content.source)?;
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
                    _ => Ok(()),
                }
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
                nonblank("reason", reason)
            }
            VerificationEvent::ResultRecorded { content } => {
                let requirement = self.in_force(&content.requirement)?;
                revision_of(&content.product_revision, &requirement.content.product)?;
                nonblank("finding", &content.finding)?;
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
                    self.assumption(assumption)?;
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
                if !products.products.contains_key(&content.product) {
                    return Err(Error::not_found("product", &content.product));
                }
                nonblank("question", &content.question)?;
                nonblank("assumed answer", &content.assumed)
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
                    (false, Some(answer)) => nonblank("answer", answer),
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
                    });
                }
            }
        }
    }
}

impl ProductState {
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

    /// Assumptions a product revision rests on, itself or through a revision it replaced.
    pub(crate) fn assumptions_under(
        &self,
        revision: &Digest,
    ) -> Vec<(&Digest, &crate::verification::AssumptionRecord)> {
        let chain = self.lineage(revision);
        self.verification
            .assumptions
            .iter()
            .filter(|(_, record)| chain.iter().any(|digest| record.rests.contains(digest)))
            .collect()
    }

    /// Runs one hub check. A check that cannot decide is uncertain.
    pub(crate) fn run_check(
        &self,
        check: &Check,
        revision: &Digest,
        tenant: &TenantState,
        env: &Env<'_>,
    ) -> Result<(Outcome, String, Bound)> {
        let costed = |build: u32| -> std::result::Result<(Value, Bound), String> {
            let result = self
                .sourcing
                .roll_up(revision, &[build], self, tenant, env)
                .map_err(|error| error.to_string())?;
            let digests = |key: &str| -> Vec<Digest> {
                result.metadata["bound_to"][key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|value| Digest::parse(value.as_str()?).ok())
                    .collect()
            };
            let bound = Bound {
                sourcing_policy: result.metadata["bound_to"]["sourcing_policy"]
                    .as_str()
                    .and_then(|text| Digest::parse(text).ok()),
                offers: digests("offers"),
                quotes: digests("quotes"),
            };
            Ok((result.metadata["builds"][0].clone(), bound))
        };
        let decide = |passed: bool| {
            if passed {
                Outcome::Passed
            } else {
                Outcome::Failed
            }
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
                    let total = build["priced_to_buy"]["ex_gst_cents"].as_u64().unwrap_or(0);
                    if build["complete"] == true {
                        (
                            decide(total <= *cents_ex_gst),
                            format!("Cost to buy {build_quantity} is {total} cents ex GST; the limit is {cents_ex_gst}."),
                            bound,
                        )
                    } else {
                        (
                            Outcome::Uncertain,
                            format!("The cost is incomplete ({total} cents ex GST priced so far), so it cannot be compared with {cents_ex_gst}."),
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
                    let not_stated = build["lead_time"]["not_stated"]
                        .as_array()
                        .map_or(0, Vec::len);
                    match build["lead_time"]["longest_stated_days"].as_u64() {
                        Some(longest) if not_stated == 0 => (
                            decide(longest <= u64::from(*days)),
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
            Check::NoInterference | Check::InterfacesMatch | Check::MassAtMost { .. } => {
                let Some(record) = self.assembly.latest(revision) else {
                    return Ok((
                        Outcome::Uncertain,
                        "No assembly check is recorded for this product revision; run assembly.check first.".to_owned(),
                        Bound::default(),
                    ));
                };
                let ran = &record.content.checks;
                let (outcome, finding) = match check {
                    Check::NoInterference => ran
                        .iter()
                        .find(|result| result.check == "interference")
                        .map_or((Outcome::Uncertain, "The assembly check did not report on interference.".to_owned()), |result| {
                            (result.outcome, result.finding.clone())
                        }),
                    Check::InterfacesMatch => {
                        let joints: Vec<_> = ran
                            .iter()
                            .filter(|result| result.check.starts_with("interface:") || result.check.starts_with("fastener:"))
                            .collect();
                        match joints.iter().find(|result| result.outcome != Outcome::Passed) {
                            Some(result) => (result.outcome, format!("{}: {}", result.check, result.finding)),
                            None if joints.is_empty() => (
                                Outcome::Uncertain,
                                "The product has no interface that names lines of this revision.".to_owned(),
                            ),
                            None => (Outcome::Passed, format!("All {} interface and joint check(s) passed.", joints.len())),
                        }
                    }
                    Check::MassAtMost { grams } => match record.content.mass_mg {
                        Some(mg) => (
                            decide(u128::from(mg) * 1000 <= u128::from(grams.micro())),
                            format!("The assembly weighs {:.3} g; the limit is {grams} g.", mg as f64 / 1000.0),
                        ),
                        None => (
                            Outcome::Uncertain,
                            "The assembly's mass is not known for every line, so it cannot be compared with the limit.".to_owned(),
                        ),
                    },
                    _ => (Outcome::Uncertain, String::new()),
                };
                (
                    outcome,
                    format!("{finding} (assembly facts {})", record.content.facts),
                    Bound::default(),
                )
            }
            Check::DistinctItemsAtMost { count } => {
                let items: BTreeSet<_> = self
                    .flatten(revision)?
                    .into_iter()
                    .map(|(item, _, _)| item)
                    .collect();
                (
                    decide(items.len() <= *count as usize),
                    format!(
                        "The product has {} different item(s); the limit is {count}.",
                        items.len()
                    ),
                    Bound::default(),
                )
            }
        })
    }

    /// Whether what a hub result was computed from is still current.
    fn bound_is_current(&self, bound: &Bound, env: &Env<'_>) -> Result<bool> {
        if let Some(policy) = &bound.sourcing_policy {
            let current = self
                .sourcing
                .policy
                .as_ref()
                .map(crate::sourcing::SourcingPolicy::id)
                .transpose()?;
            if current.as_ref() != Some(policy) {
                return Ok(false);
            }
        }
        let offers_current = bound.offers.iter().all(|offer| {
            self.sourcing.offers.get(offer).is_some_and(|record| {
                record.rejected.is_none() && !self.sourcing.is_stale(record, env.now_ms)
            })
        });
        let quotes_current = bound
            .quotes
            .iter()
            .all(|quote| env.valid_quotes.iter().any(|(digest, _)| *digest == quote));
        Ok(offers_current && quotes_current)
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
                self.sourcing
                    .require_approver(env.actor, "confirm a product requirement")?;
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
                self.sourcing
                    .require_approver(env.actor, "withdraw a product requirement")?;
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
                let content = self
                    .revisions
                    .get(&revision)
                    .ok_or_else(|| Error::not_found("product revision", &revision))?;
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
                        content: ResultContent {
                            requirement: requirement.clone(),
                            product_revision: revision.clone(),
                            method: Method::Analysis,
                            outcome,
                            truth: Truth::Inferred,
                            by_hub: true,
                            finding,
                            bound,
                            build: None,
                            artifact: None,
                            assumptions: assumptions.clone(),
                        },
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
                let truth = match method {
                    Method::Analysis => Truth::Simulated,
                    Method::Inspection | Method::Test => Truth::Measured,
                    Method::Demonstration => {
                        self.sourcing
                            .require_approver(env.actor, "witness a demonstration")?;
                        Truth::Reported
                    }
                };
                let outcome = if content.passed {
                    Outcome::Passed
                } else {
                    Outcome::Failed
                };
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
                let mut result = ToolResult::success(if confirmed {
                    format!("Confirmed assumption {assumption}. It is now a fact.")
                } else {
                    format!(
                        "Assumption {assumption} was answered differently. {} product revision(s) that rest on it are now stale.",
                        record.rests.len()
                    )
                })
                .meta("assumption", assumption.as_str())
                .meta("confirmed", confirmed);
                if !confirmed {
                    result = result
                        .meta("stale_product_revisions", json!(record.rests))
                        .next(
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
                if !self.products.contains_key(&product) {
                    return Err(Error::not_found("product", &product));
                }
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

    /// Each confirmed requirement's state for one exact product revision.
    pub(crate) fn matrix(&self, revision: &Digest, env: &Env<'_>) -> Result<ToolResult> {
        let content = self
            .revisions
            .get(revision)
            .ok_or_else(|| Error::not_found("product revision", revision))?;
        let state = &self.verification;
        let under = self.assumptions_under(revision);
        let rejected: Vec<&Digest> = under
            .iter()
            .filter(|(_, record)| record.is_rejected())
            .map(|(digest, _)| *digest)
            .collect();
        let open: Vec<Value> = under
            .iter()
            .filter(|(_, record)| record.is_open())
            .map(|(digest, record)| json!({ "assumption": digest, "question": record.content.question, "assumed": record.content.assumed }))
            .collect();
        let mut rows = Vec::new();
        let mut proposals = Vec::new();
        let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
        for (requirement, record) in &state.requirements {
            if record.content.product != content.product || record.withdrawn.is_some() {
                continue;
            }
            if record.confirmed.is_none() {
                proposals.push(
                    json!({ "requirement": requirement, "statement": record.content.statement }),
                );
                continue;
            }
            let results: Vec<&ResultRecord> = state
                .results
                .iter()
                .filter(|result| &result.content.requirement == requirement)
                .collect();
            let latest = results
                .iter()
                .rev()
                .find(|result| &result.content.product_revision == revision);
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
                let rests_on_rejected = result.assumptions.iter().any(|assumption| {
                    state
                        .assumptions
                        .get(assumption)
                        .is_some_and(AssumptionRecord::is_rejected)
                });
                if rests_on_rejected {
                    (
                        "stale",
                        "the result rests on an assumption that was answered differently"
                            .to_owned(),
                    )
                } else if result.by_hub && !self.bound_is_current(&result.bound, env)? {
                    ("stale", "the offers, quotes or sourcing policy the check used have changed or expired; run verification.check again".to_owned())
                } else {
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
            } else if let Some(other) = results.last() {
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
            rows.push(json!({
                "requirement": requirement,
                "statement": record.content.statement,
                "source": record.content.source,
                "method": record.content.method,
                "check": record.content.check,
                "state": status,
                "reason": reason,
                "result": latest.map(|result| json!({ "content": result.content, "recorded": result.recorded })),
            }));
        }
        let verified = rows.iter().all(|row| {
            row["state"]
                .as_str()
                .is_some_and(|state| state.starts_with("verified"))
        });
        let all_verified = verified && !rows.is_empty();
        let mut result = ToolResult::success(format!(
            "Product {} revision {revision}: {} confirmed requirement(s), {}.",
            content.product,
            rows.len(),
            if all_verified {
                "all verified"
            } else {
                "not all verified"
            }
        ))
        .meta("product", content.product.as_str())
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
        Ok(result)
    }
}
