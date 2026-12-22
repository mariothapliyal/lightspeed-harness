//! Keys that bind a person's acts to that person (decision 0004).
//!
//! A person registers a P-256 public key, the curve a Mac's Secure Enclave
//! holds. From then on the hub refuses any entry written in that person's
//! name, in that tenant, unless it carries their signature over the
//! command's digest and the newest entry they saw. The signature is stored
//! with each entry, so anyone reading the log can check it again; replay
//! does. A person with no key is as before: the hub records the name the
//! caller gives.

use std::collections::BTreeMap;

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::canonical;
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::ids::{ActorId, Digest, TenantId};

/// What a signed message says it is, so a signature for something else
/// cannot be taken for one of these.
pub const SIGNING_FORMAT: &str = "lightspeed-act/1";

/// A person's signature over one command, stored with each entry it wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActSignature {
    /// The digest of the signer's public key, as registered.
    pub key: Digest,
    /// The digest of the command, as the hub reads it.
    pub command: Digest,
    /// The newest entry of the tenant's log when the person signed: the
    /// command is written only straight after it.
    pub seq: u64,
    /// ECDSA over P-256 with SHA-256, DER encoded, in hex.
    pub signature: String,
}

/// A record of the keys that sign named people's acts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PersonKeyEvent {
    /// A named person registers the key that signs their acts from now
    /// on. The entry is signed with that key, or, when it replaces one,
    /// with the key it replaces.
    Registered {
        person: ActorId,
        /// The digest of the SEC1 public key.
        key: Digest,
        /// The SEC1 P-256 public key, uncompressed, in hex.
        public_key: String,
    },
    /// A person's key no longer signs their acts: revoked by the person,
    /// or, when the key is lost, by another named person who has a key.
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
}

/// The keys of a tenant's people.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonKeys {
    /// Each person's current key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub current: BTreeMap<ActorId, PersonKey>,
    /// Every key ever registered, and whose it was, so a signature stays
    /// checkable after its key is revoked. A key is never registered twice.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub known: BTreeMap<Digest, ActorId>,
}

impl PersonKeys {
    pub fn is_empty(&self) -> bool {
        self.current.is_empty() && self.known.is_empty()
    }

    /// The key `actor` signs with now, if any.
    pub fn of(&self, actor: &ActorId) -> Option<&PersonKey> {
        self.current.get(actor)
    }

    /// Checks a key record against the keys as they stand, on write and
    /// on replay.
    pub(crate) fn check(&self, record: &PersonKeyEvent) -> Result<()> {
        match record {
            PersonKeyEvent::Registered {
                key, public_key, ..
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
                Ok(())
            }
            PersonKeyEvent::Revoked { person, key } => match self.of(person) {
                Some(current) if &current.key == key => Ok(()),
                Some(current) => Err(Error::invalid(
                    "key",
                    format!(
                        "{} is not {person}'s current key, {}",
                        key.short(),
                        current.key.short()
                    ),
                )),
                None => Err(Error::invalid(
                    "key",
                    format!("{person} has no key registered"),
                )),
            },
        }
    }

    /// Who may write a key record: a named person registers their own key;
    /// a key is revoked by its person, or by another named person who signs
    /// with a key of their own.
    pub(crate) fn check_actor(
        &self,
        record: &PersonKeyEvent,
        actor: &ActorId,
        sourcing: &crate::sourcing::SourcingState,
    ) -> Result<()> {
        match record {
            PersonKeyEvent::Registered { person, .. } => {
                if person != actor {
                    return Err(Error::invalid(
                        "person",
                        format!("{actor} cannot register a key for {person}; each person registers their own"),
                    ));
                }
                if !sourcing.is_declared(actor) {
                    return Err(Error::invalid(
                        "person",
                        format!("{actor} is not a declared approver; only a person named in the sourcing policy registers a signing key"),
                    ));
                }
                Ok(())
            }
            PersonKeyEvent::Revoked { person, .. } if person == actor => Ok(()),
            PersonKeyEvent::Revoked { person, .. } => {
                if !sourcing.is_declared(actor) || self.of(actor).is_none() {
                    return Err(Error::invalid(
                        "person",
                        format!("{actor} cannot revoke {person}'s key: only {person}, or another declared approver with a key of their own, may"),
                    ));
                }
                Ok(())
            }
        }
    }

