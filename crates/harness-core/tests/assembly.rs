//! Product development step 6 proof: fixture assemblies with a known clash, a
//! wrong hole pattern, a short screw and a known mass each give the expected
//! result, each check fails on its planted fault, and a STEP assembly imports
//! with the right lines and quantities.
//!
//! The geometry worker here is a stand-in that understands boxes with
//! vertical holes, so the hub's decisions are tested on facts that follow
//! from where the parts are placed. See docs/19-product-development.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;

use harness_core::assembly::{
    AssemblyCheckContent, AssemblyCommand, AssemblyEvent, AssemblyFacts, AssemblyWorker, Hole,
    InstanceFacts, Overlap, PartFacts, PlacedPart, TreePart,
};
use harness_core::design::{FileBytes, WorkerId};
use harness_core::product::{ProductCommand, ProductEvent};
use harness_core::state::TenantState;
use harness_core::verification::{Outcome, VerificationCommand};
use harness_core::{
    ActorId, Command, Context, Digest, Error, Hub, PartId, ProductId, Role, TenantId, ToolResult,
};
use serde_json::{json, Value};

mod common;
use common::*;

/// A box centred on its own origin, with holes along Z given as
/// [x, y, z of the lower end, diameter, length].
fn block(size: [f64; 3], holes: &[[f64; 5]]) -> Vec<u8> {
    serde_json::to_vec(&json!({ "size": size, "holes": holes })).unwrap()
}

struct StandIn {
    /// Reports one instance too few, as a broken worker might.
    broken: bool,
}

impl AssemblyWorker for StandIn {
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
            let holes: Vec<Vec<f64>> = shape["holes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|hole| {
                    hole.as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_f64().unwrap())
                        .collect()
                })
                .collect();
            let drilled: f64 = holes
                .iter()
                .map(|h| std::f64::consts::PI * h[3] * h[3] / 4.0 * h[4])
                .sum();
            facts.parts.push(PartFacts {
                // A shape marked "invalid" stands in for a solid that is not closed.
                valid: shape.get("invalid").is_none(),
                volume_mm3: size[0] * size[1] * size[2] - drilled,
            });
            for (number, placement) in part.placements.iter().enumerate() {
                let at = [placement[0][3], placement[1][3], placement[2][3]];
                // Turns a point or a direction with the raw matrix, not normalised, as the real worker does.
                let turn = |v: [f64; 3]| -> [f64; 3] {
                    [0, 1, 2].map(|row| (0..3).map(|col| placement[row][col] * v[col]).sum())
                };
                boxes.push((
                    [
                        at[0] - size[0] / 2.0,
                        at[1] - size[1] / 2.0,
                        at[2] - size[2] / 2.0,
                    ],
                    [
                        at[0] + size[0] / 2.0,
                        at[1] + size[1] / 2.0,
                        at[2] + size[2] / 2.0,
                    ],
                ));
                facts.instances.push(InstanceFacts {
                    part: index,
                    placement: number,
                    holes: holes
                        .iter()
                        .map(|h| {
                            let origin = turn([h[0], h[1], h[2]]);
                            Hole {
                                origin_mm: [
                                    origin[0] + at[0],
                                    origin[1] + at[1],
                                    origin[2] + at[2],
                                ],
                                axis: turn([0.0, 0.0, 1.0]),
                                diameter_mm: h[3],
                                length_mm: h[4],
                            }
                        })
                        .collect(),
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
        if self.broken {
            facts.instances.pop();
        }
        Ok(facts)
    }

    fn read_assembly(&self, step: &[u8]) -> Result<Vec<TreePart>, Error> {
        let tree: Value = serde_json::from_slice(step)
            .map_err(|_| Error::invalid("STEP assembly", "the stand-in cannot read this file"))?;
        Ok(tree["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|part| TreePart {
                name: part["name"].as_str().unwrap().to_owned(),
                step: serde_json::to_vec(&part["shape"]).unwrap(),
                placements: part["at"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|at| {
                        let at: Vec<f64> = at
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| v.as_f64().unwrap())
                            .collect();
                        [
                            [1.0, 0.0, 0.0, at[0]],
                            [0.0, 1.0, 0.0, at[1]],
                            [0.0, 0.0, 1.0, at[2]],
                        ]
                    })
                    .collect(),
            })
            .collect())
    }
}

fn hub(root: &Path, worker: Option<StandIn>) -> Hub {
    let hub =
        Hub::with_clock(root, Box::new(FixedClock)).with_shop(TenantId::parse("shop").unwrap());
    match worker {
        Some(worker) => hub.with_assembly_worker(Box::new(worker)),
        None => hub,
    }
}

fn actor(tenant: &str, name: &str) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse(name).unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn mario() -> Context {
    actor("lightspeed", "mario")
}

fn product(hub: &Hub, command: ProductCommand) -> ToolResult {
    hub.execute(&mario(), Command::Product(command))
}

fn assembly(hub: &Hub, command: AssemblyCommand) -> ToolResult {
    product(hub, ProductCommand::Assembly(command))
}

