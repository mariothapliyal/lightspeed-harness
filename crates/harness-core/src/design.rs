//! Design submissions: the contract between a designing agent and the harness.
//!
//! An agent hands in design source, parameters, the outputs it declares and
//! what it predicts. A worker the hub runs rebuilds the source, and only the
//! rebuilt files become part revisions. The agent's own outputs count for
//! nothing: if it sends them and they differ, the submission is refused. See
//! `docs/19-product-development.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, Serializer};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, PartId, TenantId};
use crate::product::Decimal;
use crate::state::MAX_FIELD_LEN;

/// Maximum number of source files in one submission.
pub const MAX_SOURCE_FILES: usize = 64;
/// Maximum total size of a submission's source files.
pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum number of steps in a SolidCraft command script.
pub const MAX_COMMANDS: usize = 1024;
/// Maximum number of outputs one submission may declare.
pub const MAX_OUTPUTS: usize = 64;
/// Maximum number of parameters one submission may give.
pub const MAX_PARAMETERS: usize = 64;
/// A predicted volume must agree with the measured one to this fraction.
pub const PREDICTION_RELATIVE: f64 = 0.005;
/// A predicted bounding box must agree with the measured one to this many millimetres.
pub const PREDICTION_ABSOLUTE_MM: f64 = 0.05;

/// File bytes in a command. They are written as their digest wherever the
/// command itself is hashed or logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileBytes(pub Vec<u8>);

impl Serialize for FileBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        Digest::of(&self.0).serialize(serializer)
    }
}

/// How a design is handed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// A program in a CAD scripting library. The worker rebuilds it.
    Script,
    /// Exact geometry with no recipe. It cannot be rebuilt or re-parameterised.
    Exact,
}

/// One named value a design is a function of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub value: Decimal,
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Decimal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Decimal>,
}

/// What a caller says about the parameters of an edit. Left out, the edit
/// is built with the parameters its base was built with. An empty list means
/// none. A list that names some changes those, or drops the ones given as
/// null, and keeps the rest of the base's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ParameterEdit(pub Option<BTreeMap<String, Option<Parameter>>>);

impl ParameterEdit {
    /// No parameter, whatever the base was built with.
    pub fn none() -> Self {
        Self(Some(BTreeMap::new()))
    }

    /// States one parameter, keeping the rest.
    pub fn set(&mut self, name: impl Into<String>, parameter: Parameter) {
        self.0
            .get_or_insert_default()
            .insert(name.into(), Some(parameter));
    }

    /// The parameters to build with, given those the base was built with.
    pub(crate) fn over(self, base: &BTreeMap<String, Parameter>) -> BTreeMap<String, Parameter> {
        let given = match self.0 {
            Some(given) if given.is_empty() => return BTreeMap::new(),
            given => given.unwrap_or_default(),
        };
        let mut all = base.clone();
        for (name, parameter) in given {
            match parameter {
                Some(parameter) => all.insert(name, parameter),
                None => all.remove(&name),
            };
        }
        all
    }
}

/// What the agent expects an output to measure.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prediction {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_mm3: Option<Decimal>,
    /// The size of the bounding box along X, Y and Z.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox_mm: Option<[Decimal; 3]>,
}

/// What a geometry worker measured on a rebuilt output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measured {
    pub volume_mm3: Decimal,
    pub bbox_mm: [Decimal; 3],
}

/// The source a caller hands in.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceInput {
    Script {
        /// Source files by relative path.
        files: BTreeMap<String, FileBytes>,
        /// The file the worker runs.
        entry: String,
    },
    Exact {
        /// STEP files by output name.
        outputs: BTreeMap<String, FileBytes>,
    },
}

