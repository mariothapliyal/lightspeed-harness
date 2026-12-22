---
title: "Harness: data model"
status: Current
last_updated_utc: "2026-12-22"
---

# Data model

The data model is the product. Models and machines will change; the record of what was designed, checked, cut and measured must not.

## Core records

| Record | What it is | Key rule |
|---|---|---|
| **Artifact** | Any file or structured result: STEP, drawing, mesh, program, report, image. | Stored once under the SHA-256 of its bytes. Never changed. |
| **Part** | A thing a customer or engineer wants made. | Has an owner tenant and a list of revisions. |
| **Revision** | One exact state of a part: geometry, requirements, material, quantity. | Identified by a hash of its contents. A change makes a new revision with a parent link. |
| **Requirement** | A tolerance, finish, thread, material or note. | Carries its source (file, drawing, email, person) and whether it is confirmed. |
| **Claim** | A statement about a revision, such as "wall is 1.2 mm". | Carries source, method, confidence and kind: measured, simulated, inferred or provisional. |
| **Finding** | A problem or warning from a check. | Names the revision, the check and its version. Open until fixed or accepted by a named person. |
| **Machine profile** | A declared machine: axes, travel, spindle, tools, controller dialect. | Versioned. A job names the profile version it was planned for. |
| **Job manifest** | Everything needed to make a revision on a machine: stock, fixtures, tools, operations. | Canonical bytes are hashed. That digest names the job. Follows camlib. |
| **Program** | Posted machine code. | Linked to the manifest digest and the post version. |
| **Evidence** | Proof that a check ran: inputs, tool version, result, output artifact. | Valid only for the exact hashes it names. |
| **Release record** | Permission to run a program on a machine. | Lists the evidence and approvals it relied on. |
| **Run record** | What the machine did. | Comes from MHS readings, not from the plan. |
| **Inspection record** | What was measured on the finished part. | Linked to the revision and the run. |
| **Event** | Anything that happened. | Append-only. Once a tenant has a signing key, every entry in an approver's name carries their signature over its content ([decision 0004](decisions/0004-named-person-identity.md)). |
| **Person key** | A named person's P-256 public key, registered or revoked. | The tenant's first is signed with itself; every later one by a key registered before it. A key is registered once and never comes back after it is revoked. |

The Quoting-engine already has `Claim` and `PartRecord` with source and conflict handling. These records extend that idea from quoting to the whole job.

Every record above is about one part. Records for a product made of several items are specified in [product development](19-product-development.md#records). All ten of the new records in that list are built: product, product revision, line, catalogue item, offer, interface, design submission, design study, build and gate decision. An interface is a set of hole pairs that must line up. It does not check that two faces touch, a fit class or a keep-out volume ([limits of assembly](19-product-development.md#limits-of-assembly)).

## The chain

```
Requirement -> Revision -> Job manifest -> Program -> Release -> Run -> Inspection
                  |             |             |          |
               Findings      Evidence      Evidence   Approvals
```

Every arrow is a hash reference. Anyone can ask of a finished part: which requirement, which revision, which machine profile, which program, who approved it and what was measured.

## Rules

1. **Nothing is edited in place.** A change makes a new record.
2. **Evidence goes stale automatically.** If the revision, machine profile, tool list or worker version changes, evidence for the old hashes no longer counts. Backplane does this for its DFM check.
3. **Kinds of truth stay labelled.** A simulated cycle time and a measured one are different kinds and are never averaged silently.
4. **Unknowns are records too.** "Thread depth not stated" is an open item that blocks release, not a default.
5. **Outputs carry their recipe.** A drawing or program embeds or references the manifest that made it. Follows Draftwright.
6. **Stable names for geometry.** Faces, edges and features get identifiers that survive edits where the kernel can support it; where it cannot, the edit reports that a reference changed. See [Geometry and CAD](05-geometry-and-cad.md).
7. **Every record has a tenant.** No query crosses tenants without an explicit grant.

## The event log on disk

Each tenant's log holds one event per line, as a JSON object (`crates/harness-core/src/event.rs`).

- **The log is kept in segments.** Segment 0 is `events.jsonl`, so a log written before segments is segment 0 and reads as before. When a batch of events would take the current segment past 16 MiB, the writer begins the next file: `events.1.jsonl`, `events.2.jsonl` and so on. A batch is never split. `events.head` names the newest event, in whichever segment. What a writer that was stopped part-way left after it is moved to `events.set-aside-<n>.jsonl` by the next writer, never deleted. When entries of more than one command follow it, or a whole act that a person signed, it is an old copy, such as a file restored from a backup, or a program stopped just before it wrote the new one: the next write and `lsh verify` refuse, and `lsh verify --restore-head` checks the entries after it and records the newest again.
- **The segments are one chain.** The first event of a segment names the digest of the last event of the segment before, as every event names the one before it. A reader reads the segments in turn, so a missing, reordered or edited segment breaks the chain and `lsh verify` reports the log as damaged.
- **The sizes are settings.** An event line is at most 256 KiB. A reader accepts a segment of up to 64 MiB, the most a whole log could hold before segments. A program using the hub can set all three (`LogLimits`, `Hub::with_log_limits`); `lsh` uses the defaults.
- **Older readers.** An `lsh` from before segments reads `events.jsonl` alone, so it reports a tenant with a second segment as damaged: the head names events it cannot find. The Mac app also reads `events.jsonl` alone today (`macos/HarnessModels.swift`), so it would show only the events in segment 0. It has not been changed or run against a segmented log.

- **Digests are over the stored JSON.** An event's digest is the SHA-256 of the canonical JSON (keys sorted, no spaces) of its line without the `digest` field. A reader checks it against the JSON as stored. It never writes today's Rust types out again to check it, so renaming, removing or adding a field cannot make old events stop matching.
- **Each event has a format.** Format 1 is every event written before formats were numbered. It has no `format` field. A later format will write `"format": n`.
- **Old formats are upgraded on read.** When a change to the event types would change how an old event reads, the format goes up by one, and a small function turns an event of the old format into the new one. These functions are kept forever. An event in a format newer than the reader knows is refused, never misread.
- **Replay checks what happened, not whether it may happen again.** The hub checks every rule before it writes an event. Replay checks the chain, that ids are hashes, that references exist, the order of each record's life, and the rules on who may act and when. Size and text limits (how many, how long, not blank) are checked only before writing, so a tighter limit never stops an older log from reading (`crates/harness-core/src/rules.rs`). Some named-person, time and basis rules are still checked on replay on purpose: the product pages say which.
- **A golden workspace proves it.** `crates/harness-core/tests/fixtures/golden-v1` was written by `lsh` at commit `5c9f5b0`. Tests replay it, run `lsh verify` on it and add to it.

## Standards at the edges

| Need | Standard | Note |
|---|---|---|
| Exact geometry and tolerances in | STEP AP242 with semantic PMI | Many customer files will lack PMI; then requirements come from drawings or the customer and are marked as such. |
| Machine data | MTConnect, OPC UA | Read through MHS adapters. |
| Machine code | Controller dialects | Each dialect is a declared, tested post. |
| Agent access | MCP, HTTP, later A2A | See [Customer agents](08-customer-agents.md). |

Internal records use our own schema, versioned, with these standards as import and export formats. We do not make any outside format the internal truth.
