//! `job.toolpath`: the planned toolpath of one pipeline result, for the
//! Toolpath tab (`docs/21-jobs-and-setup-sheets.md`, the toolpath read).
//!
//! The hub reads the result's stored plan and resolved manifest, each
//! checked against its digest by the artifact store, checks that the plan
//! names this result's manifest and plan digest, and gives a compact view:
//! the stock, the finished part envelope and the fixtures as boxes in part
//! coordinates, and per operation its tool, cutter diameter, heights and
//! moves, with the findings placed on the moves they name. Numbers are the
//! engine's as stored: nothing is planned again. A plan with more than
//! [`MAX_TOOLPATH_MOVES`] moves is refused whole, never cut short.

use serde::Deserialize;
use serde_json::{json, Value};

use super::engine::Stage;
use super::reads::{duration, mm, quantity, ReadEnv};
use super::records::PipelineResult;
use super::stock::CornerBox;
use crate::error::{Error, Result};
use crate::ids::Digest;
use crate::result::ToolResult;

/// The most planned moves the read gives at once, across every operation.
/// Past it the read is refused with a plain message; it never cuts moves off.
pub const MAX_TOOLPATH_MOVES: usize = 20_000;

/// The `format` word of the read.
pub const TOOLPATH_FORMAT: &str = "lightspeed-toolpath-1";

/// The frame every position in the read is in.
pub const FRAME_TEXT: &str = "Part coordinates in millimetres, as the plan stores the tool tip: X and Y across the part, Z along the tool axis, up away from the part.";

#[derive(Deserialize)]
struct PlanView {
    manifest_digest: Digest,
    plan_digest: Digest,
    estimated_cycle_time_s: f64,
    operations: Vec<OperationView>,
}

#[derive(Deserialize)]
struct OperationView {
    operation_id: String,
    tool_record_id: String,
    tool_number: u32,
    spindle_rpm: f64,
    max_feed_mm_min: f64,
    max_plunge_feed_mm_min: f64,
    moves: Vec<MoveView>,
}

#[derive(Deserialize)]
struct MoveView {
    index: u64,
    kind: MoveKind,
    start_part_tip_mm: [f64; 3],
    end_part_tip_mm: [f64; 3],
    #[serde(default)]
    feed_mm_min: Option<f64>,
    duration_s: f64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MoveKind {
    RapidTraverse,
    FeedCut,
}

impl MoveKind {
    fn word(self) -> &'static str {
        match self {
            Self::RapidTraverse => "rapid",
            Self::FeedCut => "feed",
        }
    }
}

/// An axis-aligned box in part coordinates.
fn bounds(min: [f64; 3], max: [f64; 3]) -> Value {
    json!({"min": min, "max": max})
}

/// A `[min, max]` corner pair as the manifest declares it.
fn corners(value: &Value) -> Option<([f64; 3], [f64; 3])> {
    let pair: [[f64; 3]; 2] = serde_json::from_value(value.clone()).ok()?;
    Some((pair[0], pair[1]))
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite())
}

fn vector(value: &Value) -> Option<[f64; 3]> {
    serde_json::from_value(value.clone()).ok()
}

/// The axis-aligned bounding box of a round bar: the segment between its
/// end centres, widened on each axis by the radius times the sine of the
/// angle between that axis and the bar's axis.
fn round_bar_bounds(shape: &Value, extent: &str) -> Option<([f64; 3], [f64; 3])> {
    let origin = vector(&shape["origin_mm"])?;
    let axis = vector(&shape["axis"])?;
    let length = axis.iter().map(|a| a * a).sum::<f64>().sqrt();
    if !(length.is_finite() && length > 0.0) {
        return None;
    }
    let unit = axis.map(|a| a / length);
    let ext = &shape[extent];
    let (from, to, radius) = (
        number(&ext["min_axial_mm"])?,
        number(&ext["max_axial_mm"])?,
        number(&ext["radius_mm"])?,
    );
    let mut min = [0.0; 3];
    let mut max = [0.0; 3];
    for i in 0..3 {
        let a = origin[i] + unit[i] * from;
        let b = origin[i] + unit[i] * to;
        let widen = radius * (1.0 - unit[i] * unit[i]).max(0.0).sqrt();
        min[i] = a.min(b) - widen;
        max[i] = a.max(b) + widen;
    }
    Some((min, max))
}

