//! `lsh design`: the hub runs a declared worker in its own process and
//! records only what that worker rebuilt.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use harness_core::{ActorId, Command as HubCommand, Context, Hub, Role, TenantId};
use serde_json::{json, Value};

struct Lsh {
    root: tempfile::TempDir,
}

/// The sandbox this system has.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const SANDBOX: &str = if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../harness-geometry/tests/fixtures/plate_with_hole.step")
}

impl Lsh {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> String {
        self.root.path().join(name).to_str().unwrap().to_owned()
    }

    fn write(&self, name: &str, text: &str) -> String {
        let path = self.root.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// A worker that is a shell script: it runs `body` with the work area as `$1`.
    fn worker(&self, sandbox: &str, body: &str) -> String {
        let script = self.write("worker.sh", body);
        self.write(
            "worker.json",
            &json!({
                "name": "shell-stand-in", "version": "1", "command": ["/bin/sh", script],
                "pin": ["worker.sh"], "sandbox": sandbox, "timeout_seconds": 20
            })
            .to_string(),
        )
    }

    fn run(&self, worker: Option<&str>, args: &[&str]) -> (i32, Value) {
        self.run_with("--design-worker", worker, &[], args)
    }

    /// Runs `lsh` with `worker` given by `flag`, no worker taken from the
    /// environment except what `envs` sets.
    fn run_with(
        &self,
        flag: &str,
        worker: Option<&str>,
        envs: &[(&str, &str)],
        args: &[&str],
    ) -> (i32, Value) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .args(["--root", &self.path("data")])
            .args(["--tenant", "lightspeed", "--actor", "mario"])
            .env_remove("LSH_DESIGN_WORKER")
            .env_remove("LSH_ASSEMBLY_WORKER")
            .envs(envs.iter().copied());
        if let Some(worker) = worker {
            command.args([flag, worker]);
        }
        // A worker that hangs the hub fails the test instead of hanging it.
        let stdout = self.root.path().join("stdout.json");
        let mut child = command
            .args(args)
            .stdout(std::fs::File::create(&stdout).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(90);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                panic!("lsh {args:?} did not finish within 90 seconds");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let value = serde_json::from_slice(&std::fs::read(&stdout).unwrap()).unwrap_or(Value::Null);
        (status.code().unwrap(), value)
    }

    fn spec(&self) -> String {
        self.spec_with_base(&Value::Null)
    }

    fn spec_with_base(&self, base: &Value) -> String {
        self.write(
            "spec.json",
            &json!({ "entry": "main.py", "outputs": { "plate": "plate" },
                     "base_revisions": { "plate": base } })
            .to_string(),
        )
    }
}

#[test]
fn lsh_proposes_declines_adopts_reads_changes_and_verifies_the_log() {
    let lsh = Lsh::new();
    let staff = Context {
        tenant: TenantId::parse("lightspeed").unwrap(),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    };
    let hub = Hub::open(&lsh.root.path().join("data")).with_shop(staff.tenant.clone());
    let profile = serde_json::from_value(json!({
        "name": "mill",
        "travel_mm": [762.0, 406.0, 508.0],
        "tools": [{ "diameter_mm": 6.0, "reach_mm": 25.0 }],
        "materials": ["6061-T6"]
    }))
    .unwrap();
    assert!(
        hub.execute(
            &staff,
            HubCommand::DeclareMachineProfile { content: profile }
        )
        .ok
    );
    let policy = lsh.write(
        "policy.json",
        &json!({
            "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"], "fx": {}
        })
        .to_string(),
    );
    let (code, response) = lsh.run(None, &["offer", "policy", &policy]);
    assert_eq!(code, 0, "{response:#}");
    let exact = format!("plate={}", fixture().display());
    let exact_spec = lsh.write(
        "exact.json",
        &json!({
            "outputs": {"plate": "plate"}, "base_revisions": {"plate": null},
            "materials": {"plate": "6061-T6"}
        })
        .to_string(),
    );
    let (code, first) = lsh.run(None, &["design", "submit", &exact_spec, "--exact", &exact]);
    assert_eq!(code, 0, "{first:#}");
    let base = first["metadata"]["outputs"]["plate"]["revision"]
        .as_str()
        .unwrap();
    let source = lsh.write("src/main.py", "# proposal worker stand-in\n");
    let worker = lsh.worker(
        "none",
        &format!("cp '{}' \"$1/out/plate.step\"\n", fixture().display()),
    );
    let predictions = lsh.write(
        "predictions.json",
        r#"{"plate":{"bbox_mm":["100","60","10"]}}"#,
    );
    let propose = |rationale| {
        let (code, proposed) = lsh.run(
            Some(&worker),
            &[
                "--shop",
                "lightspeed",
                "design",
                "propose",
                "plate",
                "--source",
                &source,
                "--base",
                base,
                "--rationale",
                rationale,
                "--predictions",
                &predictions,
            ],
        );
        assert_eq!(code, 0, "{proposed:#}");
        assert_eq!(proposed["metadata"]["current_revision"], base);
        proposed["metadata"]["proposal"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let decline = propose("Alternative A");
    let adopted = propose("Alternative B");
    assert_ne!(decline, adopted);
    let (code, response) = lsh.run(None, &["design", "decline", &decline]);
    assert_eq!(code, 0, "{response:#}");
    let (code, response) = lsh.run(None, &["design", "adopt", &adopted]);
    assert_eq!(code, 0, "{response:#}");
    assert_eq!(response["metadata"]["current_revision"], adopted);
    let (code, response) = lsh.run(
        None,
        &["design", "changes", "--part", "plate", "--after-seq", "0"],
    );
    assert_eq!(code, 0, "{response:#}");
    let kinds = response["metadata"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        ["revision", "proposal", "proposal", "decline", "adoption"]
    );
    let (code, response) = lsh.run(None, &["verify"]);
    assert_eq!(code, 0, "{response:#}");
    assert_eq!(
        response["parts"]["plate"]["revisions"],
        json!([base, adopted])
    );
}

#[test]
fn lsh_records_lists_dismisses_and_replays_design_requests() {
    let lsh = Lsh::new();
    let spec = lsh.write(
        "exact.json",
        r#"{"outputs":{"plate":"plate"},"base_revisions":{"plate":null}}"#,
    );
    let plate = format!("plate={}", fixture().display());
    let (code, first) = lsh.run(None, &["design", "submit", &spec, "--exact", &plate]);
    assert_eq!(code, 0, "{first:#}");
    let base = first["metadata"]["outputs"]["plate"]["revision"]
        .as_str()
        .unwrap();
    let (code, list) = lsh.run(
        None,
        &["design", "requests", "--part", "plate", "--status", "open"],
    );
    assert_eq!(code, 0, "{list:#}");
    assert_eq!(list["metadata"]["requests"], json!([]));
    let target = r#"{"kind":"face","entity_id":"face-7","point_mm":[12.123456789,4,10]}"#;
    let (code, created) = lsh.run(
        None,
        &[
            "design",
            "request",
            "plate",
            "--revision",
            base,
            "--goal",
            "Fix this face",
            "--target",
            target,
        ],
    );
    assert_eq!(code, 0, "{created:#}");
    let id = created["metadata"]["request_id"].as_str().unwrap();
    let (code, open) = lsh.run(None, &["state"]);
    assert_eq!(code, 0, "{open:#}");
    assert_eq!(
        open["design_requests"][id]["target"],
        serde_json::from_str::<Value>(target).unwrap()
    );
    let args = [
        "design",
        "resolve-request",
        id,
        "--status",
        "dismissed",
        "--note",
        "Not needed",
    ];
    let (code, closed) = lsh.run(None, &args);
    assert_eq!(code, 0, "{closed:#}");
    let (code, duplicate) = lsh.run(None, &args);
    assert_eq!(code, 1, "{duplicate:#}");
    assert!(duplicate["summary"]
        .as_str()
        .unwrap()
        .contains("already closed"));
    let (code, replay) = lsh.run(None, &["verify"]);
    assert_eq!(code, 0, "{replay:#}");
    assert_eq!(replay["design_requests"][id]["status"], "dismissed");
    assert_eq!(
        replay["design_requests"][id]["resolution_note"],
        "Not needed"
    );
    assert_eq!(replay["design_requests"][id]["revision"], base);
}

#[test]
fn exact_design_saves_require_a_base_and_report_the_current_revision_on_conflict() {
    let lsh = Lsh::new();
    let mut content = json!({"outputs": {"plate": "plate"}});
    let plate = format!("plate={}", fixture().display());
    let block = format!("plate={}", fixture().with_file_name("block.step").display());
    let submit = |content: &Value, geometry: &str| {
        let spec = lsh.write("exact.json", &content.to_string());
        lsh.run(None, &["design", "submit", &spec, "--exact", geometry])
    };
    let (code, missing) = submit(&content, &plate);
    assert_eq!(code, 1, "{missing:#}");
    assert!(missing["summary"]
        .as_str()
        .unwrap()
        .contains("base_revisions"));
    content["base_revisions"] = json!({"plate": null});
    let (code, first) = submit(&content, &plate);
    assert_eq!(code, 0, "{first:#}");
    let (_, before) = lsh.run(None, &["state"]);
    let current = &first["metadata"]["outputs"]["plate"]["revision"];
    let (code, stale) = submit(&content, &block);
    assert_eq!(code, 1, "{stale:#}");
    assert_eq!(&stale["metadata"]["current_revision"], current);
    assert!(stale["recovery_hint"]
        .as_str()
        .unwrap()
        .contains("reconcile your edits"));
    let (_, after) = lsh.run(None, &["state"]);
    assert_eq!(before, after);
}

#[test]
fn a_script_is_rebuilt_by_the_declared_worker_and_checked_again() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "# the stand-in ignores this\n");
    lsh.write("src/.hidden", "left out");
    let copy = format!("cp '{}' \"$1/out/plate.step\"\n", fixture().display());
    let worker = lsh.worker("none", &copy);
    let spec = lsh.spec();
    let source = lsh.path("src");

