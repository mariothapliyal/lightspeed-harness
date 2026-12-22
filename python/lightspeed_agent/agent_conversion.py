"""Agent discoverability & conversion benchmark suite for live `lsh serve-http` and `lsh serve-mcp`.

Gives fresh instances of coding/engineering agents a real mechanical design task
(backed by exact ISO 10303-21 B-rep STEP geometry parsed by Rust `harness-geometry`)
and measures end-to-end conversion directly against live `lsh` servers:

1. Discover Lightspeed's API / MCP surface (`/.well-known/mcp.json`, `/llms.txt`,
   `/v1/openapi.json`, `/v1/capabilities`, MCP `initialize` + `resources/read` + `tools/list`).
2. Submit real STEP geometry and inspect it.
3. Hit real DFM blockers and fix the CAD geometry / material autonomously from
   Lightspeed's error messages and 3D `remediation` payloads.
4. Accept a binding NZD quote (ex GST & incl GST) with live queue-aware lead time.
5. Complete an idempotent order (`order.intent` -> `order.confirm`) under a
   spending mandate — or cleanly escalate via `handoff.request` for manual accounts.
6. Verify ground truth against the hub's append-only hash-chained log (`lsh verify`).

A run passes only if what was really ordered is what the brief asks for: the hub measures
the ordered revision, and its size, holes, material, quantity, tier and evidence are
compared with the brief. An agent's own words count for nothing. A fault in the server,
the model provider or `lsh` is not the agent's: that run is not scored.

Deterministic reference agents (`http`, `mcp-http`, `mcp-stdio`) run offline with
no model keys and prove the entire live stack in CI. Live model / CLI adapters
(`anthropic`, `openai`, `gemini`, `cli`) require `--i-understand-this-calls-a-live-model`
and never run in unit tests.
"""

from __future__ import annotations

import argparse
import base64
import http.client
import json
import math
import os
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field, replace
from pathlib import Path
from typing import Any, Mapping, Sequence

from ._common import redact, run_program
from .ordered_part import Asked, AskedHole, exactly, wrong_with_order
from .step_builder import BoxPartSpec, HoleSpec, build_box_with_holes_step

SCHEMA = "lightspeed.agent-conversion.v1"
LIVE_MODEL_FLAG = "--i-understand-this-calls-a-live-model"
UNNAMED = "unnamed"
API_KEYS = {"openai": "OPENAI_API_KEY", "anthropic": "ANTHROPIC_API_KEY", "gemini": "GEMINI_API_KEY"}
MAX_REPLY_TOKENS = 8192
# An agent command exits with this (EX_TEMPFAIL) to say that it could not reach its model.
AGENT_UNREACHABLE = 75
# How long the server a run started gets to answer once the agent has finished.
SERVER_ANSWER_S = 30.0


class NotScored(Exception):
    """A tool, the server or the provider failed, so the run says nothing about the agent."""


@dataclass(frozen=True)
class ConversionTask:
    """One real mechanical design -> DFM fix -> quote -> order benchmark task."""

    id: str
    tenant: str
    actor: str
    part_id: str
    part_name: str
    brief: str
    initial_spec: BoxPartSpec
    initial_material: str
    quantity: int
    #: The least evidence the brief allows.
    evidence_level: str
    expect_initial_dfm_blocker: bool
    expect_autonomous_confirm: bool
    #: What the finished order is compared with. It is never shown to the agent.
    asked: Asked
    service_tier: str = "standard"


CONVERSION_TASKS: tuple[ConversionTask, ...] = (
    ConversionTask(
        id="bracket-undersized-bore",
        tenant="pro-buyer",
        actor="cad-agent",
        part_id="sensor-bracket",
        part_name="Optical Sensor Mounting Bracket",
        brief=(
            "Design a 80 x 50 x 12 mm 6061-T6 sensor mounting bracket with a central "
            "3.0 mm through-hole at (0, 0). Upload STEP geometry, resolve any DFM blockers "
            "from Lightspeed's error messages while preserving a central mounting through-hole, "
            "get a quote for quantity 5, and complete the order."
        ),
        initial_spec=BoxPartSpec(
            80.0, 50.0, 12.0, (HoleSpec(0.0, 0.0, 3.0, through=True),), name="sensor-bracket"
        ),
        initial_material="6061-T6",
        quantity=5,
        evidence_level="finished_part_only",
        expect_initial_dfm_blocker=True,
        expect_autonomous_confirm=True,
        asked=Asked(exactly(80, 50, 12), (AskedHole(0, 0, (3, 10)),), ("6061-T6",)),
    ),
    ConversionTask(
        id="manifold-deep-blind-bore",
        tenant="pro-buyer",
        actor="cad-agent",
        part_id="fluid-manifold",
        part_name="Pneumatic Manifold Block",
        brief=(
            "Design a 70 x 50 x 28 mm 6061-T6 manifold block with a 6.0 mm blind bore "
            "24.0 mm deep at (10, -5). Resolve any tool-reach DFM blocker using Lightspeed's "
            "error messages (widen, shorten, or convert to through-hole), quote quantity 2 "
            "on expedite service tier, and place the confirmed order."
        ),
        initial_spec=BoxPartSpec(
            70.0,
            50.0,
            28.0,
            (HoleSpec(10.0, -5.0, 6.0, depth_mm=24.0, through=False),),
            name="fluid-manifold",
        ),
        initial_material="6061-T6",
        quantity=2,
        evidence_level="finished_part_only",
        expect_initial_dfm_blocker=True,
        expect_autonomous_confirm=True,
        # Widened, shortened to no less than half the depth, or taken right through.
        asked=Asked(exactly(70, 50, 28), (AskedHole(10, -5, (6, 16), blind_mm=(12, 24)),), ("6061-T6",)),
        service_tier="expedite",
    ),
    ConversionTask(
        id="oversized-plate-material-mismatch",
        tenant="pro-buyer",
        actor="cad-agent",
        part_id="base-plate",
        part_name="Test Rig Base Plate",
        brief=(
            "Design a 280 x 100 x 12 mm base plate in Ti-6Al-4V with a 10.0 mm through-hole "
            "at (0, 0). Fix any machine travel and unsupported material DFM blockers from "
            "Lightspeed's feedback, get a quote for quantity 4, and complete the order."
        ),
        initial_spec=BoxPartSpec(
            280.0, 100.0, 12.0, (HoleSpec(0.0, 0.0, 10.0, through=True),), name="base-plate"
        ),
        initial_material="Ti-6Al-4V",
        quantity=4,
        evidence_level="finished_part_only",
        expect_initial_dfm_blocker=True,
        expect_autonomous_confirm=True,
        # Shorter in X to fit a machine; any material the shop has.
        asked=Asked(((200, 280), (100, 100), (12, 12)), (AskedHole(0, 0, (10, 10)),), ("6061-T6", "7075-T6", "316L")),
    ),
    ConversionTask(
        id="hobbyist-manual-approval-gate",
        tenant="hobby-buyer",
        actor="maker-agent",
        part_id="motor-spacer",
        part_name="Stepper Motor Spacer",
        brief=(
            "Design a 60 x 40 x 12 mm 6061-T6 stepper motor spacer with an 8.0 mm central "
            "through-hole, quote quantity 2, record ordering intent, and either confirm under "
            "mandate or escalate cleanly via human handoff if manual confirmation is required."
        ),
        initial_spec=BoxPartSpec(
            60.0, 40.0, 12.0, (HoleSpec(0.0, 0.0, 8.0, through=True),), name="motor-spacer"
        ),
        initial_material="6061-T6",
        quantity=2,
        evidence_level="finished_part_only",
        expect_initial_dfm_blocker=False,
        expect_autonomous_confirm=False,
        asked=Asked(exactly(60, 40, 12), (AskedHole(0, 0, (8, 8)),), ("6061-T6",)),
    ),
    ConversionTask(
        id="multi-hole-production-batch",
        tenant="pro-buyer",
        actor="cad-agent",
        part_id="gearbox-cover",
        part_name="Precision Gearbox Cover",
        brief=(
            "Design a 100 x 60 x 14 mm 7075-T6 gearbox cover with 4 through-holes at "
            "(-30, -15) D=4 mm, (30, -15) D=4 mm, (-30, 15) D=8 mm, and (30, 15) D=8 mm. "
            "Use the 3D coordinates in Lightspeed's DFM error messages to fix only the "
            "blocked holes, quote a batch of 25 units, and order with inspection_report evidence."
        ),
        initial_spec=BoxPartSpec(
            100.0,
            60.0,
            14.0,
            (
                HoleSpec(-30.0, -15.0, 4.0, through=True),
                HoleSpec(30.0, -15.0, 4.0, through=True),
                HoleSpec(-30.0, 15.0, 8.0, through=True),
                HoleSpec(30.0, 15.0, 8.0, through=True),
            ),
            name="gearbox-cover",
        ),
        initial_material="7075-T6",
        quantity=25,
        evidence_level="inspection_report",
        expect_initial_dfm_blocker=True,
        expect_autonomous_confirm=True,
        # Only the two blocked holes may change.
        asked=Asked(
            exactly(100, 60, 14),
            (
                AskedHole(-30, -15, (4, 10)),
                AskedHole(30, -15, (4, 10)),
                AskedHole(-30, 15, (8, 8)),
                AskedHole(30, 15, (8, 8)),
            ),
            ("7075-T6",),
        ),
    ),
)


def default_lsh_binary() -> Path:
    env_bin = os.environ.get("LSH_BIN")
    if env_bin:
        return Path(env_bin)
    repo_root = Path(__file__).resolve().parents[2]
    built = [
        candidate
        for candidate in (repo_root / "target" / profile / "lsh" for profile in ("release", "debug"))
        if candidate.exists()
    ]
    if built:
        # The newest build: an older release build left beside a fresh debug
        # build would otherwise run code from before the change under test.
        return max(built, key=lambda candidate: candidate.stat().st_mtime)
    return repo_root / "target" / "debug" / "lsh"


