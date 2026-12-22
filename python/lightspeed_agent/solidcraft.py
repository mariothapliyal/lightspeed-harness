"""Phase 3 edit worker on SolidCraft, the default CAD engine.

It proposes one edit as a candidate checked by build123d/OCCT. Given a parent
revision, it records the candidate through the hub as a child revision, which
the hub then measures with its own STEP reader against the prediction."""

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

from .hub import Hub, HubError, Refused

SOLIDCRAFT_VERSION = "0.68.0"
# solidcraft-cli inside the official Linux x86_64 release tarball.
SOLIDCRAFT_SHA256 = "4e6b63f4ec880ee9896059ed051deed485ab277163081c1d0fa879b4c3b647d7"
# build123d and the OCCT 8.0.2 binding it runs on.
CHECKER = {"build123d": "0.15.0", "nanocct": "8.0.2.2"}
MAX_FILE_BYTES = 4 * 1024 * 1024
MAX_SIZE_MM = 1000
MIN_GAP_MM = 0.01
MIN_SCREEN_THICKNESS_MM = 1
MAX_SCREEN_HOLE_DEPTH_TO_DIAMETER = 5
MAX_SCREEN_POCKET_DEPTH_TO_DIAMETER = 3
LINEAR_TOL_MM = 0.00001
VOLUME_TOL_MM3 = 0.001


class EditRefused(Exception):
    """The worker could not establish that the requested edit is safe to propose."""


class ReaderDisagrees(Exception):
    """The hub's STEP reader measured the recorded candidate differently from the prediction."""

    def __init__(self, report: dict):
        super().__init__(report["reason"])
        self.report = report


def find_binary(explicit: Path | None) -> Path:
    """The given binary, else LSH_SOLIDCRAFT_BIN, else solidcraft-cli on the PATH. Its hash is checked later."""
    if explicit is not None:
        return explicit
    named = os.environ.get("LSH_SOLIDCRAFT_BIN")
    if named:
        return Path(named)
    found = shutil.which("solidcraft-cli")
    if found is None:
        raise EditRefused(f"no SolidCraft binary: pass --solidcraft, set LSH_SOLIDCRAFT_BIN or put "
                          f"solidcraft-cli {SOLIDCRAFT_VERSION} on the PATH")
    return Path(found)


def unique_fields(pairs: list[tuple[str, object]]) -> dict:
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise EditRefused("the request repeats a field")
    return fields


@dataclass(frozen=True)
class MachiningLimits:
    min_wall_mm: float
    min_floor_mm: float
    max_hole_depth_to_diameter: float
    max_pocket_depth_to_diameter: float

    @classmethod
    def read(cls, value: object) -> MachiningLimits:
        if not isinstance(value, dict) or value.keys() != cls.__annotations__.keys():
            raise EditRefused("provide all four staff-selected machining limits in a separate file")
        for key, number in value.items():
            if type(number) not in (int, float):
                raise EditRefused(f"{key} must be a number")
            if key.endswith("_mm"):
                if not MIN_SCREEN_THICKNESS_MM <= number <= MAX_SIZE_MM:
                    raise EditRefused(f"{key} must be between {MIN_SCREEN_THICKNESS_MM} and {MAX_SIZE_MM} mm")
            else:
                maximum = (MAX_SCREEN_HOLE_DEPTH_TO_DIAMETER if key == "max_hole_depth_to_diameter"
                           else MAX_SCREEN_POCKET_DEPTH_TO_DIAMETER)
                if not 0 < number <= maximum:
                    raise EditRefused(f"{key} must be positive and at most {maximum}")
        return cls(**value)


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
    corner_radius_mm: float | None = None
    hole_intent: str | None = None

    @classmethod
    def read(cls, value: object) -> Edit:
        common = {"kind", "parameter", "x_mm", "y_mm", "from_mm", "to_mm"}
        fields = {
            "through_hole_diameter": common | {"hole_intent"},
            "rectangular_pocket_depth": common | {"width_mm", "length_mm", "corner_radius_mm"},
        }
        if not isinstance(value, dict) or not isinstance(value.get("kind"), str):
            raise EditRefused("select one edit kind and give its exact dimensions in mm")
        kind = value["kind"]
        if kind not in fields or value.keys() != fields[kind]:
            raise EditRefused("the edit is missing fields, has extra fields, or is unsupported")
        parameter = value["parameter"]
        if not isinstance(parameter, str) or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]{0,63}", parameter):
            raise EditRefused("name one SolidCraft parameter explicitly")
        hole_intent = value.get("hole_intent")
        if kind == "through_hole_diameter":
            if hole_intent not in ("clearance", "thread", "fit"):
                raise EditRefused("declare the hole intent as clearance, thread, or fit")
            if hole_intent != "clearance":
                raise EditRefused("threaded and fitted holes need separate requirement checks")
        numbers = {}
        for key in fields[kind] - {"kind", "parameter", "hole_intent"}:
            number = value[key]
            if type(number) not in (int, float) or not -MAX_SIZE_MM <= number <= MAX_SIZE_MM:
                raise EditRefused(f"{key} must be a finite number within ±{MAX_SIZE_MM} mm")
            if key not in {"x_mm", "y_mm"} and number < MIN_GAP_MM:
                raise EditRefused(f"{key} must be at least {MIN_GAP_MM} mm")
            numbers[key] = float(number)
        change = Decimal(str(numbers["to_mm"])) - Decimal(str(numbers["from_mm"]))
        if change < Decimal(str(MIN_GAP_MM)):
            raise EditRefused(f"this prototype only enlarges a cut by at least {MIN_GAP_MM} mm")
        if kind == "rectangular_pocket_depth":
            if 2 * numbers["corner_radius_mm"] >= min(numbers["width_mm"], numbers["length_mm"]):
                raise EditRefused("the pocket corner radius must be less than half its shorter side")
        return cls(kind, parameter, hole_intent=hole_intent, **numbers)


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
    import build123d

    return build123d


