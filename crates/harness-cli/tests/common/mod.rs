//! Helpers shared by the `lsh job` proofs: the fixtures, `lsh` run in a
//! fresh data folder, and the shop's tool library the job fixtures name.
//! Each is the one copy of a helper the job test files wrote out alike.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

pub mod editor;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn read_fixture(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(fixture(name)).unwrap()).unwrap()
}

/// `lsh` on a data folder of its own.
pub struct Lsh {
    pub root: tempfile::TempDir,
}

impl Lsh {
    pub fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    /// `lsh` in `tenant` as `actor`, reading the shop tenant `shop` when one
    /// is given. No worker or shop is taken from the environment.
    pub fn command(&self, tenant: &str, actor: &str, shop: Option<&str>) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .args(["--root", self.root.path().to_str().unwrap()])
            .args(["--tenant", tenant, "--actor", actor])
            .env_remove("LSH_DESIGN_WORKER")
            .env_remove("LSH_ASSEMBLY_WORKER")
            .env_remove("LSH_SHOP");
        if let Some(shop) = shop {
            command.args(["--shop", shop]);
        }
        command
    }

    /// Runs `lsh` as mario with the shop "shop": its exit code and its JSON.
    pub fn run(&self, tenant: &str, args: &[&str]) -> (i32, Value) {
        self.run_as(tenant, "mario", args)
    }

    pub fn run_as(&self, tenant: &str, actor: &str, args: &[&str]) -> (i32, Value) {
        let output = self
            .command(tenant, actor, Some("shop"))
            .args(args)
            .output()
            .unwrap();
        let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
        (output.status.code().unwrap(), value)
    }

    pub fn ok(&self, tenant: &str, args: &[&str]) -> Value {
        let (code, value) = self.run(tenant, args);
        assert_eq!(code, 0, "{args:?}: {value:#}");
        value
    }

    pub fn write(&self, name: &str, value: &Value) -> String {
        let path = self.root.path().join(name);
        std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

/// The shop records the job fixtures name, from `job-shop-records.json`.
pub fn shop(lsh: &Lsh) {
    shop_with_travel(lsh, [300, 200, 150]);
}

/// The same, with mill-1's travel in millimetres.
pub fn shop_with_travel(lsh: &Lsh, travel: [u32; 3]) {
    shop_with_machine(
        lsh,
        &json!({"name": "mill-1", "travel_mm": travel, "materials": ["6061-T6"],
                "tools": [{"diameter_mm": 10, "reach_mm": 30}]}),
        &json!({"changer": "automatic", "stations": 6, "spindle_interface": "BT30"}),
    );
}

/// The tool library from `job-shop-records.json` on a shop machine with
/// this profile and tool capacity.
pub fn shop_with_machine(lsh: &Lsh, profile: &Value, capacity: &Value) {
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

/// The shop the release fixtures need: its machine, tools, stock and
/// workholding.
pub fn shop_for_release(lsh: &Lsh) {
    let records = read_fixture("job-release-records.json");
    shop_with_machine(lsh, &records["machine_profile"], &records["capacity"]);
    for (what, list) in [
        ("declare-stock", &records["stock"]),
        ("declare-fixture", &records["fixtures"]),
    ] {
        for (id, spec) in list.as_object().unwrap() {
            let path = lsh.write(&format!("{id}.json"), spec);
            lsh.ok("shop", &["job", what, id, &path]);
        }
    }
}

/// A released-ready workspace: that shop, part "plate" with the STEP file
/// the release fixture names, its geometry inspected, and mario named in the
/// sourcing policy. Gives the revision.
pub fn release_workspace(lsh: &Lsh) -> String {
    shop_for_release(lsh);
    let revision = plate_revision(lsh, "6061-T6", &fixture("job-plate.step"), &[]);
    approvers(lsh, &["mario"]);
    lsh.ok("acme", &["inspect-geometry", &revision]);
    revision
}

/// Names the people who may act as named persons in acme.
pub fn approvers(lsh: &Lsh, people: &[&str]) {
    let mut policy = read_fixture("job-release-records.json")["policy"].clone();
    policy["approvers"] = json!(people);
    let policy = lsh.write("policy.json", &policy);
    lsh.ok("acme", &["offer", "policy", &policy]);
}

/// Part "plate" with one revision: `geometry` in that role, and each of
/// `others` in its own.
pub fn plate_revision(
    lsh: &Lsh,
    material: &str,
    geometry: &Path,
    others: &[(&str, &Path)],
) -> String {
    lsh.ok("acme", &["create-part", "plate", "Plate"]);
    let store = |path: &Path| {
        let mesh = path.extension().is_some_and(|found| found == "stl");
        let media_type = if mesh { "model/stl" } else { "model/step" };
        let args = [
            "add-artifact",
            path.to_str().unwrap(),
            "--media-type",
            media_type,
        ];
        lsh.ok("acme", &args)["artifacts"][0]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let mut args = vec!["create-revision".to_owned(), "plate".to_owned()];
    for (role, path) in std::iter::once(&("geometry", geometry)).chain(others) {
        args.extend(["--artifact".to_owned(), format!("{role}={}", store(path))]);
        if path.extension().is_some_and(|found| found == "stl") {
            args.extend(["--unit".to_owned(), format!("{role}=mm")]);
        }
    }
    for word in ["--material", material, "--quantity", "1"] {
        args.push(word.to_owned());
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    lsh.ok("acme", &args)["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The release fixture as job `id` for `revision`.
pub fn release_job(id: &str, revision: &str) -> Value {
    let mut file = read_fixture("job-face-plate-release.json");
    file["manifest"]["job_id"] = json!(id);
    file["manifest"]["revision"] = json!(revision);
    file
}

/// Imports a job file and runs it, whatever the run finds. Gives the result.
pub fn import_and_run_file(lsh: &Lsh, file: &Value) -> String {
    let path = lsh.write("job.json", file);
    lsh.ok("acme", &["job", "import", &path]);
    let job = file["manifest"]["job_id"].as_str().unwrap();
    let (_, run) = lsh.run("acme", &["job", "run", job]);
    assert_eq!(run["ok"], true, "{run:#}");
    run["metadata"]["result"].as_str().unwrap().to_owned()
}

/// Qualifies the machine as a person does: steps 2 and 3 are run from the
/// program saved for them. Every other condition of the gate must pass.
pub fn qualify_all(lsh: &Lsh, result: &str) {
    for step in ["1", "2", "3", "4"] {
        if matches!(step, "2" | "3") {
            let out = lsh.root.path().join(format!("step-{step}-only.nc"));
            let out = out.to_str().unwrap();
            let save = [
                "job",
                "qualification-export",
                result,
                "--step",
                step,
                "--out",
                out,
            ];
            lsh.ok("acme", &save);
        }
        record_step(lsh, result, step);
    }
}

/// The four steps as the hub recorded them before it asked for the program
/// steps 2 and 3 were run from. They still count, and need no other
/// condition of the gate to pass.
pub fn old_steps(lsh: &Lsh, result: &str) {
    use harness_core::event::{EventKind, FsEventLog};
    use harness_core::job::JobEvent;
    record_step(lsh, result, "1");
    let acme = harness_core::TenantId::parse("acme").unwrap();
    let state = harness_core::Hub::open(lsh.root.path())
        .state(&acme)
        .unwrap();
    let first = state.jobs.qualifications.last().unwrap();
    for step in [2, 3] {
        let record = JobEvent::JobQualificationRecorded {
            result: first.result.clone(),
            key: first.key.clone(),
            step,
            evidence: first.evidence.clone(),
            note: None,
            export: None,
        };
        FsEventLog::new(lsh.root.path())
            .append(&acme, &first.by, first.at_ms, EventKind::Job { record })
            .unwrap();
    }
    record_step(lsh, result, "4");
}

/// Records one step with an evidence file of its own.
fn record_step(lsh: &Lsh, result: &str, step: &str) {
    let path = lsh.write(&format!("step-{step}.json"), &json!({ "step": step }));
    let args = ["add-artifact", &path, "--media-type", "application/json"];
    let added = lsh.ok("acme", &args);
    let evidence = added["artifacts"][0].as_str().unwrap();
    let args = [
        "job",
        "qualify",
        result,
        "--step",
        step,
        "--evidence",
        evidence,
    ];
    lsh.ok("acme", &args);
}

/// The gate's answer for a result, passed or not.
pub fn gate(lsh: &Lsh, result: &str) -> Value {
    let (_, answer) = lsh.run("acme", &["job", "gate", result]);
    assert_eq!(answer["ok"], true, "{answer:#}");
    answer["metadata"].clone()
}

/// What the gate says is still needed, one line per failure.
pub fn needed(gate: &Value) -> Vec<String> {
    gate["needed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap().to_owned())
        .collect()
}

/// Requires the gate to refuse `result` with exactly one failure, whose line
/// holds `needle`, and export to refuse it with the same line.
pub fn refused_for(lsh: &Lsh, result: &str, needle: &str) {
    let lines = needed(&gate(lsh, result));
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(lines[0].contains(needle), "{needle:?} not in {lines:#?}");
    let out = lsh.root.path().join("refused.nc");
    let args = ["job", "export", result, "--out", out.to_str().unwrap()];
    let (code, refusal) = lsh.run("acme", &args);
    assert_eq!(code, 1, "{refusal:#}");
    assert_eq!(refusal["findings"], json!(lines));
    assert!(!out.exists());
}

/// Exports a result whose gate passes, and gives the program and the
/// released setup sheet.
pub fn release(lsh: &Lsh, result: &str) -> (String, Value) {
    let lines = needed(&gate(lsh, result));
    assert!(lines.is_empty(), "{lines:#?}");
    let out = lsh.root.path().join("released.nc");
    lsh.ok(
        "acme",
        &["job", "export", result, "--out", out.to_str().unwrap()],
    );
    let sheet = lsh.ok("acme", &["job", "setup-sheet", result]);
    assert_eq!(sheet["metadata"]["released"], true);
    (
        std::fs::read_to_string(out).unwrap(),
        sheet["metadata"]["sheet"].clone(),
    )
}
