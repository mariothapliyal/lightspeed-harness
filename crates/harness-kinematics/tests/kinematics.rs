#![allow(clippy::unwrap_used)]

use harness_kinematics::{
    Branch, ControlPoint, Cutter, InverseOptions, InverseResult, JointDelta, JointPose, Layout,
    LinearAxis, Machine, MachineProfile, NearestError, ProfileError, ProfilePoint, RotaryAxis,
    RotaryEnvelope, RotaryKind, RotaryLoad, Side, SolveError, StepLimits, ToolAssembly, ToolError,
    ToolPose, ToolSegment, ToolSettings, Travel, Vec3, WorkOffset, WorkOffsetError, Workpiece,
    WorkpieceError, WorkpieceViolation,
};

const X: Vec3 = Vec3(1.0, 0.0, 0.0);
const Y: Vec3 = Vec3(0.0, 1.0, 0.0);
const Z: Vec3 = Vec3(0.0, 0.0, 1.0);
const IDENTITY: WorkOffset = WorkOffset::identity();

fn segment(start: f64, end: f64, radius: f64) -> ToolSegment {
    ToolSegment {
        profile: vec![
            ProfilePoint {
                z_mm: start,
                radius_mm: radius,
            },
            ProfilePoint {
                z_mm: end,
                radius_mm: radius,
            },
        ],
    }
}

fn segments() -> [ToolSegment; 4] {
    [
        segment(0.0, 12.0, 3.0),
        segment(12.0, 31.0, 5.0),
        segment(31.0, 65.0, 13.0),
        segment(65.0, 86.0, 19.0),
    ]
}

fn tool() -> ToolAssembly {
    let [cutter, shank, holder, nose] = segments();
    ToolAssembly::new(65.0, cutter_with_length(cutter, 8.0), shank, holder, nose).unwrap()
}

fn cutter_with_length(segment: ToolSegment, cutting_length_mm: f64) -> Cutter {
    Cutter {
        segment,
        cutting_length_mm,
    }
}

fn travel(min: f64, max: f64) -> Travel {
    Travel {
        min,
        max,
        margin: 0.0,
    }
}

fn wide_steps(previous: &JointPose) -> StepLimits {
    StepLimits {
        linear_mm: [1e6; 3],
        rotary_deg: vec![1e6; previous.rotary_deg.len()],
    }
}

fn profile(sides: &[Side]) -> MachineProfile {
    MachineProfile {
        linear: [
            LinearAxis {
                name: "X".into(),
                side: Side::Head,
                direction: X,
                travel_mm: travel(-42.0, 55.0),
                max_rate: None,
                max_accel: None,
            },
            LinearAxis {
                name: "Y".into(),
                side: Side::Head,
                direction: Vec3(0.6, 0.8, 0.0),
                travel_mm: travel(-31.0, 46.0),
                max_rate: None,
                max_accel: None,
            },
            LinearAxis {
                name: "Z".into(),
                side: Side::Head,
                direction: Vec3(0.0, 0.6, 0.8),
                travel_mm: travel(-18.0, 93.0),
                max_rate: None,
                max_accel: None,
            },
        ],
        rotary: [
            RotaryAxis {
                name: "A".into(),
                side: Side::Head,
                kind: RotaryKind::Bounded,
                direction: Vec3(0.6, 0.0, 0.8),
                pivot_mm: Vec3(17.0, -14.0, 23.0),
                travel_deg: travel(-450.0, 450.0),
                max_rate: None,
                max_accel: None,
                load: None,
            },
            RotaryAxis {
                name: "B".into(),
                side: Side::Head,
                kind: RotaryKind::Bounded,
                direction: Vec3(0.0, 0.8, 0.6),
                pivot_mm: Vec3(-25.0, 15.0, 11.0),
                travel_deg: travel(-215.0, 375.0),
                max_rate: None,
                max_accel: None,
                load: None,
            },
        ]
        .into_iter()
        .zip(sides)
        .map(|(mut axis, &side)| {
            axis.side = side;
            axis
        })
        .collect(),
        spindle_nose_mm: Vec3(-13.0, 9.0, 112.0),
        tool_axis: Vec3(0.0, -0.6, 0.8),
        pole_cone_deg: (sides.len() == 2).then_some(6.0),
    }
}

fn assert_vec(actual: Vec3, expected: Vec3) {
    assert!(
        (actual - expected).norm() <= 1e-9,
        "{actual:?} != {expected:?}"
    );
}

fn sweep(sides: &[Side], layout: Layout) {
    let offset = WorkOffset {
        origin_mm: Vec3(0.5, -24.0, 11.0),
        x_axis: Vec3(0.6, 0.8, 0.0),
        z_axis: Vec3(-0.48, 0.36, 0.8),
    };
    for offset in [IDENTITY, offset] {
        sweep_in_offset(sides, layout, &offset);
    }
}

