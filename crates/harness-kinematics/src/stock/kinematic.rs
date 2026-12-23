use crate::work_offset::PartFrame;
use crate::{JointPose, Machine, Side, ToolAssembly, Vec3};

use super::{
    interval::{norm, Interval as I, Vector},
    vector, Placement,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyFrame {
    /// Fixed to the base, independent of every joint.
    Machine,
    Part,
    /// Translates with the head-side linear axes, without head rotation.
    HeadLinear,
    /// Translates with the table-side linear axes, without table rotation.
    TableLinear,
    /// Carried by the table linear axes and the indicated profile rotary.
    Table(usize),
    /// Carried by the head linear axes and the indicated profile rotary.
    Head(usize),
}

pub(super) struct JointMotion<'a> {
    pub machine: &'a Machine,
    pub tool: &'a ToolAssembly,
    pub frame: &'a PartFrame,
    pub start: &'a JointPose,
    pub end: &'a JointPose,
}

impl JointMotion<'_> {
    pub(super) fn is_stationary(&self) -> bool {
        self.start.linear_mm == self.end.linear_mm && self.start.rotary_deg == self.end.rotary_deg
    }

    pub(super) fn has_rotary_motion(&self) -> bool {
        self.start.rotary_deg != self.end.rotary_deg
    }

    /// Whether frames `a` and `b` move relative to each other during this move.
    pub(super) fn relative_motion_between(&self, a: BodyFrame, b: BodyFrame) -> bool {
        if a == b {
            return false;
        }
        let profile = self.machine.profile();
        let side_a = linear_side(a);
        let side_b = linear_side(b);
        if side_a != side_b {
            for (i, joint) in profile.linear.iter().enumerate() {
                let side = Some(joint.side);
                if (side_a == side || side_b == side)
                    && self.start.linear_mm[i] != self.end.linear_mm[i]
                {
                    return true;
                }
            }
        }
        for (i, joint) in profile.rotary.iter().enumerate() {
            if includes(a, i, joint.side) != includes(b, i, joint.side)
                && self.start.rotary_deg[i] != self.end.rotary_deg[i]
            {
                return true;
            }
        }
        false
    }

    pub fn at(&self, t: I) -> Placement {
        self.tool_at(BodyFrame::Part, t)
    }

    /// Whether the move is a straight line along the tool axis, away from the
    /// tip, with no rotary motion. Joint positions are rounded to binary64, so
    /// a true axial line still has a sideways part near 1e-16 of its position;
    /// up to 1e-10 of the length counts as none.
    pub(super) fn is_axial_retract(&self) -> bool {
        if self.start.rotary_deg != self.end.rotary_deg {
            return false;
        }
        let [a, b, c] = self.control_on_head(I::point(0.0), None).1;
        let v @ [x, y, z] = self.with_linear_velocity([I::point(0.0); 3]);
        let len_hi = norm(v).hi;
        if len_hi <= 0.0 || dot(v, [a, b, c]).lo <= 0.0 {
            return false;
        }
        let cross = [y * c - z * b, z * a - x * c, x * b - y * a];
        cross
            .into_iter()
            .all(|component| component.lo.abs().max(component.hi.abs()) <= 1e-10 * len_hi)
    }

    fn with_linear_velocity(&self, mut velocity: Vector) -> Vector {
        for (i, joint) in self.machine.profile().linear.iter().enumerate() {
            let delta = I::sum_points(self.end.linear_mm[i], -self.start.linear_mm[i]);
            velocity = add(
                velocity,
                scale(vector(joint.tool_relative_direction()), delta),
            );
        }
        velocity
    }

    /// Upper and lower bounds on tip speed and tipward speed per unit of joint progress.
    pub(super) fn cutting_motion(&self, t: I) -> [I; 2] {
        let profile = self.machine.profile();
        let axis = vector(profile.tool_axis);
        let tip = sub(
            vector(profile.spindle_nose_mm),
            scale(axis, I::point(self.tool.physical_gauge_mm())),
        );
        let rotary = profile.rotary.iter().enumerate();
        let rotate = |(tip, axis, velocity), (i, joint): (usize, &crate::RotaryAxis), sign| {
            let (a, b) = (
                self.start.rotary_deg[i] * sign,
                self.end.rotary_deg[i] * sign,
            );
            let pivot = vector(joint.pivot_mm);
            let offset = sub(tip, pivot);
            let rotation = RotationWithDeriv::new(vector(joint.direction), interpolate(a, b, t));
            let omega = I::sum_points(b, -a) * radians_per_degree();
            let velocity = add(
                rotation.apply(velocity),
                scale(rotation.derivative(offset), omega),
            );
            (
                add(pivot, rotation.apply(offset)),
                rotation.apply(axis),
                velocity,
            )
        };
        let (tip, axis, velocity) = rotary
            .clone()
            .rev()
            .filter(|(_, joint)| joint.side == Side::Head)
            .fold((tip, axis, [I::point(0.0); 3]), |state, joint| {
                rotate(state, joint, 1.0)
            });
        let tip = self.translate_between(tip, Some(Side::Head), Some(Side::Table), t);
        let velocity = self.with_linear_velocity(velocity);
        let (_, axis, velocity) = rotary
            .filter(|(_, joint)| joint.side == Side::Table)
            .fold((tip, axis, velocity), |state, joint| {
                rotate(state, joint, -1.0)
            });
        let tipward =
            (I::point(0.0) - dot(velocity, super::normalize(axis))).clamp(0.0, f64::INFINITY);
        [norm(velocity), tipward]
    }

    pub(super) fn tool_at(&self, frame: BodyFrame, t: I) -> Placement {
        if let BodyFrame::Head(last) = frame {
            // Head rotaries 0..=last are shared by both the tool and BodyFrame::Head(last)
            // and cancel algebraically; only head rotaries carried inside `last` remain.
            let (point, axis) = self.control_on_head(t, Some(last));
            return Placement::from_control_point(point, axis, self.tool);
        }
        let (point, axis) = self.control_on_head(t, None);
        let mut point = self.translate_between(point, Some(Side::Head), linear_side(frame), t);
        let mut axis = axis;
        for (i, joint) in self.machine.profile().rotary.iter().enumerate() {
            if includes(frame, i, joint.side) && !includes(BodyFrame::Machine, i, joint.side) {
                let angle = interpolate(-self.start.rotary_deg[i], -self.end.rotary_deg[i], t);
                let rotation = Rotation::new(vector(joint.direction), angle);
                let pivot = vector(joint.pivot_mm);
                point = add(pivot, rotation.apply(sub(point, pivot)));
                axis = rotation.apply(axis);
            }
        }
        if frame == BodyFrame::Part {
            let basis = self.part_basis();
            point = sub(point, vector(self.frame.origin_mm));
            point = basis.map(|[x, y, z]| point[0] * x + point[1] * y + point[2] * z);
            axis = basis.map(|[x, y, z]| axis[0] * x + axis[1] * y + axis[2] * z);
        }
        Placement::from_control_point(point, axis, self.tool)
    }

    fn control_on_head(&self, t: I, skip_through_head: Option<usize>) -> (Vector, Vector) {
        let profile = self.machine.profile();
        let mut axis = vector(profile.tool_axis);
        let control_gauge = I::sum_points(
            self.tool.physical_gauge_mm(),
            -self.tool.control_point_offset_mm(),
        );
        let mut control_point = sub(vector(profile.spindle_nose_mm), scale(axis, control_gauge));
        let rotary = profile
            .rotary
            .iter()
            .enumerate()
            .zip(self.start.rotary_deg.iter().zip(&self.end.rotary_deg));
        for ((_index, joint), (&start, &end)) in rotary
            .rev()
            .filter(|((_, j), _)| j.side == Side::Head)
            .filter(|((i, _), _)| skip_through_head.is_none_or(|last| *i > last))
        {
            let rotation = Rotation::new(vector(joint.direction), interpolate(start, end, t));
            let pivot = vector(joint.pivot_mm);
            control_point = add(pivot, rotation.apply(sub(control_point, pivot)));
            axis = rotation.apply(axis);
        }
        (control_point, axis)
    }

    pub(super) fn transform(&self, p: Vector, from: BodyFrame, to: BodyFrame, t: I) -> Vector {
        if from == to {
            return p;
        }
        let p = self.apply_rotaries(p, from, to, t);
        let p = self.translate_between(p, linear_side(from), linear_side(to), t);
        self.undo_rotaries(p, to, from, t, false)
    }

    /// Precomputes every rotation matrix, translation, and basis needed to map
    /// points from `from` to `to` at `t`, avoiding repeated trig evaluations
    /// across voxel loops while preserving identical interval enclosures.
    pub(super) fn prepare_transform(
        &self,
        from: BodyFrame,
        to: BodyFrame,
        t: I,
    ) -> PreparedTransform {
        if from == to {
            return PreparedTransform::identity();
        }
        let profile = self.machine.profile();
        let from_part =
            (from == BodyFrame::Part).then(|| (vector(self.frame.origin_mm), self.part_basis()));
        let mut apply_rots = Vec::new();
        for (i, joint) in profile.rotary.iter().enumerate().rev() {
            if includes(from, i, joint.side) && !includes(to, i, joint.side) {
                let angle = interpolate(self.start.rotary_deg[i], self.end.rotary_deg[i], t);
                apply_rots.push((
                    vector(joint.pivot_mm),
                    Rotation::new(vector(joint.direction), angle),
                ));
            }
        }
        let mut translation = [I::point(0.0); 3];
        let from_side = linear_side(from);
        let to_side = linear_side(to);
        if from_side != to_side {
            for (i, joint) in profile.linear.iter().enumerate() {
                let side = Some(joint.side);
                let sign = if from_side == side {
                    1.0
                } else if to_side == side {
                    -1.0
                } else {
                    continue;
                };
                let start = self.start.linear_mm[i] * sign;
                let end = self.end.linear_mm[i] * sign;
                translation = add(
                    translation,
                    scale(vector(joint.direction), interpolate(start, end, t)),
                );
            }
        }
        let mut undo_rots = Vec::new();
        for (i, joint) in profile.rotary.iter().enumerate() {
            if includes(to, i, joint.side) && !includes(from, i, joint.side) {
                let angle = interpolate(-self.start.rotary_deg[i], -self.end.rotary_deg[i], t);
                undo_rots.push((
                    vector(joint.pivot_mm),
                    Rotation::new(vector(joint.direction), angle),
                ));
            }
        }
        let to_part =
            (to == BodyFrame::Part).then(|| (vector(self.frame.origin_mm), self.part_basis()));
        PreparedTransform {
            is_identity: false,
            from_part,
            apply_rots,
            translation,
            undo_rots,
            to_part,
        }
    }

    fn apply_rotaries(&self, mut p: Vector, frame: BodyFrame, other: BodyFrame, t: I) -> Vector {
        if frame == BodyFrame::Part {
            p = add(
                vector(self.frame.origin_mm),
                self.part_basis()
                    .into_iter()
                    .zip(p)
                    .fold([I::point(0.0); 3], |sum, (axis, value)| {
                        add(sum, scale(axis, value))
                    }),
            );
        }
        for (i, joint) in self.machine.profile().rotary.iter().enumerate().rev() {
            if includes(frame, i, joint.side) && !includes(other, i, joint.side) {
                let angle = interpolate(self.start.rotary_deg[i], self.end.rotary_deg[i], t);
                let pivot = vector(joint.pivot_mm);
                p = add(
                    pivot,
                    Rotation::new(vector(joint.direction), angle).apply(sub(p, pivot)),
                );
            }
        }
        p
    }

    fn translate_between(
        &self,
        mut p: Vector,
        from: Option<Side>,
        to: Option<Side>,
        t: I,
    ) -> Vector {
        if from != to {
            for (i, joint) in self.machine.profile().linear.iter().enumerate() {
                let side = Some(joint.side);
                let sign = if from == side {
                    1.0
                } else if to == side {
                    -1.0
                } else {
                    continue;
                };
                let start = self.start.linear_mm[i] * sign;
                let end = self.end.linear_mm[i] * sign;
                p = add(
                    p,
                    scale(vector(joint.direction), interpolate(start, end, t)),
                );
            }
        }
        p
    }

    fn undo_rotaries(
        &self,
        mut p: Vector,
        frame: BodyFrame,
        other: BodyFrame,
        t: I,
        direction: bool,
    ) -> Vector {
        for (i, joint) in self.machine.profile().rotary.iter().enumerate() {
            if includes(frame, i, joint.side) && !includes(other, i, joint.side) {
                let angle = interpolate(-self.start.rotary_deg[i], -self.end.rotary_deg[i], t);
                let pivot = if direction {
                    [I::point(0.0); 3]
                } else {
                    vector(joint.pivot_mm)
                };
                p = add(
                    pivot,
                    Rotation::new(vector(joint.direction), angle).apply(sub(p, pivot)),
                );
            }
        }
        if frame == BodyFrame::Part {
            if !direction {
                p = sub(p, vector(self.frame.origin_mm));
            }
            p = self
                .part_basis()
                .map(|[x, y, z]| p[0] * x + p[1] * y + p[2] * z);
        }
        p
    }

    fn part_basis(&self) -> [Vector; 3] {
        [
            Vec3(1.0, 0.0, 0.0),
            Vec3(0.0, 1.0, 0.0),
            Vec3(0.0, 0.0, 1.0),
        ]
        .map(|part_axis| vector(self.frame.to_table(part_axis)))
    }
}

