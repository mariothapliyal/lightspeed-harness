//! Random moves, checked against a second and plainer model of the machine.
//!
//! The verifier encloses each move in intervals. The model here places the
//! machine at sampled moments in ordinary binary64 and asks whether a sampled
//! point is inside two things at once. It shares no code with the verifier, so
//! an overlap it finds that the verifier did not report is a false pass.
//!
//! The seed is fixed and the counts are small, so this runs in every test run.
//! For a longer search set `RANDOM_MOVES` to a multiple of the usual count:
//! `RANDOM_MOVES=100 cargo test --release -p harness-kinematics --test random_moves`

#![allow(clippy::unwrap_used, clippy::panic)]

use harness_kinematics::{
    stock::{Material, Stock},
    verify::{
        Body, BodyFrame, Contact, CuttingLimits, JointMove, MotionMode, MoveKind, Obstacle,
        ToolMember, VerificationSetup,
    },
    ControlPoint, Cutter, JointPose, LinearAxis, Machine, MachineProfile, ProfilePoint, RotaryAxis,
    RotaryKind, Side, ToolAssembly, ToolSegment, ToolSettings, Travel, Vec3, WorkOffset,
};

/// An overlap shallower than this may be rounding in the model.
const MARGIN_MM: f64 = 1e-6;
const TOOL_MEMBERS: [ToolMember; 4] = [
    ToolMember::Cutter,
    ToolMember::Shank,
    ToolMember::Holder,
    ToolMember::SpindleNose,
];

fn count(usual: u64) -> u64 {
    let times = std::env::var("RANDOM_MOVES").map_or(1, |n| n.parse().unwrap());
    usual * times
}

/// Xorshift: small, and the same on every platform.
struct Rng(u64);

impl Rng {
    fn new(test: u64, case: u64) -> Self {
        let mut rng = Self(
            (test << 32 ^ case)
                .wrapping_add(1)
                .wrapping_mul(0xD134_2543_DE82_EF95),
        );
        for _ in 0..4 {
            rng.next();
        }
        rng
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() >> 8) as usize % n
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }

    fn point(&mut self, [lo, hi]: [Vec3; 2]) -> Vec3 {
        Vec3(
            self.range(lo.0, hi.0),
            self.range(lo.1, hi.1),
            self.range(lo.2, hi.2),
        )
    }

    /// A machine axis half the time, otherwise any direction.
    fn direction(&mut self) -> Vec3 {
        if self.chance(0.5) {
            let sign = self.pick(&[1.0, -1.0]);
            return self.pick(&[X, Y, Z]) * sign;
        }
        loop {
            let v = self.point([Vec3(-1.0, -1.0, -1.0), Vec3(1.0, 1.0, 1.0)]);
            if (0.2..1.0).contains(&v.norm()) {
                return v * v.norm().recip();
            }
        }
    }

    /// A direction well away from parallel to `other`.
    fn direction_across(&mut self, other: Vec3) -> Vec3 {
        loop {
            let v = self.direction();
            if v.cross(other).norm() > 0.3 {
                return v;
            }
        }
    }
}

