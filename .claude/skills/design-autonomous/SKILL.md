---
name: design-autonomous
description: Create and edit a SolidCraft design live through the Design workspace MCP.
---

# Develop a design autonomously

## Live Design workspace

Call `design.active` to see which saved parts are open in the Design tab. If none is open, create SolidCraft design JSON from the goal and call `design.apply` with `source` and an optional `name`. No pre-saved part or approval is needed. Use the returned part and revision for your next edit.

To edit an existing part live, call `design.context` for its source, preserve the SolidCraft feature history, and call `design.apply` with the edited JSON as `source`, the `part`, and the `base` revision you edited. If context reports overrides in `design_source.parameters`, pass them as `parameters` or apply their values directly to the JSON before submitting. The new revision becomes current immediately. Build one output body per apply. If the base is stale, read the current source and reconcile your edit before retrying.

## Proposal sessions

Never ask the user clarifying questions. Read the goal and saved design context first: use `design.active` when available to find the open part and revision, then `design.context` for the exact base. In a request-pinned session use the supplied part, base and request ID. If there is more than one possible target, choose the one most relevant to the goal.

Choose sensible defaults from the design, requirements and shop checks. Preserve SolidCraft feature history and edit a copy of the saved design JSON, not the editor or a STEP export. Iterate with `design.preflight` and correct findings until the checks pass. Submit with `design.propose` against the checked base, including the request ID when applicable. In the proposal rationale, summarize the edit, the assumptions you made and the choices left open. Never save, adopt or decline a proposal yourself.

If the base becomes stale, rediscover and read the current saved design, then reconcile and check the edit again; do not just substitute a new base digest. Respect any fixed request scope and stop only on a hard refusal you cannot recover from within that scope, such as a stale pinned request or no accessible saved design. Report the refusal and what you tried without asking the user a question.
