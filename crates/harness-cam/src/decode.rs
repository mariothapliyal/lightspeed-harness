//! Stages 7 & 8: Independent G-code decoder, plan-to-decoded motion comparator,
//! and Stage 8 stock re-verification.
//!
//! Per `docs/06-cam-and-verification.md` Rule 3 ("The post is not trusted. The
//! decoder is separate code"), this module contains its own ISO 6983 / RS-274
//! lexer, parser and modal state machine, ignores all G-code comments, and has
//! zero dependency on `crate::post`. It reads words to axis positions with its
//! own linear model of the declared axes ([`AxisModel`]) and times moves
//! itself; it shares neither the planner's pose solver nor its move timing.
//! Stage 8 replays the decoded moves through the same stock and collision
//! verifier as stage 5.

use harness_core::canonical;
use harness_core::ids::Digest;
use harness_kinematics::{
    verify::{CuttingLimits, MotionMode, MoveKind},
    ControlPoint, JointPose, RotaryKind, Side, Vec3,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::manifest::{CompiledManifest, DialectFamily, JobManifest, ToolDeclaration};
use crate::plan::{PlannedJob, PlannedMoveKind};
use crate::verify::{
    compute_tolerance_floor, verify_operation_stream, CamFinding, FindingSeverity, RecordedScope,
    RecordedVolumeBounds, StreamMove, StreamOperation, ToleranceFloor, VerificationBundle,
    VerificationStage, VerifyError,
};

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("line {line}: {reason}")]
    Syntax { line: usize, reason: String },
    #[error("line {line}: modal conflict on single block ({reason})")]
    ModalConflict { line: usize, reason: String },
    #[error("line {line}: unsupported G/M code {code}")]
    UnsupportedCode { line: usize, code: String },
    #[error("line {line}: invalid modal state ({reason})")]
    ModalState { line: usize, reason: String },
    #[error("line {line}: undeclared tool T{tool_number}")]
    UnknownTool { line: usize, tool_number: u32 },
    #[error("line {line}: the axes cannot be read: {reason}")]
    Axes { line: usize, reason: String },
    #[error("line {line}: {reason}")]
    TurnedFrame { line: usize, reason: String },
    #[error(
        "line {line}: {word} comes before a retract to the safe machine Z (G53 G00 Z): the tool \
         would stop, change or end wherever it stands"
    )]
    MissingRetract { line: usize, word: &'static str },
    #[error("line {line}: {reason}")]
    Retract { line: usize, reason: String },
    #[error("line {line}: {reason}")]
    Approach { line: usize, reason: String },
    #[error("G-code program ended without M30 or M02")]
    MissingProgramEnd,
    #[error("decoded G-code contains zero motion moves")]
    EmptyProgram,
    #[error("manifest_digest mismatch: expected {expected}, got {got}")]
    ManifestMismatch { expected: Digest, got: Digest },
    #[error("canonical digest error: {0}")]
    Canonical(String),
}

/// One independently decoded machine move recovered from posted G-code text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecodedMove {
    pub global_index: usize,
    pub source_line: usize,
    pub tool_number: u32,
    pub spindle_rpm: f64,
    pub is_rapid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_mm_min: Option<f64>,
    pub start_part_tip_mm: Vec3,
    pub end_part_tip_mm: Vec3,
    pub start_joints: JointPose,
    pub end_joints: JointPose,
    pub duration_s: f64,
    /// A `G53 G00 Z` retract to the safe machine Z: only the Z axis moves.
    #[serde(default, skip_serializing_if = "is_false")]
    pub machine_retract: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl DecodedMove {
    pub fn kinematics_mode(&self) -> MotionMode {
        if self.is_rapid {
            MotionMode::Rapid
        } else {
            MotionMode::Feed
        }
    }

    pub fn kinematics_kind(&self) -> MoveKind {
        if self.is_rapid {
            MoveKind::Traverse
        } else {
            MoveKind::Cut
        }
    }
}

/// One continuous tool-loaded segment between `M06` tool changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecodedToolSegment {
    pub segment_index: usize,
    pub tool_number: u32,
    pub home_joints: JointPose,
    pub moves: Vec<DecodedMove>,
}

/// Complete motion recovered independently from G-code text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecodedProgram {
    pub manifest_digest: Digest,
    pub program_digest: Digest,
    pub total_moves: usize,
    pub segments: Vec<DecodedToolSegment>,
}

/// Stage 7 comparison report between [`PlannedJob`] and [`DecodedProgram`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecodeAgreementReport {
    pub manifest_digest: Digest,
    pub plan_digest: Digest,
    pub program_digest: Digest,
    pub agreement_digest: Digest,
    pub matched: bool,
    pub max_tip_error_mm: f64,
    pub max_joint_linear_error_mm: f64,
    pub max_rotary_error_deg: f64,
    pub tolerance_floor: ToleranceFloor,
    pub mismatches: Vec<String>,
}

/// Stage 8 stock and collision re-verification report on decoded motion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReverificationReport {
    pub manifest_digest: Digest,
    pub program_digest: Digest,
    pub stage5_verification_digest: Digest,
    pub reverification_digest: Digest,
    pub scope: RecordedScope,
    pub final_stock_volume: RecordedVolumeBounds,
    pub simulation_completed: bool,
    pub agreed_with_stage5: bool,
    pub findings: Vec<CamFinding>,
    pub disagreements: Vec<String>,
}

impl ReverificationReport {
    pub fn has_uncertain(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.severity == FindingSeverity::Uncertain)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DistanceMode {
    Absolute,
    Incremental,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SpindleState {
    Stopped,
    Cw { rpm: f64 },
}

/// A tool length offset as one control may have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offset {
    /// The program has not said: an earlier program may have left one on.
    NotSaid,
    Off,
    /// The offset of this H number.
    H(u32),
}

impl std::fmt::Display for Offset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSaid => f.write_str("whatever an earlier program left"),
            Self::Off => f.write_str("none"),
            Self::H(h) => write!(f, "H{h}"),
        }
    }
}

/// The tool length offset in force, read both ways a control may have it.
/// Some controls keep the offset through a G53 move or a tool change, and
/// some cancel it until the next H word. The program is run under both at
/// once, and a move in work coordinates is read only while the two agree, so
/// it goes to the same place on either control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LengthOffset {
    kept: Offset,
    cancelled: Offset,
}

impl LengthOffset {
    fn both(offset: Offset) -> Self {
        Self {
            kept: offset,
            cancelled: offset,
        }
    }

    /// After a G53 move with no G49, or a tool change.
    fn may_be_cancelled(self) -> Self {
        Self {
            kept: self.kept,
            cancelled: Offset::Off,
        }
    }

    /// The offset both kinds of control have in force.
    fn agreed(self) -> Result<Offset, String> {
        if self.kept == self.cancelled && self.kept != Offset::NotSaid {
            return Ok(self.kept);
        }
        Err(format!(
            "the tool length offset depends on the control here: one that keeps it through G53 \
             and M06 has {}, one that cancels it has {}, so Z would stand at two heights. Cancel \
             it with G49 on the G53 block, and turn it on with G43 H on the next block that moves \
             Z",
            self.kept, self.cancelled
        ))
    }
}

/// Where the program is in the approach a tool change needs before the new
/// tool's first move: `G53 G00 Z` to the safe machine Z from wherever the
/// change left the spindle, `G00 X Y` across to over home there, then
/// `G00 Z` straight down to home.
#[derive(Debug, Clone, PartialEq)]
enum Approach {
    /// No tool change waits for its approach.
    Done,
    /// Straight after M06: only `G53 G00 Z` may move the spindle.
    AfterChange,
    /// At the safe machine Z, X and Y not known: only `G00 X Y`.
    AtSafeZ,
    /// Over home at the safe machine Z: only `G00 Z`, with `G43 H` when the
    /// dialect uses tool length compensation.
    OverHome { tip: Vec3, joints: JointPose },
}

/// Slack on the rest-to-rest time, so a move at an axis's exact top rate is
/// not read as one a rounding error over it.
const TIME_GUARD: f64 = 1.0 + 1e-8;

/// The reader's own reading of the machine, from the declarations alone:
/// each linear axis's direction and side, the spindle nose, the tool axis
/// and the work offset origin, with each tool's gauge length. With every
/// rotary at 0 and a work offset that only shifts the part, the tip in part
/// coordinates is `nose - tool_axis * gauge + sum(direction_i * joint_i) -
/// origin`, where an axis that moves the table moves the tool the opposite
/// way. The reader inverts that 3 by 3 linear map itself.
struct AxisModel {
    /// How far the tip moves in part coordinates per mm of each joint.
    columns: [Vec3; 3],
    /// The inverse of the matrix whose columns are `columns`, by rows.
    inverse: [Vec3; 3],
    nose: Vec3,
    tool_axis: Vec3,
    origin: Vec3,
    /// Each linear axis's travel inside its margin, with its name.
    travel: [(String, f64, f64); 3],
    rates: [Option<f64>; 3],
    accels: [Option<f64>; 3],
    rotaries: usize,
}

