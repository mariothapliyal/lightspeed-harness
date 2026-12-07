//! Product development step 9 proof: maturity gates and change impact.
//!
//! A gate refuses with an open assumption or stale evidence, and lists what
//! is missing; levels pass in order and belong to one exact revision; a
//! change marks exactly the dependent evidence stale, compared here with a
//! hand calculation. The design and assembly workers are stand-ins. See
//! docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::assembly::AssemblyCommand;
use harness_core::build::{BuildCommand, LineRef, Source, Status};
use harness_core::design::{DesignCommand, DesignWorker, RebuildInput, WorkerId};
use harness_core::event::{EventKind, FsEventLog};
use harness_core::exchange::{self, Format};
use harness_core::gate::{
    AcceptanceContent, Basis, ChangeRequest, GateCommand, GateEvent, GateTarget, Level,
};
use harness_core::product::{Item, ProductCommand, ProductEvent};
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::study::{Reported, StudyCommand};
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, BuildId, CatalogueId, Command, Context, Digest, Error, Hub, PartId, ProductId, Role,
    StudyId, TenantId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::*;

const DAY: u64 = 86_400_000;

/// Builds one plate. When `drift` is set, the bytes differ, as an
/// unrepeatable script's would.
struct Designer {
    drift: Arc<AtomicBool>,
}

impl DesignWorker for Designer {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "plate-stand-in".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn rebuild(&self, _input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        let mut bytes = serde_json::to_vec(&json!({ "size": [100.0, 60.0, 10.0] })).unwrap();
        if self.drift.load(Ordering::Relaxed) {
            bytes.push(b' ');
        }
        Ok(BTreeMap::from([("plate".to_owned(), bytes)]))
    }
}

struct World {
    hub: Hub,
    clock: Arc<AtomicU64>,
    drift: Arc<AtomicBool>,
    root: tempfile::TempDir,
}

fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let drift = Arc::new(AtomicBool::new(false));
    let hub = open(root.path(), &clock, &drift);
    World {
        hub,
        clock,
        drift,
        root,
    }
}

fn open(root: &Path, clock: &Arc<AtomicU64>, drift: &Arc<AtomicBool>) -> Hub {
    Hub::with_clock(root, Box::new(ControlledClock(Arc::clone(clock))))
        .with_shop(TenantId::parse("shop").unwrap())
        .with_assembly_worker(Box::new(Boxes))
        .with_design_worker(Box::new(Designer {
            drift: Arc::clone(drift),
        }))
}

fn gate(hub: &Hub, who: &str, command: GateCommand) -> ToolResult {
    product(hub, who, ProductCommand::Gate(command))
}

fn check(hub: &Hub, revision: &Digest, level: Level) -> ToolResult {
    ok(gate(
        hub,
        "agent-1",
        GateCommand::Check {
            revision: revision.clone(),
            level,
        },
    ))
}

fn pass(hub: &Hub, who: &str, revision: &Digest, level: Level) -> ToolResult {
    gate(
        hub,
        who,
        GateCommand::Pass {
            revision: revision.clone(),
            level,
        },
    )
}

fn accept(hub: &Hub, who: &str, revision: &Digest, level: Level, key: &str) -> ToolResult {
    gate(
        hub,
        who,
        GateCommand::Accept {
            revision: revision.clone(),
            level,
            key: key.to_owned(),
            reason: "The cost is checked by analysis from offers; a unit cannot measure it."
                .to_owned(),
        },
    )
}

/// The two findings an assembly check gives for a line the hub cannot open,
/// such as the catalogue screws of the fixture.
const UNCHECKED_LINES: [&str; 2] = [
    "assembly:completeness:uncertain",
    "assembly:interference:uncertain",
];

/// A named person accepts that the hub could not check the bought lines.
fn accept_unchecked_lines(hub: &Hub, revision: &Digest) {
    for key in UNCHECKED_LINES {
        ok(accept(hub, "mario", revision, Level::Prototype, key));
    }
}

fn keys(result: &ToolResult, which: &str) -> BTreeSet<String> {
    result.metadata[which]
        .as_array()
        .unwrap()
        .iter()
        .map(|condition| condition["key"].as_str().unwrap().to_owned())
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn revise(
    hub: &Hub,
    parent: Option<&Digest>,
    lines: Value,
    change: Option<ChangeRequest>,
) -> ToolResult {
    product(
        hub,
        "agent-1",
        ProductCommand::Revise {
            product: box_id(),
            parent: parent.cloned(),
            lines: serde_json::from_value(lines).unwrap(),
            change,
        },
    )
}

fn cost_requirement() -> Value {
    json!({ "product": "box", "statement": "Costs at most $100.00 ex GST to buy one.", "source": "Brief",
            "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 10000 } })
}

fn flat_requirement() -> Value {
    json!({ "product": "box", "statement": "The plate is flat within 0.1 mm.", "source": "Brief", "method": "inspection" })
}

fn assume(hub: &Hub, question: &str, revision: &Digest) -> Digest {
    digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Verify(VerificationCommand::RecordAssumption {
                content: serde_json::from_value(
                    json!({ "product": "box", "question": question, "assumed": "Yes." }),
                )
                .unwrap(),
                revisions: vec![revision.clone()],
            }),
        )),
        "assumption",
    )
}

fn answer(hub: &Hub, assumption: &Digest, answer: Option<&str>) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::AnswerAssumption {
            assumption: assumption.clone(),
            answer: answer.map(str::to_owned),
        }),
    ));
}

fn rebuild(hub: &Hub, submission: &Digest) -> ToolResult {
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Design(DesignCommand::Rebuild {
            submission: submission.clone(),
        }),
    ))
}

fn assembly_check(hub: &Hub, revision: &Digest) -> ToolResult {
    product(
        hub,
        "agent-1",
        ProductCommand::Assembly(AssemblyCommand::Check {
            revision: revision.clone(),
        }),
    )
}

fn line(item: Item) -> LineRef {
    LineRef {
        item,
        unit: None,
        route: None,
    }
}

/// Builds one unit of a revision, every line received against an offer.
fn build_one(hub: &Hub, id: &str, revision: &Digest, offers: &[(Item, &Digest)]) -> BuildId {
    let build = BuildId::parse(id).unwrap();
    ok(product(
        hub,
        "mario",
        ProductCommand::Build(BuildCommand::Start {
            build: build.clone(),
            revision: revision.clone(),
            quantity: 1,
        }),
    ));
    for (item, offer) in offers {
        ok(product(
            hub,
            "mario",
            ProductCommand::Build(BuildCommand::SetStatus {
                build: build.clone(),
                line: line(item.clone()),
                status: Status::Received,
                source: Some(Source::Offer {
                    offer: (*offer).clone(),
                    order_reference: None,
                }),
            }),
        ));
    }
    ok(product(
        hub,
        "mario",
        ProductCommand::Build(BuildCommand::Finish {
            build: build.clone(),
        }),
    ));
    build
}

fn inspect(hub: &Hub, requirement: &Digest, revision: &Digest, build: &BuildId, passed: bool) {
    let data = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: format!("flatness of {build}: passed {passed}").into_bytes(),
            media_type: "text/csv".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RecordResult {
            content: serde_json::from_value(json!({
                "requirement": requirement, "product_revision": revision, "passed": passed,
                "finding": if passed { "0.04 mm across the face." } else { "0.30 mm across the face." },
                "build": build, "artifact": data
            }))
            .unwrap(),
        }),
    ));
}

