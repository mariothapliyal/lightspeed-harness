//! The typed run ledger exposed through the `lsh` binary.

#![allow(clippy::unwrap_used)]

use std::process::Command;

use harness_core::Digest;
use serde_json::{json, Value};

struct Lsh {
    root: tempfile::TempDir,
}

impl Lsh {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> String {
        let path = self.root.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().into()
    }

    fn run(&self, tenant: &str, args: &[&str]) -> (i32, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .args([
                "--root",
                self.root.path().to_str().unwrap(),
                "--tenant",
                tenant,
                "--actor",
                "mario",
            ])
            .args(args)
            .output()
            .unwrap();
        (
            output.status.code().unwrap(),
            serde_json::from_slice(&output.stdout).unwrap_or(Value::Null),
        )
    }

    fn ok(&self, tenant: &str, args: &[&str]) -> Value {
        let (code, value) = self.run(tenant, args);
        assert_eq!(code, 0, "{args:?}: {value:#}");
        assert_ne!(value, Value::Null, "{args:?}");
        value
    }

    fn procedure(&self, tenant: &str, name: &str) -> String {
        let file = self.file(&format!("{name}.json"), json!({
            "name": name, "parent": null,
            "steps": [{ "id": "upload", "title": "Upload", "expects": ["add_artifact"], "required": true }]
        }).to_string());
        self.ok(tenant, &["run", "procedure", &file])["metadata"]["procedure"]
            .as_str()
            .unwrap()
            .into()
    }

    fn start(&self, tenant: &str, run: &str, procedure: &str, env: &str) {
        self.ok(
            tenant,
            &["run", "start", run, "--procedure", procedure, "--env", env],
        );
    }
}

#[test]
fn start_can_resume_an_existing_run_but_refuses_an_unknown_parent() {
    let lsh = Lsh::new();
    let tenant = "acme";
    let procedure = lsh.procedure(tenant, "demo");
    let env = lsh.file("env.json", "{}");
    lsh.start(tenant, "prior", &procedure, &env);
    lsh.ok(tenant, &["run", "finish", "prior"]);

    let before = lsh.ok(tenant, &["state"]);
    let (code, refusal) = lsh.run(
        tenant,
        &[
            "run",
            "start",
            "next",
            "--procedure",
            &procedure,
            "--env",
            &env,
            "--resumes",
            "missing",
        ],
    );
    assert_eq!(code, 1, "{refusal:#}");
    assert!(refusal["summary"].as_str().unwrap().contains("missing"));
    assert_eq!(lsh.ok(tenant, &["state"]), before);

    lsh.ok(
        tenant,
        &[
            "run",
            "start",
            "next",
            "--procedure",
            &procedure,
            "--env",
            &env,
            "--resumes",
            "prior",
        ],
    );
    assert_eq!(
        lsh.ok(tenant, &["run", "show", "next"])["state"]["resumes"],
        "prior"
    );
}

#[test]
fn action_digest_and_approve_round_trip_without_executing_the_proposal() {
    let lsh = Lsh::new();
    let tenant = "acme";
    let file = lsh.file("procedure.json", json!({
        "name": "approval-demo",
        "steps": [{ "id": "review", "title": "Review", "expects": ["decide_approval"], "required": true }]
    }).to_string());
    let registered = lsh.ok(tenant, &["run", "procedure", &file]);
    let procedure = registered["metadata"]["procedure"].as_str().unwrap();
    let env = lsh.file("env.json", "{}");
    lsh.start(tenant, "demo", procedure, &env);
    lsh.ok(tenant, &["run", "attempt", "demo", "review"]);
    let before = lsh.ok(tenant, &["state"]);
    let proposed = lsh.ok(
        tenant,
        &[
            "run",
            "action-digest",
            "--",
            "create-part",
            "plate",
            "Plate",
        ],
    );
    let action = proposed["action"].as_str().unwrap();
    let parsed = Digest::parse(action).unwrap();
    assert_eq!(
        parsed,
        harness_core::Command::CreatePart {
            part: harness_core::PartId::parse("plate").unwrap(),
            name: "Plate".into(),
        }
        .digest()
        .unwrap()
    );
    let (code, refusal) = lsh.run(
        tenant,
        &["run", "action-digest", "--", "run", "show", "demo"],
    );
    assert_eq!(code, 1);
    assert_eq!(refusal["ok"], false);
    assert_eq!(lsh.ok(tenant, &["state"]), before);
    let open = lsh.ok(tenant, &["run", "show", "demo"]);
    let seen = open["state"]["last_event_seq"]
        .as_u64()
        .unwrap()
        .to_string();
    let approved = lsh.ok(
        tenant,
        &[
            "run",
            "approve",
            "demo",
            "--action",
            action,
            "--seen",
            &seen,
            "--decision",
            "approve",
            "--reason",
            "Reviewed",
            "--link",
            "demo/review/1",
        ],
    );
    lsh.ok(
        tenant,
        &["run", "done", "demo", "review", "--outcome", "completed"],
    );
    lsh.ok(tenant, &["run", "finish", "demo"]);
    let receipt = lsh.ok(tenant, &["run", "show", "demo"]);
    assert_eq!(receipt["outcome"], "completed");
    assert_eq!(
        receipt["approvals"][0],
        json!({
            "seq": approved["metadata"]["event_seq"], "action": action, "actor": "mario",
            "seen": seen.parse::<u64>().unwrap(), "decision": "approve", "reason": "Reviewed",
            "link": { "run": "demo", "step": "review", "attempt": 1 }
        })
    );
}

