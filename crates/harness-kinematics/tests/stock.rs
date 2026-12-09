#![allow(clippy::unwrap_used)]

use std::f64::consts::PI;

use harness_kinematics::{
    stock::{CylinderExtent, Material, Stock, StockError, TargetRefinement, VolumeBounds},
    ControlPoint, Cutter, JointPose, LinearAxis, Machine, MachineProfile, ProfilePoint, RotaryAxis,
    RotaryKind, Side, ToolAssembly, ToolPose, ToolSegment, ToolSettings, Travel, Vec3, WorkOffset,
};

const BLANK_VOLUME: f64 = 64.0;
const IDENTITY: WorkOffset = WorkOffset::identity();

fn blank(n: u32) -> Stock {
    Stock::new(Vec3(0.0, 0.0, 0.0), Vec3(4.0, 4.0, 4.0), [n; 3]).unwrap()
}

#[test]
fn refined_grid_preserves_unequal_cell_volumes_and_declared_envelopes() {
    let blank_outer = [Vec3(0.0, 0.0, 0.0), Vec3(4.0, 4.0, 4.0)];
    let target_outer = [Vec3(0.5, 0.5, 0.5), Vec3(3.5, 3.5, 3.5)];
    let target_inner = [Vec3(1.0, 1.0, 1.0), Vec3(3.0, 3.0, 3.0)];
    let refinement = TargetRefinement {
        band_mm: 0.25,
        max_cell_mm: 0.125,
    };
    let (stock, target) = Stock::box_with_refined_target(
        target_outer,
        blank_outer,
        [2; 3],
        target_inner,
        target_outer,
        refinement,
    )
    .unwrap();
    assert_eq!(
        stock.volume_bounds(),
        VolumeBounds {
            certain_mm3: 27.0,
            possible_mm3: 64.0,
        }
    );
    assert_eq!(
        target.volume_bounds(),
        VolumeBounds {
            certain_mm3: 8.0,
            possible_mm3: 27.0,
        }
    );
    assert!(matches!(
        Stock::box_with_refined_target(
            target_outer,
            blank_outer,
            [256, 128, 128],
            target_inner,
            target_outer,
            TargetRefinement {
                band_mm: 0.26,
                ..refinement
            },
        ),
        Err(StockError::Resolution)
    ));
}

fn segment(z0: f64, r0: f64, z1: f64, r1: f64) -> ToolSegment {
    ToolSegment {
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
    }
}

fn tool(length: f64, r0: f64, r1: f64) -> ToolAssembly {
    tool_with_cutting_length(length, r0, r1, length)
}

fn tool_with_cutting_length(length: f64, r0: f64, r1: f64, cutting_length_mm: f64) -> ToolAssembly {
    ToolAssembly::new(
        length + 2.0,
        Cutter {
            segment: segment(0.0, r0, length, r1),
            cutting_length_mm,
        },
        segment(length, 1.0, length + 1.0, 1.0),
        segment(length + 1.0, 1.0, length + 2.0, 1.0),
        segment(length + 2.0, 1.0, length + 3.0, 1.0),
    )
    .unwrap()
}

fn pose(tip_mm: Vec3, axis: Vec3) -> ToolPose {
    ToolPose { tip_mm, axis }
}

fn machine_at(tip: Vec3, tool: &ToolAssembly, rotary: Vec<RotaryAxis>) -> Machine {
    let x = Vec3(1.0, 0.0, 0.0);
    let y = Vec3(0.0, 1.0, 0.0);
    let z = Vec3(0.0, 0.0, 1.0);
    Machine::new(MachineProfile {
        linear: [("X", x), ("Y", y), ("Z", z)].map(|(name, direction)| LinearAxis {
            name: name.into(),
            side: Side::Head,
            direction,
            travel_mm: Travel {
                min: -200.0,
                max: 200.0,
                margin: 0.0,
            },
            max_rate: None,
            max_accel: None,
        }),
        rotary,
        spindle_nose_mm: tip + z * tool.gauge_length_mm(),
        tool_axis: z,
        pole_cone_deg: None,
    })
    .unwrap()
}

