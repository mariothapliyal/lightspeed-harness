//! The cost roll-up's output, byte for byte: the cost result, the cost
//! exports, the requirement checks, a study candidate and a gate check that
//! read it, and the log they leave. Compared with `tests/fixtures/rollup.txt`.
//! Run with `LSH_BLESS_ROLLUP=1` to write that file again after a deliberate
//! change. No fixture here produces a shop quote, so the `quotes` half of what
//! a roll-up is bound to is covered only empty.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::exchange::Format;
use harness_core::gate::{GateCommand, Level};
use harness_core::product::ProductCommand;
use harness_core::sourcing::SourcingCommand;
use harness_core::study::StudyCommand;
use harness_core::verification::VerificationCommand;
use harness_core::{CatalogueId, Digest, Hub, StudyId, ToolResult};
use serde_json::{json, Value};

mod common;
use common::*;

fn sourcing(hub: &Hub, who: &str, command: SourcingCommand) -> ToolResult {
    product(hub, who, ProductCommand::Sourcing(command))
}

fn item(hub: &Hub, id: &str, name: &str) {
    ok(sourcing(
        hub,
        "mario",
        SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse(id).unwrap(),
            content: serde_json::from_value(json!({
                "name": name, "class": "hardware",
                "attributes": { "size": { "text": "m5" } }
            }))
            .unwrap(),
        },
    ));
}

fn offer(hub: &Hub, id: &str, supplier: &str, price: Value, pack: u32, lead: Option<u32>) {
    let mut spec = json!({
        "item": { "catalogue": id },
        "supplier": supplier,
        "url": format!("https://example.com/{supplier}/{id}"),
        "price": price,
        "pack": { "value": pack, "unit": "each" },
        "attributes": { "size": { "text": "m5" } }
    });
    if let Some(days) = lead {
        spec["lead_time_days"] = json!(days);
    }
    ok(sourcing(
        hub,
        "agent-1",
        SourcingCommand::RecordOffer {
            spec: serde_json::from_value(spec).unwrap(),
            capture: format!("<html>{supplier} {id}</html>").into_bytes(),
            capture_media_type: "text/html".into(),
        },
    ));
}

fn record(out: &mut String, title: &str, value: &Value) {
    out.push_str(&format!(
        "== {title}\n{}\n",
        serde_json::to_string_pretty(value).unwrap()
    ));
}

fn result(out: &mut String, title: &str, result: ToolResult) -> ToolResult {
    record(out, title, &serde_json::to_value(&result).unwrap());
    result
}

fn requirement(hub: &Hub, check: Value) -> Digest {
    let added = ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::AddRequirement {
            content: serde_json::from_value(json!({
                "product": "stand", "statement": "A limit the roll-up decides.",
                "source": "Brief", "method": "analysis", "check": check
            }))
            .unwrap(),
        }),
    ));
    let id = digest(&added, "requirement");
    ok(product(
        hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::ConfirmRequirement {
            requirement: id.clone(),
        }),
    ));
    id
}

