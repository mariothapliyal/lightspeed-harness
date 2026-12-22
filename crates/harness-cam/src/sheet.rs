//! The engine part of the setup sheet (`docs/21-jobs-and-setup-sheets.md`):
//! what the person at the machine needs from the manifest and the plan. The
//! stock, the planned work offset, the fixtures in their declared frames, the
//! tools as the engine ran them, and the operations in order with their key
//! settings and times. The hub adds the library and record facts and the hashes.

use harness_core::error::{Error, Result};
use harness_core::ids::Digest;
use harness_core::job::reads::{duration, quantity};
use harness_kinematics::{Side, Vec3};
use serde_json::{json, Value};

use crate::manifest::{
    tool_relative_direction, ControllerDialect, DataSourceKind, DeclaredBodyFrame, DrillRetract,
    FixtureDeclaration, JobManifest, MillingDirection, OperationDeclaration, StockBlankShape,
    Strategy3Axis, ToolDeclaration,
};
use crate::plan::{PlannedJob, PlannedOperation};

const AXES: [&str; 3] = ["X", "Y", "Z"];
/// How close two lengths must be to count as the same point on the sheet.
const SAME_MM: f64 = 1e-9;

/// A number as the sheet prints it: up to three decimals, no trailing zeros.
pub(crate) fn num(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// A number as the program writes it at `decimals`, no trailing zeros.
fn posted(value: f64, decimals: u8) -> String {
    let text = format!("{value:.*}", usize::from(decimals));
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.'),
        false => &text,
    };
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

fn mm(value: f64) -> Value {
    quantity(value, "mm")
}

fn point(value: Vec3) -> [f64; 3] {
    [value.0, value.1, value.2]
}

/// "X 0 Y -12 Z -5 mm".
fn point_text(value: [f64; 3]) -> String {
    format!(
        "X {} Y {} Z {} mm",
        num(value[0]),
        num(value[1]),
        num(value[2])
    )
}

/// "(1, 0, 0)".
fn direction_text(value: Vec3) -> String {
    format!("({}, {}, {})", num(value.0), num(value.1), num(value.2))
}

fn row(label: &str, value: impl Into<String>) -> Value {
    json!({"label": label, "value": value.into()})
}

fn heights_text(z: f64) -> String {
    format!("Z {} mm", num(z))
}

fn source_text(source: DataSourceKind) -> &'static str {
    match source {
        DataSourceKind::MakerData => "Maker data",
        DataSourceKind::MeasuredTrial => "Measured trial",
        DataSourceKind::Inferred => "Inferred",
    }
}

fn direction_word(direction: MillingDirection) -> &'static str {
    match direction {
        MillingDirection::Climb => "Climb",
        MillingDirection::Conventional => "Conventional",
    }
}

fn area_text(min: [f64; 2], max: [f64; 2]) -> String {
    format!(
        "X {} to {}, Y {} to {} mm",
        num(min[0]),
        num(max[0]),
        num(min[1]),
        num(max[1])
    )
}

/// The frame the planned work offset is given in, as a word and in words:
/// the one the setup's gauge line is given in, or the table's at rotary zero.
fn offset_frame(manifest: &JobManifest) -> (&'static str, &'static str) {
    if manifest
        .machine_profile
        .rotary
        .iter()
        .any(|axis| axis.side == Side::Table)
    {
        ("table", "the table's frame at rotary zero")
    } else {
        ("machine", "the machine's frame")
    }
}

/// What ties that frame to the machine. It is not the controller's machine
/// position unless the gauge line is at zero, so the sheet says where it is.
fn frame_note(manifest: &JobManifest) -> String {
    format!(
        "{}, where the gauge line is at {} when every axis reads 0",
        offset_frame(manifest).1,
        point_text(point(manifest.machine_profile.spindle_nose_mm))
    )
}

