//! Stages 4 & 5 (and shared Stage 8 simulation engine): move-by-move stock
//! simulation, collision and machine-limit verification, cutting-physics limit
//! checks, protected-target comparison, and tolerance-floor reporting.

use harness_core::canonical;
use harness_core::ids::Digest;
use harness_kinematics::{
    stock::VolumeBounds,
    verify::{
        Body, Contact, CuttingLimits, Evidence, JointMove, LimitFinding, MotionMode, MoveKind,
        Obstacle, ToolMember, VerificationError, VerificationScope, VerificationSetup,
    },
    JointPose, ToolAssembly,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::manifest::{
    effective_travel, CompileError, CompiledManifest, RapidMotion, StockBlankShape,
};
use crate::motion::compute_move_duration_s;
use crate::plan::{PlannedJob, PlannedOperation};

#[derive(Debug, Error)]
pub enum VerifyError {
    #[error("plan manifest_digest ({got}) does not match compiled manifest ({expected})")]
    ManifestMismatch { expected: Digest, got: Digest },
    #[error("operation {op_id:?} references missing tool {tool:?}")]
    MissingTool { op_id: String, tool: String },
    #[error("failed to construct verification stock grids: {0}")]
    Grid(#[from] CompileError),
    #[error("kinematics verifier error on operation {op_id:?} move {move_index}: {source}")]
    Verifier {
        op_id: String,
        move_index: usize,
        source: VerificationError,
    },
    #[error("canonical digest error: {0}")]
    Canonical(String),
    #[error("operation {op_id:?}: the approach after the tool change cannot be timed: {reason}")]
    Approach { op_id: String, reason: String },
}

/// Which verification pass produced a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStage {
    Stage5Plan,
    Stage8Decoded,
}

/// Severity of a verification finding.
///
/// Per `docs/06-cam-and-verification.md` Rule 4 and `docs/09-safety-and-release.md`
/// Gate #4, `Uncertain` findings (`Evidence::Possible`) block export
/// unconditionally and cannot be overridden by a finding acceptance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Blocking,
    Uncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingCode {
    StockCollision,
    TargetCollision,
    FixtureCollision,
    MachineLimit,
    TargetGouge,
    TargetLeftover,
    SpindlePowerExceeded,
    SpindleTorqueExceeded,
    ToolDeflectionExceeded,
    NearOrientationPole,
}

/// Deterministic, hash-addressed verification finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CamFinding {
    pub id: Digest,
    pub stage: VerificationStage,
    pub severity: FindingSeverity,
    pub code: FindingCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_index: Option<usize>,
    pub detail: String,
}

/// Reported proof resolution floor (`docs/06-cam-and-verification.md`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ToleranceFloor {
    pub program_linear_quantization_mm: f64,
    pub program_3d_tip_floor_mm: f64,
    pub program_rotary_quantization_deg: f64,
    pub max_stock_cell_edge_mm: f64,
    pub target_band_cell_edge_mm: f64,
    pub solver_tip_tolerance_mm: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordedScope {
    UnrefinedGrid,
    TargetRefinedGrid,
}

impl From<VerificationScope> for RecordedScope {
    fn from(value: VerificationScope) -> Self {
        match value {
            VerificationScope::UnrefinedGrid => Self::UnrefinedGrid,
            VerificationScope::TargetRefinedGrid => Self::TargetRefinedGrid,
        }
    }
}

/// Serializable conservative stock volume bounds (`[certain_mm3, possible_mm3]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordedVolumeBounds {
    pub certain_mm3: f64,
    pub possible_mm3: f64,
}

impl From<VolumeBounds> for RecordedVolumeBounds {
    fn from(value: VolumeBounds) -> Self {
        Self {
            certain_mm3: value.certain_mm3,
            possible_mm3: value.possible_mm3,
        }
    }
}

/// Output of Stages 4 & 5 simulation and verification on a [`PlannedJob`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerificationBundle {
    pub manifest_digest: Digest,
    pub plan_digest: Digest,
    pub verification_digest: Digest,
    pub scope: RecordedScope,
    pub initial_stock_volume: RecordedVolumeBounds,
    pub final_stock_volume: RecordedVolumeBounds,
    pub simulation_completed: bool,
    pub tolerance_floor: ToleranceFloor,
    pub findings: Vec<CamFinding>,
}