def close(actual: float, expected: float, tolerance: float) -> bool:
    return math.isfinite(actual) and math.isfinite(expected) and abs(actual - expected) <= tolerance


def solids(shape) -> list:
    """The solids in a shape or in the result of a cut or intersection.

    build123d gives such a result as one shape or as a list of shapes; when nothing is shared that shape
    or list is empty (older releases gave None, still accepted)."""
    if shape is None:
        return []
    if isinstance(shape, (list, tuple)):
        return [solid for item in shape for solid in solids(item)]
    return list(shape.solids())


def cut(cad, shape, tool) -> list:
    """The solids of `shape` left outside `tool`. Any solid counts, however small."""
    tools = solids(tool)
    if not tools:
        return solids(shape)
    # The kernel's own result, without build123d merging faces afterwards.
    with cad.SkipClean():
        return [left for solid in solids(shape) for left in solids(solid.cut(*tools))]


def common(cad, shape, tool) -> list:
    """The solids `shape` and `tool` share. Any solid counts, however small."""
    with cad.SkipClean():
        return [shared for solid in solids(shape) for other in solids(tool)
                for shared in solids(solid.intersect(other))]


def volume(shape) -> float:
    return math.fsum(solid.volume for solid in solids(shape))


def read_solid(cad, step: Path):
    read_input(step)
    try:
        shape = cad.import_step(str(step))
    except Exception as error:  # the reader's own failures are not one type; none may pass as a crash
        raise ValueError(f"{step.name} could not be read as STEP") from error
    # Text that is not STEP, or STEP that holds no shape, comes back as an empty shape.
    if shape.is_empty or shape.wrapped.IsNull():
        raise EditRefused(f"{step.name} is not one valid OCCT solid")
    # A solid wrapped alone in a compound, at any depth, is that solid.
    while isinstance(shape, cad.Compound):
        members = list(shape)
        if len(members) != 1:
            break
        shape = members[0]
    if not isinstance(shape, cad.Solid) or not shape.is_valid:
        raise EditRefused(f"{step.name} is not one valid OCCT solid")
    faces = shape.faces()
    if len(faces) > 128 or any(face.geom_type not in {cad.GeomType.PLANE, cad.GeomType.CYLINDER} for face in faces):
        raise EditRefused("the prototype only checks simple solids with planes and cylinders")
    return shape


def bounds(shape) -> tuple[float, ...]:
    boxes = [solid.bounding_box() for solid in solids(shape)]
    if not boxes:
        raise ValueError("a shape with no solid has no bounds")
    return (min(b.min.X for b in boxes), min(b.min.Y for b in boxes), min(b.min.Z for b in boxes),
            max(b.max.X for b in boxes), max(b.max.Y for b in boxes), max(b.max.Z for b in boxes))


