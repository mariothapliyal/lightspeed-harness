---
name: run-lightspeed-harness
description: Build, run, start, launch, drive and screenshot the Lightspeed Harness, both the `lsh` engine and the Mac app, on a throwaway sample workspace. Use it whenever you need to see a change working in the real app or through real `lsh` commands (not only the tests), open the app at a page, tab or sheet, fill in a sheet, take a screenshot of a screen in a theme or appearance, check a UI change in Studio light and dark, or get a seeded workspace with a shop, a tool, a declared machine setup, cutting data, a part and a job that has run.
---

# Run the Lightspeed Harness

The harness is a Rust engine (`lsh`, a command-line program that answers in JSON) and a SwiftUI Mac app that calls it. It runs only on an Apple silicon Mac. You drive both with one script, `.claude/skills/run-lightspeed-harness/driver.py`: it builds the app, seeds a sample workspace through `lsh`, starts a separately signed test copy of the app in the background at a page, tab and sheet of your choice, presses keys in it, clicks, chooses and scrolls in it from inside, and saves screenshots of its window and of an open sheet.

All paths are relative to the repository root (or the root of a git worktree). The driver keeps its own files (the sample workspace, the test copy, the helper, the logs and the screenshots) under `target/run-skill/`, which git ignores. It never touches `/Applications/Lightspeed Harness.app` or that app's settings: the test copy has its own bundle id, `com.lightspeedmetal.harness.test`.

Three things are written outside `target/run-skill/`, so deleting that folder does not remove them:

- `build` writes `dist/Lightspeed-Harness.zip` (and Cargo's and Swift's build output under `target/`).
- `launch` writes the test copy's window size to its own settings, `"NSWindow Frame main"` in the `com.lightspeedmetal.harness.test` domain in `~/Library/Preferences`, with `--size`, and deletes it without `--size`. The app keeps its other settings there too. `defaults read com.lightspeedmetal.harness.test` shows them.
- macOS writes the test copy's saved window state to `$TMPDIR/com.lightspeedmetal.harness.test.savedState` (the app's standard error says so on each launch). `-ApplePersistenceIgnoreState YES` stops it being read back, not written.

## Prerequisites

