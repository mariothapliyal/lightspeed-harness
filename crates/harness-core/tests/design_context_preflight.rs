//! Tests for `design.context` and `design.preflight` hub commands (D4.1).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use harness_core::design::{
    DesignCommand, DesignRequestDecision, DesignRequestInput, DesignRequestStatus, DesignTarget,
    DesignWorker, FileBytes, ParameterEdit, Prediction, PreflightInput, ProposalInput,
    ProposalSource, RebuildInput, SourceInput, SubmitInput, WorkerId,
};
use harness_core::event::{EventKind, FsEventLog};
use harness_core::gate::{Basis, GateCommand, GateEvent, Level};
use harness_core::geometry::{GeometryInput, GeometryReport, GeometryWorker, Measurements};
use harness_core::order::{HandoffContent, OrderCommand};
use harness_core::product::{Line, ProductCommand, ProductEvent};
use harness_core::requirement::{QuestionContent, Source};
use harness_core::shop::{MachineProfile, PriceBook, ServiceTier};
use harness_core::state::TenantState;
use harness_core::verification::{AssumptionContent, VerificationCommand};
use harness_core::{
    ActorId, Command, Context, Digest, Error, Hub, LengthUnit, PartId, ProductId, Role,
    SourcingCommand, TenantId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::*;

/// Parses SolidCraft design JSON (`{"format": "solidcraft/1", "bodies": [...]}`)
/// and emits a compact JSON payload per body with its `size` (mm) so our
/// stand-in geometry worker can measure it deterministically.
struct SolidCraftStandIn {
    calls: Arc<AtomicUsize>,
}

impl DesignWorker for SolidCraftStandIn {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "solidcraft-stand-in".into(),
            version: "1".into(),
            sandboxed: false,
        }
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let bytes = input
            .files
            .get(input.entry)
            .ok_or_else(|| Error::invalid("entry", "missing entry"))?;
        let doc: Value = serde_json::from_slice(bytes)
            .map_err(|e| Error::invalid("solidcraft", format!("invalid JSON: {e}")))?;
        let bodies = doc["bodies"]
            .as_array()
            .ok_or_else(|| Error::invalid("solidcraft", "missing bodies array"))?;
        let mut out = BTreeMap::new();
        for body in bodies {
            let name = body["name"]
                .as_str()
                .ok_or_else(|| Error::invalid("solidcraft", "body missing name"))?
                .to_owned();
            let size = body["size"].clone();
            let payload = serde_json::to_vec(&json!({ "size": size }))
                .map_err(|e| Error::invalid("solidcraft", e.to_string()))?;
            out.insert(name, payload);
        }
        Ok(out)
    }
}

/// Stand-in geometry worker that reads `{"size": [x, y, z]}` emitted by `SolidCraftStandIn`.
struct StandInGeometry;

impl GeometryWorker for StandInGeometry {
    fn name(&self) -> &str {
        "stand-in-geometry"
    }

    fn version(&self) -> &str {
        "1"
    }

    fn inspect(&self, input: &GeometryInput<'_>) -> Result<GeometryReport, Error> {
        let doc: Value = serde_json::from_slice(input.bytes)
            .map_err(|e| Error::invalid("geometry", format!("not stand-in JSON: {e}")))?;
        let arr = doc["size"]
            .as_array()
            .ok_or_else(|| Error::invalid("geometry", "missing size"))?;
        let x = arr[0].as_f64().unwrap();
        let y = arr[1].as_f64().unwrap();
        let z = arr[2].as_f64().unwrap();
        Ok(GeometryReport {
            valid: true,
            method: "stand-in".into(),
            source_unit: LengthUnit::Millimetre,
            measurements: Some(Measurements {
                bbox_min_mm: [0.0, 0.0, 0.0],
                bbox_max_mm: [x, y, z],
                volume_mm3: x * y * z,
                area_mm2: 2.0 * (x * y + y * z + x * z),
            }),
            features: Vec::new(),
            thin_sections: Vec::new(),
            corners: Vec::new(),
            findings: Vec::new(),
        })
    }

    fn render(&self, _input: &GeometryInput<'_>) -> Result<Vec<u8>, Error> {
        Ok(b"<svg/>".to_vec())
    }
}

fn setup_hub() -> (tempfile::TempDir, Hub, Arc<AtomicUsize>) {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let shop = TenantId::parse("shop").unwrap();
    let hub = Hub::with_clock(
        root.path(),
        Box::new(ControlledClock(Arc::new(AtomicU64::new(START)))),
    )
    .with_shop(shop.clone())
    .with_geometry(Box::new(StandInGeometry))
    .with_design_worker(Box::new(SolidCraftStandIn {
        calls: Arc::clone(&calls),
    }));

    let shop_staff = Context {
        tenant: shop,
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    };
    let profile: MachineProfile = serde_json::from_value(json!({
        "name": "haas-vf2",
        "travel_mm": [762.0, 406.0, 508.0],
        "tools": [
            { "diameter_mm": 6.0, "reach_mm": 25.0 }
        ],
        "materials": ["6061-T6"]
    }))
    .unwrap();
    ok(hub.execute(
        &shop_staff,
        Command::DeclareMachineProfile { content: profile },
    ));

    let price_book: PriceBook = serde_json::from_value(json!({
        "materials": {
            "6061-T6": {
                "density_kg_m3": 2700.0,
                "price_per_kg_cents": 1000,
                "removal_rate_mm3_min": 5000.0
            }
        },
        "machine_rate_cents_per_hour": { "haas-vf2": 6000 },
        "setup_cents": 2500,
        "per_hole_minutes": 0.25,
        "stock_allowance_mm_per_side": 1.0,
        "gst_basis_points": 1500,
        "validity_days": 14
    }))
    .unwrap();
    ok(hub.execute(
        &shop_staff,
        Command::DeclarePriceBook {
            content: price_book,
        },
    ));

    (root, hub, calls)
}

fn solidcraft_doc(body_name: &str, size: [f64; 3]) -> Value {
    json!({
        "format": "solidcraft/1",
        "units": "mm",
        "bodies": [
            {
                "name": body_name,
                "size": size,
                "features": [
                    { "kind": "sketch", "id": "sk1" },
                    { "kind": "extrude", "id": "ext1", "depth_mm": size[2] }
                ]
            }
        ]
    })
}

fn design(hub: &Hub, who: &str, command: DesignCommand) -> ToolResult {
    product(hub, who, ProductCommand::Design(command))
}

fn design_proposal(
    base: &Digest,
    width: f64,
    predictions: BTreeMap<String, Prediction>,
) -> DesignCommand {
    let bytes = serde_json::to_vec(&solidcraft_doc("plate_body", [width, 60.0, 10.0])).unwrap();
    DesignCommand::Propose(Box::new(ProposalInput {
        part: PartId::parse("plate").unwrap(),
        source: ProposalSource {
            files: BTreeMap::from([("design.json".into(), FileBytes(bytes))]),
            entry: "design.json".into(),
        },
        base: base.clone(),
        rationale: "Review a wider mounting plate".into(),
        parameters: ParameterEdit::default(),
        predictions,
        request_id: None,
    }))
}

fn propose_bodies(hub: &Hub, base: &Digest, bodies: Value) -> ToolResult {
    design(
        hub,
        "agent",
        DesignCommand::Propose(Box::new(ProposalInput {
            part: PartId::parse("plate").unwrap(),
            source: ProposalSource {
                files: BTreeMap::from([(
                    "design.json".into(),
                    FileBytes(
                        serde_json::to_vec(&json!({"format": "solidcraft/1", "bodies": bodies}))
                            .unwrap(),
                    ),
                )]),
                entry: "design.json".into(),
            },
            base: base.clone(),
            rationale: "Review updated bodies".into(),
            parameters: ParameterEdit::default(),
            predictions: BTreeMap::new(),
            request_id: None,
        })),
    )
}

fn submit_plate_and_pin(hub: &Hub) -> ToolResult {
    let source = json!({"format":"solidcraft/1", "bodies":[
        {"name":"plate_body","size":[100.0,60.0,10.0]},
        {"name":"pin_body","size":[30.0,20.0,10.0]}
    ]});
    ok(design(
        hub,
        "mario",
        DesignCommand::Submit(Box::new(SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([(
                    "design.json".into(),
                    FileBytes(serde_json::to_vec(&source).unwrap()),
                )]),
                entry: "design.json".into(),
            },
            parameters: ParameterEdit::default(),
            outputs: BTreeMap::from([
                ("plate_body".into(), PartId::parse("plate").unwrap()),
                ("pin_body".into(), PartId::parse("pin").unwrap()),
            ]),
            base_revisions: BTreeMap::from([
                ("plate_body".into(), None),
                ("pin_body".into(), None),
            ]),
            materials: BTreeMap::from([
                ("plate_body".into(), Some("6061-T6".to_owned())),
                ("pin_body".into(), Some("titanium-unsupported".to_owned())),
            ]),
            quantities: BTreeMap::new(),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        })),
    ))
}

fn body_revision(submission: &ToolResult, body: &str) -> Digest {
    Digest::parse(
        submission.metadata["outputs"][body]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn proposal_cannot_replace_the_target_with_its_only_surviving_sibling() {
    let (_root, hub, _) = setup_hub();
    let base = body_revision(&submit_plate_and_pin(&hub), "plate_body");
    let before = seq(&hub);
    let result = propose_bodies(
        &hub,
        &base,
        json!([{"name":"pin_body","size":[30.0,20.0,10.0]}]),
    );
    refused(&result, "belongs to a sibling");
    assert_eq!(seq(&hub), before);
}

fn declare_approver(hub: &Hub) {
    ok(product(hub, "mario", ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
        content: serde_json::from_value(json!({
            "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"], "fx": {}
        })).unwrap(),
    })));
}

