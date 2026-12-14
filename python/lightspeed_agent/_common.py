"""Shared streaming I/O and hashing helpers for lightspeed_agent modules."""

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
