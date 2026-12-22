//! Canonical job manifest declaration and deterministic compiler (Stages 1 & 2).
//!
//! Every machine, tool, stock blank, fixture, controller dialect and operation
//! parameter must be explicitly declared. Missing or out-of-range values refuse
//! compilation rather than falling back to hidden defaults.

use std::collections::{BTreeMap, BTreeSet};

use harness_core::canonical;
use harness_core::ids::{Digest, TenantId};
use harness_core::job::sections_order_unsaid;
pub use harness_core::job::SectionsFrom;
use harness_cutting::{CuttingError, MaterialToolSection};
use harness_kinematics::{
    stock::{CylinderExtent, Stock, StockError, TargetRefinement},
    verify::BodyFrame,
    ControlPoint, Cutter, LinearAxis, Machine, MachineProfile, ProfileError, Side, ToolAssembly,
    ToolError, ToolSegment, ToolSettings, Travel, Vec3, WorkOffset, WorkOffsetError, Workpiece,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_DECIMALS: u8 = 6;
const MIN_LINEAR_DECIMALS: u8 = 3;
const MIN_ROTARY_DECIMALS: u8 = 3;

/// Provenance of declared cutting parameters (`docs/06-cam-and-verification.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataSourceKind {
    MakerData,
    MeasuredTrial,
    Inferred,
}

/// Supported controller dialect families.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialectFamily {
    /// Standard ISO 6983 / RS-274 metric G-code (`G90`/`G21`/`G17`/`G94`, `G54`..`G59`, `G00`/`G01`, `G43 Hn`).
    IsoRs274,
}

/// Controller and postprocessor declaration. No dialect behavior is assumed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControllerDialect {
    pub dialect_id: String,
    pub family: DialectFamily,
    pub post_version: String,
    /// Work coordinate word, restricted to `G54` through `G59`.
    pub work_coordinate_code: String,
    pub linear_decimals: u8,
    pub rotary_decimals: u8,
    pub feed_decimals: u8,
    pub spindle_decimals: u8,
    pub use_tool_length_comp: bool,
    /// The machine position of the Z axis, as the controller reads it and as
    /// the machine profile's travel is given, that the post retracts the
    /// spindle to with `G53 G00 Z` before a spindle stop, a tool length
    /// cancel, a tool change and the program end. It has no default: a
    /// manifest without it parses, so its job can be read, and compile
    /// refuses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_retract_machine_z_mm: Option<f64>,
    /// How the controller moves the axes in a G00 rapid. Left out, it is
    /// `independent`, the safe reading: every rapid is checked over the
    /// whole box between its ends. It is written only when `interpolated`,
    /// so a manifest that leaves it out keeps its digest.
    #[serde(default, skip_serializing_if = "RapidMotion::is_independent")]
    pub rapid_motion: RapidMotion,
}

impl ControllerDialect {
    /// The digest of every setting but the work coordinate, which each job
    /// chooses. A qualification step counts for one set of them: what a
    /// controller does with them is proven only at the machine. It is taken
    /// over the settings as they are stored, so one added later changes it
    /// only for a manifest that gives it.
    pub fn settings_digest(&self) -> Result<Digest, CompileError> {
        let mut settings =
            serde_json::to_value(self).map_err(|e| CompileError::Canonical(e.to_string()))?;
        if let Some(object) = settings.as_object_mut() {
            object.remove("work_coordinate_code");
        }
        canonical_digest(&settings)
    }
}

/// How a controller moves its axes in a rapid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RapidMotion {
    /// Each axis moves at its own fastest rate, so the axes do not finish
    /// together and the tool may pass anywhere in the box between the ends
    /// of the move. Many controllers do this unless set otherwise.
    #[default]
    Independent,
    /// The axes start and stop together, so the tool moves on the straight
    /// line between the ends, as in a feed move.
    Interpolated,
}

impl RapidMotion {
    /// Whether this is the default, safe reading.
    pub fn is_independent(&self) -> bool {
        *self == Self::Independent
    }
}

/// Declared spindle capability envelope for the machine profile.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpindleLimits {
    pub min_rpm: f64,
    pub max_rpm: f64,
    pub max_power_kw: f64,
    pub max_torque_nm: f64,
}

/// Optional Cartesian slab refinement around target faces.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRefinementSpec {
    pub band_mm: f64,
    pub max_cell_mm: f64,
}

/// Inner (certain) and outer (possible) bounds of the raw blank in part coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StockBlankShape {
    Box {
        inner: [Vec3; 2],
        outer: [Vec3; 2],
    },
    RoundBar {
        origin_mm: Vec3,
        axis: Vec3,
        inner: CylinderExtent,
        outer: CylinderExtent,
    },
}

/// Declared raw stock blank and simulation grid resolution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StockDeclaration {
    pub record_id: String,
    pub shape: StockBlankShape,
    pub divisions: [u32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refinement: Option<TargetRefinementSpec>,
}

/// Protected finished-part envelope in part coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetDeclaration {
    pub inner: [Vec3; 2],
    pub outer: [Vec3; 2],
    /// When true, any remaining stock outside `outer` at job completion emits a blocking/uncertain finding.
    pub check_leftover: bool,
}

/// Serializable attachment frame for a fixture or machine body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeclaredBodyFrame {
    Machine,
    Part,
    HeadLinear,
    TableLinear,
    TableRotary { index: usize },
    HeadRotary { index: usize },
}

impl DeclaredBodyFrame {
    pub fn to_kinematics(self) -> BodyFrame {
        match self {
            Self::Machine => BodyFrame::Machine,
            Self::Part => BodyFrame::Part,
            Self::HeadLinear => BodyFrame::HeadLinear,
            Self::TableLinear => BodyFrame::TableLinear,
            Self::TableRotary { index } => BodyFrame::Table(index),
            Self::HeadRotary { index } => BodyFrame::Head(index),
        }
    }
}

/// Declared workholding or machine obstacle envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureDeclaration {
    pub record_id: String,
    pub frame: DeclaredBodyFrame,
    pub min_mm: Vec3,
    pub max_mm: Vec3,
    pub allow_stock_contact: bool,
}

/// Serializable workpiece load summary for rotary axes declaring load limits.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkpieceDeclaration {
    pub mass_kg: f64,
    pub diameter_mm: f64,
    pub length_mm: f64,
    pub com_offset_mm: f64,
    pub tailstock: bool,
}

impl WorkpieceDeclaration {
    pub fn to_kinematics(self) -> Workpiece {
        Workpiece {
            mass_kg: self.mass_kg,
            diameter_mm: self.diameter_mm,
            length_mm: self.length_mm,
            com_offset_mm: self.com_offset_mm,
            tailstock: self.tailstock,
        }
    }
}

/// Declared tool assembly, cutting edge count, and optional structural sections for deflection checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolDeclaration {
    pub record_id: String,
    pub tool_number: u32,
    pub flutes: u32,
    pub nominal_diameter_mm: f64,
    pub gauge_length_mm: f64,
    pub cutter: Cutter,
    pub shank: ToolSegment,
    pub holder: ToolSegment,
    pub spindle_nose: ToolSegment,
    pub settings: ToolSettings,
    pub cutter_radial_tolerance_mm: [f64; 2],
    /// Whether the end cuts right across to the centre. Left out, a cutter
    /// with a flat at its tip is not taken to, and the planner refuses to
    /// send it straight down into metal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub centre_cutting: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// The tool outside the holder as solid round sections, from the tip up to
    /// the holder face, for the deflection check.
    pub structural_sections: Vec<MaterialToolSection>,
    /// That the sections start from the tip. None on a manifest written before
    /// the order was fixed: the check then takes the worse of the two orders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structural_sections_from: Option<SectionsFrom>,
}

