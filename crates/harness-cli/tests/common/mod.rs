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
