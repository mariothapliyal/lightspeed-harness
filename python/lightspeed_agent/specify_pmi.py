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

from ._common import file_digest, read_bounded as _read_bounded
from .hub import HubError, Refused

SPECIFY_PMI_VERSION = "0.5.1"
SPECIFY_PMI_SHA256 = "90e9b7900b90c2e0bab8df7ddd4c554c3e2032f3c4ec2a2177b2a1f5bd7e2c3b"
DEFAULT_TIMEOUT_S = 120.0
MAX_STEP_BYTES = 64 * 1024 * 1024
MAX_REPORT_BYTES = 32 * 1024 * 1024
MATCH_TOL_MM = 0.01
PARALLEL_TOL = 1e-6

_RA_PATTERN = re.compile(r"^Ra\s*([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)(?:\s*(.+?))?$")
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
    return _read_bounded(path, limit, what, error_cls=SpecifyPmiError)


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
        {"id": row["id"], "suggestion": row.get("suggestion"), "suggestion_is": "tool_suggestion",
         **({"faces": row["faces"]} if row.get("faces") else {})}
        for row in rows if isinstance(row, dict) and row.get("state") == "gap" and row.get("open")
    ]
    features = raw.get("features") or []
    sinks = [feature for feature in features if feature.get("family") == "countersinks"]
    faces = face_table(raw)
    seen_q = {q["id"] for q in questions}
    for extra in extra_questions:
        if extra["id"] not in seen_q:
            questions.append(extra)
            seen_q.add(extra["id"])
    return {
        "evidence": "advisory",
        "engine": engine(sha256),
        "source_sha256": source,
        "holes": [hole(feature, faces, sinks) for feature in features
                  if feature.get("family") == "holes"],
        "hole_patterns": {feature.get("id"): list(feature.get("members") or [])
                          for feature in features if feature.get("family") == "hole_patterns"},
        "existing_pmi": raw.get("existing") or [],
        "requirements": drafts,
        "questions": questions,
    }


def face_table(raw: dict) -> dict[int, dict]:
    return {face["id"]: face for face in raw.get("faces") or [] if isinstance(face, dict) and "id" in face}


def positive(value: Any, what: str) -> float:
    number = finite(value, what)
    if number <= 0:
        raise SpecifyPmiError(f"{what} must be above zero")
    return number


def hole(feature: dict, faces: dict[int, dict] | None = None, sinks: list[dict] | None = None) -> dict:
    """A hole as the hub records it. `faces` is the analysis's face table, which says which end of the
    hole each recess and countersink face is at; without it every one is taken to be at the rim.
    `sinks` are the analysis's countersink features: Specify PMI gives a hole one countersink, so a
    different one at the other end of a through hole comes only as a countersink feature there."""
    record = feature.get("record") or {}
    axis = vector(record.get("axis"), "hole axis")
    if math.dist(axis, (0, 0, 0)) == 0:
        raise SpecifyPmiError("hole axis is zero")
    own_recesses = recesses(record, faces)
    own_sinks = set(own_sink_faces(record))
    return {
        "id": feature.get("id"),
        "diameter_mm": positive(record.get("diameter"), "hole diameter"),
        "depth_mm": positive(record.get("depth"), "hole depth"),
        "through": record.get("bottom") == "through",
        "axis_point_mm": vector(record.get("location"), "hole location"),
        "axis_direction": axis,
        "recesses": own_recesses,
        "countersinks": countersinks(record, faces) + [
            sink for other in sinks or []
            if record.get("bottom") == "through"
            and not (set(other.get("faces") or []) & own_sinks)
            and at_an_end(record, other, faces, own_recesses=own_recesses)
            for sink in countersinks(
                {**record, "csink": {**(other.get("record") or {}), "faces": other.get("faces") or []}}, faces)],
    }


def own_sink_faces(record: dict) -> list:
    csink = record.get("csink")
    return (csink.get("faces") or []) if isinstance(csink, dict) else []


