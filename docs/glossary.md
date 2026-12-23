---
title: "Glossary"
status: Current
last_updated_utc: "2026-12-22"
---

# Glossary

The words this repository uses, in plain terms, each with the document that defines it. For how to make a change, see the [recipes](recipes/README.md).

## The hub and its records

| Term | Meaning |
|---|---|
| **Hub** | The one place every command goes through. It checks the command, applies the rules and writes the event log ([architecture](02-architecture.md#the-parts)). |
| **Command** | A typed request to the hub, such as `job.import`. The hub plans it on a copy of the state, then commits its events or refuses it and writes nothing ([add a hub command](recipes/add-a-hub-command.md)). |
| **Result** | What every command returns: `ok`, `summary`, `artifacts`, `findings`, `next_actions`, `recovery_hint` and `metadata` ([result shape](04-tools-and-agent-loop.md#result-shape)). |
| **Tenant** | The owner of a set of records, such as one workspace. Every record has a tenant, and no query crosses tenants ([tenancy](12-security-tenancy-observability.md#tenancy)). |
| **Shop tenant** | The tenant that holds the shop's own records: machine profiles, tools, stock and fixtures. It is named with `--shop` ([jobs: records](21-jobs-and-setup-sheets.md#records)). |
| **Actor** | Who ran a command, by name. Every event records its actor; on the gateway the actor comes from the credential ([roles on the gateway](12-security-tenancy-observability.md#roles-on-the-gateway)). |
| **Role** | Staff or customer. `lsh` runs as staff; a gateway credential sets the role, and a customer reaches fewer commands ([roles on the gateway](12-security-tenancy-observability.md#roles-on-the-gateway)). |
| **Signing key** | A named person's P-256 key: in a Mac's Secure Enclave, or a key file for `lsh --sign-key`. Once a tenant has one, nothing is written there in an approver's name without their signature ([decision 0004](decisions/0004-named-person-identity.md)). |
| **Named person** | An actor listed as an approver in the tenant's sourcing policy, and, once the tenant has had a signing key, holding one too. Only a named person may accept a finding, approve a release, record a qualification step or adopt a design proposal, and only through `lsh` on the hub ([product development, built so far](19-product-development.md#built-so-far)). |
| **Event** | One fact appended to a tenant's log, such as `part_created`. Events are never edited or removed ([the event log on disk](03-data-model.md#the-event-log-on-disk)). |
| **Event log** | A tenant's events, one JSON line each. Each event names the digest of the one before, so the log is a hash chain. It is kept in segment files of up to 16 MiB that form one chain ([the event log on disk](03-data-model.md#the-event-log-on-disk)). |
| **Replay** | Rebuilding a tenant's state by applying its events in order, as `lsh verify` does. Replay checks the chain and the rules that keep the state whole; size limits are checked only when a command arrives ([add an event kind](recipes/add-an-event-kind.md)). |
| **Artifact** | A stored file or result, kept once under the SHA-256 of its bytes and never changed (content-addressed) ([core records](03-data-model.md#core-records)). |
| **Part** | A thing someone wants made. It has an owner tenant and a list of revisions ([core records](03-data-model.md#core-records)). |
| **Revision** | One exact state of a part, named by a hash of its contents. A change makes a new revision that names its parent ([core records](03-data-model.md#core-records)). |
| **Requirement** | A tolerance, finish, thread, material or note, with its source and whether it is confirmed ([core records](03-data-model.md#core-records)). |
| **Evidence** | Proof that a check ran: inputs, tool version, result and output. It counts only for the exact hashes it names ([core records](03-data-model.md#core-records)). |
| **Finding** | A problem or warning from a check. It stays open until it is fixed or a named person accepts it ([core records](03-data-model.md#core-records)). |

## Parts, design and products

| Term | Meaning |
|---|---|
| **DFM** | Design for manufacture: checks of a revision against the declared machines and tools, such as features no tool can reach and walls too thin ([manufacturability](05-geometry-and-cad.md#manufacturability-dfm)). |
| **PMI** | Product and manufacturing information: the tolerances, fits and finishes a part needs, read from STEP or asked for ([manufacturing intent](05-geometry-and-cad.md#manufacturing-intent-pmi)). |
| **Specify PMI** | The pinned, hash-checked `specify-pmi` program that reads features and PMI from STEP ([manufacturing intent](05-geometry-and-cad.md#manufacturing-intent-pmi)). |
| **SolidCraft** | The default CAD engine for making and changing parts. It runs as a pinned `solidcraft-cli` worker, never linked into the hub ([kernel choice](05-geometry-and-cad.md#kernel-choice)). |
| **build123d** | The OCCT library the harness checks use as an independent second kernel, so SolidCraft's output is never checked only by SolidCraft ([kernel choice](05-geometry-and-cad.md#kernel-choice)). |
| **FieldCraft** | A finite element, heat and flow program, driven by a pinned `fieldcraft-cli` for analysis ([FieldCraft](18-fieldcraft.md#how-it-connects)). |
| **Product** | A thing made of more than one item, with product revisions whose lines name parts and bought items ([product records](19-product-development.md#new-records)). |
| **Design submission** | Design source, parameters, declared outputs and predictions handed in by an agent. The hub rebuilds it, and only rebuilt outputs become revisions ([the contract](19-product-development.md#design-submissions-the-text-to-cad-contract)). |
| **Design tab** | The Mac app's page that embeds SolidCraft and saves through the hub as a new revision ([Design tab](23-design-tab.md#shape)). |
| **Proposal** | A checked design change recorded as a revision that is not current. Only a named person can adopt it, and only while its base is still current ([proposals](23-design-tab.md#checked-proposals-and-change-feed-d42)). |

## Jobs and release

| Term | Meaning |
|---|---|
| **Job** | A job id and its versions. Each version is an imported job file for one part revision ([jobs: records](21-jobs-and-setup-sheets.md#records)). |
| **Job manifest** | Everything needed to make a revision on a machine: stock, fixtures, tools and operations. Its canonical bytes are hashed, and that digest names it ([core records](03-data-model.md#core-records), [the job file](21-jobs-and-setup-sheets.md#the-job-file)). |
| **Plan** | Stage 3 of the CAM pipeline: the toolpaths of each operation. (In the hub's code, a `Plan` is also the events a command would write.) ([pipeline](06-cam-and-verification.md#pipeline)) |
| **Stage 5 and stage 8 verification** | Stage 5 checks the planned moves against the stock for collisions, gouges and limits. Stage 8 replays the motion decoded from the program through the same checks and must agree ([pipeline](06-cam-and-verification.md#pipeline)). |
| **Post** | Stage 6: writing the machine program for a declared controller dialect ([pipeline](06-cam-and-verification.md#pipeline)). |
| **Decode, reader** | Stage 7: independent code reads the motion back from the posted text, sharing no motion maths with the planner ([what verification can prove](06-cam-and-verification.md#what-verification-can-and-cannot-prove)). |
| **Engine revision** | A number for each version of the CAM engine's source (`harness-cam`, `harness-cutting`, `harness-kinematics`). Each result records it, so a recheck can say whether the engine changed ([the engine revision](21-jobs-and-setup-sheets.md#the-engine-revision)). |
| **Tool assembly** | One physical cutter in one holder at a declared stick-out: the thing that goes in the spindle ([tool records](20-tool-management.md#records)). |
| **Tool library** | The shop's tool records on the hub: cutters, holders, assemblies, measurements and cutting data. A job names a library tool by its assembly ([tool records](20-tool-management.md#records)). |
| **Work offset** | Where the part's origin and axes are in machine coordinates. The ISO post can only shift the origin: it refuses an offset that turns the axes. The probed offset must match the planned one ([the setup sheet](21-jobs-and-setup-sheets.md#the-setup-sheet)). |
| **Setup sheet** | The page for the person at the machine: stock, work offset, fixtures, tools and operations. Before release it reads "Not released: do not run" ([the setup sheet](21-jobs-and-setup-sheets.md#the-setup-sheet)). |
| **Approval** | A named person's approval of one manifest and program, needed by the release gate ([jobs: records](21-jobs-and-setup-sheets.md#records)). The run ledger also records approvals of one proposed action ([run ledger](17-run-ledger.md#records)). |
| **Qualification** | The four steps, in order, that make a machine profile and post trusted. Each is recorded by a named person with evidence ([qualifying a machine](06-cam-and-verification.md#qualifying-a-machine-and-post), [jobs: records](21-jobs-and-setup-sheets.md#records)). |
| **Release gate** | The conditions that must all hold, for the exact hashes, before a program can be exported. There is no override option ([the release gate](09-safety-and-release.md#the-release-gate), [gate and export](21-jobs-and-setup-sheets.md#the-release-gate-and-export)). |
| **Release** | The record that the gate passed and the program was exported, stored with the program, release record, evidence bundle and setup sheet in one commit ([export](21-jobs-and-setup-sheets.md#export)). |

## Agents, outside access and research

| Term | Meaning |
|---|---|
| **`lsh`** | The harness program: the command line that runs hub commands and answers in JSON ([getting started](getting-started.md)). |
| **Gateway** | The part that decides who is calling, for which tenant and role, and turns hub commands into tools for outside agents ([architecture](02-architecture.md#the-parts)). |
| **MCP** | Model Context Protocol, the protocol the gateway speaks to agents, over stdio (`lsh serve-mcp`) or HTTP (`lsh serve-http`) ([surfaces](08-customer-agents.md#surfaces)). |
| **Mandate** | A customer tenant's spending limit for orders an agent may confirm alone. It starts at $0 and only shop staff declare it, on the hub ([spending mandates](24-live-ordering-and-agent-conversion.md#spending-mandates)). |
| **Trial tenant** | An isolated `trial-` tenant with a $0 mandate and a time limit, made when an agent registers, only if the server allows it ([trial onboarding](25-preflight-onboarding-and-physics-quotes.md#opt-in-proprietary-trial-onboarding)). |
| **MHS** | Model Hardware Standard: the device layer that reaches machines and sensors through adapters ([devices and MHS](07-devices-and-mhs.md#aim)). |
| **Run ledger** | The record of what an agent or person did in one run of a procedure: steps, retries, linked hub events and approvals ([run ledger](17-run-ledger.md#records)). |
| **Experiment** | An R&D question with arms to compare and a pass rule fixed when it opens. The hub computes its conclusion from recorded trials ([R&D records](16-rnd-harness.md#records)). |
| **Practice** | A supported experiment result, promoted with its parameters, conditions and numbers. It can be retired, never edited ([R&D records](16-rnd-harness.md#records)). |
| **Worker** | An outside program the harness runs, pinned by version and hash, such as a CAD or analysis engine ([add a worker](recipes/add-a-worker.md)). |
