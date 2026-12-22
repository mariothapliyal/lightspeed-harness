//! Product development step 1 proof: a product of parts replays from the log,
//! a new part revision leads to a new product revision, and where-used finds
//! every product that uses a part. See docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use harness_core::product::{
    Decimal, Designator, Item, Line, ProductCommand, Quantity, Route, Target, Unit,
};
use harness_core::{
    ActorId, Command, Context, Digest, Hub, PartId, ProductId, Role, TenantId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::*;

fn context(tenant: &str) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{}", result.summary);
    result
}

fn refused(result: &ToolResult, needle: &str) {
    assert!(!result.ok, "accepted: {}", result.summary);
    assert!(
        result.summary.contains(needle),
        "{:?} does not mention {needle:?}",
        result.summary
    );
    assert!(result.recovery_hint.is_some());
}

fn add(hub: &Hub, ctx: &Context, bytes: &[u8]) -> Digest {
    ok(hub.execute(
        ctx,
        Command::AddArtifact {
            bytes: bytes.to_vec(),
            media_type: "model/step".into(),
            name: Some("file.step".into()),
        },
    ))
    .artifacts[0]
        .clone()
}

/// Creates the part if needed and records a revision of it from `bytes`.
fn part_revision(
    hub: &Hub,
    ctx: &Context,
    id: &str,
    parent: Option<Digest>,
    bytes: &[u8],
) -> Digest {
    let part = PartId::parse(id).unwrap();
    if parent.is_none() {
        ok(hub.execute(
            ctx,
            Command::CreatePart {
                part: part.clone(),
                name: format!("Part {id}"),
            },
        ));
    }
    let geometry = add(hub, ctx, bytes);
    let result = ok(hub.execute(
        ctx,
        Command::CreateRevision {
            part,
            parent,
            artifacts: BTreeMap::from([("geometry".to_owned(), geometry)]),
            material: Some("6061-T6".into()),
            quantity: None,
            units: BTreeMap::new(),
        },
    ));
    Digest::parse(result.metadata["revision"].as_str().unwrap()).unwrap()
}

fn line(designator: &str, item: Item, value: &str, unit: Unit, route: Route) -> Line {
    Line {
        designator: Designator::parse(designator).unwrap(),
        item,
        quantity: Quantity {
            value: Decimal::parse(value).unwrap(),
            unit,
        },
        route,
        note: None,
        placements: Vec::new(),
    }
}

fn made(designator: &str, revision: &Digest, count: &str) -> Line {
    line(
        designator,
        Item::PartRevision(revision.clone()),
        count,
        Unit::Each,
        Route::Make,
    )
}

fn sub(designator: &str, revision: &Digest, count: &str) -> Line {
    line(
        designator,
        Item::ProductRevision(revision.clone()),
        count,
        Unit::Each,
        Route::Make,
    )
}

fn product(id: &str) -> ProductId {
    ProductId::parse(id).unwrap()
}

fn create(hub: &Hub, ctx: &Context, id: &str) -> ToolResult {
    hub.execute(
        ctx,
        Command::Product(ProductCommand::Create {
            product: product(id),
            name: format!("Product {id}"),
        }),
    )
}

fn revise(
    hub: &Hub,
    ctx: &Context,
    id: &str,
    parent: Option<Digest>,
    lines: Vec<Line>,
) -> ToolResult {
    hub.execute(
        ctx,
        Command::Product(ProductCommand::Revise {
            change: None,
            product: product(id),
            parent,
            lines,
        }),
    )
}

fn revision_of(result: ToolResult) -> Digest {
    Digest::parse(ok(result).metadata["product_revision"].as_str().unwrap()).unwrap()
}

fn bom(hub: &Hub, ctx: &Context, revision: &Digest, flatten: bool) -> ToolResult {
    ok(hub.execute(
        ctx,
        Command::Product(ProductCommand::Bom {
            revision: revision.clone(),
            flatten,
        }),
    ))
}