/// How far past a travel limit a position may read and still be taken as
/// on it: room for the roundoff of the solve, not for a posted decimal.
const TRAVEL_ROUNDOFF_MM: f64 = 1e-9;

impl AxisModel {
    fn new(manifest: &JobManifest) -> Result<Self, String> {
        let profile = &manifest.machine_profile;
        let unit = |v: Vec3, what: &str| {
            let norm = v.norm();
            if norm.is_finite() && (norm - 1.0).abs() <= 1e-6 {
                Ok(v * norm.recip())
            } else {
                Err(format!("{what} is not a unit direction (norm {norm})"))
            }
        };
        let [x, y, z] = match profile.linear.as_slice() {
            [x, y, z] => [x, y, z],
            other => return Err(format!("{} linear axes, not 3", other.len())),
        };
        for rotary in &profile.rotary {
            let travel = rotary.travel_deg;
            let (low, high) = (travel.min + travel.margin, travel.max - travel.margin);
            if rotary.kind == RotaryKind::Bounded && !(low..=high).contains(&0.0) {
                return Err(format!(
                    "rotary {} cannot stand at 0 inside its travel {low} to {high}, and with \
                     no rotation mode every rotary must stay at 0",
                    rotary.name
                ));
            }
        }
        // A control moves the axis named X by the X word. The words are part
        // coordinates only when each axis moves the tool its own way.
        for (word, way) in [
            ("X", Vec3(1.0, 0.0, 0.0)),
            ("Y", Vec3(0.0, 1.0, 0.0)),
            ("Z", Vec3(0.0, 0.0, 1.0)),
        ] {
            let Some(axis) = [x, y, z].into_iter().find(|axis| axis.name == word) else {
                return Err(format!("no linear axis is named {word}"));
            };
            let along = unit(axis.direction, &format!("axis {word}"))?.dot(way)
                * match axis.side {
                    Side::Head => 1.0,
                    Side::Table => -1.0,
                };
            // The cosine of the angle between them: 1 less half its square.
            if along < 1.0 - 1e-11 {
                return Err(format!(
                    "positive {word} moves the tool another way than part +{word}, so the \
                     control would read its words as other positions"
                ));
            }
        }
        let mut columns = [Vec3(0.0, 0.0, 0.0); 3];
        let mut travel: [(String, f64, f64); 3] = Default::default();
        for ((column, limits), axis) in columns.iter_mut().zip(&mut travel).zip([x, y, z]) {
            let t = axis.travel_mm;
            *limits = (axis.name.clone(), t.min + t.margin, t.max - t.margin);
            let direction = unit(axis.direction, &format!("axis {}", axis.name))?;
            *column = match axis.side {
                Side::Head => direction,
                Side::Table => direction * -1.0,
            };
        }
        let [a, b, c] = columns;
        let det = a.dot(b.cross(c));
        if !det.is_finite() || det.abs() < 1e-9 {
            return Err("the linear axes do not span three directions".into());
        }
        // The rows of the inverse are the cross products over the determinant.
        let inverse = [
            b.cross(c) * det.recip(),
            c.cross(a) * det.recip(),
            a.cross(b) * det.recip(),
        ];
        Ok(Self {
            columns,
            inverse,
            nose: profile.spindle_nose_mm,
            tool_axis: unit(profile.tool_axis, "the tool axis")?,
            origin: manifest.work_offset.origin_mm,
            travel,
            rates: [x.max_rate, y.max_rate, z.max_rate],
            accels: [x.max_accel, y.max_accel, z.max_accel],
            rotaries: profile.rotary.len(),
        })
    }

    /// The length from the gauge line to the point the program positions:
    /// the measured gauge length when there is one, less the control point's
    /// height above the tip.
    fn gauge(tool: &ToolDeclaration) -> f64 {
        let gauge = tool
            .settings
            .measured_gauge_mm
            .unwrap_or(tool.gauge_length_mm);
        match tool.settings.control_point {
            ControlPoint::Tip => gauge,
            ControlPoint::OnAxis { z_mm } => gauge - z_mm,
        }
    }

    /// Where the tip is, in part coordinates, at these joints.
    fn tip(&self, joints: &JointPose, gauge: f64) -> Vec3 {
        let [a, b, c] = self.columns;
        let [j0, j1, j2] = joints.linear_mm;
        self.nose - self.tool_axis * gauge + a * j0 + b * j1 + c * j2 - self.origin
    }

    /// The joints that put the tip here, with every rotary at 0.
    fn joints(&self, tip: Vec3, gauge: f64) -> Result<JointPose, String> {
        let wanted = tip + self.origin - self.nose + self.tool_axis * gauge;
        let mut linear_mm = self.inverse.map(|row| row.dot(wanted));
        for (position, (name, low, high)) in linear_mm.iter_mut().zip(&self.travel) {
            let (low, high) = (*low, *high);
            if !position.is_finite() {
                return Err(format!("no finite axis positions put the tip at {tip:?}"));
            }
            if *position < low - TRAVEL_ROUNDOFF_MM || *position > high + TRAVEL_ROUNDOFF_MM {
                return Err(format!(
                    "the tip at {tip:?} needs axis {name} at {position}, outside its travel \
                     {low} to {high}"
                ));
            }
            *position = position.clamp(low, high);
        }
        Ok(JointPose {
            linear_mm,
            rotary_deg: vec![0.0; self.rotaries],
        })
    }

    /// The rest-to-rest seconds of a move from `start` to `end`: every axis
    /// moves at a share of its declared rate and acceleration so they finish
    /// together, and a feed move's tip goes no faster than `feed_mm_min`.
    fn seconds(
        &self,
        start: &JointPose,
        end: &JointPose,
        feed_mm_min: Option<f64>,
    ) -> Result<f64, String> {
        if start.rotary_deg != end.rotary_deg {
            return Err("the reader moves no rotary".into());
        }
        let mut speed: Option<f64> = None;
        let mut accel: Option<f64> = None;
        let lower = |slot: &mut Option<f64>, value: f64| {
            *slot = Some(slot.map_or(value, |now| now.min(value)));
        };
        let mut moved = Vec3(0.0, 0.0, 0.0);
        for i in 0..3 {
            let delta = end.linear_mm[i] - start.linear_mm[i];
            moved = moved + self.columns[i] * delta;
            let distance = delta.abs();
            if distance > 0.0 {
                if let Some(rate) = self.rates[i] {
                    lower(&mut speed, rate / 60.0 / distance);
                }
                if let Some(rate) = self.accels[i] {
                    lower(&mut accel, rate / distance);
                }
            }
        }
        if let Some(feed) = feed_mm_min {
            if !(feed.is_finite() && feed > 0.0) {
                return Err("a feed move needs a positive feed".into());
            }
            let path = moved.norm();
            if path > 0.0 {
                lower(&mut speed, feed / 60.0 / path);
            }
        }
        let speed = speed.ok_or("no declared rate bounds the time of this move")?;
        let seconds = match accel {
            None => 1.0 / speed,
            // Too short to reach the speed: accelerate half way, brake half.
            Some(accel) if speed * speed >= accel => 2.0 / accel.sqrt(),
            Some(accel) => 1.0 / speed + speed / accel,
        };
        Ok(seconds * TIME_GUARD)
    }
}

/// Whether two poses differ on any axis.
fn moves_between(a: &JointPose, b: &JointPose) -> bool {
    a.linear_mm
        .iter()
        .zip(&b.linear_mm)
        .any(|(x, y)| (x - y).abs() > 1e-12)
        || a.rotary_deg
            .iter()
            .zip(&b.rotary_deg)
            .any(|(x, y)| (x - y).abs() > 1e-12)
}

#[derive(Debug, Clone, Copy)]
struct Word {
    letter: char,
    raw_num: f64,
    int_exact: Option<i64>,
    /// Whether the number was written with a decimal point.
    has_point: bool,
}

