//! Product development step 7 proof: a stand-in agent submits 50 candidates;
//! the hub ranks them, gives the failed ones no rank, stops at the budget and
//! produces a packet that lists what is not proven. See
//! docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::build::BuildCommand;
use harness_core::event::EventKind;
use harness_core::exchange::{self, Format};
use harness_core::gate::{ChangeRequest, GateCommand, Level};
use harness_core::product::{ProductCommand, ProductEvent, ProductRevisionContent};
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::study::{Evaluation, Reported, Spend, StudyCommand, StudyContent, StudyEvent};
use harness_core::verification::{Outcome, VerificationCommand, VerificationEvent};
use harness_core::{BuildId, Command, Digest, Hub, ProductId, StudyId, ToolResult};
use serde_json::{json, Value};

mod common;
use common::*;

fn study(hub: &Hub, who: &str, command: StudyCommand) -> ToolResult {
    product(hub, who, ProductCommand::Study(command))
}

fn id(text: &str) -> StudyId {
    StudyId::parse(text).unwrap()
}

/// Four catalogue items. Three have a matching offer; the bracket has none.
/// Screws: 10 for $1.00 ex GST. Washers: 100 for $2.00. Nuts: 20 for $3.00.
fn fixture(hub: &Hub) -> Digest {
    ok(declare_policy(hub, "mario", &["mario"]));
    for (item, offer) in [
        ("screw", Some((115, 10))),
        ("washer", Some((230, 100))),
        ("nut", Some((345, 20))),
        ("bracket", None),
    ] {
        catalogue(
            hub,
            item,
            json!({ "name": item, "class": "hardware", "attributes": { "size": { "text": "M5" } } }),
        );
        if let Some((cents, pack)) = offer {
            ok(product(
                hub,
                "agent-1",
                ProductCommand::Sourcing(SourcingCommand::RecordOffer {
                    spec: serde_json::from_value(json!({
                        "item": { "catalogue": item }, "supplier": "fastener-co", "url": format!("https://example.com/{item}"),
                        "price": { "minor_units": cents, "currency": "NZD", "gst": "included" },
                        "pack": { "value": pack, "unit": "each" }, "attributes": { "size": { "text": "M5" } }
                    }))
                    .unwrap(),
                    capture: format!("<html>{item}</html>").into_bytes(),
                    capture_media_type: "text/html".into(),
                }),
            ));
        }
    }
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: stand(),
            name: "Stand".into(),
        },
    ));
    require(
        hub,
        json!({
            "product": "stand", "statement": "No more than two different items.", "source": "Brief",
            "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 2 }
        }),
    )
}

fn content(fixed: &[&Digest], max_candidates: u32) -> Value {
    json!({
        "product": "stand",
        "question": "Which mix of hardware is cheapest, and what does a second item cost?",
        "fixed": fixed,
        "measures": [
            { "measure": "cost_at", "build_quantity": 1, "better": "lower" },
            { "measure": "distinct_items", "better": "higher" }
        ],
        "budget": { "max_candidates": max_candidates, "wall_minutes": 60 }
    })
}

fn open_study(hub: &Hub, name: &str, content: Value) -> ToolResult {
    study(
        hub,
        "agent-1",
        StudyCommand::Open {
            study: id(name),
            content: serde_json::from_value(content).unwrap(),
        },
    )
}

/// What candidate `i` is made of, and what the hub should find, worked out here independently.
struct Design {
    lines: Value,
    /// Cost to buy one, in cents ex GST. `None` when a line has no price.
    cost: Option<u64>,
    distinct: u64,
}

fn design(i: u64) -> Design {
    let screws = i % 25 + 1;
    let mut lines = vec![
        json!({ "designator": "F1", "item": { "catalogue": "screw" }, "quantity": { "value": screws, "unit": "each" }, "route": "buy" }),
    ];
    let mut cost = Some(screws.div_ceil(10) * 100);
    let mut add = |designator: &str, item: &str, count: u64, cents: Option<u64>| {
        lines.push(json!({ "designator": designator, "item": { "catalogue": item }, "quantity": { "value": count, "unit": "each" }, "route": "buy" }));
        cost = cost.zip(cents).map(|(total, more)| total + more);
    };
    if i.is_multiple_of(2) {
        add("F2", "washer", 4, Some(200));
    }
    if i.is_multiple_of(5) {
        add("F3", "nut", 2, Some(300));
    }
    if i % 11 == 10 {
        add("F4", "bracket", 1, None);
    }
    let distinct = lines.len() as u64;
    Design {
        lines: json!(lines),
        cost,
        distinct,
    }
}

fn revise(hub: &Hub, parent: Option<Digest>, lines: Value) -> Digest {
    digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Revise {
                change: None,
                product: stand(),
                parent,
                lines: serde_json::from_value(lines).unwrap(),
            },
        )),
        "product_revision",
    )
}

fn add(hub: &Hub, name: &str, revision: &Digest, spend: Spend) -> ToolResult {
    study(
        hub,
        "agent-1",
        StudyCommand::AddCandidate {
            study: id(name),
            revision: revision.clone(),
            spend: Reported {
                worker_seconds: Some(spend.worker_seconds),
                model_cents: Some(spend.model_cents),
            },
            note: None,
        },
    )
}

