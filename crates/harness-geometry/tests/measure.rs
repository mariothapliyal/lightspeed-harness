//! The fixed test parts, measured against hand maths and against a second
//! method (OCCT's own STL export of the same model, read by the mesh code).
//!
//! The fixtures were written by scripts/make_geometry_fixtures.py.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::f64::consts::PI;

use harness_core::geometry::{
    FeatureKind, GeometryInput, GeometryReport, GeometryWorker, SectionKind,
};
use harness_core::LengthUnit;
use harness_geometry::LocalGeometryWorker;

struct Expected {
    name: &'static str,
    volume: f64,
    area: f64,
    min: [f64; 3],
    max: [f64; 3],
    /// (kind, diameter, length, through)
    features: &'static [(FeatureKind, f64, f64, Option<bool>)],
}

fn parts() -> Vec<Expected> {
    vec![
        Expected {
            name: "block",
            volume: 40.0 * 30.0 * 20.0,
            area: 2.0 * (40.0 * 30.0 + 40.0 * 20.0 + 30.0 * 20.0),
            min: [-20.0, -15.0, -10.0],
            max: [20.0, 15.0, 10.0],
            features: &[],
        },
        Expected {
            name: "plate_with_hole",
            volume: 100.0 * 60.0 * 10.0 - PI * 10.0 * 10.0 * 10.0,
            // The hole removes two discs of 100 pi and adds a wall of 2 pi 10 x 10.
            area: 2.0 * (100.0 * 60.0 + 100.0 * 10.0 + 60.0 * 10.0),
            min: [-50.0, -30.0, -5.0],
            max: [50.0, 30.0, 5.0],
            features: &[(FeatureKind::Hole, 20.0, 10.0, Some(true))],
        },
        Expected {
            name: "cylinder",
            volume: PI * 15.0 * 15.0 * 50.0,
            area: 2.0 * PI * 15.0 * 15.0 + 2.0 * PI * 15.0 * 50.0,
            min: [-15.0, -15.0, 0.0],
            max: [15.0, 15.0, 50.0],
            features: &[(FeatureKind::Boss, 30.0, 50.0, None)],
        },
        Expected {
            name: "l_bracket",
            // Profile 60 x 8 plus 8 x 42, 25 deep; perimeter 220.
            volume: (60.0 * 8.0 + 8.0 * 42.0) * 25.0,
            area: 2.0 * (60.0 * 8.0 + 8.0 * 42.0) + 220.0 * 25.0,
            min: [0.0, 0.0, 0.0],
            max: [60.0, 25.0, 50.0],
            features: &[],
        },
        Expected {
            name: "blind_hole",
            volume: 50.0 * 50.0 * 30.0 - PI * 5.0 * 5.0 * 15.0,
            // The floor replaces the disc taken from the top; the wall is 2 pi 5 x 15.
            area: 2.0 * 50.0 * 50.0 + 4.0 * 50.0 * 30.0 + 2.0 * PI * 5.0 * 15.0,
            min: [-25.0, -25.0, -15.0],
            max: [25.0, 25.0, 15.0],
            features: &[(FeatureKind::Hole, 10.0, 15.0, Some(false))],
        },
        Expected {
            name: "two_blind_holes",
            // Two holes on one axis, drilled 10 deep from each face.
            volume: 50.0 * 50.0 * 30.0 - 2.0 * PI * 5.0 * 5.0 * 10.0,
            area: 2.0 * 50.0 * 50.0 + 4.0 * 50.0 * 30.0 + 2.0 * (2.0 * PI * 5.0 * 10.0),
            min: [-25.0, -25.0, -15.0],
            max: [25.0, 25.0, 15.0],
            features: &[
                (FeatureKind::Hole, 10.0, 10.0, Some(false)),
                (FeatureKind::Hole, 10.0, 10.0, Some(false)),
            ],
        },
    ]
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn inspect(name: &str, media_type: &str, unit: Option<LengthUnit>) -> GeometryReport {
    LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type,
            bytes: &fixture(name),
            declared_unit: unit,
        })
        .unwrap()
}

fn close(a: f64, b: f64, relative: f64) -> bool {
    (a - b).abs() <= relative * a.abs().max(b.abs()).max(1.0)
}

