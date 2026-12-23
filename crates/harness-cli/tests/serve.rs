#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn lsh(root: &Path, tenant: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
    command
        .arg("--root")
        .arg(root)
        .args(["--tenant", tenant, "--actor", "tester"])
        // serve-mcp loads both workers: none is taken from the environment.
        .env_remove("LSH_DESIGN_WORKER")
        .env_remove("LSH_ASSEMBLY_WORKER");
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
fn scoped_design_mcp_lists_only_design_tools_and_rejects_out_of_scope_calls() {
    let dir = tempfile::tempdir().unwrap();
    let revision = "a".repeat(64);
    let request = "b".repeat(64);
    let scoped = [
        "serve-mcp",
        "--staff",
        "--design-part",
        "plate",
        "--design-revision",
        &revision,
        "--design-request",
        &request,
    ];
    let incomplete = lsh(dir.path(), "review")
        .args(&scoped[..6])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!incomplete.status.success());

    let mut child = lsh(dir.path(), "review")
        .args(scoped)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        let mut send = |id, method, params| {
            writeln!(
                input,
                "{}",
                json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
            )
            .unwrap();
        };
        send(1, "tools/list", json!({}));
        send(2, "resources/list", json!({}));
        for (id, (name, args)) in [
            ("design.submit", json!({})),
            ("design.adopt", json!({"proposal": request})),
            ("design.decline", json!({"proposal": request})),
            (
                "design.context",
                json!({"part": "unrelated", "revision": revision}),
            ),
            ("design.context", json!({"part": "plate"})),
            ("design.preflight", json!({"base": request, "source": {}})),
            (
                "design.propose",
                json!({"part": "plate", "base": revision, "source": {}}),
            ),
            (
                "design.propose",
                json!({"part": "plate", "base": revision, "request_id": revision}),
            ),
            (
                "design.request",
                json!({"part": "plate", "revision": request, "goal": "Edit"}),
            ),
            (
                "design.request",
                json!({"part": "plate", "revision": revision, "goal": "An unrelated request"}),
            ),
            ("design.changes", json!({"after_seq": 0})),
        ]
        .into_iter()
        .enumerate()
        {
            send(
                id + 3,
                "tools/call",
                json!({"name": name, "arguments": args}),
            );
        }
        send(
            14,
            "tools/call",
            json!({"name": "design.changes", "arguments": {"part": "plate", "after_seq": 0}}),
        );
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let responses: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let mut tools: Vec<&str> = responses[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    tools.sort_unstable();
    assert_eq!(
        tools,
        [
            "design.changes",
            "design.context",
            "design.preflight",
            "design.propose"
        ]
    );
    assert_eq!(responses[1]["error"]["code"], -32601);
    for response in &responses[2..13] {
        assert_eq!(
            response["error"]["message"],
            "Tool or arguments are outside the pinned Design request"
        );
    }
    assert_eq!(responses[13]["result"]["structuredContent"]["ok"], true);
}