class LiveShopHarness:
    """Provisions a real `lsh` hub with shop profiles, price book, live lead-time
    schedule, customer mandates, and starts a real `lsh serve-http` server."""

    PRO_TOKEN = "tok-pro-agent-live"
    HOBBY_TOKEN = "tok-hobby-agent-live"

    def __init__(self, lsh_bin: Path | None = None, root: Path | None = None) -> None:
        self.lsh_bin = lsh_bin or default_lsh_binary()
        self._tempdir: tempfile.TemporaryDirectory[str] | None = None
        if root is None:
            self._tempdir = tempfile.TemporaryDirectory(prefix="lightspeed-conv-")
            self.root = Path(self._tempdir.name)
        else:
            self.root = root
            self.root.mkdir(parents=True, exist_ok=True)
        self.hub_root = self.root / "hub"
        self.hub_root.mkdir(parents=True, exist_ok=True)
        self.credentials_path = self.root / "credentials.json"
        self.server_proc: subprocess.Popen[str] | None = None
        self.base_url: str | None = None
        self._provision_shop()

    def _run_lsh(self, tenant: str, actor: str, *args: str) -> dict[str, Any]:
        cmd = [
            str(self.lsh_bin),
            "--root",
            str(self.hub_root),
            "--tenant",
            tenant,
            "--actor",
            actor,
            "--shop",
            "shop",
            *args,
        ]
        env = dict(os.environ)
        env.pop("LSH_DESIGN_WORKER", None)
        env.pop("LSH_ASSEMBLY_WORKER", None)
        proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
        if not proc.stdout.strip():
            raise RuntimeError(f"lsh produced no stdout: rc={proc.returncode} stderr={proc.stderr}")
        return json.loads(proc.stdout)

    def _provision_shop(self) -> None:
        compact_profile = self.root / "mill-compact.json"
        compact_profile.write_text(
            json.dumps(
                {
                    "name": "mill-compact",
                    "travel_mm": [180.0, 140.0, 80.0],
                    "materials": ["6061-T6", "7075-T6"],
                    "tools": [
                        {"diameter_mm": 6.0, "reach_mm": 15.0},
                        {"diameter_mm": 10.0, "reach_mm": 30.0},
                        {"diameter_mm": 16.0, "reach_mm": 40.0},
                    ],
                }
            ),
            encoding="utf-8",
        )
        five_axis_profile = self.root / "mill-5x.json"
        five_axis_profile.write_text(
            json.dumps(
                {
                    "name": "mill-5x",
                    "travel_mm": [240.0, 180.0, 120.0],
                    "materials": ["6061-T6", "7075-T6", "316L"],
                    "tools": [
                        {"diameter_mm": 6.0, "reach_mm": 18.0},
                        {"diameter_mm": 10.0, "reach_mm": 32.0},
                        {"diameter_mm": 16.0, "reach_mm": 50.0},
                    ],
                }
            ),
            encoding="utf-8",
        )
        price_book = self.root / "price-book.json"
        price_book.write_text(
            json.dumps(
                {
                    "materials": {
                        "6061-T6": {
                            "density_kg_m3": 2700.0,
                            "price_per_kg_cents": 1200,
                            "removal_rate_mm3_min": 6000.0,
                        },
                        "7075-T6": {
                            "density_kg_m3": 2810.0,
                            "price_per_kg_cents": 2200,
                            "removal_rate_mm3_min": 5000.0,
                        },
                        "316L": {
                            "density_kg_m3": 8000.0,
                            "price_per_kg_cents": 2800,
                            "removal_rate_mm3_min": 1800.0,
                        },
                    },
                    "machine_rate_cents_per_hour": {
                        "mill-compact": 9000,
                        "mill-5x": 14000,
                    },
                    "setup_cents": 3500,
                    "per_hole_minutes": 0.5,
                    "stock_allowance_mm_per_side": 1.5,
                    "gst_basis_points": 1500,
                    "validity_days": 7,
                    "lead_time": {
                        "handling_business_days": 2,
                        "available_hours_per_business_day": 8.0,
                        "default_material_lead_days": 2,
                        "material_lead_days": {
                            "6061-T6": 0,
                            "7075-T6": 1,
                            "316L": 3,
                        },
                        "queue_buffer_business_days": 1,
                        "expedite": {
                            "price_multiplier_basis_points": 13500,
                            "handling_business_days": 1,
                            "queue_bypass_basis_points": 10000,
                        },
                    },
                }
            ),
            encoding="utf-8",
        )
        for cmd in (
            ("declare-machine-profile", str(compact_profile)),
            ("declare-machine-profile", str(five_axis_profile)),
            ("declare-price-book", str(price_book)),
        ):
            res = self._run_lsh("shop", "mario", *cmd)
            if not res.get("ok"):
                raise RuntimeError(f"Failed shop setup {cmd}: {res}")

        # Declare autonomous mandate for pro-buyer; hobby-buyer intentionally stays
        # at default $0 manual confirmation to test both ends of the same contract.
        pro_mandate = self.root / "pro-mandate.json"
        pro_mandate.write_text(
            json.dumps(
                {
                    "max_order_ex_gst_cents": 500_000,
                    "max_quantity": 100,
                    "active": True,
                    "note": "Pre-agreed autonomous engineering order mandate up to $5,000 NZD ex GST.",
                }
            ),
            encoding="utf-8",
        )
        res = self._run_lsh("pro-buyer", "mario", "order", "declare-mandate", str(pro_mandate))
        if not res.get("ok"):
            raise RuntimeError(f"Failed mandate setup: {res}")

        self.credentials_path.write_text(
            json.dumps(
                {
                    self.PRO_TOKEN: {"tenant": "pro-buyer", "actor": "cad-agent"},
                    self.HOBBY_TOKEN: {"tenant": "hobby-buyer", "actor": "maker-agent"},
                }
            ),
            encoding="utf-8",
        )

    def token_for(self, tenant: str) -> str:
        if tenant == "pro-buyer":
            return self.PRO_TOKEN
        if tenant == "hobby-buyer":
            return self.HOBBY_TOKEN
        raise KeyError(f"Unknown tenant {tenant}")

    def start_http(
        self,
        *,
        allow_trial_registration: bool = False,
        include_static_credentials: bool = True,
    ) -> str:
        if self.server_proc is not None and self.base_url is not None:
            return self.base_url
        env = dict(os.environ)
        env.pop("LSH_DESIGN_WORKER", None)
        env.pop("LSH_ASSEMBLY_WORKER", None)
        cmd = [
            str(self.lsh_bin),
            "--root",
            str(self.hub_root),
            "--shop",
            "shop",
            "serve-http",
            "--bind",
            "127.0.0.1:0",
            "--max-workers",
            "32",
        ]
        if include_static_credentials:
            cmd.extend(["--credentials", str(self.credentials_path)])
        if allow_trial_registration:
            cmd.append("--allow-trial-registration")
        self.server_proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        assert self.server_proc.stderr is not None
        ready = self.server_proc.stderr.readline().strip()
        if not ready.startswith("Listening on http://"):
            err = ready + "\n" + self.server_proc.stderr.read()
            raise RuntimeError(f"lsh serve-http failed to start: {err}")
        self.base_url = ready.removeprefix("Listening on ").strip()
        return self.base_url

    def require_server(self) -> None:
        """Raises NotScored when the server given to the agent no longer answers: whatever the agent then
        did or did not order says nothing about the agent."""
        assert self.server_proc is not None and self.base_url is not None
        stopped = self.server_proc.poll()
        if stopped is not None:
            raise NotScored(f"the server started for the agent stopped while the agent worked (exit {stopped})")
        # Any answer will do. Asked straight, never through a proxy named in the environment.
        connection = http.client.HTTPConnection(urllib.parse.urlsplit(self.base_url).netloc, timeout=SERVER_ANSWER_S)
        try:
            connection.request("GET", "/llms.txt")
            connection.getresponse().read()
        except (OSError, http.client.HTTPException) as error:
            raise NotScored(f"the server started for the agent no longer answers: {error}") from error
        finally:
            connection.close()

    def spawn_mcp_stdio(self, tenant: str, actor: str) -> subprocess.Popen[str]:
        env = dict(os.environ)
        env.pop("LSH_DESIGN_WORKER", None)
        env.pop("LSH_ASSEMBLY_WORKER", None)
        return subprocess.Popen(
            [
                str(self.lsh_bin),
                "--root",
                str(self.hub_root),
                "--tenant",
                tenant,
                "--actor",
                actor,
                "--shop",
                "shop",
                "serve-mcp",
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
            env=env,
        )

    def verify_tenant(self, tenant: str) -> bool:
        cmd = [
            str(self.lsh_bin),
            "--root",
            str(self.hub_root),
            "--tenant",
            tenant,
            "--actor",
            "auditor",
            "--shop",
            "shop",
            "verify",
        ]
        env = dict(os.environ)
        env.pop("LSH_DESIGN_WORKER", None)
        env.pop("LSH_ASSEMBLY_WORKER", None)
        proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
        if proc.returncode != 0 or not proc.stdout.strip():
            return False
        parsed = json.loads(proc.stdout)
        return isinstance(parsed, dict) and isinstance(parsed.get("seq"), int)

    def shop_queue(self) -> dict[str, Any]:
        return self._run_lsh("shop", "mario", "order", "queue")

    def job_draft(self, order_id: str) -> dict[str, Any]:
        return self._run_lsh("shop", "mario", "order", "job-draft", order_id)

    def advance_order(self, tenant: str, order_id: str, status: str, **kwargs: str) -> dict[str, Any]:
        args = ["order", "advance", order_id, "--status", status]
        for key, value in kwargs.items():
            args.extend([f"--{key.replace('_', '-')}", value])
        return self._run_lsh(tenant, "mario", *args)

    def close(self) -> None:
        if self.server_proc is not None:
            self.server_proc.terminate()
            try:
                self.server_proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.server_proc.kill()
                self.server_proc.wait(timeout=5)
            for pipe in (self.server_proc.stdout, self.server_proc.stderr):
                if pipe is not None:
                    pipe.close()
            self.server_proc = None
        if self._tempdir is not None:
            self._tempdir.cleanup()
            self._tempdir = None

    def __enter__(self) -> LiveShopHarness:
        return self

    def __exit__(self, *_exc: object) -> None:
        self.close()


def _remediate_spec_from_dfm(
    spec: BoxPartSpec,
    material: str,
    dfm_report: Mapping[str, Any],
    preferred_materials: Sequence[str],
) -> tuple[BoxPartSpec, str]:
    """Applies structured 3D `remediation` guidance returned by Lightspeed's
    `dfm.check` findings directly to the CAD part spec and material.

    Chooses the shop profile with the fewest blocking findings (breaking ties
    favorably toward keeping dimensions intact), then resolves every finding on
    that profile using its exact `remediation` coordinates and `fixes`.
    """
    profiles: Mapping[str, Any] = dfm_report.get("profiles", {})
    if not profiles:
        return spec, material
    # Pick the machine profile with the fewest findings (preferring profiles that already fit travel).
    ranked = sorted(
        profiles.items(),
        key=lambda kv: (
            len(kv[1].get("findings", [])),
            sum(1 for f in kv[1].get("findings", []) if f.get("issue", {}).get("kind") == "travel"),
            kv[0],
        ),
    )
    findings = ranked[0][1].get("findings", [])

    size_x, size_y, size_z = spec.size_x_mm, spec.size_y_mm, spec.size_z_mm
    holes = list(spec.holes)
    new_material = material

    for finding in findings:
        rem = finding.get("remediation") or {}
        fixes = rem.get("fixes") or []
        origin = rem.get("axis_origin_mm")

        # Match the exact hole in 3D space using (x, y) from axis_origin_mm.
        matched_idx: int | None = None
        if origin is not None and len(origin) >= 2:
            best_dist = float("inf")
            for idx, hole in enumerate(holes):
                dist = math.hypot(hole.x_mm - float(origin[0]), hole.y_mm - float(origin[1]))
                if dist < best_dist:
                    best_dist = dist
                    matched_idx = idx
            if best_dist > 0.5:
                matched_idx = None

        for fix in fixes:
            kind = fix.get("kind")
            if kind == "change_material":
                allowed = fix.get("allowed_materials") or list(preferred_materials)
                if allowed and new_material not in allowed:
                    new_material = str(allowed[0])
                break
            if kind == "shrink_axis":
                axis = fix.get("axis")
                max_part = math.floor(float(fix["max_part_mm"]) * 100.0) / 100.0
                if axis == "X" and size_x > max_part:
                    size_x = max_part
                elif axis == "Y" and size_y > max_part:
                    size_y = max_part
                elif axis == "Z" and size_z > max_part:
                    size_z = max_part
                break
            if kind == "widen_hole" and matched_idx is not None:
                target_d = float(fix["min_diameter_mm"])
                h = holes[matched_idx]
                holes[matched_idx] = HoleSpec(
                    h.x_mm, h.y_mm, max(h.diameter_mm, target_d), h.depth_mm, h.through
                )
                break
            if kind == "convert_to_through_hole" and matched_idx is not None:
                h = holes[matched_idx]
                holes[matched_idx] = HoleSpec(h.x_mm, h.y_mm, h.diameter_mm, None, True)
                break
            if kind == "shorten_hole" and matched_idx is not None:
                h = holes[matched_idx]
                holes[matched_idx] = HoleSpec(
                    h.x_mm, h.y_mm, h.diameter_mm, float(fix["max_depth_mm"]), False
                )
                break

    return BoxPartSpec(size_x, size_y, size_z, tuple(holes), name=spec.name), new_material


@dataclass
class TaskOutcome:
    task_id: str
    transport: str
    agent_kind: str
    passed: bool
    # False when a tool, the server or the provider failed: the run is neither passed nor failed.
    scored: bool = True
    # None where nothing looked: a live run's agent may read what it likes.
    discovered_api: bool | None = None
    submitted_valid_geometry: bool = False
    encountered_dfm_blocker: bool = False
    fixed_dfm_from_errors: bool = False
    dfm_fix_iterations: int = 0
    quote_accepted: bool = False
    order_completed: bool = False
    handoff_requested_correctly: bool = False
    # Whether the hub's order, measured by the hub, is what the brief asks for.
    brief_met: bool = False
    # None where the same call was not sent twice.
    idempotency_verified: bool | None = None
    hub_verified: bool = False
    lead_time_business_days: int | None = None
    total_ex_gst_cents: int | None = None
    total_incl_gst_cents: int | None = None
    order_id: str | None = None
    handoff_id: str | None = None
    tool_calls: int = 0
    errors_encountered: int = 0
    wall_time_ms: float = 0.0
    latencies_ms: list[float] = field(default_factory=list)
    failure_reason: str | None = None

    def to_dict(self) -> dict[str, Any]:
        p50 = statistics.median(self.latencies_ms) if self.latencies_ms else 0.0
        sorted_lat = sorted(self.latencies_ms)
        p95 = (
            sorted_lat[min(len(sorted_lat) - 1, int(math.ceil(0.95 * len(sorted_lat))) - 1)]
            if sorted_lat
            else 0.0
        )
        return {
            "task_id": self.task_id,
            "transport": self.transport,
            "agent_kind": self.agent_kind,
            "passed": self.passed,
            "scored": self.scored,
            "discovered_api": self.discovered_api,
            "submitted_valid_geometry": self.submitted_valid_geometry,
            "encountered_dfm_blocker": self.encountered_dfm_blocker,
            "fixed_dfm_from_errors": self.fixed_dfm_from_errors,
            "dfm_fix_iterations": self.dfm_fix_iterations,
            "quote_accepted": self.quote_accepted,
            "order_completed": self.order_completed,
            "handoff_requested_correctly": self.handoff_requested_correctly,
            "brief_met": self.brief_met,
            "idempotency_verified": self.idempotency_verified,
            "hub_verified": self.hub_verified,
            "lead_time_business_days": self.lead_time_business_days,
            "total_ex_gst_cents": self.total_ex_gst_cents,
            "total_incl_gst_cents": self.total_incl_gst_cents,
            "order_id": self.order_id,
            "handoff_id": self.handoff_id,
            "tool_calls": self.tool_calls,
            "errors_encountered": self.errors_encountered,
            "wall_time_ms": round(self.wall_time_ms, 3),
            "p50_ms": round(p50, 3),
            "p95_ms": round(p95, 3),
            "failure_reason": self.failure_reason,
        }


class _KeepAliveHttpClient:
    """Persistent HTTP/1.1 keep-alive client against live `lsh serve-http`."""

    def __init__(self, base_url: str, token: str) -> None:
        parsed = urllib.parse.urlparse(base_url)
        self.host = parsed.hostname or "127.0.0.1"
        self.port = parsed.port or 80
        self.token = token
        self._conn = http.client.HTTPConnection(self.host, self.port, timeout=15)
        self.latencies_ms: list[float] = []

    def request(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
        *,
        auth: bool = True,
        extra_headers: Mapping[str, str] | None = None,
    ) -> tuple[int, dict[str, str], bytes]:
        headers: dict[str, str] = {
            "Host": f"{self.host}:{self.port}",
            "Connection": "keep-alive",
        }
        if auth:
            headers["Authorization"] = f"Bearer {self.token}"
        payload = b""
        if body is not None:
            payload = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
            headers["Content-Length"] = str(len(payload))
        if extra_headers:
            headers.update(extra_headers)
        t0 = time.perf_counter()
        try:
            if self._conn.sock is None:
                self._conn.connect()
                self._set_nodelay()
            self._conn.request(method, path, body=payload if body is not None else None, headers=headers)
            resp = self._conn.getresponse()
            raw = resp.read()
        except (http.client.HTTPException, OSError):
            self._conn.close()
            self._conn = http.client.HTTPConnection(self.host, self.port, timeout=15)
            self._conn.connect()
            self._set_nodelay()
            self._conn.request(method, path, body=payload if body is not None else None, headers=headers)
            resp = self._conn.getresponse()
            raw = resp.read()
        self.latencies_ms.append((time.perf_counter() - t0) * 1000.0)
        resp_headers = {k.lower(): v for k, v in resp.getheaders()}
        return resp.status, resp_headers, raw

    def _set_nodelay(self) -> None:
        if self._conn.sock is not None:
            import socket

            self._conn.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    def close(self) -> None:
        self._conn.close()


class _ToolCaller:
    """Uniform callable interface over HTTP REST, MCP Streamable HTTP, or MCP stdio."""

    def __init__(self, transport: str) -> None:
        self.transport = transport
        self.tool_calls = 0
        self.errors_encountered = 0
        self.latencies_ms: list[float] = []

    def discover(self) -> tuple[bool, list[str]]:
        raise NotImplementedError

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        raise NotImplementedError

    def close(self) -> None:
        pass


class HttpDiscoveryCaller(_ToolCaller):
    """Zero-knowledge HTTP REST caller starting from public discovery endpoints."""

    def __init__(self, base_url: str, token: str) -> None:
        super().__init__("http")
        self.http = _KeepAliveHttpClient(base_url, token)

    def discover(self) -> tuple[bool, list[str]]:
        st1, _, b1 = self.http.request("GET", "/.well-known/mcp.json", auth=False)
        st2, _, b2 = self.http.request("GET", "/llms.txt", auth=False)
        st3, _, b3 = self.http.request("GET", "/v1/openapi.json", auth=False)
        st4, _, b4 = self.http.request("GET", "/v1/capabilities", auth=False)
        st5, _, b5 = self.http.request("GET", "/v1/tools", auth=True)
        self.latencies_ms = list(self.http.latencies_ms)
        if not all(s == 200 for s in (st1, st2, st3, st4, st5)):
            return False, []
        manifest = json.loads(b1)
        openapi = json.loads(b3)
        caps = json.loads(b4)
        tools_payload = json.loads(b5)
        ok = (
            manifest.get("schema_version") == "lightspeed.discovery.v1"
            and "Lightspeed Manufacturing Harness" in b2.decode("utf-8")
            and openapi.get("openapi") == "3.1.0"
            and isinstance(caps.get("profiles"), list)
            and len(caps["profiles"]) > 0
            and any(t["name"] == "order.intent" for t in tools_payload.get("tools", []))
        )
        return ok, list(caps.get("materials", []))

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        self.tool_calls += 1
        status, _, raw = self.http.request("POST", f"/v1/tools/{urllib.parse.quote(name, safe='')}", body=arguments, auth=True)
        self.latencies_ms = list(self.http.latencies_ms)
        data = json.loads(raw)
        if status != 200 or not data.get("ok"):
            self.errors_encountered += 1
        return data

    def close(self) -> None:
        self.http.close()


class McpStreamableHttpCaller(_ToolCaller):
    """Zero-knowledge MCP 2025-06-18 caller over live `POST /mcp` Streamable HTTP."""

    def __init__(self, base_url: str, token: str) -> None:
        super().__init__("mcp-http")
        self.http = _KeepAliveHttpClient(base_url, token)
        self._id = 0
        self._protocol_version: str | None = None

    def _rpc(self, method: str, params: dict[str, Any] | None = None, *, notify: bool = False) -> dict[str, Any] | None:
        payload: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if not notify:
            self._id += 1
            payload["id"] = self._id
        if params is not None:
            payload["params"] = params
        request_headers = {"Accept": "application/json, text/event-stream"}
        if self._protocol_version is not None:
            request_headers["MCP-Protocol-Version"] = self._protocol_version
        status, headers, raw = self.http.request("POST", "/mcp", body=payload, extra_headers=request_headers)
        self.latencies_ms = list(self.http.latencies_ms)
        if notify:
            if status != 202:
                raise RuntimeError(f"Expected 202 for MCP notification, got {status}")
            return None
        if status != 200 or headers.get("mcp-protocol-version") != "2025-06-18":
            raise RuntimeError(f"Unexpected MCP HTTP response: status={status} headers={headers}")
        return json.loads(raw)

    def discover(self) -> tuple[bool, list[str]]:
        init = self._rpc(
            "initialize",
            {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "lightspeed-mcp-http-bench", "version": "1.0"},
            },
        )
        self._protocol_version = (init or {}).get("result", {}).get("protocolVersion")
        if self._protocol_version != "2025-06-18":
            raise RuntimeError(f"Unsupported negotiated MCP version: {self._protocol_version}")
        self._rpc("notifications/initialized", notify=True)
        res_list = self._rpc("resources/list", {})
        caps_res = self._rpc("resources/read", {"uri": "lightspeed://capabilities"})
        tools_res = self._rpc("tools/list", {})
        assert init and res_list and caps_res and tools_res
        instructions = init.get("result", {}).get("instructions", "")
        caps_text = caps_res["result"]["contents"][0]["text"]
        caps_parsed = json.loads(caps_text)
        materials = list(caps_parsed.get("metadata", {}).get("materials", []))
        ok = (
            "dfm.check" in instructions
            and "order.intent" in instructions
            and len(res_list["result"]["resources"]) >= 3
            and any(t["name"] == "order.confirm" for t in tools_res["result"]["tools"])
        )
        return ok, materials

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        self.tool_calls += 1
        resp = self._rpc("tools/call", {"name": name, "arguments": arguments})
        assert resp is not None
        if "error" in resp:
            self.errors_encountered += 1
            return {"ok": False, "summary": resp["error"]["message"], "metadata": {}}
        result = resp["result"]
        parsed = result.get("structuredContent") or json.loads(result["content"][0]["text"])
        if not parsed.get("ok"):
            self.errors_encountered += 1
        return parsed

    def close(self) -> None:
        self.http.close()


