#!/usr/bin/env python3
"""Writes the STEP parts the quoting, ordering and corner tests use, in
crates/harness-geometry/tests/fixtures.

    python3 scripts/make_quote_fixtures.py

It needs no CAD kernel: the parts are written as exact B-reps by
python/lightspeed_agent/step_builder.py and the pocket writer below. The outputs
are committed, and the tests take their expected values from hand maths.
"""

from __future__ import annotations

import math
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "python"))

from lightspeed_agent.step_builder import (  # noqa: E402
    BoxPartSpec,
    HoleSpec,
    _fmt,
    _StepWriter,
    build_box_with_holes_step,
)

OUT = ROOT / "crates/harness-geometry/tests/fixtures"
Z = (0.0, 0.0, 1.0)
X = (1.0, 0.0, 0.0)


def box(size, *holes):
    """A box centred on the origin, with vertical holes drilled from its top."""
    return build_box_with_holes_step(BoxPartSpec(*size, tuple(holes)))


def turned(step, turn):
    """The same part with every point and direction put through `turn`, a rotation."""

    def replace(match):
        x, y, z = turn(*(float(n) for n in match.group(2).split(",")))
        return f"{match.group(1)}('',({_fmt(x)},{_fmt(y)},{_fmt(z)}))"

    return re.sub(r"(CARTESIAN_POINT|DIRECTION)\('',\(([^)]+)\)\)", replace, step.decode()).encode()


def upside_down(x, y, z):
    return x, -y, -z


def upright(x, y, z):
    """Turned 90 degrees about X: what pointed along Y points up."""
    return x, -z, y


def on_its_side(x, y, z):
    """Turned 90 degrees about Y: what pointed up points along X."""
    return z, y, -x


class Pocketed(_StepWriter):
    """A block centred on the origin with one pocket, sunk from its top."""

    def __init__(self):
        super().__init__()
        self._vertices, self._edges = {}, {}

    def corner(self, point):
        if point not in self._vertices:
            self._vertices[point] = self.vertex(*point)
        return self._vertices[point]

    def step(self, a, b, centre=None):
        """The edge from `a` to `b`: straight, or an arc counter-clockwise about `centre`."""
        if (b, a) in self._edges:
            return self.oriented(self._edges[(b, a)], False)
        if (a, b) not in self._edges:
            if centre is None:
                edge = self.line_edge(self.corner(a), self.corner(b), a, b)
            else:
                circle = self.add(
                    f"CIRCLE('',#{self.axis2(centre, Z, X)},{_fmt(math.dist(a, centre))})"
                )
                edge = self.add(
                    f"EDGE_CURVE('',#{self.corner(a)},#{self.corner(b)},#{circle},.T.)"
                )
            self._edges[(a, b)] = edge
        return self.oriented(self._edges[(a, b)], True)

    def back(self, a, b):
        """The edge already made from `a` to `b`, walked the other way."""
        return self.oriented(self._edges[(a, b)], False)

    def context(self):
        """The part's axes, and its units: millimetres."""
        world = self.axis2((0.0, 0.0, 0.0), Z, X)
        length = self.add("( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )")
        angle = self.add("( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) )")
        solid_angle = self.add("( NAMED_UNIT(*) SI_UNIT($,.STERADIAN.) SOLID_ANGLE_UNIT() )")
        uncertainty = self.add(
            f"UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-07),#{length},'distance_accuracy_value','confusion accuracy')"
        )
        context = self.add(
            f"( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{uncertainty})) "
            f"GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle},#{solid_angle})) "
            "REPRESENTATION_CONTEXT('Context #1','3D Context with UNIT and UNCERTAINTY') )"
        )
        return world, context

    def solid(self, name, faces, world, context):
        shell = self.add("CLOSED_SHELL('',(" + ",".join(f"#{face}" for face in faces) + "))")
        solid = self.add(f"MANIFOLD_SOLID_BREP('',#{shell})")
        return self.render(name, solid, context, world)


