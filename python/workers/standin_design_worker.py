"""Stand-in design worker for the product task suite. It needs no CAD library.

Run by the hub's process runner as: standin_design_worker.py <workdir>

The work area holds source/<entry> and request.json, as for the real design
worker. The entry is JSON: {"outputs": {"<name>": "<shape>"}}, where a shape
is one of the geometry test fixtures this repository keeps (block,
plate_with_hole, l_bracket, cylinder). The worker copies that fixture's STEP
file to out/<name>.step, so the same source always gives the same bytes.

It stands in for a CAD script so the suite can run through the real hub on
any machine. It designs nothing.
"""

import json
import pathlib
import re
import shutil
import sys

FIXTURES = pathlib.Path(__file__).resolve().parents[2] / "crates" / "harness-geometry" / "tests" / "fixtures"
SHAPES = ("block", "plate_with_hole", "l_bracket", "cylinder")


def main(argv):
    if len(argv) != 2:
        print("usage: standin_design_worker.py <workdir>", file=sys.stderr)
        return 2
    work = pathlib.Path(argv[1]).resolve()
    request = json.loads((work / "request.json").read_text(encoding="utf-8"))
    source_root = (work / "source").resolve()
    entry_path = (source_root / request["entry"]).resolve()
    try:
        entry_path.relative_to(source_root)
    except ValueError:
        print(f"entry {request['entry']!r} escapes the source folder", file=sys.stderr)
        return 1
    source = json.loads(entry_path.read_text(encoding="utf-8"))
    outputs = source.get("outputs")
    if not isinstance(outputs, dict) or not outputs:
        print("the entry must name outputs", file=sys.stderr)
        return 1
    for name, shape in outputs.items():
        if not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", name):
            print(f"output name {name!r} is not letters, digits, '_' and '-'", file=sys.stderr)
            return 1
        if shape not in SHAPES:
            print(f"unknown shape {shape!r}; use one of {', '.join(SHAPES)}", file=sys.stderr)
            return 1
        shutil.copyfile(FIXTURES / f"{shape}.step", work / "out" / f"{name}.step")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