/// The values the controller's work offset register must hold, so that each
/// programmed position with its tool length offset puts the axes where the
/// plan has them; or why they are not one number per axis.
///
/// With every rotary at zero the tip is at `gauge line - H + q`, for axis
/// positions `q` that move the tool along +X, +Y and +Z, and the part point
/// `p` at `origin + p`. The controller moves to `register + p + H`, so the
/// register is `origin - gauge line` on each axis. With no tool length
/// compensation it moves to `register + p`, so Z holds the one tool's length
/// too.
fn register(manifest: &JobManifest) -> std::result::Result<[f64; 3], String> {
    let origin = point(manifest.work_offset.origin_mm);
    let gauge = point(manifest.machine_profile.spindle_nose_mm);
    let mut values = [0.0; 3];
    for (index, name) in AXES.into_iter().enumerate() {
        let axis = manifest
            .machine_profile
            .linear
            .iter()
            .find(|axis| axis.name == name)
            .ok_or_else(|| format!("the machine profile has no linear axis named {name}"))?;
        let moves = point(tool_relative_direction(axis));
        let along = (0..3).all(|k| {
            let expected = if k == index { 1.0 } else { 0.0 };
            (moves[k] - expected).abs() <= SAME_MM
        });
        if !along {
            return Err(format!(
                "axis {name} moves the tool along {} relative to the work, not +{name}",
                direction_text(tool_relative_direction(axis))
            ));
        }
        values[index] = origin[index] - gauge[index];
    }
    if let Some(tool) = uncompensated(manifest) {
        values[2] += length(tool);
    }
    Ok(values)
}

/// A tool's length as the plan takes it: measured, or declared when it was
/// never measured.
fn length(tool: &ToolDeclaration) -> f64 {
    tool.settings
        .measured_gauge_mm
        .unwrap_or(tool.gauge_length_mm)
}

/// The one tool of a job whose program does not use tool length
/// compensation, or none when it does. Compile refuses a second tool there.
fn uncompensated(manifest: &JobManifest) -> Option<&ToolDeclaration> {
    if manifest.dialect.use_tool_length_comp {
        return None;
    }
    let used = &manifest.operations.first()?.tool_record_id;
    manifest.tools.iter().find(|tool| &tool.record_id == used)
}

/// What the program needs of the controller and the person setting it up,
/// that no other section says: how tool length is taken, the height it
/// retracts to, how rapids are taken to move and where it starts. Rows for
/// the top of the sheet, and lines for the checks at the machine.
fn controller(manifest: &JobManifest) -> Value {
    let dialect = &manifest.dialect;
    let code = &dialect.work_coordinate_code;
    let number = |value: f64| posted(value, dialect.linear_decimals);
    let (length_row, length_check) = match uncompensated(manifest) {
        Some(tool) => (
            format!(
                "NONE. No tool length compensation: set the work offset Z with this tool's tip ({}, station {}). The program has no G43.",
                tool.record_id, tool.tool_number
            ),
            format!(
                "NO TOOL LENGTH COMPENSATION: {code} Z was set with the tip of {}, the tool in the spindle, and set again if that tool was changed or moved in its holder.",
                tool.record_id
            ),
        ),
        None => {
            let mut used: Vec<&ToolDeclaration> = manifest
                .tools
                .iter()
                .filter(|tool| {
                    manifest
                        .operations
                        .iter()
                        .any(|op| op.tool_record_id == tool.record_id)
                })
                .collect();
            used.sort_by_key(|tool| tool.tool_number);
            let offsets: Vec<String> = used
                .iter()
                .map(|tool| {
                    format!(
                        "H{} is {} mm, for {}",
                        tool.tool_number,
                        number(length(tool)),
                        tool.record_id
                    )
                })
                .collect();
            (
                "Compensated: G43 with each tool's own H, the same number as its station".to_owned(),
                format!(
                    "Each tool's length offset is in the controller: {}.",
                    offsets.join("; ")
                ),
            )
        }
    };
    let mut rows = vec![row("Tool length", length_row)];
    if let Some(z) = dialect.safe_retract_machine_z_mm {
        rows.push(row(
            "Safe retract height",
            format!(
                "Machine Z {0} mm. The program's first move is G53 G49 G00 Z{0}, from wherever the spindle stands, and it goes there before every spindle stop, tool change and the end",
                number(z)
            ),
        ));
    }
    rows.push(row(
        "Rapid moves",
        if dialect.rapid_motion.is_independent() {
            "Checked for a controller that moves each axis at its own rate: the tool may pass anywhere in the box between the ends of a G00"
        } else {
            "Checked for a straight line only: the controller must move the axes together in a G00, so they start and stop at once"
        },
    ));
    rows.push(row(
        "Home position",
        format!(
            "{} in part coordinates: after each tool change the tool goes over it at the safe height, then straight down to it",
            point_text(point(manifest.home_position_part_mm))
        ),
    ));
    json!({"rows": rows, "at_the_machine": [length_check]})
}

