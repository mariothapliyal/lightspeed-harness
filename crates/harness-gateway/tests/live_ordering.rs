//! End-to-end tests for live `serve-http` & `serve-mcp` ordering, spending
//! mandates, live queue-aware lead times, fulfillment milestones, MCP 2025-06-18
//! Streamable HTTP (`POST /mcp`), public agent discovery, keep-alive, and rate limiting.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufWriter, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use harness_core::artifact::{ArtifactStore, FsArtifactStore};
use harness_core::auth::{AuthCommand, AuthRole};
use harness_core::event::{EventKind, FsEventLog, MAX_EVENT_LINE_BYTES, MAX_EVENT_LOG_BYTES};
use harness_core::order::{
    DeliveryDetails, DeliveryMethod, EvidenceLevel, OrderCommand, OrderMandateContent, OrderStatus,
};
use harness_core::shop::{
    CuttingTool, ExpediteOption, LeadTimeSchedule, MachineProfile, MaterialPrice,
    PhysicsPricingConfig, PriceBook, ServiceTier,
};
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, Role, SetupId, TenantId};
use harness_gateway::http::{Credentials, HttpConfig, HttpServer};
use harness_gateway::{call, CallError, Identity};
use harness_geometry::LocalGeometryWorker;
use serde_json::{json, Value};

const AL: &str = "6061-T6";
const PLATE: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/plate_with_hole.step");
const BLIND: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/blind_hole.step");
const THIN_WALL: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/thin_wall.step");
const START_MS: u64 = 1_766_188_800_000; // 2025-12-20T00:00:00Z (Saturday) -> clean UTC weekday tests

struct FixedClock(Arc<AtomicU64>);
impl harness_core::hub::Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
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

fn setup_hub(root: &Path, clock: Arc<AtomicU64>) -> Hub {
    let hub = reopen_hub(root, clock).with_geometry(Box::new(LocalGeometryWorker));
    let profile = MachineProfile {
        name: "mill".to_owned(),
        travel_mm: [180.0, 140.0, 80.0],
        materials: BTreeSet::from([AL.to_owned()]),
        tools: vec![CuttingTool {
            diameter_mm: 20.0,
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
            utc_offset_minutes: None,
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
    hub
}

fn reopen_hub(root: &Path, clock: Arc<AtomicU64>) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock(clock))).with_shop(tenant("shop"))
}

fn quote_submission(quantity: u32, service_tier: ServiceTier) -> Command {
    Command::SubmitQuote {
        idempotency_key: "submit-plate".to_owned(),
        part: PartId::parse("plate").unwrap(),
        name: None,
        bytes: PLATE.to_vec(),
        media_type: "model/step".to_owned(),
        file_name: None,
        material: AL.to_owned(),
        quantity,
        declared_unit: None,
        service_tier: Some(service_tier),
    }
}

fn record_plate_intent(
    hub: &Hub,
    customer: &Context,
    quantity: u32,
    tier: ServiceTier,
) -> (Digest, Digest) {
    let quote = hub
        .try_execute(customer, quote_submission(quantity, tier))
        .unwrap();
    assert!(quote.ok, "{quote:#?}");
    let quote = Digest::parse(quote.metadata["quote"].as_str().unwrap()).unwrap();
    let intent = hub.execute(
        customer,
        Command::Order(OrderCommand::RecordIntent {
            quote: quote.clone(),
            idempotency_key: "order-plate".to_owned(),
            delivery: DeliveryDetails {
                recipient: "Receiving".to_owned(),
                method: DeliveryMethod::Courier,
                destination: "Auckland".to_owned(),
                customer_reference: None,
                notes: None,
            },
            evidence_level: EvidenceLevel::FinishedPartOnly,
            repeat: false,
        }),
    );
    assert!(intent.ok, "{intent:#?}");
    (
        quote,
        Digest::parse(intent.metadata["order"].as_str().unwrap()).unwrap(),
    )
}

fn advance_order(order: &Digest, status: OrderStatus) -> Command {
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
        without_evidence: None,
    })
}

#[test]
fn reopening_reconciles_queue_add_and_drain_after_shop_publish_failure() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let customer = staff("customer", "mario");
    let (quote, order) = record_plate_intent(&hub, &customer, 4, ServiceTier::Standard);
    let customer_id = &customer.tenant;
    let shop = tenant("shop");
    let obstructed_head = dir.path().join("shop/events.head.tmp");
    let confirm = Command::Order(OrderCommand::Confirm {
        order: order.clone(),
    });
    let shop_before = hub.state(&shop).unwrap().seq;
    std::fs::create_dir(&obstructed_head).unwrap();
    assert!(matches!(
        hub.try_execute(&customer, confirm.clone()),
        Err(harness_core::Error::ShopQueueProjection(_))
    ));
    assert_eq!(
        hub.state(&customer.tenant).unwrap().orders.orders[&order].status,
        OrderStatus::Confirmed
    );
    assert_eq!(hub.state(&shop).unwrap().seq, shop_before);
    assert!(hub
        .state(&shop)
        .unwrap()
        .orders
        .queue_entry(customer_id, &order)
        .is_none());
    let customer_seq = hub.state(customer_id).unwrap().seq;
    let customer_state = hub.state(customer_id).unwrap();
    let artifact = customer_state.orders.queue_intents[&order]
        .job_brief
        .as_ref()
        .unwrap()
        .draft_artifact
        .as_ref()
        .unwrap();
    let staged_draft = dir.path().join(format!(
        "shop/artifacts/{}/{}",
        &artifact.as_str()[..2],
        artifact
    ));
    let original_draft = std::fs::read(&staged_draft).unwrap();
    std::fs::remove_file(&staged_draft).unwrap();
    drop(hub);
    std::fs::remove_dir(&obstructed_head).unwrap();

    let hub = reopen_hub(dir.path(), Arc::clone(&clock));
    let replayed_submission = hub
        .try_execute(&customer, quote_submission(4, ServiceTier::Standard))
        .unwrap();
    assert_eq!(replayed_submission.metadata["idempotent_replay"], true);
    assert_eq!(replayed_submission.metadata["quote"], quote.as_str());
    assert_eq!(hub.state(customer_id).unwrap().seq, customer_seq);
    let capacity = hub
        .try_execute(&staff("other", "reader"), Command::GetCapabilities)
        .unwrap();
    assert!(
        capacity.metadata["active_queue_micro_minutes_by_profile"]["mill"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(hub.state(&shop).unwrap().seq, shop_before);
    let replay = hub.try_execute(&customer, confirm.clone()).unwrap();
    assert_eq!(replay.metadata["idempotent_replay"], true);
    assert_eq!(hub.state(customer_id).unwrap().seq, customer_seq);
    let draft = hub
        .try_execute(
            &staff("shop", "mario"),
            Command::Order(OrderCommand::JobDraft {
                order: order.clone(),
                customer: Some(customer_id.clone()),
            }),
        )
        .unwrap();
    assert_eq!(draft.metadata["draft"]["format"], "lightspeed-job-draft-1");
    assert_eq!(std::fs::read(staged_draft).unwrap(), original_draft);
    for status in [OrderStatus::Scheduled, OrderStatus::InProduction] {
        assert!(
            hub.try_execute(&customer, advance_order(&order, status))
                .unwrap()
                .ok
        );
        if status == OrderStatus::Scheduled {
            let scheduled_replay = hub.try_execute(&customer, confirm.clone()).unwrap();
            assert_eq!(scheduled_replay.metadata["status"], "scheduled");
            assert_eq!(
                scheduled_replay.metadata["confirmation"],
                replay.metadata["confirmation"]
            );
        }
    }

    let dispatch = advance_order(&order, OrderStatus::Dispatched);
    let shop_before = hub.state(&shop).unwrap().seq;
    std::fs::create_dir(&obstructed_head).unwrap();
    assert!(matches!(
        hub.try_execute(&customer, dispatch.clone()),
        Err(harness_core::Error::ShopQueueProjection(_))
    ));
    assert_eq!(
        hub.state(customer_id).unwrap().orders.orders[&order].status,
        OrderStatus::Dispatched
    );
    let shop_state = hub.state(&shop).unwrap();
    assert_eq!(shop_state.seq, shop_before);
    assert!(shop_state.orders.active_queue_micro_minutes("mill") > 0);
    let customer_seq = hub.state(customer_id).unwrap().seq;
    drop(hub);
    std::fs::remove_dir(&obstructed_head).unwrap();

    let hub = reopen_hub(dir.path(), clock);
    let replay = hub.try_execute(&customer, dispatch).unwrap();
    assert_eq!(replay.metadata["idempotent_replay"], true);
    assert_eq!(hub.verify(customer_id).unwrap().seq, customer_seq);
    let repaired = hub.verify(&shop).unwrap();
    assert_eq!(repaired.seq, shop_before + 1);
    assert_eq!(repaired.orders.active_queue_micro_minutes("mill"), 0);
    assert_eq!(
        repaired
            .orders
            .queue_entry(customer_id, &order)
            .unwrap()
            .status,
        OrderStatus::Dispatched
    );
}

#[test]
fn a_shop_log_past_the_old_size_limit_goes_on_in_a_new_segment() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let shop = tenant("shop");
    let first = staff("first", "mario");
    let pending = staff("pending", "mario");
    let (_, first_order) = record_plate_intent(&hub, &first, 4, ServiceTier::Standard);
    assert!(
        hub.try_execute(
            &first,
            Command::Order(OrderCommand::Confirm {
                order: first_order.clone(),
            }),
        )
        .unwrap()
        .ok
    );
    let (_, pending_order) = record_plate_intent(&hub, &pending, 4, ServiceTier::Standard);
    drop(hub);

    FsEventLog::new(dir.path())
        .append_all(
            &shop,
            &actor("mario"),
            START_MS,
            None,
            (0..MAX_EVENT_LOG_BYTES / MAX_EVENT_LINE_BYTES as u64)
                .map(|i| EventKind::PartCreated {
                    part: PartId::parse(&format!("filler-{i}")).unwrap(),
                    name: "Filler".to_owned(),
                })
                .collect(),
        )
        .unwrap();
    let log_path = dir.path().join("shop/events.jsonl");
    let log = std::fs::read(&log_path).unwrap();
    // Keep every event and digest intact; JSON whitespace consumes the available log space.
    let mut remaining = MAX_EVENT_LOG_BYTES as usize - log.len() - 1100;
    let padding = vec![b' '; MAX_EVENT_LINE_BYTES];
    let mut out = BufWriter::new(std::fs::File::create(&log_path).unwrap());
    for line in log.split_inclusive(|byte| *byte == b'\n') {
        let pad = remaining.min(MAX_EVENT_LINE_BYTES - line.len());
        out.write_all(&line[..line.len() - 1]).unwrap();
        out.write_all(&padding[..pad]).unwrap();
        out.write_all(b"\n").unwrap();
        remaining -= pad;
    }
    out.flush().unwrap();
    assert_eq!(remaining, 0);

    // The log once held at most this much in all. Now the shop's next
    // entries begin a second segment.
    let hub = reopen_hub(dir.path(), clock).with_geometry(Box::new(LocalGeometryWorker));
    let confirmed = hub
        .try_execute(
            &pending,
            Command::Order(OrderCommand::Confirm {
                order: pending_order.clone(),
            }),
        )
        .unwrap();
    assert!(confirmed.ok, "{}", confirmed.summary);
    assert_eq!(FsEventLog::new(dir.path()).segment_files(&shop).len(), 2);
    let quote = hub.try_execute(
        &staff("new", "mario"),
        quote_submission(4, ServiceTier::Standard),
    );
    let advance = hub.try_execute(&first, advance_order(&first_order, OrderStatus::Scheduled));
    assert!(
        quote.as_ref().is_ok_and(|result| result.ok)
            && advance.as_ref().is_ok_and(|result| result.ok),
        "quote: {quote:?}; advance: {advance:?}"
    );
    let first_state = hub.state(&first.tenant).unwrap();
    let pending_state = hub.state(&pending.tenant).unwrap();
    let load = first_state.orders.orders[&first_order].total_machining_micro_minutes()
        + pending_state.orders.orders[&pending_order].total_machining_micro_minutes();
    assert_eq!(
        quote.unwrap().metadata["record"]["lead_time"]["queue_micro_minutes"],
        load
    );
    let state = hub.state(&shop).unwrap();
    assert!(state
        .orders
        .queue_entry(&pending.tenant, &pending_order)
        .is_some());
    assert_eq!(
        state
            .orders
            .queue_entry(&first.tenant, &first_order)
            .unwrap()
            .status,
        OrderStatus::Scheduled
    );
    assert!(
        hub.try_execute(
            &first,
            Command::Order(OrderCommand::Cancel {
                order: first_order.clone(),
                reason: "Customer cancelled".to_owned(),
            }),
        )
        .unwrap()
        .ok
    );
    assert_eq!(
        hub.state(&shop)
            .unwrap()
            .orders
            .queue_entry(&first.tenant, &first_order)
            .unwrap()
            .status,
        OrderStatus::Cancelled
    );
}

