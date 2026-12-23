//! Machining jobs: job files, pipeline results and the release gate's inputs.
//!
//! A job is one machining job file: a `harness-cam` job manifest for one part
//! revision, optionally wrapped with the shop machine and the library tools
//! it uses. The hub runs the CAM pipeline on it through a [`CamEngine`],
//! reads the stored reports itself, and records what it found. See
//! `docs/21-jobs-and-setup-sheets.md`.

use std::collections::BTreeSet;

use harness_kinematics::{ProfilePoint, ToolSegment};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{
    Digest, FixtureId, JobId, MaterialForcesId, SetupId, StockId, TenantId, ToolAssemblyId,
};
use crate::research::Number;
use crate::state::TenantState;
use crate::tooling::JobTool;

pub mod approval;
pub mod editor;
pub mod engine;
pub mod export;
pub mod forces;
pub mod plain;
pub mod qualification_export;
pub mod qualified;
pub mod reads;
pub mod records;
pub mod release;
pub mod release_gate;
pub mod reports;
pub mod requirements;
pub mod setup;
pub mod sheet;
pub mod stock;
pub mod toolpath;

pub use engine::{
    sections_order_unsaid, AxisSpan, CamEngine, EngineRun, GateEvidence, GateInput, GateOutcome,
    LibraryTool, ManifestSummary, OperationRef, ProfileIdentity, Program, Released, SectionsFrom,
    Stage, StockSize, Stopped, StructuralSection, TypedTool, WorkEstimate,
};
pub use records::{
    library_digest, Acceptance, Approval, FindingCounts, JobEnv, JobEvent, JobRecord, JobState,
    JobVersion, LibraryEntry, LibraryToolRef, MeasurementRef, PipelineResult, QualificationExport,
    QualificationKey, QualificationStep, Release, ResultRecord, StageRecord, ToolCheck,
    ToolCheckRow, VersionIndex, Withdrawal, WorkRecord, MAX_LIBRARY_TOOLS, MAX_RECORDED_FINDINGS,
    QUALIFICATION_STEPS, QUALIFY_BEFORE_PHASE_5,
};
pub use reports::{Facts, FindingRow, ReportDigests};
pub use stock::{
    size_agreement, FixtureKind, FixtureRecord, FixtureSpec, StockRecord, StockShape, StockSpec,
    STOCK_SIZE_TOLERANCE_MM,
};

use records::{check_tool_count, check_tool_ref};

/// The refusal when library tools are named with no spindle nose profile.
fn nose_required() -> Error {
    Error::invalid(
        "job file",
        "library tools need spindle_nose_mm, the spindle nose profile from the gauge line",
    )
}

