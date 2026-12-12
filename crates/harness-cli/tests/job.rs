//! `lsh job` end to end (docs/21-jobs-and-setup-sheets.md, steps A1 and A2):
//! the shop's tool library, a part revision, the sample job files imported
//! and run on the real engine, a recheck, a stored report read back through
//! `serve-mcp`, the release gate read, export to a file, and `lsh verify` at
//! the end.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};

const NOT_PASSED: i32 = 3;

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
    fn command_as(&self, tenant: &str, actor: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .args(["--root", self.root.path().to_str().unwrap()])
            .args(["--tenant", tenant, "--actor", actor, "--shop", "shop"])
            .env_remove("LSH_DESIGN_WORKER")
            .env_remove("LSH_ASSEMBLY_WORKER");
        command
    }

    fn run(&self, tenant: &str, args: &[&str]) -> (i32, Value) {
        self.run_as(tenant, "mario", args)
    }

    fn run_as(&self, tenant: &str, actor: &str, args: &[&str]) -> (i32, Value) {
        let output = self.command_as(tenant, actor).args(args).output().unwrap();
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
}

/// The shop records the job fixtures name, from `job-shop-records.json`.
fn shop(lsh: &Lsh) {
    shop_with_travel(lsh, [300, 200, 150]);
}

/// The same, with mill-1's travel in millimetres.
fn shop_with_travel(lsh: &Lsh, travel: [u32; 3]) {
    shop_with_machine(
        lsh,
        &json!({"name": "mill-1", "travel_mm": travel, "materials": ["6061-T6"],
                "tools": [{"diameter_mm": 10, "reach_mm": 30}]}),
        &json!({"changer": "automatic", "stations": 6, "spindle_interface": "BT30"}),
    );
}

/// The tool library from `job-shop-records.json` on a shop machine with
/// this profile and tool capacity.
fn shop_with_machine(lsh: &Lsh, profile: &Value, capacity: &Value) {
    let records = read_fixture("job-shop-records.json");
    let profile = lsh.write("mill.json", profile);
    let capacity = lsh.write("capacity.json", capacity);
    let cutter = lsh.write("em10.json", &records["cutter"]);
    let holder = lsh.write("holder.json", &records["holder"]);
    let assembly = lsh.write("em10-a.json", &records["assembly"]);
    lsh.ok("shop", &["declare-machine-profile", &profile]);
    lsh.ok("shop", &["tooling", "define-cutter", "em10", &cutter]);
    lsh.ok("shop", &["tooling", "define-holder", "bt30-er", &holder]);
    lsh.ok("shop", &["tooling", "assemble", "em10-a", &assembly]);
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
}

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

/// Reads one artifact through `lsh serve-mcp --staff`'s `artifact.get`.
fn mcp_artifact(lsh: &Lsh, digest: &str) -> Value {
    mcp_artifact_as(lsh, "mario", digest)
}

