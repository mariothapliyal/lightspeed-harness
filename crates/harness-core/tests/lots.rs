//! Product development step 3b proof: a two-unit build receives one line in
//! two deliveries from two lots; the as-built view names the lot in each
//! unit; a lookup from a lot finds the units and the build; a line is in hand
//! only when what has arrived reaches what it needs; and the drafted
//! procedure follows the order a person confirmed, each step with its tool.
//! See docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use harness_core::build::{BuildCommand, BuildEvent, Source, Status};
use harness_core::lots::{UnitCommand, UnitEvent};
use harness_core::product::{Decimal, Item, ProductCommand, ProductEvent};
use harness_core::sourcing::SourcingCommand;
use harness_core::{
    CatalogueId, Command, Digest, Hub, LotId, PartId, ProductId, SerialId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::*;

fn build(hub: &Hub, who: &str, command: BuildCommand) -> ToolResult {
    product(hub, who, ProductCommand::Build(command))
}

fn units(hub: &Hub, who: &str, command: UnitCommand) -> ToolResult {
    build(hub, who, BuildCommand::Units(command))
}

fn lot(text: &str) -> LotId {
    LotId::parse(text).unwrap()
}

fn serial(text: &str) -> SerialId {
    SerialId::parse(text).unwrap()
}

fn amount(text: &str) -> Decimal {
    Decimal::parse(text).unwrap()
}

fn stock(note: &str) -> Source {
    Source::Stock { note: note.into() }
}

struct Fixture {
    bracket: Item,
    screw: Item,
    stand: Digest,
    offer: Digest,
}

/// A stand is one made bracket and four bought screws.
fn fixture(hub: &Hub) -> Fixture {
    let me = actor("mario");
    let part = PartId::parse("bracket").unwrap();
    ok(hub.execute(
        &me,
        Command::CreatePart {
            part: part.clone(),
            name: "Bracket".into(),
        },
    ));
    let geometry = ok(hub.execute(
        &me,
        Command::AddArtifact {
            bytes: b"step".to_vec(),
            media_type: "model/step".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let bracket = Digest::parse(
        ok(hub.execute(
            &me,
            Command::CreateRevision {
                part,
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), geometry)]),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        ))
        .metadata["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    ok(declare_policy(hub, "mario", &["mario", "priya"]));
    catalogue(
        hub,
        "m5x16",
        json!({ "name": "M5 x 16 screw", "class": "screw", "attributes": { "length": { "value": 16, "unit": "mm" } } }),
    );
    let offer = Digest::parse(
        ok(product(
            hub,
            "agent-1",
            ProductCommand::Sourcing(SourcingCommand::RecordOffer {
                spec: serde_json::from_value(json!({
                    "item": { "catalogue": "m5x16" }, "supplier": "fastener-co", "url": "https://example.com/m5x16",
                    "attributes": { "length": { "value": 16, "unit": "mm" } }
                }))
                .unwrap(),
                capture: b"<html>M5 x 16</html>".to_vec(),
                capture_media_type: "text/html".into(),
            }),
        ))
        .metadata["offer"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: ProductId::parse("stand").unwrap(),
            name: "Stand".into(),
        },
    ));
    let stand = Digest::parse(
        ok(product(
            hub,
            "mario",
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("stand").unwrap(),
                parent: None,
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": bracket }, "quantity": { "value": 1, "unit": "each" }, "route": "make" },
                    { "designator": "F1", "item": { "catalogue": "m5x16" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }
                ]))
                .unwrap(),
            },
        ))
        .metadata["product_revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    Fixture {
        bracket: Item::PartRevision(bracket),
        screw: Item::Catalogue(CatalogueId::parse("m5x16").unwrap()),
        stand,
        offer,
    }
}

fn receive(
    hub: &Hub,
    who: &str,
    item: &Item,
    quantity: &str,
    from: &str,
    source: Source,
) -> ToolResult {
    units(
        hub,
        who,
        UnitCommand::Receive {
            build: id("b1"),
            line: on(item),
            quantity: amount(quantity),
            lot: lot(from),
            source,
            reason: None,
        },
    )
}

fn install(hub: &Hub, item: &Item, unit: &str, from: &str, quantity: &str) -> ToolResult {
    units(
        hub,
        "agent-1",
        UnitCommand::Install {
            build: id("b1"),
            line: on(item),
            unit: serial(unit),
            lot: lot(from),
            quantity: amount(quantity),
        },
    )
}

fn as_built(hub: &Hub) -> ToolResult {
    ok(build(
        hub,
        "agent-1",
        BuildCommand::AsBuilt { build: id("b1") },
    ))
}

