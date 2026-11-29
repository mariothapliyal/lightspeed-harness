#![allow(clippy::unwrap_used, clippy::panic)]

use harness_kinematics::{
    stock::Stock,
    verify::{
        Body, BodyFrame, Evidence, JointMove, LimitFinding, MoveKind, MoveReport, Obstacle,
        TargetDifference, ToolMember, VerificationError, VerificationSetup,
    },
    Cutter, JointPose, Machine, MachineProfile, ProfilePoint, RotaryEnvelope, RotaryKind,
    RotaryLoad, Side, ToolAssembly, ToolSegment, Vec3, WorkOffset, Workpiece, WorkpieceViolation,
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
