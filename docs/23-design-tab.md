---
title: "Design tab: SolidCraft inside the Mac app"
status: Steps D1 through D4.7 built
last_updated_utc: "2026-12-23"
---

# Design tab: SolidCraft inside the Mac app

**Decision (Mario, 2026-12-20):** SolidCraft goes inside the harness Mac app as a Design tab, drawn in the tab itself, not in a separate window: "Do plan B please, I will contact the maintainers go ahead and start executing". Saving from the tab goes through the hub as a new revision, with every check the hub runs on any revision.

## The gap

Before the Design tab, SolidCraft was available only behind the hub: an agent or a person handed in a design with `lsh design submit --source`, and the hub rebuilt it. It remains the default CAD engine ([docs/05](05-geometry-and-cad.md)) and design worker ([docs/19](19-product-development.md#design-submissions-the-text-to-cad-contract)).

## Shape

The harness and SolidCraft stay two products that meet at a contract. The harness does not copy SolidCraft's code or redraw its screens; it bundles a pinned SolidCraft release unchanged and talks to it through SolidCraft's own documented interfaces.

| Piece | What it is | Pinned by |
|---|---|---|
| Editor | SolidCraft's browser build, `solidcraft-web-0.68.0.zip`, run from the app bundle in a web view in the Design tab, as `index.html` | The zip's SHA-256 `4e26450dbf7bd565e1c54c09cfb153b0c1f7db1e071248c60e2f1d66ead033aa` and its `build.json` version `0.68.0-15d9c15905ce32c6` |
| Rebuild | The standalone `solidcraft-cli` 0.68.0 for macOS on Apple silicon, run by the existing design worker | The binary's SHA-256 `32423c586c61f6175922da59cd50da5adc6e9e8264a887c6059d44748143ecdf` (from `solidcraft-cli-0.68.0-macos-aarch64.zip`, SHA-256 `602c8619918b3b72e3aa7ec4f954a66225a05166e083313bd70944c2b0e92a3c`) |
| Contract | SolidCraft's [browser command API](https://github.com/tangency-labs/solidcraft/blob/main/docs/browser-api.md): `document.import`, `document.export` and `document.saved` move a design in and out of the embedded editor as its JSON; `document.inspect` names its bodies; `document.list` reports Start and which design is active | SolidCraft's documented control methods |

The tab uses SolidCraft's own Start page and editor. SolidCraft's `?embed=editor` mode hides Start, so the tab loads the full browser interface from the same bundled assets. Use **Save to harness** to record hub revisions; the browser's own file commands do not record them.

The packaging script downloads both zip files to a build cache, checks both hashes even on a cache hit, and keeps the signed CLI bytes unchanged. The editor's resources are served by a bundle-only URL handler inside the web view, with no local server.

### Open

- **SolidCraft Start:** create a blank design in millimetres or inches, open a file in SolidCraft, or choose one of SolidCraft's built-in samples.
- **Open in Design → Harness revision:** a part revision made by a design submission opens its stored design JSON in the editor with `document.import`. The app reads both the source manifest and its entry through the hub. If the submission recorded parameter overrides, the bundled CLI applies them to a temporary editable copy before import; the editor shows the rebuilt values and the next save uses the edited source, not the old overrides. A command script is not a design document and is not replayed in the editor.
- **STEP import:** use **Open in Design → Import STEP file…** for a local STEP, or choose a recorded STEP revision without design source. The bundled CLI wraps the geometry in a new design; this does not recover the original modelling history or write a revision to the hub. Saving it creates new design outputs.
- **Start and full screen:** return to Start and resume the active design without discarding it. Use the full-screen button or Shift–Command–F to hide the Harness navigation and Design results without leaving the window.

### Save

**Save to harness** in the tab:

1. Asks the editor for the design with `document.export` (`{name, revision, dirty, format: "json", text}`) and for its body names.
2. Writes `text` as the one file of a source folder, and a submission spec whose outputs use the worker's naming rule. A valid hub output name stays unchanged. Otherwise, replace runs outside ASCII letters, digits, `_` and `-` with one underscore, trim leading and trailing underscores, and cap at 64 characters. An empty result becomes `Body`. For example, `Body1 (2)` becomes `Body1_2`. Output names already recorded for this design keep their parts; each new name gets a new part.
3. Runs `lsh design submit <spec> --source <folder>` with the bundled design worker. Two bodies that map to the same output name, ignoring case, are refused before export. The hub rebuilds the design with the pinned `solidcraft-cli`, refuses it if the rebuild fails, and records each body's part revision. An unchanged save can reuse a revision that already has a mesh cross-check; a changed design needs its own checks. The save result lists the names the hub recorded; a refusal is shown in the hub's words.
4. Only when the hub has recorded it, tells the editor with `document.saved`, so the design counts as saved from there. If editing continued during the rebuild, a refusal from the editor leaves those newer edits unsaved.

The spec's required `base_revisions` map gives the revision the document was opened or last saved from for each output, or `null` for an output whose part has no revisions. A derived revision that retains the design source and geometry can also carry through a sibling's material or mesh cross-check revisions already present when opened. The hub checks the bases together before rebuilding. If any part has moved on, the hub names its current revision and refuses the entire save. The editor keeps your edits; preserve them separately, open the current revision, and reconcile your changes before saving again.

If SolidCraft reports the same document ID for two open copies, Harness drops that ID's part links for the rest of the editor session. Subsequent saves create new parts even after one copy closes.

The geometry that counts is the hub's rebuild, never what the editor drew (principle 5: the checker does not trust what it checks).

### Results beside the model

A read-only panel beside the editor shows each body's exact part revision from the last successful save or open. It shows the hub's submission measurements and findings, any recorded inspection and DFM findings, PMI and open questions, and the quote and its status. It also shows the recorded gate level of product revisions that use the part and any FieldCraft structural results recorded for it, marked simulated and advisory. A standalone FieldCraft DFM run does not record a result in the hub. Each section links to the matching Part or Product revision. No checks run in the tab, and missing results are shown as such. Changing workspace clears the panel.

### Agent design context and dry-run preflight (D4.1)

Staff agents working on a SolidCraft part over MCP (`lsh serve-mcp` / `POST /mcp`), REST (`POST /v1/tools/{name}`), or CLI (`lsh design ...`) can inspect the full part context and dry-run edits without committing revisions:

- **`design.context`** (`lsh design context <part> [--revision <digest>]`): read-only tool returning the part's current revision, stored SolidCraft design JSON (when present), body names, recorded measurements, DFM findings, open questions, current quote, simulated FieldCraft results (marked `simulated: true`, `advisory: true`), and outstanding requests (unresolved handoffs and open product assumptions).
- **`design.preflight`** (`lsh design preflight --source <file-or-dir> --base <digest>`): read-only tool taking `{source, base}` (plus optional `parameters`, `output`, `material`, `quantity`, `predictions`). It validates `base` against the part's current revision first and refuses stale bases cleanly before running the design worker. On a current base, it rebuilds the SolidCraft edit, runs geometry inspection, DFM checks, and multi-tier NZD ex-GST / incl-GST price and lead-time estimation, writing zero events to the log.
- **Preserving CAD feature history:** the gateway's `fix_dfm_blockers` MCP prompt and `initialize.instructions` instruct agents editing SolidCraft parts to read `design.context`, edit the SolidCraft design JSON directly, iterate with `design.preflight`, and commit via `design.submit` with `base_revisions` instead of uploading bare STEP files.

### Checked proposals and change feed (D4.2)

- **`design.propose`** takes `{part, source, base, rationale, predictions?}`. Source uses the same forms as preflight; predictions are keyed by rebuilt output name and may claim `volume_mm3` and/or `bbox_mm`. The hub refuses stale bases before rebuilding and refuses invalid geometry or predictions that differ from, or cannot be checked against, its own measurements. It records a non-current child for the specified part, its source and the verification report. A multi-body rebuild is inspected body by body, but the proposal only changes the named part; a rebuild with no identifiable body for that part is refused.
- **Verification** reports DFM findings and estimates for the rebuilt bodies. The quote delta compares the named body's estimate against a fresh estimate for the base under the same shop declarations, material and quantity. Deltas are proposed minus base, in NZD cents ex GST and incl GST by comparable tier; a missing tier has no delta. DFM blockers are findings for review, not a release or a quote. Use `design.context` with the proposal digest as `revision` to read its stored report later.
- **`design.adopt`** takes `{proposal}`. A named person in the tenant's sourcing policy runs `lsh design adopt <proposal>` on the hub. It makes the proposed child current only if its base is still current; otherwise it refuses without recording any change. Adoption is not listed or callable over REST or MCP for any credential. **`design.decline`** takes `{proposal, reason?}`; staff may close a pending proposal without changing the current revision. Decisions are terminal. Stale pending proposals can still be declined.
- **`design.changes`** over MCP or REST starts at the beginning when both pagination arguments are omitted, or when given `after_seq: 0`. Resume with `cursor`, passing `metadata.next_cursor` unchanged and keeping the original part filter (including no filter). Do not send `after_seq` and `cursor` together. The hub rejects a cursor for a different tenant or part filter; to change filters, start at the beginning again. Numeric `next_seq` remains available as the log position; the local `lsh design changes` command still accepts a raw `--after-seq` when reading from a known ledger position. Drain pages while `metadata.has_more` is true. Each entry carries the log sequence, actor, timestamp and event, covering part revisions, proposals, adoptions, declines and design requests (handoffs and product assumptions, including their resolutions). The part filter uses the state at each event's sequence. If a product revision makes an inherited open assumption newly relevant to a part, its revision event appears as a design request at that sequence. Sequence order does not depend on timestamps; unrelated events can advance the cursor even if a page has no matches.
- The commands are available under `lsh design`. Proposal, adoption and decline events replay through `lsh verify`; no Mac UI change is part of this step.

### Live proposal inbox and safe preview (D4.3)

- The Mac app watches the workspace tenant's event log and its containing directory. After a short debounce, it drains `lsh design changes --after-seq` from the last cursor and refreshes the workspace when there are design changes. Switching workspaces replaces the watcher and cursor. External proposals, decisions and revisions do not require a manual refresh.
- **Proposals** in the Design results panel lists open proposals across the tenant, with author, rationale, base revision, the hub's geometry and prediction checks, DFM status, and comparable NZD estimate deltas, ex GST then incl GST. New verification reports also retain base measurements and DFM findings from the same check so the app can show measured changes and which warnings cleared or appeared. Older reports and checks without comparable measurements, warnings or prices say what is unavailable rather than treating it as zero. A verified proposal is not a release or a binding quote.
- A checked proposal for a saved revision open in Design automatically opens in its own named 3D SolidCraft tab. The original draft, its undo history and its harness revision links stay in their tab. **Preview** can also open proposals from the inbox, including entries for other revisions. Preview tabs cannot be saved to the harness.
- **Adopt** asks the hub to adopt as the app's named person. After success, the canvas opens the adopted revision in a new editable tab. Its part, base and checked results are linked just as when opening it from **Harness revision**, and other documents are preserved. If there are unsaved edits, choose **Save draft first** and review again, or **Keep my draft** to cancel. Saving a draft on the same part may make the proposal stale; the hub always checks the base again. **Decline** closes the proposal without changing the current revision and may record a reason.
- **Live auto-apply** is off by default. A person can opt in for their current workspace and identity for this app session. While Design is open, new proposals for an open saved design go through the same person-only hub adoption as **Adopt** only when geometry, prediction and DFM checks pass for every body. The agent never gains permission to adopt. When a proposal is stale, fails checks, or Design has unsaved edits, the app gives the reason and leaves it for manual review rather than retrying it in the background. The toggle uses the hub's sequence at opt-in, so proposals already recorded on the hub stay manual even if they have not reached the inbox. If the sequence cannot be read, the toggle stays off. Decline stays manual.

### Sandboxed customer proposals (D4.5)

Authenticated customer agents can call `design.context`, `design.preflight`, `design.propose` and `design.changes` over REST or MCP. The credential selects the tenant; part IDs, base revisions, proposal IDs and change cursors are resolved only there. A proposal is non-current. Only a named person in the tenant's sourcing policy can adopt via `lsh` on the hub. Customers cannot call `design.submit`, `design.adopt` or `design.decline`.

Configure the pinned SolidCraft worker with `"sandbox": "linux"` on Linux, using a distro Python and `/usr/bin/bwrap` with unprivileged user namespaces enabled, or `"sandbox": "macos"` with macOS `sandbox-exec`. Gateway preflight, proposals and submissions from source refuse to run without a sandbox; a sandbox that cannot start does not fall back to direct execution. On Linux the worker sees a private mount, PID, IPC and network namespace, the configured executable files and system libraries read-only, and its own work area. Do not declare sensitive files as worker dependencies or run an operator-supplied worker that is not trusted.

Each rebuild gets a fresh private work area and no inherited environment, with home, temporary and XDG paths inside it. The worker rejects traversal, symbolic links, command-script operations outside design and more than 64 source files, 4 MiB of source or 1,024 commands. CAD and STEP imports run inside the sandbox with CPU, file and descriptor limits, a wall-clock deadline, and bounded output collection. Linux also enforces a worker address-space limit; macOS does not impose a worker memory limit. Each STEP output is limited to 64 MiB, with 128 MiB total. The runner also watches aggregate temporary workspace growth; that watchdog is not a filesystem quota. The hub's Rust geometry inspection measures the rebuilt outputs separately; it does not run CAD commands or resolve file paths from STEP.

### Face-targeted design requests (D4.4)

- **Request agent fix** pins a plain-text goal to a saved part revision. To attach geometry, select a face, edge, body or point on the saved design before opening the form. The app reads SolidCraft's selection at that moment; clear the attachment in the form to file only the goal. Unsaved geometry and proposal previews cannot supply a target for a saved revision. The request does not edit the design or start an agent.
- **Open requests** appears in the live Design results panel alongside Proposals. A person can dismiss a request there without changing the design. Reopening an adopted revision uses its stored proposal verification for measurements and DFM when no separate check evidence exists.
- The staff-only REST/MCP tools are `design.request {part, revision, goal, target?}`, `design.requests {part?, status?}` and `design.resolve_request {request_id, status, note?, proposal?}`. They also have `lsh design request`, `requests` and `resolve-request` commands. Target fields are `kind` (`face`, `edge`, `body` or `point`), optional `entity_id` and `label`, and optional three-number `point_mm` and `normal` vectors. Targets are revision-specific hints, not enduring references across rebuilt geometry.
- `design.propose` accepts an optional `request_id` on the same part and base. Adoption resolves the linked open request; declining the proposal dismisses it. Open requests appear in `design.context`, and filing and closing appear in `design.changes` as `design_request` and `design_request_resolved`. Requests replay through `lsh verify`. Customer agents cannot call the staff-only request management tools.

### Ask an agent from Design (D4.6)

1. Open or save a harness design and enter a plain-English goal under **Ask a design agent**. The part's saved revision must still be current. On a multi-body design, choose a saved part or let the selected body pick it. **Attach selection from saved geometry** includes an optional face, edge, body or point hint, but only when the active editor revision still matches the saved one. Unsaved changes are neither sent nor replaced.
2. **Run agent** files a `design.request` and launches the command from **Settings → Design Agent**. Without a runner, **Copy MCP prompt & setup** files the same request and copies a prompt and registration JSON for a local stdio MCP client. Paste the setup into your client and send the prompt there. Both paths name the saved part and revision, the request ID and the recorded geometry hint.
3. The agent reads `design.context`, dry-runs with `design.preflight`, and submits through `design.propose` with the same base and request ID. The app checks `design.changes` for the linked proposal, not the runner's exit code or text. A checked proposal appears in the **Proposal inbox** for **Safe Preview**, **Adopt** or **Decline**. If the run fails or is cancelled, its filed request remains in **Open requests**. Cancellation stops the configured command; it cannot undo a proposal already recorded.

The prompt needs stored SolidCraft design JSON, or a build123d script when that engine is set up ([D4.7](#a-second-engine-build123d-d47)). For a STEP-only revision, open and save an editable design before using the prompt. If the revision has saved parameter overrides, open it and save the editable SolidCraft design first. This preserves the applied values in the design JSON; the prompt does not hand the agent the original, unapplied source.

For Claude Desktop, choose **Connect Claude Desktop** once per workspace and restart Claude Desktop once to load the new connection. The app adds or updates just that workspace's server in Claude's settings; it does not remove other servers. With a saved design open, use **Copy Claude prompt** to file a pinned request and paste the prompt in Claude. The same connection also supports requests typed directly in Claude: `design.active` discovers the saved parts and revisions open in Design. The local server reads that scope afresh on each call, so adopting or saving a new revision requires neither a configuration edit nor a Claude restart. All edits still go through sandboxed preflight and checked proposals, and only a person can adopt them. Unsaved editor content is not exposed.

On this connection, `design.changes` can infer the part for an initial read at `after_seq: 0` when only one part is open. To continue, explicitly pass that same part and use the returned `next_cursor` as `cursor`. For a different part, start again at `0`.

Design agents receive the [autonomous design skill](../.claude/skills/design-autonomous/SKILL.md) in MCP initialization and through the `design.autonomous` MCP prompt. The app uses that same prompt for copied instructions and configured runners. Agents are directed to choose reasonable defaults without asking clarifying questions, iterate with preflight, record assumptions and open choices in the proposal rationale, and recover from a stale base where their scope permits.

Enter a JSON array with the runner's absolute executable path and its arguments. The app substitutes `{mcpConfig}` (the path to the generated MCP registration JSON) and either `{promptFile}` or `{prompt}`, without invoking a shell. For example, a runner that accepts a registration file and prompt file can use:

```json
["/absolute/path/to/runner", "--mcp-config", "{mcpConfig}", "--prompt-file", "{promptFile}"]
```

Use the flags your client supports or point Settings at a wrapper that reads those files and invokes your client. For example, Claude Code can use `["/absolute/path/to/claude", "--strict-mcp-config", "--mcp-config", "{mcpConfig}", "-p", "{prompt}"]`; configure its permissions and sign-in in the client. For Codex, Gemini CLI, or a remote model (including an OpenAI- or Anthropic-compatible endpoint), use an MCP-capable runner or adapter that accepts the generated stdio registration locally and talks to that backend. The app does not call a model API itself.

Use the client's sign-in, Keychain or inherited environment variables for credentials; do not put tokens in the command, prompt or goal. The app stores the command template in Mac preferences and does not retain the runner's stdout or stderr. A configured command runs with your Mac user's permissions; use a runner and model you trust with the saved design data.

The generated registration runs the bundled `lsh serve-mcp --staff --design-part … --design-revision … --design-request …` against the current workspace, using the bundled design worker in the macOS sandbox for rebuilds. The app files the request through `design.request` as `design-prompt`, and the runner proposes as `design-agent`. These service identities must not be named approvers; the app's person-controlled decisions still use the workspace actor. Scoped stdio only exposes `design.context`, `design.preflight`, `design.propose` and `design.changes` to the runner. It checks their applicable pins and does not allow the runner to file requests, save, adopt or decline. The prompt flow never sends a document change command to the editor. The configured agent runner itself is not sandboxed.

### A second engine: build123d (D4.7)

**Decision (Mario, 2026-12-23):** an agent picks the engine for each part, SolidCraft for ordinary editable CAD and build123d for shapes that need a program, and both go into the same proposal inbox. build123d results must be viewable live in the Design tab.

- **Engines.** `lsh --design-worker <file>` may be repeated. An engine is known by the `name` in its declaration; the first is the default, and two of one name are refused. `design.preflight`, `design.propose` and script `design.submit` take an optional `engine` (`--engine`, or `engine` in a submission spec). Left out, the default runs, so existing callers are unchanged. Give every `--design-worker` before the command or every one after it; `lsh` reads one place only. A server starts without an added engine that no longer loads, and says so on stderr. An unknown name is refused with the names the hub has. `design.rebuild` always uses the engine that first built the submission.
- **What the agent sees.** `design.context` lists `design_engines`, the default first. `design_source` gives the `engine` that rebuilds the saved source (null when it was not recorded; leave `engine` out then) and, for a script, its text in `files`, so an agent can edit it again. Files that are not text are named in `omitted_files`. A proposal carries no parameter values, so a base script saved with some adds a finding that lists them. The [autonomous design skill](../.claude/skills/design-autonomous/SKILL.md) says when to pick each one.
- **Lost feature history is stated.** A script that replaces a SolidCraft design JSON sets `replaces_feature_history` and adds a finding, in preflight and in the stored proposal report. The proposal card shows the engine and a warning.
- **Live view.** A build123d proposal opens by itself in a preview tab while its base revision is open, as a SolidCraft one does. The tab shows the STEP the hub rebuilt, because the editor cannot run Python. A revision made by a script, adopted or submitted, opens from **Harness revision** the same way. What appears is each checked proposal, not the agent's preflight attempts; this is the same for both engines.
- **Live auto-apply** previews a proposal that would replace an editable SolidCraft design, but leaves adopting it to a person. Once a part is a script, later script proposals apply like any other.
- **Setup.** The app bundles only `build123d_worker.py`. In **Settings → Design Agent**, give the full path of a Python that has build123d, then choose **Connect Claude Desktop** again and restart Claude once. Connecting first rebuilds a small box through the macOS sandbox, and changes nothing in Claude's settings if that fails. Configured runners and copied setups get the same engines.
- **Safety.** Every gateway call needs the engine it names to be sandboxed; the default's sandbox does not cover another. A build123d script is a program, so customer agents may use only the default engine (this limit is pending Mario's approval).

To make the Python environment, in a folder that is not directly under the home folder:

```bash
python3.12 -m venv ~/Lightspeed/build123d && ~/Lightspeed/build123d/bin/python -m pip install build123d==0.15.0 nanocct==8.0.2.2
```

On Linux the sandbox shows a worker only `/usr/lib`, `/lib` and the files its command names, so the environment must sit under `/usr/lib` and be made with `python3 -m venv --copies`.

## What stays out

- **No network.** The web view loads only from the app bundle and blocks every other request. The release web build includes SolidCraft's optional anonymous usage statistics; with the network blocked nothing is sent. A build without the `usage-stats` feature is the cleaner answer and is a later choice.
- **No persistent browser storage.** The web view uses a nonpersistent data store. A SolidCraft browser save is not a hub revision; use **Save to harness** to keep the design in the workspace.
- **No second CAD.** The tab adds no modelling of its own. What SolidCraft can do, the tab can do, and each SolidCraft update that is pinned brings its features.

## Brand

SolidCraft's code is MIT or Apache-2.0. Its name, logo, app icon and some interface icon artwork are under a separate brand licence. Mario confirmed permission for this internal tool. The bundled SolidCraft app draws its own branding; the Harness app and tab retain their own names.

## Steps

| Step | What | Where | State |
|---|---|---|---|
| D1 | The design worker takes a design saved as JSON (what `document.export` gives) as a design, and accepts the pinned macOS `solidcraft-cli` beside the Linux one | `python/workers/solidcraft_worker.py` | Built |
| D2 | Bundle the pinned web build and CLI in the app; the Design tab with New, Open from a revision and Save to harness | `scripts/build_mac_app.sh`, `macos/App/DesignPage.swift`, `macos/Harness.swift` | Built |
| D3 | The results panel beside the editor | `macos/App/` | Built |
| D4.0 | Refuse design saves based on stale part revisions | `design.submit`, CLI and gateway, Design tab | Built |
| D4.1 | Read-only `design.context`, zero-commit `design.preflight`, and SolidCraft feature-history DFM-fix prompt/guidance (staff-only) | `harness-core`, `harness-gateway`, `harness-cli`, tests | Built |
| D4.2 | Checked proposal revisions, person-only adoption, decline and sequence-based design change feed | `harness-core`, `harness-gateway`, `harness-cli`, tests | Built |
| D4.3 | Live Mac proposal inbox, separate-document preview, person-controlled decisions and reopening adopted revisions | `macos/`, `harness-core`, tests | Built |
| D4.4 | Revision-pinned design requests with optional selected geometry, a live Mac request inbox and checked results for reopened adoptions | `macos/`, `harness-core`, `harness-gateway`, `harness-cli`, tests | Built |
| D4.5 | Sandboxed SolidCraft rebuilds and tenant-scoped gateway tools for customer proposals | `harness-cli`, `harness-core`, `harness-gateway`, SolidCraft worker | Built |
| D4.6 | Model-agnostic prompt bar, local scoped MCP runner and copy setup | `macos/`, `harness-cli`, `harness-gateway`, tests | Built |
| D4.7 | Named design engines: build123d beside SolidCraft, picked per call, in the same inbox and live preview | `harness-core`, `harness-gateway`, `harness-cli`, `macos/`, tests | Built |

D1 needs no Mac. D2 and D3 are built and checked on a Mac, in Studio light and dark, with `bash scripts/build_mac_app.sh` then `bash scripts/test_mac_app.sh`.

## Limits

- **Web view check.** The pinned editor rendered in the in-app WKWebView on an Apple silicon VM running macOS 26.6.2. Its 260 MB WebAssembly module started, and the bundled dedicated compute worker answered with its ready frame.
- **build123d is not editable in the tab.** Its result opens as STEP geometry. Saving that copy records the part's next revision as a SolidCraft design holding the imported shape, not a change to the script; ask an agent to change the script.
- **An agent on the Claude connection works on open parts.** It proposes changes to a saved revision that is open in Design, with either engine; it cannot start a new part there.
- **Source files.** Save submits one design JSON file. Linked files are not embedded by the browser export API and are not copied by the tab.
- **App size.** The web build is 260 MB of WebAssembly and the macOS `solidcraft-cli` is about 360 MB, so the app grows by about 620 MB before compression.
- **The worker needs Python 3.** The design worker is a Python script. On a Mac that means `/usr/bin/python3`, which needs Apple's command line tools.
- **Local Mac app configuration.** The app's direct Save to harness command still uses `"sandbox": "none"` for the person's own designs. It is not a gateway configuration for processing customer source.
