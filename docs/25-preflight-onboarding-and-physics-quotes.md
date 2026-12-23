---
title: "Harness: 3-turn preflight, zero-friction onboarding and physics-grounded quotes"
status: Current
last_updated_utc: "2026-12-22"
---

# 3-turn preflight, zero-friction onboarding and physics-grounded quotes

## Purpose

This specification covers three high-impact upgrades built on top of [live ordering and agent conversion](24-live-ordering-and-agent-conversion.md):

1. **3-turn autonomous conversion** via stateless, zero-commit `part.preflight` (`POST /v1/preflight`) and single-commit atomic `quote.submit`.
2. **Zero-friction agent self-onboarding and live credential management** via append-only hub-backed credentials (`lsh auth`), zero-restart hot reload, and opt-in proprietary trial onboarding (`POST /v1/tokens/trial`).
3. **Quote-to-spindle physics and auto-drafted shop CAM jobs** via 3D thin-wall/thin-floor DFM checks, optional physics-based cycle-time pricing (`PhysicsPricingConfig`), and deterministic `lightspeed-job-draft-1` CAM job briefs stored in the shop tenant on `order.confirm` (`lsh order job-draft`).

All three preserve the harness's core invariants: one contract for every caller from hobbyist to industry professional, append-only hash-chained event logs verifiable by `lsh verify`, tenant isolation, NZD pricing shown ex GST first with incl GST alongside, and zero G-code or shop-internal leakage on customer routes.

## 1. 3-turn agent conversion (`part.preflight` and `quote.submit`)

### Problem addressed

The granular Phase 2 workflow (`part.create` → `file.attach` → `revision.create` → `geometry.inspect` → `dfm.check` → `quote.request` → `order.intent` → `order.confirm`) requires 8+ authenticated tool calls before the first quote—and writes permanent artifacts and events for every exploratory CAD revision that fails DFM.

### `part.preflight` (`Command::PreflightPart`, `POST /v1/preflight`)

Implemented in `crates/harness-core/src/hub/shop_commands.rs` (`Hub::plan_preflight_part`) and exposed as both an MCP/REST tool (`part.preflight`, marked `readOnlyHint: true`, `idempotentHint: true`) and a direct HTTP shortcut (`POST /v1/preflight`):

- Runs `harness-geometry` inspection, full DFM checks (holes, travel, material, thin walls and thin floors with 3D `remediation` coordinates), and multi-tier NZD price + live queue-aware lead-time previews (`standard` and `expedite`) **entirely in memory**.
- **Zero-commit, zero-fsync**: writes zero artifacts and zero events to disk (`committed: false`), so an agent can iterate CAD geometry locally without polluting its tenant event log or paying disk fsync latency.
- Returns `passed`, `geometry_valid`, `measurements`, `features`, `thin_sections`, `capable_profiles`, `profiles` (per-profile findings and 3D remediation), and `estimates` (ex GST first with incl GST alongside and live business-day lead times).

### `quote.submit` (`Command::SubmitQuote`)

Supply a tenant-local `idempotency_key` (or the HTTP `Idempotency-Key` header). Retrying the same payload with that key returns the original quote without creating a revision, even if the quote has since become invalid; use `quote.get` for current validity. A different payload with the same key is refused.

Implemented in `crates/harness-core/src/hub/shop_commands.rs` (`Hub::plan_submit_quote`):

- Atomically creates the part (if new), attaches the STEP artifact, creates the next immutable revision (linking to the latest revision as `parent` if the part already exists), or reuses the latest one when the file and material are the same, runs and records geometry inspection and DFM evidence, and records a binding NZD quote (`standard` or `expedite` tier) in **one single tenant commit** under the tenant lock.
- **Quotes of one file stand together**: asking again for the same file and material at another quantity or tier quotes the same revision, so every quote stays valid and can be compared or ordered. A changed file or material is a new revision. That voids the quotes given before it, and the reply names them (`voided_quotes`) and any order waiting to be confirmed on them (`stopped_orders`).
- **All-or-nothing**: if geometry inspection fails, DFM is blocked, a requirement is not met or not confirmed, or a question is open, `quote.submit` refuses cleanly and **writes nothing** to disk.
- A part with recorded requirements is checked against them in the same commit. A requirement the hub cannot check, such as a thread, is named in the quote as not checked and not priced.
- Every emitted event (`PartCreated`, `ArtifactAdded`, `RevisionCreated`, `EvidenceRecorded` for inspection, requirements and DFM, `QuoteRecorded`) is standard, append-only, and replays identically under `lsh verify`.

