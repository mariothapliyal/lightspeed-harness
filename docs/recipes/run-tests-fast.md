---
title: "Recipe: run tests fast"
status: Current
last_updated_utc: "2026-12-22"
---

# Run tests fast

`cargo test --workspace` runs everything and takes a while. While you work, run only the test you are changing, then the whole check once before you push.

## One test, one file, one crate

1. **One integration test file**: `cargo test -p <crate> --test <file> [filter]`. The file name has no `.rs`. The filter matches any part of a test's name.

   ```bash
   cargo test -p harness-core --test job stock_and_fixtures
   cargo test -p harness-cli --test job_toolpath
   ```

2. **Unit tests inside a library**: `cargo test -p <crate> --lib [filter]`. The filter matches the module path too, such as `rules::` or `event::line`.

   ```bash
   cargo test -p harness-core --lib every_implemented_command_kind
   cargo test -p harness-gateway --lib registry
   ```

3. **Unit tests inside `lsh`** (in `crates/harness-cli/src/main.rs` and `crates/harness-cli/src/worker.rs`): `cargo test -p harness-cli --bin lsh [filter]`.
4. **One crate**: `cargo test -p <crate>`. The crate names are the folder names under `crates/`.

The integration tests of `harness-cli` run the real `lsh` binary; Cargo builds it first.

## Where the tests are

| Crate | Test files in `tests/` |
|---|---|
| `harness-core` | `job.rs`, `tooling.rs`, `product.rs`, `phase0.rs` (parts, revisions, tenancy, the log), `golden.rs`, `research.rs`, `ledger.rs`, `run_lifecycle.rs`, `run_link.rs`, `gate.rs`, `autonomy.rs`, `build.rs`, `lots.rs`, `study.rs`, `sourcing.rs`, `structure.rs`, `verification.rs`, `assembly.rs`, `exchange.rs`, `design_context_preflight.rs`, `currency.rs` (what evidence still counts), `person_keys.rs` (signed acts), `slow_plans.rs`, `matrix_golden.rs`, `rollup_golden.rs` |
| `harness-cli` | `cli.rs`, `commands.rs`, `design.rs`, `golden.rs`, `job.rs`, `job_cutting.rs`, `job_dry_run.rs`, `job_editor.rs`, `job_gate.rs`, `job_setup.rs`, `job_toolpath.rs`, `order.rs`, `order_draft.rs`, `person.rs`, `run_ledger.rs`, `serve.rs`, `stock_trial.rs` |
| `harness-gateway` | `commercial.rs` (quotes, orders and mandates), `exit_proof.rs`, `http.rs`, `live_ordering.rs`, `product.rs`, `trial_limits.rs` |
| `harness-cam` | `control_behaviour.rs` (what controls do differently), `engagement.rs` (the metal each move meets), `engine.rs`, `library_tools.rs`, `lift_off.rs`, `manifest_and_plan.rs`, `post_decode_and_verify.rs`, `random_jobs.rs` (random jobs judged from the program text alone), `release_gate.rs`, `release_gate_conditions.rs` |
| `harness-kinematics` | `kinematics.rs`, `random_moves.rs`, `stock.rs`, `verify.rs` |
| `harness-geometry` | `design.rs`, `measure.rs`, `phase1.rs`, `phase2.rs`, `quoting_parts.rs` |
| `harness-cutting`, `harness-measurements`, `harness-experiment-design` | `cutting.rs`, `readers.rs`, `design.rs` |

Three tests draw the same random cases on every run: `random_jobs.rs` and `engagement.rs` of `harness-cam`, and `random_moves.rs` of `harness-kinematics`. After a change to the planner, the post or the reader, run more of the first two once: `CAM_RANDOM_JOBS=2000 cargo test -p harness-cam --test random_jobs`.

Shared helpers are in `tests/common/` of `harness-core`, `harness-cli`, `harness-gateway` and `harness-cam`, such as `crates/harness-core/tests/common/mod.rs` and `crates/harness-cli/tests/common/mod.rs`. Tests of the worker sandbox (`sandbox-exec`) run only on macOS; CI runs the workspace on macOS too.

## Python

The Python tests drive the real `lsh`, so build it first from the repository root, then run the suite, one module or one class from `python/`:

```bash
cargo build -p harness-cli
cd python
python3 -m unittest discover -t . -s tests
python3 -m unittest tests.test_hub
python3 -m unittest tests.test_hub.Timeout
```

`LSH_BIN` points the tests at another `lsh` (`python/tests/support.py`). Tests of a pinned engine skip unless its `LSH_*_TEST_BIN` variable is set ([add a worker](add-a-worker.md)).

## The Mac app's Swift, without a Mac

```bash
cargo build -p harness-cli
bash scripts/check_swift.sh --fast
bash scripts/check_swift.sh
```

It needs Swift 6 for Linux (`SWIFTC` names the compiler when it is not on the `PATH`). `--fast` checks the types of everything under `macos/`, the screens and the app's own test too, in under a minute. The full run also checks them for data races, then builds the client and the models and runs their smoke test against `lsh`, in about three minutes. Apple's modules are stood in for by [scripts/swift_on_linux/apple/](../../scripts/swift_on_linux/apple/README.md): that page says what a pass proves and what to do when a stand-in is missing.

## Docs

```bash
python3 scripts/check_docs.py
python3 -m unittest discover -s scripts -p "test_*.py"
```

## When a test asks you to write something

- **`engine_revision_names_the_source`** (`crates/harness-cam/tests/engine.rs`) hashes every `.rs` file under `src/` of `harness-cam`, `harness-cutting` and `harness-kinematics`. Any byte changed there, a comment or formatting too, fails it. Add the next entry to `ENGINE_REVISIONS` in `crates/harness-cam/src/engine_revision.rs` with the digest the failure prints, and a comment saying what changed.
- **`the_checked_in_catalogue_matches_lsh`** (`crates/harness-cli/tests/commands.rs`): `LSH_BLESS=1 cargo test -p harness-cli --test commands`, then read the diff of `schema/commands.json`.
- **`the_job_fixtures_are_current`** (`crates/harness-cam/tests/engine.rs`): `LSH_WRITE_FIXTURES=1`. The matrix and roll-up goldens in `crates/harness-core/tests/fixtures/`: `LSH_BLESS_MATRIX=1` and `LSH_BLESS_ROLLUP=1`.
- Never write `crates/harness-core/tests/fixtures/golden-v1` again: it is an old workspace that must keep loading ([add an event kind](add-an-event-kind.md)).

Read the diff of anything rewritten before you commit it.

## Everything CI runs

```bash
bash scripts/check.sh
bash scripts/check.sh --fast harness-core
bash scripts/check.sh --python
```

`bash scripts/check.sh` runs what the `rust` and `docs` workflows run on Linux, in the same order, and stops at the first failure. `--fast <crate>` runs format, clippy and tests of that crate only, for quick feedback. `--python` also builds `lsh` and runs the Python suite. Run the full check once before you push; it does not run the macOS job, the Mac app or the pinned-engine jobs. CI itself is `.github/workflows/rust.yml`, `.github/workflows/python.yml`, `.github/workflows/docs.yml`, `.github/workflows/swift.yml` and `.github/workflows/mac-app.yml`.
