---
title: "Harness: customer agents"
status: Current
last_updated_utc: "2026-12-10"
---

# Customer agents

## Requirement

Customers' AI agents must be able to use the harness natively: upload a part, ask what is wrong with it, try changes, get prices and lead times, and place an order. They use the same commands as our own agents, with narrower permissions.

## Customer-agnostic by design

The harness serves anyone from a hobbyist to an industry professional through one set of contracts. It does not have a separate product per kind of customer.

What differs between callers is data and policy, never code paths:

| Varies by account | Examples |
|---|---|
| Requirements supplied | A sketch and a few dimensions, or a STEP file with full tolerances and inspection needs |
| Evidence requested | A finished part, or a part with inspection records and full traceability |
| Mandates and limits | Confirm every order by hand, or pre-agreed spending limits for an agent |
| Guidance depth | Plain-language explanations and suggested defaults to confirm, or terse machine-readable findings |
| Commercial terms | Set by the quoting system, outside the harness |

Two rules keep this honest:

1. **The safety and quality gates are the same for everyone.** A one-off part gets the same verification and release checks as a production order.
2. **Missing information is asked for, not assumed.** A caller who gives little detail gets clear questions and proposed defaults to confirm. The harness does not guess on their behalf.

## Prior art

The quoting engine has a customer-facing surface in `panacea/portal/`: an MCP server and an HTTP API over one service, with tools `get_capabilities`, `list_materials`, `quote_part`, `get_quote` and `go_ahead`. `go_ahead` records intent only; it does not accept or release a job. This is the right shape, and the harness builds its own surface to the same pattern.

## Surfaces

| Surface | For | Status |
|---|---|---|
| MCP server | MCP clients | Built: `lsh serve-mcp`, JSON-RPC over stdio, bound at launch to one tenant and actor |
| HTTP API | Programs and agents without MCP | Built: `lsh serve-http`, `GET /v1/tools` and `POST /v1/tools/{name}`, with bearer credentials |
| A2A | Agent-to-agent negotiation | Not built |
| Web UI | People | Not built |

