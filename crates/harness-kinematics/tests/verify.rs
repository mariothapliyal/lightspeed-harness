#![allow(clippy::unwrap_used, clippy::panic)]

use harness_kinematics::{
    stock::{Material, Stock, TargetRefinement},
    verify::{
        Body, BodyFrame, CuttingLimits, Evidence, InPlaceMoveReport, JointMove, LimitFinding,
        MotionMode, MoveKind, MoveReport, Obstacle, TargetDifference, ToolMember,
        VerificationError, VerificationScope, VerificationSetup,
    },
    Cutter, InverseOptions, JointPose, Machine, MachineProfile, ProfilePoint, RotaryEnvelope,
    RotaryKind, RotaryLoad, Side, ToolAssembly, ToolSegment, ToolSettings, Vec3, WorkOffset,
    Workpiece, WorkpieceViolation,
};

const HOME: WorkOffset = WorkOffset::identity();

// Synthetic declarations for the proof, not machine specifications.
fn declared_profile() -> MachineProfile {
    serde_json::from_str(
        r#"{
          "linear": [
            {"name":"X","direction":[1,0,0],"travel_mm":{"min":-50,"max":50,"margin":2},
             "max_rate":600,"max_accel":20},
            {"name":"Y","direction":[0,1,0],"travel_mm":{"min":-50,"max":50},"max_rate":600},
            {"name":"Z","direction":[0,0,1],"travel_mm":{"min":-50,"max":50}}
          ],
          "rotary": [
            {"name":"C","side":"table","direction":[0,0,1],"pivot_mm":[0,0,0],
             "travel_deg":{"min":-180,"max":180,"margin":5},"max_rate":1200},
            {"name":"B","side":"head","direction":[0,1,0],"pivot_mm":[10,0,0],
             "travel_deg":{"min":-90,"max":90,"margin":5},"max_rate":1200}
          ],
          "spindle_nose_mm":[10,0,3],
          "tool_axis":[0,0,1],
          "pole_cone_deg":1
        }"#,
    )
    .unwrap()
}

fn tool() -> ToolAssembly {
    let segment = |z0, r0, z1, r1| ToolSegment {
        profile: vec![
            ProfilePoint {
                z_mm: z0,
                radius_mm: r0,
            },
            ProfilePoint {
                z_mm: z1,
                radius_mm: r1,
            },
        ],
    };
    ToolAssembly::new(
        3.0,
        Cutter {
            segment: segment(0.0, 0.5, 1.4, 0.5),
            cutting_length_mm: 0.9,
        },
        segment(1.4, 0.4, 2.0, 0.4),
        segment(2.0, 1.0, 3.0, 1.0),
        segment(3.0, 0.8, 4.0, 0.8),
    )
    .unwrap()
}

fn solid(min: Vec3, max: Vec3) -> Stock {
    Stock::new(min, max, [4; 3]).unwrap()
}

fn remote_grid() -> Stock {
    solid(Vec3(35.0, 35.0, 35.0), Vec3(36.0, 36.0, 36.0))
}

fn joint(c: f64, b: f64) -> JointPose {
    JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![c, b],
    }
}

fn setup<'a>(
    machine: &'a Machine,
    tool: &'a ToolAssembly,
    target: &'a Stock,
) -> VerificationSetup<'a> {
    VerificationSetup {
        machine,
        tool,
        target,
        work_offset: &HOME,
        bodies: &[],
        allowed_contacts: &[],
        rotary_workpieces: &[None, None],
        cutting_limits: Some(CuttingLimits {
            max_feed_mm_min: 10000.0,
            max_plunge_mm_min: 10000.0,
        }),
        subdivisions: 8,
    }
}

fn run(
    setup: &VerificationSetup<'_>,
    stock: &Stock,
    start: &JointPose,
    end: &JointPose,
    duration_s: f64,
    kind: MoveKind,
) -> MoveReport {
    setup
        .verify_move(
            JointMove {
                start,
                end,
                duration_s,
                kind,
                mode: MotionMode::Feed,
            },
            stock,
        )
        .unwrap()
}

fn body(id: &str, frame: BodyFrame, center: Vec3, half_width: f64) -> Body<'_> {
    let radius = Vec3(half_width, half_width, half_width);
    Body {
        id,
        frame,
        min_mm: center - radius,
        max_mm: center + radius,
        allow_stock_contact: false,
    }
}

fn has_tool_contact(
    report: &MoveReport,
    tool: ToolMember,
    obstacle: Obstacle,
    evidence: Evidence,
) -> bool {
    report
        .contacts
        .iter()
        .any(|c| c.tool_member == Some(tool) && c.obstacle == obstacle && c.evidence == evidence)
}

#[test]
fn clear_joint_linear_move_passes_and_declared_travel_and_motion_limits_block() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let setup = setup(&machine, &tool, &stock);
    let start = joint(0.0, 0.0);
    let mut end = joint(20.0, 35.0);
    end.linear_mm[0] = 48.0;
    let report = run(&setup, &stock, &start, &end, 10.0, MoveKind::Traverse);
    assert_eq!(report.scope, VerificationScope::UnrefinedGrid);
    assert!(
        report.limits.is_empty() && report.contacts.is_empty(),
        "{report:?}"
    );
    assert!(report.next_stock.is_some());

    end.linear_mm = [49.0, 0.0, 1.0];
    end.rotary_deg = vec![176.0, 86.0];
    let report = run(&setup, &stock, &start, &end, 1.0, MoveKind::Traverse);
    for axis in ["X", "C", "B"] {
        assert!(report
            .limits
            .iter()
            .any(|f| matches!(f, LimitFinding::Travel { axis: a, .. } if a == axis)));
        assert!(report.limits.iter().any(|f| matches!(f, LimitFinding::Rate { axis: a, evidence: Evidence::Witnessed } if a == axis)));
    }
    assert!(report
        .limits
        .contains(&LimitFinding::MissingRate { axis: "Z".into() }));
    assert!(report.next_stock.is_none());

    let mut too_short = start.clone();
    too_short.linear_mm[0] = 8.0;
    let report = run(&setup, &stock, &start, &too_short, 1.0, MoveKind::Traverse);
    assert_eq!(
        report.limits,
        [LimitFinding::RestToRestTime {
            axis: "X".into(),
            evidence: Evidence::Witnessed
        }]
    );
}

#[test]
fn joint_linear_axes_share_speed_and_acceleration_constraints() {
    let mut profile = declared_profile();
    profile.linear[0].max_rate = Some(60.0);
    profile.linear[0].max_accel = None;
    profile.linear[1].max_rate = Some(600.0);
    profile.linear[1].max_accel = Some(1.0);
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let setup = setup(&machine, &tool, &stock);
    let start = joint(0.0, 0.0);
    let mut end = start.clone();
    end.linear_mm = [2.0, 2.0, 0.0];
    // Each axis can move alone in 2.9 s, but at 1 mm/s and 1 mm/s²
    // together, the maximum shared travel is 1.9 mm.
    for positions in [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0]] {
        let one_axis = JointPose {
            linear_mm: positions,
            ..start.clone()
        };
        assert!(
            run(&setup, &stock, &start, &one_axis, 2.9, MoveKind::Traverse)
                .next_stock
                .is_some()
        );
    }
    let report = run(&setup, &stock, &start, &end, 2.9, MoveKind::Traverse);
    assert_eq!(
        report.limits,
        [LimitFinding::SynchronizedRestToRestTime {
            evidence: Evidence::Witnessed
        }]
    );
    assert!(report.next_stock.is_none(), "{report:?}");
    assert!(run(&setup, &stock, &start, &end, 3.1, MoveKind::Traverse)
        .next_stock
        .is_some());
}

#[test]
fn exact_maximum_axis_rate_passes_but_one_ulp_over_blocks() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let setup = setup(&machine, &tool, &stock);
    let start = joint(0.0, 0.0);
    let mut end = start.clone();
    end.linear_mm[1] = 10.0;
    let report = run(&setup, &stock, &start, &end, 1.0, MoveKind::Traverse);
    assert!(report.next_stock.is_some(), "{report:?}");
    end.linear_mm[1] = end.linear_mm[1].next_up();
    let report = run(&setup, &stock, &start, &end, 1.0, MoveKind::Traverse);
    assert!(matches!(report.limits.as_slice(), [LimitFinding::Rate { axis, .. }] if axis == "Y"));
    assert!(report.next_stock.is_none());
}