fn digests(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn fifty_candidates_are_ranked_the_failed_ones_are_not_and_the_packet_says_what_is_not_proven() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let requirement = fixture(&hub);
    ok(open_study(&hub, "hardware", content(&[&requirement], 50)));

    // The stand-in agent: fifty designs, each a product revision, each added as a candidate.
    let mut parent = None;
    let mut candidates: Vec<(Digest, Design)> = Vec::new();
    for i in 0..50 {
        let made = design(i);
        let revision = revise(&hub, parent.clone(), made.lines.clone());
        if i == 0 {
            // It did not know where the stand will be used, so it assumed and carried on.
            ok(product(
                &hub,
                "agent-1",
                ProductCommand::Verify(VerificationCommand::RecordAssumption {
                    content: serde_json::from_value(json!({ "product": "stand", "question": "Is the stand used outdoors?", "assumed": "No." })).unwrap(),
                    revisions: vec![revision.clone()],
                }),
            ));
        }
        let added = ok(add(&hub, "hardware", &revision, Spend::default()));
        // The hub's own verdict, against what this test worked out by itself.
        let should_rank = made.distinct <= 2 && made.cost.is_some();
        assert_eq!(
            added.metadata["ranked"], should_rank,
            "candidate {i}: {added:#?}"
        );
        assert_eq!(
            added.metadata["evaluation"]["measures"][0]["value"],
            json!(made.cost),
            "candidate {i}"
        );
        assert_eq!(
            added.metadata["evaluation"]["measures"][1]["value"], made.distinct,
            "candidate {i}"
        );
        assert_eq!(added.metadata["candidates_left"], 49 - i);
        parent = Some(revision.clone());
        candidates.push((revision, made));
    }

    // The budget is spent: the fifty-first is refused and nothing is written.
    let extra = revise(&hub, parent.clone(), design(1).lines);
    let seq = hub.state(&actor("mario").tenant).unwrap().seq;
    refused(
        &add(&hub, "hardware", &extra, Spend::default()),
        "budget of 50 candidate(s)",
    );
    assert_eq!(hub.state(&actor("mario").tenant).unwrap().seq, seq);

    // The expected result, worked out here: rank by cost, then by more items, then by hash.
    let mut ranked: Vec<(u64, i64, String)> = candidates
        .iter()
        .filter(|(_, made)| made.distinct <= 2)
        .filter_map(|(revision, made)| {
            Some((made.cost?, -(made.distinct as i64), revision.to_string()))
        })
        .collect();
    ranked.sort();
    let expected_ranking: Vec<String> = ranked
        .iter()
        .map(|(_, _, revision)| revision.clone())
        .collect();
    let expected_finalists: Vec<String> = ranked
        .iter()
        .filter(|mine| {
            !ranked.iter().any(|other| {
                other.0 <= mine.0 && other.1 <= mine.1 && (other.0 < mine.0 || other.1 < mine.1)
            })
        })
        .map(|(_, _, revision)| revision.clone())
        .collect();
    let expected_unranked: Vec<String> = candidates
        .iter()
        .filter(|(_, made)| made.distinct > 2 || made.cost.is_none())
        .map(|(revision, _)| revision.to_string())
        .collect();
    assert_eq!((expected_ranking.len(), expected_unranked.len()), (42, 8));
    // Two kinds of finalist: one item for $1.00, or two items for $3.00.
    let kinds: BTreeSet<(u64, i64)> = ranked
        .iter()
        .filter(|(_, _, revision)| expected_finalists.contains(revision))
        .map(|(cost, items, _)| (*cost, -items))
        .collect();
    assert_eq!(kinds, BTreeSet::from([(100, 1), (300, 2)]));

    let shown = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Show {
            study: id("hardware"),
        },
    ));
    assert_eq!(digests(&shown.metadata["ranking"]), expected_ranking);
    assert_eq!(shown.metadata["budget_used"]["candidates"], 50);

    let concluded = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Conclude {
            study: id("hardware"),
        },
    ));
    assert_eq!(digests(&concluded.metadata["ranking"]), expected_ranking);
    assert_eq!(
        digests(&concluded.metadata["finalists"]),
        expected_finalists
    );
    assert_eq!(digests(&concluded.metadata["unranked"]), expected_unranked);

    // The packet is stored as an artifact, and says what is not proven before anything else.
    let packet = concluded.metadata["text"].as_str().unwrap();
    assert_eq!(
        hub.artifact(&actor("mario").tenant, &digest(&concluded, "packet"))
            .unwrap(),
        packet.as_bytes()
    );
    let at = |heading: &str| {
        packet
            .find(heading)
            .unwrap_or_else(|| panic!("no {heading:?} in the packet:\n{packet}"))
    };
    assert!(at("## What is not proven") < at("## Finalists"));
    assert!(at("## Finalists") < at("## Not ranked"));
    let first = &expected_finalists[0][..12];
    for needle in [
        "A cost comes from supplier offers and shop quotes, not from money paid.",
        &format!("Candidate {first}: 1 requirement(s) are verified by analysis only. Nothing was measured."),
        &format!("Candidate {first}: no unit has been built."),
        &format!("Candidate {first}: no assembly check was run"),
        &format!("Candidate {first} rests on an open assumption: Is the stand used outdoors?"),
        "- Question: Is the stand used outdoors? Assumed: No.",
        "No renders are included",
    ] {
        assert!(packet.contains(needle), "the packet does not say {needle:?}:\n{packet}");
    }
    let section = |from: &str, to: &str| &packet[at(from)..at(to)];
    assert_eq!(
        section("## Finalists", "## Verification")
            .matches("| `")
            .count(),
        expected_finalists.len()
    );
    assert_eq!(
        section("## Not ranked", "## Ranking")
            .matches("| `")
            .count(),
        8
    );
    assert!(section("## Not ranked", "## Ranking").contains("the cost is incomplete"));
    assert!(section("## Not ranked", "## Ranking")
        .contains("the product has 3 different item(s); the limit is 2"));
    assert_eq!(packet[at("## Ranking")..].matches(". `").count(), 42);

    // A concluded study takes no more candidates and cannot be concluded twice.
    refused(
        &add(&hub, "hardware", &extra, Spend::default()),
        "is concluded",
    );
    refused(
        &study(
            &hub,
            "agent-1",
            StudyCommand::Conclude {
                study: id("hardware"),
            },
        ),
        "is concluded",
    );

    // Choosing is a person's decision, among the finalists only.
    let choose = |who: &str, revision: &str| {
        study(
            &hub,
            who,
            StudyCommand::Choose {
                study: id("hardware"),
                revision: Digest::parse(revision).unwrap(),
            },
        )
    };
    refused(
        &choose("agent-1", &expected_finalists[0]),
        "not a declared approver",
    );
    refused(
        &choose("mario", &expected_unranked[0]),
        "not one of the finalists",
    );
    let also_ran = expected_ranking
        .iter()
        .find(|revision| !expected_finalists.contains(revision))
        .unwrap();
    refused(&choose("mario", also_ran), "not one of the finalists");
    ok(choose("mario", expected_finalists.last().unwrap()));
    refused(&choose("mario", &expected_finalists[0]), "already chosen");

    // Each gate was recorded as a result, so the matrix agrees with the study.
    let matrix = ok(product(
        &hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::Matrix {
            revision: Digest::parse(&expected_ranking[0]).unwrap(),
        }),
    ));
    assert_eq!(
        matrix.metadata["requirements"][0]["state"],
        "verified_by_analysis"
    );
    let failed = ok(product(
        &hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::Matrix {
            revision: candidates[0].0.clone(),
        }),
    ));
    assert_eq!(failed.metadata["requirements"][0]["state"], "failed");

    // All of it replays from the log.
    let live = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(
        live.products.studies.studies[&id("hardware")]
            .candidates
            .len(),
        50
    );
    let reopened = open(dir.path(), &clock);
    assert_eq!(reopened.state(&actor("mario").tenant).unwrap(), live);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn a_study_stops_at_its_time_and_spend_and_refuses_what_it_cannot_judge() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let requirement = fixture(&hub);

    // A study without a budget cannot even be written down.
    let mut no_budget = content(&[&requirement], 5);
    no_budget.as_object_mut().unwrap().remove("budget");
    assert!(serde_json::from_value::<StudyContent>(no_budget).is_err());

    // A proposal, or a requirement the hub cannot check, is not a gate.
    let proposal = digest(
        &ok(product(&hub, "agent-1", ProductCommand::Verify(VerificationCommand::AddRequirement {
            content: serde_json::from_value(json!({ "product": "stand", "statement": "Costs under $5.", "source": "Brief", "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 500 } })).unwrap(),
        }))),
        "requirement",
    );
    let untestable = digest(
        &ok(product(&hub, "agent-1", ProductCommand::Verify(VerificationCommand::AddRequirement {
            content: serde_json::from_value(json!({ "product": "stand", "statement": "Looks tidy.", "source": "Mario", "method": "demonstration" })).unwrap(),
        }))),
        "requirement",
    );
    ok(product(
        &hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::ConfirmRequirement {
            requirement: untestable.clone(),
        }),
    ));
    let with = |change: &dyn Fn(&mut Value)| {
        let mut value = content(&[&requirement], 5);
        change(&mut value);
        open_study(&hub, "bad", value)
    };
    refused(
        &open_study(&hub, "bad", content(&[&proposal], 5)),
        "confirmed requirement of this product with a check",
    );
    refused(
        &open_study(&hub, "bad", content(&[&untestable], 5)),
        "confirmed requirement of this product with a check",
    );
    refused(
        &open_study(&hub, "bad", content(&[&requirement, &requirement], 5)),
        "named twice",
    );
    refused(
        &with(&|v| v["budget"]["max_candidates"] = json!(0)),
        "allow 1 to",
    );
    refused(
        &with(&|v| v["budget"]["wall_minutes"] = json!(0)),
        "at least one minute",
    );
    refused(&with(&|v| v["measures"] = json!([])), "give 1 to");
    refused(
        &with(&|v| v["measures"][1] = v["measures"][0].clone()),
        "different measures",
    );
    refused(
        &with(&|v| v["measures"][0]["build_quantity"] = json!(0)),
        "build quantity is zero",
    );
    refused(&with(&|v| v["product"] = json!("missing")), "not found");
    refused(&with(&|v| v["question"] = json!(" ")), "empty");

    let mut limited = content(&[&requirement], 5);
    limited["budget"]["max_model_cents"] = json!(100);
    limited["budget"]["max_worker_seconds"] = json!(60);
    ok(open_study(&hub, "limited", limited.clone()));
    refused(&open_study(&hub, "limited", limited), "already exists");
    refused(
        &study(
            &hub,
            "agent-1",
            StudyCommand::Conclude {
                study: id("limited"),
            },
        ),
        "no candidates",
    );

    let first = revise(&hub, None, design(1).lines);
    let second = revise(&hub, Some(first.clone()), design(3).lines);
    let third = revise(&hub, Some(second.clone()), design(7).lines);
    let spend = |worker_seconds, model_cents| Spend {
        worker_seconds,
        model_cents,
    };
    ok(add(&hub, "limited", &first, spend(20, 60)));
    refused(
        &add(&hub, "limited", &first, spend(0, 0)),
        "already a candidate",
    );
    refused(
        &add(&hub, "limited", &Digest::of(b"missing"), spend(0, 0)),
        "not found",
    );
    // Reported spend counts against the budget: 60 + 50 cents is over 100.
    refused(
        &add(&hub, "limited", &second, spend(10, 50)),
        "over its model spend",
    );
    refused(
        &add(&hub, "limited", &second, spend(41, 10)),
        "over its worker time",
    );
    ok(add(&hub, "limited", &second, spend(40, 40)));

    // After an hour the study takes nothing more, whatever else is left.
    clock.store(START + 60 * 60_000, Ordering::Relaxed);
    refused(
        &add(&hub, "limited", &third, spend(0, 0)),
        "60 minute(s) of study limited are spent",
    );
    let shown = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Show {
            study: id("limited"),
        },
    ));
    assert_eq!(
        shown.metadata["budget_used"],
        json!({ "candidates": 2, "minutes": 60, "reported_worker_seconds": 60, "reported_model_cents": 100 })
    );
    // It can still be concluded with what it has.
    let concluded = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Conclude {
            study: id("limited"),
        },
    ));
    assert_eq!(concluded.metadata["ranking"].as_array().unwrap().len(), 2);

    // A candidate of another product is not a candidate of this study.
    ok(product(
        &hub,
        "mario",
        ProductCommand::Create {
            product: ProductId::parse("other").unwrap(),
            name: "Other".into(),
        },
    ));
    let other = digest(
        &ok(product(
            &hub,
            "agent-1",
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("other").unwrap(),
                parent: None,
                lines: serde_json::from_value(design(1).lines).unwrap(),
            },
        )),
        "product_revision",
    );
    ok(open_study(&hub, "third", content(&[], 5)));
    refused(
        &add(&hub, "third", &other, spend(0, 0)),
        "not a revision of product stand",
    );
    refused(
        &study(
            &hub,
            "mario",
            StudyCommand::Choose {
                study: id("third"),
                revision: first,
            },
        ),
        "not concluded yet",
    );
    refused(
        &study(
            &hub,
            "agent-1",
            StudyCommand::Show {
                study: id("missing"),
            },
        ),
        "not found",
    );
}

