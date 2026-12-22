//! The manifest check `lsh` gives the hub for the job editor: it compiles a
//! resolved manifest exactly as a run's first stage does, with
//! `harness-cam`'s own compiler, then, for a job small enough, plans it as
//! the second stage does, and says where the first problem sits. It records
//! nothing, and it is not part of the engine: the engine revision does not
//! change with it.

use harness_cam::manifest::{CompileError, JobManifest};
use harness_cam::{move_bound, plan_toolpaths, PlanError};
use harness_core::job::editor::{ManifestCheck, ManifestChecked, ManifestProblem, ProblemPlace};
use harness_core::job::plain;
use harness_core::job::toolpath::MAX_TOOLPATH_MOVES;
use harness_core::Error;

/// The most moves the check plans: the toolpath read's bound. Above it the
/// draft is compiled only, and the editor says travel is checked by the run.
const MAX_DRAFT_PLAN_MOVES: usize = MAX_TOOLPATH_MOVES;
/// The most work, in the unit of the hub's work cap, the check spends on
/// finding the metal the moves meet: about a second. Above it the moves are
/// planned, and the run finds the metal.
const MAX_DRAFT_METAL_WORK: u64 = 250_000_000;

/// The manifest fields an operation's compile refusal may name, longest
/// first so that `plunge_feed_mm_min` is not read as `feed_mm_min`.
const OPERATION_FIELDS: [&str; 20] = [
    "radial_stock_to_leave_mm",
    "axial_stock_to_leave_mm",
    "radial_offset_passes",
    "plunge_feed_mm_min",
    "max_deflection_mm",
    "boss_min_xy_mm",
    "max_stepdown_mm",
    "stock_to_leave",
    "peck_depth_mm",
    "feed_mm_min",
    "spindle_rpm",
    "bottom_z_mm",
    "stepover_mm",
    "overhang_mm",
    "min_xy_mm",
    "top_z_mm",
    "heights",
    "retract",
    "hole",
    "flat-bottom",
];

/// Phrases that name a field in words where a field name would otherwise
/// be found first: "rapid hole retract" is about the retract, not the holes,
/// and a drill's retract has a feed of its own.
const OPERATION_PHRASES: [(&str, &str); 2] = [
    ("hole retract", "retract"),
    ("retract feed_mm_min (", "retract_feed_mm_min"),
];

fn operation_field(reason: &str) -> Option<String> {
    if let Some((_, field)) = OPERATION_PHRASES
        .iter()
        .find(|(phrase, _)| reason.contains(phrase))
    {
        return Some((*field).to_owned());
    }
    let found = OPERATION_FIELDS
        .iter()
        .filter_map(|field| reason.find(field).map(|at| (at, *field)))
        .min_by_key(|(at, field)| (*at, std::cmp::Reverse(field.len())))?;
    Some(
        match found.1 {
            "hole" => "holes",
            "flat-bottom" => "tool_record_id",
            other => other,
        }
        .to_owned(),
    )
}

fn place(error: &CompileError) -> ProblemPlace {
    match error {
        CompileError::Identifier { field, .. } => match *field {
            "job_id" => ProblemPlace::Job,
            "stock.record_id" => ProblemPlace::Stock,
            "operation.id" => ProblemPlace::Operations,
            _ => ProblemPlace::Setup,
        },
        CompileError::MachineProfile(_)
        | CompileError::MissingAxisRate { .. }
        | CompileError::AxisDirection { .. }
        | CompileError::AxisNames { .. }
        | CompileError::PostVersion { .. }
        | CompileError::SpindleLimits(_)
        | CompileError::AllowedContact(..)
        | CompileError::RotaryWorkpieceCount { .. }
        | CompileError::MissingRotaryWorkpiece { .. }
        | CompileError::ToolsWithoutLengthCompensation { .. }
        | CompileError::SafeRetract(_) => ProblemPlace::Setup,
        CompileError::Dialect(_)
        | CompileError::WorkOffset(_)
        | CompileError::RotatedWorkOffset { .. } => ProblemPlace::WorkOffset,
        CompileError::Pose(_) => ProblemPlace::Home,
        CompileError::Tool { record_id, .. } => ProblemPlace::Tool(record_id.clone()),
        CompileError::DuplicateTool(_) => ProblemPlace::Tool(String::new()),
        CompileError::Stock(_) | CompileError::RoundBarRefinementUnsupported => ProblemPlace::Stock,
        CompileError::Fixture { record_id, .. } => ProblemPlace::Fixture(record_id.clone()),
        CompileError::MaterialCutting(_) => ProblemPlace::Material,
        CompileError::Subdivisions(_) => ProblemPlace::Subdivisions,
        CompileError::NoOperations => ProblemPlace::Operations,
        CompileError::DuplicateOperation(id) => ProblemPlace::Operation {
            id: id.clone(),
            field: Some("id".to_owned()),
        },
        CompileError::UnknownOperationTool { op_id, .. } => ProblemPlace::Operation {
            id: op_id.clone(),
            field: Some("tool_record_id".to_owned()),
        },
        CompileError::Operation { reason, .. } if reason.contains("home_position_part_mm") => {
            ProblemPlace::Home
        }
        CompileError::Operation { op_id, reason } => ProblemPlace::Operation {
            id: op_id.clone(),
            field: operation_field(reason),
        },
        CompileError::CuttingPhysics { op_id, .. } => ProblemPlace::Operation {
            id: op_id.clone(),
            field: None,
        },
        CompileError::Canonical(_) => ProblemPlace::Job,
    }
}

