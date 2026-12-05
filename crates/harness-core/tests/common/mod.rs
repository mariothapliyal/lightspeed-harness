//! Helpers shared by the product development proofs. Each is the one copy of
//! a helper that several test files wrote out identically. A file that needs
//! something different keeps its own, which takes the place of this one.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::assembly::{
    AssemblyFacts, AssemblyWorker, InstanceFacts, Overlap, PartFacts, PlacedPart, TreePart,
};
use harness_core::build::LineRef;
use harness_core::design::WorkerId;
use harness_core::event::{Event, EventKind, FsEventLog};
use harness_core::hub::Clock;
use harness_core::product::{Item, ProductCommand, ProductEvent};
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, BuildId, Command, Context, Digest, Error, Hub, ProductId, Role, TenantId, ToolResult,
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
