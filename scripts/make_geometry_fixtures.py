#!/usr/bin/env python3
"""Writes the STEP test parts in crates/harness-geometry/tests/fixtures.

Run once by hand with CadQuery 2.7.0 (OCCT 7.8.1); the outputs are committed so
the test suite needs no CAD kernel. Expected values in the tests come from hand
maths, not from this script.
"""
import math
import pathlib
import sys

import cadquery as cq
from OCP.Interface import Interface_Static
from OCP.STEPControl import STEPControl_AsIs, STEPControl_Writer

OUT = pathlib.Path(__file__).resolve().parent.parent / "crates/harness-geometry/tests/fixtures"


def side_slotted(*slots, at=0.0, pilot=0.0):
    """A 50 x 50 x 30 mm block drilled from the top with a pointed 10 mm hole, `at` mm out in Y, that
    breaks into a 12 mm bore along X, with slots (y from, y to, z from, z to) the length of the block,
    and a `pilot` mm hole in line with the drill, 4 mm up from the bottom face."""
    part = (
        cq.Workplane("XY")
        .box(50, 50, 30)
        .cut(
            cq.Workplane("XY", origin=(0, at, 0 if at == 0 else -2))
            .circle(5)
            .extrude(15 if at == 0 else 17)
            .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, at, 0 if at == 0 else -2), cq.Vector(0, 0, -1)))
        )
        .cut(cq.Workplane("YZ").workplane(offset=-30).center(0, -8).circle(6).extrude(60))
    )
    for y0, y1, z0, z1 in slots:
        part = part.cut(cq.Workplane("XY").box(60, y1 - y0, z1 - z0).translate((0, (y0 + y1) / 2, (z0 + z1) / 2)))
    if pilot:
        part = part.cut(cq.Workplane("XY", origin=(0, at, -15)).circle(pilot / 2).extrude(4))
    return part

