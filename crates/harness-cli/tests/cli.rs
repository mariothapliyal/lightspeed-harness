//! The `lsh` binary: its arguments and exit codes.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::process::Command;

use serde_json::Value;

struct Lsh {
    root: tempfile::TempDir,
}

impl Lsh {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn run(&self, args: &[&str]) -> (i32, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .args(["--root", self.root.path().to_str().unwrap()])
            .args(["--tenant", "acme", "--actor", "mario"])
            .args(args)
            .output()
            .unwrap();
        let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
        (output.status.code().unwrap(), value)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, value) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {value:#}");
        value
    }

    fn add(&self, fixture: &str, media_type: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../harness-geometry/tests/fixtures")
            .join(fixture);
        let added = self.ok(&[
            "add-artifact",
            path.to_str().unwrap(),
            "--media-type",
            media_type,
        ]);
        added["artifacts"][0].as_str().unwrap().to_owned()
    }
}

#[test]
fn a_role_given_two_units_is_refused() {
    let lsh = Lsh::new();
    lsh.ok(&["create-part", "block", "Block"]);
    let mesh = lsh.add("block.stl", "model/stl");
    let (code, value) = lsh.run(&[
        "create-revision",
        "block",
        "--artifact",
        &format!("geometry={mesh}"),
        "--unit",
        "geometry=mm",
        "--unit",
        "geometry=in",
    ]);
    assert_eq!(code, 1, "{value:#}");
    assert_eq!(value["ok"], Value::Bool(false));
}

#[test]
fn a_negative_lower_deviation_needs_no_escape() {
    let lsh = Lsh::new();
    lsh.ok(&["create-part", "plate", "Plate"]);
    lsh.ok(&[
        "add-dimension",
        "plate",
        "20 mm",
        "0.1 mm",
        "-0.1 mm",
        "--said",
        "bore 20mm ±0.1mm",
    ]);
}

#[test]
fn a_check_that_does_not_pass_exits_3() {
    let lsh = Lsh::new();
    lsh.ok(&["create-part", "block", "Block"]);
    let step = lsh.add("blind_hole.step", "model/step");
    let revision = lsh.ok(&[
        "create-revision",
        "block",
        "--artifact",
        &format!("geometry={step}"),
    ])["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let inspected = lsh.ok(&["inspect-geometry", &revision]);
    let hole = inspected["metadata"]["features"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let added = lsh.ok(&[
        "add-dimension",
        "block",
        "10 mm",
        "0.1 mm",
        "-0.1 mm",
        "--measure",
        "depth",
        "--feature",
        &hole,
        "--said",
        "depth 10 mm ±0.1 mm",
    ]);
    let requirement = added["metadata"]["requirement"].as_str().unwrap();
    lsh.ok(&["confirm-requirement", requirement]);
    let (code, value) = lsh.run(&["check-requirements", &revision]);
    assert_eq!(value["metadata"]["passed"], Value::Bool(false), "{value:#}");
    assert_eq!(code, 3);
}

#[test]
fn a_product_is_recorded_read_back_and_found_by_where_used() {
    let lsh = Lsh::new();
    lsh.ok(&["create-part", "block", "Block"]);
    let mesh = lsh.add("block.stl", "model/stl");
    let revision = lsh.ok(&[
        "create-revision",
        "block",
        "--artifact",
        &format!("geometry={mesh}"),
        "--unit",
        "geometry=mm",
    ])["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["product", "create", "stand", "Stand"]);

    let write = |name: &str, lines: Value| {
        let path = lsh.root.path().join(name);
        std::fs::write(&path, serde_json::to_vec(&lines).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let line = |quantity: Value| {
        serde_json::json!([{
            "designator": "A1",
            "item": { "part_revision": revision },
            "quantity": quantity,
            "route": "make"
        }])
    };

    // A quantity is a number with a unit. Text and a missing unit never reach the hub.
    for (name, quantity) in [
        (
            "text.json",
            serde_json::json!({ "value": "about 60", "unit": "each" }),
        ),
        ("no-unit.json", serde_json::json!({ "value": 4 })),
    ] {
        let (code, refused) =
            lsh.run(&["product", "revise", "stand", &write(name, line(quantity))]);
        assert_eq!(code, 1, "{refused:#}");
        assert_eq!(refused["ok"], false);
    }

    let lines = write(
        "lines.json",
        line(serde_json::json!({ "value": 4, "unit": "each" })),
    );
    let recorded = lsh.ok(&["product", "revise", "stand", &lines]);
    let product_revision = recorded["metadata"]["product_revision"].as_str().unwrap();

    let bom = lsh.ok(&["product", "bom", product_revision, "--flat"]);
    assert_eq!(bom["metadata"]["lines"][0]["part"], "block");
    assert_eq!(bom["metadata"]["flat"][0]["quantity"]["value"], "4");

    let used = lsh.ok(&["product", "where-used", "--part", "block"]);
    assert_eq!(used["metadata"]["direct"][0]["product"], "stand");
    assert_eq!(
        used["metadata"]["direct"][0]["product_revision"],
        product_revision
    );

    let (code, _) = lsh.run(&["product", "where-used"]);
    assert_eq!(code, 1);
    let (code, _) = lsh.run(&["product", "update", "stand"]);
    assert_eq!(code, 1, "nothing is out of date, so update is refused");
}