/// The same, as `actor`.
fn mcp_artifact_as(lsh: &Lsh, actor: &str, digest: &str) -> Value {
    let mut mcp = lsh
        .command_as("acme", actor)
        .args(["serve-mcp", "--staff"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = mcp.stdin.take().unwrap();
        writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}
        }})).unwrap();
        writeln!(
            input,
            "{}",
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
        )
        .unwrap();
        writeln!(
            input,
            "{}",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "artifact.get", "arguments": {"artifact": digest}}})
        )
        .unwrap();
    }
    let output = mcp.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let last: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(last["id"], 2, "{stdout}");
    serde_json::from_str(last["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn sample_jobs_are_imported_run_rechecked_and_read_and_lsh_verify_passes() {
    let lsh = Lsh {
        root: tempfile::tempdir().unwrap(),
    };
    shop(&lsh);
    let revision = revision(&lsh);
    let passing = read_fixture("job-face-plate.json");
    assert_eq!(
        passing["manifest"]["revision"], revision,
        "the fixture names the revision lsh records for part plate"
    );

    let imported = lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    assert_eq!(imported["metadata"]["job"], "job-face-plate-01");
    assert_eq!(imported["metadata"]["machine"], "mill-1");

    let ran = lsh.ok("acme", &["job", "run", "job-face-plate-01"]);
    assert_eq!(ran["metadata"]["passed"], true, "{ran:#}");
    assert_eq!(ran["metadata"]["state"], "clean");
    assert_eq!(ran["metadata"]["tool_check"], "passed");
    let result = ran["metadata"]["result"].as_str().unwrap().to_owned();

    let read = lsh.ok("acme", &["job", "result", &result]);
    assert_eq!(read["metadata"]["state"], "clean");
    assert_eq!(read["metadata"]["engine_current"], true);
    assert_eq!(read["metadata"]["findings"], json!([]));
    assert_eq!(read["metadata"]["library"][0]["assembly"], "em10-a");
    assert_eq!(read["metadata"]["tool_check"]["now"]["status"], "passed");
    assert_eq!(read["metadata"]["operations"][0]["id"], "op1-face-top");
    let stages = read["metadata"]["stages"].as_array().unwrap();
    assert!(
        stages.iter().all(|stage| stage["state"] == "done"),
        "{stages:#?}"
    );

    // The weak-spindle job runs, records a blocking finding and is not passed.
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate-weak-spindle.json")
                .to_str()
                .unwrap(),
        ],
    );
    let (code, weak) = lsh.run("acme", &["job", "run", "job-face-plate-weak"]);
    assert_eq!(code, NOT_PASSED, "{weak:#}");
    assert_eq!(weak["metadata"]["state"], "findings");
    let weak_result = weak["metadata"]["result"].as_str().unwrap();
    // A read of a result that did not pass exits 3, like every check.
    let (code, weak_read) = lsh.run("acme", &["job", "result", weak_result]);
    assert_eq!(code, NOT_PASSED, "{weak_read:#}");
    let finding = &weak_read["metadata"]["findings"][0];
    assert_eq!(finding["severity"], "blocking");
    assert_eq!(finding["code"], "spindle_power_exceeded");
    assert!(
        finding["detail"].as_str().unwrap().len() > 10,
        "{finding:#}"
    );

    let listed = lsh.ok("acme", &["job", "list"]);
    let jobs = listed["metadata"]["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 2);
    let shown = lsh.ok("acme", &["job", "show", "job-face-plate-01"]);
    assert_eq!(shown["metadata"]["tools"][0]["assembly"], "em10-a");
    assert_eq!(shown["metadata"]["tools"][0]["source"], "library");

    // The same run again gives the same result; a recheck agrees.
    let again = lsh.ok("acme", &["job", "run", "job-face-plate-01"]);
    assert_eq!(again["metadata"]["result"], result.as_str());
    let rechecked = lsh.ok("acme", &["job", "recheck", &result]);
    assert_eq!(rechecked["metadata"]["agreed"], true, "{rechecked:#}");

    // Each stored output reads back through serve-mcp, and none is a program.
    let artifacts: Vec<String> = read["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|digest| digest.as_str().unwrap().to_owned())
        .collect();
    assert!(artifacts.len() >= 6, "{artifacts:?}");
    let stage5 = stages[2]["output"].as_str().unwrap();
    let got = mcp_artifact(&lsh, stage5);
    assert_eq!(got["ok"], true, "{got:#}");
    assert_eq!(got["metadata"]["media_type"], "application/json");
    let bytes = STANDARD
        .decode(got["metadata"]["bytes_base64"].as_str().unwrap())
        .unwrap();
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(report["simulation_completed"], true);
    for digest in &artifacts {
        let got = mcp_artifact(&lsh, digest);
        let bytes = STANDARD
            .decode(got["metadata"]["bytes_base64"].as_str().unwrap())
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("\nM30") && !text.contains("G21"),
            "{digest} holds a program"
        );
    }

    // The program itself was never stored: its digest is not an artifact.
    let program = read["metadata"]["digests"]["program"].as_str().unwrap();
    let missing = mcp_artifact(&lsh, program);
    assert_eq!(missing["ok"], false, "{missing:#}");
    let (code, missing) = lsh.run("acme", &["get-artifact", program]);
    assert_eq!(code, 1, "{missing:#}");

    // A refused run says why, and changes nothing.
    let (code, refused) = lsh.run("acme", &["job", "run", "no-such-job"]);
    assert_eq!(code, 1, "{refused:#}");
    assert_eq!(refused["ok"], false);

    // verify replays the log, checks every file and derives each result's
    // findings and facts from its stored reports again.
    let verified = lsh.ok("acme", &["verify"]);
    let results = verified["jobs"]["results"].as_object().unwrap();
    assert_eq!(results.len(), 2, "{verified:#}");
    assert_eq!(results[&result]["recordings"].as_array().unwrap().len(), 2);
    assert_eq!(results[&result]["rechecks"].as_array().unwrap().len(), 1);
}

#[test]
fn a_job_too_large_to_plan_is_refused_on_the_work_cap_before_it_is_planned() {
    let lsh = Lsh {
        root: tempfile::tempdir().unwrap(),
    };
    shop(&lsh);
    revision(&lsh);
    // The sample job with a face stepover of 1e-5 mm: millions of passes,
    // which compile accepts. The grid cap does not see it.
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["job_id"] = json!("job-face-plate-fine");
    file["manifest"]["operations"][0]["strategy"]["stepover_mm"] = json!(1e-5);
    let path = lsh.write("fine.json", &file);
    lsh.ok("acme", &["job", "import", &path]);
    let started = std::time::Instant::now();
    let (code, refused) = lsh.run("acme", &["job", "run", "job-face-plate-fine"]);
    assert_eq!(code, 1, "{refused:#}");
    let summary = refused["summary"].as_str().unwrap();
    assert!(summary.starts_with("Work estimate"), "{summary}");
    assert!(summary.contains("Nothing was run"), "{summary}");
    // Refused from the declaration: planning millions of passes would take
    // far longer than this.
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    let shown = lsh.ok("acme", &["job", "show", "job-face-plate-fine"]);
    assert_eq!(shown["metadata"]["results"], json!([]));
}

fn row<'a>(rows: &'a Value, label: &str) -> &'a Value {
    &rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("no {label} row in {rows:#}"))["value"]
}