/// The `format` word of a wrapped job file.
pub const JOB_FILE_FORMAT: &str = "lightspeed-job-1";
/// The largest job file accepted, the same as the CLI's configuration file limit.
pub const MAX_JOB_FILE_BYTES: usize = 1024 * 1024;
/// The most stock grid cells (the product of the divisions) a run may declare.
/// Checked before anything is compiled. Set by measurement: see page 21.
pub const GRID_CAP: u64 = 2_000_000;
/// The largest work estimate a run may have: cells times moves times
/// verification subdivisions, twice for stage 8. Set by measurement: see page 21.
pub const WORK_CAP: f64 = 1.2e11;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum JobCommand {
    /// Records a job file as a new version of its job.
    Import {
        #[serde(serialize_with = "canonical::serialize_bytes_digest")]
        bytes: Vec<u8>,
    },
    /// Runs the pipeline on a job version, the latest when none is named.
    Run { job: JobId, version: Option<Digest> },
    /// Runs the engine again on a result's stored manifest and records whether every digest agreed.
    Recheck { result: Digest },
    /// Every job with its state. Writes nothing.
    List,
    /// One job's declaration, versions and results. Writes nothing.
    Show { job: JobId, version: Option<Digest> },
    /// One pipeline result. Writes nothing.
    ShowResult { result: Digest },
    /// The setup sheet of one pipeline result. Writes nothing.
    SetupSheet { result: Digest },
    /// The planned toolpath of one pipeline result, in part coordinates,
    /// with the stock, envelope, fixtures and findings. Writes nothing.
    Toolpath { result: Digest },
    /// The release gate's answer for one pipeline result, condition by
    /// condition. Writes nothing, and never returns the program text.
    Gate { result: Digest },
    /// A named person accepts one blocking finding of a result, with a reason.
    AcceptFinding {
        result: Digest,
        finding: Digest,
        reason: String,
    },
    /// A named person approves a result's manifest and program.
    Approve { result: Digest },
    /// A named person takes back every standing approval of a result's
    /// manifest and program, with a reason.
    WithdrawApproval { result: Digest, reason: String },
    /// A named person records one qualification step for the shop machine
    /// of a result's job and the machine profile and post of its manifest.
    Qualify {
        result: Digest,
        step: u8,
        evidence: Digest,
        note: Option<String>,
    },
    /// Declares a blank in the shop.
    DeclareStock { stock: StockId, spec: StockSpec },
    /// Declares a piece of workholding in the shop.
    DeclareFixture {
        fixture: FixtureId,
        spec: FixtureSpec,
    },
    /// The shop's stock and fixture records. Writes nothing.
    ShopRecords,
    /// Runs the release gate under the locks and, only when it passes,
    /// stores the program, the release record, the evidence bundle and the
    /// setup sheet with `job_released` in one commit, and returns the program
    /// text for the file the person chose.
    Export { result: Digest },
    /// A named person saves the approved program for the next qualification
    /// step, 2 or 3, marked for that step only. Every check and condition of
    /// the gate must pass but the machine's qualification. Not a release.
    QualificationExport { result: Digest, step: u8 },
    /// The job editor's answer for a draft: the form, every problem against
    /// its field, and the job file `job.import` would record. Writes nothing.
    Draft { draft: editor::Draft },
    /// A draft filled from a stored job version, for its next version, with
    /// the editor's answer for it. Writes nothing.
    DraftFrom { job: JobId, version: Option<Digest> },
    /// The machine setup form's answer for a draft, or for a draft filled
    /// from a declared setup when `from` names one: the form, every problem
    /// against its field, and the setup it would declare. Writes nothing.
    SetupForm {
        draft: setup::SetupDraft,
        from: Option<SetupId>,
    },
    /// Declares a machine setup of a shop machine, in the shop.
    DeclareSetup {
        setup: SetupId,
        machine: String,
        spec: setup::SetupSpec,
    },
    /// The material force data form's answer for a draft: the form, every
    /// problem against its field, and the record it would declare. Writes nothing.
    MaterialForm { draft: forces::ForcesDraft },
    /// Declares a material's cutting force data, in the shop.
    DeclareMaterialForces {
        forces: MaterialForcesId,
        spec: forces::MaterialForcesSpec,
    },
}

command_names! {
    JobCommand {
        Self::Import { .. } => "job.import",
        Self::Run { .. } => "job.run",
        Self::Recheck { .. } => "job.recheck",
        Self::List => "job.list" reads,
        Self::Show { .. } => "job.show" reads,
        Self::ShowResult { .. } => "job.result" reads,
        Self::SetupSheet { .. } => "job.setup_sheet" reads,
        Self::Toolpath { .. } => "job.toolpath" reads,
        Self::Gate { .. } => "job.gate" reads,
        Self::AcceptFinding { .. } => "job.accept_finding",
        Self::Approve { .. } => "job.approve",
        Self::WithdrawApproval { .. } => "job.withdraw_approval",
        Self::Qualify { .. } => "job.qualify",
        Self::DeclareStock { .. } => "job.declare_stock",
        Self::DeclareFixture { .. } => "job.declare_fixture",
        Self::ShopRecords => "job.shop_records" reads,
        Self::Export { .. } => "job.export",
        Self::QualificationExport { .. } => "job.qualification_export",
        Self::Draft { .. } => "job.draft" reads,
        Self::DraftFrom { .. } => "job.draft_from" reads,
        Self::SetupForm { .. } => "job.setup_form" reads,
        Self::DeclareSetup { .. } => "job.declare_setup",
        Self::MaterialForm { .. } => "job.material_form" reads,
        Self::DeclareMaterialForces { .. } => "job.declare_material_forces",
    }
}

impl JobCommand {
    /// Whether the command reads the shop's records.
    pub fn reads_shop(&self) -> bool {
        matches!(
            self,
            Self::Import { .. }
                | Self::Show { .. }
                | Self::ShowResult { .. }
                | Self::SetupSheet { .. }
                | Self::Gate { .. }
                | Self::Draft { .. }
                | Self::DraftFrom { .. }
                | Self::SetupForm { .. }
                | Self::DeclareSetup { .. }
                | Self::MaterialForm { .. }
        )
    }
}

/// The refusal text when no shop tenant is configured.
pub const NO_SHOP: &str = "No shop is set, so the tool library, stock and fixtures cannot be checked. Set the shop tenant, then run the job again.";
/// What to do about it.
pub const NO_SHOP_HINT: &str =
    "Set the shop tenant in the app's Settings, or pass --shop to lsh. Nothing was changed.";