/// How the program takes one tool's length, as the tools table prints it.
fn length_comp(manifest: &JobManifest, tool: &ToolDeclaration) -> Value {
    if manifest.dialect.use_tool_length_comp {
        json!({
            "used": true,
            "short": format!("G43 H{}", tool.tool_number),
            "text": format!("G43 H{}", tool.tool_number),
        })
    } else {
        json!({
            "used": false,
            "short": "No G43",
            "text": "No tool length compensation: set the work offset Z with this tool's tip",
        })
    }
}

/// The register for the sheet: its values, their words and what they assume.
fn register_value(manifest: &JobManifest) -> Value {
    let dialect = &manifest.dialect;
    let code = &dialect.work_coordinate_code;
    match register(manifest) {
        Ok(values) => {
            let number = |value: f64| posted(value, dialect.linear_decimals);
            let mut text = format!(
                "{code} X {} Y {} Z {} mm",
                number(values[0]),
                number(values[1]),
                number(values[2])
            );
            let tool = match uncompensated(manifest) {
                Some(tool) => {
                    text.push_str(&format!(
                        ", with {} in the spindle, {} mm from the gauge line to its tip",
                        tool.record_id,
                        number(length(tool))
                    ));
                    "the tool in the spindle is the one named, at that length, with no tool length offset in force"
                }
                None => "each tool length offset H is that tool's length from the gauge line to its tip, entered as a positive number",
            };
            json!({
                "code": code,
                "values": values.map(mm),
                "text": text,
                "assumes": format!("The controller reads each axis position as the setup declares its travel; {tool}; and no other shift, such as G52, G92 or an external offset, is in force."),
            })
        }
        Err(why) => json!({
            "code": code,
            "values": null,
            "text": format!("Not given: {why}, so no one number per axis puts the work zero there."),
            "assumes": null,
        }),
    }
}

/// The part frame's axes in the offset's frame: X, Y = Z cross X, and Z.
fn offset_axes(manifest: &JobManifest) -> [Vec3; 3] {
    let unit = |v: Vec3| {
        let norm = v.norm();
        if norm > 0.0 {
            v * norm.recip()
        } else {
            v
        }
    };
    let x = unit(manifest.work_offset.x_axis);
    let z = unit(manifest.work_offset.z_axis);
    let y = unit(z.cross(x));
    [x, y, z]
}

/// A part-frame box in the work offset's frame: the bounds of its eight corners.
fn converted(manifest: &JobManifest, min: Vec3, max: Vec3) -> ([f64; 3], [f64; 3]) {
    let [x, y, z] = offset_axes(manifest);
    let origin = manifest.work_offset.origin_mm;
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for corner in 0..8u8 {
        let pick = |bit: u8, a: f64, b: f64| if corner & bit == 0 { a } else { b };
        let p = Vec3(
            pick(1, min.0, max.0),
            pick(2, min.1, max.1),
            pick(4, min.2, max.2),
        );
        let q = point(origin + x * p.0 + y * p.1 + z * p.2);
        for axis in 0..3 {
            low[axis] = low[axis].min(q[axis]);
            high[axis] = high[axis].max(q[axis]);
        }
    }
    (low, high)
}