/// Step C: the setup sheet of the sample job, read through `lsh`, against
/// values worked out by hand from the job file and the shop records.
#[test]
fn the_setup_sheet_of_the_sample_job_has_the_hand_checked_values_and_flags_a_re_measure() {
    let lsh = Lsh {
        root: tempfile::tempdir().unwrap(),
    };
    shop(&lsh);
    revision(&lsh);
    lsh.ok(
        "acme",
        &[
            "job",
            "import",
            fixture("job-face-plate.json").to_str().unwrap(),
        ],
    );
    let ran = lsh.ok("acme", &["job", "run", "job-face-plate-01"]);
    let result = ran["metadata"]["result"].as_str().unwrap().to_owned();
    let read = lsh.ok("acme", &["job", "result", &result]);

    let got = lsh.ok("acme", &["job", "setup-sheet", &result]);
    let sheet = &got["metadata"]["sheet"];
    let digest = got["metadata"]["sheet_digest"].as_str().unwrap().to_owned();
    assert_eq!(sheet["release_text"], "Not released: do not run");
    assert_eq!(row(&sheet["header"], "Job"), "job-face-plate-01");
    assert_eq!(row(&sheet["header"], "Part"), "plate (Plate)");
    assert_eq!(row(&sheet["header"], "Shop machine"), "mill-1");
    assert_eq!(row(&sheet["header"], "Work offset"), "G54");
    assert_eq!(row(&sheet["header"], "Release"), "Not released: do not run");

    // Stock 40 by 30 by 12 mm with the cutting material beside it.
    assert_eq!(sheet["stock"]["record_id"], "stock-al6061-40x30x12");
    assert_eq!(sheet["stock"]["size_text"], "40 by 30 by 12 mm");
    assert_eq!(sheet["stock"]["cutting_material"], "6061-T6");
    // G54 at the machine origin, and the part origin on the stock's lower corner.
    let zero = &sheet["work_zero"];
    assert_eq!(zero["origin_text"], "X 0 Y 0 Z 0 mm");
    assert_eq!(zero["part_origin"]["at_lower_corner"], true);
    assert!(zero["rule"].as_str().unwrap().starts_with("Probe G54"));
    // The vise jaws in the part frame.
    assert_eq!(sheet["fixtures"][0]["record_id"], "vise-jaw-front");
    assert_eq!(
        sheet["fixtures"][0]["frame_text"],
        "Part (from the part origin)"
    );
    assert_eq!(sheet["fixtures"][1]["max_text"], "X 45 Y 42 Z 7 mm");

    // em10-a: station 1, 35 mm stick-out in bt30-er, declared 75 mm (35 +
    // the holder's 40 mm projection), measured 75.01 mm, in service.
    let tool = &sheet["tools"][0];
    assert_eq!(tool["station"], 1);
    assert_eq!(tool["assembly"], "em10-a");
    assert_eq!(tool["holder"], "bt30-er");
    assert_eq!(tool["stick_out"]["text"], "35 mm");
    assert_eq!(tool["declared_gauge_length"]["text"], "75 mm");
    assert_eq!(tool["at_run"]["measured_text"], "75.01 mm (measurement 1)");
    assert_eq!(tool["at_run"]["status_text"], "In service");
    assert_eq!(tool["cutter_text"], "em10: flat, 10 mm diameter, 3 flutes");
    assert_eq!(tool["changed"], false);

    // The face pass: two 1 mm passes from Z 12 to Z 10.
    let op = &sheet["operations"][0];
    assert_eq!(op["id"], "op1-face-top");
    assert_eq!(op["station"], 1);
    assert_eq!(row(&op["settings"], "Depth"), "2 mm");
    assert_eq!(
        row(&op["settings"], "Step-down"),
        "1 mm in 2 passes (at most 1 mm)"
    );
    assert_eq!(row(&op["settings"], "Spindle speed"), "10000 rpm");
    assert_eq!(row(&op["settings"], "Feed"), "1200 mm/min");

    // The total time is the result's estimated cycle time.
    assert_eq!(
        sheet["time"]["total"]["value"],
        read["metadata"]["facts"]["cycle_time_s"]
    );
    assert_eq!(
        op["time"]["value"],
        read["metadata"]["operations"][0]["time"]["value"]
    );

    // The footer ties the page to the result.
    assert_eq!(row(&sheet["footer"], "Result"), result.as_str());
    assert_eq!(
        row(&sheet["footer"], "Program"),
        &read["metadata"]["digests"]["program"]
    );
    assert_eq!(
        row(&sheet["footer"], "Resolved manifest"),
        &read["metadata"]["manifest"]
    );

    // The same inputs give the same sheet digest.
    let again = lsh.ok("acme", &["job", "setup-sheet", &result]);
    assert_eq!(again["metadata"]["sheet_digest"], digest.as_str());

    // Measured again: the sheet keeps the run-time length and flags the change.
    lsh.ok(
        "shop",
        &[
            "tooling",
            "measure",
            "em10-a",
            "--gauge-length",
            "75.03",
            "--diameter",
            "9.995",
            "--method",
            "presetter",
            "--instrument",
            "presetter PS-1",
        ],
    );
    let after = lsh.ok("acme", &["job", "setup-sheet", &result]);
    let tool = &after["metadata"]["sheet"]["tools"][0];
    assert_eq!(tool["at_run"]["measured_text"], "75.01 mm (measurement 1)");
    assert_eq!(tool["now"]["measured_text"], "75.03 mm (measurement 2)");
    assert_eq!(tool["changed"], true);
    assert_ne!(after["metadata"]["sheet_digest"], digest.as_str());

    // A sheet read writes nothing, so verify still replays.
    lsh.ok("acme", &["verify"]);
}

