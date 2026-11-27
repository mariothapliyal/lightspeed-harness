#!/usr/bin/env python3
"""Checks the Markdown in this repository. Exits 1 on any problem.

- Every file under docs/ starts with YAML frontmatter holding the required keys.
- Every relative link (inline or reference style) points at an existing file.
- Every link fragment matches a heading in the target file.
"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
REQUIRED = ("title", "status", "last_updated_utc")

FENCE = re.compile(r"^(```|~~~).*?^\1[^\n]*$", re.S | re.M)
INLINE_CODE = re.compile(r"`[^`\n]*`")
INLINE_LINK = re.compile(r"\]\(\s*<?([^)\s>]*)>?(?:\s+(?:\"[^\"]*\"|'[^']*'))?\s*\)")
REFERENCE_LINK = re.compile(r"^ {0,3}\[[^\]]+\]:\s*<?(\S+?)>?(?:\s|$)", re.M)
HEADING = re.compile(r"^#{1,6}\s+(.+?)\s*#*\s*$", re.M)
SETEXT = re.compile(r"^(?!\s*$)(?! {0,3}(?:[-#>*+|]|\d+[.)]\s))(.+?)[ \t]*\n {0,3}(?:=+|-+)[ \t]*$", re.M)
FRONTMATTER = re.compile(r"\A---\n.*?\n---[ \t]*\n", re.S)
KEY = re.compile(r"^([A-Za-z_][\w-]*):\s*\S")
SCHEME = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")


def frontmatter_keys(text):
    """Returns the keys in the frontmatter block, or None if there is no closed block."""
    lines = text.split("\n")
    if not lines or lines[0].strip() != "---":
        return None
    for index in range(1, len(lines)):
        if lines[index].strip() == "---":
            found = set()
            for line in lines[1:index]:
                match = KEY.match(line)
                if match:
                    found.add(match.group(1))
            return found
    return None


def prose(text):
    """Returns text with fenced and inline code removed."""
    return INLINE_CODE.sub("", FENCE.sub("", text))


def anchors(text):
    """Returns the heading anchors GitHub generates for text."""
    seen = {}
    result = set()
    body = FENCE.sub("", FRONTMATTER.sub("", text))
    titles = [match.group(1) for match in HEADING.finditer(body)]
    titles += [match.group(1) for match in SETEXT.finditer(body)]
    for title in titles:
        title = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", title)
        title = re.sub(r"[`*]", "", title)
        title = re.sub(r"(?<!\w)_(.+?)_(?!\w)", r"\1", title)
        slug = re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")
        count = seen.get(slug, 0)
        seen[slug] = count + 1
        result.add(slug if count == 0 else f"{slug}-{count}")
    return result


def markdown_files():
    skip = {".git", "node_modules", "target"}
    return sorted(
        path
        for path in ROOT.rglob("*.md")
        if not skip.intersection(path.relative_to(ROOT).parts)
    )


def main() -> int:
    problems = []
    files = markdown_files()
    texts = {path: path.read_text(encoding="utf-8") for path in files}
    anchor_cache = {}

    for path, text in texts.items():
        rel = path.relative_to(ROOT)
        if rel.parts[0] == "docs":
            keys = frontmatter_keys(text)
            if keys is None:
                problems.append(f"{rel}: no closed frontmatter block at the top")
            else:
                for key in REQUIRED:
                    if key not in keys:
                        problems.append(f"{rel}: frontmatter is missing {key}")

        body = prose(text)
        targets = INLINE_LINK.findall(body) + REFERENCE_LINK.findall(body)
        for target in targets:
            if not target or SCHEME.match(target):
                continue
            file_part, _, fragment = target.partition("#")
            dest = (path.parent / file_part).resolve() if file_part else path
            if not dest.exists():
                problems.append(f"{rel}: broken link {target}")
                continue
            if fragment and dest.suffix == ".md" and dest.is_file():
                if dest not in anchor_cache:
                    source = texts.get(dest) or dest.read_text(encoding="utf-8")
                    anchor_cache[dest] = anchors(source)
                if fragment.lower() not in anchor_cache[dest]:
                    problems.append(f"{rel}: no heading for {target}")

    for line in problems:
        print(line)
    print(f"{len(files)} files checked, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
