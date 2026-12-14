//! The job editor end to end through `lsh job draft` (docs/22-job-editor.md):
//! a new job made from nothing, recorded through `job import`'s own checks
//! and run clean on the real engine; a new version filled from a stored one;
//! and every refusal the editor gives, each against its field.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Map, Value};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn read_fixture(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(fixture(name)).unwrap()).unwrap()
}

struct Lsh {
    root: tempfile::TempDir,
}

impl Lsh {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn command(&self, tenant: &str, shop: Option<&str>) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .args(["--root", self.root.path().to_str().unwrap()])
            .args(["--tenant", tenant, "--actor", "mario"])
            .env_remove("LSH_DESIGN_WORKER")
            .env_remove("LSH_ASSEMBLY_WORKER")
            .env_remove("LSH_SHOP");
        if let Some(shop) = shop {
            command.args(["--shop", shop]);
        }
        command
    }

    fn run(&self, tenant: &str, args: &[&str]) -> (i32, Value) {
        let output = self
            .command(tenant, Some("shop"))
            .args(args)
            .output()
            .unwrap();
        let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
        (output.status.code().unwrap(), value)
    }

    fn ok(&self, tenant: &str, args: &[&str]) -> Value {
        let (code, value) = self.run(tenant, args);
        assert_eq!(code, 0, "{args:?}: {value:#}");
        value
    }

    fn write(&self, name: &str, value: &Value) -> String {
        let path = self.root.path().join(name);
        std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// The editor's answer for a draft.
    fn draft(&self, draft: &Value) -> Value {
        let path = self.write("draft.json", draft);
        self.ok("acme", &["job", "draft", &path])
    }

    fn record(&self, draft: &Value) -> (i32, Value) {
        let path = self.write("draft.json", draft);
        self.run("acme", &["job", "draft", &path, "--record"])
    }
}

/// The shop the job fixtures need: mill-1, the tool library, the stock and
/// fixture records, a round bar, and part "plate" with the fixtures' revision.
fn setup(lsh: &Lsh) -> String {
    let records = read_fixture("job-shop-records.json");
    let release = read_fixture("job-release-records.json");
    let profile = lsh.write(
        "mill.json",
        &json!({"name": "mill-1", "travel_mm": [300, 200, 150], "materials": ["6061-T6"],
                "tools": [{"diameter_mm": 10, "reach_mm": 30}]}),
    );
    let capacity = lsh.write("capacity.json", &release["capacity"]);
    lsh.ok("shop", &["declare-machine-profile", &profile]);
    for (kind, id, key) in [
        ("define-cutter", "em10", "cutter"),
        ("define-holder", "bt30-er", "holder"),
        ("assemble", "em10-a", "assembly"),
    ] {
        let path = lsh.write(&format!("{id}.json"), &records[key]);
        lsh.ok("shop", &["tooling", kind, id, &path]);
    }
    lsh.ok(
        "shop",
        &["tooling", "declare-capacity", "mill-1", &capacity],
    );
    lsh.ok(
        "shop",
        &[
            "tooling",
            "load",
            "em10-a",
            "--machine",
            "mill-1",
            "--station",
            "1",
        ],
    );
    let measured = &records["measurement"];
    lsh.ok(
        "shop",
        &[
            "tooling",
            "measure",
            "em10-a",
            "--gauge-length",
            &measured["gauge_length_mm"].to_string(),
            "--diameter",
            &measured["diameter_mm"].to_string(),
            "--method",
            measured["method"].as_str().unwrap(),
            "--instrument",
            measured["instrument"].as_str().unwrap(),
        ],
    );
    for (id, spec) in release["stock"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-stock", id, &path]);
    }
    let bar = lsh.write(
        "bar.json",
        &json!({"material": "6061-T6", "shape": {"kind": "round_bar", "diameter_mm": 40, "length_mm": 100}}),
    );
    lsh.ok("shop", &["job", "declare-stock", "bar-1", &bar]);
    for (id, spec) in release["fixtures"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-fixture", id, &path]);
    }
    let added = lsh.ok(
        "acme",
        &[
            "add-artifact",
            fixture("job-plate-geometry.txt").to_str().unwrap(),
            "--media-type",
            "text/plain",
        ],
    );
    let geometry = added["artifacts"][0].as_str().unwrap().to_owned();
    let revision = |part: &str| {
        let created = lsh.ok(
            "acme",
            &[
                "create-revision",
                part,
                "--artifact",
                &format!("geometry={geometry}"),
                "--material",
                "6061-T6",
                "--quantity",
                "1",
            ],
        );
        created["metadata"]["revision"].as_str().unwrap().to_owned()
    };
    lsh.ok("acme", &["create-part", "plate", "Plate"]);
    lsh.ok("acme", &["create-part", "bracket", "Bracket"]);
    revision("bracket");
    revision("plate")
}

fn values(pairs: &[(&str, &str)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), json!(v)))
            .collect::<Map<_, _>>(),
    )
}