const X: Vec3 = Vec3(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3(0.0, 0.0, 1.0);

fn unit(v: Vec3) -> Vec3 {
    v * v.norm().recip()
}

/// Up to `max_rotary` rotary axes on either side, over linear axes that are
/// usually the machine's and otherwise any right-angled set.
fn random_machine(rng: &mut Rng, max_rotary: usize) -> MachineProfile {
    let axes = if rng.chance(0.7) {
        [X, Y, Z]
    } else {
        let a = rng.direction();
        let b = unit(a.cross(rng.direction_across(a)));
        [a, b, a.cross(b)]
    };
    let side = |rng: &mut Rng| rng.pick(&[Side::Head, Side::Table]);
    let travel = |limit: f64| Travel {
        min: -limit,
        max: limit,
        margin: 0.0,
    };
    let linear = std::array::from_fn(|i| LinearAxis {
        name: ["X", "Y", "Z"][i].into(),
        side: side(rng),
        direction: axes[i],
        travel_mm: travel(1e3),
        max_rate: Some(1e7),
        max_accel: None,
    });
    let mut rotary: Vec<RotaryAxis> = Vec::new();
    for name in ["A", "B"].iter().take(rng.below(max_rotary + 1)) {
        let direction = match rotary.first() {
            Some(first) => rng.direction_across(first.direction),
            None => rng.direction(),
        };
        rotary.push(RotaryAxis {
            name: (*name).into(),
            side: side(rng),
            direction,
            pivot_mm: rng.point([Vec3(-20.0, -20.0, -20.0), Vec3(20.0, 20.0, 20.0)]),
            kind: rng.pick(&[RotaryKind::Bounded, RotaryKind::Continuous]),
            travel_deg: travel(1e3),
            max_rate: Some(1e7),
            max_accel: None,
            load: None,
        });
    }
    MachineProfile {
        linear,
        pole_cone_deg: (rotary.len() == 2).then_some(1.0),
        rotary,
        spindle_nose_mm: rng.point([Vec3(-10.0, -10.0, 0.0), Vec3(10.0, 10.0, 20.0)]),
        tool_axis: if rng.chance(0.7) { Z } else { rng.direction() },
    }
}

fn segment(points: &[(f64, f64)]) -> ToolSegment {
    ToolSegment {
        profile: points
            .iter()
            .map(|&(z_mm, radius_mm)| ProfilePoint { z_mm, radius_mm })
            .collect(),
    }
}

/// A flat, pointed, ball or stepped cutter in a holder, sometimes with a
/// measured gauge length, a control point off the tip or a radial tolerance.
fn random_tool(rng: &mut Rng) -> ToolAssembly {
    let r = rng.range(0.5, 5.0);
    let length = rng.range(6.0, 15.0);
    let cutter = match rng.below(4) {
        0 => vec![(0.0, r), (length, r)],
        1 => vec![(0.0, 0.0), (0.6 * r, r), (length, r)],
        2 => {
            let ball = (0..=6).map(|i| {
                let angle = std::f64::consts::FRAC_PI_2 * f64::from(i) / 6.0;
                (r - r * angle.cos(), r * angle.sin())
            });
            ball.chain([(length, r)]).collect()
        }
        _ => vec![
            (0.0, r),
            (0.4 * length, 0.5 * r),
            (0.4 * length, r),
            (length, 0.7 * r),
        ],
    };
    let shank_end = length + rng.range(3.0, 10.0);
    let gauge = shank_end + rng.range(5.0, 20.0);
    let mut tool = ToolAssembly::new(
        gauge,
        Cutter {
            segment: segment(&cutter),
            cutting_length_mm: if rng.chance(0.5) {
                length
            } else {
                length * rng.range(0.3, 1.0)
            },
        },
        segment(&[(length, 0.9 * r), (shank_end, r * rng.range(0.8, 1.5))]),
        segment(&[(shank_end, r + 2.0), (gauge, r + 7.0)]),
        segment(&[(gauge, 15.0), (gauge + 10.0, 15.0)]),
    )
    .unwrap();
    if rng.chance(0.3) {
        tool = tool
            .with_settings(ToolSettings {
                control_point: rng.pick(&[ControlPoint::Tip, ControlPoint::OnAxis { z_mm: r }]),
                measured_gauge_mm: Some(gauge + rng.range(-2.0, 2.0)),
                measured_tolerance_mm: Some(2.1),
            })
            .unwrap();
    }
    if rng.chance(0.3) {
        tool = tool
            .with_cutter_radial_tolerance(rng.range(0.0, 0.3), rng.range(0.0, 0.3))
            .unwrap();
    }
    tool
}

fn random_work_offset(rng: &mut Rng) -> WorkOffset {
    let origin_mm = rng.point([Vec3(-30.0, -30.0, -30.0), Vec3(30.0, 30.0, 30.0)]);
    if rng.chance(0.5) {
        return WorkOffset {
            origin_mm,
            ..WorkOffset::identity()
        };
    }
    let z_axis = rng.direction();
    WorkOffset {
        origin_mm,
        x_axis: unit(z_axis.cross(rng.direction_across(z_axis))),
        z_axis,
    }
}

/// A move of about `linear_mm` and `rotary_deg` from a random place.
fn random_move(rng: &mut Rng, rotary: usize, [linear_mm, rotary_deg]: [f64; 2]) -> [JointPose; 2] {
    let start = JointPose {
        linear_mm: std::array::from_fn(|_| rng.range(-40.0, 40.0)),
        rotary_deg: (0..rotary)
            .map(|_| {
                if rng.chance(0.3) {
                    0.0
                } else {
                    rng.range(-400.0, 400.0)
                }
            })
            .collect(),
    };
    let mut end = start.clone();
    for joint in &mut end.linear_mm {
        if rng.chance(0.7) {
            *joint += rng.range(-linear_mm, linear_mm);
        }
    }
    for joint in &mut end.rotary_deg {
        if rng.chance(0.6) {
            *joint += rng.range(-rotary_deg, rotary_deg);
        }
    }
    [start, end]
}

/// The second model: plain rotations and shifts, point by point.
struct Model<'a> {
    machine: &'a MachineProfile,
    tool: &'a ToolAssembly,
    offset: &'a WorkOffset,
}

