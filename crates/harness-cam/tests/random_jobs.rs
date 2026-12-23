//! Random jobs, judged by a reading of the program text that shares nothing
//! with the crate under test.
//!
//! Each job is compiled, planned, posted, read back and compared. Then the
//! text alone is run through the small control of `common/controller.rs`,
//! with a random choice of the behaviours controls differ in, and what the
//! tool does is held to what the job declares: where it may be, how deep, at
//! what feed, speed and offset, which way round, and what it must have cut.
//!
//! The jobs are the same on every run. `CAM_RANDOM_JOBS=4000 cargo test -p
//! harness-cam --test random_jobs` runs more of them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::controller::{every_control, run, Step};
use common::rng::Rng;
use common::{flat_endmill, registers, sample_facing_manifest, set_gauge};
use harness_cam::{
    compare_decoded_to_plan, decode_program, execute_cam_stages, plan_job, post_program,
    DrillRetract, FindingSeverity, JobManifest, MillingDirection, OperationDeclaration,
    StockBlankShape, Strategy3Axis, ToolDeclaration,
};
use harness_kinematics::{ProfilePoint, Vec3};

/// Room for the program's four decimals.
const Q: f64 = 1.2e-4;

fn jobs(quick: usize) -> usize {
    std::env::var("CAM_RANDOM_JOBS").map_or(quick, |n| n.parse().unwrap())
}

fn rounded(value: f64, decimals: i32) -> f64 {
    let scale = 10_f64.powi(decimals);
    (value * scale).round() / scale
}

fn tool(rng: &mut Rng, id: &str, number: u32) -> ToolDeclaration {
    let diameter = [3.0, 6.0, 8.0, 10.0, 12.7][rng.pick(5)];
    let mut tool = flat_endmill(id, number, diameter);
    set_gauge(&mut tool, rounded(rng.range(45.0, 70.0), 3));
    tool.structural_sections.clear();
    if rng.pick(3) == 0 {
        // Measured a little off its nominal length.
        tool.settings.measured_gauge_mm = Some(tool.gauge_length_mm + rng.range(-0.05, 0.05));
        tool.settings.measured_tolerance_mm = Some(0.05);
    }
    tool.cutter_radial_tolerance_mm = [[0.0, 0.0], [0.01, 0.01], [0.02, 0.03]][rng.pick(3)];
    if rng.pick(3) == 0 {
        // Half a millimetre of corner.
        let radius = 0.5 * diameter;
        let end = tool.cutter.segment.profile[1].z_mm;
        tool.cutter.segment.profile = [(0.0, radius - 0.5), (0.5, radius), (end, radius)]
            .map(|(z_mm, radius_mm)| ProfilePoint { z_mm, radius_mm })
            .to_vec();
    }
    tool
}

/// Numbers as people and programs write them: sometimes short, sometimes
/// with every digit a float has.
fn odd(rng: &mut Rng, low: f64, high: f64) -> f64 {
    let value = rng.range(low, high);
    match rng.pick(4) {
        0 => rounded(value, 0).clamp(low, high),
        1 => rounded(value, 1).clamp(low, high),
        2 => rounded(value, 3).clamp(low, high),
        _ => value,
    }
}

