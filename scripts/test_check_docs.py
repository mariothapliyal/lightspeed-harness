import pathlib
import tempfile
import unittest

import check_docs


class CheckDocsTest(unittest.TestCase):
    def test_crlf_frontmatter_and_anchors(self):
        text = (
            "---\r\n"
            'title: "Test"\r\n'
            "status: Current\r\n"
            'last_updated_utc: "2026-12-07"\r\n'
            "---\r\n\r\n"
            "First\r\n=====\r\n\r\n"
            "# Second\r\n"
        )
        self.assertEqual(
            check_docs.frontmatter_keys(text),
            {"title", "status", "last_updated_utc"},
        )
        self.assertEqual(check_docs.anchors(text), {"first", "second"})

    def test_empty_quoted_frontmatter_values_rejected(self):
        text = (
            "---\n"
            'title: ""\n'
            "status: ''\n"
            'last_updated_utc: "2026-12-07"\n'
            "---\n"
        )
        self.assertEqual(check_docs.frontmatter_keys(text), {"last_updated_utc"})

    def test_interleaved_setext_and_atx_heading_order(self):
        text = "Intro\n=====\n\n## Intro\n\nIntro\n-----\n"
        self.assertEqual(check_docs.anchors(text), {"intro", "intro-1", "intro-2"})
        # Verify document-order matching keeps Setext first when it appears before ATX.
        matches = sorted(
            list(check_docs.HEADING.finditer(text)) + list(check_docs.SETEXT.finditer(text)),
            key=lambda m: m.start(),
        )
        self.assertEqual(len(matches), 3)
        self.assertLess(matches[0].start(), matches[1].start())
        self.assertLess(matches[1].start(), matches[2].start())

    def test_link_escaping_repo_root_is_rejected(self):
        with tempfile.TemporaryDirectory() as outer:
            outer_path = pathlib.Path(outer)
            outside = outer_path / "secret.md"
            outside.write_text("# Outside\n", encoding="utf-8")
            repo = outer_path / "repo"
            (repo / "docs").mkdir(parents=True)
            (repo / "docs" / "a.md").write_text(
                '---\ntitle: "A"\nstatus: Current\nlast_updated_utc: "2026-12-07"\n---\n\n'
                "[escape](../../secret.md)\n",
                encoding="utf-8",
            )
            _, problems = check_docs.check_repo(repo)
            self.assertEqual(len(problems), 1)
            self.assertIn("escapes repository root", problems[0])


FRONT = '---\ntitle: "A"\nstatus: {status}\nlast_updated_utc: "{date}"\n---\n\n'


def make_repo(root, files):
    """Writes files (a dict of relative path to text) under root, with a minimal index."""
    files = dict(files)
    files.setdefault("docs/README.md", FRONT.format(status="Current", date="2026-12-22") + "# Index\n")
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