def at_an_end(record: dict, sink: dict, faces: dict[int, dict] | None = None,
              tol: float = 1e-3, slack: float = 0.05,
              own_recesses: list[dict] | None = None) -> bool:
    """Whether the countersink feature `sink` opens one end of the hole: on its axis, pointing into
    the hole from that end (Specify PMI points a countersink's axis from its wide end to its narrow
    end, so one opening the next hole along across a gap points away from this one), no further beyond that end than its own depth, and sunk round a drill of the widest recess at
    that end (a land), or of the bore where that end has none, give or take `slack` mm for the sizes
    Specify PMI rounds. The hole's stated depth is its bore alone, so its far end is past its recesses
    too."""
    stated = sink.get("record") or {}
    try:
        own = recesses(record, faces) if own_recesses is None else own_recesses
        drill = finite(stated.get("drill_diameter"), "countersink drill diameter")
        bore = finite(record.get("diameter"), "hole diameter")
        axis = unit(vector(record.get("axis"), "hole axis"))
        other = unit(vector(stated.get("axis"), "countersink axis"))
        rim = vector(record.get("location"), "hole location")
        at = vector(stated.get("location"), "countersink location")
        depth = finite(record.get("depth"), "hole depth") + sum(r["depth_mm"] for r in own)
        reach = finite(stated.get("depth"), "countersink depth") + slack
    except SpecifyPmiError:
        return False
    if not axis or not other:
        return False
    facing = sum(a * b for a, b in zip(axis, other))
    if abs(facing) < 1 - 1e-9:
        return False
    offset = [a - r for a, r in zip(at, rim)]
    along = sum(o * a for o, a in zip(offset, axis))
    if math.dist(offset, [along * a for a in axis]) > tol:
        return False

    def sunk_round(end: str) -> bool:
        return abs(drill - max((r["diameter_mm"] for r in own if r["end"] == end), default=bore)) <= slack

    return ((facing > 0 and abs(along) <= reach and sunk_round("near"))
            or (facing < 0 and abs(along - depth) <= reach and sunk_round("far")))


def ends(record: dict, part: dict, faces: dict[int, dict] | None) -> list[str]:
    """Which ends of the hole `part` (a recess or countersink) has faces at. Specify PMI states one at both
    ends of a through hole once, listing a face at each end; a face whose middle lies beyond the middle of
    the bore, down the axis from the rim, is at the far end. Two faces at one end (a cylinder exported in
    halves) are one part."""
    ids = part.get("faces") or []
    if faces is None or not ids:
        return ["near"]
    direction = unit(vector(record.get("axis"), "hole axis")) or [0.0, 0.0, 0.0]
    rim = vector(record.get("location"), "hole location")

    def down(id_: Any) -> float:
        face = faces.get(id_)
        if face is None:
            raise SpecifyPmiError(f"face {id_} is not in the analysis")
        middle = vector(face.get("centroid"), f"face {id_} centroid")
        return sum((m - r) * d for m, r, d in zip(middle, rim, direction))

    bore = [down(id_) for id_ in record.get("bore_faces") or []]
    middle = sum(bore) / len(bore) if bore else finite(record.get("depth"), "hole depth") / 2
    found = {"far" if down(id_) > middle else "near" for id_ in ids}
    return [end for end in ("near", "far") if end in found]


def recesses(record: dict, faces: dict[int, dict] | None = None) -> list[dict]:
    """Every cylindrical recess of a hole: its spotface, counterbore and each wider step above them at
    the rim, and each step Specify PMI names at the far end."""
    found = [(kind, recess) for kind in ("cbore", "spotface") if isinstance(recess := record.get(kind), dict)]
    found += [(f"step{n}", step) for n, step in enumerate(record.get("outer_steps") or [], 1) if isinstance(step, dict)]
    far = [(f"far_step{n}", step) for n, step in enumerate(record.get("far_steps") or [], 1) if isinstance(step, dict)]
    out = []
    for kind, recess in found + far:
        size = {"kind": kind, "diameter_mm": positive(recess.get("diameter"), f"{kind} diameter"),
                "depth_mm": positive(recess.get("depth"), f"{kind} depth")}
        at = ["far"] if kind.startswith("far_") else ends(record, recess, faces)
        out += [{**size, "end": end} for end in at]
    return out