fn frame_words(frame: DeclaredBodyFrame) -> (&'static str, String) {
    match frame {
        DeclaredBodyFrame::Machine => ("machine", "Machine".to_owned()),
        DeclaredBodyFrame::Part => ("part", "Part (from the part origin)".to_owned()),
        DeclaredBodyFrame::HeadLinear => ("head_linear", "Head, on the linear axes".to_owned()),
        DeclaredBodyFrame::TableLinear => ("table_linear", "Table, on the linear axes".to_owned()),
        DeclaredBodyFrame::TableRotary { index } => {
            ("table_rotary", format!("Table rotary axis {index}"))
        }
        DeclaredBodyFrame::HeadRotary { index } => {
            ("head_rotary", format!("Head rotary axis {index}"))
        }
    }
}

fn fixture(manifest: &JobManifest, fixture: &FixtureDeclaration) -> Value {
    let (word, text) = frame_words(fixture.frame);
    let (offset_word, offset_text) = offset_frame(manifest);
    let min = point(fixture.min_mm);
    let max = point(fixture.max_mm);
    let (converted, converted_text) = match fixture.frame {
        DeclaredBodyFrame::Part => {
            let (low, high) = converted(manifest, fixture.min_mm, fixture.max_mm);
            (
                json!({
                    "frame": offset_word,
                    "frame_text": offset_text,
                    "min": low.map(mm),
                    "max": high.map(mm),
                    "min_text": point_text(low),
                    "max_text": point_text(high),
                }),
                format!("In {offset_text} through the planned work offset: the bounds of its eight corners."),
            )
        }
        DeclaredBodyFrame::Machine => (
            Value::Null,
            "Given in the machine's frame. Not converted.".to_owned(),
        ),
        _ => (
            Value::Null,
            "Not converted: this frame moves with a machine axis, so its position depends on the move.".to_owned(),
        ),
    };
    json!({
        "record_id": fixture.record_id,
        "frame": word,
        "frame_text": text,
        "min": min.map(mm),
        "max": max.map(mm),
        "min_text": point_text(min),
        "max_text": point_text(max),
        "allow_stock_contact": fixture.allow_stock_contact,
        "contact_text": if fixture.allow_stock_contact {
            "May touch the stock"
        } else {
            "Must not touch the stock"
        },
        "converted": converted,
        "converted_text": converted_text,
    })
}

/// Where the part origin sits on a box of stock, in words, per axis.
fn origin_words(min: [f64; 3], max: [f64; 3]) -> (String, bool) {
    let mut words = Vec::new();
    let mut lower = true;
    for axis in 0..3 {
        let name = AXES[axis];
        let (lo, hi) = (min[axis], max[axis]);
        if lo.abs() <= SAME_MM {
            words.push(format!("minimum {name}"));
        } else {
            lower = false;
            if hi.abs() <= SAME_MM {
                words.push(format!("maximum {name}"));
            } else if (lo + hi).abs() <= SAME_MM {
                words.push(format!("the middle of {name}"));
            } else {
                words.push(format!("{} mm from the stock's minimum {name}", num(-lo)));
            }
        }
    }
    let joined = format!("{}, {} and {}", words[0], words[1], words[2]);
    let text = if lower {
        format!("The part origin (X0 Y0 Z0) is at the stock's lower corner: {joined}.")
    } else {
        format!("The part origin (X0 Y0 Z0) is at {joined}.")
    };
    (text, lower)
}