#[test]
fn exact_measurements_match_hand_maths() {
    for part in parts() {
        let report = inspect(&format!("{}.step", part.name), "model/step", None);
        assert!(report.valid, "{}: {:?}", part.name, report.findings);
        assert!(
            report.findings.is_empty(),
            "{}: {:?}",
            part.name,
            report.findings
        );
        assert_eq!(report.source_unit, LengthUnit::Millimetre);
        let m = report.measurements.unwrap();
        assert!(
            close(m.volume_mm3, part.volume, 1e-9),
            "{} volume {} vs {}",
            part.name,
            m.volume_mm3,
            part.volume
        );
        assert!(
            close(m.area_mm2, part.area, 1e-9),
            "{} area {} vs {}",
            part.name,
            m.area_mm2,
            part.area
        );
        for axis in 0..3 {
            assert!(
                close(m.bbox_min_mm[axis], part.min[axis], 1e-9),
                "{} min {:?}",
                part.name,
                m.bbox_min_mm
            );
            assert!(
                close(m.bbox_max_mm[axis], part.max[axis], 1e-9),
                "{} max {:?}",
                part.name,
                m.bbox_max_mm
            );
        }
        assert_eq!(
            report.features.len(),
            part.features.len(),
            "{}: {:?}",
            part.name,
            report.features
        );
        for (feature, (kind, diameter, length, through)) in
            report.features.iter().zip(part.features)
        {
            assert_eq!(feature.kind, *kind, "{}", part.name);
            assert!(close(feature.diameter_mm, *diameter, 1e-9), "{}", part.name);
            assert!(close(feature.length_mm, *length, 1e-9), "{}", part.name);
            assert_eq!(feature.through, *through, "{}", part.name);
        }
    }
}

#[test]
fn mesh_measurements_agree_with_hand_maths_and_the_exact_method() {
    for part in parts() {
        let mesh = inspect(
            &format!("{}.stl", part.name),
            "model/stl",
            Some(LengthUnit::Millimetre),
        );
        assert!(mesh.valid, "{}: {:?}", part.name, mesh.findings);
        let m = mesh.measurements.unwrap();
        // The mesh is a chordal approximation, so it agrees to a tolerance.
        assert!(
            close(m.volume_mm3, part.volume, 1e-3),
            "{} mesh volume {} vs {}",
            part.name,
            m.volume_mm3,
            part.volume
        );
        assert!(
            close(m.area_mm2, part.area, 1e-3),
            "{} mesh area {} vs {}",
            part.name,
            m.area_mm2,
            part.area
        );
        let exact = inspect(&format!("{}.step", part.name), "model/step", None)
            .measurements
            .unwrap();
        assert_eq!(
            exact.compare(&m, 0.005, 0.05),
            Vec::<String>::new(),
            "{}",
            part.name
        );
    }
}

#[test]
fn a_blind_hole_ending_in_a_drill_point_is_not_through() {
    // The point's cone closes the hole as a flat floor would; the hole is the
    // 15 mm drilled to full diameter, and the cone is left out of its length.
    let features = inspect("drilled_blind_hole.step", "model/step", None).features;
    let [hole] = features.as_slice() else {
        panic!("{features:?}");
    };
    assert_eq!(hole.kind, FeatureKind::Hole);
    assert!(
        close(hole.diameter_mm, 10.0, 1e-9) && close(hole.length_mm, 15.0, 1e-9),
        "{hole:?}"
    );
    assert_eq!(hole.through, Some(false));
}

#[test]
fn a_drill_point_closes_only_the_hole_it_ends() {
    // One axis: a hole through the top wall, a drilled blind hole below the gap.
    let features = inspect("through_over_drilled.step", "model/step", None).features;
    let mut ends: Vec<(f64, Option<bool>)> = features
        .iter()
        .map(|f| (f.axis_origin_mm[2], f.through))
        .collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(
        ends,
        [(-10.0, Some(false)), (5.0, Some(true))],
        "{features:?}"
    );
}

#[test]
fn a_drill_point_breaking_out_through_a_slope_leaves_the_hole_open() {
    let features = inspect("drill_point_breakout.step", "model/step", None).features;
    let [hole] = features.as_slice() else {
        panic!("{features:?}");
    };
    assert_eq!(hole.through, Some(true), "{hole:?}");
}

#[test]
fn holes_that_cross_are_each_found_whole() {
    // Each bore has a window where the other crosses it; its own circle still closes both ends.
    let features = inspect("crossing_holes.step", "model/step", None).features;
    let mut found: Vec<([f64; 3], f64, f64, Option<bool>)> = features
        .iter()
        .map(|f| (f.axis_direction, f.diameter_mm, f.length_mm, f.through))
        .collect();
    found.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
    assert_eq!(
        found,
        [
            ([0.0, 1.0, 0.0], 10.0, 50.0, Some(true)),
            ([1.0, 0.0, 0.0], 10.0, 50.0, Some(true)),
        ],
        "{features:?}"
    );
}

