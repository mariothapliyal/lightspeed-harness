//! Machine setups end to end through `lsh job setup-form`
//! (docs/22-job-editor.md, Step S): the form from the hub, the sample job's
//! setup declared from typed values, a job made in the editor with it that
//! keys the same qualification as the imported sample, every problem on its
//! field, and the editor offering declared setups.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::editor::{
    choice_values, draft_from_nothing, field, findings, has_finding, section, setup_with_travel,
    values,
};
use common::{fixture, read_fixture, shop, shop_with_travel, Lsh};
use serde_json::{json, Value};

/// The sample job file's machine fields as a person types them.
fn sample_setup() -> Value {
    json!({
        "format": "lightspeed-setup-draft-1",
        "values": values(&[
            ("machine", "mill-1"), ("profile_id", "mill-3x-v1"), ("profile_version", "1.0.0"),
            ("x_min", "-150"), ("x_max", "150"), ("x_margin", "2"), ("x_rate", "6000"), ("x_accel", "500"),
            ("y_min", "-150"), ("y_max", "150"), ("y_margin", "2"), ("y_rate", "6000"), ("y_accel", "500"),
            ("z_min", "-120"), ("z_max", "120"), ("z_margin", "2"), ("z_rate", "4000"), ("z_accel", "400"),
            ("min_rpm", "1000"), ("max_rpm", "18000"), ("max_power_kw", "3.5"), ("max_torque_nm", "4.5"),
            ("gauge_x", "0"), ("gauge_y", "0"), ("gauge_z", "90"),
        ]),
        "nose": [["0", "24"], ["20", "24"]],
    })
}

impl Lsh {
    fn setup_form(&self, draft: &Value) -> Value {
        let path = self.write("setup-draft.json", draft);
        self.ok("shop", &["job", "setup-form", &path])
    }

    fn declare_setup(&self, draft: &Value) -> (i32, Value) {
        let path = self.write("setup-draft.json", draft);
        self.run("shop", &["job", "setup-form", &path, "--declare"])
    }

    fn shop_seq(&self) -> u64 {
        let verified = self.ok("shop", &["verify"]);
        verified["seq"].as_u64().unwrap()
    }
}

/// The sample job's manifest fields the setup gives, from the fixture.
fn sample_machine_fields() -> Value {
    let file = read_fixture("job-face-plate.json");
    let manifest = &file["manifest"];
    let mut dialect = manifest["dialect"].clone();
    dialect
        .as_object_mut()
        .unwrap()
        .remove("work_coordinate_code");
    json!({
        "machine_profile_id": manifest["machine_profile_id"],
        "machine_profile_version": manifest["machine_profile_version"],
        "machine_profile": manifest["machine_profile"],
        "spindle_limits": manifest["spindle_limits"],
        "dialect": dialect,
        "spindle_nose_mm": file["spindle_nose_mm"],
    })
}

/// Every number as a float, so 35 and 35.0 read the same.
fn floats(value: &Value) -> Value {
    match value {
        Value::Number(n) => json!(n.as_f64().unwrap()),
        Value::Array(items) => Value::Array(items.iter().map(floats).collect()),
        Value::Object(object) => {
            Value::Object(object.iter().map(|(k, v)| (k.clone(), floats(v))).collect())
        }
        other => other.clone(),
    }
}

/// The four qualification steps, each with a stored evidence file.
fn qualify(lsh: &Lsh, result: &str) {
    for step in 1..=4 {
        let path = lsh.write(
            &format!("step-{step}.json"),
            &json!({"step": step, "passed": true}),
        );
        let added = lsh.ok(
            "acme",
            &["add-artifact", &path, "--media-type", "application/json"],
        );
        lsh.ok(
            "acme",
            &[
                "job",
                "qualify",
                result,
                "--step",
                &step.to_string(),
                "--evidence",
                added["artifacts"][0].as_str().unwrap(),
            ],
        );
    }
}

fn policy(lsh: &Lsh) {
    let records = read_fixture("job-release-records.json");
    let policy = lsh.write("policy.json", &records["policy"]);
    lsh.ok("acme", &["offer", "policy", &policy]);
}