fn stock(manifest: &JobManifest) -> (Value, Value) {
    let declared = &manifest.stock;
    match &declared.shape {
        StockBlankShape::Box { inner, outer } => {
            let min = point(outer[0]);
            let max = point(outer[1]);
            let size: [f64; 3] = std::array::from_fn(|i| max[i] - min[i]);
            let inner_size: [f64; 3] = std::array::from_fn(|i| {
                let [a, b] = [point(inner[0]), point(inner[1])];
                b[i] - a[i]
            });
            let (origin_text, lower) = origin_words(min, max);
            let size_text = format!(
                "{} by {} by {} mm",
                num(size[0]),
                num(size[1]),
                num(size[2])
            );
            let inner_text = (inner != outer).then(|| {
                format!(
                    "The certain stock is {} by {} by {} mm; the sizes above are the largest the blank may be.",
                    num(inner_size[0]),
                    num(inner_size[1]),
                    num(inner_size[2])
                )
            });
            (
                json!({
                    "record_id": declared.record_id,
                    "shape": "box",
                    "shape_text": "Box",
                    "size": size.map(mm),
                    "size_text": size_text,
                    "inner_text": inner_text,
                    "min": min.map(mm),
                    "max": max.map(mm),
                }),
                json!({
                    "text": origin_text,
                    "at_lower_corner": lower,
                    "from_stock_min": min.map(|lo| mm(-lo)),
                }),
            )
        }
        StockBlankShape::RoundBar {
            origin_mm,
            axis,
            inner,
            outer,
        } => {
            let length = outer.max_axial_mm - outer.min_axial_mm;
            let diameter = 2.0 * outer.radius_mm;
            let inner_text = (inner != outer).then(|| {
                format!(
                    "The certain stock is {} mm across and {} mm long; the sizes above are the largest the bar may be.",
                    num(2.0 * inner.radius_mm),
                    num(inner.max_axial_mm - inner.min_axial_mm)
                )
            });
            (
                json!({
                    "record_id": declared.record_id,
                    "shape": "round_bar",
                    "shape_text": "Round bar",
                    "diameter": mm(diameter),
                    "length": mm(length),
                    "size_text": format!("{} mm across, {} mm long", num(diameter), num(length)),
                    "inner_text": inner_text,
                }),
                json!({
                    "text": format!(
                        "The bar's axis passes through {} in part coordinates, along {}, from {} to {} mm along it.",
                        point_text(point(*origin_mm)),
                        direction_text(*axis),
                        num(outer.min_axial_mm),
                        num(outer.max_axial_mm)
                    ),
                    "at_lower_corner": false,
                    "from_stock_min": Value::Null,
                }),
            )
        }
    }
}

fn operation_time(op: &PlannedOperation) -> f64 {
    op.moves.iter().map(|m| m.duration_s).sum()
}