class MapChecksTest(unittest.TestCase):
    def problems(self, files):
        with tempfile.TemporaryDirectory() as td:
            root = pathlib.Path(td)
            make_repo(root, files)
            _, problems = check_docs.check_repo(root)
            return problems

    def test_a_long_frontmatter_status_is_refused(self):
        problems = self.problems(
            {"docs/a.md": FRONT.format(status="Steps 1 to 9 built on main", date="2026-12-22")}
        )
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("status must be one of", problems[0])
        self.assertEqual(
            self.problems({"docs/a.md": FRONT.format(status="Proposed", date="2026-12-22")}), []
        )

    def test_a_utc_time_is_read_without_fromisoformat(self):
        # Before Python 3.11, datetime.fromisoformat refuses a trailing Z.
        real = check_docs.datetime.datetime

        class OldDatetime(real):
            @classmethod
            def fromisoformat(cls, text):
                if text.endswith("Z"):
                    raise ValueError("Invalid isoformat string")
                return real.fromisoformat(text)

        check_docs.datetime.datetime = OldDatetime
        try:
            self.assertTrue(check_docs.is_date("2026-12-21T10:00:00Z"))
            self.assertFalse(check_docs.is_date("2026-12-21T25:00:00Z"))
            self.assertTrue(check_docs.is_date("2026-02-28"))
            self.assertFalse(check_docs.is_date("2026-02-30"))
        finally:
            check_docs.datetime.datetime = real

    def test_last_updated_must_be_a_real_date(self):
        for bad in ("2026-13-01", "Dec 2026", "2026-12-22 10:00"):
            problems = self.problems({"docs/a.md": FRONT.format(status="Current", date=bad)})
            self.assertTrue(any("last_updated_utc" in p for p in problems), (bad, problems))
        for good in ("2026-12-22", "2026-11-29T10:50:38Z"):
            self.assertEqual(
                self.problems({"docs/a.md": FRONT.format(status="Current", date=good)}), [], good
            )

    def test_a_numbered_document_missing_from_the_reading_order_is_reported(self):
        doc = FRONT.format(status="Current", date="2026-12-22")
        problems = self.problems({"docs/27-new-area.md": doc})
        self.assertEqual(problems, ["docs/README.md: 27-new-area.md is not in the reading order"])
        index = doc + "[New area](27-new-area.md)\n"
        self.assertEqual(self.problems({"docs/27-new-area.md": doc, "docs/README.md": index}), [])

    def test_a_test_file_the_recipe_does_not_name_is_reported(self):
        page = FRONT.format(status="Current", date="2026-12-22") + "| `one` | `a.rs`{} |\n| `two` | `b.rs` |\n"
        files = {"crates/one/tests/a.rs": "", "crates/one/tests/b.rs": "", "crates/two/tests/b.rs": ""}
        name = "docs/recipes/run-tests-fast.md"
        self.assertEqual(
            self.problems({**files, name: page.format("")}),
            [f"{name}: one has the test file b.rs, which its row does not name"],
        )
        self.assertEqual(self.problems({**files, name: page.format(", `b.rs`")}), [])

    def test_a_branch_named_on_a_map_page_is_reported(self):
        for line in ("Built on branch `x`.", "See feat/job-editor.", "In worktree-agent-abc."):
            problems = self.problems({"AGENTS.md": f"# Map\n\n{line}\n"})
            self.assertEqual(len(problems), 1, (line, problems))
            self.assertIn("AGENTS.md:3: names a branch", problems[0])
        # A repository folder is not a branch, and a design document may keep its build log.
        self.assertEqual(self.problems({"AGENTS.md": "# Map\n\nSee `docs/README.md`.\n"}), [])
        log = FRONT.format(status="Current", date="2026-12-22") + "Built on branch `feat/x`.\n"
        self.assertEqual(self.problems({"docs/a.md": log}), [])

    def test_a_backticked_path_that_does_not_exist_is_reported(self):
        doc = FRONT.format(status="Current", date="2026-12-22")
        problems = self.problems({"docs/a.md": doc + "See `crates/x/src/gone.rs`.\n"})
        self.assertEqual(problems, ["docs/a.md: names `crates/x/src/gone.rs`, which does not exist"])
        files = {
            "crates/x/src/here.rs": "",
            "docs/a.md": doc
            + "See `crates/x/src/here.rs:12`, `crates/x/src/here.rs::Thing`, `crates/x/src/*.rs`,"
            " and `.claude/review/shots/`.\n\n```\ncrates/in/fence.rs `crates/in/fence.rs`\n```\n",
            "docs/research/r.md": doc + "Their `docs/oracle.md`.\n",
        }
        self.assertEqual(self.problems(files), [])

    def test_agents_md_is_kept_short(self):
        self.assertEqual(self.problems({"AGENTS.md": "line\n" * check_docs.AGENTS_MAX_LINES}), [])
        problems = self.problems({"AGENTS.md": "line\n" * (check_docs.AGENTS_MAX_LINES + 1)})
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("at most", problems[0])

    def test_pages_of_packages_in_a_python_environment_are_not_checked(self):
        # The README has the reader make .cad-venv in the repository's own folder.
        page = ".cad-venv/lib/python3.12/site-packages/pkg/README.md"
        files = {page: "[Guide](docs/guide.md) and `scripts/release.sh`.\n", ".cad-venv/pyvenv.cfg": "home = /usr\n"}
        self.assertEqual(self.problems(files), [])
        self.assertEqual(len(self.problems({page: files[page]})), 2)

    def test_local_worktrees_are_not_checked(self):
        files = {".claude/worktrees/agent-x/docs/a.md": "no frontmatter, [gone](gone.md)\n"}
        self.assertEqual(self.problems(files), [])


if __name__ == "__main__":
    unittest.main()
