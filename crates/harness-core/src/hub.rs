//! The hub is the only way to change anything.
//!
//! A command is checked against the tenant's current state, written to the
//! event log, and only then applied. A refused command writes nothing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::artifact::{ArtifactStore, FsArtifactStore};
use crate::assembly::{AssemblyCommand, AssemblyWorker};
use crate::auth::AuthCommand;
use crate::autonomy::AutonomyCommand;
use crate::build::BuildCommand;
use crate::canonical;
use crate::design::{DesignCommand, DesignWorker};
use crate::error::{Error, Result};
use crate::event::{EventKind, FsEventLog, LogLimits, LogPosition, RunLink, TailRead, TenantLock};
use crate::evidence::EvidenceContent;
use crate::gate::GateCommand;
use crate::geometry::{GeometryInput, GeometryReport, GeometryWorker};
use crate::ids::{ActorId, Digest, PartId, TenantId};
use crate::intake::{self, Proposal};
use crate::job::editor::StoredVersion;
use crate::job::{CamEngine, JobCommand};
use crate::ledger::{LedgerCommand, LedgerEvent, RunMeasureEvents};
use crate::lots::UnitCommand;
use crate::order::OrderCommand;
use crate::person_key::{ActSignature, SignedEntry};
use crate::product::{ProductCommand, ProductEvent};
use crate::requirement::{Measure, QuestionContent, RequirementContent, RequirementKind, Source};
use crate::research::ResearchCommand;
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::shop::{MachineProfile, PriceBook, ServiceTier};
use crate::sourcing::{Env, SourcingCommand};
use crate::state::{TenantState, MAX_STATEMENT_LEN};
use crate::study::StudyCommand;
use crate::tooling::ToolingCommand;
use crate::units::LengthUnit;
use crate::verification::VerificationCommand;

use person_keys::{Given, Try};
pub use person_keys::{KeySignature, PersonSigner, SigningRequest};

mod assembly_commands;
mod auth_commands;
mod design_commands;
mod design_proposals;
mod design_requests;
mod job_commands;
mod job_editor;
mod job_export;
mod job_record_commands;
mod job_setup;
mod order_commands;
mod person_keys;
mod shop_commands;
mod shop_index;
mod trial_tokens;

/// The media type the hub stores STEP geometry under.
const STEP_MEDIA_TYPE: &str = "model/step";

/// The most bytes of listed items one hub-written finding holds.
const MAX_FINDING_BYTES: usize = MAX_STATEMENT_LEN;

/// Joins `items` with `separator`, keeping the text within
/// `MAX_FINDING_BYTES`. When items are left out it is cut on a character
/// boundary and ends with how many more there were, as `and N more {what}`.
fn bounded_list(items: &[String], separator: &str, what: &str) -> String {
    let mut text = String::new();
    for (index, item) in items.iter().enumerate() {
        let gap = if index == 0 { "" } else { separator };
        if text.len() + gap.len() + item.len() > MAX_FINDING_BYTES {
            let mut shown = index;
            if index == 0 {
                let mut end = MAX_FINDING_BYTES;
                while !item.is_char_boundary(end) {
                    end -= 1;
                }
                text.push_str(item.get(..end).unwrap_or_default());
                text.push('…');
                shown = 1;
            }
            let more = items.len() - shown;
            if more > 0 {
                text.push_str(&format!("{separator}and {more} more {what}"));
            }
            return text;
        }
        text.push_str(gap);
        text.push_str(item);
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Staff,
    Customer,
}

/// Who is asking, and for which tenant.
#[derive(Clone, Debug)]
pub struct Context {
    pub tenant: TenantId,
    pub actor: ActorId,
    pub role: Role,
    pub run: Option<RunLink>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum Command {
    CreatePart {
        part: PartId,
        name: String,
    },
    AddArtifact {
        #[serde(serialize_with = "canonical::serialize_bytes_digest")]
        bytes: Vec<u8>,
        media_type: String,
        name: Option<String>,
    },
    CreateRevision {
        part: PartId,
        parent: Option<Digest>,
        artifacts: BTreeMap<String, Digest>,
        material: Option<String>,
        quantity: Option<u32>,
        units: BTreeMap<String, LengthUnit>,
    },
    /// Records a requirement as an unconfirmed claim.
    AddRequirement {
        content: RequirementContent,
    },
    /// The actor confirms a requirement, optionally tying it to a feature
    /// that a geometry inspection found.
    ConfirmRequirement {
        requirement: Digest,
        feature: Option<String>,
    },
    RaiseQuestion {
        content: QuestionContent,
    },
    AnswerQuestion {
        question: Digest,
        answer: String,
    },
    /// Reads a recorded plain-text request into requirements and questions.
    ReadIntake {
        part: PartId,
        artifact: Digest,
    },
    /// Checks, measures and finds features in the revision's `role` file, and
    /// compares the measurements with its `cross_check` file when given.
    InspectGeometry {
        revision: Digest,
        role: String,
        cross_check: Option<String>,
    },
    /// Reads a revision's latest recorded geometry inspection.
    SummarizeGeometry {
        revision: Digest,
    },
    /// Draws the revision's `role` file as SVG, for display only.
    RenderGeometry {
        revision: Digest,
        role: String,
    },
    /// Checks the part's requirements against the revision and its latest
    /// geometry inspection.
    CheckRequirements {
        revision: Digest,
    },
    /// A command of the R&D harness.
    Research(ResearchCommand),
    Ledger(LedgerCommand),
    /// A command of product development.
    Product(ProductCommand),
    DeclareMachineProfile {
        content: MachineProfile,
    },
    DeclarePriceBook {
        content: PriceBook,
    },
    CheckDfm {
        revision: Digest,
    },
    ProposeOptions {
        revision: Digest,
    },
    RequestQuote {
        revision: Digest,
        quantity: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_tier: Option<ServiceTier>,
    },
    /// Zero-commit in-memory CAD preflight: inspect, DFM (with 3D remediation),
    /// and multi-tier NZD price + live lead-time preview without writing events.
    PreflightPart {
        #[serde(serialize_with = "canonical::serialize_bytes_digest")]
        bytes: Vec<u8>,
        media_type: String,
        material: String,
        quantity: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declared_unit: Option<LengthUnit>,
    },
    /// Single-commit atomic submission: part + artifact + revision + inspection
    /// + DFM + valid NZD quote with live lead time in one hub transaction.
    SubmitQuote {
        idempotency_key: String,
        part: PartId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(serialize_with = "canonical::serialize_bytes_digest")]
        bytes: Vec<u8>,
        media_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
        material: String,
        quantity: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        declared_unit: Option<LengthUnit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_tier: Option<ServiceTier>,
    },
    GetQuote {
        quote: Digest,
    },
    CompareQuotes {
        a: Digest,
        b: Digest,
    },
    GetCapabilities,
    /// Registers a key that signs an approver's acts from now on (decision
    /// 0004). The tenant's first is signed with itself.
    RegisterPersonKey {
        /// The SEC1 P-256 public key in hex, compressed or not.
        public_key: String,
        /// Whose key it is, when it is not the caller's own: an approver who
        /// has a key admits another's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        person: Option<ActorId>,
        /// A second key for the same person, kept somewhere safe.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_key: Option<String>,
        /// Go ahead though this would be the only key that can sign here.
        #[serde(default)]
        no_recovery: bool,
    },
    /// A person's key stops signing their acts.
    RevokePersonKey {
        person: ActorId,
        key: Digest,
    },
    /// The tenant's registered signing keys.
    PersonKeys,
    /// A command of tool management.
    Tooling(ToolingCommand),
    /// A command of machining jobs.
    Job(JobCommand),
    /// A command of customer ordering, mandates, fulfillment, shop queue or handoffs.
    Order(OrderCommand),
    /// A command of hub-backed gateway credentials (staff only in shop tenant).
    Auth(AuthCommand),
}

macro_rules! command_kinds {
    ($($variant:pat => $name:literal),+ $(,)?) => {
        /// The command's stable name in a ledger procedure.
        pub fn kind(&self) -> &'static str {
            match self {
                Self::Tooling(command) => command.kind(),
                Self::Job(command) => command.kind(),
                Self::Order(command) => command.kind(),
                Self::Auth(command) => command.kind(),
                $($variant => $name,)+
            }
        }

        /// Whether `name` is the name of a hub command.
        pub fn is_known_kind(name: &str) -> bool {
            matches!(
                name,
                $($name)|+
            ) || crate::tooling::COMMAND_KINDS.contains(&name)
                || crate::job::COMMAND_KINDS.contains(&name)
                || crate::order::COMMAND_KINDS.contains(&name)
                || crate::auth::COMMAND_KINDS.contains(&name)
        }

        /// The hub's own command names, beside each domain's `COMMAND_KINDS`.
        const OWN_KINDS: &'static [&'static str] = &[$($name),+];

        /// Every hub command name, the hub's own first, then each domain's.
        pub fn all_kinds() -> impl Iterator<Item = &'static str> {
            Self::OWN_KINDS
                .iter()
                .chain(crate::tooling::COMMAND_KINDS)
                .chain(crate::job::COMMAND_KINDS)
                .chain(crate::order::COMMAND_KINDS)
                .chain(crate::auth::COMMAND_KINDS)
                .copied()
        }
    };
}

