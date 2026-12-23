//! Product development step 2 proof: a cost roll-up matches a hand
//! calculation ex GST and incl GST, a line with no price makes the total
//! incomplete, an expired offer is flagged, and nobody approves their own
//! alternate. See docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::product::{Item, Line, ProductCommand};
use harness_core::sourcing::SourcingCommand;
use harness_core::{
    ActorId, CatalogueId, Command, Context, Digest, Hub, PartId, ProductId, TenantId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::*;

struct World {
    hub: Hub,
    clock: Arc<AtomicU64>,
    _dir: Option<tempfile::TempDir>,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    World {
        hub: open(dir.path(), &clock),
        clock,
        _dir: Some(dir),
    }
}

fn sourcing(hub: &Hub, who: &str, command: Value) -> ToolResult {
    hub.execute(
        &actor(who),
        Command::Product(ProductCommand::Sourcing(parse(command))),
    )
}

/// Builds a sourcing command from the JSON a caller would write.
fn parse(command: Value) -> SourcingCommand {
    fn from<T: serde::de::DeserializeOwned>(command: &Value, key: &str) -> T {
        serde_json::from_value(command[key].clone()).unwrap()
    }
    let digest = |key: &str| Digest::parse(command[key].as_str().unwrap()).unwrap();
    match command["do"].as_str().unwrap() {
        "add" => SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse(command["item"].as_str().unwrap()).unwrap(),
            content: from(&command, "content"),
        },
        "prefer" => SourcingCommand::Prefer {
            item: CatalogueId::parse(command["item"].as_str().unwrap()).unwrap(),
            preferred: command["preferred"].as_bool().unwrap(),
        },
        "policy" => SourcingCommand::DeclarePolicy {
            content: from(&command, "content"),
        },
        "offer" => SourcingCommand::RecordOffer {
            spec: from(&command, "spec"),
            capture: command["capture"].as_str().unwrap().as_bytes().to_vec(),
            capture_media_type: "text/html".into(),
        },
        "approve" => SourcingCommand::ApproveAlternate {
            offer: digest("offer"),
        },
        "reject" => SourcingCommand::RejectOffer {
            offer: digest("offer"),
            reason: command["reason"].as_str().unwrap().to_owned(),
        },
        "show" => SourcingCommand::ShowOffer {
            offer: digest("offer"),
        },
        "list" => SourcingCommand::ListOffers {
            item: from(&command, "item"),
        },
        "estimate" => SourcingCommand::RecordEstimate {
            content: from(&command, "content"),
        },
        "cost" => SourcingCommand::RollUp {
            revision: digest("revision"),
            quantities: from(&command, "quantities"),
        },
        other => panic!("unknown command {other}"),
    }
}

fn policy() -> Value {
    json!({
        "do": "policy",
        "content": {
            "offer_validity_days": 30,
            "gst_basis_points": 1500,
            "approvers": ["mario", "priya"],
            "fx": { "USD": { "nzd_per_unit": "1.6", "source": "bank rate sheet", "as_of": "2026-12-02" } }
        }
    })
}

fn screw() -> Value {
    json!({
        "do": "add",
        "item": "m5x16-cap-screw",
        "content": {
            "name": "M5 x 16 socket head cap screw",
            "class": "screw",
            "standard": "ISO 4762",
            "attributes": {
                "thread": { "text": "M5" },
                "length": { "value": 16, "unit": "mm" },
                "material": { "text": "A2-70" }
            }
        }
    })
}

fn screw_offer(supplier: &str, cents: u64, length_mm: u32, capture: &str) -> Value {
    json!({
        "do": "offer",
        "capture": capture,
        "spec": {
            "item": { "catalogue": "m5x16-cap-screw" },
            "supplier": supplier,
            "url": format!("https://example.com/{supplier}/m5"),
            "price": { "minor_units": cents, "currency": "NZD", "gst": "included" },
            "pack": { "value": 50, "unit": "each" },
            "lead_time_days": 3,
            "attributes": {
                "thread": { "text": "m5" },
                "length": { "value": length_mm, "unit": "mm" },
                "material": { "text": "A2-70" }
            }
        }
    })
}

fn offer_id(result: ToolResult) -> String {
    ok(result).metadata["offer"].as_str().unwrap().to_owned()
}