#[test]
fn context_gives_the_parameters_each_revision_was_built_with_also_through_a_proposal() {
    let (_root, hub, _) = setup_hub();
    declare_approver(&hub);
    let part = PartId::parse("plate").unwrap();
    let output = "plate_body";
    let source = solidcraft_doc(output, [100.0, 60.0, 10.0]);
    let overrides = json!({"wall": {"value": "20", "unit": "mm"}});
    let submission = ok(design(
        &hub,
        "mario",
        DesignCommand::Submit(Box::new(SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([(
                    "design.json".into(),
                    FileBytes(serde_json::to_vec(&source).unwrap()),
                )]),
                entry: "design.json".into(),
            },
            parameters: serde_json::from_value(overrides.clone()).unwrap(),
            outputs: BTreeMap::from([(output.into(), part.clone())]),
            base_revisions: BTreeMap::from([(output.into(), None)]),
            materials: BTreeMap::from([(output.into(), Some("6061-T6".to_owned()))]),
            quantities: BTreeMap::new(),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        })),
    ));
    let base = body_revision(&submission, output);
    let context = |revision| {
        ok(design(
            &hub,
            "mario",
            DesignCommand::Context {
                part: part.clone(),
                revision,
            },
        ))
        .metadata
    };
    let base_context = context(Some(base.clone()));
    assert_eq!(base_context["design_source"]["parameters"], overrides);
    // One that says nothing is built with the base's; this one says none.
    let DesignCommand::Propose(mut bare) = design_proposal(&base, 100.0, BTreeMap::new()) else {
        panic!("not a proposal");
    };
    let kept = digest(
        &ok(design(&hub, "agent", DesignCommand::Propose(bare.clone()))),
        "proposal",
    );
    assert_eq!(
        context(Some(kept))["design_source"]["parameters"],
        overrides
    );
    bare.parameters = ParameterEdit::none();
    let made = ok(design(&hub, "agent", DesignCommand::Propose(bare)));
    assert!(
        made.findings
            .iter()
            .any(|finding| finding.contains("wall = 20 mm, which this edit leaves out")),
        "{made:#?}"
    );
    let proposal = digest(&made, "proposal");
    ok(design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: proposal.clone(),
        },
    ));

    let adopted = context(None);
    assert_eq!(adopted["revision"], proposal.as_str());
    assert_eq!(
        adopted["design_source"]["tree"],
        base_context["design_source"]["tree"]
    );
    assert_eq!(adopted["design_source"]["parameters"], json!({}));
    assert_eq!(adopted["design_json"], source);

    let staff = actor("mario");
    let revision = hub.state(&staff.tenant).unwrap().revisions[&proposal].clone();
    ok(hub.execute(
        &staff,
        Command::CreateRevision {
            part: revision.part,
            parent: Some(proposal),
            artifacts: revision.artifacts,
            material: revision.material,
            quantity: Some(2),
            units: revision.units,
        },
    ));
    assert_eq!(context(None)["design_source"]["parameters"], json!({}));
    assert_eq!(
        context(Some(base))["design_source"]["parameters"],
        overrides
    );
}

#[test]
fn follow_up_proposal_uses_current_sibling_inputs_after_adopting_a_new_source_tree() {
    let (_root, hub, _) = setup_hub();
    declare_approver(&hub);
    let submission = submit_plate_and_pin(&hub);
    let base = body_revision(&submission, "plate_body");
    let sibling = body_revision(&submission, "pin_body");
    let bodies = |width| {
        json!([
            {"name":"plate_body","size":[width,60.0,10.0]},
            {"name":"pin_body","size":[30.0,20.0,10.0]}
        ])
    };
    let proposal = digest(&ok(propose_bodies(&hub, &base, bodies(120.0))), "proposal");
    ok(design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: proposal.clone(),
        },
    ));

    let staff = actor("mario");
    let state = hub.state(&staff.tenant).unwrap();
    assert_ne!(
        state.revisions[&base].artifacts["design_source"],
        state.revisions[&proposal].artifacts["design_source"]
    );
    let sibling_content = state.revisions[&sibling].clone();
    ok(hub.execute(
        &staff,
        Command::CreateRevision {
            part: sibling_content.part,
            parent: Some(sibling),
            artifacts: sibling_content.artifacts,
            material: sibling_content.material,
            quantity: Some(8),
            units: sibling_content.units,
        },
    ));
    let result = ok(propose_bodies(&hub, &proposal, bodies(125.0)));
    let pin = &result.metadata["outputs"]["pin_body"];
    assert_eq!(pin["material"], "titanium-unsupported");
    assert_eq!(pin["quantity"], 8);
    assert_eq!(pin["passed"], false);
    assert_eq!(pin["estimates"], json!({}));
    let wrong_body = propose_bodies(
        &hub,
        &proposal,
        json!([{"name":"pin_body","size":[30.0,20.0,10.0]}]),
    );
    refused(&wrong_body, "belongs to a sibling");
}

