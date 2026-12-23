//! Product development step 5 proof: the same source and versions give the
//! same digests, a submission whose outputs differ from the rebuild is
//! refused, and a stand-in agent takes a brief to a checked candidate. The
//! design worker here is a stand-in; the real geometry worker measures what
//! it rebuilds. See docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use harness_core::design::{
    DesignCommand, DesignEvent, DesignWorker, FileBytes, Parameter, ParameterEdit, Prediction,
    RebuildInput, SourceInput, SourceKind, SubmissionContent, SubmitInput, WorkerId,
};
use harness_core::event::{EventKind, FsEventLog};
use harness_core::geometry::{GeometryInput, GeometryReport, GeometryWorker};
use harness_core::hub::Clock;
use harness_core::product::{Decimal, ProductCommand, ProductEvent};
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, Command, Context, Digest, Error, Hub, LengthUnit, PartId, ProductId, Role, TenantId,
    ToolResult,
};
use harness_geometry::LocalGeometryWorker;
use serde_json::{json, Value};

const PLATE: &[u8] = include_bytes!("fixtures/plate_with_hole.step");
const BLIND: &[u8] = include_bytes!("fixtures/blind_hole.step");

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_796_000_000_000
    }
}

/// Stands in for a CAD scripting worker. Each line of the entry file names an
/// output. The `blind` parameter picks which of two models every output is.
/// With `drift` set it adds a counter to its output, as a careless worker
/// might add a timestamp.
struct StandIn {
    drift: bool,
    runs: AtomicU64,
}

impl StandIn {
    fn new(drift: bool) -> Self {
        Self {
            drift,
            runs: AtomicU64::new(0),
        }
    }
}

impl DesignWorker for StandIn {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "stand-in".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        let run = self.runs.fetch_add(1, Ordering::Relaxed);
        let entry = String::from_utf8_lossy(&input.files[input.entry]).into_owned();
        if entry.contains("raise") {
            return Err(Error::invalid(
                "design source",
                "the script raised an error",
            ));
        }
        let blind = input
            .parameters
            .get("blind")
            .is_some_and(|p| p.value == Decimal::parse("1").unwrap());
        Ok(entry
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|name| {
                let mut bytes = if blind { BLIND } else { PLATE }.to_vec();
                if self.drift {
                    bytes.extend(format!("\n/* run {run} */\n").into_bytes());
                }
                (name.trim().to_owned(), bytes)
            })
            .collect())
    }
}

