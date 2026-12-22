//! The job editor end to end through `lsh job draft` (docs/22-job-editor.md):
//! a new job made from nothing, recorded through `job import`'s own checks
//! and run clean on the real engine; a new version filled from a stored one;
//! and every refusal the editor gives, each against its field.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::editor::{
    choice_values, draft_from_nothing, field, has_finding, offered, section, setup, values,
};
use common::{fixture, read_fixture, Lsh};
use serde_json::{json, Value};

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
    // A new job starts with the work offset at the origin along the
    // machine's axes and the stock corner at the origin, and nothing else.
    let started = &empty["metadata"]["draft"]["values"];
    assert_eq!(
        started,
        &json!({
            "origin_x": "0", "origin_y": "0", "origin_z": "0",
            "x_axis_x": "1", "x_axis_y": "0", "x_axis_z": "0",
            "z_axis_x": "0", "z_axis_y": "0", "z_axis_z": "1",
            "corner_x": "0", "corner_y": "0", "corner_z": "0",
        })
    );
    let findings = empty["metadata"]["findings"].as_array().unwrap();
    assert!(
        !findings
            .iter()
            .any(|f| f["section"] == "work_offset" && f["field"] == "origin_x"),
        "{findings:#?}"
    );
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
        "No machine setup is declared for mill-1, and no job version imported for it declares one",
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
    assert_eq!(meta["planned"], true);
    assert!(meta["ready_text"]
        .as_str()
        .unwrap()
        .contains("planned its toolpaths within the machine's travel as a run does. Collisions with the stock and fixtures are checked when the job runs."));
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
    // It is the older version unchanged, which is how a person goes back.
    assert_eq!(from_first["metadata"]["ready"], true, "{from_first:#}");
    let (code, back) = lsh.record(&typed);
    assert_eq!(code, 0, "{back:#}");
    assert_eq!(back["metadata"]["versions"], 3);
    // Now it is the latest, so it has nothing to record, and version 2 has.
    let answer = lsh.draft(&typed);
    has_finding(
        &answer,
        "job",
        None,
        None,
        "same job file as version 3 of job job-face-plate-01",
    );
    assert_eq!(lsh.draft(&next)["metadata"]["ready"], true);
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
            // A valid frame turned 90 degrees about Z: the post can only
            // shift the work zero, so the engine refuses it here.
            |d| {
                d["values"]["x_axis_x"] = json!("0");
                d["values"]["x_axis_y"] = json!("1");
            },
            "work_offset",
            None,
            None,
            "turns the part's axes",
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
            // More decimals than the program has: the run would verify one
            // feed and the machine use another.
            |d| d["operations"][0]["values"]["feed"] = json!("1234.44"),
            "operations",
            Some(0),
            Some("feed"),
            "so the program would say 1234.4. Give 1234.4 instead",
        ),
        (
            |d| {
                let op = &mut d["operations"][0];
                op["values"]["kind"] = json!("drill");
                op["values"]["bottom_z"] = json!("11");
                op["values"]["retract"] = json!("feed");
                op["values"]["retract_feed"] = json!("250.25");
                op["rows"] = json!([["20", "15"]]);
            },
            "operations",
            Some(0),
            Some("retract_feed"),
            "so the program would say 250.2. Give 250.2 instead",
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
        // Each goes straight down into metal somewhere, and the library does
        // not say that em10-a cuts at its centre: a problem on the
        // operation's tool until the person says it does.
        has_finding(
            &lsh.draft(&draft),
            "operations",
            Some(0),
            Some("tool"),
            "not declared to cut at its centre",
        );
        draft["tools"][0]["values"]["centre_cutting"] = json!("true");
        let answer = lsh.draft(&draft);
        assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
        assert_eq!(answer["metadata"]["compiled"], true, "{answer:#}");
        let file: Value =
            serde_json::from_str(answer["metadata"]["job_file"].as_str().unwrap()).unwrap();
        assert_eq!(
            file["manifest"]["operations"][0]["strategy"], strategy,
            "{strategy:#}"
        );
        assert_eq!(file["library_tools"][0]["centre_cutting"], true);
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
        .command("acme", "mario", None)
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

#[test]
fn a_draft_whose_cut_leaves_the_machine_travel_is_not_ready_and_says_why_plainly() {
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
    let mut draft = draft_from_nothing("job-off-travel", &revision, &setup_id, &material);
    // The work offset 200 mm along X puts the face cut past the X travel.
    draft["values"]["origin_x"] = json!("200");
    let answer = lsh.draft(&draft);
    has_finding(
        &answer,
        "operations",
        Some(0),
        None,
        "Operation op1-face-top cannot be planned: the tool would be at X ",
    );
    assert_eq!(answer["metadata"]["compiled"], false);
    assert_eq!(answer["metadata"]["planned"], false);
}

/// The gate's part size check, in the editor: once the part's geometry
/// passed inspection, a draft whose finished part envelope the part does
/// not fit says so on the Finished part envelope section, in the gate's own
/// words, and is not ready to record.
#[test]
fn a_draft_whose_envelope_the_inspected_part_does_not_fit_says_so_on_the_envelope() {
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
    let draft =
        |revision: &str| draft_from_nothing("job-face-plate-02", revision, &setup_id, &material);
    // The stand-in text geometry is never inspected: nothing to compare.
    let answer = lsh.draft(&draft(&revision));
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");

    let step_revision = |path: &std::path::Path, parent: &str| {
        let added = lsh.ok(
            "acme",
            &[
                "add-artifact",
                path.to_str().unwrap(),
                "--media-type",
                "model/step",
            ],
        );
        let created = lsh.ok(
            "acme",
            &[
                "create-revision",
                "plate",
                "--artifact",
                &format!("geometry={}", added["artifacts"][0].as_str().unwrap()),
                "--material",
                "6061-T6",
                "--quantity",
                "1",
                "--parent",
                parent,
            ],
        );
        let revision = created["metadata"]["revision"].as_str().unwrap().to_owned();
        lsh.ok("acme", &["inspect-geometry", &revision]);
        revision
    };
    // The geometry tests' block is 40 by 30 by 20 mm: too high for the plate.
    let block = step_revision(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../harness-geometry/tests/fixtures/block.step"),
        &revision,
    );
    let answer = lsh.draft(&draft(&block));
    has_finding(
        &answer,
        "target",
        None,
        None,
        "The inspected part, 40 by 30 by 20 mm, does not fit the job's finished part envelope, 40 by 30 by 9.92 mm to 40 by 30 by 10.08 mm: its smallest size, 20 mm, is more than 0.01 mm outside 9.92 to 10.08 mm. Sizes are compared largest to smallest, so it does not matter which way the part is turned. Correct the envelope here, or choose the right revision of the part.",
    );
    // The plate itself fits, and the draft is ready.
    let plate = step_revision(&fixture("job-plate.step"), &block);
    let answer = lsh.draft(&draft(&plate));
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
}

#[test]
fn a_mistyped_key_is_a_problem_and_a_value_of_another_strategy_is_noted() {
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

    // Each of these was dropped without a word: a hole drilled in one
    // plunge, no deflection limit and no leftover check.
    let mut typos = base.clone();
    typos["values"]["check_left_over"] = json!("true");
    typos["operations"][0]["values"]["peck_dept"] = json!("1");
    typos["tools"][0]["values"]["statoin"] = json!("4");
    typos["fixtures"][1]["values"]["allow_contact"] = json!("true");
    let answer = lsh.draft(&typos);
    assert_eq!(answer["metadata"]["ready"], false);
    for (section, item, text) in [
        (
            "job",
            None,
            "No field here is named \"check_left_over\", so its value \"true\" would be left out.",
        ),
        ("operations", Some(0), "\"peck_dept\", so its value \"1\""),
        ("tools", Some(0), "\"statoin\""),
        ("fixtures", Some(1), "\"allow_contact\""),
    ] {
        has_finding(&answer, section, item, None, text);
    }

    // The app keeps what was typed for another strategy, and a blank or a
    // stamp is nothing to say: only a value that is not used is noted.
    let mut kept = base.clone();
    let values = &mut kept["operations"][0]["values"];
    values["peck_depth"] = json!("1");
    values["direction"] = json!("climb");
    values["passes"] = json!("");
    values["feed_typed_for"] = json!("em10-a");
    kept["values"]["band"] = json!("0.5");
    kept["values"]["refine"] = json!("false");
    let answer = lsh.draft(&kept);
    let notes = answer["metadata"]["notes"].as_array().unwrap();
    assert_eq!(
        notes[notes.len() - 1],
        "Operation 1: op1-face-top, face: direction and peck_depth are not used. Another kind of operation has it."
    );
    assert!(
        notes[0]
            .as_str()
            .unwrap()
            .starts_with("Stock and grid: band"),
        "{notes:#?}"
    );
}

#[test]
fn a_job_for_an_older_revision_of_the_part_is_told_so_before_it_runs() {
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
    let draft = draft_from_nothing("job-old", &revision, &setup_id, &material);
    let latest = lsh.draft(&draft);
    assert_eq!(latest["metadata"]["notes"], json!([]));
    assert_eq!(
        field(&section(&latest, "job")["fields"], "revision")["help"],
        Value::Null
    );

    let file = fixture("job-plate-geometry.txt");
    let file = [
        "add-artifact",
        file.to_str().unwrap(),
        "--media-type",
        "text/plain",
    ];
    let geometry = lsh.ok("acme", &file)["artifacts"][0].clone();
    lsh.ok(
        "acme",
        &[
            "create-revision",
            "plate",
            "--artifact",
            &format!("geometry={}", geometry.as_str().unwrap()),
            "--parent",
            &revision,
            "--material",
            "6061-T6",
            "--quantity",
            "2",
        ],
    );
    let says = "Revision 1 of 2 of part plate is not the latest, so a job for it can run but cannot be released. Make the job for the latest revision.";
    // On the revision field and in the notes; the draft may still be made.
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["notes"], json!([says]));
    assert_eq!(
        field(&section(&answer, "job")["fields"], "revision")["help"],
        says
    );
    assert_eq!(answer["metadata"]["ready"], true);
    // And on the import and the run, which may take minutes.
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    assert_eq!(recorded["findings"], json!([says]));
    let run = lsh.ok("acme", &["job", "run", "job-old"]);
    assert_eq!(run["findings"], json!([says]));
}