#[test]
fn a_linked_cli_workflow_has_an_open_view_and_a_stored_receipt() {
    let lsh = Lsh::new();
    let tenant = "acme";
    let procedure = lsh.procedure(tenant, "workflow");
    let env = lsh.file("env.json", "{}");
    let input = lsh.file("input.txt", "linked evidence");
    lsh.start(tenant, "demo", &procedure, &env);
    lsh.ok(tenant, &["run", "attempt", "demo", "upload"]);
    let open = lsh.ok(tenant, &["run", "show", "demo"]);
    assert_eq!(open["status"], "open");
    assert_eq!(open["run"], "demo");
    assert_eq!(open["state"]["attempts"]["upload"][0]["number"], 1);
    assert!(open.get("outcome").is_none());
    let before = lsh.ok(tenant, &["state"]);
    for link in ["demo/upload/0", "demo/upload/1/extra", "demo/upload/2"] {
        let (code, result) = lsh.run(
            tenant,
            &[
                "add-artifact",
                &input,
                "--media-type",
                "text/plain",
                "--link",
                link,
            ],
        );
        assert_eq!(code, 1, "{result:#}");
        assert_eq!(result["ok"], false);
        assert_eq!(lsh.ok(tenant, &["state"]), before);
    }
    let added = lsh.ok(
        tenant,
        &[
            "add-artifact",
            &input,
            "--media-type",
            "text/plain",
            "--link",
            "demo/upload/1",
        ],
    );
    let digest = added["artifacts"][0].as_str().unwrap();
    lsh.ok(
        tenant,
        &[
            "run",
            "deviate",
            "demo",
            "upload",
            "--kind",
            "changed",
            "--reason",
            "alternate file",
        ],
    );
    lsh.ok(
        tenant,
        &[
            "run",
            "done",
            "demo",
            "upload",
            "--outcome",
            "completed",
            "--reason",
            "uploaded",
            "--result",
            digest,
        ],
    );
    let finished = lsh.ok(tenant, &["run", "finish", "demo"]);
    let receipt = lsh.ok(tenant, &["run", "show", "demo"]);
    assert_eq!(receipt["procedure"], procedure);
    assert_eq!(receipt["outcome"], "completed");
    let attempt = &receipt["attempts"]["upload"][0];
    assert_eq!(attempt["finish"]["reason"], "uploaded");
    assert_eq!(attempt["finish"]["result"], digest);
    assert_eq!(
        attempt["linked_events"],
        json!([added["metadata"]["event_seq"]])
    );
    assert_eq!(receipt["deviations"][0]["reason"], "alternate file");
    assert_eq!(
        finished["artifacts"][0],
        json!(harness_core::canonical::digest(&receipt).unwrap())
    );
}