    // Without a worker a script cannot be rebuilt, so it is refused.
    let (code, refused) = lsh.run(None, &["design", "submit", &spec, "--source", &source]);
    assert_eq!(code, 1, "{refused:#}");

    let (code, submitted) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &source],
    );
    assert_eq!(code, 0, "{submitted:#}");
    assert_eq!(submitted["metadata"]["worker"]["name"], "shell-stand-in");
    assert_eq!(submitted["metadata"]["worker"]["sandboxed"], false);
    // The version carries the hash of the pinned script.
    assert!(submitted["metadata"]["worker"]["version"]
        .as_str()
        .unwrap()
        .starts_with("1+"));
    assert!(submitted["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f.as_str().unwrap().contains("without a sandbox")));
    assert_eq!(
        submitted["metadata"]["outputs"]["plate"]["measured"]["bbox_mm"],
        json!(["100", "60", "10"])
    );
    let submission = submitted["metadata"]["submission"]
        .as_str()
        .unwrap()
        .to_owned();

    let (code, rebuilt) = lsh.run(Some(&worker), &["design", "rebuild", &submission]);
    assert_eq!(code, 0, "{rebuilt:#}");
    assert_eq!(rebuilt["metadata"]["passed"], true);
    let (_, shown) = lsh.run(None, &["design", "show", &submission]);
    assert_eq!(
        shown["metadata"]["record"]["rebuilds"][0]["reproduced"],
        true
    );
    // Hidden files are not part of the source.
    let (_, state) = lsh.run(None, &["state"]);
    assert!(!state.to_string().contains(".hidden"));

    // A copy of the output that differs from the rebuild is refused.
    lsh.spec_with_base(&submitted["metadata"]["outputs"]["plate"]["revision"]);
    let forged = lsh.write("forged.step", "not what the worker made");
    lsh.write("src/main.py", "# changed, so this is a new submission\n");
    let (code, _) = lsh.run(
        Some(&worker),
        &[
            "design",
            "submit",
            &spec,
            "--source",
            &source,
            "--claim",
            &format!("plate={forged}"),
        ],
    );
    assert_eq!(code, 1);
    let honest = format!("plate={}", fixture().display());
    let (code, second) = lsh.run(
        Some(&worker),
        &[
            "design", "submit", &spec, "--source", &source, "--claim", &honest,
        ],
    );
    assert_eq!(code, 0);

    // A worker whose file changes on each run does not reproduce: exit code 3.
    let drifting = lsh.worker(
        "none",
        &format!("{copy}date +%s%N >> \"$1/out/plate.step\"; echo $$ >> \"$1/out/plate.step\"\n"),
    );
    lsh.write("src/main.py", "# third\n");
    lsh.spec_with_base(&second["metadata"]["outputs"]["plate"]["revision"]);
    let (code, third) = lsh.run(
        Some(&drifting),
        &["design", "submit", &spec, "--source", &source],
    );
    assert_eq!(code, 0, "{third:#}");
    let (code, drifted) = lsh.run(
        Some(&drifting),
        &[
            "design",
            "rebuild",
            third["metadata"]["submission"].as_str().unwrap(),
        ],
    );
    assert_eq!(code, 3, "{drifted:#}");
    assert_eq!(drifted["metadata"]["passed"], false);
}

#[test]
fn a_failing_slow_or_misdeclared_worker_is_refused_with_its_reason() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let source = lsh.path("src");
    let submit = |worker: &str| {
        lsh.run(
            Some(worker),
            &["design", "submit", &spec, "--source", &source],
        )
    };

    let failing = lsh.worker(
        "none",
        "echo 'NameError: wall is not defined' >&2\nexit 1\n",
    );
    let (code, failed) = submit(&failing);
    assert_eq!(code, 1);
    assert!(
        failed["summary"]
            .as_str()
            .unwrap()
            .contains("NameError: wall is not defined"),
        "{failed:#}"
    );

    // It produced a file nobody declared.
    let extra = lsh.worker(
        "none",
        &format!(
            "cp '{0}' \"$1/out/plate.step\"; cp '{0}' \"$1/out/extra.step\"\n",
            fixture().display()
        ),
    );
    let (code, undeclared) = submit(&extra);
    assert_eq!(code, 1);
    assert!(
        undeclared["summary"]
            .as_str()
            .unwrap()
            .contains("not declared: [extra]"),
        "{undeclared:#}"
    );

    let slow = lsh.write("slow.sh", "sleep 30\n");
    let slow = lsh.write(
        "slow.json",
        &json!({ "name": "slow", "version": "1", "command": ["/bin/sh", slow], "pin": ["slow.sh"], "sandbox": "none", "timeout_seconds": 1 }).to_string(),
    );
    let (code, stopped) = submit(&slow);
    assert_eq!(code, 1);
    assert!(
        stopped["summary"]
            .as_str()
            .unwrap()
            .contains("did not finish within 1 seconds"),
        "{stopped:#}"
    );

    let unpinned = lsh.write(
        "unpinned.sh",
        &format!("cp '{}' \"$1/out/plate.step\"\n", fixture().display()),
    );
    // A declaration that is not there is bad input, not failed storage.
    let (code, missing) = submit(&lsh.path("no-such-worker.json"));
    assert_eq!(code, 1);
    assert!(
        missing["summary"]
            .as_str()
            .unwrap()
            .contains("cannot be read")
            && missing["recovery_hint"]
                .as_str()
                .unwrap()
                .contains("Nothing was changed"),
        "{missing:#}"
    );
    for bad in [
        json!({ "name": "x", "version": "1", "command": [], "sandbox": "none", "timeout_seconds": 5 }),
        json!({ "name": "x", "version": "1", "command": ["/bin/sh"], "sandbox": "none", "timeout_seconds": 0 }),
        json!({ "name": "x", "version": "1", "command": ["/bin/sh"], "pin": ["missing.sh"], "sandbox": "none", "timeout_seconds": 5 }),
        json!({ "name": "x", "version": "1", "command": ["/bin/sh"], "sandbox": "jail", "timeout_seconds": 5 }),
    ] {
        let declaration = lsh.write("bad.json", &bad.to_string());
        let (code, refused) = submit(&declaration);
        assert_eq!(code, 1, "{bad}: {refused:#}");
        assert_eq!(refused["ok"], false);
    }
    // A script the command names but does not pin is still hashed into the version.
    let declaration = lsh.write(
        "unpinned.json",
        &json!({ "name": "x", "version": "1", "command": ["/bin/sh", unpinned], "sandbox": "none", "timeout_seconds": 5 }).to_string(),
    );
    let (code, taken) = submit(&declaration);
    assert_eq!(code, 0, "{taken:#}");
    assert!(taken["metadata"]["worker"]["version"]
        .as_str()
        .unwrap()
        .starts_with("1+"));

    // Exact geometry needs no worker.
    let exact = lsh.write(
        "exact.json",
        &json!({ "outputs": { "plate": "plate" },
                 "base_revisions": { "plate": taken["metadata"]["outputs"]["plate"]["revision"] } })
        .to_string(),
    );
    let (code, taken) = lsh.run(
        None,
        &[
            "design",
            "submit",
            &exact,
            "--exact",
            &format!("plate={}", fixture().display()),
        ],
    );
    assert_eq!(code, 0, "{taken:#}");
    assert_eq!(taken["metadata"]["kind"], "exact");

    // The same output named twice is refused, not settled by the last one.
    let plate = format!("plate={}", fixture().display());
    let block = format!("plate={}", fixture().with_file_name("block.step").display());
    let twice_exact = [
        "design", "submit", &exact, "--exact", &plate, "--exact", &block,
    ];
    let twice_claim = [
        "design", "submit", &spec, "--source", &source, "--claim", &plate, "--claim", &block,
    ];
    for args in [&twice_exact[..], &twice_claim[..]] {
        let (code, refused) = lsh.run(None, args);
        assert_eq!(code, 1, "{args:?}: {refused:#}");
        assert!(
            refused["summary"].as_str().unwrap().contains("twice"),
            "{refused:#}"
        );
    }
    // An entry file means a script; with exact geometry it would be ignored, so it is refused.
    let (code, refused) = lsh.run(None, &["design", "submit", &spec, "--exact", &plate]);
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"].as_str().unwrap().contains("entry"),
        "{refused:#}"
    );
}

