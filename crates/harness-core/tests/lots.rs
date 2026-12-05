//! Product development step 3b proof: a two-unit build receives one line in
//! two deliveries from two lots; the as-built view names the lot in each
//! unit; a lookup from a lot finds the units and the build; a line is in hand
//! only when what has arrived reaches what it needs; and the drafted
//! procedure follows the order a person confirmed, each step with its tool.
//! See docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use harness_core::build::{BuildCommand, Source, Status};
use harness_core::lots::UnitCommand;
use harness_core::product::{Decimal, Item, ProductCommand};
use harness_core::sourcing::SourcingCommand;
use harness_core::{
    ActorId, CatalogueId, Command, Digest, Hub, LotId, PartId, ProductId, SerialId, ToolResult,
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
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario", "priya"] })).unwrap(),
        }),
    ));
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse("m5x16").unwrap(),
            content: serde_json::from_value(json!({ "name": "M5 x 16 screw", "class": "screw", "attributes": { "length": { "value": 16, "unit": "mm" } } })).unwrap(),
        }),
    ));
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
    ok(product(
        &hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse("m5x20").unwrap(),
            content: serde_json::from_value(json!({ "name": "M5 x 20 screw", "class": "screw", "attributes": { "length": { "value": 20, "unit": "mm" } } })).unwrap(),
        }),
    ));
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
        ok(product(
            &hub,
            "mario",
            ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
                item: CatalogueId::parse(&item).unwrap(),
                content: serde_json::from_value(
                    json!({ "name": item, "class": "hardware", "attributes": {} }),
                )
                .unwrap(),
            }),
        ));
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
    use harness_core::event::{EventKind, FsEventLog};
    use harness_core::lots::UnitEvent;
    use harness_core::product::ProductEvent;
    use harness_core::state::TenantState;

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
    let tenant = actor("mario").tenant;
    let log = FsEventLog::new(dir.path());
    let mut events = log.read(&tenant).unwrap();
    let mut forged = log
        .append_all(
            &tenant,
            &ActorId::parse("mario").unwrap(),
            1_796_000_000_000,
            None,
            vec![EventKind::Product {
                record: ProductEvent::Build {
                    record: BuildEvent::Units {
                        record: UnitEvent::AssemblyConfirmed {
                            revision: f.stand.clone(),
                            plan: None,
                        },
                    },
                },
            }],
        )
        .unwrap();
    events.append(&mut forged);
    let error = TenantState::replay(&events).unwrap_err().to_string();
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
