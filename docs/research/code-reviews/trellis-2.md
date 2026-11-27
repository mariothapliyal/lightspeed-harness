---
title: "Microsoft TRELLIS.2 — source review"
status: Current
last_updated_utc: "2026-11-27"
---

# Microsoft TRELLIS.2

Source: [official repository](https://github.com/microsoft/TRELLIS.2); reviewed checkout: `75fbf0183001ed9876c8dbb35de6b68552ee08bd`.

Read `trellis2/pipelines/trellis2_image_to_3d.py:Trellis2ImageTo3DPipeline.run`, decoder stages, and `example.py` / `o-voxel/o_voxel/postprocess.py`. An image and seed feed sparse structure, shape and texture latent flows; decoding returns `MeshWithVoxel` for render/GLB, with a resolution/cascade configuration and token bound. Example remeshing and decimation are display/export transformations, not preservation of an exact model. No engineering tool loop or exact CAD kernel.

**Works in design:** alternate input devices can produce useful visual hypotheses; provenance should include image/seed/model/settings. No dimensional truth, feature history, scale calibration, GD&T, mating proof or manufacturability from a single image. GPU/weights/native packages absent; example not run and no claimed performance reproduced.

**Decision:** isolate in a concept-only input adapter with explicit unmeasured/approximate status; promote a separately reconstructed and verified part, never the generated mesh as shop authority.
