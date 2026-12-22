"""Agent-side FieldCraft worker: a pinned `fieldcraft-cli mcp`, its known-answer checks and
simulated R&D trials and the advisory thin-section DFM check.

Results are simulated evidence. The worker never approves a program; `simulate` records a
simulated trial through the hub only after the known-answer checks pass.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import queue
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Mapping, Sequence

from ._common import file_digest, read_bounded as _read_bounded
from .hub import Hub, HubError, Refused
from .research import Evidence, ExperimentRunner, RunnerError, TrialOutput

FIELDCRAFT_VERSION = "0.11.0"
# fieldcraft-cli inside the official fieldcraft-0.11.0-linux-x86_64.tar.gz.
FIELDCRAFT_SHA256 = "afb9038b5b081173bc16c9b29999858caa9be2031fe6b0ea02018567cbb4ab72"
PROTOCOL_VERSION = "2025-06-18"
MAX_REPLY_BYTES = 16 * 1024 * 1024
MAX_STEP_BYTES = 64 * 1024 * 1024
MAX_STDERR_BYTES = 8 * 1024
MAX_DOFS = 500_000
DEFAULT_TIMEOUT_S = 120.0
MAX_CONVERGENCE_CHANGE = 0.01
# A DFM deflection whose meshes differ by less than this has converged for any machining decision, however
# small and so relatively noisy it is: a micrometre is below what a finishing pass holds.
MAX_CONVERGENCE_CHANGE_MM = 0.001
# Under a declared tolerance the micrometre gives way to a tenth of it, the share of a tolerance a gauge may take.
TOLERANCE_SHARE = 0.1
COARSE, FINE = 2, 4  # elements across the thinnest side
ANALYSIS_COMMANDS = (
    "mesh.block", "model.set.create", "model.material.create", "model.section.create",
    "model.boundary_condition.create", "model.load.create", "model.step.create",
    "solve.static", "solve.frequency", "solve.probe",
)


class FieldCraftError(Exception):
    """FieldCraft refused, failed or could not be trusted; no result is recorded."""


class TimedOut(FieldCraftError):
    """FieldCraft did not answer within the timeout, and was stopped."""


class Worker:
    """One `fieldcraft-cli mcp` session confined to `work`, with no network and a timeout per call."""

    def __init__(self, binary: Path, work: Path, *, sha256: str = FIELDCRAFT_SHA256,
                 timeout_s: float = DEFAULT_TIMEOUT_S):
        binary = binary.resolve(strict=True)
        if not binary.is_file() or file_digest(binary) != sha256:
            raise FieldCraftError(f"use the official Linux x86_64 FieldCraft {FIELDCRAFT_VERSION} fieldcraft-cli")
        work = work.resolve(strict=True)
        if not work.is_dir():
            raise FieldCraftError("the work folder must be a directory")
        self.engine = {"name": "FieldCraft", "version": FIELDCRAFT_VERSION, "sha256": sha256}
        self.timeout_s = timeout_s
        self._next_id = 0
        self._lines: queue.Queue = queue.Queue()
        self._stderr_lock = threading.Lock()
        self._stderr_buf = bytearray()
        self._process = subprocess.Popen(
            [str(binary), "mcp", "--automation-read-root", str(work), "--automation-write-root", str(work)],
            cwd=work, env={"HOME": str(work), "XDG_CONFIG_HOME": str(work / "config"),
                           "XDG_DATA_HOME": str(work / "data"), "PATH": os.defpath},
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self._stdout_thread = threading.Thread(target=self._read, daemon=True)
        self._stderr_thread = threading.Thread(target=self._read_stderr, daemon=True)
        self._stdout_thread.start()
        self._stderr_thread.start()
        try:
            self._request("initialize", {"protocolVersion": PROTOCOL_VERSION, "capabilities": {},
                                         "clientInfo": {"name": "lightspeed-harness", "version": "0"}})
            self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        except BaseException:
            self.close()
            raise

    def __enter__(self) -> "Worker":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()

    def close(self) -> None:
        if self._process.poll() is None:
            self._process.kill()
        self._process.wait()
        for pipe in (self._process.stdin, self._process.stdout, self._process.stderr):
            if pipe:
                try:
                    pipe.close()
                except OSError:
                    pass
        for thread in (self._stdout_thread, self._stderr_thread):
            if thread.is_alive():
                thread.join(timeout=1.0)

    def _read(self) -> None:
        stdout = self._process.stdout
        if stdout is None:
            return
        while True:
            try:
                line = stdout.readline(MAX_REPLY_BYTES + 1)
            except ValueError:
                line = b""
            self._lines.put(line)
            if not line:
                return

    def _read_stderr(self) -> None:
        stderr = self._process.stderr
        if stderr is None:
            return
        while True:
            try:
                chunk = stderr.read(4096)
            except ValueError:
                return
            if not chunk:
                return
            with self._stderr_lock:
                self._stderr_buf.extend(chunk)
                if len(self._stderr_buf) > MAX_STDERR_BYTES:
                    del self._stderr_buf[:-MAX_STDERR_BYTES]

    def _stderr_snippet(self) -> str:
        with self._stderr_lock:
            text = bytes(self._stderr_buf).decode("utf-8", "replace").strip()
        return text[-500:] if text else ""

    def _send(self, message: dict) -> None:
        stdin = self._process.stdin
        try:
            if stdin is None:
                raise BrokenPipeError
            stdin.write(json.dumps(message).encode() + b"\n")
            stdin.flush()
        except (BrokenPipeError, OSError) as error:
            detail = self._stderr_snippet()
            suffix = f": {detail}" if detail else ""
            raise FieldCraftError(f"FieldCraft stopped{suffix}") from error

    def _request(self, method: str, params: dict) -> dict:
        self._next_id += 1
        ident = self._next_id
        self._send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        deadline = time.monotonic() + self.timeout_s
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                self.close()
                raise TimedOut(f"FieldCraft did not answer {method} within {self.timeout_s:g} s")
            try:
                line = self._lines.get(timeout=remaining)
            except queue.Empty:
                self.close()
                raise TimedOut(f"FieldCraft did not answer {method} within {self.timeout_s:g} s") from None
            if not line or len(line) > MAX_REPLY_BYTES or not line.endswith(b"\n"):
                self.close()
                detail = self._stderr_snippet()
                suffix = f": {detail}" if detail else ""
                raise FieldCraftError(f"FieldCraft stopped or sent an oversized reply{suffix}")
            try:
                reply = json.loads(line)
            except ValueError as error:
                raise FieldCraftError("FieldCraft sent a reply that is not JSON") from error
            if not isinstance(reply, dict) or reply.get("id") != ident:
                continue
            if "error" in reply or not isinstance(reply.get("result"), dict):
                raise FieldCraftError(f"FieldCraft refused {method}: {reply.get('error')}")
            return reply["result"]

    def tool(self, name: str, arguments: dict):
        result = self._request("tools/call", {"name": name, "arguments": arguments})
        content = result.get("content")
        text = content[0].get("text") if isinstance(content, list) and content and isinstance(content[0], dict) else None
        if not isinstance(text, str):
            raise FieldCraftError(f"FieldCraft gave no text reply to {name}")
        if result.get("isError"):
            raise FieldCraftError(f"FieldCraft {name} failed: {text[:500]}")
        try:
            return json.loads(text)
        except ValueError:
            return text

    def commands(self) -> set[str]:
        listed = self.tool("list_commands", {})
        entries = listed.get("commands", listed) if isinstance(listed, dict) else listed
        if not isinstance(entries, list):
            raise FieldCraftError("FieldCraft did not list its commands")
        return {entry["id"] for entry in entries if isinstance(entry, dict) and isinstance(entry.get("id"), str)}

    def require(self, *commands: str) -> None:
        """Capability check: refuse before running anything the pinned release does not have."""
        missing = sorted(set(commands) - self.commands())
        if missing:
            raise FieldCraftError(f"FieldCraft {FIELDCRAFT_VERSION} lacks {', '.join(missing)}")

    def alive(self) -> bool:
        return self._process.poll() is None

    def execute(self, command: str, params: dict):
        try:
            return self.tool("execute", {"command": command, "params": params})
        except TimedOut:
            raise TimedOut(f"FieldCraft did not finish {command} within {self.timeout_s:g} s") from None


# Known-answer cases. Units: mm, N, MPa, tonne/mm³ (so frequencies come out in Hz).
@dataclass(frozen=True)
class Material:
    young_mpa: float = 69_000.0
    poisson: float = 0.33
    density: float = 2.7e-9

    @property
    def shear_mpa(self) -> float:
        return self.young_mpa / (2 * (1 + self.poisson))


@dataclass(frozen=True)
class Case:
    name: str
    quantity: str
    source: str
    reference: float
    tolerance: float
    script: Callable[[int], list[tuple[str, dict]]]
    read: Callable[[Any], float]


ALUMINIUM = Material()



ELEMENTS = ("hex20", "tet10")
# Block faces, numbered as mesh.block numbers them.
FACES = {"zmin": "1", "zmax": "2", "ymin": "3", "xmax": "4", "ymax": "5", "xmin": "6"}


def box(body: str, x: float, y: float, z: float, divisions: list[int], faces: dict,
        kind: str = "hex20") -> tuple[str, dict]:
    corners = [[0, 0, 0], [x, 0, 0], [x, y, 0], [0, y, 0], [0, 0, z], [x, 0, z], [x, y, z], [0, y, z]]
    return ("mesh.block", {"body": body, "kind": kind, "corners": corners, "divisions": divisions,
                           "faces": faces})


def model(body: str, material: Material) -> list[tuple[str, dict]]:
    return [
        ("model.set.create", {"name": "all", "geometry": [{"body": body}]}),
        ("model.material.create", {"name": "metal", "density": material.density, "elastic": {
            "type": "isotropic", "young": material.young_mpa, "poisson": material.poisson}}),
        ("model.section.create", {"name": "solid", "set": "all", "material": "metal", "kind": {"type": "solid"}}),
    ]


def face_set(name: str, body: str, face: str) -> tuple[str, dict]:
    return ("model.set.create", {"name": name, "geometry": [{"body": body, "face": face}]})


def static(constraints: list[str], loads: list[str], probe: dict) -> list[tuple[str, dict]]:
    return [("model.step.create", {"name": "Load", "procedure": {"type": "static"},
                                   "boundary_conditions": constraints, "loads": loads}),
            ("solve.static", {"step": "Load", "max_dofs": MAX_DOFS}),
            ("solve.probe", {"step": "Load", **probe})]


def cantilever(length: float, width: float, height: float, force: float, material: Material, kind: str,
               probe: dict) -> Callable[[int], list[tuple[str, dict]]]:
    def script(n: int):
        return [box("Beam", length, width, height, [10 * n, n, n], {"6": "root", "4": "tip"}, kind),
                *model("Beam", material), face_set("root", "Beam", "root"), face_set("tip", "Beam", "tip"),
                ("model.boundary_condition.create", {"name": "clamp", "type": "fixed", "target": {"set": "root"}}),
                ("model.load.create", {"name": "end", "type": "force", "target": {"set": "tip"},
                                       "vector": [0, 0, -force]}),
                *static(["clamp"], ["end"], probe)]
    return script


def cantilever_tip(length=100.0, width=10.0, height=10.0, force=10.0, material=ALUMINIUM, kind="hex20") -> Case:
    inertia = width * height**3 / 12
    area = width * height
    reference = -(force * length**3 / (3 * material.young_mpa * inertia)
                  + force * length / (5 / 6 * material.shear_mpa * area))
    return Case(f"cantilever_tip_deflection_{kind}", "tip deflection along z (mm)",
                "Timoshenko beam: PL³/3EI + PL/κGA, κ = 5/6", reference, 0.02,
                cantilever(length, width, height, force, material, kind, {"set": "tip"}),
                lambda probe: mean(probe, "displacement", 2))


def cantilever_stress(length=100.0, width=10.0, height=10.0, force=10.0, material=ALUMINIUM, kind="hex20") -> Case:
    reference = 6 * force * (length / 2) / (width * height**2)
    at = [[length / 2, width / 2, height]]
    return Case(f"cantilever_bending_stress_{kind}", "axial stress on the top face at mid-span (MPa)",
                "Beam bending: σ = Mc/I = 6M/bh², M = PL/2", reference, 0.02,
                cantilever(length, width, height, force, material, kind, {"at": at}),
                lambda probe: mean(probe, "stress", 0))


def bar_peak_stress(length=50.0, width=10.0, height=10.0, force=1000.0, material=ALUMINIUM, kind="hex20") -> Case:
    reference = force / (width * height)

    def script(n: int):
        faces = {"6": "x0", "3": "y0", "1": "z0", "4": "end"}
        return [box("Bar", length, width, height, [5 * n, n, n], faces, kind), *model("Bar", material),
                *(face_set(name, "Bar", name) for name in faces.values()),
                *(("model.boundary_condition.create", {"name": f"sym_{name}", "type": "symmetry",
                                                       "target": {"set": name}, "plane": name[0]})
                  for name in ("x0", "y0", "z0")),
                ("model.load.create", {"name": "pull", "type": "force", "target": {"set": "end"},
                                       "vector": [force, 0, 0]}),
                *static(["sym_x0", "sym_y0", "sym_z0"], ["pull"], {"set": "all"})]

    return Case(f"bar_peak_von_mises_{kind}", "peak von Mises stress (MPa)", "Uniaxial tension: σ = F/A",
                reference, 0.02, script, peak_von_mises)


def wall_top(height=40.0, thickness=2.0, width=20.0, force=20.0, material=ALUMINIUM, kind="hex20") -> Case:
    rigidity = material.young_mpa * thickness**3 / (12 * (1 - material.poisson**2))
    reference = force * height**3 / (3 * rigidity * width)

    def script(n: int):
        return [box("Wall", thickness, width, height, [n, n, 10 * n],
                    {"1": "root", "2": "top", "3": "side_a", "5": "side_b"}, kind),
                *model("Wall", material), face_set("root", "Wall", "root"), face_set("top", "Wall", "top"),
                ("model.set.create", {"name": "sides", "geometry": [{"body": "Wall", "face": "side_a"},
                                                                   {"body": "Wall", "face": "side_b"}]}),
                ("model.boundary_condition.create", {"name": "clamp", "type": "fixed", "target": {"set": "root"}}),
                ("model.boundary_condition.create", {"name": "long_wall", "type": "symmetry",
                                                     "target": {"set": "sides"}, "plane": "y"}),
                ("model.load.create", {"name": "cut", "type": "force", "target": {"set": "top"},
                                       "vector": [force, 0, 0]}),
                *static(["clamp", "long_wall"], ["cut"], {"set": "top"})]

    return Case(f"wall_top_deflection_{kind}", "top deflection of a long thin wall along x (mm)",
                "Cylindrical bending of a plate strip: PL³/3Db, D = Et³/12(1−ν²)", reference, 0.02, script,
                lambda probe: mean(probe, "displacement", 0))


def clamped_floor(side=100.0, thickness=2.0, pressure=0.01, material=ALUMINIUM, kind="hex20") -> Case:
    """A square floor clamped on all four edges under uniform pressure, modelled as one quarter."""
    rigidity = material.young_mpa * thickness**3 / (12 * (1 - material.poisson**2))
    reference = -0.001265 * pressure * side**4 / rigidity
    half = side / 2

    def script(n: int):
        faces = {"6": "edge_x", "3": "edge_y", "4": "sym_x", "5": "sym_y", "2": "top"}
        return [box("Floor", half, half, thickness, [10 * n, 10 * n, n], faces, kind), *model("Floor", material),
                *(face_set(name, "Floor", name) for name in faces.values()),
                ("model.set.create", {"name": "edges", "geometry": [{"body": "Floor", "face": "edge_x"},
                                                                   {"body": "Floor", "face": "edge_y"}]}),
                ("model.boundary_condition.create", {"name": "clamp", "type": "fixed", "target": {"set": "edges"}}),
                ("model.boundary_condition.create", {"name": "mid_x", "type": "symmetry",
                                                     "target": {"set": "sym_x"}, "plane": "x"}),
                ("model.boundary_condition.create", {"name": "mid_y", "type": "symmetry",
                                                     "target": {"set": "sym_y"}, "plane": "y"}),
                ("model.load.create", {"name": "press", "type": "pressure", "set": "top", "magnitude": pressure}),
                *static(["clamp", "mid_x", "mid_y"], ["press"],
                        {"at": [[half, half, 0.0], [half, half, thickness]]})]

    return Case(f"clamped_floor_centre_deflection_{kind}", "centre deflection of a clamped square floor along z (mm)",
                "Clamped square plate under uniform pressure: w = 0.001265 qa⁴/D (Timoshenko, plates and shells)",
                reference, 0.02, script, lambda probe: mean(probe, "displacement", 2))


def cantilever_frequency(length=200.0, width=10.0, height=10.0, material=ALUMINIUM, kind="hex20") -> Case:
    inertia = width * height**3 / 12
    area = width * height
    reference = 1.875104**2 / (2 * math.pi * length**2) * math.sqrt(material.young_mpa * inertia / (material.density * area))

    def script(n: int):
        return [box("Beam", length, width, height, [20 * n, n, n], {"6": "root"}, kind),
                *model("Beam", material), face_set("root", "Beam", "root"),
                ("model.boundary_condition.create", {"name": "clamp", "type": "fixed", "target": {"set": "root"}}),
                ("model.step.create", {"name": "Modes", "procedure": {"type": "frequency", "modes": 1},
                                       "boundary_conditions": ["clamp"]}),
                ("solve.frequency", {"step": "Modes", "max_dofs": MAX_DOFS})]

    return Case(f"cantilever_first_frequency_{kind}", "first natural frequency (Hz)",
                "Euler–Bernoulli cantilever: f₁ = (1.8751²/2πL²)√(EI/ρA)", reference, 0.02, script,
                first_frequency)


def number(value) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise FieldCraftError("FieldCraft returned a non-numeric result")
    return float(value)


def mean(probe, field: str, axis: int) -> float:
    """The signed mean of one component over the probed nodes, so a result of the wrong sign fails."""
    nodes = probe.get("nodes") if isinstance(probe, dict) else None
    if not isinstance(nodes, list) or not nodes:
        raise FieldCraftError("FieldCraft returned no probed nodes")
    values = []
    for node in nodes:
        vector = node.get(field) if isinstance(node, dict) else None
        if not isinstance(vector, list) or len(vector) <= axis:
            raise FieldCraftError(f"FieldCraft returned no {field} at a probed node")
        values.append(number(vector[axis]))
    return sum(values) / len(values)


def peak(reply, key: str) -> float:
    found = reply.get(key) if isinstance(reply, dict) else None
    if not isinstance(found, dict):
        raise FieldCraftError(f"FieldCraft returned no {key}")
    return number(found.get("value"))


def peak_von_mises(probe) -> float:
    return peak(probe, "max_von_mises")


def frequencies(result) -> list[float]:
    modes = result.get("frequencies", result.get("modes")) if isinstance(result, dict) else None
    if not isinstance(modes, list) or not modes:
        raise FieldCraftError("FieldCraft returned no frequencies")
    return [number(mode.get("frequency", mode.get("hz")) if isinstance(mode, dict) else mode) for mode in modes]


def first_frequency(result) -> float:
    return frequencies(result)[0]


def relative_change(coarse: float, fine: float) -> float | None:
    return abs(fine - coarse) / abs(fine) if fine else None


def run_script(binary: Path, script: list[tuple[str, dict]], *, sha256: str, timeout_s: float,
               scratch: str | None = None) -> dict[str, Any]:
    """Runs a command script in a fresh confined session; returns each command's reply by command id."""
    with tempfile.TemporaryDirectory(prefix=".lsh-fea-", dir=scratch) as directory, \
            Worker(binary, Path(directory), sha256=sha256, timeout_s=timeout_s) as worker:
        worker.require(*{command for command, _ in script})
        return {command: worker.execute(command, params) for command, params in script}


