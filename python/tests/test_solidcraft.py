"""Edit worker contract tests; set LSH_SOLIDCRAFT_TEST_BIN to also run the real engine (CI does)."""

import contextlib
import io
import json
import math
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from lightspeed_agent import Hub
from lightspeed_agent import solidcraft
from lightspeed_agent.solidcraft import (
    Edit, EditRefused, MachiningLimits, bounds, checker, cut, cylinder, file_digest, find_binary, main, read_solid,
    reference, rounded_prism, run_engine, same_solid, volume,
)

from .support import HubCase

HOLE = {"kind": "through_hole_diameter", "parameter": "left_diameter",
        "x_mm": -25, "y_mm": -15, "from_mm": 8, "to_mm": 10, "hole_intent": "clearance"}
POCKET = {"kind": "rectangular_pocket_depth", "parameter": "pocket_depth",
          "x_mm": 0, "y_mm": 10, "width_mm": 20, "length_mm": 14, "corner_radius_mm": 2,
          "from_mm": 3, "to_mm": 5}
LIMITS = {"min_wall_mm": 1, "min_floor_mm": 1,
          "max_hole_depth_to_diameter": 3, "max_pocket_depth_to_diameter": 3}
ENGINE = os.environ.get("LSH_SOLIDCRAFT_TEST_BIN")


def pinned_checker():
    try:
        return checker()
    except EditRefused:
        return None


CAD = pinned_checker()
PLATE = Path(__file__).resolve().parents[2] / "crates" / "harness-geometry" / "tests" / "fixtures" / "plate_with_hole.step"
# plate_with_hole.step as OCCT measures it: 100 x 60 x 10 mm with one 20 mm bore.
PLATE_VOLUME_MM3 = 60000 - math.pi * 100 * 10
PLATE_BOUNDS_MM = (-50.0, -30.0, -5.0, 50.0, 30.0, 5.0)


def invoke(binary, design, baseline, request, out, limits, *extra):
    printed = io.StringIO()
    with contextlib.redirect_stdout(printed):
        code = main([*(["--solidcraft", str(binary)] if binary else []), "--tenant", "acme",
                     "--limits", str(limits), *extra, str(design), str(baseline), str(request), str(out)])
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

    def test_requires_declared_clearance_intent_and_nonzero_pocket_radius(self):
        for intent in (None, "unknown", "thread", "fit"):
            with self.subTest(intent=intent), self.assertRaises(EditRefused):
                Edit.read(HOLE | {"hole_intent": intent})
        with self.assertRaises(EditRefused):
            Edit.read({key: value for key, value in HOLE.items() if key != "hole_intent"})
        for radius in (0, 7, 8):
            with self.subTest(radius=radius), self.assertRaises(EditRefused):
                Edit.read(POCKET | {"corner_radius_mm": radius})

    def test_staff_limits_are_explicit_positive_and_finite(self):
        self.assertEqual(MachiningLimits.read(LIMITS).min_floor_mm, 1)
        for overrides in ({"min_wall_mm": 0.01}, {"min_floor_mm": False},
                          {"max_hole_depth_to_diameter": 0}, {"max_pocket_depth_to_diameter": math.inf}):
            with self.subTest(overrides=overrides), self.assertRaises(EditRefused):
                MachiningLimits.read(LIMITS | overrides)
        with self.assertRaises(EditRefused):
            MachiningLimits.read({})

    def test_staff_limits_stay_within_separate_prototype_bounds(self):
        self.assertEqual(MachiningLimits.read(LIMITS).min_wall_mm, 1)
        tighter = LIMITS | {"min_wall_mm": 1.5, "min_floor_mm": 2,
                            "max_hole_depth_to_diameter": 2, "max_pocket_depth_to_diameter": 2.5}
        self.assertEqual(vars(MachiningLimits.read(tighter)), tighter)
        deeper_hole = MachiningLimits.read(LIMITS | {"max_hole_depth_to_diameter": 5})
        self.assertEqual(deeper_hole.max_hole_depth_to_diameter, 5)
        self.assertEqual(deeper_hole.max_pocket_depth_to_diameter, 3)
        for key, rejected in (("min_wall_mm", 0.011), ("min_floor_mm", 0.999),
                              ("max_hole_depth_to_diameter", 5.001),
                              ("max_hole_depth_to_diameter", 1000),
                              ("max_pocket_depth_to_diameter", 3.001)):
            with self.subTest(key=key), self.assertRaisesRegex(EditRefused, key):
                MachiningLimits.read(LIMITS | {key: rejected})

    def test_refuses_a_repeated_target_and_an_unpinned_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            design, baseline, request, output = (
                root / name for name in ("part.sc", "part.step", "edit.json", "candidate")
            )
            design.write_bytes(b"untouched source")
            baseline.write_bytes(b"untouched baseline")
            limits = root / "limits.json"
            limits.write_text(json.dumps(LIMITS), encoding="utf-8")
            request.write_text(json.dumps(HOLE)[:-1] + ', "x_mm": 25}', encoding="utf-8")
            code, refused = invoke(design, design, baseline, request, output, limits)
            self.assertEqual(code, 1)
            self.assertIn("repeats a field", refused["reason"])
            request.write_text(json.dumps(HOLE), encoding="utf-8")
            with patch("lightspeed_agent.solidcraft.subprocess.run") as run:
                code, refused = invoke(design, design, baseline, request, output, limits)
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


