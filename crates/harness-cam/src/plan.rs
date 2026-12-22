//! Stage 3: Deterministic 3-axis operation planners built on the 5-axis kinematic solver.
//!
//! Supported strategies:
//! - [`Strategy3Axis::Face`]: multi-depth bidirectional zig-zag facing with air overhang
//! - [`Strategy3Axis::PocketRect`]: multi-depth center-outward offset-ring pocket clearing
//! - [`Strategy3Axis::ContourRect`]: multi-depth outside-inward rectangular boss contouring
//! - [`Strategy3Axis::Drill`]: single-pass and peck drilling with explicit rapid or feed retract
//!
//! Rapid moves are strictly separated into vertical Z rapids and safe-plane XY
//! rapids (`Z >= clearance_z_mm`) so dog-leg rapid interpolation on a real
//! controller stays inside the clearance plane and axial retracts out of cuts
//! stay collinear with the tool axis. A milling cutter leaves a finished level
//! at feed: off the wall it has just cut, then up to the retract plane
//! ([`push_lift`]).

use harness_core::canonical;
use harness_core::ids::Digest;
use harness_cutting::{
    peak_edge_forces_n, side_power_kw, tip_deflection_with_shear_mm, tooth_passing_frequency_hz,
    torque_at_power_n_m, AxialCut, CutMetrics, CuttingError, MillingCut, PeakCuttingForces,
};
use harness_kinematics::{
    stock::Stock,
    verify::{MotionMode, MoveKind},
    JointPose, ToolPose, Vec3,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cutter_edge::{under_the_end, up_the_side};
use crate::engagement::{DownCut, MetalLeft, MetalMet};
use crate::manifest::{
    CompiledManifest, CompiledTool, DrillRetract, MaterialCuttingDeclaration, MillingDirection,
    OperationDeclaration, StockBlankShape, Strategy3Axis,
};
use crate::motion::{compute_move_duration_s, joints_differ, solve_part_pose, MotionSolveError};

#[derive(Debug, Error)]
pub enum PlanError {
    #[error("operation {op_id:?} references missing compiled tool {tool_id:?}")]
    MissingTool { op_id: String, tool_id: String },
    #[error("operation {op_id:?} kinematic failure: {source}")]
    Motion {
        op_id: String,
        source: MotionSolveError,
    },
    #[error("operation {op_id:?} cutting physics error: {source}")]
    CuttingPhysics { op_id: String, source: CuttingError },
    #[error(
        "operation {op_id:?} goes straight down through {depth_mm} mm of metal at move \
         {move_index}, and tool {tool_id:?} is not declared to cut at its centre. An end mill \
         whose edges stop short of its centre rubs there and breaks. If the maker says it can be \
         plunged, declare centre_cutting on its cutter, or for this job where the cutter's record \
         does not say. Otherwise use a tool that can, or first drill a hole at least half as wide \
         as the cutter where it goes down"
    )]
    NotCentreCutting {
        op_id: String,
        tool_id: String,
        move_index: usize,
        depth_mm: String,
    },
    #[error("operation {op_id:?} generated zero moves")]
    EmptyOperation { op_id: String },
    #[error(
        "operation {op_id:?} ends at the home position, where tool {tool_number} puts machine Z \
         at {home_machine_z_mm} mm; the safe retract height, machine Z {safe_machine_z_mm} mm, is \
         not above it, so G53 G00 Z would not lift the tool. Lower the home position or raise the \
         safe retract height"
    )]
    RetractNotAboveHome {
        op_id: String,
        tool_number: u32,
        home_machine_z_mm: f64,
        safe_machine_z_mm: f64,
    },
    #[error("canonical digest failure: {0}")]
    Canonical(String),
}

/// Serializable move kind (`G00` rapid traverse vs `G01` feed cut).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlannedMoveKind {
    RapidTraverse,
    FeedCut,
}

impl PlannedMoveKind {
    pub fn kinematics_kind(self) -> MoveKind {
        match self {
            Self::RapidTraverse => MoveKind::Traverse,
            Self::FeedCut => MoveKind::Cut,
        }
    }

    pub fn kinematics_mode(self) -> MotionMode {
        match self {
            Self::RapidTraverse => MotionMode::Rapid,
            Self::FeedCut => MotionMode::Feed,
        }
    }
}

/// One planned, kinematically solved joint-linear move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedMove {
    pub index: usize,
    pub kind: PlannedMoveKind,
    pub start_part_tip_mm: Vec3,
    pub end_part_tip_mm: Vec3,
    pub tool_axis_part: Vec3,
    pub start_joints: JointPose,
    pub end_joints: JointPose,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_mm_min: Option<f64>,
    pub duration_s: f64,
    pub near_pole: bool,
    pub singular: bool,
    /// The retract to the dialect's safe machine Z that ends an operation
    /// before a tool change or the program end: only the Z axis moves, and
    /// the post writes it as `G53 G00 Z`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub machine_retract: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The cut a power, torque or deflection figure is for.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorstCut {
    /// Sideways through metal this wide and this deep.
    Side {
        radial_mm: f64,
        axial_mm: f64,
        move_index: usize,
    },
    /// Straight down into metal, over this share of the cutter's end.
    Down {
        share: f64,
        feed_mm_min: f64,
        move_index: usize,
    },
}

impl std::fmt::Display for WorstCut {
    /// The cut in words, with where its size comes from.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let num = crate::sheet::num;
        match *self {
            Self::Side {
                radial_mm,
                axial_mm,
                move_index,
            } => write!(
                f,
                "move {move_index} cuts metal {} mm wide and {} mm deep",
                num(radial_mm),
                num(axial_mm)
            )?,
            Self::Down {
                share,
                feed_mm_min,
                move_index,
            } => write!(
                f,
                "move {move_index} goes straight down into metal under {}% of the cutter at {} \
                 mm/min",
                num(100.0 * share),
                num(feed_mm_min)
            )?,
        }
        f.write_str(", worked out from the toolpath over the declared stock")
    }
}

