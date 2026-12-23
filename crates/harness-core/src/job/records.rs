//! Job records: imported versions, pipeline results and rechecks.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::approval::ApprovalBasis;
use super::engine::{ProfileIdentity, Stage, Stopped};
use super::forces::{self, MaterialForcesRecord, MaterialForcesSpec};
use super::qualification_export::{self, EXPORT_FOR_QUALIFICATION};
use super::qualified;
use super::reports::{Facts, FindingRow, ReportDigests, CODES, FINDING_STAGES, SEVERITIES};
use super::setup::{self, SetupRecord, SetupSpec};
use super::stock::{FixtureRecord, FixtureSpec, StockRecord, StockSpec};
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{
    ActorId, CutterId, Digest, FixtureId, HolderId, JobId, MaterialForcesId, PartId, SetupId,
    StockId, TenantId, ToolAssemblyId,
};
use crate::research::Number;
use crate::revision::RevisionContent;
use crate::sourcing::SourcingState;
use crate::state::{check_text, ArtifactInfo, MAX_FIELD_LEN, MAX_STATEMENT_LEN};
use crate::study::rfc3339;

/// Most library tools one job file may name. Keeps the import and result
/// events well under the event line limit.
pub const MAX_LIBRARY_TOOLS: usize = 16;
/// Most findings a result records one by one. Beyond it, counts only.
pub const MAX_RECORDED_FINDINGS: usize = 200;
/// Most digest names a recheck lists as differing.
const MAX_DIFFERED: usize = 16;

/// Refuses a job file that names more library tools than allowed.
pub(crate) fn check_tool_count(count: usize) -> Result<()> {
    if crate::rules::over(count, MAX_LIBRARY_TOOLS) {
        return Err(Error::invalid(
            "job file",
            format!("it names {count} library tools; at most {MAX_LIBRARY_TOOLS} are allowed"),
        ));
    }
    Ok(())
}

/// Refuses a library tool on station 0, or named twice. `named` holds the
/// tools seen so far.
pub(crate) fn check_tool_ref<'a>(
    assembly: &'a ToolAssemblyId,
    station: u32,
    named: &mut BTreeSet<&'a ToolAssemblyId>,
) -> Result<()> {
    if station == 0 {
        return Err(Error::invalid(
            "library tool station",
            format!("{assembly} names station 0; stations start at 1"),
        ));
    }
    if !named.insert(assembly) {
        return Err(Error::invalid(
            "library tools",
            format!("{assembly} is named twice"),
        ));
    }
    Ok(())
}

/// The digest of a library list; none when the list is empty.
pub fn library_digest(entries: &[LibraryEntry]) -> Result<Option<Digest>> {
    if entries.is_empty() {
        Ok(None)
    } else {
        Ok(Some(canonical::digest(&entries)?))
    }
}

/// A library tool a job file names, and the station it expects.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryToolRef {
    pub assembly: ToolAssemblyId,
    pub station: u32,
}

/// The latest measurement of a library tool when the job ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasurementRef {
    /// Its position among the assembly's measurements, from 1.
    pub number: u32,
    pub by: ActorId,
    pub at_ms: u64,
    pub gauge_length_mm: Number,
}

/// One library tool as it was when the job ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub assembly: ToolAssemblyId,
    pub station: u32,
    pub assembly_digest: Digest,
    pub cutter: CutterId,
    pub cutter_digest: Digest,
    pub holder: HolderId,
    pub holder_digest: Digest,
    pub stick_out_mm: Number,
    pub declared_gauge_mm: Number,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement: Option<MeasurementRef>,
    /// The cutter's status word.
    pub status: String,
}

/// One tool's answer from the tool check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCheckRow {
    pub assembly: ToolAssemblyId,
    pub expected_station: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<u32>,
    pub passed: bool,
    pub reasons: Vec<String>,
}

/// Whether every library tool the job names is loaded and usable on its machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ToolCheck {
    /// The job names no library tools.
    NotApplicable,
    Checked {
        machine: String,
        passed: bool,
        /// Why the check could not be made for the machine as a whole, if so.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        reasons: Vec<String>,
        tools: Vec<ToolCheckRow>,
    },
}

impl ToolCheck {
    pub fn word(&self) -> &'static str {
        match self {
            Self::NotApplicable => "not_applicable",
            Self::Checked { passed: true, .. } => "passed",
            Self::Checked { passed: false, .. } => "failed",
        }
    }
}

/// One stage of a result: whether it was done and its stored output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageRecord {
    pub stage: Stage,
    pub done: bool,
    /// The artifact holding the stage's output, where one is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Digest>,
}

/// How many findings of each severity, all of them, recorded or not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingCounts {
    pub blocking: u64,
    pub uncertain: u64,
}

impl FindingCounts {
    pub fn total(&self) -> u64 {
        self.blocking + self.uncertain
    }

    pub fn of(findings: &[FindingRow]) -> Self {
        let mut counts = Self::default();
        for finding in findings {
            if finding.severity == "uncertain" {
                counts.uncertain += 1;
            } else {
                counts.blocking += 1;
            }
        }
        counts
    }
}

/// The work estimate a run was allowed under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkRecord {
    pub divisions: [u32; 3],
    pub cells: u64,
    pub moves: u64,
    pub subdivisions: u32,
    /// Finding the metal each move meets. None on a run from before engine
    /// revision 16, which did not count it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metal: Option<u64>,
    /// Cells times moves times subdivisions, twice for stage 8, and `metal`.
    pub work: Number,
}

/// One execution of the CAM stages on one resolved manifest. Its digest is the result id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineResult {
    pub job: JobId,
    pub version: Digest,
    pub revision: Digest,
    /// The resolved manifest: its artifact digest, which is the manifest digest.
    pub manifest: Digest,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library: Vec<LibraryEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_digest: Option<Digest>,
    pub tool_check: ToolCheck,
    pub engine: u32,
    pub stages: Vec<StageRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<Stopped>,
    pub digests: ReportDigests,
    pub facts: Facts,
    /// The first findings, up to [`MAX_RECORDED_FINDINGS`].
    pub findings: Vec<FindingRow>,
    pub finding_counts: FindingCounts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<WorkRecord>,
    /// Finding detail text, cutting numbers and time per operation, volumes
    /// and the tolerance floor.
    pub summary: Digest,
}

impl PipelineResult {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    /// Every artifact the result rests on.
    pub fn artifacts(&self) -> impl Iterator<Item = &Digest> {
        [&self.manifest, &self.summary]
            .into_iter()
            .chain(self.stages.iter().filter_map(|stage| stage.output.as_ref()))
    }

    /// The stored output of one stage.
    pub fn output(&self, stage: Stage) -> Option<&Digest> {
        self.stages
            .iter()
            .find(|record| record.stage == stage)
            .and_then(|record| record.output.as_ref())
    }