fn proposal_base(hub: &Hub) -> Digest {
    declare_approver(hub);
    let base = ok(submit_solidcraft(
        hub,
        "mario",
        "plate",
        "plate_body",
        [100.0, 60.0, 10.0],
        None,
    ));
    Digest::parse(
        base.metadata["outputs"]["plate_body"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn design_requests_pin_saved_revisions_and_close_with_proposal_decisions() {
    let (root, hub, _) = setup_hub();
    let base = proposal_base(&hub);
    let tenant = actor("agent").tenant;
    let part = PartId::parse("plate").unwrap();
    let target: DesignTarget = serde_json::from_str(
        r#"{"kind":"face","entity_id":"plate/face-2","point_mm":[-4.839384287183932,0,10],"normal":[0,0,1]}"#,
    ).unwrap();
    for invalid in [
        r#"{"kind":"face","point_mm":[1,2]}"#,
        r#"{"kind":"face","normal":[1e999,0,0]}"#,
        r#"{"kind":"vertex","entity_id":"2"}"#,
    ] {
        assert!(
            serde_json::from_str::<DesignTarget>(invalid).is_err(),
            "{invalid}"
        );
    }
    let file = |part: PartId, revision: Digest, goal: &str, target: Option<DesignTarget>| {
        design(
            &hub,
            "agent",
            DesignCommand::Request(Box::new(DesignRequestInput {
                part,
                revision,
                goal: goal.to_owned(),
                target,
            })),
        )
    };
    let context = || {
        ok(design(
            &hub,
            "agent",
            DesignCommand::Context {
                part: part.clone(),
                revision: Some(base.clone()),
            },
        ))
    };
    assert_eq!(context().metadata["design_requests"], json!([]));
    let before = seq(&hub);
    refused(&file(part.clone(), base.clone(), "  ", None), "it is empty");
    refused(
        &file(part.clone(), Digest::of(b"unknown"), "New goal", None),
        "not a saved revision",
    );
    ok(hub.execute(
        &actor("mario"),
        Command::CreatePart {
            part: PartId::parse("other").unwrap(),
            name: "Other".into(),
        },
    ));
    refused(
        &file(
            PartId::parse("other").unwrap(),
            base.clone(),
            "Wrong part",
            None,
        ),
        "not a saved revision",
    );
    assert_eq!(seq(&hub), before + 1);

    let first = digest(
        &ok(file(
            part.clone(),
            base.clone(),
            "Open a clearance here",
            Some(target.clone()),
        )),
        "request_id",
    );
    let second = digest(
        &ok(file(
            part.clone(),
            base.clone(),
            "Open a clearance here",
            Some(target.clone()),
        )),
        "request_id",
    );
    let third = digest(
        &ok(file(part.clone(), base.clone(), "Check fit", None)),
        "request_id",
    );
    assert_ne!(first, second);
    let open = &context().metadata["design_requests"];
    assert_eq!(open.as_array().unwrap().len(), 3);
    let record = open
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["id"] == first.as_str())
        .unwrap();
    assert_eq!(record["target"], json!(target));
    assert_eq!(record["tenant"], tenant.as_str());
    assert_eq!(record["revision"], base.as_str());
    assert_eq!(record["author"], "agent");
    assert_eq!(record["status"], "open");
    assert_eq!(
        context().metadata["outstanding_requests"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    let propose = |request_id: Digest, width| {
        let DesignCommand::Propose(mut input) = design_proposal(&base, width, BTreeMap::new())
        else {
            unreachable!();
        };
        input.request_id = Some(request_id);
        design(&hub, "agent", DesignCommand::Propose(input))
    };
    refused(&propose(Digest::of(b"unknown"), 120.0), "design request");
    let adopted = digest(&ok(propose(first.clone(), 120.0)), "proposal");
    let declined = digest(&ok(propose(second.clone(), 125.0)), "proposal");
    let close = |request_id: Digest, status, proposal| {
        design(
            &hub,
            "agent",
            DesignCommand::ResolveRequest {
                request_id,
                status,
                note: Some("Reviewed".into()),
                proposal,
            },
        )
    };
    refused(
        &close(
            first.clone(),
            DesignRequestDecision::Resolved,
            Some(adopted.clone()),
        ),
        "must be adopted",
    );
    ok(design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: adopted.clone(),
        },
    ));
    ok(design(
        &hub,
        "agent",
        DesignCommand::Decline {
            proposal: declined.clone(),
            reason: Some("Keep original".into()),
        },
    ));
    ok(close(third.clone(), DesignRequestDecision::Dismissed, None));
    refused(
        &close(third.clone(), DesignRequestDecision::Dismissed, None),
        "already closed",
    );
    assert_eq!(context().metadata["design_requests"], json!([]));
    let requests = ok(design(
        &hub,
        "agent",
        DesignCommand::Requests {
            part: Some(part.clone()),
            status: Some(DesignRequestStatus::Resolved),
        },
    ));
    assert_eq!(requests.metadata["requests"].as_array().unwrap().len(), 1);
    assert_eq!(
        requests.metadata["requests"][0]["resolved_by_proposal"],
        adopted.as_str()
    );

    let feed = ok(design(
        &hub,
        "agent",
        DesignCommand::Changes {
            part: Some(part),
            after_seq: before,
        },
    ));
    let changes = feed.metadata["changes"].as_array().unwrap();
    assert_eq!(
        changes
            .iter()
            .map(|change| change["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "design_request",
            "design_request",
            "design_request",
            "proposal",
            "proposal",
            "adoption",
            "design_request_resolved",
            "decline",
            "design_request_resolved",
            "design_request_resolved"
        ]
    );
    assert_eq!(changes[0]["event"]["request_id"], first.as_str());
    assert_eq!(changes[8]["event"]["proposal"], declined.as_str());
    let replay = Hub::open(root.path()).verify(&tenant).unwrap();
    assert_eq!(
        replay.design_requests,
        hub.state(&tenant).unwrap().design_requests
    );
    assert_eq!(
        replay.design_requests[&first].status,
        DesignRequestStatus::Resolved
    );
    assert_eq!(
        replay.design_requests[&second].status,
        DesignRequestStatus::Dismissed
    );
    assert_eq!(
        replay.design_requests[&second].resolution_note.as_deref(),
        Some("Keep original")
    );
    assert_eq!(
        replay.design_requests[&third].closed_by.as_ref(),
        Some(&actor("agent").actor)
    );
}

#[test]
fn proposal_lifecycle_verifies_predictions_estimates_and_same_millisecond_feed() {
    let (root, hub, calls) = setup_hub();
    let base = proposal_base(&hub);
    let staff = actor("agent");
    let part = PartId::parse("plate").unwrap();
    let before = seq(&hub);
    let false_prediction = serde_json::from_value(json!({
        "plate_body": {"volume_mm3": "1", "bbox_mm": ["1", "60", "10"]}
    }))
    .unwrap();
    let planted = design(
        &hub,
        "agent",
        design_proposal(&base, 120.0, false_prediction),
    );
    refused(&planted, "predictions disagree");
    assert!(planted
        .findings
        .iter()
        .any(|f| f.contains("predicted volume")));
    assert!(planted
        .findings
        .iter()
        .any(|f| f.contains("predicted X size")));
    assert_eq!(seq(&hub), before);
    assert_eq!(planted.artifacts, vec![]);

    let prediction = serde_json::from_value(json!({
        "plate_body": {"volume_mm3": "72000", "bbox_mm": ["120", "60", "10"]}
    }))
    .unwrap();
    let accepted = ok(design(
        &hub,
        "agent",
        design_proposal(&base, 120.0, prediction),
    ));
    let proposal = digest(&accepted, "proposal");
    assert_eq!(accepted.metadata["predictions_verified"], true);
    assert!(accepted.metadata["base_measurements"]["volume_mm3"].is_number());
    assert_eq!(accepted.metadata["base_dfm_findings"], json!([]));
    let price = |key: &str, field: &str| {
        accepted.metadata[key]["standard"]["price"]["total"][field]
            .as_i64()
            .unwrap()
    };
    for field in ["ex_gst_cents", "incl_gst_cents"] {
        let delta = accepted.metadata["quote_delta"]["standard"][field]
            .as_i64()
            .unwrap();
        assert_eq!(
            delta,
            price("estimates", field) - price("base_estimates", field)
        );
        assert!(delta > 0);
    }
    let state = hub.state(&staff.tenant).unwrap();
    assert_eq!(state.parts[&part].revisions, vec![base.clone()]);
    assert_eq!(state.revisions[&proposal].parent.as_ref(), Some(&base));
    let report = ok(design(
        &hub,
        "agent",
        DesignCommand::Context {
            part: part.clone(),
            revision: Some(proposal.clone()),
        },
    ));
    assert_eq!(report.metadata["is_current"], false);
    assert_eq!(
        report.metadata["proposal"]["verification"]["verification"]["predictions_verified"],
        true
    );

    let blocked = ok(design(
        &hub,
        "agent",
        design_proposal(&base, 900.0, BTreeMap::new()),
    ));
    let decline_id = digest(&blocked, "proposal");
    assert_eq!(blocked.metadata["passed"], false);
    assert!(!blocked.findings.is_empty());
    assert_eq!(blocked.metadata["base_dfm_findings"], json!([]));
    assert!(!blocked.metadata["outputs"]["plate_body"]["findings"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(blocked.metadata["quote_delta"], json!({}));

    ok(hub.execute(
        &staff,
        Command::Order(OrderCommand::RequestHandoff {
            content: HandoffContent {
                topic: "design_review".into(),
                summary: "Check the hole spacing".into(),
                part: None,
                revision: Some(base.clone()),
                quote: None,
                order: None,
                again: None,
            },
        }),
    ));
    let adopt = DesignCommand::Adopt {
        proposal: proposal.clone(),
    };
    let before_adopt = seq(&hub);
    refused(
        &design(&hub, "agent", adopt.clone()),
        "not a declared approver",
    );
    let named = actor("mario");
    refused(
        &hub.execute_via_gateway(
            &named,
            Command::Product(ProductCommand::Design(adopt.clone())),
        ),
        "gateway",
    );
    assert_eq!(seq(&hub), before_adopt);
    ok(design(&hub, "mario", adopt));
    let calls_before = calls.load(Ordering::SeqCst);
    refused(
        &design(
            &hub,
            "agent",
            design_proposal(&base, 140.0, BTreeMap::new()),
        ),
        "stale base revision",
    );
    assert_eq!(calls_before, calls.load(Ordering::SeqCst));
    let stale = design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: decline_id.clone(),
        },
    );
    refused(&stale, "stale base revision");
    assert_eq!(stale.metadata["current_revision"], proposal.as_str());
    let decline = DesignCommand::Decline {
        proposal: decline_id.clone(),
        reason: Some("Outside machine travel".into()),
    };
    ok(design(&hub, "agent", decline.clone()));
    refused(&design(&hub, "mario", decline), "already decided");

    ok(submit_solidcraft(
        &hub,
        "mario",
        "other",
        "other_body",
        [40.0, 20.0, 5.0],
        None,
    ));
    let feed = |after_seq| {
        ok(design(
            &hub,
            "agent",
            DesignCommand::Changes {
                part: Some(part.clone()),
                after_seq,
            },
        ))
    };
    let page = feed(before);
    let changes = page.metadata["changes"].as_array().unwrap();
    let kinds = changes
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        [
            "proposal",
            "proposal",
            "design_request",
            "adoption",
            "decline"
        ]
    );
    let positions = changes
        .iter()
        .map(|e| e["seq"].as_u64().unwrap())
        .collect::<Vec<_>>();
    assert!(positions.windows(2).all(|w| w[0] < w[1]));
    assert!(changes.iter().all(|e| e["at_ms"] == changes[0]["at_ms"]));
    assert_eq!(page.metadata["next_seq"], seq(&hub));
    assert_eq!(
        feed(positions[0]).metadata["changes"].as_array().unwrap(),
        &changes[1..]
    );
    assert_eq!(feed(seq(&hub)).metadata["changes"], json!([]));
    assert_eq!(feed(0).metadata["changes"][0]["kind"], "revision");

    let replay = Hub::open(root.path()).verify(&staff.tenant).unwrap();
    assert_eq!(replay, hub.state(&staff.tenant).unwrap());
    assert_eq!(replay.parts[&part].revisions, vec![base, proposal]);
    assert!(replay.design_proposals[&decline_id].decision.is_some());
}

#[test]
fn adoption_and_human_save_cannot_both_advance_same_base_across_hubs() {
    let (root, hub, _) = setup_hub();
    let base = proposal_base(&hub);
    let id = digest(
        &ok(design(
            &hub,
            "agent",
            design_proposal(&base, 120.0, BTreeMap::new()),
        )),
        "proposal",
    );
    let other_hub = Hub::open(root.path())
        .with_design_worker(Box::new(SolidCraftStandIn {
            calls: Arc::new(AtomicUsize::new(0)),
        }))
        .with_geometry(Box::new(StandInGeometry));
    let barrier = Barrier::new(2);
    let (adoption, human_save) = std::thread::scope(|scope| {
        let adopter = scope.spawn(|| {
            barrier.wait();
            design(
                &hub,
                "mario",
                DesignCommand::Adopt {
                    proposal: id.clone(),
                },
            )
        });
        barrier.wait();
        let save = submit_solidcraft(
            &other_hub,
            "mario",
            "plate",
            "plate_body",
            [125.0, 60.0, 10.0],
            Some(base.clone()),
        );
        (adopter.join().unwrap(), save)
    });
    assert_ne!(adoption.ok, human_save.ok, "{adoption:?} {human_save:?}");
    refused(
        if adoption.ok { &human_save } else { &adoption },
        "stale base revision",
    );
    let tenant = actor("mario").tenant;
    let state = hub.verify(&tenant).unwrap();
    let part = PartId::parse("plate").unwrap();
    assert_eq!(state.parts[&part].revisions.len(), 2);
    assert_eq!(
        state.parts[&part].revisions.last() == Some(&id),
        adoption.ok
    );
}

#[test]
fn verify_refuses_hash_chained_adoption_signed_by_an_agent_or_using_a_stale_base() {
    for signer in ["agent", "mario"] {
        let (root, hub, _) = setup_hub();
        let base = proposal_base(&hub);
        let id = digest(
            &ok(design(
                &hub,
                "agent",
                design_proposal(&base, 120.0, BTreeMap::new()),
            )),
            "proposal",
        );
        if signer == "mario" {
            ok(submit_solidcraft(
                &hub,
                signer,
                "plate",
                "plate_body",
                [125.0, 60.0, 10.0],
                Some(base),
            ));
        }
        let who = actor(signer);
        FsEventLog::new(root.path())
            .append(
                &who.tenant,
                &who.actor,
                START,
                EventKind::DesignAdopted { proposal: id },
            )
            .unwrap();
        let error = hub.verify(&who.tenant).unwrap_err().to_string();
        let expected = if signer == "mario" {
            "not the current part revision"
        } else {
            "not a declared approver"
        };
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn changes_pages_without_skipping_events_and_keeps_tenants_separate() {
    let (_root, hub, _) = setup_hub();
    let mut base = proposal_base(&hub);
    let start = seq(&hub);
    let who = actor("mario");
    let content = hub.state(&who.tenant).unwrap().revisions[&base].clone();
    for quantity in 1..=103 {
        base = digest(
            &ok(hub.execute(
                &who,
                Command::CreateRevision {
                    part: content.part.clone(),
                    parent: Some(base),
                    artifacts: content.artifacts.clone(),
                    material: content.material.clone(),
                    quantity: Some(quantity),
                    units: content.units.clone(),
                },
            )),
            "revision",
        );
    }
    let read = |after_seq| {
        ok(design(
            &hub,
            "agent",
            DesignCommand::Changes {
                part: Some(content.part.clone()),
                after_seq,
            },
        ))
    };
    let first = read(start);
    assert_eq!(first.metadata["has_more"], true);
    let page_one = first.metadata["changes"].as_array().unwrap();
    assert_eq!(page_one.len(), 100);
    let resume = first.metadata["next_seq"].as_u64().unwrap();
    assert_eq!(page_one.last().unwrap()["seq"], resume);
    let last = read(resume);
    let page_two = last.metadata["changes"].as_array().unwrap();
    assert_eq!(page_two.len(), 3);
    assert_eq!(page_two[0]["seq"], resume + 1);
    assert_eq!(last.metadata["has_more"], false);
    assert_eq!(last.metadata["next_seq"], seq(&hub));
    let cmd = Command::Product(ProductCommand::Design(DesignCommand::Changes {
        part: None,
        after_seq: 0,
    }));
    let other = Context {
        tenant: TenantId::parse("other").unwrap(),
        ..who.clone()
    };
    assert_eq!(
        ok(hub.execute(&other, cmd.clone())).metadata["changes"],
        json!([])
    );
    let customer = Context {
        role: Role::Customer,
        ..who.clone()
    };
    assert_eq!(
        ok(hub.execute(&customer, cmd.clone())).metadata["changes"],
        ok(hub.execute(&who, cmd)).metadata["changes"]
    );
}

fn submit_solidcraft(
    hub: &Hub,
    who: &str,
    part: &str,
    body_name: &str,
    size: [f64; 3],
    base: Option<Digest>,
) -> ToolResult {
    let doc = solidcraft_doc(body_name, size);
    let bytes = serde_json::to_vec(&doc).unwrap();
    product(
        hub,
        who,
        ProductCommand::Design(DesignCommand::Submit(Box::new(SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([("design.json".into(), FileBytes(bytes))]),
                entry: "design.json".into(),
            },
            parameters: ParameterEdit::default(),
            outputs: BTreeMap::from([(body_name.into(), PartId::parse(part).unwrap())]),
            base_revisions: BTreeMap::from([(body_name.into(), base)]),
            materials: BTreeMap::from([(body_name.into(), Some("6061-T6".to_owned()))]),
            quantities: BTreeMap::new(),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        }))),
    )
}

#[test]
fn design_context_returns_full_part_state_and_scopes_to_requested_revision() {
    let (_root, hub, _calls) = setup_hub();
    let staff = actor("mario");
    let part_id = PartId::parse("bracket").unwrap();
    ok(hub.execute(
        &staff,
        Command::CreatePart {
            part: part_id.clone(),
            name: "Mount bracket".into(),
        },
    ));

    // Submit SolidCraft design -> rev1.
    let sub1 = ok(submit_solidcraft(
        &hub,
        "mario",
        "bracket",
        "bracket_body",
        [80.0, 50.0, 12.0],
        None,
    ));
    let rev1 = Digest::parse(
        sub1.metadata["outputs"]["bracket_body"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    // Inspect, DFM check, quote, open question, FieldCraft simulated result,
    // unresolved handoff, and open product assumption on rev1.
    ok(hub.execute(
        &staff,
        Command::InspectGeometry {
            revision: rev1.clone(),
            role: "geometry".into(),
            cross_check: None,
        },
    ));
    ok(hub.execute(
        &staff,
        Command::CheckDfm {
            revision: rev1.clone(),
        },
    ));
    let quote_res = ok(hub.execute(
        &staff,
        Command::RequestQuote {
            revision: rev1.clone(),
            quantity: Some(1),
            service_tier: Some(ServiceTier::Standard),
        },
    ));
    let quote_id = digest(&quote_res, "quote");

    ok(hub.execute(
        &staff,
        Command::RaiseQuestion {
            content: QuestionContent {
                part: part_id.clone(),
                text: "Confirm anodise colour for bracket".into(),
                source: Source::Stated {
                    by: ActorId::parse("mario").unwrap(),
                    text: "design review".into(),
                },
            },
        },
    ));

    ok(hub.execute(
        &staff,
        Command::Order(OrderCommand::RequestHandoff {
            content: HandoffContent {
                topic: "design_review".into(),
                summary: "Please review bracket mounting pattern".into(),
                part: Some(part_id.clone()),
                revision: Some(rev1.clone()),
                quote: Some(quote_id.clone()),
                order: None,
                again: None,
            },
        }),
    ));

    // Product revision referencing rev1 + open assumption + simulated FieldCraft result.
    let prod = ProductId::parse("assembly-a").unwrap();
    ok(product(
        &hub,
        "mario",
        ProductCommand::Create {
            product: prod.clone(),
            name: "Assembly A".into(),
        },
    ));
    let prod_lines: Vec<Line> = serde_json::from_value(json!([
        {
            "designator": "B1",
            "item": { "part_revision": rev1.as_str() },
            "quantity": { "value": 1, "unit": "each" },
            "route": "make"
        }
    ]))
    .unwrap();
    let prod_rev_res = ok(product(
        &hub,
        "mario",
        ProductCommand::Revise {
            product: prod.clone(),
            parent: None,
            lines: prod_lines,
            change: None,
        },
    ));
    let prod_rev = digest(&prod_rev_res, "product_revision");
    ok(product(
        &hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::RecordAssumption {
            content: AssumptionContent {
                product: prod,
                question: "Is 6061-T6 stiffness sufficient under 200 N load?".into(),
                assumed: "Yes, pending physical test".into(),
            },
            revisions: vec![prod_rev.clone()],
        }),
    ));

    let fc_report_bytes = serde_json::to_vec(&json!({
        "evidence": "simulated",
        "engine": {
            "name": "FieldCraft",
            "version": "0.9.0",
            "sha256": "28abc112ab2ac3085c19a60e9dfe16f9a5a3f360f093787e06eda5a595e00b30"
        },
        "spec": {
            "revision": rev1.as_str(),
            "feature": "bracket_body",
            "size_mm": [80, 50, 12],
            "element": "tet10"
        },
        "meshes": [],
        "mesh_change": { "deflection_mm": 0.004 },
        "max_mesh_change": 0.01,
        "measurements": {
            "deflection_mm": 0.12,
            "max_displacement_mm": 0.14,
            "peak_von_mises_mpa": 42.5,
            "mesh_change_percent": 0.4,
            "first_frequency_hz": 204.156
        },
        "failed": null,
        "known_answers": {
            "passed": true,
            "cases": [{ "case": "wall_top_deflection_tet10", "passed": true }]
        }
    }))
    .unwrap();
    let fc_report = ok(hub.execute(
        &staff,
        Command::AddArtifact {
            name: Some("fieldcraft-report.json".into()),
            media_type: "application/json".into(),
            bytes: fc_report_bytes,
        },
    ));
    let fc_digest = fc_report.artifacts[0].clone();
    ok(product(
        &hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::RecordStructural {
            product_revision: prod_rev,
            report: fc_digest,
        }),
    ));

    // Read design.context for current revision.
    let ctx = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Context {
            part: part_id.clone(),
            revision: None,
        }),
    ));
    assert_eq!(ctx.metadata["part"], "bracket");
    assert_eq!(ctx.metadata["current_revision"], rev1.as_str());
    assert_eq!(ctx.metadata["revision"], rev1.as_str());
    assert_eq!(ctx.metadata["is_current"], true);
    assert_eq!(ctx.metadata["design_json"]["format"], "solidcraft/1");
    assert_eq!(ctx.metadata["design_source"]["is_solidcraft_json"], true);
    assert_eq!(ctx.metadata["body_names"], json!(["bracket_body"]));
    assert_eq!(ctx.metadata["output_name"], "bracket_body");
    assert_eq!(ctx.metadata["measurements"]["recorded"], true);
    assert_eq!(ctx.metadata["measurements"]["valid"], true);
    assert_eq!(ctx.metadata["dfm"]["recorded"], true);
    assert_eq!(ctx.metadata["dfm"]["passed"], true);
    assert_eq!(ctx.metadata["dfm_findings"], json!([]));
    assert_eq!(ctx.metadata["open_questions"].as_array().unwrap().len(), 1);
    assert_eq!(ctx.metadata["current_quote"]["quote"], quote_id.as_str());
    // The question was raised after the quote, so the price never saw it.
    assert_eq!(ctx.metadata["current_quote"]["status"], "void");

    let fc = ctx.metadata["fieldcraft_results"].as_array().unwrap();
    assert_eq!(fc.len(), 1);
    assert_eq!(fc[0]["simulated"], true);
    assert_eq!(fc[0]["advisory"], true);
    assert_eq!(fc[0]["engine"]["name"], "FieldCraft");

    let requests = ctx.metadata["outstanding_requests"].as_array().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().any(|r| r["kind"] == "handoff"));
    assert!(requests.iter().any(|r| r["kind"] == "assumption"));

    // Submit rev2 and verify requesting rev1 explicitly sets is_current=false.
    let sub2 = ok(submit_solidcraft(
        &hub,
        "mario",
        "bracket",
        "bracket_body",
        [90.0, 50.0, 12.0],
        Some(rev1.clone()),
    ));
    let rev2 = Digest::parse(
        sub2.metadata["outputs"]["bracket_body"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let old_ctx = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Context {
            part: part_id,
            revision: Some(rev1.clone()),
        }),
    ));
    assert_eq!(old_ctx.metadata["current_revision"], rev2.as_str());
    assert_eq!(old_ctx.metadata["revision"], rev1.as_str());
    assert_eq!(old_ctx.metadata["is_current"], false);
}