fn random_job(rng: &mut Rng) -> JobManifest {
    let mut job = sample_facing_manifest();
    job.fixtures.clear();
    job.stock.refinement = None;
    job.stock.divisions = [16, 14, 12];
    job.verification_subdivisions = 8;
    let low = Vec3(
        odd(rng, -50.0, 10.0),
        odd(rng, -50.0, 10.0),
        odd(rng, -20.0, 10.0),
    );
    let size = Vec3(
        odd(rng, 20.0, 60.0),
        odd(rng, 20.0, 60.0),
        odd(rng, 5.0, 14.0),
    );
    let high = low + size;
    job.stock.shape = StockBlankShape::Box {
        inner: [low, high],
        outer: [low, high],
    };
    job.target.inner = [low, low + Vec3(0.4, 0.4, 0.4)];
    job.target.outer = [low, high];
    job.target.check_leftover = false;
    job.home_position_part_mm = Vec3(
        odd(rng, -20.0, 20.0),
        odd(rng, -20.0, 20.0),
        high.2 + odd(rng, 12.0, 25.0),
    );
    job.work_offset.origin_mm = Vec3(
        odd(rng, -10.0, 10.0),
        odd(rng, -10.0, 10.0),
        odd(rng, -10.0, 10.0),
    );
    job.dialect.work_coordinate_code = format!("G{}", 54 + rng.pick(6));
    job.tools = vec![tool(rng, "a", 1), tool(rng, "b", 7)];
    let first = job.operations[0].clone();
    job.operations.clear();
    for i in 0..1 + rng.pick(3) {
        let mut op = first.clone();
        op.id = format!("op{i}");
        let tool = &job.tools[rng.pick(2)];
        op.tool_record_id = tool.record_id.clone();
        let floor_diameter =
            2.0 * (tool.cutter.segment.profile[0].radius_mm - tool.cutter_radial_tolerance_mm[0]);
        op.cutting.max_deflection_mm = None;
        op.cutting.spindle_rpm = rounded(rng.range(1000.0, 18000.0), 0);
        op.cutting.feed_mm_min = rounded(rng.range(50.0, 3000.0), 1);
        op.cutting.plunge_feed_mm_min = rounded(rng.range(20.0, 900.0), 1);
        op.heights.top_z_mm = high.2;
        op.heights.retract_z_mm = high.2 + odd(rng, 1.0, 4.0);
        op.heights.clearance_z_mm = op.heights.retract_z_mm + odd(rng, 0.0, 5.0);
        let bottom_z_mm = rounded(rng.range(low.2 + 0.6, high.2 - 0.3), 4);
        let max_stepdown_mm = odd(rng, 0.5, 12.0);
        let x = rng.span(low.0 - 5.0, high.0 + 5.0, 1.0);
        let y = rng.span(low.1 - 5.0, high.1 + 5.0, 1.0);
        let (corner, opposite) = ([x[0], y[0]], [x[1], y[1]]);
        let ring_step = odd(rng, 0.4, 0.85 * floor_diameter);
        let (radial, axial) = (
            [0.0, rng.range(0.0, 0.5)][rng.pick(2)],
            // A height the program can say: compile refuses more decimals.
            [0.0, rounded(rng.range(0.0, 0.2), 4)][rng.pick(2)],
        );
        let direction = [MillingDirection::Climb, MillingDirection::Conventional][rng.pick(2)];
        op.strategy = match rng.pick(4) {
            0 => Strategy3Axis::Face {
                min_xy_mm: corner,
                max_xy_mm: opposite,
                bottom_z_mm,
                max_stepdown_mm,
                stepover_mm: odd(rng, 0.4, 0.99 * floor_diameter),
                overhang_mm: odd(rng, 0.0, 9.0),
            },
            1 => Strategy3Axis::PocketRect {
                min_xy_mm: corner,
                max_xy_mm: opposite,
                bottom_z_mm,
                max_stepdown_mm,
                stepover_mm: ring_step,
                radial_stock_to_leave_mm: radial,
                axial_stock_to_leave_mm: axial,
                direction,
            },
            2 => Strategy3Axis::ContourRect {
                boss_min_xy_mm: corner,
                boss_max_xy_mm: opposite,
                bottom_z_mm,
                max_stepdown_mm,
                radial_offset_passes: 1 + rng.pick(4) as u32,
                stepover_mm: ring_step,
                radial_stock_to_leave_mm: radial,
                axial_stock_to_leave_mm: axial,
                direction,
            },
            _ => Strategy3Axis::Drill {
                holes_xy_mm: (0..1 + rng.pick(4))
                    .map(|_| [odd(rng, low.0, high.0), odd(rng, low.1, high.1)])
                    .collect(),
                bottom_z_mm,
                peck_depth_mm: (rng.pick(5) < 3).then(|| odd(rng, 0.5, 6.0)),
                retract: DrillRetract::Feed {
                    feed_mm_min: rounded(rng.range(100.0, 900.0), 1),
                },
            },
        };
        job.operations.push(op);
    }
    job
}

/// One block of an operation, with the tip in part coordinates.
struct Move {
    rapid: bool,
    feed: f64,
    from: [f64; 3],
    to: [f64; 3],
}

impl Move {
    fn sideways(&self) -> bool {
        (self.from[0] - self.to[0]).abs() > Q || (self.from[1] - self.to[1]).abs() > Q
    }

