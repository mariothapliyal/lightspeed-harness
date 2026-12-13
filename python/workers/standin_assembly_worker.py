"""Stand-in assembly worker for the product task suite. It needs no CAD library.

Run by the hub's process runner as: standin_assembly_worker.py <workdir>

It answers {"mode": "facts", ...} requests only, like the real assembly
worker, and writes out/facts.json. It knows the geometry test fixtures by the
SHA-256 of their bytes: each one's volume, its bounding box and its through
holes, from the hand calculations in crates/harness-geometry/tests/measure.rs.
The volume two placed parts share is taken as the overlap of their bounding
boxes, which is exact only for boxes. A part it does not know is reported as
invalid, so the hub does not pass it.

It reports facts. The hub judges them.
"""

import hashlib
import json
import math
import pathlib
import sys

FIXTURES = pathlib.Path(__file__).resolve().parents[2] / "crates" / "harness-geometry" / "tests" / "fixtures"

# name: (volume mm3, box min, box max, holes in the part's own frame)
KNOWN = {
    "block": (40.0 * 30.0 * 20.0, (-20.0, -15.0, -10.0), (20.0, 15.0, 10.0), []),
    "plate_with_hole": (
        100.0 * 60.0 * 10.0 - math.pi * 10.0 * 10.0 * 10.0,
        (-50.0, -30.0, -5.0),
        (50.0, 30.0, 5.0),
        [{"origin_mm": [0.0, 0.0, -5.0], "axis": [0.0, 0.0, 1.0], "diameter_mm": 20.0, "length_mm": 10.0}],
    ),
    "l_bracket": ((60.0 * 8.0 + 8.0 * 42.0) * 25.0, (0.0, 0.0, 0.0), (60.0, 25.0, 50.0), []),
    "cylinder": (math.pi * 15.0 * 15.0 * 50.0, (-15.0, -15.0, 0.0), (15.0, 15.0, 50.0), []),
}


def _by_digest():
    found = {}
    for name in KNOWN:
        path = FIXTURES / f"{name}.step"
        if path.is_file():
            found[hashlib.sha256(path.read_bytes()).hexdigest()] = name
    return found


def _apply(matrix, point):
    return [sum(matrix[row][col] * point[col] for col in range(3)) + matrix[row][3] for row in range(3)]


def _rotate(matrix, vector):
    return [sum(matrix[row][col] * vector[col] for col in range(3)) for row in range(3)]


def _placed_box(low, high, matrix):
    corners = [_apply(matrix, [x, y, z]) for x in (low[0], high[0]) for y in (low[1], high[1]) for z in (low[2], high[2])]
    return [min(c[i] for c in corners) for i in range(3)], [max(c[i] for c in corners) for i in range(3)]


def facts(work, request):
    known = _by_digest()
    parts, instances, boxes = [], [], []
    for index, part in enumerate(request["parts"]):
        digest = hashlib.sha256((work / part["file"]).read_bytes()).hexdigest()
        name = known.get(digest)
        if name is None:
            parts.append({"valid": False, "volume_mm3": 0.0})
            shape = None
        else:
            volume, low, high, holes = KNOWN[name]
            parts.append({"valid": True, "volume_mm3": volume})
            shape = (low, high, holes)
        for number, matrix in enumerate(part["placements"]):
            placed_holes = []
            if shape is not None:
                boxes.append(_placed_box(shape[0], shape[1], matrix))
                placed_holes = [
                    {
                        "origin_mm": _apply(matrix, hole["origin_mm"]),
                        "axis": _rotate(matrix, hole["axis"]),
                        "diameter_mm": hole["diameter_mm"],
                        "length_mm": hole["length_mm"],
                    }
                    for hole in shape[2]
                ]
            else:
                boxes.append(None)
            instances.append({"part": index, "placement": number, "holes": placed_holes})
    overlaps = []
    for a in range(len(boxes)):
        for b in range(a + 1, len(boxes)):
            if boxes[a] is None or boxes[b] is None:
                continue
            shared = 1.0
            for axis in range(3):
                shared *= max(0.0, min(boxes[a][1][axis], boxes[b][1][axis]) - max(boxes[a][0][axis], boxes[b][0][axis]))
            if shared > 0.0:
                overlaps.append({"a": a, "b": b, "volume_mm3": shared})
    return {"parts": parts, "instances": instances, "overlaps": overlaps}


def main(argv):
    if len(argv) != 2:
        print("usage: standin_assembly_worker.py <workdir>", file=sys.stderr)
        return 2
    work = pathlib.Path(argv[1])
    request = json.loads((work / "request.json").read_text(encoding="utf-8"))
    if request.get("mode") != "facts":
        print("the stand-in answers facts requests only", file=sys.stderr)
        return 1
    (work / "out" / "facts.json").write_text(json.dumps(facts(work, request)), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
