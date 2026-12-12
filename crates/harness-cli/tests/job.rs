//! `lsh job` end to end (docs/21-jobs-and-setup-sheets.md, step A1): the
//! shop's tool library, a part revision, the sample job files imported and
//! run on the real engine, a recheck, a stored report read back through
//! `serve-mcp`, and `lsh verify` at the end.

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
    fn command(&self, tenant: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .args(["--root", self.root.path().to_str().unwrap()])
            .args(["--tenant", tenant, "--actor", "mario", "--shop", "shop"])
            .env_remove("LSH_DESIGN_WORKER")
            .env_remove("LSH_ASSEMBLY_WORKER");
        command
    }

    fn run(&self, tenant: &str, args: &[&str]) -> (i32, Value) {
        let output = self.command(tenant).args(args).output().unwrap();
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
    let records = read_fixture("job-shop-records.json");
    let profile = lsh.write(
        "mill.json",
        &json!({"name": "mill-1", "travel_mm": [300, 200, 150], "materials": ["6061-T6"],
                "tools": [{"diameter_mm": 10, "reach_mm": 30}]}),
    );
    let capacity = lsh.write(
        "capacity.json",
        &json!({"changer": "automatic", "stations": 6, "spindle_interface": "BT30"}),
    );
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
    let mut mcp = lsh
        .command("acme")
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
