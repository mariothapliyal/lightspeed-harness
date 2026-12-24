//! Regression tests for incremental shop-queue projection, dirty-tenant tracking,
//! crash recovery, multi-process visibility, and trial-tenant inclusion.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::geometry::{
    Feature, FeatureKind, GeometryInput, GeometryReport, GeometryWorker, Measurements,
};
use harness_core::hub::Clock;
use harness_core::order::{
    DeliveryDetails, DeliveryMethod, EvidenceLevel, OrderCommand, OrderStatus,
};
use harness_core::shop::{
    CuttingTool, ExpediteOption, LeadTimeSchedule, MachineProfile, MaterialPrice, PriceBook,
    ServiceTier,
};
use harness_core::units::LengthUnit;
use harness_core::{ActorId, Command, Context, Digest, Error, Hub, PartId, Role, TenantId};

const AL: &str = "6061-T6";
const START_MS: u64 = 1_766_188_800_000;
const FAKE_STEP: &[u8] = b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n";

struct FixedClock(Arc<AtomicU64>);

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

struct FakeGeometryWorker;

impl GeometryWorker for FakeGeometryWorker {
    fn name(&self) -> &str {
        "fake-geometry"
    }

    fn version(&self) -> &str {
        "1.0.0"
    }

    fn inspect(&self, _input: &GeometryInput<'_>) -> harness_core::Result<GeometryReport> {
        Ok(GeometryReport {
            method: "fake-exact".to_owned(),
            source_unit: LengthUnit::Millimetre,
            valid: true,
            findings: Vec::new(),
            measurements: Some(Measurements {
                volume_mm3: 19_214.6,
                area_mm2: 5_800.0,
                bbox_min_mm: [0.0, 0.0, 0.0],
                bbox_max_mm: [50.0, 40.0, 10.0],
            }),
            features: vec![Feature {
                id: "hole-1".to_owned(),
                kind: FeatureKind::Hole,
                diameter_mm: 10.0,
                length_mm: 10.0,
                through: Some(true),
                axis_origin_mm: [25.0, 20.0, 0.0],
                axis_direction: [0.0, 0.0, 1.0],
            }],
            thin_sections: Vec::new(),
        })
    }

    fn render(&self, _input: &GeometryInput<'_>) -> harness_core::Result<Vec<u8>> {
        Ok(b"<svg/>".to_vec())
    }
}

fn tenant(name: &str) -> TenantId {
    TenantId::parse(name).unwrap()
}

fn actor(name: &str) -> ActorId {
    ActorId::parse(name).unwrap()
}

fn staff(tenant_name: &str, actor_name: &str) -> Context {
    Context {
        tenant: tenant(tenant_name),
        actor: actor(actor_name),
        role: Role::Staff,
        run: None,
    }
}

fn open_hub(root: &Path, clock: Arc<AtomicU64>) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock(clock)))
        .with_shop(tenant("shop"))
        .with_geometry(Box::new(FakeGeometryWorker))
}

fn setup_shop(hub: &Hub) {
    let profile = MachineProfile {
        name: "mill".to_owned(),
        travel_mm: [180.0, 140.0, 80.0],
        materials: BTreeSet::from([AL.to_owned()]),
        tools: vec![CuttingTool {
            diameter_mm: 10.0,
            reach_mm: 25.0,
        }],
        min_wall_thickness_mm: None,
        min_floor_thickness_mm: None,
        max_thin_aspect_ratio: None,
        setup_id: None,
    };
    let book = PriceBook {
        materials: BTreeMap::from([(
            AL.to_owned(),
            MaterialPrice {
                density_kg_m3: 2700.0,
                price_per_kg_cents: 1000,
                removal_rate_mm3_min: 1000.0,
            },
        )]),
        machine_rate_cents_per_hour: BTreeMap::from([("mill".to_owned(), 6000)]),
        setup_cents: 2500,
        per_hole_minutes: 1.0,
        stock_allowance_mm_per_side: 1.0,
        gst_basis_points: 1500,
        validity_days: 7,
        lead_time: Some(LeadTimeSchedule {
            handling_business_days: 2,
            available_hours_per_business_day: 8.0,
            default_material_lead_days: 2,
            material_lead_days: BTreeMap::from([(AL.to_owned(), 0)]),
            queue_buffer_business_days: 1,
            expedite: Some(ExpediteOption {
                price_multiplier_basis_points: 13_500,
                handling_business_days: 1,
                queue_bypass_basis_points: 10_000,
            }),
        }),
        physics_pricing: None,
    };
    assert!(
        hub.execute(
            &staff("shop", "mario"),
            Command::DeclareMachineProfile { content: profile }
        )
        .ok
    );
    assert!(
        hub.execute(
            &staff("shop", "mario"),
            Command::DeclarePriceBook { content: book }
        )
        .ok
    );
}