/// A bracket made outside, and a product of one bracket and four screws.
fn stand(hub: &Hub) -> (Digest, Digest) {
    let ctx = actor("mario");
    ok(hub.execute(
        &ctx,
        Command::CreatePart {
            part: PartId::parse("bracket").unwrap(),
            name: "Bracket".into(),
        },
    ));
    let geometry = ok(hub.execute(
        &ctx,
        Command::AddArtifact {
            bytes: b"bracket step".to_vec(),
            media_type: "model/step".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let bracket = Digest::parse(
        ok(hub.execute(
            &ctx,
            Command::CreateRevision {
                part: PartId::parse("bracket").unwrap(),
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
    ok(sourcing(hub, "mario", policy()));
    ok(sourcing(hub, "mario", screw()));
    ok(hub.execute(
        &ctx,
        Command::Product(ProductCommand::Create {
            product: ProductId::parse("stand").unwrap(),
            name: "Stand".into(),
        }),
    ));
    let lines: Vec<Line> = serde_json::from_value(json!([
        { "designator": "A1", "item": { "part_revision": bracket }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom" },
        { "designator": "F1", "item": { "catalogue": "m5x16-cap-screw" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }
    ]))
    .unwrap();
    let revision = Digest::parse(
        ok(hub.execute(
            &ctx,
            Command::Product(ProductCommand::Revise {
                change: None,
                product: ProductId::parse("stand").unwrap(),
                parent: None,
                lines,
            }),
        ))
        .metadata["product_revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    (bracket, revision)
}

fn bracket_offer(bracket: &Digest) -> Value {
    json!({
        "do": "offer",
        "capture": "<html>bracket quote</html>",
        "spec": {
            "item": { "part_revision": bracket },
            "supplier": "outside-shop",
            "url": "https://example.com/quote/123",
            "price": { "minor_units": 2000, "currency": "USD", "gst": "excluded" },
            "pack": { "value": 1, "unit": "each" },
            "lead_time_days": 14
        }
    })
}

fn cost(hub: &Hub, revision: &Digest, quantities: &[u32]) -> ToolResult {
    ok(sourcing(
        hub,
        "agent-1",
        json!({ "do": "cost", "revision": revision, "quantities": quantities }),
    ))
}

fn amount(ex: u64, gst: u64, incl: u64) -> Value {
    json!({ "ex_gst_cents": ex, "gst_cents": gst, "incl_gst_cents": incl })
}

fn line<'a>(build: &'a Value, name: &str) -> &'a Value {
    build["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|line| line["name"] == name)
        .unwrap()
}

#[test]
fn a_roll_up_matches_a_hand_calculation_ex_gst_and_incl_gst() {
    let w = world();
    let (bracket, revision) = stand(&w.hub);
    let screws = offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("fastener-co", 1150, 16, "<html>50 for $11.50</html>"),
    ));
    let custom = offer_id(sourcing(&w.hub, "agent-1", bracket_offer(&bracket)));

    let result = cost(&w.hub, &revision, &[1, 10]);
    assert_eq!(result.metadata["complete"], true);
    assert_eq!(result.metadata["currency"], "NZD");
    assert!(result.findings.is_empty());

    // One stand: 4 screws from a pack of 50 at $11.50 incl GST.
    //   To buy one pack: 1150 incl = 1000 ex + 150 GST.
    //   Consumed 4/50 of it: 92 incl = 80 ex + 12 GST.
    // One bracket at US$20.00 ex GST, at 1.6 NZD per USD: 3200 ex + 480 GST = 3680.
    let one = &result.metadata["builds"][0];
    assert_eq!(one["build_quantity"], 1);
    assert_eq!(
        line(one, "M5 x 16 socket head cap screw")["to_buy"],
        amount(1000, 150, 1150)
    );
    assert_eq!(
        line(one, "M5 x 16 socket head cap screw")["consumed"],
        amount(80, 12, 92)
    );
    assert_eq!(
        line(one, "M5 x 16 socket head cap screw")["source"]["packs"],
        1
    );
    assert_eq!(line(one, "Bracket")["to_buy"], amount(3200, 480, 3680));
    assert_eq!(one["priced_to_buy"], amount(4200, 630, 4830));
    assert_eq!(one["priced_consumed"], amount(3280, 492, 3772));

    // Ten stands: 40 screws is still one pack; consumed 40/50 = 920 incl = 800 ex + 120.
    // Ten brackets: US$200.00 = 32000 ex + 4800 GST = 36800.
    let ten = &result.metadata["builds"][1];
    assert_eq!(ten["build_quantity"], 10);
    assert_eq!(
        line(ten, "M5 x 16 socket head cap screw")["need"],
        json!({ "value": "40", "unit": "each" })
    );
    assert_eq!(
        line(ten, "M5 x 16 socket head cap screw")["consumed"],
        amount(800, 120, 920)
    );
    assert_eq!(ten["priced_to_buy"], amount(33000, 4950, 37950));
    assert_eq!(ten["priced_consumed"], amount(32800, 4920, 37720));
    assert_eq!(
        ten["subtotals_to_buy"],
        json!({ "offered": amount(33000, 4950, 37950) })
    );
    assert_eq!(ten["complete"], true);
    assert_eq!(ten["unpriced_lines"], 0);
    assert_eq!(
        ten["lead_time"],
        json!({ "longest_stated_days": 14, "not_stated": [] })
    );
    assert_eq!(
        ten["by_supplier"],
        json!([
            { "supplier": "fastener-co", "lines": 1, "to_buy": amount(1000, 150, 1150) },
            { "supplier": "outside-shop", "lines": 1, "to_buy": amount(32000, 4800, 36800) }
        ])
    );

    // The cost names exactly what it was computed from.
    let bound = &result.metadata["bound_to"];
    assert_eq!(bound["product_revision"], revision.as_str());
    let mut offers = vec![screws, custom];
    offers.sort();
    assert_eq!(bound["offers"], json!(offers));

    // A cheaper matching offer wins; a dearer one does not.
    offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("dear-co", 2300, 16, "<html>dear</html>"),
    ));
    assert_eq!(
        cost(&w.hub, &revision, &[1]).metadata["builds"][0]["priced_to_buy"],
        amount(4200, 630, 4830)
    );
    offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("cheap-co", 575, 16, "<html>cheap</html>"),
    ));
    let cheaper = cost(&w.hub, &revision, &[1]);
    assert_eq!(
        line(
            &cheaper.metadata["builds"][0],
            "M5 x 16 socket head cap screw"
        )["to_buy"],
        amount(500, 75, 575)
    );
}

#[test]
fn a_line_with_no_price_makes_the_total_incomplete_and_an_estimate_stays_labelled() {
    let w = world();
    let (bracket, revision) = stand(&w.hub);
    offer_id(sourcing(&w.hub, "agent-1", bracket_offer(&bracket)));

    let result = cost(&w.hub, &revision, &[1]);
    assert_eq!(result.metadata["complete"], false);
    let build = &result.metadata["builds"][0];
    assert_eq!(build["complete"], false);
    assert_eq!(build["unpriced_lines"], 1);
    let screws = line(build, "M5 x 16 socket head cap screw");
    assert_eq!(screws["basis"], "none");
    assert_eq!(screws["to_buy"], Value::Null);
    assert_eq!(screws["missing"], "no offer is recorded");
    // Only the priced line is summed, and the reply says so.
    assert_eq!(build["priced_to_buy"], amount(3200, 480, 3680));
    assert_eq!(
        build["missing"],
        json!(["M5 x 16 socket head cap screw: no offer is recorded"])
    );
    assert_eq!(result.findings.len(), 1);

    // An offer that states no price cannot price the line either.
    let mut unpriced = screw_offer("vague-co", 1, 16, "<html>call us</html>");
    unpriced["spec"].as_object_mut().unwrap().remove("price");
    let recorded = ok(sourcing(&w.hub, "agent-1", unpriced));
    assert!(recorded
        .findings
        .iter()
        .any(|finding| finding.contains("price is not stated")));
    let still = cost(&w.hub, &revision, &[1]);
    assert_eq!(still.metadata["builds"][0]["unpriced_lines"], 1);

    // An estimate gives a figure, kept apart and never called complete.
    ok(sourcing(
        &w.hub,
        "agent-1",
        json!({ "do": "estimate", "content": {
            "item": { "catalogue": "m5x16-cap-screw" },
            "per": { "value": 100, "unit": "each" },
            "cents_ex_gst": 2500,
            "reason": "Typical price for stainless M5 screws in packs of 100."
        }}),
    ));
    let estimated = cost(&w.hub, &revision, &[1]);
    let build = &estimated.metadata["builds"][0];
    // 4 of 100 at 2500 cents ex GST = 100 ex + 15 GST.
    assert_eq!(
        line(build, "M5 x 16 socket head cap screw")["basis"],
        "estimated"
    );
    assert_eq!(
        line(build, "M5 x 16 socket head cap screw")["to_buy"],
        amount(100, 15, 115)
    );
    assert_eq!(
        build["subtotals_to_buy"],
        json!({ "estimated": amount(100, 15, 115), "offered": amount(3200, 480, 3680) })
    );
    assert_eq!(build["unpriced_lines"], 0);
    assert_eq!(build["estimated_lines"], 1);
    assert_eq!(build["complete"], false);
    assert_eq!(estimated.metadata["complete"], false);
}

#[test]
fn an_expired_offer_is_flagged_until_a_fresh_one_is_recorded() {
    let w = world();
    let (bracket, revision) = stand(&w.hub);
    offer_id(sourcing(&w.hub, "agent-1", bracket_offer(&bracket)));
    let old = offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("fastener-co", 1150, 16, "<html>seen in December</html>"),
    ));

    w.clock.store(START + 30 * DAY_MS - 1, Ordering::Relaxed);
    assert_eq!(cost(&w.hub, &revision, &[1]).metadata["complete"], true);

    w.clock.store(START + 30 * DAY_MS, Ordering::Relaxed);
    let stale = cost(&w.hub, &revision, &[1]);
    assert_eq!(stale.metadata["complete"], false);
    let build = &stale.metadata["builds"][0];
    assert_eq!(build["stale_lines"], 2);
    let screws = line(build, "M5 x 16 socket head cap screw");
    assert_eq!(screws["stale"], true);
    // The old figure is still shown, labelled, so nothing is hidden.
    assert_eq!(screws["to_buy"], amount(1000, 150, 1150));
    assert_eq!(
        screws["missing"],
        "its offer is past the declared validity period"
    );
    let shown = ok(sourcing(
        &w.hub,
        "agent-1",
        json!({ "do": "show", "offer": old }),
    ));
    assert_eq!(shown.metadata["stale"], true);
    assert_eq!(shown.metadata["expires_at_ms"], START + 30 * DAY_MS);

    // The same listing seen again is a new offer, because its capture differs.
    let fresh = offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("fastener-co", 1150, 16, "<html>seen in January</html>"),
    ));
    assert_ne!(fresh, old);
    offer_id(sourcing(&w.hub, "agent-1", {
        let mut again = bracket_offer(&bracket);
        again["capture"] = json!("<html>bracket quote, January</html>");
        again
    }));
    let current = cost(&w.hub, &revision, &[1]);
    assert_eq!(current.metadata["complete"], true);
    assert_eq!(
        line(
            &current.metadata["builds"][0],
            "M5 x 16 socket head cap screw"
        )["source"]["offer"],
        fresh.as_str()
    );
}

