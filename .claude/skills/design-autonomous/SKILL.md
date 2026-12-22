---
name: design-autonomous
description: Develop a SolidCraft design independently through harness MCP and submit a checked proposal.
---

# Develop a design autonomously

Never ask the user clarifying questions. Read the goal and saved design context first: use `design.active` when available to find the open part and revision, then `design.context` for the exact base. In a request-pinned session use the supplied part, base and request ID. If there is more than one possible target, choose the one most relevant to the goal.

Choose sensible defaults from the design, requirements and shop checks. Preserve SolidCraft feature history and edit a copy of the saved design JSON, not the editor or a STEP export. Iterate with `design.preflight` and correct findings until the checks pass. Submit with `design.propose` against the checked base, including the request ID when applicable. In the proposal rationale, summarize the edit, the assumptions you made and the choices left open. Never save, adopt or decline a proposal yourself.

If the base becomes stale, rediscover and read the current saved design, then reconcile and check the edit again; do not just substitute a new base digest. Respect any fixed request scope and stop only on a hard refusal you cannot recover from within that scope, such as a stale pinned request or no accessible saved design. Report the refusal and what you tried without asking the user a question.
