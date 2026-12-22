//! Cutting numbers from the tool library and material force data, end to
//! end through `lsh job draft` and `lsh job material-form`
//! (docs/22-job-editor.md, Step C): the hub looks up the tool library's
//! cutting data for an operation's cutter, the stock's material and the
//! machine, fills every blank number with its source named, notes a number
//! typed over, refuses numbers typed for another cutter, and offers the
//! shop's declared force data of the stock's material.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::editor::{
    choice_values, draft_from_nothing, field, findings, has_finding, offered, section, setup,
    values,
};
use common::{fixture, read_fixture, Lsh};
use serde_json::{json, Value};

const NUMBERS: [&str; 5] = [
    "spindle_rpm",
    "feed",
    "plunge_feed",
    "max_stepdown",
    "stepover",
];

impl Lsh {
    fn cutting_data(&self, cutter: &str, spec: &Value) {
        let path = self.write("cutting.json", spec);
        self.ok("shop", &["tooling", "record-cutting-data", cutter, &path]);
    }

    fn material_form(&self, draft: &Value) -> Value {
        let path = self.write("forces-draft.json", draft);
        self.ok("shop", &["job", "material-form", &path])
    }

    fn declare_forces(&self, draft: &Value) -> (i32, Value) {
        let path = self.write("forces-draft.json", draft);
        self.run("shop", &["job", "material-form", &path, "--declare"])
    }

    fn shop_seq(&self) -> u64 {
        self.ok("shop", &["verify"])["seq"].as_u64().unwrap()
    }
}

/// Cutting data for a cutter in 6061-T6, measured on mill-1 unless changed.
fn data(rpm: f64, feed: f64, plunge: f64) -> Value {
    json!({"material": "6061-T6", "machine": "mill-1", "truth": "measured",
           "source": "Trial T-12 on the plate fixture",
           "spindle_rpm": rpm, "feed_mm_min": feed, "plunge_mm_min": plunge,
           "stepdown_mm": 1.0, "stepover_mm": 5.0})
}

/// The sample's own numbers, measured on mill-1.
fn sample_data() -> Value {
    data(10000.0, 1200.0, 300.0)
}

/// The shop, the sample imported, and the draft of a second job typed from
/// nothing with the setup and material data the sample brings.
fn sample(lsh: &Lsh) -> (String, Value) {
    let revision = setup(lsh);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let (setup, material) = offered(lsh, &revision);
    let draft = draft_from_nothing("job-face-plate-02", &revision, &setup, &material);
    (revision, draft)
}

/// The operation's numbers and source left blank, for the hub to fill.
fn blank_numbers(draft: &mut Value) {
    let op = draft["operations"][0]["values"].as_object_mut().unwrap();
    for key in NUMBERS.iter().chain(&["source"]) {
        op.remove(*key);
    }
}

fn op_fields(answer: &Value, item: usize) -> &Value {
    &section(answer, "operations")["list"]["items"][item]["fields"]
}

fn op_field<'a>(answer: &'a Value, item: usize, key: &str) -> &'a Value {
    field(op_fields(answer, item), key)
}

fn texts(answer: &Value) -> Vec<String> {
    findings(answer)
        .into_iter()
        .map(|(_, _, text)| text)
        .collect()
}

/// A second cutter, em6, in an assembly em6-a of the same holder.
fn second_cutter(lsh: &Lsh) {
    let records = read_fixture("job-shop-records.json");
    let mut cutter = records["cutter"].clone();
    cutter["diameter_mm"] = json!(6.0);
    cutter["shank_diameter_mm"] = json!(6.0);
    cutter["cutting_length_mm"] = json!(15.0);
    cutter["overall_length_mm"] = json!(60.0);
    let mut assembly = records["assembly"].clone();
    assembly["cutter"] = json!("em6");
    assembly["serial"] = json!("em6-001");
    assembly["stick_out_mm"] = json!(25.0);
    let cutter = lsh.write("em6.json", &cutter);
    let assembly = lsh.write("em6-a.json", &assembly);
    lsh.ok("shop", &["tooling", "define-cutter", "em6", &cutter]);
    lsh.ok("shop", &["tooling", "assemble", "em6-a", &assembly]);
}

/// The draft with em6-a as a second tool, on station 2, and its operation on it.
fn on_em6(draft: &Value) -> Value {
    let mut draft = draft.clone();
    draft["tools"]
        .as_array_mut()
        .unwrap()
        .push(json!({"values": values(&[("assembly", "em6-a"), ("station", "2")])}));
    draft["operations"][0]["values"]["tool"] = json!("em6-a");
    draft
}

