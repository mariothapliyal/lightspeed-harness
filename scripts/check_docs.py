#!/usr/bin/env python3
"""Checks the Markdown in this repository. Exits 1 on any problem.

- Every file under docs/ starts with YAML frontmatter holding the required keys,
  a `status` of one word from STATUSES (the detail lives in docs/status.toml),
  and a `last_updated_utc` that is a real date.
- Every relative link (inline or reference style) points at an existing file.
- Every link fragment matches a heading in the target file.
- Every numbered design document (docs/NN-*.md) is in the reading order of
  docs/README.md.
- Every path in backticks that starts with a top-level folder of this
  repository exists. A design document names a file it only plans without
  backticks. docs/research/ is skipped: its paths are other repositories'.
- The pages an agent reads first (AGENTS.md, README.md, docs/README.md and
  docs/status.toml) name no branch: status is on `main` or it is not built.
- AGENTS.md is a map of at most AGENTS_MAX_LINES lines.
"""
import argparse
import datetime
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
REQUIRED = ("title", "status", "last_updated_utc")
STATUSES = ("Current", "Approved", "Proposed", "Draft", "Superseded")
AGENTS_MAX_LINES = 150
NO_BRANCH_FILES = ("AGENTS.md", "README.md", "docs/README.md", "docs/status.toml")
BRANCH = re.compile(
    r"(?<![\w/.-])(?:feat|fix|hotfix|claude|devin|chore|perf)/[\w.-]+|\bworktree-agent-\w+"
    r"|\bon (?:a |the same )?branch\b",
    re.I,
)
TOP_FOLDERS = ("crates/", "docs/", "python/", "macos/", "scripts/", "schema/", ".github/", ".claude/")
# Folders a document may name that are kept locally and never committed.
LOCAL_ONLY = (".claude/review/", ".claude/worktrees/")
NUMBERED_DOC = re.compile(r"^\d{2}-[\w-]+\.md$")
CODE_SPAN = re.compile(r"`([^`\n]+)`")

FENCE = re.compile(r"^(```|~~~).*?^\1[^\n]*$", re.S | re.M)
INLINE_CODE = re.compile(r"`[^`\n]*`")
INLINE_LINK = re.compile(r"\]\(\s*<?([^)\s>]*)>?(?:\s+(?:\"[^\"]*\"|'[^']*'))?\s*\)")
REFERENCE_LINK = re.compile(r"^ {0,3}\[[^\]]+\]:\s*<?(\S+?)>?(?:\s|$)", re.M)
HEADING = re.compile(r"^#{1,6}\s+(.+?)\s*#*\s*$", re.M)
SETEXT = re.compile(r"^(?!\s*$)(?! {0,3}(?:[-#>*+|]|\d+[.)]\s))(.+?)[ \t]*\n {0,3}(?:=+|-+)[ \t]*$", re.M)
FRONTMATTER = re.compile(r"\A---\n.*?\n---[ \t]*\n", re.S)
KEY = re.compile(r"^([A-Za-z_][\w-]*):[ \t]*(.*?)[ \t]*$")
SCHEME = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")


def normalize(text):
    """Normalizes CRLF and lone CR line endings to LF."""
    return text.replace("\r\n", "\n").replace("\r", "\n")


def frontmatter_keys(text):
    """Returns the non-empty keys in the frontmatter block, or None if there is no closed block."""
    lines = normalize(text).split("\n")
    if not lines or lines[0].strip() != "---":
        return None
    for index in range(1, len(lines)):
        if lines[index].strip() == "---":
            found = set()
            for line in lines[1:index]:
                match = KEY.match(line)
                if match:
                    value = match.group(2)
                    if value and value not in ('""', "''"):
                        found.add(match.group(1))
            return found
    return None


def frontmatter_values(text):
    """Returns the frontmatter as a dict of key to unquoted value, or None if there is no closed block."""
    lines = normalize(text).split("\n")
    if not lines or lines[0].strip() != "---":
        return None
    for index in range(1, len(lines)):
        if lines[index].strip() == "---":
            values = {}
            for line in lines[1:index]:
                match = KEY.match(line)
                if match:
                    value = match.group(2)
                    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
                        value = value[1:-1]
                    values[match.group(1)] = value
            return values
    return None


def is_date(text):
    """Whether text is a real UTC date, YYYY-MM-DD, or a UTC time, YYYY-MM-DDTHH:MM:SSZ."""
    # strptime, not fromisoformat: before Python 3.11 fromisoformat refuses a trailing Z.
    if re.fullmatch(r"\d{4}-\d{2}-\d{2}", text):
        layout = "%Y-%m-%d"
    elif re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z", text):
        layout = "%Y-%m-%dT%H:%M:%SZ"
    else:
        return False
    try:
        datetime.datetime.strptime(text, layout)
    except ValueError:
        return False
    return True


def code_paths(text):
    """Paths in backticks that start with a top-level folder, outside fenced code."""
    found = []
    for match in CODE_SPAN.finditer(FENCE.sub("", normalize(text))):
        candidate = match.group(1).strip()
        if not candidate.startswith(TOP_FOLDERS) or candidate.startswith(LOCAL_ONLY):
            continue
        if re.search(r"[*<>{}\[\]…$|]|\.\.\.|\s", candidate):
            continue
        candidate = re.sub(r"(?:::[\w:]+|:\d+(?:-\d+)?|#.*)$", "", candidate)
        found.append(candidate.rstrip(".,;)"))
    return found


def prose(text):
    """Returns text with fenced and inline code removed."""
    return INLINE_CODE.sub("", FENCE.sub("", normalize(text)))