#[test]
fn continuous_rotary_uses_unwrapped_delta_and_checks_declared_workpiece_load() {
    let mut profile = declared_profile();
    profile.rotary[0].kind = RotaryKind::Continuous;
    profile.rotary[0].load = Some(RotaryLoad {
        max_torque_nm: 2.0,
        max_load_kg: 2.0,
        centre_height_mm: None,
        envelopes: vec![RotaryEnvelope {
            tailstock: false,
            max_diameter_mm: 50.0,
            max_length_mm: 50.0,
        }],
    });
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let mut setup = setup(&machine, &tool, &stock);
    let start = joint(350.0, 0.0);
    let end = joint(370.0, 0.0);
    let report = run(&setup, &stock, &start, &end, 2.0, MoveKind::Traverse);
    assert_eq!(
        report.limits,
        [LimitFinding::MissingWorkpiece { axis: "C".into() }]
    );

    let workpiece = Workpiece {
        mass_kg: 1.0,
        diameter_mm: 20.0,
        length_mm: 20.0,
        com_offset_mm: 1.0,
        tailstock: false,
    };
    let workpieces = [Some(workpiece), None];
    setup.rotary_workpieces = &workpieces;
    assert!(run(&setup, &stock, &start, &end, 2.0, MoveKind::Traverse)
        .next_stock
        .is_some());
    let report = run(
        &setup,
        &stock,
        &start,
        &joint(10.0, 0.0),
        2.0,
        MoveKind::Traverse,
    );
    assert_eq!(
        report.limits,
        [LimitFinding::Rate {
            axis: "C".into(),
            evidence: Evidence::Witnessed
        }]
    );

    let workpieces = [
        Some(Workpiece {
            mass_kg: 4.0,
            length_mm: 65.0,
            com_offset_mm: 100.0,
            ..workpiece
        }),
        None,
    ];
    setup.rotary_workpieces = &workpieces;
    let report = run(&setup, &stock, &start, &end, 2.0, MoveKind::Traverse);
    assert!(matches!(
        report.limits.as_slice(),
        [
            LimitFinding::Workpiece {
                violation: WorkpieceViolation::Mass { .. },
                ..
            },
            LimitFinding::Workpiece {
                violation: WorkpieceViolation::Envelope { .. },
                ..
            },
            LimitFinding::Workpiece {
                violation: WorkpieceViolation::StaticTorque { .. },
                ..
            },
        ]
    ));
}

#[test]
fn rotary_arc_hits_a_fixture_between_clear_endpoints_and_uncertainty_blocks() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let bodies = [body("jaw", BodyFrame::Part, Vec3(10.0, 0.0, 0.5), 0.05)];
    let mut setup = setup(&machine, &tool, &stock);
    setup.bodies = &bodies;
    let a = joint(-30.0, 0.0);
    let b = joint(30.0, 0.0);
    for pose in [&a, &b] {
        let report = run(&setup, &stock, pose, pose, 1.0, MoveKind::Traverse);
        assert!(report.next_stock.is_some(), "{report:?}");
    }
    let obstacle = Obstacle::Body("jaw".into());
    let report = run(&setup, &stock, &a, &b, 5.0, MoveKind::Cut);
    assert!(has_tool_contact(
        &report,
        ToolMember::Cutter,
        obstacle.clone(),
        Evidence::Witnessed
    ));
    assert!(report.next_stock.is_none());
    setup.subdivisions = 1;
    let report = run(&setup, &stock, &a, &b, 5.0, MoveKind::Cut);
    assert!(has_tool_contact(
        &report,
        ToolMember::Cutter,
        obstacle,
        Evidence::Possible
    ));
    assert!(report.next_stock.is_none());
}

#[test]
fn tilted_shank_holder_and_spindle_nose_each_hit_where_the_cutter_clears() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let pose = joint(0.0, 60.0);
    for (z, member) in [
        (1.7, ToolMember::Shank),
        (2.5, ToolMember::Holder),
        (3.5, ToolMember::SpindleNose),
    ] {
        let bodies = [body(
            "wall",
            BodyFrame::Machine,
            Vec3(10.0 + 3.0_f64.sqrt() * z / 2.0, 0.0, z / 2.0),
            0.02,
        )];
        let setup = VerificationSetup {
            bodies: &bodies,
            ..setup(&machine, &tool, &stock)
        };
        let report = run(&setup, &stock, &pose, &pose, 1.0, MoveKind::Traverse);
        assert_eq!(report.contacts.len(), 1, "{report:?}");
        assert!(has_tool_contact(
            &report,
            member,
            Obstacle::Body("wall".into()),
            Evidence::Witnessed
        ));
    }
}

#[test]
fn a_cut_label_does_not_excuse_a_fast_plunge() {
    let mut profile = declared_profile();
    profile.linear[2].max_rate = Some(6000.0);
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let stock = solid(Vec3(9.9, -0.1, 0.2), Vec3(10.1, 0.1, 0.6));
    let target = remote_grid();
    let mut setup = setup(&machine, &tool, &target);
    setup.cutting_limits = Some(CuttingLimits {
        max_feed_mm_min: 3000.0,
        max_plunge_mm_min: 300.0,
    });
    let end = joint(0.0, 0.0);
    let mut start = end.clone();
    start.linear_mm[2] = 20.0;
    let report = run(&setup, &stock, &start, &end, 0.5, MoveKind::Cut);
    assert_eq!(
        report.limits,
        [LimitFinding::CuttingPlunge {
            evidence: Evidence::Witnessed
        }]
    );
    assert!(report.next_stock.is_none(), "{report:?}");
    let movement = JointMove {
        start: &start,
        end: &end,
        duration_s: 5.0,
        kind: MoveKind::Cut,
        mode: MotionMode::Rapid,
    };
    let report = setup.verify_move(movement, &stock).unwrap();
    assert_eq!(report.limits, [LimitFinding::RapidCut]);
    assert!(report.next_stock.is_none());
    assert!(report
        .contacts
        .iter()
        .any(|c| c.obstacle == Obstacle::Stock));
    assert!(setup
        .verify_move(
            JointMove {
                mode: MotionMode::Feed,
                ..movement
            },
            &stock
        )
        .unwrap()
        .next_stock
        .is_some());
    setup.cutting_limits = None;
    let report = setup
        .verify_move(
            JointMove {
                mode: MotionMode::Feed,
                ..movement
            },
            &stock,
        )
        .unwrap();
    assert_eq!(report.limits, [LimitFinding::MissingCuttingLimits]);
    assert!(report.next_stock.is_none());
}

#[test]
fn rotary_feed_uses_the_arc_and_a_tilted_plunge_uses_the_tool_axis() {
    let mut profile = declared_profile();
    profile.rotary[0].max_rate = Some(2400.0);
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let mut setup = setup(&machine, &tool, &stock);
    setup.cutting_limits = Some(CuttingLimits {
        max_feed_mm_min: 303.0,
        max_plunge_mm_min: 10000.0,
    });
    // 60 degrees in 2 s at a 10 mm radius: 314 mm/min along the arc,
    // but only 300 mm/min from the endpoints.
    let report = run(
        &setup,
        &stock,
        &joint(-30.0, 0.0),
        &joint(30.0, 0.0),
        3.1,
        MoveKind::Cut,
    );
    assert!(report.next_stock.is_some(), "{report:?}");
    let report = run(
        &setup,
        &stock,
        &joint(-30.0, 0.0),
        &joint(30.0, 0.0),
        2.0,
        MoveKind::Cut,
    );
    assert!(matches!(
        report.limits.as_slice(),
        [LimitFinding::CuttingFeed { .. }]
    ));

    setup.cutting_limits = Some(CuttingLimits {
        max_feed_mm_min: 900.0,
        max_plunge_mm_min: 100.0,
    });
    let start = joint(0.0, 60.0);
    let mut end = start.clone();
    end.linear_mm[0] = -5.0;
    let report = run(&setup, &stock, &start, &end, 1.5, MoveKind::Cut);
    assert_eq!(
        report.limits,
        [LimitFinding::CuttingPlunge {
            evidence: Evidence::Witnessed
        }]
    );
    assert!(run(&setup, &stock, &end, &start, 1.5, MoveKind::Cut)
        .next_stock
        .is_some());
}

#[test]
fn exact_maximum_cutting_feed_passes_but_one_ulp_over_blocks() {
    let mut profile = declared_profile();
    profile.linear[0].max_accel = None;
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let mut setup = setup(&machine, &tool, &stock);
    setup.cutting_limits = Some(CuttingLimits {
        max_feed_mm_min: 300.0,
        max_plunge_mm_min: 60.0,
    });
    let start = joint(0.0, 0.0);
    let mut end = start.clone();
    end.linear_mm = [3.0, -4.0, 0.0];
    let report = run(&setup, &stock, &start, &end, 1.0, MoveKind::Cut);
    assert!(report.next_stock.is_some(), "{report:?}");

    end.linear_mm[1] = end.linear_mm[1].next_down();
    let report = run(&setup, &stock, &start, &end, 1.0, MoveKind::Cut);
    assert!(matches!(
        report.limits.as_slice(),
        [LimitFinding::CuttingFeed { .. }]
    ));
    assert!(report.next_stock.is_none());
}

