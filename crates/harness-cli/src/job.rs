//! `lsh job`: machining jobs. Import a job file, run the CAM pipeline on it,
//! recheck a result, and read jobs, results and setup sheets. Nothing here talks to a machine.

use std::path::PathBuf;

use clap::Subcommand;
use harness_core::job::{JobCommand, MAX_JOB_FILE_BYTES};
use harness_core::{Command, Digest, Error, JobId};

use super::{read_bounded, Request};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Record a job file (a job manifest, bare or wrapped) as a new version of its job.
    Import { file: PathBuf },
    /// Run the CAM pipeline on a job version, the latest when none is named.
    Run {
        job: String,
        #[arg(long)]
        version: Option<String>,
    },
    /// Run the engine again on a result's stored manifest and record whether every digest agreed.
    Recheck { result: String },
    /// List every job with its state.
    List,
    /// Show one job version's declaration, its versions and its results.
    Show {
        job: String,
        #[arg(long)]
        version: Option<String>,
    },
    /// Show one pipeline result: stages, findings, numbers and the tool check.
    Result { result: String },
    /// Show the setup sheet of one pipeline result, for the person at the machine.
    SetupSheet { result: String },
}

fn version(text: Option<String>) -> Result<Option<Digest>, Error> {
    text.as_deref().map(Digest::parse).transpose()
}

pub(super) fn request(action: Action) -> Result<Request, Error> {
    let command = match action {
        Action::Import { file } => JobCommand::Import {
            bytes: read_bounded("job file", &file, MAX_JOB_FILE_BYTES as u64)?,
        },
        Action::Run { job, version: v } => JobCommand::Run {
            job: JobId::parse(&job)?,
            version: version(v)?,
        },
        Action::Recheck { result } => JobCommand::Recheck {
            result: Digest::parse(&result)?,
        },
        Action::List => JobCommand::List,
        Action::Show { job, version: v } => JobCommand::Show {
            job: JobId::parse(&job)?,
            version: version(v)?,
        },
        Action::Result { result } => JobCommand::ShowResult {
            result: Digest::parse(&result)?,
        },
        Action::SetupSheet { result } => JobCommand::SetupSheet {
            result: Digest::parse(&result)?,
        },
    };
    Ok(Request::Command(Box::new(Command::Job(command))))
}
