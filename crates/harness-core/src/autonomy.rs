//! Design classes, design autonomy levels and product task suite results.
//!
//! A design class is declared as data. Each class has a level from D0
//! (Assist) to D4 (Develop) that says what an agent may do without a person
//! on the products assigned to it. A class starts at D0 or D1. It moves up
//! one level at a time, only when a named person sets it and names a recorded
//! suite run that qualifies, and it drops to D1 on its own when the versions
//! in force change or a serious finding is recorded after that run. The
//! effective level is computed, never stored. See
//! `docs/19-product-development.md`, "Design autonomy".
//!
//! The hub cannot tell a person from an agent. For this module an actor who
//! is not a named approver in the sourcing policy is treated as an agent.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::ids::{ActorId, DesignClassId, Digest, PartId, ProductId};
use crate::product::{Decimal, Item, ProductEvent, ProductState};
use crate::result::ToolResult;
use crate::state::{check_text, statement, TenantState, MAX_FIELD_LEN};
use crate::verification::Signed;

/// The schema name a suite report must carry.
pub const SUITE_SCHEMA: &str = "lightspeed.product-suite.v1";
/// Most tasks one suite report may hold.
pub const MAX_TASKS: usize = 256;
/// Most failed gates one task may list.
pub const MAX_FAILED_GATES: usize = 64;
/// Most entries in a report's tools or budgets.
pub const MAX_ENTRIES: usize = 64;
/// Largest suite report the hub reads.
pub const MAX_REPORT_BYTES: usize = 1024 * 1024;

/// What an agent may do without a person, per design class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DesignLevel {
    /// Assist: answer, inspect and propose. A person makes every design change.
    D0,
    /// Draft: submit candidates. A person reviews each before any baseline.
    D1,
    /// Explore: run whole studies unattended within budget.
    D2,
    /// Iterate: pass `concept` and `prototype` when nothing is missing.
    D3,
    /// Develop: recorded; it changes nothing further in the hub yet.
    D4,
}

impl DesignLevel {
    pub const ALL: [Self; 5] = [Self::D0, Self::D1, Self::D2, Self::D3, Self::D4];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::D0 => "D0",
            Self::D1 => "D1",
            Self::D2 => "D2",
            Self::D3 => "D3",
            Self::D4 => "D4",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::D0 => "Assist",
            Self::D1 => "Draft",
            Self::D2 => "Explore",
            Self::D3 => "Iterate",
            Self::D4 => "Develop",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|level| level.as_str().eq_ignore_ascii_case(text.trim()))
            .ok_or_else(|| {
                Error::invalid(
                    "design level",
                    format!("{text} is not D0, D1, D2, D3 or D4"),
                )
            })
    }

    fn next(self) -> Option<Self> {
        match self {
            Self::D0 => Some(Self::D1),
            Self::D1 => Some(Self::D2),
            Self::D2 => Some(Self::D3),
            Self::D3 => Some(Self::D4),
            Self::D4 => None,
        }
    }

    fn label(self) -> String {
        format!("{} {}", self.as_str(), self.name())
    }
}

/// The model, harness and skills in use. Plain text: the hub compares them exactly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Versions {
    pub model: String,
    pub harness: String,
    pub skills: String,
}

impl Versions {
    fn validate(&self) -> Result<()> {
        for (what, value) in [
            ("model version", &self.model),
            ("harness version", &self.harness),
            ("skills version", &self.skills),
        ] {
            check_text(what, value, MAX_FIELD_LEN)?;
        }
        Ok(())
    }
}

/// One task's result in a suite report.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuiteTask {
    pub task: String,
    /// The level a pass on this task is evidence for.
    pub level: DesignLevel,
    pub passed: bool,
    /// From 0 to 1, as an exact decimal. Zero when any gate failed.
    pub score: Decimal,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_gates: Vec<String>,
}

/// A suite report as the runner writes it. The hub reads it from the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuiteReport {
    pub schema: String,
    pub class: DesignClassId,
    /// Which agent ran the suite, as the runner names it.
    pub agent: String,
    pub versions: Versions,
    /// Tool names and versions the agent was given.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, String>,
    pub seed: u64,
    /// Budgets by name, as whole numbers.
    pub budgets: BTreeMap<String, u64>,
    pub tasks: Vec<SuiteTask>,
}

impl SuiteReport {
    /// Reads and checks a stored report.
    pub fn read(bytes: &[u8]) -> Result<Self> {
        if crate::rules::over(bytes.len(), MAX_REPORT_BYTES) {
            return Err(Error::invalid(
                "suite report",
                format!("it is larger than {MAX_REPORT_BYTES} bytes"),
            ));
        }
        let report: Self = serde_json::from_slice(bytes).map_err(|error| {
            Error::invalid(
                "suite report",
                format!("it is not a suite report of schema {SUITE_SCHEMA}: {error}"),
            )
        })?;
        report.validate()?;
        Ok(report)
    }

    pub fn validate(&self) -> Result<()> {
        if self.schema != SUITE_SCHEMA {
            return Err(Error::invalid(
                "suite report",
                format!("its schema is {}, not {SUITE_SCHEMA}", self.schema),
            ));
        }
        check_text("suite report agent", &self.agent, MAX_FIELD_LEN)?;
        self.versions.validate()?;
        if crate::rules::over(self.tools.len(), MAX_ENTRIES)
            || crate::rules::over(self.budgets.len(), MAX_ENTRIES)
        {
            return Err(Error::invalid(
                "suite report",
                format!("give at most {MAX_ENTRIES} tools and {MAX_ENTRIES} budgets"),
            ));
        }
        for (name, version) in &self.tools {
            check_text("tool name", name, MAX_FIELD_LEN)?;
            check_text("tool version", version, MAX_FIELD_LEN)?;
        }
        if self.budgets.is_empty() {
            return Err(Error::invalid(
                "suite report",
                "it states no budget; a result without its budgets cannot be compared",
            ));
        }
        for name in self.budgets.keys() {
            check_text("budget name", name, MAX_FIELD_LEN)?;
        }
        if self.tasks.is_empty() || crate::rules::over(self.tasks.len(), MAX_TASKS) {
            return Err(Error::invalid(
                "suite report",
                format!("give 1 to {MAX_TASKS} tasks"),
            ));
        }
        let mut seen = BTreeSet::new();
        let one: u64 = 1_000_000;
        for task in &self.tasks {
            check_text("task id", &task.task, MAX_FIELD_LEN)?;
            if !seen.insert(task.task.as_str()) {
                return Err(Error::invalid(
                    "suite report",
                    format!("task {} is listed more than once", task.task),
                ));
            }
            if task.score.micro() > one {
                return Err(Error::invalid(
                    "suite report",
                    format!("task {} has a score above 1", task.task),
                ));
            }
            if crate::rules::over(task.failed_gates.len(), MAX_FAILED_GATES) {
                return Err(Error::invalid(
                    "suite report",
                    format!(
                        "task {} lists more than {MAX_FAILED_GATES} failed gates",
                        task.task
                    ),
                ));
            }
            for gate in &task.failed_gates {
                check_text("failed gate", gate, MAX_FIELD_LEN)?;
            }
            if !task.failed_gates.is_empty() && (task.passed || task.score.micro() != 0) {
                return Err(Error::invalid(
                    "suite report",
                    format!(
                        "task {} has a failed gate, so it cannot pass and its score must be 0",
                        task.task
                    ),
                ));
            }
            if !task.passed && task.score.micro() == one {
                return Err(Error::invalid(
                    "suite report",
                    format!("task {} failed but has a full score", task.task),
                ));
            }
        }
        Ok(())
    }

