#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Barrier};

use harness_core::event::{EventKind, FsEventLog};
use harness_core::research::stock_model::{record_stock_trial, StockTrialSpec};
use harness_core::research::ResearchEvent;
use harness_core::{ActorId, Context, Digest, ExperimentId, Hub, Role, TenantId, HARNESS_COMMIT};
use serde_json::{json, Value};
use tempfile::TempDir;

const CERTAIN: &str = "remaining_certain_mm3";
const POSSIBLE: &str = "remaining_possible_mm3";
const FIXTURE: &str = include_str!("fixtures/stock-trial.json");

struct Harness(TempDir);

impl Harness {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn run(&self, args: &[&str], ok: bool) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .arg("--root")
            .arg(self.0.path())
            .args(["--tenant", "shop", "--actor", "operator"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            ok,
            "stdout: {}; stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn file(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.0.path().join(name);
        std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
        path
    }

    fn open(&self, spec: &Value) {
        let path = self.file("experiment.json", spec);
        self.run(&["research", "open", "e1", path.to_str().unwrap()], true);
    }

    fn simulate(&self, arm: &str, path: &Path, ok: bool) -> Value {
        self.run(
            &[
                "research",
                "simulate-stock",
                "e1",
                "--arm",
                arm,
                path.to_str().unwrap(),
            ],
            ok,
        )
    }

    fn verify(&self) -> Value {
        self.run(&["verify"], true)
    }
}

fn spec(evidence: &str) -> Value {
    json!({
        "title": "Volume comparison",
        "hypothesis": "The alternate path leaves less stock.",
        "subject": "strategy",
        "conditions": {"material": "synthetic"},
        "metrics": {
            CERTAIN: {"unit": "mm3", "better": "lower"},
            POSSIBLE: {"unit": "mm3", "better": "lower"}
        },
        "arms": {"base": {"path": "spot"}, "candidate": {"path": "sweep"}},
        "baseline": "base",
        "criterion": {
            "primary": POSSIBLE,
            "min_improvement_percent": 10,
            "min_trials": 3,
            "evidence": evidence
        }
    })
}

fn stock() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

#[test]
fn a_step_allowing_only_upload_does_not_write_stock_trial_evidence() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    let stock = h.file("stock.json", &stock());
    let procedure = h.file(
        "procedure.json",
        &json!({
            "name": "upload-only",
            "steps": [{ "id": "upload", "title": "Upload", "expects": ["add_artifact"], "required": true }]
        }),
    );
    let registered = h.run(&["run", "procedure", procedure.to_str().unwrap()], true);
    let digest = registered["metadata"]["procedure"].as_str().unwrap();
    let env = h.file("env.json", &json!({}));
    h.run(
        &[
            "run",
            "start",
            "demo",
            "--procedure",
            digest,
            "--env",
            env.to_str().unwrap(),
        ],
        true,
    );
    h.run(&["run", "attempt", "demo", "upload"], true);
    let before = h.verify();
    let command = [
        "--link",
        "demo/upload/1",
        "research",
        "simulate-stock",
        "e1",
        "--arm",
        "base",
        stock.to_str().unwrap(),
    ];
    let refusal = h.run(&command, false);
    assert!(refusal["summary"]
        .as_str()
        .unwrap()
        .contains("research.record_stock_trial"));
    assert_eq!(h.verify(), before);

    h.run(
        &[
            "run",
            "deviate",
            "demo",
            "upload",
            "--kind",
            "changed",
            "--reason",
            "simulate stock",
        ],
        true,
    );
    let accepted = h.run(&command, true);
    assert_eq!(accepted["metadata"]["truth"], "simulated");
}

