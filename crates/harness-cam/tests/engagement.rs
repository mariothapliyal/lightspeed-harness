//! The force, power and deflection checks rest on the metal the tool meets,
//! not on the stepover or the top the job declares.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::rng::Rng;
use common::{flat_endmill, sample_facing_manifest};
use harness_cam::{
    plan_job, verify_plan, DrillRetract, FindingCode, JobManifest, MillingDirection,
    OperationCuttingSummary, PlannedMoveKind, PlannedOperation, StockBlankShape, Strategy3Axis,
    WorstCut,
};
use harness_kinematics::Vec3;

fn boxed(size: Vec3) -> StockBlankShape {
    let blank = [Vec3(0.0, 0.0, 0.0), size];
    StockBlankShape::Box {
        inner: blank,
        outer: blank,
    }
}

/// The sample tool and material, with no fixtures and a 40 x 40 x 12 blank.
fn open_job(strategy: Strategy3Axis) -> JobManifest {
    let mut manifest = sample_facing_manifest();
    manifest.fixtures.clear();
    manifest.stock.shape = boxed(Vec3(40.0, 40.0, 12.0));
    manifest.stock.refinement = None;
    manifest.stock.divisions = [40, 40, 24];
    manifest.verification_subdivisions = 16;
    manifest.target.inner = [Vec3(12.5, 12.5, 0.0), Vec3(27.5, 27.5, 6.0)];
    manifest.target.outer = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 40.0, 12.0)];
    manifest.target.check_leftover = false;
    manifest.operations[0].strategy = strategy;
    manifest
}

fn contour(stepover_mm: f64, passes: u32) -> Strategy3Axis {
    Strategy3Axis::ContourRect {
        boss_min_xy_mm: [10.0, 10.0],
        boss_max_xy_mm: [30.0, 30.0],
        bottom_z_mm: 7.0,
        max_stepdown_mm: 5.0,
        radial_offset_passes: passes,
        stepover_mm,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction: MillingDirection::Climb,
    }
}

fn planned(manifest: &JobManifest) -> Vec<PlannedOperation> {
    plan_job(&manifest.compile().unwrap()).unwrap().operations
}

fn summary(manifest: &JobManifest) -> OperationCuttingSummary {
    planned(manifest).remove(0).cutting_summary
}

/// One pass round a boss with 10 mm of stock beside it is a full slot for a
/// 10 mm cutter, whatever stepover the job types: with one pass it changes
/// no move.
#[test]
fn a_contours_power_follows_the_stock_beside_the_boss_and_not_the_typed_stepover() {
    let mut told = Vec::new();
    for stepover in [0.5, 5.0, 9.9] {
        let mut manifest = open_job(contour(stepover, 1));
        manifest.spindle_limits.max_power_kw = 0.5;
        manifest.operations[0].cutting.max_deflection_mm = Some(0.015);
        let found = summary(&manifest);
        assert_eq!(found.max_radial_engagement_mm, Some(10.0), "{stepover}");
        assert_eq!(found.max_axial_engagement_mm, Some(5.0), "{stepover}");
        // 10 x 5 x 1200 mm = 60 cm3/min at kc 750 * 0.025465^-0.23 = 1744.4
        // is 1.744 kW, and 5 N/mm on 1.5 teeth 5 mm deep at 314.16 m/min is
        // 0.196 kW more.
        let power = found.cutting_power_kw.unwrap();
        assert!((power - 1.9408).abs() < 5e-4, "{power}");
        let torque = found.spindle_torque_nm.unwrap();
        assert!((torque - power * 60.0 / (2.0 * std::f64::consts::PI * 10.0)).abs() < 1e-9);

        let compiled = manifest.compile().unwrap();
        let bundle = verify_plan(&compiled, &plan_job(&compiled).unwrap()).unwrap();
        for code in [
            FindingCode::SpindlePowerExceeded,
            FindingCode::ToolDeflectionExceeded,
        ] {
            let finding = bundle
                .findings
                .iter()
                .find(|f| f.code == code)
                .unwrap_or_else(|| panic!("stepover {stepover}: no {code:?}"));
            assert!(
                finding.detail.contains(
                    "cuts metal 10 mm wide and 5 mm deep, worked out from the toolpath over the \
                     declared stock"
                ),
                "{}",
                finding.detail
            );
            told.push(finding.detail.clone());
        }
    }
    assert_eq!(told[0], told[2]);
    assert_eq!(told[1], told[5]);
}

