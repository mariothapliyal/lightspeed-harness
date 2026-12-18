//! `lsh job toolpath` end to end (docs/21-jobs-and-setup-sheets.md, the
//! toolpath read): the sample job's planned moves in part coordinates with
//! its stock, envelope and fixtures; refused in another tenant; a plain
//! answer for a result that stopped before the plan; a run stopped at the
//! plan worded plainly; and a damaged stored plan refused.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{fixture, read_fixture, shop, Lsh};
use serde_json::{json, Value};

/// Part "plate" and the revision the fixtures name.
fn revision(lsh: &Lsh) -> String {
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
    created["metadata"]["revision"].as_str().unwrap().to_owned()
}

/// The sample job imported and run; its result id.
fn sample(lsh: &Lsh) -> String {
    shop(lsh);
    revision(lsh);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let ran = lsh.ok("acme", &["job", "run", "job-face-plate-01"]);
    ran["metadata"]["result"].as_str().unwrap().to_owned()
}

fn close(a: &Value, b: [f64; 3]) -> bool {
    let a: Vec<f64> = a
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_f64().unwrap())
        .collect();
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
}

#[test]
fn the_toolpath_of_the_sample_job_has_its_planned_moves_boxes_and_heights() {
    let lsh = Lsh::new();
    let result = sample(&lsh);
    let read = lsh.ok("acme", &["job", "toolpath", &result]);
    let got = &read["metadata"];
    assert_eq!(got["format"], "lightspeed-toolpath-1");
    assert_eq!(got["planned"], true);
    assert_eq!(got["frame"], "part");
    assert_eq!(got["result"], result.as_str());

    // The boxes are the job file's, in part coordinates.
    let file = read_fixture("job-face-plate.json");
    let manifest = &file["manifest"];
    assert_eq!(got["stock"]["kind"], "box");
    assert_eq!(
        got["stock"]["outer"]["min"],
        manifest["stock"]["shape"]["outer"][0]
    );
    assert_eq!(
        got["stock"]["outer"]["max"],
        manifest["stock"]["shape"]["outer"][1]
    );
    assert_eq!(got["envelope"]["inner"]["max"], json!([40.0, 30.0, 9.92]));
    assert_eq!(got["envelope"]["outer"]["max"], json!([40.0, 30.0, 10.08]));
    let fixtures = got["fixtures"].as_array().unwrap();
    assert_eq!(fixtures.len(), 2);
    assert_eq!(fixtures[0]["record_id"], "vise-jaw-front");
    assert_eq!(fixtures[0]["drawn"], true);
    assert_eq!(fixtures[0]["box"]["min"], json!([-5.0, -12.0, -5.0]));

    // One face operation with the library tool's 10 mm cutter and the
    // declared heights.
    let operations = got["operations"].as_array().unwrap();
    assert_eq!(operations.len(), 1);
    let op = &operations[0];
    assert_eq!(op["id"], "op1-face-top");
    assert_eq!(op["tool_record_id"], "em10-a");
    assert_eq!(op["cutter_diameter"]["value"], 10.0);
    assert_eq!(op["heights"]["clearance"]["value"], 20.0);
    assert_eq!(op["heights"]["retract"]["value"], 14.0);
    assert_eq!(op["heights"]["top"]["value"], 12.0);
    assert_eq!(op["heights"]["bottom"]["value"], 10.0);
    assert_eq!(op["start_s"], 0.0);

    // The moves are the plan's, in order, each starting where the last ended,
    // rapids with no feed and feed cuts at most the declared feed.
    let moves = op["moves"].as_array().unwrap();
    assert!(moves.len() > 4, "{}", moves.len());
    assert_eq!(got["move_count"], moves.len());
    let mut total = 0.0;
    let mut lowest = f64::INFINITY;
    for (at, mv) in moves.iter().enumerate() {
        assert_eq!(mv["index"], at);
        total += mv["duration_s"].as_f64().unwrap();
        lowest = lowest.min(mv["end"][2].as_f64().unwrap());
        if at > 0 {
            let before: Vec<f64> = moves[at - 1]["end"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_f64().unwrap())
                .collect();
            assert!(
                close(&mv["start"], [before[0], before[1], before[2]]),
                "{mv}"
            );
        }
        match mv["kind"].as_str().unwrap() {
            "rapid" => assert!(mv["feed_mm_min"].is_null(), "{mv}"),
            "feed" => assert!(mv["feed_mm_min"].as_f64().unwrap() <= 1200.0, "{mv}"),
            other => panic!("kind {other}"),
        }
    }
    assert!(moves.iter().any(|mv| mv["kind"] == "rapid"));
    assert!(moves.iter().any(|mv| mv["kind"] == "feed"));
    // Faced down to the floor at Z 10, never below it.
    assert!((lowest - 10.0).abs() < 1e-6, "{lowest}");
    assert!((got["moves_time"]["value"].as_f64().unwrap() - total).abs() < 1e-9);
    assert!(got["cycle_time"]["value"].as_f64().unwrap() > 0.0);
    assert_eq!(got["findings"], json!([]));

    // The same as the stored plan artifact says, move for move.
    let plan_artifact = read["artifacts"][0].as_str().unwrap();
    let stored = std::fs::read(find(&lsh, plan_artifact)).unwrap();
    let plan: Value = serde_json::from_slice(&stored).unwrap();
    assert_eq!(plan["plan_digest"], got["plan_digest"]);
    let planned = plan["operations"][0]["moves"].as_array().unwrap();
    assert_eq!(planned.len(), moves.len());
    for (a, b) in planned.iter().zip(moves) {
        assert_eq!(a["start_part_tip_mm"], b["start"]);
        assert_eq!(a["end_part_tip_mm"], b["end"]);
        assert_eq!(a["duration_s"], b["duration_s"]);
    }
}