impl ToolDeclaration {
    /// Builds a declaration from a tool-library assembly the hub turned into
    /// an engine tool (`ToolingState::engine_tool`), so a job names library
    /// tools instead of typing their shapes out. The hub has already refused
    /// an assembly whose latest measurement is out of tolerance. No structural
    /// sections are declared, so deflection is not checked for it.
    pub fn from_library(
        record_id: impl Into<String>,
        tool_number: u32,
        tool: &harness_core::tooling::engine::EngineTool,
    ) -> Self {
        let [cutter, shank, holder, spindle_nose] = tool.assembly.segments().clone();
        Self {
            record_id: record_id.into(),
            tool_number,
            flutes: tool.flutes,
            nominal_diameter_mm: tool.nominal_diameter_mm,
            gauge_length_mm: tool.assembly.gauge_length_mm(),
            cutter: Cutter {
                segment: cutter,
                cutting_length_mm: tool.assembly.cutting_length_mm(),
            },
            shank,
            holder,
            spindle_nose,
            settings: tool.assembly.settings(),
            cutter_radial_tolerance_mm: tool.cutter_radial_tolerance_mm,
            centre_cutting: tool.centre_cutting,
            structural_sections: Vec::new(),
            structural_sections_from: None,
        }
    }

    /// The distance from the tip to the holder face: how far the tool stands
    /// out of its holder, at its measured length when it has one.
    fn stick_out_mm(&self) -> f64 {
        let nominal = self.holder.profile.first().map_or(0.0, |point| point.z_mm);
        let seated = self
            .settings
            .measured_gauge_mm
            .map_or(0.0, |measured| measured - self.gauge_length_mm);
        nominal + seated
    }

    /// Whether the sections could be read from either end as another tool.
    pub fn sections_order_unsaid(&self) -> bool {
        sections_order_unsaid(&self.structural_sections, self.structural_sections_from)
    }
}

/// Optional declared material cutting-force coefficients for power, torque and deflection checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialCuttingDeclaration {
    pub name: String,
    pub source: DataSourceKind,
    pub kc1_1_n_mm2: f64,
    pub kienzle_mc: f64,
    pub radial_to_tangential_ratio: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_force_n_per_mm: Option<f64>,
}

/// Cutting parameters explicitly declared per operation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationCuttingParams {
    pub source: DataSourceKind,
    pub spindle_rpm: f64,
    pub feed_mm_min: f64,
    pub plunge_feed_mm_min: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_deflection_mm: Option<f64>,
}

/// Explicit Z planes in part coordinates (`top_z_mm < retract_z_mm < clearance_z_mm`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClearanceHeights {
    pub clearance_z_mm: f64,
    pub retract_z_mm: f64,
    pub top_z_mm: f64,
}

/// Climb versus conventional milling direction for right-hand (`M03`) spindle rotation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MillingDirection {
    Climb,
    Conventional,
}

/// Explicit hole retract mode for drilling and peck-drilling operations.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum DrillRetract {
    /// Axial `G00` rapid retract; permitted only for constant-radius cutters with zero radial tolerance.
    Rapid,
    /// Axial `G01` feed retract out of the bore up to `retract_z_mm`.
    Feed { feed_mm_min: f64 },
}

/// Supported 3-axis machining strategies built on the 5-axis kinematic foundation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Strategy3Axis {
    Face {
        min_xy_mm: [f64; 2],
        max_xy_mm: [f64; 2],
        bottom_z_mm: f64,
        max_stepdown_mm: f64,
        stepover_mm: f64,
        overhang_mm: f64,
    },
    PocketRect {
        min_xy_mm: [f64; 2],
        max_xy_mm: [f64; 2],
        bottom_z_mm: f64,
        max_stepdown_mm: f64,
        stepover_mm: f64,
        radial_stock_to_leave_mm: f64,
        axial_stock_to_leave_mm: f64,
        direction: MillingDirection,
    },
    ContourRect {
        boss_min_xy_mm: [f64; 2],
        boss_max_xy_mm: [f64; 2],
        bottom_z_mm: f64,
        max_stepdown_mm: f64,
        radial_offset_passes: u32,
        stepover_mm: f64,
        radial_stock_to_leave_mm: f64,
        axial_stock_to_leave_mm: f64,
        direction: MillingDirection,
    },
    Drill {
        holes_xy_mm: Vec<[f64; 2]>,
        bottom_z_mm: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peck_depth_mm: Option<f64>,
        retract: DrillRetract,
    },
}

/// One declared machining operation in execution order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationDeclaration {
    pub id: String,
    pub tool_record_id: String,
    pub cutting: OperationCuttingParams,
    pub heights: ClearanceHeights,
    pub strategy: Strategy3Axis,
}

impl OperationDeclaration {
    /// The fastest feed any move of the operation is declared at: the
    /// cutting feed, the plunge feed or a drill's feed retract.
    pub fn fastest_feed_mm_min(&self) -> f64 {
        let retract = match &self.strategy {
            Strategy3Axis::Drill {
                retract: DrillRetract::Feed { feed_mm_min },
                ..
            } => *feed_mm_min,
            _ => 0.0,
        };
        self.cutting
            .feed_mm_min
            .max(self.cutting.plunge_feed_mm_min)
            .max(retract)
    }
}

/// Complete, self-contained Phase 4 job manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobManifest {
    pub tenant: TenantId,
    pub job_id: String,
    pub revision: Digest,
    pub machine_profile_id: String,
    pub machine_profile_version: String,
    pub machine_profile: MachineProfile,
    pub spindle_limits: SpindleLimits,
    pub dialect: ControllerDialect,
    pub work_offset: WorkOffset,
    pub stock: StockDeclaration,
    pub target: TargetDeclaration,
    pub fixtures: Vec<FixtureDeclaration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_body_contacts: Vec<[String; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rotary_workpieces: Vec<Option<WorkpieceDeclaration>>,
    pub tools: Vec<ToolDeclaration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_cutting: Option<MaterialCuttingDeclaration>,
    pub home_position_part_mm: Vec3,
    pub tool_axis_part: Vec3,
    pub verification_subdivisions: u32,
    pub operations: Vec<OperationDeclaration>,
}

