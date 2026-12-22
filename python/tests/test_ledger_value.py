"""Ledger-value tooling through the real tenant-scoped CLI."""

import contextlib
import io
import json
import sys

from lightspeed_agent import Hub
from lightspeed_agent.cli import main as run_plan
from lightspeed_agent.ledger_value import main, measure

from .support import HubCase, REPO, spec


TIMED_TRIAL = """
import json, os, sys
from pathlib import Path

request = json.load(sys.stdin)
times = json.loads(sys.argv[1])[request["arm"]]
note = f"Synthetic test timing {request['arm']} {request['attempt']}"
Path(os.environ["LSH_TRIAL_DIR"], "test-notes.txt").write_text(note)
print(json.dumps({
    "truth": request["truth"],
    "measurements": {
        "reconstruct_failed_run_s": times[request["attempt"] - 1],
        "completed_run_share": 1,
        "find_affected_runs_s": 50,
        "approval_wait_ms": 500,
    },
    "evidence": [{"path": "test-notes.txt", "media_type": "text/plain"}],
}))
"""


class LedgerValue(HubCase):
    def invoke(self, cli, *args, hub=None):
        hub = self.hub if hub is None else hub
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            code = cli([
                *args, f"--root={hub.root}", f"--tenant={hub.tenant}", f"--actor={hub.actor}",
                f"--lsh={hub.lsh}",
            ])
        return code, json.loads(stdout.getvalue())

    def test_plan_template_refuses_each_unset_criterion_before_writing(self):
        keys = ("min_improvement_percent", "min_trials")
        plan = {
            "experiment": "unconfigured",
            "trial_command": ["must-not-run"],
            "run": {"id": "unconfigured-run"},
        }
        path = self.folder / "partly-filled.json"
        for unset in (keys, keys[:1], keys[1:]):
            with self.subTest(unset=unset):
                plan["spec"] = spec(**dict.fromkeys(unset))
                path.write_text(json.dumps(plan))
                code, out = self.invoke(run_plan, str(path))
                self.assertEqual(code, 1)
                self.assertTrue(out["error"].endswith(", ".join(unset)), out)
                self.assertFalse(self.root.exists())

    def test_measure_reports_the_tier_from_the_hub_conclusion(self):
        plan = json.loads((REPO / "python" / "plans" / "ledger-value.json").read_text())
        self.assertEqual(plan["tiers"], {"silver": 20, "gold": 30})
        criterion = plan["spec"]["criterion"]
        self.assertEqual(criterion["min_improvement_percent"], plan["tiers"]["silver"])
        self.assertEqual(criterion["min_trials"], 3)
        path = self.folder / "plan.json"
        for tier, baseline, ledger, verdict, improvement in [
            ("gold", 100, [70, 70, 70], "supported", 30),
            ("silver", 100, [80, 80, 80], "supported", 20),
            ("none", 100, [81, 81, 81], "not_supported", 19),
            ("none", 100, [0, 0, 150], "inconclusive", 50),
            (None, 0, [0, 0, 0], "inconclusive", None),
        ]:
            with self.subTest(tier=tier, verdict=verdict):
                hub = Hub(self.folder / verdict / str(improvement), "acme", "agent-1", lsh=self.hub.lsh)
                times = json.dumps({"baseline": [baseline] * 3, "ledger": ledger})
                plan["trial_command"] = [sys.executable, "-c", TIMED_TRIAL, times]
                path.write_text(json.dumps(plan))
                code, report = self.invoke(run_plan, str(path), hub=hub)
                self.assertEqual(code, 0, report)
                self.assertEqual(len(report["trials_recorded"]), 6)
                candidate, = report["conclusion"]["candidates"]
                self.assertEqual(candidate["verdict"], verdict)
                self.assertEqual(candidate["improvement_percent"], improvement)
                before = hub.verify()
                code, measured = self.invoke(main, "measure", hub=hub)
                if improvement is None:
                    self.assertEqual(code, 1, measured)
                    self.assertIn("no recorded improvement percentage", measured["error"])
                else:
                    self.assertEqual(code, 0, measured)
                    self.assertEqual(measured["tier"], tier)
                self.assertEqual(hub.verify(), before)

    def test_a_weaker_rule_than_the_one_set_earns_no_tier(self):
        plan = json.loads((REPO / "python" / "plans" / "ledger-value.json").read_text())
        for name, change, ledger in (
            ("simulated", {"evidence": "simulated"}, 70),
            ("small", {"min_improvement_percent": 1}, 95),
            ("other-metric", {"primary": "find_affected_runs_s", "min_improvement_percent": 1}, 70),
        ):
            with self.subTest(name=name):
                hub = Hub(self.folder / name, "acme", "agent-1", lsh=self.hub.lsh)
                spec_ = {**plan["spec"], "criterion": {**plan["spec"]["criterion"], **change}}
                times = json.dumps({"baseline": [100] * 3, "ledger": [ledger] * 3})
                source = TIMED_TRIAL.replace('"find_affected_runs_s": 50', '"find_affected_runs_s": times[0]')
                path = self.folder / f"{name}.json"
                path.write_text(json.dumps({**plan, "spec": spec_, "trial_command": [sys.executable, "-c", source, times]}))
                code, report = self.invoke(run_plan, str(path), hub=hub)
                self.assertEqual((code, report["conclusion"]["candidates"][0]["verdict"]), (0, "supported"), report)
                code, measured = self.invoke(main, "measure", hub=hub)
                self.assertEqual((code, measured["tier"]), (0, "none"))

    def test_seed_failure_has_an_incomplete_receipt_and_does_not_overwrite_a_root(self):
        code, out = self.invoke(main, "seed-failure")
        self.assertEqual(code, 0, out)
        self.assertEqual(out["outcome"], "incomplete")
        receipt = self.hub.show_run(out["run"])
        self.assertEqual(receipt["reasons"], [{"kind": "no_observed_completion", "step": "trial"}])
        trial, = receipt["attempts"]["trial"]
        self.assertEqual(trial["finish"]["outcome"], "failed")
        self.assertEqual(trial["finish"]["reason"], "measurement report did not arrive")
        self.assertEqual(len(trial["linked_artifacts"]), 1)
        before = self.hub.verify()
        self.assertEqual(before["ledger"]["runs"][out["run"]]["receipt"], out["receipt"])
        code, out = self.invoke(main, "seed-failure")
        self.assertEqual(code, 1)
        self.assertIn("new or empty --root", out["error"])
        self.assertEqual(self.hub.verify(), before)

    def test_measure_orders_finished_runs_by_start_and_uses_the_seen_event_in_this_tenant(self):
        other = Hub(self.root, "other", "agent-1", lsh=self.hub.lsh)
        procedure = {
            "name": "proof", "parent": None, "steps": [{
                "id": "upload", "title": "Upload", "expects": ["add_artifact"], "required": True,
            }],
        }
        action = "a" * 64

        def approve(hub, run, decision):
            seen = hub.show_run(run)["state"]["last_event_seq"]
            hub._command([
                "run", "approve", run, "--action", action, "--seen", str(seen),
                "--decision", decision, "--reason", "Test decision",
            ]).require()
            return seen

        other_digest = other.register_procedure(procedure).require().metadata["procedure"]
        other.start_run("other-run", other_digest, {}).require()
        approve(other, "other-run", "approve")
        other.finish_run("other-run").require()
        empty = measure(self.hub)
        self.assertIsNone(empty["tier"])
        self.assertEqual(empty["run_completion"], {"count": 0, "completed": 0, "share": None, "runs": []})
        self.assertEqual(empty["approval_wait"], {"count": 0, "approvals": []})

        digest = self.hub.register_procedure(procedure).require().metadata["procedure"]
        for run in ("z-first", "open", "a-last"):
            self.hub.start_run(run, digest, {}).require()
        first_seen = approve(self.hub, "z-first", "approve")
        second_seen = approve(self.hub, "a-last", "reject")
        attempt = self.hub.start_attempt("a-last", "upload").require().metadata["attempt"]
        item = self.evidence()
        self.hub.linked("a-last", "upload", attempt).add_artifact(item.path, item.media_type).require()
        self.hub.finish_attempt("a-last", "upload", "completed").require()
        self.hub.finish_run("a-last").require()
        self.hub.finish_run("z-first").require()

        # Independently check the query against the actual, hash-verified event timestamps.
        before = self.hub.verify()
        events = {
            event["seq"]: event
            for line in (self.root / "acme" / "events.jsonl").read_text().splitlines()
            for event in [json.loads(line)]
        }
        samples = []
        decisions = [
            event for event in events.values()
            if event["kind"].get("record", {}).get("kind") == "approval_decided"
        ]
        self.assertEqual(len(decisions), 2)
        for run, decision, seen in zip(("z-first", "a-last"), decisions, (first_seen, second_seen)):
            at_ms = events[seen]["at_ms"]
            elapsed = decision["at_ms"] - at_ms
            samples.append({
                "run": run, "seq": decision["seq"], "seen": seen, "seen_at_ms": at_ms,
                "decision_at_ms": decision["at_ms"], "wait_ms": elapsed if elapsed >= 0 else None,
            })
        code, out = self.invoke(main, "measure")
        self.assertEqual(code, 0, out)
        self.assertEqual(out["run_completion"], {
            "count": 2, "completed": 1, "share": 0.5, "runs": [
                {"run": "z-first", "outcome": "incomplete"},
                {"run": "a-last", "outcome": "completed"},
            ],
        })
        self.assertEqual(out["approval_wait"], {"count": 2, "approvals": samples})
        code, limited = self.invoke(main, "measure", "--limit", "1")
        self.assertEqual(code, 0, limited)
        self.assertEqual(limited["run_completion"], {
            "count": 1, "completed": 0, "share": 0.0, "runs": out["run_completion"]["runs"][:1],
        })
        self.assertEqual(limited["approval_wait"], {"count": 1, "approvals": samples[:1]})
        self.assertEqual(self.hub.verify(), before)

    def test_measure_rejects_boolean_and_non_positive_limits(self):
        for bad in (True, False, 0, -5):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                measure(self.hub, bad)