fn where_used(hub: &Hub, ctx: &Context, target: Target) -> ToolResult {
    ok(hub.execute(ctx, Command::Product(ProductCommand::WhereUsed { target })))
}

fn products_in(entries: &Value) -> Vec<(String, String)> {
    let mut found: Vec<_> = entries
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["product"].as_str().unwrap().to_owned(),
                entry["product_revision"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_product_of_parts_replays_from_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("lightspeed");
    let (live, revision) = {
        let hub = hub(dir.path());
        let bracket = part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
        let plate = part_revision(&hub, &ctx, "plate", None, b"plate v1");
        let board = add(&hub, &ctx, b"gerber package");
        ok(create(&hub, &ctx, "stand"));
        let revision = revision_of(revise(
            &hub,
            &ctx,
            "stand",
            None,
            vec![
                made("A2", &plate, "1"),
                made("A1", &bracket, "2"),
                line(
                    "E1",
                    Item::External(board),
                    "1",
                    Unit::Each,
                    Route::BuyCustom,
                ),
            ],
        ));
        let state = hub.state(&ctx.tenant).unwrap();
        assert_eq!(
            state.products.products[&product("stand")].revisions,
            vec![revision.clone()]
        );
        let stored = &state.products.revisions[&revision];
        let order: Vec<_> = stored.lines.iter().map(|l| l.designator.as_str()).collect();
        assert_eq!(
            order,
            ["A1", "A2", "E1"],
            "lines are kept in designator order"
        );
        assert_eq!(stored.id().unwrap(), revision);
        (state, revision)
    };

    // A new hub knows nothing except what is on disk.
    let reopened = hub(dir.path());
    assert_eq!(reopened.state(&ctx.tenant).unwrap(), live);
    assert_eq!(reopened.verify(&ctx.tenant).unwrap(), live);
    let read = bom(&reopened, &ctx, &revision, false);
    assert_eq!(read.metadata["lines"].as_array().unwrap().len(), 3);
    assert_eq!(read.metadata["lines"][0]["part"], "bracket");
    assert_eq!(
        read.metadata["lines"][0]["quantity"],
        json!({"value": "2", "unit": "each"})
    );
    assert_eq!(read.metadata["out_of_date"], json!([]));
    assert!(read.findings.is_empty());
}

#[test]
fn the_same_lines_in_any_order_are_the_same_product_revision() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let ctx = context("lightspeed");
    let mut ids = Vec::new();
    for (dir, reversed) in [(&first, false), (&second, true)] {
        let hub = hub(dir.path());
        let bracket = part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
        let plate = part_revision(&hub, &ctx, "plate", None, b"plate v1");
        ok(create(&hub, &ctx, "stand"));
        let mut lines = vec![made("A1", &bracket, "2"), made("A2", &plate, "1")];
        if reversed {
            lines.reverse();
        }
        ids.push(revision_of(revise(&hub, &ctx, "stand", None, lines)));
    }
    assert_eq!(ids[0], ids[1]);
}

