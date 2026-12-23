#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use harness_cam::{
    execute_cam_stages, plan_job, post_program, verify_plan, CompileError, DrillRetract,
    FindingCode, FindingSeverity, JobManifest, MillingDirection, PlannedMoveKind, SectionsFrom,
    Strategy3Axis,
};
use harness_cutting::MaterialToolSection;
use harness_kinematics::{ProfilePoint, Vec3};

use common::{flat_endmill, sample_facing_manifest};

#[test]
fn canonical_manifest_digest_is_invariant_to_negative_zero_and_json_key_order() {
    let m1 = sample_facing_manifest();
    let mut m2 = m1.clone();
    m2.home_position_part_mm = Vec3(-0.0, -0.0, 35.0);
    m2.work_offset.origin_mm = Vec3(-0.0, -0.0, -0.0);

    let c1 = m1.compile().unwrap();
    let c2 = m2.compile().unwrap();
    assert_eq!(c1.digest(), c2.digest());
    assert_eq!(c1.canonical_bytes(), c2.canonical_bytes());
    assert!(c1.verify_integrity());

    // Round-trip through shuffled JSON object keys and verify identical digest.
    let val = serde_json::to_value(&m1).unwrap();
    let reparsed: JobManifest = serde_json::from_value(val).unwrap();
    assert_eq!(reparsed.compile().unwrap().digest(), c1.digest());
}

#[test]
fn compiler_refuses_missing_rates_bad_dialects_bad_tools_and_impossible_operations() {
    // 1. Missing linear axis max_rate
    let mut no_rate = sample_facing_manifest();
    no_rate.machine_profile.linear[2].max_rate = None;
    assert!(matches!(
        no_rate.compile(),
        Err(CompileError::MissingAxisRate { axis }) if axis == "Z"
    ));

    // 2. Unsupported work coordinate system G53
    let mut bad_wcs = sample_facing_manifest();
    bad_wcs.dialect.work_coordinate_code = "G53".into();
    assert!(matches!(bad_wcs.compile(), Err(CompileError::Dialect(_))));

    // 3. Tool nominal diameter disagrees with revolved cutter profile
    let mut bad_diam = sample_facing_manifest();
    bad_diam.tools[0].nominal_diameter_mm = 12.0;
    assert!(matches!(bad_diam.compile(), Err(CompileError::Tool { .. })));

    // 4. max_deflection_mm without structural_sections
    let mut no_sections = sample_facing_manifest();
    no_sections.tools[0].structural_sections.clear();
    assert!(matches!(
        no_sections.compile(),
        Err(CompileError::Operation { .. })
    ));

    // 5. Pocket narrower than cutter diameter + radial stock to leave
    let mut tiny_pocket = sample_facing_manifest();
    tiny_pocket.operations[0].strategy = Strategy3Axis::PocketRect {
        min_xy_mm: [10.0, 10.0],
        max_xy_mm: [19.5, 25.0],
        bottom_z_mm: 8.0,
        max_stepdown_mm: 1.0,
        stepover_mm: 4.0,
        radial_stock_to_leave_mm: 0.2,
        axial_stock_to_leave_mm: 0.1,
        direction: MillingDirection::Climb,
    };
    assert!(matches!(
        tiny_pocket.compile(),
        Err(CompileError::Operation { reason, .. }) if reason.contains("exceeds pocket width")
    ));

    // 6. Pointed/tapered drill with rapid hole retract is refused (must declare feed retract)
    let mut pointed_drill_job = sample_facing_manifest();
    let mut drill = flat_endmill("tool-drill8", 2, 8.0);
    drill.cutter.segment.profile = vec![
        ProfilePoint {
            z_mm: 0.0,
            radius_mm: 0.0,
        },
        ProfilePoint {
            z_mm: 2.4,
            radius_mm: 4.0,
        },
        ProfilePoint {
            z_mm: 16.0,
            radius_mm: 4.0,
        },
    ];
    pointed_drill_job.tools.push(drill);
    pointed_drill_job.operations[0].tool_record_id = "tool-drill8".into();
    pointed_drill_job.operations[0].strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[10.0, 15.0]],
        bottom_z_mm: 4.0,
        peck_depth_mm: Some(2.0),
        retract: DrillRetract::Rapid,
    };
    assert!(matches!(
        pointed_drill_job.compile(),
        Err(CompileError::Operation { reason, .. }) if reason.contains("constant-radius cutter")
    ));

    // Switching the pointed drill to explicit feed retract compiles and plans cleanly.
    pointed_drill_job.operations[0].strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[10.0, 15.0], [30.0, 15.0]],
        bottom_z_mm: 4.0,
        peck_depth_mm: Some(3.0),
        retract: DrillRetract::Feed { feed_mm_min: 600.0 },
    };
    let compiled_drill = pointed_drill_job.compile().unwrap();
    let planned_drill = plan_job(&compiled_drill).unwrap();
    assert_eq!(planned_drill.operations[0].cutting_summary.axial_passes, 3);

    // 7. Home Z below clearance Z is refused
    let mut low_home = sample_facing_manifest();
    low_home.home_position_part_mm = Vec3(0.0, 0.0, 18.0);
    assert!(matches!(
        low_home.compile(),
        Err(CompileError::Operation { .. })
    ));
}

