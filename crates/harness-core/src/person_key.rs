//! Keys that bind a person's acts to that person (decision 0004).
//!
//! An approver registers a P-256 public key, the curve a Mac's Secure
//! Enclave holds. From then on the tenant's named people sign: nothing is
//! written in the name of a declared approver, or of anyone who ever had a
//! key, without a signature by one of their keys.
//!
//! What is signed is what is written: the content of every entry the act
//! writes, its time, its run link, and the newest entry the person saw, by
//! number and digest. So an entry cannot be changed, a signature cannot be
//! moved to another entry, and the history up to the entry the person saw
//! cannot be changed either, without breaking the signature. A person's
//! signature must name an entry no older than the last one written in their
//! name, so it serves once. It is checked when an entry is written and again
//! whenever the log is read.
//!
//! What it cannot show: that newer entries were cut off the end of a log.

use std::collections::{BTreeMap, VecDeque};

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::canonical;
use crate::error::{Error, Result};
use crate::event::{EventKind, RunLink};
use crate::ids::{ActorId, Digest, TenantId};
use crate::sourcing::SourcingState;

/// What a signed message says it is, so a signature for something else
/// cannot be taken for one of these.
pub const SIGNING_FORMAT: &str = "lightspeed-act/1";

/// How many keys a person may hold at once: one for each Mac, and one kept
/// somewhere safe.
pub const MAX_KEYS_PER_PERSON: usize = 4;

/// How many entries others may write while a person reads and signs.
pub const MAX_ENTRIES_WHILE_SIGNING: usize = 1024;

/// A place in a tenant's log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogPoint {
    pub seq: u64,
    /// The digest of that entry, or all zeros before the first.
    pub digest: Digest,
}

/// A person's signature over everything one act wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchSignature {
    /// The digest of the signer's public key, as registered.
    pub key: Digest,
    /// The newest entry of the log when the person signed.
    pub after: LogPoint,
    /// The digest of each entry's content, in order.
    pub entries: Vec<Digest>,
    /// ECDSA over P-256 with SHA-256, DER encoded, in hex.
    pub signature: String,
}

/// How an entry is signed. An act's entries are written together, and one
/// signature covers them all.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ActSignature {
    /// On the first entry the act wrote.
    Batch(Box<BatchSignature>),
    /// On each later one: the number of the first, whose signature covers it.
    With { with: u64 },
}

/// A record of the keys that sign named people's acts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersonKeyEvent {
    /// A key that signs `person`'s acts from now on. The tenant's first is
    /// signed by itself; every later one by a key registered before it: the
    /// person's own, or another approver's, who admits it.
    Registered {
        person: ActorId,
        /// The digest of the SEC1 public key.
        key: Digest,
        /// The SEC1 P-256 public key, uncompressed, in hex.
        public_key: String,
    },
    /// A key that no longer signs: revoked by the person, or, when it is
    /// lost, by another approver who has one.
    Revoked { person: ActorId, key: Digest },
}

/// A person's registered key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonKey {
    pub key: Digest,
    /// The SEC1 public key, uncompressed, in hex.
    pub public_key: String,
    /// The entry that registered it.
    pub registered_seq: u64,
    /// Who registered it: its person, or the approver who admitted them.
    pub registered_by: ActorId,
}

/// An act whose first entries have been read and whose others must follow.
#[derive(Clone, Debug, PartialEq, Eq)]
struct OpenBatch {
    first: u64,
    actor: ActorId,
    at_ms: u64,
    run: Option<RunLink>,
    /// The digests of the entries still to come, the next one last.
    rest: Vec<Digest>,
}

/// The keys of a tenant's people.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonKeys {
    /// The keys each person signs with now.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub current: BTreeMap<ActorId, Vec<PersonKey>>,
    /// Every key ever registered, and whose it was. A key is never
    /// registered twice, and once there is one the tenant's people sign.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub known: BTreeMap<Digest, ActorId>,
    /// The newest entry in the name of each person who signs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub last: BTreeMap<ActorId, u64>,
    #[serde(skip)]
    open: Option<OpenBatch>,
    /// While a whole log is read, the signatures found, to be checked
    /// together at the end. `None` when each is checked as it comes.
    #[serde(skip)]
    pending: Option<Vec<Pending>>,
}

