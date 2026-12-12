//! The CAM engine the hub calls in process.
//!
//! `harness-cam` depends on this crate, so the hub cannot call it directly.
//! It implements [`CamEngine`] instead, and `lsh` gives the hub one with
//! `Hub::with_cam`, as it does the geometry worker. Every input and output is
//! bytes or a type this crate owns.

use serde::{Deserialize, Serialize};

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
    pub verification_subdivisions: u32,
    /// Label and value rows for the declaration: `header`, `stock`,
    /// `fixtures`, `tools` and `operations`, formatted by the engine.
    pub display: serde_json::Value,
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
}

impl WorkEstimate {
    /// Cells times moves times subdivisions, twice for stage 8: the number
    /// the work cap is set against.
    pub fn work(&self) -> f64 {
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
}
