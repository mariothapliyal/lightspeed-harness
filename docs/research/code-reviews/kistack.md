---
title: "Code review: KiStack"
status: Current
last_updated_utc: "2026-11-27"
---

# KiStack

| | |
|---|---|
| Source | [BackplaneWorks/kistack](https://github.com/BackplaneWorks/kistack) |
| Commit reviewed | `dd6852ff3c3b2abf16328e14dea7cd3e145b9f09` |
| Licence | MIT-style permission text, copyright American Embedded, LLC |
| Language | Markdown skills with helper scripts |
| What we ran | Nothing |
| Decision | **Copy the idea: write our own machining skills by hand.** |

## What it is

A set of agent skills for KiCad, described by its authors as "HUMAN WRITTEN". One folder per job stage: schematic, symbol, footprint, layout, layout placement, PCB review, BOM, export, Gerber review, panelise and product render. Backplane bundles it pinned to an exact commit.

## Lessons for the Lightspeed harness

1. **Domain skills written by people who do the work are a product asset.** Ours would cover stock choice, workholding, toolpath strategy, post review and inspection planning, written from our own shop practice.
2. **Pin skills like code.** A skill change can change agent behaviour as much as a code change.
3. **Have a skill for reviewing outputs**, not only for making them. KiStack reviews Gerbers; we would review posted programs and setup sheets.
