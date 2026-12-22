"""Runs one experiment from a plan file: `python -m lightspeed_agent plan.json`.

The plan names the experiment, its specification and a trial command. The
command is run once per trial, in the folder the runner was started in, with
`LSH_TRIAL_DIR` naming an empty folder for that trial's evidence. It reads the
request as JSON on standard input and prints the trial as JSON:

    {"truth": "simulated", "measurements": {"cycle_time_s": 81.2},
     "evidence": [{"path": "sim.log", "media_type": "text/plain"}]}

or `{"truth": "measured", "failed": "tool broke"}`. Evidence paths are relative
to the trial's folder. A command that exits with another code than 0, is ended by a
signal or runs past its time has made a try that failed, and is recorded as one. The
runner prints one JSON report and exits 0 only if the hub concluded the experiment and
any promotion asked for was made.
"""

from __future__ import annotations

import argparse
import dataclasses
import json
import os
import signal
import subprocess
import sys
import tempfile
import threading
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Mapping, Sequence

from ._common import redact, run_program
from .hub import Hub, HubError, Refused
from .research import Evidence, ExperimentRunner, RunnerError, TrialOutput, TrialRequest
from .run_ledger import LedgerRunner

PLAN_KEYS = {
    "experiment", "spec", "trial_command", "trial_env", "max_attempts_per_arm", "promote", "run", "tiers",
}
# What a shell exits with when it cannot run a program (126) or find it (127).
_NOT_STARTED = (126, 127)
TRIAL_KEYS = {"truth", "measurements", "evidence", "failed", "note"}
_SAFE_TRIAL_ENV_KEYS = frozenset((
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "TZ", "TMPDIR", "TEMP", "TMP",
    "TERM", "PYTHONPATH", "VIRTUAL_ENV", "SYSTEMROOT", "PATHEXT", "WINDIR",
))


def _trial_env(folder: Path, allowed: Mapping[str, str]) -> dict[str, str]:
    """Minimal environment for a trial command without leaking hub or secret env vars,
    plus the variables the plan names."""
    env = {
        key: value
        for key, value in os.environ.items()
        if key in _SAFE_TRIAL_ENV_KEYS or key.startswith("LC_")
    }
    env.update(allowed)
    env["LSH_TRIAL_DIR"] = str(folder)
    return env


def _named_variables(names: Any) -> dict[str, str]:
    """The variables a plan hands to its trial command by name, so a key need not be an argument."""
    if names is None:
        return {}
    if not isinstance(names, list) or not all(isinstance(name, str) and name for name in names):
        raise RunnerError("trial_env lists the names of environment variables")
    own = sorted(name for name in names if name.startswith("LSH_"))
    if own:
        raise RunnerError(f"the trial command may not be given the hub's own variables: {', '.join(own)}")
    unset = sorted(name for name in names if name not in os.environ)
    if unset:
        raise RunnerError(f"trial_env names variables that are not set: {', '.join(unset)}")
    return {name: os.environ[name] for name in names}