/// An operation's settings as rows. A speed, a feed and the floor are
/// printed with the decimals the program has.
fn settings(
    declared: &OperationDeclaration,
    planned: &PlannedOperation,
    dialect: &ControllerDialect,
) -> Vec<Value> {
    let feed_text = |value: f64| format!("{} mm/min", posted(value, dialect.feed_decimals));
    let heights = &declared.heights;
    let summary = &planned.cutting_summary;
    let top = heights.top_z_mm;
    let stepdown = |max: f64| {
        row(
            "Step-down",
            format!(
                "{} mm in {} pass{} (at most {} mm)",
                num(summary.actual_stepdown_mm),
                summary.axial_passes,
                if summary.axial_passes == 1 { "" } else { "es" },
                num(max)
            ),
        )
    };
    // The floor the program cuts to, above the bottom by the stock left on it.
    let depth = |bottom: f64, left: f64| {
        let at = |z: f64| format!("Z {} mm", posted(z, dialect.linear_decimals));
        let floor = bottom + left;
        let text = if left > 0.0 {
            format!("{}, leaving {} mm on {}", at(floor), num(left), at(bottom))
        } else {
            at(floor)
        };
        [
            row("Top", heights_text(top)),
            row("Bottom", text),
            row("Depth", format!("{} mm", num(top - floor))),
        ]
    };
    let mut rows = Vec::new();
    match &declared.strategy {
        Strategy3Axis::Face {
            min_xy_mm,
            max_xy_mm,
            bottom_z_mm,
            max_stepdown_mm,
            stepover_mm,
            overhang_mm,
        } => {
            rows.push(row("Area", area_text(*min_xy_mm, *max_xy_mm)));
            rows.extend(depth(*bottom_z_mm, 0.0));
            rows.push(stepdown(*max_stepdown_mm));
            rows.push(row("Step-over", format!("{} mm", num(*stepover_mm))));
            rows.push(row("Overhang", format!("{} mm", num(*overhang_mm))));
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
            rows.push(row("Pocket", area_text(*min_xy_mm, *max_xy_mm)));
            rows.extend(depth(*bottom_z_mm, *axial_stock_to_leave_mm));
            rows.push(stepdown(*max_stepdown_mm));
            rows.push(row("Step-over", format!("{} mm", num(*stepover_mm))));
            rows.push(row(
                "Stock to leave",
                format!(
                    "{} mm radial, {} mm axial",
                    num(*radial_stock_to_leave_mm),
                    num(*axial_stock_to_leave_mm)
                ),
            ));
            rows.push(row("Direction", direction_word(*direction)));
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
            rows.push(row("Boss", area_text(*boss_min_xy_mm, *boss_max_xy_mm)));
            rows.extend(depth(*bottom_z_mm, *axial_stock_to_leave_mm));
            rows.push(stepdown(*max_stepdown_mm));
            rows.push(row("Radial passes", radial_offset_passes.to_string()));
            rows.push(row("Step-over", format!("{} mm", num(*stepover_mm))));
            rows.push(row(
                "Stock to leave",
                format!(
                    "{} mm radial, {} mm axial",
                    num(*radial_stock_to_leave_mm),
                    num(*axial_stock_to_leave_mm)
                ),
            ));
            rows.push(row("Direction", direction_word(*direction)));
        }
        Strategy3Axis::Drill {
            holes_xy_mm,
            bottom_z_mm,
            peck_depth_mm,
            retract,
        } => {
            let holes = match holes_xy_mm.first() {
                Some(first) => format!(
                    "{} (the first at X {} Y {} mm)",
                    holes_xy_mm.len(),
                    num(first[0]),
                    num(first[1])
                ),
                None => "0".to_owned(),
            };
            rows.push(row("Holes", holes));
            rows.extend(depth(*bottom_z_mm, 0.0));
            rows.push(row(
                "Peck",
                peck_depth_mm.map_or("None: one plunge per hole".to_owned(), |peck| {
                    format!("{} mm", num(peck))
                }),
            ));
            rows.push(row(
                "Retract",
                match retract {
                    DrillRetract::Rapid => "Rapid".to_owned(),
                    DrillRetract::Feed { feed_mm_min } => {
                        format!("At feed, {}", feed_text(*feed_mm_min))
                    }
                },
            ));
        }
    }
    let cutting = &declared.cutting;
    rows.push(row(
        "Spindle speed",
        format!(
            "{} rpm",
            posted(cutting.spindle_rpm, dialect.spindle_decimals)
        ),
    ));
    // A drill moves down at the plunge feed and never uses the other.
    if !matches!(declared.strategy, Strategy3Axis::Drill { .. }) {
        rows.push(row("Feed", feed_text(cutting.feed_mm_min)));
    }
    rows.push(row("Plunge feed", feed_text(cutting.plunge_feed_mm_min)));
    rows.push(row(
        "Clearance height",
        heights_text(heights.clearance_z_mm),
    ));
    rows.push(row("Retract height", heights_text(heights.retract_z_mm)));
    rows.push(row("Cutting data", source_text(cutting.source)));
    if let Some(limit) = cutting.max_deflection_mm {
        rows.push(row("Deflection limit", format!("{} mm", num(limit))));
    }
    rows
}

fn strategy_word(strategy: &Strategy3Axis) -> (&'static str, &'static str) {
    match strategy {
        Strategy3Axis::Face { .. } => ("face", "Face"),
        Strategy3Axis::PocketRect { .. } => ("pocket_rect", "Rectangular pocket"),
        Strategy3Axis::ContourRect { .. } => ("contour_rect", "Rectangular contour"),
        Strategy3Axis::Drill { .. } => ("drill", "Drill"),
    }
}