#[test]
fn queue_backfills_open_cam_snapshots_and_draft_reads_backfill_only_the_requested_order() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let open = staff("open", "mario");
    let closed = staff("closed", "mario");
    let other_closed = staff("other-closed", "mario");
    let shop = staff("shop", "mario");
    let obstruction = dir.path().join("shop/events.head.tmp");
    std::fs::create_dir(&obstruction).unwrap();
    let mut entries = Vec::new();
    for customer in [&open, &closed, &other_closed] {
        let (_, order) = record_plate_intent(&hub, customer, 4, ServiceTier::Standard);
        assert!(matches!(
            hub.try_execute(
                customer,
                Command::Order(OrderCommand::Confirm {
                    order: order.clone()
                })
            ),
            Err(harness_core::Error::ShopQueueProjection(_))
        ));
        let state = hub.state(&customer.tenant).unwrap();
        entries.push(state.orders.queue_intents[&order].clone());
    }
    let closed_order = entries[1].order.clone();
    let artifacts = FsArtifactStore::new(dir.path());
    for (customer, entry) in [&closed, &other_closed].into_iter().zip(&mut entries[1..]) {
        assert!(matches!(
            hub.try_execute(
                customer,
                Command::Order(OrderCommand::Cancel {
                    order: entry.order.clone(),
                    reason: "No longer needed".to_owned(),
                })
            ),
            Err(harness_core::Error::ShopQueueProjection(_))
        ));
        let brief = entry.job_brief.as_mut().unwrap();
        let bytes = artifacts
            .get(&shop.tenant, brief.draft_artifact.as_ref().unwrap())
            .unwrap();
        let mut draft: Value = serde_json::from_slice(&bytes).unwrap();
        draft["values"]["part"] = json!(brief.part);
        draft["values"]["revision"] = json!(brief.revision);
        brief.draft_artifact = Some(
            artifacts
                .put(&shop.tenant, &serde_json::to_vec(&draft).unwrap())
                .unwrap(),
        );
    }
    assert_eq!(
        hub.state(&closed.tenant).unwrap().orders.orders[&closed_order].status,
        OrderStatus::Cancelled
    );
    drop(hub);
    std::fs::remove_dir(&obstruction).unwrap();
    FsEventLog::new(dir.path())
        .append_all(
            &shop.tenant,
            &shop.actor,
            START_MS,
            None,
            entries
                .iter()
                .cloned()
                .map(|entry| EventKind::Order {
                    record: harness_core::order::OrderEvent::ShopQueueAdded {
                        entry: Box::new(entry),
                    },
                })
                .collect(),
        )
        .unwrap();

    let hub = reopen_hub(dir.path(), clock);
    let queue = hub
        .try_execute(&shop, Command::Order(OrderCommand::ShopQueue))
        .unwrap();
    assert_eq!(queue.metadata["active_count"], 1);
    let shop_state = hub.state(&shop.tenant).unwrap();
    let open_draft = entries[0]
        .job_brief
        .as_ref()
        .unwrap()
        .draft_artifact
        .as_ref()
        .unwrap();
    let draft: Value =
        serde_json::from_slice(&artifacts.get(&shop.tenant, open_draft).unwrap()).unwrap();
    let revision = Digest::parse(draft["values"]["revision"].as_str().unwrap()).unwrap();
    assert_eq!(shop_state.revisions.len(), 1);
    let geometry = &shop_state.revisions[&revision].artifacts["geometry"];
    assert_eq!(hub.artifact(&shop.tenant, geometry).unwrap(), PLATE);
    assert_eq!(
        shop_state
            .orders
            .queue_entry(&closed.tenant, &closed_order)
            .unwrap()
            .status,
        OrderStatus::Cancelled
    );
    let request = Command::Order(OrderCommand::JobDraft {
        order: closed_order,
        customer: Some(closed.tenant.clone()),
    });
    let result = hub.try_execute(&shop, request.clone()).unwrap();
    assert!(result.ok, "{result:#?}");
    let values = &result.metadata["draft"]["values"];
    let part = PartId::parse(values["part"].as_str().unwrap()).unwrap();
    let revision = Digest::parse(values["revision"].as_str().unwrap()).unwrap();
    let source = &entries[1].job_brief.as_ref().unwrap().revision;
    assert_ne!(&revision, source);
    let customer_state = hub.state(&closed.tenant).unwrap();
    let shop_state = hub.state(&shop.tenant).unwrap();
    assert_eq!(shop_state.revisions.len(), 2);
    let imported = &shop_state.revisions[&revision];
    assert_eq!(imported.part, part);
    assert_eq!(
        imported.artifacts,
        customer_state.revisions[source].artifacts
    );
    assert_eq!(
        hub.artifact(&shop.tenant, &imported.artifacts["geometry"])
            .unwrap(),
        PLATE
    );
    assert_eq!(
        hub.try_execute(&shop, request).unwrap().metadata,
        result.metadata
    );
    assert_eq!(hub.state(&shop.tenant).unwrap().seq, shop_state.seq);
}

#[test]
fn fixed_clock_identical_order_digests_get_independent_queue_entries() {
    let dir = tempfile::tempdir().unwrap();
    let hub = setup_hub(dir.path(), Arc::new(AtomicU64::new(START_MS)));
    let first = staff("first", "mario");
    let second = staff("second", "mario");
    let staff = staff("shop", "mario");
    let (quote_a, order) = record_plate_intent(&hub, &first, 1, ServiceTier::Expedite);
    let (quote_b, order_b) = record_plate_intent(&hub, &second, 1, ServiceTier::Expedite);
    assert_eq!(quote_a, quote_b);
    assert_eq!(order, order_b);
    for customer in [&first, &second] {
        let result = hub
            .try_execute(
                customer,
                Command::Order(OrderCommand::Confirm {
                    order: order.clone(),
                }),
            )
            .unwrap();
        assert!(result.ok, "{result:#?}");
    }
    let shop_queue = hub
        .try_execute(&staff, Command::Order(OrderCommand::ShopQueue))
        .unwrap();
    assert_eq!(shop_queue.metadata["active_count"], 2);
    let ambiguous = hub
        .try_execute(
            &staff,
            Command::Order(OrderCommand::JobDraft {
                order: order.clone(),
                customer: None,
            }),
        )
        .unwrap();
    assert!(!ambiguous.ok);
    let read_draft = |ctx: &Context| {
        let draft = hub
            .try_execute(
                &staff,
                Command::Order(OrderCommand::JobDraft {
                    order: order.clone(),
                    customer: Some(ctx.tenant.clone()),
                }),
            )
            .unwrap();
        assert_eq!(draft.metadata["customer"], ctx.tenant.as_str());
        draft.metadata["job_brief"]["suggested_job_id"].clone()
    };
    assert_ne!(read_draft(&first), read_draft(&second));
    let result = hub
        .try_execute(
            &first,
            Command::Order(OrderCommand::Cancel {
                order: order.clone(),
                reason: "Duplicate order".to_owned(),
            }),
        )
        .unwrap();
    assert!(result.ok, "{result:#?}");
    let state = hub.verify(&staff.tenant).unwrap();
    assert_eq!(
        state
            .orders
            .queue_entry(&first.tenant, &order)
            .unwrap()
            .status,
        OrderStatus::Cancelled
    );
    let active = state.orders.queue_entry(&second.tenant, &order).unwrap();
    assert_eq!(active.status, OrderStatus::Confirmed);
    assert_eq!(
        state.orders.active_queue_micro_minutes("mill"),
        active.machining_micro_minutes_total
    );
}

#[test]
fn confirmation_refuses_a_grown_backlog_without_committing_but_not_elapsed_days() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let first = staff("first", "mario");
    let second = staff("second", "mario");
    let third = staff("third", "mario");
    let (_, order_a) = record_plate_intent(&hub, &first, 60, ServiceTier::Standard);
    let (_, order_b) = record_plate_intent(&hub, &second, 60, ServiceTier::Standard);
    let (_, order_c) = record_plate_intent(&hub, &third, 1, ServiceTier::Expedite);
    clock.fetch_add(1, Ordering::Relaxed);
    let confirm = |customer: &Context, order: &Digest| {
        hub.try_execute(
            customer,
            Command::Order(OrderCommand::Confirm {
                order: order.clone(),
            }),
        )
        .unwrap()
    };
    let accepted = confirm(&first, &order_a);
    assert!(accepted.ok, "{accepted:#?}");
    assert_eq!(
        accepted.metadata["lead_time"]["production_business_days"],
        3
    );
    let shop_seq = hub.state(&tenant("shop")).unwrap().seq;
    let customer_seq = hub.state(&second.tenant).unwrap().seq;
    let refused = confirm(&second, &order_b);
    assert!(!refused.ok, "{refused:#?}");
    assert!(
        refused.metadata["current_lead_time"]["total_business_days"]
            .as_u64()
            .unwrap()
            > refused.metadata["quoted_business_days"].as_u64().unwrap()
    );
    assert_eq!(hub.state(&second.tenant).unwrap().seq, customer_seq);
    assert_eq!(hub.state(&tenant("shop")).unwrap().seq, shop_seq);
    // Three days on, the expedite order still ships within its working days,
    // counted from now.
    clock.fetch_add(3 * 86_400_000, Ordering::Relaxed);
    let later = confirm(&third, &order_c);
    assert!(later.ok, "{later:#?}");
}

