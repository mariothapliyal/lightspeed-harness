//! Tool management proof (docs/20-tool-management.md): cutter and holder
//! definitions, the engine tool model built from them, and every rule the hub
//! enforces, each refused with a useful message. Everything replays from the log.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;

use harness_core::canonical;
use harness_core::hub::Clock;
use harness_core::tooling::engine;
use harness_core::tooling::{AssemblySpec, CutterSpec, HolderSpec, ToolingCommand};
use harness_core::{
    ActorId, Command, Context, CutterId, Digest, HolderId, Hub, Role, TenantId, ToolAssemblyId,
    ToolResult,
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

#[test]
fn chorded_arcs_stay_inside_the_exact_arc_and_within_the_reported_gap() {
    for (spec, radius, corner) in [(ball(), 3.0, 3.0), (bull_nose(), 5.0, 1.0)] {
        let built = engine::cutter(&spec).unwrap();
        let profile = &built.cutter.segment.profile;
        let base = radius - corner;
        let exact = |z: f64| {
            base + (corner * corner - (corner - z) * (corner - z))
                .max(0.0)
                .sqrt()
        };
        let arc: Vec<_> = profile.iter().filter(|p| p.z_mm <= corner).collect();
        assert!(arc.len() <= engine::MAX_ARC_CHORDS + 1, "{}", arc.len());
        assert!(built.chord_gap_mm <= engine::ARC_TARGET_GAP_MM + 1e-12);
        let mut largest_gap = 0.0_f64;
        // Every chord, sampled densely along its own length.
        for pair in arc.windows(2) {
            let (low, high) = (pair[0], pair[1]);
            assert!(low.z_mm < high.z_mm);
            for i in 0..=400 {
                let t = f64::from(i) / 400.0;
                let z = low.z_mm + t * (high.z_mm - low.z_mm);
                let drawn = low.radius_mm + t * (high.radius_mm - low.radius_mm);
                assert!(drawn <= exact(z) + 1e-12, "z {z}: drawn {drawn} > exact");
                largest_gap = largest_gap.max(exact(z) - drawn);
            }
        }
        assert!(
            largest_gap <= built.chord_gap_mm,
            "sampled {largest_gap} > reported {}",
            built.chord_gap_mm
        );
        // The reported gap is a bound, not a loose guess.
        assert!(
            largest_gap > 0.99 * built.chord_gap_mm,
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
        shop_floor(&hub);
        ok(run(&hub, assemble("t1", "em6-001", 30.0)));
        ok(run(&hub, measure("t1", 70.2)));
        ok(run(&hub, measure("t1", 70.01)));
        ok(run(&hub, load("t1", "mill-1", 2)));
        ok(run(&hub, assemble("t2", "em6-002", 30.0)));
        ok(run(&hub, dismantle("t2")));
        ok(run(&hub, set_life("em6-001", Some(60.0), Some(500))));
        ok(run(&hub, record_use("em6-001", Some(12.25), Some(8))));
        ok(run(&hub, set_status("em6-002", "worn")));
        promoted_practice(&hub, "feed-measured", "em6-feed-measured", "measured");
        ok(run(
            &hub,
            record_feeds(
                "em6",
                with(
                    feeds_json("measured", 10000.0),
                    json!({"practice": "em6-feed-measured"}),
                ),
            ),
        ));
        hub.state(&staff().tenant).unwrap()
    };
    // The same lookups, run before and after reopening, give the same answers.
    let lookups = || {
        vec![
            find("mill-1", json!({"material": "6061"})),
            check_job("mill-1", json!([{"assembly": "t1", "station": 2}])),
            ToolingCommand::Show {
                assembly: tool("t1"),
            },
            feeds("em6", Some("6061"), Some("mill-1")),
            ToolingCommand::Overview,
        ]
    };
    let answers = |hub: &Hub| -> Vec<(String, Value)> {
        lookups()
            .into_iter()
            .map(|command| {
                let result = ok(run(hub, command));
                (
                    result.summary,
                    serde_json::to_value(&result.metadata).unwrap(),
                )
            })
            .collect()
    };
    let before = answers(&hub(dir.path()));
    let reopened = hub(dir.path());
    assert_eq!(reopened.verify(&staff().tenant).unwrap(), live);
    assert_eq!(answers(&reopened), before);
    assert_eq!(before[1].1["passed"], json!(true), "{before:#?}");
    assert_eq!(live.tooling.cutters.len(), 10);
    assert_eq!(live.tooling.assemblies.len(), 2);
    assert_eq!(live.tooling.occupant("mill-1", 2), Some(&tool("t1")));
    let other = TenantId::parse("globex").unwrap();
    assert!(reopened.state(&other).unwrap().tooling.is_empty());
}

/// The library most later proofs start from: a 6 mm flat (`em6`), a ball
/// (`ball6`) and a BT30 collet chuck (`bt30-er`, projection 40 mm, grip 15 mm).
fn library(hub: &Hub) {
    ok(run(hub, define_cutter("em6", cutter_spec(flat_json()))));
    ok(run(hub, define_cutter("ball6", ball())));
    ok(run(
        hub,
        define_holder("bt30-er", holder_spec(holder_json())),
    ));
}

fn assembly_json(serial: &str, stick_out: f64) -> Value {
    json!({
        "cutter": "em6", "serial": serial, "holder": "bt30-er", "stick_out_mm": stick_out,
        "gauge_tolerance_mm": 0.05, "diameter_tolerance_mm": 0.02, "mass_g": 860.0
    })
}

fn assemble_with(id: &str, value: Value) -> ToolingCommand {
    ToolingCommand::Assemble {
        assembly: ToolAssemblyId::parse(id).unwrap(),
        spec: serde_json::from_value::<AssemblySpec>(value).unwrap(),
    }
}

fn assemble(id: &str, serial: &str, stick_out: f64) -> ToolingCommand {
    assemble_with(id, assembly_json(serial, stick_out))
}

fn tool(id: &str) -> ToolAssemblyId {
    ToolAssemblyId::parse(id).unwrap()
}

/// A spindle nose measured from the gauge line.
fn nose() -> ToolSegment {
    seg(&[(0.0, 25.0), (30.0, 25.0)])
}

#[test]
fn an_assembly_declares_its_gauge_length_and_builds_an_engine_tool() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    library(&hub);
    let result = ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    assert_eq!(result.metadata["declared_gauge_mm"], json!(70.0));
    let state = hub.state(&staff().tenant).unwrap();
    let built = state.tooling.engine_tool(&tool("t1"), &nose()).unwrap();
    assert_eq!(built.assembly.gauge_length_mm(), 70.0);
    assert_eq!(built.assembly.cutting_length_mm(), 15.0);
    assert_eq!(built.assembly.cutter_radial_tolerance_mm(), [0.01, 0.01]);
    assert_eq!(built.nominal_diameter_mm, 6.0);
    assert_eq!(built.flutes, 3);
    // Nothing measured yet: the engine uses the nominal gauge length.
    assert_eq!(built.assembly.settings().measured_gauge_mm, None);
    // A ball's chord gap is added outward only.
    ok(run(
        &hub,
        assemble_with(
            "t2",
            with(assembly_json("ball6-001", 30.0), json!({"cutter": "ball6"})),
        ),
    ));
    let state = hub.state(&staff().tenant).unwrap();
    let ball_tool = state.tooling.engine_tool(&tool("t2"), &nose()).unwrap();
    let [inward, outward] = ball_tool.cutter_radial_tolerance_mm;
    assert_eq!(inward, 0.01);
    assert!(
        outward > 0.01 && outward <= 0.01 + engine::ARC_TARGET_GAP_MM + 1e-12,
        "{outward}"
    );
    let bad_nose = seg(&[(5.0, 25.0), (30.0, 25.0)]);
    let error = state
        .tooling
        .engine_tool(&tool("t1"), &bad_nose)
        .unwrap_err();
    assert!(error.to_string().contains("gauge line"), "{error}");
}

#[test]
fn each_bad_assembly_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    library(&hub);
    ok(run(
        &hub,
        define_cutter(
            "em12",
            cutter_spec(with(
                flat_json(),
                json!({"diameter_mm": 12.0, "shank_diameter_mm": 12.0, "overall_length_mm": 75.0}),
            )),
        ),
    ));
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    let cases = [
        (
            with(assembly_json("x", 30.0), json!({"cutter": "nope"})),
            "cutter nope was not found",
        ),
        (
            with(assembly_json("x", 30.0), json!({"holder": "nope"})),
            "holder nope was not found",
        ),
        (
            with(assembly_json("x", 30.0), json!({"cutter": "em12"})),
            "outside the 3 to 10 mm clamp range",
        ),
        (
            assembly_json("x", 15.0),
            "longer than the cutter's reach of 15 mm",
        ),
        (
            assembly_json("x", 40.0),
            "less than its minimum grip of 15 mm",
        ),
        (
            with(
                assembly_json("x", 30.0),
                json!({"gauge_tolerance_mm": -0.01}),
            ),
            "gauge_tolerance_mm",
        ),
        (
            with(
                assembly_json("x", 30.0),
                json!({"diameter_tolerance_mm": -0.01}),
            ),
            "diameter_tolerance_mm",
        ),
        (
            with(assembly_json("x", 30.0), json!({"mass_g": 0.0})),
            "mass_g",
        ),
        (
            with(assembly_json("em6-001", 30.0), json!({"cutter": "ball6"})),
            "is a em6 cutter, not a ball6",
        ),
        (
            assembly_json("em6-001", 32.0),
            "already in tool assembly t1",
        ),
    ];
    for (value, needle) in cases {
        let before = seq(&hub);
        refused(&run(&hub, assemble_with("t9", value.clone())), needle);
        assert_eq!(seq(&hub), before, "{value}");
    }
    refused(
        &run(&hub, assemble("t1", "em6-002", 30.0)),
        "already exists",
    );
}

