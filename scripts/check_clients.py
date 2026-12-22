#!/usr/bin/env python3
"""Checks that the Python agent and the Mac app call `lsh` commands and flags that exist.

The list of what exists is schema/commands.json, written by `lsh commands`
(and kept current by a test in crates/harness-cli/tests/commands.rs). This
reads the calls as written in the source, without running anything:

- Python: every list passed to `_command(...)` or `_ask(...)` in
  python/lightspeed_agent/, and every list a function assigns to a name it
  then passes with `*name`.
- Swift: every `command([...])` and `execute([...])` in macos/, and the
  `.value("name", ...)` and `.flag("name")` options in the same function.

A call whose words cannot be read from the source (built at run time) is
skipped. Exits 1 on any problem.
"""
import argparse
import ast
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CATALOGUE = pathlib.Path("schema/commands.json")
PYTHON_SOURCES = (pathlib.Path("python/lightspeed_agent"),)
SWIFT_SOURCES = (pathlib.Path("macos"),)
PYTHON_CALLS = ("_command", "_ask")

SWIFT_FUNC = re.compile(r"\bfunc\s+\w+")
SWIFT_CALL = re.compile(r"\b(?:command|execute|execute\(Lsh\.arguments)\(\s*\[([^\]]*)\]")
# A call to Lsh.arguments that does not run lsh (the smoke test checks how
# arguments are built); its options belong to no command.
SWIFT_BUILD_ONLY = re.compile(r"(?<!execute\()\bLsh\.arguments\(")
SWIFT_WORD = re.compile(r'^\s*"([^"\\]*)"\s*$')
SWIFT_OPTION = re.compile(r'\.(?:value|flag)\(\s*"([^"\\]+)"')


class Catalogue:
    """The lsh command tree from schema/commands.json."""

    def __init__(self, data):
        lsh = data["lsh"]
        self.globals = {arg["flag"] for arg in lsh.get("global_flags", []) if "flag" in arg}
        self.top = {command["name"]: command for command in lsh["commands"]}
        self.every_flag = set(self.globals)
        stack = list(lsh["commands"])
        while stack:
            command = stack.pop()
            self.every_flag.update(arg["flag"] for arg in command.get("arguments", []) if "flag" in arg)
            stack.extend(command.get("commands", []))

    def resolve(self, words):
        """(command, None) for the deepest command the words name, or (None, problem)."""
        if not words:
            return None, "no command"
        command = self.top.get(words[0])
        if command is None:
            return None, f"lsh has no command `{words[0]}`"
        for word in words[1:]:
            children = {child["name"]: child for child in command.get("commands", [])}
            if not children:
                break
            if word not in children:
                return None, f"`lsh {' '.join(words[: words.index(word)])}` has no command `{word}`"
            command = children[word]
        if command.get("commands"):
            names = ", ".join(child["name"] for child in command["commands"])
            return None, f"`lsh {' '.join(words)}` needs one of: {names}"
        return command, None

    def flags_of(self, command):
        return self.globals | {arg["flag"] for arg in command.get("arguments", []) if "flag" in arg}


def _flag_name(text):
    return text.split("=", 1)[0]


def _python_words(elements):
    """(words, flags) from a list's elements: leading string words, and every `--flag`."""
    words, flags, reading_words = [], [], True
    skip_value = False
    for element in elements:
        if skip_value:
            # The value of a leading global flag, such as `--design-worker PATH`.
            skip_value = False
            continue
        text = None
        if isinstance(element, ast.Constant) and isinstance(element.value, str):
            text = element.value
        elif isinstance(element, ast.JoinedStr) and element.values:
            first = element.values[0]
            if isinstance(first, ast.Constant) and isinstance(first.value, str):
                text = first.value if first.value.startswith("--") else None
        if not words and text is not None and text.startswith("--") and "=" not in text and text != "--":
            flags.append(text)
            skip_value = True
            continue
        if text is None or text == "--" or text.startswith("-"):
            reading_words = False
        elif reading_words:
            words.append(text)
            continue
        if text is not None and text.startswith("--") and text != "--":
            flags.append(_flag_name(text))
        if text == "--":
            break
    return words, flags