/// Cutting physics summary for one planned operation, derived from
/// `harness-cutting`. The widths and depths are those of the metal the
/// planned moves meet (`engagement.rs`), not the declared stepover.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationCuttingSummary {
    pub axial_passes: u32,
    pub actual_stepdown_mm: f64,
    /// The widest sideways cut any move makes. None when no move cuts
    /// sideways through metal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_radial_engagement_mm: Option<f64>,
    /// The deepest sideways cut any move makes. None on a plan stored before
    /// it was worked out, whose figures rest on the declared stepover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_axial_engagement_mm: Option<f64>,
    pub tooth_passing_frequency_hz: f64,
    /// Of the sideways cut that takes the most power.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<CutMetrics>,
    /// The most power any cut takes, and the torque that goes with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutting_power_kw: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spindle_torque_nm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_cut: Option<WorstCut>,
    /// Of the sideways cut that loads the tool the most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_forces: Option<PeakCuttingForces>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_deflection_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_cut: Option<WorstCut>,
    /// The tool's sections do not say which end they start from, so the
    /// deflection is that of the worse order.
    #[serde(default, skip_serializing_if = "is_false")]
    pub worse_section_order: bool,
}

/// Planned toolpath and cutting summary for one operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedOperation {
    pub operation_id: String,
    pub tool_record_id: String,
    pub tool_number: u32,
    pub spindle_rpm: f64,
    pub max_feed_mm_min: f64,
    pub max_plunge_feed_mm_min: f64,
    pub home_joints: JointPose,
    pub cutting_summary: OperationCuttingSummary,
    pub moves: Vec<PlannedMove>,
}

/// Complete planned job across all operations, identified by its canonical SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedJob {
    pub manifest_digest: Digest,
    pub plan_digest: Digest,
    pub estimated_cycle_time_s: f64,
    pub operations: Vec<PlannedOperation>,
}

#[derive(Serialize)]
struct PlanHashPayload<'a> {
    manifest_digest: &'a Digest,
    operations: &'a [PlannedOperation],
}

#[derive(Clone, Copy)]
struct Waypoint {
    kind: PlannedMoveKind,
    tip_mm: Vec3,
    feed_mm_min: Option<f64>,
}

/// The moves of one operation, before the metal they meet is known.
struct OperationPath {
    home_joints: JointPose,
    axial_passes: u32,
    actual_stepdown_mm: f64,
    moves: Vec<PlannedMove>,
}

/// Every move of a job, planned and solved, with nothing worked out yet about
/// the metal they meet. That takes far longer than the moves when the passes
/// lie close together, so a caller can ask first how long.
pub struct Toolpaths<'c> {
    compiled: &'c CompiledManifest,
    /// One for each declared operation, in order.
    paths: Vec<OperationPath>,
}

fn tool_of<'c>(
    compiled: &'c CompiledManifest,
    op: &OperationDeclaration,
) -> Result<&'c CompiledTool, PlanError> {
    compiled
        .tool_by_id(&op.tool_record_id)
        .ok_or_else(|| PlanError::MissingTool {
            op_id: op.id.clone(),
            tool_id: op.tool_record_id.clone(),
        })
}

/// Plans the moves of all declared 3-axis operations in `compiled`, solving
/// every waypoint through `harness-kinematics`.
pub fn plan_toolpaths(compiled: &CompiledManifest) -> Result<Toolpaths<'_>, PlanError> {
    let operations = &compiled.manifest().operations;
    let mut paths = Vec::with_capacity(operations.len());
    for (at, op) in operations.iter().enumerate() {
        let tool = tool_of(compiled, op)?;
        // The spindle is retracted before every tool change and before the
        // program end, so after the last operation of each tool.
        let next_tool = operations
            .get(at + 1)
            .and_then(|next| compiled.tool_by_id(&next.tool_record_id))
            .map(|next| next.declaration.tool_number);
        let retract = next_tool != Some(tool.declaration.tool_number);
        paths.push(plan_moves(compiled, op, tool, retract)?);
    }
    Ok(Toolpaths { compiled, paths })
}

impl Toolpaths<'_> {
    pub fn move_count(&self) -> usize {
        self.paths.iter().map(|path| path.moves.len()).sum()
    }

    /// The declared stock, with nothing cut from it yet.
    fn uncut(&self) -> MetalLeft {
        let manifest = self.compiled.manifest();
        let narrowest_mm = manifest
            .tools
            .iter()
            .map(|tool| tool.nominal_diameter_mm)
            .fold(f64::INFINITY, f64::min);
        MetalLeft::new(
            &manifest.stock.shape,
            narrowest_mm,
            manifest.dialect.linear_decimals,
        )
    }

    /// How much work [`Self::into_plan`] will be, about, in the unit of the
    /// hub's work cap (`WorkEstimate::metal`).
    pub fn metal_work(&self) -> Result<u64, PlanError> {
        let mut metal = self.uncut();
        let mut work = 0;
        for (op, path) in self.compiled.manifest().operations.iter().zip(&self.paths) {
            work += metal.work(&path.moves, tool_of(self.compiled, op)?);
        }
        Ok(work)
    }

    /// Follows the moves over the declared stock and computes the
    /// `harness-cutting` physics of each operation from the metal they meet.
    pub fn into_plan(self) -> Result<PlannedJob, PlanError> {
        let mut metal = self.uncut();
        let compiled = self.compiled;
        let mut operations = Vec::with_capacity(self.paths.len());
        for (op, path) in compiled.manifest().operations.iter().zip(self.paths) {
            operations.push(judge_operation(compiled, op, path, &mut metal)?);
        }
        let payload = PlanHashPayload {
            manifest_digest: compiled.digest(),
            operations: &operations,
        };
        let plan_digest =
            canonical::digest(&payload).map_err(|e| PlanError::Canonical(e.to_string()))?;
        Ok(PlannedJob {
            manifest_digest: compiled.digest().clone(),
            plan_digest,
            estimated_cycle_time_s: operations
                .iter()
                .flat_map(|op| &op.moves)
                .fold(0.0, |total, mv| total + mv.duration_s),
            operations,
        })
    }
}

