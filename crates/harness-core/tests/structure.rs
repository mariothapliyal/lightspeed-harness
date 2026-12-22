//! Product development step 8 proof: a simulated design experiment concludes
//! and promotes a practice labelled simulated, and a stored FieldCraft report
//! lets the hub decide structural requirements. See
//! docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;

use harness_core::hub::Clock;
use harness_core::product::{ProductCommand, ProductEvent};
use harness_core::research::{
    ExperimentSpec, Number, Outcome, ResearchCommand, Subject, TruthKind, Verdict,
};
use harness_core::study::{Reported, StudyCommand};
use harness_core::verification::{Truth, VerificationCommand, VerificationEvent};
use harness_core::{Command, Digest, ExperimentId, Hub, PartId, PracticeId, StudyId, ToolResult};
use serde_json::{json, Value};

mod common;
use common::*;

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_797_000_000_000
    }
}

fn open(root: &Path) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock))
}

fn store(hub: &Hub, bytes: Vec<u8>, media_type: &str) -> Digest {
    ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes,
            media_type: media_type.into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone()
}

/// A part revision whose only file is a made-up model.
fn part_revision(hub: &Hub, part: &str, model: &str) -> Digest {
    ok(hub.execute(
        &actor("agent-1"),
        Command::CreatePart {
            part: PartId::parse(part).unwrap(),
            name: part.into(),
        },
    ));
    let file = store(hub, model.as_bytes().to_vec(), "model/step");
    digest(
        &ok(hub.execute(
            &actor("agent-1"),
            Command::CreateRevision {
                part: PartId::parse(part).unwrap(),
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), file)]),
                material: Some("6061-T6".into()),
                quantity: None,
                units: BTreeMap::new(),
            },
        )),
        "revision",
    )
}

fn line(part: &Digest, count: u32) -> Value {
    json!({ "designator": "A1", "item": { "part_revision": part }, "quantity": { "value": count, "unit": "each" }, "route": "make" })
}

struct Fixture {
    bracket: Digest,
    other: Digest,
    first: Digest,
    second: Digest,
}

/// A stand of one bracket in two revisions, and a part that is on neither.
fn fixture(hub: &Hub) -> Fixture {
    ok(declare_policy(hub, "mario", &["mario"]));
    let bracket = part_revision(hub, "bracket", "bracket model");
    let other = part_revision(hub, "cover", "cover model");
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: stand(),
            name: "Stand".into(),
        },
    ));
    let first = revise(hub, None, json!([line(&bracket, 1)]));
    let second = revise(hub, Some(first.clone()), json!([line(&bracket, 2)]));
    Fixture {
        bracket,
        other,
        first,
        second,
    }
}

/// A report shaped as `fieldcraft.simulate()` returns it, with its known answers.
fn report(part: &Digest, deflection: f64, failed: Option<&str>) -> Value {
    json!({
        "evidence": "simulated",
        "engine": { "name": "FieldCraft", "version": "0.9.0", "sha256": "28abc112ab2ac3085c19a60e9dfe16f9a5a3f360f093787e06eda5a595e00b30" },
        "spec": { "revision": part, "feature": "side wall", "size_mm": [2, 20, 40], "element": "tet10" },
        "meshes": [],
        "mesh_change": { "deflection_mm": 0.004 },
        "max_mesh_change": 0.01,
        "measurements": {
            "deflection_mm": deflection, "max_displacement_mm": deflection.abs() * 1.1,
            "peak_von_mises_mpa": 41.5, "mesh_change_percent": 0.4, "first_frequency_hz": 204.156
        },
        "failed": failed,
        "known_answers": { "passed": true, "cases": [{ "case": "wall_top_deflection_tet10", "passed": true }] }
    })
}

fn record(hub: &Hub, revision: &Digest, report: &Value) -> ToolResult {
    let stored = store(hub, serde_json::to_vec(report).unwrap(), "application/json");
    verify(
        hub,
        "agent-1",
        VerificationCommand::RecordStructural {
            product_revision: revision.clone(),
            report: stored,
        },
    )
}

fn require(hub: &Hub, check: Value) -> Digest {
    common::require(
        hub,
        json!({
            "product": "stand", "statement": format!("The side wall meets {check}."),
            "source": "Brief, section 4", "method": "analysis", "check": check
        }),
    )
}