fn hub(root: &Path, worker: Option<StandIn>) -> Hub {
    let hub =
        Hub::with_clock(root, Box::new(FixedClock)).with_geometry(Box::new(LocalGeometryWorker));
    match worker {
        Some(worker) => hub.with_design_worker(Box::new(worker)),
        None => hub,
    }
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

fn design(hub: &Hub, who: &Context, command: DesignCommand) -> ToolResult {
    hub.execute(who, Command::Product(ProductCommand::Design(command)))
}

fn script(entry: &str, outputs: &[(&str, &str)]) -> SubmitInput {
    SubmitInput {
        source: SourceInput::Script {
            files: BTreeMap::from([
                ("main.py".to_owned(), FileBytes(entry.as_bytes().to_vec())),
                (
                    "lib/common.py".to_owned(),
                    FileBytes(b"WALL = 3\n".to_vec()),
                ),
            ]),
            entry: "main.py".to_owned(),
        },
        parameters: ParameterEdit::default(),
        outputs: outputs
            .iter()
            .map(|(name, part)| ((*name).to_owned(), PartId::parse(part).unwrap()))
            .collect(),
        base_revisions: outputs
            .iter()
            .map(|(name, _)| ((*name).to_owned(), None))
            .collect(),
        materials: BTreeMap::new(),
        quantities: BTreeMap::new(),
        predictions: BTreeMap::new(),
        claimed: BTreeMap::new(),
    }
}

fn submit(hub: &Hub, input: SubmitInput) -> ToolResult {
    design(
        hub,
        &actor("agent-1"),
        DesignCommand::Submit(Box::new(input)),
    )
}

fn digest(result: &ToolResult, key: &str) -> Digest {
    Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
}

fn parameter(value: &str) -> Parameter {
    Parameter {
        value: Decimal::parse(value).unwrap(),
        unit: "count".into(),
        min: Some(Decimal::parse("0").unwrap()),
        max: Some(Decimal::parse("1").unwrap()),
    }
}

#[test]
fn the_same_source_and_versions_give_the_same_digests_and_only_the_rebuild_counts() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn::new(false)));
    let two = [("plate", "plate"), ("spacer", "spacer")];

    let first = ok(submit(&hub, script("plate\nspacer\n", &two)));
    let submission = digest(&first, "submission");
    assert_eq!(first.metadata["kind"], "script");
    assert_eq!(
        first.metadata["worker"],
        json!({ "name": "stand-in", "version": "1", "sandboxed": true })
    );
    // The rebuilt file is the part revision's geometry, and the revision names its source.
    let state = hub.state(&actor("mario").tenant).unwrap();
    let record = &state.products.designs.submissions[&submission];
    let plate = &record.content.outputs["plate"];
    assert_eq!(plate.geometry, Digest::of(PLATE));
    let revision = &state.revisions[&plate.revision];
    assert_eq!(revision.artifacts["geometry"], plate.geometry);
    assert_eq!(
        revision.artifacts["design_source"],
        record.content.tree.clone().unwrap()
    );
    assert_eq!(
        state.parts[&PartId::parse("plate").unwrap()].revisions,
        vec![plate.revision.clone()]
    );
    // Every source file is stored, so the submission can be rebuilt from the store alone.
    let tree: Value = serde_json::from_slice(
        &hub.artifact(
            &actor("mario").tenant,
            &record.content.tree.clone().unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(tree["entry"], "main.py");
    assert_eq!(
        tree["files"]["lib/common.py"],
        Digest::of(b"WALL = 3\n").as_str()
    );
    // The geometry worker measured it: 100 x 60 x 10 less a 20 mm hole.
    let measured = plate.measured.clone().unwrap();
    let volume: f64 = measured.volume_mm3.to_string().parse().unwrap();
    assert!(
        (volume - (60_000.0 - 1000.0 * std::f64::consts::PI)).abs() < 1.0,
        "{volume}"
    );

    // The same source and worker again: the same files, so the same submission. Nothing new is recorded.
    let mut same = script("plate\nspacer\n", &two);
    same.base_revisions = record
        .content
        .outputs
        .iter()
        .map(|(name, output)| (name.clone(), Some(output.revision.clone())))
        .collect();
    // Saved again with nothing changed, it names what is recorded and adds nothing.
    let before = hub.state(&actor("mario").tenant).unwrap();
    let again = ok(submit(&hub, same.clone()));
    assert_eq!(again.metadata["unchanged"], true);
    assert_eq!(again.metadata["submission"], submission.as_str());
    assert_eq!(hub.state(&actor("mario").tenant).unwrap(), before);
    let rebuilt = ok(design(
        &hub,
        &actor("agent-1"),
        DesignCommand::Rebuild {
            submission: submission.clone(),
        },
    ));
    assert_eq!(rebuilt.metadata["passed"], true);
    assert_eq!(rebuilt.metadata["same_worker_version"], true);

    // A changed parameter is a new candidate: new files, and a new revision that names the old one.
    let mut changed = same;
    changed.parameters.set("blind", parameter("1"));
    let second = ok(submit(&hub, changed));
    assert_ne!(digest(&second, "submission"), submission);
    let state = hub.state(&actor("mario").tenant).unwrap();
    let newer = &state.products.designs.submissions[&digest(&second, "submission")]
        .content
        .outputs["plate"];
    assert_eq!(newer.geometry, Digest::of(BLIND));
    assert_eq!(
        state.revisions[&newer.revision].parent,
        Some(plate.revision.clone())
    );

    // The agent's own outputs count for nothing. If it sends them and they differ, it is refused.
    let before = hub.state(&actor("mario").tenant).unwrap();
    let mut honest = script(
        "plate\nbracket\n",
        &[("plate", "plate"), ("bracket", "bracket")],
    );
    honest
        .base_revisions
        .insert("plate".into(), Some(newer.revision.clone()));
    honest.parameters = ParameterEdit::none();
    honest
        .claimed
        .insert("bracket".to_owned(), Digest::of(PLATE));
    let mut forged = honest.clone();
    forged.claimed.insert(
        "bracket".to_owned(),
        Digest::of(b"a nicer file the agent made itself"),
    );
    refused(&submit(&hub, forged), "differs from the rebuild");
    // What is declared must be exactly what is produced.
    let bases = &state.products.designs.submissions[&digest(&second, "submission")]
        .content
        .outputs;
    for (source, message) in [
        ("plate\n", "missing: [spacer]"),
        ("plate\nspacer\nextra\n", "not declared: [extra]"),
    ] {
        let mut input = script(source, &two);
        input.base_revisions = bases
            .iter()
            .map(|(name, output)| (name.clone(), Some(output.revision.clone())))
            .collect();
        refused(&submit(&hub, input), message);
    }
    let mut raises = script("raise\n", &[("raise", "plate")]);
    raises
        .base_revisions
        .insert("raise".into(), Some(newer.revision.clone()));
    refused(&submit(&hub, raises), "raised an error");
    assert_eq!(hub.state(&actor("mario").tenant).unwrap(), before);
    ok(submit(&hub, honest));

    // All of it replays from the log.
    let live = hub.state(&actor("mario").tenant).unwrap();
    let reopened = self::hub(dir.path(), None);
    assert_eq!(reopened.state(&actor("mario").tenant).unwrap(), live);
    assert_eq!(reopened.verify(&actor("mario").tenant).unwrap(), live);
    // Without a design worker a script cannot be rebuilt, so it is not accepted.
    refused(
        &submit(&reopened, script("plate\n", &[("plate", "other")])),
        "no design worker",
    );
}

#[test]
fn parameter_only_saves_advance_the_base_even_when_step_bytes_do_not_change() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn::new(false)));
    let mut edited = script("plate\n", &[("plate", "plate")]);
    let first = ok(submit(&hub, edited.clone()));
    let first_output = &first.metadata["outputs"]["plate"];
    let base = Digest::parse(first_output["revision"].as_str().unwrap()).unwrap();
    edited
        .base_revisions
        .insert("plate".into(), Some(base.clone()));
    let mut stale = edited.clone();
    stale.parameters.set("another", parameter("1"));
    edited.parameters.set("unused", parameter("1"));
    let second = ok(submit(&hub, edited.clone()));
    let current = &second.metadata["outputs"]["plate"];
    assert_eq!(current["geometry"], first_output["geometry"]);
    assert_ne!(current["revision"], first_output["revision"]);
    let tenant = actor("mario").tenant;
    let before = hub.state(&tenant).unwrap();
    let refusal = submit(&hub, stale);
    refused(&refusal, "stale base revision");
    assert_eq!(refusal.metadata["current_revision"], current["revision"]);
    assert_eq!(hub.state(&tenant).unwrap(), before);

    edited.base_revisions.insert(
        "plate".into(),
        Some(Digest::parse(current["revision"].as_str().unwrap()).unwrap()),
    );
    edited.parameters = ParameterEdit::none();
    let cleared = ok(submit(&hub, edited));
    assert_eq!(
        cleared.metadata["outputs"]["plate"]["geometry"],
        current["geometry"]
    );
    assert_ne!(
        cleared.metadata["outputs"]["plate"]["revision"],
        current["revision"]
    );
}