    /// Whether the result passed: every stage done, no finding, and every check true.
    pub fn passed(&self) -> bool {
        self.stopped.is_none() && self.finding_counts.total() == 0 && self.facts.all_passed()
    }

    /// The state word of a result.
    pub fn state(&self) -> &'static str {
        if self.stopped.is_some() {
            "stopped"
        } else if self.passed() {
            "clean"
        } else {
            "findings"
        }
    }
}

/// A record of a machining job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobEvent {
    JobImported {
        job: JobId,
        /// The job file's artifact digest.
        version: Digest,
        revision: Digest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        library_tools: Vec<LibraryToolRef>,
        /// An artifact holding the manifest summary and its display rows.
        summary: Digest,
        /// Absent in records made before the hub wrote it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<VersionIndex>,
    },
    JobPipelineRecorded {
        result: Digest,
        content: Box<PipelineResult>,
    },
    JobPipelineRechecked {
        result: Digest,
        engine: u32,
        agreed: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        differed: Vec<String>,
        engine_changed: bool,
    },
    /// A named person accepts one blocking finding of one resolved manifest.
    /// The person and time are the event's.
    JobFindingAccepted {
        /// The result the finding was read from.
        result: Digest,
        manifest: Digest,
        finding: Digest,
        reason: String,
    },
    /// A named person approves one resolved manifest and its program.
    JobApproved {
        result: Digest,
        manifest: Digest,
        program: Digest,
        /// What the approval rests on beside the two it names, as it was read
        /// by its maker. Absent in entries from before it was written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        basis: Option<Box<ApprovalBasis>>,
    },
    /// A named person takes back every approval of one manifest and program
    /// that was not taken back before, whoever gave it. A release already
    /// made stays as it was.
    JobApprovalWithdrawn {
        result: Digest,
        manifest: Digest,
        program: Digest,
        reason: String,
    },
    /// A named person attests one step of the qualification of a shop
    /// machine with a machine profile and post, with a stored evidence file.
    JobQualificationRecorded {
        /// The result whose manifest the profile and post were read from.
        result: Digest,
        key: QualificationKey,
        /// 1 to 4, in strict order.
        step: u8,
        evidence: Digest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        /// The marked program the step was run from, for a step that runs
        /// one. None on a step recorded before the hub asked for it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        export: Option<Digest>,
    },
    /// The approved program saved for one qualification step only. Not a
    /// release. The artifacts are stored in the same commit.
    JobQualificationExported {
        result: Digest,
        key: QualificationKey,
        /// 2 or 3, the steps that run a program.
        step: u8,
        /// The approved program's digest. That program is not stored.
        program: Digest,
        /// The marked program text, stored.
        file: Digest,
        /// The setup sheet for this step, in canonical JSON.
        sheet: Digest,
        /// The shop tenant the gate was judged against.
        shop: TenantId,
        engine: u32,
    },
    /// A blank declared in the shop. Never changed: a changed blank is a new id.
    StockDeclared {
        stock: StockId,
        digest: Digest,
        spec: StockSpec,
    },
    /// A piece of workholding declared in the shop. Never changed.
    FixtureDeclared {
        fixture: FixtureId,
        digest: Digest,
        spec: FixtureSpec,
    },
    /// A machine setup of a shop machine, declared in the shop from a hub
    /// template. Never changed: a changed setup is a new id.
    MachineSetupDeclared {
        setup: SetupId,
        machine: String,
        /// The digest of the shop machine's record in force when declared.
        machine_record: Digest,
        digest: Digest,
        spec: SetupSpec,
    },
    /// A material's cutting force data, declared in the shop. Never
    /// changed: changed force data is a new id.
    MaterialForcesDeclared {
        forces: MaterialForcesId,
        digest: Digest,
        spec: MaterialForcesSpec,
    },
    /// The release gate passed and the program was exported. The artifacts
    /// are stored in the same commit. The store names each by the SHA-256 of
    /// its bytes, so the program text is the artifact `program` and the
    /// release record is the artifact `release`. No file path is recorded.
    JobReleased {
        result: Digest,
        /// The release digest: the canonical digest of the release record.
        release: Digest,
        /// The program digest, which is the stored program text's artifact.
        program: Digest,
        /// The evidence bundle the gate gave.
        evidence: Digest,
        /// The full setup sheet as released, in canonical JSON, so its
        /// artifact digest is its `sheet_digest`.
        sheet: Digest,
        /// The shop tenant whose machine, tools, stock and fixtures the
        /// checks and condition 7 were judged against. The sheet names it
        /// too, with the record digests.
        shop: TenantId,
        /// The engine revision that made the program again and ran the gate.
        engine: u32,
    },
}

impl JobEvent {
    /// Artifacts this record relies on, which must be readable when it is written.
    pub fn artifacts(&self) -> Vec<&Digest> {
        match self {
            Self::JobImported {
                version, summary, ..
            } => vec![version, summary],
            Self::JobPipelineRecorded { content, .. } => content.artifacts().collect(),
            Self::JobQualificationRecorded { evidence, .. } => vec![evidence],
            Self::JobQualificationExported { file, sheet, .. } => vec![file, sheet],
            Self::JobReleased {
                release,
                program,
                evidence,
                sheet,
                ..
            } => vec![program, release, evidence, sheet],
            Self::JobPipelineRechecked { .. }
            | Self::JobFindingAccepted { .. }
            | Self::JobApproved { .. }
            | Self::JobApprovalWithdrawn { .. }
            | Self::StockDeclared { .. }
            | Self::FixtureDeclared { .. }
            | Self::MachineSetupDeclared { .. }
            | Self::MaterialForcesDeclared { .. } => Vec::new(),
        }
    }

    /// What a named person does by this record, for the records only a
    /// named person may make.
    pub fn named_action(&self) -> Option<&'static str> {
        match self {
            Self::JobFindingAccepted { .. } => Some(ACCEPT_FINDING),
            Self::JobApproved { .. } => Some(APPROVE_RELEASE),
            Self::JobApprovalWithdrawn { .. } => Some(WITHDRAW_APPROVAL),
            Self::JobQualificationRecorded { .. } => Some(RECORD_QUALIFICATION),
            Self::JobQualificationExported { .. } => Some(EXPORT_FOR_QUALIFICATION),
            _ => None,
        }
    }
}

/// What a qualification step is for: one shop machine with one machine
/// profile (id, version and digest), dialect and post version. A step counts
/// only for exactly this key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QualificationKey {
    /// The shop machine, as the job version names it.
    pub machine: String,
    pub machine_profile_id: String,
    pub machine_profile_version: String,
    pub machine_profile_digest: Digest,
    pub dialect_id: String,
    pub post_version: String,
    /// The digest of the whole controller dialect but its work coordinate:
    /// tool length compensation, rapid motion, the safe retract height, the
    /// decimals and any setting added later. None in a step recorded before
    /// the key held it; [`super::qualified`] says when such a step counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_digest: Option<Digest>,
    /// The digest of the job file's spindle nose outline, when it gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spindle_nose_digest: Option<Digest>,
}