#[test]
fn records_computed_bounds_with_replayable_evidence() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    let stationary = h.file("stationary.json", &stock());
    let mut sweep = stock();
    sweep["cuts"].as_array_mut().unwrap().push(json!({
        "kind": "sweep",
        "start": {"linear_mm": [0.5, 0, 0], "rotary_deg": []},
        "end": {"linear_mm": [2.5, 0, 0], "rotary_deg": []},
        "subdivisions": 4
    }));
    let sweep = h.file("sweep.json", &sweep);
    let base = h.simulate("base", &stationary, true);
    let candidate = h.simulate("candidate", &sweep, true);
    assert_eq!(candidate["metadata"]["truth"], "simulated");

    let state = h.verify();
    assert_eq!(state["seq"], 5);
    let trials = &state["research"]["experiments"]["e1"]["trials"];
    for (index, reply, lower, upper) in [(0, &base, 1.0, 2.0), (1, &candidate, 0.0, 0.0)] {
        let trial = &trials[index];
        assert_eq!(trial["truth"], "simulated");
        assert_eq!(trial["outcome"]["status"], "completed");
        assert_eq!(
            trial["measurements"],
            json!({CERTAIN: lower, POSSIBLE: upper})
        );
        assert_eq!(trial["evidence"], reply["artifacts"]);
        let hash = trial["evidence"][0].as_str().unwrap();
        assert_eq!(state["artifacts"][hash]["media_type"], "application/json");
        let hub = Hub::open(h.0.path());
        let digest = Digest::parse(hash).unwrap();
        let bytes = hub
            .artifact(&TenantId::parse("shop").unwrap(), &digest)
            .unwrap();
        assert_eq!(Digest::of(&bytes), digest);
        assert!(hub
            .artifact(&TenantId::parse("other-shop").unwrap(), &digest)
            .is_err());
        let evidence: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(evidence["model"], "stock-model/1");
        if let Some(commit) = HARNESS_COMMIT {
            let hash = commit.strip_suffix("-dirty").unwrap_or(commit);
            assert_eq!(hash.len(), 40);
            assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert_eq!(evidence["harness_commit"], json!(HARNESS_COMMIT));
        assert_eq!(evidence["truth"], "simulated");
        assert_eq!(evidence["experiment"], "e1");
        assert_eq!(evidence["arm"], trial["arm"]);
        assert_eq!(
            evidence["input"]["cuts"].as_array().unwrap().len(),
            index + 1
        );
        assert_eq!(
            evidence["initial"],
            json!({"certain_mm3": 3.0, "possible_mm3": 3.0})
        );
        assert_eq!(
            evidence["remaining"],
            json!({"certain_mm3": lower, "possible_mm3": upper})
        );
        assert_eq!(evidence["measurements"], trial["measurements"]);
        assert_eq!(
            evidence["stock_model"]["setup"],
            trial["stock_model"]["setup"]
        );
        assert_eq!(
            evidence["stock_model"]["input"],
            trial["stock_model"]["input"]
        );
        assert_eq!(evidence["remaining"], trial["stock_model"]["remaining"]);
    }

    let repeated = h.simulate("base", &stationary, false);
    assert!(repeated["summary"]
        .as_str()
        .unwrap()
        .contains("already recorded as trial 1"));
    let mut equivalent = stock();
    equivalent["cuts"][0]["joints"]["linear_mm"][2] = json!(-0.0);
    let equivalent = h.file("equivalent.json", &equivalent);
    h.simulate("base", &equivalent, false);
    assert_eq!(h.verify(), state);
    let done = h.run(&["research", "conclude", "e1"], true);
    assert_eq!(done["metadata"]["conclusion"]["baseline"]["counted"], 1);
}

#[test]
fn retry_reuses_evidence_when_only_the_artifact_was_stored() {
    let source = Harness::new();
    source.open(&spec("simulated"));
    let input = source.file("stock.json", &stock());
    let reply = source.simulate("base", &input, true);
    let digest = Digest::parse(reply["artifacts"][0].as_str().unwrap()).unwrap();
    let bytes = Hub::open(source.0.path())
        .artifact(&TenantId::parse("shop").unwrap(), &digest)
        .unwrap();

    let h = Harness::new();
    h.open(&spec("simulated"));
    let cached = h.0.path().join("cached-report.json");
    std::fs::write(&cached, bytes).unwrap();
    h.run(
        &[
            "add-artifact",
            cached.to_str().unwrap(),
            "--media-type",
            "application/json",
        ],
        true,
    );
    assert_eq!(h.verify()["seq"], 2);
    assert_eq!(
        h.simulate("base", &input, true)["artifacts"],
        reply["artifacts"]
    );
    let recorded = h.verify();
    assert_eq!(recorded["seq"], 3);
    h.simulate("base", &input, false);
    assert_eq!(h.verify(), recorded);
}

