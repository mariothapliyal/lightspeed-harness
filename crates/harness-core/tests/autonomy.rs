//! Product development step 10 proof: design classes, design autonomy levels
//! and suite results.
//!
//! A level changes only with a recorded suite run and a named person, rises
//! one step at a time, and drops to D1 when the versions in force change or a
//! serious finding is recorded. What a level lets an agent do is enforced
//! when planning and again on replay. The suite reports here are written by
//! hand as two stand-in agents' results; the Python suite writes real ones
//! from runs through `lsh`. No model was run. See
//! docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::assembly::{
    AssemblyCommand, AssemblyFacts, AssemblyWorker, InstanceFacts, Overlap, PartFacts, PlacedPart,
    TreePart,
};
use harness_core::autonomy::{AutonomyCommand, DesignLevel, Versions};
use harness_core::build::{BuildCommand, LineRef, Source, Status};
use harness_core::design::{
    DesignCommand, DesignWorker, FileBytes, RebuildInput, SourceInput, SubmitInput, WorkerId,
};
use harness_core::event::{EventKind, FsEventLog};
use harness_core::gate::{Basis, GateCommand, GateEvent, Level};
use harness_core::hub::Clock;
use harness_core::product::{ProductCommand, ProductEvent};
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::study::{Spend, StudyCommand};
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, CatalogueId, Command, Context, DesignClassId, Digest, Error, Hub, PartId, ProductId,
    Role, StudyId, TenantId, ToolResult,
};
use serde_json::{json, Value};

const START: u64 = 1_796_000_000_000;

struct ControlledClock(Arc<AtomicU64>);

impl Clock for ControlledClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Reads a box as `{"size": [x, y, z]}` and places it by its translation.
struct Boxes;

impl AssemblyWorker for Boxes {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "box-stand-in".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn facts(&self, parts: &[PlacedPart<'_>]) -> Result<AssemblyFacts, Error> {
        let mut facts = AssemblyFacts::default();
        let mut boxes: Vec<([f64; 3], [f64; 3])> = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let shape: Value = serde_json::from_slice(part.step).unwrap();
            let size: Vec<f64> = shape["size"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            facts.parts.push(PartFacts {
                valid: true,
                volume_mm3: size[0] * size[1] * size[2],
            });
            for (number, placement) in part.placements.iter().enumerate() {
                let at = [placement[0][3], placement[1][3], placement[2][3]];
                boxes.push((
                    [0, 1, 2].map(|axis| at[axis] - size[axis] / 2.0),
                    [0, 1, 2].map(|axis| at[axis] + size[axis] / 2.0),
                ));
                facts.instances.push(InstanceFacts {
                    part: index,
                    placement: number,
                    holes: Vec::new(),
                });
            }
        }
        for a in 0..boxes.len() {
            for b in a + 1..boxes.len() {
                let shared: f64 = (0..3)
                    .map(|axis| {
                        (boxes[a].1[axis].min(boxes[b].1[axis])
                            - boxes[a].0[axis].max(boxes[b].0[axis]))
                        .max(0.0)
                    })
                    .product();
                if shared > 0.0 {
                    facts.overlaps.push(Overlap {
                        a,
                        b,
                        volume_mm3: shared,
                    });
                }
            }
        }
        Ok(facts)
    }

    fn read_assembly(&self, _step: &[u8]) -> Result<Vec<TreePart>, Error> {
        Err(Error::invalid("STEP assembly", "not used here"))
    }
}

/// Builds one plate from any source.
struct Designer;

impl DesignWorker for Designer {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "plate-stand-in".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        let name = input.entry.trim_end_matches(".py").to_owned();
        Ok(BTreeMap::from([(
            name,
            serde_json::to_vec(&json!({ "size": [100.0, 60.0, 10.0] })).unwrap(),
        )]))
    }
}

struct World {
    hub: Hub,
    root: tempfile::TempDir,
}

fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    World { hub, root }
}

fn open(root: &Path) -> Hub {
    Hub::with_clock(
        root,
        Box::new(ControlledClock(Arc::new(AtomicU64::new(START)))),
    )
    .with_shop(TenantId::parse("shop").unwrap())
    .with_assembly_worker(Box::new(Boxes))
    .with_design_worker(Box::new(Designer))
}

fn actor(name: &str) -> Context {
    Context {
        tenant: TenantId::parse("lightspeed").unwrap(),
        actor: ActorId::parse(name).unwrap(),
        role: Role::Staff,
        run: None,
    }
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
}

fn product(hub: &Hub, who: &str, command: ProductCommand) -> ToolResult {
    hub.execute(&actor(who), Command::Product(command))
}

fn autonomy(hub: &Hub, who: &str, command: AutonomyCommand) -> ToolResult {
    product(hub, who, ProductCommand::Autonomy(command))
}

fn digest(result: &ToolResult, key: &str) -> Digest {
    Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
}

fn seq(hub: &Hub) -> u64 {
    hub.state(&actor("mario").tenant).unwrap().seq
}

fn class_id(name: &str) -> DesignClassId {
    DesignClassId::parse(name).unwrap()
}

fn box_id() -> ProductId {
    ProductId::parse("box").unwrap()
}

fn versions(model: &str) -> Versions {
    Versions {
        model: model.into(),
        harness: "harness-test".into(),
        skills: "skills-1".into(),
    }
}

/// Every command that refuses here must write nothing.
fn refused_writes_nothing(hub: &Hub, result: &ToolResult, needle: &str, before: u64) {
    refused(result, needle);
    assert_eq!(seq(hub), before, "a refused command writes nothing");
}

fn submit(hub: &Hub, who: &str, part: &str, text: &str) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Design(DesignCommand::Submit(Box::new(SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([(
                    format!("{part}.py"),
                    FileBytes(text.as_bytes().to_vec()),
                )]),
                entry: format!("{part}.py"),
            },
            parameters: BTreeMap::new(),
            outputs: BTreeMap::from([(part.to_owned(), PartId::parse(part).unwrap())]),
            materials: BTreeMap::from([(part.to_owned(), "6061-T6".to_owned())]),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        }))),
    )
}

fn offer(hub: &Hub, spec: Value, capture: &str) -> Digest {
    digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Sourcing(SourcingCommand::RecordOffer {
                spec: serde_json::from_value(spec).unwrap(),
                capture: capture.as_bytes().to_vec(),
                capture_media_type: "text/html".into(),
            }),
        )),
        "offer",
    )
}

/// The policy, a screw with an offer, a plate from a design submission with
/// an offer, the product and its first revision.
struct Fixture {
    plate: Digest,
    first: Digest,
}

fn lines(plate: &Digest, screws: u64) -> Value {
    json!([
        { "designator": "F1", "item": { "catalogue": "screw" }, "quantity": { "value": screws, "unit": "each" }, "route": "buy" },
        { "designator": "P1", "item": { "part_revision": plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom", "placements": [{ "at": [0, 0, 0] }] }
    ])
}

fn revise(hub: &Hub, who: &str, parent: &Digest, screws: u64, plate: &Digest) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Revise {
            product: box_id(),
            parent: Some(parent.clone()),
            lines: serde_json::from_value(lines(plate, screws)).unwrap(),
            change: None,
        },
    )
}