#[test]
fn an_unchanged_save_keeps_the_cross_checked_revision_but_a_recipe_edit_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn::new(false)));
    let who = actor("mario");
    let mut input = script("plate\ncover\n", &[("plate", "plate"), ("cover", "cover")]);
    let original = ok(submit(&hub, input.clone()));
    let mesh = ok(hub.execute(
        &who,
        Command::AddArtifact {
            bytes: include_bytes!("fixtures/plate_with_hole.stl").to_vec(),
            media_type: "model/stl".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let state = hub.state(&who.tenant).unwrap();
    for name in ["plate", "cover"] {
        let id = Digest::parse(
            original.metadata["outputs"][name]["revision"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let mut artifacts = state.revisions[&id].artifacts.clone();
        artifacts.insert("mesh".into(), mesh.clone());
        let checked = digest(
            &ok(hub.execute(
                &who,
                Command::CreateRevision {
                    part: PartId::parse(name).unwrap(),
                    parent: Some(id),
                    artifacts,
                    material: None,
                    quantity: None,
                    units: BTreeMap::from([("mesh".into(), LengthUnit::Millimetre)]),
                },
            )),
            "revision",
        );
        ok(hub.execute(
            &who,
            Command::InspectGeometry {
                revision: checked.clone(),
                role: "geometry".into(),
                cross_check: Some("mesh".into()),
            },
        ));
        input.base_revisions.insert(name.into(), Some(checked));
    }
    let before = hub.state(&who.tenant).unwrap();
    let saved = ok(submit(&hub, input.clone()));
    let after = hub.state(&who.tenant).unwrap();
    assert_eq!(after.revisions, before.revisions);
    assert_eq!(after.evidence, before.evidence);
    for (name, base) in &input.base_revisions {
        assert_eq!(saved.metadata["outputs"][name]["revision"], json!(base));
    }

    let bases = input.base_revisions.clone();
    input.parameters.set("unused", parameter("1"));
    let edited = ok(submit(&hub, input));
    let after = hub.state(&who.tenant).unwrap();
    for (name, base) in &bases {
        let output = &edited.metadata["outputs"][name];
        let id = Digest::parse(output["revision"].as_str().unwrap()).unwrap();
        assert_eq!(
            output["geometry"],
            saved.metadata["outputs"][name]["geometry"]
        );
        assert_eq!(&after.revisions[&id].parent, base);
        assert!(!after.revisions[&id].artifacts.contains_key("mesh"));
    }
    assert_eq!(after.evidence, before.evidence);
}

#[test]
fn two_saves_from_the_same_base_cannot_both_win() {
    let dir = tempfile::tempdir().unwrap();
    let person = hub(dir.path(), Some(StandIn::new(false)));
    let agent = hub(dir.path(), Some(StandIn::new(false)));
    let outputs = [("plate", "plate")];
    let first = ok(submit(&person, script("plate\n", &outputs)));
    let base = Digest::parse(
        first.metadata["outputs"]["plate"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let tenant = actor("mario").tenant;
    let before = person.state(&tenant).unwrap();
    assert_eq!(agent.state(&tenant).unwrap(), before);
    let ready = std::sync::Barrier::new(2);
    let save = |hub: &Hub, who, source| {
        let mut input = script(source, &outputs);
        input
            .base_revisions
            .insert("plate".into(), Some(base.clone()));
        ready.wait();
        design(hub, &actor(who), DesignCommand::Submit(Box::new(input)))
    };
    let (human, agent) = std::thread::scope(|threads| {
        let human = threads.spawn(|| save(&person, "mario", "plate\n\n"));
        let agent = threads.spawn(|| save(&agent, "agent-1", "plate\n\n\n"));
        (human.join().unwrap(), agent.join().unwrap())
    });
    assert_ne!(human.ok, agent.ok, "{human:#?}\n{agent:#?}");
    let (winner, loser) = if human.ok {
        (human, agent)
    } else {
        (agent, human)
    };
    let current = &winner.metadata["outputs"]["plate"]["revision"];
    assert_eq!(&loser.metadata["current_revision"], current);
    refused(
        &loser,
        &format!("current revision is {}", current.as_str().unwrap()),
    );
    assert!(loser
        .recovery_hint
        .unwrap()
        .contains("reconcile your edits"));

    let state = person.verify(&tenant).unwrap();
    let current = Digest::parse(current.as_str().unwrap()).unwrap();
    assert_eq!(state.revisions[&current].parent, Some(base.clone()));
    assert_eq!(
        state.parts[&PartId::parse("plate").unwrap()].revisions,
        vec![base, current]
    );
    assert_eq!(state.products.designs.submissions.len(), 2);
    assert_eq!(state.artifacts.len(), before.artifacts.len() + 2);
}

#[test]
fn a_prediction_that_misses_is_a_finding_and_a_worker_that_drifts_is_caught() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn::new(true)));
    let number = |text: &str| Decimal::parse(text).unwrap();

    let mut right = script("plate\n", &[("plate", "plate")]);
    right.predictions.insert(
        "plate".to_owned(),
        Prediction {
            volume_mm3: Some(number("56858.4")),
            bbox_mm: Some([number("100"), number("60"), number("10")]),
        },
    );
    let held = ok(submit(&hub, right));
    assert_eq!(held.metadata["predictions_hold"], true, "{held:#?}");

    // The agent expected a solid plate. The hole is there whether it expected it or not.
    let mut wrong = script("plate\n\n", &[("plate", "plate")]);
    wrong.base_revisions.insert(
        "plate".into(),
        Some(
            Digest::parse(
                held.metadata["outputs"]["plate"]["revision"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        ),
    );
    wrong.predictions.insert(
        "plate".to_owned(),
        Prediction {
            volume_mm3: Some(number("60000")),
            bbox_mm: Some([number("100"), number("60"), number("12")]),
        },
    );
    let missed = ok(submit(&hub, wrong));
    assert_eq!(missed.metadata["predictions_hold"], false);
    assert!(
        missed
            .findings
            .iter()
            .any(|finding| finding.contains("predicted volume 60000")),
        "{missed:#?}"
    );
    assert!(
        missed
            .findings
            .iter()
            .any(|finding| finding.contains("predicted Z size 12")),
        "{missed:#?}"
    );

    // This worker adds a counter to every file, so a rebuild gives different bytes. That is recorded.
    let submission = digest(&held, "submission");
    let drifted = ok(design(
        &hub,
        &actor("agent-1"),
        DesignCommand::Rebuild {
            submission: submission.clone(),
        },
    ));
    assert_eq!(drifted.metadata["passed"], false);
    assert_eq!(
        drifted.findings,
        ["Output plate came out as different bytes."]
    );
    let state = hub.state(&actor("mario").tenant).unwrap();
    assert!(!state.products.designs.submissions[&submission].rebuilds[0].reproduced);

    // Exact geometry is accepted and labelled: it has no recipe, takes no parameters and cannot be rebuilt.
    let exact = |parameters: ParameterEdit| SubmitInput {
        source: SourceInput::Exact {
            outputs: BTreeMap::from([("spacer".to_owned(), FileBytes(BLIND.to_vec()))]),
        },
        parameters,
        outputs: BTreeMap::from([("spacer".to_owned(), PartId::parse("spacer").unwrap())]),
        base_revisions: BTreeMap::from([("spacer".to_owned(), None)]),
        materials: BTreeMap::new(),
        quantities: BTreeMap::new(),
        predictions: BTreeMap::new(),
        claimed: BTreeMap::new(),
    };
    refused(
        &submit(
            &hub,
            exact(ParameterEdit(Some(BTreeMap::from([(
                "blind".to_owned(),
                Some(parameter("1")),
            )])))),
        ),
        "takes no parameters",
    );
    let taken = ok(submit(&hub, exact(ParameterEdit::default())));
    assert_eq!(taken.metadata["kind"], "exact");
    assert_eq!(taken.metadata["worker"], Value::Null);
    assert!(taken
        .findings
        .iter()
        .any(|finding| finding.contains("no recipe")));
    refused(
        &design(
            &hub,
            &actor("agent-1"),
            DesignCommand::Rebuild {
                submission: digest(&taken, "submission"),
            },
        ),
        "no recipe to rebuild",
    );

    // Bad input never reaches the worker.
    let with = |change: &dyn Fn(&mut SubmitInput)| {
        let mut input = script("plate\n", &[("plate", "plate")]);
        input.base_revisions.insert(
            "plate".into(),
            state.parts[&PartId::parse("plate").unwrap()]
                .revisions
                .last()
                .cloned(),
        );
        change(&mut input);
        submit(&hub, input)
    };
    let source = |files: &[(&str, &str)], entry: &str| SourceInput::Script {
        files: files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), FileBytes(text.as_bytes().to_vec())))
            .collect(),
        entry: entry.to_owned(),
    };
    refused(
        &with(&|input| input.source = source(&[("../escape.py", "plate")], "../escape.py")),
        "relative path",
    );
    refused(
        &with(&|input| input.source = source(&[("main.py", "plate")], "other.py")),
        "not among the source files",
    );
    refused(&with(&|input| input.outputs.clear()), "declare 1 to");
    refused(
        &with(&|input| {
            input
                .outputs
                .insert("plate2".to_owned(), PartId::parse("plate").unwrap());
        }),
        "same part",
    );
    refused(
        &with(&|input| {
            input
                .predictions
                .insert("ghost".to_owned(), Prediction::default());
        }),
        "not a declared output",
    );
    refused(
        &with(&|input| {
            input.parameters.set("blind", parameter("2"));
        }),
        "outside its declared range",
    );
    refused(
        &with(&|input| {
            input.parameters.set(
                "wall".to_owned(),
                Parameter {
                    value: number("3"),
                    unit: " ".into(),
                    min: None,
                    max: None,
                },
            );
        }),
        "has no unit",
    );
    let customer = Context {
        role: Role::Customer,
        ..actor("buyer")
    };
    refused(
        &design(&hub, &customer, DesignCommand::Show { submission }),
        "staff only",
    );
}

/// A geometry worker that reads every file as a valid solid it cannot measure.
struct Unmeasured;

impl GeometryWorker for Unmeasured {
    fn name(&self) -> &str {
        "unmeasured"
    }

    fn version(&self) -> &str {
        "1"
    }

    fn inspect(&self, _input: &GeometryInput<'_>) -> Result<GeometryReport, Error> {
        Ok(GeometryReport {
            method: "stand-in".into(),
            source_unit: LengthUnit::Millimetre,
            valid: true,
            findings: vec!["2 B-spline face(s) are not covered by exact integration.".into()],
            measurements: None,
            features: Vec::new(),
            thin_sections: Vec::new(),
            corners: Vec::new(),
        })
    }

    fn render(&self, _input: &GeometryInput<'_>) -> Result<Vec<u8>, Error> {
        Ok(Vec::new())
    }
}

#[test]
fn a_prediction_that_could_not_be_compared_is_a_finding() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::with_clock(dir.path(), Box::new(FixedClock))
        .with_geometry(Box::new(Unmeasured))
        .with_design_worker(Box::new(StandIn::new(false)));
    let mut input = script("plate\n", &[("plate", "plate")]);
    input.predictions.insert(
        "plate".to_owned(),
        Prediction {
            volume_mm3: Some(Decimal::parse("1").unwrap()),
            bbox_mm: None,
        },
    );
    let submitted = ok(submit(&hub, input));
    assert_eq!(
        submitted.metadata["predictions_hold"], false,
        "{submitted:#?}"
    );
    assert!(
        submitted
            .findings
            .iter()
            .any(|finding| finding.contains("Output plate: not measured")
                && finding.contains("B-spline")),
        "{submitted:#?}"
    );
    let state = hub.state(&actor("mario").tenant).unwrap();
    let record = &state.products.designs.submissions[&digest(&submitted, "submission")];
    assert_eq!(record.content.findings.len(), 1);
}

/// A design worker whose every output is the same bytes.
struct Emits(Vec<u8>);

impl DesignWorker for Emits {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "emits".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn rebuild(&self, _input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        Ok(BTreeMap::from([("plate".to_owned(), self.0.clone())]))
    }
}

fn emitting(root: &Path, bytes: Vec<u8>) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock))
        .with_geometry(Box::new(LocalGeometryWorker))
        .with_design_worker(Box::new(Emits(bytes)))
}

