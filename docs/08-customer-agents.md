---
title: "Harness: customer agents"
status: Current
last_updated_utc: "2026-11-27"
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
| MCP server | Any agent that speaks MCP | To build |
| HTTP API | Programs and agents without MCP | To build |
| A2A | Agent-to-agent negotiation | Later; watch the standard |
| Web UI | People | A client of the same API |

All four call the same typed commands. A feature added to one is available to all.

## What a customer agent can do

| Capability | Commands | Notes |
|---|---|---|
| Discover | `capabilities.get`, `materials.list` | What we can make, in which materials, to what limits |
| Submit | `part.create`, `file.attach`, `requirement.add` | Files become artifacts; requirements carry sources |
| Understand | `geometry.summary`, `dfm.check` | Findings with locations and plain-language reasons |
| Optimise | `option.propose`, `parameter.try`, `quote.compare` | "What if this radius were 3 mm?" returns effect on price and time |
| Quote | `quote.request`, `quote.get` | Bound to an exact revision hash; expires |
| Order | `order.intent`, `order.confirm` | Confirmation needs the customer's authorised identity |
| Track | `order.status`, `inspection.get` | Read-only |
| Hand over | `question.ask` | Sends a question to a person at Lightspeed |

## What a customer agent can never do

- See another tenant's data.
- Reach CAM, release or device commands.
- Change a machine profile, price rule or policy.
- Accept a finding on our behalf.
- Commit to an order without a confirmation step tied to an authorised person or a pre-agreed mandate.

These limits are enforced at the gateway and hub, not by instructions to the agent.

## Design rules

1. **Capabilities are published as data.** An agent asks what we can do and gets machine-readable limits, so it can design to them before submitting.
2. **Every answer says how sure it is.** A quote lists its assumptions and open questions. Backplane's order flow and our own claim model both do this.
3. **A quote is bound to a hash.** Change the part and the quote is void. The agent is told so.
4. **Estimates need not see the file.** Following Backplane, a rough price can be given from features alone, so a customer can explore before sharing geometry.
5. **Refusals are useful.** "Cannot make: internal corner radius 0.5 mm at depth 30 mm; smallest reachable is 1.5 mm" lets the agent fix the design.
6. **Ordering is a separate, small step** with its own tool set, as Backplane does with its buy thread.
7. **Idempotent commands.** A retried request does not create two orders.
8. **Customer text is data.** Notes in a drawing or file name are never treated as instructions to our agents.
9. **Human hand-over is always available** and recorded.

## Identity and consent

- Each agent acts for a named customer account, with scoped, expiring credentials.
- Spending needs a mandate: either a person confirms each order, or the account sets limits in advance (value, quantity, material).
- Every action records which agent, for which account, under which mandate.

Delegated customer identity has not been built or tested in the Quoting-engine.

## Customer memory

A customer's parts, preferences and past decisions are theirs. They can export them and ask for deletion. Their data is not used to train models or shared rules unless they opt in. See [Security, tenancy and observability](12-security-tenancy-observability.md).

## Why this matters commercially

If agents become a common way to buy parts, the shop whose capabilities, prices and limits can be queried, and whose answers are reliable, gets chosen by default. The value is in reliable answers: a quote that holds, a finding that is right and a part that passes inspection.