impl QualificationKey {
    pub fn new(machine: String, profile: ProfileIdentity, spindle_nose: Option<Digest>) -> Self {
        Self {
            machine,
            machine_profile_id: profile.machine_profile_id,
            machine_profile_version: profile.machine_profile_version,
            machine_profile_digest: profile.machine_profile_digest,
            dialect_id: profile.dialect_id,
            post_version: profile.post_version,
            controller_digest: Some(profile.controller_digest),
            spindle_nose_digest: spindle_nose,
        }
    }

    /// Whether the key says which controller settings it is for.
    pub fn has_settings(&self) -> bool {
        self.controller_digest.is_some()
    }

    /// Whether two keys name the same machine, profile and post, whatever
    /// their controller settings and spindle nose outline.
    pub fn same_profile(&self, other: &Self) -> bool {
        self.texts() == other.texts() && self.machine_profile_digest == other.machine_profile_digest
    }

    /// Whether a step recorded under this key counts for a job of key `job`.
    /// A job file that gives no spindle nose outline names no library tool,
    /// so it can never be exported, and there is no outline to compare.
    pub fn covers(&self, job: &Self) -> bool {
        self.same_profile(job)
            && self.controller_digest == job.controller_digest
            && (job.spindle_nose_digest.is_none()
                || self.spindle_nose_digest == job.spindle_nose_digest)
    }

    fn texts(&self) -> [(&'static str, &str); 5] {
        [
            ("shop machine", &self.machine),
            ("machine profile id", &self.machine_profile_id),
            ("machine profile version", &self.machine_profile_version),
            ("dialect id", &self.dialect_id),
            ("post version", &self.post_version),
        ]
    }
}

/// The four qualification steps, in order, with their names for people
/// (`docs/06-cam-and-verification.md`, "Qualifying a machine and post").
pub const QUALIFICATION_STEPS: [&str; 4] = [
    "Decoder agreement on the fixed test suite",
    "Supervised dry run in air at the machine",
    "Standard test part cut in soft material",
    "Measured inspection of the cut test part",
];

/// Said with every qualification step (page 21, decision 3).
pub const QUALIFY_BEFORE_PHASE_5: &str = "Each step is your attestation, backed by its evidence file; the hub checks only the order and that the file is stored. Until a machine is qualified at the machine (phase 5), do not record steps for real work.";

/// What a named person does by each record only a named person may make,
/// in the words of the refusal and of the reads' reasons.
pub const ACCEPT_FINDING: &str = "accept a finding";
pub const APPROVE_RELEASE: &str = "approve a job for release";
pub const WITHDRAW_APPROVAL: &str = "take back an approval";
pub const RECORD_QUALIFICATION: &str = "record a qualification step";

/// Why an actor who is not a named person cannot act, as the reads say it.
pub fn not_named_text(actor: &ActorId, action: &str) -> String {
    format!(
        "{actor} is not a declared approver in this tenant's sourcing policy, so cannot {action}"
    )
}

/// The refusal text for the actor who is not a named person.
pub fn not_named(actor: &ActorId, action: &str) -> Error {
    Error::invalid(
        "approver",
        format!(
            "{}; ask a person named in the policy",
            not_named_text(actor, action)
        ),
    )
}

/// One accepted finding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acceptance {
    pub result: Digest,
    pub manifest: Digest,
    pub finding: Digest,
    pub reason: String,
    pub by: ActorId,
    pub at_ms: u64,
}

/// One approval of a manifest and program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub result: Digest,
    pub manifest: Digest,
    pub program: Digest,
    pub by: ActorId,
    pub at_ms: u64,
    /// What it rests on beside the two it names, worked out as the log is
    /// read; [`super::approval`] says when it still counts.
    #[serde(skip)]
    pub basis: ApprovalBasis,
    /// Whether its maker had to sign it when it was recorded.
    #[serde(skip)]
    pub signed: bool,
    /// Who took it back, when and why; none while it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<Withdrawal>,
}

/// An approval taken back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Withdrawal {
    pub by: ActorId,
    pub at_ms: u64,
    pub reason: String,
}

impl Withdrawal {
    /// "mario took it back at 2026-12-23T10:00:00.000Z: the vise is cracked".
    pub fn text(&self) -> String {
        format!(
            "{} took it back at {}: {}",
            self.by,
            rfc3339(self.at_ms),
            self.reason.trim_end_matches('.')
        )
    }
}

/// One export of a result whose gate passed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub result: Digest,
    pub release: Digest,
    pub program: Digest,
    pub evidence: Digest,
    pub sheet: Digest,
    /// The shop tenant the release was judged against.
    pub shop: TenantId,
    /// The engine revision that made the program again at export.
    pub engine: u32,
    pub by: ActorId,
    pub at_ms: u64,
    /// Set when the approval it rested on was taken back afterwards. The
    /// release's own record does not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<Withdrawal>,
}

/// One recorded qualification step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualificationStep {
    pub result: Digest,
    pub key: QualificationKey,
    pub step: u8,
    pub evidence: Digest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<Digest>,
    pub by: ActorId,
    pub at_ms: u64,
}

/// One program saved for a qualification step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualificationExport {
    pub result: Digest,
    pub key: QualificationKey,
    pub step: u8,
    /// The approved program the file was made from.
    pub program: Digest,
    pub file: Digest,
    pub sheet: Digest,
    pub shop: TenantId,
    pub engine: u32,
    pub by: ActorId,
    pub at_ms: u64,
}

/// One imported job file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobVersion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<VersionIndex>,
    pub version: Digest,
    pub revision: Digest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_tools: Vec<LibraryToolRef>,
    pub summary: Digest,
    pub by: ActorId,
    pub at_ms: u64,
}

/// Digests of what a job file holds, recorded when it is imported, so the
/// job editor can compare every version without opening each stored file.
/// `lsh verify` works them out again from the file. How they are worked out
/// must not change: a new way needs a new field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionIndex {
    /// The whole file, whatever its spacing, key order or spelling of numbers.
    pub meaning: Digest,
    /// The machine setup it carries, when it names a shop machine and a
    /// spindle nose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<Digest>,
    /// The cutting force data it carries, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forces: Option<Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobRecord {
    pub part: PartId,
    /// Oldest first; the last is the latest.
    pub versions: Vec<JobVersion>,
    /// Result ids in the order they were last recorded, latest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<Digest>,
}

impl JobRecord {
    pub fn latest(&self) -> Option<&JobVersion> {
        self.versions.last()
    }