/// Stores a shape as a part revision in 6061, and returns the revision.
fn part(hub: &Hub, id: &str, shape: Vec<u8>, parent: Option<Digest>) -> Digest {
    let part = PartId::parse(id).unwrap();
    if parent.is_none() {
        ok(hub.execute(
            &mario(),
            Command::CreatePart {
                part: part.clone(),
                name: id.into(),
            },
        ));
    }
    let geometry = ok(hub.execute(
        &mario(),
        Command::AddArtifact {
            bytes: shape,
            media_type: "model/step".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    digest(
        &ok(hub.execute(
            &mario(),
            Command::CreateRevision {
                part,
                parent,
                artifacts: BTreeMap::from([("geometry".to_owned(), geometry)]),
                material: Some("6061-T6".into()),
                quantity: None,
                units: BTreeMap::new(),
            },
        )),
        "revision",
    )
}

const PITCH: [[f64; 2]; 4] = [[-40.0, -20.0], [-40.0, 20.0], [40.0, -20.0], [40.0, 20.0]];

/// A 12 mm base with four 4.2 mm holes, 10 mm deep from the top face.
fn base(shift: f64) -> Vec<u8> {
    let holes: Vec<[f64; 5]> = PITCH
        .iter()
        .map(|p| [p[0] + shift, p[1], -4.0, 4.2, 10.0])
        .collect();
    block([100.0, 60.0, 12.0], &holes)
}

/// A 10 mm cover with four 5.5 mm through holes.
fn cover() -> Vec<u8> {
    let holes: Vec<[f64; 5]> = PITCH
        .iter()
        .map(|p| [p[0], p[1], -5.0, 5.5, 10.0])
        .collect();
    block([100.0, 60.0, 10.0], &holes)
}

struct Fixture {
    base: Digest,
    cover: Digest,
}

fn fixture(hub: &Hub) -> Fixture {
    let shop = actor("shop", "mario");
    ok(hub.execute(
        &shop,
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
    for (id, length, thread) in [
        ("m5x16", 16, "M5"),
        ("m5x12", 12, "M5"),
        ("m7x16", 16, "M7"),
    ] {
        catalogue(
            hub,
            id,
            json!({
                "name": id, "class": "screw", "standard": "ISO 4762",
                "attributes": { "thread": { "text": thread }, "length": { "value": length, "unit": "mm" }, "mass": { "value": 2.5, "unit": "g" } }
            }),
        );
    }
    ok(product(
        hub,
        ProductCommand::Create {
            product: ProductId::parse("box").unwrap(),
            name: "Bolted box".into(),
        },
    ));
    let fixture = Fixture {
        base: part(hub, "base", base(0.0), None),
        cover: part(hub, "cover", cover(), None),
    };
    // A new interface names lines the product's latest revision holds.
    ok(product(
        hub,
        ProductCommand::Revise {
            change: None,
            product: ProductId::parse("box").unwrap(),
            parent: None,
            lines: serde_json::from_value(json!([
                { "designator": "A1", "item": { "part_revision": fixture.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make" },
                { "designator": "A2", "item": { "part_revision": fixture.cover }, "quantity": { "value": 1, "unit": "each" }, "route": "make" },
                { "designator": "F1", "item": { "catalogue": "m5x16" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }
            ]))
            .unwrap(),
        },
    ));
    ok(assembly(
        hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(json!({
                "product": "box", "name": "cover-to-base", "a": "A2", "b": "A1", "holes": 4,
                "fastener": { "screw": "F1", "min_engagement_mm": 5 }
            }))
            .unwrap(),
        },
    ));
    fixture
}

/// The box's latest revision: the fixture records one so its interface names
/// lines a revision holds.
fn latest_box(hub: &Hub) -> Option<Digest> {
    hub.state(&mario().tenant).unwrap().products.products[&ProductId::parse("box").unwrap()]
        .revisions
        .last()
        .cloned()
}

/// Records a revision of the box and runs the assembly checks on it.
fn check(
    hub: &Hub,
    base: &Digest,
    cover: &Digest,
    cover_at: Value,
    screw: &str,
) -> (Digest, ToolResult) {
    let state = hub.state(&mario().tenant).unwrap();
    let parent = state.products.products[&ProductId::parse("box").unwrap()]
        .revisions
        .last()
        .cloned();
    let mut cover_line = json!({ "designator": "A2", "item": { "part_revision": cover }, "quantity": { "value": 1, "unit": "each" }, "route": "make" });
    if !cover_at.is_null() {
        cover_line["placements"] = json!([{ "at": cover_at }]);
    }
    let revision = digest(
        &ok(product(
            hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent,
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": base }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }] },
                    cover_line,
                    { "designator": "F1", "item": { "catalogue": screw }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(
        hub,
        AssemblyCommand::Check {
            revision: revision.clone(),
        },
    ));
    (revision, checked)
}

fn outcome(result: &ToolResult, check: &str) -> (String, String) {
    let found = result.metadata["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["check"] == check)
        .unwrap_or_else(|| panic!("no check {check} in {result:#?}"));
    (
        found["outcome"].as_str().unwrap().to_owned(),
        found["finding"].as_str().unwrap().to_owned(),
    )
}

fn passed(result: &ToolResult, check: &str) -> bool {
    outcome(result, check).0 == "passed"
}

#[test]
fn a_sound_assembly_passes_and_each_check_fails_on_its_planted_fault() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);

    // The cover sits on the base: base top at z = 6, cover from 6 to 16.
    let (sound, result) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16");
    for name in ["interface:cover-to-base", "fastener:cover-to-base", "mass"] {
        assert!(passed(&result, name), "{name}: {result:#?}");
    }
    // The screws are a catalogue item with no geometry: the hub cannot place
    // them, so completeness and interference are uncertain, not passed.
    assert_eq!(result.metadata["passed"], false, "{result:#?}");
    let screws = "the hub cannot check this line: F1 (a catalogue item, with no geometry)";
    assert_eq!(
        outcome(&result, "completeness"),
        ("uncertain".to_owned(), format!("Not checked: {screws}."))
    );
    assert_eq!(
        outcome(&result, "interference"),
        (
            "uncertain".to_owned(),
            format!("No clash among the placed items, but not checked: {screws}.")
        )
    );
    // A known mass. Base: 72000 less four holes of pi * 2.1^2 * 10. Cover: 60000 less four of pi * 2.75^2 * 10.
    // In 6061 at 2700 kg/m3, plus four screws of 2.5 g.
    let pi = std::f64::consts::PI;
    let grams = ((72_000.0 - 4.0 * pi * 2.1 * 2.1 * 10.0)
        + (60_000.0 - 4.0 * pi * 2.75 * 2.75 * 10.0))
        * 2.7e-3
        + 10.0;
    assert!(
        (result.metadata["mass_g"].as_f64().unwrap() - grams).abs() < 0.002,
        "{} vs {grams}",
        result.metadata["mass_g"]
    );
    // The facts the worker reported are stored as the evidence.
    let state = hub.state(&mario().tenant).unwrap();
    let record = state.products.assembly.latest(&sound).unwrap();
    assert_eq!(result.artifacts[0], record.content.facts);
    assert!(record.content.price_book.is_some());
    let stored: Value = serde_json::from_slice(
        &hub.artifact(&mario().tenant, &record.content.facts)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stored["instances"].as_array().unwrap().len(), 2);

    // Planted clash: the cover is sunk 2 mm into the base. 100 x 60 x 2 = 12000 mm3.
    let (_, clash) = check(&hub, &f.base, &f.cover, json!([0, 0, 9]), "m5x16");
    assert_eq!(clash.metadata["passed"], false);
    let (state_of, finding) = outcome(&clash, "interference");
    assert_eq!(state_of, "failed");
    assert_eq!(finding, "A1#1 and A2#1 share 12000.000 mm3.");
    assert!(clash
        .findings
        .iter()
        .any(|finding| finding.starts_with("interference:")));

    // Planted wrong hole pattern: the base's holes are 2 mm off.
    let shifted = part(&hub, "base", base(2.0), Some(f.base.clone()));
    let (_, pattern) = check(&hub, &shifted, &f.cover, json!([0, 0, 11]), "m5x16");
    let (state_of, finding) = outcome(&pattern, "interface:cover-to-base");
    assert_eq!(state_of, "failed");
    assert!(
        finding.starts_with("0 pair(s) of holes are in line"),
        "{finding}"
    );
    // With the pattern wrong the joint is not judged: it does not pass by default.
    assert_eq!(outcome(&pattern, "fastener:cover-to-base").0, "uncertain");
    assert_eq!(outcome(&pattern, "interference").0, "uncertain");

    // Planted short screw: 12 mm through a 10 mm cover leaves 2 mm engaged; 5 is needed.
    let (_, short) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x12");
    let (state_of, finding) = outcome(&short, "fastener:cover-to-base");
    assert_eq!(state_of, "failed");
    assert!(
        finding.contains("leaving 2.000 mm of thread engaged; at least 5 is needed"),
        "{finding}"
    );
    assert!(passed(&short, "interface:cover-to-base"));

    // A thread size with no listed clearance hole is not judged, and so does not pass.
    let (_, unlisted) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m7x16");
    assert_eq!(outcome(&unlisted, "fastener:cover-to-base").0, "uncertain");

    // A line that is not placed cannot be checked. That is uncertain, not a pass.
    let (_, unplaced) = check(&hub, &f.base, &f.cover, Value::Null, "m5x16");
    assert_eq!(
        outcome(&unplaced, "completeness"),
        (
            "uncertain".to_owned(),
            "Not checked: not placed: A2; the hub cannot check this line: F1 (a catalogue item, with no geometry).".to_owned()
        )
    );
    assert_eq!(outcome(&unplaced, "interference").0, "uncertain");
    assert_eq!(outcome(&unplaced, "interface:cover-to-base").0, "uncertain");
    assert_eq!(unplaced.metadata["passed"], false);
    // Its mass is still known: mass does not depend on placement.
    assert!(passed(&unplaced, "mass"));

    // All of it replays from the log.
    let live = hub.state(&mario().tenant).unwrap();
    let reopened = self::hub(dir.path(), None);
    assert_eq!(reopened.state(&mario().tenant).unwrap(), live);
    assert_eq!(reopened.verify(&mario().tenant).unwrap(), live);
    let shown = ok(assembly(
        &reopened,
        AssemblyCommand::Show {
            revision: sound.clone(),
        },
    ));
    assert_eq!(
        shown.metadata["record"]["content"]["checks"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    refused(
        &assembly(&reopened, AssemblyCommand::Check { revision: sound }),
        "no assembly worker",
    );
}

#[test]
fn requirements_are_verified_from_the_assembly_check_of_the_exact_revision() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let require = |statement: &str, check: Value| {
        let added = ok(product(
            &hub,
            ProductCommand::Verify(VerificationCommand::AddRequirement {
                content: serde_json::from_value(json!({ "product": "box", "statement": statement, "source": "Brief", "method": "analysis", "check": check })).unwrap(),
            }),
        ));
        let requirement = digest(&added, "requirement");
        ok(product(
            &hub,
            ProductCommand::Verify(VerificationCommand::ConfirmRequirement {
                requirement: requirement.clone(),
            }),
        ));
        requirement
    };
    let clear = require("No two parts clash.", json!({ "check": "no_interference" }));
    let joints = require(
        "Every joint is sound.",
        json!({ "check": "interfaces_match" }),
    );
    let light = require(
        "Weighs at most 400 g.",
        json!({ "check": "mass_at_most", "grams": 400 }),
    );
    let lighter = require(
        "Weighs at most 300 g.",
        json!({ "check": "mass_at_most", "grams": 300 }),
    );
    let states = |revision: &Digest| -> BTreeMap<String, String> {
        ok(product(
            &hub,
            ProductCommand::Verify(VerificationCommand::RunChecks {
                revision: revision.clone(),
            }),
        ));
        let matrix = ok(product(
            &hub,
            ProductCommand::Verify(VerificationCommand::Matrix {
                revision: revision.clone(),
            }),
        ));
        matrix.metadata["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["requirement"].as_str().unwrap().to_owned(),
                    row["state"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };

    let (sound, _) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16");
    let on_sound = states(&sound);
    // The screws have no geometry, so interference is not proved with them in.
    assert_eq!(on_sound[clear.as_str()], "uncertain");
    assert_eq!(on_sound[joints.as_str()], "verified_by_analysis");
    assert_eq!(on_sound[light.as_str()], "verified_by_analysis");
    assert_eq!(on_sound[lighter.as_str()], "failed");

    let (sunk, _) = check(&hub, &f.base, &f.cover, json!([0, 0, 9]), "m5x12");
    let on_sunk = states(&sunk);
    assert_eq!(on_sunk[clear.as_str()], "failed");
    assert_eq!(on_sunk[joints.as_str()], "failed");

    // With only placed parts, no clash is proved.
    let parts_only = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: Some(sunk.clone()),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }] },
                    { "designator": "A2", "item": { "part_revision": f.cover }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 11] }] }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    ok(assembly(
        &hub,
        AssemblyCommand::Check {
            revision: parts_only.clone(),
        },
    ));
    assert_eq!(states(&parts_only)[clear.as_str()], "verified_by_analysis");

    // A revision nobody has run the assembly checks on proves nothing.
    let unchecked = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: Some(parts_only),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let on_unchecked = states(&unchecked);
    assert_eq!(on_unchecked[clear.as_str()], "uncertain");
    assert_eq!(on_unchecked[light.as_str()], "uncertain");
}

#[test]
fn a_step_assembly_imports_as_one_line_per_distinct_part() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    ok(product(
        &hub,
        ProductCommand::Create {
            product: ProductId::parse("stack").unwrap(),
            name: "Stack".into(),
        },
    ));
    let shape = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    // One base, then three covers under two different names, then a second thing called "Cover" that is not one.
    let file = serde_json::to_vec(&json!({ "parts": [
        { "name": "Base Plate", "shape": shape(base(0.0)), "at": [[0, 0, 0]] },
        { "name": "Cover", "shape": shape(cover()), "at": [[0, 0, 11], [0, 0, 21], [0, 0, 31]] },
        { "name": "Cover", "shape": shape(block([10.0, 10.0, 5.0], &[])), "at": [[0, 0, 38.5]] }
    ]}))
    .unwrap();
    let import = |bytes: &[u8]| {
        assembly(
            &hub,
            AssemblyCommand::ImportStep {
                change: None,
                product: ProductId::parse("stack").unwrap(),
                step: FileBytes(bytes.to_vec()),
            },
        )
    };

    let imported = ok(import(&file));
    assert_eq!(
        imported.metadata["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| (
                line["designator"].as_str().unwrap(),
                line["part"].as_str().unwrap(),
                line["quantity"].as_u64().unwrap(),
                line["reused"].as_bool().unwrap()
            ))
            .collect::<Vec<_>>(),
        // Two different parts with one name are two lines, each with its own part.
        [
            ("A001", "base-plate", 1, false),
            ("A002", "cover", 3, false),
            ("A003", "cover-2", 1, false)
        ]
    );
    let revision = digest(&imported, "product_revision");
    let state = hub.state(&mario().tenant).unwrap();
    let lines = &state.products.revisions[&revision].lines;
    assert_eq!(lines[1].quantity.value.to_string(), "3");
    assert_eq!(
        serde_json::to_value(&lines[1].placements).unwrap(),
        json!([{ "at": ["0", "0", "11"] }, { "at": ["0", "0", "21"] }, { "at": ["0", "0", "31"] }])
    );
    // The parts keep the file they came from.
    let cover_revision = &state.revisions[&digest_of(&imported, 1)];
    assert!(cover_revision.artifacts.contains_key("assembly_source"));

    // Imported placements are real: the checks run on them straight away.
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    assert!(passed(&checked, "completeness"));
    assert!(passed(&checked, "interference"));

    // The same geometry again is the same parts, whatever the file calls them.
    let renamed = String::from_utf8(file.clone())
        .unwrap()
        .replace("Base Plate", "Bottom");
    let again = ok(import(renamed.as_bytes()));
    assert!(again.metadata["lines"]
        .as_array()
        .unwrap()
        .iter()
        .all(|line| line["reused"] == true));
    assert_eq!(again.metadata["lines"][0]["part"], "base-plate");
    assert_eq!(hub.state(&mario().tenant).unwrap().parts.len(), 3);

    refused(&import(br#"{"parts":[]}"#), "0 distinct part(s)");
    refused(&import(b"not a step file"), "cannot read this file");
    refused(
        &assembly(
            &hub,
            AssemblyCommand::ImportStep {
                change: None,
                product: ProductId::parse("missing").unwrap(),
                step: FileBytes(file),
            },
        ),
        "not found",
    );
}

fn digest_of(imported: &ToolResult, line: usize) -> Digest {
    Digest::parse(
        imported.metadata["lines"][line]["part_revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn bad_interfaces_placements_and_worker_facts_are_refused_and_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: true }));
    let f = fixture(&hub);
    let before = hub.state(&mario().tenant).unwrap();
    let interface = |change: &dyn Fn(&mut Value)| {
        let mut content =
            json!({ "product": "box", "name": "lid", "a": "A2", "b": "A1", "holes": 4 });
        change(&mut content);
        assembly(
            &hub,
            AssemblyCommand::DefineInterface {
                content: serde_json::from_value(content).unwrap(),
            },
        )
    };
    let lines = |placements: Value| {
        product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 2, "unit": "each" }, "route": "make", "placements": placements }
                ]))
                .unwrap(),
            },
        )
    };
    let cases = [
        (interface(&|c| c["product"] = json!("missing")), "not found"),
        (interface(&|c| c["b"] = json!("A2")), "same line"),
        (interface(&|c| c["holes"] = json!(0)), "no holes"),
        (
            interface(&|c| c["name"] = json!("lid to base")),
            "letters, digits",
        ),
        (
            interface(&|c| c["fastener"] = json!({ "screw": "F1", "min_engagement_mm": 0 })),
            "zero",
        ),
        (
            interface(
                &|c| *c = json!({ "product": "box", "name": "cover-to-base", "a": "A2", "b": "A1", "holes": 4, "fastener": { "screw": "F1", "min_engagement_mm": 5 } }),
            ),
            "already defined",
        ),
        // Two items need two placements, and a rotation must be a rotation.
        (
            lines(json!([{ "at": [0, 0, 0] }])),
            "1 placement(s) for a quantity of 2",
        ),
        (
            lines(
                json!([{ "at": [0, 0, 0] }, { "at": [0, 0, 20], "rotation": [[1, 1, 0], [0, 1, 0], [0, 0, 1]] }]),
            ),
            "not a rotation",
        ),
        (
            assembly(
                &hub,
                AssemblyCommand::Check {
                    revision: Digest::of(b"missing"),
                },
            ),
            "not found",
        ),
        (
            assembly(
                &hub,
                AssemblyCommand::Show {
                    revision: Digest::of(b"missing"),
                },
            ),
            "not found",
        ),
    ];
    for (result, needle) in &cases {
        refused(result, needle);
    }
    assert_eq!(hub.state(&mario().tenant).unwrap(), before);

    // A worker whose facts do not cover every instance is not believed.
    let revision = digest(
        &ok(lines(json!([{ "at": [0, 0, 0] }, { "at": [0, 0, 20] }]))),
        "product_revision",
    );
    let seq = hub.state(&mario().tenant).unwrap().seq;
    refused(
        &assembly(
            &hub,
            AssemblyCommand::Check {
                revision: revision.clone(),
            },
        ),
        "facts are malformed",
    );
    refused(
        &assembly(&hub, AssemblyCommand::Show { revision }),
        "none is recorded",
    );
    assert_eq!(hub.state(&mario().tenant).unwrap().seq, seq);

    let customer = Context {
        role: Role::Customer,
        ..mario()
    };
    let closed = hub.execute(
        &customer,
        Command::Product(ProductCommand::Assembly(AssemblyCommand::Check {
            revision: Digest::of(b"x"),
        })),
    );
    refused(&closed, "staff only");
}

/// Appends `record`, signed by `who`, straight to the log and replays it.
fn forge(root: &Path, who: &str, record: AssemblyEvent) -> Result<TenantState, Error> {
    common::forge(root, who, ProductEvent::Assembly { record })
}

#[test]
fn a_check_is_out_of_date_once_the_interfaces_change() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let (sound, _) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16");
    let product = ProductId::parse("box").unwrap();
    let current = |hub: &Hub| {
        let current = hub
            .state(&mario().tenant)
            .unwrap()
            .products
            .assembly
            .is_current(&sound, &product);
        // assembly.show says the same, with a finding when it is not current.
        let shown = ok(assembly(
            hub,
            AssemblyCommand::Show {
                revision: sound.clone(),
            },
        ));
        assert_eq!(shown.metadata["current"], current, "{shown:#?}");
        assert_eq!(
            shown
                .findings
                .iter()
                .any(|finding| finding.contains("out of date")),
            !current
        );
        current
    };
    assert!(current(&hub));
    let state = hub.state(&mario().tenant).unwrap();
    assert!(state
        .products
        .assembly
        .latest(&sound)
        .unwrap()
        .content
        .interfaces
        .is_some());

    // The joint is redefined with two holes: the stored check was judged against four.
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(json!({
                "product": "box", "name": "cover-to-base", "a": "A2", "b": "A1", "holes": 2
            }))
            .unwrap(),
        },
    ));
    assert!(!current(&hub));
    // A new interface also makes it out of date.
    ok(assembly(
        &hub,
        AssemblyCommand::Check {
            revision: sound.clone(),
        },
    ));
    assert!(current(&hub));
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(json!({
                "product": "box", "name": "side", "a": "A2", "b": "A1", "holes": 1
            }))
            .unwrap(),
        },
    ));
    assert!(!current(&hub));
    // A revision never checked is not current either.
    assert!(!hub
        .state(&mario().tenant)
        .unwrap()
        .products
        .assembly
        .is_current(&Digest::of(b"never"), &product));

    // A record with no interface digest, as builds before it was kept wrote
    // it, replays, and is out of date while the product has interfaces.
    let state = hub.state(&mario().tenant).unwrap();
    let mut content = state
        .products
        .assembly
        .latest(&sound)
        .unwrap()
        .content
        .clone();
    content.interfaces = None;
    let replayed = forge(
        dir.path(),
        "mario",
        AssemblyEvent::Checked {
            content: content.clone(),
        },
    )
    .unwrap();
    assert!(!replayed.products.assembly.is_current(&sound, &product));

    // A record that names other interfaces fails replay.
    content.interfaces = Some(Digest::of(b"other interfaces"));
    let error = forge(dir.path(), "mario", AssemblyEvent::Checked { content }).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("other than the product's interfaces"),
        "{error}"
    );
}

