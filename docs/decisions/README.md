---
title: "Decision records"
status: Current
last_updated_utc: "2026-12-22"
---

# Decision records

One short file per decision that needs Mario, numbered in the order they were raised. A record says what is decided, why, what else was considered, and whether Mario has approved it. Until he has, the record's default holds and its status is Proposed.

Most decisions so far are written inside the design documents, in their "Decisions for Mario" sections, and listed in [open questions](../14-open-questions.md). New decisions go here, and older ones move here when they are next touched.

To add one, copy [the template](0000-template.md) to the next number and fill it in.

| # | Decision | Status |
|---|---|---|
| [0001](0001-status-in-one-file.md) | Build status lives in `docs/status.toml` only | Proposed |
| [0002](0002-agents-md-is-a-map.md) | `AGENTS.md` is a map of at most 150 lines | Proposed |
| [0003](0003-command-catalogue.md) | `schema/commands.json` is checked in, and CI checks clients against it | Proposed |