/// The sample face job, typed into the editor from nothing: every value as
/// a person types it, every choice from the hub's offer.
fn draft_from_nothing(job: &str, revision: &str, setup: &str, material: &str) -> Value {
    json!({
        "format": "lightspeed-job-draft-1",
        "values": values(&[
            ("job_id", job), ("part", "plate"), ("revision", revision),
            ("machine", "mill-1"), ("setup", setup),
            ("work_coordinate_code", "G54"),
            ("origin_x", "0"), ("origin_y", "0"), ("origin_z", "0"),
            ("x_axis_x", "1"), ("x_axis_y", "0"), ("x_axis_z", "0"),
            ("z_axis_x", "0"), ("z_axis_y", "0"), ("z_axis_z", "1"),
            ("home_x", "0"), ("home_y", "0"), ("home_z", "35"),
            ("stock", "stock-al6061-40x30x12"),
            ("corner_x", "0"), ("corner_y", "0"), ("corner_z", "0"), ("inner_margin", "0"),
            ("divisions_x", "16"), ("divisions_y", "12"), ("divisions_z", "6"),
            ("refine", "true"), ("band", "0.16"), ("max_cell", "0.08"),
            ("verification_subdivisions", "32"), ("material", material),
            ("inner_min_x", "0"), ("inner_min_y", "0"), ("inner_min_z", "0"),
            ("inner_max_x", "40"), ("inner_max_y", "30"), ("inner_max_z", "9.92"),
            ("outer_min_x", "0"), ("outer_min_y", "0"), ("outer_min_z", "0"),
            ("outer_max_x", "40"), ("outer_max_y", "30"), ("outer_max_z", "10.08"),
            ("check_leftover", "true"),
        ]),
        "fixtures": [
            {"values": values(&[("record", "vise-jaw-front"), ("frame", "part"),
                ("min_x", "-5"), ("min_y", "-12"), ("min_z", "-5"),
                ("max_x", "45"), ("max_y", "0"), ("max_z", "7"), ("allow_stock_contact", "true")])},
            {"values": values(&[("record", "vise-jaw-rear"), ("frame", "part"),
                ("min_x", "-5"), ("min_y", "30"), ("min_z", "-5"),
                ("max_x", "45"), ("max_y", "42"), ("max_z", "7"), ("allow_stock_contact", "true")])},
        ],
        "tools": [
            {"values": values(&[("assembly", "em10-a"), ("station", "1")]),
             "rows": [["35", "8", "600", "0.22"]]},
        ],
        "operations": [
            {"values": values(&[("id", "op1-face-top"), ("tool", "em10-a"), ("kind", "face"),
                ("source", "maker_data"), ("spindle_rpm", "10000"), ("feed", "1200"),
                ("plunge_feed", "300"), ("max_deflection", "0.02"),
                ("top_z", "12"), ("retract_z", "14"), ("clearance_z", "20"),
                ("min_x", "0"), ("min_y", "0"), ("max_x", "40"), ("max_y", "30"),
                ("bottom_z", "10"), ("max_stepdown", "1"), ("stepover", "5"), ("overhang", "6")])},
        ],
    })
}

fn section<'a>(answer: &'a Value, key: &str) -> &'a Value {
    answer["metadata"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == key)
        .unwrap_or_else(|| panic!("no section {key}"))
}

fn field<'a>(fields: &'a Value, key: &str) -> &'a Value {
    fields
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == key)
        .unwrap_or_else(|| panic!("no field {key}"))
}

