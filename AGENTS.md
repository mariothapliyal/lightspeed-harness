# Guide for AI agents

This repository is the Lightspeed engineering-agent harness: a standalone product of Lightspeed Metal Limited. Phases 0 (foundations), 1 (part understanding) and 2 (advise and quote), multi-axis engine steps 1–3 (kinematics, tooling, solver, stock and verifier), cutting maths (`crates/harness-cutting`), the R&D harness records (`crates/harness-core/src/research.rs`, [docs/16-rnd-harness.md](docs/16-rnd-harness.md)), steps 1–7 and the step 8 tooling of the [run ledger](docs/17-run-ledger.md), steps 1–3 of the [FieldCraft plan](docs/18-fieldcraft.md) (the worker, its known-answer cases, simulated block trials and the advisory thin-section DFM check), and steps 1–10 of [product development](docs/19-product-development.md) (products, bills of materials and where-used in `crates/harness-core/src/product.rs`; catalogue items, supplier offers and cost in `crates/harness-core/src/sourcing.rs`; import and export in `crates/harness-core/src/exchange.rs`; builds in `crates/harness-core/src/build.rs` and `lots.rs`; product requirements and assumptions in `crates/harness-core/src/verification.rs`; design submissions in `crates/harness-core/src/design.rs`, and assembly checks in `crates/harness-core/src/assembly.rs`, with the process runner for both workers in `crates/harness-cli/src/worker.rs`; design studies in `crates/harness-core/src/study.rs`; design experiments and structural checks read from a stored FieldCraft report in `crates/harness-core/src/verification.rs`, `research.rs` and `python/lightspeed_agent/fieldcraft.py`, tested with a stand-in engine only; maturity gates and change impact in `crates/harness-core/src/gate.rs`; design classes, autonomy levels and suite runs in `crates/harness-core/src/autonomy.rs`, with the product task suite in `python/lightspeed_agent/product_suite.py`, run with stand-in agents only) are built in `crates/` and `python/`. The ledger-value experiment has not been run; the rest is design only.

## Rules

- Read [docs/README.md](docs/README.md) first. Design decisions are not final until Mario approves them.
- State only what was observed. Say whether code was run or only read, and give the commit.
- Share only links that were opened and confirmed real.
- The harness is customer-agnostic, from hobbyists to industry professionals. Do not design for, or name, a guessed customer segment.
- Any costing shows all costs, ex GST first with incl GST alongside.
- Every document under `docs/` starts with YAML frontmatter: `title`, `status`, `last_updated_utc`.
- Production Rust code never panics: no `unwrap`, `expect`, `panic` or `unsafe` outside tests. Clippy enforces this.
- Nothing is edited in place and every record has a tenant. State changes only by appending an event through the hub.
- Tests come with the change and fail without it.
- Changes land through pull requests. Before pushing, run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `python3 scripts/check_docs.py`. For changes under `python/`, also run `cargo build -p harness-cli` then `python3 -m unittest discover -t . -s tests` from `python/`.