#[test]
fn all_four_three_axis_strategies_separate_rapids_and_compute_cutting_physics() {
    let mut manifest = sample_facing_manifest();
    manifest.target.check_leftover = false;

    // Add PocketRect (oblong climb), ContourRect (outside boss climb), and Peck Drill.
    let mut op_pocket = manifest.operations[0].clone();
    op_pocket.id = "op2-pocket-oblong".into();
    op_pocket.heights.top_z_mm = 10.0;
    op_pocket.strategy = Strategy3Axis::PocketRect {
        min_xy_mm: [6.0, 6.0],
        max_xy_mm: [34.0, 24.0],
        bottom_z_mm: 7.0,
        max_stepdown_mm: 1.5,
        stepover_mm: 4.0,
        radial_stock_to_leave_mm: 0.2,
        axial_stock_to_leave_mm: 0.1,
        direction: MillingDirection::Climb,
    };

    let mut op_contour = manifest.operations[0].clone();
    op_contour.id = "op3-contour-boss".into();
    op_contour.heights.top_z_mm = 10.0;
    op_contour.strategy = Strategy3Axis::ContourRect {
        boss_min_xy_mm: [10.0, 8.0],
        boss_max_xy_mm: [30.0, 22.0],
        bottom_z_mm: 8.5,
        max_stepdown_mm: 1.5,
        radial_offset_passes: 2,
        stepover_mm: 3.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction: MillingDirection::Climb,
    };

    let mut op_drill = manifest.operations[0].clone();
    op_drill.id = "op4-peck-drill".into();
    op_drill.heights.top_z_mm = 10.0;
    op_drill.strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[12.0, 15.0], [28.0, 15.0]],
        bottom_z_mm: 5.0,
        peck_depth_mm: Some(2.5),
        retract: DrillRetract::Rapid,
    };

    manifest.operations.push(op_pocket);
    manifest.operations.push(op_contour);
    manifest.operations.push(op_drill);

    let compiled = manifest.compile().unwrap();
    let planned = plan_job(&compiled).unwrap();
    assert_eq!(planned.operations.len(), 4);
    assert!(planned.estimated_cycle_time_s > 0.0);

    // Every rapid traverse in every strategy must either stay purely in an XY safe plane
    // (Z >= clearance_z_mm, delta_z == 0) or move purely along Z (delta_x == 0, delta_y == 0).
    // Every operation returns home; only the last, before the program end,
    // then retracts to the safe machine Z, since all four share one tool.
    for (at, (op_plan, op_decl)) in planned
        .operations
        .iter()
        .zip(&manifest.operations)
        .enumerate()
    {
        let first = op_plan.moves.first().unwrap();
        let last = op_plan.moves.iter().rfind(|m| !m.machine_retract).unwrap();
        assert_eq!(first.start_part_tip_mm, manifest.home_position_part_mm);
        assert_eq!(last.end_part_tip_mm, manifest.home_position_part_mm);
        let retracts = op_plan.moves.iter().filter(|m| m.machine_retract).count();
        assert_eq!(retracts, usize::from(at == 3), "{}", op_plan.operation_id);

        for mv in &op_plan.moves {
            if mv.kind == PlannedMoveKind::RapidTraverse {
                let dx = (mv.end_part_tip_mm.0 - mv.start_part_tip_mm.0).abs();
                let dy = (mv.end_part_tip_mm.1 - mv.start_part_tip_mm.1).abs();
                let dz = (mv.end_part_tip_mm.2 - mv.start_part_tip_mm.2).abs();
                let pure_z = dx < 1e-9 && dy < 1e-9;
                let safe_xy =
                    dz < 1e-9 && mv.start_part_tip_mm.2 >= op_decl.heights.clearance_z_mm - 1e-9;
                assert!(
                    pure_z || safe_xy,
                    "diagonal XY+Z rapid detected in {}: {:?} -> {:?}",
                    op_plan.operation_id,
                    mv.start_part_tip_mm,
                    mv.end_part_tip_mm
                );
            }
        }
    }

    // Milling operations populate full harness-cutting metrics; axial drill leaves peripheral metrics None.
    for milling_idx in [0, 1, 2] {
        let s = &planned.operations[milling_idx].cutting_summary;
        assert!(s.metrics.is_some());
        assert!(s.cutting_power_kw.unwrap() > 0.0);
        assert!(s.spindle_torque_nm.unwrap() > 0.0);
        assert!(s.peak_forces.unwrap().resultant_n > 0.0);
        assert!(s.tip_deflection_mm.unwrap() > 0.0);
    }
    assert!(planned.operations[3].cutting_summary.metrics.is_none());
}

#[test]
fn verifier_flags_spindle_power_torque_and_tool_deflection_exceedances() {
    let mut manifest = sample_facing_manifest();
    manifest.spindle_limits.max_power_kw = 0.02;
    manifest.spindle_limits.max_torque_nm = 0.02;
    manifest.operations[0].cutting.max_deflection_mm = Some(1e-6);

    let compiled = manifest.compile().unwrap();
    let planned = plan_job(&compiled).unwrap();
    let bundle = verify_plan(&compiled, &planned).unwrap();

    for expected in [
        FindingCode::SpindlePowerExceeded,
        FindingCode::SpindleTorqueExceeded,
        FindingCode::ToolDeflectionExceeded,
    ] {
        assert!(
            bundle
                .findings
                .iter()
                .any(|f| f.code == expected && f.severity == FindingSeverity::Blocking),
            "missing expected finding {expected:?} in {:?}",
            bundle.findings
        );
    }
}

