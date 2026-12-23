"""Assembly worker: reports geometry facts about placed parts, and splits a
STEP assembly into its distinct parts.

Run by the hub's process runner as: assembly_worker.py <workdir>

request.json is one of:
  {"mode": "facts", "parts": [{"file": "parts/0.step", "placements": [[[r,r,r,t],[r,r,r,t],[r,r,r,t]], ...]}, ...]}
  {"mode": "read", "file": "assembly.step"}

It writes out/facts.json, or out/tree.json with out/part-NNN.step files.

The worker decides nothing. It reports volumes, the volume two placed parts
share, and the holes it found. The hub judges them.
"""

import json
import math
import pathlib
import sys

OVERLAP_FLOOR_MM3 = 1e-9
# Faces of one cylinder closer than this along its axis are one hole.
_TOUCH_MM = 1e-4


def _trsf(matrix):
    from nanocct.gp import gp_Trsf

    trsf = gp_Trsf()
    (a, b, c, d), (e, f, g, h), (i, j, k, l) = matrix
    trsf.SetValues(a, b, c, d, e, f, g, h, i, j, k, l)
    return trsf


def _apply(matrix, point):
    return [sum(matrix[row][col] * point[col] for col in range(3)) + matrix[row][3] for row in range(3)]


def _rotate(matrix, vector):
    return [sum(matrix[row][col] * vector[col] for col in range(3)) for row in range(3)]


def _cluster_cylinders(entries, tol=_TOUCH_MM):
    """Groups cylindrical face records sharing axis direction, base point, and radius within `tol`."""
    clusters = []
    for d, base, radius, lo, hi, turn in entries:
        for cluster in clusters:
            if (
                abs(cluster["radius"] - radius) <= tol
                and math.dist(cluster["axis"], d) <= tol
                and math.dist(cluster["base"], base) <= tol
            ):
                cluster["faces"].append((lo, hi, turn))
                break
        else:
            clusters.append({"axis": d, "base": base, "radius": radius, "faces": [(lo, hi, turn)]})
    return clusters


def _holes(shape):
    """Cylindrical faces whose material is outside them, in the shape's own coordinates.

    Faces that share an axis and a radius, and whose lengths along it touch,
    are one hole, however the kernel split them; faces on one axis with a gap
    between them (a clevis) are two holes. A group of faces that does not go
    all the way round (an inside fillet, a slot end) is not a hole.
    """
    from nanocct.BRepAdaptor import BRepAdaptor_Surface
    from nanocct.BRepGProp import BRepGProp_Face
    from nanocct.GeomAbs import GeomAbs_Cylinder
    from nanocct.gp import gp_Pnt, gp_Vec

    entries = []
    for face in shape.faces():
        surface = BRepAdaptor_Surface(face.wrapped)
        if surface.GetType() != GeomAbs_Cylinder:
            continue
        cylinder = surface.Cylinder()
        axis = cylinder.Axis()
        origin, direction, radius = axis.Location(), axis.Direction(), cylinder.Radius()
        u = (surface.FirstUParameter() + surface.LastUParameter()) / 2
        v0, v1 = sorted((surface.FirstVParameter(), surface.LastVParameter()))
        point, normal = gp_Pnt(), gp_Vec()
        BRepGProp_Face(face.wrapped).Normal(u, (v0 + v1) / 2, point, normal)
        d = [direction.X(), direction.Y(), direction.Z()]
        o = [origin.X(), origin.Y(), origin.Z()]
        p = [point.X(), point.Y(), point.Z()]
        along = sum((p[i] - o[i]) * d[i] for i in range(3))
        radial = [p[i] - o[i] - along * d[i] for i in range(3)]
        outward = sum(radial[i] * [normal.X(), normal.Y(), normal.Z()][i] for i in range(3))
        if outward >= 0:
            continue  # material is inside the cylinder: a boss, not a hole
        # One canonical axis direction, and the point on the axis nearest the origin.
        sign = 1.0
        for component in d:
            if abs(component) > 1e-9:
                sign = 1.0 if component > 0 else -1.0
                break
        d = [sign * component for component in d]
        if sign < 0:
            v0, v1 = -v1, -v0
        base_along = sum(o[i] * d[i] for i in range(3))
        base = [o[i] - base_along * d[i] for i in range(3)]
        lo, hi = v0 + base_along, v1 + base_along
        turn = abs(surface.LastUParameter() - surface.FirstUParameter())
        entries.append((d, base, radius, lo, hi, turn))
    holes = []
    for cylinder in _cluster_cylinders(entries):
        # Cut the axis at every face end; an interval is round when the faces
        # over it turn a full circle between them (a fillet or a slot end does
        # not). Round intervals that touch make one run.
        cuts = sorted({end for lo, hi, _ in cylinder["faces"] for end in (lo, hi)})
        runs = []
        for lo, hi in zip(cuts, cuts[1:]):
            if hi - lo <= _TOUCH_MM:
                continue
            middle = (lo + hi) / 2
            turn = sum(t for a, b, t in cylinder["faces"] if a <= middle <= b)
            if turn < 2 * math.pi * (1 - 1e-6):
                continue  # does not go all the way round here
            if runs and lo <= runs[-1]["hi"] + _TOUCH_MM:
                runs[-1]["hi"] = hi
            else:
                runs.append({"lo": lo, "hi": hi})
        for run in runs:
            length = run["hi"] - run["lo"]
            start = [cylinder["base"][i] + run["lo"] * cylinder["axis"][i] for i in range(3)]
            holes.append(
                {"origin_mm": start, "axis": cylinder["axis"], "diameter_mm": 2 * cylinder["radius"], "length_mm": length}
            )
    holes.sort(key=lambda hole: (hole["origin_mm"], hole["axis"], hole["diameter_mm"]))
    return holes


