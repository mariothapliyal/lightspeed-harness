---
title: "Firecrawl Local — source review"
status: Current
last_updated_utc: "2026-11-27"
---

# Firecrawl Local

Source: [official repository](https://github.com/firecrawl/firecrawl); reviewed checkout: `cb8e1c09106eaa600dafad67806fbde5e0a708a8`.

Read Rust `apps/local/src/{serve,lib,scrape,crawl,guard}.rs`. The library handles local retrieval/extraction; HTTP handlers expose batch/crawl jobs and status/cancellation with in-memory state and expiration. Some capabilities can forward to the cloud and are distinct from local work. The inspected guard and server include network and trust checks; pages remain untrusted tool output. This is a web retrieval primitive, not CAD or persisted engineering workflow.

**Works in design:** lightweight standalone tool with a narrow adapter, local/remote distinction and structured failure. In-memory jobs are not durable/replayable across restart; cloud calls are a different confidentiality boundary. Embedded guard/server tests exist; not run (Rust dependency setup beyond review). No throughput/memory claim independently reproduced.

**Decision:** optional research tool only; copy the narrow boundary and explicit destination policy. Persist critical engineering jobs and evidence independently.