#[test]
fn a_new_part_revision_shows_as_out_of_date_and_update_records_a_new_product_revision() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("lightspeed");
    let bracket1 = part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
    let plate = part_revision(&hub, &ctx, "plate", None, b"plate v1");
    ok(create(&hub, &ctx, "stand"));
    let first = revision_of(revise(
        &hub,
        &ctx,
        "stand",
        None,
        vec![made("A1", &bracket1, "2"), made("A2", &plate, "1")],
    ));
    let update = || {
        hub.execute(
            &ctx,
            Command::Product(ProductCommand::Update {
                change: None,
                product: product("stand"),
            }),
        )
    };
    refused(&update(), "already names the latest revision");

    let bracket2 = part_revision(&hub, &ctx, "bracket", Some(bracket1.clone()), b"bracket v2");

    // Nothing changes silently: the old product revision still names the old part.
    let stale = bom(&hub, &ctx, &first, false);
    assert_eq!(stale.metadata["out_of_date"], json!(["A1"]));
    assert_eq!(stale.metadata["lines"][0]["current"], false);
    assert_eq!(stale.metadata["lines"][0]["latest"], bracket2.as_str());
    assert_eq!(stale.metadata["lines"][1]["current"], true);
    assert_eq!(stale.findings.len(), 1);
    assert!(stale
        .next_actions
        .iter()
        .any(|next| next.contains("product.update")));

    let updated = ok(update());
    assert_eq!(updated.metadata["updated_lines"], json!(["A1"]));
    let second = revision_of(updated);
    assert_ne!(second, first);
    let state = hub.state(&ctx.tenant).unwrap();
    let content = &state.products.revisions[&second];
    assert_eq!(content.parent, Some(first.clone()));
    assert_eq!(content.lines[0].item, Item::PartRevision(bracket2));
    assert_eq!(content.lines[1].item, Item::PartRevision(plate));

    assert_eq!(
        bom(&hub, &ctx, &second, false).metadata["out_of_date"],
        json!([])
    );
    let old = bom(&hub, &ctx, &first, false);
    assert_eq!(old.metadata["is_latest"], false);
    assert!(old
        .findings
        .iter()
        .any(|finding| finding.contains("not the latest revision of the product")));
    refused(&update(), "already names the latest revision");
}

#[test]
fn where_used_finds_every_product_that_uses_a_part() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("lightspeed");
    let bracket1 = part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
    let bracket2 = part_revision(&hub, &ctx, "bracket", Some(bracket1.clone()), b"bracket v2");
    let plate = part_revision(&hub, &ctx, "plate", None, b"plate v1");

    ok(create(&hub, &ctx, "arm"));
    let arm = revision_of(revise(
        &hub,
        &ctx,
        "arm",
        None,
        vec![made("A1", &bracket1, "2")],
    ));
    ok(create(&hub, &ctx, "stand"));
    let stand = revision_of(revise(
        &hub,
        &ctx,
        "stand",
        None,
        vec![made("A1", &bracket2, "1"), made("A2", &plate, "1")],
    ));
    ok(create(&hub, &ctx, "rig"));
    let rig = revision_of(revise(&hub, &ctx, "rig", None, vec![sub("S1", &arm, "3")]));
    ok(create(&hub, &ctx, "cell"));
    let cell = revision_of(revise(&hub, &ctx, "cell", None, vec![sub("S1", &rig, "1")]));
    ok(create(&hub, &ctx, "shelf"));
    revision_of(revise(
        &hub,
        &ctx,
        "shelf",
        None,
        vec![made("A1", &plate, "4")],
    ));

    let any = where_used(&hub, &ctx, Target::Part(PartId::parse("bracket").unwrap()));
    assert_eq!(products_in(&any.metadata["direct"]), {
        let mut expected = vec![
            ("arm".to_owned(), arm.to_string()),
            ("stand".to_owned(), stand.to_string()),
        ];
        expected.sort();
        expected
    });
    assert_eq!(products_in(&any.metadata["indirect"]), {
        let mut expected = vec![
            ("rig".to_owned(), rig.to_string()),
            ("cell".to_owned(), cell.to_string()),
        ];
        expected.sort();
        expected
    });
    let arm_use = any.metadata["direct"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["product"] == "arm")
        .unwrap();
    assert_eq!(arm_use["designator"], "A1");
    assert_eq!(arm_use["item_is_current"], false);

    let exact = where_used(&hub, &ctx, Target::Item(Item::PartRevision(bracket2)));
    assert_eq!(
        products_in(&exact.metadata["direct"]),
        vec![("stand".to_owned(), stand.to_string())]
    );
    assert_eq!(exact.metadata["indirect"], json!([]));

    let by_product = where_used(&hub, &ctx, Target::Product(product("arm")));
    assert_eq!(
        products_in(&by_product.metadata["direct"]),
        vec![("rig".to_owned(), rig.to_string())]
    );
    assert_eq!(
        products_in(&by_product.metadata["indirect"]),
        vec![("cell".to_owned(), cell.to_string())]
    );

    refused(
        &hub.execute(
            &ctx,
            Command::Product(ProductCommand::WhereUsed {
                target: Target::Item(Item::PartRevision(Digest::of(b"never stored"))),
            }),
        ),
        "not found",
    );
}