impl VerificationBundle {
    pub fn has_uncertain(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.severity == FindingSeverity::Uncertain)
    }
}

#[derive(Serialize)]
struct FindingIdPayload<'a> {
    manifest_digest: &'a Digest,
    stage: VerificationStage,
    severity: FindingSeverity,
    code: FindingCode,
    operation_id: Option<&'a str>,
    move_index: Option<usize>,
    detail: &'a str,
}

#[derive(Serialize)]
struct VerificationHashPayload<'a> {
    manifest_digest: &'a Digest,
    plan_digest: &'a Digest,
    scope: RecordedScope,
    initial_stock_volume: RecordedVolumeBounds,
    final_stock_volume: RecordedVolumeBounds,
    simulation_completed: bool,
    tolerance_floor: ToleranceFloor,
    findings: &'a [CamFinding],
}

pub(crate) struct StreamMove<'a> {
    pub index: usize,
    pub start: &'a JointPose,
    pub end: &'a JointPose,
    pub duration_s: f64,
    pub kind: MoveKind,
    pub mode: MotionMode,
}

pub(crate) struct StreamOperation<'a> {
    pub label: &'a str,
    pub tool_number: u32,
    pub home_joints: &'a JointPose,
    /// Whether a tool change comes just before this operation, so the tool
    /// comes down to its home position from wherever the change left it.
    pub after_tool_change: bool,
    pub cutting_limits: Option<CuttingLimits>,
    pub moves: Vec<StreamMove<'a>>,
}

pub(crate) struct StreamVerificationResult {
    pub scope: RecordedScope,
    pub initial_stock_volume: RecordedVolumeBounds,
    pub final_stock_volume: RecordedVolumeBounds,
    pub simulation_completed: bool,
    pub findings: Vec<CamFinding>,
}

pub(crate) fn make_finding(
    manifest_digest: &Digest,
    stage: VerificationStage,
    severity: FindingSeverity,
    code: FindingCode,
    operation_id: Option<&str>,
    move_index: Option<usize>,
    detail: String,
) -> Result<CamFinding, VerifyError> {
    let payload = FindingIdPayload {
        manifest_digest,
        stage,
        severity,
        code,
        operation_id,
        move_index,
        detail: &detail,
    };
    let id = canonical::digest(&payload).map_err(|e| VerifyError::Canonical(e.to_string()))?;
    Ok(CamFinding {
        id,
        stage,
        severity,
        code,
        operation_id: operation_id.map(str::to_owned),
        move_index,
        detail,
    })
}

fn severity_for(evidence: Evidence) -> FindingSeverity {
    match evidence {
        Evidence::Witnessed => FindingSeverity::Blocking,
        Evidence::Possible => FindingSeverity::Uncertain,
    }
}

fn format_member(member: Option<ToolMember>) -> &'static str {
    match member {
        Some(ToolMember::Cutter) => "cutter",
        Some(ToolMember::Shank) => "shank",
        Some(ToolMember::Holder) => "holder",
        Some(ToolMember::SpindleNose) => "spindle_nose",
        None => "body",
    }
}

fn classify_contact(contact: &Contact) -> (FindingSeverity, FindingCode, String) {
    let severity = severity_for(contact.evidence);
    let actor = match (&contact.tool_member, &contact.moving_body) {
        (Some(_), _) => format!("tool.{}", format_member(contact.tool_member)),
        (None, Some(body)) => format!("fixture.{body}"),
        (None, None) => "unknown".to_owned(),
    };
    match &contact.obstacle {
        Obstacle::Stock => (
            severity,
            FindingCode::StockCollision,
            format!(
                "{actor} contacted stock on subspan {} ({:?})",
                contact.subspan, contact.evidence
            ),
        ),
        Obstacle::Target => (
            severity,
            FindingCode::TargetCollision,
            format!(
                "{actor} contacted protected target on subspan {} ({:?})",
                contact.subspan, contact.evidence
            ),
        ),
        Obstacle::Body(body_id) => (
            severity,
            FindingCode::FixtureCollision,
            format!(
                "{actor} contacted declared body {body_id:?} on subspan {} ({:?})",
                contact.subspan, contact.evidence
            ),
        ),
    }
}