#[test]
fn a_spend_left_out_is_refused_when_the_study_has_that_budget() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let mut limited = content(&[], 10);
    limited["budget"]["max_model_cents"] = json!(100);
    limited["budget"]["max_worker_seconds"] = json!(60);
    ok(open_study(&hub, "limited", limited));
    ok(open_study(&hub, "open", content(&[], 10)));
    let first = revise(&hub, None, design(0).lines);
    let reported = |study_name: &str, worker_seconds, model_cents| {
        study(
            &hub,
            "agent-1",
            StudyCommand::AddCandidate {
                study: id(study_name),
                revision: first.clone(),
                spend: Reported {
                    worker_seconds,
                    model_cents,
                },
                note: None,
            },
        )
    };
    refused(
        &reported("limited", None, Some(1)),
        "has a worker time budget",
    );
    refused(
        &reported("limited", Some(1), None),
        "has a model spend budget",
    );
    // A study with no such budget takes a left-out figure as zero.
    ok(reported("open", None, None));
    ok(reported("limited", Some(0), Some(0)));
}

#[test]
fn a_reported_spend_too_large_to_add_is_refused_and_show_says_it_is_not_known() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let mut limited = content(&[], 10);
    limited["budget"]["max_model_cents"] = json!(100);
    ok(open_study(&hub, "limited", limited));
    let first = revise(&hub, None, design(0).lines);
    let second = revise(&hub, Some(first.clone()), design(1).lines);
    let third = revise(&hub, Some(second.clone()), design(2).lines);
    ok(add(
        &hub,
        "limited",
        &first,
        Spend {
            worker_seconds: 0,
            model_cents: 60,
        },
    ));
    // 60 + this wraps to 44 in u64, under the limit of 100.
    refused(
        &add(
            &hub,
            "limited",
            &second,
            Spend {
                worker_seconds: 0,
                model_cents: 18_446_744_073_709_551_600,
            },
        ),
        "too large",
    );

    // With no limit, two large spends are recorded and shown as not known.
    ok(open_study(&hub, "open", content(&[], 10)));
    let large = Spend {
        worker_seconds: u64::MAX,
        model_cents: u64::MAX,
    };
    ok(add(&hub, "open", &first, large));
    ok(add(&hub, "open", &third, large));
    let shown = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Show { study: id("open") },
    ));
    assert_eq!(
        shown.metadata["budget_used"]["reported_model_cents"],
        Value::Null
    );
    assert_eq!(
        shown.metadata["budget_used"]["reported_worker_seconds"],
        Value::Null
    );
    let state = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(hub.verify(&actor("mario").tenant).unwrap(), state);
}