fn refused(lsh: &Lsh, tenant: &str, actor: &str, args: &[&str], needle: &str) {
    let (code, value) = lsh.run_as(tenant, actor, args);
    assert_eq!(code, 1, "{args:?}: {value:#}");
    assert_eq!(value["ok"], false);
    let summary = value["summary"].as_str().unwrap();
    assert!(summary.contains(needle), "{needle:?} not in {summary:?}");
}

/// Step A2, first part: stock and fixtures in the shop, and a named person's
/// acceptance, approval and qualification steps, all through `lsh`, ending
/// in `lsh verify` on both tenants.
#[test]
fn the_records_the_gate_reads_are_made_and_read_through_lsh_and_lsh_verify_passes() {
    let lsh = Lsh {
        root: tempfile::tempdir().unwrap(),
    };
    shop(&lsh);
    revision(&lsh);

    // Stock and fixtures, as the sample job names them, in the shop.
    let stock = lsh.write(
        "stock.json",
        &json!({"material": "6061-T6", "shape": {"kind": "box", "size_mm": [40, 30, 12]}}),
    );
    let jaw = lsh.write(
        "jaw.json",
        &json!({"kind": "vise", "description": "Vise jaw, 100 mm machine vise"}),
    );
    let declared = lsh.ok(
        "shop",
        &["job", "declare-stock", "stock-al6061-40x30x12", &stock],
    );
    assert_eq!(
        declared["summary"],
        "Declared stock stock-al6061-40x30x12: 6061-T6, 40 by 30 by 12 mm."
    );
    lsh.ok("shop", &["job", "declare-fixture", "vise-jaw-front", &jaw]);
    lsh.ok("shop", &["job", "declare-fixture", "vise-jaw-rear", &jaw]);
    refused(
        &lsh,
        "shop",
        "mario",
        &["job", "declare-stock", "stock-al6061-40x30x12", &stock],
        "is already declared; a changed blank needs a new id",
    );
    refused(
        &lsh,
        "acme",
        "mario",
        &["job", "declare-fixture", "vise-1", &jaw],
        "A fixture is declared in the shop tenant, shop, not in acme.",
    );
    let zero = lsh.write(
        "zero.json",
        &json!({"material": "6061-T6", "shape": {"kind": "round_bar", "diameter_mm": 0, "length_mm": 50}}),
    );
    refused(
        &lsh,
        "shop",
        "mario",
        &["job", "declare-stock", "rod-1", &zero],
        "stock diameter is not valid: it must be more than zero",
    );
    let records = lsh.ok("shop", &["job", "shop-records"]);
    assert_eq!(
        records["metadata"]["stock"][0]["size_text"],
        "40 by 30 by 12 mm"
    );
    assert_eq!(records["metadata"]["fixtures"].as_array().unwrap().len(), 2);

    // The jobs: one clean, one with a blocking finding.
    for name in ["job-face-plate.json", "job-face-plate-weak-spindle.json"] {
        lsh.ok("acme", &["job", "import", fixture(name).to_str().unwrap()]);
    }
    let clean = lsh.ok("acme", &["job", "run", "job-face-plate-01"]);
    let clean = clean["metadata"]["result"].as_str().unwrap().to_owned();
    let (_, weak) = lsh.run("acme", &["job", "run", "job-face-plate-weak"]);
    let weak = weak["metadata"]["result"].as_str().unwrap().to_owned();
    let (_, read) = lsh.run("acme", &["job", "result", &weak]);
    let finding = read["metadata"]["findings"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // The setup sheet now finds the stock and fixture records.
    let sheet = lsh.ok("acme", &["job", "setup-sheet", &clean]);
    let page = &sheet["metadata"]["sheet"];
    assert_eq!(page["stock"]["record_material"], "6061-T6");
    assert_eq!(page["fixtures"][0]["kind"], "Vise");

    // Named persons: no policy yet, so nobody is one.
    let accept = [
        "job",
        "accept-finding",
        &weak,
        &finding,
        "--reason",
        "A finishing pass at low load; checked by hand.",
    ];
    refused(
        &lsh,
        "acme",
        "mario",
        &accept,
        "mario is not a declared approver",
    );
    let policy = lsh.write(
        "policy.json",
        &json!({"offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"],
                "fx": {"USD": {"nzd_per_unit": "1.6", "source": "bank rate sheet", "as_of": "2026-12-02"}}}),
    );
    lsh.ok("acme", &["offer", "policy", &policy]);
    refused(
        &lsh,
        "acme",
        "ana",
        &accept,
        "ana is not a declared approver",
    );
    refused(
        &lsh,
        "acme",
        "mario",
        &["job", "accept-finding", &weak, &finding, "--reason", " "],
        "acceptance reason is not valid: it is empty",
    );
    let accepted = lsh.ok("acme", &accept);
    assert!(accepted["summary"]
        .as_str()
        .unwrap()
        .contains("blocking spindle_power_exceeded"));
    let (_, read) = lsh.run("acme", &["job", "result", &weak]);
    assert_eq!(read["metadata"]["findings"][0]["acceptance"]["by"], "mario");
    refused(
        &lsh,
        "acme",
        "mario",
        &accept,
        "is already accepted, by mario",
    );

    // Approval of the clean result's manifest and program.
    refused(
        &lsh,
        "acme",
        "ana",
        &["job", "approve", &clean],
        "ana is not a declared approver",
    );
    let approved = lsh.ok("acme", &["job", "approve", &clean]);
    let read = lsh.ok("acme", &["job", "result", &clean]);
    assert_eq!(
        approved["metadata"]["program"],
        read["metadata"]["digests"]["program"]
    );
    assert_eq!(read["metadata"]["approvals"][0]["by"], "mario");
    refused(
        &lsh,
        "acme",
        "mario",
        &["job", "approve", &clean],
        "mario has already approved",
    );

    // The four qualification steps, each with a stored evidence file.
    let mut evidence = Vec::new();
    for step in 1..=4 {
        let path = lsh.write(
            &format!("step-{step}.json"),
            &json!({"step": step, "passed": true}),
        );
        let added = lsh.ok(
            "acme",
            &["add-artifact", &path, "--media-type", "application/json"],
        );
        evidence.push(added["artifacts"][0].as_str().unwrap().to_owned());
    }
    refused(
        &lsh,
        "acme",
        "mario",
        &[
            "job",
            "qualify",
            &clean,
            "--step",
            "2",
            "--evidence",
            &evidence[1],
        ],
        "step 2 cannot be recorded before step 1",
    );
    refused(
        &lsh,
        "acme",
        "ana",
        &[
            "job",
            "qualify",
            &clean,
            "--step",
            "1",
            "--evidence",
            &evidence[0],
        ],
        "ana is not a declared approver",
    );
    for step in 1..=4usize {
        let qualified = lsh.ok(
            "acme",
            &[
                "job",
                "qualify",
                &clean,
                "--step",
                &step.to_string(),
                "--evidence",
                &evidence[step - 1],
                "--note",
                "witnessed",
            ],
        );
        assert_eq!(qualified["metadata"]["key"]["machine"], "mill-1");
        assert_eq!(
            qualified["metadata"]["key"]["machine_profile_id"],
            "mill-3x-v1"
        );
        assert_eq!(qualified["metadata"]["key"]["dialect_id"], "iso-rs274-g54");
    }
    let read = lsh.ok("acme", &["job", "result", &clean]);
    assert_eq!(read["metadata"]["qualification"]["status"], "qualified");
    // The weak job's manifest has other spindle limits, so another profile digest.
    let (_, weak_read) = lsh.run("acme", &["job", "result", &weak]);
    assert_eq!(weak_read["metadata"]["qualification"]["next_step"], 1);

    // Nothing here stored a program: its digest is still not an artifact.
    let program = read["metadata"]["digests"]["program"].as_str().unwrap();
    let (code, _) = lsh.run("acme", &["get-artifact", program]);
    assert_eq!(code, 1);

    let verified = lsh.ok("acme", &["verify"]);
    assert_eq!(verified["jobs"]["acceptances"].as_array().unwrap().len(), 1);
    assert_eq!(verified["jobs"]["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(
        verified["jobs"]["qualifications"].as_array().unwrap().len(),
        4
    );
    let verified = lsh.ok("shop", &["verify"]);
    assert_eq!(verified["jobs"]["stock"].as_object().unwrap().len(), 1);
    assert_eq!(verified["jobs"]["fixtures"].as_object().unwrap().len(), 2);
}

/// The numbers of the gate's conditions that failed.
fn failed_conditions(gate: &Value) -> Vec<u64> {
    gate["metadata"]["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|found| found["state"] == "failed")
        .map(|found| found["number"].as_u64().unwrap())
        .collect()
}

fn allowed<'a>(gate: &'a Value, action: &str, record: Option<&str>) -> &'a Value {
    gate["metadata"]["allowed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| {
            entry["action"] == action && record.is_none_or(|record| entry["record_id"] == record)
        })
        .unwrap_or_else(|| panic!("no {action} entry"))
}

