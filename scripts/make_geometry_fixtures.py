#!/usr/bin/env python3
"""Writes the STEP test parts in crates/harness-geometry/tests/fixtures.

Run once by hand with CadQuery 2.7.0 (OCCT 7.8.1); the outputs are committed so
the test suite needs no CAD kernel. Expected values in the tests come from hand
maths, not from this script.
"""
import pathlib

import cadquery as cq

OUT = pathlib.Path(__file__).resolve().parent.parent / "crates/harness-geometry/tests/fixtures"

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
}


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for name, part in PARTS.items():
        cq.exporters.export(part, str(OUT / f"{name}.step"))
        cq.exporters.export(part, str(OUT / f"{name}.stl"), tolerance=0.01, angularTolerance=0.05)
        print(name, part.val().Volume(), part.val().Area())


if __name__ == "__main__":
    main()
