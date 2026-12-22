#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use harness_cam::{
    compare_decoded_to_plan, decode_program, execute_cam_stages, plan_job, post_program,
    reverify_decoded, verify_plan, DeclaredBodyFrame, DecodeError, DrillRetract, FindingCode,
    FindingSeverity, FixtureDeclaration, JobManifest, MillingDirection, PlannedMoveKind, PostError,
    RapidMotion, RecordedScope, Strategy3Axis,
};
use harness_kinematics::{RotaryAxis, RotaryKind, Side, Travel, Vec3};

use common::{flat_endmill, sample_facing_manifest};

#[test]
fn frozen_multi_tool_job_passes_all_eight_cam_stages_and_matches_hand_calculated_volume() {
    let mut manifest = sample_facing_manifest();
    // Add a second tool (6 mm flat drill/endmill) to cut two blind bores in the faced plate.
    manifest.tools.push(flat_endmill("tool-em6-3f", 2, 6.0));
    let mut drill_op = manifest.operations[0].clone();
    drill_op.id = "op2-drill-bores".into();
    drill_op.tool_record_id = "tool-em6-3f".into();
    drill_op.cutting.spindle_rpm = 8000.0;
    drill_op.cutting.feed_mm_min = 600.0;
    drill_op.cutting.plunge_feed_mm_min = 180.0;
    drill_op.heights.top_z_mm = 10.0;
    drill_op.heights.retract_z_mm = 12.5;
    drill_op.heights.clearance_z_mm = 20.0;
    // Target inner top is 9.92, so keep blind bores above 9.92? No: lower target.inner.max.z
    // below the blind-bore floor so the bores lie inside the machined layer, while check_leftover
    // checks the faced top envelope on the plate job below. Here test facing volume + multi-tool decode!
    // First verify the pure facing job clears [10.08..12.0] completely with check_leftover = true:
    let face_artifacts = execute_cam_stages(&sample_facing_manifest()).unwrap();
    assert_eq!(
        face_artifacts.stage5.scope,
        RecordedScope::TargetRefinedGrid
    );
    assert!(
        face_artifacts.stage5.findings.is_empty(),
        "unexpected Stage 5 findings: {:?}",
        face_artifacts.stage5.findings
    );
    // Initial blank: 40 * 30 * 12 = 14,400 mm^3. Faced to Z = 10.00 mm -> 40 * 30 * 10 = 12,000 mm^3.
    let init_v = face_artifacts.stage5.initial_stock_volume;
    let final_v = face_artifacts.stage5.final_stock_volume;
    assert!((init_v.certain_mm3 - 14_400.0).abs() < 1e-3, "{init_v:?}");
    assert!(
        final_v.certain_mm3 <= 12_000.0 + 1.0 && final_v.possible_mm3 >= 12_000.0 - 1.0,
        "final volume bounds {final_v:?} should bracket 12,000 mm^3"
    );
    assert!(
        (final_v.possible_mm3 - final_v.certain_mm3) <= 200.0,
        "refined grid bounds should stay within two 0.08 mm boundary slabs (192 mm^3): {final_v:?}"
    );
    assert!(face_artifacts.decode_agreement.matched);
    assert!(face_artifacts.decode_agreement.max_tip_error_mm < 1e-4);
    assert!(face_artifacts.stage8.agreed_with_stage5);
    assert!(face_artifacts.stage8.findings.is_empty());

    // Now run the two-tool job (facing to 10.0 mm + two blind holes to 6.0 mm above a 5.8 mm protected base).
    manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 5.8)];
    manifest.target.outer = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 10.08)];
    drill_op.strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[12.0, 15.0], [28.0, 15.0]],
        bottom_z_mm: 6.0,
        peck_depth_mm: Some(2.0),
        retract: DrillRetract::Rapid,
    };
    manifest.operations.push(drill_op);

    let multi = execute_cam_stages(&manifest).unwrap();
    assert!(
        multi.stage5.findings.is_empty(),
        "unexpected multi-tool findings: {:?}",
        multi.stage5.findings
    );
    assert_eq!(multi.decoded.segments.len(), 2);
    assert_eq!(multi.decoded.segments[0].tool_number, 1);
    assert_eq!(multi.decoded.segments[1].tool_number, 2);
    assert!(multi.posted.text.contains("MANIFEST_SHA256:"));
    assert!(multi.posted.text.contains("REVISION_SHA256:"));
    assert!(multi.posted.text.contains("T1 M06"));
    assert!(multi.posted.text.contains("G43 H1"));
    assert!(multi.posted.text.contains("T2 M06"));
    assert!(multi.posted.text.contains("G43 H2"));
    assert!(!multi.posted.text.contains("-0.0000"));
    assert!(
        multi.decode_agreement.matched,
        "{:?}",
        multi.decode_agreement
    );
    assert!(multi.stage8.agreed_with_stage5, "{:?}", multi.stage8);
}

#[test]
fn indexed_five_axis_machine_and_shared_tool_multi_feed_operations_verify_and_catch_feed_tamper() {
    let mut manifest = sample_facing_manifest();
    manifest.stock.refinement = None;
    manifest.stock.divisions = [10, 8, 6];
    manifest.verification_subdivisions = 16;
    manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 7.8)];
    manifest.target.check_leftover = false;
    manifest.machine_profile.rotary = table_c_head_b_rotaries();
    manifest.machine_profile.pole_cone_deg = Some(0.5);

    // Operation 2 uses the SAME tool T1 at a much slower finishing feed (300 mm/min vs 1200 mm/min).
    let mut finish_pocket = manifest.operations[0].clone();
    finish_pocket.id = "op2-finish-pocket".into();
    finish_pocket.cutting.feed_mm_min = 300.0;
    finish_pocket.cutting.plunge_feed_mm_min = 120.0;
    finish_pocket.heights.top_z_mm = 10.0;
    finish_pocket.strategy = Strategy3Axis::PocketRect {
        min_xy_mm: [8.0, 8.0],
        max_xy_mm: [32.0, 22.0],
        bottom_z_mm: 8.5,
        max_stepdown_mm: 1.5,
        stepover_mm: 4.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction: MillingDirection::Climb,
    };
    manifest.operations.push(finish_pocket);

    let artifacts = execute_cam_stages(&manifest).unwrap();
    // Note: on a 2-rotary machine with B=0 aligned with Z pole, Stage 5 records NearOrientationPole,
    // while both Stage 5 and Stage 8 pass all kinematic/feed/collision checks cleanly.
    assert!(artifacts
        .stage5
        .findings
        .iter()
        .all(|f| f.code == FindingCode::NearOrientationPole));
    assert!(artifacts.posted.text.contains("C0.0000 B0.0000"));
    assert!(artifacts.decode_agreement.matched);
    assert!(artifacts.stage8.agreed_with_stage5);

    // Now tamper the posted G-code: raise op2's F300.0 finishing feed to F900.0!
    // Even though T1 ran at F1200.0 in op1, Stage 7 and Stage 8 must BOTH catch op2's excess feed.
    let tampered_nc = artifacts.posted.text.replace("F300.0", "F900.0");
    let tampered_decoded = decode_program(&artifacts.compiled, &tampered_nc).unwrap();
    let agreement =
        compare_decoded_to_plan(&artifacts.compiled, &artifacts.plan, &tampered_decoded).unwrap();
    assert!(!agreement.matched);
    assert!(agreement
        .mismatches
        .iter()
        .any(|m| m.contains("F300") && m.contains("F900")));

    let reverify = reverify_decoded(
        &artifacts.compiled,
        &artifacts.plan,
        &tampered_decoded,
        &artifacts.stage5,
    )
    .unwrap();
    assert!(!reverify.agreed_with_stage5);
    assert!(reverify
        .findings
        .iter()
        .any(|f| f.code == FindingCode::MachineLimit));
}