#[test]
fn a_forged_check_with_no_checks_fails_replay() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let (sound, _) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16");
    let state = hub.state(&mario().tenant).unwrap();
    let mut content = state
        .products
        .assembly
        .latest(&sound)
        .unwrap()
        .content
        .clone();
    content.checks.clear();
    let error = forge(dir.path(), "mario", AssemblyEvent::Checked { content }).unwrap_err();
    assert!(error.to_string().contains("records no checks"), "{error}");
}

#[test]
fn lines_the_hub_cannot_check_or_nothing_placed_are_uncertain_not_passed() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    fixture(&hub);
    // Only bought screws: nothing is placed and nothing is checked.
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "F1", "item": { "catalogue": "m5x16" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    assert_eq!(checked.metadata["passed"], false);
    let (state_of, finding) = outcome(&checked, "completeness");
    assert_eq!(state_of, "uncertain");
    assert!(
        finding.contains("the hub cannot check this line: F1 (a catalogue item")
            && finding.contains("nothing was placed"),
        "{finding}"
    );
    assert_eq!(outcome(&checked, "interference").0, "uncertain");
}

#[test]
fn only_a_named_person_redefines_an_interface_when_planned_and_on_replay() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    fixture(&hub);
    let agent = actor("lightspeed", "agent-1");
    let define = |who: &Context, content: Value| {
        hub.execute(
            who,
            Command::Product(ProductCommand::Assembly(AssemblyCommand::DefineInterface {
                content: serde_json::from_value(content).unwrap(),
            })),
        )
    };
    let weaker =
        json!({ "product": "box", "name": "cover-to-base", "a": "A2", "b": "A1", "holes": 2 });
    // An agent may define a new interface, but not loosen one already defined.
    ok(define(
        &agent,
        json!({ "product": "box", "name": "side", "a": "A2", "b": "A1", "holes": 1 }),
    ));
    let seq = hub.state(&mario().tenant).unwrap().seq;
    refused(&define(&agent, weaker.clone()), "not a declared approver");
    assert_eq!(hub.state(&mario().tenant).unwrap().seq, seq);

    // The same redefinition written straight to the log fails replay.
    let error = forge(
        dir.path(),
        "agent-1",
        AssemblyEvent::InterfaceDefined {
            content: serde_json::from_value(weaker.clone()).unwrap(),
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("not a declared approver"),
        "{error}"
    );
}

