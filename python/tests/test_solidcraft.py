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
    Edit, EditRefused, MachiningLimits, checker, file_digest, find_binary, main, reference, rounded_prism,
    run_engine,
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
PLATE = Path(__file__).resolve().parents[2] / "crates" / "harness-geometry" / "tests" / "fixtures" / "plate_with_hole.step"
# plate_with_hole.step as CadQuery/OCCT measures it: 100 x 60 x 10 mm with one 20 mm bore.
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
            self.assertIn("SolidCraft 0.57.0", refused["reason"])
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

    def test_reader_measure_refuses_failed_inspection_and_record_preserves_parent_units_and_artifacts(self):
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

        # Parent revision with an extra mesh artifact and unit preserves both on the child revision.
        mesh = self.folder / "mesh.stl"
        mesh.write_bytes(b"solid x\nendsolid x\n")
        mesh_digest = self.hub.add_artifact(mesh, "model/stl").require().artifacts[0]
        native = self.hub.add_artifact(self.design, "application/octet-stream").require().artifacts[0]
        geometry = self.hub.add_artifact(PLATE, "model/step").require().artifacts[0]
        self.parent = self.hub.create_revision(
            "plate",
            parent=self.parent,
            artifacts={"native": native, "geometry": geometry, "mesh": mesh_digest},
            units={"mesh": "mm"},
            material="6061-T6",
            quantity=4,
        ).require().metadata["revision"]
        with self.stand_in():
            code, report = self.run_edit()
        self.assertEqual(code, 0, report)
        child = self.hub.verify()["revisions"][report["revision"]]
        self.assertEqual(child["artifacts"]["mesh"], mesh_digest)
        self.assertEqual(child["units"], {"mesh": "mm"})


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

    def test_floor_is_checked_against_underside_voids_not_only_outline(self):
        cq = checker()
        block = cq.Solid.makeBox(100, 60, 10, cq.Vector(-50, -30, -5))
        top = rounded_prism(cq, 0, 10, 2, 20, 14, 2, 3)
        underside = cq.Solid.makeCylinder(1, 4.9, cq.Vector(0, 10, -5))
        with self.assertRaisesRegex(EditRefused, "minimum floor"):
            reference(cq, block.cut(top).cut(underside), Edit.read(POCKET), MachiningLimits.read(LIMITS))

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

    def test_floor_edge_is_checked_against_diagonal_cross_holes(self):
        cq = checker()
        block = cq.Solid.makeBox(100, 60, 10, cq.Vector(-50, -30, -5))
        before = block.cut(rounded_prism(cq, 0, 10, 2, 20, 14, 2, 3))
        limits = MachiningLimits.read(LIMITS)
        edit = Edit.read(POCKET | {"to_mm": 6})
        expected, _, material = reference(cq, before, edit, limits)
        # Edge of the finished floor is at y=17, z=-1. The bores are
        # wholly beside and below that edge, but leave a thin diagonal web.
        for radius, web in ((1.5, 0.69), (0.5, 0.28), (0.25, 0.15)):
            with self.subTest(diameter=2 * radius):
                offset = (radius + web) / math.sqrt(2)
                bore = cq.Solid.makeCylinder(
                    radius, 100, cq.Vector(-50, 17 + offset, -1 - offset), cq.Vector(1, 0, 0),
                )
                with self.assertRaisesRegex(EditRefused, "minimum floor"):
                    reference(cq, before.cut(bore), edit, limits)
                with self.assertRaisesRegex(EditRefused, "minimum floor"):
                    material.require_candidate(expected.cut(bore))
        outside = cq.Solid.makeCylinder(
            1.5, 100, cq.Vector(-50, 19.5, -2.55), cq.Vector(1, 0, 0),
        )
        candidate, _, material = reference(cq, before.cut(outside), edit, limits)
        material.require_candidate(candidate)

    def test_declared_radius_does_not_allow_sharp_profile(self):
        cq = checker()
        block = cq.Solid.makeBox(100, 60, 10, cq.Vector(-50, -30, -5))
        sharp_top = cq.Solid.makeBox(20, 14, 3, cq.Vector(-10, 3, 2))
        with self.assertRaisesRegex(EditRefused, "minimum wall"):
            reference(cq, block.cut(sharp_top), Edit.read(POCKET), MachiningLimits.read(LIMITS))

    def test_rejects_neighbor_intersection_below_the_volume_tolerance(self):
        cq = checker()
        first = cq.Solid.makeCylinder(4, 0.1, cq.Vector(0, 0, 0))
        second = cq.Solid.makeCylinder(4, 0.1, cq.Vector(15, 0, 0))
        plate = cq.Solid.makeBox(50, 50, 0.1, cq.Vector(-25, -25, 0)).cut(first).cut(second)
        hole = Edit.read(HOLE | {"x_mm": 0, "y_mm": 0, "to_mm": 22.0004})
        with self.assertRaisesRegex(EditRefused, "another opening|minimum wall"):
            reference(cq, plate, hole, MachiningLimits.read(LIMITS))