pub(super) struct PreparedTransform {
    is_identity: bool,
    from_part: Option<(Vector, [Vector; 3])>,
    apply_rots: Vec<(Vector, Rotation)>,
    translation: Vector,
    undo_rots: Vec<(Vector, Rotation)>,
    to_part: Option<(Vector, [Vector; 3])>,
}

impl PreparedTransform {
    fn identity() -> Self {
        Self {
            is_identity: true,
            from_part: None,
            apply_rots: Vec::new(),
            translation: [I::point(0.0); 3],
            undo_rots: Vec::new(),
            to_part: None,
        }
    }

    pub(super) fn apply(&self, mut p: Vector) -> Vector {
        if self.is_identity {
            return p;
        }
        if let Some((origin, basis)) = self.from_part {
            p = add(
                origin,
                basis
                    .into_iter()
                    .zip(p)
                    .fold([I::point(0.0); 3], |sum, (axis, value)| {
                        add(sum, scale(axis, value))
                    }),
            );
        }
        for (pivot, rot) in &self.apply_rots {
            p = add(*pivot, rot.apply(sub(p, *pivot)));
        }
        p = add(p, self.translation);
        for (pivot, rot) in &self.undo_rots {
            p = add(*pivot, rot.apply(sub(p, *pivot)));
        }
        if let Some((origin, basis)) = self.to_part {
            p = sub(p, origin);
            p = basis.map(|[x, y, z]| p[0] * x + p[1] * y + p[2] * z);
        }
        p
    }
}