def run_case(binary: Path, case: Case, refinement: int, *, sha256: str = FIELDCRAFT_SHA256,
             timeout_s: float = DEFAULT_TIMEOUT_S, scratch: str | None = None) -> float:
    script = case.script(refinement)
    replies = run_script(binary, script, sha256=sha256, timeout_s=timeout_s, scratch=scratch)
    return case.read(replies[script[-1][0]])


def check(binary: Path, case: Case, *, sha256: str = FIELDCRAFT_SHA256, timeout_s: float = DEFAULT_TIMEOUT_S,
          scratch: str | None = None) -> dict:
    """Solve at two mesh densities. Pass only if the result converged and matches the closed form."""
    coarse = run_case(binary, case, COARSE, sha256=sha256, timeout_s=timeout_s, scratch=scratch)
    fine = run_case(binary, case, FINE, sha256=sha256, timeout_s=timeout_s, scratch=scratch)
    if not (math.isfinite(coarse) and math.isfinite(fine)):
        raise FieldCraftError(f"{case.name}: FieldCraft returned a non-finite {case.quantity}")
    change = relative_change(coarse, fine)
    error = abs(fine - case.reference) / abs(case.reference)
    return {"case": case.name, "quantity": case.quantity, "source": case.source,
            "reference": case.reference, "coarse": coarse, "fine": fine,
            "mesh_change": change, "max_mesh_change": MAX_CONVERGENCE_CHANGE,
            "relative_error": error, "tolerance": case.tolerance,
            "passed": change is not None and change <= MAX_CONVERGENCE_CHANGE and error <= case.tolerance}