#[test]
fn a_named_person_may_redefine_an_interface() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    fixture(&hub);
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(json!({ "product": "box", "name": "cover-to-base", "a": "A2", "b": "A1", "holes": 2 })).unwrap(),
        },
    ));
    hub.verify(&mario().tenant).unwrap();
}

#[test]
fn holes_of_turned_parts_pair_when_the_rotation_is_written_to_four_places() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    // Both parts turned 30 degrees about X, the rotation written to four
    // decimals; the cover sits 11 mm along the turned Z axis.
    let turned = json!([[1, 0, 0], [0, 0.866, -0.5], [0, 0.5, 0.866]]);
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0], "rotation": turned }] },
                    { "designator": "A2", "item": { "part_revision": f.cover }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, -5.5, 9.526], "rotation": turned }] }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    let (state_of, finding) = outcome(&checked, "interface:cover-to-base");
    assert_eq!(state_of, "passed", "{finding}");
    assert!(finding.starts_with("4 pair(s)"), "{finding}");
}

fn import_stack(hub: &Hub, parts: Value) -> ToolResult {
    assembly(
        hub,
        AssemblyCommand::ImportStep {
            change: None,
            product: ProductId::parse("stack").unwrap(),
            step: FileBytes(serde_json::to_vec(&json!({ "parts": parts })).unwrap()),
        },
    )
}