fn choice_values(field: &Value) -> Vec<String> {
    field["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].as_str().unwrap().to_owned())
        .collect()
}

/// Requires a finding placed on `section`, `item` and `field` whose text holds `needle`.
fn has_finding(
    answer: &Value,
    section: &str,
    item: Option<u64>,
    field: Option<&str>,
    needle: &str,
) {
    let findings = answer["metadata"]["findings"].as_array().unwrap();
    let found = findings.iter().any(|f| {
        f["section"] == section
            && f["item"].as_u64() == item
            && f["field"].as_str() == field
            && f["text"].as_str().unwrap().contains(needle)
    });
    assert!(
        found,
        "no finding {section}/{item:?}/{field:?} with {needle:?} in {:#}",
        answer["metadata"]["findings"]
    );
    assert_eq!(answer["metadata"]["ready"], false);
    assert_eq!(answer["metadata"]["job_file"], Value::Null);
}

/// The setup and cutting data the hub offers once the sample job is imported.
fn offered(lsh: &Lsh, revision: &str) -> (String, String) {
    let mut probe = draft_from_nothing("probe", revision, "", "");
    probe["values"]["setup"] = json!("");
    let answer = lsh.draft(&probe);
    let setups = choice_values(field(&section(&answer, "machine")["fields"], "setup"));
    let materials = choice_values(field(&section(&answer, "stock")["fields"], "material"));
    assert_eq!(setups.len(), 1, "{answer:#}");
    assert_eq!(materials.len(), 2, "none and the sample's: {answer:#}");
    assert_eq!(materials[0], "none");
    (setups[0].clone(), materials[1].clone())
}

#[test]
fn a_job_made_from_nothing_is_the_job_file_import_accepts_and_runs_clean() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);

    // The empty draft: every section, nothing filled in, nothing ready.
    let empty = lsh.ok("acme", &["job", "draft"]);
    let keys: Vec<&str> = empty["metadata"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "job",
            "machine",
            "work_offset",
            "stock",
            "target",
            "fixtures",
            "tools",
            "operations"
        ]
    );
    assert_eq!(empty["metadata"]["ready"], false);
    has_finding(&empty, "job", None, Some("job_id"), "Enter the job id.");
    has_finding(
        &empty,
        "machine",
        None,
        Some("machine"),
        "Choose the shop machine.",
    );
    has_finding(
        &empty,
        "operations",
        None,
        None,
        "Add at least one operation.",
    );
    let machines = choice_values(field(&section(&empty, "machine")["fields"], "machine"));
    assert_eq!(machines, ["mill-1"]);
    let stock = choice_values(field(&section(&empty, "stock")["fields"], "stock"));
    assert_eq!(stock, ["bar-1", "stock-al6061-40x30x12"]);
    let parts = choice_values(field(&section(&empty, "job")["fields"], "part"));
    assert_eq!(parts, ["bracket", "plate"]);

    // No job version names mill-1 yet, so there is no setup to offer.
    let none = lsh.draft(&draft_from_nothing(
        "job-face-plate-02",
        &revision,
        "",
        "none",
    ));
    has_finding(
        &none,
        "machine",
        None,
        Some("setup"),
        "No job version imported for mill-1",
    );

    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (setup_id, material) = offered(&lsh, &revision);

    let draft = draft_from_nothing("job-face-plate-02", &revision, &setup_id, &material);
    let answer = lsh.draft(&draft);
    let meta = &answer["metadata"];
    assert_eq!(meta["findings"], json!([]), "{answer:#}");
    assert_eq!(meta["ready"], true);
    assert_eq!(meta["compiled"], true);
    assert_eq!(meta["record_title"], "Record job job-face-plate-02");
    // The job file is the sample's, with the new job id, and nothing else changed.
    let text = meta["job_file"].as_str().unwrap();
    let composed: Value = serde_json::from_str(text).unwrap();
    let mut expected = read_fixture("job-face-plate.json");
    expected["manifest"]["job_id"] = json!("job-face-plate-02");
    assert_eq!(composed, expected);
    // In canonical form: compact, keys sorted.
    assert!(!text.contains('\n') && !text.contains(": "));

    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    assert_eq!(recorded["metadata"]["job"], "job-face-plate-02");
    assert_eq!(recorded["metadata"]["version"], meta["version"]);
    assert_eq!(recorded["metadata"]["versions"], 1);
    let run = lsh.ok("acme", &["job", "run", "job-face-plate-02"]);
    assert_eq!(run["metadata"]["state"], "clean", "{run:#}");

    // The same draft again changes nothing, so it is not ready and cannot be recorded.
    let again = lsh.draft(&draft);
    has_finding(
        &again,
        "job",
        None,
        None,
        "same job file as version 1 of job job-face-plate-02",
    );
    let (code, refused) = lsh.record(&draft);
    assert_eq!(code, 1, "{refused:#}");
    assert_eq!(
        refused["summary"],
        "The draft is not ready to record, so nothing was recorded."
    );
    assert!(refused["findings"][0]
        .as_str()
        .unwrap()
        .contains("same job file"));
    let list = lsh.ok("acme", &["job", "list"]);
    assert_eq!(list["metadata"]["jobs"].as_array().unwrap().len(), 2);
    let shown = lsh.ok("acme", &["job", "show", "job-face-plate-02"]);
    assert_eq!(shown["metadata"]["versions"].as_array().unwrap().len(), 1);

    lsh.ok("acme", &["verify"]);
}

#[test]
fn new_version_fills_the_editor_from_a_stored_version_and_records_the_next_version() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (setup_id, material) = offered(&lsh, &revision);

    let from = lsh.ok("acme", &["job", "draft", "--from", "job-face-plate-01"]);
    let meta = &from["metadata"];
    assert!(meta["notes"][0]
        .as_str()
        .unwrap()
        .starts_with("Filled from version 1 of job job-face-plate-01."));
    assert_eq!(meta["notes"].as_array().unwrap().len(), 1, "{from:#}");
    assert_eq!(
        meta["words"]["title"],
        "New version of job job-face-plate-01"
    );
    // Every value the person would have typed, read back from the stored
    // version, and the version it was filled from.
    let shown = lsh.ok("acme", &["job", "show", "job-face-plate-01"]);
    let first = shown["metadata"]["versions"][0]["version"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut typed = draft_from_nothing("job-face-plate-01", &revision, &setup_id, &material);
    typed["from"] = json!({"job": "job-face-plate-01", "version": first});
    assert_eq!(meta["draft"], typed);
    has_finding(
        &from,
        "job",
        None,
        None,
        "same job file as version 1 of job job-face-plate-01",
    );
    assert_eq!(
        meta["record_title"],
        "Record version 2 of job job-face-plate-01"
    );

    let mut next = typed.clone();
    next["operations"][0]["values"]["spindle_rpm"] = json!("12000");
    let answer = lsh.draft(&next);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    // The note about the version it came from stays after the change.
    assert_eq!(answer["metadata"]["notes"], meta["notes"]);
    assert_eq!(answer["metadata"]["words"]["title"], meta["words"]["title"]);
    let (code, recorded) = lsh.record(&next);
    assert_eq!(code, 0, "{recorded:#}");
    assert_eq!(recorded["metadata"]["versions"], 2);
    let versions = lsh.ok("acme", &["job", "show", "job-face-plate-01"]);
    assert_eq!(
        versions["metadata"]["versions"].as_array().unwrap().len(),
        2
    );

    // An older version can be named.
    let from_first = lsh.ok(
        "acme",
        &[
            "job",
            "draft",
            "--from",
            "job-face-plate-01",
            "--version",
            &first,
        ],
    );
    assert_eq!(from_first["metadata"]["draft"], typed);
    let (code, _) = lsh.run("acme", &["job", "draft", "--from", "no-such-job"]);
    assert_eq!(code, 1);
    // A draft that names a version the hub does not hold is refused.
    let mut unknown = next.clone();
    unknown["from"]["version"] = json!("0".repeat(64));
    let path = lsh.write("unknown-from.json", &unknown);
    let (code, refused) = lsh.run("acme", &["job", "draft", &path]);
    assert_eq!(code, 1, "{refused:#}");
}

