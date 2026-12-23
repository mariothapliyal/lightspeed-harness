---
title: "0001: Build status lives in docs/status.toml only"
status: Approved
last_updated_utc: "2026-12-22"
---

# 0001: Build status lives in docs/status.toml only

**Raised:** 2026-12-22, in [agent-first codebase](../26-agent-first-codebase.md#1-one-status-file-built).
**Approved:** 2026-12-22, by Mario.

## Decision

What is built, and what is not, is written in one file, `docs/status.toml`. `scripts/status.py` copies it into a table in `README.md` and `docs/README.md`, and CI fails when a table differs from the file. A document's frontmatter `status` is one word: Current, Approved, Proposed, Draft or Superseded. The pages an agent reads first name no branch.

## Why

Status was written in four places and they disagreed. On 2026-12-21, `AGENTS.md` said three features were "built on branch" after PRs 99, 100 and 103 merged them, and `README.md` said `harness-cam` was not wired into `lsh` when `lsh job export` used it. Nothing checked any of it.

## Considered

- Keep the paragraphs and add a docs check for branch names only. Rejected: the paragraphs would still disagree with each other.
- Generate status from git history. Rejected: a merged pull request does not say whether a step is finished, or what its decisions are.

## Consequences

A pull request that finishes a step edits one row and runs `python3 scripts/status.py`. The design documents keep their build logs, which may name the branch a step was built on.
