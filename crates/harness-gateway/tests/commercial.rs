//! What a customer is told about price, dates, spending and orders, and what
//! the shop then sees, through the hub as the gateway calls it.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::order::{DeliveryDetails, DeliveryMethod, EvidenceLevel, OrderCommand};
use harness_core::shop::{
    CuttingTool, ExpediteOption, LeadTimeSchedule, MachineProfile, MaterialPrice, PriceBook,
    ServiceTier,
};
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, Role, TenantId, ToolResult};
use harness_geometry::LocalGeometryWorker;

const AL: &str = "6061-T6";
const PLATE: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/plate_with_hole.step");
/// Monday 22 December 2025, 00:00 UTC.
const MONDAY: u64 = 1_766_361_600_000;

struct FixedClock(Arc<AtomicU64>);

impl harness_core::hub::Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

fn context(tenant: &str, actor: &str, role: Role) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse(actor).unwrap(),
        role,
        run: None,
    }
}

fn staff(tenant: &str) -> Context {
    context(tenant, "sam", Role::Staff)
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{result:#?}");
    result
}

fn refused(result: ToolResult) -> ToolResult {
    assert!(!result.ok, "{result:#?}");
    result
}

fn digest(result: &ToolResult, key: &str) -> Digest {
    Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
}

/// One mill with one 20 mm tool of 25 mm reach, $60 an hour, $25 setup, eight
/// hours a day, 2 days' handling, and quotes good for 14 days.
fn mill() -> MachineProfile {
    MachineProfile {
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
    }
}

fn price_book() -> PriceBook {
    PriceBook {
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
        validity_days: 14,
        lead_time: Some(LeadTimeSchedule {
            handling_business_days: 2,
            available_hours_per_business_day: 8.0,
            default_material_lead_days: 0,
            material_lead_days: BTreeMap::new(),
            queue_buffer_business_days: 1,
            utc_offset_minutes: None,
            expedite: Some(ExpediteOption {
                price_multiplier_basis_points: 13_500,
                handling_business_days: 1,
                queue_bypass_basis_points: 10_000,
            }),
        }),
        physics_pricing: None,
    }
}

struct Shop {
    dir: tempfile::TempDir,
    hub: Hub,
}

impl Shop {
    fn new() -> Self {
        Self::with(mill(), price_book())
    }

    fn with(profile: MachineProfile, book: PriceBook) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicU64::new(MONDAY));
        let hub = Hub::with_clock(dir.path(), Box::new(FixedClock(clock)))
            .with_shop(TenantId::parse("shop").unwrap())
            .with_geometry(Box::new(LocalGeometryWorker));
        let shop = Self { dir, hub };
        ok(shop.staff("shop", Command::DeclareMachineProfile { content: profile }));
        ok(shop.staff("shop", Command::DeclarePriceBook { content: book }));
        shop
    }

    /// As shop staff at the hub.
    fn staff(&self, tenant: &str, command: Command) -> ToolResult {
        self.hub.execute(&staff(tenant), command)
    }

    /// As a customer's agent through the gateway.
    fn agent(&self, tenant: &str, command: Command) -> ToolResult {
        self.hub
            .execute_via_gateway(&context(tenant, "agent", Role::Customer), command)
    }

    /// A plate quoted, ordered and confirmed by staff: the confirmation.
    fn confirmed(&self, tenant: &str, quantity: u32, tier: ServiceTier) -> ToolResult {
        let quote = ok(self.agent(tenant, submit("quote", quantity, tier)));
        let order = ok(self.agent(tenant, intent(&digest(&quote, "quote"), "order")));
        ok(self.staff(tenant, confirm(&digest(&order, "order"))))
    }

    /// Every tenant's log replays to the state the hub holds.
    fn verify(&self) {
        for entry in std::fs::read_dir(self.dir.path()).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let tenant = TenantId::parse(&name).unwrap();
            let held = self.hub.state(&tenant).unwrap();
            assert_eq!(self.hub.verify(&tenant).unwrap(), held, "{name}");
        }
    }
}

