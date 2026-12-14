---
name: run-lightspeed-harness
description: Build, run, start, launch, drive and screenshot the Lightspeed Harness, both the `lsh` engine and the Mac app, on a throwaway sample workspace. Use it whenever you need to see a change working in the real app or through real `lsh` commands (not only the tests), take a screenshot of a screen in a theme or appearance, check a UI change in Studio light and dark, or get a seeded workspace with a shop, a tool, a part and a job that has run.
---

# Run the Lightspeed Harness

The harness is a Rust engine (`lsh`, a command-line program that answers in JSON) and a SwiftUI Mac app that calls it. It runs only on an Apple silicon Mac. You drive both with one script, `.claude/skills/run-lightspeed-harness/driver.py`: it builds the app, seeds a sample workspace through `lsh`, starts a separately signed test copy of the app in the background, presses keys in it, and saves screenshots of its window.

All paths are relative to the repository root (or the root of a git worktree). Everything the driver makes is under `target/run-skill/`, which git ignores. It never touches `/Applications/Lightspeed Harness.app` or that app's settings: the test copy has its own bundle id, `com.lightspeedmetal.harness.test`.

## Prerequisites

- Apple silicon Mac with the Xcode command line tools (`xcrun swiftc`).
- Rust from rustup in `~/.cargo/bin`. The driver puts it first on `PATH` for the build. Homebrew's Rust under `/usr/local` is the Intel copy; do not use it.
- Python 3 (the system one is enough; the driver uses only the standard library).
- Screen recording allowed for the program running your shell, or `ss` saves nothing useful.

## Build

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py build
```

This runs `scripts/build_mac_app.sh`: a release build of `lsh` and the app, packed as `dist/Lightspeed-Harness.zip`. A first build takes several minutes; after a Swift-only change it takes about a minute. Rebuild after every change you want to see: the driver unpacks a fresh test copy whenever the zip is newer than the copy it has.

## Run (agent path)

The quickest look at everything, one command: seed, launch, and a screenshot of all nine sections.

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py all dark
```

The same thing step by step:

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py seed
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py launch light
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py go jobs
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py ss jobs
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py quit
```

| Command | What it does |
|---|---|
| `seed` | Deletes `target/run-skill/data` and makes it again: shop tenant `shop` with machine `mill-1`, cutter `em10`, holder `bt30-er`, assembly `em10-a` loaded in station 1 and measured; workspace tenant `acme` with part `plate` (a STEP block), and job `job-face-plate-01` imported and run clean. Prints the revision and result digests. The gate read exits 3 on purpose: conditions 2, 6, 7 and 8 are not met yet. |
| `launch [light\|dark] [theme]` | Starts the test copy on the sample workspace as actor `mario`. Themes: `studio` (default, the primary one), `drawing`, `workstation`, `report`, `field`, `watch`. Restarts the copy if it is running. |
| `go <section>` | `overview`, `parts`, `products`, `quotes`, `shop`, `research`, `activity`, `tools`, `jobs`. |
| `key <name> [cmd] [shift] [opt]` | One key press. Names are in `KEYCODES` at the top of the driver. |
| `type <text>` | Types into whatever has the keyboard in the app. |
| `ss <name>` | Saves `target/run-skill/screenshots/<name>.png` (2160 by 1424 pixels at the default window size) and prints the path. Read the file to look at it. |
| `quit` | Stops the test copy. |

Keys and screenshots work while the app is in the background, so the person's own windows and pointer are left alone.

Two flows that were run and looked at:

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py key k cmd && python3 .claude/skills/run-lightspeed-harness/driver.py type plate && python3 .claude/skills/run-lightspeed-harness/driver.py ss search
```

That focuses "Search parts" and types into it. Then `key escape` clears it.

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py key v cmd opt && python3 .claude/skills/run-lightspeed-harness/driver.py ss verified
```

That is Workspace > Verify Ledger: the screenshot shows "Ledger verified: 13 events".

To see a change in data, write it through `lsh` (next section), then press `key r cmd shift` (Workspace > Refresh) or `launch` again.

## Direct invocation: lsh on the sample workspace

Most changes are in Rust and show up in what `lsh` answers. The driver runs the packaged `lsh` with the sample root, actor and shop already set. The first argument is the tenant (`acme` or `shop`); the rest are `lsh` arguments. It prints the JSON and exits with `lsh`'s exit code.

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py lsh acme job list
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py lsh acme verify
```

The seed function in the driver is a worked example of real commands in order (machine profile, tooling, part, revision, job import, run, gate). Copy from it when you need more records; `crates/harness-cli/tests/job.rs` has the rest (stock, fixtures, sourcing policy, approval, qualification, export).

## Run (human path)

Double-click `dist/Lightspeed-Harness.zip`, then open the app. It uses the person's real workspace in `~/Library/Application Support/Lightspeed Harness`, so do not use this path for checks.

## Test

`scripts/test_mac_app.sh` unpacks the built zip and runs the smoke test in `macos/HarnessSmokeTest.swift` against the packaged `lsh`. It ends with a line starting "Packaged harness passed".

```bash
bash scripts/test_mac_app.sh
```

The Rust checks (`cargo fmt`, `clippy`, `cargo test --workspace`) and the docs check are listed in `AGENTS.md`.

## Gotchas

- **No clicks.** Mouse clicks posted to the app's process did not register, with or without naming the window in the event (tried 2026-12-15). `osascript` through System Events fails with "osascript is not allowed assistive access. (-1719)". So the driver reaches only what the keyboard reaches: the nine sections, the search field, and menu shortcuts. **It cannot open a part, a product, a tool or a job page, change a tab, or press a button in a sheet.** For those, past sessions added an uncommitted scratch hook to the test copy that sets `store.route` (and a tab) from a launch argument at start, then rebuilt. Say plainly in your report which screens you saw and which you did not.
- **Section numbers follow the View menu, not the sidebar.** Research is Command-6, Activity 7, Tools 8, Jobs 9 (`macos/App/LightspeedHarness.swift`). `go` already knows this.
- **Launch arguments are settings.** `-dataRoot`, `-tenant`, `-shopTenant`, `-actor`, `-interfaceTheme` and `-appearance` override the app's stored settings for that launch only (the keys are in `SettingsKey` in `macos/App/Store.swift`). Without `-tenant acme` the app opens the tenant `workspace`, which is empty in the sample.
- **The Tools section is wider than the default window.** Its screenshot is cut at both edges (the sidebar's left edge and the right-hand column). That is the app at its default size, not a capture fault.
- **`seed` wipes the sample workspace** and stops the test copy first. Records are append-only, so to get back to a known state you seed again.
- **A release build, not debug.** The driver uses the `lsh` inside the packaged app, so a `cargo build` alone changes nothing it runs. Run `driver.py build`.
- **`/private/tmp` is cleaned overnight.** That is why the driver keeps its files under `target/run-skill/`.

## Troubleshooting

- `driver: .../dist/Lightspeed-Harness.zip is missing. Run: driver.py build`: build first; a fresh worktree has no `dist/`.
- `driver: the test copy is not running. Run: driver.py launch`: `go`, `key`, `type` and `ss` need the app running.
- `driver: no sample workspace. Run: driver.py seed`: `launch` needs the seeded data.
- `driver: lsh ... exited N:` followed by JSON: the hub refused a seed step. Read the `summary` and `findings` in the JSON; it usually means a fixture under `crates/harness-cli/tests/fixtures/` or a command changed, and the seed function needs the same change the tests got.