fn measurement_json(gauge: f64) -> Value {
    json!({"gauge_length_mm": gauge, "diameter_mm": 5.995, "method": "presetter",
           "instrument": "presetter PS-1"})
}

fn measure_with(id: &str, value: Value) -> ToolingCommand {
    ToolingCommand::Measure {
        assembly: tool(id),
        measurement: serde_json::from_value(value).unwrap(),
    }
}

fn measure(id: &str, gauge: f64) -> ToolingCommand {
    measure_with(id, measurement_json(gauge))
}

#[test]
fn measurements_are_kept_in_order_and_an_out_of_tolerance_one_is_a_finding() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    library(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));

    // 0.2 mm long: recorded, never refused, and reported.
    let result = ok(run(&hub, measure("t1", 70.2)));
    assert_eq!(result.metadata["within_tolerance"], json!(false));
    assert!(
        result.findings[0].contains("outside the 0.05 mm tolerance"),
        "{result:#?}"
    );
    let state = hub.state(&staff().tenant).unwrap();
    let error = state.tooling.engine_tool(&tool("t1"), &nose()).unwrap_err();
    assert!(error.to_string().contains("out of tolerance"), "{error}");

    // Measured again inside tolerance: the latest counts, the first stays.
    let result = ok(run(&hub, measure("t1", 70.03)));
    assert_eq!(result.metadata["within_tolerance"], json!(true));
    assert!(result.findings.is_empty());
    let state = hub.state(&staff().tenant).unwrap();
    let record = &state.tooling.assemblies[&tool("t1")];
    let gauges: Vec<f64> = record
        .measurements
        .iter()
        .map(|m| m.input.gauge_length_mm.get())
        .collect();
    assert_eq!(gauges, [70.2, 70.03]);
    assert_eq!(record.measurements[0].by.as_str(), "mario");
    assert_eq!(record.declared_gauge_mm.get(), 70.0);
    let built = state.tooling.engine_tool(&tool("t1"), &nose()).unwrap();
    assert_eq!(built.assembly.settings().measured_gauge_mm, Some(70.03));
    assert_eq!(built.assembly.settings().measured_tolerance_mm, Some(0.05));
    assert_eq!(built.assembly.gauge_length_mm(), 70.0);

    // A diameter outside its tolerance is also a finding, and blocks the engine.
    let result = ok(run(
        &hub,
        measure_with(
            "t1",
            with(measurement_json(70.0), json!({"diameter_mm": 5.95})),
        ),
    ));
    assert!(result.findings[0].contains("measured diameter 5.95 mm"));
    let state = hub.state(&staff().tenant).unwrap();
    assert!(state.tooling.engine_tool(&tool("t1"), &nose()).is_err());
}