/// Imports the sample job file as `job` at `rpm`, on `machine`. Returns its
/// digest.
fn import_at(lsh: &Lsh, job: &str, rpm: u32, machine: &str) -> String {
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["job_id"] = json!(job);
    file["machine"] = json!(machine);
    file["manifest"]["operations"][0]["cutting"]["spindle_rpm"] = json!(rpm);
    let path = lsh.write("version.json", &file);
    lsh.ok("acme", &["job", "import", &path])["metadata"]["version"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Changes one byte of the stored file of `digest`.
fn damage(lsh: &Lsh, digest: &str) {
    let mut folders = vec![lsh.root.path().to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.to_str().unwrap().replace('/', "").ends_with(digest) {
                let mut bytes = std::fs::read(&path).unwrap();
                bytes[10] ^= 1;
                std::fs::remove_file(&path).unwrap();
                std::fs::write(&path, bytes).unwrap();
                return;
            }
        }
    }
    panic!("no stored file {digest}");
}

/// The setups and force data a draft's answer offers.
fn offers(answer: &Value) -> [Vec<String>; 2] {
    [("machine", "setup"), ("stock", "material")]
        .map(|(key, name)| choice_values(field(&section(answer, key)["fields"], name)))
}

#[test]
fn a_draft_opens_no_old_job_file_it_does_not_need_and_a_damaged_one_stops_nothing() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    let first = import_at(&lsh, "job-a", 9000, "mill-1");
    let (setup_id, material) = offered(&lsh, &revision);
    let draft = draft_from_nothing("job-new", &revision, &setup_id, &material);
    let before = lsh.draft(&draft);
    assert_eq!(before["metadata"]["ready"], true, "{before:#}");
    // Twelve more versions with the same setup and force data. With each of
    // their files damaged the answer is the same, so none of them is opened,
    // and an answer takes as long with many versions as with one.
    let later: Vec<String> = (1..=12)
        .map(|n| import_at(&lsh, "job-a", 9000 + n * 10, "mill-1"))
        .collect();
    for version in &later {
        damage(&lsh, version);
    }
    assert_eq!(lsh.draft(&draft), before);

    // The first file is where the setup is read from. Damaged, it is named
    // in a note, and the setup is read from the next version that has it.
    let good = import_at(&lsh, "job-b", 9500, "mill-1");
    damage(&lsh, &first);
    let answer = lsh.draft(&draft);
    assert_eq!(offers(&answer), offers(&before));
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let notes = answer["metadata"]["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 13, "{notes:#?}");
    assert!(
        notes[0].as_str().unwrap().starts_with(
            "Version 1 of job job-a cannot be read, so a machine setup or force data that only it carries is not offered: "
        ),
        "{notes:#?}"
    );
    // Filling a new version from a damaged one is refused by name.
    let args = ["job", "draft", "--from", "job-a", "--version", &first];
    let (code, refused) = lsh.run("acme", &args);
    assert_eq!(code, 1);
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("version 1 of job job-a cannot be read"),
        "{refused:#}"
    );
    assert!(lsh
        .run(
            "acme",
            &["job", "draft", "--from", "job-b", "--version", &good]
        )
        .1["ok"]
        .as_bool()
        .unwrap());
}

#[test]
fn the_same_setup_on_a_second_machine_is_offered_for_it_too() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    let second = lsh.write(
        "mill-2.json",
        &json!({"name": "mill-2", "travel_mm": [300, 200, 150], "materials": ["6061-T6"],
                "tools": [{"diameter_mm": 10, "reach_mm": 30}]}),
    );
    lsh.ok("shop", &["declare-machine-profile", &second]);
    import_at(&lsh, "job-a", 9000, "mill-1");
    import_at(&lsh, "job-b", 9000, "mill-2");
    for machine in ["mill-1", "mill-2"] {
        let mut draft = draft_from_nothing("job-new", &revision, "", "");
        draft["values"]["machine"] = json!(machine);
        let [setups, _] = offers(&lsh.draft(&draft));
        assert_eq!(setups.len(), 1, "{machine}");
    }
}