def command_source(
    command: Sequence[str], work: Path, timeout_s: float, allowed: Mapping[str, str] | None = None
):
    """A trial source that runs `command` once per trial, each with its own evidence
    folder under `work`, named to the command in `LSH_TRIAL_DIR`. `allowed` holds
    environment variables the command is given; their values are kept out of messages."""
    allowed = dict(allowed or {})

    def run(request: TrialRequest) -> TrialOutput:
        def broken(why: str) -> TrialOutput:
            # The try was made, so it is a failed trial. Left out, a plan run again until it
            # finished would show an arm that breaks every other time as one that never fails.
            return TrialOutput(truth=request.truth, failed=_clipped(why))

        folder = Path(tempfile.mkdtemp(prefix=f"{request.arm}-{request.attempt}-", dir=work))
        try:
            done = run_program(
                list(command),
                input=json.dumps(dataclasses.asdict(request)).encode(),
                env=_trial_env(folder, allowed),
                timeout_s=timeout_s,
            )
        except OSError as error:
            raise RunnerError(f"the trial command could not be started: {error}") from error
        except subprocess.TimeoutExpired:
            return broken(
                f"the trial command ran past {timeout_s:g} s and was stopped, with everything it had started"
            )
        if done.returncode != 0:
            detail = redact(done.stderr.decode("utf-8", "replace").strip(), allowed.values())[-500:]
            said = f": {detail}" if detail else ""
            if done.returncode in _NOT_STARTED:
                raise RunnerError(f"the trial command could not be started (exit {done.returncode}){said}")
            if done.returncode < 0:
                return broken(f"the trial command was ended by signal {-done.returncode}{said}")
            return broken(f"the trial command exited {done.returncode}{said}")
        try:
            told = json.loads(done.stdout)
        except ValueError as error:
            raise RunnerError("the trial command did not print JSON") from error
        if not isinstance(told, dict) or not set(told) <= TRIAL_KEYS or "truth" not in told:
            raise RunnerError(
                "the trial command must print an object with truth and any of "
                "measurements, evidence, failed, note"
            )
        if not isinstance(told["truth"], str):
            raise RunnerError("the trial command's truth must be text")
        for key in ("failed", "note"):
            if told.get(key) is not None and not isinstance(told[key], str):
                raise RunnerError(f"the trial command's {key} must be text or left out")
        if not isinstance(told.get("measurements", {}), dict):
            raise RunnerError("the trial command's measurements must be an object")
        try:
            evidence = [
                Evidence(folder / item["path"], item["media_type"])
                for item in told.get("evidence") or []
            ]
        except (KeyError, TypeError) as error:
            raise RunnerError("each evidence entry needs path and media_type") from error
        for item in evidence:
            if folder.resolve() not in Path(item.path).resolve().parents:
                raise RunnerError(f"evidence {item.path} is outside the trial's folder")
        return TrialOutput(
            truth=told["truth"],
            measurements=told.get("measurements") or {},
            evidence=evidence,
            failed=_clipped(_without(allowed, told.get("failed"))),
            note=_without(allowed, told.get("note")),
        )

    return run


def _clipped(reason: str | None, limit: int = 2000) -> str | None:
    """A failure reason within the hub's size limit, so that a long one does not lose the trial."""
    if reason is None or len(reason.encode()) <= limit:
        return reason
    return reason.encode()[: limit - 3].decode("utf-8", "ignore") + "…"


def _without(allowed: Mapping[str, str], text: str | None) -> str | None:
    return None if text is None else redact(text, allowed.values())


def _same_promotion(held: Any, runner: ExperimentRunner, arm: str, wanted: Any) -> bool:
    return (
        held.get("experiment") == runner.experiment
        and held.get("arm") == arm
        and held.get("statement") == wanted["statement"]
        and held.get("retired") is None
    )


def run_plan(hub: Hub, plan: Any, timeout_s: float = 3600.0) -> tuple[dict[str, Any], bool]:
    """Runs a plan. Returns the report and whether everything asked for was done."""
    if not isinstance(plan, dict) or not set(plan) <= PLAN_KEYS:
        raise RunnerError(f"a plan holds only {', '.join(sorted(PLAN_KEYS))}")
    for key in ("experiment", "spec", "trial_command"):
        if key not in plan:
            raise RunnerError(f"the plan is missing {key}")
    spec = plan["spec"]
    if not isinstance(spec, dict):
        raise RunnerError("the plan's spec must be an object")
    criterion = spec.get("criterion")
    if isinstance(criterion, dict):
        missing = [
            key for key in ("min_improvement_percent", "min_trials")
            if criterion.get(key) is None
        ]
        if missing:
            raise RunnerError(f"set the experiment criterion before running: {', '.join(missing)}")
    command = plan["trial_command"]
    if not isinstance(command, list) or not command or not all(isinstance(a, str) for a in command):
        raise RunnerError("trial_command is a list holding the program and its arguments")
    _named_variables(plan.get("trial_env"))
    wanted = plan.get("promote")
    if wanted is not None and (
        not isinstance(wanted, dict)
        or not {"practice", "statement"} <= set(wanted) <= {"practice", "statement", "arm"}
        or not isinstance(wanted["practice"], str)
        or not isinstance(wanted["statement"], str)
        or not isinstance(wanted.get("arm"), (str, type(None)))
    ):
        raise RunnerError("promote holds practice, statement and optionally arm, each as text")

    if "run" in plan:
        runner = LedgerRunner(hub, plan["experiment"], plan["spec"], plan["run"])
        with runner.recording(max_attempts_per_arm=plan.get("max_attempts_per_arm")):
            out, done = _execute_plan(hub, plan, timeout_s, runner)
        out["run"] = runner.receipt
        return out, done
    return _execute_plan(
        hub, plan, timeout_s, ExperimentRunner(hub, plan["experiment"], plan["spec"])
    )


