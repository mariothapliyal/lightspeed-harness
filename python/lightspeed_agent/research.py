"""Drives one R&D experiment through the hub: open, trials with evidence, verdict, practice.

The runner proposes and the hub decides. The runner never computes a verdict,
never invents a measurement and never touches the harness data directory. The
numbers and the evidence files come from a trial source the caller supplies,
which must say whether they were measured or simulated.
"""

from __future__ import annotations

import hashlib
import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Mapping, Sequence

from ._common import file_digest as _file_digest
from .hub import Hub, ToolResult, number_text

TRUTH_KINDS = ("measured", "simulated")


class RunnerError(Exception):
    """The runner stopped instead of guessing. Whatever the hub recorded stays recorded."""


@dataclass(frozen=True)
class Evidence:
    """A file that proves a trial, such as a measurement report or a simulation log."""

    path: str | os.PathLike[str]
    media_type: str


@dataclass(frozen=True)
class TrialRequest:
    """What a trial source is asked to run."""

    experiment: str
    arm: str
    parameters: Mapping[str, str]
    conditions: Mapping[str, str]
    metrics: Mapping[str, Any]
    #: The kind of trial the experiment counts: measured or simulated.
    truth: str
    #: 1 for the arm's first trial, counting every trial already recorded for it.
    attempt: int


@dataclass(frozen=True)
class TrialOutput:
    """What a trial source reports. `truth` has no default: the source must say."""

    truth: str
    measurements: Mapping[str, Any] = field(default_factory=dict)
    evidence: Sequence[Evidence] = ()
    #: Set when the trial could not finish, for example a broken tool.
    failed: str | None = None
    note: str | None = None


TrialSource = Callable[[TrialRequest], TrialOutput]


@dataclass(frozen=True)
class ArmProgress:
    counted: int = 0
    failed: int = 0
    attempts: int = 0


@dataclass(frozen=True)
class RunReport:
    experiment: str
    #: Trials this call recorded, as the hub's results.
    recorded: tuple[ToolResult, ...]
    #: The hub's conclusion, or None if the experiment was left open.
    conclusion: Mapping[str, Any] | None
    #: Why the experiment was left open, if it was.
    left_open: str | None = None

    def verdict(self, arm: str) -> str | None:
        for summary in (self.conclusion or {}).get("candidates", ()):
            if summary["arm"] == arm:
                return summary["verdict"]
        return None

    def supported(self) -> list[str]:
        return [
            summary["arm"]
            for summary in (self.conclusion or {}).get("candidates", ())
            if summary["verdict"] == "supported"
        ]


def _with_defaults(spec: Mapping[str, Any]) -> dict[str, Any]:
    """The specification as the hub stores it, with the optional fields filled in."""
    filled = dict(spec)
    criterion = dict(filled.get("criterion", {}))
    criterion.setdefault("max_failed_trials", 0)
    criterion["limits"] = [
        {"min": None, "max": None, **limit} for limit in criterion.get("limits", [])
    ]
    filled["criterion"] = criterion
    return filled


def file_digest(path: str | os.PathLike[str]) -> str:
    return _file_digest(Path(path))