/// Strips parenthesized comments and tokenizes a single G-code line.
fn lex_line(line_no: usize, raw_line: &str) -> Result<Option<Vec<Word>>, DecodeError> {
    if raw_line
        .bytes()
        .any(|b| b == b'\r' || (b < 0x20 && b != b'\t'))
    {
        return Err(DecodeError::Syntax {
            line: line_no,
            reason: "control character or bare carriage return in G-code line".into(),
        });
    }

    // Strip (...) comments while forbidding nested or unclosed parentheses.
    let mut stripped = String::with_capacity(raw_line.len());
    let mut in_comment = false;
    for ch in raw_line.chars() {
        match (in_comment, ch) {
            (false, '(') => in_comment = true,
            (false, ')') => {
                return Err(DecodeError::Syntax {
                    line: line_no,
                    reason: "unmatched ')' outside comment".into(),
                });
            }
            (true, '(') => {
                return Err(DecodeError::Syntax {
                    line: line_no,
                    reason: "nested '(' inside comment is forbidden".into(),
                });
            }
            (true, ')') => in_comment = false,
            (true, _) => {}
            (false, c) => stripped.push(c),
        }
    }
    if in_comment {
        return Err(DecodeError::Syntax {
            line: line_no,
            reason: "unterminated '(' comment".into(),
        });
    }

    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed == "%" {
        return Ok(Some(Vec::new()));
    }
    if trimmed.contains('%') {
        return Err(DecodeError::Syntax {
            line: line_no,
            reason: "'%' tape marker must appear alone on its own line".into(),
        });
    }

    let bytes = trimmed.as_bytes();
    let mut idx = 0;
    let mut words = Vec::new();
    while idx < bytes.len() {
        if bytes[idx].is_ascii_whitespace() {
            idx += 1;
            continue;
        }
        let letter_byte = bytes[idx];
        if !letter_byte.is_ascii_alphabetic() {
            return Err(DecodeError::Syntax {
                line: line_no,
                reason: format!("expected address letter, found {:?}", letter_byte as char),
            });
        }
        let letter = (letter_byte as char).to_ascii_uppercase();
        idx += 1;
        let num_start = idx;
        if idx < bytes.len() && (bytes[idx] == b'+' || bytes[idx] == b'-') {
            idx += 1;
        }
        let mut saw_digit = false;
        let mut saw_dot = false;
        while idx < bytes.len() {
            let b = bytes[idx];
            if b.is_ascii_digit() {
                saw_digit = true;
                idx += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                idx += 1;
            } else {
                break;
            }
        }
        if !saw_digit {
            return Err(DecodeError::Syntax {
                line: line_no,
                reason: format!("address {letter} is missing a numeric value"),
            });
        }
        let num_str = &trimmed[num_start..idx];
        let raw_num: f64 = num_str.parse().map_err(|_| DecodeError::Syntax {
            line: line_no,
            reason: format!("invalid number {num_str:?} on address {letter}"),
        })?;
        if !raw_num.is_finite() {
            return Err(DecodeError::Syntax {
                line: line_no,
                reason: format!("non-finite number on address {letter}"),
            });
        }
        let int_exact = if !saw_dot {
            num_str.parse::<i64>().ok()
        } else {
            None
        };
        words.push(Word {
            letter,
            raw_num,
            int_exact,
            has_point: saw_dot,
        });
    }

    Ok(Some(words))
}

/// Independently decodes posted G-code text into [`DecodedProgram`].
pub fn decode_program(
    compiled: &CompiledManifest,
    nc_text: &str,
) -> Result<DecodedProgram, DecodeError> {
    match compiled.manifest().dialect.family {
        DialectFamily::IsoRs274 => decode_iso_rs274(compiled, nc_text),
    }
}