#[test]
fn an_alternate_is_left_out_until_a_named_approver_who_did_not_record_it_accepts_it() {
    let w = world();
    let (bracket, revision) = stand(&w.hub);
    offer_id(sourcing(&w.hub, "agent-1", bracket_offer(&bracket)));

    // 20 mm long, and the material is not stated: an alternate.
    let mut longer = screw_offer("fastener-co", 1150, 20, "<html>M5 x 20</html>");
    longer["spec"]["attributes"]
        .as_object_mut()
        .unwrap()
        .remove("material");
    let recorded = ok(sourcing(&w.hub, "agent-1", longer.clone()));
    assert_eq!(
        recorded.metadata["comparison"],
        json!({ "length": "mismatch", "material": "not_stated", "thread": "match" })
    );
    assert_eq!(recorded.metadata["standing"], "alternate_needs_approval");
    let alternate = recorded.metadata["offer"].as_str().unwrap().to_owned();

    // Until approved it prices nothing.
    let before = cost(&w.hub, &revision, &[1]);
    assert_eq!(before.metadata["complete"], false);
    assert_eq!(
        line(
            &before.metadata["builds"][0],
            "M5 x 16 socket head cap screw"
        )["missing"],
        "an alternate waits for a named approver"
    );

    // The agent that recorded it cannot approve it, and nor can any actor the policy does not name.
    let approve =
        |who: &str, offer: &str| sourcing(&w.hub, who, json!({ "do": "approve", "offer": offer }));
    let seq = w.hub.state(&actor("mario").tenant).unwrap().seq;
    refused(&approve("agent-1", &alternate), "not a declared approver");
    refused(&approve("agent-2", &alternate), "not a declared approver");
    // A named approver cannot approve an offer they recorded themselves.
    let own = offer_id(sourcing(&w.hub, "mario", {
        let mut own = longer.clone();
        own["capture"] = json!("<html>M5 x 20, found by Mario</html>");
        own
    }));
    refused(&approve("mario", &own), "recorded this offer");
    assert_eq!(
        w.hub.state(&actor("mario").tenant).unwrap().seq,
        seq + 2,
        "only Mario's offer and its capture were written"
    );

    ok(approve("priya", &alternate));
    refused(&approve("mario", &alternate), "already approved");
    let after = cost(&w.hub, &revision, &[1]);
    assert_eq!(after.metadata["complete"], true);
    let screws = line(
        &after.metadata["builds"][0],
        "M5 x 16 socket head cap screw",
    );
    assert_eq!(screws["source"]["standing"], "approved_alternate");
    assert_eq!(screws["source"]["offer"], alternate.as_str());
    let state = w.hub.state(&actor("mario").tenant).unwrap();
    let record = &state.products.sourcing.offers[&Digest::parse(&alternate).unwrap()];
    assert_eq!(record.approved_by, Some(ActorId::parse("priya").unwrap()));
    assert_eq!(record.recorded_by, ActorId::parse("agent-1").unwrap());

    // A changed link is a new offer: the approval does not carry over.
    let mut moved = longer;
    moved["spec"]["url"] = json!("https://example.com/fastener-co/m5-new");
    let moved = ok(sourcing(&w.hub, "agent-1", moved));
    assert_eq!(moved.metadata["standing"], "alternate_needs_approval");

    // A full match needs no approval; a rejected offer cannot be approved; anyone may reject with a reason.
    let exact = offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("exact-co", 9999, 16, "<html>exact</html>"),
    ));
    refused(&approve("priya", &exact), "needs no approval");
    refused(
        &sourcing(
            &w.hub,
            "agent-1",
            json!({ "do": "reject", "offer": own, "reason": " " }),
        ),
        "reason",
    );
    ok(sourcing(
        &w.hub,
        "agent-1",
        json!({ "do": "reject", "offer": own, "reason": "Too long for the blind hole." }),
    ));
    refused(&approve("priya", &own), "was rejected");

    // Only a named approver marks an item preferred.
    let prefer = |who: &str| {
        sourcing(
            &w.hub,
            who,
            json!({ "do": "prefer", "item": "m5x16-cap-screw", "preferred": true }),
        )
    };
    refused(&prefer("agent-1"), "not a declared approver");
    ok(prefer("mario"));
    refused(&prefer("mario"), "already has that preference");

    let listed = ok(sourcing(
        &w.hub,
        "agent-1",
        json!({ "do": "list", "item": { "catalogue": "m5x16-cap-screw" } }),
    ));
    assert_eq!(listed.metadata["offers"].as_array().unwrap().len(), 4);
}