impl Model<'_> {
    fn between(&self, [a, b]: [&JointPose; 2], mut t: impl FnMut() -> f64) -> JointPose {
        let mut mix = |a: f64, b: f64| a + (b - a) * t();
        JointPose {
            linear_mm: std::array::from_fn(|i| mix(a.linear_mm[i], b.linear_mm[i])),
            rotary_deg: (0..a.rotary_deg.len())
                .map(|i| mix(a.rotary_deg[i], b.rotary_deg[i]))
                .collect(),
        }
    }

    fn turn(p: Vec3, axis: &RotaryAxis, degrees: f64) -> Vec3 {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (v, k) = (p - axis.pivot_mm, axis.direction);
        axis.pivot_mm + v * cos + k.cross(v) * sin + k * (k.dot(v) * (1.0 - cos))
    }

    fn slide(&self, side: Side, at: &JointPose) -> Vec3 {
        let axes = self.machine.linear.iter().zip(at.linear_mm);
        axes.filter(|(axis, _)| axis.side == side)
            .fold(Vec3(0.0, 0.0, 0.0), |sum, (axis, mm)| {
                sum + axis.direction * mm
            })
    }

    /// From a body riding `side` through its first `carried` rotaries, at home,
    /// to the machine.
    fn carry(&self, side: Side, carried: usize, p: Vec3, at: &JointPose) -> Vec3 {
        let axes = self.machine.rotary.iter().zip(&at.rotary_deg);
        let turned = axes
            .take(carried)
            .rev()
            .filter(|(axis, _)| axis.side == side)
            .fold(p, |p, (axis, &deg)| Self::turn(p, axis, deg));
        turned + self.slide(side, at)
    }

    /// The reverse of [`Self::carry`].
    fn uncarry(&self, side: Side, carried: usize, p: Vec3, at: &JointPose) -> Vec3 {
        let axes = self.machine.rotary.iter().zip(&at.rotary_deg);
        axes.take(carried)
            .filter(|(axis, _)| axis.side == side)
            .fold(p - self.slide(side, at), |p, (axis, &deg)| {
                Self::turn(p, axis, -deg)
            })
    }

    /// The side a frame rides and how many rotaries carry it.
    fn riding(frame: BodyFrame) -> Option<(Side, usize)> {
        match frame {
            BodyFrame::Machine => None,
            BodyFrame::HeadLinear => Some((Side::Head, 0)),
            BodyFrame::TableLinear => Some((Side::Table, 0)),
            BodyFrame::Head(last) => Some((Side::Head, last + 1)),
            BodyFrame::Table(last) => Some((Side::Table, last + 1)),
            BodyFrame::Part => Some((Side::Table, 2)),
        }
    }

    fn part_axes(&self) -> [Vec3; 3] {
        let WorkOffset { x_axis, z_axis, .. } = *self.offset;
        [x_axis, z_axis.cross(x_axis), z_axis]
    }

    fn to_machine(&self, mut p: Vec3, frame: BodyFrame, at: &JointPose) -> Vec3 {
        if frame == BodyFrame::Part {
            let [x, y, z] = self.part_axes();
            p = self.offset.origin_mm + x * p.0 + y * p.1 + z * p.2;
        }
        Self::riding(frame).map_or(p, |(side, carried)| self.carry(side, carried, p, at))
    }

    fn seen_from_frame(&self, p: Vec3, frame: BodyFrame, at: &JointPose) -> Vec3 {
        let p = Self::riding(frame).map_or(p, |(side, carried)| self.uncarry(side, carried, p, at));
        if frame == BodyFrame::Part {
            let p = p - self.offset.origin_mm;
            let [x, y, z] = self.part_axes().map(|axis| p.dot(axis));
            return Vec3(x, y, z);
        }
        p
    }

    fn gauge(&self) -> f64 {
        let measured = self.tool.settings().measured_gauge_mm;
        measured.unwrap_or(self.tool.gauge_length_mm())
    }

    fn home_tip(&self) -> Vec3 {
        self.machine.spindle_nose_mm - self.machine.tool_axis * self.gauge()
    }

    /// A point of the tool, by its height above the tip and distance off axis.
    fn on_tool(&self, z: f64, r: f64, at: &JointPose) -> Vec3 {
        let axis = self.machine.tool_axis;
        let across = unit(axis.cross(if axis.0.abs() < 0.9 { X } else { Y }));
        let home = self.home_tip() + axis * z + across * r;
        self.carry(Side::Head, 2, home, at)
    }

    /// Height above the tip and distance off the axis of a machine point.
    fn tool_coordinates(&self, p: Vec3, at: &JointPose) -> (f64, f64) {
        let from_tip = self.uncarry(Side::Head, 2, p, at) - self.home_tip();
        let axis = self.machine.tool_axis;
        (from_tip.dot(axis), from_tip.cross(axis).norm())
    }

    /// The nominal tool members that hold the point by the margin.
    fn members(&self, (z, r): (f64, f64)) -> impl Iterator<Item = ToolMember> + '_ {
        let shift = self.gauge() - self.tool.gauge_length_mm();
        let holder_from = self.tool.segments()[2].profile[0].z_mm + shift;
        let members = TOOL_MEMBERS.into_iter().zip(self.tool.segments());
        members.filter_map(move |(member, segment)| {
            let shift = match member {
                ToolMember::Holder | ToolMember::SpindleNose => shift,
                // A shorter measured gauge hides the top of the shank in the holder.
                ToolMember::Shank if z > holder_from => return None,
                _ => 0.0,
            };
            let holds = segment.profile.windows(2).any(|ends| {
                let [low, high] = [ends[0].z_mm + shift, ends[1].z_mm + shift];
                let part = (z - low) / (high - low);
                let radius = ends[0].radius_mm + (ends[1].radius_mm - ends[0].radius_mm) * part;
                z > low + MARGIN_MM && z < high - MARGIN_MM && r < radius - MARGIN_MM
            });
            holds.then_some(member)
        })
    }

    /// Whether the least cutter the tolerance allows reaches the point.
    fn cutter_covers(&self, (z, r): (f64, f64)) -> bool {
        let [inward, _] = self.tool.cutter_radial_tolerance_mm();
        let profile = &self.tool.segments()[0].profile;
        z <= self.tool.cutting_length_mm() + MARGIN_MM
            && profile.windows(2).any(|ends| {
                let [low, high] = [ends[0].z_mm, ends[1].z_mm];
                let part = if high > low {
                    ((z - low) / (high - low)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let radius = ends[0].radius_mm + (ends[1].radius_mm - ends[0].radius_mm) * part;
                z >= low - MARGIN_MM && z <= high + MARGIN_MM && r <= radius - inward + 1e-5
            })
    }
}

fn holds([lo, hi]: [Vec3; 2], p: Vec3) -> bool {
    let within = |lo: f64, p: f64, hi: f64| p > lo + MARGIN_MM && p < hi - MARGIN_MM;
    within(lo.0, p.0, hi.0) && within(lo.1, p.1, hi.1) && within(lo.2, p.2, hi.2)
}

/// Contacts by name, whatever their evidence.
fn reported(
    contacts: &[Contact],
    tool: Option<ToolMember>,
    obstacle: &Obstacle,
    body: Option<&str>,
) -> bool {
    contacts.iter().any(|contact| {
        contact.tool_member == tool
            && contact.obstacle == *obstacle
            && contact.moving_body.as_deref() == body
    })
}

fn wide_limits() -> Option<CuttingLimits> {
    Some(CuttingLimits {
        max_feed_mm_min: 1e12,
        max_plunge_mm_min: 1e12,
    })
}

#[test]
fn every_sampled_overlap_of_a_random_move_is_reported() {
    let mut overlaps = 0_u32;
    for case in 0..count(80) {
        let mut rng = Rng::new(1, case);
        let machine = Machine::new(random_machine(&mut rng, 2)).unwrap();
        let tool = random_tool(&mut rng);
        let offset = random_work_offset(&mut rng);
        let model = Model {
            machine: machine.profile(),
            tool: &tool,
            offset: &offset,
        };
        let rotary = &machine.profile().rotary;
        let size = rng.pick(&[[6.0, 20.0], [60.0, 400.0]]);
        let [start, end] = random_move(&mut rng, rotary.len(), size);

        // Boxes near the path of the tool, in any frame.
        let mut frames = vec![
            BodyFrame::Machine,
            BodyFrame::Part,
            BodyFrame::HeadLinear,
            BodyFrame::TableLinear,
        ];
        frames.extend(rotary.iter().enumerate().map(|(i, axis)| match axis.side {
            Side::Head => BodyFrame::Head(i),
            Side::Table => BodyFrame::Table(i),
        }));
        let near = |rng: &mut Rng, frame, [z_lo, z_hi]: [f64; 2], half: f64| {
            let t = rng.unit();
            let at = model.between([&start, &end], || t);
            let on_tool = model.on_tool(rng.range(z_lo, z_hi), rng.range(0.0, 22.0), &at);
            let centre = model.seen_from_frame(on_tool, frame, &at);
            let half = rng.point([Vec3(0.1, 0.1, 0.1), Vec3(half, half, half)]);
            [centre - half, centre + half]
        };
        let top = model.gauge() + 10.0;
        let bodies: Vec<Body<'_>> = ["one", "two"]
            .into_iter()
            .map(|id| {
                let frame = rng.pick(&frames);
                let [min_mm, max_mm] = near(&mut rng, frame, [-5.0, top], 8.0);
                Body {
                    id,
                    frame,
                    min_mm,
                    max_mm,
                    allow_stock_contact: false,
                }
            })
            .collect();
        let blank = near(&mut rng, BodyFrame::Part, [-8.0, 12.0], 15.0);
        let divisions = std::array::from_fn(|_| 1 + rng.below(12) as u32);
        let stock = Stock::new(blank[0], blank[1], divisions).unwrap();
        let middle = (blank[0] + blank[1]) * 0.5;
        let protected = [rng.point([blank[0], middle]), rng.point([middle, blank[1]])];
        let target = stock.box_on_grid(protected, protected).unwrap();

        let workpieces = vec![None; rotary.len()];
        let setup = VerificationSetup {
            machine: &machine,
            tool: &tool,
            work_offset: &offset,
            bodies: &bodies,
            allowed_contacts: &[],
            rotary_workpieces: &workpieces,
            target: &target,
            cutting_limits: wide_limits(),
            subdivisions: rng.pick(&[1, 2, 5, 16]),
        };
        let cutting = rng.chance(0.3);
        let straight = JointMove {
            start: &start,
            end: &end,
            duration_s: 1e4,
            kind: if cutting {
                MoveKind::Cut
            } else {
                MoveKind::Traverse
            },
            mode: if cutting {
                MotionMode::Feed
            } else {
                MotionMode::Rapid
            },
        };
        let mut session = setup.prepare().unwrap();
        let mut live = stock.clone();
        let report = session.verify_move_in_place(straight, &mut live).unwrap();
        assert!(report.limits.is_empty(), "case {case}: {report:?}");
        let alone = setup.verify_move(straight, &stock).unwrap();
        assert_eq!(alone.contacts, report.contacts, "case {case}");
        assert_eq!(alone.next_stock.is_some(), report.applied, "case {case}");
        let boxed = (!cutting).then(|| {
            let mut live = stock.clone();
            session
                .verify_box_move_in_place(straight, &mut live)
                .unwrap()
        });

        for sample in 0..=8 {
            let t = f64::from(sample) / 8.0;
            let on_line = model.between([&start, &end], || t);
            // An uncoordinated rapid may be anywhere in the box of its joints.
            let in_box = model.between([&start, &end], || rng.unit());
            let views = [
                Some((&on_line, &report.contacts)),
                boxed.as_ref().map(|boxed| (&in_box, &boxed.contacts)),
            ];
            for (at, contacts) in views.into_iter().flatten() {
                let mut found = |tool, obstacle: Obstacle, body: Option<&str>| {
                    overlaps += 1;
                    assert!(
                        reported(contacts, tool, &obstacle, body),
                        "FALSE PASS, case {case} at {t}: {tool:?} {body:?} is in {obstacle:?}"
                    );
                };
                for (i, body) in bodies.iter().enumerate() {
                    for _ in 0..8 {
                        let p = rng.point([body.min_mm, body.max_mm]);
                        let p = model.to_machine(p, body.frame, at);
                        for member in model.members(model.tool_coordinates(p, at)) {
                            found(Some(member), Obstacle::Body(body.id.into()), None);
                        }
                        for other in &bodies[i + 1..] {
                            let there = model.seen_from_frame(p, other.frame, at);
                            if holds([other.min_mm, other.max_mm], there) {
                                found(None, Obstacle::Body(other.id.into()), Some(body.id));
                            }
                        }
                        let in_part = model.seen_from_frame(p, BodyFrame::Part, at);
                        if holds(protected, in_part) {
                            found(None, Obstacle::Target, Some(body.id));
                        }
                        if !cutting && holds(blank, in_part) {
                            found(None, Obstacle::Stock, Some(body.id));
                        }
                    }
                }
                for (region, obstacle) in [(protected, Obstacle::Target), (blank, Obstacle::Stock)]
                {
                    // A cut may enter stock, and what it leaves is checked below.
                    if cutting && obstacle == Obstacle::Stock {
                        continue;
                    }
                    for _ in 0..16 {
                        let p = model.to_machine(rng.point(region), BodyFrame::Part, at);
                        for member in model.members(model.tool_coordinates(p, at)) {
                            found(Some(member), obstacle.clone(), None);
                        }
                    }
                }
            }
        }
    }
    println!("{overlaps} sampled overlaps, all reported");
    assert!(overlaps > 5_000, "{overlaps}");
}

/// Points of random cells, checked for whether the cutter really passed.
#[test]
fn a_random_cut_removes_only_what_the_cutter_covered() {
    let (mut kept, mut gone, mut slots) = (0_u32, 0_u32, 0_u32);
    for case in 0..count(250) {
        let mut rng = Rng::new(2, case);
        // Half are straight 3-axis moves with the tool along Z of the part,
        // where the verifier removes the whole slot and not only its samples.
        let straight = rng.chance(0.5);
        let mut profile = random_machine(&mut rng, if straight { 0 } else { 2 });
        let mut offset = random_work_offset(&mut rng);
        if straight {
            profile.tool_axis = Z;
            offset.x_axis = X;
            offset.z_axis = Z;
        }
        let machine = Machine::new(profile).unwrap();
        let tool = random_tool(&mut rng);
        let model = Model {
            machine: machine.profile(),
            tool: &tool,
            offset: &offset,
        };
        let size = rng.pick(&[[6.0, 20.0], [60.0, 400.0]]);
        let rotary = machine.profile().rotary.len();
        let [start, mut end] = random_move(&mut rng, rotary, size);
        if straight && rng.chance(0.6) {
            // Mostly level passes: hold the axis that moves the tool along Z.
            for (i, axis) in machine.profile().linear.iter().enumerate() {
                if axis.direction.2 != 0.0 {
                    end.linear_mm[i] = start.linear_mm[i];
                }
            }
        }
        let t = rng.unit();
        let at = model.between([&start, &end], || t);
        // A blank about the size of the cutter, in its way, so that much is cut.
        let reach = tool.segments()[0]
            .profile
            .iter()
            .fold(0.0_f64, |reach, p| reach.max(p.radius_mm));
        let near_tip = model.on_tool(rng.range(-0.5, 2.0), rng.range(0.0, reach), &at);
        let centre = model.seen_from_frame(near_tip, BodyFrame::Part, &at);
        let half = rng.point([Vec3(0.5, 0.5, 0.5), Vec3(1.5 * reach, 1.5 * reach, 2.0)]);
        let blank = [centre - half, centre + half];
        let divisions: [u32; 3] = std::array::from_fn(|_| 4 + rng.below(12) as u32);
        let stock = Stock::new(blank[0], blank[1], divisions).unwrap();
        let far = [Vec3(9e3, 9e3, 9e3), Vec3(9.001e3, 9.001e3, 9.001e3)];
        let target = Stock::new(far[0], far[1], [1; 3]).unwrap();
        let workpieces = vec![None; rotary];
        let subdivisions = rng.pick(&[1, 3, 8]);
        let setup = VerificationSetup {
            machine: &machine,
            tool: &tool,
            work_offset: &offset,
            bodies: &[],
            allowed_contacts: &[],
            rotary_workpieces: &workpieces,
            target: &target,
            cutting_limits: wide_limits(),
            subdivisions,
        };
        let cut = JointMove {
            start: &start,
            end: &end,
            duration_s: 1e4,
            kind: MoveKind::Cut,
            mode: MotionMode::Feed,
        };
        let Some(left) = setup.verify_move(cut, &stock).unwrap().next_stock else {
            continue;
        };
        let straight = start.rotary_deg == end.rotary_deg;
        for _ in 0..60 {
            let index: [usize; 3] = divisions.map(|n| rng.below(n as usize));
            let part =
                |rng: &mut Rng, i: usize| (index[i] as f64 + rng.unit()) / f64::from(divisions[i]);
            let across = [0, 1, 2].map(|i| part(&mut rng, i));
            let size = blank[1] - blank[0];
            let p = blank[0] + Vec3(size.0 * across[0], size.1 * across[1], size.2 * across[2]);
            let seen_from = |t: f64| {
                let at = model.between([&start, &end], || t);
                model.tool_coordinates(model.to_machine(p, BodyFrame::Part, &at), &at)
            };
            match left.material_at(index).unwrap() {
                Material::Certain => {
                    kept += 1;
                    for sample in 0..=12 {
                        let (z, r) = seen_from(f64::from(sample) / 12.0);
                        let cut = z < tool.cutting_length_mm() - MARGIN_MM
                            && model.members((z, r)).any(|m| m == ToolMember::Cutter);
                        assert!(!cut, "case {case}: a cell called certain was cut");
                    }
                }
                Material::Empty => {
                    gone += 1;
                    // Every removal is owed to the pose at the end of a subspan or,
                    // on a straight line, to the pose nearest the point.
                    let ends = (0..=subdivisions).map(|k| f64::from(k) / f64::from(subdivisions));
                    let at_an_end = ends.into_iter().any(|t| model.cutter_covers(seen_from(t)));
                    let covered = at_an_end
                        || (straight && {
                            let tip = |t: f64| {
                                let at = model.between([&start, &end], || t);
                                model.seen_from_frame(
                                    model.on_tool(0.0, 0.0, &at),
                                    BodyFrame::Part,
                                    &at,
                                )
                            };
                            let (from, along) = (tip(0.0), tip(1.0) - tip(0.0));
                            let level = Vec3(along.0, along.1, 0.0);
                            let nearest =
                                ((p - from).dot(level) / level.dot(level)).clamp(0.0, 1.0);
                            slots += 1;
                            model.cutter_covers(seen_from(nearest))
                        });
                    assert!(
                        covered,
                        "case {case}: a cell was removed that was never cut"
                    );
                }
                Material::Possible => {}
            }
        }
    }
    println!("{kept} points still certain, {gone} removed, {slots} of them by a slot alone");
    assert!(
        kept > 1_000 && gone > 1_000 && slots > 100,
        "{kept} {gone} {slots}"
    );
}

/// The rapid lift out of a cut may touch the wall it just cut. It must earn
/// that every time: whatever stays certain is never inside the cutter.
#[test]
fn a_random_cut_then_lift_then_traverse_never_enters_certain_stock() {
    let (mut lifts, mut traverses) = (0_u32, 0_u32);
    for case in 0..count(150) {
        let mut rng = Rng::new(3, case);
        let machine = Machine::new(random_machine(&mut rng, 2)).unwrap();
        let offset = random_work_offset(&mut rng);
        let r = rng.range(1.0, 4.0);
        let tool = ToolAssembly::new(
            40.0,
            Cutter {
                segment: segment(&[(0.0, r), (12.0, r)]),
                cutting_length_mm: rng.range(4.0, 12.0),
            },
            segment(&[(12.0, 0.9 * r), (25.0, 0.9 * r)]),
            segment(&[(25.0, r + 5.0), (40.0, r + 6.0)]),
            segment(&[(40.0, 12.0), (50.0, 12.0)]),
        )
        .unwrap();
        let model = Model {
            machine: machine.profile(),
            tool: &tool,
            offset: &offset,
        };
        let start = random_move(&mut rng, machine.profile().rotary.len(), [0.0, 0.0])[0].clone();
        // The joints that shift the tool by a machine vector: the linear axes
        // are at right angles, so each takes its own component.
        let shifted = |from: &JointPose, by: Vec3| {
            let mut to = from.clone();
            for (joint, axis) in to.linear_mm.iter_mut().zip(&machine.profile().linear) {
                let sign = if axis.side == Side::Head { 1.0 } else { -1.0 };
                *joint += sign * axis.direction.dot(by);
            }
            to
        };
        let tip = model.on_tool(0.0, 0.0, &start);
        let up = model.on_tool(1.0, 0.0, &start) - tip;
        let across = model.on_tool(0.0, 1.0, &start) - tip;
        let end = shifted(
            &start,
            across * rng.range(1.0, 10.0) + up * rng.range(-2.0, 0.5),
        );
        let lifted = shifted(&end, up * rng.range(1.0, 30.0));
        let over = shifted(&lifted, across * rng.range(-15.0, 15.0));

        let floor = model.on_tool(rng.range(-2.0, 3.0), 0.0, &end);
        let centre = model.seen_from_frame(floor, BodyFrame::Part, &end);
        let half = rng.point([Vec3(3.0, 3.0, 1.0), Vec3(9.0, 9.0, 6.0)]);
        let blank = [centre - half, centre + half];
        let divisions: [u32; 3] = std::array::from_fn(|_| 4 + rng.below(12) as u32);
        let mut live = Stock::new(blank[0], blank[1], divisions).unwrap();
        let far = Stock::new(Vec3(9e3, 9e3, 9e3), Vec3(9.1e3, 9.1e3, 9.1e3), [1; 3]).unwrap();
        let workpieces = vec![None; machine.profile().rotary.len()];
        let setup = VerificationSetup {
            machine: &machine,
            tool: &tool,
            work_offset: &offset,
            bodies: &[],
            allowed_contacts: &[],
            rotary_workpieces: &workpieces,
            target: &far,
            cutting_limits: wide_limits(),
            subdivisions: rng.pick(&[1, 4, 8]),
        };
        let mut session = setup.prepare().unwrap();
        for (from, to, kind, mode) in [
            (&start, &end, MoveKind::Cut, MotionMode::Feed),
            (&end, &lifted, MoveKind::Traverse, MotionMode::Rapid),
            (&lifted, &over, MoveKind::Traverse, MotionMode::Rapid),
        ] {
            let next = JointMove {
                start: from,
                end: to,
                duration_s: 1e4,
                kind,
                mode,
            };
            let before = live.clone();
            let report = session.verify_move_in_place(next, &mut live).unwrap();
            let alone = setup.verify_move(next, &before).unwrap();
            assert_eq!(alone.contacts, report.contacts, "case {case}");
            if !report.applied {
                break;
            }
            if kind == MoveKind::Cut {
                continue;
            }
            if to == &lifted {
                lifts += 1;
            } else {
                traverses += 1;
            }
            for _ in 0..80 {
                let index: [usize; 3] = divisions.map(|n| rng.below(n as usize));
                if live.material_at(index) != Some(Material::Certain) {
                    continue;
                }
                let size = blank[1] - blank[0];
                let across =
                    [0, 1, 2].map(|i| (index[i] as f64 + rng.unit()) / f64::from(divisions[i]));
                let p = blank[0] + Vec3(size.0 * across[0], size.1 * across[1], size.2 * across[2]);
                for sample in 0..=8 {
                    let t = f64::from(sample) / 8.0;
                    let at = model.between([from, to], || t);
                    let seen =
                        model.tool_coordinates(model.to_machine(p, BodyFrame::Part, &at), &at);
                    assert!(
                        model.members(seen).next().is_none(),
                        "FALSE PASS, case {case} at {t}: the tool is in certain stock"
                    );
                }
            }
        }
    }
    println!("{lifts} lifts and {traverses} traverses called clear");
    assert!(lifts > 50 && traverses > 50, "{lifts} {traverses}");
}
