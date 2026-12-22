---
title: "Harness: customer agents"
status: Current
last_updated_utc: "2026-12-22"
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
| MCP server (stdio) | Local MCP clients and coding agents | Built: `lsh serve-mcp`, MCP `2025-06-18` JSON-RPC over stdio with `instructions`, `resources`, `prompts`, tool `annotations` and `structuredContent`, bound at launch to one tenant and actor |
| HTTP API + MCP Streamable HTTP | Remote agents, MCP HTTP clients and programs | Built: `lsh serve-http`, serving REST (`GET /v1/tools`, `POST /v1/tools/{name}`), MCP Streamable HTTP (`POST /mcp`), and public unauthenticated discovery (`/.well-known/mcp.json`, `/.well-known/agent-card.json`, `/v1/discovery`, `/v1/openapi.json`, `/llms.txt`, `/v1/capabilities`, `/healthz`, `/readyz`) |
| A2A | Agent-to-agent negotiation | Not built |
| Web UI | People | Not built |

The built transports share one `OnceLock`-cached tool registry (`crates/harness-gateway/src/registry.rs`). A customer sees only 35 tools: the 31 below and the four design tools of the [Design tab](23-design-tab.md) (`design.context`, `design.preflight`, `design.propose`, `design.changes`). A Lightspeed staff credential also sees the product development tools ([step 11](19-product-development.md#built-so-far), [roles](12-security-tenancy-observability.md#roles-on-the-gateway)); a customer calling one gets the answer an unknown tool gets. Both were run in the workspace tests ([MCP](../crates/harness-gateway/tests/exit_proof.rs), [HTTP](../crates/harness-gateway/tests/http.rs), [live ordering](../crates/harness-gateway/tests/live_ordering.rs) and [staff](../crates/harness-gateway/tests/product.rs)). HTTP authenticates bearer tokens against an optional startup credentials file (`--credentials`) and/or live append-only hub-backed credentials (`lsh auth issue|revoke|list`) with zero-restart hot reload, and optionally supports opt-in proprietary trial onboarding (`--allow-trial-registration`, `POST /v1/tokens/trial`) minting isolated `$0`-mandate trial tenants ([3-turn preflight, onboarding and physics quotes](25-preflight-onboarding-and-physics-quotes.md)). A staff token adds `"role":"staff"`; any other role or key is refused at start-up. `lsh serve-mcp` serves a customer unless given `--staff`. A missing, expired, revoked, or unknown token on authenticated routes returns HTTP 401; the token, not tool arguments, selects the tenant and actor. Tool request bodies larger than the `--max-body-bytes` startup limit (16 MiB by default) return HTTP 413. HTTP supports HTTP/1.1 keep-alive (up to 64 requests per connection when requested via `Connection: keep-alive`), configurable worker concurrency (`--max-workers`, default 64, returning HTTP 503 when saturated), optional per-token rate limiting (`--rate-limit-per-minute`, returning HTTP 429 with `Retry-After`), `--public-url` for reverse-proxy discovery URLs, `X-Request-Id` / `X-Response-Time-Ms` headers, and optional structured JSON stderr access logs (`--access-log`, never logging tokens). Reading headers has a 5-second deadline and the whole request a 10-second one, one client address may hold at most 8 connections (`--max-connections-per-address`; a `--trusted-proxy` is exempt), and a body left unread closes the connection; HTTP defaults to loopback and terminates TLS at an external reverse proxy ([live ordering and agent conversion](24-live-ordering-and-agent-conversion.md)). Processes sharing a data directory serialize writes per tenant; dual-tenant operations (such as confirming an order into the shop production queue) acquire locks in canonical tenant-ID order to avoid deadlocks.

## What a customer agent can do

| Capability | Commands | Notes |
|---|---|---|
| Discover | `capabilities.get`, `mandate.get` | Declared machine profiles, tools, thin-section limits, travel, materials, lead-time schedule, active shop queue load, and the caller tenant's spending mandate |
| Fast path | `part.preflight`, `quote.submit` | Zero-commit in-memory CAD inspection + 3D DFM remediation + multi-tier price/lead-time preview (`POST /v1/preflight`), followed by single-commit atomic part/revision/evidence/quote submission |
| Submit | `part.create`, `file.attach`, `revision.create`, `requirement.add`, `requirement.withdraw` | Base64 uploads become artifacts; requirements carry sources and start unconfirmed. An agent may take back a requirement nobody has confirmed; staff withdraw a confirmed one (`lsh withdraw-requirement`). The record of it stays |
| Answer | `question.answer` | Answer an existing open question |
| Understand | `geometry.inspect`, `geometry.summary`, `requirements.check`, `dfm.check` | Record or read inspection evidence; `dfm.check` attaches structured 3D `remediation` coordinates and exact fixes (holes + thin walls/floors) to blocking findings |
| Optimise | `option.propose`, `quote.compare` | Estimate changes for blockers and compare quotes line by line |
| Quote | `quote.request`, `quote.get` | Price the checked revision (`standard` or `expedite` tier) with live queue-aware lead times and NZD ex-GST / incl-GST breakdown |
| Order | `order.intent`, `order.confirm`, `order.cancel`, `order.get`, `order.list` | Idempotent ordering intent (also accepts HTTP `Idempotency-Key` header), mandate-governed confirmation, pre-production cancel, fulfillment milestones, tracking, and an opaque change cursor |
| Handoff | `handoff.request`, `handoff.list` | Structured, append-only escalation to shop staff (e.g. when manual order approval is required or an order is `on_hold`) |
| Read | `part.list`, `part.get`, `artifact.get`, `requirement.list`, `question.list`, `quote.list` | Read-only views of the caller's tenant; `artifact.get` returns files up to 4 MiB inline |

Requirement confirmation, spending mandate declarations (`lsh order declare-mandate`), production milestone updates (`lsh order advance`), shop queue and inbox reads (`lsh order queue`, `lsh order inbox`), auto-drafted shop CAM job briefs (`lsh order job-draft`), credential issuance/revocation (`lsh auth`), and handoff resolution (`lsh order resolve-handoff`) are kept off the gateway and run only by authorised staff on the hub.

## What a customer agent can never do

- See another tenant's data.
- Reach CAM, release or device commands (or receive raw G-code on order tracking).
- Change a machine profile, price rule, spending mandate or policy.
- Accept a finding on our behalf.
- Commit to an order without a confirmation step tied to an authorised person or a pre-agreed mandate.

The gateway binds the caller's tenant and actor and does not expose shop declaration, mandate declaration, fulfillment advancement, CAM, release or device commands. The hub also refuses shop declarations from customers or from outside the configured shop tenant.

## Phase 2 shop data and quotes

Staff in the shop tenant declare JSON with `lsh declare-machine-profile` and `lsh declare-price-book`. Each declaration is stored as a hashed artifact and an event in the shop's append-only log references it. The latest profile for each name and the latest price book are used.

| Declaration | Fields |
|---|---|
| Machine profile | `name`, X/Y/Z `travel_mm`, `materials`, `tools` (each with `diameter_mm` and `reach_mm`), plus optional `min_wall_thickness_mm`, `min_floor_thickness_mm`, `max_thin_aspect_ratio`, and `setup_id` |
| Price book | `materials` keyed by name (each with `density_kg_m3`, `price_per_kg_cents` and `removal_rate_mm3_min`); `machine_rate_cents_per_hour` keyed by profile name; `setup_cents` per job; `per_hole_minutes`; `stock_allowance_mm_per_side`; `gst_basis_points`; `validity_days`; optional `lead_time` schedule (`handling_business_days`, `available_hours_per_business_day`, `default_material_lead_days`, `material_lead_days`, `queue_buffer_business_days`, optional `utc_offset_minutes`, optional `expedite` option); optional `physics_pricing` (`finishing_area_mm2_per_min`, `drilling_feed_mm_per_min`, `tool_change_minutes`, `thin_section_finish_factor_bps`) |

DFM requires a passing inspection of the feature-bearing model, not just an STL mesh. It checks the inspected X/Y/Z bounding box plus twice the stock allowance on each axis against travel, the revision material against the profile, each detected hole against tool diameter and reach, and (when configured) thin walls and thin floors against thickness and aspect-ratio limits. Adjacent coaxial faces of the same diameter count as one bore. Blind holes and stepped coaxial bores need full reach; other through holes assume access from both ends and use half their depth. Without a price book, travel is checked against the bare bounding box. Each blocking finding carries both plain-text guidance and a structured `remediation` payload (`axis_origin_mm`, `axis_direction`, `through`, `measured_mm`, `limit_mm`, and concrete `fixes` such as `widen_hole`, `shorten_hole`, `convert_to_through_hole`, `shrink_axis`, `change_material`, or `thicken_section`) so agents can self-heal CAD geometry without human hand-holding. The report identifies blocking features and the profiles that pass; it does not verify workholding or toolpaths. The evidence is tied to the inspection and shop declaration hashes. Options can estimate cost and time from hypothetical changes, but do not edit CAD or guarantee feasibility.

A quote requires the part's latest revision, a current passing DFM check, no open questions, a positive quantity consistent with any confirmed quantity requirement, and—whenever the part has recorded requirements—a current requirements check that nothing blocks. `quote.submit` runs that check itself. Each requirement comes out one of three ways: met, not met, or not checked, when the hub has nothing to compare it with (a thread, a surface finish, a note, an overall length). A quote needs every requirement confirmed and none not met. It names each one that was not checked as not checked and not priced. A diameter must be tied to a hole or boss first, because then the hub can check it. A dimension that is met is met by the model only: the quote names it as drawn inside its tolerance, and says that holding the tolerance is not priced. The shop's drafted job says the same. When a part declares no requirements, the quote records an explicit assumption that standard shop tolerances apply. The hub excludes capable profiles without hourly rates and uses the lowest total ex GST among the rest. A machine-switch option estimates the price on the named profile, if it has a rate. Pricing uses integer NZD cents:

- **Stock volume** is the product of the three bounding-box dimensions with twice the declared allowance added to each. **Material per part** is stock volume in m³ × density in kg/m³ × cents/kg.
- **Machining minutes per part** = (stock volume − measured part volume) in mm³ ÷ removal rate + hole count × per-hole minutes, or (when `physics_pricing` is configured) volumetric roughing + B-rep surface finishing (scaled by `thin_section_finish_factor_bps` when thin walls/floors are present) + depth-integrated axial drilling + one tool change per distinct hole diameter, in place of the per-hole minutes. **Machining per part** is those minutes × cents/hour ÷ 60.
- **Total ex GST** = setup + quantity × (rounded material per part + rounded machining per part), multiplied by the expedite multiplier when `service_tier: "expedite"` is requested. The breakdown shows ex GST first, then GST and incl GST. The multiplier is applied to the job total and shared out over the lines, so the lines add up to it. GST is rounded on the job total at the declared basis-point rate and allocated across the charged lines.
- **Lead time** (when `lead_time` is declared on the price book) is handling business days, plus the material's stock lead days, plus production days, plus the queue buffer. Production is the committed work ahead on the chosen machine and the job's own spindle hours, divided by `available_hours_per_business_day`. A standard order waits for all of it. An expedite order waits for the expedite work ahead and only for the part of the standard work that `queue_bypass_basis_points` does not skip, with no buffer. Working days are weekdays on the shop's clock (`utc_offset_minutes`), or on UTC's when the price book does not state one.

A quote covers at most 1,000,000 parts and at most 2,600 working days (about ten years); more than either is refused, with a pointer to `handoff.request`.

The quote stores assumptions, creation and expiry times, lead-time estimate, and the hashes of the revision, selected machine profile, price book, DFM evidence, and the part's requirements and questions with their answers. The expiry time is the creation time plus the declared validity days. A quote is **void** if a newer revision exists, if a requirement or question of the part was added, confirmed, answered or withdrawn since, if a geometry inspection made since shows that the part's files disagree, or if its shop, selected profile or price-book binding no longer matches; `quote.get` says which. Confirming an order checks this again. Otherwise, it is **expired** at or after the recorded expiry time and **valid** before that time.

## Design rules

1. **Capabilities are published as data.** An agent asks what we can do and gets machine-readable limits, so it can design to them before submitting.
2. **Every answer says how sure it is.** A quote lists its assumptions and open questions. Backplane's order flow and our own claim model both do this.
3. **A quote is bound to a hash.** Change the part and the quote is void. The agent is told so.
4. **Future estimates need not see the file.** Following Backplane, a rough price could be given from features alone. Phase 2 estimates use inspected geometry.
5. **Refusals are useful.** "Inside corner is sharp and is 20 mm deep; round it to a radius of at least 5 mm (a 10 mm tool reaches 30 mm)" lets the agent fix the design.
6. **Ordering is a separate, small step** with its own tool set, as Backplane does with its buy thread.
7. **Idempotent commands.** A retried request does not create two orders.
8. **Customer text is data.** Notes in a drawing or file name are never treated as instructions to our agents.
9. **Human hand-over is always available** and recorded.

## Identity and consent

The gateway supports bound tenant/actor identities for MCP stdio, optional static bearer-token files for HTTP, append-only hub-backed credentials (`lsh auth issue|revoke|list`) with expiry and zero-restart revocation, and opt-in proprietary trial onboarding (`--allow-trial-registration`) for isolated `$0`-mandate trial tenants ([3-turn preflight, onboarding and physics quotes](25-preflight-onboarding-and-physics-quotes.md)). Spending mandates are built ([live ordering and agent conversion](24-live-ordering-and-agent-conversion.md#spending-mandates-and-order-lifecycle)):

- Every new tenant (including self-registered trial tenants) defaults to manual confirmation (`$0` autonomous limit). An agent can still preflight, quote and record `order.intent`, then escalate via `handoff.request` for a person to run `lsh order confirm`.
- Staff can declare a tenant's `OrderMandate` (`lsh order declare-mandate`) bounding each order's value ex GST, and optionally the total over a period, the number of open orders, quantity, allowed materials, allowed actors, minimum evidence level and expiry. A mandate without a total says so. Within that mandate, `order.confirm` commits autonomously and records the mandate hash and actor.
- Interactive human browser OAuth consent screens and payment settlement are not built yet.

Delegated customer identity has not been built or tested in the Quoting-engine.

## Customer memory

A customer's parts, preferences and past decisions are theirs. They can export them and ask for deletion. Their data is not used to train models or shared rules unless they opt in. See [Security, tenancy and observability](12-security-tenancy-observability.md).

## Why this matters commercially

If agents become a common way to buy parts, the shop whose capabilities, prices and limits can be queried, and whose answers are reliable, gets chosen by default. The value is in reliable answers: a quote that holds, a finding that is right and a part that passes inspection.
