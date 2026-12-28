import unittest
from decimal import Decimal

from lightspeed_agent import HubError, Refused, ToolResult
from lightspeed_agent.hub import Hub, number_text

from .support import HubCase, lsh_path, spec


class NumberText(unittest.TestCase):
    def test_numbers_keep_every_digit(self):
        self.assertEqual(number_text(0.1), "0.1")
        self.assertEqual(number_text(80), "80")
        self.assertEqual(number_text(Decimal("1.50")), "1.50")
        self.assertEqual(float(number_text(1 / 3)), 1 / 3)

    def test_things_that_are_not_finite_numbers_are_refused(self):
        for bad in (True, "80", None, float("nan"), float("inf"), Decimal("NaN")):
            with self.assertRaises(ValueError, msg=repr(bad)):
                number_text(bad)


class Timeout(unittest.TestCase):
    def test_the_hub_waits_longer_than_any_declared_worker(self):
        # A command that runs a worker must not be stopped before the worker's
        # own limit, or the worker is left running with no limit at all.
        import json
        import pathlib

        workers = pathlib.Path(__file__).resolve().parents[1] / "workers"
        longest = max(
            json.loads(path.read_text(encoding="utf-8"))["timeout_seconds"] for path in workers.glob("*.json")
        )
        self.assertGreater(Hub("/tmp", "acme", "agent-1", lsh="lsh").timeout_s, 2 * longest)


class ResultShape(unittest.TestCase):
    def test_an_answer_outside_the_standard_shape_is_an_error(self):
        with self.assertRaises(HubError):
            ToolResult.from_json({"ok": True, "summary": "fine"})
        with self.assertRaises(HubError):
            ToolResult.from_json(["ok"])
        base = {
            "ok": True,
            "summary": "fine",
            "artifacts": [],
            "findings": [],
            "next_actions": [],
            "recovery_hint": None,
            "metadata": {},
        }
        for bad in (
            {"artifacts": "not-a-list"},
            {"artifacts": [123]},
            {"findings": {"a": 1}},
            {"next_actions": [None]},
            {"recovery_hint": 42},
            {"metadata": []},
        ):
            with self.subTest(bad=bad), self.assertRaises(HubError):
                ToolResult.from_json({**base, **bad})


