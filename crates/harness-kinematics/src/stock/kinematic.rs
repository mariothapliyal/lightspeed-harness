use crate::work_offset::PartFrame;
use crate::{JointPose, Machine, Side, ToolAssembly, Vec3};

use super::{
    interval::{Interval as I, Vector},
    vector, Placement,
};

pub(super) struct JointMotion<'a> {
    pub machine: &'a Machine,
    pub tool: &'a ToolAssembly,
    pub frame: &'a PartFrame,
    pub start: &'a JointPose,
    pub end: &'a JointPose,
}

impl JointMotion<'_> {
    pub fn at(&self, t: I) -> Placement {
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
        for (joint, (&start, &end)) in rotary.filter(|(j, _)| j.side == Side::Table) {
            let rotation = Rotation::new(vector(joint.direction), interpolate(-start, -end, t));
            let pivot = vector(joint.pivot_mm);
            control_point = add(pivot, rotation.apply(sub(control_point, pivot)));
            axis = rotation.apply(axis);
        }
        Placement::from_control_point(
            self.to_part(sub(control_point, vector(self.frame.origin_mm))),
            self.to_part(axis),
            self.tool,
        )
    }

    fn to_part(&self, table: Vector) -> Vector {
        [
            Vec3(1.0, 0.0, 0.0),
            Vec3(0.0, 1.0, 0.0),
            Vec3(0.0, 0.0, 1.0),
        ]
        .map(|part_axis| {
            let [x, y, z] = vector(self.frame.to_table(part_axis));
            table[0] * x + table[1] * y + table[2] * z
        })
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