#[test]
fn a_flattened_bom_multiplies_quantities_through_sub_assemblies() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("lightspeed");
    let bracket = part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
    let tube = part_revision(&hub, &ctx, "tube", None, b"tube v1");
    let tube_by_length = |designator: &str, mm: &str| {
        line(
            designator,
            Item::PartRevision(tube.clone()),
            mm,
            Unit::Mm,
            Route::Make,
        )
    };

    ok(create(&hub, &ctx, "arm"));
    let arm = revision_of(revise(
        &hub,
        &ctx,
        "arm",
        None,
        vec![made("A1", &bracket, "2"), tube_by_length("T1", "250.5")],
    ));
    ok(create(&hub, &ctx, "rig"));
    let rig = revision_of(revise(
        &hub,
        &ctx,
        "rig",
        None,
        vec![
            sub("S1", &arm, "3"),
            made("A1", &bracket, "1"),
            tube_by_length("T1", "100"),
        ],
    ));
    ok(create(&hub, &ctx, "cell"));
    let cell = revision_of(revise(
        &hub,
        &ctx,
        "cell",
        None,
        vec![sub("S1", &rig, "2"), sub("S2", &arm, "1")],
    ));

    // Per cell: 2 rigs x (3 arms x 2 + 1) + 1 arm x 2 = 16 brackets;
    // tube: 2 x (3 x 250.5 + 100) + 250.5 = 1953.5 mm.
    let flat = bom(&hub, &ctx, &cell, true).metadata["flat"].clone();
    let totals: BTreeMap<(String, String), String> = flat
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                (
                    entry["part"].as_str().unwrap().to_owned(),
                    entry["quantity"]["unit"].as_str().unwrap().to_owned(),
                ),
                entry["quantity"]["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        totals,
        BTreeMap::from([
            (("bracket".to_owned(), "each".to_owned()), "16".to_owned()),
            (("tube".to_owned(), "mm".to_owned()), "1953.5".to_owned()),
        ])
    );
    // One level only when not flattened.
    assert!(bom(&hub, &ctx, &cell, false).metadata.get("flat").is_none());

    // A newer bracket makes the sub-assemblies out of date inside, although
    // the cell's own lines still name the latest rig and arm.
    part_revision(&hub, &ctx, "bracket", Some(bracket), b"bracket v2");
    let read = bom(&hub, &ctx, &cell, false);
    assert_eq!(read.metadata["out_of_date"], json!([]));
    assert_eq!(read.metadata["lines"][0]["out_of_date_within"], true);
    assert_eq!(read.metadata["lines"][1]["out_of_date_within"], true);
}

