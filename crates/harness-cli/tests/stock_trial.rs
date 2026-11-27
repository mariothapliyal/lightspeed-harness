#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

use harness_core::{Digest, Hub, TenantId};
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
    }

    let repeated = h.simulate("base", &stationary, true);
    assert_eq!(repeated["artifacts"], base["artifacts"]);
    assert_eq!(h.verify()["artifacts"].as_object().unwrap().len(), 2);
    let done = h.run(&["research", "conclude", "e1"], true);
    assert_eq!(done["metadata"]["conclusion"]["baseline"]["counted"], 2);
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
    let done = h.run(&["research", "conclude", "e1"], true);
    let summary = &done["metadata"]["conclusion"]["candidates"][0];
    assert_eq!(summary["counted"], 0);
    assert_eq!(summary["excluded"], 1);
    assert_eq!(summary["verdict"], "inconclusive");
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
