# Lightspeed Harness

The engineering-agent harness for Lightspeed OS, by Lightspeed Metal Limited (Auckland, New Zealand).

The harness lets agents submit, inspect, check and quote parts, with results tied to evidence. The roadmap adds design edits, machining plans and release, including a planned machining engine for 3-axis, 4-axis, 3+2 and simultaneous 5-axis work. The same contracts serve Lightspeed's own component R&D and customers' agents.

## Status

Each area's build status is kept in [docs/status.toml](docs/status.toml) and copied here by `scripts/status.py`. No real machine, controller or live model has been used.

<!-- status:begin -->
<!-- Written by scripts/status.py from docs/status.toml: edit that file, not this table. -->

| Area | State | Built | Not built | Decisions |
|---|---|---|---|---|
| [Foundations (phase 0)](docs/13-roadmap.md) | built | Artifact store, hash-chained event log per tenant, revision graph, hub, units | - | not stated |
| [Part understanding (phase 1)](docs/05-geometry-and-cad.md) | built | STEP and STL reading, measurement, features, SVG views, requirements and intake | Faces other than planes and cylinders; drawings and AP242 PMI intake | not stated |
| [Advise and quote (phase 2)](docs/08-customer-agents.md) | built | DFM against declared shop capability (size, material, holes, thin sections, inside corners), options, revision-bound quotes over MCP and HTTP | DFM of slots and pockets narrower than a tool, holes and pockets at the bottom of a deeper pocket, walls taller than a tool reaches and fillets along a floor; prices for threads, finishes, tolerances and inspection | not stated |
| [Multi-axis engine](docs/15-multi-axis-engine.md) | partly built | Steps 1-3 (stock model, kinematics, move verifier) and step 4 (3-axis CAM, ISO post, independent reader, release gate) | 4-axis, 3+2 and simultaneous 5-axis programs | not stated |
| [Cutting maths](docs/15-multi-axis-engine.md) | built | Chip thickness, Kienzle forces, spindle power and torque, tool deflection | - | not stated |
| [R&D harness](docs/16-rnd-harness.md) | built | Experiments, trials with evidence, hub-computed verdicts, promoted practices | - | not stated |
| [Run ledger](docs/17-run-ledger.md) | partly built | Steps 1-7 and the step 8 tooling | The ledger-value (measures) experiment has not been run | not stated |
| [FieldCraft analysis](docs/18-fieldcraft.md) | partly built | Steps 1-3: the worker, known-answer cases, simulated block trials, advisory thin-section DFM | Later steps; no real FieldCraft run has been used | approved |
| [Product development](docs/19-product-development.md) | partly built | Steps 1-10, 3b and 11 (gateway tools for staff, Mac app Products screens) | Steps 12 and 13 | not stated |
| [Tool management](docs/20-tool-management.md) | built | Steps 1-9: hub records, lsh tooling, the harness-cam bridge, Mac app Tools section | - | pending |
| [Jobs and setup sheets](docs/21-jobs-and-setup-sheets.md) | built | Steps A1, A2, B, C and D: job records, the release gate, export, setup sheets, Mac app Jobs and Gate tab | - | pending |
| [Job editor](docs/22-job-editor.md) | built | Steps M1, M2, S, C and O: new jobs and versions, machine setups, cutting and force data, launch options | - | pending |
| [Toolpath tab](docs/21-jobs-and-setup-sheets.md) | built | The job.toolpath read and the Mac app's top, side and height views | - | pending |
| [Design tab](docs/23-design-tab.md) | built | Steps D1-D4.6: SolidCraft editor, saves through the hub, proposals from staff and customer agents, inboxes, design requests, the Design agent prompt bar | - | not stated |
| [Live ordering and agent conversion](docs/24-live-ordering-and-agent-conversion.md) | built | Orders, mandates with totals, lead times, the shop queue and inbox, and fulfillment over serve-mcp and serve-http; per-address connection limits and a header deadline | - | pending |
| [Preflight, onboarding and physics quotes](docs/25-preflight-onboarding-and-physics-quotes.md) | built | Stateless preflight, atomic quote submission, trial onboarding with per-address sign-up and per-token call and storage limits, thin-wall physics DFM and pricing | - | pending |
| [Signed acts](docs/decisions/0004-named-person-identity.md) | built | Person and recovery keys; every entry in an approver's name signed over its content and checked on replay; lsh --sign-key and --sign-with-caller; Mac Secure Enclave signing | SSH keys and hardware keys other than the Secure Enclave | approved |
| [Agent-first codebase](docs/26-agent-first-codebase.md) | partly built | Steps 1-12, 14 and 18: status file, AGENTS.md map, one check command, docs checks, command catalogue, recipes, glossary, Swift checks on Linux, working in parallel | Steps 13 and 15-17: generated clients, smaller documents, the rest of the hand-kept lists, .mailmap | pending |

