//! What a customer is told about price, dates, spending and orders, and what
//! the shop then sees, through the hub as the gateway calls it.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::order::{
    DeliveryDetails, DeliveryMethod, EvidenceLevel, HandoffContent, OrderCommand,
    OrderMandateContent, OrderStatus,
};
use harness_core::requirement::{Measure, RequirementContent, RequirementKind, Source};
use harness_core::shop::{
    CuttingTool, ExpediteOption, LeadTimeSchedule, MachineProfile, MaterialPrice,
    PhysicsPricingConfig, PriceBook, ServiceTier,
};
use harness_core::{
    ActorId, Command, Context, Digest, Hub, Length, PartId, Role, TenantId, ToolResult,
};
use harness_geometry::LocalGeometryWorker;

const AL: &str = "6061-T6";
const OFFSET_HOLE: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/offset_hole_plate.step");
const UNDERSIDE_HOLE: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/underside_hole.step");
const SIDE_HOLE: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/side_hole.step");
const TALL_BLIND_HOLE: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/tall_blind_hole.step");
const TALL_THROUGH_HOLE: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/tall_through_hole.step");
const PLATE_ALONG_Y: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/plate_along_y.step");
const SQUARE_POCKET: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/square_pocket.step");
const ROUND_POCKET: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/round_pocket.step");
const ROUND_WINDOW: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/round_window.step");
const FILLETED_SLOT: &[u8] =
    include_bytes!("../../harness-geometry/tests/fixtures/filleted_slot.step");
const BLOCK: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/block.step");
const PLATE: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/plate_with_hole.step");
/// Monday 22 December 2025, 00:00 UTC.
const MONDAY: u64 = 1_766_361_600_000;
const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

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
    clock: Arc<AtomicU64>,
    hub: Hub,
}

impl Shop {
    fn new() -> Self {
        Self::with(mill(), price_book())
    }

    fn with(profile: MachineProfile, book: PriceBook) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicU64::new(MONDAY));
        let hub = Hub::with_clock(dir.path(), Box::new(FixedClock(Arc::clone(&clock))))
            .with_shop(TenantId::parse("shop").unwrap())
            .with_geometry(Box::new(LocalGeometryWorker));
        let shop = Self { dir, clock, hub };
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

    fn wait(&self, ms: u64) {
        self.clock.fetch_add(ms, Ordering::Relaxed);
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
        repeat: false,
    })
}

/// The same quote ordered again on purpose.
fn intent_again(quote: &Digest, key: &str) -> Command {
    let Command::Order(OrderCommand::RecordIntent {
        quote,
        idempotency_key,
        delivery,
        evidence_level,
        ..
    }) = intent(quote, key)
    else {
        unreachable!("intent records an intent")
    };
    Command::Order(OrderCommand::RecordIntent {
        quote,
        idempotency_key,
        delivery,
        evidence_level,
        repeat: true,
    })
}

fn declare(content: OrderMandateContent) -> Command {
    Command::Order(OrderCommand::DeclareMandate { content })
}

/// An agent may confirm orders of up to $50.00 ex GST, with no other limit.
fn fifty_dollars_an_order() -> OrderMandateContent {
    OrderMandateContent {
        max_order_ex_gst_cents: 5000,
        max_total_ex_gst_cents: None,
        total_period_days: None,
        max_open_orders: None,
        max_quantity: None,
        allowed_materials: None,
        allowed_actors: None,
        min_evidence_level: None,
        expires_at_ms: None,
        active: true,
        note: None,
    }
}

fn confirm(order: &Digest) -> Command {
    Command::Order(OrderCommand::Confirm {
        order: order.clone(),
    })
}

fn plate() -> PartId {
    PartId::parse("plate").unwrap()
}

fn mm(value: f64) -> Length {
    Length::mm(value).unwrap()
}

impl Shop {
    /// The agent states a requirement of the plate; staff confirm it unless told not to.
    fn require(
        &self,
        requirement: RequirementKind,
        feature: Option<&str>,
        confirm: bool,
    ) -> Digest {
        let added = ok(self.agent(
            "acme",
            Command::AddRequirement {
                content: RequirementContent {
                    part: plate(),
                    feature: None,
                    requirement,
                    source: Source::Stated {
                        by: ActorId::parse("agent").unwrap(),
                        text: "as stated".to_owned(),
                    },
                },
            },
        ));
        let requirement = digest(&added, "requirement");
        if confirm {
            ok(self.staff(
                "acme",
                Command::ConfirmRequirement {
                    requirement: requirement.clone(),
                    feature: feature.map(str::to_owned),
                },
            ));
        }
        requirement
    }

    fn create_plate(&self) {
        ok(self.agent(
            "acme",
            Command::CreatePart {
                part: plate(),
                name: "Plate".to_owned(),
            },
        ));
    }

    /// A revision of the plate made with the granular tools, inspected and
    /// checked against its requirements and the mill.
    fn checked_revision(&self, quantity: Option<u32>, parent: Option<Digest>) -> Digest {
        let file = ok(self.agent(
            "acme",
            Command::AddArtifact {
                bytes: PLATE.to_vec(),
                media_type: "model/step".to_owned(),
                name: None,
            },
        ));
        let revision = digest(
            &ok(self.agent(
                "acme",
                Command::CreateRevision {
                    part: plate(),
                    parent,
                    artifacts: BTreeMap::from([("geometry".to_owned(), file.artifacts[0].clone())]),
                    material: Some(AL.to_owned()),
                    quantity,
                    units: BTreeMap::new(),
                },
            )),
            "revision",
        );
        for command in [
            Command::InspectGeometry {
                revision: revision.clone(),
                role: "geometry".to_owned(),
                cross_check: None,
            },
            Command::CheckRequirements {
                revision: revision.clone(),
            },
            Command::CheckDfm {
                revision: revision.clone(),
            },
        ] {
            ok(self.agent("acme", command));
        }
        revision
    }

    fn quote(&self, revision: &Digest, quantity: Option<u32>) -> ToolResult {
        self.agent(
            "acme",
            Command::RequestQuote {
                revision: revision.clone(),
                quantity,
                service_tier: None,
            },
        )
    }
}

fn assumptions(quote: &ToolResult) -> String {
    quote.metadata["record"]["assumptions"].to_string()
}

/// A quote is worked out from the part's own file. An inspection of another
/// file of the revision, made later, does not stand in for it.
#[test]
fn a_quote_rests_on_the_parts_own_file_and_not_the_last_one_inspected() {
    let shop = Shop::new();
    shop.create_plate();
    let file = |bytes: &[u8]| {
        ok(shop.agent(
            "acme",
            Command::AddArtifact {
                bytes: bytes.to_vec(),
                media_type: "model/step".to_owned(),
                name: None,
            },
        ))
        .artifacts[0]
            .clone()
    };
    let revision = digest(
        &ok(shop.agent(
            "acme",
            Command::CreateRevision {
                part: plate(),
                parent: None,
                artifacts: BTreeMap::from([
                    ("geometry".to_owned(), file(PLATE)),
                    ("fixture".to_owned(), file(TALL_BLIND_HOLE)),
                ]),
                material: Some(AL.to_owned()),
                quantity: Some(1),
                units: BTreeMap::new(),
            },
        )),
        "revision",
    );
    let inspect = |role: &str| {
        ok(shop.agent(
            "acme",
            Command::InspectGeometry {
                revision: revision.clone(),
                role: role.to_owned(),
                cross_check: None,
            },
        ))
    };
    let dfm = || {
        shop.agent(
            "acme",
            Command::CheckDfm {
                revision: revision.clone(),
            },
        )
    };
    let size = || {
        ok(shop.agent(
            "acme",
            Command::SummarizeGeometry {
                revision: revision.clone(),
            },
        ))
        .metadata["measurements"]
            .clone()
    };
    // Only the fixture was inspected: there is nothing to quote from.
    inspect("fixture");
    let hint = refused(dfm()).recovery_hint.unwrap();
    assert!(
        hint.contains("no geometry inspection of its file in the role geometry"),
        "{hint}"
    );
    inspect("geometry");
    let plate_size = size();
    ok(dfm());
    let quote = ok(shop.quote(&revision, Some(1)));
    // The fixture inspected again changes neither what is shown nor the price.
    inspect("fixture");
    assert_eq!(size(), plate_size);
    let again = ok(shop.quote(&revision, Some(1)));
    assert_eq!(
        again.metadata["record"]["price"],
        quote.metadata["record"]["price"]
    );
}