#[test]
fn refuses_a_changed_setup_or_sweep_resolution_across_arms() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    let mut input = stock();
    input["cuts"] = json!([{
        "kind": "sweep",
        "start": {"linear_mm": [0.5, 0, 0], "rotary_deg": []},
        "end": {"linear_mm": [2.5, 0, 0], "rotary_deg": []},
        "subdivisions": 4
    }]);
    let path = h.file("base.json", &input);
    h.simulate("base", &path, true);
    let before = h.verify();
    let mut coarse = input.clone();
    coarse["divisions"] = json!([1, 1, 1]);
    let mut looser = input.clone();
    looser["tool"]["cutter_radial_tolerance_mm"] = json!([0, 1]);
    let mut wider = input.clone();
    wider["blank"]["outer"][1][0] = json!(4);
    let mut fewer_subdivisions = input.clone();
    fewer_subdivisions["cuts"][0]["subdivisions"] = json!(2);
    let mut mixed_subdivisions = input.clone();
    mixed_subdivisions["cuts"] = json!([input["cuts"][0], fewer_subdivisions["cuts"][0]]);
    for (changed, reason) in [
        (coarse, "same blank, grid"),
        (looser, "same blank, grid"),
        (wider, "same blank, grid"),
        (fewer_subdivisions, "same subdivision count"),
        (mixed_subdivisions, "same subdivision count"),
    ] {
        let path = h.file("candidate.json", &changed);
        let reply = h.simulate("candidate", &path, false);
        assert!(reply["summary"].as_str().unwrap().contains(reason));
        assert_eq!(h.verify(), before);
    }
}

#[test]
fn splitting_the_same_path_cannot_win_on_a_tighter_upper_bound() {
    let h = Harness::new();
    let mut experiment = spec("simulated");
    experiment["metrics"]
        .as_object_mut()
        .unwrap()
        .remove(CERTAIN);
    h.open(&experiment);

    let mut input = stock();
    input["divisions"] = json!([24, 4, 1]);
    for point in input["tool"]["cutter"]["segment"]["profile"]
        .as_array_mut()
        .unwrap()
    {
        point["radius_mm"] = json!(0.5);
    }
    let sweep = |start, end| {
        json!({
            "kind": "sweep",
            "start": {"linear_mm": [start, 0, 0], "rotary_deg": []},
            "end": {"linear_mm": [end, 0, 0], "rotary_deg": []},
            "subdivisions": 1
        })
    };
    for z in [8, 9, 10] {
        let above_stock = json!({
            "kind": "stationary", "joints": {"linear_mm": [0.5, 0, z], "rotary_deg": []}
        });
        input["cuts"] = json!([sweep(0.5, 2.5), above_stock]);
        let path = h.file("base.json", &input);
        h.simulate("base", &path, true);
        input["cuts"] = json!([
            sweep(0.5, 1.0),
            sweep(1.0, 1.5),
            sweep(1.5, 2.0),
            sweep(2.0, 2.5),
            above_stock
        ]);
        let path = h.file("candidate.json", &input);
        h.simulate("candidate", &path, true);
    }
    let result = h.run(&["research", "conclude", "e1"], true);
    let conclusion = &result["metadata"]["conclusion"];
    let baseline = &conclusion["baseline"];
    let candidate = &conclusion["candidates"][0];
    assert_eq!(conclusion["rule"], "stock-separated-mean-bounds/1");
    assert_eq!(baseline["counted"], 3);
    assert_eq!(candidate["counted"], 3);
    assert!(baseline["std_dev"].is_null());
    assert!(candidate["std_dev"].is_null());
    assert_eq!(
        baseline["stock_mean_bounds"],
        json!({"certain_mm3": 0.0, "possible_mm3": 2.25})
    );
    assert_eq!(
        candidate["stock_mean_bounds"],
        json!({"certain_mm3": 0.0, "possible_mm3": 1.625})
    );
    assert_eq!(candidate["verdict"], "inconclusive");
    assert!(candidate["improvement_percent"].is_null());
    assert!(candidate["reasons"][0]
        .as_str()
        .unwrap()
        .contains("overlap or touch"));
    h.run(
        &[
            "research",
            "promote",
            "e1",
            "--arm",
            "candidate",
            "--practice",
            "split-path",
            "--statement",
            "Prefer the split path.",
        ],
        false,
    );
}

