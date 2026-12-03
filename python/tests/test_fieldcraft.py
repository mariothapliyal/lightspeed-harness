"""FieldCraft worker contract; set LSH_FIELDCRAFT_TEST_BIN to also run the known-answer cases on the real engine."""

import contextlib
import io
import json
import os
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

from lightspeed_agent.fieldcraft import (
    ANALYSIS_COMMANDS, BlockSpec, FieldCraftError, Worker, bar_peak_stress, cantilever_frequency, clamped_floor,
    cantilever_stress, cantilever_tip, check, file_digest, main, record_simulation, record_structure, wall_top,
)
from lightspeed_agent.hub import HubError, Refused
from lightspeed_agent.research import RunnerError

from .support import HubCase

ENGINE = os.environ.get("LSH_FIELDCRAFT_TEST_BIN")

# A stand-in MCP server. Every number it returns is reference × (1 − k / n^p) for the mesh's
# smallest division count n.
FAKE = textwrap.dedent('''\
    import json, sys, time
    MODE, COMMANDS, REFERENCE, K, P = {mode!r}, {commands!r}, {reference!r}, {k!r}, {p!r}
    n = 1
    def reply(ident, text, error=False):
        result = {{"content": [{{"type": "text", "text": json.dumps(text)}}], "isError": error}}
        print(json.dumps({{"jsonrpc": "2.0", "id": ident, "result": result}}), flush=True)
    for line in sys.stdin:
        message = json.loads(line)
        if "id" not in message:
            continue
        if message["method"] == "initialize":
            print(json.dumps({{"jsonrpc": "2.0", "id": message["id"], "result": {{}}}}), flush=True)
            continue
        name, arguments = message["params"]["name"], message["params"]["arguments"]
        if name == "list_commands":
            reply(message["id"], [{{"id": command}} for command in COMMANDS])
        elif MODE == "hang":
            time.sleep(60)
        elif MODE == "fail":
            reply(message["id"], "no such set", error=True)
        else:
            if arguments["command"] == "mesh.block":
                n = min(arguments["params"]["divisions"])
            value = REFERENCE * (1 - K / n ** P)
            reply(message["id"], {{"nodes": [{{"displacement": [value] * 3, "stress": [value] * 6}}],
                                   "max_von_mises": {{"value": value}}, "max_displacement": {{"value": abs(value)}},
                                   "frequencies": [value]}})
''')


class Fake:
    def __init__(self, folder: Path, mode="solve", commands=ANALYSIS_COMMANDS, reference=1.0, k=0.0, p=2):
        self.path = folder / "fieldcraft-cli"
        self.path.write_text(f"#!{sys.executable}\n" + FAKE.format(
            mode=mode, commands=list(commands), reference=reference, k=k, p=p))
        self.path.chmod(0o700)
        self.sha256 = file_digest(self.path)