/// The first pass of a face runs with the cutter centred on the edge.
#[test]
fn a_faces_first_pass_cuts_half_the_cutter_whatever_the_stepover() {
    for stepover in [1.0, 3.0, 5.0] {
        let mut manifest = sample_facing_manifest();
        if let Strategy3Axis::Face { stepover_mm, .. } = &mut manifest.operations[0].strategy {
            *stepover_mm = stepover;
        }
        let found = summary(&manifest);
        assert_eq!(found.max_radial_engagement_mm, Some(5.0), "{stepover}");
        assert_eq!(found.max_axial_engagement_mm, Some(1.0), "{stepover}");
        match found.power_cut {
            // The first move sideways: the plunge before it is off the stock.
            Some(WorstCut::Side { move_index, .. }) => assert_eq!(move_index, 4),
            other => panic!("{other:?}"),
        }
    }
}

/// The declared top is where the job says the metal starts. The stock says
/// where it does.
#[test]
fn stock_above_the_declared_top_counts_in_the_depth() {
    let mut manifest = sample_facing_manifest();
    manifest.operations[0].heights.top_z_mm = 10.5;
    let found = summary(&manifest);
    assert_eq!(found.actual_stepdown_mm, 0.5);
    assert_eq!(found.max_axial_engagement_mm, Some(2.0));
}

/// What earlier levels, passes and operations took away is not cut again.
#[test]
fn metal_already_cut_away_does_not_count() {
    let pocket = Strategy3Axis::PocketRect {
        min_xy_mm: [5.0, 5.0],
        max_xy_mm: [35.0, 35.0],
        bottom_z_mm: 4.0,
        max_stepdown_mm: 2.0,
        stepover_mm: 4.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction: MillingDirection::Climb,
    };
    let mut manifest = open_job(Strategy3Axis::Face {
        min_xy_mm: [0.0, 0.0],
        max_xy_mm: [40.0, 40.0],
        bottom_z_mm: 10.0,
        max_stepdown_mm: 2.0,
        stepover_mm: 5.0,
        overhang_mm: 6.0,
    });
    let mut second = manifest.operations[0].clone();
    second.id = "op2-pocket".into();
    second.heights.top_z_mm = 10.0;
    second.strategy = pocket;
    let mut third = second.clone();
    third.id = "op3-again".into();
    manifest.operations.extend([second, third]);
    let ops = planned(&manifest);
    // Three levels of 2 mm: a slot from the middle, never deeper than one.
    let first_time = &ops[1].cutting_summary;
    assert_eq!(first_time.max_radial_engagement_mm, Some(10.0));
    assert_eq!(first_time.max_axial_engagement_mm, Some(2.0));
    // The same pocket again meets nothing, so it takes no power.
    let again = &ops[2].cutting_summary;
    assert_eq!(again.max_radial_engagement_mm, None);
    assert_eq!(again.cutting_power_kw, None);
}

/// A drill's power is checked too, by the published formula, with the
/// material's edge force on top.
#[test]
fn a_drill_is_checked_against_the_spindle() {
    let mut manifest = open_job(Strategy3Axis::Drill {
        holes_xy_mm: vec![[20.0, 20.0]],
        bottom_z_mm: 7.0,
        peck_depth_mm: Some(2.5),
        retract: DrillRetract::Rapid,
    });
    manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(1.0, 1.0, 1.0)];
    manifest.operations[0].cutting.max_deflection_mm = None;
    manifest.spindle_limits.max_power_kw = 0.8;
    let found = summary(&manifest);
    // 3 flutes at 300 mm/min and 10 000 rpm: 0.01 mm a flute, so kc is
    // 750 * 0.01^-0.23 = 2163.0, over 78.540 mm2 * 300 = 23.562 cm3/min.
    // The material's 5 N/mm on three lips of 5 mm, at a mean arm of 2.5 mm,
    // is 0.1875 N·m more at 10 000 rpm.
    let power = found.cutting_power_kw.unwrap();
    let edge = 0.1875 * 2.0 * std::f64::consts::PI * 10_000.0 / 60_000.0;
    assert!(
        (power - 23.562 * 2163.0 / 60_000.0 - edge).abs() < 1e-4,
        "{power}"
    );
    // The torque with it is over a limit the chip alone would pass.
    let torque = found.spindle_torque_nm.unwrap();
    assert!((torque - 0.9986).abs() < 1e-4, "{torque}");
    match found.power_cut {
        Some(WorstCut::Down { share, .. }) => assert_eq!(share, 1.0),
        other => panic!("{other:?}"),
    }
    let compiled = manifest.compile().unwrap();
    let bundle = verify_plan(&compiled, &plan_job(&compiled).unwrap()).unwrap();
    let finding = &bundle.findings[0];
    assert_eq!(finding.code, FindingCode::SpindlePowerExceeded);
    assert!(
        finding
            .detail
            .contains("goes straight down into metal under 100% of the cutter at 300 mm/min"),
        "{}",
        finding.detail
    );
}