#[test]
fn confirmation_refuses_when_unreadable_customer_has_unprojected_load() {
    let dir = tempfile::tempdir().unwrap();
    let hub = setup_hub(dir.path(), Arc::new(AtomicU64::new(START_MS)));
    let first = staff("first", "mario");
    let second = staff("second", "mario");
    let (_, order_a) = record_plate_intent(&hub, &first, 60, ServiceTier::Standard);
    let (_, order_b) = record_plate_intent(&hub, &second, 60, ServiceTier::Standard);
    let shop = tenant("shop");
    let shop_seq = hub.state(&shop).unwrap().seq;
    let confirm = |buyer: &Context, order: &Digest| {
        hub.try_execute(
            buyer,
            Command::Order(OrderCommand::Confirm {
                order: order.clone(),
            }),
        )
    };

    let obstruction = dir.path().join("shop/events.head.tmp");
    std::fs::create_dir(&obstruction).unwrap();
    assert!(matches!(
        confirm(&first, &order_a),
        Err(harness_core::Error::ShopQueueProjection(_))
    ));
    std::fs::remove_dir(&obstruction).unwrap();
    assert_eq!(
        hub.state(&first.tenant).unwrap().orders.orders[&order_a].status,
        OrderStatus::Confirmed
    );
    assert_eq!(hub.state(&shop).unwrap().seq, shop_seq);
    let readiness = || harness_gateway::discovery::readyz(&hub).1;
    assert_eq!(readiness()["active_queued_orders"], 1);
    let stale = confirm(&second, &order_b).unwrap();
    assert!(!stale.ok, "{stale:#?}");
    assert!(stale.metadata.contains_key("current_lead_time"));

    let head = dir.path().join("first/events.head");
    let backup = head.with_extension("backup");
    std::fs::rename(&head, &backup).unwrap();
    std::fs::create_dir(&head).unwrap();
    assert_eq!(readiness()["active_queued_orders"], 0);
    let second_seq = hub.state(&second.tenant).unwrap().seq;
    let refused = confirm(&second, &order_b).unwrap();
    assert!(!refused.ok, "{refused:#?}");
    assert!(refused
        .summary
        .contains("shop backlog could not be verified"));
    assert_eq!(hub.state(&second.tenant).unwrap().seq, second_seq);
    assert_eq!(hub.state(&shop).unwrap().seq, shop_seq);

    std::fs::remove_dir(&head).unwrap();
    std::fs::rename(&backup, &head).unwrap();
    assert_eq!(readiness()["active_queued_orders"], 1);
    let stale = confirm(&second, &order_b).unwrap();
    assert!(!stale.ok, "{stale:#?}");
    assert!(stale.metadata.contains_key("current_lead_time"));
    assert_eq!(hub.state(&second.tenant).unwrap().seq, second_seq);

    let head = dir.path().join("second/events.head");
    std::fs::remove_file(&head).unwrap();
    std::fs::create_dir(&head).unwrap();
    let first_seq = hub.state(&first.tenant).unwrap().seq;
    let replay = confirm(&first, &order_a).unwrap();
    assert!(replay.ok, "{replay:#?}");
    assert_eq!(replay.metadata["idempotent_replay"], true);
    assert_eq!(hub.state(&first.tenant).unwrap().seq, first_seq);
}

fn http_raw(
    address: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<&Value>,
) -> (u16, BTreeMap<String, String>, String) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let payload = body
        .map(|b| serde_json::to_vec(b).unwrap())
        .unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n"
    )
    .unwrap();
    if let Some(tok) = token {
        write!(stream, "Authorization: Bearer {tok}\r\n").unwrap();
    }
    for (k, v) in extra_headers {
        write!(stream, "{k}: {v}\r\n").unwrap();
    }
    if body.is_some() {
        write!(
            stream,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        )
        .unwrap();
    }
    write!(stream, "\r\n").unwrap();
    if !payload.is_empty() {
        stream.write_all(&payload).unwrap();
    }
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body_str) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let mut lines = head.lines();
    let status_line = lines.next().unwrap();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    (status, headers, body_str.to_owned())
}

#[test]
fn unreadable_customer_log_does_not_break_shop_discovery_or_other_quotes() {
    let dir = tempfile::tempdir().unwrap();
    let hub = setup_hub(dir.path(), Arc::new(AtomicU64::new(START_MS)));
    let customer = staff("sandbox", "mario");
    let (_, order) = record_plate_intent(&hub, &customer, 4, ServiceTier::Standard);
    assert!(
        hub.try_execute(
            &customer,
            Command::Order(OrderCommand::Confirm {
                order: order.clone(),
            }),
        )
        .unwrap()
        .ok
    );
    let shop = tenant("shop");
    let before = hub.state(&shop).unwrap();
    assert!(before
        .orders
        .queue_entry(&customer.tenant, &order)
        .is_some());
    let head = dir.path().join("sandbox/events.head");
    let original_head = std::fs::read(&head).unwrap();
    std::fs::remove_file(&head).unwrap();
    std::fs::create_dir(&head).unwrap();
    assert!(hub.state(&customer.tenant).is_err());

    let creds =
        Credentials::from_json(br#"{"pro-tok": {"tenant": "pro", "actor": "agent"}}"#).unwrap();
    let server = HttpServer::bind("127.0.0.1:0", &hub, creds).unwrap();
    let addr = server.local_addr().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..3 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });
        let (ready, _, ready_body) = http_raw(addr, "GET", "/readyz", None, &[], None);
        let (caps, _, caps_body) = http_raw(addr, "GET", "/v1/capabilities", None, &[], None);
        let (quote, _, quote_body) = http_raw(
            addr,
            "POST",
            "/v1/tools/quote.submit",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "idempotency_key": "healthy-quote",
                "part": "plate",
                "bytes_base64": STANDARD.encode(PLATE),
                "material": AL,
                "quantity": 4
            })),
        );
        assert_eq!(ready, 200, "{ready_body}");
        assert_eq!(caps, 200, "{caps_body}");
        assert_eq!(quote, 200, "{quote_body}");
        assert!(!ready_body.contains("sandbox"));
        assert!(!caps_body.contains("sandbox"));
        let ready: Value = serde_json::from_str(&ready_body).unwrap();
        assert_eq!(ready["active_queued_orders"], 1);
        let caps: Value = serde_json::from_str(&caps_body).unwrap();
        assert!(
            caps["active_queue_micro_minutes_by_profile"]["mill"]
                .as_u64()
                .unwrap()
                > 0
        );
        let quote: Value = serde_json::from_str(&quote_body).unwrap();
        assert_eq!(quote["ok"], true, "{quote}");
    });
    let after = hub.state(&shop).unwrap();
    assert_eq!(after.seq, before.seq);
    assert_eq!(
        after.orders.queue_entry(&customer.tenant, &order),
        before.orders.queue_entry(&customer.tenant, &order)
    );
    std::fs::remove_dir(&head).unwrap();
    std::fs::write(&head, original_head).unwrap();
    assert_eq!(
        hub.state(&customer.tenant).unwrap().orders.orders[&order].status,
        OrderStatus::Confirmed
    );
}

#[test]
fn rest_quote_submit_rejects_ambiguous_idempotency_headers_before_committing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = setup_hub(dir.path(), Arc::new(AtomicU64::new(START_MS)));
    let creds =
        Credentials::from_json(br#"{"pro-tok": {"tenant": "pro", "actor": "agent"}}"#).unwrap();
    let server = HttpServer::bind("127.0.0.1:0", &hub, creds).unwrap();
    let addr = server.local_addr().unwrap();
    let args = json!({
        "idempotency_key": "body-key",
        "part": "plate",
        "bytes_base64": STANDARD.encode(PLATE),
        "material": AL,
        "quantity": 4
    });
    let customer = tenant("pro");
    let before = hub.state(&customer).unwrap().seq;

    thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..4 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });
        let submit = |headers: &[(&str, &str)]| {
            http_raw(
                addr,
                "POST",
                "/v1/tools/quote.submit",
                Some("pro-tok"),
                headers,
                Some(&args),
            )
        };
        let refusals: [&[(&str, &str)]; 3] = [
            &[
                ("Idempotency-Key", "first-key"),
                ("idempotency-key", "second-key"),
            ],
            &[
                ("Idempotency-Key", "body-key"),
                ("Idempotency-Key", "body-key"),
            ],
            &[("Idempotency-Key", "different-key")],
        ];
        for headers in refusals {
            let (status, _, response) = submit(headers);
            assert_eq!(status, 400, "{response}");
            assert_eq!(hub.state(&customer).unwrap().seq, before);
        }
        let (status, _, response) = submit(&[("Idempotency-Key", "body-key")]);
        assert_eq!(status, 200, "{response}");
        let response: Value = serde_json::from_str(&response).unwrap();
        assert_eq!(response["ok"], true, "{response}");
        assert_eq!(response["metadata"]["idempotent_replay"], false);
        assert!(hub.state(&customer).unwrap().seq > before);
    });
}

#[test]
fn advertised_order_and_revision_constraints_reject_invalid_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let identity = Identity::new(tenant("customer"), ActorId::parse("agent").unwrap());
    let digest = Digest::of(b"example");
    let cases = [
        (
            "order.intent",
            json!({"quote": digest, "idempotency_key": "has spaces",
            "delivery": {"recipient": "A", "destination": "B"}}),
            "idempotency_key",
        ),
        (
            "order.intent",
            json!({"quote": digest, "idempotency_key": "valid-key",
            "delivery": {"recipient": "A", "destination": "é".repeat(257)}}),
            "delivery destination",
        ),
        (
            "order.cancel",
            json!({"order": digest, "reason": "  "}),
            "reason",
        ),
        (
            "handoff.request",
            json!({"topic": "CAM", "summary": "  "}),
            "summary",
        ),
        (
            "revision.create",
            json!({"part": "example", "artifacts": {}}),
            "artifacts",
        ),
    ];
    for (tool, arguments, expected) in cases {
        assert!(
            matches!(
                call(&hub, &identity, tool, &arguments),
                Err(CallError::InvalidArguments(message)) if message.contains(expected)
            ),
            "{tool}: {arguments}"
        );
    }
    assert_eq!(hub.state(&tenant("customer")).unwrap().seq, 0);
}

#[test]
fn streamable_http_validates_origin_and_protocol_version_before_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let credentials =
        Credentials::from_json(br#"{"token": {"tenant": "customer", "actor": "agent"}}"#).unwrap();
    let server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        credentials,
        HttpConfig {
            public_url: Some("https://api.lightspeed.example:443".to_owned()),
            ..HttpConfig::default()
        },
    )
    .unwrap();
    let addr = server.local_addr().unwrap();
    let external = "https://api.lightspeed.example";
    let local = format!("http://{addr}");
    let cases: &[(&[(&str, &str)], u16)] = &[
        (&[], 200),
        (
            &[("Origin", external), ("mcp-protocol-version", "2025-06-18")],
            200,
        ),
        (&[("Origin", &local)], 200),
        (&[("Origin", "https://api.lightspeed.example:443")], 200),
        (&[("Origin", "https://api.lightspeed.example:8443")], 403),
        (
            &[("Origin", "https://api.lightspeed.example.evil.test")],
            403,
        ),
        (&[("Origin", "http://api.lightspeed.example")], 403),
        (&[("Origin", "null")], 403),
        (&[("Origin", external), ("origin", external)], 403),
        (&[("MCP-Protocol-Version", "2025-11-25")], 400),
        (&[("MCP-Protocol-Version", "")], 400),
        (&[("MCP-Protocol-Version", "2025-06-18, 2025-06-18")], 400),
        (
            &[
                ("MCP-Protocol-Version", "2025-06-18"),
                ("mcp-protocol-version", "2025-06-18"),
            ],
            400,
        ),
    ];
    thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..cases.len() + 2 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });
        let ping = json!({"jsonrpc": "2.0", "id": 17, "method": "ping"});
        for (headers, expected) in cases {
            let (status, response_headers, raw) =
                http_raw(addr, "POST", "/mcp", Some("token"), headers, Some(&ping));
            assert_eq!(status, *expected, "{headers:?}: {raw}");
            let body: Value = serde_json::from_str(&raw).unwrap();
            if status == 200 {
                assert_eq!(response_headers["mcp-protocol-version"], "2025-06-18");
                assert_eq!(body, json!({"jsonrpc": "2.0", "id": 17, "result": {}}));
            } else {
                assert!(body.get("jsonrpc").is_none(), "{body}");
            }
        }
        let (status, headers, _) = http_raw(addr, "POST", "/mcp", None, &[], Some(&ping));
        assert_eq!(status, 401);
        assert_eq!(headers["www-authenticate"], "Bearer");
        let (status, headers, _) = http_raw(addr, "GET", "/mcp", Some("token"), &[], None);
        assert_eq!(status, 405);
        assert_eq!(headers["allow"], "POST");
    });
}