#[test]
fn workspace_design_mcp_follows_open_revisions_without_restarting() {
    let dir = tempfile::tempdir().unwrap();
    let active = dir.path().join("active.json");
    let mut child = lsh(dir.path(), "review")
        .args(["serve-mcp", "--staff", "--design-active"])
        .arg(&active)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut request = |method, params| {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})
        )
        .unwrap();
        let mut reply = String::new();
        output.read_line(&mut reply).unwrap();
        serde_json::from_str::<Value>(&reply).unwrap()
    };
    let call = |name, arguments| json!({"name": name, "arguments": arguments});
    let init = request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}
        }),
    );
    let prompts = request("prompts/list", json!({}));
    assert_eq!(prompts["result"]["prompts"].as_array().unwrap().len(), 1);
    assert_eq!(prompts["result"]["prompts"][0]["name"], "design.autonomous");
    let guidance = request("prompts/get", json!({"name": "design.autonomous"}));
    let instructions = guidance["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert_eq!(init["result"]["instructions"], instructions);
    assert!(instructions.contains("Never ask the user clarifying questions."));
    assert!(instructions.contains("the assumptions you made and the choices left open"));
    assert_eq!(
        request("prompts/get", json!({"name": "fix_dfm_blockers"}))["error"]["code"],
        -32602
    );
    let tools = request("tools/list", json!({}));
    let names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for name in [
        "design.active",
        "design.context",
        "design.preflight",
        "design.propose",
        "design.changes",
    ] {
        assert!(names.contains(&name));
    }
    assert_eq!(names.len(), 5);
    assert_eq!(
        request("tools/call", call("design.active", json!({})))["result"]["structuredContent"]
            ["targets"],
        json!([])
    );
    let old = "a".repeat(64);
    let new = "b".repeat(64);
    let implicit_context = || call("design.context", json!({"part": "plate"}));
    let implicit_changes = || call("design.changes", json!({"after_seq": 0}));
    let context = |revision: &str| {
        call(
            "design.context",
            json!({"part": "plate", "revision": revision}),
        )
    };
    for revision in [&old, &new] {
        let targets = json!([{"part": "plate", "revision": revision}]);
        std::fs::write(&active, targets.to_string()).unwrap();
        let discovered = request("tools/call", call("design.active", json!({})));
        assert_eq!(
            discovered["result"]["structuredContent"]["targets"],
            targets
        );
        let read = request("tools/call", context(revision));
        // The scope lets the call reach the hub; the empty workspace has no such part.
        assert_eq!(read["result"]["isError"], true, "{read}");
        assert_eq!(request("tools/call", implicit_context()), read);
        assert_eq!(
            request("tools/call", implicit_changes()),
            request(
                "tools/call",
                call("design.changes", json!({"part": "plate", "after_seq": 0}))
            )
        );
    }
    assert_eq!(
        request("tools/call", call("design.changes", json!({"after_seq": 1})))["error"]["message"],
        "Continuing design.changes requires the same explicit part as the initial read. Start at after_seq 0 for another part."
    );
    let continued = request(
        "tools/call",
        call("design.changes", json!({"part": "plate", "after_seq": 1})),
    );
    assert_eq!(continued["error"]["code"], -32602);
    for restricted in [
        context(&old),
        call("design.submit", json!({})),
        call("design.adopt", json!({"proposal": new})),
        call("design.decline", json!({"proposal": new})),
    ] {
        assert_eq!(request("tools/call", restricted)["error"]["code"], -32602);
    }
    std::fs::write(
        &active,
        json!([
            {"part": "plate", "revision": new},
            {"part": "other", "revision": old}
        ])
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        request("tools/call", implicit_context()),
        request("tools/call", context(&new))
    );
    assert_eq!(
        request("tools/call", implicit_changes())["error"]["code"],
        -32602
    );
    std::fs::write(
        &active,
        json!([
            {"part": "plate", "revision": new},
            {"part": "plate", "revision": old}
        ])
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        request("tools/call", implicit_context())["error"]["code"],
        -32602
    );
    assert_eq!(
        request("tools/call", implicit_changes())["result"]["isError"],
        false
    );
    std::fs::write(&active, "not JSON").unwrap();
    assert_eq!(
        request("tools/call", context(&new))["error"]["code"],
        -32602
    );
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn workspace_design_changes_refuses_a_cursor_from_another_part() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str]| {
        let result = lsh(root, "review").args(args).output().unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let active = root.join("active.json");
    let artifact = root.join("notes.txt");
    std::fs::write(&artifact, "Design revision notes").unwrap();
    let added = run(&[
        "add-artifact",
        artifact.to_str().unwrap(),
        "--media-type",
        "text/plain",
    ]);
    let artifact = format!("notes={}", added["artifacts"][0].as_str().unwrap());
    for n in 0..7 {
        run(&["create-part", &format!("unrelated-{n}"), "Unrelated"]);
    }
    let mut targets = Vec::new();
    for part in ["plate", "lid"] {
        run(&["create-part", part, part]);
        let revision = run(&["create-revision", part, "--artifact", &artifact]);
        targets.push(json!({"part": part, "revision": revision["metadata"]["revision"]}));
    }
    std::fs::write(&active, json!(targets).to_string()).unwrap();
    let mut child = lsh(root, "review")
        .args(["serve-mcp", "--staff", "--design-active"])
        .arg(&active)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut read = |arguments| {
        writeln!(
            input,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "design.changes", "arguments": arguments}
            })
        )
        .unwrap();
        let mut reply = String::new();
        output.read_line(&mut reply).unwrap();
        serde_json::from_str::<Value>(&reply).unwrap()
    };
    let plate = read(json!({"part": "plate", "after_seq": 0}));
    let metadata = &plate["result"]["structuredContent"]["metadata"];
    assert_eq!(metadata["next_seq"], 12);
    let lid = read(json!({"part": "lid", "after_seq": 0}));
    assert_eq!(
        lid["result"]["structuredContent"]["metadata"]["changes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let legacy = read(json!({"part": "lid", "after_seq": metadata["next_seq"]}));
    assert_eq!(legacy["error"]["code"], -32602, "{legacy:#}");
    assert!(legacy["error"]["message"]
        .as_str()
        .unwrap()
        .contains("next_cursor"));

    let cursor = &metadata["next_cursor"];
    assert!(cursor.is_string());
    let no_part = read(json!({"cursor": cursor}));
    assert_eq!(no_part["error"]["code"], -32602, "{no_part:#}");
    let other_part = read(json!({"part": "lid", "cursor": cursor}));
    assert_eq!(other_part["result"]["isError"], true, "{other_part:#}");
    assert!(other_part["result"]["structuredContent"]["summary"]
        .as_str()
        .unwrap()
        .contains("part filter"));
    let resumed = read(json!({"part": "plate", "cursor": cursor}));
    assert_eq!(resumed["result"]["isError"], false, "{resumed:#}");
    assert_eq!(
        resumed["result"]["structuredContent"]["metadata"]["changes"],
        json!([])
    );
    drop(input);
    assert!(child.wait().unwrap().success());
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

/// The shop is not a customer tenant: one customer with --shop and an
/// unsandboxed design worker is still a one-tenant server. It starts only
/// when told that an unsandboxed worker is meant (for local development);
/// without that, it is refused.
#[test]
fn serve_http_with_one_customer_and_a_shop_starts_with_an_unsandboxed_design_worker() {
    use std::io::{BufRead, BufReader};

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
        r#"{"buyer-tok":{"tenant":"buyer","actor":"agent"}}"#,
    )
    .unwrap();
    let serve = |extra: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .arg("--root")
            .arg(dir.path().join("root"))
            .arg("--design-worker")
            .arg(&declaration)
            .args([
                "serve-http",
                "--shop",
                "shop",
                "--bind",
                "127.0.0.1:0",
                "--credentials",
            ])
            .arg(&credentials)
            .args(extra);
        command
    };
    let mut refused = serve(&[])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A server that started would never exit, so wait a bounded time.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while refused.try_wait().unwrap().is_none() {
        if std::time::Instant::now() > deadline {
            refused.kill().unwrap();
            panic!("serve-http started with an unsandboxed design worker");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let refused = refused.wait_with_output().unwrap();
    assert!(!refused.status.success());
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains("--allow-unsandboxed-workers"), "{said}");
    let mut child = serve(&["--allow-unsandboxed-workers"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut first_line = String::new();
    stderr.read_line(&mut first_line).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        first_line.starts_with("Listening on http://"),
        "{first_line}"
    );
}

#[test]
fn serve_http_logs_bound_address_serves_tools_and_refuses_shop_tokens() {
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpStream;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("mill.json");
    std::fs::write(
        &profile,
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
        .arg(profile)
        .output()
        .unwrap();
    assert!(declared.status.success(), "{declared:?}");

    // Credentials targeting the shop tenant must be refused at startup.
    let bad_creds = dir.path().join("bad-creds.json");
    std::fs::write(
        &bad_creds,
        r#"{"tok":{"tenant":"shop","actor":"attacker"}}"#,
    )
    .unwrap();
    let refused = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .arg("--root")
        .arg(dir.path())
        .args([
            "serve-http",
            "--shop",
            "shop",
            "--bind",
            "127.0.0.1:0",
            "--credentials",
        ])
        .arg(&bad_creds)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let refused_err = String::from_utf8(refused.stderr).unwrap();
    assert!(refused_err.contains("shop"), "{refused_err}");

    let creds = dir.path().join("creds.json");
    std::fs::write(
        &creds,
        r#"{"buyer-tok":{"tenant":"buyer","actor":"agent"}}"#,
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_lsh"))
        .arg("--root")
        .arg(dir.path())
        .args([
            "serve-http",
            "--shop",
            "shop",
            "--bind",
            "127.0.0.1:0",
            "--credentials",
        ])
        .arg(&creds)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut ready_line = String::new();
    stderr.read_line(&mut ready_line).unwrap();
    let address = ready_line
        .trim()
        .strip_prefix("Listening on http://")
        .unwrap()
        .to_owned();

    let mut stream = TcpStream::connect(&address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "POST /v1/tools/capabilities.get HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer buyer-tok\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    )
    .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let _ = child.kill();
    let _ = child.wait();

    assert!(raw.starts_with("HTTP/1.1 200 OK\r\n"), "{raw}");
    let (_, body) = raw.split_once("\r\n\r\n").unwrap();
    let parsed: Value = serde_json::from_str(body).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["metadata"]["profiles"][0]["name"], "mill");
}