fn includes(frame: BodyFrame, index: usize, side: Side) -> bool {
    match (frame, side) {
        (BodyFrame::Part, Side::Table) => true,
        (BodyFrame::Table(last), Side::Table) | (BodyFrame::Head(last), Side::Head) => {
            index <= last
        }
        _ => false,
    }
}

fn linear_side(frame: BodyFrame) -> Option<Side> {
    match frame {
        BodyFrame::Machine => None,
        BodyFrame::Head(_) | BodyFrame::HeadLinear => Some(Side::Head),
        BodyFrame::Table(_) | BodyFrame::TableLinear | BodyFrame::Part => Some(Side::Table),
    }
}

fn interpolate(a: f64, b: f64, t: I) -> I {
    if a == b || t.hi == 0.0 {
        I::point(a)
    } else if t.lo == 1.0 {
        I::point(b)
    } else {
        (I::point(a) + (I::point(b) - I::point(a)) * t).clamp(a.min(b), a.max(b))
    }
}

/// One less the square of a unit vector's component. It is exactly zero for a
/// rotation about a machine axis, so a tool along that axis stays exactly along
/// it: rounding outward here would hide that a tool still stands along Z on a
/// table that turns about Z.
fn one_minus(square: I) -> I {
    if square == I::point(1.0) {
        I::point(0.0)
    } else {
        (I::point(1.0) - square).clamp(0.0, 1.0)
    }
}