#[test]
fn streamable_http_only_normalizes_default_origin_ports() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    for (public, cases) in [
        (
            "http://api.lightspeed.example/gateway",
            [
                ("http://api.lightspeed.example:80", 200),
                ("http://api.lightspeed.example:443", 403),
                ("http://api.lightspeed.example:80/gateway", 403),
            ],
        ),
        (
            "https://api.lightspeed.example:8443/gateway",
            [
                ("https://api.lightspeed.example:8443", 200),
                ("https://api.lightspeed.example", 403),
                ("https://api.lightspeed.example:443", 403),
            ],
        ),
    ] {
        let creds =
            Credentials::from_json(br#"{"token": {"tenant": "customer", "actor": "agent"}}"#)
                .unwrap();
        let server = HttpServer::bind_with_config(
            "127.0.0.1:0",
            &hub,
            creds,
            HttpConfig {
                public_url: Some(public.to_owned()),
                ..HttpConfig::default()
            },
        )
        .unwrap();
        let addr = server.local_addr().unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                for _ in &cases {
                    assert!(server.serve_next(Duration::from_secs(5)).unwrap());
                }
            });
            let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
            for (origin, expected) in cases {
                let (status, _, raw) = http_raw(
                    addr,
                    "POST",
                    "/mcp",
                    Some("token"),
                    &[("Origin", origin)],
                    Some(&ping),
                );
                assert_eq!(status, expected, "{public}: {origin}: {raw}");
            }
        });
    }
}

#[test]
fn public_discovery_mcp_streamable_http_keep_alive_and_rate_limiting_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let creds = Credentials::from_json(
        br#"{
            "pro-tok": {"tenant": "pro", "actor": "agent"},
            "hobby-tok": {"tenant": "hobby", "actor": "maker"}
        }"#,
    )
    .unwrap();
    let config = HttpConfig {
        public_url: Some("https://api.lightspeed.example".to_owned()),
        ..HttpConfig::default()
    };
    let server = HttpServer::bind_with_config("127.0.0.1:0", &hub, creds, config).unwrap();
    let addr = server.local_addr().unwrap();

    thread::scope(|scope| {
        // Serve 8 connections (first connection uses HTTP/1.1 keep-alive for 4 requests).
        let bg = scope.spawn(|| {
            for _ in 0..9 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });

        // 1. Public discovery & ops endpoints require NO bearer token and leak ZERO tenant/rate secrets.
        let (st, hdrs, body) = http_raw(
            addr,
            "GET",
            "/healthz",
            None,
            &[("X-Request-Id", "req-health-1")],
            None,
        );
        assert_eq!(st, 200);
        assert_eq!(
            hdrs.get("x-request-id").map(String::as_str),
            Some("req-health-1")
        );
        assert!(hdrs.contains_key("x-response-time-ms"));
        let health: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(health["status"], "ok");

        let (st, _, body) = http_raw(addr, "GET", "/readyz", None, &[], None);
        assert_eq!(st, 200);
        let ready: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(ready["ready"], true);
        assert_eq!(ready["machine_profiles"], 1);

        let (st, _, body) = http_raw(addr, "GET", "/.well-known/mcp.json", None, &[], None);
        assert_eq!(st, 200);
        let disc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(disc["schema_version"], "lightspeed.discovery.v1");
        assert_eq!(
            disc["transports"]["mcp_streamable_http"]["url"],
            "https://api.lightspeed.example/mcp"
        );
        assert_eq!(disc["shop"]["lead_times_enabled"], true);

        let (st, _, body) = http_raw(addr, "GET", "/v1/openapi.json", None, &[], None);
        assert_eq!(st, 200);
        let openapi: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(openapi["openapi"], "3.1.0");
        assert!(openapi["paths"]["/v1/tools/order.intent"].is_object());
        let request_schema = |name: &str| {
            &openapi["paths"][format!("/v1/tools/{name}")]["post"]["requestBody"]["content"]
                ["application/json"]["schema"]
        };
        for name in ["quote.submit", "order.intent"] {
            let schema = request_schema(name);
            assert!(!schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("idempotency_key")));
            assert_eq!(schema["properties"]["idempotency_key"]["type"], "string");
            let header = &openapi["paths"][format!("/v1/tools/{name}")]["post"]["parameters"][0];
            assert_eq!(header["name"], "Idempotency-Key");
            assert_eq!(header["in"], "header");
            assert_eq!(header["required"], false);
            assert_eq!(header["schema"]["type"], "string");
        }
        assert!(openapi["paths"]["/v1/tools/order.list"]["post"]["parameters"].is_null());
        assert_eq!(
            request_schema("order.list")["properties"]["cursor"]["type"],
            "string"
        );
        assert!(openapi["paths"]["/mcp"].is_object());
        assert!(openapi["paths"]["/v1/tokens/trial"].is_null());
        assert!(openapi["paths"]["/.well-known/oauth-protected-resource"].is_null());
        let output_schema = |name: &str| {
            &openapi["paths"][format!("/v1/tools/{name}")]["post"]["responses"]["200"]["content"]
                ["application/json"]["schema"]
        };
        assert_eq!(
            openapi["paths"]["/v1/preflight"]["post"]["responses"]["200"]["content"]
                ["application/json"]["schema"],
            *output_schema("part.preflight")
        );

        let (st, hdrs, body) = http_raw(addr, "GET", "/llms.txt", None, &[], None);
        assert_eq!(st, 200);
        assert_eq!(
            hdrs.get("content-type").map(String::as_str),
            Some("text/plain; charset=utf-8")
        );
        assert!(body.contains("https://api.lightspeed.example/mcp"));
        assert!(body.contains("6061-T6"));

        let (st, _, body) = http_raw(addr, "GET", "/v1/capabilities", None, &[], None);
        assert_eq!(st, 200);
        let caps: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(caps["profiles"][0]["name"], "mill");
        assert!(!body.contains("machine_rate_cents_per_hour"));

        // 2. MCP Streamable HTTP (`POST /mcp`): initialize, notification (202), resources/read, prompts/get.
        let (st, hdrs, body) = http_raw(
            addr,
            "POST",
            "/mcp",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "test-client", "version": "1.0"}
                }
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(
            hdrs.get("mcp-protocol-version").map(String::as_str),
            Some("2025-06-18")
        );
        let init: Value = serde_json::from_str(&body).unwrap();
        assert!(init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("order.intent"));
        assert!(init["result"]["capabilities"]["resources"].is_object());
        assert!(init["result"]["capabilities"]["prompts"].is_object());

        let (st, hdrs, body) = http_raw(
            addr,
            "POST",
            "/mcp",
            Some("pro-tok"),
            &[("MCP-Protocol-Version", "2025-06-18")],
            Some(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
        );
        assert_eq!(st, 202);
        assert!(body.is_empty());
        assert_eq!(
            hdrs.get("mcp-protocol-version").map(String::as_str),
            Some("2025-06-18")
        );

        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/mcp",
            Some("pro-tok"),
            &[("MCP-Protocol-Version", "2025-06-18")],
            Some(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
        );
        assert_eq!(st, 200);
        let listed: Value = serde_json::from_str(&raw).unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap();
        for tool in tools {
            assert_eq!(
                &tool["outputSchema"],
                output_schema(tool["name"].as_str().unwrap())
            );
        }
        let metadata = |name: &str| &output_schema(name)["properties"]["metadata"]["properties"];
        assert_eq!(
            metadata("quote.submit")["idempotent_replay"]["type"],
            "boolean"
        );
        assert_eq!(
            metadata("order.confirm")["mandate_evaluation"]["properties"]["covered"]["type"],
            "boolean"
        );
        assert_eq!(metadata("order.get")["status"]["enum"][5], "on_hold");
        assert_eq!(
            metadata("order.list")["orders"]["items"]["properties"]["tracking"]["anyOf"][0]
                ["properties"]["tracking_number"]["type"],
            "string"
        );
        assert_eq!(
            metadata("part.preflight").pointer("/profiles/additionalProperties/properties/findings/items/properties/remediation/properties/axis_origin_mm/minItems"),
            Some(&json!(3))
        );
        assert_eq!(
            request_schema("quote.submit")["properties"]["idempotency_key"]["pattern"],
            "^[!-~]+$"
        );
        assert_eq!(
            request_schema("part.preflight")["properties"]["unit"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
        assert_eq!(
            request_schema("order.intent")["properties"]["delivery"]["properties"]["destination"]
                ["maxLength"],
            512
        );

        bg.join().unwrap();
    });

    // 3. Dedicated rate-limiting + keep-alive test over `serve()` loop.
    let limited_creds = Credentials::from_json(
        br#"{
            "tok-a": {"tenant": "tenant-a", "actor": "agent"},
            "tok-b": {"tenant": "tenant-b", "actor": "agent"}
        }"#,
    )
    .unwrap();
    let limited_server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        limited_creds,
        HttpConfig {
            rate_limit_per_minute: Some(2),
            ..HttpConfig::default()
        },
    )
    .unwrap();
    let laddr = limited_server.local_addr().unwrap();
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            for _ in 0..4 {
                assert!(limited_server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });
        assert_eq!(
            http_raw(laddr, "GET", "/v1/tools", Some("tok-a"), &[], None).0,
            200
        );
        assert_eq!(
            http_raw(laddr, "GET", "/v1/tools", Some("tok-a"), &[], None).0,
            200
        );
        let (st, hdrs, body) = http_raw(laddr, "GET", "/v1/tools", Some("tok-a"), &[], None);
        assert_eq!(st, 429);
        assert!(hdrs.contains_key("retry-after"));
        assert!(body.contains("Rate limit exceeded"));
        // Separate token has its own independent bucket.
        assert_eq!(
            http_raw(laddr, "GET", "/v1/tools", Some("tok-b"), &[], None).0,
            200
        );
        worker.join().unwrap();
    });
}

