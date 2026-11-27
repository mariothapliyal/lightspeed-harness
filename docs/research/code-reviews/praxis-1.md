---
title: "Runway Praxis-1 — source review"
status: Current
last_updated_utc: "2026-11-27"
---

# Runway Praxis-1

Source: [official repository](https://github.com/runwayml/praxis-1-oss); reviewed checkout: `2042edf6f5512294f9242636ee1ce235153b96f0`.

Read `praxis/pipeline.py:PraxisPipeline/Session.step`, `robot_io.py`, `checkpoint.py:validate_config/verify_checksums`, `serve` and `eval/offline_action_error.py`. A policy ingests video/state/text, samples an action chunk and uses embodiment-specific normalization/frames to emit commands. Checkpoint loading, WebSocket/sidecar server and MuJoCo simulation are distinct; they share policy rather than reimplement it. The controller-specific adapters show why open weights do not mean one runtime action space works for all rigs.

**Works in design:** version checkpoints and transforms; compare offline error and closed-loop behavior separately, using fixed scenario fixtures and latency/rig tests. No CAD kernel, process certification, CNC planning, or independent safety controller. `tests/serve`, rig-frame and simulator tests exist; not run because Torch/runtimes absent; no robot used.

**Decision:** learn from observation/action, evaluation and simulator seams. Keep any proposed actions disconnected from shop authority without independent qualification; not an initial dependency.