fn stock_value(manifest: &Value) -> Value {
    let stock = &manifest["stock"];
    let shape = &stock["shape"];
    let record = stock["record_id"].clone();
    match shape["kind"].as_str() {
        Some("box") => match (corners(&shape["outer"]), corners(&shape["inner"])) {
            (Some((omin, omax)), Some((imin, imax))) => json!({
                "record_id": record,
                "kind": "box",
                "outer": bounds(omin, omax),
                "inner": bounds(imin, imax),
                "text": "Stock blank: a box. The outer box is the largest the blank may be, the inner box the smallest.",
            }),
            _ => json!({"record_id": record, "kind": "box", "outer": null, "inner": null,
                        "text": "The stock box could not be read from the manifest, so it is not drawn."}),
        },
        Some("round_bar") => match (
            round_bar_bounds(shape, "outer"),
            round_bar_bounds(shape, "inner"),
        ) {
            (Some((omin, omax)), Some((imin, imax))) => json!({
                "record_id": record,
                "kind": "round_bar",
                "outer": bounds(omin, omax),
                "inner": bounds(imin, imax),
                "text": "Stock blank: a round bar, drawn as the box around it.",
            }),
            _ => json!({"record_id": record, "kind": "round_bar", "outer": null, "inner": null,
                        "text": "The round bar could not be read from the manifest, so it is not drawn."}),
        },
        _ => json!({"record_id": record, "kind": null, "outer": null, "inner": null,
                    "text": "The manifest declares no stock shape this read knows, so it is not drawn."}),
    }
}

/// The finished part envelope a resolved manifest declares: its inner and
/// outer boxes as `[min, max]` corners in part coordinates, as the
/// manifest declares them. The gate's part size check reads it from the
/// same place as this read.
pub(crate) fn envelope_corners(manifest: &Value) -> Option<(CornerBox, CornerBox)> {
    let target = &manifest["target"];
    let read = |value: &Value| serde_json::from_value(value.clone()).ok();
    Some((read(&target["inner"])?, read(&target["outer"])?))
}

fn envelope_value(manifest: &Value) -> Value {
    match envelope_corners(manifest) {
        Some(([imin, imax], [omin, omax])) => json!({
            "inner": bounds(imin, imax),
            "outer": bounds(omin, omax),
            "text": "Finished part envelope: the part must hold the inner box and stay inside the outer box.",
        }),
        _ => json!({"inner": null, "outer": null,
                    "text": "The manifest declares no finished part envelope, so none is drawn."}),
    }
}

/// A frame word as people read it.
fn frame_text(frame: &Value) -> String {
    match frame["kind"].as_str() {
        Some("part") => "part".to_owned(),
        Some("machine") => "machine".to_owned(),
        Some("head_linear") => "head (linear axes)".to_owned(),
        Some("table_linear") => "table (linear axes)".to_owned(),
        Some("table_rotary") => format!(
            "rotary table axis {}",
            frame["index"].as_u64().unwrap_or_default()
        ),
        Some("head_rotary") => format!(
            "rotary head axis {}",
            frame["index"].as_u64().unwrap_or_default()
        ),
        _ => "unknown".to_owned(),
    }
}

fn fixtures_value(manifest: &Value) -> Vec<Value> {
    manifest["fixtures"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|fixture| {
            let record = fixture["record_id"].clone();
            let frame = frame_text(&fixture["frame"]);
            let drawn = fixture["frame"]["kind"].as_str() == Some("part");
            match (vector(&fixture["min_mm"]), vector(&fixture["max_mm"])) {
                (Some(min), Some(max)) if drawn => json!({
                    "record_id": record,
                    "frame": frame,
                    "drawn": true,
                    "box": bounds(min, max),
                    "text": "Declared in part coordinates.",
                }),
                _ => json!({
                    "record_id": record,
                    "frame": frame,
                    "drawn": false,
                    "box": null,
                    "text": format!("Declared in the {frame} frame, which moves with the machine, so it is not drawn in part coordinates."),
                }),
            }
        })
        .collect()
}