fn fixture(hub: &Hub) -> Fixture {
    ok(hub.execute(
        &Context {
            tenant: TenantId::parse("shop").unwrap(),
            ..actor("mario")
        },
        Command::DeclarePriceBook {
            content: serde_json::from_value(json!({
                "materials": { "6061-T6": { "density_kg_m3": 2700.0, "price_per_kg_cents": 1000, "removal_rate_mm3_min": 5000.0 } },
                "machine_rate_cents_per_hour": { "mill": 6000 }, "setup_cents": 250, "per_hole_minutes": 0.25,
                "stock_allowance_mm_per_side": 1.0, "gst_basis_points": 1500, "validity_days": 2
            }))
            .unwrap(),
        },
    ));
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"] })).unwrap(),
        }),
    ));
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse("screw").unwrap(),
            content: serde_json::from_value(json!({
                "name": "M5 x 16 screw", "class": "screw",
                "attributes": { "thread": { "text": "M5" }, "length": { "value": 16, "unit": "mm" }, "mass": { "value": 2.5, "unit": "g" } }
            }))
            .unwrap(),
        }),
    ));
    offer(
        hub,
        json!({
            "item": { "catalogue": "screw" }, "supplier": "fastener-co", "url": "https://example.com/screw",
            "price": { "minor_units": 115, "currency": "NZD", "gst": "included" },
            "pack": { "value": 10, "unit": "each" }, "lead_time_days": 3,
            "attributes": { "thread": { "text": "M5" }, "length": { "value": 16, "unit": "mm" }, "mass": { "value": 2.5, "unit": "g" } }
        }),
        "<html>screws</html>",
    );
    let submitted = ok(submit(hub, "agent-1", "plate", "plate = box(100, 60, 10)"));
    let plate = Digest::parse(
        submitted.metadata["outputs"]["plate"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    offer(
        hub,
        json!({
            "item": { "part_revision": plate }, "supplier": "cnc-co", "url": "https://example.com/plate",
            "price": { "minor_units": 5000, "currency": "NZD", "gst": "excluded" },
            "pack": { "value": 1, "unit": "each" }, "lead_time_days": 10
        }),
        "<html>plate</html>",
    );
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: box_id(),
            name: "Plate with screws".into(),
        },
    ));
    let first = digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Revise {
                product: box_id(),
                parent: None,
                lines: serde_json::from_value(lines(&plate, 4)).unwrap(),
                change: None,
            },
        )),
        "product_revision",
    );
    Fixture { plate, first }
}

/// A revision of the placed plate alone, with its assembly check run by the
/// agent, so every line can be checked.
fn placed_plate_only(hub: &Hub, f: &Fixture) -> Digest {
    let revision = digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Revise {
                product: box_id(),
                parent: Some(f.first.clone()),
                lines: serde_json::from_value(json!([
                    { "designator": "P1", "item": { "part_revision": f.plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom", "placements": [{ "at": [0, 0, 0] }] }
                ]))
                .unwrap(),
                change: Some(
                    serde_json::from_value(
                        json!({ "reason": "Take the screws out so every line can be checked." }),
                    )
                    .unwrap(),
                ),
            },
        )),
        "product_revision",
    );
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Assembly(AssemblyCommand::Check {
            revision: revision.clone(),
        }),
    ));
    revision
}

fn require_cost(hub: &Hub) -> Digest {
    let requirement = digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Verify(VerificationCommand::AddRequirement {
                content: serde_json::from_value(json!({
                    "product": "box", "statement": "Costs at most $100.00 ex GST to buy one.", "source": "Brief",
                    "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 10000 }
                }))
                .unwrap(),
            }),
        )),
        "requirement",
    );
    ok(product(
        hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::ConfirmRequirement {
            requirement: requirement.clone(),
        }),
    ));
    requirement
}

fn declare(hub: &Hub, class: &str, level: &str) -> ToolResult {
    autonomy(
        hub,
        "mario",
        AutonomyCommand::DeclareClass {
            class: class_id(class),
            content: serde_json::from_value(
                json!({ "statement": "Bolted assembly of up to ten parts.", "level": level }),
            )
            .unwrap(),
        },
    )
}

fn assign(hub: &Hub, product: &str, class: &str) -> ToolResult {
    autonomy(
        hub,
        "mario",
        AutonomyCommand::Assign {
            product: ProductId::parse(product).unwrap(),
            class: class_id(class),
        },
    )
}

fn in_force(hub: &Hub, who: &str, model: &str) -> ToolResult {
    autonomy(
        hub,
        who,
        AutonomyCommand::DeclareVersions {
            versions: versions(model),
        },
    )
}

/// A suite report as the Python runner writes it.
fn report(class: &str, agent: &str, model: &str, tasks: &[(&str, &str, bool)]) -> Value {
    json!({
        "schema": "lightspeed.product-suite.v1",
        "class": class,
        "agent": agent,
        "versions": { "model": model, "harness": "harness-test", "skills": "skills-1" },
        "tools": { "lsh": "test" },
        "seed": 7,
        "budgets": { "max_tool_calls": 40, "wall_seconds": 600 },
        "tasks": tasks.iter().map(|(task, level, passed)| json!({
            "task": task, "level": level, "passed": passed,
            "score": if *passed { "1" } else { "0" },
            "failed_gates": if *passed { json!([]) } else { json!(["no_interference"]) }
        })).collect::<Vec<_>>()
    })
}

/// Stores the report and asks the hub to read it.
fn record_run(hub: &Hub, who: &str, report: &Value) -> ToolResult {
    let stored = ok(hub.execute(
        &actor(who),
        Command::AddArtifact {
            bytes: serde_json::to_vec(report).unwrap(),
            media_type: "application/json".into(),
            name: Some("suite-report.json".into()),
        },
    ));
    autonomy(
        hub,
        who,
        AutonomyCommand::RecordSuiteRun {
            report: stored.artifacts[0].clone(),
        },
    )
}

fn set_level(
    hub: &Hub,
    who: &str,
    class: &str,
    level: DesignLevel,
    run: Option<&Digest>,
) -> ToolResult {
    autonomy(
        hub,
        who,
        AutonomyCommand::SetLevel {
            class: class_id(class),
            level,
            run: run.cloned(),
            reason: None,
        },
    )
}

fn shown(hub: &Hub, class: &str) -> Value {
    let all = ok(autonomy(hub, "agent-1", AutonomyCommand::Show));
    all.metadata["classes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["class"] == class)
        .unwrap()
        .clone()
}

/// The strong stand-in passes every task up to D3; D4 headroom fails.
const STRONG: &[(&str, &str, bool)] = &[
    ("single-plate", "D1", true),
    ("bracket-pair", "D2", true),
    ("plate-and-screws", "D3", true),
    ("ten-part-frame", "D4", false),
];

/// The weak stand-in passes the single part only.
const WEAK: &[(&str, &str, bool)] = &[
    ("single-plate", "D1", true),
    ("bracket-pair", "D2", false),
    ("plate-and-screws", "D3", false),
    ("ten-part-frame", "D4", false),
];

/// A class at `level` with a qualifying run in force, and the box in it.
/// Finishes a build of the box's latest revision, on paper, as a named person.
fn finish_build(hub: &Hub, name: &str) {
    let state = hub.state(&actor("mario").tenant).unwrap();
    let revision = state.products.products[&box_id()]
        .revisions
        .last()
        .unwrap()
        .clone();
    let items: Vec<_> = state
        .products
        .flatten(&revision)
        .unwrap()
        .into_iter()
        .map(|(item, _, _)| item)
        .collect();
    let build = harness_core::BuildId::parse(name).unwrap();
    let run = |command| ok(product(hub, "mario", ProductCommand::Build(command)));
    run(BuildCommand::Start {
        build: build.clone(),
        revision,
        quantity: 1,
    });
    for item in items {
        run(BuildCommand::SetStatus {
            build: build.clone(),
            line: LineRef {
                item,
                unit: None,
                route: None,
            },
            status: Status::Received,
            source: Some(Source::Stock {
                note: "Shelf B2.".into(),
            }),
        });
    }
    run(BuildCommand::Finish { build });
}

fn ceiling(hub: &Hub, who: &str, level: DesignLevel) -> ToolResult {
    autonomy(
        hub,
        who,
        AutonomyCommand::SetCeiling {
            level,
            reason: "Decision recorded by Mario.".into(),
        },
    )
}

/// Assigns the box to `bolted` if needed, finishes a build of it and raises
/// the ceiling to D4.
fn open_ceiling(hub: &Hub) {
    let state = hub.state(&actor("mario").tenant).unwrap();
    if !state.products.autonomy.assignments.contains_key(&box_id()) {
        ok(assign(hub, "box", "bolted"));
    }
    finish_build(hub, "unit-1");
    ok(ceiling(hub, "mario", DesignLevel::D4));
}

fn class_at(hub: &Hub, level: DesignLevel) -> Digest {
    ok(declare(hub, "bolted", "D1"));
    ok(assign(hub, "box", "bolted"));
    ok(in_force(hub, "mario", "model-a"));
    let run = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("bolted", "strong", "model-a", STRONG),
        )),
        "run",
    );
    if level >= DesignLevel::D3 {
        open_ceiling(hub);
    }
    let mut at = DesignLevel::D1;
    for step in [DesignLevel::D2, DesignLevel::D3] {
        if step > level {
            break;
        }
        ok(set_level(hub, "mario", "bolted", step, Some(&run)));
        at = step;
    }
    if level == DesignLevel::D0 {
        ok(autonomy(
            hub,
            "mario",
            AutonomyCommand::SetLevel {
                class: class_id("bolted"),
                level: DesignLevel::D0,
                run: None,
                reason: Some("Start with a person on every change.".into()),
            },
        ));
        at = DesignLevel::D0;
    }
    if level == DesignLevel::D4 {
        // D4 needs a run that passes a D4 task.
        let all = report(
            "bolted",
            "strong-plus",
            "model-a",
            &[
                ("single-plate", "D1", true),
                ("bracket-pair", "D2", true),
                ("plate-and-screws", "D3", true),
                ("ten-part-frame", "D4", true),
            ],
        );
        let better = digest(&ok(record_run(hub, "agent-1", &all)), "run");
        ok(set_level(
            hub,
            "mario",
            "bolted",
            DesignLevel::D4,
            Some(&better),
        ));
        at = DesignLevel::D4;
    }
    assert_eq!(shown(hub, "bolted")["effective_level"], at.as_str());
    run
}

