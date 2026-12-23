//! What must not pass the release gate, driven through `lsh` on the real
//! engine: each test starts from a job with every record in place and
//! changes one thing (docs/21-jobs-and-setup-sheets.md, the release gate).

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{
    approvers, fixture, gate, import_and_run_file, needed, old_steps, plate_revision, qualify_all,
    read_fixture, refused_for, release, release_job, release_workspace, shop_for_release, Lsh,
};
use serde_json::{json, Value};

/// The release fixture's job, run, qualified, approved and shown to pass.
fn passing(lsh: &Lsh) -> (String, String) {
    let revision = release_workspace(lsh);
    let result = import_and_run_file(lsh, &release_job("plate-op1", &revision));
    lsh.ok("acme", &["job", "approve", &result]);
    qualify_all(lsh, &result);
    assert_eq!(gate(lsh, &result)["passed"], true);
    (revision, result)
}

#[test]
fn steps_recorded_with_other_controller_settings_do_not_qualify_a_job() {
    let lsh = Lsh::new();
    let (revision, _) = passing(&lsh);
    // Each job file names the same profile, dialect and post as the qualified one.
    for (id, field, value, words) in [
        (
            "no-comp",
            "use_tool_length_comp",
            json!(false),
            "tool length compensation (used there, not used here)",
        ),
        (
            "rapids",
            "rapid_motion",
            json!("interpolated"),
            "rapid motion (not given there, interpolated here)",
        ),
        (
            "retract",
            "safe_retract_machine_z_mm",
            json!(60.0),
            "safe retract height (118.0 there, 60.0 here)",
        ),
        (
            "decimals",
            "linear_decimals",
            json!(3),
            "linear decimals (4 there, 3 here)",
        ),
    ] {
        let mut file = release_job(id, &revision);
        file["manifest"]["dialect"][field] = value;
        let result = import_and_run_file(&lsh, &file);
        lsh.ok("acme", &["job", "approve", &result]);
        refused_for(
            &lsh,
            &result,
            &format!("0 of 4 qualification steps are recorded for shop machine mill-1 with profile mill-3x-v1 version 1.0.0 and post iso-rs274-g54 0.2.0; step 1 is next. Steps recorded for the same profile and post do not count, because what the machine was qualified with differs: {words}."),
        );
    }
    let mut file = release_job("nose", &revision);
    file["spindle_nose_mm"][1]["radius_mm"] = json!(30.0);
    let result = import_and_run_file(&lsh, &file);
    lsh.ok("acme", &["job", "approve", &result]);
    refused_for(&lsh, &result, "differs: spindle nose outline.");
    // Another work coordinate is the job's own choice, not a setting.
    let mut file = release_job("g57", &revision);
    file["manifest"]["dialect"]["work_coordinate_code"] = json!("G57");
    let result = import_and_run_file(&lsh, &file);
    lsh.ok("acme", &["job", "approve", &result]);
    release(&lsh, &result);
}

#[test]
fn a_rapid_that_may_hit_a_clamp_is_not_released_by_naming_another_rapid_motion() {
    let lsh = Lsh::new();
    let (revision, _) = passing(&lsh);
    // The rear jaw stands in the box of the first rapid, off its straight line.
    let clamp = |id: &str, motion: Option<&str>| {
        let mut file = release_job(id, &revision);
        file["manifest"]["home_position_part_mm"] = json!([60.0, 60.0, 35.0]);
        file["manifest"]["fixtures"][1]["min_mm"] = json!([-30.0, 45.0, -5.0]);
        file["manifest"]["fixtures"][1]["max_mm"] = json!([0.0, 70.0, 40.0]);
        if let Some(motion) = motion {
            file["manifest"]["dialect"]["rapid_motion"] = json!(motion);
        }
        let result = import_and_run_file(&lsh, &file);
        lsh.ok("acme", &["job", "approve", &result]);
        needed(&gate(&lsh, &result))
    };
    let blocked = clamp("clamp", None);
    assert!(
        blocked[0].starts_with("Condition 4"),
        "a possible collision: {blocked:#?}"
    );
    let named = clamp("clamp-straight", Some("interpolated"));
    assert_eq!(named.len(), 1, "{named:#?}");
    assert!(named[0].starts_with("Condition 6"), "{named:#?}");
}