#[test]
fn stock_statistics_bound_minimum_and_maximum_independently_of_the_primary() {
    let h = Harness::new();
    let mut experiment = spec("simulated");
    experiment["metrics"]
        .as_object_mut()
        .unwrap()
        .remove(CERTAIN);
    h.open(&experiment);
    let spot = h.file("spot.json", &stock());
    h.simulate("base", &spot, true);
    let mut no_cut = stock();
    no_cut["cuts"][0]["joints"]["linear_mm"][2] = json!(8);
    let no_cut = h.file("no-cut.json", &no_cut);
    h.simulate("base", &no_cut, true);

    let result = h.run(&["research", "conclude", "e1"], true);
    let conclusion = &result["metadata"]["conclusion"];
    let baseline = &conclusion["baseline"];
    let candidate = &conclusion["candidates"][0];
    assert_eq!(baseline["counted"], 2);
    assert_eq!(candidate["counted"], 0);
    for stat in ["mean", "min", "max", "std_dev"] {
        assert_eq!(baseline[stat], Value::Null);
        assert_eq!(candidate[stat], Value::Null);
    }
    for (stat, lower, upper) in [
        ("stock_mean_bounds", 2.0, 2.5),
        ("stock_min_bounds", 1.0, 2.0),
        ("stock_max_bounds", 3.0, 3.0),
    ] {
        assert_eq!(
            baseline[stat],
            json!({"certain_mm3": lower, "possible_mm3": upper})
        );
        assert!(candidate.get(stat).is_none());
    }
    assert_eq!(candidate["verdict"], "inconclusive");
}

#[test]
fn comparable_distinct_runs_can_promote_a_simulated_practice() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    for x in [0.48, 0.5, 0.52] {
        let mut input = stock();
        input["cuts"][0]["joints"]["linear_mm"][0] = json!(x);
        let path = h.file("base.json", &input);
        h.simulate("base", &path, true);
        input["cuts"] = json!([{
            "kind": "sweep",
            "start": {"linear_mm": [x, 0, 0], "rotary_deg": []},
            "end": {"linear_mm": [2.5, 0, 0], "rotary_deg": []},
            "subdivisions": 4
        }]);
        let path = h.file("candidate.json", &input);
        h.simulate("candidate", &path, true);
    }
    let done = h.run(&["research", "conclude", "e1"], true);
    let conclusion = &done["metadata"]["conclusion"];
    assert_eq!(conclusion["rule"], "stock-separated-mean-bounds/1");
    assert_eq!(conclusion["baseline"]["counted"], 3);
    assert_eq!(conclusion["candidates"][0]["counted"], 3);
    assert!(conclusion["baseline"]["std_dev"].is_null());
    assert!(conclusion["candidates"][0]["std_dev"].is_null());
    assert_eq!(conclusion["candidates"][0]["verdict"], "supported");
    assert_eq!(conclusion["candidates"][0]["improvement_percent"], 100.0);
    assert!(!conclusion["candidates"][0]["reasons"][0]
        .as_str()
        .unwrap()
        .contains("noise"));
    h.run(
        &[
            "research",
            "promote",
            "e1",
            "--arm",
            "candidate",
            "--practice",
            "use-sweep",
            "--statement",
            "Use the sweep when comparing simulated remaining-volume bounds.",
        ],
        true,
    );
    let verified = h.verify();
    let practice = &verified["research"]["practices"]["use-sweep"];
    assert_eq!(practice["evidence"], "simulated");
    assert_eq!(practice["rule"], "stock-separated-mean-bounds/1");
    assert!(practice["result"]["std_dev"].is_null());
    assert!(practice["baseline"]["std_dev"].is_null());
    for stat in ["stock_mean_bounds", "stock_min_bounds", "stock_max_bounds"] {
        assert!(practice["result"][stat].is_object());
        assert_eq!(practice["result"][stat], conclusion["candidates"][0][stat]);
        assert_eq!(practice["baseline"][stat], conclusion["baseline"][stat]);
    }
    let listed = h.run(&["research", "practices"], true);
    assert_eq!(listed["use-sweep"]["rule"], "stock-separated-mean-bounds/1");
}