    /// The version with this job file. The same file may be imported again to
    /// go back to it, so the last time counts.
    pub fn version(&self, version: &Digest) -> Option<&JobVersion> {
        self.versions
            .iter()
            .rev()
            .find(|found| &found.version == version)
    }

    /// The place of the last version with this job file, 1 for the first.
    pub fn number(&self, version: &Digest) -> Option<usize> {
        self.versions
            .iter()
            .rposition(|found| &found.version == version)
            .map(|index| index + 1)
    }

    /// The version named, or the latest when none is named.
    pub fn chosen(&self, job: &JobId, version: Option<&Digest>) -> Result<&JobVersion> {
        match version {
            Some(version) => self
                .version(version)
                .ok_or_else(|| Error::not_found("job version", format!("{version} of {job}"))),
            None => self
                .latest()
                .ok_or_else(|| Error::not_found("job version", job)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recheck {
    pub engine: u32,
    pub agreed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differed: Vec<String>,
    pub engine_changed: bool,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultRecord {
    pub content: PipelineResult,
    /// Each time this exact result was recorded, oldest first.
    pub recordings: Vec<Recording>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rechecks: Vec<Recheck>,
}

/// What job records may read beside their own.
pub struct JobEnv<'a> {
    pub revisions: &'a BTreeMap<Digest, RevisionContent>,
    pub artifacts: &'a BTreeMap<Digest, ArtifactInfo>,
    /// The tenant's declared machines: each name and the digest of its record in force.
    pub machine_profiles: &'a BTreeMap<String, Digest>,
    /// For an approval being applied: what it rests on in this state.
    pub basis: ApprovalBasis,
    /// Whether the record's actor has to sign what they write.
    pub signed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub jobs: BTreeMap<JobId, JobRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub results: BTreeMap<Digest, ResultRecord>,
    /// Accepted findings, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptances: Vec<Acceptance>,
    /// Approvals, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<Approval>,
    /// Qualification steps, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qualifications: Vec<QualificationStep>,
    /// Programs saved for a qualification step, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qualification_exports: Vec<QualificationExport>,
    /// Blanks, in the shop tenant.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stock: BTreeMap<StockId, StockRecord>,
    /// Workholding, in the shop tenant.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fixtures: BTreeMap<FixtureId, FixtureRecord>,
    /// Machine setups, in the shop tenant.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub setups: BTreeMap<SetupId, SetupRecord>,
    /// Material force data, in the shop tenant.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub material_forces: BTreeMap<MaterialForcesId, MaterialForcesRecord>,
    /// Exports, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub releases: Vec<Release>,
}

fn recorded(env: &JobEnv, artifact: &Digest) -> Result<()> {
    if env.artifacts.contains_key(artifact) {
        Ok(())
    } else {
        Err(Error::not_found("artifact", artifact))
    }
}

/// Checks a stock or fixture declaration: a new id, a digest that is the
/// hash of the specification, and a valid specification, in that order.
/// `(field, noun, what)` word the refusals, such as ("stock id", "stock",
/// "blank").
pub(super) fn check_declaration(
    (field, noun, what): (&'static str, &'static str, &str),
    id: &str,
    exists: bool,
    digest: &Digest,
    spec_digest: impl FnOnce() -> Result<Digest>,
    validate: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if exists {
        return Err(Error::invalid(
            field,
            format!("{noun} {id} is already declared; a changed {what} needs a new id"),
        ));
    }
    if &spec_digest()? != digest {
        return Err(Error::invalid(
            noun,
            "its digest is not the hash of its specification",
        ));
    }
    validate()
}

impl JobState {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
            && self.results.is_empty()
            && self.acceptances.is_empty()
            && self.approvals.is_empty()
            && self.qualifications.is_empty()
            && self.stock.is_empty()
            && self.fixtures.is_empty()
            && self.setups.is_empty()
            && self.material_forces.is_empty()
            && self.releases.is_empty()
    }

    /// Every export of one result, oldest first.
    pub fn releases_of<'a>(&'a self, result: &'a Digest) -> impl Iterator<Item = &'a Release> {
        self.releases
            .iter()
            .filter(move |found| &found.result == result)
    }

    /// The latest export of one result, if any.
    pub fn latest_release(&self, result: &Digest) -> Option<&Release> {
        self.releases
            .iter()
            .rev()
            .find(|found| &found.result == result)
    }

    /// The acceptance of one finding of one manifest, if any.
    pub fn acceptance(&self, manifest: &Digest, finding: &Digest) -> Option<&Acceptance> {
        self.acceptances
            .iter()
            .find(|found| &found.manifest == manifest && &found.finding == finding)
    }

    /// Every acceptance of a finding of one manifest, oldest first.
    pub fn acceptances_of<'a>(
        &'a self,
        manifest: &'a Digest,
    ) -> impl Iterator<Item = &'a Acceptance> {
        self.acceptances
            .iter()
            .filter(move |found| &found.manifest == manifest)
    }

    /// The approvals of a manifest and program nobody has taken back. Whether
    /// each still counts is for [`super::approval`] to say.
    pub fn standing_approvals<'a>(
        &'a self,
        manifest: &'a Digest,
        program: &'a Digest,
    ) -> impl Iterator<Item = &'a Approval> {
        self.approvals_of(manifest, program)
            .filter(|found| found.withdrawn.is_none())
    }

    /// Every approval of one manifest and program, oldest first.
    pub fn approvals_of<'a>(
        &'a self,
        manifest: &'a Digest,
        program: &'a Digest,
    ) -> impl Iterator<Item = &'a Approval> {
        self.approvals
            .iter()
            .filter(move |found| &found.manifest == manifest && &found.program == program)
    }

    /// The qualification steps a record of `key` may follow: those that count
    /// for it and, for a key that says its controller settings, those of
    /// the same profile and post recorded before keys said them. Replay
    /// cannot read which settings those had; the hub does before it records
    /// a step, and the gate does before it counts one.
    fn steps_before<'a>(
        &'a self,
        key: &'a QualificationKey,
    ) -> impl Iterator<Item = &'a QualificationStep> {
        self.qualifications.iter().filter(move |found| {
            found.key.covers(key)
                || (key.has_settings() && !found.key.has_settings() && found.key.same_profile(key))
        })
    }

    /// The stock record a manifest names by its id. An id that does not
    /// parse names no record.
    pub fn stock_named(&self, id: &str) -> Option<&StockRecord> {
        self.stock.get(&StockId::parse(id).ok()?)
    }

    /// The fixture record a manifest names by its id. An id that does not
    /// parse names no record.
    pub fn fixture_named(&self, id: &str) -> Option<&FixtureRecord> {
        self.fixtures.get(&FixtureId::parse(id).ok()?)
    }

    /// The shop machine a result's job version names, or none for a bare
    /// manifest.
    pub fn machine_of(&self, content: &PipelineResult) -> Result<Option<&str>> {
        Ok(self
            .job(&content.job)?
            .version(&content.version)
            .and_then(|version| version.machine.as_deref()))
    }

    /// The shop machine of a result's job version, or the refusal for a bare
    /// manifest, which has no machine to qualify.
    pub fn shop_machine(&self, content: &PipelineResult) -> Result<&str> {
        self.machine_of(content)?.ok_or_else(|| {
            Error::invalid(
                "qualification",
                format!(
                    "job {} names no shop machine (a bare manifest), so there is no machine to qualify",
                    content.job
                ),
            )
        })
    }

    /// Checks who made a record, for the records only a named person may
    /// make. Used before a record is written and again when it is replayed,
    /// against the sourcing policy in force at that point. `basis` is what an
    /// approval would rest on: the same person may approve again only when
    /// that has changed.
    pub fn check_actor(
        &self,
        record: &JobEvent,
        actor: &ActorId,
        sourcing: &SourcingState,
        basis: &ApprovalBasis,
    ) -> Result<()> {
        let Some(action) = record.named_action() else {
            return Ok(());
        };
        if !sourcing.is_approver(actor) {
            return Err(not_named(actor, action));
        }
        if let JobEvent::JobApproved {
            manifest,
            program,
            basis: said,
            ..
        } = record
        {
            if said.as_deref().is_some_and(|said| said != basis) {
                return Err(Error::invalid(
                    "approval",
                    "rests on other records of the part than those that stand before it; run the approval again",
                ));
            }
            if self.approvals_of(manifest, program).any(|found| {
                &found.by == actor
                    && found.withdrawn.is_none()
                    && &found.basis == basis
                    && (found.signed || !sourcing.signing)
            }) {
                return Err(Error::invalid(
                    "approval",
                    format!("{actor} has already approved this manifest and program"),
                ));
            }
        }
        Ok(())
    }

    pub fn job(&self, job: &JobId) -> Result<&JobRecord> {
        self.jobs
            .get(job)
            .ok_or_else(|| Error::not_found("job", job))
    }

    pub fn result(&self, result: &Digest) -> Result<&ResultRecord> {
        self.results
            .get(result)
            .ok_or_else(|| Error::not_found("job result", result))
    }

    /// Refuses a job file that is the job's latest version already, read the
    /// same way. An earlier one may be imported again: that is how a person
    /// goes back to it. So may the latest, when this hub reads more of it
    /// than the one that imported it did.
    pub fn check_new_version(&self, job: &JobId, version: &Digest, summary: &Digest) -> Result<()> {
        let owner = self.jobs.iter().find(|(name, record)| {
            if *name == job {
                record
                    .latest()
                    .is_some_and(|latest| &latest.version == version && &latest.summary == summary)
            } else {
                record.version(version).is_some()
            }
        });
        owner.map_or(Ok(()), |(owner, _)| {
            Err(Error::invalid(
                "job file",
                format!("this version is already imported, as a version of job {owner}"),
            ))
        })
    }

    /// Size limits for new records, kept apart from [`Self::check`] so older
    /// records still replay if a limit is tightened.
    pub fn check_limits(record: &JobEvent) -> Result<()> {
        match record {
            JobEvent::JobImported { library_tools, .. } => {
                check_tool_count(library_tools.len())?;
            }
            JobEvent::JobPipelineRecorded { content, .. } => {
                if content.findings.len() > MAX_RECORDED_FINDINGS
                    || content.library.len() > MAX_LIBRARY_TOOLS
                {
                    return Err(Error::invalid(
                        "job result",
                        "it records more findings or library tools than allowed",
                    ));
                }
                if let Some(stopped) = &content.stopped {
                    check_text("stopped stage text", &stopped.error, MAX_STATEMENT_LEN)?;
                }
            }
            JobEvent::JobPipelineRechecked { differed, .. } => {
                if differed.len() > MAX_DIFFERED {
                    return Err(Error::invalid("recheck", "it lists too many digests"));
                }
            }
            JobEvent::JobFindingAccepted { reason, .. } => {
                check_text("acceptance reason", reason, MAX_STATEMENT_LEN)?;
            }
            JobEvent::JobQualificationRecorded { key, note, .. } => {
                for (what, text) in key.texts() {
                    check_text(what, text, MAX_FIELD_LEN)?;
                }
                if let Some(note) = note {
                    check_text("qualification note", note, MAX_STATEMENT_LEN)?;
                }
            }
            JobEvent::MachineSetupDeclared { spec, .. } => {
                setup::refusal(setup::ranges(spec))?;
                setup::refusal(setup::kinematics(spec))?;
            }
            JobEvent::MaterialForcesDeclared { spec, .. } => {
                forces::refusal(forces::ranges(spec))?;
            }
            JobEvent::JobApprovalWithdrawn { reason, .. } => {
                check_text("withdrawal reason", reason, MAX_STATEMENT_LEN)?;
            }
            JobEvent::JobApproved { .. }
            | JobEvent::JobReleased { .. }
            | JobEvent::JobQualificationExported { .. }
            | JobEvent::StockDeclared { .. }
            | JobEvent::FixtureDeclared { .. } => {}
        }
        Ok(())
    }

    /// Checks that `record` is allowed in this state. Used before a record is
    /// written and again when it is replayed.
    pub fn check(&self, record: &JobEvent, env: &JobEnv) -> Result<()> {
        match record {
            JobEvent::JobImported {
                job,
                version,
                revision,
                machine,
                library_tools,
                summary,
                index: _,
            } => {
                recorded(env, version)?;
                recorded(env, summary)?;
                let content = env
                    .revisions
                    .get(revision)
                    .ok_or_else(|| Error::not_found("revision", revision))?;
                self.check_new_version(job, version, summary)?;
                if let Some(existing) = self.jobs.get(job) {
                    if existing.part != content.part {
                        return Err(Error::invalid(
                            "job",
                            format!(
                                "job {job} is for part {}, and this revision is of part {}",
                                existing.part, content.part
                            ),
                        ));
                    }
                }
                if machine
                    .as_deref()
                    .is_some_and(|name| name.trim().is_empty())
                {
                    return Err(Error::invalid("machine", "it is empty"));
                }
                if !library_tools.is_empty() && machine.is_none() {
                    return Err(Error::invalid(
                        "job file",
                        "library tools need a shop machine",
                    ));
                }
                let mut assemblies = BTreeSet::new();
                let mut stations = BTreeSet::new();
                for tool in library_tools {
                    check_tool_ref(&tool.assembly, tool.station, &mut assemblies)?;
                    if !stations.insert(tool.station) {
                        return Err(Error::invalid(
                            "library tools",
                            format!("two library tools are on station {}", tool.station),
                        ));
                    }
                }
                Ok(())
            }
            JobEvent::JobPipelineRecorded { result, content } => {
                if &content.id()? != result {
                    return Err(Error::invalid(
                        "job result",
                        "its identifier is not the hash of its contents",
                    ));
                }
                let job = self.job(&content.job)?;
                let version = job.version(&content.version).ok_or_else(|| {
                    Error::not_found(
                        "job version",
                        format!("{} of {}", content.version, content.job),
                    )
                })?;
                if version.revision != content.revision {
                    return Err(Error::invalid(
                        "job result",
                        "its revision is not the revision of its job version",
                    ));
                }
                if !env.revisions.contains_key(&content.revision) {
                    return Err(Error::not_found("revision", &content.revision));
                }
                for artifact in content.artifacts() {
                    recorded(env, artifact)?;
                }
                Self::check_stages(content)?;
                let compiled = content.stages.first().is_some_and(|record| record.done);
                if compiled && content.output(Stage::Compile) != Some(&content.manifest) {
                    return Err(Error::invalid(
                        "job result",
                        "its compile stage must name the resolved manifest",
                    ));
                }
                Self::check_findings(content)?;
                if library_digest(&content.library)? != content.library_digest {
                    return Err(Error::invalid(
                        "job result",
                        "its library digest is not the hash of its library list",
                    ));
                }
                let expected: Vec<(&ToolAssemblyId, u32)> = version
                    .library_tools
                    .iter()
                    .map(|tool| (&tool.assembly, tool.station))
                    .collect();
                let found: Vec<(&ToolAssemblyId, u32)> = content
                    .library
                    .iter()
                    .map(|tool| (&tool.assembly, tool.station))
                    .collect();
                if expected != found {
                    return Err(Error::invalid(
                        "job result",
                        "its library list is not the job version's library tools",
                    ));
                }
                let applicable = !version.library_tools.is_empty();
                if applicable == matches!(content.tool_check, ToolCheck::NotApplicable) {
                    return Err(Error::invalid(
                        "job result",
                        "its tool check is not applicable exactly when the job names no library tools",
                    ));
                }
                Ok(())
            }
            JobEvent::JobPipelineRechecked { result, engine, .. } => {
                self.result(result)?;
                if *engine == 0 {
                    return Err(Error::invalid("recheck", "engine revision 0 is not valid"));
                }
                Ok(())
            }
            JobEvent::JobFindingAccepted {
                result,
                manifest,
                finding,
                reason,
            } => self.check_acceptance(result, manifest, finding, reason),
            JobEvent::JobApproved {
                result,
                manifest,
                program,
                ..
            } => {
                let content = &self.result(result)?.content;
                if &content.manifest != manifest {
                    return Err(Error::invalid(
                        "approval",
                        format!("manifest {manifest} is not the manifest of result {result}"),
                    ));
                }
                Self::finished_program(content, result, program, "approval", "approve")
            }
            JobEvent::JobApprovalWithdrawn {
                result,
                manifest,
                program,
                reason,
            } => {
                const WHAT: &str = "approval withdrawal";
                let content = &self.result(result)?.content;
                if &content.manifest != manifest {
                    return Err(Error::invalid(
                        WHAT,
                        format!("manifest {manifest} is not the manifest of result {result}"),
                    ));
                }
                Self::finished_program(content, result, program, WHAT, "take an approval of back")?;
                check_text("withdrawal reason", reason, MAX_STATEMENT_LEN)?;
                if self.standing_approvals(manifest, program).next().is_none() {
                    return Err(Error::invalid(
                        WHAT,
                        format!("result {result} has no approval to take back"),
                    ));
                }
                Ok(())
            }
            JobEvent::JobQualificationRecorded {
                result,
                key,
                step,
                evidence,
                note,
                export,
            } => {
                self.check_qualification(env, result, key, *step, evidence, note.as_deref())?;
                match export {
                    Some(file) if !self.exported_for(result, *step).any(|e| &e.file == file) => {
                        Err(Error::invalid(
                            "qualification step",
                            format!(
                                "{file} is not a program saved for step {step} of result {result}"
                            ),
                        ))
                    }
                    _ => Ok(()),
                }
            }
            JobEvent::JobQualificationExported {
                result,
                key,
                step,
                program,
                file,
                sheet,
                ..
            } => self.check_qualification_export(env, result, key, *step, [program, file, sheet]),
            JobEvent::JobReleased {
                result,
                release,
                program,
                evidence,
                sheet,
                ..
            } => self.check_release(env, result, [release, program, evidence, sheet]),
            JobEvent::StockDeclared {
                stock,
                digest,
                spec,
            } => check_declaration(
                ("stock id", "stock", "blank"),
                stock.as_str(),
                self.stock.contains_key(stock),
                digest,
                || canonical::digest(spec),
                || spec.validate(),
            ),
            JobEvent::FixtureDeclared {
                fixture,
                digest,
                spec,
            } => check_declaration(
                ("fixture id", "fixture", "fixture"),
                fixture.as_str(),
                self.fixtures.contains_key(fixture),
                digest,
                || canonical::digest(spec),
                || spec.validate(),
            ),
            JobEvent::MachineSetupDeclared {
                setup,
                machine,
                machine_record,
                digest,
                spec,
            } => setup::check_record(
                &self.setups,
                env.machine_profiles,
                setup,
                machine,
                machine_record,
                digest,
                spec,
            ),
            JobEvent::MaterialForcesDeclared {
                forces: id,
                digest,
                spec,
            } => forces::check_record(&self.material_forces, &self.stock, id, digest, spec),
        }
    }

    /// Why a finding of a result cannot be accepted, or `Ok` when it can.
    /// The reason is checked by the caller.
    pub fn acceptable(&self, result: &Digest, finding: &Digest) -> Result<&FindingRow> {
        let content = &self.result(result)?.content;
        if content.finding_counts.total() > content.findings.len() as u64 {
            return Err(Error::invalid(
                "finding",
                format!(
                    "result {result} has {} findings and records only the first {MAX_RECORDED_FINDINGS}, so they cannot be accepted one by one and it cannot be released; change the job so it has fewer findings",
                    content.finding_counts.total()
                ),
            ));
        }
        let row = content
            .findings
            .iter()
            .find(|row| &row.id == finding)
            .ok_or_else(|| Error::not_found("finding", format!("{finding} of result {result}")))?;
        if row.severity == "uncertain" {
            return Err(Error::invalid(
                "finding",
                format!(
                    "{finding} is uncertain, and an uncertain finding cannot be accepted; change the job so it does not arise"
                ),
            ));
        }
        if let Some(found) = self.acceptance(&content.manifest, finding) {
            return Err(Error::invalid(
                "finding",
                format!(
                    "{finding} of this manifest is already accepted, by {}",
                    found.by
                ),
            ));
        }
        Ok(row)
    }

    fn check_acceptance(
        &self,
        result: &Digest,
        manifest: &Digest,
        finding: &Digest,
        reason: &str,
    ) -> Result<()> {
        let content = &self.result(result)?.content;
        if &content.manifest != manifest {
            return Err(Error::invalid(
                "acceptance",
                format!("manifest {manifest} is not the manifest of result {result}"),
            ));
        }
        check_text("acceptance reason", reason, MAX_STATEMENT_LEN)?;
        self.acceptable(result, finding).map(|_| ())
    }

    /// Checks that a result finished with a program and that `program` is
    /// it, for a record that names both. `field` and `verb` word the refusal.
    fn finished_program(
        content: &PipelineResult,
        result: &Digest,
        program: &Digest,
        field: &'static str,
        verb: &str,
    ) -> Result<()> {
        if let Some(stopped) = &content.stopped {
            return Err(Error::invalid(
                field,
                format!(
                    "result {result} stopped at {}, so it has no program to {verb}",
                    stopped.stage.as_str()
                ),
            ));
        }
        if content.digests.program.as_ref() != Some(program) {
            return Err(Error::invalid(
                field,
                format!("program {program} is not the program of result {result}"),
            ));
        }
        Ok(())
    }

    /// The rules of a release the hub can check without the engine: a
    /// finished result with a program, a shop machine, an approval of its
    /// manifest and program, and every artifact stored. `lsh verify`
    /// re-derives the rest from the stored artifacts.
    fn check_release(
        &self,
        env: &JobEnv,
        result: &Digest,
        [release, program, evidence, sheet]: [&Digest; 4],
    ) -> Result<()> {
        let content = &self.result(result)?.content;
        Self::finished_program(content, result, program, "release", "release")?;
        if self.machine_of(content)?.is_none() {
            return Err(Error::invalid(
                "release",
                format!(
                    "job {} names no shop machine (a bare manifest), so it can never be released",
                    content.job
                ),
            ));
        }
        if self
            .standing_approvals(&content.manifest, program)
            .next()
            .is_none()
        {
            return Err(Error::invalid(
                "release",
                format!("no named person has approved the manifest and program of result {result}"),
            ));
        }
        let named = [release, program, evidence, sheet];
        if named.iter().collect::<BTreeSet<_>>().len() != named.len() {
            return Err(Error::invalid(
                "release",
                "its program, release record, evidence bundle and setup sheet must be four different files",
            ));
        }
        for artifact in named {
            recorded(env, artifact)?;
        }
        Ok(())
    }

    /// The rules of a program saved for a qualification step that hold
    /// without the engine: a finished, approved program on the shop machine
    /// the key names, for the next step to record. `lsh verify` re-derives
    /// the stored file and sheet.
    fn check_qualification_export(
        &self,
        env: &JobEnv,
        result: &Digest,
        key: &QualificationKey,
        step: u8,
        [program, file, sheet]: [&Digest; 3],
    ) -> Result<()> {
        const WHAT: &str = "qualification export";
        if !qualification_export::runs_program(step) {
            return Err(Error::invalid(
                WHAT,
                format!("step {step} runs no program; only steps 2 and 3 do"),
            ));
        }
        self.check_qualification(env, result, key, step, sheet, None)?;
        let content = &self.result(result)?.content;
        Self::finished_program(content, result, program, WHAT, "save")?;
        if self
            .standing_approvals(&content.manifest, program)
            .next()
            .is_none()
        {
            return Err(Error::invalid(
                WHAT,
                format!("no named person has approved the manifest and program of result {result}"),
            ));
        }
        if file == program || file == sheet {
            return Err(Error::invalid(
                WHAT,
                "its marked file must differ from the approved program and the setup sheet",
            ));
        }
        recorded(env, file)
    }

    /// The programs saved for `step` from `result`, oldest first.
    pub fn exported_for<'a>(
        &'a self,
        result: &'a Digest,
        step: u8,
    ) -> impl DoubleEndedIterator<Item = &'a QualificationExport> {
        self.qualification_exports
            .iter()
            .filter(move |found| &found.result == result && found.step == step)
    }

    fn check_qualification(
        &self,
        env: &JobEnv,
        result: &Digest,
        key: &QualificationKey,
        step: u8,
        evidence: &Digest,
        note: Option<&str>,
    ) -> Result<()> {
        let content = &self.result(result)?.content;
        let machine = self.shop_machine(content)?;
        if machine != key.machine {
            return Err(Error::invalid(
                "qualification",
                format!(
                    "it names shop machine {}, and the job of result {result} is on {machine}",
                    key.machine
                ),
            ));
        }
        for (what, text) in key.texts() {
            check_text(what, text, MAX_FIELD_LEN)?;
        }
        if let Some(note) = note {
            check_text("qualification note", note, MAX_STATEMENT_LEN)?;
        }
        recorded(env, evidence)?;
        if !(1..=QUALIFICATION_STEPS.len()).contains(&usize::from(step)) {
            return Err(Error::invalid(
                "qualification step",
                format!("step {step} is not one of 1 to 4"),
            ));
        }
        if self
            .qualifications
            .iter()
            .any(|found| &found.key == key && found.step == step)
        {
            return Err(Error::invalid(
                "qualification step",
                qualified::already_recorded(step, &key.machine),
            ));
        }
        let missing =
            (1..step).find(|&before| !self.steps_before(key).any(|found| found.step == before));
        match missing {
            None => Ok(()),
            Some(next) => Err(Error::invalid(
                "qualification step",
                qualified::out_of_order(step, next),
            )),
        }
    }

    fn check_stages(content: &PipelineResult) -> Result<()> {
        let order: Vec<Stage> = content.stages.iter().map(|record| record.stage).collect();
        if order != Stage::ALL {
            return Err(Error::invalid(
                "job result",
                "it must list the seven stages in order",
            ));
        }
        // The stages are in order, so a stage is done when it comes before the stopped one.
        let stopped_at = content.stopped.as_ref().map(|stopped| stopped.stage);
        for record in &content.stages {
            let done = stopped_at.is_none_or(|at| record.stage < at);
            if record.done != done {
                return Err(Error::invalid(
                    "job result",
                    format!(
                        "stage {} is marked {} but the stopped stage says otherwise",
                        record.stage.as_str(),
                        if record.done { "done" } else { "not done" }
                    ),
                ));
            }
            if !record.done && record.output.is_some() {
                return Err(Error::invalid(
                    "job result",
                    format!(
                        "stage {} names an output but was not done",
                        record.stage.as_str()
                    ),
                ));
            }
        }
        Ok(())
    }

    fn check_findings(content: &PipelineResult) -> Result<()> {
        let mut seen = BTreeSet::new();
        for finding in &content.findings {
            if !seen.insert(&finding.id) {
                return Err(Error::invalid(
                    "job result",
                    format!("finding {} is listed twice", finding.id),
                ));
            }
            if !SEVERITIES.contains(&finding.severity.as_str())
                || !CODES.contains(&finding.code.as_str())
                || !FINDING_STAGES.contains(&finding.stage.as_str())
            {
                return Err(Error::invalid(
                    "job result",
                    format!(
                        "finding {} has an unknown stage, severity or code",
                        finding.id
                    ),
                ));
            }
        }
        let listed = FindingCounts::of(&content.findings);
        let counts = content.finding_counts;
        let all_listed = content.findings.len() as u64 == counts.total();
        if listed.blocking > counts.blocking
            || listed.uncertain > counts.uncertain
            || (!all_listed && content.findings.len() != MAX_RECORDED_FINDINGS)
        {
            return Err(Error::invalid(
                "job result",
                "its finding counts do not match its findings",
            ));
        }
        Ok(())
    }

    /// Applies a record that has passed [`Self::check`].
    pub fn apply(
        &mut self,
        record: &JobEvent,
        env: &JobEnv,
        actor: &ActorId,
        at_ms: u64,
    ) -> Result<()> {
        match record {
            JobEvent::JobImported {
                job,
                version,
                revision,
                machine,
                library_tools,
                summary,
                index,
            } => {
                let part = env
                    .revisions
                    .get(revision)
                    .map(|content| content.part.clone())
                    .ok_or_else(|| Error::not_found("revision", revision))?;
                let entry = self.jobs.entry(job.clone()).or_insert_with(|| JobRecord {
                    part,
                    versions: Vec::new(),
                    results: Vec::new(),
                });
                entry.versions.push(JobVersion {
                    index: index.clone(),
                    version: version.clone(),
                    revision: revision.clone(),
                    machine: machine.clone(),
                    library_tools: library_tools.clone(),
                    summary: summary.clone(),
                    by: actor.clone(),
                    at_ms,
                });
            }
            JobEvent::JobPipelineRecorded { result, content } => {
                let recording = Recording {
                    by: actor.clone(),
                    at_ms,
                };
                self.results
                    .entry(result.clone())
                    .or_insert_with(|| ResultRecord {
                        content: content.as_ref().clone(),
                        recordings: Vec::new(),
                        rechecks: Vec::new(),
                    })
                    .recordings
                    .push(recording);
                if let Some(job) = self.jobs.get_mut(&content.job) {
                    job.results.retain(|id| id != result);
                    job.results.push(result.clone());
                }
            }
            JobEvent::JobPipelineRechecked {
                result,
                engine,
                agreed,
                differed,
                engine_changed,
            } => {
                if let Some(record) = self.results.get_mut(result) {
                    record.rechecks.push(Recheck {
                        engine: *engine,
                        agreed: *agreed,
                        differed: differed.clone(),
                        engine_changed: *engine_changed,
                        by: actor.clone(),
                        at_ms,
                    });
                }
            }
            JobEvent::JobFindingAccepted {
                result,
                manifest,
                finding,
                reason,
            } => self.acceptances.push(Acceptance {
                result: result.clone(),
                manifest: manifest.clone(),
                finding: finding.clone(),
                reason: reason.clone(),
                by: actor.clone(),
                at_ms,
            }),
            JobEvent::JobApproved {
                result,
                manifest,
                program,
                ..
            } => self.approvals.push(Approval {
                result: result.clone(),
                manifest: manifest.clone(),
                program: program.clone(),
                by: actor.clone(),
                at_ms,
                basis: env.basis.clone(),
                signed: env.signed,
                withdrawn: None,
            }),
            JobEvent::JobApprovalWithdrawn {
                manifest,
                program,
                reason,
                ..
            } => {
                let taken = Withdrawal {
                    by: actor.clone(),
                    at_ms,
                    reason: reason.clone(),
                };
                let results = &self.results;
                for release in self.releases.iter_mut().filter(|found| {
                    &found.program == program
                        && found.withdrawn.is_none()
                        && results
                            .get(&found.result)
                            .is_some_and(|run| &run.content.manifest == manifest)
                }) {
                    release.withdrawn = Some(taken.clone());
                }
                for found in self.approvals.iter_mut().filter(|found| {
                    &found.manifest == manifest
                        && &found.program == program
                        && found.withdrawn.is_none()
                }) {
                    found.withdrawn = Some(taken.clone());
                }
            }
            JobEvent::JobQualificationRecorded {
                result,
                key,
                step,
                evidence,
                note,
                export,
            } => self.qualifications.push(QualificationStep {
                result: result.clone(),
                key: key.clone(),
                step: *step,
                evidence: evidence.clone(),
                note: note.clone(),
                export: export.clone(),
                by: actor.clone(),
                at_ms,
            }),
            JobEvent::JobQualificationExported {
                result,
                key,
                step,
                program,
                file,
                sheet,
                shop,
                engine,
            } => self.qualification_exports.push(QualificationExport {
                result: result.clone(),
                key: key.clone(),
                step: *step,
                program: program.clone(),
                file: file.clone(),
                sheet: sheet.clone(),
                shop: shop.clone(),
                engine: *engine,
                by: actor.clone(),
                at_ms,
            }),
            JobEvent::JobReleased {
                result,
                release,
                program,
                evidence,
                sheet,
                shop,
                engine,
            } => self.releases.push(Release {
                result: result.clone(),
                release: release.clone(),
                program: program.clone(),
                evidence: evidence.clone(),
                sheet: sheet.clone(),
                shop: shop.clone(),
                engine: *engine,
                by: actor.clone(),
                at_ms,
                withdrawn: None,
            }),
            JobEvent::StockDeclared {
                stock,
                digest,
                spec,
            } => {
                self.stock.insert(
                    stock.clone(),
                    StockRecord {
                        digest: digest.clone(),
                        spec: spec.clone(),
                        by: actor.clone(),
                        at_ms,
                    },
                );
            }
            JobEvent::MachineSetupDeclared {
                setup,
                machine,
                machine_record,
                digest,
                spec,
            } => {
                self.setups.insert(
                    setup.clone(),
                    SetupRecord {
                        machine: machine.clone(),
                        machine_record: machine_record.clone(),
                        digest: digest.clone(),
                        spec: spec.clone(),
                        by: actor.clone(),
                        at_ms,
                    },
                );
            }
            JobEvent::MaterialForcesDeclared {
                forces: id,
                digest,
                spec,
            } => {
                self.material_forces.insert(
                    id.clone(),
                    MaterialForcesRecord {
                        digest: digest.clone(),
                        spec: spec.clone(),
                        by: actor.clone(),
                        at_ms,
                    },
                );
            }
            JobEvent::FixtureDeclared {
                fixture,
                digest,
                spec,
            } => {
                self.fixtures.insert(
                    fixture.clone(),
                    FixtureRecord {
                        digest: digest.clone(),
                        spec: spec.clone(),
                        by: actor.clone(),
                        at_ms,
                    },
                );
            }
        }
        Ok(())
    }
}