/// Plans all declared 3-axis operations in `compiled`: their moves, and the
/// cutting physics of the metal they meet.
pub fn plan_job(compiled: &CompiledManifest) -> Result<PlannedJob, PlanError> {
    plan_toolpaths(compiled)?.into_plan()
}

/// The count [`equal_z_levels`] and the pass counts below would give, as a
/// float, so a tiny step gives a huge number instead of a saturated cast.
fn steps(span_mm: f64, step_mm: f64) -> f64 {
    ((span_mm / step_mm) - 1e-12).ceil().max(1.0)
}

/// An upper bound on the moves [`plan_job`] would plan, worked out from the
/// declarations alone: no waypoint is built and nothing is solved. Every
/// planned move comes from one waypoint, so the bound counts waypoints. It
/// lets a caller refuse a job too large to plan before planning it.
pub fn move_bound(compiled: &CompiledManifest) -> f64 {
    compiled
        .manifest()
        .operations
        .iter()
        .map(|op| {
            let top = op.heights.top_z_mm;
            let per_op = match &op.strategy {
                Strategy3Axis::Face {
                    min_xy_mm,
                    max_xy_mm,
                    bottom_z_mm,
                    max_stepdown_mm,
                    stepover_mm,
                    ..
                } => {
                    let levels = steps(top - bottom_z_mm, *max_stepdown_mm);
                    let intervals = steps(max_xy_mm[1] - min_xy_mm[1], *stepover_mm);
                    // Per level: two rapids in, the retract, the plunge, two
                    // moves per pass, and at most three out (`push_lift`).
                    levels * (2.0 * (intervals + 1.0) + 7.0)
                }
                Strategy3Axis::PocketRect {
                    min_xy_mm,
                    max_xy_mm,
                    bottom_z_mm,
                    max_stepdown_mm,
                    stepover_mm,
                    axial_stock_to_leave_mm,
                    ..
                } => {
                    let levels = steps(
                        top - (bottom_z_mm + axial_stock_to_leave_mm),
                        *max_stepdown_mm,
                    );
                    // The rings' half-width is at most half the pocket's span.
                    let half = 0.5 * (max_xy_mm[0] - min_xy_mm[0]).max(max_xy_mm[1] - min_xy_mm[1]);
                    let rings = steps(half.max(0.0), *stepover_mm);
                    // Five moves per ring, the spine, four in and three out.
                    levels * (5.0 * rings + 8.0)
                }
                Strategy3Axis::ContourRect {
                    bottom_z_mm,
                    max_stepdown_mm,
                    radial_offset_passes,
                    axial_stock_to_leave_mm,
                    ..
                } => {
                    let levels = steps(
                        top - (bottom_z_mm + axial_stock_to_leave_mm),
                        *max_stepdown_mm,
                    );
                    levels * f64::from(*radial_offset_passes) * 11.0
                }
                Strategy3Axis::Drill {
                    holes_xy_mm,
                    bottom_z_mm,
                    peck_depth_mm,
                    ..
                } => {
                    let pecks = peck_depth_mm.map_or(1.0, |peck| steps(top - bottom_z_mm, peck));
                    holes_xy_mm.len() as f64 * (2.0 * pecks + 4.0)
                }
            };
            // The return to home and the retract to the safe machine Z.
            per_op + 3.0
        })
        .sum()
}

fn equal_z_levels(top_z_mm: f64, bottom_z_mm: f64, max_stepdown_mm: f64) -> (Vec<f64>, f64) {
    let depth = top_z_mm - bottom_z_mm;
    let count = ((depth / max_stepdown_mm) - 1e-12).ceil().max(1.0) as u32;
    let step = depth / f64::from(count);
    let levels = (1..=count)
        .map(|k| {
            if k == count {
                bottom_z_mm
            } else {
                top_z_mm - step * f64::from(k)
            }
        })
        .collect();
    (levels, step)
}

/// The power a move straight down takes. The metal under the cutter is taken
/// to lie where its edge needs the most power, since `down` says how much of
/// the end it is under and not which part.
fn down_power_kw(
    op: &OperationDeclaration,
    tool: &CompiledTool,
    material: &MaterialCuttingDeclaration,
    down: &DownCut,
) -> Result<f64, CuttingError> {
    let mut rings = under_the_end(tool, down.depth_mm)
        .into_iter()
        .map(|(share, lip_angle_deg)| {
            let whole_end_kw = AxialCut {
                tool_diameter_mm: tool.declaration.nominal_diameter_mm,
                flutes: tool.declaration.flutes,
                spindle_rpm: op.cutting.spindle_rpm,
                feed_mm_min: down.feed_mm_min,
                lip_angle_deg,
            }
            .power_kw(
                material.kc1_1_n_mm2,
                material.kienzle_mc,
                material.edge_force_n_per_mm.unwrap_or(0.0),
            )?;
            Ok((share, whole_end_kw))
        })
        .collect::<Result<Vec<_>, CuttingError>>()?;
    rings.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (mut left, mut power_kw) = (down.share, 0.0);
    for (share, whole_end_kw) in rings {
        let met = share.min(left);
        power_kw += met * whole_end_kw;
        left -= met;
    }
    Ok(power_kw)
}

