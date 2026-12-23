#![allow(clippy::unwrap_used, clippy::expect_used)]
//! `lsh commands` and its checked-in copy, `schema/commands.json`.
//!
//! When this fails after a change to an `lsh` command, flag or gateway tool,
//! rewrite the copy with `LSH_BLESS=1 cargo test -p harness-cli --test commands`
//! and commit it.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

fn catalogue() -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .arg("commands")
        // It must answer with no data folder, tenant or actor.
        .env_remove("LSH_ROOT")
        .env_remove("LSH_TENANT")
        .env_remove("LSH_ACTOR")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn snapshot_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schema/commands.json")
}

#[test]
fn the_checked_in_catalogue_matches_lsh() {
    let live = catalogue();
    let path = snapshot_path();
    if std::env::var_os("LSH_BLESS").is_some_and(|value| value == "1") {
        let mut text = serde_json::to_string_pretty(&live).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        return;
    }
    let stored: Value = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    assert!(
        stored == live,
        "schema/commands.json is stale: an lsh command, flag, hub command or gateway tool changed. \
         Rewrite it with `LSH_BLESS=1 cargo test -p harness-cli --test commands`, read the diff, and commit it."
    );
}

#[test]
fn every_gateway_tool_runs_a_hub_command_that_exists() {
    let live = catalogue();
    let hub: BTreeSet<&str> = live["hub"]["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    let tools = live["gateway"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    let mut names = BTreeSet::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert!(names.insert(name), "tool {name} is listed twice");
        assert!(
            tool["input_schema"].is_object(),
            "tool {name} has no input schema"
        );
        if let Some(command) = tool["hub_command"].as_str() {
            assert!(
                hub.contains(command),
                "tool {name} runs {command}, which the hub does not know"
            );
        }
    }
}

#[test]
fn every_lsh_command_is_listed_with_its_flags() {
    let live = catalogue();
    let commands = live["lsh"]["commands"].as_array().unwrap();
    let find = |name: &str| {
        commands
            .iter()
            .find(|command| command["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not listed"))
    };
    let job = find("job");
    let export = job["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "export")
        .unwrap();
    let flags: Vec<&str> = export["arguments"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arg| arg["flag"].as_str())
        .collect();
    assert!(flags.contains(&"--out"), "{flags:?}");
    find("commands");
    let globals: Vec<&str> = live["lsh"]["global_flags"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arg| arg["flag"].as_str())
        .collect();
    for flag in ["--root", "--tenant", "--actor", "--shop"] {
        assert!(globals.contains(&flag), "{globals:?}");
    }
}
