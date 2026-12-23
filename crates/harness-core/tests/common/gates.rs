//! Helpers of the maturity gate proofs: a world with stand-in design and
//! assembly workers, and the steps that take a revision through its gates.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use harness_core::assembly::AssemblyCommand;
use harness_core::build::{BuildCommand, LineRef, Source, Status};
use harness_core::design::{DesignCommand, DesignWorker, RebuildInput, WorkerId};
use harness_core::gate::{ChangeRequest, GateCommand, Level};
use harness_core::product::{Item, ProductCommand};
use harness_core::verification::VerificationCommand;
use harness_core::{BuildId, CatalogueId, Command, Digest, Error, Hub, TenantId, ToolResult};
use serde_json::{json, Value};

use super::{
    actor, box_id, digest, lines, ok, product, require, BoxFixture, Boxes, ControlledClock, START,
};

/// Builds one plate. When `drift` is set, the bytes differ, as an
/// unrepeatable script's would.
pub struct Designer {
    pub drift: Arc<AtomicBool>,
}

impl DesignWorker for Designer {
    fn id(&self) -> WorkerId {
        WorkerId {
            name: "plate-stand-in".into(),
            version: "1".into(),
            sandboxed: true,
        }
    }

    fn rebuild(&self, _input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        let mut bytes = serde_json::to_vec(&json!({ "size": [100.0, 60.0, 10.0] })).unwrap();
        if self.drift.load(Ordering::Relaxed) {
            bytes.push(b' ');
        }
        Ok(BTreeMap::from([("plate".to_owned(), bytes)]))
    }
}

pub struct World {
    pub hub: Hub,
    pub clock: Arc<AtomicU64>,
    /// While true, the design worker gives other bytes than it did.
    pub drift: Arc<AtomicBool>,
    pub root: tempfile::TempDir,
}

pub fn world() -> World {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let drift = Arc::new(AtomicBool::new(false));
    let hub = open(root.path(), &clock, &drift);
    World {
        hub,
        clock,
        drift,
        root,
    }
}

pub fn open(root: &Path, clock: &Arc<AtomicU64>, drift: &Arc<AtomicBool>) -> Hub {
    Hub::with_clock(root, Box::new(ControlledClock(Arc::clone(clock))))
        .with_shop(TenantId::parse("shop").unwrap())
        .with_assembly_worker(Box::new(Boxes))
        .with_design_worker(Box::new(Designer {
            drift: Arc::clone(drift),
        }))
}

pub fn gate(hub: &Hub, who: &str, command: GateCommand) -> ToolResult {
    product(hub, who, ProductCommand::Gate(command))
}

pub fn check(hub: &Hub, revision: &Digest, level: Level) -> ToolResult {
    ok(gate(
        hub,
        "agent-1",
        GateCommand::Check {
            revision: revision.clone(),
            level,
        },
    ))
}

pub fn pass(hub: &Hub, who: &str, revision: &Digest, level: Level) -> ToolResult {
    gate(
        hub,
        who,
        GateCommand::Pass {
            revision: revision.clone(),
            level,
        },
    )
}

pub fn accept(hub: &Hub, who: &str, revision: &Digest, level: Level, key: &str) -> ToolResult {
    gate(
        hub,
        who,
        GateCommand::Accept {
            revision: revision.clone(),
            level,
            key: key.to_owned(),
            reason: "The cost is checked by analysis from offers; a unit cannot measure it."
                .to_owned(),
        },
    )
}

/// The two findings an assembly check gives for a line the hub cannot open,
/// such as the catalogue screws of the fixture.
pub const UNCHECKED_LINES: [&str; 2] = [
    "assembly:completeness:uncertain",
    "assembly:interference:uncertain",
];

/// A named person accepts that the hub could not check the bought lines.
pub fn accept_unchecked_lines(hub: &Hub, revision: &Digest) {
    for key in UNCHECKED_LINES {
        ok(accept(hub, "mario", revision, Level::Prototype, key));
    }
}

pub fn keys(result: &ToolResult, which: &str) -> BTreeSet<String> {
    result.metadata[which]
        .as_array()
        .unwrap()
        .iter()
        .map(|condition| condition["key"].as_str().unwrap().to_owned())
        .collect()
}

pub fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

pub fn revise(
    hub: &Hub,
    parent: Option<&Digest>,
    lines: Value,
    change: Option<ChangeRequest>,
) -> ToolResult {
    product(
        hub,
        "agent-1",
        ProductCommand::Revise {
            product: box_id(),
            parent: parent.cloned(),
            lines: serde_json::from_value(lines).unwrap(),
            change,
        },
    )
}

