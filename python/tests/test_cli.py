"""The plan-file command, with a trial command that prints made-up numbers."""

import contextlib
import io
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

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
    trial_timeout = None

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
                    *([f"--trial-timeout-s={self.trial_timeout}"] if self.trial_timeout else []),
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

    def test_a_ledger_plan_links_each_trial_once_and_refuses_to_reuse_the_run(self):
        times = {"offset": [100, 101, 99], "adaptive": [80, 81, 79]}
        code, out = self.run_plan(times, run={"id": "first"})
        self.assertEqual(code, 0, out)
        self.assertEqual(out["trials_recorded"], [1, 2, 3, 4, 5, 6])
        self.assertEqual(out["promoted"]["practice"], "adaptive-pockets")
        self.assertEqual(out["run"]["outcome"], "completed")
        state = self.hub.verify()
        receipt = self.hub.show_run("first")
        self.assertEqual(state["ledger"]["runs"]["first"]["receipt"], out["run"]["receipt"])
        self.assertEqual(receipt["reasons"], [])
        attempts = receipt["attempts"]
        self.assertEqual(set(attempts), {"store-spec", "open", "trial", "conclude", "promote"})
        self.assertEqual(len(attempts["trial"]), 6)
        self.assertTrue(all(len(a["linked_events"]) == 2 for a in attempts["trial"]))
        trials = self.hub.experiment("e1")["trials"]
        evidence = {digest for trial in trials for digest in trial["evidence"]}
        self.assertEqual(len(trials), 6)
        self.assertEqual(len(evidence), 6)
        spec_digest = receipt["environment"]["inputs"]["spec"]
        self.assertEqual(list(attempts["store-spec"][0]["linked_artifacts"].values()), [spec_digest])
        self.assertEqual(set(state["artifacts"]), evidence | {spec_digest, out["run"]["receipt"]})
        for digest in evidence:
            found = self.hub._query(["run", "find", "--artifact", digest])
            self.assertEqual(found["runs"], ["first"])

        code, out = self.run_plan(times, run={"id": "first"}, spec=spec(min_trials=1))
        self.assertEqual(code, 1)
        self.assertIn("use a new run id with resumes=first", out["error"])
        self.assertEqual(self.hub.verify(), state)

    def test_oversized_ledger_trial_budgets_are_refused_before_any_write(self):
        before = self.hub.state()
        for extra, budget in [
            ({"max_attempts_per_arm": 1001}, 1001),
            ({"spec": spec(min_trials=501)}, 1002),
        ]:
            with self.subTest(budget=budget):
                code, out = self.run_plan({}, run={"id": "oversized"}, **extra)
                self.assertEqual(code, 1, out)
                self.assertIn("trial attempt budget exceeds the ledger limit of 2000", out["error"])
                self.assertIn(f"2 arms × {budget} attempts per arm", out["error"])
                self.assertEqual(self.hub.verify(), before)

    def test_a_seeded_failed_trial_is_recorded_once_and_leaves_an_incomplete_receipt(self):
        command = [
            sys.executable,
            "-c",
            'print(\'{"truth":"simulated","failed":"tool broke"}\')',
        ]
        code, out = self.run_plan(
            {}, run={"id": "failed"}, trial_command=command, max_attempts_per_arm=1,
        )
        self.assertEqual(code, 1, out)
        self.assertEqual(out["run"]["outcome"], "incomplete")
        receipt = self.hub.show_run("failed")
        self.assertIn({"kind": "no_observed_completion", "step": "trial"}, receipt["reasons"])
        attempts = receipt["attempts"]["trial"]
        self.assertEqual(len(attempts), 2)
        self.assertEqual(attempts[0]["finish"]["outcome"], "failed")
        self.assertEqual(attempts[0]["finish"]["reason"], "tool broke")
        self.assertEqual(len(self.hub.experiment("e1")["trials"]), 2)

    def test_a_raising_trial_source_still_closes_the_attempt_and_run(self):
        code, out = self.run_plan(
            {}, run={"id": "broken"}, trial_command=[sys.executable, "-c", "print('no JSON here')"],
        )
        self.assertEqual(code, 1)
        self.assertIn("did not print JSON", out["error"])
        self.assertEqual(out["run"]["outcome"], "incomplete")
        attempt, = self.hub.show_run("broken")["attempts"]["trial"]
        self.assertEqual(attempt["finish"]["outcome"], "failed")
        self.assertEqual(attempt["linked_events"], [])
        self.assertEqual(self.hub.experiment("e1")["trials"], [])

    def test_a_new_run_picks_up_an_open_experiment_without_claiming_it_opened_it(self):
        times = {"offset": [100, 101, 99], "adaptive": [80, 81, 79]}
        code, first = self.run_plan(times, run={"id": "first"}, max_attempts_per_arm=1)
        self.assertEqual(code, 1, first)
        self.assertEqual(first["run"]["outcome"], "incomplete")
        code, out = self.run_plan(times, run={"id": "second", "resumes": "first"})
        self.assertEqual(code, 0, out)
        self.assertEqual(out["trials_recorded"], [3, 4, 5, 6])
        self.assertEqual(out["run"]["outcome"], "incomplete")
        receipt = self.hub.show_run("second")
        self.assertEqual(receipt["resumes"], "first")
        self.assertNotIn("open", receipt["attempts"])
        self.assertEqual(receipt["reasons"], [{"kind": "skipped", "step": "open", "deviation_index": 0}])
        self.assertEqual(receipt["deviations"], [{
            "kind": "skipped", "step": "open",
            "reason": "experiment already open; picked up without a new open event",
        }])
        self.assertEqual(len(self.hub.verify()["ledger"]["procedures"]), 1)

    def test_a_result_that_is_not_supported_is_not_promoted_and_exits_1(self):
        code, out = self.run_plan({"offset": [100, 101, 99], "adaptive": [99, 100, 98]})
        self.assertEqual(code, 1)
        self.assertIsNone(out["promoted"])
        self.assertEqual(out["not_promoted"], "0 arms are supported; name the arm to promote")
        self.assertEqual(out["conclusion"]["candidates"][0]["verdict"], "not_supported")
        self.assertEqual(self.hub.practices(), {})

    def test_a_tool_that_breaks_every_other_try_is_not_supported_however_often_the_plan_is_run(self):
        tries = self.folder / "tries"
        body = """
import json, os, pathlib, sys
request, tries = json.load(sys.stdin), pathlib.Path(sys.argv[1])
if request["arm"] == "adaptive":
    count = int(tries.read_text()) + 1 if tries.exists() else 1
    tries.write_text(str(count))
    if count % 2:
        sys.exit("tool broke")
pathlib.Path(os.environ["LSH_TRIAL_DIR"], "log").write_text(f"{request['arm']} {request['attempt']}")
print(json.dumps({"truth": "simulated", "evidence": [{"path": "log", "media_type": "text/plain"}],
                  "measurements": {"cycle_time_s": 100 if request["arm"] == "offset" else 80, "roughness_ra_um": 0.8}}))
"""
        command = [sys.executable, "-c", body, str(tries)]
        for _ in range(4):
            code, out = self.run_plan({}, trial_command=command)
            if out.get("conclusion"):
                break
        self.assertEqual(code, 1, out)
        candidate, = out["conclusion"]["candidates"]
        self.assertEqual((candidate["verdict"], candidate["failed"]), ("not_supported", 1))
        self.assertIsNone(out["promoted"])
        failed = [t["outcome"]["reason"] for t in self.hub.experiment("e1")["trials"] if t["outcome"]["status"] == "failed"]
        self.assertEqual(failed, ["the trial command exited 1: tool broke"])

    def test_each_way_a_started_command_can_break_is_a_failed_trial(self):
        self.trial_timeout = "2"
        python = sys.executable
        for name, command, reason in (
            ("code", [python, "-c", "raise SystemExit(3)"], "the trial command exited 3"),
            ("signal", [python, "-c", "import os; os.kill(os.getpid(), 9)"], "was ended by signal 9"),
            ("slow", [python, "-c", "import time; time.sleep(30)"], "ran past 2 s"),
            ("long", [python, "-c", "print('{\"truth\": \"simulated\", \"failed\": \"' + 'é' * 4000 + '\"}')"], "ééé"),
        ):
            with self.subTest(name=name):
                code, out = self.run_plan({}, experiment=name, trial_command=command, max_attempts_per_arm=1)
                self.assertEqual(code, 1, out)
                self.assertNotIn("error", out)
                trials = self.hub.experiment(name)["trials"]
                self.assertEqual([t["outcome"]["status"] for t in trials], ["failed", "failed"])
                self.assertIn(reason, trials[0]["outcome"]["reason"])

    def test_a_command_that_never_started_records_nothing(self):
        for name, command in (("missing", ["/no/such/program"]), ("shell", ["sh", "-c", "/no/such/program"])):
            with self.subTest(name=name):
                code, out = self.run_plan({}, experiment=name, trial_command=command)
                self.assertEqual(code, 1)
                self.assertIn("could not be started", out["error"])
                self.assertEqual(self.hub.experiment(name)["trials"], [])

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

    def test_a_finished_plan_run_again_reports_the_promotion_and_exits_0(self):
        times = {"offset": [100, 101, 99], "adaptive": [80, 81, 79]}
        self.assertEqual(self.run_plan(times)[0], 0)
        code, out = self.run_plan(times)
        self.assertEqual(code, 0, out)
        self.assertEqual(out["trials_recorded"], [])
        self.assertEqual(
            out["promoted"], {"practice": "adaptive-pockets", "arm": "adaptive", "already": True}
        )
        self.assertEqual(list(self.hub.practices()), ["adaptive-pockets"])

    def test_a_practice_id_held_by_another_statement_is_not_reported_as_promoted(self):
        times = {"offset": [100, 101, 99], "adaptive": [80, 81, 79]}
        self.assertEqual(self.run_plan(times)[0], 0)
        code, out = self.run_plan(
            times, promote={"practice": "adaptive-pockets", "statement": "Something else."}
        )
        self.assertEqual(code, 1)
        self.assertIn("Refused", out["error"])

    def test_an_abbreviated_option_is_refused_and_nothing_is_recorded(self):
        path = self.folder / "plan.json"
        path.write_text("{}")
        with self.assertRaises(SystemExit) as stopped, contextlib.redirect_stderr(io.StringIO()):
            main([str(path), f"--root={self.root}", "--tenan=acme", "--actor=agent-1"])
        self.assertEqual(stopped.exception.code, 2)
        self.assertFalse(self.root.exists())

    def test_temporary_files_inside_the_data_directory_are_refused(self):
        self.root.mkdir()
        old = tempfile.tempdir
        self.addCleanup(setattr, tempfile, "tempdir", old)
        tempfile.tempdir = str(self.root)
        code, out = self.run_plan({"offset": [100, 101, 99], "adaptive": [80, 81, 79]})
        self.assertEqual(code, 1)
        self.assertIn("inside the data directory", out["error"])
        self.assertEqual(list(self.root.iterdir()), [])

    def scratch_probe(self, **folders):
        """Asks for the scratch folder in a fresh process, so Python has not yet
        chosen its temporary folder. Returns what was said and what was opened."""
        tests = Path(__file__).resolve().parent
        env = {k: v for k, v in os.environ.items() if k not in ("TMPDIR", "TEMP", "TMP")}
        done = subprocess.run(
            [sys.executable, str(tests / "scratch_probe.py")],
            env={**env, **folders, "LSH_ROOT": str(self.root), "PYTHONPATH": str(tests.parent)},
            capture_output=True,
            text=True,
            check=True,
        )
        return done.stdout.strip().splitlines()

    def test_a_temporary_folder_named_as_the_data_directory_is_never_written_to(self):
        self.root.mkdir()
        said, opened = self.scratch_probe(TMPDIR=str(self.root))
        self.assertIn("inside the data directory", said)
        self.assertEqual(opened, "[]")

    @unittest.skipUnless(sys.platform == "linux", "relies on the Linux path length limit")
    def test_a_first_folder_that_takes_no_files_does_not_lead_to_a_write_in_the_data_directory(
        self,
    ):
        # A folder whose path is so long that no file can be made in it, though it
        # exists and looks writable.
        self.root.mkdir()
        outside = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, outside)
        full = outside
        while len(str(full)) < 4088:
            full = full / ("x" * min(200, 4089 - len(str(full)) - 1))
            os.mkdir(full)
        self.assertTrue(os.access(full, os.W_OK | os.X_OK))
        said, opened = self.scratch_probe(TMPDIR=str(full), TEMP=str(self.root))
        self.assertIn("inside the data directory", said)
        self.assertEqual(opened, "[]")

    def test_measurements_that_are_not_an_object_are_refused(self):
        script = self.folder / "listed.py"
        script.write_text(
            'import json\nprint(json.dumps({"truth": "simulated", "failed": "crashed", '
            '"measurements": []}))\n'
        )
        code, out = self.run_plan({}, trial_command=[sys.executable, str(script)])
        self.assertEqual(code, 1)
        self.assertIn("measurements must be an object", out["error"])
        self.assertEqual(self.hub.experiment("e1")["trials"], [])

    def test_a_practice_id_that_is_not_text_is_refused_before_the_hub_is_asked(self):
        code, out = self.run_plan({}, promote={"practice": ["p1"], "statement": "Use it."})
        self.assertEqual(code, 1)
        self.assertIn("each as text", out["error"])
        self.assertIsNone(self.hub.experiment("e1"))

    def test_a_null_arm_means_the_one_supported_arm(self):
        code, out = self.run_plan(
            {"offset": [100, 101, 99], "adaptive": [80, 81, 79]},
            promote={"practice": "p1", "statement": "Use it.", "arm": None},
        )
        self.assertEqual(code, 0, out)
        self.assertEqual(out["promoted"], {"practice": "p1", "arm": "adaptive"})

    def test_a_plan_with_unknown_keys_is_refused_before_the_hub_is_asked(self):
        code, out = self.run_plan({}, conclude=False)
        self.assertEqual(code, 1)
        self.assertIn("a plan holds only", out["error"])
        self.assertIsNone(self.hub.experiment("e1"))

    def test_two_runners_started_together_on_one_experiment_record_each_attempt_once(self):
        """What QA found: both runners recorded the same attempts, and the hub counted
        the repeats. Each arm's attempts must now be 1, 2, 3 with no repeat."""
        script = self.folder / "trial.py"
        script.write_text(TRIAL)
        times = {"offset": [100.0, 101.0, 99.0], "adaptive": [80.0, 81.0, 79.0]}
        plan = {
            "experiment": "e1",
            "spec": spec(),
            "trial_command": [sys.executable, str(script), json.dumps(times)],
            "promote": {"practice": "adaptive-pockets", "statement": "Use adaptive clearing."},
        }
        path = self.folder / "plan.json"
        path.write_text(json.dumps(plan))
        package = Path(__file__).resolve().parent.parent
        command = [
            sys.executable,
            "-m",
            "lightspeed_agent",
            str(path),
            f"--root={self.root}",
            "--tenant=acme",
            f"--lsh={self.hub.lsh}",
        ]
        runners = [
            subprocess.Popen(
                [*command, f"--actor=agent-{n}"],
                env={**os.environ, "PYTHONPATH": str(package)},
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            for n in (1, 2)
        ]
        for runner in runners:
            runner.communicate(timeout=120)

        self.hub.verify()
        for arm in ("offset", "adaptive"):
            attempts = [t["attempt"] for t in self.hub.experiment("e1")["trials"] if t["arm"] == arm]
            self.assertEqual(attempts, list(range(1, len(attempts) + 1)))
            self.assertLessEqual(len(attempts), 3)

    def test_trial_command_env_is_scrubbed_and_ledger_keeps_failure_detail(self):
        env_check = (
            "import json, os, sys; "
            "leaked = [k for k in ('LSH_ROOT', 'LSH_TENANT', 'LSH_SECRET_TOKEN') if k in os.environ]; "
            "assert not leaked, f'leaked env: {leaked}'; "
            "raise SystemExit(3)"
        )
        old_env = {k: os.environ.get(k) for k in ("LSH_ROOT", "LSH_TENANT", "LSH_SECRET_TOKEN")}
        os.environ["LSH_ROOT"] = str(self.root)
        os.environ["LSH_TENANT"] = "acme"
        os.environ["LSH_SECRET_TOKEN"] = "super-secret"
        try:
            code, out = self.run_plan(
                {}, run={"id": "scrubbed"}, trial_command=[sys.executable, "-c", env_check], max_attempts_per_arm=1
            )
        finally:
            for k, v in old_env.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        self.assertEqual(code, 1, out)
        attempt = self.hub.show_run("scrubbed")["attempts"]["trial"][0]
        self.assertIn("trial command exited 3", attempt["finish"]["reason"])

    def stop_during_a_trial(self, number):
        """Runs a ledger plan in its own process, signals it in the middle of a trial and waits."""
        started = self.folder / "started"
        plan = {
            "experiment": "e1", "spec": spec(), "run": {"id": "r1"},
            "trial_command": [sys.executable, "-c", f"import time; open({str(started)!r}, 'w'); time.sleep(60)"],
        }
        path = self.folder / "plan.json"
        path.write_text(json.dumps(plan))
        runner = subprocess.Popen(
            [sys.executable, "-m", "lightspeed_agent", str(path), f"--root={self.root}", "--tenant=acme",
             "--actor=agent-1", f"--lsh={self.hub.lsh}"],
            env={**os.environ, "PYTHONPATH": str(Path(__file__).resolve().parent.parent)},
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
        )
        deadline = time.monotonic() + 60
        while not started.exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertTrue(started.exists())
        runner.send_signal(number)
        stdout, stderr = runner.communicate(timeout=60)
        return runner.returncode, stdout, stderr

    @unittest.skipUnless(os.name == "posix", "SIGTERM is caught on POSIX")
    def test_a_runner_asked_to_end_closes_its_run_and_says_how_to_go_on(self):
        code, stdout, stderr = self.stop_during_a_trial(signal.SIGTERM)
        self.assertEqual((code, stderr), (143, ""))
        out = json.loads(stdout)
        self.assertIn("stopped by SIGTERM", out["error"])
        self.assertIn("resumes=r1", out["error"])
        self.assertEqual(out["run"]["outcome"], "incomplete")
        self.assertEqual(self.hub.experiment("e1")["trials"], [])
        times = {"offset": [100, 101, 99], "adaptive": [80, 81, 79]}
        code, out = self.run_plan(times, run={"id": "r2", "resumes": "r1"})
        self.assertEqual(code, 0, out)

    @unittest.skipUnless(os.name == "posix", "a signal can be sent to one process on POSIX")
    def test_ctrl_c_is_reported_as_json_with_the_receipt(self):
        code, stdout, stderr = self.stop_during_a_trial(signal.SIGINT)
        self.assertEqual((code, stderr), (130, ""))
        self.assertEqual(json.loads(stdout)["run"]["outcome"], "incomplete")

    def test_a_run_whose_runner_was_killed_can_be_closed_from_what_is_said(self):
        self.stop_during_a_trial(signal.SIGKILL)
        self.assertFalse(self.hub.state()["ledger"]["runs"]["r1"]["finished"])
        code, out = self.run_plan({}, run={"id": "r1"})
        self.assertEqual(code, 1)
        commands = re.findall(r"`lsh ([^`]*)`", out["error"])
        self.assertEqual(len(commands), 2, out)
        # The hub's own refusal names the same first command.
        refused = self.hub.finish_run("r1")
        self.assertIn("lsh run done --outcome failed --reason <why> r1 trial", refused.summary)
        for command in commands:
            self.hub.command(shlex.split(command)).require()
        self.assertTrue(self.hub.state()["ledger"]["runs"]["r1"]["finished"])
        self.assertIn("resumes=r1", out["error"])

    @unittest.skipUnless(os.name == "posix", "process groups are a POSIX idea")
    def test_a_trial_past_its_time_leaves_nothing_running(self):
        # The trial is a script that starts a solver, or a program that drives a machine.
        beats = self.folder / "beats"
        solver = self.folder / "solver.py"
        solver.write_text(
            f"import time\nfor _ in range(600):\n    open({str(beats)!r}, 'a').write('.')\n    time.sleep(0.05)\n"
        )
        script = self.folder / "trial.sh"
        script.write_text(f'"{sys.executable}" "{solver}"\necho "{{}}"\n')
        self.trial_timeout = "2"
        _, out = self.run_plan({}, trial_command=["sh", str(script)], max_attempts_per_arm=1)
        self.assertIn("ran past 2 s and was stopped", json.dumps(out) + json.dumps(self.hub.experiment("e1")))
        size = beats.stat().st_size
        time.sleep(0.5)
        self.assertEqual(beats.stat().st_size, size, "the solver is still running")

    def test_a_key_in_the_command_or_its_error_reaches_no_file_of_the_hub(self):
        # A made-up key. The log cannot be edited, so it must never get there.
        key = "sk-made-up-0123456789"
        slow = [sys.executable, "-c", "import time; time.sleep(30)", "--api-key", key]
        loud = [sys.executable, "-c", f"import sys; sys.exit('401 for Authorization: Bearer {key}')"]
        told = [sys.executable, "-c",
                f"print('{{\"truth\": \"simulated\", \"failed\": \"refused {key}\", \"note\": \"used {key}\"}}')"]
        self.trial_timeout = "2"
        for name, command in (("slow", slow), ("loud", loud), ("told", told)):
            with self.subTest(name=name):
                _, out = self.run_plan(
                    {}, experiment=name, run={"id": name}, trial_command=command, max_attempts_per_arm=1
                )
                self.assertNotIn(key, json.dumps(out))
                reason = self.hub.show_run(name)["attempts"]["trial"][0]["finish"]["reason"]
                self.assertTrue(reason)
        held = [path for path in self.root.rglob("*") if path.is_file() and key.encode() in path.read_bytes()]
        self.assertEqual(held, [])

    def test_a_named_variable_reaches_the_trial_command_and_no_message(self):
        source = "import os, sys; sys.exit('refused ' + os.environ['SOLVER_LOGIN'] + str('LSH_ROOT' in os.environ))"
        with mock.patch.dict(os.environ, {"SOLVER_LOGIN": "open-sesame", "LSH_ROOT": "x"}):
            code, out = self.run_plan(
                {}, trial_command=[sys.executable, "-c", source], trial_env=["SOLVER_LOGIN"], max_attempts_per_arm=1
            )
            said = json.dumps(out) + json.dumps(self.hub.experiment("e1"))
            self.assertIn("refused [credential removed]False", said)
            self.assertNotIn("open-sesame", said)
            for names, reason in ((["LSH_ROOT"], "hub's own"), (["NOT_SET_HERE"], "not set"), ("SOLVER_LOGIN", "lists")):
                code, out = self.run_plan({}, experiment="e2", trial_env=names)
                self.assertEqual(code, 1)
                self.assertIn(reason, out["error"])
        self.assertIsNone(self.hub.experiment("e2"))

    def test_malformed_spec_in_plan_returns_json_error(self):
        code, out = self.run_plan({}, spec=[])
        self.assertEqual(code, 1, out)
        self.assertIn("spec must be an object", out["error"])