def python_calls(source, name="<source>"):
    """Each lsh call in Python source, as (line, words, flags)."""
    tree = ast.parse(source, filename=str(name))
    calls = []
    for function in ast.walk(tree):
        if not isinstance(function, (ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        assigned = {}
        for node in ast.walk(function):
            if isinstance(node, (ast.Assign, ast.AnnAssign)) and isinstance(node.value, ast.List):
                targets = node.targets if isinstance(node, ast.Assign) else [node.target]
                for target in targets:
                    if isinstance(target, ast.Name):
                        assigned.setdefault(target.id, []).append(node.value)
        for node in ast.walk(function):
            if not (
                isinstance(node, ast.Call)
                and isinstance(node.func, ast.Attribute)
                and node.func.attr in PYTHON_CALLS
                and node.args
                and isinstance(node.args[0], ast.List)
            ):
                continue
            elements = node.args[0].elts
            if elements and isinstance(elements[0], ast.Starred):
                starred = elements[0].value
                if not isinstance(starred, ast.Name) or starred.id not in assigned:
                    continue
                for prefix in assigned[starred.id]:
                    words, flags = _python_words(prefix.elts)
                    _, more = _python_words(elements[1:])
                    calls.append((prefix.lineno, words, flags + more))
                continue
            words, flags = _python_words(elements)
            calls.append((node.lineno, words, flags))
    return calls


def _without_build_only(body):
    """body without the text of each Lsh.arguments(...) call that does not run lsh."""
    kept, position = [], 0
    for match in SWIFT_BUILD_ONLY.finditer(body):
        if match.start() < position:
            continue
        depth, index = 0, match.end() - 1
        while index < len(body):
            depth += {"(": 1, ")": -1}.get(body[index], 0)
            if depth == 0:
                break
            index += 1
        kept.append(body[position : match.start()])
        position = index + 1
    kept.append(body[position:])
    return "".join(kept)


def swift_calls(source):
    """Each lsh call in Swift source, as (line, words, flags of its function)."""
    starts = [match.start() for match in SWIFT_FUNC.finditer(source)] + [len(source)]
    calls = []
    for begin, end in zip([0] + starts[:-1], starts):
        body = source[begin:end]
        options = ["--" + name for name in SWIFT_OPTION.findall(_without_build_only(body))]
        found = []
        for match in SWIFT_CALL.finditer(body):
            items = [item for item in match.group(1).split(",") if item.strip()]
            words = [SWIFT_WORD.match(item) for item in items]
            if not words or not all(words):
                continue
            line = source.count("\n", 0, begin + match.start()) + 1
            found.append((line, [word.group(1) for word in words]))
        for index, (line, words) in enumerate(found):
            # Options are checked once per function, against all its commands.
            calls.append((line, words, options if index == 0 else [], [w for _, w in found]))
    return calls


def check(root=ROOT):
    problems = []
    try:
        catalogue = Catalogue(json.loads((root / CATALOGUE).read_text(encoding="utf-8")))
    except (OSError, ValueError, KeyError) as error:
        return [f"{CATALOGUE}: cannot be read ({error}); run LSH_BLESS=1 cargo test -p harness-cli --test commands"]

    for folder in PYTHON_SOURCES:
        for path in sorted((root / folder).rglob("*.py")):
            rel = path.relative_to(root)
            for line, words, flags in python_calls(path.read_text(encoding="utf-8"), rel):
                command, problem = catalogue.resolve(words)
                if problem:
                    problems.append(f"{rel}:{line}: {problem}")
                    continue
                for flag in flags:
                    if flag not in catalogue.flags_of(command):
                        problems.append(f"{rel}:{line}: `lsh {' '.join(words)}` has no flag {flag}")

    for folder in SWIFT_SOURCES:
        for path in sorted((root / folder).rglob("*.swift")):
            rel = path.relative_to(root)
            for line, words, options, siblings in swift_calls(path.read_text(encoding="utf-8")):
                command, problem = catalogue.resolve(words)
                if problem:
                    problems.append(f"{rel}:{line}: {problem}")
                    continue
                allowed = set(catalogue.globals)
                for sibling in siblings:
                    resolved, _ = catalogue.resolve(sibling)
                    if resolved is not None:
                        allowed |= catalogue.flags_of(resolved)
                for flag in options:
                    if flag not in allowed:
                        problems.append(f"{rel}:{line}: no command called here has the flag {flag}")
    return problems


def main(argv=()):
    argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False).parse_args(argv)
    problems = check(ROOT)
    for line in problems:
        print(line)
    print(f"lsh calls checked against {CATALOGUE}: {len(problems)} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