#[test]
fn the_empty_setup_form_comes_whole_from_the_hub_and_writes_nothing() {
    let lsh = Lsh::new();
    shop_with_travel(&lsh, [400, 300, 300]);
    let before = lsh.shop_seq();
    let empty = lsh.ok("shop", &["job", "setup-form"]);
    let meta = &empty["metadata"];
    let keys: Vec<&str> = meta["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        ["setup", "profile", "axes", "spindle", "nose", "controller"]
    );
    assert_eq!(meta["ready"], false);
    assert_eq!(meta["declare"], Value::Null);
    assert_eq!(meta["words"]["title"], "Declare a machine setup");
    assert_eq!(meta["record_title"], "Declare the setup");
    // Each field's unit, help and fill is the hub's.
    let axes = section(&empty, "axes");
    let x_max = field(&axes["fields"], "x_max");
    assert_eq!(x_max["unit"], "mm");
    assert_eq!(x_max["row"], "X axis");
    assert!(x_max["help"].as_str().unwrap().contains("travel"));
    // The same help is not repeated under the Y and Z rows.
    assert_eq!(field(&axes["fields"], "y_max").get("help"), None);
    assert_eq!(field(&axes["fields"], "z_rate").get("help"), None);
    // The gauge line's X, Y and Z share one help, which says what the gauge
    // line is and which position is asked for, so the app shows it once.
    let spindle = section(&empty, "spindle");
    let gauge: Vec<&Value> = ["gauge_x", "gauge_y", "gauge_z"]
        .iter()
        .map(|key| field(&spindle["fields"], key))
        .collect();
    let help = gauge[0]["help"].as_str().unwrap();
    assert!(
        help.contains("reference point that tool lengths are measured from"),
        "{help}"
    );
    assert!(gauge
        .iter()
        .all(|f| f["help"] == help && f["row"] == gauge[0]["row"]));
    let margin = field(&axes["fields"], "x_margin");
    assert_eq!(margin["fill"]["value"], "0");
    assert_eq!(margin["fill"]["from"], "The template's default");
    let template = field(&section(&empty, "setup")["fields"], "template");
    assert_eq!(choice_values(template), ["vmc-3-axis-iso"]);
    assert_eq!(template["fill"]["value"], "vmc-3-axis-iso");
    // The hub's words for the empty choice while it reads the fill; a text
    // field's fill has none.
    assert_eq!(
        template["fill"]["title"],
        "Filled: 3-axis vertical mill, ISO RS-274 (G-code) controller"
    );
    assert_eq!(margin["fill"].get("title"), None);
    let machine = field(&section(&empty, "setup")["fields"], "machine");
    assert_eq!(choice_values(machine), ["mill-1"]);
    assert_eq!(
        machine["choices"][0]["detail"],
        "Travel 400 by 300 by 300 mm"
    );
    // The template's fixed values are facts, not fields.
    let tool_axis = axes["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["label"] == "Tool axis")
        .unwrap();
    assert_eq!(tool_axis["value"], "+Z, (0, 0, 1)");
    let controller = section(&empty, "controller");
    assert!(controller["fields"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["key"] != "rotary_decimals" && f["key"] != "family"));
    assert_eq!(section(&empty, "nose")["rows"]["key"], "nose");
    has_finding(
        &empty,
        "setup",
        None,
        Some("machine"),
        "Choose the shop machine.",
    );
    has_finding(
        &empty,
        "nose",
        None,
        Some("rows"),
        "The spindle nose outline needs at least 2 points.",
    );
    // With the machine chosen, the id and profile are filled by the hub.
    let mut chosen = sample_setup();
    chosen["values"] = json!({"machine": "mill-1"});
    let answer = lsh.setup_form(&chosen);
    let setup = section(&answer, "setup");
    assert_eq!(
        field(&setup["fields"], "setup_id")["fill"]["value"],
        "mill-1-setup-1"
    );
    let profile = section(&answer, "profile");
    assert_eq!(
        field(&profile["fields"], "profile_id")["fill"]["value"],
        "mill-1-3x"
    );
    assert_eq!(
        field(&profile["fields"], "profile_version")["fill"]["value"],
        "1"
    );
    // A workspace that is not the shop is told so; nothing is written.
    let elsewhere = lsh.ok("acme", &["job", "setup-form"]);
    has_finding(
        &elsewhere,
        "setup",
        None,
        None,
        "A machine setup is declared in the shop tenant, shop, not in acme.",
    );
    assert_eq!(lsh.shop_seq(), before);
}

#[test]
fn the_safe_retract_height_is_filled_from_the_top_of_the_z_travel_and_checked_on_its_field() {
    let lsh = Lsh::new();
    shop_with_travel(&lsh, [400, 300, 300]);
    let before = lsh.shop_seq();
    // Filled from the typed Z travel less its margin, with its source named.
    let answer = lsh.setup_form(&sample_setup());
    let controller = section(&answer, "controller");
    let safe_z = field(&controller["fields"], "safe_retract_z");
    assert_eq!(safe_z["unit"], "mm");
    assert_eq!(safe_z["fill"]["value"], "118");
    assert_eq!(
        safe_z["fill"]["from"],
        "The top of the Z travel inside its margin"
    );
    assert!(safe_z["help"].as_str().unwrap().contains("G53 G00 Z"));
    // The template does not ask how rapids move: they are read the safe way.
    let rapids = controller["facts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["label"] == "Rapid moves")
        .unwrap();
    assert_eq!(
        rapids["value"],
        "Each axis at its own rate: each rapid is checked over the whole box between its ends"
    );
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let spec = &answer["metadata"]["declare"]["spec"];
    assert_eq!(spec["dialect"]["safe_retract_machine_z_mm"], json!(118.0));
    // A typed height outside the travel, or past the linear decimals, is
    // placed on its field and nothing is ready.
    for (typed, needle) in [
        (
            "119",
            "The safe retract height must be inside the Z travel less its margin, -118 to 118 mm.",
        ),
        (
            "117.00001",
            "The safe retract height must have at most 4 decimals, the linear decimals.",
        ),
    ] {
        let mut draft = sample_setup();
        draft["values"]["safe_retract_z"] = json!(typed);
        let answer = lsh.setup_form(&draft);
        has_finding(&answer, "controller", None, Some("safe_retract_z"), needle);
    }
    assert_eq!(lsh.shop_seq(), before);
}

#[test]
fn the_sample_setup_typed_in_declares_the_sample_jobs_machine_fields() {
    let lsh = Lsh::new();
    shop_with_travel(&lsh, [400, 300, 300]);
    let mut draft = sample_setup();
    draft["values"]["setup_id"] = json!("mill-1-setup-1");
    let answer = lsh.setup_form(&draft);
    assert_eq!(answer["metadata"]["findings"], json!([]), "{answer:#}");
    assert_eq!(answer["metadata"]["ready"], true);
    assert_eq!(
        answer["metadata"]["record_title"],
        "Declare setup mill-1-setup-1"
    );
    let declare = &answer["metadata"]["declare"];
    assert_eq!(declare["setup"], "mill-1-setup-1");
    assert_eq!(declare["machine"], "mill-1");
    let spec = &declare["spec"];
    let expected = sample_machine_fields();
    for key in [
        "machine_profile_id",
        "machine_profile_version",
        "machine_profile",
        "spindle_limits",
        "dialect",
        "spindle_nose_mm",
    ] {
        assert_eq!(floats(&spec[key]), floats(&expected[key]), "{key}");
    }
    assert_eq!(spec["template"], "vmc-3-axis-iso");
    assert_eq!(spec["template_version"], 1);

    let (code, declared) = lsh.declare_setup(&draft);
    assert_eq!(code, 0, "{declared:#}");
    assert_eq!(
        declared["summary"],
        "Declared machine setup mill-1-setup-1: mill-3x-v1 version 1.0.0, iso-rs274-g54 post 0.1.0."
    );
    // The same id again is refused word for word, and writes nothing.
    let before = lsh.shop_seq();
    let (code, again) = lsh.declare_setup(&draft);
    assert_eq!(code, 1, "{again:#}");
    assert_eq!(
        again["summary"],
        "The setup is not ready to declare, so nothing was declared."
    );
    assert!(again["findings"][0]
        .as_str()
        .unwrap()
        .contains("Setup mill-1-setup-1 is already declared; a changed setup needs a new id."));
    assert_eq!(lsh.shop_seq(), before);
    // A draft from the declared setup leaves the id and version to their
    // fills, so the copy is a new setup and a new profile version.
    let from = lsh.ok("shop", &["job", "setup-form", "--from", "mill-1-setup-1"]);
    let meta = &from["metadata"];
    assert_eq!(
        meta["notes"],
        json!(["Filled from setup mill-1-setup-1. A changed setup is declared under a new id."])
    );
    assert_eq!(meta["draft"]["from"], "mill-1-setup-1");
    assert_eq!(meta["draft"]["values"]["x_rate"], "6000");
    assert_eq!(meta["draft"]["nose"], json!([["0", "24"], ["20", "24"]]));
    assert!(meta["draft"]["values"]
        .get("setup_id")
        .is_none_or(|v| v == ""));
    assert!(meta["draft"]["values"]
        .get("profile_version")
        .is_none_or(|v| v == ""));
    assert_eq!(meta["ready"], true, "{from:#}");
    assert_ne!(meta["declare"]["spec"]["machine_profile_version"], "1.0.0");
    let (code, _) = lsh.run("shop", &["job", "setup-form", "--from", "no-such-setup"]);
    assert_eq!(code, 1);
    // A new id with the same values is allowed: they mean the same.
    draft["values"]["setup_id"] = json!("mill-1-setup-2");
    let (code, second) = lsh.declare_setup(&draft);
    assert_eq!(code, 0, "{second:#}");
    lsh.ok("shop", &["verify"]);
}

#[test]
fn a_job_made_with_a_declared_setup_keys_the_same_qualification_as_the_imported_sample() {
    let lsh = Lsh::new();
    let revision = setup_with_travel(&lsh, [400, 300, 300]);
    policy(&lsh);

    // The sample imported, run, and its four qualification steps recorded.
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let run = lsh.ok("acme", &["job", "run", "job-face-plate-01"]);
    let sample_result = run["metadata"]["result"].as_str().unwrap().to_owned();
    qualify(&lsh, &sample_result);
    let sample = lsh.ok("acme", &["job", "result", &sample_result]);
    let key = sample["metadata"]["qualification"]["key"].clone();
    assert_eq!(sample["metadata"]["qualification"]["status"], "qualified");

    // The same setup declared from typed values.
    let (code, declared) = lsh.declare_setup(&sample_setup());
    assert_eq!(code, 0, "{declared:#}");

    // The editor offers the declared setup, and not the imported one that
    // means the same, and the job made with it is recorded and runs clean.
    let mut probe = draft_from_nothing("probe", &revision, "", "");
    probe["values"]["setup"] = json!("");
    let answer = lsh.draft(&probe);
    let offered = choice_values(field(&section(&answer, "machine")["fields"], "setup"));
    assert_eq!(offered, ["shop:mill-1-setup-1"], "{answer:#}");
    let materials = choice_values(field(&section(&answer, "stock")["fields"], "material"));
    let draft = draft_from_nothing(
        "job-face-plate-02",
        &revision,
        "shop:mill-1-setup-1",
        &materials[1],
    );
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    let run = lsh.ok("acme", &["job", "run", "job-face-plate-02"]);
    assert_eq!(run["metadata"]["state"], "clean", "{run:#}");
    let result = run["metadata"]["result"].as_str().unwrap();

    // The same key, the same four steps, none recorded again.
    let read = lsh.ok("acme", &["job", "result", result]);
    let qualification = &read["metadata"]["qualification"];
    assert_eq!(qualification["key"], key);
    assert_eq!(qualification["status"], "qualified", "{read:#}");
    let verified = lsh.ok("acme", &["verify"]);
    assert_eq!(
        verified["jobs"]["qualifications"].as_array().unwrap().len(),
        4
    );
}

#[test]
fn a_first_job_is_made_and_run_from_an_empty_workspace_with_no_job_file_imported() {
    let lsh = Lsh::new();
    // Only the machine and its tools: no stock, no fixture, no job.
    shop_with_travel(&lsh, [400, 300, 300]);
    lsh.ok("acme", &["create-part", "plate", "Plate"]);
    let added = lsh.ok(
        "acme",
        &[
            "add-artifact",
            fixture("job-plate-geometry.txt").to_str().unwrap(),
            "--media-type",
            "text/plain",
        ],
    );
    let geometry = added["artifacts"][0].as_str().unwrap();
    let created = lsh.ok(
        "acme",
        &[
            "create-revision",
            "plate",
            "--artifact",
            &format!("geometry={geometry}"),
            "--material",
            "6061-T6",
            "--quantity",
            "1",
        ],
    );
    let revision = created["metadata"]["revision"].as_str().unwrap().to_owned();

    // The editor names each action where it has nothing to offer.
    let draft = draft_from_nothing("job-first", &revision, "", "none");
    let answer = lsh.draft(&draft);
    has_finding(
        &answer,
        "machine",
        None,
        Some("setup"),
        "No machine setup is declared for mill-1, and no job version imported for it declares one. Declare one with Declare setup… under this field.",
    );
    has_finding(
        &answer,
        "stock",
        None,
        Some("stock"),
        "No stock record is declared in the shop. Declare one with Declare stock… under this field.",
    );
    has_finding(
        &answer,
        "fixtures",
        Some(0),
        Some("record"),
        "No fixture record is declared in the shop. Declare one with Declare fixture… under this field.",
    );
    let setup_field = field(&section(&answer, "machine")["fields"], "setup");
    assert_eq!(
        setup_field["action"],
        json!({"kind": "declare_setup", "title": "Declare setup…", "machine": "mill-1"})
    );
    let stock_field = field(&section(&answer, "stock")["fields"], "stock");
    assert_eq!(
        stock_field["action"],
        json!({"kind": "declare_stock", "title": "Declare stock…"})
    );

    // The setup, the stock and the fixtures declared through the same calls
    // the editor's sheets make, then the job recorded and run clean.
    let (code, declared) = lsh.declare_setup(&sample_setup());
    assert_eq!(code, 0, "{declared:#}");
    let release = read_fixture("job-release-records.json");
    for (id, spec) in release["stock"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-stock", id, &path]);
    }
    for (id, spec) in release["fixtures"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-fixture", id, &path]);
    }
    // No cutting data is recorded yet, so no deflection limit is checked.
    let mut draft = draft_from_nothing("job-first", &revision, "shop:mill-1-setup-1", "none");
    draft["operations"][0]["values"]["max_deflection"] = json!("");
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["findings"], json!([]), "{answer:#}");
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    let run = lsh.ok("acme", &["job", "run", "job-first"]);
    assert_eq!(run["metadata"]["state"], "clean", "{run:#}");
    let list = lsh.ok("acme", &["job", "list"]);
    assert_eq!(list["metadata"]["jobs"].as_array().unwrap().len(), 1);
}

#[test]
fn every_problem_is_placed_on_its_field_and_declare_writes_nothing() {
    let lsh = Lsh::new();
    shop_with_travel(&lsh, [400, 300, 300]);
    let before = lsh.shop_seq();
    let cases: &[(&str, &str, &str, &str)] = &[
        (
            "setup",
            "setup_id",
            "Bad Id",
            "The setup id must be 1 to 64 characters",
        ),
        (
            "setup",
            "setup_id",
            &"x".repeat(65),
            "The setup id must be 1 to 64 characters",
        ),
        (
            "setup",
            "machine",
            "mill-9",
            "\"mill-9\" is not one of the choices for the shop machine.",
        ),
        (
            "setup",
            "template",
            "lathe",
            "\"lathe\" is not one of the choices for the template.",
        ),
        (
            "setup",
            "note",
            &"x".repeat(1025),
            "The note must be at most 1024 bytes.",
        ),
        (
            "profile",
            "profile_id",
            ".bad",
            "The profile id must be 1 to 64 characters",
        ),
        (
            "profile",
            "profile_version",
            &"v".repeat(65),
            "The profile version must be 1 to 64 characters",
        ),
        ("axes", "x_min", "", "Enter the X travel from."),
        (
            "axes",
            "x_min",
            "abc",
            "The X travel from reads \"abc\", which is not a number.",
        ),
        (
            "axes",
            "x_min",
            "-10001",
            "X travel from must be from -10000 to 10000 mm.",
        ),
        (
            "axes",
            "x_min",
            "200",
            "X travel from 200 mm must be less than travel to 150 mm.",
        ),
        (
            "axes",
            "x_margin",
            "150",
            "The X margin must be from 0 to less than half the travel, 150 mm.",
        ),
        ("axes", "x_rate", "", "Enter the X fastest rate."),
        (
            "axes",
            "x_rate",
            "0",
            "The fastest rate of X must be a number more than 0.",
        ),
        (
            "axes",
            "x_rate",
            "200001",
            "The fastest rate of X must be at most 200000 mm/min.",
        ),
        (
            "axes",
            "x_accel",
            "0",
            "The acceleration of X must be more than 0, or left blank.",
        ),
        (
            "axes",
            "x_accel",
            "50001",
            "The acceleration of X must be at most 50000 mm/s².",
        ),
        (
            "axes",
            "y_max",
            "260",
            "Y spans 410 mm, longer than mill-1's Y travel of 300 mm.",
        ),
        (
            "spindle",
            "min_rpm",
            "0",
            "The slowest speed must be more than 0.",
        ),
        (
            "spindle",
            "min_rpm",
            "19000",
            "The slowest speed, 19000 rpm, is more than the fastest, 18000 rpm.",
        ),
        (
            "spindle",
            "max_rpm",
            "200001",
            "The fastest speed must be at most 200000 rpm.",
        ),
        (
            "spindle",
            "max_power_kw",
            "1001",
            "The power must be at most 1000 kW.",
        ),
        (
            "spindle",
            "max_torque_nm",
            "10001",
            "The torque must be at most 10000 N·m.",
        ),
        (
            "spindle",
            "gauge_z",
            "nan",
            "The gauge line Z reads \"nan\", which is not a number.",
        ),
        (
            "controller",
            "linear_decimals",
            "2",
            "The linear decimals must be from 3 to 6.",
        ),
        (
            "controller",
            "linear_decimals",
            "7",
            "The linear decimals must be from 3 to 6.",
        ),
        (
            "controller",
            "feed_decimals",
            "5",
            "The feed decimals must be from 1 to 4.",
        ),
        (
            "controller",
            "spindle_decimals",
            "3",
            "The spindle decimals must be from 0 to 2.",
        ),
    ];
    for (section_key, key, value, needle) in cases {
        let mut draft = sample_setup();
        draft["values"]["setup_id"] = json!("mill-1-setup-1");
        draft["values"][*key] = json!(value);
        let answer = lsh.setup_form(&draft);
        let found = findings(&answer);
        // Each mistake is said once, on its field, and not again by a
        // later check of the same values: travel from -10001 mm is not also
        // a span longer than the machine on Travel to.
        assert_eq!(found.len(), 1, "{key}={value:?}: {found:#?}");
        assert!(
            found
                .iter()
                .any(|(section, field, text)| section == section_key
                    && field.as_deref() == Some(*key)
                    && text.contains(needle)),
            "{key}={value:?}: {found:#?}"
        );
        assert_eq!(answer["metadata"]["declare"], Value::Null);
        let (code, refused) = lsh.declare_setup(&draft);
        assert_eq!(code, 1, "{key}: {refused:#}");
        assert!(refused["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|text| text.as_str().unwrap().contains(needle)));
    }
    for (nose, needle) in [
        (
            json!([["0", "24"]]),
            "The spindle nose outline needs at least 2 points.",
        ),
        (
            json!([["5", "24"], ["20", "24"]]),
            "must start at height 0, the gauge line.",
        ),
        (
            json!([["0", "24"], ["20", "x"]]),
            "The radius of point 2 reads \"x\", which is not a number.",
        ),
        (
            json!([["0", "24"], ["0", "24"]]),
            "must be above the gauge line.",
        ),
        (
            json!([["0", "-1"], ["20", "24"]]),
            "The radius of point 1 cannot be below 0.",
        ),
        (
            json!([["0", "24"], ["1001", "24"]]),
            "The height of point 2 must be at most 1000 mm.",
        ),
    ] {
        let mut draft = sample_setup();
        draft["nose"] = nose.clone();
        let answer = lsh.setup_form(&draft);
        let found = findings(&answer);
        assert_eq!(found.len(), 1, "{nose}: {found:#?}");
        assert_eq!(
            (found[0].0.as_str(), found[0].1.as_deref()),
            ("nose", Some("rows"))
        );
        assert!(found[0].2.contains(needle), "{nose}: {found:#?}");
    }
    // A span longer than the machine in `shop()` (300 by 200 by 150 mm).
    let small = Lsh::new();
    shop(&small);
    let answer = small.setup_form(&sample_setup());
    let found = findings(&answer);
    assert_eq!(
        found,
        [
            (
                "axes".to_owned(),
                Some("y_max".to_owned()),
                "Y spans 300 mm, longer than mill-1's Y travel of 200 mm.".to_owned()
            ),
            (
                "axes".to_owned(),
                Some("z_max".to_owned()),
                "Z spans 240 mm, longer than mill-1's Z travel of 150 mm.".to_owned()
            ),
        ]
    );
    assert_eq!(lsh.shop_seq(), before);
}

#[test]
fn the_hubs_copies_of_the_limits_agree_with_the_engines_compile() {
    let lsh = Lsh::new();
    shop_with_travel(&lsh, [400, 300, 300]);
    // The sample manifest with a typed tool, so it compiles on its own, and
    // the setup's fields in place of its own.
    let file = read_fixture("job-face-plate-typed-tool.json");
    let compiles = |spec: &Value| {
        let mut manifest = file["manifest"].clone();
        for key in [
            "machine_profile_id",
            "machine_profile_version",
            "machine_profile",
            "spindle_limits",
        ] {
            manifest[key] = spec[key].clone();
        }
        let mut dialect = spec["dialect"].clone();
        dialect["work_coordinate_code"] = json!("G54");
        manifest["dialect"] = dialect;
        let manifest: harness_cam::JobManifest = serde_json::from_value(manifest).unwrap();
        manifest.compile().map(|_| ()).map_err(|e| e.to_string())
    };
    // At every limit the form takes, compile takes it too.
    for (key, value) in [
        ("linear_decimals", "3"),
        ("linear_decimals", "6"),
        ("feed_decimals", "1"),
        ("feed_decimals", "4"),
        ("spindle_decimals", "0"),
        ("spindle_decimals", "2"),
        ("profile_id", &"P".repeat(64)),
        ("profile_version", "a.b-c_D"),
        ("max_rpm", "10000"),
        ("safe_retract_z", "118"),
        ("safe_retract_z", "-4"),
        ("safe_retract_z", "117.0001"),
    ] {
        let mut draft = sample_setup();
        draft["values"][key] = json!(value);
        let answer = lsh.setup_form(&draft);
        assert_eq!(answer["metadata"]["findings"], json!([]), "{key}={value}");
        let spec = &answer["metadata"]["declare"]["spec"];
        assert_eq!(compiles(spec), Ok(()), "{key}={value}");
        // The dialect and spindle limits read as the engine's own types.
        let mut dialect = spec["dialect"].clone();
        dialect["work_coordinate_code"] = json!("G54");
        serde_json::from_value::<harness_cam::ControllerDialect>(dialect).unwrap();
        serde_json::from_value::<harness_cam::SpindleLimits>(spec["spindle_limits"].clone())
            .unwrap();
    }
    // One past each limit is a problem in the form, and compile refuses the
    // manifest with that value too.
    let ready = lsh.setup_form(&sample_setup());
    let sample = ready["metadata"]["declare"]["spec"].clone();
    for (pointer, value, key) in [
        ("/dialect/linear_decimals", json!(2), "linear_decimals"),
        ("/dialect/linear_decimals", json!(7), "linear_decimals"),
        ("/dialect/feed_decimals", json!(0), "feed_decimals"),
        ("/dialect/feed_decimals", json!(5), "feed_decimals"),
        ("/dialect/spindle_decimals", json!(3), "spindle_decimals"),
        ("/machine_profile_id", json!("P".repeat(65)), "profile_id"),
        ("/machine_profile_id", json!(".p"), "profile_id"),
        ("/machine_profile_version", json!("1 0"), "profile_version"),
        ("/spindle_limits/min_rpm", json!(18001.0), "min_rpm"),
        ("/spindle_limits/max_power_kw", json!(0.0), "max_power_kw"),
        (
            "/dialect/safe_retract_machine_z_mm",
            json!(118.0001),
            "safe_retract_z",
        ),
        (
            "/dialect/safe_retract_machine_z_mm",
            json!(-118.0001),
            "safe_retract_z",
        ),
        (
            "/dialect/safe_retract_machine_z_mm",
            json!(117.00001),
            "safe_retract_z",
        ),
    ] {
        let mut spec = sample.clone();
        *spec.pointer_mut(pointer).unwrap() = value.clone();
        assert!(compiles(&spec).is_err(), "{pointer}={value}");
        let mut draft = sample_setup();
        let typed = match &value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        draft["values"][key] = json!(typed);
        let answer = lsh.setup_form(&draft);
        assert!(
            findings(&answer)
                .iter()
                .any(|(_, field, _)| field.as_deref() == Some(key)),
            "{key}={typed}: {answer:#}"
        );
    }
}

#[test]
fn the_editor_offers_declared_setups_and_the_shop_lists_them_current_or_not() {
    let lsh = Lsh::new();
    let revision = setup_with_travel(&lsh, [400, 300, 300]);
    let (code, declared) = lsh.declare_setup(&sample_setup());
    assert_eq!(code, 0, "{declared:#}");

    // job.shop_records lists it with its facts, current.
    let records = lsh.ok("shop", &["job", "shop-records"]);
    let setups = records["metadata"]["setups"].as_array().unwrap();
    assert_eq!(setups.len(), 1);
    assert_eq!(setups[0]["setup"], "mill-1-setup-1");
    assert_eq!(setups[0]["current"], true);
    assert_eq!(
        setups[0]["title"],
        "mill-1-setup-1: mill-3x-v1 version 1.0.0, iso-rs274-g54 post 0.1.0"
    );
    assert_eq!(
        setups[0]["facts"][1]["value"],
        "1000 to 18000 rpm, 3.5 kW, 4.5 N·m"
    );

    // Offered for its machine only.
    let probe = |machine: &str| {
        let mut probe = draft_from_nothing("probe", &revision, "", "");
        probe["values"]["machine"] = json!(machine);
        let answer = lsh.draft(&probe);
        let setup = field(&section(&answer, "machine")["fields"], "setup").clone();
        (answer, setup)
    };
    let (answer, setup) = probe("mill-1");
    assert_eq!(choice_values(&setup), ["shop:mill-1-setup-1"]);
    assert!(setup["choices"][0]["detail"]
        .as_str()
        .unwrap()
        .starts_with("Declared by mario on "));
    let origin = field(&section(&answer, "work_offset")["fields"], "origin_z");
    assert_eq!(
        origin["help"],
        "In machine positions, the same frame as the setup's travel."
    );
    let fixtures = section(&answer, "fixtures");
    let record = field(&fixtures["list"]["items"][0]["fields"], "record");
    assert_eq!(record["action"]["kind"], "declare_fixture");
    let other = json!({"name": "mill-2", "travel_mm": [400, 300, 300], "materials": ["6061-T6"],
                       "tools": [{"diameter_mm": 10, "reach_mm": 30}]});
    let path = lsh.write("mill-2.json", &other);
    lsh.ok("shop", &["declare-machine-profile", &path]);
    let (_, setup) = probe("mill-2");
    assert_eq!(choice_values(&setup), Vec::<String>::new());
    assert_eq!(setup["action"]["machine"], "mill-2");

    // The imported sample means the same: listed once, and a draft from it
    // chooses the declared setup, with the note.
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (_, setup) = probe("mill-1");
    assert_eq!(choice_values(&setup), ["shop:mill-1-setup-1"]);
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-face-plate-01"]);
    assert_eq!(
        from["metadata"]["draft"]["values"]["setup"],
        "shop:mill-1-setup-1"
    );
    assert!(from["metadata"]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n == "The setup of version 1 is the same as declared setup mill-1-setup-1, so that one is chosen."));
    has_finding(
        &from,
        "job",
        None,
        None,
        "same job file as version 1 of job job-face-plate-01",
    );

    // A declared setup longer than the machine is a problem on the setup
    // field; the imported setup that means the same gets none.
    let small = json!({"name": "mill-1", "travel_mm": [400, 250, 300], "materials": ["6061-T6"],
                       "tools": [{"diameter_mm": 10, "reach_mm": 30}]});
    let path = lsh.write("mill-1-small.json", &small);
    lsh.ok("shop", &["declare-machine-profile", &path]);
    let mut chosen = draft_from_nothing("probe", &revision, "shop:mill-1-setup-1", "");
    chosen["values"]["setup"] = json!("shop:mill-1-setup-1");
    let answer = lsh.draft(&chosen);
    has_finding(
        &answer,
        "machine",
        None,
        Some("setup"),
        "Axis Y of profile mill-3x-v1 spans 300 mm, longer than the machine's Y travel of 250 mm.",
    );
    // The machine declared again: the setup is not current and still offered.
    let records = lsh.ok("shop", &["job", "shop-records"]);
    assert_eq!(records["metadata"]["setups"][0]["current"], false);
    let (_, setup) = probe("mill-1");
    assert_eq!(choice_values(&setup), ["shop:mill-1-setup-1"]);
    assert!(setup["choices"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Declared against an earlier record of mill-1"));
}

#[test]
fn a_declared_profile_an_imported_version_uses_with_other_values_gets_the_note() {
    let lsh = Lsh::new();
    let revision = setup_with_travel(&lsh, [400, 300, 300]);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    // The same profile id and version as the sample, with another torque.
    let mut draft = sample_setup();
    draft["values"]["max_torque_nm"] = json!("5");
    let (code, declared) = lsh.declare_setup(&draft);
    assert_eq!(code, 0, "{declared:#}");
    let mut probe = draft_from_nothing("probe", &revision, "shop:mill-1-setup-1", "");
    probe["values"]["setup"] = json!("shop:mill-1-setup-1");
    let answer = lsh.draft(&probe);
    let setup = field(&section(&answer, "machine")["fields"], "setup");
    // Both offered: they do not mean the same.
    assert_eq!(choice_values(setup).len(), 2);
    assert_eq!(
        setup["help"],
        "Version 1 of job job-face-plate-01 uses profile mill-3x-v1 version 1.0.0 with other values. Their qualification steps are counted apart, but the gate and the qualification words name both the same."
    );
}

/// The setup field's problems, by their text.
fn setup_problems(answer: &Value) -> Vec<String> {
    findings(answer)
        .into_iter()
        .filter(|(section, field, _)| section == "machine" && field.as_deref() == Some("setup"))
        .map(|(_, _, text)| text)
        .collect()
}

#[test]
fn a_declared_setup_named_as_an_imported_version_with_another_nose_or_decimals_gets_the_note() {
    // The qualification key holds the nose outline and every controller
    // setting, so the steps recorded for the imported version do not count
    // for the declared setup, and only the shared name needs saying.
    for (case, change) in [
        (
            "another nose outline",
            ("nose", json!([["0", "40"], ["20", "40"]])),
        ),
        ("other decimals", ("linear_decimals", json!("5"))),
    ] {
        let lsh = Lsh::new();
        let revision = setup_with_travel(&lsh, [400, 300, 300]);
        lsh.ok(
            "acme",
            &[
                "job",
                "import",
                fixture("job-face-plate.json").to_str().unwrap(),
            ],
        );
        let mut draft = sample_setup();
        match change {
            ("nose", rows) => draft["nose"] = rows,
            (key, value) => draft["values"][key] = value,
        }
        let (code, declared) = lsh.declare_setup(&draft);
        assert_eq!(code, 0, "{case}: {declared:#}");
        let probe = draft_from_nothing("probe", &revision, "shop:mill-1-setup-1", "");
        let answer = lsh.draft(&probe);
        assert!(setup_problems(&answer).is_empty(), "{case}: {answer:#}");
        assert_eq!(
            field(&section(&answer, "machine")["fields"], "setup")["help"],
            "Version 1 of job job-face-plate-01 uses profile mill-3x-v1 version 1.0.0 with other values. Their qualification steps are counted apart, but the gate and the qualification words name both the same.",
            "{case}"
        );
    }
}

#[test]
fn a_declared_setup_that_differs_from_an_imported_one_only_in_how_it_is_written_gets_no_note() {
    let lsh = Lsh::new();
    let revision = setup_with_travel(&lsh, [400, 300, 300]);
    // The sample with no pole_cone_deg key and no accelerations, as an older
    // job file may be written.
    let mut file = read_fixture("job-face-plate.json");
    let profile = file["manifest"]["machine_profile"].as_object_mut().unwrap();
    profile.remove("pole_cone_deg");
    for axis in profile["linear"].as_array_mut().unwrap() {
        axis.as_object_mut().unwrap().remove("max_accel");
    }
    file["manifest"]["revision"] = json!(revision);
    let path = lsh.write("written-otherwise.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    // Declared with the accelerations left blank, so written as null.
    let mut draft = sample_setup();
    for key in ["x_accel", "y_accel", "z_accel"] {
        draft["values"][key] = json!("");
    }
    let (code, declared) = lsh.declare_setup(&draft);
    assert_eq!(code, 0, "{declared:#}");
    let mut probe = draft_from_nothing("probe", &revision, "shop:mill-1-setup-1", "none");
    // No force data, so no deflection limit.
    probe["operations"][0]["values"]["max_deflection"] = json!("");
    let answer = lsh.draft(&probe);
    // Both are offered, since their JSON differs, but they give one key and
    // the same nose and controller: nothing is said, and the job is ready.
    assert_eq!(
        choice_values(field(&section(&answer, "machine")["fields"], "setup")).len(),
        2
    );
    let setup = field(&section(&answer, "machine")["fields"], "setup");
    assert_eq!(setup.get("help"), None, "{setup:#}");
    assert!(setup_problems(&answer).is_empty(), "{answer:#}");
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
}

#[test]
fn a_draft_naming_an_imported_setup_or_force_data_stays_ready_when_its_twin_is_declared() {
    let lsh = Lsh::new();
    let revision = setup_with_travel(&lsh, [400, 300, 300]);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (setup, material) = common::editor::offered(&lsh, &revision);
    let draft = draft_from_nothing("job-face-plate-02", &revision, &setup, &material);
    assert_eq!(lsh.draft(&draft)["metadata"]["ready"], true);
    // The same setup and force data declared in the shop, as from the
    // editor's own Declare setup… and Declare force data… buttons.
    let (code, declared) = lsh.declare_setup(&sample_setup());
    assert_eq!(code, 0, "{declared:#}");
    let forces = lsh.write(
        "forces-draft.json",
        &json!({"format": "lightspeed-material-forces-draft-1", "values": values(&[
            ("forces", "al6061-maker"), ("material", "6061-T6"), ("source", "maker_data"),
            ("reference", "Maker's table for 6061-T6"), ("kc1_1_n_mm2", "750"),
            ("kienzle_mc", "0.23"), ("radial_to_tangential_ratio", "0.35"),
            ("edge_force_n_per_mm", "5")])}),
    );
    let (code, declared) = lsh.run("shop", &["job", "material-form", &forces, "--declare"]);
    assert_eq!(code, 0, "{declared:#}");
    // The draft that was ready stays ready, each choice still offered with
    // the declared twin it means the same as.
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let setups = field(&section(&answer, "machine")["fields"], "setup");
    assert_eq!(
        choice_values(setups),
        ["shop:mill-1-setup-1", setup.as_str()]
    );
    assert_eq!(
        setups["choices"][1]["detail"],
        "As in version 1 of job job-face-plate-01, the same as declared setup mill-1-setup-1"
    );
    let materials = field(&section(&answer, "stock")["fields"], "material");
    assert_eq!(
        choice_values(materials),
        ["none", "shop:al6061-maker", material.as_str()]
    );
    assert_eq!(
        materials["choices"][2]["detail"],
        "As in version 1 of job job-face-plate-01, the same as declared force data al6061-maker"
    );
    // A draft that names neither is offered the declared ones only.
    let mut fresh = draft.clone();
    fresh["values"]["setup"] = json!("");
    fresh["values"]["material"] = json!("");
    let answer = lsh.draft(&fresh);
    assert_eq!(
        choice_values(field(&section(&answer, "machine")["fields"], "setup")),
        ["shop:mill-1-setup-1"]
    );
    assert_eq!(
        choice_values(field(&section(&answer, "stock")["fields"], "material")),
        ["none", "shop:al6061-maker"]
    );
}

#[test]
fn a_stored_version_without_pole_cone_deg_keeps_its_own_setup_in_a_new_version() {
    let lsh = Lsh::new();
    let revision = setup_with_travel(&lsh, [400, 300, 300]);
    // The sample with no pole_cone_deg key, as older job files are written.
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["machine_profile"]
        .as_object_mut()
        .unwrap()
        .remove("pole_cone_deg");
    file["manifest"]["revision"] = json!(revision);
    let path = lsh.write("no-pole.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    let (code, declared) = lsh.declare_setup(&sample_setup());
    assert_eq!(code, 0, "{declared:#}");
    // Both are offered: the declared one says null, the stored one nothing.
    let mut probe = draft_from_nothing("probe", &revision, "", "");
    probe["values"]["setup"] = json!("");
    let answer = lsh.draft(&probe);
    let offered = choice_values(field(&section(&answer, "machine")["fields"], "setup"));
    assert_eq!(offered.len(), 2, "{offered:?}");
    assert_eq!(offered[0], "shop:mill-1-setup-1");
    // A new version keeps the stored setup, so nothing has changed.
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-face-plate-01"]);
    assert_eq!(from["metadata"]["draft"]["values"]["setup"], offered[1]);
    has_finding(
        &from,
        "job",
        None,
        None,
        "same job file as version 1 of job job-face-plate-01",
    );
}

#[test]
fn a_mistyped_key_of_a_setup_is_a_problem() {
    let lsh = Lsh::new();
    shop(&lsh);
    let mut draft = sample_setup();
    draft["values"]["setup_id"] = json!("mill-1-setup-1");
    // Dropped without a word, this declared a setup whose tool length
    // compensation was whatever the form fills in.
    draft["values"]["tool_length_comp"] = json!("false");
    let answer = lsh.setup_form(&draft);
    has_finding(
        &answer,
        "setup",
        None,
        None,
        "No field here is named \"tool_length_comp\", so its value \"false\" would be left out.",
    );
    assert_eq!(lsh.declare_setup(&draft).0, 1);
}