#[test]
fn bad_sourcing_records_are_refused_and_write_nothing() {
    let w = world();
    let hub = &w.hub;
    // No policy yet: an offer has no validity period to run against.
    ok(sourcing(hub, "mario", screw()));
    refused(
        &sourcing(
            hub,
            "agent-1",
            screw_offer("fastener-co", 1150, 16, "<html/>"),
        ),
        "sourcing policy",
    );
    refused(
        &sourcing(
            hub,
            "agent-1",
            json!({ "do": "prefer", "item": "m5x16-cap-screw", "preferred": true }),
        ),
        "sourcing policy",
    );

    let with = |change: &dyn Fn(&mut Value)| {
        let mut content = policy();
        change(&mut content["content"]);
        sourcing(hub, "mario", content)
    };
    refused(&with(&|p| p["offer_validity_days"] = json!(0)), "zero days");
    refused(
        &with(&|p| p["approvers"] = json!([])),
        "at least one person",
    );
    refused(
        &with(&|p| p["fx"]["NZD"] = p["fx"]["USD"].clone()),
        "exchange rate",
    );
    refused(
        &with(&|p| p["fx"]["usd"] = p["fx"]["USD"].clone()),
        "three-letter code",
    );
    // A rate is read as NZD per unit of a currency with 100 minor units; a
    // currency such as JPY or KWD would be costed wrong, so it is refused.
    for currency in ["JPY", "KWD", "XYZ"] {
        refused(
            &with(&|p| p["fx"][currency] = p["fx"]["USD"].clone()),
            "100 minor units",
        );
    }
    ok(sourcing(hub, "mario", policy()));
    refused(&sourcing(hub, "mario", policy()), "already current");
    let before = hub.state(&actor("mario").tenant).unwrap();

    let offer = |change: &dyn Fn(&mut Value)| {
        let mut content = screw_offer("fastener-co", 1150, 16, "<html/>");
        change(&mut content["spec"]);
        sourcing(hub, "agent-1", content)
    };
    let cases = [
        (sourcing(hub, "mario", screw()), "already exists"),
        (
            sourcing(hub, "agent-1", screw_offer("fastener-co", 1150, 16, "")),
            "capture is empty",
        ),
        (
            offer(&|s| s["item"] = json!({ "catalogue": "missing" })),
            "not found",
        ),
        (
            offer(&|s| s["url"] = json!("fastener-co.example/m5")),
            "https://",
        ),
        (offer(&|s| s["supplier"] = json!(" ")), "empty"),
        (offer(&|s| s["price"]["minor_units"] = json!(0)), "zero"),
        (
            offer(&|s| s["price"]["currency"] = json!("dollars")),
            "three-letter code",
        ),
        (offer(&|s| s["pack"]["value"] = json!(0)), "zero"),
        (
            offer(&|s| s["attributes"]["material"] = json!({ "text": "x".repeat(300) })),
            "maximum length",
        ),
        (
            offer(&|s| s["attributes"]["length"]["unit"] = json!("m".repeat(300))),
            "maximum length",
        ),
        (
            offer(&|s| s["attributes"]["k".repeat(300)] = json!({ "text": "x" })),
            "maximum length",
        ),
        (
            sourcing(
                hub,
                "agent-1",
                json!({ "do": "estimate", "content": {
                    "item": { "catalogue": "m5x16-cap-screw" }, "per": { "value": 1, "unit": "each" }, "cents_ex_gst": 10, "reason": ""
                }}),
            ),
            "empty",
        ),
        (
            sourcing(
                hub,
                "agent-1",
                json!({ "do": "estimate", "content": {
                    "item": { "catalogue": "m5x16-cap-screw" }, "per": { "value": 1, "unit": "each" }, "cents_ex_gst": 0, "reason": "A guess."
                }}),
            ),
            "the estimate is zero",
        ),
        (
            sourcing(
                hub,
                "agent-1",
                json!({ "do": "show", "offer": Digest::of(b"never recorded") }),
            ),
            "not found",
        ),
        (
            sourcing(
                hub,
                "agent-1",
                json!({ "do": "cost", "revision": Digest::of(b"never recorded"), "quantities": [1] }),
            ),
            "not found",
        ),
    ];
    for (result, needle) in &cases {
        refused(result, needle);
    }
    assert_eq!(hub.state(&actor("mario").tenant).unwrap(), before);

    // A number without a unit, or a quantity as text, cannot even be written down.
    assert!(
        serde_json::from_value::<harness_core::sourcing::CatalogueItem>(json!({
            "name": "Bad", "class": "screw", "attributes": { "length": { "value": 16 } }
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<harness_core::sourcing::OfferSpec>(json!({
            "item": { "catalogue": "m5x16-cap-screw" }, "supplier": "x", "url": "https://x",
            "pack": { "value": "about 50", "unit": "each" }
        }))
        .is_err()
    );
}

#[test]
fn sourcing_records_replay_from_the_log_with_who_and_when() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let (live, revision) = {
        let hub = open(dir.path(), &clock);
        let (bracket, revision) = stand(&hub);
        offer_id(sourcing(&hub, "agent-1", bracket_offer(&bracket)));
        clock.store(START + DAY_MS, Ordering::Relaxed);
        let mut longer = screw_offer("fastener-co", 1150, 20, "<html>M5 x 20</html>");
        longer["spec"]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("material");
        let alternate = offer_id(sourcing(&hub, "agent-1", longer));
        ok(sourcing(
            &hub,
            "priya",
            json!({ "do": "approve", "offer": alternate }),
        ));
        let state = hub.state(&actor("mario").tenant).unwrap();
        let record = &state.products.sourcing.offers[&Digest::parse(&alternate).unwrap()];
        assert_eq!(record.recorded_at_ms, START + DAY_MS);
        // The capture is stored and can be read back.
        assert_eq!(
            hub.artifact(&actor("mario").tenant, &record.content.capture)
                .unwrap(),
            b"<html>M5 x 20</html>"
        );
        (state, revision)
    };
    let reopened = open(dir.path(), &clock);
    assert_eq!(reopened.state(&actor("mario").tenant).unwrap(), live);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
    assert_eq!(cost(&reopened, &revision, &[1]).metadata["complete"], true);

    // Another tenant sees none of it.
    let other = Context {
        tenant: TenantId::parse("other").unwrap(),
        ..actor("mario")
    };
    let result = reopened.execute(
        &other,
        Command::Product(ProductCommand::Sourcing(SourcingCommand::ListOffers {
            item: Item::Catalogue(CatalogueId::parse("m5x16-cap-screw").unwrap()),
        })),
    );
    assert_eq!(ok(result).metadata["offers"], json!([]));
}

const SCREW: &str = "M5 x 16 socket head cap screw";

#[test]
fn an_offer_with_no_rate_or_a_pack_in_another_unit_is_left_out_with_its_reason() {
    let w = world();
    let (_, revision) = stand(&w.hub);
    let mut euros = screw_offer("euro-co", 900, 16, "<html>EUR</html>");
    euros["spec"]["price"]["currency"] = json!("EUR");
    offer_id(sourcing(&w.hub, "agent-1", euros));
    let mut by_length = screw_offer("length-co", 900, 16, "<html>per metre</html>");
    by_length["spec"]["pack"] = json!({ "value": 1000, "unit": "mm" });
    offer_id(sourcing(&w.hub, "agent-1", by_length));
    let result = cost(&w.hub, &revision, &[1]);
    let screws = line(&result.metadata["builds"][0], SCREW);
    assert_eq!(screws["basis"], "none");
    assert_eq!(
        screws["missing"],
        "an offer's pack is in mm, not each; no exchange rate is declared for EUR"
    );
}

#[test]
fn an_offer_in_a_currency_that_cannot_have_a_rate_yet_says_so() {
    let w = world();
    let (_, revision) = stand(&w.hub);
    let mut yen = screw_offer("yen-co", 900, 16, "<html>JPY</html>");
    yen["spec"]["price"]["currency"] = json!("JPY");
    offer_id(sourcing(&w.hub, "agent-1", yen));
    let result = cost(&w.hub, &revision, &[1]);
    let screws = line(&result.metadata["builds"][0], SCREW);
    assert_eq!(screws["basis"], "none");
    let missing = screws["missing"].as_str().unwrap();
    assert!(
        missing.contains("no exchange rate can be declared for JPY yet")
            && missing.contains("100 minor units"),
        "{missing}"
    );
}

#[test]
fn a_current_offer_beats_a_cheaper_stale_one() {
    let w = world();
    let (_, revision) = stand(&w.hub);
    offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("cheap-co", 575, 16, "<html>cheap, December</html>"),
    ));
    w.clock.store(START + 30 * DAY_MS, Ordering::Relaxed);
    let dear = offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("dear-co", 2300, 16, "<html>dear, January</html>"),
    ));
    let result = cost(&w.hub, &revision, &[1]);
    let screws = line(&result.metadata["builds"][0], SCREW);
    assert_eq!(screws["source"]["offer"], dear.as_str());
    assert_eq!(screws["stale"], false);
    assert_eq!(screws["to_buy"], amount(2000, 300, 2300));
}