fn sweep_in_offset(sides: &[Side], layout: Layout, offset: &WorkOffset) {
    let tool = tool();
    let machine = Machine::new(profile(sides)).unwrap();
    assert_eq!(machine.layout(), layout);
    let samples = machine.profile().linear.each_ref().map(|axis| {
        let Travel { min, max, .. } = axis.travel_mm;
        [min, (min + max) / 2.0, max]
    });
    let first: &[f64] = if sides.is_empty() {
        &[0.0]
    } else {
        &[
            -450.0, -360.001, -359.999, -180.0, -90.0, 0.0, 90.0, 180.0, 359.999, 360.001, 450.0,
        ]
    };
    let second: &[f64] = if sides.len() < 2 {
        &[0.0]
    } else {
        &[
            -215.0, -180.0, -90.0, 0.0, 90.0, 180.0, 270.0, 359.999, 360.001, 375.0,
        ]
    };
    for x in samples[0] {
        for y in samples[1] {
            for z in samples[2] {
                for &a in first {
                    for &b in second {
                        let start = JointPose {
                            linear_mm: [x, y, z],
                            rotary_deg: [a, b].into_iter().take(sides.len()).collect(),
                        };
                        let target = machine.forward(&start, &tool, offset).unwrap();
                        let inverse = machine
                            .inverse(target, &tool, offset, InverseOptions::default())
                            .unwrap();
                        assert!(
                            inverse.solutions.iter().any(|solution| {
                                solution
                                    .pose
                                    .linear_mm
                                    .iter()
                                    .zip(start.linear_mm)
                                    .all(|(p, q)| (p - q).abs() < 1e-9)
                                    && solution
                                        .pose
                                        .rotary_deg
                                        .iter()
                                        .zip(&start.rotary_deg)
                                        .all(|(p, q)| (p - q).abs() < 1e-8)
                            }),
                            "{layout:?} at {start:?}: {inverse:?}",
                        );
                        for solution in inverse.solutions {
                            let actual = machine.forward(&solution.pose, &tool, offset).unwrap();
                            assert_vec(actual.tip_mm, target.tip_mm);
                            assert_vec(actual.axis, target.axis);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn three_axis_round_trip() {
    sweep(&[], Layout::ThreeAxis);
}

#[test]
fn four_axis_round_trip() {
    sweep(&[Side::Table], Layout::FourAxis(Side::Table));
    sweep(&[Side::Head], Layout::FourAxis(Side::Head));
}

#[test]
fn table_table_round_trip() {
    sweep(&[Side::Table, Side::Table], Layout::TableTable);
}

#[test]
fn head_table_round_trip() {
    sweep(&[Side::Head, Side::Table], Layout::HeadTable);
    sweep(&[Side::Table, Side::Head], Layout::HeadTable);
}

#[test]
fn head_head_round_trip() {
    sweep(&[Side::Head, Side::Head], Layout::HeadHead);
}

#[test]
fn forward_respects_pivots_chain_order_and_table_sign() {
    let tool = tool();
    let cases = [
        ([Side::Head, Side::Head], Vec3(9.0, -1.0, 12.0), X),
        ([Side::Table, Side::Table], Vec3(15.0, 12.0, 5.0), Y),
        ([Side::Table, Side::Head], Vec3(9.0, 10.0, -5.0), X),
    ];
    for (sides, expected_tip, expected_axis) in cases {
        let mut profile = profile(&sides);
        profile.linear[1].direction = Y;
        profile.linear[2].direction = Z;
        profile.rotary[0].direction = X;
        profile.rotary[0].pivot_mm = Vec3(1.0, 2.0, 3.0);
        profile.rotary[1].direction = Y;
        profile.rotary[1].pivot_mm = Vec3(4.0, 5.0, 6.0);
        profile.tool_axis = Z;
        profile.spindle_nose_mm = Vec3(2.0, 8.0, 75.0);
        let machine = Machine::new(profile).unwrap();
        let pose = JointPose {
            linear_mm: [1.0, 2.0, 3.0],
            rotary_deg: vec![90.0, 90.0],
        };
        let target = machine.forward(&pose, &tool, &IDENTITY).unwrap();
        assert_vec(target.tip_mm, expected_tip);
        assert_vec(target.axis, expected_axis);
    }
}

#[test]
fn singularity_resolves_free_angle_and_flags_nearby_targets() {
    let mut profile = profile(&[Side::Head, Side::Head]);
    profile.rotary[0].direction = Z;
    profile.rotary[1].direction = Y;
    profile.tool_axis = Z;
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let pose = JointPose {
        linear_mm: [1.0, 2.0, 3.0],
        rotary_deg: vec![388.0, 0.0],
    };
    let target = machine.forward(&pose, &tool, &IDENTITY).unwrap();
    let options = InverseOptions {
        near: Some(&pose),
        ..InverseOptions::default()
    };
    let inverse = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert!(inverse.singular);
    let solution = machine
        .choose_nearest(&inverse, &pose, &wide_steps(&pose))
        .unwrap();
    assert_eq!(solution.pose.rotary_deg[0], 388.0);
    assert_vec(
        machine
            .forward(&solution.pose, &tool, &IDENTITY)
            .unwrap()
            .tip_mm,
        target.tip_mm,
    );

    let home_target = machine
        .forward(
            &JointPose {
                rotary_deg: vec![0.0, 0.0],
                ..pose.clone()
            },
            &tool,
            &IDENTITY,
        )
        .unwrap();
    let default = machine
        .inverse(home_target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert!(default
        .solutions
        .iter()
        .all(|s| s.pose.rotary_deg[0] == 0.0));

    let nearby = JointPose {
        rotary_deg: vec![388.0, 0.000_01],
        ..pose.clone()
    };
    let target = machine.forward(&nearby, &tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(
            target,
            &tool,
            &IDENTITY,
            InverseOptions {
                singularity_tolerance: 1e-6,
                ..options
            },
        )
        .unwrap();
    assert!(inverse.singular);
    assert!(!inverse.solutions.is_empty());
    for solution in inverse.solutions {
        assert_vec(
            machine
                .forward(&solution.pose, &tool, &IDENTITY)
                .unwrap()
                .axis,
            target.axis,
        );
    }
}

#[test]
fn machining_pole_warning_distinguishes_large_swings_from_numeric_singularity() {
    let machine = Machine::new(reviewer_ac_profile()).unwrap();
    let tool = qa_tool();
    for tilt in [5.0, 0.1, 0.001, 10.0] {
        let mut solutions = Vec::new();
        for (c, y) in [(0.0, 0.0), (90.0, 0.1)] {
            let reference = JointPose {
                linear_mm: [0.0; 3],
                rotary_deg: vec![tilt, c],
            };
            let rounded = machine.forward(&reference, &tool, &IDENTITY).unwrap();
            let target = ToolPose {
                tip_mm: Vec3(50.0, y, 0.0),
                ..rounded
            };
            let result = machine
                .inverse(target, &tool, &IDENTITY, InverseOptions::default())
                .unwrap();
            assert_eq!(result.near_pole, tilt <= 6.0, "tilt {tilt}");
            assert!(!result.singular, "tilt {tilt}");
            let solution = result
                .solutions
                .into_iter()
                .find(|solution| {
                    (solution.pose.rotary_deg[0] - tilt).abs() < 1e-8
                        && (solution.pose.rotary_deg[1] - c).abs() < 1e-8
                })
                .unwrap();
            assert!((solution.pole_angle_deg.unwrap() - tilt).abs() < 1e-8);
            solutions.push(solution);
        }
        let motion = solutions[1].delta(&solutions[0].pose).unwrap();
        assert!((motion.rotary_deg[1].abs() - 90.0).abs() < 1e-8);
        assert!(motion.linear_mm[..2]
            .iter()
            .all(|delta| (delta.abs() - 50.0).abs() < 1.0));
    }
}

#[test]
fn machining_pole_warning_includes_the_declared_cone_boundary() {
    let machine = Machine::new(reviewer_ac_profile()).unwrap();
    let tool = qa_tool();
    for (tilt, warned) in [(6.0, true), (6.000_001, false)] {
        let pose = JointPose {
            linear_mm: [0.0; 3],
            rotary_deg: vec![tilt, 90.0],
        };
        let target = machine.forward(&pose, &tool, &IDENTITY).unwrap();
        let result = machine
            .inverse(target, &tool, &IDENTITY, InverseOptions::default())
            .unwrap();
        assert_eq!(result.near_pole, warned, "tilt {tilt}: {result:?}");
        assert!(!result.singular);
    }
}

#[test]
fn nearest_refuses_reviewer_branch_flip_and_checks_linear_motion() {
    let machine = Machine::new(reviewer_ac_profile()).unwrap();
    let tool = qa_tool();
    let first = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![-45.0, 179.0],
    };
    let axis_at = |c| {
        machine
            .forward(
                &JointPose {
                    rotary_deg: vec![-45.0, c],
                    ..first.clone()
                },
                &tool,
                &IDENTITY,
            )
            .unwrap()
            .axis
    };
    let initial = machine
        .inverse(
            ToolPose {
                tip_mm: Vec3(50.0, 0.0, 0.0),
                axis: axis_at(179.0),
            },
            &tool,
            &IDENTITY,
            InverseOptions::default(),
        )
        .unwrap();
    let previous = &initial
        .solutions
        .iter()
        .find(|solution| (solution.pose.rotary_deg[1] - 179.0).abs() < 1e-8)
        .unwrap()
        .pose;
    let limits = StepLimits {
        linear_mm: [10.0; 3],
        rotary_deg: vec![10.0; 2],
    };
    for (c, expected) in [(181.0, -178.0), (182.0, -177.0)] {
        let target = ToolPose {
            tip_mm: Vec3(50.0, 0.1, 0.0),
            axis: axis_at(c),
        };
        let next = machine
            .inverse(target, &tool, &IDENTITY, InverseOptions::default())
            .unwrap();
        let flipped = next
            .solutions
            .iter()
            .find(|solution| (solution.pose.rotary_deg[0] - 45.0).abs() < 1e-8)
            .unwrap();
        let motion = flipped.delta(previous).unwrap();
        assert!((motion.rotary_deg[0] - 90.0).abs() < 1e-8);
        assert!(motion.linear_mm[0].abs() > 97.0);
        assert!(matches!(machine.choose_nearest(&next, previous, &limits),
            Err(NearestError::StepExceeded { axis, delta, limit }) if axis == "C" && (delta - expected).abs() < 1e-8 && limit == 10.0
        ));
    }

    let straight = Machine::new(qa_profile(&[])).unwrap();
    let origin = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![],
    };
    let moved = JointPose {
        linear_mm: [5.0, 0.0, 0.0],
        rotary_deg: vec![],
    };
    let target = straight.forward(&moved, &tool, &IDENTITY).unwrap();
    let next = straight
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    let limits = StepLimits {
        linear_mm: [1.0; 3],
        rotary_deg: vec![],
    };
    assert_eq!(
        straight.choose_nearest(&next, &origin, &limits),
        Err(NearestError::StepExceeded {
            axis: "X".into(),
            delta: 5.0,
            limit: 1.0
        })
    );
    assert_eq!(
        straight.choose_nearest(&InverseResult::default(), &origin, &limits),
        Err(NearestError::NoSolution)
    );
    let invalid = StepLimits {
        linear_mm: [0.0; 3],
        ..limits
    };
    assert_eq!(
        straight.choose_nearest(&next, &origin, &invalid),
        Err(NearestError::StepLimits)
    );
}

fn reviewer_ac_profile() -> MachineProfile {
    let mut profile = qa_profile(&[Side::Table, Side::Table]);
    for axis in &mut profile.linear {
        axis.travel_mm = travel(-200.0, 200.0);
    }
    profile.rotary[0].direction = X;
    profile.rotary[0].pivot_mm = Vec3::default();
    profile.rotary[0].travel_deg = travel(-120.0, 120.0);
    profile.rotary[1].name = "C".into();
    profile.rotary[1].direction = Z;
    profile.rotary[1].pivot_mm = Vec3::default();
    profile.rotary[1].travel_deg = travel(-180.0, 180.0);
    profile
}

#[test]
fn validates_that_only_two_rotary_profiles_declare_a_pole_cone() {
    for cone in [None, Some(0.0), Some(90.0), Some(f64::NAN)] {
        let mut profile = reviewer_ac_profile();
        profile.pole_cone_deg = cone;
        assert_eq!(profile.validate(), Err(ProfileError::PoleCone));
    }
    let mut single = profile(&[Side::Head]);
    single.pole_cone_deg = Some(6.0);
    assert_eq!(single.validate(), Err(ProfileError::PoleCone));
}

#[test]
fn continuous_rotary_returns_only_the_winding_near_the_reference() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = X;
    profile.rotary[0].kind = RotaryKind::Continuous;
    profile.rotary[0].travel_deg = travel(-1_000_000.0, 1_000_000.0);
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![1_800_030.0],
    };
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let canonical = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert_eq!(canonical.solutions.len(), 1);
    assert!((canonical.solutions[0].pose.rotary_deg[0] - 30.0).abs() < 1e-9);
    assert!(!canonical.near_pole);
    assert_eq!(canonical.solutions[0].pole_angle_deg, None);

    let near = JointPose {
        rotary_deg: vec![1_800_029.0],
        ..start.clone()
    };
    let options = InverseOptions {
        near: Some(&near),
        ..InverseOptions::default()
    };
    let wound = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert_eq!(wound.solutions.len(), 1);
    assert_eq!(wound.solutions[0].pose.rotary_deg, start.rotary_deg);
    assert!(wound.rejected.is_empty());

    let half_turn = JointPose {
        rotary_deg: vec![-180.0],
        ..start
    };
    let target = machine.forward(&half_turn, &tool, &IDENTITY).unwrap();
    let result = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert_eq!(result.solutions[0].pose.rotary_deg, [180.0]);
}

#[test]
fn qa_continuous_inner_near_tangent_at_linear_corner() {
    let machine = Machine::new(continuous_inner_qa_profile()).unwrap();
    let tool = continuous_qa_tool();
    let start = JointPose {
        linear_mm: [-60.0; 3],
        rotary_deg: vec![20.0, 1.5e-6],
    };
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let options = InverseOptions {
        near: Some(&start),
        ..InverseOptions::default()
    };
    let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert!(!ik.solutions.is_empty(), "{ik:?}");
    assert!(ik.solutions.iter().any(|solution| {
        (solution.pose.rotary_deg[0] - 20.0).abs() < 1e-9
            && solution.pose.rotary_deg[1] == 1.5e-6
            && solution
                .pose
                .linear_mm
                .iter()
                .all(|q| (*q + 60.0).abs() < 1e-9)
    }));
}

fn continuous_inner_qa_profile() -> MachineProfile {
    let mut profile = qa_profile(&[Side::Head, Side::Head]);
    profile.rotary[0].direction = Z;
    profile.rotary[0].travel_deg = travel(19.0, 21.0);
    profile.rotary[1].direction = X;
    profile.rotary[1].pivot_mm = Vec3(-2.0, 1.0, 7.0);
    profile.rotary[1].kind = RotaryKind::Continuous;
    profile.rotary[1].travel_deg = travel(1.5e-6, 2e-6);
    profile.tool_axis = Vec3(0.6, 0.0, 0.8);
    profile
}

#[test]
fn continuous_tangent_keeps_one_verified_solution_per_bounded_turn() {
    let tool = continuous_qa_tool();
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![20.0, 1.5e-6],
    };
    for (max, turns) in [(21.0, 1), (381.0, 2)] {
        let mut profile = continuous_inner_qa_profile();
        profile.rotary[0].travel_deg.max = max;
        let machine = Machine::new(profile).unwrap();
        let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
        let snapped = machine
            .inverse(target, &tool, &IDENTITY, InverseOptions::default())
            .unwrap();
        assert_eq!(snapped.solutions.len(), turns);
        assert!(snapped
            .solutions
            .iter()
            .all(|solution| solution.pose.rotary_deg[1].abs() < 1e-9));
        let near = JointPose {
            rotary_deg: vec![max - 1.0, start.rotary_deg[1]],
            ..start.clone()
        };
        let options = InverseOptions {
            near: Some(&near),
            ..InverseOptions::default()
        };
        let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
        assert_eq!(ik.solutions.len(), turns, "{ik:?}");
        for (turn, solution) in (0..).zip(ik.solutions) {
            assert_eq!(solution.pose.rotary_deg[1], start.rotary_deg[1]);
            assert!((solution.pose.rotary_deg[0] - (20.0 + 360.0 * f64::from(turn))).abs() < 1e-9);
        }
    }
}

#[test]
fn continuous_tangent_preserves_a_pose_that_fits_every_step_limit() {
    let machine = Machine::new(continuous_inner_qa_profile()).unwrap();
    let tool = continuous_qa_tool();
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![20.0, 1.5e-6],
    };
    let previous = JointPose {
        rotary_deg: vec![19.999_998, 1.5e-6],
        ..start.clone()
    };
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let options = InverseOptions {
        near: Some(&previous),
        ..InverseOptions::default()
    };
    let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    let limits = StepLimits {
        linear_mm: [1.0; 3],
        rotary_deg: vec![1e-7, 2e-6],
    };
    let selected = machine.choose_nearest(&ik, &previous, &limits).unwrap();
    assert!((selected.pose.rotary_deg[0] - previous.rotary_deg[0]).abs() < 1e-9);
    assert!(selected.pose.rotary_deg[1].abs() < 1e-9);
    let actual = machine.forward(&selected.pose, &tool, &IDENTITY).unwrap();
    assert_vec(actual.tip_mm, target.tip_mm);
    assert_vec(actual.axis, target.axis);
}

#[test]
fn continuous_tangent_corrects_the_outer_angle_when_winding_rounds_to_near() {
    let mut profile = continuous_inner_qa_profile();
    let tilt = 1.5e-6_f64.to_radians();
    profile.tool_axis = Vec3(0.6, 0.8 * tilt.sin(), 0.8 * tilt.cos());
    profile.rotary[0].travel_deg.max = 20.0;
    let machine = Machine::new(profile).unwrap();
    let tool = continuous_qa_tool();
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![20.0, 36_000_000_000.0],
    };
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let options = InverseOptions {
        near: Some(&start),
        ..InverseOptions::default()
    };
    let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert!(
        ik.solutions.iter().any(|solution| {
            (solution.pose.rotary_deg[0] - 20.0).abs() < 1e-9
                && solution.pose.rotary_deg[1] == start.rotary_deg[1]
        }),
        "{ik:?}"
    );
}

#[test]
fn continuous_winding_preserves_a_short_move_when_the_nearest_pose_verifies() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = X;
    profile.rotary[0].kind = RotaryKind::Continuous;
    let machine = Machine::new(profile).unwrap();
    let tool = continuous_qa_tool();
    let previous = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![360_000_000.3],
    };
    let target_pose = JointPose {
        rotary_deg: vec![0.42],
        ..previous.clone()
    };
    let target = machine.forward(&target_pose, &tool, &IDENTITY).unwrap();
    let options = InverseOptions {
        near: Some(&previous),
        ..InverseOptions::default()
    };
    let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    let limits = StepLimits {
        linear_mm: [1.0; 3],
        rotary_deg: vec![1.0],
    };
    let selected = machine.choose_nearest(&ik, &previous, &limits).unwrap();
    assert_eq!(selected.pose.rotary_deg, [360_000_000.42]);
    assert_eq!(ik.solutions.len(), 1);
    let actual = machine.forward(&selected.pose, &tool, &IDENTITY).unwrap();
    assert_vec(actual.tip_mm, target.tip_mm);
    assert_vec(actual.axis, target.axis);
}