#[test]
fn a_version_recorded_without_its_index_is_read_and_a_wrong_index_fails_verify() {
    use harness_core::event::{EventKind, FsEventLog};
    use harness_core::ids::{ActorId, Digest, JobId, TenantId};
    use harness_core::job::{JobEvent, VersionIndex};
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    import_at(&lsh, "job-a", 9000, "mill-1");
    let acme = TenantId::parse("acme").unwrap();
    // The hub's own log, wherever it keeps it under the root.
    let log = FsEventLog::new(lsh.root.path());
    let events = log.read(&acme).unwrap();
    let (template, at_ms) = events
        .iter()
        .rev()
        .find_map(|entry| match &entry.body.kind {
            EventKind::Job {
                record: record @ JobEvent::JobImported { index: Some(_), .. },
            } => Some((record.clone(), entry.body.at_ms)),
            _ => None,
        })
        .unwrap();
    // The record an older hub made: the same file, as another version's
    // record without the index.
    let append = |change: &dyn Fn(&mut JobId, &mut Digest, &mut Option<VersionIndex>)| {
        let mut record = template.clone();
        if let JobEvent::JobImported {
            job,
            version,
            index,
            ..
        } = &mut record
        {
            change(job, version, index);
        }
        log.append(
            &acme,
            &ActorId::parse("mario").unwrap(),
            at_ms + 1,
            EventKind::Job { record },
        )
        .unwrap();
    };
    // Two job files stored but not imported, each with a setup of its own.
    let stored = |max_rpm: u32| {
        let mut other = read_fixture("job-face-plate.json");
        other["manifest"]["job_id"] = json!("job-old");
        other["manifest"]["spindle_limits"]["max_rpm"] = json!(max_rpm);
        let path = lsh.write("old.json", &other);
        let args = ["add-artifact", &path, "--media-type", "application/json"];
        let stored = lsh.ok("acme", &args)["artifacts"][0].clone();
        Digest::parse(stored.as_str().unwrap()).unwrap()
    };
    let (old, wrong) = (stored(17000), stored(16000));
    append(&|job, version, index| {
        *job = JobId::parse("job-old").unwrap();
        *version = old.clone();
        *index = None;
    });
    // Its file is opened, so its own setup is offered beside the first.
    let draft = draft_from_nothing("job-new", &revision, "", "");
    assert_eq!(offers(&lsh.draft(&draft))[0].len(), 2);
    lsh.ok("acme", &["verify"]);
    append(&|job, version, _| {
        *job = JobId::parse("job-old").unwrap();
        *version = wrong.clone();
    });
    let (code, refused) = lsh.run("acme", &["verify"]);
    assert_ne!(code, 0);
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("the index of version 2 of job job-old is not that of its stored job file"),
        "{refused:#}"
    );
}