/// Each hole in `name` as (axis, diameter, length, through), sorted by axis.
fn holes_by_axis(name: &str) -> Vec<([f64; 3], f64, f64, Option<bool>)> {
    let features = inspect(name, "model/step", None).features;
    let mut found: Vec<_> = features
        .iter()
        .map(|f| (f.axis_direction, f.diameter_mm, f.length_mm, f.through))
        .collect();
    found.sort_by(|a, b| {
        (a.0[0], a.0[1])
            .partial_cmp(&(b.0[0], b.0[1]))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    found
}

#[test]
fn a_smaller_hole_cut_in_two_by_a_bigger_one_is_found_whole() {
    assert_eq!(
        holes_by_axis("crossing_bores_unequal.step"),
        [
            ([0.0, 1.0, 0.0], 8.0, 50.0, Some(true)),
            ([1.0, 0.0, 0.0], 14.0, 50.0, Some(true)),
        ]
    );
}

#[test]
fn three_holes_crossing_are_each_found_whole() {
    assert_eq!(
        holes_by_axis("crossing_bores_three.step"),
        [
            ([0.0, 0.0, 1.0], 8.0, 50.0, Some(true)),
            ([0.0, 1.0, 0.0], 10.0, 50.0, Some(true)),
            ([1.0, 0.0, 0.0], 10.0, 50.0, Some(true)),
        ]
    );
}

#[test]
fn holes_in_touching_solids_are_one_each() {
    let features = inspect("stacked_plates.step", "model/step", None).features;
    let mut found: Vec<(f64, f64, Option<bool>)> = features
        .iter()
        .map(|f| (f.axis_origin_mm[2], f.length_mm, f.through))
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(
        found,
        [(0.0, 10.0, Some(true)), (10.0, 10.0, Some(true))],
        "{features:?}"
    );
}

#[test]
fn a_pin_in_another_solid_does_not_close_a_hole() {
    let features = inspect("pinned_plates.step", "model/step", None).features;
    let holes: Vec<Option<bool>> = features
        .iter()
        .filter(|f| f.kind == FeatureKind::Hole)
        .map(|f| f.through)
        .collect();
    assert_eq!(holes, [Some(true), Some(true)], "{features:?}");
}

#[test]
fn a_drill_point_breaking_out_into_a_relief_leaves_the_hole_open() {
    let features = inspect("drill_point_relief.step", "model/step", None).features;
    let [hole] = features.as_slice() else {
        panic!("{features:?}");
    };
    assert_eq!(hole.through, Some(true), "{hole:?}");
}

#[test]
fn a_drill_point_breaking_into_a_cove_leaves_the_hole_open() {
    // Half round, three quarters round, and three quarters round with lips shortened by bevels:
    // the cove opens onto the underside.
    for name in [
        "drill_point_cove.step",
        "drill_point_deep_cove.step",
        "drill_point_tapered_cove.step",
    ] {
        let features = inspect(name, "model/step", None).features;
        let holes: Vec<_> = features
            .iter()
            .filter(|f| f.kind == FeatureKind::Hole)
            .collect();
        let [hole] = holes.as_slice() else {
            panic!("{name}: {features:?}");
        };
        assert_eq!(hole.through, Some(true), "{name}: {hole:?}");
    }
}

#[test]
fn a_drill_point_crossed_by_a_hole_stays_closed() {
    let features = inspect("drill_point_crossed.step", "model/step", None).features;
    let point = features
        .iter()
        .find(|f| f.kind == FeatureKind::Hole && (f.diameter_mm - 10.0).abs() < 1e-6);
    assert_eq!(point.and_then(|f| f.through), Some(false), "{features:?}");
}

#[test]
fn a_drill_point_breaking_out_of_a_round_shaft_leaves_the_hole_open() {
    let features = inspect("drill_point_shaft.step", "model/step", None).features;
    let holes: Vec<_> = features
        .iter()
        .filter(|f| f.kind == FeatureKind::Hole)
        .collect();
    let [hole] = holes.as_slice() else {
        panic!("{features:?}");
    };
    assert_eq!(hole.through, Some(true), "{hole:?}");
}

#[test]
fn feature_identifiers_are_stable_and_distinct() {
    let first = inspect("plate_with_hole.step", "model/step", None).features;
    let again = inspect("plate_with_hole.step", "model/step", None).features;
    assert_eq!(first[0].id, again[0].id);
    assert!(first[0].id.starts_with("hole-"));
    let other = inspect("blind_hole.step", "model/step", None).features;
    assert_ne!(first[0].id, other[0].id);
    let coaxial = inspect("two_blind_holes.step", "model/step", None).features;
    assert_ne!(coaxial[0].id, coaxial[1].id);
}

#[test]
fn units_are_explicit_at_the_boundary() {
    let step = fixture("block.step");
    // A STEP file in mm read as if it were inches is refused, not rescaled.
    let refused = LocalGeometryWorker.inspect(&GeometryInput {
        media_type: "model/step",
        bytes: &step,
        declared_unit: Some(LengthUnit::Inch),
    });
    assert!(refused.is_err());
    // An STL has no unit of its own and is refused without one.
    let refused = LocalGeometryWorker.inspect(&GeometryInput {
        media_type: "model/stl",
        bytes: &fixture("block.stl"),
        declared_unit: None,
    });
    assert!(refused.is_err());
    // The same STL declared in inches measures 25.4 cubed times larger.
    let inches = inspect("block.stl", "model/stl", Some(LengthUnit::Inch))
        .measurements
        .unwrap();
    assert!(close(inches.volume_mm3, 24000.0 * 25.4f64.powi(3), 1e-6));
    // A STEP file whose unit is inches is scaled to millimetres.
    // As exporters write it: the inch is defined as 25.4 of an SI millimetre.
    let text = String::from_utf8(step)
        .unwrap()
        .replace(
            "( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )",
            "( CONVERSION_BASED_UNIT('INCH',#900) LENGTH_UNIT() NAMED_UNIT(*) )",
        )
        .replacen(
            "ENDSEC;\nEND-ISO",
            "#900=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#901);\n#901=( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );\nENDSEC;\nEND-ISO",
            1,
        );
    assert!(text.contains("#901="));
    let report = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: text.as_bytes(),
            declared_unit: Some(LengthUnit::Inch),
        })
        .unwrap();
    assert_eq!(report.source_unit, LengthUnit::Inch);
    assert!(close(
        report.measurements.unwrap().volume_mm3,
        24000.0 * 25.4f64.powi(3),
        1e-9
    ));
    // A second context that assigns the millimetre basis itself makes the
    // file mixed-unit, which is refused rather than scaled as inches.
    let mixed = text.replacen(
        "ENDSEC;\nEND-ISO",
        "#902=( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#901)) REPRESENTATION_CONTEXT('','') );\nENDSEC;\nEND-ISO",
        1,
    );
    let simple = text.replacen(
        "ENDSEC;\nEND-ISO",
        "#902=GLOBAL_UNIT_ASSIGNED_CONTEXT('','',(#901));\nENDSEC;\nEND-ISO",
        1,
    );
    for mixed in [mixed, simple] {
        assert!(LocalGeometryWorker
            .inspect(&GeometryInput {
                media_type: "model/step",
                bytes: mixed.as_bytes(),
                declared_unit: Some(LengthUnit::Inch),
            })
            .is_err());
    }
    // A STEP file that does not state its unit is refused.
    let text = String::from_utf8(fixture("block.step")).unwrap().replace(
        "( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )",
        "NAMED_UNIT2()",
    );
    assert!(LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: text.as_bytes(),
            declared_unit: None
        })
        .is_err());
}