ORACLE = (cantilever_tip, cantilever_stress, bar_peak_stress, wall_top, clamped_floor, cantilever_frequency)


def oracle(binary: Path, *, sha256: str = FIELDCRAFT_SHA256, timeout_s: float = DEFAULT_TIMEOUT_S,
           scratch: str | None = None) -> dict:
    results = [check(binary, make(kind=kind), sha256=sha256, timeout_s=timeout_s, scratch=scratch)
               for kind in ELEMENTS for make in ORACLE]
    return {"evidence": "simulated", "engine": engine(sha256), "cases": results,
            "passed": all(result["passed"] for result in results)}


def engine(sha256: str) -> dict:
    return {"name": "FieldCraft", "version": FIELDCRAFT_VERSION, "sha256": sha256}


# Simulated R&D trials on a declared block: a wall, floor or fixture member as a box.
SPEC_KEYS = {"revision", "feature", "size_mm", "element", "divisions", "material", "supports", "loads", "modes"}
MAX_SPEC_BYTES = 64 * 1024
MAX_SIZE_MM = 5000.0
MAX_DIVISIONS = 64
MAX_MODES = 10


def _finite(what: str, value, *, positive: bool = False) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise FieldCraftError(f"{what} must be a finite number")
    if positive and value <= 0:
        raise FieldCraftError(f"{what} must be above zero")
    return float(value)


def _text(what: str, value) -> str:
    if not isinstance(value, str) or not value.strip() or len(value) > 200:
        raise FieldCraftError(f"{what} must be text of 1 to 200 characters")
    return value


@dataclass(frozen=True)
class BlockSpec:
    """What a simulated trial declares. Nothing has a default: FieldCraft gets no guessed input."""

    revision: str
    feature: str
    size_mm: tuple[float, float, float]
    element: str
    divisions: tuple[int, int, int]
    material: Material
    supports: tuple[tuple[str, str], ...]
    loads: tuple[tuple[str, tuple[float, float, float]], ...]
    modes: int

    @classmethod
    def parse(cls, raw: Any) -> "BlockSpec":
        if not isinstance(raw, dict) or set(raw) != SPEC_KEYS:
            raise FieldCraftError(f"a FEA specification holds exactly {', '.join(sorted(SPEC_KEYS))}")
        size = raw["size_mm"]
        if not isinstance(size, list) or len(size) != 3:
            raise FieldCraftError("size_mm is [x, y, z]")
        size_mm = tuple(_finite("size_mm", value, positive=True) for value in size)
        if max(size_mm) > MAX_SIZE_MM:
            raise FieldCraftError(f"size_mm is at most {MAX_SIZE_MM:g} mm along each axis")
        if raw["element"] not in ELEMENTS:
            raise FieldCraftError(f"element is one of {', '.join(ELEMENTS)}")
        divisions = raw["divisions"]
        if (not isinstance(divisions, list) or len(divisions) != 3
                or not all(isinstance(n, int) and not isinstance(n, bool) and 1 <= n <= MAX_DIVISIONS
                           for n in divisions)):
            raise FieldCraftError(f"divisions is three whole numbers from 1 to {MAX_DIVISIONS}")
        material = raw["material"]
        if not isinstance(material, dict) or set(material) != {"young_mpa", "poisson", "density_t_per_mm3"}:
            raise FieldCraftError("material holds young_mpa, poisson and density_t_per_mm3")
        poisson = _finite("poisson", material["poisson"])
        if not 0 <= poisson < 0.5:
            raise FieldCraftError("poisson is from 0 up to, not including, 0.5")
        supports = raw["supports"]
        if not isinstance(supports, list) or not supports:
            raise FieldCraftError("supports lists at least one {face, type}")
        parsed_supports = []
        for support in supports:
            if (not isinstance(support, dict) or set(support) != {"face", "type"}
                    or not isinstance(support["face"], str) or support["face"] not in FACES or support["type"] not in ("fixed", "symmetry")):
                raise FieldCraftError(f"a support is {{face, type}}: face one of {', '.join(FACES)}, "
                                      "type fixed or symmetry")
            parsed_supports.append((support["face"], support["type"]))
        loads = raw["loads"]
        if not isinstance(loads, list) or not loads:
            raise FieldCraftError("loads lists at least one {face, force_n}")
        parsed_loads = []
        for load in loads:
            if (not isinstance(load, dict) or set(load) != {"face", "force_n"}
                    or not isinstance(load["face"], str) or load["face"] not in FACES
                    or not isinstance(load["force_n"], list) or len(load["force_n"]) != 3):
                raise FieldCraftError(f"a load is {{face, force_n: [x, y, z]}}, face one of {', '.join(FACES)}")
            force = tuple(_finite("force_n", value) for value in load["force_n"])
            if math.hypot(*force) == 0:
                raise FieldCraftError("each load must have a non-zero force_n")
            parsed_loads.append((load["face"], force))
        faces = [face for face, _ in parsed_supports] + [face for face, _ in parsed_loads]
        if len(set(faces)) != len(faces):
            raise FieldCraftError("each face takes at most one support or load")
        modes = raw["modes"]
        if isinstance(modes, bool) or not isinstance(modes, int) or not 0 <= modes <= MAX_MODES:
            raise FieldCraftError(f"modes is a whole number from 0 to {MAX_MODES}")
        spec = cls(_text("revision", raw["revision"]), _text("feature", raw["feature"]), size_mm,
                   raw["element"], tuple(divisions),
                   Material(_finite("young_mpa", material["young_mpa"], positive=True), poisson,
                            _finite("density_t_per_mm3", material["density_t_per_mm3"], positive=True)),
                   tuple(parsed_supports), tuple(parsed_loads), modes)
        return spec

    def total_force(self) -> tuple[float, float, float]:
        return tuple(sum(force[axis] for _, force in self.loads) for axis in range(3))

    def script(self, refinement: int) -> list[tuple[str, dict]]:
        faces = {FACES[face]: face for face, _ in (*self.supports, *self.loads)}
        divisions = [n * refinement for n in self.divisions]
        script = [box("Part", *self.size_mm, divisions, faces, self.element), *model("Part", self.material),
                  *(face_set(face, "Part", face) for face in faces.values())]
        for face, kind in self.supports:
            params = {"name": f"support_{face}", "type": kind, "target": {"set": face}}
            if kind == "symmetry":
                params["plane"] = face[0]
            script.append(("model.boundary_condition.create", params))
        for face, force in self.loads:
            script.append(("model.load.create", {"name": f"load_{face}", "type": "force",
                                                 "target": {"set": face}, "vector": list(force)}))
        constraints = [f"support_{face}" for face, _ in self.supports]
        script += [("model.step.create", {"name": "Load", "procedure": {"type": "static"},
                                          "boundary_conditions": constraints,
                                          "loads": [f"load_{face}" for face, _ in self.loads]}),
                   ("solve.static", {"step": "Load", "max_dofs": MAX_DOFS})]
        script += [("solve.probe", {"step": "Load", "set": face}) for face, _ in self.loads]
        if self.modes:
            script += [("model.step.create", {"name": "Modes", "procedure": {"type": "frequency", "modes": self.modes},
                                              "boundary_conditions": constraints}),
                       ("solve.frequency", {"step": "Modes", "max_dofs": MAX_DOFS})]
        return script