/// A cutter of radius 5 with a corner of `corner_mm`, as chords of its arc.
fn with_corner(manifest: &mut JobManifest, corner_mm: f64) {
    let profile = &mut manifest.tools[0].cutter.segment.profile;
    let end = profile.pop().unwrap();
    *profile = (0..=24)
        .map(|i| {
            let turn = std::f64::consts::FRAC_PI_2 * f64::from(i) / 24.0;
            harness_kinematics::ProfilePoint {
                z_mm: corner_mm * (1.0 - turn.cos()),
                radius_mm: 5.0 - corner_mm + corner_mm * turn.sin(),
            }
        })
        .collect();
    profile[24].radius_mm = 5.0;
    profile.push(end);
}

/// The share of the cutter that goes down over metal is never given less than
/// it is, here for a hole across the blank's straight edge.
#[test]
fn a_plunge_over_an_edge_is_never_said_to_meet_less_metal_than_it_does() {
    for step in -19..=19 {
        // How far the hole's middle stands inside the blank, of radius 5.
        let inside = f64::from(step) * 0.25;
        let mut manifest = open_job(Strategy3Axis::Drill {
            holes_xy_mm: vec![[inside, 20.0]],
            bottom_z_mm: 7.0,
            peck_depth_mm: None,
            retract: DrillRetract::Rapid,
        });
        manifest.operations[0].cutting.max_deflection_mm = None;
        let Some(WorstCut::Down { share, .. }) = summary(&manifest).power_cut else {
            panic!("no plunge {inside} mm inside");
        };
        // The part of the disc beyond a chord at that distance.
        let d = inside / 5.0;
        let exact = 1.0 - (d.acos() - d * (1.0 - d * d).sqrt()) / std::f64::consts::PI;
        assert!(share >= exact, "{inside} mm inside: {share} below {exact}");
        assert!(share < exact + 0.04, "{inside} mm inside: {share}, {exact}");
    }
}