/// Step A2, second part: `lsh job gate` on the real engine. It exits 3 and
/// names each failing condition until every record is in place, then
/// passes; it never prints the program, and writes nothing.
#[test]
fn lsh_job_gate_answers_condition_by_condition_and_passes_once_every_record_is_in_place() {
    let lsh = Lsh {
        root: tempfile::tempdir().unwrap(),
    };
    // The sample profile's axes span X 300, Y 300 and Z 240 mm.
    shop_with_travel(&lsh, [400, 300, 300]);
    // A STEP revision, so the geometry inspection can pass.
    lsh.ok("acme", &["create-part", "plate", "Plate"]);
    let step =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../harness-geometry/tests/fixtures/block.step");
    let added = lsh.ok(
        "acme",
        &[
            "add-artifact",
            step.to_str().unwrap(),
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
        ],
    );
    let revision = created["metadata"]["revision"].as_str().unwrap().to_owned();
    let mut file = read_fixture("job-face-plate.json");
    file["manifest"]["revision"] = json!(revision);
    let file = lsh.write("job.json", &file);
    lsh.ok("acme", &["job", "import", &file]);
    let run = lsh.ok("acme", &["job", "run", "job-face-plate-01"]);
    let result = run["metadata"]["result"].as_str().unwrap().to_owned();

    // Nothing recorded yet: exit 3, each failing condition with its number.
    let (code, gate) = lsh.run("acme", &["job", "gate", &result]);
    assert_eq!(code, NOT_PASSED, "{gate:#}");
    assert_eq!(gate["ok"], true);
    assert_eq!(gate["metadata"]["passed"], false);
    assert_eq!(failed_conditions(&gate), [2, 6, 7, 8]);
    let stock = allowed(&gate, "declare_stock", None);
    assert_eq!(stock["allowed"], true);
    assert_eq!(stock["record_id"], "stock-al6061-40x30x12");
    assert_eq!(stock["tenant"], "shop");
    for fixture in ["vise-jaw-front", "vise-jaw-rear"] {
        assert_eq!(
            allowed(&gate, "declare_fixture", Some(fixture))["allowed"],
            true
        );
    }
    assert_eq!(allowed(&gate, "export", None)["allowed"], false);

    // The records, then the gate again.
    lsh.ok("acme", &["inspect-geometry", &revision]);
    let blank = lsh.write(
        "stock.json",
        &json!({"material": "6061-T6", "shape": {"kind": "box", "size_mm": [40, 30, 12]}}),
    );
    lsh.ok(
        "shop",
        &["job", "declare-stock", "stock-al6061-40x30x12", &blank],
    );
    let jaw = lsh.write(
        "jaw.json",
        &json!({"kind": "vise", "description": "Vise jaw, 100 mm machine vise"}),
    );
    for fixture in ["vise-jaw-front", "vise-jaw-rear"] {
        lsh.ok("shop", &["job", "declare-fixture", fixture, &jaw]);
    }
    let policy = lsh.write(
        "policy.json",
        &json!({"offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"],
                "fx": {"USD": {"nzd_per_unit": "1.6", "source": "bank rate sheet", "as_of": "2026-12-02"}}}),
    );
    lsh.ok("acme", &["offer", "policy", &policy]);
    let (code, gate) = lsh.run("acme", &["job", "gate", &result]);
    assert_eq!(code, NOT_PASSED);
    assert_eq!(failed_conditions(&gate), [6, 8]);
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
                &result,
                "--step",
                &step.to_string(),
                "--evidence",
                added["artifacts"][0].as_str().unwrap(),
            ],
        );
    }
    lsh.ok("acme", &["job", "approve", &result]);

    // A blocking finding of another job in the workspace is accepted. That
    // acceptance names another manifest, which the real gate refuses under
    // condition 4, so the hub must not give it to this job's gate.
    let mut weak = read_fixture("job-face-plate-weak-spindle.json");
    weak["manifest"]["revision"] = json!(revision);
    let weak = lsh.write("weak.json", &weak);
    lsh.ok("acme", &["job", "import", &weak]);
    let (code, weak) = lsh.run("acme", &["job", "run", "job-face-plate-weak"]);
    assert_eq!(code, NOT_PASSED, "{weak:#}");
    let weak = weak["metadata"]["result"].as_str().unwrap().to_owned();
    let (_, read) = lsh.run("acme", &["job", "result", &weak]);
    let finding = read["metadata"]["findings"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    lsh.ok(
        "acme",
        &[
            "job",
            "accept-finding",
            &weak,
            &finding,
            "--reason",
            "A finishing pass at low load; checked by hand.",
        ],
    );

    // Every record in place: the gate passes, and exits 0.
    let before = lsh.ok("acme", &["verify"]);
    let gate = lsh.ok("acme", &["job", "gate", &result]);
    assert_eq!(gate["metadata"]["passed"], true, "{gate:#}");
    assert_eq!(gate["metadata"]["acceptances"], json!([]));
    assert_eq!(gate["metadata"]["state"], "passed");
    assert!(failed_conditions(&gate).is_empty());
    for check in gate["metadata"]["before_gate"].as_array().unwrap() {
        assert_eq!(check["state"], "passed", "{check:#}");
    }
    assert!(gate["metadata"]["release_digest"].is_string());
    let export = allowed(&gate, "export", None);
    assert_eq!(export["allowed"], true);
    assert_eq!(export["reason"], Value::Null);
    assert_eq!(gate["metadata"]["released"], false);

    // The program the gate read is not in its answer.
    let hub = harness_core::Hub::open(lsh.root.path());
    let acme = harness_core::TenantId::parse("acme").unwrap();
    let state = hub.state(&acme).unwrap();
    let digest = harness_core::Digest::parse(&result).unwrap();
    let content = &state.jobs.results[&digest].content;
    let manifest = hub.artifact(&acme, &content.manifest).unwrap();
    let plan = content
        .output(harness_core::job::Stage::Plan)
        .map(|plan| hub.artifact(&acme, plan).unwrap())
        .unwrap();
    use harness_core::job::CamEngine;
    let program = harness_cam::LocalCamEngine.post(&manifest, &plan).unwrap();
    assert_eq!(
        gate["metadata"]["program"],
        json!(program.digest()),
        "the gate read the program the run verified"
    );
    let answer = gate.to_string();
    let lines: Vec<&str> = program
        .text()
        .lines()
        .filter(|line| line.len() > 8)
        .collect();
    assert!(lines.len() > 10);
    for line in lines {
        assert!(!answer.contains(line), "{line} is in the gate's answer");
    }
    // The read wrote nothing: the program is still not an artifact.
    let (code, _) = lsh.run("acme", &["get-artifact", program.digest().as_str()]);
    assert_eq!(code, 1);
    assert_eq!(lsh.ok("acme", &["verify"]), before);
    lsh.ok("shop", &["verify"]);
}

