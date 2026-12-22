//! Phase 2 through the hub with the real geometry worker and a controlled clock.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use harness_core::hub::Clock;
use harness_core::requirement::{QuestionContent, RequirementContent, RequirementKind, Source};
use harness_core::shop::{CuttingTool, MachineProfile, MaterialPrice, PriceBook};
use harness_core::{
    ActorId, Command, Context, Digest, Hub, LengthUnit, PartId, Role, TenantId, ToolResult,
};
use harness_geometry::LocalGeometryWorker;
use serde_json::json;

const START: u64 = 1_795_000_000_000;
const DAY_MS: u64 = 86_400_000;
const AL: &str = "6061-T6";
const STEEL: &str = "Steel";
const PLATE: &[u8] = include_bytes!("fixtures/plate_with_hole.step");
const MESH: &[u8] = include_bytes!("fixtures/plate_with_hole.stl");
const BLIND: &[u8] = include_bytes!("fixtures/blind_hole.step");

struct ControlledClock(Arc<AtomicU64>);

impl Clock for ControlledClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

struct UpdatingShopClock {
    writer: Hub,
    books: Mutex<VecDeque<PriceBook>>,
}

impl Clock for UpdatingShopClock {
    fn now_ms(&self) -> u64 {
        if let Some(book) = self.books.lock().unwrap().pop_front() {
            declare_book(&self.writer, book);
        }
        START
    }
}

fn hub_with_price_changes(root: &Path, setup_cents: &[u64]) -> Hub {
    let books = setup_cents
        .iter()
        .map(|&setup_cents| PriceBook {
            setup_cents,
            ..book()
        })
        .collect();
    Hub::with_clock(
        root,
        Box::new(UpdatingShopClock {
            writer: hub(root, Arc::new(AtomicU64::new(START))),
            books: Mutex::new(books),
        }),
    )
    .with_shop(shop().tenant)
}

fn context(tenant: &str, role: Role) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse("tester").unwrap(),
        role,
        run: None,
    }
}

fn shop() -> Context {
    context("shop", Role::Staff)
}

fn customer() -> Context {
    context("buyer", Role::Customer)
}

fn hub(root: &Path, clock: Arc<AtomicU64>) -> Hub {
    Hub::with_clock(root, Box::new(ControlledClock(clock)))
        .with_geometry(Box::new(LocalGeometryWorker))
        .with_shop(shop().tenant)
}

fn profile(name: &str, travel_mm: [f64; 3], diameter_mm: f64, reach_mm: f64) -> MachineProfile {
    MachineProfile {
        name: name.to_owned(),
        travel_mm,
        materials: BTreeSet::from([AL.to_owned()]),
        tools: vec![CuttingTool {
            diameter_mm,
            reach_mm,
        }],
        min_wall_thickness_mm: None,
        min_floor_thickness_mm: None,
        max_thin_aspect_ratio: None,
        setup_id: None,
    }
}

fn mill(diameter_mm: f64, reach_mm: f64) -> MachineProfile {
    profile("mill", [120.0, 80.0, 50.0], diameter_mm, reach_mm)
}