/// A worker is loaded only for a command that may run one, so a bad
/// declaration in the environment does not stop the rest of `lsh`.
#[test]
fn a_bad_worker_declaration_blocks_only_the_commands_that_use_a_worker() {
    let lsh = Lsh::new();
    let missing = lsh.path("no-such-worker.json");
    let envs = [
        ("LSH_DESIGN_WORKER", missing.as_str()),
        ("LSH_ASSEMBLY_WORKER", missing.as_str()),
    ];
    let run = |args: &[&str]| lsh.run_with("--design-worker", None, &envs, args);
    for args in [
        &["product", "create", "p", "P"][..],
        &["state"][..],
        &["verify"][..],
    ] {
        let (code, value) = run(args);
        assert_eq!(code, 0, "{args:?}: {value:#}");
    }
    // A design or assembly command that runs no worker is not stopped either.
    for args in [&["design", "show", "0"][..], &["assembly", "show", "0"][..]] {
        let (_, value) = run(args);
        assert!(
            !value["summary"]
                .as_str()
                .unwrap()
                .contains("cannot be read"),
            "{args:?}: {value:#}"
        );
    }
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let source = lsh.path("src");
    for args in [
        &["design", "submit", &spec, "--source", &source][..],
        &["design", "rebuild", "0"][..],
        &["assembly", "check", "0"][..],
    ] {
        let (code, value) = run(args);
        assert_eq!(code, 1, "{args:?}: {value:#}");
        assert!(
            value["summary"]
                .as_str()
                .unwrap()
                .contains("cannot be read"),
            "{args:?}: {value:#}"
        );
    }
    // Each command loads only its own worker: a bad assembly declaration
    // leaves a design submission with a good design worker alone.
    let design = lsh.worker(
        "none",
        &format!("cp '{}' \"$1/out/plate.step\"\n", fixture().display()),
    );
    let missing = lsh.path("missing.json");
    let (code, value) = lsh.run_with(
        "--design-worker",
        Some(&design),
        &[("LSH_ASSEMBLY_WORKER", &missing)],
        &["design", "submit", &spec, "--source", &source],
    );
    assert_eq!(code, 0, "{value:#}");
}