#[test]
fn a_cost_too_large_to_hold_is_refused_not_wrapped() {
    let w = world();
    let (bracket, revision) = stand(&w.hub);
    // One line whose own cost overflows is left out with its reason.
    let mut huge = screw_offer("huge-co", u64::MAX, 16, "<html>huge</html>");
    huge["spec"]["pack"] = json!({ "value": 1, "unit": "each" });
    offer_id(sourcing(&w.hub, "agent-1", huge));
    let result = cost(&w.hub, &revision, &[1]);
    assert_eq!(
        line(&result.metadata["builds"][0], SCREW)["missing"],
        "an offer's cost is too large to hold"
    );
    // Two lines that each fit but whose total does not: the roll-up is refused.
    offer_id(sourcing(
        &w.hub,
        "agent-1",
        screw_offer("big-co", 10_000_000_000_000_000_000, 16, "<html>big</html>"),
    ));
    let mut dear_bracket = bracket_offer(&bracket);
    dear_bracket["spec"]["price"]["minor_units"] = json!(6_000_000_000_000_000_000u64);
    offer_id(sourcing(&w.hub, "agent-1", dear_bracket));
    refused(
        &sourcing(
            &w.hub,
            "agent-1",
            json!({ "do": "cost", "revision": revision, "quantities": [1] }),
        ),
        "too large to hold",
    );
}

