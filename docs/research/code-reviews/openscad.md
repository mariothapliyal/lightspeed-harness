---
title: "OpenSCAD — source review"
status: Current
last_updated_utc: "2026-11-27"
---

# OpenSCAD

Source: [official repository](https://github.com/openscad/openscad); reviewed checkout: `e11e0d0634ab37d4b9c6eae9b74eaaf4d46408c1`.

Read `src/openscad.cc` CLI parse/customizer/export path and the `src/core`, `src/geometry/{cgal,manifold}` and `src/gui/ai` boundaries. A script and optional parameter set build a CSG program; preview and final export take different paths. The checkout also has a GUI chat surface (`ChatWidget`, `AIDock`), which is not the headless design compiler. This is not OCCT B-rep modeling plus semantic PMI.

**Works in design:** a parameter set and versioned script make useful reproduce-and-diff inputs, with separately testable exported geometry. Preview success, script syntax and solid fit are different checks. CSG/mesh workflows are weaker for importing/editing exact customer designs with tolerance/datum semantics. Upstream checks include CSG-text and image/export regression families under `tests`; not run because the native build was not set up.

**Decision:** use as a simple synthetic input/reference, not the authoritative CNC design exchange or the agent interaction pattern.