#[test]
fn an_output_that_is_not_step_at_all_is_refused_and_not_stored() {
    for bytes in [
        b"plate = box(10, 10, 10)\n".to_vec(),
        // A header, but no STEP text after it.
        b"ISO-10303-21;\nnot a data section".to_vec(),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let hub = emitting(dir.path(), bytes);
        let before = hub.state(&actor("mario").tenant).unwrap();
        refused(
            &submit(&hub, script("plate\n", &[("plate", "plate")])),
            "is not STEP",
        );
        assert_eq!(hub.state(&actor("mario").tenant).unwrap(), before);
    }
}

#[test]
fn step_the_geometry_worker_does_not_support_is_stored_with_a_finding() {
    let dir = tempfile::tempdir().unwrap();
    // Valid STEP in a length unit the worker does not read.
    let text = String::from_utf8(PLATE.to_vec()).unwrap();
    assert!(text.contains("SI_UNIT(.MILLI.,.METRE.)"));
    let unsupported = text.replace("SI_UNIT(.MILLI.,.METRE.)", "SI_UNIT(.NANO.,.METRE.)");
    let hub = emitting(dir.path(), unsupported.into_bytes());
    let mut input = script("plate\n", &[("plate", "plate")]);
    input.predictions.insert(
        "plate".to_owned(),
        Prediction {
            volume_mm3: Some(Decimal::parse("1").unwrap()),
            bbox_mm: None,
        },
    );
    let submitted = ok(submit(&hub, input));
    assert_eq!(
        submitted.metadata["predictions_hold"], false,
        "{submitted:#?}"
    );
    assert!(
        submitted
            .findings
            .iter()
            .any(|finding| finding.contains("Output plate: not measured")
                && finding.contains("length unit")),
        "{submitted:#?}"
    );
    let state = hub.state(&actor("mario").tenant).unwrap();
    let record = &state.products.designs.submissions[&digest(&submitted, "submission")];
    assert_eq!(record.content.findings.len(), 1);
}

