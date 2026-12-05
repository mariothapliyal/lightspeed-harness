---
title: "Harness: open questions"
status: Current
last_updated_utc: "2026-12-05"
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
| 3d | The six [run ledger decisions](17-run-ledger.md#decisions-for-mario): first workflow, ad-hoc runs, logging refusals, who approves, retention, closing incomplete runs | Each has a default; none is built until the spec is approved |
| 3e | The twelve [product development decisions](19-product-development.md#decisions-for-mario): scope, customer access, first product, processes, suppliers, listing captures, who approves, top autonomy level, ordering, retention, electronics, build order | Each has a default, and steps 1 to 10, 3b and 11 are built on the defaults |
| 3f | Who may declare a tenant's first sourcing policy, which names the first approvers? ([limits of sourcing](19-product-development.md#limits-of-sourcing-and-cost)) | Today any staff actor may. After that only a current approver may declare a new policy. Fixer's recommendation: refuse a first policy whose approvers include its signer, unless a start-up flag allows it, so a single-person tenant can still start |
| 3g | Is a stored FieldCraft report taken as the engine's word, or must a named person accept it, or must the allowed engine hashes be pinned in a policy? ([limits of verification](19-product-development.md#limits-of-verification)) | Today it is recorded as written. A report with no known-answer case is refused |
| 3h | May a non-approver record a measured result (inspection or test) for a revision that has no finished build? | Today yes. The hub needs a named build of that revision and a stored file, not a finished build. Fixer's recommendation: require the named build to be finished, in the hub's check so replay agrees |
| 3i | Should the `production` gate run the `pilot` conditions again? ([limits of gates](19-product-development.md#limits-of-gates)) | Today no. A requirement that fails after the `pilot` pass does not block `production` |
| 3j | Should gate rules carry a version, so a later change to a rule cannot break replay of an older pass? | Today they carry none, so rules should not change once real data exists |
| 3k | Who may record a product task suite run? ([limits of autonomy](19-product-development.md#limits-of-autonomy)) | Today any staff actor, including the agent the suite measures. A later failing run with the same versions caps a class at D1, so whoever may record a run can lower a class. Fixer's recommendation: a declared runner identity that is neither the agent measured nor an approver, and until it exists require an approver |
| 3l | How are prices in currencies without 100 minor units, such as JPY, to be costed? | Today a rate is refused for any currency outside NZD, AUD, USD, EUR, GBP, CAD, SGD, CNY, HKD and CHF, and such an offer is left out of a cost with a reason that says no rate can be declared for it yet |
| 3m | Who may declare the design worker, and should a named person declare the allowed worker and its pinned version? ([limits of design submissions](19-product-development.md#limits-of-design-submissions)) | Today whoever starts `lsh` with a declaration chooses it. Each submission records its name and its version, which includes a digest of the pinned and named files |
| 3n | Should the product task suite's held-back checks measure the brief's size and holes, and should the judge record the offer price instead of the agent? ([limits of proof](19-product-development.md#limits-of-proof)) | Today neither. Any single shape passes the plate task, and the agent records its own offer price |
| 3o | Should the hub keep a history of the substitutions on a build line? | Today only the current one. Earlier ones survive in the log |
| 3p | Should a fractional JSON number be refused everywhere, with fractions accepted as strings only? | Today only a fractional number with more than 15 significant digits is refused, and the guard has a gap: `2.5000000000000001` as a number is read as 2.5 and accepted, while the same text as a string is refused |
| 3r | Should a worker's recorded version include its library version, for example the build123d version? | Today it covers the pinned files, the program unless it is a system program, and the files named by full path. It does not cover a system interpreter or the libraries a program loads |
| 3s | Should the Mac app use the macOS short name as the actor even when the hub would refuse it, or suggest a corrected name? | Today it suggests a corrected name, shown in Settings |
| 3t | Should a long `lsh` call in the Mac app end with a cancel button or a fixed timeout? | Today neither; the app sets no timeout and a call runs until it finishes |
| 3u | Should the Drawing sheet and Workstation shells of the Mac app have a Settings button? ([limits of the Mac app](19-product-development.md#limits-of-the-mac-app)) | Today Settings opens only from the app menu and the keyboard shortcut. Fixer's recommendation: a Settings icon beside the tenant label in each bar |
| 3v | Should the status and accent colours used as small label text be changed so each passes 4.5:1 contrast? | Today the test requires 3:1 for them, and four measured below 4.5:1 as small text. Fixer's recommendation: darken the light-theme warnings, lift Workstation's critical and accent, and raise the test minimum to 4.5:1 |
| 3x | Should a revision made only of bought, external or sub-assembly lines be able to pass `prototype`, and should a placed part whose geometry is not STEP have a way to be accepted? ([limits of gates](19-product-development.md#limits-of-gates)) | Today neither. Nothing is placed in the first case, so nothing may be accepted, and the second must be exported again as STEP. An agent at D3 cannot take a product with a bought line through `prototype` without a named person's two acceptances |
| 3y | How should a line that is part designed item and part substitute be recorded? ([limits of builds](19-product-development.md#limits-of-builds)) | Today it cannot be: a substitution replaces the whole line |
| 3z | Should two interfaces that describe one row of screws count the screws once? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today the fastener check adds the hole pairs of every interface that names the screw line, so the screw count is doubled |
| 3aa | Should a part that leaves a STEP file and returns get its old designator back? ([limits of assembly](19-product-development.md#limits-of-assembly)) | Today it gets a new one, and an interface that names the old designator stays uncertain until it is defined again |

## Needs evidence

| # | Unknown | How to find out |
|---|---|---|
| 4 | The ToolDance X1's G-code dialect, tool-centre-point behaviour in G-code, tilted-work-plane support, network access, probing and status output. See [public controller claims](15-multi-axis-engine.md#tooldance-x1-public-claims-development-preview-not-verified). | Maker's documentation, then the machine itself |
| 5 | The X1's 5-axis kit axis names, trunnion design, pivot values and rotary limits. The [updated 4-axis kit](15-multi-axis-engine.md#tooldance-x1-4-axis-kit) has stated torque, work sizes and maximum load. | Maker's documentation, then measurement on the machine |
| 5a | The X1's rotary sign convention, linear and rotary rates and accelerations, pole warning cone, travel margins and rotary centre height; whether the updated 4-axis kit's 6 N·m is holding or drive torque. | Maker's documentation, then qualification on the machine |
| 6 | Which stock representation is accurate and fast enough for tilted tools | A measured comparison on fixed jobs |
| 7 | Whether CadQuery or build123d reads AP242 PMI well enough | Run both on NIST test files |
| 8 | How stable feature references are across edits in OCCT | A fixture set of edits |
| 9 | Which models are good enough for each slot | The agent task suite |
| 10 | Real cost per verified part | Measure once phase 3 runs |
| 10a | How well current models design a whole product: single parts, assemblies, mechanisms | The [product task suite](19-product-development.md#evaluation), run with a real model. So far it has run with two stand-in agents only ([limits of proof](19-product-development.md#limits-of-proof)) |
| 11 | The fifth article shown in the archive screenshots (@ByteMohit) | Not confirmed. AgentForge's README links a write-up that may be it; that page was not opened. |
| 12 | Full contents of the Rownd5X data sheet in the archive | The PDF text extraction tool was not available here |

## Needs outside advice

| # | Topic | Adviser |
|---|---|---|
| 13 | LGPL duties for OCCT; whether any AGPL or GPL tool may be used as a separate process | Lawyer |
| 14 | Workshop hazard analysis, guarding and health and safety duties | Safety professional |
| 15 | Customer data terms: ownership, deletion, training opt-in | Lawyer |
| 16 | Export or defence rules for certain parts | Lawyer |
| 17 | Liability when an agent-suggested design change causes a part to fail in use | Lawyer and insurer |
| 18 | Product safety, electrical safety and standards duties for products of our own that are sold | Lawyer and a compliance professional |
| 19 | Whether a capture of a supplier's listing may be stored as private evidence of a price | Lawyer |

## Limits of this research

- Closed products were judged from screenshots and public pages only.
- Of the reviewed code, only camlib's tests were run. The rest was read.
- Vendor benchmark numbers were not reproduced.
- No real machine, controller, live model or customer agent was involved.
- The landscape reflects one archive collected at one point in time.