#[test]
fn a_measurement_can_name_stored_evidence_and_each_bad_one_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    library(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    let stored = ok(hub.execute(
        &staff(),
        Command::AddArtifact {
            bytes: b"T1 70.012 mm 5.996 mm".to_vec(),
            media_type: "text/plain".into(),
            name: Some("presetter.txt".into()),
        },
    ));
    let printout = stored.artifacts[0].clone();
    let result = ok(run(
        &hub,
        measure_with(
            "t1",
            with(
                measurement_json(70.012),
                json!({"evidence": printout.as_str()}),
            ),
        ),
    ));
    assert_eq!(result.artifacts, [printout]);

    let missing = Digest::of(b"never stored");
    let cases = [
        (measurement_json(0.0), "gauge_length_mm"),
        (
            with(measurement_json(70.0), json!({"diameter_mm": -1.0})),
            "diameter_mm",
        ),
        (
            with(measurement_json(70.0), json!({"instrument": " "})),
            "instrument",
        ),
        (
            with(measurement_json(70.0), json!({"machine": "mill-1"})),
            "machine profile mill-1 was not found",
        ),
        (
            with(
                measurement_json(70.0),
                json!({"evidence": missing.as_str()}),
            ),
            "was not found",
        ),
    ];
    for (value, needle) in cases {
        let before = seq(&hub);
        refused(&run(&hub, measure_with("t1", value.clone())), needle);
        assert_eq!(seq(&hub), before, "{value}");
    }
    refused(
        &run(&hub, measure("t9", 70.0)),
        "tool assembly t9 was not found",
    );
}

fn declare_machine(hub: &Hub, name: &str, material: &str) {
    let content: harness_core::shop::MachineProfile = serde_json::from_value(json!({
        "name": name, "travel_mm": [300.0, 200.0, 150.0], "materials": [material],
        "tools": [{"diameter_mm": 6.0, "reach_mm": 20.0}]
    }))
    .unwrap();
    ok(hub.execute(&staff(), Command::DeclareMachineProfile { content }));
}

fn capacity_json() -> Value {
    json!({"changer": "automatic", "stations": 6, "max_gauge_length_mm": 120.0,
           "max_tool_diameter_mm": 12.0, "max_mass_g": 1500.0, "spindle_interface": "BT30"})
}

fn capacity(machine: &str, value: Value) -> ToolingCommand {
    ToolingCommand::DeclareCapacity {
        machine: machine.into(),
        spec: serde_json::from_value(value).unwrap(),
    }
}

fn load(id: &str, machine: &str, station: u32) -> ToolingCommand {
    ToolingCommand::Load {
        assembly: tool(id),
        machine: machine.into(),
        station,
    }
}

fn unload(id: &str) -> ToolingCommand {
    ToolingCommand::Unload { assembly: tool(id) }
}

fn dismantle(id: &str) -> ToolingCommand {
    ToolingCommand::Dismantle {
        assembly: tool(id),
        reason: "collet changed".into(),
    }
}

/// The library, with `mill-1` declared and given the standard capacity.
fn shop_floor(hub: &Hub) {
    library(hub);
    declare_machine(hub, "mill-1", "6061");
    ok(run(hub, capacity("mill-1", capacity_json())));
}

#[test]
fn a_tool_is_loaded_into_one_station_and_unloading_frees_it() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    let result = ok(run(&hub, load("t1", "mill-1", 1)));
    assert_eq!(result.metadata["station"], json!(1));
    assert!(result.findings[0].contains("not been measured"));
    let state = hub.state(&staff().tenant).unwrap();
    assert_eq!(state.tooling.occupant("mill-1", 1), Some(&tool("t1")));
    ok(run(&hub, unload("t1")));
    let state = hub.state(&staff().tenant).unwrap();
    assert_eq!(state.tooling.occupant("mill-1", 1), None);
    ok(run(&hub, load("t1", "mill-1", 6)));
}

#[test]
fn each_impossible_loading_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    library(&hub);
    declare_machine(&hub, "mill-1", "6061");
    declare_machine(&hub, "mill-2", "6061");
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    ok(run(&hub, assemble("t2", "em6-002", 30.0)));
    ok(run(
        &hub,
        assemble_with(
            "t3",
            with(assembly_json("em6-003", 30.0), json!({"mass_g": null})),
        ),
    ));
    let mut cases = vec![
        (load("t1", "mill-1", 1), "mill-1 has no tool capacity"),
        (
            capacity("mill-9", capacity_json()),
            "machine profile mill-9 was not found",
        ),
        (
            capacity("mill-1", with(capacity_json(), json!({"stations": 0}))),
            "stations",
        ),
        (
            capacity("mill-1", with(capacity_json(), json!({"max_mass_g": 0.0}))),
            "max_mass_g",
        ),
    ];
    for (command, needle) in cases.drain(..) {
        let before = seq(&hub);
        refused(&run(&hub, command), needle);
        assert_eq!(seq(&hub), before);
    }
    ok(run(&hub, capacity("mill-1", capacity_json())));
    ok(run(&hub, load("t1", "mill-1", 1)));
    let tight = |changes: Value| capacity("mill-2", with(capacity_json(), changes));
    let cases = vec![
        (load("t2", "mill-1", 0), "outside stations 1 to 6"),
        (load("t2", "mill-1", 7), "outside stations 1 to 6"),
        (
            load("t2", "mill-1", 1),
            "station 1 of mill-1 already holds t1",
        ),
        (load("t1", "mill-1", 2), "already in station 1 of mill-1"),
        (load("t3", "mill-1", 2), "states no mass"),
        (load("t9", "mill-1", 2), "tool assembly t9 was not found"),
        (unload("t2"), "t2 is not loaded"),
        (dismantle("t1"), "unload it first"),
        (
            capacity(
                "mill-1",
                with(capacity_json(), json!({"max_gauge_length_mm": 60.0})),
            ),
            "t1 in station 1 would no longer fit",
        ),
        (capacity("mill-1", capacity_json()), "already current"),
    ];
    for (command, needle) in cases {
        let before = seq(&hub);
        refused(&run(&hub, command), needle);
        assert_eq!(seq(&hub), before);
    }
    // One machine at a time, each with one limit that t2 breaks.
    for (changes, needle) in [
        (
            json!({"max_gauge_length_mm": 60.0}),
            "70 mm long, more than the machine's 60 mm limit",
        ),
        (
            json!({"max_tool_diameter_mm": 5.0}),
            "6 mm across, more than the machine's 5 mm limit",
        ),
        (
            json!({"max_mass_g": 500.0}),
            "weighs 860 g, more than the machine's 500 g limit",
        ),
        (
            json!({"spindle_interface": "ISO20"}),
            "holder is BT30, and the machine's spindle takes ISO20",
        ),
    ] {
        ok(run(&hub, tight(changes)));
        let before = seq(&hub);
        refused(&run(&hub, load("t2", "mill-2", 1)), needle);
        assert_eq!(seq(&hub), before);
    }
    // Shrinking mill-1 below an occupied station is refused too.
    ok(run(&hub, unload("t1")));
    ok(run(&hub, load("t1", "mill-1", 5)));
    refused(
        &run(
            &hub,
            capacity("mill-1", with(capacity_json(), json!({"stations": 4}))),
        ),
        "t1 in station 5 would no longer fit",
    );
}

