"""Specify PMI as a pinned worker: reads a STEP part's features and its AP242 PMI.

The binary is the official Linux x86_64 `specify-pmi` release, checked by its SHA-256
before it runs. It runs on a copy of the part in a fresh folder, with a timeout, size
limits and an environment holding only `PATH`. Its analysis must name the copy's own
SHA-256, so a result is never attached to another file.

What it reports is advisory: PMI the file states becomes draft requirements sourced to
the file, what the file leaves out becomes open questions, and the tool's suggested
answers stay suggestions. Its holes are compared with the hub's own STEP reader;
a hole only one of them finds, or on which they disagree, is a finding.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

from .hub import HubError, Refused

SPECIFY_PMI_VERSION = "0.4.0"
SPECIFY_PMI_SHA256 = "ed668bb05a3f900b61ceb61edb950b55566e12bd3dc359347009337c724a37d2"
DEFAULT_TIMEOUT_S = 120.0
MAX_STEP_BYTES = 64 * 1024 * 1024
MAX_REPORT_BYTES = 32 * 1024 * 1024
MATCH_TOL_MM = 0.01
PARALLEL_TOL = 1e-6

_RA_PATTERN = re.compile(r"^Ra\s+([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)(?:\s*(.+?))?$")
_RA_UNITS: dict[str, tuple[str, float]] = {
    "um": ("um", 1.0),
    "µm": ("um", 1.0),
    "μm": ("um", 1.0),
    "micron": ("um", 1.0),
    "microns": ("um", 1.0),
    "mm": ("mm", 1.0),
    "cm": ("cm", 1.0),
    "m": ("m", 1.0),
    "in": ("in", 1.0),
    "inch": ("in", 1.0),
    "inches": ("in", 1.0),
    '"': ("in", 1.0),
    "ft": ("ft", 1.0),
    "foot": ("ft", 1.0),
    "feet": ("ft", 1.0),
    "uin": ("in", 1e-6),
    "µin": ("in", 1e-6),
    "μin": ("in", 1e-6),
    "microinch": ("in", 1e-6),
    "microinches": ("in", 1e-6),
}


class SpecifyPmiError(Exception):
    pass


class TimedOut(SpecifyPmiError):
    pass


def file_digest(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(128 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def engine(sha256: str = SPECIFY_PMI_SHA256) -> dict:
    return {"name": "Specify PMI", "version": SPECIFY_PMI_VERSION, "sha256": sha256}


def pinned(binary: Path, sha256: str) -> Path:
    try:
        binary = binary.resolve(strict=True)
    except OSError as error:
        raise SpecifyPmiError(f"no specify-pmi at {binary}") from error
    if not binary.is_file() or file_digest(binary) != sha256:
        raise SpecifyPmiError(f"use the official Linux x86_64 specify-pmi {SPECIFY_PMI_VERSION} release binary")
    return binary


def read_bounded(path: Path, limit: int, what: str) -> bytes:
    if not path.is_file():
        raise SpecifyPmiError(f"{what} was not written")
    with path.open("rb") as file:
        data = file.read(limit + 1)
    if len(data) > limit:
        raise SpecifyPmiError(f"{what} is larger than {limit} bytes")
    return data


def run(binary: Path, args: list[str], work: Path, timeout_s: float) -> None:
    try:
        done = subprocess.run(
            [str(binary), *args], cwd=work, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE, env={"PATH": "/usr/bin:/bin", "HOME": str(work)}, timeout=timeout_s,
        )
    except subprocess.TimeoutExpired as error:
        raise TimedOut(f"specify-pmi {args[0]} ran past {timeout_s:g} s") from error
    if done.returncode != 0:
        detail = done.stderr.decode("utf-8", "replace").strip().splitlines()[-1:] or ["no message"]
        raise SpecifyPmiError(f"specify-pmi {args[0]} exited {done.returncode}: {detail[0][:500]}")


def analyse(binary: Path, step: Path, *, sha256: str = SPECIFY_PMI_SHA256,
            timeout_s: float = DEFAULT_TIMEOUT_S, scratch: str | None = None) -> dict:
    """Runs `specify-pmi analyse` on a copy of `step` and returns the normalised report."""
    binary = pinned(binary, sha256)
    data = read_bounded(step, MAX_STEP_BYTES, "the STEP file")
    source = hashlib.sha256(data).hexdigest()
    with tempfile.TemporaryDirectory(prefix="lsh-specify-pmi-", dir=scratch) as folder:
        work = Path(folder)
        (work / "part.step").write_bytes(data)
        run(binary, ["analyse", "part.step", "--output", "analysis.json"], work, timeout_s)
        try:
            raw = json.loads(read_bounded(work / "analysis.json", MAX_REPORT_BYTES, "the analysis"))
        except ValueError as error:
            raise SpecifyPmiError("the analysis is not JSON") from error
    return report(raw, source, sha256)


def report(raw: Any, source: str, sha256: str = SPECIFY_PMI_SHA256) -> dict:
    if not isinstance(raw, dict) or raw.get("schema") != 1:
        raise SpecifyPmiError("the analysis is not schema 1")
    binding = raw.get("binding") or {}
    if binding.get("source_sha256") != source:
        raise SpecifyPmiError("the analysis names another file than the one given")
    stated = raw.get("part") or {}
    rows = (raw.get("table") or {}).get("rows") or []
    if not isinstance(stated, dict) or not isinstance(rows, list):
        raise SpecifyPmiError("the analysis has an unexpected shape")
    drafts, extra_questions = file_requirements_and_questions(stated)
    questions = [
        {"id": row["id"], "suggestion": row.get("suggestion"), "suggestion_is": "tool_suggestion"}
        for row in rows if isinstance(row, dict) and row.get("state") == "gap" and row.get("open")
    ]
    seen_q = {q["id"] for q in questions}
    for extra in extra_questions:
        if extra["id"] not in seen_q:
            questions.append(extra)
            seen_q.add(extra["id"])
    return {
        "evidence": "advisory",
        "engine": engine(sha256),
        "source_sha256": source,
        "holes": [hole(feature) for feature in raw.get("features") or [] if feature.get("family") == "holes"],
        "existing_pmi": raw.get("existing") or [],
        "requirements": drafts,
        "questions": questions,
    }


def positive(value: Any, what: str) -> float:
    number = finite(value, what)
    if number <= 0:
        raise SpecifyPmiError(f"{what} must be above zero")
    return number


def hole(feature: dict) -> dict:
    record = feature.get("record") or {}
    axis = vector(record.get("axis"), "hole axis")
    if math.dist(axis, (0, 0, 0)) == 0:
        raise SpecifyPmiError("hole axis is zero")
    return {
        "id": feature.get("id"),
        "diameter_mm": positive(record.get("diameter"), "hole diameter"),
        "depth_mm": positive(record.get("depth"), "hole depth"),
        "through": record.get("bottom") == "through",
        "axis_point_mm": vector(record.get("location"), "hole location"),
        "axis_direction": axis,
        "recesses": [
            {"kind": kind, "diameter_mm": positive(recess.get("diameter"), f"{kind} diameter"),
             "depth_mm": positive(recess.get("depth"), f"{kind} depth")}
            for kind in ("cbore", "spotface") if isinstance(recess := record.get(kind), dict)
        ],
    }


def _parse_ra_length(value: str) -> dict | None:
    """Parses `Ra <number> <unit>` into a harness-core Length dict; returns None if unit is missing or unknown."""
    match = _RA_PATTERN.fullmatch(value.strip())
    if not match:
        return None
    raw_num, raw_unit = match.group(1), match.group(2)
    if not raw_unit:
        return None
    mapped = _RA_UNITS.get(raw_unit.strip())
    if mapped is None:
        return None
    try:
        numeric = float(raw_num)
    except ValueError:
        return None
    if not math.isfinite(numeric) or numeric <= 0:
        return None
    target_unit, scale = mapped
    return {"value": numeric * scale, "unit": target_unit}


def file_requirements_and_questions(stated: dict) -> tuple[list[dict], list[dict]]:
    """Part-wide PMI the file states, plus open questions where units are omitted instead of guessing."""
    drafts: list[dict] = []
    questions: list[dict] = []
    for key, stated_value in sorted(stated.items()):
        values = stated_value if isinstance(stated_value, list) else [stated_value]
        for value in values:
            if isinstance(value, str) and value.strip():
                req, question = file_requirement_with_question(key, value)
                drafts.append({"requirement": req, "source": "file", "confirmed": False})
                if question is not None:
                    questions.append(question)
    return drafts, questions


def file_requirements(stated: dict) -> list[dict]:
    """Part-wide PMI the file states, as draft requirements whose source is the file."""
    drafts, _ = file_requirements_and_questions(stated)
    return drafts


def file_requirement_with_question(key: str, value: str) -> tuple[dict, dict | None]:
    cleaned = value.strip()
    if key == "material":
        return {"kind": "material", "spec": cleaned}, None
    if key == "surface_finish":
        parsed = _parse_ra_length(cleaned)
        if parsed is not None:
            return {"kind": "surface_finish", "ra_max": parsed}, None
        return (
            {"kind": "note", "text": f"surface finish: {cleaned}"},
            {"id": "part.surface_finish_unit", "suggestion": None, "suggestion_is": "tool_suggestion"},
        )
    return {"kind": "note", "text": f"{key.replace('_', ' ')}: {cleaned}"}, None


def file_requirement(key: str, value: str) -> dict:
    requirement, _ = file_requirement_with_question(key, value)
    return requirement


def finite(value: Any, what: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise SpecifyPmiError(f"{what} is not a finite number")
    return float(value)


def vector(value: Any, what: str) -> list[float]:
    if not isinstance(value, list) or len(value) != 3:
        raise SpecifyPmiError(f"{what} is not three numbers")
    return [finite(item, what) for item in value]


def unit(direction: list[float]) -> list[float] | None:
    norm = math.dist(direction, (0, 0, 0))
    return [x / norm for x in direction] if norm > 0 else None


def span(hole: dict, along: list[float]) -> tuple[float, float]:
    """Where the hole starts and ends, measured along `along`."""
    direction = unit(hole["axis_direction"]) or [0.0, 0.0, 0.0]
    start = sum(p * a for p, a in zip(hole["axis_point_mm"], along))
    end = start + hole["length_mm"] * sum(d * a for d, a in zip(direction, along))
    return min(start, end), max(start, end)


def same_hole(a: dict, b: dict, tol: float) -> bool:
    """On one axis line, with the same diameter, the same start and end along it, and both through or both blind."""
    if not same_axis(a, b, tol) or abs(a["diameter_mm"] - b["diameter_mm"]) > tol or a["through"] != b["through"]:
        return False
    along = unit(a["axis_direction"]) or [0.0, 0.0, 0.0]
    return all(abs(x - y) <= tol for x, y in zip(span(a, along), span(b, along)))


def same_axis(a: dict, b: dict, tol: float) -> bool:
    da, db = a["axis_direction"], b["axis_direction"]
    na, nb = math.dist(da, (0, 0, 0)), math.dist(db, (0, 0, 0))
    if na == 0 or nb == 0:
        return False
    da, db = [x / na for x in da], [x / nb for x in db]
    cross = (da[1] * db[2] - da[2] * db[1], da[2] * db[0] - da[0] * db[2], da[0] * db[1] - da[1] * db[0])
    if math.dist(cross, (0, 0, 0)) > PARALLEL_TOL:
        return False
    offset = [p - q for p, q in zip(b["axis_point_mm"], a["axis_point_mm"])]
    along = sum(o * d for o, d in zip(offset, da))
    return math.dist(offset, [along * d for d in da]) <= tol


def pieces(pmi: dict) -> list[dict]:
    """A hole's cylinders from its rim, widest first: any spotface, counterbore, then the bore below them."""
    direction = unit(pmi["axis_direction"]) or [0.0, 0.0, 0.0]
    down, out = 0.0, []
    for recess in sorted(pmi.get("recesses", []), key=lambda r: -r["diameter_mm"]):
        out.append({"id": f"{pmi['id']}:{recess['kind']}", "diameter_mm": recess["diameter_mm"], "through": True,
                    "axis_point_mm": [p + d * down for p, d in zip(pmi["axis_point_mm"], direction)],
                    "axis_direction": pmi["axis_direction"], "length_mm": recess["depth_mm"]})
        down += recess["depth_mm"]
    out.append({**pmi, "axis_point_mm": [p + d * down for p, d in zip(pmi["axis_point_mm"], direction)],
                "length_mm": pmi["depth_mm"]})
    return out