    fn lowest(&self) -> f64 {
        self.from[2].min(self.to[2])
    }

    /// The distance in plan view from the path to a point.
    fn distance(&self, p: [f64; 2]) -> f64 {
        let (dx, dy) = (self.to[0] - self.from[0], self.to[1] - self.from[1]);
        let length_sq = dx * dx + dy * dy;
        let t = if length_sq > 0.0 {
            (((p[0] - self.from[0]) * dx + (p[1] - self.from[1]) * dy) / length_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - self.from[0] - t * dx).hypot(p[1] - self.from[1] - t * dy)
    }
}

struct Judged<'a> {
    job: &'a JobManifest,
    op: &'a OperationDeclaration,
    /// The cutter at its largest, and the flat it is sure to have.
    outer: f64,
    floor: f64,
    moves: Vec<Move>,
}

type Verdict = Result<(), String>;

fn must(holds: bool, what: impl FnOnce() -> String) -> Verdict {
    if holds {
        Ok(())
    } else {
        Err(what())
    }
}

/// Runs the text and holds every block to its operation's declaration.
fn judge(job: &JobManifest, text: &str, rng: &mut Rng) -> Verdict {
    let controls = every_control();
    let control = controls[rng.pick(controls.len())];
    let set = registers(job);
    let steps = run(text, &set, control, rng.range(-300.0, 300.0));
    // The approach after each tool change: up, across, down.
    let mut tool = 0;
    let mut approach = 1;
    let mut at = 0;
    for op in &job.operations {
        let declared = job
            .tools
            .iter()
            .find(|t| t.record_id == op.tool_record_id)
            .unwrap();
        let mut moves = Vec::new();
        while let Some(step) = steps.get(at).filter(|s| s.op == op.id || s.tool == 0) {
            at += 1;
            if step.tool != tool {
                tool = step.tool;
                approach = 3;
            }
            let safe = job.dialect.safe_retract_machine_z_mm.unwrap();
            if step.machine_move {
                must((step.to[2] - safe).abs() < Q, || {
                    format!("{}: to machine Z {}", step.line, step.to[2])
                })?;
            }
            if approach > 0 || step.machine_move {
                approach = i32::max(approach - 1, 0);
                continue;
            }
            check_state(job, op, declared, step)?;
            let length = set.length[&step.tool];
            let part = |p: [f64; 3]| {
                [
                    p[0] - set.work[0],
                    p[1] - set.work[1],
                    p[2] - set.work[2] - length,
                ]
            };
            moves.push(Move {
                rapid: step.rapid,
                feed: step.feed,
                from: part(step.from),
                to: part(step.to),
            });
        }
        let [inward, outward] = declared.cutter_radial_tolerance_mm;
        Judged {
            job,
            op,
            outer: 0.5 * declared.nominal_diameter_mm + outward,
            floor: declared.cutter.segment.profile[0].radius_mm - inward,
            moves,
        }
        .all()
        .map_err(|reason| format!("{} ({}): {reason}", op.id, kind(op)))?;
    }
    must(at == steps.len(), || {
        format!("{} blocks belong to no operation", steps.len() - at)
    })
}

fn kind(op: &OperationDeclaration) -> &'static str {
    match op.strategy {
        Strategy3Axis::Face { .. } => "face",
        Strategy3Axis::PocketRect { .. } => "pocket",
        Strategy3Axis::ContourRect { .. } => "contour",
        Strategy3Axis::Drill { .. } => "drill",
    }
}

fn check_state(
    job: &JobManifest,
    op: &OperationDeclaration,
    tool: &ToolDeclaration,
    step: &Step,
) -> Verdict {
    must(step.tool == tool.tool_number, || {
        format!("{}: cut with T{}", step.line, step.tool)
    })?;
    must(step.work == job.dialect.work_coordinate_code, || {
        format!("{}: in {}", step.line, step.work)
    })?;
    must(
        step.rapid || step.spindle == Some(op.cutting.spindle_rpm),
        || format!("{}: at {:?} rpm", step.line, step.spindle),
    )?;
    // The table and the head stay inside their travel.
    let axes = &job.machine_profile.linear;
    for (position, axis) in step.to.iter().zip(axes) {
        let t = axis.travel_mm;
        must(
            (t.min + t.margin - Q..=t.max - t.margin + Q).contains(position),
            || format!("{}: {} at {position}", step.line, axis.name),
        )?;
    }
    Ok(())
}