fn decode_iso_rs274(
    compiled: &CompiledManifest,
    nc_text: &str,
) -> Result<DecodedProgram, DecodeError> {
    let manifest = compiled.manifest();
    let dialect = &manifest.dialect;
    let rotary_letters: Vec<char> = manifest
        .machine_profile
        .rotary
        .iter()
        .map(|r| match r.name.as_str() {
            "A" => Ok('A'),
            "B" => Ok('B'),
            "C" => Ok('C'),
            other => Err(DecodeError::Syntax {
                line: 1,
                reason: format!("unsupported rotary axis name {other:?} for ISO RS-274 decoder"),
            }),
        })
        .collect::<Result<_, _>>()?;

    let program_digest = Digest::of(nc_text.as_bytes());

    let mut distance_mode: Option<DistanceMode> = None;
    let mut metric_units = false;
    let mut xy_plane = false;
    let mut feed_per_minute = false;
    let mut cutter_comp_off = false;
    let mut canned_cycle_off = false;
    let mut work_coord: Option<String> = None;
    let mut motion_mode: Option<MotionMode> = None;
    let mut staged_tool: Option<u32> = None;
    let mut active_tool: Option<u32> = None;
    let mut length_offset = LengthOffset::both(Offset::NotSaid);
    let mut staged_rpm: Option<f64> = None;
    let mut spindle = SpindleState::Stopped;
    let mut active_feed_mm_min: Option<f64> = None;
    let mut program_ended = false;
    // Whether the last motion was the retract to the safe machine Z, which
    // a spindle stop, a tool change and the end need.
    let mut retracted = false;
    let safe_z = compiled.safe_retract_machine_z_mm();
    let safe_z_tol = 0.5 * 10_f64.powi(-i32::from(dialect.linear_decimals)) + 1e-9;
    let z_index = compiled.safe_retract_z_index();
    let mut approach = Approach::Done;

    let mut current_tip_and_joints: Option<(Vec3, JointPose)> = None;
    let mut segments: Vec<DecodedToolSegment> = Vec::new();
    let mut global_move_index = 0usize;

    let rotary_tol = 0.5 * 10_f64.powi(-i32::from(dialect.rotary_decimals)) + 1e-6;

    // This decoder reads X, Y and Z as the part tip shifted by the work
    // coordinate, which is what a controller does with no rotation,
    // tilted-plane or tool-centre-point mode. That reading is only true while
    // the part's axes are the machine's: refuse a turned work offset here,
    // and a rotary away from zero at each solved pose below.
    let offset = &manifest.work_offset;
    let leans = |axis: Vec3, expected: Vec3| {
        let norm = axis.norm();
        !(norm.is_finite() && norm > 0.0)
            || (axis.0 / norm - expected.0).abs() > 1e-6
            || (axis.1 / norm - expected.1).abs() > 1e-6
            || (axis.2 / norm - expected.2).abs() > 1e-6
    };
    if leans(offset.x_axis, Vec3(1.0, 0.0, 0.0)) || leans(offset.z_axis, Vec3(0.0, 0.0, 1.0)) {
        return Err(DecodeError::TurnedFrame {
            line: 1,
            reason: format!(
                "the work offset turns the part's axes (x_axis {:?}, z_axis {:?}); an ISO RS-274 \
                 program with no rotation command cannot be read against it",
                offset.x_axis, offset.z_axis
            ),
        });
    }
    let axes = AxisModel::new(manifest).map_err(|reason| DecodeError::Axes { line: 1, reason })?;
    // Every rotary word must put its axis at 0, and with every rotary at 0
    // the tool must point along the job's tool axis.
    let axis_off = leans(manifest.tool_axis_part, axes.tool_axis);
    let rotaries_at_zero = |line: usize, words: &[Option<f64>]| -> Result<(), DecodeError> {
        for (letter, angle) in rotary_letters.iter().zip(words) {
            if let Some(angle) = angle.filter(|angle| angle.abs() > rotary_tol) {
                return Err(DecodeError::TurnedFrame {
                    line,
                    reason: format!(
                        "this pose needs rotary {letter} at {angle} degrees; with no rotation, \
                         tilted-plane or tool-centre-point mode the controller reads X, Y and Z \
                         as a plain shift, so every rotary must stay at 0"
                    ),
                });
            }
        }
        if axis_off {
            return Err(DecodeError::TurnedFrame {
                line,
                reason: format!(
                    "with every rotary at 0 the tool points along {:?}, not the job's tool axis \
                     {:?}; with no rotation, tilted-plane or tool-centre-point mode every rotary \
                     must stay at 0, so no pose of this program has that axis",
                    axes.tool_axis, manifest.tool_axis_part
                ),
            });
        }
        Ok(())
    };

    // Only a CR that ends a CRLF pair is dropped: a bare CR, including one at
    // the end of the file, stays in the line and is refused as a syntax error.
    let last_line = nc_text.split('\n').count() - 1;
    for (idx, raw_line) in nc_text.split('\n').enumerate() {
        let line_text = if idx < last_line {
            raw_line.strip_suffix('\r').unwrap_or(raw_line)
        } else {
            raw_line
        };
        let line_no = idx + 1;
        let Some(words) = lex_line(line_no, line_text)? else {
            continue;
        };
        if words.is_empty() {
            // '%' tape delimiter line
            continue;
        }
        if program_ended {
            return Err(DecodeError::ModalState {
                line: line_no,
                reason: "executable G-code block appears after program end (M30/M02)".into(),
            });
        }

        let mut block_motion_group: Option<MotionMode> = None;
        let mut block_distance_group: Option<DistanceMode> = None;
        let mut block_wcs_group: Option<String> = None;
        let mut block_tlc_group: Option<bool> = None; // Some(true)=G43, Some(false)=G49
        let mut block_h_word: Option<u32> = None;
        let mut block_t_word: Option<u32> = None;
        let mut block_s_word: Option<f64> = None;
        let mut block_f_word: Option<f64> = None;
        let mut block_tool_change = false;
        let mut block_spindle_cmd: Option<bool> = None; // Some(true)=M03, Some(false)=M05
        let mut block_end_cmd = false;
        let mut block_machine_coords = false; // G53, this block only

        let mut x_val: Option<f64> = None;
        let mut y_val: Option<f64> = None;
        let mut z_val: Option<f64> = None;
        let mut rot_vals: Vec<Option<f64>> = vec![None; rotary_letters.len()];

        for word in words {
            // Many controls read a position or feed with no decimal point in
            // their smallest unit: X46 is then 0.046 mm.
            if !word.has_point
                && (matches!(word.letter, 'X' | 'Y' | 'Z' | 'F')
                    || rotary_letters.contains(&word.letter))
            {
                return Err(DecodeError::Syntax {
                    line: line_no,
                    reason: format!(
                        "{}{} has no decimal point, and many controls then read it in their \
                         smallest unit",
                        word.letter, word.raw_num
                    ),
                });
            }
            match word.letter {
                'N' => {
                    if word.int_exact.is_none_or(|n| n < 0) {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "block number N must be a non-negative integer".into(),
                        });
                    }
                }
                'G' => {
                    let code = word.int_exact.ok_or_else(|| DecodeError::UnsupportedCode {
                        line: line_no,
                        code: format!("G{}", word.raw_num),
                    })?;
                    match code {
                        0 => {
                            if block_motion_group.replace(MotionMode::Rapid).is_some() {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "multiple motion-group G-codes (G00/G01)".into(),
                                });
                            }
                        }
                        1 => {
                            if block_motion_group.replace(MotionMode::Feed).is_some() {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "multiple motion-group G-codes (G00/G01)".into(),
                                });
                            }
                        }
                        17 => xy_plane = true,
                        21 => metric_units = true,
                        40 => cutter_comp_off = true,
                        43 => {
                            if !dialect.use_tool_length_comp {
                                return Err(DecodeError::ModalState {
                                    line: line_no,
                                    reason: "G43 used when dialect declares use_tool_length_comp = false".into(),
                                });
                            }
                            if block_tlc_group.replace(true).is_some() {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "G43 and G49 on same block".into(),
                                });
                            }
                        }
                        49 => {
                            if block_tlc_group.replace(false).is_some() {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "G43 and G49 on same block".into(),
                                });
                            }
                        }
                        54..=59 => {
                            let wcs = format!("G{code}");
                            if block_wcs_group.replace(wcs).is_some() {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason:
                                        "multiple work coordinate codes (G54..G59) on same block"
                                            .into(),
                                });
                            }
                        }
                        53 => {
                            if block_machine_coords {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "G53 twice on one block".into(),
                                });
                            }
                            block_machine_coords = true;
                        }
                        80 => canned_cycle_off = true,
                        90 => {
                            if block_distance_group
                                .replace(DistanceMode::Absolute)
                                .is_some()
                            {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "G90 and G91 on same block".into(),
                                });
                            }
                        }
                        91 => {
                            if block_distance_group
                                .replace(DistanceMode::Incremental)
                                .is_some()
                            {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "G90 and G91 on same block".into(),
                                });
                            }
                        }
                        94 => feed_per_minute = true,
                        other => {
                            return Err(DecodeError::UnsupportedCode {
                                line: line_no,
                                code: format!("G{other:02}"),
                            });
                        }
                    }
                }
                'M' => {
                    let code = word.int_exact.ok_or_else(|| DecodeError::UnsupportedCode {
                        line: line_no,
                        code: format!("M{}", word.raw_num),
                    })?;
                    match code {
                        3 => {
                            if block_spindle_cmd.replace(true).is_some() {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "conflicting spindle M-codes on same block".into(),
                                });
                            }
                        }
                        5 => {
                            if block_spindle_cmd.replace(false).is_some() {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "conflicting spindle M-codes on same block".into(),
                                });
                            }
                        }
                        6 => {
                            if block_tool_change || block_end_cmd {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "conflicting M06 / program-end on same block".into(),
                                });
                            }
                            block_tool_change = true;
                        }
                        2 | 30 => {
                            if block_end_cmd || block_tool_change {
                                return Err(DecodeError::ModalConflict {
                                    line: line_no,
                                    reason: "conflicting program-end M-codes on same block".into(),
                                });
                            }
                            block_end_cmd = true;
                        }
                        other => {
                            return Err(DecodeError::UnsupportedCode {
                                line: line_no,
                                code: format!("M{other:02}"),
                            });
                        }
                    }
                }
                'T' => {
                    let t = word
                        .int_exact
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|&v| v >= 1)
                        .ok_or_else(|| DecodeError::Syntax {
                            line: line_no,
                            reason: "T word must be a positive integer".into(),
                        })?;
                    if block_t_word.replace(t).is_some() {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "duplicate T word on block".into(),
                        });
                    }
                }
                'H' => {
                    let h = word
                        .int_exact
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|&v| v >= 1)
                        .ok_or_else(|| DecodeError::Syntax {
                            line: line_no,
                            reason: "H word must be a positive integer".into(),
                        })?;
                    if block_h_word.replace(h).is_some() {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "duplicate H word on block".into(),
                        });
                    }
                }
                'S' => {
                    if word.raw_num < 0.0 || block_s_word.replace(word.raw_num).is_some() {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "invalid or duplicate S spindle word".into(),
                        });
                    }
                }
                'F' => {
                    if word.raw_num <= 0.0 || block_f_word.replace(word.raw_num).is_some() {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "F feed word must be positive and non-duplicate".into(),
                        });
                    }
                }
                'X' => {
                    if x_val.replace(word.raw_num).is_some() {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "duplicate X coordinate on block".into(),
                        });
                    }
                }
                'Y' => {
                    if y_val.replace(word.raw_num).is_some() {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "duplicate Y coordinate on block".into(),
                        });
                    }
                }
                'Z' => {
                    if z_val.replace(word.raw_num).is_some() {
                        return Err(DecodeError::Syntax {
                            line: line_no,
                            reason: "duplicate Z coordinate on block".into(),
                        });
                    }
                }
                other => {
                    if let Some(rot_idx) = rotary_letters.iter().position(|&c| c == other) {
                        if rot_vals[rot_idx].replace(word.raw_num).is_some() {
                            return Err(DecodeError::Syntax {
                                line: line_no,
                                reason: format!("duplicate rotary coordinate {other} on block"),
                            });
                        }
                    } else {
                        return Err(DecodeError::UnsupportedCode {
                            line: line_no,
                            code: other.to_string(),
                        });
                    }
                }
            }
        }

        // A spindle stop, a tool change and the program end each need the
        // retract to the safe machine Z just before them.
        let needs_retract = if block_tool_change {
            Some("M06")
        } else if block_end_cmd {
            Some("the program end")
        } else if block_spindle_cmd == Some(false) {
            Some("M05")
        } else {
            None
        };
        if let (Some(word), false) = (needs_retract, retracted) {
            return Err(DecodeError::MissingRetract {
                line: line_no,
                word,
            });
        }
        if (block_tool_change || block_end_cmd)
            && matches!(approach, Approach::AtSafeZ | Approach::OverHome { .. })
        {
            return Err(DecodeError::Approach {
                line: line_no,
                reason: "a tool change or the end comes before the approach after the last tool \
                         change reached home"
                    .into(),
            });
        }

        let block_sets_wcs = block_wcs_group.is_some();

        // Apply modal updates in standard RS-274 execution order.
        if let Some(d) = block_distance_group {
            distance_mode = Some(d);
        }
        if let Some(wcs) = block_wcs_group {
            work_coord = Some(wcs);
        }
        if let Some(m) = block_motion_group {
            motion_mode = Some(m);
        }
        if let Some(t) = block_t_word {
            if compiled.tool_by_number(t).is_none() {
                return Err(DecodeError::UnknownTool {
                    line: line_no,
                    tool_number: t,
                });
            }
            staged_tool = Some(t);
        }
        if let Some(s) = block_s_word {
            staged_rpm = Some(s);
            if let SpindleState::Cw { .. } = spindle {
                if s <= 0.0 {
                    return Err(DecodeError::ModalState {
                        line: line_no,
                        reason: "S0 while spindle is running M03; use M05 to stop spindle".into(),
                    });
                }
                spindle = SpindleState::Cw { rpm: s };
            }
        }
        if let Some(f) = block_f_word {
            active_feed_mm_min = Some(f);
        }

        let has_coords = x_val.is_some()
            || y_val.is_some()
            || z_val.is_some()
            || rot_vals.iter().any(Option::is_some);

        if block_tool_change {
            if has_coords {
                return Err(DecodeError::ModalState {
                    line: line_no,
                    reason: "axis motion words are forbidden on an M06 tool-change block".into(),
                });
            }
            if spindle != SpindleState::Stopped {
                return Err(DecodeError::ModalState {
                    line: line_no,
                    reason: "spindle must be stopped (M05) before M06 tool change".into(),
                });
            }
            let next_tool = staged_tool.ok_or_else(|| DecodeError::ModalState {
                line: line_no,
                reason: "M06 without a staged T<n> tool number".into(),
            })?;
            active_tool = Some(next_tool);
            current_tip_and_joints = None;
            approach = Approach::AfterChange;
            // What a tool change macro leaves in force is not known, so the
            // program must say all of it again before it moves the axes.
            length_offset = length_offset.may_be_cancelled();
            distance_mode = None;
            metric_units = false;
            xy_plane = false;
            feed_per_minute = false;
            cutter_comp_off = false;
            canned_cycle_off = false;
            work_coord = None;
            motion_mode = None;
            active_feed_mm_min = None;
        }

        if let Some(tlc_on) = block_tlc_group {
            let refuse = |reason: &str| DecodeError::ModalState {
                line: line_no,
                reason: reason.to_owned(),
            };
            if tlc_on {
                let h_code = block_h_word
                    .ok_or_else(|| refuse("G43 requires an explicit H<n> offset number"))?;
                if z_val.is_none() || distance_mode != Some(DistanceMode::Absolute) {
                    return Err(refuse(
                        "G43 is read only on a G90 block with a Z word: with none, some controls \
                         move Z by the offset at once",
                    ));
                }
                length_offset = LengthOffset::both(Offset::H(h_code));
            } else {
                if !block_machine_coords {
                    return Err(refuse(
                        "G49 is read only on a G53 G00 Z block: anywhere else some controls move \
                         Z by the tool length at once",
                    ));
                }
                length_offset = LengthOffset::both(Offset::Off);
            }
        } else if block_h_word.is_some() {
            return Err(DecodeError::ModalState {
                line: line_no,
                reason: "H word without G43 on block".into(),
            });
        }

        if let Some(spin_on) = block_spindle_cmd {
            if spin_on {
                let rpm =
                    staged_rpm
                        .filter(|&r| r > 0.0)
                        .ok_or_else(|| DecodeError::ModalState {
                            line: line_no,
                            reason: "M03 requires a positive S spindle speed".into(),
                        })?;
                spindle = SpindleState::Cw { rpm };
            } else {
                spindle = SpindleState::Stopped;
            }
        }

        if block_machine_coords {
            // Only the retract is read: G53 G00 Z at the declared safe
            // machine Z, alone on its block. G53 holds for this block only.
            let refuse = |reason: &str| DecodeError::Retract {
                line: line_no,
                reason: reason.to_owned(),
            };
            if block_motion_group != Some(MotionMode::Rapid) {
                return Err(refuse("G53 is read only with G00 on the same block"));
            }
            if x_val.is_some()
                || y_val.is_some()
                || rot_vals.iter().any(Option::is_some)
                || block_tool_change
                || block_end_cmd
                || block_spindle_cmd.is_some()
                || block_tlc_group == Some(true)
                || block_t_word.is_some()
                || block_s_word.is_some()
                || block_f_word.is_some()
                || block_sets_wcs
            {
                return Err(refuse(
                    "G53 G00 is read only as the retract, with a Z word and at most G49",
                ));
            }
            let Some(z) = z_val else {
                return Err(refuse("G53 G00 without a Z word"));
            };
            if !metric_units || distance_mode != Some(DistanceMode::Absolute) {
                return Err(refuse("G53 needs G21 and G90 in force"));
            }
            if (z - safe_z).abs() > safe_z_tol {
                return Err(DecodeError::Retract {
                    line: line_no,
                    reason: format!(
                        "G53 G00 Z{z} is not the declared safe machine Z {safe_z}, the only \
                         machine position this program may command"
                    ),
                });
            }
            if let (Some((prev_tip, prev_joints)), Some(tool_no)) =
                (&current_tip_and_joints, active_tool)
            {
                let tool = compiled
                    .tool_by_number(tool_no)
                    .ok_or(DecodeError::UnknownTool {
                        line: line_no,
                        tool_number: tool_no,
                    })?;
                let mut end = prev_joints.clone();
                if let Some(slot) = end.linear_mm.get_mut(z_index) {
                    *slot = z;
                }
                let end_tip = axes.tip(&end, AxisModel::gauge(&tool.declaration));
                if moves_between(prev_joints, &end) {
                    let duration_s = axes.seconds(prev_joints, &end, None).map_err(|reason| {
                        DecodeError::Axes {
                            line: line_no,
                            reason,
                        }
                    })?;
                    let spindle_rpm = match spindle {
                        SpindleState::Cw { rpm } => rpm,
                        SpindleState::Stopped => 0.0,
                    };
                    let seg = segments.last_mut().ok_or_else(|| DecodeError::ModalState {
                        line: line_no,
                        reason: "internal decoder error: missing active tool segment".into(),
                    })?;
                    seg.moves.push(DecodedMove {
                        global_index: global_move_index,
                        source_line: line_no,
                        tool_number: tool_no,
                        spindle_rpm,
                        is_rapid: true,
                        feed_mm_min: None,
                        start_part_tip_mm: *prev_tip,
                        end_part_tip_mm: end_tip,
                        start_joints: prev_joints.clone(),
                        end_joints: end.clone(),
                        duration_s,
                        machine_retract: true,
                    });
                    global_move_index += 1;
                }
                current_tip_and_joints = Some((end_tip, end));
            }
            // From an unknown position (the program start, or straight after a
            // tool change) the retract is read but makes no move: where it
            // starts is not known. After a tool change it starts the approach.
            if approach == Approach::AfterChange {
                approach = Approach::AtSafeZ;
            }
            if block_tlc_group.is_none() {
                length_offset = length_offset.may_be_cancelled();
            }
            retracted = true;
        } else if has_coords {
            retracted = false;
            if block_end_cmd {
                return Err(DecodeError::ModalState {
                    line: line_no,
                    reason: "axis motion words on M30/M02 program-end block".into(),
                });
            }
            if !metric_units || !xy_plane || !cutter_comp_off || !canned_cycle_off {
                return Err(DecodeError::ModalState {
                    line: line_no,
                    reason: "safe modal preamble (G21 G17 G40 G80) must be active before motion"
                        .into(),
                });
            }
            let dist = distance_mode.ok_or_else(|| DecodeError::ModalState {
                line: line_no,
                reason: "distance mode (G90/G91) must be set before motion".into(),
            })?;
            if work_coord.as_deref() != Some(dialect.work_coordinate_code.as_str()) {
                return Err(DecodeError::ModalState {
                    line: line_no,
                    reason: format!(
                        "active work coordinate {:?} does not match manifest {:?}",
                        work_coord, dialect.work_coordinate_code
                    ),
                });
            }
            let mode = motion_mode.ok_or_else(|| DecodeError::ModalState {
                line: line_no,
                reason: "motion mode (G00/G01) must be active before coordinate words".into(),
            })?;
            let tool_no = active_tool.ok_or_else(|| DecodeError::ModalState {
                line: line_no,
                reason: "tool must be loaded via T<n> M06 before motion".into(),
            })?;
            // The tool length offset must be the same on every control, and
            // the tool's own on a block that moves Z.
            let check_offset = || {
                let refuse = |reason: String| DecodeError::ModalState {
                    line: line_no,
                    reason,
                };
                let offset = length_offset.agreed().map_err(refuse)?;
                let wanted = if dialect.use_tool_length_comp {
                    Offset::H(tool_no)
                } else {
                    Offset::Off
                };
                if z_val.is_some() && offset != wanted {
                    return Err(refuse(format!(
                        "a Z word for tool T{tool_no} needs tool length offset {wanted} (G43 H), \
                         and the one in force is {offset}"
                    )));
                }
                Ok(())
            };
            let tool = compiled
                .tool_by_number(tool_no)
                .ok_or(DecodeError::UnknownTool {
                    line: line_no,
                    tool_number: tool_no,
                })?;

            match &current_tip_and_joints {
                None => {
                    let refuse = |reason: String| DecodeError::Approach {
                        line: line_no,
                        reason,
                    };
                    if dist != DistanceMode::Absolute || mode != MotionMode::Rapid {
                        return Err(refuse(
                            "each move of the approach after a tool change must be absolute \
                             G90 G00"
                                .into(),
                        ));
                    }
                    match &approach {
                        Approach::Done | Approach::AfterChange => {
                            return Err(refuse(format!(
                                "after a tool change the first move must be G53 G00 Z{safe_z}, \
                                 to the safe machine Z from wherever the change left the spindle"
                            )));
                        }
                        Approach::AtSafeZ => {
                            // Across to over home at the safe machine Z.
                            let (Some(x), Some(y), None) = (x_val, y_val, z_val) else {
                                return Err(refuse(
                                    "after G53 G00 Z the approach must be G00 with X and Y and \
                                     no Z, across to over home at the safe machine Z"
                                        .into(),
                                ));
                            };
                            if rot_vals.iter().any(Option::is_none) {
                                return Err(refuse(
                                    "the approach over home must give every rotary axis".into(),
                                ));
                            }
                            check_offset()?;
                            rotaries_at_zero(line_no, &rot_vals)?;
                            let gauge = AxisModel::gauge(&tool.declaration);
                            let mut at_safe = JointPose {
                                linear_mm: [0.0; 3],
                                rotary_deg: vec![0.0; rot_vals.len()],
                            };
                            if let Some(z) = at_safe.linear_mm.get_mut(z_index) {
                                *z = safe_z;
                            }
                            let tip = Vec3(x, y, axes.tip(&at_safe, gauge).2);
                            let solved =
                                axes.joints(tip, gauge)
                                    .map_err(|reason| DecodeError::Axes {
                                        line: line_no,
                                        reason,
                                    })?;
                            let solved_z = solved.linear_mm.get(z_index).copied();
                            if solved_z.is_none_or(|z| (z - safe_z).abs() > safe_z_tol) {
                                return Err(refuse(
                                    "X and Y move the tool along Z here, so the approach over \
                                     home cannot stay at the safe machine Z"
                                        .into(),
                                ));
                            }
                            approach = Approach::OverHome {
                                tip,
                                joints: solved,
                            };
                        }
                        Approach::OverHome {
                            tip: over_tip,
                            joints: over_joints,
                        } => {
                            // Straight down to home: the operation starts there.
                            let (None, None, Some(z)) = (x_val, y_val, z_val) else {
                                return Err(refuse(
                                    "over home the approach must go straight down with G00 Z \
                                     and no other axis"
                                        .into(),
                                ));
                            };
                            if rot_vals.iter().any(Option::is_some) {
                                return Err(refuse(
                                    "over home the approach must go straight down with G00 Z \
                                     and no other axis"
                                        .into(),
                                ));
                            }
                            check_offset()?;
                            let tip = Vec3(over_tip.0, over_tip.1, z);
                            let solved = axes
                                .joints(tip, AxisModel::gauge(&tool.declaration))
                                .map_err(|reason| DecodeError::Axes {
                                    line: line_no,
                                    reason,
                                })?;
                            let others_move = solved
                                .linear_mm
                                .iter()
                                .zip(&over_joints.linear_mm)
                                .enumerate()
                                .any(|(i, (a, b))| i != z_index && (a - b).abs() > safe_z_tol);
                            if others_move {
                                return Err(refuse(
                                    "the descent to home moves an axis other than Z".into(),
                                ));
                            }
                            let seg_idx = segments.len();
                            segments.push(DecodedToolSegment {
                                segment_index: seg_idx,
                                tool_number: tool_no,
                                home_joints: solved.clone(),
                                moves: Vec::new(),
                            });
                            current_tip_and_joints = Some((tip, solved));
                            approach = Approach::Done;
                        }
                    }
                }
                Some((prev_tip, prev_joints)) => {
                    check_offset()?;
                    let next_tip = match dist {
                        DistanceMode::Absolute => Vec3(
                            x_val.unwrap_or(prev_tip.0),
                            y_val.unwrap_or(prev_tip.1),
                            z_val.unwrap_or(prev_tip.2),
                        ),
                        DistanceMode::Incremental => Vec3(
                            prev_tip.0 + x_val.unwrap_or(0.0),
                            prev_tip.1 + y_val.unwrap_or(0.0),
                            prev_tip.2 + z_val.unwrap_or(0.0),
                        ),
                    };

                    let spindle_rpm = match (mode, spindle) {
                        (MotionMode::Feed, SpindleState::Stopped) => {
                            return Err(DecodeError::ModalState {
                                line: line_no,
                                reason: "G01 cutting move with spindle stopped (M05)".into(),
                            });
                        }
                        (MotionMode::Feed, SpindleState::Cw { rpm }) => {
                            if !feed_per_minute {
                                return Err(DecodeError::ModalState {
                                    line: line_no,
                                    reason: "G94 feed-per-minute mode must be active before G01"
                                        .into(),
                                });
                            }
                            rpm
                        }
                        (MotionMode::Rapid, SpindleState::Cw { rpm }) => rpm,
                        (MotionMode::Rapid, SpindleState::Stopped) => 0.0,
                    };

                    let feed_for_move = match mode {
                        MotionMode::Rapid => None,
                        MotionMode::Feed => {
                            let f = active_feed_mm_min.ok_or_else(|| DecodeError::ModalState {
                                line: line_no,
                                reason: "G01 move without an active F feed rate".into(),
                            })?;
                            Some(f)
                        }
                    };

                    // Every rotary stands at 0, so an incremental rotary
                    // word is the angle it goes to.
                    rotaries_at_zero(line_no, &rot_vals)?;
                    let axes_error = |reason: String| DecodeError::Axes {
                        line: line_no,
                        reason,
                    };
                    let solved = axes
                        .joints(next_tip, AxisModel::gauge(&tool.declaration))
                        .map_err(axes_error)?;

                    if moves_between(prev_joints, &solved) {
                        let duration_s = axes
                            .seconds(prev_joints, &solved, feed_for_move)
                            .map_err(axes_error)?;

                        let seg = segments.last_mut().ok_or_else(|| DecodeError::ModalState {
                            line: line_no,
                            reason: "internal decoder error: missing active tool segment".into(),
                        })?;
                        seg.moves.push(DecodedMove {
                            global_index: global_move_index,
                            source_line: line_no,
                            tool_number: tool_no,
                            spindle_rpm,
                            is_rapid: mode == MotionMode::Rapid,
                            feed_mm_min: feed_for_move,
                            start_part_tip_mm: *prev_tip,
                            end_part_tip_mm: next_tip,
                            start_joints: prev_joints.clone(),
                            end_joints: solved.clone(),
                            duration_s,
                            machine_retract: false,
                        });
                        global_move_index += 1;
                    }
                    current_tip_and_joints = Some((next_tip, solved));
                }
            }
        }

        if block_end_cmd {
            program_ended = true;
        }
    }

    if !program_ended {
        return Err(DecodeError::MissingProgramEnd);
    }
    if global_move_index == 0 {
        return Err(DecodeError::EmptyProgram);
    }

    Ok(DecodedProgram {
        manifest_digest: compiled.digest().clone(),
        program_digest,
        total_moves: global_move_index,
        segments,
    })
}