/// What the hub cannot read from the geometry does not stop the quote, by
/// either path. The quote names it, so nobody takes it as checked or priced.
#[test]
fn a_thread_finish_and_note_are_quoted_and_named_as_not_checked_and_not_priced() {
    let shop = Shop::new();
    shop.create_plate();
    let told = [
        RequirementKind::Thread {
            designation: "M6x0.75".to_owned(),
        },
        RequirementKind::SurfaceFinish {
            ra_max: Length::parse("1.6 um").unwrap(),
        },
        RequirementKind::Note {
            text: "Deburr all edges".to_owned(),
        },
        // An overall length: the reader finds no feature to tie it to.
        RequirementKind::Dimension {
            nominal: mm(100.0),
            upper: mm(0.1),
            lower: mm(-0.1),
            measure: Some(Measure::Length),
        },
    ];
    for requirement in told {
        shop.require(requirement, None, true);
    }
    let revision = shop.checked_revision(Some(1), None);
    let checked = ok(shop.agent(
        "acme",
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    assert_eq!(checked.metadata["counts"]["not_checked"], 4);
    assert_eq!(checked.metadata["counts"]["not_met"], 0);
    let granular = ok(shop.quote(&revision, None));
    let fast = ok(shop.agent("acme", submit("fast", 1, ServiceTier::Standard)));
    for quote in [granular, fast] {
        let said = assumptions(&quote);
        for named in [
            "Not checked and not priced: thread M6x0.75",
            "Not checked and not priced: surface finish Ra at most 1.6 um",
            "Not checked and not priced: note \\\"Deburr all edges\\\"",
            "Not checked and not priced: length 100 mm +0.1 mm/-0.1 mm",
        ] {
            assert!(said.contains(named), "{named}: {said}");
        }
        assert!(!said.contains("Standard shop tolerances"), "{said}");
    }
    shop.verify();
}

#[test]
fn a_requirement_not_met_not_confirmed_or_not_tied_still_stops_the_quote() {
    let bore = |nominal| RequirementKind::Dimension {
        nominal: mm(nominal),
        upper: mm(0.021),
        lower: mm(0.0),
        measure: Some(Measure::Diameter),
    };
    let hole = {
        let shop = Shop::new();
        let seen = ok(shop.agent("acme", preflight(PLATE, 1)));
        seen.metadata["features"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let thread = RequirementKind::Thread {
        designation: "M6".to_owned(),
    };
    for (requirement, feature, confirm, why) in [
        (bore(19.0), Some(hole.as_str()), true, "is not met"),
        (thread, None, false, "is not confirmed"),
        (bore(20.0), None, true, "names no hole or boss"),
    ] {
        let shop = Shop::new();
        shop.create_plate();
        // Staff tie a requirement to a hole an inspection has found.
        let first = shop.checked_revision(Some(1), None);
        shop.require(requirement, feature, confirm);
        let revision = shop.checked_revision(Some(1), Some(first));
        for answer in [
            shop.quote(&revision, None),
            shop.agent("acme", submit("fast", 1, ServiceTier::Standard)),
        ] {
            let answer = refused(answer);
            assert_eq!(answer.findings.len(), 1, "{answer:#?}");
            assert!(answer.findings[0].contains(why), "{why}: {answer:#?}");
        }
    }
    // Tied and met, it is quoted and nothing is left unchecked.
    let shop = Shop::new();
    shop.create_plate();
    let revision = shop.checked_revision(Some(1), None);
    shop.require(bore(20.0), Some(&hole), true);
    ok(shop.agent(
        "acme",
        Command::CheckRequirements {
            revision: revision.clone(),
        },
    ));
    let quotes = [
        ok(shop.quote(&revision, None)),
        ok(shop.agent("acme", submit("fast", 1, ServiceTier::Standard))),
    ];
    // The model is a 20 mm hole. Nothing in the price holds it to 0.021 mm.
    let drawn = format!("Drawn inside its tolerance: diameter 20 mm +0.021 mm/0 mm on {hole}");
    for quote in &quotes {
        let said = assumptions(quote);
        assert!(!said.contains("Not checked and not priced"), "{said}");
        assert!(said.contains(&drawn), "{said}");
        assert!(
            said.contains("Holding the tolerance is not priced."),
            "{said}"
        );
        // $47.08, as for a plate with no requirement.
        assert_eq!(
            quote.metadata["record"]["price"]["total"]["ex_gst_cents"],
            4708
        );
    }
    let order = digest(
        &ok(shop.agent("acme", intent(&digest(&quotes[1], "quote"), "o"))),
        "order",
    );
    ok(shop.staff("acme", confirm(&order)));
    assert_eq!(
        shop.job_draft(&order).findings,
        [format!("The customer requires diameter 20 mm +0.021 mm/0 mm on {hole}. The model is drawn inside it; holding the tolerance was not priced.")]
    );
}

#[test]
fn a_check_of_a_part_with_no_requirements_does_not_stop_its_quote() {
    let shop = Shop::new();
    shop.create_plate();
    let revision = shop.checked_revision(Some(1), None);
    let quote = ok(shop.quote(&revision, None));
    assert!(assumptions(&quote).contains("Standard shop tolerances assumed"));
}

fn withdraw(requirement: &Digest) -> Command {
    Command::WithdrawRequirement {
        requirement: requirement.clone(),
        reason: "The order is now for 50.".to_owned(),
    }
}

#[test]
fn a_changed_quantity_is_quoted_once_the_old_requirement_is_withdrawn() {
    let shop = Shop::new();
    shop.create_plate();
    let old = shop.require(RequirementKind::Quantity { count: 25 }, None, true);
    let first = shop.checked_revision(Some(25), None);
    let conflict = refused(shop.quote(&first, Some(50)));
    assert!(conflict
        .recovery_hint
        .unwrap()
        .contains("withdraw_requirement"));
    // The new quantity beside the old one can never be met.
    shop.require(RequirementKind::Quantity { count: 50 }, None, true);
    let second = shop.checked_revision(Some(50), Some(first));
    refused(shop.quote(&second, None));

    // A confirmed requirement is staff's to take back, not the agent's.
    refused(shop.agent("acme", withdraw(&old)));
    ok(shop.staff("acme", withdraw(&old)));
    refused(shop.staff("acme", withdraw(&old)));
    ok(shop.agent(
        "acme",
        Command::CheckRequirements {
            revision: second.clone(),
        },
    ));
    let quote = ok(shop.quote(&second, None));
    assert_eq!(quote.metadata["record"]["price"]["quantity"], 50);

    // Its record stays, and the agent may take back what nobody confirmed.
    let state = shop.hub.state(&TenantId::parse("acme").unwrap()).unwrap();
    let taken = &state.withdrawn_requirements[&old];
    assert_eq!(taken.withdrawn_by.as_str(), "sam");
    assert_eq!(taken.reason, "The order is now for 50.");
    let thread = RequirementKind::Thread {
        designation: "M6".to_owned(),
    };
    let claim = shop.require(thread.clone(), None, false);
    ok(shop.agent("acme", withdraw(&claim)));
    // Taken back by mistake, it can be stated again.
    assert_eq!(shop.require(thread, None, false), claim);
    shop.verify();
}

fn get_quote(quote: &Digest) -> Command {
    Command::GetQuote {
        quote: quote.clone(),
    }
}

/// A tolerance, a thread, a question or a confirmation added after the price
/// was given is not in the price, so the quote is void and cannot be ordered.
#[test]
fn a_quote_is_void_once_the_parts_requirements_or_questions_change() {
    let thread = || RequirementKind::Thread {
        designation: "M6".to_owned(),
    };
    type Change = fn(&Shop, &Digest);
    let changes: [(&str, Change); 4] = [
        ("a claim", |shop, _| {
            shop.require(
                RequirementKind::Material {
                    spec: "316L".to_owned(),
                },
                None,
                false,
            );
        }),
        ("a confirmed requirement", |shop, _| {
            shop.require(RequirementKind::Quantity { count: 1 }, None, true);
        }),
        ("a withdrawal", |shop, thread| {
            ok(shop.staff("acme", withdraw(thread)));
        }),
        ("a question", |shop, _| {
            ok(shop.staff(
                "acme",
                Command::RaiseQuestion {
                    content: harness_core::requirement::QuestionContent {
                        part: plate(),
                        text: "Which edges are deburred?".to_owned(),
                        source: Source::Stated {
                            by: ActorId::parse("sam").unwrap(),
                            text: "the drawing does not say".to_owned(),
                        },
                    },
                },
            ));
        }),
    ];
    for (what, change) in changes {
        let shop = Shop::new();
        shop.create_plate();
        let held = shop.require(thread(), None, true);
        let quote = digest(
            &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
            "quote",
        );
        let order = digest(&ok(shop.agent("acme", intent(&quote, "o"))), "order");
        let before = ok(shop.agent("acme", get_quote(&quote)));
        assert_eq!(before.metadata["status"], "valid");
        change(&shop, &held);
        let after = ok(shop.agent("acme", get_quote(&quote)));
        assert_eq!(after.metadata["status"], "void", "{what}");
        assert!(
            after.findings[0].contains("requirements or questions have changed"),
            "{what}: {after:#?}"
        );
        for command in [intent(&quote, "o2"), confirm(&order)] {
            let answer = refused(shop.staff("acme", command));
            assert!(
                answer
                    .summary
                    .contains("requirements or questions have changed"),
                "{what}: {answer:#?}"
            );
        }
        shop.verify();
    }
}

/// A quote promises working days from the day it is confirmed. It is quoted at
/// 23:30 on Monday, UTC, which is past noon on Tuesday in Auckland; an hour
/// later, or a week later, it can still be ordered.
#[test]
fn a_quote_can_be_ordered_for_as_long_as_it_is_valid() {
    let shop = Shop::new();
    shop.wait(23 * HOUR + HOUR / 2);
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let order = digest(&ok(shop.agent("acme", intent(&quote, "o"))), "order");
    shop.wait(HOUR);
    assert_eq!(
        ok(shop.agent("acme", get_quote(&quote))).metadata["orderable"],
        true
    );
    // Friday of the next week, eleven days on.
    shop.wait(10 * DAY + 23 * HOUR);
    let seen = ok(shop.agent("acme", get_quote(&quote)));
    assert_eq!(seen.metadata["orderable"], true, "{seen:#?}");
    let confirmed = ok(shop.staff("acme", confirm(&order)));
    let now = shop.clock.load(Ordering::Relaxed);
    assert_eq!(confirmed.metadata["lead_time"]["total_business_days"], 4);
    // Friday and four working days is Thursday.
    assert_eq!(confirmed.metadata["committed_ship_at_ms"], now + 6 * DAY);
    shop.verify();
}

/// When work confirmed since pushes the job past its quoted days, the quote,
/// a new intent and the confirm all say so the same way.
#[test]
fn a_grown_backlog_stops_the_quote_the_intent_and_the_confirm_alike() {
    let shop = Shop::new();
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let order = digest(&ok(shop.agent("acme", intent(&quote, "o"))), "order");
    shop.confirmed("other", 60, ServiceTier::Standard);
    let why = "this job now needs 6 working days from confirmation, and 4 were quoted";
    let seen = ok(shop.agent("acme", get_quote(&quote)));
    assert_eq!(seen.metadata["status"], "valid");
    assert_eq!(seen.metadata["orderable"], false);
    assert!(seen.findings[0].contains(why), "{seen:#?}");
    for command in [intent(&quote, "o2"), confirm(&order)] {
        let answer = refused(shop.staff("acme", command));
        assert!(answer.summary.contains(why), "{answer:#?}");
        assert!(answer.recovery_hint.unwrap().contains("fresh quote"));
    }
}

impl Shop {
    /// The plate with a second file that shows another part: the revision,
    /// not yet inspected.
    fn plate_with_another_mesh(&self) -> Digest {
        self.create_plate();
        let files = [("geometry", PLATE), ("mesh", BLOCK)].map(|(role, bytes)| {
            let file = ok(self.agent(
                "acme",
                Command::AddArtifact {
                    bytes: bytes.to_vec(),
                    media_type: "model/step".to_owned(),
                    name: None,
                },
            ));
            (role.to_owned(), file.artifacts[0].clone())
        });
        digest(
            &ok(self.agent(
                "acme",
                Command::CreateRevision {
                    part: plate(),
                    parent: None,
                    artifacts: BTreeMap::from(files),
                    material: Some(AL.to_owned()),
                    quantity: Some(1),
                    units: BTreeMap::new(),
                },
            )),
            "revision",
        )
    }

    fn inspect(&self, revision: &Digest, cross_check: Option<&str>) -> ToolResult {
        ok(self.agent(
            "acme",
            Command::InspectGeometry {
                revision: revision.clone(),
                role: "geometry".to_owned(),
                cross_check: cross_check.map(str::to_owned),
            },
        ))
    }
}

/// Two files of a revision disagree. Sending one of them again does not settle
/// it: `quote.submit` refuses the revision as `quote.request` does.
#[test]
fn a_part_whose_files_disagree_is_quoted_by_neither_way() {
    let shop = Shop::new();
    let revision = shop.plate_with_another_mesh();
    let compared = shop.inspect(&revision, Some("mesh"));
    assert_eq!(compared.metadata["passed"], false);
    for answer in [
        shop.quote(&revision, Some(1)),
        shop.agent("acme", submit("q", 1, ServiceTier::Standard)),
    ] {
        let answer = refused(answer);
        assert!(
            answer
                .recovery_hint
                .as_ref()
                .unwrap()
                .contains("disagree about the part"),
            "{answer:#?}"
        );
    }
    let state = shop.hub.state(&TenantId::parse("acme").unwrap()).unwrap();
    assert!(state.quotes.is_empty());
    // A changed part is a new revision, with nothing to disagree with.
    ok(shop.agent(
        "acme",
        submit_file("new", "plate", BLOCK, 1, ServiceTier::Standard),
    ));
    shop.verify();
}

/// A cross-check made after the price was given shows another part. The price
/// is not for this part, so nothing is ordered on it, and an order never
/// reaches the shop without the requirements it was quoted with.
#[test]
fn a_quote_is_void_once_the_parts_files_are_found_to_disagree() {
    let shop = Shop::new();
    let revision = shop.plate_with_another_mesh();
    shop.require(
        RequirementKind::Thread {
            designation: "M6".to_owned(),
        },
        None,
        true,
    );
    shop.inspect(&revision, None);
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let order = digest(&ok(shop.agent("acme", intent(&quote, "o"))), "order");
    shop.inspect(&revision, Some("mesh"));
    let seen = ok(shop.agent("acme", get_quote(&quote)));
    assert_eq!(seen.metadata["status"], "void");
    assert_eq!(seen.metadata["orderable"], false);
    let why = "the part has no geometry inspection that passes now";
    assert!(seen.findings[0].contains(why), "{seen:#?}");
    for command in [intent(&quote, "o2"), confirm(&order)] {
        let answer = refused(shop.staff("acme", command));
        assert!(answer.summary.contains(why), "{answer:#?}");
    }
    shop.verify();
}

/// The inspection report is where the shop's draft and the check of the
/// requirements come from. When it is damaged the order is not confirmed
/// without them.
#[test]
fn an_order_whose_inspection_report_is_damaged_is_not_confirmed() {
    let shop = Shop::new();
    let quote = ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard)));
    let order = digest(
        &ok(shop.agent("acme", intent(&digest(&quote, "quote"), "o"))),
        "order",
    );
    let acme = TenantId::parse("acme").unwrap();
    let state = shop.hub.state(&acme).unwrap();
    let report = &state.evidence[&state.evidence_order[0]].report;
    let stored = shop
        .dir
        .path()
        .join("acme/artifacts")
        .join(&report.as_str()[..2])
        .join(report.as_str());
    let whole = std::fs::read(&stored).unwrap();
    std::fs::write(&stored, b"{}").unwrap();
    refused(shop.staff("acme", confirm(&order)));
    std::fs::write(&stored, whole).unwrap();
    ok(shop.staff("acme", confirm(&order)));
    shop.verify();
}

/// Comparing tiers and quantities is what a buyer does: one file gives one
/// revision, and every quote of it stands.
#[test]
fn quotes_of_one_file_at_other_quantities_and_tiers_stand_beside_each_other() {
    let shop = Shop::new();
    let ask = |key: &str, quantity, tier| {
        let answer = ok(shop.agent("acme", submit(key, quantity, tier)));
        assert!(answer.findings.is_empty(), "{answer:#?}");
        digest(&answer, "quote")
    };
    let one = ask("one", 1, ServiceTier::Standard);
    let order = digest(&ok(shop.agent("acme", intent(&one, "o"))), "order");
    let rush = ask("rush", 1, ServiceTier::Expedite);
    let ten = ask("ten", 10, ServiceTier::Standard);
    for quote in [&one, &rush, &ten] {
        let seen = ok(shop.agent("acme", get_quote(quote)));
        assert_eq!(seen.metadata["status"], "valid", "{seen:#?}");
    }
    let state = shop.hub.state(&TenantId::parse("acme").unwrap()).unwrap();
    assert_eq!(state.revisions.len(), 1);
    assert_eq!(
        state.evidence_order.len(),
        2,
        "one inspection, one DFM check"
    );
    let quoted = &state.quotes[&ten].price;
    assert_eq!(quoted.quantity, 10);
    // $25.00 setup and ten times $22.08.
    assert_eq!(quoted.total.ex_gst_cents, 2500 + 10 * 2208);
    assert_eq!(quoted.total.incl_gst_cents, 28_267);
    ok(shop.staff("acme", confirm(&order)));
    shop.verify();
}

#[test]
fn a_submission_that_changes_the_part_names_the_quotes_and_orders_it_ends() {
    let shop = Shop::new();
    let old = digest(
        &ok(shop.agent("acme", submit("old", 1, ServiceTier::Standard))),
        "quote",
    );
    let order = digest(&ok(shop.agent("acme", intent(&old, "o"))), "order");
    let changed = ok(shop.agent(
        "acme",
        submit_file("new", "plate", BLOCK, 1, ServiceTier::Standard),
    ));
    assert_eq!(changed.metadata["voided_quotes"][0], old.as_str());
    assert_eq!(changed.metadata["stopped_orders"][0], order.as_str());
    let said = &changed.findings[0];
    assert!(
        said.contains(old.as_str()) && said.contains(order.as_str()),
        "{said}"
    );
    let answer = refused(shop.staff("acme", confirm(&order)));
    assert!(answer.summary.contains("newer revision"), "{answer:#?}");
}

/// A client that makes a new key on every retry does not buy twice. Someone who
/// means to buy again says so.
#[test]
fn a_quote_is_ordered_once_unless_the_caller_says_it_is_a_repeat() {
    let shop = Shop::new();
    ok(shop.staff("acme", declare(fifty_dollars_an_order())));
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let first = digest(&ok(shop.agent("acme", intent(&quote, "one"))), "order");
    for _ in ["while it waits", "once it is confirmed"] {
        let answer = refused(shop.agent("acme", intent(&quote, "two")));
        assert_eq!(answer.metadata["order"], first.as_str());
        assert!(answer.recovery_hint.unwrap().contains("repeat: true"));
        ok(shop.agent("acme", confirm(&first)));
    }
    // The same key is the same order, and never becomes a repeat.
    let replay = ok(shop.agent("acme", intent(&quote, "one")));
    assert_eq!(replay.metadata["idempotent_replay"], true);
    refused(shop.agent("acme", intent_again(&quote, "one")));
    let again = digest(
        &ok(shop.agent("acme", intent_again(&quote, "two"))),
        "order",
    );
    ok(shop.agent("acme", confirm(&again)));
    // A cancelled order leaves its quote free.
    for order in [&first, &again] {
        ok(shop.agent(
            "acme",
            Command::Order(OrderCommand::Cancel {
                order: order.clone(),
                reason: "Not needed.".to_owned(),
            }),
        ));
    }
    ok(shop.agent("acme", intent(&quote, "three")));
    shop.verify();
}

/// `quote.get` says what `order.intent` would: once its order is confirmed the
/// quote is spent, and it is free again when that order is cancelled.
#[test]
fn a_quote_that_is_ordered_does_not_read_as_orderable() {
    let shop = Shop::new();
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let read = || ok(shop.agent("acme", get_quote(&quote)));
    assert!(read().metadata.get("order").is_none());
    let order = digest(&ok(shop.agent("acme", intent(&quote, "o"))), "order");
    let waiting = read();
    assert_eq!(waiting.metadata["orderable"], true);
    assert_eq!(waiting.metadata["order"], order.as_str());
    assert!(
        waiting.next_actions[0].contains("run order.confirm"),
        "{waiting:#?}"
    );
    ok(shop.staff("acme", confirm(&order)));
    let ordered = read();
    assert_eq!(ordered.metadata["orderable"], false);
    assert_eq!(
        ordered.findings,
        [format!(
            "This quote is already ordered: order {order} is confirmed."
        )]
    );
    assert!(
        ordered.next_actions[0].contains("repeat: true"),
        "{ordered:#?}"
    );
    refused(shop.agent("acme", intent(&quote, "o2")));
    ok(shop.staff("acme", cancel(&order)));
    assert_eq!(read().metadata["orderable"], true);
}

/// The physics model has its own time for drilling, so a price worked out with
/// it does not say that it uses the price book's time per hole.
#[test]
fn a_quote_names_only_the_figures_it_was_worked_out_from() {
    let physics = PriceBook {
        physics_pricing: Some(PhysicsPricingConfig {
            finishing_area_mm2_per_min: 5000.0,
            drilling_feed_mm_per_min: 100.0,
            tool_change_minutes: 0.5,
            thin_section_finish_factor_bps: 15_000,
        }),
        ..price_book()
    };
    for (book, figures) in [
        (price_book(), "density, removal rate and time per hole"),
        (physics, "density and removal rate"),
    ] {
        let shop = Shop::with(mill(), book);
        shop.create_plate();
        let revision = shop.checked_revision(Some(1), None);
        let line = format!("Material: {AL}. Uses the declared {figures}");
        for (quote, end) in [
            (shop.quote(&revision, None), "; no toolpath"),
            (
                shop.agent("acme", submit("q", 1, ServiceTier::Standard)),
                ".",
            ),
        ] {
            let said = assumptions(&ok(quote));
            assert!(said.contains(&format!("{line}{end}")), "{said}");
        }
    }
}

/// Ten agents at once, each with an order inside the per-order limit, cannot
/// take the tenant past its total, and a new mandate does not start it again.
#[test]
fn a_mandates_total_holds_against_split_and_parallel_orders() {
    let shop = Shop::new();
    // $47.08 an order: four fit in $200.00 ex GST.
    let terms = OrderMandateContent {
        max_total_ex_gst_cents: Some(20_000),
        total_period_days: Some(30),
        ..fifty_dollars_an_order()
    };
    ok(shop.staff("acme", declare(terms.clone())));
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let orders: Vec<Digest> = (0..10)
        .map(|n| {
            digest(
                &ok(shop.agent("acme", intent_again(&quote, &format!("o{n}")))),
                "order",
            )
        })
        .collect();
    let answers: Vec<ToolResult> = std::thread::scope(|scope| {
        let calls: Vec<_> = orders
            .iter()
            .map(|order| scope.spawn(|| shop.agent("acme", confirm(order))))
            .collect();
        calls.into_iter().map(|call| call.join().unwrap()).collect()
    });
    let (confirmed, stopped): (Vec<_>, Vec<_>) = answers.into_iter().partition(|a| a.ok);
    assert_eq!(confirmed.len(), 4);
    assert_eq!(stopped.len(), 6);
    assert_eq!(
        stopped[0].findings,
        ["$188.32 ex GST ($216.56 incl GST) is already confirmed under the mandate in the last 30 day(s). This order would bring it to 23540 cents ex GST, over the mandate's total of 20000 cents ex GST."]
    );
    let mandate = || Command::Order(OrderCommand::GetMandate);
    let seen = ok(shop.agent("acme", mandate()));
    assert!(seen.findings.is_empty(), "{seen:#?}");
    let spending = &seen.metadata["spending"];
    assert_eq!(spending["spent"]["ex_gst_cents"], 18_832);
    assert_eq!(spending["spent"]["incl_gst_cents"], 21_656);
    assert_eq!(spending["remaining"]["ex_gst_cents"], 1168);
    assert_eq!(spending["remaining"]["incl_gst_cents"], 1343);
    assert_eq!(spending["open_orders"], 4);

    // Declaring other terms does not give the money back.
    ok(shop.staff(
        "acme",
        declare(OrderMandateContent {
            note: Some("Again".to_owned()),
            ..terms
        }),
    ));
    let waiting = stopped
        .iter()
        .map(|answer| digest(answer, "order"))
        .next()
        .unwrap();
    refused(shop.agent("acme", confirm(&waiting)));
    // The period rolls: 31 days on there is room again, in a new quote.
    shop.wait(31 * DAY);
    let fresh = digest(
        &ok(shop.agent("acme", submit("later", 1, ServiceTier::Standard))),
        "quote",
    );
    let order = digest(&ok(shop.agent("acme", intent(&fresh, "later"))), "order");
    ok(shop.agent("acme", confirm(&order)));
    shop.verify();
}

#[test]
fn a_mandate_can_limit_open_orders_and_says_when_it_has_no_total() {
    let shop = Shop::new();
    let declared = ok(shop.staff("acme", declare(fifty_dollars_an_order())));
    let seen = ok(shop.agent("acme", Command::Order(OrderCommand::GetMandate)));
    for answer in [&declared, &seen] {
        assert!(
            answer.findings[0].contains(
                "no total: an agent may confirm orders of up to $50.00 ex GST ($57.50 incl GST) each, any number of them"
            ),
            "{answer:#?}"
        );
    }
    ok(shop.staff(
        "acme",
        declare(OrderMandateContent {
            max_open_orders: Some(1),
            ..fifty_dollars_an_order()
        }),
    ));
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let orders: Vec<Digest> = ["one", "two"]
        .map(|key| digest(&ok(shop.agent("acme", intent_again(&quote, key))), "order"))
        .into();
    ok(shop.agent("acme", confirm(&orders[0])));
    let stopped = refused(shop.agent("acme", confirm(&orders[1])));
    assert!(
        stopped.findings[0].contains("it allows 1 at once"),
        "{stopped:#?}"
    );
    // A person confirms it all the same.
    ok(shop.staff("acme", confirm(&orders[1])));

    for terms in [
        OrderMandateContent {
            max_total_ex_gst_cents: Some(20_000),
            ..fifty_dollars_an_order()
        },
        OrderMandateContent {
            total_period_days: Some(30),
            ..fifty_dollars_an_order()
        },
        OrderMandateContent {
            max_open_orders: Some(0),
            ..fifty_dollars_an_order()
        },
    ] {
        refused(shop.staff("acme", declare(terms)));
    }
}

fn advance(order: &Digest, status: OrderStatus) -> Command {
    advance_with(order, status, None)
}

/// Advances `order` with this file recorded on the milestone.
fn advance_with(order: &Digest, status: OrderStatus, file: impl Into<Option<Digest>>) -> Command {
    Command::Order(OrderCommand::Advance {
        order: order.clone(),
        status,
        note: None,
        job: None,
        release_result: None,
        carrier: None,
        tracking_number: None,
        evidence_artifacts: file.into().into_iter().collect(),
        action_required: None,
        without_evidence: None,
    })
}

fn cancel(order: &Digest) -> Command {
    Command::Order(OrderCommand::Cancel {
        order: order.clone(),
        reason: "Not needed.".to_owned(),
    })
}

/// Once metal is cut an order cannot be made to look as if it were not, and
/// every cancelled order says who cancelled it and why.
#[test]
fn an_order_in_production_is_not_cancelled_by_a_side_door() {
    let shop = Shop::new();
    let order = digest(&shop.confirmed("acme", 1, ServiceTier::Standard), "order");
    for status in [OrderStatus::InProduction, OrderStatus::QualityCheck] {
        ok(shop.staff("acme", advance(&order, status)));
        refused(shop.agent("acme", cancel(&order)));
        let answer = refused(shop.staff("acme", cancel(&order)));
        assert!(answer.recovery_hint.unwrap().contains("on hold"));
    }
    ok(shop.staff("acme", advance(&order, OrderStatus::OnHold)));
    let answer = refused(shop.staff("acme", advance(&order, OrderStatus::Scheduled)));
    assert!(answer.summary.contains("cannot go back to scheduled"));
    let answer = refused(shop.staff("acme", advance(&order, OrderStatus::Cancelled)));
    assert!(answer.recovery_hint.unwrap().contains("--reason"));
    refused(shop.agent("acme", cancel(&order)));
    ok(shop.staff("acme", cancel(&order)));
    let state = shop.hub.state(&TenantId::parse("acme").unwrap()).unwrap();
    let record = &state.orders.orders[&order];
    assert_eq!(record.cancellation_reason.as_deref(), Some("Not needed."));
    assert_eq!(record.cancelled_by.as_ref().unwrap().as_str(), "sam");
    // Held before production, it does go back to scheduled, and the customer may cancel it.
    let shop = Shop::new();
    let order = digest(&shop.confirmed("acme", 1, ServiceTier::Standard), "order");
    let hold = Command::Order(OrderCommand::Advance {
        order: order.clone(),
        status: OrderStatus::OnHold,
        note: None,
        job: None,
        release_result: None,
        carrier: None,
        tracking_number: None,
        evidence_artifacts: Vec::new(),
        action_required: Some("Which edges are deburred?".to_owned()),
        without_evidence: None,
    });
    ok(shop.staff("acme", hold));
    // On hold it is the shop's to cancel, and the customer is told so.
    refused(shop.agent("acme", cancel(&order)));
    let held = look(&shop, &order);
    assert!(
        held.next_actions[0].contains("Only shop staff can cancel"),
        "{held:#?}"
    );
    ok(shop.staff("acme", advance(&order, OrderStatus::Scheduled)));
    ok(shop.agent("acme", cancel(&order)));
    shop.verify();
}

#[test]
fn a_poll_of_one_status_learns_that_an_order_left_it() {
    let shop = Shop::new();
    let order = digest(&shop.confirmed("acme", 1, ServiceTier::Standard), "order");
    let poll = |cursor: Option<String>| {
        ok(shop.agent(
            "acme",
            Command::Order(OrderCommand::List {
                part: None,
                status: Some(OrderStatus::Confirmed),
                cursor,
            }),
        ))
    };
    let next = |answer: &ToolResult| Some(answer.metadata["cursor"].as_str().unwrap().to_owned());
    let first = poll(None);
    assert_eq!(first.metadata["orders"][0]["order"], order.as_str());
    assert!(first.metadata["changed_elsewhere"]
        .as_array()
        .unwrap()
        .is_empty());
    ok(shop.staff("acme", advance(&order, OrderStatus::InProduction)));
    let second = poll(next(&first));
    assert!(second.metadata["orders"].as_array().unwrap().is_empty());
    assert_eq!(
        second.metadata["changed_elsewhere"][0]["status"],
        "in_production"
    );
    let third = poll(next(&second));
    assert!(third.metadata["changed_elsewhere"]
        .as_array()
        .unwrap()
        .is_empty());
}

/// Dispatches `order` with these files, this reason for having none, and this release.
fn dispatch(
    order: &Digest,
    evidence: &[Digest],
    reason: Option<&str>,
    release: Option<Digest>,
) -> Command {
    Command::Order(OrderCommand::Advance {
        order: order.clone(),
        status: OrderStatus::Dispatched,
        note: None,
        job: None,
        release_result: release,
        carrier: None,
        tracking_number: None,
        evidence_artifacts: evidence.to_vec(),
        action_required: None,
        without_evidence: reason.map(str::to_owned),
    })
}

/// `order.get`, as the customer reads it.
fn look(shop: &Shop, order: &Digest) -> ToolResult {
    ok(shop.agent(
        "acme",
        Command::Order(OrderCommand::Get {
            order: order.clone(),
        }),
    ))
}

/// A report is about the parts that were checked. Parts made again after it
/// need another, and an order nobody has made has nothing to check.
#[test]
fn a_report_from_before_the_parts_were_made_again_does_not_count() {
    let shop = Shop::new();
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let order = digest(
        &ok(shop.agent(
            "acme",
            Command::Order(OrderCommand::RecordIntent {
                quote,
                idempotency_key: "o".to_owned(),
                delivery: delivery(),
                evidence_level: EvidenceLevel::InspectionReport,
                repeat: false,
            }),
        )),
        "order",
    );
    ok(shop.staff("acme", confirm(&order)));
    ok(shop.staff("acme", advance(&order, OrderStatus::OnHold)));
    let unmade = refused(shop.staff("acme", advance(&order, OrderStatus::QualityCheck)));
    assert!(
        unmade.summary.contains("was never in production"),
        "{unmade:#?}"
    );
    let report = |text: &str| {
        ok(shop.staff(
            "acme",
            Command::AddArtifact {
                bytes: text.as_bytes().to_vec(),
                media_type: "text/plain".to_owned(),
                name: None,
            },
        ))
        .artifacts[0]
            .clone()
    };
    ok(shop.staff("acme", advance(&order, OrderStatus::InProduction)));
    ok(shop.staff(
        "acme",
        advance_with(&order, OrderStatus::QualityCheck, report("bore 20.3 mm")),
    ));
    ok(shop.staff("acme", advance(&order, OrderStatus::InProduction)));
    refused(shop.staff("acme", dispatch(&order, &[], None, None)));
    ok(shop.staff(
        "acme",
        advance_with(&order, OrderStatus::QualityCheck, report("bore 20.004 mm")),
    ));
    ok(shop.staff("acme", dispatch(&order, &[], None, None)));
    shop.verify();
}

/// An order for an inspection report does not leave without one unless staff
/// say why, and the customer reads the reason.
#[test]
fn an_order_that_asked_for_evidence_is_not_dispatched_without_it_in_silence() {
    let ordered = |level| {
        let shop = Shop::new();
        let quote = digest(
            &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
            "quote",
        );
        let order = digest(
            &ok(shop.agent(
                "acme",
                Command::Order(OrderCommand::RecordIntent {
                    quote,
                    idempotency_key: "o".to_owned(),
                    delivery: delivery(),
                    evidence_level: level,
                    repeat: false,
                }),
            )),
            "order",
        );
        ok(shop.staff("acme", confirm(&order)));
        ok(shop.staff("acme", advance(&order, OrderStatus::InProduction)));
        (shop, order)
    };
    let (shop, order) = ordered(EvidenceLevel::InspectionReport);
    // The shop's own queue says what is owed.
    let queue = ok(shop.staff("shop", Command::Order(OrderCommand::ShopQueue)));
    assert_eq!(
        queue.metadata["entries"][0]["evidence_level"],
        "inspection_report"
    );
    let answer = refused(shop.staff("acme", dispatch(&order, &[], None, None)));
    assert!(
        answer.summary.contains("inspection_report evidence"),
        "{answer:#?}"
    );
    refused(shop.staff(
        "acme",
        dispatch(&order, &[], Some("Late."), Some(Digest::of(b"no release"))),
    ));
    ok(shop.staff(
        "acme",
        dispatch(
            &order,
            &[],
            Some("The probe failed; the report follows."),
            None,
        ),
    ));
    let seen = look(&shop, &order);
    assert_eq!(
        seen.findings,
        ["Dispatched without the inspection_report evidence it was ordered with. Missing: an evidence file recorded at the quality check or at dispatch. The shop's reason: The probe failed; the report follows."]
    );
    shop.verify();

    // With a file it goes, and there is nothing to explain.
    let report_in = |shop: &Shop| {
        ok(shop.staff(
            "acme",
            Command::AddArtifact {
                bytes: b"bore 20.004 mm".to_vec(),
                media_type: "text/plain".to_owned(),
                name: Some("inspection.txt".to_owned()),
            },
        ))
        .artifacts[0]
            .clone()
    };
    let (shop, order) = ordered(EvidenceLevel::InspectionReport);
    let report = report_in(&shop);
    refused(shop.staff(
        "acme",
        dispatch(&order, std::slice::from_ref(&report), Some("None."), None),
    ));
    ok(shop.staff(
        "acme",
        dispatch(&order, std::slice::from_ref(&report), None, None),
    ));
    assert_eq!(
        look(&shop, &order).findings,
        [format!("Evidence sent: inspection.txt ({report}, at dispatched). Read a file with artifact.get.")]
    );

    // Full traceability also needs the released result of the job. Where there
    // is none, the customer reads what came and what did not.
    let (shop, order) = ordered(EvidenceLevel::FullTraceability);
    let report = report_in(&shop);
    ok(shop.staff(
        "acme",
        advance_with(&order, OrderStatus::QualityCheck, report.clone()),
    ));
    let answer = refused(shop.staff("acme", dispatch(&order, &[], None, None)));
    assert!(
        answer
            .summary
            .contains("It still needs the released result of the job that made the parts."),
        "{answer:#?}"
    );
    ok(shop.staff("acme", dispatch(&order, &[], Some("Turned by hand."), None)));
    assert_eq!(
        look(&shop, &order).findings,
        [
            format!("Evidence sent: inspection.txt ({report}, at quality_check). Read a file with artifact.get."),
            "Dispatched without the full_traceability evidence it was ordered with. Missing: the released result of the job that made the parts. The shop's reason: Turned by hand.".to_owned(),
        ]
    );
    shop.verify();

    // Neither the customer's own model nor a file from before the parts were
    // finished says anything about them.
    let (shop, order) = ordered(EvidenceLevel::InspectionReport);
    let model = Digest::of(PLATE);
    let answer = refused(shop.staff(
        "acme",
        dispatch(&order, std::slice::from_ref(&model), None, None),
    ));
    assert!(
        answer
            .summary
            .contains("is the geometry file the customer ordered from"),
        "{answer:#?}"
    );
    ok(shop.staff("acme", advance(&order, OrderStatus::OnHold)));
    ok(shop.staff(
        "acme",
        advance_with(&order, OrderStatus::InProduction, report_in(&shop)),
    ));
    refused(shop.staff("acme", dispatch(&order, &[], None, None)));

    // An order for the finished part alone owes nothing.
    let (shop, order) = ordered(EvidenceLevel::FinishedPartOnly);
    ok(shop.staff("acme", dispatch(&order, &[], None, None)));
}

/// The mill with 10 mm and 20 mm tools of 30 mm reach.
fn mill_with_small_tools() -> MachineProfile {
    MachineProfile {
        tools: [10.0, 20.0]
            .map(|diameter_mm| CuttingTool {
                diameter_mm,
                reach_mm: 30.0,
            })
            .into(),
        ..mill()
    }
}

impl Shop {
    /// Orders one of `file` for acme, and reads the shop's drafted job.
    fn drafted(&self, file: &[u8]) -> ToolResult {
        let quote = ok(self.agent(
            "acme",
            submit_file("q", "plate", file, 1, ServiceTier::Standard),
        ));
        let order = digest(
            &ok(self.agent("acme", intent(&digest(&quote, "quote"), "o"))),
            "order",
        );
        ok(self.staff("acme", confirm(&order)));
        self.job_draft(&order)
    }

    fn job_draft(&self, order: &Digest) -> ToolResult {
        ok(self.staff(
            "shop",
            Command::Order(OrderCommand::JobDraft {
                order: order.clone(),
                customer: None,
            }),
        ))
    }
}

/// The plate is drawn about its centre, so its corner is at (-20, -15, -5). The
/// stock is a millimetre larger all round, and its corner is there too: the
/// hole at (10, 5) is 31 mm and 21 mm from it, as in the part.
#[test]
fn a_drafted_job_places_the_stock_round_the_model_and_its_holes() {
    let shop = Shop::with(mill_with_small_tools(), price_book());
    ok(shop.staff(
        "shop",
        Command::Job(harness_core::job::JobCommand::DeclareStock {
            stock: harness_core::StockId::parse("al-42x32x12").unwrap(),
            spec: serde_json::from_value(serde_json::json!({
                "material": AL, "shape": {"kind": "box", "size_mm": [42, 32, 12]}
            }))
            .unwrap(),
        }),
    ));
    let drafted = shop.drafted(OFFSET_HOLE);
    let draft = &drafted.metadata["draft"];
    for (key, value) in [
        ("corner_x", "-21.000"),
        ("corner_y", "-16.000"),
        ("corner_z", "-6.000"),
        ("machine", "mill"),
        ("stock", "al-42x32x12"),
    ] {
        assert_eq!(draft["values"][key], value, "{key}: {draft:#}");
    }
    let operations = draft["operations"].as_array().unwrap();
    assert_eq!(operations.len(), 1);
    assert_eq!(
        operations[0]["rows"],
        serde_json::json!([["10.000", "5.000"]])
    );
    assert_eq!(operations[0]["values"]["bottom_z"], "-5.000");
    assert!(drafted.findings.is_empty(), "{drafted:#?}");
    shop.verify();
}

/// A hole that opens below, drafted from above, would be drilled right through.
#[test]
fn a_drafted_job_names_the_holes_it_cannot_drill_from_above() {
    for (file, why) in [
        (UNDERSIDE_HOLE, "opens on the underside"),
        (SIDE_HOLE, "does not run along Z"),
    ] {
        let shop = Shop::with(mill_with_small_tools(), price_book());
        let drafted = shop.drafted(file);
        assert_eq!(
            drafted.metadata["draft"]["operations"],
            serde_json::json!([]),
            "{why}"
        );
        assert_eq!(drafted.findings.len(), 1);
        let said = &drafted.findings[0];
        assert!(
            said.contains(why) && said.contains("20.000 mm across, 10.000 mm deep"),
            "{said}"
        );
        assert_eq!(
            drafted.metadata["job_brief"]["another_setup"][0],
            said.as_str()
        );
    }
}

/// The shop's copy of the part carries what the customer requires, waiting for
/// a person in the shop, and each set of requirements has a part of its own.
#[test]
fn an_order_carries_its_requirements_into_the_shop() {
    let shop = Shop::new();
    shop.create_plate();
    let thread = shop.require(
        RequirementKind::Thread {
            designation: "M6".to_owned(),
        },
        None,
        true,
    );
    let question = digest(
        &ok(shop.staff(
            "acme",
            Command::RaiseQuestion {
                content: harness_core::requirement::QuestionContent {
                    part: plate(),
                    text: "Which edges are deburred?".to_owned(),
                    source: Source::Stated {
                        by: ActorId::parse("sam").unwrap(),
                        text: "the drawing does not say".to_owned(),
                    },
                },
            },
        )),
        "question",
    );
    ok(shop.agent(
        "acme",
        Command::AnswerQuestion {
            question,
            answer: "All of them.".to_owned(),
        },
    ));
    let order = |key: &str| {
        let quote = ok(shop.agent("acme", submit(key, 1, ServiceTier::Standard)));
        let order = digest(
            &ok(shop.agent("acme", intent(&digest(&quote, "quote"), key))),
            "order",
        );
        ok(shop.staff("acme", confirm(&order)));
        order
    };
    let first = shop.job_draft(&order("first"));
    let brief = &first.metadata["job_brief"];
    assert_eq!(brief["requirements"][0]["requirement"], thread.as_str());
    assert_eq!(brief["requirements"][0]["checked"], false);
    assert_eq!(brief["answers"][0]["answer"], "All of them.");
    assert!(
        first.findings.contains(
            &"The customer requires thread M6, which was not checked and not priced.".to_owned()
        ),
        "{first:#?}"
    );
    let shop_part = |draft: &ToolResult| {
        PartId::parse(draft.metadata["draft"]["values"]["part"].as_str().unwrap()).unwrap()
    };
    let shop_id = TenantId::parse("shop").unwrap();
    let state = shop.hub.state(&shop_id).unwrap();
    let first_part = shop_part(&first);
    let carried: Vec<_> = state.requirements_of(&first_part).collect();
    assert_eq!(carried.len(), 1);
    assert!(
        carried[0].1.confirmed_by.is_none(),
        "the gate waits for the shop"
    );
    let Source::Stated { text, .. } = &carried[0].1.content.source else {
        panic!("{:?}", carried[0].1.content.source)
    };
    assert!(
        text.contains(thread.as_str()) && text.contains("confirmed by sam"),
        "{text}"
    );

    // The next order of the same revision, without the thread, is another part.
    ok(shop.staff("acme", withdraw(&thread)));
    let second = shop.job_draft(&order("second"));
    assert_ne!(shop_part(&first), shop_part(&second));
    let state = shop.hub.state(&shop_id).unwrap();
    assert_eq!(state.requirements_of(&shop_part(&second)).count(), 0);
    assert_eq!(state.requirements_of(&shop_part(&first)).count(), 1);
    shop.verify();
}

fn ask_for_a_person() -> Command {
    Command::Order(OrderCommand::RequestHandoff {
        content: HandoffContent {
            topic: "call_me".to_owned(),
            summary: "Please phone us about our account.".to_owned(),
            part: None,
            revision: None,
            quote: None,
            order: None,
            again: None,
        },
    })
}

/// The same words sent again after the first request was dealt with reach a
/// person again; sent twice while it is open, they are one request.
#[test]
fn asking_for_a_person_again_after_an_answer_asks_again() {
    let shop = Shop::new();
    let open = || {
        ok(shop.staff(
            "acme",
            Command::Order(OrderCommand::ListHandoffs { open_only: true }),
        ))
        .metadata["handoffs"]
            .as_array()
            .unwrap()
            .len()
    };
    let mut seen = Vec::new();
    for _ in 0..3 {
        let asked = digest(&ok(shop.agent("acme", ask_for_a_person())), "handoff");
        let retried = ok(shop.agent("acme", ask_for_a_person()));
        assert_eq!(retried.metadata["idempotent_replay"], true);
        assert_eq!(open(), 1);
        assert!(!seen.contains(&asked));
        ok(shop.staff(
            "acme",
            Command::Order(OrderCommand::ResolveHandoff {
                handoff: asked.clone(),
                resolution: "Called on Monday.".to_owned(),
            }),
        ));
        assert_eq!(open(), 0);
        seen.push(asked);
        shop.wait(30 * DAY);
    }
    shop.verify();
}

/// One read shows staff everything that waits for them, whichever customer it
/// is from, and nobody else may make it.
#[test]
fn the_shops_inbox_shows_what_waits_for_a_person_across_customers() {
    let shop = Shop::new();
    let inbox = || Command::Order(OrderCommand::ShopInbox);
    let empty = ok(shop.staff("shop", inbox()));
    assert_eq!(
        empty.summary,
        "0 request(s) and 0 order(s) wait for a person."
    );
    ok(shop.agent("beta", ask_for_a_person()));
    shop.wait(HOUR);
    let quote = digest(
        &ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        "quote",
    );
    let order = digest(&ok(shop.agent("acme", intent(&quote, "o"))), "order");
    let seen = ok(shop.staff("shop", inbox()));
    assert_eq!(seen.metadata["requests"][0]["customer"], "beta");
    let waiting = &seen.metadata["orders"][0];
    assert_eq!(waiting["customer"], "acme");
    assert_eq!(waiting["order"], order.as_str());
    assert_eq!(waiting["total"]["ex_gst_cents"], 4708);
    assert_eq!(waiting["total"]["incl_gst_cents"], 5414);
    assert_eq!(waiting["orderable"], true);
    // Confirmed, or its quote void, an order no longer waits.
    ok(shop.staff("acme", confirm(&order)));
    let second = digest(&ok(shop.agent("acme", intent_again(&quote, "o2"))), "order");
    ok(shop.staff(
        "shop",
        Command::DeclareMachineProfile {
            content: mill_with_small_tools(),
        },
    ));
    let seen = ok(shop.staff("shop", inbox()));
    assert!(
        seen.metadata["orders"].as_array().unwrap().is_empty(),
        "{second}: {seen:#?}"
    );
    assert!(seen.findings[0].contains("1 more order(s) wait on a quote that is void"));
    for answer in [
        shop.agent("acme", inbox()),
        shop.agent("shop", inbox()),
        shop.hub.execute_via_gateway(&staff("shop"), inbox()),
        shop.staff("acme", inbox()),
    ] {
        refused(answer);
    }
}

/// One customer's log is damaged after the shop has read it. The inbox names
/// that customer, and still shows what waits from everyone else.
#[test]
fn one_damaged_log_does_not_hide_the_rest_of_the_inbox() {
    let shop = Shop::new();
    let inbox = || Command::Order(OrderCommand::ShopInbox);
    for tenant in ["acme", "beta"] {
        ok(shop.agent(tenant, ask_for_a_person()));
    }
    let seen = ok(shop.staff("shop", inbox()));
    assert_eq!(seen.metadata["requests"].as_array().unwrap().len(), 2);
    let log = shop.dir.path().join("acme/events.jsonl");
    let mut bytes = std::fs::read(&log).unwrap();
    bytes[40] ^= 1;
    std::fs::write(&log, bytes).unwrap();
    // As the next lsh run, which holds nothing in memory.
    let next = Hub::with_clock(
        shop.dir.path(),
        Box::new(FixedClock(Arc::clone(&shop.clock))),
    )
    .with_shop(TenantId::parse("shop").unwrap());
    let seen = ok(next.execute(&staff("shop"), inbox()));
    let requests = seen.metadata["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 1, "{seen:#?}");
    assert_eq!(requests[0]["customer"], "beta");
    assert!(
        seen.findings[0].starts_with("The log of acme could not be read"),
        "{seen:#?}"
    );
}

/// The mill with these tools, as diameter and reach.
fn mill_with(tools: &[(f64, f64)]) -> MachineProfile {
    MachineProfile {
        tools: tools
            .iter()
            .map(|&(diameter_mm, reach_mm)| CuttingTool {
                diameter_mm,
                reach_mm,
            })
            .collect(),
        ..mill()
    }
}

/// The DFM findings of `file` on a mill with these tools.
fn findings(tools: &[(f64, f64)], file: &[u8]) -> Vec<serde_json::Value> {
    let shop = Shop::with(mill_with(tools), price_book());
    let checked = ok(shop.agent("acme", preflight(file, 1)));
    checked.metadata["profiles"]["mill"]["findings"]
        .as_array()
        .unwrap()
        .clone()
}

/// The one fix of this kind that a finding offers.
fn fix<'a>(finding: &'a serde_json::Value, kind: &str) -> Option<&'a serde_json::Value> {
    finding["remediation"]["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fix| fix["kind"] == kind)
}

/// A 30 x 24 mm pocket, 20 mm deep. Its corners need a tool no wider than twice
/// their radius that reaches 20 mm; a square one no tool can cut.
#[test]
fn a_pocket_corner_no_declared_tool_can_cut_is_not_quoted() {
    // (tools, file, smallest radius offered, greatest depth offered)
    type Case<'a> = (&'a [(f64, f64)], &'a [u8], Option<f64>, Option<f64>);
    let blocked: [Case<'_>; 6] = [
        (&[(20.0, 25.0)], ROUND_POCKET, Some(10.0), None),
        (
            &[(20.0, 25.0), (10.0, 12.0)],
            ROUND_POCKET,
            Some(10.0),
            Some(12.0),
        ),
        (&[(10.0, 12.0)], ROUND_POCKET, None, Some(12.0)),
        (
            &[(20.0, 25.0), (10.0, 30.0)],
            SQUARE_POCKET,
            Some(5.0),
            None,
        ),
        (&[(20.0, 9.0)], SQUARE_POCKET, Some(10.0), Some(9.0)),
        // From both faces of a window a tool goes half the way.
        (&[(10.0, 9.0)], ROUND_WINDOW, None, Some(18.0)),
    ];
    for (tools, file, radius, depth) in blocked {
        let found = findings(tools, file);
        assert_eq!(found.len(), 4, "{tools:?}: {found:#?}");
        for finding in &found {
            assert_eq!(finding["issue"]["kind"], "inside_corner");
            assert_eq!(finding["severity"], "blocking");
            let offered = |kind: &str, field: &str| {
                fix(finding, kind).map(|fix| fix[field].as_f64().unwrap())
            };
            assert_eq!(
                offered("round_corner", "min_radius_mm"),
                radius,
                "{tools:?}"
            );
            assert_eq!(
                offered("shorten_corner", "max_depth_mm"),
                depth,
                "{tools:?}"
            );
        }
    }
    for (tools, file) in [
        (&[(20.0, 25.0), (10.0, 20.0)][..], ROUND_POCKET),
        (&[(10.0, 10.0)][..], ROUND_WINDOW),
        // An 80 mm slot with 2 mm fillets along its floor, cut from above.
        (&[(10.0, 25.0)][..], FILLETED_SLOT),
    ] {
        assert_eq!(findings(tools, file), Vec::<serde_json::Value>::new());
    }
}

/// What the check does not look at, the quote says, thin sections included on a
/// machine that declares no limit for them.
#[test]
fn a_quote_says_which_shapes_were_not_checked() {
    let limits = |wall, floor, ratio| MachineProfile {
        min_wall_thickness_mm: wall,
        min_floor_thickness_mm: floor,
        max_thin_aspect_ratio: ratio,
        ..mill()
    };
    for (profile, sections) in [
        (mill(), Some("thin walls and floors")),
        (limits(Some(1.0), None, None), Some("thin floors")),
        (limits(None, Some(1.0), None), Some("thin walls")),
        (limits(Some(1.0), Some(1.0), None), None),
        (limits(None, None, Some(20.0)), None),
    ] {
        let shop = Shop::with(profile, price_book());
        shop.create_plate();
        let revision = shop.checked_revision(Some(1), None);
        for quote in [
            ok(shop.quote(&revision, None)),
            ok(shop.agent("acme", submit("q", 1, ServiceTier::Standard))),
        ] {
            let said = assumptions(&quote);
            for shape in [
                "Not checked: slots and pockets narrower than a tool",
                "a hole or a pocket at the bottom of a deeper pocket",
            ] {
                assert!(said.contains(shape), "{shape}: {said}");
            }
            match sections {
                Some(sections) => assert!(
                    said.contains(&format!(
                        "Not checked: {sections} on mill, with no limit declared for them."
                    )),
                    "{said}"
                ),
                None => assert!(!said.contains("no limit declared"), "{said}"),
            }
        }
    }
}

/// A 20 mm hole 30 mm deep in a block 70 mm thick. Drilled through, it would be
/// 70 mm long and need 35 mm of reach from each face, which 25 mm is not.
#[test]
fn a_through_hole_is_not_offered_where_nothing_reaches_through() {
    let blind = findings(&[(20.0, 25.0)], TALL_BLIND_HOLE);
    assert_eq!(blind.len(), 1);
    assert!(
        fix(&blind[0], "convert_to_through_hole").is_none(),
        "{blind:#?}"
    );
    assert_eq!(
        fix(&blind[0], "shorten_hole").unwrap()["max_depth_mm"],
        25.0
    );
    let through = findings(&[(20.0, 25.0)], TALL_THROUGH_HOLE);
    assert_eq!(through.len(), 1);
    assert_eq!(
        fix(&through[0], "thin_part").unwrap()["max_thickness_mm"],
        50.0
    );
    assert!(through[0]["reason"]
        .as_str()
        .unwrap()
        .contains("no more than 50.000 mm thick"));
}

/// What `option.propose` offers for `file` on a mill with these tools.
fn options(tools: &[(f64, f64)], file: &[u8]) -> Vec<serde_json::Value> {
    let shop = Shop::with(mill_with(tools), price_book());
    shop.create_plate();
    let model = ok(shop.agent(
        "acme",
        Command::AddArtifact {
            bytes: file.to_vec(),
            media_type: "model/step".to_owned(),
            name: None,
        },
    ));
    let made = ok(shop.agent(
        "acme",
        Command::CreateRevision {
            part: plate(),
            parent: None,
            artifacts: BTreeMap::from([("geometry".to_owned(), model.artifacts[0].clone())]),
            material: Some(AL.to_owned()),
            quantity: Some(1),
            units: BTreeMap::new(),
        },
    ));
    let revision = digest(&made, "revision");
    ok(shop.agent(
        "acme",
        Command::InspectGeometry {
            revision: revision.clone(),
            role: "geometry".to_owned(),
            cross_check: None,
        },
    ));
    ok(shop.agent(
        "acme",
        Command::CheckDfm {
            revision: revision.clone(),
        },
    ));
    ok(shop.agent("acme", Command::ProposeOptions { revision })).metadata["options"]
        .as_array()
        .unwrap()
        .clone()
}

/// The 30 mm hole is cut back to what the longest tool that fits reaches, not
/// to the reach of the narrowest.
#[test]
fn a_deep_hole_is_cut_back_no_further_than_the_longest_tool_needs() {
    let offered = options(&[(10.0, 10.0), (20.0, 25.0)], TALL_BLIND_HOLE);
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0]["change"]["kind"], "hole");
    assert_eq!(offered[0]["change"]["depth_mm"], 25.0);
    assert_eq!(offered[0]["change"]["diameter_mm"], 20.0);
}

