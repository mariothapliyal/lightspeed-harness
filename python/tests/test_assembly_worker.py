"""The assembly worker against real geometry. Needs build123d, so it is
skipped where that is not installed. Run it with an interpreter that has it:

    /path/to/venv/bin/python -m unittest tests.test_assembly_worker -v
"""

import json
import math
import pathlib
import sys
import tempfile
import types
import unittest
from unittest import mock

try:
    import build123d
    from build123d import Box, Compound, Cylinder, Location, Pos, export_step
except ImportError:  # pragma: no cover - the usual case in CI
    build123d = None

from .worker_loader import load_worker

worker = load_worker("assembly_worker")

IDENTITY = [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0]]
PITCH = [(-40, -20), (-40, 20), (40, -20), (40, 20)]


def moved(x, y, z):
    return [[1, 0, 0, x], [0, 1, 0, y], [0, 0, 1, z]]


@unittest.skipUnless(build123d, "build123d is not installed")
class AssemblyWorkerTest(unittest.TestCase):
    def setUp(self):
        self._folder = tempfile.TemporaryDirectory()
        self.work = pathlib.Path(self._folder.name)
        (self.work / "parts").mkdir()
        (self.work / "out").mkdir()
        # A 12 mm base with four 4.2 mm holes 10 mm deep from the top, and a 10 mm cover with four 5.5 mm through holes.
        base = Box(100, 60, 12)
        cover = Box(100, 60, 10)
        for x, y in PITCH:
            base -= Pos(x, y, 1) * Cylinder(2.1, 10)
            cover -= Pos(x, y, 0) * Cylinder(2.75, 10)
        self.base, self.cover = base, cover
        export_step(base, str(self.work / "parts" / "0.step"))
        export_step(cover, str(self.work / "parts" / "1.step"))

    def tearDown(self):
        self._folder.cleanup()

    def facts(self, cover_at):
        request = {
            "mode": "facts",
            "parts": [
                {"file": "parts/0.step", "placements": [IDENTITY]},
                {"file": "parts/1.step", "placements": [cover_at]},
            ],
        }
        return worker.facts(self.work, request)

    def test_volumes_match_the_closed_form(self):
        facts = self.facts(moved(0, 0, 11))
        self.assertAlmostEqual(facts["parts"][0]["volume_mm3"], 72000 - 4 * math.pi * 2.1**2 * 10, places=3)
        self.assertAlmostEqual(facts["parts"][1]["volume_mm3"], 60000 - 4 * math.pi * 2.75**2 * 10, places=3)
        self.assertTrue(all(part["valid"] for part in facts["parts"]))

    def test_a_cover_resting_on_the_base_shares_no_volume(self):
        self.assertEqual(self.facts(moved(0, 0, 11))["overlaps"], [])

    def test_a_cover_sunk_two_millimetres_shares_the_expected_volume(self):
        overlaps = self.facts(moved(0, 0, 9))["overlaps"]
        self.assertEqual([(o["a"], o["b"]) for o in overlaps], [(0, 1)])
        self.assertAlmostEqual(overlaps[0]["volume_mm3"], 2 * (6000 - 4 * math.pi * 2.75**2), places=2)

    def test_holes_are_found_with_their_size_depth_and_placed_position(self):
        facts = self.facts(moved(5, 0, 11))
        base, cover = facts["instances"]
        self.assertEqual((base["part"], cover["part"]), (0, 1))
        self.assertEqual(len(base["holes"]), 4)
        self.assertEqual(len(cover["holes"]), 4)
        for hole in base["holes"]:
            self.assertAlmostEqual(hole["diameter_mm"], 4.2, places=6)
            self.assertAlmostEqual(hole["length_mm"], 10, places=6)
            self.assertAlmostEqual(hole["origin_mm"][2], -4, places=6)
            self.assertEqual([abs(round(value, 6)) for value in hole["axis"]], [0, 0, 1])
        self.assertEqual(sorted((round(h["origin_mm"][0]), round(h["origin_mm"][1])) for h in base["holes"]), sorted(PITCH))
        # The cover was placed 5 mm along X and 11 up: its holes move with it.
        for hole in cover["holes"]:
            self.assertAlmostEqual(hole["diameter_mm"], 5.5, places=6)
            self.assertAlmostEqual(hole["origin_mm"][2], 6, places=6)
        self.assertEqual(sorted(round(h["origin_mm"][0]) for h in cover["holes"]), [-35, -35, 45, 45])

    def test_a_boss_is_not_reported_as_a_hole(self):
        post = Box(20, 20, 5) + Pos(0, 0, 7.5) * Cylinder(4, 10)
        export_step(post, str(self.work / "parts" / "0.step"))
        facts = worker.facts(self.work, {"mode": "facts", "parts": [{"file": "parts/0.step", "placements": [IDENTITY]}]})
        self.assertEqual(facts["instances"][0]["holes"], [])

    def one_part(self, shape):
        export_step(shape, str(self.work / "parts" / "0.step"))
        request = {"mode": "facts", "parts": [{"file": "parts/0.step", "placements": [IDENTITY]}]}
        return worker.facts(self.work, request)["instances"][0]["holes"]

    def test_two_coaxial_holes_with_a_gap_between_them_are_two_holes(self):
        # A clevis: two 10 mm cheeks 20 mm apart, one 6 mm pin hole through both.
        clevis = Pos(0, 0, -15) * Box(20, 20, 10) + Pos(0, 0, 15) * Box(20, 20, 10) - Cylinder(3, 60)
        holes = self.one_part(clevis)
        self.assertEqual(len(holes), 2)
        self.assertEqual(sorted(round(hole["origin_mm"][2], 6) for hole in holes), [-20, 10])
        self.assertTrue(all(abs(hole["length_mm"] - 10) < 1e-6 for hole in holes))

    def test_an_inside_fillet_is_not_reported_as_a_hole(self):
        bracket = Box(40, 10, 10) + Pos(-15, 0, 15) * Box(10, 10, 20)
        corner = [
            edge for edge in bracket.edges().filter_by(build123d.Axis.Y)
            if abs(edge.center().X + 10) < 1e-6 and abs(edge.center().Z - 5) < 1e-6
        ]
        self.assertEqual(len(corner), 1)
        self.assertEqual(self.one_part(build123d.fillet(corner, 3)), [])

    def test_a_full_hole_touched_end_to_end_by_a_half_round_face_is_still_a_hole(self):
        # A 6 mm hole through a 10 mm block, and above it the same cylinder as a
        # half-round groove in a 10 mm wall. The groove's cutter is turned, so
        # the kernel keeps the two faces apart (as other CAD tools often do).
        lower = Box(40, 20, 10) - Cylinder(3, 10)
        upper = Pos(0, 5, 10) * Box(40, 10, 10) - Pos(0, 0, 10) * build123d.Rot(0, 0, 90) * Cylinder(3, 10)
        holes = self.one_part(lower + upper)
        self.assertEqual(len(holes), 1, holes)
        self.assertAlmostEqual(holes[0]["length_mm"], 10, places=6)
        self.assertAlmostEqual(holes[0]["origin_mm"][2], -5, places=6)
        self.assertAlmostEqual(holes[0]["diameter_mm"], 6, places=6)

    def test_two_separate_shared_regions_are_added_together(self):
        export_step(Pos(-30, 0, 0) * Box(10, 10, 10) + Pos(30, 0, 0) * Box(10, 10, 10), str(self.work / "parts" / "0.step"))
        export_step(Box(80, 4, 4), str(self.work / "parts" / "1.step"))
        request = {"mode": "facts", "parts": [
            {"file": "parts/0.step", "placements": [IDENTITY]}, {"file": "parts/1.step", "placements": [IDENTITY]},
        ]}
        overlaps = worker.facts(self.work, request)["overlaps"]
        self.assertEqual(len(overlaps), 1)
        self.assertAlmostEqual(overlaps[0]["volume_mm3"], 2 * 10 * 4 * 4, places=6)

    def test_a_step_assembly_is_split_into_distinct_parts_by_geometry(self):
        copies = [self.base] + [self.cover.moved(Location((0, 0, 11 + 10 * index))) for index in range(3)]
        self.base.label = "base"
        for index, copy in enumerate(copies[1:]):
            copy.label = f"cover-{index}"  # three names, one geometry
        export_step(Compound(label="stack", children=copies), str(self.work / "assembly.step"))
        tree = worker.read(self.work, {"mode": "read", "file": "assembly.step"})
        # Copies of one solid share a label, so only the grouping is asserted, not which name won.
        self.assertEqual([len(part["placements"]) for part in tree["parts"]], [1, 3])
        self.assertEqual(tree["parts"][0]["name"], "base")
        self.assertTrue(tree["parts"][1]["name"].startswith("cover-"))
        self.assertEqual([placement[2][3] for placement in tree["parts"][1]["placements"]], [11.0, 21.0, 31.0])
        first = (self.work / "out" / tree["parts"][1]["file"]).read_bytes()
        # Reading the same file again gives the same bytes for each part.
        again = worker.read(self.work, {"mode": "read", "file": "assembly.step"})
        self.assertEqual((self.work / "out" / again["parts"][1]["file"]).read_bytes(), first)