#[test]
fn cutting_feed_and_axis_acceleration_share_one_time_budget() {
    let mut profile = declared_profile();
    profile.linear[0].max_accel = Some(1.0);
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let mut setup = setup(&machine, &tool, &stock);
    setup.cutting_limits = Some(CuttingLimits {
        max_feed_mm_min: 60.0,
        max_plunge_mm_min: 30.0,
    });
    let start = joint(0.0, 0.0);
    let mut end = start.clone();
    end.linear_mm[0] = 2.0;
    let report = run(&setup, &stock, &start, &end, 2.9, MoveKind::Cut);
    assert_eq!(
        report.limits,
        [LimitFinding::CuttingRestToRestTime {
            evidence: Evidence::Witnessed
        }]
    );
    assert!(report.next_stock.is_none());
    assert!(run(&setup, &stock, &start, &end, 3.1, MoveKind::Cut)
        .next_stock
        .is_some());
}

#[test]
fn intentional_cut_replays_but_noncutting_flute_contact_and_target_gouge_block() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let remote = remote_grid();
    let mut setup = setup(&machine, &tool, &remote);
    let pose = joint(0.0, 0.0);
    let blank = solid(Vec3(9.9, -0.1, 0.2), Vec3(10.1, 0.1, 0.6));
    let report = run(&setup, &blank, &pose, &pose, 1.0, MoveKind::Traverse);
    assert!(has_tool_contact(
        &report,
        ToolMember::Cutter,
        Obstacle::Stock,
        Evidence::Witnessed
    ));
    assert!(report.next_stock.is_none());
    let report = run(&setup, &blank, &pose, &pose, 1.0, MoveKind::Cut);
    let removed = report.next_stock.unwrap();
    assert_eq!(removed.volume_bounds().possible_mm3, 0.0);
    assert!(blank.volume_bounds().certain_mm3 > 0.0);
    assert!(run(&setup, &removed, &pose, &pose, 1.0, MoveKind::Traverse)
        .next_stock
        .is_some());

    let flute_body = solid(Vec3(9.9, -0.1, 1.0), Vec3(10.1, 0.1, 1.2));
    let report = run(&setup, &flute_body, &pose, &pose, 1.0, MoveKind::Cut);
    assert!(has_tool_contact(
        &report,
        ToolMember::Cutter,
        Obstacle::Stock,
        Evidence::Witnessed
    ));
    assert!(report.next_stock.is_none());

    setup.target = &blank;
    let report = run(&setup, &blank, &pose, &pose, 1.0, MoveKind::Cut);
    assert!(has_tool_contact(
        &report,
        ToolMember::Cutter,
        Obstacle::Target,
        Evidence::Witnessed
    ));
    assert!(report.next_stock.is_none());
    assert_eq!(
        setup.compare_target(&removed).unwrap(),
        TargetDifference {
            missing: Some(Evidence::Witnessed),
            leftover: None,
        }
    );
    assert_eq!(
        setup.compare_target(&blank).unwrap(),
        TargetDifference {
            missing: None,
            leftover: None
        }
    );
    assert_eq!(
        setup.compare_target(&remote),
        Err(VerificationError::TargetGrid)
    );
}

#[test]
fn attached_fixture_hits_machine_and_stock_contacts_require_an_explicit_exemption() {
    let mut profile = declared_profile();
    profile.rotary[1].side = Side::Table;
    profile.rotary[1].pivot_mm = Vec3::default();
    profile.rotary[1].travel_deg.min = -100.0;
    profile.rotary[1].travel_deg.max = 100.0;
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let fixture = body("fixture", BodyFrame::Table(1), Vec3(2.0, 0.0, 3.0), 0.03);
    let wall = body("wall", BodyFrame::Machine, Vec3(0.0, 3.0, -2.0), 0.1);
    let bodies = [fixture, wall];
    let mut setup = setup(&machine, &tool, &stock);
    setup.bodies = &bodies;
    let pose = joint(90.0, 80.0);
    let at_collision = joint(90.0, 90.0);
    assert!(run(&setup, &stock, &pose, &pose, 1.0, MoveKind::Traverse)
        .next_stock
        .is_some());
    let report = run(
        &setup,
        &stock,
        &at_collision,
        &at_collision,
        1.0,
        MoveKind::Traverse,
    );
    assert!(report.contacts.iter().any(|c| {
        c.moving_body.as_deref() == Some("fixture")
            && c.obstacle == Obstacle::Body("wall".into())
            && c.evidence == Evidence::Witnessed
    }));

    let blank = solid(Vec3(19.0, 19.0, 19.0), Vec3(21.0, 21.0, 21.0));
    let jaw = body("jaw", BodyFrame::Part, Vec3(20.0, 20.0, 20.0), 0.5);
    let bodies = [
        jaw,
        body("table", BodyFrame::Part, Vec3(20.0, 20.0, 20.0), 0.5),
    ];
    setup.bodies = &bodies;
    let report = run(&setup, &blank, &pose, &pose, 1.0, MoveKind::Traverse);
    assert!(report
        .contacts
        .iter()
        .any(|c| c.obstacle == Obstacle::Stock && c.evidence == Evidence::Witnessed));
    let bodies = bodies.map(|b| Body {
        allow_stock_contact: true,
        ..b
    });
    setup.bodies = &bodies;
    setup.allowed_contacts = &[("table", "jaw")];
    assert!(run(&setup, &blank, &pose, &pose, 1.0, MoveKind::Traverse)
        .next_stock
        .is_some());
}

#[test]
fn stock_contact_exemption_does_not_exempt_protected_target() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = solid(Vec3(19.0, 19.0, 19.0), Vec3(21.0, 21.0, 21.0));
    let mut jaw = body("jaw", BodyFrame::Part, Vec3(20.0, 20.0, 20.0), 0.5);
    jaw.allow_stock_contact = true;
    let bodies = [jaw];
    let setup = VerificationSetup {
        bodies: &bodies,
        ..setup(&machine, &tool, &stock)
    };
    let pose = joint(0.0, 0.0);
    let report = run(&setup, &stock, &pose, &pose, 1.0, MoveKind::Traverse);
    assert!(
        report.contacts.iter().any(|c| {
            c.moving_body.as_deref() == Some("jaw")
                && c.obstacle == Obstacle::Target
                && c.evidence == Evidence::Witnessed
        }),
        "{report:?}"
    );
    assert!(report
        .contacts
        .iter()
        .all(|c| c.obstacle != Obstacle::Stock));
    assert!(report.next_stock.is_none());
}

#[test]
fn a_table_linear_axis_moves_the_fixture_into_a_fixed_base_body() {
    let mut declaration = serde_json::to_value(declared_profile()).unwrap();
    declaration["linear"][0]["side"] = serde_json::json!("table");
    let machine = Machine::new(serde_json::from_value(declaration).unwrap()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let bodies = [
        body(
            "tailstock",
            BodyFrame::Table(0),
            Vec3(10.0, 0.0, 10.0),
            0.25,
        ),
        body("column", BodyFrame::Machine, Vec3(0.0, 10.0, 10.0), 0.3),
    ];
    let mut setup = setup(&machine, &tool, &stock);
    setup.bodies = &bodies;
    let start = joint(90.0, 0.0);
    let mut end = start.clone();
    end.linear_mm[0] = 10.0;
    // The rotary table carries the tailstock to (0, 10, 10) at home X.
    let colliding = run(&setup, &stock, &start, &start, 1.0, MoveKind::Traverse);
    assert!(colliding
        .contacts
        .iter()
        .any(|c| c.moving_body.as_deref() == Some("tailstock")
            && c.obstacle == Obstacle::Body("column".into())
            && c.evidence == Evidence::Witnessed));
    assert!(run(&setup, &stock, &end, &end, 1.0, MoveKind::Traverse)
        .next_stock
        .is_some());
    // Reversing the table direction in the relative pose must also affect inverse.
    let target = machine.forward(&end, &tool, &HOME).unwrap();
    assert!(target.tip_mm.norm() < 1e-10, "{target:?}");
    let solution = machine
        .inverse(
            target,
            &tool,
            &HOME,
            InverseOptions {
                near: Some(&end),
                ..InverseOptions::default()
            },
        )
        .unwrap();
    assert!(solution
        .solutions
        .iter()
        .any(|s| (s.pose.linear_mm[0] - 10.0).abs() < 1e-9));

    let mut opposite = end.clone();
    opposite.linear_mm[0] = -10.0;
    assert!(run(
        &setup,
        &stock,
        &opposite,
        &opposite,
        1.0,
        MoveKind::Traverse
    )
    .next_stock
    .is_some());
    let crossing = run(&setup, &stock, &end, &opposite, 4.0, MoveKind::Traverse);
    assert!(crossing.contacts.iter().any(
        |c| c.obstacle == Obstacle::Body("column".into()) && c.evidence == Evidence::Witnessed
    ));
    assert!(crossing.next_stock.is_none());
}

#[test]
fn a_tilted_tool_clears_a_large_table_box_but_not_when_the_box_is_raised() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let table = |z| Body {
        id: "table",
        frame: BodyFrame::TableLinear,
        min_mm: Vec3(-150.0, -100.0, z - 2.0),
        max_mm: Vec3(150.0, 100.0, z),
        allow_stock_contact: false,
    };
    let pose = joint(0.0, 60.0);
    for (z, clear) in [(-2.0, true), (0.5, false)] {
        let bodies = [table(z)];
        let setup = VerificationSetup {
            bodies: &bodies,
            ..setup(&machine, &tool, &stock)
        };
        let report = run(&setup, &stock, &pose, &pose, 1.0, MoveKind::Traverse);
        assert_eq!(report.next_stock.is_some(), clear, "{:?}", report.contacts);
    }
}