#[test]
fn planted_fixture_collision_target_gouge_and_leftover_are_each_caught() {
    // 1. Top clamp resting on top of the protected target (z = 10.0 >= 9.92) sticking into the facing sweep (z = 10..13.5)
    let mut clamp_hit = sample_facing_manifest();
    clamp_hit.fixtures.push(FixtureDeclaration {
        record_id: "top-strap-clamp".into(),
        frame: DeclaredBodyFrame::Part,
        min_mm: Vec3(15.0, 10.0, 10.0),
        max_mm: Vec3(25.0, 20.0, 13.5),
        allow_stock_contact: true,
    });
    let c_hit = clamp_hit.compile().unwrap();
    let p_hit = plan_job(&c_hit).unwrap();
    let v_hit = verify_plan(&c_hit, &p_hit).unwrap();
    assert!(!v_hit.simulation_completed);
    assert!(
        v_hit
            .findings
            .iter()
            .any(|f| f.code == FindingCode::FixtureCollision),
        "expected FixtureCollision, got {:?}",
        v_hit.findings
    );

    // 2. Facing cut programmed into protected target (bottom_z = 9.70 < 9.92)
    let mut gouge = sample_facing_manifest();
    gouge.operations[0].strategy = Strategy3Axis::Face {
        min_xy_mm: [0.0, 0.0],
        max_xy_mm: [40.0, 30.0],
        bottom_z_mm: 9.70,
        max_stepdown_mm: 1.2,
        stepover_mm: 6.0,
        overhang_mm: 6.0,
    };
    let c_gouge = gouge.compile().unwrap();
    let p_gouge = plan_job(&c_gouge).unwrap();
    let v_gouge = verify_plan(&c_gouge, &p_gouge).unwrap();
    assert!(!v_gouge.simulation_completed);
    assert!(
        v_gouge
            .findings
            .iter()
            .any(|f| f.code == FindingCode::TargetCollision
                && f.severity == FindingSeverity::Blocking)
    );

    // 3. Under-cut facing (bottom_z = 10.60 > 10.08 outer tolerance envelope) leaves material behind
    let mut leftover = sample_facing_manifest();
    leftover.operations[0].strategy = Strategy3Axis::Face {
        min_xy_mm: [0.0, 0.0],
        max_xy_mm: [40.0, 30.0],
        bottom_z_mm: 10.60,
        max_stepdown_mm: 1.0,
        stepover_mm: 6.0,
        overhang_mm: 6.0,
    };
    let c_left = leftover.compile().unwrap();
    let p_left = plan_job(&c_left).unwrap();
    let v_left = verify_plan(&c_left, &p_left).unwrap();
    assert!(v_left.simulation_completed);
    assert!(v_left
        .findings
        .iter()
        .any(|f| f.code == FindingCode::TargetLeftover && f.severity == FindingSeverity::Blocking));
}

