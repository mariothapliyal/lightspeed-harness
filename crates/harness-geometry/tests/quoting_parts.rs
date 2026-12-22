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
