---
title: "0009: What a quote promises, and what a mandate limits"
status: Proposed
last_updated_utc: "2026-12-22"
---

# 0009: What a quote promises, and what a mandate limits

**Raised:** 2026-12-22, findings 2, 3, 10 and 11 of the December 2026 commercial review.
**Approved:** not yet.

## Decision

Built and proposed as defaults, each of which Mario can change:

1. **A quote promises working days, not a date.** The days count from confirmation. A quote can be ordered for as long as it is valid, unless work confirmed since has pushed the job past the days quoted. `quote.get`, `order.intent` and `order.confirm` give the same answer.
2. **The queue buffer is on every standard order**, busy shop or quiet.
3. **A mandate can have a total.** `max_total_ex_gst_cents` over the last `total_period_days`, and `max_open_orders`. Both are optional and judged under the tenant's lock. The total counts every order confirmed under any of the tenant's mandates and not cancelled, so a new mandate does not start it again. Orders a person confirms are not limited by it. A mandate with no total still works, and says so whenever it is declared or read.
4. **A quote is ordered once.** A second order of it is refused unless the caller says that it is a repeat.
5. **Physics pricing replaces the per-hole minutes.** A hole is charged for its drilling and for one tool change per distinct hole diameter, and not for `per_hole_minutes` as well.
6. **Expedite multiplies the whole job total**, material included.

Quotes already given keep their price.

## Why

Run as probes at commit `cbf228b`, and now as tests:

- A quote good for 14 days could not be confirmed 45 minutes later, because the date it named had moved by a day. `quote.get` still called it valid.
- Under a mandate of $50.00 ex GST ($57.50 incl GST) an order, an agent confirmed one quote of $47.08 ex GST ($54.14 incl GST) again and again. Nothing added the orders up.
- With physics pricing, a plate with four holes was quoted at $83.00 ex GST ($95.45 incl GST). [Document 08](../08-customer-agents.md) gives $79.00 ex GST ($90.85 incl GST).
- An expedited plate was quoted at $102.66 ex GST ($118.06 incl GST), because the material was left out of the multiplier. Document 08 gives $103.98 ex GST ($119.58 incl GST).

## Considered

- **Hold a place in the queue for each quote.** The date would then be firm, but quotes nobody accepts would fill the shop.
- **Add the queue buffer only when work is waiting**, as [document 24](../24-live-ordering-and-agent-conversion.md) said. The first small order would then push every quote given in a quiet shop past its days. This was tried, and three tests failed for that reason. The document was corrected instead.
- **Require a total on every mandate.** Mandates already declared have none and would stop working.
- **Correct document 08 to match the code** on prices. Both differences came from the code charging something other than what customers' agents are told.

## Consequences

- Expedited jobs cost more than before when their material is dear, and jobs with holes cost less under physics pricing.
- An agent that means to order the same quote twice must say so.
- `utc_offset_minutes` sets whose working days are counted. It does not follow daylight time, so staff declare the new offset when the clocks change.
- A shop that wants every agent held to a total must declare one on each mandate.