/// Every whole-number float of a job file written as an integer: 35.0 as 35.
fn integers(value: &mut Value) {
    match value {
        Value::Number(n) => {
            if let Some(f) = n.as_f64().filter(|f| f.fract() == 0.0 && n.is_f64()) {
                *value = json!(f as i64);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(integers),
        Value::Object(object) => object.values_mut().for_each(integers),
        _ => {}
    }
}

/// A stored job file that spells its whole numbers as integers means the
/// same as the editor's file with floats: a new version that changes
/// nothing is not ready and is not recorded.
#[test]
fn a_new_version_that_only_spells_numbers_differently_has_not_changed() {
    let lsh = Lsh::new();
    setup(&lsh);
    let mut file = read_fixture("job-face-plate.json");
    integers(&mut file);
    let text = serde_json::to_string(&file).unwrap();
    assert!(
        text.contains("\"home_position_part_mm\":[0,0,35]"),
        "{text}"
    );
    let path = lsh.write("integers.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-face-plate-01"]);
    has_finding(
        &from,
        "job",
        None,
        None,
        "same job file as version 1 of job job-face-plate-01",
    );
    let (code, refused) = lsh.record(&from["metadata"]["draft"]);
    assert_eq!(code, 1, "{refused:#}");
    let shown = lsh.ok("acme", &["job", "show", "job-face-plate-01"]);
    assert_eq!(shown["metadata"]["versions"].as_array().unwrap().len(), 1);
}

/// The stock boxes are worked in decimals from what was typed: a blank 12.7
/// tall with its lower corner at -12 tops out at 0.7, and a target flush
/// with that face, typed as 0.7, is ready. An inner margin of 0.3 gives an
/// inner box to 12.4, as a person would write it.
#[test]
fn the_stock_boxes_hold_the_numbers_a_person_would_write() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    let spec = lsh.write(
        "stock-127.json",
        &json!({"material": "6061-T6", "shape": {"kind": "box", "size_mm": [40, 30, 12.7]}}),
    );
    lsh.ok("shop", &["job", "declare-stock", "stock-127", &spec]);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (setup_id, material) = offered(&lsh, &revision);
    let mut draft = draft_from_nothing("job-flush", &revision, &setup_id, &material);
    for (key, value) in [
        ("stock", "stock-127"),
        ("corner_z", "-12"),
        ("inner_min_z", "-12"),
        ("inner_max_z", "0.5"),
        ("outer_min_z", "-12"),
        ("outer_max_z", "0.7"),
    ] {
        draft["values"][key] = json!(value);
    }
    draft["fixtures"] = json!([]);
    draft["operations"][0]["values"]["top_z"] = json!("0.7");
    draft["operations"][0]["values"]["bottom_z"] = json!("0.5");
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let file: Value =
        serde_json::from_str(answer["metadata"]["job_file"].as_str().unwrap()).unwrap();
    assert_eq!(
        file["manifest"]["stock"]["shape"]["outer"],
        json!([[0.0, 0.0, -12.0], [40.0, 30.0, 0.7]])
    );

    let mut margin = draft_from_nothing("job-margin", &revision, &setup_id, &material);
    margin["values"]["stock"] = json!("stock-127");
    margin["values"]["inner_margin"] = json!("0.3");
    let answer = lsh.draft(&margin);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let file: Value =
        serde_json::from_str(answer["metadata"]["job_file"].as_str().unwrap()).unwrap();
    assert_eq!(
        file["manifest"]["stock"]["shape"]["inner"],
        json!([[0.3, 0.3, 0.3], [39.7, 29.7, 12.4]])
    );
    let (code, recorded) = lsh.record(&margin);
    assert_eq!(code, 0, "{recorded:#}");
    // Filled back, the margin reads as it was typed.
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-margin"]);
    assert_eq!(from["metadata"]["draft"]["values"]["inner_margin"], "0.3");
}

