"""The runner against a real hub. Every number here is made up by the test."""

import unittest

from lightspeed_agent import ExperimentRunner, Refused, RunnerError, ToolResult, TrialOutput
from lightspeed_agent.research import file_digest

from .support import WIN, HubCase, spec


class Runner(HubCase):
    def runner(self, experiment="e1", **criterion):
        return ExperimentRunner(self.hub, experiment, spec(**criterion))

    def trials(self, experiment="e1"):
        return self.hub.experiment(experiment)["trials"]

    def test_a_clear_win_goes_from_open_to_a_practice_the_hub_returns(self):
        runner = self.runner()
        source = self.source(WIN)
        report = runner.run(source)

        self.assertEqual(report.verdict("adaptive"), "supported")
        self.assertEqual(report.supported(), ["adaptive"])
        self.assertEqual(report.conclusion["rule"], "mean-threshold-2se/1")
        self.assertEqual([r.metadata["trial"] for r in report.recorded], [1, 2, 3, 4, 5, 6])
        # Arms take turns, baseline first.
        self.assertEqual(
            [trial["arm"] for trial in self.trials()],
            ["offset", "adaptive", "offset", "adaptive", "offset", "adaptive"],
        )
        self.assertEqual([c.attempt for c in source.calls], [1, 1, 2, 2, 3, 3])
        self.assertEqual(source.calls[1].parameters, {"strategy": "adaptive"})
        self.assertEqual(source.calls[0].truth, "simulated")

        promoted = runner.promote("adaptive-pockets", "Use adaptive clearing on pockets.")
        self.assertEqual(promoted.metadata["practice"], "adaptive-pockets")
        found = self.hub.practices(subject="strategy", conditions={"material": "6061-t6"})
        self.assertEqual(list(found), ["adaptive-pockets"])
        self.assertEqual(found["adaptive-pockets"]["arm"], "adaptive")
        self.assertEqual(found["adaptive-pockets"]["evidence"], "simulated")
        self.assertEqual(self.hub.practices(conditions={"material": "steel"}), {})

        # The hub's own replay of its log agrees, and every artifact is intact.
        rebuilt = self.hub.verify()
        self.assertEqual(rebuilt, self.hub.state())
        self.assertEqual(len(rebuilt["artifacts"]), 6)

    def test_each_trial_names_the_evidence_file_that_was_stored(self):
        self.hub.open_experiment("e1", spec()).require()
        report = self.evidence("spindle load log\n")
        result = self.runner().record(
            "offset",
            TrialOutput(
                truth="simulated",
                measurements={"cycle_time_s": 100, "roughness_ra_um": 0.8},
                evidence=[report],
                note="first pass",
            ),
            attempt=1,
        )
        digest = file_digest(report.path)
        self.assertEqual(result.artifacts, (digest,))
        self.assertEqual(self.trials()[0]["evidence"], [digest])
        stored = self.hub.state()["artifacts"][digest]
        self.assertEqual(stored["media_type"], "text/plain")
        self.assertEqual(stored["size"], len("spindle load log\n"))

    def test_a_gain_below_the_threshold_is_not_promoted(self):
        runner = self.runner()
        report = runner.run(
            self.source({"offset": [100.0, 101.0, 99.0], "adaptive": [95.0, 96.0, 94.0]})
        )
        self.assertEqual(report.verdict("adaptive"), "not_supported")
        self.assertEqual(report.supported(), [])
        with self.assertRaises(RunnerError):
            runner.promote("p1", "Use adaptive clearing.")
        with self.assertRaises(Refused):
            runner.promote("p1", "Use adaptive clearing.", arm="adaptive")
        self.assertEqual(self.hub.practices(), {})

    def test_the_runner_cannot_promote_before_the_hub_concludes(self):
        runner = self.runner()
        runner.open()
        with self.assertRaises(RunnerError):
            runner.promote("p1", "Use adaptive clearing.")
        with self.assertRaises(Refused):
            runner.promote("p1", "Use adaptive clearing.", arm="adaptive")

    def test_a_stopped_run_is_picked_up_without_repeating_trials(self):
        source = self.source(WIN)

        def breaks_on_third(request):
            if len(source.calls) == 2:
                raise RuntimeError("simulator crashed")
            return source(request)

        with self.assertRaises(RuntimeError):
            self.runner().run(breaks_on_third)
        self.assertEqual(len(self.trials()), 2)
        self.assertIsNone(self.hub.experiment("e1")["conclusion"])

        again = self.source(WIN)
        report = self.runner().run(again)
        self.assertEqual(len(report.recorded), 4)
        self.assertEqual([c.attempt for c in again.calls], [2, 2, 3, 3])
        self.assertEqual(len(self.trials()), 6)
        self.assertEqual(report.verdict("adaptive"), "supported")

    def test_a_run_stopped_mid_round_finishes_that_round_first(self):
        source = self.source(WIN)

        def breaks_on_second(request):
            if len(source.calls) == 1:
                raise RuntimeError("simulator crashed")
            return source(request)

        with self.assertRaises(RuntimeError):
            self.runner().run(breaks_on_second)
        self.assertEqual([t["arm"] for t in self.trials()], ["offset"])

        again = self.source(WIN)
        self.runner().run(again)
        self.assertEqual(
            [c.arm for c in again.calls],
            ["adaptive", "offset", "adaptive", "offset", "adaptive"],
        )

    def test_a_misspelled_bound_is_refused_by_the_hub_not_dropped(self):
        limits = [{"metric": "roughness_ra_um", "min": 0.1, "maximum": 1.6}]
        with self.assertRaises(Refused):
            self.runner(limits=limits).open()
        self.assertIsNone(self.hub.experiment("e1"))

    def test_a_concluded_experiment_is_reported_and_takes_no_more_trials(self):
        first = self.runner().run(self.source(WIN))
        source = self.source(WIN)
        second = self.runner().run(source)
        self.assertEqual(source.calls, [])
        self.assertEqual(second.recorded, ())
        self.assertEqual(second.conclusion, first.conclusion)
        self.assertEqual(self.runner().conclude(), first.conclusion)

    def test_an_existing_experiment_with_another_pass_rule_is_not_picked_up(self):
        self.runner().open()
        source = self.source(WIN)
        with self.assertRaises(RunnerError):
            self.runner(min_improvement_percent=1).run(source)
        self.assertEqual(source.calls, [])
        self.assertEqual(self.trials(), [])

    def test_a_spec_without_the_optional_fields_is_picked_up(self):
        short = spec()
        del short["criterion"]["max_failed_trials"]
        del short["criterion"]["limits"]
        self.assertIsNotNone(ExperimentRunner(self.hub, "e1", short).open())
        self.assertIsNone(ExperimentRunner(self.hub, "e1", short).open())
        self.assertIsNone(self.runner(limits=[]).open())

    def test_a_candidate_that_fails_too_often_gets_no_more_trials(self):
        source = self.source(WIN, fail={("adaptive", 1)})
        report = self.runner().run(source)
        self.assertEqual([c.arm for c in source.calls], ["offset", "adaptive", "offset", "offset"])
        self.assertEqual(self.trials()[1]["outcome"], {"status": "failed", "reason": "tool broke"})
        self.assertEqual(self.trials()[1]["evidence"], [])
        self.assertEqual(report.verdict("adaptive"), "not_supported")

    def test_a_tolerated_failure_is_made_up_with_another_trial(self):
        source = self.source(WIN, fail={("adaptive", 2)})
        report = self.runner(max_failed_trials=1).run(source)
        self.assertEqual(len(self.trials()), 7)
        self.assertEqual(report.conclusion["candidates"][0]["counted"], 3)
        self.assertEqual(report.conclusion["candidates"][0]["failed"], 1)

    def test_trials_of_the_wrong_kind_are_kept_but_the_experiment_is_left_open(self):
        report = self.runner().run(self.source(WIN, truth="measured"), max_attempts_per_arm=3)
        self.assertIsNone(report.conclusion)
        self.assertIn("offset, adaptive still lack 3 counted simulated trials", report.left_open)
        self.assertEqual(len(self.trials()), 6)
        self.assertIn("kept but not counted", report.recorded[0].findings[0])
        self.assertIsNone(self.hub.experiment("e1")["conclusion"])

    def test_a_trial_must_say_what_kind_it_is_and_carry_evidence(self):
        runner = self.runner()
        runner.open()
        numbers = {"cycle_time_s": 100, "roughness_ra_um": 0.8}
        with self.assertRaises(RunnerError):
            runner.record("offset", TrialOutput(truth="simulated", measurements=numbers), attempt=1)
        with self.assertRaises(RunnerError):
            runner.record(
                "offset",
                TrialOutput(truth="guessed", measurements=numbers, evidence=[self.evidence()]),
                attempt=1,
            )
        self.assertEqual(self.trials(), [])
        self.assertEqual(self.hub.state()["artifacts"], {})

    def test_a_trial_the_hub_refuses_is_raised_and_not_recorded(self):
        runner = self.runner()
        runner.open()
        with self.assertRaises(Refused) as caught:
            runner.record(
                "offset",
                TrialOutput(
                    truth="simulated",
                    measurements={"cycle_time_s": 100},
                    evidence=[self.evidence()],
                ),
                attempt=1,
            )
        self.assertIn("must report roughness_ra_um", str(caught.exception))
        self.assertEqual(self.trials(), [])

    def test_evidence_the_hub_stored_under_another_digest_stops_the_trial(self):
        class WrongDigest(type(self.hub)):
            def add_artifact(self, file, media_type):
                real = super().add_artifact(file, media_type)
                return ToolResult(ok=True, summary=real.summary, artifacts=("0" * 64,))

        self.runner().open()
        hub = WrongDigest(self.root, "acme", "agent-1", lsh=self.hub.lsh)
        with self.assertRaises(RunnerError):
            ExperimentRunner(hub, "e1", spec()).record(
                "offset",
                TrialOutput(
                    truth="simulated",
                    measurements={"cycle_time_s": 100, "roughness_ra_um": 0.8},
                    evidence=[self.evidence()],
                ),
                attempt=1,
            )
        self.assertEqual(self.trials(), [])

    def test_one_measurement_given_again_is_not_another_trial(self):
        """One report per arm, given three times, once became a promoted "measured" practice."""
        reports = {arm: self.evidence(f"the only cut made on {arm}\n") for arm in ("offset", "adaptive")}

        def source(request):
            time = {"offset": 100.0, "adaptive": 85.0}[request.arm]
            numbers = {"cycle_time_s": time, "roughness_ra_um": 0.8}
            return TrialOutput(truth="measured", measurements=numbers, evidence=[reports[request.arm]])

        runner = self.runner(evidence="measured")
        with self.assertRaisesRegex(RunnerError, "already backs trial 1 on arm offset .*one measurement is one trial"):
            runner.run(source)
        self.assertEqual([trial["arm"] for trial in self.trials()], ["offset", "adaptive"])
        # The hub has the rule too, for a caller that does not use the runner.
        refused = self.hub.record_trial(
            "e1", arm="offset", attempt=2, truth="measured", measurements={"cycle_time_s": 100, "roughness_ra_um": 0.8},
            evidence=[file_digest(reports["adaptive"].path)],
        )
        self.assertFalse(refused.ok)
        self.assertIn("one measurement is one trial", refused.summary)

    def test_a_calculation_that_gives_the_same_files_again_is_one_result(self):
        shared, answer = self.evidence("material card\n"), self.evidence("answer 1\n")
        runner = self.runner()
        runner.open()

        def record(attempt, *evidence):
            numbers = {"cycle_time_s": 100, "roughness_ra_um": 0.8}
            return runner.record(
                "offset", TrialOutput(truth="simulated", measurements=numbers, evidence=evidence), attempt=attempt
            )

        record(1, shared, answer)
        with self.assertRaisesRegex(RunnerError, "one result, not another trial"):
            record(2, answer, shared)
        # A file every solve reads, such as a material card, may be named beside a new answer.
        record(2, shared, self.evidence("answer 2\n"))
        self.assertEqual(len(self.trials()), 2)

    def test_a_trial_costs_three_calls_and_reads_no_other_record_of_the_tenant(self):
        calls = []
        ask = self.hub._ask

        def counted(args, **more):
            calls.append(tuple(word for word in args[:2] if not word.startswith("-")))
            return ask(args, **more)

        self.hub._ask = counted
        report = self.runner(min_trials=4).run(self.source({arm: times + [times[0]] for arm, times in WIN.items()}))
        self.assertEqual(report.verdict("adaptive"), "supported")
        self.assertEqual(len(report.recorded), 8)
        self.assertNotIn(("state",), calls)
        self.assertEqual(calls.count(("add-artifact",)), 8)
        self.assertEqual(calls.count(("research", "trial")), 8)
        # One read before each trial, and those that open the experiment and close it.
        self.assertEqual(calls.count(("research", "show")), 8 + 3)

    def test_another_tenant_sees_nothing(self):
        self.runner().run(self.source(WIN))
        other = type(self.hub)(self.root, "globex", "agent-1", lsh=self.hub.lsh)
        self.assertIsNone(other.experiment("e1"))
        self.assertEqual(other.state()["artifacts"], {})

    def test_an_attempt_another_runner_already_recorded_is_refused(self):
        """Two runners read the same progress; the second to record is turned away."""
        first, second = self.runner(), self.runner()
        first.open()
        numbers = {"cycle_time_s": 100, "roughness_ra_um": 0.8}

        def output():
            return TrialOutput(truth="simulated", measurements=numbers, evidence=[self.evidence()])

        first.record("offset", output(), attempt=1)
        stored = dict(self.hub.state()["artifacts"])
        with self.assertRaises(RunnerError) as caught:
            second.record("offset", output(), attempt=1)
        self.assertIn("Another runner", str(caught.exception))
        self.assertEqual(self.hub.state()["artifacts"], stored)
        # The hub itself refuses it too, whatever the caller checked first.
        digest = next(iter(stored))
        again = self.hub.record_trial(
            "e1", arm="offset", attempt=1, truth="simulated", measurements=numbers, evidence=[digest]
        )
        self.assertFalse(again.ok)
        self.assertIn("attempt 1 on arm offset is already recorded as trial 1", again.summary)
        skipped = self.hub.record_trial(
            "e1", arm="offset", attempt=3, truth="simulated", measurements=numbers, evidence=[digest]
        )
        self.assertIn("out of order", skipped.summary)
        self.assertEqual([(t["arm"], t["attempt"]) for t in self.trials()], [("offset", 1)])

    def test_a_runner_that_loses_an_attempt_to_another_stops_without_recording_it(self):
        """The other runner's trial lands while this runner's trial is still running."""
        other = self.runner()
        made_up = self.source(WIN)

        def source(request):
            output = made_up(request)
            if (request.arm, request.attempt) == ("adaptive", 2):
                other.record(request.arm, made_up(request), attempt=request.attempt)
            return output

        with self.assertRaises(RunnerError):
            self.runner().run(source)
        trials = [(t["arm"], t["attempt"]) for t in self.trials()]
        self.assertEqual(
            trials, [("offset", 1), ("adaptive", 1), ("offset", 2), ("adaptive", 2)]
        )
        self.assertIsNone(self.hub.experiment("e1")["conclusion"])

    def test_invalid_arm_measurement_or_concluded_experiment_uploads_no_orphan_evidence(self):
        runner = self.runner()
        runner.open()
        with self.assertRaises(ValueError):
            runner.record(
                "offset",
                TrialOutput(
                    truth="simulated",
                    measurements={"cycle_time_s": float("nan"), "roughness_ra_um": 0.8},
                    evidence=[self.evidence()],
                ),
                attempt=1,
            )
        with self.assertRaises(RunnerError):
            runner.record(
                "no-such-arm",
                TrialOutput(
                    truth="simulated",
                    measurements={"cycle_time_s": 100, "roughness_ra_um": 0.8},
                    evidence=[self.evidence()],
                ),
                attempt=1,
            )
        self.assertEqual(self.hub.state()["artifacts"], {})
        runner.conclude()
        with self.assertRaisesRegex(RunnerError, "concluded"):
            runner.record(
                "offset",
                TrialOutput(
                    truth="simulated",
                    measurements={"cycle_time_s": 100, "roughness_ra_um": 0.8},
                    evidence=[self.evidence()],
                ),
                attempt=1,
            )
        self.assertEqual(self.hub.state()["artifacts"], {})

    def test_default_attempt_budget_covers_tolerated_failures_and_refuses_bad_budgets(self):
        runner = self.runner(min_trials=3, max_failed_trials=5)
        self.assertEqual(runner._attempt_budget(None), 8)
        for bad in (0, -1, True, False, 1.5, "3"):
            with self.subTest(bad=bad), self.assertRaises(RunnerError):
                runner._attempt_budget(bad)


if __name__ == "__main__":
    unittest.main()
