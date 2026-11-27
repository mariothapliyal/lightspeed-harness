---
title: "Code review: Backplane"
status: Current
last_updated_utc: "2026-11-27"
---

# Backplane

| | |
|---|---|
| Source | [BackplaneWorks/Backplane](https://github.com/BackplaneWorks/Backplane) |
| Commit reviewed | `73c00c4e517c766ee7b174ac401a7179aec96ad9` |
| Licence | MIT |
| Language | Rust hub, GPUI desktop client, native iOS and Android apps, C++ STEP mesher, Python order server |
| What we ran | Nothing. The build needs a large native toolchain. Findings come from reading code and docs. |
| Decision | **Copy the hub pattern and the CAD session wrapper. Do not adopt the code base.** |

## What it is

An agent workspace for hardware design: KiCad boards and schematics, plus mechanical parts through SolidCraft and FreeCAD. Its own description is "an agent harness with deterministic viewers".

It does not run its own model loop. The hub starts the vendor agent programs (Claude, Codex, Grok, OpenCode and others) and serves them tools from its own MCP endpoint, so every provider gets the same tools.

## Architecture

- **Hub** (`native/host`): HTTP and WebSocket server, append-only event store, agent processes, KiCad integration, ordering.
- **Clients are dumb.** The repo rule is that decisions come from the hub or from a pure tested function, and every feature behaves the same on desktop and both phones.
- **Events stay decodable forever.** New event kinds may be added; the meaning of an old one never changes.
- **Tests never call a real model.** Stand-in agents replace the real ones.

## The SolidCraft wrapper

This is the part closest to what we need (`docs/SOLIDCRAFT-AGENTS.md`, `native/host/src/agents/solidcad.rs`).

One CAD server process runs per project, owned by the hub, and is re-served to agents as `solidcraft_<tool>`. The hub adds five tools of its own:

| Tool | Purpose |
|---|---|
| `solidcraft_look` | Several rendered views plus a text digest |
| `solidcraft_summary` | Parameters, features with errors, mass properties |
| `solidcraft_checkpoint` | List, save, restore |
| `solidcraft_status` | Session health |
| `solidcraft_call` | Escape hatch to any upstream tool |

What the hub does around every call:

| Step | Detail |
|---|---|
| Scope | The full tool list appears only if the project has CAD files (scan 4 folders deep, 20,000 entries at most, cached 10 s). Otherwise only `_call` and `_status`. |
| Paths | Made absolute; writes allowed only in the project design folder and the checkpoint folder. |
| Checkpoint | Before any change, the design file is copied if its bytes differ. The last 24 are kept. |
| Time budget | 20 s for control calls up to 600 s for open, export and batch. |
| Stall | Cancel, kill and replace the process, reopen from the last save, and return `{error, recovery, next}`. |
| Crash | Reads are retried on the new process. **Changes are never retried.** |
| Interrupted call | Reported once to the next caller. |
| Save | Straight after each successful edit. |
| Digest | Bodies, volume, bounding box and failing features after each change. |
| Look prompt | `next` tells the agent to look when geometry changed since it last looked. |
| Stuck | The same tool and arguments failing 3 times returns a `stuck` hint. |

Tests cover edit, stall, crash, interrupted caller, repeated failure and a viewer opening mid-session, all against a stand-in server.

## Measured: semantic tools against raw access

`docs/kicad-ipc-bench.md` reports eight board edits, each checked item by item against a reference edit. We did not rerun it.

| Comparison | Context tokens | Tool calls | Wall time | Cost | Passes |
|---|---|---|---|---|---|
| Raw protocol → semantic `kicad_edit` | 9.30M → 0.81M | 195 → 17 | 996 s → 158 s | US$12.22 → US$4.36 | 24/24 → 45/45 |
| Raw file editing → `kicad_edit` | 1.96M → 1.31M | 41 → 22 | 265 s → 141 s | US$2.84 → US$2.48 | 21/24 → 24/24 |

Two findings matter more than the totals:

- The three raw-file runs that failed **each reported success**. Self-report is not evidence.
- Raw file editing won on small one-block text edits. The semantic tool won where geometry or the tool's own rules were involved.

The archive screenshot quotes "92% fewer tokens, 8.5x faster". The repo's tables give 91% and 6.3x for the first comparison.

## Ordering

`docs/order.md` describes how a design becomes an order:

- `.backplane/intent.md` holds the person's goal.
- A `*.fab.json` beside each orderable thing gives kind, quantity, options and measured features. Kinds include `cnc` and `sheetmetal`.
- Price estimates send only kinds, options and features to the order server, **never the files**.
- "Buy it" opens a separate buy thread whose agent has only three tools: quote, status and ask.
- A DFM check stores the SHA-256 of the files it checked, and the card flags a part changed since its check.
- A test fails if the agent prompt does not name every option in the order catalogue.

## What does not work for us

- Checkpoints are whole-file copies, limited to 24, stored on one machine. That is undo, not an audit trail.
- Verification is a digest and pictures that the model compares for itself. There is no tolerance, DFM or CAM gate.
- Desktop-first. The docs say the SolidCraft CLI path is macOS-first and Windows is experimental.
- The operational surface is large: build sandboxes, self-hosted runners, several client apps.
- The public history is one squashed commit, so we cannot see how decisions evolved.

## Lessons for the Lightspeed harness

1. **One hub owns tools, permissions, persistence and recovery.** Models and clients plug in.
2. **Wrap every engineering tool call** with scope, checkpoint, time budget, recovery and a digest.
3. **Never retry a change after a crash.** Report it and let the caller inspect.
4. **Return `next` and `recovery` in every result**, so the model does not guess.
5. **Give ordering its own thread and a tiny tool set.**
6. **Bind every check to file hashes**, and show when a part changed after its check.
7. **Benchmark tool designs with real turns** and count tokens, calls, time, cost and checked passes.