    pub(crate) fn apply(&mut self, record: &PersonKeyEvent, seq: u64) {
        match record {
            PersonKeyEvent::Registered {
                person,
                key,
                public_key,
            } => {
                self.known.insert(key.clone(), person.clone());
                self.current.insert(
                    person.clone(),
                    PersonKey {
                        key: key.clone(),
                        public_key: public_key.clone(),
                        registered_seq: seq,
                    },
                );
            }
            PersonKeyEvent::Revoked { person, .. } => {
                self.current.remove(person);
            }
        }
    }
}

/// The bytes a person signs: the tenant, who acts, the command and the
/// newest entry they saw, as canonical JSON.
pub fn signing_message(
    tenant: &TenantId,
    actor: &ActorId,
    command: &Digest,
    seq: u64,
) -> Result<Vec<u8>> {
    canonical::to_bytes(&json!({
        "format": SIGNING_FORMAT,
        "tenant": tenant,
        "actor": actor,
        "command": command,
        "seq": seq,
    }))
}

fn from_hex(what: &'static str, text: &str) -> Result<Vec<u8>> {
    let bad = || Error::invalid(what, "is not hex");
    if !text.len().is_multiple_of(2) {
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
fn verify(public_key: &str, message: &[u8], signature: &str) -> Result<()> {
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
            "does not match the person's key over this command and log position",
        )
    })
}

/// The key an entry by `actor` must be signed with, given the keys before
/// it: the person's current key, or, for the entry that registers their
/// first key, that key itself, to show they hold it.
fn expected_key(keys: &PersonKeys, actor: &ActorId, kind: &EventKind) -> Option<(Digest, String)> {
    if let Some(current) = keys.of(actor) {
        return Some((current.key.clone(), current.public_key.clone()));
    }
    match kind {
        EventKind::PersonKey {
            record:
                PersonKeyEvent::Registered {
                    person,
                    key,
                    public_key,
                },
        } if person == actor => Some((key.clone(), public_key.clone())),
        _ => None,
    }
}

/// The key `actor` signs an entry of `kind` with: see [`expected_key`].
pub(crate) fn signing_key(
    keys: &PersonKeys,
    actor: &ActorId,
    kind: Option<&EventKind>,
) -> Option<Digest> {
    match kind {
        Some(kind) => expected_key(keys, actor, kind).map(|(key, _)| key),
        None => keys.of(actor).map(|current| current.key.clone()),
    }
}