<!-- status:end -->

## How it fits together

![The harness in layers: callers, gateway, hub, workers and stores](docs/assets/architecture-layers.svg)

![One job from request to inspected part, in eleven steps](docs/assets/architecture-one-job.svg)

Solid boxes are built and tested on `main`; dashed boxes are on the roadmap. The [architecture document](docs/02-architecture.md) explains each part.

## Why it exists

Many products generate 3D geometry. Few prove a result is correct, and fewer connect that proof to a real machine and a measured part. The roadmap aims for one chain of evidence:

```
Requirement -> Revision -> Job manifest -> Program -> Release -> Run -> Inspection
```

Every link is a hash reference, so any finished part can be traced back to the requirement, the exact design revision, the machine profile, the program, the approvals and the measurements.

## Principles

1. The model proposes; deterministic code decides.
2. Nothing is true without evidence. A tool reporting success is not evidence.
3. Refuse instead of guessing.
4. The checker does not trust what it checks.
5. Machines are declared, never assumed.
6. Customer agents are first-class and the harness is customer-agnostic, from hobbyists to industry professionals: same commands, narrower permissions.
7. Models, engines and machines are swappable; data and memory are ours and our customers'.
8. Every failure becomes a permanent test, rule or tool fix.

## Documentation

To run it on your laptop, start with [Getting started](docs/getting-started.md). For the design, see the [documentation index](docs/README.md).

| Topic | Document |
|---|---|
| Vision and principles | [docs/01-vision-and-principles.md](docs/01-vision-and-principles.md) |
| Architecture | [docs/02-architecture.md](docs/02-architecture.md) |
| Data model | [docs/03-data-model.md](docs/03-data-model.md) |
| Tools and agent loop | [docs/04-tools-and-agent-loop.md](docs/04-tools-and-agent-loop.md) |
| Geometry and CAD | [docs/05-geometry-and-cad.md](docs/05-geometry-and-cad.md) |
| CAM and verification | [docs/06-cam-and-verification.md](docs/06-cam-and-verification.md) |
| Devices and MHS | [docs/07-devices-and-mhs.md](docs/07-devices-and-mhs.md) |
| Customer agents | [docs/08-customer-agents.md](docs/08-customer-agents.md) |
| Safety and release | [docs/09-safety-and-release.md](docs/09-safety-and-release.md) |
| Memory, context and models | [docs/10-memory-context-models.md](docs/10-memory-context-models.md) |
| Evaluation | [docs/11-evaluation.md](docs/11-evaluation.md) |
| Security, tenancy and observability | [docs/12-security-tenancy-observability.md](docs/12-security-tenancy-observability.md) |
| Roadmap | [docs/13-roadmap.md](docs/13-roadmap.md) |
| Open questions | [docs/14-open-questions.md](docs/14-open-questions.md) |
| Multi-axis machining engine | [docs/15-multi-axis-engine.md](docs/15-multi-axis-engine.md) |
| R&D harness | [docs/16-rnd-harness.md](docs/16-rnd-harness.md) |
| Run ledger | [docs/17-run-ledger.md](docs/17-run-ledger.md) |
| FieldCraft analysis | [docs/18-fieldcraft.md](docs/18-fieldcraft.md) |
| Product development | [docs/19-product-development.md](docs/19-product-development.md) |
| Tool management | [docs/20-tool-management.md](docs/20-tool-management.md) |
| Jobs and setup sheets | [docs/21-jobs-and-setup-sheets.md](docs/21-jobs-and-setup-sheets.md) |
| Job editor | [docs/22-job-editor.md](docs/22-job-editor.md) |
| Design tab | [docs/23-design-tab.md](docs/23-design-tab.md) |
| Live ordering and agent conversion | [docs/24-live-ordering-and-agent-conversion.md](docs/24-live-ordering-and-agent-conversion.md) |
| Preflight, onboarding and physics quotes | [docs/25-preflight-onboarding-and-physics-quotes.md](docs/25-preflight-onboarding-and-physics-quotes.md) |
| Agent-first codebase | [docs/26-agent-first-codebase.md](docs/26-agent-first-codebase.md) |

## Research

The design rests on a review of 18 public code bases read at pinned commits, the wider landscape of agentic CAD and CAM products, and current harness-engineering practice.

