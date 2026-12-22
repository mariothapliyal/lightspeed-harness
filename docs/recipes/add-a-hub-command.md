---
title: "Recipe: add a hub command"
status: Current
last_updated_utc: "2026-12-22"
---

# Add a hub command

Every change goes through the hub as a typed command. The hub plans it against the tenant's state, writes its events, and answers with one result shape. A refused command writes nothing. Two worked examples to copy: `job.toolpath` (a read) and `job.declare_stock` (a write).

## Steps

1. **Add the variant.** `Command` in `crates/harness-core/src/hub.rs` holds one variant per domain: `JobCommand` (`crates/harness-core/src/job.rs`), `ToolingCommand` (`crates/harness-core/src/tooling.rs`), `OrderCommand` (`crates/harness-core/src/order.rs`), `AuthCommand` (`crates/harness-core/src/auth.rs`), `ProductCommand`, `ResearchCommand` and `LedgerCommand`. Add your variant to the domain's enum.
2. **Name it once.** Add `"domain.verb"` to the domain's command name list, which gives both `kind()` and `COMMAND_KINDS`. For jobs, tooling, orders and auth it is the `command_names!` block in the domain file above. For product, research and ledger commands, and the top-level ones, it is the `command_kinds!` list in `crates/harness-core/src/hub.rs`. Run ledger procedures and gateway tools store this name, so never rename one.
3. **Say what it touches.** A command that writes nothing has `reads` after its name in that list (`Self::List => "job.list" reads,`). It is then planned without the tenant lock, asks nobody for a signature, and is marked read-only for agents. A command that reads the shop tenant goes in `reads_shop` (for jobs, `JobCommand::reads_shop`).
4. **Plan it.** `Hub::plan` sends each domain to its planner: jobs to `plan_job` in `crates/harness-core/src/hub/job_commands.rs` (records in `crates/harness-core/src/hub/job_record_commands.rs`), orders to `crates/harness-core/src/hub/order_commands.rs`, auth to `crates/harness-core/src/hub/auth_commands.rs`. Tooling, research, ledger and product plan in their own module (`ToolingState::plan` and so on). A planner reads `TenantState` and returns a `Plan`: `Plan::new(result)`, `.event(kind)` per event, and `add_artifact` for bytes to store. Planning may run more than once on a copy of the state, so it must not write anything itself.
5. **Refuse plainly.** Return `Plan::new(ToolResult::refusal(summary, hint))`, or `Err(Error::invalid(what, why))`, which the hub turns into a refusal. Either way nothing is written.
6. **Check who may run it.** `lsh` always runs as `Role::Staff`; the customer role comes only from a gateway credential. Job and tooling commands already refuse customers in `Hub::plan`. A shop declaration must run in the shop tenant: compare `self.shop` with `context.tenant` and answer with `not_the_shop`, as `JobCommand::DeclareStock` does. A named person's act needs an approver in the tenant's sourcing policy (`state.products.sourcing.is_approver`); for a job record also return its action from `JobEvent::named_action`, so replay checks it too.
7. **Add events.** A new kind of event: follow [add an event kind](add-an-event-kind.md). At commit, `commit_plan` runs `TenantState::check_limits` and applies every event to a trial state before it appends them all in one batch.
8. **Shape the answer.** `ToolResult` in `crates/harness-core/src/result.rs`: `ok`, `summary` (one or two sentences), `artifacts`, `findings`, `next_actions` (name the next hub command, as in "Run it with job.run."), `recovery_hint` (on a refusal: the cause and a safe way forward) and `metadata` (ids and digests; the commit adds `event_seq` and `event_digest`). Build it with `success`, `refusal`, `.artifact`, `.next` and `.meta`. Put `"passed": false` in `metadata` for a check that ran and did not pass: `lsh` then exits 3. A refusal exits 1.
9. **Add the `lsh` subcommand.** Jobs, tooling, orders, auth and runs have a module each: `crates/harness-cli/src/job.rs`, `crates/harness-cli/src/tooling.rs`, `crates/harness-cli/src/order.rs`, `crates/harness-cli/src/auth.rs`, `crates/harness-cli/src/run_ledger.rs`. Everything else is in `crates/harness-cli/src/main.rs`. Add a variant to the clap `Action` enum (its doc comment is the help text) and map it to the command in the module's `request` (`to_command` in `auth.rs`). Read files with `read_bounded`.
10. **Update callers that need it.** Python calls `lsh` through `Hub` in `python/lightspeed_agent/hub.py`; the Mac app through `HarnessClient` in `macos/Harness.swift` ([add a Mac screen](add-a-mac-screen.md)).

## Tests to add

- **Hub rules**, in the domain's file under `crates/harness-core/tests/`, such as `crates/harness-core/tests/job.rs` or `crates/harness-core/tests/tooling.rs`. Helpers `ok`, `refused` and `seq` are in `crates/harness-core/tests/common/mod.rs`. Prove the success and its events, that each refusal leaves `seq` unchanged, and that `hub.verify(&tenant)` rebuilds the same state from the log.
- **`lsh` end to end**, in `crates/harness-cli/tests/`, with `Lsh` from `crates/harness-cli/tests/common/mod.rs`: `Lsh::new()`, `lsh.ok(tenant, args)`, `lsh.run(tenant, args)` for the exit code and JSON, and `shop(&lsh)` for the shop records the job fixtures name. `crates/harness-cli/tests/job_toolpath.rs` is a short example.
- The name test runs on its own: `every_implemented_command_kind_is_known_and_unique` in `crates/harness-core/src/hub.rs`.
- The command catalogue: `lsh commands` lists every `lsh` command and flag, hub command and gateway tool, and `crates/harness-cli/tests/commands.rs` compares it with `schema/commands.json`. After the change, rewrite that file with `LSH_BLESS=1 cargo test -p harness-cli --test commands`, read the diff, and commit it.

```bash
cargo test -p harness-core --test job
cargo test -p harness-cli --test job_toolpath
cargo test -p harness-core --lib every_implemented_command_kind
LSH_BLESS=1 cargo test -p harness-cli --test commands
```

## Docs to update

- The commands section of the domain's design doc, such as [jobs: commands and reads](../21-jobs-and-setup-sheets.md#commands-and-reads) or [tool management: commands](../20-tool-management.md#commands).
- `docs/status.toml` when a plan step changes state.
- To offer it to outside agents, follow [expose a command to outside agents](expose-to-outside-agents.md).

## Check

```bash
bash scripts/check.sh
```
