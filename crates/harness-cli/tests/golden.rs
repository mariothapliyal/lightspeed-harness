//! `lsh verify` on the golden workspace an earlier release wrote
//! (`crates/harness-core/tests/fixtures/golden-v1`), and new commands on it.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn lsh(root: &Path, tenant: &str, args: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .arg("--root")
        .arg(root)
        .args(["--tenant", tenant, "--actor", "mario", "--shop", "shop"])
        .env_remove("LSH_DESIGN_WORKER")
        .env_remove("LSH_ASSEMBLY_WORKER")
        .args(args)
        .output()
        .unwrap();
    let value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    (output.status.code().unwrap(), value)
}

#[test]
fn lsh_verify_passes_on_the_golden_workspace_and_new_commands_follow_it() {
    let dir = tempfile::tempdir().unwrap();
    let golden =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../harness-core/tests/fixtures/golden-v1");
    copy_dir(&golden, dir.path());
    let root = dir.path();
    for (tenant, seq) in [("acme", 67), ("shop", 17)] {
        let (code, verified) = lsh(root, tenant, &["verify"]);
        assert_eq!(code, 0, "{verified:#}");
        assert_eq!(verified["seq"], seq);
    }
    let (code, jobs) = lsh(root, "acme", &["job", "list"]);
    assert_eq!(code, 0, "{jobs:#}");
    let (code, queue) = lsh(root, "shop", &["order", "queue"]);
    assert_eq!(code, 0, "{queue:#}");
    assert_eq!(queue["metadata"]["entries"].as_array().unwrap().len(), 1);
    let (code, made) = lsh(root, "acme", &["create-part", "bracket", "Bracket"]);
    assert_eq!(code, 0, "{made:#}");
    assert_eq!(made["metadata"]["event_seq"], 68);
    for tenant in ["acme", "shop"] {
        let (code, verified) = lsh(root, tenant, &["verify"]);
        assert_eq!(code, 0, "{verified:#}");
    }
}
