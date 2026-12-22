#!/usr/bin/env python3
"""Renders docs/status.toml into the status tables of README.md and docs/README.md.

    python3 scripts/status.py           rewrite the tables
    python3 scripts/status.py --check   exit 1 if a table differs from the file

Each table sits between `<!-- status:begin -->` and `<!-- status:end -->`.
The file is the only place status is written; the tables are copies.
"""
import argparse
import pathlib
import posixpath
import re
import json
import sys

try:
    import tomllib
except ModuleNotFoundError:  # Python before 3.11, such as the python3 in Apple's Command Line Tools
    tomllib = None

ROOT = pathlib.Path(__file__).resolve().parent.parent
STATUS = pathlib.Path("docs/status.toml")
TARGETS = (pathlib.Path("README.md"), pathlib.Path("docs/README.md"))
BEGIN = "<!-- status:begin -->"
END = "<!-- status:end -->"
BLOCK = re.compile(re.escape(BEGIN) + r".*?" + re.escape(END), re.S)

STATES = ("built", "partly built", "designed", "not started")
DECISIONS = ("pending", "approved", "not stated")
FIELDS = ("name", "doc", "state", "built", "not_built", "decisions", "updated")
DATE = re.compile(r"^\d{4}-\d{2}-\d{2}$")


TABLE = re.compile(r"^\[\[(\w+)\]\]$")
PAIR = re.compile(r'^(\w+)\s*=\s*("(?:[^"\\]|\\.)*"|\[[\d,\s]*\])$')


def parse_simple_toml(text):
    """Reads the part of TOML the status file uses: comments, [[name]] tables, and keys whose
    values are one-line basic strings or lists of whole numbers. Raises ValueError on anything else.
    Used where Python has no tomllib, so the same file reads on Python before 3.11."""
    data = {}
    table = None
    for number, line in enumerate(text.splitlines(), start=1):
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        heading = TABLE.match(line)
        if heading:
            table = {}
            data.setdefault(heading.group(1), []).append(table)
            continue
        pair = PAIR.match(line)
        if pair is None or table is None:
            raise ValueError(f"line {number}: not read; write it as a key = \"text\" under [[area]]")
        key, value = pair.groups()
        if key in table:
            raise ValueError(f"line {number}: {key} is given twice")
        table[key] = json.loads(value)
    return data


def load(root=ROOT):
    """The areas in the status file, or raises ValueError naming the first problem."""
    if tomllib is None:
        data = parse_simple_toml((root / STATUS).read_text(encoding="utf-8"))
    else:
        with open(root / STATUS, "rb") as handle:
            data = tomllib.load(handle)
    areas = data.get("area")
    if not isinstance(areas, list) or not areas:
        raise ValueError(f"{STATUS}: no [[area]] tables")
    names = set()
    for index, area in enumerate(areas, start=1):
        where = f"{STATUS}: area {index}"
        for field in FIELDS:
            if not isinstance(area.get(field), str):
                raise ValueError(f"{where}: {field} must be text")
        where = f"{STATUS}: {area['name']}"
        if area["name"] in names:
            raise ValueError(f"{where}: named twice")
        names.add(area["name"])
        if area["state"] not in STATES:
            raise ValueError(f"{where}: state must be one of {', '.join(STATES)}")
        if area["decisions"] not in DECISIONS:
            raise ValueError(f"{where}: decisions must be one of {', '.join(DECISIONS)}")
        if not DATE.match(area["updated"]):
            raise ValueError(f"{where}: updated must be YYYY-MM-DD")
        if not (root / area["doc"]).is_file():
            raise ValueError(f"{where}: doc {area['doc']} does not exist")
        prs = area.get("prs", [])
        if not isinstance(prs, list) or not all(isinstance(pr, int) and pr > 0 for pr in prs):
            raise ValueError(f"{where}: prs must be a list of pull request numbers")
        extra = set(area) - set(FIELDS) - {"prs"}
        if extra:
            raise ValueError(f"{where}: unknown field(s) {', '.join(sorted(extra))}")
    return areas


def cell(text):
    return text.replace("|", "\\|") or "-"


def render(areas, target):
    """The status table for one target file, with links relative to it."""
    lines = [
        BEGIN,
        "<!-- Written by scripts/status.py from docs/status.toml: edit that file, not this table. -->",
        "",
        "| Area | State | Built | Not built | Decisions |",
        "|---|---|---|---|---|",
    ]
    for area in areas:
        link = posixpath.relpath(area["doc"], posixpath.dirname(target.as_posix()) or ".")
        lines.append(
            f"| [{cell(area['name'])}]({link}) | {area['state']} | {cell(area['built'])} "
            f"| {cell(area['not_built'])} | {area['decisions']} |"
        )
    lines.append("")
    lines.append(END)
    return "\n".join(lines)


def apply(text, table, target):
    """text with its status block replaced by table, or raises ValueError."""
    found = BLOCK.findall(text)
    if len(found) != 1:
        raise ValueError(f"{target}: needs exactly one {BEGIN} ... {END} block, found {len(found)}")
    return BLOCK.sub(lambda _: table, text)


def run(root=ROOT, check=False):
    """Problems found, as lines; rewrites the tables unless check."""
    try:
        areas = load(root)
    except (OSError, ValueError) as error:  # tomllib.TOMLDecodeError is a ValueError
        return [str(error)]
    problems = []
    for target in TARGETS:
        path = root / target
        text = path.read_text(encoding="utf-8")
        try:
            updated = apply(text, render(areas, target), target)
        except ValueError as error:
            problems.append(str(error))
            continue
        if updated != text:
            if check:
                problems.append(f"{target}: status table is stale; run python3 scripts/status.py")
            else:
                path.write_text(updated, encoding="utf-8")
    return problems


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False)
    parser.add_argument("--check", action="store_true", help="exit 1 if a table differs from the file; write nothing")
    check = parser.parse_args(argv[1:]).check
    problems = run(ROOT, check=check)
    for line in problems:
        print(line)
    if not problems:
        print("status tables match docs/status.toml" if check else "status tables written")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