#[test]
fn shared_table_rotation_does_not_inflate_the_fixture_against_its_part() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = solid(Vec3(15.0, -5.0, 10.0), Vec3(25.0, 5.0, 15.0));
    let start = joint(0.0, 0.0);
    let end = joint(90.0, 0.0);
    for (x, clear) in [(10.0, true), (15.0, false)] {
        let bodies = [body(
            "fixture",
            BodyFrame::Table(0),
            Vec3(x, 0.0, 12.5),
            2.0,
        )];
        let setup = VerificationSetup {
            bodies: &bodies,
            ..setup(&machine, &tool, &stock)
        };
        let report = run(&setup, &stock, &start, &end, 6.0, MoveKind::Traverse);
        assert_eq!(report.next_stock.is_some(), clear, "{:?}", report.contacts);
    }
}

#[test]
fn target_on_a_shared_grid_reports_leftover_and_bad_declarations_refuse() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let blank = solid(Vec3(20.0, 20.0, 20.0), Vec3(24.0, 24.0, 24.0));
    let target_box = [Vec3(21.1, 21.1, 21.1), Vec3(22.9, 22.9, 22.9)];
    let target = blank.box_on_grid(target_box, target_box).unwrap();
    let mut setup = setup(&machine, &tool, &target);
    assert_eq!(
        setup.compare_target(&blank).unwrap(),
        TargetDifference {
            missing: None,
            leftover: Some(Evidence::Witnessed)
        }
    );
    assert_eq!(
        setup.compare_target(&target).unwrap(),
        TargetDifference {
            missing: Some(Evidence::Possible),
            leftover: Some(Evidence::Possible)
        }
    );
    let pose = joint(0.0, 0.0);
    let movement = JointMove {
        start: &pose,
        end: &pose,
        duration_s: 1.0,
        kind: MoveKind::Traverse,
        mode: MotionMode::Feed,
    };
    let rejected = setup.verify_move(
        JointMove {
            duration_s: f64::NAN,
            ..movement
        },
        &blank,
    );
    assert!(matches!(rejected, Err(VerificationError::Duration)));
    let bodies = [body(
        "wrong attachment",
        BodyFrame::Head(0),
        Vec3::default(),
        1.0,
    )];
    setup.bodies = &bodies;
    assert!(matches!(
        setup.verify_move(movement, &blank),
        Err(VerificationError::Body(_))
    ));
}

#[test]
fn refined_grid_distinguishes_a_tenth_of_clearance_from_a_tenth_of_gouge() {
    let mut profile = declared_profile();
    profile.spindle_nose_mm = Vec3(0.0, 0.0, 30.0);
    profile.linear[2].max_rate = Some(600.0);
    let machine = Machine::new(profile).unwrap();
    let segment = |start, end, radius| ToolSegment {
        profile: [start, end]
            .map(|z_mm| ProfilePoint {
                z_mm,
                radius_mm: radius,
            })
            .to_vec(),
    };
    let tool = ToolAssembly::new(
        15.0,
        Cutter {
            segment: segment(0.0, 8.0, 3.0),
            cutting_length_mm: 8.0,
        },
        segment(8.0, 12.0, 3.0),
        segment(12.0, 15.0, 5.0),
        segment(15.0, 18.0, 6.0),
    )
    .unwrap();
    let bounds = [Vec3(-30.0, -20.0, 0.0), Vec3(30.0, 20.0, 20.0)];
    let protected = [bounds[0], Vec3(30.0, 20.0, 14.7)];
    let divisions = [24, 16, 8];
    let coarse = Stock::new(bounds[0], bounds[1], divisions).unwrap();
    let coarse_target = coarse.box_on_grid(protected, protected).unwrap();
    let (fine, fine_target) = Stock::box_with_refined_target(
        bounds,
        bounds,
        divisions,
        protected,
        protected,
        TargetRefinement {
            band_mm: 0.25,
            max_cell_mm: 0.08,
        },
    )
    .unwrap();
    let coarse_setup = setup(&machine, &tool, &coarse_target);
    let fine_setup = setup(&machine, &tool, &fine_target);
    let sweep = |setup, stock, tip_z| {
        let mut start = joint(0.0, 0.0);
        start.linear_mm[2] = tip_z - 15.0;
        let mut end = start.clone();
        end.linear_mm[0] = 2.0;
        run(setup, stock, &start, &end, 2.0, MoveKind::Cut)
    };

    let coarse_close = sweep(&coarse_setup, &coarse, 14.8);
    assert!(has_tool_contact(
        &coarse_close,
        ToolMember::Cutter,
        Obstacle::Target,
        Evidence::Possible
    ));
    assert!(coarse_close.next_stock.is_none());
    let fine_close = sweep(&fine_setup, &fine, 14.8);
    assert_eq!(fine_close.scope, VerificationScope::TargetRefinedGrid);
    assert!(fine_close.contacts.is_empty(), "{fine_close:?}");
    let cut = fine_close.next_stock.unwrap();
    assert!(cut.volume_bounds().possible_mm3 < fine.volume_bounds().possible_mm3);
    assert_eq!(
        fine_setup.compare_target(&cut).unwrap(),
        TargetDifference {
            missing: None,
            leftover: Some(Evidence::Witnessed),
        }
    );

    let coarse_gouge = sweep(&coarse_setup, &coarse, 14.6);
    assert!(has_tool_contact(
        &coarse_gouge,
        ToolMember::Cutter,
        Obstacle::Target,
        Evidence::Possible
    ));
    let fine_gouge = sweep(&fine_setup, &fine, 14.6);
    assert!(has_tool_contact(
        &fine_gouge,
        ToolMember::Cutter,
        Obstacle::Target,
        Evidence::Witnessed
    ));
    assert!(fine_gouge.next_stock.is_none());
    let tangent = sweep(&fine_setup, &fine, 14.7);
    assert!(has_tool_contact(
        &tangent,
        ToolMember::Cutter,
        Obstacle::Target,
        Evidence::Possible
    ));
    assert!(tangent.next_stock.is_none());

    let jaws = [Body {
        id: "jaw",
        frame: BodyFrame::Part,
        min_mm: Vec3(30.0, -4.0, 2.0),
        max_mm: Vec3(32.0, 4.0, 8.0),
        allow_stock_contact: true,
    }];
    for (stock, setup) in [(&coarse, &coarse_setup), (&fine, &fine_setup)] {
        let cut = sweep(setup, stock, 15.8).next_stock.unwrap();
        let mut start = joint(0.0, 0.0);
        start.linear_mm = [2.0, 0.0, 15.8 - 15.0];
        let mut end = start.clone();
        end.linear_mm[2] += 2.0;
        let rapid = |stock, end| {
            setup
                .verify_move(
                    JointMove {
                        start: &start,
                        end,
                        duration_s: 2.0,
                        kind: MoveKind::Traverse,
                        mode: MotionMode::Rapid,
                    },
                    stock,
                )
                .unwrap()
        };
        let retract = rapid(&cut, &end);
        assert!(retract.contacts.is_empty(), "{retract:?}");
        assert_eq!(
            retract.next_stock.unwrap().volume_bounds(),
            cut.volume_bounds()
        );

        let uncut = rapid(stock, &end);
        for blocked in [
            uncut,
            rapid(
                &cut,
                &JointPose {
                    linear_mm: [8.0, 0.0, end.linear_mm[2]],
                    ..end.clone()
                },
            ),
            rapid(
                &cut,
                &JointPose {
                    linear_mm: [2.0, 0.0, -0.4],
                    ..end.clone()
                },
            ),
        ] {
            assert!(
                blocked.contacts.iter().any(|contact| {
                    contact.tool_member == Some(ToolMember::Cutter)
                        && contact.obstacle == Obstacle::Stock
                }),
                "{blocked:?}"
            );
            assert!(blocked.next_stock.is_none());
        }

        let with_jaw = VerificationSetup {
            bodies: &jaws,
            ..*setup
        };
        let mut parked = joint(0.0, 0.0);
        parked.linear_mm[2] = 10.0;
        let clamped = run(&with_jaw, stock, &parked, &parked, 1.0, MoveKind::Traverse);
        assert!(clamped.contacts.is_empty(), "{clamped:?}");
        assert!(clamped.next_stock.is_some());

        for bad_jaw in [
            Body {
                min_mm: Vec3(29.0, -4.0, 2.0),
                ..jaws[0]
            },
            Body {
                allow_stock_contact: false,
                ..jaws[0]
            },
        ] {
            let bodies = [bad_jaw];
            let setup = VerificationSetup {
                bodies: &bodies,
                ..with_jaw
            };
            let blocked = run(&setup, stock, &parked, &parked, 1.0, MoveKind::Traverse);
            assert!(
                blocked.contacts.iter().any(|contact| {
                    contact.obstacle == Obstacle::Target
                        && contact.moving_body.as_deref() == Some("jaw")
                }),
                "{blocked:?}"
            );
            assert!(blocked.next_stock.is_none());
        }

        let mut at_jaw = joint(0.0, 0.0);
        at_jaw.linear_mm = [34.0, 0.0, -22.0];
        let clash = run(&with_jaw, stock, &at_jaw, &at_jaw, 1.0, MoveKind::Traverse);
        assert!(
            has_tool_contact(
                &clash,
                ToolMember::Holder,
                Obstacle::Body("jaw".into()),
                Evidence::Witnessed
            ),
            "{clash:?}"
        );
        assert!(clash.next_stock.is_none());
    }
}

