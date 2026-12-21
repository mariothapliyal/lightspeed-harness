"""End-to-end CLI tests for `lsh design context` and `lsh design preflight` (D4.1)."""

import json
import subprocess
import sys
import unittest
from pathlib import Path

from .support import REPO, HubCase


WORKER_SCRIPT = f"""\
import json, pathlib, sys
sys.path.insert(0, {str(REPO / "python")!r})
from lightspeed_agent.step_builder import BoxPartSpec, build_box_with_holes_step

work = pathlib.Path(sys.argv[1])
req = json.loads((work / "request.json").read_text())
doc = json.loads((work / "source" / req["entry"]).read_text())
out = work / "out"
out.mkdir(exist_ok=True)
for body in doc["bodies"]:
    x, y, z = body["size"]
    step = build_box_with_holes_step(
        BoxPartSpec(name=body["name"], size_x_mm=x, size_y_mm=y, size_z_mm=z, holes=())
    )
    (out / f"{{body['name']}}.step").write_bytes(step)
"""


class DesignContextPreflightCliTest(HubCase):
    def setUp(self):
        super().setUp()
        self.worker_py = self.folder / "solidcraft_step_worker.py"
        self.worker_py.write_text(WORKER_SCRIPT)
        self.worker_decl = self.folder / "design-worker.json"
        self.worker_decl.write_text(
            json.dumps(
                {
                    "name": "solidcraft-test-step",
                    "version": "1",
                    "command": [sys.executable, str(self.worker_py)],
                    "sandbox": "none",
                    "timeout_seconds": 30,
                }
            )
        )
        self.seed_shop()

    def run_lsh(self, *args, tenant="lightspeed", actor="mario", check=True):
        cmd = [
            self.hub.lsh,
            "--root",
            str(self.root),
            "--tenant",
            tenant,
            "--actor",
            actor,
            "--shop",
            "shop",
            "--design-worker",
            str(self.worker_decl),
            *args,
        ]
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
        if check and proc.returncode != 0:
            raise AssertionError(f"lsh failed ({proc.returncode}): {proc.stdout}\n{proc.stderr}")
        return proc.returncode, json.loads(proc.stdout)

    def seed_shop(self):
        profile = self.folder / "profile.json"
        profile.write_text(
            json.dumps(
                {
                    "name": "haas-vf2",
                    "travel_mm": [762.0, 406.0, 508.0],
                    "tools": [{"diameter_mm": 6.0, "reach_mm": 25.0}],
                    "materials": ["6061-T6"],
                }
            )
        )
        self.run_lsh("declare-machine-profile", str(profile), tenant="shop")

        price_book = self.folder / "price_book.json"
        price_book.write_text(
            json.dumps(
                {
                    "materials": {
                        "6061-T6": {
                            "density_kg_m3": 2700.0,
                            "price_per_kg_cents": 1000,
                            "removal_rate_mm3_min": 5000.0,
                        }
                    },
                    "machine_rate_cents_per_hour": {"haas-vf2": 6000},
                    "setup_cents": 2500,
                    "per_hole_minutes": 0.25,
                    "stock_allowance_mm_per_side": 1.0,
                    "gst_basis_points": 1500,
                    "validity_days": 14,
                }
            )
        )
        self.run_lsh("declare-price-book", str(price_book), tenant="shop")

    def test_context_and_zero_commit_preflight_with_real_step_geometry(self):
        self.run_lsh("create-part", "plate", "Mount plate")

        src_v1 = self.folder / "src_v1"
        src_v1.mkdir()
        doc_v1 = {
            "format": "solidcraft/1",
            "units": "mm",
            "bodies": [{"name": "plate_body", "size": [100.0, 60.0, 10.0], "features": [{"kind": "extrude"}]}],
        }
        (src_v1 / "design.json").write_text(json.dumps(doc_v1))
        spec_v1 = self.folder / "spec_v1.json"
        spec_v1.write_text(
            json.dumps(
                {
                    "entry": "design.json",
                    "outputs": {"plate_body": "plate"},
                    "base_revisions": {"plate_body": None},
                    "materials": {"plate_body": "6061-T6"},
                }
            )
        )
        _, submitted = self.run_lsh("design", "submit", str(spec_v1), "--source", str(src_v1))
        self.assertTrue(submitted["ok"])
        rev1 = submitted["metadata"]["outputs"]["plate_body"]["revision"]

        # Inspect, DFM, and quote rev1.
        self.run_lsh("inspect-geometry", rev1, "--role", "geometry")
        self.run_lsh("check-dfm", rev1)
        _, quoted = self.run_lsh("request-quote", rev1, "--quantity", "2")
        self.assertTrue(quoted["ok"])

        # Read design.context.
        _, ctx = self.run_lsh("design", "context", "plate")
        self.assertTrue(ctx["ok"])
        self.assertEqual(ctx["metadata"]["current_revision"], rev1)
        self.assertEqual(ctx["metadata"]["design_json"]["format"], "solidcraft/1")
        self.assertEqual(ctx["metadata"]["body_names"], ["plate_body"])
        self.assertTrue(ctx["metadata"]["measurements"]["recorded"])
        self.assertTrue(ctx["metadata"]["dfm"]["passed"])
        self.assertEqual(ctx["metadata"]["current_quote"]["status"], "valid")

        # Dry-run design.preflight with edited SolidCraft JSON -> real STEP inspection + DFM + pricing, zero commit.
        edit_file = self.folder / "edit_pass.json"
        edit_file.write_text(
            json.dumps(
                {
                    "format": "solidcraft/1",
                    "units": "mm",
                    "bodies": [{"name": "plate_body", "size": [120.0, 60.0, 10.0], "features": [{"kind": "extrude"}]}],
                }
            )
        )
        _, pf = self.run_lsh(
            "design", "preflight", "--source", str(edit_file), "--base", rev1, "--quantity", "2"
        )
        self.assertTrue(pf["ok"])
        self.assertFalse(pf["metadata"]["committed"])
        self.assertTrue(pf["metadata"]["passed"])
        self.assertGreater(
            pf["metadata"]["estimates"]["standard"]["price"]["total"]["ex_gst_cents"], 0
        )

        # Confirm current_revision did not move.
        _, ctx_after = self.run_lsh("design", "context", "plate")
        self.assertEqual(ctx_after["metadata"]["current_revision"], rev1)

        # Submit rev2, then verify preflight against stale rev1 is refused cleanly.
        src_v2 = self.folder / "src_v2"
        src_v2.mkdir()
        (src_v2 / "design.json").write_text(edit_file.read_text())
        spec_v2 = self.folder / "spec_v2.json"
        spec_v2.write_text(
            json.dumps(
                {
                    "entry": "design.json",
                    "outputs": {"plate_body": "plate"},
                    "base_revisions": {"plate_body": rev1},
                    "materials": {"plate_body": "6061-T6"},
                }
            )
        )
        _, sub2 = self.run_lsh("design", "submit", str(spec_v2), "--source", str(src_v2))
        self.assertTrue(sub2["ok"])
        rev2 = sub2["metadata"]["outputs"]["plate_body"]["revision"]

        rc, stale = self.run_lsh(
            "design", "preflight", "--source", str(edit_file), "--base", rev1, check=False
        )
        self.assertNotEqual(rc, 0)
        self.assertFalse(stale["ok"])
        self.assertTrue(stale["metadata"]["stale"])
        self.assertEqual(stale["metadata"]["current_revision"], rev2)


if __name__ == "__main__":
    unittest.main()