#[test]
fn each_level_lists_what_is_missing_refuses_until_it_holds_and_passes_in_order() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    let plate = Item::PartRevision(f.plate.clone());
    let screw = Item::Catalogue(CatalogueId::parse("screw").unwrap());

    // Concept: no confirmed requirement. The rebuilt plate is met, and says how.
    let concept = check(hub, &first, Level::Concept);
    assert_eq!(concept.metadata["passed"], false);
    assert_eq!(
        keys(&concept, "missing"),
        set(&["requirements:none_confirmed"])
    );
    assert!(keys(&concept, "met").contains(&format!("submission:{}:rebuilt", f.submission)));
    let before = seq(hub);
    refused(
        &pass(hub, "mario", &first, Level::Concept),
        "requirements:none_confirmed",
    );
    assert_eq!(seq(hub), before, "a refused pass writes nothing");

    let cost = require(hub, cost_requirement());
    let flat = require(hub, flat_requirement());

    // Levels pass in order.
    let early = check(hub, &first, Level::Prototype);
    assert!(keys(&early, "missing").contains("level:concept:not_passed"));
    refused(
        &pass(hub, "mario", &first, Level::Prototype),
        "level:concept:not_passed",
    );

    // A rebuild that gives different files is missing; a later one that matches is met.
    w.drift.store(true, Ordering::Relaxed);
    assert_eq!(rebuild(hub, &f.submission).metadata["passed"], false);
    let differs = format!("submission:{}:rebuild_differs", f.submission);
    assert_eq!(
        keys(&check(hub, &first, Level::Concept), "missing"),
        set(&[&differs])
    );
    refused(&pass(hub, "mario", &first, Level::Concept), &differs);
    w.drift.store(false, Ordering::Relaxed);
    rebuild(hub, &f.submission);

    // An open assumption blocks every level until a named person answers it.
    let indoor = assume(hub, "Indoor use only?", &first);
    let open_key = format!("assumption:{indoor}:open");
    assert_eq!(
        keys(&check(hub, &first, Level::Concept), "missing"),
        set(&[&open_key])
    );
    refused(&pass(hub, "mario", &first, Level::Concept), &open_key);
    answer(hub, &indoor, None);

    // Only a named person passes a gate.
    let ready = check(hub, &first, Level::Concept);
    assert_eq!(ready.metadata["passed"], true);
    refused(
        &pass(hub, "agent-1", &first, Level::Concept),
        "not a declared approver",
    );
    let passed = ok(pass(hub, "mario", &first, Level::Concept));
    let basis = &passed.metadata["basis"];
    assert_eq!(basis["requirements"].as_array().unwrap().len(), 2);
    assert_eq!(basis["submissions"], json!([f.submission]));
    assert_eq!(basis["assumptions"], json!([indoor]));
    refused(&pass(hub, "mario", &first, Level::Concept), "already holds");

    // Prototype: one condition missing at a time.
    assert_eq!(
        keys(&check(hub, &first, Level::Prototype), "missing"),
        set(&["assembly:not_checked"])
    );
    // The screws are a catalogue line, which the hub cannot open, so the
    // assembly check cannot say the assembly is complete or free of clashes.
    // A person accepts those two findings, and nothing else is missing.
    let checked = ok(assembly_check(hub, &first));
    assert_eq!(checked.metadata["passed"], false, "{checked:#?}");
    let unchecked = UNCHECKED_LINES;
    assert_eq!(
        keys(&check(hub, &first, Level::Prototype), "missing"),
        set(&unchecked)
    );
    refused(
        &accept(hub, "agent-1", &first, Level::Prototype, unchecked[0]),
        "not a declared approver",
    );
    for key in unchecked {
        ok(accept(hub, "mario", &first, Level::Prototype, key));
    }
    assert!(check(hub, &first, Level::Prototype).metadata["passed"] == true);

    let vague = require(
        hub,
        json!({ "product": "box", "statement": "Looks tidy.", "source": "Mario" }),
    );
    let no_method = format!("requirement:{vague}:no_method");
    assert_eq!(
        keys(&check(hub, &first, Level::Prototype), "missing"),
        set(&[&no_method])
    );
    ok(product(
        hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::WithdrawRequirement {
            requirement: vague,
            reason: "Not checkable as written.".into(),
        }),
    ));

    let rain = assume(hub, "Is a light rain enough of a test?", &first);
    assert_eq!(
        keys(&check(hub, &first, Level::Prototype), "missing"),
        set(&[&format!("assumption:{rain}:open")])
    );
    answer(hub, &rain, None);

    // A line with no price: missing. An estimate is enough at prototype.
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::RejectOffer {
            offer: f.screw_offer.clone(),
            reason: "Out of stock.".into(),
        }),
    ));
    assert_eq!(
        keys(&check(hub, &first, Level::Prototype), "missing"),
        set(&["cost:unpriced"])
    );
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Sourcing(SourcingCommand::RecordEstimate {
            content: serde_json::from_value(json!({
                "item": { "catalogue": "screw" }, "per": { "value": 1, "unit": "each" },
                "cents_ex_gst": 20, "reason": "Typical M5 screw price."
            }))
            .unwrap(),
        }),
    ));
    let estimated = check(hub, &first, Level::Prototype);
    assert_eq!(estimated.metadata["passed"], true);
    assert!(keys(&estimated, "met").contains("cost:estimated"));
    ok(pass(hub, "mario", &first, Level::Prototype));

    // Pilot: a build, a measured result for every requirement, and a complete cost.
    let not_measured = |requirement: &Digest| format!("requirement:{requirement}:not_measured");
    assert_eq!(
        keys(&check(hub, &first, Level::Pilot), "missing"),
        set(&[
            "build:none_finished",
            &not_measured(&cost),
            &not_measured(&flat),
            "cost:estimated"
        ])
    );
    // A finding that is reported but not acceptable cannot be accepted.
    refused(
        &accept(hub, "mario", &first, Level::Pilot, "build:none_finished"),
        "not a finding a person may accept",
    );
    // Nor one that is not reported, nor at another level, nor by an agent.
    refused(
        &accept(hub, "mario", &first, Level::Pilot, "requirement:nothing"),
        "not a finding the hub reports",
    );
    refused(
        &accept(hub, "mario", &first, Level::Prototype, &not_measured(&cost)),
        "not a finding the hub reports",
    );
    refused(
        &accept(hub, "agent-1", &first, Level::Pilot, &not_measured(&cost)),
        "not a declared approver",
    );

    let screws = screw_offer(hub, "<html>screws, back in stock</html>");
    let unit = build_one(
        hub,
        "unit-1",
        &first,
        &[(plate.clone(), &f.plate_offer), (screw.clone(), &screws)],
    );
    assert_eq!(
        keys(&check(hub, &first, Level::Pilot), "missing"),
        set(&[&not_measured(&cost), &not_measured(&flat)])
    );

    // A failed measurement is not acceptable; a later pass replaces it.
    inspect(hub, &flat, &first, &unit, false);
    let failed = format!("requirement:{flat}:failed");
    assert_eq!(
        keys(&check(hub, &first, Level::Pilot), "missing"),
        set(&[&not_measured(&cost), &failed])
    );
    refused(
        &accept(hub, "mario", &first, Level::Pilot, &not_measured(&flat)),
        "not a finding the hub reports",
    );
    inspect(hub, &flat, &first, &unit, true);

    // The cost requirement is verified by analysis only; a named person accepts it.
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: first.clone(),
        }),
    ));
    let analysed = check(hub, &first, Level::Pilot);
    assert_eq!(keys(&analysed, "missing"), set(&[&not_measured(&cost)]));
    assert_eq!(analysed.metadata["missing"][0]["acceptable"], true);
    let accepted = ok(accept(
        hub,
        "mario",
        &first,
        Level::Pilot,
        &not_measured(&cost),
    ));
    refused(
        &accept(hub, "mario", &first, Level::Pilot, &not_measured(&cost)),
        "not a finding the hub reports",
    );
    let ready = check(hub, &first, Level::Pilot);
    assert_eq!(ready.metadata["passed"], true);
    assert_eq!(
        ready.metadata["basis"]["acceptances"],
        json!([accepted.metadata["acceptance"]])
    );
    assert_eq!(ready.metadata["basis"]["build"], "unit-1");
    ok(pass(hub, "mario", &first, Level::Pilot));

    // Production: stale offers refuse it.
    let production = check(hub, &first, Level::Production);
    assert_eq!(production.metadata["passed"], true, "{production:#?}");
    w.clock.store(START + 31 * DAY, Ordering::Relaxed);
    let stale = check(hub, &first, Level::Production);
    assert_eq!(
        keys(&stale, "missing"),
        set(&[
            "offer:screw:none_usable",
            &format!("offer:{}:none_usable", f.plate)
        ])
    );
    refused(
        &pass(hub, "mario", &first, Level::Production),
        "offer:screw:none_usable",
    );
    let fresh_screws = screw_offer(hub, "<html>screws, December</html>");
    let fresh_plate = plate_offer(hub, &f.plate, "<html>plate, December</html>");
    let released = ok(pass(hub, "mario", &first, Level::Production));
    let mut offers: Vec<Value> = vec![json!(fresh_screws), json!(fresh_plate)];
    offers.sort_by_key(|value| value.as_str().unwrap().to_owned());
    assert_eq!(released.metadata["basis"]["offers"], json!(offers));

    // The record shows each level, who passed it and when.
    let shown = ok(gate(
        hub,
        "agent-1",
        GateCommand::Show {
            target: GateTarget::Product(box_id()),
        },
    ));
    let row = &shown.metadata["revisions"][0];
    assert_eq!(row["holds"], "production");
    let levels: Vec<&str> = row["levels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|level| level["level"].as_str().unwrap())
        .collect();
    assert_eq!(levels, ["concept", "prototype", "pilot", "production"]);
    assert!(row["levels"]
        .as_array()
        .unwrap()
        .iter()
        .all(|level| level["by"] == "mario"));
    // The two unchecked-line findings at prototype and the cost finding at pilot.
    assert_eq!(row["acceptances"].as_array().unwrap().len(), 3);

    // All of it replays from the log, and every pass is checked again there.
    let live = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(live.products.gates.passes.len(), 4);
    let reopened = open(w.root.path(), &w.clock, &w.drift);
    assert_eq!(reopened.state(&actor("mario").tenant).unwrap(), live);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn a_change_after_a_baseline_needs_a_reason_and_marks_exactly_the_dependent_evidence_stale() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    let cost = require(hub, cost_requirement());
    let flat = require(hub, flat_requirement());
    let distinct = require(
        hub,
        json!({ "product": "box", "statement": "At most three different items.", "source": "Brief",
                "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 3 } }),
    );
    let mass = require(
        hub,
        json!({ "product": "box", "statement": "Weighs at most 200 g.", "source": "Brief",
                "method": "analysis", "check": { "check": "mass_at_most", "grams": 200 } }),
    );
    let witnessed = require(
        hub,
        json!({ "product": "box", "statement": "A person can fit it in two minutes.", "source": "Brief", "method": "demonstration" }),
    );
    // Before a baseline, a revision needs no reason.
    let draft = digest(
        &ok(revise(hub, Some(&first), lines(&f.plate, 8), None)),
        "product_revision",
    );
    let first = digest(
        &ok(revise(hub, Some(&draft), lines(&f.plate, 4), None)),
        "product_revision",
    );
    ok(assembly_check(hub, &first));
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: first.clone(),
        }),
    ));
    let screws = Item::Catalogue(CatalogueId::parse("screw").unwrap());
    let unit = build_one(
        hub,
        "unit-1",
        &first,
        &[
            (Item::PartRevision(f.plate.clone()), &f.plate_offer),
            (screws, &f.screw_offer),
        ],
    );
    inspect(hub, &flat, &first, &unit, true);
    ok(pass(hub, "mario", &first, Level::Concept));
    let open_question = assume(hub, "Is zinc plating enough outdoors?", &first);

    // After the baseline, a new revision without a reason is refused and writes nothing.
    let before = seq(hub);
    refused(
        &revise(hub, Some(&first), lines(&f.plate, 6), None),
        "needs a reason",
    );
    refused(
        &product(
            hub,
            "agent-1",
            ProductCommand::Import {
                product: box_id(),
                doc: exchange::parse(Format::Csv, "Name,Qty\nM5 washer,4\n").unwrap(),
                change: None,
            },
        ),
        "needs a reason",
    );
    // A change may close only what the hub reports.
    let reason = |closes: &[&str]| {
        Some(ChangeRequest {
            reason: "Two more screws hold the plate flat.".into(),
            closes: closes.iter().map(|key| (*key).to_owned()).collect(),
        })
    };
    refused(
        &revise(
            hub,
            Some(&first),
            lines(&f.plate, 6),
            reason(&["assembly:made-up"]),
        ),
        "not a finding the hub reports",
    );
    assert_eq!(seq(hub), before);
    let open_key = format!("assumption:{open_question}:open");
    let changed = ok(revise(
        hub,
        Some(&first),
        lines(&f.plate, 6),
        reason(&[&open_key]),
    ));
    let second = digest(&changed, "product_revision");
    assert_eq!(changed.metadata["change"]["from"], json!(first));
    assert_eq!(changed.metadata["change"]["closes"], json!([open_key]));

    // No level carries to the new revision.
    let carried = check(hub, &second, Level::Prototype);
    assert!(keys(&carried, "missing").contains("level:concept:not_passed"));
    assert!(keys(&check(hub, &second, Level::Concept), "missing").contains(&open_key));

    // The hub's impact, against a hand calculation. Only F1's quantity changed.
    let impact = ok(product(
        hub,
        "agent-1",
        ProductCommand::Impact {
            from: first.clone(),
            to: second.clone(),
        },
    ));
    let m = &impact.metadata;
    assert_eq!(m["lines"]["added"], json!([]));
    assert_eq!(m["lines"]["removed"], json!([]));
    assert_eq!(m["lines"]["changed"].as_array().unwrap().len(), 1);
    assert_eq!(m["lines"]["changed"][0]["designator"], "F1");
    assert_eq!(m["lines"]["changed"][0]["fields"], json!(["quantity"]));
    assert_eq!(m["costs_void"], json!(["F1"]));
    let expected: BTreeMap<String, (&str, Vec<&str>)> = BTreeMap::from([
        // The cost rests on every line's item, quantity and route: F1 changed.
        (
            cost.to_string(),
            ("basis_changed", vec!["line F1 (quantity)"]),
        ),
        // The set of items is the same.
        (distinct.to_string(), ("basis_unchanged", vec![])),
        // The mass rests on items, quantities and placements: F1 changed.
        (
            mass.to_string(),
            ("basis_changed", vec!["line F1 (quantity)"]),
        ),
        // A measurement on a unit cannot be traced to lines.
        (flat.to_string(), ("basis_unknown", vec![])),
        // Nothing was recorded on the old revision.
        (witnessed.to_string(), ("no_result", vec![])),
    ]);
    let found: BTreeMap<String, (&str, Vec<&str>)> = m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["requirement"].as_str().unwrap().to_owned(),
                (
                    row["class"].as_str().unwrap(),
                    row["causes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|cause| cause.as_str().unwrap())
                        .collect(),
                ),
            )
        })
        .collect();
    assert_eq!(found, expected);
    let unchanged = m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == json!(distinct))
        .unwrap();
    assert_eq!(
        unchanged["reason"],
        "Must be recorded again for the new revision; nothing it rests on changed."
    );
    assert!(m["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["can_rely_on"] == false));
    assert_eq!(m["builds_of_old_revision"][0]["build"], "unit-1");
    assert_eq!(m["old_revision_levels"][0]["level"], "concept");
    assert_eq!(
        m["open_assumptions_on_old_revision"][0]["assumption"],
        json!(open_question)
    );
    assert_eq!(
        m["open_assumptions_on_old_revision"][0]["also_under_new_revision"],
        true
    );
    assert_eq!(m["change"]["content"]["from"], json!(first));

    // A placement-only change voids no cost and leaves the cost basis alone.
    let mut moved = lines(&f.plate, 6);
    moved[1]["placements"] = json!([{ "at": [0, 0, 5] }]);
    let third = digest(
        &ok(revise(
            hub,
            Some(&second),
            moved,
            None, // the new parent holds no level, and nor does the latest
        )),
        "product_revision",
    );
    let shifted = ok(product(
        hub,
        "agent-1",
        ProductCommand::Impact {
            from: second.clone(),
            to: third,
        },
    ));
    assert_eq!(shifted.metadata["costs_void"], json!([]));
    assert_eq!(
        shifted.metadata["lines"]["changed"][0]["fields"],
        json!(["placement"])
    );

    // A made line is held to the part pipeline's own gates at production.
    let made = json!([
        { "designator": "F1", "item": { "catalogue": "screw" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" },
        { "designator": "P1", "item": { "part_revision": f.plate }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }] }
    ]);
    let latest = hub.state(&actor("mario").tenant).unwrap().products.products[&box_id()]
        .revisions
        .last()
        .cloned()
        .unwrap();
    let fourth = digest(
        &ok(revise(hub, Some(&latest), made, None)),
        "product_revision",
    );
    let production = check(hub, &fourth, Level::Production);
    let missing = keys(&production, "missing");
    for key in [
        format!("part:{}:geometry.inspect:missing", f.plate),
        format!("part:{}:dfm.check:missing", f.plate),
        format!("part:{}:requirements.check:missing", f.plate),
        format!("part:{}:no_quote", f.plate),
    ] {
        assert!(missing.contains(&key), "{key} not in {missing:?}");
    }

    // A different answer blocks every level of every revision that rests on it.
    answer(hub, &open_question, Some("No, it needs stainless."));
    assert!(keys(&check(hub, &second, Level::Concept), "missing")
        .contains(&format!("assumption:{open_question}:answered_differently")));

    let live = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(live.products.gates.changes.len(), 1);
    let reopened = open(w.root.path(), &w.clock, &w.drift);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn a_forged_pass_whose_gate_was_not_met_fails_replay() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    let tenant = actor("mario").tenant;
    let mario = ActorId::parse("mario").unwrap();

    // A concept pass with no confirmed requirement was never allowed.
    let error = forge(
        w.root.path(),
        "mario",
        ProductEvent::Gate {
            record: GateEvent::Passed {
                product_revision: first.clone(),
                level: Level::Concept,
                approver: mario.clone(),
                basis: Box::new(Basis {
                    as_of_ms: START,
                    ..Basis::default()
                }),
            },
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("requirements:none_confirmed"),
        "{error}"
    );
    assert!(hub.verify(&tenant).is_err());
}

#[test]
fn a_tampered_basis_or_acceptance_fails_replay() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    require(hub, cost_requirement());
    let mario = ActorId::parse("mario").unwrap();
    let honest = honest(w.root.path());
    // Each forged entry is written to the log after the honest ones and
    // replayed on its own after them.
    let with = |record: GateEvent| {
        forged(
            w.root.path(),
            &honest,
            "mario",
            START,
            vec![ProductEvent::Gate { record }],
        )
    };

    // The conditions hold and the basis is the honest one, except that it
    // names a build that is not there.
    let honest_basis: Basis =
        serde_json::from_value(check(hub, &first, Level::Concept).metadata["basis"].clone())
            .unwrap();
    TenantState::replay(&with(GateEvent::Passed {
        product_revision: first.clone(),
        level: Level::Concept,
        approver: mario.clone(),
        basis: Box::new(honest_basis.clone()),
    }))
    .unwrap();
    let error = TenantState::replay(&with(GateEvent::Passed {
        product_revision: first.clone(),
        level: Level::Concept,
        approver: mario.clone(),
        basis: Box::new(Basis {
            build: Some(BuildId::parse("ghost").unwrap()),
            ..honest_basis
        }),
    }))
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("the basis recorded with the pass is not what the records give"),
        "{error}"
    );

    // An acceptance of a finding that is not acceptable.
    let content = AcceptanceContent {
        product_revision: first.clone(),
        level: Level::Prototype,
        key: "assembly:not_checked".into(),
        reason: "Looks fine.".into(),
        about: None,
    };
    let error = TenantState::replay(&with(GateEvent::Accepted {
        acceptance: content.id().unwrap(),
        content,
    }))
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("not a finding a person may accept"),
        "{error}"
    );

    // A pass recorded by someone the policy does not name.
    let error = TenantState::replay(&with(GateEvent::Passed {
        product_revision: first,
        level: Level::Concept,
        approver: ActorId::parse("agent-1").unwrap(),
        basis: Box::default(),
    }))
    .unwrap_err();
    assert!(
        error.to_string().contains("not a declared approver"),
        "{error}"
    );
}