/// A 100 x 170 mm plate on a mill that travels 180 x 140 fits once turned.
#[test]
fn a_part_that_fits_once_turned_is_told_to_turn_before_shrinking() {
    let found = findings(&[(20.0, 25.0)], PLATE_ALONG_Y);
    assert_eq!(found.len(), 1);
    let fixes = found[0]["remediation"]["fixes"].as_array().unwrap();
    assert_eq!(fixes[0]["kind"], "turn_model");
    assert_eq!(fixes[0]["about"], serde_json::json!(["Z"]));
    assert_eq!(fixes[1]["kind"], "shrink_axis");
    let offered = options(&[(20.0, 25.0)], PLATE_ALONG_Y);
    assert_eq!(offered.len(), 1);
    assert_eq!(
        offered[0]["change"],
        serde_json::json!({"kind": "turn", "about": ["Z"]})
    );
    assert_eq!(offered[0]["remaining_findings"], serde_json::json!([]));
    assert!(
        offered[0]["after"]["total"]["ex_gst_cents"]
            .as_i64()
            .unwrap()
            > 0
    );
}

/// An ordinary email is read, confirmed and quoted. Its signature asks nothing,
/// and the finish it asks for in passing is handed back, not lost.
#[test]
fn an_ordinary_email_does_not_block_its_own_quote() {
    let shop = Shop::new();
    shop.create_plate();
    let email = "Hi,\n\nMaterial: 6061-T6\nQty: 25\nAnodise black, deburr all edges.\n\nJo Smith\nPh 021 555 0199\n14 Queen Street, Auckland 1010\n";
    let file = ok(shop.staff(
        "acme",
        Command::AddArtifact {
            bytes: email.as_bytes().to_vec(),
            media_type: "text/plain".to_owned(),
            name: None,
        },
    ));
    let read = ok(shop.staff(
        "acme",
        Command::ReadIntake {
            part: plate(),
            artifact: file.artifacts[0].clone(),
        },
    ));
    assert_eq!(read.metadata["questions"], serde_json::json!([]));
    assert_eq!(
        read.metadata["unread_lines"][1],
        serde_json::json!({"line": 5, "text": "Anodise black, deburr all edges."})
    );
    assert!(
        read.findings[0].contains("5 lines were not read"),
        "{read:#?}"
    );
    for requirement in read.metadata["requirements"].as_array().unwrap() {
        ok(shop.staff(
            "acme",
            Command::ConfirmRequirement {
                requirement: Digest::parse(requirement.as_str().unwrap()).unwrap(),
                feature: None,
            },
        ));
    }
    ok(shop.agent("acme", submit("q", 25, ServiceTier::Standard)));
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

/// A standard order of 60 plates (1,201.8 minutes: 3 days on the mill, 6 in all)
/// is promised for Tuesday 30 December. Rush work confirmed later goes ahead of
/// it. The shop is told when that costs it its date; the promise stands.
#[test]
fn a_rush_order_names_the_standard_orders_it_leaves_past_their_dates() {
    let shop = Shop::new();
    let queue = || ok(shop.staff("shop", Command::Order(OrderCommand::ShopQueue)));
    let inbox = || ok(shop.staff("shop", Command::Order(OrderCommand::ShopInbox)));
    let standard = shop.confirmed("acme", 60, ServiceTier::Standard);
    let promised = &standard.metadata["committed_ship_at_ms"];
    assert_eq!(*promised, MONDAY + 8 * DAY);
    let late = digest(&standard, "order");
    shop.wait(HOUR);
    // One plate more, 20 minutes, still fits in the third day.
    let small = shop.confirmed("small", 1, ServiceTier::Expedite);
    assert!(small.findings.is_empty(), "{small:#?}");
    assert!(queue().findings.is_empty());

    // Sixty more take 2,423.7 minutes in all: 6 days on the mill, 9 in all.
    shop.wait(HOUR);
    let rush = shop.confirmed("rush", 60, ServiceTier::Expedite);
    let seen = [queue(), inbox()];
    for answer in [&rush, &seen[0], &seen[1]] {
        assert_eq!(answer.findings.len(), 1, "{answer:#?}");
        assert!(
            answer.findings[0].starts_with(&format!(
                "1 standard order(s) no longer fit the date they were promised, because expedite orders went ahead of them: {late} of acme (promised 2025-12-30, now 2026-01-02)."
            )),
            "{answer:#?}"
        );
        let row = &answer.metadata["overruns"][0];
        assert_eq!(row["order"], late.as_str());
        assert_eq!(row["promised_business_days"], 6);
        assert_eq!(row["needed_business_days"], 9);
        assert_eq!(row["expected_ship_at_ms"], MONDAY + 11 * DAY);
    }
    let state = shop.hub.state(&TenantId::parse("acme").unwrap()).unwrap();
    let kept = state.orders.orders[&late].confirmation.as_ref().unwrap();
    assert_eq!(kept.committed_ship_at_ms, promised.as_u64());

    // A job on the machine is not overtaken by rush work confirmed after that.
    // With the first rush order cancelled, it fits its date again.
    ok(shop.staff("rush", cancel(&digest(&rush, "order"))));
    assert!(queue().findings.is_empty());
    ok(shop.staff("acme", advance(&late, OrderStatus::InProduction)));
    shop.wait(HOUR);
    let after = shop.confirmed("after", 60, ServiceTier::Expedite);
    assert!(after.findings.is_empty(), "{after:#?}");
    assert!(queue().findings.is_empty());
    shop.verify();
}

/// Where rush work goes ahead of none of the queue, it delays nobody.
#[test]
fn a_rush_order_that_passes_nobody_names_nobody() {
    let mut book = price_book();
    let schedule = book.lead_time.as_mut().unwrap();
    schedule
        .expedite
        .as_mut()
        .unwrap()
        .queue_bypass_basis_points = 0;
    let shop = Shop::with(mill(), book);
    shop.confirmed("acme", 60, ServiceTier::Standard);
    shop.wait(HOUR);
    let rush = shop.confirmed("rush", 60, ServiceTier::Expedite);
    assert!(rush.findings.is_empty(), "{rush:#?}");
}

/// A customer's agent that confirms a rush order learns what it does to that
/// customer's own orders, and nothing of anyone else's.
#[test]
fn a_customer_is_told_only_of_its_own_orders_past_their_dates() {
    let shop = Shop::new();
    shop.confirmed("other", 30, ServiceTier::Standard);
    let own = digest(&shop.confirmed("acme", 30, ServiceTier::Standard), "order");
    shop.wait(HOUR);
    ok(shop.staff(
        "acme",
        declare(OrderMandateContent {
            max_order_ex_gst_cents: 10_000_000,
            ..fifty_dollars_an_order()
        }),
    ));
    let quote = ok(shop.agent("acme", submit("rush", 120, ServiceTier::Expedite)));
    let order = ok(shop.agent("acme", intent(&digest(&quote, "quote"), "rush")));
    let rush = ok(shop.agent("acme", confirm(&digest(&order, "order"))));
    let rows = rush.metadata["overruns"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert_eq!(rows[0]["order"], own.as_str());
    assert!(!format!("{rush:?}").contains("other"), "{rush:#?}");
    let queue = ok(shop.staff("shop", Command::Order(OrderCommand::ShopQueue)));
    assert_eq!(queue.metadata["overruns"].as_array().unwrap().len(), 2);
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
