"""Both real design engines on one hub: SolidCraft by default, build123d when a caller names it.

Set LSH_SOLIDCRAFT_TEST_BIN and install build123d to run it (CI does both).
"""

import importlib.util
import json
import os
import pathlib
import sys
import unittest

from .support import HubCase
from . import test_design_context_preflight

WORKERS = pathlib.Path(__file__).resolve().parents[1] / "workers"
SOLIDCRAFT = os.environ.get("LSH_SOLIDCRAFT_TEST_BIN")
SOLID = {"commands": [{"command": "solid.box", "params": {"length": 60, "width": 40, "height": 10,
                                                         "body_name": "Plate"}}]}
# A ring of holes whose sizes follow an equation: a program, not a list of features.
SCRIPT = """\
import math
from build123d import Box, Cylinder, Pos

plate = Box(60, 40, 10)
for i in range(8):
    angle = 2 * math.pi * i / 8
    plate -= Pos(15 * math.cos(angle), 15 * math.sin(angle), 0) * Cylinder(4 + 0.5 * math.sin(angle), 10)
OUTPUTS = {"Plate": plate}
"""


@unittest.skipUnless(SOLIDCRAFT and importlib.util.find_spec("build123d"),
                     "needs LSH_SOLIDCRAFT_TEST_BIN and build123d")
class TwoEngineTest(HubCase):
    seed_shop = test_design_context_preflight.DesignContextPreflightCliTest.seed_shop

    def setUp(self):
        super().setUp()
        self.declarations = [
            self.declare("solidcraft", "0.68.0", "solidcraft_worker.py", SOLIDCRAFT),
            self.declare("build123d", "0.15.0", "build123d_worker.py"),
        ]
        self.worker_decl = self.declarations[0]
        self.seed_shop()

    def declare(self, name, version, script, *arguments):
        path = self.folder / f"{name}.json"
        path.write_text(json.dumps({"name": name, "version": version, "sandbox": "none", "timeout_seconds": 280,
                                    "command": [sys.executable, str(WORKERS / script), *arguments]}))
        return path

    def run_lsh(self, *args, **options):
        # The shared helper gives the first declaration; the second makes build123d available.
        return test_design_context_preflight.DesignContextPreflightCliTest.run_lsh(
            self, "--design-worker", str(self.declarations[1]), *args, **options)

    def test_a_named_engine_rebuilds_a_script_as_a_proposal_on_a_solidcraft_part(self):
        source = self.folder / "source"
        source.mkdir()
        (source / "part.json").write_text(json.dumps(SOLID))
        spec = self.folder / "spec.json"
        spec.write_text(json.dumps({"entry": "part.json", "outputs": {"Plate": "plate"},
                                    "base_revisions": {"Plate": None}, "materials": {"Plate": "6061-T6"}}))
        _, saved = self.run_lsh("design", "submit", str(spec), "--source", str(source))
        self.assertEqual(saved["metadata"]["worker"]["name"], "solidcraft")
        base = saved["metadata"]["outputs"]["Plate"]["revision"]

        script = self.folder / "main.py"
        script.write_text(SCRIPT)
        _, proposed = self.run_lsh("design", "propose", "plate", "--source", str(script), "--engine", "build123d",
                                   "--base", base, "--rationale", "Holes sized by an equation")
        metadata = proposed["metadata"]
        self.assertEqual(metadata["worker"]["name"], "build123d")
        self.assertTrue(metadata["geometry_valid"])
        self.assertEqual(metadata["current_revision"], base)
        self.assertLess(metadata["measurements"]["volume_mm3"], 24000)

        _, context = self.run_lsh("design", "context", "plate", "--revision", metadata["proposal"])
        self.assertEqual(context["metadata"]["design_source"]["engine"], "build123d")
        self.assertEqual(context["metadata"]["design_source"]["files"], {"main.py": SCRIPT})


if __name__ == "__main__":
    unittest.main()
