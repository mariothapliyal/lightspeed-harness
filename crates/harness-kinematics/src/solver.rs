use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::machine::{
    Layout, LinearAxis, MachineProfile, ProfileError, RotaryAxis, RotaryKind, Side, Travel,
    Workpiece, WorkpieceError, WorkpieceViolation,
};
use crate::math::{Vec3, EPS};
use crate::tool::ToolAssembly;
use crate::work_offset::{PartFrame, WorkOffset, WorkOffsetError};

const ORIENTATION_EPS: f64 = 1e-10;
const ANGLE_EPS_DEG: f64 = 1e-9;
const MAX_CANDIDATES: usize = 100_000;
const ROUNDOFF: f64 = 8.0 * f64::EPSILON;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JointPose {
    pub linear_mm: [f64; 3],
    /// Angles in machine profile order, including complete turns.
    pub rotary_deg: Vec<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolPose {
    /// Position of the configured tool control point in part coordinates
    /// (the physical tip when the tool uses the default control point).
    pub tip_mm: Vec3,
    /// Unit vector pointing from the tool tip toward the spindle.
    pub axis: Vec3,
}

#[derive(Debug, Clone, Copy)]
pub struct InverseOptions<'a> {
    /// Previous rotary coordinates used to resolve free angles.
    pub near: Option<&'a JointPose>,
    /// Threshold on the sine of the angle to an orientation axis.
    pub singularity_tolerance: f64,
    /// Maximum Euclidean forward control-point error, in mm (default 1e-9).
    pub tip_tolerance_mm: f64,
    /// Maximum Euclidean difference between forward and target unit axes (default 1e-9).
    pub axis_tolerance: f64,
}