#[test]
fn measured_data_on_this_machine_fills_every_number_and_the_source_and_the_job_file_uses_them() {
    let lsh = Lsh::new();
    let (_revision, typed) = sample(&lsh);
    // With nothing recorded the field offers only None and says why.
    let answer = lsh.draft(&typed);
    let cutting = op_field(&answer, 0, "cutting_data");
    assert_eq!(choice_values(cutting), ["none"]);
    assert_eq!(
        cutting["help"],
        "The tool library has no cutting data for cutter em10 in 6061-T6 on mill-1 or on any machine. Record it with Record cutting data… under this field, or type the numbers."
    );
    assert_eq!(
        cutting["action"],
        json!({"kind": "record_cutting_data", "title": "Record cutting data…",
               "machine": "mill-1", "cutter": "em10", "material": "6061-T6"})
    );
    // The field sits between the strategy and the source.
    let keys: Vec<&str> = op_fields(&answer, 0)
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys[..5], ["id", "tool", "kind", "cutting_data", "source"]);
    // Each source choice carries the hub's words for what it means.
    let source = op_field(&answer, 0, "source");
    let details: Vec<&str> = source["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["detail"].as_str().unwrap())
        .collect();
    assert_eq!(
        details,
        [
            "from the maker's catalogue or table for this cutter",
            "cut and checked on this machine",
            "your own or a worked figure, not a trial on this machine or the maker's table",
        ]
    );

    lsh.cutting_data("em10", &sample_data());
    let mut draft = typed.clone();
    blank_numbers(&mut draft);
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    for (key, value) in [
        ("spindle_rpm", "10000"),
        ("feed", "1200"),
        ("plunge_feed", "300"),
        ("max_stepdown", "1"),
        ("stepover", "5"),
    ] {
        let fill = &op_field(&answer, 0, key)["fill"];
        assert_eq!(fill["value"], value, "{key}");
        assert!(
            fill["from"]
                .as_str()
                .unwrap()
                .starts_with("Tool library: measured, em10 in 6061-T6 on mill-1, Trial T-12 on the plate fixture, recorded "),
            "{key}: {fill}"
        );
        assert!(fill["from"].as_str().unwrap().ends_with(" by mario"));
        assert_eq!(fill.get("typed_over"), None);
    }
    let source = &op_field(&answer, 0, "source")["fill"];
    assert_eq!(source["value"], "measured_trial");
    assert_eq!(source["title"], "Filled: Measured trial");
    assert_eq!(
        source["from"],
        "Tool library: measured on mill-1, so it is a measured trial"
    );
    let cutting = op_field(&answer, 0, "cutting_data");
    let entry = choice_values(cutting)[0].clone();
    assert_eq!(choice_values(cutting), [entry.as_str(), "none"]);
    assert_eq!(cutting["fill"]["value"], entry);
    assert_eq!(
        cutting["fill"]["title"],
        "Filled: Measured: 10000 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm"
    );
    assert_eq!(
        cutting["choices"][0]["title"],
        "Measured: 10000 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm"
    );
    // The app writes the stamp when a number is typed; the hub says what:
    // the operation's tool as the draft holds it then, under each number's
    // own key. It is sent with or without a cutter in place.
    let stamp = json!({"from": "tool", "none": "(none)", "keys": {
        "spindle_rpm": "spindle_rpm_typed_for", "feed": "feed_typed_for",
        "plunge_feed": "plunge_feed_typed_for", "max_stepdown": "max_stepdown_typed_for",
        "stepover": "stepover_typed_for"}});
    assert_eq!(
        section(&answer, "operations")["list"]["items"][0]["stamp"],
        stamp
    );
    let mut no_tool = draft.clone();
    no_tool["operations"][0]["values"]["tool"] = json!("");
    assert_eq!(
        section(&lsh.draft(&no_tool), "operations")["list"]["items"][0]["stamp"],
        stamp
    );

    // The composed job file is the one the same numbers typed in give.
    let mut same = typed.clone();
    same["operations"][0]["values"]["source"] = json!("measured_trial");
    let typed_answer = lsh.draft(&same);
    assert_eq!(typed_answer["metadata"]["ready"], true);
    assert_eq!(
        answer["metadata"]["job_file"],
        typed_answer["metadata"]["job_file"]
    );
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    let run = lsh.ok("acme", &["job", "run", "job-face-plate-02"]);
    assert_eq!(run["metadata"]["state"], "clean", "{run:#}");
}