#[test]
fn another_tenant_cannot_read_or_pass_a_gate() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    require(hub, cost_requirement());
    let other = Context {
        tenant: TenantId::parse("other").unwrap(),
        ..actor("mario")
    };
    let run =
        |command: GateCommand| hub.execute(&other, Command::Product(ProductCommand::Gate(command)));
    refused(
        &run(GateCommand::Check {
            revision: first.clone(),
            level: Level::Concept,
        }),
        "not found",
    );
    // Even where mario is a named approver, the other tenant has no such revision.
    ok(hub.execute(
        &other,
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"] })).unwrap(),
        })),
    ));
    refused(
        &run(GateCommand::Pass {
            revision: first.clone(),
            level: Level::Concept,
        }),
        "not found",
    );
    refused(
        &run(GateCommand::Show {
            target: GateTarget::Product(box_id()),
        }),
        "not found",
    );
    // A customer role is refused before anything is read.
    let customer = Context {
        role: Role::Customer,
        ..actor("mario")
    };
    refused(
        &hub.execute(
            &customer,
            Command::Product(ProductCommand::Gate(GateCommand::Check {
                revision: first.clone(),
                level: Level::Concept,
            })),
        ),
        "staff only",
    );
    assert!(hub
        .state(&actor("mario").tenant)
        .unwrap()
        .products
        .gates
        .passes
        .is_empty());
    ok(pass(hub, "mario", &first, Level::Concept));
}