#[test]
fn ordering_mandates_live_shop_queue_lead_times_and_fulfillment_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));

    // Declare autonomous spending mandate for `pro` ($5,000 ex GST, qty <= 250).
    // `hobby` intentionally has NO mandate (defaults to $0 manual confirmation).
    assert!(
        hub.execute(
            &staff("pro", "mario"),
            Command::Order(OrderCommand::DeclareMandate {
                content: OrderMandateContent {
                    max_order_ex_gst_cents: 500_000,
                    max_total_ex_gst_cents: None,
                    total_period_days: None,
                    max_open_orders: None,
                    max_quantity: Some(250),
                    allowed_materials: Some(BTreeSet::from([AL.to_owned()])),
                    allowed_actors: None,
                    min_evidence_level: None,
                    expires_at_ms: Some(START_MS + 30 * 86_400_000),
                    active: true,
                    note: Some("Autonomous production mandate".to_owned()),
                }
            })
        )
        .ok
    );

    let creds = Credentials::from_json(
        br#"{
            "pro-tok": {"tenant": "pro", "actor": "cad-agent"},
            "hobby-tok": {"tenant": "hobby", "actor": "maker-agent"}
        }"#,
    )
    .unwrap();
    let server = HttpServer::bind("127.0.0.1:0", &hub, creds).unwrap();
    let addr = server.local_addr().unwrap();

    let call_tool = |tok: &str, name: &str, args: Value| -> Value {
        let (st, _, body) = http_raw(
            addr,
            "POST",
            &format!("/v1/tools/{name}"),
            Some(tok),
            &[],
            Some(&args),
        );
        assert_eq!(st, 200, "tool {name}: {body}");
        serde_json::from_str(&body).unwrap()
    };

    thread::scope(|scope| {
        let bg = scope.spawn(|| {
            for _ in 0..32 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });

        // --- PRO TENANT: DFM blocker -> structured 3D remediation -> fix -> big batch quote -> autonomous order ---
        assert_eq!(
            call_tool(
                "pro-tok",
                "part.create",
                json!({"part": "plate", "name": "Plate"})
            )["ok"],
            true
        );
        let bad_file = call_tool(
            "pro-tok",
            "file.attach",
            json!({
                "bytes_base64": STANDARD.encode(BLIND),
                "media_type": "model/step",
                "name": "blind.step"
            }),
        );
        let rev1 = call_tool(
            "pro-tok",
            "revision.create",
            json!({
                "part": "plate",
                "artifacts": {"geometry": bad_file["artifacts"][0]},
                "material": AL,
                "quantity": 60
            }),
        )["metadata"]["revision"]
            .clone();
        assert_eq!(
            call_tool("pro-tok", "geometry.inspect", json!({"revision": rev1}))["metadata"]
                ["passed"],
            true
        );
        let bad_dfm = call_tool("pro-tok", "dfm.check", json!({"revision": rev1}));
        assert_eq!(bad_dfm["metadata"]["passed"], false);
        // Verify structured 3D remediation is attached directly on the finding!
        let finding = &bad_dfm["metadata"]["report"]["profiles"]["mill"]["findings"][0];
        assert!(finding["remediation"]["axis_origin_mm"].is_array());
        assert_eq!(finding["remediation"]["fixes"][0]["kind"], "widen_hole");
        assert_eq!(finding["remediation"]["fixes"][0]["min_diameter_mm"], 20.0);

        // Fix geometry by submitting PLATE (20 mm through hole) as rev2.
        let good_file = call_tool(
            "pro-tok",
            "file.attach",
            json!({
                "bytes_base64": STANDARD.encode(PLATE),
                "media_type": "model/step",
                "name": "plate.step"
            }),
        );
        let rev2 = call_tool(
            "pro-tok",
            "revision.create",
            json!({
                "part": "plate",
                "parent": rev1,
                "artifacts": {"geometry": good_file["artifacts"][0]},
                "material": AL,
                "quantity": 60
            }),
        )["metadata"]["revision"]
            .clone();
        assert_eq!(
            call_tool("pro-tok", "geometry.inspect", json!({"revision": rev2}))["metadata"]
                ["passed"],
            true
        );
        assert_eq!(
            call_tool("pro-tok", "dfm.check", json!({"revision": rev2}))["metadata"]["passed"],
            true
        );

        // Quote qty=60 (~60 * 20 min = 1200 min = 20 hrs -> 3 prod days on 8 hr/day mill).
        let q1 = call_tool(
            "pro-tok",
            "quote.request",
            json!({"revision": rev2, "quantity": 60}),
        );
        assert_eq!(q1["ok"], true, "{q1}");
        let q1_id = q1["metadata"]["quote"].as_str().unwrap().to_owned();
        let q1_days = q1["metadata"]["record"]["lead_time"]["total_business_days"]
            .as_u64()
            .unwrap();
        assert!(
            q1_days >= 5,
            "expected handling+prod+buffer >= 5 days, got {q1_days}"
        );

        // Place order intent using HTTP `Idempotency-Key` header (omitting it in JSON body!).
        let (st, _, intent_body) = http_raw(
            addr,
            "POST",
            "/v1/tools/order.intent",
            Some("pro-tok"),
            &[("Idempotency-Key", "idem-pro-batch-1")],
            Some(&json!({
                "quote": q1_id,
                "delivery": {
                    "recipient": "Lightspeed Pro Lab",
                    "method": "courier",
                    "destination": "10 Queen St, Auckland"
                },
                "evidence_level": "inspection_report"
            })),
        );
        assert_eq!(st, 200);
        let intent: Value = serde_json::from_str(&intent_body).unwrap();
        assert_eq!(intent["ok"], true, "{intent}");
        assert_eq!(intent["metadata"]["mandate_evaluation"]["covered"], true);
        let pro_order = intent["metadata"]["order"].as_str().unwrap().to_owned();

        // Confirm autonomously under mandate!
        let confirmed = call_tool("pro-tok", "order.confirm", json!({"order": pro_order}));
        assert_eq!(confirmed["ok"], true, "{confirmed}");
        assert_eq!(confirmed["metadata"]["status"], "confirmed");

        // --- HOBBY TENANT: Same contract, sees live increased shop queue lead time, blocked from auto-confirm! ---
        let mandate = call_tool("hobby-tok", "mandate.get", json!({}));
        assert_eq!(mandate["metadata"]["autonomous_enabled"], false);
        assert_eq!(
            call_tool(
                "hobby-tok",
                "part.create",
                json!({"part": "spacer", "name": "Spacer"})
            )["ok"],
            true
        );
        let hf = call_tool(
            "hobby-tok",
            "file.attach",
            json!({
                "bytes_base64": STANDARD.encode(PLATE),
                "media_type": "model/step",
                "name": "spacer.step"
            }),
        );
        let hrev = call_tool(
            "hobby-tok",
            "revision.create",
            json!({
                "part": "spacer",
                "artifacts": {"geometry": hf["artifacts"][0]},
                "material": AL,
                "quantity": 2
            }),
        )["metadata"]["revision"]
            .clone();
        assert_eq!(
            call_tool("hobby-tok", "geometry.inspect", json!({"revision": hrev}))["metadata"]
                ["passed"],
            true
        );
        assert_eq!(
            call_tool("hobby-tok", "dfm.check", json!({"revision": hrev}))["metadata"]["passed"],
            true
        );

        // Standard quote now reflects the 1200+ min live backlog from pro's confirmed order!
        let hq_std = call_tool(
            "hobby-tok",
            "quote.request",
            json!({"revision": hrev, "quantity": 2}),
        );
        let std_queue = hq_std["metadata"]["record"]["lead_time"]["queue_micro_minutes"]
            .as_u64()
            .unwrap();
        let std_days = hq_std["metadata"]["record"]["lead_time"]["total_business_days"]
            .as_u64()
            .unwrap();
        assert!(
            std_queue > 0,
            "expected live shop queue backlog from pro's order"
        );

        // Expedite quote bypasses the queue and has strictly shorter lead time (and higher ex-GST price).
        let hq_exp = call_tool(
            "hobby-tok",
            "quote.request",
            json!({
                "revision": hrev,
                "quantity": 2,
                "service_tier": "expedite"
            }),
        );
        let exp_days = hq_exp["metadata"]["record"]["lead_time"]["total_business_days"]
            .as_u64()
            .unwrap();
        assert!(
            exp_days < std_days,
            "expedite ({exp_days}) should beat queued standard ({std_days})"
        );
        assert!(
            hq_exp["metadata"]["record"]["price"]["total"]["ex_gst_cents"]
                .as_i64()
                .unwrap()
                > hq_std["metadata"]["record"]["price"]["total"]["ex_gst_cents"]
                    .as_i64()
                    .unwrap()
        );

        let hq_id = hq_std["metadata"]["quote"].as_str().unwrap().to_owned();
        let h_intent = call_tool(
            "hobby-tok",
            "order.intent",
            json!({
                "quote": hq_id,
                "idempotency_key": "hobby-key-1",
                "delivery": {
                    "recipient": "Weekend Maker",
                    "method": "pickup",
                    "destination": "Auckland Workshop"
                }
            }),
        );
        assert_eq!(h_intent["metadata"]["mandate_evaluation"]["covered"], false);
        let hobby_order = h_intent["metadata"]["order"].as_str().unwrap().to_owned();

        // Autonomous confirm is strictly refused without a mandate!
        let refused_confirm =
            call_tool("hobby-tok", "order.confirm", json!({"order": hobby_order}));
        assert_eq!(refused_confirm["ok"], false);

        // Tenant isolation: hobby cannot read pro's order!
        let cross_tenant = call_tool("hobby-tok", "order.get", json!({"order": pro_order}));
        assert_eq!(cross_tenant["ok"], false);

        // Hobby agent escalates cleanly via handoff.request!
        let handoff = call_tool(
            "hobby-tok",
            "handoff.request",
            json!({
                "topic": "order_approval",
                "summary": "Please confirm my spacer order.",
                "part": "spacer",
                "order": hobby_order
            }),
        );
        assert_eq!(handoff["ok"], true);
        let listed_handoffs = call_tool("hobby-tok", "handoff.list", json!({"open_only": true}));
        assert_eq!(
            listed_handoffs["metadata"]["handoffs"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // --- SHOP FULFILLMENT: Advance pro's order to OnHold, Dispatched, Delivered & verify queue drains! ---
        let pro_order_digest = Digest::parse(&pro_order).unwrap();
        let before = call_tool("pro-tok", "order.list", json!({}));
        let cursor = &before["metadata"]["cursor"];
        let cross_tenant = call_tool("hobby-tok", "order.list", json!({"cursor": cursor}));
        assert_eq!(cross_tenant["ok"], false);
        assert!(
            hub.execute(
                &staff("pro", "mario"),
                Command::Order(OrderCommand::Advance {
                    order: pro_order_digest.clone(),
                    status: OrderStatus::OnHold,
                    note: Some("Checking deburr spec".to_owned()),
                    job: None,
                    release_result: None,
                    carrier: None,
                    tracking_number: None,
                    evidence_artifacts: Vec::new(),
                    action_required: Some("Confirm 0.5 mm edge break is acceptable.".to_owned()),
                    without_evidence: None,
                })
            )
            .ok
        );
        let held = call_tool("pro-tok", "order.get", json!({"order": pro_order}));
        assert_eq!(held["metadata"]["status"], "on_hold");
        assert!(held["findings"][0]
            .as_str()
            .unwrap()
            .contains("0.5 mm edge break"));
        let changed = call_tool("pro-tok", "order.list", json!({"cursor": cursor}));
        assert_eq!(changed["metadata"]["orders"][0]["status"], "on_hold");
        let replay = call_tool("pro-tok", "order.confirm", json!({"order": pro_order}));
        assert_eq!(replay["ok"], true);
        assert_eq!(replay["metadata"]["idempotent_replay"], true);
        assert_eq!(replay["metadata"]["status"], "on_hold");
        assert_eq!(
            replay["metadata"]["confirmation"],
            held["metadata"]["record"]["confirmation"]
        );

        // Advance through InProduction -> Dispatched (draining shop queue!) -> Delivered.
        clock.fetch_add(60_000, Ordering::Relaxed);
        assert!(
            hub.execute(
                &staff("pro", "mario"),
                Command::Order(OrderCommand::Advance {
                    order: pro_order_digest.clone(),
                    status: OrderStatus::InProduction,
                    note: Some("Machining on mill".to_owned()),
                    job: None,
                    release_result: None,
                    carrier: None,
                    tracking_number: None,
                    evidence_artifacts: Vec::new(),
                    action_required: None,
                    without_evidence: None,
                })
            )
            .ok
        );
        clock.fetch_sub(60_000, Ordering::Relaxed);
        assert!(
            hub.execute(
                &staff("pro", "mario"),
                Command::Order(OrderCommand::Advance {
                    order: pro_order_digest.clone(),
                    status: OrderStatus::Dispatched,
                    note: Some("Packed with inspection sheet".to_owned()),
                    job: None,
                    release_result: None,
                    carrier: Some("NZ Post".to_owned()),
                    tracking_number: Some("NZP-99887766".to_owned()),
                    evidence_artifacts: Vec::new(),
                    action_required: None,
                    without_evidence: Some("The report follows by email on Friday.".to_owned()),
                })
            )
            .ok
        );
        // The sequence cursor still finds dispatch after the wall clock rolls back.
        let changed = call_tool(
            "pro-tok",
            "order.list",
            json!({"cursor": changed["metadata"]["cursor"]}),
        );
        assert_eq!(changed["metadata"]["orders"].as_array().unwrap().len(), 1);
        assert_eq!(
            changed["metadata"]["orders"][0]["tracking"]["tracking_number"],
            "NZP-99887766"
        );

        // Shop queue is now drained to 0 after dispatch!
        let caps_after = call_tool("hobby-tok", "capabilities.get", json!({}));
        assert_eq!(
            caps_after["metadata"]["active_queue_micro_minutes_by_profile"],
            json!({})
        );

        // Verify all 3 tenant event logs replay cleanly with zero tampering or inconsistencies!
        hub.verify(&tenant("shop")).unwrap();
        hub.verify(&tenant("pro")).unwrap();
        hub.verify(&tenant("hobby")).unwrap();

        bg.join().unwrap();
    });
}

#[test]
fn fast_path_preflight_thin_wall_physics_submit_quote_and_auto_job_draft() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = Hub::with_clock(dir.path(), Box::new(FixedClock(Arc::clone(&clock))))
        .with_geometry(Box::new(LocalGeometryWorker))
        .with_shop(tenant("shop"));
    let profile = MachineProfile {
        name: "mill".to_owned(),
        travel_mm: [180.0, 140.0, 80.0],
        materials: BTreeSet::from([AL.to_owned()]),
        tools: vec![CuttingTool {
            diameter_mm: 20.0,
            reach_mm: 25.0,
        }],
        min_wall_thickness_mm: Some(2.0),
        min_floor_thickness_mm: Some(2.0),
        max_thin_aspect_ratio: Some(6.0),
        setup_id: Some(SetupId::parse("haas-vf2-vice").unwrap()),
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
            utc_offset_minutes: None,
            expedite: Some(ExpediteOption {
                price_multiplier_basis_points: 13_500,
                handling_business_days: 1,
                queue_bypass_basis_points: 10_000,
            }),
        }),
        physics_pricing: Some(PhysicsPricingConfig {
            finishing_area_mm2_per_min: 10_000.0,
            drilling_feed_mm_per_min: 60.0,
            tool_change_minutes: 0.5,
            thin_section_finish_factor_bps: 15_000,
        }),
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
    assert!(
        hub.execute(
            &staff("pro", "mario"),
            Command::Order(OrderCommand::DeclareMandate {
                content: OrderMandateContent {
                    max_order_ex_gst_cents: 500_000,
                    max_total_ex_gst_cents: None,
                    total_period_days: None,
                    max_open_orders: None,
                    max_quantity: Some(100),
                    allowed_materials: None,
                    allowed_actors: None,
                    min_evidence_level: None,
                    expires_at_ms: None,
                    active: true,
                    note: Some("Autonomous pro mandate".to_owned()),
                },
            })
        )
        .ok
    );

    let creds =
        Credentials::from_json(br#"{"pro-tok": {"tenant": "pro", "actor": "agent"}}"#).unwrap();
    let server = HttpServer::bind("127.0.0.1:0", &hub, creds).unwrap();
    let addr = server.local_addr().unwrap();

    thread::scope(|scope| {
        let bg = scope.spawn(|| {
            for _ in 0..12 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });

        // 0. STL meshes MUST be refused by both POST /v1/preflight and quote.submit (never bypass DFM!).
        let stl_bytes = include_bytes!("../../harness-geometry/tests/fixtures/plate_with_hole.stl");
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/preflight",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "bytes_base64": STANDARD.encode(stl_bytes),
                "media_type": "model/stl",
                "material": AL,
                "quantity": 2,
                "unit": "mm"
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["ok"], false);

        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/quote.submit",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "idempotency_key": "reject-stl",
                "part": "stl-bypass",
                "bytes_base64": STANDARD.encode(stl_bytes),
                "media_type": "model/stl",
                "material": AL,
                "quantity": 2,
                "unit": "mm"
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["ok"], false);
        assert_eq!(hub.state(&tenant("pro")).unwrap().seq, 1);

        // 1. POST /v1/preflight on a real thin-wall STEP triggers 3D ThickenSection DFM finding with ZERO events written!
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/preflight",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "bytes_base64": STANDARD.encode(THIN_WALL),
                "material": AL,
                "quantity": 2
            })),
        );
        assert_eq!(st, 200, "{raw}");
        let thin_pf: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(thin_pf["ok"], true);
        assert_eq!(thin_pf["metadata"]["passed"], false);
        let findings = thin_pf["metadata"]["profiles"]["mill"]["findings"]
            .as_array()
            .unwrap();
        assert!(
            findings.iter().any(|f| f["issue"]["kind"] == "thin_wall"),
            "{thin_pf:#}"
        );
        assert!(
            findings.iter().any(|f| {
                f["remediation"]["fixes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|fx| fx["kind"] == "thicken_section")
            }),
            "{thin_pf:#}"
        );
        assert_eq!(
            hub.state(&tenant("pro")).unwrap().seq,
            1, // Only the mandate event; preflight wrote ZERO events!
        );

        // 2. POST /v1/preflight on blocked blind-hole STEP also writes ZERO events.
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/preflight",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "bytes_base64": STANDARD.encode(BLIND),
                "material": AL,
                "quantity": 2
            })),
        );
        assert_eq!(st, 200);
        let blind_pf: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(blind_pf["metadata"]["passed"], false);
        assert_eq!(hub.state(&tenant("pro")).unwrap().seq, 1);

        // 3. quote.submit on blocked STEP refuses AND writes ZERO events (atomic).
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/quote.submit",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "idempotency_key": "reject-blocked",
                "part": "bracket",
                "bytes_base64": STANDARD.encode(BLIND),
                "material": AL,
                "quantity": 2
            })),
        );
        assert_eq!(st, 200);
        let blocked_sub: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(blocked_sub["ok"], false);
        assert_eq!(hub.state(&tenant("pro")).unwrap().seq, 1);

        // 4. part.preflight on valid PLATE returns both standard & expedite estimates with physics pricing and ZERO writes!
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/part.preflight",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "bytes_base64": STANDARD.encode(PLATE),
                "material": AL,
                "quantity": 4
            })),
        );
        assert_eq!(st, 200);
        let ok_pf: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(ok_pf["ok"], true);
        assert_eq!(ok_pf["metadata"]["passed"], true);
        assert!(
            ok_pf["metadata"]["estimates"]["standard"]["price"]["total"]["ex_gst_cents"]
                .as_i64()
                .unwrap()
                > 0
        );
        assert!(
            ok_pf["metadata"]["estimates"]["expedite"]["price"]["total"]["ex_gst_cents"]
                .as_i64()
                .unwrap()
                > ok_pf["metadata"]["estimates"]["standard"]["price"]["total"]["ex_gst_cents"]
                    .as_i64()
                    .unwrap()
        );
        assert_eq!(hub.state(&tenant("pro")).unwrap().seq, 1);

        // 5. Turn 2: quote.submit persists part + artifact + revision + inspection + DFM + quote in ONE commit!
        let submit_args = json!({
            "idempotency_key": "fast-bracket-submit",
            "part": "fast-bracket",
            "name": "Fast Bracket",
            "bytes_base64": STANDARD.encode(PLATE),
            "file_name": "fast-bracket.step",
            "material": AL,
            "quantity": 4,
            "service_tier": "expedite"
        });
        let submit = |args: &Value, headers: &[(&str, &str)]| {
            let (st, _, raw) = http_raw(
                addr,
                "POST",
                "/v1/tools/quote.submit",
                Some("pro-tok"),
                headers,
                Some(args),
            );
            assert_eq!(st, 200, "{raw}");
            serde_json::from_str::<Value>(&raw).unwrap()
        };
        let sub = submit(&submit_args, &[]);
        assert_eq!(sub["ok"], true, "{sub:#}");
        assert_eq!(sub["metadata"]["status"], "valid");
        let quote_id = sub["metadata"]["quote"].as_str().unwrap().to_owned();
        assert_eq!(
            sub["metadata"]["record"]["price"]["total"]["ex_gst_cents"],
            ok_pf["metadata"]["estimates"]["expedite"]["price"]["total"]["ex_gst_cents"]
        );
        let submitted_seq = hub.state(&tenant("pro")).unwrap().seq;
        let mut retry_args = submit_args.clone();
        retry_args
            .as_object_mut()
            .unwrap()
            .remove("idempotency_key");
        let replay = submit(&retry_args, &[("Idempotency-Key", "fast-bracket-submit")]);
        assert_eq!(replay["ok"], true, "{replay:#}");
        assert_eq!(replay["metadata"]["idempotent_replay"], true);
        for field in [
            "quote",
            "revision",
            "record",
            "dfm_evidence",
            "event_seq",
            "event_digest",
        ] {
            assert_eq!(replay["metadata"][field], sub["metadata"][field]);
        }
        let mut changed_args = submit_args.clone();
        changed_args["quantity"] = json!(5);
        assert_eq!(submit(&changed_args, &[])["ok"], false);
        assert_eq!(hub.state(&tenant("pro")).unwrap().seq, submitted_seq);

        // 6. Turn 3: order.intent -> order.confirm queues the job AND auto-drafts the shop CAM job!
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/order.intent",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "quote": quote_id,
                "idempotency_key": "fast-3-turn-1",
                "delivery": {
                    "recipient": "Skunkworks Lab",
                    "method": "courier",
                    "destination": "Auckland"
                }
            })),
        );
        assert_eq!(st, 200);
        let intent: Value = serde_json::from_str(&raw).unwrap();
        let order_id = intent["metadata"]["order"].as_str().unwrap().to_owned();

        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/order.confirm",
            Some("pro-tok"),
            &[],
            Some(&json!({"order": order_id})),
        );
        assert_eq!(st, 200);
        let conf: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(conf["metadata"]["status"], "confirmed");

        // 7. Customer gateway MUST NOT expose order.job_draft!
        let (st, _, _) = http_raw(
            addr,
            "POST",
            "/v1/tools/order.job_draft",
            Some("pro-tok"),
            &[],
            Some(&json!({"order": order_id})),
        );
        assert_eq!(st, 404);

        // 8. Shop staff reads the auto-drafted CAM job brief & canonical lightspeed-job-draft-1 JSON!
        let order_digest = Digest::parse(&order_id).unwrap();
        let draft_res = hub.execute(
            &staff("shop", "mario"),
            Command::Order(OrderCommand::JobDraft {
                order: order_digest,
                customer: Some(tenant("pro")),
            }),
        );
        assert!(draft_res.ok, "{draft_res:#?}");
        assert_eq!(draft_res.metadata["job_brief"]["setup_id"], "haas-vf2-vice");
        assert_eq!(draft_res.metadata["job_brief"]["hole_count"], 1);
        let draft_val = &draft_res.metadata["draft"];
        assert_eq!(draft_val["format"], "lightspeed-job-draft-1");
        assert_eq!(draft_res.metadata["job_brief"]["part"], "fast-bracket");
        let shop_part = PartId::parse(draft_val["values"]["part"].as_str().unwrap()).unwrap();
        let shop_revision =
            Digest::parse(draft_val["values"]["revision"].as_str().unwrap()).unwrap();
        let source_revision = Digest::parse(
            draft_res.metadata["job_brief"]["revision"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let source = hub.state(&tenant("pro")).unwrap().revisions[&source_revision].clone();
        let shop_state = hub.state(&tenant("shop")).unwrap();
        assert_ne!(shop_part, source.part);
        assert_eq!(
            shop_state.parts[&shop_part].revisions.as_slice(),
            std::slice::from_ref(&shop_revision)
        );
        let mut snapshot = shop_state.revisions[&shop_revision].clone();
        assert_eq!(
            hub.artifact(&tenant("shop"), &snapshot.artifacts["geometry"])
                .unwrap(),
            PLATE
        );
        snapshot.part = source.part.clone();
        snapshot.parent = source.parent.clone();
        assert_eq!(snapshot, source);
        assert!(draft_val["values"]["job_id"]
            .as_str()
            .unwrap()
            .starts_with("order-"));
        assert_eq!(draft_val["values"]["setup"], "shop:haas-vf2-vice");
        assert_eq!(draft_val["values"]["material"], "none");
        let ops = draft_val["operations"].as_array().unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["values"]["kind"], "drill");
        assert_eq!(ops[0]["values"]["retract"], "rapid");
        assert_eq!(ops[0]["rows"][0].as_array().unwrap().len(), 2);
        // Round-trip deserialize directly into canonical `job::editor::Draft`!
        let parsed_draft: harness_core::job::editor::Draft =
            serde_json::from_value(draft_val.clone()).unwrap();
        assert_eq!(parsed_draft.format, harness_core::job::editor::DRAFT_FORMAT);
        assert_eq!(parsed_draft.operations.len(), 1);
        assert_eq!(parsed_draft.operations[0].rows[0].len(), 2);

        hub.verify(&tenant("shop")).unwrap();
        hub.verify(&tenant("pro")).unwrap();
        bg.join().unwrap();
    });
}

