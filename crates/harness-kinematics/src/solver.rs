use thiserror::Error;

use crate::machine::{Layout, MachineProfile, ProfileError, RotaryAxis, Side, Travel};
use crate::math::{Vec3, EPS};
use crate::tool::ToolAssembly;

const ORIENTATION_EPS: f64 = 1e-10;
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
}

impl Default for InverseOptions<'_> {
    fn default() -> Self {
        Self {
            near: None,
            singularity_tolerance: 1e-8,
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
        let mut count = 0;
        for (branch, roots) in branches {
            let mut angles = [vec![0.0], vec![0.0]];
            for (factor, root) in factors.iter().zip(roots) {
                let travel = self.profile.rotary[factor.index].travel_deg;
                let reference = options
                    .near
                    .map_or(0.0, |near| near.rotary_deg[factor.index]);
                angles[factor.index] = if let Some(root) = root {
                    windings(root.to_degrees() * factor.sign, travel)?
                } else {
                    vec![reference.clamp(travel.min, travel.max)]
                };
            }
            let [first, second] = angles;
            count += first.len() * second.len();
            if count > MAX_CANDIDATES {
                return Err(SolveError::Windings);
            }
            for &a in &first {
                for &b in &second {
                    let rotary_deg = [a, b].into_iter().take(factors.len()).collect();
                    let pose = self.solve_linear(target.tip_mm, tool, rotary_deg)?;
                    let violations = self.limit_violations(&pose);
                    let solution = Solution { pose, branch };
                    if violations.is_empty() {
                        result.solutions.push(solution);
                    } else {
                        result.rejected.push(RejectedSolution {
                            solution,
                            violations,
                        });
                    }
                }
            }
        }
        Ok(result)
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
        let mut tip =
            self.profile.spindle_nose_mm - self.profile.tool_axis * tool.gauge_length_mm();
        for (rotary, &angle) in rotations {
            match rotary.side {
                Side::Table => target = rotate_point(target, rotary, angle),
                Side::Head => tip = rotate_point(tip, rotary, angle),
            }
        }
        let delta = target - tip;
        let [a, b, c] = self.profile.linear.each_ref().map(|axis| axis.direction);
        let det = a.dot(b.cross(c));
        let mut linear_mm =
            [b.cross(c), c.cross(a), a.cross(b)].map(|normal| delta.dot(normal) / det);
        if !linear_mm.iter().all(|p| p.is_finite()) {
            return Err(SolveError::NumericRange);
        }
        for (position, axis) in linear_mm.iter_mut().zip(&self.profile.linear) {
            let clamped = position.clamp(axis.travel_mm.min, axis.travel_mm.max);
            if (*position - clamped).abs() <= ORIENTATION_EPS {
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

type OrientationBranch = (Branch, [Option<f64>; 2]);

fn solve_orientation(
    factors: &[Factor],
    home: Vec3,
    target: Vec3,
    tolerance: f64,
) -> Result<(Vec<OrientationBranch>, bool), SolveError> {
    match factors {
        [] if (target - home).norm() <= ORIENTATION_EPS => {
            Ok((vec![(Branch::Single, [None; 2])], false))
        }
        [outer] => {
            let angle = rotation_angle(outer.direction, home, target)?;
            Ok((
                vec![(Branch::Single, [angle, None])],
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
    if radius <= EPS && b.norm() <= EPS {
        return Ok(None);
    }
    Ok(Some(axis.dot(a.cross(b)).atan2(a.dot(b))))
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
        return Ok((vec![(Branch::Single, [angle, None])], true));
    }
    let target_radius = outer.cross(target).norm();
    if target_radius <= EPS {
        let angle = rotation_angle(inner, home, target)?;
        return Ok((vec![(Branch::Single, [None, angle])], true));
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
    let (x, y) = if radius - x.abs() <= tangent_eps {
        (radius.copysign(x), 0.0)
    } else {
        (x, ((radius - x.abs()) * (radius + x.abs())).sqrt())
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
        branches.push((branch, [a, b]));
    }
    if branches.is_empty() {
        return Err(SolveError::UnreachableOrientation);
    }
    Ok((branches, target_radius <= tolerance || y <= tolerance))
}

fn windings(root: f64, travel: Travel) -> Result<Vec<f64>, SolveError> {
    const ANGLE_EPS: f64 = 1e-9;
    let first = ((travel.min - ANGLE_EPS - root) / 360.0).ceil();
    let last = ((travel.max + ANGLE_EPS - root) / 360.0).floor();
    if first.abs().max(last.abs()) >= (1_u64 << 53) as f64 || last - first >= MAX_CANDIDATES as f64
    {
        return Err(SolveError::Windings);
    }
    if first > last {
        let below = root + 360.0 * last;
        let above = root + 360.0 * first;
        return Ok(vec![if travel.min - below <= above - travel.max {
            below
        } else {
            above
        }]);
    }
    let mut values: Vec<_> = (first as i64..=last as i64)
        .map(|turn| (root + 360.0 * turn as f64).clamp(travel.min, travel.max))
        .collect();
    values.dedup();
    Ok(values)
}