fn compute_cutting_summary(
    op: &OperationDeclaration,
    tool: &CompiledTool,
    material: Option<&MaterialCuttingDeclaration>,
    axial_passes: u32,
    actual_stepdown_mm: f64,
    met: &MetalMet,
) -> Result<OperationCuttingSummary, PlanError> {
    let map_cut = |source: CuttingError| PlanError::CuttingPhysics {
        op_id: op.id.clone(),
        source,
    };
    let diameter_mm = tool.declaration.nominal_diameter_mm;
    let flutes = tool.declaration.flutes;
    let spindle_rpm = op.cutting.spindle_rpm;
    let mut summary = OperationCuttingSummary {
        axial_passes,
        actual_stepdown_mm,
        max_radial_engagement_mm: met.widest_mm(),
        max_axial_engagement_mm: met.deepest_mm(),
        tooth_passing_frequency_hz: tooth_passing_frequency_hz(flutes, spindle_rpm)
            .map_err(map_cut)?,
        metrics: None,
        cutting_power_kw: None,
        spindle_torque_nm: None,
        power_cut: None,
        peak_forces: None,
        tip_deflection_mm: None,
        force_cut: None,
        worse_section_order: false,
    };
    let mut most_removed = 0.0_f64;
    for side in &met.side {
        let cut = MillingCut {
            tool_diameter_mm: diameter_mm,
            flutes,
            spindle_rpm,
            feed_mm_min: op.cutting.feed_mm_min,
            radial_engagement_mm: side.radial_mm,
            axial_depth_mm: side.axial_mm,
        };
        let here = WorstCut::Side {
            radial_mm: side.radial_mm,
            axial_mm: side.axial_mm,
            move_index: side.move_index,
        };
        let metrics = cut.metrics().map_err(map_cut)?;
        let Some(mat) = material else {
            // With no material data the largest removal rate stands for it.
            if metrics.material_removal_rate_cm3_min > most_removed {
                most_removed = metrics.material_removal_rate_cm3_min;
                summary.metrics = Some(metrics);
            }
            continue;
        };
        // Every length of the cutter's edge at its own radius and chip, and the
        // edge force, when the material declares one, beside the chip force.
        let edges = up_the_side(tool, side.axial_mm);
        let edge_force = mat.edge_force_n_per_mm;
        let power_kw = side_power_kw(
            &cut,
            &edges,
            mat.kc1_1_n_mm2,
            mat.kienzle_mc,
            edge_force.unwrap_or(0.0),
        )
        .map_err(map_cut)?;
        // Metal low beside a corner radius need not touch the cutter at all.
        if power_kw <= 0.0 {
            continue;
        }
        if summary.cutting_power_kw.is_none_or(|most| power_kw > most) {
            summary.metrics = Some(metrics);
            summary.cutting_power_kw = Some(power_kw);
            summary.power_cut = Some(here);
        }
        let peak = peak_edge_forces_n(
            &cut,
            &edges,
            mat.kc1_1_n_mm2,
            mat.kienzle_mc,
            mat.radial_to_tangential_ratio,
            edge_force,
        )
        .map_err(map_cut)?;
        if summary
            .peak_forces
            .is_none_or(|most| peak.resultant_n > most.resultant_n)
        {
            summary.peak_forces = Some(peak);
            summary.force_cut = Some(here);
        }
    }
    if let Some(mat) = material {
        for down in &met.down {
            let power_kw = down_power_kw(op, tool, mat, down).map_err(map_cut)?;
            if summary.cutting_power_kw.is_none_or(|most| power_kw > most) {
                summary.cutting_power_kw = Some(power_kw);
                summary.power_cut = Some(WorstCut::Down {
                    share: down.share,
                    feed_mm_min: down.feed_mm_min,
                    move_index: down.move_index,
                });
            }
        }
    }
    // One spindle speed for the whole operation, so the most power is also
    // the most torque.
    summary.spindle_torque_nm = summary
        .cutting_power_kw
        .map(|power_kw| torque_at_power_n_m(power_kw, spindle_rpm))
        .transpose()
        .map_err(map_cut)?;
    if let (Some(peak), false) = (
        summary.peak_forces,
        tool.declaration.structural_sections.is_empty(),
    ) {
        let mut sections = tool.declaration.structural_sections.clone();
        let mut deflection_mm =
            tip_deflection_with_shear_mm(peak.resultant_n, &sections).map_err(map_cut)?;
        if tool.declaration.sections_order_unsaid() {
            sections.reverse();
            deflection_mm = deflection_mm
                .max(tip_deflection_with_shear_mm(peak.resultant_n, &sections).map_err(map_cut)?);
            summary.worse_section_order = true;
        }
        summary.tip_deflection_mm = Some(deflection_mm);
    }
    Ok(summary)
}

/// The gap a lead-off opens between the cutter and the wall it has just cut,
/// beyond what the cutter's radial tolerance could take up.
const LEAD_OFF_CLEARANCE_MM: f64 = 0.2;

/// How far, in X and in Y, a cutter can lead diagonally into the corner of two
/// slots it has just cut at right angles. A disc of radius `r` stays inside the
/// two slots up to `r * (1 - 1 / sqrt(2))`, whatever they leave standing beyond
/// the corner. Half of that also keeps a gap to what stands there. The least
/// radius of the cutting length is used, so it holds at every height.
fn corner_room_mm(tool: &CompiledTool) -> f64 {
    let [inward_mm, _] = tool.declaration.cutter_radial_tolerance_mm;
    let least_radius_mm = tool.assembly.segments()[0]
        .profile
        .iter()
        .filter(|point| point.z_mm <= tool.assembly.cutting_length_mm())
        .fold(tool.tip_radius_mm, |least, point| {
            least.min(point.radius_mm)
        });
    let in_both_slots = 1.0 - std::f64::consts::FRAC_1_SQRT_2;
    (0.5 * in_both_slots * (least_radius_mm - inward_mm)).max(0.0)
}

/// Whether the cutter, at its largest radius, stands outside the blank's outer
/// box in X or Y by at least `gap_mm`, so that nothing beside or below it can
/// be stock.
fn clear_of_blank(
    compiled: &CompiledManifest,
    tool: &CompiledTool,
    tip: Vec3,
    gap_mm: f64,
) -> bool {
    let outer = match &compiled.manifest().stock.shape {
        StockBlankShape::Box { outer, .. } => *outer,
        StockBlankShape::RoundBar {
            origin_mm,
            axis,
            outer,
            ..
        } => match Stock::round_bar_envelope(*origin_mm, *axis, *outer) {
            Ok(outer) => outer,
            Err(_) => return false,
        },
    };
    let [_, outward_mm] = tool.declaration.cutter_radial_tolerance_mm;
    let reach = tool.max_cutter_radius_mm + outward_mm + gap_mm;
    let [min, max] = outer;
    tip.0 + reach <= min.0
        || tip.0 - reach >= max.0
        || tip.1 + reach <= min.1
        || tip.1 - reach >= max.1
}

