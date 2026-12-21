"""The SolidCraft design worker; set LSH_SOLIDCRAFT_TEST_BIN to also run the real engine (CI does)."""

import hashlib
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from lightspeed_agent import solidcraft

from .support import lsh_path
from .worker_loader import load_worker

worker = load_worker("solidcraft_worker")
ENGINE = os.environ.get("LSH_SOLIDCRAFT_TEST_BIN")
WORKER = pathlib.Path(__file__).resolve().parents[1] / "workers" / "solidcraft_worker.py"
# A 100 x 60 plate and a 20 x 20 lid, both `wall` thick.
SCRIPT = {"commands": [
    {"command": "parameters.add", "params": {"name": "wall", "expression": "10", "unit": "mm"}},
    {"command": "solid.box", "params": {"length": 100, "width": 60, "height": "wall", "body_name": "plate"}},
    {"command": "solid.box", "params": {"length": 20, "width": 20, "height": "wall", "corner": [200, 0, 0],
                                        "body_name": "lid"}},
]}


def work_area(folder, entry, parameters, files):
    work = pathlib.Path(folder)
    (work / "source").mkdir()
    for name, data in files.items():
        (work / "source" / name).write_bytes(data)
    (work / "request.json").write_text(json.dumps({"entry": entry, "parameters": parameters}))
    return work


class ParameterTest(unittest.TestCase):
    def test_lengths_and_angles_keep_their_unit_and_counts_are_bare(self):
        self.assertEqual(
            worker.parameters({"wall": {"value": "1", "unit": "in"}, "depth": {"value": "0.3", "unit": "cm"},
                               "angle": {"value": "30", "unit": "deg"}, "teeth": {"value": "12", "unit": "count"},
                               "scale": {"value": "0.5", "unit": "ratio"}}),
            {"wall": "1 in", "depth": "0.3 cm", "angle": "30 deg", "teeth": "12", "scale": "0.5"},
        )

    def test_an_unknown_unit_or_a_value_that_is_not_a_number_is_refused(self):
        with self.assertRaisesRegex(worker.Refused, "furlong"):
            worker.parameters({"wall": {"value": "1", "unit": "furlong"}})
        with self.assertRaisesRegex(worker.Refused, "not a decimal number"):
            worker.parameters({"wall": {"value": "1 + other", "unit": "mm"}})


class RefusalTest(unittest.TestCase):
    def test_the_design_worker_and_the_edit_worker_pin_the_same_solidcraft(self):
        # The worker file is pinned by its own hash and stands alone, so it repeats the constants.
        self.assertEqual((worker.SOLIDCRAFT_VERSION, worker.SOLIDCRAFT_SHA256),
                         (solidcraft.SOLIDCRAFT_VERSION, solidcraft.SOLIDCRAFT_SHA256))

    def test_a_wrong_argument_count_is_a_usage_error(self):
        self.assertEqual(worker.main(["solidcraft_worker.py", "/engine"]), 2)

    def test_a_binary_that_is_not_the_pin_never_runs(self):
        with tempfile.TemporaryDirectory() as folder:
            work = work_area(folder, "part.sc", {}, {"part.sc": b"design"})
            fake = work / "solidcraft-cli"
            fake.write_bytes(b"not the release")
            with patch.object(worker.subprocess, "run") as run:
                self.assertEqual(worker.main(["solidcraft_worker.py", str(fake), str(work)]), 1)
            run.assert_not_called()

    def test_an_entry_outside_the_source_or_of_another_kind_is_refused_before_solidcraft_runs(self):
        for entry, reason in (("../escape.sc", "outside"), ("main.py", "SolidCraft design")):
            with tempfile.TemporaryDirectory() as folder:
                work = work_area(folder, entry, {}, {"main.py": b"x"})
                with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run") as run:
                    with self.assertRaisesRegex(worker.Refused, reason):
                        worker.rebuild(pathlib.Path("/engine"), work)
                run.assert_not_called()