#[test]
fn rotary_sweep_does_not_clear_the_chord_of_a_120_mm_circle() {
    let tool = tool(0.4, 0.25, 0.25);
    let machine = machine_at(
        Vec3(60.0, 0.0, 0.0),
        &tool,
        vec![RotaryAxis {
            name: "A".into(),
            side: Side::Table,
            direction: Vec3(0.0, 0.0, 1.0),
            pivot_mm: Vec3(0.0, 0.0, 0.0),
            kind: RotaryKind::Bounded,
            travel_deg: Travel {
                min: -360.0,
                max: 360.0,
                margin: 0.0,
            },
            max_rate: None,
            max_accel: None,
            load: None,
        }],
    );
    let joint = |a| JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![a],
    };
    let from = machine.forward(&joint(-15.0), &tool, &IDENTITY).unwrap();
    let to = machine.forward(&joint(15.0), &tool, &IDENTITY).unwrap();
    let middle = machine.forward(&joint(0.0), &tool, &IDENTITY).unwrap();
    let x = ((from.tip_mm + to.tip_mm) * 0.5).0;
    assert!((middle.tip_mm.0 - x - 2.04445).abs() < 1e-5);
    let chord = Stock::new(
        Vec3(x - 0.05, -0.05, 0.1),
        Vec3(x + 0.05, 0.05, 0.2),
        [1; 3],
    )
    .unwrap();
    assert_eq!(
        chord
            .cut_sweep(&machine, &tool, &IDENTITY, &joint(-15.0), &joint(15.0), 32)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Certain)
    );
    let arc = Stock::new(Vec3(59.95, -0.05, 0.1), Vec3(60.05, 0.05, 0.2), [1; 3]).unwrap();
    assert_eq!(
        arc.cut_sweep(&machine, &tool, &IDENTITY, &joint(-15.0), &joint(15.0), 1)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Possible)
    );
    assert_eq!(
        arc.cut_sweep(&machine, &tool, &IDENTITY, &joint(-15.0), &joint(15.0), 32)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Empty)
    );
    println!(
        "Ø120 mm, 30° table move: tip midpoint is {:.5} mm from chord; chord certain, arc empty",
        middle.tip_mm.0 - x
    );
}

#[test]
fn oversize_top_is_possible_material() {
    let min = Vec3(0.0, 0.0, 0.0);
    let inner = [min, Vec3(10.0, 10.0, 9.5)];
    let outer = [min, Vec3(10.0, 10.0, 11.0)];
    let stock = Stock::box_with_bounds(inner, outer, [10, 10, 11]).unwrap();
    assert_eq!(stock.material_at([5, 5, 5]), Some(Material::Certain));
    assert_eq!(stock.material_at([5, 5, 10]), Some(Material::Possible));
    let bounds = stock.volume_bounds();
    assert!(bounds.certain_mm3 <= 950.0 && bounds.possible_mm3 >= 1100.0);
    assert_eq!(
        Stock::box_with_bounds(outer, inner, [1; 3]).unwrap_err(),
        StockError::Envelope
    );
}

#[test]
fn round_bar_volume_excludes_square_corners() {
    let extent = CylinderExtent {
        min_axial_mm: 0.0,
        max_axial_mm: 180.0,
        radius_mm: 60.0,
    };
    let stock = Stock::round_bar(
        Vec3(0.0, 0.0, 0.0),
        Vec3(1.0, 0.0, 0.0),
        extent,
        extent,
        [1, 96, 96],
    )
    .unwrap();
    assert_eq!(stock.material_at([0, 0, 0]), Some(Material::Empty));
    let exact = PI * 60.0_f64.powi(2) * 180.0;
    let bounds = stock.volume_bounds();
    assert!(bounds.certain_mm3 <= exact && exact <= bounds.possible_mm3);
    assert!((bounds.possible_mm3 - bounds.certain_mm3) / exact < 0.07);
    println!(
        "Ø120 × 180 mm round bar: stock [{:.1}, {:.1}] mm³; hand {exact:.1} mm³",
        bounds.certain_mm3, bounds.possible_mm3
    );
}

#[test]
fn translated_round_bar_keeps_certain_material_with_one_axial_layer() {
    let extent = CylinderExtent {
        min_axial_mm: -1.0,
        max_axial_mm: 179.0,
        radius_mm: 60.0,
    };
    let exact = PI * 60.0_f64.powi(2) * 180.0;
    for direction in [-1.0, 1.0] {
        let stock = Stock::round_bar(
            Vec3(15.0, -42.0, 8.0),
            Vec3(direction, 0.0, 0.0),
            extent,
            extent,
            [1, 96, 96],
        )
        .unwrap();
        assert_eq!(stock.material_at([0, 48, 48]), Some(Material::Certain));
        assert_eq!(stock.material_at([0, 0, 0]), Some(Material::Empty));
        let bounds = stock.volume_bounds();
        assert!(bounds.certain_mm3 <= exact && exact <= bounds.possible_mm3);
        assert!((bounds.possible_mm3 - bounds.certain_mm3) / exact < 0.07);
    }
}