#[test]
fn a_redeclared_machine_profile_makes_its_capacity_stale_until_declared_again() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    declare_machine(&hub, "mill-1", "brass");
    refused(
        &run(&hub, load("t1", "mill-1", 1)),
        "declared again after its tool capacity",
    );
    // The same capacity, declared against the new profile, is accepted.
    ok(run(&hub, capacity("mill-1", capacity_json())));
    ok(run(&hub, load("t1", "mill-1", 1)));
    let state = hub.state(&staff().tenant).unwrap();
    assert_eq!(state.tooling.capacities["mill-1"].len(), 2);
}

#[test]
fn a_dismantled_assembly_takes_no_more_changes_and_frees_its_cutter() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    ok(run(&hub, dismantle("t1")));
    for command in [
        load("t1", "mill-1", 1),
        measure("t1", 70.0),
        dismantle("t1"),
    ] {
        refused(&run(&hub, command), "t1 is dismantled");
    }
    // The cutter goes into a new assembly at a longer stick-out.
    let result = ok(run(&hub, assemble("t1b", "em6-001", 32.0)));
    assert!(result.findings[0].contains("carry over"), "{result:#?}");
    let state = hub.state(&staff().tenant).unwrap();
    let serial = &state.tooling.serials[&harness_core::CutterSerial::parse("em6-001").unwrap()];
    assert_eq!(serial.assemblies, [tool("t1"), tool("t1b")]);
}

fn serial(name: &str) -> harness_core::CutterSerial {
    harness_core::CutterSerial::parse(name).unwrap()
}

fn num(value: f64) -> harness_core::research::Number {
    harness_core::research::Number::new(value).unwrap()
}

fn set_life(name: &str, minutes: Option<f64>, count: Option<u32>) -> ToolingCommand {
    ToolingCommand::SetLife {
        serial: serial(name),
        minutes: minutes.map(num),
        count,
        reason: "maker's guidance for 6061".into(),
    }
}

fn record_use(name: &str, minutes: Option<f64>, count: Option<u32>) -> ToolingCommand {
    ToolingCommand::RecordUse {
        serial: serial(name),
        minutes: minutes.map(num),
        count,
        note: None,
    }
}

fn set_status(name: &str, status: &str) -> ToolingCommand {
    ToolingCommand::SetStatus {
        serial: serial(name),
        status: serde_json::from_value(json!(status)).unwrap(),
        reason: "inspected under the microscope".into(),
    }
}

#[test]
fn use_adds_up_and_passing_a_life_limit_is_a_finding_not_a_status_change() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    ok(run(&hub, set_life("em6-001", Some(60.0), Some(100))));
    let result = ok(run(&hub, record_use("em6-001", Some(30.0), Some(40))));
    assert!(result.findings.is_empty(), "{result:#?}");
    let result = ok(run(&hub, record_use("em6-001", Some(35.5), None)));
    assert_eq!(result.metadata["used_minutes"], json!(65.5));
    assert!(
        result.findings[0].contains("65.5 of 60 minutes used"),
        "{result:#?}"
    );
    let result = ok(run(&hub, record_use("em6-001", None, Some(60))));
    assert!(result
        .findings
        .iter()
        .any(|finding| finding.contains("100 of 100 uses")));
    let state = hub.state(&staff().tenant).unwrap();
    let found = &state.tooling.serials[&serial("em6-001")];
    assert_eq!(found.status().as_str(), "in_service");
    assert_eq!(found.used_minutes(), 65.5);
    assert_eq!(found.used_count(), 100);
    // A later limit replaces the earlier one; both stay recorded.
    ok(run(&hub, set_life("em6-001", Some(240.0), None)));
    let state = hub.state(&staff().tenant).unwrap();
    let found = &state.tooling.serials[&serial("em6-001")];
    assert_eq!(found.life.len(), 2);
    assert!(found.over_life().is_empty());
}

#[test]
fn each_bad_life_use_or_status_change_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    let cases = vec![
        (
            set_life("em6-001", None, None),
            "give minutes, a count, or both",
        ),
        (set_life("em6-001", Some(0.0), None), "more than zero"),
        (set_life("em6-001", None, Some(0)), "at least 1"),
        (
            set_life("nope", Some(60.0), None),
            "cutter serial nope was not found",
        ),
        (
            record_use("em6-001", None, None),
            "give minutes, a count, or both",
        ),
        (record_use("em6-001", Some(-1.0), None), "more than zero"),
        (
            set_status("em6-001", "in_service"),
            "em6-001 is in_service and may become worn or broken or retired, not in_service",
        ),
        (
            ToolingCommand::SetStatus {
                serial: serial("em6-001"),
                status: serde_json::from_value(json!("worn")).unwrap(),
                reason: " ".into(),
            },
            "status reason",
        ),
    ];
    for (command, needle) in cases {
        let before = seq(&hub);
        refused(&run(&hub, command), needle);
        assert_eq!(seq(&hub), before);
    }
    // Worn may go back into service; broken may only be retired; retired is final.
    ok(run(&hub, set_status("em6-001", "worn")));
    ok(run(&hub, set_status("em6-001", "in_service")));
    ok(run(&hub, set_status("em6-001", "broken")));
    refused(
        &run(&hub, set_status("em6-001", "in_service")),
        "is broken and may become retired, not in_service",
    );
    ok(run(&hub, set_status("em6-001", "retired")));
    refused(
        &run(&hub, set_status("em6-001", "worn")),
        "is retired and may become nothing else",
    );
}

#[test]
fn only_an_in_service_cutter_is_loaded_and_a_broken_one_is_never_reassembled() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    for (id, name) in [("t1", "em6-001"), ("t2", "em6-002"), ("t3", "em6-003")] {
        ok(run(&hub, assemble(id, name, 30.0)));
    }
    ok(run(&hub, set_status("em6-001", "worn")));
    ok(run(&hub, set_status("em6-002", "broken")));
    ok(run(&hub, set_status("em6-003", "retired")));
    for (id, status) in [("t1", "worn"), ("t2", "broken"), ("t3", "retired")] {
        refused(
            &run(&hub, load(id, "mill-1", 1)),
            &format!("is {status}; only an in-service cutter can be loaded"),
        );
    }
    // A worn cutter may be held again; a broken or retired one may not.
    for id in ["t1", "t2", "t3"] {
        ok(run(&hub, dismantle(id)));
    }
    ok(run(&hub, assemble("t1b", "em6-001", 32.0)));
    refused(
        &run(&hub, assemble("t2b", "em6-002", 32.0)),
        "em6-002 is broken, so it cannot go in a new assembly",
    );
    refused(
        &run(&hub, assemble("t3b", "em6-003", 32.0)),
        "em6-003 is retired, so it cannot go in a new assembly",
    );
}