fn book() -> PriceBook {
    PriceBook {
        materials: BTreeMap::from([
            (
                AL.to_owned(),
                MaterialPrice {
                    density_kg_m3: 2700.0,
                    price_per_kg_cents: 1000,
                    removal_rate_mm3_min: 5000.0,
                },
            ),
            (
                STEEL.to_owned(),
                MaterialPrice {
                    density_kg_m3: 7800.0,
                    price_per_kg_cents: 2000,
                    removal_rate_mm3_min: 5000.0,
                },
            ),
        ]),
        machine_rate_cents_per_hour: BTreeMap::from([
            ("mill".to_owned(), 6000),
            ("compact".to_owned(), 5000),
            ("costly".to_owned(), 8000),
        ]),
        setup_cents: 250,
        per_hole_minutes: 0.25,
        stock_allowance_mm_per_side: 1.0,
        gst_basis_points: 1500,
        validity_days: 2,
        lead_time: None,
        physics_pricing: None,
    }
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{result:#?}");
    result
}

fn refused(result: ToolResult, hint: &str) {
    assert!(!result.ok, "{result:#?}");
    assert!(
        result.recovery_hint.as_deref().unwrap().contains(hint),
        "{result:#?}"
    );
}

fn id(result: &ToolResult, key: &str) -> Digest {
    Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
}

fn declare(hub: &Hub, content: MachineProfile) -> Digest {
    id(
        &ok(hub.execute(&shop(), Command::DeclareMachineProfile { content })),
        "profile",
    )
}

fn declare_book(hub: &Hub, content: PriceBook) -> Digest {
    id(
        &ok(hub.execute(&shop(), Command::DeclarePriceBook { content })),
        "price_book",
    )
}

fn part(hub: &Hub, name: &str) -> PartId {
    let part = PartId::parse(name).unwrap();
    ok(hub.execute(
        &customer(),
        Command::CreatePart {
            part: part.clone(),
            name: name.to_owned(),
        },
    ));
    part
}

fn attach(hub: &Hub, bytes: &[u8], media_type: &str) -> Digest {
    ok(hub.execute(
        &customer(),
        Command::AddArtifact {
            bytes: bytes.to_vec(),
            media_type: media_type.to_owned(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone()
}

fn revision(
    hub: &Hub,
    part: &PartId,
    parent: Option<Digest>,
    bytes: &[u8],
    material: &str,
) -> Digest {
    let step = attach(hub, bytes, "model/step");
    let mesh = attach(hub, MESH, "model/stl");
    id(
        &ok(hub.execute(
            &customer(),
            Command::CreateRevision {
                part: part.clone(),
                parent,
                artifacts: BTreeMap::from([
                    ("geometry".to_owned(), step),
                    ("mesh".to_owned(), mesh),
                ]),
                material: Some(material.to_owned()),
                quantity: Some(2),
                units: BTreeMap::from([("mesh".to_owned(), LengthUnit::Millimetre)]),
            },
        )),
        "revision",
    )
}

fn inspect(hub: &Hub, revision: &Digest) -> Digest {
    let result = ok(hub.execute(
        &customer(),
        Command::InspectGeometry {
            revision: revision.clone(),
            role: "geometry".to_owned(),
            cross_check: None,
        },
    ));
    assert_eq!(result.metadata["passed"], true);
    id(&result, "evidence")
}

fn dfm(hub: &Hub, revision: &Digest) -> ToolResult {
    hub.execute(
        &customer(),
        Command::CheckDfm {
            revision: revision.clone(),
        },
    )
}

fn source(text: &str) -> Source {
    Source::Stated {
        by: customer().actor,
        text: text.to_owned(),
    }
}

fn material_requirement(hub: &Hub, part: &PartId, spec: &str) -> Digest {
    id(
        &ok(hub.execute(
            &customer(),
            Command::AddRequirement {
                content: RequirementContent {
                    part: part.clone(),
                    feature: None,
                    requirement: RequirementKind::Material {
                        spec: spec.to_owned(),
                    },
                    source: source(spec),
                },
            },
        )),
        "requirement",
    )
}

fn requirements(hub: &Hub, part: &PartId, revision: &Digest) {
    let requirement = material_requirement(hub, part, AL);
    ok(hub.execute(
        &context("buyer", Role::Staff),
        Command::ConfirmRequirement {
            requirement,
            feature: None,
        },
    ));
    let result = ok(hub.execute(
        &customer(),
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    assert_eq!(result.metadata["passed"], true, "{result:#?}");
}

fn request_quote(hub: &Hub, revision: &Digest, quantity: Option<u32>) -> ToolResult {
    hub.execute(
        &customer(),
        Command::RequestQuote {
            revision: revision.clone(),
            quantity,
            service_tier: None,
        },
    )
}

fn get_quote(hub: &Hub, quote: &Digest) -> ToolResult {
    hub.execute(
        &customer(),
        Command::GetQuote {
            quote: quote.clone(),
        },
    )
}

#[test]
fn customer_reads_shop_changes_committed_by_another_hub() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let reader = hub(dir.path(), Arc::clone(&clock));
    let writer = hub(dir.path(), clock);
    assert_eq!(
        ok(reader.execute(&customer(), Command::GetCapabilities)).metadata["profiles"],
        json!([])
    );
    declare(&writer, mill(20.0, 5.0));
    let first = ok(reader.execute(&customer(), Command::GetCapabilities));
    assert_eq!(
        first.metadata["profiles"][0]["tools"][0]["diameter_mm"],
        20.0
    );
    declare(&writer, mill(10.0, 5.0));
    let updated = ok(reader.execute(&customer(), Command::GetCapabilities));
    assert_eq!(
        updated.metadata["profiles"][0]["tools"][0]["diameter_mm"],
        10.0
    );
}

#[test]
fn declarations_are_validated_staff_only_and_isolated_in_shop() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    let empty = ok(h.execute(&customer(), Command::GetCapabilities));
    assert_eq!(empty.metadata["profiles"], json!([]));
    assert_eq!(empty.metadata["materials"], json!([]));
    refused(
        h.execute(
            &context("shop", Role::Customer),
            Command::DeclareMachineProfile {
                content: mill(20.0, 5.0),
            },
        ),
        "authorised shop staff",
    );
    refused(
        h.execute(&customer(), Command::DeclarePriceBook { content: book() }),
        "authorised shop staff",
    );
    refused(
        h.execute(
            &context("buyer", Role::Staff),
            Command::DeclarePriceBook { content: book() },
        ),
        "shop tenant",
    );
    assert!(
        !h.execute(
            &shop(),
            Command::DeclareMachineProfile {
                content: mill(0.0, 5.0)
            }
        )
        .ok
    );
    assert!(
        !h.execute(
            &shop(),
            Command::DeclarePriceBook {
                content: PriceBook {
                    gst_basis_points: 10_001,
                    ..book()
                }
            }
        )
        .ok
    );
    let oversized = h.execute(
        &shop(),
        Command::DeclareMachineProfile {
            content: MachineProfile {
                name: "m".repeat(harness_core::state::MAX_FIELD_LEN + 1),
                ..mill(20.0, 5.0)
            },
        },
    );
    assert!(!oversized.ok);
    assert!(oversized.summary.contains("machine profile name"));
    assert_eq!(h.state(&shop().tenant).unwrap().seq, 0);
    let hash = declare(&h, mill(20.0, 5.0));
    let prices = declare_book(&h, book());
    let capabilities = ok(h.execute(&customer(), Command::GetCapabilities));
    assert_eq!(capabilities.metadata["materials"], json!([AL]));
    assert_eq!(
        capabilities.metadata["profiles"][0]["tools"][0]["diameter_mm"],
        20.0
    );
    assert_eq!(
        h.state(&shop().tenant).unwrap().machine_profiles["mill"],
        hash
    );
    assert_eq!(
        h.state(&shop().tenant).unwrap().price_book,
        Some(prices.clone())
    );
    assert!(h.artifact(&customer().tenant, &hash).is_err());
    assert!(h.artifact(&customer().tenant, &prices).is_err());
    assert_eq!(h.state(&customer().tenant).unwrap().seq, 0);
}

#[test]
fn dfm_reports_hole_diameter_blind_depth_and_stock_travel() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    let plate = revision(&h, &part(&h, "plate"), None, PLATE, AL);
    refused(
        dfm(&Hub::open(dir.path()), &plate),
        "configure the shop tenant",
    );
    refused(dfm(&h, &plate), "declare_machine_profile");
    let old = declare(&h, mill(21.0, 5.0));
    let compact = declare(&h, profile("compact", [101.0, 80.0, 50.0], 20.0, 5.0));
    declare_book(&h, book());
    refused(dfm(&h, &plate), "inspect_geometry");
    let inspection = inspect(&h, &plate);
    let blocked = ok(dfm(&h, &plate));
    assert_eq!(blocked.metadata["passed"], false);
    let report = &blocked.metadata["report"];
    assert_eq!(report["inspection"], inspection.as_str());
    let hole = &report["profiles"]["mill"]["findings"][0];
    assert_eq!(hole["issue"]["kind"], "hole_diameter");
    assert_eq!(hole["severity"], "blocking");
    assert!(hole["location"].as_str().unwrap().starts_with("hole"));
    assert!(hole["reason"].as_str().unwrap().contains("21.000 mm"));
    let travel = &report["profiles"]["compact"]["findings"][0];
    assert_eq!(travel["issue"]["kind"], "travel");
    assert!(travel["reason"].as_str().unwrap().contains("102.000 mm"));
    let options = ok(h.execute(
        &customer(),
        Command::ProposeOptions {
            revision: plate.clone(),
        },
    ));
    let hole_option = &options.metadata["options"][1];
    assert_eq!(
        hole_option["change"],
        json!({"kind": "hole", "diameter_mm": 21.0, "depth_mm": 10.0})
    );
    assert_eq!(hole_option["remaining_findings"], json!([]));
    let updated = declare(&h, mill(20.0, 5.0));
    assert_ne!(old, updated);
    let pass = ok(dfm(&h, &plate));
    assert_eq!(pass.metadata["capable_profiles"], json!(["mill"]));
    assert_eq!(
        pass.metadata["report"]["profiles"]["mill"]["profile"],
        updated.as_str()
    );
    assert_eq!(
        pass.metadata["report"]["profiles"]["compact"]["profile"],
        compact.as_str()
    );
    assert_ne!(blocked.metadata["evidence"], pass.metadata["evidence"]);
    assert!(h.artifact(&shop().tenant, &old).is_ok());

    let blind = revision(&h, &part(&h, "blind"), None, BLIND, AL);
    inspect(&h, &blind);
    declare(&h, mill(10.0, 10.0));
    let depth = ok(dfm(&h, &blind));
    assert_eq!(depth.metadata["passed"], false);
    let hole = &depth.metadata["report"]["profiles"]["mill"]["findings"][0];
    assert_eq!(hole["issue"]["kind"], "hole_reach");
    assert!(hole["reason"]
        .as_str()
        .unwrap()
        .contains("15.000 mm of reach"));
    declare(&h, mill(10.0, 15.0));
    assert_eq!(
        ok(dfm(&h, &blind)).metadata["capable_profiles"],
        json!(["mill"])
    );
}

#[test]
fn quote_replans_if_the_price_book_changes_and_requires_fresh_dfm() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    declare(&h, mill(20.0, 5.0));
    declare_book(&h, book());
    let part = part(&h, "plate");
    let rev = revision(&h, &part, None, PLATE, AL);
    inspect(&h, &rev);
    requirements(&h, &part, &rev);
    ok(dfm(&h, &rev));
    let before = h.state(&customer().tenant).unwrap().seq;

    let racing = hub_with_price_changes(dir.path(), &[350]);
    refused(request_quote(&racing, &rev, None), "check_dfm");
    assert_eq!(h.state(&customer().tenant).unwrap().seq, before);
    assert!(h.state(&customer().tenant).unwrap().quotes.is_empty());

    ok(dfm(&h, &rev));
    let quote = ok(request_quote(&h, &rev, None));
    assert_eq!(
        quote.metadata["record"]["price"]["setup"]["ex_gst_cents"],
        350
    );
    assert_eq!(quote.metadata["status"], "valid");
}

#[test]
fn dfm_replans_once_and_refuses_if_the_shop_changes_again() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    declare(&h, mill(20.0, 5.0));
    declare_book(&h, book());
    let part = part(&h, "plate");
    let rev = revision(&h, &part, None, PLATE, AL);
    inspect(&h, &rev);

    let racing = hub_with_price_changes(dir.path(), &[350]);
    let result = ok(dfm(&racing, &rev));
    let current = h.state(&shop().tenant).unwrap().price_book.unwrap();
    assert_eq!(result.metadata["report"]["price_book"], current.as_str());

    let before = h.state(&customer().tenant).unwrap().seq;
    let racing = hub_with_price_changes(dir.path(), &[450, 550]);
    refused(
        dfm(&racing, &rev),
        "Retry the command against the current shop declarations",
    );
    assert_eq!(h.state(&customer().tenant).unwrap().seq, before);
    let result = ok(dfm(&h, &rev));
    let current = h.state(&shop().tenant).unwrap().price_book.unwrap();
    assert_eq!(result.metadata["report"]["price_book"], current.as_str());
}

#[test]
fn quote_prices_matches_hand_math_and_versions_expire_or_void() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let h = hub(dir.path(), Arc::clone(&clock));
    let machine = declare(&h, mill(20.0, 5.0));
    declare(&h, profile("costly", [120.0, 80.0, 50.0], 20.0, 5.0));
    let price_book = declare_book(&h, book());
    let part = part(&h, "plate");
    let original = revision(&h, &part, None, PLATE, AL);
    inspect(&h, &original);
    refused(request_quote(&h, &original, None), "check_dfm");
    let req = material_requirement(&h, &part, AL);
    refused(request_quote(&h, &original, None), "check_requirements");
    ok(h.execute(
        &context("buyer", Role::Staff),
        Command::ConfirmRequirement {
            requirement: req,
            feature: None,
        },
    ));
    let checked = ok(h.execute(
        &customer(),
        Command::CheckRequirements {
            revision: original.clone(),
        },
    ));
    assert_eq!(checked.metadata["passed"], true, "{checked:#?}");
    refused(request_quote(&h, &original, None), "check_dfm");
    let dfm = id(&ok(dfm(&h, &original)), "evidence");
    refused(request_quote(&h, &original, Some(0)), "positive quantity");
    let priced = ok(request_quote(&h, &original, None));
    let quote = id(&priced, "quote");
    let record = &priced.metadata["record"];
    assert_eq!(record["revision"], original.as_str());
    assert_eq!(record["profile"], machine.as_str());
    assert_eq!(record["price_book"], price_book.as_str());
    assert_eq!(record["dfm_evidence"], dfm.as_str());
    assert_eq!(record["created_at_ms"], START);
    assert_eq!(record["expires_at_ms"], START + 2 * DAY_MS);
    assert_eq!(record["open_questions"], json!([]));
    // 75,888 mm³ stock; 2700 kg/m³ at 1000 cents/kg = 204.8976 cents.
    // 60,000 - 1000π mm³ part; (15,888 + 1000π)/5000 + .25 minutes,
    // at 6000 cents/hour = 405.592 cents. 250 + 2*(205 + 406) = 1472.
    let price = &record["price"];
    assert_eq!(price["currency"], "NZD");
    assert_eq!(price["setup"]["ex_gst_cents"], 250);
    assert_eq!(price["material"]["ex_gst_cents"], 410);
    assert_eq!(price["machining"]["ex_gst_cents"], 812);
    assert_eq!(price["per_part"]["ex_gst_cents"], 611);
    assert_eq!(
        price["total"],
        json!({"ex_gst_cents": 1472, "gst_cents": 221, "incl_gst_cents": 1693})
    );
    for field in ["ex_gst_cents", "gst_cents", "incl_gst_cents"] {
        let sum = ["setup", "material", "machining"]
            .iter()
            .map(|line| price[line][field].as_i64().unwrap())
            .sum::<i64>();
        assert_eq!(price["total"][field], sum);
    }
    let larger = id(&ok(request_quote(&h, &original, Some(3))), "quote");
    let compared = ok(h.execute(
        &customer(),
        Command::CompareQuotes {
            a: quote.clone(),
            b: larger,
        },
    ));
    assert_eq!(compared.metadata["deltas"]["setup"]["ex_gst_cents"], 0);
    assert_eq!(compared.metadata["deltas"]["total"]["ex_gst_cents"], 611);
    assert!(
        !h.execute(
            &context("another-buyer", Role::Customer),
            Command::GetQuote {
                quote: quote.clone()
            }
        )
        .ok
    );
    assert_eq!(
        h.verify(&customer().tenant).unwrap(),
        h.state(&customer().tenant).unwrap()
    );
    assert_eq!(
        h.verify(&shop().tenant).unwrap(),
        h.state(&shop().tenant).unwrap()
    );
    let h = hub(dir.path(), Arc::clone(&clock));
    assert_eq!(ok(get_quote(&h, &quote)).metadata["status"], "valid");
    clock.store(START + 2 * DAY_MS, Ordering::Relaxed);
    assert_eq!(ok(get_quote(&h, &quote)).metadata["status"], "expired");
    clock.store(START, Ordering::Relaxed);
    declare(&h, mill(19.0, 5.0));
    assert_eq!(ok(get_quote(&h, &quote)).metadata["status"], "void");
    refused(request_quote(&h, &original, None), "check_dfm");
    declare(&h, mill(20.0, 5.0));
    declare_book(
        &h,
        PriceBook {
            setup_cents: 251,
            ..book()
        },
    );
    assert_eq!(ok(get_quote(&h, &quote)).metadata["status"], "void");
    declare_book(&h, book());
    assert_eq!(ok(get_quote(&h, &quote)).metadata["status"], "valid");
    revision(&h, &part, Some(original.clone()), PLATE, AL);
    assert_eq!(ok(get_quote(&h, &quote)).metadata["status"], "void");
    refused(request_quote(&h, &original, None), "latest revision");
}

#[test]
fn switching_profiles_prices_the_named_machine_not_the_cheapest() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    declare(&h, mill(20.0, 5.0));
    declare(&h, profile("costly", [120.0, 80.0, 50.0], 20.0, 5.0));
    declare(&h, profile("compact", [90.0, 80.0, 50.0], 20.0, 5.0));
    declare_book(&h, book());
    let part = part(&h, "plate");
    let revision = revision(&h, &part, None, PLATE, AL);
    inspect(&h, &revision);
    let propose = || {
        assert_eq!(ok(dfm(&h, &revision)).metadata["passed"], true);
        ok(h.execute(
            &customer(),
            Command::ProposeOptions {
                revision: revision.clone(),
            },
        ))
    };
    let proposed = propose();
    let option = &proposed.metadata["options"][0];
    assert_eq!(
        option["change"],
        json!({"kind": "profile", "profile": "costly"})
    );
    assert_eq!(option["before_profile"], "mill");
    assert_eq!(option["after_profile"], "costly");
    // Two parts at 541 cents machining each, not the cheaper mill's 406.
    assert_eq!(option["after"]["machining"]["ex_gst_cents"], 1082);

    let mut unpriced = book();
    unpriced.machine_rate_cents_per_hour.remove("costly");
    declare_book(&h, unpriced);
    let proposed = propose();
    let option = &proposed.metadata["options"][0];
    assert_eq!(option["after"], json!(null));
    assert!(option["estimate_limits"]
        .to_string()
        .contains("hourly rate for profile costly"));
}