fn populate_background_tenants(hub: &Hub, regular_count: usize, trial_count: usize) {
    for i in 0..regular_count {
        let ctx = staff(&format!("cust-{i:03}"), "agent");
        assert!(
            hub.execute(
                &ctx,
                Command::CreatePart {
                    part: PartId::parse("part-a").unwrap(),
                    name: "Part A".to_owned(),
                },
            )
            .ok
        );
    }
    for i in 0..trial_count {
        let ctx = staff(&format!("trial-{i:08x}"), "agent");
        assert!(
            hub.execute(
                &ctx,
                Command::CreatePart {
                    part: PartId::parse("part-t").unwrap(),
                    name: "Trial Part".to_owned(),
                },
            )
            .ok
        );
    }
}

fn submit_quote(hub: &Hub, ctx: &Context, key: &str, quantity: u32) -> Digest {
    let result = hub
        .try_execute(
            ctx,
            Command::SubmitQuote {
                idempotency_key: key.to_owned(),
                part: PartId::parse("plate").unwrap(),
                name: Some("Plate".to_owned()),
                bytes: FAKE_STEP.to_vec(),
                media_type: "model/step".to_owned(),
                file_name: Some("plate.step".to_owned()),
                material: AL.to_owned(),
                quantity,
                declared_unit: None,
                service_tier: Some(ServiceTier::Standard),
            },
        )
        .unwrap();
    assert!(result.ok, "{result:#?}");
    Digest::parse(result.metadata["quote"].as_str().unwrap()).unwrap()
}

fn record_order_intent(hub: &Hub, ctx: &Context, quote: &Digest, key: &str) -> Digest {
    let result = hub
        .try_execute(
            ctx,
            Command::Order(OrderCommand::RecordIntent {
                quote: quote.clone(),
                idempotency_key: key.to_owned(),
                delivery: DeliveryDetails {
                    recipient: "Receiving".to_owned(),
                    method: DeliveryMethod::Courier,
                    destination: "Auckland".to_owned(),
                    customer_reference: None,
                    notes: None,
                },
                evidence_level: EvidenceLevel::FinishedPartOnly,
            }),
        )
        .unwrap();
    assert!(result.ok, "{result:#?}");
    Digest::parse(result.metadata["order"].as_str().unwrap()).unwrap()
}