impl Judged<'_> {
    fn all(&self) -> Verdict {
        self.travel()?;
        match &self.op.strategy {
            Strategy3Axis::Face {
                min_xy_mm: min,
                max_xy_mm: max,
                bottom_z_mm,
                max_stepdown_mm,
                overhang_mm,
                ..
            } => {
                self.levels(*bottom_z_mm, *max_stepdown_mm)?;
                for m in self.cuts() {
                    for p in [m.from, m.to] {
                        must(
                            p[0] >= min[0] - overhang_mm - Q
                                && p[0] <= max[0] + overhang_mm + Q
                                && p[1] >= min[1] - Q
                                && p[1] <= max[1] + Q,
                            || format!("a cut at {p:?}, outside the area"),
                        )?;
                    }
                }
                self.floor_is_cut(*bottom_z_mm, *min, *max, |_| true)
            }
            Strategy3Axis::PocketRect {
                min_xy_mm: min,
                max_xy_mm: max,
                bottom_z_mm,
                max_stepdown_mm,
                radial_stock_to_leave_mm: stock,
                axial_stock_to_leave_mm: axial,
                direction,
                ..
            } => {
                let z = bottom_z_mm + axial;
                self.levels(z, *max_stepdown_mm)?;
                let mut nearest = [f64::INFINITY; 4];
                for m in self.cuts() {
                    for p in [m.from, m.to] {
                        let gaps = [p[0] - min[0], max[0] - p[0], p[1] - min[1], max[1] - p[1]];
                        for (near, gap) in nearest.iter_mut().zip(gaps) {
                            *near = near.min(gap - self.outer);
                        }
                    }
                }
                // The wall is left with its stock, and with no more.
                must(nearest.iter().all(|gap| (gap - stock).abs() < Q), || {
                    format!("the walls keep {nearest:?} mm, not {stock}")
                })?;
                self.turns(z, *direction, 1.0)?;
                // The floor beyond the flat of the cutter, and the corners a
                // round cutter cannot reach, are not the floor's.
                let edge = stock + self.outer - self.floor;
                let corner = stock + self.outer;
                self.floor_is_cut(
                    z,
                    [min[0] + edge, min[1] + edge],
                    [max[0] - edge, max[1] - edge],
                    |p| (0..2).any(|i| p[i] >= min[i] + corner && p[i] <= max[i] - corner),
                )
            }
            Strategy3Axis::ContourRect {
                boss_min_xy_mm: min,
                boss_max_xy_mm: max,
                bottom_z_mm,
                max_stepdown_mm,
                radial_offset_passes: passes,
                stepover_mm,
                radial_stock_to_leave_mm: stock,
                axial_stock_to_leave_mm: axial,
                direction,
            } => {
                let z = bottom_z_mm + axial;
                self.levels(z, *max_stepdown_mm)?;
                let offset = stock + self.outer;
                for m in self.cuts() {
                    let clear = (0..2).any(|i| {
                        m.from[i].max(m.to[i]) <= min[i] - offset + Q
                            || m.from[i].min(m.to[i]) >= max[i] + offset - Q
                    });
                    // The lead-off is the one cut that is not along an axis,
                    // and it stays within the slot at the corner.
                    must(clear || self.leads_off(m, *min, offset), || {
                        format!("a cut from {:?} to {:?} nears the boss", m.from, m.to)
                    })?;
                }
                self.turns(z, *direction, -1.0)?;
                // Every point of the boss's edge has the cutter pass it at
                // just the offset.
                for part in 0..=20 {
                    let t = f64::from(part) / 20.0;
                    let along = |i: usize| min[i] + (max[i] - min[i]) * t;
                    for p in [
                        [along(0), min[1]],
                        [along(0), max[1]],
                        [min[0], along(1)],
                        [max[0], along(1)],
                    ] {
                        let near = self.nearest(z, p);
                        must((near - offset).abs() < Q, || {
                            format!("the boss edge at {p:?} is passed at {near}, not {offset}")
                        })?;
                    }
                }
                let edge = stock + self.outer - self.floor;
                let out = offset + stepover_mm * f64::from(passes - 1);
                self.floor_is_cut(
                    z,
                    [min[0] - out, min[1] - out],
                    [max[0] + out, max[1] + out],
                    |p| (0..2).any(|i| p[i] <= min[i] - edge || p[i] >= max[i] + edge),
                )
            }
            Strategy3Axis::Drill {
                holes_xy_mm,
                bottom_z_mm,
                peck_depth_mm,
                ..
            } => self.holes(holes_xy_mm, *bottom_z_mm, *peck_depth_mm),
        }
    }

    /// Feed moves sideways or down: the ones that cut.
    fn cuts(&self) -> impl Iterator<Item = &Move> {
        self.moves
            .iter()
            .filter(|m| !m.rapid && (m.sideways() || m.to[2] < m.from[2]))
    }

    fn at_floor(&self, z: f64) -> impl Iterator<Item = &Move> {
        self.cuts()
            .filter(move |m| (m.from[2] - z).abs() < Q && (m.to[2] - z).abs() < Q)
    }

    fn nearest(&self, z: f64, p: [f64; 2]) -> f64 {
        self.at_floor(z)
            .map(|m| m.distance(p))
            .fold(f64::INFINITY, f64::min)
    }

    fn leads_off(&self, m: &Move, min: [f64; 2], offset: f64) -> bool {
        let start = [min[0] - offset, min[1] - offset];
        let moved = [m.to[0] - m.from[0], m.to[1] - m.from[1]];
        let room = 0.5 * (1.0 - std::f64::consts::FRAC_1_SQRT_2) * self.floor;
        (0..2).all(|i| (m.from[i] - start[i]).abs() < Q && moved[i] > -Q && moved[i] <= room + Q)
    }

    /// Rapids, feeds and heights, whatever the strategy.
    fn travel(&self) -> Verdict {
        let (heights, cutting) = (&self.op.heights, &self.op.cutting);
        let retract_feed = match &self.op.strategy {
            Strategy3Axis::Drill {
                retract: DrillRetract::Feed { feed_mm_min },
                ..
            } => *feed_mm_min,
            _ => cutting.feed_mm_min,
        };
        let home = self.job.home_position_part_mm;
        let (first, last) = (self.moves.first(), self.moves.last());
        for p in [first.map(|m| m.from), last.map(|m| m.to)]
            .into_iter()
            .flatten()
        {
            must(
                [home.0, home.1, home.2]
                    .iter()
                    .zip(p)
                    .all(|(h, p)| (h - p).abs() < Q),
                || format!("it starts or ends at {p:?}, not at home"),
            )?;
        }
        for m in &self.moves {
            let up = m.to[2] > m.from[2] + Q;
            if m.rapid {
                must(
                    !m.sideways() || m.lowest() >= heights.clearance_z_mm - Q,
                    || format!("a sideways rapid at Z {}", m.lowest()),
                )?;
                must(
                    m.lowest() >= heights.retract_z_mm - Q || (up && self.off_the_stock(m)),
                    || {
                        format!(
                            "a rapid from {:?} to {:?}, under the retract height",
                            m.from, m.to
                        )
                    },
                )?;
                continue;
            }
            let wanted = if m.sideways() {
                must((m.from[2] - m.to[2]).abs() < Q, || {
                    "a sloping cut".to_owned()
                })?;
                cutting.feed_mm_min
            } else if up {
                retract_feed
            } else {
                cutting.plunge_feed_mm_min
            };
            must((m.feed - wanted).abs() < 1e-6, || {
                format!("F{} from {:?} to {:?}, not {wanted}", m.feed, m.from, m.to)
            })?;
        }
        Ok(())
    }

    /// Whether the cutter stands clear beside the blank all along a move.
    fn off_the_stock(&self, m: &Move) -> bool {
        let StockBlankShape::Box {
            outer: [low, high], ..
        } = &self.job.stock.shape
        else {
            return false;
        };
        [(m.to[0], low.0, high.0), (m.to[1], low.1, high.1)]
            .iter()
            .any(|(p, low, high)| p + self.outer <= *low || p - self.outer >= *high)
    }

    /// The levels go down from the top to the floor, no step over the limit.
    fn levels(&self, floor: f64, max_stepdown: f64) -> Verdict {
        let mut level = self.op.heights.top_z_mm;
        for m in self.cuts() {
            let z = m.lowest();
            must(z >= floor - Q, || {
                format!("a cut at Z {z}, under the floor {floor}")
            })?;
            if z < level - Q {
                must(level - z <= max_stepdown + 2.0 * Q, || {
                    format!("a step down from {level} to {z}, over {max_stepdown}")
                })?;
                level = z;
            }
        }
        must((level - floor).abs() < Q, || {
            format!("it stops at Z {level}, not {floor}")
        })
    }

    /// Which way round the last level is cut. Seen from above, `M03` turns the
    /// cutter clockwise, so climb runs anticlockwise inside a pocket (`inside`
    /// 1) and clockwise round a boss (-1).
    fn turns(&self, z: f64, direction: MillingDirection, inside: f64) -> Verdict {
        let mut sum = 0.0;
        if let Some(centre) = self.at_floor(z).next().map(|m| m.from) {
            for m in self.at_floor(z) {
                sum += (m.from[0] - centre[0]) * (m.to[1] - centre[1])
                    - (m.to[0] - centre[0]) * (m.from[1] - centre[1]);
            }
        }
        let wanted = match direction {
            MillingDirection::Climb => inside,
            MillingDirection::Conventional => -inside,
        };
        // A pocket as narrow as its cutter is a line, with no way round.
        must(sum.abs() < 1e-3 || sum * wanted > 0.0, || {
            format!("{direction:?} goes the wrong way round")
        })
    }

    /// Every point of a spread over the floor has been under the flat of the
    /// cutter.
    fn floor_is_cut(
        &self,
        z: f64,
        low: [f64; 2],
        high: [f64; 2],
        belongs: impl Fn([f64; 2]) -> bool,
    ) -> Verdict {
        const POINTS: u32 = 24;
        for i in 0..=POINTS {
            for j in 0..=POINTS {
                let p = [i, j].map(|n| f64::from(n) / f64::from(POINTS));
                let p = [
                    low[0] + (high[0] - low[0]) * p[0],
                    low[1] + (high[1] - low[1]) * p[1],
                ];
                if high[0] < low[0] || high[1] < low[1] || !belongs(p) {
                    continue;
                }
                let near = self.nearest(z, p);
                must(near <= self.floor + 2.0 * Q, || {
                    format!(
                        "the floor at {p:?} is {near} from the path, with {}",
                        self.floor
                    )
                })?;
            }
        }
        Ok(())
    }

    fn holes(&self, holes: &[[f64; 2]], bottom: f64, peck: Option<f64>) -> Verdict {
        for m in &self.moves {
            must(m.rapid || !m.sideways(), || {
                "a drill cut sideways".to_owned()
            })?;
        }
        let same = |m: &Move, hole: &[f64; 2]| {
            (m.to[0] - hole[0]).abs() < Q && (m.to[1] - hole[1]).abs() < Q
        };
        for hole in holes {
            let mut depth = self.op.heights.top_z_mm;
            for m in self.cuts().filter(|m| same(m, hole)) {
                must(
                    depth - m.to[2] <= peck.unwrap_or(f64::INFINITY) + 2.0 * Q,
                    || format!("a peck from {depth} to {}, over {peck:?}", m.to[2]),
                )?;
                depth = depth.min(m.to[2]);
            }
            must((depth - bottom).abs() < Q, || {
                format!("the hole at {hole:?} ends at {depth}, not {bottom}")
            })?;
        }
        for m in self.cuts() {
            must(holes.iter().any(|hole| same(m, hole)), || {
                format!("a hole at {:?} nobody asked for", m.to)
            })?;
        }
        Ok(())
    }
}