#[test]
fn independent_decoder_rejects_unsafe_modal_states_and_catches_coordinate_tampering() {
    let manifest = sample_facing_manifest();
    let compiled = manifest.compile().unwrap();
    let plan = plan_job(&compiled).unwrap();
    let stage5 = verify_plan(&compiled, &plan).unwrap();
    let posted = post_program(&compiled, &plan).unwrap();

    // 1. G01 cut while spindle is stopped (M05 for M03 at the tool change,
    // where the spindle is still retracted, so M05 itself is allowed)
    let stopped_spindle = posted.text.replacen("M03", "M05", 1);
    assert!(matches!(
        decode_program(&compiled, &stopped_spindle),
        Err(DecodeError::ModalState { reason, .. }) if reason.contains("spindle stopped")
    ));

    // 2. Wrong tool length offset H2 when T1 is active
    let wrong_h = posted.text.replace("G43 H1", "G43 H2");
    assert!(matches!(
        decode_program(&compiled, &wrong_h),
        Err(DecodeError::ModalState { reason, .. }) if reason.contains("needs tool length offset H1 (G43 H), and the one in force is H2")
    ));

    // 3. Conflicting motion codes G00 G01 on one block
    let modal_conflict = posted.text.replacen("G01 ", "G00 G01 ", 1);
    assert!(matches!(
        decode_program(&compiled, &modal_conflict),
        Err(DecodeError::ModalConflict { .. })
    ));

    // 4. Unsupported canned cycle G81 or inch mode G20
    let canned = posted.text.replacen("G01 ", "G81 ", 1);
    assert!(matches!(
        decode_program(&compiled, &canned),
        Err(DecodeError::UnsupportedCode { code, .. }) if code == "G81"
    ));
    let inches = posted.text.replace("G21", "G20");
    assert!(matches!(
        decode_program(&compiled, &inches),
        Err(DecodeError::UnsupportedCode { code, .. }) if code == "G20"
    ));

    // A position or feed with no decimal point is in the smallest unit on
    // many controls.
    for (from, to) in [
        ("X46.0000", "X46"),
        ("Y30.0000", "Y30"),
        ("Z35.0000", "Z35"),
        ("F1200.0", "F1200"),
    ] {
        let pointless = posted.text.replacen(from, to, 1);
        assert_ne!(pointless, posted.text);
        match decode_program(&compiled, &pointless) {
            Err(DecodeError::Syntax { reason, .. }) => assert!(
                reason.starts_with(&format!("{to} has no decimal point")),
                "{reason}"
            ),
            other => panic!("{to}: {:?}", other.map(|d| d.total_moves)),
        }
    }

    // 5. Nested comment and missing M30
    let nested_comment = format!("(outer (inner))\n{}", posted.text);
    assert!(matches!(
        decode_program(&compiled, &nested_comment),
        Err(DecodeError::Syntax { .. })
    ));
    // CRLF line ends decode as LF ones do, but a bare CR is refused, also
    // when it is the last byte of the file.
    let crlf = posted.text.replace('\n', "\r\n");
    assert_eq!(
        decode_program(&compiled, &crlf).unwrap().segments,
        decode_program(&compiled, &posted.text).unwrap().segments
    );
    for bare in [
        format!("{}\r", posted.text),
        format!("{}\r", posted.text.trim_end_matches('\n')),
        format!("{}\r", crlf.trim_end_matches("\r\n")),
    ] {
        assert!(
            matches!(
                decode_program(&compiled, &bare),
                Err(DecodeError::Syntax { .. })
            ),
            "{:?}",
            bare.get(bare.len().saturating_sub(8)..)
        );
    }
    let no_end = posted.text.replace("M30", "(removed end)");
    assert!(matches!(
        decode_program(&compiled, &no_end),
        Err(DecodeError::MissingProgramEnd)
    ));

    // 6. Tampered Z depth in posted G-code (Z10.0000 -> Z9.5000 gouging protected target):
    // Decodes syntactically, FAILS Stage 7 plan comparison, AND FAILS Stage 8 stock re-verification!
    let gouged_nc = posted.text.replace("Z10.0000", "Z9.5000");
    let decoded_gouge = decode_program(&compiled, &gouged_nc).unwrap();
    let cmp = compare_decoded_to_plan(&compiled, &plan, &decoded_gouge).unwrap();
    assert!(!cmp.matched);
    let rev = reverify_decoded(&compiled, &plan, &decoded_gouge, &stage5).unwrap();
    assert!(!rev.agreed_with_stage5);
    assert!(rev
        .findings
        .iter()
        .any(|f| f.code == FindingCode::TargetCollision));
}

#[test]
fn round_bar_stock_contour_boss_and_incremental_g91_concatenated_gcode_decode_and_verify() {
    let mut manifest = sample_facing_manifest();
    manifest.fixtures.clear();
    manifest.stock.refinement = None;
    manifest.stock.divisions = [18, 18, 6];
    manifest.verification_subdivisions = 24;
    let bar_ext = harness_kinematics::stock::CylinderExtent {
        min_axial_mm: 0.0,
        max_axial_mm: 12.0,
        radius_mm: 18.0,
    };
    manifest.stock.shape = harness_cam::StockBlankShape::RoundBar {
        origin_mm: Vec3(20.0, 20.0, 0.0),
        axis: Vec3(0.0, 0.0, 1.0),
        inner: bar_ext,
        outer: bar_ext,
    };
    manifest.target.inner = [Vec3(14.0, 14.0, 0.0), Vec3(26.0, 26.0, 6.0)];
    manifest.target.outer = [Vec3(14.0, 14.0, 0.0), Vec3(26.0, 26.0, 10.5)];
    manifest.target.check_leftover = false;
    manifest.operations[0].strategy = Strategy3Axis::ContourRect {
        boss_min_xy_mm: [15.0, 15.0],
        boss_max_xy_mm: [25.0, 25.0],
        bottom_z_mm: 9.0,
        max_stepdown_mm: 1.5,
        radial_offset_passes: 2,
        stepover_mm: 3.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction: MillingDirection::Conventional,
    };

    let artifacts = execute_cam_stages(&manifest).unwrap();
    assert!(
        artifacts.stage5.findings.is_empty(),
        "{:?}",
        artifacts.stage5.findings
    );
    assert!(
        artifacts.stage5.final_stock_volume.certain_mm3
            < artifacts.stage5.initial_stock_volume.certain_mm3
    );
    assert!(artifacts.decode_agreement.matched);
    assert!(artifacts.stage8.agreed_with_stage5);

    // Also verify the independent decoder handles concatenated words, block numbers N,
    // separate-line T/M06, and G91 incremental coordinates accurately.
    let hand_iso = "\
%\n\
N10 G90G21G17G94G40G80\n\
N20 G54\n\
N25 G53G49G00Z118.0000\n\
N30 T1\n\
N40 M06\n\
N50 G90G21G17G94G40G80\n\
N55 G54\n\
N60 S10000M03\n\
N62 G53G49G00Z118.0000\n\
N64 G00X0.0000Y0.0000\n\
N70 G43H1G00Z35.0000\n\
N80 G91G00Z-15.0000\n\
N90 G01X10.0000Y5.0000F600.0\n\
N100 G90G00X0.0000Y0.0000Z35.0000\n\
N105 G53G49G00Z118.0000\n\
N110 M05\n\
N130 M30\n\
%\n";
    let decoded = decode_program(&artifacts.compiled, hand_iso).unwrap();
    // The approach after the tool change is read but is not one of the moves:
    // the segment starts at home, where the descent ends.
    assert_eq!(decoded.total_moves, 4);
    assert_eq!(decoded.segments[0].home_joints.linear_mm[2], -5.0);
    assert_eq!(
        decoded.segments[0].moves[0].end_part_tip_mm,
        Vec3(0.0, 0.0, 20.0)
    );
    assert_eq!(
        decoded.segments[0].moves[1].end_part_tip_mm,
        Vec3(10.0, 5.0, 20.0)
    );
    assert_eq!(
        decoded.segments[0].moves[2].end_part_tip_mm,
        Vec3(0.0, 0.0, 35.0)
    );
    // The retract: machine Z 118 puts the tip of a 50 mm tool under a gauge
    // line at machine Z 90 at part Z 90 - 50 + 118 = 158.
    let retract = &decoded.segments[0].moves[3];
    assert!(retract.machine_retract && retract.is_rapid);
    assert_eq!(retract.end_part_tip_mm, Vec3(0.0, 0.0, 158.0));
    assert_eq!(retract.end_joints.linear_mm[2], 118.0);
}