/// Interval rotation matrix avoiding Rodrigues vector-dependency bloat by
/// referencing each component of `v` once.
struct Rotation {
    matrix: [[I; 3]; 3],
}

impl Rotation {
    fn new(direction: Vector, angle_deg: I) -> Self {
        let (sin, cos) = sin_cos(angle_deg);
        let k = if cos == I::point(1.0) {
            I::point(0.0)
        } else {
            I::point(1.0) - cos
        };
        let [a, b, c] = direction;
        let aa = a.square();
        let bb = b.square();
        let cc = c.square();
        let one_minus_aa = one_minus(aa);
        let one_minus_bb = one_minus(bb);
        let one_minus_cc = one_minus(cc);
        let ab = a * b;
        let ac = a * c;
        let bc = b * c;
        let matrix = [
            [aa + one_minus_aa * cos, ab * k - c * sin, ac * k + b * sin],
            [ab * k + c * sin, bb + one_minus_bb * cos, bc * k - a * sin],
            [ac * k - b * sin, bc * k + a * sin, cc + one_minus_cc * cos],
        ];
        Self { matrix }
    }

    fn apply(&self, v: Vector) -> Vector {
        self.matrix.map(|row| dot(row, v))
    }
}

/// Interval rotation matrix together with its angular derivative, used only for
/// cutting velocity bounds.
struct RotationWithDeriv {
    matrix: [[I; 3]; 3],
    deriv: [[I; 3]; 3],
}

