"""FieldCraft worker contract; set LSH_FIELDCRAFT_TEST_BIN to also run the known-answer cases on the real engine."""

import contextlib
import io
import json
import math
import os
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

from lightspeed_agent.fieldcraft import (
    ANALYSIS_COMMANDS, ALUMINIUM, DFM_CELLS, MAX_CONVERGENCE_CHANGE, DFM_COMMANDS, BlockSpec, FieldCraftError, Worker, bar_peak_stress,
    cantilever_frequency, clamped_floor, cantilever_stress, cantilever_tip, check, dfm, file_digest, flat_faces,
    held_faces, loaded_face, main, material_from, patch_planes, plate_spans, record_simulation, record_structure, round_faces, thin_sections, unplaced_faces,
    section_size, wall_top,
)
from lightspeed_agent.hub import HubError, Refused
from lightspeed_agent.research import RunnerError

from .support import HubCase

ENGINE = os.environ.get("LSH_FIELDCRAFT_TEST_BIN")
STEP_FIXTURES = Path(__file__).resolve().parents[2] / "crates" / "harness-geometry" / "tests" / "fixtures"

# The L-bracket fixture as FieldCraft 0.9.0 reads it (geometry.bodies), trimmed to what the DFM check uses:
# an 8 mm base from z 0 to 8 and an 8 mm wall from x 0 to 8.
L_BRACKET = {"name": "Part-1", "bbox": [[0.0, 0.0, 0.0], [60.0, 25.0, 50.0]], "vertices": [
    {"name": "|".join(f"F1:face:{face}" for face in faces.split("|")), "point": point} for faces, point in (
        ("0|5|6", [0, 0, 0]), ("0|5|7", [0, 25, 0]), ("0|1|7", [60, 25, 0]), ("0|1|6", [60, 0, 0]),
        ("1|2|7", [60, 25, 8]), ("1|2|6", [60, 0, 8]), ("2|3|7", [8, 25, 8]), ("2|3|6", [8, 0, 8]),
        ("3|4|7", [8, 25, 50]), ("3|4|6", [8, 0, 50]), ("4|5|7", [0, 25, 50]), ("4|5|6", [0, 0, 50]))]}
# Its thin sections as inspect_geometry reports them: each held only where it meets the other.
L_SECTIONS = [
    {"id": "floor-ea651ad6", "kind": "floor", "thickness_mm": 8.0, "span_mm": [52.0, 25.0],
     "centre_mm": [34.0, 12.5, 4.0], "normal": [0.0, 0.0, 1.0],
     "span_directions": [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0]], "attached": [[True, False], [False, False]]},
    {"id": "wall-9033f76a", "kind": "wall", "thickness_mm": 8.0, "span_mm": [42.0, 25.0],
     "centre_mm": [4.0, 12.5, 29.0], "normal": [1.0, 0.0, 0.0],
     "span_directions": [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]], "attached": [[True, False], [False, False]]},
]
# The fin fixture's 2 mm way, as inspect_geometry reports it: standing 40 mm on its base.
FIN = {"id": "wall-30ddd28c", "kind": "wall", "thickness_mm": 2.0, "span_mm": [40.0, 5.0],
       "centre_mm": [0.0, 0.0, 30.0], "normal": [1.0, 0.0, 0.0],
       "span_directions": [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]], "attached": [[True, False], [False, False]]}

# A stand-in MCP server. Every number it returns is reference × (1 − k / n^p) for the mesh's
# smallest division count n, or the inverse of its finest element size.
FAKE = textwrap.dedent('''\
    import json, sys, time
    MODE, COMMANDS, REFERENCE, K, P, BODY = {mode!r}, {commands!r}, {reference!r}, {k!r}, {p!r}, {body!r}
    LOG = {log!r}
    n, sized = 1, False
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
        if name == "execute":
            with open(LOG, "a") as log:
                log.write(json.dumps(arguments) + "\\n")
        if name == "list_commands":
            reply(message["id"], [{{"id": command}} for command in COMMANDS])
        elif MODE == "hang":
            time.sleep(60)
        elif MODE == "fail":
            reply(message["id"], "no such set", error=True)
        elif MODE == "hang_solve" and arguments["command"] == "solve.static":
            time.sleep(60)
        elif MODE == "hang_fine" and arguments["command"] == "solve.static" and n > 1:
            time.sleep(60)
        elif MODE == "too_big_fine" and arguments["command"] == "solve.static" and n > 1:
            reply(message["id"], "the factorization needs more than max_factor_entries", error=True)
        elif MODE == "too_big" and arguments["command"] == "solve.static":
            reply(message["id"], "the factorization needs more than max_factor_entries", error=True)
        elif MODE == "probe_fails" and arguments["command"] == "solve.probe":
            reply(message["id"], "a probe takes at most 10000 nodes", error=True)
        elif MODE == "no_split" and arguments["command"] == "geometry.face.split":
            reply(message["id"], "the datum plane does not cross the face", error=True)
        elif MODE == "partial_split_err" and arguments["command"] == "geometry.face.split" and arguments["params"]["name"] == "patch1":
            reply(message["id"], "boolean split topology error", error=True)
        elif MODE == "singular" and arguments["command"] == "solve.static":
            reply(message["id"], "stiffness matrix is singular / unconstrained", error=True)
        elif MODE == "notify_spam" and arguments["command"] == "solve.static":
            for _ in range(100):
                print(json.dumps({{"jsonrpc": "2.0", "method": "notifications/progress", "params": {{}}}}), flush=True)
                time.sleep(0.05)
        elif MODE == "crash_stderr" and arguments["command"] == "solve.static":
            sys.stderr.write("fatal kernel panic: out of memory\\n")
            sys.stderr.flush()
            sys.exit(2)
        elif MODE == "huge_mesh" and arguments["command"] == "mesh.tet.generate":
            reply(message["id"], {{"bodies": [{{"nodes": 1000000}}]}})
        else:
            if arguments["command"] == "mesh.block":
                n = min(arguments["params"]["divisions"])
            if arguments["command"] == "mesh.size.set":
                n, sized = 1 / arguments["params"]["size"], True
            if arguments["command"] == "mesh.tet.generate" and not sized:
                n = 1 / arguments["params"]["size"]
            if arguments["command"] == "geometry.bodies":
                reply(message["id"], [json.loads(BODY)])
                continue
            value = REFERENCE * (1 - K / n ** P)
            reply(message["id"], {{"nodes": [{{"displacement": [value] * 3, "stress": [value] * 6}}],
                                   "max_von_mises": {{"value": value}}, "max_displacement": {{"value": abs(value)}},
                                   "frequencies": [value]}})
''')