#[test]
fn shorter_measured_gauge_shifts_holder_down_to_catch_collision() {
    use harness_kinematics::ToolSettings;
    let machine = Machine::new(declared_profile()).unwrap();
    let nominal = tool();
    // Nominal gauge is 3.0 mm; holder starts at z = 2.0 mm (radius 1.0 mm) while shank
    // radius is 0.4 mm. Shortening measured_gauge_mm to 2.5 mm shifts the holder down to
    // z = 1.5..2.5 mm from the physical tip.
    let shortened = tool()
        .with_settings(ToolSettings {
            measured_gauge_mm: Some(2.5),
            measured_tolerance_mm: Some(0.6),
            ..ToolSettings::default()
        })
        .unwrap();
    let stock = remote_grid();
    let start = joint(0.0, 0.0);
    // At joint(0, 0), spindle nose is at (10, 0, 3).
    // Nominal tip is at (10, 0, 0), holder spans z in [2.0, 3.0].
    // Shortened tip is at (10, 0, 0.5), holder STILL physically spans z in [2.0, 3.0]
    // relative to the spindle nose (i.e., z_local in [1.5, 2.5] above tip).
    // Move Z down by 0.5 mm so shortened tip is at z = 0.0 (same tip position as nominal):
    // now the shortened holder drops to world z in [1.5, 2.5]!
    let mut lowered = start.clone();
    lowered.linear_mm[2] = -0.5;
    // Place an obstacle at x in [10.6, 10.9], y in [-0.2, 0.2], z in [1.6, 1.9]:
    // outside cutter/shank radius (0.5 / 0.4 mm) and below nominal holder (z >= 2.0),
    // but squarely inside the shifted holder (radius 1.0 mm, z in [1.5, 2.5]).
    let bodies = [Body {
        id: "clamp",
        frame: BodyFrame::Part,
        min_mm: Vec3(10.6, -0.2, 1.6),
        max_mm: Vec3(10.9, 0.2, 1.9),
        allow_stock_contact: false,
    }];
    let nominal_setup = VerificationSetup {
        bodies: &bodies,
        ..setup(&machine, &nominal, &stock)
    };
    let nominal_report = run(
        &nominal_setup,
        &stock,
        &start,
        &start,
        1.0,
        MoveKind::Traverse,
    );
    assert!(
        nominal_report.contacts.is_empty(),
        "nominal holder should clear: {nominal_report:?}"
    );
    let shortened_setup = VerificationSetup {
        bodies: &bodies,
        ..setup(&machine, &shortened, &stock)
    };
    let shortened_report = run(
        &shortened_setup,
        &stock,
        &lowered,
        &lowered,
        1.0,
        MoveKind::Traverse,
    );
    assert!(
        has_tool_contact(
            &shortened_report,
            ToolMember::Holder,
            Obstacle::Body("clamp".into()),
            Evidence::Witnessed
        ),
        "shortened measured gauge must shift holder into collision: {shortened_report:?}"
    );
    assert!(shortened_report.next_stock.is_none());
}

#[test]
fn tilted_axial_retracts_pass_for_both_rapid_and_feed_modes() {
    let mut profile = declared_profile();
    profile.linear[2].max_rate = Some(600.0);
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    // Tilt head B = 30 deg; tool axis in machine/part frame is [sin 30, 0, cos 30].
    let angle = 30.0_f64.to_radians();
    let axis = Vec3(angle.sin(), 0.0, angle.cos());
    let pose_at = |offset: f64| JointPose {
        linear_mm: [axis.0 * offset, axis.1 * offset, axis.2 * offset],
        rotary_deg: vec![0.0, 30.0],
    };
    let above = pose_at(2.0);
    let bottom = pose_at(0.5);
    let tip_bottom = machine.forward(&bottom, &tool, &HOME).unwrap().tip_mm;
    let stock = Stock::new(
        tip_bottom - Vec3(0.4, 0.4, 0.4),
        tip_bottom + Vec3(0.4, 0.4, 0.4),
        [10, 10, 10],
    )
    .unwrap();
    let empty_target = Stock::new(
        tip_bottom + Vec3(5.0, 5.0, 5.0),
        tip_bottom + Vec3(6.0, 6.0, 6.0),
        [1; 3],
    )
    .unwrap();
    let setup = setup(&machine, &tool, &empty_target);
    let cut = run(&setup, &stock, &above, &bottom, 2.0, MoveKind::Cut);
    assert!(
        cut.contacts.is_empty() && cut.limits.is_empty(),
        "plunge cut failed: {cut:?}"
    );
    let after_cut = cut.next_stock.unwrap();
    for mode in [MotionMode::Rapid, MotionMode::Feed] {
        let retract = setup
            .verify_move(
                JointMove {
                    start: &bottom,
                    end: &above,
                    duration_s: 2.0,
                    kind: MoveKind::Traverse,
                    mode,
                },
                &after_cut,
            )
            .unwrap();
        assert!(
            retract.contacts.is_empty() && retract.limits.is_empty(),
            "tilted {mode:?} retract failed: {retract:?}"
        );
        assert!(retract.next_stock.is_some());
    }
}

/// A 6 mm cylinder on a head that tilts about Y, with the tip at the part
/// origin when every joint is at `at(b, 0, 0)`.
fn tilting_mill() -> (Machine, ToolAssembly) {
    let machine = Machine::new(
        serde_json::from_str(
            r#"{
              "linear": [
                {"name":"X","direction":[1,0,0],"travel_mm":{"min":-500,"max":500},"max_rate":60000},
                {"name":"Y","direction":[0,1,0],"travel_mm":{"min":-500,"max":500},"max_rate":60000},
                {"name":"Z","direction":[0,0,1],"travel_mm":{"min":-500,"max":500},"max_rate":60000}
              ],
              "rotary": [
                {"name":"B","side":"head","direction":[0,1,0],"pivot_mm":[0,0,0],
                 "travel_deg":{"min":-95,"max":95},"max_rate":6000}
              ],
              "spindle_nose_mm":[0,0,40],
              "tool_axis":[0,0,1]
            }"#,
        )
        .unwrap(),
    )
    .unwrap();
    (machine, mill(3.0, 3.0))
}

/// A mill whose table turns about Z, with the tip at the part origin when
/// every joint is at zero.
fn turning_mill() -> Machine {
    let mut profile = tilting_mill().0.profile().clone();
    let axis = &mut profile.rotary[0];
    axis.name = "C".into();
    axis.side = Side::Table;
    axis.direction = Vec3(0.0, 0.0, 1.0);
    axis.travel_deg.min = -180.0;
    axis.travel_deg.max = 180.0;
    Machine::new(profile).unwrap()
}