/// Structural sections run one way everywhere: from the tip up to the holder
/// face. The form says so, the recorded file says so, import refuses a list
/// that does not, and lengths that do not reach the holder are a problem on
/// the tool.
#[test]
fn tool_sections_run_from_the_tip_in_the_form_the_file_and_the_import() {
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
    let mut draft = draft_from_nothing("job-two-sections", &revision, &setup_id, &material);
    draft["tools"][0]["rows"] = json!([["16", "8", "600", "0.22"], ["19", "10", "600", "0.22"]]);
    let answer = lsh.draft(&draft);
    let help = section(&answer, "tools")["list"]["items"][0]["rows"]["help"]
        .as_str()
        .unwrap();
    assert!(
        help.starts_with("From the tip up to the holder face"),
        "{help}"
    );
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");

    // Short of the holder: em10-a stands 35.01 mm out of it as measured.
    let mut short = draft.clone();
    short["tools"][0]["rows"] = json!([["16", "8", "600", "0.22"]]);
    has_finding(
        &lsh.draft(&short),
        "tools",
        Some(0),
        None,
        "16 mm long together, and it stands 35.01 mm out of its holder",
    );

    // Recorded, the file says which end the sections start from, and a new
    // version takes them as they are.
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-two-sections"]);
    assert_eq!(from["metadata"]["draft"]["tools"], draft["tools"]);

    // A file that does not say is refused at import, and nothing is stored.
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["job_id"] = json!("job-unsaid");
    let steel = json!({"youngs_modulus_gpa": 600.0, "poissons_ratio": 0.22});
    let mut sections = [steel.clone(), steel];
    for (section, (length, diameter)) in sections.iter_mut().zip([(16.0, 8.0), (19.0, 10.0)]) {
        section["length_mm"] = json!(length);
        section["diameter_mm"] = json!(diameter);
    }
    file["library_tools"][0]["structural_sections"] = json!(sections);
    let path = lsh.write("unsaid.json", &file);
    let (code, refused) = lsh.run("acme", &["job", "import", &path]);
    assert_eq!(code, 1, "{refused:#}");
    let text = refused.to_string();
    assert!(
        text.contains("does not say which end they start from"),
        "{text}"
    );
    assert!(text.contains("structural_sections_from"), "{text}");
    file["library_tools"][0]["structural_sections_from"] = json!("tip");
    let path = lsh.write("said.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    // There is no other end to list them from.
    file["library_tools"][0]["structural_sections_from"] = json!("gauge_line");
    let path = lsh.write("other-end.json", &file);
    assert_eq!(lsh.run("acme", &["job", "import", &path]).0, 1);
}

/// Whether a cutter cuts at its centre belongs in the tool library. The form
/// asks only when the library does not say, and a job may not say otherwise.
#[test]
fn the_form_asks_whether_a_cutter_cuts_at_its_centre_only_when_the_library_does_not_say() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    let mut records = read_fixture("job-shop-records.json");
    records["cutter"]["centre_cutting"] = json!(true);
    records["assembly"]["cutter"] = json!("em10c");
    records["assembly"]["serial"] = json!("em10c-001");
    let cutter = lsh.write("em10c.json", &records["cutter"]);
    let assembly = lsh.write("em10c-a.json", &records["assembly"]);
    lsh.ok("shop", &["tooling", "define-cutter", "em10c", &cutter]);
    lsh.ok("shop", &["tooling", "assemble", "em10c-a", &assembly]);
    let mut file = read_fixture("job-face-plate.json");
    let path = lsh.write("job.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    let (setup_id, material) = offered(&lsh, &revision);

    let keys = |answer: &Value| -> Vec<String> {
        section(answer, "tools")["list"]["items"][0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["key"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut draft = draft_from_nothing("job-centre", &revision, &setup_id, &material);
    assert_eq!(
        keys(&lsh.draft(&draft)),
        ["assembly", "station", "centre_cutting"]
    );
    draft["tools"][0]["values"]["centre_cutting"] = json!("true");
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    // A new version keeps what was said, and the job shows it.
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-centre"]);
    assert_eq!(from["metadata"]["draft"]["tools"], draft["tools"]);
    let shown = lsh.ok("acme", &["job", "show", "job-centre"]);
    assert!(
        shown.to_string().contains("\"centre_cutting\":true"),
        "{shown:#}"
    );

    // The library says so for em10c, so there is nothing to ask.
    draft["tools"][0]["values"] = values(&[("assembly", "em10c-a"), ("station", "1")]);
    draft["operations"][0]["values"]["tool"] = json!("em10c-a");
    let answer = lsh.draft(&draft);
    assert_eq!(keys(&answer), ["assembly", "station"]);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");

    // A job that contradicts the library is refused.
    file["manifest"]["job_id"] = json!("job-contradicts");
    file["manifest"]["operations"][0]["tool_record_id"] = json!("em10c-a");
    file["library_tools"][0]["assembly"] = json!("em10c-a");
    file["library_tools"][0]["centre_cutting"] = json!(false);
    let path = lsh.write("contradicts.json", &file);
    let (code, refused) = lsh.run("acme", &["job", "import", &path]);
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused
            .to_string()
            .contains("leave centre_cutting out of the job"),
        "{refused:#}"
    );
}

/// Tool `<cutter>-a` in the shop, on a cutter of this kind whose record says
/// what `centre` gives about cutting at its centre.
fn tool_of(lsh: &Lsh, cutter: &str, kind: &str, centre: Option<bool>) {
    let mut records = read_fixture("job-shop-records.json");
    records["cutter"]["kind"] = json!(kind);
    if kind == "drill" {
        records["cutter"]["point_angle_deg"] = json!(118);
    }
    if let Some(centre) = centre {
        records["cutter"]["centre_cutting"] = json!(centre);
    }
    records["assembly"]["cutter"] = json!(cutter);
    records["assembly"]["serial"] = json!(format!("{cutter}-001"));
    let spec = lsh.write("cutter.json", &records["cutter"]);
    lsh.ok("shop", &["tooling", "define-cutter", cutter, &spec]);
    let spec = lsh.write("assembly.json", &records["assembly"]);
    let assembly = format!("{cutter}-a");
    lsh.ok("shop", &["tooling", "assemble", &assembly, &spec]);
}

/// The sample job with one more operation before its face: tool `assembly`
/// goes straight down through the 2 mm of stock the face then takes off. The
/// job says `centre` about that tool cutting at its centre.
fn plunging_job(job: &str, assembly: &str, centre: Option<bool>) -> Value {
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["job_id"] = json!(job);
    let mut tool = file["library_tools"][0].clone();
    tool["assembly"] = json!(assembly);
    tool["station"] = json!(2);
    if let Some(centre) = centre {
        tool["centre_cutting"] = json!(centre);
    }
    file["library_tools"].as_array_mut().unwrap().push(tool);
    let mut plunge = file["manifest"]["operations"][0].clone();
    plunge["id"] = json!("plunge");
    plunge["tool_record_id"] = json!(assembly);
    plunge["strategy"] = json!({
        "kind": "drill", "holes_xy_mm": [[20.0, 15.0]], "bottom_z_mm": 10.0,
        "peck_depth_mm": 1.0, "retract": {"mode": "feed", "feed_mm_min": 300.0},
    });
    file["manifest"]["operations"]
        .as_array_mut()
        .unwrap()
        .insert(0, plunge);
    file
}

/// Runs the latest version of a job, and gives the summary and findings.
fn run_text(lsh: &Lsh, job: &str) -> String {
    let (_, run) = lsh.run("acme", &["job", "run", job]);
    assert_eq!(run["ok"], true, "{run:#}");
    format!("{} {}", run["summary"], run["findings"])
}

/// A job that says a ball cutter does not cut at its centre was refused the
/// plunge, and its next version, which said nothing, made it.
#[test]
fn a_new_version_keeps_that_a_cutter_does_not_cut_at_its_centre() {
    let lsh = Lsh::new();
    setup(&lsh);
    tool_of(&lsh, "ball10", "ball", None);
    let path = lsh.write(
        "job.json",
        &plunging_job("job-ball", "ball10-a", Some(false)),
    );
    lsh.ok("acme", &["job", "import", &path]);
    let refused = "is not declared to cut at its centre";
    assert!(run_text(&lsh, "job-ball").contains(refused));

    let from = lsh.ok("acme", &["job", "draft", "--from", "job-ball"]);
    let mut draft = from["metadata"]["draft"].clone();
    assert_eq!(draft["tools"][0]["values"]["centre_cutting"], Value::Null);
    assert_eq!(draft["tools"][1]["values"]["centre_cutting"], "false");
    // Nothing is lost on the way: unchanged, it is the same job file.
    has_finding(&from, "job", None, None, "nothing has changed");
    // The form plans what it composes, so it says so before anything runs.
    draft["values"]["home_z"] = json!("34");
    has_finding(
        &lsh.draft(&draft),
        "operations",
        Some(0),
        Some("tool"),
        refused,
    );

    // Said the other way it is in the file; not said, the file says nothing.
    for (said, kept) in [("true", json!(true)), ("", Value::Null)] {
        draft["tools"][1]["values"]["centre_cutting"] = json!(said);
        let answer = lsh.draft(&draft);
        let file = answer["metadata"]["job_file"].as_str().unwrap();
        let file: Value = serde_json::from_str(file).unwrap();
        assert_eq!(file["library_tools"][1]["centre_cutting"], kept);
        assert_eq!(file["library_tools"][0]["centre_cutting"], Value::Null);
    }
}

/// While nobody says whether a cutter cuts at its centre, the shape of its end
/// decides. The form says which way, and the plan must do the same.
#[test]
fn the_form_shows_whether_a_cutter_is_plunged_while_nobody_says() {
    let lsh = Lsh::new();
    setup(&lsh);
    for (kind, held, words, plunged) in [
        (
            "ball",
            "true",
            "Not said: it may go straight down into metal",
            true,
        ),
        (
            "flat",
            "false",
            "Not said: it is not sent straight down into metal",
            false,
        ),
    ] {
        let cutter = format!("{kind}10");
        tool_of(&lsh, &cutter, kind, None);
        let job = format!("job-{kind}");
        let path = lsh.write(
            "job.json",
            &plunging_job(&job, &format!("{cutter}-a"), None),
        );
        lsh.ok("acme", &["job", "import", &path]);
        let from = lsh.ok("acme", &["job", "draft", "--from", &job]);
        let asked = field(
            &section(&from, "tools")["list"]["items"][1]["fields"],
            "centre_cutting",
        );
        assert_eq!(asked["required"], false);
        assert_eq!(asked["fill"]["value"], held, "{asked:#}");
        assert_eq!(asked["fill"]["title"], words, "{asked:#}");
        assert_eq!(choice_values(asked), ["true", "false"]);
        let ran = run_text(&lsh, &job);
        assert_eq!(
            !ran.contains("is not declared to cut at its centre"),
            plunged,
            "{ran}"
        );
    }
}

/// What a job says about cutting at the centre is not used where the tool
/// library decides: a note, never a problem on a field the form does not show.
#[test]
fn what_the_library_decides_about_cutting_at_the_centre_is_a_note() {
    let lsh = Lsh::new();
    setup(&lsh);
    tool_of(&lsh, "em10y", "flat", Some(true));
    tool_of(&lsh, "em10n", "flat", Some(false));
    // The job says what the record says too, which import accepts.
    let path = lsh.write("job.json", &plunging_job("job-both", "em10y-a", Some(true)));
    lsh.ok("acme", &["job", "import", &path]);
    let mut draft =
        lsh.ok("acme", &["job", "draft", "--from", "job-both"])["metadata"]["draft"].clone();
    draft["values"]["home_z"] = json!("34");
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let says = |answer: &Value, line: &str| {
        let notes = answer["metadata"]["notes"].as_array().unwrap();
        assert!(notes.iter().any(|note| note == line), "{notes:#?}");
    };
    says(
        &answer,
        "Tool 2: T2 em10y-a: what is said here about cutting at its centre is not used. The record of its cutter in the tool library decides, and says that it does.",
    );
    let file = answer["metadata"]["job_file"].as_str().unwrap();
    assert!(!file.contains("centre_cutting"), "{file}");

    // Kept from the tool that was there before, it does not undo a record
    // that says no: the plan still refuses to plunge the tool.
    draft["tools"][1]["values"]["assembly"] = json!("em10n-a");
    let plunge = &mut draft["operations"][0]["values"];
    plunge["tool"] = json!("em10n-a");
    for key in ["spindle_rpm", "feed", "plunge_feed"] {
        plunge[format!("{key}_typed_for")] = json!("em10n-a");
    }
    let answer = lsh.draft(&draft);
    says(
        &answer,
        "Tool 2: T2 em10n-a: what is said here about cutting at its centre is not used. The record of its cutter in the tool library decides, and says that it does not.",
    );
    let found = answer["metadata"]["findings"].as_array().unwrap();
    assert_eq!(found.len(), 1, "{found:#?}");
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("tool"),
        "is not declared to cut at its centre",
    );

    // A drill is asked nothing: it cuts at its centre by what it is.
    tool_of(&lsh, "dr10", "drill", None);
    draft["tools"][1]["values"]["assembly"] = json!("dr10-a");
    says(
        &lsh.draft(&draft),
        "Tool 2: T2 dr10-a: what is said here about cutting at its centre is not used. A drill always does.",
    );
}

/// A form opened from one version, while somebody records the next, says so:
/// recording it would undo their change without a word.
#[test]
fn a_draft_filled_from_a_version_that_is_not_the_latest_says_what_came_since() {
    let lsh = Lsh::new();
    let revision = setup(&lsh);
    let mut file = read_fixture("job-face-plate.json");
    let path = lsh.write("job.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    assert_eq!(file["manifest"]["revision"], json!(revision));
    let job = file["manifest"]["job_id"].as_str().unwrap().to_owned();
    let opened = lsh.ok("acme", &["job", "draft", "--from", &job]);
    let first_note = |answer: &Value| answer["metadata"]["notes"][0].as_str().unwrap().to_owned();
    assert_eq!(
        first_note(&opened),
        format!("Filled from version 1 of job {job}. Change what the next version changes, then record it.")
    );

    let mut record = |rpm: u32, by: &str| {
        file["manifest"]["operations"][0]["cutting"]["spindle_rpm"] = json!(rpm);
        let path = lsh.write("job.json", &file);
        let (code, said) = lsh.run_as("acme", by, &["job", "import", &path]);
        assert_eq!(code, 0, "{said:#}");
    };
    let mut draft = opened["metadata"]["draft"].clone();
    draft["values"]["home_z"] = json!("34");
    record(9000, "ana");
    let answer = lsh.draft(&draft);
    assert_eq!(
        first_note(&answer),
        format!("Filled from version 1 of job {job}. Version 2 was recorded since, by ana; what it changed is not filled in here. Change what the next version changes, then record it.")
    );
    record(8000, "ben");
    assert!(first_note(&lsh.draft(&draft))
        .contains(" Versions 2 to 3 were recorded since, the last by ben; what they changed is not filled in here. "));
    // Going back is allowed, and then this draft's version is the latest.
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    let from = lsh.ok("acme", &["job", "draft", "--from", &job]);
    assert!(!first_note(&from).contains("since"));
}