PARTS = {
    # 40 x 30 x 20 mm block.
    "block": cq.Workplane("XY").box(40, 30, 20),
    # 100 x 60 x 10 mm plate with a 20 mm through hole at its centre.
    "plate_with_hole": cq.Workplane("XY").box(100, 60, 10).faces(">Z").workplane().hole(20),
    # 30 mm diameter cylinder, 50 mm tall.
    "cylinder": cq.Workplane("XY").circle(15).extrude(50),
    # L-shaped bracket: 60 x 40 footprint, 8 mm legs, 50 mm upright, 25 mm wide.
    "l_bracket": cq.Workplane("XZ")
    .polyline([(0, 0), (60, 0), (60, 8), (8, 8), (8, 50), (0, 50)])
    .close()
    .extrude(-25),
    # 50 x 50 x 30 mm block with a 10 mm hole, 15 mm deep, flat bottom.
    "blind_hole": cq.Workplane("XY")
    .box(50, 50, 30)
    .faces(">Z")
    .workplane()
    .hole(10, 15),
    "two_blind_holes": cq.Workplane("XY")
    .box(50, 50, 30)
    .faces(">Z")
    .workplane()
    .hole(10, 10)
    .faces("<Z")
    .workplane()
    .hole(10, 10),
    # 30 x 20 x 10 mm base with a 2 mm thick, 5 mm wide fin standing 40 mm on it.
    "fin": cq.Workplane("XY")
    .box(30, 20, 10, centered=(True, True, False))
    .faces(">Z")
    .workplane()
    .rect(2, 5)
    .extrude(40),
    # The same base with a 1 mm thick wall, 20 mm wide, standing 20 mm on it.
    "thin_wall": cq.Workplane("XY")
    .box(30, 20, 10, centered=(True, True, False))
    .faces(">Z")
    .workplane()
    .rect(1, 20)
    .extrude(20),
    # 40 x 40 x 11 mm block with a 30 x 30 mm pocket 10 deep from below: a 1 mm floor on top.
    "thin_floor": cq.Workplane("XY")
    .box(40, 40, 11, centered=(True, True, False))
    .faces("<Z")
    .workplane()
    .rect(30, 30)
    .cutBlind(-10),
    # 60 x 30 x 8 mm base, a 60 x 8 x 50 mm upright at one end and a 2 mm triangular
    # gusset with 40 mm legs between them.
    "gusset": cq.Workplane("XY")
    .box(60, 30, 8, centered=(False, True, False))
    .union(cq.Workplane("XY").box(8, 30, 50, centered=(False, True, False)))
    .union(
        cq.Workplane("XZ")
        .polyline([(8, 8), (48, 8), (8, 48)])
        .close()
        .extrude(1, both=True)
    ),
    # 40 x 40 x 10 mm plate with four 8 mm holes, 8 mm deep: 2 mm floors under them.
    "blind_hole_floors": cq.Workplane("XY")
    .box(40, 40, 10, centered=(True, True, False))
    .faces(">Z")
    .workplane()
    .rarray(20, 20, 2, 2)
    .hole(8, 8),
    # A 2 x 5 mm fin, 40 mm tall, turned 30 degrees on a 30 mm round base 10 mm thick.
    "round_fin": cq.Workplane("XY")
    .circle(15)
    .extrude(10)
    .union(
        cq.Workplane("XY", origin=(0, 0, 10))
        .transformed(rotate=(0, 0, 30))
        .rect(2, 5)
        .extrude(40)
    ),
    # 90 x 90 x 12 mm block with an 80 x 80 pocket 10 deep, leaving a 2 mm floor
    # with a 1 mm wide groove 0.8 mm deep across it.
    "grooved_floor": cq.Workplane("XY")
    .box(90, 90, 12, centered=(True, True, False))
    .faces(">Z")
    .workplane()
    .rect(80, 80)
    .cutBlind(-10)
    .cut(cq.Workplane("XY").box(1, 80, 0.8, centered=(True, True, False)).translate((0, 0, 1.2))),
    # 50 x 50 x 20 mm block with 20 mm pockets 8 deep from the top and 10 deep from the
    # bottom, leaving a round 2 mm web 10 mm above the base.
    "round_web": cq.Workplane("XY")
    .box(50, 50, 20, centered=(True, True, False))
    .faces(">Z")
    .workplane()
    .hole(20, 8)
    .faces("<Z")
    .workplane()
    .hole(20, 10),
    # 40 x 30 x 20 mm block with a Ø6 hole countersunk Ø12 x 90° at both ends.
    "double_countersink": cq.Workplane("XY")
    .box(40, 30, 20)
    .faces(">Z")
    .workplane()
    .cskHole(6, 12, 90)
    .faces("<Z")
    .workplane()
    .cskHole(6, 12, 90),
    # The same block with the Ø6 hole countersunk Ø12 x 90° at the top and Ø13 x 98.8° at the
    # bottom, both 3 mm deep.
    "unequal_countersinks": cq.Workplane("XY")
    .box(40, 30, 20)
    .faces(">Z")
    .workplane()
    .cskHole(6, 12, 90)
    .faces("<Z")
    .workplane()
    .cskHole(6, 13, 98.8),
    # 60 x 40 x 20 mm block: a counterbore at the top of one Ø6 hole; a counterbore at each
    # end of another; a countersunk Ø6 hole; a Ø4 hole under a Ø8 and a Ø12 step.
    "recessed_holes": cq.Workplane("XY")
    .box(60, 40, 20)
    .faces(">Z")
    .workplane()
    .pushPoints([(-15, 0)])
    .cboreHole(6, 12, 3)
    .faces("<Z")
    .workplane()
    .pushPoints([(15, 0)])
    .cboreHole(6, 12, 3)
    .cut(cq.Workplane("XY", origin=(15, 0, 7)).circle(6).extrude(3))
    .faces(">Z")
    .workplane()
    .pushPoints([(0, 10)])
    .cskHole(6, 12, 90)
    .faces(">Z")
    .workplane()
    .pushPoints([(0, -10)])
    .cboreHole(4, 8, 4)
    .faces(">Z")
    .workplane()
    .pushPoints([(0, -10)])
    .cboreHole(4, 12, 2),
    # 50 x 50 x 30 mm block with a 10 mm hole drilled 15 mm deep to its full diameter,
    # ending in a 118 degree drill point.
    "drilled_blind_hole": cq.Workplane("XY")
    .box(50, 50, 30)
    .cut(
        cq.Workplane("XY", origin=(0, 0, 0))
        .circle(5)
        .extrude(15)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    ),
    # Two 50 x 50 x 10 mm plates, two solids touching at z = 10, each with a 10 mm through
    # hole on one axis.
    "stacked_plates": cq.Workplane("XY").newObject(
        [
            cq.Workplane("XY", origin=(0, 0, z)).box(50, 50, 10, centered=(True, True, False)).faces(">Z").workplane().hole(10).val()
            for z in (0, 10)
        ]
    ),
    # The two plates above and a third solid, a 10 mm pin standing 20 mm up from the joint
    # through the upper plate's hole.
    "pinned_plates": cq.Workplane("XY").newObject(
        [
            *(
                cq.Workplane("XY", origin=(0, 0, z)).box(50, 50, 10, centered=(True, True, False)).faces(">Z").workplane().hole(10).val()
                for z in (0, 10)
            ),
            cq.Workplane("XY", origin=(0, 0, 10)).circle(5).extrude(20).val(),
        ]
    ),
    # 50 x 50 x 30 mm block split by a 10 mm gap (x from -25 to 15, z from -5 to 5) into two
    # walls, with one 10 mm axis through both: a hole through the top wall, and below the gap
    # a hole drilled 5 mm into the bottom wall ending in a 118 degree drill point.
    "through_over_drilled": cq.Workplane("XY")
    .box(50, 50, 30)
    .cut(cq.Workplane("XY").box(40, 50, 10).translate((-5, 0, 0)))
    .cut(cq.Workplane("XY", origin=(0, 0, 5)).circle(5).extrude(10))
    .cut(
        cq.Workplane("XY", origin=(0, 0, -10))
        .circle(5)
        .extrude(5)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, -10), cq.Vector(0, 0, -1)))
    ),
    # 50 x 50 x 30 mm block whose underside slopes (z = -5 + 0.3 x), with a 10 mm hole from the
    # top drilled 18 mm to its full diameter; its drill point breaks out through the slope.
    "drill_point_breakout": cq.Workplane("XY")
    .box(50, 50, 30)
    .cut(
        cq.Workplane("XZ")
        .polyline([(-30, -5 - 0.3 * 30), (30, -5 + 0.3 * 30), (30, -20), (-30, -20)])
        .close()
        .extrude(30, both=True)
    )
    .cut(
        cq.Workplane("XY", origin=(0, 0, -3))
        .circle(5)
        .extrude(18)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, -3), cq.Vector(0, 0, -1)))
    ),
    # 50 x 50 x 30 mm block with a 10 mm hole drilled 15 mm from the top to a 118 degree point,
    # and an edge relief milled in from the +X side under the hole's shoulder that takes half the
    # point away, so the hole breaks out sideways.
    "drill_point_relief": cq.Workplane("XY")
    .box(50, 50, 30)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XY", origin=(15, 0, -10)).box(30, 60, 20)),
    # 50 x 50 x 21 mm block with a 10 mm hole drilled 15 mm from the top to a 118 degree point that
    # breaks into an R4 half-round cove running across the underside.
    "drill_point_cove": cq.Workplane("XY")
    .box(50, 50, 21, centered=(True, True, False))
    .translate((0, 0, -6))
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -6)).circle(4).extrude(60)),
    # The same block with the point breaking into an R3 cove whose centre is 2.12 mm above the
    # underside, so it covers three quarters of a turn: still open to the underside.
    "drill_point_deep_cove": cq.Workplane("XY")
    .box(50, 50, 21, centered=(True, True, False))
    .translate((0, 0, -6))
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -6 + 3 * math.cos(math.pi / 4))).circle(3).extrude(60)),
    # The deep-cove block with its underside edges along X bevelled 15 mm, so the cove's lips on
    # the underside are shorter than the cove: still open to the underside.
    "drill_point_tapered_cove": cq.Workplane("XY")
    .box(50, 50, 21, centered=(True, True, False))
    .translate((0, 0, -6))
    .edges("|X and <Z")
    .chamfer(15)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -6 + 3 * math.cos(math.pi / 4))).circle(3).extrude(60)),
    # The same block with the cove's place taken by a 4 mm hole drilled across through the point:
    # the point stays closed, the hole blind.
    "drill_point_crossed": cq.Workplane("XY")
    .box(50, 50, 21, centered=(True, True, False))
    .translate((0, 0, -6))
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -2)).circle(2).extrude(60)),
    # A 24 mm shaft 60 mm long along X with a flat milled 2 mm deep on top, and a 10 mm hole
    # drilled from the flat 20 mm to a 118 degree point that breaks out through the round underside.
    "drill_point_shaft": cq.Workplane("YZ", origin=(-30, 0, 0))
    .circle(12)
    .extrude(60)
    .cut(cq.Workplane("XY", origin=(0, 0, 10)).box(70, 30, 5, centered=(True, True, False)))
    .cut(
        cq.Workplane("XY", origin=(0, 0, -10))
        .circle(5)
        .extrude(25)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, -10), cq.Vector(0, 0, -1)))
    ),
    # A 30 mm round shaft 40 mm long with a 10 mm hole drilled 15 mm along its axis from the top to a
    # 118 degree point, and a 3 mm hole drilled right across the shaft through the point: the point
    # stays closed, the hole blind, though the cross hole's ends are saddles on the round outside.
    "drill_point_shaft_crossed": cq.Workplane("XY", origin=(0, 0, -25))
    .circle(15)
    .extrude(40)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("YZ", origin=(-20, 0, -1.6)).circle(1.5).extrude(40)),
    # A 60 x 50 x 30 mm block with the same drilled point crossed by a 3 mm hole along X, whose two
    # ends come out on 45 degree bevels along the bottom edges.
    "drill_point_bevel_crossed": cq.Workplane("XY")
    .box(60, 50, 30)
    .edges("|Y and <Z")
    .chamfer(25)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("YZ", origin=(-35, 0, -1.6)).circle(1.5).extrude(70)),
    # A 60 x 40 x 30 mm block with two such holes 30 mm apart whose points are joined by a 3 mm
    # passage inside the block: both points stay closed, both holes blind.
    "drill_points_joined": cq.Workplane("XY")
    .box(60, 40, 30)
    .cut(
        cq.Workplane("XY")
        .pushPoints([(-15, 0), (15, 0)])
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(-15, 0, 0), cq.Vector(0, 0, -1)))
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(15, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("YZ", origin=(-15, 0, -1.6)).circle(1.5).extrude(30)),
    # A 50 x 50 x 25 mm block with the same drilled point crossed by a 6 mm bore along Y with a
    # 2 mm keyway along its underside: the keyed bore still closes the point, the hole blind.
    "drill_point_keyed_crossed": cq.Workplane("XY")
    .box(50, 50, 25, centered=(True, True, False))
    .translate((0, 0, -10))
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -3.2)).circle(3).extrude(60))
    .cut(cq.Workplane("XY", origin=(0, 0, -5.2)).box(2, 60, 4)),
    # The keyed block with its keyway stopping 5 mm past the point and a 1 mm keyway in line with
    # it from 12 mm past the point out the far end: the bore still closes the point.
    "drill_point_two_keyed_crossed": cq.Workplane("XY")
    .box(50, 50, 25, centered=(True, True, False))
    .translate((0, 0, -10))
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -3.2)).circle(3).extrude(60))
    .cut(cq.Workplane("XY", origin=(0, -12.5, -5.2)).box(2, 35, 4))
    .cut(cq.Workplane("XY", origin=(0, 21, -5.2)).box(1, 18, 4)),
    # The keyed block with its underside edges along X bevelled 12 mm, so the bore comes out on
    # slopes, and the keyway ending at a slant across the point, its one side stopping 8 mm short
    # of the point and the other 8 mm past it: the bore still closes the point.
    "drill_point_slant_keyed_crossed": cq.Workplane("XY")
    .box(50, 50, 25, centered=(True, True, False))
    .translate((0, 0, -10))
    .edges("|X and <Z")
    .chamfer(12)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -3.2)).circle(3).extrude(60))
    .cut(cq.Workplane("XY", origin=(0, 0, -7.2)).polyline([(-1, -30), (1, -30), (1, 8), (-1, -8)]).close().extrude(4)),
    # The keyed block with a 2 mm keyway along each side of the bore instead, so its wall comes in
    # two pieces joined only through the keyways: the bore still closes the point.
    "drill_point_side_keyed_crossed": cq.Workplane("XY")
    .box(50, 50, 25, centered=(True, True, False))
    .translate((0, 0, -10))
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -3.2)).circle(3).extrude(60))
    .cut(cq.Workplane("XY", origin=(3.2, 0, -3.2)).box(2, 60, 2))
    .cut(cq.Workplane("XY", origin=(-3.2, 0, -3.2)).box(2, 60, 2)),
    # A 50 x 50 x 35 mm block with the same drilled point crossed by a 12 mm bore along Y with a
    # 3 mm keyway along each side and one along its underside: the bore still closes the point.
    "drill_point_three_keyed_crossed": cq.Workplane("XY")
    .box(50, 50, 35, centered=(True, True, False))
    .translate((0, 0, -20))
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("XZ", origin=(0, 30, -6.2)).circle(6).extrude(60))
    .cut(cq.Workplane("XY", origin=(6.2, 0, -6.2)).box(3, 60, 3))
    .cut(cq.Workplane("XY", origin=(-6.2, 0, -6.2)).box(3, 60, 3))
    .cut(cq.Workplane("XY", origin=(0, 0, -12.2)).box(3, 60, 3)),
    # A 50 x 50 x 30 mm block drilled 10 mm to a 15 mm depth with a 118 degree point, which
    # breaks 1 mm into a 12 mm bore along X below it, and a 4 mm slot along the bore swallowing its
    # opening on one side, milled down from the top: the hole would come out of the bore's
    # underside, which is whole, so the bore still closes the point.
    # A 50 x 50 x 30 mm block with one long side cut back at 60 degrees, a 12 mm cove along it
    # whose axis is 4 mm behind the slope, and a 4 mm hole drilled 2 mm off the cove's axis, its
    # point breaking into the cove: straight down from the cove's axis is wall, but the hole's
    # own line comes out through the slope, so it is through.
    "drill_point_offset_cove": cq.Workplane("YZ")
    .polyline([(-25, -15), (10 - 2 / math.sqrt(3), -15), (25, 15 * math.sqrt(3) - 13), (25, 15), (-25, 15)])
    .close()
    .extrude(25, both=True)
    .cut(cq.Workplane("YZ").workplane(offset=-30).center(10, -5).circle(6).extrude(60))
    .cut(
        cq.Workplane("XY", origin=(0, 12, 1.1))
        .circle(2)
        .extrude(14)
        .union(cq.Solid.makeCone(2, 0, 2 / math.tan(math.radians(59)), cq.Vector(0, 12, 1.1), cq.Vector(0, 0, -1)))
    ),
    # The block with the slot milled down the bore's side at its widest, 2 to 6 mm out, and the
    # hole drilled 6.5 mm out on the other side, so only its point's flank breaks into the bore's
    # whole side: the hole would not come out of the slot, so the bore closes the point.
    "drill_point_flank_slotted": side_slotted((2, 6, -14, 15), at=-6.5),
    "drill_point_top_slot_crossed": side_slotted((5.5, 9.5, -12, 15)),
    # The same with the slot closed, cut only across the bore's side.
    "drill_point_side_slot_crossed": side_slotted((4.5, 8.5, -13.75, -2.25)),
    # The same with a closed 8 mm slot on each side of the bore.
    "drill_point_two_side_slots_crossed": side_slotted((4.5, 8.5, -12, -4), (-8.5, -4.5, -12, -4)),
    # The block with a closed 10 mm slot under the bore, swallowing its underside, and 0.5 mm of
    # solid below the slot: across the bore from the point the hole meets the slot's floor.
    "drill_point_under_slot_crossed": side_slotted((-5, 5, -14.5, -11.5)),
    "drill_point_under_slot_piloted": side_slotted((-5, 5, -14.5, -11.5), pilot=3),
    "drill_point_side_pocket_piloted": side_slotted((-30, 5, -14.5, -11.5), pilot=6),
    # A 60 x 50 x 30 mm block with the same drilled point crossed by a 3 mm hole along X, slit
    # 0.5 mm wide from the hole down through the underside: the slit hole still closes the point.
    "drill_point_slit_crossed": cq.Workplane("XY")
    .box(60, 50, 30)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("YZ", origin=(-35, 0, -1.6)).circle(1.5).extrude(70))
    .cut(cq.Workplane("XY", origin=(0, 0, -8.3)).box(70, 0.5, 13.4)),
    # The bevel-ended block again, with a 4 x 2 mm relief 0.4 mm deep milled into the 3 mm
    # hole's underside away from the point: the hole still closes the point.
    "drill_point_relieved_crossed": cq.Workplane("XY")
    .box(60, 50, 30)
    .edges("|Y and <Z")
    .chamfer(25)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("YZ", origin=(-35, 0, -1.6)).circle(1.5).extrude(70))
    .cut(cq.Workplane("XY", origin=(12, 0, -3.1)).box(4, 2, 0.4)),
    # The bevel-ended block again, with two 10.5 x 2 mm reliefs 0.4 mm deep milled into the 3 mm
    # hole's underside either side of the point: the hole still closes the point.
    "drill_point_two_reliefs_crossed": cq.Workplane("XY")
    .box(60, 50, 30)
    .edges("|Y and <Z")
    .chamfer(25)
    .cut(
        cq.Workplane("XY")
        .circle(5)
        .extrude(16)
        .union(cq.Solid.makeCone(5, 0, 5 / math.tan(math.radians(59)), cq.Vector(0, 0, 0), cq.Vector(0, 0, -1)))
    )
    .cut(cq.Workplane("YZ", origin=(-35, 0, -1.6)).circle(1.5).extrude(70))
    .cut(cq.Workplane("XY", origin=(10.75, 0, -3.1)).box(10.5, 2, 0.4))
    .cut(cq.Workplane("XY", origin=(-10.75, 0, -3.1)).box(10.5, 2, 0.4)),
    # 50 mm cube with a 14 mm through hole along X and an 8 mm one along Y crossing it at the
    # centre: the 8 mm hole is cut in two by the bigger one.
    "crossing_bores_unequal": cq.Workplane("XY")
    .box(50, 50, 50)
    .cut(cq.Workplane("YZ", origin=(-30, 0, 0)).circle(7).extrude(60))
    .cut(cq.Workplane("XZ", origin=(0, 30, 0)).circle(4).extrude(60)),
    # 50 mm cube with 10 mm through holes along X and Y and an 8 mm one along Z, all crossing
    # at the centre: each hole is cut in two by the others.
    "crossing_bores_three": cq.Workplane("XY")
    .box(50, 50, 50)
    .cut(cq.Workplane("YZ", origin=(-30, 0, 0)).circle(5).extrude(60))
    .cut(cq.Workplane("XZ", origin=(0, 30, 0)).circle(5).extrude(60))
    .cut(cq.Workplane("XY", origin=(0, 0, -30)).circle(4).extrude(60)),
    # 50 mm cube with a 10 mm through hole along X, 4 mm off the centre in Y, and a 4 mm hole
    # drilled 24 mm flat-bottomed from the top and one from the bottom, each breaking into the side
    # of the cross hole: material still lies between their floors, so neither runs through.
    "blind_holes_offset_cross": cq.Workplane("XY")
    .box(50, 50, 50)
    .cut(cq.Workplane("YZ", origin=(-30, 4, 0)).circle(5).extrude(60))
    .cut(cq.Workplane("XY", origin=(0, 0, 1)).circle(2).extrude(30))
    .cut(cq.Workplane("XY", origin=(0, 0, -31)).circle(2).extrude(30)),
}