/// `move_bound` must never undercount, or a job too large to plan could still
/// be planned; this sweeps each strategy's step sizes, depths, passes, holes
/// and directions, plans each case alone and compares.
#[test]
fn the_move_bound_is_never_below_the_planned_moves_for_any_strategy() {
    let base = sample_facing_manifest();
    let mut cases: Vec<(String, Strategy3Axis)> = Vec::new();
    for stepover in [0.3, 1.0, 2.7, 4.0, 6.0] {
        for stepdown in [0.25, 0.7, 1.5, 4.0] {
            cases.push((
                format!("face {stepover} {stepdown}"),
                Strategy3Axis::Face {
                    min_xy_mm: [0.0, 0.0],
                    max_xy_mm: [40.0, 30.0],
                    bottom_z_mm: 9.0,
                    max_stepdown_mm: stepdown,
                    stepover_mm: stepover,
                    overhang_mm: 3.0,
                },
            ));
            for (direction, max_xy) in [
                (MillingDirection::Climb, [34.0, 24.0]),
                (MillingDirection::Conventional, [24.0, 34.0]),
                (MillingDirection::Climb, [20.0, 20.0]),
            ] {
                cases.push((
                    format!("pocket {stepover} {stepdown} {direction:?} {max_xy:?}"),
                    Strategy3Axis::PocketRect {
                        min_xy_mm: [6.0, 6.0],
                        max_xy_mm: max_xy,
                        bottom_z_mm: 7.0,
                        max_stepdown_mm: stepdown,
                        stepover_mm: stepover,
                        radial_stock_to_leave_mm: 0.2,
                        axial_stock_to_leave_mm: 0.1,
                        direction,
                    },
                ));
            }
            for passes in [1, 2, 5] {
                for direction in [MillingDirection::Climb, MillingDirection::Conventional] {
                    cases.push((
                        format!("contour {stepover} {stepdown} {passes} {direction:?}"),
                        Strategy3Axis::ContourRect {
                            boss_min_xy_mm: [10.0, 8.0],
                            boss_max_xy_mm: [30.0, 22.0],
                            bottom_z_mm: 6.5,
                            max_stepdown_mm: stepdown,
                            radial_offset_passes: passes,
                            stepover_mm: stepover,
                            radial_stock_to_leave_mm: 0.1,
                            axial_stock_to_leave_mm: 0.0,
                            direction,
                        },
                    ));
                }
            }
        }
    }
    for peck in [None, Some(0.4), Some(1.0), Some(2.5), Some(7.0)] {
        for retract in [
            DrillRetract::Rapid,
            DrillRetract::Feed { feed_mm_min: 200.0 },
        ] {
            for holes in [1, 3] {
                cases.push((
                    format!("drill {peck:?} {retract:?} {holes}"),
                    Strategy3Axis::Drill {
                        holes_xy_mm: (0..holes)
                            .map(|i| [12.0 + 6.0 * f64::from(i), 15.0])
                            .collect(),
                        bottom_z_mm: 5.0,
                        peck_depth_mm: peck,
                        retract,
                    },
                ));
            }
        }
    }
    let (mut planned_cases, mut worst) = (0, (0.0_f64, String::new()));
    for (name, strategy) in cases {
        let mut manifest = base.clone();
        manifest.target.check_leftover = false;
        manifest.operations[0].heights.top_z_mm = 10.0;
        manifest.operations[0].strategy = strategy;
        let Ok(compiled) = manifest.compile() else {
            continue;
        };
        let Ok(plan) = plan_job(&compiled) else {
            continue;
        };
        planned_cases += 1;
        let planned: usize = plan.operations.iter().map(|op| op.moves.len()).sum();
        let bound = harness_cam::move_bound(&compiled);
        assert!(
            bound >= planned as f64,
            "{name}: bound {bound} < planned {planned}"
        );
        let ratio = bound / planned as f64;
        if ratio > worst.0 {
            worst = (ratio, name);
        }
    }
    println!(
        "{planned_cases} cases planned; largest bound to plan ratio {:.2} ({})",
        worst.0, worst.1
    );
    assert!(planned_cases > 100, "only {planned_cases} cases planned");
}

#[test]
fn compiler_refuses_a_work_offset_that_turns_the_part_and_keeps_one_that_shifts_it() {
    // A shift alone: the post's G54 is exactly this.
    let mut shifted = sample_facing_manifest();
    shifted.work_offset.origin_mm = Vec3(20.0, 10.0, -5.0);
    assert!(shifted.compile().is_ok());

    // Turned 90 degrees about Z, and tilted 10 degrees about X. Each is a
    // valid frame, but the ISO RS-274 post has no rotation command.
    let mut turned = sample_facing_manifest();
    turned.work_offset.x_axis = Vec3(0.0, 1.0, 0.0);
    let tilt = 10_f64.to_radians();
    let mut tilted = sample_facing_manifest();
    tilted.work_offset.z_axis = Vec3(0.0, -tilt.sin(), tilt.cos());
    for manifest in [turned, tilted] {
        match manifest.compile() {
            Err(error @ CompileError::RotatedWorkOffset { .. }) => {
                let text = error.to_string();
                assert!(text.contains("ISO RS-274"), "{text}");
                assert!(text.contains("turn the part model"), "{text}");
            }
            other => panic!("expected a turned work offset refusal, got {other:?}"),
        }
    }

    // A lean below a micrometre across a metre is still the machine's axis.
    let mut nearly = sample_facing_manifest();
    nearly.work_offset.x_axis = Vec3(1.0, 5e-7, 0.0);
    assert!(nearly.compile().is_ok());
}

#[test]
fn compiler_refuses_two_tools_without_tool_length_compensation() {
    // Two tools: the plan places each tip from that tool's own gauge
    // length, which the controller only does with G43 H<n>.
    let mut two_tools = sample_facing_manifest();
    two_tools.tools.push(flat_endmill("tool-em6-3f", 2, 6.0));
    let mut finish = two_tools.operations[0].clone();
    finish.id = "op2-face-finish".into();
    finish.tool_record_id = "tool-em6-3f".into();
    two_tools.operations.push(finish);
    assert!(two_tools.compile().is_ok());

    let mut no_compensation = two_tools.clone();
    no_compensation.dialect.use_tool_length_comp = false;
    match no_compensation.compile() {
        Err(error @ CompileError::ToolsWithoutLengthCompensation { .. }) => {
            let text = error.to_string();
            assert!(text.contains("[1, 2]"), "{text}");
            assert!(text.contains("tool length compensation"), "{text}");
        }
        other => panic!("expected a refusal of two tools without G43, got {other:?}"),
    }

    // One tool used twice needs no compensation: its length is the one
    // the controller was set with.
    let mut one_tool = no_compensation.clone();
    one_tool.operations[1].tool_record_id = "tool-em10-3f".into();
    assert!(one_tool.compile().is_ok());

    // A tool declared but never used is never loaded, so it does not count.
    let mut unused = no_compensation;
    unused.operations.truncate(1);
    assert!(unused.compile().is_ok());
}

/// The XY distance from `p` to the segment from `a` to `b`.
fn distance_to_segment(p: (f64, f64), a: Vec3, b: Vec3) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length_sq = dx * dx + dy * dy;
    let t = if length_sq > 0.0 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.0 - (a.0 + t * dx)).hypot(p.1 - (a.1 + t * dy))
}