fn classify_limit(finding: &LimitFinding) -> (FindingSeverity, String) {
    match finding {
        LimitFinding::Rate { axis, evidence } => (
            severity_for(*evidence),
            format!("axis {axis:?} exceeded max_rate ({evidence:?})"),
        ),
        LimitFinding::RestToRestTime { axis, evidence } => (
            severity_for(*evidence),
            format!("axis {axis:?} exceeded rest-to-rest acceleration time ({evidence:?})"),
        ),
        LimitFinding::SynchronizedRestToRestTime { evidence } => (
            severity_for(*evidence),
            format!("synchronized multi-axis move exceeded rest-to-rest acceleration time ({evidence:?})"),
        ),
        LimitFinding::CuttingFeed { evidence } => (
            severity_for(*evidence),
            format!("cutting move exceeded declared max_feed_mm_min ({evidence:?})"),
        ),
        LimitFinding::CuttingPlunge { evidence } => (
            severity_for(*evidence),
            format!("cutting move exceeded declared max_plunge_mm_min ({evidence:?})"),
        ),
        LimitFinding::CuttingRestToRestTime { evidence } => (
            severity_for(*evidence),
            format!("cutting move exceeded combined feed and acceleration time ({evidence:?})"),
        ),
        other => (FindingSeverity::Blocking, format!("{other:?}")),
    }
}

pub fn compute_tolerance_floor(compiled: &CompiledManifest) -> ToleranceFloor {
    let manifest = compiled.manifest();
    let linear_q = 0.5 * 10_f64.powi(-i32::from(manifest.dialect.linear_decimals));
    let tip_3d = 3.0_f64.sqrt() * linear_q + 1e-8;
    let rotary_q = 0.5 * 10_f64.powi(-i32::from(manifest.dialect.rotary_decimals)) + 1e-8;

    let spans = match &manifest.stock.shape {
        StockBlankShape::Box { outer, .. } => {
            let d = outer[1] - outer[0];
            [d.0, d.1, d.2]
        }
        StockBlankShape::RoundBar {
            origin_mm,
            axis,
            outer,
            ..
        } => {
            if let Ok([min, max]) =
                harness_kinematics::stock::Stock::round_bar_envelope(*origin_mm, *axis, *outer)
            {
                let d = max - min;
                [d.0, d.1, d.2]
            } else {
                [
                    2.0 * outer.radius_mm,
                    2.0 * outer.radius_mm,
                    outer.max_axial_mm - outer.min_axial_mm,
                ]
            }
        }
    };
    let max_cell = (0..3)
        .map(|i| spans[i] / f64::from(manifest.stock.divisions[i].max(1)))
        .fold(0.0_f64, f64::max);
    let target_cell = manifest
        .stock
        .refinement
        .map_or(max_cell, |r| r.max_cell_mm.min(max_cell));

    ToleranceFloor {
        program_linear_quantization_mm: linear_q,
        program_3d_tip_floor_mm: tip_3d,
        program_rotary_quantization_deg: rotary_q,
        max_stock_cell_edge_mm: max_cell,
        target_band_cell_edge_mm: target_cell,
        solver_tip_tolerance_mm: 1e-9,
    }
}

/// The moves a program makes after a tool change, before the operation's
/// home position: from wherever the change left the spindle, at or above the
/// safe machine Z, to the safe machine Z over home with `G53 G00 Z` and
/// `G00 X Y`, then down with `G00 Z`. Where the change leaves the spindle is
/// not known, so the first is the whole box of the travel at and above the
/// safe machine Z, with the rotaries at their home angles.
struct Approach {
    box_start: JointPose,
    box_end: JointPose,
    box_s: f64,
    over_home: JointPose,
    descent_s: f64,
}