#[test]
fn design_preflight_validates_base_runs_dfm_and_pricing_without_writing_events() {
    let (_root, hub, calls) = setup_hub();
    let staff = actor("mario");
    let part_id = PartId::parse("plate").unwrap();
    ok(hub.execute(
        &staff,
        Command::CreatePart {
            part: part_id.clone(),
            name: "Base plate".into(),
        },
    ));
    let sub1 = ok(submit_solidcraft(
        &hub,
        "mario",
        "plate",
        "plate_body",
        [100.0, 60.0, 10.0],
        None,
    ));
    let rev1 = Digest::parse(
        sub1.metadata["outputs"]["plate_body"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let seq_before = seq(&hub);
    let calls_before = calls.load(Ordering::SeqCst);

    // 1. Passing dry-run preflight against current base writes ZERO events.
    let edited_pass =
        serde_json::to_vec(&solidcraft_doc("plate_body", [120.0, 60.0, 10.0])).unwrap();
    let pass_res = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Preflight(Box::new(PreflightInput {
            files: BTreeMap::from([("design.json".into(), FileBytes(edited_pass))]),
            entry: "design.json".into(),
            base: rev1.clone(),
            parameters: ParameterEdit::default(),
            output: None,
            material: None,
            quantity: Some(2),
            predictions: BTreeMap::new(),
        }))),
    ));
    assert_eq!(pass_res.metadata["committed"], false);
    assert_eq!(pass_res.metadata["passed"], true);
    assert_eq!(pass_res.metadata["part"], "plate");
    assert_eq!(pass_res.metadata["base_revision"], rev1.as_str());
    assert_eq!(pass_res.metadata["quantity"], 2);
    assert!(
        pass_res.metadata["estimates"]["standard"]["price"]["total"]["ex_gst_cents"]
            .as_i64()
            .unwrap()
            > 0
    );
    assert!(
        pass_res.metadata["estimates"]["standard"]["price"]["total"]["incl_gst_cents"]
            .as_i64()
            .unwrap()
            > pass_res.metadata["estimates"]["standard"]["price"]["total"]["ex_gst_cents"]
                .as_i64()
                .unwrap()
    );
    assert_eq!(
        seq(&hub),
        seq_before,
        "design.preflight must not write events"
    );
    assert_eq!(calls.load(Ordering::SeqCst), calls_before + 1);

    // 2. Blocking DFM edit (exceeds Haas VF-2 762mm X travel) reports passed=false and writes ZERO events.
    let edited_oversized =
        serde_json::to_vec(&solidcraft_doc("plate_body", [900.0, 60.0, 10.0])).unwrap();
    let blocked_res = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Preflight(Box::new(PreflightInput {
            files: BTreeMap::from([("design.json".into(), FileBytes(edited_oversized))]),
            entry: "design.json".into(),
            base: rev1.clone(),
            parameters: ParameterEdit::default(),
            output: None,
            material: None,
            quantity: None,
            predictions: BTreeMap::new(),
        }))),
    ));
    assert_eq!(blocked_res.metadata["committed"], false);
    assert_eq!(blocked_res.metadata["passed"], false);
    assert!(blocked_res
        .next_actions
        .iter()
        .any(|n| n.contains("SolidCraft")));
    assert_eq!(seq(&hub), seq_before);

    // 3. Advance the part to rev2, then preflight against stale rev1 -> refused BEFORE worker runs.
    let sub2 = ok(submit_solidcraft(
        &hub,
        "mario",
        "plate",
        "plate_body",
        [110.0, 60.0, 10.0],
        Some(rev1.clone()),
    ));
    let rev2 = Digest::parse(
        sub2.metadata["outputs"]["plate_body"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let seq_after_rev2 = seq(&hub);
    let calls_before_stale = calls.load(Ordering::SeqCst);

    let stale_bytes =
        serde_json::to_vec(&solidcraft_doc("plate_body", [130.0, 60.0, 10.0])).unwrap();
    let stale_res = product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Preflight(Box::new(PreflightInput {
            files: BTreeMap::from([("design.json".into(), FileBytes(stale_bytes))]),
            entry: "design.json".into(),
            base: rev1.clone(),
            parameters: ParameterEdit::default(),
            output: None,
            material: None,
            quantity: None,
            predictions: BTreeMap::new(),
        }))),
    );
    refused(&stale_res, "stale base revision");
    assert_eq!(stale_res.metadata["committed"], false);
    assert_eq!(stale_res.metadata["stale"], true);
    assert_eq!(stale_res.metadata["base_revision"], rev1.as_str());
    assert_eq!(stale_res.metadata["current_revision"], rev2.as_str());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        calls_before_stale,
        "stale base must be refused before invoking the design worker"
    );
    assert_eq!(seq(&hub), seq_after_rev2);

    // 4. Customers can read their design, but need a sandboxed worker to run it.
    let customer = Context {
        tenant: staff.tenant.clone(),
        actor: ActorId::parse("buyer").unwrap(),
        role: Role::Customer,
        run: None,
    };
    let cust_ctx = hub.execute(
        &customer,
        Command::Product(ProductCommand::Design(DesignCommand::Context {
            part: part_id,
            revision: None,
        })),
    );
    assert_eq!(ok(cust_ctx).metadata["current_revision"], rev2.as_str());
    let cust_pf = hub.execute(
        &customer,
        Command::Product(ProductCommand::Design(DesignCommand::Preflight(Box::new(
            PreflightInput {
                files: BTreeMap::from([(
                    "design.json".into(),
                    FileBytes(
                        serde_json::to_vec(&solidcraft_doc("plate_body", [100.0, 60.0, 10.0]))
                            .unwrap(),
                    ),
                )]),
                entry: "design.json".into(),
                base: rev2,
                parameters: ParameterEdit::default(),
                output: None,
                material: None,
                quantity: None,
                predictions: BTreeMap::new(),
            },
        )))),
    );
    refused(&cust_pf, "requires a configured sandboxed design worker");
    assert_eq!(calls.load(Ordering::SeqCst), calls_before_stale);
}