#[test]
fn two_units_take_one_line_in_two_deliveries_from_two_lots_and_each_lot_is_traced() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    ok(build(
        &hub,
        "mario",
        BuildCommand::Start {
            build: id("b1"),
            revision: f.stand.clone(),
            quantity: 2,
        },
    ));
    let bought = |reference: &str| Source::Offer {
        offer: f.offer.clone(),
        order_reference: Some(reference.into()),
    };

    // Eight screws are needed. Five arrive first: the line is not in hand.
    refused(
        &receive(&hub, "agent-1", &f.screw, "5", "lot-a", bought("PO-1")),
        "not a declared approver",
    );
    let first = ok(receive(
        &hub,
        "mario",
        &f.screw,
        "5",
        "lot-a",
        bought("PO-1"),
    ));
    assert_eq!(first.metadata["in_hand"], false);
    let part = as_built(&hub);
    assert_eq!(part.metadata["lines"][1]["received"], "5");
    assert_eq!(part.metadata["lines"][1]["status"], "to_get");
    assert_eq!(part.metadata["all_lines_in_hand"], false);
    refused(
        &build(&hub, "mario", BuildCommand::Finish { build: id("b1") }),
        "not yet received or made",
    );

    // Three more from another lot bring it to eight: now it is in hand.
    let second = ok(receive(
        &hub,
        "priya",
        &f.screw,
        "3",
        "lot-b",
        bought("PO-2"),
    ));
    assert_eq!(second.metadata["in_hand"], true);
    let whole = as_built(&hub);
    assert_eq!(whole.metadata["lines"][1]["received"], "8");
    assert_eq!(whole.metadata["lines"][1]["status"], "received");
    assert_eq!(whole.metadata["lines"][1]["history"][0]["by"], "priya");
    assert_eq!(
        whole.metadata["lines"][1]["deliveries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    refused(
        &receive(&hub, "mario", &f.screw, "1", "lot-c", bought("PO-3")),
        "already received",
    );
    // The brackets come from the shop's own batch: a made line is in hand the same way.
    ok(receive(
        &hub,
        "mario",
        &f.bracket,
        "2",
        "batch-march",
        stock("Machined in March, shelf 3."),
    ));
    assert_eq!(as_built(&hub).metadata["lines"][0]["status"], "made");

    // Each unit gets a serial number: as many as the build makes, each used once.
    let serials = |build_id: &str, names: &[&str]| {
        units(
            &hub,
            "agent-1",
            UnitCommand::AssignSerials {
                build: id(build_id),
                serials: names.iter().map(|name| serial(name)).collect(),
            },
        )
    };
    refused(
        &install(&hub, &f.screw, "sn-001", "lot-a", "4"),
        "no unit with serial number",
    );
    refused(&serials("b1", &["sn-001"]), "needs that many");
    refused(&serials("b1", &["sn-001", "sn-001"]), "more than once");
    ok(serials("b1", &["sn-001", "sn-002"]));
    refused(&serials("b1", &["sn-003", "sn-004"]), "already has them");
    ok(build(
        &hub,
        "mario",
        BuildCommand::Start {
            build: id("b2"),
            revision: f.stand.clone(),
            quantity: 1,
        },
    ));
    refused(
        &serials("b2", &["sn-002"]),
        "already names a unit of another build",
    );

    // Which unit holds which lot. Unit 1 takes four of lot A; unit 2 takes the last one of A and three of B.
    ok(install(&hub, &f.screw, "sn-001", "lot-a", "4"));
    refused(
        &install(&hub, &f.screw, "sn-001", "lot-b", "1"),
        "one unit takes 4",
    );
    refused(
        &install(&hub, &f.screw, "sn-002", "lot-a", "2"),
        "only 1 of lot lot-a is left",
    );
    refused(
        &install(&hub, &f.screw, "sn-002", "lot-z", "1"),
        "no delivery of lot lot-z",
    );
    refused(
        &install(&hub, &f.screw, "sn-002", "lot-a", "0.5"),
        "fraction of an item",
    );
    ok(install(&hub, &f.screw, "sn-002", "lot-a", "1"));
    ok(install(&hub, &f.screw, "sn-002", "lot-b", "3"));
    ok(install(&hub, &f.bracket, "sn-001", "batch-march", "1"));

    // The as-built view names the lot in each unit.
    let built = as_built(&hub);
    assert_eq!(built.metadata["serials"], json!(["sn-001", "sn-002"]));
    assert_eq!(
        built.metadata["units"],
        json!([
            { "serial": "sn-001", "lines": [
                { "line": 0, "item": f.bracket, "lots": [{ "lot": "batch-march", "quantity": "1" }] },
                { "line": 1, "item": f.screw, "lots": [{ "lot": "lot-a", "quantity": "4" }] }
            ]},
            { "serial": "sn-002", "lines": [
                { "line": 1, "item": f.screw, "lots": [{ "lot": "lot-a", "quantity": "1" }, { "lot": "lot-b", "quantity": "3" }] }
            ]}
        ])
    );

    // From a lot back to the build and every unit that holds it.
    let where_lot = |name: &str| {
        ok(units(
            &hub,
            "agent-1",
            UnitCommand::WhereLot { lot: lot(name) },
        ))
    };
    let a = where_lot("lot-a");
    assert_eq!(a.metadata["builds"], json!(["b1"]));
    assert_eq!(a.metadata["units"], json!(["sn-001", "sn-002"]));
    assert_eq!(a.metadata["uses"][0]["delivered"], "5");
    assert_eq!(a.metadata["uses"][0]["not_installed"], "0");
    assert_eq!(
        a.metadata["uses"][0]["deliveries"][0]["source"]["order_reference"],
        "PO-1"
    );
    assert_eq!(where_lot("lot-b").metadata["units"], json!(["sn-002"]));
    let unknown = where_lot("lot-z");
    assert_eq!(unknown.metadata["builds"], json!([]));
    assert_eq!(unknown.metadata["uses"], json!([]));

    ok(build(
        &hub,
        "mario",
        BuildCommand::Finish { build: id("b1") },
    ));
    refused(
        &install(&hub, &f.bracket, "sn-002", "batch-march", "1"),
        "is finished",
    );

    // All of it replays from the log.
    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = self::hub(dir.path());
    assert_eq!(reopened.state(&actor("mario").tenant).unwrap(), live);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn the_drafted_procedure_follows_the_order_a_person_confirmed_with_a_tool_per_step() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    let draft = || {
        ok(build(
            &hub,
            "agent-1",
            BuildCommand::DraftProcedure {
                revision: f.stand.clone(),
            },
        ))
    };
    let ids = |result: &ToolResult| -> Vec<String> {
        result.metadata["procedure"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let plan = |steps: Value| {
        units(
            &hub,
            "agent-1",
            UnitCommand::PlanAssembly {
                revision: f.stand.clone(),
                steps: serde_json::from_value(steps).unwrap(),
            },
        )
    };
    let step = |title: &str, tool: &str, items: Value| json!({ "title": title, "tool": tool, "items": items });
    let fit = step("Fit the bracket to the base", "by hand", json!([f.bracket]));
    let drive = step("Drive the four screws", "4 mm hex key", json!([f.screw]));

    // With no plan the draft has one step per line, in no stated order.
    let unordered = draft();
    assert_eq!(
        ids(&unordered),
        ["start-build", "line-001", "line-002", "assemble-and-finish"]
    );
    assert!(unordered.metadata.get("order").is_none());

    // A plan must fit every item, fit only items of the product, and name a tool for each step.
    refused(&plan(json!([fit.clone()])), "no step fits item");
    refused(
        &plan(json!([fit.clone(), step("Drive", " ", json!([f.screw]))])),
        "names no tool",
    );
    refused(
        &plan(json!([
            fit.clone(),
            drive.clone(),
            step("Glue", "glue gun", json!([{ "catalogue": "missing" }]))
        ])),
        "not an item of the product revision",
    );
    refused(&plan(json!([])), "give 1 to");
    let confirm = |who: &str, digest: &Digest| {
        units(
            &hub,
            who,
            UnitCommand::ConfirmAssembly {
                revision: f.stand.clone(),
                plan: digest.clone(),
            },
        )
    };
    refused(&confirm("mario", &f.stand), "none is recorded");

    // An agent may propose the order. It changes nothing until a named person confirms it.
    let reversed = digest(&ok(plan(json!([drive.clone(), fit.clone()]))), "plan");
    let proposed = ok(plan(json!([fit.clone(), drive.clone()])));
    let read = digest(&proposed, "plan");
    refused(
        &plan(json!([fit.clone(), drive.clone()])),
        "same as the plan already recorded",
    );
    assert_eq!(ids(&draft()), ids(&unordered));
    assert_eq!(draft().metadata["proposed_plan"]["plan"], read.as_str());
    refused(&confirm("agent-1", &read), "not a declared approver");
    // A person confirms the plan they read, not one that replaced it.
    refused(&confirm("mario", &reversed), "is not the plan recorded");
    ok(confirm("mario", &read));
    refused(&confirm("priya", &read), "already confirmed");

    let ordered = draft();
    assert_eq!(ordered.metadata["order"], "confirmed");
    assert_eq!(ordered.metadata["confirmed"]["by"], "mario");
    assert_eq!(
        ids(&ordered),
        ["start-build", "step-001", "step-002", "assemble-and-finish"]
    );
    let titles: Vec<&str> = ordered.metadata["procedure"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles[1], "Fit the bracket to the base (tool: by hand)");
    assert_eq!(titles[2], "Drive the four screws (tool: 4 mm hex key)");
    // The draft is a procedure the run ledger accepts.
    let content: harness_core::ledger::ProcedureContent =
        serde_json::from_value(ordered.metadata["procedure"].clone()).unwrap();
    ok(hub.execute(
        &actor("mario"),
        Command::Ledger(harness_core::LedgerCommand::RegisterProcedure { content }),
    ));

    // A changed order is a new proposal: the confirmation does not carry over.
    ok(plan(json!([drive, fit])));
    assert_eq!(ids(&draft()), ids(&unordered));
    let state = hub.state(&actor("mario").tenant).unwrap();
    assert!(state.products.builds.assembly[&f.stand].confirmed.is_none());
}

#[test]
fn a_substitution_is_refused_once_items_arrived_and_a_mistaken_one_is_withdrawn() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    catalogue(
        &hub,
        "m5x20",
        json!({ "name": "M5 x 20 screw", "class": "screw", "attributes": { "length": { "value": 20, "unit": "mm" } } }),
    );
    let longer = Item::Catalogue(CatalogueId::parse("m5x20").unwrap());
    for name in ["b1", "b2"] {
        ok(build(
            &hub,
            "mario",
            BuildCommand::Start {
                build: id(name),
                revision: f.stand.clone(),
                quantity: 1,
            },
        ));
    }
    let substitute = |name: &str, with: &Item| {
        build(
            &hub,
            "agent-1",
            BuildCommand::Substitute {
                build: id(name),
                line: on(&f.screw),
                with: with.clone(),
                reason: "Out of stock.".into(),
            },
        )
    };
    let differences = |name: &str| {
        ok(build(
            &hub,
            "agent-1",
            BuildCommand::AsBuilt { build: id(name) },
        ))
        .metadata["differences"]
            .as_array()
            .unwrap()
            .len()
    };

    // A mistaken substitution is withdrawn by naming the designed item again.
    refused(&substitute("b1", &f.screw), "nothing was substituted");
    ok(substitute("b1", &longer));
    assert_eq!(differences("b1"), 1);
    assert!(ok(substitute("b1", &f.screw)).summary.contains("Withdrew"));
    assert_eq!(differences("b1"), 0);

    // Once some items have arrived, the line's item is fixed.
    ok(receive(
        &hub,
        "mario",
        &f.screw,
        "2",
        "lot-a",
        stock("Bin 3"),
    ));
    refused(&substitute("b1", &longer), "already has deliveries");
    // A direct "received" may not cover a partial delivery.
    refused(
        &build(
            &hub,
            "mario",
            BuildCommand::SetStatus {
                build: id("b1"),
                line: on(&f.screw),
                status: Status::Received,
                source: Some(stock("Bin 3")),
            },
        ),
        "deliveries",
    );

    // A cancelled order drops its source; a backward move names none.
    let set = |status: Status, source: Option<Source>| {
        build(
            &hub,
            "agent-1",
            BuildCommand::SetStatus {
                build: id("b2"),
                line: on(&f.screw),
                status,
                source,
            },
        )
    };
    let offer = Source::Offer {
        offer: f.offer.clone(),
        order_reference: None,
    };
    ok(set(Status::Ordered, Some(offer.clone())));
    // Moving back clears the source, even one named with the move.
    ok(set(Status::ToGet, Some(offer)));
    let b2 = ok(build(
        &hub,
        "agent-1",
        BuildCommand::AsBuilt { build: id("b2") },
    ));
    assert_eq!(b2.metadata["lines"][1]["source"], Value::Null);

    // After a substitution, items of the substitute arrive and are installed.
    ok(substitute("b2", &longer));
    ok(units(
        &hub,
        "mario",
        UnitCommand::Receive {
            build: id("b2"),
            line: on(&f.screw),
            quantity: amount("4"),
            lot: lot("lot-b"),
            source: stock("Bin 4"),
            reason: None,
        },
    ));
    ok(units(
        &hub,
        "agent-1",
        UnitCommand::AssignSerials {
            build: id("b2"),
            serials: vec![serial("sn-201")],
        },
    ));
    ok(units(
        &hub,
        "agent-1",
        UnitCommand::Install {
            build: id("b2"),
            line: on(&f.screw),
            unit: serial("sn-201"),
            lot: lot("lot-b"),
            quantity: amount("4"),
        },
    ));
    let traced = ok(units(
        &hub,
        "agent-1",
        UnitCommand::WhereLot { lot: lot("lot-b") },
    ));
    assert_eq!(traced.metadata["uses"][0]["item"], json!(longer));

    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = self::hub(dir.path());
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn a_drafted_procedure_never_has_more_steps_than_the_run_ledger_takes() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    let step =
        |title: &str, items: Value| json!({ "title": title, "tool": "by hand", "items": items });
    let plan = |steps: Vec<Value>| {
        units(
            &hub,
            "agent-1",
            UnitCommand::PlanAssembly {
                revision: f.stand.clone(),
                steps: serde_json::from_value(json!(steps)).unwrap(),
            },
        )
    };
    let mut steps = vec![
        step("Fit the bracket", json!([f.bracket])),
        step("Drive the screws", json!([f.screw])),
    ];
    steps.extend((3..=63).map(|n| step(&format!("Check {n}"), json!([]))));
    // A start and a finish step are added, so 62 is the most a plan may hold.
    refused(&plan(steps.clone()), "give 1 to 62 steps");
    steps.pop();
    let planned = Digest::parse(ok(plan(steps)).metadata["plan"].as_str().unwrap()).unwrap();
    ok(units(
        &hub,
        "mario",
        UnitCommand::ConfirmAssembly {
            revision: f.stand.clone(),
            plan: planned,
        },
    ));
    let drafted = ok(build(
        &hub,
        "agent-1",
        BuildCommand::DraftProcedure {
            revision: f.stand.clone(),
        },
    ));
    let content: harness_core::ledger::ProcedureContent =
        serde_json::from_value(drafted.metadata["procedure"].clone()).unwrap();
    assert_eq!(content.steps.len(), 64);
    ok(hub.execute(
        &actor("mario"),
        Command::Ledger(harness_core::LedgerCommand::RegisterProcedure { content }),
    ));

    // With no confirmed order, a revision of 63 lines cannot be drafted one step per line.
    let mut lines = Vec::new();
    for n in 1..=63 {
        let item = format!("part-{n:03}");
        catalogue(
            &hub,
            &item,
            json!({ "name": item, "class": "hardware", "attributes": {} }),
        );
        lines.push(json!({ "designator": format!("F{n}"), "item": { "catalogue": item }, "quantity": { "value": 1, "unit": "each" }, "route": "buy" }));
    }
    let wide = Digest::parse(
        ok(product(
            &hub,
            "mario",
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("stand").unwrap(),
                parent: Some(f.stand.clone()),
                lines: serde_json::from_value(json!(lines)).unwrap(),
            },
        ))
        .metadata["product_revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    refused(
        &build(
            &hub,
            "agent-1",
            BuildCommand::DraftProcedure {
                revision: wide.clone(),
            },
        ),
        "build.plan_assembly",
    );

    // An agent proposes an order that groups the lines; a named person reads
    // the plan and its digest from the hub before confirming it.
    let items: Vec<Value> = (1..=63)
        .map(|n| json!({ "catalogue": format!("part-{n:03}") }))
        .collect();
    let proposed = ok(units(
        &hub,
        "agent-1",
        UnitCommand::PlanAssembly {
            revision: wide.clone(),
            steps: serde_json::from_value(json!([
                { "title": "Fit the first half", "tool": "by hand", "items": items[..32] },
                { "title": "Fit the rest", "tool": "by hand", "items": items[32..] }
            ]))
            .unwrap(),
        },
    ));
    let read = ok(build(
        &hub,
        "mario",
        BuildCommand::DraftProcedure {
            revision: wide.clone(),
        },
    ));
    let plan = &read.metadata["proposed_plan"];
    assert_eq!(plan["plan"], proposed.metadata["plan"], "{read:#?}");
    assert_eq!(plan["steps"].as_array().unwrap().len(), 2);
    assert_eq!(plan["proposed"]["by"], "agent-1");
    assert!(read.metadata.get("procedure").is_none());
    let digest = Digest::parse(plan["plan"].as_str().unwrap()).unwrap();
    ok(units(
        &hub,
        "mario",
        UnitCommand::ConfirmAssembly {
            revision: wide,
            plan: digest,
        },
    ));
}

#[test]
fn a_forged_assembly_confirmation_that_names_no_plan_fails_replay() {
    use harness_core::build::BuildEvent;

    use harness_core::lots::UnitEvent;
    use harness_core::product::ProductEvent;

    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    let step =
        |title: &str, items: Value| json!({ "title": title, "tool": "by hand", "items": items });
    ok(units(
        &hub,
        "agent-1",
        UnitCommand::PlanAssembly {
            revision: f.stand.clone(),
            steps: serde_json::from_value(json!([step("Fit", json!([f.bracket, f.screw]))]))
                .unwrap(),
        },
    ));
    let error = forge(
        dir.path(),
        "mario",
        ProductEvent::Build {
            record: BuildEvent::Units {
                record: UnitEvent::AssemblyConfirmed {
                    revision: f.stand.clone(),
                    plan: None,
                },
            },
        },
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("names no plan"), "{error}");
}

#[test]
fn a_substitute_file_is_read_intact_before_the_substitution_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    ok(build(
        &hub,
        "mario",
        BuildCommand::Start {
            build: id("b1"),
            revision: f.stand.clone(),
            quantity: 1,
        },
    ));
    let drawing = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: b"screw drawing".to_vec(),
            media_type: "application/pdf".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let text = drawing.as_str();
    std::fs::write(
        dir.path()
            .join("lightspeed")
            .join("artifacts")
            .join(&text[..2])
            .join(text),
        b"changed on disk",
    )
    .unwrap();
    let before = hub.state(&actor("mario").tenant).unwrap();
    let result = build(
        &hub,
        "agent-1",
        BuildCommand::Substitute {
            build: id("b1"),
            line: on(&f.screw),
            with: Item::External(drawing),
            reason: "A drawn screw.".into(),
        },
    );
    assert!(!result.ok, "{result:#?}");
    assert!(result.summary.contains("damaged"), "{}", result.summary);
    assert_eq!(hub.state(&actor("mario").tenant).unwrap(), before);
}