/// Runs the hub checks, then returns the requirement's matrix row.
fn checked(hub: &Hub, revision: &Digest, requirement: &Digest) -> Value {
    ok(verify(
        hub,
        "agent-1",
        VerificationCommand::RunChecks {
            revision: revision.clone(),
        },
    ));
    let matrix = ok(verify(
        hub,
        "agent-1",
        VerificationCommand::Matrix {
            revision: revision.clone(),
        },
    ));
    matrix.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == requirement.as_str())
        .unwrap()
        .clone()
}

#[test]
fn a_stored_fieldcraft_report_decides_structural_requirements_as_simulated() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    let lively = require(
        &hub,
        json!({ "check": "first_frequency_at_least", "feature": "side wall", "hz": "150" }),
    );

    // Nothing recorded: the check cannot decide, and says how to get a record.
    let row = checked(&hub, &fix.first, &stiff);
    assert_eq!(row["state"], "uncertain");
    assert!(row["reason"]
        .as_str()
        .unwrap()
        .contains("FieldCraft worker"));

    // A converged report within the limit verifies both, as simulated analysis.
    let recorded = ok(record(&hub, &fix.first, &report(&fix.bracket, -0.41, None)));
    assert_eq!(recorded.metadata["converged"], true);
    assert_eq!(recorded.metadata["evidence"], "simulated");
    let row = checked(&hub, &fix.first, &stiff);
    assert_eq!(row["state"], "verified_by_analysis", "{row:#}");
    assert_eq!(row["result"]["content"]["truth"], "simulated");
    let finding = row["result"]["content"]["finding"].as_str().unwrap();
    assert!(finding.contains("FieldCraft 0.9.0"), "{finding}");
    assert!(finding.contains("simulated"), "{finding}");
    assert!(finding.contains("not yet qualified"), "{finding}");
    assert!(finding.contains("-0.41 mm"), "{finding}");
    let row = checked(&hub, &fix.first, &lively);
    assert_eq!(row["state"], "verified_by_analysis", "{row:#}");
    // A check computed from the parts list stays inferred.
    let items = require(
        &hub,
        json!({ "check": "distinct_items_at_most", "count": 3 }),
    );
    let row = checked(&hub, &fix.first, &items);
    assert_eq!(row["result"]["content"]["truth"], "inferred", "{row:#}");

    // The record is for the first revision only.
    let row = checked(&hub, &fix.second, &stiff);
    assert_eq!(row["state"], "uncertain", "{row:#}");

    // Over the limit fails; an unconverged mesh cannot decide.
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.7, None)));
    assert_eq!(checked(&hub, &fix.first, &stiff)["state"], "failed");
    let unconverged = ok(record(
        &hub,
        &fix.first,
        &report(
            &fix.bracket,
            -0.3,
            Some("mesh did not converge: deflection_mm"),
        ),
    ));
    assert_eq!(unconverged.metadata["converged"], false);
    let row = checked(&hub, &fix.first, &stiff);
    assert_eq!(row["state"], "uncertain");
    assert!(row["reason"].as_str().unwrap().contains("did not converge"));

    // Every record is kept exactly and replays from the log.
    let state = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(state.products.verification.structural.len(), 3);
    assert_eq!(
        state.products.verification.structural[0]
            .content
            .measurements
            .deflection_mm
            .to_string(),
        "-0.41"
    );
    assert_eq!(hub.verify(&actor("mario").tenant).unwrap(), state);
}

#[test]
fn a_newer_structural_record_makes_an_earlier_check_stale() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    let row_of = |hub: &Hub| {
        ok(verify(
            hub,
            "agent-1",
            VerificationCommand::Matrix {
                revision: fix.first.clone(),
            },
        ))
        .metadata["requirements"][0]
            .clone()
    };
    // Checked with no record, then a record arrives: the uncertain result is stale.
    assert_eq!(checked(&hub, &fix.first, &stiff)["state"], "uncertain");
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.41, None)));
    assert_eq!(row_of(&hub)["state"], "stale");
    assert_eq!(
        checked(&hub, &fix.first, &stiff)["state"],
        "verified_by_analysis"
    );
    // A newer report over the limit: the pass no longer stands until checked again.
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.7, None)));
    let row = row_of(&hub);
    assert_eq!(row["state"], "stale", "{row:#}");
    assert!(row["reason"]
        .as_str()
        .unwrap()
        .contains("run verification.check again"));
    assert_eq!(checked(&hub, &fix.first, &stiff)["state"], "failed");
}

