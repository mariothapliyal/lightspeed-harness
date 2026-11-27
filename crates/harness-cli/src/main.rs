//! `lsh`: a command-line client for the harness hub. Prints each result as JSON.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use harness_core::{ActorId, Command, Context, Digest, Error, Hub, PartId, TenantId};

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
    /// Show the tenant's current state.
    State,
    /// Rebuild the state from the log and check every stored artifact.
    Verify,
}

fn command(action: Action) -> Result<Option<Command>, Error> {
    Ok(Some(match action {
        Action::CreatePart { part, name } => Command::CreatePart {
            part: PartId::parse(&part)?,
            name,
        },
        Action::AddArtifact { file, media_type } => Command::AddArtifact {
            bytes: std::fs::read(&file)?,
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
        Action::State | Action::Verify => return Ok(None),
    }))
}

fn run(cli: Cli) -> Result<(serde_json::Value, bool), Error> {
    let context = Context {
        tenant: TenantId::parse(&cli.tenant)?,
        actor: ActorId::parse(&cli.actor)?,
    };
    let hub = Hub::open(&cli.root);
    let verify = matches!(cli.action, Action::Verify);
    match command(cli.action)? {
        Some(command) => {
            let result = hub.execute(&context, command);
            let ok = result.ok;
            Ok((serde_json::to_value(result)?, ok))
        }
        None if verify => Ok((serde_json::to_value(hub.verify(&context.tenant)?)?, true)),
        None => Ok((serde_json::to_value(hub.state(&context.tenant)?)?, true)),
    }
}

fn main() -> ExitCode {
    let (value, ok) = match run(Cli::parse()) {
        Ok(output) => output,
        Err(error) => (
            serde_json::json!({ "ok": false, "summary": format!("Refused: {error}.") }),
            false,
        ),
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