#[test]
fn cannot_mix_completed_stock_and_external_simulated_trials_in_either_order() {
    for stock_first in [true, false] {
        let h = Harness::new();
        h.open(&spec("simulated"));
        let input = h.file("stock.json", &stock());
        let external = h.file("report.json", &json!({"source": "external simulation"}));
        let report = h.run(
            &[
                "add-artifact",
                external.to_str().unwrap(),
                "--media-type",
                "application/json",
            ],
            true,
        );
        let manual = [
            "research",
            "trial",
            "e1",
            "--arm",
            "candidate",
            "--attempt",
            "1",
            "--truth",
            "simulated",
            "--measure",
            "remaining_possible_mm3=1",
            "--evidence",
            report["artifacts"][0].as_str().unwrap(),
        ];
        let (before, refusal) = if stock_first {
            h.simulate("base", &input, true);
            (h.verify(), h.run(&manual, false))
        } else {
            h.run(&manual, true);
            (h.verify(), h.simulate("base", &input, false))
        };
        assert!(refusal["summary"].as_str().unwrap().contains("cannot mix"));
        assert_eq!(h.verify(), before);
    }
}

#[test]
fn accepts_round_stock_and_records_only_declared_metrics() {
    let h = Harness::new();
    let mut experiment = spec("simulated");
    experiment["metrics"]
        .as_object_mut()
        .unwrap()
        .remove(CERTAIN);
    h.open(&experiment);
    let mut input = stock();
    let extent = json!({"min_axial_mm": 1, "max_axial_mm": 2, "radius_mm": 0.5});
    input["blank"] = json!({
        "kind": "round_bar", "origin_mm": [0.5, 0, 0], "axis": [0, 0, 1],
        "inner": extent, "outer": extent
    });
    input["divisions"] = json!([1, 1, 1]);
    let input = h.file("round.json", &input);
    h.simulate("base", &input, true);
    let state = h.verify();
    assert_eq!(
        state["research"]["experiments"]["e1"]["trials"][0]["measurements"],
        json!({POSSIBLE: 0.0})
    );
}

#[test]
fn measured_verdict_excludes_a_stock_trial() {
    let h = Harness::new();
    h.open(&spec("measured"));
    let input = h.file("stock.json", &stock());
    let reply = h.simulate("candidate", &input, true);
    assert!(reply["findings"][0]
        .as_str()
        .unwrap()
        .contains("kept but not counted"));
    for (arm, value) in [("base", "2"), ("candidate", "1")] {
        let measure = format!("{POSSIBLE}={value}");
        // The stock trial above was the candidate's first try.
        let taken = u32::from(arm == "candidate");
        for round in 1..=3 {
            let attempt = (taken + round).to_string();
            // One measurement is one trial, so each has a report of its own.
            let measured = h.file(
                "measurement.json",
                &json!({"fixture": "measurement report", "arm": arm, "cut": round}),
            );
            let report = h.run(
                &[
                    "add-artifact",
                    measured.to_str().unwrap(),
                    "--media-type",
                    "application/json",
                ],
                true,
            );
            h.run(
                &[
                    "research",
                    "trial",
                    "e1",
                    "--arm",
                    arm,
                    "--attempt",
                    &attempt,
                    "--truth",
                    "measured",
                    "--measure",
                    &measure,
                    "--evidence",
                    report["artifacts"][0].as_str().unwrap(),
                ],
                true,
            );
        }
    }
    let done = h.run(&["research", "conclude", "e1"], true);
    let conclusion = &done["metadata"]["conclusion"];
    assert_eq!(conclusion["rule"], "mean-threshold-2se/1");
    let summary = &conclusion["candidates"][0];
    assert_eq!(summary["counted"], 3);
    assert_eq!(summary["excluded"], 1);
    assert_eq!(summary["verdict"], "supported");
    assert_eq!(summary["improvement_percent"], 50.0);
    assert_eq!(summary["mean"], 1.0);
    assert_eq!(summary["min"], 1.0);
    assert_eq!(summary["max"], 1.0);
    assert_eq!(summary["std_dev"], 0.0);
    assert!(summary.get("stock_mean_bounds").is_none());
    assert!(summary.get("stock_min_bounds").is_none());
    assert!(summary.get("stock_max_bounds").is_none());
    assert!(summary["reasons"][0]
        .as_str()
        .unwrap()
        .contains("clear of noise"));
}

