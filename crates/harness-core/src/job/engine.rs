//! The CAM engine the hub calls in process.
//!
//! `harness-cam` depends on this crate, so the hub cannot call it directly.
//! It implements [`CamEngine`] instead, and `lsh` gives the hub one with
//! `Hub::with_cam`, as it does the geometry worker. Every input and output is
//! bytes or a type this crate owns.

use serde::{Deserialize, Serialize};

use super::release::{
    AutonomyPolicy, FindingAcceptance, GateFailure, GeometryCheckEvidence, QualificationRecord,
    ReleaseApproval, RevisionClearanceEvidence, ShopInventoryRecords,
};
use super::reports::{Facts, FindingRow, Outputs};
use crate::error::Result;
use crate::ids::{Digest, TenantId};
use crate::research::Number;
use crate::tooling::engine::EngineTool;

/// One stage of a pipeline run, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Compile,
    Plan,
    Verify,
    Post,
    Decode,
    Compare,
    Reverify,
}

impl Stage {
    pub const ALL: [Self; 7] = [
        Self::Compile,
        Self::Plan,
        Self::Verify,
        Self::Post,
        Self::Decode,
        Self::Compare,
        Self::Reverify,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compile => "compile",
            Self::Plan => "plan",
            Self::Verify => "verify",
            Self::Post => "post",
            Self::Decode => "decode",
            Self::Compare => "compare",
            Self::Reverify => "reverify",
        }
    }

    /// The stage's name for people.
    pub fn title(self) -> &'static str {
        match self {
            Self::Compile => "Compile the manifest",
            Self::Plan => "Plan the toolpaths",
            Self::Verify => "Verify the plan (stage 5)",
            Self::Post => "Post the program",
            Self::Decode => "Decode the program",
            Self::Compare => "Compare with the plan",
            Self::Reverify => "Re-verify the decoded program (stage 8)",
        }
    }

    /// The file name the hub stores this stage's report under, for the
    /// stages whose report it stores.
    pub fn stored_name(self) -> Option<&'static str> {
        match self {
            Self::Plan => Some("job-plan.json"),
            Self::Verify => Some("job-stage5.json"),
            Self::Compare => Some("job-decode-agreement.json"),
            Self::Reverify => Some("job-stage8.json"),
            Self::Compile | Self::Post | Self::Decode => None,
        }
    }
}

/// The end a tool's structural sections are listed from. There is one: the
/// maths, the job file and the form all list them from the tip up. A list
/// that does not say was written before this was fixed, when the form asked
/// for them the other way round, so which end it starts from is not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionsFrom {
    Tip,
}

/// Whether a list of sections could mean two tools: it does not say which end
/// it starts from, and read from the other end it is another list.
pub fn sections_order_unsaid<T: PartialEq>(sections: &[T], from: Option<SectionsFrom>) -> bool {
    from.is_none() && !sections.iter().eq(sections.iter().rev())
}

/// One section of a tool for the deflection check, as `harness-cutting` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuralSection {
    pub length_mm: Number,
    pub diameter_mm: Number,
    pub youngs_modulus_gpa: Number,
    pub poissons_ratio: Number,
}

/// A tool from the library, built by the hub, for the engine to add to a manifest.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryTool {
    /// The tool's record id in the manifest: its assembly id.
    pub record_id: String,
    /// The station the job file expects, used as the tool number.
    pub station: u32,
    pub tool: EngineTool,
    pub structural_sections: Vec<StructuralSection>,
    pub structural_sections_from: Option<SectionsFrom>,
}

/// One linear axis of the manifest's kinematic profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AxisSpan {
    pub name: String,
    /// Maximum minus minimum travel.
    pub span_mm: f64,
}

/// A tool typed out in the manifest, not taken from the library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypedTool {
    pub record_id: String,
    pub tool_number: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationRef {
    pub id: String,
    pub tool_record_id: String,
}

/// What the hub needs to know about a manifest, read without compiling it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestSummary {
    pub tenant: TenantId,
    pub job_id: String,
    pub revision: Digest,
    pub machine_profile_id: String,
    pub machine_profile_version: String,
    pub linear_axes: Vec<AxisSpan>,
    pub dialect_id: String,
    pub post_version: String,
    pub work_coordinate_code: String,
    pub stock_record_id: String,
    pub divisions: [u32; 3],
    pub fixture_record_ids: Vec<String>,
    pub typed_tools: Vec<TypedTool>,
    pub operations: Vec<OperationRef>,
    /// The `material_cutting` name, if the manifest gives one.
    pub material: Option<String>,
    /// The outer size of the stock blank. None in a summary stored before
    /// sizes were recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_size: Option<StockSize>,
    pub verification_subdivisions: u32,
    /// Label and value rows for the declaration: `header`, `stock`,
    /// `fixtures`, `tools` and `operations`, formatted by the engine.
    pub display: serde_json::Value,
}

