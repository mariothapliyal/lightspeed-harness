---
title: "Recipe: work in parallel"
status: Current
last_updated_utc: "2026-12-22"
---

# Work in parallel

Use this when several agents change the repository at once. It worked for about 200 commits in one day in December 2026. What went wrong there went wrong where two agents' work met, so most of this page is about that.

## Before anyone starts

1. **Split by area, not by finding.** One agent owns `crates/harness-cam`, another `crates/harness-core/src/job/`, and so on. Tell each which files the others are changing.
2. **Give each its own worktree and target folder**: `git worktree add --detach <folder> <commit>`, with `CARGO_TARGET_DIR` inside it and `CARGO_BUILD_JOBS` low enough for all of them. A target folder takes several gigabytes; delete it when done.
3. **Ask each for one commit per concern**, with what was run in the message. Small commits are what makes the merge possible.
4. **Name the rules two of them need.** If two agents must know whether evidence still counts, one writes the rule and the other calls it.

## Merging

Cherry-pick each agent's commits in order onto one branch, and build after each agent. Expect these:

| File | What to do |
|---|---|
| `CHANGELOG.md` | Keep both sides. |
| `crates/harness-cam/src/engine_revision.rs` | One entry for each agent, in merge order. Take the digest from the failing test, never from either side. |
| `schema/commands.json` | Do not merge it. Write it again ([run tests fast](run-tests-fast.md#when-a-test-asks-you-to-write-something)). |
| A command list in `hub.rs`, `job.rs`, `order.rs` | Keep both lines, and `reads` where the command only reads. |
| `docs/status.toml` | Merge the rows, then `python3 scripts/status.py`. |

A merge without conflicts is not a merge that is right. Of seven tests that failed once all parts were together, none was in a file with a conflict.

## After merging, look at the seams

Run `bash scripts/check.sh --python` and `bash scripts/check_swift.sh`. Then have the merged result reviewed by agents that did not write it, one for each area, and ask them for these first:

- **One rule in two places.** Two agents each wrote how to tell an old requirements check, and they disagreed.
- **A new way to change something that an older rule does not know.** A part could be taken out of a tested unit, and the rule that ends a test's result knew only substitutions.
- **A caller of something that now refuses more**, or in another order. An app still explained a refusal the hub no longer gives.
- **A guard whose reason moved.** Signing let others write meanwhile; an approval, written by someone else that day, took its meaning from its place in the log.
- **A sentence that was true this morning**: a help text, a setup sheet, a page.

Ask for a finding only with steps that show it. Give the finding back to the agent that found it: it already knows how the fault behaves, and can tell when it is gone.

## Mistakes to avoid

- Do not remove a worktree that an agent may still be reading. Ask, or wait for its report.
- Do not stop programs by name. Another agent's test has the same name as yours.
- Do not put helper scripts in a shared folder under a common name: one agent's `msg.sh` was run by another.