class EntryTest(unittest.TestCase):
    def test_materialize_uses_engine_parameter_expressions_and_saves_an_editable_copy(self):
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            (work / "parameters.json").write_text(json.dumps({
                "wall": {"value": "20", "unit": "mm"}, "d1": {"value": "40", "unit": "mm"},
            }))
            with patch.object(worker, "pinned"), patch.object(worker, "engine") as engine:
                self.assertEqual(worker.main(["solidcraft_worker.py", "/engine", folder, "--materialize"]), 0)
            work = work.resolve()
            engine.assert_called_once_with(pathlib.Path("/engine"), work, work, "run", "--in", "design.json",
                                           "--params-file", str(work / "expressions.json"), "--save", "editable.json")
            self.assertEqual(json.loads((work / "expressions.json").read_text()), {"wall": "20 mm", "d1": "40 mm"})

    def run_entry(self, entry, data, body_name="box", output_name="box"):
        commands, scripts = [], []

        def run(command, cwd, **_):
            commands.append(command)
            if command[command.index("--plugins-dir") + 2] == "run":
                scripts.append(json.loads(pathlib.Path(command[command.index("--plugins-dir") + 3]).read_text()))
            if "--json-out" in command:
                pathlib.Path(command[command.index("--json-out") + 1]).write_text(
                    json.dumps({"bodies": [{"name": body_name, "closed": True}]}))
            else:
                (cwd.parents[1] / "out" / f"{output_name}.step").write_text("step")
            return subprocess.CompletedProcess(command, 0, b"", b"")

        with tempfile.TemporaryDirectory() as folder:
            work = work_area(folder, entry, {}, {entry: data})
            with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run", side_effect=run):
                worker.rebuild(pathlib.Path("/engine"), work)
        return commands, scripts

    def test_a_design_saved_as_json_is_opened_as_a_design_not_run_as_a_script(self):
        design = {"format": "solidcraft/96", "name": "bracket", "units": "mm", "params": [], "features": []}
        (evaluate, export), [script] = self.run_entry("bracket.json", json.dumps(design).encode())
        self.assertEqual(pathlib.Path(evaluate[evaluate.index("--in") + 1]).name, "bracket.json")
        self.assertEqual(pathlib.Path(export[export.index("--in") + 1]).name, "bracket.json")
        self.assertEqual([step["command"] for step in script["commands"]], ["file.export"])

    def test_a_command_script_is_still_run_as_a_script(self):
        script = {"commands": [{"command": "solid.box", "params": {"length": 1, "width": 1, "height": 1}}]}
        (evaluate, export), [ran] = self.run_entry("part.json", json.dumps(script).encode())
        self.assertNotIn("--in", evaluate)
        self.assertNotIn("--in", export)
        self.assertEqual([step["command"] for step in ran["commands"]], ["solid.box", "file.export"])

    def test_export_uses_the_original_body_selector_and_a_normalized_output_file(self):
        design = {"format": "solidcraft/96", "params": [], "features": []}
        for body, output in (("_Plate", "_Plate"), ("Body1 (2)", "Body1_2"), (" é / ", "Body"),
                             ("A" * 65 + " (2)", "A" * 64)):
            with self.subTest(body=body):
                _, [script] = self.run_entry("part.json", json.dumps(design).encode(), body, output)
                params = script["commands"][0]["params"]
                self.assertEqual(params["bodies"], [body])
                self.assertEqual(pathlib.Path(params["path"]).name, f"{output}.step")

    def test_json_that_is_neither_a_design_nor_a_script_never_runs(self):
        for data in (b'{"format": "other/1"}', b'{"format": "solidcraft/x"}', b"[]", b"not json", b"\xff"):
            with tempfile.TemporaryDirectory() as folder:
                work = work_area(folder, "part.json", {}, {"part.json": data})
                with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run") as run:
                    with self.assertRaises(worker.Refused):
                        worker.rebuild(pathlib.Path("/engine"), work)
                run.assert_not_called()

    def assert_collision_before_export(self, first, second):
        commands = []

        def run(command, cwd, **_):
            commands.append(command)
            pathlib.Path(command[command.index("--json-out") + 1]).write_text(json.dumps(
                {"bodies": [{"name": first, "closed": True}, {"name": second, "closed": True}]}))
            return subprocess.CompletedProcess(command, 0, b"", b"")

        design = {"format": "solidcraft/96", "name": "plates", "units": "mm", "params": [], "features": []}
        with tempfile.TemporaryDirectory() as folder:
            work = work_area(folder, "plates.json", {}, {"plates.json": json.dumps(design).encode()})
            with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run", side_effect=run):
                with self.assertRaisesRegex(worker.Refused, "ignoring case"):
                    worker.rebuild(pathlib.Path("/engine"), work)
            self.assertFalse((work / "out").exists())
        self.assertEqual(len(commands), 1)

    def test_two_bodies_whose_names_differ_only_in_case_are_refused_before_any_export(self):
        self.assert_collision_before_export("Plate", "plate")

    def test_two_bodies_with_colliding_normalized_names_are_refused_before_any_export(self):
        self.assert_collision_before_export("Body1 (2)", "body1_2")
        self.assert_collision_before_export("A" * 64 + "x", "A" * 64 + "y")

    def test_the_linux_and_the_mac_release_binaries_are_both_pinned_and_nothing_else(self):
        with tempfile.TemporaryDirectory() as folder:
            fake = pathlib.Path(folder) / "solidcraft-cli"
            fake.write_bytes(b"stand-in")
            digest = hashlib.sha256(b"stand-in").hexdigest()
            with self.assertRaises(worker.Refused):
                worker.pinned(fake)
            with patch.object(worker, "_PINNED", {digest}):
                worker.pinned(fake)
        self.assertEqual(worker._PINNED, {worker.SOLIDCRAFT_SHA256, worker.SOLIDCRAFT_MACOS_SHA256})