#[derive(Debug, Error)]
pub enum CompileError {
    #[error("invalid identifier for {field}: {reason}")]
    Identifier {
        field: &'static str,
        reason: &'static str,
    },
    #[error("invalid machine profile: {0}")]
    MachineProfile(#[from] ProfileError),
    #[error("machine axis {axis:?} is missing a declared positive finite max_rate")]
    MissingAxisRate { axis: String },
    #[error("invalid work offset: {0}")]
    WorkOffset(#[from] WorkOffsetError),
    #[error(
        "the work offset turns the part's axes (x_axis {x_axis:?}, z_axis {z_axis:?}). The {dialect} \
         post shifts the work coordinate (G54 to G59) but has no rotation, tilted-plane or \
         tool-centre-point command, so the machine would cut the unturned path. Keep x_axis \
         (1, 0, 0) and z_axis (0, 0, 1) and turn the part model to match the machine instead"
    )]
    RotatedWorkOffset {
        dialect: &'static str,
        x_axis: Vec3,
        z_axis: Vec3,
    },
    #[error(
        "linear axis {axis:?} moves the tool along {direction:?} relative to the work, not \
         {wanted:?}. The program's {axis} word tells the control to move the axis named {axis}, so \
         the part would be cut mirrored or turned while every check passed. Give the direction in \
         which positive {axis} moves the tool over the work: on an axis that moves the table that \
         is the opposite of the table's own motion"
    )]
    AxisDirection {
        axis: &'static str,
        direction: Vec3,
        wanted: Vec3,
    },
    #[error(
        "the machine profile has no linear axis named {missing}; it names {named}. The program \
         moves the linear axes with X, Y and Z words only, so they must have those names"
    )]
    AxisNames {
        missing: &'static str,
        named: String,
    },
    #[error("invalid spindle limits: {0}")]
    SpindleLimits(&'static str),
    #[error("invalid controller dialect: {0}")]
    Dialect(&'static str),
    #[error(
        "the controller dialect names post version {declared}, and this engine writes programs with \
         post version {written}. A machine qualified with the older programs has not run these, so \
         they do not count for it. Declare the machine setup again with a new profile version, \
         then make a new version of the job with it"
    )]
    PostVersion {
        declared: String,
        written: &'static str,
    },
    #[error("invalid safe retract height: {0}")]
    SafeRetract(String),
    #[error("invalid tool {record_id:?}: {reason}")]
    Tool { record_id: String, reason: String },
    #[error("duplicate tool record_id or tool_number: {0}")]
    DuplicateTool(String),
    #[error("invalid stock or target declaration: {0}")]
    Stock(#[from] StockError),
    #[error("round-bar stock cannot use box target refinement")]
    RoundBarRefinementUnsupported,
    #[error("invalid fixture {record_id:?}: {reason}")]
    Fixture { record_id: String, reason: String },
    #[error("invalid allowed body contact pair ({0:?}, {1:?})")]
    AllowedContact(String, String),
    #[error("rotary_workpieces length ({got}) must match machine rotary axis count ({expected})")]
    RotaryWorkpieceCount { got: usize, expected: usize },
    #[error("rotary axis {axis:?} declares load limits and requires a workpiece declaration")]
    MissingRotaryWorkpiece { axis: String },
    #[error("invalid material cutting declaration: {0}")]
    MaterialCutting(&'static str),
    #[error("invalid home position or tool axis: {0}")]
    Pose(&'static str),
    #[error("verification_subdivisions ({0}) must be between 1 and 1024")]
    Subdivisions(u32),
    #[error("job manifest must declare at least one operation")]
    NoOperations,
    #[error("duplicate operation id {0:?}")]
    DuplicateOperation(String),
    #[error("operation {op_id:?} references undeclared tool {tool_record_id:?}")]
    UnknownOperationTool {
        op_id: String,
        tool_record_id: String,
    },
    #[error("operation {op_id:?} invalid: {reason}")]
    Operation { op_id: String, reason: String },
    #[error(
        "the operations use tools {tool_numbers:?} but the controller dialect does not use tool \
         length compensation. Without G43 every tool after the first cuts at the first tool's \
         length, off by the difference in gauge length. Turn on tool length compensation or use \
         one tool"
    )]
    ToolsWithoutLengthCompensation { tool_numbers: Vec<u32> },
    #[error("cutting physics validation failed on operation {op_id:?}: {source}")]
    CuttingPhysics { op_id: String, source: CuttingError },
    #[error("canonical serialization failed: {0}")]
    Canonical(String),
}

/// Validated, immutable compiled job manifest with canonical SHA-256 digests.
#[derive(Debug, Clone)]
pub struct CompiledManifest {
    manifest: JobManifest,
    safe_retract_z_index: usize,
    safe_retract_machine_z_mm: f64,
    canonical_bytes: Vec<u8>,
    manifest_digest: Digest,
    machine_profile_digest: Digest,
    tools_digest: Digest,
    stock_digest: Digest,
    fixtures_digest: Digest,
    machine: Machine,
    tools_by_id: BTreeMap<String, CompiledTool>,
    tools_by_number: BTreeMap<u32, String>,
}

#[derive(Debug, Clone)]
pub struct CompiledTool {
    pub declaration: ToolDeclaration,
    pub assembly: ToolAssembly,
    pub tip_radius_mm: f64,
    pub max_cutter_radius_mm: f64,
    pub constant_radius_zero_tol: bool,
}

impl CompiledTool {
    /// Whether the tool may go straight down into metal: it is declared to
    /// cut at its centre, or it says nothing and its edges run to a point on
    /// its axis, as a drill's do.
    pub fn cuts_at_centre(&self) -> bool {
        self.declaration
            .centre_cutting
            .unwrap_or(self.tip_radius_mm <= 0.0)
    }
}

