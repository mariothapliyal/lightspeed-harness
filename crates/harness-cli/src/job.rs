//! `lsh job`: machining jobs. Import a job file, run the CAM pipeline on it,
//! recheck a result, and read jobs, results, the release gate and setup sheets. A named person
//! accepts findings, approves results and records qualification steps; the
//! shop declares its stock, fixtures, machine setups and material force data. Nothing here talks to a machine.

use std::path::PathBuf;

use clap::Subcommand;
use harness_core::job::editor::{Draft, MAX_DRAFT_BYTES};
use harness_core::job::forces::{ForcesDraft, MAX_FORCES_DRAFT_BYTES};
use harness_core::job::setup::{SetupDraft, MAX_SETUP_DRAFT_BYTES};
use harness_core::job::{JobCommand, MAX_JOB_FILE_BYTES};
use harness_core::{Command, Digest, Error, FixtureId, JobId, SetupId, StockId};

use super::{draft_file, read_bounded, spec_file, Request};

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
    /// Show the planned toolpath of one pipeline result, in part coordinates:
    /// stock, envelope, fixtures, each operation's moves and the findings.
    Toolpath { result: String },
    /// Read the release gate for one pipeline result, condition by condition.
    /// Exits 3 when the gate does not pass. Never prints the program.
    Gate { result: String },
    /// Export the released program of one pipeline result to a file. The hub
    /// runs the release gate again under its locks; only when it passes does
    /// it store the program, release record, evidence bundle and setup sheet
    /// and give the text, which is written to `--out`. A refusal writes
    /// nothing: a file it created is removed, an existing one is unchanged.
    Export {
        result: String,
        #[arg(long)]
        out: PathBuf,
    },
    /// Save the program for the machine's next qualification step only, as a
    /// named person: step 2, a dry run with no stock in the machine, or step
    /// 3, a test cut in soft material. The file and its setup sheet say so.
    /// It is not a release: every check and condition of the gate must pass
    /// but the machine's qualification. A refusal writes nothing.
    QualificationExport {
        result: String,
        /// 2 for the dry run, 3 for the test cut. It must be the next step.
        #[arg(long)]
        step: u8,
        #[arg(long)]
        out: PathBuf,
    },
    /// Accept one blocking finding of a result, as a named person, with a reason.
    AcceptFinding {
        result: String,
        finding: String,
        #[arg(long)]
        reason: String,
    },
    /// Approve a result's manifest and program for release, as a named person.
    Approve { result: String },
    /// Take back every standing approval of a result's manifest and program,
    /// as a named person, with a reason. Its program cannot be exported until
    /// someone approves it again. A release already made stays recorded, and
    /// a file already written is not stopped.
    WithdrawApproval {
        result: String,
        #[arg(long)]
        reason: String,
    },
    /// Record one qualification step (1 to 4, in order) for the shop machine
    /// of a result's job and the profile and post of its manifest, as a named person.
    Qualify {
        result: String,
        #[arg(long)]
        step: u8,
        /// Digest of a stored artifact that shows the step was done.
        #[arg(long)]
        evidence: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Declare a blank in the shop from a JSON specification.
    DeclareStock { stock: String, spec: PathBuf },
    /// Declare a piece of workholding in the shop from a JSON specification.
    DeclareFixture { fixture: String, spec: PathBuf },
    /// List the stock and fixture records of this tenant (the shop).
    ShopRecords,
    /// The job editor: check a draft (a new job's, with the hub's starting
    /// values for the work offset and stock corner, when no file is given)
    /// and answer with the form, every problem against its field, and the
    /// job file it composes. Writes nothing, unless `--record` is given:
    /// then, only when the draft has no problem, its job file is imported
    /// with `job import`'s own checks, as a new job or a new version.
    Draft {
        /// A draft file (`lightspeed-job-draft-1`), as the Mac app writes it.
        file: Option<PathBuf>,
        /// Fill a draft from this job's stored version, for its next version.
        #[arg(long, conflicts_with_all = ["file", "record"])]
        from: Option<String>,
        /// With --from: the version to fill from; the latest when not given.
        #[arg(long, requires = "from")]
        version: Option<String>,
        /// Import the draft's job file when it has no problem.
        #[arg(long, requires = "file")]
        record: bool,
    },
    /// The machine setup form: check a setup draft (an empty one when no
    /// file is given) and answer with the form, every problem against its
    /// field, and the setup it would declare. Writes nothing, unless
    /// `--declare` is given: then, only when the draft has no problem, the
    /// setup is declared in the shop through `job.declare_setup`.
    SetupForm {
        /// A setup draft file (`lightspeed-setup-draft-1`), as the Mac app writes it.
        file: Option<PathBuf>,
        /// Fill a draft from this declared setup, with its setup id and
        /// profile version left to their fills.
        #[arg(long, conflicts_with_all = ["file", "declare"])]
        from: Option<String>,
        /// Declare the setup when the draft has no problem.
        #[arg(long, requires = "file")]
        declare: bool,
    },
    /// The material force data form: check a force data draft (an empty one
    /// when no file is given) and answer with the form, every problem
    /// against its field, and the record it would declare. Writes nothing,
    /// unless `--declare` is given: then, only when the draft has no
    /// problem, it is declared in the shop through `job.declare_material_forces`.
    MaterialForm {
        /// A draft file (`lightspeed-material-forces-draft-1`), as the Mac app writes it.
        file: Option<PathBuf>,
        /// Declare the force data when the draft has no problem.
        #[arg(long, requires = "file")]
        declare: bool,
    },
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
        Action::Toolpath { result } => JobCommand::Toolpath {
            result: Digest::parse(&result)?,
        },
        Action::Gate { result } => JobCommand::Gate {
            result: Digest::parse(&result)?,
        },
        Action::AcceptFinding {
            result,
            finding,
            reason,
        } => JobCommand::AcceptFinding {
            result: Digest::parse(&result)?,
            finding: Digest::parse(&finding)?,
            reason,
        },
        Action::WithdrawApproval { result, reason } => JobCommand::WithdrawApproval {
            result: Digest::parse(&result)?,
            reason,
        },
        Action::Approve { result } => JobCommand::Approve {
            result: Digest::parse(&result)?,
        },
        Action::Qualify {
            result,
            step,
            evidence,
            note,
        } => JobCommand::Qualify {
            result: Digest::parse(&result)?,
            step,
            evidence: Digest::parse(&evidence)?,
            note,
        },
        Action::DeclareStock { stock, spec } => JobCommand::DeclareStock {
            stock: StockId::parse(&stock)?,
            spec: spec_file(&spec)?,
        },
        Action::DeclareFixture { fixture, spec } => JobCommand::DeclareFixture {
            fixture: FixtureId::parse(&fixture)?,
            spec: spec_file(&spec)?,
        },
        Action::ShopRecords => JobCommand::ShopRecords,
        Action::Draft {
            file,
            from,
            version: v,
            record,
        } => {
            let command = match (file, from) {
                (_, Some(job)) => JobCommand::DraftFrom {
                    job: JobId::parse(&job)?,
                    version: version(v)?,
                },
                (Some(file), None) => JobCommand::Draft {
                    draft: draft_file("draft file", &file, MAX_DRAFT_BYTES)?,
                },
                // A new job: the hub's starting values, typed over freely.
                (None, None) => JobCommand::Draft {
                    draft: Draft::new_job(),
                },
            };
            let command = Box::new(Command::Job(command));
            return Ok(if record {
                Request::RecordDraft(command)
            } else {
                Request::Command(command)
            });
        }
        Action::SetupForm {
            file,
            from,
            declare,
        } => {
            let draft = match &file {
                Some(file) => draft_file("setup draft file", file, MAX_SETUP_DRAFT_BYTES)?,
                None => SetupDraft::empty(),
            };
            let command = Box::new(Command::Job(JobCommand::SetupForm {
                draft,
                from: from.as_deref().map(SetupId::parse).transpose()?,
            }));
            return Ok(if declare {
                Request::DeclareSetup(command)
            } else {
                Request::Command(command)
            });
        }
        Action::MaterialForm { file, declare } => {
            let draft = match &file {
                Some(file) => draft_file("force data draft file", file, MAX_FORCES_DRAFT_BYTES)?,
                None => ForcesDraft::empty(),
            };
            let command = Box::new(Command::Job(JobCommand::MaterialForm { draft }));
            return Ok(if declare {
                Request::DeclareMaterialForces(command)
            } else {
                Request::Command(command)
            });
        }
        Action::QualificationExport { result, step, out } => {
            let command = JobCommand::QualificationExport {
                result: Digest::parse(&result)?,
                step,
            };
            return Ok(Request::Export(Box::new(Command::Job(command)), out));
        }
        Action::Export { result, out } => {
            let command = JobCommand::Export {
                result: Digest::parse(&result)?,
            };
            return Ok(Request::Export(Box::new(Command::Job(command)), out));
        }
    };
    Ok(Request::Command(Box::new(Command::Job(command))))
}