#[test]
fn expired_trial_identities_are_pruned_without_shop_events() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let shop_id = tenant("shop");
    let shop_seq = hub.state(&shop_id).unwrap().seq;
    let ttl = harness_core::auth::MIN_TRIAL_TTL_MS;
    let expired = hub.issue_trial_token(None, ttl).unwrap();
    let expired_hash = Digest::of(expired.access_token.as_bytes());
    let store = dir.path().join("shop/trial-tokens");
    let record = store.join(expired_hash.as_str());
    assert!(record.is_file());
    let reopened = reopen_hub(dir.path(), Arc::clone(&clock));
    assert!(reopened
        .authenticate_token(&expired_hash)
        .unwrap()
        .is_some());
    clock.store(START_MS + ttl, Ordering::Relaxed);
    assert!(reopened
        .authenticate_token(&expired_hash)
        .unwrap()
        .is_none());
    let revoked = reopened
        .issue_trial_token(Some("next trial".to_owned()), ttl)
        .unwrap();
    assert!(!record.exists());
    let live = reopened.issue_trial_token(None, ttl).unwrap();
    let shop = staff("shop", "mario");
    let obstruction = store.join("audit.pending.json");
    std::fs::create_dir(&obstruction).unwrap();
    assert!(reopened.issue_trial_token(None, ttl).is_err());
    assert!(reopened
        .try_execute(
            &shop,
            Command::Auth(AuthCommand::RevokeToken {
                token_id: revoked.token_id.clone(),
                reason: "early revocation".to_owned(),
            }),
        )
        .is_err());
    assert!(hub
        .authenticate_token(&Digest::of(revoked.access_token.as_bytes()))
        .unwrap()
        .is_some());
    std::fs::remove_dir(&obstruction).unwrap();
    let result = reopened
        .try_execute(
            &shop,
            Command::Auth(AuthCommand::RevokeToken {
                token_id: revoked.token_id.clone(),
                reason: "early revocation".to_owned(),
            }),
        )
        .unwrap();
    assert!(result.ok, "{result:#?}");
    assert!(hub
        .authenticate_token(&Digest::of(revoked.access_token.as_bytes()))
        .unwrap()
        .is_none());
    assert!(hub
        .authenticate_token(&Digest::of(live.access_token.as_bytes()))
        .unwrap()
        .is_some());
    let list = hub
        .try_execute(
            &shop,
            Command::Auth(AuthCommand::ListTokens {
                tenant: None,
                active_only: false,
            }),
        )
        .unwrap();
    assert_eq!(list.metadata["tokens"].as_array().unwrap().len(), 1);
    assert_eq!(
        list.metadata["tokens"][0]["token_id"],
        live.token_id.as_str()
    );
    assert_eq!(hub.state(&shop_id).unwrap().seq, shop_seq);
    let audit: Value =
        serde_json::from_slice(&std::fs::read(store.join("audit.json")).unwrap()).unwrap();
    assert_eq!(
        audit,
        json!([
            {
                "action": "issued", "status": "committed", "at_ms": START_MS, "token_id": expired.token_id,
                "tenant": expired.tenant, "actor": "trial-registrar",
                "reason": "Proprietary trial self-registration"
            },
            {
                "action": "issued", "status": "committed", "at_ms": START_MS + ttl, "token_id": revoked.token_id,
                "tenant": revoked.tenant, "actor": "trial-registrar",
                "reason": "Proprietary trial self-registration"
            },
            {
                "action": "issued", "status": "committed", "at_ms": START_MS + ttl, "token_id": live.token_id,
                "tenant": live.tenant, "actor": "trial-registrar",
                "reason": "Proprietary trial self-registration"
            },
            {
                "action": "revoked", "status": "committed", "at_ms": START_MS + ttl, "token_id": revoked.token_id,
                "tenant": revoked.tenant, "actor": "mario", "reason": "early revocation"
            }
        ])
    );
}