class Contract(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp(prefix="lsh-fc-test-"))
        self.addCleanup(lambda: __import__("shutil").rmtree(self.folder, ignore_errors=True))

    def test_refuses_any_binary_but_the_pinned_release(self):
        fake = Fake(self.folder)
        with self.assertRaisesRegex(FieldCraftError, "official"):
            Worker(fake.path, self.folder)

    def test_capability_check_names_what_the_release_lacks(self):
        fake = Fake(self.folder, commands=[c for c in ANALYSIS_COMMANDS if c != "solve.frequency"])
        with Worker(fake.path, self.folder, sha256=fake.sha256) as worker:
            with self.assertRaisesRegex(FieldCraftError, "lacks solve.frequency"):
                worker.require(*ANALYSIS_COMMANDS)

    def test_a_failed_command_raises_instead_of_returning(self):
        fake = Fake(self.folder, mode="fail")
        with Worker(fake.path, self.folder, sha256=fake.sha256) as worker:
            with self.assertRaisesRegex(FieldCraftError, "no such set"):
                worker.execute("model.set.create", {"name": "x"})

    def test_a_hung_engine_is_killed_at_the_timeout(self):
        fake = Fake(self.folder, mode="hang")
        worker = Worker(fake.path, self.folder, sha256=fake.sha256, timeout_s=0.5)
        with self.assertRaisesRegex(FieldCraftError, "did not answer"):
            worker.execute("solve.static", {"step": "Load"})
        self.assertIsNotNone(worker._process.poll())

    def test_closed_forms_match_hand_calculations(self):
        self.assertAlmostEqual(cantilever_tip().reference, -0.058436, places=5)
        self.assertAlmostEqual(cantilever_stress().reference, 3.0)
        self.assertAlmostEqual(bar_peak_stress().reference, 10.0)
        # D = 69000 * 8 / (12 * (1 - 0.33^2)) for a 2 mm aluminium floor.
        self.assertAlmostEqual(clamped_floor().reference, -0.001265 * 0.01 * 100**4 / 51621.6, places=6)
        self.assertAlmostEqual(wall_top().reference, 0.41326, places=4)
        self.assertAlmostEqual(cantilever_frequency().reference, 204.156, places=2)

    def test_passes_only_a_converged_result_inside_tolerance(self):
        case = cantilever_tip()
        converged = Fake(self.folder, reference=case.reference, k=0.04, p=2)
        self.assertTrue(check(converged.path, case, sha256=converged.sha256)["passed"])
        drifting = Fake(self.folder, reference=case.reference, k=0.08, p=1)
        result = check(drifting.path, case, sha256=drifting.sha256)
        self.assertGreater(result["mesh_change"], result["max_mesh_change"])
        self.assertFalse(result["passed"])
        wrong = Fake(self.folder, reference=case.reference * 1.05)
        self.assertFalse(check(wrong.path, case, sha256=wrong.sha256)["passed"])

    def test_a_deflection_of_the_wrong_sign_fails(self):
        case = cantilever_tip()
        self.assertLess(case.reference, 0)
        flipped = Fake(self.folder, reference=-case.reference)
        self.assertFalse(check(flipped.path, case, sha256=flipped.sha256)["passed"])

    def test_every_case_runs_on_tet10_as_well_as_hex20(self):
        for make in (cantilever_tip, cantilever_stress, bar_peak_stress, wall_top, clamped_floor,
                     cantilever_frequency):
            script = make(kind="tet10").script(2)
            self.assertEqual(script[0][1]["kind"], "tet10")
            self.assertEqual(make().script(2)[0][1]["kind"], "hex20")

    def test_a_zero_result_fails_the_case_and_still_reports(self):
        zero = Fake(self.folder, reference=0.0)
        result = check(zero.path, cantilever_tip(), sha256=zero.sha256)
        self.assertIsNone(result["mesh_change"])
        self.assertFalse(result["passed"])
        json.dumps(result, allow_nan=False)

    def test_cli_refuses_an_unpinned_binary_with_json(self):
        fake = Fake(self.folder)
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            self.assertEqual(main(["--fieldcraft", str(fake.path), "oracle"]), 1)
        self.assertEqual(json.loads(printed.getvalue())["status"], "refused")


WALL = {
    "revision": "r1", "feature": "side wall", "size_mm": [2, 20, 40], "element": "tet10", "divisions": [2, 4, 20],
    "material": {"young_mpa": 69000, "poisson": 0.33, "density_t_per_mm3": 2.7e-9},
    "supports": [{"face": "zmin", "type": "fixed"}, {"face": "ymin", "type": "symmetry"},
                 {"face": "ymax", "type": "symmetry"}],
    "loads": [{"face": "zmax", "force_n": [20, 0, 0]}], "modes": 1,
}
PASSED = {"passed": True, "cases": [{"case": "wall_top_deflection_tet10", "passed": True}]}


def experiment(**criterion):
    rule = {"primary": "deflection_mm", "min_improvement_percent": 30, "min_trials": 3,
            "max_failed_trials": 0, "limits": [], "evidence": "simulated", **criterion}
    return {"title": "Thin wall finishing", "hypothesis": "A 3 mm wall deflects 30% less than a 2 mm wall.",
            "subject": "strategy", "conditions": {"material": "6061-t6"},
            "metrics": {"deflection_mm": {"unit": "mm", "better": "lower"}},
            "arms": {"wall_2mm": {"thickness": "2"}, "wall_3mm": {"thickness": "3"}}, "baseline": "wall_2mm",
            "criterion": rule}