#[test]
fn unpriced_capable_profiles_do_not_prevent_quotes_or_estimates() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    declare(&h, mill(20.0, 5.0));
    declare(&h, profile("aaa-unpriced", [120.0, 80.0, 50.0], 20.0, 5.0));
    declare_book(&h, book());
    let part = part(&h, "plate");
    let original = revision(&h, &part, None, PLATE, STEEL);
    inspect(&h, &original);
    assert_eq!(ok(dfm(&h, &original)).metadata["passed"], false);
    let proposed = ok(h.execute(
        &customer(),
        Command::ProposeOptions {
            revision: original.clone(),
        },
    ));
    let option = proposed.metadata["options"]
        .as_array()
        .unwrap()
        .iter()
        .find(|option| option["profile"] == "mill")
        .unwrap();
    assert_eq!(option["after_profile"], "mill");
    assert!(option["estimate_limits"]
        .to_string()
        .contains("aaa-unpriced"));

    let fixed = revision(&h, &part, Some(original), PLATE, AL);
    inspect(&h, &fixed);
    requirements(&h, &part, &fixed);
    assert_eq!(ok(dfm(&h, &fixed)).metadata["passed"], true);
    let quote = ok(request_quote(&h, &fixed, None));
    assert_eq!(quote.metadata["record"]["profile_name"], "mill");
    assert!(quote.metadata["record"]["assumptions"]
        .to_string()
        .contains("aaa-unpriced"));
    let mut unpriced = book();
    unpriced.machine_rate_cents_per_hour.remove("mill");
    declare_book(&h, unpriced);
    assert_eq!(ok(dfm(&h, &fixed)).metadata["passed"], true);
    let result = request_quote(&h, &fixed, None);
    assert!(result
        .findings
        .iter()
        .any(|finding| finding.contains("aaa-unpriced")));
    refused(result, "declare an hourly rate");
}

