//! `lsh`: a command-line client for the harness hub. Prints each result as JSON.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use harness_core::artifact::MAX_ARTIFACT_BYTES;
use harness_core::research::stock_model::{record_stock_trial, StockTrialSpec};
use harness_core::research::{Number, Outcome, ResearchCommand, Subject, TruthKind};
use harness_core::{
    ActorId, Command, Context, Digest, Error, ExperimentId, Hub, PartId, PracticeId, TenantId,
};

#[derive(Parser)]
#[command(name = "lsh", version, about = "Lightspeed harness command line")]
struct Cli {
    /// Directory that holds the harness data.
    #[arg(long, env = "LSH_ROOT")]
    root: PathBuf,
    /// Tenant the command runs for.
    #[arg(long, env = "LSH_TENANT")]
    tenant: String,
    /// Person or agent issuing the command.
    #[arg(long, env = "LSH_ACTOR")]
    actor: String,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Create a part.
    CreatePart { part: String, name: String },
    /// Store a file and record it.
    AddArtifact {
        file: PathBuf,
        #[arg(long)]
        media_type: String,
    },
    /// Create a revision of a part.
    CreateRevision {
        part: String,
        /// The revision this one replaces. Required unless it is the part's first.
        #[arg(long)]
        parent: Option<String>,
        /// An artifact as ROLE=DIGEST. May be given more than once.
        #[arg(long = "artifact", required = true)]
        artifacts: Vec<String>,
        #[arg(long)]
        material: Option<String>,
        #[arg(long)]
        quantity: Option<u32>,
    },
    /// Run R&D experiments and manage the practices they prove.
    #[command(subcommand)]
    Research(Research),
    /// Show the tenant's current state.
    State,
    /// Rebuild the state from the log and check every stored artifact.
    Verify,
}

#[derive(Subcommand)]
enum Research {
    /// Open an experiment from a JSON specification that fixes its pass rule.
    Open { experiment: String, spec: PathBuf },
    /// Record one trial of one arm.
    Trial {
        experiment: String,
        #[arg(long)]
        arm: String,
        /// How the numbers were obtained: measured or simulated.
        #[arg(long)]
        truth: String,
        /// A measurement as METRIC=VALUE. May be given more than once.
        #[arg(long = "measure")]
        measurements: Vec<String>,
        /// Digest of a stored artifact that proves the trial. May be given more than once.
        #[arg(long = "evidence")]
        evidence: Vec<String>,
        /// Record the trial as failed, with the reason.
        #[arg(long)]
        failed: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Run a stock-model JSON specification and record a simulated trial.
    SimulateStock {
        experiment: String,
        #[arg(long)]
        arm: String,
        spec: PathBuf,
    },
    /// Close an experiment. The hub computes the verdict from the recorded trials.
    Conclude { experiment: String },
    /// Promote a supported arm to a practice.
    Promote {
        experiment: String,
        #[arg(long)]
        arm: String,
        #[arg(long)]
        practice: String,
        #[arg(long)]
        statement: String,
    },
    /// Retire a practice that should no longer be used.
    Retire {
        practice: String,
        #[arg(long)]
        reason: String,
    },
    /// List practices in force, narrowed by subject and conditions.
    Practices {
        /// strategy, tool, material or setting.
        #[arg(long)]
        subject: Option<String>,
        /// A condition as KEY=VALUE. May be given more than once.
        #[arg(long = "condition")]
        conditions: Vec<String>,
    },
}

/// A read that does not go through a command.
enum Query {
    State,
    Verify,
    Practices {
        subject: Option<Subject>,
        conditions: BTreeMap<String, String>,
    },
}

enum Request {
    Command(Box<Command>),
    Query(Query),
    SimulateStock {
        experiment: ExperimentId,
        arm: String,
        input: Box<StockTrialSpec>,
    },
}

fn key_value<'a>(what: &'static str, entry: &'a str) -> Result<(&'a str, &'a str), Error> {
    entry
        .split_once('=')
        .ok_or_else(|| Error::invalid(what, "expected NAME=VALUE"))
}

fn word<T: serde::de::DeserializeOwned>(what: &'static str, text: &str) -> Result<T, Error> {
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .map_err(|_| Error::invalid(what, format!("{text} is not one of the allowed values")))
}