#[test]
fn a_stand_in_agent_takes_a_brief_to_a_checked_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn::new(false)));
    let mario = actor("mario");
    let agent = actor("agent-1");
    let product = |who: &Context, command| ok(hub.execute(who, Command::Product(command)));

    // A person states the brief and confirms what the product must meet.
    let brief = ok(hub.execute(
        &mario,
        Command::AddArtifact {
            bytes: b"A stand: one plate on one spacer. No more than two different parts.".to_vec(),
            media_type: "text/plain".into(),
            name: Some("brief.txt".into()),
        },
    ))
    .artifacts[0]
        .clone();
    product(&mario, ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
        content: serde_json::from_value(json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"] })).unwrap(),
    }));
    product(
        &mario,
        ProductCommand::Create {
            product: ProductId::parse("stand").unwrap(),
            name: "Stand".into(),
        },
    );
    let proposed = product(&agent, ProductCommand::Verify(VerificationCommand::AddRequirement {
        content: serde_json::from_value(json!({
            "product": "stand", "statement": "No more than two different parts.", "source": format!("brief {brief}"),
            "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 2 }
        }))
        .unwrap(),
    }));
    let requirement = digest(&proposed, "requirement");
    product(
        &mario,
        ProductCommand::Verify(VerificationCommand::ConfirmRequirement {
            requirement: requirement.clone(),
        }),
    );

    // The agent hands in one program for the whole product. The hub rebuilds it.
    let mut input = script(
        "plate\nspacer\n",
        &[("plate", "plate"), ("spacer", "spacer")],
    );
    input.parameters.set("blind", parameter("0"));
    let submitted = ok(submit(&hub, input));
    let revision = |name: &str| {
        submitted.metadata["outputs"][name]["revision"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // It makes the product revision from the rebuilt parts only.
    let stand = digest(
        &product(&agent, ProductCommand::Revise {
            change: None,
            product: ProductId::parse("stand").unwrap(),
            parent: None,
            lines: serde_json::from_value(json!([
                { "designator": "A1", "item": { "part_revision": revision("plate") }, "quantity": { "value": 1, "unit": "each" }, "route": "make" },
                { "designator": "A2", "item": { "part_revision": revision("spacer") }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }
            ]))
            .unwrap(),
        }),
        "product_revision",
    );

    // The hub checks the candidate against the confirmed requirement.
    let checked = product(
        &agent,
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: stand.clone(),
        }),
    );
    assert_eq!(checked.metadata["passed"], true);
    let matrix = product(
        &agent,
        ProductCommand::Verify(VerificationCommand::Matrix { revision: stand }),
    );
    assert_eq!(matrix.metadata["all_verified"], true);
    assert_eq!(
        matrix.metadata["requirements"][0]["state"],
        "verified_by_analysis"
    );
    assert_eq!(
        matrix.metadata["requirements"][0]["requirement"],
        requirement.as_str()
    );
}