/// Checks the signature an entry carries, against the keys as they stand
/// before it. An entry by a person with a key must carry their signature;
/// an entry by anyone else carries none. `seq` is the entry's own number:
/// the signer saw an earlier one.
pub(crate) fn check_signed(
    keys: &PersonKeys,
    tenant: &TenantId,
    actor: &ActorId,
    kind: &EventKind,
    signed: Option<&ActSignature>,
    seq: u64,
) -> Result<()> {
    match (expected_key(keys, actor, kind), signed) {
        (None, None) => Ok(()),
        (None, Some(_)) => Err(Error::invalid(
            "signature",
            format!("{actor} has no key registered in tenant {tenant}, so their acts are not signed"),
        )),
        (Some(_), None) => Err(Error::invalid(
            "signature",
            format!(
                "{actor} has a key registered in tenant {tenant}, so every act in their name must be signed with it; sign with lsh --sign-key, or with Touch ID in the Mac app"
            ),
        )),
        (Some((key, public_key)), Some(signed)) => {
            if signed.key != key {
                return Err(Error::invalid(
                    "signature",
                    format!("is made with key {}, not {actor}'s key {}", signed.key.short(), key.short()),
                ));
            }
            if signed.seq >= seq {
                return Err(Error::invalid(
                    "signature",
                    format!("names entry {}, not one before entry {seq}", signed.seq),
                ));
            }
            let message = signing_message(tenant, actor, &signed.command, signed.seq)?;
            verify(&public_key, &message, &signed.signature)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::SigningKey;

    fn person() -> ActorId {
        ActorId::parse("mario").unwrap()
    }

    fn tenant() -> TenantId {
        TenantId::parse("acme").unwrap()
    }

    fn signing_key(seed: u8) -> SigningKey {
        SigningKey::from_slice(&[seed; 32]).unwrap()
    }

    fn public_hex(key: &SigningKey) -> String {
        to_hex(&key.verifying_key().to_sec1_bytes())
    }

    fn sign(key: &SigningKey, command: &Digest, seq: u64) -> ActSignature {
        let (_, digest) = read_public_key(&public_hex(key)).unwrap();
        let message = signing_message(&tenant(), &person(), command, seq).unwrap();
        let signature: Signature = key.sign(&message);
        ActSignature {
            key: digest,
            command: command.clone(),
            seq,
            signature: to_hex(&signature.to_der().to_bytes()),
        }
    }

    fn keys_with(key: &SigningKey) -> PersonKeys {
        let (public_key, digest) = read_public_key(&public_hex(key)).unwrap();
        let mut keys = PersonKeys::default();
        keys.known.insert(digest.clone(), person());
        keys.current.insert(
            person(),
            PersonKey {
                key: digest,
                public_key,
                registered_seq: 1,
            },
        );
        keys
    }

    fn act() -> EventKind {
        EventKind::PartCreated {
            part: crate::ids::PartId::parse("plate").unwrap(),
            name: "Plate".into(),
        }
    }

    #[test]
    fn a_key_holder_signs_and_a_wrong_or_missing_signature_is_refused() {
        let key = signing_key(7);
        let keys = keys_with(&key);
        let command = Digest::of(b"create plate");
        let good = sign(&key, &command, 4);
        check_signed(&keys, &tenant(), &person(), &act(), Some(&good), 5).unwrap();

        assert!(check_signed(&keys, &tenant(), &person(), &act(), None, 5).is_err());
        let other = sign(&signing_key(8), &command, 4);
        assert!(check_signed(&keys, &tenant(), &person(), &act(), Some(&other), 5).is_err());
        let mut moved = good.clone();
        moved.command = Digest::of(b"something else");
        assert!(check_signed(&keys, &tenant(), &person(), &act(), Some(&moved), 5).is_err());
        let mut later = good.clone();
        later.seq = 5;
        assert!(check_signed(&keys, &tenant(), &person(), &act(), Some(&later), 5).is_err());
        let agent = ActorId::parse("agent").unwrap();
        check_signed(&keys, &tenant(), &agent, &act(), None, 5).unwrap();
        assert!(check_signed(&keys, &tenant(), &agent, &act(), Some(&good), 5).is_err());
    }

    #[test]
    fn a_first_key_is_registered_with_a_signature_by_itself() {
        let key = signing_key(9);
        let (public_key, digest) = read_public_key(&public_hex(&key)).unwrap();
        let register = EventKind::PersonKey {
            record: PersonKeyEvent::Registered {
                person: person(),
                key: digest,
                public_key,
            },
        };
        let command = Digest::of(b"register");
        let keys = PersonKeys::default();
        check_signed(
            &keys,
            &tenant(),
            &person(),
            &register,
            Some(&sign(&key, &command, 0)),
            1,
        )
        .unwrap();
        assert!(check_signed(&keys, &tenant(), &person(), &register, None, 1).is_err());
        let other = sign(&signing_key(10), &command, 0);
        assert!(check_signed(&keys, &tenant(), &person(), &register, Some(&other), 1).is_err());
    }

    #[test]
    fn a_mirrored_signature_holds_too() {
        let key = signing_key(11);
        let keys = keys_with(&key);
        let command = Digest::of(b"c");
        let mut signed = sign(&key, &command, 2);
        let der = from_hex("signature", &signed.signature).unwrap();
        let signature = Signature::from_der(&der).unwrap();
        let (r, s) = signature.split_scalars();
        let mirrored = Signature::from_scalars(r, -*s).unwrap();
        signed.signature = to_hex(&mirrored.to_der().to_bytes());
        check_signed(&keys, &tenant(), &person(), &act(), Some(&signed), 3).unwrap();
    }

    #[test]
    fn a_public_key_is_stored_uncompressed_and_bad_ones_are_refused() {
        let key = signing_key(12);
        let compressed = to_hex(&key.verifying_key().to_sec1_point(true).to_bytes());
        let (stored, digest) = read_public_key(&compressed).unwrap();
        assert_eq!(stored, public_hex(&key));
        assert_eq!(read_public_key(&public_hex(&key)).unwrap().1, digest);
        assert!(read_public_key("zz").is_err());
        assert!(read_public_key("04").is_err());
    }
}
