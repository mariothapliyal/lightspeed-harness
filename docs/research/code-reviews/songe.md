---
title: "Songe — source review"
status: Current
last_updated_utc: "2026-11-27"
---

# Songe

Source: [official repository](https://github.com/sous-labs/songe); reviewed checkout: `38becb9cdd709707798646e16fd6178094d9407c`.

Read `src/songe/pipeline.py:next_update`, `reading/store.py`, `sleep/gate.py:decide`, and the sleep stage modules. The pipeline records observations, assembles training and held-out evidence, evaluates model changes, and can swap accepted checkpoints; it is not a geometry/modeling harness. Paired inputs must match, non-finite or unsupported tool evaluation can refuse, and the gate considers drift and degraded behavior.

**Works in design:** promotion is separately measurable, explainable and reversible. In the judged branch the resampling unit is an individual judged moment, while the unjudged branch clusters by conversation; related examples can look more independent than they are. Use grouping by job/revision/customer for our own held-out evaluation, with explicit rights and opt-in; avoid auto-promoting engineering rules or learning from customer data by default. `tests/test_gate.py` and `test_lessons.py` inspected; full suite/training not run.

**Decision:** copy paired promotion and drift/health gates; start with reviewed knowledge/configuration, not fine-tuning as a shortcut for deterministic correctness.
