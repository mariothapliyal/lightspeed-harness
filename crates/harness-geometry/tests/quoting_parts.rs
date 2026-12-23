//! What the reader finds on the parts quoting and job drafting turn on, from
//! `scripts/make_quote_fixtures.py`. Expected values are worked by hand.

#![allow(clippy::unwrap_used)]

use std::f64::consts::PI;

use harness_core::geometry::{Feature, GeometryInput, GeometryReport, GeometryWorker};
use harness_geometry::LocalGeometryWorker;

fn inspect(name: &str) -> GeometryReport {
    let path = format!("{}/tests/fixtures/{name}.step", env!("CARGO_MANIFEST_DIR"));
    let report = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: &std::fs::read(path).unwrap(),
            declared_unit: None,
        })
        .unwrap();
    assert!(report.valid, "{name}: {:?}", report.findings);
    report
}

fn volume(report: &GeometryReport) -> f64 {
    report.measurements.as_ref().unwrap().volume_mm3
}

fn hole(name: &str) -> Feature {
    let report = inspect(name);
    assert_eq!(report.features.len(), 1, "{name}");
    report.features.into_iter().next().unwrap()
}

/// Whether the end of `hole` towards `up` is open, and the other.
fn opens(hole: &Feature, up: [f64; 3]) -> [bool; 2] {
    let along: f64 = hole.axis_direction.iter().zip(up).map(|(a, b)| a * b).sum();
    assert!((along.abs() - 1.0).abs() < 1e-9);
    let [near, far] = hole.open_ends.unwrap();
    if along > 0.0 {
        [far, near]
    } else {
        [near, far]
    }
}

#[test]
fn a_hole_says_which_of_its_ends_are_open() {
    let through = hole("offset_hole_plate");
    assert_eq!(through.open_ends, Some([true, true]));
    assert_eq!(through.through, Some(true));
    let from_above = hole("tall_blind_hole");
    assert_eq!(opens(&from_above, [0.0, 0.0, 1.0]), [true, false]);
    assert_eq!(from_above.through, Some(false));
    // The same hole in a part turned over opens below.
    assert_eq!(
        opens(&hole("underside_hole"), [0.0, 0.0, 1.0]),
        [false, true]
    );
    assert_eq!(opens(&hole("side_hole"), [1.0, 0.0, 0.0]), [true, false]);
}

#[test]
fn the_pocketed_blocks_measure_as_drawn() {
    // A corner of radius r leaves (1 - pi/4) r^2 of the square corner standing.
    let pocket = |radius: f64| (30.0 * 24.0 - (4.0 - PI) * radius * radius) * 20.0;
    for (name, block, radius) in [
        ("square_pocket", 60.0 * 60.0 * 40.0, 0.0),
        ("round_pocket", 60.0 * 60.0 * 40.0, 5.0),
        ("round_window", 60.0 * 60.0 * 20.0, 5.0),
    ] {
        let found = volume(&inspect(name));
        let drawn = block - pocket(radius);
        assert!(
            (found - drawn).abs() < 1e-6 * drawn,
            "{name}: {found} against {drawn}"
        );
    }
}

/// Each corner's radius, depth and which of its lower and upper ends are open.
fn corners(name: &str) -> Vec<(f64, f64, [bool; 2])> {
    inspect(name)
        .corners
        .iter()
        .map(|corner| {
            assert!(
                (corner.direction[2] - 1.0).abs() < 1e-9,
                "{name}: {corner:?}"
            );
            (corner.radius_mm, corner.depth_mm, corner.open_ends)
        })
        .collect()
}

#[test]
fn a_pockets_corners_are_found_with_their_radius_depth_and_open_ends() {
    for (name, radius, depth, open_ends) in [
        ("square_pocket", 0.0, 20.0, [false, true]),
        ("round_pocket", 5.0, 20.0, [false, true]),
        ("round_window", 5.0, 20.0, [true, true]),
    ] {
        let found = corners(name);
        assert_eq!(found.len(), 4, "{name}: {found:?}");
        for (r, d, open) in found {
            assert!(
                (r - radius).abs() < 1e-9 && (d - depth).abs() < 1e-9,
                "{name}: {r} {d}"
            );
            assert_eq!(open, open_ends, "{name}");
        }
    }
    // The 80 mm pocket over a thin floor has four, 10 mm deep, and the groove in
    // that floor, closed at both ends by the pocket's walls, four more.
    let mut grooved = corners("grooved_floor");
    grooved.sort_by(|a, b| a.1.total_cmp(&b.1));
    let depths: Vec<f64> = grooved.iter().map(|(_, depth, _)| *depth).collect();
    for (depth, drawn) in depths
        .iter()
        .zip([0.8, 0.8, 0.8, 0.8, 10.0, 10.0, 10.0, 10.0])
    {
        assert!((depth - drawn).abs() < 1e-9, "{depths:?}");
    }
    assert_eq!(depths.len(), 8);
    // One is where the drawing has it: 15 - 5 / sqrt 2 ... from the centre.
    let report = inspect("round_pocket");
    let drawn = |half: f64| half - 5.0 + 5.0 / 2.0_f64.sqrt();
    assert!(report.corners.iter().any(|corner| {
        let [x, y, z] = corner.origin_mm;
        (x - drawn(15.0)).abs() < 1e-6 && (y - drawn(12.0)).abs() < 1e-6 && z.abs() < 1e-9
    }));
}

/// The fillets along the floor of a slot are open upward, however deep it is: a
/// tool with a rounded end cuts them from above, not one running along the slot.
#[test]
fn the_fillets_along_a_deep_slots_floor_are_not_corners() {
    let report = inspect("filleted_slot");
    // The block less the slot, and two fillets of (1 - pi/4) 2^2 left in it.
    let drawn = (40.0 * 30.0 - 10.0 * 20.0 + 2.0 * (4.0 - PI)) * 80.0;
    assert!((volume(&report) - drawn).abs() < 1e-6 * drawn);
    assert_eq!(report.corners, []);
}

/// A step, a rib and a groove open to the side can be cut square by standing the
/// tool on one wall, and a drilled hole has no corners.
#[test]
fn corners_a_tool_can_reach_from_the_side_are_not_reported() {
    for name in [
        "block",
        "l_bracket",
        "plate_with_hole",
        "blind_hole",
        "thin_wall",
        "fin",
        "gusset",
        "crossing_holes",
        "stacked_plates",
        "underside_hole",
    ] {
        assert_eq!(inspect(name).corners, [], "{name}");
    }
}
