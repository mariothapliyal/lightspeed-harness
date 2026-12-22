---
title: "0005: Prove an app update came from Lightspeed"
status: Proposed
last_updated_utc: "2026-12-22"
---

# 0005: Prove an app update came from Lightspeed

**Raised:** 2026-12-22, finding 11 of the December 2026 review.
**Approved:** not yet.

## Decision

Proposed, in order of preference:

1. Sign and notarise the app with a Lightspeed Apple Developer ID, and have the updater require the new bundle to satisfy the running app's designated requirement (the same Team ID).
2. Without a Developer ID: the release workflow signs the archive's SHA-256 with an Ed25519 key held only in the repository's secrets, and the app carries the public key and refuses an update whose signature does not verify.

Either needs something only the owner can provide: an Apple Developer account, or a signing key stored as a repository secret.

## Why

Read, not run: `scripts/build_mac_app.sh` signs the app ad hoc (`codesign --sign -`). The updater (`MacUpdate.unpack` in `macos/App/MacUpdate.swift`) checks the archive against a checksum file from the same release, the bundle id, the version, and `codesign --verify`, which any ad hoc signature passes. So anyone who can publish a release on the repository, or swap its assets, can ship code the app installs and runs. Gatekeeper also warns on first open, because the app is not notarised.

## Considered

- Keep the checksum only. Rejected: the checksum comes from the same place as the archive.

## Consequences

Option 1 also removes the first-open warning. Option 2 changes only the release workflow and the updater, and needs a test that a wrongly signed archive is refused.