/// A revision that holds prototype, with a finished build, a measured pass
/// for the flatness requirement and a cost requirement verified by analysis
/// that a named person accepted. Returns the revision and the cost requirement.
fn ready_for_pilot(hub: &Hub, f: &BoxFixture) -> (Digest, Digest) {
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    let cost = require(hub, cost_requirement());
    let flat = require(hub, flat_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    ok(assembly_check(hub, &first));
    accept_unchecked_lines(hub, &first);
    ok(pass(hub, "mario", &first, Level::Prototype));
    let unit = build_one(
        hub,
        "unit-1",
        &first,
        &[
            (Item::PartRevision(f.plate.clone()), &f.plate_offer),
            (
                Item::Catalogue(CatalogueId::parse("screw").unwrap()),
                &f.screw_offer,
            ),
        ],
    );
    inspect(hub, &flat, &first, &unit, true);
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: first.clone(),
        }),
    ));
    ok(accept(
        hub,
        "mario",
        &first,
        Level::Pilot,
        &format!("requirement:{cost}:not_measured"),
    ));
    assert_eq!(check(hub, &first, Level::Pilot).metadata["passed"], true);
    (first, cost)
}

#[test]
fn pilot_does_not_count_a_hub_result_whose_offers_changed() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, cost) = ready_for_pilot(hub, &f);

    // The plate's offer is rejected and a dearer one recorded: the cost
    // result was computed from an offer that no longer stands.
    plate_offer(hub, &f.plate, "<html>plate, dearer</html>");
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::RejectOffer {
            offer: f.plate_offer.clone(),
            reason: "Withdrawn by the supplier.".into(),
        }),
    ));
    let stale = format!("requirement:{cost}:stale");
    let pilot = check(hub, &first, Level::Pilot);
    assert_eq!(keys(&pilot, "missing"), set(&[&stale]));
    assert_eq!(pilot.metadata["missing"][0]["acceptable"], false);
    refused(&pass(hub, "mario", &first, Level::Pilot), &stale);

    // The matrix agrees.
    let matrix = ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::Matrix {
            revision: first.clone(),
        }),
    ));
    let row = matrix.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == json!(cost))
        .unwrap()
        .clone();
    assert_eq!(row["state"], "stale");

    // Running the checks again gives a current result. It is a new result,
    // so the acceptance of the old one no longer counts: a named person
    // accepts the new one, and pilot passes.
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: first.clone(),
        }),
    ));
    let not_measured = format!("requirement:{cost}:not_measured");
    assert_eq!(
        keys(&check(hub, &first, Level::Pilot), "missing"),
        set(&[&not_measured])
    );
    ok(accept(hub, "mario", &first, Level::Pilot, &not_measured));
    ok(pass(hub, "mario", &first, Level::Pilot));
    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = open(w.root.path(), &w.clock, &w.drift);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