def countersinks(record: dict, faces: dict[int, dict] | None = None) -> list[dict]:
    """A hole's countersink, once for each end it is at."""
    csink = record.get("csink")
    if not isinstance(csink, dict):
        return []
    size = {"major_diameter_mm": positive(csink.get("major_diameter"), "countersink diameter"),
            "included_angle_deg": finite(csink.get("included_angle"), "countersink angle"),
            "depth_mm": positive(csink.get("depth"), "countersink depth")}
    return [{**size, "end": end} for end in ends(record, csink, faces)]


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
                drafts.append({"requirement": req, "source": "file", "confirmed": False,
                               "stated": {"key": key, "value": value}})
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
    """A hole's cylinders in order down its axis from the rim: the recesses at the rim widest first, the
    bore, then any recesses at the far end, narrowest first. A countersink is a cone, not one of them."""
    direction = unit(pmi["axis_direction"]) or [0.0, 0.0, 0.0]
    down, out = 0.0, []

    def piece(id_: str, diameter: float, length: float, **rest: Any) -> None:
        nonlocal down
        out.append({"id": id_, "diameter_mm": diameter, "through": True, "axis_direction": pmi["axis_direction"],
                    **rest, "axis_point_mm": [p + d * down for p, d in zip(pmi["axis_point_mm"], direction)],
                    "length_mm": length})
        down += length

    near = [r for r in pmi.get("recesses", []) if r.get("end", "near") == "near"]
    far = [r for r in pmi.get("recesses", []) if r.get("end") == "far"]
    for recess in sorted(near, key=lambda r: -r["diameter_mm"]):
        piece(f"{pmi['id']}:{recess['kind']}", recess["diameter_mm"], recess["depth_mm"])
    piece(pmi["id"], pmi["diameter_mm"], pmi["depth_mm"], through=pmi["through"])
    for recess in sorted(far, key=lambda r: r["diameter_mm"]):
        piece(f"{pmi['id']}:{recess['kind']}:far", recess["diameter_mm"], recess["depth_mm"])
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


RAISED_QUESTIONS = ("part.", "hole.function:", "diameter.fit:")
# A STEP string (quotes doubled inside), a comment, the start of a statement, or its end.
STEP_TOKEN = re.compile(rb"'(?:[^']|'')*'|/\*.*?(?:\*/|\Z)|#\d+\s*=|;", re.S)


def statements(data: bytes) -> list[tuple[int, int]]:
    """Where each `#n=...;` statement is: never inside a comment, and not ended by a `;` in a string."""
    out, start = [], None
    for token in STEP_TOKEN.finditer(data):
        first = token.group()[:1]
        if first == b"#" and start is None:
            start = token.start()
        elif first == b";" and start is not None:
            out.append((start, token.end()))
            start = None
    return out


def uncommented(data: bytes) -> bytes:
    """`data` with every comment blanked to spaces, so what a comment says never matches but offsets hold."""
    out = bytearray(data)
    for token in STEP_TOKEN.finditer(data):
        if token.group().startswith(b"/*"):
            out[token.start():token.end()] = b" " * (token.end() - token.start())
    return bytes(out)


def unquoted(plain: bytes) -> bytes:
    """`plain` with every string blanked to spaces, so a `#n` inside one is no reference."""
    out = bytearray(plain)
    for token in STEP_TOKEN.finditer(plain):
        if token.group().startswith(b"'"):
            out[token.start():token.end()] = b" " * (token.end() - token.start())
    return bytes(out)


def referenced(plain: bytes) -> set[bytes]:
    """The entity numbers some statement refers to, as `#n` outside strings and not starting a statement."""
    return set(re.findall(rb"#(\d+)(?!\d)(?!\s*=)", unquoted(plain)))