#[test]
fn ball_nose_chord_does_not_rule_out_true_arc_cut() {
    let stock = Stock::new(Vec3(1.6, -0.05, 0.95), Vec3(1.7, 0.05, 1.05), [1; 3]).unwrap();
    let tip = pose(Vec3(0.0, 0.0, 0.0), Vec3(0.0, 0.0, 1.0));
    // The maximum radial gap between the R3 arc and its single chord is 3(sqrt(2)-1).
    let bounded = tool(3.0, 0.0, 3.0)
        .with_cutter_radial_tolerance(0.0, 1.25)
        .unwrap();
    assert_eq!(
        stock.cut_at(&bounded, tip).unwrap().material_at([0; 3]),
        Some(Material::Possible)
    );
    let certain = Stock::new(Vec3(0.3, -0.05, 0.95), Vec3(0.4, 0.05, 1.05), [1; 3]).unwrap();
    assert_eq!(
        certain.cut_at(&bounded, tip).unwrap().material_at([0; 3]),
        Some(Material::Empty)
    );

    let undersize = tool(3.0, 2.0, 2.0)
        .with_cutter_radial_tolerance(0.5, 0.0)
        .unwrap();
    assert_eq!(
        stock.cut_at(&undersize, tip).unwrap().material_at([0; 3]),
        Some(Material::Possible)
    );
}

// Independent reference: integrate one-dimensional chord lengths or
// section areas, using monotonicity to bracket each integral by rectangle sums.
fn integrate_monotone(end: f64, section: impl Fn(f64) -> f64) -> [f64; 2] {
    let n = 8192;
    let width = end / f64::from(n);
    let (mut low, mut high) = (0.0, 0.0);
    let mut a = section(0.0);
    for i in 1..=n {
        let b = section(width * f64::from(i));
        low += a.min(b) * width;
        high += a.max(b) * width;
        a = b;
    }
    [low, high]
}

fn prove_volume(
    job: &str,
    stock: &Stock,
    hand_removed: f64,
    reference_removed: [f64; 2],
    max_gap: f64,
) {
    let bounds = stock.volume_bounds();
    let hand = BLANK_VOLUME - hand_removed;
    let reference = reference_removed.map(|v| BLANK_VOLUME - v);
    assert!(reference[1] <= hand && hand <= reference[0]);
    assert!(bounds.certain_mm3 <= reference[1]);
    assert!(bounds.possible_mm3 >= reference[0]);
    let gap = bounds.possible_mm3 - bounds.certain_mm3;
    assert!(gap <= max_gap, "{job}: gap {gap:.4}, bounds {bounds:?}");
    println!(
        "{job}: stock [{:.4}, {:.4}] mm³; hand {hand:.4} mm³; independent [{:.4}, {:.4}] mm³",
        bounds.certain_mm3, bounds.possible_mm3, reference[1], reference[0]
    );
}

#[test]
fn blind_lateral_bore_preserves_material_above_the_undercut() {
    let n = 80;
    let original = blank(n);
    let radius: f64 = 0.8;
    let depth = 3.0;
    let stock = original
        .cut_at(
            &tool(4.0, radius, radius),
            pose(Vec3(depth, 2.0, 2.0), Vec3(-1.0, 0.0, 0.0)),
        )
        .unwrap();
    assert_eq!(stock.material_at([40, 40, 40]), Some(Material::Empty));
    assert_eq!(stock.material_at([40, 40, 70]), Some(Material::Certain));
    assert_eq!(stock.material_at([70, 40, 40]), Some(Material::Certain));
    assert_eq!(stock.material_at([40, 40, 56]), Some(Material::Possible));
    assert_eq!(original.material_at([40, 40, 40]), Some(Material::Certain));
    assert_eq!(stock.material_at([n as usize, 0, 0]), None);
    prove_volume(
        "lateral blind bore",
        &stock,
        PI * radius.powi(2) * depth,
        integrate_monotone(radius, |y| {
            4.0 * depth * (radius * radius - y * y).max(0.0).sqrt()
        }),
        1.75,
    );
}