/// A build of two stands with their serial numbers, and eight screws from
/// two lots.
fn two_stands(hub: &Hub) -> Fixture {
    let f = fixture(hub);
    ok(build(
        hub,
        "mario",
        BuildCommand::Start {
            build: id("b1"),
            revision: f.stand.clone(),
            quantity: 2,
        },
    ));
    ok(units(
        hub,
        "mario",
        UnitCommand::AssignSerials {
            build: id("b1"),
            serials: vec![serial("s1"), serial("s2")],
        },
    ));
    for from in ["lot-a", "lot-b"] {
        ok(receive(hub, "mario", &f.screw, "4", from, stock("Shelf")));
    }
    f
}

/// Corrects install `install` of the screws' line.
fn correct_install(
    hub: &Hub,
    who: &str,
    f: &Fixture,
    install: usize,
    taken_out: bool,
    now: Option<(&str, &str)>,
) -> ToolResult {
    units(
        hub,
        who,
        UnitCommand::CorrectInstall {
            build: id("b1"),
            line: on(&f.screw),
            install,
            reason: "Checked against the box.".into(),
            taken_out,
            unit: None,
            lot: now.map(|(from, _)| lot(from)),
            quantity: now.map(|(_, quantity)| amount(quantity)),
        },
    )
}

/// The units the hub says hold a lot.
fn holding(hub: &Hub, from: &str) -> Value {
    ok(units(
        hub,
        "mario",
        UnitCommand::WhereLot { lot: lot(from) },
    ))
    .metadata["units"]
        .clone()
}