class SharedVolumeTest(unittest.TestCase):
    """What the worker does with the kernel's answer, with the kernel stood in."""

    def overlaps(self, volume):
        corner = types.SimpleNamespace(X=0.0, Y=0.0, Z=0.0)

        class Shape:
            is_valid = True
            moved = __and__ = lambda self, _: self
            bounding_box = lambda self: types.SimpleNamespace(min=corner, max=corner)  # noqa: E731
            solids = lambda self: [types.SimpleNamespace(volume=volume)]  # noqa: E731

        Shape.volume = 1000.0
        kernel = types.SimpleNamespace(Location=lambda _: None, import_step=lambda _: Shape())
        parts = [{"file": name, "placements": [IDENTITY]} for name in "ab"]
        with mock.patch.dict(sys.modules, {"build123d": kernel}), mock.patch.object(
            worker, "_holes", return_value=[]
        ), mock.patch.object(worker, "_trsf"):
            return worker.facts(pathlib.Path("."), {"mode": "facts", "parts": parts})["overlaps"]

    def test_a_volume_the_kernel_cannot_give_is_an_error_not_no_overlap(self):
        self.assertEqual(self.overlaps(2.5), [{"a": 0, "b": 1, "volume_mm3": 2.5}])
        self.assertEqual(self.overlaps(0.0), [])
        for bad in (math.nan, math.inf):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "cannot be ruled out"):
                self.overlaps(bad)


class UsageTest(unittest.TestCase):
    def test_a_request_with_an_unknown_mode_is_a_usage_error(self):
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            (work / "request.json").write_text(json.dumps({"mode": "guess"}))
            self.assertEqual(worker.main(["assembly_worker.py", str(work)]), 2)
        self.assertEqual(worker.main(["assembly_worker.py"]), 2)


if __name__ == "__main__":
    unittest.main()