impl Command {
    command_kinds! {
        Self::CreatePart { .. } => "create_part",
        Self::AddArtifact { .. } => "add_artifact",
        Self::CreateRevision { .. } => "create_revision",
        Self::AddRequirement { .. } => "add_requirement",
        Self::ConfirmRequirement { .. } => "confirm_requirement",
        Self::RaiseQuestion { .. } => "raise_question",
        Self::AnswerQuestion { .. } => "answer_question",
        Self::ReadIntake { .. } => "read_intake",
        Self::InspectGeometry { .. } => "inspect_geometry",
        Self::SummarizeGeometry { .. } => "summarize_geometry",
        Self::RenderGeometry { .. } => "render_geometry",
        Self::CheckRequirements { .. } => "check_requirements",
        Self::Research(ResearchCommand::OpenExperiment { .. }) => "research.open_experiment",
        Self::Research(ResearchCommand::RecordTrial { .. }) => "research.record_trial",
        Self::Research(ResearchCommand::RecordStockTrial(_)) => "research.record_stock_trial",
        Self::Research(ResearchCommand::ConcludeExperiment { .. }) => "research.conclude_experiment",
        Self::Research(ResearchCommand::PromotePractice { .. }) => "research.promote_practice",
        Self::Research(ResearchCommand::RetirePractice { .. }) => "research.retire_practice",
        Self::Ledger(LedgerCommand::RegisterProcedure { .. }) => "register_procedure",
        Self::Ledger(LedgerCommand::StartRun { .. }) => "start_run",
        Self::Ledger(LedgerCommand::StartAttempt { .. }) => "start_attempt",
        Self::Ledger(LedgerCommand::FinishAttempt { .. }) => "finish_attempt",
        Self::Ledger(LedgerCommand::RecordDeviation { .. }) => "record_deviation",
        Self::Ledger(LedgerCommand::DecideApproval { .. }) => "decide_approval",
        Self::Ledger(LedgerCommand::FinishRun { .. }) => "finish_run",
        Self::Product(ProductCommand::Create { .. }) => "product.create",
        Self::Product(ProductCommand::Revise { .. }) => "product.revise",
        Self::Product(ProductCommand::Update { .. }) => "product.update",
        Self::Product(ProductCommand::Bom { .. }) => "product.bom",
        Self::Product(ProductCommand::WhereUsed { .. }) => "product.where_used",
        Self::Product(ProductCommand::Build(BuildCommand::Units(UnitCommand::Receive { .. }))) => "build.receive",
        Self::Product(ProductCommand::Build(BuildCommand::Units(UnitCommand::AssignSerials { .. }))) => "build.assign_serials",
        Self::Product(ProductCommand::Build(BuildCommand::Units(UnitCommand::Install { .. }))) => "build.install",
        Self::Product(ProductCommand::Build(BuildCommand::Units(UnitCommand::WhereLot { .. }))) => "build.where_lot",
        Self::Product(ProductCommand::Build(BuildCommand::Units(UnitCommand::PlanAssembly { .. }))) => "build.plan_assembly",
        Self::Product(ProductCommand::Build(BuildCommand::Units(UnitCommand::ConfirmAssembly { .. }))) => "build.confirm_assembly",
        Self::Product(ProductCommand::Build(BuildCommand::Start { .. })) => "build.start",
        Self::Product(ProductCommand::Build(BuildCommand::SetStatus { .. })) => "build.set_status",
        Self::Product(ProductCommand::Build(BuildCommand::Substitute { .. })) => "build.substitute",
        Self::Product(ProductCommand::Build(BuildCommand::Finish { .. })) => "build.finish",
        Self::Product(ProductCommand::Build(BuildCommand::AsBuilt { .. })) => "build.as_built",
        Self::Product(ProductCommand::Build(BuildCommand::DraftProcedure { .. })) => "build.draft_procedure",
        Self::Product(ProductCommand::Verify(VerificationCommand::AddRequirement { .. })) => "product.requirement.add",
        Self::Product(ProductCommand::Verify(VerificationCommand::ConfirmRequirement { .. })) => "product.requirement.confirm",
        Self::Product(ProductCommand::Verify(VerificationCommand::WithdrawRequirement { .. })) => "product.requirement.withdraw",
        Self::Product(ProductCommand::Verify(VerificationCommand::RunChecks { .. })) => "verification.check",
        Self::Product(ProductCommand::Verify(VerificationCommand::RecordResult { .. })) => "verification.record",
        Self::Product(ProductCommand::Verify(VerificationCommand::Matrix { .. })) => "verification.matrix",
        Self::Product(ProductCommand::Verify(VerificationCommand::RecordAssumption { .. })) => "assumption.record",
        Self::Product(ProductCommand::Verify(VerificationCommand::RestOn { .. })) => "assumption.rest_on",
        Self::Product(ProductCommand::Verify(VerificationCommand::AnswerAssumption { .. })) => "assumption.answer",
        Self::Product(ProductCommand::Verify(VerificationCommand::ListAssumptions { .. })) => "assumption.list",
        Self::Product(ProductCommand::Verify(VerificationCommand::RecordStructural { .. })) => "verification.record_structural",
        Self::Product(ProductCommand::Design(DesignCommand::Submit(_))) => "design.submit",
        Self::Product(ProductCommand::Design(DesignCommand::Rebuild { .. })) => "design.rebuild",
        Self::Product(ProductCommand::Design(DesignCommand::Show { .. })) => "design.show",
        Self::Product(ProductCommand::Design(DesignCommand::Context { .. })) => "design.context",
        Self::Product(ProductCommand::Design(DesignCommand::Preflight(_))) => "design.preflight",
        Self::Product(ProductCommand::Design(DesignCommand::Propose(_))) => "design.propose",
        Self::Product(ProductCommand::Design(DesignCommand::Adopt { .. })) => "design.adopt",
        Self::Product(ProductCommand::Design(DesignCommand::Decline { .. })) => "design.decline",
        Self::Product(ProductCommand::Design(DesignCommand::Changes { .. })) => "design.changes",
        Self::Product(ProductCommand::Design(DesignCommand::Request(_))) => "design.request",
        Self::Product(ProductCommand::Design(DesignCommand::Requests { .. })) => "design.requests",
        Self::Product(ProductCommand::Design(DesignCommand::ResolveRequest { .. })) => "design.resolve_request",
        Self::Product(ProductCommand::Assembly(AssemblyCommand::DefineInterface { .. })) => "interface.define",
        Self::Product(ProductCommand::Assembly(AssemblyCommand::Check { .. })) => "assembly.check",
        Self::Product(ProductCommand::Assembly(AssemblyCommand::Show { .. })) => "assembly.show",
        Self::Product(ProductCommand::Assembly(AssemblyCommand::ImportStep { .. })) => "assembly.import_step",
        Self::Product(ProductCommand::Study(StudyCommand::Open { .. })) => "study.open",
        Self::Product(ProductCommand::Study(StudyCommand::AddCandidate { .. })) => "study.add_candidate",
        Self::Product(ProductCommand::Study(StudyCommand::Conclude { .. })) => "study.conclude",
        Self::Product(ProductCommand::Study(StudyCommand::Choose { .. })) => "study.choose",
        Self::Product(ProductCommand::Study(StudyCommand::Show { .. })) => "study.show",
        Self::Product(ProductCommand::Gate(GateCommand::Check { .. })) => "gate.check",
        Self::Product(ProductCommand::Gate(GateCommand::Accept { .. })) => "gate.accept",
        Self::Product(ProductCommand::Gate(GateCommand::Pass { .. })) => "gate.pass",
        Self::Product(ProductCommand::Gate(GateCommand::Show { .. })) => "gate.show",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::DeclareClass { .. })) => "autonomy.declare_class",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::Assign { .. })) => "autonomy.assign",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::DeclareVersions { .. })) => "autonomy.declare_versions",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::RecordSuiteRun { .. })) => "autonomy.record_suite_run",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::SetLevel { .. })) => "autonomy.set_level",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::RecordFinding { .. })) => "autonomy.record_finding",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::SetCeiling { .. })) => "autonomy.set_ceiling",
        Self::Product(ProductCommand::Autonomy(AutonomyCommand::Show)) => "autonomy.show",
        Self::Product(ProductCommand::Impact { .. }) => "product.impact",
        Self::Product(ProductCommand::Import { .. }) => "product.import",
        Self::Product(ProductCommand::Export { .. }) => "product.export",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem { .. })) => "catalogue.add",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::Prefer { .. })) => "catalogue.prefer",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy { .. })) => "sourcing.declare_policy",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::RecordOffer { .. })) => "offer.record",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::ApproveAlternate { .. })) => "offer.approve_alternate",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::RejectOffer { .. })) => "offer.reject",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::ShowOffer { .. })) => "offer.show",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::ListOffers { .. })) => "offer.list",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::RecordEstimate { .. })) => "cost.estimate",
        Self::Product(ProductCommand::Sourcing(SourcingCommand::RollUp { .. })) => "cost.roll_up",
        Self::DeclareMachineProfile { .. } => "declare_machine_profile",
        Self::DeclarePriceBook { .. } => "declare_price_book",
        Self::CheckDfm { .. } => "check_dfm",
        Self::ProposeOptions { .. } => "propose_options",
        Self::RequestQuote { .. } => "request_quote",
        Self::PreflightPart { .. } => "preflight_part",
        Self::SubmitQuote { .. } => "submit_quote",
        Self::GetQuote { .. } => "get_quote",
        Self::CompareQuotes { .. } => "compare_quotes",
        Self::GetCapabilities => "get_capabilities",
        Self::RegisterPersonKey { .. } => "person.register_key",
        Self::RevokePersonKey { .. } => "person.revoke_key",
        Self::PersonKeys => "person.keys",
    }

    /// Canonical action digest of this command's kind and arguments.
    pub fn digest(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    fn records_shop_bindings(&self) -> bool {
        matches!(
            self,
            Self::CheckDfm { .. }
                | Self::RequestQuote { .. }
                | Self::SubmitQuote { .. }
                | Self::Product(
                    ProductCommand::Gate(GateCommand::Pass { .. })
                        | ProductCommand::Verify(VerificationCommand::RunChecks { .. })
                        | ProductCommand::Design(DesignCommand::Propose(_))
                )
        )
    }

    fn reads_queue(&self) -> bool {
        matches!(
            self,
            Self::PreflightPart { .. }
                | Self::RequestQuote { .. }
                | Self::SubmitQuote { .. }
                | Self::GetCapabilities
        )
    }

    /// Whether the command only reads: it commits no event and stores no
    /// artifact, so the hub runs it without the tenant lock.
    pub fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::SummarizeGeometry { .. }
                | Self::PreflightPart { .. }
                | Self::GetQuote { .. }
                | Self::CompareQuotes { .. }
                | Self::GetCapabilities
                | Self::PersonKeys
                | Self::Tooling(
                    ToolingCommand::CuttingData { .. }
                        | ToolingCommand::Show { .. }
                        | ToolingCommand::Find { .. }
                        | ToolingCommand::CheckJob { .. }
                        | ToolingCommand::Overview
                )
                | Self::Job(
                    JobCommand::List
                        | JobCommand::Show { .. }
                        | JobCommand::ShowResult { .. }
                        | JobCommand::SetupSheet { .. }
                        | JobCommand::Toolpath { .. }
                        | JobCommand::Gate { .. }
                        | JobCommand::ShopRecords
                        | JobCommand::Draft { .. }
                        | JobCommand::DraftFrom { .. }
                        | JobCommand::SetupForm { .. }
                        | JobCommand::MaterialForm { .. }
                )
                | Self::Product(
                    ProductCommand::Bom { .. }
                        | ProductCommand::WhereUsed { .. }
                        | ProductCommand::Impact { .. }
                        | ProductCommand::Export { .. }
                        | ProductCommand::Build(
                            BuildCommand::AsBuilt { .. }
                                | BuildCommand::DraftProcedure { .. }
                                | BuildCommand::Units(UnitCommand::WhereLot { .. })
                        )
                        | ProductCommand::Verify(
                            VerificationCommand::Matrix { .. }
                                | VerificationCommand::ListAssumptions { .. }
                        )
                        | ProductCommand::Design(
                            DesignCommand::Show { .. }
                                | DesignCommand::Context { .. }
                                | DesignCommand::Preflight(_)
                                | DesignCommand::Changes { .. }
                                | DesignCommand::Requests { .. }
                        )
                        | ProductCommand::Assembly(AssemblyCommand::Show { .. })
                        | ProductCommand::Study(StudyCommand::Show { .. })
                        | ProductCommand::Gate(
                            GateCommand::Check { .. } | GateCommand::Show { .. }
                        )
                        | ProductCommand::Autonomy(AutonomyCommand::Show)
                        | ProductCommand::Sourcing(
                            SourcingCommand::ShowOffer { .. }
                                | SourcingCommand::ListOffers { .. }
                                | SourcingCommand::RollUp { .. }
                        )
                )
        ) || matches!(self, Self::Order(command) if command.is_read_only())
            || matches!(self, Self::Auth(command) if command.is_read_only())
    }

    fn reads_shop(&self) -> bool {
        self.records_shop_bindings()
            || matches!(
                self,
                Self::ProposeOptions { .. }
                    | Self::PreflightPart { .. }
                    | Self::GetQuote { .. }
                    | Self::CompareQuotes { .. }
                    | Self::GetCapabilities
                    | Self::Product(ProductCommand::Design(
                        DesignCommand::Context { .. } | DesignCommand::Preflight(_)
                    ))
                    | Self::Product(ProductCommand::Assembly(AssemblyCommand::Check { .. }))
                    | Self::Product(ProductCommand::Assembly(AssemblyCommand::ImportStep { .. }))
            )
            || matches!(self, Self::Product(command) if command.reads_quotes())
            || matches!(self, Self::Job(command) if command.reads_shop())
            || matches!(self, Self::Order(command) if command.reads_shop())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{bounded_list, Command, MAX_FINDING_BYTES};

    #[test]
    fn a_bounded_list_is_cut_on_a_character_boundary_and_counts_the_rest() {
        let short = vec!["A1".to_owned(), "A2".to_owned()];
        assert_eq!(bounded_list(&short, ", ", "line(s)"), "A1, A2");
        let many: Vec<String> = (0..1000).map(|n| format!("A{n:04}")).collect();
        let text = bounded_list(&many, ", ", "line(s)");
        assert!(text.len() < MAX_FINDING_BYTES + 32, "{}", text.len());
        assert!(text.starts_with("A0000, A0001"));
        assert!(text.ends_with(" more line(s)"), "{text}");
        // One item longer than the limit, of two-byte characters, cut at an odd byte.
        let wide = vec![
            format!("x{}", "é".repeat(MAX_FINDING_BYTES)),
            "A1".to_owned(),
        ];
        let text = bounded_list(&wide, "; ", "pair(s)");
        assert!(text.ends_with("…; and 1 more pair(s)"), "{text}");
    }

    #[test]
    fn every_implemented_command_kind_is_known_and_unique() {
        let mut seen = BTreeSet::new();
        for kind in Command::all_kinds() {
            assert!(Command::is_known_kind(kind));
            assert!(seen.insert(kind), "duplicate command kind {kind}");
        }
        let domains = crate::tooling::COMMAND_KINDS.len()
            + crate::job::COMMAND_KINDS.len()
            + crate::order::COMMAND_KINDS.len()
            + crate::auth::COMMAND_KINDS.len();
        assert_eq!(seen.len(), Command::OWN_KINDS.len() + domains);
    }

    #[test]
    fn the_job_reads_that_write_nothing_do_not_wait_on_the_tenant_lock() {
        use crate::ids::Digest;
        use crate::job::JobCommand;

        let result = Digest::of(b"r");
        for command in [
            JobCommand::ShowResult {
                result: result.clone(),
            },
            JobCommand::SetupSheet {
                result: result.clone(),
            },
            JobCommand::Toolpath {
                result: result.clone(),
            },
            JobCommand::Gate { result },
        ] {
            let kind = command.kind();
            assert!(Command::Job(command).is_read_only(), "{kind}");
        }
    }

    #[test]
    fn apply_kind_advances_seq_and_hub_tails_incrementally_across_instances() {
        use crate::event::EventKind;
        use crate::ids::{ActorId, PartId, TenantId};
        use crate::state::TenantState;

        let mut state = TenantState::default();
        let actor = ActorId::parse("tester").unwrap();
        let kind = EventKind::PartCreated {
            part: PartId::parse("p1").unwrap(),
            name: "Part 1".to_owned(),
        };
        state.apply_kind(&kind, &actor, 100).unwrap();
        assert_eq!(state.seq, 1);
        state
            .apply_kind(
                &EventKind::PartCreated {
                    part: PartId::parse("p2").unwrap(),
                    name: "Part 2".to_owned(),
                },
                &actor,
                200,
            )
            .unwrap();
        assert_eq!(state.seq, 2);

        let dir = tempfile::tempdir().unwrap();
        let hub_a = super::Hub::open(dir.path());
        let hub_b = super::Hub::open(dir.path());
        let tenant = TenantId::parse("acme").unwrap();
        let ctx = super::Context {
            tenant: tenant.clone(),
            actor,
            role: super::Role::Staff,
            run: None,
        };
        assert!(
            hub_a
                .execute(
                    &ctx,
                    Command::CreatePart {
                        part: PartId::parse("p1").unwrap(),
                        name: "One".to_owned(),
                    }
                )
                .ok
        );
        assert_eq!(hub_b.state(&tenant).unwrap().seq, 1);

        let add = hub_a.execute(
            &ctx,
            Command::AddArtifact {
                bytes: b"hello".to_vec(),
                media_type: "text/plain".to_owned(),
                name: Some("a.txt".to_owned()),
            },
        );
        assert!(add.ok);
        let digest = add.artifacts[0].clone();
        // hub_b catches up incrementally via TailRead::Delta and reads artifact without cloning state.
        assert_eq!(hub_b.artifact(&tenant, &digest).unwrap(), b"hello");
        assert_eq!(hub_b.state(&tenant).unwrap().seq, 2);
    }

    #[test]
    fn gate_pass_and_verification_check_record_shop_bindings() {
        use crate::gate::{GateCommand, Level};
        use crate::ids::Digest;
        use crate::product::ProductCommand;
        use crate::verification::VerificationCommand;

        let pass = Command::Product(ProductCommand::Gate(GateCommand::Pass {
            revision: Digest::zero(),
            level: Level::Concept,
        }));
        assert!(pass.records_shop_bindings());

        let check = Command::Product(ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: Digest::zero(),
        }));
        assert!(check.records_shop_bindings());
    }
}