class Specification(unittest.TestCase):
    def test_refuses_what_it_would_have_to_guess(self):
        def refused(**change):
            raw = {**WALL, **change}
            with self.assertRaises(FieldCraftError):
                BlockSpec.parse({key: value for key, value in raw.items() if value is not None})
        refused(material=None)
        refused(extra=1)
        refused(element="hex8")
        refused(size_mm=[2, 20, 0])
        refused(size_mm=[2, 20, float("nan")])
        refused(divisions=[2, 4, 65])
        refused(divisions=[2, 4, True])
        refused(supports=[{"face": "left", "type": "fixed"}])
        refused(supports=[{"face": "zmax", "type": "fixed"}])
        refused(loads=[{"face": "zmax", "force_n": [0, 0, 0]}])
        refused(modes=11)
        refused(supports=[{"face": ["zmin"], "type": "fixed"}])
        refused(loads=[{"face": {"zmax": 1}, "force_n": [20, 0, 0]}])

    def test_the_command_reports_a_malformed_face_as_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "fea.json"
            path.write_text(json.dumps({**WALL, "supports": [{"face": ["zmin"], "type": "fixed"}]}))
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                code = main(["--fieldcraft", "/nonexistent", "simulate", "--root", folder, "--tenant", "acme",
                             "--actor", "agent-1", "--arm", "wall_2mm", "wall-1", str(path)])
        self.assertEqual(code, 1)
        self.assertEqual(json.loads(out.getvalue())["status"], "refused")

    def test_the_structure_command_reports_a_malformed_spec_as_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "fea.json"
            path.write_text(json.dumps({**WALL, "modes": 11}))
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                code = main(["--fieldcraft", "/nonexistent", "structure", "--root", folder, "--tenant", "acme",
                             "--actor", "agent-1", "sha256:" + "0" * 64, str(path)])
        self.assertEqual(code, 1)
        self.assertEqual(json.loads(out.getvalue())["status"], "refused")

    def test_script_doubles_the_divisions_and_names_the_symmetry_plane(self):
        spec = BlockSpec.parse(WALL)
        coarse, fine = spec.script(1), spec.script(2)
        self.assertEqual(coarse[0][1]["divisions"], [2, 4, 20])
        self.assertEqual(fine[0][1]["divisions"], [4, 8, 40])
        planes = [p.get("plane") for c, p in coarse if c == "model.boundary_condition.create"]
        self.assertEqual(planes, [None, "y", "y"])
        self.assertEqual(coarse[-1][0], "solve.frequency")