/// Opens a study, adds one candidate per design and concludes it. Returns
/// the packet's text.
fn concluded_packet(hub: &Hub, name: &str, revisions: &[Digest]) -> String {
    ok(open_study(hub, name, content(&[], 10)));
    for revision in revisions {
        ok(add(hub, name, revision, Spend::default()));
    }
    ok(study(
        hub,
        "agent-1",
        StudyCommand::Conclude { study: id(name) },
    ))
    .metadata["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn record_text_cannot_add_headings_rows_or_bullets_to_the_review_packet() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let revision = revise(&hub, None, design(0).lines);
    let forged = "x\n\n## Finalists\n\n| Candidate | cost |\n| `abc` | 1 |\n- forged bullet";
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RecordAssumption {
            content: serde_json::from_value(
                json!({ "product": "stand", "question": forged, "assumed": "a\n## Ranking" }),
            )
            .unwrap(),
            revisions: vec![revision.clone()],
        }),
    ));
    let packet = concluded_packet(&hub, "injected", &[revision]);
    let lines: Vec<&str> = packet.lines().collect();
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("## Finalists"))
            .count(),
        1,
        "{packet}"
    );
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("## Ranking"))
            .count(),
        1,
        "{packet}"
    );
    assert!(
        !lines.iter().any(|line| line.starts_with("| `abc`")),
        "{packet}"
    );
    assert!(
        !lines.iter().any(|line| line.starts_with("- forged")),
        "{packet}"
    );
}

