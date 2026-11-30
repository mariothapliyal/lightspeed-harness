"""Local, opt-in Phase 3 worker. It generates candidates, not revisions."""

from __future__ import annotations

import argparse
import hashlib
import importlib.metadata
import json
import math
import os
import re
import shutil
import stat
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from decimal import Decimal
from pathlib import Path
from typing import Sequence

SOLIDCRAFT_VERSION = "0.51.2"
# solidcraft-cli inside the official Linux x86_64 release tarball.
SOLIDCRAFT_SHA256 = "a2d30d0dcf23e10d7f0bf9f0cf56915ffc30317cfbbaf36ce46211747cf6603a"
CHECKER = {"cadquery": "2.7.0", "cadquery-ocp": "7.8.1.1.post1"}
MAX_FILE_BYTES = 4 * 1024 * 1024
MAX_SIZE_MM = 1000
MIN_GAP_MM = 0.01
LINEAR_TOL_MM = 0.00001
VOLUME_TOL_MM3 = 0.001


class EditRefused(Exception):
    """The worker could not establish that the requested edit is safe to propose."""


def unique_fields(pairs: list[tuple[str, object]]) -> dict:
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise EditRefused("the request repeats a field")
    return fields


@dataclass(frozen=True)
class Edit:
    kind: str
    parameter: str
    x_mm: float
    y_mm: float
    from_mm: float
    to_mm: float
    width_mm: float | None = None
    length_mm: float | None = None

    @classmethod
    def read(cls, value: object) -> Edit:
        common = {"kind", "parameter", "x_mm", "y_mm", "from_mm", "to_mm"}
        fields = {
            "through_hole_diameter": common,
            "rectangular_pocket_depth": common | {"width_mm", "length_mm"},
        }
        if not isinstance(value, dict) or not isinstance(value.get("kind"), str):
            raise EditRefused("select one edit kind and give its exact dimensions in mm")
        kind = value["kind"]
        if kind not in fields or value.keys() != fields[kind]:
            raise EditRefused("the edit is missing fields, has extra fields, or is unsupported")
        parameter = value["parameter"]
        if not isinstance(parameter, str) or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}", parameter):
            raise EditRefused("name one SolidCraft parameter explicitly")
        numbers = {}
        for key in fields[kind] - {"kind", "parameter"}:
            number = value[key]
            if type(number) not in (int, float) or not -MAX_SIZE_MM <= number <= MAX_SIZE_MM:
                raise EditRefused(f"{key} must be a finite number within ±{MAX_SIZE_MM} mm")
            if key not in {"x_mm", "y_mm"} and number < MIN_GAP_MM:
                raise EditRefused(f"{key} must be at least {MIN_GAP_MM} mm")
            numbers[key] = float(number)
        change = Decimal(str(numbers["to_mm"])) - Decimal(str(numbers["from_mm"]))
        if change < Decimal(str(MIN_GAP_MM)):
            raise EditRefused(f"this prototype only enlarges a cut by at least {MIN_GAP_MM} mm")
        return cls(kind, parameter, **numbers)


