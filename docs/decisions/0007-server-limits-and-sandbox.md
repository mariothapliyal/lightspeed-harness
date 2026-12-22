---
title: "0007: Server limits, and refusing unsandboxed workers"
status: Proposed
last_updated_utc: "2026-12-22"
---

# 0007: Server limits, and refusing unsandboxed workers

**Raised:** 2026-12-22, findings 8, 9, 10 and 19 of the December 2026 review.
**Approved:** not yet.

## Decision

Built and proposed as defaults, each a flag of `lsh serve-http`:

| Limit | Default | Flag |
|---|---|---|
| Connections at once from one client address | 8 | `--max-connections-per-address` |
| Time to send the request headers | 5 s | (fixed) |
| Trial sign-ups per client address | 5 an hour | `--trial-registrations-per-address-per-hour` |
| Calls by one trial token | 60 a minute | `--trial-rate-limit-per-minute` |
| Storage of one trial tenant | 16 MiB | `--trial-storage-quota-mib` |
| A trial idle in memory before it is dropped | 10 minutes | (fixed; see [doc 25](../25-preflight-onboarding-and-physics-quotes.md)) |

`serve-http` refuses to start with a design or assembly worker declared `"sandbox": "none"` unless given `--allow-unsandboxed-workers`, for local development only. On Linux, a worker may now be declared `"sandbox": "linux"` (Landlock and a seccomp filter).

Pull request 127 built the same setting with bubblewrap. This replaces it and keeps the rest of that change: the design worker's limits on processor time, memory, file size and open files, its clean environment, the total output limit, and the check of source paths. Bubblewrap needs a program installed and unprivileged user namespaces. The cloud machine this was built on does not have the program, and the test accepted "the sandbox did not start" as a pass, so there the isolation was never tried. Landlock needs Linux 6.2 and nothing installed, and its tests run the isolation or fail.

## Why

Read and run in the tests (commits `a7ad589`, `9ded1e8`, `d386fff`, `41a8997`): before, one address could hold every connection, a trial sign-up had only a shared per-minute limit, a request with an unread body could be read as a second request, and on Linux a worker ran with the server's own permissions.

## Consequences

- Behind a reverse proxy, `--trusted-proxy` must be set, or every client shares the proxy's limits.
- What Landlock does not do that bubblewrap did: the worker shares the machine's process and mount view. It cannot read `/proc`, and from Linux 6.12 it cannot signal other processes, but it can ask whether a file whose path it knows exists.
- No SolidCraft or build123d worker has run in the Linux sandbox.
- In the Linux sandbox, changing a file's mode silently does nothing.
- Two new dependencies: `landlock` 0.4.8 and `seccompiler` 0.5.0.