#[test]
fn options_estimate_matches_quote_after_revising_the_material() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    declare(&h, mill(20.0, 5.0));
    declare_book(&h, book());
    let part = part(&h, "plate");
    let original = revision(&h, &part, None, PLATE, STEEL);
    inspect(&h, &original);
    let options = |revision: &Digest| {
        h.execute(
            &customer(),
            Command::ProposeOptions {
                revision: revision.clone(),
            },
        )
    };
    refused(options(&original), "check_dfm");
    assert_eq!(ok(dfm(&h, &original)).metadata["passed"], false);
    let before = h.state(&customer().tenant).unwrap();
    let proposal = ok(options(&original));
    assert_eq!(h.state(&customer().tenant).unwrap(), before);
    let proposals = proposal.metadata["options"].as_array().unwrap();
    assert_eq!(proposals.len(), 1);
    let option = &proposals[0];
    assert_eq!(
        option["change"],
        json!({ "kind": "material", "material": AL })
    );
    assert_eq!(option["remaining_findings"], json!([]));
    assert_eq!(option["before"]["total"]["ex_gst_cents"], 3430); // 250 + 2*(1184 + 406)
    assert_eq!(option["deltas"]["total"]["ex_gst_cents"], -1958);
    let fixed = revision(&h, &part, Some(original), PLATE, AL);
    inspect(&h, &fixed);
    requirements(&h, &part, &fixed);
    assert_eq!(ok(dfm(&h, &fixed)).metadata["passed"], true);
    let quote = ok(request_quote(&h, &fixed, None));
    assert_eq!(option["after"], quote.metadata["record"]["price"]);
    assert_eq!(ok(options(&fixed)).metadata["options"], json!([]));
}

