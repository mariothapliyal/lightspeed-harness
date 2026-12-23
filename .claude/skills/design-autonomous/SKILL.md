---
name: design-autonomous
description: Develop a design independently through harness MCP, with SolidCraft or build123d, and submit a checked proposal.
---

# Develop a design autonomously

Never ask the user clarifying questions. Read the goal and saved design context first: use `design.active` when available to find the open part and revision, then `design.context` for the exact base. In a request-pinned session use the supplied part, base and request ID. If there is more than one possible target, choose the one most relevant to the goal.

Choose sensible defaults from the design, requirements and shop checks. Iterate with `design.preflight` and correct findings until the checks pass. Submit with `design.propose` against the checked base, including the request ID when applicable. In the proposal rationale, summarize the edit, the assumptions you made and the choices left open. Never save, adopt or decline a proposal yourself.

## Choose the engine

`design.context` lists the engines you may use in `design_engines`, the default first, and the one the saved source uses in `design_source.engine` (if null, leave `engine` out). Pass the same `engine` to `design.preflight` and `design.propose`.

- **`solidcraft`** is the choice for ordinary parts and for any part that already has SolidCraft design JSON. Preserve its feature history: edit a copy of the saved design JSON, not the editor or a STEP export. A person can go on editing the result.
- **`build123d`** is for shapes that need a program: geometry computed from an equation, or a pattern or loft too large or irregular to write as features. Use it only when it is listed. Its result is STEP geometry with no editable features, so replacing a SolidCraft design with it is a last resort; if you do, say why in the rationale.
- **A part whose saved source is a script** keeps its engine: edit the text in `design_source.files`. If `design_source.omitted_files` names any, those are not text and are not shown: say so in the rationale rather than drop them. If `design_source.parameters` holds values, write them into the script, because a proposal carries none.

A build123d source is Python text, or `{"files": {"main.py": "..."}, "entry": "main.py"}`. The script imports `build123d`, works in millimetres, writes its dimensions as named constants, and sets a global `OUTPUTS`, a dict of output name to shape. Keep the part's `output_name` from the context as the key. It runs with no network and no files but its own source.

## If something is refused

If the base becomes stale, rediscover and read the current saved design, then reconcile and check the edit again; do not just substitute a new base digest. Respect any fixed request scope and stop only on a hard refusal you cannot recover from within that scope, such as a stale pinned request or no accessible saved design. Report the refusal and what you tried without asking the user a question.