#[test]
fn a_feature_name_on_two_parts_of_a_revision_cannot_decide() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    let both = revise(
        &hub,
        Some(fix.second.clone()),
        json!([line(&fix.bracket, 1), { "designator": "A2", "item": { "part_revision": fix.other }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }]),
    );
    // The bracket's side wall fails; then a report on the cover's side wall passes.
    ok(record(&hub, &both, &report(&fix.bracket, -0.9, None)));
    assert_eq!(checked(&hub, &both, &stiff)["state"], "failed");
    ok(record(&hub, &both, &report(&fix.other, -0.1, None)));
    let row = checked(&hub, &both, &stiff);
    assert_eq!(row["state"], "uncertain", "{row:#}");
    assert!(row["reason"]
        .as_str()
        .unwrap()
        .contains("more than one part"));
}

#[test]
fn a_structural_report_is_recorded_once_per_product_revision() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    let both = revise(
        &hub,
        Some(fix.second.clone()),
        json!([line(&fix.bracket, 1), { "designator": "A2", "item": { "part_revision": fix.other }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }]),
    );
    let bracket = report(&fix.bracket, -0.4, None);
    ok(record(&hub, &both, &bracket));
    assert_eq!(
        checked(&hub, &both, &stiff)["state"],
        "verified_by_analysis"
    );
    ok(record(&hub, &both, &report(&fix.other, -0.1, None)));
    // The bracket's report again would make it the latest again, and the
    // pass would read current although two parts now carry the feature
    // name. It is refused, and the pass stays stale.
    refused(&record(&hub, &both, &bracket), "already recorded");
    let row = ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::Matrix {
            revision: both.clone(),
        },
    ))
    .metadata["requirements"][0]
        .clone();
    assert_eq!(row["state"], "stale", "{row:#}");
}

#[test]
fn impact_says_when_a_feature_name_on_two_parts_hides_which_part_a_result_rests_on() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    let cover = json!({ "designator": "A2", "item": { "part_revision": fix.other }, "quantity": { "value": 1, "unit": "each" }, "route": "make" });
    let both = revise(
        &hub,
        Some(fix.second.clone()),
        json!([line(&fix.bracket, 1), cover.clone()]),
    );
    ok(record(&hub, &both, &report(&fix.bracket, -0.4, None)));
    ok(record(&hub, &both, &report(&fix.other, -0.1, None)));
    checked(&hub, &both, &stiff);
    // The latest record names the cover, which stays; the bracket goes.
    let cover_only = revise(&hub, Some(both.clone()), json!([cover]));
    let impact = ok(product(
        &hub,
        "agent-1",
        ProductCommand::Impact {
            from: both,
            to: cover_only,
        },
    ));
    let row = impact.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == stiff.as_str())
        .unwrap()
        .clone();
    assert_eq!(row["class"], "basis_changed", "{row:#}");
    assert!(row["causes"][0]
        .as_str()
        .unwrap()
        .contains("more than one part"));
}

#[test]
fn a_long_hub_finding_is_cut_and_the_check_is_still_recorded() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    // A feature name near the field limit makes the finding longer than a finding may be.
    let feature = "é".repeat(450);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": feature, "mm": "0.5" }),
    );
    let mut long = report(&fix.bracket, -0.41, None);
    long["spec"]["feature"] = json!(feature);
    ok(record(&hub, &fix.first, &long));
    let row = checked(&hub, &fix.first, &stiff);
    assert_eq!(row["state"], "verified_by_analysis", "{row:#}");
    let finding = row["result"]["content"]["finding"].as_str().unwrap();
    assert!(finding.len() <= 1024, "{}", finding.len());
    assert!(finding.contains("more bytes"), "{finding}");
}

#[test]
fn a_structural_limit_is_met_at_equality_and_a_missing_frequency_cannot_decide() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.41" }),
    );
    let lively = require(
        &hub,
        json!({ "check": "first_frequency_at_least", "feature": "side wall", "hz": "204.156" }),
    );
    let livelier = require(
        &hub,
        json!({ "check": "first_frequency_at_least", "feature": "side wall", "hz": "300" }),
    );
    // Exactly at each limit passes; below the least frequency fails.
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.41, None)));
    assert_eq!(
        checked(&hub, &fix.first, &stiff)["state"],
        "verified_by_analysis"
    );
    assert_eq!(
        checked(&hub, &fix.first, &lively)["state"],
        "verified_by_analysis"
    );
    assert_eq!(checked(&hub, &fix.first, &livelier)["state"], "failed");
    // A report without a natural frequency cannot decide a frequency limit.
    let mut no_modes = report(&fix.bracket, -0.41, None);
    no_modes["measurements"]
        .as_object_mut()
        .unwrap()
        .remove("first_frequency_hz");
    ok(record(&hub, &fix.first, &no_modes));
    let row = checked(&hub, &fix.first, &lively);
    assert_eq!(row["state"], "uncertain", "{row:#}");
    assert!(row["reason"]
        .as_str()
        .unwrap()
        .contains("no natural frequency"));
}