def cylinder(cad, x, y, z, radius, height):
    """An upright cylinder standing on (x, y, z)."""
    return cad.Solid.make_cylinder(radius, height, cad.Plane((x, y, z)))


def rounded_prism(cad, x, y, z, width, length, radius, height):
    """A box centred on (x, y) and standing on z, with its four upright edges rounded."""
    box = cad.Solid.make_box(width, length, height, cad.Plane((x - width / 2, y - length / 2, z)))
    return box.fillet(radius, box.edges().filter_by(cad.Axis.Z))


@dataclass(frozen=True)
class MaterialCheck:
    cad: object
    cut: object
    walls: object
    floor: object | None
    depth_mm: float
    diameter_mm: float
    depth_to_diameter: float

    def require_material(self, solid) -> None:
        # A missing solid in the required envelope is not rounding noise
        # that can be waived by the overall volume tolerance.
        if cut(self.cad, self.walls, solid):
            raise EditRefused("the edit meets another opening or violates the minimum wall thickness")
        if self.floor is not None and cut(self.cad, self.floor, solid):
            raise EditRefused("the edit violates the minimum floor thickness")

    def require_candidate(self, solid) -> None:
        if common(self.cad, self.cut, solid):
            raise EditRefused("the candidate leaves material inside the declared cut")
        self.require_material(solid)


def reference(cad, before, edit: Edit, limits: MachiningLimits):
    xmin, ymin, zmin, xmax, ymax, zmax = bounds(before)
    if not all(MIN_GAP_MM <= size <= MAX_SIZE_MM for size in (xmax - xmin, ymax - ymin, zmax - zmin)):
        raise EditRefused("part dimensions are outside the prototype's range")

    x, y = edit.x_mm, edit.y_mm
    wall = limits.min_wall_mm
    floor = None
    if edit.kind == "through_hole_diameter":
        old_radius, radius = edit.from_mm / 2, edit.to_mm / 2
        depth = zmax - zmin
        diameter = edit.to_mm
        if depth - limits.max_hole_depth_to_diameter * diameter > LINEAR_TOL_MM:
            raise EditRefused("the hole exceeds the maximum depth-to-diameter ratio")
        old_void = cylinder(cad, x, y, zmin, old_radius, depth)
        envelope = cylinder(cad, x, y, zmin, radius + wall, depth)
        cutter = cylinder(cad, x, y, zmin, radius, depth)
    else:
        width, length, radius = edit.width_mm, edit.length_mm, edit.corner_radius_mm
        depth, diameter = edit.to_mm, 2 * radius
        if depth - limits.max_pocket_depth_to_diameter * diameter > LINEAR_TOL_MM:
            raise EditRefused("the pocket exceeds the maximum depth-to-corner-diameter ratio")
        base = zmax - depth
        old_void = rounded_prism(cad, x, y, zmax - edit.from_mm, width, length, radius, edit.from_mm)
        cutter = rounded_prism(cad, x, y, base, width, length, radius, depth)
        outer_profile = (width + 2 * wall, length + 2 * wall, radius + wall)
        envelope = rounded_prism(cad, x, y, base, *outer_profile, depth)
        # Carry the wall offset below the floor to protect its edge from diagonal voids.
        floor = rounded_prism(cad, x, y, base - limits.min_floor_mm, *outer_profile, limits.min_floor_mm)
    if not close(volume(common(cad, before, old_void)), 0, VOLUME_TOL_MM3):
        raise EditRefused("the starting cut does not match the declared position and dimensions")
    if cut(cad, cut(cad, cutter, old_void), before):
        raise EditRefused("the target is ambiguous or the edit meets another opening")
    material = MaterialCheck(cad, cutter, cut(cad, envelope, cutter), floor, depth, diameter, depth / diameter)
    material.require_material(before)
    predicted = cut(cad, before, cutter)
    if len(predicted) != 1 or not predicted[0].is_valid:
        raise EditRefused("the independent prediction is not one valid solid")
    expected = predicted[0]
    removed = volume(before) - volume(expected)
    if not math.isfinite(removed) or removed <= VOLUME_TOL_MM3:
        raise EditRefused("the expected edit removes too little material to verify")
    return expected, removed, material