def solve_block(binary: Path, spec: BlockSpec, refinement: int, *, sha256: str, timeout_s: float,
                scratch: str | None = None) -> dict:
    """One mesh density: the script, FieldCraft's solve replies and the numbers read from them."""
    script = spec.script(refinement)
    with tempfile.TemporaryDirectory(prefix=".lsh-fea-", dir=scratch) as directory, \
            Worker(binary, Path(directory), sha256=sha256, timeout_s=timeout_s) as worker:
        worker.require(*{command for command, _ in script})
        replies = [worker.execute(command, params) for command, params in script]
    by_command: dict[str, list] = {}
    for (command, _), reply in zip(script, replies):
        by_command.setdefault(command, []).append(reply)
    total = spec.total_force()
    length = math.hypot(*total)
    if length > 0:
        along = [component / length for component in total]
        deflections = [sum(mean(probe, "displacement", axis) * along[axis] for axis in range(3))
                       for probe in by_command["solve.probe"]]
    else:
        # Balanced opposing loads (for example symmetric clamping): project each face's mean
        # displacement along its own applied force direction.
        deflections = []
        for (_, force), probe in zip(spec.loads, by_command["solve.probe"]):
            flen = math.hypot(*force)
            along = [component / flen for component in force]
            deflections.append(sum(mean(probe, "displacement", axis) * along[axis] for axis in range(3)))
    solved = by_command["solve.static"][0]
    results = {"deflection_mm": sum(deflections) / len(deflections),
               "max_displacement_mm": peak(solved, "max_displacement"),
               "peak_von_mises_mpa": peak(solved, "max_von_mises")}
    if spec.modes:
        results["first_frequency_hz"] = first_frequency(by_command["solve.frequency"][0])
    return {"refinement": refinement, "script": [{"command": c, "params": p} for c, p in script],
            "static": solved, "frequency": by_command.get("solve.frequency", [None])[0], "results": results}


def simulate(binary: Path, spec: BlockSpec, *, sha256: str = FIELDCRAFT_SHA256,
             timeout_s: float = DEFAULT_TIMEOUT_S, scratch: str | None = None) -> dict:
    """Solves the declared block at its divisions and at twice them; reports the fine mesh.

    Deflection and frequency must change by at most 1% between the two meshes. Peak stress
    is reported with its change but not held to it: at a fixed edge it grows with refinement.
    """
    coarse = solve_block(binary, spec, 1, sha256=sha256, timeout_s=timeout_s, scratch=scratch)
    fine = solve_block(binary, spec, 2, sha256=sha256, timeout_s=timeout_s, scratch=scratch)
    changes = {name: relative_change(coarse["results"][name], value) for name, value in fine["results"].items()}
    held = ["deflection_mm"] + (["first_frequency_hz"] if spec.modes else [])
    unconverged = [name for name in held if changes[name] is None or changes[name] > MAX_CONVERGENCE_CHANGE]
    measurements = dict(fine["results"])
    measurements["mesh_change_percent"] = 100 * max((changes[name] or 0.0) for name in held)
    failed = None
    if unconverged:
        failed = (f"mesh did not converge: {', '.join(unconverged)} changed by more than "
                  f"{100 * MAX_CONVERGENCE_CHANGE:g}% between 1x and 2x divisions")
    return {"evidence": "simulated", "engine": engine(sha256), "spec": spec_json(spec),
            "meshes": [coarse, fine], "mesh_change": changes, "max_mesh_change": MAX_CONVERGENCE_CHANGE,
            "measurements": measurements, "failed": failed}


# Reported for reference only: peak stress at a fixed edge grows as the mesh is refined.
UNCONVERGED = {"peak_von_mises_mpa"}


def produced(spec: BlockSpec) -> set[str]:
    """The measurements a simulated trial of `spec` reports."""
    names = {"deflection_mm", "max_displacement_mm", "peak_von_mises_mpa", "mesh_change_percent"}
    return names | ({"first_frequency_hz"} if spec.modes else set())


def spec_json(spec: BlockSpec) -> dict:
    return {"revision": spec.revision, "feature": spec.feature, "size_mm": list(spec.size_mm),
            "element": spec.element, "divisions": list(spec.divisions),
            "material": {"young_mpa": spec.material.young_mpa, "poisson": spec.material.poisson,
                         "density_t_per_mm3": spec.material.density},
            "supports": [{"face": f, "type": t} for f, t in spec.supports],
            "loads": [{"face": f, "force_n": list(v)} for f, v in spec.loads], "modes": spec.modes}


def physics(spec: BlockSpec) -> dict:
    """What decides a block's answer. The mesh, the names and the number of modes do not: solved on another
    converged mesh, the same block gives the same result."""
    held = spec_json(spec)
    return {"size_mm": held["size_mm"], "material": held["material"],
            "supports": sorted(held["supports"], key=lambda support: support["face"]),
            "loads": sorted(held["loads"], key=lambda load: load["face"])}


def _force_n(spec: BlockSpec) -> float:
    if len(spec.loads) != 1:
        raise FieldCraftError("force_n is the size of a block's one force, and this block has several loads")
    return math.hypot(*spec.loads[0][1])


# The arm parameters a block can be checked against, by name.
ARM_FIELDS: dict[str, Callable[[BlockSpec], float | str]] = {
    "thickness": lambda spec: min(spec.size_mm), "thickness_mm": lambda spec: min(spec.size_mm),
    "size_x_mm": lambda spec: spec.size_mm[0], "size_y_mm": lambda spec: spec.size_mm[1],
    "size_z_mm": lambda spec: spec.size_mm[2], "force_n": _force_n,
    "young_mpa": lambda spec: spec.material.young_mpa, "poisson": lambda spec: spec.material.poisson,
    "density_t_per_mm3": lambda spec: spec.material.density,
    "revision": lambda spec: spec.revision, "part_revision": lambda spec: spec.revision,
    "feature": lambda spec: spec.feature,
}


def varied(arms: Mapping[str, Mapping[str, str]]) -> set[str]:
    """The parameters that differ between the arms, or that some arm leaves out."""
    names = {name for parameters in arms.values() for name in parameters}
    return {name for name in names if len({parameters.get(name) for parameters in arms.values()}) > 1}


def check_arm(spec: BlockSpec, arm: str, arms: Mapping[str, Mapping[str, str]]) -> None:
    """Refuses a block that is not the one the arm names."""
    unseen = sorted(varied(arms) - set(ARM_FIELDS))
    if unseen:
        raise RunnerError(f"the arms differ in {', '.join(unseen)}, which a block cannot show, so a solve would not be "
                          f"a result of arm {arm}. A block shows {', '.join(sorted(ARM_FIELDS))}; nothing was recorded")
    for name, stated in arms[arm].items():
        if name not in ARM_FIELDS:
            continue
        has = ARM_FIELDS[name](spec)
        try:
            same = has == stated if isinstance(has, str) else math.isclose(float(stated), has, rel_tol=1e-9)
        except ValueError:
            raise RunnerError(f"arm {arm} gives {name} as {stated!r}, which is not a plain number to check the block "
                              "against; nothing was recorded") from None
        if not same:
            shown = has if isinstance(has, str) else f"{has:g}"
            raise RunnerError(f"arm {arm} has {name} {stated}, but the block has {shown}; nothing was recorded")


def case_of(block: Mapping[str, Any], names: set[str]) -> dict:
    """The block apart from what the arms vary: the case both arms must be solved for to be compared."""
    size, loads = list(block["size_mm"]), block["loads"]
    axes = {"size_x_mm": 0, "size_y_mm": 1, "size_z_mm": 2}
    dropped = {axes[name] for name in names if name in axes}
    if names & {"thickness", "thickness_mm"}:
        dropped.add(size.index(min(size)))
    if "force_n" in names:
        loads = [{**load, "force_n": [round(c / math.hypot(*load["force_n"]), 9) for c in load["force_n"]]}
                 for load in loads]
    return {"size_mm": [None if axis in dropped else value for axis, value in enumerate(size)], "loads": loads,
            "supports": block["supports"],
            "material": {name: value for name, value in block["material"].items() if name not in names}}


def solved_blocks(hub: Hub, trials: Sequence[Mapping[str, Any]]) -> dict[str, list[tuple[int, dict]]]:
    """The blocks earlier completed trials of this worker solved, by arm, read from their stored evidence."""
    blocks: dict[str, list[tuple[int, dict]]] = {}
    for trial in trials:
        if trial["outcome"]["status"] != "completed":
            continue
        for digest in trial["evidence"]:
            try:
                report = json.loads(hub.artifact(digest))
                blocks.setdefault(trial["arm"], []).append((trial["n"], physics(BlockSpec.parse(report["spec"]))))
            except (ValueError, KeyError, TypeError, FieldCraftError):
                continue  # Another kind of evidence.
    return blocks


def check_case(spec: BlockSpec, arm: str, arms: Mapping[str, Mapping[str, str]],
               blocks: Mapping[str, list[tuple[int, dict]]]) -> None:
    """Refuses a block already solved on the arm, and one that is not the case the other arms wait for."""
    block, names = physics(spec), varied(arms)
    for number, earlier in blocks.get(arm, []):
        if earlier == block:
            raise RunnerError(f"trial {number} on arm {arm} already solved this block. FieldCraft gives one block one "
                              "answer, so solving it again is one result, not another trial. Solve another case, such "
                              "as another force or height, on every arm; nothing was recorded")
    case = case_of(block, names)
    own = [case_of(earlier, names) for _, earlier in blocks.get(arm, [])]
    for other in sorted(set(blocks) - {arm}):
        cases = [(number, case_of(earlier, names)) for number, earlier in blocks[other]]
        if any(held == case for _, held in cases):
            continue
        waiting = next(((number, held) for number, held in cases if held not in own), None)
        if waiting is not None:
            number, held = waiting
            differs = ", ".join(name for name in case if case[name] != held[name])
            raise RunnerError(f"trial {number} on arm {other} was solved for another case than this block: they differ "
                              f"in {differs}, which the arms do not name. Arms are compared on the same cases, so "
                              f"solve that one on arm {arm} first; nothing was recorded")