/// In a corner radius the chip is thinner than the feed per tooth, so it
/// needs more force for its size, and the edge is longer than it is high. The
/// plan is held to a sum over 400 level slices, each with its own radius and
/// lead angle, of a pass 4 mm beside the last: never below it.
#[test]
fn a_corner_radius_is_priced_at_the_chip_and_edge_it_has() {
    const CORNER: f64 = 2.0;
    const STEPOVER: f64 = 4.0;
    const TURNS: usize = 1800;
    let (kc, mc, ratio) = (750.0_f64, 0.23, 0.35);
    // 3 flutes at 1200 mm/min and 10 000 rpm.
    let (flutes, rpm, tooth) = (3.0, 10_000.0, 0.04_f64);
    let angle = |i: usize| (i as f64 + 0.5) * std::f64::consts::PI / TURNS as f64;
    for edge in [0.0, 5.0] {
        for depth in [0.1, 0.2, 0.5, 1.0, 2.0] {
            let mut manifest = open_job(Strategy3Axis::Face {
                min_xy_mm: [0.0, 0.0],
                max_xy_mm: [40.0, 40.0],
                bottom_z_mm: 12.0 - depth,
                max_stepdown_mm: 5.0,
                stepover_mm: STEPOVER,
                overhang_mm: 6.0,
            });
            with_corner(&mut manifest, CORNER);
            manifest
                .material_cutting
                .as_mut()
                .unwrap()
                .edge_force_n_per_mm = Some(edge);
            let found = summary(&manifest);

            let height = depth / 400.0;
            let mut torque_nm = 0.0;
            let (mut along, mut across) = (vec![0.0; TURNS], vec![0.0; TURNS]);
            for slice in 0..400 {
                let up = (f64::from(slice) + 0.5) * height;
                let lean = (CORNER - up) / CORNER;
                let sine = (1.0 - lean * lean).sqrt();
                let radius = 5.0 - CORNER + CORNER * sine;
                for i in 0..TURNS {
                    // The last pass cleared up to `radius` past its own path.
                    if radius * angle(i).cos() <= radius - STEPOVER {
                        continue;
                    }
                    let chip = tooth * angle(i).sin() * sine;
                    let force = (kc * chip.powf(1.0 - mc) + edge) * height / sine;
                    along[i] += force;
                    across[i] += ratio * force * sine;
                    torque_nm += force * radius / 1000.0 * flutes / (2 * TURNS) as f64;
                }
            }
            let power = torque_nm * rpm * 2.0 * std::f64::consts::PI / 60_000.0;
            let mut force = 0.0_f64;
            for first in 0..2 * TURNS / 3 {
                let (mut x, mut y) = (0.0, 0.0);
                for i in (first..TURNS).step_by(2 * TURNS / 3) {
                    let (sin, cos) = angle(i).sin_cos();
                    x -= along[i] * cos + across[i] * sin;
                    y += along[i] * sin - across[i] * cos;
                }
                force = force.max(x.hypot(y));
            }

            let (planned_kw, planned_n) = (
                found.cutting_power_kw.unwrap(),
                found.peak_forces.unwrap().resultant_n,
            );
            let name = format!("edge {edge}, {depth} deep");
            assert!(planned_kw >= power, "{name}: {planned_kw} below {power}");
            assert!(planned_n >= force, "{name}: {planned_n} below {force}");
            // The force is close. The width of cut is taken at the cutter's
            // side, where the pass before left the corner's own shape
            // standing, so the power comes out higher.
            assert!(planned_n < 1.03 * force, "{name}: {planned_n}, {force}");
            assert!(planned_kw < 1.4 * power, "{name}: {planned_kw}, {power}");
        }
    }
}

/// A plunge is priced ring by ring too: over a 2 mm corner on a 10 mm cutter
/// the lips are `3 * 3 / 2 + the integral of r along the arc` of arm, not
/// `5 * 5 / 2`.
#[test]
fn a_plunge_counts_the_length_of_the_lips_round_a_corner() {
    let mut manifest = open_job(Strategy3Axis::Drill {
        holes_xy_mm: vec![[20.0, 20.0]],
        bottom_z_mm: 7.0,
        peck_depth_mm: None,
        retract: DrillRetract::Feed { feed_mm_min: 600.0 },
    });
    with_corner(&mut manifest, 2.0);
    manifest.operations[0].cutting.max_deflection_mm = None;
    let mut torque = |edge| {
        manifest
            .material_cutting
            .as_mut()
            .unwrap()
            .edge_force_n_per_mm = Some(edge);
        summary(&manifest).spindle_torque_nm.unwrap()
    };
    // Along the arc of radius 2 about r = 3: 2 * (3 * pi / 2 + 2).
    let arm = 4.5 + 2.0 * (3.0 * std::f64::consts::FRAC_PI_2 + 2.0);
    let edge_nm = torque(5.0) - torque(0.0);
    assert!(
        (edge_nm / (3.0 * 5.0 * arm / 1000.0) - 1.0).abs() < 1e-3,
        "{edge_nm}"
    );
    // The chip is at least the flat cutter's 0.8111 N·m, and thins little.
    let chip_nm = torque(0.0);
    assert!((0.8111..0.87).contains(&chip_nm), "{chip_nm}");
}

const CELL: f64 = 0.2;
/// The most metal of one operation that may go unseen, seen from above and
/// over all its levels.
const SLIVER_MM2: f64 = 1.0;

/// The widest and deepest sideways cuts, found another way: the stock as a
/// field of fine square posts, cut down step by step along the moves.
struct Posts {
    nx: usize,
    ny: usize,
    tops: Vec<f64>,
}