#[test]
fn a_loaded_tool_can_break_and_its_wear_follows_the_cutter_into_a_new_assembly() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    ok(run(&hub, assemble("t1", "em6-001", 30.0)));
    ok(run(&hub, set_life("em6-001", Some(60.0), None)));
    ok(run(&hub, record_use("em6-001", Some(50.0), None)));
    // Re-held at a longer stick-out: the 50 minutes stay with the cutter.
    ok(run(&hub, dismantle("t1")));
    ok(run(&hub, assemble("t1b", "em6-001", 32.0)));
    let result = ok(run(&hub, record_use("em6-001", Some(15.0), None)));
    assert!(result.findings[0].contains("65 of 60 minutes used"));
    ok(run(&hub, load("t1b", "mill-1", 3)));
    // It breaks in the machine: the change is recorded, and the reply says it is still loaded.
    let result = ok(run(&hub, set_status("em6-001", "broken")));
    assert!(
        result.findings[0].contains("still in station 3 of mill-1"),
        "{result:#?}"
    );
}

/// Runs a clear-win feed experiment with trials of `truth` and promotes `practice`.
fn promoted_practice(hub: &Hub, experiment: &str, practice: &str, truth: &str) {
    use harness_core::research::{Outcome, ResearchCommand, TruthKind};
    use harness_core::{ExperimentId, PracticeId};
    let spec = serde_json::from_value(json!({
        "title": "Faster feed on em6 in 6061",
        "hypothesis": "A 900 mm/min feed cuts cycle time by 10% at the same finish.",
        "subject": "setting",
        "conditions": {"material": "6061", "tool": "em6"},
        "metrics": {"cycle_time_s": {"unit": "s", "better": "lower"}},
        "arms": {"slow": {"feed_mm_min": "600"}, "fast": {"feed_mm_min": "900"}},
        "baseline": "slow",
        "criterion": {"primary": "cycle_time_s", "min_improvement_percent": 10, "min_trials": 3,
                      "max_failed_trials": 0, "limits": [], "evidence": truth}
    }))
    .unwrap();
    let id = ExperimentId::parse(experiment).unwrap();
    let research = |command| ok(hub.execute(&staff(), Command::Research(command)));
    research(ResearchCommand::OpenExperiment {
        experiment: id.clone(),
        spec,
    });
    let truth: TruthKind = serde_json::from_value(json!(truth)).unwrap();
    for (arm, times) in [("slow", [100.0, 101.0, 99.0]), ("fast", [80.0, 81.0, 79.0])] {
        for (n, time) in times.into_iter().enumerate() {
            let stored = ok(hub.execute(
                &staff(),
                Command::AddArtifact {
                    bytes: format!("{experiment} {arm} {n} {time}").into_bytes(),
                    media_type: "text/plain".into(),
                    name: None,
                },
            ));
            research(ResearchCommand::RecordTrial {
                experiment: id.clone(),
                arm: arm.into(),
                attempt: n as u32 + 1,
                truth,
                outcome: Outcome::Completed,
                measurements: [("cycle_time_s".to_owned(), num(time))].into(),
                evidence: stored.artifacts.clone(),
                note: None,
            });
        }
    }
    research(ResearchCommand::ConcludeExperiment {
        experiment: id.clone(),
    });
    research(ResearchCommand::PromotePractice {
        practice: PracticeId::parse(practice).unwrap(),
        experiment: id,
        arm: "fast".into(),
        statement: "Feed em6 at 900 mm/min in 6061.".into(),
    });
}

fn feeds_json(truth: &str, rpm: f64) -> Value {
    json!({"material": "6061", "truth": truth, "source": "maker catalogue p. 12",
           "spindle_rpm": rpm, "feed_mm_min": 900.0, "plunge_mm_min": 300.0,
           "stepdown_mm": 1.5, "stepover_mm": 2.4})
}

fn record_feeds(cutter: &str, value: Value) -> ToolingCommand {
    ToolingCommand::RecordCuttingData {
        cutter: CutterId::parse(cutter).unwrap(),
        spec: serde_json::from_value(value).unwrap(),
    }
}

fn feeds(cutter: &str, material: Option<&str>, machine: Option<&str>) -> ToolingCommand {
    ToolingCommand::CuttingData {
        cutter: CutterId::parse(cutter).unwrap(),
        material: material.map(str::to_owned),
        machine: machine.map(str::to_owned),
    }
}

