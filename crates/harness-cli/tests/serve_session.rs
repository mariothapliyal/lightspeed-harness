#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use harness_core::{ActorId, Command as CoreCommand, Context, Hub, PartId, Role, TenantId};
use serde_json::{json, Value};

fn lsh(root: &Path, tenant: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
    command
        .arg("--root")
        .arg(root)
        .args(["--tenant", tenant, "--actor", "tester"])
        .env_remove("LSH_DESIGN_WORKER")
        .env_remove("LSH_ASSEMBLY_WORKER");
    command
}

fn send(stdin: &mut impl Write, stdout: &mut impl BufRead, request: &Value) -> Value {
    writeln!(stdin, "{request}").unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    let read = stdout.read_line(&mut line).unwrap();
    assert!(read > 0, "unexpected EOF from lsh serve-session");
    serde_json::from_str(&line).unwrap()
}

#[test]
fn hub_with_state_borrows_live_state_without_cloning() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let tenant = TenantId::parse("acme").unwrap();
    let ctx = Context {
        tenant: tenant.clone(),
        actor: ActorId::parse("tester").unwrap(),
        role: Role::Staff,
        run: None,
    };

    let initial_parts = hub
        .with_state(&tenant, |state| Ok(state.parts.len()))
        .unwrap();
    assert_eq!(initial_parts, 0);

    let created = hub.execute(
        &ctx,
        CoreCommand::CreatePart {
            part: PartId::parse("p1").unwrap(),
            name: "Bracket".to_owned(),
        },
    );
    assert!(created.ok, "{created:?}");

    let name = hub
        .with_state(&tenant, |state| {
            Ok(state
                .parts
                .get(&PartId::parse("p1").unwrap())
                .map(|part| part.name.clone()))
        })
        .unwrap();
    assert_eq!(name.as_deref(), Some("Bracket"));
}

