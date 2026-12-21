"""Design worker: rebuilds a SolidCraft design into STEP files, one per body.

Run by the hub's process runner as: solidcraft_worker.py <solidcraft-cli> <workdir>

The work area holds:
  source/        the submitted files
  request.json   {"entry": "part.sc", "parameters": {"wall": {"value": "3", "unit": "mm"}}}
  out/           this worker writes one <body>.step per body of the design here

The entry is a native SolidCraft design (.sc), a SolidCraft design saved as
JSON (.json starting {"format": "solidcraft/N", ...}, which is what the browser
editor's document.export gives), or a SolidCraft command script (.json,
{"commands": [...]}). Each parameter must already be one of the
design's own parameters; it is set as "<value> <unit>" for mm, cm, m, in and
deg, and as a bare number for count and ratio. SolidCraft refuses a value of
the wrong kind, such as an angle for a length. Any other unit is refused
before SolidCraft runs. Every body must be closed, and its name is the
output's name.

The worker has no authority. It is expected to run with no network and with
write access to the work area only; the runner applies that, not this file.
It refuses any SolidCraft binary but the pinned release: its standalone
solidcraft-cli for Linux x86_64 or for macOS on Apple silicon.
"""

import hashlib
import json
import pathlib
import re
import resource
import shutil
import stat
import subprocess
import sys
import tempfile

SOLIDCRAFT_VERSION = "0.68.0"
# The standalone Linux x86_64 solidcraft-cli of the release.
SOLIDCRAFT_SHA256 = "4e6b63f4ec880ee9896059ed051deed485ab277163081c1d0fa879b4c3b647d7"
# The standalone macOS aarch64 solidcraft-cli of the same release, which the Mac app bundles.
SOLIDCRAFT_MACOS_SHA256 = "32423c586c61f6175922da59cd50da5adc6e9e8264a887c6059d44748143ecdf"
_PINNED = {SOLIDCRAFT_SHA256, SOLIDCRAFT_MACOS_SHA256}
TIMEOUT_SECONDS = 120
MAX_SOURCE_FILES = 64
MAX_SOURCE_BYTES = 4 << 20
MAX_COMMANDS = 1024
MAX_OUTPUTS = 64
MAX_OUTPUT_BYTES = 64 << 20
MAX_REPORT_BYTES = 32 << 20

_UNITS = {"mm", "cm", "m", "in", "deg"}
_BARE = {"count", "ratio"}
_OUTPUT_SEPARATOR = re.compile(r"[^A-Za-z0-9_-]+")
_NUMBER = re.compile(r"-?[0-9]+(\.[0-9]+)?")
# Commands that reach past the design: the app, its settings, plugins and stored blobs.
_OUTSIDE = {"config", "diagnostics", "engine", "panel", "plugin", "settings", "storage", "tab", "ui", "window"}
_COMMAND = re.compile(r"[a-z0-9_]+(\.[a-z0-9_]+)+")
# Free text, never read as a file name.
_TEXT = {"comment", "description", "label", "note", "title"}
_PARENT = re.compile(r"(^|/)\.\.(/|$)")
_DESIGN = re.compile(r"solidcraft/[0-9]{1,6}")
_SOURCE_COMPONENT = re.compile(r"[A-Za-z0-9._-]+")


class Refused(Exception):
    """The design cannot be rebuilt as asked. Nothing is written to out/."""


def parameters(given: dict) -> dict[str, str]:
    """Each parameter as a SolidCraft expression. Raises Refused for a unit it does not take."""
    expressions = {}
    for name, value in given.items():
        unit, number = value["unit"], str(value["value"])
        if not _NUMBER.fullmatch(number):
            raise Refused(f"parameter {name!r} has value {number!r}, not a decimal number")
        if unit in _UNITS:
            expressions[name] = f"{number} {unit}"
        elif unit in _BARE:
            expressions[name] = number
        else:
            raise Refused(f"parameter {name!r} has unit {unit!r}; this worker takes "
                          f"{', '.join(sorted(_UNITS | _BARE))}")
    return expressions


def contained(commands: list) -> None:
    """Refuses a command script that could reach a file outside the source tree. SolidCraft runs from the source
    tree, so a relative name such as "bracket.step" is a submitted file; an absolute name, a home folder, a parent
    folder, a URL, a backslash and a command outside the design are refused. SolidCraft reads a step's command
    from `command` or `id`, trimmed and in any case, so both are checked that way."""
    def unsafe_argument(key, value):
        if isinstance(value, str):
            trimmed = value.strip()
            return "\0" in value or (key not in _TEXT and (
                trimmed.startswith(("/", "~")) or _PARENT.search(trimmed) or "\\" in value or ":" in value))
        if isinstance(value, dict):
            return any(unsafe_argument(key, item) for key, item in value.items())
        if isinstance(value, list):
            return any(unsafe_argument("", item) for item in value)
        return False

    if len(commands) > MAX_COMMANDS:
        raise Refused(f"commands must be an array of at most {MAX_COMMANDS} steps")
    for index, step in enumerate(commands, 1):
        names = [step.get(key) for key in ("command", "id") if step.get(key) is not None] \
            if isinstance(step, dict) else []
        if not names or not all(isinstance(name, str) for name in names):
            raise Refused(f"step {index} is not a command")
        names = [name.strip().lower() for name in names]
        if not all(_COMMAND.fullmatch(name) for name in names):
            raise Refused(f"step {index} is not a command")
        if any(unsafe_argument(key, value) for key, value in step.items() if key not in ("command", "id")):
            raise Refused(f"step {index} names a file outside the source tree")
        for name in names:
            namespace = name.split(".")[0]
            if namespace in _OUTSIDE or (namespace == "file" and name != "file.import"):
                raise Refused(f"step {index}: {name} reaches outside the design")