def outline(width, depth, radius):
    """A rectangle's corners, counter-clockwise: (from, to, centre of the arc or None)."""
    w, d = width / 2, depth / 2
    if radius == 0:
        points = [(-w, -d), (w, -d), (w, d), (-w, d)]
        return [(points[i], points[(i + 1) % 4], None) for i in range(4)]
    r = radius
    sides = [
        ((-w + r, -d), (w - r, -d)),
        ((w, -d + r), (w, d - r)),
        ((w - r, d), (-w + r, d)),
        ((-w, d - r), (-w, -d + r)),
    ]
    centres = [(w - r, -d + r), (w - r, d - r), (-w + r, d - r), (-w + r, -d + r)]
    out = []
    for i, side in enumerate(sides):
        out.append((*side, None))
        out.append((side[1], sides[(i + 1) % 4][0], centres[i]))
    return out


def pocketed_block(size, pocket, radius, sunk):
    """A block of `size` with a `pocket` (X by Y) `sunk` deep, or right through when `sunk`
    is the block's height, whose inside corners have `radius`, or none when it is 0."""
    s = Pocketed()
    world, context = s.context()
    top, bottom = size[2] / 2, -size[2] / 2
    floor = top - sunk
    through = sunk >= size[2]
    outer = outline(size[0], size[1], 0)
    inner = outline(pocket[0], pocket[1], radius)

    def at(point, z):
        return (*point, z)

    def ring(profile, z):
        return [s.step(at(a, z), at(b, z), None if c is None else at(c, z)) for a, b, c in profile]

    def reverse(profile, z):
        ring(profile, z)
        return [s.back(at(a, z), at(b, z)) for a, b, _ in reversed(profile)]

    faces = [
        s.plane_face(
            (0.0, 0.0, top), Z, X,
            [s.loop_bound(ring(outer, top)), s.loop_bound(reverse(inner, top), outer=False)],
        )
    ]
    below = [s.loop_bound(reverse(outer, bottom))]
    if through:
        below.append(s.loop_bound(ring(inner, bottom), outer=False))
    faces.append(s.plane_face((0.0, 0.0, bottom), (0.0, 0.0, -1.0), X, below))
    if not through:
        faces.append(s.plane_face((0.0, 0.0, floor), Z, X, [s.loop_bound(ring(inner, floor))]))
    for profile, low, inward in ((outer, bottom, False), (inner, floor, True)):
        for a, b, centre in profile:
            low_a, low_b, top_a, top_b = at(a, low), at(b, low), at(a, top), at(b, top)
            # The edges round this wall, made here if no face has needed them yet.
            s.step(low_a, low_b, centre and at(centre, low))
            s.step(top_a, top_b, centre and at(centre, top))
            s.step(low_a, top_a)
            s.step(low_b, top_b)
            # Walked with the material behind the wall, which is outside a pocket's.
            if inward:
                walk = [(low_a, top_a, True), (top_a, top_b, True), (low_b, top_b, False), (low_a, low_b, False)]
            else:
                walk = [(low_a, low_b, True), (low_b, top_b, True), (top_a, top_b, False), (low_a, top_a, False)]
            bound = s.loop_bound([s.oriented(s._edges[(p, q)], along) for p, q, along in walk])
            if centre is None:
                dx, dy = b[0] - a[0], b[1] - a[1]
                long = math.hypot(dx, dy)
                normal = (dy / long, -dx / long, 0.0)
                if inward:
                    normal = tuple(-n for n in normal)
                faces.append(s.plane_face(at(a, low), normal, Z, [bound]))
            else:
                axis = s.axis2(at(centre, low), Z, X)
                cylinder = s.add(
                    f"CYLINDRICAL_SURFACE('',#{axis},{_fmt(math.dist(a, centre))})"
                )
                faces.append(s.add(f"ADVANCED_FACE('',(#{bound}),#{cylinder},.F.)"))
    return s.solid("pocketed_block", faces, world, context)


