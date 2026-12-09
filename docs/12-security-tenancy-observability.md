---
title: "Harness: security, tenancy and observability"
status: Current
last_updated_utc: "2026-12-09"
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

## Roles on the gateway

The gateway (`crates/harness-gateway`) runs each call with the tenant, actor and role of its credential. A request cannot choose any of them.

| Role | How it is given | What it can do |
|---|---|---|
| Customer | An HTTP token mapped to `{"tenant", "actor"}`, or `lsh serve-mcp` | The 20 customer tools, 6 of them read-only ([customer agents](08-customer-agents.md#what-a-customer-agent-can-do)). Product commands are refused by the hub |
| Staff | An HTTP token mapped to `{"tenant", "actor", "role": "staff"}`, or `lsh serve-mcp --staff` | The customer tools and the product development tools an agent may use ([step 11's gateway tools](19-product-development.md#built-so-far)) |

A credentials file with any other role, or any other set of keys, is refused at start-up. A customer token does not see the staff tools; calling one gets the answer an unknown tool gets.

What a staff token cannot do:

- Declare the sourcing policy. The policy names the approvers. The first declaration in a tenant is open to any staff actor, so a token that could make it could name itself an approver; after that the hub requires a current approver.
- Make any decision the hub keeps for a named approver: approve an alternate, prefer a catalogue item, confirm or withdraw a requirement, answer an assumption, record a delivery, mark a line received or made, finish a build, confirm an assembly order, choose a study finalist, accept a gate finding, or pass a gate at `pilot` or `production`. Rejecting an offer is also left out.
- Change design autonomy: declare or assign a design class, declare the versions in force, set a level or the ceiling, record a serious finding, or record a suite run. It can read the levels with `autonomy.show`.
- Declare shop machine profiles or price books, or confirm part requirements.

The limit: the hub cannot tell a person from an agent. A staff token whose actor is named in the policy's approvers can pass `concept` and `prototype` gates and record a witnessed demonstration. Do not give a gateway credential an approver's actor name. Tokens do not expire. These were tested in `crates/harness-gateway/tests/product.rs`; nothing was run against a deployed server.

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