class DefaultBinary(unittest.TestCase):
    def test_the_binary_comes_from_the_flag_then_the_environment_then_the_path(self):
        with patch.dict(os.environ, {"LSH_SOLIDCRAFT_BIN": "/opt/sc/solidcraft-cli"}):
            self.assertEqual(find_binary(Path("/given")), Path("/given"))
            self.assertEqual(find_binary(None), Path("/opt/sc/solidcraft-cli"))
        with tempfile.TemporaryDirectory() as directory:
            on_path = Path(directory) / "solidcraft-cli"
            on_path.write_bytes(b"#!/bin/sh\n")
            on_path.chmod(0o755)
            with patch.dict(os.environ, {"LSH_SOLIDCRAFT_BIN": "", "PATH": directory}):
                self.assertEqual(find_binary(None), on_path)
            with patch.dict(os.environ, {"LSH_SOLIDCRAFT_BIN": "", "PATH": str(Path(directory) / "none")}):
                with self.assertRaisesRegex(EditRefused, "no SolidCraft binary"):
                    find_binary(None)

    def test_an_unpinned_default_binary_is_refused_before_it_runs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fake = root / "solidcraft-cli"
            fake.write_bytes(b"not the pinned release")
            for name, text in (("part.sc", "source"), ("part.step", "baseline"),
                               ("edit.json", json.dumps(HOLE)), ("limits.json", json.dumps(LIMITS))):
                (root / name).write_text(text, encoding="utf-8")
            with patch.dict(os.environ, {"LSH_SOLIDCRAFT_BIN": str(fake)}), \
                    patch("lightspeed_agent.solidcraft.subprocess.run") as run:
                code, refused = invoke(None, root / "part.sc", root / "part.step", root / "edit.json",
                                       root / "out", root / "limits.json")
            self.assertEqual(code, 1)
            self.assertIn("SolidCraft 0.68.0", refused["reason"])
            run.assert_not_called()