/// The outer size of a manifest's stock blank, as the hub compares it with
/// the stock record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StockSize {
    /// A box, X by Y by Z.
    Box {
        size_mm: [f64; 3],
    },
    RoundBar {
        diameter_mm: f64,
        length_mm: f64,
    },
}

/// The program text of a result, made again in memory by [`CamEngine::post`].
///
/// It has no `Serialize`, and its `Debug` shows only its digest and line
/// count, so it cannot reach an answer, a record or a log by accident. The
/// hub drops it once the gate has read it; nothing stores it before release.
pub struct Program {
    text: String,
    digest: Digest,
}

impl Program {
    pub fn new(text: String) -> Self {
        let digest = Digest::of(text.as_bytes());
        Self { text, digest }
    }

    /// SHA-256 of the text.
    pub fn digest(&self) -> &Digest {
        &self.digest
    }

    /// The text, for the engine's gate and, after release, the exported file.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text itself, for the release that stores it.
    pub fn into_text(self) -> String {
        self.text
    }
}

impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Program")
            .field("digest", &self.digest)
            .field("lines", &self.text.lines().count())
            .finish_non_exhaustive()
    }
}

/// The evidence the hub builds from its own records for the release gate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GateEvidence {
    pub tenant: TenantId,
    pub revision_clearance: RevisionClearanceEvidence,
    pub geometry_check: GeometryCheckEvidence,
    pub qualification: QualificationRecord,
    pub shop_records: ShopInventoryRecords,
    pub acceptances: Vec<FindingAcceptance>,
    pub approvals: Vec<ReleaseApproval>,
    pub autonomy: AutonomyPolicy,
}

/// What [`CamEngine::release`] runs the gate on: a result's stored outputs,
/// the program text made again from them, and the hub's evidence.
pub struct GateInput<'a> {
    pub resolved: &'a [u8],
    pub plan: &'a [u8],
    pub stage5: &'a [u8],
    pub agreement: &'a [u8],
    pub stage8: &'a [u8],
    pub program: &'a Program,
    pub evidence: &'a GateEvidence,
}

/// What a gate that passed gives, as JSON bytes. The program text is not
/// here: the hub already holds it, from [`CamEngine::post`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Released {
    pub release_digest: Digest,
    pub release_record: Vec<u8>,
    pub evidence_bundle: Vec<u8>,
    pub setup_sheet: Vec<u8>,
}

/// The release gate's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateOutcome {
    Passed(Released),
    /// Every failure, each with its condition.
    Refused(Vec<GateFailure>),
}

/// The machine profile and post of a resolved manifest, as the release gate
/// compares them with a qualification record (condition 6).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileIdentity {
    pub machine_profile_id: String,
    pub machine_profile_version: String,
    /// The digest the compiled manifest gives its machine profile and
    /// spindle limits.
    pub machine_profile_digest: Digest,
    pub dialect_id: String,
    pub post_version: String,
    /// The digest of every other controller setting the manifest declares,
    /// and of the two above: the whole dialect but its work coordinate, which
    /// each job chooses. What a controller does with them is proven only by
    /// qualifying it, so a step counts for one set of them.
    pub controller_digest: Digest,
}

/// The size of a run, worked out after compile and before verify.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkEstimate {
    /// An upper bound on the stock cells, refined cells included, computed
    /// from the declaration without building the grid.
    pub cells: u64,
    /// Every planned move. When an upper bound on the moves, worked out
    /// from the declaration before planning, already puts the run over
    /// [`super::WORK_CAP`], the engine does not plan and gives that bound.
    pub moves: u64,
    pub subdivisions: u32,
    /// Finding the metal each move meets, for the force checks, in the same
    /// unit as the rest. It grows with the moves and with how close together
    /// the passes lie.
    pub metal: u64,
}

impl WorkEstimate {
    /// Cells times moves times subdivisions, twice for stage 8, and finding
    /// the metal: the number the work cap is set against.
    pub fn work(&self) -> f64 {
        self.simulation() + self.metal as f64
    }

    /// The part that moves the tool through the stock grid.
    pub fn simulation(&self) -> f64 {
        self.cells as f64 * self.moves as f64 * f64::from(self.subdivisions) * 2.0
    }
}