#[test]
fn qa_continuous_winding_precision_near_a_large_reference() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = X;
    profile.rotary[0].kind = RotaryKind::Continuous;
    profile.rotary[0].travel_deg = travel(-437.0, 443.0);
    let machine = Machine::new(profile).unwrap();
    let tool = continuous_qa_tool();
    for (wound, reference) in [
        (536_870_792.000_000_06, 536_871_152.0),
        (1e18 + 128.0, 1e18 + 512.0),
    ] {
        let start = JointPose {
            linear_mm: [0.0; 3],
            rotary_deg: vec![wound],
        };
        let near = JointPose {
            rotary_deg: vec![reference],
            ..start.clone()
        };
        let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
        let options = InverseOptions {
            near: Some(&near),
            ..InverseOptions::default()
        };
        let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
        assert!(!ik.solutions.is_empty(), "{ik:?}");
        assert_eq!(ik.solutions.len(), 1);
        assert_eq!(ik.solutions[0].pose.rotary_deg, [wound]);
        let actual = machine
            .forward(&ik.solutions[0].pose, &tool, &IDENTITY)
            .unwrap();
        assert_vec(actual.tip_mm, target.tip_mm);
        assert_vec(actual.axis, target.axis);
    }
}

#[test]
fn qa_continuous_rounded_winding_falls_back_at_linear_limit() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = X;
    profile.rotary[0].kind = RotaryKind::Continuous;
    profile.rotary[0].travel_deg = travel(-437.0, 443.0);
    profile.spindle_nose_mm = Vec3(4.0, 5.0, 233.0);
    let tool = continuous_qa_tool();
    let start = JointPose {
        linear_mm: [0.0, -60.0, 0.0],
        rotary_deg: vec![0.37],
    };
    let near = JointPose {
        rotary_deg: vec![11_520_000.3],
        ..start.clone()
    };
    let machine = Machine::new(profile.clone()).unwrap();
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let principal = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert_eq!(principal.solutions[0].pose, start);
    let options = InverseOptions {
        near: Some(&near),
        ..InverseOptions::default()
    };
    profile.linear[1].travel_mm.min = -60.01;
    let wider = Machine::new(profile).unwrap();
    let rounded = wider.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert_eq!(rounded.solutions[0].pose.rotary_deg, [11_520_000.37]);
    assert!(rounded.solutions[0].pose.linear_mm[1] < -60.0);

    let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert!(!ik.solutions.is_empty(), "{ik:?}");
    assert_eq!(ik.solutions.len(), 1);
    let pose = &ik.solutions[0].pose;
    assert!(pose.linear_mm[1] >= -60.0);
    assert!(pose.rotary_deg[0] < 11_520_000.37);
    let actual = machine.forward(pose, &tool, &IDENTITY).unwrap();
    assert!((actual.tip_mm - target.tip_mm).norm() <= options.tip_tolerance_mm);
    assert!((actual.axis - target.axis).norm() <= options.axis_tolerance);
}