class Recording(HubCase):
    """Recording a checked candidate through the hub, with the engine and checker stood in."""

    def setUp(self):
        super().setUp()
        self.design = self.folder / "part.sc"
        self.design.write_bytes(b"made-up native design\n")
        self.request = self.folder / "edit.json"
        self.request.write_text(json.dumps(HOLE), encoding="utf-8")
        self.limits = self.folder / "limits.json"
        self.limits.write_text(json.dumps(LIMITS), encoding="utf-8")
        self.assertTrue(self.hub._command(["create-part", "plate", "Plate"]).ok)
        native = self.hub.add_artifact(self.design, "application/octet-stream").require().artifacts[0]
        geometry = self.hub.add_artifact(PLATE, "model/step").require().artifacts[0]
        result = self.hub._command(["create-revision", "plate", f"--artifact=native={native}",
                                    f"--artifact=geometry={geometry}", "--material=6061-T6", "--quantity=4"])
        self.parent = result.require().metadata["revision"]

    def stand_in(self, volume=PLATE_VOLUME_MM3, step=PLATE.read_bytes()):
        """Publishes the plate itself as the candidate, with the prediction a real run would carry."""

        def propose(binary, design, baseline, request, output, tenant, limits):
            output.mkdir()
            (output / "candidate.sc").write_bytes(b"made-up edited design\n")
            (output / "candidate.step").write_bytes(step)
            report = {"status": "checked_candidate", "tenant": tenant,
                      "check": {"expected_volume_mm3": volume, "expected_bounds_mm": PLATE_BOUNDS_MM}}
            (output / "check.json").write_text(json.dumps(report), encoding="utf-8")
            return report

        return patch("lightspeed_agent.solidcraft.propose", side_effect=propose)

    def run_edit(self, design=None, *, root=True):
        hub = ["--root", str(self.root)] if root else []
        return invoke(Path("/engine"), design or self.design, PLATE, self.request, self.folder / "candidate",
                      self.limits, "--parent", self.parent, *hub, "--actor", "agent-1", "--lsh", self.hub.lsh)

    def test_a_checked_candidate_becomes_a_child_revision_the_hub_measures(self):
        with self.stand_in():
            code, report = self.run_edit()
        self.assertEqual(code, 0, report)
        self.assertEqual(report["status"], "recorded")
        self.assertTrue(report["reader"]["agrees_with_prediction"])
        self.assertAlmostEqual(report["reader"]["volume_mm3"], PLATE_VOLUME_MM3, places=6)
        child = self.hub.verify()["revisions"][report["revision"]]
        self.assertEqual(child["parent"], self.parent)
        self.assertEqual((child["material"], child["quantity"]), ("6061-T6", 4))
        self.assertEqual(child["artifacts"], report["artifacts"])
        self.assertEqual(set(child["artifacts"]), {"native", "geometry", "edit-check"})
        self.assertEqual(child["artifacts"]["edit-check"], file_digest(self.folder / "candidate" / "check.json"))

    def test_a_part_named_like_an_option_is_recorded(self):
        self.assertTrue(self.hub._command(["create-part", "--", "-plate", "Plate"]).ok)
        native = self.hub.add_artifact(self.design, "application/octet-stream").require().artifacts[0]
        geometry = self.hub.add_artifact(PLATE, "model/step").require().artifacts[0]
        self.parent = self.hub._command(["create-revision", f"--artifact=native={native}",
                                         f"--artifact=geometry={geometry}", "--", "-plate"]).require().metadata["revision"]
        with self.stand_in():
            code, report = self.run_edit()
        self.assertEqual(code, 0, report)
        self.assertEqual(self.hub.verify()["revisions"][report["revision"]]["part"], "-plate")

    def test_a_design_that_is_not_native_is_refused_with_a_parent_too(self):
        renamed = self.folder / "part.txt"
        renamed.write_bytes(self.design.read_bytes())
        code, refused = self.run_edit(renamed)
        self.assertEqual(code, 1, refused)
        self.assertIn(".sc", refused["reason"])

    def test_a_candidate_the_hub_holds_as_another_type_is_not_recorded(self):
        step = PLATE.read_bytes() + b"\n"
        (self.folder / "plate.txt").write_bytes(step)
        self.hub.add_artifact(self.folder / "plate.txt", "text/plain").require()
        artifacts_before = dict(self.hub.verify()["artifacts"])
        with self.stand_in(step=step):
            code, refused = self.run_edit()
        self.assertEqual(code, 1, refused)
        self.assertIn("'text/plain'", refused["reason"])
        self.assertEqual(list(self.hub.verify()["revisions"]), [self.parent])
        # No orphan candidate.sc or check.json artifact was uploaded before the refusal.
        self.assertEqual(self.hub.verify()["artifacts"], artifacts_before)

    def test_what_is_recorded_is_the_copy_the_reader_measured(self):
        measured = []
        real = solidcraft.reader_measure

        def swap_after(hub, part, step):
            result = real(hub, part, step)
            measured.append(file_digest(step))
            (self.folder / "candidate" / "candidate.step").write_bytes(b"ISO-10303-21; swapped\n")
            return result

        with self.stand_in(), patch("lightspeed_agent.solidcraft.reader_measure", side_effect=swap_after):
            code, report = self.run_edit()
        self.assertEqual(code, 0, report)
        self.assertEqual(report["artifacts"]["geometry"], measured[0])
        self.assertEqual(measured[0], file_digest(PLATE))

    def test_the_worker_edits_the_copies_it_checked(self):
        seen = []

        def snapshot(binary, design, baseline, request, output, tenant, limits):
            seen.append((design.read_bytes(), design != self.design))
            raise EditRefused("stop after the snapshot")

        with patch("lightspeed_agent.solidcraft.propose", side_effect=snapshot):
            code, _ = self.run_edit()
        self.assertEqual(code, 1)
        self.assertEqual(seen, [(self.design.read_bytes(), True)])

    def test_a_candidate_the_reader_measures_differently_is_flagged(self):
        with self.stand_in(volume=PLATE_VOLUME_MM3 + 0.01):
            code, report = self.run_edit()
        self.assertEqual(code, 1, report)
        self.assertEqual(report["status"], "reader_disagrees")
        self.assertIn("nothing was recorded", report["reason"])
        self.assertFalse(report["reader"]["agrees_with_prediction"])
        self.assertEqual(list(self.hub.verify()["revisions"]), [self.parent])

    def test_only_the_parent_revisions_own_files_are_edited(self):
        other = self.folder / "other.sc"
        other.write_bytes(b"a different design\n")
        with self.stand_in() as propose:
            code, refused = self.run_edit(other)
            self.assertEqual(code, 1, refused)
            self.assertIn("native file is not the one in revision", refused["reason"])
            code, refused = self.run_edit(root=False)
            self.assertEqual(code, 1, refused)
            self.assertIn("give --root and --actor", refused["reason"])
            propose.assert_not_called()
        self.assertEqual(len(self.hub.verify()["revisions"]), 1)

    def test_reader_measure_refuses_failed_inspection(self):
        from lightspeed_agent.hub import ToolResult

        failed = ToolResult(
            ok=True,
            summary="Inspection failed",
            findings=("non-manifold solid",),
            metadata={"passed": False, "measurements": {"volume_mm3": PLATE_VOLUME_MM3}},
        )
        with patch.object(Hub, "inspect_geometry", return_value=failed):
            with self.assertRaisesRegex(EditRefused, "failed geometry inspection"):
                solidcraft.reader_measure(self.hub, "plate", PLATE)

    def test_files_that_show_the_part_before_the_edit_are_named_and_left_out(self):
        others = {}
        for role, media_type in (("drawing", "application/pdf"), ("mesh", "model/stl")):
            path = self.folder / role
            path.write_text(f"made-up {role} of the part with its 8 mm hole\n")
            others[role] = self.hub.add_artifact(path, media_type).require().artifacts[0]
        before = self.hub.state()["revisions"][self.parent]
        self.parent = self.hub.create_revision(
            "plate", parent=self.parent, artifacts={**before["artifacts"], **others}, units={"mesh": "mm"},
            material="6061-T6", quantity=4,
        ).require().metadata["revision"]
        with self.stand_in():
            code, report = self.run_edit()
        self.assertEqual(code, 0, report)
        child = self.hub.verify()["revisions"][report["revision"]]
        self.assertEqual(set(child["artifacts"]), {"native", "geometry", "edit-check"})
        self.assertFalse(child.get("units"))
        self.assertEqual((child["material"], child["quantity"]), ("6061-T6", 4))
        self.assertEqual(report["not_carried_over"], others)
        self.assertIn("drawing, mesh", report["next_actions"][0])