fn approach_moves(
    compiled: &CompiledManifest,
    tool: &ToolAssembly,
    home: &JointPose,
) -> Result<Approach, String> {
    let machine = compiled.machine();
    let z = compiled.safe_retract_z_index();
    let safe = compiled.safe_retract_machine_z_mm();
    let mut box_start = home.clone();
    let mut box_end = home.clone();
    for (i, axis) in machine.profile().linear.iter().enumerate() {
        let (low, high) = effective_travel(axis.travel_mm);
        if let (Some(start), Some(end)) =
            (box_start.linear_mm.get_mut(i), box_end.linear_mm.get_mut(i))
        {
            *start = if i == z { safe } else { low };
            *end = high;
        }
    }
    let mut over_home = home.clone();
    let Some(over_z) = over_home.linear_mm.get_mut(z) else {
        return Err("the machine profile has no Z axis at the safe retract's place".into());
    };
    *over_z = safe;
    let time = |start: &JointPose, end: &JointPose| {
        compute_move_duration_s(
            machine,
            tool,
            &compiled.manifest().work_offset,
            start,
            end,
            MotionMode::Rapid,
            None,
        )
        .map(|s| s.max(1e-3))
        .map_err(|e| e.to_string())
    };
    Ok(Approach {
        box_s: time(&box_start, &box_end)?,
        descent_s: time(&over_home, home)?,
        box_start,
        box_end,
        over_home,
    })
}

