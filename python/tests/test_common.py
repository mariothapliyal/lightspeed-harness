"""Outside programs are ended with everything they started, and credentials are taken out of text."""

import json
import os
import re
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

from lightspeed_agent import _common
from lightspeed_agent._common import CREDENTIAL_MARKERS, looks_like_credential, redact, run_program

REPO = Path(__file__).resolve().parents[2]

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


class RedactTest(unittest.TestCase):
    """Every key here is made up."""

    def test_what_looks_like_a_credential_is_taken_out_and_the_rest_kept(self):
        gone = "[credential removed]"
        for text, left in {
            "Command '['run.py', '--api-key', 'abc123']' timed out": f"Command '['run.py', '--api-key', '{gone}']' timed out",
            "--token=abc --speed 3": f"--token={gone} --speed 3",
            "401 for Authorization: Bearer sk-made-up at 5": f"401 for Authorization: {gone} at 5",
            "sent bearer abc.def": f"sent {gone}",
            "API_KEY=abc; stopped": f"API_KEY={gone}; stopped",
            '{"password": "hunter2", "speed": 1}': f'{{"password": "{gone}", "speed": 1}}',
            '{"password": "two \\"odd\\" words", "speed": 1}': f'{{"password": "{gone}", "speed": 1}}',
            '{"password": "", "speed": 1}': '{"password": "", "speed": 1}',
            "--password 'two words' --speed 3": f"--password '{gone}' --speed 3",
            "['--password', 'two words', '--speed']": f"['--password', '{gone}', '--speed']",
            'PASSWORD="two words" cut off, API_KEY=\'one two': f'PASSWORD="{gone}" cut off, API_KEY=\'{gone}',
            "clone https://me:pw@example.com/x": f"clone https://{gone}@example.com/x",
            "saw ghp_madeup0123 and AKIAMADEUP": f"saw {gone} and {gone}",
            "-----BEGIN RSA PRIVATE KEY-----\nabc\n-----END RSA PRIVATE KEY-----\nthen": f"{gone}\nthen",
        }.items():
            with self.subTest(text=text):
                self.assertEqual(redact(text), left)
                self.assertEqual(redact(left), left)
                self.assertFalse(looks_like_credential(left))

    def test_a_key_is_taken_out_of_json_that_was_quoted_again(self):
        """A provider's error body reaches the log as text inside text, each quote behind backslashes."""
        said: object = {"api_key": "Zx81 plqmN02", "Authorization": "Basic bWU6cHc", "code": 401}
        for deep in range(4):
            text = f"server said {json.dumps(said)}, tried 3 times"
            with self.subTest(deep=deep):
                left = redact(text)
                self.assertNotIn("Zx81", left)
                self.assertNotIn("plqmN02", left)
                self.assertNotIn("bWU6cHc", left)
                self.assertEqual(redact(left), left)
                self.assertTrue(left.startswith("server said ") and left.endswith(", tried 3 times"), left)
                # What is left is still the reply, so its other fields can be read.
                inner: object = json.loads(left[len("server said "):-len(", tried 3 times")])
                for _ in range(deep):
                    inner = json.loads(inner["error"])
                self.assertEqual(inner, {"api_key": "[credential removed]", "Authorization": "[credential removed]", "code": 401})
            said = {"error": json.dumps(said)}

    def test_plain_words_are_left_alone(self):
        for text in (
            "tool broke at 40% depth", "the token was rejected", "task-runner stopped after a disk-check",
            "KeyError: 'token'", "No module named 'secrets_tool'", "ran past 3600 s and was stopped",
        ):
            self.assertEqual(redact(text), text)

    def test_a_file_printed_as_one_long_word_is_read_in_a_moment(self):
        began = time.monotonic()
        for word in ("QUJD" * 25_000, "ab-" * 30_000, "--token-" * 10_000, "\\" * 100_000):
            self.assertEqual(redact(word), word)
        self.assertLess(time.monotonic() - began, 10)

    def test_values_known_to_be_secret_are_taken_out_wherever_they_are(self):
        self.assertEqual(redact("open sesame-1 now", ["sesame-1"]), "open [credential removed] now")
        with mock.patch.dict(os.environ, {"SOLVER_TOKEN": "plain-words-9", "AUTHOR": "somebody-long"}):
            self.assertEqual(redact("by somebody-long: plain-words-9"), "by somebody-long: [credential removed]")

    def test_text_that_still_looks_wrong_is_withheld_whole(self):
        self.assertNotIn("Bearer", redact("ends with Bearer "))
        self.assertIn("withheld", redact("ends with Bearer "))

    def test_the_marks_are_the_ones_the_hub_refuses(self):
        source = (REPO / "crates" / "harness-core" / "src" / "ledger.rs").read_text(encoding="utf-8")
        listed = re.search(r"const CREDENTIAL_MARKERS: &\[&str\] = &\[(.*?)\];", source, re.S).group(1)
        self.assertEqual(re.findall(r'"([^"]+)"', listed), list(CREDENTIAL_MARKERS))


if __name__ == "__main__":
    unittest.main()