/// The fixture's product with a label that states no mass, so the
/// assembly check cannot weigh it. Concept is passed.
fn with_unweighed_label(hub: &Hub, f: &BoxFixture) -> Digest {
    catalogue(
        hub,
        "label",
        json!({ "name": "Label", "class": "label", "attributes": { "colour": { "text": "white" } } }),
    );
    offer(
        hub,
        json!({
            "item": { "catalogue": "label" }, "supplier": "print-co", "url": "https://example.com/label",
            "price": { "minor_units": 30, "currency": "NZD", "gst": "excluded" },
            "pack": { "value": 1, "unit": "each" }, "attributes": { "colour": { "text": "white" } }
        }),
        "<html>label</html>",
    );
    let mut with_label = lines(&f.plate, 4);
    with_label.as_array_mut().unwrap().push(json!({ "designator": "L1", "item": { "catalogue": "label" }, "quantity": { "value": 1, "unit": "each" }, "route": "buy" }));
    let first = digest(&ok(revise(hub, None, with_label, None)), "product_revision");
    require(hub, cost_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    first
}

#[test]
fn prototype_lets_a_person_accept_a_mass_the_hub_cannot_know() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = with_unweighed_label(hub, &f);
    let checked = ok(assembly_check(hub, &first));
    assert_eq!(checked.metadata["passed"], false, "{checked:#?}");

    let prototype = check(hub, &first, Level::Prototype);
    assert_eq!(
        keys(&prototype, "missing"),
        set(&[
            "assembly:completeness:uncertain",
            "assembly:interference:uncertain",
            "assembly:mass:uncertain"
        ])
    );
    assert!(prototype.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .all(|condition| condition["acceptable"] == true));
    accept_unchecked_lines(hub, &first);
    refused(
        &accept(
            hub,
            "agent-1",
            &first,
            Level::Prototype,
            "assembly:mass:uncertain",
        ),
        "not a declared approver",
    );
    ok(accept(
        hub,
        "mario",
        &first,
        Level::Prototype,
        "assembly:mass:uncertain",
    ));
    ok(pass(hub, "mario", &first, Level::Prototype));
    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = open(w.root.path(), &w.clock, &w.drift);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn prototype_does_not_let_a_person_accept_an_interface_the_hub_could_not_judge() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = with_unweighed_label(hub, &f);
    // The screws are a catalogue item, not a placed part: the interface cannot be judged.
    ok(product(
        hub,
        "mario",
        ProductCommand::Assembly(AssemblyCommand::DefineInterface {
            content: serde_json::from_value(
                json!({ "product": "box", "name": "joint", "a": "P1", "b": "F1", "holes": 4 }),
            )
            .unwrap(),
        }),
    ));
    ok(assembly_check(hub, &first));
    let key = "assembly:interface:joint:uncertain";
    let prototype = check(hub, &first, Level::Prototype);
    let found = prototype.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == key)
        .unwrap()
        .clone();
    assert_eq!(found["acceptable"], false);
    refused(
        &accept(hub, "mario", &first, Level::Prototype, key),
        "not a finding a person may accept",
    );

    // A forged acceptance of it fails replay.
    let content = AcceptanceContent {
        product_revision: first,
        level: Level::Prototype,
        key: key.into(),
        reason: "Looks fine.".into(),
        about: None,
    };
    let error = forge(
        w.root.path(),
        "mario",
        ProductEvent::Gate {
            record: GateEvent::Accepted {
                acceptance: content.id().unwrap(),
                content,
            },
        },
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("not a finding a person may accept"),
        "{error}"
    );
}

#[test]
fn a_forged_pass_decided_at_another_time_fails_replay() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    require(hub, cost_requirement());
    let decided = check(hub, &first, Level::Concept);
    assert_eq!(decided.metadata["passed"], true);
    let basis: Basis = serde_json::from_value(decided.metadata["basis"].clone()).unwrap();
    let mario = ActorId::parse("mario").unwrap();
    let honest = honest(w.root.path());
    let replay = |at_ms: u64, basis: Basis| {
        TenantState::replay(&forged(
            w.root.path(),
            &honest,
            "mario",
            at_ms,
            vec![ProductEvent::Gate {
                record: GateEvent::Passed {
                    product_revision: first.clone(),
                    level: Level::Concept,
                    approver: mario.clone(),
                    basis: Box::new(basis),
                },
            }],
        ))
        .map(|_| ())
    };
    replay(START, basis.clone()).unwrap();
    for (at_ms, as_of_ms) in [(START + DAY, START), (START, START + 1)] {
        let error = replay(
            at_ms,
            Basis {
                as_of_ms,
                ..basis.clone()
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("was decided at"), "{error}");
    }
}

#[test]
fn production_does_not_count_an_offer_the_cost_roll_up_cannot_price() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::RejectOffer {
            offer: f.plate_offer.clone(),
            reason: "Withdrawn.".into(),
        }),
    ));
    // Priced in US dollars, and the policy declares no rate for them.
    offer(
        hub,
        json!({
            "item": { "part_revision": f.plate }, "supplier": "us-cnc", "url": "https://example.com/us-plate",
            "price": { "minor_units": 3000, "currency": "USD", "gst": "excluded" },
            "pack": { "value": 1, "unit": "each" }
        }),
        "<html>US plate</html>",
    );
    let production = check(hub, &first, Level::Production);
    assert!(
        keys(&production, "missing").contains(&format!("offer:{}:none_usable", f.plate)),
        "{production:#?}"
    );
    assert!(keys(&production, "met").contains("offer:screw"));
}

#[test]
fn impact_between_sibling_revisions_keeps_shared_assumptions_and_shows_no_other_change() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    require(hub, cost_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    let question = assume(hub, "Is zinc plating enough outdoors?", &first);
    let reason = || {
        Some(ChangeRequest {
            reason: "Try another screw count.".into(),
            closes: Vec::new(),
        })
    };
    let b = digest(
        &ok(revise(hub, Some(&first), lines(&f.plate, 6), reason())),
        "product_revision",
    );
    let c = digest(
        &ok(revise(hub, Some(&first), lines(&f.plate, 8), reason())),
        "product_revision",
    );
    let impact = ok(product(
        hub,
        "agent-1",
        ProductCommand::Impact { from: b, to: c },
    ));
    let open = &impact.metadata["open_assumptions_on_old_revision"];
    assert_eq!(open[0]["assumption"], json!(question));
    assert_eq!(open[0]["also_under_new_revision"], true);
    // The new revision's change starts from the first revision, not from b.
    assert_eq!(impact.metadata["change"], Value::Null);
}

#[test]
fn impact_names_what_depends_on_the_old_revision() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    ok(assembly_check(hub, &first));
    // A kit holds the first revision as a sub-assembly.
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: ProductId::parse("kit").unwrap(),
            name: "Kit".into(),
        },
    ));
    let kit = digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Revise {
                product: ProductId::parse("kit").unwrap(),
                parent: None,
                lines: serde_json::from_value(json!([{ "designator": "S1", "item": { "product_revision": first }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }])).unwrap(),
                change: None,
            },
        )),
        "product_revision",
    );
    // A study names it as a candidate.
    let study = |command| product(hub, "agent-1", ProductCommand::Study(command));
    ok(study(StudyCommand::Open {
        study: StudyId::parse("screws").unwrap(),
        content: serde_json::from_value(json!({
            "product": "box", "question": "How many screws?", "fixed": [],
            "measures": [{ "measure": "distinct_items", "better": "lower" }],
            "budget": { "max_candidates": 5, "wall_minutes": 60 }
        }))
        .unwrap(),
    }));
    ok(study(StudyCommand::AddCandidate {
        study: StudyId::parse("screws").unwrap(),
        revision: first.clone(),
        spend: Reported {
            worker_seconds: Some(0),
            model_cents: Some(0),
        },
        note: None,
    }));
    let second = digest(
        &ok(revise(hub, Some(&first), lines(&f.plate, 6), None)),
        "product_revision",
    );
    let impact = ok(product(
        hub,
        "agent-1",
        ProductCommand::Impact {
            from: first,
            to: second,
        },
    ));
    let m = &impact.metadata;
    assert_eq!(
        m["holders_of_old_revision"][0]["product_revision"],
        json!(kit)
    );
    assert_eq!(m["holders_of_old_revision"][0]["product"], "kit");
    assert_eq!(m["holders_of_old_revision"][0]["holds"], Value::Null);
    assert_eq!(m["studies_naming_old_revision"][0]["study"], "screws");
    assert_eq!(m["studies_naming_old_revision"][0]["concluded"], false);
    assert!(m["assembly_check_of_old_revision"]["facts"].is_string());
    assert_eq!(m["structural_records_of_old_revision"], json!([]));
}