class StepIndex:
    """Single-pass parsed index of a STEP file's statements, uncommented/unquoted views,
    and lazy entity-reference sets so quoting R requirements/callouts scans the file once."""

    def __init__(self, data: bytes) -> None:
        self.data = data
        plain = bytearray(data)
        bare = bytearray(data)
        spans: list[tuple[int, int, bytes]] = []
        start: int | None = None
        entity_id: bytes = b""
        for token in STEP_TOKEN.finditer(data):
            tok = token.group()
            first = tok[:1]
            if first == b"/":
                spaces = b" " * (token.end() - token.start())
                plain[token.start():token.end()] = spaces
                bare[token.start():token.end()] = spaces
            elif first == b"'":
                bare[token.start():token.end()] = b" " * (token.end() - token.start())
            elif first == b"#" and start is None:
                start = token.start()
                matched = re.match(rb"#(\d+)", tok)
                entity_id = matched.group(1) if matched else b""
            elif first == b";" and start is not None:
                spans.append((start, token.end(), entity_id))
                start = None
        self.plain = bytes(plain)
        self.bare = bytes(bare)
        self.spans = spans
        self._referenced: set[bytes] | None = None
        self._material_items: set[bytes] | None = None

    def referenced(self) -> set[bytes]:
        if self._referenced is None:
            self._referenced = set(re.findall(rb"#(\d+)(?!\d)(?!\s*=)", self.bare))
        return self._referenced

    def material_items(self) -> set[bytes]:
        if self._material_items is None:
            self._material_items = _material_items_from(self.plain, self.bare, self.spans)
        return self._material_items


def _material_items_from(plain: bytes, bare: bytes, spans: list[tuple[int, int, bytes]]) -> set[bytes]:
    entities = {}
    for start, end, _ in spans:
        found = re.match(rb"#(\d+)\s*=\s*([A-Z_0-9]+)\s*\(", bare[start:end])
        if found:
            refs = re.findall(rb"#(\d+)(?!\d)", bare[start + found.end():end])
            entities[found.group(1)] = (found.group(2), refs, plain[start + found.end():end])
    items = set()

    def of_part(ref: bytes) -> bool:
        of = entities.get(ref)
        if of and of[0] == b"PRODUCT_DEFINITION_SHAPE" and of[1]:
            of = entities.get(of[1][-1])
        return bool(of) and of[0] == b"PRODUCT_DEFINITION"

    for kind, refs, _ in entities.values():
        if kind not in (b"PROPERTY_DEFINITION_REPRESENTATION", b"MATERIAL_PROPERTY_REPRESENTATION") or len(refs) < 2:
            continue
        prop, rep = (entities.get(ref) for ref in refs[:2])
        if not prop or not rep or not prop[1] or not rep[0].endswith(b"REPRESENTATION"):
            continue
        name = re.match(rb"\s*'((?:[^']|'')*)'", prop[2])
        material = prop[0] == b"MATERIAL_PROPERTY" or (
            prop[0] == b"PROPERTY_DEFINITION" and name and name.group(1) == b"material property")
        if material and of_part(prop[1][-1]):
            items.update(rep[1][:-1])
    return items


def material_items(plain: bytes) -> set[bytes]:
    """The entities a part's material property states: the items of a representation that a
    PROPERTY_DEFINITION_REPRESENTATION (or MATERIAL_PROPERTY_REPRESENTATION) gives a 'material
    property' PROPERTY_DEFINITION (or a MATERIAL_PROPERTY) of a PRODUCT_DEFINITION or its shape."""
    idx = StepIndex(plain)
    return idx.material_items()


def one_statement(data: bytes, pattern: re.Pattern, wanted: Any = None,
                  among: Any = None, *, index: StepIndex | None = None) -> tuple[int, int, str] | None:
    """The one statement `pattern` matches (whose first group is `wanted`, when given), or None.
    With `among`, a function of the uncommented file giving entity numbers, only those count."""
    idx = index if index is not None else StepIndex(data)
    if among is None:
        allowed = None
    elif among is referenced:
        allowed = idx.referenced()
    elif among is material_items:
        allowed = idx.material_items()
    else:
        allowed = among(idx.plain)
    hits: list[tuple[int, int]] = []
    for start, end, entity_id in idx.spans:
        if allowed is not None and entity_id not in allowed:
            continue
        found = pattern.search(idx.plain, start, end)
        if not found:
            continue
        if wanted is not None:
            try:
                if float(found.group(1)) != wanted:
                    continue
            except ValueError:
                continue
        hits.append((start, end))
        if len(hits) > 1:
            return None
    if len(hits) != 1:
        return None
    start, end = hits[0]
    try:
        return start, end, idx.data[start:end].decode("utf-8")
    except UnicodeDecodeError:
        return None