/// An operation's heights and floor from the manifest, each null where the
/// operation does not declare it.
fn heights_value(operation: Option<&Value>) -> Value {
    let get = |value: &Value| number(value).map_or(Value::Null, mm);
    let Some(operation) = operation else {
        return json!({"clearance": null, "retract": null, "top": null, "bottom": null});
    };
    json!({
        "clearance": get(&operation["heights"]["clearance_z_mm"]),
        "retract": get(&operation["heights"]["retract_z_mm"]),
        "top": get(&operation["heights"]["top_z_mm"]),
        "bottom": get(&operation["strategy"]["bottom_z_mm"]),
    })
}

/// Where a finding sits on the plan: its operation and the move's index in
/// that operation. The finding's stage says how it names the move, never the
/// operation id's text, since an id may itself hold a dot. Stage 5 names the
/// plan's own operation and index. Stage 8 names `decoded.<operation>` and
/// the move's place in the whole decoded program, which follows the plan move
/// for move when the program matched the plan, so the index is counted back
/// into the operation. Any other stage is not placed.
fn place(
    plan: &PlanView,
    stage: &str,
    operation: Option<&str>,
    index: Option<u64>,
) -> Option<(usize, u64)> {
    let (operation, index) = (operation?, index?);
    match stage {
        "stage5_plan" => {
            let at = plan
                .operations
                .iter()
                .position(|op| op.operation_id == operation)?;
            plan.operations[at]
                .moves
                .iter()
                .any(|mv| mv.index == index)
                .then_some((at, index))
        }
        "stage8_decoded" => {
            let decoded = operation.strip_prefix("decoded.")?;
            let mut before = 0u64;
            for (at, op) in plan.operations.iter().enumerate() {
                if op.operation_id == decoded {
                    let local = index.checked_sub(before)?;
                    return op
                        .moves
                        .iter()
                        .any(|mv| mv.index == local)
                        .then_some((at, local));
                }
                before += op.moves.len() as u64;
            }
            None
        }
        _ => None,
    }
}

/// The refusal for a plan over the bound, or None when it fits.
pub fn over_bound(id: &Digest, moves: usize, cap: usize) -> Option<ToolResult> {
    (moves > cap).then(|| {
        ToolResult::refusal(
            format!(
                "Result {id} has {moves} planned moves, more than the {cap} the toolpath read gives at once, so no toolpath is shown. No move was left out of a shown toolpath."
            ),
            "Read the result's numbers on the Run tab instead, or split the job into smaller operations and run it again. Nothing was changed.",
        )
    })
}

fn stopped_answer(id: &Digest, content: &PipelineResult) -> ToolResult {
    let (stage, title, error, engine) = match &content.stopped {
        Some(stopped) => (
            stopped.stage.as_str(),
            stopped.stage.title(),
            Value::from(super::plain::shown(&stopped.error)),
            Value::from(stopped.error.as_str()),
        ),
        None => (
            Stage::Plan.as_str(),
            Stage::Plan.title(),
            Value::Null,
            Value::Null,
        ),
    };
    let text = format!(
        "This result stopped at \"{}\", before the toolpaths were planned, so it has no toolpath.",
        title.to_lowercase()
    );
    ToolResult::success(format!(
        "Result {id} of job {} has no toolpath: it stopped at {stage}, before the toolpaths were planned.",
        content.job
    ))
    .meta("format", TOOLPATH_FORMAT)
    .meta("result", id.as_str())
    .meta("job", content.job.as_str())
    .meta("planned", false)
    .meta("stopped_stage", stage)
    .meta("stopped_stage_title", title)
    .meta("stopped_error", error)
    .meta("stopped_engine_error", engine)
    .meta("text", text)
}

/// `job.toolpath`: the planned toolpath of one result, in part coordinates.
pub fn toolpath(env: &ReadEnv, id: &Digest) -> Result<ToolResult> {
    toolpath_bounded(env, id, MAX_TOOLPATH_MOVES)
}