#[test]
fn round_bar_tolerance_floor_uses_oriented_axis_envelope() {
    use harness_cam::{
        compute_tolerance_floor, StockBlankShape, StockDeclaration, TargetDeclaration,
    };
    use harness_kinematics::stock::CylinderExtent;

    let mut manifest = sample_facing_manifest();
    manifest.stock = StockDeclaration {
        record_id: "bar-x".into(),
        shape: StockBlankShape::RoundBar {
            origin_mm: Vec3(0.0, 0.0, 0.0),
            axis: Vec3(1.0, 0.0, 0.0),
            inner: CylinderExtent {
                min_axial_mm: 0.0,
                max_axial_mm: 200.0,
                radius_mm: 9.5,
            },
            outer: CylinderExtent {
                min_axial_mm: 0.0,
                max_axial_mm: 200.0,
                radius_mm: 10.0,
            },
        },
        divisions: [10, 10, 100],
        refinement: None,
    };
    manifest.target = TargetDeclaration {
        inner: [Vec3(5.0, -5.0, -5.0), Vec3(195.0, 5.0, 5.0)],
        outer: [Vec3(1.0, -9.0, -9.0), Vec3(199.0, 9.0, 9.0)],
        check_leftover: false,
    };
    let compiled = manifest.compile().unwrap();
    let floor = compute_tolerance_floor(&compiled);
    // True X-axis cell edge is 200 / 10 = 20.0 mm (not 2.0 mm from hardcoded Z-axis).
    assert!(
        (floor.max_stock_cell_edge_mm - 20.0).abs() < 1e-6,
        "expected ~20.0 mm max cell edge for X-aligned bar, got {}",
        floor.max_stock_cell_edge_mm
    );
}

/// A table C about Z and a head B about Y: an indexed five-axis machine.
fn table_c_head_b_rotaries() -> Vec<RotaryAxis> {
    vec![
        RotaryAxis {
            name: "C".into(),
            side: Side::Table,
            direction: Vec3(0.0, 0.0, 1.0),
            pivot_mm: Vec3(0.0, 0.0, 0.0),
            kind: RotaryKind::Bounded,
            travel_deg: Travel {
                min: -180.0,
                max: 180.0,
                margin: 2.0,
            },
            max_rate: Some(1800.0),
            max_accel: Some(200.0),
            load: None,
        },
        RotaryAxis {
            name: "B".into(),
            side: Side::Head,
            direction: Vec3(0.0, 1.0, 0.0),
            pivot_mm: Vec3(0.0, 0.0, 90.0),
            kind: RotaryKind::Bounded,
            travel_deg: Travel {
                min: -90.0,
                max: 90.0,
                margin: 2.0,
            },
            max_rate: Some(1800.0),
            max_accel: Some(200.0),
            load: None,
        },
    ]
}

#[test]
fn a_rotary_away_from_zero_is_refused_by_the_post_and_by_the_independent_reader() {
    // The same job on two indexed five-axis machines. On the first the
    // spindle points along machine Z at home, so the tool reaches part +Z
    // with every rotary at 0. On the second it points along machine X at
    // home, so the head must turn B to -90 to reach part +Z.
    let mut level = sample_facing_manifest();
    level.stock.refinement = None;
    level.stock.divisions = [10, 8, 6];
    level.verification_subdivisions = 16;
    level.target.check_leftover = false;
    level.machine_profile.rotary = table_c_head_b_rotaries();
    level.machine_profile.pole_cone_deg = Some(0.5);
    let mut tilted = level.clone();
    tilted.machine_profile.tool_axis = Vec3(1.0, 0.0, 0.0);
    tilted.machine_profile.rotary[1].travel_deg = Travel {
        min: -120.0,
        max: 120.0,
        margin: 2.0,
    };

    // The post refuses a plan whose rotaries are away from 0: a controller
    // with no rotation or tool-centre-point mode reads X, Y and Z as a shift.
    let tilted_compiled = tilted.compile().unwrap();
    let tilted_plan = plan_job(&tilted_compiled).unwrap();
    let home = &tilted_plan.operations[0].home_joints.rotary_deg;
    assert!(home.iter().any(|angle| angle.abs() > 1.0), "{home:?}");
    let refused = post_program(&tilted_compiled, &tilted_plan).unwrap_err();
    assert!(
        matches!(&refused, PostError::RotaryAwayFromZero { axis: 'B', .. }),
        "{refused}"
    );
    assert!(refused.to_string().contains("every rotary must stay at 0"));

    // The reader refuses on its own. Take the level program, which posts and
    // reads cleanly, and write the tilted pose's rotary angles into every
    // line: read against the tilted job, each X, Y and Z solves to those same
    // angles, so only the rule that rotaries stay at 0 can refuse it.
    let artifacts = execute_cam_stages(&level).unwrap();
    assert!(artifacts.decode_agreement.matched);
    let level_words = "C0.0000 B0.0000";
    assert!(artifacts.posted.text.contains(level_words));
    let tilted_words = format!("C{:.4} B{:.4}", home[0], home[1]);
    let retargeted = artifacts.posted.text.replace(level_words, &tilted_words);
    match decode_program(&tilted_compiled, &retargeted) {
        Err(DecodeError::TurnedFrame { line, reason }) => {
            assert!(line > 1, "{line}");
            assert!(reason.contains("rotary B"), "{reason}");
        }
        other => panic!("expected a turned-frame refusal, got {other:?}"),
    }
}

/// The sample face job, then two bores with a second tool.
fn two_tool_manifest() -> harness_cam::JobManifest {
    let mut manifest = sample_facing_manifest();
    manifest.tools.push(flat_endmill("tool-em6-3f", 2, 6.0));
    manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 5.8)];
    let mut drill = manifest.operations[0].clone();
    drill.id = "op2-drill-bores".into();
    drill.tool_record_id = "tool-em6-3f".into();
    drill.cutting.spindle_rpm = 8000.0;
    drill.cutting.feed_mm_min = 600.0;
    drill.cutting.plunge_feed_mm_min = 180.0;
    drill.heights.top_z_mm = 10.0;
    drill.heights.retract_z_mm = 12.5;
    drill.strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[12.0, 15.0], [28.0, 15.0]],
        bottom_z_mm: 6.0,
        peck_depth_mm: Some(2.0),
        retract: DrillRetract::Rapid,
    };
    manifest.operations.push(drill);
    manifest
}

/// The program's lines that are not comments, trimmed.
fn blocks(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('('))
        .collect()
}