#[test]
fn ball_tool_stock_cuts_use_the_physical_tip_not_the_control_point() {
    let tool = tool(3.0, 0.0, 3.0)
        .with_cutter_radial_tolerance(0.0, 1.25)
        .unwrap()
        .with_settings(ToolSettings {
            control_point: ControlPoint::OnAxis { z_mm: 3.0 },
            measured_gauge_mm: Some(5.25),
            measured_tolerance_mm: Some(0.25),
        })
        .unwrap();
    let machine = machine_at(Vec3(10.0, 20.0, 30.0), &tool, vec![]);
    let offset = WorkOffset {
        origin_mm: Vec3(10.0, 20.0, 29.75),
        x_axis: Vec3(0.0, 1.0, 0.0),
        z_axis: Vec3(1.0, 0.0, 0.0),
    };
    let joint = |y| JointPose {
        linear_mm: [0.0, y, 0.0],
        rotary_deg: vec![],
    };
    let control = machine.forward(&joint(0.0), &tool, &offset).unwrap();
    assert_eq!(control.tip_mm, Vec3(0.0, 3.0, 0.0));
    assert_eq!(control.axis, Vec3(0.0, 1.0, 0.0));
    let stock = Stock::new(Vec3(-0.03, 0.1, -0.03), Vec3(0.03, 0.15, 0.03), [1; 3]).unwrap();
    assert_eq!(
        stock
            .cut_at_joints(&machine, &tool, &offset, &joint(0.0))
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Empty),
        "single cut at the true tip"
    );
    assert_eq!(
        stock
            .cut_sweep(&machine, &tool, &offset, &joint(-0.2), &joint(0.2), 2)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Empty),
        "joint sweep at the true tip"
    );
    println!("ball TCP = (0, 3, 0) mm; both cuts remove stock at 0.10–0.15 mm along the tool axis");
}

#[test]
fn sweep_does_not_erase_stock_below_the_tip_when_control_gauge_rounds() {
    let offset = f64::EPSILON / 4.0;
    let tool = tool(1.0, 0.5, 0.5)
        .with_settings(ToolSettings {
            control_point: ControlPoint::OnAxis { z_mm: offset },
            ..ToolSettings::default()
        })
        .unwrap();
    let machine = machine_at(Vec3(0.0, 0.0, 0.0), &tool, vec![]);
    let joint = |x| JointPose {
        linear_mm: [x, 0.0, 0.0],
        rotary_deg: vec![],
    };
    let tcp = machine.forward(&joint(0.0), &tool, &IDENTITY).unwrap();
    assert_eq!(tcp.tip_mm.2, 0.0);
    let stock = Stock::new(
        Vec3(-0.05, -0.05, -0.75 * offset),
        Vec3(0.05, 0.05, -0.25 * offset),
        [1; 3],
    )
    .unwrap();
    let result = stock
        .cut_sweep(&machine, &tool, &IDENTITY, &joint(-0.1), &joint(0.1), 1)
        .unwrap();
    assert_ne!(result.material_at([0; 3]), Some(Material::Empty));
}

#[test]
fn solver_derived_single_cut_must_not_remove_stock_below_exact_physical_tip() {
    let d = f64::EPSILON / 4.0;
    let tip_tool = tool(1.0, 0.5, 0.5);
    let tool = tip_tool
        .clone()
        .with_settings(ToolSettings {
            control_point: ControlPoint::OnAxis { z_mm: d },
            ..ToolSettings::default()
        })
        .unwrap();
    let zero = Vec3(0.0, 0.0, 0.0);
    let machine = machine_at(zero, &tool, vec![]);
    let joint = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![],
    };
    let stock = Stock::new(
        Vec3(-0.05, -0.05, -0.75 * d),
        Vec3(0.05, 0.05, -0.25 * d),
        [1; 3],
    )
    .unwrap();
    let physical = pose(zero, Vec3(0.0, 0.0, 1.0));
    let tcp = machine.forward(&joint, &tool, &IDENTITY).unwrap();
    assert_eq!(tcp, physical);
    assert_eq!(
        stock
            .cut_at(&tip_tool, physical)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Certain)
    );
    assert_eq!(
        stock
            .cut_sweep(&machine, &tool, &IDENTITY, &joint, &joint, 1)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Possible)
    );
    assert_ne!(
        stock
            .cut_at_joints(&machine, &tool, &IDENTITY, &joint)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Empty)
    );
}

