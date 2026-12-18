//! Shared kinematic solving and physical rest-to-rest move duration helpers.

use harness_kinematics::{
    verify::MotionMode, ControlPoint, InverseOptions, JointPose, LimitViolation, Machine,
    NearestError, SolveError, StepLimits, ToolAssembly, ToolPose, Vec3, WorkOffset,
};
use thiserror::Error;

/// Small relative safety factor (`10 ppb`) above the theoretical rest-to-rest
/// time so outward interval rounding in `harness-kinematics` does not flag an
/// exact-rate move as `Evidence::Possible`, while any genuine feed/rate excess
/// still triggers `LimitFinding`.
const DURATION_ROUNDING_GUARD: f64 = 1.0 + 1e-8;

#[derive(Debug, Error)]
pub enum MotionSolveError {
    #[error("kinematic solver error: {0}")]
    Kinematics(#[from] SolveError),
    #[error("target pose (tip={tip_mm:?}, axis={axis:?}) is unreachable; travel violations: {violations:?}")]
    Unreachable {
        tip_mm: Vec3,
        axis: Vec3,
        violations: Vec<LimitViolation>,
    },
    #[error("nearest solution selection failed: {0}")]
    Nearest(#[from] NearestError),
    #[error("feed move requires a positive finite feed rate in mm/min")]
    MissingFeedRate,
    #[error("move has zero joint displacement")]
    ZeroMove,
}

#[derive(Debug, Clone)]
pub struct SolvedPose {
    pub joints: JointPose,
    pub singular: bool,
    pub near_pole: bool,
}

/// Solves inverse kinematics for `target` in part coordinates, choosing the
/// branch/winding nearest `previous` when provided.
pub fn solve_part_pose(
    machine: &Machine,
    tool: &ToolAssembly,
    work_offset: &WorkOffset,
    target: ToolPose,
    previous: Option<&JointPose>,
) -> Result<SolvedPose, MotionSolveError> {
    let options = InverseOptions {
        near: previous,
        ..InverseOptions::default()
    };
    let inverse = machine.inverse(target, tool, work_offset, options)?;
    if inverse.solutions.is_empty() {
        let violations = inverse
            .rejected
            .into_iter()
            .flat_map(|r| r.violations)
            .collect();
        return Err(MotionSolveError::Unreachable {
            tip_mm: target.tip_mm,
            axis: target.axis,
            violations,
        });
    }
    let chosen = match previous {
        Some(prev) => {
            let profile = machine.profile();
            let limits = StepLimits {
                linear_mm: std::array::from_fn(|i| {
                    let t = profile.linear[i].travel_mm;
                    (t.max - t.min).max(1.0)
                }),
                rotary_deg: vec![180.0; profile.rotary.len()],
            };
            machine.choose_nearest(&inverse, prev, &limits)?
        }
        None => inverse
            .solutions
            .first()
            .ok_or(MotionSolveError::Nearest(NearestError::NoSolution))?,
    };
    Ok(SolvedPose {
        joints: chosen.pose.clone(),
        singular: inverse.singular,
        near_pole: inverse.near_pole,
    })
}

fn physical_tip(pose: ToolPose, tool: &ToolAssembly) -> Vec3 {
    let offset = match tool.settings().control_point {
        ControlPoint::Tip => 0.0,
        ControlPoint::OnAxis { z_mm } => z_mm,
    };
    pose.tip_mm - pose.axis * offset
}

/// Returns `true` when two joint poses differ on at least one axis beyond `1e-12`.
pub fn joints_differ(a: &JointPose, b: &JointPose) -> bool {
    a.linear_mm
        .iter()
        .zip(&b.linear_mm)
        .any(|(x, y)| (x - y).abs() > 1e-12)
        || a.rotary_deg
            .iter()
            .zip(&b.rotary_deg)
            .any(|(x, y)| (x - y).abs() > 1e-12)
}

/// Computes the physical rest-to-rest elapsed duration in seconds for a linear
/// joint-interpolated move under the machine's declared axis rates, axis
/// accelerations, and (for `MotionMode::Feed`) the programmed feed rate `F`.
pub fn compute_move_duration_s(
    machine: &Machine,
    tool: &ToolAssembly,
    work_offset: &WorkOffset,
    start: &JointPose,
    end: &JointPose,
    mode: MotionMode,
    programmed_feed_mm_min: Option<f64>,
) -> Result<f64, MotionSolveError> {
    let profile = machine.profile();
    let mut min_progress_speed: Option<f64> = None;
    let mut min_progress_accel: Option<f64> = None;
    let mut any_moving = false;

    let tighten = |slot: &mut Option<f64>, candidate: f64| {
        *slot = Some(slot.map_or(candidate, |cur| cur.min(candidate)));
    };

    for (i, axis) in profile.linear.iter().enumerate() {
        let delta = (end.linear_mm[i] - start.linear_mm[i]).abs();
        if delta > 0.0 {
            any_moving = true;
            if let Some(rate_mm_min) = axis.max_rate {
                tighten(&mut min_progress_speed, (rate_mm_min / 60.0) / delta);
            }
            if let Some(accel_mm_s2) = axis.max_accel {
                tighten(&mut min_progress_accel, accel_mm_s2 / delta);
            }
        }
    }

    for (i, axis) in profile.rotary.iter().enumerate() {
        let delta = (end.rotary_deg[i] - start.rotary_deg[i]).abs();
        if delta > 0.0 {
            any_moving = true;
            if let Some(rate_deg_min) = axis.max_rate {
                tighten(&mut min_progress_speed, (rate_deg_min / 60.0) / delta);
            }
            if let Some(accel_deg_s2) = axis.max_accel {
                tighten(&mut min_progress_accel, accel_deg_s2 / delta);
            }
        }
    }

    if !any_moving {
        return Err(MotionSolveError::ZeroMove);
    }

    if mode == MotionMode::Feed {
        let feed_mm_min = programmed_feed_mm_min
            .filter(|f| f.is_finite() && *f > 0.0)
            .ok_or(MotionSolveError::MissingFeedRate)?;
        let rotary_moving = start.rotary_deg != end.rotary_deg;
        let total_rot_rad: f64 = if rotary_moving {
            start
                .rotary_deg
                .iter()
                .zip(&end.rotary_deg)
                .map(|(a, b)| (b - a).abs().to_radians())
                .sum()
        } else {
            0.0
        };
        // Scale subdivisions with rotation angle so half_step <= 0.25 rad even
        // for multi-turn moves, and bound peak instantaneous tip speed (matching
        // `limits::cutting_speed`) rather than average path length.
        let samples = if !rotary_moving {
            1usize
        } else {
            ((total_rot_rad / 0.5).ceil() as usize).clamp(32, 4096)
        };
        let mut peak_tip_speed_per_progress = 0.0_f64;
        let mut prev_pose = physical_tip(machine.forward(start, tool, work_offset)?, tool);
        let mut interp = JointPose {
            linear_mm: start.linear_mm,
            rotary_deg: vec![0.0; start.rotary_deg.len()],
        };
        for step in 1..=samples {
            let cur_pose = if step == samples {
                physical_tip(machine.forward(end, tool, work_offset)?, tool)
            } else {
                let t = (step as f64) / (samples as f64);
                for i in 0..3 {
                    interp.linear_mm[i] =
                        start.linear_mm[i] + (end.linear_mm[i] - start.linear_mm[i]) * t;
                }
                for (slot, (&a, &b)) in interp
                    .rotary_deg
                    .iter_mut()
                    .zip(start.rotary_deg.iter().zip(&end.rotary_deg))
                {
                    *slot = a + (b - a) * t;
                }
                physical_tip(machine.forward(&interp, tool, work_offset)?, tool)
            };
            let seg_speed = (cur_pose - prev_pose).norm() * (samples as f64);
            peak_tip_speed_per_progress = peak_tip_speed_per_progress.max(seg_speed);
            prev_pose = cur_pose;
        }
        if rotary_moving {
            let half_step = 0.5 * total_rot_rad / (samples as f64);
            peak_tip_speed_per_progress /= half_step.cos().max(0.5);
        }
        if peak_tip_speed_per_progress > 0.0 {
            tighten(
                &mut min_progress_speed,
                (feed_mm_min / 60.0) / peak_tip_speed_per_progress,
            );
        }
    }

    let speed = min_progress_speed.ok_or(MotionSolveError::ZeroMove)?;
    let raw_duration = match min_progress_accel {
        None => 1.0 / speed,
        Some(accel) => {
            if 1.0 <= (speed * speed) / accel {
                2.0 / accel.sqrt()
            } else {
                (1.0 / speed) + (speed / accel)
            }
        }
    };
    Ok(raw_duration * DURATION_ROUNDING_GUARD)
}
