"""Shared helpers for lightspeed_agent modules: files, hashes and STEP text."""

from __future__ import annotations

import hashlib
from pathlib import Path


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
