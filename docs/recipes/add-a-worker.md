---
title: "Recipe: add a worker"
status: Current
last_updated_utc: "2026-12-22"
---

# Add a worker

A worker is an outside program, such as a CAD kernel or an analysis engine, that the harness runs but does not trust. There are two kinds, and they are added differently.

| Kind | Run by | Examples | Its answer reaches the hub |
|---|---|---|---|
| Hub worker | `lsh`, through `ProcessWorker` in `crates/harness-cli/src/worker.rs` | design rebuilds, assembly checks | as facts the hub checks again |
| Agent-side tool | Python in `python/lightspeed_agent/` | SolidCraft edits, FieldCraft studies, Specify PMI | only through `lsh` commands, as any agent's would |

## A hub worker

1. **Declare it in a JSON file.** Copy one of `python/workers/build123d-worker.example.json`, `python/workers/assembly-worker.example.json` or `python/workers/solidcraft-worker.example.json`. Keys (unknown keys are refused): `name`, `version`, `command` (the work area is added as the last argument), `pin` (files whose contents are hashed into the version), `read` (extra folders the sandbox may read), `sandbox` and `timeout_seconds`.
2. **Declare its sandbox.** `sandbox` has no default. `"macos"` runs the worker under `sandbox-exec` with no network, writing only inside its work area; it is refused on any other system. `"none"` is recorded on everything the worker produces. The customer-facing server, `lsh serve-http`, refuses an unsandboxed design or assembly worker when it can serve more than one tenant (`check_shared_design_worker` in `crates/harness-cli/src/main.rs`).
3. **Read and write the work area.** `lsh` writes `request.json` and `source/` into a fresh folder, runs the command, and reads only what the worker leaves in `out/`. `python/workers/standin_design_worker.py` is the smallest example. A worker that grows its area too far, writes past the size limit, leaves a link, or runs past its time is stopped and refused.
4. **Implement the trait if it is a new kind of job.** `ProcessWorker` implements `DesignWorker` (`crates/harness-core/src/design.rs`) and `AssemblyWorker` (`crates/harness-core/src/assembly.rs`). A new kind of worker needs a new trait in harness-core, an `impl` in `crates/harness-cli/src/worker.rs`, and a new global option in `crates/harness-cli/src/main.rs` beside `--design-worker` and `--assembly-worker`. Load it only for the commands that use it.
5. **Record who made it.** Only the files the worker rebuilt become part revisions, and the hub checks them as it checks any revision. Each result records the worker's `WorkerId`: name, version with the pinned hashes, and whether it was sandboxed. The same source and worker version must give the same digests.

Tests: unit tests at the end of `crates/harness-cli/src/worker.rs` (such as `a_pinned_file_changed_after_loading_is_refused_rather_than_run_under_the_old_version`), and end to end in `crates/harness-cli/tests/design.rs` (such as `a_failing_slow_or_misdeclared_worker_is_refused_with_its_reason` and `the_macos_sandbox_keeps_a_worker_inside_its_work_area`, which runs only on macOS). Python workers also have `python/tests/test_design_worker.py` and `python/tests/test_assembly_worker.py`.

## An agent-side tool

1. **Pin the release.** Name the exact version and the SHA-256 of the executable, as `SOLIDCRAFT_VERSION` and `SOLIDCRAFT_SHA256` in `python/lightspeed_agent/solidcraft.py`, `FIELDCRAFT_VERSION` in `python/lightspeed_agent/fieldcraft.py` and `SPECIFY_PMI_VERSION` in `python/lightspeed_agent/specify_pmi.py`. Refuse any binary whose hash is not the pin.
2. **Talk to the hub only through `lsh`.** Use `Hub` in `python/lightspeed_agent/hub.py`. Never write the hub's files.
3. **Record the engine.** Store each report as an artifact with the engine's name, version and hash, so the result can be traced to the exact release.
4. **Test without the engine, then with it.** `python/tests/test_solidcraft.py`, `python/tests/test_fieldcraft.py` and `python/tests/test_specify_pmi.py` run a fake engine by default and the real one when `LSH_SOLIDCRAFT_TEST_BIN`, `LSH_FIELDCRAFT_TEST_BIN` or `LSH_SPECIFY_PMI_TEST_BIN` names it.
5. **Add a CI job.** In `.github/workflows/python.yml`, the `solidcraft`, `fieldcraft` and `specify-pmi` jobs each download the pinned release, check it with `sha256sum -c`, set the test variable and fail if any test was skipped. Copy one.

```bash
cargo build -p harness-cli
cd python && python3 -m unittest tests.test_specify_pmi -v
```

## Docs to update

The worker's design doc: [geometry and CAD](../05-geometry-and-cad.md#kernel-choice) for CAD and PMI, [FieldCraft](../18-fieldcraft.md#how-it-connects) for analysis, and [design submissions](../19-product-development.md#design-submissions-the-text-to-cad-contract) for hub workers. The setup steps for a worker are in `python/README.md`.

## Check

```bash
bash scripts/check.sh
```