#[test]
fn the_spindle_retracts_to_the_safe_machine_z_before_every_stop_change_and_end() {
    let artifacts = execute_cam_stages(&two_tool_manifest()).unwrap();
    assert!(
        artifacts.decode_agreement.matched,
        "{:?}",
        artifacts.decode_agreement
    );
    assert!(
        artifacts.stage8.agreed_with_stage5,
        "{:?}",
        artifacts.stage8
    );
    let lines = blocks(&artifacts.posted.text);
    let retract = "G53 G49 G00 Z118.0000";

    // At the start, before the first tool change, from wherever the spindle is.
    let first_change = lines.iter().position(|l| *l == "T1 M06").unwrap();
    assert_eq!(lines[first_change - 1], retract);
    // After each tool change, the approach: to the safe machine Z from
    // wherever the change left the spindle, across over home, then down.
    for (change, tool) in [("T1 M06", "H1"), ("T2 M06", "H2")] {
        let at = lines.iter().position(|l| *l == change).unwrap();
        assert_eq!(lines[at + 1..at + 3], ["G90 G21 G17 G94 G40 G80", "G54"]);
        assert!(lines[at + 3].ends_with(" M03"), "{}", lines[at + 3]);
        assert_eq!(
            lines[at + 4..at + 7],
            [
                retract,
                "G00 X0.0000 Y0.0000",
                &format!("G43 {tool} G00 Z35.0000")
            ]
        );
    }
    // Before the change to tool 2: retract, stop, change.
    let second_change = lines.iter().position(|l| *l == "T2 M06").unwrap();
    assert_eq!(lines[second_change - 2..second_change], [retract, "M05"]);
    // Before the end, the same.
    let end = lines.iter().position(|l| *l == "M30").unwrap();
    assert_eq!(lines[end - 2..end], [retract, "M05"]);
    assert_eq!(lines.iter().filter(|l| **l == retract).count(), 5);

    // The plan holds the two retracts with a known start, each the last move
    // of the last operation of its tool: machine Z alone goes from home to 118.
    for op in &artifacts.plan.operations {
        let last = op.moves.last().unwrap();
        assert!(last.machine_retract, "{}", op.operation_id);
        assert_eq!(last.end_joints.linear_mm[2], 118.0);
        assert_eq!(last.end_joints.linear_mm[0], last.start_joints.linear_mm[0]);
        assert_eq!(last.end_joints.linear_mm[1], last.start_joints.linear_mm[1]);
        assert!(last.end_joints.linear_mm[2] > last.start_joints.linear_mm[2]);
        assert_eq!(
            op.moves.iter().filter(|m| m.machine_retract).count(),
            1,
            "{}",
            op.operation_id
        );
    }
    // The reader reads them back as retracts, at the same places.
    let decoded: Vec<_> = artifacts
        .decoded
        .segments
        .iter()
        .map(|s| s.moves.last().unwrap().machine_retract)
        .collect();
    assert_eq!(decoded, [true, true]);
}

#[test]
fn the_reader_refuses_a_stop_change_or_end_without_the_retract_and_any_other_machine_move() {
    let manifest = two_tool_manifest();
    let artifacts = execute_cam_stages(&manifest).unwrap();
    let text = &artifacts.posted.text;
    let compiled = &artifacts.compiled;
    let lines: Vec<&str> = text.lines().collect();
    let retract = "G53 G49 G00 Z118.0000";
    let positions: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| **l == retract)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(positions.len(), 5);

    // Each retract taken out on its own: the next word is refused. The two
    // after a tool change start its approach, so the move after is refused.
    for (at, word) in positions
        .iter()
        .zip(["M06", "approach", "M05", "approach", "M05"])
    {
        let mut cut = lines.clone();
        cut.remove(*at);
        let tampered = cut.join("\n") + "\n";
        match (word, decode_program(compiled, &tampered)) {
            ("approach", Err(DecodeError::Approach { reason, .. })) => {
                assert!(
                    reason.contains("first move must be G53 G00 Z118"),
                    "{reason}"
                );
            }
            (_, Err(DecodeError::MissingRetract { word: found, .. })) => assert_eq!(found, word),
            (_, other) => panic!("expected a missing retract before {word}, got {other:?}"),
        }
    }
    // A machine move to anywhere but the declared height, or with any other
    // axis, is not read.
    for (from, to, says) in [
        (
            retract,
            "G53 G00 Z100.0000",
            "not the declared safe machine Z",
        ),
        (
            retract,
            "G53 G00 X0.0000 Z118.0000",
            "with a Z word and at most G49",
        ),
        (retract, "G53 G01 Z118.0000 F500.0", "only with G00"),
    ] {
        match decode_program(compiled, &text.replacen(from, to, 1)) {
            Err(DecodeError::Retract { reason, .. }) => assert!(reason.contains(says), "{reason}"),
            other => panic!("expected {to:?} refused, got {other:?}"),
        }
    }
}

#[test]
fn stock_and_collision_checks_follow_the_column_over_home_up_to_the_safe_machine_z() {
    // A bar across the machine above the work, part Z 130 to 140 over home:
    // clear of the tool at home (its nose reaches part Z 105) and of every
    // cut, but in the way of the column from home up to machine Z 118 (tip
    // at part Z 158). The plan returns to home before the retract, so the
    // retract runs up that column, and the approach after the tool change
    // runs down it first: the descent is caught before the first move.
    let mut manifest = sample_facing_manifest();
    manifest.fixtures.push(FixtureDeclaration {
        record_id: "overhead-bar".into(),
        frame: DeclaredBodyFrame::Part,
        min_mm: Vec3(-30.0, -30.0, 130.0),
        max_mm: Vec3(30.0, 30.0, 140.0),
        allow_stock_contact: false,
    });
    let artifacts = execute_cam_stages(&manifest).unwrap();
    let op = &artifacts.plan.operations[0];
    let retract = op.moves.last().unwrap();
    assert!(retract.machine_retract);
    let home = manifest.home_position_part_mm;
    assert_eq!(
        (retract.start_part_tip_mm.0, retract.start_part_tip_mm.1),
        (home.0, home.1)
    );
    for (stage, findings) in [
        ("stage 5", &artifacts.stage5.findings),
        ("stage 8", &artifacts.stage8.findings),
    ] {
        assert!(
            findings
                .iter()
                .any(|f| f.code == FindingCode::FixtureCollision
                    && f.move_index.is_none()
                    && f.detail.starts_with("descent from the safe machine Z")),
            "{stage}: {findings:?}"
        );
    }
    assert!(
        artifacts.stage8.agreed_with_stage5,
        "{:?}",
        artifacts.stage8
    );
}