#[test]
fn design_preflight_multi_body_uses_saved_output_mapping_sibling_materials_and_scoped_summary() {
    let (_root, hub, _calls) = setup_hub();
    let staff = actor("mario");
    let primary_part = PartId::parse("plate").unwrap();
    let sibling_part = PartId::parse("pin").unwrap();
    ok(hub.execute(
        &staff,
        Command::CreatePart {
            part: primary_part.clone(),
            name: "Plate".into(),
        },
    ));
    ok(hub.execute(
        &staff,
        Command::CreatePart {
            part: sibling_part.clone(),
            name: "Pin".into(),
        },
    ));

    // Deliberately name the sibling output "plate" (colliding with primary_part's PartId)
    // while mapping output "main_body" -> primary_part ("plate").
    let doc = serde_json::json!({
        "format": "solidcraft/1",
        "units": "mm",
        "bodies": [
            {"name": "main_body", "size": [100.0, 60.0, 10.0]},
            {"name": "plate", "size": [30.0, 20.0, 10.0]},
        ]
    });
    let doc_bytes = serde_json::to_vec(&doc).unwrap();
    let sub = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Submit(Box::new(SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([("design.json".into(), FileBytes(doc_bytes.clone()))]),
                entry: "design.json".into(),
            },
            parameters: ParameterEdit::default(),
            outputs: BTreeMap::from([
                ("main_body".into(), primary_part.clone()),
                ("plate".into(), sibling_part.clone()),
            ]),
            base_revisions: BTreeMap::from([("main_body".into(), None), ("plate".into(), None)]),
            materials: BTreeMap::from([
                ("main_body".into(), Some("6061-T6".to_owned())),
                ("plate".into(), Some("titanium-unsupported".to_owned())),
            ]),
            quantities: BTreeMap::new(),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        }))),
    ));
    let primary_rev = Digest::parse(
        sub.metadata["outputs"]["main_body"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    // 1. Primary output must resolve to "main_body" (from saved mapping), NOT sibling "plate".
    //    Sibling "plate" must be checked in its recorded material "titanium-unsupported" and fail DFM.
    let pf_mixed = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Preflight(Box::new(PreflightInput {
            files: BTreeMap::from([("design.json".into(), FileBytes(doc_bytes.clone()))]),
            entry: "design.json".into(),
            base: primary_rev.clone(),
            parameters: ParameterEdit::default(),
            output: None,
            material: None,
            quantity: None,
            predictions: BTreeMap::new(),
        }))),
    ));
    assert_eq!(pf_mixed.metadata["primary_output"], "main_body");
    assert_eq!(
        pf_mixed.metadata["outputs"]["main_body"]["material"],
        "6061-T6"
    );
    assert_eq!(
        pf_mixed.metadata["outputs"]["plate"]["material"],
        "titanium-unsupported"
    );
    assert_eq!(pf_mixed.metadata["outputs"]["main_body"]["passed"], true);
    assert_eq!(pf_mixed.metadata["outputs"]["plate"]["passed"], false);
    assert_eq!(
        pf_mixed.metadata["passed"], false,
        "mixed-material sibling failure must fail overall preflight"
    );

    // 2. When both bodies use supported material, multi-body summary must explicitly scope price
    //    to the primary output instead of implying the single-body estimate covers all outputs.
    let sub_ok = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Submit(Box::new(SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([("design.json".into(), FileBytes(doc_bytes.clone()))]),
                entry: "design.json".into(),
            },
            parameters: ParameterEdit::default(),
            outputs: BTreeMap::from([
                ("main_body".into(), primary_part),
                ("plate".into(), sibling_part),
            ]),
            base_revisions: BTreeMap::from([
                ("main_body".into(), Some(primary_rev)),
                (
                    "plate".into(),
                    Some(
                        Digest::parse(
                            sub.metadata["outputs"]["plate"]["revision"]
                                .as_str()
                                .unwrap(),
                        )
                        .unwrap(),
                    ),
                ),
            ]),
            materials: BTreeMap::from([
                ("main_body".into(), Some("6061-T6".to_owned())),
                ("plate".into(), Some("6061-T6".to_owned())),
            ]),
            quantities: BTreeMap::new(),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        }))),
    ));
    let primary_rev2 = Digest::parse(
        sub_ok.metadata["outputs"]["main_body"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let pf_ok = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Preflight(Box::new(PreflightInput {
            files: BTreeMap::from([("design.json".into(), FileBytes(doc_bytes))]),
            entry: "design.json".into(),
            base: primary_rev2,
            parameters: ParameterEdit::default(),
            output: None,
            material: None,
            quantity: None,
            predictions: BTreeMap::new(),
        }))),
    ));
    assert_eq!(pf_ok.metadata["passed"], true);
    assert_eq!(pf_ok.metadata["primary_output"], "main_body");
    assert!(
        pf_ok.summary.contains("primary output 'main_body'"),
        "multi-body summary must scope estimate to primary output, got: {}",
        pf_ok.summary
    );
}

#[test]
fn part_feed_reports_assumptions_linked_to_an_ancestor_without_the_part() {
    inherited_request_feed(false, false);
}

#[test]
fn part_feed_does_not_backdate_an_inherited_request() {
    inherited_request_feed(true, false);
}

#[test]
fn unfiltered_feed_reports_inherited_requests_only_for_newly_affected_parts() {
    inherited_request_feed(true, true);
}