class Fake:
    def __init__(self, folder: Path, mode="solve", commands=ANALYSIS_COMMANDS, reference=1.0, k=0.0, p=2):
        self.path = folder / "fieldcraft-cli"
        self.log = folder / "commands.jsonl"
        self.path.write_text(f"#!{sys.executable}\n" + FAKE.format(
            mode=mode, commands=list(commands), reference=reference, k=k, p=p, body=json.dumps(L_BRACKET),
            log=str(self.log)))
        self.path.chmod(0o700)
        self.sha256 = file_digest(self.path)
        # macOS checks a new executable file the first time it is launched (about 0.4 s, measured), and
        # that is not the engine's answering time. Launch it once here, with no input, so that the
        # timeouts in the tests measure only the stand-in. It reads nothing, so it logs nothing.
        subprocess.run([str(self.path)], stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=60)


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
        with self.assertRaisesRegex(FieldCraftError, "did not finish solve.static"):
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

    def simulate(self, arm, change=None, experiment="wall-1", mode_k=0.01):
        """Solves WALL with `change` on `arm`, by a stand-in engine that gives the block its own answer."""
        raw = {**WALL, **(change or {})}
        fake = Fake(self.folder, reference=0.41 * raw["loads"][0]["force_n"][0] / raw["size_mm"][0], k=mode_k, p=2)
        return record_simulation(self.hub, fake.path, experiment, arm, BlockSpec.parse(raw), sha256=fake.sha256,
                                 known_answers=lambda: PASSED)

    def pushed(self, force, thickness=2):
        return {"loads": [{"face": "zmax", "force_n": [force, 0, 0]}], "size_mm": [thickness, 20, 40]}

    def test_the_same_block_solved_again_is_one_result_not_another_trial(self):
        self.simulate("wall_2mm")
        before = self.artifacts()
        # Another mesh, name or number of modes does not make it another block.
        for change in ({}, {"divisions": [3, 6, 30]}, {"element": "hex20"}, {"feature": "wall"}, {"modes": 0}):
            with self.subTest(change=change), self.assertRaisesRegex(RunnerError, "is one result, not another trial"):
                self.simulate("wall_2mm", change)
        self.assertEqual((len(self.trials()), self.artifacts()), (1, before))
        self.assertEqual(self.simulate("wall_2mm", self.pushed(30))["attempt"], 2)

    def test_a_block_whose_mesh_did_not_converge_can_be_solved_again(self):
        self.assertIn("did not converge", self.simulate("wall_2mm", mode_k=0.5)["failed"])
        self.assertIsNone(self.simulate("wall_2mm", {"divisions": [4, 8, 40]})["failed"])

    def test_the_block_must_be_the_one_the_arm_names(self):
        with self.assertRaisesRegex(RunnerError, "arm wall_3mm has thickness 3, but the block has 2"):
            self.simulate("wall_3mm")
        self.simulate("wall_3mm", self.pushed(20, thickness=3))
        spec = experiment()
        spec["arms"] = {"wall_2mm": {"thickness_mm": "2", "force_n": "20"}, "wall_3mm": {"thickness_mm": "3 mm", "force_n": "20"}}
        self.hub.open_experiment("units", spec).require()
        with self.assertRaisesRegex(RunnerError, "'3 mm', which is not a plain number"):
            self.simulate("wall_3mm", self.pushed(20, thickness=3), "units")
        with self.assertRaisesRegex(RunnerError, "force_n 20, but the block has 5"):
            self.simulate("wall_2mm", self.pushed(5), "units")
        spec["arms"] = {"wall_2mm": {"thickness": "2", "path": "climb"}, "wall_3mm": {"thickness": "2", "path": "up"}}
        self.hub.open_experiment("paths", spec).require()
        with self.assertRaisesRegex(RunnerError, "the arms differ in path, which a block cannot show"):
            self.simulate("wall_2mm", experiment="paths")
        self.assertEqual(len(self.trials()), 1)

    def test_the_arms_are_compared_on_the_same_cases(self):
        # A tenth of the force on the thicker wall once read as a 90% improvement.
        self.simulate("wall_2mm")
        with self.assertRaisesRegex(RunnerError, "trial 1 on arm wall_2mm was solved for another case.*in loads"):
            self.simulate("wall_3mm", self.pushed(2, thickness=3))
        with self.assertRaisesRegex(RunnerError, "differ in size_mm"):
            self.simulate("wall_3mm", {"size_mm": [3, 20, 20]})
        with self.assertRaisesRegex(RunnerError, "differ in material"):
            self.simulate("wall_3mm", {"size_mm": [3, 20, 40], "material": {**WALL["material"], "young_mpa": 200000}})
        for force in (20, 30, 40):
            if force != 20:
                self.simulate("wall_2mm", self.pushed(force))
            self.simulate("wall_3mm", self.pushed(force, thickness=3))
        candidate = self.hub.conclude_experiment("wall-1").require().metadata["conclusion"]["candidates"][0]
        self.assertEqual(candidate["counted"], 3)
        self.assertAlmostEqual(candidate["improvement_percent"], 100 / 3, places=6)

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

    def test_the_hub_refuses_peak_stress_as_an_experiment_metric_when_it_is_opened(self):
        for name, spec in (("stress-primary", experiment(primary="peak_von_mises_mpa")),
                           ("stress-limit", experiment(limits=[{"metric": "peak_von_mises_mpa", "max": 50}]))):
            spec["metrics"]["peak_von_mises_mpa"] = {"unit": "MPa", "better": "lower"}
            result = self.hub.open_experiment(name, spec)
            self.assertFalse(result.ok)
            self.assertIn("does not converge", result.summary)
            self.assertIsNone(self.hub.experiment(name))

    def test_refuses_an_unknown_arm_or_experiment(self):
        fake = Fake(self.folder)
        with self.assertRaisesRegex(RunnerError, "no arm"):
            record_simulation(self.hub, fake.path, "wall-1", "wall_9mm", BlockSpec.parse(WALL),
                              sha256=fake.sha256, known_answers=lambda: PASSED)
        with self.assertRaisesRegex(RunnerError, "not open"):
            record_simulation(self.hub, fake.path, "wall-2", "wall_2mm", BlockSpec.parse(WALL),
                              sha256=fake.sha256, known_answers=lambda: PASSED)


class StructureCase(HubCase):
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


class Structure(StructureCase):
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


