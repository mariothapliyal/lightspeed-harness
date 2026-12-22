//! Decision 0004: a declared approver registers a signing key, and from then
//! on every entry written in their name carries their signature over the
//! command and the newest entry they saw. Unsigned, stale, reused or
//! mismatched signatures are refused when written and when the log is
//! replayed. See docs/decisions/0004-named-person-identity.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::AtomicU64;
use std::sync::Arc;

use harness_core::event::{EventKind, FsEventLog};
use harness_core::hub::Signed;
use harness_core::person_key::{to_hex, PersonKeyEvent};
use harness_core::state::TenantState;
use harness_core::{Command, Digest, Hub, PartId, ToolResult};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};

mod common;
use common::*;

fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_slice(&[seed; 32]).unwrap()
}

fn public_key(key: &SigningKey) -> String {
    to_hex(&key.verifying_key().to_sec1_bytes())
}

/// What `who` signs with `key` to run `command` now.
fn sign(hub: &Hub, who: &str, key: &SigningKey, command: &Command) -> Signed {
    let request = hub.signing_request(&actor(who), command).unwrap();
    let signature: Signature = key.sign(&request.message);
    Signed {
        seq: request.seq,
        signature: to_hex(&signature.to_der().to_bytes()),
    }
}

/// Runs `command` as `who`, signed with `key`.
fn signed(hub: &Hub, who: &str, key: &SigningKey, command: Command) -> ToolResult {
    let signature = sign(hub, who, key, &command);
    hub.execute_signed(&actor(who), command, Some(signature))
}

fn register(key: &SigningKey) -> Command {
    Command::RegisterPersonKey {
        public_key: public_key(key),
    }
}

fn part(name: &str) -> Command {
    Command::CreatePart {
        part: PartId::parse(name).unwrap(),
        name: name.to_owned(),
    }
}

/// A hub whose sourcing policy names mario and bob, with mario's key.
fn keyed() -> (tempfile::TempDir, Hub, SigningKey) {
    let dir = tempfile::tempdir().unwrap();
    let hub = open(dir.path(), &Arc::new(AtomicU64::new(START)));
    ok(declare_policy(&hub, "mario", &["mario", "bob"]));
    let key = signing_key(7);
    // Registering proves the person holds the key: unsigned, or signed with
    // another key, it is refused.
    refused(
        &hub.execute(&actor("mario"), register(&key)),
        "must be signed",
    );
    let wrong = sign(&hub, "mario", &signing_key(8), &register(&key));
    refused(
        &hub.execute_signed(&actor("mario"), register(&key), Some(wrong)),
        "does not match",
    );
    ok(signed(&hub, "mario", &key, register(&key)));
    (dir, hub, key)
}

#[test]
fn a_person_with_a_key_signs_every_act_in_their_name() {
    let (dir, hub, key) = keyed();

    refused(
        &hub.execute(&actor("mario"), part("plate")),
        "must be signed",
    );
    let first = sign(&hub, "mario", &key, &part("plate"));
    ok(hub.execute_signed(&actor("mario"), part("plate"), Some(first.clone())));

    // The same signature again: the log has moved on.
    refused(
        &hub.execute_signed(&actor("mario"), part("plate"), Some(first)),
        "sign the command again",
    );
    // A signature over another command.
    let other = sign(&hub, "mario", &key, &part("bracket"));
    refused(
        &hub.execute_signed(&actor("mario"), part("lid"), Some(other)),
        "does not match",
    );
    // Another key.
    let stranger = sign(&hub, "mario", &signing_key(9), &part("lid"));
    refused(
        &hub.execute_signed(&actor("mario"), part("lid"), Some(stranger)),
        "does not match",
    );
    ok(signed(&hub, "mario", &key, part("lid")));

    // An agent with no key acts unsigned, and cannot sign.
    ok(hub.execute(&actor("claude"), part("agent-part")));
    let borrowed = sign(&hub, "claude", &key, &part("other"));
    refused(
        &hub.execute_signed(&actor("claude"), part("other"), Some(borrowed)),
        "no key registered",
    );

    // Replay checks every signature again, so the state rebuilds the same.
    let tenant = actor("mario").tenant;
    let state = hub.state(&tenant).unwrap();
    assert_eq!(hub.verify(&tenant).unwrap(), state);
    let events = FsEventLog::new(dir.path()).read(&tenant).unwrap();
    let signed_entries = events
        .iter()
        .filter(|event| event.body.signed.is_some())
        .count();
    assert_eq!(signed_entries, 3, "the key, plate and lid are signed");
    assert_eq!(state.person_keys.current.len(), 1);
}

