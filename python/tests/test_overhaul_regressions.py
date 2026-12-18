"""Regression tests for Python agent & worker efficiency, clustering, and containment upgrades."""

from __future__ import annotations

import json
import math
import os
import random
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from lightspeed_agent import fieldcraft, product_suite, specify_pmi

WORKERS = Path(__file__).resolve().parents[1] / "workers"
if str(WORKERS) not in sys.path:
    sys.path.insert(0, str(WORKERS))

import assembly_worker
import solidcraft_worker
import standin_design_worker


class StepIndexQuotingTests(unittest.TestCase):
    def test_step_index_quotes_unicode_and_ignores_malformed_floats(self) -> None:
        step = (
            b"ISO-10303-21;\nDATA;\n"
            b"#1=PRODUCT_DEFINITION('p','',#2,#3);\n"
            b"#10=DESCRIPTIVE_REPRESENTATION_ITEM('note','Ra 1.6 \\X2\\00B5\\X0\\m');\n"
            b"#11=REPRESENTATION('r',(#10),#99);\n"
            b"#12=(LENGTH_MEASURE(---)REPRESENTATION_ITEM('characteristic value'));\n"
            b"#13=(LENGTH_MEASURE(1.6)REPRESENTATION_ITEM('characteristic value'));\n"
            b"#14=REPRESENTATION('sf',(#12,#13),#99);\n"
            b"#20=DRAUGHTING_CALLOUT('Datum A',(#10));\n"
            b"ENDSEC;\nEND-ISO-10303-21;\n"
        )
        index = specify_pmi.StepIndex(step)
        q_note = specify_pmi.quote(step, "note", "Ra 1.6 \u00b5m", index=index)
        self.assertIsNotNone(q_note)
        assert q_note is not None
        self.assertIn("#10=", q_note[2])

        q_sf = specify_pmi.quote(step, "surface_finish", "Ra 1.6 um", index=index)
        self.assertIsNotNone(q_sf)
        assert q_sf is not None
        self.assertIn("#13=", q_sf[2])

        q_callout = specify_pmi.quote_callout(step, "Datum A", index=index)
        self.assertIsNotNone(q_callout)
        assert q_callout is not None
        self.assertIn("#20=", q_callout[2])


class FieldCraftRegressionTests(unittest.TestCase):
    def test_thin_sections_rejects_zero_normal(self) -> None:
        report = {
            "thin_sections": [
                {
                    "id": "wall-1",
                    "kind": "wall",
                    "thickness_mm": 1.0,
                    "centre_mm": [0.0, 0.0, 0.0],
                    "normal": [0.0, 0.0, 0.0],
                }
            ]
        }
        with self.assertRaises(fieldcraft.FieldCraftError):
            fieldcraft.thin_sections(report)

    def test_unplaced_faces_indexed_finds_rims_accurately(self) -> None:
        body = {
            "vertices": [
                {"name": "disc|wall~0", "point": [10.0, 0.0, 0.0]},
                {"name": "disc|wall~1", "point": [-10.0, 0.0, 0.0]},
                {"name": "other|wall~2", "point": [10.0, 0.0, 5.0]},
            ],
            "edges": [
                {"name": "disc|wall~0", "length": 10.0 * math.pi},
                {"name": "disc|wall~1", "length": 10.0 * math.pi},
            ],
        }

        def fake_centre(face: str) -> dict:
            if face == "disc":
                return {"from": "centroid", "point": [0.0, 0.0, 0.0]}
            if face == "wall":
                return {"from": "circle", "point": [0.0, 0.0, 2.5]}
            return {"from": "other", "point": [0.0, 0.0, 0.0]}

        result = fieldcraft.unplaced_faces(body, [], fake_centre)
        self.assertIn("disc", result)
        points, centroid, rims = result["disc"]
        self.assertEqual(len(points), 2)
        self.assertEqual(centroid, [0.0, 0.0, 0.0])
        self.assertEqual(len(rims), 2)
        for axis, length, on in rims:
            self.assertEqual(axis, [0.0, 0.0, 2.5])
            self.assertAlmostEqual(length, 10.0 * math.pi)
            self.assertEqual(len(on), 2)


    def test_unplaced_faces_ignores_a_bad_length_on_an_unrelated_edge(self) -> None:
        # Only a rim's length is read, as on main: a bad length on an edge
        # between two other faces does not stop the search.
        body = {
            "vertices": [
                {"name": "disc|wall~0", "point": [10.0, 0.0, 0.0]},
                {"name": "a|b~0", "point": [0.0, 5.0, 0.0]},
            ],
            "edges": [
                {"name": "disc|wall~0", "length": 20.0 * math.pi},
                {"name": "a|b~0", "length": "not a number"},
                {"name": "a|b~1"},
            ],
        }

        def fake_centre(face: str) -> dict:
            if face == "disc":
                return {"from": "centroid", "point": [0.0, 0.0, 0.0]}
            if face == "wall":
                return {"from": "circle", "point": [0.0, 0.0, 2.5]}
            return {"from": "other", "point": [0.0, 0.0, 0.0]}

        result = fieldcraft.unplaced_faces(body, [], fake_centre)
        self.assertEqual(list(result), ["disc"])
        [(axis, length, on)] = result["disc"][2]
        self.assertEqual((axis, length, on), ([0.0, 0.0, 2.5], 20.0 * math.pi, [[10.0, 0.0, 0.0]]))