/// A list that names one face, loop or edge over and over makes a small file
/// stand for a huge model. It is refused while it is read, not after the
/// model has been built in memory.
#[test]
fn a_small_file_that_repeats_its_faces_and_edges_is_refused_at_once() {
    const TIMES: usize = 60;
    let mut text = String::from_utf8(fixture("block.step")).unwrap();
    let plain = text.len();
    for list in ["CLOSED_SHELL('',(", "ADVANCED_FACE('',(", "EDGE_LOOP('',("] {
        let mut repeated = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(list) {
            let (before, from) = rest.split_at(at + list.len());
            let (items, after) = from.split_at(from.find(')').unwrap());
            repeated.push_str(before);
            repeated.push_str(&vec![items; TIMES].join(","));
            rest = after;
        }
        repeated.push_str(rest);
        assert!(repeated.len() > text.len(), "{list} was not found");
        text = repeated;
    }
    // 6 faces, 6 loops and 24 edges, each list 60 times over: about 5 million edges.
    assert!(text.len() < plain * 40, "{} bytes", text.len());
    let started = std::time::Instant::now();
    let error = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: text.as_bytes(),
            declared_unit: None,
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("over and over"), "{error}");
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
}

#[test]
fn a_shell_with_a_missing_face_is_invalid() {
    let text = String::from_utf8(fixture("block.step")).unwrap();
    // Drop the last face from the closed shell.
    let start = text.find("CLOSED_SHELL('',(").unwrap();
    let end = start + text[start..].find("));").unwrap();
    let faces = &text[start..end];
    let cut = faces.rfind(",#").unwrap();
    let damaged = format!("{}{}", &text[..start + cut], &text[end..]);
    let report = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: damaged.as_bytes(),
            declared_unit: None,
        })
        .unwrap();
    assert!(!report.valid);
    assert!(
        report.findings.iter().any(|f| f.contains("not closed")),
        "{:?}",
        report.findings
    );
}

#[test]
fn a_body_that_is_not_read_is_refused_not_left_out() {
    let text = String::from_utf8(fixture("block.step")).unwrap().replacen(
        "ENDSEC;\nEND-ISO",
        "#990=BREP_WITH_VOIDS('',#991,());\nENDSEC;\nEND-ISO",
        1,
    );
    let refused = LocalGeometryWorker.inspect(&GeometryInput {
        media_type: "model/step",
        bytes: text.as_bytes(),
        declared_unit: None,
    });
    assert!(refused.is_err());
}

#[test]
fn renders_are_svg_drawings() {
    for (name, media_type, unit) in [
        ("plate_with_hole.step", "model/step", None),
        (
            "plate_with_hole.stl",
            "model/stl",
            Some(LengthUnit::Millimetre),
        ),
    ] {
        let svg = LocalGeometryWorker
            .render(&GeometryInput {
                media_type,
                bytes: &fixture(name),
                declared_unit: unit,
            })
            .unwrap();
        let text = String::from_utf8(svg).unwrap();
        assert!(text.starts_with("<svg"));
        assert!(text.contains("<polyline"));
        assert!(text.contains("Isometric"));
    }
}

