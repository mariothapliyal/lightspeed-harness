---
title: "Decision records"
status: Current
last_updated_utc: "2026-12-23"
---

# Decision records

One short file per decision that needs Mario, numbered in the order they were raised. A record says what is decided, why, what else was considered, and whether Mario has approved it. Until he has, the record's default holds and its status is Proposed.

Most decisions so far are written inside the design documents, in their "Decisions for Mario" sections, and listed in [open questions](../14-open-questions.md). New decisions go here, and older ones move here when they are next touched.

To add one, copy [the template](0000-template.md) to the next number and fill it in.

| # | Decision | Status |
|---|---|---|
| [0001](0001-status-in-one-file.md) | Build status lives in `docs/status.toml` only | Approved |
| [0002](0002-agents-md-is-a-map.md) | `AGENTS.md` is a map of at most 150 lines | Approved |
| [0003](0003-command-catalogue.md) | `schema/commands.json` is checked in, and CI checks clients against it | Approved |
| [0004](0004-named-person-identity.md) | Bind a named person's acts to a key that person holds | Approved |
| [0005](0005-update-authenticity.md) | Prove an app update came from Lightspeed | Proposed |
| [0006](0006-live-model-proof.md) | Run the harness with a real model, and record what it costs | Proposed |
| [0007](0007-server-limits-and-sandbox.md) | Server limits, and refusing unsandboxed workers | Proposed |
| [0008](0008-qualification-export.md) | A program for a qualification step (approved and built), and taking an approval back (open) | Proposed |
| [0009](0009-quote-promises-and-mandate-totals.md) | What a quote promises, and what a mandate limits | Proposed |
