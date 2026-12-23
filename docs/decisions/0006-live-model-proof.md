---
title: "0006: Run the harness with a real model, and record what it costs"
status: Proposed
last_updated_utc: "2026-12-22"
---

# 0006: Run the harness with a real model, and record what it costs

**Raised:** 2026-12-22, finding 13 of the December 2026 review.
**Approved:** not yet.

## Decision

Proposed: run the existing agent suites (the product task suite in `python/lightspeed_agent/product_suite.py` and the conversion suite in `python/lightspeed_agent/agent_conversion.py`) with a real model driving the tools, on a schedule, and record each run's pass rate, tool calls, time and model cost, ex GST first with incl GST alongside, in the run ledger. Start with a small fixed budget per run.

## Why

Every proof so far drives the harness with scripted agents. No real model has chosen a tool, read a refusal or recovered from one ([limits of proof](../19-product-development.md#limits-of-proof)). Tool descriptions, refusal wording and next-action hints are written for models, and nothing measures whether they work.

## Considered

- Keep scripted agents only. They prove the contracts, not whether a model can use them.

## Consequences

Both suites now grade what the agent really made or ordered, as the hub measures it, and score nothing when a tool or the provider fails ([how a run is judged](../24-live-ordering-and-agent-conversion.md#how-a-run-is-judged)). Neither reports tokens or cost yet.

It needs an API key stored as a secret, and a spend limit the owner sets. Results go in the run ledger like any other run.