/// Takes a milling cutter from the end of a level, at `end`, up to the
/// clearance plane.
///
/// The cutter still stands on the floor and against the wall it has just cut.
/// Its real radius is known only within its tolerance, so a rapid straight up
/// from there could rub, and verification refuses it. So the cutter leads off
/// at feed, then lifts at feed to the retract plane, above the top of the
/// operation, and only then goes up in a rapid.
///
/// `room_mm` is how far it may move in X and in Y, with the sign of the way to
/// go, inside what this level has already cleared. It leads by both radial
/// tolerances and [`LEAD_OFF_CLEARANCE_MM`] on each axis, or as far as the room
/// goes. Less than one posted unit is no move. With no room it lifts at feed
/// where it stands. A cutter already clear of the blank has nothing to leave
/// and goes up in one rapid.
fn push_lift(
    waypoints: &mut Vec<Waypoint>,
    compiled: &CompiledManifest,
    op: &OperationDeclaration,
    tool: &CompiledTool,
    end: Vec3,
    room_mm: [f64; 2],
) {
    let unit = 10_f64.powi(-i32::from(compiled.manifest().dialect.linear_decimals));
    let mut from = end;
    if !clear_of_blank(compiled, tool, end, unit) {
        let [inward_mm, outward_mm] = tool.declaration.cutter_radial_tolerance_mm;
        let lead_mm = inward_mm + outward_mm + LEAD_OFF_CLEARANCE_MM;
        let [dx, dy] = room_mm.map(|room| {
            let lead = room.clamp(-lead_mm, lead_mm);
            if lead.abs() < unit {
                0.0
            } else {
                lead
            }
        });
        from = Vec3(end.0 + dx, end.1 + dy, op.heights.retract_z_mm);
        for tip_mm in [Vec3(from.0, from.1, end.2), from] {
            waypoints.push(Waypoint {
                kind: PlannedMoveKind::FeedCut,
                tip_mm,
                feed_mm_min: Some(op.cutting.feed_mm_min),
            });
        }
    }
    waypoints.push(Waypoint {
        kind: PlannedMoveKind::RapidTraverse,
        tip_mm: Vec3(from.0, from.1, op.heights.clearance_z_mm),
        feed_mm_min: None,
    });
}

/// Whether the program writes two positions the same, at its decimals.
pub(crate) fn written_alike(a: Vec3, b: Vec3, decimals: u8) -> bool {
    let unit = 10_f64.powi(-i32::from(decimals));
    let written = |value: f64| {
        let value = if value.abs() < 0.5 * unit { 0.0 } else { value };
        format!("{value:.*}", usize::from(decimals))
    };
    [(a.0, b.0), (a.1, b.1), (a.2, b.2)]
        .into_iter()
        .all(|(a, b)| a == b || ((a - b).abs() <= unit && written(a) == written(b)))
}