#[test]
fn thin_walls_and_floors_are_found_between_opposed_flat_faces() {
    let bracket = inspect("l_bracket.step", "model/step", None);
    let found: Vec<_> = bracket
        .thin_sections
        .iter()
        .map(|s| (s.kind, s.thickness_mm, s.span_mm, s.centre_mm, s.normal))
        .collect();
    // The base is 60 x 25 x 8 with the 8 mm upright standing on its first 8 mm,
    // so the two faces of the base overlap over 52 x 25. The Y faces of the L
    // profile are 25 apart over a 60 x 50 rectangle: too thick to count.
    assert_eq!(
        found,
        vec![
            (
                SectionKind::Floor,
                8.0,
                [52.0, 25.0],
                [34.0, 12.5, 4.0],
                [0.0, 0.0, 1.0]
            ),
            (
                SectionKind::Wall,
                8.0,
                [42.0, 25.0],
                [4.0, 12.5, 29.0],
                [1.0, 0.0, 0.0]
            ),
        ],
        "{:?}",
        bracket.thin_sections
    );
    let plate = inspect("plate_with_hole.step", "model/step", None);
    assert_eq!(plate.thin_sections.len(), 1);
    assert_eq!(plate.thin_sections[0].kind, SectionKind::Floor);
    assert_eq!(plate.thin_sections[0].thickness_mm, 10.0);
    assert_eq!(plate.thin_sections[0].span_mm, [100.0, 60.0]);
    for name in ["block", "cylinder", "blind_hole", "two_blind_holes"] {
        let report = inspect(&format!("{name}.step"), "model/step", None);
        assert!(
            report.thin_sections.is_empty(),
            "{name}: {:?}",
            report.thin_sections
        );
    }
    assert!(
        inspect("l_bracket.stl", "model/stl", Some(LengthUnit::Millimetre))
            .thin_sections
            .is_empty()
    );
    let again = inspect("l_bracket.step", "model/step", None);
    assert_eq!(again.thin_sections, bracket.thin_sections);
    assert!(bracket
        .thin_sections
        .iter()
        .all(|s| s.id.starts_with(match s.kind {
            SectionKind::Wall => "wall-",
            SectionKind::Floor => "floor-",
        })));
}

#[test]
fn a_fin_is_held_only_at_its_foot() {
    let fin = inspect("fin.step", "model/step", None);
    let found: Vec<_> = fin
        .thin_sections
        .iter()
        .map(|s| (s.thickness_mm, s.span_mm, s.span_directions[0], s.attached))
        .collect();
    let held_at_foot = [[true, false], [false, false]];
    assert_eq!(
        found,
        [
            (2.0, [40.0, 5.0], [0.0, 0.0, 1.0], held_at_foot),
            (5.0, [40.0, 2.0], [0.0, 0.0, 1.0], held_at_foot),
        ]
    );
}

#[test]
fn reports_stored_before_thin_sections_read_back_with_none() {
    let mut stored = serde_json::to_value(inspect("block.step", "model/step", None)).unwrap();
    stored.as_object_mut().unwrap().remove("thin_sections");
    let report: GeometryReport = serde_json::from_value(stored).unwrap();
    assert!(report.thin_sections.is_empty());
}

#[test]
fn round_floors_slanted_gussets_and_grooved_floors_reach_their_full_width() {
    // 2 mm floors under 8 mm blind holes: 4:1, so each is reported, across its diameter.
    let holes = inspect("blind_hole_floors.step", "model/step", None);
    let floors: Vec<_> = holes
        .thin_sections
        .iter()
        .filter(|s| s.thickness_mm == 2.0)
        .collect();
    assert_eq!(floors.len(), 4, "{:?}", holes.thin_sections);
    for floor in &floors {
        assert!(floor.span_mm[1] > 7.9, "{floor:?}");
        assert!(floor.attached.iter().flatten().all(|&a| a), "{floor:?}");
    }
    // The gusset's largest piece reaches out to its slanted edge, held by the base and
    // the upright only.
    let gusset = inspect("gusset.step", "model/step", None);
    let largest = gusset
        .thin_sections
        .iter()
        .max_by(|a, b| a.span_mm[1].total_cmp(&b.span_mm[1]));
    let Some(largest) = largest else {
        panic!("no gusset");
    };
    assert_eq!(largest.thickness_mm, 2.0);
    assert!(largest.span_mm[1] > 30.0, "{largest:?}");
    assert_eq!(
        largest.attached.iter().flatten().filter(|&&a| a).count(),
        2,
        "{largest:?}"
    );
    // A 0.8 mm groove in a 2 mm floor: one piece, at the 1.2 mm web under the groove.
    let grooved = inspect("grooved_floor.step", "model/step", None);
    assert_eq!(
        grooved.thin_sections.len(),
        1,
        "{:?}",
        grooved.thin_sections
    );
    assert!((grooved.thin_sections[0].thickness_mm - 1.2).abs() < 1e-9);
    assert_eq!(grooved.thin_sections[0].span_mm, [80.0, 80.0]);
}

