//! Stage 6: Deterministic controller postprocessor.
//!
//! Converts a [`PlannedJob`] into machine G-code for the declared
//! [`ControllerDialect`], embedding the manifest and revision digests in the
//! header (`docs/03-data-model.md` Rule 5) and emitting only explicit modal and
//! motion words with no canned cycles.

use std::fmt::Write as _;

use harness_core::ids::Digest;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::manifest::{CompiledManifest, DialectFamily};
use crate::plan::{PlannedJob, PlannedMoveKind};

#[derive(Debug, Error)]
pub enum PostError {
    #[error("plan manifest_digest ({got}) does not match compiled manifest ({expected})")]
    ManifestMismatch { expected: Digest, got: Digest },
    #[error("ISO RS-274 post requires rotary axis names to be 'A', 'B' or 'C'; got {0:?}")]
    UnsupportedRotaryAxisName(String),
    #[error("operation {op_id:?} move {move_index} quantizes to zero motion at declared controller decimals")]
    SubResolutionMove { op_id: String, move_index: usize },
    #[error("operation {op_id:?} move {move_index} is missing a feed rate for G01")]
    MissingFeedRate { op_id: String, move_index: usize },
    #[error(
        "operation {op_id:?} {place} puts rotary {axis} at {angle_deg} degrees. The ISO RS-274 \
         post declares no rotation, tilted-plane or tool-centre-point mode, so the controller \
         would read X, Y and Z as a plain shift and cut somewhere else: every rotary must stay at 0"
    )]
    RotaryAwayFromZero {
        op_id: String,
        place: String,
        axis: char,
        angle_deg: f64,
    },
    #[error(
        "operation {op_id:?} is followed by {next} but its plan does not end with the retract to \
         the safe machine Z, so the spindle would stop and the tool change or end would start \
         wherever the tool is"
    )]
    MissingRetract { op_id: String, next: String },
    #[error(
        "operation {op_id:?} move {move_index} is a retract to the safe machine Z that does not \
         end the operation before a tool change or the program end"
    )]
    MisplacedRetract { op_id: String, move_index: usize },
}

/// Refuses a pose whose rotaries do not post as zero. With every rotary at
/// zero and a work offset that only shifts the part (compile refuses any
/// other), part coordinates are machine displacements from the work zero,
/// which is all a plain G54..G59 program can say.
fn require_rotaries_at_zero(
    letters: &[char],
    angles_deg: &[f64],
    decimals: u8,
    op_id: &str,
    place: impl Fn() -> String,
) -> Result<(), PostError> {
    let scale = 10_f64.powi(i32::from(decimals));
    for (&axis, &angle_deg) in letters.iter().zip(angles_deg) {
        let posts_as_zero = (angle_deg * scale).abs() < 0.5;
        if !posts_as_zero {
            return Err(PostError::RotaryAwayFromZero {
                op_id: op_id.to_owned(),
                place: place(),
                axis,
                angle_deg,
            });
        }
    }
    Ok(())
}

/// The version of the program this post writes. It is raised whenever the
/// text for a plan changes, so that a machine qualified with the older text is
/// qualified again: compile refuses a dialect that names another version.
///
/// - 0.1.0: tool length compensation on at the tool change.
/// - 0.2.0: tool length compensation cancelled on every machine-coordinate
///   retract and turned on again after it, and the modal state written again
///   after every tool change.
pub const POST_VERSION: &str = "0.2.0";

/// Absolute, millimetres, XY plane, feed per minute, cutter compensation off,
/// canned cycles off. Tool length compensation is not here: see the retract.
const MODAL_BLOCK: &str = "G90 G21 G17 G94 G40 G80";

/// Posted machine program bound to the exact manifest, plan and post version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostedProgram {
    pub manifest_digest: Digest,
    pub plan_digest: Digest,
    pub program_digest: Digest,
    pub dialect_id: String,
    pub post_version: String,
    pub line_count: usize,
    pub text: String,
}

fn format_fixed(value: f64, decimals: u8) -> String {
    let prec = usize::from(decimals);
    let scale = 10_f64.powi(i32::from(decimals));
    let cleaned = if (value * scale).abs() < 0.5 {
        0.0
    } else {
        value
    };
    format!("{cleaned:.prec$}")
}

fn sanitize_comment_token(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '(' && c != ')' && c != '\r' && c != '\n' && c != '%')
        .collect()
}

fn rotary_word_letter(name: &str) -> Result<char, PostError> {
    match name {
        "A" => Ok('A'),
        "B" => Ok('B'),
        "C" => Ok('C'),
        other => Err(PostError::UnsupportedRotaryAxisName(other.to_owned())),
    }
}