/// What a command will write, worked out before anything is written.
struct Plan {
    kinds: Vec<EventKind>,
    /// Artifact bytes to store before the events are appended.
    store: Vec<Vec<u8>>,
    copy_artifacts: Vec<(TenantId, Digest)>,
    result: ToolResult,
}

impl Plan {
    fn new(result: ToolResult) -> Self {
        Self {
            kinds: Vec::new(),
            store: Vec::new(),
            copy_artifacts: Vec::new(),
            result,
        }
    }

    fn event(mut self, kind: EventKind) -> Self {
        self.kinds.push(kind);
        self
    }

    /// Adds each product record as an event, in order.
    fn product_events(mut self, records: Vec<ProductEvent>) -> Self {
        self.kinds.extend(
            records
                .into_iter()
                .map(|record| EventKind::Product { record }),
        );
        self
    }

    /// Adds an artifact unless the tenant already has it, and returns its digest.
    fn add_artifact(
        &mut self,
        state: &TenantState,
        bytes: Vec<u8>,
        media_type: &str,
        name: &str,
    ) -> Digest {
        let digest = Digest::of(&bytes);
        let planned = self.kinds.iter().any(
            |kind| matches!(kind, EventKind::ArtifactAdded { artifact, .. } if artifact == &digest),
        );
        if !state.artifacts.contains_key(&digest) && !planned {
            self.kinds.push(EventKind::ArtifactAdded {
                artifact: digest.clone(),
                size: bytes.len() as u64,
                media_type: media_type.to_owned(),
                name: Some(name.to_owned()),
            });
            self.store.push(bytes);
        }
        digest
    }
}

/// The geometry inspection report stored as an artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InspectionReport {
    pub primary: GeometryReport,
    pub second: Option<GeometryReport>,
    /// Where the two methods disagree beyond the tolerances below.
    pub differences: Vec<String>,
    pub relative_tolerance: f64,
    pub absolute_tolerance_mm: f64,
}

/// What a revision's latest geometry inspection says about the part's size.
pub(crate) enum InspectedSize {
    NotInspected,
    NotPassed,
    Unreadable(Error),
    /// It passed, but its report gives no positive, finite bounding box.
    NoUsableSize,
    /// The three sizes of its bounding box, in the CAD file's axis order.
    Size([f64; 3]),
}

/// The part's size from `inspection`, the latest geometry inspection the
/// caller found for the revision (none when it was never inspected). The
/// release gate's part size check and the job editor both read it here.
pub(crate) fn inspected_size(
    inspection: Option<&EvidenceContent>,
    artifact: &dyn Fn(&Digest) -> Result<Vec<u8>>,
) -> InspectedSize {
    let Some(inspection) = inspection else {
        return InspectedSize::NotInspected;
    };
    if !inspection.passed {
        return InspectedSize::NotPassed;
    }
    match artifact(&inspection.report)
        .and_then(|bytes| Ok(serde_json::from_slice::<InspectionReport>(&bytes)?))
    {
        Err(error) => InspectedSize::Unreadable(error),
        Ok(report) => match report.primary.bbox_size_mm() {
            None => InspectedSize::NoUsableSize,
            Some(size) => InspectedSize::Size(size),
        },
    }
}

/// Volume and area from two methods must agree to this fraction.
pub const CROSS_CHECK_RELATIVE: f64 = 0.005;
/// Bounding boxes from two methods must agree to this many millimetres.
pub const CROSS_CHECK_ABSOLUTE_MM: f64 = 0.05;

pub const INSPECT_CHECK: &str = "geometry.inspect";
pub const REQUIREMENTS_CHECK: &str = "requirements.check";
pub use crate::shop::DFM_CHECK;