fn continuous_qa_tool() -> ToolAssembly {
    ToolAssembly::new(
        20.0,
        cutter_with_length(segment(0.0, 5.0, 1.0), 3.0),
        segment(5.0, 10.0, 2.0),
        segment(10.0, 20.0, 3.0),
        segment(20.0, 25.0, 4.0),
    )
    .unwrap()
}

#[test]
fn continuous_rotary_round_trips_across_layouts_and_linear_boundaries() {
    let tool = continuous_qa_tool();
    for sides in [
        &[Side::Head][..],
        &[Side::Table],
        &[Side::Head, Side::Head],
        &[Side::Head, Side::Table],
        &[Side::Table, Side::Head],
        &[Side::Table, Side::Table],
    ] {
        for mask in 1..(1 << sides.len()) {
            let mut profile = qa_profile(sides);
            profile.rotary[0].direction = Z;
            profile.tool_axis = Vec3(0.6, 0.0, 0.8);
            if let Some(second) = profile.rotary.get_mut(1) {
                second.direction = X;
                second.pivot_mm = Vec3(-2.0, 1.0, 7.0);
            }
            for (i, rotary) in profile.rotary.iter_mut().enumerate() {
                if mask & (1 << i) != 0 {
                    rotary.kind = RotaryKind::Continuous;
                }
            }
            let machine = Machine::new(profile).unwrap();
            let angles = |i: usize| match machine.profile().rotary.get(i) {
                Some(rotary) if rotary.kind == RotaryKind::Continuous => vec![
                    -36_000_000_000.37,
                    -1_800_030.0,
                    -1_000_000.37,
                    -1_000.37,
                    -720.5,
                    -180.0,
                    -73.0,
                    20.0,
                    137.0,
                    180.0,
                    720.5,
                    1_000.37,
                    1_000_000.37,
                    1_800_030.0,
                    36_000_000_000.37,
                ],
                Some(_) => vec![-123.0, -19.0, 20.0, 132.0],
                None => vec![0.0],
            };
            let verify = |start: &JointPose, with_principal: bool| {
                let target = machine.forward(start, &tool, &IDENTITY).unwrap();
                for near in [None, Some(start)]
                    .into_iter()
                    .filter(|near| with_principal || near.is_some())
                {
                    let options = InverseOptions {
                        near,
                        ..InverseOptions::default()
                    };
                    let ik = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
                    assert!(
                        !ik.solutions.is_empty(),
                        "{sides:?}, {mask}, {start:?}, {ik:?}"
                    );
                    if near.is_some() {
                        assert!(
                            ik.solutions.iter().any(|solution| {
                                solution
                                    .pose
                                    .rotary_deg
                                    .iter()
                                    .zip(&start.rotary_deg)
                                    .all(|(a, b)| (a - b).abs() < 1e-8)
                                    && solution
                                        .pose
                                        .linear_mm
                                        .iter()
                                        .zip(start.linear_mm)
                                        .all(|(a, b)| (a - b).abs() < 1e-9)
                            }),
                            "{sides:?}, {mask}, {start:?}, {ik:?}"
                        );
                    }
                    for solution in ik.solutions {
                        let actual = machine.forward(&solution.pose, &tool, &IDENTITY).unwrap();
                        assert_vec(actual.tip_mm, target.tip_mm);
                        assert_vec(actual.axis, target.axis);
                    }
                }
            };
            for a in angles(0) {
                for b in angles(1) {
                    let center = [2.0, -3.0, 5.0];
                    let faces = (0..3).flat_map(|axis| {
                        [-60.0, 60.0].map(move |limit| {
                            let mut point = center;
                            point[axis] = limit;
                            point
                        })
                    });
                    for linear_mm in [[-60.0; 3], [60.0; 3], center].into_iter().chain(faces) {
                        verify(
                            &JointPose {
                                linear_mm,
                                rotary_deg: [a, b][..sides.len()].to_vec(),
                            },
                            true,
                        );
                    }
                }
            }
            if sides == [Side::Head, Side::Head] && mask & 2 != 0 {
                for inner in [1.5e-6, -1.5e-6, 720.0 + 1.5e-6] {
                    verify(
                        &JointPose {
                            linear_mm: [-60.0; 3],
                            rotary_deg: vec![20.0, inner],
                        },
                        false,
                    );
                }
            }
        }
    }
}

#[test]
fn travel_margins_reject_raw_endpoints_and_report_effective_bounds() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.linear[0].travel_mm.margin = 0.05;
    profile.rotary[0].travel_deg = Travel {
        margin: 0.05,
        ..travel(-20.0, 20.0)
    };
    for margin in [-0.05, 60.0, f64::INFINITY] {
        let mut invalid = profile.clone();
        invalid.linear[0].travel_mm.margin = margin;
        assert_eq!(
            invalid.validate(),
            Err(ProfileError::TravelMargin("X".into()))
        );
    }
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let raw = JointPose {
        linear_mm: [60.0, 0.0, 0.0],
        rotary_deg: vec![20.0],
    };
    let target = machine.forward(&raw, &tool, &IDENTITY).unwrap();
    let result = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert!(result.solutions.is_empty());
    let violations = &result.rejected[0].violations;
    assert_eq!(violations.len(), 2);
    assert_eq!(violations[0].axis, "X");
    assert_eq!(violations[0].travel, travel(-59.95, 59.95));
    assert_eq!(violations[1].axis, "A");
    assert_eq!(violations[1].travel, travel(-19.95, 19.95));
    let effective = JointPose {
        linear_mm: [59.95, 0.0, 0.0],
        rotary_deg: vec![19.95],
    };
    assert_boundary_round_trip(&machine, &tool, &effective);
}

#[test]
fn tolerated_axis_tilt_preserves_the_free_single_rotary_angle() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = Z;
    profile.rotary[0].travel_deg = travel(40.0, 50.0);
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let previous = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![47.0],
    };
    let target = machine.forward(&previous, &tool, &IDENTITY).unwrap();
    let tilted = ToolPose {
        axis: Z + X * 5e-8,
        ..target
    };
    let options = InverseOptions {
        near: Some(&previous),
        axis_tolerance: 1e-7,
        ..InverseOptions::default()
    };

    let result = machine.inverse(tilted, &tool, &IDENTITY, options).unwrap();
    assert_eq!(result.solutions.len(), 1, "{result:?}");
    assert!(result.singular);
    assert!(result.rejected.is_empty());
    assert_eq!(result.solutions[0].pose.rotary_deg, previous.rotary_deg);
    assert!(matches!(
        machine.inverse(tilted, &tool, &IDENTITY, InverseOptions::default()),
        Err(SolveError::UnreachableOrientation { .. })
    ));
}