def record_simulation(hub: Hub, binary: Path, experiment: str, arm: str, spec: BlockSpec, *,
                      sha256: str = FIELDCRAFT_SHA256, timeout_s: float = DEFAULT_TIMEOUT_S,
                      known_answers: Callable[[], dict] | None = None) -> dict:
    """Runs the known-answer checks, simulates the block and records one simulated trial on `arm`.

    The block must be the one the arm names, one not yet solved on it, and the same case (loads, supports, material
    and every size the arms do not vary) as the other arms are solved for.
    Only the measurements the experiment declares are recorded; the evidence file keeps them all.
    """
    found = hub.experiment(experiment)
    if found is None:
        raise RunnerError(f"experiment {experiment} is not open")
    runner = ExperimentRunner(hub, experiment, found["spec"])
    progress = runner.progress()
    if arm not in progress:
        raise RunnerError(f"experiment {experiment} has no arm {arm}")
    if found.get("conclusion") is not None:
        raise RunnerError(f"experiment {experiment} is concluded; nothing was recorded")
    criterion = found["spec"]["criterion"]
    required = {criterion["primary"], *(limit["metric"] for limit in criterion.get("limits", ()))}
    unconverged = sorted(required & UNCONVERGED)
    if unconverged:
        raise RunnerError(f"{', '.join(unconverged)} is not mesh-converged, so experiment {experiment} cannot use "
                          "it as its primary metric or a limit; nothing was recorded")
    missing = sorted(required - produced(spec))
    if missing:
        raise RunnerError(f"a FieldCraft trial does not report {', '.join(missing)}, which experiment "
                          f"{experiment} requires; nothing was recorded")
    check_arm(spec, arm, found["spec"]["arms"])
    check_case(spec, arm, found["spec"]["arms"], solved_blocks(hub, found["trials"]))
    scratch = hub.scratch()
    checked = (known_answers or (lambda: oracle(binary, sha256=sha256, timeout_s=timeout_s, scratch=scratch)))()
    if not checked["passed"]:
        failing = [case["case"] for case in checked["cases"] if not case["passed"]]
        raise FieldCraftError(f"the known-answer checks failed ({', '.join(failing)}); nothing was recorded")
    report = simulate(binary, spec, sha256=sha256, timeout_s=timeout_s, scratch=scratch)
    report["known_answers"] = checked
    declared = found["spec"]["metrics"]
    measurements = {name: value for name, value in report["measurements"].items() if name in declared}
    with tempfile.TemporaryDirectory(prefix="lsh-fea-evidence-", dir=scratch) as folder:
        path = Path(folder) / "fieldcraft-trial.json"
        path.write_text(json.dumps(report, indent=2, allow_nan=False), encoding="utf-8")
        result = runner.record(arm, TrialOutput(
            truth="simulated", measurements=measurements, evidence=[Evidence(path, "application/json")],
            failed=report["failed"],
            note=f"FieldCraft {FIELDCRAFT_VERSION} {spec.element}, {spec.feature} at {spec.revision}",
        ), attempt=progress[arm].attempts + 1)
    return {"status": "recorded", "experiment": experiment, "arm": arm, "attempt": progress[arm].attempts + 1,
            "measurements": measurements, "failed": report["failed"], "artifacts": list(result.artifacts),
            "evidence": "simulated"}


def record_structure(hub: Hub, binary: Path, product_revision: str, spec: BlockSpec, *,
                     sha256: str = FIELDCRAFT_SHA256, timeout_s: float = DEFAULT_TIMEOUT_S,
                     known_answers: Callable[[], dict] | None = None) -> dict:
    """Runs the known-answer checks, simulates the block and has the hub read the report.

    `spec.revision` names the part revision, which must be an item of `product_revision`.
    The hub decides from the stored report; an unconverged mesh is recorded and decides nothing.
    """
    scratch = hub.scratch()
    checked = (known_answers or (lambda: oracle(binary, sha256=sha256, timeout_s=timeout_s, scratch=scratch)))()
    if checked.get("passed") is not True:
        failing = [case["case"] for case in checked.get("cases", ()) if not case.get("passed")]
        raise FieldCraftError(f"the known-answer checks failed ({', '.join(failing)}); nothing was recorded")
    report = simulate(binary, spec, sha256=sha256, timeout_s=timeout_s, scratch=scratch)
    report["known_answers"] = checked
    with tempfile.TemporaryDirectory(prefix="lsh-fea-structure-", dir=scratch) as folder:
        path = Path(folder) / "fieldcraft-structure.json"
        path.write_text(json.dumps(report, indent=2, allow_nan=False), encoding="utf-8")
        stored = hub.add_artifact(path, "application/json").require()
    [digest] = stored.artifacts
    recorded = hub.record_structural(product_revision, digest).require()
    return {"status": "recorded", "product_revision": product_revision, "part_revision": spec.revision,
            "feature": spec.feature, "report": digest, "converged": recorded.metadata.get("converged"),
            "measurements": report["measurements"], "failed": report["failed"], "evidence": "simulated"}


# Advisory DFM: the whole uploaded part under the cut, at each thin section the STEP reader found.
# tet10 edges across each section, coarse then fine; a part too big for the solver steps down.
DFM_CELLS = (12, 9, 6, 4, 3, 2)
COARSE_CELLS = 6
CONTACT_MM = 6.0
MAX_SECTIONS = 8
MAX_REPORT_BYTES = 4 * 1024 * 1024
DFM_COMMANDS = ("geometry.open", "geometry.bodies", "geometry.centre", "geometry.datum", "geometry.face.split", "mesh.size.set", "mesh.tet.generate", "model.set.create",
                "model.material.create", "model.section.create", "model.boundary_condition.create",
                "model.load.create", "model.step.create", "solve.static", "solve.probe")
DFM_ASSUMPTIONS = (
    "simulated, not measured: advisory until checked against measured X1 cuts; it never blocks a program",
    "the part is held rigidly on its lowest flat faces in the file's Z, as a vise or fixture plate would",
    "the tool's peak force acts on a square patch of the face it cuts, at the section's free edge (its middle "
    "when every edge is held), one section at a time; the patch's mean movement is reported",
    "linear elastic and small deflection; clamping force, contact and heat are not modelled",
)
NOT_CHECKED = (
    "drafted, inclined and cylindrical walls",
    "anything else the STEP reader does not report as a thin section",
)


def material_from(raw: Any) -> Material:
    if not isinstance(raw, dict) or set(raw) != {"young_mpa", "poisson", "density_t_per_mm3"}:
        raise FieldCraftError("material holds young_mpa, poisson and density_t_per_mm3")
    poisson = _finite("poisson", raw["poisson"])
    if not 0 <= poisson < 0.5:
        raise FieldCraftError("poisson is from 0 up to, not including, 0.5")
    return Material(young_mpa=_finite("young_mpa", raw["young_mpa"], positive=True), poisson=poisson,
                    density=_finite("density_t_per_mm3", raw["density_t_per_mm3"], positive=True))


def thin_sections(report: Any) -> list[dict]:
    """The STEP reader's thin sections, thinnest first, from an inspect_geometry result or its stored report."""
    if isinstance(report, dict):
        report = report.get("metadata") or report.get("primary") or report
    sections = report.get("thin_sections") if isinstance(report, dict) else None
    if not isinstance(sections, list):
        raise FieldCraftError("the geometry report has no thin_sections list")
    parsed = []
    for section in sections:
        if not isinstance(section, dict):
            raise FieldCraftError("a thin section is an object")
        centre, normal = section.get("centre_mm"), section.get("normal")
        if not (isinstance(centre, list) and len(centre) == 3 and isinstance(normal, list) and len(normal) == 3):
            raise FieldCraftError("a thin section has a centre_mm and a normal, each [x, y, z]")
        norm_vec = [_finite("normal", c) for c in normal]
        if math.hypot(*norm_vec) == 0.0:
            raise FieldCraftError("a thin section normal must be non-zero")
        parsed.append({"id": _text("section id", section.get("id")), "kind": _text("section kind", section.get("kind")),
                       "thickness_mm": _finite("thickness_mm", section.get("thickness_mm"), positive=True),
                       "centre_mm": [_finite("centre_mm", c) for c in centre],
                       "normal": norm_vec, **extent(section)})
    return sorted(parsed, key=lambda section: (section["thickness_mm"], section["id"]))


def extent(section: dict) -> dict:
    """The section's spans, their directions and held edges, when the report has them (older reports do not)."""
    span, directions, attached = section.get("span_mm"), section.get("span_directions"), section.get("attached")
    try:
        span = [_finite("span_mm", c, positive=True) for c in span]
        directions = [[_finite("span_directions", c) for c in d] for d in directions]
        attached = [[bool(e) for e in a] for a in attached]
    except (FieldCraftError, TypeError):
        return {}
    if not (len(span) == len(directions) == len(attached) == 2 and all(len(d) == 3 for d in directions)
            and all(len(a) == 2 for a in attached) and all(abs(math.hypot(*d) - 1) < 1e-6 for d in directions)):
        return {}
    middle = section.get("middle_mm", section.get("centre_mm"))
    try:
        middle = [_finite("middle_mm", c) for c in middle]
    except (FieldCraftError, TypeError):
        return {}
    if len(middle) != 3:
        return {}
    return {"span_mm": span, "span_directions": directions, "attached": attached, "middle_mm": middle}


def patch_planes(section: dict, contact_mm: float) -> list[tuple[list[float], list[float]]]:
    """Planes (point, normal toward the patch) that cut a contact_mm square out of the section's face.

    The patch sits at a free edge, preferring one whose opposite edge is held, mid-way along it; when
    every edge is held it sits in the middle, and when the report does not say there is none. A
    section narrower than the patch is cut at its own edges, so the force stays on the section
    even where its face carries on into the rest of the part.
    """
    if "span_mm" not in section:
        return []
    middle, planes = section.get("middle_mm", section["centre_mm"]), []
    free = [(i, end) for i in range(2) for end in range(2) if not section["attached"][i][end]]
    free.sort(key=lambda edge: (not section["attached"][edge[0]][1 - edge[1]], -section["span_mm"][edge[0]]))
    if free:
        i, end = free[0]
        sign = 1 if end else -1
        d = section["span_directions"][i]
        at = sign * (section["span_mm"][i] / 2 - min(contact_mm, section["span_mm"][i]))
        planes.append(([c + at * x for c, x in zip(middle, d)], [sign * x for x in d]))
        across = [1 - i]
    else:
        across = [0, 1]
    for j in across:
        d = section["span_directions"][j]
        half = min(contact_mm, section["span_mm"][j]) / 2
        for sign in (1, -1):
            planes.append(([c - sign * half * x for c, x in zip(middle, d)], [sign * x for x in d]))
    return planes


