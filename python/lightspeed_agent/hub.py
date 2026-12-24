"""The agent's only door to the harness: the hub, reached through the `lsh` program.

Nothing here reads or writes the harness data directory. Every change is a
command the hub checks, logs and applies, and every read is the hub's own
replay of its log.
"""

from __future__ import annotations

import json
import math
import os
import select
import subprocess
import tempfile
import threading
import time
import weakref
from copy import copy
from dataclasses import dataclass, field
from decimal import Decimal
from pathlib import Path
from typing import Any, Mapping, Sequence

RESULT_KEYS = frozenset(
    ("ok", "summary", "artifacts", "findings", "next_actions", "recovery_hint", "metadata")
)
_GLOBAL_FLAGS = frozenset(
    ("--root", "--tenant", "--actor", "--shop", "--design-worker", "--assembly-worker")
)


def _has_global_override(args: Sequence[str]) -> bool:
    for arg in args:
        if arg == "--":
            break
        if arg in _GLOBAL_FLAGS or any(arg.startswith(f"{flag}=") for flag in _GLOBAL_FLAGS):
            return True
    return False


def _terminate_process(proc: subprocess.Popen[bytes]) -> None:
    if proc.stdin is not None:
        try:
            proc.stdin.close()
        except OSError:
            pass
    try:
        proc.wait(timeout=2.0)
    except subprocess.TimeoutExpired:
        try:
            proc.terminate()
            proc.wait(timeout=2.0)
        except (OSError, subprocess.TimeoutExpired):
            try:
                proc.kill()
                proc.wait(timeout=2.0)
            except (OSError, subprocess.TimeoutExpired):
                pass
    for pipe in (proc.stdout, proc.stderr):
        if pipe is not None:
            try:
                pipe.close()
            except OSError:
                pass