class Recording(HubCase):
    def setUp(self):
        super().setUp()
        self.hub.open_experiment("wall-1", experiment()).require()

    def trials(self):
        return self.hub.experiment("wall-1")["trials"]

    def test_records_a_simulated_trial_with_its_evidence(self):
        fake = Fake(self.folder, reference=0.41, k=0.01, p=2)
        report = record_simulation(self.hub, fake.path, "wall-1", "wall_2mm", BlockSpec.parse(WALL),
                                   sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertEqual(report["attempt"], 1)
        self.assertEqual(set(report["measurements"]), {"deflection_mm"})
        [trial] = self.trials()
        self.assertEqual(trial["truth"], "simulated")
        self.assertEqual(trial["outcome"]["status"], "completed")
        self.assertEqual(len(report["artifacts"]), 1)
        again = record_simulation(self.hub, fake.path, "wall-1", "wall_2mm", BlockSpec.parse(WALL),
                                  sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertEqual(again["attempt"], 2)

    def test_an_unconverged_mesh_is_a_failed_trial(self):
        fake = Fake(self.folder, reference=0.41, k=0.5, p=1)
        report = record_simulation(self.hub, fake.path, "wall-1", "wall_2mm", BlockSpec.parse(WALL),
                                   sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertIn("did not converge", report["failed"])
        self.assertEqual(self.trials()[0]["outcome"]["status"], "failed")

    def test_nothing_is_recorded_when_the_known_answers_fail(self):
        fake = Fake(self.folder, reference=0.41)
        failing = {"passed": False, "cases": [{"case": "wall_top_deflection_tet10", "passed": False}]}
        with self.assertRaisesRegex(FieldCraftError, "wall_top_deflection_tet10"):
            record_simulation(self.hub, fake.path, "wall-1", "wall_2mm", BlockSpec.parse(WALL),
                              sha256=fake.sha256, known_answers=lambda: failing)
        self.assertEqual(self.trials(), [])

    def artifacts(self):
        return sorted(path.name for path in self.root.rglob("*") if path.is_file())

    def test_refuses_a_concluded_experiment_before_storing_evidence(self):
        fake = Fake(self.folder, reference=0.41, k=0.01, p=2)
        self.hub.conclude_experiment("wall-1").require()
        before = self.artifacts()
        with self.assertRaisesRegex(RunnerError, "concluded"):
            record_simulation(self.hub, fake.path, "wall-1", "wall_2mm", BlockSpec.parse(WALL),
                              sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertEqual(self.artifacts(), before)

    def test_refuses_an_experiment_needing_a_metric_it_does_not_report(self):
        fake = Fake(self.folder, reference=0.41, k=0.01, p=2)
        spec = experiment(limits=[{"metric": "roughness_ra_um", "max": 1.6}])
        spec["metrics"]["roughness_ra_um"] = {"unit": "um", "better": "lower"}
        self.hub.open_experiment("wall-2", spec).require()
        before = self.artifacts()
        with self.assertRaisesRegex(RunnerError, "roughness_ra_um"):
            record_simulation(self.hub, fake.path, "wall-2", "wall_2mm", BlockSpec.parse(WALL),
                              sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertEqual(self.artifacts(), before)

    def test_solver_folders_go_in_the_hub_scratch_folder(self):
        fake = Fake(self.folder, reference=0.41, k=0.01, p=2)
        inside = self.root / "tmp"
        inside.mkdir(parents=True)
        solved = []
        saved = tempfile.tempdir
        tempfile.tempdir = str(inside)
        try:
            with self.assertRaisesRegex(HubError, "inside the data directory"):
                record_simulation(self.hub, fake.path, "wall-1", "wall_2mm", BlockSpec.parse(WALL),
                                  sha256=fake.sha256, known_answers=lambda: solved.append(1) or PASSED)
        finally:
            tempfile.tempdir = saved
        self.assertEqual(solved, [])
        self.assertEqual(list(inside.iterdir()), [])

    def test_refuses_peak_stress_as_an_experiment_metric(self):
        fake = Fake(self.folder, reference=0.41, k=0.01, p=2)
        for name, spec in (("stress-primary", experiment(primary="peak_von_mises_mpa")),
                           ("stress-limit", experiment(limits=[{"metric": "peak_von_mises_mpa", "max": 50}]))):
            spec["metrics"]["peak_von_mises_mpa"] = {"unit": "MPa", "better": "lower"}
            self.hub.open_experiment(name, spec).require()
            with self.assertRaisesRegex(RunnerError, "not mesh-converged"):
                record_simulation(self.hub, fake.path, name, "wall_2mm", BlockSpec.parse(WALL),
                                  sha256=fake.sha256, known_answers=lambda: PASSED)
            self.assertEqual(self.hub.experiment(name)["trials"], [])

    def test_refuses_an_unknown_arm_or_experiment(self):
        fake = Fake(self.folder)
        with self.assertRaisesRegex(RunnerError, "no arm"):
            record_simulation(self.hub, fake.path, "wall-1", "wall_9mm", BlockSpec.parse(WALL),
                              sha256=fake.sha256, known_answers=lambda: PASSED)
        with self.assertRaisesRegex(RunnerError, "not open"):
            record_simulation(self.hub, fake.path, "wall-2", "wall_2mm", BlockSpec.parse(WALL),
                              sha256=fake.sha256, known_answers=lambda: PASSED)


class Structure(HubCase):
    """A part of a product revision, so the hub can read a stored report about it."""

    def setUp(self):
        super().setUp()
        self.part = self.part_revision("bracket")
        self.other = self.part_revision("cover")
        self.assertTrue(self.hub._command(["product", "create", "stand", "Stand"]).ok)
        lines = self.folder / "lines.json"
        lines.write_text(json.dumps([{"designator": "A1", "item": {"part_revision": self.part},
                                      "quantity": {"value": 1, "unit": "each"}, "route": "make"}]))
        result = self.hub._command(["product", "revise", "stand", str(lines)])
        self.assertTrue(result.ok, result)
        self.product = result.metadata["product_revision"]

    def part_revision(self, part: str) -> str:
        self.assertTrue(self.hub._command(["create-part", part, part]).ok)
        model = self.folder / f"{part}.step"
        model.write_text(f"made-up {part} model\n")
        stored = self.hub.add_artifact(model, "model/step").require()
        result = self.hub._command(["create-revision", part, f"--artifact=geometry={stored.artifacts[0]}"])
        self.assertTrue(result.ok, result)
        return result.metadata["revision"]

    def spec(self, revision=None) -> BlockSpec:
        return BlockSpec.parse({**WALL, "revision": revision or self.part})

    def structural(self):
        return self.hub.state().get("products", {}).get("verification", {}).get("structural", [])

    def test_a_converged_report_is_stored_and_read_by_the_hub(self):
        fake = Fake(self.folder, reference=0.41, k=0.01, p=2)
        report = record_structure(self.hub, fake.path, self.product, self.spec(),
                                  sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertEqual(report["evidence"], "simulated")
        self.assertTrue(report["converged"])
        [record] = self.structural()
        content = record["content"]
        self.assertEqual(content["part_revision"], self.part)
        self.assertEqual(content["feature"], "side wall")
        self.assertEqual(content["report"], report["report"])
        self.assertEqual(content["engine"]["sha256"], fake.sha256)
        self.assertTrue(content["converged"])
        self.assertIn("first_frequency_hz", content["measurements"])
        self.assertEqual(self.hub.verify()["products"]["verification"]["structural"], self.structural())

    def test_an_unconverged_mesh_is_recorded_as_not_converged(self):
        fake = Fake(self.folder, reference=0.41, k=0.5, p=1)
        report = record_structure(self.hub, fake.path, self.product, self.spec(),
                                  sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertIn("did not converge", report["failed"])
        self.assertFalse(report["converged"])
        [record] = self.structural()
        self.assertFalse(record["content"]["converged"])
        self.assertIn("did not converge", record["content"]["failure"])

    def test_nothing_is_stored_when_the_known_answers_fail(self):
        fake = Fake(self.folder, reference=0.41)
        before = self.hub.state()["artifacts"]
        failing = {"passed": False, "cases": [{"case": "wall_top_deflection_tet10", "passed": False}]}
        with self.assertRaisesRegex(FieldCraftError, "wall_top_deflection_tet10"):
            record_structure(self.hub, fake.path, self.product, self.spec(),
                             sha256=fake.sha256, known_answers=lambda: failing)
        self.assertEqual(self.hub.state()["artifacts"], before)
        self.assertEqual(self.structural(), [])

    def test_the_hub_refuses_a_part_that_is_not_on_the_product(self):
        fake = Fake(self.folder, reference=0.41, k=0.01, p=2)
        with self.assertRaisesRegex(Refused, "is not an item of product revision"):
            record_structure(self.hub, fake.path, self.product, self.spec(self.other),
                             sha256=fake.sha256, known_answers=lambda: PASSED)
        self.assertEqual(self.structural(), [])

    def test_the_hub_itself_refuses_a_report_whose_known_answers_failed(self):
        report = {"evidence": "simulated", "engine": {"name": "FieldCraft", "version": "0.9.0", "sha256": "x"},
                  "spec": {"revision": self.part, "feature": "side wall"},
                  "measurements": {"deflection_mm": 0.41, "max_displacement_mm": 0.45,
                                   "peak_von_mises_mpa": 40.0, "mesh_change_percent": 0.2},
                  "failed": None, "known_answers": {"passed": False, "cases": []}}
        path = self.folder / "made-up-report.json"
        path.write_text(json.dumps(report))
        digest = self.hub.add_artifact(path, "application/json").require().artifacts[0]
        refused = self.hub.record_structural(self.product, digest)
        self.assertFalse(refused.ok)
        self.assertIn("known-answer checks did not pass", refused.summary)
        self.assertEqual(self.structural(), [])


@unittest.skipUnless(ENGINE, "set LSH_FIELDCRAFT_TEST_BIN to the pinned release executable")
class RealEngine(unittest.TestCase):
    def test_known_answer_cases_pass_and_converge(self):
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            code = main(["--fieldcraft", str(Path(ENGINE)), "oracle"])
        report = json.loads(printed.getvalue())
        self.assertEqual(code, 0, report)
        self.assertEqual(report["evidence"], "simulated")
        self.assertEqual(len(report["cases"]), 12)
        self.assertEqual({case["case"].rsplit("_", 1)[1] for case in report["cases"]}, {"hex20", "tet10"})


@unittest.skipUnless(ENGINE, "set LSH_FIELDCRAFT_TEST_BIN to the pinned release executable")
class RealEngineTrial(HubCase):
    def test_a_thin_wall_trial_matches_the_plate_strip_answer(self):
        self.hub.open_experiment("wall-1", experiment()).require()
        report = record_simulation(self.hub, Path(ENGINE), "wall-1", "wall_2mm", BlockSpec.parse(WALL))
        self.assertIsNone(report["failed"])
        self.assertAlmostEqual(report["measurements"]["deflection_mm"] / wall_top(kind="tet10").reference, 1, delta=0.02)


if __name__ == "__main__":
    unittest.main()
