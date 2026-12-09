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
fn global_flags_work_after_subcommand_and_link_is_refused_on_queries() {
    let lsh = Lsh::new();
    let out = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .args([
            "create-part",
            "bracket",
            "Bracket",
            "--root",
            lsh.root.path().to_str().unwrap(),
            "--tenant",
            "acme",
            "--actor",
            "mario",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let created: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(created["ok"], true);

    let (code, refusal) = lsh.run(&["--link", "run1/step1/1", "state"]);
    assert_eq!(code, 1, "{refusal:#}");
    assert_eq!(refusal["ok"], false);
    assert!(refusal["summary"]
        .as_str()
        .unwrap()
        .contains("read-only queries"));

    let (code, dup) = lsh.run(&[
        "research",
        "practices",
        "--condition",
        "material=6061",
        "--condition",
        "material=7075",
    ]);
    assert_eq!(code, 1, "{dup:#}");
    assert_eq!(dup["ok"], false);
}

#[test]
fn cli_exposes_get_artifact_summarize_geometry_get_capabilities_and_compare_quotes() {
    let lsh = Lsh::new();
    let shop = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .args([
                "--root",
                lsh.root.path().to_str().unwrap(),
                "--tenant",
                "shop",
                "--actor",
                "mario",
                "--shop",
                "shop",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };

    let prof_path = lsh.root.path().join("mill.json");
    std::fs::write(
        &prof_path,
        r#"{"name":"mill","travel_mm":[120,80,50],"materials":["6061-T6"],"tools":[{"diameter_mm":20,"reach_mm":15}]}"#,
    )
    .unwrap();
    let book_path = lsh.root.path().join("prices.json");
    std::fs::write(
        &book_path,
        r#"{"materials":{"6061-T6":{"density_kg_m3":2700,"price_per_kg_cents":1000,"removal_rate_mm3_min":5000}},"machine_rate_cents_per_hour":{"mill":6000},"setup_cents":250,"per_hole_minutes":0.25,"stock_allowance_mm_per_side":1,"gst_basis_points":1500,"validity_days":2}"#,
    )
    .unwrap();
    shop(&["declare-machine-profile", prof_path.to_str().unwrap()]);
    shop(&["declare-price-book", book_path.to_str().unwrap()]);

    let caps = lsh.ok(&["--shop", "shop", "get-capabilities"]);
    assert_eq!(caps["metadata"]["profiles"][0]["name"], "mill");

    lsh.ok(&["create-part", "block", "Block"]);
    let step = lsh.add("block.step", "model/step");
    let inline = lsh.ok(&["get-artifact", &step]);
    assert_eq!(inline["artifact"], step);
    assert!(inline["bytes_base64"].as_str().unwrap().len() > 10);

    let out_file = lsh.root.path().join("exported.step");
    let written = lsh.ok(&["get-artifact", &step, "--out", out_file.to_str().unwrap()]);
    assert_eq!(written["artifact"], step);
    assert_eq!(
        std::fs::read(&out_file).unwrap(),
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../harness-geometry/tests/fixtures/block.step")
        )
        .unwrap()
    );

    let rev = lsh.ok(&[
        "create-revision",
        "block",
        "--artifact",
        &format!("geometry={step}"),
        "--material",
        "6061-T6",
        "--quantity",
        "2",
    ])["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["inspect-geometry", &rev]);
    let summary = lsh.ok(&["summarize-geometry", &rev]);
    assert_eq!(summary["ok"], true);
    assert!(summary["metadata"]["evidence"].is_string());

    let note_path = lsh.root.path().join("intake.txt");
    std::fs::write(&note_path, "Material: 6061-T6\n").unwrap();
    let note_art = lsh.ok(&[
        "add-artifact",
        note_path.to_str().unwrap(),
        "--media-type",
        "text/plain",
    ])["artifacts"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let intake = lsh.ok(&["read-intake", "block", &note_art]);
    let req = intake["metadata"]["requirements"][0]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["confirm-requirement", &req]);

    lsh.ok(&["check-requirements", &rev]);
    lsh.ok(&["--shop", "shop", "check-dfm", &rev]);
    let q1 = lsh.ok(&["--shop", "shop", "request-quote", &rev])["metadata"]["quote"]
        .as_str()
        .unwrap()
        .to_owned();
    let q2 = lsh.ok(&["--shop", "shop", "request-quote", &rev, "--quantity", "5"])["metadata"]
        ["quote"]
        .as_str()
        .unwrap()
        .to_owned();
    let cmp = lsh.ok(&["compare-quotes", &q1, &q2]);
    assert_eq!(cmp["ok"], true);
    assert!(cmp["metadata"]["deltas"]["total"]["ex_gst_cents"].is_number());
}