fn plan_moves(
    compiled: &CompiledManifest,
    op: &OperationDeclaration,
    tool: &CompiledTool,
    retract: bool,
) -> Result<OperationPath, PlanError> {
    let manifest = compiled.manifest();
    let home = manifest.home_position_part_mm;
    let axis = manifest.tool_axis_part;

    let home_solved = solve_part_pose(
        compiled.machine(),
        &tool.assembly,
        &manifest.work_offset,
        ToolPose { tip_mm: home, axis },
        None,
    )
    .map_err(|source| PlanError::Motion {
        op_id: op.id.clone(),
        source,
    })?;

    let mut waypoints = Vec::new();
    let (axial_passes, actual_stepdown_mm) = match &op.strategy {
        Strategy3Axis::Face {
            min_xy_mm,
            max_xy_mm,
            bottom_z_mm,
            max_stepdown_mm,
            stepover_mm,
            overhang_mm,
        } => {
            let (z_levels, actual_ap) =
                equal_z_levels(op.heights.top_z_mm, *bottom_z_mm, *max_stepdown_mm);
            let span_y = max_xy_mm[1] - min_xy_mm[1];
            let y_intervals = ((span_y / *stepover_mm) - 1e-12).ceil().max(1.0) as u32;
            let actual_ae = span_y / f64::from(y_intervals);
            let x_lo = min_xy_mm[0] - *overhang_mm;
            let x_hi = max_xy_mm[0] + *overhang_mm;

            for (level_idx, &z_cut) in z_levels.iter().enumerate() {
                let first_y = min_xy_mm[1];
                if level_idx == 0 {
                    // Move XY at home.z first, then step down to clearance_z_mm.
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(x_lo, first_y, home.2),
                        feed_mm_min: None,
                    });
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(x_lo, first_y, op.heights.clearance_z_mm),
                        feed_mm_min: None,
                    });
                } else {
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(x_lo, first_y, op.heights.clearance_z_mm),
                        feed_mm_min: None,
                    });
                }
                waypoints.push(Waypoint {
                    kind: PlannedMoveKind::RapidTraverse,
                    tip_mm: Vec3(x_lo, first_y, op.heights.retract_z_mm),
                    feed_mm_min: None,
                });
                waypoints.push(Waypoint {
                    kind: PlannedMoveKind::FeedCut,
                    tip_mm: Vec3(x_lo, first_y, z_cut),
                    feed_mm_min: Some(op.cutting.plunge_feed_mm_min),
                });

                for pass in 0..=y_intervals {
                    let y = if pass == y_intervals {
                        max_xy_mm[1]
                    } else {
                        min_xy_mm[1] + actual_ae * f64::from(pass)
                    };
                    if pass > 0 {
                        let cur_x = if !pass.is_multiple_of(2) { x_hi } else { x_lo };
                        waypoints.push(Waypoint {
                            kind: PlannedMoveKind::FeedCut,
                            tip_mm: Vec3(cur_x, y, z_cut),
                            feed_mm_min: Some(op.cutting.feed_mm_min),
                        });
                    }
                    let target_x = if pass.is_multiple_of(2) { x_hi } else { x_lo };
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::FeedCut,
                        tip_mm: Vec3(target_x, y, z_cut),
                        feed_mm_min: Some(op.cutting.feed_mm_min),
                    });
                }

                let end_x = if y_intervals.is_multiple_of(2) {
                    x_hi
                } else {
                    x_lo
                };
                // The floor has no wall to lead off, and beyond the area there
                // may be a clamp, so the cutter does not move sideways.
                let end = Vec3(end_x, max_xy_mm[1], z_cut);
                push_lift(&mut waypoints, compiled, op, tool, end, [0.0; 2]);
            }

            (z_levels.len() as u32, actual_ap)
        }
        Strategy3Axis::PocketRect {
            min_xy_mm,
            max_xy_mm,
            bottom_z_mm,
            max_stepdown_mm,
            stepover_mm,
            radial_stock_to_leave_mm,
            axial_stock_to_leave_mm,
            direction,
        } => {
            let eff_bottom = *bottom_z_mm + *axial_stock_to_leave_mm;
            let (z_levels, actual_ap) =
                equal_z_levels(op.heights.top_z_mm, eff_bottom, *max_stepdown_mm);
            let r_outer =
                tool.max_cutter_radius_mm + tool.declaration.cutter_radial_tolerance_mm[1];
            let eff_min_x = min_xy_mm[0] + *radial_stock_to_leave_mm + r_outer;
            let eff_max_x = max_xy_mm[0] - *radial_stock_to_leave_mm - r_outer;
            let eff_min_y = min_xy_mm[1] + *radial_stock_to_leave_mm + r_outer;
            let eff_max_y = max_xy_mm[1] - *radial_stock_to_leave_mm - r_outer;

            let cx = 0.5 * (eff_min_x + eff_max_x);
            let cy = 0.5 * (eff_min_y + eff_max_y);
            let rx = 0.5 * (eff_max_x - eff_min_x);
            let ry = 0.5 * (eff_max_y - eff_min_y);
            let r_max = rx.max(ry);
            let n_rings = if r_max <= 1e-12 {
                0u32
            } else {
                ((r_max / *stepover_mm) - 1e-12).ceil().max(1.0) as u32
            };
            let ring_step = if n_rings == 0 {
                0.0
            } else {
                r_max / f64::from(n_rings)
            };

            for (level_idx, &z_cut) in z_levels.iter().enumerate() {
                let inset0 = f64::from(n_rings) * ring_step;
                let hx0 = (rx - inset0).max(0.0);
                let hy0 = (ry - inset0).max(0.0);
                let start_x = cx - hx0;
                let start_y = cy - hy0;

                if level_idx == 0 {
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(start_x, start_y, home.2),
                        feed_mm_min: None,
                    });
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(start_x, start_y, op.heights.clearance_z_mm),
                        feed_mm_min: None,
                    });
                } else {
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(start_x, start_y, op.heights.clearance_z_mm),
                        feed_mm_min: None,
                    });
                }
                waypoints.push(Waypoint {
                    kind: PlannedMoveKind::RapidTraverse,
                    tip_mm: Vec3(start_x, start_y, op.heights.retract_z_mm),
                    feed_mm_min: None,
                });
                waypoints.push(Waypoint {
                    kind: PlannedMoveKind::FeedCut,
                    tip_mm: Vec3(start_x, start_y, z_cut),
                    feed_mm_min: Some(op.cutting.plunge_feed_mm_min),
                });

                // Initial central spine (if oblong)
                if hx0 > 1e-12 || hy0 > 1e-12 {
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::FeedCut,
                        tip_mm: Vec3(cx + hx0, cy + hy0, z_cut),
                        feed_mm_min: Some(op.cutting.feed_mm_min),
                    });
                }

                let mut last_xy = (cx + hx0, cy + hy0);
                for k in 1..=n_rings {
                    let inset = f64::from(n_rings - k) * ring_step;
                    let hx = (rx - inset).max(0.0);
                    let hy = (ry - inset).max(0.0);
                    let (x0, x1) = (cx - hx, cx + hx);
                    let (y0, y1) = (cy - hy, cy + hy);
                    // Internal pocket with right-hand M03 spindle:
                    // Climb = CCW, Conventional = CW.
                    let corners = match direction {
                        MillingDirection::Climb => {
                            [(x1, y0), (x1, y1), (x0, y1), (x0, y0), (x1, y0)]
                        }
                        MillingDirection::Conventional => {
                            [(x1, y0), (x0, y0), (x0, y1), (x1, y1), (x1, y0)]
                        }
                    };
                    for &(px, py) in &corners {
                        waypoints.push(Waypoint {
                            kind: PlannedMoveKind::FeedCut,
                            tip_mm: Vec3(px, py, z_cut),
                            feed_mm_min: Some(op.cutting.feed_mm_min),
                        });
                        last_xy = (px, py);
                    }
                }

                // Every ring ends at the corner of high X and low Y. The whole
                // level is cut, and the middle is farthest from every wall.
                let end = Vec3(last_xy.0, last_xy.1, z_cut);
                let to_middle = [cx - last_xy.0, cy - last_xy.1];
                push_lift(&mut waypoints, compiled, op, tool, end, to_middle);
            }

            (z_levels.len() as u32, actual_ap)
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
            direction,
        } => {
            let eff_bottom = *bottom_z_mm + *axial_stock_to_leave_mm;
            let (z_levels, actual_ap) =
                equal_z_levels(op.heights.top_z_mm, eff_bottom, *max_stepdown_mm);
            let r_outer =
                tool.max_cutter_radius_mm + tool.declaration.cutter_radial_tolerance_mm[1];
            let base_offset = r_outer + *radial_stock_to_leave_mm;

            for (level_idx, &z_cut) in z_levels.iter().enumerate() {
                for pass_idx in (0..*radial_offset_passes).rev() {
                    let offset = base_offset + f64::from(pass_idx) * (*stepover_mm);
                    let x0 = boss_min_xy_mm[0] - offset;
                    let x1 = boss_max_xy_mm[0] + offset;
                    let y0 = boss_min_xy_mm[1] - offset;
                    let y1 = boss_max_xy_mm[1] + offset;

                    let first_pass_of_level = pass_idx + 1 == *radial_offset_passes;
                    if first_pass_of_level {
                        if level_idx == 0 {
                            waypoints.push(Waypoint {
                                kind: PlannedMoveKind::RapidTraverse,
                                tip_mm: Vec3(x0, y0, home.2),
                                feed_mm_min: None,
                            });
                            waypoints.push(Waypoint {
                                kind: PlannedMoveKind::RapidTraverse,
                                tip_mm: Vec3(x0, y0, op.heights.clearance_z_mm),
                                feed_mm_min: None,
                            });
                        } else {
                            waypoints.push(Waypoint {
                                kind: PlannedMoveKind::RapidTraverse,
                                tip_mm: Vec3(x0, y0, op.heights.clearance_z_mm),
                                feed_mm_min: None,
                            });
                        }
                        waypoints.push(Waypoint {
                            kind: PlannedMoveKind::RapidTraverse,
                            tip_mm: Vec3(x0, y0, op.heights.retract_z_mm),
                            feed_mm_min: None,
                        });
                        waypoints.push(Waypoint {
                            kind: PlannedMoveKind::FeedCut,
                            tip_mm: Vec3(x0, y0, z_cut),
                            feed_mm_min: Some(op.cutting.plunge_feed_mm_min),
                        });
                    } else {
                        waypoints.push(Waypoint {
                            kind: PlannedMoveKind::FeedCut,
                            tip_mm: Vec3(x0, y0, z_cut),
                            feed_mm_min: Some(op.cutting.feed_mm_min),
                        });
                    }

                    // External boss with right-hand M03 spindle:
                    // Climb = CW, Conventional = CCW.
                    let loop_pts = match direction {
                        MillingDirection::Climb => [(x0, y1), (x1, y1), (x1, y0), (x0, y0)],
                        MillingDirection::Conventional => [(x1, y0), (x1, y1), (x0, y1), (x0, y0)],
                    };
                    for &(px, py) in &loop_pts {
                        waypoints.push(Waypoint {
                            kind: PlannedMoveKind::FeedCut,
                            tip_mm: Vec3(px, py, z_cut),
                            feed_mm_min: Some(op.cutting.feed_mm_min),
                        });
                    }

                    if pass_idx == 0 {
                        // At this corner the cutter meets the walls of its own
                        // slot, away from the boss, and leads towards the boss.
                        let room = corner_room_mm(tool);
                        push_lift(
                            &mut waypoints,
                            compiled,
                            op,
                            tool,
                            Vec3(x0, y0, z_cut),
                            [room, room],
                        );
                    }
                }
            }

            (z_levels.len() as u32, actual_ap)
        }
        Strategy3Axis::Drill {
            holes_xy_mm,
            bottom_z_mm,
            peck_depth_mm,
            retract,
        } => {
            let total_depth = op.heights.top_z_mm - *bottom_z_mm;
            let (z_pecks, actual_peck) = match peck_depth_mm {
                Some(peck) => equal_z_levels(op.heights.top_z_mm, *bottom_z_mm, *peck),
                None => (vec![*bottom_z_mm], total_depth),
            };

            for (hole_idx, &[hx, hy]) in holes_xy_mm.iter().enumerate() {
                if hole_idx == 0 {
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(hx, hy, home.2),
                        feed_mm_min: None,
                    });
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(hx, hy, op.heights.clearance_z_mm),
                        feed_mm_min: None,
                    });
                } else {
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::RapidTraverse,
                        tip_mm: Vec3(hx, hy, op.heights.clearance_z_mm),
                        feed_mm_min: None,
                    });
                }
                waypoints.push(Waypoint {
                    kind: PlannedMoveKind::RapidTraverse,
                    tip_mm: Vec3(hx, hy, op.heights.retract_z_mm),
                    feed_mm_min: None,
                });

                for &z_target in &z_pecks {
                    waypoints.push(Waypoint {
                        kind: PlannedMoveKind::FeedCut,
                        tip_mm: Vec3(hx, hy, z_target),
                        feed_mm_min: Some(op.cutting.plunge_feed_mm_min),
                    });
                    match retract {
                        DrillRetract::Rapid => {
                            waypoints.push(Waypoint {
                                kind: PlannedMoveKind::RapidTraverse,
                                tip_mm: Vec3(hx, hy, op.heights.retract_z_mm),
                                feed_mm_min: None,
                            });
                        }
                        DrillRetract::Feed { feed_mm_min } => {
                            waypoints.push(Waypoint {
                                kind: PlannedMoveKind::FeedCut,
                                tip_mm: Vec3(hx, hy, op.heights.retract_z_mm),
                                feed_mm_min: Some(*feed_mm_min),
                            });
                        }
                    }
                }

                waypoints.push(Waypoint {
                    kind: PlannedMoveKind::RapidTraverse,
                    tip_mm: Vec3(hx, hy, op.heights.clearance_z_mm),
                    feed_mm_min: None,
                });
            }

            (z_pecks.len() as u32, actual_peck)
        }
    };

    // Return vertically to home.z, then XY to home.(x, y) before any tool change or M30.
    if let Some(last) = waypoints.last().copied() {
        waypoints.push(Waypoint {
            kind: PlannedMoveKind::RapidTraverse,
            tip_mm: Vec3(last.tip_mm.0, last.tip_mm.1, home.2),
            feed_mm_min: None,
        });
    }
    waypoints.push(Waypoint {
        kind: PlannedMoveKind::RapidTraverse,
        tip_mm: home,
        feed_mm_min: None,
    });

    // Solve every waypoint sequentially and skip zero-displacement steps.
    let mut moves = Vec::new();
    let mut current_tip = home;
    let mut current_joints = home_solved.joints.clone();

    for wp in waypoints {
        // Nearer than the program can write is where the tool already is.
        if written_alike(current_tip, wp.tip_mm, manifest.dialect.linear_decimals) {
            continue;
        }
        let solved = solve_part_pose(
            compiled.machine(),
            &tool.assembly,
            &manifest.work_offset,
            ToolPose {
                tip_mm: wp.tip_mm,
                axis,
            },
            Some(&current_joints),
        )
        .map_err(|source| PlanError::Motion {
            op_id: op.id.clone(),
            source,
        })?;

        if !joints_differ(&current_joints, &solved.joints) {
            current_tip = wp.tip_mm;
            continue;
        }

        let duration_s = compute_move_duration_s(
            compiled.machine(),
            &tool.assembly,
            &manifest.work_offset,
            &current_joints,
            &solved.joints,
            wp.kind.kinematics_mode(),
            wp.feed_mm_min,
        )
        .map_err(|source| PlanError::Motion {
            op_id: op.id.clone(),
            source,
        })?;

        let index = moves.len();
        moves.push(PlannedMove {
            index,
            kind: wp.kind,
            start_part_tip_mm: current_tip,
            end_part_tip_mm: wp.tip_mm,
            tool_axis_part: axis,
            start_joints: current_joints,
            end_joints: solved.joints.clone(),
            feed_mm_min: wp.feed_mm_min,
            duration_s,
            near_pole: solved.near_pole,
            singular: solved.singular,
            machine_retract: false,
        });

        current_tip = wp.tip_mm;
        current_joints = solved.joints;
    }

    if retract {
        moves.push(plan_retract(
            compiled,
            op,
            tool,
            moves.len(),
            current_tip,
            &current_joints,
        )?);
    }

    if moves.is_empty() {
        return Err(PlanError::EmptyOperation {
            op_id: op.id.clone(),
        });
    }

    Ok(OperationPath {
        home_joints: home_solved.joints,
        axial_passes,
        actual_stepdown_mm,
        moves,
    })
}