#[test]
fn a_refused_product_command_explains_itself_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("lightspeed");
    let bracket = part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
    ok(create(&hub, &ctx, "stand"));
    let stand = revision_of(revise(
        &hub,
        &ctx,
        "stand",
        None,
        vec![made("A1", &bracket, "1")],
    ));
    ok(create(&hub, &ctx, "rig"));
    let rig = revision_of(revise(
        &hub,
        &ctx,
        "rig",
        None,
        vec![sub("S1", &stand, "1")],
    ));
    ok(create(&hub, &ctx, "empty"));
    let before = hub.state(&ctx.tenant).unwrap();

    let unknown = Digest::of(b"never stored");
    let fraction = line(
        "A1",
        Item::PartRevision(bracket.clone()),
        "1.5",
        Unit::Each,
        Route::Make,
    );
    let zero = line(
        "A1",
        Item::PartRevision(bracket.clone()),
        "0",
        Unit::Each,
        Route::Make,
    );
    let by_length = line(
        "S1",
        Item::ProductRevision(stand.clone()),
        "10",
        Unit::Mm,
        Route::Make,
    );
    let mut blank_note = made("A1", &bracket, "1");
    blank_note.note = Some("  ".into());
    let cases: Vec<(ToolResult, &str)> = vec![
        (create(&hub, &ctx, "stand"), "already exists"),
        (
            revise(&hub, &ctx, "missing", None, vec![made("A1", &bracket, "1")]),
            "not found",
        ),
        (revise(&hub, &ctx, "empty", None, vec![]), "no lines"),
        (
            revise(
                &hub,
                &ctx,
                "empty",
                None,
                vec![made("A1", &bracket, "1"), made("A1", &bracket, "2")],
            ),
            "more than one line",
        ),
        (
            revise(&hub, &ctx, "empty", None, vec![made("A1", &unknown, "1")]),
            "not found",
        ),
        (
            revise(&hub, &ctx, "empty", None, vec![sub("S1", &unknown, "1")]),
            "not found",
        ),
        (
            revise(
                &hub,
                &ctx,
                "empty",
                None,
                vec![line(
                    "E1",
                    Item::External(unknown.clone()),
                    "1",
                    Unit::Each,
                    Route::Buy,
                )],
            ),
            "not found",
        ),
        (
            revise(&hub, &ctx, "empty", None, vec![fraction]),
            "fraction of an item",
        ),
        (
            revise(&hub, &ctx, "empty", None, vec![zero]),
            "quantity of zero",
        ),
        (
            revise(&hub, &ctx, "empty", None, vec![by_length]),
            "counted with unit each",
        ),
        (
            revise(&hub, &ctx, "empty", None, vec![blank_note]),
            "empty note",
        ),
        // The product already has a revision, so a parent must be named, and it must be its own.
        (
            revise(&hub, &ctx, "stand", None, vec![made("A1", &bracket, "2")]),
            "parent revision must be named",
        ),
        (
            revise(
                &hub,
                &ctx,
                "stand",
                Some(rig.clone()),
                vec![made("A1", &bracket, "2")],
            ),
            "is not a revision of product",
        ),
        // Directly or through a sub-assembly, a product may not contain itself.
        (
            revise(
                &hub,
                &ctx,
                "stand",
                Some(stand.clone()),
                vec![sub("S1", &stand, "1")],
            ),
            "contain itself",
        ),
        (
            revise(
                &hub,
                &ctx,
                "stand",
                Some(stand.clone()),
                vec![sub("S1", &rig, "1")],
            ),
            "contain itself",
        ),
    ];
    for (result, needle) in &cases {
        refused(result, needle);
    }
    assert_eq!(hub.state(&ctx.tenant).unwrap(), before);
    assert_eq!(hub.verify(&ctx.tenant).unwrap(), before);
}

#[test]
fn products_stay_inside_their_tenant_and_are_closed_to_customers() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ours = context("lightspeed");
    let theirs = context("other");
    let bracket = part_revision(&hub, &ours, "bracket", None, b"bracket v1");
    ok(create(&hub, &ours, "stand"));
    let stand = revision_of(revise(
        &hub,
        &ours,
        "stand",
        None,
        vec![made("A1", &bracket, "1")],
    ));

    ok(create(&hub, &theirs, "stand"));
    refused(
        &revise(
            &hub,
            &theirs,
            "stand",
            None,
            vec![made("A1", &bracket, "1")],
        ),
        "not found",
    );
    refused(
        &hub.execute(
            &theirs,
            Command::Product(ProductCommand::Bom {
                revision: stand,
                flatten: false,
            }),
        ),
        "not found",
    );

    let customer = Context {
        role: Role::Customer,
        ..context("lightspeed")
    };
    let seq = hub.state(&ours.tenant).unwrap().seq;
    refused(&create(&hub, &customer, "theirs"), "staff only");
    refused(
        &hub.execute(
            &customer,
            Command::Product(ProductCommand::WhereUsed {
                target: Target::Part(PartId::parse("bracket").unwrap()),
            }),
        ),
        "staff only",
    );
    assert_eq!(hub.state(&ours.tenant).unwrap().seq, seq);
}

