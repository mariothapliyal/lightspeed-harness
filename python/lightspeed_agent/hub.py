"""The agent's only door to the harness: the hub, reached through the `lsh` program.

Nothing here reads or writes the harness data directory. Every change is a
command the hub checks, logs and applies, and every read is the hub's own
replay of its log.
"""

from __future__ import annotations

import base64
import json
import math
import os
import subprocess
import tempfile
from copy import copy
from dataclasses import dataclass, field
from decimal import Decimal
from pathlib import Path
from typing import Any, Mapping, Sequence

from ._common import redact

RESULT_KEYS = frozenset(
    ("ok", "summary", "artifacts", "findings", "next_actions", "recovery_hint", "metadata")
)


class HubError(Exception):
    """The hub could not be asked, or its answer was not in the standard shape."""


@dataclass(frozen=True)
class ToolResult:
    """The one shape every hub command returns."""

    ok: bool
    summary: str
    artifacts: tuple[str, ...] = ()
    findings: tuple[str, ...] = ()
    next_actions: tuple[str, ...] = ()
    recovery_hint: str | None = None
    metadata: Mapping[str, Any] = field(default_factory=dict)

    @classmethod
    def from_json(cls, value: Any) -> "ToolResult":
        if not isinstance(value, dict) or set(value) != RESULT_KEYS:
            raise HubError("the hub's answer is not in the standard result shape")
        if not isinstance(value["ok"], bool) or not isinstance(value["summary"], str):
            raise HubError("the hub's answer is not in the standard result shape")
        for key in ("artifacts", "findings", "next_actions"):
            items = value[key]
            if not isinstance(items, list) or not all(isinstance(item, str) for item in items):
                raise HubError(f"the hub's answer has a malformed {key} field")
        if value["recovery_hint"] is not None and not isinstance(value["recovery_hint"], str):
            raise HubError("the hub's answer has a malformed recovery_hint field")
        if not isinstance(value["metadata"], dict):
            raise HubError("the hub's answer has a malformed metadata field")
        return cls(
            ok=value["ok"],
            summary=value["summary"],
            artifacts=tuple(value["artifacts"]),
            findings=tuple(value["findings"]),
            next_actions=tuple(value["next_actions"]),
            recovery_hint=value["recovery_hint"],
            metadata=value["metadata"],
        )

    def require(self) -> "ToolResult":
        """Returns this result, or raises `Refused` if the hub said no."""
        if not self.ok:
            raise Refused(self)
        return self


class Refused(Exception):
    """The hub refused a command. Nothing was changed."""

    def __init__(self, result: ToolResult):
        hint = f" {result.recovery_hint}" if result.recovery_hint else ""
        super().__init__(f"{result.summary}{hint}")
        self.result = result


def number_text(value: Any) -> str:
    """Writes a measurement as the decimal text `lsh` reads, without losing digits."""
    if isinstance(value, bool) or not isinstance(value, (int, float, Decimal)):
        raise ValueError(f"{value!r} is not a number")
    if isinstance(value, float):
        if not math.isfinite(value):
            raise ValueError(f"{value!r} is not a finite number")
        return repr(value)
    if isinstance(value, Decimal):
        if not value.is_finite():
            raise ValueError(f"{value!r} is not a finite number")
        return format(value, "f")
    return str(value)


def find_lsh() -> str:
    """The `lsh` program: `LSH_BIN` if set, otherwise `lsh` on the PATH."""
    return os.environ.get("LSH_BIN", "lsh")


