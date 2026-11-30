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
    ANALYSIS_COMMANDS, FieldCraftError, Worker, cantilever_frequency, cantilever_tip, check, file_digest, main,
    wall_top,
)

ENGINE = os.environ.get("LSH_FIELDCRAFT_TEST_BIN")

# A stand-in MCP server. Its probed deflection is reference × (1 − k / n^p) for mesh divisions n.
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
            reply(message["id"], {{"nodes": [{{"displacement": [0.0, 0.0, -value]}}]}})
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
        self.assertAlmostEqual(cantilever_tip().reference, 0.058436, places=5)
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


@unittest.skipUnless(ENGINE, "set LSH_FIELDCRAFT_TEST_BIN to the pinned release executable")
class RealEngine(unittest.TestCase):
    def test_known_answer_cases_pass_and_converge(self):
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            code = main(["--fieldcraft", str(Path(ENGINE)), "oracle"])
        report = json.loads(printed.getvalue())
        self.assertEqual(code, 0, report)
        self.assertEqual(report["evidence"], "simulated")
        self.assertEqual([case["case"] for case in report["cases"]],
                         ["cantilever_tip_deflection", "wall_top_deflection", "cantilever_first_frequency"])


if __name__ == "__main__":
    unittest.main()