def regular_size(path: pathlib.Path) -> int:
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise Refused(f"{path.name} is not an ordinary file in the work area")
    return info.st_size


def directory(path: pathlib.Path) -> None:
    if not stat.S_ISDIR(path.lstat().st_mode):
        raise Refused(f"{path.name} is not a directory in the work area")


def check_source(source: pathlib.Path) -> None:
    directory(source)
    count, size = 0, 0
    for path in source.rglob("*"):
        if stat.S_ISDIR(path.lstat().st_mode):
            continue
        count += 1
        size += regular_size(path)
        if count > MAX_SOURCE_FILES or size > MAX_SOURCE_BYTES:
            raise Refused(f"the source exceeds {MAX_SOURCE_FILES} files or {MAX_SOURCE_BYTES} bytes")


def read_json(path: pathlib.Path, limit: int):
    if regular_size(path) > limit:
        raise Refused(f"{path.name} exceeds {limit} bytes")
    return json.loads(path.read_text(encoding="utf-8"))


def limits() -> None:
    caps = [(resource.RLIMIT_CPU, 100), (resource.RLIMIT_FSIZE, MAX_OUTPUT_BYTES + 1024),
            (resource.RLIMIT_NOFILE, 128), (resource.RLIMIT_CORE, 0)]
    if sys.platform != "darwin":
        caps.append((resource.RLIMIT_AS, 2 << 30))
    for limit, value in caps:
        _, hard = resource.getrlimit(limit)
        cap = min(hard, value) if hard != resource.RLIM_INFINITY else value
        resource.setrlimit(limit, (cap, cap))


def pinned(binary: pathlib.Path) -> None:
    digest = hashlib.sha256()
    try:
        with binary.open("rb") as handle:
            for block in iter(lambda: handle.read(1 << 20), b""):
                digest.update(block)
    except OSError as error:
        raise Refused(f"cannot read the SolidCraft binary {binary}: {error.strerror}") from error
    if digest.hexdigest() not in _PINNED:
        raise Refused(f"{binary} is not the pinned standalone solidcraft-cli {SOLIDCRAFT_VERSION}")


def engine(binary: pathlib.Path, work: pathlib.Path, folder: pathlib.Path, *args: str) -> None:
    """Runs SolidCraft in `folder`, a fresh copy of the source tree, so a file one run writes or saves is never
    read by the next."""
    scratch = work / "tmp"
    scratch.mkdir(mode=0o700, exist_ok=True)
    directory(scratch)
    env = dict.fromkeys(("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME",
                         "XDG_DATA_HOME", "XDG_RUNTIME_DIR"), str(scratch))
    env.update(PATH="/usr/bin:/bin", LANG="C")
    command = [str(binary), "--max-file-size", "64MiB", "--plugins-dir", str(work / "plugins"), *args,
               "--quiet", "--validation", "each_step"]
    if sys.platform == "darwin":
        env["MallocNanoZone"] = "0"
        # Enter the limit from a fresh shell rather than from Python's forked address space.
        cap = (34 if os.uname().machine == "x86_64" else 8) << 20
        command = ["/bin/sh", "-c", 'ulimit -v "$1" || exit 1; shift; exec "$@"',
                   "solidcraft-start", str(cap), *command]
    with tempfile.TemporaryFile(dir=scratch) as stderr:
        try:
            result = subprocess.run(
                command,
                cwd=folder, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=stderr,
                timeout=TIMEOUT_SECONDS, check=False, preexec_fn=limits,
            )
        except subprocess.TimeoutExpired as error:
            raise Refused(f"SolidCraft did not finish in {TIMEOUT_SECONDS} s") from error
        if result.returncode:
            stderr.seek(max(0, stderr.seek(0, 2) - 4096))
            lines = [line for line in stderr.read().decode("utf-8", "replace").splitlines()
                     if line.strip() and "XDG_RUNTIME_DIR" not in line]
            raise Refused(f"SolidCraft: {lines[-1] if lines else f'exit {result.returncode}'}")


def output_name(body_name: str) -> str:
    if 1 <= len(body_name) <= 64 and not _OUTPUT_SEPARATOR.search(body_name):
        return body_name
    return _OUTPUT_SEPARATOR.sub("_", body_name).strip("_")[:64] or "Body"