#[test]
fn a_fin_turned_on_a_round_base_is_held_at_its_foot() {
    let fin = inspect("round_fin.step", "model/step", None);
    let walls: Vec<_> = fin
        .thin_sections
        .iter()
        .filter(|s| s.kind == SectionKind::Wall)
        .map(|s| {
            (
                (s.thickness_mm * 1e6).round() / 1e6,
                s.span_mm[0],
                s.attached,
            )
        })
        .collect();
    let held_at_foot = [[true, false], [false, false]];
    assert_eq!(
        walls,
        [(5.0, 40.0, held_at_foot), (2.0, 40.0, held_at_foot)],
        "{:?}",
        fin.thin_sections
    );
}

#[test]
fn one_mm_walls_and_floors_are_found() {
    let wall = inspect("thin_wall.step", "model/step", None);
    let found: Vec<_> = wall
        .thin_sections
        .iter()
        .map(|s| (s.kind, s.thickness_mm, s.span_mm, s.attached))
        .collect();
    assert_eq!(
        found,
        [(
            SectionKind::Wall,
            1.0,
            [20.0, 20.0],
            [[false, false], [true, false]]
        )]
    );
    let floor = inspect("thin_floor.step", "model/step", None);
    let found: Vec<_> = floor
        .thin_sections
        .iter()
        .map(|s| (s.kind, s.thickness_mm, s.span_mm, s.attached))
        .collect();
    let all_round = [[true, true], [true, true]];
    assert_eq!(found, [(SectionKind::Floor, 1.0, [30.0, 30.0], all_round)]);
}

#[test]
fn a_round_web_above_the_base_is_found() {
    let web = inspect("round_web.step", "model/step", None);
    let floors: Vec<_> = web
        .thin_sections
        .iter()
        .filter(|s| s.thickness_mm < 3.0)
        .collect();
    assert_eq!(floors.len(), 1, "{:?}", web.thin_sections);
    let floor = floors[0];
    assert_eq!(floor.kind, SectionKind::Floor);
    assert!((floor.thickness_mm - 2.0).abs() < 1e-9);
    assert!((floor.centre_mm[2] - 11.0).abs() < 1e-9);
    assert!(
        floor.span_mm.iter().all(|s| (s - 20.0).abs() < 0.2),
        "{floor:?}"
    );
    assert_eq!(floor.attached, [[true, true], [true, true]]);
}

#[test]
fn step_refuses_assembly_transforms_bogus_unit_factors_and_zero_radius_and_accepts_complex_solid() {
    let block = String::from_utf8(fixture("block.step")).unwrap();
    // Assembly / placement transform entities are refused instead of mismeasuring raw coords.
    let assembly = block.replacen(
        "ENDSEC;\nEND-ISO",
        "#990=NEXT_ASSEMBLY_USAGE_OCCURRENCE('1','','',#1,#2,$);\nENDSEC;\nEND-ISO",
        1,
    );
    assert!(LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: assembly.as_bytes(),
            declared_unit: None,
        })
        .is_err());

    // A MAPPED_ITEM that moves its shape is refused; one mapping it in place, as an
    // AP242 notes view does, changes no coordinate and is read.
    let mapped = |target: &str| {
        block.replacen(
            "ENDSEC;\nEND-ISO",
            &format!(
                "#990=CARTESIAN_POINT('',(0.,0.,0.));\n#991=AXIS2_PLACEMENT_3D('',#990,$,$);\n\
                 #992=CARTESIAN_POINT('',(5.,0.,0.));\n#993=AXIS2_PLACEMENT_3D('',#992,$,$);\n\
                 #994=REPRESENTATION_MAP(#991,#995);\n#995=REPRESENTATION('',(),#991);\n\
                 #996=MAPPED_ITEM('',#994,{target});\nENDSEC;\nEND-ISO"
            ),
            1,
        )
    };
    for (target, read) in [("#993", false), ("#991", true)] {
        let bytes = mapped(target);
        let result = LocalGeometryWorker.inspect(&GeometryInput {
            media_type: "model/step",
            bytes: bytes.as_bytes(),
            declared_unit: None,
        });
        assert_eq!(result.is_ok(), read, "{target}: {result:?}");
    }

    // A CONVERSION_BASED_UNIT named 'INCH' with a bogus factor (10.0 mm instead of 25.4 mm) is refused.
    let bogus_inch = block
        .replace(
            "( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )",
            "( CONVERSION_BASED_UNIT('INCH',#900) LENGTH_UNIT() NAMED_UNIT(*) )",
        )
        .replacen(
            "ENDSEC;\nEND-ISO",
            "#900=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(10.0),#901);\n#901=( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );\nENDSEC;\nEND-ISO",
            1,
        );
    assert!(LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: bogus_inch.as_bytes(),
            declared_unit: Some(LengthUnit::Inch),
        })
        .is_err());

    // Zero-radius cylinder is refused cleanly.
    let cyl = String::from_utf8(fixture("cylinder.step")).unwrap();
    let zero_cyl = cyl.replacen(",15.);", ",0.);", 1);
    assert_ne!(zero_cyl, cyl);
    assert!(LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: zero_cyl.as_bytes(),
            declared_unit: None,
        })
        .is_err());

    // Complex MANIFOLD_SOLID_BREP is still discovered via entity.record(...).
    let complex = block.replacen(
        "#15 = MANIFOLD_SOLID_BREP('',#16);",
        "#15 = ( GEOMETRIC_REPRESENTATION_ITEM() MANIFOLD_SOLID_BREP('',#16) );",
        1,
    );
    assert_ne!(complex, block);
    let rep = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/step",
            bytes: complex.as_bytes(),
            declared_unit: None,
        })
        .unwrap();
    assert!(rep.valid);
}

