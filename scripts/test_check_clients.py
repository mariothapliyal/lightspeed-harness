import json
import pathlib
import tempfile
import textwrap
import unittest

import check_clients

CATALOGUE = {
    "format": 1,
    "lsh": {
        "global_flags": [{"id": "root", "flag": "--root"}, {"id": "design_worker", "flag": "--design-worker"}],
        "commands": [
            {"name": "create-part", "arguments": [{"id": "part", "positional": True}]},
            {
                "name": "job",
                "commands": [
                    {"name": "run", "arguments": [{"id": "version", "flag": "--version"}]},
                    {"name": "list"},
                ],
            },
        ],
    },
}


def run(python="", swift=""):
    with tempfile.TemporaryDirectory() as td:
        root = pathlib.Path(td)
        (root / "schema").mkdir()
        (root / "schema" / "commands.json").write_text(json.dumps(CATALOGUE), encoding="utf-8")
        package = root / "python" / "lightspeed_agent"
        package.mkdir(parents=True)
        (package / "hub.py").write_text(textwrap.dedent(python), encoding="utf-8")
        (root / "macos").mkdir()
        (root / "macos" / "Harness.swift").write_text(textwrap.dedent(swift), encoding="utf-8")
        return check_clients.check(root)


class PythonCallsTest(unittest.TestCase):
    def test_known_commands_and_flags_pass(self):
        source = """
        class Hub:
            def run(self, job):
                return self._command(["job", "run", "--version=2", "--", job])
            def part(self, part):
                args = ["create-part"]
                return self._command([*args, "--", part])
            def design(self, path):
                return self._ask(["--design-worker", path, "job", "list"])
        """
        self.assertEqual(run(python=source), [])

    def test_a_renamed_flag_and_a_missing_command_are_reported(self):
        source = """
        class Hub:
            def run(self, job):
                return self._command(["job", "run", f"--revision={job}", "--", job])
            def gone(self):
                return self._command(["job", "stop"])
            def top(self):
                args = ["make-part"]
                return self._command([*args, "--", "x"])
        """
        problems = run(python=source)
        self.assertEqual(len(problems), 3, problems)
        self.assertIn("has no flag --revision", problems[0])
        self.assertIn("has no command `stop`", problems[1])
        self.assertIn("lsh has no command `make-part`", problems[2])

    def test_a_group_without_its_command_is_reported(self):
        problems = run(python='class H:\n    def f(self):\n        return self._command(["job"])\n')
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("needs one of: run, list", problems[0])


class SwiftCallsTest(unittest.TestCase):
    def test_known_commands_and_options_pass(self):
        source = """
        func jobRun(_ job: String, version: String?) throws -> Reply {
            try command(["job", "run"], version.map { [.value("version", $0)] } ?? [], positionals: [job])
        }
        func jobs() throws -> Reply {
            let (json, _, _) = try execute(Lsh.arguments(["job", "list"], options: [], positionals: []))
        }
        """
        self.assertEqual(run(swift=source), [])

    def test_an_unknown_command_or_option_is_reported(self):
        source = """
        func jobRun(_ job: String) throws -> Reply {
            try command(["job", "run"], [.value("revision", "1")], positionals: [job])
        }
        func jobStop() throws -> Reply {
            try command(["job", "stop"])
        }
        """
        problems = run(swift=source)
        self.assertEqual(len(problems), 2, problems)
        self.assertIn("flag --revision", problems[0])
        self.assertIn("has no command `stop`", problems[1])

    def test_options_built_only_to_test_argument_building_are_not_checked(self):
        source = """
        func smoke() throws {
            _ = try workspace.command(["job", "list"])
            precondition(Lsh.arguments(identity: [], ["x"], options: [.value("anything", "1"), .flag("x")]) == [])
        }
        """
        self.assertEqual(run(swift=source), [])


if __name__ == "__main__":
    unittest.main()