pub(crate) fn verify_operation_stream(
    compiled: &CompiledManifest,
    stage: VerificationStage,
    operations: &[StreamOperation<'_>],
    shared_grids: Option<&crate::manifest::VerificationGrids>,
) -> Result<StreamVerificationResult, VerifyError> {
    let manifest = compiled.manifest();
    let owned_grids;
    let grids = match shared_grids {
        Some(g) => g,
        None => {
            owned_grids = compiled.build_verification_grids()?;
            &owned_grids
        }
    };
    let initial_stock_volume = RecordedVolumeBounds::from(grids.blank.volume_bounds());
    let mut current_stock = grids.blank.clone();
    let rotary_workpieces = compiled.effective_rotary_workpieces();

    let bodies: Vec<Body<'_>> = manifest
        .fixtures
        .iter()
        .map(|f| Body {
            id: f.record_id.as_str(),
            frame: f.frame.to_kinematics(),
            min_mm: f.min_mm,
            max_mm: f.max_mm,
            allow_stock_contact: f.allow_stock_contact,
        })
        .collect();
    let allowed_contacts: Vec<(&str, &str)> = manifest
        .allowed_body_contacts
        .iter()
        .map(|[a, b]| (a.as_str(), b.as_str()))
        .collect();

    let whole_box_rapids = manifest.dialect.rapid_motion == RapidMotion::Independent;
    let mut findings = Vec::new();
    let mut simulation_completed = true;
    let mut recorded_scope = if manifest.stock.refinement.is_some() {
        RecordedScope::TargetRefinedGrid
    } else {
        RecordedScope::UnrefinedGrid
    };

    'ops: for op in operations {
        let tool =
            compiled
                .tool_by_number(op.tool_number)
                .ok_or_else(|| VerifyError::MissingTool {
                    op_id: op.label.to_owned(),
                    tool: format!("T{}", op.tool_number),
                })?;

        let setup = VerificationSetup {
            machine: compiled.machine(),
            tool: &tool.assembly,
            work_offset: &manifest.work_offset,
            bodies: &bodies,
            allowed_contacts: &allowed_contacts,
            rotary_workpieces: &rotary_workpieces,
            target: &grids.protected_target,
            cutting_limits: op.cutting_limits,
            subdivisions: manifest.verification_subdivisions,
        };
        let mut session = setup.prepare().map_err(|source| VerifyError::Verifier {
            op_id: op.label.to_owned(),
            move_index: 0,
            source,
        })?;

        // From the tool change to home: the whole box at and above the safe
        // machine Z, then straight down over home.
        if op.after_tool_change {
            let approach =
                approach_moves(compiled, &tool.assembly, op.home_joints).map_err(|reason| {
                    VerifyError::Approach {
                        op_id: op.label.to_owned(),
                        reason,
                    }
                })?;
            let legs = [
                (
                    "approach from the tool change, anywhere at or above the safe machine Z",
                    &approach.box_start,
                    &approach.box_end,
                    approach.box_s,
                    true,
                ),
                (
                    "descent from the safe machine Z to the home position",
                    &approach.over_home,
                    op.home_joints,
                    approach.descent_s,
                    whole_box_rapids,
                ),
            ];
            for (what, start, end, duration_s, whole_box) in legs {
                let movement = JointMove {
                    start,
                    end,
                    duration_s,
                    kind: MoveKind::Traverse,
                    mode: MotionMode::Rapid,
                };
                let report = if whole_box {
                    session.verify_box_move_in_place(movement, &mut current_stock)
                } else {
                    session.verify_move_in_place(movement, &mut current_stock)
                }
                .map_err(|source| VerifyError::Verifier {
                    op_id: op.label.to_owned(),
                    move_index: 0,
                    source,
                })?;
                recorded_scope = RecordedScope::from(report.scope);
                if report.applied {
                    continue;
                }
                for limit in &report.limits {
                    let (sev, detail) = classify_limit(limit);
                    findings.push(make_finding(
                        compiled.digest(),
                        stage,
                        sev,
                        FindingCode::MachineLimit,
                        Some(op.label),
                        None,
                        format!("{what} failed: {detail}"),
                    )?);
                }
                for contact in &report.contacts {
                    let (sev, code, detail) = classify_contact(contact);
                    findings.push(make_finding(
                        compiled.digest(),
                        stage,
                        sev,
                        code,
                        Some(op.label),
                        None,
                        format!("{what} failed: {detail}"),
                    )?);
                }
                simulation_completed = false;
                break 'ops;
            }
        }

        // Check initial tool-change / home posture before sweeping moves.
        let home_report = session
            .verify_move_in_place(
                JointMove {
                    start: op.home_joints,
                    end: op.home_joints,
                    duration_s: 1e-3,
                    kind: MoveKind::Traverse,
                    mode: MotionMode::Feed,
                },
                &mut current_stock,
            )
            .map_err(|source| VerifyError::Verifier {
                op_id: op.label.to_owned(),
                move_index: 0,
                source,
            })?;
        recorded_scope = RecordedScope::from(home_report.scope);
        if !home_report.applied {
            for limit in &home_report.limits {
                let (sev, detail) = classify_limit(limit);
                findings.push(make_finding(
                    compiled.digest(),
                    stage,
                    sev,
                    FindingCode::MachineLimit,
                    Some(op.label),
                    None,
                    format!("initial home posture failed: {detail}"),
                )?);
            }
            for contact in &home_report.contacts {
                let (sev, code, detail) = classify_contact(contact);
                findings.push(make_finding(
                    compiled.digest(),
                    stage,
                    sev,
                    code,
                    Some(op.label),
                    None,
                    format!("initial home posture failed: {detail}"),
                )?);
            }
            simulation_completed = false;
            break 'ops;
        }

        for mv in &op.moves {
            let movement = JointMove {
                start: mv.start,
                end: mv.end,
                duration_s: mv.duration_s,
                kind: mv.kind,
                mode: mv.mode,
            };
            // A rapid on a controller that moves each axis at its own rate
            // may pass anywhere in the box between its ends.
            let report = if whole_box_rapids
                && mv.mode == MotionMode::Rapid
                && mv.kind == MoveKind::Traverse
            {
                session.verify_box_move_in_place(movement, &mut current_stock)
            } else {
                session.verify_move_in_place(movement, &mut current_stock)
            }
            .map_err(|source| VerifyError::Verifier {
                op_id: op.label.to_owned(),
                move_index: mv.index,
                source,
            })?;
            recorded_scope = RecordedScope::from(report.scope);

            for limit in &report.limits {
                let (sev, detail) = classify_limit(limit);
                findings.push(make_finding(
                    compiled.digest(),
                    stage,
                    sev,
                    FindingCode::MachineLimit,
                    Some(op.label),
                    Some(mv.index),
                    detail,
                )?);
            }
            for contact in &report.contacts {
                let (sev, code, detail) = classify_contact(contact);
                findings.push(make_finding(
                    compiled.digest(),
                    stage,
                    sev,
                    code,
                    Some(op.label),
                    Some(mv.index),
                    detail,
                )?);
            }

            if !report.applied {
                simulation_completed = false;
                break 'ops;
            }
        }
    }

    // Compare finished stock against protected inner target (gouges) and outer tolerance envelope (leftover).
    if simulation_completed {
        if let Some(first_tool) = manifest
            .tools
            .first()
            .and_then(|t| compiled.tool_by_id(&t.record_id))
        {
            let gouge_setup = VerificationSetup {
                machine: compiled.machine(),
                tool: &first_tool.assembly,
                work_offset: &manifest.work_offset,
                bodies: &[],
                allowed_contacts: &[],
                rotary_workpieces: &rotary_workpieces,
                target: &grids.protected_target,
                cutting_limits: None,
                subdivisions: manifest.verification_subdivisions,
            };
            let gouge_diff = gouge_setup
                .compare_target(&current_stock)
                .map_err(|source| VerifyError::Verifier {
                    op_id: "target.compare".into(),
                    move_index: 0,
                    source,
                })?;
            if let Some(ev) = gouge_diff.missing {
                findings.push(make_finding(
                    compiled.digest(),
                    stage,
                    severity_for(ev),
                    FindingCode::TargetGouge,
                    None,
                    None,
                    format!("protected target material missing from final stock ({ev:?})"),
                )?);
            }

            if manifest.target.check_leftover {
                let leftover_setup = VerificationSetup {
                    target: &grids.outer_envelope_target,
                    ..gouge_setup
                };
                let leftover_diff =
                    leftover_setup
                        .compare_target(&current_stock)
                        .map_err(|source| VerifyError::Verifier {
                            op_id: "target.compare_leftover".into(),
                            move_index: 0,
                            source,
                        })?;
                if let Some(ev) = leftover_diff.leftover {
                    findings.push(make_finding(
                        compiled.digest(),
                        stage,
                        severity_for(ev),
                        FindingCode::TargetLeftover,
                        None,
                        None,
                        format!(
                            "remaining stock exceeds declared target outer tolerance envelope ({ev:?})"
                        ),
                    )?);
                }
            }
        }
    }

    let final_stock_volume = RecordedVolumeBounds::from(current_stock.volume_bounds());
    Ok(StreamVerificationResult {
        scope: recorded_scope,
        initial_stock_volume,
        final_stock_volume,
        simulation_completed,
        findings,
    })
}