#[test]
fn a_class_starts_at_d0_or_d1_and_only_a_named_person_declares_assigns_and_finds() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &declare(hub, "bolted", "D2"),
        "starts at D0 or D1",
        before,
    );
    refused_writes_nothing(
        hub,
        &autonomy(
            hub,
            "agent-1",
            AutonomyCommand::DeclareClass {
                class: class_id("bolted"),
                content: serde_json::from_value(json!({ "statement": "Bolted.", "level": "D1" }))
                    .unwrap(),
            },
        ),
        "not a declared approver",
        before,
    );
    ok(declare(hub, "bolted", "D1"));
    ok(declare(hub, "single", "D0"));
    refused(&declare(hub, "bolted", "D0"), "already exists");
    refused(&assign(hub, "nothing", "bolted"), "not found");
    refused(
        &autonomy(
            hub,
            "agent-1",
            AutonomyCommand::Assign {
                product: box_id(),
                class: class_id("bolted"),
            },
        ),
        "not a declared approver",
    );
    ok(assign(hub, "box", "bolted"));
    refused(&assign(hub, "box", "bolted"), "already in class");
    // Reassigning is allowed and recorded.
    ok(assign(hub, "box", "single"));
    ok(assign(hub, "box", "bolted"));
    let all = ok(autonomy(hub, "agent-1", AutonomyCommand::Show));
    assert_eq!(
        all.metadata["assignment_history"].as_array().unwrap().len(),
        3
    );

    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &in_force(hub, "agent-1", "model-a"),
        "not a declared approver",
        before,
    );
    ok(in_force(hub, "mario", "model-a"));
    refused(&in_force(hub, "mario", "model-a"), "already in force");

    let finding = |who: &str| {
        autonomy(
            hub,
            who,
            AutonomyCommand::RecordFinding {
                class: class_id("bolted"),
                product_revision: f.first.clone(),
                statement: "The screws stripped on the first build.".into(),
            },
        )
    };
    refused(&finding("agent-1"), "not a declared approver");
    ok(finding("mario"));
    // A finding names a revision of a product in that class.
    refused(
        &autonomy(
            hub,
            "mario",
            AutonomyCommand::RecordFinding {
                class: class_id("single"),
                product_revision: f.first.clone(),
                statement: "Wrong class.".into(),
            },
        ),
        "not in class single",
    );
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_suite_report_is_read_from_the_store_and_a_bad_one_is_refused() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    ok(declare(hub, "bolted", "D1"));

    for (bad, needle) in [
        (json!({ "schema": "something-else" }), "not a suite report"),
        (
            {
                let mut r = report("bolted", "a", "m", STRONG);
                r["schema"] = json!("lightspeed.product-suite.v0");
                r
            },
            "schema",
        ),
        (report("unknown", "a", "m", STRONG), "not found"),
        (
            report(
                "bolted",
                "a",
                "m",
                &[("single-plate", "D1", true), ("single-plate", "D2", true)],
            ),
            "more than once",
        ),
        (
            {
                let mut r = report("bolted", "a", "m", STRONG);
                r["tasks"][0]["score"] = json!(0.5);
                r["tasks"][0]["failed_gates"] = json!(["interference"]);
                r
            },
            "score must be 0",
        ),
        (
            {
                let mut r = report("bolted", "a", "m", STRONG);
                r["budgets"] = json!({});
                r
            },
            "no budget",
        ),
    ] {
        let before = seq(hub);
        let result = record_run(hub, "agent-1", &bad);
        refused(&result, needle);
        // Only the stored report was written, never a run.
        assert_eq!(seq(hub), before + 1);
    }

    // Any staff actor may record a run: it is evidence, not a decision.
    let good = report("bolted", "strong", "model-a", STRONG);
    let recorded = ok(record_run(hub, "agent-1", &good));
    assert_eq!(recorded.metadata["qualifies_for"], "D3");
    // It qualifies at least the class's D1, so it passed; the count of
    // passed tasks has its own key.
    assert_eq!(recorded.metadata["passed"], true);
    assert_eq!(recorded.metadata["passed_tasks"], 3);
    assert_eq!(recorded.metadata["recorded_by"], "agent-1");
    assert!(
        recorded.summary.contains("recorded by agent-1"),
        "{}",
        recorded.summary
    );
    refused(&record_run(hub, "agent-1", &good), "already recorded");
    // A report that does not exist in the store is refused.
    refused(
        &autonomy(
            hub,
            "agent-1",
            AutonomyCommand::RecordSuiteRun {
                report: Digest::of(b"never stored"),
            },
        ),
        "not found",
    );
}

#[test]
fn two_stand_in_agents_give_two_results_and_the_better_qualifies_higher() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    ok(declare(hub, "bolted", "D1"));
    ok(in_force(hub, "mario", "model-a"));
    // The weak run first: a later run with the versions in force that does
    // not qualify a level counts against it.
    let weak = ok(record_run(
        hub,
        "agent-1",
        &report("bolted", "weak", "model-a", WEAK),
    ));
    // It qualifies D1, the level set, so it passed; it cannot raise the class.
    assert_eq!(weak.metadata["passed"], true);
    let strong = ok(record_run(
        hub,
        "agent-1",
        &report("bolted", "strong", "model-a", STRONG),
    ));
    assert_eq!(strong.metadata["passed"], true);
    assert_ne!(strong.metadata["run"], weak.metadata["run"]);
    assert_eq!(strong.metadata["qualifies_for"], "D3");
    assert_eq!(weak.metadata["qualifies_for"], "D1");
    // The weak run cannot raise the class; the strong one can.
    refused(
        &set_level(
            hub,
            "mario",
            "bolted",
            DesignLevel::D2,
            Some(&digest(&weak, "run")),
        ),
        "bracket-pair",
    );
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D2,
        Some(&digest(&strong, "run")),
    ));
    assert_eq!(shown(hub, "bolted")["effective_level"], "D2");
}

