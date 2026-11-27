---
title: "Open CASCADE Technology — source review"
status: Current
last_updated_utc: "2026-11-27"
---

# Open CASCADE Technology

Source: [official repository](https://github.com/Open-Cascade-SAS/OCCT); reviewed checkout: `4dbfdcc448c0b3e565488afcd626c84483172db9`.

Modeling data, modeling algorithms and data exchange are separate modules. Read `src/ModelingAlgorithms/TKTopAlgo/BRepCheck/BRepCheck_Analyzer.hxx` (`TopoDS_Shape`, geometry/topology checks and `IsValid`) and `src/DataExchange/TKDESTEP/STEPCAFControl/STEPCAFControl_Reader.hxx` (unit of transfer is the XDE document, not a naked display mesh). The code is an exact CAD kernel and exchange substrate, not an agent runner, CAD history model, or drawing/CAM verifier.

**Works in design:** keeping shape validity and rich exchange separate avoids forcing one simplistic representation on every tool. Kernel validity does not imply design intent, drawing completeness, tolerance compliance, accessibility or semantic round-trip. Native build and upstream DRAW regression corpus not run. Distribution is LGPL 2.1 with an OCCT exception or a separate commercial route; assess obligations for the intended packaging.

**Decision:** evaluate behind pinned workers and expose kernel/exchange diagnostics, not raw kernel objects; require independent artefact-level engineering checks on top.