class ContainedTest(unittest.TestCase):
    def test_a_script_naming_a_file_outside_the_source_never_runs(self):
        for params in ({"path": "/etc/passwd"}, {"path": "../../escape.step"}, {"path": "~/x.step"},
                       {"items": [{"url": "https://example.com/x.step"}]}, {"path": "a\\b.step"}):
            script = {"commands": [{"command": "file.export", "params": params}]}
            with tempfile.TemporaryDirectory() as folder:
                work = work_area(folder, "part.json", {}, {"part.json": json.dumps(script).encode()})
                with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run") as run:
                    with self.assertRaisesRegex(worker.Refused, "outside the source tree"):
                        worker.rebuild(pathlib.Path("/engine"), work)
                run.assert_not_called()

    def test_a_command_outside_the_design_never_runs(self):
        for step in ({"command": "plugin.install"}, {"command": " Plugin.Install "}, {"id": "STORAGE.get"},
                     {"command": "solid.box", "id": "plugin.install"}):
            script = {"commands": [{**step, "params": {"name": "x"}}]}
            with tempfile.TemporaryDirectory() as folder:
                work = work_area(folder, "part.json", {}, {"part.json": json.dumps(script).encode()})
                with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run") as run:
                    with self.assertRaisesRegex(worker.Refused, "outside the design"):
                        worker.rebuild(pathlib.Path("/engine"), work)
                run.assert_not_called()

    def test_each_run_is_in_a_fresh_copy_of_the_source_tree(self):
        script = {"commands": [{"id": "solid.box", "params": {"length": 1, "width": 1, "height": 1}}]}
        with tempfile.TemporaryDirectory() as folder:
            work = work_area(folder, "part.json", {}, {"part.json": json.dumps(script).encode()})
            folders = []

            def run(command, cwd, **_):
                folders.append(cwd)
                (cwd / "part.json").write_text("changed")
                if "--json-out" in command:
                    pathlib.Path(command[command.index("--json-out") + 1]).write_text(
                        json.dumps({"bodies": [{"name": "box", "closed": True}]}))
                else:
                    (work / "out" / "box.step").write_text("step")
                return subprocess.CompletedProcess(command, 0, b"", b"")

            with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run", side_effect=run):
                worker.rebuild(pathlib.Path("/engine"), work)
            self.assertEqual([path.name for path in folders], ["eval", "run"])
            self.assertEqual(json.loads((work / "source" / "part.json").read_text()), script)

    def test_a_relative_file_and_an_expression_pass(self):
        worker.contained([{"command": "parameters.add",
                           "params": {"name": "wall", "expression": "10", "comment": "see https://example.com"}},
                          {"command": "file.import", "params": {"path": "rev..2/bracket.step"}},{"command": "file.import", "params": {"path": "parts/bracket.step"}},
                          {"command": "solid.box", "params": {"length": "wall / 2", "width": 1, "height": 1}}])

    def test_symlink_trees_and_excess_source_fail_before_the_engine(self):
        for case in ("source-link", "out-link", "file-link", "size"):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as folder:
                root = pathlib.Path(folder)
                (root / "work").mkdir()
                work = work_area(root / "work", "part.sc", {}, {"part.sc": b"design"})
                outside = root / "outside"
                outside.mkdir()
                (outside / "secret").write_text("private")
                if case == "source-link":
                    shutil.rmtree(work / "source")
                    (work / "source").symlink_to(outside, target_is_directory=True)
                elif case == "out-link":
                    (work / "out").symlink_to(outside, target_is_directory=True)
                elif case == "file-link":
                    (work / "source" / "linked").symlink_to(outside / "secret")
                else:
                    (work / "source" / "part.sc").write_bytes(b"x" * (worker.MAX_SOURCE_BYTES + 1))
                with patch.object(worker, "pinned"), patch.object(worker.subprocess, "run") as run:
                    with self.assertRaises(worker.Refused):
                        worker.rebuild(pathlib.Path("/engine"), work)
                run.assert_not_called()

    def test_engine_has_a_private_environment_and_hard_resource_limits(self):
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            with patch.dict(os.environ, {"CUSTOMER_TEST_TOKEN": "private"}):
                program = """
import mmap, os, pathlib, resource, sys
assert 'CUSTOMER_TEST_TOKEN' not in os.environ
assert os.environ['HOME'] == os.environ['TMPDIR'] == os.environ['XDG_DATA_HOME']
assert pathlib.Path(os.environ['HOME']) == pathlib.Path.cwd() / 'tmp'
assert resource.getrlimit(resource.RLIMIT_CPU) == (100, 100)
assert resource.getrlimit(resource.RLIMIT_NOFILE) == (128, 128)
limit, hard = resource.getrlimit(resource.RLIMIT_FSIZE)
assert limit == hard and hard < 65 * 1024 * 1024
with open('file', 'wb') as handle:
    try:
        os.ftruncate(handle.fileno(), hard + 1)
    except OSError:
        pass
    else:
        sys.exit('file cap did not apply')
if sys.platform.startswith('linux'):
    assert resource.getrlimit(resource.RLIMIT_AS) == (2**31, 2**31)
    try:
        with mmap.mmap(-1, 2**31 + 1):
            sys.exit('memory cap did not apply')
    except OSError:
        pass
elif sys.platform == 'darwin':
    assert os.environ['MallocNanoZone'] == '0'
    cap = (34 if os.uname().machine == 'x86_64' else 8) << 30
    assert resource.getrlimit(resource.RLIMIT_AS) == (cap, cap)
"""
                # Python's -c comes before the CLI arguments expected by the adapter.
                executable = work / "probe"
                executable.write_text(f"#!{sys.executable}\n{program}")
                executable.chmod(0o700)
                worker.engine(executable, work, work)

    def test_command_count_and_null_path_are_refused(self):
        command = {"command": "solid.box"}
        with self.assertRaisesRegex(worker.Refused, "at most"):
            worker.contained([command] * (worker.MAX_COMMANDS + 1))
        with self.assertRaisesRegex(worker.Refused, "outside the source tree"):
            worker.contained([{"command": "file.import", "params": {"path": "part.step\0"}}])


