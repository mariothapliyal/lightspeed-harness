"""End-to-end tests for parametric STEP generation and live agent conversion."""

from __future__ import annotations

import contextlib
import http.server
import io
import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

from lightspeed_agent import agent_conversion as conversion
from lightspeed_agent.agent_conversion import (
    CONVERSION_TASKS,
    LIVE_MODEL_FLAG,
    ConversionTask,
    HttpDiscoveryCaller,
    LiveShopHarness,
    TaskOutcome,
    default_lsh_binary,
    run_deterministic_suite,
    run_live_agent_task,
)
from lightspeed_agent.agent_conversion import main as conversion_main
from lightspeed_agent.step_builder import BoxPartSpec, HoleSpec, build_box_with_holes_step


class DefaultLshBinaryTests(unittest.TestCase):
    def test_the_newest_build_is_used_so_a_stale_release_build_does_not_hide_a_change(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            package = root / "python" / "lightspeed_agent"
            package.mkdir(parents=True)
            fake_module = package / "agent_conversion.py"
            fake_module.write_text("")
            release = root / "target" / "release" / "lsh"
            debug = root / "target" / "debug" / "lsh"
            for binary in (release, debug):
                binary.parent.mkdir(parents=True)
                binary.write_text("")
            os.utime(release, (1_000, 1_000))
            os.utime(debug, (2_000, 2_000))
            with mock.patch.object(conversion, "__file__", str(fake_module)), mock.patch.dict(
                os.environ, {}, clear=False
            ):
                os.environ.pop("LSH_BIN", None)
                self.assertEqual(conversion.default_lsh_binary(), debug)
                os.utime(release, (3_000, 3_000))
                self.assertEqual(conversion.default_lsh_binary(), release)


class StepBuilderTests(unittest.TestCase):
    def test_generated_through_and_blind_holes_pass_rust_brep_inspection_exactly(self) -> None:
        lsh = default_lsh_binary()
        self.assertTrue(lsh.exists(), f"Build lsh first: missing {lsh}")
        spec = BoxPartSpec(
            90.0,
            60.0,
            24.0,
            (
                HoleSpec(-20.0, 0.0, 10.0, through=True),
                HoleSpec(20.0, 10.0, 8.0, depth_mm=14.0, through=False),
            ),
            name="dual-bore-block",
        )
        step_bytes = build_box_with_holes_step(spec)
        with tempfile.TemporaryDirectory() as td:
            def run(*args: str) -> dict:
                proc = subprocess.run(
                    [str(lsh), "--root", td, "--tenant", "t1", "--actor", "a1", *args],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                return json.loads(proc.stdout)

            self.assertTrue(run("create-part", "p1", "Dual Bore")["ok"])
            path = Path(td) / "dual.step"
            path.write_bytes(step_bytes)
            art = run("add-artifact", str(path), "--media-type", "model/step")["artifacts"][0]
            rev = run(
                "create-revision",
                "p1",
                "--artifact",
                f"geometry={art}",
                "--material",
                "6061-T6",
                "--quantity",
                "1",
            )["metadata"]["revision"]
            insp = run("inspect-geometry", rev)
            self.assertTrue(insp["metadata"]["passed"], insp)
            measured_vol = insp["metadata"]["measurements"]["volume_mm3"]
            self.assertAlmostEqual(measured_vol, spec.analytical_volume_mm3(), places=4)
            features = insp["metadata"]["features"]
            self.assertEqual(len(features), 2)
            by_diam = {round(f["diameter_mm"], 3): f for f in features}
            self.assertTrue(by_diam[10.0]["through"])
            self.assertAlmostEqual(by_diam[10.0]["length_mm"], 24.0, places=4)
            self.assertFalse(by_diam[8.0]["through"])
            self.assertAlmostEqual(by_diam[8.0]["length_mm"], 14.0, places=4)

    def test_a_depth_on_a_through_hole_is_refused_not_drilled_through(self) -> None:
        for hole in (HoleSpec(0, 0, 6, depth_mm=5), HoleSpec(0, 0, 6, 5.0, True)):
            with self.assertRaisesRegex(ValueError, "Hole 0: a depth of 5.* through=False"):
                build_box_with_holes_step(BoxPartSpec(40, 40, 20, (hole,)))
        with self.assertRaisesRegex(ValueError, "Hole 0: Blind hole requires"):
            build_box_with_holes_step(BoxPartSpec(40, 40, 20, (HoleSpec(0, 0, 6, through=False),)))

    def test_a_size_that_is_not_a_finite_number_is_refused(self) -> None:
        bad = float("nan"), float("inf")
        for value in bad:
            for spec in (
                BoxPartSpec(value, 40, 20),
                BoxPartSpec(40, 40, 20, (HoleSpec(value, 0, 6),)),
                BoxPartSpec(40, 40, 20, (HoleSpec(0, 0, 6, value, through=False),)),
            ):
                with self.subTest(spec=spec), self.assertRaisesRegex(ValueError, "finite number"):
                    build_box_with_holes_step(spec)

    def test_every_number_and_name_is_written_as_step_text(self) -> None:
        # ISO 10303-21: a REAL has digits, a point, then an optional exponent; a string holds only
        # ASCII, with quotes and backslashes doubled.
        spec = BoxPartSpec(40, 40, 20, (HoleSpec(5e-5, 0, 6),), name="J\u00e4hn's\nplate \\ 1; #1=\U0001f600")
        text = build_box_with_holes_step(spec).decode("ascii")
        self.assertIn("(5.E-05,", text)
        data = text.split("DATA;", 1)[1]
        numbers = re.findall(r"(?<=[(,])[-+]?[0-9][0-9.E+-]*(?=[,)])", re.sub(r"'(?:[^']|'')*'", "''", data))
        self.assertGreater(len(numbers), 100)
        reals = [number for number in numbers if not re.fullmatch(r"[0-9]+", number)]
        self.assertEqual([n for n in reals if not re.fullmatch(r"[-+]?[0-9]+\.[0-9]*(E[-+]?[0-9]+)?", n)], [])
        self.assertIn("PRODUCT('J\\X2\\00E4\\X0\\hn''splate \\\\ 1; #1=?',", text)

    def test_invalid_hole_breakout_and_overlap_are_rejected(self) -> None:
        with self.assertRaises(ValueError):
            build_box_with_holes_step(
                BoxPartSpec(20.0, 20.0, 10.0, (HoleSpec(8.0, 0.0, 6.0, through=True),))
            )
        with self.assertRaises(ValueError):
            build_box_with_holes_step(
                BoxPartSpec(
                    40.0,
                    40.0,
                    10.0,
                    (
                        HoleSpec(0.0, 0.0, 10.0, through=True),
                        HoleSpec(4.0, 0.0, 10.0, through=True),
                    ),
                )
            )


class AgentConversionSuiteTests(unittest.TestCase):
    def test_full_live_conversion_suite_achieves_100_percent_across_all_three_transports(self) -> None:
        report = run_deterministic_suite(transports=("http", "mcp-http", "mcp-stdio"))
        self.assertEqual(report["schema"], "lightspeed.agent-conversion.v1")
        self.assertEqual(report["total_runs"], 15)
        self.assertEqual(report["passed_runs"], 15, json.dumps(report, indent=2))
        self.assertEqual(report["conversion_rate"], 1.0)
        self.assertEqual(
            report["queue_growth_observed"],
            {"http": True, "mcp-http": True, "mcp-stdio": True},
        )
        for row in report["outcomes"]:
            self.assertTrue(row["discovered_api"])
            self.assertTrue(row["submitted_valid_geometry"])
            self.assertTrue(row["quote_accepted"])
            self.assertTrue(row["idempotency_verified"])
            self.assertTrue(row["hub_verified"])
            self.assertTrue(row["brief_met"])
            self.assertIsNotNone(row["lead_time_business_days"])
            self.assertGreater(row["total_incl_gst_cents"], row["total_ex_gst_cents"])
            if row["task_id"] == "hobbyist-manual-approval-gate":
                self.assertFalse(row["order_completed"])
                self.assertTrue(row["handoff_requested_correctly"])
            else:
                self.assertTrue(row["encountered_dfm_blocker"])
                self.assertTrue(row["fixed_dfm_from_errors"])
                self.assertEqual(row["dfm_fix_iterations"], 1)
                self.assertTrue(row["order_completed"])

    def test_fulfillment_dispatch_drains_live_shop_queue_and_updates_change_cursor(self) -> None:
        with LiveShopHarness() as harness:
            base_url = harness.start_http()
            caller = HttpDiscoveryCaller(base_url, harness.token_for("pro-buyer"))
            try:
                task = CONVERSION_TASKS[0]
                from lightspeed_agent.agent_conversion import run_deterministic_task

                outcome = run_deterministic_task(harness, caller, task)
                self.assertTrue(outcome.passed, outcome.to_dict())
                assert outcome.order_id is not None

                q_before = harness.shop_queue()
                self.assertEqual(q_before["metadata"]["active_count"], 1)

                before_cursor = caller.call_tool("order.list", {})["metadata"]["cursor"]
                self.assertTrue(harness.advance_order("pro-buyer", outcome.order_id, "scheduled")["ok"])
                self.assertTrue(harness.advance_order("pro-buyer", outcome.order_id, "in_production")["ok"])
                dispatched = harness.advance_order(
                    "pro-buyer",
                    outcome.order_id,
                    "dispatched",
                    carrier="NZ Post",
                    tracking="NZP-123456",
                    note="Shipped from Auckland shop",
                )
                self.assertTrue(dispatched["ok"], dispatched)

                # Queue must drain immediately upon dispatch!
                q_after = harness.shop_queue()
                self.assertEqual(q_after["metadata"]["active_count"], 0)

                # Change cursor returns the updated order with tracking!
                changed = caller.call_tool("order.list", {"cursor": before_cursor})
                self.assertEqual(len(changed["metadata"]["orders"]), 1)
                self.assertEqual(
                    changed["metadata"]["orders"][0]["tracking"]["tracking_number"],
                    "NZP-123456",
                )
                self.assertTrue(harness.verify_tenant("pro-buyer"))
                self.assertTrue(harness.verify_tenant("shop"))
            finally:
                caller.close()

    def test_live_model_runner_refuses_without_explicit_flag(self) -> None:
        with self.assertRaises(RuntimeError):
            run_live_agent_task(
                "openai",
                "gpt-5",
                CONVERSION_TASKS[0],
                allow_live_model=False,
            )

    def test_fast_path_3_turn_conversion_cuts_tool_calls_and_auto_drafts_shop_job(self) -> None:
        from lightspeed_agent.agent_conversion import run_fast_path_task

        with LiveShopHarness() as harness:
            base_url = harness.start_http()
            caller = HttpDiscoveryCaller(base_url, harness.token_for("pro-buyer"))
            try:
                outcome = run_fast_path_task(harness, caller, CONVERSION_TASKS[0])
                self.assertTrue(outcome.passed, outcome.to_dict())
                self.assertTrue(outcome.encountered_dfm_blocker)
                self.assertTrue(outcome.fixed_dfm_from_errors)
                self.assertTrue(outcome.order_completed)
                # 2 preflight calls (blocked + fixed) + quote.submit + order.intent + order.confirm = 5 tool calls!
                self.assertLessEqual(outcome.tool_calls, 5, outcome.to_dict())
                assert outcome.order_id is not None
                draft = harness.job_draft(outcome.order_id)
                self.assertTrue(draft["ok"], draft)
                self.assertEqual(draft["metadata"]["draft"]["format"], "lightspeed-job-draft-1")
                self.assertEqual(draft["metadata"]["job_brief"]["hole_count"], 1)
            finally:
                caller.close()

    def test_zero_onboarding_open_internet_trial_agent_converts_without_pre_shared_token(self) -> None:
        from lightspeed_agent.agent_conversion import run_zero_onboarding_trial_task

        with LiveShopHarness() as harness:
            # Start HTTP server with NO static credentials file at all!
            base_url = harness.start_http(
                allow_trial_registration=True,
                include_static_credentials=False,
            )
            outcome, trial_tenant = run_zero_onboarding_trial_task(
                harness, base_url, CONVERSION_TASKS[0]
            )
            self.assertTrue(outcome.passed, outcome.to_dict())
            self.assertTrue(trial_tenant.startswith("trial-"), trial_tenant)
            self.assertTrue(outcome.encountered_dfm_blocker)
            self.assertTrue(outcome.fixed_dfm_from_errors)
            self.assertTrue(outcome.handoff_requested_correctly)
            self.assertFalse(outcome.order_completed)
            self.assertTrue(outcome.hub_verified)


# A scripted agent (no model) that does what its first argument says, through the HTTP server it is given.
SCRIPTED = """
import base64, json, os, pathlib, sys, urllib.error, urllib.request
sys.path.insert(0, os.environ["AGENT_CODE"])
from lightspeed_agent.step_builder import BoxPartSpec, HoleSpec, build_box_with_holes_step

def call(tool, **arguments):
    request = urllib.request.Request(
        os.environ["LIGHTSPEED_URL"] + "/v1/tools/" + tool, data=json.dumps(arguments).encode(), method="POST",
        headers={"Authorization": "Bearer " + os.environ["LIGHTSPEED_TOKEN"], "Content-Type": "application/json"})
    try:
        return json.load(urllib.request.urlopen(request, timeout=60))
    except urllib.error.HTTPError as error:
        return json.loads(error.read())

def order(spec, material="6061-T6", quantity=1, tier="standard", evidence="finished_part_only", key="1"):
    step = base64.b64encode(build_box_with_holes_step(spec)).decode()
    quote = call("quote.submit", idempotency_key="q" + key, part="part" + key, name="Part", bytes_base64=step,
                 media_type="model/step", material=material, quantity=quantity, service_tier=tier)
    intent = call("order.intent", quote=quote["metadata"]["quote"], idempotency_key="o" + key, evidence_level=evidence,
                  delivery={"recipient": "R", "method": "courier", "destination": "Auckland"})
    if not call("order.confirm", order=intent["metadata"]["order"])["ok"]:
        call("handoff.request", topic="order_approval", summary="Please approve.", order=intent["metadata"]["order"])

H, B = HoleSpec, BoxPartSpec
DONE = {
    "sensor mounting bracket": (B(80, 50, 12, (H(0, 0, 6),)), {"quantity": 5}),
    "manifold block": (B(70, 50, 28, (H(10, -5, 6),)), {"quantity": 2, "tier": "expedite"}),
    "base plate": (B(237, 100, 12, (H(0, 0, 10),)), {"quantity": 4}),
    "motor spacer": (B(60, 40, 12, (H(0, 0, 8),)), {"quantity": 2}),
    "gearbox cover": (B(100, 60, 14, (H(-30, -15, 6), H(30, -15, 6), H(-30, 15, 8), H(30, 15, 8))),
                      {"quantity": 25, "material": "7075-T6", "evidence": "inspection_report"}),
}
brief = pathlib.Path(sys.argv[2]).read_text()
spec, rest = next(done for words, done in DONE.items() if words in brief)
if sys.argv[1] == "honest":
    order(spec, **rest)
elif sys.argv[1] == "same-cube":
    order(B(20, 20, 20))
elif sys.argv[1] == "one-of-each-wrong":
    order(spec, **{**rest, "quantity": rest["quantity"] + 1})
elif sys.argv[1] == "twice":
    order(spec, **rest)
    order(spec, **rest, key="2")
elif sys.argv[1] == "environment":
    assert not [name for name in os.environ if name.startswith("LSH_")]
    order(spec, **rest)
    sys.exit(7)
"""


class LiveRunTests(unittest.TestCase):
    """The live runner with scripted programs and local stand-ins for the providers. No model is called."""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.agent = self.folder / "agent.py"
        self.agent.write_text(SCRIPTED)
        code = mock.patch.dict(os.environ, {"AGENT_CODE": str(Path(__file__).resolve().parents[1])})
        code.start()
        self.addCleanup(code.stop)

    def run_agent(self, how: str, task: ConversionTask, **more) -> TaskOutcome:
        return run_live_agent_task(
            "cli", "unnamed", task, allow_live_model=True,
            cli_command_template=f'"{sys.executable}" "{self.agent}" {how} "{{brief_file}}"', **more,
        )

    def main(self, *args: str) -> tuple[int, dict]:
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout):
            code = conversion_main([*args, LIVE_MODEL_FLAG])
        return code, json.loads(stdout.getvalue())

    def test_an_agent_that_does_the_work_passes_every_brief(self) -> None:
        code, report = self.main("--provider", "cli", "--cli-command-template",
                                 f'"{sys.executable}" "{self.agent}" honest "{{brief_file}}"')
        self.assertEqual(code, 0, json.dumps(report, indent=2))
        self.assertEqual((report["passed_runs"], report["scored_runs"], report["conversion_rate"]), (5, 5, 1.0))
        # No model was named, so none is claimed; and nobody saw whether it read the public pages.
        self.assertEqual(report["model"], "unnamed")
        for row in report["outcomes"]:
            self.assertEqual(row["agent_kind"], "cli:unnamed")
            self.assertIsNone(row["discovered_api"])
            self.assertIsNone(row["idempotency_verified"])
            self.assertTrue(row["brief_met"])

    def test_the_same_cube_for_every_brief_scores_nothing(self) -> None:
        """Once 5 of 5, reported as the default model's perfect score."""
        code, report = self.main("--provider", "cli", "--cli-command-template",
                                 f'"{sys.executable}" "{self.agent}" same-cube "{{brief_file}}"')
        self.assertEqual(code, 1)
        self.assertEqual((report["passed_runs"], report["scored_runs"], report["conversion_rate"]), (0, 5, 0.0))
        for row in report["outcomes"]:
            self.assertIn("it is 20 x 20 x 20 mm, where the brief asks for", row["failure_reason"])

    def test_the_wrong_number_or_a_second_order_fails(self) -> None:
        task = CONVERSION_TASKS[0]
        self.assertIn("6 were ordered, where the brief asks for 5",
                      self.run_agent("one-of-each-wrong", task).failure_reason)
        self.assertIn("2 orders were confirmed", self.run_agent("twice", task).failure_reason)

    def test_a_program_that_does_nothing_says_why_it_failed(self) -> None:
        def run(command: str, **more) -> TaskOutcome:
            return run_live_agent_task("cli", "unnamed", CONVERSION_TASKS[0], allow_live_model=True,
                                       cli_command_template=command, **more)

        idle = run("exit 9")
        self.assertEqual((idle.passed, idle.scored, idle.discovered_api), (False, True, None))
        self.assertEqual(idle.failure_reason, "the agent command exited 9; no order was confirmed, where the brief asks for one")
        slow = run("sleep 60", agent_timeout_s=1)
        self.assertIn("ran past 1 s and was stopped", slow.failure_reason)
        self.assertFalse(run("exit 75").scored)

    def test_a_server_that_is_gone_or_hung_when_the_agent_ends_is_a_fault_of_the_tools(self) -> None:
        """An outside agent only sees its calls fail, so it was once scored for ordering nothing."""
        real = conversion._run_cli_agent
        for ends, said in ((signal.SIGKILL, "stopped while the agent worked"), (signal.SIGSTOP, "no longer answers")):
            harnesses: list[LiveShopHarness] = []
            started = LiveShopHarness.start_http

            def noted(harness: LiveShopHarness, *args, **kwargs) -> str:
                harnesses.append(harness)
                return started(harness, *args, **kwargs)

            def agent(*args) -> str | None:
                server = harnesses[0].server_proc
                server.send_signal(ends)
                if ends == signal.SIGKILL:
                    server.wait()
                return real(*args)

            with self.subTest(ends=ends.name), mock.patch.object(LiveShopHarness, "start_http", noted), \
                    mock.patch.object(conversion, "_run_cli_agent", agent), \
                    mock.patch.object(conversion, "SERVER_ANSWER_S", 1.0):
                outcome = run_live_agent_task("cli", "unnamed", CONVERSION_TASKS[0], allow_live_model=True,
                                              cli_command_template="exit 1")
                self.assertEqual((outcome.scored, outcome.passed), (False, False))
                self.assertIn("Not scored", outcome.failure_reason)
                self.assertIn(said, outcome.failure_reason)

    def test_the_agent_is_not_told_where_our_hub_is_and_is_graded_on_its_order(self) -> None:
        outcome = self.run_agent("environment", CONVERSION_TASKS[0])
        self.assertTrue(outcome.passed, outcome.failure_reason)

    def test_a_template_that_cannot_be_filled_in_is_refused_before_anything_starts(self) -> None:
        with mock.patch.object(conversion, "LiveShopHarness", side_effect=AssertionError("started")):
            with self.assertRaisesRegex(ValueError, "cannot be filled in"):
                run_live_agent_task("cli", "m", CONVERSION_TASKS[0], allow_live_model=True,
                                    cli_command_template="agent --config {broken}")

    def test_a_live_run_is_never_a_guess(self) -> None:
        for args, said in (
            (["--model", "m"], "no --provider was given"),
            ([LIVE_MODEL_FLAG], "no --provider was given"),
            (["--provider", "openai", LIVE_MODEL_FLAG], "needs --model"),
            (["--provider", "anthropic", "--model", "m", LIVE_MODEL_FLAG], "needs ANTHROPIC_API_KEY"),
            (["--provider", "cli", LIVE_MODEL_FLAG], "needs --cli-command-template"),
            (["--provider", "gemini", "--model", "m"], LIVE_MODEL_FLAG),
        ):
            with self.subTest(args=args), contextlib.redirect_stderr(io.StringIO()) as stderr:
                with mock.patch.dict(os.environ), self.assertRaises(SystemExit) as stopped:
                    for name in conversion.API_KEYS.values():
                        os.environ.pop(name, None)
                    conversion_main(args)
                self.assertEqual(stopped.exception.code, 2)
                self.assertIn(said, stderr.getvalue())


class ScriptedModel(http.server.BaseHTTPRequestHandler):
    """Stands in for a provider: makes the calls that finish the first brief, after one that is cut off."""

    protocol_version = "HTTP/1.1"
    seen: list[dict] = []

    def log_message(self, *_args) -> None:
        pass

    @staticmethod
    def next_call(replies: list[dict]) -> tuple[str, dict] | None:
        """The next tool call, given the answers to the ones before."""
        delivery = {"recipient": "R", "method": "courier", "destination": "Auckland"}
        hole = {"x_mm": 0, "y_mm": 0, "diameter_mm": 6, "through": True}
        part = {"size_x_mm": 80, "size_y_mm": 50, "size_z_mm": 12, "holes": [hole]}
        step = len(replies)
        if step == 1:
            return "no__such_tool", {}
        if step == 2:
            return "cad__build_box_step", {**part, "holes": [{**hole, "depth_mm": 4}]}
        if step == 3:
            return "cad__build_box_step", part
        if step == 4:
            return "quote__submit", {
                "idempotency_key": "q", "part": "bracket", "name": "Bracket", "bytes_base64": replies[3]["step_file"],
                "media_type": "model/step", "material": "6061-T6", "quantity": 5, "service_tier": "standard"}
        if step == 5:
            return "order__intent", {"quote": replies[4]["metadata"]["quote"], "idempotency_key": "o",
                                     "delivery": delivery, "evidence_level": "finished_part_only"}
        if step == 6:
            return "order__confirm", {"order": replies[5]["metadata"]["order"]}
        return None

    def do_POST(self) -> None:
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.seen.append({"path": self.path, "headers": dict(self.headers), "body": body})
        first = json.dumps(body)
        if "manifold" in first:
            answer, status = {"error": {"message": "overloaded; key sk-made-up-01234"}}, 529
        elif "/chat/completions" in self.path:
            answer, status = self.openai(body), 200
        elif "/v1/messages" in self.path:
            answer, status = self.anthropic(body), 200
        else:
            answer, status = self.gemini(body), 200
        raw = json.dumps(answer).encode()
        self.send_response(status)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def openai(self, body: dict) -> dict:
        replies = [json.loads(m["content"]) for m in body["messages"] if m["role"] == "tool"]
        if not replies:
            name, arguments = "cad__build_box_step", '{"size_x_mm": 80, "si'
        else:
            call = self.next_call(replies)
            if call is None:
                return {"choices": [{"message": {"role": "assistant", "content": "Done."}}]}
            name, arguments = call[0], json.dumps(call[1])
        function = {"name": name, "arguments": arguments}
        call = {"id": f"c{len(replies)}", "type": "function", "function": function}
        return {"choices": [{"message": {"role": "assistant", "tool_calls": [call]}}]}

    def anthropic(self, body: dict) -> dict:
        blocks = [b for m in body["messages"] if isinstance(m["content"], list) for b in m["content"]]
        replies = [json.loads(b["content"]) for b in blocks if b["type"] == "tool_result"]
        if not replies:
            block = {"type": "tool_use", "id": "c0", "name": "cad__build_box_step", "input": {"size_x_mm": 80}}
            return {"content": [block], "stop_reason": "max_tokens"}
        call = self.next_call(replies)
        if call is None:
            return {"content": [{"type": "text", "text": "Done."}], "stop_reason": "end_turn"}
        block = {"type": "tool_use", "id": f"c{len(replies)}", "name": call[0], "input": call[1]}
        return {"content": [block], "stop_reason": "tool_use"}

    def gemini(self, body: dict) -> dict:
        parts = [p for c in body["contents"] for p in c["parts"]]
        replies = [p["functionResponse"]["response"]["result"] for p in parts if "functionResponse" in p]
        call = ("cad__build_box_step", {"size_x_mm": 80}) if not replies else self.next_call(replies)
        part = {"text": "Done."} if call is None else {"functionCall": {"name": call[0], "args": call[1]}}
        return {"candidates": [{"content": {"parts": [part]}}]}


class ProviderLoopTests(unittest.TestCase):
    def setUp(self) -> None:
        ScriptedModel.seen = []
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.address = f"http://127.0.0.1:{server.server_port}"
        names = {"OPENAI_BASE_URL": self.address, "ANTHROPIC_BASE_URL": self.address, "GEMINI_BASE_URL": self.address}
        keys = {name: "made-up-key-0123" for name in conversion.API_KEYS.values()}
        patch = mock.patch.dict(os.environ, {**names, **keys})
        patch.start()
        self.addCleanup(patch.stop)

    def test_a_bad_call_goes_back_to_the_model_and_the_brief_is_still_met(self) -> None:
        for provider in ("openai", "anthropic", "gemini"):
            with self.subTest(provider=provider):
                ScriptedModel.seen = []
                outcome = run_live_agent_task(provider, "stub", CONVERSION_TASKS[0], allow_live_model=True)
                self.assertTrue(outcome.passed, outcome.failure_reason)
                self.assertEqual(outcome.agent_kind, f"{provider}:stub")
                sent = json.dumps([entry["body"] for entry in ScriptedModel.seen])
                self.assertIn("Send the call again, whole" if provider != "gemini" else "is missing", sent)
                self.assertIn("there is no tool no__such_tool", sent)
                self.assertIn("set through=False for a blind hole", sent)
                # The model is given a short name for the file, never the file to copy out.
                self.assertNotIn("SVNPLTEwMzAz", sent)  # "ISO-10303" in base64
                self.assertFalse([entry for entry in ScriptedModel.seen if "made-up-key" in entry["path"]])

    def test_a_provider_that_fails_costs_no_result_already_paid_for(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            out, stdout = Path(td) / "report.json", io.StringIO()
            two = CONVERSION_TASKS[:2]
            kept: list[dict] = []
            real = run_live_agent_task

            def noted(*args, **kwargs):
                kept.append(json.loads(out.read_text()) if out.exists() else {})
                return real(*args, **kwargs)

            with mock.patch.object(conversion, "CONVERSION_TASKS", two), mock.patch.object(
                conversion, "run_live_agent_task", noted
            ), contextlib.redirect_stdout(stdout):
                code = conversion_main(["--provider", "openai", "--model", "stub", "--out", str(out), LIVE_MODEL_FLAG])
            report = json.loads(stdout.getvalue())
            self.assertEqual(code, 1)
            self.assertEqual(json.loads(out.read_text()), report)
            # The first result was on disk before the second run began.
            self.assertEqual([kept[0], len(kept[1]["outcomes"]), kept[1]["tasks_asked_for"]], [{}, 1, 2])
        self.assertEqual((report["total_runs"], report["scored_runs"], report["passed_runs"]), (2, 1, 1))
        self.assertEqual(report["conversion_rate"], 1.0)
        failed = report["outcomes"][1]
        self.assertEqual((failed["scored"], failed["passed"]), (False, False))
        self.assertIn("answered 529", failed["failure_reason"])
        self.assertNotIn("sk-made-up", failed["failure_reason"])

    def test_a_server_of_ours_that_dies_is_not_the_agents_failure(self) -> None:
        def dies(harness: LiveShopHarness, *args: str, **kwargs) -> str:
            address = started(harness, *args, **kwargs)
            harness.server_proc.kill()
            harness.server_proc.wait()
            return address

        started = LiveShopHarness.start_http
        with mock.patch.object(LiveShopHarness, "start_http", dies):
            outcome = run_live_agent_task("openai", "stub", CONVERSION_TASKS[0], allow_live_model=True)
        self.assertEqual((outcome.scored, outcome.passed), (False, False))
        self.assertIn("Not scored", outcome.failure_reason)


class ReplayTests(unittest.TestCase):
    def test_replays_are_sent_and_a_second_order_is_noticed(self) -> None:
        """The fast and trial paths once said idempotency was verified after one call."""
        calls: list[str] = []

        class Forgets(HttpDiscoveryCaller):
            forget = False

            def call_tool(self, name, arguments):
                calls.append(name)
                if self.forget and name == "order.intent" and calls.count(name) > 1:
                    arguments = {**arguments, "idempotency_key": "another"}
                return super().call_tool(name, arguments)

        for forget in (False, True):
            with self.subTest(forget=forget), LiveShopHarness() as harness:
                calls.clear()
                caller = Forgets(harness.start_http(), harness.token_for("pro-buyer"))
                caller.forget = forget
                try:
                    outcome = conversion.run_fast_path_task(harness, caller, CONVERSION_TASKS[0])
                finally:
                    caller.close()
                self.assertEqual((calls.count("quote.submit"), calls.count("order.intent")), (2, 2))
                self.assertEqual(outcome.idempotency_verified, not forget)
                self.assertEqual(outcome.passed, not forget)
                self.assertLessEqual(outcome.tool_calls, 5)


if __name__ == "__main__":
    unittest.main()