#[test]
fn bad_cut_unknown_arm_and_concluded_experiment_leave_no_evidence() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    let before = h.verify();
    let input = h.file("stock.json", &stock());
    let reply = h.simulate("unknown", &input, false);
    assert!(reply["summary"].as_str().unwrap().contains("not an arm"));

    let mut bad = stock();
    bad["cuts"].as_array_mut().unwrap().push(json!({
        "kind": "stationary",
        "joints": {"linear_mm": [1, 0, 0], "rotary_deg": [10]}
    }));
    let bad = h.file("bad.json", &bad);
    let reply = h.simulate("base", &bad, false);
    assert!(reply["summary"].as_str().unwrap().contains("cut 2"));
    assert_eq!(h.verify(), before);

    h.run(&["research", "conclude", "e1"], true);
    let before = h.verify();
    let reply = h.simulate("base", &input, false);
    assert!(reply["summary"].as_str().unwrap().contains("concluded"));
    assert_eq!(h.verify(), before);
}

#[test]
fn incompatible_experiments_leave_no_evidence() {
    for (experiment, reason) in [
        (
            {
                let mut s = spec("simulated");
                s["metrics"][POSSIBLE]["unit"] = json!("cm3");
                s
            },
            "must use unit mm3",
        ),
        (
            {
                let mut s = spec("simulated");
                s["metrics"]["force_n"] = json!({"unit": "N", "better": "lower"});
                s["criterion"]["limits"] = json!([{"metric": "force_n", "max": 2}]);
                s
            },
            "does not report the required metric force_n",
        ),
    ] {
        let h = Harness::new();
        h.open(&experiment);
        let before = h.verify();
        let input = h.file("stock.json", &stock());
        let reply = h.simulate("base", &input, false);
        assert!(reply["summary"].as_str().unwrap().contains(reason));
        assert_eq!(h.verify(), before);
    }
}

#[test]
fn refuses_a_misspelled_measured_gauge_instead_of_using_the_nominal_gauge() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    let before = h.verify();
    let mut input = stock();
    input["tool"]["settings"] = json!({"measured_guage_mm": 3.25, "measured_tolerance_mm": 1.25});
    let path = h.file("stock.json", &input);
    let reply = h.simulate("base", &path, false);
    assert!(reply["summary"]
        .as_str()
        .unwrap()
        .contains("unknown field `measured_guage_mm`"));
    assert_eq!(h.verify(), before);

    input["tool"]["settings"] = json!({"measured_gauge_mm": 3.25, "measured_tolerance_mm": 1.25});
    let path = h.file("stock.json", &input);
    h.simulate("base", &path, true);
    let state = h.verify();
    assert_eq!(
        state["research"]["experiments"]["e1"]["trials"][0]["measurements"][POSSIBLE],
        3.0
    );
}

