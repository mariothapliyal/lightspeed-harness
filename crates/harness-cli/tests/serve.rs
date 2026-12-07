#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn lsh(root: &Path, tenant: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
    command
        .arg("--root")
        .arg(root)
        .args(["--tenant", tenant, "--actor", "tester"]);
    command
}

#[test]
fn staff_cli_declares_a_profile_that_serve_mcp_reads() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mill.json");
    std::fs::write(
        &file,
        json!({
            "name": "mill", "travel_mm": [100, 100, 100], "materials": ["6061-T6"],
            "tools": [{"diameter_mm": 10, "reach_mm": 20}],
        })
        .to_string(),
    )
    .unwrap();
    let declared = lsh(dir.path(), "shop")
        .env("LSH_SHOP", "shop")
        .arg("declare-machine-profile")
        .arg(file)
        .output()
        .unwrap();
    assert!(declared.status.success(), "{declared:?}");
    let result: Value = serde_json::from_slice(&declared.stdout).unwrap();
    assert_eq!(result["ok"], true);

    let mut mcp = lsh(dir.path(), "buyer")
        .args(["serve-mcp", "--shop", "shop"])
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
        writeln!(input, "{}", json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "capabilities.get"}})).unwrap();
    }
    let output = mcp.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let responses: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[1]["id"], 2);
    let result: Value = serde_json::from_str(
        responses[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result["metadata"]["profiles"][0]["name"], "mill");
}

/// The tool names `lsh serve-mcp` lists, with and without `--staff`.
fn listed_tools(root: &Path, staff: bool) -> Vec<String> {
    let mut command = lsh(root, "lightspeed");
    command.arg("serve-mcp");
    if staff {
        command.arg("--staff");
    }
    let mut mcp = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = mcp.stdin.take().unwrap();
        writeln!(
            input,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
        )
        .unwrap();
    }
    let output = mcp.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn serve_mcp_lists_product_tools_only_with_staff() {
    let dir = tempfile::tempdir().unwrap();
    let customer = listed_tools(dir.path(), false);
    let staff = listed_tools(dir.path(), true);
    assert!(customer.contains(&"part.create".to_owned()));
    assert!(!customer.contains(&"product.create".to_owned()));
    assert!(staff.contains(&"product.create".to_owned()));
    assert_eq!(&staff[..customer.len()], &customer[..]);
}

#[test]
fn serve_http_refuses_an_unsandboxed_design_worker_for_more_than_one_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let declaration = dir.path().join("worker.json");
    std::fs::write(
        &declaration,
        json!({
            "name": "stand-in",
            "version": "1",
            "command": ["/bin/true"],
            "sandbox": "none",
            "timeout_seconds": 5
        })
        .to_string(),
    )
    .unwrap();
    let credentials = dir.path().join("credentials.json");
    std::fs::write(
        &credentials,
        json!({
            "token-a": {"tenant": "shop-a", "actor": "alice", "role": "staff"},
            "token-b": {"tenant": "shop-b", "actor": "bob", "role": "staff"}
        })
        .to_string(),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .arg("--root")
        .arg(dir.path().join("root"))
        .arg("--design-worker")
        .arg(&declaration)
        .args(["serve-http", "--bind", "127.0.0.1:0", "--credentials"])
        .arg(&credentials)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A server that started would never exit, so wait a bounded time.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            child.kill().unwrap();
            panic!("serve-http started with an unsandboxed design worker and two tenants");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("more than one tenant"), "{text}");
}