/// A source folder is read without following links or opening anything but
/// regular files, and no further than the hub's limit on the number of files.
#[test]
fn a_source_folder_with_a_link_or_too_many_files_is_refused() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    std::os::unix::fs::symlink(lsh.root.path(), lsh.root.path().join("src/loop")).unwrap();
    let (code, refused) = lsh.run(
        None,
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"].as_str().unwrap().contains("is a link"),
        "{refused:#}"
    );

    // A pipe would block the read for ever: anything that is not a regular
    // file is refused.
    lsh.write("pipe/main.py", "x\n");
    let made = Command::new("mkfifo")
        .arg(lsh.path("pipe/feed"))
        .status()
        .unwrap();
    assert!(made.success());
    let (code, refused) = lsh.run(
        None,
        &["design", "submit", &spec, "--source", &lsh.path("pipe")],
    );
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("is not a regular file"),
        "{refused:#}"
    );

    for n in 0..65 {
        lsh.write(&format!("many/f{n}.py"), "x\n");
    }
    let (code, refused) = lsh.run(
        None,
        &["design", "submit", &spec, "--source", &lsh.path("many")],
    );
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"].as_str().unwrap().contains("64"),
        "{refused:#}"
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn the_sandbox_keeps_a_worker_inside_its_work_area() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let outside = lsh.path("escaped.txt");
    let body = format!(
        "echo escaped > '{outside}' 2>/dev/null && echo 'WROTE OUTSIDE' >&2\n\
         echo inside > \"$1/tmp/scratch.txt\" || exit 9\n\
         cp '{}' \"$1/out/plate.step\"\n",
        fixture().display()
    );
    // The worker reads the fixture from a folder it declares; nothing else
    // outside its work area can be read.
    let script = lsh.write("worker.sh", &body);
    let worker = lsh.write(
        "worker.json",
        &json!({
            "name": "shell-stand-in", "version": "1", "command": ["/bin/sh", script],
            "pin": ["worker.sh"], "read": [fixture().parent().unwrap()],
            "sandbox": SANDBOX, "timeout_seconds": 20
        })
        .to_string(),
    );
    let spec = lsh.spec();
    let (code, submitted) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 0, "{submitted:#}");
    assert_eq!(submitted["metadata"]["worker"]["sandboxed"], true);
    assert!(
        !Path::new(&outside).exists(),
        "the worker wrote outside its work area"
    );
    assert!(!submitted["findings"]
        .to_string()
        .contains("without a sandbox"));
}

/// A worker stopped for its time limit is stopped with everything it
/// started, and so is anything a worker that finished left running.
#[test]
fn a_stopped_or_finished_worker_leaves_no_process_behind() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let source = lsh.path("src");
    let late = lsh.path("late.txt");
    let area = lsh.path("area.txt");
    let slow = lsh.write(
        "slow.sh",
        &format!("echo \"$1\" > '{area}'\n(sleep 3; touch '{late}') &\nsleep 30\n"),
    );
    let slow = lsh.write(
        "slow.json",
        &json!({ "name": "slow", "version": "1", "command": ["/bin/sh", slow], "pin": ["slow.sh"], "sandbox": "none", "timeout_seconds": 1 }).to_string(),
    );
    let (code, stopped) = lsh.run(
        Some(&slow),
        &["design", "submit", &spec, "--source", &source],
    );
    assert_eq!(code, 1, "{stopped:#}");
    // Its work area is removed too.
    let area = std::fs::read_to_string(&area).unwrap();
    assert!(
        !Path::new(area.trim()).exists(),
        "the work area was left behind"
    );
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !Path::new(&late).exists(),
        "a process the worker started outlived its time limit"
    );

    let left = lsh.path("left.txt");
    let finished = lsh.worker(
        "none",
        &format!(
            "(sleep 2; touch '{left}') &\ncp '{}' \"$1/out/plate.step\"\n",
            fixture().display()
        ),
    );
    let (code, submitted) = lsh.run(
        Some(&finished),
        &["design", "submit", &spec, "--source", &source],
    );
    assert_eq!(code, 0, "{submitted:#}");
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        !Path::new(&left).exists(),
        "a process the worker left running was not stopped"
    );
}

/// A worker leads a process group of its own, so a Ctrl-C or a TERM signal to
/// `lsh` does not reach it. When `lsh` is stopped while a worker runs, the
/// worker's group is stopped and its work area removed all the same.
#[cfg(unix)]
#[test]
fn an_interrupted_or_terminated_lsh_stops_its_worker_and_removes_its_work_area() {
    for signal in ["INT", "TERM"] {
        let lsh = Lsh::new();
        lsh.write("src/main.py", "x\n");
        let spec = lsh.spec();
        let source = lsh.path("src");
        let late = lsh.path("late.txt");
        let area = lsh.path("area.txt");
        let slow = lsh.write(
            "slow.sh",
            &format!(
                "echo \"$1\" > '{area}.part' && mv '{area}.part' '{area}'\n(sleep 3; touch '{late}') &\nsleep 30\n"
            ),
        );
        let slow = lsh.write(
            "slow.json",
            &json!({ "name": "slow", "version": "1", "command": ["/bin/sh", slow], "pin": ["slow.sh"], "sandbox": "none", "timeout_seconds": 60 }).to_string(),
        );
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .args(["--root", &lsh.path("data")])
            .args(["--tenant", "lightspeed", "--actor", "mario"])
            .args(["--design-worker", &slow])
            .args(["design", "submit", &spec, "--source", &source])
            .env_remove("LSH_DESIGN_WORKER")
            .env_remove("LSH_ASSEMBLY_WORKER")
            .stdout(std::process::Stdio::null());
        // lsh leads a group of its own, as a shell's foreground job does, so
        // that the signal can go to the whole group, as Ctrl-C sends it.
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().unwrap();
        let started = Instant::now();
        while !Path::new(&area).exists() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the worker did not start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let target = match signal {
            "INT" => format!("-{}", child.id()),
            _ => child.id().to_string(),
        };
        let sent = Command::new("/bin/kill")
            .args([&format!("-{signal}"), "--", &target])
            .status()
            .unwrap();
        assert!(sent.success());
        let stopped = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if stopped.elapsed() > Duration::from_secs(20) {
                child.kill().unwrap();
                panic!("lsh did not stop on {signal}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.code().is_none(), "{signal}: {status}");
        let area = std::fs::read_to_string(&area).unwrap();
        let removed = Instant::now();
        while Path::new(area.trim()).exists() {
            assert!(
                removed.elapsed() < Duration::from_secs(5),
                "{signal}: the work area was left behind"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_secs(4));
        assert!(
            !Path::new(&late).exists(),
            "{signal}: a process the worker started outlived lsh"
        );
    }
}

/// An output that is not a regular file (a pipe that blocks, or a link to a
/// device that never ends) is refused, not read.
#[test]
fn an_output_that_is_not_a_regular_file_is_refused() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let source = lsh.path("src");
    for body in [
        "mkfifo \"$1/out/plate.step\"\n",
        "ln -s /dev/zero \"$1/out/plate.step\"\n",
    ] {
        let worker = lsh.worker("none", body);
        let (code, refused) = lsh.run(
            Some(&worker),
            &["design", "submit", &spec, "--source", &source],
        );
        assert_eq!(code, 1, "{body}: {refused:#}");
        assert!(
            refused["summary"]
                .as_str()
                .unwrap()
                .contains("not a regular file"),
            "{refused:#}"
        );
    }
}

/// A worker that replaces its `out` folder with a link to another folder
/// does not get that folder's STEP files taken as its outputs.
#[test]
fn an_output_folder_replaced_by_a_link_is_refused() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let elsewhere = lsh.path("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::copy(fixture(), lsh.path("elsewhere/plate.step")).unwrap();
    let worker = lsh.worker(
        "none",
        &format!("rmdir \"$1/out\"\nln -s '{elsewhere}' \"$1/out\"\n"),
    );
    let (code, refused) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("is not a folder"),
        "{refused:#}"
    );
}

/// A folder outside the work area, on the same volume, that holds an `out`
/// folder with a STEP file: what a worker that swaps its `work` folder for a
/// link would try to have `lsh` move into its area, and remove.
fn victim(lsh: &Lsh) -> PathBuf {
    let victim = PathBuf::from(lsh.path("victim"));
    std::fs::create_dir_all(victim.join("out")).unwrap();
    std::fs::copy(fixture(), victim.join("out/secret.step")).unwrap();
    victim
}

/// A worker with no sandbox can replace its `work` folder with a link before
/// it ends. `lsh` notes the folder's device and inode when it makes it and
/// refuses to take outputs from anything else, so the folder the link points
/// to is neither moved nor removed.
#[test]
fn a_work_folder_replaced_by_a_link_is_refused_and_what_it_points_to_is_left_alone() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let victim = victim(&lsh);
    let worker = lsh.worker(
        "none",
        &format!(
            "cd /\nrm -rf \"$1\"\nln -s '{}' \"$1\" || exit 9\nexit 0\n",
            victim.display()
        ),
    );
    let (code, refused) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("work folder was replaced"),
        "{refused:#}"
    );
    assert!(
        victim.join("out/secret.step").is_file(),
        "the folder outside the work area was moved or removed: {refused:#}"
    );
}

