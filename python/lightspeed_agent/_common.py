"""Shared helpers for lightspeed_agent modules: files, hashes, STEP text and outside programs."""

from __future__ import annotations

import hashlib
import os
import signal
import subprocess
import time
from pathlib import Path
from typing import Mapping, Sequence

# How long a stopped program and what it started may take to end by themselves.
STOP_GRACE_S = 3.0


def file_digest(path: Path) -> str:
    """Computes the SHA-256 hex digest of `path` in 128 KiB streaming chunks."""
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(128 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def read_bounded(
    path: Path,
    limit: int,
    what: str,
    *,
    error_cls: type[Exception] = ValueError,
) -> bytes:
    """Reads `path` up to `limit` bytes, raising `error_cls` if missing or oversized."""
    if not path.is_file():
        raise error_cls(f"{what} was not written")
    with path.open("rb") as handle:
        data = handle.read(limit + 1)
    if len(data) > limit:
        raise error_cls(f"{what} is larger than {limit} bytes")
    return data


def step_string(text: str) -> bytes:
    """`text` as a STEP string literal's contents: quotes doubled, anything past ASCII as \\X2\\ hex."""
    out, wide = [], []
    for char in text.replace("'", "''"):
        if ord(char) < 128:
            if wide:
                out.append("\\X2\\" + "".join(f"{ord(c):04X}" for c in wide) + "\\X0\\")
                wide = []
            out.append(char)
        else:
            wide.append(char)
    if wide:
        out.append("\\X2\\" + "".join(f"{ord(c):04X}" for c in wide) + "\\X0\\")
    return "".join(out).encode("ascii")


def run_program(
    command: Sequence[str] | str,
    *,
    timeout_s: float,
    input: bytes | None = None,
    env: Mapping[str, str] | None = None,
    cwd: str | os.PathLike[str] | None = None,
    shell: bool = False,
    capture: bool = True,
) -> subprocess.CompletedProcess[bytes]:
    """Runs an outside program and, if it runs past `timeout_s` or this process is interrupted,
    ends it with everything it started.

    `subprocess.run` ends only the program itself. A shell script that started a solver, or a
    program that drives a machine, would lose the shell and leave the rest running. The program
    gets a process group of its own, so that the whole group can be ended.

    Raises OSError if the program cannot be started and `subprocess.TimeoutExpired` past the limit.
    """
    pipe = subprocess.PIPE if capture else None
    with subprocess.Popen(
        command,
        stdin=subprocess.DEVNULL if input is None else subprocess.PIPE,
        stdout=pipe,
        stderr=pipe,
        env=env,
        cwd=cwd,
        shell=shell,
        start_new_session=os.name == "posix",
    ) as process:
        try:
            stdout, stderr = process.communicate(input, timeout=timeout_s)
        except BaseException:
            _stop_group(process)
            raise
    return subprocess.CompletedProcess(command, process.returncode, stdout, stderr)


def _stop_group(process: subprocess.Popen[bytes]) -> None:
    """Asks the program and what it started to end, waits, then ends them."""
    if os.name != "posix":
        process.kill()
    else:
        deadline = time.monotonic() + STOP_GRACE_S
        try:
            os.killpg(process.pid, signal.SIGTERM)
            while time.monotonic() < deadline:
                process.poll()
                os.killpg(process.pid, 0)
                time.sleep(0.02)
            os.killpg(process.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass  # The whole group has ended.
    try:
        # A program that left the group may still hold the pipes, so this wait is bounded too.
        process.communicate(timeout=1)
    except (subprocess.TimeoutExpired, OSError, ValueError):
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None:
                stream.close()