/// Appends a design event, signed by `who`, straight to the log and replays it.
fn forge(root: &Path, who: &str, record: DesignEvent) -> Result<TenantState, Error> {
    let tenant = actor("mario").tenant;
    let log = FsEventLog::new(root);
    let mut events = log.read(&tenant).unwrap();
    let mut forged = log
        .append_all(
            &tenant,
            &ActorId::parse(who).unwrap(),
            FixedClock.now_ms(),
            None,
            vec![EventKind::Product {
                record: ProductEvent::Design { record },
            }],
        )
        .unwrap();
    events.append(&mut forged);
    TenantState::replay(&events)
}

/// The content of a recorded submission, changed and given its new id.
fn forged_submission(
    hub: &Hub,
    submission: &Digest,
    change: impl Fn(&mut SubmissionContent),
) -> DesignEvent {
    let state = hub.state(&actor("mario").tenant).unwrap();
    let mut content = state.products.designs.submissions[submission]
        .content
        .clone();
    change(&mut content);
    DesignEvent::Submitted {
        submission: content.id().unwrap(),
        content,
    }
}

/// A change made to a recorded submission before it is forged.
type Change = dyn Fn(&mut SubmissionContent);

#[test]
fn a_forged_submission_that_planning_would_refuse_fails_replay() {
    let number = |text: &str| Decimal::parse(text).unwrap();
    let cases: [(&str, Box<Change>); 5] = [
        (
            "outside its declared range",
            Box::new(|content| {
                content
                    .parameters
                    .insert("blind".to_owned(), parameter("2"));
            }),
        ),
        (
            "is not 1 to 64 letters",
            Box::new(|content| {
                let output = content.outputs.remove("plate").unwrap();
                content.outputs.insert("../plate".to_owned(), output);
            }),
        ),
        (
            "takes no parameters",
            Box::new(move |content| {
                content.kind = SourceKind::Exact;
                content.tree = None;
                content.worker = None;
                content.parameters.insert(
                    "wall".to_owned(),
                    Parameter {
                        value: number("3"),
                        unit: "mm".into(),
                        min: None,
                        max: None,
                    },
                );
            }),
        ),
        (
            // Its geometry is not what its part revision holds.
            "output plate does not match its part revision",
            Box::new(|content| {
                content.outputs.get_mut("plate").unwrap().geometry = Digest::of(BLIND);
            }),
        ),
        (
            "same part",
            Box::new(|content| {
                let output = content.outputs["plate"].clone();
                content.outputs.insert("plate2".to_owned(), output);
            }),
        ),
    ];
    for (needle, change) in cases {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path(), Some(StandIn::new(false)));
        let submission = digest(
            &ok(submit(&hub, script("plate\n", &[("plate", "plate")]))),
            "submission",
        );
        let error = forge(
            dir.path(),
            "agent-1",
            forged_submission(&hub, &submission, change),
        )
        .unwrap_err();
        assert!(error.to_string().contains(needle), "{needle}: {error}");
    }
}