/// A STEP file of a 42 by 30 by 10 mm plate, which the job does not make.
fn other_plate(lsh: &Lsh) -> std::path::PathBuf {
    let text = std::fs::read_to_string(fixture("job-plate.step")).unwrap();
    let path = lsh.root.path().join("other-plate.step");
    std::fs::write(&path, text.replace("20.", "21.")).unwrap();
    path
}

/// An STL file of a box centred on the origin, as a second method measures it.
fn box_stl(lsh: &Lsh, name: &str, size: [f64; 3]) -> std::path::PathBuf {
    let corner = |bits: usize| -> String {
        let at: Vec<String> = (0..3)
            .map(|axis| {
                let half = 0.5 * size[axis];
                let side = if bits >> axis & 1 == 1 { half } else { -half };
                side.to_string()
            })
            .collect();
        at.join(" ")
    };
    // Each face as its corners in order, seen from outside.
    let faces = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let mut text = String::from("solid box\n");
    for [a, b, c, d] in faces {
        for triangle in [[a, b, c], [a, c, d]] {
            text.push_str("facet normal 0 0 0\nouter loop\n");
            for corner_of in triangle {
                text.push_str(&format!("vertex {}\n", corner(corner_of)));
            }
            text.push_str("endloop\nendfacet\n");
        }
    }
    text.push_str("endsolid box\n");
    let path = lsh.root.path().join(name);
    std::fs::write(&path, text).unwrap();
    path
}

/// The state and text of one check before the gate.
fn before_gate(gate: &Value, check: &str) -> (String, String) {
    let found = gate["before_gate"]
        .as_array()
        .unwrap()
        .iter()
        .find(|found| found["check"] == check)
        .unwrap_or_else(|| panic!("no check {check}"));
    let text = |key: &str| found[key].as_str().unwrap().to_owned();
    (text("state"), text("text"))
}

#[test]
fn a_failed_cross_check_stands_until_a_cross_check_passes() {
    let lsh = Lsh::new();
    shop_for_release(&lsh);
    let revision = plate_revision(
        &lsh,
        "6061-T6",
        &fixture("job-plate.step"),
        &[
            ("scan", &box_stl(&lsh, "scan.stl", [42.0, 30.0, 10.0])),
            ("mesh", &box_stl(&lsh, "mesh.stl", [40.0, 30.0, 10.0])),
        ],
    );
    approvers(&lsh, &["mario"]);
    let result = import_and_run_file(&lsh, &release_job("plate-op1", &revision));
    old_steps(&lsh, &result);
    let inspect = |more: &[&str]| {
        let mut args = vec!["inspect-geometry", &revision];
        args.extend(more);
        lsh.run("acme", &args).1["metadata"]["passed"] == true
    };
    assert!(!inspect(&["--cross-check", "scan"]));
    // Measuring by one method again does not undo the disagreement, and
    // neither does inspecting the other file.
    assert!(inspect(&[]));
    assert!(inspect(&["--role", "mesh"]));
    let read = gate(&lsh, &result);
    let lines = needed(&read);
    assert!(
        lines[0].contains("The latest cross-check of revision")
            && lines[0].contains("it stands until a cross-check passes"),
        "{lines:#?}"
    );
    assert_eq!(before_gate(&read, "part_size").0, "not_checked");
    // The requirements check rests on the same inspection.
    let (code, refused) = lsh.run("acme", &["check-requirements", &revision]);
    assert_eq!(code, 1, "{refused:#}");

    assert!(inspect(&["--cross-check", "mesh"]));
    lsh.ok("acme", &["job", "approve", &result]);
    let read = gate(&lsh, &result);
    assert_eq!(read["passed"], true, "{:#?}", needed(&read));
    let used = &read["conditions"][1]["inputs"];
    assert_eq!(used["role"], "geometry");
    assert_eq!(used["file_name"], "job-plate.step");
    assert_eq!(used["cross_check"], true);
}