#[test]
fn a_report_the_hub_cannot_trust_is_refused_and_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);

    let mut failed = report(&fix.bracket, -0.41, None);
    failed["known_answers"]["passed"] = json!(false);
    let mut truthy = report(&fix.bracket, -0.41, None);
    truthy["known_answers"]["passed"] = json!("yes");
    let mut measured = report(&fix.bracket, -0.41, None);
    measured["evidence"] = json!("measured");
    let mut not_a_digest = report(&fix.bracket, -0.41, None);
    not_a_digest["spec"]["revision"] = json!("r1");
    let mut no_known = report(&fix.bracket, -0.41, None);
    no_known.as_object_mut().unwrap().remove("known_answers");
    let mut negative = report(&fix.bracket, -0.41, None);
    negative["measurements"]["max_displacement_mm"] = json!(-1.0);
    let mut no_cases = report(&fix.bracket, -0.41, None);
    no_cases["known_answers"]["cases"] = json!([]);
    let cases = [
        (no_cases, "names no known-answer case"),
        (
            failed,
            "known-answer checks did not pass; nothing is recorded",
        ),
        (truthy, "known-answer checks did not pass"),
        (measured, "only a simulated FieldCraft report"),
        (
            report(&fix.other, -0.41, None),
            "is not an item of product revision",
        ),
        (not_a_digest, "is not a part revision digest"),
        (no_known, "is not a FieldCraft report"),
        (negative, "max_displacement_mm"),
    ];
    for (bad, needle) in cases {
        let stored = store(&hub, serde_json::to_vec(&bad).unwrap(), "application/json");
        let before = seq(&hub);
        let result = verify(
            &hub,
            "agent-1",
            VerificationCommand::RecordStructural {
                product_revision: fix.first.clone(),
                report: stored,
            },
        );
        refused(&result, needle);
        assert_eq!(seq(&hub), before, "{needle}: something was written");
    }

    let text = store(&hub, b"not json".to_vec(), "text/plain");
    refused(
        &verify(
            &hub,
            "agent-1",
            VerificationCommand::RecordStructural {
                product_revision: fix.first.clone(),
                report: text,
            },
        ),
        "is not a FieldCraft report",
    );
    refused(
        &verify(
            &hub,
            "agent-1",
            VerificationCommand::RecordStructural {
                product_revision: fix.first.clone(),
                report: Digest::of(b"never stored"),
            },
        ),
        "artifact",
    );
    let state = hub.state(&actor("mario").tenant).unwrap();
    assert!(state.products.verification.structural.is_empty());
    assert_eq!(hub.verify(&actor("mario").tenant).unwrap(), state);
}

#[test]
fn a_study_gate_on_a_structural_check_records_a_simulated_result() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.41, None)));
    let study = StudyId::parse("wall").unwrap();
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Study(StudyCommand::Open {
            study: study.clone(),
            content: serde_json::from_value(json!({
                "product": "stand",
                "question": "Which stand keeps the side wall stiff with the fewest items?",
                "fixed": [stiff],
                "measures": [{ "measure": "distinct_items", "better": "lower" }],
                "budget": { "max_candidates": 5, "wall_minutes": 60 }
            }))
            .unwrap(),
        }),
    ));
    ok(product(
        &hub,
        "agent-1",
        ProductCommand::Study(StudyCommand::AddCandidate {
            study,
            revision: fix.first.clone(),
            spend: Reported {
                worker_seconds: Some(0),
                model_cents: Some(0),
            },
            note: None,
        }),
    ));
    let state = hub.state(&actor("mario").tenant).unwrap();
    let result = &state.products.verification.results.last().unwrap().content;
    assert_eq!(result.requirement, stiff);
    assert_eq!(result.truth, Truth::Simulated);
    assert_eq!(hub.verify(&actor("mario").tenant).unwrap(), state);
}