#[test]
fn a_rebuild_refuses_a_source_tree_with_a_path_outside_the_work_area() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn::new(false)));
    let submission = digest(
        &ok(submit(&hub, script("plate\n", &[("plate", "plate")]))),
        "submission",
    );
    let entry = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: b"plate\n".to_vec(),
            media_type: "text/plain".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let manifest = serde_json::to_vec(&json!({
        "entry": "main.py",
        "files": { "main.py": entry, "../../escape.py": entry }
    }))
    .unwrap();
    let tree = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: manifest,
            media_type: "application/json".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let forged = forged_submission(&hub, &submission, |content| {
        content.tree = Some(tree.clone());
    });
    let DesignEvent::Submitted {
        submission: forged_id,
        ..
    } = &forged
    else {
        unreachable!()
    };
    let forged_id = forged_id.clone();
    forge(dir.path(), "agent-1", forged).unwrap();
    let reopened = self::hub(dir.path(), Some(StandIn::new(false)));
    refused(
        &design(
            &reopened,
            &actor("agent-1"),
            DesignCommand::Rebuild {
                submission: forged_id,
            },
        ),
        "relative path",
    );
}

#[test]
fn parameters_have_a_count_and_unit_length_limit() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn::new(false)));
    let mut many = script("plate\n", &[("plate", "plate")]);
    for index in 0..65 {
        many.parameters.set(format!("p{index}"), parameter("0"));
    }
    refused(&submit(&hub, many), "at most 64 parameters");
    let mut long = script("plate\n", &[("plate", "plate")]);
    let mut wide = parameter("0");
    wide.unit = "m".repeat(300);
    long.parameters.set("wall", wide);
    refused(&submit(&hub, long), "unit");
}

#[test]
fn a_prediction_with_no_geometry_worker_is_a_finding() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::with_clock(dir.path(), Box::new(FixedClock))
        .with_design_worker(Box::new(StandIn::new(false)));
    let mut input = script("plate\n", &[("plate", "plate")]);
    input
        .predictions
        .insert("plate".to_owned(), Prediction::default());
    let submitted = ok(submit(&hub, input));
    assert_eq!(submitted.metadata["predictions_hold"], false);
    assert!(submitted
        .findings
        .iter()
        .any(|finding| finding.contains("no geometry worker")));
}