/// Follows an operation's moves through the metal left by those before it.
fn judge_operation(
    compiled: &CompiledManifest,
    op: &OperationDeclaration,
    path: OperationPath,
    metal: &mut MetalLeft,
) -> Result<PlannedOperation, PlanError> {
    let tool = tool_of(compiled, op)?;
    let met = metal.follow(&path.moves, tool);
    if let Some(down) = met
        .down
        .iter()
        .find(|down| down.under_centre && !tool.cuts_at_centre())
    {
        return Err(PlanError::NotCentreCutting {
            op_id: op.id.clone(),
            tool_id: tool.declaration.record_id.clone(),
            move_index: down.move_index,
            depth_mm: crate::sheet::num(down.depth_mm),
        });
    }
    let summary = compute_cutting_summary(
        op,
        tool,
        compiled.manifest().material_cutting.as_ref(),
        path.axial_passes,
        path.actual_stepdown_mm,
        &met,
    )?;

    Ok(PlannedOperation {
        operation_id: op.id.clone(),
        tool_record_id: op.tool_record_id.clone(),
        tool_number: tool.declaration.tool_number,
        spindle_rpm: op.cutting.spindle_rpm,
        max_feed_mm_min: op.fastest_feed_mm_min(),
        max_plunge_feed_mm_min: op.cutting.plunge_feed_mm_min,
        home_joints: path.home_joints,
        cutting_summary: summary,
        moves: path.moves,
    })
}