fn create_stack(hub: &Hub) {
    ok(product(
        hub,
        ProductCommand::Create {
            product: ProductId::parse("stack").unwrap(),
            name: "Stack".into(),
        },
    ));
}

#[test]
fn a_step_assembly_of_a_thousand_parts_imports_in_designator_order() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    create_stack(&hub);
    let parts: Vec<Value> = (0..1000)
        .map(|index| {
            let size = 10.0 + f64::from(index) / 100.0;
            json!({ "name": format!("p{index}"), "shape": { "size": [size, 10.0, 1.0], "holes": [] }, "at": [[0, 0, index * 2]] })
        })
        .collect();
    let imported = ok(import_stack(&hub, json!(parts)));
    let revision = digest(&imported, "product_revision");
    let state = hub.state(&mario().tenant).unwrap();
    let lines = &state.products.revisions[&revision].lines;
    assert_eq!(lines.len(), 1000);
    assert!(lines
        .windows(2)
        .all(|pair| pair[0].designator < pair[1].designator));
    assert!(lines.iter().any(|line| line.designator.as_str() == "A1000"));
}

#[test]
fn a_re_import_keeps_designators_and_names_the_lines_it_did_not_carry_over() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    fixture(&hub);
    create_stack(&hub);
    let shape = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let base_part = json!({ "name": "Base", "shape": shape(base(0.0)), "at": [[0, 0, 0]] });
    let cover_part = json!({ "name": "Cover", "shape": shape(cover()), "at": [[0, 0, 11]] });
    let first = ok(import_stack(&hub, json!([base_part, cover_part])));
    let first_revision = digest(&first, "product_revision");
    // A person adds the screws by hand.
    let state = hub.state(&mario().tenant).unwrap();
    let mut lines = serde_json::to_value(&state.products.revisions[&first_revision].lines).unwrap();
    lines.as_array_mut().unwrap().push(json!({ "designator": "F1", "item": { "catalogue": "m5x16" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }));
    ok(product(
        &hub,
        ProductCommand::Revise {
            change: None,
            product: ProductId::parse("stack").unwrap(),
            parent: Some(first_revision),
            lines: serde_json::from_value(lines).unwrap(),
        },
    ));

    // The CAD file gains a part, listed first.
    let washer = json!({ "name": "Washer", "shape": { "size": [5.0, 5.0, 1.0], "holes": [] }, "at": [[0, 0, 20]] });
    let again = ok(import_stack(&hub, json!([washer, base_part, cover_part])));
    let by_name: BTreeMap<String, String> = again.metadata["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| {
            (
                line["name"].as_str().unwrap().to_owned(),
                line["designator"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(by_name["Base"], "A001");
    assert_eq!(by_name["Cover"], "A002");
    assert_eq!(by_name["Washer"], "A003");
    assert_eq!(again.metadata["not_carried_over"], json!(["F1"]));
    assert!(
        again
            .findings
            .iter()
            .any(|finding| finding.contains("F1") && finding.contains("product.revise")),
        "{again:#?}"
    );
}

/// The designator each named part of an import was given.
fn designators(imported: &ToolResult) -> BTreeMap<String, String> {
    imported.metadata["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| {
            (
                line["name"].as_str().unwrap().to_owned(),
                line["designator"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn a_new_part_never_takes_a_designator_an_interface_names_or_an_earlier_revision_used() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    create_stack(&hub);
    let boxed = |name: &str, size: f64, z: f64| json!({ "name": name, "shape": { "size": [size, 10.0, 1.0], "holes": [] }, "at": [[0, 0, z]] });
    let (p, q, r, s) = (
        boxed("P", 10.0, 0.0),
        boxed("Q", 11.0, 2.0),
        boxed("R", 12.0, 4.0),
        boxed("S", 13.0, 6.0),
    );
    let first = designators(&ok(import_stack(&hub, json!([p, q, r]))));
    assert_eq!(first["Q"], "A002");
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(
                json!({ "product": "stack", "name": "p-to-q", "a": "A001", "b": "A002", "holes": 1 }),
            )
            .unwrap(),
        },
    ));
    // Q leaves the file, then a new part S is listed before Q returns.
    let second = ok(import_stack(&hub, json!([p, r])));
    assert_eq!(second.metadata["not_carried_over"], json!(["A002"]));
    let third = designators(&ok(import_stack(&hub, json!([s, p, r, q]))));
    assert_eq!(third["P"], "A001");
    assert_eq!(third["R"], "A003");
    assert_ne!(third["S"], "A002", "{third:?}");
    assert_ne!(third["Q"], "A002", "{third:?}");
}

#[test]
fn a_kept_designator_is_matched_on_the_exact_part_revision_first() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    create_stack(&hub);
    // Two lines hold two revisions of one part; the file holds only the second.
    let shifted = part(&hub, "base", base(2.0), Some(f.base.clone()));
    ok(product(
        &hub,
        ProductCommand::Revise {
            change: None,
            product: ProductId::parse("stack").unwrap(),
            parent: None,
            lines: serde_json::from_value(json!([
                { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }] },
                { "designator": "A5", "item": { "part_revision": shifted }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 20] }] }
            ]))
            .unwrap(),
        },
    ));
    let shape: Value = serde_json::from_slice(&base(2.0)).unwrap();
    let imported = ok(import_stack(
        &hub,
        json!([{ "name": "Base", "shape": shape, "at": [[0, 0, 20]] }]),
    ));
    assert_eq!(designators(&imported)["Base"], "A5", "{imported:#?}");
    assert_eq!(imported.metadata["not_carried_over"], json!(["A1"]));
}

#[test]
fn two_interfaces_on_one_screw_line_need_screws_for_both() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(json!({
                "product": "box", "name": "again", "a": "A2", "b": "A1", "holes": 4,
                "fastener": { "screw": "F1", "min_engagement_mm": 5 }
            }))
            .unwrap(),
        },
    ));
    let (_, checked) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16");
    for name in ["fastener:cover-to-base", "fastener:again"] {
        let (state_of, finding) = outcome(&checked, name);
        assert_eq!(state_of, "failed", "{name}: {finding}");
        assert!(
            finding.contains("4 screw(s) for 8 hole pair(s)"),
            "{finding}"
        );
    }
}

#[test]
fn a_mass_too_large_to_hold_is_not_known_and_planning_does_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let huge = part(&hub, "huge", block([1e200, 1.0, 1.0], &[]), None);
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": huge }, "quantity": { "value": 2, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }, { "at": [0, 0, 10] }] },
                    { "designator": "A2", "item": { "part_revision": f.cover }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 20] }] }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    let (state_of, finding) = outcome(&checked, "mass");
    assert_eq!(state_of, "uncertain");
    assert!(finding.contains("too large"), "{finding}");
    assert_eq!(checked.metadata["mass_g"], Value::Null);
}

