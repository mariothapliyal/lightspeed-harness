---
title: "Recipe: add an event kind"
status: Current
last_updated_utc: "2026-12-22"
---

# Add an event kind

An event is a fact appended to a tenant's log. The log is a hash chain and is never edited, so every event ever written must stay readable for good. State is only what replaying the log gives ([the event log on disk](../03-data-model.md#the-event-log-on-disk)).

## Steps

1. **Add the variant to the domain's event enum, not to `EventKind`.** `EventKind` in `crates/harness-core/src/event.rs` wraps each domain in one variant: `Job { record }` holds a `JobEvent` (`crates/harness-core/src/job/records.rs`), `Tooling { record }` a `ToolingEvent` (`crates/harness-core/src/tooling.rs`), and so on for `OrderEvent`, `AuthEvent`, `ProductEvent`, `ResearchEvent` and `LedgerEvent`. A new top-level variant is only for a new domain.
2. **Pick names you will keep.** Names go into the stored JSON as written: `EventKind` is tagged by `type`, and `JobEvent` by `kind`, both in snake case. The Mac app reads these names on its Activity page (`LedgerEvent` in `macos/HarnessModels.swift`). Store ids and content digests, not copies of other records.
3. **Admission limits.** Size and text limits go in the domain's `check_limits`, such as `JobState::check_limits`, which `TenantState::check_limits` in `crates/harness-core/src/state.rs` calls. They run only when a command arrives (`commit_plan` in `crates/harness-core/src/hub.rs`), never on replay. Inside shared checks, use `rules::over` and `rules::bad_text` from `crates/harness-core/src/rules.rs`: both are false on replay. So a limit can be tightened later and old logs still read.
4. **Replay rules.** What keeps the state whole goes in the domain's `check`, such as `JobState::check`: ids that are hashes, references to records that exist, the order of a record's life, and named-person and time rules. These run both on a new command and on every replay (`TenantState::apply`, under `Rules::Replay`).
5. **Who may write it.** If only a named person may write the event, check the actor in the domain's `check_actor` (for jobs, `JobState::check_actor` with `JobEvent::named_action`). `TenantState::apply_entry` runs it on write and on replay, so a forged log is refused.
6. **Apply it.** Change state in the domain's `apply`, such as `JobState::apply`, reached from `TenantState::apply_kind_with_context`. Apply only; check first. If the event names artifacts that must still be readable, list them in the domain's `artifacts()` (as `JobEvent::artifacts` does) so `commit_plan` verifies them before it appends.
7. **Emit it** from a planner: `Plan::new(result).event(EventKind::Job { record: JobEvent::... })` ([add a hub command](add-a-hub-command.md)).

## Keep old logs readable

- **Never rename or remove a field of a stored event, and never rename a variant.** Old lines would stop reading into the types.
- **A new field on an existing event** must read from old lines: `#[serde(default, skip_serializing_if = "Option::is_none")]` (or `Vec::is_empty`), as in `crates/harness-core/src/job/records.rs`.
- **The digest is checked over the JSON as stored**, never over today's types written out again (`crates/harness-core/src/event/line.rs`). So a type change cannot break an old digest, but a field the types drop would silently lose data.
- **A change old lines cannot take with a default** needs a new format: raise `EVENT_FORMAT` and add one function to `UPGRADES` in `crates/harness-core/src/event/line.rs` that turns a body of the old format into the new one. Each upgrade is kept for good. Its tests are in the same file, such as `upgrades_run_in_order_from_the_entrys_own_format` and `the_upgrades_end_at_the_current_format`.
- **Golden logs.** `crates/harness-core/tests/fixtures/golden-v1` was written once by an earlier `lsh`, in format 1. Never write it again and never edit it (`golden-v1.seed.py` is kept only as a record). `crates/harness-core/tests/golden.rs` and `crates/harness-cli/tests/golden.rs` replay it and check its heads byte for byte.

## Tests to add

- **Write and read back**: the command that emits it, then `hub.verify(&tenant)` gives the same state. Put it in the domain's file, such as `crates/harness-core/tests/job.rs`.
- **A forged event fails replay**: append it straight to the log with `FsEventLog::new(root).append_all(...)`, bypassing the hub's checks, then show `hub.verify` refuses it. Examples: `verify_derives_each_result_from_its_stored_reports_again` in `crates/harness-core/tests/job.rs`, and the `append_forged` helper in `crates/harness-core/tests/common/mod.rs`.
- **A limit is admission only**: an over-limit event appended straight to the log still replays, while the command is refused. Example: `historical_events_exceeding_new_metadata_limits_still_replay` in `crates/harness-core/tests/phase0.rs`.

```bash
cargo test -p harness-core --test golden
cargo test -p harness-core --lib event::line
```

## Docs to update

The records table of the domain's design doc, such as [jobs: records](../21-jobs-and-setup-sheets.md#records), and [the core records](../03-data-model.md#core-records) for a new domain.

## Check

```bash
bash scripts/check.sh
```
