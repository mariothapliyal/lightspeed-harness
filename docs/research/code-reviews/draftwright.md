---
title: "Code review: Draftwright"
status: Current
last_updated_utc: "2026-11-27"
---

# Draftwright

| | |
|---|---|
| Source | [pzfreo/draftwright](https://github.com/pzfreo/draftwright) (older Python package: [pzfreo/draftwright-python](https://github.com/pzfreo/draftwright-python)) |
| Commit reviewed | `b1e74849e2655282aeca559c1c63248ee176d5f1` (version 0.6.1); Python package `6f6a27fea57fb19a9adcdc20257dc0e60a1be309` |
| Licence | **AGPL-3.0**, with a contributor licence agreement |
| Language | Rust engine, Python and WebAssembly bindings |
| What we ran | Nothing. Findings come from reading code and docs. |
| Decision | **Learn the design. Do not link it into Lightspeed OS** because of the AGPL. A separate-process use needs legal advice first. |

## What it is

It turns a STEP model into a dimensioned engineering drawing (SVG, PDF, DXF, PNG). It recognises manufacturing features, reads requirements from the STEP file, chooses views and dimensions, lays out standard sheets, and "reports what it could not state".

## Architecture decisions

| Decision | Why it matters |
|---|---|
| A **Spec** (small JSON of settings and edits) is the only steering surface | An agent changes the Spec, not the drawing. |
| Every output embeds the Spec that made it | `draftwright spec part.pdf` reads it back. The artifact carries its own recipe. |
| "Requirements belong in STEP; the Spec controls the drawing" | Engineering truth and presentation are kept apart. |
| Edits address items by stable ID | Changes survive a re-render. |
| Output is deterministic | The same input and Spec give the same drawing. |
| Findings are a first-class output | Each drawing has a `.review.json` of what could not be stated. |
| Public examples are built by the stock CLI with no hand edits | Described as "unreviewed output, mistakes included", rebuilt in CI on each release. |

The agent loop is: inspect the drawing and findings, edit the Spec by item ID, render, review again. It ships an MCP server in three forms and two agent skills.

The README says the project is "AI-coded with Claude and Codex, directed by its maintainer", with independent review of large changes.

## What does not work for us

- The AGPL licence rules out embedding.
- It draws; it does not verify tolerances or check that a part meets them.
- Findings are its own report on itself.
- One maintainer.

## Lessons for the Lightspeed harness

1. **Give agents a small declarative steering file** per artifact, and keep the engine deterministic.
2. **Embed the recipe in the output.** Every drawing, program and report should carry what made it.
3. **Report what could not be stated.** An honest gap list beats a confident drawing.
4. **Publish unedited examples and rebuild them in CI.** It is a regression gallery and a trust signal.
5. **Keep requirements in the model (STEP AP242 PMI)**, not in the drawing.
