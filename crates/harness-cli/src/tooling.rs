//! `lsh tooling`: the tool library, machine loading, life and cutting data.

use std::path::PathBuf;

use clap::Subcommand;
use harness_core::research::Number;
use harness_core::tooling::{JobTool, MeasureMethod, MeasurementInput, ToolNeed, ToolStatus};
use harness_core::{
    Command, CutterId, CutterSerial, Digest, Error, HolderId, ToolAssemblyId, ToolingCommand,
};

use super::{spec_file, word, Request};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Define a cutter from a JSON specification.
    DefineCutter { cutter: String, spec: PathBuf },
    /// Define a holder from a JSON specification.
    DefineHolder { holder: String, spec: PathBuf },
    /// Put a physical cutter (by serial) in a holder, from a JSON specification.
    Assemble { assembly: String, spec: PathBuf },
    /// Record a measurement of an assembly. Out of tolerance is a finding.
    Measure {
        assembly: String,
        #[arg(long)]
        gauge_length: f64,
        #[arg(long)]
        diameter: Option<f64>,
        /// presetter, on_machine_setter, touch_probe or manual.
        #[arg(long)]
        method: String,
        #[arg(long)]
        instrument: String,
        /// The declared machine it was measured on, if on a machine.
        #[arg(long)]
        machine: Option<String>,
        /// Digest of a stored artifact, such as a presetter printout.
        #[arg(long)]
        evidence: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Take a cutter out of its holder. The assembly then takes no more changes.
    Dismantle {
        assembly: String,
        #[arg(long)]
        reason: String,
    },
    /// Declare a machine's tool capacity from a JSON specification.
    DeclareCapacity { machine: String, spec: PathBuf },
    /// Load an assembly into a machine station.
    Load {
        assembly: String,
        #[arg(long)]
        machine: String,
        #[arg(long)]
        station: u32,
    },
    /// Take an assembly out of its machine station.
    Unload { assembly: String },
    /// Declare a cutter's life limit in minutes, uses, or both.
    SetLife {
        serial: String,
        #[arg(long)]
        minutes: Option<f64>,
        #[arg(long)]
        count: Option<u32>,
        #[arg(long)]
        reason: String,
    },
    /// Record cutting time or uses against a cutter.
    RecordUse {
        serial: String,
        #[arg(long)]
        minutes: Option<f64>,
        #[arg(long)]
        count: Option<u32>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Change a cutter's status: in_service, worn, broken or retired.
    SetStatus {
        serial: String,
        #[arg(long)]
        status: String,
        #[arg(long)]
        reason: String,
    },
    /// Record cutting data for a cutter from a JSON specification.
    RecordCuttingData { cutter: String, spec: PathBuf },
    /// List a cutter's cutting data, newest first, never averaged.
    CuttingData {
        cutter: String,
        #[arg(long)]
        material: Option<String>,
        #[arg(long)]
        machine: Option<String>,
    },
    /// Show one assembly with its cutter's life and status.
    Show { assembly: String },
    /// Which loaded tools on a machine meet a need.
    Find {
        #[arg(long)]
        machine: String,
        /// flat, ball, bull_nose, drill, spot_drill, chamfer or engraving.
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        min_diameter: Option<f64>,
        #[arg(long)]
        max_diameter: Option<f64>,
        #[arg(long)]
        min_reach: Option<f64>,
        /// Only tools with cutting data for this material.
        #[arg(long)]
        material: Option<String>,
    },
    /// Whether every tool a job names is loaded and usable. Exits 3 when not.
    CheckJob {
        #[arg(long)]
        machine: String,
        /// An assembly, or ASSEMBLY@STATION for the station the job expects.
        /// Give it once per tool.
        #[arg(long = "tool", required = true)]
        tools: Vec<String>,
    },
    /// Every assembly, machine station, definition and serial, with whether
    /// each tool is usable and why not.
    Overview,
}

fn number(value: f64) -> Result<Number, Error> {
    Number::new(value)
}

fn optional(value: Option<f64>) -> Result<Option<Number>, Error> {
    value.map(number).transpose()
}

fn job_tool(entry: &str) -> Result<JobTool, Error> {
    let (assembly, station) = match entry.split_once('@') {
        Some((assembly, station)) => {
            let station = station.parse().map_err(|_| {
                Error::invalid("tool", format!("{station} is not a station number"))
            })?;
            (assembly, Some(station))
        }
        None => (entry, None),
    };
    Ok(JobTool {
        assembly: ToolAssemblyId::parse(assembly)?,
        station,
    })
}

pub(super) fn request(action: Action) -> Result<Request, Error> {
    let command = match action {
        Action::DefineCutter { cutter, spec } => ToolingCommand::DefineCutter {
            cutter: CutterId::parse(&cutter)?,
            spec: spec_file(&spec)?,
        },
        Action::DefineHolder { holder, spec } => ToolingCommand::DefineHolder {
            holder: HolderId::parse(&holder)?,
            spec: spec_file(&spec)?,
        },
        Action::Assemble { assembly, spec } => ToolingCommand::Assemble {
            assembly: ToolAssemblyId::parse(&assembly)?,
            spec: spec_file(&spec)?,
        },
        Action::Measure {
            assembly,
            gauge_length,
            diameter,
            method,
            instrument,
            machine,
            evidence,
            note,
        } => ToolingCommand::Measure {
            assembly: ToolAssemblyId::parse(&assembly)?,
            measurement: MeasurementInput {
                gauge_length_mm: number(gauge_length)?,
                diameter_mm: optional(diameter)?,
                method: word::<MeasureMethod>("method", &method)?,
                instrument,
                machine,
                evidence: evidence.as_deref().map(Digest::parse).transpose()?,
                note,
            },
        },
        Action::Dismantle { assembly, reason } => ToolingCommand::Dismantle {
            assembly: ToolAssemblyId::parse(&assembly)?,
            reason,
        },
        Action::DeclareCapacity { machine, spec } => ToolingCommand::DeclareCapacity {
            machine,
            spec: spec_file(&spec)?,
        },
        Action::Load {
            assembly,
            machine,
            station,
        } => ToolingCommand::Load {
            assembly: ToolAssemblyId::parse(&assembly)?,
            machine,
            station,
        },
        Action::Unload { assembly } => ToolingCommand::Unload {
            assembly: ToolAssemblyId::parse(&assembly)?,
        },
        Action::SetLife {
            serial,
            minutes,
            count,
            reason,
        } => ToolingCommand::SetLife {
            serial: CutterSerial::parse(&serial)?,
            minutes: optional(minutes)?,
            count,
            reason,
        },
        Action::RecordUse {
            serial,
            minutes,
            count,
            note,
        } => ToolingCommand::RecordUse {
            serial: CutterSerial::parse(&serial)?,
            minutes: optional(minutes)?,
            count,
            note,
        },
        Action::SetStatus {
            serial,
            status,
            reason,
        } => ToolingCommand::SetStatus {
            serial: CutterSerial::parse(&serial)?,
            status: word::<ToolStatus>("status", &status)?,
            reason,
        },
        Action::RecordCuttingData { cutter, spec } => ToolingCommand::RecordCuttingData {
            cutter: CutterId::parse(&cutter)?,
            spec: spec_file(&spec)?,
        },
        Action::CuttingData {
            cutter,
            material,
            machine,
        } => ToolingCommand::CuttingData {
            cutter: CutterId::parse(&cutter)?,
            material,
            machine,
        },
        Action::Show { assembly } => ToolingCommand::Show {
            assembly: ToolAssemblyId::parse(&assembly)?,
        },
        Action::Find {
            machine,
            kind,
            min_diameter,
            max_diameter,
            min_reach,
            material,
        } => ToolingCommand::Find {
            machine,
            need: ToolNeed {
                kind: kind.as_deref().map(|text| word("kind", text)).transpose()?,
                min_diameter_mm: optional(min_diameter)?,
                max_diameter_mm: optional(max_diameter)?,
                min_reach_mm: optional(min_reach)?,
                material,
            },
        },
        Action::CheckJob { machine, tools } => ToolingCommand::CheckJob {
            machine,
            tools: tools
                .iter()
                .map(|entry| job_tool(entry))
                .collect::<Result<_, _>>()?,
        },
        Action::Overview => ToolingCommand::Overview,
    };
    Ok(Request::Command(Box::new(Command::Tooling(command))))
}