#[test]
fn free_single_rotary_angle_keeps_the_projected_candidate_for_travel_checks() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = Z;
    profile.rotary[0].pivot_mm = Vec3::default();
    profile.rotary[0].travel_deg = travel(-180.0, 180.0);
    profile.tool_axis = Z + X * 8e-13;
    profile.spindle_nose_mm = Vec3(1.0, 0.0, 20.0);
    for axis in &mut profile.linear {
        axis.travel_mm = travel(-0.01, 0.01);
    }
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let projected = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![90.0],
    };
    let preferred = JointPose {
        rotary_deg: vec![0.0],
        ..projected.clone()
    };
    let actual = machine.forward(&projected, &tool, &IDENTITY).unwrap();
    let target = ToolPose {
        axis: Z + Y * 6e-13,
        ..actual
    };
    let solve_near = |near| {
        machine
            .inverse(
                target,
                &tool,
                &IDENTITY,
                InverseOptions {
                    near: Some(near),
                    axis_tolerance: 2e-12,
                    ..InverseOptions::default()
                },
            )
            .unwrap()
    };
    let result = solve_near(&preferred);
    assert_eq!(result.solutions.len(), 1, "{result:?}");
    assert!(result.singular);
    assert_eq!(result.solutions[0].pose.rotary_deg, projected.rotary_deg);
    assert_eq!(result.rejected.len(), 1);
    assert_eq!(
        result.rejected[0].solution.pose.rotary_deg,
        preferred.rotary_deg
    );
    assert!(!result.rejected[0].violations.is_empty());

    let duplicate = solve_near(&projected);
    assert_eq!(duplicate.solutions.len(), 1);
    assert!(duplicate.rejected.is_empty());
}

#[test]
fn rounded_axes_are_normalized_and_four_axis_reachability_uses_the_requested_tolerance() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = X * (1.0 + 5e-7);
    profile.linear[0].direction = X * (1.0 + 4e-7);
    profile.tool_axis = Z * (1.0 - 5e-7);
    let machine = Machine::new(profile).unwrap();
    assert_vec(machine.profile().rotary[0].direction, X);
    assert_vec(machine.profile().linear[0].direction, X);
    assert_vec(machine.profile().tool_axis, Z);
    let tool = qa_tool();
    let rounded = Vec3(0.0, -0.601815, 0.798636);
    let target = ToolPose {
        tip_mm: Vec3(0.0, 0.0, 0.0),
        axis: rounded,
    };
    let normalized = rounded * rounded.norm().recip();
    let inverse = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert!(!inverse.solutions.is_empty());
    assert_vec(
        machine
            .forward(&inverse.solutions[0].pose, &tool, &IDENTITY)
            .unwrap()
            .axis,
        normalized,
    );
    assert_vec(tool.place(target.tip_mm, rounded).unwrap().axis, normalized);

    let off_plane = ToolPose {
        axis: rounded + X * 1e-7,
        ..target
    };
    assert!(
        matches!(machine.inverse(off_plane, &tool, &IDENTITY, InverseOptions::default()),
            Err(SolveError::UnreachableOrientation { miss_deg }) if (miss_deg - 1e-7_f64.to_degrees()).abs() < 1e-9
        )
    );
    let options = InverseOptions {
        axis_tolerance: 1e-6,
        ..InverseOptions::default()
    };
    assert!(!machine
        .inverse(off_plane, &tool, &IDENTITY, options)
        .unwrap()
        .solutions
        .is_empty());
    assert_eq!(
        machine.inverse(
            ToolPose {
                axis: X * 1.01,
                ..target
            },
            &tool,
            &IDENTITY,
            options
        ),
        Err(SolveError::TargetAxis { norm: 1.01 })
    );
}

#[test]
fn qa_narrow_inner_travel_near_tangency() {
    let mut profile = qa_profile(&[Side::Head, Side::Head]);
    profile.rotary[0].direction = Z;
    profile.rotary[0].travel_deg = travel(-437.0, 443.0);
    profile.rotary[1].direction = X;
    profile.rotary[1].pivot_mm = Vec3(-2.0, 1.0, 7.0);
    profile.rotary[1].travel_deg = travel(1e-6, 2e-6);
    profile.tool_axis = Vec3(0.6, 0.0, 0.8);
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let near = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![20.0, 1.5e-6],
    };
    let target = machine.forward(&near, &tool, &IDENTITY).unwrap();
    let options = InverseOptions {
        near: Some(&near),
        ..InverseOptions::default()
    };
    let inverse = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert!(inverse.singular);
    assert!(!inverse.solutions.is_empty(), "{inverse:?}");
    for solution in inverse.solutions {
        assert!((1e-6..=2e-6).contains(&solution.pose.rotary_deg[1]));
        let actual = machine.forward(&solution.pose, &tool, &IDENTITY).unwrap();
        assert_vec(actual.tip_mm, target.tip_mm);
        assert_vec(actual.axis, target.axis);
    }
}

#[test]
fn qa_skewed_linear_basis_at_limits() {
    let mut profile = qa_profile(&[]);
    profile.linear[1].direction = Vec3(1.0, 2e-9, 0.0);
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let start = JointPose {
        linear_mm: [60.0, -60.0, 60.0],
        rotary_deg: vec![],
    };
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert_eq!(inverse.solutions.len(), 1, "{inverse:?}");
    assert_eq!(inverse.solutions[0].pose, start);
}

#[test]
fn qa_table_table_round_trip_at_negative_linear_limits() {
    let machine = Machine::new(qa_boundary_profile(&[Side::Table, Side::Table])).unwrap();
    let start = JointPose {
        linear_mm: [-60.0; 3],
        rotary_deg: vec![57.0, 203.0],
    };
    assert_boundary_round_trip(&machine, &qa_tool(), &start);
}

#[test]
fn round_trip_across_linear_travel_corners_for_each_layout() {
    let tool = qa_tool();
    for sides in [
        &[][..],
        &[Side::Table],
        &[Side::Head],
        &[Side::Table, Side::Table],
        &[Side::Head, Side::Table],
        &[Side::Table, Side::Head],
        &[Side::Head, Side::Head],
    ] {
        for profile in [qa_boundary_profile(sides), profile(sides)] {
            let machine = Machine::new(profile).unwrap();
            let angles = |index, extra| {
                machine.profile().rotary.get(index).map_or_else(
                    || vec![0.0],
                    |axis: &RotaryAxis| {
                        let Travel { min, max, .. } = axis.travel_deg;
                        (0..=16)
                            .map(|i| min + (max - min) * f64::from(i) / 16.0)
                            .chain([extra])
                            .collect()
                    },
                )
            };
            let (first, second) = (angles(0, 57.0), angles(1, 203.0));
            for corner in 0..8 {
                let linear_mm = std::array::from_fn(|i| {
                    let Travel { min, max, .. } = machine.profile().linear[i].travel_mm;
                    if corner & (1 << i) == 0 {
                        min
                    } else {
                        max
                    }
                });
                for &a in &first {
                    for &b in &second {
                        let start = JointPose {
                            linear_mm,
                            rotary_deg: [a, b][..sides.len()].to_vec(),
                        };
                        assert_boundary_round_trip(&machine, &tool, &start);
                    }
                }
            }
        }
    }
}

fn qa_boundary_profile(sides: &[Side]) -> MachineProfile {
    let mut profile = qa_profile(sides);
    profile.linear[1].direction = Vec3(0.6, 0.8, 0.0);
    profile.linear[2].direction = Vec3(0.0, 0.6, 0.8);
    if let Some(first) = profile.rotary.first_mut() {
        first.direction = Z;
        first.travel_deg = travel(-437.0, 443.0);
    }
    if let Some(second) = profile.rotary.get_mut(1) {
        second.direction = X;
        second.pivot_mm = Vec3(-2.0, 1.0, 7.0);
        second.travel_deg = travel(-333.0, 409.0);
    }
    profile.tool_axis = Vec3(0.36, 0.48, 0.8);
    profile
}

