---
title: "0002: AGENTS.md is a map of at most 150 lines"
status: Approved
last_updated_utc: "2026-12-22"
---

# 0002: AGENTS.md is a map of at most 150 lines

**Raised:** 2026-12-22, in [agent-first codebase](../26-agent-first-codebase.md#2-agentsmd-as-a-map-built).
**Approved:** 2026-12-22, by Mario.

## Decision

`AGENTS.md` says what the product is, what each folder owns, the rules, the one check command and where to find the recipes, the glossary and status. It holds no status text. The docs check fails past 150 lines.

## Why

On 2026-12-21 it was about 1,400 words, of which about 1,100 were one status paragraph. An agent read a changelog before it found the rules.

## Considered

- No limit, only a convention. Rejected: the page grew one sentence per pull request before.

## Consequences

Detail moves to the design documents and the recipes, which the map links.