- [Code reviews and comparison](docs/research/code-reviews/README.md)
- [Landscape](docs/research/landscape.md)
- [Harness lessons](docs/research/harness-lessons.md)
- [Existing Lightspeed assets](docs/research/existing-lightspeed-assets.md)

## What is and is not proven

| Proven here | Not proven |
|---|---|
| The reviewed sources say what the reviews report, at the stated commits | Any behaviour of a closed product |
| camlib's Rust test suite passes (513 passed, 5 ignored) | Any vendor benchmark figure |
| The quoting engine's test suite passes (340 tests) | Anything on a real machine, controller or live model |
| Phase 0 behaves as its 21 tests state: hashes, replay from the log, refusals, tenant separation, damage detection | Phase 0 under concurrent writers, power loss or large files |
| Phase 1 measures five fixed STEP parts to within 1e-9 of hand maths, and their STL exports agree by a second method to 0.1% | Geometry beyond planes and cylinders bounded by lines and circles; drawings, PDF or AP242 PMI intake; any real model turn |
| The R&D harness computes verdicts and records simulated stock trials with hub-stored evidence | Any experiment on a real machine, external simulator or live model |
| The [phase 2 exit proof](crates/harness-gateway/tests/exit_proof.rs) was run: a scripted MCP client gets a blocking finding and a refusal, submits revised STEP files, compares quotes against hand calculations, and reads the earlier quote as void. An HTTP test verifies bearer-token authentication and tenant isolation. | Quote accuracy against actual machining, automated CAD edits, order tools, or delegated identity |
| The [step 3 move suite](crates/harness-kinematics/tests/verify.rs) passes known-clear moves and blocks declared limit violations and contacts, including between clear endpoints. | Finish tolerance or net shape; real X1 limits and geometry; controller feed or interpolation; release-gate integration |

## What is built

| Piece | What it does |
|---|---|
| Artifact store | Keeps each file once, under the SHA-256 of its bytes, and re-checks the hash on every read |
| Event log | Append-only log per tenant; each entry names the hash of the one before, so edits, removals and a shortened log are detected |
| Revision graph | A revision's identifier is the hash of its contents; each new revision names its parent |
| Hub | The only way to change anything: checks a command, logs it, then applies it. A refused command changes nothing and says how to recover |
| Units | Every length carries its unit (um, mm, cm, m, in, ft); a bare number is refused |
| Requirements and questions | Each requirement quotes its source and stays a claim until a person confirms it; what cannot be read for certain becomes an open question |
| Intake reader | Reads a plain-text request into requirements and questions, quoting each line exactly, and lists the lines it did not read |
| Geometry worker | `crates/harness-geometry`: reads STEP and STL, checks the solid is closed, measures volume, area and box, finds holes, bosses and thin sections with stable identifiers, draws SVG views |
| R&D harness | Experiments with a pass rule fixed up front, trials with evidence, a verdict computed by the hub, and practices promoted from supported results. See [R&D harness](docs/16-rnd-harness.md) |
| Run ledger | Versioned procedures, run attempts, deviations, stale-checked approvals, linked events, receipts and reverse lookups (`lsh run`). Steps 1–7 and step 8 tooling are built; the human ledger-value experiment is pending. See [Run ledger](docs/17-run-ledger.md) |
| R&D runner & workers (Python) | The agent-side piece that drives an experiment from open to a promoted practice through `lsh`, plus SolidCraft, FieldCraft and Specify PMI workers. See [`python/`](python/README.md) |
| Cutting maths | `crates/harness-cutting`: closed-form milling chip thickness, Kienzle cutting forces, spindle power/torque, tooth-passing frequency and stepped-tool bending/shear deflection |
| Measurement readers | Read a measurement or simulation report (CSV or JSON) into named values with units; refuse a missing unit, a non-number or an undeclared kind. Not yet called by the hub |
| Multi-axis stock model | Tracks definite and possible material in box and round blanks, including undercuts and joint-linear rotary sweeps |
| Multi-axis verifier | Checks joint-linear moves against declared axis limits, stock, protected target material, tool assembly and attached body envelopes |
| Phase 4 CAM & release gate | `crates/harness-cam`: canonical job manifest compiler, 3-axis planners (`Face`, `PocketRect`, `ContourRect`, `Drill`), move-by-move stock/collision/cutting-physics verification, ISO RS-274 postprocessor, independent G-code decoder & Stage 8 re-verifier, and the eight-condition release gate (library crate; not yet wired into `lsh`) |
| Experiment design | Expands a parameter grid (for example stepover x feed) into a bounded, repeatable list of experiment arms (full factorial, OFAT, sampled, Latin hypercube, shuffled, replicated, filtered). Not yet called by the hub |
| Evidence | Inspections, requirement checks and DFM checks are recorded with reports and the inputs they depend on |
| Shop declarations and advice | Staff declare versioned machine profiles and a price book; customers can discover machine limits, run DFM and ask for estimated effects of changes |
| Quotes | Price the latest checked revision from declared rates, store the quote against evidence and shop declarations, and report its status or compare it with another quote |
| Customer gateway | One tool list over MCP stdio and bearer-authenticated HTTP: customer tools for everyone, plus product development tools for a staff credential |
| Product development | Products and product revisions, a bill of materials with sourcing, offers and cost roll-up, builds and lots, product requirements and a verification matrix, design submissions rebuilt in a sandboxed worker, assembly checks and STEP assembly import, design studies with a review packet, maturity gates and change impact, and design autonomy levels with a task suite. See [docs/19](docs/19-product-development.md); its limits are listed there. No real model has been run |
| Mac app | A macOS app over `lsh`: parts, quotes, the shop, activity and a Products section. Built and tested by `scripts/build_mac_app.sh` and `scripts/test_mac_app.sh` |
| `lsh` | Command-line client for the hub, including `lsh research` and `lsh run`, and launcher for both customer transports |