#[test]
fn an_inspection_of_another_file_of_the_revision_does_not_count() {
    let lsh = Lsh::new();
    shop_for_release(&lsh);
    let revision = plate_revision(
        &lsh,
        "6061-T6",
        &other_plate(&lsh),
        &[("fixture-model", &fixture("job-plate.step"))],
    );
    approvers(&lsh, &["mario"]);
    let result = import_and_run_file(&lsh, &release_job("plate-op1", &revision));
    old_steps(&lsh, &result);
    let model = ["inspect-geometry", &revision, "--role", "fixture-model"];
    lsh.ok("acme", &model);
    let lines = needed(&gate(&lsh, &result));
    assert!(
        lines[0].contains("are of its other files, not the one in the role geometry"),
        "{lines:#?}"
    );
    // The part's own file, then the other again: the part's size decides.
    lsh.ok("acme", &["inspect-geometry", &revision]);
    lsh.ok("acme", &model);
    lsh.ok("acme", &["job", "approve", &result]);
    refused_for(
        &lsh,
        &result,
        "Part size: The inspected part, 42 by 30 by 10 mm, does not fit",
    );
}

#[test]
fn a_part_whose_own_requirement_is_not_met_is_not_released() {
    let lsh = Lsh::new();
    let (revision, result) = passing(&lsh);
    let order = lsh.root.path().join("order.txt");
    let said = "Material: Ti-6Al-4V grade 5";
    std::fs::write(&order, said).unwrap();
    let args = [
        "add-artifact",
        order.to_str().unwrap(),
        "--media-type",
        "text/plain",
    ];
    let order = lsh.ok("acme", &args)["artifacts"][0].clone();
    let end = said.len().to_string();
    let added = lsh.ok(
        "acme",
        &[
            "add-file-requirement",
            "plate",
            order.as_str().unwrap(),
            "--start",
            "0",
            "--end",
            &end,
            "--excerpt",
            said,
            "--requirement",
            r#"{"kind": "material", "spec": "Ti-6Al-4V grade 5"}"#,
        ],
    );
    let requirement = added["metadata"]["requirement"].as_str().unwrap();
    lsh.ok("acme", &["confirm-requirement", requirement]);
    assert!(needed(&gate(&lsh, &result))
        .iter()
        .any(|line| line.contains("none was checked against this revision")));
    // The check records that it is not met, and the gate reads that.
    let (code, _) = lsh.run("acme", &["check-requirements", &revision]);
    assert_eq!(code, 3);
    let lines = needed(&gate(&lsh, &result));
    assert!(
        lines[0].contains("The part does not meet 1 of its requirements. material Ti-6Al-4V grade 5: the revision's material is 6061-T6, not Ti-6Al-4V grade 5"),
        "{lines:#?}"
    );
    let out = lsh.root.path().join("wrong.nc");
    let args = ["job", "export", &result, "--out", out.to_str().unwrap()];
    assert_eq!(lsh.run("acme", &args).0, 1);
    assert!(!out.exists());
}

#[test]
fn a_part_in_another_material_than_the_stock_is_not_released() {
    let lsh = Lsh::new();
    shop_for_release(&lsh);
    let revision = plate_revision(&lsh, "316L", &fixture("job-plate.step"), &[]);
    approvers(&lsh, &["mario"]);
    lsh.ok("acme", &["inspect-geometry", &revision]);
    let result = import_and_run_file(&lsh, &release_job("plate-op1", &revision));
    old_steps(&lsh, &result);
    lsh.ok("acme", &["job", "approve", &result]);
    refused_for(
        &lsh,
        &result,
        "Part material: The part's revision is to be made of 316L, and stock record stock-al6061-40x30x12 is 6061-T6.",
    );
}

/// The value of a labelled row of a sheet's header.
fn header<'a>(sheet: &'a Value, label: &str) -> &'a str {
    sheet["header"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("no header row {label}"))["value"]
        .as_str()
        .unwrap()
}

/// The checks at the machine that hold `needle`.
fn at_the_machine(sheet: &Value, needle: &str) -> usize {
    sheet["at_the_machine"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|line| line.as_str().unwrap().contains(needle))
        .count()
}