#[test]
fn quote_refuses_new_requirements_questions_and_stale_inspections() {
    let dir = tempfile::tempdir().unwrap();
    let h = hub(dir.path(), Arc::new(AtomicU64::new(START)));
    declare(&h, mill(20.0, 5.0));
    declare_book(&h, book());
    let part = part(&h, "plate");
    let original = revision(&h, &part, None, PLATE, AL);
    let first = inspect(&h, &original);
    requirements(&h, &part, &original);
    ok(dfm(&h, &original));
    let question = id(
        &ok(h.execute(
            &customer(),
            Command::RaiseQuestion {
                content: QuestionContent {
                    part: part.clone(),
                    text: "Confirm use?".to_owned(),
                    source: source("Confirm use?"),
                },
            },
        )),
        "question",
    );
    refused(
        request_quote(&h, &original, None),
        "Answer the open questions",
    );
    ok(h.execute(
        &customer(),
        Command::AnswerQuestion {
            question,
            answer: "Confirmed.".to_owned(),
        },
    ));
    let mesh_inspection = ok(h.execute(
        &customer(),
        Command::InspectGeometry {
            revision: original.clone(),
            role: "mesh".to_owned(),
            cross_check: None,
        },
    ));
    // An inspection of another file does not take the place of the one of the
    // part's own file, which was not read again.
    assert_eq!(mesh_inspection.metadata["passed"], true);
    ok(request_quote(&h, &original, None));
    assert_eq!(inspect(&h, &original), first);
    ok(request_quote(&h, &original, None));
    material_requirement(&h, &part, STEEL);
    refused(request_quote(&h, &original, None), "check_requirements");
}