The code is Rust, in `crates/harness-core`, `crates/harness-geometry`, `crates/harness-gateway`, `crates/harness-cli`, `crates/harness-kinematics`, `crates/harness-cutting`, `crates/harness-cam`, [`crates/harness-measurements`](crates/harness-measurements/README.md) and `crates/harness-experiment-design`. The agent side is Python, in [`python/`](python/README.md).

```sh
cargo build
export LSH_ROOT=./data LSH_TENANT=acme LSH_ACTOR=mario
target/debug/lsh create-part bracket "Bracket"
target/debug/lsh add-artifact bracket.step --media-type model/step
target/debug/lsh create-revision bracket --artifact geometry=<digest> --artifact mesh=<digest> --unit mesh=mm --quantity 10
target/debug/lsh inspect-geometry <revision> --cross-check mesh
target/debug/lsh read-intake bracket <request digest>
target/debug/lsh confirm-requirement <requirement> --feature <feature id>
target/debug/lsh check-requirements <revision>
target/debug/lsh verify
```

`lsh` exits 0 on success, 1 when a command is refused, 2 for bad arguments, and 3 when an inspection or check ran and did not pass.

Exact measurement covers planes and cylinders bounded by lines and circles; other faces are reported, not approximated, and a mesh export measures them.

For phase 2, set `LSH_SHOP` or `--shop` to the shop tenant. From that tenant, use `lsh declare-machine-profile profile.json` and `lsh declare-price-book prices.json`. Use `lsh serve-mcp` with the caller's tenant and actor, or `lsh serve-http --bind 127.0.0.1:8080 --credentials credentials.json` for HTTP. See [customer surfaces](docs/08-customer-agents.md#surfaces) and [phase 2 shop data and quotes](docs/08-customer-agents.md#phase-2-shop-data-and-quotes).

The hub serializes writes per tenant and reloads state after another process commits. A running server can read shop declarations written by a separate CLI process using the same data directory. Keep HTTP on loopback or behind a TLS proxy.

The verifier checks collisions and gouges against declared geometry. For rectangular blanks and targets, a [shared grid refined near target faces](docs/15-multi-axis-engine.md#step-3-collision-and-limit-proof) gives finer clearance checks without refining the whole blank. This is not proof of finish tolerance or net shape. The verifier models joint-linear sweeps, not controller-specific tool-centre-point compensation. Possible contacts, missing speed limits for moving axes, and rapid moves labelled as cuts block the move.

## Repository checks

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python3 scripts/check_docs.py
cargo build -p harness-cli && (cd python && python3 -m unittest discover -t . -s tests)
```

These run on each pull request, in four workflows: `rust` (`test` on Linux, and `test-macos`, which runs the workspace tests on macOS, among them the worker sandbox tests), `python` (Python 3.10 and 3.12, and the `solidcraft`, `fieldcraft` and `specify-pmi` worker jobs), `docs` and `Mac app` (`package`, which builds the app and runs its smoke test). The docs check confirms that every document has frontmatter and that every relative link resolves.

## Licence

Proprietary. Copyright Lightspeed Metal Limited. All rights reserved. Open sourcing may be considered later.