/// A signature still to be checked against its key and message.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pending {
    seq: u64,
    public_key: String,
    message: Vec<u8>,
    signature: String,
}

/// One entry, as its signature is checked.
#[derive(Clone, Copy)]
pub(crate) struct SignedEntry<'a> {
    pub(crate) tenant: &'a TenantId,
    pub(crate) actor: &'a ActorId,
    pub(crate) run: Option<&'a RunLink>,
    pub(crate) at_ms: u64,
    pub(crate) seq: u64,
    pub(crate) kind: &'a EventKind,
    /// The digest of the entry's content, as it is stored. An entry with no
    /// signature needs none.
    pub(crate) content: Option<&'a Digest>,
    pub(crate) signed: Option<&'a ActSignature>,
}

impl PersonKeys {
    pub fn is_empty(&self) -> bool {
        self.known.is_empty()
    }

    /// Whether the tenant's people sign: from the first key on, for good.
    /// Revoking the last key does not turn it off, or a stolen name could be
    /// used again with no key at all.
    pub fn signing(&self) -> bool {
        !self.known.is_empty()
    }

    /// The keys `actor` signs with now.
    pub fn of(&self, actor: &ActorId) -> &[PersonKey] {
        self.current.get(actor).map_or(&[], Vec::as_slice)
    }

    /// Whether an entry in `actor`'s name needs their signature: the tenant
    /// signs, and they are a declared approver or once had a key.
    pub(crate) fn must_sign(&self, actor: &ActorId, sourcing: &SourcingState) -> bool {
        self.signing()
            && (sourcing.is_declared(actor) || self.known.values().any(|owner| owner == actor))
    }

    /// The keys that may sign an act of `actor` that begins with `kind`, or
    /// `None` when the act is not signed. The tenant's first registration is
    /// signed by the key it registers, to show the person holds it.
    pub(crate) fn signers(
        &self,
        actor: &ActorId,
        kind: Option<&EventKind>,
        sourcing: &SourcingState,
    ) -> Option<Vec<(Digest, String)>> {
        if self.must_sign(actor, sourcing) {
            return Some(
                self.of(actor)
                    .iter()
                    .map(|key| (key.key.clone(), key.public_key.clone()))
                    .collect(),
            );
        }
        match kind {
            Some(EventKind::PersonKey {
                record:
                    PersonKeyEvent::Registered {
                        person,
                        key,
                        public_key,
                    },
            }) if person == actor => Some(vec![(key.clone(), public_key.clone())]),
            _ => None,
        }
    }

    /// Whether a signature made at `after` may still be used by `actor`:
    /// `after` is an entry of this log, no older than the last one in their
    /// name and not too far back.
    pub(crate) fn usable(
        &self,
        actor: &ActorId,
        after: &LogPoint,
        heads: &VecDeque<LogPoint>,
    ) -> bool {
        let known = if after.seq == 0 {
            after.digest == Digest::zero() && heads.len() < MAX_ENTRIES_WHILE_SIGNING
        } else {
            heads.iter().rev().any(|head| head == after)
        };
        known && self.last.get(actor).is_none_or(|last| after.seq >= *last)
    }