/// A cutter 12 mm long, all of it cutting, `tip` in radius at the tip and
/// `top` where it meets a thinner shank.
fn mill(tip: f64, top: f64) -> ToolAssembly {
    let segment = |points: [(f64, f64); 2]| ToolSegment {
        profile: points
            .into_iter()
            .map(|(z_mm, radius_mm)| ProfilePoint { z_mm, radius_mm })
            .collect(),
    };
    ToolAssembly::new(
        40.0,
        Cutter {
            segment: segment([(0.0, tip), (12.0, top)]),
            cutting_length_mm: 12.0,
        },
        segment([(12.0, 1.5), (25.0, 1.5)]),
        segment([(25.0, 8.0), (40.0, 8.0)]),
        segment([(40.0, 12.0), (50.0, 12.0)]),
    )
    .unwrap()
}

/// Cuts at `from`, then lifts to `to` in a rapid, and returns the lift's report.
fn cut_then_lift(
    machine: &Machine,
    tool: &ToolAssembly,
    stock: &Stock,
    [from, to]: [&JointPose; 2],
    whole_box: bool,
) -> InPlaceMoveReport {
    let far = solid(Vec3(900.0, 900.0, 900.0), Vec3(901.0, 901.0, 901.0));
    let mut setup = setup(machine, tool, &far);
    setup.rotary_workpieces = &[None];
    let mut session = setup.prepare().unwrap();
    let mut live = stock.clone();
    let cut = JointMove {
        start: from,
        end: from,
        duration_s: 100.0,
        kind: MoveKind::Cut,
        mode: MotionMode::Feed,
    };
    assert!(
        session
            .verify_move_in_place(cut, &mut live)
            .unwrap()
            .applied
    );
    let lift = JointMove {
        end: to,
        kind: MoveKind::Traverse,
        mode: MotionMode::Rapid,
        ..cut
    };
    if whole_box {
        session.verify_box_move_in_place(lift, &mut live)
    } else {
        session.verify_move_in_place(lift, &mut live)
    }
    .unwrap()
}

/// Joint positions are rounded, so a lift along a tilted tool is never
/// exactly axial. Rounding alone must not refuse it; a real drift must.
#[test]
fn a_lift_along_a_tilted_tool_survives_rounding_but_not_a_sideways_drift() {
    let (machine, tool) = tilting_mill();
    // 1 mm into a 2 mm plate, tilted by each angle.
    let plate = Stock::new(Vec3(-10.0, -10.0, -1.0), Vec3(10.0, 10.0, 1.0), [40, 40, 8]).unwrap();
    for b in [0.0, 30.0, 37.0, 90.0] {
        let bottom = JointPose {
            linear_mm: [0.1, 0.2, 0.3],
            rotary_deg: vec![b],
        };
        let axis = machine.forward(&bottom, &tool, &HOME).unwrap().axis;
        let along = |lift: f64, drift: f64| JointPose {
            linear_mm: [0.1 + lift * axis.0, 0.2 + drift, 0.3 + lift * axis.2],
            rotary_deg: vec![b],
        };
        for lift in [1.0, 20.0, 33.3] {
            let clear = cut_then_lift(&machine, &tool, &plate, [&bottom, &along(lift, 0.0)], false);
            assert!(clear.applied, "B {b} lift {lift}: {clear:?}");
            let drifting = along(lift, lift * 1e-6);
            let blocked = cut_then_lift(&machine, &tool, &plate, [&bottom, &drifting], false);
            assert!(!blocked.applied, "B {b} lift {lift} drifts sideways");
        }
    }
}

/// Only a cylinder of exactly known radius may rub the wall it has just cut on
/// the way out. A cutter wider at its tip, or of uncertain radius, may not.
#[test]
fn only_an_exact_cylinder_may_lift_against_the_wall_it_cut() {
    let (machine, cylinder) = tilting_mill();
    let block = Stock::new(
        Vec3(-10.0, -10.0, -1.0),
        Vec3(10.0, 10.0, 3.0),
        [40, 40, 16],
    )
    .unwrap();
    let at = |z: f64| JointPose {
        linear_mm: [0.0, 0.0, z],
        rotary_deg: vec![0.0],
    };
    let lift =
        |tool: &ToolAssembly| cut_then_lift(&machine, tool, &block, [&at(0.0), &at(20.0)], false);
    let rubs = |report: &InPlaceMoveReport| {
        report.contacts.iter().any(|contact| {
            contact.tool_member == Some(ToolMember::Cutter) && contact.obstacle == Obstacle::Stock
        })
    };
    assert!(lift(&cylinder).applied);
    // 5 mm at the tip and about 4.1 mm where it leaves the block: the tip
    // pulls through the wall above it.
    let dovetail = lift(&mill(5.0, 1.5));
    assert!(!dovetail.applied && rubs(&dovetail), "{dovetail:?}");
    let uncertain = cylinder.with_cutter_radial_tolerance(0.2, 0.2).unwrap();
    let uncertain = lift(&uncertain);
    assert!(!uncertain.applied && rubs(&uncertain), "{uncertain:?}");
}

/// Along a tilted tool two axes move. Moving together they draw it straight
/// out; each at its own rate they may first drag it through the wall.
#[test]
fn a_tilted_lift_is_not_excused_when_its_axes_move_apart() {
    let (machine, tool) = tilting_mill();
    let plate = Stock::new(Vec3(-10.0, -10.0, -1.0), Vec3(10.0, 10.0, 1.0), [40, 40, 8]).unwrap();
    let bottom = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![30.0],
    };
    let axis = machine.forward(&bottom, &tool, &HOME).unwrap().axis;
    let lifted = JointPose {
        linear_mm: [20.0 * axis.0, 0.0, 20.0 * axis.2],
        rotary_deg: vec![30.0],
    };
    let ends = [&bottom, &lifted];
    assert!(cut_then_lift(&machine, &tool, &plate, ends, false).applied);
    let apart = cut_then_lift(&machine, &tool, &plate, ends, true);
    assert!(
        apart.contacts.iter().any(|contact| {
            contact.tool_member == Some(ToolMember::Cutter) && contact.obstacle == Obstacle::Stock
        }),
        "{apart:?}"
    );
}

/// The cutter is 0.5 mm in radius with its tip at (10, 0, 0). A post 0.55 mm
/// from its axis is clear of it, and in reach of one up to 0.1 mm oversize.
#[test]
fn an_oversize_cutter_is_checked_at_its_largest_radius() {
    let machine = Machine::new(declared_profile()).unwrap();
    let grid = remote_grid();
    let post = [Body {
        id: "post",
        frame: BodyFrame::Part,
        min_mm: Vec3(10.55, -0.1, 0.2),
        max_mm: Vec3(10.75, 0.1, 0.6),
        allow_stock_contact: false,
    }];
    let contacts = |tool: &ToolAssembly| {
        let mut setup = setup(&machine, tool, &grid);
        setup.bodies = &post;
        let still = joint(0.0, 0.0);
        run(&setup, &grid, &still, &still, 1.0, MoveKind::Traverse).contacts
    };
    assert_eq!(contacts(&tool()), []);
    let oversize = tool().with_cutter_radial_tolerance(0.0, 0.1).unwrap();
    let found = contacts(&oversize);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].tool_member, Some(ToolMember::Cutter));
    assert_eq!(found[0].obstacle, Obstacle::Body("post".into()));
}

/// Measured 0.4 mm longer than nominal, the tool stands further out of its
/// holder, so more shank shows: 2.0 to 2.4 mm above the tip, at z 1.6 to 2.0.
#[test]
fn a_longer_measured_gauge_leaves_no_gap_between_shank_and_holder() {
    let machine = Machine::new(declared_profile()).unwrap();
    let grid = remote_grid();
    let post = [body("post", BodyFrame::Part, Vec3(10.3, 0.0, 1.8), 0.05)];
    let longer = tool()
        .with_settings(ToolSettings {
            measured_gauge_mm: Some(3.4),
            measured_tolerance_mm: Some(0.5),
            ..ToolSettings::default()
        })
        .unwrap();
    let mut setup = setup(&machine, &longer, &grid);
    setup.bodies = &post;
    let still = joint(0.0, 0.0);
    let found = run(&setup, &grid, &still, &still, 1.0, MoveKind::Traverse).contacts;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].tool_member, Some(ToolMember::Shank));
}

/// A move that starts outside the travel is refused even when it ends inside:
/// X runs to 50 mm less a 2 mm margin.
#[test]
fn a_move_that_starts_outside_the_travel_is_refused() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let grid = remote_grid();
    let mut outside = joint(0.0, 0.0);
    outside.linear_mm = [49.0, -40.0, 0.0];
    let mut inside = outside.clone();
    inside.linear_mm[0] = 40.0;
    let setup = setup(&machine, &tool, &grid);
    let report = run(&setup, &grid, &outside, &inside, 100.0, MoveKind::Traverse);
    assert!(
        matches!(
            report.limits.as_slice(),
            [LimitFinding::Travel { axis, position, .. }] if axis == "X" && *position == 49.0
        ),
        "{report:?}"
    );
    assert!(report.next_stock.is_none());
}