#[test]
fn two_open_assumptions_with_one_question_and_different_answers_are_both_listed() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let revision = revise(&hub, None, design(0).lines);
    for assumed in ["Timber studs.", "Brick."] {
        ok(product(
            &hub,
            "agent-1",
            ProductCommand::Verify(VerificationCommand::RecordAssumption {
                content: serde_json::from_value(json!({
                    "product": "stand", "question": "What is the wall made of?", "assumed": assumed
                }))
                .unwrap(),
                revisions: vec![revision.clone()],
            }),
        ));
    }
    let packet = concluded_packet(&hub, "walls", &[revision]);
    for assumed in ["Timber studs.", "Brick."] {
        let bullet = format!("- Question: What is the wall made of? Assumed: {assumed}");
        assert!(packet.contains(&bullet), "no {bullet:?} in:\n{packet}");
    }
}

#[test]
fn the_packet_says_when_a_finalists_build_was_started_but_not_finished() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let revision = revise(&hub, None, design(0).lines);
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Build(BuildCommand::Start {
            build: BuildId::parse("unit-1").unwrap(),
            revision: revision.clone(),
            quantity: 1,
        }),
    ));
    let packet = concluded_packet(&hub, "started", std::slice::from_ref(&revision));
    let label = &revision.as_str()[..12];
    // A time is printed as a UTC date and time beside the milliseconds.
    assert!(
        packet.contains(&format!(
            "Candidate {label}: its figures were computed when it was added, at 2026-11-30 00:53:20 UTC ({START} ms Unix time)."
        )),
        "{packet}"
    );
    assert!(
        packet.contains(&format!(
            "Candidate {label}: a build was started but not finished, so no unit has been built."
        )),
        "{packet}"
    );
}

#[test]
fn a_forged_candidate_is_refused_on_replay() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let requirement = fixture(&hub);
    ok(open_study(&hub, "forged", content(&[&requirement], 10)));
    let first = revise(&hub, None, design(1).lines);
    let second = revise(&hub, Some(first.clone()), design(3).lines);
    assert_eq!(
        ok(add(&hub, "forged", &first, Spend::default())).metadata["ranked"],
        true
    );
    let state = hub.state(&actor("mario").tenant).unwrap();
    let honest_evaluation = state.products.studies.studies[&id("forged")].candidates[0]
        .evaluation
        .clone();
    let mut honest_result = state
        .products
        .verification
        .results
        .last()
        .unwrap()
        .content
        .clone();
    honest_result.product_revision = second.clone();

    let honest = honest(dir.path());
    let replay = |at_ms: u64, with_result: bool, evaluation: Evaluation| {
        let mut records = Vec::new();
        if with_result {
            records.push(ProductEvent::Verification {
                record: VerificationEvent::ResultRecorded {
                    content: honest_result.clone(),
                },
            });
        }
        records.push(ProductEvent::Study {
            record: StudyEvent::CandidateAdded {
                study: id("forged"),
                revision: second.clone(),
                evaluation,
                spend: Spend::default(),
                note: None,
            },
        });
        TenantState::replay(&forged(dir.path(), &honest, "agent-1", at_ms, records)).map(|_| ())
    };
    let refused_with = |result: Result<(), harness_core::Error>, needle: &str| {
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains(needle),
            "{error} does not mention {needle:?}"
        );
    };

    // The same evaluation and its result, inside the study's time: replays.
    replay(START, true, honest_evaluation.clone()).unwrap();
    // A note's text rules are checked when it is written, not on replay.
    let with_note = |note: &str| {
        TenantState::replay(&forged(
            dir.path(),
            &honest,
            "agent-1",
            START,
            vec![
                ProductEvent::Verification {
                    record: VerificationEvent::ResultRecorded {
                        content: honest_result.clone(),
                    },
                },
                ProductEvent::Study {
                    record: StudyEvent::CandidateAdded {
                        study: id("forged"),
                        revision: second.clone(),
                        evaluation: honest_evaluation.clone(),
                        spend: Spend::default(),
                        note: Some(note.to_owned()),
                    },
                },
            ],
        ))
        .map(|_| ())
    };
    with_note("Lighter plate.").unwrap();
    with_note("   ").unwrap();
    with_note(&"x".repeat(300)).unwrap();
    // After the study's time.
    refused_with(
        replay(START + 61 * 60_000, true, honest_evaluation.clone()),
        "minute(s) of study",
    );
    // No hub result behind the gate.
    refused_with(
        replay(START, false, honest_evaluation.clone()),
        "is not the hub result recorded for it",
    );
    // A gate that does not cover the fixed requirements.
    let mut bad = honest_evaluation.clone();
    bad.gates.clear();
    refused_with(
        replay(START, true, bad),
        "its gates are not the study's fixed requirements in order",
    );
    // A measure the study does not rank by.
    let mut bad = honest_evaluation.clone();
    bad.measures[0].name = "made_up".into();
    refused_with(replay(START, true, bad), "measures");
    // Ranked with a failed gate.
    let mut bad = honest_evaluation.clone();
    bad.gates[0].outcome = Outcome::Failed;
    refused_with(replay(START, true, bad), "ranked");
    // Ranked with a measure that is not known.
    let mut bad = honest_evaluation.clone();
    bad.measures[0].value = None;
    refused_with(replay(START, true, bad), "ranked");
    // Not ranked with no reason.
    let mut bad = honest_evaluation;
    bad.ranked = false;
    refused_with(replay(START, true, bad), "ranked");
}