    /// Checks how `entry` is signed, against the keys as they stand before
    /// it, and follows the act it belongs to.
    pub(crate) fn admit(
        &mut self,
        entry: SignedEntry<'_>,
        sourcing: &SourcingState,
        heads: &VecDeque<LogPoint>,
    ) -> Result<()> {
        let actor = entry.actor;
        if let Some(open) = &mut self.open {
            let follows = matches!(entry.signed, Some(ActSignature::With { with }) if *with == open.first)
                && open.actor == *actor
                && open.at_ms == entry.at_ms
                && open.run.as_ref() == entry.run
                && open.rest.last() == entry.content;
            if !follows {
                return Err(Error::invalid(
                    "signature",
                    format!(
                        "on entry {} covers entries that do not follow it as they were signed",
                        open.first
                    ),
                ));
            }
            open.rest.pop();
            if open.rest.is_empty() {
                self.open = None;
            }
            self.last.insert(actor.clone(), entry.seq);
            return Ok(());
        }
        let signers = self.signers(actor, Some(entry.kind), sourcing);
        let (signers, batch) = match (signers, entry.signed) {
            (None, None) => return Ok(()),
            (None, Some(_)) => {
                return Err(Error::invalid(
                    "signature",
                    format!(
                        "{actor} has no key registered in tenant {}, so their acts are not signed",
                        entry.tenant
                    ),
                ))
            }
            (Some(signers), None) => {
                return Err(unsigned(actor, entry.tenant, !signers.is_empty()))
            }
            (Some(_), Some(ActSignature::With { with })) => {
                return Err(Error::invalid(
                    "signature",
                    format!("on entry {with} does not cover this entry"),
                ))
            }
            (Some(signers), Some(ActSignature::Batch(batch))) => (signers, batch),
        };
        let public_key = signers
            .iter()
            .find(|(key, _)| *key == batch.key)
            .map(|(_, public_key)| public_key)
            .ok_or_else(|| {
                Error::invalid(
                    "signature",
                    format!(
                        "is made with key {}, not a key of {actor}'s",
                        batch.key.short()
                    ),
                )
            })?;
        if batch.after.seq >= entry.seq || !self.usable(actor, &batch.after, heads) {
            return Err(Error::invalid(
                "signature",
                format!(
                    "was made after entry {}, which is not a recent entry of this log since {actor}'s last act",
                    batch.after.seq
                ),
            ));
        }
        if batch.entries.first() != entry.content || batch.entries.is_empty() {
            return Err(Error::invalid(
                "signature",
                "is for other content than this entry's",
            ));
        }
        let message = signing_message(
            entry.tenant,
            actor,
            entry.run,
            entry.at_ms,
            &batch.after,
            &batch.entries,
        )?;
        match &mut self.pending {
            Some(pending) => pending.push(Pending {
                seq: entry.seq,
                public_key: public_key.clone(),
                message,
                signature: batch.signature.clone(),
            }),
            None => verify(public_key, &message, &batch.signature)?,
        }
        let mut rest: Vec<Digest> = batch.entries.iter().skip(1).cloned().collect();
        rest.reverse();
        if !rest.is_empty() {
            self.open = Some(OpenBatch {
                first: entry.seq,
                actor: actor.clone(),
                at_ms: entry.at_ms,
                run: entry.run.cloned(),
                rest,
            });
        }
        self.last.insert(actor.clone(), entry.seq);
        Ok(())
    }

    /// Before a whole log is read: checks its signatures together at the
    /// end, in [`PersonKeys::check_pending`], on every processor.
    pub(crate) fn defer(&mut self) {
        self.pending = Some(Vec::new());
    }

    /// Checks every signature kept since [`PersonKeys::defer`]. The first
    /// that does not hold is reported with its entry.
    pub(crate) fn check_pending(&mut self) -> Result<()> {
        let pending = self.pending.take().unwrap_or_default();
        let bad = |pending: &[Pending]| {
            pending.iter().find_map(|one| {
                verify(&one.public_key, &one.message, &one.signature)
                    .err()
                    .map(|error| (one.seq, error.to_string()))
            })
        };
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let share = pending.len().div_ceil(threads).max(16);
        let first = std::thread::scope(|scope| {
            let checks: Vec<_> = pending
                .chunks(share)
                .map(|part| scope.spawn(move || bad(part)))
                .collect();
            checks.into_iter().find_map(|check| match check.join() {
                Ok(found) => found,
                Err(_) => Some((0, "a signature check stopped".to_owned())),
            })
        });
        match first {
            None => Ok(()),
            Some((seq, reason)) => Err(Error::DamagedLog { seq, reason }),
        }
    }

    /// Refuses a log that ends part-way through a signed act.
    pub(crate) fn check_whole(&self) -> Result<()> {
        match &self.open {
            None => Ok(()),
            Some(open) => Err(Error::invalid(
                "signature",
                format!(
                    "on entry {} covers {} more entries than the log has",
                    open.first,
                    open.rest.len()
                ),
            )),
        }
    }