def plane(points: list[list[float]], tol: float) -> tuple[list[float], float] | None:
    """The unit normal (first non-zero component positive) and offset of the plane through `points`, if they share one."""
    origin = points[0]
    far = max(points, key=lambda p: math.dist(p, origin))
    best, normal = 0.0, None
    for point in points:
        a, b = [far[i] - origin[i] for i in range(3)], [point[i] - origin[i] for i in range(3)]
        cross = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
        if math.hypot(*cross) > best:
            best, normal = math.hypot(*cross), cross
    if normal is None or best <= tol * tol:
        return None
    normal = [c / best for c in normal]
    lead = next(c for c in normal if abs(c) > 1e-9)
    normal = [math.copysign(1.0, lead) * c + 0.0 for c in normal]
    offset = sum(n * o for n, o in zip(normal, origin))
    if any(abs(sum(n * c for n, c in zip(normal, p)) - offset) > tol for p in points):
        return None
    return normal, offset


def flat_faces(body: Any) -> tuple[list[dict], float]:
    """Faces whose corners lie in one plane, from FieldCraft's vertex names; and the body's size."""
    box = body.get("bbox") if isinstance(body, dict) else None
    if not (isinstance(box, list) and len(box) == 2 and all(isinstance(c, list) and len(c) == 3 for c in box)):
        raise FieldCraftError("FieldCraft returned a body without a bounding box")
    low_box, high_box = [[number(c) for c in corner] for corner in box]
    size = max(high - low for low, high in zip(low_box, high_box))
    corners: dict[str, list[list[float]]] = {}
    for vertex in body.get("vertices", []):
        name, point = vertex.get("name"), vertex.get("point")
        if not (isinstance(name, str) and isinstance(point, list) and len(point) == 3):
            raise FieldCraftError("FieldCraft returned a malformed vertex")
        for face in name.split("~")[0].split("|"):
            corners.setdefault(face, []).append([number(c) for c in point])
    faces = []
    for face, points in sorted(corners.items()):
        found = plane(points, 1e-6 * size) if len(points) >= 3 else None
        if found is not None:
            faces.append({"face": face, "normal": found[0], "offset": found[1],
                          "low": [min(p[a] for p in points) for a in range(3)],
                          "high": [max(p[a] for p in points) for a in range(3)]})
    return faces, size


def loaded_face(faces: list[dict], section: dict, size: float, sides: tuple[int, ...] = (1, -1)) -> tuple[dict, int] | None:
    """The flat face on either side of a section that covers its centre, and which side it is on.

    Of coplanar faces whose corners surround the centre, the smallest is taken: a face standing in another's
    cutout lies inside the other's box. A round face covers only its disc, not the corners of its box.
    """
    length = math.hypot(*section["normal"])
    normal = [c / length for c in section["normal"]]
    tol = 1e-6 * size
    for side in sides:
        point = [c + side * section["thickness_mm"] / 2 * n for c, n in zip(section["centre_mm"], normal)]
        covering = [face for face in faces
                    if abs(sum(a * b for a, b in zip(face["normal"], normal))) >= 1 - 1e-6
                    and abs(sum(n * c for n, c in zip(face["normal"], point)) - face["offset"]) <= tol
                    and all(face["low"][a] - tol <= point[a] <= face["high"][a] + tol for a in range(3))
                    and ("radius" not in face or math.dist(point, face["centre"]) <= face["radius"] + tol)]
        if covering:
            return min(covering, key=lambda face: sum(h - l for h, l in zip(face["high"], face["low"]))), side
    return None


def held_faces(faces: list[dict], base: float, size: float) -> list[str]:
    """The flat faces lying wholly at the part's lowest Z, where a vise or fixture plate holds it."""
    return [face["face"] for face in faces
            if abs(face["normal"][2]) >= 1 - 1e-6 and face["high"][2] - base <= 1e-6 * size]


def unplaced_faces(body: Any, faces: list[dict], centre: Any) -> dict[str, tuple[list[list[float]], list[float], list]]:
    """Faces with too few corners to place by them, such as a disc bounded by one circle: their corners, area
    centroid and rims. `centre(face)` is FieldCraft's `geometry.centre` reply; a hole's wall, whose centre is its
    axis rather than a point on it, is left out. A rim is an edge shared with such a wall: the wall's centre, the
    edge's length and the points on it, from which `round_faces` finds the circle the face is bounded by."""
    placed = {face["face"] for face in faces}
    corners: dict[str, list[list[float]]] = {}
    # Pre-index vertices by face and edges by adjacent face pair in O(V + E).
    vertex_points: list[list[float]] = []
    face_vertex_ids: dict[str, list[int]] = {}
    for vid, vertex in enumerate(body.get("vertices", [])):
        pt = [number(c) for c in vertex["point"]]
        vertex_points.append(pt)
        v_faces = vertex["name"].split("~")[0].split("|")
        seen_in_v: set[str] = set()
        for face in v_faces:
            corners.setdefault(face, []).append(pt)
            if face not in seen_in_v:
                seen_in_v.add(face)
                face_vertex_ids.setdefault(face, []).append(vid)
    face_vertex_sets: dict[str, set[int]] = {f: set(ids) for f, ids in face_vertex_ids.items()}
    # An edge's length is read only when it is used, as a rim of an unplaced
    # face, so a bad length on an unrelated edge does not stop the search.
    edges_by_face: dict[str, list[tuple[str, Any]]] = {}
    for edge in body.get("edges", []):
        pair = str(edge.get("name", "")).split("~")[0].split("|")
        if len(pair) != 2:
            continue
        a, b = pair
        edges_by_face.setdefault(a, []).append((b, edge))
        if a != b:
            edges_by_face.setdefault(b, []).append((a, edge))
    replies: dict[str, Any] = {}

    def centre_of(face: str) -> Any:
        if face not in replies:
            replies[face] = centre(face)
        return replies[face]

    unplaced = {}
    for face, points in sorted(corners.items()):
        if face in placed:
            continue
        reply = centre_of(face)
        if not (isinstance(reply, dict) and reply.get("from") == "centroid"):
            continue
        rims = []
        f_vids = face_vertex_ids.get(face, ())
        for wall, edge in edges_by_face.get(face, ()):
            axis = centre_of(wall)
            if isinstance(axis, dict) and axis.get("from") == "circle":
                wall_vset = face_vertex_sets.get(wall)
                if wall_vset:
                    on = [vertex_points[vid] for vid in f_vids if vid in wall_vset]
                else:
                    on = []
                rims.append(([number(c) for c in axis.get("point", [])], number(edge["length"]), on))
        unplaced[face] = (points, [number(c) for c in reply.get("point", [])], rims)
    return unplaced


def rim_circle(rims: list, normal: list[float], offset: float, size: float,
               corners: list[list[float]]) -> tuple[list[float], float] | None:
    """The circle a flat face is bounded by, as its centre in the face's plane and its radius. Each rim's points on
    the edge must be one radius from its wall's centre put on the plane; rims on one circle, such as the arcs of a
    rim split at a seam, are added up, and their lengths must make its circumference (FieldCraft measures them on
    the edges' polylines, so within 1%). The circle must hold every corner of the face, so a bore inside it is not
    taken for its boundary."""
    tol = 1e-6 * size
    circles: list[tuple[list[float], float, float]] = []
    for axis, length, on in rims:
        if len(axis) != 3 or not on or length <= 0:
            continue
        height = sum(n * c for n, c in zip(normal, axis)) - offset
        middle = [c - height * n for c, n in zip(axis, normal)]
        radius = math.dist(on[0], middle)
        if radius <= 0 or any(abs(math.dist(p, middle) - radius) > tol for p in on):
            continue
        for index, (other, other_radius, total) in enumerate(circles):
            if math.dist(other, middle) <= tol and abs(other_radius - radius) <= tol:
                circles[index] = (other, other_radius, total + length)
                break
        else:
            circles.append((middle, radius, length))
    found = None
    for middle, radius, total in circles:
        if abs(total - 2 * math.pi * radius) <= 0.01 * total and all(
                math.dist(p, middle) <= radius + tol for p in corners):
            if found is None or radius > found[1]:
                found = (middle, radius)
    return found


def round_faces(unplaced: dict[str, tuple[list[list[float]], list[float], list]], normal: list[float],
                size: float) -> list[dict]:
    """The unplaced faces lying flat across `normal`: every corner and the area centroid in one plane. A curved
    face that meets the plane only at its rim has its centroid off it. The box is the circle the face is bounded
    by, from its widest rim. A face with none takes the circle round the centroid through the farthest corner,
    which holds a disc but not one with a hole off its centre, whose centroid is off the circle's."""
    length = math.hypot(*normal)
    normal = [c / length for c in normal]
    tol = 1e-6 * size
    found = []
    for face, (points, centroid, rims) in unplaced.items():
        if len(centroid) != 3:
            continue
        offset = sum(n * c for n, c in zip(normal, centroid))
        if all(abs(sum(n * c for n, c in zip(normal, p)) - offset) <= tol for p in points):
            middle, radius = rim_circle(rims, normal, offset, size, points) or (
                centroid, max(math.dist(p, centroid) for p in points))
            reach = [radius * math.sqrt(max(0.0, 1 - n * n)) for n in normal]
            found.append({"face": face, "normal": normal, "offset": offset, "centre": middle, "radius": radius,
                          "low": [c - r for c, r in zip(middle, reach)],
                          "high": [c + r for c, r in zip(middle, reach)]})
    return found


class TooBig(FieldCraftError):
    """FieldCraft could not solve this mesh within its limits; a coarser one may fit."""


class SolverModelError(FieldCraftError):
    """FieldCraft rejected the model itself (not a mesh-size limit); retrying coarser meshes will not help."""