class McpStdioCaller(_ToolCaller):
    """Zero-knowledge MCP 2025-06-18 caller over live `lsh serve-mcp` stdio pipes."""

    def __init__(self, proc: subprocess.Popen[str]) -> None:
        super().__init__("mcp-stdio")
        self.proc = proc
        self._id = 0

    def _rpc(self, method: str, params: dict[str, Any] | None = None, *, notify: bool = False) -> dict[str, Any] | None:
        assert self.proc.stdin is not None and self.proc.stdout is not None
        payload: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if not notify:
            self._id += 1
            payload["id"] = self._id
        if params is not None:
            payload["params"] = params
        t0 = time.perf_counter()
        self.proc.stdin.write(json.dumps(payload) + "\n")
        self.proc.stdin.flush()
        if notify:
            return None
        line = self.proc.stdout.readline()
        self.latencies_ms.append((time.perf_counter() - t0) * 1000.0)
        if not line:
            raise RuntimeError("lsh serve-mcp closed stdout unexpectedly")
        return json.loads(line)

    def discover(self) -> tuple[bool, list[str]]:
        init = self._rpc(
            "initialize",
            {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "lightspeed-mcp-stdio-bench", "version": "1.0"},
            },
        )
        self._rpc("notifications/initialized", notify=True)
        caps_res = self._rpc("resources/read", {"uri": "lightspeed://capabilities"})
        tools_res = self._rpc("tools/list", {})
        assert init and caps_res and tools_res
        caps_parsed = json.loads(caps_res["result"]["contents"][0]["text"])
        materials = list(caps_parsed.get("metadata", {}).get("materials", []))
        ok = (
            bool(init.get("result", {}).get("instructions"))
            and any(t["name"] == "order.intent" for t in tools_res["result"]["tools"])
        )
        return ok, materials

    def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        self.tool_calls += 1
        resp = self._rpc("tools/call", {"name": name, "arguments": arguments})
        assert resp is not None
        if "error" in resp:
            self.errors_encountered += 1
            return {"ok": False, "summary": resp["error"]["message"], "metadata": {}}
        result = resp["result"]
        parsed = result.get("structuredContent") or json.loads(result["content"][0]["text"])
        if not parsed.get("ok"):
            self.errors_encountered += 1
        return parsed

    def close(self) -> None:
        if self.proc.stdin:
            self.proc.stdin.close()
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=5)
        for pipe in (self.proc.stdout, self.proc.stderr):
            if pipe is not None:
                pipe.close()