The granular tools (`part.create`, `file.attach`, `revision.create`, `geometry.inspect`, `dfm.check`, `quote.request`) remain available for multi-file cross-checks and step-by-step work.

## 2. Zero-friction onboarding and hub-backed credentials

### Append-only hub-backed credentials (`crates/harness-core/src/auth.rs`)

Static JSON credential files (`--credentials`) require a server restart to add, rotate, or revoke keys. Hub-backed credentials store token metadata in the shop tenant's append-only event log (`EventKind::Auth`, `AuthEvent::TokenIssued` / `AuthEvent::TokenRevoked`):

- **No plaintext secrets on disk**: only the SHA-256 hash of the bearer token (`token_hash = SHA-256(access_token)`) and a derived `token_id` are ever stored in events; `lsh auth list` returns metadata only and never prints secrets.
- **Cryptographic entropy with zero new dependencies**: tokens (`lsh_live_<64 hex>` or `lsh_trial_<64 hex>`) are generated from OS CSPRNG (`/dev/urandom`).
- **Zero-downtime hot reload**: `HttpServer::authenticate` checks optional static credentials first, then calls `Hub::authenticate_token`, which reads the incrementally cached shop `TenantState` (auto-syncing cross-process log deltas via `TailRead::Delta`). Newly issued tokens work immediately, and revoked or expired tokens return HTTP `401 Unauthorized` immediately with zero restart.
- **Operator CLI (`lsh auth`)**:
  - `lsh auth issue --for-tenant <tenant> --for-actor <actor> [--role customer|staff] [--client-name <name>] [--ttl-hours <h>]` (prints `access_token` once; must run on the `--shop` tenant; refuses issuing a credential for the shop tenant itself).
  - `lsh auth list [--for-tenant <tenant>] [--active-only]` (metadata only; never returns secrets).
  - `lsh auth revoke <token_id> --reason <reason>` (appends `AuthEvent::TokenRevoked`).
- All `auth.*` commands are strictly kept off the customer and staff gateway registries (`crates/harness-gateway/tests/product.rs`).

### Opt-in proprietary trial onboarding

To let fresh open-internet agents discover and try Lightspeed with zero manual key provisioning, `lsh serve-http` supports:

- `GET /.well-known/mcp.json` advertises `authentication.proprietary_trial_token_endpoint` when enabled.
- `POST /v1/tokens/trial` issues a bearer credential directly. The gateway does not provide an OAuth authorization server or OAuth metadata.

Security boundaries:

- **Opt-in by default**: disabled unless `lsh serve-http` is launched with `--allow-trial-registration` (otherwise returns HTTP `403 Forbidden`).
- **Isolated `$0`-mandate trial tenants**: each registration mints a unique `trial-<16 hex>` tenant with `Role::Customer`, a bounded TTL (`--trial-ttl-hours`, default 24 hours, clamped to 60 seconds–30 days), and the default `$0` NZD ex GST autonomous spending mandate. Active trial tokens are capped separately from operator-issued credentials so expired or revoked trials can never exhaust staff token issuance. A trial agent can run `part.preflight`, `quote.submit`, `order.intent`, and `handoff.request` immediately, can never confirm an order autonomously without human approval, can never see staff tools, and can never read another tenant's data.
- **Dedicated registration rate limit and tight body cap**: `--trial-registrations-per-minute` (default 30) enforces a token bucket returning `429 Too Many Requests` + `Retry-After`, and unauthenticated registration payloads are capped at 4 KiB.
- **Sign-ups limited per client address**: one client address may sign up `--trial-registrations-per-address-per-hour` times an hour (default 5). An IPv6 client is counted by its /64. The address is checked first, so one caller cannot use up the shared per-minute limit. That limit stays as a ceiling on all sign-ups together. Behind a reverse proxy, name it with `--trusted-proxy`: the client address is then the last entry of the proxy's `X-Forwarded-For`. Without it, every client has the proxy's address and shares one limit.
- **Limits on each trial token**: a trial token may make `--trial-rate-limit-per-minute` calls a minute (default 60), whatever `--rate-limit-per-minute` says. A trial tenant may store `--trial-storage-quota-mib` (default 16 MiB), counting its log and its artifacts. Once it has stored that much, a tool that writes is refused and nothing is changed; tools that only read still work. The check runs before a call, so one call can take a tenant past the limit by at most one request body. A trial request body may be no larger than the quota.
- **Idle trial state let go of**: a trial tenant's state is dropped from memory 10 minutes after its last call. It is read again from its log on the next call.
- **Separate trial credential retention**: new trial credentials live in a bounded store outside the shop event log. Expired credentials stop authenticating immediately and are pruned on the next issuance; revocation removes the trial credential immediately. The separate [trial audit file](12-security-tenancy-observability.md) retains up to 1,000 issuance and revocation entries, independently of credential pruning. Neither operation deletes the trial tenant's work or rewrites historical shop events. Previously recorded credentials still obey their original expiry and revocation rules.
- **Optional `--credentials`**: `lsh serve-http` can now run purely on hub-backed credentials (and/or `--allow-trial-registration`) without a static credentials file, and enforces multi-tenant sandboxing guards whenever `--shop`, trial registration, or multi-tenant credentials are active. It also refuses any worker declared `"sandbox": "none"` unless given `--allow-unsandboxed-workers`, which is for local development only.