#[test]
fn the_released_sheet_says_how_the_program_takes_tool_length_and_where_it_moves_first() {
    let lsh = Lsh::new();
    let (revision, result) = passing(&lsh);
    let (program, sheet) = release(&lsh, &result);
    // With compensation: each tool's own H, as the program calls it.
    let offsets: Vec<&str> = program
        .lines()
        .filter(|line| line.starts_with("G43"))
        .collect();
    assert!(!offsets.is_empty());
    assert!(
        offsets.iter().all(|line| line.starts_with("G43 H1 ")),
        "{offsets:?}"
    );
    assert_eq!(sheet["tools"][0]["length_comp"]["text"], "G43 H1");
    assert!(header(&sheet, "Tool length").starts_with("Compensated: G43"));
    assert_eq!(
        at_the_machine(
            &sheet,
            "Each tool's length offset is in the controller: H1 is 75.01 mm, for em10-a."
        ),
        1
    );
    // The first move, where the program goes after a tool change, and how
    // its rapids were checked.
    let first = program
        .lines()
        .find(|line| line.starts_with("G53"))
        .unwrap();
    assert_eq!(first, "G53 G49 G00 Z118.0000");
    assert!(header(&sheet, "Safe retract height").contains("G53 G49 G00 Z118,"));
    assert!(header(&sheet, "Home position").starts_with("X 0 Y 0 Z 35 mm in part coordinates"));
    assert!(header(&sheet, "Rapid moves").contains("each axis at its own rate"));

    // Without it: no G43 in the program, and the sheet says what to do instead.
    let mut file = release_job("no-comp", &revision);
    file["manifest"]["dialect"]["use_tool_length_comp"] = json!(false);
    file["manifest"]["dialect"]["rapid_motion"] = json!("interpolated");
    let result = import_and_run_file(&lsh, &file);
    lsh.ok("acme", &["job", "approve", &result]);
    qualify_all(&lsh, &result);
    let (program, sheet) = release(&lsh, &result);
    assert!(!program.contains("G43"), "{program}");
    assert_eq!(
        sheet["tools"][0]["length_comp"]["text"],
        "No tool length compensation: set the work offset Z with this tool's tip"
    );
    assert!(header(&sheet, "Tool length").starts_with(
        "NONE. No tool length compensation: set the work offset Z with this tool's tip (em10-a, station 1)."
    ));
    assert_eq!(
        at_the_machine(&sheet, "NO TOOL LENGTH COMPENSATION: G54 Z was set"),
        1
    );
    assert!(sheet["work_zero"]["register"]["text"]
        .as_str()
        .unwrap()
        .starts_with("G54 X 0 Y 0 Z -14.99 mm, with em10-a in the spindle"));
    assert!(header(&sheet, "Rapid moves").contains("a straight line only"));
}

#[test]
fn a_tool_with_less_life_left_than_the_job_needs_is_named_and_does_not_stop_the_release() {
    let lsh = Lsh::new();
    let (_, result) = passing(&lsh);
    let read_gate = ["job", "gate", result.as_str()];
    assert_eq!(lsh.ok("acme", &read_gate)["findings"], json!([]));
    let serial = read_fixture("job-shop-records.json")["assembly"]["serial"].clone();
    let serial = serial.as_str().unwrap();
    let life = |minutes: &str| {
        let args = [
            "tooling",
            "set-life",
            serial,
            "--minutes",
            minutes,
            "--reason",
            "maker's table",
        ];
        lsh.ok("shop", &args);
    };
    life("60");
    assert_eq!(lsh.ok("acme", &read_gate)["findings"], json!([]));
    life("0.1");
    let says = "Tool em10-a has 0.1 of 0.1 minutes of life left, and the job plans 0.8 minutes with it. Fit a fresh cutter, or be ready to change it.";
    let read = lsh.ok("acme", &read_gate);
    assert_eq!(read["findings"], json!([says]));
    assert_eq!(read["metadata"]["passed"], true);
    let (_, sheet) = release(&lsh, &result);
    assert_eq!(at_the_machine(&sheet, says), 1);
}