class HubCommands(HubCase):
    def test_a_command_returns_the_hubs_result(self):
        result = self.hub.open_experiment("e1", spec())
        self.assertTrue(result.ok)
        self.assertEqual(result.metadata["experiment"], "e1")
        self.assertEqual(self.hub.experiment("e1")["trials"], [])
        self.assertIsNone(self.hub.experiment("e2"))

    def test_a_refusal_is_returned_and_raised_only_on_require(self):
        self.hub.open_experiment("e1", spec()).require()
        again = self.hub.open_experiment("e1", spec())
        self.assertFalse(again.ok)
        self.assertIn("already exists", again.summary)
        with self.assertRaises(Refused) as caught:
            again.require()
        self.assertIn("Nothing was changed", str(caught.exception))

    def test_values_that_look_like_flags_reach_the_hub_as_values(self):
        self.hub.open_experiment("e1", spec()).require()
        digest = self.hub.add_artifact(self.evidence().path, "text/plain").require().artifacts[0]
        refused = self.hub.record_trial("e1", arm="--note", attempt=1, truth="simulated", evidence=[digest])
        self.assertIn("--note is not an arm", refused.summary)
        recorded = self.hub.record_trial(
            "e1",
            arm="offset",
            attempt=1,
            truth="simulated",
            measurements={"cycle_time_s": -1.5, "roughness_ra_um": 1},
            evidence=[digest],
            note="--failed",
        ).require()
        self.assertEqual(recorded.metadata["trial"], 1)
        trial = self.hub.experiment("e1")["trials"][0]
        self.assertEqual(trial["note"], "--failed")
        self.assertEqual(trial["outcome"], {"status": "completed"})
        self.assertEqual(trial["measurements"]["cycle_time_s"], -1.5)
        self.assertEqual(trial["actor"], "agent-1")

    def test_a_bad_measurement_is_refused_before_lsh_is_run(self):
        hub = Hub(self.root, "acme", "agent-1", lsh="/no/such/lsh")
        with self.assertRaises(ValueError):
            hub.record_trial("e1", arm="a", attempt=1, truth="simulated", measurements={"t": float("nan")})
        with self.assertRaises(ValueError):
            hub.record_trial("e1", arm="a", attempt=1, truth="simulated", measurements={"t=1": 2})
        for attempt in (-1, 0, 1.0, "1", True, None):
            with self.assertRaises(ValueError):
                hub.record_trial("e1", arm="a", attempt=attempt, truth="simulated")

    def test_a_missing_program_or_a_usage_error_is_a_hub_error(self):
        with self.assertRaises(HubError):
            Hub(self.root, "acme", "agent-1", lsh="/no/such/lsh").state()
        with self.assertRaises(HubError):
            self.hub._ask(["research", "no-such-command"])

    def test_a_read_the_hub_cannot_serve_is_raised(self):
        with self.assertRaises(Refused):
            Hub(self.root, "Not A Tenant", "agent-1", lsh=lsh_path()).state()
        with self.assertRaises(Refused):
            self.hub.practices(subject="colour")

    def test_experiment_uses_scoped_query_without_calling_state(self):
        from unittest import mock

        self.hub.open_experiment("e1", spec()).require()
        expected = self.hub.state()["research"]["experiments"]["e1"]

        with mock.patch.object(self.hub, "state", side_effect=AssertionError("state() must not be called")):
            self.assertEqual(self.hub.experiment("e1"), expected)
            self.assertIsNone(self.hub.experiment("missing-exp"))

    def test_session_recovers_after_child_exit_and_fails_if_retry_fails(self):
        self.hub.open_experiment("e1", spec()).require()
        first_proc = self.hub._session._proc
        self.assertIsNotNone(first_proc)
        first_pid = first_proc.pid

        # Terminate the warm lsh child process between calls.
        first_proc.terminate()
        first_proc.wait(timeout=5)

        found = self.hub.experiment("e1")
        self.assertIsNotNone(found)
        self.assertEqual(found["spec"]["title"], spec()["title"])
        second_proc = self.hub._session._proc
        self.assertIsNotNone(second_proc)
        self.assertNotEqual(second_proc.pid, first_pid)

        # If the retry itself cannot start, HubError is raised.
        second_proc.terminate()
        second_proc.wait(timeout=5)
        self.hub.lsh = "/no/such/lsh"
        with self.assertRaises(HubError):
            self.hub.experiment("e1")

    def test_linked_hub_shares_one_child_process_and_context_manager_closes_it(self):
        with Hub(self.root, "acme", "agent-1", lsh=lsh_path()) as hub:
            hub.open_experiment("e1", spec()).require()
            parent_proc = hub._session._proc
            self.assertIsNotNone(parent_proc)
            linked = hub.linked("r1", "open", 1)
            self.assertIs(linked._session, hub._session)
            # Read-only query on linked hub uses linked=False, still reusing the same child.
            self.assertIsNotNone(linked.experiment("e1"))
            self.assertIs(hub._session._proc, parent_proc)
        self.assertIsNone(hub._session._proc)
        self.assertIsNotNone(parent_proc.poll())

    def test_twenty_rounds_over_2000_prior_events_uses_one_lsh_process_and_zero_state_calls(self):
        import subprocess
        from unittest import mock

        from lightspeed_agent import ExperimentRunner

        # Seed 2,000 prior events in the tenant log (part creations).
        for idx in range(2000):
            self.hub.create_part(f"seed-{idx}", f"Seed Part {idx}").require()

        # Start a fresh Hub to measure the 20-round experiment run cleanly.
        with Hub(self.root, "acme", "agent-1", lsh=lsh_path()) as hub:
            spawns = 0
            real_popen = subprocess.Popen

            def counting_popen(*args, **kwargs):
                nonlocal spawns
                spawns += 1
                return real_popen(*args, **kwargs)

            seen_args: list[list[str]] = []
            real_ask = hub._ask

            def recording_ask(args, *, linked=True):
                seen_args.append(list(args))
                return real_ask(args, linked=linked)

            with (
                mock.patch.object(subprocess, "Popen", side_effect=counting_popen),
                mock.patch.object(hub, "_ask", side_effect=recording_ask),
            ):
                runner = ExperimentRunner(hub, "e-20", spec(min_trials=20))
                report = runner.run(self.source({"offset": [100.0], "adaptive": [80.0]}))

            self.assertEqual(spawns, 1)
            self.assertFalse(any(args == ["state"] for args in seen_args))
            self.assertEqual(len(report.recorded), 40)
            self.assertIsNotNone(report.conclusion)

    def test_scoped_queries_for_ledger_sourcing_policy_and_pmi_context(self):
        from unittest import mock

        from lightspeed_agent.product_suite import SuiteRunner
        from lightspeed_agent.run_ledger import LedgerRunner
        from lightspeed_agent import specify_pmi

        # 1. LedgerRunner.recording() uses ledger_snapshot() and never state().
        with mock.patch.object(self.hub, "state", side_effect=AssertionError("state() must not be called")):
            runner = LedgerRunner(self.hub, "e-ledger", spec(), {"id": "run-1"})
            with runner.recording():
                runner.run(self.source({"offset": [100.0], "adaptive": [80.0]}))
            snapshot = self.hub.ledger_snapshot()
            self.assertTrue(snapshot["runs"]["run-1"]["finished"])
            self.assertGreaterEqual(len(snapshot["procedures"]), 1)

        # 2. product_suite._gst_basis_points() uses sourcing_policy() and never state().
        with mock.patch.object(self.hub, "state", side_effect=AssertionError("state() must not be called")):
            self.assertIsNone(self.hub.sourcing_policy())
            suite = SuiteRunner(self.hub, "agent-2", versions={"agent": "test"}, seed=1)
            self.assertIsNone(suite._gst_basis_points())
            suite.agent_hub.close()

        # 3. specify_pmi.record() uses pmi_context() and never state().
        self.hub.create_part("p1", "Plate").require()
        step_path = self.folder / "plate.step"
        step_path.write_text("ISO-10303-21;\nEND-ISO-10303-21;\n", encoding="utf-8")
        digest = self.hub.add_artifact(step_path, "model/step").require().artifacts[0]
        rev = self.hub.create_revision("p1", artifacts={"geometry": digest}).require().metadata["revision"]
        with mock.patch.object(self.hub, "state", side_effect=AssertionError("state() must not be called")):
            ctx = self.hub.pmi_context(rev)
            self.assertIsNotNone(ctx)
            self.assertEqual(ctx["revision"]["part"], "p1")
            self.assertIsNone(self.hub.pmi_context("0" * 64))
            with self.assertRaises(specify_pmi.SpecifyPmiError):
                specify_pmi.record(self.hub, step_path, "0" * 64, step_path)


if __name__ == "__main__":
    unittest.main()