## 3. Quote-to-spindle physics and auto-drafted shop CAM jobs

### Thin-wall and thin-floor 3D DFM checks

`MachineProfile` (`crates/harness-core/src/shop.rs`) gains optional shop-declared structural limits and setup linkage:

- `min_wall_thickness_mm: Option<f64>`
- `min_floor_thickness_mm: Option<f64>`
- `max_thin_aspect_ratio: Option<f64>` (checks `governing_span / thickness` matching `harness-geometry`'s attachment-aware span rule—cantilever span for one-edge-held fins/walls, shorter span for two-direction-held panels, slender length for free bars—raising the required minimum thickness when a tall wall or wide floor would chatter or deflect)
- `setup_id: Option<SetupId>` (links the quoting machine profile to a declared shop CAM setup)

When configured, `profile_check` evaluates every `ThinSection` already measured by `harness-geometry` (`crates/harness-geometry`), emitting `DfmIssue::ThinWall` or `DfmIssue::ThinFloor` with 3D `DfmRemediation` (`axis_origin_mm` = section centre, `axis_direction` = section normal, `measured_mm`, `limit_mm`, and `DfmFix::ThickenSection`). `Options::propose` likewise emits `Change::ThickenSection`. Both `part.preflight` and `quote.submit` reject triangle-mesh media types (`model/stl`, `application/sla`, `model/x.stl-binary`) because mesh inspections omit holes and thin sections.

### Physics-based cycle-time pricing (`PhysicsPricingConfig`)

`PriceBook` gains an optional `physics_pricing: Option<PhysicsPricingConfig>`:

- `finishing_area_mm2_per_min`: surface finishing coverage rate applied to the measured B-rep `area_mm2`
- `drilling_feed_mm_per_min`: axial drilling feed rate integrated over the actual depth (`length_mm`) of every detected hole
- `tool_change_minutes`: overhead per distinct hole diameter (rounded to 0.01 mm) beyond the base roughing/finishing tool
- `thin_section_finish_factor_bps`: basis-point multiplier (≥ 10,000, e.g. `15000` = 1.5×) slowing finishing time when thin walls or floors are present

With `physics_pricing`, the drilling and tool-change terms replace the price book's `per_hole_minutes`, so a hole is never charged both ways. Without it, machining time is volumetric roughing plus `per_hole_minutes` for each hole.

### Auto-drafted shop CAM jobs (`lsh order job-draft`)

When `order.confirm` commits an order into the shop tenant's production queue (`crates/harness-core/src/hub/order_commands.rs`, `Hub::build_order_job_draft`), the hub automatically builds and stores inside the shop tenant commit:

- A `ShopJobBrief` attached to `ShopQueueEntry` (suggested `JobId`, linked `setup_id`, exact stock envelope in micrometres `stock_um`, hole count, material, quantity, the part's requirements and answered questions as they stood at confirmation, the holes left to another setup, and digest of the stored draft JSON artifact).
- A canonical `lightspeed-job-draft-1` JSON artifact (`crates/harness-core/src/job/editor.rs::Draft`) using the native job editor schema (`job_id`, `part`, `revision`, `machine`, linked `setup` as `shop:<setup_id>`, a declared `stock` record of the material and size if there is one, the stock's lower corner, matched `material` force record or `none`, and drill operations). The draft is in the model's own frame: the stock corner is the inspected box's lower corner less the allowance, so a hole lies in the stock where it lies in the part, wherever the model was drawn. Only holes that open upward are drafted, grouped by diameter and bottom Z into 2-column `[X, Y]` drill operations bounded by `MAX_DRAFT_ROWS`. A hole that opens on the underside, or that does not run along Z, is named as needing another setup (`another_setup`, and a finding of `lsh order job-draft`). Only the hole's own ends are looked at, not whether other material stands in the way above it.

The shop queue projection also materializes the ordered revision's exact artifacts, units, quantity, material and requirements as a shop-local snapshot. Its part ID is namespaced by the source tenant, the revision and the set of requirements, so unrelated customers can order parts with the same name, and two orders of one revision with different requirements stay apart. The customer's requirements start unconfirmed in the shop: the release gate's first condition waits until a person there confirms each (`lsh confirm-requirement`). The brief retains the original part and revision for traceability; the draft selects the snapshot in the shop editor. This does not release a job or replace independent shop checks.

Shop staff inspect the draft via `lsh order job-draft <order> --customer <tenant>` (`OrderCommand::JobDraft`). The queue identifies orders by customer tenant and order digest; staff may omit the customer only if the digest is unambiguous. This command is strictly staff-only on the hub and never exposed on the customer or staff gateway.

## Verification

- Rust unit and integration tests:
  - `crates/harness-core/src/shop.rs`: thin-wall/floor 3D DFM checks, aspect-ratio limits, and `PhysicsPricingConfig` cycle-time scaling.
  - `crates/harness-gateway/tests/live_ordering.rs`: end-to-end tests for `POST /v1/preflight` (real `thin_wall.step` and `blind_hole.step` with zero event writes), atomic `quote.submit`, `order.confirm` → `OrderCommand::JobDraft`, MCP header validation, proprietary `POST /v1/tokens/trial` (`403` when disabled, `201` when enabled, `429` when rate-limited), `$0` trial mandate enforcement, and zero-restart token issuance and revocation.
  - `crates/harness-gateway/tests/trial_limits.rs`: sign-ups limited per address with the shared limit behind them, a trial token's call limit, storage quota and expiry by default, and an idle trial tenant's state let go of.
  - `crates/harness-gateway/tests/product.rs`: verifies `order.job_draft`, `auth.issue_token`, `auth.revoke_token`, and `auth.list_tokens` are never registered on the gateway.
  - `crates/harness-cli/tests/order.rs`: verifies `lsh auth issue|list|revoke`, `lsh order job-draft`, and `lsh serve-http --allow-trial-registration` without `--credentials`.
- Python conversion benchmark (`python/lightspeed_agent/agent_conversion.py`, `python/tests/test_agent_conversion.py`):
  - `test_fast_path_3_turn_conversion_cuts_tool_calls_and_auto_drafts_shop_job`: proves a blocked CAD task completes end-to-end (discover → `part.preflight` blocked → fix → `part.preflight` pass → `quote.submit` → `order.intent` → `order.confirm` → verified `lightspeed-job-draft-1`) in 5 tool calls (down from 15–16). The judge then sends `quote.submit` and `order.intent` once more each, to check that the hub gives back the same quote and order.
  - `test_zero_onboarding_open_internet_trial_agent_converts_without_pre_shared_token`: proves a cold-start agent with zero pre-shared token discovers the proprietary trial endpoint, self-registers a `trial-*` tenant, fixes DFM blockers via `POST /v1/preflight`, submits a binding quote, records `order.intent`, hits the `$0` mandate guard on `order.confirm`, escalates via `handoff.request`, and passes `lsh verify` on both `shop` and the trial tenant.

## Limits of proof

- Automated conversion runs used deterministic zero-knowledge reference agents locally against loopback `lsh serve-http` and `lsh serve-mcp`; no live external LLM API (`openai`, `anthropic`, `gemini`) was invoked, and `lsh serve-http` has not been run behind a public internet-facing TLS reverse proxy.
- Trial tokens do not implement OAuth or payment settlement. For MCP HTTP, send the negotiated `MCP-Protocol-Version: 2025-06-18` after initialization (an omitted header is accepted for legacy clients). If present, `Origin` must match `--public-url` or the loopback listener origin; unknown origins are rejected with HTTP 403.
- Auto-drafted `lightspeed-job-draft-1` drafts pre-populate machine, setup, stock corner, a matching stock record, material, and the drill geometry of holes that open upward, for shop staff review; they do not bypass cutter selection, workholding checks, or the CAM release gate (`lsh job gate` / `lsh job export`), which still require explicit staff sign-off before any G-code is released.
