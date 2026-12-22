---
title: "Harness: open questions"
status: Current
last_updated_utc: "2026-12-21"
---

# Open questions

Items that need Mario's decision, outside advice or more evidence. Nothing here is assumed in the design.

## Decided by Mario

| Decision | Recorded in |
|---|---|
| The harness is a standalone product in its own repository. | [Architecture](02-architecture.md) |
| It is customer-agnostic, from hobbyists to industry professionals. | [Customer agents](08-customer-agents.md) |
| It includes its own engine for 3-axis, 4-axis, 3+2 and simultaneous 5-axis. | [Multi-axis machining engine](15-multi-axis-engine.md) |
| The harness runs first, the job is costed from its output, then everything is scheduled. | [Roadmap](13-roadmap.md) |
| It is proprietary for now. Open sourcing will be considered later. | This page |
| Rust for the hub, gates and machining engine; Python for the agent side. | [Architecture](02-architecture.md) |
| The tool forms (define a cutter or holder, declare a tool capacity, record cutting data, attach evidence) belong in the Mac app, because Mario works only through it. Decided 2026-12-12. | [Tool management](20-tool-management.md#the-mac-apps-tools-section), [jobs and setup sheets](21-jobs-and-setup-sheets.md#step-d-the-tool-forms) |
| Simulated results, FieldCraft's included, may pass the `concept` and `prototype` product gates when clearly labelled simulated: "Allow, labelled simulated" (2026-12-20). At `pilot` a measured pass is still needed: a current, passing simulated result is only a finding a named person may accept, and a failed, uncertain or stale one blocks, and FieldCraft gates nothing on the shop floor until X1 cuts qualify it. | [Product development](19-product-development.md#maturity-gates-and-change), [FieldCraft](18-fieldcraft.md#gates) |
| The harness is also an internal tool for developing Lightspeed's own products, with text-to-CAD. It is designed for models far better at text-to-CAD than today's, and it covers every stage of product R&D (2026-12-02). | [Product development](19-product-development.md) |

## For Mario

| # | Question | Why it matters |
|---|---|---|
| 1 | What default mandates and limits apply to a new account? | Sets how much an agent may commit without a person confirming |
| 2 | Is a product name wanted for the harness? | The documents use a plain description |
| 3 | Which jobs, if any, may ever be released without a person's review? | Sets the top autonomy level |
| 3a | Who may promote or retire an [R&D practice](16-rnd-harness.md): any actor, or only a person other than the one who ran the trials? | Today any actor may; there is no permission check yet |
| 3b | May a practice proven only by simulated trials be used by planners, or must it be measured first? | Today it may be promoted and stays labelled simulated |
| 3c | Is the R&D verdict rule acceptable: at least 3 trials per arm, the declared improvement, and a difference above two standard errors? | Sets how easily a new strategy, tool, material or setting is accepted |
| 3d | The six [run ledger decisions](17-run-ledger.md#decisions-for-mario): first workflow, ad-hoc runs, logging refusals, who approves, retention, closing incomplete runs | Steps 1–7 and step 8 tooling are built under the listed defaults; decisions remain open until Mario approves or changes them |
| 3e | The twelve [product development decisions](19-product-development.md#decisions-for-mario): scope, customer access, first product, processes, suppliers, listing captures, who approves, top autonomy level, ordering, retention, electronics, build order | Each has a default, and steps 1 to 10, 3b and 11 are built on the defaults |
| 3f | Who may declare a tenant's first sourcing policy, which names the first approvers? ([limits of sourcing](19-product-development.md#limits-of-sourcing-and-cost)) | Today any staff actor may. After that only a current approver may declare a new policy. Fixer's recommendation: refuse a first policy whose approvers include its signer, unless a start-up flag allows it, so a single-person tenant can still start |
| 3g | Is a stored FieldCraft report taken as the engine's word, or must a named person accept it, or must the allowed engine hashes be pinned in a policy? ([limits of verification](19-product-development.md#limits-of-verification)) | Today it is recorded as written. A report with no known-answer case is refused |
| 3h | May a non-approver record a measured result (inspection or test) for a revision that has no finished build? | Today yes. The hub needs a named build of that revision and a stored file, not a finished build. Fixer's recommendation: require the named build to be finished, in the hub's check so replay agrees |
| 3i | Should the `production` gate run the `pilot` conditions again? ([limits of gates](19-product-development.md#limits-of-gates)) | Today no. A requirement that fails after the `pilot` pass does not block `production` |
| 3j | Should gate rules carry a version, so a later change to a rule cannot break replay of an older pass? | Today they carry none, so rules should not change once real data exists |
| 3k | Who may record a product task suite run? ([limits of autonomy](19-product-development.md#limits-of-autonomy)) | Today any staff actor, including the agent the suite measures. A later failing run with the same versions caps a class at D1, so whoever may record a run can lower a class. Fixer's recommendation: a declared runner identity that is neither the agent measured nor an approver, and until it exists require an approver |
| 3l | How are prices in currencies without 100 minor units, such as JPY, to be costed? | Today a rate is refused for any currency outside NZD, AUD, USD, EUR, GBP, CAD, SGD, CNY, HKD and CHF, and such an offer is left out of a cost with a reason that says no rate can be declared for it yet |
| 3m | Who may declare the design worker, and should a named person declare the allowed worker and its pinned version? ([limits of design submissions](19-product-development.md#limits-of-design-submissions)) | Today whoever starts `lsh` with a declaration chooses it. Each submission records its name and its version, which includes a digest of the pinned and named files |
| 3n | Should the product task suite's held-back checks measure the brief's size and holes, and should the judge record the offer price instead of the agent? ([limits of proof](19-product-development.md#limits-of-proof)) | Built. The judge compares each part's overall size and holes, as the hub measures them, with the brief. The agent still records the offer, because recording it is part of the work, but the judge compares its supplier, currency and price with the brief's listing, and an invented one fails the task. Still open: the three headroom tasks cannot be passed as they are, so no run can qualify a class for D3 |
| 3o | Should the hub keep a history of the substitutions on a build line? | Today only the current one. Earlier ones survive in the log |
| 3p | Should a fractional JSON number be refused everywhere, with fractions accepted as strings only? | Today only a fractional number with more than 15 significant digits is refused, and the guard has a gap: `2.5000000000000001` as a number is read as 2.5 and accepted, while the same text as a string is refused |
| 3r | Should a worker's recorded version include its library version, for example the build123d version? | Today it covers the pinned files, the program unless it is a system program, and the files named by full path. It does not cover a system interpreter or the libraries a program loads |
| 3s | Should the Mac app use the macOS short name as the actor even when the hub would refuse it, or suggest a corrected name? | Today it suggests a corrected name, shown in Settings |
| 3t | Should a long `lsh` call in the Mac app end with a cancel button or a fixed timeout? | Today the app sets no timeout. Only a job run or recheck in the Jobs section can be stopped, with its Stop button ([jobs and setup sheets](21-jobs-and-setup-sheets.md#what-a-run-costs-and-where-it-waits)); every other call runs until it finishes |
| 3u | Should the Drawing sheet and Workstation shells of the Mac app have a Settings button? ([limits of the Mac app](19-product-development.md#limits-of-the-mac-app)) | Today Settings opens only from the app menu and the keyboard shortcut. Fixer's recommendation: a Settings icon beside the tenant label in each bar |
| 3v | Should the status and accent colours used as small label text be changed so each passes 4.5:1 contrast? | Today the test requires 3:1 for them, and four measured below 4.5:1 as small text. Fixer's recommendation: darken the light-theme warnings, lift Workstation's critical and accent, and raise the test minimum to 4.5:1 |
| 3x | Should a revision made only of bought, external or sub-assembly lines be able to pass `prototype`, and should a placed part whose geometry is not STEP have a way to be accepted? ([limits of gates](19-product-development.md#limits-of-gates)) | Today neither. Nothing is placed in the first case, so nothing may be accepted, and the second must be exported again as STEP. An agent at D3 cannot take a product with a bought line through `prototype` without a named person's two acceptances |
| 3y | How should a line that is part designed item and part substitute be recorded? ([limits of builds](19-product-development.md#limits-of-builds)) | Today it cannot be: a substitution replaces the whole line |
| 3z | Should two interfaces that describe one row of screws count the screws once? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today the fastener check adds the hole pairs of every interface that names the screw line, so the screw count is doubled |
| 3aa | Should a part that leaves a STEP file and returns get its old designator back? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today it gets a new one, and an interface that names the old designator stays uncertain until it is defined again |
| 3ab | Should an interface be able to be withdrawn? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today none can: a new interface stays, and a redefinition needs a named person. Fixer's recommendation: a named-person `interface.withdraw` event |
| 3ac | What should a joint do whose screw size has no listed clearance hole (M2, M2.5, M16)? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today the fastener check is uncertain. Fixer's recommendation: extend the table, or let the interface state its clearance diameter |
| 3ad | Should an agreed interface that a later revision drops a line of still count against `interfaces_match`? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today it does not: the interface is left out of that revision's check (`interfaces_left_out`) and the requirement is judged on the interfaces that apply. The alternative is to make the requirement uncertain while any interface is left out |
| 3ae | Should an interface first defined by an agent count toward a confirmed `interfaces_match`? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today it does, because a new interface is open to staff and nothing records that a named person agreed it. Fixer's recommendation: count only interfaces defined or confirmed by a named person |
| 3af | Should the hub run a design or assembly worker while the tenant's locks are held? ([limits of design submissions](19-product-development.md#limits-of-design-submissions)) | Now built the recommended way, pending this decision: the hub plans on a copy with no lock held and commits only if the log has not moved, and only a third try, after the log moved twice, plans holding the file lock. Before, a shop tenant that also held products stalled customer commands while a worker ran. A job run already works that way: it runs the engine with no lock held and checks again at commit ([jobs and setup sheets](21-jobs-and-setup-sheets.md#what-a-run-costs-and-where-it-waits)) |
| 3ag | May a finalist that rests on an assumption since answered differently still be chosen? ([limits of studies](19-product-development.md#limits-of-studies)) | Today yes. The review packet says so for that finalist under "What is not proven". Fixer's recommendation: refuse `study.choose` for it |
| 3ah | Should a rejected offer, or an alternate that waits for a named approver, be allowed as the source of a build line? ([limits of builds](19-product-development.md#limits-of-builds)) | Today yes; the cost roll-up refuses both. Fixer's recommendation: refuse both as a source |
| 3ai | Should a study's opener set its own budget? ([limits of studies](19-product-development.md#limits-of-studies)) | Today yes, and it may state no worker-time or model-spend limit. Fixer's recommendation: a person-declared budget ceiling per class at D2 |
| 3aj | Should confirming a part requirement or answering a part question need a named person? ([limits of verification](19-product-development.md#limits-of-verification)) | Today neither does, and `production` rests on both through `requirements.check`. Fixer's recommendation: have the gate require an approver as the confirmer |
| 3ak | What is the lead time of a made line? ([limits of sourcing](19-product-development.md#limits-of-sourcing-and-cost)) | Today a quoted or estimated line states none, so `lead_time_at_most` is uncertain for ever on a product with a made line, and no such candidate is ranked in a study. Fixer's recommendation: decide whether it is not applicable or a figure on the quote |
| 3al | Which system programs may a sandboxed worker run? ([limits of design submissions](19-product-development.md#limits-of-design-submissions)) | Today `/bin/sh`, `cp`, `cat`, `ls`, `rm`, `ln` and `sleep`, the last six only for the repository's shell test workers. Fixer's recommendation: let a declaration name the extra programs it runs, or move the tests to Python stand-ins, then drop those six from the production list |
| 3am | Does the product task suite's worker-setup check count as recording? ([limits of proof](19-product-development.md#limits-of-proof)) | Today it leaves a product, a design submission and a revision in the tenant, though a refused setup records no suite run. The alternative is to run the check in a throwaway root, which needs the tenant's policy copied. Fixer's recommendation: keep it and name it in the documents |
| 3an | Should the Mac app's "Ready to quote?" use a hub read for quote readiness? ([limits of the Mac app](19-product-development.md#limits-of-the-mac-app)) | Today its ticks are the latest run of two checks, and a line says the hub checks again when the job is priced. Fixer's recommendation: add a hub read that says whether "Price this job" would be accepted, then replace the ticks |
| 3ao | Should the Drawing sheet and Workstation shells of the Mac app have a Refresh control? ([limits of the Mac app](19-product-development.md#limits-of-the-mac-app)) | Today only Workspace, Refresh (Shift-Command-R) refreshes them, like the Settings button of 3u |
| 3ap | Should the Mac app's offer sheet require a GST basis when no price is typed? ([limits of the Mac app](19-product-development.md#limits-of-the-mac-app)) | Today it requires one only when a price is typed, because the app records offers with the price not stated |
| 3aq | Should the choices the core fixes of the final review made be overruled? ([limits of gates](19-product-development.md#limits-of-gates)) | Today a `pilot` finding with no result binds its acceptance to the requirement digest; an acceptance with no `about` replays and counts for nothing; a duplicate structural report is refused; an import row for an item already on a parent line is refused; the packet's cost column keeps the stored measure name |
| 3ar | The eight [tool management decisions](20-tool-management.md#decisions-for-mario): where tool capacity lives, tool number versus pocket, life on the serial, measurement before use, life limits before use, DFM reading the library, loading a worn tool, who returns a tool to service | Each has a default, and the built code follows it |
| 3as | The twenty-nine [jobs and setup sheet decisions](21-jobs-and-setup-sheets.md#decisions-for-mario): where jobs and qualification live, who records qualification, typed tools, failed runs, who accepts and approves, autonomy level, older versions, stock size, the run cap, the sheet before release, spindle nose and stiffness, bare manifests, staff only, unconfirmed requirements, no G-code stored before release, qualification step 1 as attestation, the engine revision, the shop machine checks, no run without a shop, the toolpath tab's choices, plain words for the engine's stop texts, declaring approvers from the Gate tab, no prefilled policy values, `done` and `reader_is_approver` from the hub, Inspect from the gate, local release times on screen, the inspected part fitting the finished part envelope (sizes sorted largest to smallest, within 0.01 mm), and the editor saying so before recording | Each has a default. Step A1, half of steps B and C, and step D are built on branch `feat/jobs-mac-app` under the defaults of decisions 1, 5, 10, 11, 12, 13, 14, 16 and 20, and the run half of 4: for example the grid cap of 2,000,000 cells, the work cap of 1.2e11, and runs refused with no shop. Changing one of those defaults now means changing built code. The others wait for step A2 |
| 3at | May machine qualification steps be recorded from the Mac app before phase 5 qualifies a real machine? ([jobs and setup sheets](21-jobs-and-setup-sheets.md#decisions-for-mario), decisions 3 and 17) | The four recorded steps are what lets the release gate pass condition 6. The design's default lets a named person record them, each with a stored evidence file and in strict order, for one shop machine. Each step is that person's attestation: the hub cannot tell whether the evidence shows a real decoder check, dry run, test cut and inspection |
| 3au | Should a job run have a cap on its moves alone, as well as the work cap? ([limits of jobs](21-jobs-and-setup-sheets.md#limits)) | Today the work cap (cells times moves times subdivisions, twice) bounds the moves only through the cells. With a grid of a few cells, a job of up to about 6e10 moves passes it and is planned in full, and its run time and memory were not measured. No sample job comes near it |

## Needs evidence

| # | Unknown | How to find out |
|---|---|---|
| 4 | The ToolDance X1's G-code dialect, tool-centre-point behaviour in G-code, tilted-work-plane support, network access, probing and status output. See [public controller claims](15-multi-axis-engine.md#tooldance-x1-public-claims-development-preview-not-verified). | Maker's documentation, then the machine itself |
| 5 | The X1's 5-axis kit axis names, trunnion design, pivot values and rotary limits. The [updated 4-axis kit](15-multi-axis-engine.md#tooldance-x1-4-axis-kit) has stated torque, work sizes and maximum load. | Maker's documentation, then measurement on the machine |
| 5a | The X1's rotary sign convention, linear and rotary rates and accelerations, pole warning cone, travel margins and rotary centre height; whether the updated 4-axis kit's 6 N·m is holding or drive torque. | Maker's documentation, then qualification on the machine |
| 6 | Which stock representation is accurate and fast enough for tilted tools | A measured comparison on fixed jobs |
| 7 | How AP242 PMI is read across real STEP models: the Specify PMI worker is built and tested against v0.5.1, while SolidCraft had no PMI support at the reviewed commit and PMI coverage through OCCT with build123d has not been benchmarked | Run Specify PMI and OCCT through build123d against NIST AP242 test files |
| 8 | How stable SolidCraft's face and feature references are across edits, on parts it built and on imported STEP | A fixture set of edits |
| 9 | Which models are good enough for each slot | The agent task suite |
| 10 | Real cost per verified part | Measure once phase 3 runs |
| 10a | How well current models design a whole product: single parts, assemblies, mechanisms | The [product task suite](19-product-development.md#evaluation), run with a real model. So far it has run with two stand-in agents only ([limits of proof](19-product-development.md#limits-of-proof)) |
| 11 | The fifth article shown in the archive screenshots (@ByteMohit) | Not confirmed. AgentForge's README links a write-up that may be it; that page was not opened. |
| 12 | Full contents of the Rownd5X data sheet in the archive | The PDF text extraction tool was not available here |
| 12a | Whether to return to CadQuery or port its features (assembly and sketch constraint solvers, script parameter discovery) into the harness. In force: build123d, pinned at 0.15.0, is the OCCT library the checks use (Mario, 2026-12-08). | Tracked in [issue 87](https://github.com/mariothapliyal/lightspeed-harness/issues/87); decide when a task needs one of those features |

## Needs review or specialist check

| # | Topic | Review path |
|---|---|---|
| 13 | LGPL duties for OCCT; whether any AGPL or GPL tool may be used as a separate process | In-house licence & compliance review (Mario + primary licence texts) |
| 14 | Workshop hazard analysis, guarding and health and safety duties | Safety professional |
| 15 | Customer data terms: ownership, deletion, training opt-in | In-house terms & NZ Privacy Act review (Mario) |
| 16 | Export or defence rules for certain parts | In-house export-control review against MFAT Strategic Goods List (Mario) |
| 17 | Liability when an agent-suggested design change causes a part to fail in use | In-house terms review and insurer |
| 18 | Product safety, electrical safety and standards duties for products of our own that are sold | Lawyer and a compliance professional |
| 19 | Whether a capture of a supplier's listing may be stored as private evidence of a price | Lawyer |

## Limits of this research

- Closed products were judged from screenshots and public pages only.
- Of the reviewed code, only camlib's tests were run. The rest was read.
- Vendor benchmark numbers were not reproduced.
- No real machine, controller, live model or customer agent was involved.
- The landscape reflects one archive collected at one point in time.