#[test]
fn a_tenant_without_products_keeps_the_state_shape_it_had_before() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("lightspeed");
    part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
    let state = serde_json::to_value(hub.state(&ctx.tenant).unwrap()).unwrap();
    assert!(state.get("products").is_none());
}

/// A size or text limit is checked when a command arrives, not when the log is
/// read back: an entry written before a limit was tightened still replays.
#[test]
fn a_revision_or_product_over_the_limits_is_refused_by_the_hub_but_still_replays() {
    use harness_core::product::{ProductEvent, ProductRevisionContent};
    let revision = |lines: Vec<Line>| {
        let content = ProductRevisionContent {
            product: product("box"),
            parent: None,
            lines,
        };
        ProductEvent::RevisionCreated {
            revision: content.id().unwrap(),
            content,
        }
    };
    type Case = (fn(&Digest) -> Vec<Line>, &'static str);
    let cases: [Case; 2] = [
        (
            |plate| {
                let mut noted = made("P1", plate, "1");
                noted.note = Some("n".repeat(300));
                vec![noted]
            },
            "line note",
        ),
        (
            |plate| {
                (0..1025)
                    .map(|n| made(&format!("P{n:04}"), plate, "1"))
                    .collect()
            },
            "more than 1024 lines",
        ),
    ];
    // Each log in its own folder: an appended entry stays on disk.
    let setup = || {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let ctx = context("lightspeed");
        let plate = part_revision(&hub, &ctx, "plate", None, b"plate");
        ok(create(&hub, &ctx, "box"));
        (dir, hub, ctx, plate)
    };
    for (lines, needle) in cases {
        let (dir, hub, ctx, plate) = setup();
        refused(&revise(&hub, &ctx, "box", None, lines(&plate)), needle);
        let event = revision(lines(&plate));
        let ProductEvent::RevisionCreated { revision: id, .. } = &event else {
            unreachable!()
        };
        let id = id.clone();
        let state = forge(dir.path(), "mario", event).unwrap();
        assert!(state.products.revisions.contains_key(&id), "{needle}");
    }
    let (dir, hub, ctx, _) = setup();
    let long = "x".repeat(300);
    refused(
        &hub.execute(
            &ctx,
            Command::Product(ProductCommand::Create {
                product: product("long"),
                name: long.clone(),
            }),
        ),
        "product name",
    );
    let state = forge(
        dir.path(),
        "mario",
        ProductEvent::Created {
            product: product("long"),
            name: long.clone(),
        },
    )
    .unwrap();
    assert_eq!(state.products.products[&product("long")].name, long);
    // The hub reads the entry back, verifies the log and takes new commands.
    let verified = hub.verify(&ctx.tenant).unwrap();
    assert_eq!(verified.products.products[&product("long")].name, long);
    ok(create(&hub, &ctx, "after"));
    // What keeps the state whole still holds on replay: a revision of a
    // product that does not exist fails.
    let (dir, _hub, _ctx, plate) = setup();
    let content = ProductRevisionContent {
        product: product("missing"),
        parent: None,
        lines: vec![made("P1", &plate, "1")],
    };
    let error = forge(
        dir.path(),
        "mario",
        ProductEvent::RevisionCreated {
            revision: content.id().unwrap(),
            content,
        },
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("missing"), "{error}");
}

#[test]
fn a_revision_based_on_an_old_one_is_refused_naming_what_changed_since() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let (ada, ben) = (context("lightspeed"), context("lightspeed"));
    let bracket = part_revision(&hub, &ada, "bracket", None, b"bracket v1");
    let cover = part_revision(&hub, &ada, "cover", None, b"cover v1");
    let foot = part_revision(&hub, &ada, "foot", None, b"foot v1");
    ok(create(&hub, &ada, "stand"));
    let first = revision_of(revise(
        &hub,
        &ada,
        "stand",
        None,
        vec![
            made("A1", &bracket, "1"),
            made("A2", &cover, "1"),
            made("A3", &foot, "4"),
        ],
    ));
    // Two agents start from the same revision. The first adds a line, changes
    // a count and drops the feet.
    let second = revision_of(revise(
        &hub,
        &ada,
        "stand",
        Some(first.clone()),
        vec![
            made("A1", &bracket, "2"),
            made("A2", &cover, "1"),
            made("A4", &cover, "1"),
        ],
    ));
    let before = hub.state(&ada.tenant).unwrap();
    // The second, had it been recorded, would have undone all of that.
    let own = vec![
        made("A1", &bracket, "1"),
        made("A2", &cover, "3"),
        made("A3", &foot, "4"),
    ];
    let late = revise(&hub, &ben, "stand", Some(first.clone()), own);
    assert!(!late.ok);
    for said in [
        format!("The latest is {second}"),
        "A1 changed from 1 each to 2 each".to_owned(),
        format!("A4 was added: 1 each of {cover}"),
        format!("A3 was removed: 4 each of {foot}"),
    ] {
        assert!(late.summary.contains(&said), "{said}: {}", late.summary);
    }
    assert_eq!(late.metadata["latest"], second.as_str());
    assert_eq!(late.metadata["changed_since"], json!(["A1", "A4", "A3"]));
    assert_eq!(hub.state(&ada.tenant).unwrap(), before);
    // The first agent sending its own command again is told it is recorded.
    refused(
        &revise(
            &hub,
            &ada,
            "stand",
            Some(first),
            vec![
                made("A1", &bracket, "2"),
                made("A2", &cover, "1"),
                made("A4", &cover, "1"),
            ],
        ),
        "already exists",
    );
    // Its own change over the latest is taken.
    revision_of(revise(
        &hub,
        &ben,
        "stand",
        Some(second),
        vec![
            made("A1", &bracket, "2"),
            made("A2", &cover, "3"),
            made("A4", &cover, "1"),
        ],
    ));
}