pub trait Clock: Send + Sync {
    /// Milliseconds since the Unix epoch, UTC.
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// How many times a command is planned on a copy with no lock held before
/// it is planned holding the tenant's file lock (see `Hub::run_planned`).
const UNLOCKED_PLANS: usize = 2;

thread_local! {
    /// How many times this thread has asked for an outside worker.
    static WORKER_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Notes that planning on this thread asked for an outside worker, so a plan
/// that ran one is made again only holding the lock (see `Hub::run_planned`).
pub(super) fn note_worker_call() {
    WORKER_CALLS.with(|calls| calls.set(calls.get().wrapping_add(1)));
}

fn worker_calls() -> u64 {
    WORKER_CALLS.with(std::cell::Cell::get)
}

struct CachedTenant {
    /// Shared with plans made on a copy, so taking one costs no clone and
    /// the slot is held only to take it (see [`Hub::snapshot`]).
    state: Arc<TenantState>,
    /// Where the entries this state was built from end in the log.
    end: LogPosition,
    head_digest: Digest,
}

pub struct Hub {
    artifacts: Box<dyn ArtifactStore>,
    log: FsEventLog,
    trial_tokens: trial_tokens::TrialTokens,
    clock: Box<dyn Clock>,
    geometry: Option<Box<dyn GeometryWorker>>,
    design: Option<Box<dyn DesignWorker>>,
    assembly: Option<Box<dyn AssemblyWorker>>,
    cam: Option<Box<dyn CamEngine>>,
    manifest_check: Option<Box<dyn crate::job::editor::ManifestCheck>>,
    shop: Option<TenantId>,
    /// Each tenant's cached state behind its own lock, so a stalled tenant holds up no other.
    states: Mutex<HashMap<TenantId, Arc<Mutex<Option<CachedTenant>>>>>,
    /// Parsed job-file cache keyed by immutable `(tenant, version_digest)`.
    job_versions: Mutex<HashMap<(TenantId, Digest), Arc<StoredVersion>>>,
    /// One lock for each tenant whose writes are taking turns now (see
    /// [`Hub::in_turn`]).
    turns: Mutex<HashMap<TenantId, Arc<Mutex<()>>>>,
    /// Signs for the person who runs the hub's commands (decision 0004).
    signer: Option<Box<dyn PersonSigner>>,
}

impl Hub {
    /// Opens a hub that keeps everything under `root`.
    pub fn open(root: &Path) -> Self {
        Self::with_clock(root, Box::new(SystemClock))
    }

    pub fn with_clock(root: &Path, clock: Box<dyn Clock>) -> Self {
        Self {
            artifacts: Box::new(FsArtifactStore::new(root)),
            log: FsEventLog::new(root),
            trial_tokens: trial_tokens::TrialTokens::new(root),
            clock,
            geometry: None,
            design: None,
            assembly: None,
            cam: None,
            manifest_check: None,
            shop: None,
            states: Mutex::new(HashMap::new()),
            job_versions: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            signer: None,
        }
    }

    /// Sets how large log entries and log segments may be (see [`LogLimits`]).
    pub fn with_log_limits(mut self, limits: LogLimits) -> Self {
        self.log = FsEventLog::with_settings(self.log.root().to_path_buf(), limits);
        self
    }

    /// Gives the hub a geometry worker for the inspect and render commands.
    pub fn with_geometry(mut self, worker: Box<dyn GeometryWorker>) -> Self {
        self.geometry = Some(worker);
        self
    }

    /// Gives the hub a design worker, which rebuilds submitted design source.
    pub fn with_design_worker(mut self, worker: Box<dyn DesignWorker>) -> Self {
        self.design = Some(worker);
        self
    }

    /// Gives the hub an assembly worker, which reads exact geometry for assembly checks.
    pub fn with_assembly_worker(mut self, worker: Box<dyn AssemblyWorker>) -> Self {
        self.assembly = Some(worker);
        self
    }

    /// Gives the hub a CAM engine, which reads and runs machining jobs.
    pub fn with_cam(mut self, engine: Box<dyn CamEngine>) -> Self {
        self.cam = Some(engine);
        self
    }

    /// Gives the hub a manifest check, which compiles a job editor's draft as
    /// a run's first stage does. It records nothing.
    pub fn with_manifest_check(
        mut self,
        check: Box<dyn crate::job::editor::ManifestCheck>,
    ) -> Self {
        self.manifest_check = Some(check);
        self
    }

    /// Selects the tenant whose declared profiles and price book the hub uses.
    pub fn with_shop(mut self, tenant: TenantId) -> Self {
        self.shop = Some(tenant);
        self
    }

    /// The configured shop tenant, if any.
    pub fn shop(&self) -> Option<&TenantId> {
        self.shop.as_ref()
    }

    /// Read the effective shop state without publishing any queue updates.
    pub fn shop_queue_snapshot(&self) -> Result<Option<TenantState>> {
        let Some(shop) = self.shop() else {
            return Ok(None);
        };
        let _lock = self.log.lock_tenant(shop)?;
        self.reconcile_shop_queue(shop, None, None)
            .map(|queue| Some(queue.state))
    }

    /// Current clock timestamp in milliseconds since Unix epoch.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// Runs one command, returning underlying storage/corruption errors to
    /// callers (such as gateways) that need to map them to server errors.
    pub fn try_execute(&self, context: &Context, command: Command) -> Result<ToolResult> {
        self.run(context, command, false)
    }

    /// As `execute_via_gateway`, but returns storage and corruption errors
    /// so the gateway can answer them as server errors.
    pub fn try_execute_via_gateway(
        &self,
        context: &Context,
        command: Command,
    ) -> Result<ToolResult> {
        self.run(context, command, true)
    }

    /// Runs one command. Never panics; a failure comes back as a refusal
    /// that says what went wrong and what to do about it.
    pub fn execute(&self, context: &Context, command: Command) -> ToolResult {
        match self.run(context, command, false) {
            Ok(result) => result,
            Err(error) => refusal(&error),
        }
    }

    /// Runs one command that came through the gateway. A named person
    /// decides through `lsh` on the hub, never through the gateway, so a
    /// staff actor who is a declared approver is refused, judged under the
    /// tenant lock against the state the command is planned on.
    pub fn execute_via_gateway(&self, context: &Context, command: Command) -> ToolResult {
        match self.run(context, command, true) {
            Ok(result) => result,
            Err(error) => refusal(&error),
        }
    }

    /// The refusal of a gateway call whose actor is a declared approver.
    pub fn gateway_approver_refusal(tenant: &TenantId, actor: &ActorId) -> ToolResult {
        ToolResult::refusal(
            format!(
                "Refused: {actor} is a declared approver of tenant {tenant}, and named-person identities do not act through the gateway with a staff credential."
            ),
            "Use a staff identity that is not named in the sourcing policy, or run the command with lsh on the hub as the named person.",
        )
    }

    /// The tenant's current state.
    pub fn state(&self, tenant: &TenantId) -> Result<TenantState> {
        let slot = self.slot(tenant)?;
        let mut cached = Self::lock(&slot)?;
        Ok(self.loaded(&mut cached, tenant)?.clone())
    }

    /// What the tenant has stored, in bytes: its committed log and every
    /// artifact it has recorded.
    pub fn stored_bytes(&self, tenant: &TenantId) -> Result<u64> {
        let slot = self.slot(tenant)?;
        let mut cached = Self::lock(&slot)?;
        let artifacts = self
            .loaded(&mut cached, tenant)?
            .artifacts
            .values()
            .fold(0_u64, |sum, info| sum.saturating_add(info.size));
        let end = cached.as_ref().map(|entry| entry.end).unwrap_or_default();
        let log = self.log.bytes_to(tenant, end)?;
        Ok(artifacts.saturating_add(log))
    }

    /// Runs `work` while no other call of this for the same tenant runs, so
    /// what `work` reads before it writes, such as [`Hub::stored_bytes`]
    /// against a limit, still holds when it writes. Other commands of the
    /// tenant, and other tenants, do not wait.
    pub fn in_turn<T>(&self, tenant: &TenantId, work: impl FnOnce() -> T) -> Result<T> {
        let turn = Arc::clone(Self::lock(&self.turns)?.entry(tenant.clone()).or_default());
        let done = {
            let _held = Self::lock(&turn)?;
            work()
        };
        drop(turn);
        // The last to leave takes the lock out, so the map holds only the
        // tenants writing now.
        let mut turns = Self::lock(&self.turns)?;
        if turns
            .get(tenant)
            .is_some_and(|turn| Arc::strong_count(turn) == 1)
        {
            turns.remove(tenant);
        }
        Ok(done)
    }

    /// Lets go of the tenant's state held in memory, if no command is using
    /// it now. It is read again from the log when next needed. Returns
    /// whether it was let go.
    pub fn release_cached_state(&self, tenant: &TenantId) -> bool {
        let Ok(mut states) = Self::lock(&self.states) else {
            return false;
        };
        // Only the map holds the slot: no command has it, and none can take
        // it while the map is locked.
        if states
            .get(tenant)
            .is_some_and(|slot| Arc::strong_count(slot) == 1)
        {
            states.remove(tenant);
            drop(states);
            if let Ok(mut versions) = Self::lock(&self.job_versions) {
                versions.retain(|(t, _), _| t != tenant);
            }
            return true;
        }
        false
    }

    /// Whether the tenant's state is held in memory now.
    pub fn holds_state(&self, tenant: &TenantId) -> bool {
        Self::lock(&self.states).is_ok_and(|states| states.contains_key(tenant))
    }

    /// The tenant's current state and the digest of its newest entry, to plan
    /// on with no lock held. The slot is held only while the state is brought
    /// up to date, so a slow plan holds up no reader of the tenant.
    fn snapshot(&self, tenant: &TenantId) -> Result<(Arc<TenantState>, Digest)> {
        let slot = self.slot(tenant)?;
        let mut cached = Self::lock(&slot)?;
        self.loaded(&mut cached, tenant)?;
        cached
            .as_ref()
            .map(|entry| (Arc::clone(&entry.state), entry.head_digest.clone()))
            .ok_or_else(|| Error::not_found("tenant", tenant))
    }

    /// Whether `actor` is a declared approver in the tenant's sourcing policy now.
    pub fn is_approver(&self, tenant: &TenantId, actor: &ActorId) -> Result<bool> {
        let slot = self.slot(tenant)?;
        let mut cached = Self::lock(&slot)?;
        Ok(self
            .loaded(&mut cached, tenant)?
            .products
            .sourcing
            .is_declared(actor))
    }

    /// Reads run starts, outcomes and approval timestamps from one committed tenant log.
    pub fn run_measure_events(&self, tenant: &TenantId) -> Result<RunMeasureEvents> {
        RunMeasureEvents::from_events(&self.log.read(tenant)?)
    }

    /// Reads a stored artifact that this tenant has recorded.
    pub fn artifact(&self, tenant: &TenantId, digest: &Digest) -> Result<Vec<u8>> {
        let present = {
            let slot = self.slot(tenant)?;
            let mut cached = Self::lock(&slot)?;
            self.loaded(&mut cached, tenant)?
                .artifacts
                .contains_key(digest)
        };
        if !present {
            return Err(Error::not_found("artifact", digest));
        }
        self.artifacts.get(tenant, digest)
    }

    /// For a log whose record of the newest entry is an old copy: checks
    /// that the entries after it follow on and replay, and records the newest
    /// one again. Returns its number.
    pub fn restore_head(&self, tenant: &TenantId) -> Result<u64> {
        let lock = self.log.lock_tenant(tenant)?;
        let slot = self.slot(tenant)?;
        *Self::lock(&slot)? = None;
        self.log
            .restore_head(&lock, |events| TenantState::replay(events).map(|_| ()))
    }

    /// The files beside the tenant's log that hold what a writer that
    /// stopped part-way had written.
    pub fn set_aside_files(&self, tenant: &TenantId) -> Result<Vec<PathBuf>> {
        self.log.set_aside_files(tenant)
    }

    /// Rebuilds the tenant's state from the log on disk and checks that every
    /// recorded artifact is present and undamaged. Returns the rebuilt state.
    /// The checks run with no lock held; the rebuilt state then replaces the
    /// cached one, which goes on from where the rebuilt one ends.
    pub fn verify(&self, tenant: &TenantId) -> Result<TenantState> {
        {
            let mut versions = Self::lock(&self.job_versions)?;
            versions.retain(|(t, _), _| t != tenant);
        }
        let (events, end, head_digest) = self.log.read_committed_with_offset(tenant)?;
        let rebuilt = TenantState::replay(&events)?;
        self.log
            .check_tail(tenant, end, rebuilt.seq, &head_digest)?;
        rebuilt.research.rederive_conclusions()?;
        for (digest, info) in &rebuilt.artifacts {
            let size = self.artifacts.verify(tenant, digest)?;
            if size != info.size {
                return Err(Error::invalid(
                    "artifact",
                    format!("{digest} is {size} bytes but was recorded as {}", info.size),
                ));
            }
        }
        // A job result's findings and facts must follow from its stored reports.
        for (id, record) in &rebuilt.jobs.results {
            self.rederive_job_result(tenant, id, &record.content)?;
        }
        // A release's stored files must describe its result and program.
        for release in &rebuilt.jobs.releases {
            self.rederive_job_release(tenant, &rebuilt, release)?;
        }
        let slot = self.slot(tenant)?;
        let mut cached = Self::lock(&slot)?;
        *cached = Some(CachedTenant {
            state: Arc::new(rebuilt.clone()),
            end,
            head_digest,
        });
        Ok(rebuilt)
    }

    fn lock<T>(mutex: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
        mutex
            .lock()
            .map_err(|_| Error::invalid("hub", "an earlier command failed part-way; reopen it"))
    }

    /// The tenant's cache slot. The hub-wide map is held only to find it.
    fn slot(&self, tenant: &TenantId) -> Result<Arc<Mutex<Option<CachedTenant>>>> {
        let mut states = Self::lock(&self.states)?;
        Ok(Arc::clone(states.entry(tenant.clone()).or_default()))
    }

    fn loaded<'a>(
        &self,
        cached: &'a mut Option<CachedTenant>,
        tenant: &TenantId,
    ) -> Result<&'a TenantState> {
        // Another process may have committed since this state was read; tail only
        // the newly appended bytes when the hash chain continues cleanly.
        match cached {
            Some(entry) => match self.log.read_tail_since(
                tenant,
                entry.state.seq,
                &entry.head_digest,
                entry.end,
            )? {
                TailRead::UpToDate => {}
                TailRead::Delta {
                    events,
                    end,
                    head_digest,
                } => {
                    // Copied first only when a plan still holds the old state.
                    let state = Arc::make_mut(&mut entry.state);
                    for event in &events {
                        if let Err(error) = state.apply(event) {
                            *cached = None;
                            return Err(error);
                        }
                    }
                    if let Err(error) = state.person_keys.check_whole() {
                        *cached = None;
                        return Err(error);
                    }
                    entry.end = end;
                    entry.head_digest = head_digest;
                }
                TailRead::Full {
                    events,
                    end,
                    head_digest,
                } => {
                    let state = TenantState::replay(&events)?;
                    *entry = CachedTenant {
                        state: Arc::new(state),
                        end,
                        head_digest,
                    };
                }
            },
            None => {
                let (events, end, head_digest) = self.log.read_committed_with_offset(tenant)?;
                let state = TenantState::replay(&events)?;
                *cached = Some(CachedTenant {
                    state: Arc::new(state),
                    end,
                    head_digest,
                });
            }
        }
        cached
            .as_ref()
            .map(|entry| &*entry.state)
            .ok_or_else(|| Error::not_found("tenant", tenant))
    }

    fn run(&self, context: &Context, command: Command, via_gateway: bool) -> Result<ToolResult> {
        // A job run plans with no file lock held: see job_commands.
        match command {
            Command::Job(JobCommand::Run { job, version }) => {
                self.run_job_engine(context, via_gateway, |cam, state| {
                    self.job_run(context, cam, state, job, version, via_gateway)
                })
            }
            Command::Job(JobCommand::Recheck { result }) => {
                self.run_job_engine(context, via_gateway, |cam, state| {
                    self.job_recheck(context, cam, &state, result, via_gateway)
                })
            }
            // Export takes the locks before it plans: see job_export.
            Command::Job(JobCommand::Export { result }) => {
                if context.role != Role::Staff {
                    return Ok(job_commands::staff_only());
                }
                let Some(cam) = self.cam() else {
                    return Ok(job_commands::no_engine());
                };
                self.job_export(context, cam, result, via_gateway)
            }
            Command::Order(command) => self.run_order_command(context, command, via_gateway),
            Command::Auth(AuthCommand::RevokeToken { token_id, reason })
                if !via_gateway
                    && context.role == Role::Staff
                    && self.shop.as_ref() == Some(&context.tenant) =>
            {
                self.revoke_gateway_token(context, token_id, reason)
            }
            command => self.run_planned(context, command, via_gateway),
        }
    }

