---
title: "FreeCAD CAM (Path) — source review"
status: Current
last_updated_utc: "2026-12-10"
---

# FreeCAD CAM (Path)

Source: [official repository](https://github.com/FreeCAD/FreeCAD); reviewed checkout: `b2385bb6c4d959542f4a8e9f0926ddbec9fbbce8`.

Read `src/Mod/CAM/Path/Main/Job.py:ObjectJob`, `Op/Base.py:ObjectOp`, and the `Post`, `Tool` and `Dressup` subtrees. A document job binds model/workpiece, tools and operation records; operations compute paths, dress-ups transform them, and controller post-processing is separate. Job model links/frames are explicit, but tied to FreeCAD document recompute and resources. Underyling Part shapes use OCCT, with no bundled general LLM loop in the reviewed CAM path.

**Works in design:** useful precedent for job/template/tool separation and deterministic command inspection. Native document, Qt, Python/module and runtime requirements need qualification; headless compatibility is not established by source alone. CAM tests include `CAMTests/TestPathJobModelLinks.py`, `TestPathWorkplane.py`, `TestPathProfile.py`, `TestDrillingPostIntegration.py`, and controller-specific tests. Not run; no built FreeCAD runtime. Generated paths and post output are not independent validation or cell release.

**Decision:** prototype as an offline adapter or reference implementation, preserve native frames explicitly, and never use document internals as the Lightspeed workflow schema. Superseded on 2026-12-10: Mario archived the in-house machining engine ([Vendor CAM and handoff](../../20-vendor-cam-and-handoff.md)), so this role has lapsed.
