//! Golden output for the verification matrix and the study review packet: the
//! matrix reply in every row state the hub gives (not verified, no method,
//! verified by analysis, measurement and demonstration, failed, uncertain,
//! stale for each reason), with proposals and open and rejected
//! assumptions, and the review packet a study writes from it. Compared with
//! `tests/fixtures/matrix.txt`; set `LSH_BLESS_MATRIX` to rewrite it.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::build::BuildCommand;
use harness_core::product::ProductCommand;
use harness_core::sourcing::SourcingCommand;
use harness_core::study::{Reported, StudyCommand};
use harness_core::verification::VerificationCommand;
use harness_core::{BuildId, Command, Digest, Hub, StudyId, ToolResult};
use serde_json::{json, Value};

mod common;
use common::*;

fn screw_line() -> Value {
    json!({ "designator": "F1", "item": { "catalogue": "screw" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" })
}

fn record(out: &mut String, title: &str, result: &ToolResult) {
    out.push_str(&format!(
        "== {title}\n{}\n",
        serde_json::to_string_pretty(result).unwrap()
    ));
}

fn matrix(out: &mut String, hub: &Hub, title: &str, revision: &Digest) {
    let result = ok(verify(
        hub,
        "agent-1",
        VerificationCommand::Matrix {
            revision: revision.clone(),
        },
    ));
    record(out, &format!("matrix {title}"), &result);
}

/// A build of the revision and a stored data file, then a test result against them.
fn test_result(hub: &Hub, requirement: &Digest, revision: &Digest, build: &str, passed: bool) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Build(BuildCommand::Start {
            build: BuildId::parse(build).unwrap(),
            revision: revision.clone(),
            quantity: 1,
        }),
    ));
    let data = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: format!("load test of {build}").into_bytes(),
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
                "requirement": requirement, "product_revision": revision, "passed": passed,
                "finding": "Held 240 N for 60 s; no slip.", "build": build, "artifact": data
            }))
            .unwrap(),
        },
    ));
}

fn study(hub: &Hub, command: StudyCommand) -> ToolResult {
    ok(product(hub, "agent-1", ProductCommand::Study(command)))
}

