---
title: "Harness engineering lessons for Lightspeed OS"
status: Current
last_updated_utc: "2026-11-27"
---

# Harness engineering lessons for Lightspeed OS

These are architectural implications of the four user-provided articles, not claims that their examples prove industrial correctness. The attachment also showed @bytemohit in the reading list; the exact fifth article could not be verified and is not attributed here.

## Ownership boundaries

| Source | Lesson | Engineering consequence |
|---|---|---|
| [Theo: What is a “harness”?](https://x.com/theo/status/2113424203345265053) | The model produces proposals; the harness describes tools, decodes calls, invokes the tools and returns results. A terminal or graphical client is an interface. MCP connects an external tool plane; it does not replace execution and policy. | Put run state and tool authority behind one application service. The 3D viewer, operator workbench, API and customer agent speak contracts to that service. Model binds to typed actions, not desktop controls or arbitrary device commands. |
| [Harrison Chase: Your harness, your memory](https://x.com/hwchase17/status/2042978500567609738) | Stateful workflows make model swapping harder when context, compaction or long-term memory is proprietary to the provider. Transparent storage and portable schemas matter more than nominal support for a second API. | Lightspeed OS can be proprietary while it owns inspectable state and customer-portable project records. Keep revision history, constraints, decision evidence, tool outputs and approval chain outside any provider. Rebuild model context from those records and test resuming a suspended run with a different provider. |
| [Bilgin Ibryam: 12 Agentic Harness Patterns From Claude Code](https://x.com/bibryam/status/2108946927098208547) | Context, orchestration, authority and lifecycle are separate design knobs; don't assume more prompts or more tools improve every task. | Define explicit owners and tests for all twelve patterns below. |
| [Addy Osmani: Agent Harness Engineering](https://x.com/addyosmani/status/2053231239721885918) | Work backwards from required behaviour. Turn failures into testable controls; return verifier output as back-pressure for iteration rather than relying on self-review. | Capture the first bad proposal, triggering artifact, policy and expected refusal as a replay fixture. Make the checker authoritative and progress bounded. Steer with diagnostics; don't let a retry weaken constraints. |

## Ibryam's twelve patterns, translated

| Pattern | Concrete implementation implication | Evidence to require |
|---|---|---|
| 1. Persistent instruction file | Version machine-independent project rules, review requirements and engineering constraints beside the work. A model can read them, but they do not replace signed identity or policy. | A resumed run loads the pinned rule version; outdated instructions cannot silently revise a signed brief. |
| 2. Scoped context assembly | Assemble organisation rules, project intent, artifact metadata and currently relevant capability profiles. Keep customer content out of trusted instruction scopes; show conflicts instead of concatenating everything. | An uploaded note attempting to change operating policy remains untrusted data; conflicting unit/tolerance declarations request clarification. |
| 3. Tiered memory | Keep a project index hot, signed design records/lesson evidence on demand, and raw conversation in bounded-retention storage. Store immutable identifiers rather than embedding all past CAD in a prompt. | The next model operates on the same CAD revision even if chat, embeddings or a provider is unavailable. |
| 4. Dream consolidation | Background consolidation proposes deduplication/staleness corrections, with source and conflict links. Only approved lessons become skills; it cannot write customer requirements or device permissions. | A superseded cutting observation cannot override the qualified profile; provenance survives consolidation or deletion. |
| 5. Progressive context compaction | Summarise investigation and failed paths, never the only copy of tolerance, reference frame, units, chosen revision or approval. | Resume from a short checkpoint and compare canonical inputs and approval bindings byte-for-byte. |
| 6. Explore-plan-act | Read artefacts and measurements, propose a plan, then run checks in an isolated workspace. Only declared workflow transitions change persistent state. | A read-only session cannot publish a new approved revision or confirm a job. |
| 7. Context-isolated subagents | Delegate geometry analysis, cost and drawing review with purpose-limited data and capabilities; return findings and evidence, not authority. | A geometry reviewer cannot approve its own proposal or see another customer's design. |
| 8. Fork-join parallelism | Branch alternative part or process proposals on the same baseline; merge plans rather than overwriting shared artifacts. | Conflicting edits to a datum are surfaced, not resolved by last writer; losing alternatives remain traceable. |
| 9. Progressive tool expansion | Start with intent, inspection and capability discovery. Unlock verified tools only for the phase, tenant, artifact and principal entitled to use them. | Customer discovery never lists internal controls; a newly discovered device is not automatically authorised. |
| 10. Command risk classification | Classify by semantic effect, not model confidence or shell keywords. Reads, sandbox edits, publication, customer intent and operator release occupy different boundaries. | Retries or routing through another protocol cannot bypass the identical transition policy. |
| 11. Single-purpose tools | Expose bounded calls such as artifact inspection, variant assessment and quote preview with typed inputs/results. Prefer narrow tools over agent-created scripts at trust boundaries; local compute remains isolated. | Bad parameters return machine-readable diagnostics without performing a partial action. |
| 12. Deterministic lifecycle hooks | Apply schema, units, provenance and quota checks before execution; validate/record outputs after completion; check revision and approvals again at release. | No published candidate without evidence; retried completions do not double-submit work. |

## The ratchet and back-pressure

1. **Capture and classify.** Record the triggering model/tool version, artefact ID and input, failing contract, expected outcome and whether it was a policy, geometry, tool, data or model failure. Redact customer inputs from shared regressions or reproduce them synthetically.
2. **Put the correction at its real owner.** Wrong unit -> intake validation. Changed fit -> geometric and tolerance check. Duplicate quote request -> scoped idempotency. Unavailable device -> freshness-aware capability check. Use instructions for advice; use gates for invariants.
3. **Return repairable diagnostics.** Include stable code, severity, affected feature/evidence ID, observed vs allowed value and the supported next action. On an unsupported kernel operation or unverified constraint, ask, escalate or refuse rather than manufacture certainty.
4. **Control the loop.** Budget runtime and attempts, stop when no meaningful progress occurs, record retries, and require fresh review if the accepted input changes. Hooks themselves emit results and are subject to timeout and audit; a failed or missing required hook stops publication.
5. **Verify the guard and its value.** Each correction gets a normal, empty/unsupported and error fixture plus a check that disabling the guard makes the failing fixture fail again. Track verified task success, false approvals/refusals, operator rework, cost and time; compare identical inputs on alternate model/configuration before lifting a requirement.

Internally, propose and optimise revisions against machining, requirements and quote trade-offs; externally, grant native typed access to customer-owned artifacts, revision-aware optimisation, quote and order intent. Neither a model message nor a customer tool call is an operator release. Both workflows must join to the same evidence record, and differ by policy and output visibility rather than independent engines.