#[test]
fn entries_come_measured_simulated_declared_this_machine_first_newest_first_and_never_mixed() {
    let lsh = Lsh::new();
    let (_revision, typed) = sample(&lsh);
    let with = |rpm: f64, truth: &str, machine: Option<&str>| {
        let mut spec = data(rpm, 1200.0, 300.0);
        spec["truth"] = json!(truth);
        match machine {
            Some(machine) => spec["machine"] = json!(machine),
            None => {
                spec.as_object_mut().unwrap().remove("machine");
            }
        }
        spec
    };
    lsh.cutting_data("em10", &with(8000.0, "declared", None));
    lsh.cutting_data("em10", &with(8500.0, "simulated", Some("mill-1")));
    // Data for this machine comes before data for any machine, even when
    // the data for any machine is newer.
    lsh.cutting_data("em10", &with(9500.0, "measured", Some("mill-1")));
    lsh.cutting_data("em10", &with(9000.0, "measured", None));
    // The newest has a step-down and no step-over.
    let mut newest = with(10000.0, "measured", Some("mill-1"));
    newest["stepdown_mm"] = json!(1.5);
    newest.as_object_mut().unwrap().remove("stepover_mm");
    lsh.cutting_data("em10", &newest);

    let mut draft = typed.clone();
    blank_numbers(&mut draft);
    let answer = lsh.draft(&draft);
    let cutting = op_field(&answer, 0, "cutting_data");
    let titles: Vec<&str> = cutting["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Measured: 10000 rpm, feed 1200, plunge 300 mm/min, step-down 1.5 mm",
            "Measured: 9500 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm",
            "Measured: 9000 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm",
            "Simulated: 8500 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm",
            "Declared: 8000 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm",
            "None: type the numbers",
        ]
    );
    assert!(cutting["choices"][2]["detail"]
        .as_str()
        .unwrap()
        .starts_with(
            "em10 in 6061-T6 on any machine · Trial T-12 on the plate fixture · recorded "
        ));
    // The first choice fills what it has and nothing from another entry.
    assert_eq!(
        op_field(&answer, 0, "spindle_rpm")["fill"]["value"],
        "10000"
    );
    assert_eq!(op_field(&answer, 0, "max_stepdown")["fill"]["value"], "1.5");
    assert_eq!(op_field(&answer, 0, "stepover").get("fill"), None);
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("stepover"),
        "Enter the step-over.",
    );

    // Each truth gives its source, and says why.
    let entries = choice_values(cutting);
    for (index, (source, from)) in [
        (
            "measured_trial",
            "Tool library: measured on mill-1, so it is a measured trial",
        ),
        (
            "measured_trial",
            "Tool library: measured on mill-1, so it is a measured trial",
        ),
        (
            "inferred",
            "Tool library: measured, but not on mill-1, so it is given as inferred",
        ),
        (
            "inferred",
            "Tool library: simulated, so it is given as inferred",
        ),
        (
            "inferred",
            "Tool library: declared by a person or from a catalogue, so it is given as inferred, not as maker's data",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut chosen = draft.clone();
        chosen["operations"][0]["values"]["cutting_data"] = json!(entries[index]);
        let answer = lsh.draft(&chosen);
        let fill = &op_field(&answer, 0, "source")["fill"];
        assert_eq!(fill["value"], source, "entry {index}");
        assert_eq!(fill["from"], from, "entry {index}");
    }

    // The newest entry of all, measured for any machine, still comes after
    // every entry measured on mill-1: the hub's first choice and its
    // numbers stay those of mill-1's trial.
    lsh.cutting_data("em10", &with(11000.0, "measured", None));
    let answer = lsh.draft(&draft);
    let cutting = op_field(&answer, 0, "cutting_data");
    assert_eq!(
        cutting["choices"][0]["title"],
        "Measured: 10000 rpm, feed 1200, plunge 300 mm/min, step-down 1.5 mm"
    );
    assert_eq!(
        cutting["choices"][2]["title"],
        "Measured: 11000 rpm, feed 1200, plunge 300 mm/min, step-down 1, step-over 5 mm"
    );
    assert_eq!(
        op_field(&answer, 0, "spindle_rpm")["fill"]["value"],
        "10000"
    );
    assert_eq!(
        op_field(&answer, 0, "source")["fill"]["value"],
        "measured_trial"
    );
}