impl Posts {
    fn new(size: Vec3) -> Self {
        let count = |span: f64| (span / CELL).round() as usize;
        let (nx, ny) = (count(size.0), count(size.1));
        Self {
            nx,
            ny,
            tops: vec![size.2; nx * ny],
        }
    }

    /// The widest and deepest sideways cut of an operation, and the area of
    /// the metal that has to be taken out of it to bring every place within
    /// what the plan says it meets.
    fn follow(&mut self, op: &PlannedOperation, radius: f64) -> (f64, f64, f64) {
        let summary = &op.cutting_summary;
        // A post is counted when its middle is reached, so the field can see
        // metal up to a cell and a half past the true edge.
        let radial = summary.max_radial_engagement_mm.unwrap_or(0.0) + 1.5 * CELL;
        let axial = summary.max_axial_engagement_mm.unwrap_or(0.0) + 1e-5;
        let (mut widest, mut deepest, mut unsaid) = (0.0_f64, 0.0_f64, 0);
        for mv in op
            .moves
            .iter()
            .filter(|m| m.kind == PlannedMoveKind::FeedCut)
        {
            let (a, b) = (mv.start_part_tip_mm, mv.end_part_tip_mm);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let length = dx.hypot(dy);
            let steps = ((length / (0.5 * CELL)).ceil() as usize).max(1);
            for step in 0..=steps {
                let t = step as f64 / steps as f64;
                let (x, y, z) = (a.0 + dx * t, a.1 + dy * t, a.2.min(b.2));
                let range = |c: f64, n: usize| {
                    let low = ((c - radius) / CELL).floor().max(0.0) as usize;
                    low..(((c + radius) / CELL).ceil().max(0.0) as usize).min(n)
                };
                let (mut right, mut left) = (f64::NEG_INFINITY, f64::INFINITY);
                // Posts deeper than the plan says, and wider from either side.
                let (mut deep, mut from_right, mut from_left) = (0, 0, 0);
                for j in range(y, self.ny) {
                    for i in range(x, self.nx) {
                        let p = ((i as f64 + 0.5) * CELL - x, (j as f64 + 0.5) * CELL - y);
                        let top = &mut self.tops[j * self.nx + i];
                        if p.0.hypot(p.1) > radius || *top <= z + 1e-9 {
                            continue;
                        }
                        if length > 1e-9 {
                            let side = (p.0 * dy - p.1 * dx) / length;
                            right = right.max(side);
                            left = left.min(side);
                            deepest = deepest.max(*top - z);
                            deep += i32::from(*top - z > axial);
                            from_right += i32::from(radius + side > radial);
                            from_left += i32::from(radius - side > radial);
                        }
                        *top = z;
                    }
                }
                if right >= left {
                    widest = widest.max((radius + right).min(radius - left));
                }
                unsaid += deep.max(from_right.min(from_left));
            }
        }
        (widest, deepest, f64::from(unsaid) * CELL * CELL)
    }
}

