use std::path::PathBuf;

use clap::{Args, Subcommand};
use harness_core::ledger::{LedgerCommand, Provenance, Run, RunFilter};
use harness_core::{Command, Digest, Error, Hub, RunId, RunLink, StepId, TenantId};
use serde::Serialize;
use serde_json::Value;

use super::{read_bounded, word, Request, MAX_SPEC_BYTES};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Register a versioned procedure from JSON.
    Procedure { file: PathBuf },
    /// Start a run with its pinned procedure and environment.
    Start {
        run: String,
        #[arg(long)]
        procedure: String,
        #[arg(long)]
        env: PathBuf,
    },
    /// Open the next attempt for a step.
    Attempt { run: String, step: String },
    /// Finish the current open attempt for a step.
    Done {
        run: String,
        step: String,
        #[arg(long, value_parser = ["completed", "failed", "refused"])]
        outcome: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        result: Option<String>,
    },
    /// Record a departure from the planned procedure.
    Deviate {
        run: String,
        step: String,
        #[arg(long, value_parser = ["added", "skipped", "changed"])]
        kind: String,
        #[arg(long)]
        reason: String,
    },
    /// Finish a run and have the hub compute its receipt.
    Finish { run: String },
    /// Show the run's receipt, or its current state if open.
    Show { run: String },
    /// Find runs using exactly one filter.
    Find(Find),
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub(super) struct Find {
    #[arg(long)]
    procedure: Option<String>,
    #[arg(long, value_name = "NAME@VERSION")]
    skill: Option<String>,
    #[arg(long)]
    artifact: Option<String>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    tool: Option<String>,
}

impl Find {
    fn filter(self) -> Result<RunFilter, Error> {
        if let Some(procedure) = self.procedure {
            Ok(RunFilter::Procedure(Digest::parse(&procedure)?))
        } else if let Some(skill) = self.skill {
            let (name, version) = skill
                .rsplit_once('@')
                .filter(|(name, version)| !name.is_empty() && !version.is_empty())
                .ok_or_else(|| Error::invalid("skill", "expected NAME@VERSION"))?;
            Ok(RunFilter::Skill {
                name: name.into(),
                version: version.into(),
            })
        } else if let Some(artifact) = self.artifact {
            Ok(RunFilter::Artifact(Digest::parse(&artifact)?))
        } else if let Some(model) = self.model {
            Ok(RunFilter::Model(model))
        } else if let Some(tool) = self.tool {
            Ok(RunFilter::Tool(tool))
        } else {
            Err(Error::invalid("run filter", "supply exactly one filter"))
        }
    }
}

pub(super) fn request(action: Action) -> Result<Request, Error> {
    let command = match action {
        Action::Procedure { file } => LedgerCommand::RegisterProcedure {
            content: serde_json::from_slice(&read_bounded(&file, MAX_SPEC_BYTES)?)?,
        },
        Action::Start {
            run,
            procedure,
            env,
        } => LedgerCommand::StartRun {
            run: RunId::parse(&run)?,
            procedure: Digest::parse(&procedure)?,
            environment: serde_json::from_slice(&read_bounded(&env, MAX_SPEC_BYTES)?)?,
            resumes: None,
        },
        Action::Attempt { run, step } => LedgerCommand::StartAttempt {
            run: RunId::parse(&run)?,
            step: StepId::parse(&step)?,
        },
        Action::Done {
            run,
            step,
            outcome,
            reason,
            result,
        } => LedgerCommand::FinishAttempt {
            run: RunId::parse(&run)?,
            step: StepId::parse(&step)?,
            outcome: word("outcome", &outcome)?,
            reason,
            result: result.as_deref().map(Digest::parse).transpose()?,
        },
        Action::Deviate {
            run,
            step,
            kind,
            reason,
        } => LedgerCommand::RecordDeviation {
            run: RunId::parse(&run)?,
            step: StepId::parse(&step)?,
            kind: word("deviation kind", &kind)?,
            reason,
        },
        Action::Finish { run } => LedgerCommand::FinishRun {
            run: RunId::parse(&run)?,
        },
        Action::Show { run } => {
            return Ok(Request::Query(super::Query::Run(Query::Show(
                RunId::parse(&run)?,
            ))))
        }
        Action::Find(find) => {
            return Ok(Request::Query(super::Query::Run(Query::Find(
                find.filter()?,
            ))))
        }
    };
    Ok(Request::Command(Box::new(Command::Ledger(command))))
}

pub(super) fn parse_link(text: &str) -> Result<RunLink, Error> {
    let invalid = || {
        Error::invalid(
            "run link",
            "expected RUN/STEP/ATTEMPT with a positive attempt number",
        )
    };
    let (run, tail) = text.split_once('/').ok_or_else(invalid)?;
    let (step, attempt) = tail.split_once('/').ok_or_else(invalid)?;
    if !attempt.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let attempt = attempt
        .parse()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(invalid)?;
    Ok(RunLink {
        run: RunId::parse(run)?,
        step: StepId::parse(step)?,
        attempt,
    })
}

pub(super) enum Query {
    Show(RunId),
    Find(RunFilter),
}

#[derive(Serialize)]
struct OpenRun<'a> {
    status: &'static str,
    run: &'a RunId,
    state: &'a Run,
}

#[derive(Serialize)]
struct FoundRuns<'a> {
    runs: Vec<&'a RunId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provenance: Option<Provenance>,
}

impl Query {
    pub(super) fn execute(self, hub: &Hub, tenant: &TenantId) -> Result<Value, Error> {
        let state = hub.state(tenant)?;
        match self {
            Self::Show(id) => {
                let run = state
                    .ledger
                    .runs
                    .get(&id)
                    .ok_or_else(|| Error::not_found("run", &id))?;
                if let Some(receipt) = &run.receipt {
                    Ok(serde_json::from_slice(&hub.artifact(tenant, receipt)?)?)
                } else {
                    Ok(serde_json::to_value(OpenRun {
                        status: "open",
                        run: &id,
                        state: run,
                    })?)
                }
            }
            Self::Find(filter) => Ok(serde_json::to_value(FoundRuns {
                runs: state.ledger.find_runs(&filter).collect(),
                provenance: matches!(filter, RunFilter::Model(_) | RunFilter::Tool(_))
                    .then_some(Provenance::Reported),
            })?),
        }
    }
}