fn assert_boundary_round_trip(machine: &Machine, tool: &ToolAssembly, start: &JointPose) {
    let target = machine.forward(start, tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(target, tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert!(
        inverse.solutions.iter().any(|solution| {
            solution
                .pose
                .linear_mm
                .iter()
                .zip(start.linear_mm)
                .all(|(a, b)| (a - b).abs() <= 1e-9)
                && solution
                    .pose
                    .rotary_deg
                    .iter()
                    .zip(&start.rotary_deg)
                    .all(|(a, b)| (a - b).abs() <= 1e-8)
        }),
        "{:?} at {start:?}: {inverse:?}",
        machine.layout(),
    );
    for solution in inverse.solutions {
        let actual = machine.forward(&solution.pose, tool, &IDENTITY).unwrap();
        assert_vec(actual.tip_mm, target.tip_mm);
        assert_vec(actual.axis, target.axis);
    }
}

#[test]
fn offset_table_rotation_keeps_a_linear_endpoint_at_the_origin() {
    let mut profile = qa_profile(&[Side::Table]);
    profile.spindle_nose_mm = Vec3(0.0, 0.0, 20.0);
    profile.rotary[0].direction = X;
    profile.rotary[0].pivot_mm = Vec3(0.0, 1_000_000.0, 1_000_000.0);
    for axis in &mut profile.linear {
        axis.travel_mm.max = 0.0;
    }
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![16.0],
    };
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert!(!inverse.solutions.is_empty(), "{inverse:?}");
    let solution = machine
        .choose_nearest(&inverse, &start, &wide_steps(&start))
        .unwrap();
    assert!(solution
        .pose
        .linear_mm
        .iter()
        .all(|position| position.abs() <= 1e-9));
    let actual = machine.forward(&solution.pose, &tool, &IDENTITY).unwrap();
    assert_vec(actual.tip_mm, target.tip_mm);
    assert_vec(actual.axis, target.axis);
}

#[test]
fn qa_extreme_winding_is_rejected_before_solving() {
    let mut profile = qa_profile(&[Side::Head]);
    profile.rotary[0].direction = X;
    profile.rotary[0].travel_deg = travel(1_000_000_000_000_000_000.0, 1_000_000_000_000_001_024.0);
    assert!(matches!(
        Machine::new(profile),
        Err(ProfileError::RotaryTravelPrecision(axis)) if axis == "A"
    ));
}

#[test]
fn inverse_exposes_tip_and_axis_verification_failures() {
    let machine = Machine::new(qa_profile(&[])).unwrap();
    let tool = qa_tool();
    let target = ToolPose {
        tip_mm: Vec3(64.0 + 5e-14, 5.0, 13.0),
        axis: Vec3(5e-11, 0.0, 1.0),
    };
    let default = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert_eq!(default.solutions.len(), 1);
    assert_eq!(default.solutions[0].pose.linear_mm[0], 60.0);

    let options = InverseOptions {
        tip_tolerance_mm: 0.0,
        axis_tolerance: 0.0,
        ..InverseOptions::default()
    };
    let strict = machine.inverse(target, &tool, &IDENTITY, options).unwrap();
    assert!(strict.solutions.is_empty());
    assert_eq!(strict.rejected.len(), 1);
    let rejected = &strict.rejected[0];
    assert!(rejected.violations.is_empty());
    let mismatch = rejected.pose_mismatch.unwrap();
    assert!(mismatch.tip_error_mm > 0.0);
    assert_eq!(mismatch.axis_error, 5e-11);

    let invalid = InverseOptions {
        axis_tolerance: f64::NAN,
        ..InverseOptions::default()
    };
    assert_eq!(
        machine.inverse(target, &tool, &IDENTITY, invalid),
        Err(SolveError::PoseTolerance)
    );
}

fn qa_profile(sides: &[Side]) -> MachineProfile {
    let mut profile = profile(sides);
    for (axis, direction) in profile.linear.iter_mut().zip([X, Y, Z]) {
        axis.direction = direction;
        axis.travel_mm = travel(-60.0, 60.0);
    }
    if let Some(first) = profile.rotary.first_mut() {
        first.pivot_mm = Vec3(3.0, -4.0, 2.0);
    }
    profile.spindle_nose_mm = Vec3(4.0, 5.0, 33.0);
    profile.tool_axis = Z;
    profile
}

fn qa_tool() -> ToolAssembly {
    ToolAssembly::new(
        20.0,
        cutter_with_length(segment(0.0, 5.0, 1.0), 5.0),
        segment(5.0, 10.0, 2.0),
        segment(10.0, 20.0, 3.0),
        segment(20.0, 25.0, 4.0),
    )
    .unwrap()
}

#[test]
fn tangent_orientation_at_rotary_limits_has_one_solution() {
    let mut profile = profile(&[Side::Head, Side::Head]);
    profile.rotary[0].direction = Z;
    profile.rotary[0].travel_deg = travel(-2.0, 8.0);
    profile.rotary[1].direction = Y;
    profile.rotary[1].travel_deg = travel(0.0, 10.0);
    profile.tool_axis = Vec3(0.0, 0.8, 0.6);
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let start = JointPose {
        linear_mm: [1.0, 2.0, 3.0],
        rotary_deg: vec![8.0, 0.0],
    };
    let target = machine.forward(&start, &tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert_eq!(inverse.solutions.len(), 1, "{inverse:?}");
    assert!(inverse.rejected.is_empty());
    assert!(inverse.singular);
    let pose = &inverse.solutions[0].pose;
    for (actual, expected) in pose.rotary_deg.iter().zip(start.rotary_deg) {
        assert!((actual - expected).abs() < 1e-9);
    }
    let actual = machine.forward(pose, &tool, &IDENTITY).unwrap();
    assert_vec(actual.tip_mm, target.tip_mm);
    assert_vec(actual.axis, target.axis);
}

#[test]
fn inverse_keeps_windings_and_distinguishes_branches() {
    let machine = Machine::new(profile(&[Side::Head, Side::Head])).unwrap();
    let tool = tool();
    let reference = JointPose {
        linear_mm: [9.0, 7.0, 25.0],
        rotary_deg: vec![405.0, 15.0],
    };
    let target = machine.forward(&reference, &tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    let best = machine
        .choose_nearest(&inverse, &reference, &wide_steps(&reference))
        .unwrap();
    assert!((best.pose.rotary_deg[0] - 405.0).abs() < 1e-9);
    assert!(inverse
        .solutions
        .iter()
        .any(|solution| (solution.pose.rotary_deg[0] - 45.0).abs() < 1e-9));
    for branch in [Branch::Positive, Branch::Negative] {
        assert!(inverse
            .solutions
            .iter()
            .chain(inverse.rejected.iter().map(|r| &r.solution))
            .any(|s| s.branch == branch));
    }
}

#[test]
fn inverse_explains_linear_and_rotary_travel_rejections() {
    let mut profile = profile(&[Side::Head]);
    profile.rotary[0].travel_deg = travel(-20.0, 20.0);
    let machine = Machine::new(profile).unwrap();
    let tool = tool();
    let pose = JointPose {
        linear_mm: [70.0, 0.0, 0.0],
        rotary_deg: vec![45.0],
    };
    let target = machine.forward(&pose, &tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert!(inverse.solutions.is_empty());
    assert_eq!(inverse.rejected.len(), 1);
    let violations = &inverse.rejected[0].violations;
    assert_eq!(
        violations
            .iter()
            .map(|violation| violation.axis.as_str())
            .collect::<Vec<_>>(),
        ["X", "A"]
    );
    assert!((violations[0].position - 70.0).abs() < 1e-9);
    assert!((violations[1].position - 45.0).abs() < 1e-9);
}

#[test]
fn malformed_poses_and_unreachable_orientations_are_typed_errors() {
    let machine = Machine::new(profile(&[])).unwrap();
    let tool = tool();
    let pose = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![0.0],
    };
    let target = ToolPose {
        tip_mm: Vec3::default(),
        axis: X,
    };
    assert_eq!(
        machine.forward(&pose, &tool, &IDENTITY),
        Err(SolveError::JointPose)
    );
    assert_eq!(
        machine.inverse(target, &tool, &IDENTITY, InverseOptions::default()),
        Err(SolveError::UnreachableOrientation { miss_deg: 90.0 })
    );
    assert_eq!(
        machine.inverse(
            ToolPose {
                axis: Vec3::default(),
                ..target
            },
            &tool,
            &IDENTITY,
            InverseOptions::default()
        ),
        Err(SolveError::TargetAxis { norm: 0.0 })
    );

    let mut profile = profile(&[Side::Head, Side::Head]);
    profile.rotary[0].direction = Z;
    profile.rotary[1].direction = Y;
    profile.tool_axis = Vec3(0.0, 0.8, 0.6);
    let machine = Machine::new(profile).unwrap();
    assert!(matches!(
        machine.inverse(
            ToolPose { axis: Z, ..target },
            &tool,
            &IDENTITY,
            InverseOptions::default()
        ),
        Err(SolveError::UnreachableOrientation { miss_deg }) if (miss_deg - 0.8_f64.asin().to_degrees()).abs() < 1e-9
    ));
}

#[test]
fn invalid_machine_profiles_are_rejected() {
    let valid = profile(&[Side::Head, Side::Table]);
    let mut bad = valid.clone();
    bad.rotary[1].direction = bad.rotary[0].direction * -1.0;
    assert_eq!(bad.validate(), Err(ProfileError::ParallelRotaries));
    let mut bad = valid.clone();
    bad.linear[2].direction = Y;
    assert_eq!(bad.validate(), Err(ProfileError::LinearBasis));
    let mut bad = valid.clone();
    bad.rotary[0].pivot_mm.0 = f64::NAN;
    assert_eq!(bad.validate(), Err(ProfileError::Pivot("A".into())));
    let mut bad = valid.clone();
    bad.rotary[1].travel_deg.min = bad.rotary[1].travel_deg.max;
    assert_eq!(bad.validate(), Err(ProfileError::Travel("B".into())));
    let mut bad = valid.clone();
    bad.linear[0].direction = X * 1.1;
    assert_eq!(
        bad.validate(),
        Err(ProfileError::AxisDirection {
            axis: "X".into(),
            norm: 1.1
        })
    );
    let mut bad = valid.clone();
    bad.linear[0].name = "A".into();
    assert_eq!(bad.validate(), Err(ProfileError::AxisName("A".into())));
    let mut bad = valid.clone();
    bad.rotary.push(bad.rotary[0].clone());
    assert_eq!(bad.validate(), Err(ProfileError::RotaryCount));
    let mut bad = valid;
    bad.tool_axis = Vec3::default();
    assert_eq!(
        bad.validate(),
        Err(ProfileError::HomeToolAxis { norm: 0.0 })
    );
}

#[test]
fn machine_profile_json_round_trip() {
    let original = profile(&[Side::Head, Side::Table]);
    let json = serde_json::to_string(&original).unwrap();
    let restored: MachineProfile = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, original);
    assert_eq!(Machine::new(restored).unwrap().layout(), Layout::HeadTable);
}

#[test]
fn gauge_length_must_match_the_holder_spindle_nose_junction() {
    let build = |gauge_length| {
        let [cutter, shank, holder, nose] = segments();
        ToolAssembly::new(
            gauge_length,
            cutter_with_length(cutter, 8.0),
            shank,
            holder,
            nose,
        )
    };
    assert_eq!(build(64.0), Err(ToolError::GaugeGeometry));
    assert_eq!(build(66.0), Err(ToolError::GaugeGeometry));
    assert!(build(65.0 + 5e-10).is_ok());
}

#[test]
fn tool_assembly_placement_and_validation() {
    let tool = tool();
    assert_eq!(tool.segments(), &segments());
    let place = tool.place(Vec3(4.0, -2.0, 9.0), Y).unwrap();
    assert_vec(
        place.center_at_z(tool.gauge_length_mm()),
        Vec3(4.0, 63.0, 9.0),
    );
    assert_eq!(
        tool.place(Vec3::default(), Vec3::default()),
        Err(ToolError::AxisNorm { norm: 0.0 })
    );

    let [cutter, shank, holder, nose] = segments();
    let build = |gauge_length, cutter: ToolSegment| {
        ToolAssembly::new(
            gauge_length,
            cutter_with_length(cutter, 8.0),
            shank.clone(),
            holder.clone(),
            nose.clone(),
        )
    };
    assert_eq!(build(0.0, cutter.clone()), Err(ToolError::GaugeLength));
    assert_eq!(
        build(65.0, ToolSegment { profile: vec![] }),
        Err(ToolError::Profile("cutter"))
    );
    assert_eq!(
        build(65.0, segment(0.0, 12.0, -1.0)),
        Err(ToolError::Profile("cutter"))
    );
    assert_eq!(
        build(65.0, segment(12.0, 0.0, 1.0)),
        Err(ToolError::Profile("cutter"))
    );
    assert_eq!(
        build(65.0, segment(0.0, 10.0, 1.0)),
        Err(ToolError::Discontinuous("shank"))
    );
}

#[test]
fn work_offset_rotates_with_the_table_and_table_sign_is_body_relative() {
    let mut profile = qa_profile(&[Side::Table]);
    profile.rotary[0].direction = X;
    profile.rotary[0].pivot_mm = Vec3::default();
    profile.spindle_nose_mm = Z * 20.0;
    let machine = Machine::new(profile).unwrap();
    let tool = qa_tool();
    let offset = WorkOffset {
        origin_mm: Y * 0.5,
        ..IDENTITY
    };
    let joint = |y, z, a| JointPose {
        linear_mm: [0.0, y, z],
        rotary_deg: vec![a],
    };

    let home = machine
        .forward(&joint(0.5, 0.0, 0.0), &tool, &offset)
        .unwrap();
    let indexed = machine
        .forward(&joint(-0.5, 0.0, 180.0), &tool, &offset)
        .unwrap();
    assert_vec(home.tip_mm, Vec3::default());
    assert_vec(indexed.tip_mm, Vec3::default());
    assert_vec(indexed.axis, Z * -1.0);
    let at_old_position = machine
        .forward(&joint(0.5, 0.0, 180.0), &tool, &offset)
        .unwrap();
    assert_vec(at_old_position.tip_mm, Y * -1.0);

    let positive = machine
        .forward(&joint(0.0, 1.0, 90.0), &tool, &IDENTITY)
        .unwrap();
    assert_vec(positive.tip_mm, Y);
    assert_vec(positive.axis, Y);
}

#[test]
fn work_offset_input_validation_accepts_rounded_axes_but_not_invalid_frames() {
    let machine = Machine::new(qa_profile(&[])).unwrap();
    let tool = qa_tool();
    let joint = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![],
    };
    let rounded = WorkOffset {
        x_axis: X * (1.0 - 5e-7),
        z_axis: Z + X * 5e-7,
        ..IDENTITY
    };
    let pose = machine.forward(&joint, &tool, &rounded).unwrap();
    assert_vec(pose.tip_mm, Vec3(4.0, 5.0, 13.0));
    let skewed = WorkOffset {
        z_axis: Z + X * 2e-6,
        ..IDENTITY
    };
    assert!(matches!(
        machine.inverse(pose, &tool, &skewed, InverseOptions::default()),
        Err(SolveError::WorkOffset(
            WorkOffsetError::Perpendicular { .. }
        ))
    ));
    let zero = WorkOffset {
        x_axis: Vec3::default(),
        ..IDENTITY
    };
    assert_eq!(
        zero.validate(),
        Err(WorkOffsetError::AxisNorm {
            axis: "X",
            norm: 0.0
        })
    );
    let bad_origin = WorkOffset {
        origin_mm: Vec3(f64::INFINITY, 0.0, 0.0),
        ..IDENTITY
    };
    assert_eq!(bad_origin.validate(), Err(WorkOffsetError::Origin));
}

#[test]
fn minimum_joint_time_uses_the_slowest_axis_and_acceleration() {
    let mut profile = qa_profile(&[Side::Table]);
    profile.linear[0].max_rate = Some(600.0);
    profile.linear[0].max_accel = Some(5.0);
    profile.linear[1].max_rate = Some(120.0);
    profile.rotary[0].max_rate = Some(1_800.0);
    profile.rotary[0].max_accel = Some(10.0);
    let mut invalid = profile.clone();
    invalid.linear[0].max_rate = Some(0.0);
    assert_eq!(
        invalid.validate(),
        Err(ProfileError::AxisMotion("X".into()))
    );
    let mut invalid = profile.clone();
    invalid.rotary[0].max_accel = Some(f64::INFINITY);
    assert_eq!(
        invalid.validate(),
        Err(ProfileError::AxisMotion("A".into()))
    );

    let machine = Machine::new(profile).unwrap();
    let duration = |linear_mm, a| {
        machine.minimum_move_time_s(&JointDelta {
            linear_mm,
            rotary_deg: vec![a],
        })
    };
    assert_eq!(duration([0.0; 3], 0.0), Some(0.0));
    assert_eq!(duration([-60.0, 0.0, 0.0], 30.0), Some(8.0));
    assert_eq!(duration([5.0, 0.0, 0.0], 30.0), Some(2.0 * 3.0_f64.sqrt()));
    assert_eq!(duration([0.0, 5.0, 0.0], 0.0), Some(2.5));
    assert_eq!(duration([0.0, 0.0, 1.0], 0.0), None);
    assert_eq!(duration([f64::NAN, 0.0, 0.0], 0.0), None);
}

#[test]
fn rotary_workpiece_checks_collect_load_envelope_and_static_torque_violations() {
    let mut profile = qa_profile(&[Side::Table]);
    let unchecked = Machine::new(profile.clone()).unwrap();
    profile.rotary[0].load = Some(RotaryLoad {
        max_torque_nm: 6.0,
        max_load_kg: 12.0,
        centre_height_mm: None,
        envelopes: vec![
            RotaryEnvelope {
                tailstock: true,
                max_diameter_mm: 120.0,
                max_length_mm: 180.0,
            },
            RotaryEnvelope {
                tailstock: false,
                max_diameter_mm: 50.0,
                max_length_mm: 250.0,
            },
        ],
    });
    let machine = Machine::new(profile).unwrap();
    let volume_m3 = std::f64::consts::PI * 0.06_f64.powi(2) * 0.18;
    let steel = Workpiece {
        mass_kg: volume_m3 * 7_850.0,
        diameter_mm: 120.0,
        length_mm: 180.0,
        com_offset_mm: 0.0,
        tailstock: true,
    };
    let aluminium = Workpiece {
        mass_kg: volume_m3 * 2_700.0,
        ..steel
    };
    let off_centre = Workpiece {
        mass_kg: 12.0,
        com_offset_mm: 51.0,
        ..steel
    };
    let wide = Workpiece {
        diameter_mm: 60.0,
        length_mm: 250.0,
        tailstock: false,
        ..aluminium
    };
    assert_eq!(
        machine.check_workpiece(0, &steel).unwrap(),
        vec![WorkpieceViolation::Mass {
            mass_kg: steel.mass_kg,
            max_load_kg: 12.0
        }]
    );
    assert!(machine.check_workpiece(0, &aluminium).unwrap().is_empty());
    assert!(
        matches!(machine.check_workpiece(0, &off_centre).unwrap().as_slice(),
        [WorkpieceViolation::StaticTorque { torque_nm, max_torque_nm: 6.0 }] if *torque_nm > 6.0)
    );
    assert_eq!(
        machine.check_workpiece(0, &wide).unwrap(),
        vec![WorkpieceViolation::Envelope {
            tailstock: false,
            diameter_mm: 60.0,
            length_mm: 250.0
        }]
    );
    let combined = Workpiece {
        mass_kg: steel.mass_kg,
        com_offset_mm: 51.0,
        ..wide
    };
    assert_eq!(machine.check_workpiece(0, &combined).unwrap().len(), 3);
    assert_eq!(
        machine.check_workpiece(1, &steel),
        Err(WorkpieceError::AxisIndex(1))
    );
    assert_eq!(
        unchecked.check_workpiece(0, &steel),
        Err(WorkpieceError::MissingLoad("A".into()))
    );
    let invalid = Workpiece {
        com_offset_mm: -1.0,
        ..steel
    };
    assert_eq!(
        machine.check_workpiece(0, &invalid),
        Err(WorkpieceError::InvalidWorkpiece)
    );
}

#[test]
fn measured_gauge_tolerance_includes_both_decimal_endpoints() {
    let set_gauge = |measured_gauge_mm| {
        qa_tool().with_settings(ToolSettings {
            measured_gauge_mm: Some(measured_gauge_mm),
            measured_tolerance_mm: Some(0.03),
            ..ToolSettings::default()
        })
    };
    let endpoints = [19.97, 20.03].map(set_gauge);
    assert!(endpoints.iter().all(Result::is_ok), "{endpoints:?}");
    for outside in [19.969, 20.031] {
        assert_eq!(set_gauge(outside), Err(ToolError::MeasuredGauge));
    }
}

#[test]
fn cutter_length_and_measured_gauge_are_separate_from_nominal_geometry() {
    let machine = Machine::new(qa_profile(&[])).unwrap();
    let settings = ToolSettings {
        control_point: ControlPoint::OnAxis { z_mm: 2.0 },
        measured_gauge_mm: Some(20.02),
        measured_tolerance_mm: Some(0.03),
    };
    assert_eq!(
        serde_json::from_str::<ToolSettings>("{}").unwrap(),
        ToolSettings::default()
    );
    let tool = qa_tool().with_settings(settings).unwrap();
    assert_eq!(tool.cutting_length_mm(), 5.0);
    assert_eq!(tool.gauge_length_mm(), 20.0);
    let joint = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![],
    };
    let measured = machine.forward(&joint, &tool, &IDENTITY).unwrap();
    assert_vec(measured.tip_mm, Vec3(4.0, 5.0, 14.98));
    let nominal = qa_tool()
        .with_settings(ToolSettings {
            measured_gauge_mm: None,
            ..settings
        })
        .unwrap();
    assert_vec(
        machine.forward(&joint, &nominal, &IDENTITY).unwrap().tip_mm,
        Vec3(4.0, 5.0, 15.0),
    );
    let result = machine
        .inverse(measured, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert_eq!(result.solutions[0].pose, joint);

    assert_eq!(
        qa_tool().with_settings(ToolSettings {
            measured_tolerance_mm: None,
            ..settings
        }),
        Err(ToolError::MeasuredTolerance)
    );
    assert_eq!(
        qa_tool().with_settings(ToolSettings {
            measured_gauge_mm: Some(20.04),
            ..settings
        }),
        Err(ToolError::MeasuredGauge)
    );
    assert_eq!(
        qa_tool().with_settings(ToolSettings {
            control_point: ControlPoint::OnAxis { z_mm: f64::NAN },
            ..settings
        }),
        Err(ToolError::ControlPoint)
    );
    for length in [0.0, 12.01] {
        let [cutter, shank, holder, nose] = segments();
        assert_eq!(
            ToolAssembly::new(
                65.0,
                cutter_with_length(cutter, length),
                shank,
                holder,
                nose
            ),
            Err(ToolError::CuttingLength)
        );
    }
}

#[test]
fn minimum_move_time_matches_synchronized_shared_progress_curve() {
    let mut profile = profile(&[]);
    profile.linear[0].max_rate = Some(60.0); // 1 mm/s, no accel limit
    profile.linear[0].max_accel = None;
    profile.linear[1].max_rate = Some(600.0); // 10 mm/s, 1 mm/s^2
    profile.linear[1].max_accel = Some(1.0);
    let machine = Machine::new(profile).unwrap();
    let delta = JointDelta {
        linear_mm: [2.0, 2.0, 0.0],
        rotary_deg: vec![],
    };
    // Shared progress: max_v = min(1/2, 10/2) = 0.5/s, max_a = 1/2 = 0.5/s^2.
    // Trapezoidal profile: t_at_v = 2.0 s, ramp = 1.0 s -> total = 3.0 s.
    let time = machine.minimum_move_time_s(&delta).unwrap();
    assert!((time - 3.0).abs() < 1e-12, "expected 3.0 s, got {time}");
}

#[test]
fn rotary_workpiece_check_enforces_centre_height_swing_radius() {
    let mut profile = profile(&[Side::Table]);
    profile.rotary[0].load = Some(RotaryLoad {
        max_load_kg: 100.0,
        max_torque_nm: 500.0,
        centre_height_mm: Some(50.0),
        envelopes: vec![RotaryEnvelope {
            tailstock: false,
            max_diameter_mm: 200.0,
            max_length_mm: 200.0,
        }],
    });
    let machine = Machine::new(profile).unwrap();
    let fits = Workpiece {
        mass_kg: 10.0,
        diameter_mm: 100.0,
        length_mm: 80.0,
        com_offset_mm: 10.0,
        tailstock: false,
    };
    assert_eq!(machine.check_workpiece(0, &fits), Ok(vec![]));
    let hits_bed = Workpiece {
        diameter_mm: 120.0,
        ..fits
    };
    assert_eq!(
        machine.check_workpiece(0, &hits_bed),
        Ok(vec![WorkpieceViolation::CentreHeight {
            radius_mm: 60.0,
            centre_height_mm: 50.0,
        }])
    );
}

#[test]
fn five_axis_inner_rotary_parallel_to_tool_axis_solves_as_singular() {
    let mut head_head = profile(&[Side::Head, Side::Head]);
    head_head.rotary[0].direction = X;
    head_head.rotary[1].direction = Z;
    head_head.tool_axis = Z;
    let machine = Machine::new(head_head).unwrap();
    let tool = tool();
    let pose = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![30.0, 0.0],
    };
    let target = machine.forward(&pose, &tool, &IDENTITY).unwrap();
    let inverse = machine
        .inverse(target, &tool, &IDENTITY, InverseOptions::default())
        .unwrap();
    assert!(inverse.singular);
    assert!(!inverse.solutions.is_empty());
    let unreachable = machine.inverse(
        ToolPose { axis: X, ..target },
        &tool,
        &IDENTITY,
        InverseOptions::default(),
    );
    assert!(matches!(
        unreachable,
        Err(SolveError::UnreachableOrientation { .. })
    ));
}

#[test]
fn zero_radius_cutter_and_negative_holder_shift_are_rejected() {
    let [_, shank, holder, nose] = segments();
    let zero_cutter = Cutter {
        segment: segment(0.0, 12.0, 0.0),
        cutting_length_mm: 8.0,
    };
    assert_eq!(
        ToolAssembly::new(65.0, zero_cutter, shank, holder, nose),
        Err(ToolError::Profile("cutter"))
    );

    // Holder starts at z = 31 mm on gauge 65 mm; shortening gauge by 35 mm would push
    // holder start to -4 mm (past the tool tip).
    assert_eq!(
        tool().with_settings(ToolSettings {
            measured_gauge_mm: Some(30.0),
            measured_tolerance_mm: Some(40.0),
            ..ToolSettings::default()
        }),
        Err(ToolError::MeasuredGauge)
    );
}