#[test]
fn stl_handles_negative_zero_welding_bom_uppercase_and_far_from_origin_volume() {
    let make_box_ascii = |dx: f64, neg_zero_on_first: bool, bom_upper: bool| -> Vec<u8> {
        let (x0, x1) = (dx, dx + 10.0);
        let (y0, y1) = (dx, dx + 10.0);
        let (z0, z1) = (dx, dx + 10.0);
        let tris = [
            // bottom (z0)
            ([x0, y0, z0], [x0, y1, z0], [x1, y1, z0]),
            ([x0, y0, z0], [x1, y1, z0], [x1, y0, z0]),
            // top (z1)
            ([x0, y0, z1], [x1, y0, z1], [x1, y1, z1]),
            ([x0, y0, z1], [x1, y1, z1], [x0, y1, z1]),
            // -x
            ([x0, y0, z0], [x0, y0, z1], [x0, y1, z1]),
            ([x0, y0, z0], [x0, y1, z1], [x0, y1, z0]),
            // +x
            ([x1, y0, z0], [x1, y1, z0], [x1, y1, z1]),
            ([x1, y0, z0], [x1, y1, z1], [x1, y0, z1]),
            // -y
            ([x0, y0, z0], [x1, y0, z0], [x1, y0, z1]),
            ([x0, y0, z0], [x1, y0, z1], [x0, y0, z1]),
            // +y
            ([x0, y1, z0], [x0, y1, z1], [x1, y1, z1]),
            ([x0, y1, z0], [x1, y1, z1], [x1, y1, z0]),
        ];
        let mut s = String::new();
        if bom_upper {
            s.push('\u{FEFF}');
            s.push_str("  SOLID BOX\n");
        } else {
            s.push_str("solid box\n");
        }
        let vkw = if bom_upper { "VERTEX" } else { "vertex" };
        for (i, (a, b, c)) in tris.into_iter().enumerate() {
            s.push_str("facet normal 0 0 0\nouter loop\n");
            for (j, p) in [a, b, c].into_iter().enumerate() {
                if neg_zero_on_first && i == 0 && j == 0 {
                    s.push_str(&format!("{vkw} -0.0 -0.0 -0.0\n"));
                } else {
                    s.push_str(&format!("{vkw} {} {} {}\n", p[0], p[1], p[2]));
                }
            }
            s.push_str("endloop\nendfacet\n");
        }
        s.push_str(if bom_upper {
            "ENDSOLID BOX\n"
        } else {
            "endsolid box\n"
        });
        s.into_bytes()
    };

    // Mixed -0.0 and +0.0 vertices must weld cleanly into a closed watertight mesh.
    let neg_zero = make_box_ascii(0.0, true, false);
    let rep = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/stl",
            bytes: &neg_zero,
            declared_unit: Some(LengthUnit::Millimetre),
        })
        .unwrap();
    assert!(rep.valid, "{:?}", rep.findings);
    assert!(close(rep.measurements.unwrap().volume_mm3, 1000.0, 1e-6));

    // UTF-8 BOM + leading whitespace + uppercase SOLID/VERTEX/ENDSOLID must parse as ASCII STL.
    let bom_upper = make_box_ascii(0.0, false, true);
    let rep = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/stl",
            bytes: &bom_upper,
            declared_unit: Some(LengthUnit::Millimetre),
        })
        .unwrap();
    assert!(rep.valid, "{:?}", rep.findings);

    // Far-from-origin box keeps exact volume via vertex-origin shifting.
    let far = make_box_ascii(100_000.0, false, false);
    let rep = LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/stl",
            bytes: &far,
            declared_unit: Some(LengthUnit::Millimetre),
        })
        .unwrap();
    assert!(rep.valid, "{:?}", rep.findings);
    assert!(close(rep.measurements.unwrap().volume_mm3, 1000.0, 1e-5));

    // Malicious binary STL header with u32::MAX triangles fails cleanly without overflow.
    let mut bad_bin = vec![0u8; 84];
    bad_bin[80..84].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(LocalGeometryWorker
        .inspect(&GeometryInput {
            media_type: "model/stl",
            bytes: &bad_bin,
            declared_unit: Some(LengthUnit::Millimetre),
        })
        .is_err());
}