/// A worker runs under a file-size limit: one that writes without end is
/// stopped by the system, and the run is refused with the reason.
#[test]
fn a_worker_that_writes_a_file_past_the_size_limit_is_stopped() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let sandboxes: &[&str] = &["none", SANDBOX];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let sandboxes: &[&str] = &["none"];
    for sandbox in sandboxes {
        let worker = lsh.worker(
            sandbox,
            "exec /bin/cat /dev/urandom > \"$1/out/plate.step\"\n",
        );
        let (code, refused) = lsh.run(
            Some(&worker),
            &["design", "submit", &spec, "--source", &lsh.path("src")],
        );
        assert_eq!(code, 1, "{sandbox}: {refused:#}");
        assert!(
            refused["summary"].as_str().unwrap().contains("size limit"),
            "{sandbox}: {refused:#}"
        );
    }
}

/// A worker that makes folders in its work area unreadable, or its work
/// folder itself where it has no sandbox, is still cleaned up after: no work
/// area is left in the temporary folder.
#[test]
fn a_worker_that_makes_its_folders_unreadable_leaves_no_work_area_behind() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let temporary = lsh.path("temporary");
    std::fs::create_dir_all(&temporary).unwrap();
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let sandboxes: &[&str] = &["none", SANDBOX];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let sandboxes: &[&str] = &["none"];
    for sandbox in sandboxes {
        let worker = lsh.worker(
            sandbox,
            "mkdir \"$1/x\" \"$1/x/y\"\nchmod 000 \"$1/x/y\" \"$1/x\" \"$1/out\"\n\
             chmod 000 \"$1\" 2>/dev/null\nexit 0\n",
        );
        let (code, refused) = lsh.run_with(
            "--design-worker",
            Some(&worker),
            &[("TMPDIR", &temporary)],
            &["design", "submit", &spec, "--source", &lsh.path("src")],
        );
        assert_eq!(code, 1, "{sandbox}: {refused:#}");
        let left: Vec<_> = std::fs::read_dir(&temporary)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "{sandbox}: left behind {left:?}");
    }
}

/// A sandboxed worker cannot remove or replace its own `work` folder, so it
/// cannot make `lsh` move a folder from elsewhere into its area.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_sandboxed_worker_cannot_replace_its_work_folder_with_a_link() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let victim = victim(&lsh);
    let worker = lsh.worker(
        SANDBOX,
        &format!(
            "cd /\nrm -rf \"$1\"\nln -s '{}' \"$1\"\nexit 0\n",
            victim.display()
        ),
    );
    let (code, refused) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        victim.join("out/secret.step").is_file(),
        "the folder outside the work area was moved: {refused:#}"
    );
    assert!(!refused.to_string().contains("secret"), "{refused:#}");
}

/// A process the worker started in a process group of its own outlives the
/// group kill. Its outputs are moved out of its reach before they are read,
/// so it cannot swap one for a link to another file while `lsh` reads it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_process_left_running_by_a_sandboxed_worker_cannot_swap_its_outputs() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    std::fs::copy(fixture(), lsh.path("src/plate.step")).unwrap();
    let spec = lsh.spec();
    let block = fixture().with_file_name("block.step");
    // `set -m` gives the background loop a process group of its own, out of
    // reach of the kill sent to the worker's group.
    let body = format!(
        "cp \"$1/source/plate.step\" \"$1/out/plate.step\"\n\
         set -m\n\
         (i=0; while [ $i -lt 2000 ]; do i=$((i+1));\n\
           rm -f \"$1/out/plate.step\"; ln -s '{}' \"$1/out/plate.step\" 2>/dev/null;\n\
           rm -f \"$1/out/plate.step\"; cp \"$1/source/plate.step\" \"$1/out/plate.step\" 2>/dev/null || exit 0;\n\
         done) >/dev/null 2>&1 &\n\
         sleep 1\n",
        block.display()
    );
    let worker = lsh.worker(SANDBOX, &body);
    for _ in 0..5 {
        let (code, submitted) = lsh.run(
            Some(&worker),
            &["design", "submit", &spec, "--source", &lsh.path("src")],
        );
        match code {
            0 => {
                assert_eq!(
                    submitted["metadata"]["outputs"]["plate"]["measured"]["bbox_mm"],
                    json!(["100", "60", "10"]),
                    "{submitted:#}"
                );
                lsh.spec_with_base(&submitted["metadata"]["outputs"]["plate"]["revision"]);
            }
            _ => assert!(
                // A copy caught half written is the worker's own bytes, not
                // another file's: the hub refuses bytes that are not STEP, or
                // STEP that is not a valid solid.
                [
                    "not a regular file",
                    "do not match",
                    "is not STEP",
                    "is not a valid solid"
                ]
                .iter()
                .any(|said| submitted["summary"].as_str().unwrap().contains(said)),
                "{submitted:#}"
            ),
        }
        lsh.write("src/main.py", &format!("# {}\n", rand_note()));
    }
}

/// Something that differs on each call, so that each submission is new.
/// Only a sandbox test uses it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rand_note() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
}

/// The reason given for a failed worker is the last line it wrote, however
/// long its traceback, even when a character spans the cut.
#[test]
fn a_failed_worker_is_refused_with_the_last_line_it_wrote() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    // Over 4 KiB of traceback of two-byte characters, then the error.
    let noise = "é".repeat(3000);
    let worker = lsh.worker(
        "none",
        &format!("echo 'Traceback {noise}' >&2\necho 'ValueError: the real reason' >&2\nexit 1\n"),
    );
    let (code, failed) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 1);
    assert!(
        failed["summary"]
            .as_str()
            .unwrap()
            .contains("ValueError: the real reason"),
        "{failed:#}"
    );
}