/// A policy names at most `MAX_APPROVERS` approvers and `MAX_EXCHANGE_RATES`
/// rates when it is declared. The limits are not checked when its log entry is
/// read back, so a policy written before a limit was tightened still replays.
#[test]
fn a_policy_with_too_many_approvers_or_rates_is_refused_when_planned_but_still_replays() {
    use harness_core::product::ProductEvent;
    use harness_core::sourcing::{SourcingEvent, MAX_APPROVERS, MAX_EXCHANGE_RATES};
    use harness_core::state::TenantState;

    let code = |n: usize| -> String {
        let letter = |k: usize| char::from(b'A' + u8::try_from(k % 26).unwrap());
        [letter(n / 676), letter(n / 26), letter(n)]
            .iter()
            .collect()
    };
    let approvers: Vec<String> = (0..=MAX_APPROVERS).map(|n| format!("person-{n}")).collect();
    let rates: serde_json::Map<String, Value> = (0..=MAX_EXCHANGE_RATES)
        .map(|n| {
            (
                code(n),
                json!({ "nzd_per_unit": "1", "source": "sheet", "as_of": "2026-12-02" }),
            )
        })
        .collect();
    let mut many_approvers = policy();
    many_approvers["content"]["approvers"] = json!(approvers);
    let mut many_rates = policy();
    many_rates["content"]["fx"] = Value::Object(rates);
    for (content, needle, replays) in [
        (many_approvers, "approvers", true),
        (many_rates, "exchange rates", false),
    ] {
        let w = world();
        refused(&sourcing(&w.hub, "mario", content.clone()), needle);
        let dir = tempfile::tempdir().unwrap();
        let events = append_forged(
            dir.path(),
            "mario",
            START,
            vec![ProductEvent::Sourcing {
                record: SourcingEvent::PolicyDeclared {
                    content: serde_json::from_value(content["content"].clone()).unwrap(),
                },
            }],
        );
        let replayed = TenantState::replay(&events);
        if replays {
            assert!(replayed.unwrap().products.sourcing.policy.is_some());
        } else {
            // Only a few currencies can be converted, so this many rates name
            // one that cannot: what a rate means is still checked on replay.
            let error = replayed.unwrap_err().to_string();
            assert!(error.contains("is not a currency"), "{error}");
        }
    }
}