#[test]
fn steady_state_queue_reads_and_quotes_perform_zero_full_tenant_scans() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = open_hub(dir.path(), Arc::clone(&clock));
    setup_shop(&hub);
    populate_background_tenants(&hub, 25, 25);

    // Prepare a customer with an inspected + DFM-checked revision for RequestQuote.
    let buyer = staff("buyer-steady", "agent");
    let quote = submit_quote(&hub, &buyer, "seed-submit", 5);
    let revision = hub
        .state(&buyer.tenant)
        .unwrap()
        .quotes
        .get(&quote)
        .unwrap()
        .revision
        .clone();

    // Ensure initial checkpoint is established.
    let _ = hub.shop_queue_snapshot().unwrap().unwrap();
    let scans_after_warmup = hub.tenant_scan_count();

    // Steady-state shop_queue_snapshot calls: 0 full scans.
    for _ in 0..10 {
        assert!(hub.shop_queue_snapshot().unwrap().is_some());
    }
    assert_eq!(hub.tenant_scan_count(), scans_after_warmup);

    // Steady-state GetCapabilities calls: 0 full scans.
    let public_ctx = Context {
        tenant: tenant("shop"),
        actor: actor("public"),
        role: Role::Customer,
        run: None,
    };
    for _ in 0..10 {
        let caps = hub
            .try_execute(&public_ctx, Command::GetCapabilities)
            .unwrap();
        assert!(caps.ok, "{caps:#?}");
    }
    assert_eq!(hub.tenant_scan_count(), scans_after_warmup);

    // Steady-state PreflightPart call: 0 full scans.
    let preflight = hub
        .try_execute(
            &buyer,
            Command::PreflightPart {
                bytes: FAKE_STEP.to_vec(),
                media_type: "model/step".to_owned(),
                material: AL.to_owned(),
                quantity: 5,
                declared_unit: None,
            },
        )
        .unwrap();
    assert!(preflight.ok, "{preflight:#?}");
    assert_eq!(hub.tenant_scan_count(), scans_after_warmup);

    // Steady-state RequestQuote calls (run_shop_bound): 0 full scans.
    for _ in 0..5 {
        let req = hub
            .try_execute(
                &buyer,
                Command::RequestQuote {
                    revision: revision.clone(),
                    quantity: Some(5),
                    service_tier: Some(ServiceTier::Standard),
                },
            )
            .unwrap();
        assert!(req.ok, "{req:#?}");
    }
    assert_eq!(hub.tenant_scan_count(), scans_after_warmup);

    // Steady-state SubmitQuote calls (run_shop_bound): 0 full scans.
    for i in 0..5 {
        let _ = submit_quote(&hub, &buyer, &format!("steady-submit-{i}"), 5);
    }
    assert_eq!(hub.tenant_scan_count(), scans_after_warmup);

    // Cold Hub reopened after checkpoint also performs 0 full scans.
    let cold_hub = open_hub(dir.path(), Arc::clone(&clock));
    assert!(cold_hub.shop_queue_snapshot().unwrap().is_some());
    assert_eq!(cold_hub.tenant_scan_count(), 0);
}

#[test]
fn crash_recovery_reconciles_only_dirty_customer_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = open_hub(dir.path(), Arc::clone(&clock));
    setup_shop(&hub);
    populate_background_tenants(&hub, 15, 15);

    let customer = staff("crash-customer", "mario");
    let quote = submit_quote(&hub, &customer, "crash-quote", 4);
    let order = record_order_intent(&hub, &customer, &quote, "crash-order");

    // Warm checkpoint while clean.
    let _ = hub.shop_queue_snapshot().unwrap().unwrap();

    // Simulate crash / failure between customer commit and shop projection.
    let obstructed_head = dir.path().join("shop/events.head.tmp");
    std::fs::create_dir(&obstructed_head).unwrap();
    let confirm = Command::Order(OrderCommand::Confirm {
        order: order.clone(),
    });
    assert!(matches!(
        hub.try_execute(&customer, confirm.clone()),
        Err(Error::ShopQueueProjection(_))
    ));
    std::fs::remove_dir(&obstructed_head).unwrap();

    // Dirty marker must remain on disk for crash-customer.
    let marker_path = dir
        .path()
        .join("shop/shop-queue-dirty")
        .join(customer.tenant.as_str());
    assert!(
        marker_path.exists(),
        "expected dirty marker at {marker_path:?}"
    );
    assert!(hub
        .state(&tenant("shop"))
        .unwrap()
        .orders
        .queue_entry(&customer.tenant, &order)
        .is_none());
    drop(hub);

    // Reopen a fresh Hub and verify it reconciles ONLY the dirty customer (0 full scans).
    let reopened = open_hub(dir.path(), Arc::clone(&clock));
    let snapshot = reopened.shop_queue_snapshot().unwrap().unwrap();
    assert_eq!(reopened.tenant_scan_count(), 0);
    assert!(snapshot
        .orders
        .queue_entry(&customer.tenant, &order)
        .is_some());
    assert!(snapshot.orders.active_queue_micro_minutes("mill") > 0);
    // Read-only probe must not clear the marker before shop projection is published.
    assert!(marker_path.exists());

    // Publishing via confirm replay projects to the shop log and clears the dirty marker.
    let replay = reopened.try_execute(&customer, confirm).unwrap();
    assert!(replay.ok, "{replay:#?}");
    assert_eq!(replay.metadata["idempotent_replay"], true);
    assert!(
        !marker_path.exists(),
        "dirty marker should be cleared after publish"
    );
    assert_eq!(reopened.tenant_scan_count(), 0);
    assert!(reopened
        .state(&tenant("shop"))
        .unwrap()
        .orders
        .queue_entry(&customer.tenant, &order)
        .is_some());
}