#[test]
fn an_install_recorded_wrong_is_corrected_so_a_recall_finds_the_right_unit() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = two_stands(&hub);
    // s1 took lot-b, and lot-a was typed.
    ok(install(&hub, &f.screw, "s1", "lot-a", "4"));
    refused(
        &install(&hub, &f.screw, "s1", "lot-b", "4"),
        "build.correct_install",
    );
    refused(
        &correct_install(&hub, "agent-1", &f, 0, false, Some(("lot-b", "4"))),
        "cannot correct an install",
    );
    refused(
        &correct_install(&hub, "mario", &f, 0, false, Some(("lot-a", "4"))),
        "already recorded",
    );
    refused(
        &correct_install(&hub, "mario", &f, 0, false, Some(("lot-b", "5"))),
        "only 4 of lot lot-b",
    );
    refused(
        &correct_install(&hub, "mario", &f, 3, false, None),
        "has no install 3",
    );
    ok(correct_install(
        &hub,
        "mario",
        &f,
        0,
        false,
        Some(("lot-b", "4")),
    ));
    assert_eq!(holding(&hub, "lot-a"), json!([]));
    assert_eq!(holding(&hub, "lot-b"), json!(["s1"]));
    // The first record is kept, with who corrected it and why.
    let line = as_built(&hub).metadata["lines"][1].clone();
    assert_eq!(line["installed"][0]["lot"], "lot-a");
    assert_eq!(line["installed"][0]["corrected"]["replaced_by"], 1);
    assert_eq!(line["installed"][0]["corrected"]["signed"]["by"], "mario");
    let traced = ok(units(
        &hub,
        "mario",
        UnitCommand::WhereLot { lot: lot("lot-a") },
    ));
    assert!(
        traced.findings[0].contains("s1 of build b1 was recorded by mistake as holding 4"),
        "{traced:#?}"
    );
    assert_eq!(
        traced.metadata["uses"][0]["no_longer_in"][0]["serial"],
        "s1"
    );
    // The screws that were never in s1 are free for s2, and the same record
    // is not corrected twice.
    ok(install(&hub, &f.screw, "s2", "lot-a", "4"));
    refused(
        &correct_install(&hub, "mario", &f, 0, false, None),
        "install 1 took its place",
    );
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_replaced_part_is_recorded_with_its_new_lot_even_after_the_build_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = two_stands(&hub);
    ok(install(&hub, &f.screw, "s1", "lot-a", "4"));
    ok(install(&hub, &f.screw, "s2", "lot-b", "4"));
    ok(receive(
        &hub,
        "mario",
        &f.bracket,
        "2",
        "lot-m",
        stock("Shelf"),
    ));
    for unit in ["s1", "s2"] {
        ok(install(&hub, &f.bracket, unit, "lot-m", "1"));
    }
    ok(build(
        &hub,
        "mario",
        BuildCommand::Finish { build: id("b1") },
    ));
    // A box of new screws arrives for a unit that came back.
    refused(
        &receive(&hub, "mario", &f.screw, "4", "lot-c", stock("Shelf")),
        "is finished",
    );
    let deliver = |who: &str| {
        units(
            &hub,
            who,
            UnitCommand::Receive {
                build: id("b1"),
                line: on(&f.screw),
                quantity: amount("4"),
                lot: lot("lot-c"),
                source: stock("Shelf"),
                reason: Some("s1 came back with a stripped thread.".into()),
            },
        )
    };
    refused(&deliver("agent-1"), "cannot record that items arrived");
    ok(deliver("mario"));
    ok(correct_install(
        &hub,
        "mario",
        &f,
        0,
        true,
        Some(("lot-c", "4")),
    ));
    assert_eq!(holding(&hub, "lot-a"), json!([]));
    assert_eq!(holding(&hub, "lot-c"), json!(["s1"]));
    let taken = ok(units(
        &hub,
        "mario",
        UnitCommand::WhereLot { lot: lot("lot-a") },
    ));
    assert!(
        taken.findings[0].contains("held, until it was taken out, 4"),
        "{taken:#?}"
    );
    // Taken out is not back on the shelf.
    assert_eq!(taken.metadata["uses"][0]["not_installed"], "0");
    let built = as_built(&hub);
    assert_eq!(built.metadata["lines"][1]["status"], "received");
    assert!(built.metadata["finished"].is_object());
}

