---
title: "Agent-first codebase"
status: Proposed
last_updated_utc: "2026-12-22"
---

# Agent-first codebase

Most changes to this repository are made by AI agents. This plan makes the repository easy for an agent to understand, change and check, without reading a changelog first. It is part 4 of the December 2026 review. Steps 1 to 12, 14 and 18 are built, and 16 is started. Steps 13, 15 and 17 are planned: some wait for a decision. The plan is not final until Mario approves it.

## The problem

An agent arriving today reads a long status paragraph, not a map.

- `AGENTS.md` was 1,386 words, and 1,114 of them, everything before its rules, were status.
- Status was written in four places (`AGENTS.md`, `README.md`, `docs/README.md` and the roadmap), and they disagreed. Three features were still "built on branch" after they merged (PRs 99, 100 and 103). `README.md` said `harness-cam` was not wired into `lsh`; it is, through `lsh job export`.
- `README.md`'s document table stopped at 19 of 25 documents.
- The docs check (`scripts/check_docs.py`) checked frontmatter and links only, so none of this failed.
- Adding one hub command meant editing a name in two hand-written lists (`kind()` and `COMMAND_KINDS`) with no test tying them together.
- Nothing listed every `lsh` command in one place. The Python agent and the Mac app call `lsh` with hand-written arguments, so a renamed flag fails only at run time.
- One test failed when run as root, which is how most cloud agents run.
- There was no single command that runs what CI runs.

## Principles

1. **Write each fact once.** Status lives in one file. Lists that code can derive are derived.
2. **A check catches each lie.** If a fact can go stale, a check in CI says so.
3. **One command, trusted.** An agent runs one script and trusts its answer.
4. **Maps before diaries.** The first page an agent reads says where things are and how to change them.

## Steps

Each step says what changes and how we know it is done. "Built" means built and tested in this change.

### 1. One status file (built)

- `docs/status.toml` holds every area's status: area, document, steps, state, approval, pull requests and date.
- `scripts/status.py` renders it into a table between `<!-- status:begin -->` and `<!-- status:end -->` in `README.md` and `docs/README.md`. `--check` fails when a rendered table differs from the file.
- A document's frontmatter `status` is one word from a short list: `Current`, `Approved`, `Proposed`, `Draft` or `Superseded`. The detail is in `docs/status.toml`.
- Done when: CI runs `scripts/status.py --check`, and changing a row without re-rendering fails it.

### 2. `AGENTS.md` as a map (built)

At most 150 lines: what the product is in two sentences, what each crate and folder owns, the rules, the one check command, links to the recipes and the glossary, and where status lives. No status text.

Done when: the docs check fails if `AGENTS.md` passes 150 lines or names a branch.

### 3. One check command (built)

`scripts/check.sh` runs what the Linux `rust` and `docs` workflows run, in the same order, with `--locked`: format, clippy with warnings as errors, the Rust tests (which include the catalogue snapshot), the docs check, the status check, the client check, and the scripts' own tests. It does not run the macOS Rust job, the Mac app build or the pinned-engine Python jobs. Options:

- `--fast <crate>`: format, clippy and tests for one crate only, for quick feedback while working.
- `--python`: also builds `lsh` and runs the Python suite.

Done when: `bash scripts/check.sh` passes on a clean checkout, and the `docs` workflow runs the same docs steps.

### 4. A docs check that catches lies (built)

`scripts/check_docs.py` also checks:

- every `docs/NN-*.md` appears in the reading order in `docs/README.md`
- no branch name (`feat/…`, `fix/…`, `claude/…`, "on branch") appears in `AGENTS.md`, `README.md`, `docs/README.md` or `docs/status.toml`
- every backticked path that starts with a top-level folder of this repository (`crates/`, `docs/`, `python/`, `macos/`, `scripts/`, `.github/`, `.claude/`) exists, in every Markdown file except `docs/research/` (whose paths are other repositories'). A design document names a file it only plans without backticks
- `last_updated_utc` is a real date
- frontmatter `status` is one of the allowed words
- `AGENTS.md` has at most 150 lines

Each check has a test in `scripts/test_check_docs.py`. Paths that were already wrong in the docs are fixed in this change.

### 5. Command names written once (built)

Each domain's `kind()` and `COMMAND_KINDS` come from one macro list, so a name is written once. A test checks every hub command name is known and unique, for every domain.

### 6. A command catalogue (built: first part)

`lsh commands` prints, as JSON, from the code itself:

- every `lsh` command and subcommand, with each argument's name, flags, whether it is required, whether it repeats, and its allowed values
- every hub command name
- every tool the gateway offers to outside agents, with its input schema
- the one result shape every hub command returns

A snapshot, `schema/commands.json`, is checked in (`crates/harness-cli/tests/commands.rs`). A test fails when the snapshot is stale; `LSH_BLESS=1` rewrites it. `scripts/check_clients.py` reads the snapshot and checks that every `lsh` call written in `python/` and `macos/` uses a real command and real flags, so a renamed flag fails in CI, not at a customer. It reads source as text: a call whose words are built at run time is skipped. On its first run it found nothing wrong in 23 Python and 91 Swift calls, after a bug in the catalogue itself (it hid any argument named `version`) was fixed.

Not built yet (step 13): JSON Schemas for every command's result, and Swift and Python types generated from them.

### 7. Recipes (built)

Short how-tos in `docs/recipes/`, each naming the exact files and the test to add:

- add a hub command
- add an event kind
- expose a command to outside agents
- add a Mac screen
- add a worker
- run one test, and the fast feedback loop

The docs check keeps their file paths true.

### 8. A glossary (built)

`docs/glossary.md`: hub, tenant, shop tenant, revision, artifact, evidence, finding, DFM, PMI, MHS, setup sheet, release gate, mandate, work offset, engine revision, and the outside engines (SolidCraft, FieldCraft, Specify PMI).

### 9. Decision records (built: the folder and first records)

`docs/decisions/` holds short numbered records (`0001-…md`): the decision, why, what else was considered, and the approval date or "pending". The decisions already written inside design documents move here over time; this change adds the folder, its template and the records this plan needs.

### 10. A changelog (built)

`CHANGELOG.md`, one section per release, with an "Unreleased" section at the top. Each pull request adds a line.

### 11. Tests that pass where agents run (built)

- `a_worker_that_hides_a_folder_from_the_size_check_is_stopped` expected "cannot read". Run as root, the worker can read the hidden folder, so it is stopped for its size instead. The worker is stopped either way, which is what matters. The test now accepts either reason when the process can list any folder.
- The Python suite chose `target/release/lsh` over `target/debug/lsh` whenever both existed, so a stale release build hid a fresh debug build, and a test failed against code from before the change. It now runs the newer of the two (`default_lsh_binary` in `python/lightspeed_agent/agent_conversion.py`).

### 12. Git hygiene (built: template and style)

- A pull request template with "What changed", "Why", "What was run" (with the commit) and "Acceptance criteria", mirroring the rule in `AGENTS.md`.
- One commit style, in `AGENTS.md`: a short imperative subject of at most 72 characters, then why.
- A size guideline: about 1,000 changed lines per pull request, not counting fixtures.

### 13. Generated clients (not started)

Derive JSON Schema for every command's input and result from the Rust types, add them to the catalogue, and generate the Swift models and a typed Python client from it. CI fails when generated code is stale. The Mac app reads about 530 JSON keys through about 1,300 hand-written lookups with forgiving defaults, so this is the biggest remaining drift risk. It touches most of `macos/HarnessModels.swift`, which cannot be built on Linux, so it needs a Mac to land safely.

### 14. Swift checks on Linux (built)

`bash scripts/check_swift.sh` checks the Mac app without a Mac, in about three minutes: it compiles the screens (`macos/App/`) and the app's own test against stand-ins for Apple's modules, builds the client and the models (`macos/Harness.swift`, `macos/HarnessModels.swift`), and runs their smoke test (`macos/HarnessSmokeTest.swift`) against a Linux `lsh`. `--fast` stops after the types, in under a minute. The `swift` workflow runs it on every pull request with a pinned toolchain.

- Apple's modules that the client uses (CryptoKit, Darwin, CoreGraphics, UniformTypeIdentifiers) are stood in for by small files in `scripts/swift_on_linux/`, with real SHA-256 and P-256. They are never part of the app.
- SwiftUI, AppKit and the other modules only the screens use are declared, with no behaviour, in `scripts/swift_on_linux/apple/`. A pass proves that the app agrees with itself: labels, types, switches, optionals and actors. It does not prove that Apple's side is as declared, that a name exists on macOS 13, or how anything looks. [Its page](../scripts/swift_on_linux/apple/README.md) lists what is left to a Mac and how to add a declaration.
- What needs the app itself, its store, views and updater, is in `macos/HarnessAppTest.swift` and runs only on a Mac. So do the Design tab's flows, which need the bundled editor and worker, and a few checks marked `#if !os(Linux)`.
- The Mac app workflow still builds the app with Apple's SDK, and is the only one that does.

Each part found compile errors on its first run that until then only a Mac could have shown: two in the client's test, and four in the app, two of them where two branches met.

### 15. Smaller documents and test files (not started)

- Split each large design document into a short design page with a 10-line "true today" box, and a build log of pull request links. `docs/19-product-development.md` (about 37,000 words) and `docs/21-jobs-and-setup-sheets.md` (about 28,000) first.
- Split the largest test files by behaviour (`crates/harness-cli/tests/job.rs`).
- Adopt `cargo nextest` in CI once it is installed there.

### 16. Fewer hand-kept lists (started)

Whether a command only reads is now said once, by the word `reads` after its name, where the compiler sees every command. Before, it was in four lists: the hub's, the orders' and the credentials' `is_read_only`, and `tool_annotations` in the gateway.

Adding one hub command still touches about four lists kept by hand: `reads_shop` in `crates/harness-core/src/hub.rs`, a metadata schema in `crates/harness-gateway/src/tool_output.rs`, the ordered tool list in `crates/harness-gateway/tests/exit_proof.rs`, and `STAFF_TOOLS` or `NEVER_TOOLS` in `crates/harness-gateway/tests/product.rs`. A Mac page touches about five: `Route` in `macos/App/Store.swift`, the page switch, sidebar and menu in `macos/App/LightspeedHarness.swift`, `NavItem.all` in `macos/App/Shells.swift` and `LaunchTarget.Page` in `macos/HarnessModels.swift`. Each should come from one list, or have a test that names the one that was missed.

### 17. One identity per person in git (not started)

A `.mailmap` so each person's commits show under one name. It needs the owner to choose the name and address to keep.

### 18. Work in parallel (built)

Several agents changed the repository at once in December 2026, and nearly every serious fault of the last review sat where two of them met. [Work in parallel](recipes/work-in-parallel.md) says how to split the work, what to expect in the merge, and what to look for afterwards. The docs check now also fails when a crate has a test file that [run tests fast](recipes/run-tests-fast.md) does not name: that table had gone stale.

## Decisions for Mario

1. Status in `docs/status.toml`, rendered into the READMEs, with one-word frontmatter statuses. Approved 2026-12-22 ([0001](decisions/0001-status-in-one-file.md)).
2. `AGENTS.md` limited to 150 lines, with no status text. Approved 2026-12-22 ([0002](decisions/0002-agents-md-is-a-map.md)).
3. The docs check fails on branch names in status text and on backticked paths that do not exist.
4. The command catalogue snapshot `schema/commands.json`, and CI failing when a Python or Swift `lsh` call names a command or flag that does not exist. Approved 2026-12-22 ([0003](decisions/0003-command-catalogue.md)).
5. Whether to generate the Swift models from schemas (step 13), which changes how the app reads every answer.
6. Which name and address `.mailmap` should keep (step 17).

## Limits

- `scripts/check_clients.py` reads the Swift source as text. `scripts/check_swift.sh` builds the client; it only checks the types of the screens, against declarations written by hand.
- The catalogue lists commands and arguments; it does not yet describe what each command returns, beyond the shared result shape.