/// Where a planning refusal sits: on the operation it names.
fn plan_place(error: &PlanError) -> ProblemPlace {
    match error {
        PlanError::MissingTool { op_id, .. } | PlanError::NotCentreCutting { op_id, .. } => {
            ProblemPlace::Operation {
                id: op_id.clone(),
                field: Some("tool_record_id".to_owned()),
            }
        }
        PlanError::Motion { op_id, .. }
        | PlanError::CuttingPhysics { op_id, .. }
        | PlanError::EmptyOperation { op_id } => ProblemPlace::Operation {
            id: op_id.clone(),
            field: None,
        },
        // The home position is the job's, and the safe height the setup's:
        // the job's own value is the one to look at first.
        PlanError::RetractNotAboveHome { .. } => ProblemPlace::Home,
        PlanError::Canonical(_) => ProblemPlace::Job,
    }
}

/// The compile check of the job editor.
#[derive(Clone, Copy, Debug, Default)]
pub struct CompileCheck;

impl ManifestCheck for CompileCheck {
    fn check(&self, resolved: &[u8]) -> Result<ManifestChecked, Error> {
        let manifest: JobManifest = serde_json::from_slice(resolved)
            .map_err(|error| Error::invalid("job manifest", error.to_string()))?;
        let compiled = match manifest.compile() {
            Ok(compiled) => compiled,
            Err(error) => {
                return Ok(ManifestChecked {
                    problem: Some(ManifestProblem {
                        text: format!("Compile: {error}."),
                        place: place(&error),
                    }),
                    planned: false,
                })
            }
        };
        // A bound worked out from the declarations alone, before anything is
        // planned, so a huge draft is never planned on each keystroke.
        if move_bound(&compiled) > MAX_DRAFT_PLAN_MOVES as f64 {
            return Ok(ManifestChecked::default());
        }
        let judged = plan_toolpaths(&compiled).and_then(|paths| {
            if paths.metal_work()? > MAX_DRAFT_METAL_WORK {
                return Ok(false);
            }
            paths.into_plan().map(|_| true)
        });
        Ok(match judged {
            Ok(planned) => ManifestChecked {
                problem: None,
                planned,
            },
            Err(error) => {
                let engine = error.to_string();
                let text = match plain::stopped_text(&engine) {
                    Some(sentence) => sentence,
                    None => format!("Plan: {engine}."),
                };
                ManifestChecked {
                    problem: Some(ManifestProblem {
                        text,
                        place: plan_place(&error),
                    }),
                    planned: false,
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn an_operation_refusal_is_placed_on_the_field_it_names_first() {
        assert_eq!(
            operation_field("spindle_rpm (25000) must lie within declared spindle limits")
                .as_deref(),
            Some("spindle_rpm")
        );
        assert_eq!(
            operation_field("feed_mm_min and plunge_feed_mm_min must be positive and finite")
                .as_deref(),
            Some("feed_mm_min")
        );
        assert_eq!(
            operation_field("plunge_feed_mm_min must be positive").as_deref(),
            Some("plunge_feed_mm_min")
        );
        assert_eq!(
            operation_field("facing requires a flat-bottom cutter").as_deref(),
            Some("tool_record_id")
        );
        assert_eq!(
            operation_field(
                "rapid hole retract requires a constant-radius cutter with [0, 0] radial tolerance; declare feed retract instead"
            )
            .as_deref(),
            Some("retract")
        );
        assert_eq!(
            operation_field("holes must lie inside the stock").as_deref(),
            Some("holes")
        );
        assert_eq!(operation_field("something else"), None);
    }

    /// The editor asks on every change of a draft, so passes so close that
    /// finding the metal between them would take long leave that to the run.
    #[test]
    fn a_draft_with_very_close_passes_is_checked_for_travel_and_not_followed() {
        let sample = include_str!("../tests/fixtures/job-face-plate-typed-tool.json");
        let sample: serde_json::Value = serde_json::from_str(sample).unwrap();
        let check = |stepover: f64, home_x: f64| {
            let mut manifest = sample["manifest"].clone();
            manifest["operations"][0]["strategy"]["stepover_mm"] = stepover.into();
            manifest["operations"][0]["strategy"]["max_stepdown_mm"] = 2.0.into();
            manifest["home_position_part_mm"][0] = home_x.into();
            let bytes = serde_json::to_vec(&manifest).unwrap();
            let start = std::time::Instant::now();
            let found = CompileCheck.check(&bytes).unwrap();
            // Following these passes takes minutes in a debug build.
            assert!(start.elapsed().as_secs() < 30);
            found
        };
        let usual = check(5.0, 0.0);
        assert_eq!((usual.problem, usual.planned), (None, true));
        let close = check(0.004, 0.0);
        assert_eq!((close.problem, close.planned), (None, false));
        // Its moves are still planned: a home out of travel is a problem.
        let out = check(0.004, 149.0);
        assert!(out.problem.is_some(), "{out:?}");
    }

    #[test]
    fn a_safe_retract_refusal_is_placed_on_the_setup_and_one_below_home_on_home() {
        assert_eq!(
            place(&CompileError::SafeRetract("no height".into())),
            ProblemPlace::Setup
        );
        assert_eq!(
            plan_place(&PlanError::RetractNotAboveHome {
                op_id: "op1".into(),
                tool_number: 1,
                home_machine_z_mm: -5.0,
                safe_machine_z_mm: -10.0,
            }),
            ProblemPlace::Home
        );
    }

    #[test]
    fn tools_without_length_compensation_are_placed_on_the_machine_setup() {
        // Whether the controller uses G43 is part of the machine setup, so
        // the editor shows the refusal there, not on an operation.
        assert_eq!(
            place(&CompileError::ToolsWithoutLengthCompensation {
                tool_numbers: vec![1, 2],
            }),
            ProblemPlace::Setup
        );
    }
}