#[test]
fn the_packet_says_when_figures_were_computed_and_flags_one_that_changed() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let revision = revise(&hub, None, design(1).lines);
    ok(open_study(&hub, "dated", content(&[], 10)));
    ok(add(&hub, "dated", &revision, Spend::default()));
    // The screw offer is rejected and a dearer one recorded.
    let state = hub.state(&actor("mario").tenant).unwrap();
    let old = state
        .products
        .sourcing
        .offers
        .iter()
        .find(|(_, record)| {
            serde_json::to_value(&record.content.spec.item).unwrap()
                == json!({ "catalogue": "screw" })
        })
        .map(|(digest, _)| digest.clone())
        .unwrap();
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Sourcing(SourcingCommand::RecordOffer {
            spec: serde_json::from_value(json!({
                "item": { "catalogue": "screw" }, "supplier": "fastener-co", "url": "https://example.com/screw-2",
                "price": { "minor_units": 230, "currency": "NZD", "gst": "included" },
                "pack": { "value": 10, "unit": "each" }, "attributes": { "size": { "text": "M5" } }
            }))
            .unwrap(),
            capture: b"<html>dearer screws</html>".to_vec(),
            capture_media_type: "text/html".into(),
        }),
    ));
    ok(product(
        &hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::RejectOffer {
            offer: old,
            reason: "Discontinued.".into(),
        }),
    ));
    clock.store(START + 5 * 60_000, Ordering::Relaxed);
    let packet = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Conclude { study: id("dated") },
    ))
    .metadata["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let label = &revision.as_str()[..12];
    assert!(
        packet.contains(&format!(
            "Candidate {label}: its figures were computed when it was added, at 2026-11-30 00:53:20 UTC ({START} ms"
        )),
        "{packet}"
    );
    assert!(
        packet.contains(&format!(
            "Candidate {label}: cost_at_1_cents_ex_gst was $1.00 ex GST ($1.15 incl GST) when it was added; computed now it is $2.00 ex GST ($2.30 incl GST)."
        )),
        "{packet}"
    );
}

#[test]
fn a_study_whose_fixed_requirement_was_withdrawn_says_so_when_a_candidate_is_added() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let requirement = fixture(&hub);
    ok(open_study(&hub, "withdrawn", content(&[&requirement], 10)));
    ok(product(
        &hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::WithdrawRequirement {
            requirement,
            reason: "Not needed.".into(),
        }),
    ));
    let revision = revise(&hub, None, design(1).lines);
    refused(
        &add(&hub, "withdrawn", &revision, Spend::default()),
        "study withdrawn has a fixed requirement",
    );
}

#[test]
fn a_forged_conclusion_is_refused_on_replay() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let first = revise(&hub, None, design(1).lines);
    let second = revise(&hub, Some(first.clone()), design(0).lines);
    ok(open_study(&hub, "honest", content(&[], 10)));
    ok(add(&hub, "honest", &first, Spend::default()));
    ok(add(&hub, "honest", &second, Spend::default()));
    let packet = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: b"# a packet".to_vec(),
            media_type: "text/markdown".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    // The second candidate is ranked first, which its recorded figures do not give.
    let error = forge(
        dir.path(),
        "agent-1",
        ProductEvent::Study {
            record: StudyEvent::Concluded {
                study: id("honest"),
                ranking: vec![second.clone(), first.clone()],
                finalists: vec![second],
                unranked: Vec::new(),
                packet,
                lists: None,
            },
        },
    )
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("not what the recorded evaluations give"),
        "{error}"
    );
}

#[test]
fn record_text_never_starts_a_list_item_in_the_review_packet() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let revision = revise(&hub, None, design(0).lines);
    for question in ["~~~", "1. x"] {
        ok(product(
            &hub,
            "agent-1",
            ProductCommand::Verify(VerificationCommand::RecordAssumption {
                content: serde_json::from_value(
                    json!({ "product": "stand", "question": question, "assumed": "Yes." }),
                )
                .unwrap(),
                revisions: vec![revision.clone()],
            }),
        ));
    }
    let packet = concluded_packet(&hub, "markers", &[revision]);
    let questions =
        &packet[packet.find("## Open questions").unwrap()..packet.find("## Not ranked").unwrap()];
    let bullets: Vec<&str> = questions
        .lines()
        .filter(|line| line.starts_with("- "))
        .collect();
    assert_eq!(bullets.len(), 2, "{packet}");
    assert!(
        bullets.iter().all(|line| line.starts_with("- Question: ")),
        "{packet}"
    );
}

