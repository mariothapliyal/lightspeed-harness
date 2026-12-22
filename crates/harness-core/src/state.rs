//! The current view of one tenant, built only by applying events in order.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::design::{
    DesignRequest, DesignRequestDecision, DesignRequestStatus, ProposalDecision, ProposalRecord,
};
use crate::error::{Error, Result};
use crate::event::{Event, EventKind, RunLink};
use crate::evidence::EvidenceContent;
use crate::ids::{ActorId, Digest, PartId};
use crate::job::approval::ApprovalBasis;
use crate::job::{JobEnv, JobEvent, JobState};
use crate::ledger::{LedgerEvent, LedgerState};
use crate::order::OrderState;
use crate::person_key::{LogPoint, SignedEntry, MAX_ENTRIES_WHILE_SIGNING};
use crate::product::{ProductEvent, ProductState};
use crate::requirement::{QuestionContent, RequirementContent};
use crate::research::ResearchState;
use crate::revision::RevisionContent;
use crate::shop::{QuoteContent, DFM_CHECK};
use crate::tooling::{ToolingEnv, ToolingState};

/// Maximum byte length for free-form text metadata fields (part name, media type, material, etc.).
pub const MAX_FIELD_LEN: usize = 256;
/// Maximum number of artifact entries attached to a single revision.
pub const MAX_REVISION_ARTIFACTS: usize = 64;

/// Refuses text that is blank or longer than `max` bytes. A text rule is
/// checked when a command arrives, not on replay (see [`crate::rules`]).
pub(crate) fn check_text(what: &'static str, value: &str, max: usize) -> Result<()> {
    if !crate::rules::admitting() {
        return Ok(());
    }
    if value.trim().is_empty() {
        return Err(Error::invalid(what, "it is empty"));
    }
    if value.len() > max {
        return Err(Error::invalid(
            what,
            format!("exceeds maximum length of {max} bytes"),
        ));
    }
    Ok(())
}

/// Refuses text that is blank or longer than `MAX_FIELD_LEN` bytes.
pub(crate) fn nonblank(what: &'static str, value: &str) -> Result<()> {
    check_text(what, value, MAX_FIELD_LEN)
}

/// The longest statement, reason or finding a record may hold, in bytes.
pub(crate) const MAX_STATEMENT_LEN: usize = MAX_FIELD_LEN * 4;

/// A statement, reason or finding: not blank, at most `MAX_STATEMENT_LEN`.
pub(crate) fn statement(what: &'static str, value: &str) -> Result<()> {
    check_text(what, value, MAX_STATEMENT_LEN)
}