#[test]
fn a_new_version_of_a_job_with_a_typed_tool_says_what_it_leaves_out() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    // The typed-tool sample, on this test's revision of part plate.
    let mut typed = read_fixture("job-face-plate-typed-tool.json");
    typed["manifest"]["revision"] = json!(revision);
    let path = lsh.write("typed.json", &typed);
    lsh.ok("acme", &["job", "import", &path]);
    let job = typed["manifest"]["job_id"].as_str().unwrap();
    let from = lsh.ok("acme", &["job", "draft", "--from", job]);
    let notes = from["metadata"]["notes"].as_array().unwrap();
    assert!(
        notes
            .iter()
            .any(|n| n.as_str().unwrap().contains("typed in this version")),
        "{from:#}"
    );
    assert_eq!(from["metadata"]["ready"], false);
    // The note stays on every later answer, so it is in front of the person
    // when they record.
    let mut changed = from["metadata"]["draft"].clone();
    changed["values"]["home_z"] = json!("36");
    let answer = lsh.draft(&changed);
    assert_eq!(answer["metadata"]["notes"], from["metadata"]["notes"]);
}

type Change = fn(&mut Value);
/// A change to the draft, and the section, item, field and words of the finding it gives.
type Case = (
    Change,
    &'static str,
    Option<u64>,
    Option<&'static str>,
    &'static str,
);

