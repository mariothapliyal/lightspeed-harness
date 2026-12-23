//! What a build with later gate and assembly rules makes of a log this
//! build wrote. The rule numbers are constants, so only a test inside the
//! crate can stand in for one.

#![allow(clippy::unwrap_used)]

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use harness_core::assembly::{
    AssemblyCommand, AssemblyFacts, AssemblyWorker, Hole, InstanceFacts, PartFacts, PlacedPart,
    TreePart,
};
use harness_core::design::WorkerId;
use harness_core::gate::{GateCommand, GateTarget, Level};
use harness_core::product::{Item, ProductCommand};
use harness_core::state::TenantState;
use harness_core::{CatalogueId, Error, Hub, TenantId};
use serde_json::json;

#[path = "../../tests/common/mod.rs"]
mod common;
use common::gates::{
    accept_unchecked_lines, assembly_check, build_one, flat_requirement, gate, inspect, pass,
    revise, Designer,
};
use common::*;

/// A cover on a base, with one M5 joint a 16 mm screw holds.
struct Screwed;

impl AssemblyWorker for Screwed {
    fn id(&self) -> WorkerId {
        Boxes.id()
    }

    fn facts(&self, parts: &[PlacedPart<'_>]) -> Result<AssemblyFacts, Error> {
        assert_eq!(parts.len(), 2);
        let hole = |bottom: f64, diameter_mm: f64| Hole {
            origin_mm: [0.0, 0.0, bottom],
            axis: [0.0, 0.0, 1.0],
            diameter_mm,
            length_mm: 10.0,
        };
        Ok(AssemblyFacts {
            parts: vec![
                PartFacts {
                    valid: true,
                    volume_mm3: 1000.0
                };
                2
            ],
            instances: [hole(6.0, 5.5), hole(-4.0, 4.2)]
                .into_iter()
                .enumerate()
                .map(|(part, hole)| InstanceFacts {
                    part,
                    placement: 0,
                    holes: vec![hole],
                })
                .collect(),
            overlaps: Vec::new(),
        })
    }

    fn read_assembly(&self, _step: &[u8]) -> Result<Vec<TreePart>, Error> {
        Err(Error::invalid("STEP assembly", "not used here"))
    }
}

#[test]
fn a_later_build_reads_a_pass_by_its_own_rules_down_to_the_first_level() {
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START));
    let open = || {
        Hub::with_clock(root.path(), Box::new(ControlledClock(Arc::clone(&clock))))
            .with_shop(TenantId::parse("shop").unwrap())
            .with_assembly_worker(Box::new(Screwed))
            .with_design_worker(Box::new(Designer {
                drift: Arc::default(),
            }))
    };
    let hub = open();
    let f = box_fixture(&hub);
    let plate = |at: &str| {
        json!({ "designator": at, "item": { "part_revision": f.plate }, "quantity": { "value": 1, "unit": "each" },
                "route": "buy_custom", "placements": [{ "at": [0, 0, 0] }] })
    };
    let screws = json!({ "designator": "F1", "item": { "catalogue": "screw" },
                         "quantity": { "value": 1, "unit": "each" }, "route": "buy" });
    let lines = json!([screws, plate("P1"), plate("P2")]);
    let first = digest(&ok(revise(&hub, None, lines, None)), "product_revision");
    let flat = require(&hub, flat_requirement());
    ok(product(
        &hub,
        "mario",
        ProductCommand::Assembly(AssemblyCommand::DefineInterface {
            content: serde_json::from_value(json!({
                "product": "box", "name": "lid", "a": "P1", "b": "P2", "holes": 1,
                "fastener": { "screw": "F1", "min_engagement_mm": 5 }
            }))
            .unwrap(),
        }),
    ));
    ok(pass(&hub, "mario", &first, Level::Concept));
    ok(assembly_check(&hub, &first));
    accept_unchecked_lines(&hub, &first);
    ok(pass(&hub, "mario", &first, Level::Prototype));
    let unit = build_one(
        &hub,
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
    inspect(&hub, &flat, &first, &unit, true);
    let passed = ok(pass(&hub, "mario", &first, Level::Pilot));
    assert_eq!(passed.metadata["basis"]["rules"], super::GATE_RULES);
    let written = honest(root.path());

    crate::rules::in_a_later_build(|| {
        // Pilot rests on prototype, and prototype on an assembly check whose
        // joint the later rules would judge again.
        TenantState::replay(&written).unwrap();
        let hub = open();
        hub.verify(&actor("mario").tenant).unwrap();
        let shown = ok(gate(
            &hub,
            "mario",
            GateCommand::Show {
                target: GateTarget::Revision(first.clone()),
            },
        ));
        let row = &shown.metadata["revisions"][0];
        assert_eq!(row["holds"], "pilot");
        assert_eq!(row["stands_at"], "concept", "{shown:#?}");
        assert_eq!(
            row["levels"][2]["lapsed_because"][0]["key"],
            "assembly:out_of_date"
        );
        // A new check is by the later rules, and the pass still reads.
        ok(assembly_check(&hub, &first));
        let checked = &hub.state(&actor("mario").tenant).unwrap();
        let rules = |state: &TenantState| -> Vec<u32> {
            let checks = &state.products.assembly.checks;
            checks.iter().map(|check| check.content.rules).collect()
        };
        assert_eq!(rules(checked), [1, 2]);
        hub.verify(&actor("mario").tenant).unwrap();
    });

    // This build knows no such rules.
    let refused = TenantState::replay(&honest(root.path())).unwrap_err();
    assert!(
        refused.to_string().contains("assembly rules 2"),
        "{refused}"
    );
}
