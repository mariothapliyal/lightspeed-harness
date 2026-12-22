"""Outside programs are ended with everything they started."""

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

from lightspeed_agent import _common
from lightspeed_agent._common import run_program

# Writes a beat to the file named, many times a second. The second argument makes it ignore a request to end.
HEART = """
import signal, sys, time
if len(sys.argv) > 2:
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
for _ in range(600):
    with open(sys.argv[1], "a") as beats:
        beats.write(".")
    time.sleep(0.05)
"""


@unittest.skipUnless(os.name == "posix", "process groups are a POSIX idea")
class RunProgramTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.beats = self.folder / "beats"
        self.heart = self.folder / "heart.py"
        self.heart.write_text(HEART)

    def script(self, *args):
        """A shell script that starts the heart as a child, as a trial script starts a solver."""
        path = self.folder / "trial.sh"
        path.write_text(f'"{sys.executable}" "{self.heart}" "{self.beats}" {" ".join(args)}\necho finished\n')
        return ["sh", str(path)]

    def assert_stopped(self):
        self.assertTrue(self.beats.exists(), "the child never started")
        size = self.beats.stat().st_size
        time.sleep(0.5)
        self.assertEqual(self.beats.stat().st_size, size, "what the program started is still running")

    def wait_for_a_beat(self):
        deadline = time.monotonic() + 20
        while not self.beats.exists() and time.monotonic() < deadline:
            time.sleep(0.02)

    def test_a_program_past_its_time_is_ended_with_what_it_started(self):
        started = time.monotonic()
        with self.assertRaises(subprocess.TimeoutExpired):
            run_program(self.script(), timeout_s=2)
        self.assertLess(time.monotonic() - started, 10)
        self.assert_stopped()

    def test_a_child_that_ignores_the_request_is_ended_after_the_grace(self):
        with mock.patch.object(_common, "STOP_GRACE_S", 0.3), self.assertRaises(subprocess.TimeoutExpired):
            run_program(self.script("stubborn"), timeout_s=2)
        self.assert_stopped()

    def test_an_interrupt_ends_the_program_too(self):
        real = subprocess.Popen.communicate
        calls = []

        def interrupted(process, *args, **kwargs):
            if calls:
                return real(process, *args, **kwargs)
            calls.append(1)
            self.wait_for_a_beat()
            raise KeyboardInterrupt

        with mock.patch.object(subprocess.Popen, "communicate", interrupted), self.assertRaises(KeyboardInterrupt):
            run_program(self.script(), timeout_s=60)
        self.assert_stopped()

    def test_a_program_in_time_gives_its_output_and_code(self):
        done = run_program(
            [sys.executable, "-c", "import sys; print(sys.stdin.read()); sys.stderr.write('e' * 200000); sys.exit(4)"],
            input=b"given", timeout_s=60,
        )
        self.assertEqual((done.returncode, done.stdout.strip(), len(done.stderr)), (4, b"given", 200000))

    def test_a_program_that_cannot_start_is_an_os_error(self):
        with self.assertRaises(OSError):
            run_program([str(self.folder / "missing")], timeout_s=5)


if __name__ == "__main__":
    unittest.main()