fn exp(id: &str) -> ExperimentId {
    ExperimentId::parse(id).unwrap()
}

fn design_spec(arms: Value) -> ExperimentSpec {
    serde_json::from_value(json!({
        "title": "Side wall thickness",
        "hypothesis": "A 3 mm side wall deflects at least 30% less than a 2 mm wall under the same load.",
        "subject": "design",
        "conditions": { "material": "6061-t6", "load": "20n-at-top" },
        "metrics": { "deflection_mm": { "unit": "mm", "better": "lower" } },
        "arms": arms,
        "baseline": "wall_2mm",
        "criterion": {
            "primary": "deflection_mm", "min_improvement_percent": 30, "min_trials": 3,
            "max_failed_trials": 0, "limits": [], "evidence": "simulated"
        }
    }))
    .unwrap()
}

fn simulated_trials(hub: &Hub, id: &str, arm: &str, values: &[f64]) {
    for (n, value) in values.iter().enumerate() {
        let evidence = store(
            hub,
            format!("made-up FieldCraft report {id} {arm} {value}").into_bytes(),
            "application/json",
        );
        ok(hub.execute(
            &actor("agent-1"),
            Command::Research(ResearchCommand::RecordTrial {
                experiment: exp(id),
                arm: arm.into(),
                attempt: n as u32 + 1,
                truth: TruthKind::Simulated,
                outcome: Outcome::Completed,
                measurements: BTreeMap::from([(
                    "deflection_mm".to_owned(),
                    Number::new(*value).unwrap(),
                )]),
                evidence: vec![evidence],
                note: None,
            }),
        ));
    }
}

#[test]
fn a_simulated_design_experiment_promotes_a_simulated_practice_found_by_lookup() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let thick = part_revision(&hub, "bracket-3mm", "thicker bracket model");
    let tenant = actor("mario").tenant;

    // An arm naming a revision the tenant does not hold is refused.
    let before = seq(&hub);
    let ghost = Digest::of(b"no such part revision");
    for (arms, needle) in [
        (
            json!({ "wall_2mm": { "part_revision": fix.bracket }, "wall_3mm": { "part_revision": ghost } }),
            "is not in this tenant",
        ),
        (
            json!({ "wall_2mm": { "part_revision": fix.bracket }, "wall_3mm": { "product_revision": ghost } }),
            "is not in this tenant",
        ),
        (
            json!({ "wall_2mm": { "part_revision": fix.bracket }, "wall_3mm": { "part_revision": "thicker" } }),
            "is not a digest",
        ),
    ] {
        refused(
            &hub.execute(
                &actor("agent-1"),
                Command::Research(ResearchCommand::OpenExperiment {
                    experiment: exp("wall-ghost"),
                    spec: design_spec(arms),
                }),
            ),
            needle,
        );
    }
    assert_eq!(seq(&hub), before);

    // Arms naming held revisions, or none, are allowed.
    ok(hub.execute(
        &actor("agent-1"),
        Command::Research(ResearchCommand::OpenExperiment {
            experiment: exp("wall-1"),
            spec: design_spec(json!({
                "wall_2mm": { "part_revision": fix.bracket, "product_revision": fix.first },
                "wall_3mm": { "part_revision": thick, "thickness_mm": "3" }
            })),
        }),
    ));
    simulated_trials(&hub, "wall-1", "wall_2mm", &[1.00, 1.01, 0.99]);
    simulated_trials(&hub, "wall-1", "wall_3mm", &[0.60, 0.61, 0.59]);
    ok(hub.execute(
        &actor("agent-1"),
        Command::Research(ResearchCommand::ConcludeExperiment {
            experiment: exp("wall-1"),
        }),
    ));
    let state = hub.state(&tenant).unwrap();
    let conclusion = state.research.experiments[&exp("wall-1")]
        .conclusion
        .clone()
        .unwrap();
    assert_eq!(conclusion.evidence, TruthKind::Simulated);
    assert_eq!(conclusion.candidates[0].verdict, Some(Verdict::Supported));

    let practice = PracticeId::parse("wall-3mm-for-20n").unwrap();
    ok(hub.execute(
        &actor("agent-1"),
        Command::Research(ResearchCommand::PromotePractice {
            practice: practice.clone(),
            experiment: exp("wall-1"),
            arm: "wall_3mm".into(),
            statement: "Use the 3 mm side wall where it carries 20 N at the top.".into(),
        }),
    ));
    let state = hub.state(&tenant).unwrap();
    let promoted = &state.research.practices[&practice];
    assert_eq!(promoted.subject, Subject::Design);
    assert_eq!(promoted.evidence, TruthKind::Simulated);
    assert_eq!(promoted.parameters["part_revision"], thick.as_str());

    let matching = BTreeMap::from([("material".to_owned(), "6061-t6".to_owned())]);
    let found: Vec<_> = state
        .research
        .active_practices(Some(Subject::Design), &matching)
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(found, vec![practice.clone()]);
    let other = BTreeMap::from([("material".to_owned(), "7075-t6".to_owned())]);
    assert_eq!(
        state
            .research
            .active_practices(Some(Subject::Design), &other)
            .count(),
        0
    );
    assert_eq!(
        state
            .research
            .active_practices(Some(Subject::Strategy), &matching)
            .count(),
        0
    );
    assert_eq!(hub.verify(&tenant).unwrap(), state);
}