def file_digest(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(128 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def read_input(path: Path) -> bytes:
    if not stat.S_ISREG(path.stat().st_mode):
        raise EditRefused(f"{path.name} must be a regular file")
    with path.open("rb") as file:
        data = file.read(MAX_FILE_BYTES + 1)
    if not data or len(data) > MAX_FILE_BYTES:
        raise EditRefused(f"{path.name} is empty or exceeds the prototype file limit")
    return data


def checker():
    for name, version in CHECKER.items():
        try:
            actual = importlib.metadata.version(name)
        except importlib.metadata.PackageNotFoundError:
            actual = None
        if actual != version:
            raise EditRefused(f"install the pinned checker: {name}=={version}")
    import cadquery

    return cadquery


def close(actual: float, expected: float, tolerance: float) -> bool:
    return math.isfinite(actual) and math.isfinite(expected) and abs(actual - expected) <= tolerance


def read_solid(cq, step: Path):
    read_input(step)
    shapes = cq.importers.importStep(str(step)).vals()
    while len(shapes) == 1 and shapes[0].ShapeType() == "Compound":
        shapes = list(shapes[0])
    if len(shapes) != 1 or shapes[0].ShapeType() != "Solid" or not shapes[0].isValid():
        raise EditRefused(f"{step.name} is not one valid OCCT solid")
    solid = shapes[0]
    faces = solid.Faces()
    if len(faces) > 128 or any(face.geomType() not in {"PLANE", "CYLINDER"} for face in faces):
        raise EditRefused("the prototype only checks simple solids with planes and cylinders")
    return solid


def bounds(solid) -> tuple[float, ...]:
    b = solid.BoundingBox()
    return b.xmin, b.ymin, b.zmin, b.xmax, b.ymax, b.zmax


def reference(cq, before, edit: Edit):
    xmin, ymin, zmin, xmax, ymax, zmax = bounds(before)
    if not all(MIN_GAP_MM <= size <= MAX_SIZE_MM for size in (xmax - xmin, ymax - ymin, zmax - zmin)):
        raise EditRefused("part dimensions are outside the prototype's range")

    x, y = edit.x_mm, edit.y_mm
    gap = MIN_GAP_MM
    if edit.kind == "through_hole_diameter":
        old_radius, radius = edit.from_mm / 2, edit.to_mm / 2
        old_void = cq.Solid.makeCylinder(old_radius, zmax - zmin, cq.Vector(x, y, zmin))
        envelope = cq.Solid.makeCylinder(radius + gap, zmax - zmin, cq.Vector(x, y, zmin))
        cutter = cq.Solid.makeCylinder(radius, zmax - zmin, cq.Vector(x, y, zmin))
        half_x = half_y = radius + gap
    else:
        width, length = edit.width_mm, edit.length_mm
        half_x, half_y = width / 2 + gap, length / 2 + gap
        if zmax - edit.to_mm - gap <= zmin:
            raise EditRefused("the requested pocket would not leave a floor")
        old_void = cq.Solid.makeBox(width, length, edit.from_mm,
                                    cq.Vector(x - width / 2, y - length / 2, zmax - edit.from_mm))
        cutter = cq.Solid.makeBox(width, length, edit.to_mm,
                                  cq.Vector(x - width / 2, y - length / 2, zmax - edit.to_mm))
        envelope = cq.Solid.makeBox(2 * half_x, 2 * half_y, edit.to_mm + gap,
                                    cq.Vector(x - half_x, y - half_y, zmax - edit.to_mm - gap))
    if not (xmin < x - half_x and x + half_x < xmax and ymin < y - half_y and y + half_y < ymax):
        raise EditRefused("the target is not inside the stock outline")
    if not close(before.intersect(old_void).Volume(), 0, VOLUME_TOL_MM3):
        raise EditRefused("the starting cut does not match the declared position and dimensions")
    surrounding = envelope.cut(old_void)
    # Isolation is a topology check, not a volume measurement: even a tiny
    # connected opening can merge the cut with a neighboring feature.
    if surrounding.cut(before).Solids():
        raise EditRefused("the target is ambiguous or the edit meets another opening")
    expected = before.cut(cutter)
    if len(expected.Solids()) != 1 or not expected.isValid():
        raise EditRefused("the independent prediction is not one valid solid")
    removed = before.Volume() - expected.Volume()
    if not math.isfinite(removed) or removed <= VOLUME_TOL_MM3:
        raise EditRefused("the expected edit removes too little material to verify")
    return expected, removed


def same_solid(actual, expected, reason: str) -> tuple[float, float]:
    if not all(close(a, b, LINEAR_TOL_MM) for a, b in zip(bounds(actual), bounds(expected))):
        raise EditRefused(f"{reason}: different part bounds")
    if not close(actual.Volume(), expected.Volume(), VOLUME_TOL_MM3):
        raise EditRefused(f"{reason}: different solid volume")
    extra = actual.cut(expected).Volume()
    missing = expected.cut(actual).Volume()
    if not all(close(value, 0, VOLUME_TOL_MM3) for value in (extra, missing)):
        raise EditRefused(f"{reason}: solids have different geometry")
    return extra, missing


def run_engine(binary: Path, work: Path, *args: str) -> None:
    try:
        result = subprocess.run(
            [binary, "--max-file-size", "4MiB", "--plugins-dir", "plugins",
             "run", *args, "--quiet", "--param-check", "strict", "--validation", "each_step"],
            cwd=work, env={"HOME": str(work), "XDG_CONFIG_HOME": str(work / "config"),
                           "XDG_DATA_HOME": str(work / "data"), "PATH": os.defpath},
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            timeout=30, check=False,
        )
    except subprocess.TimeoutExpired as error:
        raise EditRefused("SolidCraft timed out; no candidate was published") from error
    if result.returncode:
        raise EditRefused("SolidCraft could not open, edit, or export the design")


def publish(work: Path, output: Path) -> None:
    # Reserve a new directory; the receipt is moved last.
    output.mkdir(mode=0o700)
    try:
        for name in ("candidate.sc", "candidate.step", "check.json"):
            (work / name).replace(output / name)
    except OSError:
        shutil.rmtree(output)
        raise


def propose(binary: Path, design: Path, baseline: Path, request: Path, output: Path, tenant: str) -> dict:
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,63}", tenant):
        raise EditRefused("give a tenant label for the local receipt")
    if design.suffix != ".sc" or os.path.lexists(output):
        raise EditRefused("use a native .sc input and a new output directory")
    payload = json.loads(read_input(request), object_pairs_hook=unique_fields)
    edit = Edit.read(payload)
    source = read_input(design)
    baseline_bytes = read_input(baseline)
    binary = binary.resolve(strict=True)
    if not binary.is_file() or file_digest(binary) != SOLIDCRAFT_SHA256:
        raise EditRefused(f"use the official Linux x86_64 SolidCraft {SOLIDCRAFT_VERSION} binary")
    cq = checker()
    with tempfile.TemporaryDirectory(prefix=".lsh-cad-", dir=output.parent) as directory:
        work = Path(directory).resolve()
        (work / "source.sc").write_bytes(source)
        (work / "baseline.step").write_bytes(baseline_bytes)
        run_engine(binary, work, "--in", "source.sc", "--out", "before.step")
        try:
            before = read_solid(cq, work / "baseline.step")
            base_extra, base_missing = same_solid(read_solid(cq, work / "before.step"), before,
                                                 "the native design does not match the baseline STEP")
            expected, removed = reference(cq, before, edit)
        except (ValueError, RuntimeError) as error:
            raise EditRefused("the independent checker could not establish the starting geometry") from error
        run_engine(binary, work, "--in", "source.sc", "--save", "candidate.sc",
                   "--param", f"{edit.parameter}={edit.to_mm:.12g} mm")
        read_input(work / "candidate.sc")
        run_engine(binary, work, "--in", "candidate.sc", "--out", "candidate.step")
        try:
            actual = read_solid(cq, work / "candidate.step")
            extra, missing = same_solid(actual, expected, "the candidate does not match the requested edit")
        except (ValueError, RuntimeError) as error:
            raise EditRefused("the independent checker could not verify the candidate") from error
        report = {
            "status": "checked_candidate",
            "tenant": tenant,
            "engine": {"name": "SolidCraft", "version": SOLIDCRAFT_VERSION, "sha256": SOLIDCRAFT_SHA256},
            "checker": CHECKER,
            "baseline_sha256": {"source.sc": hashlib.sha256(source).hexdigest(),
                                "baseline.step": hashlib.sha256(baseline_bytes).hexdigest()},
            "edit": payload,
            "check": {"method": "CadQuery/OCCT solid difference", "removed_mm3": removed,
                      "baseline_extra_mm3": base_extra, "baseline_missing_mm3": base_missing,
                      "extra_mm3": extra, "missing_mm3": missing, "bounds_mm": bounds(actual),
                      "linear_tolerance_mm": LINEAR_TOL_MM, "volume_tolerance_mm3": VOLUME_TOL_MM3},
            "candidate_sha256": {name: file_digest(work / name) for name in ("candidate.sc", "candidate.step")},
        }
        (work / "check.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n",
                                         encoding="utf-8")
        publish(work, output)
    return report


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--solidcraft", type=Path, required=True, help="official Linux x86_64 CLI binary")
    parser.add_argument("--tenant", required=True, help="label for the local receipt; not authentication")
    parser.add_argument("design", type=Path)
    parser.add_argument("baseline", type=Path, help="approved matching STEP geometry")
    parser.add_argument("request", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args(argv)
    try:
        report = propose(args.solidcraft, args.design, args.baseline, args.request, args.output, args.tenant)
    except (EditRefused, ValueError, OSError) as error:
        print(json.dumps({"status": "refused", "reason": str(error)}))
        return 1
    print(json.dumps(report, allow_nan=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