#[test]
fn a_delivery_recorded_wrong_is_corrected_and_the_line_waits_for_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = two_stands(&hub);
    ok(install(&hub, &f.screw, "s1", "lot-b", "4"));
    let correct = |delivery: usize, quantity: Option<&str>, to: Option<&str>| {
        units(
            &hub,
            "mario",
            UnitCommand::CorrectDelivery {
                build: id("b1"),
                line: on(&f.screw),
                delivery,
                reason: "Counted again.".into(),
                quantity: quantity.map(amount),
                lot: to.map(lot),
                source: None,
            },
        )
    };
    // Screws a unit holds cannot have come from nowhere.
    refused(
        &correct(1, None, Some("lot-x")),
        "unit(s) s1 hold 4 of lot lot-b",
    );
    // Only 3 came from lot-a, so the line is short by one again.
    let short = ok(correct(0, Some("3"), None));
    assert_eq!(short.metadata["in_hand"], false);
    assert!(
        short.findings[0].contains("no longer in hand"),
        "{short:#?}"
    );
    let line = as_built(&hub).metadata["lines"][1].clone();
    assert_eq!(
        (&line["status"], &line["received"]),
        (&json!("to_get"), &json!("7"))
    );
    refused(
        &build(&hub, "mario", BuildCommand::Finish { build: id("b1") }),
        "not yet received",
    );
    ok(receive(
        &hub,
        "mario",
        &f.screw,
        "1",
        "lot-c",
        stock("Shelf"),
    ));
    assert_eq!(as_built(&hub).metadata["lines"][1]["status"], "received");
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_lot_is_named_by_the_item_it_was_after_the_line_uses_another() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = two_stands(&hub);
    catalogue(
        &hub,
        "m5x20",
        json!({ "name": "M5 x 20 screw", "class": "screw", "attributes": {} }),
    );
    ok(install(&hub, &f.screw, "s1", "lot-a", "4"));
    ok(correct_install(&hub, "mario", &f, 0, true, None));
    for delivery in [0, 1] {
        ok(units(
            &hub,
            "mario",
            UnitCommand::CorrectDelivery {
                build: id("b1"),
                line: on(&f.screw),
                delivery,
                reason: "Too short, sent back.".into(),
                quantity: None,
                lot: None,
                source: None,
            },
        ));
    }
    let longer = Item::Catalogue(CatalogueId::parse("m5x20").unwrap());
    ok(build(
        &hub,
        "mario",
        BuildCommand::Substitute {
            build: id("b1"),
            line: on(&f.screw),
            with: longer.clone(),
            reason: "The stack is thicker.".into(),
        },
    ));
    // The other screws come under the same lot number.
    ok(receive(
        &hub,
        "mario",
        &f.screw,
        "8",
        "lot-a",
        stock("Shelf"),
    ));
    let found = ok(units(
        &hub,
        "mario",
        UnitCommand::WhereLot { lot: lot("lot-a") },
    ))
    .metadata;
    let names: Vec<&Value> = found["uses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| &entry["name"])
        .collect();
    assert_eq!(names, ["M5 x 16 screw", "M5 x 20 screw"], "{found:#?}");
    let (old, new) = (&found["uses"][0], &found["uses"][1]);
    assert_eq!(old["no_longer_in"][0]["serial"], "s1");
    assert_eq!(
        (&old["delivered"], &new["delivered"]),
        (&json!("0"), &json!("8"))
    );
    assert_eq!(new["no_longer_in"], json!([]));
    // None of the new lot was used up by what was taken out of the old.
    assert_eq!(new["not_installed"], "8");
    ok(install(&hub, &f.screw, "s1", "lot-a", "4"));
    ok(install(&hub, &f.screw, "s2", "lot-a", "4"));
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_finished_build_whose_deliveries_were_withdrawn_says_that_it_is_short() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = two_stands(&hub);
    ok(receive(
        &hub,
        "mario",
        &f.bracket,
        "2",
        "lot-m",
        stock("Shelf"),
    ));
    ok(build(
        &hub,
        "mario",
        BuildCommand::Finish { build: id("b1") },
    ));
    let whole = as_built(&hub);
    assert_eq!(whole.metadata["all_lines_in_hand"], true);
    assert!(whole.summary.contains("2 of 2 line(s) in hand"));

    ok(units(
        &hub,
        "mario",
        UnitCommand::CorrectDelivery {
            build: id("b1"),
            line: on(&f.bracket),
            delivery: 0,
            reason: "It never came.".into(),
            quantity: None,
            lot: None,
            source: None,
        },
    ));
    let short = as_built(&hub);
    assert_eq!(short.metadata["all_lines_in_hand"], false);
    assert_eq!(short.metadata["open"][0]["line"], 0);
    assert!(short.summary.contains("1 of 2 line(s) in hand"));
    assert!(
        short.findings[0].contains("short of what it needs: line 0 has 0 of 2"),
        "{short:#?}"
    );
    assert!(short.next_actions[0].contains("build.receive and a reason"));

    // As it says, a late delivery puts it right.
    ok(units(
        &hub,
        "mario",
        UnitCommand::Receive {
            build: id("b1"),
            line: on(&f.bracket),
            quantity: amount("2"),
            lot: lot("lot-n"),
            source: stock("Shelf"),
            reason: Some("Came after all.".into()),
        },
    ));
    assert_eq!(as_built(&hub).metadata["all_lines_in_hand"], true);
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_forged_lot_correction_by_an_agent_fails_replay() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = two_stands(&hub);
    ok(install(&hub, &f.screw, "s1", "lot-a", "4"));
    let forged = ProductEvent::Build {
        record: BuildEvent::Units {
            record: UnitEvent::InstallCorrected {
                build: id("b1"),
                line: 1,
                install: 0,
                reason: "Hide the recall.".into(),
                taken_out: false,
                with: None,
            },
        },
    };
    let error = forge(dir.path(), "agent-1", forged)
        .unwrap_err()
        .to_string();
    assert!(error.contains("correct an install"), "{error}");
}