#[test]
fn a_made_line_is_costed_from_a_valid_quote_for_exactly_the_quantity_needed() {
    use harness_core::gate::{GateCommand, Level};
    use harness_core::product::ProductCommand;
    use harness_core::sourcing::SourcingCommand;
    use harness_core::ProductId;

    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let h = hub(dir.path(), Arc::clone(&clock));
    declare(&h, mill(20.0, 5.0));
    declare_book(&h, book());
    let part = part(&h, "plate");
    let plate = revision(&h, &part, None, PLATE, AL);
    inspect(&h, &plate);
    requirements(&h, &part, &plate);
    ok(dfm(&h, &plate));
    let quote = id(&ok(request_quote(&h, &plate, Some(2))), "quote");

    let staff = context("buyer", Role::Staff);
    let product = |command| h.execute(&staff, Command::Product(command));
    ok(product(ProductCommand::Sourcing(
        SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({
                "offer_validity_days": 30,
                "gst_basis_points": 1500,
                "approvers": ["tester"]
            }))
            .unwrap(),
        },
    )));
    ok(product(ProductCommand::Create {
        product: ProductId::parse("pair").unwrap(),
        name: "Pair of plates".into(),
    }));
    let recorded = ok(product(ProductCommand::Revise {
        change: None,
        product: ProductId::parse("pair").unwrap(),
        parent: None,
        lines: serde_json::from_value(json!([{
            "designator": "A1",
            "item": { "part_revision": plate },
            "quantity": { "value": 2, "unit": "each" },
            "route": "make"
        }]))
        .unwrap(),
    }));
    let pair = id(&recorded, "product_revision");
    let cost = || {
        ok(product(ProductCommand::Sourcing(SourcingCommand::RollUp {
            revision: pair.clone(),
            quantities: vec![1, 2],
        })))
    };

    // One pair needs two plates: the quote for two, 1472 + 221 GST = 1693.
    let costed = cost();
    let one = &costed.metadata["builds"][0];
    assert_eq!(one["lines"][0]["basis"], "quoted");
    assert_eq!(one["lines"][0]["source"]["quote"], quote.as_str());
    assert_eq!(
        one["priced_to_buy"],
        json!({"ex_gst_cents": 1472, "gst_cents": 221, "incl_gst_cents": 1693})
    );
    assert_eq!(one["complete"], true);
    assert_eq!(costed.metadata["bound_to"]["quotes"], json!([quote]));
    // Two pairs need four plates, and no quote for four exists. Nothing is scaled up.
    let two = &costed.metadata["builds"][1];
    assert_eq!(two["lines"][0]["basis"], "none");
    assert!(two["lines"][0]["missing"]
        .as_str()
        .unwrap()
        .contains("--quantity 4"));
    assert_eq!(two["complete"], false);
    assert_eq!(costed.metadata["complete"], false);

    // The production gate holds a made line to the part pipeline's own gates:
    // here each was passed by the real geometry worker, and the quote is valid.
    // Only the earlier levels are missing.
    let production = || {
        ok(product(ProductCommand::Gate(GateCommand::Check {
            revision: pair.clone(),
            level: Level::Production,
        })))
    };
    let keys = |result: &ToolResult, which: &str| -> BTreeSet<String> {
        result.metadata[which]
            .as_array()
            .unwrap()
            .iter()
            .map(|condition| condition["key"].as_str().unwrap().to_owned())
            .collect()
    };
    let checked = production();
    assert_eq!(
        keys(&checked, "missing"),
        BTreeSet::from(["level:pilot:not_passed".to_owned()])
    );
    let met = keys(&checked, "met");
    for check in [
        "geometry.inspect",
        "dfm.check",
        "requirements.check",
        "quote",
    ] {
        assert!(met.contains(&format!("part:{plate}:{check}")), "{met:?}");
    }
    assert_eq!(checked.metadata["basis"]["quotes"], json!([quote]));

    // A newer revision of the part: the quote is void for the shop's
    // customer, but the product line pins the exact revision it was quoted
    // for, so the roll-up and the gate still use it.
    revision(&h, &part, Some(plate.clone()), PLATE, STEEL);
    assert_eq!(get_quote(&h, &quote).metadata["status"], "void");
    let costed = cost();
    assert_eq!(costed.metadata["builds"][0]["lines"][0]["basis"], "quoted");
    assert_eq!(costed.metadata["bound_to"]["quotes"], json!([quote]));
    assert!(keys(&production(), "met").contains(&format!("part:{plate}:quote")));
    // The quantity with no quote cannot be quoted again for a superseded
    // revision, and the roll-up says what to do instead.
    let four = costed.metadata["builds"][1]["lines"][0]["missing"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        four.contains("superseded") && four.contains("product.update"),
        "{four}"
    );

    // An expired quote prices nothing, and the made part has no valid quote.
    clock.store(START + 2 * DAY_MS, Ordering::Relaxed);
    assert_eq!(cost().metadata["builds"][0]["lines"][0]["basis"], "none");
    let expired = production();
    let no_quote = expired.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == format!("part:{plate}:no_quote"))
        .unwrap_or_else(|| panic!("no no_quote in {expired:#?}"))
        .clone();
    let text = no_quote["text"].as_str().unwrap();
    assert!(
        text.contains("superseded") && text.contains("product.update"),
        "{text}"
    );
}