#[test]
fn find_returns_exact_sorted_matches_from_only_the_selected_tenant() {
    let lsh = Lsh::new();
    let procedure = lsh.procedure("acme", "workflow");
    let other_procedure = lsh.procedure("acme", "other");
    assert_eq!(lsh.procedure("other", "workflow"), procedure);
    let input = lsh.file("input.txt", "shared evidence");
    let artifact = Digest::of(b"shared evidence");
    for tenant in ["acme", "other"] {
        lsh.ok(
            tenant,
            &["add-artifact", &input, "--media-type", "text/plain"],
        );
    }
    let tagged = lsh.file(
        "tagged.json",
        json!({
            "skills": {"builder": "3"}, "models": {"planner": "model-a"},
            "tools": {"worker": "tool-a"}, "inputs": {"source": artifact}
        })
        .to_string(),
    );
    let close_but_not_equal = lsh.file("other-env.json", json!({
        "skills": {"builder": "30"}, "models": {"model-a": "model-aa"}, "tools": {"tool-a": "tool-aa"}
    }).to_string());
    lsh.start("acme", "z-input", &procedure, &tagged);
    lsh.start("acme", "b-other", &other_procedure, &close_but_not_equal);
    lsh.start("acme", "a-output", &procedure, &close_but_not_equal);
    lsh.start("other", "foreign", &procedure, &tagged);
    lsh.ok("acme", &["run", "attempt", "a-output", "upload"]);
    lsh.ok(
        "acme",
        &[
            "--link",
            "a-output/upload/1",
            "add-artifact",
            &input,
            "--media-type",
            "text/plain",
        ],
    );
    let before = lsh.ok("acme", &["state"]);
    for (flag, value, expected, reported) in [
        (
            "--procedure",
            procedure.as_str(),
            vec!["a-output", "z-input"],
            false,
        ),
        ("--skill", "builder@3", vec!["z-input"], false),
        (
            "--artifact",
            artifact.as_str(),
            vec!["a-output", "z-input"],
            false,
        ),
        ("--model", "model-a", vec!["z-input"], true),
        ("--tool", "tool-a", vec!["z-input"], true),
    ] {
        let args = ["run", "find", flag, value];
        let found = lsh.ok("acme", &args);
        assert_eq!(found["runs"], json!(expected), "{args:?}");
        assert_eq!(found["provenance"].as_str(), reported.then_some("reported"));
        assert_eq!(lsh.ok("other", &args)["runs"], json!(["foreign"]));
    }
    assert_eq!(
        lsh.ok("acme", &["run", "find", "--tool", "unknown"])["runs"],
        json!([])
    );
    for args in [
        &["run", "find"][..],
        &["run", "find", "--tool", "tool-a", "--model", "model-a"],
    ] {
        assert_eq!(lsh.run("acme", args).0, 2);
    }
    assert_eq!(lsh.run("acme", &["run", "find", "--skill", "builder"]).0, 1);
    assert_eq!(lsh.ok("acme", &["state"]), before);
}

#[test]
fn find_accepts_a_scoped_skill_name() {
    let lsh = Lsh::new();
    let tenant = "acme";
    let procedure = lsh.procedure(tenant, "workflow");
    let env = lsh.file("env.json", r#"{"skills":{"@team/builder":"1.0"}}"#);
    lsh.start(tenant, "demo", &procedure, &env);
    let found = lsh.ok(tenant, &["run", "find", "--skill", "@team/builder@1.0"]);
    assert_eq!(found["runs"], json!(["demo"]));
}

#[test]
fn rejected_starts_and_unknown_receipts_do_not_write() {
    let lsh = Lsh::new();
    let tenant = "acme";
    let procedure = lsh.procedure(tenant, "workflow");
    let invalid = lsh.file("invalid.json", "{");
    let oversized = lsh.file("oversized.json", vec![b' '; 128 * 1024 + 1]);
    let env = lsh.file("env.json", "{}");
    let unknown = Digest::of(b"not registered");
    let before = lsh.ok(tenant, &["state"]);
    for (procedure, file, reason) in [
        (procedure.as_str(), invalid.as_str(), "cannot be parsed"),
        (
            procedure.as_str(),
            oversized.as_str(),
            "exceeds maximum size",
        ),
        (unknown.as_str(), env.as_str(), "was not found"),
    ] {
        let (code, refusal) = lsh.run(
            tenant,
            &[
                "run",
                "start",
                "demo",
                "--procedure",
                procedure,
                "--env",
                file,
            ],
        );
        assert_eq!(code, 1, "{refusal:#}");
        assert_eq!(refusal["ok"], false);
        assert!(
            refusal["summary"].as_str().unwrap().contains(reason),
            "{refusal:#}"
        );
    }
    let (code, refusal) = lsh.run(tenant, &["run", "show", "demo"]);
    assert_eq!(code, 1, "{refusal:#}");
    assert_eq!(refusal["ok"], false);
    assert_eq!(lsh.ok(tenant, &["state"]), before);
}