def rebuild(binary: pathlib.Path, work: pathlib.Path) -> None:
    pinned(binary)
    request = read_json(work / "request.json", MAX_SOURCE_BYTES)
    source = work / "source"
    check_source(source)
    if any(component in (".", "..") or not _SOURCE_COMPONENT.fullmatch(component)
           for component in request["entry"].split("/")):
        raise Refused("the entry file is outside the source tree")
    entry = source / request["entry"]
    if entry.suffix not in (".sc", ".json"):
        raise Refused("the entry must be a SolidCraft design (.sc or .json) or command script (.json)")
    is_design = entry.suffix == ".sc"
    if entry.suffix == ".json":
        try:
            steps = read_json(entry, MAX_SOURCE_BYTES)
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise Refused(f"the entry is not JSON: {error}") from error
        is_design = isinstance(steps, dict) and _DESIGN.fullmatch(str(steps.get("format", ""))) is not None
        if not is_design:
            if not isinstance(steps, dict) or not isinstance(steps.get("commands"), list):
                raise Refused('a JSON entry is a design {"format": "solidcraft/N", ...} '
                              'or a command script {"commands": [...]}')
            contained(steps["commands"])
    else:
        regular_size(entry)
    out = work / "out"
    if out.exists() or out.is_symlink():
        directory(out)
        if any(out.iterdir()):
            raise Refused("out is not empty")
    scratch = work / "solidcraft"
    scratch.mkdir()
    params = scratch / "parameters.json"
    params.write_text(json.dumps(parameters(request["parameters"])), encoding="utf-8")
    measured = scratch / "measured.json"
    relative = entry.relative_to(source)

    def staged(name: str) -> tuple[pathlib.Path, pathlib.Path]:
        folder = scratch / name
        shutil.copytree(source, folder, symlinks=True)
        return folder, folder / relative

    folder, copy = staged("eval")
    design = ["--in", str(copy)] if is_design else [str(copy)]
    engine(binary, work, folder, "eval", *design, "--params-file", str(params), "--json-out", str(measured))
    evaluated = read_json(measured, MAX_REPORT_BYTES)
    declared = {p.get("name"): p.get("unit") for p in evaluated.get("params") or [] if isinstance(p, dict)}
    for name, value in request["parameters"].items():
        if value["unit"] in _BARE and declared.get(name):
            raise Refused(f"parameter {name!r} is a {value['unit']}, but the design gives it the unit "
                          f"{declared[name]!r}")
    bodies = evaluated.get("bodies") or []
    if not bodies:
        raise Refused("the design has no bodies")
    if len(bodies) > MAX_OUTPUTS:
        raise Refused(f"the design has more than {MAX_OUTPUTS} bodies")
    names = {}
    used = set()
    for body in bodies:
        name = body.get("name")
        if not isinstance(name, str):
            raise Refused("a body has no name")
        if body.get("closed") is not True:
            raise Refused(f"body {name} is not a closed solid")
        output = output_name(name)
        folded = output.casefold()
        if folded in used:
            raise Refused(f"two bodies map to the same output name {output!r}, ignoring case")
        used.add(folded)
        names[output] = name
    out.mkdir(exist_ok=True)
    exports = [{"command": "file.export", "params": {"path": str(out / f"{output}.step"), "bodies": [name]}}
               for output, name in sorted(names.items())]
    folder, copy = staged("run")
    if is_design:
        script = scratch / "export.json"
        script.write_text(json.dumps({"commands": exports}), encoding="utf-8")
        engine(binary, work, folder, "run", str(script), "--in", str(copy), "--params-file", str(params),
               "--param-check", "strict")
    else:
        script = scratch / "script.json"
        script.write_text(json.dumps({"commands": [*steps["commands"], *exports]}), encoding="utf-8")
        engine(binary, work, folder, "run", str(script), "--params-file", str(params), "--param-check", "strict")
    directory(out)
    expected = {f"{name}.step" for name in names}
    total = 0
    for path in out.iterdir():
        size = regular_size(path)
        total += size
        if path.name not in expected or size > MAX_OUTPUT_BYTES or total > 2 * MAX_OUTPUT_BYTES:
            raise Refused("unexpected or oversized output")
    missing = [name for name in names if not (out / f"{name}.step").is_file()]
    if missing:
        raise Refused(f"SolidCraft wrote no STEP file for {', '.join(missing)}")


def materialize(binary: pathlib.Path, work: pathlib.Path) -> None:
    pinned(binary)
    overrides = json.loads((work / "parameters.json").read_text(encoding="utf-8"))
    expressions = work / "expressions.json"
    expressions.write_text(json.dumps(parameters(overrides)), encoding="utf-8")
    engine(binary, work, work, "run", "--in", "design.json", "--params-file", str(expressions),
           "--save", "editable.json")


def main(argv: list[str]) -> int:
    if len(argv) != 3 and not (len(argv) == 4 and argv[3] == "--materialize"):
        print("usage: solidcraft_worker.py <solidcraft-cli> <workdir> [--materialize]", file=sys.stderr)
        return 2
    try:
        run = materialize if len(argv) == 4 else rebuild
        run(pathlib.Path(argv[1]), pathlib.Path(argv[2]).resolve())
    except (Refused, OSError, ValueError, RecursionError, subprocess.SubprocessError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