#[test]
fn cutting_data_keeps_its_label_and_kinds_are_never_averaged() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    promoted_practice(&hub, "feed-measured", "em6-feed-measured", "measured");
    promoted_practice(&hub, "feed-simulated", "em6-feed-simulated", "simulated");
    ok(run(
        &hub,
        record_feeds("em6", feeds_json("declared", 8000.0)),
    ));
    ok(run(
        &hub,
        record_feeds(
            "em6",
            with(
                feeds_json("simulated", 9000.0),
                json!({"practice": "em6-feed-simulated", "source": "stock model trial"}),
            ),
        ),
    ));
    ok(run(
        &hub,
        record_feeds(
            "em6",
            with(
                feeds_json("measured", 10000.0),
                json!({"practice": "em6-feed-measured", "machine": "mill-1",
                       "source": "slot trials on mill-1"}),
            ),
        ),
    ));
    ok(run(
        &hub,
        record_feeds(
            "em6",
            with(feeds_json("declared", 4000.0), json!({"material": "brass"})),
        ),
    ));
    let before = seq(&hub);
    let result = ok(run(&hub, feeds("em6", Some("6061"), Some("mill-1"))));
    assert_eq!(seq(&hub), before, "a read writes nothing");
    assert!(result
        .summary
        .contains("1 declared, 1 simulated, 1 measured"));
    let entries = result.metadata["entries"].as_array().unwrap();
    // Newest first, each with its own label and numbers.
    let labelled: Vec<(&str, f64)> = entries
        .iter()
        .map(|e| {
            (
                e["truth"].as_str().unwrap(),
                e["spindle_rpm"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        labelled,
        [
            ("measured", 10000.0),
            ("simulated", 9000.0),
            ("declared", 8000.0)
        ]
    );
    // Another machine does not see mill-1's measured data.
    let result = ok(run(&hub, feeds("em6", Some("6061"), Some("mill-2"))));
    assert!(result
        .summary
        .contains("1 declared, 1 simulated, 0 measured"));
    let result = ok(run(&hub, feeds("ball6", None, None)));
    assert!(result.findings[0].contains("nothing is assumed"));
}

#[test]
fn each_bad_cutting_data_entry_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    shop_floor(&hub);
    promoted_practice(&hub, "feed-measured", "em6-feed-measured", "measured");
    promoted_practice(&hub, "feed-old", "em6-feed-old", "measured");
    ok(hub.execute(
        &staff(),
        Command::Research(harness_core::research::ResearchCommand::RetirePractice {
            practice: harness_core::PracticeId::parse("em6-feed-old").unwrap(),
            reason: "superseded".into(),
        }),
    ));
    let cases = [
        (
            "nope",
            feeds_json("declared", 8000.0),
            "cutter nope was not found",
        ),
        ("em6", feeds_json("declared", 0.0), "spindle_rpm"),
        (
            "em6",
            with(feeds_json("declared", 8000.0), json!({"material": ""})),
            "material",
        ),
        (
            "em6",
            with(feeds_json("declared", 8000.0), json!({"source": " "})),
            "source",
        ),
        (
            "em6",
            with(feeds_json("declared", 8000.0), json!({"machine": "mill-9"})),
            "machine profile mill-9 was not found",
        ),
        (
            "em6",
            with(
                feeds_json("declared", 8000.0),
                json!({"practice": "em6-feed-measured"}),
            ),
            "declared data cannot name practice",
        ),
        (
            "em6",
            with(feeds_json("measured", 8000.0), json!({"practice": "nope"})),
            "practice nope was not found",
        ),
        (
            "em6",
            with(
                feeds_json("measured", 8000.0),
                json!({"practice": "em6-feed-old"}),
            ),
            "em6-feed-old is retired",
        ),
        (
            "em6",
            with(
                feeds_json("simulated", 8000.0),
                json!({"practice": "em6-feed-measured"}),
            ),
            "rests on measured trials, so its data cannot be labelled simulated",
        ),
    ];
    for (cutter, value, needle) in cases {
        let before = seq(&hub);
        refused(&run(&hub, record_feeds(cutter, value.clone())), needle);
        assert_eq!(seq(&hub), before, "{value}");
    }
}

fn find(machine: &str, need: Value) -> ToolingCommand {
    ToolingCommand::Find {
        machine: machine.into(),
        need: serde_json::from_value(need).unwrap(),
    }
}

fn check_job(machine: &str, tools: Value) -> ToolingCommand {
    ToolingCommand::CheckJob {
        machine: machine.into(),
        tools: serde_json::from_value(tools).unwrap(),
    }
}

fn names(list: &Value) -> Vec<&str> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|c| c["assembly"].as_str().unwrap())
        .collect()
}

/// Four em6 tools on mill-1: t1 usable, t2 unmeasured, t3 worn, t4 measured out of tolerance.
fn loaded_floor(hub: &Hub) {
    shop_floor(hub);
    for (n, id) in ["t1", "t2", "t3", "t4"].iter().enumerate() {
        ok(run(hub, assemble(id, &format!("em6-00{}", n + 1), 30.0)));
        ok(run(hub, load(id, "mill-1", n as u32 + 1)));
    }
    ok(run(hub, measure("t1", 70.01)));
    ok(run(hub, measure("t3", 70.0)));
    ok(run(hub, set_status("em6-003", "worn")));
    ok(run(hub, measure("t4", 70.3)));
}

#[test]
fn find_lists_usable_tools_first_and_says_why_the_others_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    loaded_floor(&hub);
    let before = seq(&hub);
    let result = ok(run(
        &hub,
        find("mill-1", json!({"kind": "flat", "min_diameter_mm": 6.0})),
    ));
    assert_eq!(seq(&hub), before, "a lookup writes nothing");
    assert_eq!(names(&result.metadata["usable"]), ["t1"]);
    assert_eq!(names(&result.metadata["not_usable"]), ["t2", "t3", "t4"]);
    let joined = result.findings.join("\n");
    assert!(joined.contains("t2: not measured"), "{joined}");
    assert!(joined.contains("t3: cutter em6-003 is worn"), "{joined}");
    assert!(
        joined.contains("t4: latest measurement out of tolerance"),
        "{joined}"
    );
    // A need nothing meets.
    for need in [
        json!({"kind": "ball"}),
        json!({"min_diameter_mm": 8.0}),
        json!({"max_diameter_mm": 4.0}),
        json!({"min_reach_mm": 40.0}),
        json!({"material": "6061"}),
    ] {
        let result = ok(run(&hub, find("mill-1", need.clone())));
        assert_eq!(result.metadata["usable"], json!([]), "{need}");
        assert_eq!(result.metadata["not_usable"], json!([]), "{need}");
    }
    // Cutting data for the material makes it match, and comes back with it.
    ok(run(
        &hub,
        record_feeds("em6", feeds_json("declared", 8000.0)),
    ));
    let result = ok(run(&hub, find("mill-1", json!({"material": "6061"}))));
    assert_eq!(names(&result.metadata["usable"]), ["t1"]);
    assert_eq!(
        result.metadata["usable"][0]["cutting_data"][0]["truth"],
        json!("declared")
    );
    // A tool past its life limit is not usable.
    ok(run(&hub, set_life("em6-001", Some(10.0), None)));
    ok(run(&hub, record_use("em6-001", Some(10.0), None)));
    let result = ok(run(&hub, find("mill-1", json!({}))));
    assert_eq!(result.metadata["usable"], json!([]));
    refused(
        &run(&hub, find("mill-9", json!({}))),
        "machine profile mill-9 was not found",
    );
}

#[test]
fn check_job_passes_only_when_every_tool_is_loaded_and_usable() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    loaded_floor(&hub);
    declare_machine(&hub, "mill-2", "6061");
    let result = ok(run(
        &hub,
        check_job("mill-1", json!([{"assembly": "t1", "station": 1}])),
    ));
    assert_eq!(result.metadata["passed"], json!(true));
    let result = ok(run(
        &hub,
        check_job(
            "mill-1",
            json!([{"assembly": "t1", "station": 2}, {"assembly": "t2"}, {"assembly": "t9"},
                   {"assembly": "t1"}]),
        ),
    ));
    assert_eq!(result.metadata["passed"], json!(false));
    let joined = result.findings.join("\n");
    assert!(
        joined.contains("expects station 2, and it is in station 1"),
        "{joined}"
    );
    assert!(joined.contains("t2: not measured"), "{joined}");
    assert!(
        joined.contains("t9: tool assembly t9 is not recorded"),
        "{joined}"
    );
    assert!(joined.contains("named twice"), "{joined}");
    let result = ok(run(&hub, check_job("mill-2", json!([{"assembly": "t1"}]))));
    assert_eq!(result.metadata["passed"], json!(false));
    assert!(result.findings[0].contains("loaded on mill-1, station 1, not on mill-2"));
    // A re-declared profile makes a loaded tool unusable until capacity is declared again.
    declare_machine(&hub, "mill-1", "brass");
    let result = ok(run(&hub, check_job("mill-1", json!([{"assembly": "t1"}]))));
    assert_eq!(result.metadata["passed"], json!(false));
    refused(
        &run(&hub, check_job("mill-1", json!([]))),
        "name at least one tool",
    );
}