/// A part-frame cube, half `half` mm wide, centred on `centre`.
fn cube(id: &str, centre: Vec3, half: f64) -> FixtureDeclaration {
    FixtureDeclaration {
        record_id: id.into(),
        frame: DeclaredBodyFrame::Part,
        min_mm: Vec3(centre.0 - half, centre.1 - half, centre.2 - half),
        max_mm: Vec3(centre.0 + half, centre.1 + half, centre.2 + half),
        allow_stock_contact: false,
    }
}

fn stage5(manifest: &JobManifest) -> Vec<harness_cam::CamFinding> {
    let compiled = manifest.compile().unwrap();
    let plan = plan_job(&compiled).unwrap();
    verify_plan(&compiled, &plan).unwrap().findings
}

#[test]
fn a_rapid_is_checked_over_the_box_between_its_ends_unless_the_dialect_interpolates_rapids() {
    // Home off to one side, so the rapids to and from it move X and Y
    // together over open table.
    let mut manifest = sample_facing_manifest();
    manifest.home_position_part_mm = Vec3(-60.0, -60.0, 35.0);
    assert_eq!(manifest.dialect.rapid_motion, RapidMotion::Independent);
    let plan = plan_job(&manifest.compile().unwrap()).unwrap();
    // A small block at a corner of the box of a rapid that moves X and Y
    // together, a little above the tip: off the straight line, so a
    // controller that interpolates rapids misses it, but on the path of one
    // that moves X first. The first corner no straight move touches is used.
    let mut chosen = None;
    'search: for op in &plan.operations {
        for mv in &op.moves {
            let (a, b) = (mv.start_part_tip_mm, mv.end_part_tip_mm);
            if mv.kind != PlannedMoveKind::RapidTraverse
                || (a.0 - b.0).abs() < 10.0
                || (a.1 - b.1).abs() < 10.0
                || a.2 != b.2
            {
                continue;
            }
            for corner in [Vec3(b.0, a.1, a.2 + 0.5), Vec3(a.0, b.1, a.2 + 0.5)] {
                let mut interpolated = manifest.clone();
                interpolated.dialect.rapid_motion = RapidMotion::Interpolated;
                interpolated
                    .fixtures
                    .push(cube("corner-block", corner, 0.5));
                if stage5(&interpolated).is_empty() {
                    chosen = Some((interpolated, mv.index));
                    break 'search;
                }
            }
        }
    }
    let (interpolated, index) = chosen.expect("a rapid in X and Y with a clear corner");
    let artifacts = execute_cam_stages(&interpolated).unwrap();
    assert!(artifacts.stage5.findings.is_empty());
    assert!(artifacts.stage8.findings.is_empty());

    // The same job on a controller that moves each axis at its own rate.
    let mut independent = interpolated.clone();
    independent.dialect.rapid_motion = RapidMotion::Independent;
    let artifacts = execute_cam_stages(&independent).unwrap();
    for (stage, findings) in [
        ("stage 5", &artifacts.stage5.findings),
        ("stage 8", &artifacts.stage8.findings),
    ] {
        assert!(
            findings
                .iter()
                .any(|f| f.code == FindingCode::FixtureCollision
                    && f.severity == FindingSeverity::Uncertain
                    && f.move_index == Some(index)),
            "{stage}: {findings:?}"
        );
    }
    assert!(artifacts.stage8.agreed_with_stage5);
    // Left out, the declaration reads as independent, and the digest is the
    // same as when it says so.
    let mut json = serde_json::to_value(&independent).unwrap();
    assert!(json["dialect"].get("rapid_motion").is_none());
    json["dialect"]["rapid_motion"] = serde_json::json!("independent");
    let restated: JobManifest = serde_json::from_value(json).unwrap();
    assert_eq!(
        restated.compile().unwrap().digest(),
        independent.compile().unwrap().digest()
    );
}

#[test]
fn the_approach_after_a_tool_change_is_checked_from_anywhere_at_or_above_the_safe_machine_z() {
    // A tower far from the work, rising above the tip at the safe machine Z
    // (part Z 158): no planned move comes near it, but after a tool change
    // the spindle may stand over it before it goes across to home.
    let mut manifest = sample_facing_manifest();
    assert!(execute_cam_stages(&manifest)
        .unwrap()
        .stage5
        .findings
        .is_empty());
    manifest.fixtures.push(FixtureDeclaration {
        record_id: "tower".into(),
        frame: DeclaredBodyFrame::Part,
        min_mm: Vec3(100.0, -10.0, 0.0),
        max_mm: Vec3(110.0, 10.0, 200.0),
        allow_stock_contact: false,
    });
    let artifacts = execute_cam_stages(&manifest).unwrap();
    for (stage, findings) in [
        ("stage 5", &artifacts.stage5.findings),
        ("stage 8", &artifacts.stage8.findings),
    ] {
        assert!(!findings.is_empty(), "{stage}");
        assert!(
            findings
                .iter()
                .all(|f| f.code == FindingCode::FixtureCollision
                    && f.move_index.is_none()
                    && f.operation_id
                        .as_deref()
                        .is_some_and(|op| op.ends_with("op1-face-top"))
                    && f.detail.starts_with(
                        "approach from the tool change, anywhere at or above the safe machine Z"
                    )),
            "{stage}: {findings:?}"
        );
    }
    assert!(artifacts.stage8.agreed_with_stage5);

    // Lower than the tip at the safe machine Z, the tower is clear.
    manifest.fixtures.last_mut().unwrap().max_mm.2 = 150.0;
    assert!(execute_cam_stages(&manifest)
        .unwrap()
        .stage5
        .findings
        .is_empty());
}