    fn run_planned(
        &self,
        context: &Context,
        command: Command,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        // The plan a person was asked to sign, and the entry it was made on:
        // it is written as it is when nothing was written meanwhile, so a
        // worker that ran for it does not run again.
        let mut kept = None;
        self.signing(|given| self.try_planned(context, &command, via_gateway, given, &mut kept))
    }

    fn try_planned(
        &self,
        context: &Context,
        command: &Command,
        via_gateway: bool,
        given: Option<&Given>,
        kept: &mut Option<(Digest, Plan)>,
    ) -> Result<Try> {
        if let (Some((head, plan)), Some(given)) = (kept.take(), given) {
            let writer = self.log.lock_tenant(&context.tenant)?;
            let slot = self.slot(&context.tenant)?;
            let mut cached = Self::lock(&slot)?;
            self.loaded(&mut cached, &context.tenant)?;
            if cached
                .as_ref()
                .is_some_and(|entry| entry.head_digest == head)
            {
                return self.commit_plan(
                    &mut cached,
                    context,
                    &writer,
                    given.at_ms,
                    plan,
                    Some(given),
                );
            }
        }
        if let Command::SubmitQuote {
            idempotency_key, ..
        } = command
        {
            let (state, _) = self.snapshot(&context.tenant)?;
            if state.quote_submissions.contains_key(idempotency_key) {
                return Ok(Try::Done(
                    self.plan(
                        context,
                        &state,
                        None,
                        command.clone(),
                        self.clock.now_ms(),
                        via_gateway,
                    )?
                    .result,
                ));
            }
        }
        if let Some(shop) = &self.shop {
            if command.records_shop_bindings() && shop != &context.tenant {
                return self
                    .run_shop_bound(context, shop, command.clone(), via_gateway)
                    .map(Try::Done);
            }
        }
        let shop = self.shop.as_ref().filter(|_| command.reads_shop());
        let shop_snapshot = if let Some(shop) = shop.filter(|_| command.reads_queue()) {
            if shop == &context.tenant && !command.is_read_only() {
                None
            } else {
                let _lock = self.log.lock_tenant(shop)?;
                Some(self.reconcile_shop_queue(shop, None, None)?.state)
            }
        } else {
            shop.filter(|shop| *shop != &context.tenant)
                .map(|shop| self.state(shop))
                .transpose()?
        };
        if command.is_read_only() {
            let (state, _) = self.snapshot(&context.tenant)?;
            let shop = shop.map(|shop| (shop, shop_snapshot.as_ref().unwrap_or(&*state)));
            let at_ms = self.clock.now_ms();
            let plan = self.plan(context, &state, shop, command.clone(), at_ms, via_gateway)?;
            if plan.kinds.is_empty() && plan.store.is_empty() {
                return Ok(Try::Done(plan.result));
            }
        }
        // A command is planned on a copy of the state with no lock held, since
        // planning can wait on a worker. It is committed under the tenant's
        // file lock only if the log has not moved since. The last attempt holds
        // the file lock while it plans, so a busy tenant cannot hold a command
        // off for ever. A plan that ran an outside worker is made again only
        // holding the lock, so a busy tenant runs the worker at most twice.
        let own_queue = shop == Some(&context.tenant) && command.reads_queue();
        let mut worker_ran = false;
        for attempt in 0..=UNLOCKED_PLANS {
            let locked = attempt == UNLOCKED_PLANS || worker_ran;
            let mut writer = if locked {
                Some(self.log.lock_tenant(&context.tenant)?)
            } else {
                None
            };
            // What a person signed was planned at one time: it stays that time.
            let at_ms = given.map_or_else(|| self.clock.now_ms(), |given| given.at_ms);
            // The queue is the tenant's own, so it is read under its file lock.
            let queue = if own_queue {
                let _lock = match writer {
                    Some(_) => None,
                    None => Some(self.log.lock_tenant(&context.tenant)?),
                };
                Some(
                    self.reconcile_shop_queue(&context.tenant, None, None)?
                        .state,
                )
            } else {
                None
            };
            let (state, head) = self.snapshot(&context.tenant)?;
            let shop_view = shop.map(|shop| {
                (
                    shop,
                    queue.as_ref().or(shop_snapshot.as_ref()).unwrap_or(&*state),
                )
            });
            let calls = worker_calls();
            let plan = self.plan(
                context,
                &state,
                shop_view,
                command.clone(),
                at_ms,
                via_gateway,
            )?;
            worker_ran |= worker_calls() != calls;
            if plan.kinds.is_empty() {
                return Ok(Try::Done(plan.result));
            }
            if let Some(unsigned) = self.unsigned(context, (&state, &head), at_ms, &plan, given)? {
                *kept = Some((head, plan));
                return Ok(Try::Ask(unsigned));
            }
            let writer = match writer.take() {
                Some(writer) => writer,
                None => self.log.lock_tenant(&context.tenant)?,
            };
            if own_queue && !locked {
                let now = self.reconcile_shop_queue(&context.tenant, None, None)?;
                if queue
                    .as_ref()
                    .is_none_or(|queue| queue.orders.shop_queue != now.state.orders.shop_queue)
                {
                    continue;
                }
            }
            let slot = self.slot(&context.tenant)?;
            let mut cached = Self::lock(&slot)?;
            self.loaded(&mut cached, &context.tenant)?;
            if cached
                .as_ref()
                .is_none_or(|entry| entry.head_digest != head)
            {
                if locked {
                    break;
                }
                continue;
            }
            return self.commit_plan(&mut cached, context, &writer, at_ms, plan, given);
        }
        Ok(Try::Done(ToolResult::refusal(
            "The tenant changed while this command was being planned.",
            "Retry the command against the latest records.",
        )))
    }

    fn run_shop_bound(
        &self,
        context: &Context,
        shop: &TenantId,
        command: Command,
        via_gateway: bool,
    ) -> Result<ToolResult> {
        self.signing(|given| self.try_shop_bound(context, shop, &command, via_gateway, given))
    }

    fn try_shop_bound(
        &self,
        context: &Context,
        shop: &TenantId,
        command: &Command,
        via_gateway: bool,
        given: Option<&Given>,
    ) -> Result<Try> {
        let customer_slot = self.slot(&context.tenant)?;
        let shop_slot = self.slot(shop)?;
        for _ in 0..2 {
            let shop_snapshot = if command.reads_queue() {
                let _lock = self.log.lock_tenant(shop)?;
                self.reconcile_shop_queue(shop, None, None)?.state
            } else {
                let mut cached = Self::lock(&shop_slot)?;
                self.loaded(&mut cached, shop)?.clone()
            };
            // One clock read: planning decides at the time the commit records.
            let at_ms = given.map_or_else(|| self.clock.now_ms(), |given| given.at_ms);
            // Planned on a copy with no lock held: see run_planned.
            let (base_head, plan) = {
                let (state, head) = self.snapshot(&context.tenant)?;
                let plan = self.plan(
                    context,
                    &state,
                    Some((shop, &shop_snapshot)),
                    command.clone(),
                    at_ms,
                    via_gateway,
                )?;
                if !plan.result.ok {
                    return Ok(Try::Done(plan.result));
                }
                if let Some(unsigned) =
                    self.unsigned(context, (&state, &head), at_ms, &plan, given)?
                {
                    return Ok(Try::Ask(unsigned));
                }
                (head, plan)
            };
            if matches!(command, Command::SubmitQuote { .. }) && plan.kinds.is_empty() {
                return Ok(Try::Done(plan.result));
            }

            // Keep the shop locked through the append.
            let (writer, _shop_reader) = self.lock_pair(&context.tenant, shop)?;
            let shop_changed = {
                let current = if command.reads_queue() {
                    self.reconcile_shop_queue(shop, None, None)?.state
                } else {
                    self.state(shop)?
                };
                current.price_book != shop_snapshot.price_book
                    || current.machine_profiles != shop_snapshot.machine_profiles
                    || current.orders.shop_queue != shop_snapshot.orders.shop_queue
            };
            if shop_changed {
                continue;
            }
            let mut cached = Self::lock(&customer_slot)?;
            self.loaded(&mut cached, &context.tenant)?;
            if cached
                .as_ref()
                .is_none_or(|entry| entry.head_digest != base_head)
            {
                if matches!(command, Command::SubmitQuote { .. }) {
                    continue;
                }
                return Ok(Try::Done(ToolResult::refusal(
                    "The tenant changed while this command was being planned.",
                    "Retry the command against the latest revision and evidence.",
                )));
            }
            if plan.kinds.is_empty() {
                return Ok(Try::Done(plan.result));
            }
            return self.commit_plan(&mut cached, context, &writer, at_ms, plan, given);
        }
        Ok(Try::Done(ToolResult::refusal(
            "The shop declarations changed again while this command was being planned.",
            "Retry the command against the current shop declarations.",
        )))
    }

    /// Takes the file locks of `tenant` and `other` in tenant order, since
    /// another hub can use these tenants in the opposite roles. One lock when
    /// they are the same tenant.
    fn lock_pair(
        &self,
        tenant: &TenantId,
        other: &TenantId,
    ) -> Result<(TenantLock, Option<TenantLock>)> {
        if tenant == other {
            Ok((self.log.lock_tenant(tenant)?, None))
        } else if tenant < other {
            let writer = self.log.lock_tenant(tenant)?;
            Ok((writer, Some(self.log.lock_tenant(other)?)))
        } else {
            let reader = self.log.lock_tenant(other)?;
            Ok((self.log.lock_tenant(tenant)?, Some(reader)))
        }
    }

    /// The shop's state, read with its file lock held by the caller (see
    /// [`Self::lock_pair`]), or none when the shop is `tenant` itself.
    fn shop_snapshot(&self, tenant: &TenantId, shop: &TenantId) -> Result<Option<TenantState>> {
        if shop == tenant {
            Ok(None)
        } else {
            self.state(shop).map(Some)
        }
    }

    /// The bytes of a report the tenant has stored, read by the hub itself.
    fn stored_report(
        &self,
        context: &Context,
        state: &TenantState,
        report: &Digest,
    ) -> Result<Vec<u8>> {
        if !state.artifacts.contains_key(report) {
            return Err(Error::not_found("artifact", report));
        }
        self.artifacts.get(&context.tenant, report)
    }

