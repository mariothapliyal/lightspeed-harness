//! Tests for `design.context` and `design.preflight` hub commands (D4.1).

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use harness_core::design::{
    DesignCommand, DesignWorker, FileBytes, PreflightInput, RebuildInput, SourceInput, SubmitInput,
    WorkerId,
};
use harness_core::geometry::{GeometryInput, GeometryReport, GeometryWorker, Measurements};
use harness_core::order::{HandoffContent, OrderCommand};
use harness_core::product::{Line, ProductCommand};
use harness_core::requirement::{QuestionContent, Source};
use harness_core::shop::{MachineProfile, PriceBook, ServiceTier};
use harness_core::verification::{AssumptionContent, VerificationCommand};
use harness_core::{
    ActorId, Command, Context, Digest, Error, Hub, LengthUnit, PartId, ProductId, Role, TenantId,
    ToolResult,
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
            parameters: BTreeMap::new(),
            outputs: BTreeMap::from([(body_name.into(), PartId::parse(part).unwrap())]),
            base_revisions: BTreeMap::from([(body_name.into(), base)]),
            materials: BTreeMap::from([(body_name.into(), "6061-T6".into())]),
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
    assert_eq!(ctx.metadata["current_quote"]["status"], "valid");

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
            parameters: BTreeMap::new(),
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
            parameters: BTreeMap::new(),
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
            parameters: BTreeMap::new(),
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

    // 4. Customer role is refused from both design.context and design.preflight.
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
    refused(&cust_ctx, "staff");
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
                parameters: BTreeMap::new(),
                output: None,
                material: None,
                quantity: None,
                predictions: BTreeMap::new(),
            },
        )))),
    );
    refused(&cust_pf, "staff");
}