fn check_field_len(what: &'static str, value: &str) -> Result<()> {
    if crate::rules::over(value.len(), MAX_FIELD_LEN) {
        return Err(Error::invalid(
            what,
            format!("exceeds maximum length of {MAX_FIELD_LEN} bytes"),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    /// Revision identifiers, oldest first.
    pub revisions: Vec<Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInfo {
    pub size: u64,
    pub media_type: String,
    pub name: Option<String>,
}

/// The role of a revision's file that is the part itself.
pub const GEOMETRY_ROLE: &str = "geometry";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementRecord {
    pub content: RequirementContent,
    /// Who confirmed it. Until then it is a claim to check, not a fact.
    pub confirmed_by: Option<ActorId>,
    /// The feature it applies to: stated with it, or named when confirmed.
    pub feature: Option<String>,
}

/// A requirement that no longer applies, kept with who took it back and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WithdrawnRequirement {
    pub record: RequirementRecord,
    pub withdrawn_by: ActorId,
    pub withdrawn_at_ms: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub by: ActorId,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRecord {
    pub content: QuestionContent,
    pub answer: Option<Answer>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantState {
    pub parts: BTreeMap<PartId, Part>,
    pub artifacts: BTreeMap<Digest, ArtifactInfo>,
    pub revisions: BTreeMap<Digest, RevisionContent>,
    /// The requirements that apply now.
    pub requirements: BTreeMap<Digest, RequirementRecord>,
    /// Requirements taken back. They stop nothing and are checked by nothing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub withdrawn_requirements: BTreeMap<Digest, WithdrawnRequirement>,
    pub questions: BTreeMap<Digest, QuestionRecord>,
    pub evidence: BTreeMap<Digest, EvidenceContent>,
    /// Evidence identifiers in the order they were recorded.
    pub evidence_order: Vec<Digest>,
    /// Experiments and promoted practices of the R&D harness.
    #[serde(default)]
    pub research: ResearchState,
    #[serde(default, skip_serializing_if = "LedgerState::is_empty")]
    pub ledger: LedgerState,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub machine_profiles: BTreeMap<String, Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_book: Option<Digest>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub quotes: BTreeMap<Digest, QuoteContent>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub quote_submissions: BTreeMap<String, (Digest, crate::result::ToolResult)>,
    /// Products and their revisions.
    #[serde(default, skip_serializing_if = "ProductState::is_empty")]
    pub products: ProductState,
    /// Cutting tools: definitions, assemblies, measurements, loading and wear.
    #[serde(default, skip_serializing_if = "ToolingState::is_empty")]
    pub tooling: ToolingState,
    /// Machining jobs, their pipeline results and rechecks.
    #[serde(default, skip_serializing_if = "JobState::is_empty")]
    pub jobs: JobState,
    /// Customer orders, mandates, fulfillment milestones, shop queue and handoffs.
    #[serde(default, skip_serializing_if = "OrderState::is_empty")]
    pub orders: OrderState,
    /// Hub-backed gateway credentials (stored in the shop tenant; hashes only).
    #[serde(default, skip_serializing_if = "crate::auth::AuthState::is_empty")]
    pub auth: crate::auth::AuthState,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub design_proposals: BTreeMap<Digest, ProposalRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub design_requests: BTreeMap<Digest, DesignRequest>,
    /// The keys that sign named people's acts (decision 0004).
    #[serde(
        default,
        skip_serializing_if = "crate::person_key::PersonKeys::is_empty"
    )]
    pub person_keys: crate::person_key::PersonKeys,
    /// The newest entries' numbers and digests, for checking what a person
    /// had seen when they signed.
    #[serde(skip)]
    pub(crate) heads: VecDeque<LogPoint>,
    /// Number of events applied.
    pub seq: u64,
    /// The log entry of the newest requirement, confirmation, question or
    /// answer about each part. Worked out as the log is read, never stored:
    /// it tells a check made before a fact from one made after it, which
    /// times cannot, since a clock may be set back.
    #[serde(skip)]
    facts_at: BTreeMap<PartId, u64>,
    /// The log entry that last recorded each piece of evidence.
    #[serde(skip)]
    evidence_at: BTreeMap<Digest, u64>,
}

impl TenantState {
    /// A design experiment's arm that names a part or product revision must
    /// name one this tenant holds.
    fn check_design_arms(&self, record: &crate::research::ResearchEvent) -> Result<()> {
        let crate::research::ResearchEvent::ExperimentOpened { spec, .. } = record else {
            return Ok(());
        };
        if spec.subject != crate::research::Subject::Design {
            return Ok(());
        }
        for (arm, parameters) in &spec.arms {
            for (key, what) in [
                ("part_revision", "part revision"),
                ("product_revision", "product revision"),
            ] {
                let Some(text) = parameters.get(key) else {
                    continue;
                };
                let revision = Digest::parse(text).map_err(|_| {
                    Error::invalid("arm", format!("{arm}: {key} {text} is not a digest"))
                })?;
                let known = if key == "part_revision" {
                    self.revisions.contains_key(&revision)
                } else {
                    self.products.revisions.contains_key(&revision)
                };
                if !known {
                    return Err(Error::invalid(
                        "arm",
                        format!("{arm}: {what} {revision} is not in this tenant"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// What tool management may read beside its own records.
    pub fn tooling_env(&self) -> ToolingEnv<'_> {
        ToolingEnv {
            machine_profiles: &self.machine_profiles,
            artifacts: &self.artifacts,
            research: &self.research,
        }
    }

    /// What job records may read beside their own.
    pub fn job_env(&self) -> JobEnv<'_> {
        JobEnv {
            revisions: &self.revisions,
            artifacts: &self.artifacts,
            machine_profiles: &self.machine_profiles,
            basis: ApprovalBasis::default(),
        }
    }

    /// What an approval that `record` makes would rest on in this state.
    /// Empty for any other record, and for a result that is not recorded,
    /// which the record's own check refuses.
    fn approval_basis(&self, record: &JobEvent) -> Result<ApprovalBasis> {
        let JobEvent::JobApproved { result, .. } = record else {
            return Ok(ApprovalBasis::default());
        };
        self.jobs
            .results
            .get(result)
            .map_or(Ok(ApprovalBasis::default()), |found| {
                ApprovalBasis::of(self, &found.content)
            })
    }

    /// The state the events leave, read back from the log: held to the
    /// rules of replay, not those of a new command (see [`crate::rules`]).
    pub fn replay(events: &[Event]) -> Result<Self> {
        let mut state = Self::default();
        state.person_keys.defer();
        for event in events {
            state.apply(event)?;
        }
        state.person_keys.check_pending()?;
        state.person_keys.check_whole()?;
        Ok(state)
    }

    /// Checks admission size limits for new commands. Kept separate from
    /// [`Self::check`] so historical events recorded before these limits exist
    /// still replay cleanly.
    pub fn check_limits(kind: &EventKind) -> Result<()> {
        match kind {
            EventKind::PartCreated { name, .. } => {
                check_field_len("part name", name)?;
            }
            EventKind::ArtifactAdded {
                media_type, name, ..
            } => {
                check_field_len("media type", media_type)?;
                if let Some(name) = name {
                    check_field_len("artifact name", name)?;
                }
            }
            EventKind::RevisionCreated { content, .. } => {
                if content.artifacts.len() > MAX_REVISION_ARTIFACTS {
                    return Err(Error::invalid(
                        "revision",
                        format!("names more than {MAX_REVISION_ARTIFACTS} artifacts"),
                    ));
                }
                for role in content.artifacts.keys().chain(content.units.keys()) {
                    check_field_len("artifact role", role)?;
                }
                if let Some(material) = &content.material {
                    check_field_len("material", material)?;
                }
            }
            EventKind::MachineProfileDeclared { name, .. } => {
                check_field_len("machine profile name", name)?;
            }
            EventKind::QuoteRecorded { content, .. } => {
                check_field_len("machine profile name", &content.profile_name)?;
            }
            EventKind::QuoteSubmissionRecorded { key, .. } => {
                crate::order::validate_idempotency_key(key)?;
            }
            EventKind::RequirementAdded { .. }
            | EventKind::DesignProposed { .. }
            | EventKind::DesignAdopted { .. }
            | EventKind::DesignDeclined { .. }
            | EventKind::DesignRequestCreated { .. }
            | EventKind::DesignRequestClosed { .. }
            | EventKind::RequirementConfirmed { .. }
            | EventKind::QuestionRaised { .. }
            | EventKind::QuestionAnswered { .. }
            | EventKind::EvidenceRecorded { .. }
            | EventKind::Ledger { .. }
            | EventKind::PriceBookDeclared { .. } => {}
            EventKind::RequirementWithdrawn { reason, .. } => {
                statement("withdrawal reason", reason)?;
            }
            EventKind::Research { record } => ResearchState::check_limits(record)?,
            EventKind::Product { record } => ProductState::check_limits(record)?,
            EventKind::Tooling { record } => ToolingState::check_limits(record)?,
            EventKind::Job { record } => JobState::check_limits(record)?,
            EventKind::Order { record } => OrderState::check_limits(record)?,
            EventKind::PersonKey { .. } => {}
            EventKind::Auth { record } => match record {
                crate::auth::AuthEvent::TokenIssued { client_name, .. } => {
                    crate::auth::validate_client_name(client_name.as_deref())?;
                }
                crate::auth::AuthEvent::TokenRevoked { reason, .. } => {
                    statement("revocation reason", reason)?;
                }
            },
        }
        Ok(())
    }

    /// Checks that `kind` is allowed in this state. Used before an event is
    /// written and again when it is replayed. On replay, size and text limits
    /// are not checked again (see [`crate::rules`]); everything else is.
    pub fn check(&self, kind: &EventKind) -> Result<()> {
        match kind {
            EventKind::PartCreated { part, name } => {
                if name.trim().is_empty() {
                    return Err(Error::invalid("part name", "it is empty"));
                }
                if self.parts.contains_key(part) {
                    return Err(Error::invalid(
                        "part id",
                        format!("part {part} already exists"),
                    ));
                }
            }
            EventKind::ArtifactAdded {
                artifact,
                media_type,
                ..
            } => {
                if media_type.trim().is_empty() {
                    return Err(Error::invalid("media type", "it is empty"));
                }
                if self.artifacts.contains_key(artifact) {
                    return Err(Error::invalid(
                        "artifact",
                        format!("artifact {artifact} is already recorded"),
                    ));
                }
            }
            EventKind::RevisionCreated { revision, content } => {
                self.check_revision(revision, content)?;
            }
            EventKind::DesignProposed { proposal, content } => {
                statement("proposal rationale", &content.rationale)?;
                crate::design::check_output_name(&content.output)?;
                self.check_revision(proposal, &content.revision)?;
                self.check_proposal_base(&content.revision)?;
                if let Some(request_id) = &content.request_id {
                    self.check_request_base(
                        request_id,
                        &content.revision.part,
                        content.revision.parent.as_ref(),
                    )?;
                }
                if let Some(base) = content
                    .revision
                    .parent
                    .as_ref()
                    .and_then(|id| self.revisions.get(id))
                {
                    if content.revision.material != base.material
                        || content.revision.quantity != base.quantity
                    {
                        return Err(Error::invalid(
                            "design proposal",
                            "material and quantity must match its base",
                        ));
                    }
                }
                for role in ["geometry", "design_source", "design_verification"] {
                    if !content.revision.artifacts.contains_key(role) {
                        return Err(Error::invalid("proposal", format!("missing {role}")));
                    }
                }
            }
            EventKind::DesignAdopted { proposal } => {
                let record = self.pending_proposal(proposal)?;
                self.check_proposal_base(&record.content.revision)?;
            }
            EventKind::DesignDeclined { proposal, reason } => {
                self.pending_proposal(proposal)?;
                if let Some(reason) = reason {
                    statement("decline reason", reason)?;
                }
            }
            EventKind::DesignRequestCreated {
                request_id,
                tenant,
                content,
            } => {
                if *request_id != crate::canonical::digest(&(tenant, self.seq + 1))? {
                    return Err(Error::invalid(
                        "design request id",
                        "does not match its event",
                    ));
                }
                statement("design request goal", &content.goal)?;
                let part = self
                    .parts
                    .get(&content.part)
                    .ok_or_else(|| Error::not_found("part", &content.part))?;
                if !part.revisions.contains(&content.revision) {
                    return Err(Error::invalid(
                        "design request revision",
                        format!(
                            "{} is not a saved revision of part {}",
                            content.revision, content.part
                        ),
                    ));
                }
                if let Some(target) = &content.target {
                    if let Some(id) = &target.entity_id {
                        nonblank("design target entity id", id)?;
                    }
                    if let Some(label) = &target.label {
                        nonblank("design target label", label)?;
                    }
                }
            }
            EventKind::DesignRequestClosed {
                request_id,
                status,
                note,
                proposal,
            } => {
                let request = self.open_design_request(request_id)?;
                if let Some(note) = note {
                    statement("design request resolution note", note)?;
                }
                if let Some(proposal) = proposal {
                    let record = self
                        .design_proposals
                        .get(proposal)
                        .ok_or_else(|| Error::not_found("design proposal", proposal))?;
                    self.check_request_base(
                        request_id,
                        &record.content.revision.part,
                        record.content.revision.parent.as_ref(),
                    )?;
                    if !matches!(
                        (status, &record.decision),
                        (
                            DesignRequestDecision::Resolved,
                            Some((ProposalDecision::Adopted, _, _))
                        ) | (
                            DesignRequestDecision::Dismissed,
                            Some((ProposalDecision::Declined { .. }, _, _))
                        )
                    ) {
                        return Err(Error::invalid(
                            "design request decision",
                            format!("proposal {proposal} must be adopted to resolve or declined to dismiss request {}", request.id),
                        ));
                    }
                }
            }
            EventKind::RequirementAdded {
                requirement,
                content,
            } => {
                if &content.id()? != requirement {
                    return Err(Error::invalid(
                        "requirement",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.requirements.contains_key(requirement) {
                    return Err(Error::invalid(
                        "requirement",
                        format!("an identical requirement {requirement} already exists"),
                    ));
                }
                content.validate()?;
                self.check_part_and_source(&content.part, content.source.artifact())?;
            }
            EventKind::RequirementWithdrawn { requirement, .. } => {
                if !self.requirements.contains_key(requirement) {
                    return Err(Error::not_found("requirement", requirement));
                }
            }
            EventKind::RequirementConfirmed {
                requirement,
                feature,
            } => {
                let record = self
                    .requirements
                    .get(requirement)
                    .ok_or_else(|| Error::not_found("requirement", requirement))?;
                if record.confirmed_by.is_some() && (record.feature.is_some() || feature.is_none())
                {
                    return Err(Error::invalid(
                        "requirement",
                        format!("{requirement} is already confirmed"),
                    ));
                }
                if let Some(feature) = feature {
                    if record
                        .feature
                        .as_ref()
                        .is_some_and(|stated| stated != feature)
                    {
                        return Err(Error::invalid(
                            "feature",
                            format!(
                                "the requirement already names feature {}",
                                record.feature.as_deref().unwrap_or_default()
                            ),
                        ));
                    }
                    if !self.part_has_feature(&record.content.part, feature) {
                        return Err(Error::invalid(
                            "feature",
                            format!(
                                "no geometry inspection of part {} found feature {feature}",
                                record.content.part
                            ),
                        ));
                    }
                }
            }
            EventKind::QuestionRaised { question, content } => {
                if &content.id()? != question {
                    return Err(Error::invalid(
                        "question",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.questions.contains_key(question) {
                    return Err(Error::invalid(
                        "question",
                        format!("an identical question {question} already exists"),
                    ));
                }
                content.validate()?;
                self.check_part_and_source(&content.part, content.source.artifact())?;
            }
            EventKind::QuestionAnswered { question, answer } => {
                let record = self
                    .questions
                    .get(question)
                    .ok_or_else(|| Error::not_found("question", question))?;
                if record.answer.is_some() {
                    return Err(Error::invalid(
                        "question",
                        format!("{question} is already answered"),
                    ));
                }
                if answer.trim().is_empty() {
                    return Err(Error::invalid("answer", "it is empty"));
                }
            }
            EventKind::EvidenceRecorded { evidence, content } => {
                if &content.id()? != evidence {
                    return Err(Error::invalid(
                        "evidence",
                        "its identifier is not the hash of its contents",
                    ));
                }
                // Recording identical evidence again is allowed: it makes that
                // result the latest one again.
                content.validate()?;
                if !self.revisions.contains_key(&content.revision) {
                    return Err(Error::not_found("revision", &content.revision));
                }
                for artifact in content.inputs.iter().chain([&content.report]) {
                    if !self.artifacts.contains_key(artifact) {
                        return Err(Error::not_found("artifact", artifact));
                    }
                }
            }
            EventKind::Research { record } => {
                self.check_design_arms(record)?;
                self.research.check(record, &self.artifacts)?;
            }
            EventKind::Ledger { record } => self.ledger.check(record, &self.artifacts)?,
            EventKind::MachineProfileDeclared { name, profile } => {
                if name.trim().is_empty() || self.machine_profiles.get(name) == Some(profile) {
                    return Err(Error::invalid(
                        "machine profile",
                        "empty name or already current",
                    ));
                }
                if !self.artifacts.contains_key(profile) {
                    return Err(Error::not_found("machine profile artifact", profile));
                }
            }
            EventKind::PriceBookDeclared { price_book } => {
                if self.price_book.as_ref() == Some(price_book) {
                    return Err(Error::invalid("price book", "already current"));
                }
                if !self.artifacts.contains_key(price_book) {
                    return Err(Error::not_found("price book artifact", price_book));
                }
            }
            EventKind::QuoteRecorded { quote, content } => {
                if &content.id()? != quote || self.quotes.contains_key(quote) {
                    return Err(Error::invalid(
                        "quote",
                        "incorrect hash or already recorded",
                    ));
                }
                let dfm = self
                    .evidence
                    .get(&content.dfm_evidence)
                    .ok_or_else(|| Error::not_found("DFM evidence", &content.dfm_evidence))?;
                if dfm.check != DFM_CHECK || !dfm.passed || dfm.revision != content.revision {
                    return Err(Error::invalid(
                        "quote",
                        "DFM evidence did not pass for this revision",
                    ));
                }
            }
            EventKind::QuoteSubmissionRecorded {
                key, quote, result, ..
            } => {
                if self.quote_submissions.contains_key(key) {
                    return Err(Error::invalid("idempotency_key", "already recorded"));
                }
                if !self.quotes.contains_key(quote)
                    || !result.ok
                    || result
                        .metadata
                        .get("quote")
                        .and_then(serde_json::Value::as_str)
                        != Some(quote.as_str())
                {
                    return Err(Error::invalid(
                        "quote submission",
                        "does not identify a recorded quote",
                    ));
                }
            }
            EventKind::Product { record } => self.products.check(record, self)?,
            EventKind::Tooling { record } => self.tooling.check(record, &self.tooling_env())?,
            EventKind::Job { record } => self.jobs.check(record, &self.job_env())?,
            EventKind::Order { record } => self.orders.check(record, &self.quotes)?,
            EventKind::Auth { record } => self.auth.check(record)?,
            EventKind::PersonKey { record } => self.person_keys.check(record)?,
        }
        Ok(())
    }

    fn check_part_and_source(&self, part: &PartId, artifact: Option<&Digest>) -> Result<()> {
        if !self.parts.contains_key(part) {
            return Err(Error::not_found("part", part));
        }
        if let Some(artifact) = artifact {
            if !self.artifacts.contains_key(artifact) {
                return Err(Error::not_found("artifact", artifact));
            }
        }
        Ok(())
    }

    /// Whether any geometry inspection of a revision of `part` found `feature`.
    pub fn part_has_feature(&self, part: &PartId, feature: &str) -> bool {
        self.evidence.values().any(|evidence| {
            evidence.features.iter().any(|found| found == feature)
                && self
                    .revisions
                    .get(&evidence.revision)
                    .is_some_and(|revision| &revision.part == part)
        })
    }

    /// The most recent evidence that matches `keep`.
    pub fn latest_evidence(
        &self,
        keep: impl Fn(&EvidenceContent) -> bool,
    ) -> Option<&EvidenceContent> {
        self.evidence_order
            .iter()
            .rev()
            .filter_map(|id| self.evidence.get(id))
            .find(|content| keep(content))
    }

    /// Whether a newer revision of `revision`'s part is recorded. The hub
    /// quotes only a part's latest revision.
    /// What a job for a superseded revision cannot do, in words; nothing for
    /// the part's latest revision.
    pub(crate) fn superseded_text(&self, revision: &Digest) -> Option<String> {
        let part = &self.revisions.get(revision)?.part;
        let revisions = &self.parts.get(part)?.revisions;
        let number = revisions.iter().position(|found| found == revision)? + 1;
        self.is_superseded(revision).then(|| {
            format!(
                "Revision {number} of {} of part {part} is not the latest, so a job for it can run but cannot be released. Make the job for the latest revision.",
                revisions.len()
            )
        })
    }

    pub fn is_superseded(&self, revision: &Digest) -> bool {
        self.revisions.get(revision).is_some_and(|content| {
            self.parts
                .get(&content.part)
                .and_then(|part| part.revisions.last())
                .is_some_and(|latest| latest != revision)
        })
    }

    pub fn latest_check(&self, revision: &Digest, check: &str) -> Option<&EvidenceContent> {
        self.latest_check_with_id(revision, check)
            .map(|(_, content)| content)
    }

    /// The latest evidence of `check` on `revision`, with its identifier.
    pub fn latest_check_with_id(
        &self,
        revision: &Digest,
        check: &str,
    ) -> Option<(&Digest, &EvidenceContent)> {
        self.evidence_order
            .iter()
            .rev()
            .filter_map(|id| self.evidence.get_key_value(id))
            .find(|(_, e)| &e.revision == revision && e.check == check)
    }

    /// Whether `evidence` was last recorded before the newest requirement,
    /// confirmation, question or answer about `part`.
    pub(crate) fn older_than_the_facts(&self, evidence: &Digest, part: &PartId) -> bool {
        self.evidence_at.get(evidence) < self.facts_at.get(part)
    }

    /// The geometry inspection that counts for a revision, with its
    /// identifier: the latest of its file in the role [`GEOMETRY_ROLE`].
    /// An inspection of another file of the revision says nothing about the
    /// part. A cross-check that failed stands until a cross-check passes, so
    /// measuring by one method again does not undo a disagreement.
    pub fn counted_inspection(&self, revision: &Digest) -> Option<(&Digest, &EvidenceContent)> {
        let geometry = self.revisions.get(revision)?.artifacts.get(GEOMETRY_ROLE)?;
        let mut latest = None;
        for (id, found) in self
            .evidence_order
            .iter()
            .rev()
            .filter_map(|id| self.evidence.get_key_value(id))
            .filter(|(_, e)| &e.revision == revision && e.check == crate::hub::INSPECT_CHECK)
        {
            // The files an inspection read are its inputs: the one measured,
            // then the one it was compared with.
            if latest.is_none() && found.inputs.first() == Some(geometry) {
                latest = Some((id, found));
            }
            if found.inputs.len() > 1 && found.inputs.contains(geometry) {
                if !found.passed {
                    return Some((id, found));
                }
                break;
            }
        }
        latest
    }

    /// The geometry inspection that counts for a revision, or why there is
    /// none that passed and what settles it.
    pub fn passed_inspection(
        &self,
        revision: &Digest,
    ) -> std::result::Result<&EvidenceContent, String> {
        match self.counted_inspection(revision) {
            Some((_, found)) if found.passed => Ok(found),
            Some((id, found)) if found.inputs.len() > 1 => Err(format!(
                "two files of {revision} disagree about the part (cross-check {id}), and inspecting one of them again does not settle it; record a revision with the right files and units, or cross-check it against another file"
            )),
            Some((id, _)) => Err(format!(
                "the geometry inspection of {revision} did not pass ({id}); read its findings, then record a revision with a corrected file"
            )),
            None => Err(format!(
                "{revision} has no geometry inspection of its file in the role {GEOMETRY_ROLE}; run inspect_geometry on that role first"
            )),
        }
    }

    /// The inspection to show for a revision: the one that counts or, when
    /// its part file was never inspected, the latest of any of its files.
    pub fn shown_inspection(&self, revision: &Digest) -> Option<(&Digest, &EvidenceContent)> {
        self.counted_inspection(revision)
            .or_else(|| self.latest_check_with_id(revision, crate::hub::INSPECT_CHECK))
    }

    /// Requirements of a part, in identifier order.
    pub fn requirements_of<'a>(
        &'a self,
        part: &'a PartId,
    ) -> impl Iterator<Item = (&'a Digest, &'a RequirementRecord)> + 'a {
        self.requirements
            .iter()
            .filter(move |(_, record)| &record.content.part == part)
    }

    /// The digest of what applies to a part beside its revision: each
    /// requirement, whether it is confirmed and for which feature, and each
    /// question with its answer. A quote holds it, so a change voids the quote.
    pub fn requirements_digest(&self, part: &PartId) -> Result<Digest> {
        let requirements: Vec<_> = self
            .requirements_of(part)
            .map(|(id, record)| {
                serde_json::json!({
                    "requirement": id,
                    "confirmed": record.confirmed_by.is_some(),
                    "feature": record.feature,
                })
            })
            .collect();
        let questions: Vec<_> = self
            .questions
            .iter()
            .filter(|(_, record)| &record.content.part == part)
            .map(|(id, record)| {
                serde_json::json!({
                    "question": id,
                    "answer": record.answer.as_ref().map(|answer| &answer.text),
                })
            })
            .collect();
        crate::canonical::digest(&serde_json::json!({
            "requirements": requirements,
            "questions": questions,
        }))
    }

    /// Questions about a part that nobody has answered yet.
    pub fn open_questions<'a>(
        &'a self,
        part: &'a PartId,
    ) -> impl Iterator<Item = (&'a Digest, &'a QuestionRecord)> + 'a {
        self.questions
            .iter()
            .filter(move |(_, record)| &record.content.part == part && record.answer.is_none())
    }

    fn check_revision(&self, revision: &Digest, content: &RevisionContent) -> Result<()> {
        if &content.id()? != revision {
            return Err(Error::invalid(
                "revision",
                "its identifier is not the hash of its contents",
            ));
        }
        let part = self
            .parts
            .get(&content.part)
            .ok_or_else(|| Error::not_found("part", &content.part))?;
        if self.revisions.contains_key(revision) {
            return Err(Error::invalid(
                "revision",
                format!("an identical revision {revision} already exists"),
            ));
        }
        if content.artifacts.is_empty() {
            return Err(Error::invalid("revision", "it names no artifacts"));
        }
        for role in content.units.keys() {
            if !content.artifacts.contains_key(role) {
                return Err(Error::invalid(
                    "revision",
                    format!("a unit is given for role {role}, which names no artifact"),
                ));
            }
        }
        for (role, artifact) in &content.artifacts {
            if role.trim().is_empty() {
                return Err(Error::invalid("revision", "an artifact role is empty"));
            }
            if !self.artifacts.contains_key(artifact) {
                return Err(Error::not_found("artifact", artifact));
            }
        }
        if content.quantity == Some(0) {
            return Err(Error::invalid("quantity", "it is zero"));
        }
        if let Some(material) = &content.material {
            if material.trim().is_empty() {
                return Err(Error::invalid("material", "it is empty"));
            }
        }
        match (&content.parent, part.revisions.is_empty()) {
            (None, true) => Ok(()),
            (None, false) => Err(Error::invalid(
                "revision",
                "the part already has revisions, so a parent revision must be named",
            )),
            (Some(parent), _) if part.revisions.contains(parent) => Ok(()),
            (Some(parent), _) => Err(Error::invalid(
                "parent revision",
                format!("{parent} is not a revision of part {}", content.part),
            )),
        }
    }

    pub(crate) fn pending_proposal(&self, proposal: &Digest) -> Result<&ProposalRecord> {
        let record = self
            .design_proposals
            .get(proposal)
            .ok_or_else(|| Error::not_found("design proposal", proposal))?;
        if record.decision.is_some() {
            return Err(Error::invalid(
                "design proposal",
                format!("{proposal} is already decided"),
            ));
        }
        Ok(record)
    }

    fn check_proposal_base(&self, content: &RevisionContent) -> Result<()> {
        let current = self
            .parts
            .get(&content.part)
            .and_then(|part| part.revisions.last());
        if current.is_none() || current != content.parent.as_ref() {
            return Err(Error::invalid(
                "design proposal",
                "its base is not the current part revision",
            ));
        }
        Ok(())
    }

    fn open_design_request(&self, id: &Digest) -> Result<&DesignRequest> {
        let request = self
            .design_requests
            .get(id)
            .ok_or_else(|| Error::not_found("design request", id))?;
        if request.status != DesignRequestStatus::Open {
            return Err(Error::invalid(
                "design request",
                format!("{id} is already closed"),
            ));
        }
        Ok(request)
    }

    pub(crate) fn check_request_base(
        &self,
        request_id: &Digest,
        part: &PartId,
        revision: Option<&Digest>,
    ) -> Result<()> {
        let request = self.open_design_request(request_id)?;
        if &request.content.part != part || revision != Some(&request.content.revision) {
            return Err(Error::invalid(
                "design request",
                format!("{request_id} is pinned to a different part or revision"),
            ));
        }
        Ok(())
    }

    /// Applies an event read back from the log, under the rules of replay.
    pub fn apply(&mut self, event: &Event) -> Result<()> {
        let body = &event.body;
        if let EventKind::DesignRequestCreated { tenant, .. } = &body.kind {
            if tenant != &body.tenant {
                return Err(Error::invalid(
                    "design request tenant",
                    "does not match its event",
                ));
            }
        }
        let admitted = self.person_keys.admit(
            SignedEntry {
                tenant: &body.tenant,
                actor: &body.actor,
                run: body.run.as_ref(),
                at_ms: body.at_ms,
                seq: body.seq,
                kind: &body.kind,
                content: event.content.as_ref(),
                signed: body.signed.as_ref(),
            },
            &self.products.sourcing,
            &self.heads,
        );
        admitted.map_err(|error| Error::DamagedLog {
            seq: body.seq,
            reason: error.to_string(),
        })?;
        crate::rules::under(crate::rules::Rules::Replay, || {
            self.apply_entry(
                &body.kind,
                &body.actor,
                body.at_ms,
                body.run.as_ref(),
                body.seq,
            )
        })?;
        self.record_event(event);
        Ok(())
    }

    /// Keeps what only the written entry says: its number and digest.
    pub(crate) fn record_event(&mut self, event: &Event) {
        self.record_submission_event(event);
        if self.heads.len() >= MAX_ENTRIES_WHILE_SIGNING {
            self.heads.pop_front();
        }
        self.heads.push_back(LogPoint {
            seq: event.body.seq,
            digest: event.digest.clone(),
        });
    }

    fn record_submission_event(&mut self, event: &Event) {
        if let EventKind::QuoteSubmissionRecorded { key, .. } = &event.body.kind {
            if let Some((_, result)) = self.quote_submissions.get_mut(key) {
                result
                    .metadata
                    .insert("event_seq".to_owned(), event.body.seq.into());
                result
                    .metadata
                    .insert("event_digest".to_owned(), event.digest.as_str().into());
            }
        }
    }

    pub(crate) fn apply_entry(
        &mut self,
        kind: &EventKind,
        actor: &ActorId,
        at_ms: u64,
        run: Option<&RunLink>,
        seq: u64,
    ) -> Result<()> {
        if let EventKind::Product { record } = kind {
            // Who signed it decides what an agent may do: design autonomy.
            self.products.check_actor(record, actor, self)?;
        }
        if let EventKind::PersonKey { record } = kind {
            self.person_keys
                .check_actor(record, actor, &self.products.sourcing)?;
        }
        if let EventKind::Product {
            record:
                ProductEvent::Sourcing {
                    record: crate::sourcing::SourcingEvent::PolicyDeclared { content },
                },
        } = kind
        {
            // A policy whose approvers have no key among them could never be
            // changed again, nor anything approved under it.
            let signs = |approver: &ActorId| !self.person_keys.of(approver).is_empty();
            if self.person_keys.signing() && !content.approvers.iter().any(signs) {
                return Err(Error::invalid(
                    "approvers",
                    "name nobody who has a signing key, so nobody could approve anything or register one; keep an approver who has a key",
                ));
            }
        }
        if matches!(kind, EventKind::DesignAdopted { .. }) {
            self.products
                .sourcing
                .require_approver(actor, "adopt a design proposal")?;
        }
        if let EventKind::Job { record } = kind {
            // Accept, approve and qualify are a named person's acts.
            self.jobs.check_actor(
                record,
                actor,
                &self.products.sourcing,
                &self.approval_basis(record)?,
            )?;
        }
        self.check(kind)?;
        if let EventKind::Product { record } = kind {
            // Checks that need the event's own time (study wall time, gate pass time).
            self.products.check_at(record, at_ms)?;
        }
        if let EventKind::Ledger {
            record: LedgerEvent::ArtifactReferenced { .. },
        } = kind
        {
            let link =
                run.ok_or_else(|| Error::invalid("run link", "artifact reference needs a link"))?;
            self.ledger.check_link(link, "add_artifact")?;
        }
        if let Some(link) = run {
            if let EventKind::Ledger {
                record: LedgerEvent::ApprovalDecided { run, .. },
            } = kind
            {
                self.ledger.check_approval_link(run, link)?;
            }
            self.ledger.observe(link, seq, kind)?;
        }
        self.apply_kind_with_context(kind, actor, at_ms, run, seq)?;
        self.seq = seq;
        Ok(())
    }

    /// Applies an event that has already passed [`TenantState::check`].
    pub fn apply_kind(&mut self, kind: &EventKind, actor: &ActorId, at_ms: u64) -> Result<()> {
        let next = self.seq.saturating_add(1);
        self.apply_kind_with_context(kind, actor, at_ms, None, next)?;
        self.seq = next;
        Ok(())
    }

    fn apply_kind_with_context(
        &mut self,
        kind: &EventKind,
        actor: &ActorId,
        at_ms: u64,
        run: Option<&RunLink>,
        seq: u64,
    ) -> Result<()> {
        match kind {
            EventKind::PartCreated { part, name } => {
                self.parts.insert(
                    part.clone(),
                    Part {
                        name: name.clone(),
                        revisions: Vec::new(),
                    },
                );
            }
            EventKind::ArtifactAdded {
                artifact,
                size,
                media_type,
                name,
            } => {
                self.artifacts.insert(
                    artifact.clone(),
                    ArtifactInfo {
                        size: *size,
                        media_type: media_type.clone(),
                        name: name.clone(),
                    },
                );
            }
            EventKind::RevisionCreated { revision, content } => {
                if let Some(part) = self.parts.get_mut(&content.part) {
                    part.revisions.push(revision.clone());
                }
                self.revisions.insert(revision.clone(), content.clone());
            }
            EventKind::DesignProposed { proposal, content } => {
                self.revisions
                    .insert(proposal.clone(), content.revision.clone());
                self.design_proposals.insert(
                    proposal.clone(),
                    ProposalRecord {
                        content: content.clone(),
                        proposed_by: actor.clone(),
                        proposed_at_ms: at_ms,
                        decision: None,
                    },
                );
            }
            EventKind::DesignAdopted { proposal } => {
                if let Some(record) = self.design_proposals.get_mut(proposal) {
                    if let Some(part) = self.parts.get_mut(&record.content.revision.part) {
                        part.revisions.push(proposal.clone());
                    }
                    record.decision = Some((ProposalDecision::Adopted, actor.clone(), at_ms));
                }
            }
            EventKind::DesignDeclined { proposal, reason } => {
                if let Some(record) = self.design_proposals.get_mut(proposal) {
                    record.decision = Some((
                        ProposalDecision::Declined {
                            reason: reason.clone(),
                        },
                        actor.clone(),
                        at_ms,
                    ));
                }
            }
            EventKind::DesignRequestCreated {
                request_id,
                tenant,
                content,
            } => {
                self.design_requests.insert(
                    request_id.clone(),
                    DesignRequest {
                        id: request_id.clone(),
                        tenant: tenant.clone(),
                        content: *content.clone(),
                        author: actor.clone(),
                        created_at_ms: at_ms,
                        status: DesignRequestStatus::Open,
                        resolution_note: None,
                        resolved_by_proposal: None,
                        closed_by: None,
                        closed_at_ms: None,
                    },
                );
            }
            EventKind::DesignRequestClosed {
                request_id,
                status,
                note,
                proposal,
            } => {
                if let Some(request) = self.design_requests.get_mut(request_id) {
                    request.status = (*status).into();
                    request.resolution_note = note.clone();
                    request.resolved_by_proposal = proposal.clone();
                    request.closed_by = Some(actor.clone());
                    request.closed_at_ms = Some(at_ms);
                }
            }
            EventKind::RequirementAdded {
                requirement,
                content,
            } => {
                self.facts_at.insert(content.part.clone(), seq);
                self.requirements.insert(
                    requirement.clone(),
                    RequirementRecord {
                        content: content.clone(),
                        confirmed_by: None,
                        feature: content.feature.clone(),
                    },
                );
            }
            EventKind::RequirementWithdrawn {
                requirement,
                reason,
            } => {
                if let Some(record) = self.requirements.remove(requirement) {
                    self.withdrawn_requirements.insert(
                        requirement.clone(),
                        WithdrawnRequirement {
                            record,
                            withdrawn_by: actor.clone(),
                            withdrawn_at_ms: at_ms,
                            reason: reason.clone(),
                        },
                    );
                }
            }
            EventKind::RequirementConfirmed {
                requirement,
                feature,
            } => {
                if let Some(record) = self.requirements.get_mut(requirement) {
                    self.facts_at.insert(record.content.part.clone(), seq);
                    record.confirmed_by = Some(actor.clone());
                    if feature.is_some() {
                        record.feature.clone_from(feature);
                    }
                }
            }
            EventKind::QuestionRaised { question, content } => {
                self.facts_at.insert(content.part.clone(), seq);
                self.questions.insert(
                    question.clone(),
                    QuestionRecord {
                        content: content.clone(),
                        answer: None,
                    },
                );
            }
            EventKind::QuestionAnswered { question, answer } => {
                if let Some(record) = self.questions.get_mut(question) {
                    self.facts_at.insert(record.content.part.clone(), seq);
                    record.answer = Some(Answer {
                        by: actor.clone(),
                        text: answer.clone(),
                    });
                }
            }
            EventKind::EvidenceRecorded { evidence, content } => {
                let existed = self
                    .evidence
                    .insert(evidence.clone(), content.clone())
                    .is_some();
                if existed {
                    // A repeat is nearly always of something recent.
                    if let Some(at) = self.evidence_order.iter().rposition(|id| id == evidence) {
                        self.evidence_order.remove(at);
                    }
                }
                self.evidence_order.push(evidence.clone());
                self.evidence_at.insert(evidence.clone(), seq);
            }
            EventKind::Research { record } => self.research.apply(record, actor, at_ms)?,
            EventKind::Ledger { record } => self.ledger.apply(record, actor, run, seq)?,
            EventKind::MachineProfileDeclared { name, profile } => {
                self.machine_profiles.insert(name.clone(), profile.clone());
            }
            EventKind::PriceBookDeclared { price_book } => {
                self.price_book = Some(price_book.clone());
            }
            EventKind::QuoteRecorded { quote, content } => {
                self.quotes.insert(quote.clone(), content.as_ref().clone());
            }
            EventKind::QuoteSubmissionRecorded {
                key,
                request,
                result,
                ..
            } => {
                self.quote_submissions
                    .insert(key.clone(), (request.clone(), result.as_ref().clone()));
            }
            EventKind::Product { record } => self.products.apply(record, actor, at_ms),
            EventKind::Tooling { record } => self.tooling.apply(record, actor, at_ms)?,
            EventKind::Job { record } => {
                let basis = self.approval_basis(record)?;
                let env = JobEnv {
                    basis,
                    revisions: &self.revisions,
                    artifacts: &self.artifacts,
                    machine_profiles: &self.machine_profiles,
                };
                self.jobs.apply(record, &env, actor, at_ms)?;
            }
            EventKind::Order { record } => self.orders.apply(record, actor, at_ms, seq)?,
            EventKind::Auth { record } => self.auth.apply(record, actor, at_ms)?,
            EventKind::PersonKey { record } => {
                self.person_keys.apply(record, seq);
                self.products.sourcing.signing = self.person_keys.signing();
                self.products.sourcing.keyed = self.person_keys.current.keys().cloned().collect();
            }
        }
        Ok(())
    }
}