    /// Checks a key record against the keys as they stand, on write and on
    /// replay.
    pub(crate) fn check(&self, record: &PersonKeyEvent) -> Result<()> {
        match record {
            PersonKeyEvent::Registered {
                person,
                key,
                public_key,
            } => {
                let (stored, digest) = read_public_key(public_key)?;
                if &stored != public_key || &digest != key {
                    return Err(Error::invalid(
                        "public key",
                        "is not stored as uncompressed SEC1 hex with its digest",
                    ));
                }
                if let Some(owner) = self.known.get(key) {
                    return Err(Error::invalid(
                        "public key",
                        format!("was registered before, for {owner}; a key is registered once, so make a new one"),
                    ));
                }
                if self.of(person).len() >= MAX_KEYS_PER_PERSON {
                    return Err(Error::invalid(
                        "public key",
                        format!("is one too many: {person} has {MAX_KEYS_PER_PERSON} keys; revoke one first"),
                    ));
                }
                Ok(())
            }
            PersonKeyEvent::Revoked { person, key } => {
                if self.of(person).iter().any(|held| &held.key == key) {
                    return Ok(());
                }
                Err(Error::invalid(
                    "key",
                    format!("{} is not a key {person} signs with now", key.short()),
                ))
            }
        }
    }

    /// Who may write a key record. Whether they signed it is checked first,
    /// in [`PersonKeys::admit`].
    pub(crate) fn check_actor(
        &self,
        record: &PersonKeyEvent,
        actor: &ActorId,
        sourcing: &SourcingState,
    ) -> Result<()> {
        match record {
            PersonKeyEvent::Registered { person, .. } => {
                if !sourcing.is_declared(person) {
                    return Err(Error::invalid(
                        "person",
                        format!("{person} is not a declared approver; only a person named in the sourcing policy has a signing key"),
                    ));
                }
                if person != actor && !self.of(person).is_empty() {
                    return Err(Error::invalid(
                        "person",
                        format!("{person} signs here, so only {person} registers another key of theirs; if their keys are lost, revoke each one first, then admit the new one"),
                    ));
                }
                if person != actor && !(self.signing() && sourcing.is_declared(actor)) {
                    return Err(Error::invalid(
                        "person",
                        format!("{actor} cannot register a key for {person}: the first key in a tenant is registered by its own person, and later ones by an approver who has one"),
                    ));
                }
                Ok(())
            }
            PersonKeyEvent::Revoked { person, key } => {
                if person != actor && (!sourcing.is_declared(actor) || self.of(actor).is_empty()) {
                    return Err(Error::invalid(
                        "person",
                        format!("{actor} cannot revoke {person}'s key: only {person}, or another declared approver who has a key, may"),
                    ));
                }
                let others = self.current.iter().any(|(owner, keys)| {
                    sourcing.is_declared(owner)
                        && keys.iter().any(|held| owner != person || &held.key != key)
                });
                if !others {
                    return Err(Error::invalid(
                        "key",
                        "is the last one any approver has, and with none left nobody could approve anything or register another; register a second key first",
                    ));
                }
                Ok(())
            }
        }
    }

    pub(crate) fn apply(&mut self, record: &PersonKeyEvent, actor: &ActorId, seq: u64) {
        match record {
            PersonKeyEvent::Registered {
                person,
                key,
                public_key,
            } => {
                self.known.insert(key.clone(), person.clone());
                self.current
                    .entry(person.clone())
                    .or_default()
                    .push(PersonKey {
                        key: key.clone(),
                        public_key: public_key.clone(),
                        registered_seq: seq,
                        registered_by: actor.clone(),
                    });
            }
            PersonKeyEvent::Revoked { person, key } => {
                if let Some(keys) = self.current.get_mut(person) {
                    keys.retain(|held| &held.key != key);
                    if keys.is_empty() {
                        self.current.remove(person);
                    }
                }
            }
        }
    }
}

/// The refusal of an unsigned act in the name of a person who signs.
/// `has_key` is false when they have no key now, so nothing they could sign
/// with.
pub(crate) fn unsigned(actor: &ActorId, tenant: &TenantId, has_key: bool) -> Error {
    if has_key {
        Error::invalid(
            "signature",
            format!("{actor} signs in tenant {tenant}, so every act in their name must be signed with their key: lsh --sign-key, or Touch ID in the Mac app"),
        )
    } else {
        Error::invalid(
            "signature",
            format!("the approvers of tenant {tenant} sign their acts and {actor} has no key there, so nothing can be written in their name; an approver who has one admits theirs with lsh person register-key --person {actor}"),
        )
    }
}