/// Writes the release records from `job-release-records.json`, other than
/// the shop machine, through `lsh`: the stock and the fixtures in the shop,
/// and the sourcing policy that names the approver.
fn release_records(lsh: &Lsh) {
    let records = read_fixture("job-release-records.json");
    for (id, spec) in records["stock"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-stock", id, &path]);
    }
    for (id, spec) in records["fixtures"].as_object().unwrap() {
        let path = lsh.write(&format!("{id}.json"), spec);
        lsh.ok("shop", &["job", "declare-fixture", id, &path]);
    }
    let policy = lsh.write("policy.json", &records["policy"]);
    lsh.ok("acme", &["offer", "policy", &policy]);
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

/// Imports a job fixture and runs it; gives the result.
fn import_and_run(lsh: &Lsh, name: &str) -> String {
    let file = read_fixture(name);
    lsh.ok("acme", &["job", "import", fixture(name).to_str().unwrap()]);
    let job = file["manifest"]["job_id"].as_str().unwrap();
    let run = lsh.ok("acme", &["job", "run", job]);
    run["metadata"]["result"].as_str().unwrap().to_owned()
}

/// Exports `result` to `out` and requires a refusal that names `needle`,
/// with no program written to the file and no program stored.
fn export_refused(lsh: &Lsh, result: &str, out: &Path, needle: &str) -> Value {
    let before = std::fs::read(out).ok();
    let (code, refusal) = lsh.run(
        "acme",
        &["job", "export", result, "--out", out.to_str().unwrap()],
    );
    assert_eq!(code, 1, "{refusal:#}");
    assert_eq!(refusal["ok"], false);
    assert!(refusal["metadata"].get("text").is_none());
    let words = format!("{refusal}");
    assert!(words.contains(needle), "{needle:?} not in {refusal:#}");
    // A file it created is removed; one that was there is unchanged.
    assert_eq!(std::fs::read(out).ok(), before);
    let program = refusal["metadata"]["program"].as_str().unwrap();
    let (code, _) = lsh.run("acme", &["get-artifact", program]);
    assert_eq!(code, 1, "a refused export stores no program");
    refusal
}

/// Step A2, last part, and step C: the release fixtures from import to
/// release through `lsh`, with every reader refusing the program before.
#[test]
fn a_job_goes_from_import_to_release_and_lsh_job_export_writes_the_program() {
    let lsh = Lsh {
        root: tempfile::tempdir().unwrap(),
    };
    let records = read_fixture("job-release-records.json");
    shop_with_machine(&lsh, &records["machine_profile"], &records["capacity"]);
    lsh.ok("acme", &["create-part", "plate", "Plate"]);
    let added = lsh.ok(
        "acme",
        &[
            "add-artifact",
            fixture("job-plate.step").to_str().unwrap(),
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
        ],
    );
    let revision = created["metadata"]["revision"].as_str().unwrap().to_owned();
    assert_eq!(
        read_fixture("job-face-plate-release.json")["manifest"]["revision"],
        json!(revision),
        "the release fixture names the revision of job-plate.step"
    );
    let result = import_and_run(&lsh, "job-face-plate-release.json");
    let out = lsh.root.path().join("plate.nc");

    // Before any record: the gate fails, and export is refused with the
    // same conditions. A new file is not left behind.
    let (code, gate) = lsh.run("acme", &["job", "gate", &result]);
    assert_eq!(code, NOT_PASSED, "{gate:#}");
    assert_eq!(failed_conditions(&gate), [2, 6, 7, 8]);
    let refusal = export_refused(&lsh, &result, &out, "conditions failed: 2, 6, 7, 8");
    assert_eq!(
        refusal["metadata"]["conditions"],
        gate["metadata"]["conditions"]
    );
    assert!(!out.exists());
    // An existing file is left exactly as it was.
    std::fs::write(&out, b"the person's own file\n").unwrap();
    export_refused(&lsh, &result, &out, "Condition 2 (Geometry checks passed)");
    assert_eq!(std::fs::read(&out).unwrap(), b"the person's own file\n");

    // The records, one at a time: export is refused until the last.
    lsh.ok("acme", &["inspect-geometry", &revision]);
    release_records(&lsh);
    export_refused(&lsh, &result, &out, "conditions failed: 6, 8");
    qualify(&lsh, &result);
    export_refused(
        &lsh,
        &result,
        &out,
        "No named person has approved this manifest and program.",
    );
    lsh.ok("acme", &["job", "approve", &result]);

    // Every reader refuses the program before release.
    let gate = lsh.ok("acme", &["job", "gate", &result]);
    let program = gate["metadata"]["program"].as_str().unwrap().to_owned();
    let (code, _) = lsh.run("acme", &["get-artifact", &program]);
    assert_eq!(code, 1);
    // Through the gateway as a staff member who is not a named approver, so
    // the refusal is for the program, not for the identity.
    let missing = mcp_artifact_as(&lsh, "reader", &program);
    assert_eq!(missing["ok"], false, "{missing:#}");
    assert!(
        missing["summary"].as_str().unwrap().contains("artifact"),
        "{missing:#}"
    );
    let sheet = lsh.ok("acme", &["job", "setup-sheet", &result]);
    assert_eq!(sheet["metadata"]["released"], false);
    let reads_before = [
        gate.clone(),
        sheet,
        lsh.ok("acme", &["job", "list"]),
        lsh.ok("acme", &["job", "show", "job-face-plate-release"]),
        lsh.ok("acme", &["job", "result", &result]),
        lsh.ok("acme", &["state"]),
    ];

    // Export: the file holds the released program, read back and checked.
    let released = lsh.ok(
        "acme",
        &["job", "export", &result, "--out", out.to_str().unwrap()],
    );
    assert_eq!(released["metadata"]["program"], json!(program));
    assert!(
        released["metadata"].get("text").is_none(),
        "the text is in the file"
    );
    assert_eq!(released["metadata"]["read_back_digest"], json!(program));
    assert_eq!(
        released["metadata"]["written_to"],
        json!(out.to_str().unwrap())
    );
    let written = std::fs::read(&out).unwrap();
    assert_eq!(
        harness_core::Digest::of(&written).as_str(),
        program,
        "the file's SHA-256 is the result's program digest"
    );
    let text = String::from_utf8(written.clone()).unwrap();
    assert!(text.contains("M30"), "{text}");
    // No line of the program was in any job read before release.
    let lines: Vec<&str> = text.lines().filter(|line| line.len() > 8).collect();
    assert!(lines.len() > 10);
    for answer in &reads_before {
        let answer = answer.to_string();
        for line in &lines {
            assert!(!answer.contains(line), "{line} was read before release");
        }
    }

    // After release the program is readable through lsh and the gateway.
    let got = lsh.ok("acme", &["get-artifact", &program]);
    assert_eq!(
        STANDARD
            .decode(got["bytes_base64"].as_str().unwrap())
            .unwrap(),
        written
    );
    assert_eq!(got["media_type"], "text/plain");
    let got = mcp_artifact_as(&lsh, "reader", &program);
    assert_eq!(got["ok"], true, "{got:#}");
    assert_eq!(
        STANDARD
            .decode(got["metadata"]["bytes_base64"].as_str().unwrap())
            .unwrap(),
        written
    );

    // The released sheet: stored, with the release in its header.
    let sheet = lsh.ok("acme", &["job", "setup-sheet", &result]);
    assert_eq!(sheet["metadata"]["released"], true);
    let gate = lsh.ok("acme", &["job", "gate", &result]);
    assert_eq!(gate["metadata"]["released"], true);
    let release = &gate["metadata"]["releases"][0];
    assert_eq!(sheet["metadata"]["sheet_digest"], release["sheet"]);
    assert_eq!(released["metadata"]["sheet"], release["sheet"]);
    let header = &sheet["metadata"]["sheet"]["header"];
    assert_eq!(row(header, "Released by"), "mario");
    assert_eq!(
        row(header, "Approved by")
            .as_str()
            .map(|v| v.starts_with("mario (")),
        Some(true)
    );
    assert_eq!(row(header, "Released at"), &release["at"]);
    let stored = lsh.ok(
        "acme",
        &["get-artifact", release["sheet"].as_str().unwrap()],
    );
    let stored: Value = serde_json::from_slice(
        &STANDARD
            .decode(stored["bytes_base64"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stored, sheet["metadata"]["sheet"]);
    let listed = lsh.ok("acme", &["job", "list"]);
    assert_eq!(listed["metadata"]["jobs"][0]["state"], "released");

    // verify re-derives the release, posting the stored plan again.
    let verified = lsh.ok("acme", &["verify"]);
    assert_eq!(verified["jobs"]["releases"].as_array().unwrap().len(), 1);
    lsh.ok("shop", &["verify"]);

    // The fixture that fails the gate: a typed tool, with every other record
    // in place, is refused, and no file is left.
    let typed = import_and_run(&lsh, "job-face-plate-typed-tool.json");
    lsh.ok("acme", &["job", "approve", &typed]);
    let (code, gate) = lsh.run("acme", &["job", "gate", &typed]);
    assert_eq!(code, NOT_PASSED, "{gate:#}");
    assert_eq!(failed_conditions(&gate), [7]);
    let typed_out = lsh.root.path().join("typed.nc");
    export_refused(&lsh, &typed, &typed_out, "is typed in the manifest");
    assert!(!typed_out.exists());
    lsh.ok("acme", &["verify"]);
}
