//! Helpers shared by the product development proofs. Each is the one copy of
//! a helper that several test files wrote out identically. A file that needs
//! something different keeps its own, which takes the place of this one.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

pub mod gates;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::assembly::{
    AssemblyFacts, AssemblyWorker, InstanceFacts, Overlap, PartFacts, PlacedPart, TreePart,
};
use harness_core::build::LineRef;
use harness_core::design::{
    DesignCommand, FileBytes, ParameterEdit, SourceInput, SubmitInput, WorkerId,
};
use harness_core::event::{Event, EventKind, FsEventLog};
use harness_core::hub::Clock;
use harness_core::product::{Item, ProductCommand, ProductEvent};
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, BuildId, CatalogueId, Command, Context, Digest, Error, Hub, PartId, ProductId, Role,
    TenantId, ToolResult,
};
use serde_json::{json, Value};

pub const START: u64 = 1_796_000_000_000;

pub const DAY_MS: u64 = 86_400_000;

pub struct ControlledClock(pub Arc<AtomicU64>);

impl Clock for ControlledClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

pub struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_796_000_000_000
    }
}

pub fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{result:#?}");
    result
}

pub fn refused(result: &ToolResult, needle: &str) {
    assert!(!result.ok, "accepted: {result:#?}");
    assert!(
        result.summary.contains(needle),
        "{:?} does not mention {needle:?}",
        result.summary
    );
    assert!(result.recovery_hint.is_some());
}

pub fn actor(name: &str) -> Context {
    Context {
        tenant: TenantId::parse("lightspeed").unwrap(),
        actor: ActorId::parse(name).unwrap(),
        role: Role::Staff,
        run: None,
    }
}

pub fn digest(result: &ToolResult, key: &str) -> Digest {
    Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
}

pub fn seq(hub: &Hub) -> u64 {
    hub.state(&actor("mario").tenant).unwrap().seq
}

pub fn product(hub: &Hub, who: &str, command: ProductCommand) -> ToolResult {
    hub.execute(&actor(who), Command::Product(command))
}

pub fn box_id() -> ProductId {
    ProductId::parse("box").unwrap()
}

pub fn lines(plate: &Digest, screws: u64) -> Value {
    json!([
        { "designator": "F1", "item": { "catalogue": "screw" }, "quantity": { "value": screws, "unit": "each" }, "route": "buy" },
        { "designator": "P1", "item": { "part_revision": plate }, "quantity": { "value": 1, "unit": "each" }, "route": "buy_custom", "placements": [{ "at": [0, 0, 0] }] }
    ])
}

pub fn offer(hub: &Hub, spec: Value, capture: &str) -> Digest {
    digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Sourcing(SourcingCommand::RecordOffer {
                spec: serde_json::from_value(spec).unwrap(),
                capture: capture.as_bytes().to_vec(),
                capture_media_type: "text/html".into(),
            }),
        )),
        "offer",
    )
}

/// Reads a box as `{"size": [x, y, z]}` and places it by its translation.
pub struct Boxes;

impl AssemblyWorker for Boxes {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "box-stand-in".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn facts(&self, parts: &[PlacedPart<'_>]) -> Result<AssemblyFacts, Error> {
        let mut facts = AssemblyFacts::default();
        let mut boxes: Vec<([f64; 3], [f64; 3])> = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let shape: Value = serde_json::from_slice(part.step)
                .map_err(|_| Error::invalid("assembly", "the stand-in cannot read this file"))?;
            let size: Vec<f64> = shape["size"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect();
            facts.parts.push(PartFacts {
                valid: true,
                volume_mm3: size[0] * size[1] * size[2],
            });
            for (number, placement) in part.placements.iter().enumerate() {
                let at = [placement[0][3], placement[1][3], placement[2][3]];
                boxes.push((
                    [0, 1, 2].map(|axis| at[axis] - size[axis] / 2.0),
                    [0, 1, 2].map(|axis| at[axis] + size[axis] / 2.0),
                ));
                facts.instances.push(InstanceFacts {
                    part: index,
                    placement: number,
                    holes: Vec::new(),
                });
            }
        }
        for a in 0..boxes.len() {
            for b in a + 1..boxes.len() {
                let shared: f64 = (0..3)
                    .map(|axis| {
                        (boxes[a].1[axis].min(boxes[b].1[axis])
                            - boxes[a].0[axis].max(boxes[b].0[axis]))
                        .max(0.0)
                    })
                    .product();
                if shared > 0.0 {
                    facts.overlaps.push(Overlap {
                        a,
                        b,
                        volume_mm3: shared,
                    });
                }
            }
        }
        Ok(facts)
    }

    fn read_assembly(&self, _step: &[u8]) -> Result<Vec<TreePart>, Error> {
        Err(Error::invalid("STEP assembly", "not used here"))
    }
}

pub fn hub(root: &Path) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock))
}

