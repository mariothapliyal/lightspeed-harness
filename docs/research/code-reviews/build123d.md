---
title: "build123d — source review"
status: Current
last_updated_utc: "2026-12-08"
---

# build123d

Source: [official repository](https://github.com/gumyr/build123d); reviewed checkout: `ecef934937b37e3faa62ad90c2e6cb15b21b4640`.

Read `src/build123d/build_common.py:Builder`, `build_part.py:BuildPart`, `importers.py:import_step`, and `exporters3d.py:_create_xde/export_step`. Builder contexts add geometry to typed part/sketch/line operations; algebra mode composes shapes without the current Builder. Shape operations use OCP/OpenCASCADE; exchange uses a distinct importer/exporter, with an XDE document seam. There is no model/tool loop or approval logic.

**Works in design:** separates exact objects from representation, offers concise parameterised edits, and supports explicit workplanes and location values. Ambient Builder contexts and units at boundaries are easy to confuse, and selectors lose identity after topology changes. Do not equate shape export with exact tolerance/PMI round-trip. Tests include direct-API assemblies/solids, Builder and import/export; not run (OCP dependencies not installed).

**Decision:** test Builder and algebra styles as adapters over the same typed task fixtures alongside CadQuery. Prefer explicit variables/units and independent artifact validity; choose on results, not fluent code aesthetics. On 2026-12-08 Mario chose build123d as the harness's one OCCT library, pinned at 0.11.1. The fixture comparison with CadQuery proposed here was not run.