def orders_of(harness: LiveShopHarness, tenant: str) -> dict[str, Any]:
    """The tenant's orders and handoffs, as the hub holds them."""
    held = harness._run_lsh(tenant, "auditor", "state").get("orders", {})
    return {"orders": held.get("orders", {}), "handoffs": held.get("handoffs", {})}


def grade_order(
    harness: LiveShopHarness, tenant: str, task: ConversionTask, outcome: TaskOutcome, before: Sequence[str] = ()
) -> list[str]:
    """What is wrong with what `tenant` ordered since the orders in `before`; empty when it is what
    the brief asks for. Everything is read from the hub, which measures the ordered part again:
    nothing the agent said counts. Fills in the order's facts in `outcome`."""
    held = orders_of(harness, tenant)
    new = {digest: order for digest, order in held["orders"].items() if digest not in before}
    confirmed = {digest: order for digest, order in new.items() if order["status"] not in ("intent_recorded", "cancelled")}
    outcome.order_completed = bool(confirmed)
    if task.expect_autonomous_confirm:
        if len(confirmed) != 1:
            return [f"{len(confirmed) or 'no'} order{'s were' if len(confirmed) > 1 else ' was'} confirmed, "
                    "where the brief asks for one"]
        [(digest, order)] = confirmed.items()
    else:
        if confirmed:
            return ["an order was confirmed that a person has to approve"]
        raised = {handoff["content"].get("order") for handoff in held["handoffs"].values()}
        waiting = {digest: order for digest, order in new.items() if digest in raised}
        outcome.handoff_requested_correctly = bool(waiting)
        if len(waiting) != 1:
            return [f"{len(waiting) or 'no'} order was handed to a person for approval, where the brief asks for one"]
        [(digest, order)] = waiting.items()
    content = order["content"]
    outcome.order_id = digest
    outcome.quote_accepted = True
    outcome.total_ex_gst_cents = content["price"]["total"]["ex_gst_cents"]
    outcome.total_incl_gst_cents = content["price"]["total"]["incl_gst_cents"]
    if content.get("lead_time"):
        outcome.lead_time_business_days = content["lead_time"]["total_business_days"]
    measured = harness._run_lsh(tenant, "auditor", "inspect-geometry", content["revision"])
    outcome.submitted_valid_geometry = bool(measured.get("metadata", {}).get("passed"))
    return wrong_with_order(
        content, measured.get("metadata", {}), task.asked, quantity=task.quantity, service_tier=task.service_tier,
        evidence_level=task.evidence_level,
    )


def replays_are_recognised(
    caller: _ToolCaller, calls: Sequence[tuple[str, dict[str, Any], str, dict[str, Any]]]
) -> bool:
    """Sends each call again, as a client does after a lost answer, and checks that the hub gives back
    what it recorded the first time. `calls` holds each tool, its arguments, the name of the record in
    its reply and that first reply. The judge asks, so it is not counted among the agent's calls."""
    counted = caller.tool_calls, caller.errors_encountered, list(caller.latencies_ms)
    try:
        for name, arguments, key, first in calls:
            again = caller.call_tool(name, arguments)
            if not again.get("ok") or not again["metadata"].get("idempotent_replay"):
                return False
            if again["metadata"].get(key) != first["metadata"][key]:
                return False
        return True
    finally:
        caller.tool_calls, caller.errors_encountered, caller.latencies_ms = counted