#[test]
fn only_the_declared_cutting_length_removes_stock() {
    let tool = tool_with_cutting_length(2.0, 0.5, 0.5, 1.0);
    let initial = Stock::new(Vec3(-0.1, -0.1, 0.25), Vec3(0.1, 0.1, 1.75), [1, 1, 3]).unwrap();
    let result = initial
        .cut_at(&tool, pose(Vec3(0.0, 0.0, 0.0), Vec3(0.0, 0.0, 1.0)))
        .unwrap();
    assert_eq!(result.material_at([0, 0, 0]), Some(Material::Empty));
    assert_eq!(result.material_at([0, 0, 1]), Some(Material::Possible));
    assert_eq!(result.material_at([0, 0, 2]), Some(Material::Certain));
}

#[test]
fn tilted_taper_matches_frustum_volume_without_subtracting_the_shank() {
    let (radius0, radius1, length) = (0.3, 0.7, 1.5);
    let tool = tool(length, radius0, radius1);
    let pivot = Vec3(1.0, 2.0, 1.0);
    let x = Vec3(1.0, 0.0, 0.0);
    let y = Vec3(0.0, 1.0, 0.0);
    let z = Vec3(0.0, 0.0, 1.0);
    let machine = Machine::new(MachineProfile {
        linear: [("X", x), ("Y", y), ("Z", z)].map(|(name, direction)| LinearAxis {
            name: name.into(),
            side: Side::Head,
            direction,
            travel_mm: Travel {
                min: -5.0,
                max: 5.0,
                margin: 0.0,
            },
            max_rate: None,
            max_accel: None,
        }),
        rotary: vec![RotaryAxis {
            name: "B".into(),
            side: Side::Head,
            direction: y,
            pivot_mm: pivot,
            kind: RotaryKind::Bounded,
            travel_deg: Travel {
                min: -90.0,
                max: 90.0,
                margin: 0.0,
            },
            max_rate: None,
            max_accel: None,
            load: None,
        }],
        spindle_nose_mm: pivot + z * tool.gauge_length_mm(),
        tool_axis: z,
        pole_cone_deg: None,
    })
    .unwrap();
    let joints = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![45.0],
    };
    let stock = blank(96)
        .cut_at_joints(&machine, &tool, &IDENTITY, &joints)
        .unwrap();
    assert_eq!(stock.material_at([39, 48, 39]), Some(Material::Empty));
    assert_eq!(stock.material_at([56, 48, 56]), Some(Material::Certain));
    prove_volume(
        "tilted tapered cutter",
        &stock,
        PI * length * (radius0 * radius0 + radius0 * radius1 + radius1 * radius1) / 3.0,
        integrate_monotone(length, |z| {
            PI * (radius0 + (radius1 - radius0) * z / length).powi(2)
        }),
        1.25,
    );
}

#[test]
fn translated_sweep_matches_capsule_volume() {
    let (radius, width, length) = (0.5, 2.0, 1.0);
    let tool = tool(length, radius, radius);
    let machine = machine_at(Vec3(1.0, 2.0, 0.5), &tool, vec![]);
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![],
    };
    let end = JointPose {
        linear_mm: [2.0, 0.0, 0.0],
        rotary_deg: vec![],
    };
    let initial = blank(64);
    let coarse = initial
        .cut_sweep(&machine, &tool, &IDENTITY, &start, &end, 1)
        .unwrap();
    let stock = initial
        .cut_sweep(&machine, &tool, &IDENTITY, &start, &end, 16)
        .unwrap();
    assert_eq!(coarse.material_at([32, 32, 16]), Some(Material::Possible));
    assert_eq!(stock.material_at([32, 32, 16]), Some(Material::Empty));
    prove_volume(
        "translated cylinder sweep",
        &stock,
        length * (width * 2.0 * radius + PI * radius * radius),
        integrate_monotone(radius, |y| {
            2.0 * length * (width + 2.0 * (radius * radius - y * y).max(0.0).sqrt())
        }),
        1.6,
    );
}

