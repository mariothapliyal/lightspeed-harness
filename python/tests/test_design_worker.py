"""The build123d design worker: the parts that need no CAD kernel."""

import importlib.util
import json
import pathlib
import tempfile
import unittest

try:
    import build123d
except ImportError:  # pragma: no cover - the usual case in CI
    build123d = None

_PATH = pathlib.Path(__file__).resolve().parents[1] / "workers" / "build123d_worker.py"
_SPEC = importlib.util.spec_from_file_location("build123d_worker", _PATH)
worker = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(worker)

HEADER = (
    "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('Open CASCADE Model'),'2;1');\n"
    "FILE_NAME('Open CASCADE Shape Model','{time}',('Author'),(\n"
    "    'Open CASCADE'),'Open CASCADE STEP processor 7.9','build123d',\n  'Unknown');\n"
    "FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n#1 = X('2026-12-02T10:00:00');\n"
)


class NormaliseTest(unittest.TestCase):
    def test_two_exports_at_different_times_become_the_same_text(self):
        first = worker._normalise(HEADER.format(time="2026-12-02T10:00:00"))
        second = worker._normalise(HEADER.format(time="2027-01-15T23:59:59"))
        self.assertEqual(first, second)
        self.assertIn("'1970-01-01T00:00:00'", first)

    def test_only_the_header_time_is_changed(self):
        text = worker._normalise(HEADER.format(time="2026-12-02T10:00:00"))
        self.assertIn("#1 = X('2026-12-02T10:00:00');", text)
        self.assertIn("'Open CASCADE Shape Model'", text)
        self.assertIn("'build123d'", text)

    def test_text_with_no_header_is_left_alone(self):
        self.assertEqual(worker._normalise("DATA;\n#1 = X();\n"), "DATA;\n#1 = X();\n")


class ParameterTest(unittest.TestCase):
    def test_lengths_reach_the_script_in_millimetres(self):
        self.assertEqual(
            worker.parameters({
                "wall": {"value": "1", "unit": "in"},
                "depth": {"value": "0.3", "unit": "cm"},
                "span": {"value": "1.2", "unit": "m"},
                "hole": {"value": "8", "unit": "mm"},
                "angle": {"value": "30", "unit": "deg"},
            }),
            {"wall": 25.4, "depth": 3.0, "span": 1200.0, "hole": 8.0, "angle": 30.0},
        )

    def test_a_count_or_a_ratio_reaches_the_script_as_a_bare_number(self):
        # The hub asks for "count" or "ratio" where a parameter has no unit.
        self.assertEqual(
            worker.parameters({
                "teeth": {"value": "12", "unit": "count"},
                "scale": {"value": "0.5", "unit": "ratio"},
            }),
            {"teeth": 12.0, "scale": 0.5},
        )

    def test_a_unit_the_worker_does_not_convert_is_refused_before_anything_runs(self):
        with self.assertRaises(ValueError):
            worker.parameters({"wall": {"value": "1", "unit": "furlong"}})
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            (work / "source").mkdir()
            (work / "request.json").write_text(
                '{"entry": "main.py", "parameters": {"wall": {"value": "1", "unit": "ft"}}}'
            )
            (work / "source" / "main.py").write_text("raise SystemExit('ran')")
            self.assertEqual(worker.main(["build123d_worker.py", str(work)]), 2)


_STANDIN = importlib.util.spec_from_file_location(
    "standin_design_worker", _PATH.parent / "standin_design_worker.py"
)
standin = importlib.util.module_from_spec(_STANDIN)
_STANDIN.loader.exec_module(standin)


class StandInTest(unittest.TestCase):
    def test_an_output_name_that_leaves_the_output_folder_is_refused(self):
        for name in ("../escaped", "/tmp/escaped", "a/b", ""):
            with tempfile.TemporaryDirectory() as folder:
                work = pathlib.Path(folder)
                (work / "source").mkdir()
                (work / "out").mkdir()
                (work / "request.json").write_text('{"entry": "design.json", "parameters": {}}')
                (work / "source" / "design.json").write_text(json_text({"outputs": {name: "block"}}))
                self.assertEqual(standin.main(["standin_design_worker.py", str(work)]), 1, name)
                self.assertEqual(list(work.rglob("*.step")), [], name)


def json_text(value):
    import json

    return json.dumps(value)


@unittest.skipUnless(build123d, "build123d is not installed")
class RebuildTest(unittest.TestCase):
    def rebuild(self, folder, wall):
        work = pathlib.Path(folder)
        (work / "source").mkdir()
        (work / "out").mkdir()
        (work / "source" / "main.py").write_text(
            "from build123d import Box, Cylinder\n"
            "w = PARAMETERS['wall']\n"
            "OUTPUTS = {'plate': Box(100, 60, w) - Cylinder(10, w)}\n"
        )
        (work / "request.json").write_text(json.dumps({"entry": "main.py", "parameters": {"wall": wall}}))
        self.assertEqual(worker.main(["build123d_worker.py", str(work)]), 0)
        return (work / "out" / "plate.step").read_bytes()

    def test_the_same_source_gives_the_same_bytes_and_units_reach_the_script(self):
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            inch = self.rebuild(first, {"value": "1", "unit": "in"})
            self.assertEqual(inch, self.rebuild(second, {"value": "25.4", "unit": "mm"}))
            box = build123d.import_step(str(pathlib.Path(first) / "out" / "plate.step")).bounding_box()
            self.assertAlmostEqual(box.size.Z, 25.4, places=6)


class UsageTest(unittest.TestCase):
    def test_a_wrong_argument_count_is_a_usage_error(self):
        self.assertEqual(worker.main(["build123d_worker.py"]), 2)

    def test_an_entry_outside_the_source_tree_is_refused_before_anything_runs(self):
        with tempfile.TemporaryDirectory() as folder:
            work = pathlib.Path(folder)
            (work / "source").mkdir()
            (work / "request.json").write_text('{"entry": "../escape.py", "parameters": {}}')
            (work / "escape.py").write_text("raise SystemExit('ran')")
            self.assertEqual(worker.main(["build123d_worker.py", str(work)]), 2)


if __name__ == "__main__":
    unittest.main()
