# Guide for AI agents

This repository is the Lightspeed engineering-agent harness, a standalone product of Lightspeed Metal Limited. It lets AI agents and people design, check, quote, plan and release machined parts, and develop whole products, with every result tied to evidence.

This page is a map. What is built, and what is not, is kept in one place: [docs/status.toml](docs/status.toml), shown as a table in [README.md](README.md#status). No real model, machine, controller or FieldCraft run has been used ([limits of proof](docs/19-product-development.md#limits-of-proof)).

## Start here

1. Read [docs/README.md](docs/README.md): what a harness is, and the design documents in reading order.
2. Read the design document for the area you are changing (the status table links each one).
3. Find how to make your kind of change in [docs/recipes/](docs/recipes/README.md).
4. Look up a word in the [glossary](docs/glossary.md).
5. Run `bash scripts/check.sh` before you push. It runs what the `rust` and `docs` workflows run on Linux.

## Where things are

| Folder | What it owns |
|---|---|
| `crates/harness-core` | The hub, the only way to change anything: typed commands, the append-only hash-chained event log per tenant, state rebuilt by replay, content-addressed artifacts, and every domain's records (parts, quotes, orders, tooling, jobs, products, designs, the run ledger, R&D) |
| `crates/harness-geometry` | Reads STEP and STL, checks the solid, measures it, finds features, draws SVG views |
| `crates/harness-kinematics` | Declared machines and tools, forward and inverse kinematics, the multi-axis move verifier |
| `crates/harness-cam` | The 3-axis CAM engine: job manifest compiler, planners, move-by-move verification, ISO RS-274 post, an independent reader of the program, and the release gate's checks |
| `crates/harness-cutting` | Cutting maths: chip thickness, forces, spindle power and torque, tool deflection |
| `crates/harness-measurements` | Reads measurement and simulation reports into named values with units |
| `crates/harness-experiment-design` | Expands a parameter grid into a bounded list of experiment arms |
| `crates/harness-gateway` | The tools outside agents call, over MCP (stdio) and HTTP with bearer tokens |
| `crates/harness-cli` | `lsh`, the command-line client for the hub and launcher of both gateway transports; also runs outside workers in a sandbox |
| `python/` | The agent side: the R&D runner, the run ledger client, agent conversion suites, and the SolidCraft, FieldCraft, Specify PMI and build123d workers. All of it calls `lsh` |
| `macos/` | The Mac app (SwiftUI) over `lsh`. Its screens are in `macos/App/`; `macos/HarnessModels.swift` reads `lsh` answers |
| `docs/` | Design documents (numbered), [recipes](docs/recipes/README.md), the [glossary](docs/glossary.md), [decisions](docs/decisions/README.md), research |
| `scripts/` | The one check command, the docs and status checks, Mac app build and test scripts |
| `schema/` | `schema/commands.json`: every `lsh` command and flag, hub command and gateway tool, written by `lsh commands` |
| `.claude/skills/` | The run skill: builds `lsh` and the Mac app, seeds a sample workspace, opens a screen and takes screenshots |

How a change flows: a caller (`lsh`, the gateway, the Mac app through `lsh`, a Python agent through `lsh`) sends a typed command to the hub. The hub checks it against the tenant's state, appends events, and returns one result shape (`ok`, `summary`, `findings`, `artifacts`, `next_actions`, `recovery_hint`, `metadata`). Reads change nothing. Workers (geometry, design, analysis) run outside the hub and their outputs come back as artifacts and evidence.

## Rules

- Read [docs/README.md](docs/README.md) first. Design decisions are not final until Mario approves them.
- State only what was observed. Say whether code was run or only read, and give the commit.
- Share only links that were opened and confirmed real.
- The harness is customer-agnostic, from hobbyists to industry professionals. Do not design for, or name, a guessed customer segment.
- Any costing shows all costs, ex GST first with incl GST alongside.
- Every document under `docs/` starts with YAML frontmatter: `title`, `status`, `last_updated_utc`. `status` is one word: Current, Approved, Proposed, Draft or Superseded. Build status goes in [docs/status.toml](docs/status.toml), then `python3 scripts/status.py` copies it into the READMEs.
- Production Rust code never panics: no `unwrap`, `expect`, `panic` or `unsafe` outside tests. Clippy enforces this.
- Nothing is edited in place and every record has a tenant. State changes only by appending an event through the hub.
- A stored event is read forever: never rename or remove a field of one. The golden workspace tests (`crates/harness-core/tests/golden.rs`) fail if old logs stop reading.
- Tests come with the change and fail without it.
- Any change to `crates/harness-cam`, `crates/harness-cutting` or `crates/harness-kinematics` source needs a new engine revision in `crates/harness-cam/src/engine_revision.rs`; the failing test `engine_revision_names_the_source` prints the digest.
- The Mac app (`macos/`) has six interface themes. **Studio is the primary theme and the default: every UI change must be built, checked and polished in Studio, light and dark.** The other five (Drawing sheet, Workstation, Inspection report, Field console, Watch station) are secondary; they share Studio's screens and differ only in `ThemeSpec` tokens, navigation shell and viewport style, so keep new screens shared rather than per-theme. Engineering UI stays sober: no glow, colour only for meaning. For changes under `macos/`, run `bash scripts/check_swift.sh` anywhere, and on a Mac `bash scripts/build_mac_app.sh` then `bash scripts/test_mac_app.sh`.
- Changes land through pull requests. Before pushing, run `bash scripts/check.sh` (it runs `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, the docs and status checks and their tests, and the command catalogue check). For changes under `python/`, run `bash scripts/check.sh --python`, which also builds `lsh` and runs `python3 -m unittest discover -t . -s tests` from `python/`.

## Checking a change

| Command | What it runs |
|---|---|
| `bash scripts/check.sh` | What the `rust` and `docs` workflows run on Linux, in the same order |
| `bash scripts/check.sh --fast harness-cam` | Format, clippy and tests of one crate, for quick feedback while working |
| `bash scripts/check.sh --python` | Also builds `lsh` and runs the Python suite (the `python` workflow's first job) |
| `bash scripts/check_swift.sh` | Without a Mac: compiles the Mac app's screens and its test against stand-ins for Apple's modules, builds the client and models, and runs their smoke test against `lsh`. `--fast` only checks types |
| `cargo test -p harness-core --test golden` | One test file |
| `cargo test -p harness-cli --test job -- gate` | Tests in one file whose names contain a word |

[Run tests fast](docs/recipes/run-tests-fast.md) lists the test files of each crate. A test that needs a Mac, a pinned outside engine or network says so when it skips.

## Making a change

- A new hub command, event kind, gateway tool, Mac screen or worker: follow its [recipe](docs/recipes/README.md).
- A command's name is written once, in its domain's `command_names!` list (`crates/harness-core/src/job.rs`, `tooling.rs`, `order.rs`, `auth.rs`), and the hub's own commands in `crates/harness-core/src/hub.rs`.
- After changing an `lsh` command, flag or gateway tool, run `LSH_BLESS=1 cargo test -p harness-cli --test commands` to rewrite `schema/commands.json`, and commit it. CI fails when the file is stale, and `scripts/check_clients.py` fails when Python or the Mac app calls a command or flag that no longer exists.
- A decision that needs Mario goes in [docs/decisions/](docs/decisions/README.md) and the design document's decisions section.
- A user-visible change adds a line to [CHANGELOG.md](CHANGELOG.md) under Unreleased.

## Commits and pull requests

- Commit subject: imperative, at most 72 characters, saying what changed ("Refuse a work offset the post cannot run"). The body says why, and what was run.
- One concern per pull request, about 1,000 changed lines or fewer, not counting fixtures and generated files.
- Fill in the pull request template: what changed, why, what was run (with the commit), and the acceptance criteria.