fn scenario(root: &Path) -> String {
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(root, &clock);
    let mut out = String::new();
    ok(sourcing(
        &hub,
        "mario",
        SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({
                "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"],
                "fx": { "USD": { "nzd_per_unit": "1.6", "source": "bank rate sheet", "as_of": "2026-12-02" } }
            }))
            .unwrap(),
        },
    ));
    for (id, name) in [
        ("screw", "M5 screw"),
        ("washer", "M5 washer"),
        ("nut", "M5 nut"),
        ("spacer", "M5 spacer"),
        ("pin", "M5 pin"),
        ("bolt", "M5 bolt"),
    ] {
        item(&hub, id, name);
    }
    // Recorded first, so it is stale once the clock moves on.
    offer(
        &hub,
        "spacer",
        "old-co",
        json!({ "minor_units": 300, "currency": "NZD", "gst": "included" }),
        10,
        Some(9),
    );
    clock.store(START + 31 * DAY_MS, Ordering::Relaxed);
    offer(
        &hub,
        "screw",
        "fastener-co",
        json!({ "minor_units": 1150, "currency": "NZD", "gst": "included" }),
        50,
        Some(3),
    );
    offer(
        &hub,
        "washer",
        "us-co",
        json!({ "minor_units": 425, "currency": "USD", "gst": "excluded" }),
        100,
        None,
    );
    offer(
        &hub,
        "nut",
        "fastener-co",
        json!({ "minor_units": 799, "currency": "NZD", "gst": "excluded" }),
        25,
        Some(12),
    );
    ok(sourcing(
        &hub,
        "agent-1",
        SourcingCommand::RecordEstimate {
            content: serde_json::from_value(json!({
                "item": { "catalogue": "pin" },
                "per": { "value": 100, "unit": "each" },
                "cents_ex_gst": 2500,
                "reason": "Typical price for M5 pins in packs of 100."
            }))
            .unwrap(),
        },
    ));
    ok(product(
        &hub,
        "mario",
        ProductCommand::Create {
            product: stand(),
            name: "Stand".into(),
        },
    ));
    let line = |designator: &str, id: &str, count: u32| json!({ "designator": designator, "item": { "catalogue": id }, "quantity": { "value": count, "unit": "each" }, "route": "buy" });
    let full = revise(
        &hub,
        None,
        json!([
            line("F1", "screw", 4),
            line("F2", "washer", 8),
            line("F3", "nut", 4),
            line("F4", "spacer", 2),
            line("F5", "pin", 1),
            line("F6", "bolt", 2),
        ]),
    );
    let priced = revise(
        &hub,
        Some(full.clone()),
        json!([line("F1", "screw", 4), line("F3", "nut", 4)]),
    );
    for (title, revision) in [("full", &full), ("priced", &priced)] {
        result(
            &mut out,
            &format!("cost {title}"),
            sourcing(
                &hub,
                "agent-1",
                SourcingCommand::RollUp {
                    revision: revision.clone(),
                    quantities: vec![1, 10, 200],
                },
            ),
        );
        for format in [Format::Csv, Format::Markdown] {
            let exported = ok(product(
                &hub,
                "agent-1",
                ProductCommand::Export {
                    revision: revision.clone(),
                    format,
                    cost_at: Some(10),
                },
            ));
            out.push_str(&format!(
                "== export {title} {format:?}\n{}\n",
                exported.metadata["text"].as_str().unwrap()
            ));
        }
    }
    requirement(
        &hub,
        json!({ "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 5000 }),
    );
    requirement(
        &hub,
        json!({ "check": "lead_time_at_most", "build_quantity": 10, "days": 10 }),
    );
    for (title, revision) in [("full", &full), ("priced", &priced)] {
        result(
            &mut out,
            &format!("checks {title}"),
            product(
                &hub,
                "agent-1",
                ProductCommand::Verify(VerificationCommand::RunChecks {
                    revision: revision.clone(),
                }),
            ),
        );
        for level in [Level::Concept, Level::Prototype, Level::Pilot] {
            result(
                &mut out,
                &format!("gate {level:?} {title}"),
                product(
                    &hub,
                    "agent-1",
                    ProductCommand::Gate(GateCommand::Check {
                        revision: revision.clone(),
                        level,
                    }),
                ),
            );
        }
    }
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Study(StudyCommand::Open {
            study: StudyId::parse("cost").unwrap(),
            content: serde_json::from_value(json!({
                "product": "stand", "question": "Which is cheapest?", "fixed": [],
                "measures": [
                    { "measure": "cost_at", "build_quantity": 10, "better": "lower" },
                    { "measure": "lead_time_at", "build_quantity": 10, "better": "lower" }
                ],
                "budget": { "max_candidates": 5, "wall_minutes": 60 }
            }))
            .unwrap(),
        }),
    ));
    for (title, revision) in [("full", &full), ("priced", &priced)] {
        result(
            &mut out,
            &format!("study candidate {title}"),
            product(
                &hub,
                "agent-1",
                ProductCommand::Study(StudyCommand::AddCandidate {
                    study: StudyId::parse("cost").unwrap(),
                    revision: revision.clone(),
                    spend: harness_core::study::Reported {
                        worker_seconds: Some(0),
                        model_cents: Some(0),
                    },
                    note: None,
                }),
            ),
        );
    }
    let log = std::fs::read_to_string(root.join("lightspeed").join("events.jsonl")).unwrap();
    out.push_str(&format!("== log\n{log}"));
    out
}

#[test]
fn the_cost_roll_up_and_everything_that_reads_it_give_the_same_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let got = scenario(dir.path());
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rollup.txt");
    if std::env::var_os("LSH_BLESS_ROLLUP").is_some() {
        std::fs::create_dir_all(golden.parent().unwrap()).unwrap();
        std::fs::write(&golden, &got).unwrap();
    }
    let want = std::fs::read_to_string(&golden).unwrap();
    if got != want {
        let first = got
            .lines()
            .zip(want.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(0);
        panic!(
            "the output differs from {} at line {}:\n got: {:?}\nwant: {:?}",
            golden.display(),
            first + 1,
            got.lines().nth(first),
            want.lines().nth(first)
        );
    }
}