/// A straight cut leaves an exact slot however few samples it is checked at:
/// a 240 mm pass checked in one piece. A rotary axis at rest changes nothing.
#[test]
fn a_long_straight_cut_clears_its_whole_slot_in_one_subdivision() {
    for machine in [tilting_mill().0, turning_mill()] {
        let tool = mill(5.1, 5.1);
        let far = solid(Vec3(900.0, 900.0, 900.0), Vec3(901.0, 901.0, 901.0));
        let mut setup = setup(&machine, &tool, &far);
        setup.rotary_workpieces = &[None];
        setup.subdivisions = 1;
        // Cells are 2 x 0.5 x 0.5 mm. The slot is 10.2 mm wide and its floor is
        // at z 1.9, so the cells within 5 mm of the line and above z 2 are gone.
        let blank =
            Stock::new(Vec3(0.0, -10.0, 0.0), Vec3(240.0, 10.0, 4.0), [120, 40, 8]).unwrap();
        let at = |x: f64, z: f64| JointPose {
            linear_mm: [x, 0.0, z],
            rotary_deg: vec![0.0],
        };
        let cut = |start: &JointPose, end: &JointPose| {
            let report = run(&setup, &blank, start, end, 100.0, MoveKind::Cut);
            assert!(report.contacts.is_empty(), "{report:?}");
            report.next_stock.unwrap()
        };
        let slotted = cut(&at(-6.0, 1.9), &at(246.0, 1.9)).volume_bounds();
        let blank_mm3 = 240.0 * 20.0 * 4.0;
        let true_mm3 = blank_mm3 - 240.0 * 10.2 * 2.1;
        assert!(slotted.certain_mm3 <= true_mm3 && true_mm3 <= slotted.possible_mm3);
        let without_gone_cells = blank_mm3 - 240.0 * 10.0 * 2.0;
        assert!(
            (slotted.possible_mm3 - without_gone_cells).abs() < 1e-6,
            "{slotted:?}, expected at most {without_gone_cells}"
        );

        // A cut that stops at x 100 ends in a round nose, not a square one: the
        // cell from x 102 to 104 and y 3.5 to 4 is only partly inside it.
        let stopped = cut(&at(-6.0, 1.9), &at(100.0, 1.9));
        assert_eq!(stopped.material_at([51, 27, 5]), Some(Material::Possible));

        // A ramp from z 3 at one end to z 1 at the other is not a level slot: the
        // cells it has not reached yet, low down near its start, must stay.
        let ramped = cut(&at(0.0, 3.0), &at(240.0, 1.0));
        let low_cell_at_start = ramped.material_at([1, 20, 4]).unwrap();
        assert_ne!(low_cell_at_start, Material::Empty);
    }
}

/// A turning table carries the cutter along an arc, so the straight line
/// between the ends of the move is not cut.
#[test]
fn a_turning_table_does_not_clear_the_chord_of_its_arc() {
    let machine = turning_mill();
    let tool = mill(3.0, 3.0);
    let far = solid(Vec3(900.0, 900.0, 900.0), Vec3(901.0, 901.0, 901.0));
    let mut setup = setup(&machine, &tool, &far);
    setup.rotary_workpieces = &[None];
    // In one piece the sweep's enclosure reaches every cell, the chord's too.
    setup.subdivisions = 1;
    let at = |c: f64| JointPose {
        linear_mm: [40.0, 0.0, -1.0],
        rotary_deg: vec![c],
    };
    // The tip goes from (20, 34.6) to (20, -34.6) through (40, 0) in the part.
    let plate = Stock::new(Vec3(0.0, -40.0, 0.0), Vec3(50.0, 40.0, 1.0), [50, 80, 1]).unwrap();
    let report = run(&setup, &plate, &at(-60.0), &at(60.0), 100.0, MoveKind::Cut);
    assert!(report.contacts.is_empty(), "{report:?}");
    let cut = report.next_stock.unwrap();
    let cell = |x: usize, y: usize| cut.material_at([x, y, 0]).unwrap();
    assert_eq!(cell(20, 74), Material::Empty, "the start of the arc is cut");
    assert_ne!(cell(20, 40), Material::Empty, "the chord is not");
}

#[test]
fn shared_head_rotation_cancels_without_inflating_head_mounted_body() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    // Body mounted on Head(1) (the B head rotary itself) beside the spindle nose at x = 11.4,
    // clearing the holder (radius 1.0 around x = 10.0) by 0.2 mm throughout any B rotation.
    let bodies = [Body {
        id: "head_probe",
        frame: BodyFrame::Head(1),
        min_mm: Vec3(11.2, -0.2, 2.0),
        max_mm: Vec3(11.6, 0.2, 3.0),
        allow_stock_contact: false,
    }];
    let setup = VerificationSetup {
        bodies: &bodies,
        subdivisions: 1,
        ..setup(&machine, &tool, &stock)
    };
    let start = joint(0.0, 0.0);
    let end = joint(0.0, 45.0);
    let report = run(&setup, &stock, &start, &end, 3.0, MoveKind::Traverse);
    assert!(
        report.contacts.is_empty() && report.limits.is_empty(),
        "shared head rotation should cancel cleanly: {report:?}"
    );
    assert!(report.next_stock.is_some());
}

#[test]
fn tall_spindle_nose_well_above_stock_clears_via_oriented_aabb() {
    let machine = Machine::new(declared_profile()).unwrap();
    let seg = |z0, r0, z1, r1| ToolSegment {
        profile: vec![
            ProfilePoint {
                z_mm: z0,
                radius_mm: r0,
            },
            ProfilePoint {
                z_mm: z1,
                radius_mm: r1,
            },
        ],
    };
    let tall_nose_tool = ToolAssembly::new(
        3.0,
        Cutter {
            segment: seg(0.0, 0.5, 1.4, 0.5),
            cutting_length_mm: 0.9,
        },
        seg(1.4, 0.4, 2.0, 0.4),
        seg(2.0, 1.0, 3.0, 1.0),
        seg(3.0, 0.8, 120.0, 0.8),
    )
    .unwrap();
    // Fine stock sitting below the tool tip; an isotropic tip ± 120 mm cube would cover the
    // entire stock grid, whereas an oriented AABB for the spindle nose starts at z >= 5.0.
    let stock = Stock::new(Vec3(0.0, -5.0, -5.0), Vec3(20.0, 5.0, 0.0), [32, 16, 8]).unwrap();
    let setup = setup(&machine, &tall_nose_tool, &stock);
    let mut start = joint(0.0, 0.0);
    start.linear_mm[2] = 2.0;
    let mut end = start.clone();
    end.linear_mm[0] = 5.0;
    let report = run(&setup, &stock, &start, &end, 2.0, MoveKind::Traverse);
    assert!(report.contacts.is_empty(), "{report:?}");
    assert!(report.next_stock.is_some());
}

#[test]
fn verification_session_in_place_matches_verify_move_and_rolls_back_on_finding() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = Stock::new(Vec3(8.0, -5.0, -5.0), Vec3(18.0, 5.0, 0.0), [16, 16, 8]).unwrap();
    let target = stock
        .box_on_grid(
            [Vec3(8.0, -5.0, -5.0), Vec3(18.0, 5.0, -3.0)],
            [Vec3(8.0, -5.0, -5.0), Vec3(18.0, 5.0, -3.0)],
        )
        .unwrap();
    let setup = VerificationSetup {
        cutting_limits: Some(CuttingLimits {
            max_feed_mm_min: 1000.0,
            max_plunge_mm_min: 500.0,
        }),
        subdivisions: 4,
        ..setup(&machine, &tool, &target)
    };
    let mut start = joint(0.0, 0.0);
    start.linear_mm = [1.0, 0.0, -0.5];
    let mut mid = start.clone();
    mid.linear_mm = [5.0, 0.0, -0.5];
    let mut gouge = mid.clone();
    gouge.linear_mm = [5.0, 0.0, -4.0];

    let cut1 = JointMove {
        start: &start,
        end: &mid,
        duration_s: 1.0,
        kind: MoveKind::Cut,
        mode: MotionMode::Feed,
    };
    let cut2_bad = JointMove {
        start: &mid,
        end: &gouge,
        duration_s: 1.0,
        kind: MoveKind::Cut,
        mode: MotionMode::Feed,
    };

    let ref_after_1 = setup.verify_move(cut1, &stock).unwrap().next_stock.unwrap();
    let ref_bad = setup.verify_move(cut2_bad, &ref_after_1).unwrap();
    assert!(!ref_bad.contacts.is_empty());

    let mut live = stock.clone();
    let mut session = setup.prepare().unwrap();
    let r1 = session.verify_move_in_place(cut1, &mut live).unwrap();
    assert!(r1.applied);
    assert_eq!(live.volume_bounds(), ref_after_1.volume_bounds());

    let vol_before_bad = live.volume_bounds();
    let r2 = session.verify_move_in_place(cut2_bad, &mut live).unwrap();
    assert!(!r2.applied);
    assert_eq!(r2.contacts, ref_bad.contacts);
    assert_eq!(live.volume_bounds(), vol_before_bad);
}