#[test]
fn permanent_revocation_does_not_depend_on_the_trial_audit() {
    let dir = tempfile::tempdir().unwrap();
    let hub = setup_hub(dir.path(), Arc::new(AtomicU64::new(START_MS)));
    let shop = staff("shop", "mario");
    let trial = hub
        .issue_trial_token(None, harness_core::auth::MIN_TRIAL_TTL_MS)
        .unwrap();
    let permanent = hub
        .issue_gateway_token(
            shop.actor.clone(),
            tenant("customer"),
            actor("agent"),
            AuthRole::Customer,
            None,
            None,
        )
        .unwrap();
    let audit = dir.path().join("shop/trial-tokens/audit.json");
    std::fs::write(audit, b"not an audit log").unwrap();
    let revoke = |token_id| {
        hub.try_execute(
            &shop,
            Command::Auth(AuthCommand::RevokeToken {
                token_id,
                reason: "Operator revocation".to_owned(),
            }),
        )
    };
    assert!(revoke(permanent.token_id).unwrap().ok);
    assert!(hub
        .authenticate_token(&Digest::of(permanent.access_token.as_bytes()))
        .unwrap()
        .is_none());
    assert!(revoke(trial.token_id).is_err());
    assert!(matches!(
        revoke(Digest::of(b"unknown credential fixture")),
        Err(harness_core::Error::NotFound { .. })
    ));
}

#[test]
fn proprietary_trial_onboarding_and_live_token_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));

    // A. Verify /v1/tokens/trial returns 403 Forbidden when disabled.
    {
        let disabled_srv = HttpServer::bind_with_config(
            "127.0.0.1:0",
            &hub,
            Credentials::empty(),
            HttpConfig {
                allow_trial_registration: false,
                ..HttpConfig::default()
            },
        )
        .unwrap();
        let d_addr = disabled_srv.local_addr().unwrap();
        thread::scope(|scope| {
            let bg = scope.spawn(|| {
                assert!(disabled_srv.serve_next(Duration::from_secs(5)).unwrap());
            });
            let (st, _, raw) = http_raw(
                d_addr,
                "POST",
                "/v1/tokens/trial",
                None,
                &[],
                Some(&json!({"client_name": "Blocked Client"})),
            );
            assert_eq!(st, 403, "{raw}");
            bg.join().unwrap();
        });
    }

    // A2. Verify the trial endpoint enforces its 4 KiB body cap, validates names and clamps TTL.
    {
        let clamp_srv = HttpServer::bind_with_config(
            "127.0.0.1:0",
            &hub,
            Credentials::empty(),
            HttpConfig {
                allow_trial_registration: true,
                trial_registrations_per_minute: 10,
                trial_ttl_ms: 999 * 86_400_000, // exceeds 30-day cap -> must clamp!
                ..HttpConfig::default()
            },
        )
        .unwrap();
        let c_addr = clamp_srv.local_addr().unwrap();
        thread::scope(|scope| {
            let bg = scope.spawn(|| {
                for _ in 0..3 {
                    assert!(clamp_srv.serve_next(Duration::from_secs(5)).unwrap());
                }
            });
            let (st_big, _, _) = http_raw(
                c_addr,
                "POST",
                "/v1/tokens/trial",
                None,
                &[],
                Some(&json!({"client_name": "x".repeat(5000)})),
            );
            assert_eq!(st_big, 413);

            let (st_bad, _, _) = http_raw(
                c_addr,
                "POST",
                "/v1/tokens/trial",
                None,
                &[],
                Some(&json!({"client_name": "bad\ncontrol"})),
            );
            assert_eq!(st_bad, 400);

            let (st_clamped, _, raw_clamped) = http_raw(
                c_addr,
                "POST",
                "/v1/tokens/trial",
                None,
                &[],
                Some(&json!({"client_name": "Clamped Client"})),
            );
            assert_eq!(st_clamped, 201, "{raw_clamped}");
            let clamped: Value = serde_json::from_str(&raw_clamped).unwrap();
            assert_eq!(
                clamped["expires_in"].as_u64().unwrap(),
                harness_core::auth::MAX_TRIAL_TTL_MS / 1000
            );
            bg.join().unwrap();
        });
    }

    // B. Start server with Credentials::empty() and allow_trial_registration = true, limit = 2/min.
    let server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        Credentials::empty(),
        HttpConfig {
            public_url: Some("https://api.lightspeed.example".to_owned()),
            allow_trial_registration: true,
            trial_registrations_per_minute: 2,
            ..HttpConfig::default()
        },
    )
    .unwrap();
    let addr = server.local_addr().unwrap();

    thread::scope(|scope| {
        let bg = scope.spawn(|| {
            for _ in 0..15 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });

        // 1. Public discovery advertises only proprietary trial onboarding.
        let (st, _, raw) = http_raw(addr, "GET", "/.well-known/mcp.json", None, &[], None);
        assert_eq!(st, 200);
        let manifest: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            manifest["authentication"]["proprietary_trial_token_endpoint"],
            "https://api.lightspeed.example/v1/tokens/trial"
        );
        assert!(manifest["authentication"]["oauth_protected_resource"].is_null());

        for (method, path) in [
            ("GET", "/.well-known/oauth-protected-resource"),
            ("GET", "/.well-known/oauth-authorization-server"),
            ("POST", "/oauth/register"),
        ] {
            assert_eq!(http_raw(addr, method, path, None, &[], None).0, 404);
        }

        // 2. Self-onboard to an isolated trial-* tenant with a $0 mandate.
        let (st, headers, raw) = http_raw(
            addr,
            "POST",
            "/v1/tokens/trial",
            None,
            &[],
            Some(&json!({"client_name": "Fresh Open-Internet Agent"})),
        );
        assert_eq!(st, 201, "{raw}");
        assert_eq!(headers["cache-control"], "no-store");
        let reg: Value = serde_json::from_str(&raw).unwrap();
        let trial_token = reg["access_token"].as_str().unwrap().to_owned();
        let trial_tenant = reg["tenant"].as_str().unwrap().to_owned();
        assert!(trial_token.starts_with("lsh_trial_"));
        assert!(trial_tenant.starts_with("trial-"));
        assert_eq!(reg["token_type"], "Bearer");
        assert_eq!(reg["trial"], true);
        assert_eq!(reg["mandate_limit_ex_gst_cents"], 0);

        // 3. Use trial token immediately (ZERO restart) for preflight -> quote.submit -> order.intent -> confirm refused -> handoff!
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/preflight",
            Some(&trial_token),
            &[],
            Some(&json!({
                "bytes_base64": STANDARD.encode(PLATE),
                "material": AL,
                "quantity": 1
            })),
        );
        assert_eq!(st, 200, "{raw}");
        assert_eq!(
            serde_json::from_str::<Value>(&raw).unwrap()["metadata"]["passed"],
            true
        );

        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/quote.submit",
            Some(&trial_token),
            &[],
            Some(&json!({
                "idempotency_key": "submit-trial-plate",
                "part": "trial-plate",
                "bytes_base64": STANDARD.encode(PLATE),
                "material": AL,
                "quantity": 1
            })),
        );
        assert_eq!(st, 200, "{raw}");
        let sub: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(sub["ok"], true);
        let quote_id = sub["metadata"]["quote"].as_str().unwrap().to_owned();

        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/order.intent",
            Some(&trial_token),
            &[],
            Some(&json!({
                "quote": quote_id,
                "idempotency_key": "trial-intent-1",
                "delivery": {
                    "recipient": "Trial Maker",
                    "method": "pickup",
                    "destination": "Auckland"
                }
            })),
        );
        assert_eq!(st, 200, "{raw}");
        let intent: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(intent["metadata"]["mandate_evaluation"]["covered"], false);
        let order_id = intent["metadata"]["order"].as_str().unwrap().to_owned();

        // Trial tenant MUST be refused on order.confirm ($0 mandate)!
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/order.confirm",
            Some(&trial_token),
            &[],
            Some(&json!({"order": order_id})),
        );
        assert_eq!(st, 200);
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["ok"], false);

        // Trial tenant MUST NOT see staff tools!
        let (st, _, _) = http_raw(
            addr,
            "POST",
            "/v1/tools/product.create",
            Some(&trial_token),
            &[],
            Some(&json!({"product": "p1", "name": "Nope"})),
        );
        assert_eq!(st, 404);

        // Trial tenant escalates cleanly via handoff.request!
        let (st, _, raw) = http_raw(
            addr,
            "POST",
            "/v1/tools/handoff.request",
            Some(&trial_token),
            &[],
            Some(&json!({
                "topic": "order_approval",
                "summary": "Please review and confirm trial order",
                "order": order_id
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["ok"], true);

        // 4. Rate limit on trial registration: 2nd succeeds (201), 3rd returns 429 Too Many Requests!
        let (st2, _, _) = http_raw(
            addr,
            "POST",
            "/v1/tokens/trial",
            None,
            &[],
            Some(&json!({"client_name": "Trial 2"})),
        );
        assert_eq!(st2, 201);
        let (st3, hdrs3, _) = http_raw(
            addr,
            "POST",
            "/v1/tokens/trial",
            None,
            &[],
            Some(&json!({"client_name": "Trial 3"})),
        );
        assert_eq!(st3, 429);
        assert!(hdrs3.contains_key("retry-after"));

        // 5. Staff mints a hub-backed token for "pro" -> works IMMEDIATELY with zero restart -> revoke -> 401 IMMEDIATELY!
        let issued = hub
            .issue_gateway_token(
                actor("mario"),
                tenant("pro"),
                actor("hot-agent"),
                AuthRole::Customer,
                Some("Hot Reload Client".to_owned()),
                None,
            )
            .unwrap();
        let (st_ok, _, _) = http_raw(
            addr,
            "GET",
            "/v1/tools",
            Some(&issued.access_token),
            &[],
            None,
        );
        assert_eq!(st_ok, 200);

        let revoked = hub.execute(
            &staff("shop", "mario"),
            Command::Auth(AuthCommand::RevokeToken {
                token_id: issued.token_id.clone(),
                reason: "Compromised laptop".to_owned(),
            }),
        );
        assert!(revoked.ok, "{revoked:#?}");

        let (st_revoked, _, _) = http_raw(
            addr,
            "GET",
            "/v1/tools",
            Some(&issued.access_token),
            &[],
            None,
        );
        assert_eq!(st_revoked, 401);

        hub.verify(&tenant("shop")).unwrap();
        hub.verify(&tenant(&trial_tenant)).unwrap();
        bg.join().unwrap();
    });
}

