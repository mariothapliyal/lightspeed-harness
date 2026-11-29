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
    pub fn at(&self, t: I) -> Placement {
        self.tool_at(BodyFrame::Part, t)
    }

    pub(super) fn is_axial_retract(&self) -> bool {
        if self.start.rotary_deg != self.end.rotary_deg {
            return false;
        }
        let [a, b, c] = self.control_on_head(I::point(0.0)).1;
        let [x, y, z] = self.with_linear_velocity([I::point(0.0); 3]);
        [y * c - z * b, z * a - x * c, x * b - y * a] == [I::point(0.0); 3]
            && dot([x, y, z], [a, b, c]).lo > 0.0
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
            let rotation = Rotation::new(vector(joint.direction), interpolate(a, b, t));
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
        let (point, axis) = self.control_on_head(t);
        let point = self.translate_between(point, Some(Side::Head), linear_side(frame), t);
        Placement::from_control_point(
            self.undo_rotaries(point, frame, BodyFrame::Machine, t, false),
            self.undo_rotaries(axis, frame, BodyFrame::Machine, t, true),
            self.tool,
        )
    }

    fn control_on_head(&self, t: I) -> (Vector, Vector) {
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
            .zip(self.start.rotary_deg.iter().zip(&self.end.rotary_deg));
        for (joint, (&start, &end)) in rotary.clone().rev().filter(|(j, _)| j.side == Side::Head) {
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

struct Rotation {
    direction: Vector,
    sin: I,
    cos: I,
    one_minus_cos: I,
}

impl Rotation {
    fn new(direction: Vector, angle_deg: I) -> Self {
        let (sin, cos) = sin_cos(angle_deg);
        let one_minus_cos = if cos == I::point(1.0) {
            I::point(0.0)
        } else {
            I::point(1.0) - cos
        };
        Self {
            direction,
            sin,
            cos,
            one_minus_cos,
        }
    }

    fn apply(&self, v: Vector) -> Vector {
        let (parallel, cross) = self.components(v);
        add(
            v,
            add(
                scale(sub(parallel, v), self.one_minus_cos),
                scale(cross, self.sin),
            ),
        )
    }

    fn derivative(&self, v: Vector) -> Vector {
        let (parallel, cross) = self.components(v);
        add(scale(sub(parallel, v), self.sin), scale(cross, self.cos))
    }

    fn components(&self, v: Vector) -> (Vector, Vector) {
        let [a, b, c] = self.direction;
        let [x, y, z] = v;
        let parallel = scale(self.direction, a * x + b * y + c * z);
        let cross = [b * z - c * y, c * x - a * z, a * y - b * x];
        (parallel, cross)
    }
}

fn radians_per_degree() -> I {
    I::new(
        std::f64::consts::PI.next_down(),
        std::f64::consts::PI.next_up(),
    ) / I::point(180.0)
}

fn sin_cos(angle_deg: I) -> (I, I) {
    let rad_per_deg = radians_per_degree();
    let width = if angle_deg.lo == angle_deg.hi {
        0.0
    } else {
        ((I::point(angle_deg.hi) - I::point(angle_deg.lo)) * rad_per_deg).hi
    };
    if !width.is_finite() || width >= 2.0 {
        return (I::new(-1.0, 1.0), I::new(-1.0, 1.0));
    }

    let mut angle = angle_deg.lo % 360.0;
    if angle.abs() > 180.0 {
        angle -= 360.0_f64.copysign(angle);
    }
    let (sin, cos) = if angle == 0.0 {
        (I::point(0.0), I::point(1.0))
    } else {
        let x = I::point(angle) * rad_per_deg;
        let minus_x2 = I::point(0.0) - x.square();
        let series = |mut term: I, first_order: u32| {
            let mut sum = term;
            for n in (first_order + 2..=26).step_by(2) {
                term = term * minus_x2 / I::point(f64::from(n * (n - 1)));
                sum = sum + term;
            }
            // Both Taylor remainders are below 3.15^26 / 26! < 1e-13.
            sum + I::new(-1e-13, 1e-13)
        };
        (series(x, 1), series(I::point(1.0), 0))
    };
    // Sine and cosine vary by at most the angular distance in radians.
    let spread = I::new(-width, width);
    (
        (sin + spread).clamp(-1.0, 1.0),
        (cos + spread).clamp(-1.0, 1.0),
    )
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
