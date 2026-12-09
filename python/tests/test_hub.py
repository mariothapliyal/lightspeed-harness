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


if __name__ == "__main__":
    unittest.main()