#[test]
fn a_level_is_raised_only_one_step_on_a_qualifying_run_by_a_named_person() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    ok(declare(hub, "bolted", "D1"));
    ok(declare(hub, "single", "D1"));
    ok(in_force(hub, "mario", "model-a"));
    let run = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("bolted", "strong", "model-a", STRONG),
        )),
        "run",
    );
    let other_versions = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("bolted", "strong", "model-b", STRONG),
        )),
        "run",
    );
    let other_class = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("single", "strong", "model-a", STRONG),
        )),
        "run",
    );
    open_ceiling(hub);
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &set_level(hub, "mario", "bolted", DesignLevel::D2, None),
        "needs a recorded suite run",
        before,
    );
    refused_writes_nothing(
        hub,
        &set_level(hub, "agent-1", "bolted", DesignLevel::D2, Some(&run)),
        "not a declared approver",
        before,
    );
    refused_writes_nothing(
        hub,
        &set_level(
            hub,
            "mario",
            "bolted",
            DesignLevel::D2,
            Some(&other_versions),
        ),
        "not the versions in force",
        before,
    );
    refused_writes_nothing(
        hub,
        &set_level(hub, "mario", "bolted", DesignLevel::D2, Some(&other_class)),
        "it is for class single",
        before,
    );
    refused_writes_nothing(
        hub,
        &set_level(hub, "mario", "bolted", DesignLevel::D3, Some(&run)),
        "one step at a time",
        before,
    );
    refused_writes_nothing(
        hub,
        &set_level(hub, "mario", "bolted", DesignLevel::D1, Some(&run)),
        "already at D1",
        before,
    );
    // D2 then D3 on the same run; D4 fails on the failed D4 task.
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D2,
        Some(&run),
    ));
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D3,
        Some(&run),
    ));
    refused(
        &set_level(hub, "mario", "bolted", DesignLevel::D4, Some(&run)),
        "ten-part-frame",
    );
    // A run with no task at a level is no evidence for it.
    let no_d4 = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("bolted", "x", "model-a", &STRONG[..3]),
        )),
        "run",
    );
    refused(
        &set_level(hub, "mario", "bolted", DesignLevel::D4, Some(&no_d4)),
        "no task that qualifies for D4",
    );
    // Lowering needs a reason and no evidence.
    refused(
        &set_level(hub, "mario", "bolted", DesignLevel::D1, None),
        "needs a reason",
    );
    ok(autonomy(
        hub,
        "mario",
        AutonomyCommand::SetLevel {
            class: class_id("bolted"),
            level: DesignLevel::D2,
            run: None,
            reason: Some("Sampling found sloppy fits.".into()),
        },
    ));
    let row = shown(hub, "bolted");
    assert_eq!(row["set_level"], "D2");
    assert_eq!(row["effective_level"], "D2");
    assert_eq!(row["rests_on"]["run"], run.as_str());
    assert_eq!(row["history"].as_array().unwrap().len(), 3);
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn new_versions_drop_the_effective_level_and_a_fresh_run_restores_it() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    class_at(hub, DesignLevel::D3);
    let events_before = seq(hub);
    ok(in_force(hub, "mario", "model-b"));
    // One event, and none against the class.
    assert_eq!(seq(hub), events_before + 1);
    let row = shown(hub, "bolted");
    assert_eq!(row["set_level"], "D3");
    assert_eq!(row["effective_level"], "D1");
    assert!(
        row["reason"].as_str().unwrap().contains("differ"),
        "{row:#}"
    );

    let fresh = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("bolted", "strong", "model-b", STRONG),
        )),
        "run",
    );
    // One step at a time from the effective level.
    refused(
        &set_level(hub, "mario", "bolted", DesignLevel::D3, Some(&fresh)),
        "one step at a time",
    );
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D2,
        Some(&fresh),
    ));
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D3,
        Some(&fresh),
    ));
    let row = shown(hub, "bolted");
    assert_eq!(row["effective_level"], "D3");
    assert!(row["reason"].is_null());
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_serious_finding_drops_the_effective_level_until_a_later_run() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    let run = class_at(hub, DesignLevel::D2);
    ok(autonomy(
        hub,
        "mario",
        AutonomyCommand::RecordFinding {
            class: class_id("bolted"),
            product_revision: f.first.clone(),
            statement: "The agent's bracket cracked in the first test.".into(),
        },
    ));
    let row = shown(hub, "bolted");
    assert_eq!(row["effective_level"], "D1");
    assert!(row["reason"].as_str().unwrap().contains("serious finding"));
    // The old run is from before the finding.
    refused(
        &set_level(hub, "mario", "bolted", DesignLevel::D2, Some(&run)),
        "before the latest serious finding",
    );
    // An agent's study is refused again at the capped level.
    refused(
        &open_study(hub, "agent-1", "after-finding"),
        "effective level D1",
    );
    let later = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("bolted", "strong", "model-a", &STRONG[..2]),
        )),
        "run",
    );
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D2,
        Some(&later),
    ));
    assert_eq!(shown(hub, "bolted")["effective_level"], "D2");
}

fn open_study(hub: &Hub, who: &str, name: &str) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Study(StudyCommand::Open {
            study: StudyId::parse(name).unwrap(),
            content: serde_json::from_value(json!({
                "product": "box",
                "question": "Which screw count is simplest?",
                "fixed": [],
                "measures": [{ "measure": "distinct_items", "better": "lower" }],
                "budget": { "max_candidates": 5, "wall_minutes": 60 }
            }))
            .unwrap(),
        }),
    )
}

fn add_candidate(hub: &Hub, who: &str, name: &str, revision: &Digest) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Study(StudyCommand::AddCandidate {
            study: StudyId::parse(name).unwrap(),
            revision: revision.clone(),
            spend: Spend::default().into(),
            note: None,
        }),
    )
}

fn conclude(hub: &Hub, who: &str, name: &str) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Study(StudyCommand::Conclude {
            study: StudyId::parse(name).unwrap(),
        }),
    )
}

fn pass(hub: &Hub, who: &str, revision: &Digest, level: Level) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Gate(GateCommand::Pass {
            revision: revision.clone(),
            level,
        }),
    )
}

#[test]
fn at_d0_an_agent_changes_no_design_but_still_reads_and_proposes() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    ok(open_study(hub, "mario", "early"));
    let run = class_at(hub, DesignLevel::D0);
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &submit(hub, "agent-1", "plate", "plate = box(100, 60, 12)"),
        "class bolted at effective level D0 Assist",
        before,
    );
    refused_writes_nothing(
        hub,
        &revise(hub, "agent-1", &f.first, 6, &f.plate),
        "record a product revision",
        before,
    );
    refused_writes_nothing(
        hub,
        &add_candidate(hub, "agent-1", "early", &f.first),
        "add a study candidate",
        before,
    );
    // Reading and proposing still work.
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Bom {
            revision: f.first.clone(),
            flatten: true,
        },
    ));
    require_cost(hub);
    // A part on no classed product is not held back.
    ok(submit(hub, "agent-1", "spare", "spare = box(1, 1, 1)"));
    // A named person is never restricted by a level.
    ok(submit(hub, "mario", "plate", "plate = box(100, 60, 12)"));
    let second = digest(
        &ok(revise(hub, "mario", &f.first, 6, &f.plate)),
        "product_revision",
    );
    ok(add_candidate(hub, "mario", "early", &second));

    // At D1 the agent submits candidates and revisions again.
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D1,
        Some(&run),
    ));
    ok(submit(hub, "agent-1", "plate", "plate = box(100, 60, 14)"));
    ok(revise(hub, "agent-1", &second, 8, &f.plate));
    ok(add_candidate(hub, "agent-1", "early", &f.first));
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn an_agent_runs_a_whole_study_only_at_d2() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    let run = class_at(hub, DesignLevel::D1);
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &open_study(hub, "agent-1", "one"),
        "open a study only at D2 Explore",
        before,
    );
    // A person opens it; the agent may add candidates at D1 but not conclude.
    ok(open_study(hub, "mario", "one"));
    ok(add_candidate(hub, "agent-1", "one", &f.first));
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &conclude(hub, "agent-1", "one"),
        "conclude a study",
        before,
    );
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D2,
        Some(&run),
    ));
    ok(conclude(hub, "agent-1", "one"));
    ok(open_study(hub, "agent-1", "two"));
    ok(add_candidate(hub, "agent-1", "two", &f.first));
    ok(conclude(hub, "agent-1", "two"));
    // Choosing among finalists stays with a named person.
    refused(
        &product(
            hub,
            "agent-1",
            ProductCommand::Study(StudyCommand::Choose {
                study: StudyId::parse("two").unwrap(),
                revision: f.first.clone(),
            }),
        ),
        "not a declared approver",
    );
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn an_agent_passes_concept_and_prototype_only_at_d3_and_the_pass_replays() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    require_cost(hub);
    let run = class_at(hub, DesignLevel::D2);
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &pass(hub, "agent-1", &f.first, Level::Concept),
        "pass the concept gate only at D3 Iterate",
        before,
    );
    open_ceiling(hub);
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D3,
        Some(&run),
    ));
    let passed = ok(pass(hub, "agent-1", &f.first, Level::Concept));
    assert_eq!(passed.metadata["level"], "concept");
    // Nothing missing is still the rule: prototype needs the assembly check first.
    refused(
        &pass(hub, "agent-1", &f.first, Level::Prototype),
        "assembly:not_checked",
    );
    // The screws have no geometry, so an assembly check with them in is
    // uncertain; the agent takes a revision of placed parts only through.
    let plate_only = placed_plate_only(hub, &f);
    ok(pass(hub, "agent-1", &plate_only, Level::Concept));
    ok(pass(hub, "agent-1", &plate_only, Level::Prototype));
    let state = hub.state(&actor("mario").tenant).unwrap();
    assert!(state
        .products
        .gates
        .passes
        .iter()
        .all(|pass| pass.passed.by.as_str() == "agent-1"));
    // The agent's passes replay, checked again with who signed them.
    hub.verify(&actor("mario").tenant).unwrap();
    drop(open(w.root.path()));
}