/// The retract that ends an operation before a tool change or the program
/// end: from the home position straight up to the dialect's safe machine Z,
/// with every other axis held. Compile has checked that Z moves the tool
/// along +Z and that the height is inside its travel; this refuses a height
/// that does not lift the tool from home by at least one posted unit.
fn plan_retract(
    compiled: &CompiledManifest,
    op: &OperationDeclaration,
    tool: &CompiledTool,
    index: usize,
    start_tip: Vec3,
    start: &JointPose,
) -> Result<PlannedMove, PlanError> {
    let manifest = compiled.manifest();
    let motion = |source: MotionSolveError| PlanError::Motion {
        op_id: op.id.clone(),
        source,
    };
    let z_index = compiled.safe_retract_z_index();
    let safe_z = compiled.safe_retract_machine_z_mm();
    let home_z = start.linear_mm[z_index];
    let unit = 10_f64.powi(-i32::from(manifest.dialect.linear_decimals));
    if safe_z - home_z < unit {
        return Err(PlanError::RetractNotAboveHome {
            op_id: op.id.clone(),
            tool_number: tool.declaration.tool_number,
            home_machine_z_mm: home_z,
            safe_machine_z_mm: safe_z,
        });
    }
    let mut end = start.clone();
    end.linear_mm[z_index] = safe_z;
    let end_tip = compiled
        .machine()
        .forward(&end, &tool.assembly, &manifest.work_offset)
        .map_err(|source| motion(MotionSolveError::Kinematics(source)))?
        .tip_mm;
    let duration_s = compute_move_duration_s(
        compiled.machine(),
        &tool.assembly,
        &manifest.work_offset,
        start,
        &end,
        MotionMode::Rapid,
        None,
    )
    .map_err(motion)?;
    Ok(PlannedMove {
        index,
        kind: PlannedMoveKind::RapidTraverse,
        start_part_tip_mm: start_tip,
        end_part_tip_mm: end_tip,
        tool_axis_part: manifest.tool_axis_part,
        start_joints: start.clone(),
        end_joints: end,
        feed_mm_min: None,
        duration_s,
        near_pole: false,
        singular: false,
        machine_retract: true,
    })
}