/// The engine part of the setup sheet. `resolved` must be the canonical
/// manifest bytes the plan was made from.
pub(crate) fn sheet(resolved: &[u8], manifest: &JobManifest, plan: &PlannedJob) -> Result<Value> {
    if plan.manifest_digest != Digest::of(resolved) {
        return Err(Error::invalid(
            "setup sheet",
            "the stored plan is not for this manifest",
        ));
    }
    if plan.operations.len() != manifest.operations.len()
        || plan
            .operations
            .iter()
            .zip(&manifest.operations)
            .any(|(planned, declared)| planned.operation_id != declared.id)
    {
        return Err(Error::invalid(
            "setup sheet",
            "the stored plan's operations are not the manifest's, in order",
        ));
    }
    let (stock, part_origin) = stock(manifest);
    let (offset_word, _) = offset_frame(manifest);
    let offset = &manifest.work_offset;
    let origin = point(offset.origin_mm);
    let register = register_value(manifest);
    let work_zero = json!({
        "code": manifest.dialect.work_coordinate_code,
        // What the controller must hold, apart from where the part is.
        "register": register,
        "frame": offset_word,
        "frame_text": frame_note(manifest),
        "origin": origin.map(mm),
        "origin_text": point_text(origin),
        "place_text": format!(
            "The part origin is planned at {}, measured in {}.",
            point_text(origin),
            frame_note(manifest)
        ),
        "x_axis": point(offset.x_axis),
        "x_axis_text": direction_text(offset.x_axis),
        "z_axis": point(offset.z_axis),
        "z_axis_text": direction_text(offset.z_axis),
        "part_origin": part_origin,
        "rule": format!(
            "Probe {0} and compare the controller's {0} register with the values above. If they differ, do not run: run the job again with the measured offset, because travel and collisions were verified for the planned one.",
            manifest.dialect.work_coordinate_code
        ),
    });
    let fixtures: Vec<Value> = manifest
        .fixtures
        .iter()
        .map(|declared| fixture(manifest, declared))
        .collect();
    let mut tools: Vec<&crate::manifest::ToolDeclaration> = manifest.tools.iter().collect();
    tools.sort_by_key(|tool| tool.tool_number);
    let tools: Vec<Value> = tools
        .into_iter()
        .map(|tool| {
            json!({
                "record_id": tool.record_id,
                "station": tool.tool_number,
                "diameter": mm(tool.nominal_diameter_mm),
                "flutes": tool.flutes,
                "gauge_length": mm(tool.gauge_length_mm),
                "measured_gauge_length": tool.settings.measured_gauge_mm.map(mm),
                "cutting_length": mm(tool.cutter.cutting_length_mm),
                "length_comp": length_comp(manifest, tool),
            })
        })
        .collect();
    let mut sum = 0.0;
    let operations: Vec<Value> = manifest
        .operations
        .iter()
        .zip(&plan.operations)
        .enumerate()
        .map(|(index, (declared, planned))| {
            let time = operation_time(planned);
            sum += time;
            let (word, text) = strategy_word(&declared.strategy);
            json!({
                "number": index + 1,
                "id": declared.id,
                "tool_record_id": declared.tool_record_id,
                "station": planned.tool_number,
                "strategy": word,
                "strategy_text": text,
                "moves": planned.moves.len(),
                "settings": settings(declared, planned, &manifest.dialect),
                "time": duration(time),
            })
        })
        .collect();
    Ok(json!({
        "header": {
            "machine_profile": format!("{} version {}", manifest.machine_profile_id, manifest.machine_profile_version),
            "dialect": manifest.dialect.dialect_id,
            "post_version": manifest.dialect.post_version,
            "work_coordinate_code": manifest.dialect.work_coordinate_code,
        },
        "controller": controller(manifest),
        "stock": stock,
        "cutting_material": manifest.material_cutting.as_ref().map(|material| material.name.as_str()),
        "work_zero": work_zero,
        "fixtures": fixtures,
        "tools": tools,
        "operations": operations,
        "time": {
            "total": duration(plan.estimated_cycle_time_s),
            "operations_sum": duration(sum),
            "note": "A model estimate from the planned moves. It leaves out tool changes, spindle ramp, probing and operator steps, and was never checked against a machine.",
        },
    }))
}