#[test]
fn at_d4_an_agent_still_cannot_do_what_needs_a_person() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    require_cost(hub);
    let run = class_at(hub, DesignLevel::D4);
    ok(pass(hub, "agent-1", &f.first, Level::Concept));
    let plate_only = placed_plate_only(hub, &f);
    ok(pass(hub, "agent-1", &plate_only, Level::Concept));
    ok(pass(hub, "agent-1", &plate_only, Level::Prototype));
    let before = seq(hub);
    // Pilot and production need a person at every level.
    refused_writes_nothing(
        hub,
        &pass(hub, "agent-1", &f.first, Level::Pilot),
        "not a declared approver",
        before,
    );
    refused_writes_nothing(
        hub,
        &pass(hub, "agent-1", &f.first, Level::Production),
        "not a declared approver",
        before,
    );
    // Accepting a finding.
    refused_writes_nothing(
        hub,
        &product(
            hub,
            "agent-1",
            ProductCommand::Gate(GateCommand::Accept {
                revision: f.first.clone(),
                level: Level::Pilot,
                key: "build:none_finished".into(),
                reason: "No.".into(),
            }),
        ),
        "not a declared approver",
        before,
    );
    // Approving an alternate offer.
    let alternate = offer(
        hub,
        json!({
            "item": { "catalogue": "screw" }, "supplier": "other-co", "url": "https://example.com/m6",
            "price": { "minor_units": 90, "currency": "NZD", "gst": "included" },
            "pack": { "value": 10, "unit": "each" },
            "attributes": { "thread": { "text": "M6" }, "length": { "value": 16, "unit": "mm" } }
        }),
        "<html>m6</html>",
    );
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &product(
            hub,
            "agent-1",
            ProductCommand::Sourcing(SourcingCommand::ApproveAlternate {
                offer: alternate.clone(),
            }),
        ),
        "not a declared approver",
        before,
    );
    // Rejecting an offer for an item of a classed product.
    refused_writes_nothing(
        hub,
        &product(
            hub,
            "agent-1",
            ProductCommand::Sourcing(SourcingCommand::RejectOffer {
                offer: alternate.clone(),
                reason: "Too dear.".into(),
            }),
        ),
        "which is in a design class",
        before,
    );
    // An offer for an item on no classed product: anyone may still reject it, as in step 2.
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse("washer").unwrap(),
            content: serde_json::from_value(
                json!({ "name": "M5 washer", "class": "washer", "attributes": {} }),
            )
            .unwrap(),
        }),
    ));
    let washer = offer(
        hub,
        json!({
            "item": { "catalogue": "washer" }, "supplier": "fastener-co", "url": "https://example.com/washer",
            "price": { "minor_units": 10, "currency": "NZD", "gst": "included" },
            "pack": { "value": 10, "unit": "each" }
        }),
        "<html>washers</html>",
    );
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Sourcing(SourcingCommand::RejectOffer {
            offer: washer,
            reason: "Not needed.".into(),
        }),
    ));
    // Choosing a finalist.
    ok(open_study(hub, "agent-1", "s"));
    ok(add_candidate(hub, "agent-1", "s", &f.first));
    ok(conclude(hub, "agent-1", "s"));
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &product(
            hub,
            "agent-1",
            ProductCommand::Study(StudyCommand::Choose {
                study: StudyId::parse("s").unwrap(),
                revision: f.first.clone(),
            }),
        ),
        "not a declared approver",
        before,
    );
    // Setting a level, declaring versions, recording a serious finding.
    refused_writes_nothing(
        hub,
        &autonomy(
            hub,
            "agent-1",
            AutonomyCommand::SetLevel {
                class: class_id("bolted"),
                level: DesignLevel::D3,
                run: None,
                reason: Some("I would rather.".into()),
            },
        ),
        "not a declared approver",
        before,
    );
    refused_writes_nothing(
        hub,
        &set_level(hub, "agent-1", "bolted", DesignLevel::D4, Some(&run)),
        "not a declared approver",
        before,
    );
    refused_writes_nothing(
        hub,
        &in_force(hub, "agent-1", "model-z"),
        "not a declared approver",
        before,
    );
    refused_writes_nothing(
        hub,
        &autonomy(
            hub,
            "agent-1",
            AutonomyCommand::RecordFinding {
                class: class_id("bolted"),
                product_revision: f.first.clone(),
                statement: "x".into(),
            },
        ),
        "not a declared approver",
        before,
    );
    hub.verify(&actor("mario").tenant).unwrap();
}

/// Appends `record`, signed by `who`, after the honest log and replays it.
fn forge(w: &World, who: &str, record: ProductEvent) -> Result<TenantState, Error> {
    let tenant = actor("mario").tenant;
    let log = FsEventLog::new(w.root.path());
    let mut events = log.read(&tenant).unwrap();
    let mut forged = log
        .append_all(
            &tenant,
            &ActorId::parse(who).unwrap(),
            START,
            None,
            vec![EventKind::Product { record }],
        )
        .unwrap();
    events.append(&mut forged);
    TenantState::replay(&events)
}

fn forged_pass(revision: &Digest, level: Level, approver: &str, basis: Basis) -> ProductEvent {
    ProductEvent::Gate {
        record: GateEvent::Passed {
            product_revision: revision.clone(),
            level,
            approver: ActorId::parse(approver).unwrap(),
            basis: Box::new(basis),
        },
    }
}

#[test]
fn a_forged_agent_pass_fails_replay() {
    // An agent passing pilot, at D4.
    {
        let w = world();
        let hub = &w.hub;
        let f = fixture(hub);
        require_cost(hub);
        class_at(hub, DesignLevel::D4);
        let error = forge(
            &w,
            "agent-1",
            forged_pass(&f.first, Level::Pilot, "agent-1", Basis::default()),
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("not a declared approver"),
            "{error}"
        );
    }
    // An agent passing concept while the class was at D2: the basis is the
    // honest one, so only the level and the signer decide. Each case is a
    // fresh log, because a forged entry is written to disk.
    let at_d2 = || {
        let w = world();
        let f = fixture(&w.hub);
        require_cost(&w.hub);
        class_at(&w.hub, DesignLevel::D2);
        let checked = ok(product(
            &w.hub,
            "agent-1",
            ProductCommand::Gate(GateCommand::Check {
                revision: f.first.clone(),
                level: Level::Concept,
            }),
        ));
        let basis: Basis = serde_json::from_value(checked.metadata["basis"].clone()).unwrap();
        (w, f.first, basis)
    };
    let (w, first, basis) = at_d2();
    let error = forge(
        &w,
        "agent-1",
        forged_pass(&first, Level::Concept, "agent-1", basis),
    )
    .unwrap_err();
    assert!(error.to_string().contains("effective level D2"), "{error}");
    // The same pass in a person's name is refused when an agent signed it.
    let (w, first, basis) = at_d2();
    let error = forge(
        &w,
        "agent-1",
        forged_pass(&first, Level::Concept, "mario", basis),
    )
    .unwrap_err();
    assert!(error.to_string().contains("recorded by agent-1"), "{error}");
    // Signed by the person it names, it replays.
    let (w, first, basis) = at_d2();
    forge(
        &w,
        "mario",
        forged_pass(&first, Level::Concept, "mario", basis),
    )
    .unwrap();
}

