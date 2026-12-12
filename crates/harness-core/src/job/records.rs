//! Job records: imported versions, pipeline results and rechecks.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::engine::{Stage, Stopped};
use super::reports::{Facts, FindingRow, ReportDigests, CODES, FINDING_STAGES, SEVERITIES};
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, CutterId, Digest, HolderId, JobId, PartId, ToolAssemblyId};
use crate::research::Number;
use crate::revision::RevisionContent;
use crate::state::{check_text, ArtifactInfo, MAX_STATEMENT_LEN};

/// Most library tools one job file may name. Keeps the import and result
/// events well under the event line limit.
pub const MAX_LIBRARY_TOOLS: usize = 16;
/// Most findings a result records one by one. Beyond it, counts only.
pub const MAX_RECORDED_FINDINGS: usize = 200;
/// Most digest names a recheck lists as differing.
const MAX_DIFFERED: usize = 16;

/// Refuses a job file that names more library tools than allowed.
pub(crate) fn check_tool_count(count: usize) -> Result<()> {
    if count > MAX_LIBRARY_TOOLS {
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
    /// Cells times moves times subdivisions, twice for stage 8.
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
}

impl JobEvent {
    /// Artifacts this record relies on, which must be readable when it is written.
    pub fn artifacts(&self) -> Vec<&Digest> {
        match self {
            Self::JobImported {
                version, summary, ..
            } => vec![version, summary],
            Self::JobPipelineRecorded { content, .. } => content.artifacts().collect(),
            Self::JobPipelineRechecked { .. } => Vec::new(),
        }
    }
}

/// One imported job file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobVersion {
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

    pub fn version(&self, version: &Digest) -> Option<&JobVersion> {
        self.versions.iter().find(|found| &found.version == version)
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
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub jobs: BTreeMap<JobId, JobRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub results: BTreeMap<Digest, ResultRecord>,
}

fn recorded(env: &JobEnv, artifact: &Digest) -> Result<()> {
    if env.artifacts.contains_key(artifact) {
        Ok(())
    } else {
        Err(Error::not_found("artifact", artifact))
    }
}

impl JobState {
    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty() && self.results.is_empty()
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

    /// The job that holds `version`, if any.
    pub fn version_owner(&self, version: &Digest) -> Option<&JobId> {
        self.jobs
            .iter()
            .find(|(_, record)| record.version(version).is_some())
            .map(|(job, _)| job)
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
            } => {
                recorded(env, version)?;
                recorded(env, summary)?;
                let content = env
                    .revisions
                    .get(revision)
                    .ok_or_else(|| Error::not_found("revision", revision))?;
                if let Some(owner) = self.version_owner(version) {
                    return Err(Error::invalid(
                        "job file",
                        format!("this version is already imported, as a version of job {owner}"),
                    ));
                }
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
        }
        Ok(())
    }
}