/// The points of a 0.05 mm grid over `[min, max]` that are farther than
/// `radius` from every feed move ending at `floor_z`: what a cutter of that
/// floor radius would leave standing on that floor.
fn uncut_points(
    moves: &[(Vec3, Vec3)],
    floor_z: f64,
    radius: f64,
    min: (f64, f64),
    max: (f64, f64),
) -> Vec<(f64, f64)> {
    let floor: Vec<_> = moves
        .iter()
        .filter(|(_, end)| (end.2 - floor_z).abs() < 1e-9)
        .collect();
    let step = 0.05;
    let nx = ((max.0 - min.0) / step).round() as usize;
    let ny = ((max.1 - min.1) / step).round() as usize;
    let mut uncut = Vec::new();
    for i in 0..=nx {
        for j in 0..=ny {
            let p = (min.0 + i as f64 * step, min.1 + j as f64 * step);
            if floor
                .iter()
                .all(|(a, b)| distance_to_segment(p, *a, *b) > radius)
            {
                uncut.push(p);
            }
        }
    }
    uncut
}

#[test]
fn pocket_rings_above_the_stepover_cap_would_leave_pins_and_are_refused() {
    // A 6 mm flat cutter (floor radius 3) in a pocket whose centre path is
    // 20.4 x 14 mm around (20, 15): two square-cornered rings 5.1 mm apart,
    // exactly 0.85 of the diameter.
    let mut pocket = sample_facing_manifest();
    pocket.tools.push(flat_endmill("tool-em6-3f", 2, 6.0));
    pocket.operations[0].tool_record_id = "tool-em6-3f".into();
    pocket.operations[0].strategy = Strategy3Axis::PocketRect {
        min_xy_mm: [6.8, 5.0],
        max_xy_mm: [33.2, 25.0],
        bottom_z_mm: 11.0,
        max_stepdown_mm: 1.0,
        stepover_mm: 5.1,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction: MillingDirection::Climb,
    };
    let compiled = pocket.compile().unwrap();
    let plan = plan_job(&compiled).unwrap();
    let feeds: Vec<(Vec3, Vec3)> = plan.operations[0]
        .moves
        .iter()
        .filter(|m| m.kind == PlannedMoveKind::FeedCut)
        .map(|m| (m.start_part_tip_mm, m.end_part_tip_mm))
        .collect();
    let (min, max) = ((9.8, 8.0), (30.2, 22.0));

    // At the cap the 3 mm floor radius leaves nothing inside the outer ring.
    // The worst point, on a corner diagonal, is 5.1 / (1 + sqrt 2) * sqrt 2
    // = 2.987 mm from both rings.
    assert!(uncut_points(&feeds, 11.0, 3.0, min, max).is_empty());

    // The same rings are 0.9 of the diameter of a cutter of floor radius
    // 5.1 / 1.8. That cutter leaves pins at the corners of the inner ring
    // that no link crosses, as worked by hand: 0.75 of the radius out along
    // the diagonal from the inner ring's top-right corner (25.1, 16.9).
    let narrow = 5.1 / 1.8;
    let pins = uncut_points(&feeds, 11.0, narrow, min, max);
    assert!(!pins.is_empty());
    let t = 0.75 * narrow;
    let corner_point = (25.1 + t, 16.9 + t);
    assert!(feeds
        .iter()
        .filter(|(_, end)| (end.2 - 11.0).abs() < 1e-9)
        .all(|(a, b)| distance_to_segment(corner_point, *a, *b) > narrow));
    assert!(pins
        .iter()
        .any(|p| (p.0 - corner_point.0).abs() < 0.1 && (p.1 - corner_point.1).abs() < 0.1));

    // So compile refuses a stepover above 0.85 of the floor diameter, and
    // says the largest it accepts.
    let mut wide = pocket.clone();
    if let Strategy3Axis::PocketRect { stepover_mm, .. } = &mut wide.operations[0].strategy {
        *stepover_mm = 5.4;
    }
    match wide.compile() {
        Err(CompileError::Operation { reason, .. }) => {
            assert!(reason.contains("stepover_mm (5.4)"), "{reason}");
            assert!(reason.contains("0.85"), "{reason}");
            assert!(reason.contains("(6 mm)"), "{reason}");
            assert!(reason.contains("use at most 5.1 mm"), "{reason}");
        }
        other => panic!("expected a refusal of the wide stepover, got {other:?}"),
    }

    // A cutter that may be up to 0.1 mm undersize is certain of a smaller
    // floor, so its cap is lower: 0.85 x 5.8 = 4.93 mm.
    let mut undersize = pocket;
    undersize.tools[1].cutter_radial_tolerance_mm = [0.1, 0.0];
    match undersize.compile() {
        Err(CompileError::Operation { reason, .. }) => {
            assert!(reason.contains("(5.8 mm)"), "{reason}");
            assert!(reason.contains("use at most 4.93 mm"), "{reason}");
        }
        other => panic!("expected a refusal for the undersize cutter, got {other:?}"),
    }
}