#[test]
fn an_acceptance_counts_only_for_its_exact_revision() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (first, cost) = ready_for_pilot(hub, &f);
    let second = digest(
        &ok(revise(
            hub,
            Some(&first),
            lines(&f.plate, 6),
            Some(ChangeRequest {
                reason: "Two more screws.".into(),
                closes: Vec::new(),
            }),
        )),
        "product_revision",
    );
    let not_measured = format!("requirement:{cost}:not_measured");
    assert!(keys(&check(hub, &second, Level::Pilot), "missing").contains(&not_measured));
    assert!(keys(&check(hub, &first, Level::Pilot), "met").contains(&not_measured));
}

/// The matrix state of one requirement on one revision.
fn matrix_state(hub: &Hub, revision: &Digest, requirement: &Digest) -> String {
    let matrix = ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::Matrix {
            revision: revision.clone(),
        }),
    ));
    matrix.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == json!(requirement))
        .unwrap()["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// `ready_for_pilot` plus a mass requirement the hub checks from the
/// assembly check, accepted at pilot. Returns the revision and the mass
/// requirement.
fn ready_for_pilot_with_mass(hub: &Hub, f: &BoxFixture) -> (Digest, Digest) {
    let (first, _) = ready_for_pilot(hub, f);
    let mass = require(
        hub,
        json!({ "product": "box", "statement": "Weighs at most 200 g.", "source": "Brief",
                "method": "analysis", "check": { "check": "mass_at_most", "grams": 200 } }),
    );
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: first.clone(),
        }),
    ));
    assert_eq!(matrix_state(hub, &first, &mass), "verified_by_analysis");
    ok(accept(
        hub,
        "mario",
        &first,
        Level::Pilot,
        &format!("requirement:{mass}:not_measured"),
    ));
    assert_eq!(check(hub, &first, Level::Pilot).metadata["passed"], true);
    (first, mass)
}

fn define_joint(hub: &Hub, holes: u32) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Assembly(AssemblyCommand::DefineInterface {
            content: serde_json::from_value(
                json!({ "product": "box", "name": "joint", "a": "P1", "b": "F1", "holes": holes }),
            )
            .unwrap(),
        }),
    ));
}

/// The matrix calls the mass result stale and pilot reports it stale, not
/// acceptable; the log replays.
fn assert_mass_stale(w: &World, first: &Digest, mass: &Digest) {
    let hub = &w.hub;
    assert_eq!(matrix_state(hub, first, mass), "stale");
    let stale = format!("requirement:{mass}:stale");
    let pilot = check(hub, first, Level::Pilot);
    let found = pilot.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == json!(stale))
        .unwrap_or_else(|| panic!("no {stale} in {pilot:#?}"))
        .clone();
    assert_eq!(found["acceptable"], false);
    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = open(w.root.path(), &w.clock, &w.drift);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn an_assembly_result_is_stale_after_a_re_check_that_follows_an_interface_change() {
    let w = world();
    let f = box_fixture(&w.hub);
    let (first, mass) = ready_for_pilot_with_mass(&w.hub, &f);
    define_joint(&w.hub, 4);
    ok(assembly_check(&w.hub, &first));
    assert_mass_stale(&w, &first, &mass);
}

#[test]
fn an_assembly_result_is_stale_after_a_re_check_that_gives_another_mass() {
    let w = world();
    let f = box_fixture(&w.hub);
    let (first, mass) = ready_for_pilot_with_mass(&w.hub, &f);
    // The shop corrects the density: the same facts give another mass.
    ok(w.hub.execute(
        &Context {
            tenant: TenantId::parse("shop").unwrap(),
            ..actor("mario")
        },
        Command::DeclarePriceBook {
            content: serde_json::from_value(json!({
                "materials": { "6061-T6": { "density_kg_m3": 2800.0, "price_per_kg_cents": 1000, "removal_rate_mm3_min": 5000.0 } },
                "machine_rate_cents_per_hour": { "mill": 6000 }, "setup_cents": 250, "per_hole_minutes": 0.25,
                "stock_allowance_mm_per_side": 1.0, "gst_basis_points": 1500, "validity_days": 2
            }))
            .unwrap(),
        },
    ));
    let rechecked = ok(assembly_check(&w.hub, &first));
    assert_eq!(rechecked.metadata["mass_g"], json!(178.0));
    assert_mass_stale(&w, &first, &mass);
}

#[test]
fn an_assembly_result_is_stale_once_an_interface_is_defined_with_no_re_check() {
    let w = world();
    let f = box_fixture(&w.hub);
    let (first, mass) = ready_for_pilot_with_mass(&w.hub, &f);
    define_joint(&w.hub, 4);
    assert_mass_stale(&w, &first, &mass);
}

/// A revision of the fixture product with `lines`, its assembly check, and
/// the prototype condition named `key`.
fn prototype_condition(hub: &Hub, lines: Value, key: &str) -> (Digest, Value) {
    let revision = digest(&ok(revise(hub, None, lines, None)), "product_revision");
    ok(assembly_check(hub, &revision));
    let prototype = check(hub, &revision, Level::Prototype);
    let found = prototype.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == key)
        .unwrap_or_else(|| panic!("no {key} in {prototype:#?}"))
        .clone();
    (revision, found)
}

fn screws_line() -> Value {
    json!({ "designator": "F1", "item": { "catalogue": "screw" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" })
}

fn plate_line(plate: &Digest, placed: bool) -> Value {
    let mut line = json!({ "designator": "P1", "item": { "part_revision": plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom" });
    if placed {
        line["placements"] = json!([{ "at": [0, 0, 0] }]);
    }
    line
}

/// Neither completeness nor interference may be accepted, and an
/// acceptance of either is refused.
fn assert_not_acceptable(hub: &Hub, revision: &Digest, keys: &[&str]) {
    let prototype = check(hub, revision, Level::Prototype);
    for key in keys {
        let found = prototype.metadata["missing"]
            .as_array()
            .unwrap()
            .iter()
            .find(|condition| condition["key"] == *key)
            .unwrap_or_else(|| panic!("no {key} in {prototype:#?}"))
            .clone();
        assert_eq!(found["acceptable"], false, "{found:#}");
        refused(
            &accept(hub, "mario", revision, Level::Prototype, key),
            "not a finding a person may accept",
        );
    }
}

#[test]
fn prototype_does_not_let_a_person_accept_an_unplaced_part_line() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (revision, _) = prototype_condition(
        hub,
        json!([screws_line(), plate_line(&f.plate, false)]),
        "assembly:completeness:uncertain",
    );
    assert_not_acceptable(hub, &revision, &["assembly:completeness:uncertain"]);
}

#[test]
fn prototype_does_not_let_a_person_accept_a_placed_line_with_no_exact_geometry() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    // A part whose geometry is stored as plain text, not STEP.
    let sketch = PartId::parse("sketch").unwrap();
    ok(hub.execute(
        &actor("mario"),
        Command::CreatePart {
            part: sketch.clone(),
            name: "Sketch".into(),
        },
    ));
    let geometry = ok(hub.execute(
        &actor("mario"),
        Command::AddArtifact {
            bytes: b"a box, roughly".to_vec(),
            media_type: "text/plain".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let sketch_revision = digest(
        &ok(hub.execute(
            &actor("mario"),
            Command::CreateRevision {
                part: sketch,
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), geometry)]),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        )),
        "revision",
    );
    let (revision, _) = prototype_condition(
        hub,
        json!([
            screws_line(),
            plate_line(&f.plate, true),
            { "designator": "P2", "item": { "part_revision": sketch_revision }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 50] }] }
        ]),
        "assembly:completeness:uncertain",
    );
    assert_not_acceptable(hub, &revision, &UNCHECKED_LINES);
}

#[test]
fn prototype_does_not_let_a_person_accept_an_assembly_check_where_nothing_was_placed() {
    let w = world();
    let hub = &w.hub;
    box_fixture(hub);
    // Only bought lines: the hub cannot open any, and nothing is checked at all.
    let (revision, _) = prototype_condition(
        hub,
        json!([screws_line()]),
        "assembly:completeness:uncertain",
    );
    assert_not_acceptable(hub, &revision, &UNCHECKED_LINES);
}

#[test]
fn prototype_does_not_let_a_person_accept_a_mass_too_large_to_hold() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    catalogue(
        hub,
        "anvil",
        json!({ "name": "Anvil", "class": "anvil", "attributes": { "mass": { "value": 10_000_000_000_000_u64, "unit": "kg" } } }),
    );
    let (revision, mass) = prototype_condition(
        hub,
        json!([
            plate_line(&f.plate, true),
            { "designator": "W1", "item": { "catalogue": "anvil" }, "quantity": { "value": 2, "unit": "each" }, "route": "buy" }
        ]),
        "assembly:mass:uncertain",
    );
    assert!(
        mass["text"].as_str().unwrap().contains("too large"),
        "{mass:#}"
    );
    assert_not_acceptable(hub, &revision, &["assembly:mass:uncertain"]);
    // The bought line the hub cannot open is still acceptable.
    ok(accept(
        hub,
        "mario",
        &revision,
        Level::Prototype,
        "assembly:completeness:uncertain",
    ));
}

