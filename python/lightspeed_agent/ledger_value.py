"""Tools for the run ledger value experiment; no human timings are generated here."""

from __future__ import annotations

import argparse
import json
import os
import tempfile
from pathlib import Path
from typing import Any, Sequence

from .hub import Hub, HubError, Refused
from .research import RunnerError


# What the owner set: how much faster people rebuild a failed run, in measured trials.
PRIMARY = "reconstruct_failed_run_s"
SILVER_PERCENT = 20
GOLD_PERCENT = 30


def _concluded_tier(hub: Hub) -> str | None:
    experiment = hub.experiment("ledger-value")
    conclusion = experiment["conclusion"] if experiment is not None else None
    if conclusion is None:
        return None
    candidate = next((arm for arm in conclusion["candidates"] if arm["arm"] == "ledger"), None)
    improvement = candidate.get("improvement_percent") if candidate is not None else None
    if improvement is None:
        raise HubError("the ledger-value conclusion has no recorded improvement percentage for the ledger arm")
    # The hub decides against the rule the experiment was opened with. An experiment opened with a
    # weaker one can be supported and still earn no tier.
    set_rule = conclusion["evidence"] == "measured" and experiment["spec"]["criterion"]["primary"] == PRIMARY
    if candidate["verdict"] != "supported" or not set_rule or improvement < SILVER_PERCENT:
        return "none"
    return "gold" if improvement >= GOLD_PERCENT else "silver"


def measure(hub: Hub, limit: int = 20) -> dict[str, Any]:
    if isinstance(limit, bool) or not isinstance(limit, int) or limit < 1:
        raise ValueError("limit must be a positive integer")
    events = hub.run_measure_events()
    finished = events["finished_runs"][:limit]
    completed = sum(run["outcome"] == "completed" for run in finished)
    approvals = []
    for approval in events["approvals"][:limit]:
        elapsed = approval["decision_at_ms"] - approval["seen_at_ms"]
        approvals.append({**approval, "wait_ms": elapsed if elapsed >= 0 else None})
    return {
        "tier": _concluded_tier(hub),
        "run_completion": {
            "count": len(finished),
            "completed": completed,
            "share": completed / len(finished) if finished else None,
            "runs": finished,
        },
        "approval_wait": {"count": len(approvals), "approvals": approvals},
    }


def seed_failure(hub: Hub) -> dict[str, Any]:
    if hub.root.exists() and (not hub.root.is_dir() or any(hub.root.iterdir())):
        raise RunnerError("seed-failure requires a new or empty --root")
    procedure = hub.register_procedure({
        "name": "reconstruct-failure",
        "parent": None,
        "steps": [{
            "id": "trial", "title": "Run the trial", "expects": ["add_artifact"], "required": True,
        }],
    }).require().metadata["procedure"]
    run, step = "seeded-failure", "trial"
    hub.start_run(run, procedure, {"tools": {"trial-source": "seeded-fixture"}}).require()
    attempt = hub.start_attempt(run, step).require().metadata["attempt"]
    with tempfile.TemporaryDirectory(prefix="lsh-seeded-failure-", dir=hub.scratch()) as folder:
        evidence = Path(folder) / "trial.log"
        evidence.write_text("Seeded trial started; measurement report did not arrive.\n", encoding="utf-8")
        hub.linked(run, step, attempt).add_artifact(evidence, "text/plain").require()
    hub.finish_attempt(run, step, "failed", reason="measurement report did not arrive").require()
    finished = hub.finish_run(run).require()
    return {"run": run, "outcome": finished.metadata["outcome"], "receipt": finished.artifacts[0]}


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_subparsers(dest="action", required=True)
    common = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    common.add_argument("--root", default=os.environ.get("LSH_ROOT"))
    common.add_argument("--tenant", default=os.environ.get("LSH_TENANT"))
    common.add_argument("--actor", default=os.environ.get("LSH_ACTOR"))
    common.add_argument("--lsh", help="the lsh program (default: LSH_BIN or lsh)")
    measures = actions.add_parser("measure", parents=[common], allow_abbrev=False)
    measures.add_argument("--limit", type=int, default=20)
    actions.add_parser("seed-failure", parents=[common], allow_abbrev=False)
    args = parser.parse_args(argv)
    for name in ("root", "tenant", "actor"):
        if not getattr(args, name):
            parser.error(f"--{name} or LSH_{name.upper()} is required")
    hub = Hub(args.root, args.tenant, args.actor, lsh=args.lsh)
    try:
        out = measure(hub, args.limit) if args.action == "measure" else seed_failure(hub)
    except (OSError, ValueError, HubError, RunnerError, Refused) as error:
        print(json.dumps({"error": f"{type(error).__name__}: {error}"}, sort_keys=True))
        return 1
    print(json.dumps(out, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
