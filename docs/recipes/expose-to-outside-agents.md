---
title: "Recipe: expose a command to outside agents"
status: Current
last_updated_utc: "2026-12-22"
---

# Expose a command to outside agents

The gateway (`crates/harness-gateway`) turns hub commands into tools for agents outside the shop. MCP (`crates/harness-gateway/src/mcp.rs`) and HTTP (`crates/harness-gateway/src/http.rs`) serve the same one registry, so a tool added once appears on both. The hub command must exist first ([add a hub command](add-a-hub-command.md)).

## Decide first

- **Should it be a tool at all?** A named person's decision, a shop declaration, a spending mandate, an order milestone and credential administration are never tools. They are run with `lsh` on the hub ([what a customer agent can never do](../08-customer-agents.md#what-a-customer-agent-can-never-do), [roles on the gateway](../12-security-tenancy-observability.md#roles-on-the-gateway)).
- **Who sees it?** `Audience::Everyone` for customer tools, `Audience::Staff` for staff-only tools. A caller who may not use a tool gets the answer an unknown tool gets.
- **Tenancy is not an argument.** The tenant, actor and role come from the credential (`Identity::new` for a customer, `Identity::staff` for staff, in `crates/harness-gateway/src/registry.rs`). Never take a tenant or actor from the arguments. A credential cannot name the shop tenant. Every staff call by an actor who is a declared approver is refused, by the gateway and again by the hub (`Hub::execute_via_gateway`).

## Steps

1. **Add the tool.** Customer tools go in `registry()` in `crates/harness-gateway/src/registry.rs`: `tool(name, hub_name, description, fields, build)` for a command, `reader(name, description, fields, read)` for a read that writes nothing. Staff product tools go in `tools()` in `crates/harness-gateway/src/product_tools.rs`, each named after the hub command it runs.
2. **Name it.** The tool name is `noun.verb`. `hub_name` must be the command's name (`Command::kind()`); a tool that builds another command is a server fault (`runs_its_command`).
3. **Describe the arguments.** Build the input schema from `field::{name, digest, count, text, rev, unit, idempotency_key}` and read values with `Args::text`, `maybe_text`, `digest`, `bytes`, `quantity` or `bounded_text`. Unknown or missing arguments are refused before the hub is asked.
4. **Mark it read-only or idempotent.** Reads are marked from `ToolAction::Read`, or from `reads` after the command's name in the hub ([add a hub command](add-a-hub-command.md)). A write that is safe to send twice goes by name in `tool_annotations` in `crates/harness-gateway/src/registry.rs`.
5. **Describe the output.** Add the tool's `metadata` fields: customer tools to `metadata` in `crates/harness-gateway/src/tool_output.rs`, staff tools to `metadata` in `crates/harness-gateway/src/tool_output/staff.rs` (no extra fields allowed). `tool_result` wraps them in the `ToolResult` shape for `outputSchema`.
6. **Words the caller reads.** The hub's summary and next actions name hub commands. `guidance` and `customer_wording` in `crates/harness-gateway/src/registry.rs` rewrite them to tool names, or to "a command run outside the gateway" when the caller cannot use it. Check your command's summary reads well after that.
7. **Discovery.** `crates/harness-gateway/src/discovery.rs` builds `AGENT_INSTRUCTIONS`, `workflow_steps()`, the well-known manifest, `llms_txt` and `openapi_spec` (customer tools only) from the registry. Add a workflow step only if the tool is a new step in the customer journey.
8. **Mandates and trials.** A tool that spends money must check the tenant's spending mandate in the hub, not in the gateway ([spending mandates](../24-live-ordering-and-agent-conversion.md#spending-mandates-and-order-lifecycle)). Trial tenants have a $0 mandate ([opt-in trial onboarding](../25-preflight-onboarding-and-physics-quotes.md#opt-in-proprietary-trial-onboarding)).

## Tests to add

Gateway tests are in `crates/harness-gateway/tests/`, with `request` in `crates/harness-gateway/tests/common/mod.rs` for HTTP calls.

- Customer tool: add its name, in order, to the tool list in `outside_agent_finds_a_blocker_revises_the_part_and_receives_a_changed_quote` (`crates/harness-gateway/tests/exit_proof.rs`). `public_discovery_mcp_streamable_http_keep_alive_and_rate_limiting_work_end_to_end` (`crates/harness-gateway/tests/live_ordering.rs`) checks each listed `outputSchema` against OpenAPI. Prove tenancy: another tenant's token cannot see the record (`bearer_identities_scope_every_tool_call_to_its_own_tenant` in `crates/harness-gateway/tests/http.rs`).
- Staff tool: add it to `STAFF_TOOLS` in `crates/harness-gateway/tests/product.rs`. `every_staff_tool_refuses_missing_and_unknown_arguments_before_the_hub`, `a_customer_token_cannot_see_or_reach_a_staff_tool_over_http` and `mcp_reaches_the_hub_for_staff_and_hides_staff_tools_from_customers` then cover it.
- A hub command that must never be a tool: add it to `NEVER_TOOLS` in the same file (`no_named_person_decision_is_a_gateway_tool`).
- Validate a real result against the tool's `outputSchema` with `jsonschema::draft202012`, as `design_context_and_preflight_work_over_rest_and_mcp_and_stay_staff_only` does.
- The tool joins the command catalogue in `schema/commands.json`; `every_gateway_tool_runs_a_hub_command_that_exists` in `crates/harness-cli/tests/commands.rs` checks it. Rewrite the file as below and commit it.

```bash
cargo test -p harness-gateway --test product
cargo test -p harness-gateway --test exit_proof
LSH_BLESS=1 cargo test -p harness-cli --test commands
```

## Docs to update

- Customer tool: [what a customer agent can do](../08-customer-agents.md#what-a-customer-agent-can-do) and the tool count in [roles on the gateway](../12-security-tenancy-observability.md#roles-on-the-gateway).
- Ordering, mandates or the live servers: [docs 24](../24-live-ordering-and-agent-conversion.md#live-lsh-serve-mcp-and-lsh-serve-http). Onboarding and trials: [docs 25](../25-preflight-onboarding-and-physics-quotes.md#2-zero-friction-onboarding-and-hub-backed-credentials).
- Staff tool: [product development, built so far](../19-product-development.md#built-so-far).

## Check

```bash
bash scripts/check.sh
```
