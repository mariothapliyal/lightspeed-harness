"""End-to-end tests for parametric STEP generation and live agent conversion."""

from __future__ import annotations

import json
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from lightspeed_agent import agent_conversion as conversion
from lightspeed_agent.agent_conversion import (
    CONVERSION_TASKS,
    HttpDiscoveryCaller,
    LiveShopHarness,
    default_lsh_binary,
    run_deterministic_suite,
    run_live_agent_task,
)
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
