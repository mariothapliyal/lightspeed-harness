---
title: "0004: Bind a named person's acts to a key that person holds"
status: Proposed
last_updated_utc: "2026-12-22"
---

# 0004: Bind a named person's acts to a key that person holds

**Raised:** 2026-12-22, finding 12 of the December 2026 review.
**Approved:** not yet.

## Decision

Proposed: each named person (an approver in the tenant's sourcing policy) registers a public key with the hub, once, through a staff command. Accepting a finding, approving a release, recording a qualification step and adopting a design proposal then carry a signature by that person's key over the command's digest and the state seq they saw. The hub refuses one without a valid signature. On a Mac the key lives in the Secure Enclave and each signature asks for Touch ID or the login password; on Linux, an SSH or hardware key. Until this is decided, nothing changes.

## Why

Read, not run: the hub records whatever actor name the caller gives. The Mac app takes it from a text field in Settings ("Your actor name", `macos/App/LedgerPages.swift`), and `lsh` from `--actor` or `LSH_ACTOR`. Anyone who can run `lsh` on the data folder can approve a release as any named person. The release gate's approvals, and the evidence bundle that names them, are only as strong as that text field.

## Considered

- Ask for Touch ID in the Mac app before these acts. Shows a person is at the Mac, but not which person, and `lsh` on the same folder skips it. Worth doing as well, not instead.
- Operating-system accounts: one data folder per account. Works for one person per Mac only, and not for a shared hub.

## Consequences

A new event kind for registered keys, a signature field on four commands, and an `lsh` way to sign. Existing logs keep reading: approvals before the change stay as recorded, marked unsigned.