/// The stage that stopped, with the engine's error text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stopped {
    pub stage: Stage,
    pub error: String,
}

/// What one run of the engine gives back. The program text is not here:
/// the engine posts and decodes it in memory, hashes it and drops it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineRun {
    pub stopped: Option<Stopped>,
    /// The stored outputs, as JSON, for the stages that ran.
    pub plan: Option<Vec<u8>>,
    pub stage5: Option<Vec<u8>>,
    pub agreement: Option<Vec<u8>>,
    pub stage8: Option<Vec<u8>>,
    /// SHA-256 of the posted program text, when post ran.
    pub program_digest: Option<Digest>,
    /// The engine's own account of the findings and facts. The hub derives
    /// both from the stored reports and refuses the run if they differ.
    pub findings: Vec<FindingRow>,
    pub facts: Facts,
    /// Time and cutting numbers per operation, for display.
    pub operations: serde_json::Value,
}

impl EngineRun {
    /// The stored report of `stage`, when the stage ran and has one.
    pub fn output(&self, stage: Stage) -> Option<&[u8]> {
        match stage {
            Stage::Plan => self.plan.as_deref(),
            Stage::Verify => self.stage5.as_deref(),
            Stage::Compare => self.agreement.as_deref(),
            Stage::Reverify => self.stage8.as_deref(),
            Stage::Compile | Stage::Post | Stage::Decode => None,
        }
    }

    /// Takes the stored report of `stage` out of the run.
    pub fn take_output(&mut self, stage: Stage) -> Option<Vec<u8>> {
        match stage {
            Stage::Plan => self.plan.take(),
            Stage::Verify => self.stage5.take(),
            Stage::Compare => self.agreement.take(),
            Stage::Reverify => self.stage8.take(),
            Stage::Compile | Stage::Post | Stage::Decode => None,
        }
    }

    /// The stored reports, as [`reports::derive`](super::reports::derive) reads them.
    pub fn outputs(&self) -> Outputs<'_> {
        Outputs::from_fn(|stage| self.output(stage))
    }
}

/// The CAM pipeline, called by the hub.
pub trait CamEngine: Send + Sync {
    /// The engine revision recorded on every result.
    fn revision(&self) -> u32;

    /// Parses a manifest and summarises it. Does not compile it.
    fn read(&self, manifest: &[u8]) -> Result<ManifestSummary>;

    /// The machine profile and post of a manifest, with the profile digest
    /// exactly as compile gives it. Does not compile the manifest.
    fn profile(&self, manifest: &[u8]) -> Result<ProfileIdentity>;

    /// Adds the library tools to a manifest and returns its canonical bytes,
    /// whose SHA-256 is the manifest digest.
    fn resolve(&self, manifest: &[u8], library: &[LibraryTool]) -> Result<Vec<u8>>;

    /// Compiles and plans a resolved manifest and returns the size of the
    /// run. `None` when compile or plan stops: the run then records why.
    /// A run too large to plan by its declared step sizes is not planned:
    /// the estimate then counts an upper bound on the moves instead.
    fn estimate(&self, resolved: &[u8]) -> Result<Option<WorkEstimate>>;

    /// Runs compile, plan, verify, post, decode, compare and re-verify.
    fn run(&self, resolved: &[u8]) -> Result<EngineRun>;

    /// The engine part of the setup sheet, from a resolved manifest and its
    /// stored plan: the stock, the planned work offset, the fixtures in their
    /// declared frames, and the operations in order with their key settings
    /// and times. Worded and formatted for people. Writes nothing.
    fn sheet(&self, resolved: &[u8], plan: &[u8]) -> Result<serde_json::Value>;

    /// Posts the stored plan of a resolved manifest again, in memory, and
    /// returns the program text. The hub compares its digest with the one
    /// the run recorded, uses it, and drops it. Writes nothing.
    fn post(&self, resolved: &[u8], plan: &[u8]) -> Result<Program>;

    /// Reads `text` back with the engine's own reader and requires every move
    /// to be the stored plan's. For the marked program of a qualification
    /// step, whose comments are not the post's. Writes nothing.
    fn check_marked(&self, resolved: &[u8], plan: &[u8], text: &str) -> Result<()>;

    /// Runs the release gate on a result's stored outputs, the program text
    /// from [`Self::post`] and the hub's evidence. Refuses a program that is
    /// not the one the stored plan posts. Writes nothing.
    fn release(&self, input: &GateInput<'_>) -> Result<GateOutcome>;
}