pub fn on(item: &Item) -> LineRef {
    LineRef {
        item: item.clone(),
        unit: None,
        route: None,
    }
}

pub fn id(text: &str) -> BuildId {
    BuildId::parse(text).unwrap()
}

pub fn revise(hub: &Hub, parent: Option<Digest>, lines: Value) -> Digest {
    digest(
        &ok(product(
            hub,
            "mario",
            ProductCommand::Revise {
                change: None,
                product: stand(),
                parent,
                lines: serde_json::from_value(lines).unwrap(),
            },
        )),
        "product_revision",
    )
}

pub fn verify(hub: &Hub, who: &str, command: VerificationCommand) -> ToolResult {
    product(hub, who, ProductCommand::Verify(command))
}

pub fn stand() -> ProductId {
    ProductId::parse("stand").unwrap()
}

pub fn open(root: &Path, clock: &Arc<AtomicU64>) -> Hub {
    Hub::with_clock(root, Box::new(ControlledClock(Arc::clone(clock))))
}

/// Appends `records`, signed by `who` at `at_ms`, straight to the log of
/// tenant "lightspeed", as a forged or hand-written log would hold them.
pub fn append_forged(root: &Path, who: &str, at_ms: u64, records: Vec<ProductEvent>) -> Vec<Event> {
    FsEventLog::new(root)
        .append_all(
            &actor("mario").tenant,
            &ActorId::parse(who).unwrap(),
            at_ms,
            None,
            records
                .into_iter()
                .map(|record| EventKind::Product { record })
                .collect(),
        )
        .unwrap()
}

/// The log of tenant "lightspeed" as it stands.
pub fn honest(root: &Path) -> Vec<Event> {
    FsEventLog::new(root).read(&actor("mario").tenant).unwrap()
}

/// `honest` followed by `records`, which are appended to the log first.
pub fn forged(
    root: &Path,
    honest: &[Event],
    who: &str,
    at_ms: u64,
    records: Vec<ProductEvent>,
) -> Vec<Event> {
    let mut events = honest.to_vec();
    events.append(&mut append_forged(root, who, at_ms, records));
    events
}

/// Appends `record`, signed by `who`, after the log as it stands and replays
/// the whole.
pub fn forge(root: &Path, who: &str, record: ProductEvent) -> Result<TenantState, Error> {
    TenantState::replay(&forged(root, &honest(root), who, START, vec![record]))
}

/// What `box_fixture` made.
pub struct BoxFixture {
    pub plate: Digest,
    pub submission: Digest,
    pub plate_offer: Digest,
    pub screw_offer: Digest,
}

pub fn screw_offer(hub: &Hub, capture: &str) -> Digest {
    offer(
        hub,
        json!({
            "item": { "catalogue": "screw" }, "supplier": "fastener-co", "url": "https://example.com/screw",
            "price": { "minor_units": 115, "currency": "NZD", "gst": "included" },
            "pack": { "value": 10, "unit": "each" }, "lead_time_days": 3,
            "attributes": { "thread": { "text": "M5" }, "length": { "value": 16, "unit": "mm" }, "mass": { "value": 2.5, "unit": "g" } }
        }),
        capture,
    )
}

