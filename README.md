# Lightspeed Harness

The engineering-agent harness for Lightspeed OS, by Lightspeed Metal Limited (Auckland, New Zealand).

It lets AI agents design, check, quote, plan and release machined parts, with every result tied to evidence. It includes its own machining engine for 3-axis, 4-axis, 3+2 and simultaneous 5-axis work. It serves Lightspeed's own component R&D and customers' agents on the same contracts, and it does not depend on any one AI model, CAD or CAM engine, or machine.

**Status: design phase.** This repository currently holds the research and the design. No harness code exists yet, and nothing here has run on a real machine.

## Why it exists

Many products generate 3D geometry. Few prove a result is correct, and fewer connect that proof to a real machine and a measured part. The harness is built around one chain of evidence:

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

Start with the [documentation index](docs/README.md).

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

## Repository checks

```sh
python3 scripts/check_docs.py
```

Checks that every document has frontmatter and that every relative link resolves. It runs on each pull request.

## Licence

Proprietary. Copyright Lightspeed Metal Limited. All rights reserved. Open sourcing may be considered later.
