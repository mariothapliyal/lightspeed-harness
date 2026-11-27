#!/usr/bin/env python3
"""Checks docs: frontmatter present, relative links resolve. Exits 1 on any problem."""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LINK = re.compile(r"\]\(([^)#\s]+)(#[^)]*)?\)")
REQUIRED = ("title:", "status:", "last_updated_utc:")


def main() -> int:
    problems = []
    files = [ROOT / "README.md", *sorted((ROOT / "docs").rglob("*.md"))]
    for path in files:
        text = path.read_text(encoding="utf-8")
        rel = path.relative_to(ROOT)
        if path.parent != ROOT:
            head = text.split("---", 2)[1] if text.startswith("---\n") else ""
            for key in REQUIRED:
                if key not in head:
                    problems.append(f"{rel}: frontmatter is missing {key}")
        for match in LINK.finditer(text):
            target = match.group(1)
            if re.match(r"[a-z]+:", target):
                continue
            if not (path.parent / target).resolve().exists():
                problems.append(f"{rel}: broken link {target}")
    for line in problems:
        print(line)
    print(f"{len(files)} files checked, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