#[derive(Serialize)]
struct AgreementHashPayload<'a> {
    manifest_digest: &'a Digest,
    plan_digest: &'a Digest,
    program_digest: &'a Digest,
    matched: bool,
    max_tip_error_mm: f64,
    max_joint_linear_error_mm: f64,
    max_rotary_error_deg: f64,
    tolerance_floor: ToleranceFloor,
    mismatches: &'a [String],
}

/// Stage 7: Compares independently decoded G-code moves against the planned job
/// within the declared controller decimal quantization floor.
pub fn compare_decoded_to_plan(
    compiled: &CompiledManifest,
    plan: &PlannedJob,
    decoded: &DecodedProgram,
) -> Result<DecodeAgreementReport, DecodeError> {
    if &plan.manifest_digest != compiled.digest() {
        return Err(DecodeError::ManifestMismatch {
            expected: compiled.digest().clone(),
            got: plan.manifest_digest.clone(),
        });
    }
    if &decoded.manifest_digest != compiled.digest() {
        return Err(DecodeError::ManifestMismatch {
            expected: compiled.digest().clone(),
            got: decoded.manifest_digest.clone(),
        });
    }

    let dialect = &compiled.manifest().dialect;
    let floor = compute_tolerance_floor(compiled);
    let feed_tol = 0.5 * 10_f64.powi(-i32::from(dialect.feed_decimals)) + 1e-8;
    let rpm_tol = 0.5 * 10_f64.powi(-i32::from(dialect.spindle_decimals)) + 1e-8;

    let planned_flat: Vec<_> = plan
        .operations
        .iter()
        .flat_map(|op| {
            op.moves
                .iter()
                .map(move |mv| (op.operation_id.as_str(), op.tool_number, op.spindle_rpm, mv))
        })
        .collect();
    let decoded_flat: Vec<_> = decoded.segments.iter().flat_map(|s| &s.moves).collect();

    let mut mismatches = Vec::new();
    let mut max_tip_error_mm = 0.0_f64;
    let mut max_joint_linear_error_mm = 0.0_f64;
    let mut max_rotary_error_deg = 0.0_f64;

    if planned_flat.len() != decoded_flat.len() {
        mismatches.push(format!(
            "move count mismatch: planned {} moves vs decoded {} moves",
            planned_flat.len(),
            decoded_flat.len()
        ));
    }

    for (idx, (&(op_id, p_tool, p_rpm, p_mv), d_mv)) in
        planned_flat.iter().zip(decoded_flat.iter()).enumerate()
    {
        if p_tool != d_mv.tool_number {
            mismatches.push(format!(
                "move {idx} ({op_id}): planned T{p_tool} vs decoded T{} (line {})",
                d_mv.tool_number, d_mv.source_line
            ));
        }
        if p_mv.machine_retract != d_mv.machine_retract {
            mismatches.push(format!(
                "move {idx} ({op_id}): planned machine retract {} vs decoded {} (line {})",
                p_mv.machine_retract, d_mv.machine_retract, d_mv.source_line
            ));
        }
        let expect_rapid = p_mv.kind == PlannedMoveKind::RapidTraverse;
        if expect_rapid != d_mv.is_rapid {
            mismatches.push(format!(
                "move {idx} ({op_id}): planned {:?} vs decoded rapid={} (line {})",
                p_mv.kind, d_mv.is_rapid, d_mv.source_line
            ));
        }
        if !d_mv.is_rapid && (p_rpm - d_mv.spindle_rpm).abs() > rpm_tol {
            mismatches.push(format!(
                "move {idx} ({op_id}): planned S{p_rpm} vs decoded S{} exceeds tolerance {rpm_tol} (line {})",
                d_mv.spindle_rpm, d_mv.source_line
            ));
        }
        if let (Some(pf), Some(df)) = (p_mv.feed_mm_min, d_mv.feed_mm_min) {
            if (pf - df).abs() > feed_tol {
                mismatches.push(format!(
                    "move {idx} ({op_id}): planned F{pf} vs decoded F{df} exceeds tolerance {feed_tol} (line {})",
                    d_mv.source_line
                ));
            }
        }

        let start_tip_err = (p_mv.start_part_tip_mm - d_mv.start_part_tip_mm).norm();
        let end_tip_err = (p_mv.end_part_tip_mm - d_mv.end_part_tip_mm).norm();
        let tip_err = start_tip_err.max(end_tip_err);
        max_tip_error_mm = max_tip_error_mm.max(tip_err);
        if tip_err > floor.program_3d_tip_floor_mm {
            mismatches.push(format!(
                "move {idx} ({op_id}): tip error {tip_err:.6} mm exceeds quantization floor {:.6} mm (line {})",
                floor.program_3d_tip_floor_mm, d_mv.source_line
            ));
        }

        let joint_lin_err = (0..3)
            .map(|i| {
                (p_mv.start_joints.linear_mm[i] - d_mv.start_joints.linear_mm[i])
                    .abs()
                    .max((p_mv.end_joints.linear_mm[i] - d_mv.end_joints.linear_mm[i]).abs())
            })
            .fold(0.0_f64, f64::max);
        max_joint_linear_error_mm = max_joint_linear_error_mm.max(joint_lin_err);
        if joint_lin_err > floor.program_3d_tip_floor_mm {
            mismatches.push(format!(
                "move {idx} ({op_id}): linear joint error {joint_lin_err:.6} mm exceeds floor {:.6} mm (line {})",
                floor.program_3d_tip_floor_mm, d_mv.source_line
            ));
        }

        let rot_err = p_mv
            .end_joints
            .rotary_deg
            .iter()
            .zip(&d_mv.end_joints.rotary_deg)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f64, f64::max);
        max_rotary_error_deg = max_rotary_error_deg.max(rot_err);
        if rot_err > floor.program_rotary_quantization_deg {
            mismatches.push(format!(
                "move {idx} ({op_id}): rotary error {rot_err:.6} deg exceeds floor {:.6} deg (line {})",
                floor.program_rotary_quantization_deg, d_mv.source_line
            ));
        }
    }

    let matched = mismatches.is_empty();
    let payload = AgreementHashPayload {
        manifest_digest: compiled.digest(),
        plan_digest: &plan.plan_digest,
        program_digest: &decoded.program_digest,
        matched,
        max_tip_error_mm,
        max_joint_linear_error_mm,
        max_rotary_error_deg,
        tolerance_floor: floor,
        mismatches: &mismatches,
    };
    let agreement_digest =
        canonical::digest(&payload).map_err(|e| DecodeError::Canonical(e.to_string()))?;

    Ok(DecodeAgreementReport {
        manifest_digest: compiled.digest().clone(),
        plan_digest: plan.plan_digest.clone(),
        program_digest: decoded.program_digest.clone(),
        agreement_digest,
        matched,
        max_tip_error_mm,
        max_joint_linear_error_mm,
        max_rotary_error_deg,
        tolerance_floor: floor,
        mismatches,
    })
}

