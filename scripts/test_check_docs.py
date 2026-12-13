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


if __name__ == "__main__":
    unittest.main()