    /// What a product command may know besides the tenant's records: the
    /// time the command is recorded at, the actor, and when asked, the quotes
    /// that are valid then.
    pub(crate) fn product_env<'a>(
        &self,
        context: &'a Context,
        state: &'a TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        reads_quotes: bool,
        now_ms: u64,
    ) -> Result<Env<'a>> {
        let mut valid_quotes = Vec::new();
        if reads_quotes {
            // A product line pins one exact part revision, so a newer
            // revision of the part does not void its quote here.
            for (digest, quote) in &state.quotes {
                if shop_commands::quote_usable_for_product(state, shop, quote, now_ms)? {
                    valid_quotes.push((digest, quote));
                }
            }
        }
        Ok(Env {
            now_ms,
            actor: &context.actor,
            run: context.run.as_ref().map(|link| &link.run),
            valid_quotes,
        })
    }

    /// Writes `plan` under the tenant's lock, or, when the person in whose
    /// name it is written has not signed exactly it, writes nothing and says
    /// what they are to sign.
    fn commit_plan(
        &self,
        cached: &mut Option<CachedTenant>,
        context: &Context,
        writer: &TenantLock,
        at_ms: u64,
        plan: Plan,
        given: Option<&Given>,
    ) -> Result<Try> {
        let entry = cached
            .as_mut()
            .ok_or_else(|| Error::not_found("tenant", &context.tenant))?;
        if let Some(unsigned) = self.unsigned(
            context,
            (&entry.state, &entry.head_digest),
            at_ms,
            &plan,
            given,
        )? {
            return Ok(Try::Ask(unsigned));
        }
        let signed = self.signature(entry, context, &plan, given)?;
        // Every event must pass against the state the earlier ones leave
        // behind, before anything is written.
        let mut trial = TenantState::clone(&entry.state);
        let first = trial.seq + 1;
        for (index, kind) in plan.kinds.iter().enumerate() {
            TenantState::check_limits(kind)?;
            let signature = signed.map(|batch| match index {
                0 => ActSignature::Batch(Box::new(batch.clone())),
                _ => ActSignature::With { with: first },
            });
            trial.person_keys.admit(
                SignedEntry {
                    tenant: &context.tenant,
                    actor: &context.actor,
                    run: context.run.as_ref(),
                    at_ms,
                    seq: trial.seq + 1,
                    kind,
                    content: signed.and_then(|batch| batch.entries.get(index)),
                    signed: signature.as_ref(),
                },
                &trial.products.sourcing,
                &trial.heads,
            )?;
            trial.apply_entry(
                kind,
                &context.actor,
                at_ms,
                context.run.as_ref(),
                trial.seq + 1,
            )?;
        }
        let mut just_stored = HashSet::with_capacity(plan.store.len());
        for bytes in &plan.store {
            let digest = self.artifacts.put(&context.tenant, bytes)?;
            just_stored.insert(digest);
        }
        for (source, digest) in &plan.copy_artifacts {
            self.artifacts.copy(source, &context.tenant, digest)?;
            just_stored.insert(digest.clone());
        }
        let verify_existing = |artifact: &Digest| -> Result<()> {
            if !just_stored.contains(artifact) {
                self.artifacts.verify(&context.tenant, artifact)?;
            }
            Ok(())
        };
        for kind in &plan.kinds {
            if let EventKind::RevisionCreated { content, .. }
            | EventKind::DesignProposed {
                content:
                    crate::design::ProposalContent {
                        revision: content, ..
                    },
                ..
            } = kind
            {
                // A revision may only name files that can still be read intact.
                for artifact in content.artifacts.values() {
                    verify_existing(artifact)?;
                }
            }
            if let EventKind::Research { record } = kind {
                // Evidence must still be readable intact when a trial relies on it.
                for artifact in record.evidence() {
                    verify_existing(artifact)?;
                }
            }
            if let EventKind::Tooling { record } = kind {
                // A measurement's evidence must still be readable intact.
                if let Some(artifact) = record.evidence() {
                    verify_existing(artifact)?;
                }
            }
            if let EventKind::Job { record } = kind {
                // A job record may only name files that can still be read intact.
                for artifact in record.artifacts() {
                    verify_existing(artifact)?;
                }
            }
            if let EventKind::Product { record } = kind {
                // A line may only name a file that can still be read intact.
                for artifact in record.artifacts() {
                    verify_existing(artifact)?;
                }
            }
            if let EventKind::Ledger {
                record: LedgerEvent::RunStarted { environment, .. },
            } = kind
            {
                for input in environment.inputs.values() {
                    verify_existing(input)?;
                }
            }
        }
        let mut result = plan.result;
        let appended = self.log.append_all_locked(
            writer,
            &context.actor,
            at_ms,
            Some(entry.state.seq),
            crate::event::Attached {
                known: Some((entry.state.seq, &entry.head_digest, entry.end)),
                run: context.run.as_ref(),
                signed,
            },
            plan.kinds,
        );
        let (events, end) = match appended {
            Ok(outcome) => outcome,
            Err(error) => {
                // The entries may or may not be on disk, so reload before the next command.
                *cached = None;
                return Err(error);
            }
        };
        // `trial` already validated and applied the exact sequence of events that were appended.
        if let Some(last) = events.last() {
            entry.head_digest = last.digest.clone();
            entry.end = end;
        }
        for event in events {
            trial.record_event(&event);
            result = result
                .meta("event_seq", event.body.seq)
                .meta("event_digest", event.digest.as_str());
        }
        entry.state = Arc::new(trial);
        Ok(Try::Done(result))
    }

    fn plan(
        &self,
        context: &Context,
        state: &TenantState,
        shop: Option<(&TenantId, &TenantState)>,
        command: Command,
        now_ms: u64,
        via_gateway: bool,
    ) -> Result<Plan> {
        // Judged on the state planned on: the commit refuses if it changed.
        if via_gateway
            && context.role == Role::Staff
            && state.products.sourcing.is_declared(&context.actor)
        {
            return Ok(Plan::new(Self::gateway_approver_refusal(
                &context.tenant,
                &context.actor,
            )));
        }
        if context.role == Role::Customer
            && matches!(
                command,
                Command::ConfirmRequirement { .. } | Command::Research(_) | Command::Ledger(_)
            )
        {
            return Ok(Plan::new(ToolResult::refusal(
                "This command is staff-only.",
                "Ask an authorised staff member to run it.",
            )));
        }
        if let Some(link) = &context.run {
            if let Command::Ledger(LedgerCommand::DecideApproval { run, .. }) = &command {
                state.ledger.check_approval_link(run, link)?;
            } else {
                state.ledger.check_link(link, command.kind())?;
            }
            state.ledger.check_action(&link.run, &command)?;
        }
        let submission_request = if let Command::SubmitQuote {
            idempotency_key, ..
        } = &command
        {
            crate::order::validate_idempotency_key(idempotency_key)?;
            let request = canonical::digest(&command)?;
            if let Some((prior_request, result)) = state.quote_submissions.get(idempotency_key) {
                return Ok(Plan::new(if *prior_request == request {
                    result.clone().meta("idempotent_replay", true)
                } else {
                    ToolResult::refusal(
                        "The idempotency key is already bound to a different quote submission.",
                        "Retry with the original payload or use a new idempotency key.",
                    )
                }));
            }
            Some(request)
        } else {
            None
        };
        Ok(match command {
            Command::CreatePart { part, name } => {
                let result = ToolResult::success(format!("Created part {part}."))
                    .meta("part", part.as_str())
                    .next("Add the part's files with add_artifact.");
                Plan::new(result).event(EventKind::PartCreated { part, name })
            }
            Command::AddArtifact {
                bytes,
                media_type,
                name,
            } => {
                let digest = Digest::of(&bytes);
                if state.artifacts.contains_key(&digest) {
                    if context.run.is_some() {
                        return Ok(Plan {
                            kinds: vec![EventKind::Ledger {
                                record: LedgerEvent::ArtifactReferenced {
                                    artifact: digest.clone(),
                                },
                            }],
                            store: vec![bytes],
                            copy_artifacts: Vec::new(),
                            result: ToolResult::success(format!(
                                "Referenced stored artifact {digest}."
                            ))
                            .artifact(digest),
                        });
                    }
                    self.artifacts.put(&context.tenant, &bytes)?;
                    return Ok(Plan::new(
                        ToolResult::success(format!(
                            "Artifact {digest} was already stored; nothing changed."
                        ))
                        .artifact(digest),
                    ));
                }
                let result = ToolResult::success(format!(
                    "Stored artifact {digest} ({} bytes).",
                    bytes.len()
                ))
                .artifact(digest.clone())
                .next("Reference it from a revision with create_revision.");
                Plan {
                    kinds: vec![EventKind::ArtifactAdded {
                        artifact: digest,
                        size: bytes.len() as u64,
                        media_type,
                        name,
                    }],
                    store: vec![bytes],
                    copy_artifacts: Vec::new(),
                    result,
                }
            }
            Command::CreateRevision {
                part,
                parent,
                artifacts,
                material,
                quantity,
                units,
            } => {
                let content = RevisionContent {
                    part,
                    parent,
                    artifacts,
                    material,
                    quantity,
                    units,
                };
                let revision = content.id()?;
                let mut result = ToolResult::success(format!(
                    "Created revision {revision} of part {}.",
                    content.part
                ))
                .meta("revision", revision.as_str())
                .meta("part", content.part.as_str());
                result.artifacts = content.artifacts.values().cloned().collect();
                Plan::new(result).event(EventKind::RevisionCreated { revision, content })
            }
            Command::AddRequirement { content } => {
                self.check_source(context, state, &content.source)?;
                if content.feature.is_some() {
                    check_measure_stated(&content.requirement)?;
                }
                let requirement = content.id()?;
                let result = ToolResult::success(format!(
                    "Recorded requirement {requirement} on part {}, unconfirmed.",
                    content.part
                ))
                .meta("requirement", requirement.as_str())
                .next(
                    "A person confirms it with confirm_requirement before it is treated as fact.",
                );
                Plan::new(result).event(EventKind::RequirementAdded {
                    requirement,
                    content,
                })
            }
            Command::ConfirmRequirement {
                requirement,
                feature,
            } => {
                if let (Some(_), Some(record)) = (&feature, state.requirements.get(&requirement)) {
                    check_measure_stated(&record.content.requirement)?;
                }
                let result = ToolResult::success(format!(
                    "{} confirmed requirement {requirement}{}.",
                    context.actor,
                    feature
                        .as_deref()
                        .map(|feature| format!(" for feature {feature}"))
                        .unwrap_or_default()
                ))
                .meta("requirement", requirement.as_str());
                Plan::new(result).event(EventKind::RequirementConfirmed {
                    requirement,
                    feature,
                })
            }
            Command::RaiseQuestion { content } => {
                self.check_source(context, state, &content.source)?;
                let question = content.id()?;
                let result = ToolResult::success(format!(
                    "Raised question {question} on part {}.",
                    content.part
                ))
                .meta("question", question.as_str())
                .next("A person answers it with answer_question.");
                Plan::new(result).event(EventKind::QuestionRaised { question, content })
            }
            Command::AnswerQuestion { question, answer } => {
                let result = ToolResult::success(format!("Answered question {question}."))
                    .meta("question", question.as_str())
                    .next("Record what the answer requires with add_requirement.");
                Plan::new(result).event(EventKind::QuestionAnswered { question, answer })
            }
            Command::ReadIntake { part, artifact } => {
                self.plan_intake(context, state, part, artifact)?
            }
            Command::InspectGeometry {
                revision,
                role,
                cross_check,
            } => self.plan_inspect(context, state, revision, role, cross_check)?,
            Command::SummarizeGeometry { revision } => {
                self.plan_geometry_summary(context, state, revision)?
            }
            Command::RenderGeometry { revision, role } => {
                let worker = self.worker()?;
                let (input_digest, media_type, unit, bytes) =
                    self.revision_file(context, state, &revision, &role)?;
                let svg = worker.render(&GeometryInput {
                    media_type: &media_type,
                    bytes: &bytes,
                    declared_unit: unit,
                })?;
                let mut plan = Plan::new(ToolResult::success(""));
                let digest =
                    plan.add_artifact(state, svg, "image/svg+xml", &format!("{role}-render.svg"));
                let mut result = ToolResult::success(format!(
                    "Rendered the {role} file of revision {revision} as {digest}."
                ))
                .artifact(digest.clone())
                .meta("render", digest.as_str())
                .meta("input", input_digest.as_str());
                result.findings.push(
                    "A render is for looking at only; it is not evidence that the geometry is right."
                        .to_owned(),
                );
                plan.result = result;
                plan
            }
            Command::CheckRequirements { revision } => {
                self.plan_requirements(context, state, revision)?
            }
            Command::Research(ResearchCommand::RecordStockTrial(mut stock)) => {
                let bytes = std::mem::take(&mut stock.evidence_bytes);
                let mut plan = Plan::new(ToolResult::success(""));
                let digest = plan.add_artifact(
                    state,
                    bytes,
                    crate::research::stock_model::MEDIA_TYPE,
                    crate::research::stock_model::EVIDENCE_NAME,
                );
                stock.evidence = digest;
                let (record, result) = state
                    .research
                    .plan(ResearchCommand::RecordStockTrial(stock))?;
                plan.result = result;
                plan.kinds.push(EventKind::Research { record });
                plan
            }
            Command::Research(command) => {
                let (record, result) = state.research.plan(command)?;
                Plan::new(result).event(EventKind::Research { record })
            }
            Command::Ledger(command) => {
                let ledger = state.ledger.plan(command)?;
                let mut plan = Plan::new(ledger.result);
                if let Some(bytes) = ledger.receipt {
                    if state.artifacts.contains_key(&Digest::of(&bytes)) {
                        plan.store.push(bytes);
                    } else {
                        plan.add_artifact(state, bytes, "application/json", "run-receipt.json");
                    }
                }
                plan.event(EventKind::Ledger {
                    record: ledger.record,
                })
            }
            Command::Product(command) => {
                if context.role != Role::Staff
                    && !matches!(
                        &command,
                        ProductCommand::Design(
                            DesignCommand::Context { .. }
                                | DesignCommand::Preflight(_)
                                | DesignCommand::Propose(_)
                                | DesignCommand::Changes { .. }
                        )
                    )
                {
                    return Err(Error::invalid(
                        "product command",
                        "product development is open to staff only",
                    ));
                }
                let command = match command {
                    ProductCommand::Design(design) => {
                        if via_gateway && matches!(design, DesignCommand::Adopt { .. }) {
                            return Err(Error::invalid(
                                "design adoption",
                                "only a named person on the hub can adopt a design proposal with lsh",
                            ));
                        }
                        if (via_gateway || context.role == Role::Customer)
                            && match &design {
                                DesignCommand::Preflight(_)
                                | DesignCommand::Propose(_)
                                | DesignCommand::Rebuild { .. } => true,
                                DesignCommand::Submit(input) => {
                                    matches!(
                                        input.source,
                                        crate::design::SourceInput::Script { .. }
                                    )
                                }
                                _ => false,
                            }
                            && !self
                                .design
                                .as_ref()
                                .is_some_and(|worker| worker.id().sandboxed)
                        {
                            return Err(Error::invalid(
                                "design worker",
                                "this command requires a configured sandboxed design worker",
                            ));
                        }
                        if let DesignCommand::Submit(input) = &design {
                            // Refused before the worker runs: design autonomy D0.
                            state.products.agent_may_submit(
                                &context.actor,
                                input.outputs.values(),
                                state,
                            )?;
                        }
                        return self.plan_design(context, state, shop, design, now_ms);
                    }
                    ProductCommand::Autonomy(AutonomyCommand::RecordSuiteRun { report }) => {
                        // The hub reads the stored report itself; the caller states nothing.
                        // Too large a report is refused before it is read.
                        if state.artifacts.get(&report).is_some_and(|info| {
                            info.size > crate::autonomy::MAX_REPORT_BYTES as u64
                        }) {
                            return Err(Error::invalid(
                                "suite report",
                                format!(
                                    "it is larger than {} bytes",
                                    crate::autonomy::MAX_REPORT_BYTES
                                ),
                            ));
                        }
                        let bytes = self.stored_report(context, state, &report)?;
                        let (records, result) =
                            state
                                .products
                                .plan_suite_run(&context.actor, report, &bytes)?;
                        return Ok(Plan::new(result).product_events(records));
                    }
                    ProductCommand::Assembly(assembly) => {
                        return self.plan_assembly(context, state, shop, assembly, now_ms);
                    }
                    ProductCommand::Verify(VerificationCommand::RecordStructural {
                        product_revision,
                        report,
                    }) => {
                        // The hub reads the stored report itself; the caller states nothing.
                        let bytes = self.stored_report(context, state, &report)?;
                        let (records, result) =
                            state
                                .products
                                .plan_structural(product_revision, report, &bytes)?;
                        return Ok(Plan::new(result).product_events(records));
                    }
                    other => other,
                };
                let env = self.product_env(context, state, shop, command.reads_quotes(), now_ms)?;
                let command = match command {
                    ProductCommand::Study(study) => {
                        let (records, result, packet) =
                            state.products.plan_study(study, state, &env)?;
                        let mut plan = Plan::new(result);
                        if let Some(bytes) = packet {
                            plan.add_artifact(state, bytes, "text/markdown", "review-packet.md");
                        }
                        return Ok(plan.product_events(records));
                    }
                    other => other,
                };
                let capture = command
                    .capture()
                    .map(|(bytes, media_type)| (bytes.to_vec(), media_type.to_owned()));
                let (record, result) = state.products.plan(command, state, &env)?;
                let mut plan = Plan::new(result);
                if let Some((bytes, media_type)) = capture {
                    plan.add_artifact(state, bytes, &media_type, "listing-capture");
                }
                plan.product_events(record)
            }
            Command::DeclareMachineProfile { content } => {
                self.plan_declare_profile(context, state, content)?
            }
            Command::DeclarePriceBook { content } => {
                self.plan_declare_price_book(context, state, content)?
            }
            Command::CheckDfm { revision } => self.plan_dfm(context, state, shop, revision)?,
            Command::ProposeOptions { revision } => {
                self.plan_options(context, state, shop, revision)?
            }
            Command::RequestQuote {
                revision,
                quantity,
                service_tier,
            } => self.plan_quote(
                context,
                state,
                shop,
                revision,
                quantity,
                service_tier,
                now_ms,
            )?,
            Command::PreflightPart {
                bytes,
                media_type,
                material,
                quantity,
                declared_unit,
            } => self.plan_preflight_part(
                shop,
                bytes,
                media_type,
                material,
                quantity,
                declared_unit,
                now_ms,
            )?,
            Command::SubmitQuote {
                idempotency_key,
                part,
                name,
                bytes,
                media_type,
                file_name,
                material,
                quantity,
                declared_unit,
                service_tier,
            } => self.plan_submit_quote(
                context,
                state,
                shop,
                idempotency_key,
                submission_request
                    .ok_or_else(|| Error::invalid("quote submission", "missing request digest"))?,
                part,
                name,
                bytes,
                media_type,
                file_name,
                material,
                quantity,
                declared_unit,
                service_tier,
                now_ms,
            )?,
            Command::GetQuote { quote } => self.plan_get_quote(state, shop, &quote, now_ms)?,
            Command::CompareQuotes { a, b } => {
                self.plan_compare_quotes(state, shop, &a, &b, now_ms)?
            }
            Command::GetCapabilities => self.plan_capabilities(shop)?,
            Command::RegisterPersonKey {
                public_key,
                person,
                recovery_key,
                no_recovery,
            } => person_keys::plan_register(
                context,
                state,
                person_keys::Register {
                    person,
                    public_key,
                    recovery_key,
                    alone: no_recovery,
                },
            )?,
            Command::RevokePersonKey { person, key } => {
                person_keys::plan_revoke(context, state, person, key)?
            }
            Command::PersonKeys => person_keys::plan_list(state),
            Command::Order(command) => {
                self.plan_order(context, state, shop, command, now_ms, via_gateway)?
            }
            Command::Auth(command) => {
                self.plan_auth(context, state, command, now_ms, via_gateway)?
            }
            Command::Job(command) => {
                if context.role != Role::Staff {
                    return Ok(Plan::new(job_commands::staff_only()));
                }
                self.plan_job(context, state, shop, command)?
            }
            Command::Tooling(command) => {
                // The shop's own records: staff only, like the R&D harness.
                if context.role != Role::Staff {
                    return Ok(Plan::new(ToolResult::refusal(
                        "Tool management is staff-only.",
                        "Ask an authorised staff member to run it.",
                    )));
                }
                let overview = matches!(command, ToolingCommand::Overview);
                let (records, mut result) = state.tooling.plan(command, &state.tooling_env())?;
                if overview {
                    self.add_form_materials(context, state, &mut result)?;
                }
                let mut plan = Plan::new(result);
                plan.kinds.extend(
                    records
                        .into_iter()
                        .map(|record| EventKind::Tooling { record }),
                );
                plan
            }
        })
    }

    fn worker(&self) -> Result<&dyn GeometryWorker> {
        note_worker_call();
        self.geometry
            .as_deref()
            .ok_or_else(|| Error::invalid("hub", "it has no geometry worker"))
    }

    /// A source must quote its artifact exactly, and a statement must be the
    /// actor's own.
    fn check_source(&self, context: &Context, state: &TenantState, source: &Source) -> Result<()> {
        match source {
            Source::Artifact { artifact, .. } => {
                if !state.artifacts.contains_key(artifact) {
                    return Err(Error::not_found("artifact", artifact));
                }
                source.check_quote(&self.artifacts.get(&context.tenant, artifact)?)
            }
            Source::Stated { by, .. } if by != &context.actor => Err(Error::invalid(
                "source",
                format!("{} cannot record a statement as {by}", context.actor),
            )),
            Source::Stated { .. } => Ok(()),
        }
    }

    fn revision_file(
        &self,
        context: &Context,
        state: &TenantState,
        revision: &Digest,
        role: &str,
    ) -> Result<(Digest, String, Option<LengthUnit>, Vec<u8>)> {
        let content = state
            .revisions
            .get(revision)
            .ok_or_else(|| Error::not_found("revision", revision))?;
        let digest = content
            .artifacts
            .get(role)
            .ok_or_else(|| Error::not_found("artifact role", format!("{role} of {revision}")))?;
        let info = state
            .artifacts
            .get(digest)
            .ok_or_else(|| Error::not_found("artifact", digest))?;
        let bytes = self.artifacts.get(&context.tenant, digest)?;
        Ok((
            digest.clone(),
            info.media_type.clone(),
            content.units.get(role).copied(),
            bytes,
        ))
    }

    fn plan_intake(
        &self,
        context: &Context,
        state: &TenantState,
        part: PartId,
        artifact: Digest,
    ) -> Result<Plan> {
        if !state.parts.contains_key(&part) {
            return Err(Error::not_found("part", &part));
        }
        if !state.artifacts.contains_key(&artifact) {
            return Err(Error::not_found("artifact", &artifact));
        }
        let bytes = self.artifacts.get(&context.tenant, &artifact)?;
        let mut plan = Plan::new(ToolResult::success(""));
        let mut requirements = Vec::new();
        let mut questions = Vec::new();
        for proposal in intake::read(&part, &artifact, &bytes)? {
            match proposal {
                Proposal::Requirement(content) => {
                    let id = content.id()?;
                    if !state.requirements.contains_key(&id) && !requirements.contains(&id) {
                        requirements.push(id.clone());
                        plan.kinds.push(EventKind::RequirementAdded {
                            requirement: id,
                            content,
                        });
                    }
                }
                Proposal::Question(content) => {
                    let id = content.id()?;
                    if !state.questions.contains_key(&id) && !questions.contains(&id) {
                        questions.push(id.clone());
                        plan.kinds.push(EventKind::QuestionRaised {
                            question: id,
                            content,
                        });
                    }
                }
            }
        }
        let mut result = ToolResult::success(format!(
            "Read {} new requirements and {} new questions for part {part} from {artifact}.",
            requirements.len(),
            questions.len()
        ))
        .artifact(artifact)
        .meta(
            "requirements",
            requirements.iter().map(Digest::as_str).collect::<Vec<_>>(),
        )
        .meta(
            "questions",
            questions.iter().map(Digest::as_str).collect::<Vec<_>>(),
        );
        if !requirements.is_empty() {
            result = result.next(
                "Each requirement is unconfirmed until a person confirms it with confirm_requirement.",
            );
        }
        if !questions.is_empty() {
            result.findings.push(format!(
                "{} lines could not be read with certainty and are open questions.",
                questions.len()
            ));
            result = result.next("Ask a person to answer the open questions with answer_question.");
        }
        plan.result = result;
        Ok(plan)
    }

    fn plan_inspect(
        &self,
        context: &Context,
        state: &TenantState,
        revision: Digest,
        role: String,
        cross_check: Option<String>,
    ) -> Result<Plan> {
        let worker = self.worker()?;
        let inspect = |role: &str| -> Result<(Digest, GeometryReport)> {
            let (digest, media_type, unit, bytes) =
                self.revision_file(context, state, &revision, role)?;
            let report = worker.inspect(&GeometryInput {
                media_type: &media_type,
                bytes: &bytes,
                declared_unit: unit,
            })?;
            Ok((digest, report))
        };
        let (primary_input, primary) = inspect(&role)?;
        let mut inputs = vec![primary_input];
        let mut findings = primary.findings.clone();
        let mut differences = Vec::new();
        let second = match &cross_check {
            Some(second_role) => {
                let (second_input, second) = inspect(second_role)?;
                if inputs.contains(&second_input) {
                    return Err(Error::invalid(
                        "cross_check",
                        format!("{second_role} is the same file as {role}; name a different file of the same part"),
                    ));
                }
                inputs.push(second_input);
                if second.method == primary.method {
                    differences.push(format!(
                        "both files were measured by {}, so the check is not independent",
                        primary.method
                    ));
                }
                findings.extend(
                    second
                        .findings
                        .iter()
                        .map(|finding| format!("{second_role}: {finding}")),
                );
                match (&primary.measurements, &second.measurements) {
                    (Some(a), Some(b)) => {
                        differences.extend(a.compare(
                            b,
                            CROSS_CHECK_RELATIVE,
                            CROSS_CHECK_ABSOLUTE_MM,
                        ));
                    }
                    _ => differences.push("one of the two methods gave no measurements".to_owned()),
                }
                Some(second)
            }
            None => {
                findings.push(
                    "Measured by one method only; inspect again with a cross_check file before relying on the numbers."
                        .to_owned(),
                );
                None
            }
        };
        findings.extend(
            differences
                .iter()
                .map(|difference| format!("The two methods disagree: {difference}.")),
        );
        let passed = primary.valid
            && primary.measurements.is_some()
            && second.as_ref().is_none_or(|second| second.valid)
            && differences.is_empty();
        let report = InspectionReport {
            primary: primary.clone(),
            second,
            differences,
            relative_tolerance: CROSS_CHECK_RELATIVE,
            absolute_tolerance_mm: CROSS_CHECK_ABSOLUTE_MM,
        };
        let mut plan = Plan::new(ToolResult::success(""));
        let report_digest = plan.add_artifact(
            state,
            serde_json::to_vec_pretty(&report)?,
            "application/json",
            &format!("{role}-inspection.json"),
        );
        let content = EvidenceContent {
            revision: revision.clone(),
            check: INSPECT_CHECK.to_owned(),
            worker: worker.name().to_owned(),
            worker_version: worker.version().to_owned(),
            inputs,
            report: report_digest.clone(),
            passed,
            findings: findings.clone(),
            features: primary.features.iter().map(|f| f.id.clone()).collect(),
            unchecked: Vec::new(),
        };
        let evidence = content.id()?;
        let summary = match (&primary.measurements, passed) {
            (Some(m), true) => format!(
                "The {role} file of revision {revision} is valid: volume {:.3} mm3, area {:.3} mm2, {} features.",
                m.volume_mm3, m.area_mm2, primary.features.len()
            ),
            _ => format!("The {role} file of revision {revision} did not pass inspection."),
        };
        let mut result = ToolResult::success(summary)
            .artifact(report_digest)
            .meta("evidence", evidence.as_str())
            .meta("passed", passed)
            .meta("measurements", serde_json::to_value(&primary.measurements)?)
            .meta("features", serde_json::to_value(&primary.features)?)
            .meta(
                "thin_sections",
                serde_json::to_value(&primary.thin_sections)?,
            );
        result.findings = findings;
        result = if passed {
            result.next("Tie requirements to features with confirm_requirement, then run check_requirements.")
        } else {
            result.next("Fix the model or the declared units and inspect again.")
        };
        plan.result = result;
        plan.kinds
            .push(EventKind::EvidenceRecorded { evidence, content });
        Ok(plan)
    }

    fn plan_geometry_summary(
        &self,
        context: &Context,
        state: &TenantState,
        revision: Digest,
    ) -> Result<Plan> {
        if !state.revisions.contains_key(&revision) {
            return Err(Error::not_found("revision", &revision));
        }
        let Some(inspection) = state.latest_check(&revision, INSPECT_CHECK) else {
            return Ok(Plan::new(ToolResult::refusal(
                format!("Revision {revision} has no geometry inspection."),
                "Run geometry.inspect for the revision first.",
            )));
        };
        let report: InspectionReport =
            serde_json::from_slice(&self.artifacts.get(&context.tenant, &inspection.report)?)?;
        let mut result = ToolResult::success(format!(
            "Latest geometry inspection of revision {revision}."
        ))
        .artifact(inspection.report.clone())
        .meta("revision", revision.as_str())
        .meta("evidence", inspection.id()?.as_str())
        .meta("passed", inspection.passed)
        .meta(
            "measurements",
            serde_json::to_value(&report.primary.measurements)?,
        )
        .meta("features", serde_json::to_value(&report.primary.features)?)
        .meta("report", serde_json::to_value(report)?);
        result.findings.clone_from(&inspection.findings);
        Ok(Plan::new(result))
    }

    fn plan_requirements(
        &self,
        context: &Context,
        state: &TenantState,
        revision: Digest,
    ) -> Result<Plan> {
        let content = state
            .revisions
            .get(&revision)
            .ok_or_else(|| Error::not_found("revision", &revision))?;
        let inspection = state
            .latest_check(&revision, INSPECT_CHECK)
            .filter(|inspection| inspection.passed)
            .ok_or_else(|| {
                Error::invalid(
                    "revision",
                    format!(
                        "the latest geometry inspection of {revision} did not pass, or there is none; run inspect_geometry first"
                    ),
                )
            })?;
        let report: InspectionReport =
            serde_json::from_slice(&self.artifacts.get(&context.tenant, &inspection.report)?)?;
        let mut outcomes = Vec::new();
        let mut all_met = true;
        // What the hub can never check, and whether anything else is not met.
        let mut never = Vec::new();
        let mut blocked = false;
        for (id, record) in state.requirements_of(&content.part) {
            let (status, detail) = requirement_outcome(record, content, &report.primary);
            if status != "met" {
                all_met = false;
            }
            let confirmed = record.confirmed_by.is_some();
            if !confirmed {
                all_met = false;
            }
            if status != "met" && confirmed {
                if let Some(what) = never_checkable(record, content) {
                    never.push(format!("{what} (requirement {}): {detail}", id.as_str()));
                } else {
                    blocked = true;
                }
            } else if !confirmed {
                blocked = true;
            }
            outcomes.push(json!({
                "requirement": id.as_str(),
                "confirmed": confirmed,
                "status": status,
                "detail": detail,
            }));
        }
        let open: Vec<&str> = state
            .open_questions(&content.part)
            .map(|(id, _)| id.as_str())
            .collect();
        let passed = all_met && open.is_empty() && !outcomes.is_empty();
        let mut findings: Vec<String> = outcomes
            .iter()
            .filter(|o| o["status"] != "met" || o["confirmed"] == false)
            .map(|o| {
                format!(
                    "Requirement {}{}: {}",
                    o["requirement"].as_str().unwrap_or_default(),
                    if o["confirmed"] == true {
                        ""
                    } else {
                        " (unconfirmed)"
                    },
                    o["detail"].as_str().unwrap_or_default()
                )
            })
            .collect();
        if !open.is_empty() {
            findings.push(format!(
                "{} questions about the part are still open.",
                open.len()
            ));
        }
        if outcomes.is_empty() {
            findings.push("The part has no requirements to check.".to_owned());
            never.push("The part has no requirements to check.".to_owned());
        }
        let unchecked = if passed || blocked || !open.is_empty() {
            Vec::new()
        } else {
            never
        };
        let mut plan = Plan::new(ToolResult::success(""));
        let report_digest = plan.add_artifact(
            state,
            serde_json::to_vec_pretty(&json!({
                "revision": revision.as_str(),
                "inspection": inspection.report.as_str(),
                "inspection_evidence": inspection.id()?,
                "outcomes": outcomes,
                "open_questions": open,
            }))?,
            "application/json",
            "requirements-check.json",
        );
        let evidence_content = EvidenceContent {
            revision: revision.clone(),
            check: REQUIREMENTS_CHECK.to_owned(),
            worker: "harness-core".to_owned(),
            worker_version: env!("CARGO_PKG_VERSION").to_owned(),
            inputs: vec![inspection.report.clone()],
            report: report_digest.clone(),
            passed,
            findings: findings.clone(),
            features: Vec::new(),
            unchecked,
        };
        let evidence = evidence_content.id()?;
        let mut result = ToolResult::success(if passed {
            format!(
                "Revision {revision} meets every confirmed requirement of part {}.",
                content.part
            )
        } else {
            format!(
                "Revision {revision} does not yet meet the requirements of part {}.",
                content.part
            )
        })
        .artifact(report_digest)
        .meta("evidence", evidence.as_str())
        .meta("passed", passed)
        .meta("outcomes", outcomes);
        result.findings = findings;
        if !passed {
            result = result.next(
                "Confirm or correct the requirements, answer the open questions, or change the model, then check again.",
            );
        }
        plan.result = result;
        plan.kinds.push(EventKind::EvidenceRecorded {
            evidence,
            content: evidence_content,
        });
        Ok(plan)
    }
}