class Hub:
    """Asks the hub on behalf of one actor in one tenant."""

    def __init__(
        self,
        root: str | os.PathLike[str],
        tenant: str,
        actor: str,
        *,
        lsh: str | os.PathLike[str] | None = None,
        # Longer than any declared worker's own limit (180 s in the examples),
        # since one command may run a worker more than once.
        timeout_s: float = 600.0,
    ):
        self.root = Path(root)
        self.tenant = tenant
        self.actor = actor
        self.lsh = str(lsh) if lsh is not None else find_lsh()
        self.timeout_s = timeout_s
        self._link: str | None = None

    def linked(self, run: str, step: str, attempt: int) -> "Hub":
        linked = copy(self)
        linked._link = f"{run}/{step}/{attempt}"
        return linked

    def _ask(self, args: Sequence[str], *, linked: bool = True) -> Any:
        argv = [
            self.lsh,
            f"--root={self.root}",
            f"--tenant={self.tenant}",
            f"--actor={self.actor}",
            *([f"--link={self._link}"] if linked and self._link is not None else []),
            *args,
        ]
        try:
            done = subprocess.run(
                argv,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=self.timeout_s,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            raise HubError(f"could not run {self.lsh}: {error}") from error
        try:
            return json.loads(done.stdout)
        except ValueError as error:
            detail = done.stderr.decode("utf-8", "replace").strip()
            raise HubError(
                f"{self.lsh} exited {done.returncode} without a JSON answer: {detail}"
            ) from error

    def _command(self, args: Sequence[str]) -> ToolResult:
        return ToolResult.from_json(self._ask(args))

    def scratch(self) -> str:
        """The folder for this side's temporary files, which must be outside the data
        directory: only `lsh` writes there."""
        root = Path(self.root).resolve()

        def refuse_inside(folder: Path) -> None:
            if folder == root or root in folder.parents:
                raise HubError(
                    f"the temporary folder {folder} is inside the data directory {root}; "
                    "set TMPDIR to a folder outside it"
                )

        # Python would find its temporary folder by writing a probe file into each
        # candidate in turn, so the search is done here instead: a candidate is
        # checked against the data directory before anything is written into it.
        chosen = tempfile.tempdir
        candidates = _temporary_candidates() if chosen is None else [os.fsdecode(chosen)]
        for candidate in candidates:
            folder = Path(candidate).resolve()
            refuse_inside(folder)
            if _takes_files(folder):
                return str(folder)
        raise HubError("no usable temporary folder; set TMPDIR to one outside the data directory")

    def _query(self, args: Sequence[str]) -> Any:
        answer = self._ask(args, linked=False)
        # A refused read comes back in the result shape; a served one does not.
        if isinstance(answer, dict) and answer.get("ok") is False and set(answer) == RESULT_KEYS:
            raise Refused(ToolResult.from_json(answer))
        return answer

    # Commands. Each returns the hub's result; a refusal has ok == False.

    def command(self, args: Sequence[str]) -> ToolResult:
        """Any `lsh` command, given as its arguments, answered in the result shape."""
        return self._command(list(args))

    def create_part(self, part: str, name: str) -> ToolResult:
        return self._command(["create-part", "--", part, name])

    def create_revision(
        self,
        part: str,
        *,
        artifacts: Mapping[str, str],
        parent: str | None = None,
        units: Mapping[str, str] | None = None,
        material: str | None = None,
        quantity: int | None = None,
    ) -> ToolResult:
        args = ["create-revision"]
        if parent is not None:
            args.append(f"--parent={parent}")
        for role, digest in sorted(artifacts.items()):
            args.append(f"--artifact={role}={digest}")
        for role, unit in sorted((units or {}).items()):
            args.append(f"--unit={role}={unit}")
        if material is not None:
            args.append(f"--material={material}")
        if quantity is not None:
            args.append(f"--quantity={quantity}")
        return self._command([*args, "--", part])

    def inspect_geometry(self, revision: str, *, cross_check: str | None = None) -> ToolResult:
        args = ["inspect-geometry"]
        if cross_check is not None:
            args.append(f"--cross-check={cross_check}")
        return self._command([*args, "--", revision])

    def register_procedure(self, content: Mapping[str, Any]) -> ToolResult:
        with tempfile.TemporaryDirectory(prefix="lsh-procedure-", dir=self.scratch()) as folder:
            path = Path(folder) / "procedure.json"
            path.write_text(json.dumps(content, allow_nan=False), encoding="utf-8")
            return self._command(["run", "procedure", str(path)])

    def start_run(
        self, run: str, procedure: str, environment: Mapping[str, Any], *, resumes: str | None = None
    ) -> ToolResult:
        with tempfile.TemporaryDirectory(prefix="lsh-env-", dir=self.scratch()) as folder:
            path = Path(folder) / "environment.json"
            path.write_text(json.dumps(environment, allow_nan=False), encoding="utf-8")
            args = ["run", "start", f"--procedure={procedure}", f"--env={path}"]
            if resumes is not None:
                args.append(f"--resumes={resumes}")
            return self._command([*args, "--", run])

    def start_attempt(self, run: str, step: str) -> ToolResult:
        return self._command(["run", "attempt", "--", run, step])

    def finish_attempt(
        self, run: str, step: str, outcome: str, *, reason: str | None = None,
        result: str | None = None,
    ) -> ToolResult:
        args = ["run", "done", f"--outcome={outcome}"]
        if reason is not None:
            args.append(f"--reason={redact(reason)}")
        if result is not None:
            args.append(f"--result={result}")
        return self._command([*args, "--", run, step])

    def skip_step(self, run: str, step: str, reason: str) -> ToolResult:
        return self._command(["run", "deviate", "--kind=skipped", f"--reason={redact(reason)}", "--", run, step])

    def finish_run(self, run: str) -> ToolResult:
        return self._command(["run", "finish", "--", run])

    def show_run(self, run: str) -> dict[str, Any]:
        return self._query(["run", "show", "--", run])

    def run_measure_events(self) -> dict[str, Any]:
        return self._query(["run", "measure-events"])

    def add_artifact(self, file: str | os.PathLike[str], media_type: str) -> ToolResult:
        return self._command(["add-artifact", f"--media-type={media_type}", "--", str(file)])

    def artifact(self, digest: str) -> bytes:
        """A stored artifact's bytes, checked by the hub against its digest."""
        return base64.b64decode(self._query(["get-artifact", "--", digest])["bytes_base64"], validate=True)

    def open_experiment(self, experiment: str, spec: Mapping[str, Any]) -> ToolResult:
        with tempfile.TemporaryDirectory(prefix="lsh-spec-", dir=self.scratch()) as folder:
            path = Path(folder) / "spec.json"
            path.write_text(json.dumps(spec, allow_nan=False), encoding="utf-8")
            return self._command(["research", "open", "--", experiment, str(path)])

    def record_trial(
        self,
        experiment: str,
        *,
        arm: str,
        attempt: int,
        truth: str,
        measurements: Mapping[str, Any] | None = None,
        evidence: Sequence[str] = (),
        failed: str | None = None,
        note: str | None = None,
    ) -> ToolResult:
        """Records one trial. `attempt` is which try on the arm it is, starting at 1;
        the hub refuses a number that is not the arm's next. Anything in `failed` or `note` that
        looks like a credential is taken out first, because the log cannot be edited. The
        evidence files are stored as they are."""
        if isinstance(attempt, bool) or not isinstance(attempt, int) or attempt < 1:
            raise ValueError(f"attempt {attempt!r} is not a whole number from 1 up")
        args = ["research", "trial", f"--arm={arm}", f"--attempt={attempt}", f"--truth={truth}"]
        for metric, value in (measurements or {}).items():
            if "=" in metric:
                raise ValueError(f"metric name {metric!r} contains '='")
            args.append(f"--measure={metric}={number_text(value)}")
        args += [f"--evidence={digest}" for digest in evidence]
        if failed is not None:
            args.append(f"--failed={redact(failed)}")
        if note is not None:
            args.append(f"--note={redact(note)}")
        return self._command([*args, "--", experiment])

    def conclude_experiment(self, experiment: str) -> ToolResult:
        return self._command(["research", "conclude", "--", experiment])

    def promote_practice(
        self, experiment: str, *, arm: str, practice: str, statement: str
    ) -> ToolResult:
        return self._command(
            [
                "research",
                "promote",
                f"--arm={arm}",
                f"--practice={practice}",
                f"--statement={statement}",
                "--",
                experiment,
            ]
        )

    def record_structural(self, product_revision: str, report: str) -> ToolResult:
        """Has the hub read a stored FieldCraft report about a part of a product revision.
        The hub decides what the report says; nothing about the result is stated here."""
        return self._command(["requirement", "structural", "--", product_revision, report])

    def retire_practice(self, practice: str, *, reason: str) -> ToolResult:
        return self._command(["research", "retire", f"--reason={reason}", "--", practice])

    # Reads. Each raises `Refused` if the hub cannot serve it.

    def practices(
        self, *, subject: str | None = None, conditions: Mapping[str, str] | None = None
    ) -> dict[str, Any]:
        args = ["research", "practices"]
        if subject is not None:
            args.append(f"--subject={subject}")
        for key, value in (conditions or {}).items():
            if "=" in key:
                raise ValueError(f"condition name {key!r} contains '='")
            args.append(f"--condition={key}={value}")
        return self._query(args)

    def state(self) -> dict[str, Any]:
        return self._query(["state"])

    def verify(self) -> dict[str, Any]:
        """Has the hub rebuild the state from its log and re-check every artifact."""
        return self._query(["verify"])

    def experiment(self, experiment: str) -> dict[str, Any] | None:
        """One experiment, or None if the tenant has none by that name. Asks for that one only: a
        runner reads it at every trial, and the whole state grows with everything else in the tenant."""
        try:
            return self._query(["research", "show", "--", experiment])
        except Refused as refusal:
            if f"experiment {experiment} was not found" in refusal.result.summary:
                return None
            raise


def _temporary_candidates() -> list[str]:
    """The folders Python would try for temporary files, in its order."""
    listed = getattr(tempfile, "_candidate_tempdir_list", None)
    if listed is not None:
        return list(listed())
    named = [os.environ[name] for name in ("TMPDIR", "TEMP", "TMP") if os.environ.get(name)]
    return [*named, os.getcwd()]


def _takes_files(folder: Path) -> bool:
    try:
        handle, name = tempfile.mkstemp(prefix="lsh-probe-", dir=folder)
    except OSError:
        return False
    os.close(handle)
    os.unlink(name)
    return True