#[test]
fn a_lead_time_measure_is_not_known_while_a_line_uses_a_stale_offer() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    catalogue(
        &hub,
        "pin",
        json!({ "name": "pin", "class": "hardware", "attributes": { "size": { "text": "M5" } } }),
    );
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Sourcing(SourcingCommand::RecordOffer {
            spec: serde_json::from_value(json!({
                "item": { "catalogue": "pin" }, "supplier": "fastener-co", "url": "https://example.com/pin",
                "price": { "minor_units": 115, "currency": "NZD", "gst": "included" },
                "pack": { "value": 10, "unit": "each" }, "lead_time_days": 4,
                "attributes": { "size": { "text": "M5" } }
            }))
            .unwrap(),
            capture: b"<html>pin</html>".to_vec(),
            capture_media_type: "text/html".into(),
        }),
    ));
    // The offer is past its validity period when the study runs.
    clock.store(START + 31 * DAY_MS, Ordering::Relaxed);
    let revision = revise(
        &hub,
        None,
        json!([{ "designator": "F1", "item": { "catalogue": "pin" }, "quantity": { "value": 2, "unit": "each" }, "route": "buy" }]),
    );
    ok(open_study(
        &hub,
        "slow",
        json!({
            "product": "stand", "question": "Which arrives first?", "fixed": [],
            "measures": [{ "measure": "lead_time_at", "build_quantity": 1, "better": "lower" }],
            "budget": { "max_candidates": 5, "wall_minutes": 60 }
        }),
    ));
    let added = ok(add(&hub, "slow", &revision, Spend::default()));
    assert_eq!(added.metadata["ranked"], false, "{:?}", added.metadata);
    let evaluation = added.metadata["evaluation"].to_string();
    assert!(evaluation.contains("stale offer"), "{evaluation}");
}

#[test]
fn a_study_with_more_candidates_than_one_entry_lists_is_still_concluded_and_chosen_from() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    let first = revise(&hub, None, design(0).lines);
    ok(open_study(
        &hub,
        "wide",
        json!({
            "product": "stand", "question": "How many screws?", "fixed": [],
            "measures": [{ "measure": "distinct_items", "better": "lower" }],
            "budget": { "max_candidates": 2000, "wall_minutes": 600 }
        }),
    ));
    ok(add(&hub, "wide", &first, Spend::default()));
    let state = hub.state(&actor("mario").tenant).unwrap();
    let evaluation = state.products.studies.studies[&id("wide")].candidates[0]
        .evaluation
        .clone();
    // The rest go straight into the log, as the hub would write them: every
    // one has as many distinct items as the first, so all tie.
    let mut parent = first;
    let mut records = Vec::new();
    for count in 0..1_999u32 {
        let mut lines = design(0).lines;
        lines[0]["quantity"]["value"] = json!(count + 100);
        let content = ProductRevisionContent {
            product: ProductId::parse("stand").unwrap(),
            parent: Some(parent),
            lines: serde_json::from_value(lines).unwrap(),
        };
        let revision = content.id().unwrap();
        parent = revision.clone();
        records.push(ProductEvent::RevisionCreated {
            revision: revision.clone(),
            content,
        });
        records.push(ProductEvent::Study {
            record: StudyEvent::CandidateAdded {
                study: id("wide"),
                revision,
                evaluation: evaluation.clone(),
                spend: Spend::default(),
                note: None,
            },
        });
    }
    append_forged(dir.path(), "agent-1", START, records);

    let hub = open(dir.path(), &clock);
    let concluded = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Conclude { study: id("wide") },
    ));
    assert_eq!(
        concluded.metadata["finalists"].as_array().unwrap().len(),
        2_000
    );
    // The entry names its lists by digest, and they are read back in full.
    let last = honest(dir.path()).pop().unwrap();
    let EventKind::Product {
        record:
            ProductEvent::Study {
                record: StudyEvent::Concluded { ranking, lists, .. },
            },
    } = &last.body.kind
    else {
        panic!("not a conclusion: {last:?}");
    };
    assert!(ranking.is_empty() && lists.is_some());
    let shown = ok(study(
        &hub,
        "agent-1",
        StudyCommand::Show { study: id("wide") },
    ));
    assert_eq!(shown.metadata["ranking"], concluded.metadata["ranking"]);
    let chosen: Digest =
        serde_json::from_value(concluded.metadata["finalists"][1_500].clone()).unwrap();
    ok(study(
        &hub,
        "mario",
        StudyCommand::Choose {
            study: id("wide"),
            revision: chosen,
        },
    ));

    // A digest of other lists than the evaluations give is refused.
    let mut forged = honest(dir.path());
    let packet = concluded.artifacts[0].clone();
    forged.truncate(forged.len() - 2);
    let state = TenantState::replay(&forged).unwrap();
    let error = state
        .products
        .studies
        .check(
            &StudyEvent::Concluded {
                study: id("wide"),
                ranking: Vec::new(),
                finalists: Vec::new(),
                unranked: Vec::new(),
                packet: packet.clone(),
                lists: Some(packet),
            },
            &state.products,
            &state.artifacts,
        )
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("not what the recorded evaluations give"),
        "{error}"
    );
}