impl RotationWithDeriv {
    fn new(direction: Vector, angle_deg: I) -> Self {
        let (sin, cos) = sin_cos(angle_deg);
        let k = if cos == I::point(1.0) {
            I::point(0.0)
        } else {
            I::point(1.0) - cos
        };
        let [a, b, c] = direction;
        let aa = a.square();
        let bb = b.square();
        let cc = c.square();
        let one_minus_aa = one_minus(aa);
        let one_minus_bb = one_minus(bb);
        let one_minus_cc = one_minus(cc);
        let ab = a * b;
        let ac = a * c;
        let bc = b * c;
        let matrix = [
            [aa + one_minus_aa * cos, ab * k - c * sin, ac * k + b * sin],
            [ab * k + c * sin, bb + one_minus_bb * cos, bc * k - a * sin],
            [ac * k - b * sin, bc * k + a * sin, cc + one_minus_cc * cos],
        ];
        let deriv = [
            [
                I::point(0.0) - one_minus_aa * sin,
                ab * sin - c * cos,
                ac * sin + b * cos,
            ],
            [
                ab * sin + c * cos,
                I::point(0.0) - one_minus_bb * sin,
                bc * sin - a * cos,
            ],
            [
                ac * sin - b * cos,
                bc * sin + a * cos,
                I::point(0.0) - one_minus_cc * sin,
            ],
        ];
        Self { matrix, deriv }
    }

    fn apply(&self, v: Vector) -> Vector {
        self.matrix.map(|row| dot(row, v))
    }

    fn derivative(&self, v: Vector) -> Vector {
        self.deriv.map(|row| dot(row, v))
    }
}

fn radians_per_degree() -> I {
    I::new(
        std::f64::consts::PI.next_down(),
        std::f64::consts::PI.next_up(),
    ) / I::point(180.0)
}

fn sin_cos_point(deg: f64) -> (I, I) {
    let mut angle = deg % 360.0;
    if angle.abs() > 180.0 {
        angle -= 360.0_f64.copysign(angle);
    }
    if angle == 0.0 {
        return (I::point(0.0), I::point(1.0));
    }
    if angle == 90.0 {
        return (I::point(1.0), I::point(0.0));
    }
    if angle == -90.0 {
        return (I::point(-1.0), I::point(0.0));
    }
    if angle.abs() == 180.0 {
        return (I::point(0.0), I::point(-1.0));
    }
    let x = I::point(angle) * radians_per_degree();
    let minus_x2 = I::point(0.0) - x.square();
    let series = |mut term: I, first_order: u32| {
        let mut sum = term;
        for n in (first_order + 2..=26).step_by(2) {
            term = term * minus_x2 / I::point(f64::from(n * (n - 1)));
            sum = sum + term;
        }
        // Both Taylor remainders are below 3.15^26 / 26! < 1e-13.
        (sum + I::new(-1e-13, 1e-13)).clamp(-1.0, 1.0)
    };
    (series(x, 1), series(I::point(1.0), 0))
}

fn contains_angle_mod_360(lo: f64, hi: f64, target_deg: f64) -> bool {
    let k_lo = ((lo - target_deg) / 360.0).floor() as i64 - 1;
    let k_hi = ((hi - target_deg) / 360.0).ceil() as i64 + 1;
    let lo_pad = lo.next_down();
    let hi_pad = hi.next_up();
    (k_lo..=k_hi).any(|k| {
        let candidate = target_deg + 360.0 * k as f64;
        candidate >= lo_pad && candidate <= hi_pad
    })
}