fn confirm_order(order: &Digest) -> Command {
    Command::Order(OrderCommand::Confirm {
        order: order.clone(),
    })
}

/// A shop read keeps each customer's confirmed orders under the digest of the
/// customer's newest entry, and does not read a customer's log again while
/// that entry is unchanged and the queue shows its orders.
#[test]
fn a_shop_read_does_not_read_a_customer_log_that_has_not_changed() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let shop = tenant("shop");
    let first = staff("first", "mario");
    let second = staff("second", "mario");
    let (_, order_a) = record_plate_intent(&hub, &first, 4, ServiceTier::Standard);
    assert!(hub.try_execute(&first, confirm_order(&order_a)).unwrap().ok);
    let (_, order_b) = record_plate_intent(&hub, &second, 4, ServiceTier::Standard);
    let quote = hub
        .try_execute(
            &staff("new", "mario"),
            quote_submission(4, ServiceTier::Standard),
        )
        .unwrap();
    assert!(quote.ok, "{quote:#?}");
    assert!(dir.path().join("shop/shop-queue.cache.json").exists());
    drop(hub);

    // The first customer's oldest entry is changed; its head is not.
    let log = dir.path().join("first/events.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    let (line, rest) = text.split_once('\n').unwrap();
    let mut entry: Value = serde_json::from_str(line).unwrap();
    entry["at_ms"] = json!(entry["at_ms"].as_u64().unwrap() + 1);
    std::fs::write(&log, format!("{entry}\n{rest}")).unwrap();

    // A fresh hub confirms the second order without reading the first log:
    // the backlog it needs is the queue and what was kept.
    let hub =
        reopen_hub(dir.path(), Arc::clone(&clock)).with_geometry(Box::new(LocalGeometryWorker));
    let confirmed = hub.try_execute(&second, confirm_order(&order_b)).unwrap();
    assert!(confirmed.ok, "{confirmed:#?}");
    let state = hub.state(&shop).unwrap();
    assert!(state.orders.queue_entry(&first.tenant, &order_a).is_some());
    assert!(state.orders.queue_entry(&second.tenant, &order_b).is_some());
    assert!(matches!(
        hub.state(&first.tenant),
        Err(harness_core::Error::DamagedLog { seq: 1, .. })
    ));

    // Without what was kept, the shop reads every log and finds the damage.
    drop(hub);
    std::fs::remove_file(dir.path().join("shop/shop-queue.cache.json")).unwrap();
    let hub = reopen_hub(dir.path(), clock).with_geometry(Box::new(LocalGeometryWorker));
    let (_, order_c) =
        record_plate_intent(&hub, &staff("third", "mario"), 4, ServiceTier::Standard);
    let refused = hub
        .try_execute(&staff("third", "mario"), confirm_order(&order_c))
        .unwrap();
    assert!(
        refused
            .summary
            .contains("shop backlog could not be verified"),
        "{refused:#?}"
    );
}

/// What a shop read keeps only lets it skip a log. A changed file cannot put
/// an order status in the queue that the customer's log does not hold.
#[test]
fn a_shop_queue_cache_that_disagrees_with_the_queue_is_read_past() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let shop = tenant("shop");
    let first = staff("first", "mario");
    let (_, order) = record_plate_intent(&hub, &first, 4, ServiceTier::Standard);
    assert!(hub.try_execute(&first, confirm_order(&order)).unwrap().ok);
    let quote = hub
        .try_execute(
            &staff("new", "mario"),
            quote_submission(4, ServiceTier::Standard),
        )
        .unwrap();
    assert!(quote.ok, "{quote:#?}");
    let shop_seq = hub.state(&shop).unwrap().seq;
    drop(hub);

    let cache = dir.path().join("shop/shop-queue.cache.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(
        kept["customers"]["first"]["orders"][0]["status"],
        "confirmed"
    );
    kept["customers"]["first"]["orders"][0]["status"] = json!("dispatched");
    std::fs::write(&cache, serde_json::to_vec(&kept).unwrap()).unwrap();

    let hub = reopen_hub(dir.path(), clock).with_geometry(Box::new(LocalGeometryWorker));
    let quote = hub
        .try_execute(
            &staff("other", "mario"),
            quote_submission(4, ServiceTier::Standard),
        )
        .unwrap();
    assert!(quote.ok, "{quote:#?}");
    let state = hub.state(&shop).unwrap();
    assert_eq!(state.seq, shop_seq);
    assert_eq!(
        state
            .orders
            .queue_entry(&first.tenant, &order)
            .unwrap()
            .status,
        OrderStatus::Confirmed
    );
    let kept: Value = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(
        kept["customers"]["first"]["orders"][0]["status"],
        "confirmed"
    );
}

/// A shop read visits the customers with work in the queue, not every tenant
/// ever made. All are visited every ten minutes, and when staff read the queue.
#[test]
fn a_shop_read_visits_only_customers_with_work_in_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let first = staff("first", "mario");
    let second = staff("second", "mario");
    let made = hub.execute(
        &staff("idle", "mario"),
        Command::CreatePart {
            part: PartId::parse("bracket").unwrap(),
            name: "Bracket".to_owned(),
        },
    );
    assert!(made.ok, "{made:#?}");
    let (_, order_a) = record_plate_intent(&hub, &first, 4, ServiceTier::Standard);
    assert!(hub.try_execute(&first, confirm_order(&order_a)).unwrap().ok);
    let (_, order_b) = record_plate_intent(&hub, &second, 4, ServiceTier::Standard);

    // Any visit to the idle tenant now finds a head it cannot read, and a
    // confirmation is refused while any customer's work is unknown.
    let head = dir.path().join("idle/events.head");
    let good = std::fs::read(&head).unwrap();
    std::fs::write(&head, "not a head").unwrap();
    let hub =
        reopen_hub(dir.path(), Arc::clone(&clock)).with_geometry(Box::new(LocalGeometryWorker));
    let confirmed = hub.try_execute(&second, confirm_order(&order_b)).unwrap();
    assert!(confirmed.ok, "{confirmed:#?}");

    // The customer list itself is short.
    let cache = dir.path().join("shop/shop-queue.cache.json");
    let kept = || -> Value { serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap() };
    let names =
        |value: &Value| -> Vec<String> { value.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(names(&kept()["customers"]), ["first", "second", "shop"]);
    assert_eq!(kept()["pending"], json!([]));

    // Ten minutes on, every customer is visited, and stays under watch until read.
    let mut earlier = kept();
    let swept_at_ms = earlier["swept_at_ms"].as_u64().unwrap();
    earlier["swept_at_ms"] = json!(swept_at_ms - 10 * 60 * 1000);
    std::fs::write(&cache, serde_json::to_vec(&earlier).unwrap()).unwrap();
    let third = staff("third", "mario");
    let (_, order_c) = record_plate_intent(&hub, &third, 4, ServiceTier::Standard);
    assert_eq!(kept()["unread"], json!(["idle"]));
    let refused = hub.try_execute(&third, confirm_order(&order_c)).unwrap();
    assert!(!refused.ok, "{refused:#?}");
    std::fs::write(&head, good).unwrap();
    let confirmed = hub.try_execute(&third, confirm_order(&order_c)).unwrap();
    assert!(confirmed.ok, "{confirmed:#?}");
    assert_eq!(kept()["unread"], json!([]));
}