class DfmCheck(unittest.TestCase):
    def setUp(self):
        self.folder = Path(tempfile.mkdtemp(prefix="lsh-fc-test-"))
        self.addCleanup(lambda: __import__("shutil").rmtree(self.folder, ignore_errors=True))
        self.step = self.folder / "part.step"
        self.step.write_bytes(b"ISO-10303-21;")

    def run_check(self, sections=L_SECTIONS, tolerance=None, **fake):
        engine = self.engine = Fake(self.folder, commands=DFM_COMMANDS, **fake)
        return dfm(engine.path, self.step, {"metadata": {"thin_sections": sections}}, ALUMINIUM, 100.0, tolerance,
                   sha256=engine.sha256, known_answers=lambda: PASSED)

    def test_each_section_is_pushed_on_its_own_face_with_the_part_held_on_its_base(self):
        report = self.run_check(tolerance=0.5)
        self.assertEqual((report["evidence"], report["advisory"]), ("simulated", True))
        self.assertEqual(report["held_faces"], ["F1:face:0"])
        self.assertIn("never blocks", report["assumptions"][0])
        found = {finding["id"]: finding for finding in report["findings"]}
        self.assertEqual(found["wall-9033f76a"]["loaded_face"], "F1:face:3")
        self.assertEqual(found["wall-9033f76a"]["force_direction"], [-1.0, 0.0, 0.0])
        # The stand-in moves every node by 1 mm on each axis, so the push direction reads -1 mm.
        self.assertAlmostEqual(found["wall-9033f76a"]["deflection_mm"], -1.0)
        self.assertTrue(found["wall-9033f76a"]["converged"])
        self.assertTrue(found["wall-9033f76a"]["exceeds_tolerance"])
        # The floor's underside is the held base: the cut presses it into the support.
        self.assertEqual(report["skipped"], [{"section": "floor-ea651ad6", "reason":
                                              "it rests on the held base, so the cut presses it into the support"}])

    def commands(self, command: str) -> list[dict]:
        lines = self.engine.log.read_text().splitlines()
        return [call["params"] for call in map(json.loads, lines) if call["command"] == command]

    def test_the_force_acts_on_a_patch_at_the_free_edge_not_the_whole_face(self):
        report = self.run_check()
        self.assertTrue(report["findings"][0]["contact_patch"])
        # The wall is held at its foot (z 8), so the patch is the top 6 mm, 6 mm wide about its middle.
        planes = [(d["by"]["point"], d["by"]["normal"]) for d in self.commands("geometry.datum")][:3]
        self.assertEqual(planes, [([4.0, 12.5, 44.0], [0.0, 0.0, 1.0]), ([4.0, 9.5, 29.0], [0.0, 1.0, 0.0]),
                                  ([4.0, 15.5, 29.0], [-0.0, -1.0, -0.0])])
        cut = [s for s in self.commands("model.set.create") if s["name"] == "cut"]
        self.assertEqual(cut[0]["geometry"], [{"body": "Part-1", "face": "split:patch2:b"}])

    def test_a_face_the_patch_cannot_be_cut_from_is_pushed_whole(self):
        report = self.run_check(mode="no_split")
        self.assertFalse(report["findings"][0]["contact_patch"])
        cut = [s for s in self.commands("model.set.create") if s["name"] == "cut"]
        self.assertEqual(cut[0]["geometry"][0]["face"], "F1:face:3")

    def test_only_a_second_whole_face_push_on_one_face_is_dropped(self):
        whole = {key: value for key, value in L_SECTIONS[1].items() if key not in ("span_directions", "attached")}
        report = self.run_check(sections=[L_SECTIONS[1], {**whole, "id": "wall-a"}])
        self.assertEqual([(f["id"], f["contact_patch"]) for f in report["findings"]],
                         [("wall-9033f76a", True), ("wall-a", False)])
        report = self.run_check(sections=[L_SECTIONS[1], {**L_SECTIONS[1], "id": "wall-a"}], mode="no_split")
        self.assertEqual([f["id"] for f in report["findings"]], ["wall-9033f76a"])
        self.assertIn("same whole face", report["skipped"][-1]["reason"])

    def test_the_patch_sits_at_the_free_edge_away_from_the_held_one(self):
        # The fin is narrower than the patch, so it is cut at its own sides.
        sides = [([0.0, -2.5, 30.0], [0.0, 1.0, 0.0]), ([0.0, 2.5, 30.0], [0.0, -1.0, 0.0])]
        self.assertEqual(patch_planes(FIN, 6.0), [([0.0, 0.0, 44.0], [0.0, 0.0, 1.0])] + sides)
        flipped = {**FIN, "attached": [[False, True], [False, False]]}
        self.assertEqual(patch_planes(flipped, 6.0), [([0.0, 0.0, 16.0], [0.0, 0.0, -1.0])] + sides)
        held_round = {**L_SECTIONS[1], "attached": [[True, True], [True, True]]}
        self.assertEqual(len(patch_planes(held_round, 6.0)), 4)
        # Held nowhere on its edges (on a pedestal underneath, say): still pushed at an edge, the longest way.
        loose = {**L_SECTIONS[1], "attached": [[False, False], [False, False]]}
        self.assertEqual(patch_planes(loose, 6.0)[0], ([4.0, 12.5, 14.0], [0.0, 0.0, -1.0]))
        # A wall shorter than the patch is cut at its foot, so the force stays off the base its face runs into.
        stub = {**FIN, "span_mm": [4.0, 5.0], "centre_mm": [0.0, 0.0, 12.0]}
        self.assertEqual(patch_planes(stub, 6.0)[0], ([0.0, 0.0, 10.0], [0.0, 0.0, 1.0]))
        # A hole at the middle moves the centre onto material, but the patch is placed from the rectangle.
        holed = {**L_SECTIONS[1], "centre_mm": [4.0, 12.5, 40.0], "middle_mm": [4.0, 12.5, 29.0]}
        self.assertEqual(patch_planes(holed, 6.0), patch_planes(L_SECTIONS[1], 6.0))
        parsed = thin_sections({"thin_sections": [holed]})[0]
        self.assertEqual((parsed["centre_mm"], parsed["middle_mm"]), ([4.0, 12.5, 40.0], [4.0, 12.5, 29.0]))
        older = {key: value for key, value in L_SECTIONS[1].items() if key not in ("span_directions", "attached")}
        self.assertEqual(patch_planes(thin_sections({"thin_sections": [older]})[0], 6.0), [])

    def test_a_section_the_engine_cannot_solve_is_reported_not_checked(self):
        report = self.run_check(mode="too_big")
        self.assertEqual(report["findings"], [])
        reasons = {entry["section"]: entry["reason"] for entry in report["skipped"]}
        self.assertIn("max_factor_entries", reasons["wall-9033f76a"])
        # Every coarser mesh was tried before giving up.
        self.assertEqual(len(self.commands("solve.static")), len(DFM_CELLS))

    def test_a_mesh_too_big_for_the_solver_is_not_solved(self):
        report = self.run_check(mode="huge_mesh")
        self.assertEqual(self.commands("solve.static"), [])
        self.assertIn("degrees of freedom", report["skipped"][-1]["reason"])

    def test_a_failed_probe_skips_that_section_and_the_check_still_reports(self):
        report = self.run_check(sections=[L_SECTIONS[1], {**L_SECTIONS[1], "id": "wall-a"}], mode="probe_fails")
        self.assertEqual(report["findings"], [])
        self.assertEqual([entry["section"] for entry in report["skipped"]], ["wall-9033f76a", "wall-a"])
        self.assertIn("10000 nodes", report["skipped"][0]["reason"])

    def test_a_leftover_piece_of_a_plate_is_meshed_by_the_plate(self):
        # The gusset's main piece and a small piece the reader left beside it along the slanted edge.
        main = {"id": "wall-main", "kind": "wall", "thickness_mm": 2.0, "span_mm": [30.9, 30.8],
                "centre_mm": [18.0, 0.0, 18.8], "normal": [0.0, 1.0, 0.0],
                "span_directions": [[0.0, 0.0, 1.0], [1.0, 0.0, 0.0]], "attached": [[False, True], [True, False]]}
        leftover = {**main, "id": "wall-left", "span_mm": [7.3, 6.2], "centre_mm": [36.5, 0.0, 10.3]}
        # A separate pocket floor 1 mm past the leftover, across a wall: their enclosing circles overlap.
        apart = {**leftover, "id": "wall-apart", "centre_mm": [43.7, 0.0, 10.3]}
        behind = {**leftover, "id": "wall-behind", "centre_mm": [36.5, 5.0, 10.3]}
        self.assertEqual(plate_spans(thin_sections({"thin_sections": [main, leftover, apart, behind]})),
                         {"wall-main": 30.8, "wall-left": 30.8, "wall-apart": 6.2, "wall-behind": 6.2})
        # The spans are centred on the middle of the piece, not on its probe point.
        probed = {**leftover, "id": "wall-probed", "centre_mm": [40.0, 0.0, 10.3], "middle_mm": [36.5, 0.0, 10.3]}
        self.assertEqual(plate_spans(thin_sections({"thin_sections": [main, probed]})),
                         {"wall-main": 30.8, "wall-probed": 30.8})
        wall = {**L_SECTIONS[1], "span_mm": [42.0, 60.0]}
        report = self.run_check(sections=[wall, {**wall, "id": "wall-left", "span_mm": [6.0, 6.0],
                                                 "centre_mm": [4.0, 12.5, 45.0], "middle_mm": [4.0, 12.5, 45.0]}])
        self.assertEqual(len(report["findings"]), 2, report)
        sizes = {call["size"] for call in self.commands("mesh.size.set") if call["name"] == "section"}
        self.assertEqual(sizes, {section_size(wall, cells) for cells in DFM_CELLS[:2]})

    def test_a_floor_whose_only_flat_face_is_the_held_base_is_not_pushed(self):
        under_wall = {**L_SECTIONS[0], "id": "floor-x", "centre_mm": [4.0, 12.5, 4.0]}
        report = self.run_check(sections=[under_wall])
        self.assertEqual(report["skipped"], [{"section": "floor-x", "reason": "the only flat face beside it is the held base"}])
        self.assertEqual(self.commands("solve.static"), [])

    def test_a_wall_turned_about_z_is_still_found_and_pushed_across(self):
        turn = math.radians(30)

        def rotate(point):
            x, y, z = point
            return [x * math.cos(turn) - y * math.sin(turn), x * math.sin(turn) + y * math.cos(turn), z]
        points = [rotate(v["point"]) for v in L_BRACKET["vertices"]]
        body = {"bbox": [[min(p[a] for p in points) for a in range(3)], [max(p[a] for p in points) for a in range(3)]],
                "vertices": [{**v, "point": p} for v, p in zip(L_BRACKET["vertices"], points)]}
        faces, size = flat_faces(body)
        wall = {**L_SECTIONS[1], "centre_mm": rotate(L_SECTIONS[1]["centre_mm"]),
                "normal": rotate(L_SECTIONS[1]["normal"])}
        face, side = loaded_face(faces, wall, size)
        self.assertEqual((face["face"], side), ("F1:face:3", 1))

    def test_a_face_in_another_coplanar_faces_cutout_is_the_one_pushed(self):
        def face(name, low, high):
            return {"face": name, "normal": [0.0, 0.0, 1.0], "offset": 8.0, "low": low, "high": high}
        faces = [face("F1:face:0", [0, 0, 8], [60, 25, 8]), face("F1:face:1", [20, 5, 8], [30, 15, 8])]
        island = {**L_SECTIONS[0], "centre_mm": [25.0, 10.0, 4.0]}
        self.assertEqual(loaded_face(faces, island, 60.0)[0]["face"], "F1:face:1")

    def test_only_faces_lying_wholly_on_the_base_are_held(self):
        tilt = 0.0005
        relief = {"face": "F1:face:1", "normal": [0.0, -math.sin(tilt), math.cos(tilt)], "offset": 0.0,
                  "low": [20, 0, 0], "high": [40, 25, 25 * math.sin(tilt)]}
        foot = {"face": "F1:face:0", "normal": [0.0, 0.0, 1.0], "offset": 0.0, "low": [0, 0, 0], "high": [10, 25, 0]}
        self.assertEqual(held_faces([foot, relief], 0.0, 60.0), ["F1:face:0"])

    def test_a_section_that_moves_with_the_mesh_is_not_converged(self):
        report = self.run_check(k=0.5, p=1)
        self.assertEqual([finding["converged"] for finding in report["findings"]], [False])

    def test_a_solve_that_times_out_skips_that_section_and_the_check_still_reports(self):
        engine = Fake(self.folder, mode="hang_solve", commands=DFM_COMMANDS)
        sections = L_SECTIONS + [{**L_SECTIONS[1], "id": "wall-a"}]
        report = dfm(engine.path, self.step, {"thin_sections": sections}, ALUMINIUM, 100.0, sha256=engine.sha256,
                     timeout_s=0.5, known_answers=lambda: PASSED)
        self.assertEqual(report["findings"], [])
        reasons = {entry["section"]: entry["reason"] for entry in report["skipped"]}
        self.assertIn("did not finish solve.static within 0.5 s", reasons["wall-9033f76a"])
        self.assertIn("did not finish solve.static within 0.5 s", reasons["wall-a"])
        # A fresh engine for each try: the coarser meshes were tried, and the next section still ran.
        solves = [line for line in engine.log.read_text().splitlines() if '"solve.static"' in line]
        self.assertEqual(len(solves), 2 * len(DFM_CELLS))

    def test_coarse_meshes_that_agree_after_the_fine_ones_time_out_are_not_converged(self):
        engine = Fake(self.folder, mode="hang_fine", commands=DFM_COMMANDS)
        report = dfm(engine.path, self.step, {"thin_sections": [L_SECTIONS[1]]}, ALUMINIUM, 100.0,
                     sha256=engine.sha256, timeout_s=0.5, known_answers=lambda: PASSED)
        found = report["findings"][0]
        self.assertEqual((found["mesh_cells"], found["mesh_change"]), ([4, 6], 0.0))
        self.assertFalse(found["converged"])
        self.assertIn("12 divisions: FieldCraft did not finish solve.static within 0.5 s", found["finer_unsolved"])
        self.assertIsNone(self.run_check()["findings"][0]["finer_unsolved"])

    def test_meshes_within_a_micrometre_of_each_other_have_converged(self):
        # Far more than 1% apart, but by under a micrometre: no machining decision can turn on the difference.
        stiff = self.run_check(sections=[L_SECTIONS[1]], reference=0.001, k=2.0)["findings"][0]
        self.assertGreater(stiff["mesh_change"], MAX_CONVERGENCE_CHANGE)
        self.assertLess(stiff["mesh_change_mm"], 0.001)
        self.assertTrue(stiff["converged"])
        # Unless the declared tolerance falls between them: then the difference decides the verdict.
        split = self.run_check(sections=[L_SECTIONS[1]], tolerance=0.0005, reference=0.001, k=2.0)["findings"][0]
        self.assertFalse(split["converged"])
        self.assertTrue(self.run_check(sections=[L_SECTIONS[1]], tolerance=0.02, reference=0.001,
                                       k=2.0)["findings"][0]["converged"])
        # Under a tolerance of 2 µm, a tenth of it is the most the meshes may differ by.
        self.assertFalse(self.run_check(sections=[L_SECTIONS[1]], tolerance=0.002, reference=0.001,
                                        k=2.0)["findings"][0]["converged"])
        loose = self.run_check(sections=[L_SECTIONS[1]], reference=0.01, k=2.0)["findings"][0]
        self.assertGreater(loose["mesh_change_mm"], 0.001)
        self.assertFalse(loose["converged"])

    def test_a_deflection_nearer_the_tolerance_than_its_mesh_change_is_not_converged(self):
        found = self.run_check(sections=[L_SECTIONS[1]], reference=1.0, k=0.02)["findings"][0]
        change, deflection = found["mesh_change_mm"], abs(found["deflection_mm"])
        self.assertLessEqual(found["mesh_change"], MAX_CONVERGENCE_CHANGE)
        # Both meshes are under this tolerance, but a finer mesh could cross it.
        near = self.run_check(sections=[L_SECTIONS[1]], tolerance=deflection + change / 2, reference=1.0, k=0.02)
        self.assertFalse(near["findings"][0]["converged"])
        far = self.run_check(sections=[L_SECTIONS[1]], tolerance=deflection + 2 * change, reference=1.0, k=0.02)
        self.assertTrue(far["findings"][0]["converged"])

    def test_coarser_meshes_past_ones_too_big_for_the_solver_can_be_converged(self):
        # The solver cannot take the finer meshes at all, so the pair after them is the finest it can check.
        found = self.run_check(mode="too_big_fine")["findings"][0]
        self.assertEqual(found["mesh_cells"], [4, 6])
        self.assertTrue(found["converged"])
        self.assertIn("12 divisions: ", found["finer_unsolved"])
        self.assertIn("max_factor_entries", found["finer_unsolved"])

    def test_a_section_with_no_flat_face_on_either_side_is_skipped(self):
        floating = {**L_SECTIONS[1], "id": "wall-x", "centre_mm": [30.0, 12.5, 29.0]}
        report = self.run_check(sections=[floating])
        self.assertEqual(report["findings"], [])
        self.assertEqual(report["skipped"][0]["section"], "wall-x")

    def test_a_part_without_thin_sections_starts_no_engine(self):
        report = dfm(self.folder / "missing", self.step, {"thin_sections": []}, ALUMINIUM, 100.0,
                     known_answers=lambda: PASSED)
        self.assertEqual((report["findings"], report["skipped"]), ([], []))

    def test_nothing_is_checked_when_the_known_answers_fail(self):
        failed = {"passed": False, "cases": [{"case": "thin_floor_centre_tet10", "passed": False}]}
        with self.assertRaisesRegex(FieldCraftError, "thin_floor_centre_tet10"):
            dfm(self.folder / "missing", self.step, {"thin_sections": L_SECTIONS}, ALUMINIUM, 100.0,
                known_answers=lambda: failed)

    def test_reads_thin_sections_from_the_tool_result_the_stored_report_or_the_report(self):
        for report in ({"metadata": {"thin_sections": L_SECTIONS}}, {"primary": {"thin_sections": L_SECTIONS}},
                       {"thin_sections": L_SECTIONS}):
            self.assertEqual([s["id"] for s in thin_sections(report)], ["floor-ea651ad6", "wall-9033f76a"])
        for report in ({"metadata": {"features": []}}, [], {"thin_sections": [{"id": "a"}]},
                       {"thin_sections": [{**L_SECTIONS[0], "thickness_mm": 0}]}):
            with self.assertRaises(FieldCraftError):
                thin_sections(report)

    def test_the_material_is_declared_not_guessed(self):
        aluminium = {"young_mpa": 69000, "poisson": 0.33, "density_t_per_mm3": 2.7e-9}
        self.assertEqual(material_from(aluminium), ALUMINIUM)
        for raw in ({**aluminium, "poisson": 0.5}, {"young_mpa": 69000, "poisson": 0.33}, {**aluminium, "young_mpa": -1}):
            with self.assertRaises(FieldCraftError):
                material_from(raw)
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            code = main(["--fieldcraft", str(self.folder / "missing"), "dfm", "--step", str(self.step), "--report",
                         str(self.step), "--force-n", "100", "--material", "aluminium"])
        self.assertEqual((code, json.loads(printed.getvalue())["status"]), (1, "refused"))

    def test_partial_face_split_error_rolls_back_to_whole_face(self):
        report = self.run_check(mode="partial_split_err")
        self.assertEqual(len(report["findings"]), 1)
        self.assertFalse(report["findings"][0]["contact_patch"])
        cut = [s for s in self.commands("model.set.create") if s["name"] == "cut"]
        self.assertEqual(cut[0]["geometry"][0]["face"], "F1:face:3")

    def test_singular_solver_error_does_not_retry_all_coarser_meshes(self):
        report = self.run_check(mode="singular")
        self.assertEqual(report["findings"], [])
        self.assertEqual(len(self.commands("solve.static")), 1)
        self.assertIn("singular", report["skipped"][-1]["reason"].lower())

    def test_monotonic_timeout_stops_notification_spam_and_crash_captures_stderr(self):
        from lightspeed_agent.fieldcraft import TimedOut

        spam = Fake(self.folder, mode="notify_spam")
        with Worker(spam.path, self.folder, sha256=spam.sha256, timeout_s=0.3) as worker:
            started = time.monotonic()
            with self.assertRaises(TimedOut):
                worker.execute("solve.static", {"step": "Load"})
            # The stand-in sends progress for 5 s. A clock that restarted on each message would wait all of it.
            self.assertLess(time.monotonic() - started, 2.5)

        crash = Fake(self.folder, mode="crash_stderr")
        with Worker(crash.path, self.folder, sha256=crash.sha256, timeout_s=2.0) as worker:
            with self.assertRaisesRegex(FieldCraftError, "fatal kernel panic"):
                worker.execute("solve.static", {"step": "Load"})

    def test_large_and_negative_deflection_warnings_and_balanced_clamping_loads(self):
        from lightspeed_agent.fieldcraft import simulate

        # Wall thickness is 8 mm; reference 5.0 gives deflection -5.0 mm (both > 0.5*8 and negative).
        report = self.run_check(sections=[L_SECTIONS[1]], reference=5.0)
        finding = report["findings"][0]
        self.assertTrue(finding["large_deflection_warning"])
        self.assertTrue(finding["negative_deflection_warning"])
        self.assertTrue(finding["converged"])

        # Balanced opposing clamping loads are accepted and solved.
        clamped = BlockSpec.parse({
            **WALL,
            "supports": [{"face": "zmin", "type": "fixed"}],
            "loads": [
                {"face": "xmin", "force_n": [100, 0, 0]},
                {"face": "xmax", "force_n": [-100, 0, 0]},
            ],
        })
        engine = Fake(self.folder, reference=0.1, k=0.5, p=1)
        sim = simulate(engine.path, clamped, sha256=engine.sha256)
        self.assertIn("between 1x and 2x divisions", sim["failed"])