/// A dimension tied to a feature must say what it measures, or it could never be checked.
fn check_measure_stated(requirement: &RequirementKind) -> Result<()> {
    match requirement {
        RequirementKind::Dimension { measure: None, .. } => Err(Error::invalid(
            "measure",
            "a dimension tied to a feature must say whether it is a diameter or a length",
        )),
        _ => Ok(()),
    }
}

/// Whether one requirement is met: "met", "not_met" or "unchecked", and why.
/// What `record` is, when the hub can never check it on this revision: a
/// thread, a surface finish, a note, or a quantity on a revision that names
/// none.
fn never_checkable(
    record: &crate::state::RequirementRecord,
    revision: &RevisionContent,
) -> Option<String> {
    match &record.content.requirement {
        RequirementKind::SurfaceFinish { ra_max } => {
            Some(format!("surface finish Ra at most {} mm", ra_max.to_mm()))
        }
        RequirementKind::Thread { designation } => Some(format!("thread {designation}")),
        RequirementKind::Note { .. } => Some("note".to_owned()),
        RequirementKind::Quantity { count } if revision.quantity.is_none() => {
            Some(format!("quantity {count} off"))
        }
        RequirementKind::Quantity { .. }
        | RequirementKind::Dimension { .. }
        | RequirementKind::Material { .. } => None,
    }
}