#[test]
fn a_revision_too_large_for_the_log_is_refused_with_advice_that_works() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("lightspeed");
    let part = part_revision(&hub, &ctx, "bracket", None, b"bracket v1");
    let turned = |x: usize| {
        serde_json::from_value(json!({
            "at": [format!("{x}.123456"), "-20.654321", "10.5"],
            "rotation": [["0.707107", "-0.707107", "0"], ["0.707107", "0.707107", "0"], ["0", "0", "1"]]
        }))
        .unwrap()
    };
    let lines = |count: usize| -> Vec<Line> {
        (0..count)
            .map(|at| {
                let mut line = made(&format!("A{at:04}"), &part, "1");
                line.placements = vec![turned(at)];
                line
            })
            .collect()
    };
    ok(create(&hub, &ctx, "big"));
    let refusal = revise(&hub, &ctx, "big", None, lines(1_024));
    refused(&refusal, "Split it into sub-assemblies");
    assert!(
        refusal.summary.contains("its 1024 line(s)"),
        "{}",
        refusal.summary
    );
    // The advice works: two halves are recorded, and hold each other.
    ok(create(&hub, &ctx, "half"));
    let half = revision_of(revise(&hub, &ctx, "half", None, lines(512)));
    revision_of(revise(&hub, &ctx, "big", None, vec![sub("S1", &half, "2")]));

    // One line with too many copies is named.
    ok(create(&hub, &ctx, "copies"));
    let mut copies = made("A1", &part, "2500");
    copies.placements = (0..2_500).map(turned).collect();
    refused(
        &revise(&hub, &ctx, "copies", None, vec![copies]),
        "the largest, A1, takes",
    );
}