#[test]
fn the_reader_refuses_a_tool_change_approach_that_is_not_up_across_and_down() {
    let artifacts = execute_cam_stages(&sample_facing_manifest()).unwrap();
    let text = &artifacts.posted.text;
    let compiled = &artifacts.compiled;
    let approach = "G53 G49 G00 Z118.0000\nG00 X0.0000 Y0.0000\nG43 H1 G00 Z35.0000\n";
    assert!(text.contains(approach), "{text}");
    for (to, says) in [
        (
            "G43 H1 G00 X0.0000 Y0.0000 Z35.0000\n",
            "the first move must be G53 G00 Z118",
        ),
        (
            "G53 G49 G00 Z118.0000\nG43 H1 G00 X0.0000 Y0.0000 Z35.0000\n",
            "X and Y and no Z",
        ),
        (
            "G53 G49 G00 Z118.0000\nG43 H1 G00 Z35.0000\n",
            "X and Y and no Z",
        ),
        (
            "G53 G49 G00 Z118.0000\nG00 X0.0000 Y0.0000\nG43 H1 G00 X1.0000 Z35.0000\n",
            "straight down with G00 Z and no other axis",
        ),
        (
            "G53 G49 G00 Z118.0000\nG00 X0.0000 Y0.0000\n",
            "straight down with G00 Z and no other axis",
        ),
        (
            "G53 G49 G00 Z118.0000\nG01 X0.0000 Y0.0000 F600.0\nG43 H1 G00 Z35.0000\n",
            "absolute G90 G00",
        ),
    ] {
        match decode_program(compiled, &text.replacen(approach, to, 1)) {
            Err(DecodeError::Approach { reason, .. }) => {
                assert!(reason.contains(says), "{to:?}: {reason}");
            }
            other => panic!("expected {to:?} refused, got {other:?}"),
        }
    }
}

/// The reader is separate code from the planner: it solves no pose with the
/// planner's solver and times no move with the planner's timing, so a fault
/// in either shows as a disagreement instead of being read back the same.
#[test]
fn the_reader_shares_no_pose_solver_or_move_timing_with_the_planner() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/decode.rs");
    let source = std::fs::read_to_string(path).unwrap();
    for shared in [
        "crate::motion",
        "crate::post::",
        "use crate::post",
        "solve_part_pose",
        "compute_move_duration_s",
        "joints_differ",
        ".machine()",
        ".forward(",
        ".inverse(",
    ] {
        assert!(!source.contains(shared), "the reader uses {shared}");
    }
}

/// The reader's own axis model, checked against numbers worked by hand on a
/// work offset shifted to (5, -3, 2). X and Y move the table toward -X and
/// -Y, so they move the tool toward +X and +Y; Z moves the head up. The tip
/// of the 50 mm tool under a gauge line at machine Z 90 is then at part
/// (X + 5, Y - 3, Z + 2 - 90 + 50) negated per axis: joints = (x + 5, y - 3,
/// z - 38).
#[test]
fn the_reader_turns_words_into_axis_positions_and_times_with_its_own_maths() {
    let mut manifest = sample_facing_manifest();
    manifest.work_offset.origin_mm = Vec3(5.0, -3.0, 2.0);
    let compiled = manifest.compile().unwrap();
    let program = |feed_line: &str| {
        format!(
            "%\nG90G21G17G94G40G80\nG54\nG53G49G00Z118.0000\nT1\nM06\nG90G21G17G94G40G80\nG54\n\
             S10000M03\nG53G49G00Z118.0000\nG00X0.0000Y0.0000\nG43H1G00Z35.0000\n{feed_line}\n\
             G00Z45.0000\nG53G49G00Z118.0000\nM05\nM30\n%\n"
        )
    };
    let decoded = decode_program(&compiled, &program("G01X10.0000F600.0")).unwrap();
    let segment = &decoded.segments[0];
    let close = |a: f64, b: f64| (a - b).abs() <= 1e-9 * b.abs().max(1.0);
    let joints = |pose: &harness_kinematics::JointPose| pose.linear_mm;
    assert_eq!(joints(&segment.home_joints), [5.0, -3.0, -3.0]);
    let [feed, up, retract] = segment.moves.as_slice() else {
        panic!("{:?}", segment.moves);
    };
    assert_eq!(joints(&feed.end_joints), [15.0, -3.0, -3.0]);
    assert_eq!(joints(&up.end_joints), [15.0, -3.0, 7.0]);
    assert_eq!(joints(&retract.end_joints), [15.0, -3.0, 118.0]);
    assert_eq!(retract.end_part_tip_mm, Vec3(10.0, 0.0, 156.0));

    // Rest to rest, every axis at a share of its rate and acceleration.
    // Each time carries a guard of 1e-8.
    let rest_to_rest = |speed_per_s: f64, accel_per_s2: f64| {
        if speed_per_s * speed_per_s >= accel_per_s2 {
            2.0 / accel_per_s2.sqrt()
        } else {
            1.0 / speed_per_s + speed_per_s / accel_per_s2
        }
    };
    // 10 mm of X at F600 (10 mm/s): the feed, not the 100 mm/s X rate,
    // bounds the speed; X accelerates at 500 mm/s^2.
    let feed_s = rest_to_rest(10.0 / 10.0, 500.0 / 10.0) * (1.0 + 1e-8);
    assert!(
        close(feed.duration_s, feed_s),
        "{} {feed_s}",
        feed.duration_s
    );
    assert!(close(feed_s, 1.02 * (1.0 + 1e-8)));
    // 10 mm of Z at 4000 mm/min and 400 mm/s^2: too short to reach speed.
    let up_s = rest_to_rest(4000.0 / 60.0 / 10.0, 400.0 / 10.0) * (1.0 + 1e-8);
    assert!(close(up.duration_s, up_s), "{} {up_s}", up.duration_s);
    assert!(close(up_s, 2.0 / 40.0_f64.sqrt() * (1.0 + 1e-8)));
    // 111 mm of Z up to the safe machine Z.
    let retract_s = rest_to_rest(4000.0 / 60.0 / 111.0, 400.0 / 111.0) * (1.0 + 1e-8);
    assert!(close(retract.duration_s, retract_s));

    // A word that needs an axis past its travel inside the margin (X at
    // 145 + 5 = 150 against 148) is refused by the reader itself.
    match decode_program(&compiled, &program("G01X145.0000F600.0")) {
        Err(DecodeError::Axes { reason, .. }) => {
            assert!(reason.contains("axis X at 150"), "{reason}");
            assert!(
                reason.contains("outside its travel -148 to 148"),
                "{reason}"
            );
        }
        other => panic!("expected an axis refusal, got {other:?}"),
    }
}