#[test]
fn imported_geometry_is_exact_whatever_media_type_its_bytes_were_first_stored_under() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    create_stack(&hub);
    let shape: Value = serde_json::from_slice(&cover()).unwrap();
    // The same bytes were stored earlier as something else.
    ok(hub.execute(
        &mario(),
        Command::AddArtifact {
            bytes: serde_json::to_vec(&shape).unwrap(),
            media_type: "application/octet-stream".into(),
            name: None,
        },
    ));
    let imported = ok(import_stack(
        &hub,
        json!([{ "name": "Cover", "shape": shape, "at": [[0, 0, 0]] }]),
    ));
    let checked = ok(assembly(
        &hub,
        AssemblyCommand::Check {
            revision: digest(&imported, "product_revision"),
        },
    ));
    assert!(passed(&checked, "completeness"), "{checked:#?}");
}

#[test]
fn a_long_clash_list_is_cut_and_says_how_many_more_pairs_there_were() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    // A hundred covers in one place: 4950 pairs share volume.
    let placements: Vec<Value> = (0..100).map(|_| json!({ "at": [0, 0, 0] })).collect();
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "A2", "item": { "part_revision": f.cover }, "quantity": { "value": 100, "unit": "each" }, "route": "make", "placements": placements }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    let (state_of, finding) = outcome(&checked, "interference");
    assert_eq!(state_of, "failed");
    assert!(finding.len() < 1200, "{} bytes", finding.len());
    assert!(finding.contains(" more pair(s)"), "{finding}");
}

#[test]
fn an_invalid_solid_fails_interference_and_a_part_with_no_material_has_no_mass() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let mut open_box: Value = serde_json::from_slice(&cover()).unwrap();
    open_box["invalid"] = json!(true);
    let broken = part(
        &hub,
        "open-box",
        serde_json::to_vec(&open_box).unwrap(),
        None,
    );
    let plain = PartId::parse("plain").unwrap();
    ok(hub.execute(
        &mario(),
        Command::CreatePart {
            part: plain.clone(),
            name: "plain".into(),
        },
    ));
    let geometry = ok(hub.execute(
        &mario(),
        Command::AddArtifact {
            bytes: block([10.0, 10.0, 10.0], &[]),
            media_type: "model/step".into(),
            name: None,
        },
    ))
    .artifacts[0]
        .clone();
    let unmade = digest(
        &ok(hub.execute(
            &mario(),
            Command::CreateRevision {
                part: plain,
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), geometry)]),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        )),
        "revision",
    );
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }] },
                    { "designator": "A2", "item": { "part_revision": broken }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 11] }] },
                    { "designator": "A3", "item": { "part_revision": unmade }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 50] }] }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    assert_eq!(
        outcome(&checked, "interference"),
        ("failed".to_owned(), "Not valid solids: A2.".to_owned())
    );
    let (state_of, finding) = outcome(&checked, "mass");
    assert_eq!(state_of, "uncertain");
    assert!(
        finding.starts_with("No mass is known for this line: A3."),
        "{finding}"
    );
    assert_eq!(checked.metadata["mass_g"], Value::Null);
}

#[test]
fn unit_symbols_in_capitals_are_read_and_a_unit_not_understood_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    for (id, length, mass) in [("m5x16-caps", "MM", "G"), ("m5x16-odd", "Mm", "Mg")] {
        catalogue(
            &hub,
            id,
            json!({
                "name": id, "class": "screw", "standard": "ISO 4762",
                "attributes": { "thread": { "text": "M5" }, "length": { "value": 16, "unit": length }, "mass": { "value": 2.5, "unit": mass } }
            }),
        );
    }
    let (_, caps) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16-caps");
    assert!(passed(&caps, "fastener:cover-to-base"), "{caps:#?}");
    assert!(passed(&caps, "mass"), "{caps:#?}");
    let (_, odd) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16-odd");
    let (state_of, finding) = outcome(&odd, "fastener:cover-to-base");
    assert_eq!(state_of, "uncertain");
    assert!(finding.contains("\"Mm\""), "{finding}");
    let (state_of, finding) = outcome(&odd, "mass");
    assert_eq!(state_of, "uncertain");
    assert!(finding.contains("\"Mg\""), "{finding}");
}

#[test]
fn a_new_interface_names_lines_the_latest_revision_holds() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    fixture(&hub);
    let ghost = json!({ "product": "box", "name": "ghost", "a": "Z1", "b": "Z2", "holes": 1 });
    let seq = hub.state(&mario().tenant).unwrap().seq;
    refused(
        &assembly(
            &hub,
            AssemblyCommand::DefineInterface {
                content: serde_json::from_value(ghost.clone()).unwrap(),
            },
        ),
        "Z1",
    );
    assert_eq!(hub.state(&mario().tenant).unwrap().seq, seq);
    // Before a product has a revision, interfaces may be agreed ahead of design.
    create_stack(&hub);
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(
                json!({ "product": "stack", "name": "agreed", "a": "A2", "b": "A1", "holes": 1 }),
            )
            .unwrap(),
        },
    ));
    // Written straight to the log, it fails replay.
    let error = forge(
        dir.path(),
        "mario",
        AssemblyEvent::InterfaceDefined {
            content: serde_json::from_value(ghost).unwrap(),
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("Z1"), "{error}");
}

#[test]
fn an_interface_whose_lines_are_not_in_the_revision_gives_no_check_result() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    // A revision without the cover: the cover-to-base interface does not apply.
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }] }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    let checks = checked.metadata["checks"].as_array().unwrap();
    assert!(
        !checks
            .iter()
            .any(|check| check["check"].as_str().unwrap().starts_with("interface:")),
        "{checks:#?}"
    );
    let left_out = checked.metadata["interfaces_left_out"].to_string();
    assert!(left_out.contains("cover-to-base"), "{checked:#?}");
    assert!(
        checked
            .findings
            .iter()
            .any(|finding| finding.contains("cover-to-base") && finding.contains("A2")),
        "{:?}",
        checked.findings
    );
}

#[test]
fn a_re_import_keeps_the_part_revision_the_product_holds() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    fixture(&hub);
    create_stack(&hub);
    let shape = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let file = |cover_height: f64| {
        serde_json::to_vec(&json!({ "parts": [
            { "name": "Base Plate", "shape": shape(base(0.0)), "at": [[0, 0, 0]] },
            { "name": "Cover", "shape": shape(block([10.0, 10.0, cover_height], &[])), "at": [[0, 0, 20]] }
        ]}))
        .unwrap()
    };
    let import = |bytes: Vec<u8>| {
        ok(assembly(
            &hub,
            AssemblyCommand::ImportStep {
                change: None,
                product: ProductId::parse("stack").unwrap(),
                step: FileBytes(bytes),
            },
        ))
    };
    let first = import(file(5.0));
    let imported = digest_of(&first, 0);
    // A person records newer revisions of the base with the same geometry
    // and a material, until the latest is not the lowest digest of them, so
    // a scan in digest order would pick another one.
    let state = hub.state(&mario().tenant).unwrap();
    let geometry = state.revisions[&imported].artifacts["geometry"].clone();
    let base_part = state.revisions[&imported].part.clone();
    let mut chain = vec![imported.clone()];
    for material in ["6061-T6", "7075-T6", "5083", "6082", "2024"] {
        let made = ok(hub.execute(
            &mario(),
            Command::CreateRevision {
                part: base_part.clone(),
                parent: chain.last().cloned(),
                artifacts: BTreeMap::from([("geometry".to_owned(), geometry.clone())]),
                material: Some(material.into()),
                quantity: None,
                units: BTreeMap::new(),
            },
        ));
        chain.push(Digest::parse(made.metadata["revision"].as_str().unwrap()).unwrap());
        if chain.iter().min() != chain.last() {
            break;
        }
    }
    let latest = chain.last().unwrap().clone();
    assert_ne!(chain.iter().min(), Some(&latest));
    // The product moves to it, and a person sets the base's route and note.
    ok(product(
        &hub,
        ProductCommand::Update {
            product: ProductId::parse("stack").unwrap(),
            change: None,
        },
    ));
    let state = hub.state(&mario().tenant).unwrap();
    let parent = state.products.products[&ProductId::parse("stack").unwrap()]
        .revisions
        .last()
        .cloned()
        .unwrap();
    let mut lines = state.products.revisions[&parent].lines.clone();
    assert_eq!(
        lines[0].item,
        harness_core::product::Item::PartRevision(latest.clone())
    );
    lines[0].route = harness_core::product::Route::BuyCustom;
    lines[0].note = Some("Bought from the plate supplier.".into());
    ok(product(
        &hub,
        ProductCommand::Revise {
            change: None,
            product: ProductId::parse("stack").unwrap(),
            parent: Some(parent),
            lines,
        },
    ));
    // The CAD file changes the cover only, and is imported again.
    let again = import(file(6.0));
    let revision = digest(&again, "product_revision");
    let line = hub.state(&mario().tenant).unwrap().products.revisions[&revision].lines[0].clone();
    assert_eq!(line.item, harness_core::product::Item::PartRevision(latest));
    // A kept line keeps its route and note.
    assert_eq!(line.route, harness_core::product::Route::BuyCustom);
    assert_eq!(
        line.note.as_deref(),
        Some("Bought from the plate supplier.")
    );
}