#[test]
fn a_typed_number_stays_and_is_noted_and_a_typed_over_speed_leaves_the_source_to_the_person() {
    let lsh = Lsh::new();
    let (_revision, typed) = sample(&lsh);
    lsh.cutting_data("em10", &sample_data());
    let mut draft = typed.clone();
    blank_numbers(&mut draft);

    // A different number: kept, noted, with the words to use the library's.
    let mut slower = draft.clone();
    slower["operations"][0]["values"]["spindle_rpm"] = json!("9000");
    let answer = lsh.draft(&slower);
    let fill = &op_field(&answer, 0, "spindle_rpm")["fill"];
    assert_eq!(fill["value"], "10000");
    assert_eq!(
        fill["typed_over"],
        "You typed 9000; the tool library gives 10000."
    );
    assert_eq!(fill["use"], "Use 10000");
    assert_eq!(op_field(&answer, 0, "source").get("fill"), None);
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("source"),
        "You typed over the tool library's numbers, so choose where these numbers come from.",
    );
    // With a source chosen it is ready, and the typed number is used.
    slower["operations"][0]["values"]["source"] = json!("inferred");
    let answer = lsh.draft(&slower);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let file: Value =
        serde_json::from_str(answer["metadata"]["job_file"].as_str().unwrap()).unwrap();
    let cutting = &file["manifest"]["operations"][0]["cutting"];
    assert_eq!(cutting["spindle_rpm"], json!(9000.0));
    assert_eq!(cutting["source"], "inferred");

    // The same number spelled another way is not typed over.
    let mut spelled = draft.clone();
    spelled["operations"][0]["values"]["spindle_rpm"] = json!("10000.0");
    let answer = lsh.draft(&spelled);
    assert_eq!(
        op_field(&answer, 0, "spindle_rpm")["fill"].get("typed_over"),
        None
    );
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");

    // A step-over typed over is noted, and the source keeps its fill: the
    // job file gives a source for the speed and feeds only.
    let mut stepped = draft.clone();
    stepped["operations"][0]["values"]["stepover"] = json!("4");
    let answer = lsh.draft(&stepped);
    assert_eq!(
        op_field(&answer, 0, "stepover")["fill"]["typed_over"],
        "You typed 4; the tool library gives 5."
    );
    assert_eq!(
        op_field(&answer, 0, "source")["fill"]["value"],
        "measured_trial"
    );
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");

    // Another stock: the typed number stays; every blank one loses its fill
    // and the help says why.
    let stock = lsh.write(
        "stock-7075.json",
        &json!({"material": "7075-T6", "shape": {"kind": "box", "size_mm": [40, 30, 12]}}),
    );
    lsh.ok("shop", &["job", "declare-stock", "stock-7075", &stock]);
    let mut other = slower.clone();
    other["values"]["stock"] = json!("stock-7075");
    let answer = lsh.draft(&other);
    let rpm = op_field(&answer, 0, "spindle_rpm");
    assert_eq!(rpm.get("fill"), None);
    assert_eq!(
        op_field(&answer, 0, "cutting_data")["help"],
        "The tool library has no cutting data for cutter em10 in 7075-T6 on mill-1 or on any machine. It has data for em10 in 6061-T6 on mill-1. Record it with Record cutting data… under this field, or type the numbers."
    );
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("feed"),
        "Enter the feed.",
    );
    assert!(!texts(&answer).iter().any(|t| t.contains("spindle speed")));
    // The sample's force data is of 6061-T6, not the new stock's material.
    has_finding(
        &answer,
        "stock",
        None,
        Some("material"),
        "Its name, 6061-T6, is not the stock record's material, 7075-T6; the release gate compares them.",
    );

    // Another machine: the same.
    let mill = lsh.write(
        "mill-2.json",
        &json!({"name": "mill-2", "travel_mm": [300, 200, 150], "materials": ["6061-T6"],
                "tools": [{"diameter_mm": 10, "reach_mm": 30}]}),
    );
    lsh.ok("shop", &["declare-machine-profile", &mill]);
    let mut other = slower.clone();
    other["values"]["machine"] = json!("mill-2");
    let answer = lsh.draft(&other);
    assert_eq!(op_field(&answer, 0, "spindle_rpm").get("fill"), None);
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("feed"),
        "Enter the feed.",
    );
}