#[derive(Clone, Debug, Serialize)]
pub struct SubmitInput {
    pub source: SourceInput,
    pub parameters: ParameterEdit,
    /// Each output the source produces, and the part it is a revision of.
    pub outputs: BTreeMap<String, PartId>,
    /// The expected head of each output's part, or None for a part with no revisions.
    pub base_revisions: BTreeMap<String, Option<Digest>>,
    /// The material of an output. One left out keeps its base's; null means none.
    pub materials: BTreeMap<String, Option<String>>,
    /// The quantity of an output. One left out keeps its base's; null means none.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub quantities: BTreeMap<String, Option<u32>>,
    pub predictions: BTreeMap<String, Prediction>,
    /// Digests of the agent's own outputs, if it sends any. They must equal the rebuild.
    pub claimed: BTreeMap<String, Digest>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PreflightInput {
    /// Source files by relative path (e.g. `design.json` holding SolidCraft design JSON).
    pub files: BTreeMap<String, FileBytes>,
    /// The entry file inside `files` that the design worker runs.
    pub entry: String,
    /// Expected current revision of the target part. Checked before rebuilding.
    pub base: Digest,
    /// Parameter overrides the design worker applies, over the base's.
    pub parameters: ParameterEdit,
    /// Optional output name to treat as the primary body when the source builds multiple bodies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Optional material override for DFM and pricing (defaults to the base revision's material).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// Optional quantity override for pricing (defaults to the base revision's quantity or 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity: Option<u32>,
    /// Optional per-output geometry predictions to compare against rebuilt measurements.
    pub predictions: BTreeMap<String, Prediction>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProposalSource {
    pub files: BTreeMap<String, FileBytes>,
    pub entry: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProposalInput {
    pub part: PartId,
    pub source: ProposalSource,
    pub base: Digest,
    pub rationale: String,
    /// Parameter overrides the design worker applies, over the base's.
    pub parameters: ParameterEdit,
    pub predictions: BTreeMap<String, Prediction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalContent {
    pub revision: crate::revision::RevisionContent,
    pub output: String,
    pub rationale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<Digest>,
    /// The parameters it was built with. Left out by earlier builds, which
    /// built every proposal with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<BTreeMap<String, Parameter>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignTargetKind {
    Face,
    Edge,
    Body,
    Point,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesignTarget {
    pub kind: DesignTargetKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// JSON numbers cannot represent NaN or infinity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point_mm: Option<[serde_json::Number; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal: Option<[serde_json::Number; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignRequestInput {
    pub part: PartId,
    pub revision: Digest,
    pub goal: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<DesignTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignRequestStatus {
    Open,
    Resolved,
    Dismissed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignRequestDecision {
    Resolved,
    Dismissed,
}

impl From<DesignRequestDecision> for DesignRequestStatus {
    fn from(value: DesignRequestDecision) -> Self {
        match value {
            DesignRequestDecision::Resolved => Self::Resolved,
            DesignRequestDecision::Dismissed => Self::Dismissed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignRequest {
    pub id: Digest,
    pub tenant: TenantId,
    #[serde(flatten)]
    pub content: DesignRequestInput,
    pub author: ActorId,
    pub created_at_ms: u64,
    pub status: DesignRequestStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_by_proposal: Option<Digest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_by: Option<ActorId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProposalDecision {
    Adopted,
    Declined {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalRecord {
    pub content: ProposalContent,
    pub proposed_by: ActorId,
    pub proposed_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<(ProposalDecision, ActorId, u64)>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum DesignCommand {
    Submit(Box<SubmitInput>),
    /// Rebuilds a submission again and checks that the same files come out.
    Rebuild {
        submission: Digest,
    },
    Show {
        submission: Digest,
    },
    /// Read a part's current design context: revision, SolidCraft JSON, bodies,
    /// measurements, DFM findings, open questions, current quote, simulated
    /// FieldCraft results, and outstanding requests.
    Context {
        part: PartId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<Digest>,
    },
    /// Rebuild, inspect, run DFM and price a design edit in memory against a base
    /// revision without writing to the event log.
    Preflight(Box<PreflightInput>),
    Propose(Box<ProposalInput>),
    Adopt {
        proposal: Digest,
    },
    Decline {
        proposal: Digest,
        reason: Option<String>,
    },
    Changes {
        part: Option<PartId>,
        after_seq: u64,
    },
    ChangesCursor {
        part: Option<PartId>,
        cursor: Option<String>,
    },
    Request(Box<DesignRequestInput>),
    Requests {
        part: Option<PartId>,
        status: Option<DesignRequestStatus>,
    },
    ResolveRequest {
        request_id: Digest,
        status: DesignRequestDecision,
        note: Option<String>,
        proposal: Option<Digest>,
    },
}

impl crate::state::TenantState {
    /// Why a part revision may not be used: it is a design proposal that no
    /// named person adopted, and so is not a revision of its part. `None`
    /// for every other revision.
    pub(crate) fn not_adopted(&self, revision: &Digest) -> Option<&'static str> {
        match &self.design_proposals.get(revision)?.decision {
            Some((ProposalDecision::Adopted, _, _)) => None,
            Some((ProposalDecision::Declined { .. }, _, _)) => Some("was declined"),
            None => Some("waits for a named person to adopt it"),
        }
    }

    /// The revision `revision` was derived from with the same source and the
    /// same geometry, such as by a change of material.
    pub(crate) fn same_design_before(&self, revision: &Digest) -> Option<&Digest> {
        let content = self.revisions.get(revision)?;
        let parent = content.parent.as_ref()?;
        let earlier = self.revisions.get(parent)?;
        let same = |name: &str| {
            let of = content.artifacts.get(name);
            of.is_some() && of == earlier.artifacts.get(name)
        };
        (content.part == earlier.part && same("design_source") && same("geometry"))
            .then_some(parent)
    }

    /// Every revision of `part` a line may name: those of the part, and the
    /// proposals for it, which an older log may hold in a line.
    pub(crate) fn named_revisions<'a>(
        &'a self,
        part: &'a PartId,
    ) -> impl Iterator<Item = &'a Digest> + 'a {
        self.parts
            .get(part)
            .into_iter()
            .flat_map(|record| &record.revisions)
            .chain(
                self.design_proposals
                    .iter()
                    .filter_map(move |(id, record)| {
                        (&record.content.revision.part == part && self.not_adopted(id).is_some())
                            .then_some(id)
                    }),
            )
    }
}

/// The worker that rebuilt a submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerId {
    pub name: String,
    pub version: String,
    /// The worker ran with no network and could write only to its work area.
    pub sandboxed: bool,
}

/// The list of a script's files, stored as one artifact. Its digest names the source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceTree {
    pub entry: String,
    pub files: BTreeMap<String, Digest>,
}

/// One output: the part it belongs to, the rebuilt file and the revision made from it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub part: PartId,
    pub geometry: Digest,
    pub revision: Digest,
    pub prediction: Option<Prediction>,
    pub measured: Option<Measured>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmissionContent {
    pub kind: SourceKind,
    /// The source tree artifact. `None` for exact geometry.
    pub tree: Option<Digest>,
    pub parameters: BTreeMap<String, Parameter>,
    /// The worker that rebuilt it. `None` for exact geometry.
    pub worker: Option<WorkerId>,
    pub outputs: BTreeMap<String, Output>,
    /// Where a prediction and a measurement disagree, or could not be compared.
    pub findings: Vec<String>,
}

impl SubmissionContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebuildCheck {
    pub reproduced: bool,
    pub worker: WorkerId,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmissionRecord {
    pub content: SubmissionContent,
    pub by: ActorId,
    pub at_ms: u64,
    /// Later rebuilds, and whether each gave the same files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rebuilds: Vec<RebuildCheck>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "design_event", rename_all = "snake_case")]
pub enum DesignEvent {
    Submitted {
        submission: Digest,
        content: SubmissionContent,
    },
    Rebuilt {
        submission: Digest,
        reproduced: bool,
        worker: WorkerId,
    },
    /// A design proposal rebuilt again, as a submission is.
    ProposalRebuilt {
        proposal: Digest,
        reproduced: bool,
        worker: WorkerId,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignState {
    pub submissions: BTreeMap<Digest, SubmissionRecord>,
    /// Later rebuilds of each design proposal, by its part revision.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proposal_rebuilds: BTreeMap<Digest, Vec<RebuildCheck>>,
}

impl DesignState {
    pub fn is_empty(&self) -> bool {
        self.submissions.is_empty() && self.proposal_rebuilds.is_empty()
    }

    pub fn submission(&self, submission: &Digest) -> Result<&SubmissionRecord> {
        self.submissions
            .get(submission)
            .ok_or_else(|| Error::not_found("design submission", submission))
    }

    /// Checks that `record` is allowed, before it is written and on replay.
    pub fn check(&self, record: &DesignEvent, tenant: &crate::state::TenantState) -> Result<()> {
        let (revisions, artifacts) = (&tenant.revisions, &tenant.artifacts);
        match record {
            DesignEvent::Submitted {
                submission,
                content,
            } => {
                if &content.id()? != submission {
                    return Err(Error::invalid(
                        "design submission",
                        "its identifier is not the hash of its contents",
                    ));
                }
                if self.submissions.contains_key(submission) {
                    return Err(Error::invalid(
                        "design submission",
                        format!("an identical submission {submission} is already recorded"),
                    ));
                }
                // The same rules planning applies before the worker runs.
                if content.outputs.is_empty()
                    || crate::rules::over(content.outputs.len(), MAX_OUTPUTS)
                {
                    return Err(Error::invalid(
                        "design submission",
                        format!("declare 1 to {MAX_OUTPUTS} outputs"),
                    ));
                }
                for name in content.outputs.keys() {
                    check_output_name(name)?;
                }
                let parts: std::collections::BTreeSet<_> = content
                    .outputs
                    .values()
                    .map(|output| &output.part)
                    .collect();
                if parts.len() != content.outputs.len() {
                    return Err(Error::invalid(
                        "design submission",
                        "two outputs name the same part; one output is one part",
                    ));
                }
                check_parameters(&content.parameters)?;
                if content.kind == SourceKind::Exact && !content.parameters.is_empty() {
                    return Err(Error::invalid(
                        "design submission",
                        "exact geometry has no recipe, so it takes no parameters",
                    ));
                }
                match (content.kind, &content.tree, &content.worker) {
                    (SourceKind::Script, Some(tree), Some(_)) => {
                        if !artifacts.contains_key(tree) {
                            return Err(Error::not_found("source tree", tree));
                        }
                    }
                    (SourceKind::Exact, None, None) => {}
                    _ => return Err(Error::invalid(
                        "design submission",
                        "a script names its source tree and worker; exact geometry names neither",
                    )),
                }
                for (name, output) in &content.outputs {
                    let revision = revisions
                        .get(&output.revision)
                        .ok_or_else(|| Error::not_found("part revision", &output.revision))?;
                    if revision.part != output.part
                        || revision.artifacts.get("geometry") != Some(&output.geometry)
                    {
                        return Err(Error::invalid(
                            "design submission",
                            format!("output {name} does not match its part revision"),
                        ));
                    }
                }
                Ok(())
            }
            DesignEvent::Rebuilt { submission, .. } => {
                if self.submission(submission)?.content.kind != SourceKind::Script {
                    return Err(Error::invalid(
                        "design submission",
                        "exact geometry has no recipe to rebuild",
                    ));
                }
                Ok(())
            }
            DesignEvent::ProposalRebuilt { proposal, .. } => {
                if tenant.design_proposals.contains_key(proposal) {
                    Ok(())
                } else {
                    Err(Error::not_found("design proposal", proposal))
                }
            }
        }
    }

    pub fn apply(&mut self, record: &DesignEvent, actor: &ActorId, at_ms: u64) {
        let rebuilt = |reproduced: bool, worker: &WorkerId| RebuildCheck {
            reproduced,
            worker: worker.clone(),
            by: actor.clone(),
            at_ms,
        };
        match record {
            DesignEvent::Submitted {
                submission,
                content,
            } => {
                self.submissions.insert(
                    submission.clone(),
                    SubmissionRecord {
                        content: content.clone(),
                        by: actor.clone(),
                        at_ms,
                        rebuilds: Vec::new(),
                    },
                );
            }
            DesignEvent::Rebuilt {
                submission,
                reproduced,
                worker,
            } => {
                if let Some(record) = self.submissions.get_mut(submission) {
                    record.rebuilds.push(rebuilt(*reproduced, worker));
                }
            }
            DesignEvent::ProposalRebuilt {
                proposal,
                reproduced,
                worker,
            } => self
                .proposal_rebuilds
                .entry(proposal.clone())
                .or_default()
                .push(rebuilt(*reproduced, worker)),
        }
    }
}

/// What the hub gives a design worker.
pub struct RebuildInput<'a> {
    /// Source files by relative path.
    pub files: &'a BTreeMap<String, Vec<u8>>,
    pub entry: &'a str,
    pub parameters: &'a BTreeMap<String, Parameter>,
}

/// A worker that turns design source into exact geometry.
///
/// Given the same input and version it must give the same bytes. It runs out
/// of process, with no network and a fixed file area.
pub trait DesignWorker: Send + Sync {
    fn id(&self) -> WorkerId;
    /// Runs the source and returns each STEP file it produced, by output name.
    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>>;
}

/// A source path is relative, stays inside the tree and uses plain characters.
pub fn check_source_path(path: &str) -> Result<()> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/');
    let valid = !path.is_empty()
        && path.len() <= MAX_FIELD_LEN
        && path.bytes().all(plain)
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    if valid {
        Ok(())
    } else {
        Err(Error::invalid(
            "source path",
            format!("{path:?} is not a relative path of letters, digits, '.', '_', '-' and '/'"),
        ))
    }
}

pub(crate) fn check_source(files: &BTreeMap<String, FileBytes>, entry: &str) -> Result<()> {
    let bad = |reason| Error::invalid("design source", reason);
    if files.is_empty()
        || files.len() > MAX_SOURCE_FILES
        || files.values().map(|file| file.0.len()).sum::<usize>() > MAX_SOURCE_BYTES
    {
        return Err(bad(format!(
            "give 1 to {MAX_SOURCE_FILES} files of at most {MAX_SOURCE_BYTES} bytes in all"
        )));
    }
    for path in files.keys() {
        check_source_path(path)?;
    }
    let bytes = &files
        .get(entry)
        .ok_or_else(|| {
            bad(format!(
                "the entry file {entry} is not among the source files"
            ))
        })?
        .0;
    if entry.ends_with(".json") {
        let doc: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| bad(format!("the entry is not valid JSON: {error}")))?;
        if let Some(commands) = doc.get("commands") {
            check_commands(commands)?;
        }
    }
    Ok(())
}

fn check_commands(commands: &serde_json::Value) -> Result<()> {
    let bad = |reason| Error::invalid("SolidCraft command script", reason);
    let commands = commands
        .as_array()
        .filter(|commands| commands.len() <= MAX_COMMANDS)
        .ok_or_else(|| {
            bad(format!(
                "commands must be an array of at most {MAX_COMMANDS} steps"
            ))
        })?;
    for (index, step) in commands.iter().enumerate() {
        let number = index + 1;
        let object = step
            .as_object()
            .ok_or_else(|| bad(format!("step {number} is not a command")))?;
        let mut names = ["command", "id"]
            .iter()
            .filter_map(|key| object.get(*key).filter(|v| !v.is_null()))
            .peekable();
        if names.peek().is_none() {
            return Err(bad(format!("step {number} is not a command")));
        }
        for (key, value) in object {
            if !matches!(key.as_str(), "command" | "id") && unsafe_argument(key, value) {
                return Err(bad(format!(
                    "step {number} names a file outside the source tree"
                )));
            }
        }
        for name in names {
            let name = name
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            if !name.contains('.')
                || !name.split('.').all(|component| {
                    !component.is_empty()
                        && component
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                })
            {
                return Err(bad(format!("step {number} is not a command")));
            }
            let namespace = name.split('.').next().unwrap_or_default();
            if matches!(
                namespace,
                "config"
                    | "diagnostics"
                    | "engine"
                    | "panel"
                    | "plugin"
                    | "settings"
                    | "storage"
                    | "tab"
                    | "ui"
                    | "window"
            ) || (namespace == "file" && name != "file.import")
            {
                return Err(bad(format!(
                    "step {number}: {name} reaches outside the design"
                )));
            }
        }
    }
    Ok(())
}

fn unsafe_argument(key: &str, value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(text) => {
            let trimmed = text.trim();
            text.contains('\0')
                || (!matches!(key, "comment" | "description" | "label" | "note" | "title")
                    && (trimmed.starts_with(['/', '~'])
                        || trimmed.split('/').any(|part| part == "..")
                        || text.contains(['\\', ':'])))
        }
        serde_json::Value::Array(items) => items.iter().any(|item| unsafe_argument("", item)),
        serde_json::Value::Object(items) => {
            items.iter().any(|(key, item)| unsafe_argument(key, item))
        }
        _ => false,
    }
}

/// An output name is a file stem of plain characters.
pub fn check_output_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(Error::invalid(
            "output name",
            format!("{name:?} is not 1 to 64 letters, digits, '_' and '-'"),
        ))
    }
}

pub fn check_parameters(parameters: &BTreeMap<String, Parameter>) -> Result<()> {
    if crate::rules::over(parameters.len(), MAX_PARAMETERS) {
        return Err(Error::invalid(
            "design submission",
            format!("give at most {MAX_PARAMETERS} parameters"),
        ));
    }
    for (name, parameter) in parameters {
        check_output_name(name).map_err(|_| {
            Error::invalid(
                "parameter",
                format!("{name:?} is not 1 to 64 letters, digits, '_' and '-'"),
            )
        })?;
        if crate::rules::over(parameter.unit.len(), MAX_FIELD_LEN) {
            return Err(Error::invalid(
                "parameter",
                format!("the unit of {name} is longer than {MAX_FIELD_LEN} bytes"),
            ));
        }
        if parameter.unit.trim().is_empty() {
            return Err(Error::invalid(
                "parameter",
                format!("{name} has no unit; write \"count\" or \"ratio\" for a bare number"),
            ));
        }
        let below = parameter.min.is_some_and(|min| parameter.value < min);
        let above = parameter.max.is_some_and(|max| parameter.value > max);
        if below || above {
            return Err(Error::invalid(
                "parameter",
                format!("{name} is outside its declared range"),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod source_checks {
    use super::*;
    use serde_json::json;

    #[test]
    fn solidcraft_source_accepts_local_files_and_rejects_unsafe_scripts() {
        let script = |commands| {
            BTreeMap::from([(
                "main.json".to_owned(),
                FileBytes(json!({"commands": commands}).to_string().into_bytes()),
            )])
        };
        assert!(check_source(
            &script(json!([{"command": "file.import", "params": {"path": "inside/part.step"}}])),
            "main.json"
        )
        .is_ok());
        for step in [
            json!({"id": " PLUGIN.install "}),
            json!({"command": "file.export", "params": {"path": "part.step"}}),
            json!({"command": "file.import", "params": {"path": "inside/../../hub.log"}}),
            json!({"command": "file.import", "params": {"path": "/shop/secret.step"}}),
            json!({"command": "file.import", "params": {"path": "part.step\0"}}),
            json!({"command": "solid.box", "description": {"path": "../other-tenant.step"}}),
        ] {
            assert!(check_source(&script(json!([step])), "main.json").is_err());
        }
        assert!(check_source(
            &script(json!(vec![
                json!({"command": "solid.box"});
                MAX_COMMANDS + 1
            ])),
            "main.json"
        )
        .is_err());
        assert!(check_source(&BTreeMap::new(), "main.json").is_err());
        for (entry, size) in [("../main.sc", 1), ("main.sc", MAX_SOURCE_BYTES + 1)] {
            assert!(check_source(
                &BTreeMap::from([(entry.to_owned(), FileBytes(vec![0; size]))]),
                entry
            )
            .is_err());
        }
    }
}
