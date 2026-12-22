---
title: "Harness: security, tenancy and observability"
status: Current
last_updated_utc: "2026-12-22"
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
| Unauthenticated (HTTP only) | No bearer token on public discovery routes | `GET /healthz`, `GET /readyz`, `GET /.well-known/mcp.json`, `GET /.well-known/agent-card.json`, `GET /v1/discovery`, `GET /v1/openapi.json`, `GET /llms.txt`, `GET /v1/capabilities`, and (only when `--allow-trial-registration` is enabled) rate-limited proprietary `POST /v1/tokens/trial` minting isolated `$0`-mandate trial tenants. Never exposes tenant data, order records, credentials or shop pricing rates |
| Customer | A static HTTP token, hub-backed customer/trial token (`lsh auth issue` or `/v1/tokens/trial`), or `lsh serve-mcp` | The 30 customer tools, 11 of them read-only ([customer agents](08-customer-agents.md#what-a-customer-agent-can-do)). Product commands, credential administration, and staff-only ordering commands are refused by the hub |
| Staff | A static or hub-backed HTTP token with `"role": "staff"`, or `lsh serve-mcp --staff` | The customer tools and the product development tools an agent may use ([step 11's gateway tools](19-product-development.md#built-so-far)) |

A credentials file with any other role, or any other set of keys, is refused at start-up. Hub-backed credentials persist token hashes and metadata, never raw bearer secrets. Staff-issued credentials use the shop tenant's append-only log; new trial credentials use a separate bounded store. Both support expiry and immediate zero-restart revocation (`lsh auth revoke`), and neither can be issued for the shop tenant itself ([3-turn preflight, onboarding and physics quotes](25-preflight-onboarding-and-physics-quotes.md)). A customer token does not see the staff tools; calling one gets the answer an unknown tool gets.

The trial store keeps its own audit file, `<hub-root>/<shop>/trial-tokens/audit.json`, outside the shop event log. It retains up to 1,000 issuance and revocation entries, each with the action, status, timestamp, token ID, trial tenant, acting identity, and reason. The store durably records a pending entry before changing a credential and marks it committed afterward. On recovery, a pending issuance is committed if its credential was written and aborted otherwise; a pending revocation is completed. Pruning removes aborted entries first, then the oldest committed entries, and never removes a pending entry. The audit contains no bearer secrets or token hashes.

What a staff token cannot do is listed in the [left-out table](19-product-development.md#built-so-far) under step 11's gateway tools: declaring the sourcing policy, every decision the hub keeps for a named approver, and every change to design autonomy. It can read the levels with `autonomy.show`. It also cannot declare shop machine profiles or price books, confirm part requirements, declare customer spending mandates (`order.declare_mandate`), advance shop production milestones (`order.advance`), read the cross-tenant shop queue (`order.queue`), inspect auto-drafted shop CAM job briefs (`order.job_draft`), issue/revoke/list gateway credentials (`auth.issue_token`, `auth.revoke_token`, `auth.list_tokens`), or resolve handoffs (`handoff.resolve`).

The gateway refuses every call by a staff token whose actor is a declared approver ("named-person identities do not act through the gateway with a staff credential"), and the hub refuses it again under the tenant lock, so such a token cannot make those decisions. The refusal covers a staff credential only: a customer credential with an approver's actor name still calls the 30 customer tools, and no product command is reachable that way. Per-token rate limiting (`--rate-limit-per-minute`) and trial registration rate limiting (`--trial-registrations-per-address-per-hour`, with `--trial-registrations-per-minute` as a ceiling on all addresses) return HTTP 429 with `Retry-After`. A trial token has its own call limit and storage quota ([trial limits](25-preflight-onboarding-and-physics-quotes.md#opt-in-proprietary-trial-onboarding)), and optional `--access-log` emits structured JSON access records to stderr without bearer tokens. What the hub cannot tell, a person from an agent, is stated once, in [limits of the gateway](19-product-development.md#limits-of-the-gateway). Static tokens in `--credentials` files do not expire; hub-backed tokens support explicit TTL expiry and instant revocation. These were tested in `crates/harness-gateway/tests/product.rs`, `crates/harness-gateway/tests/live_ordering.rs`, and `crates/harness-cli/tests/order.rs`; nothing was run against an internet-facing deployed TLS proxy.

## Threats and controls

| Threat | Control |
|---|---|
| Instructions hidden in a file, drawing or email | Content is data; tools are authorised by caller identity, not by what text says; a checker reviews outputs |
| A customer agent probing for others' data | Tenant scoping at gateway and store; red-team tests |
| Malicious CAD or script input | Parsers and scripted CAD run in sandboxed workers on macOS and Linux: no network, limited files, a time limit and a file-size and work-area limit; memory is not limited. `lsh serve-http` refuses a worker with no sandbox unless given `--allow-unsandboxed-workers`, which is for local development only ([limits of design submissions](19-product-development.md#limits-of-design-submissions)) |
| Data sent to a model vendor | Routing policy per data class; local models for sensitive work; vendor terms checked |
| Leaked credentials | Secrets held in a vault, passed by reference, removed from logs and model context |
| A compromised worker | Workers have no device access and no store write access except through the hub |
| A compromised adapter | Adapters hold no rules; the release gate and MHS ladder sit above them |
| Supply chain | Dependencies pinned and licence-checked in CI; workers built reproducibly |
| Abuse and cost attacks | Quotas and rate limits per account; on `lsh serve-http`, connection limits in all and per client address, and short deadlines for a request's head ([live ordering](24-live-ordering-and-agent-conversion.md#public-unauthenticated-discovery-and-http-production-features)); trial sign-ups limited per client address, and a call limit and storage quota on each trial token ([trial limits](25-preflight-onboarding-and-physics-quotes.md#opt-in-proprietary-trial-onboarding)) |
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