/// Random jobs of up to three operations: what the plan says the cutter
/// meets is never less than what the field of posts finds, to its cell and
/// but for a sliver, and not much more.
#[test]
fn the_engagement_is_never_less_than_a_separate_simulation_finds() {
    let mut rng = Rng(0x0c07_11d3_52ab_9e01);
    let (mut compared, mut close, mut slivers) = (0, 0, 0);
    let jobs = std::env::var("CAM_RANDOM_JOBS").map_or(25, |n| n.parse().unwrap());
    while compared < jobs {
        let size = Vec3(30.0, 24.0, 12.0);
        let mut manifest = open_job(contour(1.0, 1));
        manifest.stock.shape = boxed(size);
        manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(1.0, 1.0, 1.0)];
        manifest.target.outer = [Vec3(0.0, 0.0, 0.0), size];
        manifest.tools = vec![flat_endmill("a", 1, 6.0), flat_endmill("b", 2, 10.0)];
        let first = manifest.operations[0].clone();
        manifest.operations.clear();
        for i in 0..1 + rng.pick(3) {
            let mut op = first.clone();
            let tool = rng.pick(2);
            let diameter = [6.0, 10.0][tool];
            op.id = format!("op{i}");
            op.tool_record_id = ["a", "b"][tool].into();
            op.cutting.max_deflection_mm = None;
            op.heights.top_z_mm = rng.range(9.0, 12.0);
            let bottom_z_mm = (rng.range(1.0, 8.0) * 1e4).round() / 1e4;
            let max_stepdown_mm = rng.range(1.0, 6.0);
            let stepover_mm = rng.range(0.6, 0.84 * diameter);
            let (x, y) = (rng.span(-3.0, 33.0, 2.0), rng.span(-3.0, 27.0, 2.0));
            let (low, high) = ([x[0], y[0]], [x[1], y[1]]);
            let direction = [MillingDirection::Climb, MillingDirection::Conventional][rng.pick(2)];
            op.strategy = match rng.pick(3) {
                0 => Strategy3Axis::Face {
                    min_xy_mm: low,
                    max_xy_mm: high,
                    bottom_z_mm,
                    max_stepdown_mm,
                    stepover_mm,
                    overhang_mm: rng.range(0.0, 7.0),
                },
                1 => Strategy3Axis::PocketRect {
                    min_xy_mm: low,
                    max_xy_mm: high,
                    bottom_z_mm,
                    max_stepdown_mm,
                    stepover_mm,
                    radial_stock_to_leave_mm: 0.0,
                    axial_stock_to_leave_mm: 0.0,
                    direction,
                },
                _ => Strategy3Axis::ContourRect {
                    boss_min_xy_mm: low,
                    boss_max_xy_mm: high,
                    bottom_z_mm,
                    max_stepdown_mm,
                    radial_offset_passes: 1 + rng.pick(3) as u32,
                    stepover_mm,
                    radial_stock_to_leave_mm: 0.0,
                    axial_stock_to_leave_mm: 0.0,
                    direction,
                },
            };
            manifest.operations.push(op);
        }
        // A pocket narrower than its cutter is refused; draw again.
        let Ok(compiled) = manifest.compile() else {
            continue;
        };
        let plan = plan_job(&compiled).unwrap();
        let mut posts = Posts::new(size);
        for (op, declared) in plan.operations.iter().zip(&manifest.operations) {
            let radius = if op.tool_record_id == "a" { 3.0 } else { 5.0 };
            let (widest, deepest, unsaid) = posts.follow(op, radius);
            let summary = &op.cutting_summary;
            let radial = summary.max_radial_engagement_mm.unwrap_or(0.0);
            let axial = summary.max_axial_engagement_mm.unwrap_or(0.0);
            // The plan looks at places and points, so a sliver between them
            // can go unseen.
            assert!(
                unsaid <= SLIVER_MM2,
                "{unsaid} mm2 past {radial} by {axial}, {widest} by {deepest}: {declared:?}"
            );
            slivers += i32::from(unsaid > 0.0);
            compared += 1;
            if radial <= widest + 2.0 * CELL && axial <= deepest + 1e-3 {
                close += 1;
            }
        }
    }
    println!("{close} of {compared} within two cells above, {slivers} with a sliver unseen");
    assert!(slivers * 500 <= compared, "{slivers} of {compared}");
    assert!(close * 10 >= compared * 9, "{close} of {compared}");
}

/// A move too short for the program to write is left out, so the plunge after
/// it starts a hair beside where it ends. The machine goes straight down, and
/// so does the check.
#[test]
fn a_plunge_that_follows_a_move_left_out_is_still_straight_down() {
    let job = |hole_x: f64, declared: Option<bool>| {
        let mut manifest = open_job(Strategy3Axis::Drill {
            holes_xy_mm: vec![[hole_x, 8.0]],
            bottom_z_mm: 6.0,
            peck_depth_mm: None,
            retract: DrillRetract::Rapid,
        });
        manifest.target.inner = [Vec3(30.0, 30.0, 0.0), Vec3(31.0, 31.0, 1.0)];
        manifest.tools[0].centre_cutting = declared;
        // Home stands over the hole as a person typed it, at the height of
        // the clearance and the retract, so nothing puts the tool right
        // before it goes down.
        manifest.home_position_part_mm = Vec3(17.3205, 8.0, 14.0);
        let op = &mut manifest.operations[0];
        op.heights.clearance_z_mm = 14.0;
        op.heights.retract_z_mm = 14.0;
        op.cutting.max_deflection_mm = None;
        manifest
    };
    let exact = job(17.3205, Some(true));
    for hole_x in [17.320_508, 17.320_54, 17.320_46] {
        let beside = job(hole_x, Some(true));
        let ops = planned(&beside);
        let first = &ops[0].moves[0];
        assert_ne!(first.start_part_tip_mm.0, first.end_part_tip_mm.0);
        assert_eq!(first.end_part_tip_mm.2, 6.0);
        // One plunge, with the power it has from exactly over the hole.
        let (found, wanted) = (&ops[0].cutting_summary, summary(&exact));
        assert!(
            matches!(found.power_cut, Some(WorstCut::Down { .. })),
            "{found:?}"
        );
        assert_eq!(found.cutting_power_kw, wanted.cutting_power_kw);
        assert_eq!(found.max_radial_engagement_mm, None);

        let refused = plan_job(&job(hole_x, None).compile().unwrap()).unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("goes straight down through 6 mm of metal at move 0"),
            "{refused}"
        );
    }
}