def step_text(value: str) -> bytes:
    return value.replace("'", "''").encode("utf-8")


_STEP_FLOAT_BYTES = rb"[-+]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][-+]?\d+)?"


def quote(data: bytes, key: str, value: str, *, index: StepIndex | None = None) -> tuple[int, int, str] | None:
    """The one STEP statement that states `value` for `key`, as (start, end, excerpt), or None."""
    if key == "surface_finish" and (parsed := _RA_PATTERN.fullmatch(value.strip())):
        wanted = finite(float(parsed.group(1)), "roughness")
        pattern = re.compile(rb"LENGTH_MEASURE\(\s*(" + _STEP_FLOAT_BYTES + rb")\s*\).*"
                             rb"REPRESENTATION_ITEM\(\s*'characteristic value'\s*\)", re.S)
        return one_statement(data, pattern, wanted, among=referenced, index=index)
    encoded = step_string(value)
    raw_utf8 = step_text(value)
    if encoded != raw_utf8:
        lit = b"(?:" + re.escape(encoded) + b"|" + re.escape(raw_utf8) + b")"
    else:
        lit = re.escape(encoded)
    pattern = re.compile(rb"DESCRIPTIVE_REPRESENTATION_ITEM\s*\(\s*'(?:[^']|'')*'\s*,\s*'"
                         + lit + rb"'\s*\)")
    # A material is quoted only from the part's material property; anything else from a statement
    # some other one uses, since an entity nothing uses states nothing.
    return one_statement(data, pattern, among=material_items if key == "material" else referenced, index=index)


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


def quote_callout(data: bytes, text: str, *, index: StepIndex | None = None) -> tuple[int, int, str] | None:
    """The one DRAUGHTING_CALLOUT whose name is `text`, as (start, end, excerpt), or None."""
    return one_statement(data, re.compile(rb"DRAUGHTING_CALLOUT\('" + re.escape(step_string(text)) + rb"'"), index=index)


def callout_name(entry: dict) -> str | None:
    """The name of the callout that states an existing PMI entry: a datum's is `Datum A`."""
    if entry.get("kind") == "datum":
        return f"Datum {entry['type']}" if entry.get("type") else None
    return entry.get("text") if "value" in entry else None


def describe_pmi(entry: dict) -> str:
    text = entry.get("text") or entry.get("type") or entry.get("kind") or "PMI"
    faces = entry.get("faces")
    return f"{text} on faces {faces}" if faces else str(text)


def describe_hole(hole_: dict) -> str:
    x, y, z = (round(v, 3) + 0.0 for v in hole_["axis_point_mm"])
    through = " through" if hole_["through"] else ""
    said = f"the Ø{hole_['diameter_mm']:g} hole {hole_['depth_mm']:g} deep{through} at ({x:g}, {y:g}, {z:g})"
    for recess in hole_.get("recesses", []):
        far = " at the far end" if recess.get("end") == "far" else ""
        said += f", recessed Ø{recess['diameter_mm']:g} x {recess['depth_mm']:g}{far}"
    for sink in hole_.get("countersinks", []):
        far = " at the far end" if sink.get("end") == "far" else ""
        said += (f", countersunk Ø{sink['major_diameter_mm']:g} x {sink['included_angle_deg']:g}°"
                 f" {sink['depth_mm']:g} deep{far}")
    return said


def hole_faces(hole_id: str) -> set[int]:
    """The faces a Specify PMI feature id names: `holes:5.9` is faces 5 and 9."""
    return {int(i) for i in hole_id.split(":", 1)[-1].split(".") if i.isdigit()}


