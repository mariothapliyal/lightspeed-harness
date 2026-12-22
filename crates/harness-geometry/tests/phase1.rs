//! Phase 1 through the hub: a stand-in model reads a request, inspects the
//! geometry, ties requirements to features and checks them. No real model is
//! called; the stand-in decides each step only from earlier tool results.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;

use harness_core::requirement::{
    Measure, QuestionContent, RequirementContent, RequirementKind, Source,
};
use harness_core::{
    ActorId, Command, Context, Digest, Hub, Length, LengthUnit, PartId, Role, TenantId, ToolResult,
};
use harness_geometry::LocalGeometryWorker;
use serde_json::Value;

const REQUEST: &str = "Hi,\nPlease quote the plate in the attached STEP.\n- Bore: Ø20 +0.021/0 mm\n- Thickness 10 ± 0.1\nMaterial: 6061-T6\nQty: 25\nThanks\n";

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn context(tenant: &str, actor: &str) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse(actor).unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn hub(root: &std::path::Path) -> Hub {
    Hub::open(root).with_geometry(Box::new(LocalGeometryWorker))
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{result:#?}");
    result
}

fn digest(result: &ToolResult, key: &str) -> Digest {
    Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
}

fn add(hub: &Hub, cx: &Context, bytes: Vec<u8>, media_type: &str) -> Digest {
    ok(hub.execute(
        cx,
        Command::AddArtifact {
            bytes,
            media_type: media_type.to_owned(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone()
}

/// Sets up a part with a STEP model, its STL export and the request text.
fn setup(hub: &Hub, cx: &Context) -> (PartId, Digest, Digest) {
    let part = PartId::parse("plate").unwrap();
    ok(hub.execute(
        cx,
        Command::CreatePart {
            part: part.clone(),
            name: "Plate".to_owned(),
        },
    ));
    let step = add(hub, cx, fixture("plate_with_hole.step"), "model/step");
    let stl = add(hub, cx, fixture("plate_with_hole.stl"), "model/stl");
    let request = add(hub, cx, REQUEST.as_bytes().to_vec(), "text/plain");
    let revision = ok(hub.execute(
        cx,
        Command::CreateRevision {
            part: part.clone(),
            parent: None,
            artifacts: BTreeMap::from([("geometry".to_owned(), step), ("mesh".to_owned(), stl)]),
            material: Some("6061-T6".to_owned()),
            quantity: Some(25),
            units: BTreeMap::from([("mesh".to_owned(), LengthUnit::Millimetre)]),
        },
    ));
    (part, digest(&revision, "revision"), request)
}

/// The stand-in model: picks the next command from what it has seen.
struct StandIn {
    part: PartId,
    revision: Digest,
    request: Digest,
    seen: Vec<ToolResult>,
}

impl StandIn {
    fn next(&self, hub: &Hub, cx: &Context) -> Option<Command> {
        match self.seen.len() {
            0 => Some(Command::ReadIntake {
                part: self.part.clone(),
                artifact: self.request.clone(),
            }),
            1 => Some(Command::InspectGeometry {
                revision: self.revision.clone(),
                role: "geometry".to_owned(),
                cross_check: Some("mesh".to_owned()),
            }),
            2 => Some(Command::RenderGeometry {
                revision: self.revision.clone(),
                role: "geometry".to_owned(),
            }),
            3 => Some(Command::CheckRequirements {
                revision: self.revision.clone(),
            }),
            _ => {
                // Find the hole whose size matches the stated bore and tie the
                // bore requirement to it, the way an agent proposes and a person confirms.
                let state = hub.state(&cx.tenant).unwrap();
                let unconfirmed = state
                    .requirements
                    .iter()
                    .find(|(_, r)| r.confirmed_by.is_none())?;
                let feature = match &unconfirmed.1.content.requirement {
                    RequirementKind::Dimension { nominal, .. } => self.seen[1].metadata["features"]
                        .as_array()?
                        .iter()
                        .find(|f| {
                            (f["diameter_mm"].as_f64().unwrap_or(0.0) - nominal.to_mm()).abs() < 0.5
                        })
                        .and_then(|f| f["id"].as_str())
                        .map(str::to_owned),
                    _ => None,
                };
                Some(Command::ConfirmRequirement {
                    requirement: unconfirmed.0.clone(),
                    feature,
                })
            }
        }
    }
}

#[test]
fn a_stand_in_model_understands_a_part_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let agent = context("acme", "agent");
    let person = context("acme", "mario");
    let (part, revision, request) = setup(&hub, &agent);
    let mut model = StandIn {
        part: part.clone(),
        revision: revision.clone(),
        request,
        seen: Vec::new(),
    };
    for _ in 0..10 {
        let Some(command) = model.next(&hub, &agent) else {
            break;
        };
        // Confirming is a person's act; the agent only proposes it.
        let who = if matches!(command, Command::ConfirmRequirement { .. }) {
            &person
        } else {
            &agent
        };
        model.seen.push(ok(hub.execute(who, command)));
    }
    let [intake, inspect, render, early_check, ..] = model.seen.as_slice() else {
        panic!("too few steps")
    };

    // Intake: bore, material and quantity read; the unitless thickness is a question.
    assert_eq!(intake.metadata["requirements"].as_array().unwrap().len(), 3);
    assert_eq!(intake.metadata["questions"].as_array().unwrap().len(), 1);

    // Inspection: valid, cross-checked, one through hole of 20 mm.
    assert_eq!(
        inspect.metadata["passed"],
        Value::Bool(true),
        "{inspect:#?}"
    );
    let features = inspect.metadata["features"].as_array().unwrap();
    assert_eq!(features.len(), 1);
    assert_eq!(features[0]["kind"], "hole");
    assert_eq!(features[0]["through"], true);
    let volume = inspect.metadata["measurements"]["volume_mm3"]
        .as_f64()
        .unwrap();
    assert!((volume - (60000.0 - 1000.0 * std::f64::consts::PI)).abs() < 1e-6);
    // The plate itself is a thin floor, reported for the FieldCraft DFM check.
    let sections = inspect.metadata["thin_sections"].as_array().unwrap();
    assert_eq!(sections.len(), 1, "{sections:?}");
    assert_eq!(sections[0]["kind"], "floor");
    assert_eq!(sections[0]["thickness_mm"], 10.0);

    // Render: an SVG artifact, flagged as display only.
    let svg = hub.artifact(&agent.tenant, &render.artifacts[0]).unwrap();
    assert!(svg.starts_with(b"<svg"));
    assert!(render.findings[0].contains("not evidence"));

    // Before confirmation nothing is treated as fact.
    assert_eq!(early_check.metadata["passed"], Value::Bool(false));
    assert!(early_check
        .findings
        .iter()
        .any(|f| f.contains("unconfirmed")));

    let state = hub.state(&agent.tenant).unwrap();
    assert!(state
        .requirements
        .values()
        .all(|r| r.confirmed_by.as_ref().map(ActorId::as_str) == Some("mario")));
    let bore = state
        .requirements
        .values()
        .find(|r| matches!(r.content.requirement, RequirementKind::Dimension { .. }))
        .unwrap();
    assert_eq!(bore.feature.as_deref(), features[0]["id"].as_str());

    // The open question still blocks; answering it lets the check pass.
    let blocked = ok(hub.execute(
        &agent,
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    assert_eq!(blocked.metadata["passed"], Value::Bool(false));
    assert!(blocked.findings.iter().any(|f| f.contains("questions")));
    let question = state.questions.keys().next().unwrap().clone();
    ok(hub.execute(
        &person,
        Command::AnswerQuestion {
            question,
            answer: "10 mm ± 0.1 mm".to_owned(),
        },
    ));
    let passed = ok(hub.execute(
        &agent,
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    assert_eq!(passed.metadata["passed"], Value::Bool(true), "{passed:#?}");

    // A stated bore the model does not meet is caught.
    let hole = features[0]["id"].as_str().unwrap().to_owned();
    let tight = ok(hub.execute(
        &person,
        Command::AddRequirement {
            content: RequirementContent {
                part: part.clone(),
                feature: Some(hole),
                requirement: RequirementKind::Dimension {
                    nominal: Length::parse("19.9 mm").unwrap(),
                    upper: Length::parse("0.05 mm").unwrap(),
                    lower: Length::parse("-0.05 mm").unwrap(),
                    measure: Some(Measure::Diameter),
                },
                source: Source::Stated {
                    by: person.actor.clone(),
                    text: "bore 19.9 ± 0.05".to_owned(),
                },
            },
        },
    ));
    ok(hub.execute(
        &person,
        Command::ConfirmRequirement {
            requirement: digest(&tight, "requirement"),
            feature: None,
        },
    ));
    let failed = ok(hub.execute(
        &agent,
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    assert_eq!(failed.metadata["passed"], Value::Bool(false));
    assert!(
        failed.findings.iter().any(|f| f.contains("outside 19.85")),
        "{:?}",
        failed.findings
    );

    // Everything above is in the log and replays to the same state.
    let replayed = hub.verify(&agent.tenant).unwrap();
    assert_eq!(replayed, hub.state(&agent.tenant).unwrap());
    assert_eq!(replayed.evidence.len(), 5);
}

#[test]
fn refusals_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let agent = context("acme", "agent");
    let (part, revision, request) = setup(&hub, &agent);
    let before = hub.state(&agent.tenant).unwrap();

    let refusals = vec![
        // A quote that is not what the artifact says.
        Command::RaiseQuestion {
            content: QuestionContent {
                part: part.clone(),
                text: "Which finish?".to_owned(),
                source: Source::Artifact {
                    artifact: request.clone(),
                    start: 0,
                    end: 3,
                    excerpt: "Bye".to_owned(),
                },
            },
        },
        // A statement recorded in someone else's name.
        Command::AddRequirement {
            content: RequirementContent {
                part: part.clone(),
                feature: None,
                requirement: RequirementKind::Quantity { count: 5 },
                source: Source::Stated {
                    by: ActorId::parse("mario").unwrap(),
                    text: "five".to_owned(),
                },
            },
        },
        // A feature no inspection has found.
        Command::ConfirmRequirement {
            requirement: Digest::of(b"none"),
            feature: Some("hole-00000000".to_owned()),
        },
        // Requirements cannot be checked before the geometry is inspected.
        Command::CheckRequirements {
            revision: revision.clone(),
        },
        // An unknown role.
        Command::InspectGeometry {
            revision: revision.clone(),
            role: "drawing".to_owned(),
            cross_check: None,
        },
    ];
    for command in refusals {
        let result = hub.execute(&agent, command);
        assert!(!result.ok, "{result:#?}");
        assert!(result.recovery_hint.is_some());
    }
    assert_eq!(hub.state(&agent.tenant).unwrap(), before);

    // Confirming a feature that does not exist is refused even after inspection.
    ok(hub.execute(
        &agent,
        Command::ReadIntake {
            part,
            artifact: request,
        },
    ));
    ok(hub.execute(
        &agent,
        Command::InspectGeometry {
            revision,
            role: "geometry".to_owned(),
            cross_check: None,
        },
    ));
    let state = hub.state(&agent.tenant).unwrap();
    let requirement = state.requirements.keys().next().unwrap().clone();
    let result = hub.execute(
        &agent,
        Command::ConfirmRequirement {
            requirement,
            feature: Some("hole-00000000".to_owned()),
        },
    );
    assert!(!result.ok);

    // A hub with no geometry worker refuses geometry commands.
    let bare = Hub::open(dir.path());
    let revision = state.revisions.keys().next().unwrap().clone();
    assert!(
        !bare
            .execute(
                &agent,
                Command::RenderGeometry {
                    revision,
                    role: "geometry".to_owned()
                }
            )
            .ok
    );
}

#[test]
fn one_method_alone_is_flagged_and_an_stl_needs_its_unit() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cx = context("acme", "agent");
    let (part, revision, _) = setup(&hub, &cx);
    let single = ok(hub.execute(
        &cx,
        Command::InspectGeometry {
            revision: revision.clone(),
            role: "geometry".to_owned(),
            cross_check: None,
        },
    ));
    assert!(single
        .findings
        .iter()
        .any(|f| f.contains("one method only")));

    // The same mesh with no declared unit cannot be measured.
    let stl = hub.state(&cx.tenant).unwrap().revisions[&revision].artifacts["mesh"].clone();
    let unitless = ok(hub.execute(
        &cx,
        Command::CreateRevision {
            part,
            parent: Some(revision),
            artifacts: BTreeMap::from([("mesh".to_owned(), stl)]),
            material: None,
            quantity: None,
            units: BTreeMap::new(),
        },
    ));
    let refused = hub.execute(
        &cx,
        Command::InspectGeometry {
            revision: digest(&unitless, "revision"),
            role: "mesh".to_owned(),
            cross_check: None,
        },
    );
    assert!(!refused.ok);
    assert!(refused.summary.contains("no unit"), "{}", refused.summary);
}

#[test]
fn tenants_cannot_see_each_others_requests() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let (_, _, request) = setup(&hub, &context("acme", "agent"));
    let other = context("globex", "agent");
    ok(hub.execute(
        &other,
        Command::CreatePart {
            part: PartId::parse("plate").unwrap(),
            name: "Plate".to_owned(),
        },
    ));
    let result = hub.execute(
        &other,
        Command::ReadIntake {
            part: PartId::parse("plate").unwrap(),
            artifact: request,
        },
    );
    assert!(!result.ok);
    assert!(hub.state(&other.tenant).unwrap().requirements.is_empty());
}

#[test]
fn a_later_failed_cross_check_withdraws_an_earlier_pass() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cx = context("acme", "agent");
    let part = PartId::parse("plate").unwrap();
    ok(hub.execute(
        &cx,
        Command::CreatePart {
            part: part.clone(),
            name: "Plate".to_owned(),
        },
    ));
    let step = add(&hub, &cx, fixture("plate_with_hole.step"), "model/step");
    let stl = add(&hub, &cx, fixture("plate_with_hole.stl"), "model/stl");
    // The mesh is declared in the wrong unit, so the methods disagree.
    let revision = digest(
        &ok(hub.execute(
            &cx,
            Command::CreateRevision {
                part,
                parent: None,
                artifacts: BTreeMap::from([
                    ("geometry".to_owned(), step),
                    ("mesh".to_owned(), stl),
                ]),
                material: None,
                quantity: None,
                units: BTreeMap::from([("mesh".to_owned(), LengthUnit::Inch)]),
            },
        )),
        "revision",
    );
    let inspect = |cross_check: Option<&str>| {
        ok(hub.execute(
            &cx,
            Command::InspectGeometry {
                revision: revision.clone(),
                role: "geometry".to_owned(),
                cross_check: cross_check.map(str::to_owned),
            },
        ))
    };
    assert_eq!(inspect(None).metadata["passed"], Value::Bool(true));
    ok(hub.execute(
        &cx,
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    assert_eq!(inspect(Some("mesh")).metadata["passed"], Value::Bool(false));
    let refused = |why: &str| {
        let reply = hub.execute(
            &cx,
            Command::CheckRequirements {
                revision: revision.clone(),
            },
        );
        assert!(!reply.ok);
        assert!(reply.summary.contains(why), "{}", reply.summary);
    };
    refused("disagree about the part");
    // Inspecting again by one method settles no disagreement between two
    // files, and the refusal does not send anyone to do it.
    assert_eq!(inspect(None).metadata["passed"], Value::Bool(true));
    refused("inspecting one of them again does not settle it");
    // A file is not a cross-check of itself.
    let itself = hub.execute(
        &cx,
        Command::InspectGeometry {
            revision,
            role: "geometry".to_owned(),
            cross_check: Some("geometry".to_owned()),
        },
    );
    assert!(!itself.ok);
    assert!(itself.summary.contains("same file"), "{}", itself.summary);
}

/// Another file measured against the part's own, and agreeing, says nothing
/// against the inspection of the part's own file: that one still counts.
#[test]
fn an_agreeing_cross_check_of_another_file_leaves_the_parts_inspection_standing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cx = context("acme", "agent");
    let part = PartId::parse("plate").unwrap();
    ok(hub.execute(
        &cx,
        Command::CreatePart {
            part: part.clone(),
            name: "Plate".to_owned(),
        },
    ));
    let step = add(&hub, &cx, fixture("plate_with_hole.step"), "model/step");
    let stl = add(&hub, &cx, fixture("plate_with_hole.stl"), "model/stl");
    let revision = digest(
        &ok(hub.execute(
            &cx,
            Command::CreateRevision {
                part,
                parent: None,
                artifacts: BTreeMap::from([
                    ("geometry".to_owned(), step),
                    ("mesh".to_owned(), stl),
                ]),
                material: None,
                quantity: None,
                units: BTreeMap::from([("mesh".to_owned(), LengthUnit::Millimetre)]),
            },
        )),
        "revision",
    );
    let inspect = |role: &str, against: Option<&str>| {
        let result = ok(hub.execute(
            &cx,
            Command::InspectGeometry {
                revision: revision.clone(),
                role: role.to_owned(),
                cross_check: against.map(str::to_owned),
            },
        ));
        assert_eq!(result.metadata["passed"], Value::Bool(true), "{result:#?}");
    };
    inspect("geometry", None);
    inspect("mesh", Some("geometry"));
    ok(hub.execute(
        &cx,
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    let state = hub.state(&cx.tenant).unwrap();
    let (_, counted) = state.counted_inspection(&revision).unwrap();
    assert_eq!(counted.inputs.len(), 1);
}

#[test]
fn two_files_read_by_one_method_are_not_a_cross_check() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cx = context("acme", "agent");
    let part = PartId::parse("plate").unwrap();
    ok(hub.execute(
        &cx,
        Command::CreatePart {
            part: part.clone(),
            name: "Plate".to_owned(),
        },
    ));
    let step = fixture("plate_with_hole.step");
    let mut copy = step.clone();
    copy.extend_from_slice(b"\n");
    let first = add(&hub, &cx, step, "model/step");
    let second = add(&hub, &cx, copy, "model/step");
    let revision = digest(
        &ok(hub.execute(
            &cx,
            Command::CreateRevision {
                part,
                parent: None,
                artifacts: BTreeMap::from([
                    ("geometry".to_owned(), first),
                    ("copy".to_owned(), second),
                ]),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        )),
        "revision",
    );
    let result = ok(hub.execute(
        &cx,
        Command::InspectGeometry {
            revision,
            role: "geometry".to_owned(),
            cross_check: Some("copy".to_owned()),
        },
    ));
    assert_eq!(result.metadata["passed"], Value::Bool(false));
    assert!(
        result
            .findings
            .iter()
            .any(|f| f.contains("not independent")),
        "{:?}",
        result.findings
    );
}

#[test]
fn a_confirmed_requirement_can_later_be_tied_to_a_feature_once() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cx = context("acme", "mario");
    let (part, revision, request) = setup(&hub, &cx);
    ok(hub.execute(
        &cx,
        Command::ReadIntake {
            part,
            artifact: request,
        },
    ));
    let inspected = ok(hub.execute(
        &cx,
        Command::InspectGeometry {
            revision,
            role: "geometry".to_owned(),
            cross_check: Some("mesh".to_owned()),
        },
    ));
    let hole = inspected.metadata["features"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let state = hub.state(&cx.tenant).unwrap();
    let (bore, _) = state
        .requirements
        .iter()
        .find(|(_, r)| matches!(r.content.requirement, RequirementKind::Dimension { .. }))
        .unwrap();
    let confirm = |feature: Option<&str>| {
        hub.execute(
            &cx,
            Command::ConfirmRequirement {
                requirement: bore.clone(),
                feature: feature.map(str::to_owned),
            },
        )
    };
    ok(confirm(None));
    assert!(!confirm(None).ok);
    ok(confirm(Some(&hole)));
    assert!(!confirm(Some(&hole)).ok);
    assert_eq!(
        hub.state(&cx.tenant).unwrap().requirements[bore]
            .feature
            .as_deref(),
        Some(hole.as_str())
    );
}

#[test]
fn a_depth_is_checked_against_the_hole_length_not_its_diameter() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let cx = context("acme", "mario");
    let part = PartId::parse("block").unwrap();
    ok(hub.execute(
        &cx,
        Command::CreatePart {
            part: part.clone(),
            name: "Block".to_owned(),
        },
    ));
    let step = add(&hub, &cx, fixture("blind_hole.step"), "model/step");
    let stl = add(&hub, &cx, fixture("blind_hole.stl"), "model/stl");
    let revision = digest(
        &ok(hub.execute(
            &cx,
            Command::CreateRevision {
                part: part.clone(),
                parent: None,
                artifacts: BTreeMap::from([
                    ("geometry".to_owned(), step),
                    ("mesh".to_owned(), stl),
                ]),
                material: None,
                quantity: None,
                units: BTreeMap::from([("mesh".to_owned(), LengthUnit::Millimetre)]),
            },
        )),
        "revision",
    );
    let inspected = ok(hub.execute(
        &cx,
        Command::InspectGeometry {
            revision: revision.clone(),
            role: "geometry".to_owned(),
            cross_check: Some("mesh".to_owned()),
        },
    ));
    let hole = &inspected.metadata["features"][0];
    assert!((hole["diameter_mm"].as_f64().unwrap() - 10.0).abs() < 1e-6);
    assert!((hole["length_mm"].as_f64().unwrap() - 15.0).abs() < 1e-6);
    let hole = hole["id"].as_str().unwrap().to_owned();

    let check = |nominal: &str, measure: Option<Measure>| {
        let added = ok(hub.execute(
            &cx,
            Command::AddRequirement {
                content: RequirementContent {
                    part: part.clone(),
                    feature: Some(hole.clone()),
                    requirement: RequirementKind::Dimension {
                        nominal: Length::parse(nominal).unwrap(),
                        upper: Length::parse("0.1 mm").unwrap(),
                        lower: Length::parse("-0.1 mm").unwrap(),
                        measure,
                    },
                    source: Source::Stated {
                        by: cx.actor.clone(),
                        text: format!("{nominal} ± 0.1 mm"),
                    },
                },
            },
        ));
        ok(hub.execute(
            &cx,
            Command::ConfirmRequirement {
                requirement: digest(&added, "requirement"),
                feature: None,
            },
        ));
        ok(hub.execute(
            &cx,
            Command::CheckRequirements {
                revision: revision.clone(),
            },
        ))
    };
    let deep = check("15 mm", Some(Measure::Length));
    assert_eq!(deep.metadata["passed"], Value::Bool(true), "{deep:#?}");
    // A 10 mm depth matches the diameter, so it must still fail.
    let shallow = check("10 mm", Some(Measure::Length));
    assert_eq!(
        shallow.metadata["passed"],
        Value::Bool(false),
        "{shallow:#?}"
    );
    // A size that does not say what it measures cannot be tied to the hole.
    let unsaid = |feature: Option<String>| {
        hub.execute(
            &cx,
            Command::AddRequirement {
                content: RequirementContent {
                    part: part.clone(),
                    feature,
                    requirement: RequirementKind::Dimension {
                        nominal: Length::parse("10 mm").unwrap(),
                        upper: Length::parse("0.1 mm").unwrap(),
                        lower: Length::parse("-0.1 mm").unwrap(),
                        measure: None,
                    },
                    source: Source::Stated {
                        by: cx.actor.clone(),
                        text: "10 mm ± 0.1 mm".to_owned(),
                    },
                },
            },
        )
    };
    assert!(!unsaid(Some(hole.clone())).ok);
    let loose = ok(unsaid(None));
    let tie = hub.execute(
        &cx,
        Command::ConfirmRequirement {
            requirement: digest(&loose, "requirement"),
            feature: Some(hole.clone()),
        },
    );
    assert!(!tie.ok, "{tie:#?}");
}