pub fn plate_offer(hub: &Hub, plate: &Digest, capture: &str) -> Digest {
    offer(
        hub,
        json!({
            "item": { "part_revision": plate }, "supplier": "cnc-co", "url": "https://example.com/plate",
            "price": { "minor_units": 5000, "currency": "NZD", "gst": "excluded" },
            "pack": { "value": 1, "unit": "each" }, "lead_time_days": 10
        }),
        capture,
    )
}

/// A shop price book, a sourcing policy, a screw with an offer, a plate
/// from a design submission with an offer to make it, and the product.
pub fn box_fixture(hub: &Hub) -> BoxFixture {
    ok(hub.execute(
        &Context {
            tenant: TenantId::parse("shop").unwrap(),
            ..actor("mario")
        },
        Command::DeclarePriceBook {
            content: serde_json::from_value(json!({
                "materials": { "6061-T6": { "density_kg_m3": 2700.0, "price_per_kg_cents": 1000, "removal_rate_mm3_min": 5000.0 } },
                "machine_rate_cents_per_hour": { "mill": 6000 }, "setup_cents": 250, "per_hole_minutes": 0.25,
                "stock_allowance_mm_per_side": 1.0, "gst_basis_points": 1500, "validity_days": 2
            }))
            .unwrap(),
        },
    ));
    ok(declare_policy(hub, "mario", &["mario"]));
    catalogue(
        hub,
        "screw",
        json!({
            "name": "M5 x 16 screw", "class": "screw", "standard": "ISO 4762",
            "attributes": { "thread": { "text": "M5" }, "length": { "value": 16, "unit": "mm" }, "mass": { "value": 2.5, "unit": "g" } }
        }),
    );
    let screw_offer = screw_offer(hub, "<html>screws</html>");
    let submitted = ok(product(
        hub,
        "agent-1",
        ProductCommand::Design(DesignCommand::Submit(Box::new(SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([(
                    "plate.py".to_owned(),
                    FileBytes(b"plate = box(100, 60, 10)".to_vec()),
                )]),
                entry: "plate.py".into(),
            },
            parameters: ParameterEdit::default(),
            outputs: BTreeMap::from([("plate".to_owned(), PartId::parse("plate").unwrap())]),
            base_revisions: BTreeMap::from([("plate".to_owned(), None)]),
            materials: BTreeMap::from([("plate".to_owned(), Some("6061-T6".to_owned()))]),
            quantities: BTreeMap::new(),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        }))),
    ));
    let plate = Digest::parse(
        submitted.metadata["outputs"]["plate"]["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let plate_offer = plate_offer(hub, &plate, "<html>plate</html>");
    ok(product(
        hub,
        "mario",
        ProductCommand::Create {
            product: box_id(),
            name: "Plate with screws".into(),
        },
    ));
    BoxFixture {
        submission: digest(&submitted, "submission"),
        plate,
        plate_offer,
        screw_offer,
    }
}

/// An agent proposes a requirement and mario confirms it; returns its digest.
pub fn require(hub: &Hub, content: Value) -> Digest {
    let requirement = digest(
        &ok(verify(
            hub,
            "agent-1",
            VerificationCommand::AddRequirement {
                content: serde_json::from_value(content).unwrap(),
            },
        )),
        "requirement",
    );
    ok(verify(
        hub,
        "mario",
        VerificationCommand::ConfirmRequirement {
            requirement: requirement.clone(),
        },
    ));
    requirement
}

/// `who` declares a sourcing policy naming `approvers`.
pub fn declare_policy(hub: &Hub, who: &str, approvers: &[&str]) -> ToolResult {
    product(
        hub,
        who,
        ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(
                json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": approvers }),
            )
            .unwrap(),
        }),
    )
}

/// mario adds catalogue item `id` with `content`.
pub fn catalogue(hub: &Hub, id: &str, content: Value) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Sourcing(SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse(id).unwrap(),
            content: serde_json::from_value(content).unwrap(),
        }),
    ));
}