#[test]
fn compile_refuses_a_speed_feed_or_floor_the_program_cannot_say() {
    // The sample's program has no decimals on S, one on F and four on Z.
    let refusal = |change: &dyn Fn(&mut JobManifest)| {
        let mut manifest = sample_facing_manifest();
        change(&mut manifest);
        match manifest.compile() {
            Err(CompileError::Operation { reason, .. }) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    let bottom = |manifest: &mut JobManifest, z: f64| {
        let Strategy3Axis::Face { bottom_z_mm, .. } = &mut manifest.operations[0].strategy else {
            panic!("the sample faces");
        };
        *bottom_z_mm = z;
    };
    assert_eq!(
        refusal(&|m| m.operations[0].cutting.spindle_rpm = 9876.5),
        "spindle_rpm (9876.5) has more than the 0 decimals the post writes for a spindle speed, so the program would say 9876. Give 9876 instead"
    );
    // 48.6 in/min, converted.
    assert_eq!(
        refusal(&|m| m.operations[0].cutting.feed_mm_min = 1234.44),
        "feed_mm_min (1234.44) has more than the 1 decimal the post writes for a feed, so the program would say 1234.4. Give 1234.4 instead"
    );
    assert!(
        refusal(&|m| m.operations[0].cutting.plunge_feed_mm_min = 300.25)
            .starts_with("plunge_feed_mm_min (300.25)")
    );
    assert!(refusal(&|m| bottom(m, 10.00005)).starts_with(
        "bottom_z_mm (10.00005) has more than the 4 decimals the post writes for a height"
    ));
    // A pocket's floor is its bottom and the stock left on it together.
    assert!(refusal(&|m| {
        m.operations[0].strategy = Strategy3Axis::PocketRect {
            min_xy_mm: [5.0, 5.0],
            max_xy_mm: [35.0, 25.0],
            bottom_z_mm: 10.0,
            max_stepdown_mm: 1.0,
            stepover_mm: 5.0,
            radial_stock_to_leave_mm: 0.0,
            axial_stock_to_leave_mm: 0.10005,
            direction: MillingDirection::Climb,
        };
    })
    .starts_with("axial_stock_to_leave_mm (0.10005) has more than the 4 decimals"));
    // The numbers it says to give compile, and so does one that uses every
    // decimal the program has.
    let mut manifest = sample_facing_manifest();
    manifest.operations[0].cutting.spindle_rpm = 9876.0;
    manifest.operations[0].cutting.feed_mm_min = 1234.4;
    manifest.operations[0].cutting.plunge_feed_mm_min = 300.2;
    bottom(&mut manifest, 10.0005);
    manifest.compile().unwrap();

    // A drill is held to the feeds its program says: the plunge feed and the
    // feed it comes up at. It never moves at the cutting feed.
    let drill = |cutting: f64, plunge: f64, up: f64| {
        let mut manifest = sample_facing_manifest();
        let op = &mut manifest.operations[0];
        op.cutting.feed_mm_min = cutting;
        op.cutting.plunge_feed_mm_min = plunge;
        op.strategy = Strategy3Axis::Drill {
            holes_xy_mm: vec![[8.0, 8.0]],
            bottom_z_mm: 6.0,
            peck_depth_mm: None,
            retract: DrillRetract::Feed { feed_mm_min: up },
        };
        manifest
    };
    let compiled = drill(318.31, 200.0, 600.0).compile().unwrap();
    let plan = plan_job(&compiled).unwrap();
    let text = post_program(&compiled, &plan).unwrap().text;
    assert!(text.contains(" F200.0") && text.contains(" F600.0"));
    assert!(!text.contains("F318"), "{text}");
    for (manifest, says) in [
        (drill(300.0, 200.25, 600.0), "plunge_feed_mm_min (200.25)"),
        (drill(300.0, 200.0, 600.25), "retract feed_mm_min (600.25)"),
    ] {
        match manifest.compile() {
            Err(CompileError::Operation { reason, .. }) => {
                assert!(reason.starts_with(says), "{reason}");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

#[test]
fn compile_and_plan_refuse_a_safe_retract_height_that_cannot_lift_the_tool() {
    let refusal = |manifest: &JobManifest| match manifest.compile() {
        Err(CompileError::SafeRetract(reason)) => reason,
        other => panic!("expected a safe retract refusal, got {other:?}"),
    };

    // A manifest written before the field reads, so its job can be shown,
    // and compile refuses it: there is no default height.
    let mut value = serde_json::to_value(sample_facing_manifest()).unwrap();
    value["dialect"]
        .as_object_mut()
        .unwrap()
        .remove("safe_retract_machine_z_mm");
    let old: JobManifest = serde_json::from_value(value).unwrap();
    assert!(refusal(&old).contains("declares no safe_retract_machine_z_mm"));

    // Outside the Z travel inside its margin (-118 to 118), or finer than
    // the program's four decimals.
    let mut high = sample_facing_manifest();
    high.dialect.safe_retract_machine_z_mm = Some(119.0);
    assert!(refusal(&high).contains("-118 to 118 mm"));
    let mut fine = sample_facing_manifest();
    fine.dialect.safe_retract_machine_z_mm = Some(117.00001);
    assert!(refusal(&fine).contains("more than the 4 linear decimals"));

    // At home the 50 mm tool puts machine Z at 35 + 50 - 90 = -5. A safe
    // height at or below it would not lift the tool, so planning refuses.
    for safe in [-5.0, -10.0] {
        let mut low = sample_facing_manifest();
        low.dialect.safe_retract_machine_z_mm = Some(safe);
        let compiled = low.compile().unwrap();
        match plan_job(&compiled) {
            Err(error @ harness_cam::PlanError::RetractNotAboveHome { .. }) => {
                let text = error.to_string();
                assert!(text.contains("machine Z at -5 mm"), "{text}");
                assert!(text.contains(&format!("machine Z {safe} mm")), "{text}");
            }
            other => panic!("expected a retract below home refusal, got {other:?}"),
        }
    }
    let mut lifted = sample_facing_manifest();
    lifted.dialect.safe_retract_machine_z_mm = Some(-4.0);
    assert!(plan_job(&lifted.compile().unwrap()).is_ok());
}

/// The post writes X, Y and Z words, and a control moves the axis of that
/// name by them. A profile whose axes would take the tool elsewhere is
/// refused, and the refusal names the axis.
#[test]
fn compile_refuses_axes_whose_directions_the_post_cannot_write_and_names_them() {
    let refusal = |change: &dyn Fn(&mut JobManifest)| {
        let mut manifest = sample_facing_manifest();
        change(&mut manifest);
        manifest.compile().unwrap_err().to_string()
    };
    let turned = |index: usize, direction: Vec3| {
        move |m: &mut JobManifest| m.machine_profile.linear[index].direction = direction
    };
    // The table moves toward +X, so positive X takes the tool toward -X: the
    // part would be cut mirrored.
    let text = refusal(&turned(0, Vec3(1.0, 0.0, 0.0)));
    assert!(
        text.starts_with("linear axis \"X\" moves the tool along Vec3(-1.0"),
        "{text}"
    );
    assert!(refusal(&turned(1, Vec3(0.0, 1.0, 0.0))).starts_with("linear axis \"Y\""));
    assert!(refusal(&turned(2, Vec3(0.0, 0.0, -1.0))).starts_with("linear axis \"Z\""));
    // Leaning by more than a micrometre in a metre.
    let lean = 2e-6_f64;
    assert!(refusal(&turned(0, Vec3(-lean.cos(), lean.sin(), 0.0))).starts_with("linear axis"));
    let mut square = sample_facing_manifest();
    turned(0, Vec3(-1.0, 1e-7, 0.0))(&mut square);
    assert!(square.compile().is_ok());
    // X and Y changed over: a turned part.
    let text = refusal(&|m| {
        m.machine_profile.linear[0].direction = Vec3(0.0, -1.0, 0.0);
        m.machine_profile.linear[1].direction = Vec3(-1.0, 0.0, 0.0);
    });
    assert!(text.starts_with("linear axis \"X\""), "{text}");
    // Names no word moves.
    let text = refusal(&|m| m.machine_profile.linear[0].name = "U".into());
    assert!(
        text.contains("no linear axis named X; it names U, Y, Z"),
        "{text}"
    );
    // The same axes listed in another order are the same machine.
    let mut listed = sample_facing_manifest();
    listed.machine_profile.linear.swap(0, 2);
    listed.compile().unwrap();
}

/// A drill cuts at its plunge feed, so a cutting feed below it is no excess.
#[test]
fn a_plunge_or_drill_feed_above_the_cutting_feed_is_allowed() {
    let mut manifest = sample_facing_manifest();
    manifest.target.inner[1].2 = 5.8;
    manifest.target.check_leftover = false;
    manifest.operations[0].cutting.feed_mm_min = 100.0;
    manifest.operations[0].cutting.plunge_feed_mm_min = 300.0;
    let face = execute_cam_stages(&manifest).unwrap();
    assert!(face.stage5.findings.is_empty(), "{:?}", face.stage5);
    manifest.operations[0].strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[20.0, 15.0]],
        bottom_z_mm: 6.0,
        peck_depth_mm: None,
        retract: DrillRetract::Rapid,
    };
    let drill = execute_cam_stages(&manifest).unwrap();
    assert!(drill.stage5.findings.is_empty(), "{:?}", drill.stage5);
    assert!(drill.stage8.agreed_with_stage5);
    assert!(drill.posted.text.contains("Z6.0000 F300.0"));
}

/// Heights are the tip's. A tool positioned by a point above its tip would
/// cut that much deeper than the job says, with the same program text.
#[test]
fn compile_refuses_a_control_point_above_the_tip() {
    let mut manifest = sample_facing_manifest();
    manifest.tools[0].settings.control_point =
        harness_kinematics::ControlPoint::OnAxis { z_mm: 3.0 };
    let refused = manifest.compile().unwrap_err().to_string();
    assert!(refused.contains("3 mm deeper"), "{refused}");
    manifest.tools[0].settings.control_point =
        harness_kinematics::ControlPoint::OnAxis { z_mm: 0.0 };
    manifest.compile().unwrap();
}

/// A contour's rings have the same square corners as a pocket's.
#[test]
fn contour_rings_above_the_stepover_cap_would_leave_pins_and_are_refused() {
    let contour = |stepover_mm: f64, passes: u32| {
        let mut manifest = sample_facing_manifest();
        manifest.fixtures.clear();
        manifest.operations[0].strategy = Strategy3Axis::ContourRect {
            boss_min_xy_mm: [20.0, 20.0],
            boss_max_xy_mm: [40.0, 40.0],
            bottom_z_mm: 11.0,
            max_stepdown_mm: 1.0,
            radial_offset_passes: passes,
            stepover_mm,
            radial_stock_to_leave_mm: 0.0,
            axial_stock_to_leave_mm: 0.0,
            direction: MillingDirection::Climb,
        };
        manifest
    };
    // At the cap, 0.85 of the 10 mm cutter, two rings 5 and 13.5 mm outside
    // the boss leave nothing between them.
    let at_cap = plan_job(&contour(8.5, 2).compile().unwrap()).unwrap();
    let feeds: Vec<(Vec3, Vec3)> = at_cap.operations[0]
        .moves
        .iter()
        .filter(|m| m.kind == PlannedMoveKind::FeedCut)
        .map(|m| (m.start_part_tip_mm, m.end_part_tip_mm))
        .collect();
    // Only the boss stands: a point outside it is always within the radius.
    let outside = |p: &(f64, f64)| p.0 < 20.0 || p.0 > 40.0 || p.1 < 20.0 || p.1 > 40.0;
    let standing = |radius: f64| {
        uncut_points(&feeds, 11.0, radius, (6.5, 6.5), (53.5, 53.5))
            .into_iter()
            .filter(outside)
            .count()
    };
    assert_eq!(standing(5.0), 0);
    // For a cutter whose 0.9 they are, pins stand.
    assert!(standing(8.5 / 1.8) > 0);
    match contour(9.0, 2).compile() {
        Err(CompileError::Operation { reason, .. }) => {
            assert!(reason.starts_with("contour stepover_mm (9)"), "{reason}");
            assert!(reason.contains("use at most 8.5 mm"), "{reason}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    // One pass has no second ring.
    contour(9.0, 1).compile().unwrap();
}

/// Passes farther apart than the flat of the cutter leave ridges.
#[test]
fn a_face_stepover_above_the_flat_of_the_cutter_is_refused() {
    let mut manifest = sample_facing_manifest();
    // 2 mm corners on the 10 mm cutter: a 6 mm flat.
    manifest.tools[0].cutter.segment.profile = vec![
        ProfilePoint {
            z_mm: 0.0,
            radius_mm: 3.0,
        },
        ProfilePoint {
            z_mm: 2.0,
            radius_mm: 5.0,
        },
        ProfilePoint {
            z_mm: 16.0,
            radius_mm: 5.0,
        },
    ];
    let with_stepover = |stepover: f64| {
        let mut manifest = manifest.clone();
        if let Strategy3Axis::Face { stepover_mm, .. } = &mut manifest.operations[0].strategy {
            *stepover_mm = stepover;
        }
        manifest.compile()
    };
    with_stepover(6.0).unwrap();
    let refused = with_stepover(6.1).unwrap_err().to_string();
    assert!(refused.contains("ridges"), "{refused}");
    assert!(refused.contains("use at most 6 mm"), "{refused}");
}

/// The spindle turns the edges through the metal as well as the chips off
/// it, so an edge force the material declares counts in the checked power.
#[test]
fn the_checked_power_and_torque_include_the_declared_edge_force() {
    let summary = |edge: Option<f64>| {
        let mut manifest = sample_facing_manifest();
        manifest
            .material_cutting
            .as_mut()
            .unwrap()
            .edge_force_n_per_mm = edge;
        let plan = plan_job(&manifest.compile().unwrap()).unwrap();
        let summary = &plan.operations[0].cutting_summary;
        (
            summary.cutting_power_kw.unwrap(),
            summary.spindle_torque_nm.unwrap(),
        )
    };
    let (chip_kw, chip_nm) = summary(None);
    let (power_kw, torque_nm) = summary(Some(5.0));
    // Half the 10 mm cutter in the cut is a quarter turn, so 3 flutes have
    // 0.75 teeth in it on average: 5 N/mm * 1 mm deep * 0.75 = 3.75 N at
    // 314.159 m/min = 0.019635 kW, and 3.75 N * 5 mm = 0.01875 N.m.
    assert!((power_kw - chip_kw - 0.019_635).abs() < 1e-6, "{power_kw}");
    assert!((torque_nm - chip_nm - 0.018_75).abs() < 1e-6, "{torque_nm}");
}

fn section(length_mm: f64, diameter_mm: f64) -> MaterialToolSection {
    MaterialToolSection {
        length_mm,
        diameter_mm,
        youngs_modulus_gpa: 600.0,
        poissons_ratio: 0.22,
    }
}

/// The sections run from the tip up to the holder face. The two orders of a
/// 6 mm shank behind 8 mm of flutes bend by more than a factor of two apart,
/// so a list that does not say which it is takes the worse.
#[test]
fn deflection_reads_the_sections_from_the_tip_and_takes_the_worse_order_when_unsaid() {
    let found = |sections: [MaterialToolSection; 2], from: Option<SectionsFrom>| {
        let mut manifest = sample_facing_manifest();
        manifest.tools[0].structural_sections = sections.to_vec();
        manifest.tools[0].structural_sections_from = from;
        manifest.operations[0].cutting.max_deflection_mm = Some(0.02);
        let compiled = manifest.compile().unwrap();
        let plan = plan_job(&compiled).unwrap();
        let summary = plan.operations[0].cutting_summary.clone();
        let findings = verify_plan(&compiled, &plan).unwrap().findings;
        (summary, findings)
    };
    let (flutes, shank) = (section(14.0, 8.0), section(16.0, 6.0));
    let (right, findings) = found([flutes, shank], Some(SectionsFrom::Tip));
    // By hand, bending and shear of a stepped cantilever loaded at its tip:
    // F / (3 E) * (14^3 / I8 + (30^3 - 14^3) / I6), and F * L / (k G A).
    let force = right.peak_forces.unwrap().resultant_n;
    let inertia = |d: f64| std::f64::consts::PI * d.powi(4) / 64.0;
    let area = |d: f64| std::f64::consts::PI * d * d / 4.0;
    let bending = (2744.0 / inertia(8.0) + (27_000.0 - 2744.0) / inertia(6.0)) / 1.8e6;
    let (g, kappa) = (600_000.0 / 2.44, 6.0 * 1.22 / 8.32);
    let shear = (14.0 / area(8.0) + 16.0 / area(6.0)) / (kappa * g);
    let by_hand = force * (bending + shear);
    let deflection = right.tip_deflection_mm.unwrap();
    assert!((deflection / by_hand - 1.0).abs() < 1e-9, "{deflection}");
    assert!(!right.worse_section_order);
    assert!(findings.is_empty(), "{findings:?}");

    // Listed the other way round without a word, the worse order counts.
    for sections in [[flutes, shank], [shank, flutes]] {
        let (unsaid, _) = found(sections, None);
        assert_eq!(unsaid.tip_deflection_mm, right.tip_deflection_mm);
        assert!(unsaid.worse_section_order);
    }
    // And said wrongly, the other figure comes out: the order is what is read.
    let (wrong, _) = found([shank, flutes], Some(SectionsFrom::Tip));
    assert!(wrong.tip_deflection_mm.unwrap() < 0.7 * deflection);

    // The finding says so when the order was a guess.
    let mut manifest = sample_facing_manifest();
    manifest.tools[0].structural_sections = vec![shank, flutes];
    manifest.tools[0].structural_sections_from = None;
    manifest.operations[0].cutting.max_deflection_mm = Some(0.001);
    let compiled = manifest.compile().unwrap();
    let findings = verify_plan(&compiled, &plan_job(&compiled).unwrap())
        .unwrap()
        .findings;
    assert!(
        findings[0]
            .detail
            .contains("do not say which end they start from"),
        "{}",
        findings[0].detail
    );
}

/// A list that stops short of the holder bends far too little.
#[test]
fn compile_refuses_sections_that_do_not_reach_from_the_tip_to_the_holder() {
    let compiled = |lengths: &[f64], measured: Option<f64>| {
        let mut manifest = sample_facing_manifest();
        let tool = &mut manifest.tools[0];
        tool.structural_sections = lengths.iter().map(|l| section(*l, 8.0)).collect();
        if let Some(measured) = measured {
            tool.settings.measured_gauge_mm = Some(measured);
            tool.settings.measured_tolerance_mm = Some(3.0);
        }
        manifest.compile().map(|_| ()).map_err(|e| e.to_string())
    };
    // The sample tool stands 30 mm out of its holder.
    compiled(&[30.0], None).unwrap();
    compiled(&[12.0, 18.4], None).unwrap();
    for lengths in [&[1.0][..], &[16.0], &[30.0, 20.0]] {
        let refused = compiled(lengths, None).unwrap_err();
        assert!(
            refused.contains("stands 30 mm out of its holder"),
            "{refused}"
        );
    }
    // Measured 2 mm longer than nominal, it stands out 2 mm more.
    assert!(compiled(&[30.0], Some(52.0))
        .unwrap_err()
        .contains("32 mm out"));
    compiled(&[32.0], Some(52.0)).unwrap();
}

/// The corners of the last loop on the floor, in order, worked by hand for a
/// 10 mm cutter that may be 0.1 mm oversize, with 0.3 mm left on the walls
/// and 0.2 mm on the floor.
#[test]
fn the_last_loop_runs_the_declared_way_and_leaves_the_declared_stock() {
    let climb = MillingDirection::Climb;
    let conventional = MillingDirection::Conventional;
    let pocket = |direction| Strategy3Axis::PocketRect {
        min_xy_mm: [5.0, 3.0],
        max_xy_mm: [35.0, 27.0],
        bottom_z_mm: 10.0,
        max_stepdown_mm: 1.0,
        stepover_mm: 4.0,
        radial_stock_to_leave_mm: 0.3,
        axial_stock_to_leave_mm: 0.2,
        direction,
    };
    let contour = |direction| Strategy3Axis::ContourRect {
        boss_min_xy_mm: [15.0, 12.0],
        boss_max_xy_mm: [25.0, 18.0],
        bottom_z_mm: 10.0,
        max_stepdown_mm: 1.0,
        radial_offset_passes: 2,
        stepover_mm: 4.0,
        radial_stock_to_leave_mm: 0.3,
        axial_stock_to_leave_mm: 0.2,
        direction,
    };
    // The centre keeps 5 + 0.05 + 0.3 = 5.35 mm off every wall. M03 turns the
    // cutter clockwise seen from above. Climb milling, where the edge meets
    // the wall going against the feed, is then anticlockwise inside a pocket
    // and clockwise round a boss.
    let inside = [(29.65, 8.35), (29.65, 21.65), (10.35, 21.65), (10.35, 8.35)];
    let round = [(9.65, 6.65), (9.65, 23.35), (30.35, 23.35), (30.35, 6.65)];
    let backwards = |c: [(f64, f64); 4]| [c[0], c[3], c[2], c[1]];
    for (strategy, corners) in [
        (pocket(climb), inside),
        (pocket(conventional), backwards(inside)),
        (contour(climb), round),
        (contour(conventional), backwards(round)),
    ] {
        let mut manifest = sample_facing_manifest();
        manifest.tools[0].cutter_radial_tolerance_mm = [0.0, 0.05];
        manifest.operations[0].strategy = strategy.clone();
        let plan = plan_job(&manifest.compile().unwrap()).unwrap();
        let on_the_floor: Vec<&harness_cam::PlannedMove> = plan.operations[0]
            .moves
            .iter()
            .filter(|m| m.kind == PlannedMoveKind::FeedCut)
            .filter(|m| m.start_part_tip_mm.2 == 10.2 && m.end_part_tip_mm.2 == 10.2)
            .collect();
        // The lead-off is the last move on the floor; the four before it are
        // the loop, back to where it began.
        let at = on_the_floor.len() - 5;
        let ends: Vec<Vec3> = on_the_floor[at..at + 4]
            .iter()
            .map(|m| m.end_part_tip_mm)
            .collect();
        for (end, corner) in ends
            .iter()
            .zip([corners[1], corners[2], corners[3], corners[0]])
        {
            assert!(
                (end.0 - corner.0).abs() < 1e-9 && (end.1 - corner.1).abs() < 1e-9,
                "{strategy:?}: {ends:?}"
            );
        }
        // No move goes under the floor with its stock left on.
        assert!(plan.operations[0]
            .moves
            .iter()
            .all(|m| m.end_part_tip_mm.2 >= 10.2));
    }
}

/// Above its flutes a drill has no edges, and the chips have no way out.
#[test]
fn compile_refuses_a_hole_deeper_than_the_flutes() {
    let hole = |bottom_z_mm: f64| {
        let mut manifest = sample_facing_manifest();
        // The sample cutter cuts over 15 mm; the metal starts at Z 12.
        manifest.operations[0].strategy = Strategy3Axis::Drill {
            holes_xy_mm: vec![[20.0, 15.0]],
            bottom_z_mm,
            peck_depth_mm: Some(2.0),
            retract: DrillRetract::Rapid,
        };
        manifest.compile().map(|_| ()).map_err(|e| e.to_string())
    };
    hole(-3.0).unwrap();
    let refused = hole(-3.1).unwrap_err();
    assert!(
        refused.contains("exceeds declared tool cutting_length_mm (15 mm)"),
        "{refused}"
    );
}

/// Two heights closer than the program's last decimal are one place to the
/// machine, and a cut thinner than the engagement is rounded to is still a
/// cut: neither stops a job.
#[test]
fn distances_too_small_to_write_or_to_measure_do_not_stop_a_job() {
    let mut manifest = sample_facing_manifest();
    manifest.target.check_leftover = false;
    manifest.operations[0].heights.clearance_z_mm = 14.000_03;
    let near = execute_cam_stages(&manifest).unwrap();
    assert!(near.decode_agreement.matched);
    assert!(near.stage8.agreed_with_stage5);
    assert!(near.stage5.findings.is_empty(), "{:?}", near.stage5);

    // A pocket down to the face, then the same as little lower as the program
    // can say.
    let pocket = |axial_stock_to_leave_mm: f64| Strategy3Axis::PocketRect {
        min_xy_mm: [5.0, 5.0],
        max_xy_mm: [35.0, 25.0],
        bottom_z_mm: 9.9,
        max_stepdown_mm: 2.0,
        stepover_mm: 5.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm,
        direction: MillingDirection::Climb,
    };
    let mut again = manifest.operations[0].clone();
    again.id = "op2-again".into();
    manifest.operations[0].strategy = pocket(0.1);
    again.strategy = pocket(0.099_9);
    manifest.operations.push(again);
    let plan = plan_job(&manifest.compile().unwrap()).unwrap();
    let summary = &plan.operations[1].cutting_summary;
    let depth = summary.max_axial_engagement_mm.unwrap();
    assert!((depth - 1e-4).abs() < 1e-9, "{depth}");
    assert!(summary.cutting_power_kw.unwrap() > 0.0);
}