#[test]
fn a_forged_autonomy_decision_by_an_agent_fails_replay() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    ok(declare(hub, "bolted", "D1"));
    let error = forge(
        &w,
        "agent-1",
        ProductEvent::Autonomy {
            record: serde_json::from_value(json!({
                "autonomy_event": "versions_declared",
                "versions": { "model": "m", "harness": "h", "skills": "s" }
            }))
            .unwrap(),
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("not a declared approver"),
        "{error}"
    );
}

#[test]
fn unclassed_products_behave_as_before_and_tenants_are_kept_apart() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    // A class exists but the box is not in it: the agent does as before.
    ok(declare(hub, "bolted", "D0"));
    ok(revise(hub, "agent-1", &f.first, 6, &f.plate));
    ok(open_study(hub, "agent-1", "free"));
    ok(add_candidate(hub, "agent-1", "free", &f.first));
    ok(conclude(hub, "agent-1", "free"));
    require_cost(hub);
    refused(
        &pass(hub, "agent-1", &f.first, Level::Concept),
        "not a declared approver",
    );

    // Another tenant sees none of it and cannot use it.
    let other = Context {
        tenant: TenantId::parse("other").unwrap(),
        ..actor("mario")
    };
    let shown = ok(hub.execute(
        &other,
        Command::Product(ProductCommand::Autonomy(AutonomyCommand::Show)),
    ));
    assert_eq!(shown.metadata["classes"], json!([]));
    let assigned = hub.execute(
        &other,
        Command::Product(ProductCommand::Autonomy(AutonomyCommand::Assign {
            product: box_id(),
            class: class_id("bolted"),
        })),
    );
    assert!(!assigned.ok);
    // Customers are refused, as for every product command.
    let customer = Context {
        role: Role::Customer,
        ..actor("mario")
    };
    assert!(
        !hub.execute(
            &customer,
            Command::Product(ProductCommand::Autonomy(AutonomyCommand::Show))
        )
        .ok
    );
}

#[test]
fn the_ceiling_holds_classes_at_d2_until_a_classed_product_is_built_and_a_person_decides() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    let run = class_at(hub, DesignLevel::D2);
    let shown = ok(autonomy(hub, "agent-1", AutonomyCommand::Show));
    assert_eq!(shown.metadata["ceiling"], "D2");
    // A qualifying run is not enough above the default ceiling.
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &set_level(hub, "mario", "bolted", DesignLevel::D3, Some(&run)),
        "above the tenant's autonomy ceiling of D2",
        before,
    );
    // The ceiling rises above D2 only after a finished build of a classed product, by a named person.
    refused_writes_nothing(
        hub,
        &ceiling(hub, "mario", DesignLevel::D3),
        "needs a finished build",
        before,
    );
    finish_build(hub, "unit-1");
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &ceiling(hub, "agent-1", DesignLevel::D3),
        "not a declared approver",
        before,
    );
    refused(
        &autonomy(
            hub,
            "mario",
            AutonomyCommand::SetCeiling {
                level: DesignLevel::D3,
                reason: " ".into(),
            },
        ),
        "empty",
    );
    ok(ceiling(hub, "mario", DesignLevel::D3));
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D3,
        Some(&run),
    ));
    assert_eq!(shown_class(hub)["effective_level"], "D3");
    // Lowering the ceiling caps the effective level, and says why.
    ok(ceiling(hub, "mario", DesignLevel::D1));
    let row = shown_class(hub);
    assert_eq!(
        (row["set_level"].as_str(), row["effective_level"].as_str()),
        (Some("D3"), Some("D1"))
    );
    assert!(
        row["reason"].as_str().unwrap().contains("ceiling is D1"),
        "{row:#}"
    );
    refused(
        &pass(hub, "agent-1", &f.first, Level::Concept),
        "effective level D1",
    );
    let all = ok(autonomy(hub, "agent-1", AutonomyCommand::Show));
    assert_eq!(
        all.metadata["ceiling_record"]["reason"],
        "Decision recorded by Mario."
    );
    assert_eq!(all.metadata["ceiling_record"]["set"]["by"], "mario");
    hub.verify(&actor("mario").tenant).unwrap();
}

fn shown_class(hub: &Hub) -> Value {
    let all = ok(autonomy(hub, "agent-1", AutonomyCommand::Show));
    all.metadata["classes"][0].clone()
}

#[test]
fn a_forged_level_above_the_ceiling_fails_replay() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    let run = class_at(hub, DesignLevel::D2);
    let error = forge(
        &w,
        "mario",
        ProductEvent::Autonomy {
            record: serde_json::from_value(json!({
                "autonomy_event": "level_set", "class": "bolted", "level": "D3", "run": run
            }))
            .unwrap(),
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("autonomy ceiling"), "{error}");
}

fn declare_policy(hub: &Hub, who: &str, approvers: &[&str]) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(
                json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": approvers }),
            )
            .unwrap(),
        }),
    )
}

#[test]
fn only_a_current_approver_changes_the_sourcing_policy() {
    let w = world();
    let hub = &w.hub;
    // The first declaration is open to any staff actor: it names the approvers.
    ok(declare_policy(hub, "agent-1", &["mario"]));
    // After that an agent cannot name itself.
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &declare_policy(hub, "agent-1", &["mario", "agent-1"]),
        "change the sourcing policy",
        before,
    );
    // A current approver can, and the new approvers take over.
    ok(declare_policy(hub, "mario", &["priya"]));
    refused(
        &declare_policy(hub, "mario", &["mario"]),
        "change the sourcing policy",
    );
    ok(declare_policy(hub, "priya", &["priya", "mario"]));
    // A policy that names nobody is refused.
    refused(&declare_policy(hub, "priya", &[]), "approvers");
    hub.verify(&actor("mario").tenant).unwrap();

    // A forged redeclaration by a non-approver fails replay.
    let error = forge(
        &w,
        "agent-1",
        ProductEvent::Sourcing {
            record: serde_json::from_value(json!({
                "sourcing": "policy_declared",
                "content": { "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["agent-1"] }
            }))
            .unwrap(),
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("change the sourcing policy"),
        "{error}"
    );
}

/// A policy naming mario and priya, a screw with a length, and an offer for a
/// longer screw recorded by mario: an alternate that waits for an approver.
fn alternate_waiting(hub: &Hub) -> Digest {
    ok(declare_policy(hub, "mario", &["mario", "priya"]));
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse("m5-screw").unwrap(),
            content: serde_json::from_value(json!({
                "name": "M5 screw", "class": "screw",
                "attributes": { "length": { "value": 16, "unit": "mm" } }
            }))
            .unwrap(),
        }),
    ));
    let offer = ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::RecordOffer {
            spec: serde_json::from_value(json!({
                "item": { "catalogue": "m5-screw" }, "supplier": "fastener-co",
                "url": "https://example.com/m5",
                "attributes": { "length": { "value": 20, "unit": "mm" } }
            }))
            .unwrap(),
            capture: b"<html>M5 x 20</html>".to_vec(),
            capture_media_type: "text/html".into(),
        }),
    ));
    assert_eq!(offer.metadata["standing"], "alternate_needs_approval");
    digest(&offer, "offer")
}

fn forged_sourcing(record: Value) -> ProductEvent {
    ProductEvent::Sourcing {
        record: serde_json::from_value(record).unwrap(),
    }
}

#[test]
fn a_forged_approval_by_the_offers_recorder_fails_replay() {
    let w = world();
    let offer = alternate_waiting(&w.hub);
    let approval = json!({ "sourcing": "alternate_approved", "offer": offer });
    let error = forge(&w, "mario", forged_sourcing(approval.clone())).unwrap_err();
    assert!(error.to_string().contains("recorded this offer"), "{error}");
    // Signed by an agent, it is refused as not a named person.
    let w = world();
    alternate_waiting(&w.hub);
    let error = forge(&w, "agent-1", forged_sourcing(approval.clone())).unwrap_err();
    assert!(
        error.to_string().contains("not a declared approver"),
        "{error}"
    );
    // Signed by another approver, it replays.
    let w = world();
    alternate_waiting(&w.hub);
    let state = forge(&w, "priya", forged_sourcing(approval)).unwrap();
    assert_eq!(
        state.products.sourcing.offers[&offer]
            .approved_by
            .as_ref()
            .map(ActorId::as_str),
        Some("priya")
    );
}

