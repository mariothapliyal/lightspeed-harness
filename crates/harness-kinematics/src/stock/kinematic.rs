use crate::work_offset::PartFrame;
use crate::{JointPose, Machine, Side, ToolAssembly, Vec3};

use super::{
    interval::{Interval as I, Vector},
    vector, Placement,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyFrame {
    Machine,
    Part,
    /// Translates with the three linear axes, before any head rotation.
    HeadLinear,
    /// Rotates with the table axis at this index in the machine profile.
    Table(usize),
    /// Translates with the linear axes and rotates with this head axis.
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

    pub(super) fn tool_at(&self, frame: BodyFrame, t: I) -> Placement {
        let (point, axis) = self.control_in_machine(t);
        Placement::from_control_point(
            self.express_in(point, frame, t, false),
            self.express_in(axis, frame, t, true),
            self.tool,
        )
    }

    fn control_in_machine(&self, t: I) -> (Vector, Vector) {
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
        for (i, joint) in profile.linear.iter().enumerate() {
            let position = interpolate(self.start.linear_mm[i], self.end.linear_mm[i], t);
            control_point = add(control_point, scale(vector(joint.direction), position));
        }
        (control_point, axis)
    }

    pub(super) fn transform(&self, p: Vector, from: BodyFrame, to: BodyFrame, t: I) -> Vector {
        if from == to {
            return p;
        }
        self.express_in(self.to_machine(p, from, t), to, t, false)
    }

    fn to_machine(&self, mut p: Vector, frame: BodyFrame, t: I) -> Vector {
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
            if includes(frame, i, joint.side) {
                let angle = interpolate(self.start.rotary_deg[i], self.end.rotary_deg[i], t);
                let pivot = vector(joint.pivot_mm);
                p = add(
                    pivot,
                    Rotation::new(vector(joint.direction), angle).apply(sub(p, pivot)),
                );
            }
        }
        if follows_linear(frame) {
            for (i, joint) in self.machine.profile().linear.iter().enumerate() {
                let position = interpolate(self.start.linear_mm[i], self.end.linear_mm[i], t);
                p = add(p, scale(vector(joint.direction), position));
            }
        }
        p
    }

    fn express_in(&self, mut p: Vector, frame: BodyFrame, t: I, direction: bool) -> Vector {
        if !direction && follows_linear(frame) {
            for (i, joint) in self.machine.profile().linear.iter().enumerate().rev() {
                let position = interpolate(-self.start.linear_mm[i], -self.end.linear_mm[i], t);
                p = add(p, scale(vector(joint.direction), position));
            }
        }
        for (i, joint) in self.machine.profile().rotary.iter().enumerate() {
            if includes(frame, i, joint.side) {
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

fn follows_linear(frame: BodyFrame) -> bool {
    matches!(frame, BodyFrame::HeadLinear | BodyFrame::Head(_))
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
            one_minus_cos,
        }
    }

    fn apply(&self, v: Vector) -> Vector {
        let [a, b, c] = self.direction;
        let [x, y, z] = v;
        let parallel = scale(self.direction, a * x + b * y + c * z);
        let cross = [b * z - c * y, c * x - a * z, a * y - b * x];
        add(
            v,
            add(
                scale(sub(parallel, v), self.one_minus_cos),
                scale(cross, self.sin),
            ),
        )
    }
}

fn sin_cos(angle_deg: I) -> (I, I) {
    let rad_per_deg = I::new(
        std::f64::consts::PI.next_down(),
        std::f64::consts::PI.next_up(),
    ) / I::point(180.0);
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
