#!/usr/bin/env python3
"""Checks that the Python agent and the Mac app call `lsh` commands and flags that exist.

The list of what exists is schema/commands.json, written by `lsh commands`
(and kept current by a test in crates/harness-cli/tests/commands.rs). This
reads the calls as written in the source, without running anything:

- Python, in python/lightspeed_agent/: every list passed to `_command(...)`,
  `_ask(...)` or `.command(...)`, the words given to `_run_lsh(tenant, actor,
  ...)`, and every list that starts with the `lsh` program itself. A name the
  function assigns, loops over, appends to or extends is followed.
- Swift: every `command([...])` and `execute([...])` in macos/, and the
  `.value("name", ...)` and `.flag("name")` options in the same function.

A call whose words cannot be read from the source (built at run time) is
counted and said to be unread. Exits 1 on any problem.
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
# Methods that take one list of `lsh` arguments, and those that take a tenant,
# an actor and then the arguments one by one.
PYTHON_CALLS = ("_command", "_ask", "command")
PYTHON_SPREAD_CALLS = {"_run_lsh": 2}
# Attributes that hold the `lsh` program, at the head of an argument list.
PYTHON_PROGRAMS = ("lsh", "lsh_bin")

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


def _literal(element):
    """The start of an element as written: (text, whether that is all of it), or (None, False)."""
    if isinstance(element, ast.Constant) and isinstance(element.value, str):
        return element.value, True
    if isinstance(element, ast.JoinedStr) and element.values:
        first = element.values[0]
        if isinstance(first, ast.Constant) and isinstance(first.value, str):
            return first.value, False
    return None, False


def _python_words(elements):
    """(words, flags) from an argument list: the leading words, and every `--flag`. `words` is
    None when something unreadable comes before the first word."""
    words, flags, reading_words = [], [], True
    skip_value = False
    for element in elements:
        if skip_value:
            # The value of a leading global flag, such as `--design-worker PATH`.
            skip_value = False
            continue
        text, whole = _literal(element)
        if text is not None and text.startswith("--") and (text != "--" or not whole):
            if "=" in text:
                flags.append(_flag_name(text))
            elif whole:
                flags.append(text)
                if not words and reading_words:
                    skip_value = True
                    continue
            # Else the flag's own name is built at run time, so it cannot be read.
            if words:
                reading_words = False
        elif text == "--" and whole:
            break
        elif text is None or not whole or text.startswith("-"):
            if not words:
                return None, flags
            reading_words = False
        elif reading_words:
            words.append(text)
    return words or None, flags


class _Lists:
    """What the lists a function builds hold, as far as its source says."""

    def __init__(self, function):
        self.values, self.added = {}, {}
        for node in ast.walk(function):
            if isinstance(node, (ast.Assign, ast.AnnAssign)) and node.value is not None:
                targets = node.targets if isinstance(node, ast.Assign) else [node.target]
                for target in targets:
                    if isinstance(target, ast.Name):
                        self.values.setdefault(target.id, []).append(node.value)
            elif isinstance(node, ast.For) and isinstance(node.target, ast.Name):
                if isinstance(node.iter, (ast.Tuple, ast.List)):
                    self.values.setdefault(node.target.id, []).extend(node.iter.elts)
            elif isinstance(node, ast.AugAssign) and isinstance(node.target, ast.Name):
                self.added.setdefault(node.target.id, []).append(node.value)
            elif (
                isinstance(node, ast.Call)
                and isinstance(node.func, ast.Attribute)
                and node.func.attr in ("append", "extend")
                and isinstance(node.func.value, ast.Name)
                and node.args
            ):
                value = node.args[0]
                if node.func.attr == "append":
                    value = ast.List(elts=[value], ctx=ast.Load())
                self.added.setdefault(node.func.value.id, []).append(value)

    def spellings(self, value, seen=()):
        """Each list of elements `value` may stand for. An element that cannot be read is None."""
        if isinstance(value, (ast.List, ast.Tuple)):
            found = [[]]
            for element in value.elts:
                parts = (
                    self.spellings(element.value, seen) if isinstance(element, ast.Starred) else [[element]]
                )
                found = [before + part for before in found for part in parts]
            return found
        if isinstance(value, ast.ListComp):
            return [[value.elt]]
        if isinstance(value, ast.BinOp) and isinstance(value.op, ast.Add):
            return [
                left + right
                for left in self.spellings(value.left, seen)
                for right in self.spellings(value.right, seen)
            ]
        if isinstance(value, ast.IfExp):
            return self.spellings(value.body, seen) + self.spellings(value.orelse, seen)
        if isinstance(value, ast.Name) and value.id in self.values and value.id not in seen:
            seen = (*seen, value.id)
            found = [spelling for held in self.values[value.id] for spelling in self.spellings(held, seen)]
            for more in self.added.get(value.id, []):
                # Added elements may only bring options, which are the same wherever they stand.
                found = [before + part for before in found for part in self.spellings(more, seen)]
            return found
        return [[None]]


def _is_program(element):
    """Whether an element is the `lsh` program: `self.lsh`, `str(self.lsh_bin)`."""
    if isinstance(element, ast.Call) and getattr(element.func, "id", "") == "str" and len(element.args) == 1:
        element = element.args[0]
    return isinstance(element, ast.Attribute) and element.attr in PYTHON_PROGRAMS


def python_calls(source, name="<source>"):
    """Each lsh call in Python source, as (line, words, flags); words is None where they cannot be read."""
    calls = {}
    for function in ast.walk(ast.parse(source, filename=str(name))):
        if not isinstance(function, (ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        lists, assigned = _Lists(function), set()
        for node in ast.walk(function):
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute):
                if node.func.attr in PYTHON_CALLS and node.args:
                    value = node.args[0]
                elif node.func.attr in PYTHON_SPREAD_CALLS:
                    value = ast.List(elts=node.args[PYTHON_SPREAD_CALLS[node.func.attr]:], ctx=ast.Load())
                else:
                    continue
                spellings = lists.spellings(value)
            elif isinstance(node, ast.Assign) and isinstance(node.value, ast.List):
                # An argument list for a process, under the name it is then added to.
                if not node.value.elts or not _is_program(node.value.elts[0]):
                    continue
                assigned.add(id(node.value))
                spellings = [spelling[1:] for spelling in lists.spellings(node.targets[0])]
            elif isinstance(node, ast.List) and id(node) not in assigned and node.elts and _is_program(node.elts[0]):
                spellings = [spelling[1:] for spelling in lists.spellings(node)]
            else:
                continue
            for spelling in spellings:
                words, flags = _python_words(spelling)
                calls.setdefault((node.lineno, tuple(words or ()), tuple(flags)))
    return [(line, list(words) or None, list(flags)) for line, words, flags in calls]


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


def check(root=ROOT, counts=None):
    """Problems found, as lines. `counts`, if given, gets how many calls were read and how many were not."""
    problems = []
    counts = {} if counts is None else counts
    counts.update(read=0, unread=0)
    try:
        catalogue = Catalogue(json.loads((root / CATALOGUE).read_text(encoding="utf-8")))
    except (OSError, ValueError, KeyError) as error:
        return [f"{CATALOGUE}: cannot be read ({error}); run LSH_BLESS=1 cargo test -p harness-cli --test commands"]

    for folder in PYTHON_SOURCES:
        for path in sorted((root / folder).rglob("*.py")):
            rel = path.relative_to(root)
            for line, words, flags in python_calls(path.read_text(encoding="utf-8"), rel):
                if words is None:
                    # The command is chosen at run time; what stands before it is a global option.
                    counts["unread"] += 1
                    allowed, called = catalogue.globals, "lsh"
                else:
                    counts["read"] += 1
                    command, problem = catalogue.resolve(words)
                    if problem:
                        problems.append(f"{rel}:{line}: {problem}")
                        continue
                    allowed, called = catalogue.flags_of(command), f"lsh {' '.join(words)}"
                for flag in flags:
                    if flag not in allowed:
                        problems.append(f"{rel}:{line}: `{called}` has no flag {flag}")

    for folder in SWIFT_SOURCES:
        for path in sorted((root / folder).rglob("*.swift")):
            rel = path.relative_to(root)
            for line, words, options, siblings in swift_calls(path.read_text(encoding="utf-8")):
                counts["read"] += 1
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
    # One call may be read in several ways, such as with and without an option.
    return list(dict.fromkeys(problems))


def main(argv=()):
    argparse.ArgumentParser(description=__doc__.splitlines()[0], allow_abbrev=False).parse_args(argv)
    counts = {}
    problems = check(ROOT, counts)
    for line in problems:
        print(line)
    print(
        f"{counts.get('read', 0)} lsh calls checked against {CATALOGUE}: {len(problems)} problem(s); "
        f"{counts.get('unread', 0)} built at run time, so only their global options were"
    )
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