class ModelAgentRegressionTests(unittest.TestCase):
    def test_the_model_command_inherits_the_environment(self) -> None:
        # A real model command needs HOME, API keys and proxy settings.
        report = "import os, sys; sys.stderr.write(os.environ.get('LSH_TEST_MODEL_KEY', 'missing')); sys.exit(3)"
        agent = product_suite.ModelAgent(
            [sys.executable, "-c", report], name="probe", model="probe", allow_live_model=True
        )
        brief = product_suite.Brief(text="t", parts={"A1": "plate"}, arrangement="single")
        with mock.patch.dict(os.environ, {"LSH_TEST_MODEL_KEY": "kept"}):
            with self.assertRaises(RuntimeError) as raised:
                agent.attempt(brief, None, random.Random(0))  # type: ignore[arg-type]
        self.assertIn("exited 3: kept", str(raised.exception))


class WorkerRegressionTests(unittest.TestCase):
    def test_assembly_worker_clusters_cylinders_across_rounding_boundary(self) -> None:
        # Two half-cylinders straddling 0.00005 would land in different round(x, 4) buckets.
        entries = [
            ([0.0, 0.0, 1.0], [10.000049, 0.0, 0.0], 5.000049, 0.0, 10.0, math.pi),
            ([0.0, 0.0, 1.0], [10.000051, 0.0, 0.0], 5.000051, 0.0, 10.0, math.pi),
        ]
        clusters = assembly_worker._cluster_cylinders(entries)
        self.assertEqual(len(clusters), 1)
        self.assertEqual(len(clusters[0]["faces"]), 2)

    def test_solidcraft_contained_rejects_whitespace_prefixed_absolute_paths(self) -> None:
        with self.assertRaises(solidcraft_worker.Refused):
            solidcraft_worker.contained([{"command": "part.import", "path": " /etc/passwd"}])
        with self.assertRaises(solidcraft_worker.Refused):
            solidcraft_worker.contained([{"command": "part.import", "path": "\t~/secret.step"}])

    def test_standin_design_worker_rejects_escaping_entry_path(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            (work / "source").mkdir()
            (work / "out").mkdir()
            (work / "outside.json").write_text(json.dumps({"outputs": {"A1": "block"}}), encoding="utf-8")
            (work / "request.json").write_text(json.dumps({"entry": "../outside.json"}), encoding="utf-8")
            rc = standin_design_worker.main(["standin_design_worker.py", str(work)])
            self.assertEqual(rc, 1)


if __name__ == "__main__":
    unittest.main()
