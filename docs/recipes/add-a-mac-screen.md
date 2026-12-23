---
title: "Recipe: add a Mac screen"
status: Current
last_updated_utc: "2026-12-22"
---

# Add a Mac screen

The Mac app (`macos/`) is SwiftUI. It holds no rules of its own: every number, check and refusal is the hub's, read by running `lsh` and shown word for word. A new page, tab or sheet calls a hub command or read that already exists ([add a hub command](add-a-hub-command.md)). Building it and looking at it need an Apple silicon Mac; whether it compiles can be checked on Linux.

## Where things are

- `macos/Harness.swift`: runs `lsh`. `HarnessClient.command(words, options:, positionals:, allowFailedCheck:)` returns a `Reply` (`ok`, `summary`, `artifacts`, `findings`, `nextActions`, `recoveryHint`, `metadata`, `exitCode`) and throws `HarnessError.refused` when `ok` is false. One function per command, such as `jobToolpath(_:)` and `jobGate(_:)`. Pass `allowFailedCheck: true` for a check whose "not passed" (exit 3) is an answer, not an error.
- `macos/HarnessModels.swift`: plain models and rules with no views, such as `JobToolpath` and `LaunchTarget`. Logic goes here so the smoke test can reach it.
- `macos/App/`: the views. `macos/App/Store.swift` has `Route`, `WorkspaceStore` and `Banner(reply:)` / `Banner(error:)`; domain stores add reads to it (`jobToolpathAnswer` in `macos/App/JobStore.swift`). `HubAnswer` in `macos/App/ProductPages.swift` shows a read or its refusal. `macos/App/HubForm.swift` draws a form the hub describes.
- `macos/App/Theme.swift`: `InterfaceTheme`, `ThemeSpec`, `Palette`, `Typeface` and `Metric`. Colour and type come only from these tokens.

## Steps

1. **Call the hub.** Add a function to `HarnessClient` in `macos/Harness.swift` that runs the command, as `jobToolpath(_:)` does. A write takes the same arguments `lsh` takes; never build JSON the hub will not check.
2. **Model the answer.** Parse the reply's `metadata` into a struct in `macos/HarnessModels.swift`. Keep any rule (what to enable, how to group rows) there, not in a view.
3. **Read it in the store.** Add a cached read to the domain's store file, such as `jobToolpathAnswer` in `macos/App/JobStore.swift`.
4. **Draw it.** Add the view in the page's file in `macos/App/`, shared by all six themes. A new tab on the job page: add a case to `JobTab` in `macos/App/JobDetail.swift`, with its label in the `Segmented` control and its view in the switch (see `JobToolpathTab` in `macos/App/JobToolpathTab.swift`). A refused command throws `HarnessError.refused`: show it word for word with `Banner(error:)`, and a reply that worked with `Banner(reply:)`.
5. **A new page** touches more places: a case in `Route` and its title in `macos/App/Store.swift`; the page switch, the Studio sidebar (`NavRow`) and the menu shortcut in `macos/App/LightspeedHarness.swift`; `NavItem.all` in `macos/App/Shells.swift` for the other shells; and `LaunchTarget.Page` in `macos/HarnessModels.swift`.
6. **Let the launch option open it.** Add the tab or sheet name to `LaunchTarget` (`Page.tabs`, `Sheet`) in `macos/HarnessModels.swift`, so a screenshot can open straight at it.
7. **Studio first, light and dark.** Studio is the primary theme and the default. Build and polish every change in Studio, light and dark, before the other five. Do not branch on the theme in a screen: themes differ only in `ThemeSpec` tokens, the navigation shell and the viewport style. Engineering UI stays sober: no glow, colour only for meaning. Check the smallest window too (1080 by 712).

## Tests to add

The smoke test has two halves. `macos/HarnessSmokeTest.swift` covers the client and the models against `lsh`; it runs on Linux too, with `bash scripts/check_swift.sh`, so put a check there when you can. `macos/HarnessAppTest.swift` covers the app's store, a few views and the updater, and runs only on a Mac, against the packaged app; `check_swift.sh` still checks that it and every screen compile. So:

- Add a rules function for the model, like `toolpathRules()`, and call it from the list at the top of the file.
- For a new command, add steps to the flow that drives it against the real `lsh`, such as `jobFlow` or `releaseFlow`.
- New colours: `themeRules()` checks every theme's contrast.

Without a Mac, first check that the screen compiles. A SwiftUI or AppKit name that no other screen uses has no stand-in yet: the check says so, and [scripts/swift_on_linux/apple/README.md](../../scripts/swift_on_linux/apple/README.md) says how to add it.

```bash
bash scripts/check_swift.sh --fast
```

On a Mac:

```bash
bash scripts/build_mac_app.sh
bash scripts/test_mac_app.sh
```

## Look at it

Use the run skill, `.claude/skills/run-lightspeed-harness/SKILL.md`. It builds, seeds a sample workspace, opens the app at a page, tab and sheet, and saves screenshots under `target/run-skill/screenshots/`:

```bash
python3 .claude/skills/run-lightspeed-harness/driver.py seed
python3 .claude/skills/run-lightspeed-harness/driver.py launch light studio --open job/job-face-plate-01 --tab toolpath
python3 .claude/skills/run-lightspeed-harness/driver.py ss toolpath-light
python3 .claude/skills/run-lightspeed-harness/driver.py launch dark studio --open job/job-face-plate-01 --tab toolpath
python3 .claude/skills/run-lightspeed-harness/driver.py ss toolpath-dark
```

Look at both screenshots before you say the screen is done, and name which screens you looked at.

## Docs to update

The Mac app section of the domain's design doc, such as [jobs: the Mac app](../21-jobs-and-setup-sheets.md#the-mac-app).

## Check

```bash
bash scripts/check.sh
```

Run the two Mac scripts above as well when the change is under `macos/`.