#[test]
fn a_screw_line_not_counted_in_whole_items_leaves_the_joint_uncertain() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    { "designator": "A1", "item": { "part_revision": f.base }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 0] }] },
                    { "designator": "A2", "item": { "part_revision": f.cover }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, 11] }] },
                    { "designator": "F1", "item": { "catalogue": "m5x16" }, "quantity": { "value": 10, "unit": "g" }, "route": "buy" }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    let checked = ok(assembly(&hub, AssemblyCommand::Check { revision }));
    let (state_of, finding) = outcome(&checked, "fastener:cover-to-base");
    assert_eq!(state_of, "uncertain", "{finding}");
    assert!(finding.contains("whole"), "{finding}");
}

#[test]
fn a_part_name_the_worker_gives_blank_or_too_long_refuses_the_import_and_names_the_part() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    fixture(&hub);
    create_stack(&hub);
    let shape = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let long = format!("Bracket {}", "x".repeat(300));
    for (name, needle) in [
        ("   ", "part 2 of the file has a blank name"),
        (long.as_str(), "Bracket xxx"),
    ] {
        let seq = hub.state(&mario().tenant).unwrap().seq;
        let result = import_stack(
            &hub,
            json!([
                { "name": "Base Plate", "shape": shape(base(0.0)), "at": [[0, 0, 0]] },
                { "name": name, "shape": shape(block([10.0, 10.0, 5.0], &[])), "at": [[0, 0, 20]] }
            ]),
        );
        refused(&result, needle);
        assert!(
            !result.summary.contains("artifact name"),
            "{}",
            result.summary
        );
        assert_eq!(hub.state(&mario().tenant).unwrap().seq, seq);
    }
}

/// A block of the base's or the cover's size with these holes at each corner,
/// each as [bottom, diameter, length] from the block's middle.
fn cornered(thickness: f64, steps: &[[f64; 3]], more: &[[f64; 5]]) -> Vec<u8> {
    let mut holes: Vec<[f64; 5]> = PITCH
        .iter()
        .flat_map(|p| steps.iter().map(|s| [p[0], p[1], s[0], s[1], s[2]]))
        .collect();
    holes.extend(more);
    block([100.0, 60.0, thickness], &holes)
}

#[test]
fn a_fastener_check_passes_only_a_joint_whose_stack_holds() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    catalogue(
        &hub,
        "m5x20",
        json!({ "name": "m5x20", "class": "screw", "standard": "ISO 4762", "attributes": { "thread": { "text": "M5" }, "length": { "value": 20, "unit": "mm" } } }),
    );
    catalogue(
        &hub,
        "csk",
        json!({ "name": "Countersunk screw", "class": "screw", "attributes": { "thread": { "text": "M5" }, "length": { "value": 16, "unit": "mm" } } }),
    );
    let fastener = "fastener:cover-to-base";
    let expect = |base: &Digest, at: f64, screw: &str, state: &str, says: &str| {
        let (_, checked) = check(&hub, base, &f.cover, json!([0, 0, at]), screw);
        let (found, finding) = outcome(&checked, fastener);
        assert_eq!(found, state, "{finding}");
        assert!(finding.contains(says), "{finding}");
        // The holes are in line in every case.
        assert!(passed(&checked, "interface:cover-to-base"));
    };
    expect(
        &f.base,
        11.0,
        "m5x16",
        "passed",
        "engage side A1 by 6.000 mm, at least 5 mm",
    );
    // A pilot hole no M5 screw enters, and one that leaves it no thread.
    let small = part(
        &hub,
        "base",
        cornered(12.0, &[[-4.0, 1.0, 10.0]], &[]),
        Some(f.base.clone()),
    );
    expect(
        &small,
        11.0,
        "m5x16",
        "failed",
        "too small for an M5 thread",
    );
    let large = part(
        &hub,
        "base",
        cornered(12.0, &[[-4.0, 4.95, 10.0]], &[]),
        Some(small),
    );
    expect(&large, 11.0, "m5x16", "failed", "leaves 0.025 mm of thread");
    // 4 mm between the parts: 16 - 10 - 4 = 2 mm. A longer screw reaches
    // across it, but nothing says what is there.
    expect(&f.base, 15.0, "m5x16", "failed", "leaving 2.000 mm");
    expect(
        &f.base,
        15.0,
        "m5x20",
        "uncertain",
        "4.000 mm between the two holes",
    );
    expect(&f.base, 1011.0, "m5x16", "failed", "leaving 0.000 mm");
    // Under the base, whose blind holes open at the top.
    expect(&f.base, -11.0, "m5x20", "uncertain", "solid metal");
    expect(&f.base, 11.0, "csk", "uncertain", "countersunk");
    // Told by its standard alone; one that states no head is not guessed.
    for (id, content, says) in [
        (
            "torx",
            json!({ "name": "M5 x 16", "class": "screw", "standard": "ISO 14581" }),
            "countersunk",
        ),
        (
            "plain",
            json!({ "name": "M5 x 16", "class": "screw" }),
            "nothing says what head the screw has",
        ),
    ] {
        let mut content = content;
        content["attributes"] =
            json!({ "thread": { "text": "M5" }, "length": { "value": 16, "unit": "mm" } });
        catalogue(&hub, id, content);
        expect(&f.base, 11.0, id, "uncertain", says);
    }
}

