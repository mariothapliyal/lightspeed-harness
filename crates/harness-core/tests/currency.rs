//! Evidence counts only while nothing it rests on has changed, failed or
//! been answered against it since: one rule for every gate, matrix, study,
//! view and hint. See "When evidence stops counting" in
//! docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::Ordering;

use harness_core::assembly::AssemblyCommand;
use harness_core::build::{BuildCommand, Source, Status};
use harness_core::gate::{Basis, GateCommand, GateEvent, GateTarget, Level};
use harness_core::ids::{LotId, SerialId};
use harness_core::lots::UnitCommand;
use harness_core::product::{Decimal, Item, ProductCommand, ProductEvent};
use harness_core::sourcing::SourcingCommand;
use harness_core::study::{Reported, StudyCommand};
use harness_core::verification::VerificationCommand;
use harness_core::{
    BuildId, CatalogueId, Command, Context, Digest, Hub, ProductId, StudyId, TenantId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::gates::{
    accept, accept_unchecked_lines, answer, assembly_check, assume, build_one, check,
    flat_requirement, gate, inspect, keys, line, matrix_state, pass, ready_for_pilot, rebuild,
    revise, set, world,
};
use common::*;

fn screw() -> Item {
    Item::Catalogue(CatalogueId::parse("screw").unwrap())
}

/// Two plates, one resting on the other: nothing clashes.
fn stacked(plate: &Digest) -> Value {
    json!([
        { "designator": "P1", "item": { "part_revision": plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom", "placements": [{ "at": [0, 0, 0] }] },
        { "designator": "P2", "item": { "part_revision": plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom", "placements": [{ "at": [0, 0, 10] }] }
    ])
}

fn new_revision(hub: &Hub, lines: Value) -> Digest {
    digest(&ok(revise(hub, None, lines, None)), "product_revision")
}

/// Agrees an interface the plates cannot meet: they have no holes.
fn agree_joint(hub: &Hub) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Assembly(AssemblyCommand::DefineInterface {
            content: serde_json::from_value(
                json!({ "product": "box", "name": "joint", "a": "P1", "b": "P2", "holes": 4 }),
            )
            .unwrap(),
        }),
    ));
}

fn text_of(result: &ToolResult, key: &str) -> String {
    result.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == key)
        .unwrap_or_else(|| panic!("no {key} in {result:#?}"))["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn show(hub: &Hub, revision: &Digest) -> ToolResult {
    ok(gate(
        hub,
        "agent-1",
        GateCommand::Show {
            target: GateTarget::Revision(revision.clone()),
        },
    ))
}

fn matrix(hub: &Hub, revision: &Digest) -> ToolResult {
    ok(verify(
        hub,
        "agent-1",
        VerificationCommand::Matrix {
            revision: revision.clone(),
        },
    ))
}

fn run_checks(hub: &Hub, revision: &Digest) -> ToolResult {
    ok(verify(
        hub,
        "agent-1",
        VerificationCommand::RunChecks {
            revision: revision.clone(),
        },
    ))
}

#[test]
fn a_level_whose_evidence_failed_since_stops_the_next_gate_and_gate_show_says_so() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = new_revision(hub, stacked(&f.plate));
    let flat = require(hub, flat_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    ok(assembly_check(hub, &first));
    ok(pass(hub, "mario", &first, Level::Prototype));
    let row = show(hub, &first).metadata["revisions"][0].clone();
    assert_eq!(row["holds"], "prototype");
    assert_eq!(row["stands_at"], "prototype");

    // The interface is agreed after the pass, and the parts do not meet it.
    agree_joint(hub);
    let outdated = show(hub, &first);
    assert!(
        outdated.findings[0].contains("passed prototype but would not pass it now"),
        "{outdated:#?}"
    );
    ok(assembly_check(hub, &first));
    let unit = build_one(
        hub,
        "unit-1",
        &first,
        &[(Item::PartRevision(f.plate.clone()), &f.plate_offer)],
    );
    inspect(hub, &flat, &first, &unit, true);
    let pilot = check(hub, &first, Level::Pilot);
    assert_eq!(keys(&pilot, "missing"), set(&["level:prototype:lapsed"]));
    assert!(text_of(&pilot, "level:prototype:lapsed").contains("interface:joint is failed"));
    assert_eq!(pilot.metadata["missing"][0]["acceptable"], false);
    refused(
        &pass(hub, "mario", &first, Level::Pilot),
        "level:prototype:lapsed",
    );

    // A design that no longer rebuilds takes concept back, and with it prototype.
    w.drift.store(true, Ordering::Relaxed);
    rebuild(hub, &f.submission);
    let shown = show(hub, &first);
    let row = &shown.metadata["revisions"][0];
    assert_eq!(row["holds"], "prototype", "what was passed stays readable");
    assert_eq!(row["stands_at"], Value::Null);
    assert_eq!(row["levels"][0]["stands"], false);
    assert_eq!(
        row["levels"][0]["lapsed_because"][0]["key"],
        format!("submission:{}:rebuild_differs", f.submission)
    );
    assert_eq!(shown.findings.len(), 2, "{shown:#?}");

    // Put right, concept holds again with no second pass.
    w.drift.store(false, Ordering::Relaxed);
    rebuild(hub, &f.submission);
    assert_eq!(
        show(hub, &first).metadata["revisions"][0]["stands_at"],
        "concept"
    );
    hub.verify(&actor("mario").tenant).unwrap();
}

/// A frame that holds one plate and the box as a sub-assembly.
fn frame_over(hub: &Hub, f: &BoxFixture, child: &Digest) -> Digest {
    let frame = ProductId::parse("frame").unwrap();
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: frame.clone(),
            name: "Frame".into(),
        },
    ));
    digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Revise {
                product: frame,
                parent: None,
                change: None,
                lines: serde_json::from_value(json!([
                    { "designator": "P1", "item": { "part_revision": f.plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom", "placements": [{ "at": [0, 0, 0] }] },
                    { "designator": "S1", "item": { "product_revision": child }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    )
}

#[test]
fn an_assumption_under_a_sub_assembly_stops_every_gate_of_the_product_that_holds_it() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let child = new_revision(hub, lines(&f.plate, 4));
    let wall = assume(hub, "Is the wall timber?", &child);
    let parent = frame_over(hub, &f, &child);
    let few = require(
        hub,
        json!({ "product": "frame", "statement": "At most 10 items.", "source": "Brief",
                "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 10 } }),
    );
    let open = format!("assumption:{wall}:open");
    let concept = check(hub, &parent, Level::Concept);
    assert_eq!(keys(&concept, "missing"), set(&[&open]));
    assert!(text_of(&concept, &open).starts_with("Its sub-assembly box rests on"));
    refused(&pass(hub, "mario", &parent, Level::Concept), &open);

    // The matrix lists it, and a hub result rests on it.
    let ran = run_checks(hub, &parent);
    assert_eq!(ran.metadata["passed"], true);
    let read = matrix(hub, &parent);
    assert_eq!(read.metadata["all_verified"], false);
    assert_eq!(
        read.metadata["open_assumptions"][0]["assumption"],
        json!(wall)
    );

    // Confirmed, the gate opens. Answered differently, it would have shut.
    answer(hub, &wall, None);
    ok(pass(hub, "mario", &parent, Level::Concept));
    let indoors = assume(hub, "Is it used indoors?", &child);
    let lapsed = check(hub, &parent, Level::Prototype);
    assert!(keys(&lapsed, "missing").contains(&format!("assumption:{indoors}:open")));
    let answered = ok(verify(
        hub,
        "mario",
        VerificationCommand::AnswerAssumption {
            assumption: indoors.clone(),
            answer: Some("No, outdoors.".into()),
        },
    ));
    assert_eq!(
        answered.metadata["holders_of_stale_revisions"],
        json!([parent])
    );
    for level in [Level::Concept, Level::Prototype, Level::Production] {
        assert!(
            keys(&check(hub, &parent, level), "missing")
                .contains(&format!("assumption:{indoors}:answered_differently")),
            "{level:?}"
        );
    }
    assert_eq!(matrix_state(hub, &parent, &few), "stale");
    assert!(show(hub, &parent).findings[0].contains("Its sub-assembly box"));

    // A study does not rank it.
    let study = StudyId::parse("s1").unwrap();
    ok(product(
        hub,
        "mario",
        ProductCommand::Study(StudyCommand::Open {
            study: study.clone(),
            content: serde_json::from_value(json!({
                "product": "frame", "question": "Which?", "fixed": [few],
                "measures": [{ "measure": "distinct_items", "better": "lower" }],
                "budget": { "max_candidates": 5, "wall_minutes": 60 }
            }))
            .unwrap(),
        }),
    ));
    let added = ok(product(
        hub,
        "agent-1",
        ProductCommand::Study(StudyCommand::AddCandidate {
            study,
            revision: parent,
            spend: Reported::default(),
            note: None,
        }),
    ));
    assert_eq!(added.metadata["ranked"], false);
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_result_that_names_an_open_assumption_does_not_pass_pilot() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, _) = ready_for_pilot(hub, &f);
    let load = require(
        hub,
        json!({ "product": "box", "statement": "Holds 200 N.", "source": "Brief", "method": "test" }),
    );
    let calibrated = digest(
        &ok(verify(
            hub,
            "agent-1",
            VerificationCommand::RecordAssumption {
                content: serde_json::from_value(json!({
                    "product": "box", "question": "Is the load cell calibrated?", "assumed": "Yes."
                }))
                .unwrap(),
                revisions: vec![],
            },
        )),
        "assumption",
    );
    let data = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: b"load test".to_vec(),
            media_type: "text/csv".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    ok(verify(
        hub,
        "agent-1",
        VerificationCommand::RecordResult {
            content: serde_json::from_value(json!({
                "requirement": load, "product_revision": first, "passed": true,
                "finding": "Held 240 N.", "build": "unit-1", "artifact": data,
                "assumptions": [calibrated]
            }))
            .unwrap(),
        },
    ));
    let open = format!("assumption:{calibrated}:open");
    let pilot = check(hub, &first, Level::Pilot);
    assert_eq!(keys(&pilot, "missing"), set(&[&open]));
    assert!(text_of(&pilot, &open).starts_with("A result it relies on rests on"));
    refused(&pass(hub, "mario", &first, Level::Pilot), &open);
    let read = matrix(hub, &first);
    assert_eq!(read.metadata["all_verified"], false);
    assert_eq!(
        read.metadata["open_assumptions"][0]["assumption"],
        json!(calibrated)
    );

    answer(hub, &calibrated, None);
    let passed = ok(pass(hub, "mario", &first, Level::Pilot));
    assert_eq!(passed.metadata["basis"]["rules"], 1);
    assert_eq!(
        passed.metadata["basis"]["measured_builds"],
        json!(["unit-1"])
    );
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn an_assembly_check_from_before_an_interface_changed_decides_nothing_and_the_hint_mends_it() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = new_revision(hub, stacked(&f.plate));
    let clash = require(
        hub,
        json!({ "product": "box", "statement": "Nothing clashes.", "source": "Brief",
                "method": "analysis", "check": { "check": "no_interference" } }),
    );
    ok(assembly_check(hub, &first));
    assert_eq!(run_checks(hub, &first).metadata["passed"], true);
    assert_eq!(matrix_state(hub, &first, &clash), "verified_by_analysis");
    agree_joint(hub);

    // The check would only read the same assembly check again, so it says
    // what mends it, and a study keeps the candidate unranked.
    let ran = run_checks(hub, &first);
    assert_eq!(ran.metadata["passed"], false);
    assert_eq!(ran.metadata["checks"][0]["outcome"], "uncertain");
    let read = matrix(hub, &first);
    let reason = read.metadata["requirements"][0]["reason"].as_str().unwrap();
    assert!(
        reason.contains("run assembly.check, then verification.check"),
        "{reason}"
    );
    assert!(!reason.contains("old revision"), "{reason}");
    let study = StudyId::parse("s1").unwrap();
    ok(product(
        hub,
        "mario",
        ProductCommand::Study(StudyCommand::Open {
            study: study.clone(),
            content: serde_json::from_value(json!({
                "product": "box", "question": "Which?", "fixed": [clash],
                "measures": [{ "measure": "mass", "better": "lower" }],
                "budget": { "max_candidates": 5, "wall_minutes": 60 }
            }))
            .unwrap(),
        }),
    ));
    let added = ok(product(
        hub,
        "agent-1",
        ProductCommand::Study(StudyCommand::AddCandidate {
            study,
            revision: first.clone(),
            spend: Reported::default(),
            note: None,
        }),
    ));
    assert_eq!(added.metadata["ranked"], false);
    assert_eq!(added.findings.len(), 2, "{added:#?}");

    // Following the hint does mend it.
    ok(assembly_check(hub, &first));
    run_checks(hub, &first);
    assert_eq!(matrix_state(hub, &first, &clash), "verified_by_analysis");
}

/// Builds `name` with a bought plate in place of the designed one. With
/// `measure_first`, the unit is measured before the substitution.
fn substituted_unit(
    w: &common::gates::World,
    f: &BoxFixture,
    first: &Digest,
    name: &str,
    measure_first: Option<&Digest>,
) -> BuildId {
    let hub = &w.hub;
    let plate = Item::PartRevision(f.plate.clone());
    let build = id(name);
    let run = |command| ok(product(hub, "mario", ProductCommand::Build(command)));
    run(BuildCommand::Start {
        build: build.clone(),
        revision: first.clone(),
        quantity: 1,
    });
    if let Some(requirement) = measure_first {
        inspect(hub, requirement, first, &build, true);
        w.clock.fetch_add(1, Ordering::Relaxed);
    }
    run(BuildCommand::Substitute {
        build: build.clone(),
        line: line(plate.clone()),
        with: Item::Catalogue(CatalogueId::parse("bought-plate").unwrap()),
        reason: "A flatter plate was on the shelf.".into(),
    });
    for item in [plate, screw()] {
        run(BuildCommand::SetStatus {
            build: build.clone(),
            line: line(item),
            status: Status::Received,
            source: Some(Source::Stock {
                note: "Shelf 2.".into(),
            }),
        });
    }
    run(BuildCommand::Finish {
        build: build.clone(),
    });
    build
}

/// A revision at `prototype` with a flatness requirement.
fn at_prototype(hub: &Hub, f: &BoxFixture) -> (Digest, Digest) {
    catalogue(
        hub,
        "bought-plate",
        json!({ "name": "Bought plate", "class": "plate", "attributes": {} }),
    );
    let first = new_revision(hub, lines(&f.plate, 4));
    let flat = require(hub, flat_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    ok(assembly_check(hub, &first));
    accept_unchecked_lines(hub, &first);
    ok(pass(hub, "mario", &first, Level::Prototype));
    (first, flat)
}

#[test]
fn pilot_says_when_the_unit_measured_was_not_built_as_designed_and_when_another_unit_failed() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, flat) = at_prototype(hub, &f);
    // The unit built as designed fails; one with another plate in it passes.
    let designed = build_one(
        hub,
        "unit-1",
        &first,
        &[
            (Item::PartRevision(f.plate.clone()), &f.plate_offer),
            (screw(), &f.screw_offer),
        ],
    );
    inspect(hub, &flat, &first, &designed, false);
    let other = substituted_unit(&w, &f, &first, "unit-2", None);
    inspect(hub, &flat, &first, &other, true);

    let pilot = check(hub, &first, Level::Pilot);
    let failed_on = format!("requirement:{flat}:failed_on:unit-1");
    let missing = keys(&pilot, "missing");
    let substituted = missing
        .iter()
        .find(|key| key.starts_with("build:unit-2:substituted:"))
        .unwrap_or_else(|| panic!("{pilot:#?}"))
        .clone();
    assert_eq!(missing, set(&[&failed_on, &substituted]));
    assert_eq!(pilot.metadata["basis"]["build"], "unit-1");
    refused(&pass(hub, "mario", &first, Level::Pilot), &failed_on);
    // A named person may accept each, seeing what it is.
    for key in [&failed_on, &substituted] {
        ok(accept(hub, "mario", &first, Level::Pilot, key));
    }
    ok(pass(hub, "mario", &first, Level::Pilot));

    // Measured again on the same unit, the failure is replaced.
    inspect(hub, &flat, &first, &designed, true);
    assert!(!keys(&check(hub, &first, Level::Pilot), "missing").contains(&failed_on));
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_measurement_does_not_count_once_its_unit_was_changed() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, flat) = at_prototype(hub, &f);
    let unit = substituted_unit(&w, &f, &first, "unit-1", Some(&flat));
    let stale = format!("requirement:{flat}:stale");
    let pilot = check(hub, &first, Level::Pilot);
    assert!(keys(&pilot, "missing").contains(&stale), "{pilot:#?}");
    assert!(text_of(&pilot, &stale).contains("was substituted after it was measured"));
    assert_eq!(matrix_state(hub, &first, &flat), "stale");
    // Measuring the unit as it is now counts.
    inspect(hub, &flat, &first, &unit, true);
    assert_eq!(matrix_state(hub, &first, &flat), "verified_by_measurement");
}

#[test]
fn a_measurement_does_not_count_once_a_part_was_taken_out_of_its_unit() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, flat) = at_prototype(hub, &f);
    let plate = Item::PartRevision(f.plate.clone());
    let build = id("unit-1");
    let run = |command| ok(product(hub, "mario", ProductCommand::Build(command)));
    let units = |command| run(BuildCommand::Units(command));
    let lot = |text: &str| LotId::parse(text).unwrap();
    let missing = || keys(&check(hub, &first, Level::Pilot), "missing");
    let unit = SerialId::parse("sn-1").unwrap();
    let one: Decimal = serde_json::from_value(json!(1)).unwrap();
    let receive = |item: &Item, from: &str, reason: Option<&str>| {
        units(UnitCommand::Receive {
            build: build.clone(),
            line: line(item.clone()),
            quantity: if item == &plate {
                one
            } else {
                serde_json::from_value(json!(4)).unwrap()
            },
            lot: lot(from),
            source: Source::Stock {
                note: "Shelf 2.".into(),
            },
            reason: reason.map(str::to_owned),
        })
    };
    let correct = |install, taken_out, with: &str| {
        units(UnitCommand::CorrectInstall {
            build: build.clone(),
            line: line(plate.clone()),
            install,
            reason: "Scratched.".into(),
            taken_out,
            unit: None,
            lot: Some(lot(with)),
            quantity: None,
        })
    };
    run(BuildCommand::Start {
        build: build.clone(),
        revision: first.clone(),
        quantity: 1,
    });
    units(UnitCommand::AssignSerials {
        build: build.clone(),
        serials: vec![unit.clone()],
    });
    receive(&plate, "p1", None);
    receive(&screw(), "s1", None);
    units(UnitCommand::Install {
        build: build.clone(),
        line: line(plate.clone()),
        unit,
        lot: lot("p1"),
        quantity: one,
    });
    run(BuildCommand::Finish {
        build: build.clone(),
    });
    inspect(hub, &flat, &first, &build, true);
    assert_eq!(matrix_state(hub, &first, &flat), "verified_by_measurement");
    w.clock.fetch_add(1, Ordering::Relaxed);

    // A lot written down wrong changes the record, not the unit.
    receive(&plate, "p2", Some("A spare."));
    correct(0, false, "p2");
    assert_eq!(matrix_state(hub, &first, &flat), "verified_by_measurement");
    // Another plate in the unit does.
    receive(&plate, "p3", Some("A replacement."));
    correct(1, true, "p3");
    let stale = format!("requirement:{flat}:stale");
    let pilot = check(hub, &first, Level::Pilot);
    assert_eq!(keys(&pilot, "missing"), set(&[&stale]));
    let said = text_of(&pilot, &stale);
    assert!(
        said.contains("unit sn-1 of build unit-1 held on line")
            && said.contains("from lot p2, was taken out after it was measured")
            && said.contains("measure the unit as it is now"),
        "{said}"
    );
    refused(&pass(hub, "mario", &first, Level::Pilot), &stale);
    inspect(hub, &flat, &first, &build, true);
    assert_eq!(missing(), set(&[]));

    // Nor does a finished build count whose screws turn out never to have come.
    units(UnitCommand::CorrectDelivery {
        build: build.clone(),
        line: line(screw()),
        delivery: 0,
        reason: "Never came.".into(),
        quantity: None,
        lot: None,
        source: None,
    });
    let short = check(hub, &first, Level::Pilot);
    assert_eq!(
        keys(&short, "missing"),
        set(&["build:none_finished", "build:unit-1:short"])
    );
    assert!(text_of(&short, "build:none_finished").contains("in build unit-1, line"));
    receive(&screw(), "s2", Some("They came later."));
    ok(pass(hub, "mario", &first, Level::Pilot));
    hub.verify(&actor("mario").tenant).unwrap();
}

/// The shop declares its price book again, with this density for 6061-T6 and
/// this price of a set-up.
fn price_book(hub: &Hub, density: f64, setup_cents: u64) {
    ok(hub.execute(
        &Context {
            tenant: TenantId::parse("shop").unwrap(),
            ..actor("mario")
        },
        Command::DeclarePriceBook {
            content: serde_json::from_value(json!({
                "materials": { "6061-T6": { "density_kg_m3": density, "price_per_kg_cents": 1000, "removal_rate_mm3_min": 5000.0 } },
                "machine_rate_cents_per_hour": { "mill": 6000 }, "setup_cents": setup_cents, "per_hole_minutes": 0.25,
                "stock_allowance_mm_per_side": 1.0, "gst_basis_points": 1500, "validity_days": 2
            }))
            .unwrap(),
        },
    ));
}

/// The level the revision still stands at, by `gate.show`.
fn stands_at(hub: &Hub, revision: &Digest) -> Value {
    show(hub, revision).metadata["revisions"][0]["stands_at"].clone()
}

#[test]
fn a_price_takes_no_level_back_and_production_judges_a_limit_that_no_longer_holds() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, cost) = ready_for_pilot(hub, &f);
    ok(pass(hub, "mario", &first, Level::Pilot));
    let failed = format!("requirement:{cost}:failed");
    let production = || keys(&check(hub, &first, Level::Production), "missing");
    let before = production();
    assert!(!before.contains(&failed));
    let plate_at = |cents: u64| {
        offer(
            hub,
            json!({
                "item": { "part_revision": f.plate }, "supplier": "cnc-co", "url": "https://example.com/plate",
                "price": { "minor_units": cents, "currency": "NZD", "gst": "excluded" },
                "pack": { "value": 1, "unit": "each" }, "lead_time_days": 10
            }),
            &format!("<html>plate at {cents}</html>"),
        )
    };
    let reject = |offer: &Digest| {
        ok(product(
            hub,
            "mario",
            ProductCommand::Sourcing(SourcingCommand::RejectOffer {
                offer: offer.clone(),
                reason: "Withdrawn by the supplier.".into(),
            }),
        ))
    };

    // A cheaper plate, and the check run again as the matrix says: another
    // result than the one a person accepted, and pilot still stands.
    let cheaper = plate_at(4000);
    assert_eq!(matrix_state(hub, &first, &cost), "stale");
    run_checks(hub, &first);
    assert_eq!(stands_at(hub, &first), "pilot");
    assert_eq!(production(), before);

    // Dearer than the limit: pilot stands, and production says so.
    plate_at(20_000);
    reject(&cheaper);
    reject(&f.plate_offer);
    assert_eq!(run_checks(hub, &first).metadata["passed"], false);
    assert_eq!(stands_at(hub, &first), "pilot");
    let missing = production();
    assert!(
        missing.contains(&failed) && !missing.contains("level:pilot:lapsed"),
        "{missing:?}"
    );
    refused(&pass(hub, "mario", &first, Level::Production), &failed);

    // A limit agreed since the pass is not a price that moved: pilot waits
    // for its result, and for a person to take an analysis for it.
    let soon = require(
        hub,
        json!({ "product": "box", "statement": "It is here in thirty days.", "source": "Brief",
                "method": "analysis", "check": { "check": "lead_time_at_most", "build_quantity": 1, "days": 30 } }),
    );
    assert_eq!(stands_at(hub, &first), "prototype");
    run_checks(hub, &first);
    assert_eq!(stands_at(hub, &first), "prototype");
    let not_measured = format!("requirement:{soon}:not_measured");
    ok(accept(hub, "mario", &first, Level::Pilot, &not_measured));
    assert_eq!(stands_at(hub, &first), "pilot");
    plate_at(19_000);
    run_checks(hub, &first);
    assert_eq!(stands_at(hub, &first), "pilot");
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn an_assembly_check_run_again_that_says_the_same_changes_nothing() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, _) = ready_for_pilot(hub, &f);
    let light = require(
        hub,
        json!({ "product": "box", "statement": "Weighs at most 200 g.", "source": "Brief",
                "method": "analysis", "check": { "check": "mass_at_most", "grams": 200 } }),
    );
    run_checks(hub, &first);
    let not_measured = format!("requirement:{light}:not_measured");
    ok(accept(hub, "mario", &first, Level::Pilot, &not_measured));
    ok(pass(hub, "mario", &first, Level::Pilot));

    // Another set-up price: the check is recorded anew, in the same words.
    price_book(hub, 2700.0, 999);
    ok(assembly_check(hub, &first));
    let checks = |hub: &Hub| {
        let state = hub.state(&actor("mario").tenant).unwrap();
        state.products.assembly.checks.clone()
    };
    let recorded = checks(hub);
    assert_ne!(recorded[0].content, recorded[1].content);
    assert_eq!(matrix_state(hub, &first, &light), "verified_by_analysis");
    assert_eq!(stands_at(hub, &first), "pilot");
    // So does the hub check that reads it.
    run_checks(hub, &first);
    assert_eq!(stands_at(hub, &first), "pilot");
    assert_eq!(check(hub, &first, Level::Pilot).metadata["passed"], true);

    // Another density gives another mass: it says something else.
    price_book(hub, 2800.0, 999);
    ok(assembly_check(hub, &first));
    assert_eq!(matrix_state(hub, &first, &light), "stale");
    assert_eq!(stands_at(hub, &first), "prototype");
    run_checks(hub, &first);
    let pilot = check(hub, &first, Level::Pilot);
    assert_eq!(keys(&pilot, "missing"), set(&[&not_measured]));
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn a_pass_recorded_under_the_first_gate_rules_still_reads_and_says_it_no_longer_stands() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let child = new_revision(hub, lines(&f.plate, 4));
    let wall = assume(hub, "Is the wall timber?", &child);
    let parent = frame_over(hub, &f, &child);
    let few = require(
        hub,
        json!({ "product": "frame", "statement": "At most 10 items.", "source": "Brief",
                "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 10 } }),
    );
    // As an earlier build wrote it: it did not look into the sub-assembly.
    let old = Basis {
        as_of_ms: START,
        requirements: vec![few],
        submissions: vec![f.submission.clone()],
        ..Basis::default()
    };
    let stored = serde_json::to_value(&old).unwrap();
    assert!(stored.get("rules").is_none() && stored.get("measured_builds").is_none());
    let record = |basis: Basis| ProductEvent::Gate {
        record: GateEvent::Passed {
            product_revision: parent.clone(),
            level: Level::Concept,
            approver: actor("mario").actor,
            basis: Box::new(basis),
        },
    };
    let before = honest(w.root.path());
    // The same pass under the rules of now does not read, nor one from a
    // hub newer than this one.
    for (rules, says) in [
        (1, format!("assumption:{wall}:open")),
        (99, "gate rules 99".into()),
    ] {
        let error = harness_core::state::TenantState::replay(&forged(
            w.root.path(),
            &before,
            "mario",
            START,
            vec![record(Basis {
                rules,
                ..old.clone()
            })],
        ))
        .unwrap_err()
        .to_string();
        assert!(error.contains(&says), "{error}");
    }

    let w = world();
    let f = box_fixture(&w.hub);
    let child = new_revision(&w.hub, lines(&f.plate, 4));
    assume(&w.hub, "Is the wall timber?", &child);
    frame_over(&w.hub, &f, &child);
    require(
        &w.hub,
        json!({ "product": "frame", "statement": "At most 10 items.", "source": "Brief",
                "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 10 } }),
    );
    forge(w.root.path(), "mario", record(old)).unwrap();
    let hub = common::gates::open(w.root.path(), &w.clock, &w.drift);
    hub.verify(&actor("mario").tenant).unwrap();
    let shown = show(&hub, &parent);
    let row = &shown.metadata["revisions"][0];
    assert_eq!(row["holds"], "concept");
    assert_eq!(row["stands_at"], Value::Null);
    assert_eq!(
        row["levels"][0]["lapsed_because"][0]["key"],
        format!("assumption:{wall}:open")
    );
}

#[test]
fn a_requirement_withdrawn_after_it_failed_does_not_let_pilot_pass_in_silence() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, flat) = at_prototype(hub, &f);
    let clean = build_one(
        hub,
        "unit-1",
        &first,
        &[
            (Item::PartRevision(f.plate.clone()), &f.plate_offer),
            (screw(), &f.screw_offer),
        ],
    );
    inspect(hub, &flat, &first, &clean, false);
    ok(verify(
        hub,
        "mario",
        VerificationCommand::WithdrawRequirement {
            requirement: flat.clone(),
            reason: "Too hard.".into(),
        },
    ));
    // It was the product's only requirement, so concept no longer stands.
    let unmet = format!("requirement:{flat}:withdrawn_unmet");
    let pilot = check(hub, &first, Level::Pilot);
    assert_eq!(
        keys(&pilot, "missing"),
        set(&["level:prototype:lapsed", &unmet])
    );
    assert!(text_of(&pilot, "level:prototype:lapsed").contains("no confirmed requirement"));
    let said = text_of(&pilot, &unmet);
    assert!(
        said.contains("withdrawn by mario (Too hard.)") && said.contains("a failure"),
        "{said}"
    );
    assert!(!pass(hub, "mario", &first, Level::Pilot).ok);

    // Another requirement does not hide it; a named person may accept it.
    require(
        hub,
        json!({ "product": "box", "statement": "The plate is painted.", "source": "Brief", "method": "inspection" }),
    );
    assert!(keys(&check(hub, &first, Level::Pilot), "missing").contains(&unmet));
    ok(accept(hub, "mario", &first, Level::Pilot, &unmet));
    assert!(!keys(&check(hub, &first, Level::Pilot), "missing").contains(&unmet));

    // Added again, the failure it was withdrawn over still counts.
    let again = ok(verify(
        hub,
        "agent-1",
        VerificationCommand::AddRequirement {
            content: serde_json::from_value(flat_requirement()).unwrap(),
        },
    ));
    assert!(
        again.findings[0].contains("withdrawn by mario"),
        "{again:#?}"
    );
    ok(verify(
        hub,
        "mario",
        VerificationCommand::ConfirmRequirement {
            requirement: flat.clone(),
        },
    ));
    assert!(keys(&check(hub, &first, Level::Pilot), "missing")
        .contains(&format!("requirement:{flat}:failed")));
    refused(
        &verify(
            hub,
            "agent-1",
            VerificationCommand::AddRequirement {
                content: serde_json::from_value(flat_requirement()).unwrap(),
            },
        ),
        "already exists",
    );
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn an_uncertain_hub_result_blocks_pilot_and_nobody_may_accept_it() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    // Made in house, so no offer says how long the plate takes.
    let mut made = lines(&f.plate, 4);
    for line in made.as_array_mut().unwrap() {
        if line["item"]["part_revision"].is_string() {
            line["route"] = json!("make");
        }
    }
    let revision = new_revision(hub, made);
    let soon = require(
        hub,
        json!({ "product": "box", "statement": "It is here in ten days.", "source": "Brief",
                "method": "analysis", "check": { "check": "lead_time_at_most", "build_quantity": 1, "days": 10 } }),
    );
    run_checks(hub, &revision);
    let pilot = check(hub, &revision, Level::Pilot);
    let key = format!("requirement:{soon}:uncertain");
    let found = pilot.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == key)
        .unwrap_or_else(|| panic!("{pilot:#?}"));
    assert_eq!(found["acceptable"], false);
    refused(
        &accept(hub, "mario", &revision, Level::Pilot, &key),
        "it has to be put right",
    );
}