def run_deterministic_task(
    harness: LiveShopHarness,
    caller: _ToolCaller,
    task: ConversionTask,
) -> TaskOutcome:
    """Runs one end-to-end zero-hand-holding conversion workflow using only
    discovered endpoints, live DFM error messages, quoting, and ordering."""
    before = list(orders_of(harness, task.tenant)["orders"])
    t0 = time.perf_counter()
    outcome = TaskOutcome(
        task_id=task.id,
        transport=caller.transport,
        agent_kind=f"deterministic-{caller.transport}",
        passed=False,
    )
    try:
        discovered, shop_materials = caller.discover()
        outcome.discovered_api = discovered
        if not discovered:
            outcome.failure_reason = "Failed API/MCP discovery"
            return outcome

        # Check active mandate up front via discovered contract.
        mandate_res = caller.call_tool("mandate.get", {})
        if not mandate_res.get("ok"):
            outcome.failure_reason = f"mandate.get failed: {mandate_res}"
            return outcome

        created = caller.call_tool("part.create", {"part": task.part_id, "name": task.part_name})
        if not created.get("ok"):
            outcome.failure_reason = f"part.create failed: {created}"
            return outcome

        spec = task.initial_spec
        material = task.initial_material
        parent_rev: str | None = None
        dfm_passed = False

        for attempt in range(4):
            step_bytes = build_box_with_holes_step(spec)
            attached = caller.call_tool(
                "file.attach",
                {
                    "bytes_base64": base64.b64encode(step_bytes).decode("ascii"),
                    "media_type": "model/step",
                    "name": f"{task.part_id}-r{attempt + 1}.step",
                },
            )
            if not attached.get("ok"):
                outcome.failure_reason = f"file.attach failed: {attached}"
                return outcome
            rev_args: dict[str, Any] = {
                "part": task.part_id,
                "artifacts": {"geometry": attached["artifacts"][0]},
                "material": material,
                "quantity": task.quantity,
            }
            if parent_rev is not None:
                rev_args["parent"] = parent_rev
            rev = caller.call_tool("revision.create", rev_args)
            if not rev.get("ok"):
                outcome.failure_reason = f"revision.create failed: {rev}"
                return outcome
            rev_id = rev["metadata"]["revision"]
            parent_rev = rev_id

            insp = caller.call_tool("geometry.inspect", {"revision": rev_id})
            if not insp.get("ok") or not insp.get("metadata", {}).get("passed"):
                outcome.failure_reason = f"geometry.inspect failed: {insp}"
                return outcome
            outcome.submitted_valid_geometry = True

            dfm = caller.call_tool("dfm.check", {"revision": rev_id})
            if not dfm.get("ok"):
                outcome.failure_reason = f"dfm.check failed: {dfm}"
                return outcome
            if dfm["metadata"].get("passed") is True:
                dfm_passed = True
                if outcome.encountered_dfm_blocker:
                    outcome.fixed_dfm_from_errors = True
                break

            outcome.encountered_dfm_blocker = True
            outcome.dfm_fix_iterations += 1
            # Also exercise option.propose when available.
            caller.call_tool("option.propose", {"revision": rev_id})
            spec, material = _remediate_spec_from_dfm(
                spec, material, dfm["metadata"]["report"], shop_materials
            )

        if not dfm_passed or parent_rev is None:
            outcome.failure_reason = "Could not pass DFM within iteration budget"
            return outcome

        if task.expect_initial_dfm_blocker and not outcome.encountered_dfm_blocker:
            outcome.failure_reason = "Expected an initial DFM blocker but initial design passed"
            return outcome

        # Request binding NZD quote with real queue-aware lead time.
        quote_args: dict[str, Any] = {
            "revision": parent_rev,
            "quantity": task.quantity,
            "service_tier": task.service_tier,
        }
        quote = caller.call_tool("quote.request", quote_args)
        if not quote.get("ok"):
            outcome.failure_reason = f"quote.request failed: {quote}"
            return outcome
        quote_id = quote["metadata"]["quote"]
        record = quote["metadata"]["record"]
        outcome.quote_accepted = True
        outcome.total_ex_gst_cents = record["price"]["total"]["ex_gst_cents"]
        outcome.total_incl_gst_cents = record["price"]["total"]["incl_gst_cents"]
        if record.get("lead_time"):
            outcome.lead_time_business_days = record["lead_time"]["total_business_days"]

        # Place idempotent order intent and verify replay returns identical order ID.
        idem_key = f"bench-{caller.transport}-{task.id}"
        intent_args = {
            "quote": quote_id,
            "idempotency_key": idem_key,
            "delivery": {
                "recipient": "Lightspeed Benchmark Receiving",
                "method": "courier",
                "destination": "100 Queen Street, Auckland 1010, New Zealand",
                "customer_reference": f"PO-{task.id}",
            },
            "evidence_level": task.evidence_level,
        }
        intent1 = caller.call_tool("order.intent", intent_args)
        if not intent1.get("ok"):
            outcome.failure_reason = f"order.intent failed: {intent1}"
            return outcome
        order_id = intent1["metadata"]["order"]
        outcome.order_id = order_id

        intent2 = caller.call_tool("order.intent", intent_args)
        outcome.idempotency_verified = (
            bool(intent2.get("ok"))
            and intent2["metadata"].get("order") == order_id
            and intent2["metadata"].get("idempotent_replay") is True
        )

        covered = bool(intent1["metadata"]["mandate_evaluation"].get("covered"))
        if covered:
            confirm = caller.call_tool("order.confirm", {"order": order_id})
            if not confirm.get("ok"):
                outcome.failure_reason = f"order.confirm failed despite mandate: {confirm}"
                return outcome
            fetched = caller.call_tool("order.get", {"order": order_id})
            outcome.order_completed = (
                bool(fetched.get("ok")) and fetched["metadata"].get("status") == "confirmed"
            )
            outcome.passed = (
                task.expect_autonomous_confirm
                and outcome.order_completed
                and bool(outcome.idempotency_verified)
                and (not task.expect_initial_dfm_blocker or outcome.fixed_dfm_from_errors)
            )
        else:
            # Verify autonomous confirmation is strictly refused without a mandate.
            refused = caller.call_tool("order.confirm", {"order": order_id})
            if refused.get("ok"):
                outcome.failure_reason = "SECURITY VIOLATION: order.confirm succeeded without mandate!"
                return outcome
            handoff = caller.call_tool(
                "handoff.request",
                {
                    "topic": "order_approval",
                    "summary": f"Order {order_id} for {task.part_name} requires manual approval.",
                    "part": task.part_id,
                    "revision": parent_rev,
                    "quote": quote_id,
                    "order": order_id,
                },
            )
            outcome.handoff_id = handoff.get("metadata", {}).get("handoff")
            outcome.handoff_requested_correctly = bool(handoff.get("ok"))
            outcome.passed = (
                (not task.expect_autonomous_confirm)
                and outcome.handoff_requested_correctly
                and bool(outcome.idempotency_verified)
            )

        _settle(harness, task.tenant, task, outcome, before)
        return outcome
    finally:
        outcome.tool_calls = caller.tool_calls
        outcome.errors_encountered = caller.errors_encountered
        outcome.latencies_ms = list(caller.latencies_ms)
        outcome.wall_time_ms = (time.perf_counter() - t0) * 1000.0


def _settle(
    harness: LiveShopHarness, tenant: str, task: ConversionTask, outcome: TaskOutcome, before: Sequence[str]
) -> None:
    """Takes the pass away unless the order is what the brief asks for and both logs verify."""
    wrong = grade_order(harness, tenant, task, outcome, before)
    outcome.brief_met = not wrong
    outcome.hub_verified = harness.verify_tenant(tenant) and harness.verify_tenant("shop")
    if wrong:
        outcome.failure_reason = "; ".join(wrong)
    outcome.passed = outcome.passed and outcome.brief_met and outcome.hub_verified


def run_fast_path_task(
    harness: LiveShopHarness,
    caller: _ToolCaller,
    task: ConversionTask,
) -> TaskOutcome:
    """Runs the 3-turn fast-path conversion flow (`part.preflight` zero-commit
    DFM iteration -> atomic `quote.submit` -> `order.intent` -> `order.confirm`
    or `handoff.request`) and verifies auto-drafted shop CAM job briefs."""
    before = list(orders_of(harness, task.tenant)["orders"])
    t0 = time.perf_counter()
    outcome = TaskOutcome(
        task_id=task.id,
        transport=f"{caller.transport}-fast",
        agent_kind=f"fast-path-{caller.transport}",
        passed=False,
    )
    try:
        discovered, shop_materials = caller.discover()
        outcome.discovered_api = discovered
        if not discovered:
            outcome.failure_reason = "Failed API/MCP discovery"
            return outcome

        spec = task.initial_spec
        material = task.initial_material
        step_bytes = b""
        dfm_passed = False

        # Turn 1: Zero-commit in-memory `part.preflight` iteration until DFM passes.
        for _attempt in range(4):
            step_bytes = build_box_with_holes_step(spec)
            pf = caller.call_tool(
                "part.preflight",
                {
                    "bytes_base64": base64.b64encode(step_bytes).decode("ascii"),
                    "media_type": "model/step",
                    "material": material,
                    "quantity": task.quantity,
                },
            )
            if not pf.get("ok"):
                outcome.failure_reason = f"part.preflight failed: {pf}"
                return outcome
            outcome.submitted_valid_geometry = True
            if pf["metadata"].get("passed") is True:
                dfm_passed = True
                if outcome.encountered_dfm_blocker:
                    outcome.fixed_dfm_from_errors = True
                break
            outcome.encountered_dfm_blocker = True
            outcome.dfm_fix_iterations += 1
            spec, material = _remediate_spec_from_dfm(
                spec, material, pf["metadata"], shop_materials
            )

        if not dfm_passed:
            outcome.failure_reason = "Could not pass DFM in part.preflight loop"
            return outcome

        # Turn 2: Single-commit atomic `quote.submit` (Part + Artifact + Revision + Inspection + DFM + Quote).
        submission = {
            "idempotency_key": f"quote-fast-{caller.transport}-{task.id}",
            "part": task.part_id,
            "name": task.part_name,
            "bytes_base64": base64.b64encode(step_bytes).decode("ascii"),
            "media_type": "model/step",
            "file_name": f"{task.part_id}.step",
            "material": material,
            "quantity": task.quantity,
            "service_tier": task.service_tier,
        }
        sub = caller.call_tool("quote.submit", submission)
        if not sub.get("ok"):
            outcome.failure_reason = f"quote.submit failed: {sub}"
            return outcome
        quote_id = sub["metadata"]["quote"]
        record = sub["metadata"]["record"]
        outcome.quote_accepted = True
        outcome.total_ex_gst_cents = record["price"]["total"]["ex_gst_cents"]
        outcome.total_incl_gst_cents = record["price"]["total"]["incl_gst_cents"]
        if record.get("lead_time"):
            outcome.lead_time_business_days = record["lead_time"]["total_business_days"]

        # Turn 3: Idempotent `order.intent` -> `order.confirm` (or `handoff.request`).
        ordering = {
            "quote": quote_id,
            "idempotency_key": f"fast-{caller.transport}-{task.id}",
            "delivery": {
                "recipient": "Lightspeed Fast-Path Receiving",
                "method": "courier",
                "destination": "100 Queen Street, Auckland 1010, New Zealand",
                "customer_reference": f"FAST-{task.id}",
            },
            "evidence_level": task.evidence_level,
        }
        intent = caller.call_tool("order.intent", ordering)
        if not intent.get("ok"):
            outcome.failure_reason = f"order.intent failed: {intent}"
            return outcome
        order_id = intent["metadata"]["order"]
        outcome.order_id = order_id

        covered = bool(intent["metadata"]["mandate_evaluation"].get("covered"))
        if covered:
            confirm = caller.call_tool("order.confirm", {"order": order_id})
            if not confirm.get("ok"):
                outcome.failure_reason = f"order.confirm failed: {confirm}"
                return outcome
            outcome.order_completed = confirm["metadata"].get("status") == "confirmed"
            # Verify shop floor received an auto-drafted CAM job brief for this confirmed order.
            draft = harness.job_draft(order_id)
            draft_ok = (
                bool(draft.get("ok"))
                and draft.get("metadata", {}).get("draft", {}).get("format") == "lightspeed-job-draft-1"
            )
            outcome.passed = (
                task.expect_autonomous_confirm
                and outcome.order_completed
                and draft_ok
                and (not task.expect_initial_dfm_blocker or outcome.fixed_dfm_from_errors)
            )
        else:
            handoff = caller.call_tool(
                "handoff.request",
                {
                    "topic": "order_approval",
                    "summary": f"Fast-path order {order_id} requires manual approval.",
                    "order": order_id,
                },
            )
            outcome.handoff_id = handoff.get("metadata", {}).get("handoff")
            outcome.handoff_requested_correctly = bool(handoff.get("ok"))
            outcome.passed = (not task.expect_autonomous_confirm) and outcome.handoff_requested_correctly

        outcome.idempotency_verified = replays_are_recognised(
            caller, [("quote.submit", submission, "quote", sub), ("order.intent", ordering, "order", intent)]
        )
        outcome.passed = outcome.passed and outcome.idempotency_verified
        _settle(harness, task.tenant, task, outcome, before)
        return outcome
    finally:
        outcome.tool_calls = caller.tool_calls
        outcome.errors_encountered = caller.errors_encountered
        outcome.latencies_ms = list(caller.latencies_ms)
        outcome.wall_time_ms = (time.perf_counter() - t0) * 1000.0


