//! Product development step 4 proof: a requirement shows verified only with a
//! result for the exact product revision, goes stale on a change, and a
//! different answer to an assumption marks what rested on it as stale. See
//! docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::build::BuildCommand;
use harness_core::hub::Clock;
use harness_core::product::ProductCommand;
use harness_core::sourcing::SourcingCommand;
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, BuildId, CatalogueId, Command, Context, Digest, Hub, ProductId, Role, TenantId,
    ToolResult,
};
use serde_json::{json, Value};

const START: u64 = 1_796_000_000_000;
const DAY_MS: u64 = 86_400_000;

struct ControlledClock(Arc<AtomicU64>);

impl Clock for ControlledClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

fn open(root: &Path, clock: &Arc<AtomicU64>) -> Hub {
    Hub::with_clock(root, Box::new(ControlledClock(Arc::clone(clock))))
}

fn actor(name: &str) -> Context {
    Context {
        tenant: TenantId::parse("lightspeed").unwrap(),
        actor: ActorId::parse(name).unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{result:#?}");
    result
}

fn refused(result: &ToolResult, needle: &str) {
    assert!(!result.ok, "accepted: {result:#?}");
    assert!(
        result.summary.contains(needle),
        "{:?} does not mention {needle:?}",
        result.summary
    );
    assert!(result.recovery_hint.is_some());
}

fn product(hub: &Hub, who: &str, command: ProductCommand) -> ToolResult {
    hub.execute(&actor(who), Command::Product(command))
}

fn verify(hub: &Hub, who: &str, command: VerificationCommand) -> ToolResult {
    product(hub, who, ProductCommand::Verify(command))
}

fn digest(result: &ToolResult, key: &str) -> Digest {
    Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
}

fn stand() -> ProductId {
    ProductId::parse("stand").unwrap()
}

fn catalogue(hub: &Hub, id: &str, name: &str) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse(id).unwrap(),
            content: serde_json::from_value(json!({ "name": name, "class": "hardware", "attributes": { "size": { "text": "M5" } } })).unwrap(),
        }),
    ));
}