#[test]
fn a_forged_preference_set_by_a_non_approver_fails_replay() {
    let preference =
        json!({ "sourcing": "catalogue_preference_set", "item": "m5-screw", "preferred": true });
    let w = world();
    alternate_waiting(&w.hub);
    let error = forge(&w, "agent-1", forged_sourcing(preference.clone())).unwrap_err();
    assert!(
        error.to_string().contains("set a preferred item"),
        "{error}"
    );
    // Signed by an approver, it replays.
    let w = world();
    alternate_waiting(&w.hub);
    let state = forge(&w, "mario", forged_sourcing(preference)).unwrap();
    assert!(state.products.sourcing.catalogue[&CatalogueId::parse("m5-screw").unwrap()].preferred);
}

/// A named-person decision written straight into the log: signed by an agent
/// it fails replay with the action's words; signed by the approver the same
/// entry replays, so the entry is otherwise valid. Each case is a fresh log,
/// because a forged entry is written to disk.
fn person_only(setup: impl Fn(&Hub, &Fixture) -> ProductEvent, action: &str) {
    let w = world();
    let f = fixture(&w.hub);
    let record = setup(&w.hub, &f);
    let error = forge(&w, "agent-1", record).unwrap_err().to_string();
    assert!(
        error.contains("not a declared approver") && error.contains(action),
        "{error}"
    );
    let w = world();
    let f = fixture(&w.hub);
    let record = setup(&w.hub, &f);
    forge(&w, "mario", record).unwrap();
}

/// Starts build `b1` of the fixture's first revision, as a named person.
fn started(hub: &Hub, f: &Fixture) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Build(BuildCommand::Start {
            build: harness_core::BuildId::parse("b1").unwrap(),
            revision: f.first.clone(),
            quantity: 1,
        }),
    ));
}

fn forged(record: Value) -> ProductEvent {
    serde_json::from_value(record).unwrap()
}

fn requirement(hub: &Hub, method: &str) -> Digest {
    digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Verify(VerificationCommand::AddRequirement {
                content: serde_json::from_value(json!({
                    "product": "box", "statement": "The lid closes by hand.", "source": "Brief",
                    "method": method
                }))
                .unwrap(),
            }),
        )),
        "requirement",
    )
}

#[test]
fn a_forged_build_finish_by_an_agent_fails_replay() {
    person_only(
        |hub, f| {
            started(hub, f);
            // Every line in hand, as a named person says.
            let state = hub.state(&actor("mario").tenant).unwrap();
            let build = harness_core::BuildId::parse("b1").unwrap();
            for line in &state.products.builds.builds[&build].lines {
                ok(product(
                    hub,
                    "mario",
                    ProductCommand::Build(BuildCommand::SetStatus {
                        build: build.clone(),
                        line: LineRef {
                            item: line.planned.item.clone(),
                            unit: None,
                            route: None,
                        },
                        status: Status::Received,
                        source: Some(Source::Stock {
                            note: "Shelf B2.".into(),
                        }),
                    }),
                ));
            }
            forged(
                json!({ "kind": "build", "record": { "build_event": "finished", "build": "b1" } }),
            )
        },
        "finish a build",
    );
}

#[test]
fn a_forged_line_in_hand_by_an_agent_fails_replay() {
    let set = |status: &str| {
        let status = status.to_owned();
        move |hub: &Hub, f: &Fixture| {
            started(hub, f);
            forged(json!({ "kind": "build", "record": {
                "build_event": "status_set", "build": "b1", "line": 0, "status": status,
                "source": { "from": "stock", "note": "Shelf B2." }
            } }))
        }
    };
    person_only(set("received"), "mark a line received or made");
    // Ordering is open to an agent, on replay as when planned.
    let w = world();
    let f = fixture(&w.hub);
    let record = set("ordered")(&w.hub, &f);
    forge(&w, "agent-1", record).unwrap();
}

#[test]
fn a_forged_line_made_by_an_agent_fails_replay() {
    // A revision that makes the plate in house, so its line can be made; the
    // agent may move it to in_work.
    person_only(
        |hub, f| {
            let made = digest(
                &ok(product(
                    hub,
                    "agent-1",
                    ProductCommand::Revise {
                        product: box_id(),
                        parent: Some(f.first.clone()),
                        lines: serde_json::from_value(json!([
                            { "designator": "P1", "item": { "part_revision": f.plate }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }
                        ]))
                        .unwrap(),
                        change: Some(
                            serde_json::from_value(json!({ "reason": "Make the plate in house." }))
                                .unwrap(),
                        ),
                    },
                )),
                "product_revision",
            );
            ok(product(
                hub,
                "mario",
                ProductCommand::Build(BuildCommand::Start {
                    build: harness_core::BuildId::parse("b1").unwrap(),
                    revision: made,
                    quantity: 1,
                }),
            ));
            ok(product(
                hub,
                "agent-1",
                ProductCommand::Build(BuildCommand::SetStatus {
                    build: harness_core::BuildId::parse("b1").unwrap(),
                    line: LineRef {
                        item: serde_json::from_value(json!({ "part_revision": f.plate })).unwrap(),
                        unit: None,
                        route: None,
                    },
                    status: Status::InWork,
                    source: None,
                }),
            ));
            forged(json!({ "kind": "build", "record": {
                "build_event": "status_set", "build": "b1", "line": 0, "status": "made",
                "source": { "from": "stock", "note": "Shelf B2." }
            } }))
        },
        "mark a line received or made",
    );
}

#[test]
fn a_forged_delivery_by_an_agent_fails_replay() {
    person_only(
        |hub, f| {
            started(hub, f);
            forged(
                json!({ "kind": "build", "record": { "build_event": "units", "record": {
                "unit_event": "received", "build": "b1", "line": 0, "quantity": "1", "lot": "lot-a",
                "source": { "from": "stock", "note": "Shelf B2." }
            } } }),
            )
        },
        "record that items arrived",
    );
}

#[test]
fn a_forged_assembly_confirmation_by_an_agent_fails_replay() {
    person_only(
        |hub, f| {
            let planned = ok(product(
                hub,
                "agent-1",
                ProductCommand::Build(BuildCommand::Units(
                    harness_core::lots::UnitCommand::PlanAssembly {
                        revision: f.first.clone(),
                        steps: serde_json::from_value(json!([
                            { "title": "Place the plate", "tool": "by hand", "items": [{ "part_revision": f.plate }] },
                            { "title": "Drive the screws", "tool": "4 mm hex key", "items": [{ "catalogue": "screw" }] }
                        ]))
                        .unwrap(),
                    },
                )),
            ));
            forged(
                json!({ "kind": "build", "record": { "build_event": "units", "record": {
                "unit_event": "assembly_confirmed", "revision": f.first, "plan": planned.metadata["plan"]
            } } }),
            )
        },
        "confirm an assembly order",
    );
}

#[test]
fn a_forged_requirement_confirmation_by_an_agent_fails_replay() {
    person_only(
        |hub, _| {
            let requirement = requirement(hub, "inspection");
            forged(json!({ "kind": "verification", "record": {
                "verification": "requirement_confirmed", "requirement": requirement
            } }))
        },
        "confirm a product requirement",
    );
}

#[test]
fn a_forged_requirement_withdrawal_by_an_agent_fails_replay() {
    person_only(
        |hub, _| {
            let requirement = requirement(hub, "inspection");
            forged(json!({ "kind": "verification", "record": {
                "verification": "requirement_withdrawn", "requirement": requirement,
                "reason": "Not needed."
            } }))
        },
        "withdraw a product requirement",
    );
}