fn submit(key: &str, quantity: u32, tier: ServiceTier) -> Command {
    submit_file(key, "plate", PLATE, quantity, tier)
}

fn submit_file(key: &str, part: &str, bytes: &[u8], quantity: u32, tier: ServiceTier) -> Command {
    Command::SubmitQuote {
        idempotency_key: key.to_owned(),
        part: PartId::parse(part).unwrap(),
        name: None,
        bytes: bytes.to_vec(),
        media_type: "model/step".to_owned(),
        file_name: None,
        material: AL.to_owned(),
        quantity,
        declared_unit: None,
        service_tier: Some(tier),
    }
}

fn preflight(bytes: &[u8], quantity: u32) -> Command {
    Command::PreflightPart {
        bytes: bytes.to_vec(),
        media_type: "model/step".to_owned(),
        material: AL.to_owned(),
        quantity,
        declared_unit: None,
    }
}

fn delivery() -> DeliveryDetails {
    DeliveryDetails {
        recipient: "Receiving".to_owned(),
        method: DeliveryMethod::Courier,
        destination: "Auckland".to_owned(),
        customer_reference: None,
        notes: None,
    }
}

fn intent(quote: &Digest, key: &str) -> Command {
    Command::Order(OrderCommand::RecordIntent {
        quote: quote.clone(),
        idempotency_key: key.to_owned(),
        delivery: delivery(),
        evidence_level: EvidenceLevel::FinishedPartOnly,
    })
}

fn confirm(order: &Digest) -> Command {
    Command::Order(OrderCommand::Confirm {
        order: order.clone(),
    })
}

/// Sixty plates are 1,201 minutes on the mill: three days. Each expedite order
/// waits for the expedite work already queued, and goes ahead of the rest.
#[test]
fn each_expedite_order_waits_for_the_expedite_orders_before_it() {
    let shop = Shop::new();
    shop.confirmed("standard", 60, ServiceTier::Standard);
    let days: Vec<u64> = (0..5)
        .map(|n| {
            let confirmed = shop.confirmed(&format!("rush-{n}"), 60, ServiceTier::Expedite);
            confirmed.metadata["lead_time"]["production_business_days"]
                .as_u64()
                .unwrap()
        })
        .collect();
    // 1,201.8 minutes each at 480 a day: 2.5, 5.01, 7.5, 10.01 and 12.5 days.
    assert_eq!(days, [3, 6, 8, 11, 13]);
    shop.verify();
}

/// Two quotes given while the shop is quiet are both good: the first order
/// taken does not cost the other its days.
#[test]
fn a_small_order_ahead_leaves_other_quotes_their_days() {
    let shop = Shop::new();
    let orders: Vec<Digest> = ["first", "second"]
        .map(|tenant| {
            let quote = ok(shop.agent(tenant, submit("q", 1, ServiceTier::Standard)));
            digest(
                &ok(shop.agent(tenant, intent(&digest(&quote, "quote"), "o"))),
                "order",
            )
        })
        .into();
    for (tenant, order) in ["first", "second"].iter().zip(&orders) {
        let confirmed = ok(shop.staff(tenant, confirm(order)));
        assert_eq!(confirmed.metadata["lead_time"]["total_business_days"], 4);
    }
}

#[test]
fn a_quantity_no_shop_could_promise_is_refused_with_what_to_do() {
    let shop = Shop::new();
    for command in [preflight(PLATE, 1_000_001), {
        submit("huge", 1_000_001, ServiceTier::Standard)
    }] {
        let answer = refused(shop.agent("acme", command));
        assert!(
            answer.summary.contains("at most 1000000 parts"),
            "{answer:#?}"
        );
        assert!(answer.recovery_hint.unwrap().contains("handoff.request"));
    }
    // A million plates is 41,732 days on one mill.
    let answer = refused(shop.agent("acme", preflight(PLATE, 1_000_000)));
    assert!(answer.summary.contains("working days"), "{answer:#?}");
    assert_eq!(
        shop.hub
            .state(&TenantId::parse("acme").unwrap())
            .unwrap()
            .seq,
        0
    );
}