    /// The highest level this report qualifies a class for: every task at
    /// that level or below passed, and at least one task is at that level.
    pub fn qualifies_for(&self) -> Option<DesignLevel> {
        DesignLevel::ALL
            .into_iter()
            .filter(|level| self.qualifies(*level).is_ok())
            .max()
    }

    /// Whether this report is evidence for `level`, or why not.
    fn qualifies(&self, level: DesignLevel) -> std::result::Result<(), String> {
        self.failed_at_or_below(level)?;
        if !self.tasks.iter().any(|task| task.level == level) {
            return Err(format!(
                "it has no task that qualifies for {}",
                level.as_str()
            ));
        }
        Ok(())
    }

    /// Whether this report failed a task at `level` or below, and which. A
    /// report with no task at a level says nothing against it.
    fn failed_at_or_below(&self, level: DesignLevel) -> std::result::Result<(), String> {
        let failed: Vec<&str> = self
            .tasks
            .iter()
            .filter(|task| task.level <= level && !task.passed)
            .map(|task| task.task.as_str())
            .collect();
        if !failed.is_empty() {
            return Err(format!(
                "it failed task(s) that qualify for {} or below: {}",
                level.as_str(),
                failed.join(", ")
            ));
        }
        Ok(())
    }

    fn passed_count(&self) -> usize {
        self.tasks.iter().filter(|task| task.passed).count()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassContent {
    pub statement: String,
    /// The level the class starts at: D0 or D1.
    pub level: DesignLevel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "autonomy_event", rename_all = "snake_case")]
pub enum AutonomyEvent {
    ClassDeclared {
        class: DesignClassId,
        content: ClassContent,
    },
    Assigned {
        product: ProductId,
        class: DesignClassId,
    },
    VersionsDeclared {
        versions: Versions,
    },
    /// The hub read the stored report and records what it says.
    SuiteRecorded {
        report: Digest,
        content: SuiteReport,
    },
    /// A named person sets a class's level. A raise names the suite run it
    /// rests on; a lowering gives a reason.
    LevelSet {
        class: DesignClassId,
        level: DesignLevel,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<Digest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    FindingRecorded {
        class: DesignClassId,
        product_revision: Digest,
        statement: String,
    },
    /// A named person sets the highest level any class may reach.
    CeilingSet {
        level: DesignLevel,
        reason: String,
    },
}

impl AutonomyEvent {
    pub fn artifact(&self) -> Option<&Digest> {
        match self {
            Self::SuiteRecorded { report, .. } => Some(report),
            _ => None,
        }
    }

