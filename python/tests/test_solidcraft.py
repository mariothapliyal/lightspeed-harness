"""Prototype contract tests; set LSH_SOLIDCRAFT_TEST_BIN to also run the real engine."""

import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from lightspeed_agent import Hub
from lightspeed_agent.solidcraft import Edit, EditRefused, checker, file_digest, main, reference, run_engine

from .support import HubCase

HOLE = {"kind": "through_hole_diameter", "parameter": "left_diameter",
        "x_mm": -25, "y_mm": -15, "from_mm": 8, "to_mm": 10}
POCKET = {"kind": "rectangular_pocket_depth", "parameter": "pocket_depth",
          "x_mm": 0, "y_mm": 10, "width_mm": 20, "length_mm": 14,
          "from_mm": 3, "to_mm": 5}
ENGINE = os.environ.get("LSH_SOLIDCRAFT_TEST_BIN")


def invoke(binary, design, baseline, request, out):
    printed = io.StringIO()
    with contextlib.redirect_stdout(printed):
        code = main(["--solidcraft", str(binary), "--tenant", "acme",
                     str(design), str(baseline), str(request), str(out)])
    return code, json.loads(printed.getvalue())


class Contract(unittest.TestCase):
    def test_requires_a_single_typed_target_and_bounded_numeric_values(self):
        self.assertEqual(Edit.read(HOLE).x_mm, -25)
        self.assertEqual(Edit.read(POCKET).width_mm, 20)
        for changes in ({"extra": 1}, {"x_mm": None}, {"to_mm": float("nan")},
                        {"to_mm": True}, {"from_mm": 11}, {"parameter": "d=100"},
                        {"kind": "raw_script"}, {"x_mm": 10**500}):
            with self.subTest(changes=changes), self.assertRaises(EditRefused):
                Edit.read(HOLE | changes)

    def test_refuses_a_repeated_target_and_an_unpinned_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            design, baseline, request, output = (
                root / name for name in ("part.sc", "part.step", "edit.json", "candidate")
            )
            design.write_bytes(b"untouched source")
            baseline.write_bytes(b"untouched baseline")
            request.write_text(json.dumps(HOLE)[:-1] + ', "x_mm": 25}', encoding="utf-8")
            code, refused = invoke(design, design, baseline, request, output)
            self.assertEqual(code, 1)
            self.assertIn("repeats a field", refused["reason"])
            request.write_text(json.dumps(HOLE), encoding="utf-8")
            with patch("lightspeed_agent.solidcraft.subprocess.run") as run:
                code, refused = invoke(design, design, baseline, request, output)
                self.assertEqual(code, 1)
                self.assertIn("official Linux x86_64", refused["reason"])
                run.assert_not_called()
            self.assertFalse(output.exists())
            self.assertEqual(design.read_bytes(), b"untouched source")
            self.assertEqual(baseline.read_bytes(), b"untouched baseline")

    def test_minimum_increase_is_inclusive_and_not_rounded_up(self):
        self.assertEqual(Edit.read(HOLE | {"to_mm": 8.01}).to_mm, 8.01)
        with self.assertRaisesRegex(EditRefused, "enlarges a cut"):
            Edit.read(HOLE | {"to_mm": 8.009999999999})

    def test_a_timed_out_engine_is_refused(self):
        with patch("lightspeed_agent.solidcraft.subprocess.run",
                   side_effect=subprocess.TimeoutExpired("solidcraft-cli", 30)):
            with self.assertRaisesRegex(EditRefused, "timed out"):
                run_engine(Path("/engine"), Path("/scratch"), "--in", "source.sc")