/// The bytes a person signs, as canonical JSON.
pub fn signing_message(
    tenant: &TenantId,
    actor: &ActorId,
    run: Option<&RunLink>,
    at_ms: u64,
    after: &LogPoint,
    entries: &[Digest],
) -> Result<Vec<u8>> {
    canonical::to_bytes(&json!({
        "format": SIGNING_FORMAT,
        "tenant": tenant,
        "actor": actor,
        "run": run,
        "at_ms": at_ms,
        "after": after,
        "entries": entries,
    }))
}

fn from_hex(what: &'static str, text: &str) -> Result<Vec<u8>> {
    let bad = || Error::invalid(what, "is not hex");
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(bad());
    }
    (0..text.len())
        .step_by(2)
        .map(|at| {
            text.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(bad)
        })
        .collect()
}

/// Lower-case hex of `bytes`.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads a SEC1 P-256 public key in hex. Returns the key in the form it is
/// stored, uncompressed hex, and its digest.
pub fn read_public_key(hex: &str) -> Result<(String, Digest)> {
    let bytes = from_hex("public key", hex)?;
    let key = VerifyingKey::from_sec1_bytes(&bytes)
        .map_err(|_| Error::invalid("public key", "is not a P-256 public key"))?;
    let stored = key.to_sec1_bytes();
    Ok((to_hex(&stored), Digest::of(&stored)))
}

/// Checks `signature` (DER, hex) by `public_key` (SEC1, hex) over `message`.
pub(crate) fn verify(public_key: &str, message: &[u8], signature: &str) -> Result<()> {
    let bytes = from_hex("public key", public_key)?;
    let key = VerifyingKey::from_sec1_bytes(&bytes)
        .map_err(|_| Error::invalid("public key", "is not a P-256 public key"))?;
    let der = from_hex("signature", signature)?;
    let signature = Signature::from_der(&der)
        .map_err(|_| Error::invalid("signature", "is not a DER ECDSA signature"))?
        // A signature and its mirror image both hold; Apple's may be either.
        .normalize_s();
    key.verify(message, &signature).map_err(|_| {
        Error::invalid(
            "signature",
            "does not match the person's key over what was written",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::SigningKey;

    #[test]
    fn a_mirrored_signature_holds_and_a_wrong_key_or_message_does_not() {
        let key = SigningKey::from_slice(&[11; 32]).unwrap();
        let public = to_hex(&key.verifying_key().to_sec1_bytes());
        let signature: Signature = key.sign(b"act");
        verify(&public, b"act", &to_hex(&signature.to_der().to_bytes())).unwrap();
        let (r, s) = signature.split_scalars();
        let mirrored = to_hex(&Signature::from_scalars(r, -*s).unwrap().to_der().to_bytes());
        verify(&public, b"act", &mirrored).unwrap();
        assert!(verify(&public, b"another", &mirrored).is_err());
        let other = SigningKey::from_slice(&[12; 32]).unwrap();
        let other = to_hex(&other.verifying_key().to_sec1_bytes());
        assert!(verify(&other, b"act", &mirrored).is_err());
    }

    #[test]
    fn a_public_key_is_stored_uncompressed_and_bad_ones_are_refused() {
        let key = SigningKey::from_slice(&[12; 32]).unwrap();
        let public = to_hex(&key.verifying_key().to_sec1_bytes());
        let compressed = to_hex(&key.verifying_key().to_sec1_point(true).to_bytes());
        let (stored, digest) = read_public_key(&compressed).unwrap();
        assert_eq!(stored, public);
        assert_eq!(read_public_key(&public).unwrap().1, digest);
        for bad in ["zz", "04", "+4", ""] {
            assert!(read_public_key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_signature_is_stored_whole_on_the_first_entry_and_by_number_on_the_others() {
        let batch = ActSignature::Batch(Box::new(BatchSignature {
            key: Digest::of(b"k"),
            after: LogPoint {
                seq: 4,
                digest: Digest::of(b"4"),
            },
            entries: vec![Digest::of(b"a"), Digest::of(b"b")],
            signature: "00".into(),
        }));
        for signed in [batch, ActSignature::With { with: 5 }] {
            let text = serde_json::to_string(&signed).unwrap();
            assert_eq!(serde_json::from_str::<ActSignature>(&text).unwrap(), signed);
        }
    }
}
