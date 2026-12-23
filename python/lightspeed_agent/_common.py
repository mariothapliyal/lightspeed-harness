"""Shared helpers for lightspeed_agent modules: files, hashes, STEP text and outside programs."""

from __future__ import annotations

import hashlib
import os
import re
import signal
import subprocess
import time
from pathlib import Path
from typing import IO, Any, Iterable, Mapping, Sequence

# How long a stopped program and what it started may take to end by themselves.
STOP_GRACE_S = 3.0

REMOVED = "[credential removed]"
WITHHELD = "withheld: the text looked as if it held a credential"
# The marks the hub refuses in text it is asked to keep (`CREDENTIAL_MARKERS` in
# crates/harness-core/src/ledger.rs), and `sk-` where a word starts.
CREDENTIAL_MARKERS = (
    "-----BEGIN", "AKIA", "ASIA", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "xox", "AIza", "glpat-",
    "hf_", "Bearer ", "eyJ", "lsh_live_", "lsh_trial_",
)
_PREFIXES = "|".join(re.escape(mark) for mark in CREDENTIAL_MARKERS if mark not in ("-----BEGIN", "Bearer "))
# A whole word that holds one of these. It is found once and then taken, so that no word is read again and
# again; the patterns that use it begin where a word does for the same reason.
_SECRET_NAME = r"(?=[\w-]*?(?:api[_-]?key|access[_-]?key|private[_-]?key|token|secret|passw(?:or)?d|credential))[\w-]+"
# A quote mark, with the backslashes it has inside JSON that is itself a JSON string.
_QUOTE = r"\\*['\"]"
# A quoted value, to the mark that closes it (written with as many backslashes) or the end of the text.
_QUOTED = (
    r"(?P<open>(?P<slashes>\\*)(?P<mark>['\"]))(?!\[credential removed\]|(?P=slashes)(?P=mark))"
    r".+?(?P<close>(?<!\\)(?P=slashes)(?P=mark)|\Z)"
)


def _valued(name: str, bare: str) -> re.Pattern[str]:
    """`name`, and the value after it: all of a quoted one, or what `bare` matches."""
    return re.compile(rf"(?is)(?P<name>{name})(?:{_QUOTED}|{bare})")


def _without_value(match: re.Match[str]) -> str:
    return match["name"] + (f"{match['open']}{REMOVED}{match['close']}" if match["open"] else REMOVED)


_CREDENTIALS = (
    # A private key, to its end or the end of the text.
    (re.compile(r"-----BEGIN.*?(?:-----END[^-]*-----|\Z)", re.S), REMOVED),
    # Authorization: Basic abc, and Bearer abc wherever it is.
    (_valued(rf"\b(?:proxy-)?authorization(?:{_QUOTE})?\s*[:=]\s*", r"(?!\[)(?:[a-z]+\s+)?(?:(?!\\+['\"])[^\s'\"])+"),
     _without_value),
    (re.compile(r"(?i)\bbearer\s+(?:(?!\\+['\"])[^\s'\"])+"), REMOVED),
    # --api-key abc, --token=abc, --password 'two words', and the same in a Python list: '--token', 'abc'.
    (_valued(rf"(?<![\w-])--?{_SECRET_NAME}(?:=|\s+|{_QUOTE},\s*)", r"(?![-\[])(?:(?!\\+['\"])[^\s'\",])+"), _without_value),
    # API_KEY=abc, "password": "abc", and \"password\": \"abc\".
    (_valued(rf"(?<![\w-]){_SECRET_NAME}(?:{_QUOTE})?\s*[:=]\s*", r"(?!\[)(?:(?!\\+['\"])[^\s'\",;&])+"), _without_value),
    # https://user:abc@host
    (re.compile(r"(://)[^/\s:@]*:[^/\s@]+@"), rf"\1{REMOVED}@"),
    # Keys known by how they start.
    (re.compile(rf"(?<![^\s'\"])[^\s'\"]*(?:{_PREFIXES})[^\s'\"]*"), REMOVED),
    (re.compile(r"(?<![A-Za-z0-9])sk-[^\s'\"]*"), REMOVED),
)
_SECRET_VARIABLE = re.compile(r"(?i)key|token|secret|passw|credential|auth(?!or)")


def redact(text: str, known: Iterable[str] = ()) -> str:
    """`text` without what looks like a credential.

    The hub's log cannot be edited, so a key that reaches it stays there. Taken out are the
    `known` values, the values of this process's variables whose names say they are secret, and
    anything shaped like a key, a token, a password option or an address with a password in it.
    A last look with the hub's own marks withholds the whole text rather than send it."""
    values = {value for value in known if len(value) >= 4}
    values |= {value for name, value in os.environ.items() if len(value) >= 8 and _SECRET_VARIABLE.search(name)}
    for value in sorted(values, key=len, reverse=True):
        text = text.replace(value, REMOVED)
    for pattern, instead in _CREDENTIALS:
        text = pattern.sub(instead, text)
    return WITHHELD if looks_like_credential(text) else text


def looks_like_credential(text: str) -> bool:
    """The hub's own test, `looks_like_credential` in crates/harness-core/src/ledger.rs."""
    return any(mark in text for mark in CREDENTIAL_MARKERS) or bool(re.search(r"(?<![A-Za-z0-9])sk-", text, re.A))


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
    output: IO[Any] | None = None,
) -> subprocess.CompletedProcess[bytes]:
    """Runs an outside program and, if it runs past `timeout_s` or this process is interrupted,
    ends it with everything it started.

    `subprocess.run` ends only the program itself. A shell script that started a solver, or a
    program that drives a machine, would lose the shell and leave the rest running. The program
    gets a process group of its own, so that the whole group can be ended.

    What it writes is returned, or goes to `output`, a file or stream of ours, if one is given.
    Raises OSError if the program cannot be started and `subprocess.TimeoutExpired` past the limit.
    """
    written = subprocess.PIPE if output is None else output
    with subprocess.Popen(
        command,
        stdin=subprocess.DEVNULL if input is None else subprocess.PIPE,
        stdout=written,
        stderr=written,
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