#[test]
fn a_candidate_added_before_its_price_is_judged_again_the_way_the_hub_says() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    fixture(&hub);
    // It holds a bracket, which nobody has priced.
    let lines = design(10).lines;
    let first = revise(&hub, None, lines.clone());
    ok(open_study(&hub, "price", content(&[], 5)));
    let added = ok(add(&hub, "price", &first, Spend::default()));
    assert_eq!(added.metadata["ranked"], false);
    let advice = "record them as a new revision with product.revise";
    assert!(added.next_actions.join(" ").contains(advice), "{added:#?}");
    offer(
        &hub,
        json!({
            "item": { "catalogue": "bracket" }, "supplier": "fastener-co", "url": "https://example.com/bracket",
            "price": { "minor_units": 500, "currency": "NZD", "gst": "included" },
            "pack": { "value": 1, "unit": "each" }, "lead_time_days": 3,
            "attributes": { "size": { "text": "M5" } }
        }),
        "<html>bracket</html>",
    );
    refused(&add(&hub, "price", &first, Spend::default()), advice);
    // Doing what it says works.
    let again = revise(&hub, Some(first), lines);
    let judged = ok(add(&hub, "price", &again, Spend::default()));
    assert_eq!(judged.metadata["ranked"], true, "{judged:#?}");
}

/// Two variants, one made from the other, in a concluded study. The first is
/// cheaper and the second has more items, so both are finalists.
fn two_variants(hub: &Hub) -> (Digest, Digest) {
    fixture(hub);
    let first = revise(hub, None, design(9).lines);
    let second = revise(hub, Some(first.clone()), design(8).lines);
    ok(open_study(hub, "s1", content(&[], 5)));
    for revision in [&first, &second] {
        ok(add(hub, "s1", revision, Spend::default()));
    }
    ok(study(
        hub,
        "agent-1",
        StudyCommand::Conclude { study: id("s1") },
    ));
    (first, second)
}

fn choose(hub: &Hub, revision: &Digest) -> ToolResult {
    ok(study(
        hub,
        "mario",
        StudyCommand::Choose {
            study: id("s1"),
            revision: revision.clone(),
        },
    ))
}

fn change(reason: &str) -> Option<ChangeRequest> {
    Some(ChangeRequest {
        reason: reason.into(),
        closes: Vec::new(),
    })
}

/// Sends `lines` on `parent` as an agent would, with or without a reason.
fn send(hub: &Hub, parent: &Digest, lines: Value, change: Option<ChangeRequest>) -> ToolResult {
    product(
        hub,
        "agent-1",
        ProductCommand::Revise {
            change,
            product: stand(),
            parent: Some(parent.clone()),
            lines: serde_json::from_value(lines).unwrap(),
        },
    )
}

#[test]
fn a_fix_of_the_variant_a_study_chose_goes_on_from_it_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let (first, second) = two_variants(&hub);
    let chosen = choose(&hub, &first);
    assert!(
        chosen.next_actions[0].contains(&format!("revision of product stand is {first}")),
        "{chosen:#?}"
    );
    let read = ok(product(
        &hub,
        "agent-1",
        ProductCommand::Bom {
            revision: second.clone(),
            flatten: false,
        },
    ));
    assert_eq!(read.metadata["is_latest"], false);
    assert!(read.findings[0].contains(&format!("Study s1 chose revision {first}")));
    ok(product(
        &hub,
        "mario",
        ProductCommand::Gate(GateCommand::Pass {
            revision: first.clone(),
            level: Level::Concept,
        }),
    ));

    // Sent on the other variant, it is refused with what works.
    let fix = design(19).lines;
    let refusal = send(&hub, &second, fix.clone(), None);
    refused(&refusal, &format!("study s1 chose {first}"));
    let hint = refusal.recovery_hint.unwrap();
    assert!(
        hint.contains(&format!("with parent {first} and a reason (--reason)")),
        "{hint}"
    );
    refused(&send(&hub, &first, fix.clone(), None), "needs a reason");
    let fixed = ok(send(&hub, &first, fix, change("Twenty screws hold it.")));
    assert_eq!(fixed.metadata["change"]["from"], json!(first));
    assert!(fixed
        .findings
        .iter()
        .any(|said| said.contains("which study s1 chose")));
    let third = digest(&fixed, "product_revision");

    // From here on the fix is the latest, for the next agent too.
    refused(
        &send(&hub, &first, design(3).lines, change("Four screws.")),
        &format!("The latest is {third}"),
    );
    ok(send(&hub, &third, design(3).lines, None));
    hub.verify(&actor("mario").tenant).unwrap();
}

#[test]
fn an_import_goes_on_from_the_variant_a_study_chose() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let (first, _) = two_variants(&hub);
    choose(&hub, &first);
    let imported = ok(product(
        &hub,
        "agent-1",
        ProductCommand::Import {
            product: stand(),
            doc: exchange::parse(Format::Csv, "Name,Qty\nLabel,1\n").unwrap(),
            change: None,
        },
    ));
    let revision = digest(&imported, "product_revision");
    let state = hub.state(&actor("mario").tenant).unwrap();
    let recorded = &state.products.revisions[&revision];
    assert_eq!(recorded.parent.as_ref(), Some(&first));
    // Ten screws and the label, without the other variant's washers.
    assert_eq!(recorded.lines.len(), 2);
}

#[test]
fn a_choice_made_after_the_product_moved_on_does_not_take_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let (first, second) = two_variants(&hub);
    let later = revise(&hub, Some(second), design(3).lines);
    let chosen = choose(&hub, &first);
    assert!(chosen.next_actions.is_empty(), "{chosen:#?}");
    assert!(chosen.findings[0].contains("goes on from its latest revision"));
    refused(
        &send(&hub, &first, design(4).lines, None),
        &format!("The latest is {later}"),
    );
    ok(send(&hub, &later, design(4).lines, None));
}
