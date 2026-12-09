---
title: "Code reviews: what the source actually does"
status: Current
last_updated_utc: "2026-12-10"
---

# Code reviews

Each page here reviews one public code base named in the Panacea archive. Every review states the repository, the exact commit read, what was run and what was only read.

Systems in the archive with no public source are listed at the bottom. For those we have screenshots and marketing claims only, which are not engineering evidence.

## How to read the "Ran" column

- **Tests run**: we ran the project's test suite here and report the result.
- **Read only**: we read code, tests and docs but did not build or run them. Claims on those pages describe the source, not observed behaviour.

## Agent harnesses and engineering engines

| System | Commit | Licence | Language | Ran | Strongest idea | Main limit for us | Decision |
|---|---|---|---|---|---|---|---|
| [camlib](camlib.md) | `0251488` | MIT | Rust, Python | Tests run: 513 passed, 5 ignored | Job digest, per-move stock checks, decode the posted G-code, export gate | Not proven on a real machine; no 4/5-axis | Adopt the design; evaluate as CAM core; role lapsed when the machining engine was archived on 2026-12-10 |
| [Backplane](backplane.md) | `73c00c4` | MIT | Rust, Swift, Kotlin, C++, Python | Read only | One hub serves every model the same tools; CAD session wrapper with checkpoint and recovery | No engineering verification; large operational surface | Copy the pattern |
| [SolidCraft](solidcraft.md) | `41c56c9` | Apache-2.0 / MIT, brand licence | Rust | Read only | Everything is a command; predict-then-measure modelling skill; two-oracle tests | Young kernel; no CAM or PMI | Superseded: adopted as the default CAD engine ([decision](../../05-geometry-and-cad.md#kernel-choice), Mario, 2026-12-07) |
| [CADGenBench](cadgenbench.md) | `33304cf` | Apache-2.0 | Python | Read only | Validity gate, separate interface score, edits scored against "do nothing" | No tolerances, machining or cost | Adopt scoring ideas; one outside benchmark |
| [Draftwright](draftwright.md) | `b1e7484` | AGPL-3.0 | Rust | Read only | Declarative Spec embedded in every output; reports what it could not state | AGPL; draws but does not verify | Learn; do not link |
| [Backplane KiCad fork](backplane-kicad.md) | `516c414` | GPL | C++ | Read only | Headless API over the same commands as the desktop | A listed command is not always implemented | Learn: discover capabilities by running them |
| [KiStack](kistack.md) | `dd6852f` | MIT-style | Markdown skills | Read only | Hand-written domain skills, pinned by commit | Electronics only | Copy the idea |
| [AgentForge](agentforge.md) | `19ac59a` | MIT | Python | Read only | Tool reliability standard | Coding agent, not engineering | Use as a checklist |

## Geometry and CAM foundations

| System | Commit | Licence | Language | Ran | Role | Main limit for us | Decision |
|---|---|---|---|---|---|---|---|
| [Open CASCADE (OCCT)](occt.md) | `4dbfdcc` | LGPL-2.1 with exception | C++ | Read only | Exact B-rep kernel and STEP exchange | Valid shape is not design intent or tolerance proof | Evaluate behind pinned workers |
| [CadQuery](cadquery.md) | `37f9043` | Apache-2.0 | Python on OCCT | Read only | Parametric modelling scripts; already optional in Panacea | Selectors are not stable IDs; scripts are arbitrary Python | Candidate kernel adapter, sandboxed. On 2026-12-08 Mario chose build123d as the one OCCT library; CadQuery is kept for a later look ([issue 87](https://github.com/mariothapliyal/lightspeed-harness/issues/87)) |
| [build123d](build123d.md) | `ecef934` | Apache-2.0 | Python on OCCT | Read only | Parametric modelling scripts | Same identity and sandbox limits | Chosen on 2026-12-08 (Mario) as the one OCCT library, pinned at 0.11.1; the fixture comparison with CadQuery was not run |
| [FreeCAD CAM](freecad-cam.md) | `b2385bb` | LGPL | Python, C++ | Read only | Job, tool, operation and post structure; about 45 post scripts | Tied to the FreeCAD document and runtime | Reference and offline comparator; role lapsed when the machining engine was archived on 2026-12-10 |
| [OpenCAMLib](opencamlib.md) | `1a450b7` | LGPL-2.1 | C++ | Read only | Drop-cutter, push-cutter and waterline primitives | Primitives only; no job, stock or post proof | Offline comparator; role lapsed when the machining engine was archived on 2026-12-10 |
| [OpenSCAD](openscad.md) | `e11e0d0` | GPL | C++ | Read only | Script plus parameters gives reproducible CSG | Mesh and CSG, not exact B-rep with PMI | Simple reference input only |

## Adjacent systems

| System | Commit | Licence | Ran | Why it is in the archive | Decision |
|---|---|---|---|---|---|
| [TRELLIS.2](trellis-2.md) | `75fbf01` | MIT | Read only | Image to 3D mesh | Concept input only; never shop authority |
| [Praxis-1](praxis-1.md) | `2042edf` | Apache-2.0 | Read only | Robot policy with checkpoints and simulator | Learn the evaluation seams; not a dependency |
| [Songe](songe.md) | `38becb9` | Apache-2.0 | Read only | Gated model self-improvement | Copy the promotion gate |
| [Firecrawl](firecrawl-local.md) | `cb8e1c0` | AGPL | Read only | Local web retrieval tool | Optional research tool |

The first eight reviews are the detailed ones. The foundation and adjacent reviews are shorter because those projects are components, not harnesses.

## Named in the archive, no public source found

For these we could not read code, so nothing about how they work is verified.

| System | What the archive shows | Status |
|---|---|---|
| Kyrall | Agentic CAD product | Closed product; no source |
| FaenoCAD | Bring-your-own-agent CAD concept | Screenshot only; no repository or site confirmed |
| MecAgent | CAD copilot | Closed product; no source |
| "SMC Harness v1.2" | A CADGenBench leaderboard row at 0.866 | Leaderboard claim only |
| Standard Physics / Archimedes | Engineering agent | Closed product; no source |
| twentyfour26 | Engineering agent | Closed product; no source |
| CloudNC CAM Assist | CAM automation | Closed product; no source |
| Fabworks | Online ordering | Closed product; no source |
| solidSF, Skyfall SKY-001 | Product pages and screenshots | Closed product; no source |
| Benedikt Seidel's industrial harness | A described design | Screenshot only |

The [landscape](../landscape.md) page covers each of these and gives the links that were confirmed.

## Licence summary

Lightspeed OS is to be largely proprietary, so licence type decides how a component may be used.

| Licence | Projects | What it means for us |
|---|---|---|
| MIT, Apache-2.0 | camlib, Backplane, SolidCraft code, CADGenBench, CadQuery, build123d, AgentForge, TRELLIS.2, Praxis-1, Songe | Can be embedded, with notices kept |
| LGPL | OCCT, FreeCAD, OpenCAMLib | Usable as a replaceable library or separate process; packaging obligations need a check before shipping |
| GPL, AGPL | OpenSCAD, Backplane KiCad fork, Draftwright, Firecrawl | Do not link into proprietary code. Separate-process or hosted use needs legal advice first |

This table is a working summary from each repository's licence file, not legal advice.

## Ten patterns that recur across the code

1. One hub owns tools, permissions, state and recovery; models plug in. (Backplane)
2. Every surface runs the same typed commands. (SolidCraft)
3. Semantic tools beat raw access where geometry or rules are involved, and the saving is measurable. (Backplane benchmark)
4. A self-reported success is not evidence. (Backplane benchmark, SolidCraft skill)
5. Identity comes from a hash of the declared job. (camlib)
6. The checker must not trust the code it checks. (camlib, SolidCraft oracle)
7. Refuse instead of approximating, and say how to fix it. (camlib, AgentForge)
8. Gates sit in the export path, not in the prompt. (camlib, CADGenBench)
9. Outputs carry the recipe that made them and a list of what could not be stated. (Draftwright)
10. Rules are paired with the command that enforces them, and exception lists only shrink. (SolidCraft)