fn check_operation_physics(
    compiled: &CompiledManifest,
    op_plan: &PlannedOperation,
    findings: &mut Vec<CamFinding>,
) -> Result<(), VerifyError> {
    let manifest = compiled.manifest();
    let op_decl = manifest
        .operations
        .iter()
        .find(|o| o.id == op_plan.operation_id);

    for mv in &op_plan.moves {
        if mv.near_pole {
            findings.push(make_finding(
                compiled.digest(),
                VerificationStage::Stage5Plan,
                FindingSeverity::Blocking,
                FindingCode::NearOrientationPole,
                Some(&op_plan.operation_id),
                Some(mv.index),
                "planned move enters machine outer-pole singularity warning cone".into(),
            )?);
        }
    }

    // Which cut the figure is for, and how its size was found.
    let of = |cut: Option<crate::plan::WorstCut>| {
        cut.map_or_else(
            || "worked out from the declared stepover".to_owned(),
            |cut| cut.to_string(),
        )
    };

    if let Some(power_kw) = op_plan.cutting_summary.cutting_power_kw {
        if power_kw > manifest.spindle_limits.max_power_kw {
            findings.push(make_finding(
                compiled.digest(),
                VerificationStage::Stage5Plan,
                FindingSeverity::Blocking,
                FindingCode::SpindlePowerExceeded,
                Some(&op_plan.operation_id),
                None,
                format!(
                    "cutting power ({power_kw:.4} kW) exceeds declared spindle max_power_kw ({:.4} kW): {}",
                    manifest.spindle_limits.max_power_kw,
                    of(op_plan.cutting_summary.power_cut)
                ),
            )?);
        }
    }

    if let Some(torque_nm) = op_plan.cutting_summary.spindle_torque_nm {
        if torque_nm > manifest.spindle_limits.max_torque_nm {
            findings.push(make_finding(
                compiled.digest(),
                VerificationStage::Stage5Plan,
                FindingSeverity::Blocking,
                FindingCode::SpindleTorqueExceeded,
                Some(&op_plan.operation_id),
                None,
                format!(
                    "spindle torque ({torque_nm:.4} N*m) exceeds declared spindle max_torque_nm ({:.4} N*m): {}",
                    manifest.spindle_limits.max_torque_nm,
                    of(op_plan.cutting_summary.power_cut)
                ),
            )?);
        }
    }

    if let (Some(defl_mm), Some(max_defl_mm)) = (
        op_plan.cutting_summary.tip_deflection_mm,
        op_decl.and_then(|d| d.cutting.max_deflection_mm),
    ) {
        if defl_mm > max_defl_mm {
            findings.push(make_finding(
                compiled.digest(),
                VerificationStage::Stage5Plan,
                FindingSeverity::Blocking,
                FindingCode::ToolDeflectionExceeded,
                Some(&op_plan.operation_id),
                None,
                format!(
                    "predicted tool tip deflection ({defl_mm:.5} mm) exceeds declared max_deflection_mm ({max_defl_mm:.5} mm): {}",
                    of(op_plan.cutting_summary.force_cut)
                ) + if op_plan.cutting_summary.worse_section_order {
                    ". The tool's structural sections do not say which end they start from, so \
                     this is for the worse order; list them again from the tip up to the holder face"
                } else {
                    ""
                },
            )?);
        }
    }

    Ok(())
}

