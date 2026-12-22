---
title: "0004: Bind a named person's acts to a key that person holds"
status: Approved
last_updated_utc: "2026-12-22"
---

# 0004: Bind a named person's acts to a key that person holds

**Raised:** 2026-12-22, finding 12 of the December 2026 review.
**Approved:** 2026-12-22, by Mario.

## Decision

An approver in the tenant's sourcing policy registers a P-256 public key with the hub, through the staff command `person.register_key`. From the tenant's first key on, nothing is written there in an approver's name without a signature, by one of that person's keys, over exactly what is written. On a Mac the key lives in the Secure Enclave and signing asks for Touch ID or the login password; elsewhere it is a P-256 key file.

## As built

Built and run on Linux (`cargo test`). The Mac side is checked by the Mac app workflow with a software key, since CI Macs have no Secure Enclave: no Touch ID prompt has been seen.

- **What is signed is what is written.** The canonical JSON of the format `lightspeed-act/1`, the tenant, the actor, the run link, the time, the number and digest of the newest entry the person saw, and the digest of every entry the act writes. So an entry cannot be changed, a signature cannot be moved to another entry, and the history up to the entry the person saw cannot be changed, without breaking the signature. The first version, never merged, signed the command's digest and an entry number; a copied signature then passed `lsh verify`.
- **One use.** A person's signature must name an entry no older than the last one in their name, so it serves once. An unused one lapses 15 minutes after the person was asked.
- **Others may write meanwhile.** The hub plans the act and checks it against every rule, asks for the signature with no lock held, then writes. Nobody is asked to sign what would be refused. What others wrote in between does not matter as long as the act would still write the same. If it would not, the person is asked again, at most four times. An entry whose meaning depends on other records says so in itself: an approval names what it rested on, and a delivery the item that arrived. So neither can be written, or moved, behind a change its person had not seen. Any other failure, such as a full disk, is told at once and nothing is tried again. A job run asks after the engine has finished, and does not run it again. A person who could not sign is refused before the engine starts.
- **Every act, not four commands.** Signing only the four acts first proposed leaves a hole: anyone could change the sourcing policy in the person's name, unsigned, and name themselves an approver.
- **Approvers without a key.** Once the tenant has had a key, nothing can be written in the name of an approver who has none, or of anyone who ever had one. Revoking a key never makes a name free to use.
- **Whose key it is.** The first key in a tenant is registered by its own person and signed with itself. Every later one is signed by a key already registered: the person's own or, for a person who holds none, another approver's, who admits them. So nobody can add a key to the name of a person who signs, and an approver with no key is no way in. `lsh person keys` lists who registered each key.
- **Losing a key.** A person may hold up to four keys. The first registration needs a second key kept somewhere else (`--recovery-key`), or an explicit `--no-recovery`. The last key any approver has cannot be revoked, and a policy must name an approver who has one. Another approver may revoke a lost key, and admit the person again once they hold none. Both acts stand in the log in that approver's name.
- **Replay.** Every signature is checked again whenever the log is read (`crates/harness-core/src/person_key.rs`, `TenantState::replay`), on all processors, and a bad one is reported with its entry.
- **Acts from before.** What was written in an approver's name before the tenant's first key is taken as it stands, except an approval of a program: that counts only once it is signed. What it rests on, accepted findings included, is then covered by the signature.
- **A head put back.** `events.head` names the newest entry. When a whole signed act follows it, the head is an old copy, or a program stopped just before it wrote the new one. Every write and `lsh verify` then stop and name `lsh verify --restore-head`, which brings the act back. An unsigned command left there was never answered, and is set aside.
- **`lsh`.** `lsh person new-key --out FILE` makes a key. `--sign-key PATH` (or `LSH_SIGN_KEY`) signs with a PEM key, PKCS#8 or SEC1. `--sign-with-caller` is for a program that starts `lsh`: `lsh` prints one line, `{"sign": {"tenant", "actor", "summary", "writes", "message_hex"}}`, and reads one line back, `{"public_key", "signature"}` or `{"refused": "why"}`. `lsh person register-key`, `revoke-key` and `keys`.
- **Mac app.** Settings, General, Signing key: create a Secure Enclave key, register it with a recovery key saved to a file, add another person's or another Mac's key, and revoke one. Each signature has its own Touch ID prompt, which says what the act does in the hub's words, and says so when the hub asks again because something it rests on changed. A key signs only for the name it was made for. Drawing a part to show it, storing a file the person chose and measuring a new revision are nobody's statement: they run as `mac-app`, unsigned, so that the one prompt of an act names the act and not the file stored for it. Activity shows which key signed each entry.
- **The gateway never signs.** A call over MCP or HTTP in the name of a person who signs is refused.
- **Not built.** SSH keys (`ssh-keygen -Y sign` signs its own format, not the plain ECDSA the hub checks) and hardware keys other than the Secure Enclave.

## Limits

- **The first key is trusted as it comes.** Before a tenant's first key, anyone who can run `lsh` there can act as an approver, or register the first key as one. Check who holds it with `lsh person keys`.
- **The end of a log can be cut off.** Someone who can write the data folder can remove entries from the end, with the head to match, and nothing inside the folder shows it. Entries after a person's last signature are not covered until they sign again.
- **Keys, not people.** Signatures bind acts to keys. Who holds a key is a matter of trust outside the hub, and `--no-recovery` with one lost key locks a tenant for good.

## Why

Read, not run: the hub records whatever actor name the caller gives. The Mac app takes it from a text field in Settings ("Your actor name", `macos/App/LedgerPages.swift`), and `lsh` from `--actor` or `LSH_ACTOR`. Anyone who can run `lsh` on the data folder can approve a release as any named person. The release gate's approvals, and the evidence bundle that names them, are only as strong as that text field.

## Considered

- Ask for Touch ID in the Mac app before these acts. Shows a person is at the Mac, but not which person, and `lsh` on the same folder skips it. Worth doing as well, not instead.
- Operating-system accounts: one data folder per account. Works for one person per Mac only, and not for a shared hub.

## Consequences

A new event kind for registered keys (`person_key`), an optional `signed` field on every entry, and an `lsh` way to sign. The first entry of an act holds the signature; its other entries name the first (`{"with": 12}`). Existing logs keep reading: entries before the first key stay as recorded, with no signature. Each signature takes about 0.2 ms of processor time to check whenever the log is read.
