# Guide for AI agents

This repository is the Lightspeed engineering-agent harness: a standalone product of Lightspeed Metal Limited. Phases 0 (foundations), 1 (part understanding) and 2 (advise and quote), multi-axis engine steps 1–3 (`crates/harness-kinematics`), the phase 4 / step 4 3-axis CAM, ISO post/decode and release-gate library (`crates/harness-cam`), cutting maths (`crates/harness-cutting`), the R&D harness records ([docs/16-rnd-harness.md](docs/16-rnd-harness.md)), steps 1–7 and the step 8 tooling of the [run ledger](docs/17-run-ledger.md), steps 1–3 of the [FieldCraft plan](docs/18-fieldcraft.md) (the worker, its known-answer cases, simulated block trials and the advisory thin-section DFM check), and steps 1–10, 3b and both halves of step 11 of [product development](docs/19-product-development.md) (the gateway tools for staff credentials, and the Mac app Products screens) are built in `crates/`, `python/` and `macos/`. Steps 1 to 9 of [tool management](docs/20-tool-management.md) (hub records in `crates/harness-core/src/tooling/`, `lsh tooling` commands and the `harness-cam` bridge) are built; its decisions are pending. Steps 12 and 13 of product development are not started. [Built so far](docs/19-product-development.md#built-so-far) names the modules, and [Limits](docs/19-product-development.md#limits) lists what they do not do. No real model and no real FieldCraft run has been used ([limits of proof](docs/19-product-development.md#limits-of-proof)). The ledger-value experiment has not been run; everything else in the docs is design only.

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
- The Mac app (`macos/`) has six interface themes. **Studio is the primary theme and the default: every UI change must be built, checked and polished in Studio, light and dark.** The other five (Drawing sheet, Workstation, Inspection report, Field console, Watch station) are secondary; they share Studio's screens and differ only in `ThemeSpec` tokens, navigation shell and viewport style, so keep new screens shared rather than per-theme. Engineering UI stays sober: no glow, colour only for meaning. For changes under `macos/`, run `bash scripts/build_mac_app.sh` then `bash scripts/test_mac_app.sh`.
- Changes land through pull requests. Before pushing, run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `python3 scripts/check_docs.py`. For changes under `python/`, also run `cargo build -p harness-cli` then `python3 -m unittest discover -t . -s tests` from `python/`.