fn revise(hub: &Hub, parent: Option<Digest>, lines: Value) -> Digest {
    digest(
        &ok(product(
            hub,
            "mario",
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

fn screw_line() -> Value {
    json!({ "designator": "F1", "item": { "catalogue": "screw" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" })
}

/// A stand of four screws, with a matching offer: one pack costs $10.00 ex GST and takes 3 days.
fn fixture(hub: &Hub) -> Digest {
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario", "priya"] })).unwrap(),
        }),
    ));
    catalogue(hub, "screw", "M5 screw");
    ok(product(
        hub,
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
        hub,
        "mario",
        ProductCommand::Create {
            product: stand(),
            name: "Stand".into(),
        },
    ));
    revise(hub, None, json!([screw_line()]))
}

/// Proposes a requirement as an agent and has Mario confirm it.
fn require(hub: &Hub, content: Value) -> Digest {
    let added = ok(verify(
        hub,
        "agent-1",
        VerificationCommand::AddRequirement {
            content: serde_json::from_value(content).unwrap(),
        },
    ));
    let requirement = digest(&added, "requirement");
    ok(verify(
        hub,
        "mario",
        VerificationCommand::ConfirmRequirement {
            requirement: requirement.clone(),
        },
    ));
    requirement
}

fn cost_requirement() -> Value {
    json!({
        "product": "stand", "statement": "One stand costs at most $12.00 ex GST to buy.", "source": "Brief, section 2",
        "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 1200 }
    })
}

fn load_requirement() -> Value {
    json!({ "product": "stand", "statement": "Holds 200 N without slipping.", "source": "Brief, section 3", "method": "test" })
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

fn state_of(matrix: &ToolResult, requirement: &Digest) -> String {
    matrix.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == requirement.as_str())
        .unwrap_or_else(|| panic!("no row for {requirement}"))["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn run_checks(hub: &Hub, revision: &Digest) -> ToolResult {
    verify(
        hub,
        "agent-1",
        VerificationCommand::RunChecks {
            revision: revision.clone(),
        },
    )
}

/// A build of the revision and a stored data file, then a test result against them.
fn test_result(
    hub: &Hub,
    requirement: &Digest,
    revision: &Digest,
    build: &str,
    passed: bool,
) -> ToolResult {
    let id = BuildId::parse(build).unwrap();
    ok(product(
        hub,
        "mario",
        ProductCommand::Build(BuildCommand::Start {
            build: id.clone(),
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
    verify(
        hub,
        "agent-1",
        VerificationCommand::RecordResult {
            content: serde_json::from_value(json!({
                "requirement": requirement, "product_revision": revision, "passed": passed,
                "finding": "Held 240 N for 60 s; no slip.", "build": build, "artifact": data
            }))
            .unwrap(),
        },
    )
}

#[test]
fn a_requirement_is_verified_only_for_the_exact_revision_and_goes_stale_on_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let first = fixture(&hub);

    // An agent may propose a requirement. Only a named person makes it count.
    let proposed = ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::AddRequirement {
            content: serde_json::from_value(cost_requirement()).unwrap(),
        },
    ));
    let cost = digest(&proposed, "requirement");
    refused(
        &verify(
            &hub,
            "agent-1",
            VerificationCommand::ConfirmRequirement {
                requirement: cost.clone(),
            },
        ),
        "not a declared approver",
    );
    refused(&run_checks(&hub, &first), "no confirmed requirement");
    let before = matrix(&hub, &first);
    assert_eq!(before.metadata["requirements"], json!([]));
    assert_eq!(before.metadata["proposals"].as_array().unwrap().len(), 1);
    assert_eq!(before.metadata["all_verified"], false);
    ok(verify(
        &hub,
        "mario",
        VerificationCommand::ConfirmRequirement {
            requirement: cost.clone(),
        },
    ));
    let load = require(&hub, load_requirement());
    let vague = require(
        &hub,
        json!({ "product": "stand", "statement": "Looks tidy.", "source": "Mario" }),
    );

    // Nothing is verified until a result exists for this exact revision.
    let empty = matrix(&hub, &first);
    assert_eq!(state_of(&empty, &cost), "not_verified");
    assert_eq!(state_of(&empty, &load), "not_verified");
    assert_eq!(state_of(&empty, &vague), "no_method");

    // The hub runs its own check: one pack is $10.00 ex GST, under the $12.00 limit.
    let ran = ok(run_checks(&hub, &first));
    assert_eq!(ran.metadata["passed"], true);
    assert_eq!(
        ran.metadata["checks"][0]["finding"],
        "Cost to buy 1 is $10.00 ex GST; the limit is $12.00 ex GST."
    );
    // A measured result names the built unit and the stored data.
    ok(test_result(&hub, &load, &first, "unit-1", true));
    let verified = matrix(&hub, &first);
    assert_eq!(state_of(&verified, &cost), "verified_by_analysis");
    assert_eq!(state_of(&verified, &load), "verified_by_measurement");
    assert_eq!(
        verified.metadata["all_verified"], false,
        "one requirement still has no method"
    );
    assert_eq!(
        verified.metadata["counts"],
        json!({ "no_method": 1, "verified_by_analysis": 1, "verified_by_measurement": 1 })
    );
    ok(verify(
        &hub,
        "priya",
        VerificationCommand::WithdrawRequirement {
            requirement: vague,
            reason: "Not checkable.".into(),
        },
    ));
    assert_eq!(matrix(&hub, &first).metadata["all_verified"], true);

    // A change: a washer is added. The new revision has no results of its own.
    catalogue(&hub, "washer", "M5 washer");
    let second = revise(
        &hub,
        Some(first.clone()),
        json!([screw_line(), { "designator": "F2", "item": { "catalogue": "washer" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }]),
    );
    let changed = matrix(&hub, &second);
    assert_eq!(state_of(&changed, &cost), "stale");
    assert_eq!(state_of(&changed, &load), "stale");
    assert_eq!(changed.metadata["all_verified"], false);
    assert!(changed.metadata["requirements"][0]["reason"]
        .as_str()
        .unwrap()
        .contains(first.as_str()));
    // The old revision keeps what was proven about it.
    assert_eq!(matrix(&hub, &first).metadata["all_verified"], true);

    // Run again on the new revision: the washer has no price, so the check cannot decide.
    let rerun = ok(run_checks(&hub, &second));
    assert_eq!(rerun.metadata["passed"], false);
    assert_eq!(state_of(&matrix(&hub, &second), &cost), "uncertain");
    // A failed test on the new revision shows as failed, whatever the old one did.
    ok(test_result(&hub, &load, &second, "unit-2", false));
    assert_eq!(state_of(&matrix(&hub, &second), &load), "failed");

    // Evidence also goes stale when what it was computed from expires.
    clock.store(START + 30 * DAY_MS, Ordering::Relaxed);
    let aged = matrix(&hub, &first);
    assert_eq!(state_of(&aged, &cost), "stale");
    assert_eq!(state_of(&aged, &load), "verified_by_measurement");

    // All of it replays from the log.
    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = open(dir.path(), &clock);
    assert_eq!(reopened.state(&actor("mario").tenant).unwrap(), live);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn a_different_answer_to_an_assumption_marks_what_rested_on_it_as_stale() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let first = fixture(&hub);
    let cost = require(&hub, cost_requirement());
    let load = require(&hub, load_requirement());

    // The agent does not know the wall material, so it assumes and carries on.
    let assume = |question: &str, assumed: &str, revisions: Vec<Digest>| {
        digest(
            &ok(verify(
                &hub,
                "agent-1",
                VerificationCommand::RecordAssumption {
                    content: serde_json::from_value(
                        json!({ "product": "stand", "question": question, "assumed": assumed }),
                    )
                    .unwrap(),
                    revisions,
                },
            )),
            "assumption",
        )
    };
    let wall = assume(
        "What is the wall made of?",
        "Timber studs.",
        vec![first.clone()],
    );
    let colour = assume("Does the colour matter?", "No.", vec![]);
    ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::RestOn {
            assumption: colour.clone(),
            revision: first.clone(),
        },
    ));

    ok(run_checks(&hub, &first));
    ok(test_result(&hub, &load, &first, "unit-1", true));
    let open_matrix = matrix(&hub, &first);
    assert_eq!(state_of(&open_matrix, &cost), "verified_by_analysis");
    assert_eq!(
        open_matrix.metadata["open_assumptions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(open_matrix
        .findings
        .iter()
        .any(|finding| finding.contains("No gate passes")));
    // The hub recorded which assumptions its result rests on.
    let live = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(
        live.products.verification.results[0]
            .content
            .assumptions
            .len(),
        2
    );

    // The questions are batched for a person. Only a named person answers.
    let batch = ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::ListAssumptions {
            product: stand(),
            open_only: true,
        },
    ));
    assert_eq!(batch.metadata["assumptions"].as_array().unwrap().len(), 2);
    let answer = |who: &str, assumption: &Digest, answer: Option<&str>| {
        verify(
            &hub,
            who,
            VerificationCommand::AnswerAssumption {
                assumption: assumption.clone(),
                answer: answer.map(str::to_owned),
            },
        )
    };
    refused(&answer("agent-1", &wall, None), "not a declared approver");

    // Confirmed: the assumption becomes a fact and nothing changes.
    ok(answer("mario", &colour, None));
    let confirmed = matrix(&hub, &first);
    assert_eq!(
        confirmed.metadata["open_assumptions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(state_of(&confirmed, &cost), "verified_by_analysis");
    assert_eq!(state_of(&confirmed, &load), "verified_by_measurement");

    // A revision made from the first one rests on the same assumption.
    let second = revise(
        &hub,
        Some(first.clone()),
        json!([screw_line(), {
            "designator": "F9", "item": { "catalogue": "screw" }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom"
        }]),
    );

    // Answered differently: everything that rested on it is stale.
    let differed = ok(answer("priya", &wall, Some("Concrete block.")));
    assert_eq!(differed.metadata["confirmed"], false);
    assert_eq!(
        differed.metadata["stale_product_revisions"],
        json!([first, second])
    );
    assert!(differed.summary.contains("2 product revision(s)"));
    refused(&answer("mario", &wall, None), "already answered");
    for revision in [&first, &second] {
        let stale = matrix(&hub, revision);
        assert_eq!(state_of(&stale, &cost), "stale");
        assert_eq!(state_of(&stale, &load), "stale");
        assert_eq!(stale.metadata["all_verified"], false);
        assert_eq!(stale.metadata["rejected_assumptions"], json!([wall]));
    }
    let after = ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::ListAssumptions {
            product: stand(),
            open_only: true,
        },
    ));
    assert_eq!(after.metadata["assumptions"], json!([]));
}

#[test]
fn a_bad_requirement_result_or_assumption_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let first = fixture(&hub);
    let cost = require(&hub, cost_requirement());
    let load = require(&hub, load_requirement());
    let proposal = digest(
        &ok(verify(&hub, "agent-1", VerificationCommand::AddRequirement {
            content: serde_json::from_value(json!({ "product": "stand", "statement": "Weighs under 1 kg.", "source": "Brief", "method": "inspection" })).unwrap(),
        })),
        "requirement",
    );
    catalogue(&hub, "washer", "M5 washer");
    let second = revise(
        &hub,
        Some(first.clone()),
        json!([screw_line(), {
            "designator": "F2", "item": { "catalogue": "washer" }, "quantity": { "value": 1, "unit": "each" }, "route": "buy"
        }]),
    );
    ok(test_result(&hub, &load, &first, "unit-1", true));
    let data = hub
        .state(&actor("mario").tenant)
        .unwrap()
        .products
        .verification
        .results[0]
        .content
        .artifact
        .clone()
        .unwrap();
    let before = hub.state(&actor("mario").tenant).unwrap();

    let add = |content: Value| {
        verify(
            &hub,
            "agent-1",
            VerificationCommand::AddRequirement {
                content: serde_json::from_value(content).unwrap(),
            },
        )
    };
    let record = |content: Value| {
        verify(
            &hub,
            "agent-1",
            VerificationCommand::RecordResult {
                content: serde_json::from_value(content).unwrap(),
            },
        )
    };
    let result = |requirement: &Digest, revision: &Digest, build: Value, artifact: Value| json!({ "requirement": requirement, "product_revision": revision, "passed": true, "finding": "ok", "build": build, "artifact": artifact });
    let unknown = Digest::of(b"never stored");
    let cases = [
        (add(cost_requirement()), "already exists"),
        (
            add(json!({ "product": "missing", "statement": "x", "source": "y" })),
            "not found",
        ),
        (
            add(json!({ "product": "stand", "statement": " ", "source": "y" })),
            "empty",
        ),
        (
            add(
                json!({ "product": "stand", "statement": "x", "source": "y", "method": "test", "check": { "check": "distinct_items_at_most", "count": 3 } }),
            ),
            "set method to analysis",
        ),
        (
            add(
                json!({ "product": "stand", "statement": "x", "source": "y", "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 0, "cents_ex_gst": 1 } }),
            ),
            "zero",
        ),
        (
            verify(
                &hub,
                "mario",
                VerificationCommand::ConfirmRequirement {
                    requirement: cost.clone(),
                },
            ),
            "already confirmed",
        ),
        (
            verify(
                &hub,
                "mario",
                VerificationCommand::WithdrawRequirement {
                    requirement: cost.clone(),
                    reason: " ".into(),
                },
            ),
            "empty",
        ),
        // A proposal takes no results. A hub check is not typed in. A test needs a unit and its data.
        (
            record(result(&proposal, &first, json!("unit-1"), json!(data))),
            "proposal",
        ),
        (
            record(result(&cost, &first, json!("unit-1"), json!(data))),
            "running verification.check",
        ),
        (
            record(result(&load, &first, json!(null), json!(data))),
            "names the built unit",
        ),
        (
            record(result(&load, &first, json!("unit-1"), json!(null))),
            "names the built unit",
        ),
        (
            record(result(&load, &first, json!("unit-1"), json!(unknown))),
            "not found",
        ),
        // The unit was built from the first revision, so it proves nothing about the second.
        (
            record(result(&load, &second, json!("unit-1"), json!(data))),
            "different product revision",
        ),
        (
            record(result(&load, &unknown, json!("unit-1"), json!(data))),
            "not found",
        ),
        (run_checks(&hub, &unknown), "not found"),
        (
            verify(
                &hub,
                "agent-1",
                VerificationCommand::Matrix {
                    revision: unknown.clone(),
                },
            ),
            "not found",
        ),
        (
            verify(
                &hub,
                "agent-1",
                VerificationCommand::RecordAssumption {
                    content: serde_json::from_value(
                        json!({ "product": "stand", "question": "Why?", "assumed": "" }),
                    )
                    .unwrap(),
                    revisions: vec![],
                },
            ),
            "empty",
        ),
        (
            verify(
                &hub,
                "agent-1",
                VerificationCommand::RecordAssumption {
                    content: serde_json::from_value(
                        json!({ "product": "stand", "question": "Why?", "assumed": "Because." }),
                    )
                    .unwrap(),
                    revisions: vec![unknown.clone()],
                },
            ),
            "not found",
        ),
        (
            verify(
                &hub,
                "mario",
                VerificationCommand::AnswerAssumption {
                    assumption: unknown.clone(),
                    answer: None,
                },
            ),
            "not found",
        ),
        (
            verify(
                &hub,
                "agent-1",
                VerificationCommand::ListAssumptions {
                    product: ProductId::parse("missing").unwrap(),
                    open_only: false,
                },
            ),
            "not found",
        ),
    ];
    for (result, needle) in &cases {
        refused(result, needle);
    }
    assert_eq!(hub.state(&actor("mario").tenant).unwrap(), before);

    // A demonstration is a named person's word, and is labelled as reported.
    let demo = require(
        &hub,
        json!({ "product": "stand", "statement": "Fits the bench.", "source": "Mario", "method": "demonstration" }),
    );
    let witnessed = json!({ "requirement": demo, "product_revision": first, "passed": true, "finding": "Fitted on bench 2." });
    refused(&record(witnessed.clone()), "not a declared approver");
    ok(verify(
        &hub,
        "priya",
        VerificationCommand::RecordResult {
            content: serde_json::from_value(witnessed).unwrap(),
        },
    ));
    assert_eq!(
        state_of(&matrix(&hub, &first), &demo),
        "verified_by_demonstration"
    );

    // Another tenant sees none of it.
    let other = Context {
        tenant: TenantId::parse("other").unwrap(),
        ..actor("mario")
    };
    let theirs = hub.execute(
        &other,
        Command::Product(ProductCommand::Verify(VerificationCommand::Matrix {
            revision: first,
        })),
    );
    assert!(!theirs.ok);
}

#[test]
fn a_rejected_assumption_stops_at_the_first_revision_recorded_after_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let first = fixture(&hub);
    let cost = require(&hub, cost_requirement());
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
    // A child recorded before the answer rests on it through its parent.
    let second = revise(&hub, Some(first.clone()), json!([screw_line()]));
    ok(verify(
        &hub,
        "priya",
        VerificationCommand::AnswerAssumption {
            assumption: wall.clone(),
            answer: Some("Concrete block.".into()),
        },
    ));
    // The revision made for the real answer is free of it.
    let third = revise(&hub, Some(second.clone()), json!([screw_line()]));
    let fresh = matrix(&hub, &third);
    assert_eq!(fresh.metadata["rejected_assumptions"], json!([]));
    ok(run_checks(&hub, &third));
    assert_eq!(
        state_of(&matrix(&hub, &third), &cost),
        "verified_by_analysis"
    );
    for revision in [&first, &second] {
        let stale = matrix(&hub, revision);
        assert_eq!(stale.metadata["rejected_assumptions"], json!([wall]));
    }
    // Nothing may rest on an assumption that was answered differently.
    refused(
        &verify(
            &hub,
            "agent-1",
            VerificationCommand::RestOn {
                assumption: wall.clone(),
                revision: third.clone(),
            },
        ),
        "answered differently",
    );

    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = open(dir.path(), &clock);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
}

#[test]
fn a_forged_result_whose_kind_of_truth_does_not_fit_its_method_fails_replay() {
    use harness_core::event::{EventKind, FsEventLog};
    use harness_core::product::ProductEvent;
    use harness_core::state::TenantState;
    use harness_core::verification::{
        Bound, Method, Outcome, ResultContent, Truth, VerificationEvent,
    };

    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let first = fixture(&hub);
    let cost = require(&hub, cost_requirement());
    let demo = require(
        &hub,
        json!({ "product": "stand", "statement": "Fits the bench.", "source": "Mario", "method": "demonstration" }),
    );
    let tenant = actor("mario").tenant;
    let log = FsEventLog::new(dir.path());
    let honest = log.read(&tenant).unwrap();
    // Each forged entry is replayed on its own after the honest log.
    let forge = |content: ResultContent| {
        let mut events = honest.clone();
        let mut forged = log
            .append_all(
                &tenant,
                &ActorId::parse("priya").unwrap(),
                START,
                None,
                vec![EventKind::Product {
                    record: ProductEvent::Verification {
                        record: VerificationEvent::ResultRecorded { content },
                    },
                }],
            )
            .unwrap();
        events.append(&mut forged);
        TenantState::replay(&events).unwrap_err().to_string()
    };
    let result = |requirement: &Digest, method, outcome, truth, by_hub| ResultContent {
        requirement: requirement.clone(),
        product_revision: first.clone(),
        method,
        outcome,
        truth,
        by_hub,
        finding: "Forged.".into(),
        bound: Bound::default(),
        build: None,
        artifact: None,
        assumptions: Vec::new(),
    };
    // A hub cost check is inferred, never measured.
    let error = forge(result(
        &cost,
        Method::Analysis,
        Outcome::Passed,
        Truth::Measured,
        true,
    ));
    assert!(error.contains("truth"), "{error}");
    // A demonstration is reported, and a person's result passes or fails.
    let error = forge(result(
        &demo,
        Method::Demonstration,
        Outcome::Passed,
        Truth::Measured,
        false,
    ));
    assert!(error.contains("truth"), "{error}");
    let error = forge(result(
        &demo,
        Method::Demonstration,
        Outcome::Uncertain,
        Truth::Reported,
        false,
    ));
    assert!(error.contains("passes or fails"), "{error}");
}

#[test]
fn a_lead_time_check_decides_from_current_offers_only() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let hub = open(dir.path(), &clock);
    let first = fixture(&hub);
    let within = require(
        &hub,
        json!({ "product": "stand", "statement": "All parts arrive within 5 days.", "source": "Brief", "method": "analysis", "check": { "check": "lead_time_at_most", "build_quantity": 1, "days": 5 } }),
    );
    let tight = require(
        &hub,
        json!({ "product": "stand", "statement": "All parts arrive within 2 days.", "source": "Brief", "method": "analysis", "check": { "check": "lead_time_at_most", "build_quantity": 1, "days": 2 } }),
    );
    // The offer takes 3 days: within 5, over 2.
    ok(run_checks(&hub, &first));
    let ran = matrix(&hub, &first);
    assert_eq!(state_of(&ran, &within), "verified_by_analysis");
    assert_eq!(state_of(&ran, &tight), "failed");
    // Once the offer is stale, the check cannot decide from it.
    clock.store(START + 30 * DAY_MS, Ordering::Relaxed);
    let rerun = ok(run_checks(&hub, &first));
    let finding = rerun.metadata["checks"][0]["finding"].as_str().unwrap();
    assert!(finding.contains("stale"), "{finding}");
    assert_eq!(rerun.metadata["checks"][0]["outcome"], "uncertain");
    assert_eq!(rerun.metadata["passed"], false);
}