#[test]
fn production_lets_a_named_person_accept_part_requirements_the_hub_cannot_check() {
    use harness_core::gate::{GateCommand, Level};
    use harness_core::product::ProductCommand;
    use harness_core::sourcing::SourcingCommand;
    use harness_core::ProductId;

    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let h = hub(dir.path(), Arc::clone(&clock));
    let part = part(&h, "plate");
    let plate = revision(&h, &part, None, PLATE, AL);
    inspect(&h, &plate);
    requirements(&h, &part, &plate);
    // A thread the geometry does not carry: the hub can never check it.
    let thread = id(
        &ok(h.execute(
            &customer(),
            Command::AddRequirement {
                content: RequirementContent {
                    part: part.clone(),
                    feature: None,
                    requirement: RequirementKind::Thread {
                        designation: "M4".into(),
                    },
                    source: source("M4 thread"),
                },
            },
        )),
        "requirement",
    );
    // Only staff may confirm a requirement (main's hub refuses a customer).
    ok(h.execute(
        &context("buyer", Role::Staff),
        Command::ConfirmRequirement {
            requirement: thread,
            feature: None,
        },
    ));
    let checked = ok(h.execute(
        &customer(),
        Command::CheckRequirements {
            revision: plate.clone(),
        },
    ));
    assert_eq!(checked.metadata["passed"], false);

    let staff = context("buyer", Role::Staff);
    let product = |command| h.execute(&staff, Command::Product(command));
    ok(product(ProductCommand::Sourcing(
        SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({
                "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["tester"]
            }))
            .unwrap(),
        },
    )));
    ok(product(ProductCommand::Create {
        product: ProductId::parse("pair").unwrap(),
        name: "Pair of plates".into(),
    }));
    let pair = id(
        &ok(product(ProductCommand::Revise {
            change: None,
            product: ProductId::parse("pair").unwrap(),
            parent: None,
            lines: serde_json::from_value(json!([{
                "designator": "A1", "item": { "part_revision": plate },
                "quantity": { "value": 2, "unit": "each" }, "route": "make"
            }]))
            .unwrap(),
        })),
        "product_revision",
    );
    let production = || {
        ok(product(ProductCommand::Gate(GateCommand::Check {
            revision: pair.clone(),
            level: Level::Production,
        })))
    };
    let key = format!("part:{plate}:unchecked");
    let checked = production();
    let found = checked.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .find(|condition| condition["key"] == key)
        .unwrap_or_else(|| panic!("no {key} in {checked:#?}"))
        .clone();
    assert_eq!(found["acceptable"], true);
    assert!(found["text"].as_str().unwrap().contains("M4"), "{found:#}");
    ok(product(ProductCommand::Gate(GateCommand::Accept {
        revision: pair.clone(),
        level: Level::Production,
        key: key.clone(),
        reason: "The thread is checked with a gauge at inspection.".into(),
    })));
    let accepted = production();
    assert!(
        accepted.metadata["met"]
            .as_array()
            .unwrap()
            .iter()
            .any(|condition| condition["key"] == key),
        "{accepted:#?}"
    );
    // The log replays with the acceptance.
    h.verify(&staff.tenant).unwrap();

    // Anything else that is not met (here a requirement not yet confirmed)
    // blocks as before, and nothing is offered for acceptance.
    material_requirement(&h, &part, STEEL);
    ok(h.execute(
        &customer(),
        Command::CheckRequirements {
            revision: plate.clone(),
        },
    ));
    let blocked = production();
    let missing: Vec<&str> = blocked.metadata["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|condition| condition["key"].as_str().unwrap())
        .collect();
    assert!(
        missing.contains(&format!("part:{plate}:requirements.check:failed").as_str()),
        "{missing:?}"
    );
    assert!(!missing.contains(&key.as_str()), "{missing:?}");
}
