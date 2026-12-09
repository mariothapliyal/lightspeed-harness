---
title: "Harness: memory, context and models"
status: Current
last_updated_utc: "2026-12-10"
---

# Memory, context and models

## Models are swappable

The harness must work with any capable model, hosted or local, and must not lose anything when one is replaced. Local Liquid models are planned but must not become a hard dependency.

How that is achieved:

1. **Engineering truth is never in the model.** Geometry, requirements, evidence and memory live in our stores.
2. **A model sits behind a slot.** The quoting engine already proves this pattern (`panacea/slots/`: `SlotSpec`, `register_provider`, an OpenAI-compatible provider and an evaluator). Each slot states its input and output shape and how it is scored.
3. **Tools are defined once, in our schema**, and translated to each provider's format.
4. **Every slot has an evaluation set.** A new model must match or beat the current one on that set before it is used.
5. **A second model is always kept passing**, so a switch is a configuration change.

Following Backplane, we can also let an outside agent program (a vendor's coding or CAD agent) drive the harness through MCP. The hub treats it like any other caller.

## Model routing

Different work needs different models:

| Work | Needs | Likely route |
|---|---|---|
| Reading an email or drawing note | Cheap, fast, structured output | Small or local model |
| Planning a part or a handoff package | Strong reasoning, long context | Large model |
| Looking at renders | Vision | Vision-capable model |
| Checking | Independence from the maker | A different model or prompt, plus deterministic checks |
| Private customer data | Confidentiality | Local model, or a provider under a no-training agreement |

Routing is configuration with recorded cost and quality per route. No model name is fixed in code.

## Context

Context is a budget. Backplane's benchmark notes that every request carried about 40,000 tokens of prompt and tool definitions, so the number of requests drove the cost.

| Technique | Use |
|---|---|
| Standing instructions | A short file of rules that always applies |
| Scoped assembly | Only the part digest, open findings and relevant skills for this task |
| Progressive tools | Tools appear when relevant |
| Digests over dumps | A body summary of about 1 KB instead of full topology |
| Artifacts by reference | Large results stay in the store; the agent requests detail |
| Compaction | Long sessions are summarised with hashes kept exact |
| Isolated subagents | A subtask's noise stays out of the main context |

Compaction must never alter identifiers, hashes, dimensions or tolerances. Those are copied, not paraphrased.

## Memory tiers

| Tier | Contents | Owner | Lifetime |
|---|---|---|---|
| Session | Current task state | The session | Until it ends |
| Part | Decisions, findings and history for one part | The part's tenant | Permanent |
| Customer | Preferences, standards, past choices | The customer | Until they delete it |
| Shop | Machine behaviour, tool life, material notes, proven strategies | Lightspeed | Permanent, versioned |
| Skills and rules | Procedures and policies | Lightspeed | Versioned like code |

Rules for memory:

- **Every memory item has a source and a date.** Unsourced memory is not used for decisions.
- **Memory informs; evidence decides.** A remembered "this worked last time" is a hint. The checks still run.
- **Customer memory never crosses tenants.**
- **Shop memory changes through review.** A consolidation job proposes new notes from recent sessions; a person approves what becomes a rule. Songe's code shows a gated version of this for model updates.
- **Memory is exportable** in an open format.

## Learning from our own data

Every job produces linked records: request, revisions, findings, handoff package, program record, run, inspection. That is training and evaluation data no outside party has. Order of use:

1. Better rules, skills and limits (cheap, reviewable).
2. Better retrieval of similar past jobs.
3. Fine-tuning small models for narrow tasks, only once there is enough data and a held-out test set split by job and customer, never by individual record.

The fine-tuning toolkit in the lightspeed-foundry repository (`workspace/ai-data/`) is untested on real GPUs. Customer data is used for this only with opt-in.