/// Every Ø10 drill-point hole in `name` reads blind: a smaller hole crossing its point keeps it closed.
fn drill_points_stay_closed(name: &str, count: usize) {
    let features = inspect(name, "model/step", None).features;
    let points: Vec<_> = features
        .iter()
        .filter(|f| f.kind == FeatureKind::Hole && (f.diameter_mm - 10.0).abs() < 1e-6)
        .collect();
    assert_eq!(points.len(), count, "{features:?}");
    for point in points {
        assert_eq!(point.through, Some(false), "{point:?}");
        assert!((point.length_mm - 15.0).abs() < 1e-6, "{point:?}");
    }
}

#[test]
fn a_drill_point_crossed_by_a_hole_across_a_round_shaft_stays_closed() {
    drill_points_stay_closed("drill_point_shaft_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_hole_ending_on_bevels_stays_closed() {
    drill_points_stay_closed("drill_point_bevel_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_keyed_bore_stays_closed() {
    drill_points_stay_closed("drill_point_keyed_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_bore_whose_keyway_ends_at_a_slant_stays_closed() {
    drill_points_stay_closed("drill_point_slant_keyed_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_bore_with_two_keyways_in_line_stays_closed() {
    drill_points_stay_closed("drill_point_two_keyed_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_bore_keyed_along_both_sides_stays_closed() {
    drill_points_stay_closed("drill_point_side_keyed_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_wider_bore_with_three_keyways_stays_closed() {
    drill_points_stay_closed("drill_point_three_keyed_crossed.step", 1);
}

#[test]
fn a_hole_drilled_off_a_coves_axis_that_comes_out_through_the_cove_is_through() {
    let features = inspect("drill_point_offset_cove.step", "model/step", None).features;
    let holes: Vec<_> = features
        .iter()
        .filter(|f| f.kind == FeatureKind::Hole && (f.diameter_mm - 4.0).abs() < 1e-6)
        .collect();
    assert_eq!(holes.len(), 1, "{features:?}");
    assert_eq!(holes[0].through, Some(true), "{:?}", holes[0]);
}

#[test]
fn a_drill_point_whose_flank_alone_breaks_into_a_slotted_bores_whole_side_stays_closed() {
    let features = inspect("drill_point_flank_slotted.step", "model/step", None).features;
    let holes: Vec<_> = features
        .iter()
        .filter(|f| f.kind == FeatureKind::Hole && (f.diameter_mm - 10.0).abs() < 1e-6)
        .collect();
    assert_eq!(holes.len(), 1, "{features:?}");
    assert_eq!(holes[0].through, Some(false), "{:?}", holes[0]);
}

#[test]
fn a_drill_point_crossed_by_a_bore_with_a_slot_milled_down_its_side_stays_closed() {
    drill_points_stay_closed("drill_point_top_slot_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_bore_with_a_closed_slot_across_its_side_stays_closed() {
    drill_points_stay_closed("drill_point_side_slot_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_bore_with_closed_slots_across_both_sides_stays_closed() {
    drill_points_stay_closed("drill_point_two_side_slots_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_bore_over_a_closed_slot_stays_closed() {
    drill_points_stay_closed("drill_point_under_slot_crossed.step", 1);
}

#[test]
fn a_drill_point_over_a_slot_with_a_pilot_hole_in_its_floor_stays_closed() {
    drill_points_stay_closed("drill_point_under_slot_piloted.step", 1);
    drill_points_stay_closed("drill_point_side_pocket_piloted.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_slit_hole_stays_closed() {
    drill_points_stay_closed("drill_point_slit_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_by_a_relieved_hole_stays_closed() {
    drill_points_stay_closed("drill_point_relieved_crossed.step", 1);
}

#[test]
fn a_drill_point_crossed_between_two_reliefs_stays_closed() {
    drill_points_stay_closed("drill_point_two_reliefs_crossed.step", 1);
}

#[test]
fn drill_points_joined_by_a_passage_stay_closed() {
    drill_points_stay_closed("drill_points_joined.step", 2);
}

#[test]
fn blind_holes_meeting_one_cross_hole_from_both_sides_are_not_one_through_hole() {
    // Material lies between their floors; each breaks into the cross hole's side, so neither
    // closes all the way round and neither is reported.
    assert_eq!(
        holes_by_axis("blind_holes_offset_cross.step"),
        [([1.0, 0.0, 0.0], 10.0, 50.0, Some(true))]
    );
}

#[test]
fn a_blind_hole_whose_floor_has_its_own_copy_of_the_rim_edge_is_not_through() {
    // blind_hole.step with the floor's rim given a second, identical edge:
    // the floor shares no edge id with the bore, as in an unsewn export.
    for name in ["blind_hole.step", "blind_hole_unsewn.step"] {
        let features = inspect(name, "model/step", None).features;
        let [hole] = features.as_slice() else {
            panic!("{name}: {features:?}");
        };
        assert_eq!(hole.through, Some(false), "{name}: {hole:?}");
    }
}