class ExperimentRunner:
    """Takes one experiment from open to a promoted practice, through the hub only."""

    def __init__(self, hub: Hub, experiment: str, spec: Mapping[str, Any]):
        self.hub = hub
        self.experiment = experiment
        self.spec = _with_defaults(spec)
        self._held: dict[str, ArmProgress] = {}

    # Steps. Each is one or more hub commands and raises `Refused` on a refusal.

    def open(self) -> ToolResult | None:
        """Opens the experiment, or picks it up if it is already open with this exact
        specification. Returns None when it was picked up."""
        found = self.hub.experiment(self.experiment)
        if found is None:
            return self._open_new()
        if found["spec"] != self.spec:
            raise RunnerError(
                f"experiment {self.experiment} already exists with a different "
                "specification; a pass rule cannot be changed, so open a new experiment"
            )
        return None

    def _open_new(self) -> ToolResult:
        return self.hub.open_experiment(self.experiment, self.spec).require()

    def store_evidence(self, evidence: Evidence) -> str:
        """Stores one evidence file and returns its digest, checked against our own hash."""
        expected = file_digest(evidence.path)
        result = self.hub.add_artifact(evidence.path, evidence.media_type).require()
        if result.artifacts != (expected,):
            raise RunnerError(
                f"the hub stored {evidence.path} as {result.artifacts}, "
                f"but its SHA-256 is {expected}"
            )
        return expected

    def record(self, arm: str, output: TrialOutput, *, attempt: int) -> ToolResult:
        """Stores a trial's evidence, then records the trial.

        `attempt` is which try on the arm this trial was, starting at 1, as decided
        before the trial ran. The hub records each attempt once: if another runner
        recorded it first, this trial is refused and must not be sent again under a
        later number, because it would count one try twice.
        """
        if isinstance(attempt, bool) or not isinstance(attempt, int) or attempt < 1:
            raise ValueError(f"attempt {attempt!r} is not a whole number from 1 up")
        if output.truth not in TRUTH_KINDS:
            raise RunnerError(
                f"a trial must say whether it is measured or simulated, not {output.truth!r}"
            )
        if output.failed is None and not output.evidence:
            raise RunnerError("a completed trial needs at least one evidence file")
        for metric, value in (output.measurements or {}).items():
            if not isinstance(metric, str) or "=" in metric:
                raise ValueError(f"metric name {metric!r} is invalid")
            number_text(value)
        # Looked at first so a trial the hub would refuse leaves no evidence behind.
        # The hub's own check, made when it records, is the one that counts.
        found = self._found()
        if found["conclusion"] is not None:
            raise RunnerError(f"experiment {self.experiment} is concluded; this trial was not recorded")
        if arm not in self.spec["arms"]:
            raise RunnerError(f"experiment {self.experiment} has no arm {arm}")
        seen = self._progress_from(found).get(arm)
        if seen is not None and seen.attempts + 1 != attempt:
            raise RunnerError(
                f"attempt {attempt} on arm {arm} is not the next one: the hub holds "
                f"{seen.attempts} trials on it. Another runner may be working on experiment "
                f"{self.experiment}; this trial was not recorded"
            )
        if output.failed is None:
            self._refuse_used_evidence(found, output)
        digests = [self.store_evidence(item) for item in output.evidence]
        recorded = self.hub.record_trial(
            self.experiment,
            arm=arm,
            attempt=attempt,
            truth=output.truth,
            measurements=output.measurements,
            evidence=digests,
            failed=output.failed,
            note=output.note,
        ).require()
        # What the hub now holds, worked out from what it held and took, so that the loop need not ask again.
        held = self._progress_from(found)
        before, counts = held[arm], output.truth == self.spec["criterion"]["evidence"]
        held[arm] = ArmProgress(
            counted=before.counted + (counts and output.failed is None),
            failed=before.failed + (counts and output.failed is not None),
            attempts=before.attempts + 1,
        )
        self._held = held
        return recorded

    def _refuse_used_evidence(self, found: Mapping[str, Any], output: TrialOutput) -> None:
        """Stops a result being counted twice. The hub has the same rule; asked here, it
        leaves no file behind and says which file it is."""
        used = {digest: trial for trial in reversed(found["trials"]) for digest in trial["evidence"]}
        repeated = [(item, used[digest]) for item in output.evidence if (digest := file_digest(item.path)) in used]
        if not repeated or (output.truth != "measured" and len(repeated) < len(output.evidence)):
            return
        item, trial = repeated[0]
        held = f"{item.path} already backs trial {trial['n']} on arm {trial['arm']} of experiment {self.experiment}"
        if output.truth == "measured":
            raise RunnerError(
                f"{held}: one measurement is one trial. Measure again and give the new report; if every trial shares "
                "a file, such as a calibration certificate, name it in the note instead. This trial was not recorded"
            )
        raise RunnerError(
            f"{held}, and this trial brings no other file: a calculation that gives the same files again is one "
            "result, not another trial. Change an input the comparison varies, and change it on every arm. This "
            "trial was not recorded"
        )

    def conclude(self) -> Mapping[str, Any]:
        """Closes the experiment and returns the verdicts the hub computed."""
        found = self._found()
        if found["conclusion"] is not None:
            return found["conclusion"]
        return self._conclude_new()

    def _conclude_new(self) -> Mapping[str, Any]:
        return self.hub.conclude_experiment(self.experiment).require().metadata["conclusion"]

    def promote(self, practice: str, statement: str, arm: str | None = None) -> ToolResult:
        """Asks the hub to promote an arm. With no arm named, the one supported arm."""
        if arm is None:
            conclusion = self._found()["conclusion"]
            if conclusion is None:
                raise RunnerError(f"experiment {self.experiment} is not concluded")
            supported = [
                summary["arm"]
                for summary in conclusion["candidates"]
                if summary["verdict"] == "supported"
            ]
            if len(supported) != 1:
                raise RunnerError(
                    f"{len(supported)} arms are supported ({', '.join(supported) or 'none'}); "
                    "name the arm to promote"
                    if supported
                    else "no arm is supported, so nothing can be promoted"
                )
            arm = supported[0]
        return self.hub.promote_practice(
            self.experiment, arm=arm, practice=practice, statement=statement
        ).require()

    # The loop.

    def _progress_from(self, found: Mapping[str, Any]) -> dict[str, ArmProgress]:
        counts = {arm: [0, 0, 0] for arm in self.spec["arms"]}
        kind = self.spec["criterion"]["evidence"]
        for trial in found["trials"]:
            tally = counts[trial["arm"]]
            tally[2] += 1
            if trial["truth"] == kind:
                tally[0 if trial["outcome"]["status"] == "completed" else 1] += 1
        return {arm: ArmProgress(*tally) for arm, tally in counts.items()}

    def progress(self) -> dict[str, ArmProgress]:
        """Each arm's trials so far, read from the hub."""
        return self._progress_from(self._found())

    def run(self, source: TrialSource, *, max_attempts_per_arm: int | None = None) -> RunReport:
        """Opens or picks up the experiment, runs trials until every arm has what the
        pass rule asks for, and has the hub conclude.

        Arms take turns, baseline first, so drift over a session does not favour one
        arm. A candidate with more failed trials than the experiment tolerates gets no
        more trials, because the hub will not support it. If an arm is still short when
        its attempts run out, the experiment is left open: a concluded experiment takes
        no more trials, so the runner does not close one early.
        """
        self.open()
        found = self._found()
        if found["conclusion"] is not None:
            return RunReport(self.experiment, (), found["conclusion"])
        criterion = self.spec["criterion"]
        need = criterion["min_trials"]
        tolerated = criterion["max_failed_trials"]
        budget = self._attempt_budget(max_attempts_per_arm)
        baseline = self.spec["baseline"]
        order = [baseline] + sorted(arm for arm in self.spec["arms"] if arm != baseline)
        recorded: list[ToolResult] = []

        def rejected(arm: str, seen: ArmProgress) -> bool:
            return arm != baseline and seen.failed > tolerated

        progress = self._progress_from(found)
        while True:
            due = [
                arm
                for arm in order
                if progress[arm].counted < need
                and progress[arm].attempts < budget
                and not rejected(arm, progress[arm])
            ]
            if not due:
                break
            # An arm behind the others, after a run that stopped mid-round, catches up first.
            fewest = min(progress[arm].attempts for arm in due)
            due = [arm for arm in due if progress[arm].attempts == fewest]
            for arm in due:
                request = TrialRequest(
                    experiment=self.experiment,
                    arm=arm,
                    parameters=self.spec["arms"][arm],
                    conditions=self.spec["conditions"],
                    metrics=self.spec["metrics"],
                    truth=criterion["evidence"],
                    attempt=progress[arm].attempts + 1,
                )
                recorded.append(self._run_trial(source, request))
            progress = self._held

        short = [
            arm
            for arm in order
            if progress[arm].counted < need and not rejected(arm, progress[arm])
        ]
        if short:
            return RunReport(
                self.experiment,
                tuple(recorded),
                None,
                left_open=(
                    f"after {budget} attempts per arm, {', '.join(short)} still "
                    f"lack {need} counted {criterion['evidence']} trials"
                ),
            )
        return RunReport(self.experiment, tuple(recorded), self.conclude())

    def _run_trial(self, source: TrialSource, request: TrialRequest) -> ToolResult:
        return self.record(request.arm, source(request), attempt=request.attempt)

    def _attempt_budget(self, max_attempts_per_arm: int | None) -> int:
        if max_attempts_per_arm is None:
            criterion = self.spec["criterion"]
            need = criterion["min_trials"]
            tolerated = criterion.get("max_failed_trials", 0)
            return max(2 * need, need + tolerated)
        if isinstance(max_attempts_per_arm, bool) or not isinstance(max_attempts_per_arm, int) or max_attempts_per_arm < 1:
            raise RunnerError("max_attempts_per_arm must be a positive integer")
        return max_attempts_per_arm

    def _found(self) -> dict[str, Any]:
        found = self.hub.experiment(self.experiment)
        if found is None:
            raise RunnerError(f"experiment {self.experiment} is not open")
        return found
