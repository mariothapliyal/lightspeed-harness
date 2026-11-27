use thiserror::Error;

use crate::machine::{Layout, MachineProfile, ProfileError, RotaryAxis, Side, Travel};
use crate::math::{Vec3, EPS};
use crate::tool::ToolAssembly;

const ORIENTATION_EPS: f64 = 1e-10;
const ANGLE_EPS_DEG: f64 = 1e-9;
const MAX_CANDIDATES: usize = 100_000;

#[derive(Debug, Clone, PartialEq)]
pub struct JointPose {
    pub linear_mm: [f64; 3],
    /// Angles in machine profile order, including complete turns.
    pub rotary_deg: Vec<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolPose {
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
    /// Maximum Euclidean forward tip error, in mm (default 1e-9).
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
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SolveError {
    #[error("joint pose must contain finite positions and match the machine axis count")]
    JointPose,
    #[error("tool pose must contain a finite tip and a unit axis")]
    ToolPose,
    #[error("singularity tolerance must be between zero and one")]
    SingularityTolerance,
    #[error("forward pose tolerances must be finite and nonnegative")]
    PoseTolerance,
    #[error("the declared axes cannot reach the requested tool orientation")]
    UnreachableOrientation,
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
        profile.validate()?;
        Ok(Self { profile })
    }

    pub fn profile(&self) -> &MachineProfile {
        &self.profile
    }

    pub fn layout(&self) -> Layout {
        self.profile.layout()
    }

    /// Evaluates the declared geometry even outside travel, for diagnostics.
    /// Use inverse solutions to select positions within travel.
    pub fn forward(&self, pose: &JointPose, tool: &ToolAssembly) -> Result<ToolPose, SolveError> {
        self.validate_joint_pose(pose)?;
        let mut axis = self.profile.tool_axis;
        let mut tip = self.profile.spindle_nose_mm - axis * tool.gauge_length_mm();
        for (rotary, &angle) in self.profile.rotary.iter().zip(&pose.rotary_deg).rev() {
            if rotary.side == Side::Head {
                tip = rotate_point(tip, rotary, angle);
                axis = axis.rotate(rotary.direction, angle);
            }
        }
        for (linear, &position) in self.profile.linear.iter().zip(&pose.linear_mm) {
            tip = tip + linear.direction * position;
        }
        for (rotary, &angle) in self.profile.rotary.iter().zip(&pose.rotary_deg) {
            if rotary.side == Side::Table {
                tip = rotate_point(tip, rotary, -angle);
                axis = axis.rotate(rotary.direction, -angle);
            }
        }
        if !tip.is_finite() {
            return Err(SolveError::NumericRange);
        }
        Ok(ToolPose {
            tip_mm: tip,
            axis: axis * axis.norm().recip(),
        })
    }

    pub fn inverse(
        &self,
        target: ToolPose,
        tool: &ToolAssembly,
        options: InverseOptions<'_>,
    ) -> Result<InverseResult, SolveError> {
        if !target.tip_mm.is_finite() || !target.axis.is_unit() {
            return Err(SolveError::ToolPose);
        }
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
        let factors = self.orientation_factors();
        let (branches, singular) = solve_orientation(
            &factors,
            self.profile.tool_axis,
            target.axis,
            options.singularity_tolerance,
        )?;
        let mut result = InverseResult {
            singular,
            ..InverseResult::default()
        };
        let outer = factors.first();
        let inner = factors.get(1);
        for (branch, [a, b], inner_uncertainty) in branches {
            let outer_windings = self.rotary_positions(outer, a, options.near, ANGLE_EPS_DEG)?;
            let inner_windings = self.rotary_positions(
                inner,
                b,
                options.near,
                ANGLE_EPS_DEG.max(inner_uncertainty.to_degrees()),
            )?;
            for inner_winding in inner_windings {
                let adjusted_outer = match (inner_winding.clamped, outer, inner) {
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
                    if result.solutions.len() + result.rejected.len() >= MAX_CANDIDATES {
                        return Err(SolveError::Windings);
                    }
                    let mut angles = [0.0; 2];
                    for (factor, winding) in factors.iter().zip([outer_winding, &inner_winding]) {
                        angles[factor.index] = winding.degrees;
                    }
                    let rotary_deg = angles[..factors.len()].to_vec();
                    let pose = self.solve_linear(target.tip_mm, tool, rotary_deg)?;
                    let violations = self.limit_violations(&pose);
                    let pose_mismatch = if violations.is_empty() {
                        let actual = self.forward(&pose, tool)?;
                        let tip_error_mm = (actual.tip_mm - target.tip_mm).norm();
                        let axis_error = (actual.axis - target.axis).norm();
                        (!(tip_error_mm <= options.tip_tolerance_mm
                            && axis_error <= options.axis_tolerance))
                            .then_some(PoseMismatch {
                                tip_error_mm,
                                axis_error,
                            })
                    } else {
                        None
                    };
                    let solution = Solution { pose, branch };
                    if violations.is_empty() && pose_mismatch.is_none() {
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
        }
        Ok(result)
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
        let travel = self.profile.rotary[factor.index].travel_deg;
        if let Some(root) = root {
            windings(root.to_degrees() * factor.sign, travel, tolerance_deg)
        } else {
            let reference = near.map_or(0.0, |pose| pose.rotary_deg[factor.index]);
            Ok(vec![Winding::fixed(
                reference.clamp(travel.min, travel.max),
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
    ) -> Result<JointPose, SolveError> {
        let rotations = self.profile.rotary.iter().zip(&rotary_deg).rev();
        let nose = self.profile.spindle_nose_mm;
        let gauge = tool.gauge_length_mm();
        let mut tip = nose - self.profile.tool_axis * gauge;
        // A rotation about an offset pivot can cancel large Cartesian terms.
        let mut scale = nose.norm().max(gauge).max(target.norm()).max(tip.norm());
        for (rotary, &angle) in rotations {
            match rotary.side {
                Side::Table => target = rotate_point(target, rotary, angle),
                Side::Head => tip = rotate_point(tip, rotary, angle),
            }
            scale = scale
                .max(rotary.pivot_mm.norm())
                .max(target.norm())
                .max(tip.norm());
        }
        let delta = target - tip;
        let [a, b, c] = self.profile.linear.each_ref().map(|axis| axis.direction);
        let normals = [b.cross(c), c.cross(a), a.cross(b)];
        let det = a.dot(normals[0]);
        let mut linear_mm = normals.map(|normal| delta.dot(normal) / det);
        if !linear_mm.iter().all(|p| p.is_finite()) {
            return Err(SolveError::NumericRange);
        }
        let scale = linear_mm
            .iter()
            .fold(scale, |scale, position| scale.max(position.abs()));
        // Each inverse-basis row amplifies roundoff in the Cartesian tip.
        let cartesian_roundoff = 8.0 * f64::EPSILON * scale;
        for ((position, axis), normal) in
            linear_mm.iter_mut().zip(&self.profile.linear).zip(normals)
        {
            let clamped = position.clamp(axis.travel_mm.min, axis.travel_mm.max);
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
            .map(|(axis, position)| (&axis.name, axis.travel_mm, position))
            .chain(
                self.profile
                    .rotary
                    .iter()
                    .zip(&pose.rotary_deg)
                    .map(|(axis, &position)| (&axis.name, axis.travel_deg, position)),
            )
            .filter(|(_, travel, position)| !travel.contains(*position))
            .map(|(axis, travel, position)| LimitViolation {
                axis: axis.clone(),
                position,
                travel,
            })
            .collect()
    }
}

/// Chooses the valid solution with least Euclidean rotary travel, without
/// wrapping angles. An incompatible previous rotary pose yields no choice.
pub fn choose_nearest<'a>(result: &'a InverseResult, previous: &JointPose) -> Option<&'a Solution> {
    if !previous.rotary_deg.iter().all(|p| p.is_finite()) {
        return None;
    }
    let distance = |solution: &Solution| {
        solution
            .pose
            .rotary_deg
            .iter()
            .zip(&previous.rotary_deg)
            .fold(0.0_f64, |distance, (a, b)| distance.hypot(a - b))
    };
    result
        .solutions
        .iter()
        .filter(|s| s.pose.rotary_deg.len() == previous.rotary_deg.len())
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

fn rotate_point(point: Vec3, axis: &RotaryAxis, angle: f64) -> Vec3 {
    axis.pivot_mm + (point - axis.pivot_mm).rotate(axis.direction, angle)
}

struct Factor {
    index: usize,
    direction: Vec3,
    sign: f64,
}

// The final field is the inner angle uncertainty (radians) at a snapped tangency.
type OrientationBranch = (Branch, [Option<f64>; 2], f64);

fn solve_orientation(
    factors: &[Factor],
    home: Vec3,
    target: Vec3,
    tolerance: f64,
) -> Result<(Vec<OrientationBranch>, bool), SolveError> {
    match factors {
        [] if (target - home).norm() <= ORIENTATION_EPS => {
            Ok((vec![(Branch::Single, [None; 2], 0.0)], false))
        }
        [outer] => {
            let angle = rotation_angle(outer.direction, home, target)?;
            Ok((
                vec![(Branch::Single, [angle, None], 0.0)],
                outer.direction.cross(target).norm() <= tolerance || angle.is_none(),
            ))
        }
        [outer, inner] => solve_two(outer.direction, inner.direction, home, target, tolerance),
        _ => Err(SolveError::UnreachableOrientation),
    }
}

fn rotation_angle(axis: Vec3, from: Vec3, to: Vec3) -> Result<Option<f64>, SolveError> {
    let a = axis.cross(from);
    let b = axis.cross(to);
    let radius = a.norm();
    if (axis.dot(from - to)).abs() > ORIENTATION_EPS || (radius - b.norm()).abs() > ORIENTATION_EPS
    {
        return Err(SolveError::UnreachableOrientation);
    }
    Ok(projected_angle(axis, a, b))
}

fn projected_angle(axis: Vec3, a: Vec3, b: Vec3) -> Option<f64> {
    if a.norm() <= EPS && b.norm() <= EPS {
        None
    } else {
        Some(axis.dot(a.cross(b)).atan2(a.dot(b)))
    }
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
        return Ok((vec![(Branch::Single, [angle, None], 0.0)], true));
    }
    let target_radius = outer.cross(target).norm();
    if target_radius <= EPS {
        let angle = rotation_angle(inner, home, target)?;
        return Ok((vec![(Branch::Single, [None, angle], 0.0)], true));
    }

    // Paden–Kahan subproblem 2: intersect the two rotation circles to find
    // the intermediate axis, using a basis in the plane normal to the inner axis.
    let normal = inner.cross(outer);
    let sine = normal.norm();
    let n = normal * sine.recip();
    let home_radius = inner.cross(home).norm();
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
        return Err(SolveError::UnreachableOrientation);
    }
    let x = x.clamp(-radius, radius);
    // Snap projection roundoff before the square root amplifies it.
    let tangent_eps = (8.0 * f64::EPSILON / sine).min(ORIENTATION_EPS);
    let (x, y, inner_uncertainty) = if radius - x.abs() <= tangent_eps {
        let chord = (2.0 * radius * tangent_eps).sqrt();
        let angle = 2.0 * (chord / (2.0 * home_radius)).min(1.0).asin();
        (radius.copysign(x), 0.0, angle)
    } else {
        (x, ((radius - x.abs()) * (radius + x.abs())).sqrt(), 0.0)
    };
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
        branches.push((branch, [a, b], inner_uncertainty));
    }
    if branches.is_empty() {
        return Err(SolveError::UnreachableOrientation);
    }
    Ok((branches, target_radius <= tolerance || y <= tolerance))
}

struct Winding {
    degrees: f64,
    clamped: bool,
}

impl Winding {
    fn fixed(degrees: f64) -> Self {
        Self {
            degrees,
            clamped: false,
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
                clamped: degrees != angle,
            }
        })
        .collect();
    values.dedup_by_key(|winding| winding.degrees);
    Ok(values)
}