fn inherited_request_feed(link_first: bool, check_unfiltered: bool) {
    let (_root, hub, _) = setup_hub();
    let revision = proposal_base(&hub);
    let other = body_revision(
        &ok(submit_solidcraft(
            &hub,
            "mario",
            "other",
            "other_body",
            [40.0, 20.0, 5.0],
            None,
        )),
        "other_body",
    );
    let assembly = ProductId::parse("assembly").unwrap();
    ok(product(
        &hub,
        "mario",
        ProductCommand::Create {
            product: assembly.clone(),
            name: "Assembly".into(),
        },
    ));
    let revise = |parent, part_revision| {
        digest(
            &ok(product(
                &hub,
                "mario",
                ProductCommand::Revise {
                    product: assembly.clone(),
                    parent,
                    change: None,
                    lines: serde_json::from_value(json!([{
                        "designator": "P1", "item": {"part_revision": part_revision},
                        "quantity": {"value": 1, "unit": "each"}, "route": "make"
                    }]))
                    .unwrap(),
                },
            )),
            "product_revision",
        )
    };
    let ancestor = revise(None, other);
    let add_plate = || revise(Some(ancestor.clone()), revision.clone());
    if !link_first {
        add_plate();
    }
    let assumption = digest(
        &ok(product(
            &hub,
            "mario",
            ProductCommand::Verify(VerificationCommand::RecordAssumption {
                content: AssumptionContent {
                    product: assembly.clone(),
                    question: "Does the assembly fit?".into(),
                    assumed: "Yes".into(),
                },
                revisions: vec![],
            }),
        )),
        "assumption",
    );
    let part = PartId::parse("plate").unwrap();
    let read = |after_seq| {
        ok(design(
            &hub,
            "agent",
            DesignCommand::Changes {
                part: Some(part.clone()),
                after_seq,
            },
        ))
    };
    let context = || {
        ok(design(
            &hub,
            "agent",
            DesignCommand::Context {
                part: part.clone(),
                revision: Some(revision.clone()),
            },
        ))
    };
    let before = seq(&hub);
    assert_eq!(context().metadata["outstanding_requests"], json!([]));
    ok(product(
        &hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::RestOn {
            assumption: assumption.clone(),
            revision: ancestor.clone(),
        }),
    ));
    let poll = if link_first {
        let poll = read(before);
        assert_eq!(poll.metadata["changes"], json!([]));
        assert_eq!(poll.metadata["next_seq"], seq(&hub));
        assert_eq!(context().metadata["outstanding_requests"], json!([]));
        Some((poll, add_plate()))
    } else {
        None
    };
    assert_eq!(
        context().metadata["outstanding_requests"][0]["assumption"],
        assumption.as_str()
    );
    let page = read(poll.as_ref().map_or(before, |(poll, _)| {
        poll.metadata["next_seq"].as_u64().unwrap()
    }));
    let fresh = read(before);
    assert_eq!(fresh.metadata["changes"], page.metadata["changes"]);
    assert_eq!(fresh.metadata["next_seq"], page.metadata["next_seq"]);
    let changes = page.metadata["changes"].as_array().unwrap();
    assert_eq!(
        changes.len(),
        1,
        "expected the inherited request, got {changes:?}"
    );
    assert_eq!(changes[0]["seq"], seq(&hub));
    assert_eq!(changes[0]["kind"], "design_request");
    if link_first {
        assert_eq!(changes[0]["event"]["record"]["kind"], "revision_created");
    } else {
        assert_eq!(
            changes[0]["event"]["record"]["record"]["revision"],
            ancestor.as_str()
        );
    }
    assert_eq!(
        read(page.metadata["next_seq"].as_u64().unwrap()).metadata["changes"],
        json!([])
    );
    if check_unfiltered {
        let (poll, plate_product_revision) = poll.unwrap();
        let read_all = |after_seq| {
            ok(design(
                &hub,
                "agent",
                DesignCommand::Changes {
                    part: None,
                    after_seq,
                },
            ))
        };
        assert_eq!(
            read_all(poll.metadata["next_seq"].as_u64().unwrap()).metadata["changes"],
            page.metadata["changes"]
        );
        let after_add = seq(&hub);
        revise(Some(plate_product_revision), revision);
        assert_eq!(read(after_add).metadata["changes"], json!([]));
        assert_eq!(read_all(after_add).metadata["changes"], json!([]));
    }
}

#[test]
fn design_context_includes_nested_and_inherited_product_assumptions() {
    let (_root, hub, _calls) = setup_hub();
    let staff = actor("mario");
    let part_id = PartId::parse("bolt_block").unwrap();
    ok(hub.execute(
        &staff,
        Command::CreatePart {
            part: part_id.clone(),
            name: "Bolt block".into(),
        },
    ));
    let sub = ok(submit_solidcraft(
        &hub,
        "mario",
        "bolt_block",
        "block",
        [60.0, 40.0, 10.0],
        None,
    ));
    let rev = Digest::parse(
        sub.metadata["outputs"]["block"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    // Child sub-assembly referencing the part revision.
    let child_prod = ProductId::parse("sub_asm").unwrap();
    ok(product(
        &hub,
        "mario",
        ProductCommand::Create {
            product: child_prod.clone(),
            name: "Sub assembly".into(),
        },
    ));
    let child_lines: Vec<Line> = serde_json::from_value(json!([
        {
            "designator": "B1",
            "item": { "part_revision": rev.as_str() },
            "quantity": { "value": 1, "unit": "each" },
            "route": "make"
        }
    ]))
    .unwrap();
    let child_pr1 = digest(
        &ok(product(
            &hub,
            "mario",
            ProductCommand::Revise {
                product: child_prod.clone(),
                parent: None,
                lines: child_lines.clone(),
                change: None,
            },
        )),
        "product_revision",
    );
    // Record an open assumption on child_pr1, then create child_pr2 inheriting from child_pr1.
    ok(product(
        &hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::RecordAssumption {
            content: AssumptionContent {
                product: child_prod.clone(),
                question: "Does sub-assembly need Loctite?".into(),
                assumed: "Yes".into(),
            },
            revisions: vec![child_pr1.clone()],
        }),
    ));
    let child_lines_v2: Vec<Line> = serde_json::from_value(json!([
        {
            "designator": "B1",
            "item": { "part_revision": rev.as_str() },
            "quantity": { "value": 2, "unit": "each" },
            "route": "make"
        }
    ]))
    .unwrap();
    let child_pr2 = digest(
        &ok(product(
            &hub,
            "mario",
            ProductCommand::Revise {
                product: child_prod,
                parent: Some(child_pr1),
                lines: child_lines_v2,
                change: None,
            },
        )),
        "product_revision",
    );

    // Parent assembly referencing child_pr2 (nested ProductRevision), with its own open assumption.
    let parent_prod = ProductId::parse("top_asm").unwrap();
    ok(product(
        &hub,
        "mario",
        ProductCommand::Create {
            product: parent_prod.clone(),
            name: "Top assembly".into(),
        },
    ));
    let parent_lines: Vec<Line> = serde_json::from_value(json!([
        {
            "designator": "S1",
            "item": { "product_revision": child_pr2.as_str() },
            "quantity": { "value": 1, "unit": "each" },
            "route": "make"
        }
    ]))
    .unwrap();
    let parent_pr = digest(
        &ok(product(
            &hub,
            "mario",
            ProductCommand::Revise {
                product: parent_prod.clone(),
                parent: None,
                lines: parent_lines,
                change: None,
            },
        )),
        "product_revision",
    );
    ok(product(
        &hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::RecordAssumption {
            content: AssumptionContent {
                product: parent_prod,
                question: "Is top assembly outdoor-rated?".into(),
                assumed: "Indoor only".into(),
            },
            revisions: vec![parent_pr],
        }),
    ));

    let ctx = ok(product(
        &hub,
        "mario",
        ProductCommand::Design(DesignCommand::Context {
            part: part_id,
            revision: Some(rev),
        }),
    ));
    let requests = ctx.metadata["outstanding_requests"].as_array().unwrap();
    let questions: Vec<&str> = requests
        .iter()
        .filter(|r| r["kind"] == "assumption")
        .filter_map(|r| r["question"].as_str())
        .collect();
    assert!(
        questions.contains(&"Does sub-assembly need Loctite?"),
        "inherited assumption must appear in design.context: {questions:?}"
    );
    assert!(
        questions.contains(&"Is top assembly outdoor-rated?"),
        "nested parent assembly assumption must appear in design.context: {questions:?}"
    );
}

/// A product with one confirmed requirement and one line for `plate`.
fn product_of(hub: &Hub, plate: &Digest, route: &str) -> Digest {
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: box_id(),
            name: "Box".into(),
        },
    ));
    require(
        hub,
        json!({ "product": "box", "statement": "At most 10 items.", "source": "Brief",
                "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 10 } }),
    );
    digest(
        &ok(product(
            hub,
            "agent",
            ProductCommand::Revise {
                product: box_id(),
                parent: None,
                change: None,
                lines: serde_json::from_value(json!([{
                    "designator": "P1", "item": { "part_revision": plate }, "route": route,
                    "quantity": { "value": 1, "unit": "each" }, "placements": [{ "at": [0, 0, 0] }]
                }]))
                .unwrap(),
            },
        )),
        "product_revision",
    )
}

/// The keys of one gate's missing conditions.
fn missing(hub: &Hub, revision: &Digest, level: Level) -> Vec<String> {
    ok(product(
        hub,
        "agent",
        ProductCommand::Gate(GateCommand::Check {
            revision: revision.clone(),
            level,
        }),
    ))
    .metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|condition| condition["key"].as_str().unwrap().to_owned())
        .collect()
}

/// Confirms that the plate is made of `spec`.
fn need_material(hub: &Hub, spec: &str) {
    let run = |command| ok(hub.execute(&actor("mario"), command));
    let added = run(Command::AddRequirement {
        content: serde_json::from_value(json!({
            "part": "plate", "requirement": { "kind": "material", "spec": spec },
            "source": { "from": "stated", "by": "mario", "text": "brief" }
        }))
        .unwrap(),
    });
    run(Command::ConfirmRequirement {
        requirement: digest(&added, "requirement"),
        feature: None,
    });
}

/// Takes the plate through the part checks to a quote for one.
fn quote_plate(hub: &Hub, plate: &Digest) {
    need_material(hub, "6061-T6");
    for command in [
        Command::InspectGeometry {
            revision: plate.clone(),
            role: "geometry".into(),
            cross_check: None,
        },
        Command::CheckDfm {
            revision: plate.clone(),
        },
        Command::CheckRequirements {
            revision: plate.clone(),
        },
        Command::RequestQuote {
            revision: plate.clone(),
            quantity: Some(1),
            service_tier: None,
        },
    ] {
        ok(hub.execute(&actor("mario"), command));
    }
}

