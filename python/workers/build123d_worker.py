"""Design worker: rebuilds a build123d script into STEP files.

Run by the hub's process runner as: build123d_worker.py <workdir>

The work area holds:
  source/        the submitted files
  request.json   {"entry": "main.py", "parameters": {"wall": {"value": "3", "unit": "mm"}}}
  out/           this worker writes one <name>.step per output here

The entry file is run with a global PARAMETERS (name -> float): lengths in
millimetres (given in mm, cm, m or in), angles in degrees (deg), and bare
numbers (count, ratio). Any other unit is refused before the script runs. It must leave a global OUTPUTS: a dict
of output name -> build123d shape.

The worker has no authority. It is expected to run with no network and with
write access to the work area only; the runner applies that, not this file.
"""

import json
import pathlib
import re
import runpy
import sys

# A STEP header carries the time of export. It is fixed here so that the same
# source always gives the same bytes.
_FILE_NAME = re.compile(r"FILE_NAME\s*\((.*?)\)\s*;", re.S)
_FIXED_TIME = "'1970-01-01T00:00:00'"


def _normalise(text: str) -> str:
    def fix(match: re.Match) -> str:
        fields = match.group(1)
        first, sep, rest = fields.partition(",")
        if not sep:
            return match.group(0)
        _, sep2, after = rest.partition(",")
        if not sep2:
            return match.group(0)
        return f"FILE_NAME({first},{_FIXED_TIME},{after});"

    return _FILE_NAME.sub(fix, text, count=1)


# What one of each unit is in the kernel's units: millimetres, degrees, or a bare
# number for "count" and "ratio" (the units the hub asks for where there is none).
_UNITS = {"mm": 1.0, "cm": 10.0, "m": 1000.0, "in": 25.4, "deg": 1.0, "count": 1.0, "ratio": 1.0}


def parameters(given: dict) -> dict[str, float]:
    """Each parameter as a float in the kernel's units. Raises ValueError for a unit it does not convert."""
    converted = {}
    for name, value in given.items():
        unit = value["unit"]
        if unit not in _UNITS:
            raise ValueError(f"parameter {name!r} has unit {unit!r}; this worker converts {', '.join(_UNITS)}")
        converted[name] = float(value["value"]) * _UNITS[unit]
    return converted


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: build123d_worker.py <workdir>", file=sys.stderr)
        return 2
    work = pathlib.Path(argv[1]).resolve()
    request = json.loads((work / "request.json").read_text(encoding="utf-8"))
    source = work / "source"
    entry = (source / request["entry"]).resolve()
    if source.resolve() not in entry.parents:
        print("the entry file is outside the source tree", file=sys.stderr)
        return 2
    try:
        values = parameters(request["parameters"])
    except ValueError as error:
        print(error, file=sys.stderr)
        return 2

    from build123d import export_step  # imported late so a usage error needs no CAD kernel

    sys.path.insert(0, str(source))
    scope = runpy.run_path(str(entry), init_globals={"PARAMETERS": values})
    outputs = scope.get("OUTPUTS")
    if not isinstance(outputs, dict) or not outputs:
        print("the entry file must set OUTPUTS to a dict of name -> shape", file=sys.stderr)
        return 1
    out = work / "out"
    out.mkdir(exist_ok=True)
    for name, shape in sorted(outputs.items()):
        if not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", name):
            print(f"output name {name!r} is not letters, digits, '_' and '-'", file=sys.stderr)
            return 1
        path = out / f"{name}.step"
        export_step(shape, str(path))
        path.write_text(_normalise(path.read_text(encoding="utf-8")), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