/// Executes Stages 4 & 5 simulation and verification on `plan`.
pub fn verify_plan(
    compiled: &CompiledManifest,
    plan: &PlannedJob,
) -> Result<VerificationBundle, VerifyError> {
    verify_plan_with_grids(compiled, plan, None)
}

pub(crate) fn verify_plan_with_grids(
    compiled: &CompiledManifest,
    plan: &PlannedJob,
    shared_grids: Option<&crate::manifest::VerificationGrids>,
) -> Result<VerificationBundle, VerifyError> {
    if &plan.manifest_digest != compiled.digest() {
        return Err(VerifyError::ManifestMismatch {
            expected: compiled.digest().clone(),
            got: plan.manifest_digest.clone(),
        });
    }

    let stream: Vec<StreamOperation<'_>> = plan
        .operations
        .iter()
        .enumerate()
        .map(|(at, op)| StreamOperation {
            label: op.operation_id.as_str(),
            tool_number: op.tool_number,
            home_joints: &op.home_joints,
            after_tool_change: at
                .checked_sub(1)
                .and_then(|before| plan.operations.get(before))
                .is_none_or(|before| before.tool_number != op.tool_number),
            cutting_limits: Some(CuttingLimits {
                max_feed_mm_min: op.max_feed_mm_min,
                max_plunge_mm_min: op.max_plunge_feed_mm_min,
            }),
            moves: op
                .moves
                .iter()
                .map(|mv| StreamMove {
                    index: mv.index,
                    start: &mv.start_joints,
                    end: &mv.end_joints,
                    duration_s: mv.duration_s,
                    kind: mv.kind.kinematics_kind(),
                    mode: mv.kind.kinematics_mode(),
                })
                .collect(),
        })
        .collect();

    let mut result = verify_operation_stream(
        compiled,
        VerificationStage::Stage5Plan,
        &stream,
        shared_grids,
    )?;
    for op in &plan.operations {
        check_operation_physics(compiled, op, &mut result.findings)?;
    }
    let tolerance_floor = compute_tolerance_floor(compiled);

    let payload = VerificationHashPayload {
        manifest_digest: compiled.digest(),
        plan_digest: &plan.plan_digest,
        scope: result.scope,
        initial_stock_volume: result.initial_stock_volume,
        final_stock_volume: result.final_stock_volume,
        simulation_completed: result.simulation_completed,
        tolerance_floor,
        findings: &result.findings,
    };
    let verification_digest =
        canonical::digest(&payload).map_err(|e| VerifyError::Canonical(e.to_string()))?;

    Ok(VerificationBundle {
        manifest_digest: compiled.digest().clone(),
        plan_digest: plan.plan_digest.clone(),
        verification_digest,
        scope: result.scope,
        initial_stock_volume: result.initial_stock_volume,
        final_stock_volume: result.final_stock_volume,
        simulation_completed: result.simulation_completed,
        tolerance_floor,
        findings: result.findings,
    })
}