#[test]
fn production_does_not_count_a_requirements_check_older_than_the_requirements() {
    let (_root, hub, _) = setup_hub();
    let plate = proposal_base(&hub);
    let staff = actor("mario");
    let run = |command| ok(hub.execute(&staff, command));
    let need = |spec: &str| need_material(&hub, spec);
    let recheck = || {
        run(Command::CheckRequirements {
            revision: plate.clone(),
        })
    };
    quote_plate(&hub, &plate);
    let revision = product_of(&hub, &plate, "make");
    let not_yet = "level:pilot:not_passed".to_owned();
    assert_eq!(
        missing(&hub, &revision, Level::Production),
        std::slice::from_ref(&not_yet)
    );

    // A question raised since: the check no longer counts until it is
    // answered. The answer voids the quote, which rested on what was known.
    let outdated = format!("part:{plate}:requirements.check:out_of_date");
    let raised = run(Command::RaiseQuestion {
        content: QuestionContent {
            part: PartId::parse("plate").unwrap(),
            text: "Is a food-safe finish needed?".into(),
            source: Source::Stated {
                by: ActorId::parse("mario").unwrap(),
                text: "review".into(),
            },
        },
    });
    assert!(missing(&hub, &revision, Level::Production).contains(&outdated));
    run(Command::AnswerQuestion {
        question: digest(&raised, "question"),
        answer: "No.".into(),
    });
    assert_eq!(
        missing(&hub, &revision, Level::Production),
        [not_yet.clone(), format!("part:{plate}:no_quote")],
        "the open questions are again what the check judged"
    );
    run(Command::RequestQuote {
        revision: plate.clone(),
        quantity: Some(1),
        service_tier: None,
    });
    assert_eq!(missing(&hub, &revision, Level::Production), [not_yet]);

    // A requirement confirmed since, which the part does not meet.
    need("7075-T6");
    assert!(missing(&hub, &revision, Level::Production).contains(&outdated));
    recheck();
    assert!(missing(&hub, &revision, Level::Production)
        .contains(&format!("part:{plate}:requirements.check:failed")));
    // What a check was judged against is worked out again when the log is read.
    let live = hub.state(&staff.tenant).unwrap();
    assert_eq!(hub.verify(&staff.tenant).unwrap(), live);
}

#[test]
fn a_proposal_nobody_adopted_is_no_line_no_offer_and_passes_no_gate() {
    let (root, hub, _) = setup_hub();
    let base = proposal_base(&hub);
    let propose = |width: f64| {
        digest(
            &ok(design(
                &hub,
                "agent",
                design_proposal(&base, width, BTreeMap::new()),
            )),
            "proposal",
        )
    };
    let declined = propose(120.0);
    ok(design(
        &hub,
        "mario",
        DesignCommand::Decline {
            proposal: declined.clone(),
            reason: Some("Too wide: it fouls the door.".into()),
        },
    ));
    let pending = propose(110.0);
    let first = product_of(&hub, &base, "buy_custom");
    let line_of = |plate: &Digest| {
        json!([{
            "designator": "P1", "item": { "part_revision": plate }, "route": "buy_custom",
            "quantity": { "value": 1, "unit": "each" }, "placements": [{ "at": [0, 0, 0] }]
        }])
    };
    let revise = |plate: &Digest| {
        product(
            &hub,
            "agent",
            ProductCommand::Revise {
                product: box_id(),
                parent: Some(first.clone()),
                change: None,
                lines: serde_json::from_value(line_of(plate)).unwrap(),
            },
        )
    };
    let offer_for = |plate: &Digest| {
        product(
            &hub,
            "agent",
            ProductCommand::Sourcing(SourcingCommand::RecordOffer {
                spec: serde_json::from_value(json!({
                    "item": { "part_revision": plate }, "supplier": "cnc-co", "url": "https://example.com/plate",
                    "price": { "minor_units": 5000, "currency": "NZD", "gst": "excluded" },
                    "pack": { "value": 1, "unit": "each" }
                }))
                .unwrap(),
                capture: b"<html>plate</html>".to_vec(),
                capture_media_type: "text/html".into(),
            }),
        )
    };
    let before = seq(&hub);
    for (plate, why) in [
        (&declined, "was declined"),
        (&pending, "waits for a named person"),
    ] {
        for refusal in [revise(plate), offer_for(plate)] {
            refused(&refusal, why);
            assert!(refusal.summary.contains(base.as_str()), "{refusal:#?}");
        }
    }
    assert_eq!(seq(&hub), before);

    // A line an earlier build recorded still reads; the gate names it, and
    // where-used finds it.
    let content = harness_core::product::ProductRevisionContent {
        product: box_id(),
        parent: Some(first.clone()),
        lines: serde_json::from_value(line_of(&declined)).unwrap(),
    };
    let old = content.id().unwrap();
    forge(
        root.path(),
        "agent",
        harness_core::product::ProductEvent::RevisionCreated {
            revision: old.clone(),
            content,
        },
    )
    .unwrap();
    let key = format!("part:{declined}:not_adopted");
    assert_eq!(
        missing(&hub, &old, Level::Concept),
        std::slice::from_ref(&key)
    );
    refused(
        &product(
            &hub,
            "mario",
            ProductCommand::Gate(GateCommand::Pass {
                revision: old,
                level: Level::Concept,
            }),
        ),
        &key,
    );
    let used = ok(product(
        &hub,
        "agent",
        ProductCommand::WhereUsed {
            target: harness_core::product::Target::Part(PartId::parse("plate").unwrap()),
        },
    ));
    assert_eq!(used.metadata["direct"].as_array().unwrap().len(), 2);

    // Adopted, the other is a revision of the part like any other.
    ok(design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: pending.clone(),
        },
    ));
    let latest = hub.state(&actor("mario").tenant).unwrap().products.products[&box_id()]
        .revisions
        .last()
        .cloned();
    let adopted = digest(
        &ok(product(
            &hub,
            "agent",
            ProductCommand::Revise {
                product: box_id(),
                parent: latest,
                change: None,
                lines: serde_json::from_value(line_of(&pending)).unwrap(),
            },
        )),
        "product_revision",
    );
    ok(offer_for(&pending));
    assert_eq!(missing(&hub, &adopted, Level::Concept), [""; 0]);
}

/// A worker whose plate is as wide as its parameter says, 100 mm by default.
/// Like SolidCraft, it refuses a parameter the design does not have.
struct Parametric;

impl DesignWorker for Parametric {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "parametric".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        let doc: Value = serde_json::from_slice(&input.files[input.entry]).unwrap();
        let mut size = doc["bodies"][0]["size"].clone();
        for (name, parameter) in input.parameters {
            if name != "width" || doc["fixed"] == true {
                return Err(Error::invalid(
                    "design worker",
                    format!("the design has no parameter {name}"),
                ));
            }
            size[0] = json!(parameter.value.as_f64());
        }
        Ok(BTreeMap::from([(
            "plate_body".to_owned(),
            serde_json::to_vec(&json!({ "body": "plate_body", "size": size })).unwrap(),
        )]))
    }
}

/// A 6061 plate saved 140 mm wide by a parameter, for 25 off, over a design
/// that is 100 mm wide without it.
fn parametric_plate() -> (tempfile::TempDir, Hub, Digest) {
    let (root, hub, _) = setup_hub();
    drop(hub);
    let hub = Hub::with_clock(root.path(), Box::new(FixedClock))
        .with_shop(TenantId::parse("shop").unwrap())
        .with_geometry(Box::new(StandInGeometry))
        .with_design_worker(Box::new(Parametric));
    declare_approver(&hub);
    let mut input = plate_edit(&solidcraft_doc("plate_body", [100.0, 60.0, 10.0]), None);
    input.parameters =
        serde_json::from_value(json!({ "width": { "value": 140, "unit": "mm" } })).unwrap();
    input
        .materials
        .insert("plate_body".into(), Some("6061-T6".into()));
    input.quantities.insert("plate_body".into(), Some(25));
    let saved = ok(submit_input(&hub, input));
    let base = body_revision(&saved, "plate_body");
    (root, hub, base)
}

/// An edit of the plate that says nothing beyond its source.
fn plate_edit(doc: &Value, base: Option<&Digest>) -> SubmitInput {
    SubmitInput {
        source: SourceInput::Script {
            files: BTreeMap::from([(
                "design.json".into(),
                FileBytes(serde_json::to_vec(doc).unwrap()),
            )]),
            entry: "design.json".into(),
        },
        parameters: ParameterEdit::default(),
        outputs: BTreeMap::from([("plate_body".into(), PartId::parse("plate").unwrap())]),
        base_revisions: BTreeMap::from([("plate_body".into(), base.cloned())]),
        materials: BTreeMap::new(),
        quantities: BTreeMap::new(),
        predictions: BTreeMap::new(),
        claimed: BTreeMap::new(),
    }
}

fn submit_input(hub: &Hub, input: SubmitInput) -> ToolResult {
    design(hub, "agent", DesignCommand::Submit(Box::new(input)))
}

#[test]
fn a_saved_edit_keeps_its_bases_parameters_material_and_quantity_and_says_so() {
    let (_root, hub, base) = parametric_plate();
    // 2 mm thicker, as the agent prompt says: edit the design JSON and submit.
    let thicker = solidcraft_doc("plate_body", [100.0, 60.0, 12.0]);
    let saved = ok(submit_input(&hub, plate_edit(&thicker, Some(&base))));
    let output = &saved.metadata["outputs"]["plate_body"];
    assert_eq!(output["measured"]["bbox_mm"], json!(["140", "60", "12"]));
    assert!(
        saved.summary.ends_with(
            "Inherited from the base: width = 140 mm, material 6061-T6 of plate_body, quantity 25 of plate_body."
        ),
        "{}",
        saved.summary
    );
    assert_eq!(
        saved.metadata["inherited"]["parameters"]["width"]["value"],
        "140"
    );
    let head = body_revision(&saved, "plate_body");
    let content = hub.state(&actor("mario").tenant).unwrap().revisions[&head].clone();
    assert_eq!(content.material.as_deref(), Some("6061-T6"));
    assert_eq!(content.quantity, Some(25));

    // What it does say wins: another width, no material, 5 off.
    let mut changed = plate_edit(&thicker, Some(&head));
    changed.parameters =
        serde_json::from_value(json!({ "width": { "value": 150, "unit": "mm" } })).unwrap();
    changed.materials.insert("plate_body".into(), None);
    changed.quantities.insert("plate_body".into(), Some(5));
    let saved = ok(submit_input(&hub, changed));
    assert!(!saved.summary.contains("Inherited"), "{}", saved.summary);
    let head = body_revision(&saved, "plate_body");
    let content = hub.state(&actor("mario").tenant).unwrap().revisions[&head].clone();
    assert_eq!((content.material, content.quantity), (None, Some(5)));
    assert_eq!(
        saved.metadata["outputs"]["plate_body"]["measured"]["bbox_mm"][0],
        "150"
    );

    // An empty list, as the Mac app sends once the editor has applied them,
    // is no parameter, and the reply says what it dropped.
    let mut none = plate_edit(&thicker, Some(&head));
    none.parameters = ParameterEdit::none();
    let saved = ok(submit_input(&hub, none));
    assert_eq!(
        saved.metadata["outputs"]["plate_body"]["measured"]["bbox_mm"][0],
        "100"
    );
    assert!(
        saved.findings[0].contains("width = 150 mm, which this edit leaves out"),
        "{saved:#?}"
    );
    assert_eq!(saved.metadata["predictions_hold"], true);
}

