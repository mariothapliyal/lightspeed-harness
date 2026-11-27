//! `lsh`: a command-line client for the harness hub. Prints each result as JSON.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use harness_core::artifact::MAX_ARTIFACT_BYTES;
use harness_core::requirement::{Measure, RequirementContent, RequirementKind, Source};
use harness_core::{
    ActorId, Command, Context, Digest, Error, Hub, Length, LengthUnit, PartId, TenantId,
};
use harness_geometry::LocalGeometryWorker;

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
        /// The length unit of a role whose file has none, as ROLE=UNIT (um, mm, cm, m, in, ft).
        #[arg(long = "unit")]
        units: Vec<String>,
    },
    /// Read a recorded plain-text request into unconfirmed requirements and open questions.
    ReadIntake { part: String, artifact: String },
    /// Record a dimension you state, as NOMINAL UPPER LOWER with units, e.g. "20 mm" "0.021 mm" "0 mm".
    AddDimension {
        part: String,
        nominal: String,
        #[arg(allow_hyphen_values = true)]
        upper: String,
        #[arg(allow_hyphen_values = true)]
        lower: String,
        /// What the size measures: diameter, or length (a hole's depth).
        #[arg(long)]
        measure: Option<String>,
        /// The feature it applies to, as named by inspect-geometry.
        #[arg(long)]
        feature: Option<String>,
        /// What you were told or read, in your words.
        #[arg(long)]
        said: String,
    },
    /// Confirm a requirement, optionally tying it to a feature.
    ConfirmRequirement {
        requirement: String,
        #[arg(long)]
        feature: Option<String>,
    },
    /// Answer an open question.
    AnswerQuestion { question: String, answer: String },
    /// Check, measure and find features in a revision's file.
    InspectGeometry {
        revision: String,
        #[arg(long, default_value = "geometry")]
        role: String,
        /// A second file of the same part to measure by another method and compare.
        #[arg(long)]
        cross_check: Option<String>,
    },
    /// Draw a revision's file as SVG, for display only.
    RenderGeometry {
        revision: String,
        #[arg(long, default_value = "geometry")]
        role: String,
    },
    /// Check the part's requirements against a revision.
    CheckRequirements { revision: String },
    /// Show the tenant's current state.
    State,
    /// Rebuild the state from the log and check every stored artifact.
    Verify,
}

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

fn command(action: Action, actor: &str) -> Result<Option<Command>, Error> {
    Ok(Some(match action {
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
            units,
        } => {
            let mut unit_by_role = BTreeMap::new();
            for entry in units {
                let (role, unit) = entry
                    .split_once('=')
                    .ok_or_else(|| Error::invalid("unit", "expected ROLE=UNIT"))?;
                if unit_by_role
                    .insert(role.to_owned(), LengthUnit::parse(unit)?)
                    .is_some()
                {
                    return Err(Error::invalid(
                        "unit",
                        format!("role {role} is given a unit twice"),
                    ));
                }
            }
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
                units: unit_by_role,
            }
        }
        Action::ReadIntake { part, artifact } => Command::ReadIntake {
            part: PartId::parse(&part)?,
            artifact: Digest::parse(&artifact)?,
        },
        Action::AddDimension {
            part,
            nominal,
            upper,
            lower,
            measure,
            feature,
            said,
        } => Command::AddRequirement {
            content: RequirementContent {
                part: PartId::parse(&part)?,
                feature,
                requirement: RequirementKind::Dimension {
                    nominal: Length::parse(&nominal)?,
                    upper: Length::parse(&upper)?,
                    lower: Length::parse(&lower)?,
                    measure: measure.as_deref().map(Measure::parse).transpose()?,
                },
                source: Source::Stated {
                    by: ActorId::parse(actor)?,
                    text: said,
                },
            },
        },
        Action::ConfirmRequirement {
            requirement,
            feature,
        } => Command::ConfirmRequirement {
            requirement: Digest::parse(&requirement)?,
            feature,
        },
        Action::AnswerQuestion { question, answer } => Command::AnswerQuestion {
            question: Digest::parse(&question)?,
            answer,
        },
        Action::InspectGeometry {
            revision,
            role,
            cross_check,
        } => Command::InspectGeometry {
            revision: Digest::parse(&revision)?,
            role,
            cross_check,
        },
        Action::RenderGeometry { revision, role } => Command::RenderGeometry {
            revision: Digest::parse(&revision)?,
            role,
        },
        Action::CheckRequirements { revision } => Command::CheckRequirements {
            revision: Digest::parse(&revision)?,
        },
        Action::State | Action::Verify => return Ok(None),
    }))
}

/// Exit code for a refused command.
const REFUSED: u8 = 1;
/// Exit code for a check or inspection that ran and did not pass.
const NOT_PASSED: u8 = 3;

fn run(cli: Cli) -> Result<(serde_json::Value, u8), Error> {
    let context = Context {
        tenant: TenantId::parse(&cli.tenant)?,
        actor: ActorId::parse(&cli.actor)?,
    };
    let hub = Hub::open(&cli.root).with_geometry(Box::new(LocalGeometryWorker));
    let verify = matches!(cli.action, Action::Verify);
    match command(cli.action, &cli.actor)? {
        Some(command) => {
            let result = hub.execute(&context, command);
            let code = if !result.ok {
                REFUSED
            } else if result.metadata.get("passed") == Some(&serde_json::Value::Bool(false)) {
                NOT_PASSED
            } else {
                0
            };
            Ok((serde_json::to_value(result)?, code))
        }
        None if verify => Ok((serde_json::to_value(hub.verify(&context.tenant)?)?, 0)),
        None => Ok((serde_json::to_value(hub.state(&context.tenant)?)?, 0)),
    }
}

fn main() -> ExitCode {
    let (value, code) = match run(Cli::parse()) {
        Ok(output) => output,
        Err(error) => (
            serde_json::json!({ "ok": false, "summary": format!("Refused: {error}.") }),
            REFUSED,
        ),
    };
    let printed = serde_json::to_string_pretty(&value)
        .map_err(std::io::Error::from)
        .and_then(|text| writeln!(std::io::stdout().lock(), "{text}"));
    // The reader may have gone away, for example a closed pipe.
    if printed.is_ok() {
        ExitCode::from(code)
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
}