class _PatchSplitFailed(Exception):
    """A mid-sequence face split failed on a topology/kernel error; restart on the unsplit face."""


_MODEL_SOLVER_ERROR_MARKERS = (
    "singular",
    "unconstrained",
    "rigid body",
    "not positive definite",
    "zero pivot",
    "no such set",
    "unknown set",
    "invalid step",
)


def section_size(section: dict, cells: int) -> float:
    """Element size on a section's faces: `cells` across its thickness, or across a quarter of its
    narrower span when that is wider, since a thin plate's bending is carried by its span, not
    resolved through its thickness, and quadratic tets bend well a whole element thick."""
    span = section.get("plate_span_mm", min(section.get("span_mm", [0.0])))
    return max(section["thickness_mm"], span / 4) / cells


def plate_spans(sections: list[dict]) -> dict[str, float]:
    """The narrower span of the widest piece of the plate each section is part of. The reader splits a slanted or
    L-shaped plate into touching pieces in one plane, which share its faces; the fine mesh covers those whole
    faces, so it is sized by the plate, not by a small leftover piece."""
    group = {s["id"]: s["id"] for s in sections}

    def root(name: str) -> str:
        while group[name] != name:
            name = group[name]
        return name

    def corners(s: dict) -> list[list[float]]:
        (u, v), (a, b) = s["span_directions"], s["span_mm"]
        return [[c + i * a / 2 * x + j * b / 2 * y for c, x, y in zip(s.get("middle_mm") or s["centre_mm"], u, v)]
                for i in (-1, 1) for j in (-1, 1)]

    def touching(a: dict, b: dict, tol: float) -> bool:
        # Two rectangles in one plane touch unless one of their sides' directions separates them.
        ca, cb = corners(a), corners(b)
        for axis in a["span_directions"] + b["span_directions"]:
            pa, pb = ([sum(x * y for x, y in zip(axis, p)) for p in c] for c in (ca, cb))
            if min(pa) > max(pb) + tol or min(pb) > max(pa) + tol:
                return False
        return True

    pieces = [s for s in sections if "span_mm" in s]
    for i, a in enumerate(pieces):
        for b in pieces[i + 1:]:
            tol = 1e-6 * max(1.0, *map(abs, a["centre_mm"]), *map(abs, b["centre_mm"]))
            parallel = abs(abs(sum(x * y for x, y in zip(a["normal"], b["normal"])))
                           - math.hypot(*a["normal"]) * math.hypot(*b["normal"])) <= 1e-9
            apart = [x - y for x, y in zip(a["centre_mm"], b["centre_mm"])]
            coplanar = parallel and abs(sum(n * d for n, d in zip(a["normal"], apart))) / math.hypot(*a["normal"]) <= tol
            if coplanar and abs(a["thickness_mm"] - b["thickness_mm"]) <= tol and touching(a, b, 1e-6 * max(
                    a["span_mm"] + b["span_mm"])):
                group[root(a["id"])] = root(b["id"])
    widest: dict[str, float] = {}
    for s in pieces:
        widest[root(s["id"])] = max(widest.get(root(s["id"]), 0.0), min(s["span_mm"]))
    return {s["id"]: widest[root(s["id"])] for s in pieces}


def _dfm_session_once(binary: Path, step: Path, section: dict, material: Material, force_n: float, cells: int,
                      contact_mm: float, *, sha256: str, timeout_s: float, scratch: str | None,
                      use_patch: bool) -> dict:
    """One section on one mesh: the part held on its base, a patch (or whole face) of the section pushed."""
    step_bytes = _read_bounded(step, MAX_STEP_BYTES, "the STEP file", error_cls=FieldCraftError)
    with tempfile.TemporaryDirectory(prefix=".lsh-fea-", dir=scratch) as directory, \
            Worker(binary, Path(directory), sha256=sha256, timeout_s=timeout_s) as worker:
        worker.require(*DFM_COMMANDS)
        part = Path(directory) / "part.step"
        part.write_bytes(step_bytes)
        worker.execute("geometry.open", {"path": str(part), "model": "new"})
        bodies = worker.execute("geometry.bodies", {})
        if not isinstance(bodies, list) or len(bodies) != 1 or not isinstance(bodies[0], dict):
            raise FieldCraftError("the DFM check takes a design with exactly one solid body")
        body = bodies[0]
        name = _text("body name", body.get("name"))
        faces, size = flat_faces(body)
        low, high = ([number(c) for c in corner] for corner in body["bbox"])
        unplaced = unplaced_faces(
            body, faces, lambda face: worker.execute("geometry.centre", {"geometry": [{"body": name, "face": face}]}))
        held = held_faces(faces + round_faces(unplaced, [0.0, 0.0, 1.0], size), low[2], size)
        if not held:
            raise FieldCraftError("the part has no flat face at its lowest Z to hold it by")
        faces = faces + round_faces(unplaced, section["normal"], size)
        found = loaded_face(faces, section, size)
        if found is None:
            return {"held": held, "skipped": "no flat face of the design lies on either side of it"}
        face, side = found
        if face["face"] in held:
            return {"held": held, "skipped": "the only flat face beside it is the held base"}
        back = loaded_face(faces, section, size, sides=(-side,))
        if back is not None and back[0]["face"] in held:
            return {"held": held, "skipped": "it rests on the held base, so the cut presses it into the support"}
        patch = face["face"]
        if use_patch:
            for index, (point, normal) in enumerate(patch_planes(section, contact_mm)):
                worker.execute("geometry.datum", {"name": f"patch{index}",
                                                  "by": {"type": "point_normal", "point": point, "normal": normal}})
                try:
                    worker.execute("geometry.face.split", {"name": f"patch{index}", "face": {"body": name, "face": patch},
                                                           "datum": f"patch{index}"})
                except FieldCraftError as error:
                    if not worker.alive():
                        raise
                    if "does not cross" in str(error).lower():
                        continue
                    if patch != face["face"]:
                        raise _PatchSplitFailed() from error
                    break
                candidate_b = f"split:patch{index}:b"
                candidate_a = f"split:patch{index}:a"
                chosen = candidate_b
                try:
                    centre_reply = worker.execute(
                        "geometry.centre", {"geometry": [{"body": name, "face": candidate_b}]}
                    )
                    if (isinstance(centre_reply, dict)
                            and isinstance(centre_reply.get("point"), list)
                            and len(centre_reply["point"]) == 3):
                        pt = [number(c) for c in centre_reply["point"]]
                        side_b = sum((pt[k] - point[k]) * normal[k] for k in range(3))
                        if side_b < -1e-6 * size:
                            chosen = candidate_a
                except FieldCraftError:
                    if not worker.alive():
                        raise
                patch = chosen
        on = [patch] + ([back[0]["face"]] if back is not None else [])
        worker.execute("mesh.size.set", {"name": "section", "size": section_size(section, cells),
                                         "faces": [{"body": name, "face": f} for f in on]})
        # Away from the section the part only carries the load to the base, so it is meshed coarser,
        # and no finer than on the 6-division mesh: refining there costs the solver more than it changes.
        coarsest = max(math.dist(low, high) / (5 * min(cells, COARSE_CELLS)), section_size(section, cells))
        mesh = worker.execute("mesh.tet.generate", {"order": "quadratic", "size": coarsest})
        nodes = sum(number(b.get("nodes", 0)) for b in mesh.get("bodies", [])) if isinstance(mesh, dict) else 0
        if 3 * nodes > MAX_DOFS:
            raise TooBig(f"{3 * nodes:.0f} degrees of freedom, more than {MAX_DOFS}")
        for command, params in model(name, material):
            worker.execute(command, params)
        worker.execute("model.set.create", {"name": "held", "geometry": [{"body": name, "face": f} for f in held]})
        worker.execute("model.boundary_condition.create", {"name": "held", "type": "fixed", "target": {"set": "held"}})
        length = math.hypot(*section["normal"])
        direction = [-side * c / length + 0.0 for c in section["normal"]]
        worker.execute("model.set.create", {"name": "cut", "geometry": [{"body": name, "face": patch}]})
        worker.execute("model.load.create", {"name": "cut", "type": "force", "target": {"set": "cut"},
                                             "vector": [force_n * c for c in direction]})
        worker.execute("model.step.create", {"name": "Cut", "procedure": {"type": "static"},
                                             "boundary_conditions": ["held"], "loads": ["cut"]})
        try:
            worker.execute("solve.static", {"step": "Cut", "max_dofs": MAX_DOFS})
            probe = worker.execute("solve.probe", {"step": "Cut", "set": "cut"})
        except FieldCraftError as error:
            if not worker.alive():
                raise
            message = str(error).lower()
            if any(marker in message for marker in _MODEL_SOLVER_ERROR_MARKERS):
                raise SolverModelError(str(error)) from error
            raise TooBig(str(error)) from error
    return {"held": held, "face": face["face"], "patch": patch != face["face"], "direction": direction,
            "deflection_mm": sum(mean(probe, "displacement", a) * direction[a] for a in range(3))}


def dfm_session(binary: Path, step: Path, section: dict, material: Material, force_n: float, cells: int,
                contact_mm: float, *, sha256: str, timeout_s: float, scratch: str | None) -> dict:
    """One section on one mesh: the part held on its base, a patch of the section's face pushed."""
    try:
        return _dfm_session_once(
            binary, step, section, material, force_n, cells, contact_mm,
            sha256=sha256, timeout_s=timeout_s, scratch=scratch, use_patch=True,
        )
    except _PatchSplitFailed:
        return _dfm_session_once(
            binary, step, section, material, force_n, cells, contact_mm,
            sha256=sha256, timeout_s=timeout_s, scratch=scratch, use_patch=False,
        )