/// A traverse runs through one check whether or not a session holds it, so
/// both name the same contacts in the same order.
#[test]
fn a_blocked_traverse_reads_the_same_with_and_without_a_session() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    // The tool stands 3 mm deep in a blank, above a protected base it also
    // enters, so cutter and shank each meet the stock and the cutter the base.
    let stock = Stock::new(Vec3(8.0, -5.0, -2.0), Vec3(18.0, 5.0, 3.0), [20, 21, 10]).unwrap();
    let base = [Vec3(8.0, -5.0, -2.0), Vec3(18.0, 5.0, 0.75)];
    let target = stock.box_on_grid(base, base).unwrap();
    let setup = setup(&machine, &tool, &target);
    let start = joint(0.0, 0.0);
    let mut end = start.clone();
    end.linear_mm[0] = 1.0;
    let traverse = JointMove {
        start: &start,
        end: &end,
        duration_s: 10.0,
        kind: MoveKind::Traverse,
        mode: MotionMode::Feed,
    };
    let alone = setup.verify_move(traverse, &stock).unwrap();
    let mut live = stock.clone();
    let session = setup
        .prepare()
        .unwrap()
        .verify_move_in_place(traverse, &mut live)
        .unwrap();
    let met = |member, obstacle| has_tool_contact(&alone, member, obstacle, Evidence::Witnessed);
    assert!(met(ToolMember::Cutter, Obstacle::Stock));
    assert!(met(ToolMember::Shank, Obstacle::Stock));
    assert!(met(ToolMember::Cutter, Obstacle::Target));
    assert_eq!(alone.contacts, session.contacts);
}

/// A session's "part-frame bodies are clear of this stock" must not carry over
/// to a different stock with more material, even one cloned from the same blank.
#[test]
fn verification_session_does_not_reuse_stock_clearance_for_a_stock_with_more_material() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let original = Stock::new(Vec3(8.0, -5.0, -5.0), Vec3(18.0, 5.0, 0.0), [40, 40, 20]).unwrap();
    let target = original
        .box_on_grid(
            [Vec3(8.0, -5.0, -5.0), Vec3(18.0, 5.0, -4.0)],
            [Vec3(8.0, -5.0, -5.0), Vec3(18.0, 5.0, -4.0)],
        )
        .unwrap();
    // A small fixture inside one cell that a single plunge clears.
    let jaw_centre = Vec3(13.125, 0.125, -0.375);
    let bodies = [body("jaw", BodyFrame::Part, jaw_centre, 0.05)];
    let mut setup = setup(&machine, &tool, &target);
    setup.bodies = &bodies;
    let pocketed = original
        .cut_at(
            &tool,
            harness_kinematics::ToolPose {
                tip_mm: Vec3(13.125, 0.125, -1.0),
                axis: Vec3(0.0, 0.0, 1.0),
            },
        )
        .unwrap();
    // A traverse well above the stock, so only the fixture can touch it.
    let mut start = joint(0.0, 0.0);
    start.linear_mm[2] = 20.0;
    let mut end = start.clone();
    end.linear_mm[0] = 5.0;
    let traverse = JointMove {
        start: &start,
        end: &end,
        duration_s: 2.0,
        kind: MoveKind::Traverse,
        mode: MotionMode::Feed,
    };
    let jaw_hits_stock = |contacts: &[harness_kinematics::verify::Contact]| {
        contacts
            .iter()
            .any(|c| c.obstacle == Obstacle::Stock && c.moving_body.as_deref() == Some("jaw"))
    };
    assert!(setup
        .verify_move(traverse, &pocketed)
        .unwrap()
        .contacts
        .is_empty());
    assert!(jaw_hits_stock(
        &setup.verify_move(traverse, &original).unwrap().contacts
    ));

    let mut session = setup.prepare().unwrap();
    let mut live = pocketed.clone();
    let report = session.verify_move_in_place(traverse, &mut live).unwrap();
    assert!(report.applied && report.contacts.is_empty(), "{report:?}");
    let mut unpocketed = original.clone();
    let report = session
        .verify_move_in_place(traverse, &mut unpocketed)
        .unwrap();
    assert!(!report.applied);
    assert!(jaw_hits_stock(&report.contacts), "{report:?}");
    // The pocketed stock itself (not a clone) must also not lend its clearance.
    let mut session = setup.prepare().unwrap();
    let mut pocketed = pocketed;
    assert!(
        session
            .verify_move_in_place(traverse, &mut pocketed)
            .unwrap()
            .applied
    );
    let mut original = original;
    let report = session
        .verify_move_in_place(traverse, &mut original)
        .unwrap();
    assert!(jaw_hits_stock(&report.contacts), "{report:?}");
}

/// A rapid whose axes each move at their own rate may pass anywhere in the
/// box between its ends. A post off the straight line, in that box, is
/// missed by the straight-line check and caught by the box check; one at an
/// end is witnessed.
#[test]
fn an_uncoordinated_rapid_is_checked_over_the_whole_box_its_joints_span() {
    let machine = Machine::new(declared_profile()).unwrap();
    let tool = tool();
    let stock = remote_grid();
    let start = joint(0.0, 0.0);
    let mut end = joint(0.0, 0.0);
    end.linear_mm = [30.0, 30.0, 0.0];
    let rapid = JointMove {
        start: &start,
        end: &end,
        duration_s: 10.0,
        kind: MoveKind::Traverse,
        mode: MotionMode::Rapid,
    };
    // The tip runs from (10, 0, 0) to (40, 30, 0) in the part frame. The
    // straight line passes (38, 28, 0); the post stands at (38, 2, 1).
    let corner = [body("post", BodyFrame::Part, Vec3(38.0, 2.0, 1.0), 1.0)];
    let mut on_corner = setup(&machine, &tool, &stock);
    on_corner.bodies = &corner;
    let mut live = stock.clone();
    let line = on_corner
        .prepare()
        .unwrap()
        .verify_move_in_place(rapid, &mut live)
        .unwrap();
    assert!(line.applied && line.contacts.is_empty(), "{line:?}");
    let boxed = on_corner
        .prepare()
        .unwrap()
        .verify_box_move_in_place(rapid, &mut live)
        .unwrap();
    assert!(!boxed.applied);
    assert!(boxed.limits.is_empty(), "{boxed:?}");
    let post = Obstacle::Body("post".into());
    assert!(
        boxed
            .contacts
            .iter()
            .all(|c| c.obstacle == post && c.evidence == Evidence::Possible),
        "{boxed:?}"
    );
    assert!(!boxed.contacts.is_empty());

    // A post at the end of the move is hit whatever the path: witnessed.
    let at_end = [body("post", BodyFrame::Part, Vec3(40.0, 30.0, 1.0), 1.0)];
    let mut ending = setup(&machine, &tool, &stock);
    ending.bodies = &at_end;
    let report = ending
        .prepare()
        .unwrap()
        .verify_box_move_in_place(rapid, &mut live)
        .unwrap();
    assert!(report
        .contacts
        .iter()
        .any(|c| c.obstacle == post && c.evidence == Evidence::Witnessed));

    // Along one axis the box is the line, and both checks agree.
    let mut along_x = joint(0.0, 0.0);
    along_x.linear_mm = [30.0, 0.0, 0.0];
    let single = JointMove {
        end: &along_x,
        ..rapid
    };
    let clear = on_corner
        .prepare()
        .unwrap()
        .verify_box_move_in_place(single, &mut live)
        .unwrap();
    let straight = on_corner
        .prepare()
        .unwrap()
        .verify_move_in_place(single, &mut live)
        .unwrap();
    let found = |report: &InPlaceMoveReport| -> Vec<(Option<ToolMember>, Evidence)> {
        report
            .contacts
            .iter()
            .map(|c| (c.tool_member, c.evidence))
            .collect()
    };
    assert_eq!(found(&clear), found(&straight));
    assert!(!clear.contacts.is_empty(), "the post is beside the X line");

    // A feed move or a cut is not a rapid.
    let mut session = on_corner.prepare().unwrap();
    for (kind, mode) in [
        (MoveKind::Traverse, MotionMode::Feed),
        (MoveKind::Cut, MotionMode::Rapid),
    ] {
        let movement = JointMove {
            kind,
            mode,
            ..rapid
        };
        assert_eq!(
            session
                .verify_box_move_in_place(movement, &mut live)
                .unwrap_err(),
            VerificationError::BoxMove
        );
    }
}