/// One refusal per rule, each placed on its field. Each mutates the sample
/// draft that is otherwise ready.
#[test]
fn every_problem_is_placed_against_its_field_and_nothing_is_recorded() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (setup_id, material) = offered(&lsh, &revision);
    let base = draft_from_nothing("job-new", &revision, &setup_id, &material);
    assert_eq!(lsh.draft(&base)["metadata"]["ready"], true);

    let cases: Vec<Case> = vec![
        (
            |d| d["values"]["job_id"] = json!("Bad Id!"),
            "job",
            None,
            Some("job_id"),
            "cannot be used",
        ),
        (
            |d| d["values"]["part"] = json!("bracket"),
            "job",
            None,
            Some("revision"),
            "not one of the choices",
        ),
        (
            |d| {
                d["values"]["job_id"] = json!("job-face-plate-01");
                d["values"]["part"] = json!("bracket");
            },
            "job",
            None,
            Some("part"),
            "is for part plate",
        ),
        (
            |d| d["values"]["machine"] = json!("mill-9"),
            "machine",
            None,
            Some("machine"),
            "not one of the choices",
        ),
        (
            |d| d["values"]["setup"] = json!("nonsense"),
            "machine",
            None,
            Some("setup"),
            "not one of the choices",
        ),
        (
            |d| d["values"]["work_coordinate_code"] = json!("G60"),
            "work_offset",
            None,
            Some("work_coordinate_code"),
            "not one of the choices",
        ),
        (
            |d| d["values"]["origin_x"] = json!("zero"),
            "work_offset",
            None,
            Some("origin_x"),
            "not a number",
        ),
        (
            |d| d["values"]["home_z"] = json!("15"),
            "work_offset",
            None,
            Some("home_z"),
            "Compile:",
        ),
        (
            |d| d["values"]["stock"] = json!("bar-1"),
            "stock",
            None,
            Some("stock"),
            "round bar",
        ),
        (
            |d| d["values"]["inner_margin"] = json!("-1"),
            "stock",
            None,
            Some("inner_margin"),
            "cannot be below 0",
        ),
        (
            |d| {
                d["values"]["divisions_x"] = json!("2000");
                d["values"]["divisions_y"] = json!("2000");
            },
            "stock",
            None,
            Some("divisions_x"),
            "over the cap",
        ),
        (
            |d| d["values"]["divisions_y"] = json!("1.5"),
            "stock",
            None,
            Some("divisions_y"),
            "not a whole number",
        ),
        (
            |d| d["values"]["band"] = json!(""),
            "stock",
            None,
            Some("band"),
            "Enter the refinement band.",
        ),
        (
            |d| d["values"]["refine"] = json!("True"),
            "stock",
            None,
            Some("refine"),
            "is not a value for",
        ),
        (
            |d| d["values"]["check_leftover"] = json!("yes"),
            "target",
            None,
            Some("check_leftover"),
            "is not a value for",
        ),
        (
            |d| d["fixtures"][0]["values"]["allow_stock_contact"] = json!("1"),
            "fixtures",
            Some(0),
            Some("allow_stock_contact"),
            "is not a value for",
        ),
        (
            |d| d["values"]["verification_subdivisions"] = json!("2000"),
            "stock",
            None,
            Some("verification_subdivisions"),
            "from 1 to 1024",
        ),
        (
            |d| d["values"]["inner_max_z"] = json!("20"),
            "stock",
            None,
            None,
            "Compile:",
        ),
        (
            |d| d["fixtures"][0]["values"]["record"] = json!("vise-9"),
            "fixtures",
            Some(0),
            Some("record"),
            "not one of the choices",
        ),
        (
            |d| d["fixtures"][1]["values"]["record"] = json!("vise-jaw-front"),
            "fixtures",
            Some(1),
            Some("record"),
            "already fixture 1",
        ),
        (
            |d| d["fixtures"][0]["values"]["max_z"] = json!("-5"),
            "fixtures",
            Some(0),
            None,
            "Compile:",
        ),
        (
            |d| d["tools"] = json!([]),
            "tools",
            None,
            None,
            "Add at least one tool.",
        ),
        (
            |d| d["tools"][0]["values"]["assembly"] = json!("em99"),
            "tools",
            Some(0),
            Some("assembly"),
            "not one of the choices",
        ),
        (
            |d| {
                let mut tool = d["tools"][0].clone();
                tool["values"]["station"] = json!("2");
                d["tools"].as_array_mut().unwrap().push(tool);
            },
            "tools",
            Some(1),
            Some("assembly"),
            "Assembly em10-a is already tool 1",
        ),
        (
            |d| {
                let tool = d["tools"][0].clone();
                d["tools"].as_array_mut().unwrap().push(tool);
            },
            "tools",
            Some(1),
            Some("station"),
            "Station 1 is already used by tool 1",
        ),
        (
            |d| {
                let tool = d["tools"][0].clone();
                d["tools"] = Value::Array(vec![tool; 17]);
            },
            "tools",
            None,
            None,
            "There are 17 tools; at most 16 are allowed.",
        ),
        (
            |d| d["tools"][0]["rows"] = Value::Array(vec![json!(["35", "8", "600", "0.22"]); 2001]),
            "tools",
            Some(0),
            Some("rows"),
            "There are 2001 sections; at most 2000 are allowed.",
        ),
        (
            |d| d["tools"][0]["values"]["station"] = json!("0"),
            "tools",
            Some(0),
            Some("station"),
            "from 1 to",
        ),
        (
            |d| d["tools"][0]["rows"] = json!([["35", "eight", "600", "0.22"]]),
            "tools",
            Some(0),
            Some("rows"),
            "not a number",
        ),
        (
            |d| d["operations"][0]["values"]["tool"] = json!("em99"),
            "operations",
            Some(0),
            Some("tool"),
            "not one of the choices",
        ),
        (
            |d| d["operations"][0]["values"]["spindle_rpm"] = json!("fast"),
            "operations",
            Some(0),
            Some("spindle_rpm"),
            "not a number",
        ),
        (
            |d| d["operations"][0]["values"]["spindle_rpm"] = json!("25000"),
            "operations",
            Some(0),
            Some("spindle_rpm"),
            "Compile:",
        ),
        (
            |d| d["operations"][0]["values"]["stepover"] = json!("12"),
            "operations",
            Some(0),
            Some("stepover"),
            "Compile:",
        ),
        (
            |d| d["operations"][0]["values"]["retract_z"] = json!("11"),
            "operations",
            Some(0),
            Some("top_z"),
            "Compile:",
        ),
        (
            |d| d["operations"][0]["values"]["kind"] = json!("spiral"),
            "operations",
            Some(0),
            Some("kind"),
            "not one of the choices",
        ),
        (
            |d| {
                d["operations"][0]["values"]
                    .as_object_mut()
                    .unwrap()
                    .remove("bottom_z");
            },
            "operations",
            Some(0),
            Some("bottom_z"),
            "Enter the bottom.",
        ),
        (
            |d| d["tools"][0]["rows"] = json!([]),
            "operations",
            Some(0),
            Some("max_deflection"),
            "requires structural_sections",
        ),
        (
            |d| {
                let op = d["operations"][0].clone();
                d["operations"].as_array_mut().unwrap().push(op);
            },
            "operations",
            Some(1),
            Some("id"),
            "already named op1-face-top",
        ),
        (
            |d| {
                d["operations"][0]["values"]["kind"] = json!("drill");
                d["operations"][0]["values"]["retract"] = json!("feed");
            },
            "operations",
            Some(0),
            Some("retract_feed"),
            "Enter the retract feed.",
        ),
        (
            |d| d["operations"][0]["values"]["kind"] = json!("drill"),
            "operations",
            Some(0),
            Some("rows"),
            "Add at least one hole.",
        ),
        (
            // The library end mill has a diameter tolerance, so a rapid
            // retract is refused, and the refusal is on the retract.
            |d| {
                let op = &mut d["operations"][0];
                op["values"]["kind"] = json!("drill");
                op["values"]["retract"] = json!("rapid");
                op["values"]["bottom_z"] = json!("11");
                op["values"]["max_deflection"] = json!("");
                op["rows"] = json!([["10", "10"]]);
            },
            "operations",
            Some(0),
            Some("retract"),
            "rapid hole retract requires",
        ),
        (
            |d| d["operations"][0]["values"]["kind"] = json!("pocket_rect"),
            "operations",
            Some(0),
            Some("direction"),
            "Choose the direction.",
        ),
        (
            |d| d["operations"][0]["values"]["kind"] = json!("contour_rect"),
            "operations",
            Some(0),
            Some("passes"),
            "Enter the radial passes.",
        ),
    ];
    for (change, section, item, field, needle) in cases {
        let mut draft = base.clone();
        change(&mut draft);
        let answer = lsh.draft(&draft);
        has_finding(&answer, section, item, field, needle);
        let (code, refused) = lsh.record(&draft);
        assert_eq!(code, 1, "{refused:#}");
        assert_eq!(refused["ok"], false);
    }
    // Each strategy the editor offers, ready and compiled, composes the
    // strategy the engine reads, key for key.
    let strategies: [(Value, Value); 3] = [
        (
            values(&[
                ("kind", "drill"),
                ("retract", "feed"),
                ("retract_feed", "300"),
                ("bottom_z", "11"),
                ("peck_depth", "0.5"),
                ("max_deflection", ""),
            ]),
            json!({"kind": "drill", "holes_xy_mm": [[10.0, 10.0], [30.0, 20.0]],
                   "bottom_z_mm": 11.0, "peck_depth_mm": 0.5,
                   "retract": {"mode": "feed", "feed_mm_min": 300.0}}),
        ),
        (
            values(&[
                ("kind", "pocket_rect"),
                ("min_x", "5"),
                ("min_y", "4"),
                ("max_x", "35"),
                ("max_y", "26"),
                ("bottom_z", "11"),
                ("max_stepdown", "0.5"),
                ("stepover", "4"),
                ("radial_stock", "0.1"),
                ("axial_stock", "0.05"),
                ("direction", "conventional"),
                ("max_deflection", ""),
            ]),
            json!({"kind": "pocket_rect", "min_xy_mm": [5.0, 4.0], "max_xy_mm": [35.0, 26.0],
                   "bottom_z_mm": 11.0, "max_stepdown_mm": 0.5, "stepover_mm": 4.0,
                   "radial_stock_to_leave_mm": 0.1, "axial_stock_to_leave_mm": 0.05,
                   "direction": "conventional"}),
        ),
        (
            values(&[
                ("kind", "contour_rect"),
                ("min_x", "8"),
                ("min_y", "6"),
                ("max_x", "32"),
                ("max_y", "24"),
                ("bottom_z", "11"),
                ("max_stepdown", "0.5"),
                ("stepover", "2"),
                ("passes", "2"),
                ("radial_stock", "0.1"),
                ("axial_stock", "0.05"),
                ("direction", "climb"),
                ("max_deflection", ""),
            ]),
            json!({"kind": "contour_rect", "boss_min_xy_mm": [8.0, 6.0],
                   "boss_max_xy_mm": [32.0, 24.0], "bottom_z_mm": 11.0,
                   "max_stepdown_mm": 0.5, "radial_offset_passes": 2, "stepover_mm": 2.0,
                   "radial_stock_to_leave_mm": 0.1, "axial_stock_to_leave_mm": 0.05,
                   "direction": "climb"}),
        ),
    ];
    for (change, strategy) in strategies {
        let mut draft = base.clone();
        let op = &mut draft["operations"][0];
        for (key, value) in change.as_object().unwrap() {
            op["values"][key] = value.clone();
        }
        if strategy["kind"] == "drill" {
            op["rows"] = json!([["10", "10"], ["30", "20"]]);
        }
        let answer = lsh.draft(&draft);
        assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
        assert_eq!(answer["metadata"]["compiled"], true, "{answer:#}");
        let file: Value =
            serde_json::from_str(answer["metadata"]["job_file"].as_str().unwrap()).unwrap();
        assert_eq!(
            file["manifest"]["operations"][0]["strategy"], strategy,
            "{strategy:#}"
        );
    }

    // A job file over the size limit is a problem on the draft, not a
    // refusal of the read: the draft, larger than a job file may be, is read.
    let mut large = base.clone();
    let holes: Vec<Value> = (0..2000)
        .map(|i| json!([format!("{}.123456", i % 40), "15.654321"]))
        .collect();
    let drill = json!({"values": values(&[
        ("tool", "em10-a"), ("kind", "drill"), ("source", "maker_data"),
        ("spindle_rpm", "10000"), ("feed", "1200"), ("plunge_feed", "300"),
        ("top_z", "12"), ("retract_z", "14"), ("clearance_z", "20"),
        ("bottom_z", "11"), ("retract", "feed"), ("retract_feed", "300"),
    ]), "rows": holes});
    large["operations"] = Value::Array(
        (0..30)
            .map(|i| {
                let mut op = drill.clone();
                op["values"]["id"] = json!(format!("op{i}"));
                op
            })
            .collect(),
    );
    let path = lsh.write("large.json", &large);
    assert!(std::fs::metadata(&path).unwrap().len() > 1024 * 1024);
    let answer = lsh.draft(&large);
    has_finding(&answer, "job", None, None, "Use fewer holes or operations.");

    // A tool the engine cannot build is a problem on its assembly: here its
    // latest measurement is out of tolerance.
    lsh.ok(
        "shop",
        &[
            "tooling",
            "measure",
            "em10-a",
            "--gauge-length",
            "80",
            "--diameter",
            "12",
            "--method",
            "presetter",
            "--instrument",
            "probe-1",
        ],
    );
    let answer = lsh.draft(&base);
    has_finding(
        &answer,
        "tools",
        Some(0),
        Some("assembly"),
        "out of tolerance",
    );

    // Refused outright: a draft in another format, and one with too many operations.
    let mut wrong = base.clone();
    wrong["format"] = json!("lightspeed-job-draft-0");
    let path = lsh.write("wrong.json", &wrong);
    let (code, refused) = lsh.run("acme", &["job", "draft", &path]);
    assert_eq!(code, 1);
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("lightspeed-job-draft-1"),
        "{refused:#}"
    );
    let mut many = base.clone();
    let op = many["operations"][0].clone();
    many["operations"] = Value::Array(vec![op; 65]);
    let path = lsh.write("many.json", &many);
    let (code, refused) = lsh.run("acme", &["job", "draft", &path]);
    assert_eq!(code, 1);
    assert!(
        refused["summary"].as_str().unwrap().contains("at most 64"),
        "{refused:#}"
    );
    let mut fixtures = base.clone();
    let fixture = fixtures["fixtures"][0].clone();
    fixtures["fixtures"] = Value::Array(vec![fixture; 33]);
    let path = lsh.write("fixtures.json", &fixtures);
    let (code, refused) = lsh.run("acme", &["job", "draft", &path]);
    assert_eq!(code, 1);
    assert!(
        refused["summary"].as_str().unwrap().contains("at most 32"),
        "{refused:#}"
    );
    // A draft at every limit, written compact as the app writes it, is read;
    // a draft file over 8 MiB is refused as the draft file.
    let mut full = base.clone();
    let holes: Vec<Value> = (0..2000)
        .map(|i| json!([format!("{}.456", 100 + i % 900), "98.765"]))
        .collect();
    full["operations"] = Value::Array(
        (0..64)
            .map(|i| {
                let mut op = base["operations"][0].clone();
                op["values"]["id"] = json!(format!("op{i}"));
                op["values"]["kind"] = json!("drill");
                op["rows"] = Value::Array(holes.clone());
                op
            })
            .collect(),
    );
    let mut tool = base["tools"][0].clone();
    tool["rows"] = Value::Array(vec![json!(["35.5", "8.25", "600", "0.22"]); 2000]);
    full["tools"] = Value::Array(vec![tool; 16]);
    let path = lsh.write("full.json", &full);
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size > 1024 * 1024 && size < 8 * 1024 * 1024, "{size}");
    let (code, answer) = lsh.run("acme", &["job", "draft", &path]);
    assert_eq!(code, 0, "{answer:#}");
    let mut oversized = base.clone();
    oversized["values"]["job_id"] = json!("x".repeat(8 * 1024 * 1024));
    let path = lsh.write("oversized.json", &oversized);
    let (code, refused) = lsh.run("acme", &["job", "draft", &path]);
    assert_eq!(code, 1);
    assert!(
        refused["summary"].as_str().unwrap().contains("draft file"),
        "{refused:#}"
    );
    let mut unknown = base.clone();
    unknown["extra"] = json!(1);
    let path = lsh.write("unknown.json", &unknown);
    let (code, _) = lsh.run("acme", &["job", "draft", &path]);
    assert_eq!(code, 1);

    // With no shop set, the machine cannot be offered and nothing is ready.
    let path = lsh.write("base.json", &base);
    let output = lsh
        .command("acme", None)
        .args(["job", "draft", &path])
        .output()
        .unwrap();
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
    has_finding(&answer, "machine", None, None, "No shop is set");

    // Nothing above was recorded.
    let list = lsh.ok("acme", &["job", "list"]);
    assert_eq!(list["metadata"]["jobs"].as_array().unwrap().len(), 1);
}

