import pathlib
import tempfile
import unittest

import status

AREA = """
[[area]]
name = "Area one"
doc = "docs/one.md"
state = "{state}"
built = "Built part"
not_built = ""
decisions = "pending"
prs = [12]
updated = "2026-12-22"
"""


def make_repo(root, state="built"):
    (root / "docs").mkdir(parents=True)
    (root / "docs" / "one.md").write_text("# One\n", encoding="utf-8")
    (root / "docs" / "status.toml").write_text(AREA.format(state=state), encoding="utf-8")
    block = f"{status.BEGIN}\nold\n{status.END}\n"
    (root / "README.md").write_text("# Readme\n\n" + block, encoding="utf-8")
    (root / "docs" / "README.md").write_text("# Index\n\n" + block, encoding="utf-8")


class StatusTest(unittest.TestCase):
    def test_without_tomllib_the_status_file_reads_the_same(self):
        root = pathlib.Path(__file__).resolve().parent.parent
        expected = status.load(root)
        saved = status.tomllib
        status.tomllib = None
        try:
            self.assertEqual(status.load(root), expected)
            self.assertEqual(status.run(root, check=True), [])
            with self.assertRaises(ValueError):
                status.parse_simple_toml('[[area]]\nname = """many\nlines"""\n')
            self.assertEqual(status.parse_simple_toml('[[area]]\nname = "a \\"b\\""\nprs = [1, 2]\n'),
                             {"area": [{"name": 'a "b"', "prs": [1, 2]}]})
        finally:
            status.tomllib = saved

    def test_render_then_check_and_a_stale_table_is_reported(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_repo(root)
            self.assertNotEqual(status.run(root, check=True), [])
            self.assertEqual(status.run(root), [])
            self.assertEqual(status.run(root, check=True), [])
            readme = (root / "README.md").read_text(encoding="utf-8")
            self.assertIn("| [Area one](docs/one.md) | built | Built part | - | pending |", readme)
            index = (root / "docs" / "README.md").read_text(encoding="utf-8")
            self.assertIn("[Area one](one.md)", index)
            # Changing the file without rendering makes the check fail.
            path = root / "docs" / "status.toml"
            path.write_text(AREA.format(state="partly built"), encoding="utf-8")
            problems = status.run(root, check=True)
            self.assertEqual(len(problems), 2, problems)
            self.assertIn("stale", problems[0])

    def test_a_bad_row_is_refused(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_repo(root, state="nearly done")
            problems = status.run(root)
            self.assertEqual(len(problems), 1, problems)
            self.assertIn("state must be one of", problems[0])

    def test_a_missing_block_is_reported(self):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_repo(root)
            (root / "README.md").write_text("# Readme\n", encoding="utf-8")
            problems = status.run(root)
            self.assertEqual(len(problems), 1, problems)
            self.assertIn("needs exactly one", problems[0])


if __name__ == "__main__":
    unittest.main()