#[test]
fn multi_process_external_hub_order_updates_visible_without_full_scan() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));

    // Gateway Hub initializes shop and background tenants.
    let gateway_hub = open_hub(dir.path(), Arc::clone(&clock));
    setup_shop(&gateway_hub);
    populate_background_tenants(&gateway_hub, 10, 10);

    let customer = staff("ext-customer", "mario");
    let quote = submit_quote(&gateway_hub, &customer, "ext-quote", 6);
    let order = record_order_intent(&gateway_hub, &customer, &quote, "ext-order");

    // Warm gateway Hub.
    let initial = gateway_hub.shop_queue_snapshot().unwrap().unwrap();
    assert_eq!(initial.orders.active_queue_micro_minutes("mill"), 0);
    let gateway_scans_before = gateway_hub.tenant_scan_count();

    // Separate external Hub (simulating `lsh` CLI process) confirms the order.
    let cli_hub = open_hub(dir.path(), Arc::clone(&clock));
    let confirmed = cli_hub
        .try_execute(
            &customer,
            Command::Order(OrderCommand::Confirm {
                order: order.clone(),
            }),
        )
        .unwrap();
    assert!(confirmed.ok, "{confirmed:#?}");

    // Gateway Hub immediately observes the new queue entry with 0 full scans.
    let after_confirm = gateway_hub.shop_queue_snapshot().unwrap().unwrap();
    assert!(after_confirm.orders.active_queue_micro_minutes("mill") > 0);
    assert!(after_confirm
        .orders
        .queue_entry(&customer.tenant, &order)
        .is_some_and(|entry| entry.status == OrderStatus::Confirmed));
    assert_eq!(gateway_hub.tenant_scan_count(), gateway_scans_before);

    let caps = gateway_hub
        .try_execute(&staff("shop", "public"), Command::GetCapabilities)
        .unwrap();
    assert!(caps.ok, "{caps:#?}");
    assert!(
        caps.metadata["active_queue_micro_minutes_by_profile"]["mill"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(gateway_hub.tenant_scan_count(), gateway_scans_before);

    // External Hub advances the order through Scheduled -> InProduction -> Dispatched;
    // gateway Hub sees queue drain with 0 full scans.
    for status in [
        OrderStatus::Scheduled,
        OrderStatus::InProduction,
        OrderStatus::Dispatched,
    ] {
        let advanced = cli_hub
            .try_execute(
                &customer,
                Command::Order(OrderCommand::Advance {
                    order: order.clone(),
                    status,
                    note: None,
                    job: None,
                    release_result: None,
                    carrier: None,
                    tracking_number: None,
                    evidence_artifacts: Vec::new(),
                    action_required: None,
                }),
            )
            .unwrap();
        assert!(advanced.ok, "{advanced:#?}");
    }

    let after_dispatch = gateway_hub.shop_queue_snapshot().unwrap().unwrap();
    assert_eq!(after_dispatch.orders.active_queue_micro_minutes("mill"), 0);
    assert_eq!(gateway_hub.tenant_scan_count(), gateway_scans_before);
}

#[test]
fn trial_tenant_with_confirmed_order_is_included_in_shop_queue() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = open_hub(dir.path(), Arc::clone(&clock));
    setup_shop(&hub);
    populate_background_tenants(&hub, 5, 10);

    // Warm checkpoint first.
    let _ = hub.shop_queue_snapshot().unwrap().unwrap();

    // A trial-* tenant with a real confirmed order (e.g. after staff handoff approval).
    let trial_buyer = staff("trial-00000001", "mario");
    let quote = submit_quote(&hub, &trial_buyer, "trial-quote", 4);
    let order = record_order_intent(&hub, &trial_buyer, &quote, "trial-order");
    let confirmed = hub
        .try_execute(
            &trial_buyer,
            Command::Order(OrderCommand::Confirm {
                order: order.clone(),
            }),
        )
        .unwrap();
    assert!(confirmed.ok, "{confirmed:#?}");

    let snapshot = hub.shop_queue_snapshot().unwrap().unwrap();
    assert!(snapshot
        .orders
        .queue_entry(&trial_buyer.tenant, &order)
        .is_some_and(|entry| entry.status == OrderStatus::Confirmed));
    assert!(snapshot.orders.active_queue_micro_minutes("mill") > 0);
}
