//! Product development step 3 proof: one unit is built on paper. Every line
//! has a recorded source, a substitution shows as a difference from the
//! design, and the hub computes that difference. See
//! docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use harness_core::build::{BuildCommand, BuildEvent, PlannedLine, Source, Status};
use harness_core::ledger::{ProcedureContent, RunEnvironmentInput};
use harness_core::product::{Decimal, Item, ProductCommand, ProductEvent};
use harness_core::sourcing::{CatalogueItem, SourcingCommand, SourcingEvent};
use harness_core::{
    ActorId, CatalogueId, Command, Context, Digest, Hub, LedgerCommand, PartId, ProductId, RunId,
    RunLink, StepId, TenantId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::*;

fn product(hub: &Hub, ctx: &Context, command: ProductCommand) -> ToolResult {
    hub.execute(ctx, Command::Product(command))
}

fn build(hub: &Hub, ctx: &Context, command: BuildCommand) -> ToolResult {
    product(hub, ctx, ProductCommand::Build(command))
}

fn sourcing(hub: &Hub, ctx: &Context, command: SourcingCommand) -> ToolResult {
    product(hub, ctx, ProductCommand::Sourcing(command))
}

fn screw(id: &str) -> Item {
    Item::Catalogue(CatalogueId::parse(id).unwrap())
}

fn status(
    hub: &Hub,
    who: &str,
    build_id: &str,
    item: &Item,
    status: Status,
    source: Option<Source>,
) -> ToolResult {
    build(
        hub,
        &actor(who),
        BuildCommand::SetStatus {
            build: id(build_id),
            line: on(item),
            status,
            source,
        },
    )
}

struct Fixture {
    bracket: Item,
    pair: Digest,
    screw_offer: Digest,
    long_offer: Digest,
}

/// A stand is one made bracket and four bought screws. A pair is two stands.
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
    let mut offers = Vec::new();
    for (item, name, length) in [
        ("m5x16", "M5 x 16 screw", 16),
        ("m5x20", "M5 x 20 screw", 20),
    ] {
        catalogue(
            hub,
            item,
            json!({
                "name": name, "class": "screw", "attributes": { "length": { "value": length, "unit": "mm" } }
            }),
        );
        let recorded = ok(sourcing(
            hub,
            &actor("agent-1"),
            SourcingCommand::RecordOffer {
                spec: serde_json::from_value(json!({
                    "item": { "catalogue": item }, "supplier": "fastener-co", "url": format!("https://example.com/{item}"),
                    "price": { "minor_units": 1150, "currency": "NZD", "gst": "included" },
                    "pack": { "value": 50, "unit": "each" },
                    "attributes": { "length": { "value": length, "unit": "mm" } }
                }))
                .unwrap(),
                capture: format!("<html>{name}</html>").into_bytes(),
                capture_media_type: "text/html".into(),
            },
        ));
        offers.push(Digest::parse(recorded.metadata["offer"].as_str().unwrap()).unwrap());
    }
    let revise = |name: &str, lines: Value| {
        ok(product(
            hub,
            &me,
            ProductCommand::Create {
                product: ProductId::parse(name).unwrap(),
                name: name.into(),
            },
        ));
        Digest::parse(
            ok(product(
                hub,
                &me,
                ProductCommand::Revise {
                    change: None,
                    product: ProductId::parse(name).unwrap(),
                    parent: None,
                    lines: serde_json::from_value(lines).unwrap(),
                },
            ))
            .metadata["product_revision"]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    };
    let stand = revise(
        "stand",
        json!([
            { "designator": "A1", "item": { "part_revision": bracket }, "quantity": { "value": 1, "unit": "each" }, "route": "make" },
            { "designator": "F1", "item": { "catalogue": "m5x16" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }
        ]),
    );
    let pair = revise(
        "pair",
        json!([{ "designator": "S1", "item": { "product_revision": stand }, "quantity": { "value": 2, "unit": "each" }, "route": "make" }]),
    );
    Fixture {
        bracket: Item::PartRevision(bracket),
        pair,
        screw_offer: offers[0].clone(),
        long_offer: offers[1].clone(),
    }
}

#[test]
fn one_unit_is_built_on_paper_with_a_source_for_every_line_and_a_computed_difference() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    let mario = actor("mario");

    // The hub drafts the procedure; a person registers it and starts a run.
    let draft = ok(build(
        &hub,
        &mario,
        BuildCommand::DraftProcedure {
            revision: f.pair.clone(),
        },
    ));
    let content: ProcedureContent =
        serde_json::from_value(draft.metadata["procedure"].clone()).unwrap();
    let steps: Vec<&str> = content.steps.iter().map(|step| step.id.as_str()).collect();
    assert_eq!(
        steps,
        ["start-build", "line-001", "line-002", "assemble-and-finish"]
    );
    assert_eq!(
        content.steps[2].title,
        "Get 8 each of M5 x 16 screw per unit"
    );
    let procedure = content.id().unwrap();
    let run = RunId::parse("pair-unit-1").unwrap();
    let ledger = |who: &Context, command| ok(hub.execute(who, Command::Ledger(command)));
    ledger(&mario, LedgerCommand::RegisterProcedure { content });
    ledger(
        &mario,
        LedgerCommand::StartRun {
            run: run.clone(),
            procedure,
            environment: RunEnvironmentInput::default(),
            resumes: None,
        },
    );
    let attempt = |step: &str| {
        let step = StepId::parse(step).unwrap();
        ledger(
            &mario,
            LedgerCommand::StartAttempt {
                run: run.clone(),
                step: step.clone(),
            },
        );
        RunLink {
            run: run.clone(),
            step,
            attempt: 1,
        }
    };
    let linked = |who: &str, link: &RunLink| Context {
        run: Some(link.clone()),
        ..actor(who)
    };

    // Three pairs: six stands, so six brackets and twenty-four screws.
    let start = attempt("start-build");
    ok(build(
        &hub,
        &linked("mario", &start),
        BuildCommand::Start {
            build: id("b1"),
            revision: f.pair.clone(),
            quantity: 3,
        },
    ));
    let state = hub.state(&mario.tenant).unwrap();
    let record = &state.products.builds.builds[&id("b1")];
    assert_eq!(record.run, Some(run.clone()));
    let needs: Vec<(String, Status)> = record
        .lines
        .iter()
        .map(|line| (line.planned.need.to_string(), line.status))
        .collect();
    assert_eq!(
        needs,
        [
            ("6".to_owned(), Status::ToMake),
            ("24".to_owned(), Status::ToGet)
        ]
    );

    // The screws: an agent may record the order, but only a named person says they arrived.
    let m5 = screw("m5x16");
    let bought = |reference: &str, offer: &Digest| {
        Some(Source::Offer {
            offer: offer.clone(),
            order_reference: Some(reference.to_owned()),
        })
    };
    let screws = attempt("line-002");
    ok(build(
        &hub,
        &linked("agent-1", &screws),
        BuildCommand::SetStatus {
            build: id("b1"),
            line: on(&m5),
            status: Status::Ordered,
            source: bought("PO-1001", &f.screw_offer),
        },
    ));
    refused(
        &status(&hub, "agent-1", "b1", &m5, Status::Received, None),
        "not a declared approver",
    );
    // The supplier sent longer screws. That is a substitution, with a reason.
    refused(
        &status(
            &hub,
            "mario",
            "b1",
            &m5,
            Status::Received,
            bought("PO-1001", &f.long_offer),
        ),
        "different item",
    );
    ok(build(
        &hub,
        &linked("agent-1", &screws),
        BuildCommand::Substitute {
            build: id("b1"),
            line: on(&m5),
            with: screw("m5x20"),
            reason: "Supplier was out of 16 mm; 20 mm clears the blind hole.".into(),
        },
    ));
    // The source named for the designed item no longer stands, so one must be given again.
    refused(
        &status(&hub, "mario", "b1", &m5, Status::Received, None),
        "where its items came from",
    );
    refused(
        &status(
            &hub,
            "mario",
            "b1",
            &m5,
            Status::Received,
            bought("PO-1001", &f.screw_offer),
        ),
        "different item",
    );
    ok(build(
        &hub,
        &linked("mario", &screws),
        BuildCommand::SetStatus {
            build: id("b1"),
            line: on(&m5),
            status: Status::Received,
            source: bought("PO-1002", &f.long_offer),
        },
    ));

    // The brackets: made in this run.
    refused(
        &build(&hub, &mario, BuildCommand::Finish { build: id("b1") }),
        "not yet received or made",
    );
    ok(status(
        &hub,
        "agent-1",
        "b1",
        &f.bracket,
        Status::InWork,
        None,
    ));
    refused(
        &status(&hub, "mario", "b1", &f.bracket, Status::Made, None),
        "where its items came from",
    );
    ok(status(
        &hub,
        "mario",
        "b1",
        &f.bracket,
        Status::Made,
        Some(Source::Run { run: run.clone() }),
    ));

    // What went in, and how it differs from the design: computed, not typed in.
    let built = ok(build(
        &hub,
        &actor("agent-1"),
        BuildCommand::AsBuilt { build: id("b1") },
    ));
    assert_eq!(built.metadata["all_lines_in_hand"], true);
    assert_eq!(built.metadata["open"], json!([]));
    for line in built.metadata["lines"].as_array().unwrap() {
        assert!(
            !line["source"].is_null(),
            "every line has a recorded source: {line:#}"
        );
    }
    assert_eq!(
        built.metadata["lines"][0]["source"],
        json!({ "from": "run", "run": "pair-unit-1" })
    );
    assert_eq!(
        built.metadata["lines"][1]["source"],
        json!({ "from": "offer", "offer": f.long_offer, "order_reference": "PO-1002" })
    );
    let differences = built.metadata["differences"].as_array().unwrap();
    assert_eq!(differences.len(), 1);
    assert_eq!(differences[0]["designed"]["name"], "M5 x 16 screw");
    assert_eq!(differences[0]["used"]["name"], "M5 x 20 screw");
    assert_eq!(differences[0]["by"], "agent-1");
    assert_eq!(built.metadata["lines"][0]["as_designed"], true);
    assert_eq!(built.metadata["lines"][1]["as_designed"], false);
    assert_eq!(built.findings.len(), 1);
    // The checklist is also a history: who moved each line, and when.
    let history: Vec<(&str, &str)> = built.metadata["lines"][1]["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            (
                change["status"].as_str().unwrap(),
                change["by"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(history, [("ordered", "agent-1"), ("received", "mario")]);

    // Finishing takes a named person, and a finished build takes no more changes.
    refused(
        &build(
            &hub,
            &actor("agent-1"),
            BuildCommand::Finish { build: id("b1") },
        ),
        "not a declared approver",
    );
    let finish = attempt("assemble-and-finish");
    ok(build(
        &hub,
        &linked("priya", &finish),
        BuildCommand::Finish { build: id("b1") },
    ));
    refused(
        &build(&hub, &mario, BuildCommand::Finish { build: id("b1") }),
        "already finished",
    );
    refused(
        &build(
            &hub,
            &mario,
            BuildCommand::Substitute {
                build: id("b1"),
                line: on(&f.bracket),
                with: screw("m5x20"),
                reason: "late".into(),
            },
        ),
        "is finished",
    );

    // The run saw the build commands as they happened.
    let live = hub.state(&mario.tenant).unwrap();
    let attempts = &live.ledger.runs[&run].attempts;
    assert_eq!(
        attempts[&StepId::parse("start-build").unwrap()][0]
            .linked_events
            .len(),
        1
    );
    assert_eq!(
        attempts[&StepId::parse("line-002").unwrap()][0]
            .linked_events
            .len(),
        3
    );
    assert_eq!(
        attempts[&StepId::parse("assemble-and-finish").unwrap()][0]
            .linked_events
            .len(),
        1
    );
    assert_eq!(
        live.products.builds.builds[&id("b1")]
            .finished
            .as_ref()
            .unwrap()
            .by,
        ActorId::parse("priya").unwrap()
    );

    // All of it replays from the log.
    let reopened = self::hub(dir.path());
    assert_eq!(reopened.state(&mario.tenant).unwrap(), live);
    assert_eq!(reopened.verify(&mario.tenant).unwrap(), live);
}

#[test]
fn a_bad_build_command_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let f = fixture(&hub);
    let mario = actor("mario");
    let start = |name: &str, quantity| {
        build(
            &hub,
            &mario,
            BuildCommand::Start {
                build: id(name),
                revision: f.pair.clone(),
                quantity,
            },
        )
    };
    ok(start("b1", 1));
    let m5 = screw("m5x16");
    ok(status(
        &hub,
        "mario",
        "b1",
        &f.bracket,
        Status::Made,
        Some(Source::Stock {
            note: "Two spares from the March batch.".into(),
        }),
    ));
    let before = hub.state(&mario.tenant).unwrap();

    let stock = |note: &str| Some(Source::Stock { note: note.into() });
    let substitute = |item: &Item, with: Item, reason: &str| {
        build(
            &hub,
            &mario,
            BuildCommand::Substitute {
                build: id("b1"),
                line: on(item),
                with,
                reason: reason.into(),
            },
        )
    };
    let cases = [
        (start("b1", 1), "already exists"),
        (start("b2", 0), "zero"),
        (
            build(
                &hub,
                &mario,
                BuildCommand::Start {
                    build: id("b2"),
                    revision: Digest::of(b"missing"),
                    quantity: 1,
                },
            ),
            "not found",
        ),
        (
            status(&hub, "mario", "missing", &m5, Status::Ordered, None),
            "not found",
        ),
        (
            status(&hub, "mario", "b1", &screw("m5x20"), Status::Ordered, None),
            "no line for that item",
        ),
        // A bought line is received, not made; a made line is not ordered; nothing goes backwards from done.
        (
            status(&hub, "mario", "b1", &m5, Status::Made, stock("x")),
            "cannot become made",
        ),
        (
            status(&hub, "mario", "b1", &f.bracket, Status::ToMake, None),
            "cannot become to_make",
        ),
        (
            status(&hub, "mario", "b1", &m5, Status::Received, stock("  ")),
            "empty",
        ),
        (
            status(
                &hub,
                "mario",
                "b1",
                &m5,
                Status::Received,
                Some(Source::Offer {
                    offer: Digest::of(b"missing"),
                    order_reference: None,
                }),
            ),
            "not found",
        ),
        (
            status(
                &hub,
                "mario",
                "b1",
                &m5,
                Status::Received,
                Some(Source::Run {
                    run: RunId::parse("no-such-run").unwrap(),
                }),
            ),
            "not found",
        ),
        (
            substitute(&m5, m5.clone(), "same"),
            "nothing was substituted",
        ),
        (substitute(&m5, screw("missing"), "x"), "not found"),
        (
            substitute(&m5, Item::ProductRevision(f.pair.clone()), "x"),
            "sub-assembly",
        ),
        (substitute(&m5, screw("m5x20"), " "), "empty"),
        (
            substitute(&f.bracket, screw("m5x20"), "too late"),
            "already made",
        ),
        (
            build(
                &hub,
                &mario,
                BuildCommand::AsBuilt {
                    build: id("missing"),
                },
            ),
            "not found",
        ),
        (
            build(
                &hub,
                &mario,
                BuildCommand::DraftProcedure {
                    revision: Digest::of(b"missing"),
                },
            ),
            "not found",
        ),
    ];
    for (result, needle) in &cases {
        refused(result, needle);
    }
    assert_eq!(hub.state(&mario.tenant).unwrap(), before);

    // An open build says what is still missing.
    let open = ok(build(
        &hub,
        &mario,
        BuildCommand::AsBuilt { build: id("b1") },
    ));
    assert_eq!(open.metadata["all_lines_in_hand"], false);
    assert_eq!(open.metadata["open"][0]["name"], "M5 x 16 screw");
    assert_eq!(open.metadata["open"][0]["status"], "to_get");

    // An order can be cancelled: ordered goes back to to_get.
    ok(status(&hub, "agent-1", "b1", &m5, Status::Ordered, None));
    ok(status(&hub, "agent-1", "b1", &m5, Status::ToGet, None));

    // Another tenant has no such build.
    let other = Context {
        tenant: TenantId::parse("other").unwrap(),
        ..actor("mario")
    };
    refused(
        &build(&hub, &other, BuildCommand::AsBuilt { build: id("b1") }),
        "not found",
    );
}

#[test]
fn a_forged_build_start_whose_lines_are_not_the_products_fails_replay() {
    // One screw fewer, a line left out, no lines, and a digest of others.
    type Change = fn(&mut Vec<PlannedLine>) -> Option<Digest>;
    let cases: [Change; 4] = [
        |lines| {
            lines[1].need = Decimal::parse("1").unwrap();
            None
        },
        |lines| {
            lines.remove(0);
            None
        },
        |lines| {
            lines.clear();
            None
        },
        |lines| {
            lines.clear();
            Some(Digest::of(b"other lines"))
        },
    ];
    for change in cases {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let f = fixture(&hub);
        ok(build(
            &hub,
            &actor("mario"),
            BuildCommand::Start {
                build: id("honest"),
                revision: f.pair.clone(),
                quantity: 2,
            },
        ));
        let state = hub.state(&actor("mario").tenant).unwrap();
        let mut lines: Vec<PlannedLine> = state.products.builds.builds[&id("honest")]
            .lines
            .iter()
            .map(|line| line.planned.clone())
            .collect();
        let lines_digest = change(&mut lines);
        let error = forge(
            dir.path(),
            "mario",
            ProductEvent::Build {
                record: BuildEvent::Started {
                    build: id("forged"),
                    product_revision: f.pair,
                    quantity: 2,
                    run: None,
                    lines,
                    lines_digest,
                },
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("are not the product revision's flattened lines"),
            "{error}"
        );
    }
}

#[test]
fn a_build_of_more_lines_than_one_entry_lists_is_started_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let mario = actor("mario");
    ok(declare_policy(&hub, "mario", &["mario"]));
    // Two sub-assemblies of 900 different screws: more than one entry holds.
    let name = |sub: usize, at: usize| {
        CatalogueId::parse(&format!("iso4762-m5x16-a2-70-{sub}-{at:03}")).unwrap()
    };
    let items = (0..2)
        .flat_map(|sub| (0..900).map(move |at| (sub, at)))
        .map(|(sub, at)| ProductEvent::Sourcing {
            record: SourcingEvent::CatalogueItemAdded {
                item: name(sub, at),
                content: serde_json::from_value::<CatalogueItem>(
                    json!({ "name": "Screw", "class": "screw", "attributes": {} }),
                )
                .unwrap(),
            },
        })
        .collect();
    append_forged(dir.path(), "mario", START, items);
    let hub = common::hub(dir.path());
    let make = |product_id: &str, lines: Value| {
        let product_id = ProductId::parse(product_id).unwrap();
        ok(product(
            &hub,
            &mario,
            ProductCommand::Create {
                product: product_id.clone(),
                name: "Large".into(),
            },
        ));
        common::digest(
            &ok(product(
                &hub,
                &mario,
                ProductCommand::Revise {
                    change: None,
                    product: product_id,
                    parent: None,
                    lines: serde_json::from_value(lines).unwrap(),
                },
            )),
            "product_revision",
        )
    };
    let subs: Vec<Value> = (0..2)
        .map(|sub| {
            let lines: Vec<Value> = (0..900)
                .map(|at| json!({ "designator": format!("F{at:03}"), "item": { "catalogue": name(sub, at) }, "quantity": { "value": 2, "unit": "each" }, "route": "buy" }))
                .collect();
            let made = make(&format!("sub-{sub}"), json!(lines));
            json!({ "designator": format!("S{sub}"), "item": { "product_revision": made }, "quantity": { "value": 1, "unit": "each" }, "route": "make" })
        })
        .collect();
    let machine = make("machine", json!(subs));
    ok(build(
        &hub,
        &mario,
        BuildCommand::Start {
            build: id("b1"),
            revision: machine,
            quantity: 3,
        },
    ));
    // Read back from the log alone.
    let reopened = common::hub(dir.path());
    let built = ok(build(
        &reopened,
        &mario,
        BuildCommand::AsBuilt { build: id("b1") },
    ));
    let lines = built.metadata["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1_800);
    assert_eq!(lines[0]["need"]["value"], "6");
    hub.verify(&mario.tenant).unwrap();
}