    /// Whether only a named person may record it.
    fn needs_person(&self) -> Option<&'static str> {
        match self {
            Self::SuiteRecorded { .. } => None,
            Self::ClassDeclared { .. } => Some("declare a design class"),
            Self::Assigned { .. } => Some("assign a product to a design class"),
            Self::VersionsDeclared { .. } => Some("declare the versions in force"),
            Self::LevelSet { .. } => Some("set a design class's level"),
            Self::FindingRecorded { .. } => Some("record a serious finding"),
            Self::CeilingSet { .. } => Some("set the autonomy ceiling"),
        }
    }
}

/// The product events only a named person may record, with the action a
/// refusal names. Checked by `check_actor`, which runs first for every event,
/// both in the commit trial before anything is written and on replay, so a
/// log signed by an agent cannot make these decisions. This table is the one
/// source of the rule; three planning arms (items received, an assumption
/// answered, a gate finding accepted) and a witnessed demonstration also
/// refuse earlier so that the approver refusal comes before their other
/// checks. `products` is the state before the event.
fn needs_person(record: &ProductEvent, products: &ProductState) -> Option<&'static str> {
    use crate::assembly::AssemblyEvent;
    use crate::build::BuildEvent;
    use crate::gate::GateEvent;
    use crate::lots::UnitEvent;
    use crate::sourcing::SourcingEvent;
    use crate::study::StudyEvent;
    use crate::verification::{Method, VerificationEvent};
    match record {
        ProductEvent::Autonomy { record } => record.needs_person(),
        ProductEvent::Build { record } => match record {
            BuildEvent::Finished { .. } => Some("finish a build"),
            // Only "received" and "made" say that items are in hand.
            BuildEvent::StatusSet { status, .. } if status.is_done() => {
                Some("mark a line received or made")
            }
            BuildEvent::Units {
                record: UnitEvent::Received { .. },
            } => Some("record that items arrived"),
            BuildEvent::Units {
                record: UnitEvent::DeliveryCorrected { .. },
            } => Some("correct a delivery"),
            BuildEvent::Units {
                record: UnitEvent::InstallCorrected { .. },
            } => Some("correct an install"),
            BuildEvent::Units {
                record: UnitEvent::AssemblyConfirmed { .. },
            } => Some("confirm an assembly order"),
            _ => None,
        },
        ProductEvent::Verification { record } => match record {
            VerificationEvent::RequirementConfirmed { .. } => Some("confirm a product requirement"),
            VerificationEvent::RequirementWithdrawn { .. } => {
                Some("withdraw a product requirement")
            }
            VerificationEvent::AssumptionAnswered { .. } => Some("answer an assumption"),
            // A witnessed demonstration; a hub check is the hub's own result.
            VerificationEvent::ResultRecorded { content }
                if content.method == Method::Demonstration && !content.by_hub =>
            {
                Some("witness a demonstration")
            }
            _ => None,
        },
        ProductEvent::Gate {
            record: GateEvent::Accepted { .. },
        } => Some("accept a gate finding"),
        ProductEvent::Study {
            record: StudyEvent::Chosen { .. },
        } => Some("choose a finalist"),
        ProductEvent::Sourcing {
            record: SourcingEvent::AlternateApproved { .. },
        } => Some("approve an alternate"),
        ProductEvent::Sourcing {
            record: SourcingEvent::CataloguePreferenceSet { .. },
        } => Some("set a preferred item"),
        // Defining a new interface is open to staff; changing one that
        // checks already rely on is a decision.
        ProductEvent::Assembly {
            record: AssemblyEvent::InterfaceDefined { content },
        } if products.assembly.interfaces.contains_key(&content.key()) => {
            Some("redefine an interface")
        }
        _ => None,
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum AutonomyCommand {
    DeclareClass {
        class: DesignClassId,
        content: ClassContent,
    },
    Assign {
        product: ProductId,
        class: DesignClassId,
    },
    DeclareVersions {
        versions: Versions,
    },
    /// The hub reads the stored suite report itself.
    RecordSuiteRun {
        report: Digest,
    },
    SetLevel {
        class: DesignClassId,
        level: DesignLevel,
        run: Option<Digest>,
        reason: Option<String>,
    },
    RecordFinding {
        class: DesignClassId,
        product_revision: Digest,
        statement: String,
    },
    SetCeiling {
        level: DesignLevel,
        reason: String,
    },
    Show,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelChange {
    pub level: DesignLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub set: Signed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassRecord {
    pub content: ClassContent,
    pub declared: Signed,
    /// The level a named person last set.
    pub level: DesignLevel,
    /// The suite run the level rests on. Kept when the level is lowered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rests_on: Option<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<LevelChange>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuiteRunRecord {
    pub content: SuiteReport,
    /// Position among the runs and findings, in log order.
    pub order: u64,
    pub recorded: Signed,
}

/// Why a suite run no longer stands for a class at a level.
enum Lapse<'a> {
    NoVersions,
    /// The versions in force, which differ from the run's.
    VersionsDiffer(&'a Versions),
    LaterFinding(&'a FindingRecord),
    /// A later run, its record and why it does not qualify the class.
    LaterRun(&'a Digest, &'a SuiteRunRecord, String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingRecord {
    pub class: DesignClassId,
    pub product_revision: Digest,
    pub statement: String,
    pub order: u64,
    pub recorded: Signed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssignmentRecord {
    pub product: ProductId,
    pub class: DesignClassId,
    pub assigned: Signed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionsRecord {
    pub versions: Versions,
    pub declared: Signed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CeilingRecord {
    pub level: DesignLevel,
    pub reason: String,
    pub set: Signed,
}

/// The ceiling when none is recorded: decision 8's default.
pub const DEFAULT_CEILING: DesignLevel = DesignLevel::D2;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutonomyState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub classes: BTreeMap<DesignClassId, ClassRecord>,
    /// The class each product is assigned to now.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assignments: BTreeMap<ProductId, DesignClassId>,
    /// Every assignment, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assignment_history: Vec<AssignmentRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versions: Option<VersionsRecord>,
    /// Suite runs by the digest of their stored report.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runs: BTreeMap<Digest, SuiteRunRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<FindingRecord>,
    /// How many runs and findings have been recorded.
    #[serde(default, skip_serializing_if = "crate::ledger::is_zero")]
    pub order: u64,
    /// The highest level any class may reach. D2 when none is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<CeilingRecord>,
}

/// A class's level as set, and as it counts now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Effective {
    pub set: DesignLevel,
    pub effective: DesignLevel,
    /// Why the effective level is below the set level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl AutonomyState {
    pub fn is_empty(&self) -> bool {
        self.classes.is_empty()
            && self.assignments.is_empty()
            && self.assignment_history.is_empty()
            && self.versions.is_none()
            && self.runs.is_empty()
            && self.findings.is_empty()
            && self.order == 0
            && self.ceiling.is_none()
    }

    /// The highest level any class may reach now.
    pub fn ceiling(&self) -> DesignLevel {
        self.ceiling
            .as_ref()
            .map_or(DEFAULT_CEILING, |record| record.level)
    }

    fn class(&self, class: &DesignClassId) -> Result<&ClassRecord> {
        self.classes
            .get(class)
            .ok_or_else(|| Error::not_found("design class", class))
    }

    fn latest_finding(&self, class: &DesignClassId) -> Option<&FindingRecord> {
        self.findings
            .iter()
            .filter(|finding| &finding.class == class)
            .max_by_key(|finding| finding.order)
    }

    /// The effective level of a class: the set level, capped at D1 when the
    /// versions in force differ from the run it rests on, or a serious
    /// finding was recorded after that run.
    pub fn effective(&self, class: &DesignClassId) -> Option<Effective> {
        let mut found = self.effective_before_ceiling(class)?;
        let ceiling = self.ceiling();
        if found.effective > ceiling {
            found.effective = ceiling;
            found.reason = Some(match &self.ceiling {
                Some(record) => format!(
                    "the tenant's autonomy ceiling is {}, set by {}: {}",
                    ceiling.as_str(),
                    record.set.by,
                    record.reason
                ),
                None => format!(
                    "the tenant's autonomy ceiling is {} (decision 8's default until real builds exist)",
                    ceiling.as_str()
                ),
            });
        }
        Some(found)
    }

    fn effective_before_ceiling(&self, class: &DesignClassId) -> Option<Effective> {
        let record = self.classes.get(class)?;
        let set = record.level;
        if set <= DesignLevel::D1 {
            return Some(Effective {
                set,
                effective: set,
                reason: None,
            });
        }
        let capped = |reason: String| Effective {
            set,
            effective: DesignLevel::D1,
            reason: Some(reason),
        };
        let Some((digest, run)) = record
            .rests_on
            .as_ref()
            .and_then(|digest| Some((digest, self.runs.get(digest)?)))
        else {
            return Some(capped(
                "the level rests on no recorded suite run".to_owned(),
            ));
        };
        let reason = match self.lapse(class, run, set) {
            None => {
                return Some(Effective {
                    set,
                    effective: set,
                    reason: None,
                })
            }
            Some(Lapse::NoVersions) => format!(
                "no versions are declared in force, so suite run {} cannot be matched to them",
                digest.short()
            ),
            Some(Lapse::VersionsDiffer(current)) => format!(
                "the versions in force (model {}, harness {}, skills {}) differ from those of suite run {} (model {}, harness {}, skills {}); run the suite again with the versions in force",
                current.model,
                current.harness,
                current.skills,
                digest.short(),
                run.content.versions.model,
                run.content.versions.harness,
                run.content.versions.skills
            ),
            Some(Lapse::LaterFinding(finding)) => format!(
                "a serious finding was recorded after suite run {}: {}",
                digest.short(),
                finding.statement
            ),
            Some(Lapse::LaterRun(later, found, why)) => format!(
                "suite run {}, recorded by {} after suite run {} with the versions in force, does not qualify the class for {}: {why}; a named person names a qualifying run with autonomy.set_level",
                later.short(),
                found.recorded.by,
                digest.short(),
                set.as_str()
            ),
        };
        Some(capped(reason))
    }

    /// Why suite run `run` no longer stands for `class` at `level`, tested in
    /// this order: no versions are declared in force, the versions in force
    /// differ from the run's, a serious finding was recorded after it, or a
    /// later run with the same versions does not qualify the class.
    fn lapse(
        &self,
        class: &DesignClassId,
        run: &SuiteRunRecord,
        level: DesignLevel,
    ) -> Option<Lapse<'_>> {
        match &self.versions {
            None => return Some(Lapse::NoVersions),
            Some(current) if current.versions != run.content.versions => {
                return Some(Lapse::VersionsDiffer(&current.versions))
            }
            Some(_) => {}
        }
        if let Some(finding) = self
            .latest_finding(class)
            .filter(|finding| finding.order > run.order)
        {
            return Some(Lapse::LaterFinding(finding));
        }
        self.later_unqualified(class, run.order, &run.content.versions, level)
            .map(|(later, found, why)| Lapse::LaterRun(later, found, why))
    }

    /// The latest suite run for `class` recorded after `order` with
    /// `versions` that failed a task at `level` or below, with why. A run
    /// with no task at that level does not count against it.
    fn later_unqualified(
        &self,
        class: &DesignClassId,
        order: u64,
        versions: &Versions,
        level: DesignLevel,
    ) -> Option<(&Digest, &SuiteRunRecord, String)> {
        self.runs
            .iter()
            .filter(|(_, run)| {
                &run.content.class == class
                    && run.order > order
                    && &run.content.versions == versions
            })
            .filter_map(|(digest, run)| {
                run.content
                    .failed_at_or_below(level)
                    .err()
                    .map(|why| (digest, run, why))
            })
            .max_by_key(|(_, run, _)| run.order)
    }

    /// The class a product is assigned to, with its levels.
    pub fn class_of(&self, product: &ProductId) -> Option<(&DesignClassId, Effective)> {
        let class = self.assignments.get(product)?;
        Some((class, self.effective(class)?))
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub fn check(
        &self,
        record: &AutonomyEvent,
        products: &ProductState,
        tenant: &TenantState,
    ) -> Result<()> {
        match record {
            AutonomyEvent::ClassDeclared { class, content } => {
                if self.classes.contains_key(class) {
                    return Err(Error::invalid(
                        "design class",
                        format!("class {class} already exists"),
                    ));
                }
                statement("design class statement", &content.statement)?;
                if content.level > DesignLevel::D1 {
                    return Err(Error::invalid(
                        "design class",
                        format!("a class starts at D0 or D1, not {}; it moves up only on a recorded suite run", content.level.as_str()),
                    ));
                }
                Ok(())
            }
            AutonomyEvent::Assigned { product, class } => {
                products.product(product)?;
                self.class(class)?;
                if self.assignments.get(product) == Some(class) {
                    return Err(Error::invalid(
                        "design class",
                        format!("product {product} is already in class {class}"),
                    ));
                }
                Ok(())
            }
            AutonomyEvent::VersionsDeclared { versions } => {
                versions.validate()?;
                if self
                    .versions
                    .as_ref()
                    .is_some_and(|current| &current.versions == versions)
                {
                    return Err(Error::invalid(
                        "versions",
                        "these versions are already in force",
                    ));
                }
                Ok(())
            }
            AutonomyEvent::SuiteRecorded { report, content } => {
                if !tenant.artifacts.contains_key(report) {
                    return Err(Error::not_found("suite report", report));
                }
                if self.runs.contains_key(report) {
                    return Err(Error::invalid(
                        "suite run",
                        format!("the report {report} is already recorded"),
                    ));
                }
                content.validate()?;
                self.class(&content.class)?;
                Ok(())
            }
            AutonomyEvent::LevelSet {
                class,
                level,
                run,
                reason,
            } => {
                let ceiling = self.ceiling();
                // A lowering (below the level set now) is never refused for
                // the ceiling: the effective level is capped by it anyway.
                let lowering = self
                    .classes
                    .get(class)
                    .is_some_and(|record| *level < record.level);
                if *level > ceiling && !lowering {
                    return Err(Error::invalid(
                        "design level",
                        format!("{} is above the tenant's autonomy ceiling of {}; a named person raises the ceiling with autonomy.set_ceiling", level.as_str(), ceiling.as_str()),
                    ));
                }
                self.check_level(class, *level, run.as_ref(), reason.as_deref())
            }
            AutonomyEvent::CeilingSet { level, reason } => {
                statement("reason", reason)?;
                let current = self.ceiling();
                if *level == current {
                    return Err(Error::invalid(
                        "autonomy ceiling",
                        format!("the ceiling is already {}", level.as_str()),
                    ));
                }
                if *level > current && *level > DEFAULT_CEILING {
                    let built = products.builds.builds.values().any(|build| {
                        build.finished.is_some()
                            && products.revisions.get(&build.product_revision).is_some_and(
                                |content| self.assignments.contains_key(&content.product),
                            )
                    });
                    if !built {
                        return Err(Error::invalid(
                            "autonomy ceiling",
                            format!("raising the ceiling above {} needs a finished build of a product in a design class (decision 8: D2 until real builds exist)", DEFAULT_CEILING.as_str()),
                        ));
                    }
                }
                Ok(())
            }
            AutonomyEvent::FindingRecorded {
                class,
                product_revision,
                statement: what,
            } => {
                self.class(class)?;
                statement("finding", what)?;
                let content = products.revision(product_revision)?;
                if self.assignments.get(&content.product) != Some(class) {
                    return Err(Error::invalid(
                        "finding",
                        format!(
                            "revision {product_revision} is of product {}, which is not in class {class}",
                            content.product
                        ),
                    ));
                }
                Ok(())
            }
        }
    }

    fn check_level(
        &self,
        class: &DesignClassId,
        level: DesignLevel,
        run: Option<&Digest>,
        reason: Option<&str>,
    ) -> Result<()> {
        let record = self.class(class)?;
        let now = self
            .effective(class)
            .ok_or_else(|| Error::not_found("design class", class))?;
        if let Some(reason) = reason {
            statement("reason", reason)?;
        }
        if level < record.level && run.is_none() {
            // Lowering needs a reason and no evidence.
            if reason.is_none() {
                return Err(Error::invalid(
                    "design level",
                    format!(
                        "lowering class {class} from {} to {} needs a reason",
                        record.level.as_str(),
                        level.as_str()
                    ),
                ));
            }
            return Ok(());
        }
        if level > now.effective && Some(level) != now.effective.next() {
            return Err(Error::invalid(
                "design level",
                format!(
                    "class {class} is at effective level {}; a level is raised one step at a time, so the next is {}",
                    now.effective.as_str(),
                    now.effective.next().map_or("none", DesignLevel::as_str)
                ),
            ));
        }
        if level == record.level && level <= DesignLevel::D1 {
            return Err(Error::invalid(
                "design level",
                format!("class {class} is already at {}", level.as_str()),
            ));
        }
        let digest = run.ok_or_else(|| {
            Error::invalid(
                "design level",
                format!("raising class {class} to {} needs a recorded suite run for it; name one with --run", level.as_str()),
            )
        })?;
        if level == record.level
            && now.effective == level
            && record.rests_on.as_ref() == Some(digest)
        {
            return Err(Error::invalid(
                "design level",
                format!(
                    "class {class} is already at {} on suite run {digest}",
                    level.as_str()
                ),
            ));
        }
        let found = self
            .runs
            .get(digest)
            .ok_or_else(|| Error::not_found("suite run", digest))?;
        let refuse = |why: String| {
            Error::invalid(
                "design level",
                format!(
                    "suite run {digest} does not qualify class {class} for {}: {why}",
                    level.as_str()
                ),
            )
        };
        if &found.content.class != class {
            return Err(refuse(format!("it is for class {}", found.content.class)));
        }
        match self.lapse(class, found, level) {
            None => {}
            Some(Lapse::NoVersions) => {
                return Err(refuse(
                    "no versions are declared in force; declare them first".to_owned(),
                ))
            }
            Some(Lapse::VersionsDiffer(current)) => {
                return Err(refuse(format!(
                    "it was run with model {}, harness {}, skills {}, not the versions in force (model {}, harness {}, skills {})",
                    found.content.versions.model,
                    found.content.versions.harness,
                    found.content.versions.skills,
                    current.model,
                    current.harness,
                    current.skills
                )))
            }
            Some(Lapse::LaterFinding(finding)) => {
                return Err(refuse(format!(
                    "it was recorded before the latest serious finding against the class ({})",
                    finding.statement
                )))
            }
            Some(Lapse::LaterRun(later, run, why)) => {
                return Err(refuse(format!(
                    "suite run {later}, recorded by {} after it with the versions in force, does not qualify the class for {}: {why}",
                    run.recorded.by,
                    level.as_str()
                )))
            }
        }
        found.content.qualifies(level).map_err(refuse)
    }

    pub fn apply(&mut self, record: &AutonomyEvent, actor: &ActorId, at_ms: u64) {
        let signed = || Signed {
            by: actor.clone(),
            at_ms,
        };
        match record {
            AutonomyEvent::ClassDeclared { class, content } => {
                self.classes.insert(
                    class.clone(),
                    ClassRecord {
                        content: content.clone(),
                        declared: signed(),
                        level: content.level,
                        rests_on: None,
                        history: Vec::new(),
                    },
                );
            }
            AutonomyEvent::Assigned { product, class } => {
                self.assignments.insert(product.clone(), class.clone());
                self.assignment_history.push(AssignmentRecord {
                    product: product.clone(),
                    class: class.clone(),
                    assigned: signed(),
                });
            }
            AutonomyEvent::VersionsDeclared { versions } => {
                self.versions = Some(VersionsRecord {
                    versions: versions.clone(),
                    declared: signed(),
                });
            }
            AutonomyEvent::SuiteRecorded { report, content } => {
                self.order = self.order.saturating_add(1);
                self.runs.insert(
                    report.clone(),
                    SuiteRunRecord {
                        content: content.clone(),
                        order: self.order,
                        recorded: signed(),
                    },
                );
            }
            AutonomyEvent::LevelSet {
                class,
                level,
                run,
                reason,
            } => {
                if let Some(record) = self.classes.get_mut(class) {
                    record.level = *level;
                    if run.is_some() {
                        record.rests_on.clone_from(run);
                    }
                    record.history.push(LevelChange {
                        level: *level,
                        run: run.clone(),
                        reason: reason.clone(),
                        set: signed(),
                    });
                }
            }
            AutonomyEvent::CeilingSet { level, reason } => {
                self.ceiling = Some(CeilingRecord {
                    level: *level,
                    reason: reason.clone(),
                    set: signed(),
                });
            }
            AutonomyEvent::FindingRecorded {
                class,
                product_revision,
                statement,
            } => {
                self.order = self.order.saturating_add(1);
                self.findings.push(FindingRecord {
                    class: class.clone(),
                    product_revision: product_revision.clone(),
                    statement: statement.clone(),
                    order: self.order,
                    recorded: signed(),
                });
            }
        }
    }

    fn run_summary(digest: &Digest, run: &SuiteRunRecord) -> Value {
        json!({
            "run": digest,
            "class": run.content.class,
            "agent": run.content.agent,
            "versions": run.content.versions,
            "seed": run.content.seed,
            "budgets": run.content.budgets,
            "tasks": run.content.tasks.len(),
            "passed_tasks": run.content.passed_count(),
            "qualifies_for": run.content.qualifies_for(),
            "recorded": run.recorded,
        })
    }

    fn show(&self) -> ToolResult {
        let mut differ = 0;
        let classes: Vec<Value> = self
            .classes
            .iter()
            .map(|(class, record)| {
                let effective = self.effective(class);
                if effective.as_ref().is_some_and(|e| e.effective != e.set) {
                    differ += 1;
                }
                let products: Vec<&ProductId> = self
                    .assignments
                    .iter()
                    .filter(|(_, assigned)| *assigned == class)
                    .map(|(product, _)| product)
                    .collect();
                let runs: Vec<Value> = self
                    .runs
                    .iter()
                    .filter(|(_, run)| &run.content.class == class)
                    .map(|(digest, run)| Self::run_summary(digest, run))
                    .collect();
                let findings: Vec<&FindingRecord> = self
                    .findings
                    .iter()
                    .filter(|finding| &finding.class == class)
                    .collect();
                json!({
                    "class": class,
                    "statement": record.content.statement,
                    "set_level": record.level,
                    "effective_level": effective.as_ref().map(|e| e.effective),
                    "reason": effective.as_ref().and_then(|e| e.reason.clone()),
                    "rests_on": record.rests_on.as_ref().and_then(|digest| Some(Self::run_summary(digest, self.runs.get(digest)?))),
                    "history": record.history,
                    "declared": record.declared,
                    "products": products,
                    "suite_runs": runs,
                    "serious_findings": findings,
                })
            })
            .collect();
        let mut result = ToolResult::success(format!(
            "{} design class(es); {differ} with an effective level below the level set. Products not in a class are not restricted by level: on them an agent is refused only the decisions a named person makes.",
            self.classes.len()
        ))
        .meta("classes", classes)
        .meta("versions_in_force", json!(self.versions))
        .meta("ceiling", self.ceiling().as_str())
        .meta("ceiling_record", json!(self.ceiling))
        .meta("assignment_history", json!(self.assignment_history));
        result.findings.push("The hub cannot tell a person from an agent: an actor who is not named in the sourcing policy is treated as an agent.".to_owned());
        result
    }
}

impl ProductState {
    /// Whether `actor` is a named person in the sourcing policy.
    fn named(&self, actor: &ActorId) -> bool {
        self.sourcing.is_approver(actor)
    }

    /// Refuses an agent when the product's class is below `needed`.
    fn agent_needs(
        &self,
        actor: &ActorId,
        product: &ProductId,
        needed: DesignLevel,
        action: &str,
    ) -> Result<()> {
        let Some((class, level)) = self.autonomy.class_of(product) else {
            return Ok(());
        };
        if level.effective >= needed {
            return Ok(());
        }
        let why = level
            .reason
            .as_ref()
            .map(|reason| format!(" (set at {}, capped because {reason})", level.set.as_str()))
            .unwrap_or_default();
        Err(Error::invalid(
            "design autonomy",
            format!(
                "{actor} is not a named person, and product {product} is in design class {class} at effective level {}{why}. An agent may {action} only at {} or above; a named person may do it, or raise the class with autonomy.set_level",
                level.effective.label(),
                needed.label()
            ),
        ))
    }

    /// Products in a class, among those `wanted` keeps, with a revision
    /// that has a direct line whose item `holds`; in product order.
    fn classed_products_where(
        &self,
        wanted: impl Fn(&ProductId) -> bool,
        holds: impl Fn(&Item) -> bool,
    ) -> Vec<&ProductId> {
        self.autonomy
            .assignments
            .keys()
            .filter(|product| {
                wanted(product)
                    && self.products.get(*product).is_some_and(|record| {
                        record.revisions.iter().any(|revision| {
                            self.revisions.get(revision).is_some_and(|content| {
                                content.lines.iter().any(|line| holds(&line.item))
                            })
                        })
                    })
            })
            .collect()
    }

    /// Products in a class, among those `wanted` keeps, whose revisions use a
    /// revision of `part`, on a direct line.
    fn classed_products_using(
        &self,
        part: &PartId,
        tenant: &TenantState,
        wanted: impl Fn(&ProductId) -> bool,
    ) -> Vec<&ProductId> {
        // The part's revisions, taken once rather than looked up per line.
        let revisions: BTreeSet<&Digest> = tenant.named_revisions(part).collect();
        if revisions.is_empty() {
            return Vec::new();
        }
        self.classed_products_where(
            wanted,
            |item| matches!(item, Item::PartRevision(digest) if revisions.contains(digest)),
        )
    }

    /// Products in a class whose revisions name `item` on a direct line; for
    /// a part revision, any revision of the same part.
    fn classed_products_with(&self, item: &Item, tenant: &TenantState) -> Vec<&ProductId> {
        if let Item::PartRevision(revision) = item {
            return match tenant.revisions.get(revision) {
                Some(found) => self.classed_products_using(&found.part, tenant, |_| true),
                None => Vec::new(),
            };
        }
        self.classed_products_where(|_| true, |found| found == item)
    }

    /// Refuses a design submission by an agent when any part it makes is used
    /// by a product whose class is at D0.
    pub(crate) fn agent_may_submit<'a>(
        &self,
        actor: &ActorId,
        parts: impl IntoIterator<Item = &'a PartId>,
        tenant: &TenantState,
    ) -> Result<()> {
        if self.named(actor) {
            return Ok(());
        }
        // Only a class below D1 refuses, so only such products' lines are read.
        let below_d1 = |product: &ProductId| {
            self.autonomy
                .class_of(product)
                .is_some_and(|(_, level)| level.effective < DesignLevel::D1)
        };
        for part in parts {
            for product in self.classed_products_using(part, tenant, below_d1) {
                self.agent_needs(
                    actor,
                    product,
                    DesignLevel::D1,
                    &format!("submit a design for part {part}, which it uses,"),
                )?;
            }
        }
        Ok(())
    }

    /// Whether `actor` may record a new revision of `product`, as
    /// `check_actor` rules for `RevisionCreated`. Called before a worker
    /// reads the caller's file, so nothing reaches it for a command the
    /// level refuses.
    pub(crate) fn agent_may_revise(&self, actor: &ActorId, product: &ProductId) -> Result<()> {
        if self.named(actor) {
            return Ok(());
        }
        self.agent_needs(actor, product, DesignLevel::D1, "record a product revision")
    }

    /// Whether `passer` may pass `level` of `revision`. A named person may
    /// pass any level when nothing is missing. An agent may pass `concept`
    /// and `prototype` only for a product whose class is at effective D3 or
    /// above. Used when planning and on replay.
    pub(crate) fn may_pass(
        &self,
        passer: &ActorId,
        revision: &Digest,
        level: crate::gate::Level,
    ) -> Result<()> {
        use crate::gate::Level;
        if self.named(passer) {
            return Ok(());
        }
        let product = self.revisions.get(revision).map(|content| &content.product);
        let classed = product.and_then(|product| Some((product, self.autonomy.class_of(product)?)));
        match (level, classed) {
            (Level::Concept | Level::Prototype, Some((product, _))) => self.agent_needs(
                passer,
                product,
                DesignLevel::D3,
                &format!("pass the {} gate", level.as_str()),
            ),
            _ => self.sourcing.require_approver(passer, "pass a gate"),
        }
    }

    /// Checks who signed a product event, before it is written and on
    /// replay. An actor who is not a named person is treated as an agent.
    pub fn check_actor(
        &self,
        record: &ProductEvent,
        actor: &ActorId,
        tenant: &TenantState,
    ) -> Result<()> {
        use crate::gate::GateEvent;
        use crate::sourcing::SourcingEvent;
        use crate::study::StudyEvent;
        let person = needs_person(record, self);
        if let Some(action) = person {
            self.sourcing.require_approver(actor, action)?;
        }
        match record {
            ProductEvent::Sourcing {
                record: SourcingEvent::AlternateApproved { offer },
            } => match self.sourcing.offers.get(offer) {
                Some(found) if &found.recorded_by == actor => Err(Error::invalid(
                    "approver",
                    format!("{actor} recorded this offer and cannot approve it; another named approver must"),
                )),
                _ => Ok(()),
            },
            _ if person.is_some() => Ok(()),
            ProductEvent::Gate {
                record:
                    GateEvent::Passed {
                        approver,
                        product_revision,
                        level,
                        ..
                    },
            } => {
                // Whether the named passer may pass this level, then whether
                // the passer is who signed it.
                self.may_pass(approver, product_revision, *level)?;
                if approver != actor {
                    return Err(Error::invalid(
                        "gate",
                        format!(
                            "the pass names {approver} as the passer but was recorded by {actor}"
                        ),
                    ));
                }
                Ok(())
            }
            // The first policy bootstraps the approvers and is open to any
            // staff actor. After that only a named person in the current
            // policy may change it, so an agent cannot name itself. The new
            // policy names at least one approver: `SourcingPolicy::validate`.
            ProductEvent::Sourcing {
                record: SourcingEvent::PolicyDeclared { .. },
            } if self.sourcing.policy.is_some() => self
                .sourcing
                .require_approver(actor, "change the sourcing policy"),
            _ if self.named(actor) => Ok(()),
            ProductEvent::Sourcing {
                record: SourcingEvent::OfferRejected { offer, .. },
            } => {
                // Anyone may reject an offer, as in step 2, unless its item is
                // on a product in a design class: then only a named person.
                let classed = self.sourcing.offers.get(offer).and_then(|record| {
                    self.classed_products_with(&record.content.spec.item, tenant)
                        .into_iter()
                        .next()
                });
                match classed {
                    Some(product) => self.sourcing.require_approver(
                        actor,
                        &format!("reject an offer for an item of product {product}, which is in a design class"),
                    ),
                    None => Ok(()),
                }
            }
            ProductEvent::RevisionCreated { content, .. } => self.agent_needs(
                actor,
                &content.product,
                DesignLevel::D1,
                "record a product revision",
            ),
            // Redefining an interface needs a named person (`needs_person`);
            // defining a new one is a design change, like a revision.
            ProductEvent::Assembly {
                record: crate::assembly::AssemblyEvent::InterfaceDefined { content },
            } => self.agent_needs(actor, &content.product, DesignLevel::D1, "define an interface"),
            ProductEvent::Design {
                record: crate::design::DesignEvent::Submitted { content, .. },
            } => self.agent_may_submit(
                actor,
                content.outputs.values().map(|output| &output.part),
                tenant,
            ),
            ProductEvent::Study {
                record: StudyEvent::Opened { content, .. },
            } => self.agent_needs(actor, &content.product, DesignLevel::D2, "open a study"),
            ProductEvent::Study {
                record: StudyEvent::CandidateAdded { study, .. },
            } => match self.studies.studies.get(study) {
                Some(found) => self.agent_needs(
                    actor,
                    &found.content.product,
                    DesignLevel::D1,
                    "add a study candidate",
                ),
                None => Ok(()),
            },
            ProductEvent::Study {
                record: StudyEvent::Concluded { study, .. },
            } => match self.studies.studies.get(study) {
                Some(found) => self.agent_needs(
                    actor,
                    &found.content.product,
                    DesignLevel::D2,
                    "conclude a study",
                ),
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }

    /// Works out what an autonomy command will record and what it replies.
    pub(crate) fn plan_autonomy(
        &self,
        command: AutonomyCommand,
    ) -> Result<(Vec<ProductEvent>, ToolResult)> {
        let event = |record| vec![ProductEvent::Autonomy { record }];
        Ok(match command {
            AutonomyCommand::Show => (Vec::new(), self.autonomy.show()),
            AutonomyCommand::SetCeiling { level, reason } => {
                let result = ToolResult::success(format!(
                    "The autonomy ceiling is now {}: no class counts above it.",
                    level.label()
                ))
                .meta("ceiling", level.as_str())
                .next("Read each class's effective level with autonomy.show.");
                (event(AutonomyEvent::CeilingSet { level, reason }), result)
            }
            AutonomyCommand::RecordSuiteRun { .. } => {
                return Err(Error::invalid(
                    "autonomy command",
                    "a suite run is read from the store by the hub",
                ))
            }
            AutonomyCommand::DeclareClass { class, content } => {
                let result = ToolResult::success(format!(
                    "Declared design class {class} at {}.",
                    content.level.label()
                ))
                .meta("class", class.as_str())
                .meta("level", content.level.as_str())
                .next("Assign products to it with autonomy.assign.");
                (
                    event(AutonomyEvent::ClassDeclared { class, content }),
                    result,
                )
            }
            AutonomyCommand::Assign { product, class } => {
                let before = self.autonomy.assignments.get(&product).cloned();
                let result = ToolResult::success(match &before {
                    Some(old) => {
                        format!("Moved product {product} from class {old} to class {class}.")
                    }
                    None => format!("Assigned product {product} to class {class}."),
                })
                .meta("product", product.as_str())
                .meta("class", class.as_str())
                .meta("previous_class", json!(before));
                (event(AutonomyEvent::Assigned { product, class }), result)
            }
            AutonomyCommand::DeclareVersions { versions } => {
                let mut result = ToolResult::success(format!(
                    "Versions in force: model {}, harness {}, skills {}.",
                    versions.model, versions.harness, versions.skills
                ))
                .meta("versions", json!(versions));
                let capped: Vec<&DesignClassId> = self
                    .autonomy
                    .classes
                    .iter()
                    .filter(|(_, record)| {
                        record.level > DesignLevel::D1
                            && record
                                .rests_on
                                .as_ref()
                                .and_then(|digest| self.autonomy.runs.get(digest))
                                .is_some_and(|run| run.content.versions != versions)
                    })
                    .map(|(class, _)| class)
                    .collect();
                if !capped.is_empty() {
                    result.findings.push(format!(
                        "These classes now count as D1 until a named person names a suite run with these versions with autonomy.set_level: {}.",
                        capped.iter().map(|class| class.as_str()).collect::<Vec<_>>().join(", ")
                    ));
                }
                (event(AutonomyEvent::VersionsDeclared { versions }), result)
            }
            AutonomyCommand::SetLevel {
                class,
                level,
                run,
                reason,
            } => {
                let result = ToolResult::success(format!(
                    "Class {class} is set to {}{}.",
                    level.label(),
                    run.as_ref()
                        .map(|run| format!(" on suite run {}", run.short()))
                        .unwrap_or_default()
                ))
                .meta("class", class.as_str())
                .meta("level", level.as_str())
                .meta("run", json!(run))
                .next("Read the effective level with autonomy.show.");
                (
                    event(AutonomyEvent::LevelSet {
                        class,
                        level,
                        run,
                        reason,
                    }),
                    result,
                )
            }
            AutonomyCommand::RecordFinding {
                class,
                product_revision,
                statement,
            } => {
                let mut result = ToolResult::success(format!(
                    "Recorded a serious finding against class {class} on revision {}.",
                    product_revision.short()
                ))
                .meta("class", class.as_str())
                .meta("product_revision", product_revision.as_str());
                // Only a class set above D1 is capped; a later run alone
                // lifts nothing until a named person names it.
                if self
                    .autonomy
                    .classes
                    .get(&class)
                    .is_some_and(|record| record.level > DesignLevel::D1)
                {
                    result = result.next("The class is capped at D1 until a named person names a suite run recorded after this finding with autonomy.set_level.");
                }
                (
                    event(AutonomyEvent::FindingRecorded {
                        class,
                        product_revision,
                        statement,
                    }),
                    result,
                )
            }
        })
    }

    /// Reads a stored suite report and records what it says. `actor` is
    /// who asks the hub to record it; the report's `agent` is what the
    /// runner wrote.
    pub(crate) fn plan_suite_run(
        &self,
        actor: &ActorId,
        report: Digest,
        bytes: &[u8],
    ) -> Result<(Vec<ProductEvent>, ToolResult)> {
        let content = SuiteReport::read(bytes)?;
        let record = self.autonomy.class(&content.class)?;
        let qualifies = content.qualifies_for();
        // Passed: it qualifies the class for at least the level set now, so
        // it does not cap the class and may be named for that level or the next.
        let passed = qualifies.is_some_and(|level| level >= record.level);
        let failed: Vec<&str> = content
            .tasks
            .iter()
            .filter(|task| !task.passed)
            .map(|task| task.task.as_str())
            .collect();
        let mut result = ToolResult::success(format!(
            "Recorded suite run {} for class {}, run by {} as the report says, recorded by {actor}: {} of {} task(s) passed; it qualifies the class for {}.",
            report.short(),
            content.class,
            content.agent,
            content.passed_count(),
            content.tasks.len(),
            qualifies.map_or("no level".to_owned(), DesignLevel::label)
        ))
        .meta("run", report.as_str())
        .meta("class", content.class.as_str())
        .meta("recorded_by", actor.as_str())
        .meta("passed", passed)
        .meta("passed_tasks", content.passed_count())
        .meta("tasks", content.tasks.len())
        .meta("qualifies_for", json!(qualifies))
        .meta("versions", json!(content.versions))
        .next("This is evidence, not a decision. A named person may set the level with autonomy.set_level, naming this run.");
        if !failed.is_empty() {
            result.findings.push(format!(
                "Failed tasks, kept in the record: {}.",
                failed.join(", ")
            ));
        }
        let in_force = self
            .autonomy
            .versions
            .as_ref()
            .is_some_and(|current| current.versions == content.versions);
        // The same test the cap uses (`later_unqualified`): only a failed
        // task at or below the set level counts against the class.
        if record.level > DesignLevel::D1 && in_force {
            if let Err(why) = content.failed_at_or_below(record.level) {
                result.findings.push(format!(
                    "This run, with the versions in force, counts against class {} at its set level {}: {why}. The class counts as D1 until a named person names a later qualifying run with autonomy.set_level.",
                    content.class,
                    record.level.as_str()
                ));
            }
        }
        result.findings.push("The hub records what the stored report says. It did not run the tasks and cannot rerun them.".to_owned());
        Ok((
            vec![ProductEvent::Autonomy {
                record: AutonomyEvent::SuiteRecorded { report, content },
            }],
            result,
        ))
    }
}