@unittest.skipUnless(ENGINE, "set LSH_SOLIDCRAFT_TEST_BIN to the pinned release executable")
class RealEngine(HubCase):
    def setUp(self):
        super().setUp()
        self.engine = Path(ENGINE).resolve()
        self.design = self.folder / "source.sc"
        self.baseline = self.folder / "baseline.step"
        steps = []

        def command(command_id, **params):
            steps.append({"command": command_id, "params": params})

        for name, initial in (("left_diameter", 8), ("right_diameter", 8), ("pocket_depth", 3)):
            command("parameters.add", name=name, expression=f"{initial} mm")
        command("solid.box", length=100, width=60, height=10, center=[0, 0, 0], body_name="Plate")
        command("solid.hole", position=[-25, -15, 5], diameter="left_diameter")
        command("solid.hole", position=[-10, -15, 5], diameter="right_diameter")
        command("sketch.create", plane="XY", offset=5, name="PocketProfile")
        command("sketch.rectangle.center", center=[0, 10], corner=[10, 17])
        command("sketch.finish")
        command("solid.extrude", distance="pocket_depth", direction="negative", operation="cut")
        fixture = self.folder / "fixture.json"
        fixture.write_text(json.dumps(steps), encoding="utf-8")
        subprocess.run([self.engine, "run", fixture, "--save", self.design, "--out", self.baseline,
                        "--param-check", "strict", "--quiet"], check=True, timeout=30)

    def evaluate(self, edit, out, baseline=None):
        request = self.folder / "edit.json"
        request.write_text(json.dumps(edit), encoding="utf-8")
        return invoke(self.engine, self.design, baseline or self.baseline, request, out)

    def store(self, path, media_type):
        result = self.hub.add_artifact(path, media_type)
        self.assertTrue(result.ok, result)
        return result.artifacts[0]

    def revision(self, native, step, *, parent=None, receipt=None):
        args = ["create-revision", "plate",
                f"--artifact=native={self.store(native, 'application/octet-stream')}",
                f"--artifact=geometry={self.store(step, 'model/step')}"]
        if parent:
            args += [f"--parent={parent}"]
        if receipt:
            args += [f"--artifact=edit-check={self.store(receipt, 'application/json')}"]
        result = self.hub._command(args)
        self.assertTrue(result.ok, result)
        return result.metadata["revision"]

    def test_edits_and_checked_candidate_can_be_recorded_as_a_new_revision(self):
        self.assertTrue(self.hub._command(["create-part", "plate", "Plate"]).ok)
        parent = self.revision(self.design, self.baseline)
        original = self.hub.verify()
        for name, edit, removed in (("hole", HOLE, 282.7433388), ("pocket", POCKET, 560)):
            out = self.folder / name
            code, receipt = self.evaluate(edit, out)
            self.assertEqual(code, 0, receipt)
            self.assertEqual(self.hub.verify(), original)
            self.assertEqual(receipt["tenant"], "acme")
            self.assertEqual(receipt, json.loads((out / "check.json").read_text()))
            self.assertAlmostEqual(receipt["check"]["removed_mm3"], removed, places=5)
            self.assertEqual(receipt["baseline_sha256"]["source.sc"], file_digest(self.design))
            for file, digest in receipt["candidate_sha256"].items():
                self.assertEqual(file_digest(out / file), digest)
            code, refused = self.evaluate(edit, out)
            self.assertEqual(code, 1, refused)
            self.assertEqual(receipt, json.loads((out / "check.json").read_text()))
        out = self.folder / "hole"
        child = self.revision(out / "candidate.sc", out / "candidate.step",
                              parent=parent, receipt=out / "check.json")
        revisions = self.hub.verify()["revisions"]
        self.assertEqual(revisions[parent], original["revisions"][parent])
        self.assertEqual(revisions[child]["parent"], parent)
        self.assertIn("edit-check", revisions[child]["artifacts"])
        isolated = Hub(self.root, "other", "agent-1", lsh=self.hub.lsh)
        self.assertFalse(isolated.verify()["revisions"])

    def test_refuses_ambiguous_targets_wrong_hole_and_stale_baseline(self):
        edits = [
            # The requested enlargement would merge the two holes.
            (HOLE | {"to_mm": 24}, "another opening"),
            # Same volume and bounds are not enough: this changes the other hole.
            (HOLE | {"parameter": "right_diameter"}, "different geometry"),
            (HOLE | {"from_mm": 9}, "starting cut does not match"),
        ]
        out = self.folder / "refused"
        for edit, reason in edits:
            with self.subTest(edit=edit):
                code, result = self.evaluate(edit, out)
                self.assertEqual(code, 1, result)
                self.assertIn(reason, result["reason"])
                self.assertFalse(out.exists())
        checked = self.folder / "checked"
        code, result = self.evaluate(HOLE, checked)
        self.assertEqual(code, 0, result)
        code, result = self.evaluate(HOLE, out, baseline=checked / "candidate.step")
        self.assertEqual(code, 1, result)
        self.assertIn("does not match the baseline", result["reason"])
        self.assertFalse(out.exists())

    def test_rejects_neighbor_intersection_below_the_volume_tolerance(self):
        cq = checker()
        first = cq.Solid.makeCylinder(4, 0.1, cq.Vector(0, 0, 0))
        second = cq.Solid.makeCylinder(4, 0.1, cq.Vector(15, 0, 0))
        plate = cq.Solid.makeBox(50, 50, 0.1, cq.Vector(-25, -25, 0)).cut(first).cut(second)
        hole = Edit.read(HOLE | {"x_mm": 0, "y_mm": 0, "to_mm": 22.0004})
        with self.assertRaisesRegex(EditRefused, "another opening"):
            reference(cq, plate, hole)