def slotted_block(size, width, depth, fillet):
    """A block of `size` with a slot along Y, open at both ends and `width` wide, sunk `depth`
    from its top, with a `fillet` along each side of its floor."""
    s = Pocketed()
    world, context = s.context()
    # The cross-section, X and Z, counter-clockwise: (from, to, centre of the fillet or None).
    x, z, w, r = size[0] / 2, size[2] / 2, width / 2, fillet
    floor = z - depth
    points = [(-x, z), (-x, -z), (x, -z), (x, z), (w, z), (w, floor + r), (w - r, floor)]
    points += [(r - w, floor), (-w, floor + r), (-w, z)]
    centres = {5: (w - r, floor + r), 7: (r - w, floor + r)}
    profile = [(points[i], points[(i + 1) % 10], centres.get(i)) for i in range(10)]
    half = size[1] / 2

    def at(point, along):
        return (*point, along)

    for along in (-half, half):
        for a, b, centre in profile:
            if centre:
                # A fillet is walked clockwise, and its circle runs the other way.
                s.step(at(b, along), at(a, along), at(centre, along))
    ends = [
        s.loop_bound([s.step(at(a, half), at(b, half)) for a, b, _ in profile]),
        s.loop_bound([s.step(at(b, -half), at(a, -half)) for a, b, _ in reversed(profile)]),
    ]
    faces = [
        s.plane_face((0.0, 0.0, half), Z, X, [ends[0]]),
        s.plane_face((0.0, 0.0, -half), (0.0, 0.0, -1.0), X, [ends[1]]),
    ]
    for a, b, centre in profile:
        corners = [at(a, -half), at(b, -half), at(b, half), at(a, half)]
        bound = s.loop_bound([s.step(corners[i], corners[(i + 1) % 4]) for i in range(4)])
        if centre is None:
            long = math.dist(a, b)
            normal = ((b[1] - a[1]) / long, (a[0] - b[0]) / long, 0.0)
            faces.append(s.plane_face(corners[0], normal, Z, [bound]))
        else:
            axis = s.axis2(at(centre, -half), Z, X)
            cylinder = s.add(f"CYLINDRICAL_SURFACE('',#{axis},{_fmt(fillet)})")
            faces.append(s.add(f"ADVANCED_FACE('',(#{bound}),#{cylinder},.F.)"))
    # Drawn with the slot's length along Z; stood up so that it opens at the top.
    return turned(s.solid("slotted_block", faces, world, context), upright)


PARTS = {
    # A 40 x 30 x 10 mm plate drawn about its centre, a 10 mm hole through it at (10, 5).
    "offset_hole_plate": box((40, 30, 10), HoleSpec(10, 5, 10)),
    # A 60 x 40 x 30 mm block with a 20 mm hole, 10 mm deep, opening on its underside.
    "underside_hole": turned(box((60, 40, 30), HoleSpec(10, 5, 20, 10, False)), upside_down),
    # A 30 x 40 x 60 mm block with a 20 mm hole along X, 10 mm deep.
    "side_hole": turned(box((60, 40, 30), HoleSpec(10, 5, 20, 10, False)), on_its_side),
    # A 60 x 40 x 70 mm block with a 20 mm hole, 30 mm deep, and the same hole right through.
    "tall_blind_hole": box((60, 40, 70), HoleSpec(0, 0, 20, 30, False)),
    "tall_through_hole": box((60, 40, 70), HoleSpec(0, 0, 20)),
    # A 100 x 170 x 10 mm plate, long along Y.
    "plate_along_y": box((100, 170, 10)),
    # Blocks with a 30 x 24 mm pocket 20 mm deep, with square inside corners and with 5 mm
    # ones, and a window with 5 mm corners right through 20 mm.
    "square_pocket": pocketed_block((60, 60, 40), (30, 24), 0, 20),
    "round_pocket": pocketed_block((60, 60, 40), (30, 24), 5, 20),
    "round_window": pocketed_block((60, 60, 20), (30, 24), 5, 20),
    # A 40 x 80 x 30 mm block with an open slot 10 mm wide and 20 mm deep, with 2 mm fillets
    # along its floor.
    "filleted_slot": slotted_block((40, 80, 30), 10, 20, 2),
}


def main() -> None:
    for name, step in PARTS.items():
        (OUT / f"{name}.step").write_bytes(step)
        print(f"{name}.step: {len(step)} bytes")


if __name__ == "__main__":
    main()