#[test]
fn serve_session_handles_scoped_queries_links_errors_and_eof() {
    let dir = tempfile::tempdir().unwrap();
    let spec_path = dir.path().join("spec.json");
    std::fs::write(
        &spec_path,
        json!({
            "title": "Pocket clearing",
            "hypothesis": "Adaptive is faster.",
            "subject": "strategy",
            "conditions": {"material": "6061-t6"},
            "metrics": {"cycle_time_s": {"unit": "s", "better": "lower"}},
            "arms": {"offset": {"strategy": "offset"}, "adaptive": {"strategy": "adaptive"}},
            "baseline": "offset",
            "criterion": {
                "primary": "cycle_time_s",
                "min_improvement_percent": 10,
                "min_trials": 3,
                "max_failed_trials": 0,
                "limits": [],
                "evidence": "simulated"
            }
        })
        .to_string(),
    )
    .unwrap();
    let proc_path = dir.path().join("procedure.json");
    std::fs::write(
        &proc_path,
        json!({
            "name": "run-experiment",
            "parent": null,
            "steps": [{"id": "open", "title": "Open", "expects": ["research.open_experiment"], "required": true}]
        })
        .to_string(),
    )
    .unwrap();
    let env_path = dir.path().join("env.json");
    std::fs::write(&env_path, json!({"tools": {"test": "1"}}).to_string()).unwrap();
    let geom_path = dir.path().join("part.step");
    std::fs::write(&geom_path, b"ISO-10303-21;\nEND-ISO-10303-21;\n").unwrap();

    let mut child = lsh(dir.path(), "acme")
        .arg("serve-session")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // 1. Missing experiment returns null.
    let missing = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["research", "show", "--", "e1"]}),
    );
    assert_eq!(missing["exit_code"], 0);
    assert_eq!(missing["result"], Value::Null);

    // 2. Register procedure, start run, open attempt, and run a linked command.
    let reg = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["run", "procedure", proc_path.to_str().unwrap()]}),
    );
    assert_eq!(reg["exit_code"], 0);
    let procedure_digest = reg["result"]["metadata"]["procedure"]
        .as_str()
        .unwrap()
        .to_owned();

    let started = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["run", "start", format!("--procedure={procedure_digest}"), format!("--env={}", env_path.display()), "--", "r1"]}),
    );
    assert_eq!(started["exit_code"], 0);

    let attempt = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["run", "attempt", "--", "r1", "open"]}),
    );
    assert_eq!(attempt["exit_code"], 0);

    let opened = send(
        &mut stdin,
        &mut stdout,
        &json!({
            "args": ["research", "open", "--", "e1", spec_path.to_str().unwrap()],
            "link": "r1/open/1"
        }),
    );
    assert_eq!(opened["exit_code"], 0);
    assert_eq!(opened["result"]["ok"], true);

    // 3. `research show` returns the opened experiment.
    let shown = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["research", "show", "--", "e1"]}),
    );
    assert_eq!(shown["exit_code"], 0);
    assert_eq!(shown["result"]["spec"]["title"], "Pocket clearing");

    // 4. `run ledger-snapshot` returns run finished flags and registered procedures.
    let snapshot = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["run", "ledger-snapshot"]}),
    );
    assert_eq!(snapshot["exit_code"], 0);
    assert_eq!(snapshot["result"]["runs"]["r1"]["finished"], false);
    assert_eq!(
        snapshot["result"]["procedures"][&procedure_digest]["name"],
        "run-experiment"
    );

    // 5. `product sourcing-policy` returns null when unset.
    let policy = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["product", "sourcing-policy"]}),
    );
    assert_eq!(policy["exit_code"], 0);
    assert_eq!(policy["result"], Value::Null);

    // 6. `revision pmi-context` returns target revision and only that part's requirements & questions.
    assert_eq!(
        send(
            &mut stdin,
            &mut stdout,
            &json!({"args": ["create-part", "--", "p1", "Plate"]})
        )["exit_code"],
        0
    );
    assert_eq!(
        send(
            &mut stdin,
            &mut stdout,
            &json!({"args": ["create-part", "--", "p2", "Other"]})
        )["exit_code"],
        0
    );
    let art = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["add-artifact", "--media-type=model/step", "--", geom_path.to_str().unwrap()]}),
    );
    let digest = art["result"]["artifacts"][0].as_str().unwrap().to_owned();
    let rev = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["create-revision", format!("--artifact=geometry={digest}"), "--", "p1"]}),
    );
    let rev_digest = rev["result"]["metadata"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();

    assert_eq!(
        send(
            &mut stdin,
            &mut stdout,
            &json!({"args": ["raise-question", "--said", "spec", "--", "p1", "Q1"]})
        )["exit_code"],
        0
    );
    assert_eq!(
        send(
            &mut stdin,
            &mut stdout,
            &json!({"args": ["raise-question", "--said", "spec", "--", "p2", "Q2"]})
        )["exit_code"],
        0
    );

    let pmi = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["revision", "pmi-context", "--", &rev_digest]}),
    );
    assert_eq!(pmi["exit_code"], 0);
    assert_eq!(pmi["result"]["revision"]["part"], "p1");
    let questions = pmi["result"]["questions"].as_object().unwrap();
    assert_eq!(questions.len(), 1);
    assert_eq!(questions.values().next().unwrap()["content"]["part"], "p1");

    // Missing revision digest returns null.
    let missing_rev = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["revision", "pmi-context", "--", "0".repeat(64)]}),
    );
    assert_eq!(missing_rev["exit_code"], 0);
    assert_eq!(missing_rev["result"], Value::Null);

    // 7. Link on read-only query is refused; usage error returns exit_code 2 and keeps session alive.
    let linked_query = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["research", "show", "--", "e1"], "link": "r1/open/1"}),
    );
    assert_eq!(linked_query["exit_code"], 1);
    assert_eq!(linked_query["result"]["ok"], false);

    let bad_usage = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["research", "no-such-command"]}),
    );
    assert_eq!(bad_usage["exit_code"], 2);
    assert!(bad_usage["error"].as_str().is_some());

    // Session is still alive after errors.
    let still_alive = send(
        &mut stdin,
        &mut stdout,
        &json!({"args": ["research", "show", "--", "e1"]}),
    );
    assert_eq!(still_alive["exit_code"], 0);
    assert_eq!(still_alive["result"]["spec"]["title"], "Pocket clearing");

    // 8. Closing stdin exits cleanly with code 0.
    drop(stdin);
    let status = child.wait().unwrap();
    assert!(
        status.success(),
        "serve-session should exit 0 on EOF: {status:?}"
    );
}

#[test]
fn serve_session_reports_invalid_tenant_as_structured_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let output = lsh(dir.path(), "Not A Tenant")
        .arg("serve-session")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["exit_code"], 1);
    assert_eq!(response["result"]["ok"], false);
}