/// [`toolpath`] with the move bound given, so the bound can be tested.
pub fn toolpath_bounded(env: &ReadEnv, id: &Digest, cap: usize) -> Result<ToolResult> {
    let record = env.state.jobs.result(id)?;
    let content = &record.content;
    let Some(plan_artifact) = content.output(Stage::Plan) else {
        return Ok(stopped_answer(id, content));
    };
    let plan: PlanView = env.read(plan_artifact)?;
    if plan.manifest_digest != content.manifest {
        return Err(Error::invalid(
            "stored plan",
            format!(
                "it names manifest {}, not this result's manifest {}",
                plan.manifest_digest, content.manifest
            ),
        ));
    }
    if content.digests.plan.as_ref() != Some(&plan.plan_digest) {
        return Err(Error::invalid(
            "stored plan",
            format!(
                "its plan digest {} is not the one result {id} recorded",
                plan.plan_digest
            ),
        ));
    }
    let moves: usize = plan.operations.iter().map(|op| op.moves.len()).sum();
    if let Some(refusal) = over_bound(id, moves, cap) {
        return Ok(refusal);
    }
    let manifest: Value = env.read(&content.manifest)?;
    let tools = manifest["tools"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let declared = manifest["operations"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut elapsed = 0.0;
    let operations: Vec<Value> = plan
        .operations
        .iter()
        .map(|op| {
            let diameter = tools
                .iter()
                .find(|tool| tool["record_id"].as_str() == Some(op.tool_record_id.as_str()))
                .and_then(|tool| number(&tool["nominal_diameter_mm"]));
            let start_s = elapsed;
            let moves: Vec<Value> = op
                .moves
                .iter()
                .map(|mv| {
                    elapsed += mv.duration_s;
                    json!({
                        "index": mv.index,
                        "kind": mv.kind.word(),
                        "start": mv.start_part_tip_mm,
                        "end": mv.end_part_tip_mm,
                        "feed_mm_min": mv.feed_mm_min,
                        "duration_s": mv.duration_s,
                    })
                })
                .collect();
            json!({
                "id": op.operation_id,
                "tool_record_id": op.tool_record_id,
                "tool_number": op.tool_number,
                "cutter_diameter": diameter.map_or(Value::Null, mm),
                "spindle_speed": quantity(op.spindle_rpm, "rpm"),
                "max_feed": quantity(op.max_feed_mm_min, "mm/min"),
                "plunge_feed": quantity(op.max_plunge_feed_mm_min, "mm/min"),
                "heights": heights_value(declared.iter().find(|d| d["id"].as_str() == Some(op.operation_id.as_str()))),
                "start_s": start_s,
                "time": duration(elapsed - start_s),
                "moves": moves,
            })
        })
        .collect();
    let summary: Value = env.read(&content.summary)?;
    let details = summary
        .pointer("/reports/finding_details")
        .unwrap_or(&Value::Null);
    let findings: Vec<Value> = content
        .findings
        .iter()
        .map(|finding| {
            let placed = place(
                &plan,
                &finding.stage,
                finding.operation.as_deref(),
                finding.move_index,
            );
            json!({
                "id": finding.id,
                "stage": finding.stage,
                "severity": finding.severity,
                "code": finding.code,
                "operation": finding.operation,
                "move_index": finding.move_index,
                "detail": details.get(finding.id.as_str()).cloned().unwrap_or(Value::Null),
                "placed": placed.map(|(at, index)| json!({
                    "operation": plan.operations[at].operation_id, "move_index": index,
                })),
                "placed_text": match (placed, &finding.operation, finding.move_index) {
                    (Some(_), _, _) => "Marked on the toolpath at the move it names.".to_owned(),
                    (None, Some(_), Some(_)) => "It names a move this plan does not have, so it is not marked.".to_owned(),
                    _ => "It names no single move, so it is not marked.".to_owned(),
                },
            })
        })
        .collect();
    let placed = findings.iter().filter(|f| !f["placed"].is_null()).count();
    Ok(ToolResult::success(format!(
        "Toolpath of result {id} of job {}: {} operations, {moves} moves, {placed} of {} recorded findings marked.",
        content.job,
        operations.len(),
        findings.len()
    ))
    .meta("format", TOOLPATH_FORMAT)
    .meta("result", id.as_str())
    .meta("job", content.job.as_str())
    .meta("planned", true)
    .meta("frame", "part")
    .meta("frame_text", FRAME_TEXT)
    .meta("tool_axis", manifest["tool_axis_part"].clone())
    .meta("plan_digest", plan.plan_digest.as_str())
    .meta("manifest", content.manifest.as_str())
    .meta("stock", stock_value(&manifest))
    .meta("envelope", envelope_value(&manifest))
    .meta("fixtures", fixtures_value(&manifest))
    .meta("operations", operations)
    .meta("move_count", moves)
    .meta("move_cap", cap)
    .meta("cycle_time", duration(plan.estimated_cycle_time_s))
    .meta("moves_time", duration(elapsed))
    .meta("findings", findings)
    .meta(
        "findings_truncated",
        content.finding_counts.total() > content.findings.len() as u64,
    )
    .artifact(plan_artifact.clone())
    .artifact(content.manifest.clone()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn plan(ops: &[(&str, usize)]) -> PlanView {
        PlanView {
            manifest_digest: Digest::of(b"m"),
            plan_digest: Digest::of(b"p"),
            estimated_cycle_time_s: 1.0,
            operations: ops
                .iter()
                .map(|(id, n)| OperationView {
                    operation_id: (*id).to_owned(),
                    tool_record_id: "t".into(),
                    tool_number: 1,
                    spindle_rpm: 1.0,
                    max_feed_mm_min: 1.0,
                    max_plunge_feed_mm_min: 1.0,
                    moves: (0..*n)
                        .map(|index| MoveView {
                            index: index as u64,
                            kind: MoveKind::FeedCut,
                            start_part_tip_mm: [0.0; 3],
                            end_part_tip_mm: [0.0; 3],
                            feed_mm_min: None,
                            duration_s: 0.0,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    const S5: &str = "stage5_plan";
    const S8: &str = "stage8_decoded";

    #[test]
    fn a_stage_5_finding_is_placed_on_its_own_operation_and_index() {
        let plan = plan(&[("a", 3), ("b", 4)]);
        assert_eq!(place(&plan, S5, Some("b"), Some(2)), Some((1, 2)));
        assert_eq!(place(&plan, S5, Some("b"), Some(4)), None);
        assert_eq!(place(&plan, S5, Some("c"), Some(0)), None);
        assert_eq!(place(&plan, S5, Some("a"), None), None);
        assert_eq!(place(&plan, "stage9", Some("a"), Some(0)), None);
    }

    #[test]
    fn a_stage_8_finding_is_counted_back_from_the_whole_program_into_its_operation() {
        let plan = plan(&[("a", 3), ("b", 4)]);
        assert_eq!(place(&plan, S8, Some("decoded.b"), Some(5)), Some((1, 2)));
        assert_eq!(place(&plan, S8, Some("decoded.a"), Some(2)), Some((0, 2)));
        // Index 3 is the first move of b, not of a.
        assert_eq!(place(&plan, S8, Some("decoded.a"), Some(3)), None);
        assert_eq!(place(&plan, S8, Some("decoded.b"), Some(1)), None);
    }

    #[test]
    fn an_operation_id_with_a_dot_is_placed_by_the_findings_stage_not_its_text() {
        let plan = plan(&[("op1", 3), ("decoded.op1", 4)]);
        // Stage 5 names the operation "decoded.op1" itself.
        assert_eq!(place(&plan, S5, Some("decoded.op1"), Some(1)), Some((1, 1)));
        assert_eq!(place(&plan, S5, Some("op1"), Some(1)), Some((0, 1)));
        // Stage 8 names "decoded.decoded.op1" for the operation "decoded.op1".
        assert_eq!(
            place(&plan, S8, Some("decoded.decoded.op1"), Some(4)),
            Some((1, 1))
        );
        assert_eq!(place(&plan, S8, Some("decoded.op1"), Some(1)), Some((0, 1)));
    }

    #[test]
    fn a_plan_over_the_bound_is_refused_whole() {
        let id = Digest::of(b"r");
        assert!(over_bound(&id, 20, 20).is_none());
        let refused = over_bound(&id, 21, 20).unwrap();
        assert!(!refused.ok);
        assert!(refused
            .summary
            .contains("21 planned moves, more than the 20"));
    }

    #[test]
    fn a_round_bar_along_x_is_boxed_by_its_radius_across_y_and_z() {
        let shape = json!({"origin_mm": [0.0, 0.0, 0.0], "axis": [2.0, 0.0, 0.0],
            "outer": {"min_axial_mm": -1.0, "max_axial_mm": 10.0, "radius_mm": 5.0}});
        let (min, max) = round_bar_bounds(&shape, "outer").unwrap();
        assert_eq!(min, [-1.0, -5.0, -5.0]);
        assert_eq!(max, [10.0, 5.0, 5.0]);
    }
}
