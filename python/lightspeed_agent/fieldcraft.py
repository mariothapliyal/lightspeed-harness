"""Agent-side FieldCraft worker: a pinned `fieldcraft-cli mcp` and its known-answer checks.

Results are simulated evidence. Nothing here writes to the hub or approves a program.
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
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Sequence

FIELDCRAFT_VERSION = "0.9.0"
# fieldcraft-cli inside the official fieldcraft-0.9.0-linux-x86_64.tar.gz.
FIELDCRAFT_SHA256 = "28abc112ab2ac3085c19a60e9dfe16f9a5a3f360f093787e06eda5a595e00b30"
PROTOCOL_VERSION = "2025-06-18"
MAX_REPLY_BYTES = 16 * 1024 * 1024
MAX_DOFS = 500_000
DEFAULT_TIMEOUT_S = 120.0
MAX_CONVERGENCE_CHANGE = 0.01
COARSE, FINE = 2, 4  # elements across the thinnest side
ANALYSIS_COMMANDS = (
    "mesh.block", "model.set.create", "model.material.create", "model.section.create",
    "model.boundary_condition.create", "model.load.create", "model.step.create",
    "solve.static", "solve.frequency", "solve.probe",
)


class FieldCraftError(Exception):
    """FieldCraft refused, failed or could not be trusted; no result is recorded."""


def file_digest(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as file:
        for block in iter(lambda: file.read(128 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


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
        self._process = subprocess.Popen(
            [str(binary), "mcp", "--automation-read-root", str(work), "--automation-write-root", str(work)],
            cwd=work, env={"HOME": str(work), "XDG_CONFIG_HOME": str(work / "config"),
                           "XDG_DATA_HOME": str(work / "data"), "PATH": os.defpath},
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
        threading.Thread(target=self._read, daemon=True).start()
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
        for pipe in (self._process.stdin, self._process.stdout):
            if pipe:
                pipe.close()

    def _read(self) -> None:
        stdout = self._process.stdout
        if stdout is None:
            return
        while True:
            line = stdout.readline(MAX_REPLY_BYTES + 1)
            self._lines.put(line)
            if not line:
                return

    def _send(self, message: dict) -> None:
        stdin = self._process.stdin
        try:
            if stdin is None:
                raise BrokenPipeError
            stdin.write(json.dumps(message).encode() + b"\n")
            stdin.flush()
        except (BrokenPipeError, OSError) as error:
            raise FieldCraftError("FieldCraft stopped") from error

    def _request(self, method: str, params: dict) -> dict:
        self._next_id += 1
        ident = self._next_id
        self._send({"jsonrpc": "2.0", "id": ident, "method": method, "params": params})
        while True:
            try:
                line = self._lines.get(timeout=self.timeout_s)
            except queue.Empty:
                self.close()
                raise FieldCraftError(f"FieldCraft did not answer {method} within {self.timeout_s:g} s") from None
            if not line or len(line) > MAX_REPLY_BYTES or not line.endswith(b"\n"):
                self.close()
                raise FieldCraftError("FieldCraft stopped or sent an oversized reply")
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

    def execute(self, command: str, params: dict):
        return self.tool("execute", {"command": command, "params": params})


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
    read: Callable[[object], float]


ALUMINIUM = Material()


def box(body: str, x: float, y: float, z: float, divisions: list[int], faces: dict) -> tuple[str, dict]:
    corners = [[0, 0, 0], [x, 0, 0], [x, y, 0], [0, y, 0], [0, 0, z], [x, 0, z], [x, y, z], [0, y, z]]
    return ("mesh.block", {"body": body, "kind": "hex20", "corners": corners, "divisions": divisions,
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


def cantilever_tip(length=100.0, width=10.0, height=10.0, force=10.0, material=ALUMINIUM) -> Case:
    inertia = width * height**3 / 12
    area = width * height
    reference = force * length**3 / (3 * material.young_mpa * inertia) + force * length / (5 / 6 * material.shear_mpa * area)

    def script(n: int):
        return [box("Beam", length, width, height, [10 * n, n, n], {"6": "root", "4": "tip"}),
                *model("Beam", material), face_set("root", "Beam", "root"), face_set("tip", "Beam", "tip"),
                ("model.boundary_condition.create", {"name": "clamp", "type": "fixed", "target": {"set": "root"}}),
                ("model.load.create", {"name": "end", "type": "force", "target": {"set": "tip"},
                                       "vector": [0, 0, -force]}),
                ("model.step.create", {"name": "Load", "procedure": {"type": "static"},
                                       "boundary_conditions": ["clamp"], "loads": ["end"]}),
                ("solve.static", {"step": "Load", "max_dofs": MAX_DOFS}),
                ("solve.probe", {"step": "Load", "set": "tip"})]

    return Case("cantilever_tip_deflection", "tip deflection (mm)",
                "Timoshenko beam: PL³/3EI + PL/κGA, κ = 5/6", reference, 0.02, script,
                lambda probe: mean_abs(probe, "displacement", 2))


def wall_top(height=40.0, thickness=2.0, width=20.0, force=20.0, material=ALUMINIUM) -> Case:
    rigidity = material.young_mpa * thickness**3 / (12 * (1 - material.poisson**2))
    reference = force * height**3 / (3 * rigidity * width)

    def script(n: int):
        return [box("Wall", thickness, width, height, [n, n, 10 * n],
                    {"1": "root", "2": "top", "3": "side_a", "5": "side_b"}),
                *model("Wall", material), face_set("root", "Wall", "root"), face_set("top", "Wall", "top"),
                ("model.set.create", {"name": "sides", "geometry": [{"body": "Wall", "face": "side_a"},
                                                                   {"body": "Wall", "face": "side_b"}]}),
                ("model.boundary_condition.create", {"name": "clamp", "type": "fixed", "target": {"set": "root"}}),
                ("model.boundary_condition.create", {"name": "long_wall", "type": "symmetry",
                                                     "target": {"set": "sides"}, "plane": "y"}),
                ("model.load.create", {"name": "cut", "type": "force", "target": {"set": "top"},
                                       "vector": [force, 0, 0]}),
                ("model.step.create", {"name": "Load", "procedure": {"type": "static"},
                                       "boundary_conditions": ["clamp", "long_wall"], "loads": ["cut"]}),
                ("solve.static", {"step": "Load", "max_dofs": MAX_DOFS}),
                ("solve.probe", {"step": "Load", "set": "top"})]

    return Case("wall_top_deflection", "top deflection of a long thin wall (mm)",
                "Cylindrical bending of a plate strip: PL³/3Db, D = Et³/12(1−ν²)", reference, 0.02, script,
                lambda probe: mean_abs(probe, "displacement", 0))


def cantilever_frequency(length=200.0, width=10.0, height=10.0, material=ALUMINIUM) -> Case:
    inertia = width * height**3 / 12
    area = width * height
    reference = 1.875104**2 / (2 * math.pi * length**2) * math.sqrt(material.young_mpa * inertia / (material.density * area))

    def script(n: int):
        return [box("Beam", length, width, height, [20 * n, n, n], {"6": "root"}),
                *model("Beam", material), face_set("root", "Beam", "root"),
                ("model.boundary_condition.create", {"name": "clamp", "type": "fixed", "target": {"set": "root"}}),
                ("model.step.create", {"name": "Modes", "procedure": {"type": "frequency", "modes": 1},
                                       "boundary_conditions": ["clamp"]}),
                ("solve.frequency", {"step": "Modes", "max_dofs": MAX_DOFS})]

    return Case("cantilever_first_frequency", "first natural frequency (Hz)",
                "Euler–Bernoulli cantilever: f₁ = (1.8751²/2πL²)√(EI/ρA)", reference, 0.02, script,
                first_frequency)


def numbers(value) -> list[float]:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise FieldCraftError("FieldCraft returned a non-numeric result")
    return [float(value)]


def mean_abs(probe, field: str, axis: int) -> float:
    nodes = probe.get("nodes") if isinstance(probe, dict) else None
    if not isinstance(nodes, list) or not nodes:
        raise FieldCraftError("FieldCraft returned no probed nodes")
    values = []
    for node in nodes:
        vector = node.get(field) if isinstance(node, dict) else None
        if not isinstance(vector, list) or len(vector) <= axis:
            raise FieldCraftError(f"FieldCraft returned no {field} at a probed node")
        values += numbers(vector[axis])
    return sum(abs(value) for value in values) / len(values)


def first_frequency(result) -> float:
    modes = result.get("frequencies", result.get("modes")) if isinstance(result, dict) else None
    if not isinstance(modes, list) or not modes:
        raise FieldCraftError("FieldCraft returned no frequencies")
    first = modes[0]
    if isinstance(first, dict):
        first = first.get("frequency", first.get("hz"))
    return numbers(first)[0]


def relative_change(coarse: float, fine: float) -> float | None:
    return abs(fine - coarse) / abs(fine) if fine else None


def run_case(binary: Path, case: Case, refinement: int, *, sha256: str = FIELDCRAFT_SHA256,
             timeout_s: float = DEFAULT_TIMEOUT_S) -> float:
    with tempfile.TemporaryDirectory(prefix=".lsh-fea-") as directory, \
            Worker(binary, Path(directory), sha256=sha256, timeout_s=timeout_s) as worker:
        worker.require(*ANALYSIS_COMMANDS)
        reply = None
        for command, params in case.script(refinement):
            reply = worker.execute(command, params)
        return case.read(reply)


def check(binary: Path, case: Case, *, sha256: str = FIELDCRAFT_SHA256, timeout_s: float = DEFAULT_TIMEOUT_S) -> dict:
    """Solve at two mesh densities. Pass only if the result converged and matches the closed form."""
    coarse = run_case(binary, case, COARSE, sha256=sha256, timeout_s=timeout_s)
    fine = run_case(binary, case, FINE, sha256=sha256, timeout_s=timeout_s)
    if not (math.isfinite(coarse) and math.isfinite(fine)):
        raise FieldCraftError(f"{case.name}: FieldCraft returned a non-finite {case.quantity}")
    change = relative_change(coarse, fine)
    error = abs(fine - case.reference) / abs(case.reference)
    return {"case": case.name, "quantity": case.quantity, "source": case.source,
            "reference": case.reference, "coarse": coarse, "fine": fine,
            "mesh_change": change, "max_mesh_change": MAX_CONVERGENCE_CHANGE,
            "relative_error": error, "tolerance": case.tolerance,
            "passed": change is not None and change <= MAX_CONVERGENCE_CHANGE and error <= case.tolerance}


ORACLE = (cantilever_tip, wall_top, cantilever_frequency)


def oracle(binary: Path, *, sha256: str = FIELDCRAFT_SHA256) -> dict:
    results = [check(binary, make(), sha256=sha256) for make in ORACLE]
    return {"evidence": "simulated", "engine": {"name": "FieldCraft", "version": FIELDCRAFT_VERSION, "sha256": sha256},
            "cases": results, "passed": all(result["passed"] for result in results)}


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--fieldcraft", type=Path, required=True, help="official Linux x86_64 fieldcraft-cli")
    parser.add_argument("action", choices=["oracle"])
    args = parser.parse_args(argv)
    try:
        report = oracle(args.fieldcraft)
    except (FieldCraftError, OSError) as error:
        print(json.dumps({"status": "refused", "reason": str(error)}))
        return 1
    print(json.dumps(report, indent=2, allow_nan=False))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
