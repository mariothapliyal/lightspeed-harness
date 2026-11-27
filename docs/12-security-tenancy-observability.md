---
title: "Harness: security, tenancy and observability"
status: Current
last_updated_utc: "2026-11-27"
---

# Security, tenancy and observability

## What must be protected

- Customers' designs, which are their intellectual property.
- Lightspeed's process knowledge, prices and machine data.
- Machines and people, from unsafe commands.
- Credentials for models, suppliers and devices.

## Tenancy

Every record has a tenant, and the boundary is designed in from the first commit. The quoting engine's store (`panacea/spine/store.py`) is a single database with no tenant boundary, which is one reason the harness owns its own stores.

| Rule | Detail |
|---|---|
| Isolation by default | Every query is scoped to a tenant in the store layer, not left to each caller |
| Lightspeed staff access | By role, logged, and limited to what a job needs |
| No shared model context | One session never holds two tenants' data |
| No cross-tenant learning | Unless the customer opts in |
| Export and deletion | A customer can take their data and have it removed, except records we must keep by law or for a delivered order |

## Threats and controls

| Threat | Control |
|---|---|
| Instructions hidden in a file, drawing or email | Content is data; tools are authorised by caller identity, not by what text says; a checker reviews outputs |
| A customer agent probing for others' data | Tenant scoping at gateway and store; red-team tests |
| Malicious CAD or script input | Parsers and scripted CAD run in sandboxed workers: no network, limited files, time and memory limits |
| Data sent to a model vendor | Routing policy per data class; local models for sensitive work; vendor terms checked |
| Leaked credentials | Secrets held in a vault, passed by reference, removed from logs and model context |
| A compromised worker | Workers have no device access and no store write access except through the hub |
| A compromised adapter | Adapters hold no rules; the release gate and MHS ladder sit above them |
| Supply chain | Dependencies pinned and licence-checked in CI; workers built reproducibly |
| Abuse and cost attacks | Quotas and rate limits per account |
| Tampering with records | Append-only log with hash chaining; artifacts addressed by hash |

## Export controls and sensitive work

Some parts may be subject to export or defence rules. The data model carries a classification on each part so that routing (which models, which staff, which storage) can follow it. What rules apply is a legal question to settle before any such work is taken.

## Observability

Every command writes an event with: caller, tenant, command, input hashes, output hashes, versions, duration, cost and outcome. From this:

| View | Use |
|---|---|
| Trace of a session | See each model call, tool call and result |
| History of a part | Every revision, finding, approval and run |
| Replay | Re-run a job from its manifest and compare |
| Cost | Model and compute spend per part and per verified result |
| Health | Stalls, crashes, stuck loops, gate refusals by cause |
| Quality | Yield, quote accuracy, findings per job class |

Logs keep hashes and identifiers; large or sensitive content stays in the artifact store under its own access rules.

## Audit

Any released program can be traced to its evidence and approvals. Any approval names a person. Any change to a policy, price rule, machine profile or device ladder rung is logged with who and why, which the MHS layer already does for ladder changes.