def dfm_section(binary: Path, step: Path, section: dict, material: Material, force_n: float, contact_mm: float,
                **engine: Any) -> dict:
    """A section solved on the two finest meshes the solver takes, finest first.

    `finer_unsolved` says why the first finer mesh did not solve. Two coarse meshes can agree with each other and
    both be wrong, so `finer_timed_out` marks a pair reached by stepping past a mesh that ran out of time: that mesh
    fits the solver and would have shown whether they had converged. A mesh too big for the solver's limits cannot
    be solved by it at all, so the pair after it is the finest it can check."""
    reason, solved, finer_unsolved, finer_timed_out = "", [], None, False
    for cells in DFM_CELLS:
        try:
            result = dfm_session(binary, step, section, material, force_n, cells, contact_mm, **engine)
        except SolverModelError as error:
            return {"skipped": f"FieldCraft solver rejected the model: {error}"}
        except (TooBig, TimedOut) as error:
            # Each session runs in its own engine, so one stopped at the timeout leaves the next to start afresh.
            reason = str(error)
            if not solved:
                finer_unsolved = finer_unsolved or f"{cells} divisions: {reason}"
                finer_timed_out = finer_timed_out or isinstance(error, TimedOut)
            continue
        if "skipped" in result:
            return result
        solved.append((cells, result))
        if len(solved) == 2:
            (fine_cells, fine), (coarse_cells, coarse) = solved
            change = relative_change(coarse["deflection_mm"], fine["deflection_mm"])
            return {**fine, "cells": [coarse_cells, fine_cells], "mesh_change": change,
                    "mesh_change_mm": abs(fine["deflection_mm"] - coarse["deflection_mm"]),
                    "coarse_deflection_mm": coarse["deflection_mm"],
                    "finer_unsolved": finer_unsolved, "finer_timed_out": finer_timed_out}
    if solved:
        reason = f"FieldCraft solved it only on its coarsest mesh, so its convergence is unknown: {reason}"
        return {"skipped": reason}
    return {"skipped": f"FieldCraft did not solve it on any mesh: {reason}"}


def dfm(binary: Path, step: Path, report: Any, material: Material, force_n: float, tolerance_mm: float | None = None,
        *, contact_mm: float = CONTACT_MM, sha256: str = FIELDCRAFT_SHA256, timeout_s: float = DEFAULT_TIMEOUT_S,
        scratch: str | None = None, known_answers: Callable[[], dict] | None = None) -> dict:
    """Advisory: how far each thin section moves under the tool's peak force, solved on the whole part.

    Runs the known-answer checks first, then solves each section on the two finest mesh sizes the
    solver takes within its limits and the timeout, each in a fresh engine; a section whose
    deflection changes by more than 1% and more than a micrometre between them, whose meshes fall on either side of
    the tolerance, or that was solved only after a finer mesh ran out of time, is reported as not converged. Simulated evidence: it never blocks or
    releases a program.
    """
    sections = thin_sections(report)
    passed = (known_answers or (lambda: oracle(binary, sha256=sha256, timeout_s=timeout_s, scratch=scratch)))()
    if not passed["passed"]:
        failing = [case["case"] for case in passed["cases"] if not case["passed"]]
        raise FieldCraftError(f"the known-answer checks failed ({', '.join(failing)}); nothing was checked")
    checked, beyond = sections[:MAX_SECTIONS], sections[MAX_SECTIONS:]
    skipped = [{"section": s["id"], "reason": f"only the {MAX_SECTIONS} thinnest sections are solved"} for s in beyond]
    findings, held, faces, spans = [], [], {}, plate_spans(sections)
    for section in checked:
        sized = {**section, "plate_span_mm": spans[section["id"]]} if section["id"] in spans else section
        result = dfm_section(binary, step, sized, material, force_n, contact_mm,
                             sha256=sha256, timeout_s=timeout_s, scratch=scratch)
        held = result.get("held", held)
        if "skipped" in result:
            skipped.append({"section": section["id"], "reason": result["skipped"]})
            continue
        if not result["patch"]:
            if result["face"] in faces:
                skipped.append({"section": section["id"],
                                "reason": f"pushed on the same whole face as {faces[result['face']]}"})
                continue
            faces[result["face"]] = section["id"]
        change, deflection = result["mesh_change"], abs(result["deflection_mm"])
        noise = MAX_CONVERGENCE_CHANGE_MM if tolerance_mm is None else min(MAX_CONVERGENCE_CHANGE_MM,
                                                                          TOLERANCE_SHARE * tolerance_mm)
        findings.append({**section, "loaded_face": result["face"], "force_direction": result["direction"],
                         "contact_patch": result["patch"], "deflection_mm": result["deflection_mm"],
                         "mesh_cells": result["cells"], "mesh_change": change,
                         "mesh_change_mm": result["mesh_change_mm"], "finer_unsolved": result["finer_unsolved"],
                         "large_deflection_warning": deflection > 0.5 * section["thickness_mm"],
                         "negative_deflection_warning": result["deflection_mm"] < 0,
                         "converged": (change is not None and change <= MAX_CONVERGENCE_CHANGE
                                       or result["mesh_change_mm"] <= noise)
                         and not result["finer_timed_out"]
                         # Nearer the tolerance than the meshes are to each other, a finer one could cross it.
                         and (tolerance_mm is None or abs(deflection - tolerance_mm) > result["mesh_change_mm"]),
                         "exceeds_tolerance": None if tolerance_mm is None
                         else abs(result["deflection_mm"]) > tolerance_mm})
    return {"evidence": "simulated", "advisory": True, "engine": engine(sha256), "step_sha256": file_digest(step),
            "force_n": force_n, "tolerance_mm": tolerance_mm, "contact_mm": contact_mm,
            "material": {"young_mpa": material.young_mpa, "poisson": material.poisson,
                         "density_t_per_mm3": material.density},
            "held_faces": held, "assumptions": list(DFM_ASSUMPTIONS), "not_checked": list(NOT_CHECKED),
            "findings": findings, "skipped": skipped, "known_answers": passed}


def read_json(path: Path, limit: int) -> Any:
    with path.open("rb") as file:
        data = file.read(limit + 1)
    if len(data) > limit:
        raise FieldCraftError(f"{path} is larger than {limit} bytes")
    try:
        return json.loads(data)
    except ValueError as error:
        raise FieldCraftError(f"{path} is not JSON") from error


def read_spec(path: Path) -> BlockSpec:
    with path.open("rb") as file:
        data = file.read(MAX_SPEC_BYTES + 1)
    if len(data) > MAX_SPEC_BYTES:
        raise FieldCraftError(f"{path} is larger than {MAX_SPEC_BYTES} bytes")
    try:
        raw = json.loads(data)
    except ValueError as error:
        raise FieldCraftError(f"{path} is not JSON") from error
    return BlockSpec.parse(raw)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--fieldcraft", type=Path, required=True, help="official Linux x86_64 fieldcraft-cli")
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("oracle", help="run the known-answer checks", allow_abbrev=False)
    trial = actions.add_parser("simulate", help="record a simulated trial of a declared block", allow_abbrev=False)
    trial.add_argument("--root", required=True)
    trial.add_argument("--tenant", required=True)
    trial.add_argument("--actor", required=True)
    trial.add_argument("--lsh", help="the lsh program (default LSH_BIN or lsh on the PATH)")
    trial.add_argument("--arm", required=True)
    trial.add_argument("experiment")
    trial.add_argument("spec", type=Path)
    check = actions.add_parser("dfm", help="advisory: how far each thin section of a STEP part moves under the cut",
                               allow_abbrev=False)
    check.add_argument("--step", type=Path, required=True, help="the part as STEP")
    check.add_argument("--report", type=Path, required=True, help="its geometry report, with thin_sections")
    check.add_argument("--force-n", type=float, required=True, help="the tool's peak cutting force (N)")
    check.add_argument("--material", required=True,
                       help='JSON: {"young_mpa": ..., "poisson": ..., "density_t_per_mm3": ...}')
    check.add_argument("--tolerance-mm", type=float, help="flag sections that move more than this")
    check.add_argument("--contact-mm", type=float, default=CONTACT_MM,
                       help="side of the square patch the force acts on, about the tool's diameter (mm)")
    structure = actions.add_parser(
        "structure", help="store a simulated report on a part of a product revision for the hub's structural checks",
        allow_abbrev=False)
    structure.add_argument("--root", required=True)
    structure.add_argument("--tenant", required=True)
    structure.add_argument("--actor", required=True)
    structure.add_argument("--lsh", help="the lsh program (default LSH_BIN or lsh on the PATH)")
    structure.add_argument("product_revision")
    structure.add_argument("spec", type=Path, help="the block; its revision is the part revision digest")
    args = parser.parse_args(argv)
    try:
        if args.action == "oracle":
            report = oracle(args.fieldcraft)
        elif args.action == "dfm":
            try:
                material = material_from(json.loads(args.material))
            except ValueError as error:
                raise FieldCraftError("--material is not JSON") from error
            force = _finite("--force-n", args.force_n, positive=True)
            tolerance = None if args.tolerance_mm is None else _finite("--tolerance-mm", args.tolerance_mm, positive=True)
            report = dfm(args.fieldcraft, args.step, read_json(args.report, MAX_REPORT_BYTES), material, force, tolerance,
                         contact_mm=_finite("--contact-mm", args.contact_mm, positive=True))
        elif args.action == "structure":
            spec = read_spec(args.spec)
            hub = Hub(args.root, args.tenant, args.actor, lsh=args.lsh)
            report = record_structure(hub, args.fieldcraft, args.product_revision, spec)
        else:
            spec = read_spec(args.spec)
            hub = Hub(args.root, args.tenant, args.actor, lsh=args.lsh)
            report = record_simulation(hub, args.fieldcraft, args.experiment, args.arm, spec)
    except Refused as refusal:
        print(json.dumps({"status": "refused", "reason": refusal.result.summary}))
        return 1
    except (FieldCraftError, RunnerError, HubError, OSError) as error:
        print(json.dumps({"status": "refused", "reason": str(error)}))
        return 1
    print(json.dumps(report, indent=2, allow_nan=False))
    return 0 if report.get("passed", True) and not report.get("failed") else 1


if __name__ == "__main__":
    sys.exit(main())