def _execute_plan(
    hub: Hub, plan: dict[str, Any], timeout_s: float, runner: ExperimentRunner
) -> tuple[dict[str, Any], bool]:
    command, wanted = plan["trial_command"], plan.get("promote")
    with tempfile.TemporaryDirectory(prefix="lsh-run-", dir=hub.scratch()) as work:
        report = runner.run(
            command_source(command, Path(work), timeout_s, _named_variables(plan.get("trial_env"))),
            max_attempts_per_arm=plan.get("max_attempts_per_arm"),
        )
    out: dict[str, Any] = {
        "experiment": report.experiment,
        "trials_recorded": [result.metadata["trial"] for result in report.recorded],
        "conclusion": report.conclusion,
        "left_open": report.left_open,
        "promoted": None,
        "not_promoted": None,
    }
    done = report.conclusion is not None
    if done and wanted is not None:
        supported = report.supported()
        arm = wanted.get("arm")
        if arm is None and len(supported) == 1:
            arm = supported[0]
        held = hub.practices().get(wanted["practice"])
        if arm in supported and held is not None and _same_promotion(held, runner, arm, wanted):
            # A plan run again after it finished: the promotion asked for is already made.
            out["promoted"] = {"practice": wanted["practice"], "arm": arm, "already": True}
        elif arm in supported:
            result = runner.promote(wanted["practice"], wanted["statement"], arm)
            out["promoted"] = {"practice": result.metadata["practice"], "arm": arm}
        else:
            out["not_promoted"] = (
                f"arm {arm} is not supported"
                if arm is not None
                else f"{len(supported)} arms are supported; name the arm to promote"
            )
            done = False
    return out, done


class Stopped(BaseException):
    """Asked to end with SIGTERM, as a CI job is when it is cancelled. Not an Exception, so that
    nothing on the way takes it for a failure it can carry on from."""


@contextmanager
def _ends_on_request():
    """Turns SIGTERM into `Stopped`, so that the run, the attempt and the trial command are closed
    as they are on Ctrl-C. Python itself would end at once and leave them open."""
    if threading.current_thread() is not threading.main_thread():
        yield
        return

    def stop(_number: int, _frame: Any) -> None:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)  # Closing up is not cut short by a second one.
        raise Stopped("SIGTERM")

    before = signal.signal(signal.SIGTERM, stop)
    try:
        yield
    finally:
        signal.signal(signal.SIGTERM, before)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="lsh-research-run",
        description="Run one R&D experiment through the hub.",
        allow_abbrev=False,
    )
    parser.add_argument("plan", help="JSON plan file")
    parser.add_argument("--root", default=os.environ.get("LSH_ROOT"))
    parser.add_argument("--tenant", default=os.environ.get("LSH_TENANT"))
    parser.add_argument("--actor", default=os.environ.get("LSH_ACTOR"))
    parser.add_argument("--lsh", default=None, help="the lsh program (default: LSH_BIN or lsh)")
    parser.add_argument("--trial-timeout-s", type=float, default=3600.0)
    args = parser.parse_args(argv)
    for name in ("root", "tenant", "actor"):
        if not getattr(args, name):
            parser.error(f"--{name} or LSH_{name.upper()} is required")
    stopped = None
    try:
        with _ends_on_request():
            plan = json.loads(Path(args.plan).read_text(encoding="utf-8"))
            hub = Hub(args.root, args.tenant, args.actor, lsh=args.lsh)
            out, done = run_plan(hub, plan, args.trial_timeout_s)
    except (KeyboardInterrupt, Stopped) as error:
        # The codes a shell gives for the two signals.
        stopped, why = (143, "SIGTERM") if isinstance(error, Stopped) else (130, "an interrupt")
        out, done = {"error": f"stopped by {why}; the trials already recorded are kept, so run the plan again"}, False
        receipt = getattr(error, "run_receipt", None)
        if receipt is not None:
            out["run"] = receipt
            out["error"] += f" with a new run id and resumes={receipt['id']}"
    except (OSError, ValueError, TypeError, KeyError, HubError, RunnerError, Refused) as error:
        out, done = {"error": redact(f"{type(error).__name__}: {error}")}, False
        receipt = getattr(error, "run_receipt", None)
        if receipt is not None:
            out["run"] = receipt
    print(json.dumps(out, indent=2, sort_keys=True))
    return stopped or (0 if done else 1)


if __name__ == "__main__":
    sys.exit(main())