- Apple silicon Mac with the Xcode command line tools (`xcrun swiftc`).
- Rust from rustup in `~/.cargo/bin`. The driver puts it first on `PATH` for the build. Homebrew's Rust under `/usr/local` is the Intel copy; do not use it.
- Python 3 (the system one is enough; the driver uses only the standard library).
- Screen recording allowed for the program running your shell, for `ss` with `screencapture`. When it cannot read the window, `ss` draws it from inside the app instead (see Gotchas).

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
| `seed` | Deletes `target/run-skill/data` and makes it again: shop tenant `shop` with machine `mill-1`, cutter `em10`, holder `bt30-er`, assembly `em10-a` loaded in station 1 and measured, stock `stock-al6061-40x30x12` and fixtures `vise-jaw-front` and `vise-jaw-rear` (from `job-release-records.json`), machine setup `mill-1-setup-1` declared through `job setup-form --declare`, measured cutting data for `em10` in 6061-T6 on `mill-1` ("Trial T-12 on the plate fixture"), and force data `al6061-t6-maker` for 6061-T6 through `job material-form --declare`; workspace tenant `acme` with part `plate` (`job-plate.step`, a 40 by 30 by 10 mm STEP plate that fits the job's finished part envelope), and job `job-face-plate-01` imported and run clean. Prints the revision and result digests. The gate read exits 3 on purpose: conditions 2, 6 and 8 are not met yet. |
| `launch [light\|dark] [theme] [--open <route>] [--tab <tab>] [--sheet <sheet>] [--size WxH]` | Starts the test copy on the sample workspace as actor `mario`. Themes: `studio` (default, the primary one), `drawing`, `workstation`, `report`, `field`, `watch`. Restarts the copy if it is running. `--open`, `--tab` and `--sheet` pass the app's launch option (next section). `--size 1080x712` gives the smallest window; without it the window is the app's default, 1440 by 900 cut to the screen's visible area (1440 by 864 where that area is 864 high). It prints any "Lightspeed Harness launch option:" line the app wrote. |
| `go <section>` | `overview`, `parts`, `products`, `quotes`, `shop`, `research`, `activity`, `tools`, `jobs`. |
| `key <name> [cmd] [shift] [opt]` | One key press. Names are in `KEYCODES` at the top of the driver. |
| `type <text>` | Types into whatever has the keyboard in the app. |
| `ss <name>` | Saves `target/run-skill/screenshots/<name>.png` (2880 by 1728 pixels at the default window size, 2160 by 1424 at `--size 1080x712`) and prints the path. With a sheet open it also saves `<name>-sheet.png`. Read the file to look at it. |
| `controls` | Lists the front window's pop-ups (with their items) and text fields (with their values), numbered top to bottom, then left to right. The front window is an open sheet when there is one. |
| `pick <n> <title>` | Chooses the item starting with `<title>` in pop-up `<n>`, as a person choosing it in the menu does. |
| `focus <n>` | Puts the keyboard in text field `<n>`, scrolled into view. Then `type`, or `key a cmd` and `key delete` to clear it. |
| `scroll <fraction>` | Scrolls the front window's largest scroll view, 0 the top and 1 the bottom. |
| `click <x> <y>` | Clicks at that point of the front window, in points from its top left: half the pixels of its last screenshot. Used for buttons, which `controls` does not list. With a sheet open the front window is the sheet, so the point is from the sheet's top left, not the window's. |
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

To see a change in data, write it through `lsh` (below), then press `key r cmd shift` (Workspace > Refresh) or `launch` again.

## Open the app at a page, a tab and a sheet

The app reads three launch arguments once at start, the way it reads `-dataRoot` and `-interfaceTheme`: `-openRoute`, `-openTab` and `-openSheet` (the rules are in `LaunchTarget` in `macos/HarnessModels.swift`, and in docs/22). Without them the app opens as before. The driver passes them as `--open`, `--tab` and `--sheet`:

- `--open`: any page by its route: `overview`, `parts`, `part/<id>`, `products`, `product/<id>`, `quotes`, `shop`, `tools`, `tool/<id>`, `jobs`, `job/<id>`, `research`, `activity`.
- `--tab`: on `job/<id>`: `declaration`, `run`, `toolpath`, `tools`, `gate`, `sheet`, `history`. On `tools`: `tools`, `machines`, `library`, `check`. On `product/<id>`: `bom`, `cost`, `sourcing`, `build`, `requirements`.
- `--sheet`: `new-job` (on `jobs` or `job/<id>`), `new-version` (on `job/<id>`), `declare-approvers` (on `job/<id>`, Gate tab: the sourcing policy form; a fresh `seed` declares no policy), `declare-setup/<machine>` (on `tools`, Machines tab), `declare-material-forces` (on `tools`, Library tab).

A value the app does not take is left out, and the app writes a line starting "Lightspeed Harness launch option:" to its standard error, which the driver prints after `launch`. For example `launch light studio --open tools --tab gate --sheet print` opens the Tools page on its first tab and prints:

```text
Lightspeed Harness launch option: -openSheet print is not a sheet the app opens at start; it is left out. The sheets are new-job, new-version, declare-setup/<machine>, declare-material-forces, declare-approvers.
Lightspeed Harness launch option: -openTab gate is not a tab of tools; it is left out, as its tabs are tools, machines, library, check.
```

These were run and looked at:

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py launch light studio --open job/job-face-plate-01 --tab gate && python3 .claude/skills/run-lightspeed-harness/driver.py ss gate
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py launch dark studio --open job/job-face-plate-01 --tab toolpath && python3 .claude/skills/run-lightspeed-harness/driver.py ss toolpath
```

The Toolpath tab's height strip takes a `click` (it is an AppKit view, so posted clicks reach it): after `scroll 1` at the default window size, `click 1111 440` marks a move about three quarters through the program.

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py launch dark studio --open tools --tab check --size 1080x712 && python3 .claude/skills/run-lightspeed-harness/driver.py ss check-small
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py launch light studio --open tools --sheet declare-setup/mill-1 && python3 .claude/skills/run-lightspeed-harness/driver.py focus 1 && python3 .claude/skills/run-lightspeed-harness/driver.py type mill-1-setup-1 && python3 .claude/skills/run-lightspeed-harness/driver.py ss setup-refused
```

The last one types an id already declared into the setup id: `setup-refused-sheet.png` shows "Setup mill-1-setup-1 is already declared; a changed setup needs a new id."

A new job in the editor with the declared setup chosen, then a tool and an operation whose cutting numbers come from the library (the clicks are "Add an operation" and "Add a tool" at the foot of the sheet once it is scrolled to the bottom, at the default window size):

```bash
D=.claude/skills/run-lightspeed-harness/driver.py
python3 $D launch light studio --open jobs --sheet new-job
python3 $D focus 1 && python3 $D type job-plate-02
python3 $D pick 1 Plate && python3 $D pick 2 Revision && python3 $D pick 3 mill-1 && python3 $D pick 4 mill-1-setup-1
python3 $D scroll 0.14 && python3 $D ss editor-setup
python3 $D pick 5 G54 && python3 $D pick 6 stock && python3 $D pick 7 6061 && python3 $D scroll 1
python3 $D click 310 662 && python3 $D click 310 456 && python3 $D scroll 1
python3 $D pick 8 em10-a && python3 $D pick 9 em10-a && python3 $D pick 10 Face && python3 $D focus 1 && python3 $D scroll 0.88 && python3 $D ss editor-operation
```

`editor-operation-sheet.png` shows spindle speed 10000, feed 1200 and plunge 300, each with "Tool library: measured, em10 in 6061-T6 on mill-1, Trial T-12 on the plate fixture". Run `controls` first when a form changes: pop-up and field numbers follow the form.

## Direct invocation: lsh on the sample workspace

Most changes are in Rust and show up in what `lsh` answers. The driver runs the packaged `lsh` with the sample root, actor and shop already set. The first argument is the tenant (`acme` or `shop`); the rest are `lsh` arguments. It prints the JSON and exits with `lsh`'s exit code.

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py lsh acme job list
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py lsh acme verify
```

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py lsh acme job draft --from job-face-plate-01
```

That last one is the job editor's draft of a new version: it chooses `shop:mill-1-setup-1` and `shop:al6061-t6-maker`, and its cutting numbers carry the library note.

The seed function in the driver is a worked example of real commands in order (machine profile, tooling, stock and fixtures, machine setup, cutting data, force data, part, revision, job import, run, gate). Copy from it when you need more records; `crates/harness-cli/tests/job.rs` has the rest (sourcing policy, approval, qualification, export).

## Run (human path)

Double-click `dist/Lightspeed-Harness.zip`, then open the app. It uses the person's real workspace in `~/Library/Application Support/Lightspeed Harness`, so do not use this path for checks.

## Test

`scripts/test_mac_app.sh` unpacks the built zip and runs the smoke test in `macos/HarnessSmokeTest.swift` against the packaged `lsh`. It ends with a line starting "Packaged harness passed".

```bash
bash scripts/test_mac_app.sh
```

The Rust checks (`cargo fmt`, `clippy`, `cargo test --workspace`) and the docs check are listed in `AGENTS.md`.

## Gotchas

- **The screen may be locked.** While it is, every window counts as off screen, so `hid` lists windows with `optionAll`; keys posted to the app's process still work, typing into sheets included. `screencapture` reads the main window but fails for every window of the app while a sheet is open ("could not create image from window"); `ss` then draws the window and the sheet from inside the app and says so. (Tried 2026-12-15.)
- **Clicks, pop-ups and scrolling go through a helper inside the test copy.** Mouse events posted from outside did not register, `osascript` through System Events fails with "osascript is not allowed assistive access. (-1719)", and the keyboard cannot choose in a pop-up or scroll the editor. So `launch` loads `inside.swift` (built into `target/run-skill/inside.dylib`) into the test copy only, through `DYLD_INSERT_LIBRARIES`, which works because the copy is signed ad hoc without the hardened runtime. The driver writes a request to `target/run-skill/inside-request` and signals the app; the helper acts on the front window and answers. It is never part of the app the person runs. SwiftUI shows no accessibility elements to the app itself while no assistive app asks, so buttons are reached with `click` at a point, not by name.
- **Window size comes from settings, not saved state.** `launch` passes `-ApplePersistenceIgnoreState YES` and sets or clears the test copy's "NSWindow Frame main" setting, so a window size left by an earlier run does not come back.
- **Section numbers follow the View menu, not the sidebar.** Research is Command-6, Activity 7, Tools 8, Jobs 9 (`macos/App/LightspeedHarness.swift`). `go` already knows this.
- **Launch arguments are settings.** `-dataRoot`, `-tenant`, `-shopTenant`, `-actor`, `-interfaceTheme` and `-appearance` override the app's stored settings for that launch only (the keys are in `SettingsKey` in `macos/App/Store.swift`). Without `-tenant acme` the app opens the tenant `workspace`, which is empty in the sample.
- **`seed` wipes the sample workspace** and stops the test copy first. Records are append-only, so to get back to a known state you seed again.
- **A release build, not debug.** The driver uses the `lsh` inside the packaged app, so a `cargo build` alone changes nothing it runs. Run `driver.py build`.
- **`/private/tmp` is cleaned overnight.** That is why the driver keeps its files under `target/run-skill/`.

## Troubleshooting

- `driver: .../dist/Lightspeed-Harness.zip is missing. Run: driver.py build`: build first; a fresh worktree has no `dist/`.
- `driver: the test copy is not running. Run: driver.py launch`: `go`, `key`, `type` and `ss` need the app running.
- `driver: no sample workspace. Run: driver.py seed`: `launch` needs the seeded data.
- `driver: error pop-up 9 has no item starting T1: ...`: the helper's answer, with the items the pop-up has. Run `controls` and use one of them.
- `driver: lsh ... exited N:` followed by JSON: the hub refused a seed step. Read the `summary` and `findings` in the JSON; it usually means a fixture under `crates/harness-cli/tests/fixtures/` or a command changed, and the seed function needs the same change the tests got.