#[test]
fn a_forged_assumption_answer_by_an_agent_fails_replay() {
    person_only(
        |hub, _| {
            let assumption = digest(
                &ok(product(
                    hub,
                    "agent-1",
                    ProductCommand::Verify(VerificationCommand::RecordAssumption {
                        content: serde_json::from_value(json!({
                            "product": "box", "question": "What is the wall made of?", "assumed": "Timber studs."
                        }))
                        .unwrap(),
                        revisions: vec![],
                    }),
                )),
                "assumption",
            );
            forged(json!({ "kind": "verification", "record": {
                "verification": "assumption_answered", "assumption": assumption,
                "confirmed": true, "answer": null
            } }))
        },
        "answer an assumption",
    );
}

#[test]
fn a_forged_witnessed_demonstration_by_an_agent_fails_replay() {
    person_only(
        |hub, f| {
            let requirement = requirement(hub, "demonstration");
            ok(product(
                hub,
                "mario",
                ProductCommand::Verify(VerificationCommand::ConfirmRequirement {
                    requirement: requirement.clone(),
                }),
            ));
            forged(json!({ "kind": "verification", "record": {
                "verification": "result_recorded",
                "content": {
                    "requirement": requirement, "product_revision": f.first,
                    "method": "demonstration", "outcome": "passed", "truth": "reported",
                    "by_hub": false, "finding": "The lid closed by hand.",
                    "build": null, "artifact": null
                }
            } }))
        },
        "witness a demonstration",
    );
}

#[test]
fn a_lowering_is_never_refused_for_the_ceiling() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    class_at(hub, DesignLevel::D2);
    ok(ceiling(hub, "mario", DesignLevel::D0));
    // D1 is above the ceiling of D0, but it lowers the class from D2.
    ok(autonomy(
        hub,
        "mario",
        AutonomyCommand::SetLevel {
            class: class_id("bolted"),
            level: DesignLevel::D1,
            run: None,
            reason: Some("Hold the class lower while the ceiling is down.".into()),
        },
    ));
    let class = shown(hub, "bolted");
    assert_eq!(class["set_level"], "D1");
    assert_eq!(class["effective_level"], "D0");
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn show_says_an_unclassed_product_is_not_restricted_by_level() {
    let w = world();
    fixture(&w.hub);
    let all = ok(autonomy(&w.hub, "agent-1", AutonomyCommand::Show));
    assert!(
        all.summary.contains("not restricted by level")
            && all.summary.contains("decisions a named person makes"),
        "{}",
        all.summary
    );
    assert!(!all.summary.contains("treated as D1"), "{}", all.summary);
}

#[test]
fn a_later_run_that_does_not_qualify_caps_the_class_until_a_qualifying_run_is_named() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    class_at(hub, DesignLevel::D2);
    assert_eq!(shown(hub, "bolted")["effective_level"], "D2");
    // The suite is run again with the versions in force and fails D2.
    let weak = ok(record_run(
        hub,
        "agent-1",
        &report("bolted", "weak", "model-a", WEAK),
    ));
    assert_eq!(weak.metadata["passed"], false);
    assert!(
        weak.findings.iter().any(|f| f.contains("counts as D1")),
        "{:?}",
        weak.findings
    );
    let class = shown(hub, "bolted");
    assert_eq!(class["set_level"], "D2");
    assert_eq!(class["effective_level"], "D1");
    let reason = class["reason"].as_str().unwrap();
    assert!(
        reason.contains("recorded by agent-1") && reason.contains("bracket-pair"),
        "{reason}"
    );
    // The older run it rests on cannot be named again over the later one.
    let older = Digest::parse(class["rests_on"]["run"].as_str().unwrap()).unwrap();
    refused(
        &set_level(hub, "mario", "bolted", DesignLevel::D2, Some(&older)),
        "does not qualify the class for D2",
    );
    // A run that qualifies exactly the set level passed: it lifts the cap
    // once named.
    let exactly = ok(record_run(
        hub,
        "agent-1",
        &report("bolted", "fair", "model-a", &STRONG[..2]),
    ));
    assert_eq!(exactly.metadata["qualifies_for"], "D2");
    assert_eq!(exactly.metadata["passed"], true);
    // A run with other versions does not count against it.
    ok(record_run(
        hub,
        "agent-1",
        &report("bolted", "weak", "model-b", WEAK),
    ));
    // A new qualifying run, named by a person, lifts the cap.
    let strong = digest(
        &ok(record_run(
            hub,
            "agent-1",
            &report("bolted", "strong-again", "model-a", STRONG),
        )),
        "run",
    );
    assert_eq!(shown(hub, "bolted")["effective_level"], "D1");
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D2,
        Some(&strong),
    ));
    assert_eq!(shown(hub, "bolted")["effective_level"], "D2");
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_level_is_not_reaffirmed_on_its_own_run_and_d0_to_d1_needs_a_run() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    let run = class_at(hub, DesignLevel::D2);
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &set_level(hub, "mario", "bolted", DesignLevel::D2, Some(&run)),
        "already at D2 on suite run",
        before,
    );
    // Down to D0 with a reason, then back to D1 only on a run.
    ok(autonomy(
        hub,
        "mario",
        AutonomyCommand::SetLevel {
            class: class_id("bolted"),
            level: DesignLevel::D0,
            run: None,
            reason: Some("A person on every change for now.".into()),
        },
    ));
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &set_level(hub, "mario", "bolted", DesignLevel::D1, None),
        "needs a recorded suite run",
        before,
    );
    ok(set_level(
        hub,
        "mario",
        "bolted",
        DesignLevel::D1,
        Some(&run),
    ));
}

#[test]
fn a_forged_suite_run_or_ceiling_that_breaks_its_rule_fails_replay() {
    // A run whose report is not in the store.
    let w = world();
    fixture(&w.hub);
    ok(declare(&w.hub, "bolted", "D1"));
    let content = report("bolted", "strong", "model-a", STRONG);
    let error = forge(
        &w,
        "mario",
        ProductEvent::Autonomy {
            record: serde_json::from_value(json!({
                "autonomy_event": "suite_recorded",
                "report": Digest::of(b"never stored"),
                "content": content
            }))
            .unwrap(),
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
    // A ceiling above D2 with no finished build, signed by the approver.
    let w = world();
    fixture(&w.hub);
    let error = forge(
        &w,
        "mario",
        ProductEvent::Autonomy {
            record: serde_json::from_value(json!({
                "autonomy_event": "ceiling_set", "level": "D3", "reason": "Forged."
            }))
            .unwrap(),
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("finished build"), "{error}");
}

#[test]
fn the_lowest_class_of_the_products_using_a_part_decides_a_submission() {
    let w = world();
    let hub = &w.hub;
    let f = fixture(hub);
    // The box at D1; a tray that uses the same plate in a class at D0.
    ok(declare(hub, "bolted", "D1"));
    ok(assign(hub, "box", "bolted"));
    ok(declare(hub, "careful", "D0"));
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: ProductId::parse("tray").unwrap(),
            name: "Tray".into(),
        },
    ));
    ok(product(
        hub,
        "mario",
        ProductCommand::Revise {
            product: ProductId::parse("tray").unwrap(),
            parent: None,
            lines: serde_json::from_value(json!([
                { "designator": "P1", "item": { "part_revision": f.plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom" }
            ]))
            .unwrap(),
            change: None,
        },
    ));
    ok(assign(hub, "tray", "careful"));
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &submit(hub, "agent-1", "plate", "plate = box(100, 60, 12)"),
        "product tray is in design class careful at effective level D0",
        before,
    );
}

#[test]
fn a_suite_report_over_the_size_limit_is_refused() {
    let w = world();
    let hub = &w.hub;
    fixture(hub);
    ok(declare(hub, "bolted", "D1"));
    let stored = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: vec![b' '; harness_core::autonomy::MAX_REPORT_BYTES + 1],
            media_type: "application/json".into(),
            name: Some("suite-report.json".into()),
        },
    ));
    let before = seq(hub);
    refused_writes_nothing(
        hub,
        &autonomy(
            hub,
            "agent-1",
            AutonomyCommand::RecordSuiteRun {
                report: stored.artifacts[0].clone(),
            },
        ),
        "larger than 1048576 bytes",
        before,
    );
}