def describe_feature(feature: str, result: dict, faces: list | None = None) -> str | None:
    """A hole or hole pattern by size and place, so a question about it changes when it does. A
    pattern question's `faces` say which holes share its answer: those of equal patterns merged
    into it, less any member asked about on its own as a datum. They are bore faces only, so a
    blind hole whose id also names its floor is one of them."""
    holes = {h["id"]: h for h in result["holes"]}
    if feature in holes:
        return describe_hole(holes[feature])
    if feature not in result.get("hole_patterns", {}):
        return None
    if faces:
        asked = set(faces)
        members = [h for h in result["holes"] if hole_faces(h["id"]) & asked]
    else:
        members = [holes[m] for m in result["hole_patterns"][feature] if m in holes]
    return f"the pattern of {', '.join(describe_hole(m) for m in members)}" if members else None


def part_wide(record: dict) -> bool:
    """A requirement for the whole part: no feature stated with it, and none named when confirmed."""
    return record.get("feature") is None and record["content"].get("feature") is None


def slot(requirement: dict) -> str | None:
    """What a part has one of: its material, its finish, its general tolerance."""
    if requirement["kind"] in ("material", "surface_finish"):
        return requirement["kind"]
    if requirement["kind"] == "note" and requirement["text"].startswith("general tolerance:"):
        return "general tolerance"
    if (requirement["kind"] == "note" and requirement["text"].startswith("surface finish:")
            and _RA_PATTERN.fullmatch(requirement["text"].removeprefix("surface finish:").strip())):
        return "surface_finish"
    return None


def question_about(question: dict, result: dict) -> str | None:
    """What a question is about, named so that a revision stating something else is asked again."""
    if question["id"] == "part.surface_finish_unit":
        stated = [d["stated"]["value"] for d in result["requirements"] if d["stated"]["key"] == "surface_finish"]
        return f"the surface finish {', '.join(map(repr, stated))}" if stated else None
    return describe_feature(question["id"].split(":", 1)[-1], result, question.get("faces"))