class _Session:
    """Manages one lazy persistent `lsh serve-session` child process."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._proc: subprocess.Popen[bytes] | None = None
        self._config: tuple[str, str, str, str] | None = None
        self._buf = bytearray()
        self._finalizer: weakref.finalize | None = None

    def close(self) -> None:
        with self._lock:
            self._close_locked()

    def _close_locked(self) -> None:
        finalizer = self._finalizer
        self._finalizer = None
        if finalizer is not None:
            finalizer.detach()
        proc = self._proc
        self._proc = None
        self._config = None
        self._buf.clear()
        if proc is not None:
            _terminate_process(proc)

    def _start_locked(self, config: tuple[str, str, str, str]) -> subprocess.Popen[bytes]:
        lsh, root, tenant, actor = config
        argv = [
            lsh,
            f"--root={root}",
            f"--tenant={tenant}",
            f"--actor={actor}",
            "serve-session",
        ]
        try:
            proc = subprocess.Popen(
                argv,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                bufsize=0,
            )
        except OSError as error:
            raise HubError(f"could not run {lsh}: {error}") from error
        self._proc = proc
        self._config = config
        self._buf.clear()
        self._finalizer = weakref.finalize(self, _terminate_process, proc)
        return proc

    def _readline_locked(
        self, proc: subprocess.Popen[bytes], deadline: float, lsh: str, timeout_s: float
    ) -> bytes:
        assert proc.stdout is not None
        fd = proc.stdout.fileno()
        while True:
            newline = self._buf.find(b"\n")
            if newline != -1:
                line = bytes(self._buf[: newline + 1])
                del self._buf[: newline + 1]
                return line
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                self._close_locked()
                raise HubError(f"could not run {lsh}: timed out after {timeout_s}s")
            ready, _, _ = select.select([fd], [], [], remaining)
            if not ready:
                self._close_locked()
                raise HubError(f"could not run {lsh}: timed out after {timeout_s}s")
            chunk = os.read(fd, 65536)
            if not chunk:
                line = bytes(self._buf)
                self._buf.clear()
                return line
            self._buf.extend(chunk)

    def ask(
        self,
        lsh: str,
        root: Path,
        tenant: str,
        actor: str,
        args: Sequence[str],
        *,
        link: str | None,
        timeout_s: float,
    ) -> Any:
        config = (lsh, str(root), tenant, actor)
        payload = (
            json.dumps({"args": list(args), "link": link}, allow_nan=False).encode("utf-8")
            + b"\n"
        )
        with self._lock:
            reused = (
                self._proc is not None
                and self._config == config
                and self._proc.poll() is None
            )
            if not reused:
                self._close_locked()
            while True:
                proc = self._proc
                if proc is None:
                    proc = self._start_locked(config)
                assert proc.stdin is not None
                try:
                    proc.stdin.write(payload)
                    proc.stdin.flush()
                except OSError:
                    # The child may have written a startup refusal to stdout before exiting.
                    pass
                deadline = time.monotonic() + timeout_s
                line = self._readline_locked(proc, deadline, lsh, timeout_s)
                if not line:
                    detail = ""
                    if proc.stderr is not None:
                        try:
                            detail = proc.stderr.read().decode("utf-8", "replace").strip()
                        except OSError:
                            detail = ""
                    returncode = proc.poll()
                    self._close_locked()
                    if reused:
                        reused = False
                        continue
                    raise HubError(
                        f"{lsh} exited {returncode} without a JSON answer: {detail}"
                    )
                try:
                    envelope = json.loads(line)
                except ValueError as error:
                    self._close_locked()
                    raise HubError(
                        f"{lsh} returned a non-JSON session answer: {error}"
                    ) from error
                if not isinstance(envelope, dict):
                    self._close_locked()
                    raise HubError(f"{lsh} returned a malformed session answer")
                if "result" in envelope:
                    if proc.poll() is not None:
                        self._close_locked()
                    return envelope["result"]
                if "error" in envelope:
                    code = envelope.get("exit_code", 2)
                    raise HubError(
                        f"{lsh} exited {code} without a JSON answer: {envelope['error']}"
                    )
                self._close_locked()
                raise HubError(f"{lsh} returned a malformed session answer")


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
        self._session = _Session()

    def close(self) -> None:
        """Closes the persistent `lsh` session process, if one is running."""
        self._session.close()

    def __enter__(self) -> "Hub":
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def linked(self, run: str, step: str, attempt: int) -> "Hub":
        linked = copy(self)
        linked._link = f"{run}/{step}/{attempt}"
        return linked

    def _ask_oneshot(self, args: Sequence[str], *, linked: bool = True) -> Any:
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

    def _ask(self, args: Sequence[str], *, linked: bool = True) -> Any:
        if _has_global_override(args):
            return self._ask_oneshot(args, linked=linked)
        link = self._link if linked else None
        return self._session.ask(
            self.lsh,
            self.root,
            self.tenant,
            self.actor,
            args,
            link=link,
            timeout_s=self.timeout_s,
        )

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
            args.append(f"--reason={reason}")
        if result is not None:
            args.append(f"--result={result}")
        return self._command([*args, "--", run, step])

    def skip_step(self, run: str, step: str, reason: str) -> ToolResult:
        return self._command(["run", "deviate", "--kind=skipped", f"--reason={reason}", "--", run, step])

    def finish_run(self, run: str) -> ToolResult:
        return self._command(["run", "finish", "--", run])

    def show_run(self, run: str) -> dict[str, Any]:
        return self._query(["run", "show", "--", run])

    def run_measure_events(self) -> dict[str, Any]:
        return self._query(["run", "measure-events"])

    def add_artifact(self, file: str | os.PathLike[str], media_type: str) -> ToolResult:
        return self._command(["add-artifact", f"--media-type={media_type}", "--", str(file)])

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
        the hub refuses a number that is not the arm's next."""
        if isinstance(attempt, bool) or not isinstance(attempt, int) or attempt < 1:
            raise ValueError(f"attempt {attempt!r} is not a whole number from 1 up")
        args = ["research", "trial", f"--arm={arm}", f"--attempt={attempt}", f"--truth={truth}"]
        for metric, value in (measurements or {}).items():
            if "=" in metric:
                raise ValueError(f"metric name {metric!r} contains '='")
            args.append(f"--measure={metric}={number_text(value)}")
        args += [f"--evidence={digest}" for digest in evidence]
        if failed is not None:
            args.append(f"--failed={failed}")
        if note is not None:
            args.append(f"--note={note}")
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
        return self._query(["research", "show", "--", experiment])

    def ledger_snapshot(self) -> dict[str, Any]:
        return self._query(["run", "ledger-snapshot"])

    def sourcing_policy(self) -> dict[str, Any] | None:
        return self._query(["product", "sourcing-policy"])

    def pmi_context(self, revision: str) -> dict[str, Any] | None:
        return self._query(["revision", "pmi-context", "--", revision])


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
