"""Opt-in run ledger for the experiment plan."""

from __future__ import annotations

import json
import tempfile
from contextlib import contextmanager
from importlib.metadata import PackageNotFoundError, version
from pathlib import Path
from typing import Any, Mapping

from ._common import redact
from .hub import Hub, Refused, ToolResult
from .research import Evidence, ExperimentRunner, RunnerError, TrialRequest, TrialSource


MAX_STEP_ATTEMPTS = 2000


PROCEDURE = {
    "name": "run-experiment",
    "parent": None,
    "steps": [
        {"id": step, "title": title, "expects": expects, "required": required}
        for step, title, expects, required in [
            ("store-spec", "Store the experiment spec", ["add_artifact"], True),
            ("open", "Open the experiment", ["research.open_experiment"], True),
            ("trial", "Record a trial", ["add_artifact", "research.record_trial"], True),
            ("conclude", "Conclude the experiment", ["research.conclude_experiment"], True),
            ("approve-promotion", "Approve promotion", ["decide_approval"], False),
            ("promote", "Promote a practice", ["research.promote_practice"], False),
        ]
    ],
}


def _package_version() -> str:
    try:
        return version("lightspeed-agent")
    except PackageNotFoundError:
        return "0.1.0"  # Source checkout without installed metadata.


class LedgerRunner(ExperimentRunner):
    def __init__(
        self, hub: Hub, experiment: str, spec: Mapping[str, Any], options: Any
    ):
        super().__init__(hub, experiment, spec)
        if (
            not isinstance(options, dict)
            or not {"id"} <= set(options) <= {"id", "resumes"}
            or not all(isinstance(value, str) and value for value in options.values())
        ):
            raise RunnerError("run holds id and optionally resumes, each as nonempty text")
        self.run_id = options["id"]
        self.resumes = options.get("resumes")
        self.receipt: dict[str, Any] = {}

    @contextmanager
    def recording(self, *, max_attempts_per_arm: int | None = None):
        hub = self.hub
        ledger = hub.state().get("ledger", {})
        runs = ledger.get("runs", {})
        if self.run_id in runs:
            if runs[self.run_id]["finished"]:
                raise RunnerError(
                    f"run {self.run_id} is finished; use a new run id with resumes={self.run_id}"
                )
            raise RunnerError(
                f"run {self.run_id} is already open. If another runner is working on it, leave it. If its runner was "
                f"killed, close it with {_closing(self.run_id, runs[self.run_id])}, then use a new run id with "
                f"resumes={self.run_id}"
            )
        if self.resumes is not None and self.resumes not in runs:
            raise RunnerError(f"run {self.resumes} to resume was not found")

        arms = self.spec.get("arms")
        if isinstance(arms, Mapping) and arms and (
            max_attempts_per_arm is not None
            or isinstance(self.spec["criterion"].get("min_trials"), int)
        ):
            budget = self._attempt_budget(max_attempts_per_arm)
            if budget > MAX_STEP_ATTEMPTS // len(arms):
                raise RunnerError(
                    f"trial attempt budget exceeds the ledger limit of {MAX_STEP_ATTEMPTS}: "
                    f"{len(arms)} arms × {budget} attempts per arm; lower max_attempts_per_arm"
                )

        with tempfile.TemporaryDirectory(prefix="lsh-ledger-", dir=hub.scratch()) as folder:
            path = Path(folder) / "spec.json"
            path.write_bytes(
                json.dumps(
                    self.spec, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
                    allow_nan=False,
                ).encode("utf-8")
            )
            evidence = Evidence(path, "application/json")
            spec_digest = self.store_evidence(evidence)
            procedure = next(
                (digest for digest, content in ledger.get("procedures", {}).items()
                 if content == PROCEDURE),
                None,
            )
            if procedure is None:
                procedure = hub.register_procedure(PROCEDURE).require().metadata["procedure"]
            hub.start_run(
                self.run_id,
                procedure,
                {"tools": {"lightspeed_agent": _package_version()}, "inputs": {"spec": spec_digest}},
                resumes=self.resumes,
            ).require()
            try:
                with self._attempt("store-spec"):
                    self.store_evidence(evidence)
                yield
            except BaseException as error:
                try:
                    self._finish()
                except Exception as closing_error:
                    raise error from closing_error
                try:
                    error.run_receipt = self.receipt
                except (AttributeError, TypeError):
                    pass
                raise
            else:
                self._finish()

    def _finish(self) -> None:
        result = self.hub.finish_run(self.run_id).require()
        self.receipt = {
            "id": self.run_id, "outcome": result.metadata["outcome"], "receipt": result.artifacts[0],
        }

    @contextmanager
    def _attempt(self, step: str):
        hub = self.hub
        started = hub.start_attempt(self.run_id, step).require()
        failed: list[str] = []
        try:
            self.hub = hub.linked(self.run_id, step, started.metadata["attempt"])
            yield failed.append
        except BaseException as error:
            refused = isinstance(error, Refused)
            artifacts = error.result.artifacts if refused else ()
            detail = f"{type(error).__name__}: {error}" if str(error) else type(error).__name__
            try:
                hub.finish_attempt(
                    self.run_id, step, "refused" if refused else "failed",
                    reason=_reason(error.result.summary if refused else detail),
                    result=artifacts[0] if artifacts else None,
                ).require()
            except Exception as closing_error:
                raise error from closing_error
            raise
        else:
            hub.finish_attempt(
                self.run_id, step, "failed" if failed else "completed",
                reason=_reason(failed[0]) if failed else None,
            ).require()
        finally:
            self.hub = hub

    def open(self) -> ToolResult | None:
        result = super().open()
        if result is None:
            self.hub.skip_step(
                self.run_id, "open", "experiment already open; picked up without a new open event"
            ).require()
        return result

    def _open_new(self) -> ToolResult:
        with self._attempt("open"):
            return super()._open_new()

    def _run_trial(self, source: TrialSource, request: TrialRequest) -> ToolResult:
        with self._attempt("trial") as mark_failed:
            output = source(request)
            result = self.record(request.arm, output, attempt=request.attempt)
            if output.failed is not None:
                mark_failed(output.failed)
            return result

    def _conclude_new(self) -> Mapping[str, Any]:
        with self._attempt("conclude"):
            return super()._conclude_new()

    def promote(self, practice: str, statement: str, arm: str | None = None) -> ToolResult:
        with self._attempt("promote"):
            return super().promote(practice, statement, arm)


def _closing(run_id: str, run: Mapping[str, Any]) -> str:
    """The commands that close a run its runner left open."""
    still_open = [step for step, attempts in run["attempts"].items() if attempts and attempts[-1]["finish"] is None]
    commands = [f"`lsh run done --outcome failed --reason 'the runner was killed' {run_id} {step}`" for step in still_open]
    return " and then ".join([*commands, f"`lsh run finish {run_id}`"])


def _reason(text: str) -> str:
    """`text` as the hub takes a reason: without credentials, and cut to its size limit after that,
    so that a key is not cut in half and missed."""
    return redact(text).replace("\0", " ").encode("utf-8")[:2000].decode("utf-8", "ignore")