fn requirement_outcome(
    record: &crate::state::RequirementRecord,
    revision: &RevisionContent,
    geometry: &GeometryReport,
) -> (&'static str, String) {
    let feature = match &record.feature {
        Some(id) => match geometry.features.iter().find(|f| &f.id == id) {
            Some(feature) => Some(feature),
            None => {
                return (
                    "not_met",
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
                        "unchecked",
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
                    "met",
                    format!(
                        "feature {} is {size:.6} mm, within {low:.6} to {high:.6} mm",
                        feature.id
                    ),
                )
            } else {
                (
                    "not_met",
                    format!(
                        "feature {} is {size:.6} mm, outside {low:.6} to {high:.6} mm",
                        feature.id
                    ),
                )
            }
        }
        (RequirementKind::Dimension { .. }, None) => (
            "unchecked",
            "it is not tied to a feature, so it cannot be checked against the geometry".to_owned(),
        ),
        (RequirementKind::Material { spec }, _) => match &revision.material {
            Some(material) if material.trim().eq_ignore_ascii_case(spec.trim()) => {
                ("met", format!("the revision's material is {material}"))
            }
            Some(material) => (
                "not_met",
                format!("the revision's material is {material}, not {spec}"),
            ),
            None => (
                "not_met",
                format!("the revision names no material; {spec} is required"),
            ),
        },
        (RequirementKind::Quantity { count }, _) => match revision.quantity {
            Some(quantity) if quantity == *count => {
                ("met", format!("the revision is for {quantity} off"))
            }
            Some(quantity) => (
                "not_met",
                format!("the revision is for {quantity} off, not {count}"),
            ),
            None => (
                "unchecked",
                format!("the revision names no quantity, so {count} off cannot be checked"),
            ),
        },
        (
            RequirementKind::SurfaceFinish { .. }
            | RequirementKind::Thread { .. }
            | RequirementKind::Note { .. },
            _,
        ) => (
            "unchecked",
            "the geometry does not carry this; it is checked at planning or inspection".to_owned(),
        ),
    }
}

/// The standard result for a command that was refused.
pub fn refusal(error: &Error) -> ToolResult {
    let hint = match error {
        Error::Invalid { .. } => "Correct the input and send the command again. Nothing was changed.",
        Error::NotFound { .. } => {
            "Check the identifier, or create the missing record first. Nothing was changed."
        }
        Error::DamagedArtifact { .. } | Error::DamagedLog { .. } => {
            "Stored data has been altered or is incomplete. Stop and ask a person to restore it from backup; do not retry."
        }
        Error::ShopQueueProjection(_) => {
            "The order change is already recorded. Retry the same command to reconcile the shop queue; do not create a new order."
        }
        Error::Io(_) | Error::Json(_) => {
            "Storage failed. Run verify to see what was recorded before trying again."
        }
    };
    ToolResult::refusal(format!("Refused: {error}."), hint)
}
