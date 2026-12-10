//! Tool management proof (docs/20-tool-management.md): cutter and holder
//! definitions, the engine tool model built from them, and every rule the hub
//! enforces, each refused with a useful message. Everything replays from the log.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;

use harness_core::canonical;
use harness_core::hub::Clock;
use harness_core::tooling::engine;
use harness_core::tooling::{CutterSpec, HolderSpec, ToolingCommand};
use harness_core::{
    ActorId, Command, Context, CutterId, Digest, HolderId, Hub, Role, TenantId, ToolResult,
};
use harness_kinematics::{ProfilePoint, ToolAssembly, ToolSegment};
use serde_json::{json, Value};

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_797_000_000_000
    }
}

fn hub(root: &Path) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock)).with_shop(TenantId::parse("shop").unwrap())
}

fn staff() -> Context {
    Context {
        tenant: TenantId::parse("shop").unwrap(),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn run(hub: &Hub, command: ToolingCommand) -> ToolResult {
    hub.execute(&staff(), Command::Tooling(command))
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{result:#?}");
    result
}

fn refused(result: &ToolResult, needle: &str) {
    assert!(!result.ok, "accepted: {result:#?}");
    assert!(
        result.summary.contains(needle),
        "{:?} does not mention {needle:?}",
        result.summary
    );
    assert!(result.recovery_hint.is_some());
}

fn seq(hub: &Hub) -> u64 {
    hub.state(&staff().tenant).unwrap().seq
}

/// A 6 mm, 3-flute carbide flat end mill on a 6 mm shank.
fn flat_json() -> Value {
    json!({
        "kind": "flat", "diameter_mm": 6.0, "shank_diameter_mm": 6.0, "flutes": 3,
        "cutting_length_mm": 15.0, "overall_length_mm": 50.0, "substrate": "carbide",
        "coating": "AlTiN", "maker": "Example Tools", "part_number": "EM-6-3F"
    })
}

fn with(mut base: Value, changes: Value) -> Value {
    for (key, value) in changes.as_object().unwrap() {
        if value.is_null() {
            base.as_object_mut().unwrap().remove(key);
        } else {
            base[key] = value.clone();
        }
    }
    base
}

fn cutter_spec(value: Value) -> CutterSpec {
    serde_json::from_value(value).unwrap()
}

fn ball() -> CutterSpec {
    cutter_spec(with(flat_json(), json!({"kind": "ball"})))
}

fn bull_nose() -> CutterSpec {
    cutter_spec(with(
        flat_json(),
        json!({"kind": "bull_nose", "diameter_mm": 10.0, "shank_diameter_mm": 10.0,
               "corner_radius_mm": 1.0, "cutting_length_mm": 22.0, "overall_length_mm": 72.0}),
    ))
}

/// One cutter of every kind, including a 0.5 mm flat on a 3.175 mm shank with a reduced neck.
fn every_kind() -> Vec<CutterSpec> {
    vec![
        cutter_spec(flat_json()),
        cutter_spec(with(
            flat_json(),
            json!({"diameter_mm": 0.5, "shank_diameter_mm": 3.175, "flutes": 2,
                   "cutting_length_mm": 1.5, "reach_mm": 4.0, "neck_diameter_mm": 0.45,
                   "overall_length_mm": 38.0}),
        )),
        ball(),
        bull_nose(),
        cutter_spec(with(
            flat_json(),
            json!({"kind": "drill", "flutes": 2, "point_angle_deg": 118.0, "cutting_length_mm": 28.0,
                   "overall_length_mm": 66.0, "substrate": "HSS"}),
        )),
        cutter_spec(with(
            flat_json(),
            json!({"kind": "spot_drill", "flutes": 2, "point_angle_deg": 90.0}),
        )),
        cutter_spec(with(
            flat_json(),
            json!({"kind": "chamfer", "point_angle_deg": 90.0, "tip_diameter_mm": 0.5}),
        )),
        cutter_spec(with(
            flat_json(),
            json!({"kind": "engraving", "diameter_mm": 3.175, "shank_diameter_mm": 3.175,
                   "flutes": 1, "point_angle_deg": 30.0, "tip_diameter_mm": 0.1,
                   "cutting_length_mm": 6.0}),
        )),
    ]
}

fn holder_json() -> Value {
    json!({
        "kind": "collet_chuck", "interface": "BT30", "clamp_min_mm": 3.0, "clamp_max_mm": 10.0,
        "projection_mm": 40.0,
        "body": [{"z_mm": 0.0, "radius_mm": 10.0}, {"z_mm": 15.0, "radius_mm": 10.0},
                 {"z_mm": 15.0, "radius_mm": 16.0}, {"z_mm": 40.0, "radius_mm": 16.0}],
        "min_grip_mm": 15.0, "mass_g": 820.0
    })
}

fn holder_spec(value: Value) -> HolderSpec {
    serde_json::from_value(value).unwrap()
}

fn seg(points: &[(f64, f64)]) -> ToolSegment {
    ToolSegment {
        profile: points
            .iter()
            .map(|&(z_mm, radius_mm)| ProfilePoint { z_mm, radius_mm })
            .collect(),
    }
}

fn define_cutter(id: &str, spec: CutterSpec) -> ToolingCommand {
    ToolingCommand::DefineCutter {
        cutter: CutterId::parse(id).unwrap(),
        spec,
    }
}

fn define_holder(id: &str, spec: HolderSpec) -> ToolingCommand {
    ToolingCommand::DefineHolder {
        holder: HolderId::parse(id).unwrap(),
        spec,
    }
}

#[test]
fn every_kind_builds_a_cutter_the_engine_accepts() {
    for spec in every_kind() {
        let built = engine::cutter(&spec).unwrap();
        let profile = &built.cutter.segment.profile;
        let reach = spec.reach();
        let last = profile.last().unwrap();
        assert_eq!(profile.first().unwrap().z_mm, 0.0, "{spec:?}");
        assert_eq!(last.z_mm, reach, "{spec:?}");
        // The full radius is a vertex, as harness-cam's nominal-diameter check needs.
        let largest = profile.iter().map(|p| p.radius_mm).fold(0.0, f64::max);
        assert_eq!(2.0 * largest, spec.diameter_mm.get(), "{spec:?}");
        let shank = 0.5 * spec.shank_diameter_mm.get();
        let assembly = ToolAssembly::new(
            reach + 20.0 + 25.0,
            built.cutter.clone(),
            seg(&[(reach, shank), (reach + 20.0, shank)]),
            seg(&[(reach + 20.0, 10.0), (reach + 45.0, 16.0)]),
            seg(&[(reach + 45.0, 25.0), (reach + 70.0, 25.0)]),
        )
        .and_then(|tool| tool.with_cutter_radial_tolerance(0.0, built.chord_gap_mm));
        assert!(assembly.is_ok(), "{spec:?}: {assembly:?}");
        let arcs = matches!(spec.kind.as_str(), "ball" | "bull_nose");
        assert_eq!(built.chord_gap_mm > 0.0, arcs, "{spec:?}");
    }
}

/// Radius of a polyline profile at height `z`, taking the larger value at a step.
fn polyline_radius(profile: &[ProfilePoint], z: f64) -> f64 {
    profile
        .windows(2)
        .filter(|pair| pair[0].z_mm <= z && z <= pair[1].z_mm && pair[0].z_mm < pair[1].z_mm)
        .map(|pair| {
            let t = (z - pair[0].z_mm) / (pair[1].z_mm - pair[0].z_mm);
            pair[0].radius_mm + t * (pair[1].radius_mm - pair[0].radius_mm)
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

#[test]
fn chorded_arcs_stay_inside_the_exact_arc_and_within_the_reported_gap() {
    for (spec, radius, corner) in [(ball(), 3.0, 3.0), (bull_nose(), 5.0, 1.0)] {
        let built = engine::cutter(&spec).unwrap();
        let profile = &built.cutter.segment.profile;
        let base = radius - corner;
        let mut largest_gap = 0.0_f64;
        for i in 0..=20_000 {
            let z = corner * f64::from(i) / 20_000.0;
            let exact = base
                + (corner * corner - (corner - z) * (corner - z))
                    .max(0.0)
                    .sqrt();
            let drawn = polyline_radius(profile, z);
            assert!(
                drawn <= exact + 1e-12,
                "z {z}: drawn {drawn} > exact {exact}"
            );
            assert!(
                exact - drawn <= built.chord_gap_mm,
                "z {z}: gap {} > reported {}",
                exact - drawn,
                built.chord_gap_mm
            );
            largest_gap = largest_gap.max(exact - drawn);
        }
        // The reported gap is a bound, not a loose guess.
        assert!(
            largest_gap > 0.95 * built.chord_gap_mm,
            "sampled {largest_gap}, reported {}",
            built.chord_gap_mm
        );
    }
}

#[test]
fn a_definition_is_recorded_with_its_hash_and_a_second_one_needs_a_new_id() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let spec = cutter_spec(flat_json());
    let result = ok(run(&hub, define_cutter("em6", spec.clone())));
    let digest = Digest::parse(result.metadata["digest"].as_str().unwrap()).unwrap();
    assert_eq!(digest, canonical::digest(&spec).unwrap());
    let state = hub.state(&staff().tenant).unwrap();
    let record = &state.tooling.cutters[&CutterId::parse("em6").unwrap()];
    assert_eq!(record.digest, digest);
    assert_eq!(record.by.as_str(), "mario");

    let before = seq(&hub);
    refused(&run(&hub, define_cutter("em6", ball())), "already defined");
    assert_eq!(seq(&hub), before);
    ok(run(
        &hub,
        define_holder("bt30-er", holder_spec(holder_json())),
    ));
    refused(
        &run(&hub, define_holder("bt30-er", holder_spec(holder_json()))),
        "already defined",
    );
}

#[test]
fn each_bad_cutter_definition_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cases = [
        (json!({"diameter_mm": 0.0}), "diameter_mm"),
        (json!({"diameter_mm": -6.0}), "more than zero"),
        (json!({"flutes": 0}), "flutes"),
        (json!({"flutes": 129}), "flutes"),
        (json!({"overall_length_mm": 15.0}), "overall_length_mm"),
        (json!({"reach_mm": 20.0}), "neither"),
        (
            json!({"reach_mm": 20.0, "neck_diameter_mm": 6.5}),
            "no larger than the cutting diameter",
        ),
        (
            json!({"reach_mm": 15.0, "neck_diameter_mm": 5.0}),
            "longer than the cutting length",
        ),
        (
            json!({"kind": "ball", "cutting_length_mm": 2.0}),
            "at least its radius",
        ),
        (
            json!({"kind": "bull_nose"}),
            "must declare its corner radius",
        ),
        (
            json!({"kind": "bull_nose", "corner_radius_mm": 3.0}),
            "less than the radius",
        ),
        (json!({"corner_radius_mm": 0.5}), "only for a bull-nose"),
        (json!({"kind": "drill"}), "must declare its point angle"),
        (
            json!({"kind": "drill", "point_angle_deg": 180.0}),
            "less than 180",
        ),
        (json!({"point_angle_deg": 118.0}), "not used by a flat"),
        (
            json!({"kind": "drill", "point_angle_deg": 118.0, "tip_diameter_mm": 0.2}),
            "only for a chamfer",
        ),
        (
            json!({"kind": "chamfer", "point_angle_deg": 90.0, "tip_diameter_mm": 6.0}),
            "less than the diameter",
        ),
        (
            json!({"kind": "engraving", "point_angle_deg": 10.0, "cutting_length_mm": 5.0}),
            "length of the point",
        ),
        (json!({"substrate": "  "}), "substrate"),
        (json!({"mass_g": 0.0}), "mass_g"),
    ];
    for (changes, needle) in cases {
        let spec = cutter_spec(with(flat_json(), changes.clone()));
        let before = seq(&hub);
        refused(&run(&hub, define_cutter("bad", spec)), needle);
        assert_eq!(seq(&hub), before, "{changes}");
    }
}

#[test]
fn each_bad_holder_definition_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cases = [
        (json!({"interface": ""}), "interface"),
        (
            json!({"clamp_min_mm": 12.0}),
            "clamp_min_mm must be no more",
        ),
        (json!({"projection_mm": 0.0}), "projection_mm"),
        (
            json!({"body": [{"z_mm": 0.0, "radius_mm": 10.0}]}),
            "declare 2 to 64 points",
        ),
        (
            json!({"body": [{"z_mm": 0.0, "radius_mm": 10.0}, {"z_mm": 30.0, "radius_mm": 10.0}]}),
            "end at z equal to projection_mm",
        ),
        (
            json!({"body": [{"z_mm": 0.0, "radius_mm": 10.0}, {"z_mm": 30.0, "radius_mm": 10.0},
                            {"z_mm": 20.0, "radius_mm": 10.0}, {"z_mm": 40.0, "radius_mm": 10.0}]}),
            "never decrease",
        ),
        (
            json!({"body": [{"z_mm": 0.0, "radius_mm": 4.0}, {"z_mm": 40.0, "radius_mm": 16.0}]}),
            "as wide as the largest shank",
        ),
        (json!({"min_grip_mm": -1.0}), "min_grip_mm"),
    ];
    for (changes, needle) in cases {
        let spec = holder_spec(with(holder_json(), changes.clone()));
        let before = seq(&hub);
        refused(&run(&hub, define_holder("bad", spec)), needle);
        assert_eq!(seq(&hub), before, "{changes}");
    }
}

#[test]
fn a_customer_cannot_use_tool_management() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let customer = Context {
        role: Role::Customer,
        ..staff()
    };
    let result = hub.execute(
        &customer,
        Command::Tooling(define_cutter("em6", cutter_spec(flat_json()))),
    );
    refused(&result, "staff-only");
    assert_eq!(seq(&hub), 0);
}

#[test]
fn tooling_replays_from_the_log_and_stays_inside_its_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let live = {
        let hub = hub(dir.path());
        for (n, spec) in every_kind().into_iter().enumerate() {
            ok(run(&hub, define_cutter(&format!("c{n}"), spec)));
        }
        ok(run(
            &hub,
            define_holder("bt30-er", holder_spec(holder_json())),
        ));
        hub.state(&staff().tenant).unwrap()
    };
    let reopened = hub(dir.path());
    assert_eq!(reopened.verify(&staff().tenant).unwrap(), live);
    assert_eq!(live.tooling.cutters.len(), 8);
    let other = TenantId::parse("globex").unwrap();
    assert!(reopened.state(&other).unwrap().tooling.is_empty());
}
