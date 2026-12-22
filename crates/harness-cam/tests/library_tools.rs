//! A job manifest names a tool from the hub's tool library.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use harness_cam::ToolDeclaration;
use harness_core::canonical;
use harness_core::ids::ActorId;
use harness_core::research::ResearchState;
use harness_core::tooling::{ToolingEnv, ToolingEvent, ToolingState};
use harness_core::{CutterId, HolderId, ToolAssemblyId};
use harness_kinematics::{ProfilePoint, ToolSegment};
use serde_json::json;

/// Checks and applies each record as the hub would.
fn library(gauge_measured_mm: f64) -> ToolingState {
    let profiles = BTreeMap::new();
    let artifacts = BTreeMap::new();
    let research = ResearchState::default();
    let env = ToolingEnv {
        machine_profiles: &profiles,
        artifacts: &artifacts,
        research: &research,
    };
    let cutter: harness_core::tooling::CutterSpec = serde_json::from_value(json!({
        "kind": "flat", "diameter_mm": 10.0, "shank_diameter_mm": 10.0, "flutes": 3,
        "cutting_length_mm": 22.0, "overall_length_mm": 75.0, "substrate": "carbide"
    }))
    .unwrap();
    let holder: harness_core::tooling::HolderSpec = serde_json::from_value(json!({
        "kind": "collet_chuck", "interface": "BT30", "clamp_min_mm": 6.0, "clamp_max_mm": 12.0,
        "projection_mm": 40.0, "min_grip_mm": 20.0,
        "body": [{"z_mm": 0.0, "radius_mm": 12.0}, {"z_mm": 40.0, "radius_mm": 16.0}]
    }))
    .unwrap();
    let assembly: harness_core::tooling::AssemblySpec = serde_json::from_value(json!({
        "cutter": "em10", "serial": "em10-001", "holder": "bt30-er", "stick_out_mm": 35.0,
        "gauge_tolerance_mm": 0.05, "diameter_tolerance_mm": 0.02
    }))
    .unwrap();
    let records = [
        ToolingEvent::CutterDefined {
            cutter: CutterId::parse("em10").unwrap(),
            digest: canonical::digest(&cutter).unwrap(),
            spec: cutter,
        },
        ToolingEvent::HolderDefined {
            holder: HolderId::parse("bt30-er").unwrap(),
            digest: canonical::digest(&holder).unwrap(),
            spec: holder,
        },
        ToolingEvent::Assembled {
            assembly: ToolAssemblyId::parse("t1").unwrap(),
            digest: canonical::digest(&assembly).unwrap(),
            spec: assembly,
        },
        ToolingEvent::Measured {
            assembly: ToolAssemblyId::parse("t1").unwrap(),
            measurement: serde_json::from_value(json!({
                "gauge_length_mm": gauge_measured_mm, "diameter_mm": 9.995,
                "method": "presetter", "instrument": "presetter PS-1"
            }))
            .unwrap(),
        },
    ];
    let mut state = ToolingState::default();
    let actor = ActorId::parse("mario").unwrap();
    for record in &records {
        state.check(record, &env).unwrap();
        state.apply(record, &actor, 1).unwrap();
    }
    state
}

fn nose() -> ToolSegment {
    ToolSegment {
        profile: vec![
            ProfilePoint {
                z_mm: 0.0,
                radius_mm: 24.0,
            },
            ProfilePoint {
                z_mm: 20.0,
                radius_mm: 24.0,
            },
        ],
    }
}

#[test]
fn a_manifest_built_from_a_library_tool_compiles() {
    let state = library(75.01);
    let engine = state
        .engine_tool(&ToolAssemblyId::parse("t1").unwrap(), &nose())
        .unwrap();
    let mut manifest = common::sample_facing_manifest();
    let tool = ToolDeclaration::from_library("tool-em10-3f", 1, &engine);
    assert_eq!(tool.gauge_length_mm, 75.0);
    assert_eq!(tool.settings.measured_gauge_mm, Some(75.01));
    assert!(tool.structural_sections.is_empty());
    // The library's cutter says nothing about its centre, so neither does the
    // tool, and it will not be plunged.
    assert_eq!(tool.centre_cutting, None);
    manifest.tools = vec![tool.clone()];
    // The sample operation sets a deflection limit, and the library holds no
    // stiffness, so the manifest is refused until the job states the sections.
    let refused = manifest.compile().unwrap_err();
    assert!(
        refused.to_string().contains("structural_sections"),
        "{refused}"
    );
    let mut with_sections = tool;
    with_sections.structural_sections = vec![harness_cutting::MaterialToolSection {
        length_mm: 35.0,
        diameter_mm: 8.0,
        youngs_modulus_gpa: 600.0,
        poissons_ratio: 0.22,
    }];
    manifest.tools = vec![with_sections];
    manifest.compile().unwrap();
}

#[test]
fn a_library_tool_measured_out_of_tolerance_gives_no_declaration() {
    let state = library(75.3);
    let error = state
        .engine_tool(&ToolAssemblyId::parse("t1").unwrap(), &nose())
        .unwrap_err();
    assert!(error.to_string().contains("tolerance"), "{error}");
}