#[test]
fn show_gives_an_assembly_with_its_cutter_life_and_usability() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    loaded_floor(&hub);
    ok(run(&hub, record_use("em6-003", Some(4.0), Some(2))));
    let result = ok(run(
        &hub,
        ToolingCommand::Show {
            assembly: tool("t3"),
        },
    ));
    assert!(
        result.summary.contains("serial em6-003, worn"),
        "{}",
        result.summary
    );
    assert_eq!(result.metadata["used_minutes"], json!(4.0));
    assert_eq!(result.metadata["usability"]["usable"], json!(false));
    assert_eq!(result.metadata["assembly"]["loaded"]["station"], json!(3));
    refused(
        &run(
            &hub,
            ToolingCommand::Show {
                assembly: tool("t9"),
            },
        ),
        "tool assembly t9 was not found",
    );
}

fn overview(hub: &Hub) -> Value {
    serde_json::to_value(ok(run(hub, ToolingCommand::Overview)).metadata).unwrap()
}

fn entry<'a>(list: &'a Value, key: &str, id: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|item| item[key] == json!(id))
        .unwrap_or_else(|| panic!("{id} is not in {list:#}"))
}

#[test]
fn overview_lists_every_tool_station_and_definition_with_the_hubs_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    // An empty library is an empty answer, not a refusal.
    let empty = overview(&hub);
    assert_eq!(empty["assemblies"], json!([]), "{empty:#}");
    assert_eq!(empty["machines"], json!([]), "{empty:#}");
    loaded_floor(&hub);
    ok(run(&hub, assemble("t5", "em6-005", 30.0)));
    ok(run(&hub, assemble("t6", "em6-006", 30.0)));
    ok(run(&hub, dismantle("t6")));
    declare_machine(&hub, "mill-2", "6061");
    let before = seq(&hub);
    let view = overview(&hub);
    assert_eq!(seq(&hub), before, "the overview writes nothing");
    let tools = &view["assemblies"];
    assert_eq!(tools.as_array().unwrap().len(), 6);
    let t1 = entry(tools, "assembly", "t1");
    assert_eq!(t1["usable"], json!(true), "{t1:#}");
    assert_eq!(t1["machine"], json!("mill-1"));
    assert_eq!(t1["station"], json!(1));
    assert_eq!(t1["kind"], json!("flat"));
    assert_eq!(t1["holder_kind"], json!("collet_chuck"));
    assert_eq!(t1["declared_gauge_mm"], json!(70.0));
    assert_eq!(t1["measured_gauge_mm"], json!(70.01));
    assert_eq!(t1["within_tolerance"], json!(true));
    assert_eq!(t1["status"], json!("in_service"));
    // No use recorded reads as 0, not -0 (json! compares -0.0 equal to 0.0).
    assert_eq!(t1["used_minutes"].to_string(), "0.0");
    assert!(t1["notes"][0]
        .as_str()
        .unwrap()
        .contains("no life limit is declared"));
    let reasons = |id: &str| entry(tools, "assembly", id)["reasons"].to_string();
    assert!(reasons("t2").contains("not measured"), "{}", reasons("t2"));
    assert_eq!(
        entry(tools, "assembly", "t2")["within_tolerance"],
        json!(null)
    );
    assert!(reasons("t3").contains("cutter em6-003 is worn"));
    assert_eq!(entry(tools, "assembly", "t3")["status"], json!("worn"));
    assert!(reasons("t4").contains("latest measurement out of tolerance"));
    assert_eq!(
        entry(tools, "assembly", "t4")["within_tolerance"],
        json!(false)
    );
    // A tool in no machine is never usable, and says so without naming a machine.
    let t5 = entry(tools, "assembly", "t5");
    assert_eq!(t5["usable"], json!(false));
    assert_eq!(t5["machine"], json!(null));
    assert!(reasons("t5").contains("not loaded in any machine"));
    assert!(reasons("t5").contains("not measured"));
    let t6 = entry(tools, "assembly", "t6");
    assert_eq!(t6["dismantled"], json!(true));
    assert!(reasons("t6").contains("dismantled: collet changed"));
    assert!(!reasons("t6").contains("not loaded"), "{}", reasons("t6"));
    // Every station of mill-1, the empty ones included; mill-2 has no capacity.
    let mill = entry(&view["machines"], "machine", "mill-1");
    assert_eq!(mill["stale"], json!(false));
    assert_eq!(mill["loaded"], json!(4));
    assert_eq!(mill["declarations"], json!(1));
    assert_eq!(mill["capacity"]["spec"]["stations"], json!(6));
    let stations = mill["stations"].as_array().unwrap();
    assert_eq!(stations.len(), 6);
    assert_eq!(stations[0], json!({"station": 1, "assembly": "t1"}));
    assert_eq!(stations[5], json!({"station": 6, "assembly": null}));
    let bare = entry(&view["machines"], "machine", "mill-2");
    assert_eq!(bare["capacity"], json!(null));
    assert_eq!(bare["stations"], json!([]));
    assert_eq!(bare["stale"], json!(false));
    assert!(bare["findings"][0]
        .as_str()
        .unwrap()
        .contains("No tool capacity is declared"));
    // The library: definitions, which holders are in use, and cutters out of every holder.
    let em6 = entry(&view["cutters"], "cutter", "em6");
    assert_eq!(em6["serials"].as_array().unwrap().len(), 6);
    assert_eq!(
        entry(&view["cutters"], "cutter", "ball6")["serials"],
        json!([])
    );
    assert_eq!(
        entry(&view["holders"], "holder", "bt30-er")["in_use"],
        json!(5)
    );
    assert_eq!(
        entry(&view["serials"], "serial", "em6-006")["assembly"],
        json!(null)
    );
    assert_eq!(
        entry(&view["serials"], "serial", "em6-005")["assembly"],
        json!("t5")
    );
    // A re-declared profile makes the capacity stale, and the loaded tools unusable.
    declare_machine(&hub, "mill-1", "brass");
    let view = overview(&hub);
    let mill = entry(&view["machines"], "machine", "mill-1");
    assert_eq!(mill["stale"], json!(true));
    assert!(mill["findings"][0]
        .as_str()
        .unwrap()
        .contains("declared again after its tool capacity"));
    let t1 = entry(&view["assemblies"], "assembly", "t1");
    assert_eq!(t1["usable"], json!(false));
    assert!(t1["reasons"][0]
        .as_str()
        .unwrap()
        .contains("declared again after its tool capacity"));
}

