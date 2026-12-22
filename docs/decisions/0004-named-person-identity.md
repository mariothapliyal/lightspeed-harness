---
title: "0004: Bind a named person's acts to a key that person holds"
status: Approved
last_updated_utc: "2026-12-22"
---

# 0004: Bind a named person's acts to a key that person holds

**Raised:** 2026-12-22, finding 12 of the December 2026 review.
**Approved:** 2026-12-22, by Mario.

## Decision

Each named person (an approver in the tenant's sourcing policy) registers a P-256 public key with the hub, through the staff command `person.register_key`, signed with that key. From then on the hub refuses any entry written in that person's name, in that tenant, unless it carries their signature over the command's digest and the newest log entry they saw. On a Mac the key lives in the Secure Enclave and each signature asks for Touch ID or the login password; elsewhere it is a P-256 key file.

## As built

Built and run on Linux (`cargo test`); the Mac signing was checked only in the Mac app workflow, with a software key, since CI Macs have no Secure Enclave.

- **Every act, not four commands.** The proposal named four acts. Signing only those leaves a hole: anyone could change the sourcing policy in the person's name, unsigned, and name themselves an approver. So every entry in a keyed person's name is signed, and replay checks each signature again (`crates/harness-core/src/person_key.rs`, `TenantState::apply`).
- **Approvers without a key.** Once any approver in the policy has a key, an approver without one is not a named person until they register one. Otherwise an unsigned caller could act in that approver's name instead.
- **What is signed.** The canonical JSON of the format `lightspeed-act/1`, the tenant, the actor, the command's digest and the newest entry's number. The hub works out the command's digest itself and writes the command only straight after that entry, so a signature cannot be moved to another command or used twice. Each entry stores the signature (`signed` on the entry), so anyone reading the log can check it.
- **Revoking.** A key is revoked by its person, or, when it is lost, by another approver who signs with a key of their own. A key is registered once per tenant and never taken back.
- **`lsh`.** `--sign-key PATH` (or `LSH_SIGN_KEY`) signs with a PEM key, PKCS#8 or SEC1, such as `openssl ecparam -name prime256v1 -genkey -out key.pem` writes. `--signing-request` prints what to sign and runs nothing that writes; `--signature HEX --signed-seq N` runs the command with a signature made elsewhere. `lsh person register-key`, `revoke-key` and `keys`.
- **Mac app.** Settings, General, Signing key: create a Secure Enclave key, then register it in the workspace. While the workspace holds it as the actor's key, every change asks `lsh` what to sign, signs it, and runs it signed. The person is asked for Touch ID or the login password once for each thing they ask for, such as an import, which takes several commands. A key signs only for the name it was made for. Drawing a part to show it is nobody's act: it runs as `mac-app`, unsigned. Activity shows which key signed each entry.
- **Not built.** SSH keys (`ssh-keygen -Y sign` signs its own format, not the plain ECDSA the hub checks) and hardware keys other than the Secure Enclave.

## Limits

A key in a Secure Enclave cannot be copied. If a tenant has one approver and their Mac is lost, nobody can revoke the key, so nobody can act as a named person there again. The app says so before it registers a sole approver's key. How a sole approver should recover is not decided.

The first registration is trusted as it comes: someone who can run `lsh` as a named person before that person registers can register a key in their name. The person sees it when their own registration is refused, and another approver with a key can revoke it. Signatures bind acts to keys, not keys to people: who holds a key is still a matter of trust outside the hub.

## Why

Read, not run: the hub records whatever actor name the caller gives. The Mac app takes it from a text field in Settings ("Your actor name", `macos/App/LedgerPages.swift`), and `lsh` from `--actor` or `LSH_ACTOR`. Anyone who can run `lsh` on the data folder can approve a release as any named person. The release gate's approvals, and the evidence bundle that names them, are only as strong as that text field.

## Considered

- Ask for Touch ID in the Mac app before these acts. Shows a person is at the Mac, but not which person, and `lsh` on the same folder skips it. Worth doing as well, not instead.
- Operating-system accounts: one data folder per account. Works for one person per Mac only, and not for a shared hub.

## Consequences

A new event kind for registered keys (`person_key`), an optional `signed` field on every entry, and an `lsh` way to sign. Existing logs keep reading: entries before the change stay as recorded, with no signature.
