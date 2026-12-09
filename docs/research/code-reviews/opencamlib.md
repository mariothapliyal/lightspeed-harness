---
title: "OpenCAMLib — source review"
status: Current
last_updated_utc: "2026-12-10"
---

# OpenCAMLib

Source: [official repository](https://github.com/aewallin/opencamlib); reviewed checkout: `1a450b7c3d3b669224a2a5d09aab7f319794574c`.

Read `src/algo/waterline.hpp`, `batchpushcutter.cpp`, `src/dropcutter`, `src/cutters` and wrapper directories. Cutter/contact primitives and STL surfaces yield cutter-location points/loops, rather than a whole shop job. Waterline generates X/Y fibres, uses batch push-cutter operations, and orders their intersections with weave into loops. C++ is wrapped for Python and other runtimes; no tool/agent loop, controller, or drawing semantics.

**Works in design:** clear bounded numerical primitives that can be compared independently to known geometry/CAM output. Tessellation, sample spacing and chosen cutter model bound what conclusions are valid. There is no complete fixture/holder/dynamics/stock/post release proof in these primitives. Examples across C++/Python/Node/Emscripten were inspected for coverage shape; nothing built or run here.

**Decision:** useful as an offline comparator/algorithm layer, not a replacement for verified device-aware job planning. Review LGPL distribution implications first. Superseded on 2026-12-10: Mario archived the in-house machining engine ([Vendor CAM and handoff](../../20-vendor-cam-and-handoff.md)), so this role has lapsed.
