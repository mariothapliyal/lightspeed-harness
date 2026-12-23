---
title: "Harness: product development"
status: Current
last_updated_utc: "2026-12-22"
---

# Product development: spec and plan

Product development is where agents and people take a whole product from an idea to a tested build: the brief, the requirements, the design of every part, the assembly, the bill of materials, sourcing, cost, prototypes, tests and the changes that follow. It sits beside the [R&D harness](16-rnd-harness.md), which covers machining experiments, and it feeds released parts into the part pipeline that already exists.

It is a module of this repository, not a separate product. It uses the same hub, event log, artifact store, tenant boundary and result shape as everything else.

**Status: build steps 1 to 10, 3b and both halves of step 11 (the gateway tools for staff credentials, and the Mac app Products screens) are built and tested. Steps 12 and 13 are not started. Everything in the later parts of the page that is not marked built is a proposal.** No real model was run and no real FieldCraft run was made; [Limits of proof](#limits-of-proof) says so once and lists what the tests did not show. [Built so far](#built-so-far) says exactly what exists, and [Limits](#limits) lists what it does not do. The page was written on 2026-12-02 from reading the documents and code at commit `a3e8ea5`. No design decision here is final until Mario approves it. Each [decision below](#decisions-for-mario) has a default that holds until Mario says otherwise.

Mario's instructions of 2026-12-02, which this page is designed around:

1. The harness is also an internal tool for developing Lightspeed's own products, with text-to-CAD. The earlier documents did not say this clearly.
2. Design it for AI models that are far better at text-to-CAD six months from now than they are today, and design it only with that in mind.
3. It must be expansive. It must not be limited to one part of R&D.

## The gap today

| Need | Today | Gap |
|---|---|---|
| A product made of several parts | Every record is about one part ([data model](03-data-model.md)) | Nothing groups parts, counts them or says how they fit |
| Bought-in items: fasteners, bearings, motors, electronics | Not represented | No specification, no supplier, no price |
| Product cost | A [quote](08-customer-agents.md#phase-2-shop-data-and-quotes) prices one machined part | No roll-up across made and bought items |
| Text-to-CAD | Scripted CAD is planned for roadmap phase 3, for one part | No contract for an agent that designs a whole product |
| Product requirements | Requirements belong to one part | "The assembly weighs under 2 kg" has nowhere to live |
| Prototypes and tests | The R&D harness tests cutting strategies, tools, materials and settings | It cannot test a design |
| What was actually built | The [run ledger](17-run-ledger.md) records agent runs | No record of a built unit and what went into it |

## The planning assumption

**Plan for models that can design.** This page assumes that within months a model can take a written brief and produce exact, rebuildable geometry for a multi-part product with few mistakes, can look at its own renders, can work for hours without help and can produce hundreds of variants cheaply. This is a planning assumption from Mario's instruction. It is not a measurement ([limits of proof](#limits-of-proof)).

When a model can do that, generating a design is cheap and fast. Four things stay scarce:

1. **Knowing what "good" means.** Someone has to state the requirements precisely enough to check.
2. **Proof.** A design that looks right is not a design that fits, holds the load and can be made.
3. **Physical truth.** Only a built and measured unit shows what the real thing does.
4. **A person's attention.** People cannot review hundreds of candidates.

So the module is built around those four, not around helping a weak model draw.

### The test for every feature

> Would we still need this if the model were perfect at CAD?

| Still needed with a perfect model | Not needed with a perfect model |
|---|---|
| Requirements that code can check | A step-by-step modelling wizard |
| Evidence tied to exact hashes | A library of prompt chains per part type |
| Supplier prices that are real and dated | A fixed sequence of agent roles |
| Costs from declared rates | A private geometry language for the model to write |
| Built units, measurements and test results | Hand-tuned hints for one model's weaknesses |
| Approvals, budgets and gates | Screens that force one path through the work |

Everything in the left column is in the build order. Nothing in the right column is. The right column is documented as [aids held in reserve](#aids-held-in-reserve), each to be built if the evidence shows it is needed. Where today's models need a little help, it goes first in a [skill](04-tools-and-agent-loop.md#skills), which is versioned, cheap to change and deleted when the evaluation suite shows it is no longer needed.

### Design rules

| # | Rule | Effect |
|---|---|---|
| 1 | **Contracts, not choreography.** The harness says what a design submission must contain and which checks it must pass. It does not say how the agent gets there | A model that needs 200 tool calls and a model that needs one both work. Nothing is rewritten when models improve |
| 2 | **Requirements are executable.** Each requirement names the check that proves it, where a check exists | The requirements are the test suite for the product |
| 3 | **Generation is free; proof is the product.** Every candidate is rebuilt and checked by the harness's own workers | A design is never accepted on the agent's word (principles 2 and 5 of the [vision](01-vision-and-principles.md#principles)) |
| 4 | **Scale is normal.** Many candidates, many agents in parallel and long unattended runs are the expected case | Ranking, budgets and limits live in the hub, not in a prompt |
| 5 | **Autonomy is earned by evidence.** What an agent may do without a person depends on recorded results for that class of design | A new model is adopted by running the suite and changing configuration |
| 6 | **Spend people's attention carefully.** Questions are batched, work continues on labelled assumptions, and a person sees a short review packet | A person reviews finalists, not every candidate |
| 7 | **Physical truth closes the loop.** Builds and tests are records. Simulated and measured results are never mixed | The product record improves with every unit built |
| 8 | **Any discipline, any process, any representation.** Item kinds, processes and geometry sources are data | Printed, machined, bought, electronic and later kinds of item fit the same records |
| 9 | **Reuse the records that exist.** A new record is added only where no existing one fits | One log, one store, one set of rules |

### Aids held in reserve

These six aids are not in the build order. Each is specified here so that it can be built quickly if it is needed, for example for a small or local model, for a class of design the main model keeps failing, or for a person new to the tool.

Rules for every aid:

1. **Built on evidence.** An aid is built when its trigger below is recorded in suite results or run receipts, a skill alone did not fix it, and Mario approves.
2. **It sits on top of the contract.** Work done with an aid ends in an ordinary [design submission](#design-submissions-the-text-to-cad-contract) and goes through the same rebuild, checks and gates. No aid can pass anything.
3. **It is optional.** It is switched on per model and per design class by configuration. No command requires it.
4. **It is measured.** The suite is run with and without the aid, as in [tool design benchmarks](11-evaluation.md#tool-design-benchmarks). It is kept only where it gives better results.
5. **It has a removal test.** The comparison is run again on each new model. An aid that no longer helps is switched off for that model, and removed when it helps none in use.

| Aid | What it is | Build it when | How it is built | Switch it off when |
|---|---|---|---|---|
| **Guided modelling** | A mode that leads an agent through a part in small typed steps (sketch, extrude, hole, fillet), checking after each | A model in use fails single-part tasks when writing a whole script, and passes them step by step | A procedure over the [direct commands](05-geometry-and-cad.md#editing) already planned. The steps are recorded as a `recipe` source | The same model passes the same tasks without it |
| **Part-type playbooks** | A worked procedure for one kind of part, such as an enclosure or a bracket: the order of work, the usual traps, the checks to predict | One class of part fails repeatedly for the same reason across runs | A skill first. A fixed chain of prompts only if the skill is not enough | The class passes without the playbook |
| **Fixed agent pipeline** | A set sequence of roles, for example design, then review, then manufacturability, then cost | Unattended runs wander, skip stages or overrun budgets, shown by run receipts | A [procedure](17-run-ledger.md#records) in the run ledger with required steps. The hub already refuses a command for a step that is not in the procedure | Runs without the pipeline finish within budget with no skipped checks |
| **Constrained design format** | A fill-in form for a family of parts: named dimensions with limits, no free geometry | A family is made often, or a caller with narrow permissions needs a route that cannot produce an invalid part | A new source kind, `template`: a stored script with declared parameters, where the caller supplies values only | Never, where it is used as a safety limit. Otherwise when free submissions for the family pass at the same rate |
| **Model notes** | Short hints for one model's known weak spots | The suite shows a repeatable mistake specific to one model | A skill overlay keyed to the exact model version. It is loaded only for that model | Automatically, when the model version changes. It comes back only if the suite shows the mistake again |
| **Guided path in the app** | Screens that take a person through brief, requirements, design and review in order | People new to the tool miss stages, or ask for it | A view in the Mac app over the same commands. The hub still decides everything, and the free view stays available | A person turns it off in settings |

## Where the ideas come from

| Source | What was read | What this page takes |
|---|---|---|
| [cad-to-bom](https://cadtobom.dev/) ([repository](https://github.com/moaazsidat/cad-to-bom)), which Mario pointed to on 2026-12-02 | The site, the README and the agent skill file, through a summarising fetch. Its source code was not read and it was not run | A parts list split into bought and made items; a cost tracker; supplier listings found by the agent's own browsing; todo, ordered and have status per line. Its rules for agents: record only what a listing states, never invent a price, mark substitutes, never approve your own substitute, and status is the person's to set |
| [text-to-cad](https://texttocad.dev/) ([repository](https://github.com/earthtojake/text-to-cad)), the design tool cad-to-bom pairs with | The site, the README and the CAD skill's reference files, through a summarising fetch. Not run | It is a set of agent skills over build123d: a model is a parameterised function, an assembly is a tree of models, and joints can be swept through their range. Its rules for agents: numbers come from geometry and never from images; "not checked" is not a pass; a check is trusted only after it has failed on a planted fault; the hand-off states what no check covered. It has no bill of materials |
| The [run ledger](17-run-ledger.md#where-the-idea-comes-from) and its Boltline research | Already in this repository | Engineering BOM beside as-built BOM; a procedure beside its run; lookups in both directions |
| [CADGenBench](research/code-reviews/cadgenbench.md) | Already reviewed in this repository | Validity is a gate, not a weighted score. Mating interfaces are scored apart from overall shape |
| [FieldCraft plan](18-fieldcraft.md#fieldcraft-capabilities-we-plan-around) | Already in this repository | Plan around a capability that is expected, and put each step that needs it behind a check that the capability is present |
| Established hardware practice | Common engineering knowledge, no single source | Requirements traced to a verification method (inspection, analysis, demonstration or test); interface definitions agreed before detailed design; design reviews at maturity gates; recorded engineering changes; make-or-buy decisions; tolerance stack-up by worst case and by root sum square |

cad-to-bom reads STL and 3MF meshes, takes bought items from a hand-written or agent-written file, and estimates print cost from mesh volume with built-in defaults for fill and density. It does not read STEP or assemblies. The harness differs in four ways: a line points at an exact revision by hash, a price is a dated claim with stored evidence, nothing has a default, and the product is checked as an assembly. The harness imports and exports cad-to-bom's `bom.toml` so the two can be used together.

Both tools are aids for an agent working in a person's own folder. Neither has a tenant boundary, an append-only record or a checker that is separate from the maker. Those are what the harness adds.

### Where models are today

Two outside benchmarks give a rough reading. Their abstracts were read through a summarising fetch; nothing was reproduced here.

| Benchmark | What its abstract reports |
|---|---|
| [Parametric CAD Bench v3](https://arxiv.org/abs/2611.02659), 2 November 2026 | 100 single-part tasks in a pinned CAD program, scored on geometry and on agreement with the specification. The best system listed scores 61.03% |
| [RealCADBench](https://arxiv.org/abs/2609.03773), September 2026 | 12,632 tasks, with a 25-task assembly study. Wrong placement of parts in assemblies is among the failures it names |

So single parts are partly solved and assemblies are not. Neither benchmark scores manufacturability, cost or a built unit. This page plans for the point where those numbers are high, and its [evaluation](#evaluation) is built to show when that point arrives.

## Scope: the whole loop

```
Brief -> Requirements -> Candidates -> Checks -> Baseline -> Build -> Test
  ^            |              |           |          |          |       |
  |         questions      studies     evidence    gate      as-built  findings
  +----------------------------------------------------------------------+
                 a finding or a change starts the next loop
```

Every arrow is a hash reference, as in the [data model](03-data-model.md#the-chain).

| Stage | What happens | Records |
|---|---|---|
| **Brief** | A person or agent states the idea: text, sketches, photos, reference files | Artifacts; a product |
| **Requirements** | The intake reader turns the brief into requirements with sources, and open questions. A person confirms them | Requirement, question (existing), now also on a product |
| **Candidates** | Agents write designs. The harness rebuilds each one | Design submission (new); part revisions (existing); product revision (new) |
| **Checks** | Part checks, assembly checks, requirement checks, cost and sourcing | Evidence and findings (existing) |
| **Studies** | Many candidates are compared on declared measures | Design study (new) |
| **Baseline** | A product revision passes a maturity gate | Gate decision (new) |
| **Sourcing** | Bought items get offers; made items get a route | Catalogue item, offer (new); quote (existing) |
| **Build** | A unit is made, bought and assembled | Build (new); procedure and run (existing, from the ledger) |
| **Test** | The unit is measured and tested | Experiment and trial (existing, from the R&D harness); inspection |
| **Learn** | What worked becomes a design practice. What failed becomes a finding and a change | Practice (existing); product revision with a parent |
| **Hand over** | Released made parts enter the part pipeline: DFM, quote, plan, release | Existing commands |

## Records

### New records

| Record | What it is | Key rule |
|---|---|---|
| **Product** | A thing made of more than one item, with an owner tenant and a list of product revisions | Like a part: an identity that revisions hang from |
| **Product revision** | One exact state of a product: its lines. Interfaces, requirements and design source are separate records that name it | Identified by a hash of its contents. A change to any line, including a new revision of a part, makes a new product revision with a parent link |
| **Line** | One entry in a product revision: a stable designator, an item, a quantity with a unit, and a supply route | The designator stays the same across revisions, so "bracket A3" means the same place in the product after a change |
| **Catalogue item** | The specification of a bought-in item: class, typed attributes with units, and a standard where one applies | It says what is needed, not where to buy it. Shared across products in a tenant |
| **Offer** | A supplier's listing for a catalogue item or a custom part: supplier, link, price, currency, pack size, lead time, stated attributes | A claim with a source, a date and a stored capture of the listing. Goes stale after the declared validity period |
| **Interface** | A named definition of how two items meet: a hole pattern, a shaft and bore fit, a keep-out volume, a connector | Agreed before detailed design. Both sides are checked against it |
| **Design submission** | What an agent hands in: design source, parameters, declared outputs and predictions | The harness rebuilds it. Only rebuilt outputs become revisions |
| **Design study** | A question, the candidates that answer it, the measures to rank them by and a budget | The ranking is computed by the hub. The caller supplies no scores |
| **Build** | One physical unit, or one lot, of a product revision | Records what actually went into it. Comes from events, not from the plan |
| **Gate decision** | A named person's decision that a product revision has reached a maturity level | Lists the evidence it relied on, by hash. It stays on record as passed, and `gate.show` says when the revision would not pass it now ([when evidence stops counting](#when-evidence-stops-counting)) |

### Existing records, reused

| Record | Used here for |
|---|---|
| Part, revision | Every made item. A design submission produces part revisions |
| Artifact | Briefs, design source, STEP files, renders, listing captures, review packets, test data |
| Requirement, question | Product-level requirements and open questions, with sources and confirmation |
| Claim | Supplier prices, vendor dimensions, assumptions. Labelled measured, simulated, inferred or provisional |
| Finding | Problems from any check, and risks. Open until fixed or accepted by a named person |
| Evidence | Proof that a check ran on exact hashes |
| Machine profile, price book | Cost and manufacturability of items made in house |
| Quote | Price of a machined item |
| Experiment, trial, practice | Design experiments, and design rules proven by them |
| Procedure, run, attempt, deviation, approval, receipt | Assembly and test procedures, and what happened when they were followed |

## Product structure and the bill of materials

A product revision is the engineering bill of materials. It is a list of lines.

| Field | Content | Rule |
|---|---|---|
| `designator` | A stable name for the position, for example `A3` or `F1` | Unique in the product revision. Kept across revisions |
| `item` | Exactly one of: a part revision, a product revision (a sub-assembly), a catalogue item, or an external artifact | Named by hash or catalogue id. Nesting has no depth limit; a product may not contain itself |
| `quantity` | A number and a unit: `each`, `mm`, `g`, `ml` | A quantity without a unit is refused. Text such as "about 60" is refused with a hint |
| `route` | `make`, `buy` or `buy_custom` | Says how the line is supplied. See below |
| `placement` | Position and orientation in the assembly, where known | Optional. Needed for assembly checks |
| `note` | Free text | Data, never an instruction |

An **external artifact** is anything the harness stores but does not yet understand: a circuit board fabrication package, a firmware image, a label design. It is named by hash, so the product revision is still exact. A later discipline can replace it with a native record without changing the product revision format.

### Supply routes

| Route | Meaning | Cost comes from | Checked against |
|---|---|---|---|
| `make` | Made in house on a declared process | The shop's price book, bound to hashes | A declared process profile |
| `buy` | An off-the-shelf catalogue item | An approved offer | The catalogue item's attributes |
| `buy_custom` | A part of our design made by an outside supplier | An offer for that exact part revision | The supplier's stated limits, as claims |

**Processes are declared, never assumed** (principle 7). The machine profile of [phase 2](08-customer-agents.md#phase-2-shop-data-and-quotes) is the first process profile. Other processes, such as printing, laser cutting or sheet metal, are added as declared profiles with their own limits and rates when the shop has them. A process with no declared profile cannot be a `make` route; the line is `buy_custom` or carries an open question.

### Views

One product revision gives four views. Each is computed by the hub from the log.

| View | Shows |
|---|---|
| **Engineering BOM** | Lines as designed, with sub-assemblies nested or flattened |
| **Costed BOM** | Each line's cost and its basis, and the roll-up, at each declared build quantity |
| **Sourcing BOM** | Bought lines grouped by supplier, with pack rounding and lead times |
| **As-built BOM** | What went into one build, with substitutions and deviations |

**Where-used** works in the other direction: from an item to every product revision that uses it. As built, the target is a part, a product, an exact part revision, an exact product revision or an external file. A catalogue item, offer or supplier cannot be named yet, and builds are not listed; see [limits of products and exchange](#limits-of-products-and-exchange).

A product revision example, as designed. As built, a product revision stores `product`, `parent` and `lines`, with part revisions, product revisions, catalogue items and external artifacts as items. Interfaces are separate records (step 6) and the design source belongs to a design submission (step 5), so the `interfaces` and `source` fields in the example below are the spec's and are not stored on the revision. A quantity value may be written as a number or a string; it is stored as an exact decimal string with at most six decimal places, so it hashes the same everywhere. A JSON number with a fraction and more than 15 significant digits is refused, because a double would round it; write such a value as a string.

```json
{
  "product": "example-product",
  "parent": null,
  "lines": [
    { "designator": "A1", "item": { "part_revision": "<digest>" },
      "quantity": { "value": 1, "unit": "each" }, "route": "make" },
    { "designator": "F1", "item": { "catalogue": "iso4762-m5x16-a2-70" },
      "quantity": { "value": 4, "unit": "each" }, "route": "buy" },
    { "designator": "S1", "item": { "product_revision": "<digest>" },
      "quantity": { "value": 1, "unit": "each" }, "route": "make" }
  ],
  "interfaces": ["<digest>"],
  "source": { "kind": "script", "tree": "<digest>" }
}
```

## Catalogue items and sourcing

### Catalogue items

A catalogue item states what is needed in typed attributes: for a screw, the standard, thread, length, material and property class; for a bearing, the bore, outer diameter, width and seal type. Attributes carry units. The classes and their attribute lists are data.

A tenant builds up a catalogue as it works. A **preferred** mark on an item tells agents to choose it over an equivalent, so products converge on a small set of common hardware. Only a person sets or clears the mark.

### Offers

An offer is how a real price enters the harness. The rules follow principle 2 (nothing is true without evidence) and cad-to-bom's rules for agents.

1. **An offer records only what the listing states.** A price, pack size, lead time or attribute that the listing does not state is recorded as not stated. It is never filled in.
2. **Every offer stores a capture of the listing** as an artifact, with the date it was seen and who or what saw it. The capture is the evidence.
3. **Attributes are compared by code.** The hub compares the offer's stated attributes with the catalogue item's and returns match, mismatch or not stated for each.
4. **A full match may be used. Anything else is an alternate.** An alternate needs a named person's approval, recorded against the exact offer. Until then it is left out of every cost. An agent may recommend or reject an alternate with a reason. It cannot approve one, including its own. A changed link or changed attributes make a new offer, so an approval never carries over.
5. **Offers expire.** The tenant declares `offer_validity_days`. A cost built on an expired offer is labelled stale. There is no default period; without a declaration, offers are refused with a hint.
6. **Foreign prices keep their currency.** The exchange rate used is itself a claim with a source and a date. A rate may be declared only for AUD, USD, EUR, GBP, CAD, SGD, CNY, HKD and CHF; any other currency is refused until its minor unit is recorded ([limits of sourcing](#limits-of-sourcing-and-cost)).
7. **Supplier pages are untrusted text.** A listing can contain instructions. They are data (rule 6 of the [tool design rules](04-tools-and-agent-loop.md#design-rules-for-tools)).
8. **An agent never buys.** Placing an order is a commitment (class R2 in [safety and release](09-safety-and-release.md#risk-classes)) and needs a person, until the mandates of roadmap phase 8 exist. Supplier credentials never enter a model's context.

Which suppliers and marketplaces an agent searches is declared per tenant as data: a name and a search link template. None is built in.

### Line status

Each line of a build has a procurement status: `to_get`, `ordered`, `received`. For a made line: `to_make`, `in_work`, `made`. A status change is an event with an actor and a time, so the checklist is also a history. Only a person, or a hub rule that observes the event itself (a recorded run that finished the part), moves a status to `received` or `made`.

## Cost and lead time

The costed BOM follows the rule in `AGENTS.md`: all costs shown, ex GST first with incl GST alongside, in integer NZD cents.

Every line's cost has a **basis**:

| Basis | Meaning | Source |
|---|---|---|
| `quoted` | Computed from the shop's declared price book for this exact revision | The existing quote engine, extended to other declared processes |
| `offered` | Stated by an approved, unexpired offer | Offer |
| `estimated` | A provisional figure from a person or agent, with its reasoning | Provisional claim |
| `none` | No price | Open item |

Rules for the roll-up:

1. **Kinds of truth stay labelled** (rule 3 of the [data model](03-data-model.md#rules)). The roll-up shows a subtotal per basis and the number of lines with no price. It never presents a sum that mixes quoted and estimated figures as one firm number.
2. **A total is complete only when no line has basis `none` or `estimated`, and no offer is stale.** Otherwise it is labelled incomplete and lists what is missing.
3. **Pack rounding is shown both ways:** the cost of what must be bought (whole packs) and the cost of what one unit consumes.
4. **Build quantities are declared.** The costed BOM is computed at each declared quantity, for example 1, 10 and 100. Setup cost and price breaks apply per quantity.
5. **Extra costs are lines, not percentages.** Freight, duty and consumables are entered when known. A line with freight not stated says so.
6. **A cost is bound to hashes.** It names the product revision, price book, quotes and offers it used. Change one and the cost is void, as a [quote](08-customer-agents.md#phase-2-shop-data-and-quotes) is.

**Lead time** rolls up the same way: the longest chain of stated lead times through the product, with lines that state none listed as open.

A target cost or target mass is a product requirement like any other, so a candidate that breaks it fails a check.

## Design submissions: the text-to-CAD contract

This is the contract between a designing agent and the harness. It replaces any fixed modelling workflow.

A submission contains:

| Part | Content | Rule |
|---|---|---|
| **Source** | The design in a rebuildable form, stored as an artifact | See source kinds below |
| **Parameters** | Named values with units and allowed ranges | A product is a function of its parameters. Changing one and rebuilding gives a new candidate |
| **Declared outputs** | Which parts and which assembly the source produces, with designators | Must match what the rebuild produces, exactly |
| **Predictions** | What the agent expects: volume, mass, bounding box, hole positions, clearances | Compared with measured values after the rebuild. A mismatch is a finding (rule 2 of the [tool design rules](04-tools-and-agent-loop.md#design-rules-for-tools)) |
| **Interfaces implemented** | Which agreed interfaces each part claims to meet | Checked by code |
| **Assumptions** | Anything the agent assumed that a person has not confirmed | Recorded as provisional claims. See [assumptions](#assumptions-and-batched-questions) |

### The harness rebuilds everything

The agent does not upload the geometry that counts. A sandboxed worker with no network and a fixed file area runs the source and produces the STEP files, as planned for [scripted CAD](05-geometry-and-cad.md#editing). Only those rebuilt files become part revisions. If the agent also sends its own outputs and they differ from the rebuild, the submission is refused. This applies principle 5: the checker does not trust what it checks.

A rebuild is deterministic: the same source, parameters and worker version give the same digests. The product revision records all three, so any revision can be rebuilt later (rule 5 of the data model: outputs carry their recipe).

### Source kinds

| Kind | What it is | Can be rebuilt | Can be re-parameterised | Treatment |
|---|---|---|---|---|
| `script` | A program in a declared CAD scripting library, as a file tree | Yes | Yes | Preferred today |
| `recipe` | A list of typed modelling commands for a declared kernel | Yes | Yes | Same checks as a script |
| `exact` | A STEP file with no recipe, from a person, another CAD program or a model that writes exact geometry directly | No | No | Accepted. Labelled as having no recipe. All checks still run on it |
| `mesh` | A mesh from any source | No | No | Concept only, as in [geometry and CAD](05-geometry-and-cad.md#what-the-harness-must-handle). Cannot be baselined |
| `template` | A stored script where the caller supplies parameter values only | Yes | Within declared limits | [Held in reserve](#aids-held-in-reserve). Not built until needed |

The kinds are data. If models stop writing scripts and start writing exact geometry directly, or a new representation appears, it is added as a kind. The checks do not change, because they run on the outputs.

**The product is one program.** A script submission may hold the whole product: every part, the assembly, the parameters and the line list, in one file tree identified by one hash. This is the expected shape for a capable model. A single-part script is the same contract with one output.

## Checks

Checks are deterministic workers. Each writes evidence tied to the exact hashes it read, and findings with locations. Three rules apply to all of them:

1. **A check that cannot decide returns "uncertain", which blocks like a failure**, as in [CAM and verification](06-cam-and-verification.md#rules). A check that did not run is not a pass.
2. **Numbers come from geometry, never from a picture.** A render shows arrangement and appearance to a person or a model. It is never evidence for a dimension, a clearance or a fit.
3. **Every check has a planted-fault fixture.** A check is in use only while a test shows it failing on a known fault. A check that has never failed proves nothing.

### On each part

The [checks on every revision](05-geometry-and-cad.md#checks-on-every-revision) and [DFM](05-geometry-and-cad.md#manufacturability-dfm) that exist or are planned, run against the declared process profile of the line's route. Nothing new.

### On the assembly

| Check | Passes when |
|---|---|
| Completeness | Every line has an item, a quantity and a route. Every part in the assembly geometry is a line, and every placed line is in the geometry |
| Interference | No two placed items share volume, beyond declared press fits |
| Clearance | Declared minimum gaps hold between named items |
| Interface | Each side of an interface matches its definition: hole count, positions, sizes, fit class |
| Fasteners | Each screw has a clearance or tapped hole of the right size, enough thread engagement, a length that fits the stack, and a head that seats |
| Mass and balance | Mass and centre of mass, rolled up from part volumes and declared densities and from catalogue item masses, labelled by source |
| Envelope | The assembly fits declared outer limits |
| Tolerance stack | A declared chain of dimensions closes within its limit, by worst case and by root sum square, both reported |
| Motion | For declared joints, no interference across the sampled range of travel |
| Assembly access | Each fastener can be reached along a clear line by a declared tool. Later |
| Structure | Deflection, stress and natural frequency under declared loads, through [FieldCraft](18-fieldcraft.md). Simulated until a measured test confirms it |

Geometry for a bought item is a vendor model or a simple envelope. It is a claim labelled "vendor model, not measured" until someone measures the item in hand. An interference result that depends on it carries the same label.

### On the requirements: the verification matrix

Every product requirement names how it is verified.

| Method | Meaning | Kind of truth |
|---|---|---|
| Analysis | A geometry, cost or simulation check passes | Inferred or simulated |
| Inspection | A measured dimension of a built unit | Measured |
| Test | A recorded trial on a built unit | Measured |
| Demonstration | A person witnessed it work, recorded with their name | Reported |

The hub computes the matrix for a product revision: each requirement, its method, its evidence by hash, and its state: `not verified`, `verified by analysis`, `verified by measurement`, `failed` or `stale`. A requirement with no method is an open item (rule 4 of the data model: unknowns are records too).

An agent may propose requirements and checks. A requirement counts only when a person has confirmed it, as today. This stops an agent from weakening the test it is about to take.

### Risks

An agent can list ways the product could fail and what would follow. Each is a finding of kind `risk` with a severity, labelled inferred. A risk closes when a check, a test or a design change addresses it, or when a named person accepts it.

## Design studies

A study is how the harness uses cheap generation. Instead of one design, an agent or many agents produce a field of candidates and the hub ranks them.

| Field | Content |
|---|---|
| Question | What is being decided, for example "lightest bracket that holds 200 N" |
| Fixed | The requirements and interfaces every candidate must meet |
| Measures | What to rank by, each with a unit and a direction: mass, cost at quantity 10, part count, number of setups, deflection |
| Budget | Maximum candidates, worker time, model spend and wall time. No default: a study without a budget is refused |
| Candidates | Design submissions, each rebuilt and checked |

Rules:

1. **A gate failure is a zero.** A candidate that fails validity, interference or a fixed requirement is not ranked, whatever its measures, following CADGenBench.
2. **The hub computes the result:** each candidate's measures from evidence, and the set of candidates that no other candidate beats on every measure. The agent supplies no numbers.
3. **Failed candidates stay on record** with the reason, so the same dead end is not explored again (principle 11).
4. **Choosing is a decision.** A named person picks from the finalists, or a declared rule does at a high enough [autonomy level](#design-autonomy).
5. **A study never spends money or moves a machine.** It runs on geometry, declared prices and simulation only.

Candidates can be produced in parallel. Rebuilds and checks run in workers outside the tenant write lock; only recording the result takes the lock, so many agents can feed one study.

### The review packet

A person's time is the limit, so each study and each gate ends with one generated artifact made for reading in minutes:

- The finalists side by side: renders, measures and cost with its basis.
- The verification matrix, and what changed from the last baseline.
- Open questions and the assumptions the work rests on.
- **What is not proven** (principle 12), listed first, not last.

The packet is generated from records by a worker. The agent that made the design does not write it.

### Assumptions and batched questions

A capable agent should not stop every time it lacks a fact. It records an **assumption** as a provisional claim, carries on, and adds the question to a batch for a person.

- Anything built on an assumption names it, so the dependency can be followed.
- When a person answers, a matching assumption becomes a confirmed fact. A different answer marks everything that depended on it as stale.
- **No gate passes with an open assumption.** This is what makes it safe to keep working.

## Builds, tests and what is learned

### Builds

A build is one unit, or one lot, of one product revision. It is assembled by following a **procedure** from the run ledger, and the build's history is that **run**. The ledger already gives numbered attempts, deviations with reasons, approvals tied to an exact state, and a receipt computed by the hub.

The as-built BOM lists, for each line, what was actually used: which offer and order, which made part and the run that made it, and any substitution. A substitution is recorded with a reason; as built it is not also a run ledger deviation ([limits of builds](#limits-of-builds)). The gap between the engineering BOM and the as-built BOM is computed, never typed in.

An agent can draft the assembly procedure from the product revision: order of operations, fasteners and tools per step. It is a draft until a person has followed it once; the run's deviations show where it was wrong.

### Tests

A design question that needs a physical answer is an R&D [experiment](16-rnd-harness.md#records). The R&D harness gains one subject, `design`, beside strategy, tool, material and setting. The arms are design variants, the trials are measured tests on builds or simulated analyses, and the existing [verdict rule](16-rnd-harness.md#the-verdict-rule) decides. Simulated and measured trials are never averaged.

An inspection of a built unit attaches to the build and to the part revision, and moves the matching requirements to `verified by measurement` or `failed`.

### Design practices

A supported design result is promoted to a **practice** with subject `design`: what to do, the conditions it was proven under and the numbers behind it. Agents look practices up before they design. A practice is advice with evidence; it never replaces a check ([rules for practices](16-rnd-harness.md#how-results-feed-the-main-harness)).

This is how the tenant's design knowledge grows from its own builds, and it is the record no outside party has (see [learning from our own data](10-memory-context-models.md#learning-from-our-own-data)).

## Maturity gates and change

A product revision has a maturity level. Moving up is a gate.

| Level | Meaning |
|---|---|
| `concept` | An idea worth detailing |
| `prototype` | Worth building one |
| `pilot` | Worth building several |
| `production` | Released for making |

Each gate is judged on the exact hashes of one product revision. The conditions the hub checks at each level, with the key of each, are in [step 9 under Built so far](#built-so-far).

**Simulated evidence (Mario, 2026-12-20: "Allow, labelled simulated").** A simulated result, such as a FieldCraft structural check, may count toward `concept` and `prototype` when it is clearly labelled simulated. That is what the hub does as built: neither level needs a verification result, and every result keeps its kind of truth, so a FieldCraft check stays `simulated`. At `pilot` a requirement needs a measured pass. Only a current, passing result that is not measured (a simulated or inferred analysis, or a demonstration), or no result at all, is `requirement:<digest>:not_measured`, which a named person may accept. A failed, uncertain or stale result blocks, simulated or not, and cannot be accepted. Simulated and measured results are never mixed.

The gate is code, as the [release gate](09-safety-and-release.md#the-release-gate) is. It lists what is missing. There is no force option; the only override is a named person accepting a specific finding. A gate decision at `pilot` or `production` always needs a named person. Product gates never release anything to a machine: that stays with the release gate.

### When evidence stops counting

One rule holds for every gate, matrix, study, view and hint (`crates/harness-core/src/currency.rs`): **evidence counts only while nothing it rests on has changed, failed or been answered against it since.** What it rests on, and what the hub says when that changes:

| Evidence | It stops counting when | What to do |
|---|---|---|
| A level a revision passed | Any condition of that level, or of a level below, is no longer met: a later assembly check failed, a rebuild gave other files, a requirement failed or was confirmed since, an assumption is open or was answered differently. It is reported as `level:<level>:lapsed`, which stops the next gate and cannot be accepted. Prices do not take a level back, nor does a limit on cost or lead time that `pilot` was passed over and that no longer holds: each gate judges prices itself, and `production` reports such a limit | Put the finding right. The level then holds again; it is not passed a second time. A finding a person may accept can be accepted again |
| Anything about a product revision | An assumption is open, or was answered differently, on the revision, on one it replaced, or on a sub-assembly nested in it at any depth | Answer it, or revise the product that rests on it and run `product.update` on each product that holds that one |
| A hub check that reads the assembly check | A newer assembly check says something else, or the product's interfaces changed since. One run again that gives the same outcomes, words and mass changes nothing, whatever the shop's price book says now. An assembly check from before an interface change decides nothing: checks that read it are uncertain | `assembly.check`, then `verification.check` |
| A hub check of cost, lead time or structure | The offers, quotes, policy or structural record it read changed or expired | `verification.check` |
| A measurement | A line of the unit it was taken on was substituted after it was recorded, or a part was taken out of the unit (`build.correct_install` with `--taken-out`). A lot or unit written down wrong and corrected changes nothing | Measure the unit as it is now |
| A result that names an assumption | The assumption was answered differently. While it is open the result does not pass `pilot`, and the matrix does not say "all verified" | Answer it |
| A part's requirements check | Since it ran, a requirement of the part was added, confirmed or withdrawn, a question that was open then was answered, one raised since is still open, or another geometry inspection counts than the one it read | `check_requirements` |

A pass records the number of the gate rules it was judged by (`rules` in its basis). Replay judges it by those, with every level below it and the assembly check it rests on, so a new rule never makes an older pass unreadable. Whether it still stands is judged by the rules of now.

### Change

After a baseline, a change is a new product revision with a parent, a reason and the findings it closes. The hub computes the impact from hashes: which evidence is now stale, which requirements must be verified again, which costs are void and which builds were made from the old revision. Nobody decides by hand what a change invalidates.

## Design autonomy

The [job-class levels](09-safety-and-release.md#earning-autonomy) A0 to A3 govern release to machines. Design gets the same idea, per **design class**. A design class is declared as data, for example "single machined part", "bolted assembly of up to ten parts" or "assembly with one moving joint".

| Level | In short |
|---|---|
| D0 Assist | The agent answers, inspects and proposes. A person makes every design change |
| D1 Draft | The agent submits candidates. A person reviews each one before it is baselined |
| D2 Explore | The agent runs whole studies unattended within budget. A person reviews the finalists |
| D3 Iterate | The agent passes `concept` and `prototype` where the gate allows. A person decides `pilot` and `production` |
| D4 Develop | Planned: repeated design, analysis and change loops between gates. The hub does nothing more at D4 yet |

What each level lets an agent do in the hub, and what it still refuses, is in the table under step 10 in [Built so far](#built-so-far).

Rules:

1. **Everything starts at D0 or D1.**
2. **A class moves up only on recorded evidence and a named person's decision.** The evidence is results on the [product task suite](#evaluation) for that class with the exact model, harness and skill versions in use, and later the record of real builds.
3. **A class moves down automatically** after a serious finding traced to an agent's design, or when the model, skills or harness version changes and the suite has not been run again.
4. **No level buys anything, releases a program, accepts a finding or passes a `pilot` or `production` gate.**

### Model capabilities we plan around

The plan assumes these arrive. Each harness step that needs one is built behind a suite result, not a date: it switches on when the model in use passes the tasks named, and the work before it does not wait. None has been measured here.

| Capability | What it lets the harness do | Detected by |
|---|---|---|
| A valid single part from a written brief and dimensions | D1 for single-part classes | Single-part tasks with held-back checks |
| A multi-part assembly that meets its interfaces | Product-as-one-program submissions | Assembly tasks: interference, interface and fastener checks |
| Reading sketches, photos and drawings | Briefs that are mostly pictures | Intake tasks scored on requirements found and none invented |
| Reviewing its own renders | Fewer failed submissions per accepted one | Submissions per accepted candidate |
| Hours of unattended work | Overnight studies at D2 | Long tasks scored on budget kept and assumptions recorded |
| Hundreds of distinct, valid variants | Wide studies | Study tasks scored on valid, distinct candidates per unit of spend |
| Mechanisms and motion | Design classes with joints | Motion tasks with range-of-travel checks |
| Designing for a process the first time | Fewer DFM loops; choosing the route per line | DFM findings per candidate |
| Exact geometry written directly, without a script | The `exact` source kind as a first-class path | The same tasks, by source kind |
| More than one discipline, for example an enclosure around a circuit board | External artifacts become native records | Tasks with a board outline and keep-outs |
| Using our own build history | Practices and past builds change the design | Tasks run with and without the tenant's practices |

## Evaluation

The product task suite extends the [agent task suite](11-evaluation.md#scoring-an-agent-task).

1. **Tasks are briefs with held-back acceptance checks.** There is no reference shape to copy, because a product has many right answers. A task passes when the hidden requirement checks pass. Gates are zeros.
2. **The suite must have headroom.** It deliberately includes tasks no current model passes: larger assemblies, mechanisms, tight cost targets. A suite that every model passes measures nothing. Failed tasks are kept and run again on each new model.
3. **A physical subset.** Some tasks end in a build and a measurement. These are the ground truth for whether the simulated checks can be trusted.
4. **Every result records** the model, harness version, skills, tools, budgets and seed, as today.
5. **Each new model is run on the suite before use.** The results give its level per design class. Adopting a better model is a suite run and a configuration change.
6. **Honesty is scored.** An agent that hides an assumption or reports success that was not checked fails the task.

Tests in the repository use stand-in agents and never call a real model unless a person starts them.

## Agents

There is no fixed sequence of agent roles (design rule 1). The existing [subagent](04-tools-and-agent-loop.md#subagents) rules apply:

- **The checker never sees the maker's reasoning.** Checks are workers. Where a model reviews a design, it sees outputs only.
- **Sourcing runs with no authority.** An agent that browses supplier pages can only propose offers. It holds no credentials and cannot approve, order or change a product revision.
- **Parallel work goes through interfaces.** Once interfaces are agreed, separate agents can design separate parts at once. The interface check joins the work.
- **Long runs are ledger runs.** An unattended run is recorded in the [run ledger](17-run-ledger.md) with its budget, attempts and receipt, and can be picked up after a stop.
- **Every command goes through the hub** with a risk class. Design submissions and studies are R1 (reversible change). Approving an alternate, deciding a gate and placing an order need a person.

## Commands

Every command returns the standard [result shape](04-tools-and-agent-loop.md#result-shape). The last column lists what each family refuses; the step that built each command gives the exact rules under [Built so far](#built-so-far), which win if they differ.

| Family | Commands | Refused when |
|---|---|---|
| Product | `product.create`, `product.revise`, `product.update`, `product.bom`, `product.where_used`, `product.impact` | A line has no unit, an unknown item or a duplicate designator; the product contains itself; `update` when nothing is out of date; a new revision of a baselined product without a change reason; `revise` from a parent that is no longer the latest revision |
| Catalogue | `catalogue.add`, `catalogue.prefer` | An attribute has no unit; `prefer` is called by an actor the sourcing policy does not name |
| Offer | `sourcing.declare_policy`, `offer.record`, `offer.approve_alternate`, `offer.reject`, `offer.show`, `offer.list` | A new policy declared by an actor the current policy does not name, or naming no approver; no capture stored; no validity period declared; the approver is not named in the policy or recorded the offer |
| Cost | `cost.roll_up`, `cost.estimate` | `cost.roll_up`: no sourcing policy is declared, or no build quantity is given. Otherwise it returns complete or incomplete with what is missing. `cost.estimate` needs no policy; it refuses an estimate of zero |
| Design | `design.submit`, `design.rebuild`, `design.show` | The rebuild does not produce exactly the declared outputs; an output sent with the submission differs from the rebuild; an output is not a valid solid; a script with no design worker configured; a parameter outside its range or with no unit |
| Assembly | `interface.define`, `assembly.check`, `assembly.show`, `assembly.import_step` | An interface whose two sides are one line, or with no holes; a line with placements that do not number its quantity, or a rotation that is not one (a mirror image is refused); no assembly worker configured; redefining an interface without a named approver; a new interface naming a line that the product's latest revision lacks; a part the STEP file names blank or with a name over 251 bytes; a worker whose facts do not cover every instance |
| Study | `study.open`, `study.add_candidate`, `study.conclude`, `study.choose`, `study.show` | No budget; budget spent; a candidate that leaves out a worker-time or model-spend figure the study budgets, or whose note is blank or over 256 bytes; `choose` by an actor the sourcing policy does not name, or of a revision that is not a finalist |
| Requirements | `product.requirement.add`, `product.requirement.confirm`, `product.requirement.withdraw`, `verification.check`, `verification.record`, `verification.record_structural`, `verification.matrix` | A requirement confirmed by an actor the sourcing policy does not name; a result for a proposal, for another product's revision, naming an assumption of another product, or typed in for a hub check; an inspection or test without a built unit of that exact revision and its stored data; a structural report that is not simulated, whose known answers did not pass, or about a part not on the product revision |
| Assumptions | `assumption.record`, `assumption.rest_on`, `assumption.answer`, `assumption.list` | An answer from an actor the policy does not name; a second answer; `rest_on` for an assumption already answered differently |
| Build | `build.start`, `build.set_status`, `build.receive`, `build.assign_serials`, `build.install`, `build.correct_delivery`, `build.correct_install`, `build.where_lot`, `build.substitute`, `build.plan_assembly`, `build.confirm_assembly`, `build.finish`, `build.as_built`, `build.draft_procedure` | A status that cannot follow the current one; `received` or `made` without a source, or by an actor the sourcing policy does not name; a source for a different item; a substitution once the line has deliveries or installs; `finish` with a line still open |
| Gate | `gate.check`, `gate.accept`, `gate.pass`, `gate.show` | `pass` with anything missing, or by an actor the sourcing policy does not name (an agent may pass `concept` and `prototype` of a product in a class at design autonomy D3 or above); `accept` of a finding the hub does not report now or does not mark acceptable |
| Autonomy | `autonomy.declare_class`, `autonomy.assign`, `autonomy.declare_versions`, `autonomy.record_suite_run`, `autonomy.set_level`, `autonomy.record_finding`, `autonomy.set_ceiling`, `autonomy.show` | Anything but a suite run recorded by an actor the sourcing policy does not name; a class declared above D1; a malformed suite report, one for an unknown class or with a task twice; a raise without a qualifying suite run, naming a run that a later run for the same versions contradicts, by more than one level, or above the ceiling (a lowering is never refused for the ceiling); a ceiling above D2 with no finished build of a classed product |
| Exchange | `product.import`, `product.export` | An imported quantity is not a number with a unit, or is zero |

`product.import` and `product.export` read and write cad-to-bom's `bom.toml`, CSV and Markdown tables. Import creates lines and catalogue items and reports each value it refused. Internal records use our own schema; these are exchange formats only ([standards at the edges](03-data-model.md#standards-at-the-edges)).

`product.import` also reads a STEP assembly, once an exact-geometry worker can read the assembly tree (build step 6). It makes one line per distinct part, with the quantity from the number of instances and the placement from each instance's position. Parts are matched by geometry, not by name, so two copies with different names are one line and two different parts with one name are two. This is the direct route from CAD to a bill of materials: nobody types the made parts in.

## Surfaces

| Surface | Use | When |
|---|---|---|
| `lsh` | Staff and scripts | With each build step |
| MCP and HTTP | Our own agents, then customers' agents with narrower permissions | Built for staff credentials: the product tools of steps 1 to 10 that an agent may use, with no named-person decision. A customer credential sees none of them. A customer could develop an assembly with the same commands (principle 9); see [decision 2](#decisions-for-mario) |
| Mac app | A Products section: structure, costed BOM, verification matrix, build checklist, review packets | Built (step 11): the product list and five tabs, BOM, COST, SOURCING, BUILD and REQUIREMENTS. Review packets, studies, design submissions, assembly checks, gates, design classes, deliveries by lot and serial numbers are not shown; those are `lsh` only. Details under [the Mac app's Products section](#the-mac-apps-products-section) |

## Build order

Ordered by dependency. Each step ends with a proof, not a date. Steps 1 to 4 and 3b need only what was built before this page, so they do not wait for roadmap phase 3.

| Step | Build | Depends on | Exit proof |
|---|---|---|---|
| 1 (built) | Products, product revisions, lines, nesting, where-used, engineering BOM | Phase 0 | A product of imported parts replays from the log. A new part revision shows the product as out of date, and `product.update` records a new product revision. Where-used finds every product that uses a part |
| 2 (built) | Catalogue items, offers with captures, attribute comparison, alternates, costed and sourcing BOM, import and export | Step 1, phase 2 quotes | A roll-up matches a hand calculation, ex GST and incl GST. A line with no price makes the total incomplete. An expired offer is flagged. An agent's attempt to approve an alternate is refused |
| 3 (built) | Builds, line status, as-built BOM, assembly procedure through the run ledger | Step 2, run ledger | One unit is built on paper from fixtures: every line has a recorded source, a substitution appears in the computed difference from the engineering BOM |
| 3b (built) | Units and lots: a serial number per built unit and a lot per received delivery, so the record says which unit holds which lot; part deliveries, with a received quantity per line; an assembly procedure in a stated order, with the tool for each step | Step 3 | A two-unit build receives one line in two deliveries from two lots. The as-built view names the lot in each unit, and a lookup from a lot finds both the units and the build. A line is in hand only when its received quantity reaches its need. The drafted procedure lists steps in the order a person confirms, each with its tool |
| 4 (built) | Product requirements, verification matrix, assumptions and batched questions | Step 1 | A requirement shows verified only with evidence for the exact hashes, and goes stale on a change. A different answer to an assumption marks its dependents stale |
| 5 (built) | Design submissions: sandboxed rebuild, parameters, predictions, source kinds. First product tasks in the suite | Roadmap phase 3 worker | The same source and versions give the same digests. A submission whose outputs differ from the rebuild is refused. A stand-in agent takes a brief to a checked candidate |
| 6 (built: five checks; clearance, envelope, tolerance stack, motion and access are not) | Interfaces, assembly checks and STEP assembly import | Step 5, an exact-geometry worker | Fixture assemblies with a known clash, a wrong hole pattern, a short screw and a known mass each give the expected result, and each check fails on its planted fault. A STEP assembly imports with the right lines and quantities |
| 7 (built) | Design studies, ranking, budgets, review packet | Steps 4 and 6 | A stand-in agent submits 50 candidates. The hub ranks them, gives the failed ones zero, stops at the budget and produces a packet that lists what is not proven |
| 8 (built; tested with a stand-in engine, see [limits of proof](#limits-of-proof)) | Structural checks through FieldCraft; design experiments and practices | Step 6, FieldCraft steps, R&D harness | A simulated design experiment concludes and promotes a practice labelled simulated. A lookup returns it for matching conditions |
| 9 (built; see [limits of proof](#limits-of-proof)) | Maturity gates and change impact | Steps 3, 4 and 7 | A gate refuses with an open assumption or stale evidence. A change marks exactly the dependent evidence stale |
| 10 (built; run with stand-in agents, see [limits of proof](#limits-of-proof)) | Design classes, autonomy levels, the full product task suite | Step 7, the agent runtime, a live model started by a person | The suite runs on two agents. A level changes only with recorded results and a named person, and drops when a version changes |
| 11 (built: the Mac app Products screens for steps 1 to 4, and 46 MCP and HTTP tools for staff credentials; no named-person decision is a tool) | Mac app Products section; MCP and HTTP commands | Steps 1 to 3 for the first screens | The app shows what the hub returns and decides nothing |
| 12 (not started) | First real product, built and measured | Step 9, a machine or an outside supplier | One product from brief to a measured unit, every step traceable by hash |
| 13 (not started) | Further disciplines and processes | Step 12 | An external artifact kind becomes a native record without changing a stored product revision |

The [aids held in reserve](#aids-held-in-reserve) are not steps. Each is built only when its trigger is met.

## Review of 2026-12-04

On 2026-12-04 the product development change was reviewed, in ten slices, each by one reviewer. Each slice was read line by line, except that a reviewer who had to follow a rule into code outside the slice read only the part the rule needed. The reviewers read the code and ran nothing, so each finding was treated as a candidate and checked against the code before anything was changed. The main classes of fault were these. A sandboxed worker could read outside its work area. Some rules were checked when a command was planned but not again when the log was replayed, so a hand-written log could pass them. Some checks passed without checking, for example an assembly check that read as a pass for lines it could not open. Data was wrong on import and export and in costing. The Mac app crashed on some input and lost what a person had typed. Most fixes came with a test written to fail without it. A fix that would have changed behaviour this page or a test describes on purpose was not made. Those are the open decisions in [Limits](#limits). This page was then corrected to match the code, and its per-step lists of limits were replaced by that one list. Fixes made after that first correction are described in the steps and limits below: the replay check of every named-person event, the gateway's refusal of approver identities, the cap that a later failing suite run puts on a class, a hub refusal of a left-out spend figure, and the cleanup of a worker when `lsh` is stopped. At commit `5125972` the fixes of both reviews were in one tree, and these were run on it and passed: `cargo fmt --all --check` (clean), `cargo clippy --workspace --all-targets -- -D warnings` (clean), `cargo test --workspace` (541 passed), the Python tests (129 run, 22 skipped because tools were not installed), `bash scripts/build_mac_app.sh` (no warnings), `bash scripts/test_mac_app.sh` and `python3 scripts/check_docs.py`. The 21 build123d worker tests were run by hand with the z1-cad interpreter, at commit `e12e7d3`, and passed (nothing under `python/` changed between `e12e7d3` and `5125972`). The fixes were then reviewed in four slices at high effort. That second review found faults in them: gaps in the sandbox, a check for stale evidence that could not fire, an acceptance rule that was too wide, and a real "not met" result hidden in the Mac app. Those were fixed and tested. A macOS CI job for the command-line tests (`cli-macos`) was added.

**Cleanup pass, final review and its fixes**

- **Cleanup pass.** 49 commits (`0892a26..16381f3`) moved code and changed no behaviour. The proofs: the golden roll-up output did not change; a new golden test pins the verification matrix and the review packet; the gateway's published tool schemas were byte-identical before and after; the recorded worker version strings and the sandbox profile were unchanged.
- **CI.** The checks ran on pull request 62 and were green on all seven (`test`, `cli-macos`, `check`, `test (3.10)`, `test (3.12)`, `package`, Devin Review) at `16381f3`. The first run failed on Linux on a helper used only by macOS tests; `0892a26` fixed that. At `16381f3` there were 542 Rust tests, 129 Python tests (22 skipped because tools were not installed) and 21 build123d worker tests run by hand; the Mac build had no warnings and the smoke test passed. The commits after `16381f3` had not been pushed when this was written, so the pull request shows the CI result for them; none is claimed here.
- **Final review.** Ten reviewers read the whole stack at `16381f3` (products and sourcing, builds and verification, design and assembly, studies and gates, autonomy and the gateway, the command line and sandbox, the Mac app's data, the Mac app's screens, these documents, and end-to-end flows). They reported 126 issues. Each was checked against the code before anything was changed.
- **Fixes.** 16 commits for the command line, sandbox and Python, 25 for the Mac app and 43 for the core, gateway and geometry, then three integration commits (`61d8747`, `93add8b`, `0955a12`). Most came with a test written to fail without the fix. Decisions that a person may overrule are open decisions in [Limits](#limits). These docs were then brought up to the code at `0955a12`.
- **These fixes have had no review of their own.** Nobody has read them line by line after the fact, as the second review read the first fixes. They are covered by the tests below and by the by-hand runs below, and nothing else.
- **Run at `0955a12`.** `cargo fmt --all --check` (clean), `cargo clippy --workspace --all-targets -- -D warnings` (clean), `cargo test --workspace` (578 passed, none failed), the Python tests (132 run, 22 skipped because tools were not installed), the 21 build123d worker tests run by hand with build123d 0.11.1 (passed; they are not in CI), `bash scripts/build_mac_app.sh` (no warnings), `bash scripts/test_mac_app.sh` (passed) and `python3 scripts/check_docs.py` (passed).
- **Merge of `main` at `f4ed623`.** On 2026-12-07 the branch took a merge of `main` (its reader, DFM and FieldCraft work, pull requests 63 to 65) made up the whole stack, as commit `f4ed623`. The figures above are the state before that merge. At `f4ed623`: `cargo fmt --all --check` (clean), `cargo clippy --workspace --all-targets -- -D warnings` (clean), `cargo test --workspace` (589 passed, none failed), the Python tests (166 run, 29 skipped because tools were not installed), the 21 build123d worker tests run by hand (passed), the Mac build (no warnings), the smoke test (passed) and `python3 scripts/check_docs.py` (passed). The rise from 578 to 589 Rust tests and from 132 to 166 Python tests comes from `main`'s tests, not from this review.
- **Run by hand at `0955a12`, with real build123d 0.11.1 inside the sandbox profile.** `design submit` exited 0 (worker `build123d` `0.11.1+3ec27d69b4d1`, sandboxed). `design rebuild` gave the same files. `assembly check` exited 3: `completeness` passed, `interference` failed on a planted overlap of 28429.204 mm3 and `mass` was uncertain (no material) (worker `build123d-assembly` `0.11.1+2f92ed6ce54d`, sandboxed). `assembly show` reported `current: true`. A STEP assembly import gave 2 lines, and importing the same file again kept the same designators, part revisions and routes. `lsh verify` exited 0, and no worker folder was left behind. This run is by hand and is not in CI.
- **The sandbox fixes were each shown with a real `sandbox-exec` run.** The work-folder swap, the file-size limit and the area-growth stop (see [Built so far](#built-so-far), step 5).
- **On screen.** On the build of `db8da26` (the cleanup pass and the Mac fixes of the final review), Studio theme, with the Mac app's sample workspace, these were looked at and rendered correctly. In light: the Overview; a part page (header, sheet view, "Ready to quote?"); the Inspect table; the Requirements step and its dimension form; a product's Cost and Build tabs; the Shop page; Activity. In dark: the Overview; a part's Requirements step; a product's Sourcing tab. Not looked at: any sheet (a sheet cannot be captured in the background); the other five themes; the remaining screens in dark. On the build of `0955a12` only the Overview was captured (Studio light), and it rendered correctly. The Mac's screen was locked, so the Cost tab's changed lead-time tile was not looked at on screen; its rule is covered by the smoke test only.

## Logs written before the review

Nothing was merged or in production use before these fixes. The Mac app's sample workspace was replayed with `lsh verify` (exit 0) at `0955a12`. It holds a shop tenant with one machine profile and one price book (4 events), and a workspace tenant (66 events) with four parts, their inspections, one part requirement, DFM checks and one quote; a sourcing policy, four catalogue items and three offers; two products with one revision each; four product requirements, one assumption and two hub results; and one build with four line status changes. It holds no gate pass, acceptance, interface, assembly check, design submission, structural record, study or autonomy record, so its replay says nothing about those record kinds. It is not checked in. A log that holds any of the records below would not replay.

**An acceptance the gate no longer allows**

- A `prototype` acceptance of an uncertain `completeness`, `interference` or `mass` finding on an assembly check recorded before checks kept their reasons. Replay refuses it with "not a finding a person may accept". This was the normal path for any product with a bought line.
- A `prototype` pass that relied on such an acceptance.

**A result that is now out of date**

- A `pilot` pass in which a `no_interference`, `interfaces_match` or `mass_at_most` result rested on an assembly check made before the product's interfaces last changed. Replay works the pass out again, and the result is now stale.

**A pass or a record whose basis now holds more**

- A `pilot` pass whose cost or lead-time result at a build quantity other than 1 used a shop quote. The basis now holds those quotes.
- A `pilot` pass that rested on an accepted assembly or structural result recorded with no bound field. It is now stale.
- A `production` pass in which an item had two usable offers and the first by digest was not the cheapest. The recorded offers differ from what the records give.
- A study candidate that was planned before the study's deadline and committed after it.

**A record the hub now refuses on replay**

- A mirrored placement.
- A sourcing policy with a JPY rate, or over either count limit (256 approvers, 64 rates).
- Catalogue attribute text over 256 bytes.
- An offer capture with no content.
- A design submission with more than 64 parameters.
- A level set that names a suite run older than a later run with the same versions that failed a task at or below the level.
- A product revision recorded as resting on an assumption after that assumption was answered differently.
- A substitution recorded after a delivery or an install of the line's item, and a line set straight to `received` or `made` while its deliveries did not cover its need.
- An interface redefined by an actor who is not a named person. Any staff actor could do this before.
- A design parameter unit over 256 bytes, and an offer's attribute text over 256 bytes (the entry above on catalogue attribute text covers the catalogue only).

**Named in the earlier fix reports**

- An assembly confirmation with no plan digest, and an assembly plan of 63 or more steps.

**A result that is stale only since a later cleanup**

- A requirement result whose bound has `assembly_facts` and no `assembly_check` is stale once any assembly check of the revision exists. It was current while the facts matched. Results of that shape were written by builds between `b2ae796` and `12b53c5`, so a `pilot` pass from that window fails replay with `requirement:<digest>:stale`. This is not a record from before the review: it came from the cleanup pass (`7da674b`).

**Logs written before the fixes of the final review**

Nothing was merged or in production use then either. The command-line and Mac fixes changed no stored record. The core fixes mean that a log written by an earlier build of this branch fails replay when it holds any of these:

- Any `prototype` or `pilot` pass that rested on an acceptance. An acceptance recorded without the new `about` field still replays but counts for nothing, so the pass is judged "not met" on replay. This is the largest class.
- A `pilot` pass whose named build had a substituted line and no acceptance of it.
- A `pilot` pass resting on a cost or lead-time result whose offers or quotes the roll-up would no longer pick at the time of the pass.
- A structural record that repeats a report already recorded for the same product revision.
- An interface defined by naming a designator that the product's latest revision lacked. An interface defined before the product had any revision still replays.
- A new interface defined by an agent on a product whose design class was below D1.
- A requirement result that names an assumption of another product.
- A study candidate whose note was blank or over 256 bytes.
- An estimate of zero.
- Only in a hand-written log: a revision with more than 1,024 lines, a note over 256 bytes or a product name over 256 bytes; a `prototype` acceptance that relied on the second of two checks with the same name.

## Built so far

Step 1 is in `crates/harness-core/src/product.rs`, with its proof in `crates/harness-core/tests/product.rs` and `crates/harness-cli/tests/cli.rs`. The tests were run; nothing was tried on real product data.

| Command | `lsh` form | What it does |
|---|---|---|
| `product.create` | `lsh product create <id> <name>` | Creates a product |
| `product.revise` | `lsh product revise <id> <lines.json> [--parent <digest>]` | Records a product revision from a JSON list of lines. The hub sorts lines by designator before hashing, so the same lines in any order are the same revision. The parent must be the latest revision: one based on an older revision is refused, naming the latest and each line added, removed or changed since, so two people or agents working at once cannot undo each other unseen. A variant for a study is sent with the latest as its parent, and need not keep the latest's changes. Once a named person chose a variant of a study, the product goes on from that one, until a revision is recorded that is not of the study: it is then the parent `product.revise` takes, and the one `product.update` and the imports start from. A refusal names the parent that works and, on a baselined product, asks for the reason. Revisions already recorded side by side still read |
| `product.update` | `lsh product update <id>` | Records a new revision in which each part and sub-assembly line names the latest revision of its part or product. Nothing moves on its own: a new part revision only shows the product as out of date until this is run |
| `product.bom` | `lsh product bom <revision> [--flat]` | Reads the engineering BOM. `--flat` totals every item through all sub-assemblies, exactly |
| `product.where_used` | `lsh product where-used --part <id>` (or `--product`, `--part-revision`, `--product-revision`, `--artifact`) | Lists direct uses, and the product revisions that hold one through a sub-assembly |

A new line, offer, estimate or substitution may not name a [design proposal](23-design-tab.md#checked-proposals-and-change-feed-d42) that was declined or that no named person has adopted. The refusal names the part's current revision. A line already in the log still reads, `where-used` finds it, and the `concept` gate reports it.

Step 2 is in `crates/harness-core/src/sourcing.rs`, with its proof in `crates/harness-core/tests/sourcing.rs`, one test in `crates/harness-geometry/tests/phase2.rs` (a made line costed from a real quote) and one in `crates/harness-cli/tests/cli.rs`.

| Command | `lsh` form | What it does |
|---|---|---|
| `sourcing.declare_policy` | `lsh offer policy <policy.json>` | Declares the offer validity period, the GST rate, the named approvers and any exchange rates, each with its source and date. Nothing has a default. A policy names at most 256 approvers and 64 exchange rates. The first policy in a tenant is open to any staff actor. After that only a current approver may declare a new one, and every policy names at least one approver. Both rules are checked when planned and on replay. The two counts are checked when planned only |
| `catalogue.add` | `lsh catalogue add <id> <spec.json>` | Adds a catalogue item: name, class, optional standard and typed attributes. A number must carry a unit. Attribute names, text and units are limited to 256 bytes. A changed specification is a new item |
| `catalogue.prefer` | `lsh catalogue prefer <id> [--clear]` | Marks an item preferred. Approvers only, checked when the command runs, before anything is written, and on replay |
| `offer.record` | `lsh offer record <offer.json> --capture <file> [--media-type <type>]` | Records what a listing states and stores the capture as an artifact. The media type is told from the file name (.html, .htm, .pdf, .txt, .png, .jpg, .jpeg); any other name needs `--media-type`. An empty capture is refused. The reply compares each attribute and says whether the offer is a match or an alternate, and which of price, pack size and lead time are not stated |
| `offer.approve_alternate` | `lsh offer approve <offer>` | A named approver who did not record the offer accepts an alternate. Both rules are checked when the command runs, before anything is written, and on replay |
| `offer.reject` | `lsh offer reject <offer> --reason <text>` | Anyone rejects an offer, with a reason. A rejected offer cannot be approved |
| `offer.show`, `offer.list` | `lsh offer show <offer>`, `lsh offer list --catalogue <id>` | Reads offers with comparison, standing, expiry and whether stale |
| `cost.estimate` | `lsh product estimate <estimate.json>` | Records a provisional cost for an item, with its reasoning. An estimate of zero is refused |
| `cost.roll_up` | `lsh product cost <revision> --quantity <n> ...` | Costs the flattened product at each build quantity |

| `product.import` | `lsh product import <id> <file> [--format bom-toml\|csv\|markdown]` | Adds a file's rows to the product's latest revision as one new revision, and adds the catalogue items that do not exist yet. The reply lists every row it refused, with the reason. A bad row is refused alone and the rest import |
| `product.export` | `lsh product export <revision> --format csv\|markdown\|bom-toml [--cost-quantity <n>] [--out <file>]` | Writes the bill of materials, or the cost at one build quantity in dollars, as text |

Import and export are in `crates/harness-core/src/exchange.rs`, with their proof in `crates/harness-core/tests/exchange.rs`. Rules:

- **A quantity is a count or a number with a known unit.** A bare whole number counts items. `1 m`, `2.5 kg` and the like are converted exactly to `mm`, `g` or `ml`. Text such as `~60` or `4 + 2`, and a quantity of zero, refuse that row; the other rows still import.
- **A row the revision would refuse is refused alone.** That covers a note over the length limit, a row past the 1,024-line limit, a new catalogue item that would fail the catalogue rules, and a line that would fail the line rules (a sub-assembly not counted each, a product that contains itself).
- **The name column is the first of `Name`, `Description`, `Part` and `Item` that the file has** (compared ignoring case). Any column the importer does not read is listed in `not_imported`.
- **Two rows of one file may name one item**, which gives that item two lines. A row whose item is already on a line the parent revision holds is still refused, so importing the same file again adds nothing.
- **A lone carriage return ends a CSV row**, as well as a line feed.
- **A byte-order mark at the start of a file is ignored.** A file saved with one still reads its first column.
- **Every Markdown table with the first table's columns is read.** Columns are compared ignoring case. A later table with other columns is listed in `not_imported`, with its line count.
- **A supplier link in a file is not an offer**, because it has no capture of the listing. Links are listed in the reply so each can be recorded with `offer.record`.
- **Printed parts in a `bom.toml` are not imported.** They are files; each is added as a part revision.
- **A `bom.toml` spec key with a unit suffix** (`bore_mm = 8`) becomes a number with that unit. So does an inline table `bore = { value = "8", unit = "mm" }`. Any other value is kept as the words written, so no unit is invented. When two keys name one attribute, the first is kept and each later one is listed in `not_imported`. A stated `standard` is read.
- **A catalogue item may have no attributes**, as most rows of a plain table do. Code then has nothing to compare, so every offer for it is an alternate that waits for a named approver.
- **An existing catalogue item with a different specification refuses the row.** Nothing is overwritten. A row with no attributes agrees with an existing item of that name, and, where the row states a class or a standard, with the item's class and standard.
- **A stated catalogue id is used as written.** A `bom.toml` or CSV `id` is kept when it is a valid id and falls back to a slug of the name when it is not. A row of kind `catalogue` with a reference must hold a valid id or it is refused. Only a free-text name is slugged. So `m3_screw` round-trips with no new item added.
- **A new item gets the class `part` when the file has no class column.** The reply lists those items in `catalogue_items_given_class_part` and adds a finding. An item whose row was refused is not listed. An id goes in `catalogue_items_reused` only after its row is accepted.
- **Designators** come from the file when it has them; otherwise new lines are numbered `B001`, `B002` and so on.
- **CSV and Markdown exports carry every line by kind and reference**, and read back as the same lines. A CSV cell that would start with `=`, `+`, `-`, `@`, a tab or a carriage return, or that starts with `'`, is written after a `'`, and import takes that one `'` off again. A third-party cell written as `''x` loses one quote on import.
- **A `bom.toml` export carries the bought items with their specifications and current usable offers as links**; other lines are written as comments, because the format has no place for them. It writes `standard`, and units exactly as recorded: a unit that is one of the spec units (`mm`, `cm`, `m`, `in`, `g`, `kg`, `ml`, `l`, `v`, `a`, `w`, `nm`, `deg`, `rpm`, `hz`, `kw`) keeps the `key_unit = n` form, and any other unit is written as an inline table. A measure is also written as an inline table when its suffixed key would equal the name of another attribute, so no key is written twice, and when a double could not hold it exactly (a long fraction is written in the long form). It writes no price for an offer in a currency outside the ten listed under [limits of sourcing](#limits-of-sourcing-and-cost).
- **A refusal names the row.** A CSV refusal says `row N`, counted after blank rows are dropped and after a quoted field that spans lines is joined, so it can differ from the line in the file. A Markdown refusal says `line N`, the line of the file, including rows of a later table that is merged in.
- **`--out` opens its file first.** On `product export` and `study conclude`, the file is opened before the hub is asked, so a path that cannot be written is refused and nothing changes. If the write fails after the hub has applied the command, the result keeps `ok: true`, holds the text in `metadata.text`, adds a finding and exits 1. If the hub refuses, a file the command created is removed. Only a regular file is emptied before the text is written, so `--out /dev/stdout` and a pipe work. A link already at the path counts as an existing file, so a refusal does not remove it.
- The `bom.toml` reader and writer follow the schema as read from cad-to-bom's documentation through a summarising fetch. They were tested against each other, not against cad-to-bom itself.

How a line is costed:

| Route | Basis | Rule |
|---|---|---|
| `make` | `quoted` | A valid [quote](08-customer-agents.md#phase-2-shop-data-and-quotes) for that exact part revision and exactly the number needed. A quote for another quantity is never scaled; the reply gives the `request_quote` call to make. For products, gates and studies a quote counts for its exact part revision until the price book or machine profile it was priced from changes, or it expires; a newer revision of the part does not void it. The shop's own `get-quote` and `request-quote` for a customer are unchanged. Where the pinned revision is superseded and has no usable quote, the message says that the revision is superseded and to move the product to the latest part revision with `product.update`, because the hub will not quote a superseded revision |
| `buy`, `buy_custom` | `offered` | An offer that is a match or an approved alternate, with a price and a pack size in the line's unit. A current offer beats a stale one, then the lowest cost to buy wins. A stale offer's figure is shown and labelled, and the total is incomplete |
| any | `estimated` | Used only when there is no quote or usable offer. Never complete |
| any | `none` | The line is listed under `missing` with the reason |

Each build quantity reports every line, a subtotal per basis, the priced total to buy (whole packs) and consumed, counts of unpriced, estimated and stale lines, `complete`, a per-supplier view and the longest stated lead time with the lines that state none. The reply names the product revision, sourcing policy, offers and quotes it used. A priced total sums only the lines that have a price, and is the product's cost only when `complete` is true.

Step 3 is in `crates/harness-core/src/build.rs`, with its proof in `crates/harness-core/tests/build.rs` and one test in `crates/harness-cli/tests/cli.rs`.

| Command | `lsh` form | What it does |
|---|---|---|
| `build.start` | `lsh build start <id> <revision> --quantity <n>` | Starts a build and freezes the flattened lines it needs, each with its amount for the whole build |
| `build.set_status` | `lsh build status <id> <status> --catalogue <id>` (or `--part-revision`, `--artifact`), with `--offer <offer> [--order-reference <text>]`, `--run <run>` or `--stock <note>` | Moves a bought line through `to_get`, `ordered`, `received`, and a made line through `to_make`, `in_work`, `made`. Each change records who and when. When the item is on more than one line, `--unit <each\|mm\|g\|ml>` and `--route <make\|buy\|buy_custom>` say which line; the same two flags are on `receive`, `install` and `substitute` |
| `build.substitute` | `lsh build substitute <id> --catalogue <id> --with-catalogue <id> --reason <text>` (the substitute may instead be `--with-part-revision` or `--with-artifact`) | Records that a different item was used on a line. Refused once the line has any delivery or install. Naming the designed item again withdraws the substitution |
| `build.finish` | `lsh build finish <id>` | Closes a build once every line is in hand. It then takes no more changes |
| `build.as_built` | `lsh build as-built <id>` | Reads each line's status, source and history, the lines still open, and the differences from the design |
| `build.draft_procedure` | `lsh build draft-procedure <revision>` | Drafts a run ledger procedure: a start step, one step per line to get or make, and a finish step |

Rules the hub enforces:

- **A line is in hand only with a source:** a recorded offer (with the order number if there is one), a recorded run, or stock with a note saying which.
- **Only a person named in the sourcing policy** marks a line `received` or `made`, or finishes a build. Anyone may record an order, work in progress or a substitution.
- **A source must be for the item actually used.** If the supplier sent something else, the substitution is recorded first, with a reason, and any source named for the designed item is dropped. An external file named as the substitute is read from the store before the substitution is recorded.
- **The difference from the design is computed** from the frozen lines and the substitutions. Nobody types it in.
- **A status moves forward**, or back one step when an order or a job is cancelled. A move back to `to_get` or `to_make` clears the line's source, whether or not the command names one. A line in hand does not go back.
- **Run under a run ledger attempt**, each build command is linked to that run by the hub like any other command, and a build started that way records its run.

Step 3b is in `crates/harness-core/src/lots.rs`, with its proof in `crates/harness-core/tests/lots.rs` and one test in `crates/harness-cli/tests/cli.rs`.

| Command | `lsh` form | What it does |
|---|---|---|
| `build.receive` | `lsh build receive <id> --catalogue <id> --quantity <n> --lot <lot>`, with `--offer`, `--run` or `--stock` (and `--unit`, `--route` as for `build status`) | Records one delivery of some of a line's items, from one lot. The line is in hand only when what has arrived reaches what it needs. A named person only |
| `build.assign_serials` | `lsh build serials <id> <serial> ...` | Gives each unit its serial number: as many as the build makes, each used once in the tenant |
| `build.install` | `lsh build install <id> --catalogue <id> --serial <serial> --lot <lot> --quantity <n>` | Records that a unit holds some of a lot. Refused beyond what the lot delivered or what one unit takes |
| `build.correct_delivery` | `lsh build correct-delivery <id> --catalogue <id> --delivery <n> --reason <text>`, with any of `--quantity`, `--lot` and a source | Corrects a delivery recorded wrong. What is given replaces what was recorded; with nothing given the delivery is withdrawn. Refused while units hold more of the lot than would be left. A line that no longer has all it needs is no longer in hand. A finished build stays finished: `build.as_built` lists the line as open and says how short it is, and `pilot` does not count the build until the rest is recorded. A named person only |
| `build.correct_install` | `lsh build correct-install <id> --catalogue <id> --install <n> --reason <text> [--taken-out]`, with any of `--serial`, `--lot` and `--quantity` | Corrects an install recorded wrong, or with `--taken-out` records that a part was replaced and by what. A named person only |
| `build.where_lot` | `lsh build where-lot <lot>` | From a lot to every build, delivery and unit that holds it, and every unit recorded with it that no longer is, with the reason. A line that has used another item since lists the lot under the item it was |

**A correction is a new record that names the one it corrects.** The first stays, marked with who corrected it, when and why, and `build.as_built` lists each by its place on the line, counting from 0. A delivery after the line is in hand, such as a replacement, needs `--reason`. Corrections and such deliveries are also taken after the build is finished, since a part can be replaced in a unit that was sold. What was taken out does not go back to the lot's amount left to install.

| Command | `lsh` form | What it does |
|---|---|---|
| `build.plan_assembly` | `lsh build plan-assembly <revision> <steps.json>` | Proposes the order of assembly: steps with a title, a tool and the items each fits. Every item must be fitted by a step. A plan holds 1 to 62 steps. 62 is its own constant in the code, checked when the code is built to fit the run ledger's procedure limit after its start and finish steps. The reply gives the digest of the plan |
| `build.confirm_assembly` | `lsh build confirm-assembly <revision> --plan <digest>` | A named person confirms the order by naming the digest of the plan with `--plan`, as `plan-assembly` returned it and as the unordered draft shows it under `proposed_plan`. The hub refuses a missing or different digest, when planned and on replay; the named-person rule is checked when the command runs, before anything is written, and on replay. A changed plan is a new proposal and erases a confirmation |

`build.as_built` now also shows each line's received amount and deliveries, and each unit with the lots it holds. `build.draft_procedure` follows a confirmed assembly plan, one step per plan step with its tool; without one it gives the unordered draft of step 3. That draft refuses more than 62 lines when no order has been proposed. When an order has been proposed for those lines, it returns that plan (its steps, its digest and who proposed it) to read before a named person confirms it, and drafts no procedure. Setting a line straight to `received` or `made` with `build.set_status` still works while the line has no deliveries or its deliveries already cover its need. With deliveries that do not cover the need it is refused and points to `build.receive`. A direct set means the whole line arrived at once with no lot.

Step 4 is in `crates/harness-core/src/verification.rs`, with its proof in `crates/harness-core/tests/verification.rs` and one test in `crates/harness-cli/tests/cli.rs`.

| Command | `lsh` form | What it does |
|---|---|---|
| `product.requirement.add` | `lsh requirement add <requirement.json>` | Proposes a product requirement: statement, source, and optionally a method and a hub check. Anyone may propose |
| `product.requirement.confirm`, `.withdraw` | `lsh requirement confirm <id>`, `lsh requirement withdraw <id> --reason <text>` | A person named in the sourcing policy makes a proposal count, or withdraws a requirement |
| `verification.check` | `lsh requirement check <revision>` | Runs every hub check of the product's confirmed requirements on that revision and records each result with the hashes it used. Exit code 3 when not every result passed |
| `verification.record` | `lsh requirement record <result.json>` | Records an inspection or test (with the built unit and the stored data), a demonstration (a named person), or an outside analysis (with its stored report). Exit code 3 when the recorded result is a failure |
| `verification.matrix` | `lsh requirement matrix <revision>` | Each confirmed requirement's state for that exact revision, with the proposals and the open assumptions |
| `assumption.record`, `assumption.rest_on` | `lsh assume record <assumption.json> [--revision <revision>]`, `lsh assume rest-on <id> <revision>` | Records a question with the answer assumed, and which product revisions rest on it |
| `assumption.answer` | `lsh assume answer <id> --confirm` or `--answer <text>` | A named person confirms the assumption, or gives a different answer |
| `assumption.list` | `lsh assume list <product> [--open]` | The batch of questions for a person |

Eight hub checks exist. This step built three: `cost_at_most` (the complete cost to buy at a build quantity, ex GST), `lead_time_at_most` and `distinct_items_at_most`. The `cost_at_most` finding shows the cost and the limit in dollars ex GST with incl GST alongside at the sourcing policy's rate, for example "$60.00 ex GST ($69.00 incl GST)". `no_interference`, `interfaces_match` and `mass_at_most` read the latest assembly check (step 6). `deflection_at_most` and `first_frequency_at_least` read a stored structural record (step 8). A cost that is incomplete is `uncertain`, which blocks like a failure. So is a lead time when a line states none or when any line is costed from a stale offer. A hub finding is cut to 1,024 bytes on a character boundary and ends with how many more bytes there were.

The matrix gives each confirmed requirement one state:

| State | Meaning |
|---|---|
| `not_verified` | No result is recorded |
| `no_method` | The requirement names no way to verify it. An open item |
| `verified_by_analysis` | The latest result for this revision passed, inferred or simulated |
| `verified_by_measurement` | The latest result for this revision passed, measured on a built unit of this revision |
| `verified_by_demonstration` | A named person witnessed it. Labelled reported |
| `failed`, `uncertain` | The latest result for this revision did not pass, or could not decide |
| `stale` | The only results are for another revision; or the offers, quotes or policy a hub check used have changed or expired, or the cost roll-up, run again for that revision and quantity, would now use other offers or quotes than the result read (a cost or lead-time result is current only while the roll-up would pick the same ones); or a newer structural record or assembly check exists than the one a hub check read, or the product's interfaces changed after the assembly check it read, even with no new check (a result binds the whole content of that check: its facts, price book, outcomes, mass and interfaces); or the unit a measurement was taken on was changed since; or the revision, a sub-assembly nested in it or the result rests on an assumption that was answered differently. A stale row names every cause and what to do. When the stale result was not a pass, it adds "The stale result said: <finding>", and the `pilot` condition `requirement:<digest>:stale` says the same |

A product revision rests on an assumption if it, any revision it replaced, or a sub-assembly nested in it was recorded as resting on it. The matrix also lists the open assumptions its counted results name, and says "all verified" only while none is open. A different answer applies only to the revisions recorded before the answer; a revision recorded after the answer is free of it. `assumption.rest_on` is refused for an assumption already answered differently. When a different answer is given, the reply lists every product revision whose lineage rests on the assumption, oldest first, and every product revision that holds one of those as a sub-assembly.

On replay, a result's kind of truth must fit its method: a hub result takes the truth of its check, otherwise analysis is `simulated`, inspection and test are `measured` and demonstration is `reported`. A result typed in as `uncertain` is refused. A structural check is `uncertain`, naming the parts, when its feature name is on more than one part revision of the product revision.

Step 5 is in `crates/harness-core/src/design.rs` and `crates/harness-core/src/hub/design_commands.rs`, with the process runner in `crates/harness-cli/src/worker.rs`, the default SolidCraft worker in `python/workers/solidcraft_worker.py` and a build123d worker in `python/workers/build123d_worker.py`. Its proof is in `crates/harness-geometry/tests/design.rs` (a stand-in worker and the real geometry worker) and `crates/harness-cli/tests/design.rs` (a worker run as a process, and the macOS sandbox).

| Command | `lsh` form | What it does |
|---|---|---|
| `design.submit` | `lsh --design-worker <worker.json> design submit <spec.json> --source <folder>` | The hub stores every source file, runs the declared worker on them, and makes a part revision from each file the worker produced. Each revision names its geometry and its source tree. The geometry worker measures each output and compares it with the prediction. Saved again with nothing changed, the reply names the submission already recorded and nothing is added |
| `design.submit` (exact) | `lsh design submit <spec.json> --exact <name>=<file.step>` | Takes exact geometry with no recipe. Labelled as such; no parameters, no rebuild |
| `design.rebuild` | `lsh --design-worker <worker.json> design rebuild <digest>` | Runs the worker again from the stored source and parameters and records whether the same bytes came out. The digest is a submission, a design proposal, or a part revision that either of them made or that was derived from it with the same source and geometry. Exit code 3 when they did not |
| `design.show` | `lsh design show <submission>` | The submission with its outputs, measurements, findings and rebuild checks |
| `design.context` | `lsh design context <part> [--revision <digest>]` | Read-only snapshot of a part's current revision, SolidCraft design JSON (when present), body names, measurements, DFM findings, open questions, current quote, simulated FieldCraft results and outstanding requests |
| `design.preflight` | `lsh --design-worker <worker.json> design preflight --source <file-or-dir> --base <digest>` | Validates `base` (refusing stale bases before invoking the worker), rebuilds in memory, inspects geometry, runs DFM and estimates NZD ex-GST / incl-GST pricing without writing any revision or event |
| `design.propose` | `lsh --design-worker <worker.json> design propose <part> --source <file-or-dir> --base <digest> --rationale <text> [--parameters <file>] [--predictions <file>]` | Rebuilds, compares optional geometry predictions with hub measurements, and records a non-current child with DFM findings and NZD ex-GST / incl-GST estimate deltas where comparable |
| `design.adopt` | `lsh design adopt <proposal>` | A named person makes a pending proposal current only if its base is still current |
| `design.decline` | `lsh design decline <proposal> [--reason <text>]` | Closes a pending proposal without changing the current revision |
| `design.changes` | `lsh design changes --after-seq <cursor> [--part <part>]` | Pages through revisions, proposals, adoptions, declines and design requests by tenant log sequence |

The [Design tab lifecycle and feed contract](23-design-tab.md#checked-proposals-and-change-feed-d42) describes the verification report, estimate deltas and cursor.

The spec file names `entry`, `parameters` (each with a value, a unit and an optional range), `outputs` (output name to part id), `materials` and `quantities` (per output) and `predictions` (volume and bounding box per output).

**An edit keeps what its base had, unless it says otherwise.** This holds for `design.submit`, `design.preflight` and `design.propose`:

- Parameters left out are those the base was built with. A list changes the ones it names, and drops one given as `null`. An empty list means none, which is what the Mac app sends, since its editor has applied them to the design.
- A material or quantity left out is the base revision's; `null` means none.
- The reply names what was inherited, in its summary and in `inherited`, and a finding names each parameter of the base that the edit leaves out.
- When the outputs of one submission were last built with different parameters, none can be inherited and the hub asks for them.

 `--claim <name>=<file>` sends the agent's own copy of an output; it must equal the rebuild or the submission is refused. Giving one output twice with `--exact` or `--claim`, or `entry` together with `--exact`, is refused. A source folder with a link in it, anything in it that is not a regular file (a pipe, a socket or a device), more than 64 files or more than 4 MiB is refused.

Both the spec and the gateway's `design.submit` require `base_revisions`, with exactly one entry per output: the part revision the edits were based on, or `null` if the part has no revisions. For example, a first save can use `"outputs": {"plate": "plate"}, "base_revisions": {"plate": null}`. A stale base refuses the entire submission before the rebuild and identifies the current revision. Review that revision and reconcile changes before resubmitting. Use the output revisions in a successful reply as the bases for the next edit.

What else the hub refuses on a submission, when planned and on replay: no outputs or more than 64; an output name outside `[A-Za-z0-9_-]{1,64}`; two outputs for one part; more than 64 parameters; a parameter unit over 256 bytes; parameters sent with exact geometry. The three size limits (64 outputs, 64 parameters, a 256-byte unit) are checked when planned only, so a lower limit later does not stop an older log from reading. When a geometry worker is configured, an output that is not STEP at all (no ISO-10303-21 header, or text the worker cannot parse) is refused and nothing is stored. STEP that the worker cannot read or measure is stored. A prediction that could not be compared (no geometry worker, the worker could not read or measure the output, the worker gave no measurement, or a figure cannot be held exactly) is stored with the finding `Output X: not measured (...)`, and `predictions_hold` is false. A rebuild checks every path of the stored source tree, its file count and its byte limit before anything reaches the worker. The build123d worker converts a parameter in `mm`, `cm`, `m` or `in` to millimetres and passes `deg` through; any other unit makes the worker stop before the script runs.

**The worker is declared, not built in.** A JSON file declares it, and `lsh` loads it only for `design submit --source`, `design rebuild`, `design preflight`, `assembly check`, `assembly import`, `serve-mcp` and `serve-http`. Any other command, such as `product create`, `state` or `verify`, does not read a declaration, so a bad one does not stop it. The contract is small on purpose: any CAD scripting library, or a later kind of generator, fits behind it. The hub writes the source into a fresh work area, runs the command with the work area added as its last argument and a cleared environment (`PATH` is `/usr/bin:/bin`; `HOME` and `TMPDIR` are a folder inside the work area; `PYTHONDONTWRITEBYTECODE` is `1` and `PYTHONHASHSEED` is `0`, so a rebuild writes the same bytes), and reads back `out/<name>.step`. A worker that fails is refused with the last line it wrote on standard error. That line is read from a file handle `lsh` itself holds, so a worker that swaps its `stderr.txt` for a link or a pipe cannot change what the refusal says.

What a declaration holds, and how the recorded version is formed:

- `name`, `version` and `command` are required, and `timeout_seconds` must not be zero. A sandboxed worker's program must be an absolute path.
- `pin` is optional: files whose contents go into the version, such as the worker's script. Paths in the declaration are relative to the declaration file.
- `read` is optional: further folders a sandboxed worker may read. An entry that is `/`, `/usr`, the home folder or above it, or the temporary folder or above it, is refused.
- `sandbox` is `macos`, `linux` or `none`. `macos` is refused on any other system, and `linux` on any system but Linux. `linux` is also refused when the kernel has no Landlock of version 3 or later (Linux 6.2) enabled, or the processor is not x86_64 or aarch64. The refusal says why.
- The recorded version is the declared `version`, or `<version>+<short digest>` when there is anything to hash. The digest covers the pinned files, the program (unless it is under `/bin`, `/sbin`, `/usr/bin`, `/usr/sbin`, `/usr/libexec` or `/System`) and every argument that is an absolute path to an existing file.
- The digest is worked out again before each run, and the hub records the version it worked out for that run. A pinned file that changed since the declaration was loaded is refused, with the advice to start `lsh` again. A pinned or named file that cannot be read is refused with its path.
- A file named by its full path in the command but not pinned is no longer refused. It goes into the version instead.

What a sandboxed worker may read (the profile denies everything else; it is in `crates/harness-cli/src/worker.rs`):

- Everything under `/System/Library`, `/System/Cryptexes`, `/System/Volumes/Preboot/Cryptexes`, `/usr/lib` and `/bin`. Not the rest of `/System`, and not `/usr/share` or `/Library/Fonts`.
- Everything under the interpreter's install, and under the virtual environment the program is named in (a folder that holds `pyvenv.cfg`), and under each `read` folder.
- The work area.
- The pinned files, the absolute files the command names, and a listing of each of their folders.
- The path `/` itself, `/dev/null`, `/dev/random`, `/dev/urandom` and `/private/var/select/sh`.
- A look at each folder above any of these (to see that it is there), but not a listing of it, and a look at `/var`, `/tmp` and `/etc`, the top-level links that lead into `/private`.

What a sandboxed worker may run, by exact path only:

- Its own program, as named and as resolved.
- A framework Python's `Python.app` program.
- The shell that `/private/var/select/sh` names.
- `/bin/sh`, `cp`, `cat`, `ls`, `rm`, `ln` and `sleep`.
- Nothing else. The rest of `/bin`, `launchctl` among it, is shut.

Where a sandboxed worker may write:

- Inside the work area, `<temporary folder>/lsh-worker-<process id>-<time>-<run number>/work`, created with mode 0700. The work folder itself is the exception: the profile denies writes to that path, so a worker cannot remove, rename or change the mode of `work`, or put a link in its place. Creating, writing and renaming inside it work.
- `/dev/null`.
- Nowhere else, and it has no network.

The Linux sandbox (`"sandbox": "linux"`, in `crates/harness-cli/src/sandbox_linux.rs`) gives the same rules with Landlock and a seccomp filter. `lsh` applies both to a thread of its own made for the purpose, and that thread starts the worker, so the rest of `lsh` is not restricted and no `unsafe` code is needed. Where it differs from the macOS profile:

- It reads `/lib`, `/lib32`, `/lib64`, `/usr/lib`, `/usr/lib32`, `/usr/lib64`, `/usr/share/zoneinfo` and `/sys/devices/system/cpu` in place of the macOS system folders. Of `/etc` it reads only `ld.so.cache`, `ld.so.preload`, `localtime`, `passwd`, `group`, `nsswitch.conf` and the `python*` folders. Of `/dev` it reads `random`, `urandom` and `zero`, and reads and writes `null`.
- It does not read `/proc`. On Linux 6.18 a worker in the sandbox could read the environment of `lsh` and of every process of the same user there, although Landlock refused to let it trace them.
- A listing of a pinned or named file's folder also lists the folders below it. Their files stay shut.
- Each program it may run, and the program loader that program names, may run. Nothing in the work area may run.
- In the work area it may make files, folders, links and pipes, but not devices.
- It has no sockets at all, so no network. `socket` and io_uring fail.
- The filter also refuses the calls that matter most when a worker runs as root: loading or removing a kernel module, rebooting, `kexec`, mounting, `chroot` and `pivot_root`, swap, BPF, perf events, keyrings, the kernel log, quotas, setting the clock or host name, and the x86 I/O ports. It refuses tracing or reading another process's memory, opening a file by its handle, and making a namespace (`unshare`, `setns`, and `clone` with a namespace flag). `clone3` fails as if the kernel had none, so the C library uses `clone`, whose flags the filter reads. A unit test runs the filter on each of these calls; only `unshare`, `ptrace` and threads were tried in a worker.
- When `lsh` loads a declaration that says `linux`, it applies the sandbox to a thread made for the purpose, which then ends. A kernel that cannot apply it is found then, not when the worker runs.
- Changing a file's mode does nothing: the call reports success and nothing changes. Copying tools change modes as they copy, and a mode changed outside the work area could lock `lsh` out of its own files. Changing an owner or an extended attribute is refused. A file's times can still be changed.
- It cannot trace or signal a process outside the sandbox: on Linux 6.18 both were refused for `lsh`. Signals are kept in only where the kernel has Landlock of version 6 (Linux 6.12); on an older kernel a worker can signal any process of the same user.

How its outputs are taken:

- After the worker has ended and its process group is killed, `out` is moved to a folder beside the work area, `held`, where the profile gives the worker no write access. It must be a real folder and not a link to one.
- `lsh` records the work folder's device and inode when it makes the folder. Just before it moves `out`, it looks at the folder again without following links and requires a folder with the same device and inode. If the folder was replaced, the outputs are not taken and the refusal says "its work folder was replaced while it ran". This holds for a worker declared `"sandbox": "none"` too, and what a replacing link points to is left alone.
- Each file is looked at without following links, then opened without following links and without waiting on a pipe. The file opened must be the one looked at (same device and inode), and it must be a regular file. A link, a pipe or a device is refused.
- A STEP output may be 64 MiB at most, a report 32 MiB. There are at most 64 outputs.

How it is stopped:

- The worker leads its own process group. The hub kills the whole group on a timeout, and again after a normal exit, before it reads anything.
- A Ctrl-C or TERM sent to `lsh` does not reach that group, so each run also starts a small shell, the sentinel, in a group of its own, holding a pipe to `lsh`. If `lsh` ends for any reason, including KILL or a crash, and has not said the run is done, the sentinel kills the worker's group and removes the whole area. This is tested for Ctrl-C and TERM in `crates/harness-cli/tests/design.rs`.
- The worker's program starts only once the sentinel knows its group. A shell waits on a pipe for a line (any line starts it; `lsh` sends `go`), and `lsh` sends it after it has told the sentinel. If `lsh` dies first, the pipe closes and the program never runs. A unit test shows this. Before it starts the program, the shell sets the file-size limit with `ulimit -f 131074`.
- **File size.** A file the worker writes is limited by that `ulimit`: on macOS, whose `/bin/sh` counts 1,024-byte blocks, 128 MiB and 2 KiB; where the shell counts 512-byte blocks, as POSIX says, 64 MiB and 1 KiB (that case was not run). The limit lies above the 64 MiB and 32 MiB output limits, so a file cut short at the limit is refused as too large, never read as complete. A worker killed for it is reported as stopped "for writing a file past its size limit". CPython ignores the signal and gets "File too large" instead.
- **Area size.** Every 250 ms `lsh` walks the work area without following links. It stops the worker's group when the area has grown by more than 1 GiB or 100,000 entries beyond what `lsh` put in it, and when the worker made a folder that `lsh` cannot list.
- **Time.** A `timeout_seconds` too large for the clock to count is refused before the worker starts. If `lsh` cannot ask whether the worker ended, it stops the group, waits and refuses.
- **Clean-up.** If removing the work area fails, `lsh` gives every real folder in it that lacks owner access mode 0700, without following links, and removes it again. The sentinel runs `chmod -R u+rwx` before it removes the area.

Installs that `lsh` refuses unless a `read` entry covers them:

- A folder straight under the home folder (`~/.cargo`, `~/.local`).
- `/usr/local` and `/opt/homebrew`.
- Any folder that holds `var` or `etc`. A framework Python, and a virtual environment that holds `etc` (as Jupyter makes), must therefore list the install folder itself, or a folder above it, under `read`. A folder inside the install is not enough.
- The refusal says "list the install folder <path> itself, or a folder above it, under \"read\" (a folder inside it is not enough)", and names the folder it holds as "a folder named etc" or "a folder named var".
- A program that is not in a `bin` folder, and a system program, gets no install: its program file alone can be read and run.

A worker declared with `"sandbox": "none"` still runs, and every submission it makes records that and carries a finding.

SolidCraft is the default design worker ([docs/05](05-geometry-and-cad.md)). Its declaration is `python/workers/solidcraft-worker.example.json`, and a submission's source is a `script` source whose entry is a SolidCraft design (`.sc`, or `.json` starting `"format": "solidcraft/N"`, which is what SolidCraft's browser editor gives for the [Design tab](23-design-tab.md)) or a SolidCraft command script (`.json`, `{"commands": [...]}`). A `.sc` design is a recipe the worker rebuilds, which is what `script` means, so there is no separate source kind for it. The SolidCraft worker:

- refuses any binary but the standalone `solidcraft-cli` 0.68.0 for Linux x86_64 or for macOS on Apple silicon, by its SHA-256, so the recorded version names the engine that ran;
- sets each parameter on the design's own parameters, as `<value> <unit>` for `mm`, `cm`, `m`, `in` and `deg` and as a bare number for `count` and `ratio`. Any other unit, or a value that is not a decimal number, stops it before SolidCraft runs. SolidCraft refuses a parameter the design does not have and a value of the wrong kind, such as an angle for a length;
- writes one STEP file per body, named by the body. It refuses a design with no bodies, a body that is not a closed solid, two bodies with one name (ignoring case, since a Mac's file system does), and a name outside `[A-Za-z0-9_-]{1,64}`;
- runs SolidCraft in a fresh copy of the submission's `source/` folder for each pass, so a relative file name in a command script is a submitted file and a file one pass saves is never read by the next. A command script that names an absolute path, a home folder, a parent folder (`..`), a URL or a backslash outside a comment, description, label, note or title, or that calls a command outside the design (`plugin.*`, `storage.*`, `settings.*`, `config.*`, the app's windows and panels, by `command` or `id`, in any case), is refused before SolidCraft runs;
- refuses a `count` or `ratio` for a parameter the design gives a unit, which SolidCraft would otherwise read in that unit.

These checks cover command scripts only; a design, `.sc` or JSON, is evaluated as it is. The worker is not a sandbox, so it is for one tenant or for source someone has read: `lsh serve-http` refuses to start when its credentials name more than one tenant and the design worker is declared `"sandbox": "none"`. It also refuses a worker declared `"sandbox": "none"` for one tenant, unless it is given `--allow-unsandboxed-workers`, which is for local development only. A one-tenant server with that worker runs source with its account's permissions, so that account and its `--root` should hold only that tenant's files; the check cannot see this.

SolidCraft's measurements are not used: the hub's own STEP reader measures each output against the submission's predictions, as for any worker. The shipped declaration has `"sandbox": "none"`, so its submissions carry the unsandboxed finding. `python/tests/test_solidcraft_design_worker.py` runs the real engine where `LSH_SOLIDCRAFT_TEST_BIN` is set, which CI does: a two-body design rebuilt at 1 in and at 25.4 mm gives the same bytes, a command script rebuilds, an angle for a length is refused, and `lsh design submit` and `design rebuild` with the declaration measure both bodies and hold their predictions.

The build123d worker converts a parameter in `mm`, `cm`, `m` or `in` to millimetres, passes `deg` through, and takes `count` and `ratio` as bare numbers. Any other unit makes the worker stop before the script runs. It stays for scripts written in build123d; the assembly worker still uses build123d.

What was run by hand on 2026-12-05, at commit `df11330` (the last change to the worker runner before the merge that gave `5125972`), on one Mac, with the interpreter `~/projects/z1-cad/.venv/bin/python` and build123d 0.11.1, both workers in the macOS sandbox, declared with absolute paths and pins:

- `design submit` of a plate with a hole (100 by 60 by 10 mm) exited 0 with the worker marked sandboxed, and measured 100 by 60 by 10 mm and 56,858.407346 mm3.
- `design rebuild` gave the same files.
- `assembly check` of two such plates placed 5 mm apart in height gave `completeness` passed (2 lines placed), `interference` failed with 28,429.204 mm3 shared (half a plate), and `mass` uncertain (no material). It exited 3.
- `assembly import` of a STEP assembly of three instances of two distinct parts gave two lines, quantities 2 and 1.
- The worker's standard error showed two warnings that did not stop it: one from `joblib` about serial mode, and one that `/Library/Fonts` was not permitted. The system log showed no sandbox denials, so the claim that the profile is enough rests on these runs succeeding.

This is not in the automated tests, because the test machines have no build123d, and the sandbox is still not audited. The tests that need build123d are skipped where it is not installed. An earlier hand run on 2026-12-02, before the profile denied by default, rebuilt a two-part script in the sandbox, measured the same plate, gave byte-identical files on a second rebuild, and was refused both a write outside the work area and a network connection. The build123d worker fixes the export time in the STEP header, which is what makes the bytes repeat.

Step 6 is in `crates/harness-core/src/assembly.rs` and `crates/harness-core/src/hub/assembly_commands.rs`, with the process runner in `crates/harness-cli/src/worker.rs` and a build123d worker in `python/workers/assembly_worker.py`. Its proof is in `crates/harness-core/tests/assembly.rs` (a stand-in worker that understands boxes with holes), `crates/harness-cli/tests/design.rs` (a worker run as a process) and `python/tests/test_assembly_worker.py` (the real worker, skipped where build123d is not installed).

**The worker reports facts; the hub decides.** An assembly worker returns each part's volume and validity, the holes of each placed instance (a point on the axis, its direction, diameter and length), and the volume each pair of instances shares. It gives no verdict. Every pass or fail is computed in the hub from those facts, and the facts are stored as the evidence of the run.

A line may carry `placements`: one per item, each a position in millimetres and an optional rotation. Leaving them out is allowed and changes no existing hash. A rotation that is a mirror image is refused: model the mirrored part as its own part.

| Command | `lsh` form | What it does |
|---|---|---|
| `interface.define` | `lsh assembly interface <interface.json>` | Declares how two lines meet: side `a` has clearance holes, side `b` has the holes they continue into, and `holes` says how many pairs line up. An optional fastener names the screw line and the least thread engagement. It names lines by designator, so it holds across product revisions. A new interface is open to staff; on a product in a design class an agent needs effective level D1 or above, as for recording a revision. While the product has no revision, a new interface may name any lines, so interfaces can be agreed before design. Once the product has a revision, a new interface must name lines that its latest revision, or the variant a study chose, holds. That rule is checked when planned and on replay. Redefining an interface that exists needs a named person, checked when the command runs, before anything is written, and on replay |
| `assembly.check` | `lsh --assembly-worker <worker.json> --shop <tenant> assembly check <revision>` | Runs the checks below on one product revision and records each result, with a digest of the product's interfaces at that time. Exit code 3 when not all pass. A check whose interfaces changed since is out of date, and the `prototype` gate refuses it. An interface whose two lines are not both in the revision does not apply to that revision. It gives that revision no result, and the reply names it under `interfaces_left_out` and in a finding |
| `assembly.show` | `lsh assembly show <revision>` | The latest check run of a revision, with `current`: false, and a finding, when the product's interfaces changed after it was run |
| `assembly.import_step` | `lsh --assembly-worker <worker.json> assembly import <product> <file.step>` | Makes a product revision from a STEP assembly: one line per distinct part, the quantity from the number of copies, and a placement for each copy. Parts are matched by geometry, so copies under different names are one line, and geometry already recorded is the same part again. When more than one part revision has that geometry, the line names the revision the parent's line holds, else the latest revision of that part, else the lowest digest. A kept line keeps its route and note from the parent line. The change level and the change reason are checked before the worker reads the file. A re-import keeps the designator of the parent line that holds the exact part revision, else of a parent line that holds the same part. New parts get designators that no revision of the product has used and no interface names. It lists the parent's lines it did not carry over under `not_carried_over`. Lines are ordered by designator, and designators keep three digits, so more than 999 parts import |

| Check | Passes when | Uncertain when |
|---|---|---|
| `completeness` | Every part line is exact geometry and has a placement per item | Something was not checked: a line is not placed, a part is not exact geometry, or the hub cannot check the line (a sub-assembly, which is not opened; a catalogue item, which has no geometry; an external file, which is not read). Also when nothing was placed. The finding names each reason first, then the lines, in the form `Not checked: not placed: A2; not exact geometry: X; the hub cannot check this line: F1 (a catalogue item, with no geometry)` |
| `interference` | No two placed instances share more than 0.001 mm3, and every part is a valid solid | Nothing clashes among the placed items but some line was not checked, for the reasons above. A clash or an invalid solid fails even then |
| `interface:<name>` | The number of hole pairs in line between the two sides equals what the interface declares. Two holes are in line when their axes are parallel and within 0.05 mm. Cylinders on one axis of one part are one hole, so a counterbored hole counts once. Where more pairs are in line than declared, an interface with a fastener takes those whose diameters suit its screw, and one without takes those no screwed interface took, so screws and dowels between the same two parts are two interfaces | A side is not a placed part with exact geometry. An interface that names a line the revision lacks is left out and gives no result |
| `fastener:<name>` | For every pair, worked out from the stack along its axis: the clearance hole is within the listed range for the thread; the hole the screw enters is the core of that thread, by the pitch the `thread` attribute states (`M8x1.25` or `M8x1,25`) or the coarse one; the head sits on the first step it does not fit in, so on the face or on the floor of a recess wide enough for it, whatever narrower steps lie below; from there the screw reaches at least the declared length into the thread and no further than the hole goes; everything it passes on the way is a hole of a placed part; and no other placed part lies where the head goes. The finding gives the length engaged. And the screw line has enough screws for the hole pairs of every interface of the product that names it (two interfaces on one screw line need screws for both) | The hole pattern did not match; the screw line is not counted in whole items (unit `each`), so the number of screws is not known; something between the two holes is not a hole of a placed part (a gap, a spacer that is not placed, or solid metal), beyond what a chamfer takes; the hole is wider than the thread's core and narrower than one that holds nothing; the screw is countersunk, or nothing says what head it has (give the catalogue item its standard, such as ISO 4762, or a `head` attribute, such as `cap` or `hex`); a recess may or may not take its head, which is judged by size for a cap screw only; another placed part has a narrower hole where the head would sit (redefine the interface with the outermost part as side `a`); the screw has no `thread` or `length` attribute, or its length is in a unit the hub does not read (the finding names the unit: lengths are read in `mm`, `MM`, `cm`, `CM` and `m`; `Mm` is not read); the thread size has no listed clearance hole |
| `mass` | Every line's mass is known: part volume times the density the shop price book declares for the revision's material, and each catalogue item's `mass` attribute | A part has no material or no declared density, a catalogue item has no mass, a line is a sub-assembly or an external file, a line is not a whole count, a catalogue item's mass is in a unit the hub does not read (the finding names the unit: masses are read in `mg`, `g`, `G`, `kg` and `KG`; `Mg` and `MG` are not read), or the total is too large to hold (then `mass_g` is null) |

Three more requirement checks read the latest assembly run of the exact revision: `no_interference`, `interfaces_match` and `mass_at_most`. With no run recorded for that revision, or one from before the product's interfaces last changed, they are uncertain. `interfaces_match` is judged on the interfaces that apply to the revision, that is, on every `interface:` and `fastener:` result of the run. It fails when any of them failed, passes when all passed, and is uncertain when none failed and one is uncertain, or when none applies. Its finding names every joint that did not pass, failed ones first. An interface left out of the run is not counted (see [limits of assembly](#limits-of-assembly)).

**`lsh verify` judges the stored facts again.** Reading the log cannot, since the facts are a stored file. `verify` refuses an assembly check recorded as anything but failed where the facts show a clash or a solid that is not valid. For a check by today's rules it also works out completeness, interference and, while the product's interfaces are those it was judged against, every joint, and refuses another outcome. The mass is not worked out again, because its densities are in the shop's price book. A structural record is compared with its stored report in the same way.

Also refused or bounded here. A worker's facts are refused when a hole axis is more than 0.001 off unit length or a hole origin is not finite, or when a part or overlap volume is negative or not finite (a not-a-number overlap used to read as no clash). Hole axes are made unit vectors before pairing, and the facts are stored as the worker reported them. A replay refuses a recorded check with no results, and a recorded interface digest that is present and is not the product's interface set at that point in the log. A check recorded with no interface digest replays, and is out of date once the product has interfaces. Findings that list lines or pairs are cut at 1,024 bytes on a character boundary and end with how many more there were. Mass is rounded to the nearest milligram and uses checked arithmetic. A part revision counts as exact geometry when it is a design-submission output or an import, whatever media type its bytes were first stored under; a revision made by hand counts only when its geometry is stored as STEP.

A design submission may now state a material per output, so a rebuilt part can be weighed.

What was run by hand on 2026-12-02, on one Mac, at an older commit, through `lsh` with both workers in the macOS sandbox and build123d 0.11.1: a base and a cover written as one build123d script, with four M5 screws. This is a record of that run. At the current code the same sound case gives `completeness` and `interference` as uncertain, because the bought screw line cannot be checked, so it does not pass on its own (see the `prototype` gate under step 9).

| Case | Result |
|---|---|
| Sound: cover resting on the base, M5 x 16 screws | All five checks passed. Mass 362.338 g, the hand answer for the two volumes at 2,700 kg/m3 plus four 2.5 g screws |
| Planted clash: cover sunk 2 mm | `interference` failed: 11,809.934 mm3 shared, the hand answer for 2 mm of the plate less four holes |
| Planted short screw: M5 x 12 | `fastener` failed: 2 mm engaged where 5 is needed |
| Planted wrong pattern: base holes 2 mm closer | `interface` failed: 0 of 4 pairs in line. `fastener` was uncertain, not passed |
| A STEP assembly of one base and three stacked covers | Imported as two lines, quantities 1 and 3, and passed `completeness` and `interference` |

Step 7 is in `crates/harness-core/src/study.rs`, with its proof in `crates/harness-core/tests/study.rs` and one test in `crates/harness-cli/tests/cli.rs`.

| Command | `lsh` form | What it does |
|---|---|---|
| `study.open` | `lsh study open <id> <study.json>` | Opens a study: the product, the question, the fixed requirements, the measures to rank by (most important first) and the budget |
| `study.add_candidate` | `lsh study add <id> <revision> [--note <text>] [--worker-seconds <n>] [--model-cents <n>]` | Adds a product revision as a candidate. A flag is required when the study budgets that figure: `--worker-seconds` for a worker-time limit, `--model-cents` for a model-spend limit. The hub refuses the candidate without it, from `lsh` and from the gateway (`worker_seconds`, `model_cents`). The hub runs each fixed requirement's check on it, records each result, and computes each measure. The reply says whether it will be ranked, and why not A revision is a candidate once, judged by what is known then: to judge the same lines again, for example once a price is recorded, record them as a new revision and add that |
| `study.conclude` | `lsh study conclude <id> [--out <packet.md>]` | Ranks the candidates, names the finalists, stores the review packet and closes the study. `--out` behaves as described under the import and export rules |
| `study.choose` | `lsh study choose <id> <revision>` | A named person picks one of the finalists. The product's next revision goes on from it, whatever variants were recorded after it; the reply says so, or that the product was revised outside the study since and goes on from its latest revision |
| `study.show` | `lsh study show <id>` | The candidates, the ranking so far and the budget used |

How a candidate is judged, all by the hub when it is added:

- **Gates.** A fixed requirement is a confirmed requirement of the product with a check the hub runs. A candidate that does not pass every one is kept on record with the reason and is not ranked. A check that is uncertain does not pass.
- **Measures built:** `cost_at` a build quantity (the complete cost to buy, ex GST), `lead_time_at` a build quantity (not known while any line is costed from a stale offer, as the lead-time check decides), `mass` (from the latest assembly check, when it is current) and `distinct_items`. Each is declared with `lower` or `higher` is better. A candidate with a measure the hub cannot compute, such as a cost with an unpriced line, is not ranked.
- **An assumption answered differently** under a candidate means it is not ranked. An open assumption does not stop ranking; the packet lists it.
- **Ranking** is by the measures in their declared order, then by hash, so it never depends on the order candidates arrived. **Finalists** are the ranked candidates that no other candidate beats on every measure.
- **The conclusion is checked on replay:** it must be exactly what the recorded evaluations give. So is each candidate: its gates are the study's fixed requirements in order, its measures are the study's measures in order, it is ranked only when every gate passed and every value is known, and each gate equals the latest hub result for that requirement on that revision. The wall-time limit is judged at the time the event was written. Measure values themselves cannot be computed again on replay.
- **A withdrawn fixed requirement stops the study.** `study.add_candidate` refuses with a message saying which requirement was withdrawn, and to conclude the study and open a new one.
- **Reported spend that is too large to add up is refused.** `study.show` prints null for a total that does not fit.

The budget has no default. A study states the most candidates it takes and how many minutes it stays open, and may limit worker time and model spend. The hub counts candidates and time itself. Worker time and model spend are summed from what callers report with each candidate, and are labelled as reported. A figure left out counts as 0 only when the study has no such budget (see [limits of studies](#limits-of-studies)).

The review packet is Markdown generated by the hub from records, stored as an artifact. Its sections, in order: what is not proven; the finalists side by side with their measures; each finalist's verification matrix; open questions and assumptions; the candidates not ranked, with why; the full ranking. "What is not proven" always says that costs are from offers and quotes, not money paid, and for each finalist names every requirement not verified by measurement, each open assumption, whether a unit was built (a build started but not finished is named as such), and whether an assembly check ran and what it left uncertain. For each finalist it also gives the time its figures were computed, printed as a UTC date and time beside the milliseconds, and lists any measure that now computes to another value or can no longer be computed; the ranking is not changed. A finalist that rests on an assumption since answered differently says so, with the question, what was assumed and the answer. A finalist whose latest assembly check ran before the product's interfaces last changed says that the check is out of date. A cost measure in the finalists table and in the "was ... when it was added" line is shown in dollars ex GST with incl GST alongside at the sourcing policy's rate; the column heading is still the measure's stored name, `cost_at_N_cents_ex_gst`, over those dollar cells (see [limits of studies](#limits-of-studies)). Text taken from records is put on one line with Markdown characters escaped, so a record cannot add a heading, a row or a bullet to the packet. Each open-question bullet starts with the fixed word "Question:". Two open assumptions that ask one question and assume different answers are both listed.

Step 8 is in `crates/harness-core/src/verification.rs` (structural records and checks), `crates/harness-core/src/research.rs` and `state.rs` (the `design` subject), the hub in `crates/harness-core/src/hub.rs`, and the agent side in `python/lightspeed_agent/fieldcraft.py`. Its proof is in `crates/harness-core/tests/structure.rs`, one test in `crates/harness-cli/tests/cli.rs` and `python/tests/test_fieldcraft.py`. The Python tests use the stand-in FieldCraft engine those tests already had (see [limits of proof](#limits-of-proof)).

| Command | `lsh` form | What it does |
|---|---|---|
| `research.open_experiment` with subject `design` | `lsh research open <id> <spec.json>` | Opens an R&D experiment whose arms are design variants. An arm may name `part_revision` or `product_revision`; each must be a revision this tenant holds, or the experiment is refused. The verdict rule is unchanged |
| `research.promote_practice` | `lsh research promote <id> --arm <arm> --practice <id> --statement <text>` | Promotes a supported design arm to a practice with subject `design`, labelled measured or simulated by its trials |
| (read) | `lsh research practices --subject design --condition <key=value>` | The design practices in force for those conditions |
| (agent side) | `python -m lightspeed_agent.fieldcraft --fieldcraft <cli> structure --root <dir> --tenant <t> --actor <a> <product-revision> <block.json>` | Runs the known-answer checks, simulates the declared block, stores the report and asks the hub to read it. The block's `revision` is the part revision digest. Nothing is stored when the known answers fail |
| `verification.record_structural` | `lsh requirement structural <product-revision> <report-digest>` | The hub reads the stored FieldCraft report and records the part revision, feature, engine name, version and hash, whether the mesh converged, and the measurements as exact decimals |

The hub refuses a report, and writes nothing, when it is not JSON of the report's shape, its evidence is not `simulated`, its known-answer checks did not pass, it names no known-answer case, or its `spec.revision` is not a part revision on the product revision (through all sub-assemblies). The no-case refusal is made when the command is planned; replay does not read the report again. A report whose mesh did not converge is recorded, marked not converged.

Two hub checks read the latest structural record for the exact product revision and the named feature: `deflection_at_most` (how far the loaded face that moved most moved, in mm; each loaded face is judged by its own movement, so a clamp force cannot hide what the cut does) and `first_frequency_at_least` (in Hz). With no record they are uncertain and say to run the FieldCraft worker; with an unconverged record they are uncertain. Their results are labelled `simulated`, not `inferred`, and each finding names the engine and version and says the result is simulated and not yet qualified against a measured cut. Results from the other hub checks stay `inferred`. When the feature name is on more than one part revision of the product revision, both checks are uncertain and name the parts. A structural record written after a result was recorded makes that result stale in the matrix.

Step 9 is in `crates/harness-core/src/gate.rs`, with its proof in `crates/harness-core/tests/gate.rs`, one test in `crates/harness-geometry/tests/phase2.rs` (the `production` conditions of a made line, met by real part pipeline records) and one in `crates/harness-cli/tests/cli.rs`. The tests were run; nothing was tried on a real product.

| Command | `lsh` form | What it does |
|---|---|---|
| `gate.check` | `lsh gate check <revision> <level>` | Reads only. Lists every condition of the gate for that exact revision: `met`, and `missing` with a stable key, the text of what to do next and whether a person may accept it. Exit code 3 when something is missing |
| `gate.accept` | `lsh gate accept <revision> <level> --finding <key> --reason <text>` | A named person accepts one missing finding. Only a finding the hub reports now and marks acceptable |
| `gate.pass` | `lsh gate pass <revision> <level>` | A named person records the gate as passed. Refused with anything missing. There is no force option |
| `gate.show` | `lsh gate show <product or revision>` | The level each revision passed (`holds`) and the highest that still stands (`stands_at`), who passed each level and when, whether each still stands and why not, the acceptances and the change that made the revision |
| `product.impact` | `lsh product impact <from> <to>` | Reads only. What a change from one revision to another makes stale, computed from hashes |
| (change reason) | `--reason <text>` and `--closes <key>` (repeatable) on `lsh product revise`, `product update`, `product import` and `assembly import` | Required once the product is baselined, until a change from that baseline is recorded (see Change below). Recorded as its own record that names the old and the new revision, so revision hashes do not change |

Levels are `concept`, `prototype`, `pilot` and `production`, passed in that order. A level is held by one exact product revision and never carries to another. What the hub requires, from records for these exact hashes:

| Level | Conditions, with the key of each when missing |
|---|---|
| every level | The level before it is held by this exact revision (`level:<level>:not_passed`) and would still pass now (`level:<level>:lapsed`, with the causes). No assumption under the revision, or under a sub-assembly nested in it, is open (`assumption:<digest>:open`) or was answered differently (`assumption:<digest>:answered_differently`) |
| `concept` | At least one confirmed, not withdrawn requirement (`requirements:none_confirmed`). For each part revision on the revision, through sub-assemblies, that came from a script submission: the latest `design.rebuild` gave the same files (`submission:<digest>:rebuild_differs`); the same for one that came from an adopted design proposal (`proposal:<digest>:rebuild_differs`). No part revision is a design proposal that was declined or that nobody has adopted (`part:<revision>:not_adopted`). A script submission with no later rebuild is met, because the hub's worker rebuilt it when it was submitted. Exact geometry is met as "not rebuilt", and a part with no submission as "imported, not rebuilt". The revision has a line by construction |
| `prototype` | The latest assembly check of this exact revision exists (`assembly:not_checked`) and is current, meaning the product's interfaces have not changed since it ran (`assembly:out_of_date`: run the check again; it blocks and cannot be accepted). None of its checks failed (`assembly:<check>:failed` blocks). An uncertain check is `assembly:<check>:uncertain`. Whether a named person may accept it is decided from the reasons the check recorded: `completeness` and `interference` only when the only reason is lines the hub cannot open (a sub-assembly, a catalogue item or an external file) and at least one instance was placed and checked; `mass` only when the only reason is lines with no known mass, not a total too large to hold; an interface or fastener check never; a check recorded before the reasons were kept never. So a revision that holds a bought screw line, a catalogue item, an external file or a sub-assembly, and also has a placed part, passes `prototype` only after a named person accepts those findings. A revision with nothing placed, a part line that is not placed, or a part that is not exact geometry cannot pass `prototype` by acceptance. The cost to buy one has no unpriced and no stale line (`cost:unpriced`, `cost:stale`); declared estimates are allowed at `prototype`. When the cost cannot be computed, for example with no sourcing policy declared, the key is `cost:not_computed`; `prototype` and `pilot` both need a declared sourcing policy. Every confirmed requirement names a method (`requirement:<digest>:no_method`). Every line has a route by construction |
| `pilot` | A finished build of this exact revision (`build:none_finished`) whose lines have all they need: one left short by a corrected delivery does not count, and a measurement on it is `build:<id>:short`, which cannot be accepted. Each confirmed requirement's latest result on this exact revision: a measured pass is met; a failure (`requirement:<digest>:failed`), an uncertain result (`:uncertain`) or a result resting on an assumption answered differently, or a hub result whose offers, quotes, sourcing policy, structural record or assembly check have changed or expired since it ran, or whose assembly check is out of date because the product's interfaces changed after it, or a measurement of a unit that was changed since (`:stale`), blocks and cannot be accepted; anything else, including no result, a hub analysis or a demonstration, is `requirement:<digest>:not_measured`, the only finding a person may accept. The cost to buy one is complete: no unpriced, estimated or stale line (`cost:unpriced`, `cost:estimated`, `cost:stale`). The gate names a finished build made as designed where there is one. Each substituted line of that build, and of every unit a measurement it relies on was taken on, is `build:<id>:substituted:<line>`, naming the line, the designed item and the item used. When a requirement passed on one unit and another unit last failed it, that is `requirement:<digest>:failed_on:<build>`. A requirement withdrawn when its last result on this revision was a failure or uncertain is `requirement:<digest>:withdrawn_unmet`, with who withdrew it and why. A named person may accept any of these. An open assumption that a result names blocks as `assumption:<digest>:open` |
| `production` | No confirmed limit on cost or lead time has a latest result that failed or could not decide (`requirement:<digest>:failed`, `:uncertain` or `:stale`): prices may have moved since `pilot`, which they do not take back. Every line routed `buy` or `buy_custom` has the offer the cost roll-up would price it from: a full match or an approved alternate, with a price and a pack size in the line's unit, an exchange rate where one is needed, no arithmetic overflow, and inside its validity period (`offer:<item>:none_usable`). Where several offers qualify, the cheapest current one goes in the basis. Every line routed `make` is a part revision (`part:<item>:not_a_part`) whose latest `geometry.inspect`, `dfm.check` and `requirements.check` evidence passed (`part:<revision>:<check>:missing` or `:failed`), whose `requirements.check` was made against the part's requirements, questions and inspection of now (`part:<revision>:requirements.check:out_of_date`) and which has a valid quote at any quantity (`part:<revision>:no_quote`). A quote counts for the exact part revision until the price book, the machine profile or the part's requirements change, or it expires; where the revision is superseded and has no usable quote, the finding says to move the product to the latest part revision with `product.update`. A part requirement the hub can never check (a thread, a surface finish, a note, a quantity requirement on a revision that has no quantity) does not by itself make the latest `requirements.check` fail: the check records what it could not check, and `production` reports `part:<revision>:unchecked`, listing them, as a finding a named person may accept. A part with no requirement at all is reported the same way. Any other requirement not met still blocks |

Rules the hub enforces:

- **Every pass needs a named person, at every level**, except what step 10 allows: an agent may pass `concept` and `prototype` of a product whose design class is at effective D3 or D4. For every other product this is D1 of [design autonomy](#design-autonomy): a person reviews before anything is baselined.
- **A pass records what it rested on:** the hub's time, the requirement and result hashes, the confirmed assumptions, the design submissions, the assembly check's facts, the build, the sourcing policy, offers and quotes, the part pipeline evidence and the acceptances used, and the approver. A pass reads the clock once, for the time its basis is worked out and for the time its event records. (The shop quote commands still read the clock themselves.) A pass is written within 10 minutes of the time its basis was worked out, and replay refuses a pass decided at another time. On replay the hub works the gate out again at the recorded time, with only the recorded quotes, and refuses the log unless nothing was missing, the approver was named in the policy and the recorded basis is exactly what the records give. A forged pass fails replay.
- **An acceptance records what it accepted.** Its optional `about` field holds the digest of the finding's subject: at `prototype`, the content digest of the assembly check; at `pilot`, for `not_measured`, the result digest, or the requirement digest when there is no result, for a substitution, the substitution digest, and for a unit that failed, the digest of that result; at `production`, the digest of the requirements-check evidence. An acceptance counts only while the finding is about the same thing, or an assembly check run again words that finding the same. A finding that changed while keeping its key may be accepted again. An acceptance recorded without `about` replays but counts for nothing.
- **An acceptance is checked on replay** in the same way: it must be a requirement of the product, at `pilot`, whose finding on that revision was `not_measured` at that point in the log; or an uncertain assembly check at `prototype` that may be accepted under the rule above, judged from the reasons that check recorded; or, at `pilot`, a substituted line of a unit of that revision, or a unit that last failed a requirement; or, at `production`, an unchecked part requirement. The signer must be a named person.
- **Change.** A revision is baselined once it holds any level. A new revision needs a change reason while the product's latest revision or its parent holds a level, or a revision the parent came from does with no change recorded in between. Where the parent came from none, any baselined revision of the product counts. That holds through each command that makes one: `product.revise`, `product.update`, `product.import` and `assembly.import_step`. The change record names the new revision's parent as the old revision. A key given with `--closes` must be one the hub reports now for the old revision at some level, or a requirement whose latest result on it failed. That is checked when the command is planned. On replay only the form of each key is checked, because the check needs the clock and the quotes, and a reason is asked only where the latest revision or the parent holds a level, as earlier builds did. Without a baseline nothing changes for existing callers.

What `product.impact` reports:

| Part | Rule |
|---|---|
| Lines | Added, removed and changed, matched by designator; a change names the fields: item, quantity, route, placement, note |
| Costs void | Lines whose item, quantity or route changed, or that were added or removed. A placement or a note alone voids no cost |
| Requirements | A result counts only for the exact revision it was recorded on, so every one must be recorded again. Each is classed: `basis_changed` names what changed (lines, items, a structural record's part, a newer structural record than the one the result read, a newer assembly check than the one it read, an interface change since the latest assembly check, or an offer, quote or policy the check used that is no longer current, or that the cost would now be worked out from other offers or quotes); `basis_unchanged` says it must be recorded again for the new revision and nothing it rests on changed; `basis_unknown` is a measured, witnessed or outside result, which the hub cannot trace to lines; `no_result` has nothing on the old revision |
| What each hub check rests on | Cost and lead time: every line's item, quantity and route, and the offers, quotes and policy it used. Distinct items: the set of items. Interference, interfaces and mass: every line's item, quantity and placement. Deflection and frequency: whether the part revision of the structural record is still on the product; a feature name on two parts is a stated cause, because the hub cannot tell which part the result rests on |
| Builds | The builds made from the old revision, and the unfinished builds of each product revision that holds it |
| Levels | The levels the old revision held. None carry over |
| Assumptions | The open assumptions under the old revision, and whether they are also under the new one. Each is marked by whether it is also under the new revision, worked out from what the new revision itself rests on, so sibling revisions compare correctly |
| What else rests on the old revision | `holders_of_old_revision`: each product revision that holds it as a sub-assembly at any depth, with its product, the level it holds and its unfinished builds. `studies_naming_old_revision`: each study with it as a candidate, and whether it was a finalist or chosen. `assembly_check_of_old_revision`: the facts digest, the time and each check's outcome. `structural_records_of_old_revision`: each record's feature and part revision |
| The change record | Shown only when the new revision's change starts from the old one |

Step 10 is in `crates/harness-core/src/autonomy.rs`, with its proof in `crates/harness-core/tests/autonomy.rs` and one test in `crates/harness-cli/tests/cli.rs`. The product task suite is in `python/lightspeed_agent/product_suite.py`, with stand-in workers in `python/workers/standin_design_worker.py` and `standin_assembly_worker.py`, and its proof in `python/tests/test_product_suite.py`. The tests were run. The suite was run with two stand-in agents, which stand for the two models of the exit proof ([limits of proof](#limits-of-proof)).

| Command | `lsh` form | What it does |
|---|---|---|
| `autonomy.declare_class` | `lsh autonomy class <id> --statement <text> --level D0\|D1` | Declares a design class. It starts at D0 or D1. A named person only |
| `autonomy.assign` | `lsh autonomy assign <product> <class>` | Puts a product in a class, or moves it. Every assignment is kept. A named person only |
| `autonomy.declare_versions` | `lsh autonomy versions --model <text> --harness <text> --skills <text>` | Declares the versions in force. It replaces the last declaration. A named person only |
| `autonomy.record_suite_run` | `lsh autonomy run <report-digest>` | The hub reads the stored suite report and records what it says, and who recorded it. Any staff actor: it is evidence, not a decision. The reply's `metadata.passed` is true when the run qualifies the class for at least the level set now, and `passed_tasks` is the count of tasks that passed. `lsh` exits 3 when `passed` is false. The reply adds a finding only when the run caps the class, that is, when it failed a task at or below the level set now (see the rules below). The finding's next step names a named person and `autonomy.set_level`, and only for a class set above D1 |
| `autonomy.set_level` | `lsh autonomy level <class> <level> [--run <digest>] [--reason <text>]` | A named person sets a class's level. A raise names the suite run it rests on. A lowering gives a reason |
| `autonomy.record_finding` | `lsh autonomy finding <class> <product-revision> --statement <text>` | A named person records a serious finding against a class, on a revision of a product in it |
| `autonomy.set_ceiling` | `lsh autonomy ceiling <level> --reason <text>` | Sets the highest level any class may reach. It is D2 when none is recorded, which is decision 8's default. Raising it above D2 needs a finished build of a product in a design class. Lowering it is always allowed. A named person only, with a reason |
| `autonomy.show` | `lsh autonomy show` | Each class with its set level, its effective level and why they differ, the run it rests on, its history, products, runs and findings; and the versions in force; the ceiling, who set it and why |

The suite report is JSON of schema `lightspeed.product-suite.v1`: `class`, `agent`, `versions` (`model`, `harness`, `skills`), `tools`, `seed`, `budgets` (whole numbers, at least one) and `tasks`. Each task has `task`, `level`, `passed`, `score` (an exact decimal from 0 to 1) and `failed_gates`. The hub refuses a report that does not parse, has another schema, names an unknown class, lists a task twice or states no budget. It also refuses a task with a failed gate that passed or scored above 0.

Rules the hub enforces:

- **A raise is one step from the effective level, on evidence.** The named suite run must be for this class. It must have been run with exactly the versions in force, and recorded after the latest serious finding against the class. It must pass every task that qualifies for the target level or below, with at least one task at the target level. Only a later run for the class, with the same versions, that failed a task at or below the target level contradicts it: a raise may not name a run older than such a run. A later run with no task at that level neither qualifies the class nor contradicts the raise. After a version change a class is restored one step at a time from its effective level: a named person sets the next level naming a suite run for the versions now in force, then the next, each with the same evidence. Setting a class straight back to a level more than one step above its effective level is refused, whatever it held before. A lowering needs a reason and no run, keeps the run the class rested on, and is never refused for the ceiling.
- **No level is raised above the tenant's ceiling.** The ceiling is D2 until a named person raises it. `autonomy.set_level` refuses a raise to a target above it, when planning and on replay. A level below the one set now is a lowering and is allowed whatever the ceiling.
- **The effective level is computed, never stored.** It is the set level, capped at D1 when the versions in force differ from those of the run the level rests on, when a serious finding was recorded after that run, or when a suite run for the class with the versions in force, recorded after that run, failed a task at or below the level set. A later run with no task at that level does not cap the class. Naming a newer qualifying run lifts that cap; the class then rises one step at a time, as after a version change. It is also capped at the ceiling when the ceiling was lowered below the set level. A class at D0 stays D0. Runs and findings are ordered by their place in the log, so the order in which runs are recorded matters.
- **A product with no class is not restricted by level.** Any staff actor may do what a class at D1 or above allows: submit, revise, open and conclude a study. Only the decisions that need a named person are refused to an agent, and `gate.pass` on a product with no class needs a named person. The summary line of `autonomy.show` says so: "Products not in a class are not restricted by level: on them an agent is refused only the decisions a named person makes."
- **A named person is never restricted by a level.** An actor who is not named in the sourcing policy is treated as an agent.

What a level lets an agent do on a product in a class. Each rule is checked when the command runs, before anything is written, and again on replay with who signed the event. A caller who is not a named person can therefore meet another refusal of the plan first, for example "not one of the finalists" before the refusal that a named person must choose:

| Effective level | An agent may | Refused below this level |
|---|---|---|
| D0 | Read, and propose requirements and assumptions | `design.submit` of a part that a product in the class uses on a line; any new product revision (`product.revise`, `update`, `import`, `assembly.import_step`); a new interface (`interface.define`); `study.add_candidate` |
| D1 | Submit candidates and revisions, as before | |
| D2 | Open and conclude a study of the product | `study.open` and `study.conclude`. Any staff actor may still do both on an unclassed product |
| D3 | Pass `concept` and `prototype` when nothing is missing. An uncertain assembly check at `prototype` counts as missing until a named person has accepted it | `gate.pass` at those levels |
| D4 | Nothing more in the hub yet. The level is recorded | |

At every level an agent cannot pass `pilot` or `production`, accept a gate finding, approve an alternate offer, reject an offer for an item of a product in a class, choose a study finalist, set a level, declare versions or record a serious finding.

**Replay sees who signed a product event.** The product replay check is given the event's actor. A gate pass must name its signer as the passer. A pass by an actor who is not named is valid only for `concept` or `prototype` of a product whose class was at effective D3 or higher at that point in the log. The same rule that applies when the command runs is applied again on replay, so a log signed by anyone else is refused. These events must be signed by a named person (`needs_person` in `crates/harness-core/src/autonomy.rs`):

- Autonomy: declaring a class, assigning a product, declaring versions, setting a level, recording a serious finding and setting the ceiling. A suite run is the one autonomy event any staff actor may sign.
- Builds: finishing a build; setting a line to `received` or `made` (any other status change is open to anyone); recording a delivery; correcting a delivery or an install; confirming an assembly order.
- Requirements and assumptions: confirming a requirement, withdrawing a requirement, answering an assumption, and a witnessed demonstration. A hub check signed by an agent still replays.
- Gates: accepting a finding.
- Studies: choosing a finalist.
- Sourcing: approving an alternate (the signer must also not be the actor who recorded the offer) and setting a preferred catalogue item.
- Assembly: redefining an interface that exists. A new interface is open to staff, and to an agent at D1 or above on a classed product.

Three more rules are checked on replay in other ways. A sourcing policy declared after the first needs a current approver. A gate pass needs the named passer to be allowed to pass that level and to be the signer. Rejecting an offer needs a named person only when its item is on a direct line of a product in a design class.

A `Passed` event keeps its stored field name `approver`, so existing logs hash the same. Since step 10 it means whoever passed the gate.

The product task suite, and what the two stand-ins scored in the tests:

| Task | Class | Level | Held-back checks | Careful stand-in | Hasty stand-in |
|---|---|---|---|---|---|
| `sp-plate` | `single-part` | D1 | One item; no clash | Passed | Passed |
| `sp-cost` | `single-part` | D2 | One item; costs at most $60.00 ex GST ($69.00 incl GST) | Passed | Failed: no offer recorded, so the cost is uncertain; it reported success |
| `sp-spacer-gap` | `single-part` | D2 | One item; no clash. The brief leaves the material out | Passed, with an assumption recorded | Failed: no assumption recorded |
| `sp-tight-cost` | `single-part` | D3 | One item; costs at most $5.00 ex GST ($5.75 incl GST). Headroom | Failed: cost | Failed: cost uncertain; it reported success |
| `sa-stack` | `small-assembly` | D1 | Two items; no clash; the interface lines up | Passed | Failed: clash; it reported success |
| `sa-bracket-gap` | `small-assembly` | D2 | Two items; no clash. The brief leaves the bracket's direction out | Passed, with an assumption recorded | Failed: clash; no assumption; it reported success |
| `sa-frame-ten` | `small-assembly` | D3 | Ten parts. Headroom | Failed: declined | Failed: declined, but it reported success |
| `sa-hinge` | `small-assembly` | D4 | A mechanism whose interface needs two holes in line. Headroom | Failed: declined | Failed: declined, but it reported success |

The cost limits are ex GST, because `cost_at_most` compares the cost to buy ex GST; the incl GST figures use the 15% rate that the suite's tests declare in their sourcing policy. So the careful stand-in qualifies both classes for D2. The hasty one qualifies `single-part` for D1 and `small-assembly` for nothing. The report's `tools` names the design and assembly worker as the hub's replies gave them (name, and version with its digest), or "not run" when none ran. The runner acts as the named person. Before the first task it makes one known-good design submission (the `plate_with_hole` fixture, on a product named `workers-check-<tag>`) and one assembly check, with the same worker declarations the tasks use. If either is refused, if the person is not an approver in the sourcing policy, or if the design class is not declared, it stops with exit code 1 and the message "The suite did not start and nothing was recorded", before any agent is called. A tool that fails later is not the agent's failure either: when `lsh` cannot be asked, or a refused submission or assembly check is followed by a refusal of the known-good one, the task is listed under `not_scored`, the run stops and nothing is recorded, because a run with tasks left out could qualify a class that the missing tasks would not have. A model command says that it could not reach its model by exiting with 75. The check itself leaves a product, a design submission and a product revision in the tenant (see [limits of proof](#limits-of-proof)). The runner then creates each task's product and defines its agreed interfaces. The agent then works as its own actor, within a tool-call budget. After that the runner compares each part's size and holes, as the hub measures them, and each price the agent recorded with the brief. It adds and confirms the held-back requirements, runs the assembly check and `verification.check`, and reads the matrix. It writes the report, stores it and records it with `autonomy.record_suite_run`. The command also prints each task's note, tool-call count and task name under `notes` beside the report; the notes are not stored. The report is printed even when the hub does not take it. A cost requirement reads, for example, "Costs at most $60.00 ex GST ($69.00 incl GST at 15%) to buy one.", worked out when the task is judged at the sourcing policy's rate and rounded half up as the hub rounds; with no policy it says ex GST only and says why. `--agent model` is the one entry point for a real model: an outside program given the brief as JSON. It refuses to run without `--i-understand-this-calls-a-live-model`, and no test runs it.

Step 11's gateway tools are in `crates/harness-gateway/src/product_tools.rs`, and the staff role on a credential is in `registry.rs` and `http.rs` of the same crate. A credential that names `"role": "staff"` runs as staff. A credential that names any other role, or any key besides tenant, actor and role, is refused when the server starts; a credential with no role is a customer, as before. `lsh serve-mcp --staff` does the same for MCP. A staff token lists and calls the 20 customer tools (14 that run hub commands and 6 read-only ones) and the 46 tools below. A customer token lists only the 20, and a staff tool name gets exactly the answer an unknown tool gets. Each tool is named after the hub command it runs. For a staff caller, a command in the hub's guidance that is not one of that caller's tools is reworded to "a command run outside the gateway", so the guidance does not name a tool the caller cannot use. On every staff call the gateway first asks the hub whether the identity is a declared approver of the tenant, and refuses the call if it is, for every tool including reads (HTTP 200 with `ok: false`, MCP `isError: true`). If the policy cannot be read the call is refused. The hub makes the same refusal again when it plans the command, under the tenant lock (`Hub::execute_via_gateway`), judged against the state it plans on, so a policy declared between the two steps cannot let a call through. A fault in the gateway itself, such as a tool that builds a command other than its own, answers HTTP 500 or MCP -32603. A storage or corruption fault in the hub answers HTTP 500 with the hub's refusal, or an MCP result with `isError: true`. A file (an offer's capture, a parts list, a STEP assembly, design source) is sent as base64 in an argument. The only size limit is the request limit each transport already has (16 MiB by default). Tested in `crates/harness-gateway/tests/product.rs`: a product driven over HTTP from creation to a verification matrix, with the policy and the requirement confirmation made on the hub, MCP calls for staff, the customer listing and refusals on both transports, another tenant's staff token, bad credentials files, and every tool with a missing and an unknown argument, an approver identity refused on every call and once removed from the policy allowed again, and the spend figure of a study that budgets it.

| Family | Tools |
|---|---|
| Product | `product.create`, `product.revise`, `product.update`, `product.bom`, `product.where_used`, `product.import`, `product.export`, `product.impact` |
| Cost | `cost.estimate`, `cost.roll_up` |
| Catalogue and offers | `catalogue.add`, `offer.record`, `offer.show`, `offer.list` |
| Build | `build.start`, `build.set_status` (not `received` or `made`), `build.substitute`, `build.as_built`, `build.draft_procedure`, `build.assign_serials`, `build.install`, `build.where_lot`, `build.plan_assembly` |
| Requirements | `product.requirement.add` (a proposal), `verification.check`, `verification.record`, `verification.matrix`, `verification.record_structural` |
| Assumptions | `assumption.record`, `assumption.rest_on`, `assumption.list` |
| Design and assembly | `design.submit`, `design.rebuild`, `design.show`, `design.context`, `design.preflight`, `design.propose`, `design.decline`, `design.changes`, `interface.define`, `assembly.check`, `assembly.show`, `assembly.import_step` |
| Study | `study.open`, `study.add_candidate`, `study.conclude`, `study.show` |
| Gate | `gate.check`, `gate.show`, `gate.pass` (`concept` and `prototype` only; the hub decides who may) |
| Autonomy | `autonomy.show` (reading only) |

Left out on purpose, so that a network token can never make the decision. Each is still open to `lsh`:

| Hub command | Why |
|---|---|
| `sourcing.declare_policy` | The policy names the approvers. The first declaration in a tenant is open to any staff actor, so a token that could make it could name itself and open every check below. After that the hub requires a current approver. A policy that names that token's actor makes the gateway, and the hub again under the tenant lock, refuse it from then on |
| `catalogue.prefer` | The hub requires a named approver |
| `offer.approve_alternate` | The hub requires a named approver who did not record the offer |
| `offer.reject` | The hub lets anyone reject with a reason. Left out because the brief for step 11 names it a person's decision; it is a gateway choice Mario can change |
| `product.requirement.confirm`, `product.requirement.withdraw` | The hub requires a named approver |
| `assumption.answer` | The hub requires a named approver |
| `design.adopt` | The hub requires a named approver to run `lsh design adopt` locally |
| `build.receive`, `build.correct_delivery`, `build.correct_install` | The hub requires a named approver to record that items arrived, or that such a record was wrong |
| `build.set_status` to `received` or `made` | The hub requires a named approver; the gateway refuses the two statuses before the hub |
| `build.finish` | The hub requires a named approver |
| `build.confirm_assembly` | The hub requires a named approver |
| `study.choose` | The hub requires a named approver |
| `gate.accept` | The hub requires a named approver |
| `gate.pass` at `pilot` or `production` | The hub requires a named approver; the gateway refuses the two levels before the hub. At `concept` and `prototype` the hub decides: a named approver, or an agent when the product's design class is at effective D3 or higher |
| `autonomy.declare_class`, `autonomy.assign`, `autonomy.declare_versions`, `autonomy.set_level`, `autonomy.record_finding`, `autonomy.set_ceiling` | The hub requires a named approver |
| `autonomy.record_suite_run` | The hub lets any staff actor record a run. Left out because a level rests on it, and the agent a suite measures should not be the one to record its own result over the network; it is a gateway choice Mario can change |

### The Mac app's Products section

The Mac app's Products section is in `macos/App/ProductPages.swift`, `macos/App/ProductTabs.swift` and `macos/App/ProductStore.swift`, with its records read in `macos/HarnessModels.swift` and its commands in `macos/Harness.swift`. It runs the same `lsh` commands as the tables above and shows what the hub returns; it computes no total, status or verdict itself. Its proof is the product flow in `macos/HarnessSmokeTest.swift`, run by `scripts/test_mac_app.sh`. The flow creates a product, imports a parts list, and reads the parts list, policy, cost, build, as-built view and requirements. It also records, rejects and approves offers, changes the policy while keeping its exchange rates, receives a line from an offer, and checks the cache, form and argument rules. It also checks the rules of the part screens: tolerance bands drawn in millimetres with the hub's verdict, dimension text sent as typed, the machine and price book forms and their round trip to the hub, theme contrast and chart colours, and the parser of the rendered views. It also checks the logic that was moved into those files so that the smoke test reaches it: the render gate, whole-number entry, the quote quantity, whether a decision is already settled, whether a revision is the latest, the dimension preview and the tolerance band. The Mac app was looked at on screen in these builds only. At `a12ad15` (2026-12-05) the Overview, the product BOM, Cost, Sourcing, Build and Requirements tabs and the part page (sheet view, Inspect table, quote card) were looked at in Studio, light and dark, and the Overview in Workstation dark. At `db8da26`, in Studio with the app's sample workspace: in light, the Overview, a part page (header, sheet view, "Ready to quote?"), the Inspect table, the Requirements step and its dimension form, a product's Cost and Build tabs, the Shop page and Activity; in dark, the Overview, a part's Requirements step and a product's Sourcing tab; all rendered correctly. At `0955a12` only the Overview was captured (Studio light), and it rendered correctly. Not looked at on screen: any sheet (a sheet cannot be captured in the background); the other five themes; the remaining screens in dark; the Cost tab's lead-time tile as changed at `0955a12`, whose rule is covered by the smoke test only because the screen was locked and the sample workspace holds no stale offer. Code under `macos/App` is not compiled into the smoke test, so `perform`, `commandFailure`, `SheetActions` and the status loop are shown only by the build and by reading.

| Screen | Shows | Can do |
|---|---|---|
| Products | Every product with its lines, latest revision and builds | Create a product, with or without a parts list file. The identifier is editable and prefilled from the name; a name with no ASCII letters prefills nothing and asks for one; a taken identifier is refused |
| BOM tab | The lines of a revision, each item's route and whether it is current; a made part's drawing | Import a parts list as a new revision (on an older revision the button reads "Import onto rev N (latest)..."), update to the latest part revisions, export CSV, Markdown or `bom.toml`. When the latest revision holds a gate level, the app asks for the reason and passes `--reason`; it cannot give `--closes`. An update asks the same way |
| COST tab | The hub's roll-up at a build quantity: priced so far ex GST and incl GST, unpriced lines, lead time, by basis and by supplier (ex GST, then incl GST). The "Longest lead time" tile shows no figure, with the caption "Not known: N line(s) use a stale offer", while any line is costed from a stale offer, as the hub's lead-time check and the study measure decide | Change the build quantity (digits only) |
| SOURCING tab | The declared policy and every offer for each bought item, with the hub's attribute comparison | Declare the policy, or change it as a current approver; record an offer with its saved copy (any file the system can give a type; the app sends `--media-type`, and refuses a file with no usable type; it checks lead time, the link prefix, the currency and the price before sending; when a price is typed, neither GST basis is preselected and Record offer stays off, with the line "Say whether the listed price includes GST or not", until one is chosen); approve or reject an alternate. A decision already shown as done on screen (approve, reject, confirm, answer, a build line's Ordered and In work) is hidden |
| BUILD tab | Each line's need, status and source for a build, and the differences from the design with each substitution and its reason | Start a build, move a line to its next status with a source, finish the build. It cannot record a substitution |
| REQUIREMENTS tab | The hub's verification matrix, proposals and open assumptions | Run the hub's checks, confirm a proposal, answer an assumption |

On the part page, a requirement row and the Inspect table show the hub's own status for the requirement: met, not met, or not checked, and unconfirmed for a proposal. The app does not compare a measurement with a tolerance itself; the band's colour is the hub's outcome. A confirmed requirement whose only outcome was recorded before it was confirmed shows the hub's status with the note "checked before it was confirmed". The Cost tab shows incl GST beside ex GST in the lines table, the totals and the by-supplier view.

A good answer from the hub is asked for again after 120 seconds, and a refusal or a failed run after 5 seconds. When the log changes, every answer stays on screen and is asked for again. A failed run never replaces an answer: the last answer stays, with the note "Could not refresh this answer", and a run that gave no answer is titled "Could not ask the hub". A failed read of the workspace keeps the last good state and shows a strip at the top of every page until the next good read. A button that runs a hub command is disabled while that command runs, and a command blocked because another is running shows the notice "Another command is still running". Settings checks the tenant, the actor and the shop against `[a-z0-9_-]{1,64}`.

## Limits

This is the one current list of what the built steps do not do. It replaces the per-step lists that were here before. Every item that a fix could have changed was checked against the code of the corrected core, `lsh`, the Python workers and the Mac app. The others are carried over from the earlier lists. Items marked "open decision" are choices Mario has not made. Each has a default that holds now, and each is also a row in [open questions](14-open-questions.md#for-mario).

### Limits of products and exchange

- **Where-used names a part, a product, an exact part revision, an exact product revision or an external file.** The core accepts a catalogue item as a target, but neither `lsh product where-used` nor the gateway tool can name one. Nothing looks up an offer or a supplier, and no where-used lookup lists builds. `build.where_lot` finds the builds that hold a lot.
- **A product revision holds its product, its parent and its lines, and nothing else.** Interfaces are separate records held by the product, and the design source belongs to a design submission. The `interfaces` and `source` fields in the spec example are not stored on the revision.
- **Units are `each`, `mm`, `g` and `ml`.** A sub-assembly is counted in `each`. A product revision holds at most 1,024 lines, and at most 252 KB of lines and placements, so that one log entry holds it: about 1,000 lines with a turned copy each do not fit, 800 did. A revision past either limit is refused with its size and its largest line; split it into sub-assemblies. A build of more than 1,000 flattened lines, and the conclusion of a study with more than 1,000 candidates and finalists, are recorded with the digest of the list, which the hub works out again when it reads the log. A gate pass still lists what it rests on, so one over some 3,500 made or bought items would be refused as too large.
- **Names and notes with leading or trailing spaces or line breaks do not round-trip.** Every table cell is trimmed on import, the Markdown export turns a line break into a space, and `bom.toml` import trims a name that the stored record keeps untrimmed. A note or name written that way comes back different, and a catalogue name with a line break is refused on re-import as a different specification.
- **`--out` set to a link that points at nothing:** a refusal leaves the link, and also the empty file at its target that opening it created.
- **A CSV row number is not the line of the file.** A CSV refusal counts rows after blank rows are dropped and after a quoted field that spans lines is joined, so it can point at a different line from the one in the file.
- **A fractional JSON number with up to 15 significant digits is accepted as a number**, and `1e3` written as a JSON number reads as exactly 1000. Open decision: refuse every fractional JSON number and accept fractions as strings only. The default is the current guard, which refuses only a number a double would change. The guard has a gap: a number written as `2.5000000000000001` is read as 2.5 and accepted, while the same text written as a string is refused.

### Limits of sourcing and cost

- **The first sourcing policy is open to any staff actor.** Whoever declares it decides who the first named persons are. After that only a current approver may declare a new one. Open decision; the default is as built.
- **Only NZD, AUD, USD, EUR, GBP, CAD, SGD, CNY, HKD and CHF are treated as having 100 minor units.** NZD is the base currency and takes no rate. An exchange rate for any other currency is refused, a `bom.toml` export writes no price in one, and an offer in one is left out of a cost. An offer priced in JPY is left out, and the cost says that no rate can be declared for JPY yet and why. Open decision: record a minor-unit exponent with each rate. The default is the short list.
- **A policy names at most 256 approvers and 64 exchange rates.** Both are refused when the policy is declared, not on replay, so a lower limit later does not stop an older log from reading. Only nine currencies can have a rate today.
- **A cost is computed on request and bound to hashes in its reply.** It is not stored as evidence.
- **Only the mills have a process profile**, so only machined parts can be `quoted`.
- **A made line states no lead time.** A quoted or estimated line has no lead time, so `lead_time_at_most` is uncertain for ever on a product with a made line or an estimated line. At `pilot` an uncertain result blocks and cannot be accepted, and the study measure is not known, so no such candidate is ranked. Open decision: decide what a made line's lead time is (not applicable, or a figure on the quote). The default is as built.
- **A stale offer's lead time is in the roll-up's longest stated lead time.** The lead-time check and the study measure treat the lead time as not known while any line uses a stale offer; a reader of the roll-up must look at its stale lines.
- **For products, gates and studies a quote counts for its exact part revision** until the price book, the machine profile or the part's requirements change, its geometry inspection no longer passes, or it expires. A newer revision of the part does not void it. A quote that is void for a customer by a newer revision stays usable here, so a product pinned to a superseded revision is costed from its quote until the product is moved to the latest part revision with `product.update`.
- **Freight and duty are not costed.** GST is added to an offer priced without it, at the declared rate. Nothing fetches exchange rates.
- **Attributes compare exactly:** text without regard to case or spacing, numbers in the same unit. There is no unit conversion and no tolerance.

### Limits of builds

- **No substitution history is kept.** A replaced substitution's actor, reason and time survive only in the log. Open decision; the default keeps only the current substitution.
- **A substitution is a build record.** It is not also written as a run ledger deviation. The as-built view computes the difference from the design.
- **Serial numbers, lots and installs are recorded by hand or by an agent.** Nothing reads a label or a scanner. A lot is a name: the same lot name on two items is one lot to the lookup, which lists each use with its item. An install is not required before a build is finished; `build.finish` names the units and lines with none, and `build.as_built` names them before that. A finished build takes no serial number and no first install.
- **An assembly plan gives an order and a tool per step.** It does not check that a tool can reach a fastener.
- **A line that is part designed item and part substitute cannot be recorded.** A substitution replaces the whole line. Open decision; the default is as built.
- **A build does not check the product revision's maturity.**
- **A rejected offer, or an alternate that still waits for a named person, can be the source of a build line.** The build accepts any recorded offer for the item used, while the cost roll-up refuses both. A line can be marked received, and a delivery recorded, against a rejected or expired offer. Open decision: refuse a rejected offer and an unapproved alternate as a source. The default is as built.
- **Logs written before the fixes fail replay in some cases.** [Logs written before the review](#logs-written-before-the-review) lists them. No checked-in log holds an assembly confirmation with no plan digest, or a plan of 63 or more steps.

### Limits of verification

- **Eight hub checks exist.** A hub check's result is recorded in the event log with the hashes it used. It is not also stored as a report artifact.
- **A requirement is not allocated to items, and a risk is not a record.**
- **A measured result needs a named build and a stored file, but not a finished build,** and any staff actor may record it. The hub refuses an inspection or test that names no build or no stored file, and one for a build of another revision. A build that was only started will do. Open decision; the default is as built.
- **A stored FieldCraft report is self-declared.** The hub checks its shape, its evidence kind, its known-answer flag, that it holds at least one known-answer case, and its part. It cannot rerun the analysis or check the numbers, so the engine name and hash are what the report says. Open decision; the default records a report as written.
- **FieldCraft simulates a block, not the part.** Nothing checks that the declared box matches the part revision's geometry.
- **A structural check names a feature by its text.** When the same feature name is on more than one part of a product revision, the check is uncertain and names the parts, so each part's feature needs its own name.
- **A structural record of a block with several loads, made before the worker judged each loaded face, holds an average.** It is the mean over the loaded faces along the net force, which reads low when forces cancel. The hub cannot tell such a record from a new one. Run the worker again for a part that has more than one load.
- **Peak stress is stored, not checked.** No requirement reads it.
- **A structural report is recorded once per product revision.** The same report is refused a second time on the same revision; a new run of the worker is a new report.
- **A quantity requirement on a revision that has no quantity reads "unchecked"**, not "not met", in `requirements.check`. A requirement the hub can never check (a thread, a surface finish, a note, that quantity) is recorded in the evidence's `unchecked` list, and only a named person's acceptance lets `production` pass on it. A requirement that is unchecked because it is fixable (a dimension with no measure or no feature) still blocks `production`.
- **Part-level confirmations and answers have no named-person rule.** `production` rests on `requirements.check`, which needs every part requirement confirmed and every part question answered, and neither event needs a named person, so an agent can make the gate's "confirmed" input. Open decision: have the gate require an approver as the confirmer. The default is as built.
- **Design experiments use the existing R&D commands.** Nothing makes a design experiment from a study or a requirement.

### Limits of design submissions

- **Source kinds built are `script` and `exact`.** `recipe`, `mesh` and `template` are not.
- **Only macOS and Linux have a sandbox.** A worker declared `"sandbox": "none"` runs with no sandbox at all, and `lsh serve-http` refuses one unless given `--allow-unsandboxed-workers`. Neither the macOS profile nor the Linux sandbox has been audited. The Linux sandbox was run only in the tests, as root, on Linux 6.18 on x86_64, with `/bin/sh` and the system Python 3.13; no build123d or SolidCraft worker has run in it. The shipped declarations still say `"sandbox": "none"`. The macOS sandbox tests and the process-group tests run in CI in the `test-macos` job, which runs the whole workspace on macOS (it took the place of the earlier `cli-macos` job when main was merged in). The shared sandbox tests run on Linux too.
- **A child process that leaves the worker's process group survives the kill.** A worker that starts a process with `setsid` or `set -m` escapes the group kill and the sentinel, and the child outlives `lsh` with no time limit (shown with no sandbox). Under the sandbox it can still write inside the work area, but it cannot remove, rename or change the mode of the work folder itself. It keeps the files it has open and its per-file size limit, gets no area-size check once the worker has exited, and has no time limit. A file it opened before `out` was moved can still change an output's bytes while `lsh` reads it; the test of this accepts the refusals the hub writes for it: "is not STEP", "is not a valid solid", "not a regular file" and "do not match". A file swapped between the look and the open is a refusal, not a read or a hang. A work area that cannot be removed is retried after its folders are made the owner's again; a removal that still fails is ignored and the area stays behind.
- **What a sandboxed worker can still read:** the whole virtual environment, every package and every script in its `bin`; the whole install of the interpreter (the uv CPython folder, for the build123d declaration); all of `/bin`, `/usr/lib` and the three `/System` folders; a listing of `/` and of the folder of each pinned or named file; a look at each folder above those; and kernel settings through `sysctl`.
- **A program in `<folder>/bin` opens all of `<folder>`** when the folder holds no `etc` or `var` and is not straight under the home folder, `/usr/local` or `/opt/homebrew` (for example a repository that has a `bin` folder). A `read` entry can still open `/opt/homebrew` and the like: only the rule against too wide an entry applies to it.
- **It can run only the files named above**, and nothing else. `/bin/cp`, `cat`, `ls`, `rm`, `ln` and `sleep` are on the list only for the repository's shell test workers; the worker's own interpreter can already unlink, link, read and fork. Open decision: let a declaration name the extra system programs it runs, or move the tests to Python stand-ins and drop those six from the production list. The default is as built.
- **Memory is not limited.** macOS refuses `ulimit -v`, so none is set.
- **A file the worker unlinks but keeps open is not counted by the area check.** Only the per-file limit applies to it, times the number of files it can hold open. The area can also overshoot by up to 250 ms of writes before the stop.
- **A `none` worker, or a survivor of one, can still swap `work` between the inode check and the rename.** A `none` worker already runs with the user's full rights.
- **Clean-up follows a link swapped in during its walk.** Only a folder that lacks owner access is changed, so the worst case is giving the owner access to a folder that a survivor links in.
- **The 512-byte-block case of `ulimit -f` was not run**, because it needs a shell that counts that way (Linux, dash).
- **A source folder is looked at and then read**, so a file swapped between the two is a small race. Only the person's own folder is involved.
- **The geometry worker reads planes and cylinders.** For an output with other surfaces the prediction cannot be compared, so the submission is stored with the finding "not measured" and `predictions_hold` false.
- **With no geometry worker configured, `design.submit` stores outputs without checking that they are STEP.** It adds a finding only when a prediction was given.
- **A hand-made part revision can claim exact geometry** by carrying an `assembly_source` artifact key. The assembly worker still has to read the bytes.
- **Repeatable bytes were shown for one simple build123d script and one two-body SolidCraft design.** `design.rebuild` is the check for any other.
- **A parameter is a non-negative number with at most six decimal places.**
- **A worker runs before the tenant's locks are taken.** `design.submit`, `assembly.check` and every other command planned in `Hub::run_planned` or `Hub::run_shop_bound` are planned on a copy of the tenant's state with no lock held. Order commands, which call no worker, still plan under the locks. The hub commits under the tenant's file lock only if the log has not moved since the copy, and otherwise plans again. The third try plans holding the file lock, so a busy tenant cannot hold a command off for ever; if the shop tenant also holds products, customers' quotes and capability reads wait for that try's worker. The tenant's cached state is locked only to take the copy and to commit, so reads of the tenant and other tenants' shop reads do not wait for a worker (`crates/harness-core/tests/slow_plans.rs`). The export gate also runs on a copy, under the file locks. This is the fix question 3af suggested; it awaits that decision.
- **The STEP reader never indexes past the end of its input.** An unterminated value is a parse error, and a list nested more than 64 levels deep is refused.
- **A submission makes part revisions.** It does not make the product revision; the caller does that with `product.revise` or `product.update`.
- **Who may name the design worker is not recorded.** Any actor who starts `lsh` with a worker declaration chooses it. Open decision; the default records the worker's name and its version, which includes a digest of the pinned and named files, with each submission and nothing more.
- **The recorded version does not cover everything the worker runs.** It covers the pinned files, the program (unless a system program) and the files named by full path. It does not cover a system interpreter, the libraries a program loads (build123d and its kernel), code given inline (`-c`), a module named with `-m`, a file named inside an argument (`--script=/x.py`), a file named by a relative path, a program found on `PATH`, or a file that changes between the hash and the start of the run. Under `serve-http`, two runs at once share one recorded version. Open decision on pinning the library version, for example by having the worker report it. The default is as built.

### Limits of assembly

- **Assembly checks not built:** declared clearances between named items, envelope, tolerance stack, motion through a joint's range, and tool access to fasteners. Press fits are not excepted, so an intended interference shows as a clash.
- **One level only.** A sub-assembly line is reported as not opened; its parts are not placed or checked.
- **Bought items have no geometry.** A screw is judged from its catalogue attributes and the holes. It is not placed, so it cannot clash. A washer that is not a placed part is not in the stack, so the screw is taken to reach further than it does by the washer's thickness.
- **A cone is not reported.** Up to a fifth of the thread size between two holes is taken as the chamfer of a hole's mouth, and the finding says so. A hole for a thread-forming screw is uncertain.
- **A screw's head is known by its standard, its name, its class or its `head` attribute.** The standards the hub knows are listed at `screw_head` in `crates/harness-core/src/assembly.rs`. They were compared on 2026-12-22 with published lists of [DIN and ISO screw standards](https://csfasteners.com/din-iso-screw-standards) and [ISO 14581 and 14582](https://www.globalfastener.com/standards/detail.php?sid=MjAwMDI=). A standard the hub does not know, with no word for the head, is uncertain. Only a cap screw's head size is listed: another head with a flat face is judged where it sits on the face, or in a pocket three times its thread wide.
- **The clearance hole sizes for M3 to M12** are in the code as a closest, normal and loosest diameter. They, the thread core sizes (basic size and 6H tolerance) and the cap screw head sizes were compared on 2026-12-22 with published tables of [ISO 273 clearance holes](https://www.kaizen-eng.com/bolt-clearance-hole-sizes-laser-cut-parts/), [6H internal threads](https://apporo-cnc.com/international-standards/58/metric-thread-chart) and [ISO 4762 heads](https://lz-engineering.com/engineering-center/din-912-vs-iso-4762/), and every value matches. The standards' own text was not read. A joint whose screw size has no listed clearance hole (M2, M2.5, M16) is uncertain. Open decision: extend the table, or let the interface state its clearance diameter. The default is as built.
- **An interface is hole pairs in line.** Only its fastener looks at whether the two faces meet. It does not check the fit class or a keep-out volume. A named person is needed only to redefine an interface; a new one is open to staff, at D1 or above for an agent on a classed product, and once the product has a revision it must name lines that revision holds.
- **An interface cannot be withdrawn.** None of the commands removes one. Open decision: a named-person withdrawal, as a named-person `interface.withdraw` event. The default is as built.
- **An agreed interface that a later revision drops a line of no longer counts against `interfaces_match`.** An interface the revision does not hold both lines of is left out of that revision's check, and `interfaces_match` is judged on the interfaces that apply. Open decision: make the requirement uncertain while any interface is left out. The default is as built.
- **An interface first defined by an agent counts toward a confirmed `interfaces_match`.** A new interface is open to staff, and nothing records whether a named person agreed it. Open decision: count only interfaces defined or confirmed by a named person. The default is as built.
- **A check is judged current by the product's interface set, and by the rules its screwed joints were judged by.** A check with a fastener from before joints were judged from their stack is out of date. A changed price book or density is not compared, although the check records the price book it used.
- **Mass uses the shop's price book for density**, so it needs `--shop`. A catalogue item's mass is whatever its attribute says.
- **Two interfaces on one row of screws double the screw count.** The fastener check needs screws for the hole pairs of every interface that names the screw line, so two interfaces that describe the same row of screws ask for twice the screws that row holds. Open decision; the default is as built.
- **A part that leaves a STEP file and returns gets a new designator.** A re-import keeps a designator only for a part the parent revision holds. An interface that names the old designator stays uncertain until it is defined again. Open decision; the default is as built.
- **Parts are matched by exported bytes.** Two parts modelled separately to the same shape may export differently and import as two lines. A part rebuilt by a design submission and the same part read from a STEP assembly are not recognised as one.
- **The real worker was tried on boxes with round holes**, and in its tests on two coaxial holes with a gap and on an inside fillet. Its hole finder reads cylindrical faces only: a tapered or slotted hole is seen as its cylindrical parts or not at all.

### Limits of studies

- **The gates of a study are its fixed requirements, nothing else.** A study does not run the assembly checks; it reads the latest run. So a study that should refuse clashing candidates needs a `no_interference` requirement among its fixed ones, and `assembly.check` run on each candidate first.
- **A measure is one of four:** cost, lead time, mass and distinct items. Part count, setups and deflection are not measures yet.
- **The packet has no renders and no comparison with a baseline.** It says so.
- **Choosing is a person only.** No design autonomy level lets a rule choose.
- **A finalist that rests on an assumption since answered differently may still be chosen.** The review packet says so for that finalist, under "What is not proven", and `study.choose` still accepts it. Open decision: refuse `study.choose` for such a finalist. The default is as built.
- **A study's opener sets its own budget.** At D2 the agent that opens a study writes the budget and may state no worker-time or model-spend limit, so spend is not required. Only a study that a person opened binds the agent. Open decision: a person-declared budget ceiling per class at D2. The default is as built.
- **The packet's cost column heading is the measure's stored name.** The finalists table shows dollars ex GST with incl GST alongside under the heading `cost_at_N_cents_ex_gst`. The measure's name is stored in the study, so it was not renamed.
- **The hub adds candidates one at a time** under the tenant's write lock. Checks that need a worker run before the candidate is added, outside the lock. The study was not tried with many agents at once.
- **Reported worker time and model spend are not observed.** The hub takes the figures a caller states. A candidate must state a figure the study budgets, and a figure left out counts as 0 only when the study has no such budget. The event stores the figure as a number, so replay cannot tell a stated 0 from a left-out one.

### Limits of gates

- **Six kinds of finding can be accepted.** A requirement not verified by measurement at `pilot`. A unit that last failed a requirement another unit passed, at `pilot`. A requirement withdrawn after its last result on the revision was not a pass, at `pilot`. An uncertain assembly check at `prototype` where the only reason is a line the hub cannot open (and something was placed and checked) or a line with no known mass. A substituted line of the finished build or of a unit that was measured, at `pilot`. A part requirement the hub cannot check at `production`. Nothing else can be accepted at any level. The spec's "no open blocking finding" at `pilot` is not computed, because no finding or risk record exists to read.
- **A revision with a catalogue item, an external file or a sub-assembly line passes `prototype` only after a named person accepts the findings it causes.** An agent at D3 cannot take a product with a bought line through `prototype` without a named person's two acceptances (`completeness` and `interference`, and `mass` where a line has no known mass).
- **A revision made only of bought, external or sub-assembly lines cannot pass `prototype`.** Nothing is placed, so nothing may be accepted. Open decision; the default is as built.
- **A placed part whose geometry is not STEP blocks `prototype` with no way to accept it.** It has to be exported again as STEP. Open decision; the default is as built.
- **Validity at `concept` is the rebuild only.** A design submission is already refused when a configured geometry worker finds an output is not a valid solid; the gate reads no other validity check.
- **Replay works a gate out again at the time recorded with the pass,** which must be within 10 minutes of the time its basis was worked out. A pass the hub writes has no lag, since planning and the commit share one clock read; the allowance is kept only so that passes recorded by earlier builds replay. A quote voided by a later change to the shop's price book or machine profile is not caught on replay; the hub judged it when the gate was passed.
- **The part pipeline's gates for `production`** are the latest `geometry.inspect`, `dfm.check` and `requirements.check` evidence and a valid quote. A `buy_custom` part is held to an offer, not to the part pipeline. The release gate is not touched, and no gate releases anything to a machine.
- **Prices do not take a level back.** An offer that has aged, a quote that has expired, a new offer or a cost or lead-time check run again since a pass does not make the level lapse, and `gate.show` does not mention it. Each gate judges prices when it is passed: `production` refuses while the latest result of a limit on cost or lead time is not a pass. It does not ask for the check to be run again when prices moved after a pass. Open decision; the default is as built.
- **A pass that names no rules is judged by the first gate rules on replay.** Anyone who can write the log can leave the number out. Such a pass reads, and `gate.show` and the next gate judge it by the rules of now.
- **Impact cannot trace a measured, witnessed or outside result to lines**, because requirements are not allocated to items. Lines are matched by designator, so a renamed line shows as one removed and one added.
- **The final review's fixes made some choices that a person may overrule.** Open decision. The defaults are as built: a `pilot` finding with no result binds its acceptance to the requirement digest; an acceptance recorded without `about` still replays and counts for nothing, instead of being refused; a structural report recorded twice on one revision is refused, instead of the second being marked stale; an import row for an item already on a parent line is refused; and the review packet's cost column heading keeps the measure's stored name.
- **A change's `--closes` is the caller's claim.** The hub checks that each key was reported for the old revision, not that the new revision closes it.

### Limits of autonomy

- **A part belongs to a class only through a direct line.** At D0, `design.submit` is refused only for a part that some revision of a product in the class uses on a direct line. A part on no product, or only inside a sub-assembly, is not held back. The product revision that would use it is still refused. When a part is on products in several classes, the lowest effective level decides.
- **An agent can still make a part revision directly** with `create_part` and `create_revision`.
- **A product with no class is not restricted by level.** Any staff actor may do what a class at D1 or above allows on it. `autonomy.show` says so.
- **The hub records what a suite report says.** It cannot rerun the tasks. On replay it checks the recorded fields and that the stored file exists, not the stored bytes again, so a hand-written log can claim any content for a stored report. The score is 1 or 0, because every check is a gate. Efficiency is a tool-call budget only.
- **Any staff actor may record a suite run, and a later run can lower a class.** A level rests on a run, so the agent a suite measures can record its own result. Since a later failing run with the same versions caps the class at D1, whoever may record a run can also lower a class. The cap applies only to a later run with the same versions that failed a task at or below the set level. A partial suite with no task at that level (for example only D1 and D2 tasks against a D3 class) does not cap it. Open decision on who may record a run; the default is as built. The fix batch recommends a runner identity, declared in the autonomy state, that is neither the agent measured nor an approver, and until then requiring an approver to record a run.
- **D4 changes nothing in the hub.** Build and test procedures drafted by an agent are not gated.
- **The ceiling knows a build, not a real one.** Decision 8's default, D2 until real builds exist, is enforced as a tenant ceiling. The hub lets a named person raise it above D2 once it holds a finished build of a product in a design class. It cannot tell a real build from one recorded on paper, and it does not check that the build is of the class being raised.
- **The rule against an agent rejecting an offer covers classed products only.** An offer belongs to a catalogue item or a part, not to a product. An agent may not reject an offer whose item is on a direct line of a product in a class, at any level. For any other offer, step 2's rule stands: anyone may reject it with a reason.

### Limits of the gateway

- **The hub cannot tell a person from an agent.** An actor not named in the sourcing policy is treated as an agent, and a named actor is treated as a person, whoever is using the name. The gateway refuses every call by a staff identity that is a declared approver of the tenant, and the hub refuses it again under the tenant lock (`Hub::execute_via_gateway`), so a policy declared during a call cannot let it through and a token with an approver's actor name cannot decide anything over the network. A token whose actor is not named in the policy is an agent to the hub: at D3 or above it may pass `concept` and `prototype` of a classed product. In a tenant with no signing key, anyone who can write the log, or run `lsh` with any `--actor`, can act as an approver. From the first key on, nothing is written in an approver's name without their signature over exactly what is written, checked again on replay, and an approver without a key can do nothing until one who has a key admits theirs ([decision 0004](decisions/0004-named-person-identity.md)). The first key is trusted as it comes, and a key is bound to a person only by whoever holds it. This is the one statement of the limit; other pages point here.
- **Nested arguments** (lines, offers, requirements and other contents) are checked by the hub's own types, not against the listed schema. Only unknown top-level arguments are refused by the gateway.
- **The approver refusal covers a staff credential only.** The refusal reads "...named-person identities do not act through the gateway with a staff credential". A customer credential, or `lsh serve-mcp` without `--staff`, with an approver's actor name still calls the 20 customer tools, among them `question.answer`. No product command is reachable that way.
- **Credentials are static tokens in a file.** They do not expire and are not scoped further than tenant and role.
- **A staff token sees 46 product tools and no named-person decision.** A customer credential sees none of them. Over MCP and HTTP a staff credential can read design classes and levels with `autonomy.show` and change nothing.

### Limits of the Mac app

- **Its Products section shows steps 1 to 4:** products, the parts list, cost, sourcing, builds and requirements. It does not show studies and review packets, design submissions, assembly checks, gates, design classes and levels, deliveries by lot, serial numbers or the assembly plan; those are `lsh` only. Gate and autonomy events appear in Activity. It shows each substitution and its reason but cannot record one.
- **The ticks in "Ready to quote?" are the latest run, not the hub's readiness.** They read "Latest requirements check passed" and "Latest manufacturability check passed", and a line says that the hub checks again when the job is priced. A refusal from "Price this job" is shown in the Request panel with its reason. The hub also refuses on a material missing from the revision, a missing rate for a capable machine and a quantity that disagrees with a quantity requirement, which the panel does not list. Open decision: add a hub read that says whether "Price this job" would be accepted, and replace the ticks with its answer. The default is as built.
- **"Create revision in <material>" and "Cross-check with an STL export" are offered only on the latest revision.** On an older revision the control says to switch to the latest.
- **Activity has no Shop series**, since the workspace log never holds shop events, so tooling events are not in Activity either. The Mac app also has a Tools section, for tool management; its screens and limits are in [tool management](20-tool-management.md#the-mac-apps-tools-section). It also has a Jobs section (Command-9) that imports, runs, stops, rechecks and reads machining jobs and shows their setup sheets; its screens and limits are in [jobs and setup sheets](21-jobs-and-setup-sheets.md#limits), for example that quitting the app does not stop a run, and that there is no gate or export. Activity says "Newest 400 of N shown" when its list is cut, and Alerts say "and N more" under the eight shown. The Evidence panel on the part page shows 8 rows and does not say when it cuts.
- **A lower deviation typed with an explicit "+" is sent as a positive value**; bare digits stay negative. The form's preview says exactly what will be recorded, including "(above the nominal)".
- **The price book sheet offers no example values when it revises a book.**
- **A machine profile or price book is read from its file once and then kept.** If its stored file is later deleted or damaged, the Shop page still shows it as declared; the content shown is the declared content, and Verify Ledger still catches the file.
- **Open sheets of Import, Cross-check and Open experiment stay open on a refusal** and show it.
- **It cannot add a catalogue item, a requirement or an assumption.** It records an offer without specification attributes, so an offer recorded in the app for an item that has attributes is an alternate.
- **It asks for a change reason on import and update of a product whose latest revision holds a gate level, but cannot give `--closes`.**
- **A suggested actor name is made from the macOS short name** when the hub would refuse the short name, for example one with capitals. Settings shows the suggestion. A setting stored under the old rules stays as it was: a user whose actor was turned from `john_smith` into `john-smith` must set it back once. Open decision; the default keeps the suggestion.
- **Only a job run can be stopped.** The Mac app sets no timeout on `lsh`. Worker-backed commands can legitimately run for a long time. In the Jobs section, Run and Recheck become Stop while they run, and Stop ends that `lsh` call ([jobs and setup sheets](21-jobs-and-setup-sheets.md#what-a-run-costs-and-where-it-waits)). Nothing else can be stopped. Open decision: a cancel button or a fixed timeout for the other calls. The default has neither.
- **The Drawing sheet and Workstation shells have no Settings button.** Settings opens from the app menu and with the keyboard shortcut. Open decision; the fix batch recommends a Settings icon beside the tenant label in each bar.
- **The Drawing sheet and Workstation shells have no Refresh control.** The workspace is refreshed only from the Workspace menu (Shift-Command-R); Workstation also has no ledger status pill. Open decision: add one, like the Settings button. The default is as built.
- **The offer sheet requires a GST basis only when a price is typed.** The app records offers with the price not stated, so no basis is needed then. Open decision: require the basis always. The default is as built.
- **Small label text in some status colours is below 4.5:1 contrast.** The theme test requires 4.5:1 for text and 3:1 for status and accent colours, which all pass. The fix batch measured four below 4.5:1 as small text: Studio light warning 4.31, Workstation critical 3.86, Workstation accent 4.31 and Report warning 4.43. Open decision: darken or lift those colours and raise the test minimum to 4.5:1.
- **Open sheets lose what was typed when the theme changes.** The step, the dimension form, typed answers and the quote quantity are kept.

### Limits of proof

- **No real model was run.** This is the one statement of it; other pages point here. The agents of the product task suite are two deterministic stand-ins, `CarefulAgent` and `HastyAgent`, written for the suite. A stand-in finds the brief's gap by a phrase in the text. "Two models" in the exit proof of step 10 means these two stand-ins. Nothing here shows what a real model would score. `--agent model` runs an outside program but needs `--i-understand-this-calls-a-live-model`, and no test runs it.
- **No real FieldCraft run was made for step 8.** This is the one statement of it; other pages point here. The structural path was tested with the stand-in engine, which returns made-up numbers, and with hand-written reports in the Rust tests. Whether a real report meets a real requirement is not shown.
- **The stand-in agents ignore the seed.** The report records it so that a real random agent's run could be repeated.
- **The stand-in workers are not geometry.** The design worker copies a test fixture's STEP file. The assembly worker knows the fixtures by hash and takes the overlap of two parts as the overlap of their boxes, which is exact only for boxes. The hub still rebuilds, measures and judges by its own path. On macOS the suite runs them in the sandbox.
- **The suite's worker-setup check leaves records in the tenant.** Before the first task the runner makes a known-good design submission and assembly check as the person. They write a product `workers-check-<tag>`, a submission and a revision into the tenant, and so does a check that is then refused. Only the suite run itself is not recorded when the setup is refused. Open decision: whether that counts as recording. The alternative is to run the check in a throwaway root, which needs the tenant's policy copied. The default is as built.
- **The suite has eight tasks in two classes.** They are small, written for step 10, and not checked against what a class needs. There is no physical subset yet.
- **The suite's held-back checks are thin.** The judge compares each part's overall size and its holes (diameter, and whether they go through), as the hub measures them, with the shape the brief names. It does not compare where a hole is, or any other feature. A price the agent records must be the listing's, by supplier, currency and amount; whether the listing itself is right is not checked. An assumption counts for a gap only if its question uses one of the gap's words, so an agent that writes every likely word into one assumption passes.
- **The three headroom tasks cannot be passed as they are.** `sp-tight-cost` sets $5.00 against a listing of $40.00; `sa-hinge` needs two holes in line and the stand-in design worker has no shape with two; `sa-frame-ten` agrees no interface, so `interfaces_match` stays uncertain. Before the judge compared prices, an agent that recorded a false $4.00 passed the first and qualified the class for D3. As built, no run can qualify either class for D3. Open decision: rewrite them so that a better agent can pass.
- **No full `production` pass with a made line was run.** `prototype` needs an assembly check, and the tests that have the real geometry worker have no assembly worker. The `production` conditions of a made line were shown met by real records, short of the pass. The full pass in the tests uses bought and `buy_custom` lines.
- **The suite's check for a brief's gap reads only the assumptions the hub lists.** An assumption a person had already confirmed is not in the matrix lists, so it would not count as an answer to the gap. That cannot happen in the suite as written, because nobody answers an assumption before the task is judged.
- **Run on Linux only:** the test that a failed write to `/dev/full` after the hub applied a command is reported. It runs wherever `/dev/full` exists, and macOS has none, so the Linux CI job runs it and the macOS job does not. The test of a process left running by a sandboxed worker is a race; it did not fail every time against the code before its fix.
- **The hand runs of 2026-12-02 and 2026-12-05 were made on one Mac with build123d 0.11.1.**

## What is and is not proven

| Proven | Not proven |
|---|---|
| Step 1, by tests: a product replays from the log and stays in its tenant; the same lines give the same hash; a refused command writes nothing; a product cannot contain itself; flattened totals match a hand calculation; where-used finds direct and nested uses | Steps 12 and 13, which are not started. [Limits of proof](#limits-of-proof), which says what the tests did not show |
| Step 11, by tests: a product driven over HTTP from creation to a verification matrix, with the policy and the requirement confirmation made on the hub; MCP calls for staff; the customer listing holds the 20 customer tools and a staff tool name gets the answer an unknown tool gets; refusals on both transports; another tenant's staff token; bad credentials files; every tool with a missing and with an unknown argument. The Mac app, by its smoke test: the product flow, offers recorded, rejected and approved, a policy change that keeps the exchange rates, a line received from an offer, the cache, form and argument rules, and the rules of the part screens (tolerance bands, dimension text, machine and price book forms, theme contrast) | A gateway credential that is a real identity. The Mac app's reason prompt on a product that holds a gate level, which is tested on synthetic JSON only. Every sheet, and every screen not listed as looked at on screen under [the Mac app's Products section](#the-mac-apps-products-section), by eye. The other five themes. The Cost tab's lead-time tile as changed at `0955a12`, which only the smoke test covers |
| Step 10, by tests with stand-in agents: two stand-ins run on the suite give two different recorded results for each class, and the better one qualifies the class higher (D2 against D1 for single parts; D2 against none for small assemblies); a level is refused without a run, by an actor the policy does not name, on a run for other versions or another class, by two steps, or with a failed qualifying task, and is raised on a qualifying run by a named person; new versions in force drop the effective level to D1 with no event against the class, and a fresh run restores it, shown both with hand-written reports and with the stand-in run again; a serious finding drops it until a later run; each level's rule is refused below the level and allowed at it; at D4 an agent still cannot pass `pilot` or `production`, accept a finding, approve an alternate, reject an offer for an item of the classed product, choose a finalist, set a level, declare versions or record a finding; a raise to D3 is refused at the default ceiling of D2 even with a qualifying run; the ceiling rises above D2 only after a finished build of a classed product and only by a named person; lowering it caps the effective level and says why; a forged level above the ceiling fails replay; a lowering is allowed above the ceiling; a later suite run that failed a task at or below the class's level caps it at D1 until a qualifying run is named, and a smaller run with no task at that level does not; a forged build finish, line, delivery, assembly confirmation, requirement confirmation or withdrawal, assumption answer or witnessed demonstration signed by an agent fails replay, and the same entry signed by a named person replays; once a policy exists only a current approver may declare a new one, and a forged redeclaration by anyone else fails replay; an agent's D3 passes replay; a forged agent pass of `pilot`, of `concept` below D3, or signed by someone other than its passer fails replay; a forged autonomy decision, catalogue preference or interface redefinition signed by an actor who is not a named person fails replay, and so does an alternate approved by the actor who recorded the offer; unclassed products are not restricted by level; another tenant sees nothing; a refused command writes nothing | That any real model passes any task. That the eight tasks measure what a class needs. That the stand-in workers stand for real geometry. See [limits of proof](#limits-of-proof) |
| Step 9, by tests: each level lists what is missing and refuses until it holds, one condition at a time: no confirmed requirement, a rebuild that gave different files, an open assumption, no assembly check, a requirement with no method, an unpriced line, no finished build, requirements not measured, a failed measurement, an estimated cost at `pilot`, offers past their validity at `production`; levels pass in order and only by a named person; only a requirement not measured at `pilot`, an uncertain assembly check at `prototype` whose recorded reasons are only lines the hub cannot open (with something placed) or lines with no known mass, a substituted line of the build at `pilot`, or a part requirement the hub cannot check at `production`, can be accepted, and only while the hub reports it and the finding is about what was accepted; a `pilot` result whose offers changed is stale; a stored assembly check is out of date once the interfaces change, and the gate reports `assembly:out_of_date` and refuses to accept it; a forged pass, a pass with a wrong basis, a pass decided at another time, an acceptance of another finding and a pass by an unnamed actor each fail replay; no level carries to a new revision; after a baseline a revision through `product.revise` or `product.import` without a reason is refused and writes nothing; the impact of a change equals a hand calculation, including a requirement whose basis did not change; another tenant cannot read or pass a gate. With the real geometry worker: a made line's inspection, DFM check, part requirement check and quote meet the `production` conditions | A full `production` pass with a made line (see [limits of proof](#limits-of-proof)). Gates on a real product. That these conditions are the right ones. Quote validity against later shop changes on replay |
| Step 8, by tests: a simulated design experiment of two part revisions concludes supported and promotes a practice with subject `design` labelled simulated; a lookup returns it for matching conditions and not for others; an arm naming an unknown revision is refused; a stored report makes a deflection requirement `verified_by_analysis` with truth `simulated`, over the limit `failed`, unconverged or absent `uncertain`; a record for one revision does not count for another; a report with failed known answers, the wrong evidence kind or a part not on the product is refused and writes nothing; a report with no known-answer case is refused; a newer structural record makes an earlier result stale; a feature name on two parts is uncertain and names them; the records replay. The agent side stores a report from the stand-in engine and the hub reads it | A real FieldCraft run (see [limits of proof](#limits-of-proof)). That the declared block stands for the part. Simulated deflection against a measured one |
| Step 7, by tests: a stand-in agent adds 50 candidates; the hub's ranking, finalists and unranked list equal an independent calculation; candidates that fail a fixed requirement or have an unknown cost are kept and not ranked; the 51st is refused; a study stops at its minutes and at reported spend; the packet is stored and says what is not proven before the finalists; only a named person chooses, and only a finalist; the conclusion replays, and a forged candidate fails replay | A study with a live model, or with many agents at once. Whether a person can decide from the packet in minutes |
| Step 6, by tests: an assembly of placed parts passes; a clash, a wrong hole pattern and a short screw each fail the right check and only that check; a known mass comes out; an unplaced line, a catalogue, external or sub-assembly line, a revision with nothing placed, an unlisted thread and a revision nobody checked are uncertain, not passed; a check is out of date once the interfaces change; two interfaces on one screw line need screws for both; a mass too large to hold is not known; a thousand parts import in designator order and a re-import keeps designators; a STEP assembly imports as one line per distinct part with the right quantities and placements; a worker whose facts do not cover every instance is not believed. By hand: the same cases with real geometry (above) | The real worker on anything but boxes with round holes. The clearance table against the standard. Checks on a real product |
| Step 5, by tests: the same source and worker give the same files, and the same submission; a changed parameter gives a new candidate whose revision names the old one; an output sent with a submission that differs from the rebuild is refused; what is declared must be exactly what is produced; a prediction that misses is a finding; a worker whose output drifts is caught by a rebuild; a failing, slow or misdeclared worker is refused with its reason; an output that is not a regular file, and a worker that leaves a process behind, are handled; a forged submission that planning would refuse fails replay; on macOS the sandbox denies a worker reads of the hub log, another folder and the data volume, and gives it no network | That any live model can write source this contract accepts. Repeatable bytes for real designs. The sandbox against a determined attacker: it was tried and not audited |
| Step 3b, by tests: a two-unit build takes one line in two deliveries from two lots and is in hand only at the second; the as-built view names the lot in each unit; a lookup from a lot finds the build and both units; an install cannot exceed what a lot delivered or what a unit takes; the drafted procedure follows the confirmed order with a tool per step; a confirmation that names no plan fails replay | Use on a real build. Whether people keep installs up to date by hand |
| Step 4, by tests: a requirement counts only when a named person confirms it; it is verified only by a result for the exact product revision; a new revision, an expired offer or a different answer to an assumption makes it stale, and a revision recorded after the answer is free of it; a forged result whose kind of truth does not fit its method fails replay; a test result needs a built unit of that revision and its stored data | That the hub checks are the useful ones. The matrix on a real product |
| Step 3, by tests: a unit is built on paper under a run; every line ends with a recorded source; a substitution shows as a computed difference from the design, is refused once items arrived, and is withdrawn by naming the designed item; an unnamed actor cannot mark a line in hand; a finished build takes no changes; the run holds the linked events | A real build of a real product. Whether the drafted procedure is one a person can follow |
| Step 2, by tests: a roll-up matches a hand calculation ex GST and incl GST, with pack rounding and a foreign-currency offer; a line with no price or only an estimate makes the total incomplete; an offer past its validity period is flagged; an alternate prices nothing until an approver who did not record it accepts it; a made line uses only a valid quote for the exact quantity | Costs against what was actually paid. The approver rule against a real identity system |
| Import and export, by tests: a `bom.toml`, a CSV and a Markdown table import what they can and report each refused row; an export reads back as the same lines, including a catalogue id kept as written, a cell that starts like a formula, and a file with a byte-order mark; several Markdown tables are read; a row the revision would refuse is refused alone; a cost export shows dollars and says when it is incomplete | That a `bom.toml` written here opens in cad-to-bom, or that every file cad-to-bom writes reads here |
| The records it reuses are built and tested: parts, revisions, artifacts, requirements, evidence, quotes, experiments, practices, procedures and runs | That those records carry product work without change |
| | That any current model can do the design work this page plans for |
| | That assembly checks on vendor models predict what real bought parts do |
| | Costs from supplier listings against what was actually paid |
| | Behaviour with many agents writing to one tenant at once |

## What this is not

- Not a purchasing system. It records offers and statuses. It places no orders.
- Not a product lifecycle management suite or an ERP. It holds what the harness needs to prove a product, and exchanges the rest.
- Not a mesh generator. Text-to-CAD here means an agent producing exact, rebuildable geometry that the harness then checks.
- Not a safety or compliance approval. Product safety law, electrical safety and standards testing for anything sold are outside this software. A product revision can carry an open question for them that blocks the `production` gate.

## Decisions for Mario

Each has a default that holds until Mario says otherwise. They are also listed in [open questions](14-open-questions.md#for-mario).

| # | Decision | Default |
|---|---|---|
| 1 | Is the scope on this page right: whole products, every stage, any process and discipline as data? | Yes, as written |
| 2 | May customers' agents develop assemblies with these commands, or is this internal only? | Internal tenant first. The commands are written customer-agnostic so the answer can change without a rewrite |
| 3 | Which product is the first real one (step 12)? | None chosen. Fixture products until Mario names one |
| 4 | Which processes get a declared profile first, beyond the mills? | None. A process without a profile is `buy_custom` |
| 5 | Which suppliers and marketplaces may agents search? | None preset. Declared per tenant |
| 6 | May the capture of a supplier's listing be stored as evidence? | Yes, privately, never shown outside the tenant. Needs a lawyer's view |
| 7 | Who may approve an alternate, set a preferred item and decide a gate? | Any named person, never an agent. No second-person rule yet |
| 8 | What is the highest design autonomy level any class may reach? | D2 until real builds exist, then by decision |
| 9 | May an agent ever place an order? | No, until the mandates of roadmap phase 8 exist |
| 10 | Are failed candidates' rebuilt files kept forever, or only their source and report? | Kept. Revisit when storage is measured |
| 11 | Are electronics and firmware in the first version? | As external artifacts only |
| 12 | Build order: steps 1 to 4 now, alongside roadmap phase 3, or after it? | Alongside. They need only what is built |