#[test]
fn screws_dowels_and_counterbores_between_two_parts_are_each_judged_as_what_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    // Two 5 mm dowels beside the four screws, a counterbore for each screw
    // head, and relief cut round each thread.
    let dowels = |bottom: f64| {
        [
            [-40.0, 0.0, bottom, 5.0, 10.0],
            [40.0, 0.0, bottom, 5.0, 10.0],
        ]
    };
    let base = part(
        &hub,
        "base",
        cornered(12.0, &[[-4.0, 4.2, 9.5], [5.5, 5.5, 0.5]], &dowels(-4.0)),
        Some(f.base.clone()),
    );
    let cover = part(
        &hub,
        "cover",
        cornered(10.0, &[[-5.0, 5.5, 4.5], [-0.5, 10.0, 5.5]], &dowels(-5.0)),
        Some(f.cover.clone()),
    );
    let (_, screwed) = check(&hub, &base, &cover, json!([0, 0, 11]), "m5x12");
    let (state_of, finding) = outcome(&screwed, "interface:cover-to-base");
    assert_eq!(state_of, "passed", "{finding}");
    assert!(
        finding.contains("2 other pair(s) in line are not part of it"),
        "{finding}"
    );
    // 12 mm less 4.5 mm of cover under the head and 0.5 mm of relief.
    let (state_of, finding) = outcome(&screwed, "fastener:cover-to-base");
    assert_eq!(state_of, "passed", "{finding}");
    assert!(finding.contains("by 7.000 mm"), "{finding}");

    // The dowels have an interface of their own, named from either side.
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(
                json!({ "product": "box", "name": "dowels", "a": "A1", "b": "A2", "holes": 2 }),
            )
            .unwrap(),
        },
    ));
    let (_, both) = check(&hub, &base, &cover, json!([0, 0, 11.0]), "m5x16");
    for name in ["interface:cover-to-base", "interface:dowels"] {
        assert!(passed(&both, name), "{name}: {both:#?}");
    }
    // A pattern that is wrong still fails: one screw hole is missing.
    let three = PITCH[..3]
        .iter()
        .map(|p| [p[0], p[1], -4.0, 4.2, 10.0])
        .chain(dowels(-4.0))
        .collect::<Vec<[f64; 5]>>();
    let short = part(&hub, "base", block([100.0, 60.0, 12.0], &three), Some(base));
    let (_, wrong) = check(&hub, &short, &cover, json!([0, 0, 11]), "m5x12");
    let (state_of, finding) = outcome(&wrong, "interface:cover-to-base");
    assert_eq!(state_of, "failed", "{finding}");
    assert!(
        finding.starts_with(
            "5 pair(s) of holes are in line between A2 and A1, 3 of which take an M5 screw"
        ),
        "{finding}"
    );
}

#[test]
fn a_plate_on_the_cover_is_in_the_stack_and_the_finding_says_how_to_declare_it() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let plate = part(&hub, "plate", cornered(4.0, &[[-2.0, 5.5, 4.0]], &[]), None);
    let line = |at: &str, part: &Digest, z: f64| json!({ "designator": at, "item": { "part_revision": part }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, z] }] });
    let revision = digest(
        &ok(product(
            &hub,
            ProductCommand::Revise {
                change: None,
                product: ProductId::parse("box").unwrap(),
                parent: latest_box(&hub),
                lines: serde_json::from_value(json!([
                    line("A1", &f.base, 0.0), line("A2", &f.cover, 11.0), line("A3", &plate, 18.0),
                    { "designator": "F1", "item": { "catalogue": "m5x16" }, "quantity": { "value": 4, "unit": "each" }, "route": "buy" }
                ]))
                .unwrap(),
            },
        )),
        "product_revision",
    );
    // Declared from cover to base, the screw's head would be in the plate.
    let run = || {
        ok(assembly(
            &hub,
            AssemblyCommand::Check {
                revision: revision.clone(),
            },
        ))
    };
    let (state_of, finding) = outcome(&run(), "fastener:cover-to-base");
    assert_eq!(state_of, "uncertain", "{finding}");
    assert!(
        finding.contains("name the outermost part the screw passes through as side A"),
        "{finding}"
    );
    // Declared as it says, the stack is 14 mm and the screw too short.
    ok(assembly(
        &hub,
        AssemblyCommand::DefineInterface {
            content: serde_json::from_value(json!({
                "product": "box", "name": "cover-to-base", "a": "A3", "b": "A1", "holes": 4,
                "fastener": { "screw": "F1", "min_engagement_mm": 5 }
            }))
            .unwrap(),
        },
    ));
    let (state_of, finding) = outcome(&run(), "fastener:cover-to-base");
    assert_eq!(state_of, "failed", "{finding}");
    assert!(finding.contains("passes through 14.000 mm"), "{finding}");
}

#[test]
fn an_assembly_check_whose_joints_were_judged_by_earlier_rules_is_out_of_date() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path(), Some(StandIn { broken: false }));
    let f = fixture(&hub);
    let (revision, _) = check(&hub, &f.base, &f.cover, json!([0, 0, 11]), "m5x16");
    let mut content = hub
        .state(&mario().tenant)
        .unwrap()
        .products
        .assembly
        .latest(&revision)
        .unwrap()
        .content
        .clone();
    assert_eq!(content.rules, 1);
    content.rules = 0;
    let stored = serde_json::to_value(&content).unwrap();
    assert!(stored.get("rules").is_none(), "as earlier builds wrote it");
    let state = forge(dir.path(), "mario", AssemblyEvent::Checked { content }).unwrap();
    assert!(!state
        .products
        .assembly
        .is_current(&revision, &ProductId::parse("box").unwrap()));
    let reopened = self::hub(dir.path(), Some(StandIn { broken: false }));
    let shown = ok(assembly(&reopened, AssemblyCommand::Show { revision }));
    assert_eq!(shown.metadata["current"], false);
    assert!(
        shown.findings[0].contains("judged its screwed joints by earlier rules"),
        "{shown:#?}"
    );
}

#[test]
fn verify_refuses_an_assembly_check_that_its_stored_facts_contradict() {
    // The cover sinks 2 mm into the base, so two parts share volume.
    let forged = |at: f64, change: fn(&mut AssemblyCheckContent)| {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path(), Some(StandIn { broken: false }));
        let f = fixture(&hub);
        let (revision, _) = check(&hub, &f.base, &f.cover, json!([0, 0, at]), "m5x12");
        let state = hub.verify(&mario().tenant).unwrap();
        let latest = state.products.assembly.latest(&revision).unwrap();
        let mut content = latest.content.clone();
        change(&mut content);
        // The log alone cannot tell: the facts are a stored file.
        forge(dir.path(), "agent-1", AssemblyEvent::Checked { content }).unwrap();
        self::hub(dir.path(), None)
            .verify(&mario().tenant)
            .map(|_| ())
            .map_err(|error| error.to_string())
    };
    fn outcome(content: &mut AssemblyCheckContent, name: &str, to: Outcome) {
        let found = content.checks.iter_mut().find(|c| c.check == name);
        found.unwrap().outcome = to;
    }
    let error = forged(9.0, |c| outcome(c, "interference", Outcome::Passed)).unwrap_err();
    assert!(
        error.contains("interference") && error.contains("show a clash"),
        "{error}"
    );
    // So is one that says it was judged by the first rules.
    let error = forged(9.0, |c| {
        outcome(c, "interference", Outcome::Uncertain);
        c.rules = 0;
    })
    .unwrap_err();
    assert!(error.contains("show a clash"), "{error}");
    // The screws, which nobody can place, are never "passed" over.
    let error = forged(11.0, |c| outcome(c, "completeness", Outcome::Passed)).unwrap_err();
    assert!(error.contains("completeness"), "{error}");
    let error = forged(15.0, |c| {
        outcome(c, "fastener:cover-to-base", Outcome::Passed);
    })
    .unwrap_err();
    assert!(error.contains("fastener:cover-to-base"), "{error}");
    let error = forged(11.0, |c| {
        c.checks
            .retain(|check| !check.check.starts_with("fastener:"));
    })
    .unwrap_err();
    assert!(error.contains("a joint is left out"), "{error}");
    // What the facts do give verifies.
    forged(11.0, |_| ()).unwrap();
    // As does an old check, whose joints were judged by other rules.
    forged(15.0, |c| {
        outcome(c, "fastener:cover-to-base", Outcome::Passed);
        c.rules = 0;
    })
    .unwrap();
}