fn scenario(root: &Path) -> String {
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(root, &clock);
    let mut out = String::new();
    ok(declare_policy(&hub, "mario", &["mario", "priya"]));
    catalogue(
        &hub,
        "screw",
        json!({ "name": "M5 screw", "class": "hardware", "attributes": { "size": { "text": "M5" } } }),
    );
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Sourcing(SourcingCommand::RecordOffer {
            spec: serde_json::from_value(json!({
                "item": { "catalogue": "screw" }, "supplier": "fastener-co", "url": "https://example.com/m5",
                "price": { "minor_units": 1150, "currency": "NZD", "gst": "included" },
                "pack": { "value": 50, "unit": "each" }, "lead_time_days": 3,
                "attributes": { "size": { "text": "M5" } }
            }))
            .unwrap(),
            capture: b"<html>50 for $11.50</html>".to_vec(),
            capture_media_type: "text/html".into(),
        }),
    ));
    ok(product(
        &hub,
        "mario",
        ProductCommand::Create {
            product: stand(),
            name: "Stand".into(),
        },
    ));
    let first = revise(&hub, None, json!([screw_line()]));

    // A proposal only.
    let cost = digest(
        &ok(verify(
            &hub,
            "agent-1",
            VerificationCommand::AddRequirement {
                content: serde_json::from_value(json!({
                    "product": "stand", "statement": "One stand costs at most $12.00 ex GST to buy.", "source": "Brief, section 2",
                    "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 1200 }
                }))
                .unwrap(),
            },
        )),
        "requirement",
    );
    matrix(&mut out, &hub, "proposal only", &first);
    ok(verify(
        &hub,
        "mario",
        VerificationCommand::ConfirmRequirement {
            requirement: cost.clone(),
        },
    ));
    let load = require(
        &hub,
        json!({ "product": "stand", "statement": "Holds 200 N without slipping.", "source": "Brief, section 3", "method": "test" }),
    );
    require(
        &hub,
        json!({ "product": "stand", "statement": "Looks tidy.", "source": "Mario" }),
    );
    let demo = require(
        &hub,
        json!({ "product": "stand", "statement": "Fits the bench.", "source": "Mario", "method": "demonstration" }),
    );
    require(
        &hub,
        json!({ "product": "stand", "statement": "Arrives within 5 days.", "source": "Brief, section 4",
                "method": "analysis", "check": { "check": "lead_time_at_most", "build_quantity": 1, "days": 5 } }),
    );
    // A proposal beside the confirmed requirements.
    ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::AddRequirement {
            content: serde_json::from_value(
                json!({ "product": "stand", "statement": "Weighs under 1 kg.", "source": "Agent" }),
            )
            .unwrap(),
        },
    ));
    let wall = digest(
        &ok(verify(
            &hub,
            "agent-1",
            VerificationCommand::RecordAssumption {
                content: serde_json::from_value(json!({ "product": "stand", "question": "What is the wall made of?", "assumed": "Timber studs." })).unwrap(),
                revisions: vec![first.clone()],
            },
        )),
        "assumption",
    );
    matrix(&mut out, &hub, "nothing verified", &first);

    ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::RunChecks {
            revision: first.clone(),
        },
    ));
    test_result(&hub, &load, &first, "unit-1", true);
    ok(verify(
        &hub,
        "priya",
        VerificationCommand::RecordResult {
            content: serde_json::from_value(json!({ "requirement": demo, "product_revision": first, "passed": true, "finding": "Fitted on bench 2." })).unwrap(),
        },
    ));
    matrix(&mut out, &hub, "verified", &first);

    // A change: the new revision has no results of its own, then one
    // uncertain hub check and one failed test.
    catalogue(
        &hub,
        "washer",
        json!({ "name": "M5 washer", "class": "hardware", "attributes": { "size": { "text": "M5" } } }),
    );
    let second = revise(
        &hub,
        Some(first.clone()),
        json!([screw_line(), { "designator": "F2", "item": { "catalogue": "washer" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }]),
    );
    matrix(&mut out, &hub, "changed", &second);
    verify(
        &hub,
        "agent-1",
        VerificationCommand::RunChecks {
            revision: second.clone(),
        },
    );
    test_result(&hub, &load, &second, "unit-2", false);
    // A witnessed result that rests on an assumption no revision names.
    let colour = digest(
        &ok(verify(
            &hub,
            "agent-1",
            VerificationCommand::RecordAssumption {
                content: serde_json::from_value(json!({ "product": "stand", "question": "Does the colour matter?", "assumed": "No." })).unwrap(),
                revisions: vec![],
            },
        )),
        "assumption",
    );
    ok(verify(
        &hub,
        "priya",
        VerificationCommand::RecordResult {
            content: serde_json::from_value(json!({ "requirement": demo, "product_revision": second, "passed": true, "finding": "Fitted on bench 3.", "assumptions": [colour] })).unwrap(),
        },
    ));
    matrix(&mut out, &hub, "uncertain and failed", &second);

    // A study over both revisions, concluded while the assumption is open.
    study(
        &hub,
        StudyCommand::Open {
            study: StudyId::parse("cost").unwrap(),
            content: serde_json::from_value(json!({
                "product": "stand", "question": "Which is cheapest?", "fixed": [],
                "measures": [{ "measure": "cost_at", "build_quantity": 1, "better": "lower" }],
                "budget": { "max_candidates": 5, "wall_minutes": 60 }
            }))
            .unwrap(),
        },
    );
    for revision in [&first, &second] {
        study(
            &hub,
            StudyCommand::AddCandidate {
                study: StudyId::parse("cost").unwrap(),
                revision: revision.clone(),
                spend: Reported {
                    worker_seconds: Some(0),
                    model_cents: Some(0),
                },
                note: None,
            },
        );
    }
    let concluded = study(
        &hub,
        StudyCommand::Conclude {
            study: StudyId::parse("cost").unwrap(),
        },
    );
    out.push_str(&format!(
        "== packet\n{}\n",
        concluded.metadata["text"].as_str().unwrap()
    ));
    record(&mut out, "conclude", &concluded);

    // The offer expires; then each assumption is answered differently.
    clock.store(START + 30 * DAY_MS, Ordering::Relaxed);
    matrix(&mut out, &hub, "aged first", &first);
    matrix(&mut out, &hub, "aged second", &second);
    let answer = |assumption: &Digest, text: &str| {
        ok(verify(
            &hub,
            "mario",
            VerificationCommand::AnswerAssumption {
                assumption: assumption.clone(),
                answer: Some(text.into()),
            },
        ));
    };
    answer(&colour, "Yes, it must be black.");
    matrix(&mut out, &hub, "result rests on rejected", &second);
    answer(&wall, "Brick.");
    matrix(&mut out, &hub, "assumption rejected", &first);
    out
}

#[test]
fn the_matrix_and_the_review_packet_give_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let got = scenario(dir.path());
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/matrix.txt");
    if std::env::var_os("LSH_BLESS_MATRIX").is_some() {
        std::fs::write(&golden, &got).unwrap();
    }
    let want = std::fs::read_to_string(&golden).unwrap();
    if got != want {
        let first = got
            .lines()
            .zip(want.lines())
            .position(|(a, b)| a != b)
            // One is a prefix of the other: they differ where the shorter ends.
            .unwrap_or_else(|| got.lines().count().min(want.lines().count()));
        panic!(
            "the output differs from {} at line {}:\n got: {:?}\nwant: {:?}",
            golden.display(),
            first + 1,
            got.lines().nth(first),
            want.lines().nth(first)
        );
    }
}
