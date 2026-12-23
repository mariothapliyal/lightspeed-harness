import json
import pathlib
import shutil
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


    def test_calls_by_every_route_are_read(self):
        source = """
        class Suite:
            def direct(self, person, job):
                person.command(["job", "stop"])
                self._run_lsh("shop", "mario", "job", "halt")
            def looped(self):
                for cmd in (("make-part", "x"), ("job", "list")):
                    self._run_lsh("shop", "mario", *cmd)
            def joined(self, version):
                args = ["job", "run"]
                return self._ask(args + (["--edition", version] if version else []))
            def grown(self, job):
                args = ["job", "run"]
                args.append(f"--revision={job}")
                args += [f"--each={j}" for j in job]
                return self._command([*args, "--", job])
            def server(self):
                cmd = [str(self.lsh_bin), "--root", "r", "serve"]
                cmd.extend(["--port", "1"])
                Popen([self.lsh, "--rooot", "r", "job", "list"])
        """
        self.assertEqual(
            sorted(problem.split(": ", 1)[1] for problem in run(python=source)),
            [
                "`lsh job list` has no flag --rooot",
                "`lsh job run` has no flag --each",
                "`lsh job run` has no flag --edition",
                "`lsh job run` has no flag --revision",
                "`lsh job` has no command `halt`",
                "`lsh job` has no command `stop`",
                "lsh has no command `make-part`",
                "lsh has no command `serve`",
            ],
        )

    def test_a_call_built_at_run_time_is_counted_not_hidden(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            (root / "schema").mkdir()
            (root / "schema" / "commands.json").write_text(json.dumps(CATALOGUE), encoding="utf-8")
            package = root / "python" / "lightspeed_agent"
            package.mkdir(parents=True)
            (package / "hub.py").write_text(
                "class H:\n    def f(self, args):\n        self._command(args)\n        self._command(['job', 'list'])\n",
                encoding="utf-8",
            )
            counts = {}
            self.assertEqual(check_clients.check(root, counts), [])
            self.assertEqual(counts, {"read": 1, "unread": 1})


# Eight renames once planted in the real agent. The check, which then read only `_ask` and
# `_command`, saw two of them. Each names the file, what is written there and what to write instead.
PLANTED = (
    ("product_suite.py", '"requirement", "matrix"', '"requirement", "gone"', "has no command `gone`"),
    ("product_suite.py", '"autonomy", "run"', '"autonomy", "vanished"', "has no command `vanished`"),
    ("product_suite.py", '"--media-type", "text/plain"', '"--no-such-flag", "text/plain"', "--no-such-flag"),
    ("product_suite.py", '"--design-worker", self', '"--renamed-worker", self', "--renamed-worker"),
    ("agent_conversion.py", '"order", "declare-mandate"', '"order", "gone"', "has no command `gone`"),
    ("agent_conversion.py", '"order", "queue"', '"order", "gone"', "has no command `gone`"),
    ("agent_conversion.py", '("declare-price-book"', '("price-book-gone"', "no command `price-book-gone`"),
    ("agent_conversion.py", '"serve-mcp",', '"serve-gone",', "no command `serve-gone`"),
)


class PlantedRenamesTest(unittest.TestCase):
    """Renames a command or flag in a copy of the real agent and expects the check to say so."""

    def test_every_planted_rename_is_caught(self):
        real = check_clients.ROOT
        for name, old, new, said in PLANTED:
            with self.subTest(name=name, old=old), tempfile.TemporaryDirectory() as td:
                root = pathlib.Path(td)
                (root / "schema").mkdir()
                shutil.copy(real / check_clients.CATALOGUE, root / check_clients.CATALOGUE)
                package = root / "python" / "lightspeed_agent"
                package.mkdir(parents=True)
                source = (real / "python" / "lightspeed_agent" / name).read_text(encoding="utf-8")
                self.assertIn(old, source, "the planted rename no longer matches the source; plant it again")
                (package / name).write_text(source, encoding="utf-8")
                self.assertEqual(check_clients.check(root), [])
                (package / name).write_text(source.replace(old, new), encoding="utf-8")
                problems = check_clients.check(root)
                self.assertTrue(problems, f"nothing was said about {new}")
                self.assertIn(said, problems[0])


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