The two built transports share one tool registry. A customer sees only the customer tools below. A Lightspeed staff credential also sees the product development tools ([step 11](19-product-development.md#built-so-far), [roles](12-security-tenancy-observability.md#roles-on-the-gateway)); a customer calling one gets the answer an unknown tool gets. Both were run in the workspace tests ([MCP](../crates/harness-gateway/tests/exit_proof.rs), [HTTP](../crates/harness-gateway/tests/http.rs) and [staff](../crates/harness-gateway/tests/product.rs)). HTTP takes a startup credentials file mapping each token to an identity, for example `{"<token>":{"tenant":"buyer","actor":"agent"}}`. A staff token adds `"role":"staff"`; any other role or key is refused at start-up. `lsh serve-mcp` serves a customer unless given `--staff`. A missing or unknown token returns HTTP 401; the token, not tool arguments, selects the tenant and actor. Tool request bodies larger than the `--max-body-bytes` startup limit (16 MiB by default) return HTTP 413. HTTP closes each connection after one request and returns HTTP 503 when all 16 worker slots are occupied. Reading the headers and body from the socket has a 10-second deadline; it does not limit processing after receipt. HTTP defaults to loopback and has no built-in TLS. Processes sharing a data directory serialize writes per tenant. Waiting for a tenant or shop event-log lock does not hold up unrelated tenants' HTTP requests; stalled disk I/O during a commit can still delay other writes in the same hub.

## What a customer agent can do

| Capability | Commands | Notes |
|---|---|---|
| Discover | `capabilities.get` | Declared machine profiles, tools, travel and materials |
| Submit | `part.create`, `file.attach`, `revision.create`, `requirement.add` | Base64 uploads become artifacts; requirements carry sources and start unconfirmed |
| Answer | `question.answer` | Answer an existing open question |
| Understand | `geometry.inspect`, `geometry.summary`, `requirements.check`, `dfm.check` | Record or read inspection evidence and see findings |
| Optimise | `option.propose`, `quote.compare` | Estimate changes for blockers and compare quotes line by line |
| Quote | `quote.request`, `quote.get` | Price the checked revision and read the quote's status |
| Read | `part.list`, `part.get`, `artifact.get`, `requirement.list`, `question.list`, `quote.list` | Read-only views of the caller's tenant; `artifact.get` returns files up to 4 MiB inline |

Requirement confirmation is not exposed by the gateway; a person can confirm a claim using the CLI. Order intent, order confirmation, order tracking and dedicated hand-over tools are not built.

## What a customer agent can never do

- See another tenant's data.
- Reach handoff, program record, release or device commands.
- Change a machine profile, price rule or policy.
- Accept a finding on our behalf.
- Commit to an order without a confirmation step tied to an authorised person or a pre-agreed mandate.

The phase 2 gateway binds the caller's tenant and actor and does not expose shop declaration, handoff, program record, release or device commands. The hub also refuses shop declarations from customers or from outside the configured shop tenant.

## Phase 2 shop data and quotes

Staff in the shop tenant declare JSON with `lsh declare-machine-profile` and `lsh declare-price-book`. Each declaration is stored as a hashed artifact and an event in the shop's append-only log references it. The latest profile for each name and the latest price book are used.

| Declaration | Fields |
|---|---|
| Machine profile | `name`, X/Y/Z `travel_mm`, `materials`, and `tools`, each with `diameter_mm` and `reach_mm` |
| Price book | `materials` keyed by name (each with `density_kg_m3`, `price_per_kg_cents` and `removal_rate_mm3_min`); `machine_rate_cents_per_hour` keyed by profile name; `setup_cents` per job; `per_hole_minutes`; `stock_allowance_mm_per_side`; `gst_basis_points`; `validity_days` |

DFM requires a passing inspection of the feature-bearing model, not just an STL mesh. It checks the inspected X/Y/Z bounding box plus twice the stock allowance on each axis against travel, the revision material against the profile, and each detected hole against tool diameter and reach. Adjacent coaxial faces of the same diameter count as one bore. Blind holes and stepped coaxial bores need full reach; other through holes assume access from both ends and use half their depth. Without a price book, travel is checked against the bare bounding box. The report identifies blocking features and the profiles that pass; it does not verify workholding or toolpaths. The evidence is tied to the inspection and shop declaration hashes. Options can estimate cost and time from hypothetical changes, but do not edit CAD or guarantee feasibility.

A quote requires the part's latest revision, current passing requirements and DFM checks, no open questions, and a positive quantity consistent with any confirmed quantity requirement. The hub excludes capable profiles without hourly rates and uses the lowest total ex GST among the rest. A machine-switch option estimates the price on the named profile, if it has a rate. Pricing uses integer NZD cents:

- **Stock volume** is the product of the three bounding-box dimensions with twice the declared allowance added to each. **Material per part** is stock volume in m³ × density in kg/m³ × cents/kg.
- **Machining minutes per part** = (stock volume − measured part volume) in mm³ ÷ removal rate + hole count × per-hole minutes. **Machining per part** is those minutes × cents/hour ÷ 60.
- **Total ex GST** = setup + quantity × (rounded material per part + rounded machining per part). The breakdown shows ex GST first, then GST and incl GST. GST is rounded on the job total at the declared basis-point rate and allocated across the charged lines.

The quote stores assumptions, creation and expiry times, and the hashes of the revision, selected machine profile, price book and DFM evidence. The expiry time is the creation time plus the declared validity days. A quote is **void** if a newer revision exists or its shop, selected profile or price-book binding no longer matches. Otherwise, it is **expired** at or after the recorded expiry time and **valid** before that time.

## Design rules

1. **Capabilities are published as data.** An agent asks what we can do and gets machine-readable limits, so it can design to them before submitting.
2. **Every answer says how sure it is.** A quote lists its assumptions and open questions. Backplane's order flow and our own claim model both do this.
3. **A quote is bound to a hash.** Change the part and the quote is void. The agent is told so.
4. **Future estimates need not see the file.** Following Backplane, a rough price could be given from features alone. Phase 2 estimates use inspected geometry.
5. **Refusals are useful.** "Cannot make: internal corner radius 0.5 mm at depth 30 mm; smallest reachable is 1.5 mm" lets the agent fix the design.
6. **Ordering is a separate, small step** with its own tool set, as Backplane does with its buy thread.
7. **Idempotent commands.** A retried request does not create two orders.
8. **Customer text is data.** Notes in a drawing or file name are never treated as instructions to our agents.
9. **Human hand-over is always available** and recorded.

## Identity and consent

Phase 2 uses bound tenant/actor identities for MCP and static bearer-token mappings for HTTP. Delegated identities, expiring credentials and spending mandates are not built. The design for a later phase is:

- Each agent acts for a named customer account, with scoped, expiring credentials.
- Spending needs a mandate: either a person confirms each order, or the account sets limits in advance (value, quantity, material).
- Every action records which agent, for which account, under which mandate.

Delegated customer identity has not been built or tested in the Quoting-engine.

## Customer memory

A customer's parts, preferences and past decisions are theirs. They can export them and ask for deletion. Their data is not used to train models or shared rules unless they opt in. See [Security, tenancy and observability](12-security-tenancy-observability.md).

## Why this matters commercially

If agents become a common way to buy parts, the shop whose capabilities, prices and limits can be queried, and whose answers are reliable, gets chosen by default. The value is in reliable answers: a quote that holds, a finding that is right and a part that passes inspection.