/// The reason is read from the file `lsh` gave the worker, never from the
/// path: a worker that swaps `stderr.txt` for a link to a file outside its
/// work area, or for a pipe nobody writes, gets its own last line back.
#[test]
fn a_worker_that_swaps_its_stderr_file_gets_only_its_own_words_back() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let secret = lsh.write("secret.txt", "SECRET LINE OUTSIDE THE WORK AREA\n");
    for swap in [
        format!("ln -s '{secret}' \"$1/stderr.txt\""),
        "mkfifo \"$1/stderr.txt\"".to_owned(),
    ] {
        let worker = lsh.worker(
            "none",
            &format!(
                "echo 'ValueError: the real reason' >&2\nrm \"$1/stderr.txt\"\n{swap}\nexit 1\n"
            ),
        );
        let (code, failed) = lsh.run(
            Some(&worker),
            &["design", "submit", &spec, "--source", &lsh.path("src")],
        );
        assert_eq!(code, 1, "{swap}: {failed:#}");
        let summary = failed["summary"].as_str().unwrap();
        assert!(
            summary.contains("ValueError: the real reason"),
            "{failed:#}"
        );
        assert!(!failed.to_string().contains("SECRET"), "{failed:#}");
    }
}

/// A worker that reads the hub's own tenant log, or a file in another
/// temporary folder, could copy it into an output the hub stores.
#[cfg(target_os = "macos")]
#[test]
fn the_macos_sandbox_keeps_a_worker_from_reading_outside_its_work_area() {
    let lsh = Lsh::new();
    let (code, _) = lsh.run(None, &["product", "create", "p", "P"]);
    assert_eq!(code, 0);
    let log = lsh.path("data/lightspeed/events.jsonl");
    assert!(Path::new(&log).exists());
    let elsewhere = tempfile::tempdir().unwrap();
    let secret = elsewhere.path().join("secret.txt");
    std::fs::write(&secret, "secret").unwrap();
    lsh.write("src/main.py", "x\n");
    std::fs::copy(fixture(), lsh.path("src/plate.step")).unwrap();
    let body = format!(
        "cat '{log}' >/dev/null 2>&1 && {{ echo 'READ THE HUB LOG' >&2; exit 7; }}\n\
         cat '{}' >/dev/null 2>&1 && {{ echo 'READ ANOTHER FOLDER' >&2; exit 8; }}\n\
         ls '{}' >/dev/null 2>&1 && {{ echo 'LISTED THE HUB ROOT' >&2; exit 9; }}\n\
         cat '/System/Volumes/Data{}' >/dev/null 2>&1 && {{ echo 'READ THROUGH THE DATA VOLUME' >&2; exit 10; }}\n\
         ls /System/Volumes/Data/Users >/dev/null 2>&1 && {{ echo 'LISTED THE USERS' >&2; exit 11; }}\n\
         /bin/launchctl print user/$UID >/dev/null 2>&1 && {{ echo 'RAN LAUNCHCTL' >&2; exit 12; }}\n\
         ls /System/Volumes >/dev/null 2>&1 && {{ echo 'LISTED THE SYSTEM VOLUMES' >&2; exit 13; }}\n\
         cp \"$1/source/plate.step\" \"$1/out/plate.step\"\n",
        secret.display(),
        lsh.path("data"),
        std::fs::canonicalize(&log).unwrap().display(),
    );
    let worker = lsh.worker("macos", &body);
    let spec = lsh.spec();
    let (code, submitted) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 0, "{submitted:#}");

    // A declaration cannot open the whole disk, the temporary folder or the
    // home folder to its worker, nor leave its program to be found on a path.
    let script = lsh.path("worker.sh");
    let home = std::env::var("HOME").unwrap();
    let wide = "which would open far more than its own files";
    // The refusal says what lifts it: the install itself, or a folder above
    // it, under `read`. A folder inside the install does not.
    let lift = "itself, or a folder above it, under \"read\"";
    // A program in a folder that also holds settings or data (`etc`, `var`):
    // the folder is not opened to it unless the declaration says so.
    let tool = lsh.write(
        "tool/bin/worker",
        "#!/bin/sh\ncp \"$1/source/plate.step\" \"$1/out/plate.step\"\n",
    );
    std::fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(lsh.path("tool/etc")).unwrap();
    let mut cases = vec![
        (
            json!({ "command": ["/bin/sh", script], "read": ["/"] }),
            wide,
        ),
        (
            json!({ "command": ["/bin/sh", script], "read": [std::env::temp_dir()] }),
            wide,
        ),
        (
            json!({ "command": ["/bin/sh", script], "read": [home] }),
            wide,
        ),
        (
            json!({ "command": ["sh", script] }),
            "must be named by its full path",
        ),
        (json!({ "command": [tool] }), lift),
        (
            json!({ "command": [tool], "read": [lsh.path("tool/bin")] }),
            lift,
        ),
    ];
    // A program whose install is a folder straight under the home folder.
    let cargo = Path::new(&home).join(".cargo/bin/cargo");
    if cargo.exists() {
        cases.push((json!({ "command": [cargo] }), lift));
    }
    for (bad, said) in cases {
        let mut declaration = json!({
            "name": "x", "version": "1", "pin": ["worker.sh"], "sandbox": "macos", "timeout_seconds": 5
        });
        for (key, value) in bad.as_object().unwrap() {
            declaration[key] = value.clone();
        }
        let declaration = lsh.write("bad.json", &declaration.to_string());
        let (code, refused) = lsh.run(
            Some(&declaration),
            &["design", "submit", &spec, "--source", &lsh.path("src")],
        );
        assert_eq!(code, 1, "{bad}: {refused:#}");
        assert!(
            refused["summary"].as_str().unwrap().contains(said),
            "{bad}: {refused:#}"
        );
    }
    // Declared under `read`, that folder is opened, and the program runs.
    let spec = lsh.spec_with_base(&submitted["metadata"]["outputs"]["plate"]["revision"]);
    let declaration = lsh.write(
        "tool.json",
        &json!({
            "name": "x", "version": "1", "command": [tool], "read": [lsh.path("tool")],
            "sandbox": "macos", "timeout_seconds": 20
        })
        .to_string(),
    );
    lsh.write("src/main.py", "y\n");
    let (code, taken) = lsh.run(
        Some(&declaration),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 0, "{taken:#}");
}

/// The worker has no network, not even to this machine.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn the_sandbox_gives_a_worker_no_network() {
    let lsh = Lsh::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    lsh.write("src/main.py", "x\n");
    std::fs::copy(fixture(), lsh.path("src/plate.step")).unwrap();
    let script = lsh.write(
        "net.sh",
        &format!(
            "if (echo hello > /dev/tcp/127.0.0.1/{port}) 2>/dev/null; then echo 'CONNECTED' >&2; exit 7; fi\n\
             cp \"$1/source/plate.step\" \"$1/out/plate.step\"\n"
        ),
    );
    let worker = lsh.write(
        "net.json",
        &json!({ "name": "net", "version": "1", "command": ["/bin/bash", script], "pin": ["net.sh"], "sandbox": SANDBOX, "timeout_seconds": 20 }).to_string(),
    );
    let spec = lsh.spec();
    let (code, submitted) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 0, "{submitted:#}");
    assert!(
        listener.accept().is_err(),
        "the worker reached a local port"
    );
}