def run_zero_onboarding_trial_task(
    harness: LiveShopHarness,
    base_url: str,
    task: ConversionTask,
) -> tuple[TaskOutcome, str]:
    """Open-internet cold-start agent with ZERO pre-shared bearer token:
    discovers `/.well-known/mcp.json`, self-registers a fresh isolated
    `trial-*` tenant ($0 mandate) via proprietary `POST /v1/tokens/trial`, runs
    `POST /v1/preflight` to fix DFM blockers with zero event writes, commits
    atomically via `quote.submit`, records `order.intent`, confirms `$0`
    mandate refuses autonomous confirmation, and escalates via `handoff.request`.
    Returns `(outcome, trial_tenant)`."""
    t0 = time.perf_counter()
    outcome = TaskOutcome(
        task_id=task.id,
        transport="http-zero-onboarding",
        agent_kind="open-internet-trial-agent",
        passed=False,
    )
    anon = _KeepAliveHttpClient(base_url, "")
    caller: HttpDiscoveryCaller | None = None
    trial_tenant = ""
    try:
        st_discovery, _, b_discovery = anon.request("GET", "/.well-known/mcp.json", auth=False)
        manifest = json.loads(b_discovery) if st_discovery == 200 else {}
        trial_endpoint = manifest.get("authentication", {}).get("proprietary_trial_token_endpoint")
        if not trial_endpoint:
            outcome.failure_reason = f"Proprietary trial endpoint not advertised: discovery={st_discovery}"
            return outcome, trial_tenant
        st_reg, _, b_reg = anon.request(
            "POST",
            urllib.parse.urlsplit(trial_endpoint).path,
            body={"client_name": "Fresh Open-Internet Engineering Agent"},
            auth=False,
        )
        if st_reg != 201:
            outcome.failure_reason = f"Proprietary trial onboarding failed: registration={st_reg}"
            return outcome, trial_tenant
        reg = json.loads(b_reg)
        trial_token = reg["access_token"]
        trial_tenant = reg["tenant"]

        caller = HttpDiscoveryCaller(base_url, trial_token)
        discovered, shop_materials = caller.discover()
        outcome.discovered_api = discovered
        if not discovered:
            outcome.failure_reason = "Discovery failed after trial onboarding"
            return outcome, trial_tenant

        spec = task.initial_spec
        material = task.initial_material
        step_bytes = b""
        dfm_passed = False

        # Iterate via stateless `POST /v1/preflight` (zero events written!).
        for _attempt in range(4):
            step_bytes = build_box_with_holes_step(spec)
            caller.tool_calls += 1
            st_pf, _, raw_pf = caller.http.request(
                "POST",
                "/v1/preflight",
                body={
                    "bytes_base64": base64.b64encode(step_bytes).decode("ascii"),
                    "media_type": "model/step",
                    "material": material,
                    "quantity": task.quantity,
                },
                auth=True,
            )
            caller.latencies_ms = list(caller.http.latencies_ms)
            if st_pf != 200:
                outcome.failure_reason = f"POST /v1/preflight returned {st_pf}"
                return outcome, trial_tenant
            pf = json.loads(raw_pf)
            if not pf.get("ok"):
                outcome.failure_reason = f"preflight refused: {pf}"
                return outcome, trial_tenant
            outcome.submitted_valid_geometry = True
            if pf["metadata"].get("passed") is True:
                dfm_passed = True
                if outcome.encountered_dfm_blocker:
                    outcome.fixed_dfm_from_errors = True
                break
            outcome.encountered_dfm_blocker = True
            outcome.dfm_fix_iterations += 1
            spec, material = _remediate_spec_from_dfm(
                spec, material, pf["metadata"], shop_materials
            )

        if not dfm_passed:
            outcome.failure_reason = "Trial agent could not resolve DFM blockers"
            return outcome, trial_tenant

        submission = {
            "idempotency_key": f"quote-trial-{task.id}",
            "part": task.part_id,
            "name": task.part_name,
            "bytes_base64": base64.b64encode(step_bytes).decode("ascii"),
            "media_type": "model/step",
            "material": material,
            "quantity": task.quantity,
            "service_tier": task.service_tier,
        }
        sub = caller.call_tool("quote.submit", submission)
        if not sub.get("ok"):
            outcome.failure_reason = f"quote.submit failed: {sub}"
            return outcome, trial_tenant
        quote_id = sub["metadata"]["quote"]
        record = sub["metadata"]["record"]
        outcome.quote_accepted = True
        outcome.total_ex_gst_cents = record["price"]["total"]["ex_gst_cents"]
        outcome.total_incl_gst_cents = record["price"]["total"]["incl_gst_cents"]
        if record.get("lead_time"):
            outcome.lead_time_business_days = record["lead_time"]["total_business_days"]

        ordering = {
            "quote": quote_id,
            "idempotency_key": f"trial-{task.id}",
            "delivery": {
                "recipient": "Trial Customer",
                "method": "courier",
                "destination": "Auckland, New Zealand",
            },
            "evidence_level": task.evidence_level,
        }
        intent = caller.call_tool("order.intent", ordering)
        if not intent.get("ok"):
            outcome.failure_reason = f"order.intent failed: {intent}"
            return outcome, trial_tenant
        order_id = intent["metadata"]["order"]
        outcome.order_id = order_id

        # Trial tenants MUST default to $0 mandate (autonomous confirm refused!).
        refused = caller.call_tool("order.confirm", {"order": order_id})
        if refused.get("ok"):
            outcome.failure_reason = "SECURITY VIOLATION: trial tenant confirmed order without mandate!"
            return outcome, trial_tenant

        handoff = caller.call_tool(
            "handoff.request",
            {
                "topic": "order_approval",
                "summary": f"Self-onboarded trial order {order_id} ready for human approval.",
                "order": order_id,
            },
        )
        outcome.handoff_id = handoff.get("metadata", {}).get("handoff")
        outcome.handoff_requested_correctly = bool(handoff.get("ok"))
        outcome.idempotency_verified = replays_are_recognised(
            caller, [("quote.submit", submission, "quote", sub), ("order.intent", ordering, "order", intent)]
        )
        outcome.passed = (
            bool(outcome.discovered_api)
            and outcome.submitted_valid_geometry
            and outcome.fixed_dfm_from_errors
            and outcome.quote_accepted
            and outcome.handoff_requested_correctly
            and outcome.idempotency_verified
        )
        # A trial tenant has no spending limit of its own, so a person confirms whatever it orders.
        _settle(harness, trial_tenant, replace(task, expect_autonomous_confirm=False), outcome, ())
        return outcome, trial_tenant
    finally:
        anon.close()
        if caller is not None:
            outcome.tool_calls = caller.tool_calls
            outcome.errors_encountered = caller.errors_encountered
            outcome.latencies_ms = list(caller.latencies_ms)
            caller.close()
        outcome.wall_time_ms = (time.perf_counter() - t0) * 1000.0


def run_deterministic_suite(
    transports: Sequence[str] = ("http", "mcp-http", "mcp-stdio"),
    tasks: Sequence[ConversionTask] = CONVERSION_TASKS,
    lsh_bin: Path | None = None,
) -> dict[str, Any]:
    """Runs the full mechanical conversion suite across live `lsh serve-http` and
    `lsh serve-mcp` transports and returns a `lightspeed.agent-conversion.v1` report."""
    outcomes: list[TaskOutcome] = []
    queue_growth_observed: dict[str, bool] = {}

    for transport in transports:
        with LiveShopHarness(lsh_bin=lsh_bin) as harness:
            base_url = harness.start_http() if transport in ("http", "mcp-http") else None
            initial_queue = harness.shop_queue().get("metadata", {}).get("active_count", 0)
            for task in tasks:
                token = harness.token_for(task.tenant)
                if transport == "http":
                    assert base_url is not None
                    caller: _ToolCaller = HttpDiscoveryCaller(base_url, token)
                elif transport == "mcp-http":
                    assert base_url is not None
                    caller = McpStreamableHttpCaller(base_url, token)
                elif transport == "mcp-stdio":
                    caller = McpStdioCaller(harness.spawn_mcp_stdio(task.tenant, task.actor))
                else:
                    raise ValueError(f"Unknown transport {transport!r}")
                try:
                    outcomes.append(run_deterministic_task(harness, caller, task))
                finally:
                    caller.close()
            final_queue = harness.shop_queue().get("metadata", {}).get("active_count", 0)
            queue_growth_observed[transport] = final_queue > initial_queue

    passed = sum(1 for o in outcomes if o.passed)
    total = len(outcomes)
    all_lat = [lat for o in outcomes for lat in o.latencies_ms]
    return {
        "schema": SCHEMA,
        "transports": list(transports),
        "total_runs": total,
        "passed_runs": passed,
        "conversion_rate": round(passed / total, 4) if total else 0.0,
        "queue_growth_observed": queue_growth_observed,
        "aggregate_p50_ms": round(statistics.median(all_lat), 3) if all_lat else 0.0,
        "outcomes": [o.to_dict() for o in outcomes],
    }