@unittest.skipUnless(ENGINE, "set LSH_SOLIDCRAFT_TEST_BIN to the pinned release executable")
class RealEngine(HubCase):
    def setUp(self):
        super().setUp()
        self.engine = Path(ENGINE).resolve()
        self.design = self.folder / "source.sc"
        self.baseline = self.folder / "baseline.step"
        self.build_fixture()

    def build_fixture(self, *, height=10, left_diameter=8):
        steps = []

        def command(command_id, **params):
            steps.append({"command": command_id, "params": params})

        for name, initial in (("left_diameter", left_diameter), ("right_diameter", 8), ("pocket_depth", 3)):
            command("parameters.add", name=name, expression=f"{initial} mm")
        top = height / 2
        command("solid.box", length=100, width=60, height=height, center=[0, 0, 0], body_name="Plate")
        command("solid.hole", position=[-25, -15, top], diameter="left_diameter")
        command("solid.hole", position=[-10, -15, top], diameter="right_diameter")
        command("sketch.create", plane="XY", offset=top, name="PocketProfile")
        command("sketch.rectangle.rounded", p0=[-10, 3], p1=[10, 17], radius=2)
        command("sketch.finish")
        command("solid.extrude", distance="pocket_depth", direction="negative", operation="cut")
        fixture = self.folder / "fixture.json"
        fixture.write_text(json.dumps(steps), encoding="utf-8")
        subprocess.run([self.engine, "run", fixture, "--save", self.design, "--out", self.baseline,
                        "--param-check", "strict", "--quiet"], check=True, timeout=30)

    def evaluate(self, edit, out, baseline=None, limits=LIMITS):
        request = self.folder / "edit.json"
        request.write_text(json.dumps(edit), encoding="utf-8")
        limits_path = self.folder / "limits.json"
        limits_path.write_text(json.dumps(limits), encoding="utf-8")
        return invoke(self.engine, self.design, baseline or self.baseline, request, out, limits_path)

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
        for name, edit, removed in (("hole", HOLE, 282.7433388), ("pocket", POCKET, 560 - 8 * (4 - math.pi))):
            out = self.folder / name
            code, receipt = self.evaluate(edit, out)
            self.assertEqual(code, 0, receipt)
            self.assertEqual(self.hub.verify(), original)
            self.assertEqual(receipt["tenant"], "acme")
            self.assertEqual(receipt, json.loads((out / "check.json").read_text()))
            self.assertAlmostEqual(receipt["check"]["removed_mm3"], removed, places=5)
            screen = receipt["machining_screen"]
            self.assertEqual(screen["limits"], LIMITS)
            self.assertEqual(screen["limits_sha256"], file_digest(self.folder / "limits.json"))
            self.assertAlmostEqual(screen["depth_to_diameter"], 1 if name == "hole" else 1.25)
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

    def test_a_checked_edit_is_recorded_through_the_hub_and_measured_by_its_reader(self):
        self.assertTrue(self.hub._command(["create-part", "plate", "Plate"]).ok)
        parent = self.revision(self.design, self.baseline)
        request = self.folder / "edit.json"
        request.write_text(json.dumps(HOLE), encoding="utf-8")
        limits = self.folder / "limits.json"
        limits.write_text(json.dumps(LIMITS), encoding="utf-8")
        code, report = invoke(self.engine, self.design, self.baseline, request, self.folder / "recorded", limits,
                              "--parent", parent, "--root", str(self.root), "--actor", "agent-1",
                              "--lsh", self.hub.lsh)
        self.assertEqual(code, 0, report)
        self.assertEqual(report["status"], "recorded")
        self.assertTrue(report["reader"]["agrees_with_prediction"])
        self.assertAlmostEqual(report["candidate"]["check"]["removed_mm3"], 282.7433388, places=5)
        child = self.hub.verify()["revisions"][report["revision"]]
        self.assertEqual(child["parent"], parent)
        self.assertEqual(child["artifacts"]["geometry"],
                         report["candidate"]["candidate_sha256"]["candidate.step"])

    def test_refuses_ambiguous_targets_wrong_hole_and_stale_baseline(self):
        edits = [
            # Geometry that previously passed despite an impractically thin ligament or floor.
            (HOLE | {"to_mm": 21.97}, "minimum wall thickness"),
            (POCKET | {"to_mm": 9.98}, "minimum floor thickness"),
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

    def test_each_reach_rule_uses_its_own_diameter_and_limit(self):
        out = self.folder / "refused"
        for edit, limit, reason in (
            (HOLE, "max_hole_depth_to_diameter", "depth-to-diameter"),
            (POCKET, "max_pocket_depth_to_diameter", "depth-to-corner-diameter"),
        ):
            with self.subTest(edit=edit):
                code, result = self.evaluate(edit, out, limits=LIMITS | {limit: 0.9})
                self.assertEqual(code, 1, result)
                self.assertIn(reason, result["reason"])
                self.assertFalse(out.exists())
        code, result = self.evaluate(HOLE, self.folder / "at-limit",
                                     limits=LIMITS | {"max_hole_depth_to_diameter": 1})
        self.assertEqual(code, 0, result)

    def test_staff_can_raise_the_clearance_hole_cap_for_thicker_stock(self):
        self.build_fixture(height=20, left_diameter=5)
        edit = HOLE | {"from_mm": 5, "to_mm": 6}
        out = self.folder / "deep-hole"
        code, result = self.evaluate(edit, out)
        self.assertEqual(code, 1, result)
        self.assertIn("depth-to-diameter ratio", result["reason"])
        self.assertFalse(out.exists())
        code, receipt = self.evaluate(edit, out, limits=LIMITS | {"max_hole_depth_to_diameter": 4})
        self.assertEqual(code, 0, receipt)
        screen = receipt["machining_screen"]
        self.assertAlmostEqual(screen["depth_to_diameter"], 20 / 6)
        self.assertEqual(screen["limits"]["max_hole_depth_to_diameter"], 4)
        self.assertEqual(screen["limits"]["max_pocket_depth_to_diameter"], 3)


@unittest.skipUnless(CAD, "install the pinned checker (build123d) to run the geometry checks")
class Checker(unittest.TestCase):
    """The independent checker on its own: no SolidCraft, expected values from hand maths."""

    def block(self, length=100, width=60, height=10, z=-5):
        return CAD.Solid.make_box(length, width, height, CAD.Plane((-length / 2, -width / 2, z)))

    def plate(self, *, left=8, right=8, pocket=3):
        """The real-engine fixture's shape: two through holes and a rounded pocket in the top face."""
        holes = [cylinder(CAD, x, -15, -5, diameter / 2, 10) for x, diameter in ((-25, left), (-10, right))]
        [solid] = cut(CAD, self.block(), [*holes, rounded_prism(CAD, 0, 10, 5 - pocket, 20, 14, 2, pocket)])
        return solid

    def along_x(self, radius, y, z):
        return CAD.Solid.make_cylinder(radius, 100, CAD.Plane(origin=(-50, y, z), z_dir=(1, 0, 0)))

    def test_reads_the_committed_plate_as_one_solid_with_its_volume_and_bounds(self):
        solid = read_solid(CAD, PLATE)
        self.assertAlmostEqual(volume(solid), PLATE_VOLUME_MM3, places=5)
        for measured, expected in zip(bounds(solid), PLATE_BOUNDS_MM):
            self.assertAlmostEqual(measured, expected, places=9)

    def test_refuses_a_file_that_is_not_one_plain_solid(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            box, far = self.block(10, 10, 10, 0), CAD.Solid.make_box(1, 1, 1, CAD.Plane((50, 0, 0)))
            CAD.export_step(CAD.Compound([box]), str(folder / "wrapped.step"))
            CAD.export_step(CAD.Compound([box, far]), str(folder / "two.step"))
            CAD.export_step(CAD.Solid.make_sphere(5), str(folder / "ball.step"))
            (folder / "junk.step").write_text("not a STEP file\n", encoding="utf-8")
            self.assertAlmostEqual(volume(read_solid(CAD, folder / "wrapped.step")), 1000, places=6)
            # Text that is not STEP is refused like any other file without one solid, not a crash.
            for name in ("two.step", "junk.step"):
                with self.subTest(file=name), self.assertRaisesRegex(EditRefused, "not one valid OCCT solid"):
                    read_solid(CAD, folder / name)
            with self.assertRaisesRegex(EditRefused, "planes and cylinders"):
                read_solid(CAD, folder / "ball.step")

    def test_predicts_a_hole_and_a_pocket_edit_and_accepts_only_that_edit(self):
        limits = MachiningLimits.read(LIMITS)
        before = self.plate()
        for edit, removed, edited in (
            (HOLE, math.pi * (5**2 - 4**2) * 10, self.plate(left=10)),
            (POCKET, (20 * 14 - (4 - math.pi) * 2**2) * 2, self.plate(pocket=5)),
        ):
            with self.subTest(edit=edit["kind"]):
                expected, predicted, material = reference(CAD, before, Edit.read(edit), limits)
                self.assertAlmostEqual(predicted, removed, places=5)
                extra, missing = same_solid(CAD, edited, expected, "candidate")
                self.assertAlmostEqual(extra, 0, places=6)
                self.assertAlmostEqual(missing, 0, places=6)
                material.require_candidate(edited)
                with self.assertRaisesRegex(EditRefused, "leaves material inside the declared cut"):
                    material.require_candidate(before)
        # Same volume and bounds are not enough: this candidate widened the other hole.
        expected, _, _ = reference(CAD, before, Edit.read(HOLE), limits)
        with self.assertRaisesRegex(EditRefused, "different geometry"):
            same_solid(CAD, self.plate(right=10), expected, "candidate")
        with self.assertRaisesRegex(EditRefused, "different solid volume"):
            same_solid(CAD, before, expected, "candidate")

    def test_refuses_thin_walls_thin_floors_merged_openings_and_a_wrong_start(self):
        limits = MachiningLimits.read(LIMITS)
        before = self.plate()
        for edit, reason in (
            (HOLE | {"to_mm": 21.97}, "minimum wall thickness"),
            (POCKET | {"to_mm": 9.98}, "minimum floor thickness"),
            (HOLE | {"to_mm": 24}, "another opening"),
            (HOLE | {"from_mm": 9}, "starting cut does not match"),
        ):
            with self.subTest(edit=edit):
                with self.assertRaisesRegex(EditRefused, reason):
                    reference(CAD, before, Edit.read(edit), limits)

    def test_floor_is_checked_against_underside_voids_not_only_outline(self):
        top = rounded_prism(CAD, 0, 10, 2, 20, 14, 2, 3)
        underside = cylinder(CAD, 0, 10, -5, 1, 4.9)
        with self.assertRaisesRegex(EditRefused, "minimum floor"):
            reference(CAD, cut(CAD, self.block(), [top, underside]), Edit.read(POCKET), MachiningLimits.read(LIMITS))

    def test_floor_edge_is_checked_against_diagonal_cross_holes(self):
        before = cut(CAD, self.block(), rounded_prism(CAD, 0, 10, 2, 20, 14, 2, 3))
        limits = MachiningLimits.read(LIMITS)
        edit = Edit.read(POCKET | {"to_mm": 6})
        expected, _, material = reference(CAD, before, edit, limits)
        # Edge of the finished floor is at y=17, z=-1. The bores are
        # wholly beside and below that edge, but leave a thin diagonal web.
        for radius, web in ((1.5, 0.69), (0.5, 0.28), (0.25, 0.15)):
            with self.subTest(diameter=2 * radius):
                offset = (radius + web) / math.sqrt(2)
                bore = self.along_x(radius, 17 + offset, -1 - offset)
                with self.assertRaisesRegex(EditRefused, "minimum floor"):
                    reference(CAD, cut(CAD, before, bore), edit, limits)
                with self.assertRaisesRegex(EditRefused, "minimum floor"):
                    material.require_candidate(cut(CAD, expected, bore))
        outside = self.along_x(1.5, 19.5, -2.55)
        candidate, _, material = reference(CAD, cut(CAD, before, outside), edit, limits)
        material.require_candidate(candidate)

    def test_declared_radius_does_not_allow_sharp_profile(self):
        sharp_top = CAD.Solid.make_box(20, 14, 3, CAD.Plane((-10, 3, 2)))
        with self.assertRaisesRegex(EditRefused, "minimum wall"):
            reference(CAD, cut(CAD, self.block(), sharp_top), Edit.read(POCKET), MachiningLimits.read(LIMITS))

    def test_rejects_neighbor_intersection_below_the_volume_tolerance(self):
        thin = self.block(50, 50, 0.1, 0)
        plate = cut(CAD, thin, [cylinder(CAD, 0, 0, 0, 4, 0.1), cylinder(CAD, 15, 0, 0, 4, 0.1)])
        hole = Edit.read(HOLE | {"x_mm": 0, "y_mm": 0, "to_mm": 22.0004})
        with self.assertRaisesRegex(EditRefused, "another opening|minimum wall"):
            reference(CAD, plate, hole, MachiningLimits.read(LIMITS))
