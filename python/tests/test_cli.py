"""The plan-file command, with a trial command that prints made-up numbers."""

import contextlib
import io
import json
import os
import sys

from lightspeed_agent.cli import main

from .support import HubCase, spec

TRIAL = """
import json, os, sys
request = json.load(sys.stdin)
times = json.loads(sys.argv[1])[request["arm"]]
with open(os.path.join(os.environ["LSH_TRIAL_DIR"], "sim.log"), "w") as log:
    log.write("made-up test log for %s attempt %d\\n" % (request["arm"], request["attempt"]))
print(json.dumps({
    "failed": False if len(sys.argv) > 2 and sys.argv[2] == "failed-false" else None,
    "truth": request["truth"],
    "measurements": {"cycle_time_s": times[request["attempt"] - 1], "roughness_ra_um": 0.8},
    "evidence": [{"path": sys.argv[2] if len(sys.argv) > 2 and sys.argv[2] != "failed-false" else "sim.log", "media_type": "text/plain"}],
}))
"""


class Cli(HubCase):
    def run_plan(self, times, **extra):
        script = self.folder / "trial.py"
        script.write_text(TRIAL)
        plan = {
            "experiment": "e1",
            "spec": spec(),
            "trial_command": [sys.executable, str(script), json.dumps(times)],
            "promote": {"practice": "adaptive-pockets", "statement": "Use adaptive clearing."},
        }
        plan.update(extra)
        path = self.folder / "plan.json"
        path.write_text(json.dumps(plan))
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            code = main(
                [
                    str(path),
                    f"--root={self.root}",
                    "--tenant=acme",
                    "--actor=agent-1",
                    f"--lsh={self.hub.lsh}",
                ]
            )
        return code, json.loads(printed.getvalue())

    def test_a_plan_runs_to_a_promoted_practice(self):
        code, out = self.run_plan({"offset": [100, 101, 99], "adaptive": [80, 81, 79]})
        self.assertEqual(code, 0)
        self.assertEqual(out["trials_recorded"], [1, 2, 3, 4, 5, 6])
        self.assertEqual(out["promoted"], {"practice": "adaptive-pockets", "arm": "adaptive"})
        self.assertEqual(list(self.hub.practices()), ["adaptive-pockets"])
        self.assertEqual(len(self.hub.verify()["artifacts"]), 6)

    def test_a_result_that_is_not_supported_is_not_promoted_and_exits_1(self):
        code, out = self.run_plan({"offset": [100, 101, 99], "adaptive": [99, 100, 98]})
        self.assertEqual(code, 1)
        self.assertIsNone(out["promoted"])
        self.assertEqual(out["not_promoted"], "0 arms are supported; name the arm to promote")
        self.assertEqual(out["conclusion"]["candidates"][0]["verdict"], "not_supported")
        self.assertEqual(self.hub.practices(), {})

    def test_a_trial_command_that_fails_records_nothing_and_exits_1(self):
        code, out = self.run_plan({"offset": [100], "adaptive": [80]})
        self.assertEqual(code, 1)
        self.assertIn("the trial command exited 1", out["error"])
        self.assertEqual(len(self.hub.experiment("e1")["trials"]), 2)
        self.assertIsNone(self.hub.experiment("e1")["conclusion"])

    def test_evidence_outside_the_trials_folder_is_not_stored(self):
        outside = self.evidence("not from this trial\n")
        plan_times = json.dumps({"offset": [100, 101, 99], "adaptive": [80, 81, 79]})
        script = self.folder / "trial.py"
        script.write_text(TRIAL)
        code, out = self.run_plan(
            {},
            trial_command=[sys.executable, str(script), plan_times, str(outside.path)],
        )
        self.assertEqual(code, 1)
        self.assertIn("outside the trial's folder", out["error"])
        self.assertEqual(self.hub.state()["artifacts"], {})

    def test_a_trial_command_given_by_relative_path_is_found(self):
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.folder)
        (self.folder / "trial.py").write_text(TRIAL)
        times = json.dumps({"offset": [100, 101, 99], "adaptive": [80, 81, 79]})
        code, out = self.run_plan({}, trial_command=[sys.executable, "trial.py", times])
        self.assertEqual(code, 0, out)
        self.assertEqual(out["trials_recorded"], [1, 2, 3, 4, 5, 6])

    def test_a_failed_flag_that_is_not_a_reason_records_no_failed_trial(self):
        times = json.dumps({"offset": [100, 101, 99], "adaptive": [80, 81, 79]})
        script = self.folder / "trial.py"
        script.write_text(TRIAL)
        code, out = self.run_plan(
            {}, trial_command=[sys.executable, str(script), times, "failed-false"]
        )
        self.assertEqual(code, 1)
        self.assertIn("failed must be text", out["error"])
        self.assertEqual(self.hub.experiment("e1")["trials"], [])

    def test_a_plan_with_unknown_keys_is_refused_before_the_hub_is_asked(self):
        code, out = self.run_plan({}, conclude=False)
        self.assertEqual(code, 1)
        self.assertIn("a plan holds only", out["error"])
        self.assertIsNone(self.hub.experiment("e1"))