/// The stored artifact file of `digest` under the data folder.
fn find(lsh: &Lsh, digest: &str) -> std::path::PathBuf {
    fn walk(dir: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
        for entry in std::fs::read_dir(dir).ok()? {
            let path = entry.ok()?.path();
            if path.is_dir() {
                if let Some(found) = walk(&path, name) {
                    return Some(found);
                }
            } else if path.file_name().and_then(|n| n.to_str()) == Some(name) {
                return Some(path);
            }
        }
        None
    }
    walk(lsh.root.path(), digest).unwrap_or_else(|| panic!("no artifact {digest}"))
}

#[test]
fn the_toolpath_is_refused_in_another_tenant_and_for_a_damaged_plan() {
    let lsh = Lsh::new();
    let result = sample(&lsh);
    let (code, other) = lsh.run("globex", &["job", "toolpath", &result]);
    assert_eq!(code, 1, "{other:#}");
    assert_eq!(other["ok"], false);
    assert!(
        other["summary"].as_str().unwrap().contains("not found"),
        "{other:#}"
    );

    let read = lsh.ok("acme", &["job", "toolpath", &result]);
    let plan = find(&lsh, read["artifacts"][0].as_str().unwrap());
    let mut bytes = std::fs::read(&plan).unwrap();
    let at = bytes.iter().position(|b| *b == b'1').unwrap();
    bytes[at] = b'2';
    // The store may keep its files read-only.
    let mut permissions = std::fs::metadata(&plan).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&plan, permissions).unwrap();
    std::fs::write(&plan, &bytes).unwrap();
    let (code, damaged) = lsh.run("acme", &["job", "toolpath", &result]);
    assert_eq!(code, 1, "{damaged:#}");
    let summary = damaged["summary"].as_str().unwrap();
    assert!(
        summary.contains("damaged") || summary.contains("Damaged"),
        "{summary}"
    );
}