#[test]
fn numbers_typed_for_another_cutter_are_problems_in_a_new_job_and_in_a_new_version() {
    let lsh = Lsh::new();
    let (_revision, typed) = sample(&lsh);
    second_cutter(&lsh);
    lsh.cutting_data("em10", &sample_data());
    lsh.cutting_data("em6", &data(15000.0, 900.0, 200.0));
    let moved = "This number was typed for cutter em10; the tool is now em6. Type it again or clear it to use the tool library.";
    let stamp_all = |draft: &mut Value, tool: &str| {
        for key in NUMBERS {
            draft["operations"][0]["values"][format!("{key}_typed_for")] = json!(tool);
        }
    };

    // Blank numbers follow the tool.
    let mut blank = on_em6(&typed);
    blank_numbers(&mut blank);
    let answer = lsh.draft(&blank);
    assert_eq!(
        op_field(&answer, 0, "spindle_rpm")["fill"]["value"],
        "15000"
    );
    assert_eq!(op_field(&answer, 0, "feed")["fill"]["value"], "900");

    // A new job whose numbers were typed with em10-a in place.
    let mut stamped = on_em6(&typed);
    stamp_all(&mut stamped, "em10-a");
    let answer = lsh.draft(&stamped);
    for key in NUMBERS {
        has_finding(&answer, "operations", Some(0), Some(key), moved);
        assert_eq!(
            op_field(&answer, 0, key)["fill"].get("typed_over"),
            None,
            "{key}"
        );
    }
    // Typing one number again for em6 vouches for that number only: the
    // other four were still typed for em10.
    let mut one = stamped.clone();
    one["operations"][0]["values"]["spindle_rpm"] = json!("15000");
    one["operations"][0]["values"]["spindle_rpm_typed_for"] = json!("em6-a");
    let answer = lsh.draft(&one);
    for key in ["feed", "plunge_feed", "max_stepdown", "stepover"] {
        has_finding(&answer, "operations", Some(0), Some(key), moved);
    }
    assert!(!answer["metadata"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["field"] == "spindle_rpm"));
    assert_eq!(answer["metadata"]["ready"], false);
    // Clearing one takes the library's number; the others stay problems.
    let mut cleared = stamped.clone();
    cleared["operations"][0]["values"]["plunge_feed"] = json!("");
    cleared["operations"][0]["values"]["plunge_feed_typed_for"] = json!("em6-a");
    let answer = lsh.draft(&cleared);
    has_finding(&answer, "operations", Some(0), Some("spindle_rpm"), moved);
    has_finding(&answer, "operations", Some(0), Some("feed"), moved);
    assert_eq!(op_field(&answer, 0, "plunge_feed")["fill"]["value"], "200");
    // Every number typed for the assembly in place: no such problem, and
    // the notes show.
    stamp_all(&mut stamped, "em6-a");
    let answer = lsh.draft(&stamped);
    assert!(!texts(&answer).iter().any(|t| t.contains("was typed")));
    assert_eq!(
        op_field(&answer, 0, "spindle_rpm")["fill"]["typed_over"],
        "You typed 10000; the tool library gives 15000."
    );
    // Typed before any tool was chosen: a problem once a tool is.
    stamp_all(&mut stamped, "(none)");
    let answer = lsh.draft(&stamped);
    for key in NUMBERS {
        has_finding(
            &answer,
            "operations",
            Some(0),
            Some(key),
            "This number was typed before a tool was chosen; the tool is now em6. Type it again or clear it to use the tool library.",
        );
    }
    // A tool the library does not hold.
    stamp_all(&mut stamped, "no-such-tool");
    let answer = lsh.draft(&stamped);
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("feed"),
        "This number was typed for tool no-such-tool, which the shop's tool library does not hold; the tool is now em6. Type it again or clear it to use the tool library.",
    );
    // No stamp reads as typed for the cutter in place, as before Step C.
    for key in NUMBERS {
        stamped["operations"][0]["values"]
            .as_object_mut()
            .unwrap()
            .remove(&format!("{key}_typed_for"));
    }
    let answer = lsh.draft(&stamped);
    assert!(!texts(&answer).iter().any(|t| t.contains("was typed")));

    // A new version: the stored operation's cutter is em10.
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-face-plate-01"]);
    let version = on_em6(&from["metadata"]["draft"]);
    let answer = lsh.draft(&version);
    for key in NUMBERS {
        has_finding(&answer, "operations", Some(0), Some(key), moved);
    }
    // Typing one again stamps that one; the others still follow em10.
    let mut retyped = version.clone();
    retyped["operations"][0]["values"]["spindle_rpm_typed_for"] = json!("em6-a");
    let answer = lsh.draft(&retyped);
    assert!(!answer["metadata"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["field"] == "spindle_rpm" && f["text"] == moved));
    has_finding(&answer, "operations", Some(0), Some("feed"), moved);
    // Every number typed again: the problems go.
    stamp_all(&mut retyped, "em6-a");
    let answer = lsh.draft(&retyped);
    assert!(!texts(&answer).iter().any(|t| t.contains("was typed")));
    // In the version as stored, every number follows em10 and is not a problem.
    let answer = lsh.draft(&from["metadata"]["draft"]);
    assert!(!texts(&answer).iter().any(|t| t.contains("was typed")));
}

#[test]
fn an_entry_chosen_by_hand_that_no_longer_fits_is_a_problem_and_none_turns_the_lookup_off() {
    let lsh = Lsh::new();
    let (_revision, typed) = sample(&lsh);
    second_cutter(&lsh);
    lsh.cutting_data("em10", &sample_data());
    lsh.cutting_data("em6", &data(15000.0, 900.0, 200.0));
    let mut blank = on_em6(&typed);
    blank_numbers(&mut blank);
    let answer = lsh.draft(&blank);
    let em6_entry = choice_values(op_field(&answer, 0, "cutting_data"))[0].clone();

    // Chosen for em6, then the tool changed back to em10.
    let mut chosen = blank.clone();
    chosen["operations"][0]["values"]["cutting_data"] = json!(em6_entry);
    let answer = lsh.draft(&chosen);
    assert!(
        !answer["metadata"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "cutting_data"),
        "{answer:#}"
    );
    assert_eq!(
        op_field(&answer, 0, "spindle_rpm")["fill"]["value"],
        "15000"
    );
    chosen["operations"][0]["values"]["tool"] = json!("em10-a");
    let answer = lsh.draft(&chosen);
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("cutting_data"),
        "The cutting data chosen is for cutter em6 in 6061-T6 on mill-1, not for this operation's cutter em10 in 6061-T6 on mill-1. Choose again, or leave it blank for the hub's first choice.",
    );
    assert_eq!(op_field(&answer, 0, "spindle_rpm").get("fill"), None);

    // None: no lookup, so every blank number is the person's to type.
    let mut none = typed.clone();
    blank_numbers(&mut none);
    none["operations"][0]["values"]["cutting_data"] = json!("none");
    let answer = lsh.draft(&none);
    assert_eq!(op_field(&answer, 0, "spindle_rpm").get("fill"), None);
    has_finding(
        &answer,
        "operations",
        Some(0),
        Some("spindle_rpm"),
        "Enter the spindle speed.",
    );
}