def anchors(text):
    """Returns the heading anchors GitHub generates for text."""
    seen = {}
    result = set()
    body = FENCE.sub("", FRONTMATTER.sub("", normalize(text)))
    matches = sorted(
        list(HEADING.finditer(body)) + list(SETEXT.finditer(body)),
        key=lambda match: match.start(),
    )
    for match in matches:
        title = match.group(1)
        title = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", title)
        title = re.sub(r"[`*]", "", title)
        title = re.sub(r"(?<!\w)_(.+?)_(?!\w)", r"\1", title)
        slug = re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")
        count = seen.get(slug, 0)
        seen[slug] = count + 1
        result.add(slug if count == 0 else f"{slug}-{count}")
    return result


def markdown_files(root=ROOT):
    skip = {".git", "node_modules", "target"}
    # A Python environment, such as the .cad-venv the README sets up, holds other projects' pages.
    environments = {marker.parent for marker in root.rglob("pyvenv.cfg")}
    return sorted(
        path
        for path in root.rglob("*.md")
        if not skip.intersection(path.relative_to(root).parts)
        and not environments.intersection(path.parents)
        and not path.relative_to(root).as_posix().startswith(LOCAL_ONLY)
    )


def check_repo(root=ROOT):
    problems = []
    files = markdown_files(root)
    texts = {path: normalize(path.read_text(encoding="utf-8")) for path in files}
    anchor_cache = {}

    for path, text in texts.items():
        rel = path.relative_to(root)
        if rel.parts[0] == "docs":
            keys = frontmatter_keys(text)
            if keys is None:
                problems.append(f"{rel}: no closed frontmatter block at the top")
            else:
                for key in REQUIRED:
                    if key not in keys:
                        problems.append(f"{rel}: frontmatter is missing {key}")
                values = frontmatter_values(text) or {}
                status = values.get("status", "")
                if "status" in keys and status not in STATUSES:
                    problems.append(
                        f"{rel}: frontmatter status must be one of {', '.join(STATUSES)};"
                        " put the detail in docs/status.toml"
                    )
                updated = values.get("last_updated_utc", "")
                if "last_updated_utc" in keys and not is_date(updated):
                    problems.append(f"{rel}: last_updated_utc must be a UTC date, YYYY-MM-DD")

        if not rel.as_posix().startswith("docs/research/"):
            for named in code_paths(text):
                if not (root / named).exists():
                    problems.append(f"{rel}: names `{named}`, which does not exist")

        body = prose(text)
        targets = INLINE_LINK.findall(body) + REFERENCE_LINK.findall(body)
        for target in targets:
            if not target or SCHEME.match(target):
                continue
            file_part, _, fragment = target.partition("#")
            dest = (path.parent / file_part).resolve() if file_part else path
            if not dest.is_relative_to(root):
                problems.append(f"{rel}: link escapes repository root: {target}")
                continue
            if not dest.exists():
                problems.append(f"{rel}: broken link {target}")
                continue
            if fragment and dest.suffix == ".md" and dest.is_file():
                if dest not in anchor_cache:
                    source = texts.get(dest) or normalize(dest.read_text(encoding="utf-8"))
                    anchor_cache[dest] = anchors(source)
                if fragment.lower() not in anchor_cache[dest]:
                    problems.append(f"{rel}: no heading for {target}")

    problems.extend(check_map_pages(root, texts))
    problems.extend(check_test_table(root, texts))
    return files, problems


def check_map_pages(root, texts):
    """Checks that the pages an agent reads first are true now."""
    problems = []
    index = root / "docs" / "README.md"
    if index.exists():
        listed = set(INLINE_LINK.findall(prose(texts.get(index) or normalize(index.read_text(encoding="utf-8")))))
        for path in sorted((root / "docs").glob("*.md")):
            if NUMBERED_DOC.match(path.name) and path.name not in listed:
                problems.append(f"docs/README.md: {path.name} is not in the reading order")
    for name in NO_BRANCH_FILES:
        path = root / name
        if not path.exists():
            continue
        for number, line in enumerate(normalize(path.read_text(encoding="utf-8")).split("\n"), 1):
            match = BRANCH.search(line)
            if match:
                problems.append(
                    f"{name}:{number}: names a branch ({match.group(0)}); say what is on main, or that it is not built"
                )
    agents = root / "AGENTS.md"
    if agents.exists():
        count = len(normalize(agents.read_text(encoding="utf-8")).rstrip("\n").split("\n"))
        if count > AGENTS_MAX_LINES:
            problems.append(
                f"AGENTS.md: {count} lines; keep it a map of at most {AGENTS_MAX_LINES} lines"
            )
    return problems


def check_test_table(root, texts):
    """The page that says where the tests are names every crate's test files."""
    page = root / "docs/recipes/run-tests-fast.md"
    if page not in texts:
        return []
    rows = [line for line in texts[page].splitlines() if line.startswith("|")]
    problems = []
    for folder in sorted((root / "crates").glob("*/tests")):
        crate = folder.parent.name
        named = " ".join(row for row in rows if f"`{crate}`" in row)
        problems.extend(
            f"{page.relative_to(root)}: {crate} has the test file {test.name}, which its row does not name"
            for test in sorted(folder.glob("*.rs"))
            if f"`{test.name}`" not in named
        )
    return problems


def main(argv=()) -> int:
    argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False).parse_args(argv)
    files, problems = check_repo(ROOT)
    for line in problems:
        print(line)
    print(f"{len(files)} files checked, {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