def same_solid(cad, actual, expected, reason: str) -> tuple[float, float]:
    if not all(close(a, b, LINEAR_TOL_MM) for a, b in zip(bounds(actual), bounds(expected))):
        raise EditRefused(f"{reason}: different part bounds")
    if not close(volume(actual), volume(expected), VOLUME_TOL_MM3):
        raise EditRefused(f"{reason}: different solid volume")
    extra = volume(cut(cad, actual, expected))
    missing = volume(cut(cad, expected, actual))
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
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
            timeout=30, check=False,
        )
    except subprocess.TimeoutExpired as error:
        raise EditRefused("SolidCraft timed out; no candidate was published") from error
    if result.returncode:
        detail = (result.stderr or b"").decode("utf-8", "replace").strip()
        last = detail.splitlines()[-1][:500] if detail else ""
        suffix = f": {last}" if last else ""
        raise EditRefused(f"SolidCraft could not open, edit, or export the design{suffix}")


def publish(work: Path, output: Path) -> None:
    # Reserve a new directory; the receipt is moved last.
    output.mkdir(mode=0o700)
    try:
        for name in ("candidate.sc", "candidate.step", "check.json"):
            (work / name).replace(output / name)
    except OSError:
        shutil.rmtree(output)
        raise


def propose(
    binary: Path, design: Path, baseline: Path, request: Path, output: Path, tenant: str, limits_path: Path
) -> dict:
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,63}", tenant):
        raise EditRefused("give a tenant label for the local receipt")
    if design.suffix != ".sc" or os.path.lexists(output):
        raise EditRefused("use a native .sc input and a new output directory")
    payload = json.loads(read_input(request), object_pairs_hook=unique_fields)
    edit = Edit.read(payload)
    limits_bytes = read_input(limits_path)
    limits_payload = json.loads(limits_bytes, object_pairs_hook=unique_fields)
    limits = MachiningLimits.read(limits_payload)
    source = read_input(design)
    baseline_bytes = read_input(baseline)
    binary = binary.resolve(strict=True)
    if not binary.is_file() or file_digest(binary) != SOLIDCRAFT_SHA256:
        raise EditRefused(f"use the official Linux x86_64 SolidCraft {SOLIDCRAFT_VERSION} binary")
    cad = checker()
    with tempfile.TemporaryDirectory(prefix=".lsh-cad-", dir=output.parent) as directory:
        work = Path(directory).resolve()
        (work / "source.sc").write_bytes(source)
        (work / "baseline.step").write_bytes(baseline_bytes)
        run_engine(binary, work, "--in", "source.sc", "--out", "before.step")
        try:
            before = read_solid(cad, work / "baseline.step")
            base_extra, base_missing = same_solid(cad, read_solid(cad, work / "before.step"), before,
                                                 "the native design does not match the baseline STEP")
            expected, removed, material = reference(cad, before, edit, limits)
        except (ValueError, RuntimeError) as error:
            raise EditRefused("the independent checker could not establish the starting geometry") from error
        run_engine(binary, work, "--in", "source.sc", "--save", "candidate.sc",
                   "--param", f"{edit.parameter}={edit.to_mm:.12g} mm")
        read_input(work / "candidate.sc")
        run_engine(binary, work, "--in", "candidate.sc", "--out", "candidate.step")
        try:
            actual = read_solid(cad, work / "candidate.step")
            extra, missing = same_solid(cad, actual, expected, "the candidate does not match the requested edit")
            material.require_candidate(actual)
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
            "machining_screen": {
                "scope": "edited feature only; not approval to generate or run toolpaths",
                "limits": limits_payload,
                "limits_sha256": hashlib.sha256(limits_bytes).hexdigest(),
                "depth_mm": material.depth_mm,
                "diameter_mm": material.diameter_mm,
                "diameter_basis": "through-hole diameter" if edit.hole_intent else "pocket corner diameter",
                "depth_to_diameter": material.depth_to_diameter,
            },
            "check": {"method": "build123d/OCCT solid difference", "removed_mm3": removed,
                      "expected_volume_mm3": volume(expected), "expected_bounds_mm": bounds(expected),
                      "baseline_extra_mm3": base_extra, "baseline_missing_mm3": base_missing,
                      "extra_mm3": extra, "missing_mm3": missing, "bounds_mm": bounds(actual),
                      "linear_tolerance_mm": LINEAR_TOL_MM, "volume_tolerance_mm3": VOLUME_TOL_MM3},
            "candidate_sha256": {name: file_digest(work / name) for name in ("candidate.sc", "candidate.step")},
        }
        (work / "check.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n",
                                         encoding="utf-8")
        publish(work, output)
    return report