fn sin_cos(angle_deg: I) -> (I, I) {
    if !angle_deg.lo.is_finite()
        || !angle_deg.hi.is_finite()
        || angle_deg.lo.abs().max(angle_deg.hi.abs()) > 1e12
    {
        return (I::new(-1.0, 1.0), I::new(-1.0, 1.0));
    }
    if angle_deg.lo == angle_deg.hi {
        return sin_cos_point(angle_deg.lo);
    }
    if angle_deg.hi - angle_deg.lo >= 360.0 {
        return (I::new(-1.0, 1.0), I::new(-1.0, 1.0));
    }
    let (s_lo, c_lo) = sin_cos_point(angle_deg.lo);
    let (s_hi, c_hi) = sin_cos_point(angle_deg.hi);
    let mut sin = I::new(s_lo.lo.min(s_hi.lo), s_lo.hi.max(s_hi.hi));
    let mut cos = I::new(c_lo.lo.min(c_hi.lo), c_lo.hi.max(c_hi.hi));
    if contains_angle_mod_360(angle_deg.lo, angle_deg.hi, 90.0) {
        sin.hi = 1.0;
    }
    if contains_angle_mod_360(angle_deg.lo, angle_deg.hi, 270.0) {
        sin.lo = -1.0;
    }
    if contains_angle_mod_360(angle_deg.lo, angle_deg.hi, 0.0) {
        cos.hi = 1.0;
    }
    if contains_angle_mod_360(angle_deg.lo, angle_deg.hi, 180.0) {
        cos.lo = -1.0;
    }
    (sin.clamp(-1.0, 1.0), cos.clamp(-1.0, 1.0))
}

fn add(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|i| a[i] + b[i])
}

fn sub(a: Vector, b: Vector) -> Vector {
    std::array::from_fn(|i| a[i] - b[i])
}

fn scale(v: Vector, n: I) -> Vector {
    v.map(|x| x * n)
}

fn dot(a: Vector, b: Vector) -> I {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[cfg(test)]
mod tests {
    use super::{sin_cos, Rotation};
    use crate::stock::interval::Interval as I;

    #[test]
    fn rotation_matrix_avoids_rodrigues_vector_bloat() {
        let z = [I::point(0.0), I::point(0.0), I::point(1.0)];
        let box_v = [
            I::new(-100.0, 100.0),
            I::new(-100.0, 100.0),
            I::new(0.0, 10.0),
        ];
        for angle in [90.0, 180.0, -90.0] {
            let rotated = Rotation::new(z, I::point(angle)).apply(box_v);
            assert!((rotated[0].lo - -100.0).abs() <= 1e-9, "{rotated:?}");
            assert!((rotated[0].hi - 100.0).abs() <= 1e-9, "{rotated:?}");
            assert!((rotated[1].lo - -100.0).abs() <= 1e-9, "{rotated:?}");
            assert!((rotated[1].hi - 100.0).abs() <= 1e-9, "{rotated:?}");
            assert!((rotated[2].lo - 0.0).abs() <= 1e-9, "{rotated:?}");
            assert!((rotated[2].hi - 10.0).abs() <= 1e-9, "{rotated:?}");
        }
    }

    #[test]
    fn sin_cos_bounds_are_tight_and_contain_sampled_values() {
        let (sin, cos) = sin_cos(I::new(0.0, 10.0));
        assert!(cos.hi - cos.lo < 0.02, "cos too wide: {cos:?}");
        assert!(sin.hi - sin.lo < 0.18, "sin too wide: {sin:?}");
        for &(lo, hi) in &[
            (0.0, 10.0),
            (80.0, 100.0),
            (170.0, 190.0),
            (260.0, 280.0),
            (-10.0, 10.0),
            (-190.0, -170.0),
            (350.0, 370.0),
        ] {
            let (s, c) = sin_cos(I::new(lo, hi));
            for step in 0..=40 {
                let deg = lo + (hi - lo) * (f64::from(step) / 40.0);
                let rad = deg.to_radians();
                assert!(
                    s.lo <= rad.sin() && rad.sin() <= s.hi,
                    "sin({deg}) missed: {s:?}"
                );
                assert!(
                    c.lo <= rad.cos() && rad.cos() <= c.hi,
                    "cos({deg}) missed: {c:?}"
                );
            }
        }
    }
}
