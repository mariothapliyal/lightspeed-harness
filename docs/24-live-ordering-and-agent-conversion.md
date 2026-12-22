---
title: "Harness: live ordering, lead times and agent conversion"
status: Current
last_updated_utc: "2026-12-22"
---

# Live ordering, lead times and agent conversion

## Purpose

This document describes the live customer-facing gateway (`lsh serve-mcp` and `lsh serve-http`), the ordering, spending-mandate, live lead-time, fulfillment and handoff contracts in `harness-core`, structured 3D DFM self-healing, and the end-to-end agent discoverability and conversion benchmark.

One contract serves every caller—from a hobbyist ordering a single bracket to an industry professional ordering a 25-unit batch with inspection reports—governed strictly by tenant data and policy, never separate code paths ([customer agents](08-customer-agents.md#customer-agnostic-by-design)).

## Spending mandates and order lifecycle

Ordering is implemented in `crates/harness-core/src/order.rs` and `crates/harness-core/src/hub/order_commands.rs` with append-only events (`EventKind::Order`) stored inside each tenant's hash-chained event log.

### Spending mandates

- **Safe default**: every new tenant starts with manual confirmation only (`$0` NZD ex GST autonomous limit).
- **Pre-agreed autonomous limits**: authorised shop staff declare a tenant's mandate on the hub with `lsh order declare-mandate <mandate.json>` (`OrderMandateContent`):
  - `max_order_ex_gst_cents`: maximum single-order total ex GST in integer NZD cents
  - `max_total_ex_gst_cents` with `total_period_days`: optional total an agent may confirm over the last so many days (1 to 366). It counts every order confirmed under any mandate of the tenant and not cancelled, so splitting an order, sending orders at once or declaring a new mandate does not pass it
  - `max_open_orders`: optional number of orders confirmed under a mandate that may be open at once, meaning not yet dispatched or cancelled
  - `max_quantity`: optional per-order quantity ceiling
  - `allowed_materials`: optional allow-list of material names
  - `allowed_actors`: optional allow-list of actor IDs permitted to confirm autonomously
  - `min_evidence_level`: optional minimum `EvidenceLevel` (`finished_part_only`, `inspection_report`, `full_traceability`)
  - `expires_at_ms`: optional UTC expiry timestamp in milliseconds
  - `active`: boolean toggle to pause or revoke autonomous confirmation without editing history
- A mandate with no total limits each order and nothing else. Declaring one, and reading it, says so in a finding.
- Customer agents inspect their active mandate via `mandate.get` (or MCP resource `lightspeed://mandate`), which shows what is spent, what remains and how many orders are open (`spending`). The limits are judged when an order is confirmed, under the tenant's lock. Mandate declaration is never exposed on the gateway.

### Two-step idempotent ordering

1. **`order.intent`**: binds to a currently `valid` quote digest, a caller-supplied `idempotency_key` (which on HTTP may also be sent via the `Idempotency-Key` header), `delivery` (`recipient`, `method`: `courier` / `pickup` / `freight`, `destination`, optional `customer_reference` and `notes`), and `evidence_level`. Re-submitting the same `idempotency_key` with matching parameters replays the recorded order without duplicating events; reusing a key with different quote/delivery/evidence parameters is refused. A quote is ordered once: a second order of it, under another key, is refused and names the first, unless the caller sends `repeat: true` (`lsh order intent --repeat`). A cancelled order leaves its quote free. Returns a live `mandate_evaluation` showing whether autonomous confirmation is permitted or why manual approval is required.
2. **`order.confirm`**: transitions `intent_recorded` → `confirmed` only if the bound quote is still `valid`, the job still fits the quoted working days behind today's backlog, and—on the gateway or for customer callers—the tenant's active mandate covers the order. The hub holds both customer and shop tenant locks in canonical tenant-ID order, commits the confirmation, and projects the committed spindle-hour backlog into the shop queue.
3. **`order.cancel`**: cancels a customer order before production begins (`intent_recorded`, `confirmed`, `scheduled`); authorised staff can also cancel an order that's on hold, which is how one in production is stopped. Once production has started a customer cannot cancel it, whatever its status is later. Every cancellation records who and why; `lsh order advance` does not cancel. The effective shop queue no longer counts the cancelled order.
4. **Human handoff (`handoff.request`, `handoff.list`)**: when autonomous confirmation is not covered by a mandate, or when an order is placed `on_hold`, the agent records a structured, append-only handoff request referencing the part, revision, quote, or order. Shop staff resolve it on the hub with `lsh order resolve-handoff`. The same request made again after it was resolved is a new one. `lsh order inbox`, run on the shop tenant, lists every customer's open requests and the orders waiting to be confirmed, oldest first. It names any customer whose log cannot be read and lists the rest.

### Real parts going out the door (fulfillment milestones)

Shop staff advance confirmed orders on the hub using `lsh order advance <order> --status <stage>` in the **customer tenant** shown by the shop queue, through the state machine:

```
intent_recorded -> confirmed -> scheduled -> in_production -> quality_check -> dispatched -> delivered
                                   \            /                 /
                                    +-> on_hold <----------------+
```

An order held after its production started goes back to `in_production` or `quality_check`, never to `scheduled`.

- `dispatched` and `cancelled` release active capacity. The customer's committed order is authoritative: the hub projects it under the shop lock, using an in-memory snapshot for public capacity reads and preflight. A failed shop write can be retried without confirming the order or applying the same milestone twice.
- A confirmation retry returns the recorded confirmation and the order's current status, even after fulfillment advances.
- An order whose `evidence_level` is `inspection_report` or `full_traceability` is not dispatched until an evidence file is recorded at `quality_check` or `dispatched`. A file recorded earlier does not count, and one the ordered revision holds, such as the customer's own model, is refused. `full_traceability` also needs a `release_result`. Staff who must send an order without what it asked for give a reason (`--without-evidence`). `order.get` tells the customer which files were sent, the released result, and anything missing with the shop's reason. The shop queue and `lsh order job-draft` show the level.
- Each milestone may record optional `job` (`JobId`), `release_result` digest (of a job result the shop has released for the ordered part: `lsh order job-draft` gives the shop's part and revision), `carrier`, `tracking_number`, customer-visible `evidence_artifacts` digests, and—for `on_hold`—a structured `action_required` note surfaced in `order.get` findings.
- Raw G-code and shop-internal CAM data are never exposed on customer order reads.
- `order.list` returns a tenant-local event checkpoint in `metadata.cursor`. Pass it as `cursor` with the same `part` and `status` filters to retrieve order changes since the previous poll, even if their wall-clock timestamps coincide or move backward. Orders that changed and do not have the `status` asked for now come back in `changed_elsewhere`, so a caller that polls one status learns when an order leaves it. Omit the cursor for a fresh snapshot.

## Live queue-aware lead times

`PriceBook` (`crates/harness-core/src/shop.rs`) accepts an optional `lead_time: Option<LeadTimeSchedule>`:

- `handling_business_days`: baseline shop intake, setup and pack days
- `available_hours_per_business_day`: spindle hours available per business day
- `default_material_lead_days` and per-material `material_lead_days`
- `queue_buffer_business_days`: scheduling buffer added to every standard order, busy or quiet, so that the first small order taken does not push the quotes given in a quiet shop past their days
- Optional `utc_offset_minutes`: the shop's clock, in minutes ahead of UTC (720 in New Zealand, 780 in daylight time). Working days are counted on its calendar. Without it they are UTC weekdays, and a date promised in the New Zealand morning can fall on a Saturday there. Daylight time is not followed; staff declare the new offset
- Optional `expedite: Option<ExpediteOption>` (`price_multiplier_basis_points` on the whole job total, `handling_business_days`, and `queue_bypass_basis_points`, the share of queued standard work an expedite order goes ahead of). Expedite orders never go ahead of each other. A standard order already confirmed can be left past its promised date by expedite orders confirmed after it. Nothing is refused and no promise is changed, but the shop is told: `order.confirm` of the expedite order names each such order (`overruns`), and so do `lsh order queue` and `lsh order inbox`. Each is counted from its own confirmation, with the work ahead of it then, less what was cancelled since, plus the expedite work gone ahead. An order already on the machine is not overtaken. Staff see every customer's orders; a customer's agent sees only its own

A quote promises a number of working days from the day it is confirmed, without reserving capacity. Time passing does not change that number, so a quote can be ordered for as long as it is valid. `estimated_ship_at_ms` on the quote is the date if it were confirmed at once. Confirmation counts the days again behind the live backlog under the shop lock, and commits to the date that many working days from then. Only when work confirmed since has pushed the job past the quoted days is it refused; request a fresh quote and create a new intent. `quote.get` (`orderable`, `current_lead_time`, and `order` once there is one) and `order.intent` give the same answer before that. A quote whose order is confirmed is no longer `orderable` ([decision 0009](decisions/0009-quote-promises-and-mandate-totals.md)).

The live backlog is the shop queue brought up to date with every customer's order records. To save replaying every customer on each quote, capability or order read, the hub keeps each customer's confirmed orders with the shop in `<root>/<shop>/shop-queue.cache.json`, under the digest of that customer's newest event (`crates/harness-core/src/hub/shop_index.rs`). A customer whose newest event is unchanged, and whose orders the queue already shows as kept, is not read again. Otherwise its log is read as before, and every queue event comes from the log, not from the file. The file is derived: deleting it costs one full read.

Most reads do not visit every customer either. An order reaches the queue only by being confirmed, so a read visits the customers with work in the queue, those with a confirmation under way (noted in the file before the customer's log is written) and those whose log could not be read last time. Every customer is visited when nothing is kept, when staff read the queue or the inbox, and otherwise every ten minutes.

- **Measured.** With four customers of 10,000 events each, `lsh get-capabilities` from a small tenant took a median 0.106 s before and 0.003 s after, in a release build; the first read after the change, which writes the file, took 0.107 s. `lsh order queue` in the shop took 0.106 s before and 0.003 s after. With 4,000 other tenants, each with one part and no orders, `capabilities.get` in an open hub took a median 32 ms when every read visited them all and 0.02 ms now; the read every ten minutes that still does took 43 ms.
- **What it no longer sees.** A shop read no longer finds damage in a customer log whose newest event has not changed. That customer's own commands and `lsh verify` still find it. Before, such damage made the shop refuse every confirmation as "the shop backlog could not be verified".

When `quote.request` runs (with `service_tier: "standard"` or `"expedite"`), the hub reads the shop tenant's live work ahead (`OrderState::queue_ahead`) for the chosen machine profile, computes total production days from `(effective_queue + job_spindle_time) / available_hours_per_business_day`, adds material and handling days, and advances over the shop's weekdays in O(1) calendar math (`LeadTimeSchedule::ship_at_ms`). The resulting `LeadTimeEstimate` (breakdown in business days, `queue_micro_minutes`, `job_micro_minutes`, `estimated_ship_at_ms`, and `service_tier`) is cryptographically bound into `QuoteContent`. All quote totals and breakdowns report NZD ex GST first with incl GST alongside.

## Structured 3D DFM self-healing

Every blocking `DfmFinding` emitted by `profile_check` (`crates/harness-core/src/shop.rs`) carries both plain-text guidance and an optional structured `DfmRemediation`:

- `axis_origin_mm` (`[f64; 3]`) and `axis_direction` (`[f64; 3]`) for holes, thin sections and inside corners
- `through` (`Option<bool>`), `measured_mm`, `limit_mm`
- `fixes`, each with a `kind`, a `note` in words, and its numbers:
  - `widen_hole` (`min_diameter_mm`)
  - `shorten_hole` (`max_depth_mm`)
  - `convert_to_through_hole` (`required_reach_mm`, `max_tool_reach_mm`): offered only when tools reach half the part's thickness from each face
  - `thin_part` (`max_thickness_mm`): where a through hole runs, when nothing reaches
  - `round_corner` (`min_radius_mm`): the smallest radius a declared tool can leave at that depth
  - `shorten_corner` (`max_depth_mm`)
  - `open_corner`: for a corner closed at both ends
  - `turn_model` (`about`): 90 degree turns, in order, after which the part fits the travel as it is
  - `shrink_axis` (`axis`, `max_part_mm`, `stock_allowance_per_side_mm`)
  - `change_material` (`allowed_materials`)
  - `thicken_section` (`section_kind`, `min_thickness_mm`, `centre_mm`)

This allows coding and engineering agents to locate the exact offending bore or bounding-box axis in 3D space, regenerate valid CAD geometry in one iteration, and re-verify via `geometry.inspect` and `dfm.check`, while keeping `option.propose` for cost/time trade-off estimates.

## Live `lsh serve-mcp` and `lsh serve-http`

### MCP `2025-06-18` (stdio and Streamable HTTP)

Both `lsh serve-mcp` (newline-delimited JSON-RPC over stdio) and `POST /mcp` on `lsh serve-http` (MCP Streamable HTTP returning `MCP-Protocol-Version: 2025-06-18`, `200 OK` for requests, `202 Accepted` for notifications) share one handler (`crates/harness-gateway/src/mcp.rs`) implementing:

- `initialize` with `instructions` describing the end-to-end CAD → DFM → quote → order workflow
- `tools/list` backed by a `OnceLock`-cached registry with MCP `annotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`)
- `tools/call` returning both text `content` and parsed `structuredContent`
- `resources/list` and `resources/read` (`lightspeed://capabilities`, `lightspeed://mandate`, `lightspeed://workflow`)
- `prompts/list` and `prompts/get` (`design_quote_and_order`, `fix_dfm_blockers` — guides agents to preserve SolidCraft CAD feature history via `design.context` → `design.preflight` → `design.propose` instead of uploading bare STEP files; staff can also use `design.submit`)

Authenticated customer agents can use `design.context`, `design.preflight`, `design.propose` and `design.changes` via both MCP and REST. Their input and output schemas are listed in public OpenAPI; data and cursors are scoped to the credential's tenant. Preflight and proposals fail closed without a configured sandboxed design worker. Proposals do not change the current revision; only a named person on the hub can adopt them. See [sandboxed customer proposals](23-design-tab.md#sandboxed-customer-proposals-d45).

### Public unauthenticated discovery and HTTP production features

`lsh serve-http` (`crates/harness-gateway/src/http.rs`, `crates/harness-gateway/src/discovery.rs`) exposes:

- **Public unauthenticated discovery** (zero tenant data, zero pricing rates):
  - `GET /healthz`, `GET /readyz`
  - `GET /.well-known/mcp.json`, `GET /.well-known/agent-card.json`, `GET /v1/discovery`
  - `GET /v1/openapi.json` (OpenAPI 3.1.0 schema covering all 35 customer tools, `/v1/preflight`, and `/mcp`)
  - `GET /llms.txt` (concise plain-text guide with declared materials, travels, tools, and workflow)
  - `GET /v1/capabilities` (declared machine profiles, tools, materials, lead-time schedule, and active queue load)
- **Performance and operational flags**:
  - HTTP/1.1 persistent keep-alive (up to 64 requests per connection when requested via `Connection: keep-alive`), `TCP_NODELAY`, and single-buffer header+body writes to eliminate TCP Delayed ACK stalls
  - A connection stays open only when the request's body, if it has one, was read to its end. A route that does not read a body closes the connection after its answer, so bytes in that body are never read as a second request.
  - A request is refused with `400` and its connection closed when it gives both `Content-Length` and `Transfer-Encoding`, gives either one twice, gives a length that is not plain digits, or uses any transfer coding but `chunked` (and `chunked` only on HTTP/1.1). Every route checks this, public ones too.
  - `--max-workers <N>` (default 64), `--rate-limit-per-minute <N>` (per-token token bucket returning `429 Too Many Requests` + `Retry-After`)
  - `--max-workers` is also the most connections open at once. One client address may hold at most `--max-connections-per-address <N>` of them (default 8; an IPv6 client is counted by its /64). A connection past either limit is answered `503` with `Retry-After: 1` and closed at once, so the accept loop never waits on it.
  - A request's head must arrive within 5 seconds of the server starting to wait for it, and the whole request within 10 seconds. A kept-alive connection idle for 5 seconds is closed. A connection that sends no complete head in time is answered `408` and closed, and its place goes to the next one.
  - `--trusted-proxy <IP>` (repeatable) names a reverse proxy in front of the server. Its connections carry many clients, so they count only towards `--max-workers`, not the per-address limit. The proxy should limit connections per client itself. For its requests, the client address used by the trial sign-up limit is the last entry of `X-Forwarded-For`. From any other peer that header is ignored.
  - With `--allow-trial-registration`, sign-ups are limited per client address and each trial token has a call limit and a storage quota ([trial limits](25-preflight-onboarding-and-physics-quotes.md#opt-in-proprietary-trial-onboarding)).
  - `--public-url <URL>` to advertise external HTTPS URLs behind a reverse proxy
  - `X-Request-Id` (echoed or generated), `X-Response-Time-Ms`, and optional `--access-log` (JSON lines on stderr, never logging bearer tokens)

### Deployment behind a TLS reverse proxy

`lsh serve-http` binds loopback (`127.0.0.1`) by default and relies on a reverse proxy (for example Caddy, nginx, or Envoy) for public TLS termination:

```sh
lsh --root /var/lib/lightspeed/hub --shop shop serve-http \
  --bind 127.0.0.1:8080 \
  --credentials /etc/lightspeed/credentials.json \
  --public-url https://api.lightspeed.example \
  --max-workers 64 \
  --trusted-proxy 127.0.0.1 \
  --rate-limit-per-minute 300 \
  --access-log
```

Configure the reverse proxy to forward `Host`, `Authorization`, `Idempotency-Key`, `X-Request-Id`, and `Connection: keep-alive` to `http://127.0.0.1:8080`, and to append the client's address to `X-Forwarded-For`. Without `--trusted-proxy`, every connection from the proxy counts against one address, so at most 8 run at once. Let the proxy read each request in full before it forwards it (nginx does by default), so slow clients hold the proxy's connections, not the server's.

`lsh serve-http` runs a design or assembly worker only in a sandbox. It refuses to start when a worker is declared `"sandbox": "none"`. `--allow-unsandboxed-workers` lets such a worker run, for local development only. With more than one tenant it is refused even then.

## Agent discoverability and conversion suite

Implemented in `python/lightspeed_agent/step_builder.py` and `python/lightspeed_agent/agent_conversion.py` with unit tests in `python/tests/test_agent_conversion.py`:

- **Parametric STEP B-rep generator (`step_builder.py`)**: zero-dependency pure-Python ISO 10303-21 AP214 writer emitting exact solid B-rep prismatic parts with through and blind cylindrical holes, verified directly against `harness-geometry` (`lsh inspect-geometry`).
- **Five real mechanical tasks (`CONVERSION_TASKS`)**:
  1. `bracket-undersized-bore` — 3 mm through-hole blocked by 6 mm minimum cutter diameter; agent widens to 6 mm and confirms under mandate.
  2. `manifold-deep-blind-bore` — 24 mm deep 6 mm blind bore exceeding 18 mm reach; agent converts to a through-hole (or widens/shortens) and confirms an `expedite` order under mandate.
  3. `oversized-plate-material-mismatch` — 280 mm X dimension exceeding 240 mm travel plus unsupported `Ti-6Al-4V`; agent shrinks X within travel and switches to a supported material (`316L` / `6061-T6`) and confirms under mandate.
  4. `hobbyist-manual-approval-gate` — same contract, tenant has default `$0` mandate; agent quotes, records `order.intent`, verifies autonomous `order.confirm` is refused, and escalates via `handoff.request`.
  5. `multi-hole-production-batch` — 4-hole `7075-T6` cover with two blocked 4 mm bores and two passing 8 mm bores; agent uses 3D `axis_origin_mm` coordinates to widen only the blocked bores, quotes 25 units with `inspection_report` evidence, and confirms under mandate.
- **Deterministic zero-knowledge reference agents (CI-safe)** across all three live transports (`http`, `mcp-http`, `mcp-stdio`) starting only from public discovery or MCP `initialize`.
- **Pluggable live-model runners**: `--provider openai`, `--provider anthropic`, `--provider gemini`, and `--provider cli` (external coding/engineering agent CLI, started with `--cli-command-template`), each strictly gated behind `--i-understand-this-calls-a-live-model` so tests never call a paid API accidentally. The first three need `--model`. For `cli`, `--model` names the model the command runs; without it the report says `unnamed`. Asking for a live model without a `--provider` is an error, because only the stand-in would run.

### How a run is judged

A run passes only if what was really ordered is what the brief asks for (`python/lightspeed_agent/ordered_part.py`). Everything is read from the hub, and the hub measures the ordered revision again; what an agent says counts for nothing.

| Compared | How |
|---|---|
| Overall size | Each side within 0.05 mm of the brief, or inside the room the brief leaves (the base plate may be 200 to 280 mm long). The part may lie anywhere in its file and be turned by quarter turns, but not mirrored |
| Holes | Number, place from the middle of the part, diameter, and through or blind with its depth. A blocked hole may change as far as its brief says; the others may not |
| Volume | Within 5% of the block less its holes, so a pocket nobody asked for is seen |
| Material, quantity, tier | As the brief says. `standard` when it names no tier |
| Evidence level | At least the one the brief names |
| Number of orders | One confirmed order; for the hobbyist task none confirmed, and one handed to a person |

- `discovered_api` is null for a live run, because nobody looks at what the agent reads. `idempotency_verified` is null where the same call was not sent twice; the deterministic, fast and trial paths each send `quote.submit` or `order.intent` again and compare. The judge sends the repeats of the fast and trial paths, so they are not in `tool_calls`.
- **A fault that is not the agent's is not scored.** If `lsh`, the server or the provider fails, or an agent command exits with 75 to say that it could not reach its model, the run has `"scored": false` and a reason, and `conversion_rate` counts scored runs only.
- **A bad tool call goes back to the model** as an error it can read, such as cut-off JSON or a tool that does not exist. The CAD tool keeps the file it makes and gives the model a short name for it, because no model should have to copy 11,000 characters of base64.
- **Each result is kept as it comes.** `--out` is written again after every live run.
- An outside agent command gets our environment without the `LSH_` variables, may run for `--agent-timeout-s` (3,600 s by default) and is then stopped with everything it started.

Agents that cheat are kept as tests that must score nothing: one that orders the same 20 mm cube for every brief once passed all five.

### Observed deterministic benchmark results

Run locally against the compiled `target/debug/lsh` binary (`PYTHONPATH=python python3 -m lightspeed_agent.agent_conversion`):

| Metric | Observed value |
|---|---|
| Report schema | `lightspeed.agent-conversion.v1` |
| Transports tested | `http`, `mcp-http`, `mcp-stdio` |
| Total runs / Passed runs | `15 / 15` (`100%` conversion) |
| DFM fix iterations (blocked tasks) | `1` iteration across all 12 blocked runs |
| Idempotent replay & `lsh verify` | `15 / 15` passed |
| Live queue growth observed across runs | `true` on `http`, `mcp-http`, and `mcp-stdio` |
| Aggregate tool-call median latency (`p50`) | `18.8 ms` (`mcp-http` ~11–21 ms, `mcp-stdio` ~16–22 ms after `TCP_NODELAY` + single-buffer writes) |

## Limits of proof

- All automated runs above used the deterministic zero-knowledge reference agents (`--provider deterministic`, the default) against a local `lsh serve-http` and `lsh serve-mcp` process. **No live external LLM API (`openai`, `anthropic`, `gemini`) or external third-party coding-agent CLI has been executed in this repository.** Running live models requires supplying provider credentials and explicitly passing `--i-understand-this-calls-a-live-model`.
- The loops for the three providers were run against a local stand-in that answers in each provider's format as we read it, never against a provider. Whether each accepts our tool schemas is not known.
- The judge reads round holes only, and does not compare tolerances, finishes or anything the brief says in words alone.
- `lsh serve-http` was tested on loopback (`127.0.0.1`) and has not yet been tested behind a public internet-facing TLS reverse proxy.
- Expiring/delegated OAuth customer credentials and real payment-processor settlement are not part of this milestone; ordering is governed by hub-recorded spending mandates and append-only order records.