def parent_revision(hub: Hub, parent: str, design: Path, baseline: Path) -> dict:
    revision = hub.state().get("revisions", {}).get(parent)
    if revision is None:
        raise EditRefused(f"revision {parent} is not in this tenant")
    artifacts = revision.get("artifacts", {})
    for role, path in (("native", design), ("geometry", baseline)):
        if artifacts.get(role) != hashlib.sha256(read_input(path)).hexdigest():
            raise EditRefused(f"the given {role} file is not the one in revision {parent}")
    return revision


def reader_measure(hub: Hub, part: str, step: Path) -> dict:
    """The hub's STEP reader on `step`, in a throwaway data directory so the tenant's own state is untouched."""
    with tempfile.TemporaryDirectory(prefix="lsh-cad-reader-", dir=hub.scratch()) as folder:
        scratch = Hub(Path(folder) / "data", hub.tenant, hub.actor, lsh=hub.lsh)
        scratch.create_part(part, part).require()
        [digest] = scratch.add_artifact(step, "model/step").require().artifacts
        revision = scratch.create_revision(part, artifacts={"geometry": digest}).require()
        measured = scratch.inspect_geometry(revision.metadata["revision"]).require()
    if measured.metadata.get("passed") is not True:
        detail = "; ".join(measured.findings) or measured.summary
        raise EditRefused(f"the hub's STEP reader failed geometry inspection: {detail}")
    return measured.metadata.get("measurements") or {}


def record(hub: Hub, parent: str, revision: dict, output: Path, report: dict) -> dict:
    """Has the hub's reader measure the candidate, then stores it as a child of `parent` if it agrees."""
    with tempfile.TemporaryDirectory(prefix="lsh-cad-candidate-", dir=hub.scratch()) as folder:
        # One copy of each file is both measured and stored, so what is recorded is what was checked.
        held = Path(folder)
        expected_hashes = report.get("candidate_sha256")
        for name in ("candidate.sc", "candidate.step", "check.json"):
            data = read_input(output / name)
            if isinstance(expected_hashes, dict) and name in expected_hashes:
                if hashlib.sha256(data).hexdigest() != expected_hashes[name]:
                    raise EditRefused(f"{name} changed after check.json was written; nothing was recorded")
            (held / name).write_bytes(data)
        return record_held(hub, parent, revision, held, report)


def record_held(hub: Hub, parent: str, revision: dict, output: Path, report: dict) -> dict:
    measured = reader_measure(hub, revision["part"], output / "candidate.step")
    check = report["check"]
    reader = {"volume_mm3": measured.get("volume_mm3"),
              "bounds_mm": [*measured.get("bbox_min_mm", ()), *measured.get("bbox_max_mm", ())]}
    agrees = (isinstance(reader["volume_mm3"], (int, float))
              and close(reader["volume_mm3"], check["expected_volume_mm3"], VOLUME_TOL_MM3)
              and len(reader["bounds_mm"]) == 6
              and all(close(a, b, LINEAR_TOL_MM) for a, b in zip(reader["bounds_mm"], check["expected_bounds_mm"])))
    reader["agrees_with_prediction"] = agrees
    if not agrees:
        raise ReaderDisagrees({"status": "reader_disagrees", "part": revision["part"], "parent": parent,
                               "reader": reader, "candidate": report,
                               "reason": "the hub's STEP reader measured the candidate differently from the "
                                         "build123d/OCCT prediction; nothing was recorded in the hub"})
    # Verify existing geometry media_type BEFORE uploading any artifact so a refusal leaves zero orphans.
    expected_digests = {
        role: file_digest(output / name)
        for role, name in (("native", "candidate.sc"),
                           ("geometry", "candidate.step"),
                           ("edit-check", "check.json"))
    }
    existing_geom = hub.state().get("artifacts", {}).get(expected_digests["geometry"])
    if existing_geom is not None and existing_geom.get("media_type") != "model/step":
        kept = existing_geom.get("media_type")
        raise EditRefused(f"the hub already holds the candidate STEP as {kept!r}, which its reader does not "
                          "read; nothing was recorded")
    stored = {}
    for role, name, media_type in (("native", "candidate.sc", "application/octet-stream"),
                                   ("geometry", "candidate.step", "model/step"),
                                   ("edit-check", "check.json", "application/json")):
        [stored[role]] = hub.add_artifact(output / name, media_type).require().artifacts
        if stored[role] != expected_digests[role]:
            raise EditRefused(
                f"the hub stored {name} as {stored[role]}, but its SHA-256 is {expected_digests[role]}"
            )
    kept = hub.state().get("artifacts", {}).get(stored["geometry"], {}).get("media_type")
    if kept != "model/step":
        raise EditRefused(f"the hub already holds the candidate STEP as {kept!r}, which its reader does not "
                          "read; nothing was recorded")
    # The parent's other files, such as a drawing or a mesh, show the part before the edit. Carried
    # over, they would read as files of the new shape, so they are left out and named.
    left_out = {role: digest for role, digest in revision.get("artifacts", {}).items() if role not in stored}
    child = hub.create_revision(
        revision["part"],
        parent=parent,
        artifacts=stored,
        material=revision.get("material"),
        quantity=revision.get("quantity"),
    ).require().metadata["revision"]
    recorded = {"status": "recorded", "part": revision["part"], "parent": parent, "revision": child,
                "artifacts": stored, "reader": reader, "candidate": report}
    if left_out:
        recorded["not_carried_over"] = left_out
        recorded["next_actions"] = [f"The parent's {', '.join(sorted(left_out))} shows the part before this edit. Make "
                                    "it again from the new shape, or attach it to a new revision if the edit does not "
                                    "change it."]
    return recorded


