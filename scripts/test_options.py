"""No command in python/ or scripts/ may guess what a shortened or misspelt option means.

`agent_conversion --mode openai` was once read as `--model openai`, so the
stand-in agent ran and the report read as a live model's perfect score.
"""
import ast
import contextlib
import io
import pathlib
import unittest

import check_clients
import check_docs
import status

ROOT = pathlib.Path(__file__).resolve().parent.parent


def parsers(source):
    """The line of each parser `source` makes, and whether it turns abbreviation off."""
    for node in ast.walk(ast.parse(source)):
        if not isinstance(node, ast.Call):
            continue
        name = getattr(node.func, "attr", getattr(node.func, "id", ""))
        if name in ("ArgumentParser", "add_parser"):
            off = any(
                keyword.arg == "allow_abbrev"
                and isinstance(keyword.value, ast.Constant)
                and keyword.value.value is False
                for keyword in node.keywords
            )
            yield node.lineno, off


class OptionsTest(unittest.TestCase):
    def test_every_parser_refuses_a_shortened_option(self):
        found, guessing = 0, []
        for folder in ("python", "scripts"):
            for path in sorted((ROOT / folder).rglob("*.py")):
                if ".cad-venv" in path.parts or "site-packages" in path.parts:
                    continue
                for line, off in parsers(path.read_text(encoding="utf-8")):
                    found += 1
                    if not off:
                        guessing.append(f"{path.relative_to(ROOT)}:{line}")
        self.assertGreater(found, 10)
        self.assertEqual(guessing, [], "these parsers guess at a shortened option; pass allow_abbrev=False")

    def test_a_parser_that_guesses_is_seen(self):
        self.assertEqual(
            list(parsers("argparse.ArgumentParser()\nactions.add_parser('x', allow_abbrev=False)\n")),
            [(1, False), (2, True)],
        )

    def test_an_unknown_option_stops_a_script_before_it_does_anything(self):
        for main in (status.main, lambda argv: check_docs.main(argv[1:]), lambda argv: check_clients.main(argv[1:])):
            for option in ("--chek", "--che", "--fix"):
                with self.subTest(option=option), contextlib.redirect_stderr(io.StringIO()) as said:
                    with self.assertRaises(SystemExit) as stopped:
                        main(["script", option])
                self.assertEqual(stopped.exception.code, 2)
                self.assertIn(option, said.getvalue())


if __name__ == "__main__":
    unittest.main()