/// A hub with the engine but no compile check (docs/22, decision 5) still
/// composes the job file and runs the import's checks, and its ready text
/// says compile problems show only when the job runs.
#[test]
fn a_hub_with_no_compile_check_says_so_when_the_draft_is_ready() {
    use harness_core::job::editor::Draft;
    use harness_core::job::JobCommand;
    use harness_core::{ActorId, Command, Context, Hub, Role, TenantId};

    let lsh = Lsh::new();
    let revision = setup(&lsh);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (setup_id, material) = offered(&lsh, &revision);
    let base = draft_from_nothing("job-unchecked", &revision, &setup_id, &material);
    let draft: Draft = serde_json::from_value(base).unwrap();
    let hub = Hub::open(lsh.root.path())
        .with_cam(Box::new(harness_cam::LocalCamEngine))
        .with_shop(TenantId::parse("shop").unwrap());
    let context = Context {
        tenant: TenantId::parse("acme").unwrap(),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    };
    let answer = hub.execute(&context, Command::Job(JobCommand::Draft { draft }));
    assert!(answer.ok, "{answer:?}");
    assert_eq!(answer.metadata["ready"], true, "{answer:?}");
    assert_eq!(answer.metadata["compiled"], Value::Null);
    assert_eq!(
        answer.metadata["ready_text"],
        "Ready to record. The hub composed the job file and ran the import's checks on it. This hub cannot compile it, so compile problems show only when the job runs."
    );
    assert!(answer.metadata["job_file"].is_string());
}
