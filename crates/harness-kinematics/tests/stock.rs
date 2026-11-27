#![allow(clippy::unwrap_used)]

use std::f64::consts::PI;

use harness_kinematics::{
    stock::{Material, Stock, StockError},
    JointPose, LinearAxis, Machine, MachineProfile, ProfilePoint, RotaryAxis, Side, ToolAssembly,
    ToolPose, ToolSegment, Travel, Vec3,
};

const BLANK_VOLUME: f64 = 64.0;

fn blank(n: u32) -> Stock {
    Stock::new(Vec3(0.0, 0.0, 0.0), Vec3(4.0, 4.0, 4.0), [n; 3]).unwrap()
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
    ToolAssembly::new(
        length + 2.0,
        segment(0.0, r0, length, r1),
        segment(length, 1.0, length + 1.0, 1.0),
        segment(length + 1.0, 1.0, length + 2.0, 1.0),
        segment(length + 2.0, 1.0, length + 3.0, 1.0),
    )
    .unwrap()
}

fn pose(tip_mm: Vec3, axis: Vec3) -> ToolPose {
    ToolPose { tip_mm, axis }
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
fn tilted_taper_matches_frustum_volume_without_subtracting_the_shank() {
    let (radius0, radius1, length) = (0.3, 0.7, 1.5);
    let tool = tool(length, radius0, radius1);
    let x = Vec3(1.0, 0.0, 0.0);
    let y = Vec3(0.0, 1.0, 0.0);
    let z = Vec3(0.0, 0.0, 1.0);
    let pivot = Vec3(1.0, 2.0, 1.0);
    let machine = Machine::new(MachineProfile {
        linear: [("X", x), ("Y", y), ("Z", z)].map(|(name, direction)| LinearAxis {
            name: name.into(),
            direction,
            travel_mm: Travel {
                min: -5.0,
                max: 5.0,
            },
        }),
        rotary: vec![RotaryAxis {
            name: "B".into(),
            side: Side::Head,
            direction: y,
            pivot_mm: pivot,
            travel_deg: Travel {
                min: -90.0,
                max: 90.0,
            },
        }],
        spindle_nose_mm: pivot + z * tool.gauge_length_mm(),
        tool_axis: z,
    })
    .unwrap();
    let solved = machine
        .forward(
            &JointPose {
                linear_mm: [0.0; 3],
                rotary_deg: vec![45.0],
            },
            &tool,
        )
        .unwrap();
    let stock = blank(96).cut_at(&tool, solved).unwrap();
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
    let axis = Vec3(0.0, 0.0, 1.0);
    let start = pose(Vec3(1.0, 2.0, 0.5), axis);
    let end = pose(Vec3(3.0, 2.0, 0.5), axis);
    let tool = tool(length, radius, radius);
    let initial = blank(64);
    let coarse = initial.cut_sweep(&tool, start, end, 1).unwrap();
    let stock = initial.cut_sweep(&tool, start, end, 16).unwrap();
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
    let start = pose(tip, Vec3(1.0, 0.0, 0.0));
    let end = pose(tip, Vec3(0.0, 1.0, 0.0));
    let cell = [38, 38, 16];
    let endpoints = initial
        .cut_at(&tool, start)
        .unwrap()
        .cut_at(&tool, end)
        .unwrap();
    let coarse = initial.cut_sweep(&tool, start, end, 1).unwrap();
    let fine = initial.cut_sweep(&tool, start, end, 8).unwrap();
    assert_eq!(endpoints.material_at(cell), Some(Material::Certain));
    assert_eq!(coarse.material_at(cell), Some(Material::Possible));
    assert_eq!(fine.material_at(cell), Some(Material::Empty));
    assert_eq!(
        fine.cut_at(&tool, start).unwrap().material_at(cell),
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
fn near_opposed_sweep_has_a_unique_interpolation() {
    let tip = Vec3(0.0, 0.0, 0.0);
    let stock = Stock::new(tip, Vec3(1.0, 1.0, 1.0), [1; 3]).unwrap();
    let tool = tool(1.0, 0.25, 0.25);
    let start = pose(tip, Vec3(0.0, 0.0, 1.0));
    let end = pose(tip, Vec3(5e-11, 0.0, -1.0));
    assert!(stock.cut_at(&tool, end).is_ok());
    assert!(stock.cut_sweep(&tool, start, end, 2).is_ok());

    let midpoint_blank = Stock::new(Vec3(0.4, 0.0, 0.0), Vec3(0.6, 0.1, 0.1), [1; 3]).unwrap();
    assert_eq!(
        midpoint_blank
            .cut_sweep(&tool, start, end, 2)
            .unwrap()
            .material_at([0; 3]),
        Some(Material::Empty)
    );
    let subnormal_offset = pose(tip, Vec3(f64::from_bits(1), 0.0, -1.0));
    assert!(stock.cut_sweep(&tool, start, subnormal_offset, 2).is_ok());

    let component = std::f64::consts::FRAC_1_SQRT_2;
    let diagonal = pose(tip, Vec3(component, component, 0.0));
    let scaled_opposite = pose(tip, diagonal.axis * -(1.0 + f64::EPSILON));
    assert_eq!(
        stock
            .cut_sweep(&tool, diagonal, scaled_opposite, 2)
            .unwrap_err(),
        StockError::OpposedAxes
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
    let start = pose(zero, Vec3(0.0, 0.0, 1.0));
    assert!(matches!(
        stock.cut_at(&tool, pose(zero, zero)),
        Err(StockError::Placement(_))
    ));
    assert_eq!(
        stock.cut_sweep(&tool, start, start, 0).unwrap_err(),
        StockError::SweepSteps
    );
    let backwards = pose(zero, Vec3(0.0, 0.0, -1.0));
    assert_eq!(
        stock.cut_sweep(&tool, start, backwards, 4).unwrap_err(),
        StockError::OpposedAxes
    );
}