#[test]
fn an_unsigned_entry_in_a_keyed_persons_name_fails_replay() {
    let (dir, hub, _key) = keyed();
    let tenant = actor("mario").tenant;
    let log = FsEventLog::new(dir.path());
    let honest = log.read(&tenant).unwrap();
    let forged = log
        .append_all(
            &tenant,
            &harness_core::ActorId::parse("mario").unwrap(),
            START,
            None,
            vec![EventKind::PartCreated {
                part: PartId::parse("forged").unwrap(),
                name: "Forged".into(),
            }],
        )
        .unwrap();
    let mut events = honest;
    events.extend(forged);
    let error = TenantState::replay(&events).unwrap_err();
    assert!(error.to_string().contains("must be signed"), "{error}");
    assert!(hub.verify(&tenant).is_err());
}

#[test]
fn an_approver_without_a_key_is_not_a_named_person_while_others_sign() {
    let (_dir, hub, mario) = keyed();
    // bob is declared but has no key, so cannot change the policy in an
    // unsigned call: anyone could write that in his name.
    refused(&declare_policy(&hub, "bob", &["bob"]), "no signing key");
    let listed = ok(hub.execute(&actor("claude"), Command::PersonKeys));
    assert!(
        listed
            .findings
            .iter()
            .any(|finding| finding.contains("bob")),
        "{listed:#?}"
    );
    // bob registers a key of his own and may act again, signed.
    let bob = signing_key(21);
    ok(signed(&hub, "bob", &bob, register(&bob)));
    let policy = Command::Product(harness_core::ProductCommand::Sourcing(
        harness_core::sourcing::SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(serde_json::json!({
                "offer_validity_days": 45, "gst_basis_points": 1500, "approvers": ["mario", "bob"]
            }))
            .unwrap(),
        },
    ));
    ok(signed(&hub, "bob", &bob, policy));
    // A key is registered once: mario cannot take bob's.
    refused(
        &signed(&hub, "mario", &mario, register(&bob)),
        "registered before",
    );
}

#[test]
fn a_key_is_revoked_by_its_person_or_by_another_approver_who_signs() {
    let (_dir, hub, mario) = keyed();
    let key = Digest::parse(
        hub.state(&actor("mario").tenant)
            .unwrap()
            .person_keys
            .current[&harness_core::ActorId::parse("mario").unwrap()]
            .key
            .as_str(),
    )
    .unwrap();
    let revoke = || Command::RevokePersonKey {
        person: harness_core::ActorId::parse("mario").unwrap(),
        key: key.clone(),
    };
    // An agent, or an approver with no key, cannot revoke it.
    refused(&hub.execute(&actor("claude"), revoke()), "cannot revoke");
    refused(&hub.execute(&actor("bob"), revoke()), "cannot revoke");
    let bob = signing_key(31);
    ok(signed(&hub, "bob", &bob, register(&bob)));
    ok(signed(&hub, "bob", &bob, revoke()));
    // mario now has no key while bob signs, so mario is not a named person
    // until he registers a new key; the old one is never taken back.
    refused(&declare_policy(&hub, "mario", &["mario"]), "no signing key");
    refused(
        &signed(&hub, "mario", &mario, register(&mario)),
        "registered before",
    );
    let fresh = signing_key(32);
    ok(signed(&hub, "mario", &fresh, register(&fresh)));
    let state = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(state.person_keys.known.len(), 3);
    assert!(matches!(
        FsEventLog::new(_dir.path())
            .read(&actor("mario").tenant)
            .unwrap()
            .iter()
            .filter_map(|event| match &event.body.kind {
                EventKind::PersonKey { record } => Some(record.clone()),
                _ => None,
            })
            .nth(2),
        Some(PersonKeyEvent::Revoked { .. })
    ));
}

#[test]
fn a_key_is_registered_only_by_a_declared_approver_for_themselves() {
    let dir = tempfile::tempdir().unwrap();
    let hub = open(dir.path(), &Arc::new(AtomicU64::new(START)));
    ok(declare_policy(&hub, "mario", &["mario"]));
    let key = signing_key(41);
    refused(
        &signed(&hub, "claude", &key, register(&key)),
        "not a declared approver",
    );
    refused(
        &hub.execute(
            &actor("mario"),
            Command::RegisterPersonKey {
                public_key: "04abcd".into(),
            },
        ),
        "not a P-256 public key",
    );
}