/// A library tool as the job file names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryToolSpec {
    pub assembly: ToolAssemblyId,
    pub station: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub structural_sections: Vec<StructuralSection>,
    /// Which end the sections start from: `tip`, with the last at the holder
    /// face. None on a file written before the order was fixed; one whose
    /// sections differ from end to end can no longer be imported without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_sections_from: Option<SectionsFrom>,
    /// Whether the cutter cuts at its centre, for a cutter whose record in the
    /// tool library does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub centre_cutting: Option<bool>,
}

/// One point of a spindle nose outline: a height above the gauge line and
/// a radius.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NosePoint {
    pub z_mm: Number,
    pub radius_mm: Number,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wrapper {
    #[allow(dead_code)]
    format: String,
    machine: String,
    #[serde(default)]
    spindle_nose_mm: Option<Vec<NosePoint>>,
    #[serde(default)]
    library_tools: Vec<LibraryToolSpec>,
    manifest: Value,
}

/// A parsed job file: a wrapped manifest, or a bare one.
#[derive(Clone, Debug, PartialEq)]
pub struct JobFile {
    /// The shop machine. None for a bare manifest.
    pub machine: Option<String>,
    pub spindle_nose: Option<ToolSegment>,
    pub library_tools: Vec<LibraryToolSpec>,
    /// The manifest's JSON bytes, as the engine reads them.
    pub manifest: Vec<u8>,
}