/// A tool with no edge at its centre breaks when it is sent straight down
/// into metal, so it is sent only when it is declared to cut there.
#[test]
fn a_tool_not_declared_to_cut_at_its_centre_is_not_plunged_into_metal() {
    let pocket = Strategy3Axis::PocketRect {
        min_xy_mm: [8.0, 8.0],
        max_xy_mm: [32.0, 32.0],
        bottom_z_mm: 8.0,
        max_stepdown_mm: 4.0,
        stepover_mm: 4.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction: MillingDirection::Climb,
    };
    let job = |declared: Option<bool>, strategy: &Strategy3Axis| {
        let mut manifest = open_job(strategy.clone());
        manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(1.0, 1.0, 1.0)];
        manifest.tools[0].centre_cutting = declared;
        manifest
    };
    let plan = |manifest: &JobManifest| {
        plan_job(&manifest.compile().unwrap())
            .map(|_| ())
            .map_err(|error| error.to_string())
    };
    plan(&job(Some(true), &pocket)).unwrap();
    for declared in [None, Some(false)] {
        let refused = plan(&job(declared, &pocket)).unwrap_err();
        assert!(
            refused.contains("goes straight down through 4 mm of metal at move 3"),
            "{refused}"
        );
        assert!(
            refused.contains("not declared to cut at its centre"),
            "{refused}"
        );
        assert!(refused.contains("declare centre_cutting"), "{refused}");
    }

    // The other ways down that meet no metal under the middle of the cutter
    // are allowed: beside the stock, and where a hole is drilled first.
    let face = Strategy3Axis::Face {
        min_xy_mm: [0.0, 0.0],
        max_xy_mm: [40.0, 40.0],
        bottom_z_mm: 10.0,
        max_stepdown_mm: 2.0,
        stepover_mm: 5.0,
        overhang_mm: 3.0,
    };
    plan(&job(None, &face)).unwrap();
    let onto_the_edge = Strategy3Axis::Face {
        min_xy_mm: [0.0, 0.0],
        max_xy_mm: [40.0, 40.0],
        bottom_z_mm: 10.0,
        max_stepdown_mm: 2.0,
        stepover_mm: 5.0,
        overhang_mm: 0.0,
    };
    assert!(plan(&job(None, &onto_the_edge)).is_err());

    let mut drilled = job(None, &pocket);
    let mut drill = flat_endmill("drill-6", 2, 6.0);
    // A pointed drill needs no word: its edges run to its axis.
    drill.centre_cutting = None;
    drill.cutter.segment.profile[0].radius_mm = 0.0;
    drill.cutter.segment.profile.insert(
        1,
        harness_kinematics::ProfilePoint {
            z_mm: 1.8,
            radius_mm: 3.0,
        },
    );
    drilled.tools.push(drill);
    let mut hole = drilled.operations[0].clone();
    hole.id = "op0-entry".into();
    hole.tool_record_id = "drill-6".into();
    hole.cutting.max_deflection_mm = None;
    hole.strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[20.0, 20.0]],
        // Its point goes below the pocket's floor, its full width to it.
        bottom_z_mm: 6.2,
        peck_depth_mm: Some(2.0),
        retract: DrillRetract::Feed { feed_mm_min: 600.0 },
    };
    drilled.operations.insert(0, hole);
    plan(&drilled).unwrap();
}