#[test]
fn a_result_that_stopped_before_the_plan_says_so_plainly() {
    let lsh = Lsh::new();
    shop(&lsh);
    let revision = revision(&lsh);
    // The typed-tool sample with a nominal diameter that is not twice its
    // cutter's radius: import reads it, compile refuses it.
    let mut file = read_fixture("job-face-plate-typed-tool.json");
    file["manifest"]["job_id"] = json!("job-face-plate-bad-tool");
    file["manifest"]["revision"] = json!(revision);
    file["manifest"]["tools"][0]["nominal_diameter_mm"] = json!(12.0);
    let path = lsh.write("bad-tool.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    let (_, ran) = lsh.run("acme", &["job", "run", "job-face-plate-bad-tool"]);
    let result = ran["metadata"]["result"].as_str().unwrap().to_owned();
    let read = lsh.ok("acme", &["job", "toolpath", &result]);
    let got = &read["metadata"];
    assert_eq!(got["planned"], false, "{got:#}");
    assert_eq!(got["stopped_stage"], "compile");
    assert_eq!(
        got["text"],
        "This result stopped at \"compile the manifest\", before the toolpaths were planned, so it has no toolpath."
    );
    assert!(got.get("operations").is_none());
}

#[test]
fn a_finding_that_names_a_move_is_placed_on_that_move() {
    let lsh = Lsh::new();
    shop(&lsh);
    revision(&lsh);
    // The sample job with a clamp beside the front edge, clear of the
    // stock but standing up into the path of the cutter's overhang.
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["job_id"] = json!("job-face-plate-jaw");
    file["manifest"]["fixtures"][0] = json!({"record_id": "clamp", "frame": {"kind": "part"},
        "min_mm": [18.0, -12.0, -5.0], "max_mm": [24.0, -1.0, 13.0], "allow_stock_contact": false});
    let path = lsh.write("jaw.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    let (_, ran) = lsh.run("acme", &["job", "run", "job-face-plate-jaw"]);
    let result = ran["metadata"]["result"].as_str().unwrap().to_owned();
    let read = lsh.ok("acme", &["job", "toolpath", &result]);
    let findings = read["metadata"]["findings"].as_array().unwrap();
    // Stage 5 names the plan's move; stage 8 names the decoded program's
    // move and `decoded.<operation>`, counted back to the same plan move.
    assert_eq!(findings.len(), 2, "{findings:#?}");
    for (finding, stage) in findings.iter().zip(["stage5_plan", "stage8_decoded"]) {
        assert_eq!(finding["stage"], stage);
        assert_eq!(finding["code"], "fixture_collision");
        assert!(finding["detail"].as_str().unwrap().contains("clamp"));
        assert_eq!(
            finding["placed"],
            json!({"operation": "op1-face-top", "move_index": 4})
        );
    }
    assert_eq!(findings[1]["operation"], "decoded.op1-face-top");
    // The clamp is drawn as declared.
    assert_eq!(read["metadata"]["fixtures"][0]["record_id"], "clamp");
    assert_eq!(
        read["metadata"]["fixtures"][0]["box"]["max"],
        json!([24.0, -1.0, 13.0])
    );
}

#[test]
fn a_run_that_stops_at_the_plan_says_why_in_plain_words() {
    let lsh = Lsh::new();
    shop(&lsh);
    let revision = revision(&lsh);
    // The sample job with its work offset moved 200 mm along X, so the face
    // cut leaves the machine's X travel of -150 to 150 mm less its 2 mm
    // margin, which the engine names as the travel it checked.
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["job_id"] = json!("job-face-plate-off-travel");
    file["manifest"]["revision"] = json!(revision);
    file["manifest"]["work_offset"]["origin_mm"] = json!([200.0, 0.0, 0.0]);
    let path = lsh.write("off-travel.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    let (_, ran) = lsh.run("acme", &["job", "run", "job-face-plate-off-travel"]);
    let result = ran["metadata"]["result"].as_str().unwrap().to_owned();
    let (_, shown) = lsh.run("acme", &["job", "result", &result]);
    let stage = shown["metadata"]["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|stage| stage["state"] == "stopped")
        .unwrap()
        .clone();
    assert_eq!(stage["stage"], "plan", "{stage:#}");
    let engine = stage["engine_text"].as_str().unwrap();
    assert!(engine.contains("travel violations"), "{engine}");
    let text = stage["text"].as_str().unwrap();
    assert!(
        text.starts_with("Operation op1-face-top cannot be planned: the tool would be at X ")
            && text.contains("outside the machine's X travel of \u{2212}148 to 148 mm.")
            && text.ends_with("Move the work offset or shrink the cut."),
        "{text}"
    );
    let toolpath = lsh.ok("acme", &["job", "toolpath", &result]);
    assert_eq!(toolpath["metadata"]["stopped_error"], text);
    assert_eq!(toolpath["metadata"]["stopped_engine_error"], engine);
}