#[test]
fn an_entry_without_steps_fills_only_what_it_has_and_a_drill_gets_no_step_fields() {
    let lsh = Lsh::new();
    let (_revision, typed) = sample(&lsh);
    let mut speeds_only = sample_data();
    let object = speeds_only.as_object_mut().unwrap();
    object.remove("stepdown_mm");
    object.remove("stepover_mm");
    lsh.cutting_data("em10", &speeds_only);
    let mut draft = typed.clone();
    blank_numbers(&mut draft);
    draft["operations"].as_array_mut().unwrap().push(json!({
        "values": values(&[("id", "op2-drill"), ("tool", "em10-a"), ("kind", "drill"),
            ("top_z", "12"), ("retract_z", "14"), ("clearance_z", "20"), ("bottom_z", "8"),
            ("retract", "feed"), ("retract_feed", "300")]),
        "rows": [["10", "10"]],
    }));
    let answer = lsh.draft(&draft);
    assert_eq!(
        op_field(&answer, 0, "spindle_rpm")["fill"]["value"],
        "10000"
    );
    for (key, text) in [
        ("max_stepdown", "Enter the step-down."),
        ("stepover", "Enter the step-over."),
    ] {
        assert_eq!(op_field(&answer, 0, key).get("fill"), None);
        has_finding(&answer, "operations", Some(0), Some(key), text);
    }
    // The drill: the speed and feeds and the source, and no step fields.
    for key in ["spindle_rpm", "feed", "plunge_feed", "source"] {
        assert!(op_field(&answer, 1, key)["fill"].is_object(), "{key}");
    }
    assert!(op_fields(&answer, 1)
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["key"] != "max_stepdown" && f["key"] != "stepover"));
    assert!(!texts(&answer)
        .iter()
        .any(|t| t.contains("spindle speed") || t.contains("feed.")));
}

/// The sample's material data, typed into the force data form.
fn forces_draft(id: &str) -> Value {
    json!({
        "format": "lightspeed-material-forces-draft-1",
        "values": values(&[
            ("forces", id), ("material", "6061-T6"), ("source", "maker_data"),
            ("reference", "Maker's table for 6061-T6"),
            ("kc1_1_n_mm2", "750"), ("kienzle_mc", "0.23"),
            ("radial_to_tangential_ratio", "0.35"), ("edge_force_n_per_mm", "5"),
        ]),
    })
}

#[test]
fn the_force_data_form_comes_from_the_hub_and_declares_only_what_is_ready() {
    let lsh = Lsh::new();
    common::shop(&lsh);
    let before = lsh.shop_seq();
    let empty = lsh.ok("shop", &["job", "material-form"]);
    let meta = &empty["metadata"];
    assert_eq!(meta["words"]["title"], "Declare material force data");
    assert_eq!(meta["ready"], false);
    let forces = section(&empty, "forces");
    let keys: Vec<&str> = forces["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "forces",
            "material",
            "source",
            "reference",
            "kc1_1_n_mm2",
            "kienzle_mc",
            "radial_to_tangential_ratio",
            "edge_force_n_per_mm"
        ]
    );
    assert_eq!(field(&forces["fields"], "kc1_1_n_mm2")["unit"], "N/mm²");
    assert_eq!(
        field(&forces["fields"], "edge_force_n_per_mm")["required"],
        false
    );
    // With no stock record, the material is the first thing to declare.
    has_finding(
        &empty,
        "forces",
        None,
        Some("material"),
        "No stock record is declared in the shop. Declare a stock record of the material first, with Declare stock… under this field.",
    );
    assert_eq!(
        field(&forces["fields"], "material")["action"],
        json!({"kind": "declare_stock", "title": "Declare stock…"})
    );
    let (code, refused) = lsh.declare_forces(&forces_draft("al6061-maker"));
    assert_eq!(code, 1);
    assert_eq!(
        refused["summary"],
        "The force data is not ready to declare, so nothing was declared."
    );
    assert_eq!(lsh.shop_seq(), before);

    let release = read_fixture("job-release-records.json");
    for (id, spec) in release["stock"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-stock", id, &path]);
    }
    let answer = lsh.material_form(&forces_draft("al6061-maker"));
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    assert_eq!(
        choice_values(field(&section(&answer, "forces")["fields"], "material")),
        ["6061-T6"]
    );
    // One past each limit, and a material no stock record names, is a
    // problem on its field, and nothing is declared.
    for (key, value, text) in [
        (
            "kienzle_mc",
            "1",
            "mc reads 1; it must be from 0 to less than 1.",
        ),
        ("kc1_1_n_mm2", "0", "kc1.1 must be more than 0."),
        ("kc1_1_n_mm2", "10001", "kc1.1 must be at most 10000 N/mm²."),
        (
            "radial_to_tangential_ratio",
            "10.5",
            "The radial ratio must be at most 10.",
        ),
        (
            "edge_force_n_per_mm",
            "-1",
            "The edge force cannot be below 0.",
        ),
        (
            "kienzle_mc",
            "a lot",
            "The mc reads \"a lot\", which is not a number.",
        ),
        (
            "material",
            "7075-T6",
            "\"7075-T6\" is not one of the choices for the material.",
        ),
        (
            "forces",
            "Al 6061",
            "The force data id must be 1 to 64 characters",
        ),
        ("reference", "", "Enter the reference."),
    ] {
        let mut draft = forces_draft("al6061-maker");
        draft["values"][key] = json!(value);
        let answer = lsh.material_form(&draft);
        has_finding(&answer, "forces", None, Some(key), text);
        let (code, _) = lsh.declare_forces(&draft);
        assert_eq!(code, 1, "{key}={value}");
    }
    // A mistyped key is a problem: the edge force would be left out.
    let mut draft = forces_draft("al6061-maker");
    draft["values"]["edge_force"] = json!("20");
    let answer = lsh.material_form(&draft);
    has_finding(
        &answer,
        "forces",
        None,
        None,
        "No field here is named \"edge_force\"",
    );
    assert_eq!(lsh.declare_forces(&draft).0, 1);
    let before = lsh.shop_seq();
    let (code, declared) = lsh.declare_forces(&forces_draft("al6061-maker"));
    assert_eq!(code, 0, "{declared:#}");
    assert_eq!(lsh.shop_seq(), before + 1);
    let records = lsh.ok("shop", &["job", "shop-records"]);
    assert_eq!(
        records["metadata"]["material_forces"][0]["forces"],
        "al6061-maker"
    );
    // The same id again is a problem in the form.
    let answer = lsh.material_form(&forces_draft("al6061-maker"));
    has_finding(
        &answer,
        "forces",
        None,
        Some("forces"),
        "Force data al6061-maker is already declared; changed force data needs a new id.",
    );
    // Declared from a workspace that is not the shop: the form says so.
    let path = lsh.write("forces-draft.json", &forces_draft("al6061-other"));
    let (code, _) = lsh.run("acme", &["job", "material-form", &path, "--declare"]);
    assert_eq!(code, 1);
}

