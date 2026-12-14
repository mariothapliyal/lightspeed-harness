//! The job editor helpers the editor and setup proofs share: the shop and
//! workspace the job fixtures need, the sample job typed from nothing, and
//! readers of the editor's answer.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use serde_json::{json, Map, Value};

use super::{fixture, read_fixture, shop_with_travel, Lsh};

impl Lsh {
    /// The editor's answer for a draft.
    pub fn draft(&self, draft: &Value) -> Value {
        let path = self.write("draft.json", draft);
        self.ok("acme", &["job", "draft", &path])
    }

    pub fn record(&self, draft: &Value) -> (i32, Value) {
        let path = self.write("draft.json", draft);
        self.run("acme", &["job", "draft", &path, "--record"])
    }
}

/// The shop the job fixtures need: mill-1, the tool library, the stock and
/// fixture records, a round bar, and part "plate" with the fixtures' revision.
pub fn setup(lsh: &Lsh) -> String {
    setup_with_travel(lsh, [300, 200, 150])
}

/// The same, with mill-1's travel in millimetres.
pub fn setup_with_travel(lsh: &Lsh, travel: [u32; 3]) -> String {
    shop_with_travel(lsh, travel);
    let release = read_fixture("job-release-records.json");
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

pub fn values(pairs: &[(&str, &str)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), json!(v)))
            .collect::<Map<_, _>>(),
    )
}

/// The sample face job, typed into the editor from nothing: every value as
/// a person types it, every choice from the hub's offer.
pub fn draft_from_nothing(job: &str, revision: &str, setup: &str, material: &str) -> Value {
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

pub fn section<'a>(answer: &'a Value, key: &str) -> &'a Value {
    answer["metadata"]["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == key)
        .unwrap_or_else(|| panic!("no section {key}"))
}

pub fn field<'a>(fields: &'a Value, key: &str) -> &'a Value {
    fields
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == key)
        .unwrap_or_else(|| panic!("no field {key}"))
}

pub fn choice_values(field: &Value) -> Vec<String> {
    field["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].as_str().unwrap().to_owned())
        .collect()
}

/// Each finding of an answer as its section, field and text.
pub fn findings(answer: &Value) -> Vec<(String, Option<String>, String)> {
    answer["metadata"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["section"].as_str().unwrap().to_owned(),
                f["field"].as_str().map(str::to_owned),
                f["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// Requires a finding placed on `section`, `item` and `field` whose text holds `needle`.
pub fn has_finding(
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
pub fn offered(lsh: &Lsh, revision: &str) -> (String, String) {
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