/// Every random job that compiles plans, posts, reads back as planned, and
/// passes the judge.
#[test]
fn random_jobs_make_the_program_their_declarations_ask_for() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let wanted = jobs(150);
    let (mut judged, mut refused) = (0, 0);
    while judged < wanted {
        let job = random_job(&mut rng);
        let compiled = match job.compile() {
            Ok(compiled) => compiled,
            // The one rule a job drawn as above can break.
            Err(error) => {
                assert!(
                    error.to_string().contains("exceeds pocket width or length"),
                    "{error}"
                );
                refused += 1;
                continue;
            }
        };
        let plan = plan_job(&compiled).unwrap();
        let text = post_program(&compiled, &plan).unwrap().text;
        let decoded = decode_program(&compiled, &text).unwrap();
        let agreement = compare_decoded_to_plan(&compiled, &plan, &decoded).unwrap();
        assert!(agreement.matched, "{:?}", agreement.mismatches.first());
        if let Err(reason) = judge(&job, &text, &mut rng) {
            panic!("job {judged}: {reason}\n{:#?}", job.operations);
        }
        judged += 1;
    }
    println!("{judged} jobs judged, {refused} refused at compile");
}

/// The judge must be able to say no. One word of a random program is changed
/// at a time, in ways that would each spoil the part or break something.
#[test]
fn the_judge_catches_a_program_changed_by_one_word() {
    let mut rng = Rng(0xdead_beef_0bad_cafe);
    let mut caught = 0;
    while caught < jobs(120) {
        let job = random_job(&mut rng);
        let Ok(compiled) = job.compile() else {
            continue;
        };
        let text = post_program(&compiled, &plan_job(&compiled).unwrap())
            .unwrap()
            .text;
        let lines: Vec<&str> = text.lines().collect();
        let floor = |line: &str| -> f64 {
            let z = line.split(' ').find(|w| w.starts_with('Z')).unwrap();
            z[1..].parse().unwrap()
        };
        // The deepest cut of the program, so that no other move hides it.
        let deepest = (0..lines.len())
            .filter(|i| lines[*i].starts_with("G01"))
            .min_by(|a, b| floor(lines[*a]).total_cmp(&floor(lines[*b])))
            .unwrap();
        let line = lines[deepest];
        let deeper = format!("Z{:.4}", floor(line) - 0.3);
        let z = line.split(' ').find(|w| w.starts_with('Z')).unwrap();
        let feed = line.split(' ').find(|w| w.starts_with('F')).unwrap();
        let spindle = lines.iter().find(|l| l.starts_with('S')).unwrap();
        let other = if job.dialect.work_coordinate_code == "G54" {
            "G55"
        } else {
            "G54"
        };
        let code = job.dialect.work_coordinate_code.as_str();
        let down = lines.iter().find(|l| l.starts_with("G43 H")).unwrap();
        let (what, changed) = match rng.pick(6) {
            0 => ("a cut 0.3 mm too deep", line.replace(z, &deeper)),
            1 => ("a crawling feed", line.replace(feed, "F1.0")),
            2 => ("a cut as a rapid", line.replace("G01", "G00")),
            3 => ("another speed", "S999 M03".to_owned()),
            4 => ("another work coordinate", other.to_owned()),
            _ => (
                "no tool length offset",
                down[down.find("G00").unwrap()..].to_owned(),
            ),
        };
        let place = match what {
            "another speed" => lines.iter().position(|l| l == spindle).unwrap(),
            "another work coordinate" => lines.iter().rposition(|l| *l == code).unwrap(),
            "no tool length offset" => lines.iter().position(|l| l == down).unwrap(),
            _ => deepest,
        };
        let mut lines: Vec<String> = lines.into_iter().map(str::to_owned).collect();
        lines[place] = changed;
        assert!(
            judge(&job, &lines.join("\n"), &mut rng).is_err(),
            "{what} was not caught at {line}\n{:#?}",
            job.operations
        );
        caught += 1;
    }
}

/// A few random jobs through every stage: the second verification always
/// agrees with the first, and nothing but the protected box is ever touched.
#[test]
fn random_jobs_verify_the_same_from_the_plan_and_from_the_program() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut verified = 0;
    while verified < jobs(150) / 12 {
        let mut job = random_job(&mut rng);
        job.material_cutting = None;
        if job.compile().is_err() {
            continue;
        }
        let run = execute_cam_stages(&job).unwrap();
        assert!(
            run.stage8.agreed_with_stage5,
            "{:?}",
            run.stage8.disagreements
        );
        for finding in &run.stage5.findings {
            assert!(
                finding.severity == FindingSeverity::Uncertain
                    && finding.detail.contains("protected target"),
                "{finding:?}\n{:#?}",
                job.operations
            );
        }
        verified += 1;
    }
}
