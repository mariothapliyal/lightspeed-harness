---
title: "Design tab: SolidCraft inside the Mac app"
status: Plan, step D1 built
last_updated_utc: "2026-12-20"
---

# Design tab: SolidCraft inside the Mac app

**Decision (Mario, 2026-12-20):** SolidCraft goes inside the harness Mac app as a Design tab, drawn in the tab itself, not in a separate window: "Do plan B please, I will contact the maintainers go ahead and start executing". Saving from the tab goes through the hub as a new revision, with every check the hub runs on any revision.

## The gap

SolidCraft is the default CAD engine ([docs/05](05-geometry-and-cad.md)) and the default design worker ([docs/19](19-product-development.md#design-submissions-the-text-to-cad-contract)), but only behind the hub: an agent or a person hands in a design with `lsh design submit --source`, and the hub rebuilds it. The Mac app has no screen where a person designs a part, and the worker accepted only the Linux build of `solidcraft-cli`.

## Shape

The harness and SolidCraft stay two products that meet at a contract. The harness does not copy SolidCraft's code or redraw its screens; it bundles a pinned SolidCraft release unchanged and talks to it through SolidCraft's own documented interfaces.

| Piece | What it is | Pinned by |
|---|---|---|
| Editor | SolidCraft's browser build, `solidcraft-web-0.68.0.zip`, run from the app bundle in a web view in the Design tab, as `index.html?embed=editor` | The zip's SHA-256 `4e26450dbf7bd565e1c54c09cfb153b0c1f7db1e071248c60e2f1d66ead033aa` and its `build.json` version `0.68.0-15d9c15905ce32c6` |
| Rebuild | The standalone `solidcraft-cli` 0.68.0 for macOS on Apple silicon, run by the existing design worker | The binary's SHA-256 `32423c586c61f6175922da59cd50da5adc6e9e8264a887c6059d44748143ecdf` (from `solidcraft-cli-0.68.0-macos-aarch64.zip`, SHA-256 `602c8619918b3b72e3aa7ec4f954a66225a05166e083313bd70944c2b0e92a3c`) |
| Contract | SolidCraft's [browser command API](https://github.com/tangency-labs/solidcraft/blob/main/docs/browser-api.md): `document.import`, `document.export` and `document.saved` move a design in and out of the embedded editor as its JSON; `inspect` names its bodies | SolidCraft's documented control methods |

`?embed=editor` is SolidCraft's mode for a host page that keeps the designs itself: the ribbon, browser, timeline and properties, without the application bar or start page, and with nothing kept in the browser. The harness is that host: the hub keeps the designs.

### Open

- **New design:** the tab starts an empty design.
- **From a revision:** a part revision made by a design submission opens its stored source in the editor with `document.import`, timeline and parameters as saved. A revision with no recipe (an imported STEP file) opens as an imported body.

### Save

**Save to harness** in the tab:

1. Asks the editor for the design with `document.export` (`{name, revision, dirty, format: "json", text}`) and for its body names.
2. Writes `text` as the one file of a source folder, and a submission spec whose outputs are the bodies, each mapped to the part it revises or to a new part.
3. Runs `lsh design submit <spec> --source <folder>` with the bundled design worker. The hub rebuilds the design with the pinned `solidcraft-cli`, refuses it if the rebuild fails, and records each body as a new revision of its part. A refusal is shown in the hub's words.
4. Only when the hub has recorded it, tells the editor with `document.saved`, so the design counts as saved from there.

The geometry that counts is the hub's rebuild, never what the editor drew (principle 5: the checker does not trust what it checks).

### Results beside the model

A panel beside the editor shows, for the last saved revision, what the hub already gives the Part and Product pages: the reader's measurements and findings, DFM and FieldCraft advisories, PMI and open questions, the quote and the gate state. Each item links to its page. Nothing is computed in the tab.

## What stays out

- **No network.** The web view loads only from the app bundle and blocks every other request. The release web build includes SolidCraft's optional anonymous usage statistics; with the network blocked nothing is sent. A build without the `usage-stats` feature is the cleaner answer and is a later choice.
- **No browser storage.** The embed keeps nothing in the browser, and the web view uses a store that is not written to disk. The hub is the only place a design is kept.
- **No second CAD.** The tab adds no modelling of its own. What SolidCraft can do, the tab can do, and each SolidCraft update that is pinned brings its features.

## Brand

SolidCraft's code is MIT or Apache-2.0. Its name, logo, app icon and some interface icon artwork are under a separate brand licence that asks for written permission to distribute them outside SolidCraft. Mario is asking the maintainers. Until permission is recorded here, the Design tab is labelled "Design" and the harness's own text does not use SolidCraft's name or logo to name or promote the harness.

## Steps

| Step | What | Where | State |
|---|---|---|---|
| D1 | The design worker takes a design saved as JSON (what `document.export` gives) as a design, and accepts the pinned macOS `solidcraft-cli` beside the Linux one | `python/workers/solidcraft_worker.py` | Built |
| D2 | Bundle the pinned web build and CLI in the app; the Design tab with New, Open from a revision and Save to harness | `scripts/build_mac_app.sh`, `macos/App/` | Not started |
| D3 | The results panel beside the editor | `macos/App/` | Not started |
| D4 | Agents working on the same design: SolidCraft's agent chat or MCP with the hub's design tools | Plan to follow | Not started |

D1 needs no Mac. D2 and D3 are built and checked on a Mac, in Studio light and dark, with `bash scripts/build_mac_app.sh` then `bash scripts/test_mac_app.sh`.

## Limits

- **Not yet seen running.** The release web build has not yet been run inside the app's web view. Its graphics (WebGPU or WebGL 2), its worker script and its 260 MB WebAssembly module are checked in D2.
- **App size.** The web build is 260 MB of WebAssembly and the macOS `solidcraft-cli` is about 360 MB, so the app grows by about 620 MB before compression.
- **The worker needs Python 3.** The design worker is a Python script. On a Mac that means `/usr/bin/python3`, which needs Apple's command line tools.
- **The worker is not a sandbox.** The declaration says `"sandbox": "none"`, as on Linux. A design saved as JSON is evaluated as it is, like a `.sc` design: only command scripts are screened for file names outside the source tree. The app is one person's, on their own Mac.