#[test]
fn a_design_that_lost_an_inherited_parameter_is_refused_saying_where_it_came_from() {
    let (_root, hub, base) = parametric_plate();
    let mut fixed = solidcraft_doc("plate_body", [100.0, 60.0, 12.0]);
    fixed["fixed"] = json!(true);
    let before = seq(&hub);
    let refusal = submit_input(&hub, plate_edit(&fixed, Some(&base)));
    refused(&refusal, "no parameter width");
    assert!(
        refusal
            .summary
            .contains("width = 140 mm, inherited from the base"),
        "{}",
        refusal.summary
    );
    assert_eq!(seq(&hub), before);
    let mut without = plate_edit(&fixed, Some(&base));
    without.parameters = serde_json::from_value(json!({ "width": null })).unwrap();
    ok(submit_input(&hub, without));
}

#[test]
fn a_proposal_and_a_preflight_are_built_with_the_bases_parameters_or_those_given() {
    let (_root, hub, base) = parametric_plate();
    let thicker = solidcraft_doc("plate_body", [100.0, 60.0, 12.0]);
    let files = BTreeMap::from([(
        "design.json".to_owned(),
        FileBytes(serde_json::to_vec(&thicker).unwrap()),
    )]);
    let propose = |parameters: ParameterEdit| {
        ok(design(
            &hub,
            "agent",
            DesignCommand::Propose(Box::new(ProposalInput {
                part: PartId::parse("plate").unwrap(),
                source: ProposalSource {
                    files: files.clone(),
                    entry: "design.json".into(),
                },
                base: base.clone(),
                rationale: "2 mm thicker".into(),
                parameters,
                predictions: BTreeMap::new(),
                request_id: None,
            })),
        ))
    };
    let width = |result: &ToolResult| {
        let size = &result.metadata["measurements"];
        size["bbox_max_mm"][0].as_f64().unwrap() - size["bbox_min_mm"][0].as_f64().unwrap()
    };
    let kept = propose(ParameterEdit::default());
    assert_eq!(width(&kept), 140.0);
    assert!(
        kept.summary
            .contains("Inherited from the base: width = 140 mm"),
        "{}",
        kept.summary
    );
    let wider = propose(
        serde_json::from_value(json!({ "width": { "value": 160, "unit": "mm" } })).unwrap(),
    );
    assert_eq!(width(&wider), 160.0);
    // The record keeps what it was built with, and the next edit starts there.
    let proposal = digest(&wider, "proposal");
    let state = hub.state(&actor("mario").tenant).unwrap();
    let recorded = &state.design_proposals[&proposal].content;
    assert_eq!(
        recorded.parameters.as_ref().unwrap()["width"]
            .value
            .to_string(),
        "160"
    );
    ok(design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: proposal.clone(),
        },
    ));
    let dry_run = ok(design(
        &hub,
        "agent",
        DesignCommand::Preflight(Box::new(PreflightInput {
            files: files.clone(),
            entry: "design.json".into(),
            base: proposal,
            parameters: ParameterEdit::default(),
            output: None,
            material: None,
            quantity: None,
            predictions: BTreeMap::new(),
        })),
    ));
    assert_eq!(width(&dry_run), 160.0);
    hub.verify(&actor("mario").tenant).unwrap();
}

/// `Parametric`, but every file ends in a space it did not have before, as
/// an unrepeatable script's or a changed worker's would.
struct Drifting;

impl DesignWorker for Drifting {
    fn id(&self) -> WorkerId {
        WorkerId {
            version: "2".into(),
            ..Parametric.id()
        }
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        let mut built = Parametric.rebuild(input)?;
        for bytes in built.values_mut() {
            bytes.push(b' ');
        }
        Ok(built)
    }
}

#[test]
fn an_adopted_proposal_is_rebuilt_like_a_submission_and_concept_judges_it() {
    let (root, hub, base) = parametric_plate();
    let thicker = solidcraft_doc("plate_body", [100.0, 60.0, 12.0]);
    let proposal = digest(
        &ok(design(
            &hub,
            "agent",
            DesignCommand::Propose(Box::new(ProposalInput {
                part: PartId::parse("plate").unwrap(),
                source: ProposalSource {
                    files: BTreeMap::from([(
                        "design.json".to_owned(),
                        FileBytes(serde_json::to_vec(&thicker).unwrap()),
                    )]),
                    entry: "design.json".into(),
                },
                base,
                rationale: "2 mm thicker".into(),
                parameters: ParameterEdit::default(),
                predictions: BTreeMap::new(),
                request_id: None,
            })),
        )),
        "proposal",
    );
    ok(design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: proposal.clone(),
        },
    ));
    // The same design in another material: made by the same proposal.
    let mut content = hub.state(&actor("mario").tenant).unwrap().revisions[&proposal].clone();
    content.artifacts.remove("design_verification");
    let harder = digest(
        &ok(hub.execute(
            &actor("mario"),
            Command::CreateRevision {
                part: content.part,
                parent: Some(proposal.clone()),
                artifacts: content.artifacts,
                material: Some("7075-T6".into()),
                quantity: content.quantity,
                units: BTreeMap::new(),
            },
        )),
        "revision",
    );
    let boxed = product_of(&hub, &harder, "make");
    let concept = |hub: &Hub| {
        ok(product(
            hub,
            "agent",
            ProductCommand::Gate(GateCommand::Check {
                revision: boxed.clone(),
                level: Level::Concept,
            }),
        ))
    };
    let before = concept(&hub);
    assert_eq!(before.metadata["passed"], true, "{before:#?}");
    assert_eq!(before.metadata["basis"]["proposals"], json!([proposal]));
    assert!(!before.metadata["met"].to_string().contains("imported"));
    ok(product(
        &hub,
        "mario",
        ProductCommand::Gate(GateCommand::Pass {
            revision: boxed.clone(),
            level: Level::Concept,
        }),
    ));

    // Rebuilt with the parameters it was built with, by any of its names.
    for named in [&proposal, &harder] {
        let rebuilt = ok(design(
            &hub,
            "agent",
            DesignCommand::Rebuild {
                submission: named.clone(),
            },
        ));
        assert_eq!(rebuilt.metadata["passed"], true, "{rebuilt:#?}");
        assert_eq!(rebuilt.metadata["proposal"], proposal.as_str());
        assert_eq!(rebuilt.metadata["same_worker_version"], true);
    }
    let hub = Hub::with_clock(root.path(), Box::new(FixedClock))
        .with_shop(TenantId::parse("shop").unwrap())
        .with_geometry(Box::new(StandInGeometry))
        .with_design_worker(Box::new(Drifting));
    let drifted = ok(design(
        &hub,
        "agent",
        DesignCommand::Rebuild {
            submission: proposal.clone(),
        },
    ));
    assert_eq!(drifted.metadata["passed"], false);
    assert_eq!(drifted.metadata["same_worker_version"], false);
    let after = concept(&hub);
    assert_eq!(
        after.metadata["missing"][0]["key"],
        format!("proposal:{proposal}:rebuild_differs")
    );
    // The level it held no longer stands.
    assert_eq!(
        missing(&hub, &boxed, Level::Prototype)[0],
        "level:concept:lapsed"
    );
    hub.verify(&actor("mario").tenant).unwrap();
    refused(
        &design(
            &hub,
            "agent",
            DesignCommand::Rebuild {
                submission: Digest::of(b"nothing"),
            },
        ),
        "was not found",
    );
}

#[test]
fn a_forged_pass_that_rests_on_a_quote_which_had_expired_fails_replay() {
    let (root, hub, _) = setup_hub();
    let plate = proposal_base(&hub);
    let staff = actor("mario");
    quote_plate(&hub, &plate);
    let revision = product_of(&hub, &plate, "make");
    let state = hub.state(&staff.tenant).unwrap();
    let (quote, content) = state.quotes.iter().next().unwrap();
    let checked = ok(product(
        &hub,
        "agent",
        ProductCommand::Gate(GateCommand::Check {
            revision: revision.clone(),
            level: Level::Concept,
        }),
    ));
    let mut basis: Basis = serde_json::from_value(checked.metadata["basis"].clone()).unwrap();
    basis.quotes = vec![quote.clone()];
    basis.as_of_ms = content.expires_at_ms;
    let error = TenantState::replay(&forged(
        root.path(),
        &honest(root.path()),
        "mario",
        content.expires_at_ms,
        vec![ProductEvent::Gate {
            record: GateEvent::Passed {
                product_revision: revision,
                level: Level::Concept,
                approver: staff.actor,
                basis: Box::new(basis),
            },
        }],
    ))
    .unwrap_err()
    .to_string();
    assert!(
        error.contains(&format!(
            "quote {quote} had expired when the gate was decided"
        )),
        "{error}"
    );
}

#[test]
fn declining_one_of_two_proposals_leaves_their_request_open_for_the_other() {
    let (_root, hub, _) = setup_hub();
    let base = proposal_base(&hub);
    let request = digest(
        &ok(design(
            &hub,
            "mario",
            DesignCommand::Request(Box::new(DesignRequestInput {
                part: PartId::parse("plate").unwrap(),
                revision: base.clone(),
                goal: "Make it wider".into(),
                target: None,
            })),
        )),
        "request_id",
    );
    let propose = |width: f64| {
        let DesignCommand::Propose(mut input) = design_proposal(&base, width, BTreeMap::new())
        else {
            panic!("not a proposal");
        };
        input.request_id = Some(request.clone());
        digest(
            &ok(design(&hub, "agent", DesignCommand::Propose(input))),
            "proposal",
        )
    };
    let status = || {
        let read = ok(design(
            &hub,
            "agent",
            DesignCommand::Requests {
                part: None,
                status: None,
            },
        ));
        read.metadata["requests"][0].clone()
    };
    let decline = |proposal: Digest| {
        ok(design(
            &hub,
            "mario",
            DesignCommand::Decline {
                proposal,
                reason: Some("The other is better".into()),
            },
        ))
    };
    let (one, two, three) = (propose(120.0), propose(130.0), propose(140.0));
    assert!(decline(one).findings[0].contains("stays open"));
    assert_eq!(status()["status"], "open");
    ok(design(
        &hub,
        "mario",
        DesignCommand::Adopt {
            proposal: two.clone(),
        },
    ));
    assert_eq!(status()["status"], "resolved");
    assert_eq!(status()["resolved_by_proposal"], two.as_str());
    // The last one, declined later, does not change what was resolved.
    decline(three);
    assert_eq!(status()["status"], "resolved");
}
