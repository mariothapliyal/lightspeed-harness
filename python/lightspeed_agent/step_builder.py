"""Zero-dependency pure-Python ISO 10303-21 AP214 exact B-rep STEP generator.

Builds closed, manifold rectangular machined parts (plates, blocks, manifolds)
with arbitrary dimensions and any number of vertical cylindrical through-holes
or flat-bottom blind holes, directly readable by Lightspeed's Rust B-rep STEP
inspector (`harness-geometry`) and standard CAD kernels (OCCT, FreeCAD, etc.).

All dimensions are in millimetres (SI_UNIT .MILLI. .METRE.).
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Sequence

from ._common import step_string


@dataclass(frozen=True)
class HoleSpec:
    """One vertical cylindrical bore parallel to the Z axis, drilled from +Z.

    A blind hole takes both `depth_mm` and `through=False`. A depth on a through
    hole is refused when the part is built, not dropped: a 5 mm hole asked for
    would otherwise come out as a hole right through the part."""

    x_mm: float
    y_mm: float
    diameter_mm: float
    depth_mm: float | None = None
    through: bool = True

    def effective_depth(self, size_z_mm: float) -> float:
        if self.through:
            if self.depth_mm is not None:
                raise ValueError(
                    f"a depth of {self.depth_mm} mm was given for a through hole; "
                    "set through=False for a blind hole, or leave the depth out"
                )
            return size_z_mm
        if self.depth_mm is None:
            raise ValueError("Blind hole requires an explicit depth_mm")
        return self.depth_mm


@dataclass(frozen=True)
class BoxPartSpec:
    """Parametric prismatic CNC part centered at the origin in millimetres."""

    size_x_mm: float
    size_y_mm: float
    size_z_mm: float
    holes: tuple[HoleSpec, ...] = ()
    name: str = "lightspeed_part"

    def validate(self) -> None:
        sizes = [self.size_x_mm, self.size_y_mm, self.size_z_mm]
        for hole in self.holes:
            sizes += [hole.x_mm, hole.y_mm, hole.diameter_mm]
            sizes += [] if hole.depth_mm is None else [hole.depth_mm]
        if not all(math.isfinite(size) for size in sizes):
            raise ValueError("every size and position must be a finite number of millimetres")
        if self.size_x_mm <= 0 or self.size_y_mm <= 0 or self.size_z_mm <= 0:
            raise ValueError("Part dimensions must be strictly positive")
        hx = self.size_x_mm / 2.0
        hy = self.size_y_mm / 2.0
        for idx, hole in enumerate(self.holes):
            if hole.diameter_mm <= 0:
                raise ValueError(f"Hole {idx} diameter_mm must be positive")
            r = hole.diameter_mm / 2.0
            margin = 1e-3
            if abs(hole.x_mm) + r >= hx - margin or abs(hole.y_mm) + r >= hy - margin:
                raise ValueError(
                    f"Hole {idx} at ({hole.x_mm}, {hole.y_mm}) with D={hole.diameter_mm} mm "
                    f"breaks out of the {self.size_x_mm} x {self.size_y_mm} mm footprint"
                )
            try:
                depth = hole.effective_depth(self.size_z_mm)
            except ValueError as error:
                raise ValueError(f"Hole {idx}: {error}") from None
            if hole.through:
                continue
            if depth <= 0 or depth >= self.size_z_mm - margin:
                raise ValueError(
                    f"Blind hole {idx} depth {depth} mm must be strictly between 0 and {self.size_z_mm} mm"
                )
        # Ensure holes do not overlap one another.
        for i in range(len(self.holes)):
            for j in range(i + 1, len(self.holes)):
                a, b = self.holes[i], self.holes[j]
                dist = math.hypot(a.x_mm - b.x_mm, a.y_mm - b.y_mm)
                min_dist = (a.diameter_mm + b.diameter_mm) / 2.0 + 1e-3
                if dist < min_dist:
                    raise ValueError(f"Holes {i} and {j} overlap (centre distance {dist:.3f} mm)")

    def analytical_volume_mm3(self) -> float:
        vol = self.size_x_mm * self.size_y_mm * self.size_z_mm
        for hole in self.holes:
            r = hole.diameter_mm / 2.0
            vol -= math.pi * r * r * hole.effective_depth(self.size_z_mm)
        return vol


def _fmt(v: float) -> str:
    """A STEP REAL: ISO 10303-21 requires the decimal point, with an exponent too (`5.E-05`)."""
    if abs(v) < 1e-12:
        v = 0.0
    digits, exponent, power = f"{v:.12g}".partition("e")
    return digits + ("" if "." in digits else ".") + ("E" if exponent else "") + power


def _name_text(name: str) -> str:
    """A part's name as the inside of a STEP string: quotes and backslashes doubled, control
    characters left out, anything past ASCII as \\X2\\ hex."""
    plain = "".join(char if ord(char) <= 0xFFFF else "?" for char in name if char.isprintable())
    return step_string(plain.replace("\\", "\\\\")).decode("ascii")


class _StepWriter:
    def __init__(self) -> None:
        self._next = 1
        self._lines: list[str] = []

    def add(self, expr: str) -> int:
        eid = self._next
        self._next += 1
        self._lines.append(f"#{eid} = {expr};")
        return eid

    def point(self, x: float, y: float, z: float) -> int:
        return self.add(f"CARTESIAN_POINT('',({_fmt(x)},{_fmt(y)},{_fmt(z)}))")

    def direction(self, dx: float, dy: float, dz: float) -> int:
        return self.add(f"DIRECTION('',({_fmt(dx)},{_fmt(dy)},{_fmt(dz)}))")

    def axis2(
        self,
        origin: tuple[float, float, float],
        axis: tuple[float, float, float],
        ref: tuple[float, float, float],
    ) -> int:
        p = self.point(*origin)
        a = self.direction(*axis)
        r = self.direction(*ref)
        return self.add(f"AXIS2_PLACEMENT_3D('',#{p},#{a},#{r})")

    def vertex(self, x: float, y: float, z: float) -> int:
        return self.add(f"VERTEX_POINT('',#{self.point(x, y, z)})")

    def line_edge(
        self,
        v_start: int,
        v_end: int,
        start_xyz: tuple[float, float, float],
        end_xyz: tuple[float, float, float],
    ) -> int:
        dx = end_xyz[0] - start_xyz[0]
        dy = end_xyz[1] - start_xyz[1]
        dz = end_xyz[2] - start_xyz[2]
        length = math.sqrt(dx * dx + dy * dy + dz * dz)
        p = self.point(*start_xyz)
        d = self.direction(dx / length, dy / length, dz / length)
        vec = self.add(f"VECTOR('',#{d},1.)")
        line = self.add(f"LINE('',#{p},#{vec})")
        return self.add(f"EDGE_CURVE('',#{v_start},#{v_end},#{line},.T.)")

    def circle_edge(
        self,
        v_seam: int,
        center: tuple[float, float, float],
        radius: float,
    ) -> int:
        ax = self.axis2(center, (0.0, 0.0, 1.0), (1.0, 0.0, 0.0))
        circ = self.add(f"CIRCLE('',#{ax},{_fmt(radius)})")
        return self.add(f"EDGE_CURVE('',#{v_seam},#{v_seam},#{circ},.T.)")

    def oriented(self, edge: int, same_sense: bool) -> int:
        flag = ".T." if same_sense else ".F."
        return self.add(f"ORIENTED_EDGE('',*,*,#{edge},{flag})")

    def loop_bound(self, oriented_edges: Sequence[int], outer: bool = True) -> int:
        refs = ",".join(f"#{e}" for e in oriented_edges)
        loop = self.add(f"EDGE_LOOP('',({refs}))")
        kind = "FACE_OUTER_BOUND" if outer else "FACE_BOUND"
        return self.add(f"{kind}('',#{loop},.T.)")

    def plane_face(
        self,
        origin: tuple[float, float, float],
        normal: tuple[float, float, float],
        ref: tuple[float, float, float],
        bounds: Sequence[int],
    ) -> int:
        plane = self.add(f"PLANE('',#{self.axis2(origin, normal, ref)})")
        brefs = ",".join(f"#{b}" for b in bounds)
        return self.add(f"ADVANCED_FACE('',({brefs}),#{plane},.T.)")

    def render(self, name: str, solid_id: int, ctx_id: int, world_ax: int) -> bytes:
        safe_name = _name_text(name)
        header = [
            "ISO-10303-21;",
            "HEADER;",
            "FILE_DESCRIPTION(('Lightspeed Parametric STEP Solid'),'2;1');",
            f"FILE_NAME('{safe_name}.step','2026-12-20T00:00:00',('Lightspeed'),('Lightspeed Metal Limited'),'lightspeed-step-builder','lightspeed-step-builder','');",
            "FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));",
            "ENDSEC;",
            "DATA;",
        ]
        # Attach product/shape wrapper referencing solid_id and ctx_id.
        app_ctx = self.add(
            "APPLICATION_CONTEXT('core data for automotive mechanical design processes')"
        )
        self.add(
            f"APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app_ctx})"
        )
        p_ctx = self.add(f"PRODUCT_CONTEXT('',#{app_ctx},'mechanical')")
        prod = self.add(f"PRODUCT('{safe_name}','{safe_name}','',(#{p_ctx}))")
        pdf = self.add(f"PRODUCT_DEFINITION_FORMATION('','',#{prod})")
        pd_ctx = self.add(f"PRODUCT_DEFINITION_CONTEXT('part definition',#{app_ctx},'design')")
        pd = self.add(f"PRODUCT_DEFINITION('design','',#{pdf},#{pd_ctx})")
        pds = self.add(f"PRODUCT_DEFINITION_SHAPE('','',#{pd})")
        rep = self.add(
            f"ADVANCED_BREP_SHAPE_REPRESENTATION('',(#{world_ax},#{solid_id}),#{ctx_id})"
        )
        self.add(f"SHAPE_DEFINITION_REPRESENTATION(#{pds},#{rep})")
        self.add(f"PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{prod}))")

        lines = header + self._lines + ["ENDSEC;", "END-ISO-10303-21;", ""]
        return "\n".join(lines).encode("ascii")


def build_box_with_holes_step(spec: BoxPartSpec) -> bytes:
    """Generates a closed, exact ISO 10303-21 STEP B-rep solid for `spec`."""
    spec.validate()
    w = _StepWriter()

    world_ax = w.axis2((0.0, 0.0, 0.0), (0.0, 0.0, 1.0), (1.0, 0.0, 0.0))

    # Millimetre unit & geometric representation context.
    len_unit = w.add("( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )")
    ang_unit = w.add("( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) )")
    sol_unit = w.add("( NAMED_UNIT(*) SI_UNIT($,.STERADIAN.) SOLID_ANGLE_UNIT() )")
    uncert = w.add(
        f"UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-07),#{len_unit},'distance_accuracy_value','confusion accuracy')"
    )
    ctx_id = w.add(
        f"( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{uncert})) "
        f"GLOBAL_UNIT_ASSIGNED_CONTEXT((#{len_unit},#{ang_unit},#{sol_unit})) "
        f"REPRESENTATION_CONTEXT('Context #1','3D Context with UNIT and UNCERTAINTY') )"
    )

    hx = spec.size_x_mm / 2.0
    hy = spec.size_y_mm / 2.0
    hz = spec.size_z_mm / 2.0

    # 8 corner vertices of the box.
    p000 = (-hx, -hy, -hz)
    p100 = (hx, -hy, -hz)
    p110 = (hx, hy, -hz)
    p010 = (-hx, hy, -hz)
    p001 = (-hx, -hy, hz)
    p101 = (hx, -hy, hz)
    p111 = (hx, hy, hz)
    p011 = (-hx, hy, hz)

    v000 = w.vertex(*p000)
    v100 = w.vertex(*p100)
    v110 = w.vertex(*p110)
    v010 = w.vertex(*p010)
    v001 = w.vertex(*p001)
    v101 = w.vertex(*p101)
    v111 = w.vertex(*p111)
    v011 = w.vertex(*p011)

    # 12 box edges.
    e_b0 = w.line_edge(v000, v100, p000, p100)
    e_b1 = w.line_edge(v100, v110, p100, p110)
    e_b2 = w.line_edge(v110, v010, p110, p010)
    e_b3 = w.line_edge(v010, v000, p010, p000)

    e_t0 = w.line_edge(v001, v101, p001, p101)
    e_t1 = w.line_edge(v101, v111, p101, p111)
    e_t2 = w.line_edge(v111, v011, p111, p011)
    e_t3 = w.line_edge(v011, v001, p011, p001)

    e_v00 = w.line_edge(v000, v001, p000, p001)
    e_v10 = w.line_edge(v100, v101, p100, p101)
    e_v11 = w.line_edge(v110, v111, p110, p111)
    e_v01 = w.line_edge(v010, v011, p010, p011)

    top_bounds = [
        w.loop_bound(
            [w.oriented(e_t0, True), w.oriented(e_t1, True), w.oriented(e_t2, True), w.oriented(e_t3, True)],
            outer=True,
        )
    ]
    bot_bounds = [
        w.loop_bound(
            [w.oriented(e_b3, False), w.oriented(e_b2, False), w.oriented(e_b1, False), w.oriented(e_b0, False)],
            outer=True,
        )
    ]

    faces: list[int] = []

    # Build cylindrical holes (through and blind).
    hole_faces: list[int] = []
    for hole in spec.holes:
        r = hole.diameter_mm / 2.0
        depth = hole.effective_depth(spec.size_z_mm)
        z_top = hz
        z_bot = -hz if hole.through else (hz - depth)

        pt_top = (hole.x_mm + r, hole.y_mm, z_top)
        pt_bot = (hole.x_mm + r, hole.y_mm, z_bot)
        vt = w.vertex(*pt_top)
        vb = w.vertex(*pt_bot)

        c_top = w.circle_edge(vt, (hole.x_mm, hole.y_mm, z_top), r)
        c_bot = w.circle_edge(vb, (hole.x_mm, hole.y_mm, z_bot), r)
        e_seam = w.line_edge(vb, vt, pt_bot, pt_top)

        # Top face inner hole bound (CW when looking down from +Z).
        top_bounds.append(w.loop_bound([w.oriented(c_top, False)], outer=False))

        if hole.through:
            # Bottom face inner hole bound (CW when looking from -Z == CCW around +Z).
            bot_bounds.append(w.loop_bound([w.oriented(c_bot, True)], outer=False))
        else:
            # Flat blind hole floor (outward normal +Z, outer loop CCW around +Z).
            floor_bound = w.loop_bound([w.oriented(c_bot, True)], outer=True)
            hole_faces.append(
                w.plane_face(
                    (hole.x_mm, hole.y_mm, z_bot),
                    (0.0, 0.0, 1.0),
                    (1.0, 0.0, 0.0),
                    [floor_bound],
                )
            )

        # Internal cylindrical bore surface (same_sense = .F. -> normal points inward).
        cyl_ax = w.axis2((hole.x_mm, hole.y_mm, z_bot), (0.0, 0.0, 1.0), (1.0, 0.0, 0.0))
        cyl_surf = w.add(f"CYLINDRICAL_SURFACE('',#{cyl_ax},{_fmt(r)})")
        cyl_bound = w.loop_bound(
            [
                w.oriented(c_top, True),
                w.oriented(e_seam, False),
                w.oriented(c_bot, False),
                w.oriented(e_seam, True),
            ],
            outer=True,
        )
        hole_faces.append(w.add(f"ADVANCED_FACE('',(#{cyl_bound}),#{cyl_surf},.F.)"))

    # Assemble all 6 box faces + hole faces.
    faces.append(w.plane_face((0.0, 0.0, hz), (0.0, 0.0, 1.0), (1.0, 0.0, 0.0), top_bounds))
    faces.append(w.plane_face((0.0, 0.0, -hz), (0.0, 0.0, -1.0), (1.0, 0.0, 0.0), bot_bounds))
    faces.append(
        w.plane_face(
            (0.0, -hy, 0.0),
            (0.0, -1.0, 0.0),
            (1.0, 0.0, 0.0),
            [
                w.loop_bound(
                    [w.oriented(e_b0, True), w.oriented(e_v10, True), w.oriented(e_t0, False), w.oriented(e_v00, False)],
                    outer=True,
                )
            ],
        )
    )
    faces.append(
        w.plane_face(
            (hx, 0.0, 0.0),
            (1.0, 0.0, 0.0),
            (0.0, 1.0, 0.0),
            [
                w.loop_bound(
                    [w.oriented(e_b1, True), w.oriented(e_v11, True), w.oriented(e_t1, False), w.oriented(e_v10, False)],
                    outer=True,
                )
            ],
        )
    )
    faces.append(
        w.plane_face(
            (0.0, hy, 0.0),
            (0.0, 1.0, 0.0),
            (-1.0, 0.0, 0.0),
            [
                w.loop_bound(
                    [w.oriented(e_b2, True), w.oriented(e_v01, True), w.oriented(e_t2, False), w.oriented(e_v11, False)],
                    outer=True,
                )
            ],
        )
    )
    faces.append(
        w.plane_face(
            (-hx, 0.0, 0.0),
            (-1.0, 0.0, 0.0),
            (0.0, -1.0, 0.0),
            [
                w.loop_bound(
                    [w.oriented(e_b3, True), w.oriented(e_v00, True), w.oriented(e_t3, False), w.oriented(e_v01, False)],
                    outer=True,
                )
            ],
        )
    )
    faces.extend(hole_faces)

    frefs = ",".join(f"#{f}" for f in faces)
    shell = w.add(f"CLOSED_SHELL('',({frefs}))")
    solid = w.add(f"MANIFOLD_SOLID_BREP('',#{shell})")
    return w.render(spec.name, solid, ctx_id, world_ax)