#[test]
fn show_gives_each_measurement_its_verdict_and_the_statuses_a_cutter_may_take() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    loaded_floor(&hub);
    ok(run(&hub, measure("t1", 70.3)));
    ok(run(&hub, measure("t1", 70.0)));
    ok(run(
        &hub,
        record_feeds("em6", feeds_json("declared", 8000.0)),
    ));
    let shown = |id: &str| {
        serde_json::to_value(ok(run(&hub, ToolingCommand::Show { assembly: tool(id) })).metadata)
            .unwrap()
    };
    let t1 = shown("t1");
    let history = t1["measurements"].as_array().unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0]["number"], json!(1));
    assert_eq!(history[0]["within_tolerance"], json!(true));
    assert_eq!(history[1]["within_tolerance"], json!(false));
    assert!(history[1]["deviations"][0]
        .as_str()
        .unwrap()
        .contains("+0.3 mm from the declared 70 mm, outside the 0.05 mm tolerance"));
    assert_eq!(history[1]["gauge_length_mm"], json!(70.3));
    assert_eq!(history[1]["by"], json!("mario"));
    assert_eq!(history[2]["within_tolerance"], json!(true));
    assert_eq!(t1["standing"]["usable"], json!(true), "{t1:#}");
    assert_eq!(t1["status"], json!("in_service"));
    assert_eq!(t1["may_become"], json!(["worn", "broken", "retired"]));
    assert_eq!(t1["life_limit"], json!(null));
    assert_eq!(t1["cutting_data"][0]["truth"], json!("declared"));
    assert_eq!(
        shown("t3")["may_become"],
        json!(["in_service", "broken", "retired"])
    );
    // An unloaded tool still has a standing, with every reason it is not usable.
    ok(run(&hub, unload("t2")));
    let t2 = shown("t2");
    assert_eq!(t2["usability"], json!(null));
    assert_eq!(t2["standing"]["usable"], json!(false));
    assert!(t2["standing"]["reasons"]
        .to_string()
        .contains("not loaded in any machine"));
    ok(run(&hub, set_status("em6-002", "retired")));
    assert_eq!(shown("t2")["may_become"], json!([]));
    ok(run(&hub, set_life("em6-001", Some(5.0), None)));
    ok(run(&hub, record_use("em6-001", Some(6.0), None)));
    let t1 = shown("t1");
    assert_eq!(t1["life_limit"]["minutes"], json!(5.0));
    assert!(t1["over_life"][0].as_str().unwrap().contains("life limit"));
}

#[test]
fn the_form_facts_the_overview_gives_are_the_rules_the_hub_checks() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let forms = overview(&hub)["forms"].clone();
    let kinds = forms["cutter_kinds"].as_array().unwrap();
    assert_eq!(kinds.len(), 7, "{forms:#}");
    let fields = [
        ("corner_radius", "corner_radius_mm", json!(0.5)),
        ("point_angle", "point_angle_deg", json!(118.0)),
        ("tip_diameter", "tip_diameter_mm", json!(0.2)),
    ];
    for facts in kinds {
        let kind = facts["kind"].as_str().unwrap();
        // The kind with every field it takes, and nothing else.
        let mut base = with(flat_json(), json!({"kind": kind}));
        for (fact, key, value) in &fields {
            if facts[fact] == json!(true) {
                base[*key] = value.clone();
            }
        }
        cutter_spec(base.clone())
            .validate()
            .unwrap_or_else(|error| panic!("{kind} with the fields it takes: {error}"));
        for (fact, key, value) in &fields {
            let takes = facts[fact].as_bool().unwrap();
            let mut changed = base.clone();
            if takes {
                changed.as_object_mut().unwrap().remove(*key);
            } else {
                changed[*key] = value.clone();
            }
            let accepted = cutter_spec(changed).validate().is_ok();
            // A field a kind does not take is refused when sent. A field it
            // takes may be optional (the tip diameter) or required.
            if !takes {
                assert!(
                    !accepted,
                    "{kind} accepted {key}, which the facts say it does not take"
                );
            } else if *fact != "tip_diameter" {
                assert!(!accepted, "{kind} accepted no {key}, which it must declare");
            } else {
                assert!(accepted, "{kind} refused leaving out its optional {key}");
            }
        }
    }
    let fewest = forms["holder_body_points"]["fewest"].as_u64().unwrap() as usize;
    let most = forms["holder_body_points"]["most"].as_u64().unwrap() as usize;
    assert_eq!((fewest, most), (2, 64));
    let body = |points: usize| {
        let points = points.max(1);
        let rows: Vec<Value> = (0..points)
            .map(|i| {
                let z = if points == 1 {
                    0.0
                } else {
                    40.0 * i as f64 / (points - 1) as f64
                };
                json!({"z_mm": z, "radius_mm": 16.0})
            })
            .collect();
        holder_spec(with(holder_json(), json!({ "body": rows }))).validate()
    };
    assert!(body(fewest - 1).is_err());
    body(fewest).unwrap();
    body(most).unwrap();
    assert!(body(most + 1).is_err());
}

/// Whether a cutter cuts at its centre is the maker's word: recorded when
/// said, unknown when not, and not a question for a drill.
#[test]
fn a_cutter_may_say_whether_it_cuts_at_its_centre_and_a_drill_always_does() {
    let flat = |said: Value| {
        let mut value = flat_json();
        if !said.is_null() {
            value["centre_cutting"] = said;
        }
        cutter_spec(value)
    };
    for (said, read) in [
        (Value::Null, None),
        (json!(true), Some(true)),
        (json!(false), Some(false)),
    ] {
        let spec = flat(said);
        spec.validate().unwrap();
        assert_eq!(spec.centre_cutting, read);
    }
    // A record written before the field existed keeps its digest.
    assert!(!serde_json::to_string(&flat(Value::Null))
        .unwrap()
        .contains("centre_cutting"));
    let drill = with(
        flat_json(),
        json!({"kind": "drill", "point_angle_deg": 118.0}),
    );
    cutter_spec(drill.clone()).validate().unwrap();
    let refused = cutter_spec(with(drill, json!({"centre_cutting": false})))
        .validate()
        .unwrap_err()
        .to_string();
    assert!(refused.contains("always cuts at its centre"), "{refused}");
    for facts in harness_core::tooling::form_facts()["cutter_kinds"]
        .as_array()
        .unwrap()
    {
        let kind = facts["kind"].as_str().unwrap();
        assert_eq!(
            facts["centre_cutting"],
            json!(!matches!(kind, "drill" | "spot_drill")),
            "{kind}"
        );
    }
}