def edit(hub: Hub, binary: Path, design: Path, baseline: Path, request: Path, output: Path,
         limits: Path, parent: str) -> dict:
    """Proposes the edit on the parent revision's own files and records the checked candidate."""
    root = hub.root.resolve()
    resolved_output = output.resolve()
    if resolved_output == root or root in resolved_output.parents:
        raise EditRefused(f"output directory {output} cannot be inside the hub data directory {root}")
    with tempfile.TemporaryDirectory(prefix="lsh-cad-inputs-", dir=hub.scratch()) as folder:
        # The worker reads these copies, so the files it checks are the files it edits.
        (Path(folder) / "design").mkdir()
        (Path(folder) / "baseline").mkdir()
        design_copy, baseline_copy = Path(folder) / "design" / design.name, Path(folder) / "baseline" / baseline.name
        design_copy.write_bytes(read_input(design))
        baseline_copy.write_bytes(read_input(baseline))
        revision = parent_revision(hub, parent, design_copy, baseline_copy)
        report = propose(binary, design_copy, baseline_copy, request, output, hub.tenant, limits)
    return record(hub, parent, revision, output, report)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--solidcraft", type=Path,
                        help="standalone Linux x86_64 solidcraft-cli (default LSH_SOLIDCRAFT_BIN, then the PATH)")
    parser.add_argument("--tenant", required=True, help="the hub tenant, and the receipt's label")
    parser.add_argument("--parent", help="record the candidate through the hub as a child of this revision")
    parser.add_argument("--root", help="the hub's data directory (default LSH_ROOT); needed with --parent")
    parser.add_argument("--actor", help="who asks for the edit (default LSH_ACTOR); needed with --parent")
    parser.add_argument("--lsh", help="the lsh program (default LSH_BIN or lsh on the PATH)")
    parser.add_argument("--limits", type=Path, required=True, help="staff-selected machining limits JSON")
    parser.add_argument("design", type=Path)
    parser.add_argument("baseline", type=Path, help="approved matching STEP geometry")
    parser.add_argument("request", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args(argv)
    try:
        binary = find_binary(args.solidcraft)
        if args.parent is None:
            report = propose(binary, args.design, args.baseline, args.request, args.output, args.tenant, args.limits)
        else:
            root, actor = args.root or os.environ.get("LSH_ROOT"), args.actor or os.environ.get("LSH_ACTOR")
            if not root or not actor:
                raise EditRefused("--parent records through the hub: give --root and --actor")
            hub = Hub(root, args.tenant, actor, lsh=args.lsh)
            report = edit(hub, binary, args.design, args.baseline, args.request, args.output, args.limits,
                          args.parent)
    except ReaderDisagrees as error:
        print(json.dumps(error.report, allow_nan=False))
        return 1
    except Refused as error:
        print(json.dumps({"status": "refused", "reason": f"the hub refused: {error}"}))
        return 1
    except (EditRefused, HubError, ValueError, OSError) as error:
        print(json.dumps({"status": "refused", "reason": str(error)}))
        return 1
    print(json.dumps(report, allow_nan=False))
    return 0


if __name__ == "__main__":
    sys.exit(main())