/// Stage 7 compares each word that matters. One is changed at a time in a
/// program that still reads, and the mismatch names what differs.
#[test]
fn the_comparison_catches_a_wrong_tool_speed_mode_and_feed_one_by_one() {
    let mut manifest = two_tool_manifest();
    // Station 3 holds a twin of tool 2, so only its number tells them apart.
    let mut twin = manifest.tools[1].clone();
    twin.record_id = "tool-em6-twin".into();
    twin.tool_number = 3;
    manifest.tools.push(twin);
    let compiled = manifest.compile().unwrap();
    let plan = plan_job(&compiled).unwrap();
    let text = post_program(&compiled, &plan).unwrap().text;
    let compare = |text: &str| {
        let decoded = decode_program(&compiled, text).unwrap();
        compare_decoded_to_plan(&compiled, &plan, &decoded).unwrap()
    };
    let agreed = compare(&text);
    assert!(agreed.matched && agreed.mismatches.is_empty());
    let across = "G01 X46.0000 Y0.0000 Z11.0000 F1200.0";
    for (from, to, says) in [
        ("T2 M06", "T3 M06", "planned T2 vs decoded T3"),
        ("S8000 M03", "S7999 M03", "planned S8000 vs decoded S7999"),
        (
            across,
            "G00 X46.0000 Y0.0000 Z11.0000",
            "planned FeedCut vs decoded rapid=true",
        ),
        (
            "G00 X-6.0000 Y0.0000 Z14.0000",
            "G01 X-6.0000 Y0.0000 Z14.0000 F300.0",
            "planned RapidTraverse vs decoded rapid=false",
        ),
        (
            across,
            "G01 X46.0000 Y0.0000 Z11.0000 F1200.1",
            "planned F1200 vs decoded F1200.1",
        ),
        (
            across,
            "G01 X46.0002 Y0.0000 Z11.0000 F1200.0",
            "tip error 0.000200 mm",
        ),
    ] {
        assert!(text.contains(from), "{from}");
        let mut changed = text.replacen(from, to, 1);
        if to.starts_with("T3") {
            changed = changed.replace("G43 H2", "G43 H3");
        }
        let report = compare(&changed);
        assert!(!report.matched, "{to}");
        let first = &report.mismatches[0];
        assert!(first.contains(says), "{to}: {first}");
    }
    // A cut left out is a different count.
    let short = compare(&text.replacen(&format!("{across}\n"), "", 1));
    assert!(short.mismatches[0].contains("move count mismatch"));
}

/// A program for another work coordinate would cut on another vise.
#[test]
fn the_reader_refuses_a_work_coordinate_the_job_does_not_name() {
    let mut manifest = sample_facing_manifest();
    manifest.dialect.work_coordinate_code = "G56".into();
    let compiled = manifest.compile().unwrap();
    let text = post_program(&compiled, &plan_job(&compiled).unwrap())
        .unwrap()
        .text;
    assert_eq!(text.matches("\nG56\n").count(), 2, "{text}");
    decode_program(&compiled, &text).unwrap();
    let (before, after) = text.split_once("T1 M06").unwrap();
    let changed = format!("{before}T1 M06{}", after.replacen("G56", "G54", 1));
    let refused = decode_program(&compiled, &changed).unwrap_err().to_string();
    assert!(
        refused.contains("active work coordinate Some(\"G54\") does not match manifest \"G56\""),
        "{refused}"
    );
}

/// The second verification compares what is left of the stock, not only the
/// findings: a face cut 0.05 mm high is inside every tolerance and touches
/// nothing, and leaves 40 x 30 x 0.05 = 60 mm3 more.
#[test]
fn the_second_verification_disagrees_when_only_the_stock_left_differs() {
    let artifacts = execute_cam_stages(&sample_facing_manifest()).unwrap();
    let high = artifacts.posted.text.replace("Z10.0000", "Z10.0500");
    let decoded = decode_program(&artifacts.compiled, &high).unwrap();
    let report = reverify_decoded(
        &artifacts.compiled,
        &artifacts.plan,
        &decoded,
        &artifacts.stage5,
    )
    .unwrap();
    assert!(report.simulation_completed);
    assert!(report.findings.is_empty(), "{:?}", report.findings);
    assert!(!report.agreed_with_stage5);
    assert_eq!(report.disagreements.len(), 1);
    assert!(
        report.disagreements[0].contains("final stock volume"),
        "{:?}",
        report.disagreements
    );
}

/// The header ties the paper program to its records.
#[test]
fn the_program_header_names_the_manifest_plan_and_revision_it_was_made_from() {
    let artifacts = execute_cam_stages(&sample_facing_manifest()).unwrap();
    let manifest = artifacts.compiled.manifest();
    let header: Vec<&str> = artifacts.posted.text.lines().skip(2).take(5).collect();
    assert_eq!(
        header,
        [
            format!("(MANIFEST_SHA256: {})", artifacts.compiled.digest()),
            format!("(PLAN_SHA256: {})", artifacts.plan.plan_digest),
            format!("(REVISION_SHA256: {})", manifest.revision),
            "(PROFILE_ID: mill-3x-v1 VERSION: 1.0.0)".to_owned(),
            "(DIALECT: iso-rs274-g54 POST_VERSION: 0.2.0)".to_owned(),
        ]
    );
}

/// A machine is qualified for a post version, so the text of a plan may not
/// change under one. The file holds the program of the two-tool job without
/// its digests.
#[test]
fn the_program_text_of_a_post_version_does_not_change() {
    let artifacts = execute_cam_stages(&two_tool_manifest()).unwrap();
    let text: String = artifacts
        .posted
        .text
        .lines()
        .filter(|line| !line.contains("_SHA256: "))
        .map(|line| format!("{line}\n"))
        .collect();
    let version = harness_cam::POST_VERSION;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/two-tools-post-{version}.nc"));
    if !path.exists() && std::env::var_os("LSH_WRITE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let kept = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert!(
        text == kept,
        "the program for the same plan changed. If the post changed, raise POST_VERSION in \
         crates/harness-cam/src/post.rs, add a setup template with it in \
         crates/harness-core/src/job/setup.rs, and run this test once with LSH_WRITE_FIXTURES=1. \
         If the plan changed on purpose and the post did not, delete the file first:\n{text}"
    );
    // The setups the hub offers are for this post, and a job made for an older
    // one is refused before it is planned.
    for template in harness_core::job::setup::offered_templates() {
        assert_eq!(template.post_version, version, "{}", template.id);
    }
    let mut old = sample_facing_manifest();
    old.dialect.post_version = "0.1.0".into();
    let refused = old.compile().unwrap_err().to_string();
    assert!(
        refused.contains("names post version 0.1.0")
            && refused.contains("Declare the machine setup"),
        "{refused}"
    );
}