/// A hub with one record, a file in another folder, and a worker script in
/// a folder of its own (a sandboxed worker may list the folder its script is
/// in): what a worker in the Linux sandbox must not read or change.
#[cfg(target_os = "linux")]
struct Guarded {
    lsh: Lsh,
    log: String,
    secret: std::path::PathBuf,
    _elsewhere: tempfile::TempDir,
}

#[cfg(target_os = "linux")]
impl Guarded {
    fn new() -> Self {
        let lsh = Lsh::new();
        let (code, _) = lsh.run(None, &["product", "create", "p", "P"]);
        assert_eq!(code, 0);
        let log = lsh.path("data/lightspeed/events.jsonl");
        assert!(Path::new(&log).exists());
        let elsewhere = tempfile::tempdir().unwrap();
        let secret = elsewhere.path().join("secret.txt");
        std::fs::write(&secret, "secret").unwrap();
        lsh.write("src/main.py", "x\n");
        std::fs::copy(fixture(), lsh.path("src/plate.step")).unwrap();
        Self {
            lsh,
            log,
            secret,
            _elsewhere: elsewhere,
        }
    }

    /// The bytes and mode of the log and of the other folder's file. The
    /// hub appends to its log after the worker has run; nothing else may
    /// change.
    fn state(&self) -> [(Vec<u8>, u32); 2] {
        use std::os::unix::fs::PermissionsExt;
        let of = |path: &Path| {
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            (std::fs::read(path).unwrap(), mode)
        };
        [of(Path::new(&self.log)), of(&self.secret)]
    }

    fn unchanged_since(&self, before: &[(Vec<u8>, u32); 2]) {
        let [log, secret] = self.state();
        assert!(log.0.starts_with(&before[0].0), "the log was changed");
        assert_eq!(log.1, before[0].1, "the log's mode was changed");
        assert_eq!(&secret, &before[1], "the other folder's file was changed");
    }

    fn submit(&self, worker: &str) -> (i32, Value) {
        let spec = self.lsh.spec();
        self.lsh.run(
            Some(worker),
            &["design", "submit", &spec, "--source", &self.lsh.path("src")],
        )
    }
}

/// In the Linux sandbox a shell worker cannot read the hub's files or
/// another folder, list the hub, look into `lsh`'s own process, run a
/// program it was not given, or write, truncate or link anything outside
/// its work area. It still does its work.
#[cfg(target_os = "linux")]
#[test]
fn the_linux_sandbox_keeps_a_worker_from_reading_or_changing_what_is_not_its_own() {
    let guarded = Guarded::new();
    let lsh = &guarded.lsh;
    let log = &guarded.log;
    let before = guarded.state();
    let body = format!(
        "cat '{log}' >/dev/null 2>&1 && {{ echo 'READ THE HUB LOG' >&2; exit 7; }}\n\
         cat '{secret}' >/dev/null 2>&1 && {{ echo 'READ ANOTHER FOLDER' >&2; exit 8; }}\n\
         ls '{data}' >/dev/null 2>&1 && {{ echo 'LISTED THE HUB ROOT' >&2; exit 9; }}\n\
         cat /proc/$PPID/environ >/dev/null 2>&1 && {{ echo 'READ THE ENVIRONMENT OF LSH' >&2; exit 10; }}\n\
         for program in find sed perl python3; do\n\
         \"/usr/bin/$program\" --version >/dev/null 2>&1 && {{ echo \"RAN $program\" >&2; exit 11; }}\n\
         done\n\
         cat /etc/hostname >/dev/null 2>&1 && {{ echo 'READ /etc' >&2; exit 12; }}\n\
         ls /home >/dev/null 2>&1 && {{ echo 'LISTED /home' >&2; exit 13; }}\n\
         (echo x >> '{log}') 2>/dev/null && {{ echo 'APPENDED TO THE LOG' >&2; exit 14; }}\n\
         (: > '{log}') 2>/dev/null && {{ echo 'TRUNCATED THE LOG' >&2; exit 15; }}\n\
         ln '{log}' \"$1/out/log\" 2>/dev/null && {{ echo 'LINKED THE LOG' >&2; exit 16; }}\n\
         (echo x > /dev/shm/lsh-escaped) 2>/dev/null && {{ echo 'WROTE /dev/shm' >&2; exit 17; }}\n\
         (echo x > '{escaped}') 2>/dev/null && {{ echo 'WROTE BESIDE THE SCRIPT' >&2; exit 18; }}\n\
         cp \"$1/source/plate.step\" \"$1/out/plate.step\"\n",
        secret = guarded.secret.display(),
        data = lsh.path("data"),
        escaped = lsh.path("worker/escaped.txt"),
    );
    let script = lsh.write("worker/worker.sh", &body);
    let worker = lsh.write(
        "worker/worker.json",
        &json!({
            "name": "shell-stand-in", "version": "1", "command": ["/bin/sh", script],
            "pin": ["worker.sh"], "sandbox": "linux", "timeout_seconds": 20
        })
        .to_string(),
    );
    let (code, submitted) = guarded.submit(&worker);
    assert_eq!(code, 0, "{submitted:#}");
    assert_eq!(submitted["metadata"]["worker"]["sandboxed"], true);
    assert!(!Path::new(&lsh.path("worker/escaped.txt")).exists());
    assert!(!Path::new("/dev/shm/lsh-escaped").exists());
    guarded.unchanged_since(&before);
}

