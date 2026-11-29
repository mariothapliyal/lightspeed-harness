//! Procedures, runs and attempts in the tenant's run ledger.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::event::{EventKind, RunLink};
use crate::hub::Command;
use crate::ids::{Digest, ProcedureId, RunId, StepId};
use crate::result::ToolResult;
use crate::state::ArtifactInfo;

const MAX_PROCEDURE_STEPS: usize = 64;
const MAX_STEP_ATTEMPTS: u32 = 100;
const MAX_ENV_ENTRIES: usize = 32;
const MAX_ENV_ENTRY_BYTES: usize = 256;
const MAX_REASON_BYTES: usize = 2_000;
const CREDENTIAL_MARKERS: &[&str] = &[
    "-----BEGIN",
    "AKIA",
    "ASIA",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "xox",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcedureStep {
    pub id: StepId,
    pub title: String,
    pub expects: Vec<String>,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcedureContent {
    pub name: ProcedureId,
    pub parent: Option<Digest>,
    pub steps: Vec<ProcedureStep>,
}

impl ProcedureContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RunEnvironmentInput {
    pub skills: BTreeMap<String, String>,
    pub models: BTreeMap<String, String>,
    pub tools: BTreeMap<String, String>,
    pub inputs: BTreeMap<String, Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reported<T> {
    pub reported: T,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunEnvironment {
    pub harness_version: String,
    pub procedure: Digest,
    pub skills: BTreeMap<String, String>,
    pub models: Reported<BTreeMap<String, String>>,
    pub tools: Reported<BTreeMap<String, String>>,
    pub inputs: BTreeMap<String, Digest>,
}

impl RunEnvironment {
    fn new(procedure: Digest, input: RunEnvironmentInput) -> Self {
        Self {
            harness_version: env!("CARGO_PKG_VERSION").into(),
            procedure,
            skills: input.skills,
            models: Reported {
                reported: input.models,
            },
            tools: Reported {
                reported: input.tools,
            },
            inputs: input.inputs,
        }
    }

    fn check(&self, artifacts: &BTreeMap<Digest, ArtifactInfo>) -> Result<()> {
        let entries = [&self.skills, &self.models.reported, &self.tools.reported]
            .into_iter()
            .flat_map(|entries| {
                entries
                    .iter()
                    .map(|(key, value)| (key.as_str(), value.as_str()))
            })
            .chain(
                self.inputs
                    .iter()
                    .map(|(key, digest)| (key.as_str(), digest.as_str())),
            );
        for (index, (key, value)) in entries.enumerate() {
            if index >= MAX_ENV_ENTRIES {
                return Err(Error::invalid(
                    "run environment",
                    format!("names more than {MAX_ENV_ENTRIES} entries"),
                ));
            }
            if key.len().saturating_add(value.len()) > MAX_ENV_ENTRY_BYTES {
                return Err(Error::invalid(
                    "run environment",
                    format!("entry exceeds {MAX_ENV_ENTRY_BYTES} bytes"),
                ));
            }
            if CREDENTIAL_MARKERS
                .iter()
                .any(|marker| key.contains(marker) || value.contains(marker))
            {
                return Err(Error::invalid(
                    "run environment",
                    "an entry matches a credential pattern",
                ));
            }
        }
        for input in self.inputs.values() {
            if !artifacts.contains_key(input) {
                return Err(Error::not_found("run input artifact", input));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
    Completed,
    Failed,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Observed,
    Reported,
}

impl AttemptOutcome {
    fn provenance(self) -> Provenance {
        match self {
            Self::Completed => Provenance::Observed,
            Self::Failed | Self::Refused => Provenance::Reported,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptFinish {
    pub outcome: AttemptOutcome,
    pub provenance: Provenance,
    pub reason: Option<String>,
    pub result: Option<Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub number: u32,
    pub linked_events: Vec<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub linked_artifacts: BTreeMap<u64, Digest>,
    pub finish: Option<AttemptFinish>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviationKind {
    Added,
    Skipped,
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deviation {
    pub step: StepId,
    pub kind: DeviationKind,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub environment: RunEnvironment,
    pub resumes: Option<RunId>,
    pub attempts: BTreeMap<StepId, Vec<Attempt>>,
    pub deviations: Vec<Deviation>,
    pub finished: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Digest>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Completed,
    Incomplete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunIncompleteReason {
    Missing {
        step: StepId,
    },
    NoObservedCompletion {
        step: StepId,
    },
    Skipped {
        step: StepId,
        deviation_index: usize,
    },
}

#[derive(Serialize)]
struct RunReceipt<'a> {
    run: &'a RunId,
    procedure: &'a Digest,
    steps: &'a [ProcedureStep],
    attempts: &'a BTreeMap<StepId, Vec<Attempt>>,
    deviations: &'a [Deviation],
    environment: &'a RunEnvironment,
    resumes: &'a Option<RunId>,
    outcome: RunOutcome,
    reasons: Vec<RunIncompleteReason>,
}

pub(crate) struct LedgerPlan {
    pub record: LedgerEvent,
    pub result: ToolResult,
    pub receipt: Option<Vec<u8>>,
}

impl Run {
    fn check_open(&self) -> Result<()> {
        if self.finished {
            return Err(Error::invalid("run", "it is finished"));
        }
        Ok(())
    }

    fn open_attempt(&self, step: &StepId) -> Result<&Attempt> {
        self.attempts
            .get(step)
            .and_then(|attempts| attempts.last())
            .filter(|attempt| attempt.finish.is_none())
            .ok_or_else(|| Error::invalid("attempt", format!("step {step} has no open attempt")))
    }

    fn open_attempt_mut(&mut self, step: &StepId) -> Result<&mut Attempt> {
        self.attempts
            .get_mut(step)
            .and_then(|attempts| attempts.last_mut())
            .filter(|attempt| attempt.finish.is_none())
            .ok_or_else(|| Error::invalid("attempt", format!("step {step} has no open attempt")))
    }
}

#[derive(Clone, Debug)]
pub enum LedgerCommand {
    RegisterProcedure {
        content: ProcedureContent,
    },
    StartRun {
        run: RunId,
        procedure: Digest,
        environment: RunEnvironmentInput,
        resumes: Option<RunId>,
    },
    StartAttempt {
        run: RunId,
        step: StepId,
    },
    FinishAttempt {
        run: RunId,
        step: StepId,
        outcome: AttemptOutcome,
        reason: Option<String>,
        result: Option<Digest>,
    },
    RecordDeviation {
        run: RunId,
        step: StepId,
        kind: DeviationKind,
        reason: String,
    },
    FinishRun {
        run: RunId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LedgerEvent {
    ProcedureRegistered {
        procedure: Digest,
        content: ProcedureContent,
    },
    RunStarted {
        run: RunId,
        environment: RunEnvironment,
        resumes: Option<RunId>,
    },
    AttemptStarted {
        run: RunId,
        step: StepId,
        attempt: u32,
    },
    AttemptFinished {
        run: RunId,
        step: StepId,
        attempt: u32,
        finish: AttemptFinish,
    },
    DeviationRecorded {
        run: RunId,
        deviation: Deviation,
    },
    RunFinished {
        run: RunId,
        outcome: RunOutcome,
        reasons: Vec<RunIncompleteReason>,
        receipt: Digest,
    },
    ArtifactReferenced {
        artifact: Digest,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerState {
    pub procedures: BTreeMap<Digest, ProcedureContent>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runs: BTreeMap<RunId, Run>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunFilter {
    Procedure(Digest),
    Skill { name: String, version: String },
    Artifact(Digest),
    Model(String),
    Tool(String),
}

fn check_reason(reason: &str) -> Result<()> {
    if reason.len() > MAX_REASON_BYTES {
        return Err(Error::invalid(
            "reason",
            format!("exceeds {MAX_REASON_BYTES} bytes"),
        ));
    }
    Ok(())
}

impl LedgerState {
    /// Finds runs in this tenant's replayed state, in run ID order.
    pub fn find_runs<'a>(&'a self, filter: &'a RunFilter) -> impl Iterator<Item = &'a RunId> {
        self.runs.iter().filter_map(move |(id, run)| {
            let environment = &run.environment;
            let matches = match filter {
                RunFilter::Procedure(procedure) => &environment.procedure == procedure,
                RunFilter::Skill { name, version } => environment.skills.get(name) == Some(version),
                RunFilter::Artifact(artifact) => {
                    environment.inputs.values().any(|digest| digest == artifact)
                        || run.attempts.values().flatten().any(|attempt| {
                            attempt
                                .linked_artifacts
                                .values()
                                .any(|digest| digest == artifact)
                        })
                }
                RunFilter::Model(model) => {
                    environment.models.reported.values().any(|id| id == model)
                }
                RunFilter::Tool(tool) => environment.tools.reported.values().any(|id| id == tool),
            };
            matches.then_some(id)
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.procedures.is_empty() && self.runs.is_empty()
    }

    fn open_run(&self, run: &RunId) -> Result<&Run> {
        let run = self
            .runs
            .get(run)
            .ok_or_else(|| Error::not_found("run", run))?;
        run.check_open()?;
        Ok(run)
    }

    fn open_run_mut(&mut self, run: &RunId) -> Result<&mut Run> {
        let run = self
            .runs
            .get_mut(run)
            .ok_or_else(|| Error::not_found("run", run))?;
        run.check_open()?;
        Ok(run)
    }

    fn procedure_step(&self, run: &Run, step: &StepId) -> Result<Option<&ProcedureStep>> {
        let procedure = &run.environment.procedure;
        Ok(self
            .procedures
            .get(procedure)
            .ok_or_else(|| Error::not_found("procedure", procedure))?
            .steps
            .iter()
            .find(|candidate| &candidate.id == step))
    }

    fn next_attempt(&self, run: &RunId, step: &StepId) -> Result<u32> {
        let run = self.open_run(run)?;
        if self.procedure_step(run, step)?.is_none()
            && !run
                .deviations
                .iter()
                .any(|d| &d.step == step && d.kind == DeviationKind::Added)
        {
            return Err(Error::not_found("step", step));
        }
        let last = run.attempts.get(step).and_then(|attempts| attempts.last());
        match last {
            None => Ok(1),
            Some(attempt) if attempt.finish.is_none() => Err(Error::invalid(
                "attempt",
                format!("step {step} already has an open attempt"),
            )),
            Some(attempt) if attempt.number >= MAX_STEP_ATTEMPTS => Err(Error::invalid(
                "attempt",
                format!("step {step} already has {MAX_STEP_ATTEMPTS} attempts"),
            )),
            Some(attempt) => Ok(attempt.number + 1),
        }
    }

    pub(crate) fn check_link(&self, link: &RunLink, kind: &str) -> Result<()> {
        let run = self.open_run(&link.run)?;
        let step = self.procedure_step(run, &link.step)?;
        let added = run
            .deviations
            .iter()
            .any(|d| d.step == link.step && d.kind == DeviationKind::Added);
        if step.is_none() && !added {
            return Err(Error::not_found("step", &link.step));
        }
        if run.open_attempt(&link.step)?.number != link.attempt {
            return Err(Error::invalid(
                "attempt",
                "the link does not name the open attempt",
            ));
        }
        let changed = run
            .deviations
            .iter()
            .any(|d| d.step == link.step && d.kind == DeviationKind::Changed);
        if !(added
            || changed
            || step.is_some_and(|step| step.expects.iter().any(|expected| expected == kind)))
        {
            return Err(Error::invalid(
                "run link",
                format!("step {} does not expect command kind {kind:?}", link.step),
            ));
        }
        Ok(())
    }

    pub(crate) fn observe(&mut self, link: &RunLink, seq: u64, kind: &EventKind) -> Result<()> {
        let Some(run) = self.runs.get_mut(&link.run) else {
            // Step 1 could write links before any registered run existed.
            return Ok(());
        };
        run.check_open()?;
        let attempt = run.open_attempt_mut(&link.step)?;
        if attempt.number != link.attempt {
            return Err(Error::invalid(
                "attempt",
                "the link does not name the open attempt",
            ));
        }
        attempt.linked_events.push(seq);
        if let EventKind::ArtifactAdded { artifact, .. }
        | EventKind::Ledger {
            record: LedgerEvent::ArtifactReferenced { artifact },
        } = kind
        {
            attempt.linked_artifacts.insert(seq, artifact.clone());
        }
        Ok(())
    }

    fn receipt<'a>(&'a self, id: &'a RunId) -> Result<RunReceipt<'a>> {
        let run = self.open_run(id)?;
        for (step, attempts) in &run.attempts {
            if attempts.iter().any(|attempt| attempt.finish.is_none()) {
                return Err(Error::invalid(
                    "run",
                    format!("step {step} has an open attempt"),
                ));
            }
        }
        let procedure = &run.environment.procedure;
        let steps = &self
            .procedures
            .get(procedure)
            .ok_or_else(|| Error::not_found("procedure", procedure))?
            .steps;
        let mut reasons = Vec::new();
        for step in steps.iter().filter(|step| step.required) {
            let id = &step.id;
            if let Some(deviation_index) = run
                .deviations
                .iter()
                .position(|d| &d.step == id && d.kind == DeviationKind::Skipped)
            {
                reasons.push(RunIncompleteReason::Skipped {
                    step: id.clone(),
                    deviation_index,
                });
                continue;
            }
            let Some(attempts) = run.attempts.get(id) else {
                reasons.push(RunIncompleteReason::Missing { step: id.clone() });
                continue;
            };
            if !attempts.iter().any(|attempt| {
                !attempt.linked_events.is_empty()
                    && attempt.finish.as_ref().is_some_and(|finish| {
                        finish.outcome == AttemptOutcome::Completed
                            && finish.provenance == Provenance::Observed
                    })
            }) {
                reasons.push(RunIncompleteReason::NoObservedCompletion { step: id.clone() });
            }
        }
        let outcome = if reasons.is_empty() {
            RunOutcome::Completed
        } else {
            RunOutcome::Incomplete
        };
        Ok(RunReceipt {
            run: id,
            procedure,
            steps,
            attempts: &run.attempts,
            deviations: &run.deviations,
            environment: &run.environment,
            resumes: &run.resumes,
            outcome,
            reasons,
        })
    }

    pub(crate) fn plan(&self, command: LedgerCommand) -> Result<LedgerPlan> {
        let (record, result) = match command {
            LedgerCommand::RegisterProcedure { content } => {
                let procedure = content.id()?;
                let result = ToolResult::success(format!(
                    "Registered procedure {} as {procedure}.",
                    content.name
                ))
                .meta("procedure", procedure.as_str());
                (
                    LedgerEvent::ProcedureRegistered { procedure, content },
                    result,
                )
            }
            LedgerCommand::StartRun {
                run,
                procedure,
                environment,
                resumes,
            } => {
                let result = ToolResult::success(format!("Started run {run}."))
                    .meta("run", run.as_str())
                    .meta("procedure", procedure.as_str());
                let environment = RunEnvironment::new(procedure, environment);
                (
                    LedgerEvent::RunStarted {
                        run,
                        environment,
                        resumes,
                    },
                    result,
                )
            }
            LedgerCommand::StartAttempt { run, step } => {
                let attempt = self.next_attempt(&run, &step)?;
                let result = ToolResult::success(format!(
                    "Started attempt {attempt} of step {step} in run {run}."
                ))
                .meta("run", run.as_str())
                .meta("step", step.as_str())
                .meta("attempt", attempt);
                (LedgerEvent::AttemptStarted { run, step, attempt }, result)
            }
            LedgerCommand::FinishAttempt {
                run,
                step,
                outcome,
                reason,
                result,
            } => {
                let attempt = self.open_run(&run)?.open_attempt(&step)?.number;
                let response = ToolResult::success(format!(
                    "Finished attempt {attempt} of step {step} in run {run}."
                ))
                .meta("run", run.as_str())
                .meta("step", step.as_str())
                .meta("attempt", attempt);
                let finish = AttemptFinish {
                    outcome,
                    provenance: outcome.provenance(),
                    reason,
                    result,
                };
                (
                    LedgerEvent::AttemptFinished {
                        run,
                        step,
                        attempt,
                        finish,
                    },
                    response,
                )
            }
            LedgerCommand::RecordDeviation {
                run,
                step,
                kind,
                reason,
            } => {
                let result = ToolResult::success(format!(
                    "Recorded a deviation for step {step} in run {run}."
                ))
                .meta("run", run.as_str())
                .meta("step", step.as_str());
                (
                    LedgerEvent::DeviationRecorded {
                        run,
                        deviation: Deviation { step, kind, reason },
                    },
                    result,
                )
            }
            LedgerCommand::FinishRun { run } => {
                let summary = self.receipt(&run)?;
                let bytes = canonical::to_bytes(&summary)?;
                let receipt = Digest::of(&bytes);
                let outcome = summary.outcome;
                let status = match outcome {
                    RunOutcome::Completed => "completed",
                    RunOutcome::Incomplete => "incomplete",
                };
                let result = ToolResult::success(format!("Closed run {run} as {status}."))
                    .meta("run", run.as_str())
                    .meta("outcome", status)
                    .artifact(receipt.clone());
                let reasons = summary.reasons;
                return Ok(LedgerPlan {
                    record: LedgerEvent::RunFinished {
                        run,
                        outcome,
                        reasons,
                        receipt,
                    },
                    result,
                    receipt: Some(bytes),
                });
            }
        };
        Ok(LedgerPlan {
            record,
            result,
            receipt: None,
        })
    }

    pub(crate) fn check(
        &self,
        record: &LedgerEvent,
        artifacts: &BTreeMap<Digest, ArtifactInfo>,
    ) -> Result<()> {
        match record {
            LedgerEvent::ProcedureRegistered { procedure, content } => {
                if &content.id()? != procedure {
                    return Err(Error::invalid(
                        "procedure",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.procedures.contains_key(procedure) {
                    return Err(Error::invalid(
                        "procedure",
                        format!("an identical procedure {procedure} already exists"),
                    ));
                }
                if content.steps.is_empty() {
                    return Err(Error::invalid("procedure", "it names no steps"));
                }
                if content.steps.len() > MAX_PROCEDURE_STEPS {
                    return Err(Error::invalid(
                        "procedure",
                        format!("names more than {MAX_PROCEDURE_STEPS} steps"),
                    ));
                }
                let mut ids = BTreeSet::new();
                for step in &content.steps {
                    if !ids.insert(&step.id) {
                        return Err(Error::invalid(
                            "procedure",
                            format!("duplicate step id {}", step.id),
                        ));
                    }
                    for kind in &step.expects {
                        if !Command::is_known_kind(kind) {
                            return Err(Error::invalid(
                                "procedure",
                                format!("step {} expects unknown command kind {kind:?}", step.id),
                            ));
                        }
                    }
                }
                if let Some(parent) = &content.parent {
                    if !self.procedures.contains_key(parent) {
                        return Err(Error::not_found("parent procedure", parent));
                    }
                }
            }
            LedgerEvent::RunStarted {
                run,
                environment,
                resumes,
            } => {
                if self.runs.contains_key(run) {
                    return Err(Error::invalid("run", format!("{run} already exists")));
                }
                if !self.procedures.contains_key(&environment.procedure) {
                    return Err(Error::not_found("procedure", &environment.procedure));
                }
                if let Some(parent) = resumes {
                    if !self.runs.contains_key(parent) {
                        return Err(Error::not_found("resumed run", parent));
                    }
                }
                environment.check(artifacts)?;
            }
            LedgerEvent::AttemptStarted { run, step, attempt } => {
                if self.next_attempt(run, step)? != *attempt {
                    return Err(Error::invalid(
                        "attempt",
                        "it is not the next attempt number",
                    ));
                }
            }
            LedgerEvent::AttemptFinished {
                run,
                step,
                attempt,
                finish,
            } => {
                let open = self.open_run(run)?.open_attempt(step)?;
                if open.number != *attempt {
                    return Err(Error::invalid("attempt", "it is not the open attempt"));
                }
                if let Some(reason) = &finish.reason {
                    check_reason(reason)?;
                }
                if finish.provenance != finish.outcome.provenance() {
                    return Err(Error::invalid("attempt", "incorrect outcome provenance"));
                }
                if finish.outcome == AttemptOutcome::Completed && open.linked_events.is_empty() {
                    return Err(Error::invalid(
                        "attempt",
                        "completion needs an observed linked event",
                    ));
                }
            }
            LedgerEvent::DeviationRecorded { run, deviation } => {
                self.open_run(run)?;
                if deviation.reason.trim().is_empty() {
                    return Err(Error::invalid("deviation", "the reason is empty"));
                }
                check_reason(&deviation.reason)?;
            }
            LedgerEvent::RunFinished {
                run,
                outcome,
                reasons,
                receipt,
            } => {
                let summary = self.receipt(run)?;
                if summary.outcome != *outcome
                    || summary.reasons != *reasons
                    || canonical::digest(&summary)? != *receipt
                {
                    return Err(Error::invalid(
                        "run receipt",
                        "does not match the replayed run",
                    ));
                }
                if !artifacts.contains_key(receipt) {
                    return Err(Error::not_found("receipt artifact", receipt));
                }
            }
            LedgerEvent::ArtifactReferenced { artifact } => {
                if !artifacts.contains_key(artifact) {
                    return Err(Error::not_found("referenced artifact", artifact));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn apply(&mut self, record: &LedgerEvent) -> Result<()> {
        match record {
            LedgerEvent::ProcedureRegistered { procedure, content } => {
                self.procedures.insert(procedure.clone(), content.clone());
            }
            LedgerEvent::RunStarted {
                run,
                environment,
                resumes,
            } => {
                self.runs.insert(
                    run.clone(),
                    Run {
                        environment: environment.clone(),
                        resumes: resumes.clone(),
                        attempts: BTreeMap::new(),
                        deviations: Vec::new(),
                        finished: false,
                        receipt: None,
                    },
                );
            }
            LedgerEvent::AttemptStarted { run, step, attempt } => {
                self.open_run_mut(run)?
                    .attempts
                    .entry(step.clone())
                    .or_default()
                    .push(Attempt {
                        number: *attempt,
                        linked_events: Vec::new(),
                        linked_artifacts: BTreeMap::new(),
                        finish: None,
                    });
            }
            LedgerEvent::AttemptFinished {
                run, step, finish, ..
            } => {
                self.open_run_mut(run)?.open_attempt_mut(step)?.finish = Some(finish.clone());
            }
            LedgerEvent::DeviationRecorded { run, deviation } => {
                self.open_run_mut(run)?.deviations.push(deviation.clone());
            }
            LedgerEvent::RunFinished { run, receipt, .. } => {
                let run = self.open_run_mut(run)?;
                run.finished = true;
                run.receipt = Some(receipt.clone());
            }
            LedgerEvent::ArtifactReferenced { .. } => {}
        }
        Ok(())
    }
}
