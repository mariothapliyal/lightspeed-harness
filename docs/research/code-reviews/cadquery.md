---
title: "CadQuery — source review"
status: Current
last_updated_utc: "2026-12-08"
---

# CadQuery

Source: [official repository](https://github.com/CadQuery/cadquery); reviewed checkout: `37f9043e2e2ce6d82f4d3db9104d981a61699ab5`.

Read `cadquery/cq.py:Workplane/CQContext`, `selectors.py:StringSyntaxSelector`, `occ_impl/shapes.py`, and `occ_impl/importers/__init__.py:_importStep`. The fluent workplane stack and shared pending state drive OCP/OpenCASCADE geometry; selectors query the resulting topology. STEP reader converts OCCT shapes into the Workplane result with units; assemblies/export are separate. `cqgi.py` compiles and executes ordinary Python in an environment: no tenant/security boundary or agent loop.

**Works in design:** concise parametric recipes, explicit geometric query syntax and multiple exchange formats. Face order and topology-derived queries are not stable design IDs; return structured “target changed/ambiguous” evidence when an edit alters selection. Standard shape import is not a preservation guarantee for assembly metadata or all PMI. Repo geometry/selector/import tests inspected, not run; OCP and CadQuery are absent from the review test environment.

**Decision:** candidate exact-kernel adapter already used optionally by Panacea. Generate bounded declarative changes where possible, isolate any script execution, and compare topology/mating intent independently from API success. On 2026-12-08 Mario chose build123d as the harness's one OCCT library, and CadQuery is kept for a later look in [issue 87](https://github.com/mariothapliyal/lightspeed-harness/issues/87).