fn positive_finite(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

fn non_negative_finite(v: f64) -> bool {
    v.is_finite() && v >= 0.0
}

fn vec3_finite(v: Vec3) -> bool {
    v.0.is_finite() && v.1.is_finite() && v.2.is_finite()
}

pub(crate) fn check_identifier(field: &'static str, value: &str) -> Result<(), CompileError> {
    if value.is_empty() || value.len() > 64 {
        return Err(CompileError::Identifier {
            field,
            reason: "must be 1 to 64 ASCII characters",
        });
    }
    let ok = value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && !value.starts_with('.');
    if !ok {
        return Err(CompileError::Identifier {
            field,
            reason: "allowed characters are A-Z, a-z, 0-9, '-', '_' and '.' (not leading '.')",
        });
    }
    Ok(())
}

/// How far a tool's structural sections may add up from its stick-out: half a
/// millimetre changes the bending of a 35 mm stick-out by about 4%.
const SECTIONS_LENGTH_TOLERANCE_MM: f64 = 0.5;

/// The largest stepover between two rings of a pocket or a contour, as a
/// fraction of the cutter's certain floor diameter. The rings are rectangles
/// with square corners. Two rings
/// a stepover `s` apart leave a corner point uncut when it is farther than the
/// floor radius `r` from both: from the inner ring's corner along the
/// diagonal, a point at `t` is `t * sqrt(2)` from that corner and `s - t` from
/// both sides of the outer ring. Such a point exists exactly when
/// `s > r * (1 + 1 / sqrt(2))`, about `0.8536` of the diameter, so 0.85 leaves
/// none.
pub const RING_STEPOVER_FRACTION: f64 = 0.85;

/// Rounding room above the stepover cap: a nanometre, far inside the gap
/// between 0.85 and 0.8536 of any real cutter's diameter.
const RING_STEPOVER_SLACK_MM: f64 = 1e-6;

/// The direction the tool moves relative to the work when a linear axis
/// moves positive: its own direction on the head, the reverse on the table.
pub(crate) fn tool_relative_direction(axis: &LinearAxis) -> Vec3 {
    match axis.side {
        Side::Head => axis.direction,
        Side::Table => axis.direction * -1.0,
    }
}

/// A travel inset by its margin: the positions a program may command.
pub(crate) fn effective_travel(travel: Travel) -> (f64, f64) {
    (travel.min + travel.margin, travel.max - travel.margin)
}

/// How far an axis may lean from the direction its word means and still be
/// that direction: 1e-6 of a radian, a micrometre across a metre of travel.
const AXIS_WORD_TOLERANCE: f64 = 1e-6;

/// Each linear word and the part direction its axis must move the tool.
pub(crate) const AXIS_WORDS: [(&str, Vec3); 3] = [
    ("X", Vec3(1.0, 0.0, 0.0)),
    ("Y", Vec3(0.0, 1.0, 0.0)),
    ("Z", Vec3(0.0, 0.0, 1.0)),
];

/// Whether positive motion of the axis moves the tool along `wanted`, a part
/// axis: the one rule compile refuses a machine by and the setup sheet gives
/// a work offset register by.
pub(crate) fn moves_tool_along(axis: &LinearAxis, wanted: Vec3) -> bool {
    let lean = tool_relative_direction(axis) - wanted;
    [lean.0, lean.1, lean.2]
        .iter()
        .all(|d| d.abs() <= AXIS_WORD_TOLERANCE)
}

/// Refuses linear axes the post cannot write. A control moves the axis
/// *named* X by the X word, and the post writes part coordinates, so the axes
/// must be named X, Y and Z and each must move the tool toward its own
/// positive part direction.
fn check_axis_words(profile: &MachineProfile) -> Result<(), CompileError> {
    for (name, wanted) in AXIS_WORDS {
        let Some(axis) = profile.linear.iter().find(|axis| axis.name == name) else {
            let named: Vec<&str> = profile.linear.iter().map(|a| a.name.as_str()).collect();
            return Err(CompileError::AxisNames {
                missing: name,
                named: named.join(", "),
            });
        };
        if !moves_tool_along(axis, wanted) {
            return Err(CompileError::AxisDirection {
                axis: name,
                direction: tool_relative_direction(axis),
                wanted,
            });
        }
    }
    Ok(())
}

/// The place of the linear axis named `Z` in the profile and the dialect's
/// safe retract height, after checking that
/// the dialect's safe retract height is one the post can write and the
/// reader can read: declared, finite, exact at the linear decimals, and a
/// position the Z axis may reach. [`check_axis_words`] has checked that Z
/// moves the tool along +Z, away from the work, so `G53 G00 Z` raises the
/// tool and moves nothing else.
pub(crate) fn check_safe_retract(
    profile: &MachineProfile,
    dialect: &ControllerDialect,
) -> Result<(usize, f64), CompileError> {
    let refuse = |reason: String| Err(CompileError::SafeRetract(reason));
    let Some(z_mm) = dialect.safe_retract_machine_z_mm else {
        return refuse(
            "the controller dialect declares no safe_retract_machine_z_mm. The post retracts the \
             spindle with G53 G00 Z to this machine Z position before a spindle stop, a tool \
             length cancel, a tool change and the program end, and there is no default for it"
                .into(),
        );
    };
    let Some(index) = profile.linear.iter().position(|axis| axis.name == "Z") else {
        return refuse("the machine profile has no linear axis named Z for G53 Z to move".into());
    };
    let axis = &profile.linear[index];
    if !z_mm.is_finite() {
        return refuse("safe_retract_machine_z_mm must be finite".into());
    }
    let scale = 10_f64.powi(i32::from(dialect.linear_decimals));
    if (z_mm * scale - (z_mm * scale).round()).abs() > 1e-6 {
        return refuse(format!(
            "safe_retract_machine_z_mm ({z_mm}) has more than the {} linear decimals the post \
             writes",
            dialect.linear_decimals
        ));
    }
    let (low, high) = effective_travel(axis.travel_mm);
    if z_mm < low || z_mm > high {
        return refuse(format!(
            "safe_retract_machine_z_mm ({z_mm}) is outside the Z travel inside its margin, {low} \
             to {high} mm"
        ));
    }
    Ok((index, z_mm))
}

/// How far a unit axis may lean from a machine axis and still be that axis:
/// 1e-6 of a radian, a micrometre across a metre of part.
const MACHINE_AXIS_TOLERANCE: f64 = 1e-6;

/// True when the work offset only shifts the part: its X and Z directions,
/// scaled to unit length, are the machine's X and Z within
/// [`MACHINE_AXIS_TOLERANCE`]. A work offset that has passed
/// [`WorkOffset::validate`] has finite axes of unit length within 1e-6.
pub(crate) fn keeps_machine_axes(offset: &WorkOffset) -> bool {
    let along = |axis: Vec3, expected: Vec3| {
        let norm = axis.norm();
        if !(norm.is_finite() && norm > 0.0) {
            return false;
        }
        let unit = axis * norm.recip();
        (unit.0 - expected.0).abs() <= MACHINE_AXIS_TOLERANCE
            && (unit.1 - expected.1).abs() <= MACHINE_AXIS_TOLERANCE
            && (unit.2 - expected.2).abs() <= MACHINE_AXIS_TOLERANCE
    };
    along(offset.x_axis, Vec3(1.0, 0.0, 0.0)) && along(offset.z_axis, Vec3(0.0, 0.0, 1.0))
}

fn canonical_digest<T: Serialize>(value: &T) -> Result<Digest, CompileError> {
    canonical::digest(value).map_err(|e| CompileError::Canonical(e.to_string()))
}

impl JobManifest {
    /// The digest of the machine profile and spindle limits, as compile
    /// gives it to the compiled manifest. A qualification record names it.
    pub fn machine_profile_digest(&self) -> Result<Digest, CompileError> {
        canonical_digest(&(&self.machine_profile, &self.spindle_limits))
    }

    /// Validates every declaration with zero defaults and produces a deterministic [`CompiledManifest`].
    pub fn compile(&self) -> Result<CompiledManifest, CompileError> {
        check_identifier("job_id", &self.job_id)?;
        check_identifier("machine_profile_id", &self.machine_profile_id)?;
        check_identifier("machine_profile_version", &self.machine_profile_version)?;
        check_identifier("dialect.dialect_id", &self.dialect.dialect_id)?;
        check_identifier("dialect.post_version", &self.dialect.post_version)?;
        check_identifier("stock.record_id", &self.stock.record_id)?;

        // Machine profile & axis rates
        let machine = Machine::new(self.machine_profile.clone())?;
        for axis in &self.machine_profile.linear {
            if !axis.max_rate.is_some_and(positive_finite) {
                return Err(CompileError::MissingAxisRate {
                    axis: axis.name.clone(),
                });
            }
        }
        for axis in &self.machine_profile.rotary {
            if !axis.max_rate.is_some_and(positive_finite) {
                return Err(CompileError::MissingAxisRate {
                    axis: axis.name.clone(),
                });
            }
        }

        // Work offset
        self.work_offset.validate()?;
        match self.dialect.family {
            // The ISO RS-274 post writes part coordinates under a plain
            // G54..G59 shift, so the part's axes must be the machine's
            // (docs/15-multi-axis-engine.md, "Tool-centre-point mode").
            DialectFamily::IsoRs274 => {
                if !keeps_machine_axes(&self.work_offset) {
                    return Err(CompileError::RotatedWorkOffset {
                        dialect: "ISO RS-274",
                        x_axis: self.work_offset.x_axis,
                        z_axis: self.work_offset.z_axis,
                    });
                }
                if self.dialect.post_version != crate::post::POST_VERSION {
                    return Err(CompileError::PostVersion {
                        declared: self.dialect.post_version.clone(),
                        written: crate::post::POST_VERSION,
                    });
                }
                check_axis_words(&self.machine_profile)?;
            }
        }

        // Spindle limits
        if !positive_finite(self.spindle_limits.min_rpm)
            || !positive_finite(self.spindle_limits.max_rpm)
            || self.spindle_limits.min_rpm > self.spindle_limits.max_rpm
            || !positive_finite(self.spindle_limits.max_power_kw)
            || !positive_finite(self.spindle_limits.max_torque_nm)
        {
            return Err(CompileError::SpindleLimits(
                "min_rpm, max_rpm, max_power_kw and max_torque_nm must be positive, finite and min_rpm <= max_rpm",
            ));
        }

        // Dialect validation
        if !matches!(
            self.dialect.work_coordinate_code.as_str(),
            "G54" | "G55" | "G56" | "G57" | "G58" | "G59"
        ) {
            return Err(CompileError::Dialect(
                "work_coordinate_code must be one of G54, G55, G56, G57, G58 or G59",
            ));
        }
        if !(MIN_LINEAR_DECIMALS..=MAX_DECIMALS).contains(&self.dialect.linear_decimals) {
            return Err(CompileError::Dialect(
                "linear_decimals must be between 3 and 6",
            ));
        }
        if !(MIN_ROTARY_DECIMALS..=MAX_DECIMALS).contains(&self.dialect.rotary_decimals) {
            return Err(CompileError::Dialect(
                "rotary_decimals must be between 3 and 6",
            ));
        }
        if !(1..=4).contains(&self.dialect.feed_decimals) {
            return Err(CompileError::Dialect(
                "feed_decimals must be between 1 and 4",
            ));
        }
        if self.dialect.spindle_decimals > 2 {
            return Err(CompileError::Dialect(
                "spindle_decimals must be between 0 and 2",
            ));
        }
        let (safe_retract_z_index, safe_retract_machine_z_mm) =
            check_safe_retract(&self.machine_profile, &self.dialect)?;

        // Stock and target validation (proves representability and containment without allocating cells)
        validate_verification_grids(&self.stock, &self.target)?;

        // Fixtures & allowed contacts
        let rotary_len = self.machine_profile.rotary.len();
        let mut fixture_ids = BTreeSet::new();
        for fixture in &self.fixtures {
            check_identifier("fixture.record_id", &fixture.record_id)?;
            if !fixture_ids.insert(fixture.record_id.clone()) {
                return Err(CompileError::Fixture {
                    record_id: fixture.record_id.clone(),
                    reason: "duplicate fixture record_id".into(),
                });
            }
            let valid_frame = match fixture.frame {
                DeclaredBodyFrame::TableRotary { index } => self
                    .machine_profile
                    .rotary
                    .get(index)
                    .is_some_and(|r| r.side == harness_kinematics::Side::Table),
                DeclaredBodyFrame::HeadRotary { index } => self
                    .machine_profile
                    .rotary
                    .get(index)
                    .is_some_and(|r| r.side == harness_kinematics::Side::Head),
                _ => true,
            };
            if !valid_frame {
                return Err(CompileError::Fixture {
                    record_id: fixture.record_id.clone(),
                    reason: "rotary frame index does not match a declared rotary axis on that side"
                        .into(),
                });
            }
            let d = fixture.max_mm - fixture.min_mm;
            if !vec3_finite(fixture.min_mm)
                || !vec3_finite(fixture.max_mm)
                || !positive_finite(d.0)
                || !positive_finite(d.1)
                || !positive_finite(d.2)
            {
                return Err(CompileError::Fixture {
                    record_id: fixture.record_id.clone(),
                    reason: "fixture min_mm and max_mm must form a positive finite 3-D box".into(),
                });
            }
        }
        for [a, b] in &self.allowed_body_contacts {
            if a == b || !fixture_ids.contains(a) || !fixture_ids.contains(b) {
                return Err(CompileError::AllowedContact(a.clone(), b.clone()));
            }
        }

        // Rotary workpieces
        if !self.rotary_workpieces.is_empty() && self.rotary_workpieces.len() != rotary_len {
            return Err(CompileError::RotaryWorkpieceCount {
                got: self.rotary_workpieces.len(),
                expected: rotary_len,
            });
        }
        for (i, axis) in self.machine_profile.rotary.iter().enumerate() {
            let declared = self.rotary_workpieces.get(i).and_then(|w| *w);
            if axis.load.is_some() && declared.is_none() {
                return Err(CompileError::MissingRotaryWorkpiece {
                    axis: axis.name.clone(),
                });
            }
            if let Some(wp) = declared {
                machine
                    .check_workpiece(i, &wp.to_kinematics())
                    .map_err(|e| CompileError::Fixture {
                        record_id: axis.name.clone(),
                        reason: e.to_string(),
                    })?;
            }
        }

        // Tools
        if self.tools.is_empty() {
            return Err(CompileError::Tool {
                record_id: String::new(),
                reason: "declare at least one tool assembly".into(),
            });
        }
        let mut tools_by_id = BTreeMap::new();
        let mut tools_by_number = BTreeMap::new();
        for tool in &self.tools {
            check_identifier("tool.record_id", &tool.record_id)?;
            if tool.tool_number == 0 {
                return Err(CompileError::Tool {
                    record_id: tool.record_id.clone(),
                    reason: "tool_number must be >= 1".into(),
                });
            }
            if tool.flutes == 0 || tool.flutes > 128 {
                return Err(CompileError::Tool {
                    record_id: tool.record_id.clone(),
                    reason: "flutes must be between 1 and 128".into(),
                });
            }
            if !positive_finite(tool.nominal_diameter_mm) {
                return Err(CompileError::Tool {
                    record_id: tool.record_id.clone(),
                    reason: "nominal_diameter_mm must be positive and finite".into(),
                });
            }
            let assembly = ToolAssembly::new(
                tool.gauge_length_mm,
                tool.cutter.clone(),
                tool.shank.clone(),
                tool.holder.clone(),
                tool.spindle_nose.clone(),
            )
            .and_then(|a| a.with_settings(tool.settings))
            .and_then(|a| {
                a.with_cutter_radial_tolerance(
                    tool.cutter_radial_tolerance_mm[0],
                    tool.cutter_radial_tolerance_mm[1],
                )
            })
            .map_err(|e: ToolError| CompileError::Tool {
                record_id: tool.record_id.clone(),
                reason: e.to_string(),
            })?;

            if let ControlPoint::OnAxis { z_mm } = tool.settings.control_point {
                if z_mm != 0.0 {
                    return Err(CompileError::Tool {
                        record_id: tool.record_id.clone(),
                        reason: format!(
                            "its control point is {z_mm} mm above the tip. Every height of a \
                             3-axis operation is the tip's, so the cutter would go {z_mm} mm \
                             deeper than the job says. Leave the control point at the tip"
                        ),
                    });
                }
            }

            let profile = &assembly.segments()[0].profile;
            let tip_radius_mm = profile.first().map_or(0.0, |p| p.radius_mm);
            let max_cutter_radius_mm = profile
                .iter()
                .filter(|p| p.z_mm <= assembly.cutting_length_mm() + 1e-9)
                .map(|p| p.radius_mm)
                .fold(0.0_f64, f64::max);
            if (2.0 * max_cutter_radius_mm - tool.nominal_diameter_mm).abs() > 1e-6 {
                return Err(CompileError::Tool {
                    record_id: tool.record_id.clone(),
                    reason: format!(
                        "nominal_diameter_mm ({}) does not match 2 * max cutting radius ({})",
                        tool.nominal_diameter_mm,
                        2.0 * max_cutter_radius_mm
                    ),
                });
            }
            for section in &tool.structural_sections {
                if !positive_finite(section.length_mm)
                    || !positive_finite(section.diameter_mm)
                    || !positive_finite(section.youngs_modulus_gpa)
                    || !(0.0..0.5).contains(&section.poissons_ratio)
                {
                    return Err(CompileError::Tool {
                        record_id: tool.record_id.clone(),
                        reason: "structural_sections require positive length_mm, diameter_mm, youngs_modulus_gpa and poissons_ratio in [0, 0.5)".into(),
                    });
                }
            }
            if !tool.structural_sections.is_empty() {
                let total: f64 = tool.structural_sections.iter().map(|s| s.length_mm).sum();
                let stick_out = tool.stick_out_mm();
                if (total - stick_out).abs() > SECTIONS_LENGTH_TOLERANCE_MM {
                    return Err(CompileError::Tool {
                        record_id: tool.record_id.clone(),
                        reason: format!(
                            "its structural_sections are {} mm long together, and it stands {} mm \
                             out of its holder. Bending grows with the cube of the length, so list \
                             the whole of it, from the tip up to the holder face",
                            crate::sheet::num(total),
                            crate::sheet::num(stick_out),
                        ),
                    });
                }
            }
            let constant_radius_zero_tol = tool.cutter_radial_tolerance_mm == [0.0, 0.0]
                && profile.windows(2).all(|w| w[0].radius_mm == w[1].radius_mm);

            if tools_by_number
                .insert(tool.tool_number, tool.record_id.clone())
                .is_some()
            {
                return Err(CompileError::DuplicateTool(format!(
                    "T{}",
                    tool.tool_number
                )));
            }
            if tools_by_id
                .insert(
                    tool.record_id.clone(),
                    CompiledTool {
                        declaration: tool.clone(),
                        assembly,
                        tip_radius_mm,
                        max_cutter_radius_mm,
                        constant_radius_zero_tol,
                    },
                )
                .is_some()
            {
                return Err(CompileError::DuplicateTool(tool.record_id.clone()));
            }
        }

        // Material cutting declaration
        if let Some(mat) = &self.material_cutting {
            if mat.name.trim().is_empty()
                || !positive_finite(mat.kc1_1_n_mm2)
                || !(0.0..1.0).contains(&mat.kienzle_mc)
                || !non_negative_finite(mat.radial_to_tangential_ratio)
                || mat
                    .edge_force_n_per_mm
                    .is_some_and(|e| !non_negative_finite(e))
            {
                return Err(CompileError::MaterialCutting(
                    "require non-empty name, positive kc1_1_n_mm2, kienzle_mc in [0, 1), and non-negative ratios",
                ));
            }
        }

        // Home position and tool axis
        if !vec3_finite(self.home_position_part_mm) || !vec3_finite(self.tool_axis_part) {
            return Err(CompileError::Pose(
                "home_position_part_mm and tool_axis_part must be finite",
            ));
        }
        let axis_norm = self.tool_axis_part.norm();
        if (axis_norm - 1.0).abs() > 1e-6 {
            return Err(CompileError::Pose(
                "tool_axis_part must be unit length within 1e-6",
            ));
        }
        if (self.tool_axis_part.0.abs() > 1e-9)
            || (self.tool_axis_part.1.abs() > 1e-9)
            || (self.tool_axis_part.2 - 1.0).abs() > 1e-6
        {
            return Err(CompileError::Pose(
                "Phase 4 3-axis strategies require tool_axis_part aligned with part +Z (0, 0, 1)",
            ));
        }

        if !(1..=1024).contains(&self.verification_subdivisions) {
            return Err(CompileError::Subdivisions(self.verification_subdivisions));
        }

        // Operations
        if self.operations.is_empty() {
            return Err(CompileError::NoOperations);
        }
        let mut op_ids = BTreeSet::new();
        let mut used_tool_numbers = BTreeSet::new();
        for op in &self.operations {
            check_identifier("operation.id", &op.id)?;
            if !op_ids.insert(op.id.clone()) {
                return Err(CompileError::DuplicateOperation(op.id.clone()));
            }
            let Some(tool) = tools_by_id.get(&op.tool_record_id) else {
                return Err(CompileError::UnknownOperationTool {
                    op_id: op.id.clone(),
                    tool_record_id: op.tool_record_id.clone(),
                });
            };
            used_tool_numbers.insert(tool.declaration.tool_number);
            validate_operation(
                op,
                tool,
                &self.spindle_limits,
                self.material_cutting.as_ref(),
            )?;
            check_written_exactly(op, &self.dialect)?;
            if self.home_position_part_mm.2 < op.heights.clearance_z_mm {
                return Err(CompileError::Operation {
                    op_id: op.id.clone(),
                    reason: "home_position_part_mm.z must be at or above operation clearance_z_mm"
                        .into(),
                });
            }
        }
        // The planner places every tool from its own declared gauge length.
        // Without G43 the controller places every tool at the first tool's
        // length, so a second tool would cut off by the difference.
        if !self.dialect.use_tool_length_comp && used_tool_numbers.len() > 1 {
            return Err(CompileError::ToolsWithoutLengthCompensation {
                tool_numbers: used_tool_numbers.into_iter().collect(),
            });
        }

        let canonical_bytes =
            canonical::to_bytes(self).map_err(|e| CompileError::Canonical(e.to_string()))?;
        let manifest_digest = Digest::of(&canonical_bytes);
        let machine_profile_digest = self.machine_profile_digest()?;
        let tools_digest = canonical_digest(&self.tools)?;
        let stock_digest = canonical_digest(&self.stock)?;
        let fixtures_digest = canonical_digest(&(&self.fixtures, &self.allowed_body_contacts))?;

        Ok(CompiledManifest {
            manifest: self.clone(),
            safe_retract_z_index,
            safe_retract_machine_z_mm,
            canonical_bytes,
            manifest_digest,
            machine_profile_digest,
            tools_digest,
            stock_digest,
            fixtures_digest,
            machine,
            tools_by_id,
            tools_by_number,
        })
    }
}

/// Refuses a speed, feed or floor height the program cannot say: the post
/// rounds each to the dialect's decimals, so the program would run a number
/// the run did not verify and the setup sheet does not print. Positions in X
/// and Y are not held to it: a hole on a circle has no short decimal, and
/// the program is verified again as it is read back.
fn check_written_exactly(
    op: &OperationDeclaration,
    dialect: &ControllerDialect,
) -> Result<(), CompileError> {
    let (rpm, feed, linear) = (
        (dialect.spindle_decimals, "spindle speed"),
        (dialect.feed_decimals, "feed"),
        (dialect.linear_decimals, "height"),
    );
    let mut numbers = vec![
        ("spindle_rpm", op.cutting.spindle_rpm, rpm),
        ("plunge_feed_mm_min", op.cutting.plunge_feed_mm_min, feed),
    ];
    numbers.push(match &op.strategy {
        Strategy3Axis::Face { bottom_z_mm, .. }
        | Strategy3Axis::PocketRect { bottom_z_mm, .. }
        | Strategy3Axis::ContourRect { bottom_z_mm, .. }
        | Strategy3Axis::Drill { bottom_z_mm, .. } => ("bottom_z_mm", *bottom_z_mm, linear),
    });
    match &op.strategy {
        Strategy3Axis::Drill {
            retract: DrillRetract::Feed { feed_mm_min },
            ..
        } => numbers.push(("retract feed_mm_min", *feed_mm_min, feed)),
        // The program's floor is the bottom and this together.
        Strategy3Axis::PocketRect {
            axial_stock_to_leave_mm,
            ..
        }
        | Strategy3Axis::ContourRect {
            axial_stock_to_leave_mm,
            ..
        } => numbers.push(("axial_stock_to_leave_mm", *axial_stock_to_leave_mm, linear)),
        _ => {}
    }
    // A drill goes down at the plunge feed, and its program never says the other.
    if !matches!(op.strategy, Strategy3Axis::Drill { .. }) {
        numbers.push(("feed_mm_min", op.cutting.feed_mm_min, feed));
    }
    for (field, value, (decimals, kind)) in numbers {
        let written = format!("{value:.*}", usize::from(decimals));
        let same = written
            .parse::<f64>()
            .is_ok_and(|parsed| (parsed - value).abs() <= 1e-9 * value.abs().max(1.0));
        if !same {
            let plural = if decimals == 1 { "" } else { "s" };
            return Err(CompileError::Operation {
                op_id: op.id.clone(),
                reason: format!(
                    "{field} ({value}) has more than the {decimals} decimal{plural} the post writes for a {kind}, so the program would say {written}. Give {written} instead"
                ),
            });
        }
    }
    Ok(())
}

fn validate_operation(
    op: &OperationDeclaration,
    tool: &CompiledTool,
    spindle: &SpindleLimits,
    material: Option<&MaterialCuttingDeclaration>,
) -> Result<(), CompileError> {
    let bad = |reason: String| CompileError::Operation {
        op_id: op.id.clone(),
        reason,
    };
    if !positive_finite(op.cutting.spindle_rpm)
        || op.cutting.spindle_rpm < spindle.min_rpm
        || op.cutting.spindle_rpm > spindle.max_rpm
    {
        return Err(bad(format!(
            "spindle_rpm ({}) must lie within declared spindle limits [{}..={}]",
            op.cutting.spindle_rpm, spindle.min_rpm, spindle.max_rpm
        )));
    }
    if !positive_finite(op.cutting.feed_mm_min) || !positive_finite(op.cutting.plunge_feed_mm_min) {
        return Err(bad(
            "feed_mm_min and plunge_feed_mm_min must be positive and finite".into(),
        ));
    }
    if let Some(max_defl) = op.cutting.max_deflection_mm {
        if !positive_finite(max_defl) {
            return Err(bad("max_deflection_mm must be positive and finite".into()));
        }
        if tool.declaration.structural_sections.is_empty() {
            return Err(bad(
                "max_deflection_mm requires structural_sections on the declared tool".into(),
            ));
        }
        if material.is_none() {
            return Err(bad(
                "max_deflection_mm requires material_cutting on the job manifest".into(),
            ));
        }
    }
    if !op.heights.top_z_mm.is_finite()
        || !op.heights.retract_z_mm.is_finite()
        || !op.heights.clearance_z_mm.is_finite()
        || !(op.heights.top_z_mm < op.heights.retract_z_mm
            && op.heights.retract_z_mm <= op.heights.clearance_z_mm)
    {
        return Err(bad(
            "heights must be finite and satisfy top_z_mm < retract_z_mm <= clearance_z_mm".into(),
        ));
    }

    let cutting_len = tool.assembly.cutting_length_mm();
    let diam = tool.declaration.nominal_diameter_mm;
    let r_outer = tool.max_cutter_radius_mm + tool.declaration.cutter_radial_tolerance_mm[1];

    // The flat the cutter is certain to have at its tip.
    let floor_diameter =
        2.0 * (tool.tip_radius_mm - tool.declaration.cutter_radial_tolerance_mm[0]);
    // Rounded down, so the number shown is always accepted.
    let rounded_down = |mm: f64| crate::sheet::num((mm * 1000.0).floor() / 1000.0);
    // The rings are rectangles with square corners, so material between two
    // rings is cut only within the floor radius of either: see
    // RING_STEPOVER_FRACTION.
    let ring_stepover = |what: &str, stepover_mm: f64| {
        let cap = RING_STEPOVER_FRACTION * floor_diameter;
        if stepover_mm <= cap + RING_STEPOVER_SLACK_MM {
            return Ok(());
        }
        Err(bad(format!(
            "{what} stepover_mm ({}) is above {RING_STEPOVER_FRACTION} times the cutter's certain \
             floor diameter ({} mm), so the square-cornered rings would leave uncut pins at their \
             corners; use at most {} mm",
            crate::sheet::num(stepover_mm),
            crate::sheet::num(floor_diameter),
            rounded_down(cap),
        )))
    };

    match &op.strategy {
        Strategy3Axis::Face {
            min_xy_mm,
            max_xy_mm,
            bottom_z_mm,
            max_stepdown_mm,
            stepover_mm,
            overhang_mm,
        } => {
            if tool.tip_radius_mm <= 0.0 {
                return Err(bad(
                    "facing requires a flat-bottom cutter with positive tip radius".into(),
                ));
            }
            if !min_xy_mm.iter().chain(max_xy_mm).all(|v| v.is_finite())
                || min_xy_mm[0] >= max_xy_mm[0]
                || min_xy_mm[1] >= max_xy_mm[1]
            {
                return Err(bad("min_xy_mm must be strictly less than max_xy_mm".into()));
            }
            if !bottom_z_mm.is_finite() || *bottom_z_mm >= op.heights.top_z_mm {
                return Err(bad("bottom_z_mm must be finite and below top_z_mm".into()));
            }
            if !positive_finite(*max_stepdown_mm) || *max_stepdown_mm > cutting_len {
                return Err(bad(
                    "max_stepdown_mm must be positive and <= tool cutting_length_mm".into(),
                ));
            }
            if !positive_finite(*stepover_mm) || *stepover_mm >= diam {
                return Err(bad(
                    "facing stepover_mm must be positive and strictly less than tool nominal_diameter_mm"
                        .into(),
                ));
            }
            // Straight passes farther apart than the flat of the cutter leave
            // a ridge as high as its corner radius between them.
            if *stepover_mm > floor_diameter + RING_STEPOVER_SLACK_MM {
                return Err(bad(format!(
                    "facing stepover_mm ({}) is above the cutter's certain floor diameter ({} \
                     mm), so ridges would stand between the passes; use at most {} mm",
                    crate::sheet::num(*stepover_mm),
                    crate::sheet::num(floor_diameter),
                    rounded_down(floor_diameter),
                )));
            }
            if !non_negative_finite(*overhang_mm) {
                return Err(bad("overhang_mm must be finite and >= 0".into()));
            }
        }
        Strategy3Axis::PocketRect {
            min_xy_mm,
            max_xy_mm,
            bottom_z_mm,
            max_stepdown_mm,
            stepover_mm,
            radial_stock_to_leave_mm,
            axial_stock_to_leave_mm,
            ..
        } => {
            if tool.tip_radius_mm <= 0.0 {
                return Err(bad(
                    "rectangular pocketing requires a flat-bottom cutter with positive tip radius"
                        .into(),
                ));
            }
            if !min_xy_mm.iter().chain(max_xy_mm).all(|v| v.is_finite())
                || min_xy_mm[0] >= max_xy_mm[0]
                || min_xy_mm[1] >= max_xy_mm[1]
            {
                return Err(bad("min_xy_mm must be strictly less than max_xy_mm".into()));
            }
            if !non_negative_finite(*radial_stock_to_leave_mm)
                || !non_negative_finite(*axial_stock_to_leave_mm)
            {
                return Err(bad("stock_to_leave values must be finite and >= 0".into()));
            }
            let eff_bottom = *bottom_z_mm + *axial_stock_to_leave_mm;
            if !bottom_z_mm.is_finite() || eff_bottom >= op.heights.top_z_mm {
                return Err(bad(
                    "bottom_z_mm + axial_stock_to_leave_mm must be below top_z_mm".into(),
                ));
            }
            let eff_min_x = min_xy_mm[0] + *radial_stock_to_leave_mm + r_outer;
            let eff_max_x = max_xy_mm[0] - *radial_stock_to_leave_mm - r_outer;
            let eff_min_y = min_xy_mm[1] + *radial_stock_to_leave_mm + r_outer;
            let eff_max_y = max_xy_mm[1] - *radial_stock_to_leave_mm - r_outer;
            if eff_min_x > eff_max_x || eff_min_y > eff_max_y {
                return Err(bad(
                    "tool outer diameter plus radial_stock_to_leave_mm exceeds pocket width or length"
                        .into(),
                ));
            }
            if !positive_finite(*max_stepdown_mm) || *max_stepdown_mm > cutting_len {
                return Err(bad(
                    "max_stepdown_mm must be positive and <= tool cutting_length_mm".into(),
                ));
            }
            if !positive_finite(*stepover_mm) || *stepover_mm >= diam {
                return Err(bad(
                    "pocket stepover_mm must be positive and strictly less than tool nominal_diameter_mm"
                        .into(),
                ));
            }
            ring_stepover("pocket", *stepover_mm)?;
        }
        Strategy3Axis::ContourRect {
            boss_min_xy_mm,
            boss_max_xy_mm,
            bottom_z_mm,
            max_stepdown_mm,
            radial_offset_passes,
            stepover_mm,
            radial_stock_to_leave_mm,
            axial_stock_to_leave_mm,
            ..
        } => {
            if tool.tip_radius_mm <= 0.0 {
                return Err(bad(
                    "rectangular contouring requires a flat-bottom cutter with positive tip radius"
                        .into(),
                ));
            }
            if !boss_min_xy_mm
                .iter()
                .chain(boss_max_xy_mm)
                .all(|v| v.is_finite())
                || boss_min_xy_mm[0] >= boss_max_xy_mm[0]
                || boss_min_xy_mm[1] >= boss_max_xy_mm[1]
            {
                return Err(bad(
                    "boss_min_xy_mm must be strictly less than boss_max_xy_mm".into(),
                ));
            }
            if *radial_offset_passes == 0 || *radial_offset_passes > 1024 {
                return Err(bad("radial_offset_passes must be between 1 and 1024".into()));
            }
            if !non_negative_finite(*radial_stock_to_leave_mm)
                || !non_negative_finite(*axial_stock_to_leave_mm)
            {
                return Err(bad("stock_to_leave values must be finite and >= 0".into()));
            }
            let eff_bottom = *bottom_z_mm + *axial_stock_to_leave_mm;
            if !bottom_z_mm.is_finite() || eff_bottom >= op.heights.top_z_mm {
                return Err(bad(
                    "bottom_z_mm + axial_stock_to_leave_mm must be below top_z_mm".into(),
                ));
            }
            if !positive_finite(*max_stepdown_mm) || *max_stepdown_mm > cutting_len {
                return Err(bad(
                    "max_stepdown_mm must be positive and <= tool cutting_length_mm".into(),
                ));
            }
            if !positive_finite(*stepover_mm) || *stepover_mm >= diam {
                return Err(bad(
                    "contour stepover_mm must be positive and strictly less than tool nominal_diameter_mm"
                        .into(),
                ));
            }
            // One pass has no second ring to leave a pin against.
            if *radial_offset_passes > 1 {
                ring_stepover("contour", *stepover_mm)?;
            }
        }
        Strategy3Axis::Drill {
            holes_xy_mm,
            bottom_z_mm,
            peck_depth_mm,
            retract,
        } => {
            if holes_xy_mm.is_empty() {
                return Err(bad(
                    "drill operation requires at least one hole coordinate".into()
                ));
            }
            if holes_xy_mm
                .iter()
                .any(|xy| !xy[0].is_finite() || !xy[1].is_finite())
            {
                return Err(bad("drill hole coordinates must be finite".into()));
            }
            if !bottom_z_mm.is_finite() || *bottom_z_mm >= op.heights.top_z_mm {
                return Err(bad("bottom_z_mm must be finite and below top_z_mm".into()));
            }
            let total_depth = op.heights.top_z_mm - *bottom_z_mm;
            if total_depth > cutting_len {
                return Err(bad(format!(
                    "drill depth ({total_depth} mm) exceeds declared tool cutting_length_mm ({cutting_len} mm)"
                )));
            }
            if let Some(peck) = peck_depth_mm {
                if !positive_finite(*peck) {
                    return Err(bad("peck_depth_mm must be positive and finite".into()));
                }
            }
            match retract {
                DrillRetract::Rapid => {
                    if !tool.constant_radius_zero_tol {
                        return Err(bad(
                            "rapid hole retract requires a constant-radius cutter with [0, 0] radial tolerance; declare feed retract instead"
                                .into(),
                        ));
                    }
                }
                DrillRetract::Feed { feed_mm_min } => {
                    if !positive_finite(*feed_mm_min) {
                        return Err(bad(
                            "drill retract feed_mm_min must be positive and finite".into()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub struct VerificationGrids {
    pub blank: Stock,
    /// Minimum-material keep-out region (`target.inner`): any tool contact or missing cell is a gouge.
    pub protected_target: Stock,
    /// Maximum-material finished envelope (`target.outer`): any remaining stock outside this envelope is leftover material.
    pub outer_envelope_target: Stock,
}

pub(crate) fn validate_verification_grids(
    stock_decl: &StockDeclaration,
    target_decl: &TargetDeclaration,
) -> Result<(), CompileError> {
    match (&stock_decl.shape, stock_decl.refinement) {
        (StockBlankShape::Box { inner, outer }, Some(refinement)) => {
            Stock::validate_box_with_refined_target(
                *inner,
                *outer,
                stock_decl.divisions,
                target_decl.inner,
                target_decl.outer,
                TargetRefinement {
                    band_mm: refinement.band_mm,
                    max_cell_mm: refinement.max_cell_mm,
                },
            )?;
        }
        (StockBlankShape::Box { inner, outer }, None) => {
            Stock::validate_box_with_bounds(
                *inner,
                *outer,
                stock_decl.divisions,
                target_decl.inner,
                target_decl.outer,
            )?;
        }
        (
            StockBlankShape::RoundBar {
                origin_mm,
                axis,
                inner,
                outer,
            },
            None,
        ) => {
            Stock::validate_round_bar(
                *origin_mm,
                *axis,
                *inner,
                *outer,
                stock_decl.divisions,
                target_decl.inner,
                target_decl.outer,
            )?;
        }
        (StockBlankShape::RoundBar { .. }, Some(_)) => {
            return Err(CompileError::RoundBarRefinementUnsupported);
        }
    }
    Ok(())
}

pub(crate) fn build_verification_grids(
    stock_decl: &StockDeclaration,
    target_decl: &TargetDeclaration,
) -> Result<VerificationGrids, CompileError> {
    let blank = match (&stock_decl.shape, stock_decl.refinement) {
        (StockBlankShape::Box { inner, outer }, Some(refinement)) => {
            Stock::refined_blank_for_target(
                *inner,
                *outer,
                stock_decl.divisions,
                target_decl.inner,
                target_decl.outer,
                TargetRefinement {
                    band_mm: refinement.band_mm,
                    max_cell_mm: refinement.max_cell_mm,
                },
            )?
        }
        (StockBlankShape::Box { inner, outer }, None) => {
            let stock = Stock::box_with_bounds(*inner, *outer, stock_decl.divisions)?;
            stock.validate_box_on_grid(target_decl.inner, target_decl.outer)?;
            stock
        }
        (
            StockBlankShape::RoundBar {
                origin_mm,
                axis,
                inner,
                outer,
            },
            None,
        ) => {
            let stock = Stock::round_bar(*origin_mm, *axis, *inner, *outer, stock_decl.divisions)?;
            stock.validate_box_on_grid(target_decl.inner, target_decl.outer)?;
            stock
        }
        (StockBlankShape::RoundBar { .. }, Some(_)) => {
            return Err(CompileError::RoundBarRefinementUnsupported);
        }
    };
    let protected_target = blank.box_on_grid(target_decl.inner, target_decl.inner)?;
    let outer_envelope_target = blank.box_on_grid(target_decl.outer, target_decl.outer)?;
    Ok(VerificationGrids {
        blank,
        protected_target,
        outer_envelope_target,
    })
}

impl CompiledManifest {
    pub fn manifest(&self) -> &JobManifest {
        &self.manifest
    }

    pub fn canonical_bytes(&self) -> &[u8] {
        &self.canonical_bytes
    }

    pub fn digest(&self) -> &Digest {
        &self.manifest_digest
    }

    pub fn machine_profile_digest(&self) -> &Digest {
        &self.machine_profile_digest
    }

    pub fn tools_digest(&self) -> &Digest {
        &self.tools_digest
    }

    pub fn stock_digest(&self) -> &Digest {
        &self.stock_digest
    }

    pub fn fixtures_digest(&self) -> &Digest {
        &self.fixtures_digest
    }

    /// The place of the linear axis named Z, the one `G53 G00 Z` moves.
    pub fn safe_retract_z_index(&self) -> usize {
        self.safe_retract_z_index
    }

    /// The dialect's safe retract height, a machine Z position, as compile
    /// checked it.
    pub fn safe_retract_machine_z_mm(&self) -> f64 {
        self.safe_retract_machine_z_mm
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    pub fn tool_by_id(&self, record_id: &str) -> Option<&CompiledTool> {
        self.tools_by_id.get(record_id)
    }

    pub fn tool_by_number(&self, tool_number: u32) -> Option<&CompiledTool> {
        let id = self.tools_by_number.get(&tool_number)?;
        self.tools_by_id.get(id)
    }

    pub fn build_verification_grids(&self) -> Result<VerificationGrids, CompileError> {
        build_verification_grids(&self.manifest.stock, &self.manifest.target)
    }

    pub fn effective_rotary_workpieces(&self) -> Vec<Option<Workpiece>> {
        let count = self.manifest.machine_profile.rotary.len();
        (0..count)
            .map(|i| {
                self.manifest
                    .rotary_workpieces
                    .get(i)
                    .and_then(|w| *w)
                    .map(WorkpieceDeclaration::to_kinematics)
            })
            .collect()
    }

    /// Re-computes canonical bytes and verifies that the compiled digest matches.
    pub fn verify_integrity(&self) -> bool {
        canonical::to_bytes(&self.manifest).is_ok_and(|bytes| {
            bytes == self.canonical_bytes && Digest::of(&bytes) == self.manifest_digest
        })
    }
}