fn research(action: Research) -> Result<Request, Error> {
    let command = match action {
        Research::Open { experiment, spec } => ResearchCommand::OpenExperiment {
            experiment: ExperimentId::parse(&experiment)?,
            spec: serde_json::from_slice(&read_bounded(&spec, MAX_SPEC_BYTES)?)?,
        },
        Research::Trial {
            experiment,
            arm,
            truth,
            measurements,
            evidence,
            failed,
            note,
        } => {
            let mut by_metric = BTreeMap::new();
            for entry in &measurements {
                let (metric, value) = key_value("measurement", entry)?;
                let value: f64 = value.parse().map_err(|_| {
                    Error::invalid("measurement", format!("{value} is not a number"))
                })?;
                if by_metric
                    .insert(metric.to_owned(), Number::new(value)?)
                    .is_some()
                {
                    return Err(Error::invalid(
                        "measurement",
                        format!("{metric} is given twice"),
                    ));
                }
            }
            ResearchCommand::RecordTrial {
                experiment: ExperimentId::parse(&experiment)?,
                arm,
                truth: word::<TruthKind>("truth", &truth)?,
                outcome: match failed {
                    Some(reason) => Outcome::Failed { reason },
                    None => Outcome::Completed,
                },
                measurements: by_metric,
                evidence: evidence
                    .iter()
                    .map(|digest| Digest::parse(digest))
                    .collect::<Result<_, _>>()?,
                note,
            }
        }
        Research::SimulateStock {
            experiment,
            arm,
            spec,
        } => {
            return Ok(Request::SimulateStock {
                experiment: ExperimentId::parse(&experiment)?,
                arm,
                input: serde_json::from_slice(&read_bounded(&spec, MAX_SPEC_BYTES)?)?,
            });
        }
        Research::Conclude { experiment } => ResearchCommand::ConcludeExperiment {
            experiment: ExperimentId::parse(&experiment)?,
        },
        Research::Promote {
            experiment,
            arm,
            practice,
            statement,
        } => ResearchCommand::PromotePractice {
            practice: PracticeId::parse(&practice)?,
            experiment: ExperimentId::parse(&experiment)?,
            arm,
            statement,
        },
        Research::Retire { practice, reason } => ResearchCommand::RetirePractice {
            practice: PracticeId::parse(&practice)?,
            reason,
        },
        Research::Practices {
            subject,
            conditions,
        } => {
            let mut wanted = BTreeMap::new();
            for entry in &conditions {
                let (key, value) = key_value("condition", entry)?;
                wanted.insert(key.to_owned(), value.to_owned());
            }
            return Ok(Request::Query(Query::Practices {
                subject: subject
                    .as_deref()
                    .map(|text| word::<Subject>("subject", text))
                    .transpose()?,
                conditions: wanted,
            }));
        }
    };
    Ok(Request::Command(Box::new(Command::Research(command))))
}

/// Largest research specification file accepted.
const MAX_SPEC_BYTES: u64 = 128 * 1024;

fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, Error> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::invalid(
            "artifact",
            format!("file exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

fn request(action: Action) -> Result<Request, Error> {
    Ok(Request::Command(Box::new(match action {
        Action::CreatePart { part, name } => Command::CreatePart {
            part: PartId::parse(&part)?,
            name,
        },
        Action::AddArtifact { file, media_type } => Command::AddArtifact {
            bytes: read_bounded(&file, MAX_ARTIFACT_BYTES)?,
            media_type,
            name: file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
        },
        Action::CreateRevision {
            part,
            parent,
            artifacts,
            material,
            quantity,
        } => {
            let mut by_role = BTreeMap::new();
            for entry in artifacts {
                let (role, digest) = entry
                    .split_once('=')
                    .ok_or_else(|| Error::invalid("artifact", "expected ROLE=DIGEST"))?;
                if by_role
                    .insert(role.to_owned(), Digest::parse(digest)?)
                    .is_some()
                {
                    return Err(Error::invalid(
                        "artifact",
                        format!("role {role} is given twice"),
                    ));
                }
            }
            Command::CreateRevision {
                part: PartId::parse(&part)?,
                parent: parent.as_deref().map(Digest::parse).transpose()?,
                artifacts: by_role,
                material,
                quantity,
            }
        }
        Action::Research(action) => return research(action),
        Action::State => return Ok(Request::Query(Query::State)),
        Action::Verify => return Ok(Request::Query(Query::Verify)),
    })))
}

fn run(cli: Cli) -> Result<(serde_json::Value, bool), Error> {
    let context = Context {
        tenant: TenantId::parse(&cli.tenant)?,
        actor: ActorId::parse(&cli.actor)?,
    };
    let hub = Hub::open(&cli.root);
    match request(cli.action).map_err(bad_input)? {
        Request::Command(command) => {
            let result = hub.execute(&context, *command);
            let ok = result.ok;
            Ok((serde_json::to_value(result)?, ok))
        }
        Request::SimulateStock {
            experiment,
            arm,
            input,
        } => {
            let result = record_stock_trial(&hub, &context, experiment, arm, &input)?;
            let ok = result.ok;
            Ok((serde_json::to_value(result)?, ok))
        }
        Request::Query(Query::Verify) => {
            Ok((serde_json::to_value(hub.verify(&context.tenant)?)?, true))
        }
        Request::Query(Query::State) => {
            Ok((serde_json::to_value(hub.state(&context.tenant)?)?, true))
        }
        Request::Query(Query::Practices {
            subject,
            conditions,
        }) => {
            let state = hub.state(&context.tenant)?;
            let found: BTreeMap<_, _> = state
                .research
                .active_practices(subject, &conditions)
                .collect();
            Ok((serde_json::to_value(found)?, true))
        }
    }
}

/// Nothing has reached the hub while a command is being read, so a file that
/// cannot be read or parsed is bad input, not failed storage.
fn bad_input(error: Error) -> Error {
    match error {
        Error::Io(error) => Error::invalid("input file", format!("cannot be read: {error}")),
        Error::Json(error) => Error::invalid("input file", format!("cannot be parsed: {error}")),
        other => other,
    }
}

/// A refusal before the hub is reached has the same shape as one from it.
fn refused(error: &Error) -> serde_json::Value {
    serde_json::to_value(harness_core::hub::refusal(error)).unwrap_or_else(
        |_| serde_json::json!({ "ok": false, "summary": format!("Refused: {error}.") }),
    )
}

fn main() -> ExitCode {
    let (value, ok) = match run(Cli::parse()) {
        Ok(output) => output,
        Err(error) => (refused(&error), false),
    };
    let printed = serde_json::to_string_pretty(&value)
        .map_err(std::io::Error::from)
        .and_then(|text| writeln!(std::io::stdout().lock(), "{text}"));
    // The reader may have gone away, for example a closed pipe.
    if ok && printed.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_bounded_rejects_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        assert_eq!(read_bounded(&path, 10).unwrap(), b"0123456789");
        assert!(matches!(read_bounded(&path, 9), Err(Error::Invalid { .. })));
    }

    #[test]
    fn a_refusal_before_the_hub_has_the_standard_result_shape() {
        let Err(error) = parse(&["open", "e1", "no-such-spec.json"]) else {
            panic!("expected a refusal");
        };
        let error = bad_input(error);
        assert!(matches!(error, Error::Invalid { .. }));
        assert!(matches!(
            bad_input(serde_json::from_str::<u8>("{").unwrap_err().into()),
            Error::Invalid { .. }
        ));
        let value = refused(&error);
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "artifacts",
                "findings",
                "metadata",
                "next_actions",
                "ok",
                "recovery_hint",
                "summary"
            ]
        );
        assert_eq!(value["ok"], false);
    }

    fn parse(args: &[&str]) -> Result<Request, Error> {
        let base = [
            "lsh", "--root", "r", "--tenant", "t", "--actor", "a", "research",
        ];
        let cli = Cli::try_parse_from(base.iter().chain(args)).unwrap();
        request(cli.action)
    }

    #[test]
    fn a_trial_is_read_from_its_flags() {
        let digest = Digest::of(b"report");
        let parsed = parse(&[
            "trial",
            "e1",
            "--arm",
            "adaptive",
            "--truth",
            "measured",
            "--measure",
            "cycle_time_s=80.5",
            "--evidence",
            digest.as_str(),
        ])
        .unwrap();
        let Request::Command(command) = parsed else {
            panic!("expected a command");
        };
        let Command::Research(ResearchCommand::RecordTrial {
            truth,
            outcome,
            measurements,
            evidence,
            ..
        }) = *command
        else {
            panic!("expected a trial");
        };
        assert_eq!(truth, TruthKind::Measured);
        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(measurements["cycle_time_s"].get(), 80.5);
        assert_eq!(evidence, vec![digest]);
    }

    #[test]
    fn bad_trial_flags_are_refused() {
        let trial = ["trial", "e1", "--arm", "a"];
        let with = |extra: &[&str]| parse(&[&trial[..], extra].concat());
        assert!(with(&["--truth", "guessed"]).is_err());
        assert!(with(&["--truth", "measured", "--measure", "time"]).is_err());
        assert!(with(&["--truth", "measured", "--measure", "time=fast"]).is_err());
        assert!(with(&["--truth", "measured", "--measure", "time=nan"]).is_err());
        assert!(with(&[
            "--truth",
            "measured",
            "--measure",
            "t=1",
            "--measure",
            "t=2"
        ])
        .is_err());
        assert!(with(&["--truth", "simulated", "--failed", "tool broke"]).is_ok());
        assert!(parse(&["practices", "--subject", "colour"]).is_err());
        assert!(parse(&[
            "practices",
            "--subject",
            "tool",
            "--condition",
            "material=6061"
        ])
        .is_ok());
    }
}