pub fn cost_requirement() -> Value {
    json!({ "product": "box", "statement": "Costs at most $100.00 ex GST to buy one.", "source": "Brief",
            "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 10000 } })
}

pub fn flat_requirement() -> Value {
    json!({ "product": "box", "statement": "The plate is flat within 0.1 mm.", "source": "Brief", "method": "inspection" })
}

pub fn assume(hub: &Hub, question: &str, revision: &Digest) -> Digest {
    digest(
        &ok(product(
            hub,
            "agent-1",
            ProductCommand::Verify(VerificationCommand::RecordAssumption {
                content: serde_json::from_value(
                    json!({ "product": "box", "question": question, "assumed": "Yes." }),
                )
                .unwrap(),
                revisions: vec![revision.clone()],
            }),
        )),
        "assumption",
    )
}

pub fn answer(hub: &Hub, assumption: &Digest, answer: Option<&str>) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Verify(VerificationCommand::AnswerAssumption {
            assumption: assumption.clone(),
            answer: answer.map(str::to_owned),
        }),
    ));
}

pub fn rebuild(hub: &Hub, submission: &Digest) -> ToolResult {
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Design(DesignCommand::Rebuild {
            submission: submission.clone(),
        }),
    ))
}

pub fn assembly_check(hub: &Hub, revision: &Digest) -> ToolResult {
    product(
        hub,
        "agent-1",
        ProductCommand::Assembly(AssemblyCommand::Check {
            revision: revision.clone(),
        }),
    )
}

pub fn line(item: Item) -> LineRef {
    LineRef {
        item,
        unit: None,
        route: None,
    }
}

/// Builds one unit of a revision, every line received against an offer.
pub fn build_one(hub: &Hub, id: &str, revision: &Digest, offers: &[(Item, &Digest)]) -> BuildId {
    let build = BuildId::parse(id).unwrap();
    ok(product(
        hub,
        "mario",
        ProductCommand::Build(BuildCommand::Start {
            build: build.clone(),
            revision: revision.clone(),
            quantity: 1,
        }),
    ));
    for (item, offer) in offers {
        ok(product(
            hub,
            "mario",
            ProductCommand::Build(BuildCommand::SetStatus {
                build: build.clone(),
                line: line(item.clone()),
                status: Status::Received,
                source: Some(Source::Offer {
                    offer: (*offer).clone(),
                    order_reference: None,
                }),
            }),
        ));
    }
    ok(product(
        hub,
        "mario",
        ProductCommand::Build(BuildCommand::Finish {
            build: build.clone(),
        }),
    ));
    build
}

pub fn inspect(hub: &Hub, requirement: &Digest, revision: &Digest, build: &BuildId, passed: bool) {
    let data = ok(hub.execute(
        &actor("agent-1"),
        Command::AddArtifact {
            bytes: format!("flatness of {build}: passed {passed}").into_bytes(),
            media_type: "text/csv".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RecordResult {
            content: serde_json::from_value(json!({
                "requirement": requirement, "product_revision": revision, "passed": passed,
                "finding": if passed { "0.04 mm across the face." } else { "0.30 mm across the face." },
                "build": build, "artifact": data
            }))
            .unwrap(),
        }),
    ));
}

/// A revision that holds prototype, with a finished build, a measured pass
/// for the flatness requirement and a cost requirement verified by analysis
/// that a named person accepted. Returns the revision and the cost requirement.
pub fn ready_for_pilot(hub: &Hub, f: &BoxFixture) -> (Digest, Digest) {
    let first = digest(
        &ok(revise(hub, None, lines(&f.plate, 4), None)),
        "product_revision",
    );
    let cost = require(hub, cost_requirement());
    let flat = require(hub, flat_requirement());
    ok(pass(hub, "mario", &first, Level::Concept));
    ok(assembly_check(hub, &first));
    accept_unchecked_lines(hub, &first);
    ok(pass(hub, "mario", &first, Level::Prototype));
    let unit = build_one(
        hub,
        "unit-1",
        &first,
        &[
            (Item::PartRevision(f.plate.clone()), &f.plate_offer),
            (
                Item::Catalogue(CatalogueId::parse("screw").unwrap()),
                &f.screw_offer,
            ),
        ],
    );
    inspect(hub, &flat, &first, &unit, true);
    ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::RunChecks {
            revision: first.clone(),
        }),
    ));
    ok(accept(
        hub,
        "mario",
        &first,
        Level::Pilot,
        &format!("requirement:{cost}:not_measured"),
    ));
    assert_eq!(check(hub, &first, Level::Pilot).metadata["passed"], true);
    (first, cost)
}

pub fn matrix_state(hub: &Hub, revision: &Digest, requirement: &Digest) -> String {
    let matrix = ok(product(
        hub,
        "agent-1",
        ProductCommand::Verify(VerificationCommand::Matrix {
            revision: revision.clone(),
        }),
    ));
    matrix.metadata["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["requirement"] == json!(requirement))
        .unwrap()["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

pub fn define_joint(hub: &Hub, holes: u32) {
    ok(product(
        hub,
        "mario",
        ProductCommand::Assembly(AssemblyCommand::DefineInterface {
            content: serde_json::from_value(
                json!({ "product": "box", "name": "joint", "a": "P1", "b": "F1", "holes": holes }),
            )
            .unwrap(),
        }),
    ));
}
