"""Ledger-value tooling through the real tenant-scoped CLI."""

import contextlib
import io
import json

from lightspeed_agent import Hub
from lightspeed_agent.cli import main as run_plan
from lightspeed_agent.ledger_value import main, measure

from .support import HubCase, REPO


class LedgerValue(HubCase):
    def invoke(self, cli, *args):
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            code = cli([
                *args, f"--root={self.root}", "--tenant=acme", "--actor=agent-1",
                f"--lsh={self.hub.lsh}",
            ])
        return code, json.loads(stdout.getvalue())

    def test_plan_template_refuses_each_unset_criterion_before_writing(self):
        template = REPO / "python" / "plans" / "ledger-value.json"
        code, out = self.invoke(run_plan, str(template))
        self.assertEqual(code, 1)
        self.assertIn("min_improvement_percent, min_trials", out["error"])
        plan = json.loads(template.read_text())
        plan["trial_command"] = ["must-not-run"]
        path = self.folder / "partly-filled.json"
        for key in ("min_improvement_percent", "min_trials"):
            with self.subTest(key=key):
                plan["spec"]["criterion"].update(min_improvement_percent=10, min_trials=3)
                plan["spec"]["criterion"][key] = None
                path.write_text(json.dumps(plan))
                code, out = self.invoke(run_plan, str(path))
                self.assertEqual(code, 1)
                self.assertTrue(out["error"].endswith(key), out)
                self.assertFalse(self.root.exists())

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