#[test]
fn oversized_sweep_and_forged_truth_write_nothing() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    let before = h.verify();
    let mut input = stock();
    input["divisions"] = json!([128, 128, 128]);
    input["cuts"] = json!([{
        "kind": "sweep",
        "start": {"linear_mm": [0.5, 0, 0], "rotary_deg": []},
        "end": {"linear_mm": [1.5, 0, 0], "rotary_deg": []},
        "subdivisions": 32
    }]);
    let path = h.file("stock.json", &input);
    let reply = h.simulate("base", &path, false);
    assert!(reply["summary"]
        .as_str()
        .unwrap()
        .contains("stock trial work"));
    let mut input = stock();
    input["truth"] = json!("measured");
    let path = h.file("stock.json", &input);
    let reply = h.simulate("base", &path, false);
    assert!(reply["summary"].as_str().unwrap().contains("unknown field"));
    assert_eq!(h.verify(), before);
}

#[test]
fn concurrent_stock_trials_commit_artifact_and_trial_atomically() {
    let h = Harness::new();
    h.open(&spec("simulated"));
    let root = h.0.path().to_path_buf();
    let tenant = TenantId::parse("shop").unwrap();
    let experiment = ExperimentId::parse("e1").unwrap();

    // Two concurrent identical inputs on the same arm: exactly one commits,
    // and the refused one leaves no orphan artifact in the log.
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for actor in ["worker-a", "worker-b"] {
        let root = root.clone();
        let tenant = tenant.clone();
        let experiment = experiment.clone();
        let barrier = Arc::clone(&barrier);
        let parsed: StockTrialSpec = serde_json::from_value(stock()).unwrap();
        handles.push(std::thread::spawn(move || {
            let hub = Hub::open(&root);
            let ctx = Context {
                tenant,
                actor: ActorId::parse(actor).unwrap(),
                role: Role::Staff,
                run: None,
            };
            barrier.wait();
            record_stock_trial(&hub, &ctx, experiment, "base".into(), &parsed)
        }));
    }
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    let ok_count = results
        .iter()
        .filter(|res| matches!(res, Ok(r) if r.ok))
        .count();
    assert_eq!(ok_count, 1);
    let state = h.verify();
    assert_eq!(state["seq"], 3);
    assert_eq!(state["artifacts"].as_object().unwrap().len(), 1);
    assert_eq!(
        state["research"]["experiments"]["e1"]["trials"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Two concurrent distinct inputs across arms: both commit as atomic
    // (ArtifactAdded, TrialRecorded) pairs with matching timestamps.
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for (actor, arm, x) in [("worker-a", "base", 0.52), ("worker-b", "candidate", 0.54)] {
        let root = root.clone();
        let tenant = tenant.clone();
        let experiment = experiment.clone();
        let barrier = Arc::clone(&barrier);
        let mut input = stock();
        input["cuts"][0]["joints"]["linear_mm"][0] = json!(x);
        let parsed: StockTrialSpec = serde_json::from_value(input).unwrap();
        handles.push(std::thread::spawn(move || {
            let hub = Hub::open(&root);
            let ctx = Context {
                tenant,
                actor: ActorId::parse(actor).unwrap(),
                role: Role::Staff,
                run: None,
            };
            barrier.wait();
            record_stock_trial(&hub, &ctx, experiment, arm.into(), &parsed)
        }));
    }
    for handle in handles {
        let reply = handle.join().unwrap().unwrap();
        assert!(reply.ok, "{}", reply.summary);
    }

    let state = h.verify();
    assert_eq!(state["seq"], 7);
    assert_eq!(state["artifacts"].as_object().unwrap().len(), 3);
    let events = FsEventLog::new(&root).read(&tenant).unwrap();
    assert_eq!(events.len(), 7);
    for pair in events[1..].as_chunks::<2>().0 {
        let (EventKind::ArtifactAdded { artifact, .. }, EventKind::Research { record }) =
            (&pair[0].body.kind, &pair[1].body.kind)
        else {
            panic!("expected consecutive ArtifactAdded and TrialRecorded events");
        };
        let ResearchEvent::TrialRecorded { evidence, .. } = record else {
            panic!("expected TrialRecorded after ArtifactAdded");
        };
        assert_eq!(evidence, std::slice::from_ref(artifact));
        assert_eq!(pair[0].body.at_ms, pair[1].body.at_ms);
    }
}