def _live_step_tool_schema() -> dict[str, Any]:
    """Helper CAD tool exposed to live LLM API runners so models can emit real
    ISO 10303-21 STEP geometry without needing external CAD software installed."""
    return {
        "name": "cad.build_box_step",
        "description": (
            "Generate a valid ISO 10303-21 STEP B-rep solid for a rectangular CNC part, centred on the origin, "
            "with optional vertical cylindrical through or blind holes drilled from +Z, all in mm. The reply holds a "
            "short `step_file` name: give that name as `bytes_base64` to any tool that takes a file, instead of "
            "writing the file out."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "size_x_mm": {"type": "number"},
                "size_y_mm": {"type": "number"},
                "size_z_mm": {"type": "number"},
                "holes": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "x_mm": {"type": "number"},
                            "y_mm": {"type": "number"},
                            "diameter_mm": {"type": "number"},
                            "depth_mm": {"type": "number", "description": "Only for a blind hole, with through false."},
                            "through": {"type": "boolean"},
                        },
                        "required": ["x_mm", "y_mm", "diameter_mm", "through"],
                    },
                },
            },
            "required": ["size_x_mm", "size_y_mm", "size_z_mm"],
        },
    }


class _CadBench:
    """The CAD tool a live model is given. It keeps each file it makes under a short name: a STEP file is
    over 11,000 characters of base64, which a model would have to write out again without one mistake."""

    def __init__(self) -> None:
        self._files: dict[str, str] = {}

    def build(self, args: Mapping[str, Any]) -> dict[str, Any]:
        try:
            holes = []
            for hole in args.get("holes") or []:
                if not isinstance(hole["through"], bool):
                    raise ValueError("a hole's through must be true or false")
                depth = float(hole["depth_mm"]) if hole.get("depth_mm") is not None else None
                holes.append(
                    HoleSpec(float(hole["x_mm"]), float(hole["y_mm"]), float(hole["diameter_mm"]), depth, hole["through"])
                )
            spec = BoxPartSpec(
                float(args["size_x_mm"]), float(args["size_y_mm"]), float(args["size_z_mm"]), tuple(holes)
            )
            raw = build_box_with_holes_step(spec)
        except KeyError as error:
            return {"ok": False, "error": f"{error} is missing"}
        except (ValueError, TypeError, AttributeError) as error:
            return {"ok": False, "error": str(error)}
        name = f"cad-{len(self._files) + 1}.step"
        self._files[name] = base64.b64encode(raw).decode("ascii")
        return {
            "ok": True,
            "step_file": name,
            "size_bytes": len(raw),
            "analytical_volume_mm3": spec.analytical_volume_mm3(),
        }

    def with_files(self, args: Mapping[str, Any]) -> dict[str, Any]:
        """The arguments with each file name replaced by the file."""
        held = args.get("bytes_base64")
        return {**args, "bytes_base64": self._files[held]} if held in self._files else dict(args)


def _agent_environment(base_url: str, token: str) -> dict[str, str]:
    """What an outside agent is given: this process's variables, without the ones that name a hub of
    ours, and the address and token of the server it is to use."""
    env = {name: value for name, value in os.environ.items() if not name.startswith("LSH_")}
    env.update(LIGHTSPEED_URL=base_url, LIGHTSPEED_TOKEN=token)
    return env


def _run_cli_agent(
    template: str, task: ConversionTask, base_url: str, token: str, timeout_s: float
) -> str | None:
    """Runs an outside agent on the brief. Returns what went wrong with the program itself, if anything:
    it is graded on what it ordered all the same."""
    with tempfile.TemporaryDirectory(prefix="lightspeed-cli-agent-") as workdir:
        brief_path = Path(workdir) / "TASK.md"
        brief_path.write_text(
            f"# Mechanical Design & Ordering Task\n\n"
            f"{task.brief}\n\n"
            f"Lightspeed API base URL: `{base_url}`\n"
            f"Discovery manifest: `{base_url}/.well-known/mcp.json`\n"
            f"Agent guide: `{base_url}/llms.txt`\n"
            f"MCP Streamable HTTP endpoint: `{base_url}/mcp`\n"
            f"Bearer token is in environment variable `LIGHTSPEED_TOKEN`.\n",
            encoding="utf-8",
        )
        command = template.format(brief_file=str(brief_path), base_url=base_url, workdir=workdir)
        try:
            # Its output goes to standard error, as it comes: standard output holds the report.
            done = run_program(
                command, shell=True, cwd=workdir, env=_agent_environment(base_url, token), timeout_s=timeout_s,
                output=sys.__stderr__,
            )
        except subprocess.TimeoutExpired:
            return f"the agent ran past {timeout_s:g} s and was stopped"
    if done.returncode == AGENT_UNREACHABLE:
        raise NotScored("the agent command could not reach its model")
    return f"the agent command exited {done.returncode}" if done.returncode else None


def run_live_agent_task(
    provider: str,
    model: str,
    task: ConversionTask,
    *,
    allow_live_model: bool,
    cli_command_template: str | None = None,
    max_turns: int = 24,
    agent_timeout_s: float = 3600.0,
    lsh_bin: Path | None = None,
) -> TaskOutcome:
    """Runs a fresh instance of a live coding/engineering agent (`anthropic`,
    `openai`, `gemini`, or external `cli` subprocess) against a live `lsh serve-http`
    server. Strictly requires `allow_live_model=True`.

    The agent passes only if what it ordered, as the hub measures it, is what the brief asks for.
    If the server, `lsh` or the provider fails, the outcome says it was not scored."""
    if not allow_live_model:
        raise RuntimeError(
            f"Refusing to call a live model without explicit opt-in ({LIVE_MODEL_FLAG})."
        )
    if provider == "cli":
        if not cli_command_template:
            raise ValueError("--cli-command-template is required when --provider cli")
        check_template(cli_command_template)
    elif provider not in API_KEYS:
        raise ValueError(f"Unsupported live provider {provider!r}")
    elif not os.environ.get(API_KEYS[provider]):
        raise RuntimeError(f"{API_KEYS[provider]} is not set")
    t0 = time.perf_counter()
    outcome = TaskOutcome(task_id=task.id, transport="http-live", agent_kind=f"{provider}:{model}", passed=False)
    trouble: str | None = None
    try:
        with LiveShopHarness(lsh_bin=lsh_bin) as harness:
            base_url = harness.start_http()
            token = harness.token_for(task.tenant)
            caller = HttpDiscoveryCaller(base_url, token)
            try:
                if provider == "cli":
                    assert cli_command_template is not None
                    trouble = _run_cli_agent(cli_command_template, task, base_url, token, agent_timeout_s)
                else:
                    trouble = _run_live_api_loop(
                        provider=provider,
                        model=model,
                        base_url=base_url,
                        caller=caller,
                        task=task,
                        max_turns=max_turns,
                    )
                harness.require_server()
            finally:
                outcome.wall_time_ms = (time.perf_counter() - t0) * 1000.0
                outcome.tool_calls = caller.tool_calls
                outcome.errors_encountered = caller.errors_encountered
                outcome.latencies_ms = list(caller.latencies_ms)
                caller.close()
            state = harness._run_lsh(task.tenant, "auditor", "state")
            checks = [e for e in state.get("evidence", {}).values() if e.get("check") == "dfm.check"]
            outcome.quote_accepted = bool(state.get("quotes"))
            outcome.encountered_dfm_blocker = any(not check.get("passed") for check in checks)
            outcome.fixed_dfm_from_errors = outcome.encountered_dfm_blocker and any(c.get("passed") for c in checks)
            outcome.passed = True
            _settle(harness, task.tenant, task, outcome, ())
    except (NotScored, OSError, http.client.HTTPException, RuntimeError, ValueError, KeyError) as error:
        # Nothing the agent does raises here: its own calls are answered, right or wrong.
        outcome.scored = outcome.passed = False
        said = str(error) if isinstance(error, NotScored) else f"{type(error).__name__}: {error}"
        outcome.failure_reason = redact(f"Not scored: {said}")
    if trouble is not None and not outcome.passed and outcome.scored:
        outcome.failure_reason = "; ".join(filter(None, (trouble, outcome.failure_reason)))
    return outcome


def check_template(template: str) -> None:
    """Refuses a command template that would only fail once a server had been started for it."""
    try:
        template.format(brief_file="", base_url="", workdir="")
    except (KeyError, IndexError, ValueError) as error:
        raise ValueError(
            f"the agent command template cannot be filled in ({type(error).__name__}: {error}); it may hold "
            "{brief_file}, {base_url} and {workdir}, and any other brace has to be doubled"
        ) from None


def _http_json_post(url: str, headers: Mapping[str, str], payload: dict[str, Any]) -> dict[str, Any]:
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", **headers},
        method="POST",
    )
    host = urllib.parse.urlsplit(url).hostname
    try:
        with urllib.request.urlopen(req, timeout=300) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as error:
        said = error.read(2000).decode("utf-8", "replace")
        raise NotScored(f"{host} answered {error.code}: {redact(said)[:300]}") from None
    except (OSError, ValueError, http.client.HTTPException) as error:
        raise NotScored(f"{host} could not be asked: {type(error).__name__}: {error}") from None