@unittest.skipUnless(ENGINE, "set LSH_SOLIDCRAFT_TEST_BIN to the pinned release executable")
class RealEngine(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        cls.design = pathlib.Path(cls.folder.name) / "plate.sc"
        script = pathlib.Path(cls.folder.name) / "plate.json"
        script.write_text(json.dumps(SCRIPT))
        subprocess.run([ENGINE, "run", str(script), "--save", str(cls.design), "--quiet"],
                       check=True, capture_output=True, timeout=120)
        # The same design as JSON, as the browser editor's document.export gives it.
        cls.json_design = pathlib.Path(cls.folder.name) / "plate_design.json"
        subprocess.run([ENGINE, "run", str(script), "--save", str(cls.json_design), "--quiet"],
                       check=True, capture_output=True, timeout=120)

    @classmethod
    def tearDownClass(cls):
        cls.folder.cleanup()

    def rebuild(self, folder, entry, files, wall=None):
        work = work_area(folder, entry, {"wall": wall} if wall else {}, files)
        self.assertEqual(worker.main(["solidcraft_worker.py", ENGINE, str(work)]), 0)
        return {path.name: path.read_bytes() for path in (work / "out").iterdir()}

    def test_each_body_is_an_output_and_the_same_size_gives_the_same_bytes(self):
        native = {"plate.sc": self.design.read_bytes()}
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second, \
                tempfile.TemporaryDirectory() as third:
            inch = self.rebuild(first, "plate.sc", native, {"value": "1", "unit": "in"})
            self.assertEqual(sorted(inch), ["lid.step", "plate.step"])
            self.assertEqual(inch, self.rebuild(second, "plate.sc", native, {"value": "25.4", "unit": "mm"}))
            self.assertNotEqual(inch, self.rebuild(third, "plate.sc", native, {"value": "20", "unit": "mm"}))

    def test_a_design_saved_as_json_rebuilds_to_the_same_bytes_as_the_native_file(self):
        self.assertTrue(self.json_design.read_text().lstrip().startswith('{\n  "format": "solidcraft/'))
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            native = self.rebuild(first, "plate.sc", {"plate.sc": self.design.read_bytes()},
                                  {"value": "1", "unit": "in"})
            saved = self.rebuild(second, "plate.json", {"plate.json": self.json_design.read_bytes()},
                                 {"value": "1", "unit": "in"})
        self.assertEqual(native, saved)

    def test_a_command_script_rebuilds_too(self):
        with tempfile.TemporaryDirectory() as folder:
            outputs = self.rebuild(folder, "plate.json", {"plate.json": json.dumps(SCRIPT).encode()},
                                   {"value": "5", "unit": "mm"})
        self.assertEqual(sorted(outputs), ["lid.step", "plate.step"])

    def test_an_angle_for_a_length_is_refused_and_nothing_is_written(self):
        with tempfile.TemporaryDirectory() as folder:
            work = work_area(folder, "plate.sc", {"wall": {"value": "30", "unit": "deg"}},
                             {"plate.sc": self.design.read_bytes()})
            self.assertEqual(worker.main(["solidcraft_worker.py", ENGINE, str(work)]), 1)
            self.assertFalse((work / "out").exists())

    def test_a_count_for_a_length_is_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            work = work_area(folder, "plate.sc", {"wall": {"value": "3", "unit": "count"}},
                             {"plate.sc": self.design.read_bytes()})
            self.assertEqual(worker.main(["solidcraft_worker.py", ENGINE, str(work)]), 1)
            self.assertFalse((work / "out").exists())

    def test_the_hub_rebuilds_a_submission_and_its_reader_measures_each_body(self):
        with tempfile.TemporaryDirectory() as folder:
            root = pathlib.Path(folder)
            (root / "src").mkdir()
            (root / "src" / "plate.sc").write_bytes(self.design.read_bytes())
            declaration = root / "solidcraft-worker.json"
            declaration.write_text(json.dumps({
                "name": "solidcraft", "version": worker.SOLIDCRAFT_VERSION,
                "command": [sys.executable, str(WORKER), str(pathlib.Path(ENGINE).resolve())],
                "pin": [str(WORKER)], "sandbox": "none", "timeout_seconds": 280}))
            spec = root / "spec.json"
            spec.write_text(json.dumps({
                "entry": "plate.sc", "parameters": {"wall": {"value": "1", "unit": "in"}},
                "outputs": {"plate": "plate", "lid": "lid"},
                "base_revisions": {"plate": None, "lid": None},
                "predictions": {"plate": {"volume_mm3": "152400", "bbox_mm": ["100", "60", "25.4"]},
                                "lid": {"volume_mm3": "10160", "bbox_mm": ["20", "20", "25.4"]}}}))
            lsh = [lsh_path(), f"--root={root / 'data'}", "--tenant=acme", "--actor=agent-1"]
            for part in ("plate", "lid"):
                subprocess.run([*lsh, "create-part", part, part], check=True, capture_output=True)
            done = subprocess.run([*lsh, f"--design-worker={declaration}", "design", "submit", str(spec),
                                   "--source", str(root / "src")], capture_output=True, text=True, timeout=600)
            self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
            submitted = json.loads(done.stdout)["metadata"]
            self.assertEqual(submitted["worker"]["name"], "solidcraft")
            self.assertTrue(submitted["predictions_hold"], submitted)
            rebuilt = subprocess.run([*lsh, f"--design-worker={declaration}", "design", "rebuild",
                                      submitted["submission"]], capture_output=True, text=True, timeout=600)
            self.assertEqual(rebuilt.returncode, 0, rebuilt.stdout + rebuilt.stderr)


if __name__ == "__main__":
    unittest.main()
