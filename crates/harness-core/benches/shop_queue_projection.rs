//! Benchmark comparing 10, 50, and 200 tenants (including `trial-*` tenants)
//! for `Hub::shop_queue_snapshot` (warm & cold), `Command::GetCapabilities`,
//! and `Command::SubmitQuote`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use harness_core::geometry::{
    Feature, FeatureKind, GeometryInput, GeometryReport, GeometryWorker, Measurements,
};
use harness_core::hub::Clock;
use harness_core::shop::{
    CuttingTool, ExpediteOption, LeadTimeSchedule, MachineProfile, MaterialPrice, PriceBook,
    ServiceTier,
};
use harness_core::units::LengthUnit;
use harness_core::{ActorId, Command, Context, Hub, PartId, Role, TenantId};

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

fn open_hub(root: &Path, clock: Arc<AtomicU64>) -> Result<Hub, Box<dyn std::error::Error>> {
    Ok(Hub::with_clock(root, Box::new(FixedClock(clock)))
        .with_shop(TenantId::parse("shop")?)
        .with_geometry(Box::new(FakeGeometryWorker)))
}

fn setup_fixture(
    root: &Path,
    clock: Arc<AtomicU64>,
    tenant_count: usize,
) -> Result<(Hub, Context), Box<dyn std::error::Error>> {
    let hub = open_hub(root, clock)?;
    let shop_ctx = Context {
        tenant: TenantId::parse("shop")?,
        actor: ActorId::parse("mario")?,
        role: Role::Staff,
        run: None,
    };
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
    hub.try_execute(
        &shop_ctx,
        Command::DeclareMachineProfile { content: profile },
    )?;
    hub.try_execute(&shop_ctx, Command::DeclarePriceBook { content: book })?;

    let regular_count = tenant_count / 2;
    let trial_count = tenant_count - regular_count;
    for i in 0..regular_count {
        let ctx = Context {
            tenant: TenantId::parse(&format!("cust-{i:03}"))?,
            actor: ActorId::parse("agent")?,
            role: Role::Customer,
            run: None,
        };
        hub.try_execute(
            &ctx,
            Command::CreatePart {
                part: PartId::parse("part-a")?,
                name: "Part A".to_owned(),
            },
        )?;
    }
    for i in 0..trial_count {
        let ctx = Context {
            tenant: TenantId::parse(&format!("trial-{i:08x}"))?,
            actor: ActorId::parse("agent")?,
            role: Role::Customer,
            run: None,
        };
        hub.try_execute(
            &ctx,
            Command::CreatePart {
                part: PartId::parse("part-t")?,
                name: "Trial Part".to_owned(),
            },
        )?;
    }

    let buyer = Context {
        tenant: TenantId::parse("cust-000")?,
        actor: ActorId::parse("agent")?,
        role: Role::Customer,
        run: None,
    };
    // Initial startup scan & checkpoint.
    let _ = hub.shop_queue_snapshot()?;
    Ok((hub, buyer))
}

fn median_ms(samples: &mut [Duration]) -> f64 {
    samples.sort();
    let mid = samples.len() / 2;
    samples.get(mid).map_or(0.0, |d| d.as_secs_f64() * 1_000.0)
}

fn run_tier(tenant_count: usize) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let clock = Arc::new(AtomicU64::new(START_MS));
    let (hub, buyer) = setup_fixture(dir.path(), Arc::clone(&clock), tenant_count)?;

    let scans_before = hub.tenant_scan_count();

    // Warm Hub::shop_queue_snapshot
    let mut warm_snapshot = Vec::with_capacity(200);
    for _ in 0..200 {
        let start = Instant::now();
        let _ = hub.shop_queue_snapshot()?;
        warm_snapshot.push(start.elapsed());
    }

    // Warm Command::GetCapabilities
    let public_ctx = Context {
        tenant: TenantId::parse("shop")?,
        actor: ActorId::parse("public")?,
        role: Role::Customer,
        run: None,
    };
    let mut warm_caps = Vec::with_capacity(100);
    for _ in 0..100 {
        let start = Instant::now();
        let res = hub.try_execute(&public_ctx, Command::GetCapabilities)?;
        if !res.ok {
            return Err(format!("GetCapabilities failed: {}", res.summary).into());
        }
        warm_caps.push(start.elapsed());
    }

    // Steady-state Command::SubmitQuote
    let mut submit_quote = Vec::with_capacity(20);
    for i in 0..20 {
        let start = Instant::now();
        let res = hub.try_execute(
            &buyer,
            Command::SubmitQuote {
                idempotency_key: format!("bench-submit-{i}"),
                part: PartId::parse("plate")?,
                name: Some("Plate".to_owned()),
                bytes: FAKE_STEP.to_vec(),
                media_type: "model/step".to_owned(),
                file_name: Some("plate.step".to_owned()),
                material: AL.to_owned(),
                quantity: 5,
                declared_unit: None,
                service_tier: Some(ServiceTier::Standard),
            },
        )?;
        if !res.ok {
            return Err(format!("SubmitQuote failed: {}", res.summary).into());
        }
        submit_quote.push(start.elapsed());
    }

    let steady_scans = hub.tenant_scan_count().saturating_sub(scans_before);

    // Cold Hub::shop_queue_snapshot (fresh Hub::open after startup checkpoint)
    let mut cold_snapshot = Vec::with_capacity(20);
    let mut cold_scans = 0u64;
    for _ in 0..20 {
        let cold_hub = open_hub(dir.path(), Arc::clone(&clock))?;
        let start = Instant::now();
        let _ = cold_hub.shop_queue_snapshot()?;
        cold_snapshot.push(start.elapsed());
        cold_scans = cold_scans.saturating_add(cold_hub.tenant_scan_count());
    }

    println!(
        "| {tenant_count:>7} | {:>10.3} ms | {:>10.3} ms | {:>10.3} ms | {:>10.3} ms | {:>12} |",
        median_ms(&mut warm_snapshot),
        median_ms(&mut cold_snapshot),
        median_ms(&mut warm_caps),
        median_ms(&mut submit_quote),
        steady_scans + cold_scans,
    );

    if steady_scans != 0 || cold_scans != 0 {
        return Err(format!(
            "expected 0 steady-state/cold scans at {tenant_count} tenants, got steady={steady_scans}, cold={cold_scans}"
        )
        .into());
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("| Tenants | Warm Snap  | Cold Snap  | GetCaps    | SubmitQuote | Full Scans   |");
    println!("|--------:|-----------:|-----------:|-----------:|------------:|-------------:|");
    for count in [10, 50, 200] {
        run_tier(count)?;
    }
    Ok(())
}