def _placed_hole(hole, matrix):
    return {
        "origin_mm": _apply(matrix, hole["origin_mm"]),
        "axis": _rotate(matrix, hole["axis"]),
        "diameter_mm": hole["diameter_mm"],
        "length_mm": hole["length_mm"],
    }


def facts(work, request):
    from build123d import Location, import_step

    parts, instances, shapes = [], [], []
    for index, part in enumerate(request["parts"]):
        shape = import_step(str(work / part["file"]))
        parts.append({"valid": bool(shape.is_valid), "volume_mm3": float(shape.volume)})
        local_holes = _holes(shape)
        for number, matrix in enumerate(part["placements"]):
            placed = shape.moved(Location(_trsf(matrix)))
            shapes.append(placed)
            instances.append(
                {"part": index, "placement": number, "holes": [_placed_hole(hole, matrix) for hole in local_holes]}
            )
    overlaps = []
    boxes = [shape.bounding_box() for shape in shapes]
    for a in range(len(shapes)):
        for b in range(a + 1, len(shapes)):
            apart = any(
                getattr(boxes[a].min, axis) > getattr(boxes[b].max, axis)
                or getattr(boxes[b].min, axis) > getattr(boxes[a].max, axis)
                for axis in "XYZ"
            )
            if apart:
                continue
            common = shapes[a] & shapes[b]
            # build123d gives an empty shape (older releases: None) when nothing is shared. Every solid of the shared
            # volume counts; any other result is an error, not "no overlap".
            volume = 0.0 if common is None else float(sum(solid.volume for solid in common.solids()))
            if not math.isfinite(volume):
                raise ValueError(f"the kernel gave no volume for what instances {a} and {b} share, so a clash "
                                 "cannot be ruled out")
            if volume > OVERLAP_FLOOR_MM3:
                overlaps.append({"a": a, "b": b, "volume_mm3": volume})
    return {"parts": parts, "instances": instances, "overlaps": overlaps}


def _matrix(location):
    trsf = location.wrapped.Transformation()
    return [[trsf.Value(row, col) for col in range(1, 5)] for row in range(1, 4)]


def read(work, request):
    """One entry per distinct solid, with the placement of each copy.

    Solids are matched by geometry, not by name: each is exported at the
    origin, and solids that export to the same bytes are one part.
    """
    import hashlib

    from nanocct.TopLoc import TopLoc_Location
    from build123d import Solid, export_step, import_step

    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
    from build123d_worker import _normalise

    root = import_step(str(work / request["file"]))
    out = work / "out"
    scratch = work / "tmp"
    scratch.mkdir(exist_ok=True)
    groups, order = {}, []
    # Solids already exported, with their key: a copy that shares one of
    # these shapes (same shape and orientation, at the origin) exports to the
    # same bytes, so it is not exported again.
    exported = []

    def walk(node, name):
        children = list(getattr(node, "children", ()) or ())
        label = getattr(node, "label", "") or name
        if children:
            for child in children:
                walk(child, label)
            return
        for solid in node.solids():
            local = Solid(solid.wrapped.Located(TopLoc_Location()))
            key = next((known for shape, known in exported if shape.IsEqual(local.wrapped)), None)
            if key is None:
                path = scratch / "candidate.step"
                export_step(local, str(path))
                text = _normalise(path.read_text(encoding="utf-8"))
                key = hashlib.sha256(text.encode("utf-8")).hexdigest()
                exported.append((local.wrapped, key))
            if key not in groups:
                groups[key] = {"name": label or f"part-{len(order) + 1}", "text": text, "placements": []}
                order.append(key)
            groups[key]["placements"].append(_matrix(solid.location))

    walk(root, "")
    tree = []
    for number, key in enumerate(order):
        group = groups[key]
        path = out / f"part-{number:03}.step"
        path.write_text(group["text"], encoding="utf-8")
        tree.append({"file": path.name, "name": group["name"], "placements": group["placements"]})
    return {"parts": tree}


def main(argv):
    if len(argv) != 2:
        print("usage: assembly_worker.py <workdir>", file=sys.stderr)
        return 2
    work = pathlib.Path(argv[1]).resolve()
    request = json.loads((work / "request.json").read_text(encoding="utf-8"))
    (work / "out").mkdir(exist_ok=True)
    if request.get("mode") == "facts":
        (work / "out" / "facts.json").write_text(json.dumps(facts(work, request)), encoding="utf-8")
    elif request.get("mode") == "read":
        (work / "out" / "tree.json").write_text(json.dumps(read(work, request)), encoding="utf-8")
    else:
        print("request.json must have mode facts or read", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