#[test]
fn the_force_data_rules_agree_with_the_engines_compile() {
    let lsh = Lsh::new();
    common::shop(&lsh);
    let release = read_fixture("job-release-records.json");
    for (id, spec) in release["stock"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-stock", id, &path]);
    }
    let file = read_fixture("job-face-plate-typed-tool.json");
    let compiles = |material: &Value| {
        let mut manifest = file["manifest"].clone();
        manifest["material_cutting"] = material.clone();
        let manifest: harness_cam::JobManifest = serde_json::from_value(manifest).unwrap();
        manifest.compile().map(|_| ()).map_err(|e| e.to_string())
    };
    let job_value = |spec: &Value| {
        let mut value = json!({
            "name": spec["material"], "source": spec["source"],
            "kc1_1_n_mm2": spec["kc1_1_n_mm2"], "kienzle_mc": spec["kienzle_mc"],
            "radial_to_tangential_ratio": spec["radial_to_tangential_ratio"],
        });
        if let Some(edge) = spec.get("edge_force_n_per_mm") {
            value["edge_force_n_per_mm"] = edge.clone();
        }
        value
    };
    // At every limit the form takes, compile takes it too.
    for (key, value) in [
        ("kienzle_mc", "0"),
        ("kienzle_mc", "0.999"),
        ("kc1_1_n_mm2", "0.001"),
        ("kc1_1_n_mm2", "10000"),
        ("radial_to_tangential_ratio", "0"),
        ("radial_to_tangential_ratio", "10"),
        ("edge_force_n_per_mm", "0"),
        ("edge_force_n_per_mm", "1000"),
        ("edge_force_n_per_mm", ""),
        ("source", "measured_trial"),
        ("source", "inferred"),
    ] {
        let mut draft = forces_draft("f");
        draft["values"][key] = json!(value);
        let answer = lsh.material_form(&draft);
        assert_eq!(
            answer["metadata"]["ready"], true,
            "{key}={value}: {answer:#}"
        );
        let spec = &answer["metadata"]["declare"]["spec"];
        assert_eq!(compiles(&job_value(spec)), Ok(()), "{key}={value}");
    }
    // Each value compile refuses is a problem in the form too.
    let ready = lsh.material_form(&forces_draft("f"));
    let sample = ready["metadata"]["declare"]["spec"].clone();
    for (key, value) in [
        ("kienzle_mc", json!(1.0)),
        ("kienzle_mc", json!(-0.1)),
        ("kc1_1_n_mm2", json!(0.0)),
        ("radial_to_tangential_ratio", json!(-0.1)),
        ("edge_force_n_per_mm", json!(-0.1)),
    ] {
        let mut spec = sample.clone();
        spec[key] = value.clone();
        assert!(compiles(&job_value(&spec)).is_err(), "{key}={value}");
        let mut draft = forces_draft("f");
        draft["values"][key] = json!(value.to_string());
        let answer = lsh.material_form(&draft);
        assert!(
            answer["metadata"]["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["field"] == key),
            "{key}={value}: {answer:#}"
        );
    }
}

#[test]
fn the_editor_offers_force_data_of_the_stock_material_and_a_job_with_it_passes_the_gate_check() {
    let lsh = Lsh::new();
    let (revision, _typed) = sample(&lsh);
    // Force data that means the same as the sample's imported data.
    let (code, declared) = lsh.declare_forces(&forces_draft("al6061-maker"));
    assert_eq!(code, 0, "{declared:#}");
    let mut other = forces_draft("al6061-trial");
    other["values"]["kc1_1_n_mm2"] = json!("800");
    other["values"]["source"] = json!("measured_trial");
    let (code, _) = lsh.declare_forces(&other);
    assert_eq!(code, 0);
    // Force data of another material, with a stock record of it.
    let stock = lsh.write(
        "stock-7075.json",
        &json!({"material": "7075-T6", "shape": {"kind": "box", "size_mm": [40, 30, 12]}}),
    );
    lsh.ok("shop", &["job", "declare-stock", "stock-7075", &stock]);
    let mut hard = forces_draft("al7075-maker");
    hard["values"]["material"] = json!("7075-T6");
    let (code, _) = lsh.declare_forces(&hard);
    assert_eq!(code, 0);

    // Only the stock's material, the declared before the imported, and the
    // imported one that means the same as a declared one not again.
    let probe = draft_from_nothing("job-face-plate-02", &revision, "", "");
    let answer = lsh.draft(&probe);
    let material = field(&section(&answer, "stock")["fields"], "material");
    assert_eq!(
        choice_values(material),
        ["none", "shop:al6061-maker", "shop:al6061-trial"]
    );
    assert_eq!(
        material["action"],
        json!({"kind": "declare_material_forces", "title": "Declare force data…",
               "material": "6061-T6"})
    );
    let mut wrong = probe.clone();
    wrong["values"]["material"] = json!("shop:al7075-maker");
    has_finding(
        &lsh.draft(&wrong),
        "stock",
        None,
        Some("material"),
        "Its name, 7075-T6, is not the stock record's material, 6061-T6; the release gate compares them.",
    );

    // A new version of the sample chooses the declared data that means the same.
    let from = lsh.ok("acme", &["job", "draft", "--from", "job-face-plate-01"]);
    assert_eq!(
        from["metadata"]["draft"]["values"]["material"],
        "shop:al6061-maker"
    );
    assert!(from["metadata"]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n
            == "The cutting data of the material in version 1 is the same as declared force data al6061-maker, so that one is chosen."));
    assert_eq!(
        from["metadata"]["findings"][0]["text"],
        "This is the same job file as version 1 of job job-face-plate-01: nothing has changed."
    );

    // A job with declared force data is recorded, runs clean, and passes
    // the gate's cutting material check.
    let setup = choice_values(field(&section(&answer, "machine")["fields"], "setup"))[0].clone();
    let draft = draft_from_nothing("job-face-plate-02", &revision, &setup, "shop:al6061-trial");
    let answer = lsh.draft(&draft);
    assert_eq!(answer["metadata"]["ready"], true, "{answer:#}");
    let file: Value =
        serde_json::from_str(answer["metadata"]["job_file"].as_str().unwrap()).unwrap();
    assert_eq!(
        file["manifest"]["material_cutting"],
        json!({"name": "6061-T6", "source": "measured_trial", "kc1_1_n_mm2": 800.0,
               "kienzle_mc": 0.23, "radial_to_tangential_ratio": 0.35,
               "edge_force_n_per_mm": 5.0})
    );
    let (code, recorded) = lsh.record(&draft);
    assert_eq!(code, 0, "{recorded:#}");
    let run = lsh.ok("acme", &["job", "run", "job-face-plate-02"]);
    assert_eq!(run["metadata"]["state"], "clean", "{run:#}");
    let result = run["metadata"]["result"].as_str().unwrap();
    let (_, gate) = lsh.run("acme", &["job", "gate", result]);
    let check = gate["metadata"]["before_gate"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "cutting_material")
        .unwrap()
        .clone();
    assert_eq!(check["state"], "passed", "{gate:#}");
}

#[test]
fn the_cutting_data_forms_material_choices_come_from_the_stock_records_and_the_machines() {
    let lsh = Lsh::new();
    setup(&lsh);
    let overview = lsh.ok("shop", &["tooling", "overview"]);
    assert_eq!(
        overview["metadata"]["forms"]["materials"],
        json!(["6061-T6"])
    );
    assert_eq!(overview["metadata"]["forms"]["other_material"], "Other…");
    let stock = lsh.write(
        "stock-7075.json",
        &json!({"material": "7075-T6", "shape": {"kind": "box", "size_mm": [40, 30, 12]}}),
    );
    lsh.ok("shop", &["job", "declare-stock", "stock-7075", &stock]);
    let mill = lsh.write(
        "mill-2.json",
        &json!({"name": "mill-2", "travel_mm": [300, 200, 150], "materials": ["PEEK", "7075-T6"],
                "tools": [{"diameter_mm": 10, "reach_mm": 30}]}),
    );
    lsh.ok("shop", &["declare-machine-profile", &mill]);
    let overview = lsh.ok("shop", &["tooling", "overview"]);
    assert_eq!(
        overview["metadata"]["forms"]["materials"],
        json!(["6061-T6", "7075-T6", "PEEK"])
    );
}