def record(hub: Any, binary: Path, revision: str, step: Path, *, sha256: str = SPECIFY_PMI_SHA256,
           timeout_s: float = DEFAULT_TIMEOUT_S) -> dict:
    """Records the PMI the revision's STEP file states as unconfirmed requirements quoting it, and what it
    leaves out, and any hole the reader disagrees on, as open questions. Running it again adds nothing."""
    context = hub.pmi_context(revision)
    if context is None:
        raise SpecifyPmiError(f"revision {revision} is not in this tenant")
    content = context["revision"]
    part, digest = content["part"], content.get("artifacts", {}).get("geometry")
    data = read_bounded(step, MAX_STEP_BYTES, "the STEP file")
    if hashlib.sha256(data).hexdigest() != digest:
        raise SpecifyPmiError(f"the given STEP file is not the geometry of revision {revision}")
    result = analyse(binary, step, sha256=sha256, timeout_s=timeout_s, scratch=hub.scratch())
    check = cross_check(result["holes"], reader_features(hub, part, step))
    step_index = StepIndex(data)
    requirements = context.get("requirements", {})
    questions = context.get("questions", {})
    known = {
        (
            r["content"]["part"],
            json.dumps(r["content"]["requirement"], sort_keys=True),
            json.dumps(r["content"]["source"], sort_keys=True),
        )
        for r in requirements.values()
    }
    held = {(slot(r["content"]["requirement"]), json.dumps(r["content"]["requirement"], sort_keys=True))
            for r in requirements.values()
            if r["content"]["part"] == part and part_wide(r)
            and slot(r["content"]["requirement"])}
    asked = {(q["content"]["part"], q["content"]["text"]) for q in questions.values()}
    done: dict[str, list] = {"requirements": [], "questions": [], "already_recorded": []}

    def ask(text: str, said: str) -> None:
        if (part, text) in asked:
            done["already_recorded"].append(text)
            return
        raised = hub._command(["raise-question", "--said", said, "--", part, text]).require()
        asked.add((part, text))
        done["questions"].append(raised.metadata["question"])

    def keep(requirement: dict, quoted: tuple[int, int, str]) -> None:
        start, end, excerpt = quoted
        source = {"from": "artifact", "artifact": digest, "start": start, "end": end, "excerpt": excerpt}
        req_key = (part, json.dumps(requirement, sort_keys=True), json.dumps(source, sort_keys=True))
        if req_key in known:
            done["already_recorded"].append(excerpt)
            return
        added = hub._command(["add-file-requirement", f"--start={start}", f"--end={end}", f"--excerpt={excerpt}",
                              f"--requirement={json.dumps(requirement)}", "--", part, digest]).require()
        known.add(req_key)
        done["requirements"].append(added.metadata["requirement"])

    unquoted = f"Specify PMI {SPECIFY_PMI_VERSION} read it, but no single line of the file states it to quote"
    for draft in result["requirements"]:
        key, value = draft["stated"]["key"], draft["stated"]["value"]
        requirement = draft["requirement"]
        kind = slot(requirement)
        other = sorted(r for k, r in held if k == kind and r != json.dumps(requirement, sort_keys=True))
        if other:
            ask(f"Revision {revision}'s file states {key.replace('_', ' ')} {value!r}, but the part already "
                f"requires {', '.join(other)}; which holds?",
                "a part has one; the hub keeps both until a person settles it")
            continue
        quoted = quote(data, key, value, index=step_index)
        if quoted is None:
            ask(f"The file states {key.replace('_', ' ')} {value!r}; confirm it.", unquoted)
            continue
        keep(requirement, quoted)
    for entry in result["existing_pmi"]:
        described = describe_pmi(entry)
        name = callout_name(entry)
        quoted = quote_callout(data, name, index=step_index) if name else None
        if quoted is None:
            ask(f"The file states {described}; confirm it.", unquoted)
            continue
        keep({"kind": "note", "text": described}, quoted)
    for question in result["questions"]:
        if not question["id"].startswith(RAISED_QUESTIONS):
            continue
        said = f"Specify PMI {SPECIFY_PMI_VERSION} found no answer to {question['id']} in the file"
        if question["suggestion"]:
            said += f"; it suggests {question['suggestion']!r}, a tool suggestion and not a requirement"
        about = question_about(question, result)
        about = f" for {about}" if about else ""
        ask(f"The file does not state {question['id']}{about}.", said)
    for hole_id in check["only_specify_pmi"] + check["only_reader"]:
        ask(f"Specify PMI and the hub's STEP reader disagree on hole {hole_id}.",
            "the reader cross-check paired no hole with it")
    return {"evidence": "advisory", "engine": result["engine"], "part": part, "revision": revision,
            "reader_check": check, **done}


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
    keep = sub.add_parser(
        "record",
        help="record a revision's file PMI as requirements and its gaps as questions",
        allow_abbrev=False,
    )
    keep.add_argument("revision")
    keep.add_argument("step", type=Path)
    keep.add_argument("--binary", type=Path, default=os.environ.get("LSH_SPECIFY_PMI"), required=False)
    keep.add_argument("--root", type=Path, required=True)
    keep.add_argument("--tenant", default=os.environ.get("LSH_TENANT"), required=False)
    keep.add_argument("--actor", default=os.environ.get("LSH_ACTOR"), required=False)
    keep.add_argument("--lsh", help="the lsh program (default LSH_BIN or lsh on the PATH)")
    keep.add_argument("--timeout", type=float, default=DEFAULT_TIMEOUT_S)
    args = parser.parse_args(argv)
    if args.binary is None:
        parser.error("set --binary or LSH_SPECIFY_PMI to the pinned specify-pmi")
    try:
        if args.action == "record":
            from .hub import Hub

            if not args.tenant or not args.actor:
                parser.error("record needs --tenant and --actor")
            hub = Hub(args.root, args.tenant, args.actor, lsh=args.lsh)
            print(json.dumps(record(hub, args.binary, args.revision, args.step, timeout_s=args.timeout), indent=2))
            return 0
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