impl Default for InverseOptions<'_> {
    fn default() -> Self {
        Self {
            near: None,
            singularity_tolerance: 1e-8,
            tip_tolerance_mm: 1e-9,
            axis_tolerance: 1e-9,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Branch {
    Single,
    Positive,
    Negative,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    pub pose: JointPose,
    pub branch: Branch,
    /// Angle from the nearer outer orientation pole, present on two-rotary machines.
    pub pole_angle_deg: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JointDelta {
    pub linear_mm: [f64; 3],
    /// Signed changes in profile order, with no modulo reduction.
    pub rotary_deg: Vec<f64>,
}

impl Solution {
    /// Signed joint motion from a compatible previous pose.
    pub fn delta(&self, previous: &JointPose) -> Option<JointDelta> {
        (previous.rotary_deg.len() == self.pose.rotary_deg.len()).then(|| JointDelta {
            linear_mm: std::array::from_fn(|i| self.pose.linear_mm[i] - previous.linear_mm[i]),
            rotary_deg: self
                .pose
                .rotary_deg
                .iter()
                .zip(&previous.rotary_deg)
                .map(|(next, previous)| next - previous)
                .collect(),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepLimits {
    pub linear_mm: [f64; 3],
    pub rotary_deg: Vec<f64>,
}

#[derive(Debug, Error, PartialEq)]
pub enum NearestError {
    #[error("no valid inverse solution")]
    NoSolution,
    #[error("joint poses must be finite and match the machine axis count")]
    JointPose,
    #[error("step limits must be finite, positive and match the machine axis count")]
    StepLimits,
    #[error("axis {axis} moves {delta}, exceeding its step limit of {limit}")]
    StepExceeded {
        axis: String,
        delta: f64,
        limit: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct LimitViolation {
    pub axis: String,
    /// Position and bounds use mm for linear axes and degrees for rotary axes.
    pub position: f64,
    pub travel: Travel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RejectedSolution {
    pub solution: Solution,
    pub violations: Vec<LimitViolation>,
    /// Forward error for a candidate within travel that failed pose verification.
    pub pose_mismatch: Option<PoseMismatch>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseMismatch {
    pub tip_error_mm: f64,
    pub axis_error: f64,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct InverseResult {
    pub solutions: Vec<Solution>,
    /// Rejected branches/windings. If an axis has no in-range winding, its
    /// nearest out-of-range equivalent is included to explain the refusal.
    pub rejected: Vec<RejectedSolution>,
    /// The orientation is at or near a singularity. Exactly free angles are
    /// resolved from `near`, or from zero if no reference pose is supplied,
    /// clamped to travel.
    pub singular: bool,
    /// The target lies within the machine's declared outer-pole warning cone.
    pub near_pole: bool,
}

#[derive(Debug, Error, PartialEq)]
pub enum SolveError {
    #[error("joint pose must contain finite positions and match the machine axis count")]
    JointPose,
    #[error(transparent)]
    WorkOffset(#[from] WorkOffsetError),
    #[error("tool pose must contain a finite tip")]
    ToolPose,
    #[error("target tool axis must be unit length within 1e-6 (norm {norm})")]
    TargetAxis { norm: f64 },
    #[error("singularity tolerance must be between zero and one")]
    SingularityTolerance,
    #[error("forward pose tolerances must be finite and nonnegative")]
    PoseTolerance,
    #[error("the declared axes cannot reach the requested tool orientation (angular miss {miss_deg} degrees)")]
    UnreachableOrientation { miss_deg: f64 },
    #[error("rotary travel requires too many or unrepresentable windings")]
    Windings,
    #[error("the kinematic result exceeds the representable coordinate range")]
    NumericRange,
}

#[derive(Debug, Clone)]
pub struct Machine {
    profile: MachineProfile,
}

impl Machine {
    pub fn new(profile: MachineProfile) -> Result<Self, ProfileError> {
        Ok(Self {
            profile: profile.into_validated()?,
        })
    }

    pub fn profile(&self) -> &MachineProfile {
        &self.profile
    }

    pub fn layout(&self) -> Layout {
        self.profile.layout()
    }

    /// Slowest synchronized rest-to-rest time in seconds on a shared progress
    /// curve under every moving axis's speed and acceleration limits.
    /// Returns `None` for missing speeds on moving axes or an invalid delta.
    pub fn minimum_move_time_s(&self, delta: &JointDelta) -> Option<f64> {
        if delta.rotary_deg.len() != self.profile.rotary.len() {
            return None;
        }
        let mut progress_speed: Option<f64> = None;
        let mut progress_accel: Option<f64> = None;
        for (delta, (rate, accel)) in delta
            .linear_mm
            .iter()
            .copied()
            .zip(
                self.profile
                    .linear
                    .iter()
                    .map(|axis| (axis.max_rate, axis.max_accel)),
            )
            .chain(
                delta.rotary_deg.iter().copied().zip(
                    self.profile
                        .rotary
                        .iter()
                        .map(|axis| (axis.max_rate, axis.max_accel)),
                ),
            )
        {
            if !delta.is_finite() {
                return None;
            }
            if delta == 0.0 {
                continue;
            }
            let distance = delta.abs();
            let speed = rate? / 60.0;
            let axis_v = speed / distance;
            if !axis_v.is_finite() || axis_v <= 0.0 {
                return None;
            }
            progress_speed = Some(progress_speed.map_or(axis_v, |v| v.min(axis_v)));
            if let Some(accel) = accel {
                let axis_a = accel / distance;
                if !axis_a.is_finite() || axis_a <= 0.0 {
                    return None;
                }
                progress_accel = Some(progress_accel.map_or(axis_a, |a| a.min(axis_a)));
            }
        }
        let Some(speed) = progress_speed else {
            return Some(0.0);
        };
        let at_speed = 1.0 / speed;
        let seconds = progress_accel.map_or(at_speed, |accel| {
            let ramp = speed / accel;
            if at_speed <= ramp {
                2.0 * (1.0 / accel).sqrt()
            } else {
                at_speed + ramp
            }
        });
        seconds.is_finite().then_some(seconds)
    }

    /// Checks the workpiece against the declared limits for a rotary axis
    /// in profile order. Torque is worst-case static gravity torque only.
    pub fn check_workpiece(
        &self,
        axis_index: usize,
        workpiece: &Workpiece,
    ) -> Result<Vec<WorkpieceViolation>, WorkpieceError> {
        let axis = self
            .profile
            .rotary
            .get(axis_index)
            .ok_or(WorkpieceError::AxisIndex(axis_index))?;
        let load = axis
            .load
            .as_ref()
            .ok_or_else(|| WorkpieceError::MissingLoad(axis.name.clone()))?;
        load.check_workpiece(workpiece)
    }

    /// Evaluates the declared geometry even outside travel, for diagnostics.
    /// Use inverse solutions to select positions within travel.
    pub fn forward(
        &self,
        pose: &JointPose,
        tool: &ToolAssembly,
        work_offset: &WorkOffset,
    ) -> Result<ToolPose, SolveError> {
        self.validate_joint_pose(pose)?;
        self.forward_in_frame(pose, tool, &work_offset.frame()?)
    }

    fn forward_in_frame(
        &self,
        pose: &JointPose,
        tool: &ToolAssembly,
        frame: &PartFrame,
    ) -> Result<ToolPose, SolveError> {
        let mut axis = self.profile.tool_axis;
        let mut tip = self.profile.spindle_nose_mm - axis * tool.control_gauge_mm();
        for (rotary, &angle) in self.profile.rotary.iter().zip(&pose.rotary_deg).rev() {
            if rotary.side == Side::Head {
                tip = rotate_point(tip, rotary, angle);
                axis = axis.rotate(rotary.direction, angle);
            }
        }
        for (linear, &position) in self.profile.linear.iter().zip(&pose.linear_mm) {
            tip = tip + linear.tool_relative_direction() * position;
        }
        for (rotary, &angle) in self.profile.rotary.iter().zip(&pose.rotary_deg) {
            if rotary.side == Side::Table {
                tip = rotate_point(tip, rotary, -angle);
                axis = axis.rotate(rotary.direction, -angle);
            }
        }
        let tip = frame.to_part(tip - frame.origin_mm);
        if !tip.is_finite() {
            return Err(SolveError::NumericRange);
        }
        let axis = frame.to_part(axis);
        Ok(ToolPose {
            tip_mm: tip,
            axis: axis * axis.norm().recip(),
        })
    }

    pub fn inverse(
        &self,
        mut target: ToolPose,
        tool: &ToolAssembly,
        work_offset: &WorkOffset,
        options: InverseOptions<'_>,
    ) -> Result<InverseResult, SolveError> {
        if !target.tip_mm.is_finite() {
            return Err(SolveError::ToolPose);
        }
        target.axis = target
            .axis
            .unit_from_input()
            .map_err(|norm| SolveError::TargetAxis { norm })?;
        if !(0.0..=1.0).contains(&options.singularity_tolerance) {
            return Err(SolveError::SingularityTolerance);
        }
        if ![options.tip_tolerance_mm, options.axis_tolerance]
            .into_iter()
            .all(|tolerance| tolerance.is_finite() && tolerance >= 0.0)
        {
            return Err(SolveError::PoseTolerance);
        }
        if let Some(near) = options.near {
            self.validate_joint_pose(near)?;
        }
        let frame = work_offset.frame()?;
        let part_target = target;
        target.tip_mm = frame.origin_mm + frame.to_table(part_target.tip_mm);
        target.axis = frame.to_table(part_target.axis);
        if !target.tip_mm.is_finite() {
            return Err(SolveError::NumericRange);
        }
        let frame_roundoff = ROUNDOFF * (frame.origin_mm.norm() + part_target.tip_mm.norm());
        let factors = self.orientation_factors();
        let (branches, singular) = solve_orientation(
            &factors,
            self.profile.tool_axis,
            target.axis,
            options.singularity_tolerance,
            options.axis_tolerance,
        )?;
        let pole_angle_deg = self
            .profile
            .pole_cone_deg
            .zip(factors.first())
            .map(|(_, outer)| {
                outer
                    .direction
                    .cross(target.axis)
                    .norm()
                    .atan2(outer.direction.dot(target.axis).abs())
                    .to_degrees()
            });
        let mut result = InverseResult {
            singular,
            near_pole: pole_angle_deg
                .zip(self.profile.pole_cone_deg)
                .is_some_and(|(angle, cone)| angle <= cone + ANGLE_EPS_DEG),
            ..InverseResult::default()
        };
        let outer = factors.first();
        let inner = factors.get(1);
        let winding_reference = options.near.filter(|_| {
            self.profile
                .rotary
                .iter()
                .any(|axis| axis.kind == RotaryKind::Continuous)
        });
        let mut attempted = 0;
        let mut free_single_angle = None;
        for OrientationBranch {
            id: branch,
            roots: [a, b],
            angle_roundoff_rad,
            inner_snap_rad,
        } in branches
        {
            let mut accepted_windings = HashMap::new();
            let mut branch_degrees = [0.0; 2];
            for (factor, root) in factors.iter().zip([a, b]) {
                if let Some(root) = root {
                    branch_degrees[factor.index] = root.to_degrees() * factor.sign;
                }
            }
            let mut outer_windings =
                self.rotary_positions(outer, a, options.near, ANGLE_EPS_DEG)?;
            if factors.len() == 1 {
                if a.is_none() {
                    free_single_angle = outer_windings.first().map(|winding| winding.degrees);
                } else if let Some(preferred) = free_single_angle {
                    outer_windings.retain(|winding| winding.degrees != preferred);
                }
            }
            let inner_windings = self.rotary_positions(
                inner,
                b,
                options.near,
                ANGLE_EPS_DEG.max(inner_snap_rad.to_degrees()),
            )?;
            for inner_winding in inner_windings {
                let adjusted_outer = match (inner_winding.adjusted, outer, inner) {
                    (true, Some(outer), Some(inner)) => {
                        let middle = self
                            .profile
                            .tool_axis
                            .rotate(inner.direction, inner_winding.degrees * inner.sign);
                        let direction = outer.direction;
                        let root = projected_angle(
                            direction,
                            direction.cross(middle),
                            direction.cross(target.axis),
                        );
                        Some(self.rotary_positions(
                            Some(outer),
                            root,
                            options.near,
                            ANGLE_EPS_DEG,
                        )?)
                    }
                    _ => None,
                };
                for outer_winding in adjusted_outer.as_ref().unwrap_or(&outer_windings) {
                    let mut angles = [0.0; 2];
                    let mut angle_roundoff = [0.0; 2];
                    for ((factor, winding), roundoff) in factors
                        .iter()
                        .zip([outer_winding, &inner_winding])
                        .zip(angle_roundoff_rad)
                    {
                        angles[factor.index] = winding.degrees;
                        angle_roundoff[factor.index] = roundoff;
                    }
                    let choice = winding_reference.map(|near| {
                        let (turns, distance) = self.winding_choice(&angles, &branch_degrees, near);
                        ((turns, inner_winding.adjusted), distance)
                    });
                    if choice.is_some_and(|(key, distance)| {
                        accepted_windings
                            .get(&key)
                            .is_some_and(|&(_, best)| best <= distance)
                    }) {
                        continue;
                    }
                    if attempted >= MAX_CANDIDATES {
                        return Err(SolveError::Windings);
                    }
                    attempted += 1;
                    let rotary_deg = angles[..factors.len()].to_vec();
                    let pose = self.solve_linear(
                        target.tip_mm,
                        tool,
                        rotary_deg,
                        angle_roundoff,
                        frame_roundoff,
                    )?;
                    let violations = self.limit_violations(&pose);
                    let pose_mismatch = if violations.is_empty() {
                        let actual = self.forward_in_frame(&pose, tool, &frame)?;
                        let tip_error_mm = (actual.tip_mm - part_target.tip_mm).norm();
                        let axis_error = (actual.axis - part_target.axis).norm();
                        (!(tip_error_mm <= options.tip_tolerance_mm
                            && axis_error <= options.axis_tolerance))
                            .then_some(PoseMismatch {
                                tip_error_mm,
                                axis_error,
                            })
                    } else {
                        None
                    };
                    let solution = Solution {
                        pose,
                        branch,
                        pole_angle_deg,
                    };
                    if violations.is_empty() && pose_mismatch.is_none() {
                        if let Some((key, distance)) = choice {
                            if let Some((index, best)) = accepted_windings.get_mut(&key) {
                                result.solutions[*index] = solution;
                                *best = distance;
                                continue;
                            }
                            accepted_windings.insert(key, (result.solutions.len(), distance));
                        }
                        result.solutions.push(solution);
                    } else {
                        result.rejected.push(RejectedSolution {
                            solution,
                            violations,
                            pose_mismatch,
                        });
                    }
                }
            }
            if let Some(near) = winding_reference {
                let mut dominated = HashSet::new();
                for (&(turns, adjusted), &(index, _)) in &accepted_windings {
                    if !adjusted {
                        continue;
                    }
                    let Some(&(snapped, _)) = accepted_windings.get(&(turns, false)) else {
                        continue;
                    };
                    let adjusted_pose = &result.solutions[index];
                    let snapped_pose = &result.solutions[snapped];
                    if no_larger_step(adjusted_pose, snapped_pose, near) {
                        dominated.insert(snapped);
                    } else if no_larger_step(snapped_pose, adjusted_pose, near) {
                        dominated.insert(index);
                    }
                }
                if !dominated.is_empty() {
                    let mut index = 0;
                    result.solutions.retain(|_| {
                        let keep = !dominated.contains(&index);
                        index += 1;
                        keep
                    });
                }
            }
        }
        Ok(result)
    }

    fn winding_choice(
        &self,
        angles: &[f64; 2],
        branch_degrees: &[f64; 2],
        near: &JointPose,
    ) -> ([i32; 2], [f64; 2]) {
        let mut bounded = [0; 2];
        let mut motion = [0.0; 2];
        for (i, rotary) in self.profile.rotary.iter().enumerate() {
            match rotary.kind {
                // Tangency adjustments can shift the bounded angle slightly
                // without changing which turn of the branch it represents.
                RotaryKind::Bounded => {
                    bounded[i] = ((angles[i] - branch_degrees[i]) / 360.0).round() as i32;
                }
                RotaryKind::Continuous => motion[i] = (angles[i] - near.rotary_deg[i]).abs(),
            }
        }
        (
            bounded,
            [motion[0].max(motion[1]), motion[0].min(motion[1])],
        )
    }

    fn rotary_positions(
        &self,
        factor: Option<&Factor>,
        root: Option<f64>,
        near: Option<&JointPose>,
        tolerance_deg: f64,
    ) -> Result<Vec<Winding>, SolveError> {
        let Some(factor) = factor else {
            return Ok(vec![Winding::fixed(0.0)]);
        };
        let rotary = &self.profile.rotary[factor.index];
        let reference = near.map(|pose| pose.rotary_deg[factor.index]);
        if rotary.kind == RotaryKind::Continuous {
            let Some(root) = root else {
                return Ok(vec![Winding::fixed(reference.unwrap_or(0.0))]);
            };
            let root = principal_angle(root.to_degrees() * factor.sign);
            let Some(reference) = reference else {
                return Ok(vec![Winding::fixed(root)]);
            };
            let mut positions = continuous_windings(root, reference);
            // A snapped tangent root has a range of possible inner angles.
            // Even if winding rounds to the reference, its phase can differ
            // from the snapped root and require a different outer angle.
            let phase_error = phase_delta(root, reference).abs();
            if tolerance_deg > ANGLE_EPS_DEG && phase_error > 0.0 && phase_error <= tolerance_deg {
                positions.insert(
                    0,
                    Winding {
                        degrees: reference,
                        adjusted: true,
                    },
                );
            }
            return Ok(positions);
        }
        let travel = rotary.travel_deg.effective();
        if let Some(root) = root {
            windings(root.to_degrees() * factor.sign, travel, tolerance_deg)
        } else {
            Ok(vec![Winding::fixed(
                reference.unwrap_or(0.0).clamp(travel.min, travel.max),
            )])
        }
    }

    fn validate_joint_pose(&self, pose: &JointPose) -> Result<(), SolveError> {
        if pose.rotary_deg.len() != self.profile.rotary.len()
            || !pose
                .linear_mm
                .iter()
                .chain(&pose.rotary_deg)
                .all(|p| p.is_finite())
        {
            return Err(SolveError::JointPose);
        }
        Ok(())
    }

    fn orientation_factors(&self) -> Vec<Factor> {
        let axes = self.profile.rotary.iter().enumerate();
        axes.clone()
            .rev()
            .filter(|(_, axis)| axis.side == Side::Table)
            .map(|(index, axis)| Factor {
                index,
                direction: axis.direction,
                sign: -1.0,
            })
            .chain(
                axes.filter(|(_, axis)| axis.side == Side::Head)
                    .map(|(index, axis)| Factor {
                        index,
                        direction: axis.direction,
                        sign: 1.0,
                    }),
            )
            .collect()
    }

    fn solve_linear(
        &self,
        mut target: Vec3,
        tool: &ToolAssembly,
        rotary_deg: Vec<f64>,
        angle_roundoff: [f64; 2],
        frame_roundoff: f64,
    ) -> Result<JointPose, SolveError> {
        let rotations = self
            .profile
            .rotary
            .iter()
            .zip(&rotary_deg)
            .zip(angle_roundoff)
            .rev();
        let nose = self.profile.spindle_nose_mm;
        let gauge = tool.control_gauge_mm();
        let mut tip = nose - self.profile.tool_axis * gauge;
        let mut cartesian_roundoff =
            frame_roundoff + ROUNDOFF * (nose.norm() + gauge.abs() + target.norm());
        for ((rotary, &angle), solve_roundoff) in rotations {
            let point = match rotary.side {
                Side::Table => &mut target,
                Side::Head => &mut tip,
            };
            let offset = *point - rotary.pivot_mm;
            // Position errors accumulate across rotations; angle errors move the
            // point in proportion to its perpendicular distance from the axis.
            let lever = rotary.direction.cross(offset).norm();
            let radians_roundoff = solve_roundoff + f64::EPSILON * angle.abs().to_radians();
            cartesian_roundoff += ROUNDOFF
                * (point.norm() + rotary.pivot_mm.norm() + offset.norm())
                + radians_roundoff * lever;
            *point = rotary.pivot_mm + offset.rotate(rotary.direction, angle);
        }
        let delta = target - tip;
        let [a, b, c] = self
            .profile
            .linear
            .each_ref()
            .map(LinearAxis::tool_relative_direction);
        let normals = [b.cross(c), c.cross(a), a.cross(b)];
        let det = a.dot(normals[0]);
        let mut linear_mm = normals.map(|normal| delta.dot(normal) / det);
        if !linear_mm.iter().all(|p| p.is_finite()) {
            return Err(SolveError::NumericRange);
        }
        // Each inverse-basis row amplifies roundoff in the Cartesian tip.
        cartesian_roundoff +=
            ROUNDOFF * linear_mm.iter().map(|position| position.abs()).sum::<f64>();
        for ((position, axis), normal) in
            linear_mm.iter_mut().zip(&self.profile.linear).zip(normals)
        {
            let travel = axis.travel_mm.effective();
            let clamped = position.clamp(travel.min, travel.max);
            if (*position - clamped).abs() <= cartesian_roundoff * (normal.norm() / det.abs()) {
                *position = clamped;
            }
        }
        Ok(JointPose {
            linear_mm,
            rotary_deg,
        })
    }

    fn limit_violations(&self, pose: &JointPose) -> Vec<LimitViolation> {
        self.profile
            .linear
            .iter()
            .zip(pose.linear_mm)
            .map(|(axis, position)| (&axis.name, axis.travel_mm.effective(), position))
            .chain(
                self.profile
                    .rotary
                    .iter()
                    .zip(&pose.rotary_deg)
                    .filter(|(axis, _)| axis.kind == RotaryKind::Bounded)
                    .map(|(axis, &position)| (&axis.name, axis.travel_deg.effective(), position)),
            )
            .filter(|(_, travel, position)| !travel.contains(*position))
            .map(|(axis, travel, position)| LimitViolation {
                axis: axis.clone(),
                position,
                travel,
            })
            .collect()
    }

    /// Minimises the largest fraction of any joint's allowed step, with no rotary wrapping.
    /// Refuses the best candidate if any axis exceeds its limit. This is not a path check.
    pub fn choose_nearest<'a>(
        &self,
        result: &'a InverseResult,
        previous: &JointPose,
        limits: &StepLimits,
    ) -> Result<&'a Solution, NearestError> {
        self.validate_joint_pose(previous)
            .map_err(|_| NearestError::JointPose)?;
        if limits.rotary_deg.len() != self.profile.rotary.len()
            || !limits
                .linear_mm
                .iter()
                .chain(&limits.rotary_deg)
                .all(|limit| limit.is_finite() && *limit > 0.0)
        {
            return Err(NearestError::StepLimits);
        }
        let axes = self
            .profile
            .linear
            .iter()
            .map(|axis| &axis.name)
            .chain(self.profile.rotary.iter().map(|axis| &axis.name));
        let limits = limits.linear_mm.iter().chain(&limits.rotary_deg).copied();
        let mut best = None;
        let mut best_ratio = f64::INFINITY;
        for solution in &result.solutions {
            self.validate_joint_pose(&solution.pose)
                .map_err(|_| NearestError::JointPose)?;
            let delta = solution.delta(previous).ok_or(NearestError::JointPose)?;
            let worst = axes
                .clone()
                .zip(limits.clone())
                .zip(delta.linear_mm.into_iter().chain(delta.rotary_deg))
                .map(|((axis, limit), delta)| (delta.abs() / limit, axis, delta, limit))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .ok_or(NearestError::NoSolution)?;
            if best.is_none() || worst.0 < best_ratio {
                best_ratio = worst.0;
                best = Some((solution, worst.1, worst.2, worst.3));
            }
        }
        let (best, axis, delta, limit) = best.ok_or(NearestError::NoSolution)?;
        if best_ratio > 1.0 {
            return Err(NearestError::StepExceeded {
                axis: axis.clone(),
                delta,
                limit,
            });
        }
        Ok(best)
    }
}

fn no_larger_step(a: &Solution, b: &Solution, near: &JointPose) -> bool {
    let (Some(a), Some(b)) = (a.delta(near), b.delta(near)) else {
        return false;
    };
    a.linear_mm
        .into_iter()
        .chain(a.rotary_deg)
        .zip(b.linear_mm.into_iter().chain(b.rotary_deg))
        .all(|(a, b)| a.abs() <= b.abs())
}

fn principal_angle(degrees: f64) -> f64 {
    let wrapped = degrees % 360.0;
    if wrapped > 180.0 {
        wrapped - 360.0
    } else if wrapped <= -180.0 {
        wrapped + 360.0
    } else {
        wrapped
    }
}

fn phase_delta(root: f64, angle: f64) -> f64 {
    principal_angle(root - angle % 360.0)
}

fn continuous_windings(root: f64, reference: f64) -> Vec<Winding> {
    let wind_near = |near| near + phase_delta(root, near);
    let phase_error = |angle: f64| phase_delta(root, angle).abs();
    let mut wound = wind_near(reference);
    let distance = |angle: f64| (angle - reference).abs();
    let mut positions = vec![Winding::fixed(wound)];
    let mut best_error = phase_error(wound);
    let exponent = |angle: f64| angle.to_bits() & f64::INFINITY.to_bits();
    let mut band_start = f64::from_bits(exponent(wound));
    // A nonzero phase error can move the control point past a linear
    // limit even when the orientation is within tolerance.
    while best_error > 0.0 && band_start > 360.0 {
        let magnitude = wound.abs();
        if magnitude.next_up() - magnitude >= 8.0 {
            // At coarse spacings (powers of two >= 8°), 45 adjacent
            // floats cover the phase cycle because 360 = 8 × 45.
            let nearby = std::iter::successors(Some(wound), |angle| Some(angle.next_down()))
                .take(46)
                .chain(
                    std::iter::successors(Some(wound.next_up()), |angle| Some(angle.next_up()))
                        .take(45),
                );
            let mut improving: Vec<_> = nearby
                .filter(|&angle| phase_error(angle) < best_error)
                .collect();
            improving.sort_by(|&a, &b| distance(a).total_cmp(&distance(b)));
            for angle in improving {
                let error = phase_error(angle);
                if error < best_error {
                    positions.push(Winding::fixed(angle));
                    best_error = error;
                }
            }
        }
        if best_error == 0.0 {
            break;
        }
        // Finer float grids can represent phases lost to rounding in the
        // current grid. Probe the closest turn just inside the next grid.
        let inward = band_start.next_down();
        let probe = if band_start - inward >= 8.0 {
            inward
        } else {
            band_start - 180.0
        };
        wound = wind_near(probe.copysign(reference));
        band_start = f64::from_bits(exponent(inward));
        let error = phase_error(wound);
        if error < best_error {
            positions.push(Winding::fixed(wound));
            best_error = error;
        }
    }
    if !positions.iter().any(|winding| winding.degrees == root) {
        positions.push(Winding::fixed(root));
    }
    positions.sort_by(|a, b| distance(a.degrees).total_cmp(&distance(b.degrees)));
    positions
}

fn rotate_point(point: Vec3, axis: &RotaryAxis, angle: f64) -> Vec3 {
    axis.pivot_mm + (point - axis.pivot_mm).rotate(axis.direction, angle)
}

struct Factor {
    index: usize,
    direction: Vec3,
    sign: f64,
}

struct OrientationBranch {
    id: Branch,
    roots: [Option<f64>; 2],
    angle_roundoff_rad: [f64; 2],
    inner_snap_rad: f64,
}

impl OrientationBranch {
    fn single(roots: [Option<f64>; 2], radii: [f64; 2]) -> Self {
        Self {
            id: Branch::Single,
            roots,
            angle_roundoff_rad: std::array::from_fn(|i| {
                roots[i].map_or(0.0, |_| chord_to_angle(ROUNDOFF, radii[i]))
            }),
            inner_snap_rad: 0.0,
        }
    }
}

fn chord_to_angle(chord: f64, radius: f64) -> f64 {
    2.0 * (chord / (2.0 * radius)).min(1.0).asin()
}

fn solve_orientation(
    factors: &[Factor],
    home: Vec3,
    target: Vec3,
    tolerance: f64,
    axis_tolerance: f64,
) -> Result<(Vec<OrientationBranch>, bool), SolveError> {
    match factors {
        [] if (target - home).norm() <= ORIENTATION_EPS => {
            Ok((vec![OrientationBranch::single([None; 2], [0.0; 2])], false))
        }
        [outer] => {
            let direction = outer.direction;
            let home_projection = direction.cross(home);
            let target_projection = direction.cross(target);
            let home_radius = home_projection.norm();
            let target_radius = target_projection.norm();
            let max_axis_error = (home_radius + target_radius).hypot(direction.dot(home - target));
            let free = home_radius <= EPS && max_axis_error <= axis_tolerance;
            let angle = if free {
                (home_radius > 0.0 && target_radius > 0.0).then(|| {
                    signed_projection_angle(
                        direction,
                        home_projection * home_radius.max(f64::MIN_POSITIVE).recip(),
                        target_projection * target_radius.max(f64::MIN_POSITIVE).recip(),
                    )
                })
            } else {
                projected_angle(direction, home_projection, target_projection)
            };
            let actual = angle.map_or(home, |angle| home.rotate(direction, angle.to_degrees()));
            if (actual - target).norm() > axis_tolerance {
                return Err(unreachable(actual, target));
            }
            let mut branches = Vec::new();
            if free && angle.is_some() {
                branches.push(OrientationBranch::single([None; 2], [0.0; 2]));
            }
            branches.push(OrientationBranch::single([angle, None], [home_radius, 0.0]));
            Ok((
                branches,
                free || target_radius <= tolerance || angle.is_none(),
            ))
        }
        [outer, inner] => solve_two(outer.direction, inner.direction, home, target, tolerance),
        _ => Err(unreachable(home, target)),
    }
}

fn unreachable(actual: Vec3, target: Vec3) -> SolveError {
    SolveError::UnreachableOrientation {
        miss_deg: actual.angle_deg(target),
    }
}

fn rotation_angle(axis: Vec3, from: Vec3, to: Vec3) -> Result<Option<f64>, SolveError> {
    let a = axis.cross(from);
    let b = axis.cross(to);
    let radius = a.norm();
    let angle = projected_angle(axis, a, b);
    if (axis.dot(from - to)).abs() > ORIENTATION_EPS || (radius - b.norm()).abs() > ORIENTATION_EPS
    {
        let actual = angle.map_or(from, |angle| from.rotate(axis, angle.to_degrees()));
        return Err(unreachable(actual, to));
    }
    Ok(angle)
}

fn projected_angle(axis: Vec3, a: Vec3, b: Vec3) -> Option<f64> {
    if a.norm() <= EPS && b.norm() <= EPS {
        None
    } else {
        Some(signed_projection_angle(axis, a, b))
    }
}

fn signed_projection_angle(axis: Vec3, a: Vec3, b: Vec3) -> f64 {
    axis.dot(a.cross(b)).atan2(a.dot(b))
}

fn solve_two(
    outer: Vec3,
    inner: Vec3,
    home: Vec3,
    target: Vec3,
    tolerance: f64,
) -> Result<(Vec<OrientationBranch>, bool), SolveError> {
    if inner.cross(home).norm() <= EPS {
        let angle = rotation_angle(outer, home, target)?;
        let radii = [outer.cross(home).norm(), 0.0];
        return Ok((vec![OrientationBranch::single([angle, None], radii)], true));
    }
    let target_radius = outer.cross(target).norm();
    if target_radius <= EPS {
        let angle = rotation_angle(inner, home, target)?;
        let radii = [0.0, inner.cross(home).norm()];
        return Ok((vec![OrientationBranch::single([None, angle], radii)], true));
    }

    // Paden–Kahan subproblem 2: intersect the two rotation circles to find
    // the intermediate axis, using a basis in the plane normal to the inner axis.
    let normal = inner.cross(outer);
    let sine = normal.norm();
    let n = normal * sine.recip();
    let home_radius = inner.cross(home).norm();
    let unreachable_orientation = || {
        let center = outer.dot(inner) * inner.dot(home);
        let span = sine * home_radius;
        let projection = outer.dot(target).clamp(-1.0, 1.0);
        let nearest = projection
            .clamp(center - span, center + span)
            .clamp(-1.0, 1.0);
        SolveError::UnreachableOrientation {
            miss_deg: (projection.acos() - nearest.acos()).abs().to_degrees(),
        }
    };
    let (center, e, radius, x) = if home_radius <= target_radius {
        let center = inner * inner.dot(home);
        (
            center,
            n.cross(inner),
            home_radius,
            outer.dot(target - center) / sine,
        )
    } else {
        let center = outer * outer.dot(target);
        (
            center,
            outer.cross(n),
            target_radius,
            inner.dot(home - center) / sine,
        )
    };
    if x.abs() > radius + ORIENTATION_EPS {
        return Err(unreachable_orientation());
    }
    let x = x.clamp(-radius, radius);
    // Snap projection roundoff before the square root amplifies it.
    let tangent_eps = (ROUNDOFF / sine).min(ORIENTATION_EPS);
    let height_sq_roundoff = 2.0 * radius * tangent_eps;
    let (x, y, inner_snap_rad) = if radius - x.abs() <= tangent_eps {
        (
            radius.copysign(x),
            0.0,
            chord_to_angle(height_sq_roundoff.sqrt(), home_radius),
        )
    } else {
        (x, ((radius - x.abs()) * (radius + x.abs())).sqrt(), 0.0)
    };
    // Propagate the intersection error through the square root and the two
    // angle projections; a small circle height can amplify angle roundoff.
    let height_roundoff = (height_sq_roundoff / y).min(height_sq_roundoff.sqrt());
    let middle_roundoff = tangent_eps.hypot(height_roundoff) + ROUNDOFF;
    let angle_roundoff_rad = [
        chord_to_angle(middle_roundoff, target_radius),
        chord_to_angle(middle_roundoff, home_radius),
    ];
    let mut branches = Vec::new();
    for (branch, height) in [(Branch::Positive, y), (Branch::Negative, -y)] {
        if y == 0.0 && branch == Branch::Negative {
            continue;
        }
        let middle = center + e * x + n * height;
        let (Ok(a), Ok(b)) = (
            rotation_angle(outer, middle, target),
            rotation_angle(inner, home, middle),
        ) else {
            continue;
        };
        branches.push(OrientationBranch {
            id: branch,
            roots: [a, b],
            angle_roundoff_rad,
            inner_snap_rad,
        });
    }
    if branches.is_empty() {
        return Err(unreachable_orientation());
    }
    Ok((branches, target_radius <= tolerance || y <= tolerance))
}

struct Winding {
    degrees: f64,
    adjusted: bool,
}

impl Winding {
    fn fixed(degrees: f64) -> Self {
        Self {
            degrees,
            adjusted: false,
        }
    }
}

fn windings(root: f64, travel: Travel, tolerance_deg: f64) -> Result<Vec<Winding>, SolveError> {
    let first = ((travel.min - tolerance_deg - root) / 360.0).ceil();
    let last = ((travel.max + tolerance_deg - root) / 360.0).floor();
    if first > last {
        let below = root + 360.0 * last;
        let above = root + 360.0 * first;
        return Ok(vec![Winding::fixed(
            if travel.min - below <= above - travel.max {
                below
            } else {
                above
            },
        )]);
    }
    let mut values: Vec<_> = (first as i64..=last as i64)
        .map(|turn| {
            let angle = root + 360.0 * turn as f64;
            let degrees = angle.clamp(travel.min, travel.max);
            Winding {
                degrees,
                adjusted: degrees != angle,
            }
        })
        .collect();
    values.dedup_by_key(|winding| winding.degrees);
    Ok(values)
}