/// Posts `plan` to G-code according to `compiled.manifest().dialect`.
pub fn post_program(
    compiled: &CompiledManifest,
    plan: &PlannedJob,
) -> Result<PostedProgram, PostError> {
    if &plan.manifest_digest != compiled.digest() {
        return Err(PostError::ManifestMismatch {
            expected: compiled.digest().clone(),
            got: plan.manifest_digest.clone(),
        });
    }

    let manifest = compiled.manifest();
    let dialect = &manifest.dialect;
    match dialect.family {
        DialectFamily::IsoRs274 => post_iso_rs274(compiled, plan),
    }
}

fn post_iso_rs274(
    compiled: &CompiledManifest,
    plan: &PlannedJob,
) -> Result<PostedProgram, PostError> {
    let manifest = compiled.manifest();
    let dialect = &manifest.dialect;
    let rotary_letters: Vec<char> = manifest
        .machine_profile
        .rotary
        .iter()
        .map(|r| rotary_word_letter(&r.name))
        .collect::<Result<_, _>>()?;

    let mut out = String::new();
    let _ = writeln!(out, "%");
    let _ = writeln!(out, "(LIGHTSPEED HARNESS PROGRAM)");
    let _ = writeln!(out, "(MANIFEST_SHA256: {})", compiled.digest());
    let _ = writeln!(out, "(PLAN_SHA256: {})", plan.plan_digest);
    let _ = writeln!(out, "(REVISION_SHA256: {})", manifest.revision);
    let _ = writeln!(
        out,
        "(PROFILE_ID: {} VERSION: {})",
        sanitize_comment_token(&manifest.machine_profile_id),
        sanitize_comment_token(&manifest.machine_profile_version)
    );
    let _ = writeln!(
        out,
        "(DIALECT: {} POST_VERSION: {})",
        sanitize_comment_token(&dialect.dialect_id),
        sanitize_comment_token(&dialect.post_version)
    );
    // The modal state every block relies on. It is written again after each
    // tool change: a tool change macro may leave any of it changed, and an
    // operator may start the program again from a tool change.
    let modal_lines = format!("{MODAL_BLOCK}\n{}", dialect.work_coordinate_code);
    let _ = writeln!(out, "{modal_lines}");
    // The retract, to a machine position. Controls differ on what a G53 move
    // does to the tool length offset in force: some keep it, some cancel it
    // until the next H word. So G49 cancels it on the same block, where the
    // block's own target fixes where Z goes, and G43 H turns it on again on
    // the first block that moves Z in work coordinates. Neither G43 nor G49
    // is ever alone on a block: some controls then move Z by the offset at
    // once. The retract is written before the first tool change too, from
    // wherever the spindle stands when the program starts.
    let retract_line = format!(
        "G53 G49 G00 Z{}",
        format_fixed(
            compiled.safe_retract_machine_z_mm(),
            dialect.linear_decimals
        )
    );
    let _ = writeln!(out, "{retract_line}");

    let mut active_tool: Option<u32> = None;
    let mut active_rpm_word: Option<String> = None;
    let mut last_coords = String::new();
    let mut has_last_coords = false;
    let mut coord_buf = String::with_capacity(64);

    let write_fixed = |buf: &mut String, value: f64, decimals: u8| {
        let prec = usize::from(decimals);
        let scale = 10_f64.powi(i32::from(decimals));
        let cleaned = if (value * scale).abs() < 0.5 {
            0.0
        } else {
            value
        };
        let _ = write!(buf, "{cleaned:.prec$}");
    };

    // Writes X, Y, Z when `z` is given, and the rotaries.
    let format_words = |buf: &mut String, x: f64, y: f64, z: Option<f64>, rotaries: &[f64]| {
        buf.clear();
        buf.push('X');
        write_fixed(buf, x, dialect.linear_decimals);
        buf.push_str(" Y");
        write_fixed(buf, y, dialect.linear_decimals);
        if let Some(z) = z {
            buf.push_str(" Z");
            write_fixed(buf, z, dialect.linear_decimals);
        }
        for (&letter, &angle) in rotary_letters.iter().zip(rotaries) {
            buf.push(' ');
            buf.push(letter);
            write_fixed(buf, angle, dialect.rotary_decimals);
        }
    };
    let format_coords = |buf: &mut String, x: f64, y: f64, z: f64, rotaries: &[f64]| {
        format_words(buf, x, y, Some(z), rotaries);
    };

    let home = manifest.home_position_part_mm;

    for (at, op) in plan.operations.iter().enumerate() {
        // The plan must end this operation with the retract exactly when a
        // tool change or the program end follows it.
        let next = match plan.operations.get(at + 1) {
            None => Some("the program end".to_owned()),
            Some(following) if following.tool_number != op.tool_number => {
                Some(format!("a change to tool {}", following.tool_number))
            }
            Some(_) => None,
        };
        let ends_with_retract = op.moves.last().is_some_and(|mv| mv.machine_retract);
        if let (Some(next), false) = (&next, ends_with_retract) {
            return Err(PostError::MissingRetract {
                op_id: op.operation_id.clone(),
                next: next.clone(),
            });
        }
        let last_index = op.moves.len().saturating_sub(1);
        if let Some(misplaced) = op
            .moves
            .iter()
            .enumerate()
            .find(|(i, mv)| mv.machine_retract && (next.is_none() || *i != last_index))
        {
            return Err(PostError::MisplacedRetract {
                op_id: op.operation_id.clone(),
                move_index: misplaced.1.index,
            });
        }

        let _ = writeln!(out, "(OP: {})", sanitize_comment_token(&op.operation_id));
        let rpm_str = format_fixed(op.spindle_rpm, dialect.spindle_decimals);

        if active_tool != Some(op.tool_number) {
            if active_tool.is_some() {
                let _ = writeln!(out, "M05");
            }
            let _ = writeln!(out, "T{} M06", op.tool_number);
            let _ = writeln!(out, "{modal_lines}");
            let _ = writeln!(out, "S{rpm_str} M03");
            require_rotaries_at_zero(
                &rotary_letters,
                &op.home_joints.rotary_deg,
                dialect.rotary_decimals,
                &op.operation_id,
                || "home position".to_owned(),
            )?;
            // The approach: from wherever the tool change left the spindle
            // to the safe machine Z, across to over home there, then straight
            // down to home, turning the tool length offset on in the block
            // that goes down. Verification checks the first two over the
            // whole travel at and above the safe machine Z.
            let _ = writeln!(out, "{retract_line}");
            format_words(
                &mut coord_buf,
                home.0,
                home.1,
                None,
                &op.home_joints.rotary_deg,
            );
            let _ = writeln!(out, "G00 {coord_buf}");
            coord_buf.clear();
            coord_buf.push('Z');
            write_fixed(&mut coord_buf, home.2, dialect.linear_decimals);
            if dialect.use_tool_length_comp {
                let _ = writeln!(out, "G43 H{} G00 {coord_buf}", op.tool_number);
            } else {
                let _ = writeln!(out, "G00 {coord_buf}");
            }
            format_coords(
                &mut coord_buf,
                home.0,
                home.1,
                home.2,
                &op.home_joints.rotary_deg,
            );
            active_tool = Some(op.tool_number);
            active_rpm_word = Some(rpm_str);
            last_coords.clear();
            last_coords.push_str(&coord_buf);
            has_last_coords = true;
        } else if active_rpm_word.as_deref() != Some(rpm_str.as_str()) {
            let _ = writeln!(out, "S{rpm_str} M03");
            active_rpm_word = Some(rpm_str);
        }

        for mv in &op.moves {
            if mv.machine_retract {
                // Only Z moves; the plan holds every other axis.
                let _ = writeln!(out, "{retract_line}");
                has_last_coords = false;
                continue;
            }
            require_rotaries_at_zero(
                &rotary_letters,
                &mv.end_joints.rotary_deg,
                dialect.rotary_decimals,
                &op.operation_id,
                || format!("move {}", mv.index),
            )?;
            format_coords(
                &mut coord_buf,
                mv.end_part_tip_mm.0,
                mv.end_part_tip_mm.1,
                mv.end_part_tip_mm.2,
                &mv.end_joints.rotary_deg,
            );
            if has_last_coords && last_coords == coord_buf {
                return Err(PostError::SubResolutionMove {
                    op_id: op.operation_id.clone(),
                    move_index: mv.index,
                });
            }
            match mv.kind {
                PlannedMoveKind::RapidTraverse => {
                    let _ = writeln!(out, "G00 {coord_buf}");
                }
                PlannedMoveKind::FeedCut => {
                    let feed = mv.feed_mm_min.ok_or_else(|| PostError::MissingFeedRate {
                        op_id: op.operation_id.clone(),
                        move_index: mv.index,
                    })?;
                    out.push_str("G01 ");
                    out.push_str(&coord_buf);
                    out.push_str(" F");
                    write_fixed(&mut out, feed, dialect.feed_decimals);
                    out.push('\n');
                }
            }
            last_coords.clear();
            last_coords.push_str(&coord_buf);
            has_last_coords = true;
        }
    }

    let _ = writeln!(out, "M05");
    let _ = writeln!(out, "M30");
    let _ = writeln!(out, "%");

    let line_count = out.lines().count();
    let program_digest = Digest::of(out.as_bytes());
    Ok(PostedProgram {
        manifest_digest: compiled.digest().clone(),
        plan_digest: plan.plan_digest.clone(),
        program_digest,
        dialect_id: dialect.dialect_id.clone(),
        post_version: dialect.post_version.clone(),
        line_count,
        text: out,
    })
}