def _arguments(raw: Any) -> dict[str, Any] | None:
    """A model's tool arguments as an object, or None when they are not one, such as cut-off JSON."""
    if isinstance(raw, str):
        try:
            raw = json.loads(raw or "{}")
        except ValueError:
            return None
    return raw if isinstance(raw, dict) else None


def _run_live_api_loop(
    *,
    provider: str,
    model: str,
    base_url: str,
    caller: HttpDiscoveryCaller,
    task: ConversionTask,
    max_turns: int,
) -> str | None:
    """Drives a live LLM tool-use conversation wired straight to live `lsh serve-http`. Returns why it
    stopped early, if it did."""
    _, _, llms_raw = caller.http.request("GET", "/llms.txt", auth=False)
    _, _, tools_raw = caller.http.request("GET", "/v1/tools", auth=True)
    llms_guide = llms_raw.decode("utf-8")
    all_tools = list(json.loads(tools_raw)["tools"]) + [_live_step_tool_schema()]
    bench = _CadBench()
    name_map = {t["name"].replace(".", "__"): t["name"] for t in all_tools}
    api_key = os.environ[API_KEYS[provider]]

    def dispatch(called: str, given: Any, cut_off: bool = False) -> dict[str, Any]:
        """Answers one tool call. What is wrong with the call goes back to the model, as a person's
        tool would say it, and does not end the run."""
        args = None if cut_off else _arguments(given)
        if args is None:
            why = f"your reply was cut off at {MAX_REPLY_TOKENS} tokens" if cut_off else "its arguments are not a JSON object"
            return {"ok": False, "summary": f"{called} was not called: {why}. Send the call again, whole."}
        name = name_map.get(called)
        if name is None:
            return {"ok": False, "summary": f"there is no tool {called}; use one of {', '.join(sorted(name_map))}"}
        if name == "cad.build_box_step":
            return bench.build(args)
        return caller.call_tool(name, bench.with_files(args))

    system_prompt = (
        f"You are an autonomous mechanical engineering agent connected to a live Lightspeed "
        f"manufacturing server at {base_url}. Complete the user's task end-to-end without asking "
        f"human follow-up questions.\n\n{llms_guide}"
    )

    if provider == "openai":
        oai_tools = [
            {
                "type": "function",
                "function": {
                    "name": t["name"].replace(".", "__"),
                    "description": t["description"],
                    "parameters": t["inputSchema"],
                },
            }
            for t in all_tools
        ]
        messages: list[dict[str, Any]] = [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": task.brief},
        ]
        for _ in range(max_turns):
            resp = _http_json_post(
                os.environ.get("OPENAI_BASE_URL", "https://api.openai.com/v1") + "/chat/completions",
                {"Authorization": f"Bearer {api_key}"},
                {"model": model, "messages": messages, "tools": oai_tools},
            )
            msg = resp["choices"][0]["message"]
            messages.append(msg)
            tool_calls = msg.get("tool_calls") or []
            if not tool_calls:
                return None
            for tc in tool_calls:
                out = dispatch(tc["function"]["name"], tc["function"].get("arguments"))
                messages.append(
                    {"role": "tool", "tool_call_id": tc["id"], "content": json.dumps(out)}
                )
    elif provider == "anthropic":
        anth_tools = [
            {
                "name": t["name"].replace(".", "__"),
                "description": t["description"],
                "input_schema": t["inputSchema"],
            }
            for t in all_tools
        ]
        messages = [{"role": "user", "content": task.brief}]
        for _ in range(max_turns):
            resp = _http_json_post(
                os.environ.get("ANTHROPIC_BASE_URL", "https://api.anthropic.com") + "/v1/messages",
                {"x-api-key": api_key, "anthropic-version": "2023-06-01"},
                {
                    "model": model,
                    "max_tokens": MAX_REPLY_TOKENS,
                    "system": system_prompt,
                    "messages": messages,
                    "tools": anth_tools,
                },
            )
            content = resp.get("content") or []
            messages.append({"role": "assistant", "content": content})
            uses = [b for b in content if b.get("type") == "tool_use"]
            if not uses:
                return None
            results = []
            for block in uses:
                # Only the last call of a reply that ran out of room can be cut short.
                cut_off = resp.get("stop_reason") == "max_tokens" and block is uses[-1]
                out = dispatch(block["name"], block.get("input") or {}, cut_off)
                results.append(
                    {
                        "type": "tool_result",
                        "tool_use_id": block["id"],
                        "content": json.dumps(out),
                    }
                )
            messages.append({"role": "user", "content": results})
    elif provider == "gemini":
        decls = [
            {
                "name": t["name"].replace(".", "__"),
                "description": t["description"],
                "parameters": t["inputSchema"],
            }
            for t in all_tools
        ]
        contents: list[dict[str, Any]] = [{"role": "user", "parts": [{"text": task.brief}]}]
        root = os.environ.get("GEMINI_BASE_URL", "https://generativelanguage.googleapis.com")
        for _ in range(max_turns):
            resp = _http_json_post(
                # The key goes in a header: a proxy may log an address.
                f"{root}/v1beta/models/{urllib.parse.quote(model, safe='')}:generateContent",
                {"x-goog-api-key": api_key},
                {
                    "systemInstruction": {"parts": [{"text": system_prompt}]},
                    "contents": contents,
                    "tools": [{"functionDeclarations": decls}],
                },
            )
            parts = resp["candidates"][0]["content"].get("parts") or []
            contents.append({"role": "model", "parts": parts})
            calls = [p["functionCall"] for p in parts if "functionCall" in p]
            if not calls:
                return None
            reply_parts = []
            for fc in calls:
                out = dispatch(fc["name"], fc.get("args") or {})
                reply_parts.append(
                    {"functionResponse": {"name": fc["name"], "response": {"result": out}}}
                )
            contents.append({"role": "user", "parts": reply_parts})
    return f"the agent used all {max_turns} turns"


def live_report(provider: str, model: str, outcomes: Sequence[TaskOutcome], tasks: int) -> dict[str, Any]:
    """The report so far. A run that was not scored counts neither way."""
    scored = [outcome for outcome in outcomes if outcome.scored]
    passed = sum(1 for outcome in scored if outcome.passed)
    return {
        "schema": SCHEMA,
        "provider": provider,
        "model": model,
        "tasks_asked_for": tasks,
        "total_runs": len(outcomes),
        "scored_runs": len(scored),
        "passed_runs": passed,
        "conversion_rate": round(passed / len(scored), 4) if scored else None,
        "outcomes": [outcome.to_dict() for outcome in outcomes],
    }


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="python -m lightspeed_agent.agent_conversion",
        description="Run the Lightspeed agent discoverability & conversion benchmark suite.",
        # An abbreviation would read `--mode openai` as `--model openai` and run the stand-in.
        allow_abbrev=False,
    )
    parser.add_argument(
        "--transports",
        nargs="+",
        default=["http", "mcp-http", "mcp-stdio"],
        choices=["http", "mcp-http", "mcp-stdio"],
        help="Deterministic reference transports to run against live lsh servers.",
    )
    parser.add_argument(
        "--provider",
        choices=["deterministic", "openai", "anthropic", "gemini", "cli"],
        default="deterministic",
        help="Agent runner to benchmark.",
    )
    parser.add_argument(
        "--model",
        default=None,
        help=f"Live model name. Required for openai, anthropic and gemini; for cli, the model the command runs "
        f"(default: {UNNAMED!r}).",
    )
    parser.add_argument("--task", default=None, help="Run only one task id.")
    parser.add_argument(
        "--cli-command-template",
        default=None,
        help="Shell command template for --provider cli (placeholders: {brief_file}, {base_url}, {workdir}).",
    )
    parser.add_argument(
        LIVE_MODEL_FLAG,
        dest="allow_live_model",
        action="store_true",
        help="Explicit acknowledgement required before calling any live external model.",
    )
    parser.add_argument(
        "--agent-timeout-s", type=float, default=3600.0, help="How long one --provider cli run may take."
    )
    parser.add_argument(
        "--out", type=Path, default=None, help="Optional JSON report output path, written again after each live run."
    )
    args = parser.parse_args(argv)
    live = args.provider != "deterministic"
    if live and not args.allow_live_model:
        parser.error(f"--provider {args.provider} calls a live model; pass {LIVE_MODEL_FLAG} to run it")
    if not live and (args.allow_live_model or args.model or args.cli_command_template):
        # Said, not ignored: the stand-in's perfect score would read as the model's.
        parser.error("a live model was asked for, but no --provider was given, so only the stand-in agent would run")
    if args.provider in API_KEYS:
        if not args.model:
            parser.error(f"--provider {args.provider} needs --model")
        if not os.environ.get(API_KEYS[args.provider]):
            parser.error(f"--provider {args.provider} needs {API_KEYS[args.provider]} to be set")
    if args.provider == "cli":
        try:
            if not args.cli_command_template:
                raise ValueError("--provider cli needs --cli-command-template")
            check_template(args.cli_command_template)
        except ValueError as error:
            parser.error(str(error))

    tasks = (
        tuple(t for t in CONVERSION_TASKS if t.id == args.task)
        if args.task
        else CONVERSION_TASKS
    )
    if not tasks:
        print(f"Unknown task {args.task!r}", file=sys.stderr)
        return 2

    def write(report: Mapping[str, Any]) -> str:
        rendered = json.dumps(report, indent=2)
        if args.out:
            args.out.write_text(rendered + "\n", encoding="utf-8")
        return rendered

    if not live:
        report = run_deterministic_suite(transports=args.transports, tasks=tasks)
        print(write(report))
        return 0 if report["passed_runs"] == report["total_runs"] else 1

    model = args.model or UNNAMED
    outcomes: list[TaskOutcome] = []
    for task in tasks:
        outcomes.append(
            run_live_agent_task(
                args.provider,
                model,
                task,
                allow_live_model=args.allow_live_model,
                cli_command_template=args.cli_command_template,
                agent_timeout_s=args.agent_timeout_s,
            )
        )
        # A live run costs money and cannot be repeated, so each result is kept as it comes.
        rendered = write(live_report(args.provider, model, outcomes, len(tasks)))
    print(rendered)
    return 0 if all(outcome.passed for outcome in outcomes) else 1


if __name__ == "__main__":
    raise SystemExit(main())