#[test]
fn an_assembly_check_recorded_without_its_reasons_is_never_acceptable() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (revision, found) =
        prototype_condition(hub, lines(&f.plate, 4), "assembly:completeness:uncertain");
    assert_eq!(found["acceptable"], true);
    // The same check, as a build before the reasons were kept wrote it.
    let tenant = actor("mario").tenant;
    let state = hub.state(&tenant).unwrap();
    let mut content = state
        .products
        .assembly
        .latest(&revision)
        .unwrap()
        .content
        .clone();
    for result in &mut content.checks {
        result.because = None;
    }
    let log = FsEventLog::new(w.root.path());
    log.append_all(
        &tenant,
        &ActorId::parse("agent-1").unwrap(),
        START,
        None,
        vec![EventKind::Product {
            record: ProductEvent::Assembly {
                record: harness_core::assembly::AssemblyEvent::Checked { content },
            },
        }],
    )
    .unwrap();
    let reopened = open(w.root.path(), &w.clock, &w.drift);
    assert_not_acceptable(&reopened, &revision, &UNCHECKED_LINES);
}

#[test]
fn a_forged_acceptance_replays_only_where_planning_would_accept_it() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let (revision, found) =
        prototype_condition(hub, lines(&f.plate, 4), "assembly:completeness:uncertain");
    assert_eq!(found["acceptable"], true);
    // A forged check record with two `completeness` results: the first has
    // no reasons (never acceptable), the second is the honest one. Planning
    // reads the first, so replay must too.
    let state = hub.state(&actor("mario").tenant).unwrap();
    let mut content = state
        .products
        .assembly
        .latest(&revision)
        .unwrap()
        .content
        .clone();
    let at = content
        .checks
        .iter()
        .position(|result| result.check == "completeness")
        .unwrap();
    let mut first = content.checks[at].clone();
    first.because = None;
    content.checks.insert(at, first);
    let acceptance = AcceptanceContent {
        product_revision: revision,
        level: Level::Prototype,
        key: "assembly:completeness:uncertain".into(),
        reason: "The bought box is fine.".into(),
        about: Some(harness_core::canonical::digest(&content).unwrap()),
    };
    let error = TenantState::replay(&forged(
        w.root.path(),
        &honest(w.root.path()),
        "mario",
        START,
        vec![
            ProductEvent::Assembly {
                record: harness_core::assembly::AssemblyEvent::Checked { content },
            },
            ProductEvent::Gate {
                record: GateEvent::Accepted {
                    acceptance: acceptance.id().unwrap(),
                    content: acceptance,
                },
            },
        ],
    ))
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("not a finding a person may accept"),
        "{error}"
    );
}

#[test]
fn prototype_reports_an_out_of_date_assembly_check_and_refuses_to_accept_it() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    require(hub, cost_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    ok(assembly_check(hub, &first));
    define_joint(hub, 4);
    let prototype = check(hub, &first, Level::Prototype);
    let found = prototype.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == "assembly:out_of_date")
        .unwrap_or_else(|| panic!("no out_of_date in {prototype:#?}"))
        .clone();
    assert_eq!(found["acceptable"], false);
    assert!(!keys(&prototype, "missing").contains("assembly:completeness:uncertain"));
    refused(
        &accept(
            hub,
            "mario",
            &first,
            Level::Prototype,
            "assembly:out_of_date",
        ),
        "not a finding a person may accept",
    );
    // An acceptance needs a current check.
    refused(
        &accept(
            hub,
            "mario",
            &first,
            Level::Prototype,
            "assembly:completeness:uncertain",
        ),
        "not a finding the hub reports now",
    );
    refused(
        &pass(hub, "mario", &first, Level::Prototype),
        "assembly:out_of_date",
    );
}

#[test]
fn a_cut_assembly_finding_keeps_its_assembly_facts_suffix() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    // Many bought lines with long designators and an unplaced part: the
    // interference finding is longer than a result's finding may be.
    let mut many = vec![plate_line(&f.plate, false)];
    for number in 0..24 {
        many.push(json!({ "designator": format!("F{number:0>31}"), "item": { "catalogue": "screw" }, "quantity": { "value": 1, "unit": "each" }, "route": "buy" }));
    }
    let revision = digest(
        &ok(revise(hub, None, json!(many), None)),
        "product_revision",
    );
    ok(assembly_check(hub, &revision));
    let clear = require(
        hub,
        json!({ "product": "box", "statement": "No two parts clash.", "source": "Brief",
                "method": "analysis", "check": { "check": "no_interference" } }),
    );
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: revision.clone(),
        }),
    ));
    let state = hub.state(&actor("mario").tenant).unwrap();
    let facts = &state
        .products
        .assembly
        .latest(&revision)
        .unwrap()
        .content
        .facts;
    let matrix = ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::Matrix {
            revision: revision.clone(),
        }),
    ));
    let row = matrix.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == json!(clear))
        .unwrap()
        .clone();
    assert_eq!(row["state"], "uncertain", "{row:#}");
    let finding = row["reason"].as_str().unwrap();
    assert!(finding.len() <= 1024, "{}", finding.len());
    assert!(finding.contains("more bytes"), "{finding}");
    assert!(
        finding.ends_with(&format!(" (assembly facts {facts})")),
        "{finding}"
    );
}

