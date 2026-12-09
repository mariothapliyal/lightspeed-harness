---
title: "Harness: data model"
status: Current
last_updated_utc: "2026-12-10"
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
| **Machine profile** | A declared machine: axes, travel, spindle, tools. | Versioned. DFM evidence and quotes name the profile version they used. |
| **Handoff package** | What the person doing CAM receives for one revision: the STEP model, machining requirements, DFM findings, declared stock and tools, setup notes and the quote ([Vendor CAM and handoff](20-vendor-cam-and-handoff.md#handoff-package)). | Bound to one revision hash. Advice to a person, not a job manifest. Not built. |
| **Program record** | A record of a machine program a person made in vendor CAM. | Holds the file's hash, the revision it was made for, the CAM software and its version, and who made it. The harness does not read or check the program. Not built. |
| **Evidence** | Proof that a check ran: inputs, tool version, result, output artifact. | Valid only for the exact hashes it names. |
| **Release record** | Permission to run a program on a machine. | Lists the records it relied on and the named person who signed it ([release gate](09-safety-and-release.md#the-release-gate)). |
| **Run record** | What the machine did. | Comes from MHS readings and the person at the machine, not from the program record. |
| **Inspection record** | What was measured on the finished part. | Linked to the revision, the program and the run. |
| **Event** | Anything that happened. | Append-only. |

The Quoting-engine already has `Claim` and `PartRecord` with source and conflict handling. These records extend that idea from quoting to the whole job.

Every record above is about one part. Records for a product made of several items are specified in [product development](19-product-development.md#records). All ten of the new records in that list are built: product, product revision, line, catalogue item, offer, interface, design submission, design study, build and gate decision. An interface is a set of hole pairs that must line up. It does not check that two faces touch, a fit class or a keep-out volume ([limits of assembly](19-product-development.md#limits-of-assembly)).

## The chain

```
Requirement -> Revision -> Handoff package -> Program record -> Release -> Run -> Inspection
                  |                               |               |
               Findings                     Vendor evidence    Signer
```

Every arrow is a hash reference. Anyone can ask of a finished part: which requirement, which revision, which machine profile, which program and who made it, who approved it and what was measured. The step from handoff package to program happens in vendor CAM, outside the harness; a person states which revision the program was made for.

## Rules

1. **Nothing is edited in place.** A change makes a new record.
2. **Evidence goes stale automatically.** If the revision, machine profile, tool list, worker version or program file changes, evidence for the old hashes no longer counts. Backplane does this for its DFM check.
3. **Kinds of truth stay labelled.** A simulated cycle time and a measured one are different kinds and are never averaged silently.
4. **Unknowns are records too.** "Thread depth not stated" is an open item that blocks release, not a default.
5. **Outputs carry their recipe.** A drawing embeds or references the revision that made it. Follows Draftwright. A program record references the revision the program was made for.
6. **Stable names for geometry.** Faces, edges and features get identifiers that survive edits where the kernel can support it; where it cannot, the edit reports that a reference changed. See [Geometry and CAD](05-geometry-and-cad.md).
7. **Every record has a tenant.** No query crosses tenants without an explicit grant.

## Standards at the edges

| Need | Standard | Note |
|---|---|---|
| Exact geometry and tolerances in | STEP AP242 with semantic PMI | Many customer files will lack PMI; then requirements come from drawings or the customer and are marked as such. |
| Machine data | MTConnect, OPC UA | Read through MHS adapters. |
| Machine code | Whatever the vendor CAM writes | Stored as an artifact by hash. The harness does not read or write G-code. |
| Agent access | MCP, HTTP, later A2A | See [Customer agents](08-customer-agents.md). |

Internal records use our own schema, versioned, with these standards as import and export formats. We do not make any outside format the internal truth.