#[test]
fn rotating_cutter_cannot_miss_the_material_between_endpoints() {
    let initial = blank(64);
    let tool = tool(2.5, 0.2, 0.2);
    let tip = Vec3(1.0, 1.0, 1.0);
    let machine = machine_at(
        tip,
        &tool,
        vec![RotaryAxis {
            name: "B".into(),
            side: Side::Head,
            direction: Vec3(0.0, 1.0, 0.0),
            pivot_mm: tip,
            kind: RotaryKind::Bounded,
            travel_deg: Travel {
                min: -360.0,
                max: 360.0,
                margin: 0.0,
            },
            max_rate: None,
            max_accel: None,
            load: None,
        }],
    );
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![0.0],
    };
    let end = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![90.0],
    };
    let cell = [38, 16, 38];
    let endpoints = initial
        .cut_at_joints(&machine, &tool, &IDENTITY, &start)
        .unwrap()
        .cut_at_joints(&machine, &tool, &IDENTITY, &end)
        .unwrap();
    let coarse = initial
        .cut_sweep(&machine, &tool, &IDENTITY, &start, &end, 1)
        .unwrap();
    let fine = initial
        .cut_sweep(&machine, &tool, &IDENTITY, &start, &end, 8)
        .unwrap();
    assert_eq!(endpoints.material_at(cell), Some(Material::Certain));
    assert_eq!(coarse.material_at(cell), Some(Material::Possible));
    assert_eq!(fine.material_at(cell), Some(Material::Empty));
    assert_eq!(
        fine.cut_at_joints(&machine, &tool, &IDENTITY, &start)
            .unwrap()
            .material_at(cell),
        Some(Material::Empty)
    );
}

#[test]
fn extreme_volume_bounds_do_not_depend_on_axis_order() {
    let zero = Vec3(0.0, 0.0, 0.0);
    for (powers, total) in [([800, 500, -600], 700), ([-800, -500, 600], -700)] {
        let [x, y, z] = powers.map(|p| 2.0_f64.powi(p));
        let exact = 2.0_f64.powi(total);
        for max in [
            Vec3(x, y, z),
            Vec3(x, z, y),
            Vec3(y, x, z),
            Vec3(y, z, x),
            Vec3(z, x, y),
            Vec3(z, y, x),
        ] {
            let stock = Stock::new(zero, max, [1; 3]).unwrap();
            let bounds = stock.volume_bounds();
            assert!(bounds.certain_mm3 <= exact && exact <= bounds.possible_mm3);
            assert!((bounds.possible_mm3 - bounds.certain_mm3) / exact < 1e-14);
        }
    }
}

#[test]
fn long_span_with_finite_total_and_representable_cells() {
    let max = f64::MAX;
    let stock = Stock::new(Vec3(-max, 0.0, 0.0), Vec3(max, 0.25, 1.0), [2, 1, 1]).unwrap();
    let bounds = stock.volume_bounds();
    assert_eq!(bounds.certain_mm3, max / 2.0);
    assert_eq!(bounds.possible_mm3, max / 2.0);
    let empty_left = stock
        .cut_at(
            &tool(1.0, 1.0, 1.0),
            pose(Vec3(-max, 0.125, 0.5), Vec3(0.0, 0.0, 1.0)),
        )
        .unwrap();
    assert_eq!(empty_left.material_at([0, 0, 0]), Some(Material::Possible));
    assert_eq!(empty_left.material_at([1, 0, 0]), Some(Material::Certain));
    assert_eq!(empty_left.volume_bounds().certain_mm3, max / 4.0);
}

#[test]
fn exact_smallest_positive_volume() {
    let zero = Vec3(0.0, 0.0, 0.0);
    let tiny = f64::from_bits(1);
    let stock = Stock::new(zero, Vec3(tiny, 2.0, 0.5), [1; 3]).unwrap();
    let bounds = stock.volume_bounds();
    assert_eq!(bounds.certain_mm3, tiny);
    assert_eq!(bounds.possible_mm3, tiny);

    let max = f64::MAX;
    let stock = Stock::new(zero, Vec3(max, 2.0, 0.5), [1; 3]).unwrap();
    assert_eq!(stock.volume_bounds().possible_mm3, max);
    assert_eq!(
        Stock::new(zero, Vec3(max, 2.0, 1.0), [1; 3]).unwrap_err(),
        StockError::Bounds
    );
    assert_eq!(
        Stock::new(zero, Vec3(tiny, 0.25, 2.0), [1; 3]).unwrap_err(),
        StockError::Bounds
    );
}