# A stand-in engine that moves each loaded face as told, so the worker's own sums are what is tested.
MOVES = textwrap.dedent('''\
    #!{python}
    import json, sys
    MOVES, COMMANDS = {moves!r}, {commands!r}
    for line in sys.stdin:
        message = json.loads(line)
        if "id" not in message:
            continue
        if message["method"] == "initialize":
            print(json.dumps({{"id": message["id"], "result": {{}}}}), flush=True)
            continue
        name, arguments = message["params"]["name"], message["params"]["arguments"]
        if name == "list_commands":
            reply = [{{"id": command}} for command in COMMANDS]
        elif arguments["command"] == "solve.probe":
            reply = {{"nodes": [{{"displacement": MOVES[arguments["params"]["set"]]}}]}}
        else:
            farthest = max(sum(c * c for c in move) ** 0.5 for move in MOVES.values())
            reply = {{"max_displacement": {{"value": farthest}}, "max_von_mises": {{"value": 50.0}}}}
        content = [{{"type": "text", "text": json.dumps(reply)}}]
        print(json.dumps({{"id": message["id"], "result": {{"content": content}}}}), flush=True)
''')
CUT = {"face": "zmax", "force_n": [0, 50, 0]}
JAWS = [{"face": "xmin", "force_n": [1000, 0, 0]}, {"face": "xmax", "force_n": [-1000, 0, 0]}]