impl JobFile {
    /// Reads job file bytes. A JSON object with a `format` field is a wrapper;
    /// any other object is a bare manifest.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_JOB_FILE_BYTES {
            return Err(Error::invalid(
                "job file",
                format!(
                    "it is {} bytes, more than the {MAX_JOB_FILE_BYTES} byte limit",
                    bytes.len()
                ),
            ));
        }
        let value: Value = serde_json::from_slice(bytes)
            .map_err(|error| Error::invalid("job file", format!("it is not JSON: {error}")))?;
        Self::from_value(value, Some(bytes))
    }

    /// Reads a job file from an already-parsed JSON `Value`, avoiding a second parse.
    pub(crate) fn from_value(value: Value, raw_bytes: Option<&[u8]>) -> Result<Self> {
        let Value::Object(object) = &value else {
            return Err(Error::invalid("job file", "it is not a JSON object"));
        };
        let Some(format) = object.get("format") else {
            let manifest = match raw_bytes {
                Some(bytes) => bytes.to_vec(),
                None => serde_json::to_vec(&value)?,
            };
            return Ok(Self {
                machine: None,
                spindle_nose: None,
                library_tools: Vec::new(),
                manifest,
            });
        };
        if format.as_str() != Some(JOB_FILE_FORMAT) {
            return Err(Error::invalid(
                "job file format",
                format!("it is {format}, and only {JOB_FILE_FORMAT} is read"),
            ));
        }
        let wrapper: Wrapper = serde_json::from_value(value)
            .map_err(|error| Error::invalid("job file", error.to_string()))?;
        let spindle_nose = wrapper.spindle_nose_mm.map(|points| ToolSegment {
            profile: points
                .into_iter()
                .map(|point| ProfilePoint {
                    z_mm: point.z_mm.get(),
                    radius_mm: point.radius_mm.get(),
                })
                .collect(),
        });
        Ok(Self {
            machine: Some(wrapper.machine),
            spindle_nose,
            library_tools: wrapper.library_tools,
            manifest: serde_json::to_vec(&wrapper.manifest)?,
        })
    }

    pub fn tool_refs(&self) -> Vec<LibraryToolRef> {
        self.library_tools
            .iter()
            .map(|tool| LibraryToolRef {
                assembly: tool.assembly.clone(),
                station: tool.station,
            })
            .collect()
    }

    /// The rules between the manifest and the library tools that need no
    /// shop: ids the hub can record, the tool count, stations and names.
    pub fn check_against(&self, summary: &ManifestSummary) -> Result<()> {
        JobId::parse(&summary.job_id)?;
        StockId::parse(&summary.stock_record_id)?;
        for fixture in &summary.fixture_record_ids {
            FixtureId::parse(fixture)?;
        }
        check_tool_count(self.library_tools.len())?;
        if !self.library_tools.is_empty() {
            let Some(nose) = &self.spindle_nose else {
                return Err(nose_required());
            };
            if nose.profile.first().map(|point| point.z_mm) != Some(0.0) {
                return Err(Error::invalid(
                    "spindle nose",
                    "its profile must start at z 0, the gauge line",
                ));
            }
        }
        let mut assemblies = BTreeSet::new();
        let mut stations: BTreeSet<u32> = summary
            .typed_tools
            .iter()
            .map(|tool| tool.tool_number)
            .collect();
        for tool in &self.library_tools {
            if summary
                .typed_tools
                .iter()
                .any(|typed| typed.record_id == tool.assembly.as_str())
            {
                return Err(Error::invalid(
                    "library tools",
                    format!(
                        "{} is also a typed tool in the manifest; name it in one place only",
                        tool.assembly
                    ),
                ));
            }
            check_tool_ref(&tool.assembly, tool.station, &mut assemblies)?;
            if sections_order_unsaid(&tool.structural_sections, tool.structural_sections_from) {
                return Err(Error::invalid(
                    "library tools",
                    format!(
                        "{} has {} structural sections and does not say which end they start from; list them from the tip up to the holder face, and add \"structural_sections_from\": \"tip\"",
                        tool.assembly,
                        tool.structural_sections.len()
                    ),
                ));
            }
            if !stations.insert(tool.station) {
                return Err(Error::invalid(
                    "library tools",
                    format!(
                        "two tools are on station {}; give each tool its own station",
                        tool.station
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Builds each library tool from the shop's records as they are now.
    pub fn resolve_library(&self, shop: &TenantState) -> Result<Resolution> {
        let mut resolution = Resolution::default();
        let Some(machine) = &self.machine else {
            return Ok(resolution);
        };
        if !shop.machine_profiles.contains_key(machine) {
            return Err(Error::not_found("machine profile", machine));
        }
        if self.library_tools.is_empty() {
            return Ok(resolution);
        }
        let Some(nose) = &self.spindle_nose else {
            return Err(nose_required());
        };
        for spec in &self.library_tools {
            let entry = library_entry(shop, &spec.assembly, spec.station)?;
            let mut tool = shop.tooling.engine_tool(&spec.assembly, nose)?;
            match (tool.centre_cutting, spec.centre_cutting) {
                (Some(record), Some(job)) if record != job => {
                    return Err(Error::invalid(
                        "library tools",
                        format!(
                            "the job says {} {} at its centre, and its cutter's record in the tool library says it {}; leave centre_cutting out of the job",
                            spec.assembly,
                            if job { "cuts" } else { "does not cut" },
                            if record { "does" } else { "does not" },
                        ),
                    ))
                }
                (record, job) => tool.centre_cutting = record.or(job),
            }
            resolution.entries.push(entry);
            resolution.tools.push(LibraryTool {
                record_id: spec.assembly.to_string(),
                station: spec.station,
                tool,
                structural_sections: spec.structural_sections.clone(),
                structural_sections_from: spec.structural_sections_from,
            });
        }
        Ok(resolution)
    }
}

/// One library tool as the shop's records give it now. Refuses an unknown or
/// dismantled assembly.
pub fn library_entry(
    shop: &TenantState,
    assembly: &ToolAssemblyId,
    station: u32,
) -> Result<LibraryEntry> {
    let tooling = &shop.tooling;
    let record = tooling.assembly(assembly)?;
    if let Some(closed) = &record.dismantled {
        return Err(Error::invalid(
            "tool assembly",
            format!("{assembly} is dismantled: {}", closed.reason),
        ));
    }
    let cutter = tooling.cutter(&record.spec.cutter)?;
    let holder = tooling.holder(&record.spec.holder)?;
    let status = tooling.serial(&record.spec.serial)?.status();
    Ok(LibraryEntry {
        assembly: assembly.clone(),
        station,
        assembly_digest: record.digest.clone(),
        cutter: record.spec.cutter.clone(),
        cutter_digest: cutter.digest.clone(),
        holder: record.spec.holder.clone(),
        holder_digest: holder.digest.clone(),
        stick_out_mm: record.spec.stick_out_mm,
        declared_gauge_mm: record.declared_gauge_mm,
        measurement: record.latest().map(|latest| MeasurementRef {
            number: record.measurements.len() as u32,
            by: latest.by.clone(),
            at_ms: latest.at_ms,
            gauge_length_mm: latest.input.gauge_length_mm,
        }),
        status: status.as_str().to_owned(),
    })
}

/// Text with its first letter upper case, as it starts a sentence or a heading.
fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The import's own checks on job file bytes, before anything is recorded:
/// the same ones `job.import` runs. Gives the resolved manifest.
pub struct ImportCheck {
    pub file: JobFile,
    pub summary: ManifestSummary,
    pub resolved: Vec<u8>,
}

/// Reads job file bytes as `job.import` does. `Ok(None)` when the file names
/// a shop machine and no shop is set.
pub fn check_import(
    cam: &dyn CamEngine,
    tenant: &TenantId,
    state: &TenantState,
    shop: Option<&TenantState>,
    bytes: &[u8],
) -> Result<Option<ImportCheck>> {
    let file = JobFile::parse(bytes)?;
    let summary = cam.read(&file.manifest)?;
    if &summary.tenant != tenant {
        return Err(Error::invalid(
            "job manifest",
            format!(
                "its tenant is {}, not {tenant}; a job is imported into the tenant it names",
                summary.tenant
            ),
        ));
    }
    if !state.revisions.contains_key(&summary.revision) {
        return Err(Error::not_found("revision", &summary.revision));
    }
    file.check_against(&summary)?;
    let resolution = match (&file.machine, shop) {
        (None, _) => Resolution::default(),
        (Some(_), None) => return Ok(None),
        (Some(_), Some(shop)) => file.resolve_library(shop)?,
    };
    let resolved = cam.resolve(&file.manifest, &resolution.tools)?;
    Ok(Some(ImportCheck {
        file,
        summary,
        resolved,
    }))
}

/// The library tools of a job, built from the shop.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resolution {
    pub tools: Vec<LibraryTool>,
    pub entries: Vec<LibraryEntry>,
}

impl Resolution {
    pub fn digest(&self) -> Result<Option<Digest>> {
        library_digest(&self.entries)
    }
}

/// Says which library tools differ between two resolutions, in words. Only
/// what goes into the manifest counts, as the gate judges it: a new
/// measurement of the same length and a new status change no program.
pub fn library_changes(before: &[LibraryEntry], now: &[LibraryEntry]) -> Vec<String> {
    let length = |entry: &LibraryEntry| entry.measurement.as_ref().map(|m| m.gauge_length_mm);
    // The entry without what does not reach the manifest.
    let declared = |entry: &LibraryEntry| LibraryEntry {
        measurement: None,
        status: String::new(),
        ..entry.clone()
    };
    let mut changes = Vec::new();
    for entry in before {
        match now.iter().find(|found| found.assembly == entry.assembly) {
            None => changes.push(format!("{} can no longer be used", entry.assembly)),
            Some(found) if length(found) != length(entry) => {
                changes.push(format!("{} was measured again", entry.assembly));
            }
            Some(found) if declared(found) != declared(entry) => {
                changes.push(format!("{} changed", entry.assembly));
            }
            Some(_) => {}
        }
    }
    changes
}

/// Why a resolution of the library tools no longer gives the recorded
/// manifest, in words: each change, or that a library tool changed.
pub fn library_change_text(before: &[LibraryEntry], now: &[LibraryEntry]) -> String {
    let changes = library_changes(before, now);
    if changes.is_empty() {
        "a library tool changed".to_owned()
    } else {
        changes.join("; ")
    }
}

/// The tool check for a job's library tools on its machine, from the shop's records.
pub fn tool_check(
    shop: &TenantState,
    machine: Option<&str>,
    tools: &[LibraryToolRef],
) -> ToolCheck {
    let Some(machine) = machine.filter(|_| !tools.is_empty()) else {
        return ToolCheck::NotApplicable;
    };
    let wanted: Vec<JobTool> = tools
        .iter()
        .map(|tool| JobTool {
            assembly: tool.assembly.clone(),
            station: Some(tool.station),
        })
        .collect();
    match shop
        .tooling
        .check_job(machine, &wanted, &shop.tooling_env())
    {
        Ok((passed, checks)) => ToolCheck::Checked {
            machine: machine.to_owned(),
            passed,
            reasons: Vec::new(),
            tools: checks
                .into_iter()
                .zip(tools)
                .map(|(check, tool)| ToolCheckRow {
                    assembly: check.assembly,
                    expected_station: tool.station,
                    station: check.station,
                    passed: check.passed,
                    reasons: check.reasons,
                })
                .collect(),
        },
        Err(error) => ToolCheck::Checked {
            machine: machine.to_owned(),
            passed: false,
            reasons: vec![error.to_string()],
            tools: Vec::new(),
        },
    }
}

/// Cuts `text` to at most `max` bytes on a character boundary, marking the cut.
pub(crate) fn bounded_text(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", text.get(..end).unwrap_or_default())
}