/// A delivery names what arrived. A line whose item was substituted while its
/// person signed, or an entry moved behind the substitution, does not hold.
#[test]
fn a_delivery_of_another_item_than_the_line_uses_fails_replay() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    two_stands(&hub);
    let delivery = |item: &str| ProductEvent::Build {
        record: BuildEvent::Units {
            record: UnitEvent::Received {
                build: id("b1"),
                line: 1,
                quantity: amount("1"),
                lot: lot("lot-z"),
                source: stock("shelf"),
                reason: Some("One more.".into()),
                item: Some(serde_json::from_value(json!({ "catalogue": item })).unwrap()),
            },
        },
    };
    let error = forge(dir.path(), "mario", delivery("zinc-screw"))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("not the item that was recorded as arriving"),
        "{error}"
    );
}

#[test]
fn finishing_a_build_says_which_units_no_lot_is_traced_to() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = two_stands(&hub);
    ok(receive(
        &hub,
        "mario",
        &f.bracket,
        "2",
        "lot-m",
        stock("Shelf"),
    ));
    ok(install(&hub, &f.screw, "s1", "lot-a", "4"));
    ok(install(&hub, &f.bracket, "s1", "lot-m", "1"));
    ok(install(&hub, &f.bracket, "s2", "lot-m", "1"));
    // Said while it can still be put right, and again when it no longer can.
    let missing = "line 1 (M5 x 16 screw) of unit(s) s2";
    let next = as_built(&hub).next_actions.join(" ");
    assert!(next.contains(missing), "{next}");
    let done = ok(build(
        &hub,
        "mario",
        BuildCommand::Finish { build: id("b1") },
    ));
    assert!(done.findings[0].contains(missing), "{done:#?}");
    assert!(!done.findings[0].contains("line 0"), "{done:#?}");

    // With no serial numbers nothing is traced at all.
    ok(build(
        &hub,
        "mario",
        BuildCommand::Start {
            build: id("b2"),
            revision: f.stand.clone(),
            quantity: 1,
        },
    ));
    for (item, count) in [(&f.screw, "4"), (&f.bracket, "1")] {
        ok(units(
            &hub,
            "mario",
            UnitCommand::Receive {
                build: id("b2"),
                line: on(item),
                quantity: amount(count),
                lot: lot("lot-z"),
                source: stock("Shelf"),
                reason: None,
            },
        ));
    }
    let done = ok(build(
        &hub,
        "mario",
        BuildCommand::Finish { build: id("b2") },
    ));
    assert!(
        done.findings[0].contains("None of the 1 unit(s) has a serial number"),
        "{done:#?}"
    );
}