#[test]
fn the_hub_refuses_a_declared_approver_on_a_gateway_call() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let declare = |who: &str| {
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(
                json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": [who] }),
            )
            .unwrap(),
        }))
    };
    // The policy is declared first; a call through the gateway then runs as
    // that approver. The hub, under the tenant lock, refuses it.
    ok(hub.execute(&actor("mario"), declare("mario")));
    let before = seq(&hub);
    let refused = hub.execute_via_gateway(&actor("mario"), declare("anna"));
    assert!(!refused.ok, "{refused:#?}");
    assert_eq!(
        refused.summary,
        "Refused: mario is a declared approver of tenant lightspeed, and named-person identities do not act through the gateway with a staff credential."
    );
    assert!(refused.recovery_hint.is_some());
    assert_eq!(seq(&hub), before);
    // A staff identity that is not an approver may use the gateway, and the
    // approver still decides on the hub directly.
    ok(hub.execute_via_gateway(
        &actor("agent-1"),
        Command::Product(ProductCommand::Sourcing(
            SourcingCommand::AddCatalogueItem {
                item: harness_core::CatalogueId::parse("screw").unwrap(),
                content: serde_json::from_value(
                    json!({ "name": "Screw", "class": "screw", "attributes": {} }),
                )
                .unwrap(),
            },
        )),
    ));
    ok(hub.execute(&actor("mario"), declare("anna")));
}