def cross_check(pmi_holes: list[dict], reader_features: list[dict], tol: float = MATCH_TOL_MM) -> dict:
    """Pairs Specify PMI's holes with the reader's by axis line, extent along it, diameter and whether they go through."""
    reader = [
        {"id": f.get("id"), "diameter_mm": f["diameter_mm"], "through": bool(f.get("through")),
         "axis_point_mm": f["axis_origin_mm"], "axis_direction": f["axis_direction"], "length_mm": f["length_mm"]}
        for f in reader_features if f.get("kind") == "hole"
    ]
    agreed, only_pmi = [], []
    for pmi in (piece for hole_ in pmi_holes for piece in pieces(hole_)):
        match = next((r for r in reader if same_hole(pmi, r, tol)), None)
        if match is None:
            only_pmi.append(pmi["id"])
        else:
            reader.remove(match)
            agreed.append({"specify_pmi": pmi["id"], "reader": match["id"]})
    only_reader = [r["id"] for r in reader]
    return {"agreed": agreed, "only_specify_pmi": only_pmi, "only_reader": only_reader,
            "passed": not only_pmi and not only_reader}


def reader_features(hub: Any, part: str, step: Path) -> list[dict]:
    """The hub's STEP reader's features of `step`, in a throwaway data folder."""
    from .hub import Hub

    with tempfile.TemporaryDirectory(prefix="lsh-pmi-reader-", dir=hub.scratch()) as folder:
        scratch = Hub(Path(folder) / "data", hub.tenant, hub.actor, lsh=hub.lsh)
        scratch.create_part(part, part).require()
        [digest] = scratch.add_artifact(step, "model/step").require().artifacts
        revision = scratch.create_revision(part, artifacts={"geometry": digest}).require()
        inspected = scratch.inspect_geometry(revision.metadata["revision"]).require()
    if inspected.metadata.get("passed") is not True:
        detail = "; ".join(inspected.findings) or inspected.summary
        raise SpecifyPmiError(f"the hub's STEP reader failed geometry inspection: {detail}")
    return inspected.metadata.get("features") or []


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="python -m lightspeed_agent.specify_pmi", allow_abbrev=False)
    sub = parser.add_subparsers(dest="action", required=True)
    read = sub.add_parser(
        "analyse",
        help="read a STEP part's features and PMI, checked against the hub's reader",
        allow_abbrev=False,
    )
    read.add_argument("step", type=Path)
    read.add_argument("--binary", type=Path, default=os.environ.get("LSH_SPECIFY_PMI"), required=False)
    read.add_argument(
        "--root",
        type=Path,
        default=Path(os.environ["LSH_ROOT"]) if os.environ.get("LSH_ROOT") else None,
        help="hub data folder whose reader the holes are checked against (default LSH_ROOT)",
    )
    read.add_argument("--tenant", default=os.environ.get("LSH_TENANT"))
    read.add_argument("--actor", default=os.environ.get("LSH_ACTOR"))
    read.add_argument("--lsh", help="the lsh program (default LSH_BIN or lsh on the PATH)")
    read.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT_S)
    args = parser.parse_args(argv)
    if args.binary is None:
        parser.error("set --binary or LSH_SPECIFY_PMI to the pinned specify-pmi")
    try:
        hub = None
        if args.root is not None:
            from .hub import Hub

            if not args.tenant or not args.actor:
                parser.error("--root needs --tenant and --actor")
            hub = Hub(args.root, args.tenant, args.actor, lsh=args.lsh)
        result = analyse(
            args.binary,
            args.step,
            timeout_s=args.timeout,
            scratch=hub.scratch() if hub is not None else None,
        )
        if hub is not None:
            result["reader_check"] = cross_check(result["holes"], reader_features(hub, "pmi-check", args.step))
    except (SpecifyPmiError, HubError, Refused, OSError, ValueError) as error:
        print(json.dumps({"status": "refused", "reason": str(error)}))
        return 2
    print(json.dumps(result, indent=2, allow_nan=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