#[test]
fn impact_names_a_newer_assembly_check_or_changed_interfaces_as_a_cause() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    let mass = require(
        hub,
        json!({ "product": "box", "statement": "Weighs at most 200 g.", "source": "Brief",
                "method": "analysis", "check": { "check": "mass_at_most", "grams": 200 } }),
    );
    ok(assembly_check(hub, &first));
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: first.clone(),
        }),
    ));
    let second = digest(
        &ok(revise(hub, Some(&first), lines(&f.plate, 4), None)),
        "product_revision",
    );
    let causes = |hub: &Hub| -> (String, Vec<String>) {
        let impact = ok(product(
            hub,
            "agent-1",
            ProductCommand::Impact {
                from: first.clone(),
                to: second.clone(),
            },
        ));
        let row = impact.metadata["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["requirement"] == json!(mass))
            .unwrap()
            .clone();
        (
            row["class"].as_str().unwrap().to_owned(),
            row["causes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|cause| cause.as_str().unwrap().to_owned())
                .collect(),
        )
    };
    assert_eq!(causes(hub).0, "basis_unchanged");
    // The interfaces change and nobody checks again.
    define_joint(hub, 4);
    let (class, found) = causes(hub);
    assert_eq!(class, "basis_changed");
    assert!(
        found.iter().any(|cause| cause.contains("interfaces")),
        "{found:?}"
    );
    // The assembly is checked again: the result read an older check.
    ok(assembly_check(hub, &first));
    let (class, found) = causes(hub);
    assert_eq!(class, "basis_changed");
    assert!(
        found
            .iter()
            .any(|cause| cause.contains("newer assembly check")),
        "{found:?}"
    );
}

/// A clock that is stepped back a millisecond each time it is read.
struct SteppingBack(Arc<AtomicU64>);

impl harness_core::hub::Clock for SteppingBack {
    fn now_ms(&self) -> u64 {
        self.0.fetch_sub(1, Ordering::Relaxed)
    }
}

#[test]
fn a_pass_uses_one_clock_read_for_its_basis_and_its_record() {
    let root = tempfile::tempdir().unwrap();
    let hub = Hub::with_clock(
        root.path(),
        Box::new(SteppingBack(Arc::new(AtomicU64::new(START)))),
    )
    .with_shop(TenantId::parse("shop").unwrap())
    .with_assembly_worker(Box::new(Boxes))
    .with_design_worker(Box::new(Designer {
        drift: Arc::new(AtomicBool::new(false)),
    }));
    let f = box_fixture(&hub);
    let first = digest(
        &ok(revise(&hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    require(&hub, cost_requirement());
    ok(pass(&hub, "mario", &first, Level::Concept));
}

/// Opens a study of the box with one candidate, then concludes it. Returns
/// the packet's text.
fn packet_of(hub: &Hub, name: &str, revision: &Digest) -> String {
    let study = |command| product(hub, "agent-1", ProductCommand::Study(command));
    ok(study(StudyCommand::Open {
        study: StudyId::parse(name).unwrap(),
        content: serde_json::from_value(json!({
            "product": "box", "question": "How many screws?", "fixed": [],
            "measures": [{ "measure": "distinct_items", "better": "lower" }],
            "budget": { "max_candidates": 5, "wall_minutes": 60 }
        }))
        .unwrap(),
    }));
    ok(study(StudyCommand::AddCandidate {
        study: StudyId::parse(name).unwrap(),
        revision: revision.clone(),
        spend: Reported {
            worker_seconds: Some(0),
            model_cents: Some(0),
        },
        note: None,
    }));
    ok(study(StudyCommand::Conclude {
        study: StudyId::parse(name).unwrap(),
    }))
    .metadata["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn the_packet_says_when_a_finalists_assembly_check_predates_the_interfaces() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    ok(assembly_check(hub, &first));
    define_joint(hub, 4);
    let packet = packet_of(hub, "fit", &first);
    assert!(
        packet.contains("the assembly check was run before the product's interfaces last changed"),
        "{packet}"
    );
}

#[test]
fn the_packet_says_when_a_finalist_rests_on_an_assumption_since_answered_differently() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    let wall = assume(hub, "Is the wall timber?", &first);
    let study = |command| product(hub, "agent-1", ProductCommand::Study(command));
    ok(study(StudyCommand::Open {
        study: StudyId::parse("walls").unwrap(),
        content: serde_json::from_value(json!({
            "product": "box", "question": "How many screws?", "fixed": [],
            "measures": [{ "measure": "distinct_items", "better": "lower" }],
            "budget": { "max_candidates": 5, "wall_minutes": 60 }
        }))
        .unwrap(),
    }));
    ok(study(StudyCommand::AddCandidate {
        study: StudyId::parse("walls").unwrap(),
        revision: first.clone(),
        spend: Reported {
            worker_seconds: Some(0),
            model_cents: Some(0),
        },
        note: None,
    }));
    answer(hub, &wall, Some("No, brick."));
    let packet = ok(study(StudyCommand::Conclude {
        study: StudyId::parse("walls").unwrap(),
    }))
    .metadata["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let not_proven = &packet
        [packet.find("## What is not proven").unwrap()..packet.find("## Finalists").unwrap()];
    assert!(
        not_proven.contains("rests on an assumption that was answered differently: Is the wall timber? Assumed: Yes. Answered: No, brick."),
        "{packet}"
    );
}

#[test]
fn pilot_reports_a_substituted_line_of_its_build_as_a_finding_a_person_may_accept() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    catalogue(
        hub,
        "bolt",
        json!({ "name": "M5 bolt", "class": "bolt", "attributes": {} }),
    );
    let plate = Item::PartRevision(f.plate.clone());
    let screw = Item::Catalogue(CatalogueId::parse("screw").unwrap());
    let build = BuildId::parse("unit-1").unwrap();
    let run = |command| ok(product(hub, "mario", ProductCommand::Build(command)));
    run(BuildCommand::Start {
        build: build.clone(),
        revision: first.clone(),
        quantity: 1,
    });
    run(BuildCommand::Substitute {
        build: build.clone(),
        line: line(screw.clone()),
        with: Item::Catalogue(CatalogueId::parse("bolt").unwrap()),
        reason: "Out of screws.".into(),
    });
    run(BuildCommand::SetStatus {
        build: build.clone(),
        line: line(plate),
        status: Status::Received,
        source: Some(Source::Offer {
            offer: f.plate_offer.clone(),
            order_reference: None,
        }),
    });
    run(BuildCommand::SetStatus {
        build: build.clone(),
        line: line(screw),
        status: Status::Received,
        source: Some(Source::Stock {
            note: "Bolts from the shelf.".into(),
        }),
    });
    run(BuildCommand::Finish {
        build: build.clone(),
    });
    let pilot = check(hub, &first, Level::Pilot);
    let found = pilot.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| {
            condition["key"]
                .as_str()
                .unwrap()
                .starts_with("build:unit-1:substituted:")
        })
        .unwrap_or_else(|| panic!("no substitution finding in {pilot:#?}"))
        .clone();
    assert_eq!(found["acceptable"], true);
    let text = found["text"].as_str().unwrap();
    assert!(
        text.contains("M5 x 16 screw") && text.contains("M5 bolt"),
        "{text}"
    );
    let key = found["key"].as_str().unwrap().to_owned();
    ok(accept(hub, "mario", &first, Level::Pilot, &key));
    assert!(keys(&check(hub, &first, Level::Pilot), "met").contains(&key));
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn an_acceptance_counts_only_while_the_finding_is_about_what_it_accepted() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = with_unweighed_label(hub, &f);
    ok(assembly_check(hub, &first));
    accept_unchecked_lines(hub, &first);
    let mass = "assembly:mass:uncertain";
    let accepted = ok(accept(hub, "mario", &first, Level::Prototype, mass));
    assert!(keys(&check(hub, &first, Level::Prototype), "met").contains(mass));
    let tenant = actor("mario").tenant;
    let recorded = hub.state(&tenant).unwrap().products.gates.acceptances
        [&Digest::parse(accepted.metadata["acceptance"].as_str().unwrap()).unwrap()]
        .content
        .clone();
    assert!(recorded.about.is_some());

    // A later check with the same key but another finding (here a forged
    // record whose mass finding names another line): the acceptance no
    // longer counts, and a new one may be recorded.
    let mut content = hub
        .state(&tenant)
        .unwrap()
        .products
        .assembly
        .latest(&first)
        .unwrap()
        .content
        .clone();
    for result in &mut content.checks {
        if result.check == "mass" {
            result.finding = format!("{} Another line too.", result.finding);
        }
    }
    let log = FsEventLog::new(w.root.path());
    log.append_all(
        &tenant,
        &ActorId::parse("agent-1").unwrap(),
        START,
        None,
        vec![EventKind::Product {
            record: ProductEvent::Assembly {
                record: harness_core::assembly::AssemblyEvent::Checked { content },
            },
        }],
    )
    .unwrap();
    let reopened = open(w.root.path(), &w.clock, &w.drift);
    let prototype = check(&reopened, &first, Level::Prototype);
    assert!(keys(&prototype, "missing").contains(mass), "{prototype:#?}");
    ok(accept(&reopened, "mario", &first, Level::Prototype, mass));
    assert!(keys(&check(&reopened, &first, Level::Prototype), "met").contains(mass));

    // An acceptance recorded without what it accepted, as an earlier build
    // wrote it, replays but counts for nothing.
    let mut old = recorded;
    old.about = None;
    old.reason = "Recorded before acceptances named what they accept.".into();
    let state = forge(
        w.root.path(),
        "mario",
        ProductEvent::Gate {
            record: GateEvent::Accepted {
                acceptance: old.id().unwrap(),
                content: old,
            },
        },
    )
    .unwrap();
    assert_eq!(state.products.gates.acceptances.len(), 5);
}

#[test]
fn a_step_import_into_a_baselined_product_with_no_reason_is_refused_before_the_worker_reads_it() {
    let w = world();
    let hub = &w.hub;
    let f = box_fixture(hub);
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    require(hub, cost_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    // The stand-in worker refuses every file, so a worker error would show.
    refused(
        &product(
            hub,
            "mario",
            ProductCommand::Assembly(AssemblyCommand::ImportStep {
                change: None,
                product: box_id(),
                step: harness_core::design::FileBytes(b"ISO-10303-21;".to_vec()),
            }),
        ),
        "is baselined",
    );
}