#[derive(Serialize)]
struct ReverifyHashPayload<'a> {
    manifest_digest: &'a Digest,
    program_digest: &'a Digest,
    stage5_verification_digest: &'a Digest,
    scope: RecordedScope,
    final_stock_volume: RecordedVolumeBounds,
    simulation_completed: bool,
    agreed_with_stage5: bool,
    findings: &'a [CamFinding],
    disagreements: &'a [String],
}

/// Stage 8: Replays the independently decoded G-code motion through stock and
/// collision verification and verifies agreement with Stage 5.
pub fn reverify_decoded(
    compiled: &CompiledManifest,
    plan: &PlannedJob,
    decoded: &DecodedProgram,
    stage5: &VerificationBundle,
) -> Result<ReverificationReport, VerifyError> {
    reverify_decoded_with_grids(compiled, plan, decoded, stage5, None)
}

pub(crate) fn reverify_decoded_with_grids(
    compiled: &CompiledManifest,
    plan: &PlannedJob,
    decoded: &DecodedProgram,
    stage5: &VerificationBundle,
    shared_grids: Option<&crate::manifest::VerificationGrids>,
) -> Result<ReverificationReport, VerifyError> {
    if &plan.manifest_digest != compiled.digest() {
        return Err(VerifyError::ManifestMismatch {
            expected: compiled.digest().clone(),
            got: plan.manifest_digest.clone(),
        });
    }
    if &decoded.manifest_digest != compiled.digest() {
        return Err(VerifyError::ManifestMismatch {
            expected: compiled.digest().clone(),
            got: decoded.manifest_digest.clone(),
        });
    }
    if &stage5.manifest_digest != compiled.digest() {
        return Err(VerifyError::ManifestMismatch {
            expected: compiled.digest().clone(),
            got: stage5.manifest_digest.clone(),
        });
    }

    let manifest = compiled.manifest();
    let decoded_flat: Vec<&DecodedMove> = decoded.segments.iter().flat_map(|s| &s.moves).collect();
    let total_planned: usize = plan.operations.iter().map(|o| o.moves.len()).sum();

    // When move counts match the plan, bind each operation slice to that operation's exact
    // declared CuttingLimits so two operations sharing a tool at different feeds are each
    // checked against their own feed/plunge ceiling. Otherwise fall back to tool-wide limits.
    let mut labels = Vec::new();
    let mut stream = Vec::new();
    // Where each tool change's segment starts in the flat list. An operation
    // starts after a tool change when its first move is one of these; any
    // other start, or a segment with no move, leaves a tool change that no
    // operation would check, so the operations are not aligned.
    let mut segment_starts = Vec::with_capacity(decoded.segments.len());
    let mut flat_at = 0usize;
    for seg in &decoded.segments {
        segment_starts.push((!seg.moves.is_empty()).then_some(flat_at));
        flat_at += seg.moves.len();
    }
    let per_op_aligned = decoded_flat.len() == total_planned && {
        let mut cursor = 0usize;
        let mut op_starts = Vec::with_capacity(plan.operations.len());
        plan.operations.iter().all(|op| {
            let slice = &decoded_flat[cursor..cursor + op.moves.len()];
            op_starts.push(cursor);
            cursor += op.moves.len();
            slice.iter().all(|m| m.tool_number == op.tool_number)
        }) && segment_starts
            .iter()
            .all(|start| start.is_some_and(|start| op_starts.contains(&start)))
    };

    if per_op_aligned {
        for op in &plan.operations {
            labels.push(format!("decoded.{}", op.operation_id));
        }
        let mut cursor = 0usize;
        for (op, label) in plan.operations.iter().zip(&labels) {
            let after_tool_change = segment_starts.contains(&Some(cursor));
            let slice = &decoded_flat[cursor..cursor + op.moves.len()];
            cursor += op.moves.len();
            let home_joints = slice
                .first()
                .map_or(&op.home_joints, |first| &first.start_joints);
            stream.push(StreamOperation {
                label: label.as_str(),
                tool_number: op.tool_number,
                home_joints,
                after_tool_change,
                cutting_limits: Some(CuttingLimits {
                    max_feed_mm_min: op.max_feed_mm_min,
                    max_plunge_mm_min: op.max_plunge_feed_mm_min,
                }),
                moves: slice
                    .iter()
                    .map(|mv| StreamMove {
                        index: mv.global_index,
                        start: &mv.start_joints,
                        end: &mv.end_joints,
                        duration_s: mv.duration_s,
                        kind: mv.kinematics_kind(),
                        mode: mv.kinematics_mode(),
                    })
                    .collect(),
            });
        }
    } else {
        let fallback_limits_for_tool = |tool_number: u32| -> Option<CuttingLimits> {
            let tool = compiled.tool_by_number(tool_number)?;
            let mut max_feed: Option<f64> = None;
            let mut max_plunge: Option<f64> = None;
            for op in &manifest.operations {
                if op.tool_record_id == tool.declaration.record_id {
                    let op_feed = match &op.strategy {
                        crate::manifest::Strategy3Axis::Drill {
                            retract: crate::manifest::DrillRetract::Feed { feed_mm_min },
                            ..
                        } => op.cutting.feed_mm_min.max(*feed_mm_min),
                        _ => op.cutting.feed_mm_min,
                    };
                    max_feed = Some(max_feed.map_or(op_feed, |cur| cur.max(op_feed)));
                    max_plunge = Some(max_plunge.map_or(op.cutting.plunge_feed_mm_min, |cur| {
                        cur.max(op.cutting.plunge_feed_mm_min)
                    }));
                }
            }
            Some(CuttingLimits {
                max_feed_mm_min: max_feed?,
                max_plunge_mm_min: max_plunge?,
            })
        };
        for seg in &decoded.segments {
            labels.push(format!(
                "decoded.segment_{}_T{}",
                seg.segment_index, seg.tool_number
            ));
        }
        for (seg, label) in decoded.segments.iter().zip(&labels) {
            stream.push(StreamOperation {
                label: label.as_str(),
                tool_number: seg.tool_number,
                home_joints: &seg.home_joints,
                after_tool_change: true,
                cutting_limits: fallback_limits_for_tool(seg.tool_number),
                moves: seg
                    .moves
                    .iter()
                    .map(|mv| StreamMove {
                        index: mv.global_index,
                        start: &mv.start_joints,
                        end: &mv.end_joints,
                        duration_s: mv.duration_s,
                        kind: mv.kinematics_kind(),
                        mode: mv.kinematics_mode(),
                    })
                    .collect(),
            });
        }
    }

    let result = verify_operation_stream(
        compiled,
        VerificationStage::Stage8Decoded,
        &stream,
        shared_grids,
    )?;

    let mut disagreements = Vec::new();
    if result.scope != stage5.scope {
        disagreements.push(format!(
            "verification scope changed from {:?} in Stage 5 to {:?} in Stage 8",
            stage5.scope, result.scope
        ));
    }
    if result.simulation_completed != stage5.simulation_completed {
        disagreements.push(format!(
            "simulation_completed changed from {} in Stage 5 to {} in Stage 8",
            stage5.simulation_completed, result.simulation_completed
        ));
    }

    // Compare kinematic/stock finding codes (excluding Stage-5-only cutting-physics analytical checks).
    let kinematic_codes =
        |list: &[CamFinding]| -> Vec<(crate::verify::FindingCode, FindingSeverity)> {
            list.iter()
                .filter(|f| {
                    !matches!(
                        f.code,
                        crate::verify::FindingCode::SpindlePowerExceeded
                            | crate::verify::FindingCode::SpindleTorqueExceeded
                            | crate::verify::FindingCode::ToolDeflectionExceeded
                            | crate::verify::FindingCode::NearOrientationPole
                    )
                })
                .map(|f| (f.code, f.severity))
                .collect()
        };
    let s5_codes = kinematic_codes(&stage5.findings);
    let s8_codes = kinematic_codes(&result.findings);
    if s5_codes != s8_codes {
        disagreements.push(format!(
            "Stage 8 kinematic findings {s8_codes:?} differ from Stage 5 {s5_codes:?}"
        ));
    }

    // Check final stock volume bounds agreement within quantization floor.
    let init_vol = stage5.initial_stock_volume.possible_mm3.max(1.0);
    let floor = compute_tolerance_floor(compiled);
    let rel_tol = (floor.program_3d_tip_floor_mm / floor.target_band_cell_edge_mm.max(1e-6))
        .clamp(1e-4, 0.05);
    let vol_tol_mm3 = init_vol * rel_tol;
    let certain_diff =
        (result.final_stock_volume.certain_mm3 - stage5.final_stock_volume.certain_mm3).abs();
    let possible_diff =
        (result.final_stock_volume.possible_mm3 - stage5.final_stock_volume.possible_mm3).abs();
    if certain_diff > vol_tol_mm3 || possible_diff > vol_tol_mm3 {
        disagreements.push(format!(
            "Stage 8 final stock volume {:?} diverges from Stage 5 {:?} beyond tolerance {vol_tol_mm3:.3} mm^3",
            result.final_stock_volume, stage5.final_stock_volume
        ));
    }

    let agreed_with_stage5 = disagreements.is_empty();
    let payload = ReverifyHashPayload {
        manifest_digest: compiled.digest(),
        program_digest: &decoded.program_digest,
        stage5_verification_digest: &stage5.verification_digest,
        scope: result.scope,
        final_stock_volume: result.final_stock_volume,
        simulation_completed: result.simulation_completed,
        agreed_with_stage5,
        findings: &result.findings,
        disagreements: &disagreements,
    };
    let reverification_digest =
        canonical::digest(&payload).map_err(|e| VerifyError::Canonical(e.to_string()))?;

    Ok(ReverificationReport {
        manifest_digest: compiled.digest().clone(),
        program_digest: decoded.program_digest.clone(),
        stage5_verification_digest: stage5.verification_digest.clone(),
        reverification_digest,
        scope: result.scope,
        final_stock_volume: result.final_stock_volume,
        simulation_completed: result.simulation_completed,
        agreed_with_stage5,
        findings: result.findings,
        disagreements,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    /// Compile refuses these profiles first, so the reader's own refusal is
    /// tested on its axis model.
    #[test]
    fn the_axis_model_refuses_axes_whose_words_mean_other_positions() {
        let sample =
            include_str!("../../harness-cli/tests/fixtures/job-face-plate-typed-tool.json");
        let sample: serde_json::Value = serde_json::from_str(sample).unwrap();
        let manifest = |change: &dyn Fn(&mut JobManifest)| {
            let mut manifest: JobManifest =
                serde_json::from_value(sample["manifest"].clone()).unwrap();
            change(&mut manifest);
            AxisModel::new(&manifest).map(|_| ())
        };
        assert_eq!(manifest(&|_| {}), Ok(()));
        let refused = |change: &dyn Fn(&mut JobManifest), says: &str| {
            let reason = manifest(change).unwrap_err();
            assert!(reason.contains(says), "{reason}");
        };
        refused(
            &|m| m.machine_profile.linear[0].direction = Vec3(1.0, 0.0, 0.0),
            "positive X moves the tool another way",
        );
        refused(
            &|m| {
                let [x, y, _] = &mut m.machine_profile.linear;
                std::mem::swap(&mut x.name, &mut y.name);
            },
            "positive X moves the tool another way",
        );
        refused(
            &|m| m.machine_profile.linear[1].name = "V".into(),
            "no linear axis is named Y",
        );
    }
}