def write_solids(part, path):
    """Several solids as one shape: CadQuery writes them as an assembly, which the reader refuses."""
    writer = STEPControl_Writer()
    Interface_Static.SetIVal_s("write.step.assembly", 0)
    Interface_Static.SetCVal_s("write.step.unit", "MM")
    writer.Transfer(cq.Compound.makeCompound(part.vals()).wrapped, STEPControl_AsIs)
    writer.Write(str(path))


# Parts only the feature reader's tests read: written without the 2D curves of their edges on
# each face, which the reader does not use and which make up half of a STEP file, and with no STL.
LEAN = {
    "drill_point_cove", "drill_point_deep_cove", "drill_point_tapered_cove", "drill_point_crossed",
    "drill_point_shaft_crossed", "drill_point_bevel_crossed", "drill_points_joined",
    "drill_point_keyed_crossed", "drill_point_two_keyed_crossed", "drill_point_side_keyed_crossed",
    "drill_point_three_keyed_crossed", "drill_point_slant_keyed_crossed", "drill_point_slit_crossed",
    "drill_point_relieved_crossed", "drill_point_two_reliefs_crossed", "drill_point_top_slot_crossed",
    "drill_point_side_slot_crossed", "drill_point_two_side_slots_crossed", "drill_point_offset_cove",
    "drill_point_flank_slotted", "drill_point_under_slot_crossed", "drill_point_under_slot_piloted",
    "drill_point_side_pocket_piloted",
}


def write_lean(part, path):
    writer = STEPControl_Writer()
    Interface_Static.SetIVal_s("write.surfacecurve.mode", 0)
    Interface_Static.SetCVal_s("write.step.unit", "MM")
    writer.Transfer(part.val().wrapped, STEPControl_AsIs)
    writer.Write(str(path))
    Interface_Static.SetIVal_s("write.surfacecurve.mode", 1)


def main(names):
    """Writes the parts named, or every part."""
    unknown = sorted(set(names) - set(PARTS))
    if unknown:
        sys.exit(f"no part named {', '.join(unknown)}; name parts of PARTS, or none to write every part")
    OUT.mkdir(parents=True, exist_ok=True)
    for name, part in PARTS.items():
        if names and name not in names:
            continue
        if name in LEAN:
            write_lean(part, OUT / f"{name}.step")
        elif len(part.vals()) > 1:
            write_solids(part, OUT / f"{name}.step")
        else:
            cq.exporters.export(part, str(OUT / f"{name}.step"))
        if name not in LEAN:
            cq.exporters.export(part, str(OUT / f"{name}.stl"), tolerance=0.01, angularTolerance=0.05)
        print(name, part.val().Volume(), part.val().Area())


if __name__ == "__main__":
    main(sys.argv[1:])
