"""Shared by the tests: a real `lsh` and a hub in an empty folder."""

import os
import tempfile
import unittest
from pathlib import Path

from lightspeed_agent import Evidence, Hub, TrialOutput

REPO = Path(__file__).resolve().parents[2]


def lsh_path() -> str:
    """The built `lsh`. The tests fail without it: they prove nothing against a stand-in."""
    path = os.environ.get("LSH_BIN") or str(REPO / "target" / "debug" / "lsh")
    if not Path(path).is_file():
        raise AssertionError(f"{path} is missing; run `cargo build -p harness-cli` first")
    return path


def spec(**criterion):
    rule = {
        "primary": "cycle_time_s",
        "min_improvement_percent": 10,
        "min_trials": 3,
        "max_failed_trials": 0,
        "limits": [{"metric": "roughness_ra_um", "max": 1.6}],
        "evidence": "simulated",
    }
    rule.update(criterion)
    return {
        "title": "Adaptive clearing on pockets",
        "hypothesis": "Adaptive clearing cuts pocket cycle time by at least 10%.",
        "subject": "strategy",
        "conditions": {"material": "6061-t6", "tool": "6mm-3-flute-carbide"},
        "metrics": {
            "cycle_time_s": {"unit": "s", "better": "lower"},
            "roughness_ra_um": {"unit": "um", "better": "lower"},
        },
        "arms": {"offset": {"strategy": "offset"}, "adaptive": {"strategy": "adaptive"}},
        "baseline": "offset",
        "criterion": rule,
    }


class HubCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.root = self.folder / "data"
        self.hub = Hub(self.root, "acme", "agent-1", lsh=lsh_path())
        self.addCleanup(self.hub.close)
        self.files = 0

    def evidence(self, text=None) -> Evidence:
        self.files += 1
        path = self.folder / f"report-{self.files}.txt"
        path.write_text(text or f"made-up test report {self.files}\n")
        return Evidence(path, "text/plain")

    def source(self, times, truth="simulated", roughness=0.8, fail=()):
        """A trial source that reports made-up numbers: `times[arm]` in turn."""
        calls = []

        def run(request):
            calls.append(request)
            if (request.arm, request.attempt) in fail:
                return TrialOutput(truth=truth, failed="tool broke")
            series = times[request.arm]
            return TrialOutput(
                truth=truth,
                measurements={
                    "cycle_time_s": series[(request.attempt - 1) % len(series)],
                    "roughness_ra_um": roughness,
                },
                evidence=[self.evidence()],
            )

        run.calls = calls
        return run


WIN = {"offset": [100.0, 101.0, 99.0], "adaptive": [80.0, 81.0, 79.0]}
