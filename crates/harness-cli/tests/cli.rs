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
        self.run_as("mario", args)
    }

    fn run_as(&self, actor: &str, args: &[&str]) -> (i32, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .args(["--root", self.root.path().to_str().unwrap()])
            .args(["--tenant", "acme", "--actor", actor])
            .env_remove("LSH_DESIGN_WORKER")
            .env_remove("LSH_ASSEMBLY_WORKER")
            .args(args)
            .output()
            .unwrap();
        let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
        (output.status.code().unwrap(), value)
    }

    /// Writes `value` as JSON to `name` in the root and returns its path.
    fn write(&self, name: &str, value: Value) -> String {
        let path = self.root.path().join(name);
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// Declares the sourcing policy with `name` as its one approver.
    fn approver(&self, name: &str) {
        let policy = self.write(
            "policy.json",
            serde_json::json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": [name] }),
        );
        self.ok(&["offer", "policy", &policy]);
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
        let (code, refused) = lsh.run(&[
            "product",
            "revise",
            "stand",
            &lsh.write(name, line(quantity)),
        ]);
        assert_eq!(code, 1, "{refused:#}");
        assert_eq!(refused["ok"], false);
    }

    let lines = lsh.write(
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

#[test]
fn a_bought_item_is_catalogued_offered_and_costed_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.approver("priya");
    let screw = lsh.write(
        "screw.json",
        serde_json::json!({
            "name": "M5 x 16 cap screw", "class": "screw",
            "attributes": { "thread": { "text": "M5" }, "length": { "value": 16, "unit": "mm" } }
        }),
    );
    lsh.ok(&["catalogue", "add", "m5x16", &screw]);
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let lines = lsh.write(
        "lines.json",
        serde_json::json!([{
            "designator": "F1", "item": { "catalogue": "m5x16" },
            "quantity": { "value": 4, "unit": "each" }, "route": "buy"
        }]),
    );
    let revision = lsh.ok(&["product", "revise", "stand", &lines])["metadata"]["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    let incomplete = lsh.ok(&["product", "cost", &revision, "--quantity", "1"]);
    assert_eq!(incomplete["metadata"]["complete"], false);

    let capture = lsh.root.path().join("listing.html");
    std::fs::write(&capture, "<html>50 for $11.50</html>").unwrap();
    let offer = lsh.write(
        "offer.json",
        serde_json::json!({
            "item": { "catalogue": "m5x16" }, "supplier": "fastener-co",
            "url": "https://example.com/m5x20",
            "price": { "minor_units": 1150, "currency": "NZD", "gst": "included" },
            "pack": { "value": 50, "unit": "each" },
            "attributes": { "thread": { "text": "M5" }, "length": { "value": 20, "unit": "mm" } }
        }),
    );
    let recorded = lsh.ok(&[
        "offer",
        "record",
        &offer,
        "--capture",
        capture.to_str().unwrap(),
    ]);
    let id = recorded["metadata"]["offer"].as_str().unwrap().to_owned();
    assert_eq!(recorded["metadata"]["standing"], "alternate_needs_approval");
    // A capture whose type cannot be told from its name needs --media-type.
    let unknown = lsh.root.path().join("listing.bin");
    std::fs::write(&unknown, b"bytes").unwrap();
    let (code, refused) = lsh.run(&[
        "offer",
        "record",
        &offer,
        "--capture",
        unknown.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("--media-type"),
        "{refused:#}"
    );

    // The actor here is mario, who the policy does not name.
    let (code, refused) = lsh.run(&["offer", "approve", &id]);
    assert_eq!(code, 1, "{refused:#}");
    assert_eq!(
        lsh.ok(&["offer", "show", &id])["metadata"]["standing"],
        "alternate_needs_approval"
    );
    assert_eq!(
        lsh.ok(&["offer", "list", "--catalogue", "m5x16"])["metadata"]["offers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (code, _) = lsh.run(&["product", "cost", &revision]);
    assert_ne!(code, 0, "a cost needs at least one build quantity");
}

#[test]
fn a_parts_list_is_imported_from_a_file_and_exported_to_one() {
    let lsh = Lsh::new();
    lsh.ok(&["product", "create", "blower", "Snow blower"]);
    let list = lsh.root.path().join("BOM.md");
    std::fs::write(
        &list,
        "| Qty | Part |\n|---|---|\n| 4 | M5 screw |\n| ~60 | Zip ties |\n| 1 m | GT2 belt |\n",
    )
    .unwrap();
    // The format comes from the file name.
    let imported = lsh.ok(&["product", "import", "blower", list.to_str().unwrap()]);
    assert_eq!(
        imported["metadata"]["imported"].as_array().unwrap().len(),
        2
    );
    assert_eq!(imported["metadata"]["refused"][0]["name"], "Zip ties");
    let revision = imported["metadata"]["product_revision"].as_str().unwrap();

    let out = lsh.root.path().join("bom.toml");
    let exported = lsh.ok(&[
        "product",
        "export",
        revision,
        "--format",
        "bom-toml",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert!(exported["metadata"].get("text").is_none());
    assert_eq!(exported["metadata"]["written_to"], out.to_str().unwrap());
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(
        written.contains("name = \"M5 screw\"\nqty = 4\n"),
        "{written}"
    );
    assert!(written.contains("qty = \"1000 mm\""), "{written}");

    let inline = lsh.ok(&["product", "export", revision, "--format", "csv"]);
    assert!(inline["metadata"]["text"]
        .as_str()
        .unwrap()
        .starts_with("Designator,Kind,"));

    // --out may be a pipe or a device as well as a file: here the text goes
    // to standard output (a pipe), ahead of the reply.
    let piped = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .args(["--root", lsh.root.path().to_str().unwrap()])
        .args(["--tenant", "acme", "--actor", "mario"])
        .args(["product", "export", revision, "--format", "csv"])
        .args(["--out", "/dev/stdout"])
        .env_remove("LSH_DESIGN_WORKER")
        .env_remove("LSH_ASSEMBLY_WORKER")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&piped.stdout);
    assert_eq!(piped.status.code(), Some(0), "{said}");
    assert!(said.starts_with("Designator,Kind,"), "{said}");
    assert!(said.contains("\"written_to\": \"/dev/stdout\""), "{said}");
    // A refused export removes a file it created, and leaves a link that was
    // there before (even one to nothing) where it was.
    let unknown = "0".repeat(64);
    let fresh = lsh.root.path().join("fresh.csv");
    let dangling = lsh.root.path().join("dangling.csv");
    std::os::unix::fs::symlink(lsh.root.path().join("nothing.csv"), &dangling).unwrap();
    for out in [&fresh, &dangling] {
        let (code, refused) = lsh.run(&[
            "product",
            "export",
            &unknown,
            "--format",
            "csv",
            "--out",
            out.to_str().unwrap(),
        ]);
        assert_eq!(code, 1, "{refused:#}");
    }
    assert!(std::fs::symlink_metadata(&fresh).is_err());
    assert!(std::fs::symlink_metadata(&dangling).is_ok());
    // A write that fails after the hub answered keeps the text in the reply.
    if Path::new("/dev/full").exists() {
        let (code, failed) = lsh.run(&[
            "product",
            "export",
            revision,
            "--format",
            "csv",
            "--out",
            "/dev/full",
        ]);
        assert_eq!(code, 1, "{failed:#}");
        assert_eq!(failed["ok"], true);
        assert!(failed["metadata"]["text"]
            .as_str()
            .unwrap()
            .starts_with("Designator,Kind,"));
    }

    let (code, _) = lsh.run(&[
        "product",
        "import",
        "blower",
        list.to_str().unwrap(),
        "--format",
        "xlsx",
    ]);
    assert_eq!(code, 1);
    let (code, _) = lsh.run(&["product", "import", "blower", list.to_str().unwrap()]);
    assert_eq!(code, 1, "the same list again adds nothing");
}

#[test]
fn a_build_is_tracked_from_the_command_line() {
    let lsh = Lsh::new();
    // The actor in these tests is mario, so name him as a person who may sign.
    lsh.approver("mario");
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let list = lsh.root.path().join("bom.csv");
    std::fs::write(&list, "Name,Qty\nM5 screw,4\nM5 long screw,1\n").unwrap();
    let revision = lsh.ok(&["product", "import", "stand", list.to_str().unwrap()])["metadata"]
        ["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    let draft = lsh.ok(&["build", "draft-procedure", &revision]);
    assert_eq!(
        draft["metadata"]["procedure"]["steps"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    lsh.ok(&["build", "start", "unit-1", &revision, "--quantity", "2"]);
    lsh.ok(&[
        "build",
        "status",
        "unit-1",
        "ordered",
        "--catalogue",
        "m5-screw",
    ]);
    // Received needs a source.
    let (code, _) = lsh.run(&[
        "build",
        "status",
        "unit-1",
        "received",
        "--catalogue",
        "m5-screw",
    ]);
    assert_eq!(code, 1);
    lsh.ok(&[
        "build",
        "status",
        "unit-1",
        "received",
        "--catalogue",
        "m5-screw",
        "--stock",
        "Bin 12",
    ]);
    let (code, _) = lsh.run(&["build", "finish", "unit-1"]);
    assert_eq!(code, 1, "one line is still open");
    lsh.ok(&[
        "build",
        "substitute",
        "unit-1",
        "--catalogue",
        "m5-long-screw",
        "--with-catalogue",
        "m5-screw",
        "--reason",
        "Out of long screws.",
    ]);
    lsh.ok(&[
        "build",
        "status",
        "unit-1",
        "received",
        "--catalogue",
        "m5-long-screw",
        "--stock",
        "Bin 12",
    ]);
    lsh.ok(&["build", "finish", "unit-1"]);
    let built = lsh.ok(&["build", "as-built", "unit-1"]);
    assert_eq!(built["metadata"]["all_lines_in_hand"], true);
    assert_eq!(
        built["metadata"]["differences"].as_array().unwrap().len(),
        1
    );
    assert_eq!(built["metadata"]["lines"][0]["need"]["value"], "2");
}

#[test]
fn a_product_requirement_is_checked_and_an_assumption_answered_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let list = lsh.root.path().join("bom.csv");
    std::fs::write(&list, "Name,Qty\nM5 screw,4\n").unwrap();
    let revision = lsh.ok(&["product", "import", "stand", list.to_str().unwrap()])["metadata"]
        ["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    let requirement = lsh.write(
        "requirement.json",
        serde_json::json!({
            "product": "stand", "statement": "At most three different items.", "source": "Brief",
            "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 3 }
        }),
    );
    let id = lsh.ok(&["requirement", "add", &requirement])["metadata"]["requirement"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["requirement", "confirm", &id]);
    lsh.ok(&["requirement", "check", &revision]);
    let matrix = lsh.ok(&["requirement", "matrix", &revision]);
    assert_eq!(matrix["metadata"]["all_verified"], true);

    let assumption = lsh.write(
        "assumption.json",
        serde_json::json!({ "product": "stand", "question": "Indoor use only?", "assumed": "Yes." }),
    );
    let assumed = lsh.ok(&["assume", "record", &assumption, "--revision", &revision])["metadata"]
        ["assumption"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        lsh.ok(&["assume", "list", "stand", "--open"])["metadata"]["assumptions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (code, _) = lsh.run(&["assume", "answer", &assumed]);
    assert_ne!(code, 0, "an answer is --confirm or --answer");
    lsh.ok(&[
        "assume",
        "answer",
        &assumed,
        "--answer",
        "No, it goes outside.",
    ]);
    let stale = lsh.ok(&["requirement", "matrix", &revision]);
    assert_eq!(stale["metadata"]["all_verified"], false);
    assert_eq!(stale["metadata"]["requirements"][0]["state"], "stale");
}

#[test]
fn deliveries_lots_and_serial_numbers_are_recorded_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let list = lsh.root.path().join("bom.csv");
    std::fs::write(&list, "Name,Qty\nM5 screw,4\n").unwrap();
    let revision = lsh.ok(&["product", "import", "stand", list.to_str().unwrap()])["metadata"]
        ["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    let steps = lsh.write(
        "steps.json",
        serde_json::json!([{ "title": "Drive the screws", "tool": "4 mm hex key", "items": [{ "catalogue": "m5-screw" }] }]),
    );
    let plan = lsh.ok(&["build", "plan-assembly", &revision, &steps])["metadata"]["plan"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["build", "confirm-assembly", &revision, "--plan", &plan]);
    let draft = lsh.ok(&["build", "draft-procedure", &revision]);
    assert_eq!(
        draft["metadata"]["procedure"]["steps"][1]["title"],
        "Drive the screws (tool: 4 mm hex key)"
    );

    lsh.ok(&["build", "start", "b1", &revision, "--quantity", "2"]);
    lsh.ok(&["build", "serials", "b1", "sn-1", "sn-2"]);
    let (code, _) = lsh.run(&[
        "build",
        "receive",
        "b1",
        "--catalogue",
        "m5-screw",
        "--quantity",
        "5",
        "--lot",
        "lot-a",
    ]);
    assert_eq!(code, 1, "a delivery needs a source");
    let first = lsh.ok(&[
        "build",
        "receive",
        "b1",
        "--catalogue",
        "m5-screw",
        "--quantity",
        "5",
        "--lot",
        "lot-a",
        "--stock",
        "Bin 12",
    ]);
    assert_eq!(first["metadata"]["in_hand"], false);
    let second = lsh.ok(&[
        "build",
        "receive",
        "b1",
        "--catalogue",
        "m5-screw",
        "--quantity",
        "3",
        "--lot",
        "lot-b",
        "--stock",
        "Bin 14",
    ]);
    assert_eq!(second["metadata"]["in_hand"], true);
    lsh.ok(&[
        "build",
        "install",
        "b1",
        "--catalogue",
        "m5-screw",
        "--serial",
        "sn-1",
        "--lot",
        "lot-a",
        "--quantity",
        "4",
    ]);
    // Typed on the wrong unit, and put right.
    lsh.ok(&[
        "build",
        "correct-install",
        "b1",
        "--catalogue",
        "m5-screw",
        "--install",
        "0",
        "--serial",
        "sn-2",
        "--reason",
        "Typed on the wrong unit.",
    ]);
    lsh.ok(&[
        "build",
        "correct-install",
        "b1",
        "--catalogue",
        "m5-screw",
        "--install",
        "1",
        "--serial",
        "sn-1",
        "--reason",
        "It was sn-1 after all.",
    ]);
    lsh.ok(&[
        "build",
        "correct-delivery",
        "b1",
        "--catalogue",
        "m5-screw",
        "--delivery",
        "1",
        "--quantity",
        "4",
        "--reason",
        "Counted again.",
    ]);
    let found = lsh.ok(&["build", "where-lot", "lot-a"]);
    assert_eq!(found["metadata"]["units"], serde_json::json!(["sn-1"]));
    assert_eq!(
        lsh.ok(&["build", "as-built", "b1"])["metadata"]["units"][0]["lines"][0]["lots"][0]["lot"],
        "lot-a"
    );
}

#[test]
fn a_study_is_run_and_its_review_packet_written_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let candidate = |name: &str, rows: &str| {
        let list = lsh.root.path().join(name);
        std::fs::write(&list, format!("Name,Qty\n{rows}")).unwrap();
        lsh.ok(&["product", "import", "stand", list.to_str().unwrap()])["metadata"]
            ["product_revision"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let small = candidate("a.csv", "M5 screw,4\n");
    let large = candidate("b.csv", "M5 washer,4\nM5 nut,4\n");

    let requirement = lsh.write(
        "requirement.json",
        serde_json::json!({
            "product": "stand", "statement": "At most two different items.", "source": "Brief",
            "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 2 }
        }),
    );
    let id = lsh.ok(&["requirement", "add", &requirement])["metadata"]["requirement"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["requirement", "confirm", &id]);
    let study = lsh.write(
        "study.json",
        serde_json::json!({
            "product": "stand", "question": "How few items will do?", "fixed": [id],
            "measures": [{ "measure": "distinct_items", "better": "lower" }],
            "budget": { "max_candidates": 2, "wall_minutes": 30 }
        }),
    );
    lsh.ok(&["study", "open", "items", &study]);
    assert_eq!(
        lsh.ok(&["study", "add", "items", &small, "--note", "screws only"])["metadata"]["ranked"],
        true
    );
    assert_eq!(
        lsh.ok(&["study", "add", "items", &large, "--model-cents", "12"])["metadata"]["ranked"],
        false
    );
    // A third, new candidate: refused because the budget of two is spent,
    // not because it is already a candidate.
    let third = candidate("c.csv", "M6 bolt,2\n");
    let (code, spent) = lsh.run(&["study", "add", "items", &third]);
    assert_eq!(code, 1, "{spent:#}");
    assert!(
        spent["summary"].as_str().unwrap().contains("budget"),
        "{spent:#}"
    );

    // An --out file that cannot be written is refused before the study is
    // concluded, so the command can be sent again.
    let nowhere = lsh.root.path().join("no-such-folder/packet.md");
    let (code, refused) = lsh.run(&[
        "study",
        "conclude",
        "items",
        "--out",
        nowhere.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{refused:#}");
    assert_eq!(refused["ok"], false);
    assert!(lsh.ok(&["study", "show", "items"])["metadata"]["record"]["conclusion"].is_null());

    let out = lsh.root.path().join("packet.md");
    let concluded = lsh.ok(&["study", "conclude", "items", "--out", out.to_str().unwrap()]);
    assert!(concluded["metadata"].get("text").is_none());
    assert_eq!(
        concluded["metadata"]["finalists"],
        serde_json::json!([small])
    );
    let packet = std::fs::read_to_string(&out).unwrap();
    assert!(packet.starts_with("# Review packet: study items"));
    assert!(packet.contains("## What is not proven"));
    assert!(packet.contains("screws only"));
    lsh.ok(&["study", "choose", "items", &small]);
    assert_eq!(
        lsh.ok(&["study", "show", "items"])["metadata"]["record"]["choice"][0],
        small
    );
    if let Ok(copy) = std::env::var("LSH_KEEP_PACKET") {
        std::fs::write(copy, packet).unwrap();
    }
}

#[test]
fn a_stored_fieldcraft_report_verifies_a_structural_requirement_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    lsh.ok(&["create-part", "bracket", "Bracket"]);
    let model = lsh.add("block.step", "model/step");
    let part = lsh.ok(&[
        "create-revision",
        "bracket",
        "--artifact",
        &format!("geometry={model}"),
    ])["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let lines = lsh.write(
        "lines.json",
        serde_json::json!([{ "designator": "A1", "item": { "part_revision": part }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }]),
    );
    let revision = lsh.ok(&["product", "revise", "stand", &lines])["metadata"]["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    let mut report = serde_json::json!({
        "evidence": "simulated",
        "engine": { "name": "FieldCraft", "version": "0.9.0", "sha256": "28abc112ab2ac3085c19a60e9dfe16f9a5a3f360f093787e06eda5a595e00b30" },
        "spec": { "revision": part, "feature": "side wall" },
        "measurements": { "deflection_mm": -0.41, "max_displacement_mm": 0.45, "peak_von_mises_mpa": 41.5, "mesh_change_percent": 0.4 },
        "failed": null,
        "known_answers": { "passed": false, "cases": [{ "case": "wall_top_deflection_tet10", "passed": false }] }
    });
    let store = |name: &str, value: &Value| {
        let path = lsh.write(name, value.clone());
        lsh.ok(&["add-artifact", &path, "--media-type", "application/json"])["artifacts"][0]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let failing = store("failing.json", &report);
    let (code, refused) = lsh.run(&["requirement", "structural", &revision, &failing]);
    assert_ne!(code, 0, "{refused:#}");
    assert!(refused["summary"]
        .as_str()
        .unwrap()
        .contains("known-answer checks did not pass"));
    report["known_answers"]["passed"] = Value::Bool(true);
    report["known_answers"]["cases"][0]["passed"] = Value::Bool(true);
    let passing = store("passing.json", &report);
    let recorded = lsh.ok(&["requirement", "structural", &revision, &passing]);
    assert_eq!(recorded["metadata"]["evidence"], "simulated");

    let requirement = lsh.write(
        "requirement.json",
        serde_json::json!({
            "product": "stand", "statement": "The side wall deflects at most 0.5 mm.", "source": "Brief",
            "method": "analysis", "check": { "check": "deflection_at_most", "feature": "side wall", "mm": "0.5" }
        }),
    );
    let id = lsh.ok(&["requirement", "add", &requirement])["metadata"]["requirement"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["requirement", "confirm", &id]);
    lsh.ok(&["requirement", "check", &revision]);
    let matrix = lsh.ok(&["requirement", "matrix", &revision]);
    let row = &matrix["metadata"]["requirements"][0];
    assert_eq!(row["state"], "verified_by_analysis", "{row:#}");
    assert_eq!(row["result"]["content"]["truth"], "simulated");
}

#[test]
fn a_product_passes_its_concept_gate_and_a_later_revision_needs_a_reason_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let list = lsh.root.path().join("bom.csv");
    std::fs::write(&list, "Name,Qty\nM5 screw,4\n").unwrap();
    let imported = lsh.ok(&["product", "import", "stand", list.to_str().unwrap()]);
    let revision = imported["metadata"]["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let screw = imported["metadata"]["catalogue_items_added"][0]
        .as_str()
        .unwrap()
        .to_owned();

    // Nothing confirmed yet: the check runs, lists what is missing and exits 3.
    let (code, missing) = lsh.run(&["gate", "check", &revision, "concept"]);
    assert_eq!(code, 3, "{missing:#}");
    assert_eq!(missing["metadata"]["passed"], false);
    assert_eq!(
        missing["metadata"]["missing"][0]["key"],
        "requirements:none_confirmed"
    );
    let (code, _) = lsh.run(&["gate", "pass", &revision, "concept"]);
    assert_eq!(code, 1, "a gate with something missing is refused");

    let requirement = lsh.write(
        "requirement.json",
        serde_json::json!({
            "product": "stand", "statement": "At most three different items.", "source": "Brief",
            "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 3 }
        }),
    );
    let id = lsh.ok(&["requirement", "add", &requirement])["metadata"]["requirement"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["requirement", "confirm", &id]);
    assert_eq!(
        lsh.ok(&["gate", "check", &revision, "concept"])["metadata"]["passed"],
        true
    );
    lsh.ok(&["gate", "pass", &revision, "concept"]);
    let (code, prototype) = lsh.run(&["gate", "check", &revision, "prototype"]);
    assert_eq!(code, 3, "{prototype:#}");
    let shown = lsh.ok(&["gate", "show", "stand"]);
    assert_eq!(shown["metadata"]["revisions"][0]["holds"], "concept");

    // The product is baselined: a new revision needs a reason.
    let lines = lsh.write(
        "lines.json",
        serde_json::json!([{ "designator": "B001", "item": { "catalogue": screw }, "quantity": { "value": 6, "unit": "each" }, "route": "buy" }]),
    );
    let (code, value) = lsh.run(&["product", "revise", "stand", &lines, "--parent", &revision]);
    assert_eq!(code, 1, "{value:#}");
    assert!(value["summary"]
        .as_str()
        .unwrap()
        .contains("needs a reason"));
    let changed = lsh.ok(&[
        "product",
        "revise",
        "stand",
        &lines,
        "--parent",
        &revision,
        "--reason",
        "Two more screws.",
        "--closes",
        "assembly:not_checked",
    ]);
    let second = changed["metadata"]["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(changed["metadata"]["change"]["reason"], "Two more screws.");
    let impact = lsh.ok(&["product", "impact", &revision, &second]);
    assert_eq!(
        impact["metadata"]["costs_void"],
        serde_json::json!(["B001"])
    );
}

#[test]
fn a_design_class_is_raised_on_a_suite_run_and_drops_when_versions_change_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    lsh.ok(&["product", "create", "stand", "Stand"]);
    lsh.ok(&[
        "autonomy",
        "class",
        "bolted",
        "--statement",
        "Bolted assembly of up to ten parts.",
        "--level",
        "D1",
    ]);
    lsh.ok(&["autonomy", "assign", "stand", "bolted"]);
    lsh.ok(&[
        "autonomy",
        "versions",
        "--model",
        "stand-in-a",
        "--harness",
        "test",
        "--skills",
        "none",
    ]);
    let report = lsh.write(
        "report.json",
        serde_json::json!({
            "schema": "lightspeed.product-suite.v1", "class": "bolted", "agent": "stand-in-a",
            "versions": { "model": "stand-in-a", "harness": "test", "skills": "none" },
            "seed": 1, "budgets": { "max_tool_calls": 50 },
            "tasks": [
                { "task": "one-part", "level": "D1", "passed": true, "score": "1" },
                { "task": "two-parts", "level": "D2", "passed": true, "score": "1" },
                { "task": "mechanism", "level": "D3", "passed": false, "score": "0", "failed_gates": ["no_interference"] }
            ]
        }),
    );
    let stored = lsh
        .run_as(
            "agent-1",
            &["add-artifact", &report, "--media-type", "application/json"],
        )
        .1;
    let digest = stored["artifacts"][0].as_str().unwrap().to_owned();
    let (code, recorded) = lsh.run_as("agent-1", &["autonomy", "run", &digest]);
    assert_eq!(code, 0, "{recorded:#}");
    assert_eq!(recorded["metadata"]["qualifies_for"], "D2");

    // An agent cannot set a level; a named person can, one step, on the run.
    let (code, _) = lsh.run_as(
        "agent-1",
        &["autonomy", "level", "bolted", "D2", "--run", &digest],
    );
    assert_eq!(code, 1);
    let (code, refused) = lsh.run(&["autonomy", "level", "bolted", "D3", "--run", &digest]);
    assert_eq!(code, 1, "{refused:#}");
    lsh.ok(&["autonomy", "level", "bolted", "D2", "--run", &digest]);
    let shown = lsh.ok(&["autonomy", "show"]);
    assert_eq!(shown["metadata"]["classes"][0]["effective_level"], "D2");
    // D2 is the ceiling until a product in a class has a finished build.
    assert_eq!(shown["metadata"]["ceiling"], "D2");
    let (code, value) = lsh.run(&["autonomy", "ceiling", "D3", "--reason", "Mario decided."]);
    assert_eq!(code, 1, "{value:#}");
    assert!(value["summary"]
        .as_str()
        .unwrap()
        .contains("finished build"));
    lsh.ok(&[
        "autonomy",
        "ceiling",
        "D1",
        "--reason",
        "Hold every class at D1 for now.",
    ]);
    let shown = lsh.ok(&["autonomy", "show"]);
    assert_eq!(shown["metadata"]["classes"][0]["effective_level"], "D1");
    lsh.ok(&[
        "autonomy",
        "ceiling",
        "D2",
        "--reason",
        "Back to the default.",
    ]);

    // New versions in force: the class counts as D1, with the reason.
    lsh.ok(&[
        "autonomy",
        "versions",
        "--model",
        "stand-in-b",
        "--harness",
        "test",
        "--skills",
        "none",
    ]);
    let shown = lsh.ok(&["autonomy", "show"]);
    let class = &shown["metadata"]["classes"][0];
    assert_eq!(class["set_level"], "D2");
    assert_eq!(class["effective_level"], "D1");
    assert!(class["reason"].as_str().unwrap().contains("differ"));
    lsh.ok(&["verify"]);
}

#[test]
fn a_product_requirement_that_fails_its_check_exits_3() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let list = lsh.root.path().join("bom.csv");
    std::fs::write(&list, "Name,Qty\nM5 screw,4\nM5 nut,4\n").unwrap();
    let revision = lsh.ok(&["product", "import", "stand", list.to_str().unwrap()])["metadata"]
        ["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let requirement = lsh.write(
        "requirement.json",
        serde_json::json!({
            "product": "stand", "statement": "One item only.", "source": "Brief",
            "method": "analysis", "check": { "check": "distinct_items_at_most", "count": 1 }
        }),
    );
    let id = lsh.ok(&["requirement", "add", &requirement])["metadata"]["requirement"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["requirement", "confirm", &id]);
    let (code, checked) = lsh.run(&["requirement", "check", &revision]);
    assert_eq!(code, 3, "{checked:#}");
    assert_eq!(checked["ok"], true);
    assert_eq!(checked["metadata"]["passed"], false);
}

#[test]
fn a_study_with_a_spend_budget_refuses_a_candidate_whose_spend_is_left_out_from_the_command_line() {
    let lsh = Lsh::new();
    lsh.ok(&["product", "create", "stand", "Stand"]);
    let list = lsh.root.path().join("a.csv");
    std::fs::write(&list, "Name,Qty\nM5 screw,4\n").unwrap();
    let revision = lsh.ok(&["product", "import", "stand", list.to_str().unwrap()])["metadata"]
        ["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let study = lsh.write(
        "study.json",
        serde_json::json!({
            "product": "stand", "question": "How few items will do?", "fixed": [],
            "measures": [{ "measure": "distinct_items", "better": "lower" }],
            "budget": { "max_candidates": 3, "wall_minutes": 30,
                        "max_worker_seconds": 60, "max_model_cents": 100 }
        }),
    );
    lsh.ok(&["study", "open", "items", &study]);
    for (args, what) in [
        (vec!["--model-cents", "1"], "worker time"),
        (vec!["--worker-seconds", "1"], "model spend"),
    ] {
        let mut command = vec!["study", "add", "items", &revision];
        command.extend(args);
        let (code, refused) = lsh.run(&command);
        assert_eq!(code, 1, "{refused:#}");
        let summary = refused["summary"].as_str().unwrap();
        assert!(
            summary.contains(what) && summary.contains("budget"),
            "{refused:#}"
        );
    }
    // Both stated, even as zero: the candidate is taken.
    lsh.ok(&[
        "study",
        "add",
        "items",
        &revision,
        "--worker-seconds",
        "0",
        "--model-cents",
        "0",
    ]);
}

/// `--confirm` and `--answer` are one choice: given together they are refused
/// before anything reaches the hub, never read as the answer alone.
#[test]
fn an_assumption_is_not_both_confirmed_and_answered_differently() {
    let lsh = Lsh::new();
    let assumption = "a".repeat(64);
    for args in [
        ["--confirm", "--answer", "no"],
        ["--answer", "no", "--confirm"],
    ] {
        let mut command = vec!["assume", "answer", assumption.as_str()];
        command.extend(args);
        let (code, value) = lsh.run(&command);
        assert_eq!(code, 2, "{args:?}: {value:#}");
        assert_eq!(value, Value::Null, "{args:?}");
    }
}

/// A runner reads its experiment before and after every trial, so it asks for
/// that one and not for the whole tenant.
#[test]
fn research_show_prints_one_experiment_as_the_state_holds_it() {
    let lsh = Lsh::new();
    let spec = lsh.write(
        "spec.json",
        serde_json::json!({
            "title": "Pockets", "hypothesis": "Adaptive is faster.", "subject": "strategy",
            "conditions": { "material": "6061-T6" },
            "metrics": { "cycle_time_s": { "unit": "s", "better": "lower" } },
            "arms": { "offset": { "path": "offset" }, "adaptive": { "path": "adaptive" } },
            "baseline": "offset",
            "criterion": { "primary": "cycle_time_s", "min_improvement_percent": 10, "min_trials": 3,
                           "max_failed_trials": 0, "limits": [], "evidence": "measured" }
        }),
    );
    lsh.ok(&["research", "open", "pockets", &spec]);
    lsh.ok(&["research", "open", "other", &spec]);
    let (code, shown) = lsh.run(&["research", "show", "pockets"]);
    assert_eq!(code, 0, "{shown:#}");
    let (_, state) = lsh.run(&["state"]);
    assert_eq!(shown, state["research"]["experiments"]["pockets"]);
    assert_eq!(shown["spec"]["title"], "Pockets");

    let (code, missing) = lsh.run(&["research", "show", "nothing"]);
    assert_eq!(code, 1);
    assert_eq!(missing["ok"], false);
    let summary = missing["summary"].as_str().unwrap();
    assert!(
        summary.contains("experiment nothing was not found"),
        "{summary}"
    );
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

#[test]
fn a_tool_is_defined_loaded_worn_and_checked_for_a_job_from_the_command_line() {
    use serde_json::json;
    let lsh = Lsh::new();
    let shop = |args: &[&str]| -> (i32, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .args(["--root", lsh.root.path().to_str().unwrap()])
            .args(["--tenant", "shop", "--actor", "mario", "--shop", "shop"])
            .args(args)
            .output()
            .unwrap();
        let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
        (output.status.code().unwrap(), value)
    };
    let ok = |args: &[&str]| {
        let (code, value) = shop(args);
        assert_eq!(code, 0, "{args:?}: {value:#}");
        value
    };
    let profile = lsh.write(
        "mill.json",
        json!({"name": "mill-1", "travel_mm": [300, 200, 150], "materials": ["6061"],
               "tools": [{"diameter_mm": 6, "reach_mm": 20}]}),
    );
    ok(&["declare-machine-profile", &profile]);
    let cutter = lsh.write(
        "em6.json",
        json!({"kind": "flat", "diameter_mm": 6.0, "shank_diameter_mm": 6.0, "flutes": 3,
               "cutting_length_mm": 15.0, "overall_length_mm": 50.0, "substrate": "carbide"}),
    );
    let holder = lsh.write(
        "bt30.json",
        json!({"kind": "collet_chuck", "interface": "BT30", "clamp_min_mm": 3.0,
               "clamp_max_mm": 10.0, "projection_mm": 40.0,
               "body": [{"z_mm": 0.0, "radius_mm": 10.0}, {"z_mm": 40.0, "radius_mm": 16.0}],
               "min_grip_mm": 15.0}),
    );
    let assembly = lsh.write(
        "t1.json",
        json!({"cutter": "em6", "serial": "em6-001", "holder": "bt30-er", "stick_out_mm": 30.0,
               "gauge_tolerance_mm": 0.05, "diameter_tolerance_mm": 0.02}),
    );
    let capacity = lsh.write(
        "capacity.json",
        json!({"changer": "automatic", "stations": 6, "spindle_interface": "BT30"}),
    );
    ok(&["tooling", "define-cutter", "em6", &cutter]);
    ok(&["tooling", "define-holder", "bt30-er", &holder]);
    let built = ok(&["tooling", "assemble", "t1", &assembly]);
    assert!(
        built["summary"].as_str().unwrap().contains("70 mm"),
        "{built:#}"
    );
    ok(&["tooling", "declare-capacity", "mill-1", &capacity]);
    ok(&[
        "tooling",
        "load",
        "t1",
        "--machine",
        "mill-1",
        "--station",
        "2",
    ]);
    // Not yet measured: the job check does not pass, and exits 3.
    let (code, value) = shop(&[
        "tooling",
        "check-job",
        "--machine",
        "mill-1",
        "--tool",
        "t1@2",
    ]);
    assert_eq!(value["metadata"]["passed"], Value::Bool(false), "{value:#}");
    assert_eq!(code, 3);
    ok(&[
        "tooling",
        "measure",
        "t1",
        "--gauge-length",
        "70.01",
        "--diameter",
        "5.995",
        "--method",
        "presetter",
        "--instrument",
        "presetter PS-1",
    ]);
    let passed = ok(&[
        "tooling",
        "check-job",
        "--machine",
        "mill-1",
        "--tool",
        "t1@2",
    ]);
    assert_eq!(
        passed["metadata"]["passed"],
        Value::Bool(true),
        "{passed:#}"
    );
    let found = ok(&[
        "tooling",
        "find",
        "--machine",
        "mill-1",
        "--kind",
        "flat",
        "--min-diameter",
        "6",
    ]);
    assert_eq!(found["metadata"]["usable"][0]["assembly"], "t1");
    ok(&[
        "tooling",
        "set-life",
        "em6-001",
        "--minutes",
        "60",
        "--reason",
        "maker guidance",
    ]);
    let used = ok(&["tooling", "record-use", "em6-001", "--minutes", "61"]);
    assert!(
        used["findings"][0].as_str().unwrap().contains("life limit"),
        "{used:#}"
    );
    ok(&[
        "tooling",
        "set-status",
        "em6-001",
        "--status",
        "worn",
        "--reason",
        "edge chipped",
    ]);
    let shown = ok(&["tooling", "show", "t1"]);
    assert_eq!(shown["metadata"]["usability"]["usable"], Value::Bool(false));
    assert_eq!(
        shown["metadata"]["measurements"][0]["within_tolerance"],
        Value::Bool(true),
        "{shown:#}"
    );
    assert_eq!(
        shown["metadata"]["may_become"],
        json!(["in_service", "broken", "retired"])
    );
    // The whole library in one read: the tool, its station, and every empty station.
    let overview = ok(&["tooling", "overview"]);
    let listed = &overview["metadata"]["assemblies"][0];
    assert_eq!(listed["assembly"], "t1", "{overview:#}");
    assert_eq!(listed["station"], 2);
    assert_eq!(listed["status"], "worn");
    assert_eq!(listed["usable"], Value::Bool(false));
    let stations = overview["metadata"]["machines"][0]["stations"]
        .as_array()
        .unwrap();
    assert_eq!(stations.len(), 6);
    assert_eq!(stations[1]["assembly"], "t1");
    assert_eq!(stations[0]["assembly"], Value::Null);
    let feeds = lsh.write(
        "feeds.json",
        json!({"material": "6061", "truth": "declared", "source": "catalogue p. 12",
               "spindle_rpm": 8000, "feed_mm_min": 900, "plunge_mm_min": 300}),
    );
    ok(&["tooling", "record-cutting-data", "em6", &feeds]);
    let listed = ok(&["tooling", "cutting-data", "em6", "--material", "6061"]);
    assert_eq!(listed["metadata"]["entries"][0]["truth"], "declared");
    // Refusals exit non-zero with the reason.
    let (code, value) = shop(&[
        "tooling",
        "set-status",
        "em6-001",
        "--status",
        "gone",
        "--reason",
        "x",
    ]);
    assert_ne!(code, 0, "{value:#}");
    let (code, value) = shop(&[
        "tooling",
        "load",
        "t1",
        "--machine",
        "mill-1",
        "--station",
        "3",
    ]);
    assert_ne!(code, 0);
    assert!(
        value["summary"]
            .as_str()
            .unwrap()
            .contains("already in station 2"),
        "{value:#}"
    );
    ok(&["tooling", "unload", "t1"]);
    ok(&["tooling", "dismantle", "t1", "--reason", "regrind"]);
    // The log replays to the same state.
    ok(&["verify"]);
    let state = ok(&["state"]);
    assert_eq!(
        state["tooling"]["serials"]["em6-001"]["statuses"][0]["status"],
        "worn"
    );
}

/// study.add and gate.accept judge costs and staleness from the shop quotes
/// valid now, as study.conclude and gate.check do: a made line priced only by
/// a quote is costed when a candidate is added, and a finding gate.check lists
/// as acceptable is accepted.
#[test]
fn a_study_candidate_and_a_gate_acceptance_see_the_valid_shop_quotes() {
    let lsh = Lsh::new();
    lsh.approver("mario");
    let shop = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .args(["--root", lsh.root.path().to_str().unwrap()])
            .args(["--tenant", "shop", "--actor", "mario", "--shop", "shop"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    let profile = lsh.write(
        "mill.json",
        serde_json::json!({"name":"mill","travel_mm":[120,80,50],"materials":["6061-T6"],"tools":[{"diameter_mm":20,"reach_mm":15}]}),
    );
    let book = lsh.write(
        "prices.json",
        serde_json::json!({"materials":{"6061-T6":{"density_kg_m3":2700,"price_per_kg_cents":1000,"removal_rate_mm3_min":5000}},"machine_rate_cents_per_hour":{"mill":6000},"setup_cents":250,"per_hole_minutes":0.25,"stock_allowance_mm_per_side":1,"gst_basis_points":1500,"validity_days":2}),
    );
    shop(&["declare-machine-profile", &profile]);
    shop(&["declare-price-book", &book]);

    lsh.ok(&["create-part", "block", "Block"]);
    let step = lsh.add("block.step", "model/step");
    let part = lsh.ok(&[
        "create-revision",
        "block",
        "--artifact",
        &format!("geometry={step}"),
        "--material",
        "6061-T6",
        "--quantity",
        "1",
    ])["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["inspect-geometry", &part]);
    let note_path = lsh.root.path().join("intake.txt");
    std::fs::write(&note_path, "Material: 6061-T6\n").unwrap();
    let note = lsh.ok(&[
        "add-artifact",
        note_path.to_str().unwrap(),
        "--media-type",
        "text/plain",
    ])["artifacts"][0]
        .as_str()
        .unwrap()
        .to_owned();
    let intake = lsh.ok(&["read-intake", "block", &note]);
    lsh.ok(&[
        "confirm-requirement",
        intake["metadata"]["requirements"][0].as_str().unwrap(),
    ]);
    lsh.ok(&["check-requirements", &part]);
    lsh.ok(&["--shop", "shop", "check-dfm", &part]);
    lsh.ok(&["--shop", "shop", "request-quote", &part, "--quantity", "1"]);

    lsh.ok(&["product", "create", "stand", "Stand"]);
    let lines = lsh.write(
        "lines.json",
        serde_json::json!([{ "designator": "A1", "item": { "part_revision": part }, "quantity": { "value": 1, "unit": "each" }, "route": "make" }]),
    );
    let revision = lsh.ok(&["product", "revise", "stand", &lines])["metadata"]["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    // A study ranked by cost: the only price is the quote.
    let study = lsh.write(
        "study.json",
        serde_json::json!({
            "product": "stand", "question": "Which costs least?", "fixed": [],
            "measures": [{ "measure": "cost_at", "build_quantity": 1, "better": "lower" }],
            "budget": { "max_candidates": 2, "wall_minutes": 30 }
        }),
    );
    lsh.ok(&["study", "open", "cost", &study]);
    let added = lsh.ok(&["--shop", "shop", "study", "add", "cost", &revision]);
    assert_eq!(added["metadata"]["ranked"], true, "{added:#}");

    // A hub-checked cost requirement relies on the quote; at pilot it is the
    // acceptable "not measured" finding, and gate.accept takes it.
    let requirement = lsh.write(
        "requirement.json",
        serde_json::json!({
            "product": "stand", "statement": "Costs at most $10,000.00 ex GST.", "source": "Brief",
            "method": "analysis", "check": { "check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 1_000_000 }
        }),
    );
    let id = lsh.ok(&["requirement", "add", &requirement])["metadata"]["requirement"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(&["requirement", "confirm", &id]);
    lsh.ok(&["--shop", "shop", "requirement", "check", &revision]);
    let key = format!("requirement:{id}:not_measured");
    let (_, checked) = lsh.run(&["--shop", "shop", "gate", "check", &revision, "pilot"]);
    let listed = checked["metadata"]["missing"]
        .as_array()
        .unwrap_or_else(|| panic!("{checked:#}"))
        .iter()
        .find(|condition| condition["key"] == key.as_str())
        .unwrap_or_else(|| panic!("{key} not in {checked:#}"))
        .clone();
    assert_eq!(listed["acceptable"], true, "{listed:#}");
    lsh.ok(&[
        "--shop",
        "shop",
        "gate",
        "accept",
        &revision,
        "pilot",
        "--finding",
        &key,
        "--reason",
        "Checked by analysis from the shop quote.",
    ]);
}