#[test]
fn pilot_reports_a_result_stale_after_a_newer_structural_record() {
    use harness_core::gate::{GateCommand, Level};
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.41, None)));
    assert_eq!(
        checked(&hub, &fix.first, &stiff)["state"],
        "verified_by_analysis"
    );
    let pilot = |hub: &Hub| {
        ok(product(
            hub,
            "agent-1",
            ProductCommand::Gate(GateCommand::Check {
                revision: fix.first.clone(),
                level: Level::Pilot,
            }),
        ))
    };
    let stale = format!("requirement:{stiff}:stale");
    let missing = |result: &ToolResult| -> Vec<Value> {
        result.metadata["missing"].as_array().unwrap().clone()
    };
    assert!(!missing(&pilot(&hub))
        .iter()
        .any(|condition| condition["key"] == json!(stale)));
    // A newer report on the same revision: pilot no longer counts the result.
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.7, None)));
    let found = missing(&pilot(&hub))
        .into_iter()
        .find(|condition| condition["key"] == json!(stale))
        .unwrap();
    assert_eq!(found["acceptable"], false);
}

#[test]
fn impact_names_a_newer_structural_record_as_a_cause() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    let stiff = require(
        &hub,
        json!({ "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }),
    );
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.41, None)));
    assert_eq!(
        checked(&hub, &fix.first, &stiff)["state"],
        "verified_by_analysis"
    );
    // A newer report over the limit on the old revision, not checked again.
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.7, None)));
    let impact = ok(product(
        &hub,
        "agent-1",
        ProductCommand::Impact {
            from: fix.first.clone(),
            to: fix.second.clone(),
        },
    ));
    let row = impact.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == stiff.as_str())
        .unwrap()
        .clone();
    assert_eq!(row["class"], "basis_changed", "{row:#}");
    assert!(
        row["causes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cause| cause.as_str().unwrap().contains("newer structural record")),
        "{row:#}"
    );
}

#[test]
fn a_structural_report_is_not_held_to_the_suite_report_size_limit() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    // Over 1 MiB, as a report with many mesh steps can be.
    let mut bytes = serde_json::to_vec(&report(&fix.bracket, -0.41, None)).unwrap();
    bytes.extend(std::iter::repeat_n(b' ', 1_100_000));
    let stored = store(&hub, bytes, "application/json");
    ok(verify(
        &hub,
        "agent-1",
        VerificationCommand::RecordStructural {
            product_revision: fix.first.clone(),
            report: stored,
        },
    ));
}

#[test]
fn verify_refuses_a_structural_record_its_report_does_not_give() {
    let root = tempfile::tempdir().unwrap();
    let hub = open(root.path());
    let fix = fixture(&hub);
    ok(record(&hub, &fix.first, &report(&fix.bracket, -0.41, None)));
    let state = hub.verify(&actor("mario").tenant).unwrap();
    // The same stored report, said to show a tenth of the deflection.
    let mut content = state.products.verification.structural[0].content.clone();
    content.product_revision = fix.second;
    content.measurements.deflection_mm = serde_json::from_value(json!("-0.041")).unwrap();
    forge(
        root.path(),
        "agent-1",
        ProductEvent::Verification {
            record: VerificationEvent::StructuralRecorded { content },
        },
    )
    .unwrap();
    let error = open(root.path())
        .verify(&actor("mario").tenant)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("does not give what is recorded from it"),
        "{error}"
    );
}