#[test]
fn opposed_tool_axes_have_a_unique_joint_sweep() {
    let tip = Vec3(0.0, 0.0, 0.0);
    let stock = Stock::new(tip, Vec3(1.0, 1.0, 1.0), [1; 3]).unwrap();
    let tool = tool(1.0, 0.25, 0.25);
    let machine = machine_at(
        tip,
        &tool,
        vec![RotaryAxis {
            name: "B".into(),
            side: Side::Head,
            direction: Vec3(0.0, 1.0, 0.0),
            pivot_mm: tip,
            kind: RotaryKind::Bounded,
            travel_deg: Travel {
                min: -360.0,
                max: 360.0,
                margin: 0.0,
            },
            max_rate: None,
            max_accel: None,
            load: None,
        }],
    );
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![0.0],
    };
    let end = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![180.0],
    };
    assert!(stock
        .cut_at_joints(&machine, &tool, &IDENTITY, &end)
        .is_ok());
    assert!(stock
        .cut_sweep(&machine, &tool, &IDENTITY, &start, &end, 2)
        .is_ok());

    let midpoint_blank = Stock::new(Vec3(0.4, 0.0, 0.0), Vec3(0.6, 0.1, 0.1), [1; 3]).unwrap();
    assert_eq!(
        midpoint_blank
            .cut_sweep(&machine, &tool, &IDENTITY, &start, &end, 2)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Empty)
    );
    let full_turn = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![360.0],
    };
    assert_eq!(
        midpoint_blank
            .cut_sweep(&machine, &tool, &IDENTITY, &start, &full_turn, 4)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Empty)
    );
}

#[test]
fn refuses_invalid_stock_and_motion() {
    let zero = Vec3(0.0, 0.0, 0.0);
    let max = Vec3(1.0, 1.0, 1.0);
    assert_eq!(
        Stock::new(zero, zero, [1; 3]).unwrap_err(),
        StockError::Bounds
    );
    assert_eq!(
        Stock::new(zero, max, [0, 1, 1]).unwrap_err(),
        StockError::Resolution
    );
    assert_eq!(
        Stock::new(zero, max, [u32::MAX; 3]).unwrap_err(),
        StockError::Resolution
    );
    let stock = blank(4);
    let tool = tool(1.0, 0.5, 0.5);
    let machine = machine_at(zero, &tool, vec![]);
    let start = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![],
    };
    assert!(matches!(
        stock.cut_at(&tool, pose(zero, zero)),
        Err(StockError::Placement(_))
    ));
    assert_eq!(
        stock
            .cut_sweep(&machine, &tool, &IDENTITY, &start, &start, 0)
            .unwrap_err(),
        StockError::SweepSteps
    );
    let malformed = JointPose {
        linear_mm: [0.0; 3],
        rotary_deg: vec![1.0],
    };
    assert!(matches!(
        stock.cut_sweep(&machine, &tool, &IDENTITY, &start, &malformed, 4),
        Err(StockError::Kinematics(_))
    ));
    assert!(matches!(
        stock.cut_at_joints(&machine, &tool, &IDENTITY, &malformed),
        Err(StockError::Kinematics(_))
    ));
}

#[test]
fn multi_frustum_cutter_clears_cells_straddling_profile_seam() {
    // Two-frustum cylindrical cutter split at z = 1.0 mm; cell spans z = [0.5, 1.5]
    // directly across the seam vertex.
    let multi = ToolSegment {
        profile: vec![
            ProfilePoint {
                z_mm: 0.0,
                radius_mm: 1.0,
            },
            ProfilePoint {
                z_mm: 1.0,
                radius_mm: 1.0,
            },
            ProfilePoint {
                z_mm: 2.0,
                radius_mm: 1.0,
            },
        ],
    };
    let assembly = ToolAssembly::new(
        4.0,
        Cutter {
            segment: multi,
            cutting_length_mm: 2.0,
        },
        segment(2.0, 1.0, 3.0, 1.0),
        segment(3.0, 1.5, 4.0, 1.5),
        segment(4.0, 2.0, 5.0, 2.0),
    )
    .unwrap();
    let stock = Stock::new(Vec3(-0.2, -0.2, 0.5), Vec3(0.2, 0.2, 1.5), [1; 3]).unwrap();
    let cut = stock
        .cut_at(&assembly, pose(Vec3(0.0, 0.0, 0.0), Vec3(0.0, 0.0, 1.0)))
        .unwrap();
    assert_eq!(cut.material_at([0; 3]), Some(Material::Empty));
}
