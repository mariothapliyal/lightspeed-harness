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
fn a_file_requirement_must_quote_the_file_exactly() {
    let lsh = Lsh::new();
    lsh.ok(&["create-part", "plate", "Plate"]);
    let file = lsh.root.path().join("plate.step");
    std::fs::write(
        &file,
        "#1=DESCRIPTIVE_REPRESENTATION_ITEM('6061-T6','6061-T6');\n",
    )
    .unwrap();
    let added = lsh.ok(&[
        "add-artifact",
        file.to_str().unwrap(),
        "--media-type",
        "model/step",
    ]);
    let artifact = added["artifacts"][0].as_str().unwrap();
    let requirement = r#"--requirement={"kind":"material","spec":"6061-T6"}"#;
    let quoted = "--excerpt=#1=DESCRIPTIVE_REPRESENTATION_ITEM('6061-T6','6061-T6');";
    let (code, _) = lsh.run(&[
        "add-file-requirement",
        "--start=1",
        "--end=57",
        quoted,
        requirement,
        "plate",
        artifact,
    ]);
    assert_eq!(code, 1, "a range one byte off is refused");
    let recorded = lsh.ok(&[
        "add-file-requirement",
        "--start=0",
        "--end=56",
        quoted,
        requirement,
        "plate",
        artifact,
    ]);
    assert!(
        recorded["metadata"]["requirement"].is_string(),
        "{recorded:#}"
    );
    let asked = lsh.ok(&[
        "raise-question",
        "plate",
        "What finish?",
        "--said",
        "the file states none",
    ]);
    assert!(asked["metadata"]["question"].is_string(), "{asked:#}");
}