class LoadedFaces(StructureCase):
    """How far each loaded face moved is what counts, however many loads there are."""

    def moved(self, loads, moves):
        engine = self.folder / "fieldcraft-cli"
        engine.write_text(MOVES.format(python=sys.executable, moves=moves, commands=list(ANALYSIS_COMMANDS)))
        engine.chmod(0o700)
        spec = BlockSpec.parse({**WALL, "revision": self.part, "loads": loads, "modes": 0,
                                "supports": [{"face": "zmin", "type": "fixed"}]})
        return record_structure(self.hub, engine, self.product, spec, sha256=file_digest(engine),
                                known_answers=lambda: PASSED)

    def requirement(self, limit):
        policy = self.folder / "policy.json"
        policy.write_text(json.dumps({"offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["agent-1"]}))
        self.hub.command(["offer", "policy", str(policy)]).require()
        path = self.folder / "requirement.json"
        path.write_text(json.dumps({
            "product": "stand", "statement": f"The side wall moves at most {limit} mm.", "source": "brief",
            "method": "analysis", "check": {"check": "deflection_at_most", "feature": "side wall", "mm": limit}}))
        added = self.hub.command(["requirement", "add", str(path)]).require().metadata["requirement"]
        self.hub.command(["requirement", "confirm", added]).require()

    def state(self):
        self.hub.command(["requirement", "check", self.product])
        [row] = self.hub.command(["requirement", "matrix", self.product]).metadata["requirements"]
        return row["state"]

    def test_a_clamp_does_not_make_a_wall_that_moves_too_far_pass(self):
        self.requirement("0.02")
        alone = self.moved([CUT], {"zmax": [0, 0.03, 0]})
        self.assertAlmostEqual(alone["measurements"]["deflection_mm"], 0.03)
        self.assertEqual(self.state(), "failed")
        # The same cut, held between two jaws whose faces do not move: once 0.01 mm, and verified.
        self.moved([CUT, *JAWS], {"zmax": [0, 0.03, 0], "xmin": [0, 0, 0], "xmax": [0, 0, 0]})
        self.assertEqual(self.state(), "failed")
        # And with jaws that squeeze the part by more than the cut moves it.
        squeezed = self.moved([CUT, *JAWS], {"zmax": [0, 0.03, 0], "xmin": [0.1, 0, 0], "xmax": [-0.1, 0, 0]})
        self.assertAlmostEqual(squeezed["measurements"]["deflection_mm"], 0.1)
        self.assertEqual(self.state(), "failed")
        self.moved([CUT, *JAWS], {"zmax": [0, 0.015, 0], "xmin": [0.01, 0, 0], "xmax": [-0.01, 0, 0]})
        self.assertEqual(self.state(), "verified_by_analysis")

    def test_the_largest_movement_does_not_depend_on_the_forces_cancelling(self):
        moves = {"xmin": [0.1, 0, 0], "xmax": [-0.1, 0, 0]}
        for force in (-1000, -999.9):
            report = self.moved([JAWS[0], {"face": "xmax", "force_n": [force, 0, 0]}], moves)
            self.assertAlmostEqual(report["measurements"]["deflection_mm"], 0.1)
            self.assertTrue(report["converged"])
        # A slanting force moves a wall mostly the way it is weak: the whole movement counts.
        slanted = self.moved([{"face": "zmax", "force_n": [10, 0, 10]}], {"zmax": [0.4, 0, 0.001]})
        self.assertAlmostEqual(slanted["measurements"]["deflection_mm"], 0.4, places=5)
        stored = json.loads(self.hub.artifact(slanted["report"]))
        [face] = stored["meshes"][1]["loaded_faces"]
        self.assertEqual(face["face"], "zmax")
        self.assertAlmostEqual(face["along_force_mm"], 0.401 / math.sqrt(2))


class RoundBase(unittest.TestCase):
    # The round fin fixture as FieldCraft 0.9.0 reads it: a disc base (face 1) bounded by one circle, whose
    # only corner is the seam vertex it shares with the side (face 0), and a fin standing on its top.
    BODY = {"vertices": [
        {"name": "F1:face:0|F1:face:1", "point": [15.0, 0.0, 0.0]},
        {"name": "F1:face:0|F1:face:2", "point": [15.0, 0.0, 10.0]},
        {"name": "F1:face:2|F1:face:3|F1:face:6", "point": [0.38, -2.67, 10.0]}]}

    def unplaced(self, centres):
        return unplaced_faces(self.BODY, [], lambda face: {"from": "centroid", "point": centres.get(face, [0.0, 0.0, 5.0])})

    def test_a_disc_at_the_lowest_z_is_held(self):
        unplaced = self.unplaced({"F1:face:1": [0.0, 0.0, 0.0], "F1:face:2": [0.0, 0.0, 10.0]})
        self.assertEqual(held_faces(round_faces(unplaced, [0.0, 0.0, 1.0], 50.0), 0.0, 50.0), ["F1:face:1"])

    def test_a_dome_touching_the_lowest_z_on_its_rim_is_not_held(self):
        unplaced = self.unplaced({"F1:face:1": [0.0, 0.0, 3.0]})
        self.assertEqual(held_faces(round_faces(unplaced, [0.0, 0.0, 1.0], 50.0), 0.0, 50.0), [])

    def test_a_hole_wall_centred_on_its_axis_is_not_a_round_face(self):
        unplaced = unplaced_faces(self.BODY, [], lambda face: {"from": "circle", "point": [0.0, 0.0, 0.0]})
        self.assertEqual(unplaced, {})

    def test_a_base_with_a_hole_off_centre_is_bounded_by_its_rim_not_its_centroid(self):
        # A Ø30 disc with a Ø12 hole 7 mm off centre, as FieldCraft 0.9.0 reads it, but with its seam on the far
        # side: the area centroid is 1.33 mm from the rim's centre, so the circle through the seam missed a
        # 2.7 mm strip of the rim beside the hole.
        body = {"vertices": [{"name": "F1:face:0|F1:face:1", "point": [-15.0, 0.0, 0.0]},
                             {"name": "F1:face:1|F1:face:3", "point": [1.0, 0.0, 0.0]}],
                "edges": [{"name": "F1:face:0|F1:face:1", "length": 2 * math.pi * 15},
                          {"name": "F1:face:1|F1:face:3", "length": 2 * math.pi * 6}]}
        replies = {"F1:face:1": {"from": "centroid", "point": [-1.3333, 0.0, 0.0]},
                   "F1:face:0": {"from": "circle", "point": [0.0, 0.0, 2.5]},
                   "F1:face:3": {"from": "circle", "point": [7.0, 0.0, 2.5]}}
        [base] = round_faces(unplaced_faces(body, [], replies.get), [0.0, 0.0, 1.0], 30.0)
        self.assertEqual(base["centre"], [0.0, 0.0, 0.0])
        self.assertAlmostEqual(base["radius"], 15.0)
        floor = {"thickness_mm": 2.0, "centre_mm": [14.0, 0.0, 1.0], "normal": [0.0, 0.0, 1.0]}
        self.assertEqual(loaded_face([base], floor, 30.0, sides=(-1,))[0]["face"], "F1:face:1")
        self.assertIsNone(loaded_face([base], {**floor, "centre_mm": [15.5, 0.0, 1.0]}, 30.0, sides=(-1,)))
        # Without its rim the face falls back to the circle round its centroid, which misses that strip.
        del body["edges"]
        [fallback] = round_faces(unplaced_faces(body, [], replies.get), [0.0, 0.0, 1.0], 30.0)
        self.assertIsNone(loaded_face([fallback], floor, 30.0, sides=(-1,)))

    def test_a_rim_split_at_a_seam_bounds_the_base_and_a_bore_inside_it_does_not(self):
        # The Ø30 rim in two arcs, each half the circumference, around the Ø12 bore 7 mm off centre.
        body = {"vertices": [{"name": "F1:face:0|F1:face:1", "point": [-15.0, 0.0, 0.0]},
                             {"name": "F1:face:0|F1:face:1", "point": [15.0, 0.0, 0.0]},
                             {"name": "F1:face:1|F1:face:3", "point": [1.0, 0.0, 0.0]}],
                "edges": [{"name": "F1:face:0|F1:face:1", "length": math.pi * 15},
                          {"name": "F1:face:0|F1:face:1~1", "length": math.pi * 15},
                          {"name": "F1:face:1|F1:face:3", "length": 2 * math.pi * 6}]}
        replies = {"F1:face:1": {"from": "centroid", "point": [-1.3333, 0.0, 0.0]},
                   "F1:face:0": {"from": "circle", "point": [0.0, 0.0, 2.5]},
                   "F1:face:3": {"from": "circle", "point": [7.0, 0.0, 2.5]}}
        [base] = round_faces(unplaced_faces(body, [], replies.get), [0.0, 0.0, 1.0], 30.0)
        self.assertEqual(base["centre"], [0.0, 0.0, 0.0])
        self.assertAlmostEqual(base["radius"], 15.0)
        # With only one arc of the rim, the bore is a whole circle but does not hold the face's corners.
        body["edges"].pop(1)
        [fallback] = round_faces(unplaced_faces(body, [], replies.get), [0.0, 0.0, 1.0], 30.0)
        self.assertEqual(fallback["centre"], [-1.3333, 0.0, 0.0])

    def test_a_floor_resting_on_a_round_base_finds_it_behind(self):
        faces = round_faces(self.unplaced({"F1:face:1": [0.0, 0.0, 0.0]}), [0.0, 0.0, 1.0], 50.0)
        floor = {"thickness_mm": 2.0, "centre_mm": [3.0, 4.0, 1.0], "normal": [0.0, 0.0, 1.0]}
        self.assertEqual(loaded_face(faces, floor, 50.0, sides=(-1,))[0]["face"], "F1:face:1")
        self.assertIsNone(loaded_face(faces, {**floor, "centre_mm": [0.0, 0.0, 6.0]}, 50.0, sides=(-1,)))
        self.assertIsNone(loaded_face(faces, {**floor, "centre_mm": [20.0, 0.0, 1.0]}, 50.0, sides=(-1,)))
        # Inside the disc's box but outside the disc: not on it.
        self.assertIsNone(loaded_face(faces, {**floor, "centre_mm": [12.0, 12.0, 1.0]}, 50.0, sides=(-1,)))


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
    def test_the_l_bracket_wall_bends_and_its_base_floor_rests_on_the_support(self):
        report = dfm(Path(ENGINE), STEP_FIXTURES / "l_bracket.step", {"thin_sections": L_SECTIONS}, ALUMINIUM, 100.0)
        found = {finding["id"]: finding for finding in report["findings"]}
        self.assertTrue(report["known_answers"]["passed"])
        self.assertTrue(all(finding["converged"] for finding in report["findings"]), report["findings"])
        # 100 N at the top of the 8 x 42 x 25 mm wall: near the 0.034 mm of F L^3 / 3 E I for an end load,
        # plus the give of the base under it. The floor rests on the held base.
        self.assertTrue(found["wall-9033f76a"]["contact_patch"])
        self.assertGreater(found["wall-9033f76a"]["deflection_mm"], 0.03)
        self.assertLess(found["wall-9033f76a"]["deflection_mm"], 0.042)
        self.assertEqual([entry["section"] for entry in report["skipped"]], ["floor-ea651ad6"])

    def test_a_fin_pushed_at_its_tip_bends_like_a_cantilever(self):
        report = dfm(Path(ENGINE), STEP_FIXTURES / "fin.step", {"thin_sections": [FIN]}, ALUMINIUM, 100.0,
                     known_answers=lambda: PASSED)
        fin = report["findings"][0]
        self.assertTrue(fin["converged"], fin)
        # F L^3 / 3 E I is 9.3 mm for 100 N at the very tip of a 2 x 5 x 40 mm fin; the patch's middle is 3 mm
        # lower (7.3 mm at 37 mm), and the base gives a little under it.
        self.assertGreater(fin["deflection_mm"], 6.5)
        self.assertLess(fin["deflection_mm"], 9.3)

    def test_a_fin_on_a_round_base_is_held_by_the_base(self):
        fin = {"id": "wall-b89abf3a", "kind": "wall", "thickness_mm": 2.0, "span_mm": [40.0, 5.0],
               "centre_mm": [0.0, 0.0, 30.0], "middle_mm": [0.0, 0.0, 30.0], "normal": [0.866025403784329, 0.5, 0.0],
               "span_directions": [[0.0, 0.0, 1.0], [-0.5, 0.866025403784329, 0.0]],
               "attached": [[True, False], [False, False]]}
        report = dfm(Path(ENGINE), STEP_FIXTURES / "round_fin.step", {"thin_sections": [fin]}, ALUMINIUM, 100.0,
                     known_answers=lambda: PASSED)
        self.assertEqual(report["skipped"], [])
        found = report["findings"][0]
        # As the straight fin: 7.3 mm at the patch's middle by F a^3 / 3 E I, and the base gives a little.
        self.assertGreater(found["deflection_mm"], 6.5)
        self.assertLess(found["deflection_mm"], 9.3)

    def test_a_round_web_above_the_base_is_pushed_on_its_disc(self):
        web = {"id": "floor-25b8cf5f", "kind": "floor", "thickness_mm": 2.0,
               "span_mm": [19.95184726672197, 19.90369453344394], "centre_mm": [0.3295183608809449, 0.0, 11.0],
               "middle_mm": [0.0, 0.024076366639016022, 11.0], "normal": [0.0, 0.0, 1.0],
               "span_directions": [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0]], "attached": [[True, True], [True, True]]}
        report = dfm(Path(ENGINE), STEP_FIXTURES / "round_web.step", {"thin_sections": [web]}, ALUMINIUM, 100.0,
                     known_answers=lambda: PASSED)
        self.assertEqual(report["skipped"], [])
        found = report["findings"][0]
        self.assertEqual(found["loaded_face"], "F1:face:8")
        # A clamped disc 20 mm across and 2 mm thick moves P a^2 / 16 pi D = 0.0039 mm under 100 N at its centre;
        # the patch spreads the load, and the block round it gives a little.
        self.assertGreater(found["deflection_mm"], 0.002)
        self.assertLess(found["deflection_mm"], 0.006)

    def test_a_1_mm_wall_is_solved_on_meshes_sized_by_its_span(self):
        wall = {"id": "wall-1mm", "kind": "wall", "thickness_mm": 1.0, "centre_mm": [0.0, 0.0, 20.0],
                "middle_mm": [0.0, 0.0, 20.0], "normal": [1.0, 0.0, 0.0], "span_mm": [20.0, 20.0],
                "span_directions": [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], "attached": [[False, False], [True, False]]}
        report = dfm(Path(ENGINE), STEP_FIXTURES / "thin_wall.step", {"thin_sections": [wall]}, ALUMINIUM, 100.0,
                     known_answers=lambda: PASSED)
        found = report["findings"][0]
        self.assertTrue(found["converged"], found)
        # F a^3 / 3 E I is 1.42 mm for 100 N at the patch's middle, 17 mm up a 1 x 20 mm cantilever.
        self.assertGreater(found["deflection_mm"], 1.3)
        self.assertLess(found["deflection_mm"], 1.7)

    def test_a_1_mm_pocket_floor_is_solved_on_meshes_sized_by_its_span(self):
        floor = {"id": "floor-1mm", "kind": "floor", "thickness_mm": 1.0, "centre_mm": [0.0, 0.0, 10.5],
                 "normal": [0.0, 0.0, 1.0], "span_mm": [30.0, 30.0],
                 "span_directions": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], "attached": [[True, True], [True, True]]}
        report = dfm(Path(ENGINE), STEP_FIXTURES / "thin_floor.step", {"thin_sections": [floor]}, ALUMINIUM, 100.0,
                     known_answers=lambda: PASSED)
        found = report["findings"][0]
        self.assertTrue(found["converged"], found)
        # 0.0056 P a^2 / D is 0.078 mm for 100 N at a point in the middle of a clamped 30 mm square, 1 mm thick;
        # spread over the 6 mm patch it is a little less.
        self.assertGreater(abs(found["deflection_mm"]), 0.06)
        self.assertLess(abs(found["deflection_mm"]), 0.078)

    def test_a_plate_held_on_its_underside_is_not_solved(self):
        plate = {"id": "floor-plate", "kind": "floor", "thickness_mm": 10.0, "centre_mm": [-35.0, 0.0, 0.0],
                 "normal": [0.0, 0.0, 1.0]}
        report = dfm(Path(ENGINE), STEP_FIXTURES / "plate_with_hole.step", {"thin_sections": [plate]},
                     ALUMINIUM, 100.0)
        self.assertEqual([entry["section"] for entry in report["skipped"]], ["floor-plate"], report["skipped"])

    def test_a_thin_wall_trial_matches_the_plate_strip_answer(self):
        self.hub.open_experiment("wall-1", experiment()).require()
        report = record_simulation(self.hub, Path(ENGINE), "wall-1", "wall_2mm", BlockSpec.parse(WALL))
        self.assertIsNone(report["failed"])
        self.assertAlmostEqual(report["measurements"]["deflection_mm"] / wall_top(kind="tet10").reference, 1, delta=0.02)


if __name__ == "__main__":
    unittest.main()