/// A Python worker in the Linux sandbox starts and copies files with the
/// standard library, but has no socket of any kind, cannot make a device,
/// cannot read the environment of, signal, trace, slow, pin or limit `lsh`,
/// cannot make a namespace or a program that is no file, and cannot change
/// the mode of a file outside its work area: a change of mode does nothing.
/// It can start threads and lower its own limits.
#[cfg(target_os = "linux")]
#[test]
fn the_linux_sandbox_runs_python_with_no_sockets_and_no_mode_changes() {
    let python = Path::new("/usr/bin/python3");
    if !python.exists() {
        eprintln!("skipped: no /usr/bin/python3");
        return;
    }
    let guarded = Guarded::new();
    let lsh = &guarded.lsh;
    let before = guarded.state();
    let script = lsh.write(
        "worker/worker.py",
        &format!(
            r#"import ctypes, os, resource, shutil, socket, stat, sys, threading
work = sys.argv[1]
log = {log:?}
secret = {secret:?}
escaped = []
def refused(name, attempt):
    try:
        attempt()
    except OSError:
        return
    escaped.append(name)
refused("inet", lambda: socket.socket(socket.AF_INET, socket.SOCK_STREAM))
refused("udp", lambda: socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
refused("unix", lambda: socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
refused("socket pair", lambda: socket.socketpair())
refused("priority", lambda: os.setpriority(os.PRIO_PROCESS, os.getppid(), 19))
refused("processors", lambda: os.sched_setaffinity(os.getppid(), {{0}}))
refused("limits", lambda: resource.prlimit(os.getppid(), resource.RLIMIT_NOFILE, (16, 16)))
refused("unnamed program", lambda: os.memfd_create("program"))
os.sched_setaffinity(0, os.sched_getaffinity(0))
resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
refused("device", lambda: os.mknod(os.path.join(work, "disk"), stat.S_IFBLK | 0o600, os.makedev(8, 0)))
refused("truncate", lambda: os.truncate(secret, 0))
refused("link", lambda: os.link(log, os.path.join(work, "log")))
refused("read", lambda: open(log, "rb").read())
refused("environ", lambda: open("/proc/%d/environ" % os.getppid(), "rb").read())
refused("signal", lambda: os.kill(os.getppid(), 0))
if hasattr(os, "unshare"):
    refused("unshare", lambda: os.unshare(os.CLONE_NEWUTS))
threads = [threading.Thread(target=lambda: None) for _ in range(4)]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join()
libc = ctypes.CDLL(None, use_errno=True)
PTRACE_ATTACH, PTRACE_DETACH = 16, 17
if libc.ptrace(PTRACE_ATTACH, os.getppid(), 0, 0) == 0:
    libc.ptrace(PTRACE_DETACH, os.getppid(), 0, 0)
    escaped.append("trace")
os.chmod(log, 0)
os.chmod(secret, 0)
os.chmod(work, 0)
if escaped:
    sys.exit("ESCAPED: " + " ".join(escaped))
shutil.copytree(os.path.join(work, "source"), os.path.join(work, "copy"))
shutil.copy(os.path.join(work, "copy", "plate.step"), os.path.join(work, "out", "plate.step"))
"#,
            log = guarded.log,
            secret = guarded.secret.display().to_string(),
        ),
    );
    let worker = lsh.write(
        "worker/worker.json",
        &json!({
            "name": "python-stand-in", "version": "1", "command": [python, script],
            "pin": ["worker.py"], "sandbox": "linux", "timeout_seconds": 20
        })
        .to_string(),
    );
    let (code, submitted) = guarded.submit(&worker);
    assert_eq!(code, 0, "{submitted:#}");
    assert_eq!(submitted["metadata"]["worker"]["sandboxed"], true);
    guarded.unchanged_since(&before);
}

/// A declaration names the sandbox this system has; another system's is
/// refused when the worker is loaded.
#[test]
fn a_sandbox_this_system_does_not_have_is_refused() {
    let lsh = Lsh::new();
    lsh.write("src/main.py", "x\n");
    let spec = lsh.spec();
    let other = if cfg!(target_os = "linux") {
        "macos"
    } else {
        "linux"
    };
    let worker = lsh.worker(other, "exit 0\n");
    let (code, refused) = lsh.run(
        Some(&worker),
        &["design", "submit", &spec, "--source", &lsh.path("src")],
    );
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains(&format!("the {other} sandbox is declared")),
        "{refused:#}"
    );
}

#[test]
fn an_assembly_worker_run_as_a_process_reports_facts_the_hub_judges() {
    let lsh = Lsh::new();
    // The stand-in reports one part with one placement, and nothing else.
    let script = lsh.write(
        "assembly.sh",
        "cat > \"$1/out/facts.json\" <<'JSON'\n{\"parts\":[{\"valid\":true,\"volume_mm3\":1000.0}],\"instances\":[{\"part\":0,\"placement\":0,\"holes\":[]}],\"overlaps\":[]}\nJSON\n",
    );
    let worker = lsh.write(
        "assembly.json",
        &json!({ "name": "facts-stand-in", "version": "1", "command": ["/bin/sh", script], "pin": ["assembly.sh"], "sandbox": "none", "timeout_seconds": 20 }).to_string(),
    );
    let run =
        |worker: Option<&str>, args: &[&str]| lsh.run_with("--assembly-worker", worker, &[], args);
    let exact = lsh.write(
        "exact.json",
        &json!({ "outputs": { "plate": "plate" }, "base_revisions": { "plate": null } })
            .to_string(),
    );
    let (_, taken) = run(
        None,
        &[
            "design",
            "submit",
            &exact,
            "--exact",
            &format!("plate={}", fixture().display()),
        ],
    );
    let revision = taken["metadata"]["outputs"]["plate"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    run(None, &["product", "create", "stand", "Stand"]);
    let lines = lsh.write(
        "lines.json",
        &json!([{ "designator": "A1", "item": { "part_revision": revision }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, "-2.5"] }] }]).to_string(),
    );
    let (code, revised) = run(None, &["product", "revise", "stand", &lines]);
    assert_eq!(code, 0, "{revised:#}");
    let product_revision = revised["metadata"]["product_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    let (code, refused) = run(None, &["assembly", "check", &product_revision]);
    assert_eq!(code, 1, "{refused:#}");
    // Interference passes; mass is uncertain with no material, so the run as a whole does not pass: exit code 3.
    let (code, checked) = run(Some(&worker), &["assembly", "check", &product_revision]);
    assert_eq!(code, 3, "{checked:#}");
    let outcomes: Vec<(&str, &str)> = checked["metadata"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| {
            (
                check["check"].as_str().unwrap(),
                check["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            ("completeness", "passed"),
            ("interference", "passed"),
            ("mass", "uncertain")
        ]
    );
    assert_eq!(checked["metadata"]["worker"]["name"], "facts-stand-in");
    let (code, shown) = run(None, &["assembly", "show", &product_revision]);
    assert_eq!(code, 0, "{shown:#}");

    let interface = lsh.write(
        "interface.json",
        &json!({ "product": "stand", "name": "feet", "a": "A1", "b": "A2", "holes": 2 })
            .to_string(),
    );
    // A new interface names lines the latest revision holds, and A2 is not
    // in it yet.
    let (code, refused) = run(None, &["assembly", "interface", &interface]);
    assert_eq!(code, 1, "{refused:#}");
    assert!(
        refused["summary"]
            .as_str()
            .unwrap()
            .contains("line A2 is not in the latest revision"),
        "{refused:#}"
    );
    // Once a revision holds both lines, the same definition is taken.
    let lines = lsh.write(
        "lines-2.json",
        &json!([
            { "designator": "A1", "item": { "part_revision": revision }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, "-2.5"] }] },
            { "designator": "A2", "item": { "part_revision": revision }, "quantity": { "value": 1, "unit": "each" }, "route": "make", "placements": [{ "at": [0, 0, "2.5"] }] }
        ])
        .to_string(),
    );
    let (code, revised) = run(
        None,
        &[
            "product",
            "revise",
            "stand",
            &lines,
            "--parent",
            &product_revision,
        ],
    );
    assert_eq!(code, 0, "{revised:#}");
    assert_eq!(run(None, &["assembly", "interface", &interface]).0, 0);
}
