---
title: "Design tab: SolidCraft inside the Mac app"
status: Steps D1 through D3 built; D4 planned
last_updated_utc: "2026-12-20"
---

# Design tab: SolidCraft inside the Mac app

**Decision (Mario, 2026-12-20):** SolidCraft goes inside the harness Mac app as a Design tab, drawn in the tab itself, not in a separate window: "Do plan B please, I will contact the maintainers go ahead and start executing". Saving from the tab goes through the hub as a new revision, with every check the hub runs on any revision.

## The gap

Before the Design tab, SolidCraft was available only behind the hub: an agent or a person handed in a design with `lsh design submit --source`, and the hub rebuilt it. It remains the default CAD engine ([docs/05](05-geometry-and-cad.md)) and design worker ([docs/19](19-product-development.md#design-submissions-the-text-to-cad-contract)).

## Shape

The harness and SolidCraft stay two products that meet at a contract. The harness does not copy SolidCraft's code or redraw its screens; it bundles a pinned SolidCraft release unchanged and talks to it through SolidCraft's own documented interfaces.

| Piece | What it is | Pinned by |
|---|---|---|
| Editor | SolidCraft's browser build, `solidcraft-web-0.68.0.zip`, run from the app bundle in a web view in the Design tab, as `index.html?embed=editor` | The zip's SHA-256 `4e26450dbf7bd565e1c54c09cfb153b0c1f7db1e071248c60e2f1d66ead033aa` and its `build.json` version `0.68.0-15d9c15905ce32c6` |
| Rebuild | The standalone `solidcraft-cli` 0.68.0 for macOS on Apple silicon, run by the existing design worker | The binary's SHA-256 `32423c586c61f6175922da59cd50da5adc6e9e8264a887c6059d44748143ecdf` (from `solidcraft-cli-0.68.0-macos-aarch64.zip`, SHA-256 `602c8619918b3b72e3aa7ec4f954a66225a05166e083313bd70944c2b0e92a3c`) |
| Contract | SolidCraft's [browser command API](https://github.com/tangency-labs/solidcraft/blob/main/docs/browser-api.md): `document.import`, `document.export` and `document.saved` move a design in and out of the embedded editor as its JSON; `inspect` names its bodies | SolidCraft's documented control methods |

`?embed=editor` is SolidCraft's mode for a host page that keeps the designs itself: the ribbon, browser, timeline and properties, without the application bar or start page, and with nothing kept in the browser. The harness is that host: the hub keeps the designs.

The packaging script downloads both zip files to a build cache, checks both hashes even on a cache hit, and keeps the signed CLI bytes unchanged. The editor's resources are served by a bundle-only URL handler inside the web view, with no local server.

### Open

- **New design:** the Start screen opens a blank design in millimetres or inches.
- **Recent harness revisions:** a part revision made by a design submission opens its stored design JSON in the editor with `document.import`. The app reads both the source manifest and its entry through the hub. If the submission recorded parameter overrides, the bundled CLI applies them to a temporary editable copy before import; the editor shows the rebuilt values and the next save uses the edited source, not the old overrides. A command script is not a design document and is not replayed in the editor.
- **Samples and import:** open a bundled sample, a local STEP file, or a recorded STEP revision without design source. The bundled CLI wraps the geometry in a new design; this does not recover the original modelling history or write a revision to the hub. Saving it creates new design outputs.
- **Start and full screen:** return to Start and resume the active design without discarding it. Use the full-screen button or Shift–Command–F to hide the Harness navigation and Design results without leaving the window.

### Save

**Save to harness** in the tab:

1. Asks the editor for the design with `document.export` (`{name, revision, dirty, format: "json", text}`) and for its body names.
2. Writes `text` as the one file of a source folder, and a submission spec whose outputs use the worker's naming rule. A valid hub output name stays unchanged. Otherwise, replace runs outside ASCII letters, digits, `_` and `-` with one underscore, trim leading and trailing underscores, and cap at 64 characters. An empty result becomes `Body`. For example, `Body1 (2)` becomes `Body1_2`. Output names already recorded for this design keep their parts; each new name gets a new part.
3. Runs `lsh design submit <spec> --source <folder>` with the bundled design worker. Two bodies that map to the same output name, ignoring case, are refused before export. The hub rebuilds the design with the pinned `solidcraft-cli`, refuses it if the rebuild fails, and records each body as a new revision of its part. The save result lists the names the hub recorded; a refusal is shown in the hub's words.
4. Only when the hub has recorded it, tells the editor with `document.saved`, so the design counts as saved from there. If editing continued during the rebuild, a refusal from the editor leaves those newer edits unsaved.

The geometry that counts is the hub's rebuild, never what the editor drew (principle 5: the checker does not trust what it checks).

### Results beside the model

A read-only panel beside the editor shows each body's exact part revision from the last successful save or open. It shows the hub's submission measurements and findings, any recorded inspection and DFM findings, PMI and open questions, and the quote and its status. It also shows the recorded gate level of product revisions that use the part and any FieldCraft structural results recorded for it, marked simulated and advisory. A standalone FieldCraft DFM run does not record a result in the hub. Each section links to the matching Part or Product revision. No checks run in the tab, and missing results are shown as such. Changing workspace clears the panel.

## What stays out

- **No network.** The web view loads only from the app bundle and blocks every other request. The release web build includes SolidCraft's optional anonymous usage statistics; with the network blocked nothing is sent. A build without the `usage-stats` feature is the cleaner answer and is a later choice.
- **No browser storage.** The embed keeps nothing in the browser, and the web view uses a store that is not written to disk. The hub is the only place a design is kept.
- **No second CAD.** The tab adds no modelling of its own. What SolidCraft can do, the tab can do, and each SolidCraft update that is pinned brings its features.

## Brand

SolidCraft's code is MIT or Apache-2.0. Its name, logo, app icon and some interface icon artwork are under a separate brand licence. Mario confirmed permission for this internal tool. The Design Start screen identifies the embedded SolidCraft editor with its name and mark; the Harness app and tab retain their own names.

## Steps

| Step | What | Where | State |
|---|---|---|---|
| D1 | The design worker takes a design saved as JSON (what `document.export` gives) as a design, and accepts the pinned macOS `solidcraft-cli` beside the Linux one | `python/workers/solidcraft_worker.py` | Built |
| D2 | Bundle the pinned web build and CLI in the app; the Design tab with New, Open from a revision and Save to harness | `scripts/build_mac_app.sh`, `macos/App/DesignPage.swift`, `macos/Harness.swift` | Built |
| D3 | The results panel beside the editor | `macos/App/` | Built |
| D4 | Agents working on the same design: SolidCraft's agent chat or MCP with the hub's design tools | Plan to follow | Not started |

D1 needs no Mac. D2 and D3 are built and checked on a Mac, in Studio light and dark, with `bash scripts/build_mac_app.sh` then `bash scripts/test_mac_app.sh`.

## Limits

- **Web view check.** The pinned editor rendered in the in-app WKWebView on an Apple silicon VM running macOS 26.6.2. Its 260 MB WebAssembly module started, and the bundled dedicated compute worker answered with its ready frame.
- **Source files.** Save submits one design JSON file. Linked files are not embedded by the browser export API and are not copied by the tab.
- **App size.** The web build is 260 MB of WebAssembly and the macOS `solidcraft-cli` is about 360 MB, so the app grows by about 620 MB before compression.
- **The worker needs Python 3.** The design worker is a Python script. On a Mac that means `/usr/bin/python3`, which needs Apple's command line tools.
- **The worker is not a sandbox.** The declaration says `"sandbox": "none"`, as on Linux. A design saved as JSON is evaluated as it is, like a `.sc` design: only command scripts are screened for file names outside the source tree. The app is one person's, on their own Mac.
