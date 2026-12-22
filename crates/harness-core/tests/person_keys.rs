//! Decision 0004: once an approver registers a key, nothing is written in an
//! approver's name without a signature over exactly what is written, made
//! after that person's last act. Checked when it is written and whenever the
//! log is read. See docs/decisions/0004-named-person-identity.md.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use harness_core::event::{Event, EventKind, FsEventLog};
use harness_core::hub::{KeySignature, PersonSigner, SigningRequest};
use harness_core::person_key::{to_hex, ActSignature};
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::{
    canonical, ActorId, Command, Context, Digest, Error, Hub, PartId, ProductCommand, RunLink,
    ToolResult,
};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{json, Value};

mod common;
use common::*;

fn key(seed: u8) -> SigningKey {
    SigningKey::from_slice(&[seed; 32]).unwrap()
}

fn public(key: &SigningKey) -> String {
    to_hex(&key.verifying_key().to_sec1_bytes())
}

fn key_digest(key: &SigningKey) -> Digest {
    Digest::of(&key.verifying_key().to_sec1_bytes())
}

/// Signs with one key, counts how often it is asked, and may first let
/// something else happen, as a person who takes a moment does.
struct Hand {
    key: SigningKey,
    asked: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<SigningRequest>>>,
    meanwhile: Box<dyn Fn(usize) + Send + Sync>,
}

impl PersonSigner for Hand {
    fn sign(&self, request: &SigningRequest) -> Result<KeySignature, Error> {
        let asked = self.asked.fetch_add(1, Ordering::SeqCst);
        self.seen.lock().unwrap().push(request.clone());
        (self.meanwhile)(asked);
        let signature: Signature = self.key.sign(&request.message);
        Ok(KeySignature {
            public_key: public(&self.key),
            signature: to_hex(&signature.to_der().to_bytes()),
        })
    }
}

/// A hub whose user signs with `key`, and how often they were asked.
fn signs_after(
    root: &Path,
    key: &SigningKey,
    meanwhile: impl Fn(usize) + Send + Sync + 'static,
) -> (Hub, Arc<AtomicUsize>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let hand = Hand {
        key: key.clone(),
        asked: Arc::clone(&asked),
        seen: Arc::default(),
        meanwhile: Box::new(meanwhile),
    };
    (plain(root).with_person_signer(Box::new(hand)), asked)
}

fn signs(root: &Path, key: &SigningKey) -> Hub {
    signs_after(root, key, |_| ()).0
}

fn plain(root: &Path) -> Hub {
    open(root, &Arc::new(AtomicU64::new(START)))
}

fn part(name: &str) -> Command {
    Command::CreatePart {
        part: PartId::parse(name).unwrap(),
        name: name.to_owned(),
    }
}

fn register(key: &SigningKey) -> Command {
    Command::RegisterPersonKey {
        public_key: public(key),
        person: None,
        recovery_key: None,
        no_recovery: true,
    }
}

fn admit(person: &str, key: &SigningKey) -> Command {
    Command::RegisterPersonKey {
        public_key: public(key),
        person: Some(ActorId::parse(person).unwrap()),
        recovery_key: None,
        no_recovery: false,
    }
}

fn revoke(person: &str, key: &SigningKey) -> Command {
    Command::RevokePersonKey {
        person: ActorId::parse(person).unwrap(),
        key: key_digest(key),
    }
}

fn policy(approvers: &[&str], days: u32) -> Command {
    Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
        content: serde_json::from_value(json!({
            "offer_validity_days": days, "gst_basis_points": 1500, "approvers": approvers
        }))
        .unwrap(),
    }))
}

/// A tenant whose policy names mario and bob, where mario has a key.
fn keyed() -> (tempfile::TempDir, SigningKey) {
    let dir = tempfile::tempdir().unwrap();
    ok(plain(dir.path()).execute(&actor("mario"), policy(&["mario", "bob"], 30)));
    let mario = key(7);
    ok(signs(dir.path(), &mario).execute(&actor("mario"), register(&mario)));
    (dir, mario)
}

fn log(root: &Path) -> Vec<Event> {
    FsEventLog::new(root).read(&actor("mario").tenant).unwrap()
}

/// The log's lines, for a test that forges it.
fn lines(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join("lightspeed/events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Writes `entries` as the tenant's log, numbered and chained anew, as
/// someone who can write the data folder and knows the format could.
fn forge(root: &Path, mut entries: Vec<Value>) {
    let mut prev = json!(Digest::zero());
    let mut text = String::new();
    for (index, entry) in entries.iter_mut().enumerate() {
        let entry = entry.as_object_mut().unwrap();
        entry.remove("digest");
        entry.insert("seq".into(), json!(index + 1));
        entry.insert("prev".into(), prev);
        let digest = canonical::digest(&Value::Object(entry.clone())).unwrap();
        entry.insert("digest".into(), json!(digest));
        prev = json!(digest);
        text.push_str(&serde_json::to_string(&entry).unwrap());
        text.push('\n');
    }
    let folder = root.join("lightspeed");
    std::fs::write(folder.join("events.jsonl"), text).unwrap();
    let head = json!({ "seq": entries.len(), "digest": prev });
    std::fs::write(folder.join("events.head"), head.to_string()).unwrap();
}

fn verify(root: &Path) -> Result<TenantState, Error> {
    plain(root).verify(&actor("mario").tenant)
}

fn is_damaged(root: &Path, needle: &str) {
    let error = verify(root).unwrap_err().to_string();
    assert!(error.contains(needle), "{error}");
}

#[test]
fn an_approver_with_a_key_signs_what_is_written_and_agents_go_on_unsigned() {
    let (dir, mario) = keyed();
    let root = dir.path();
    refused(
        &plain(root).execute(&actor("mario"), part("plate")),
        "must be signed",
    );
    // Somebody else's key is no use.
    refused(
        &signs(root, &key(8)).execute(&actor("mario"), part("plate")),
        "not a key of mario's",
    );
    let (hub, asked) = signs_after(root, &mario, |_| ());
    ok(hub.execute(&actor("mario"), part("plate")));
    // A read, and a write by someone who signs nothing, ask for nothing.
    ok(hub.execute(&actor("mario"), Command::PersonKeys));
    ok(hub.execute(&actor("claude"), part("agent-part")));
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    let state = hub.state(&actor("mario").tenant).unwrap();
    assert_eq!(verify(root).unwrap(), state);
    let signed: Vec<u64> = log(root)
        .iter()
        .filter(|event| event.body.signed.is_some())
        .map(|event| event.body.seq)
        .collect();
    assert_eq!(signed, [2, 3], "the key and the plate");
}

/// What the person is shown is what the command says it did, and they are
/// asked before anything is written.
#[test]
fn a_person_is_told_what_they_sign_and_nothing_is_written_if_they_refuse() {
    struct Refuses(Arc<Mutex<Vec<SigningRequest>>>);
    impl PersonSigner for Refuses {
        fn sign(&self, request: &SigningRequest) -> Result<KeySignature, Error> {
            self.0.lock().unwrap().push(request.clone());
            Err(Error::invalid("signature", "was not given"))
        }
    }
    let (dir, _) = keyed();
    let seen = Arc::default();
    let hub = plain(dir.path()).with_person_signer(Box::new(Refuses(Arc::clone(&seen))));
    let before = log(dir.path()).len();
    refused(
        &hub.execute(&actor("mario"), part("plate")),
        "was not given",
    );
    assert_eq!(log(dir.path()).len(), before);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].summary, "Created part plate.");
    assert_eq!(seen[0].writes, ["part_created"]);
}

/// A signature is over the entries, not the command: copied to another
/// entry, or left on an entry that was changed, it does not hold.
#[test]
fn a_signature_cannot_be_copied_and_what_it_covers_cannot_be_changed() {
    let (dir, mario) = keyed();
    let root = dir.path();
    ok(plain(root).execute(&actor("claude"), part("bracket")));
    ok(signs(root, &mario).execute(&actor("mario"), part("plate")));
    ok(plain(root).execute(&actor("claude"), part("lid")));
    let honest = lines(root);
    forge(root, honest.clone());
    verify(root).unwrap();

    // The policy that names someone else, with a signature mario gave for a part.
    let mut entries = honest.clone();
    let mut takeover = entries[0].clone();
    takeover["kind"]["record"]["record"]["content"]["approvers"] = json!(["mallory"]);
    takeover["signed"] = entries[3]["signed"].clone();
    entries.push(takeover);
    forge(root, entries);
    is_damaged(root, "signature");

    // The very same act again.
    let mut entries = honest.clone();
    entries.push(honest[3].clone());
    forge(root, entries);
    is_damaged(root, "since mario's last act");

    // What he signed, his time, and what he had seen, changed one at a time.
    for change in [
        |entries: &mut Vec<Value>| entries[3]["kind"]["name"] = json!("Something else"),
        |entries: &mut Vec<Value>| entries[3]["at_ms"] = json!(START + 1),
        |entries: &mut Vec<Value>| entries[2]["kind"]["name"] = json!("Bracket rev B"),
        |entries: &mut Vec<Value>| {
            entries[3].as_object_mut().unwrap().remove("signed");
        },
    ] {
        let mut entries = honest.clone();
        change(&mut entries);
        forge(root, entries);
        is_damaged(root, "signature");
    }

    // What came after his last act is not covered by it: the next one is.
    let mut entries = honest;
    entries[4]["kind"]["name"] = json!("Lid rev B");
    forge(root, entries);
    verify(root).unwrap();
}

/// Many signed entries are checked together when the log is read, and the
/// one that does not hold is named.
#[test]
fn a_bad_signature_among_many_is_found_and_named() {
    let (dir, mario) = keyed();
    let root = dir.path();
    let hub = signs(root, &mario);
    for n in 0..60 {
        ok(hub.execute(&actor("mario"), part(&format!("p{n}"))));
    }
    verify(root).unwrap();
    let mut entries = lines(root);
    entries[40]["at_ms"] = json!(START + 5);
    forge(root, entries);
    match verify(root).unwrap_err() {
        // Its own signature fails, and those after it saw another entry 41.
        Error::DamagedLog { seq, .. } => assert!((41..=42).contains(&seq), "{seq}"),
        other => panic!("{other}"),
    }
}

/// The run an act is linked to is part of what is signed.
#[test]
fn the_run_link_is_signed() {
    let (dir, mario) = keyed();
    let root = dir.path();
    ok(signs(root, &mario).execute(&actor("mario"), part("plate")));
    let mut entries = lines(root);
    entries[2]["run"] = json!({ "run": "r1", "step": "s1", "attempt": 1 });
    let _: RunLink = serde_json::from_value(entries[2]["run"].clone()).unwrap();
    forge(root, entries);
    is_damaged(root, "signature");
}

/// An act that writes several entries is signed once, and none of them may
/// be dropped, swapped or joined by another.
#[test]
fn one_signature_covers_all_an_act_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ok(plain(root).execute(&actor("mario"), policy(&["mario"], 30)));
    let (mario, safe) = (key(7), key(9));
    let (hub, asked) = signs_after(root, &mario, |_| ());
    ok(hub.execute(
        &actor("mario"),
        Command::RegisterPersonKey {
            public_key: public(&mario),
            person: None,
            recovery_key: Some(public(&safe)),
            no_recovery: false,
        },
    ));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    let events = log(root);
    assert!(matches!(
        events[1].body.signed,
        Some(ActSignature::Batch(_))
    ));
    assert_eq!(events[2].body.signed, Some(ActSignature::With { with: 2 }));
    verify(root).unwrap();

    let honest = lines(root);
    let mut cut = honest.clone();
    cut.pop();
    forge(root, cut);
    is_damaged(root, "more entries than the log has");
    let mut joined = honest;
    let mut between = joined[0].clone();
    between["kind"] = json!({ "type": "part_created", "part": "x", "name": "X" });
    between["actor"] = json!("claude");
    joined.insert(2, between);
    forge(root, joined);
    is_damaged(root, "do not follow it");
}

/// An agent that writes while the person signs does not spoil the
/// signature, and the person is asked once.
#[test]
fn others_may_write_while_a_person_signs() {
    let (dir, mario) = keyed();
    let root = dir.path().to_owned();
    let agent = root.clone();
    let (hub, asked) = signs_after(&root, &mario, move |_| {
        for n in 0..5 {
            ok(plain(&agent).execute(&actor("claude"), part(&format!("agent-{n}"))));
        }
    });
    ok(hub.execute(&actor("mario"), part("plate")));
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    let events = log(&root);
    let Some(ActSignature::Batch(signed)) = &events.last().unwrap().body.signed else {
        panic!("{events:#?}");
    };
    assert_eq!((signed.after.seq, events.len()), (2, 8));
    verify(&root).unwrap();
}

/// When what would be written changes while the person signs, they are asked
/// again about what it is now, and an act that is no longer allowed is not
/// written at all.
#[test]
fn a_person_is_asked_again_when_what_they_sign_changes() {
    let (dir, mario) = keyed();
    let root = dir.path().to_owned();
    let agent = root.clone();
    let (hub, asked) = signs_after(&root, &mario, move |_| {
        ok(plain(&agent).execute(&actor("claude"), part("plate")));
    });
    refused(
        &hub.execute(&actor("mario"), part("plate")),
        "already exists",
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    // The same person at two machines: the second act is planned on the first.
    let other = root.clone();
    let mario_too = mario.clone();
    let (hub, asked) = signs_after(&root, &mario, move |time| {
        if time == 0 {
            ok(signs(&other, &mario_too).execute(&actor("mario"), part("lid")));
        }
    });
    ok(hub.execute(&actor("mario"), part("bracket")));
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    verify(&root).unwrap();
}

/// An act that has to be planned again is planned at the time it is by
/// then, not at the time the person first signed.
#[test]
fn an_act_planned_again_takes_the_time_it_is_then() {
    let (dir, mario) = keyed();
    let root = dir.path().to_owned();
    let clock = Arc::new(AtomicU64::new(START));
    let (later, other, too) = (Arc::clone(&clock), root.clone(), mario.clone());
    let hand = Hand {
        key: mario.clone(),
        asked: Arc::default(),
        seen: Arc::default(),
        meanwhile: Box::new(move |time| {
            if time == 0 {
                later.fetch_add(9_000, Ordering::Relaxed);
                ok(signs(&other, &too).execute(&actor("mario"), part("lid")));
            }
        }),
    };
    let hub = open(&root, &clock).with_person_signer(Box::new(hand));
    ok(hub.execute(&actor("mario"), part("bracket")));
    assert_eq!(log(&root).last().unwrap().body.at_ms, START + 9_000);
    verify(&root).unwrap();
}

/// A signature that comes too late is not used: the person is asked again.
#[test]
fn a_signature_is_not_kept_for_later() {
    let (dir, mario) = keyed();
    let clock = Arc::new(AtomicU64::new(START));
    let later = Arc::clone(&clock);
    let asked = Arc::new(AtomicUsize::new(0));
    let hand = Hand {
        key: mario,
        asked: Arc::clone(&asked),
        seen: Arc::default(),
        meanwhile: Box::new(move |time| {
            if time == 0 {
                later.fetch_add(16 * 60 * 1000, Ordering::Relaxed);
            }
        }),
    };
    let hub = open(dir.path(), &clock).with_person_signer(Box::new(hand));
    ok(hub.execute(&actor("mario"), part("plate")));
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    let written = log(dir.path()).last().unwrap().body.at_ms;
    assert_eq!(written, START + 16 * 60 * 1000);
}

/// Nobody is asked to sign what would be refused anyway.
#[test]
fn an_act_that_breaks_a_rule_is_refused_before_anyone_is_asked() {
    let (dir, mario) = keyed();
    ok(plain(dir.path()).execute(&actor("claude"), part("plate")));
    let (hub, asked) = signs_after(dir.path(), &mario, |_| ());
    refused(
        &hub.execute(&actor("mario"), part("plate")),
        "already exists",
    );
    refused(
        &hub.execute(&actor("mario"), revoke("mario", &mario)),
        "last one any approver has",
    );
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

/// bob is an approver with no key. Nobody can act as him: not unsigned, not
/// by registering a key in his name, and not by revoking mario's first.
#[test]
fn an_approver_without_a_key_is_no_way_in() {
    let (dir, mario) = keyed();
    let root = dir.path();
    let stranger = key(66);
    for hub in [plain(root), signs(root, &stranger)] {
        for command in [
            part("plate"),
            admit("bob", &stranger),
            revoke("mario", &mario),
            policy(&["bob"], 45),
        ] {
            refused(&hub.execute(&actor("bob"), command), "bob has no key there");
        }
        refused(
            &hub.execute(&actor("claude"), admit("bob", &stranger)),
            "claude cannot register a key for bob",
        );
        refused(
            &hub.execute(&actor("claude"), revoke("mario", &mario)),
            "claude cannot revoke",
        );
    }
    // mario admits bob's key, and bob then acts with it.
    let bob = key(21);
    ok(signs(root, &mario).execute(&actor("mario"), admit("bob", &bob)));
    ok(signs(root, &bob).execute(&actor("bob"), policy(&["mario", "bob"], 45)));
    refused(
        &signs(root, &mario).execute(&actor("mario"), admit("mario", &bob)),
        "registered before",
    );
    verify(root).unwrap();
}

/// Revoking a key never makes a name easier to use, and never leaves a
/// tenant that nobody can approve anything in.
#[test]
fn signing_is_never_turned_off_and_the_last_key_cannot_go() {
    let (dir, mario) = keyed();
    let root = dir.path();
    refused(
        &signs(root, &mario).execute(&actor("mario"), revoke("mario", &mario)),
        "last one any approver has",
    );
    // A policy that names nobody with a key would leave the tenant shut.
    refused(
        &signs(root, &mario).execute(&actor("mario"), policy(&["bob"], 45)),
        "nobody who has a signing key",
    );
    let bob = key(21);
    ok(signs(root, &mario).execute(&actor("mario"), admit("bob", &bob)));
    ok(signs(root, &bob).execute(&actor("bob"), revoke("mario", &mario)));
    for hub in [plain(root), signs(root, &mario)] {
        refused(
            &hub.execute(&actor("mario"), part("plate")),
            "mario has no key there",
        );
    }
    // Taken out of the policy too, the name is still not free to use.
    ok(signs(root, &bob).execute(&actor("bob"), policy(&["bob"], 45)));
    refused(
        &plain(root).execute(&actor("mario"), part("plate")),
        "mario has no key there",
    );
    verify(root).unwrap();
}

/// A person alone is told what losing the only key means, and a second key
/// kept elsewhere brings them back.
#[test]
fn a_person_alone_needs_a_second_key_or_says_they_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ok(plain(root).execute(&actor("mario"), policy(&["mario"], 30)));
    let (mac, safe, new_mac) = (key(1), key(2), key(3));
    refused(
        &signs(root, &mac).execute(
            &actor("mario"),
            Command::RegisterPersonKey {
                public_key: public(&mac),
                person: None,
                recovery_key: None,
                no_recovery: false,
            },
        ),
        "the only key that can sign",
    );
    ok(signs(root, &mac).execute(
        &actor("mario"),
        Command::RegisterPersonKey {
            public_key: public(&mac),
            person: None,
            recovery_key: Some(public(&safe)),
            no_recovery: false,
        },
    ));
    // The Mac is lost: the key kept elsewhere admits the new one and revokes the old.
    let recovered = signs(root, &safe);
    ok(recovered.execute(&actor("mario"), register(&new_mac)));
    ok(recovered.execute(&actor("mario"), revoke("mario", &mac)));
    ok(signs(root, &new_mac).execute(&actor("mario"), part("plate")));
    refused(
        &signs(root, &mac).execute(&actor("mario"), part("lid")),
        "not a key of mario's",
    );
    verify(root).unwrap();
}

#[test]
fn only_a_declared_approver_has_a_key_and_the_first_is_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ok(plain(root).execute(&actor("mario"), policy(&["mario", "bob"], 30)));
    let (mario, other) = (key(41), key(42));
    refused(
        &signs(root, &other).execute(&actor("claude"), register(&other)),
        "not a declared approver",
    );
    refused(
        &signs(root, &other).execute(&actor("mario"), admit("bob", &other)),
        "only key that can sign",
    );
    // Registering shows the person holds the key.
    refused(
        &signs(root, &other).execute(&actor("mario"), register(&mario)),
        "not a key of mario's",
    );
    let mut bad = register(&mario);
    if let Command::RegisterPersonKey { public_key, .. } = &mut bad {
        *public_key = "04abcd".into();
    }
    refused(
        &signs(root, &mario).execute(&actor("mario"), bad),
        "not a P-256 public key",
    );
    assert!(log(root)
        .iter()
        .all(|event| !matches!(event.body.kind, EventKind::PersonKey { .. })));
}

/// The gateway never signs: a customer's or an agent's call in the name of a
/// person who signs is refused.
#[test]
fn a_call_through_the_gateway_cannot_use_a_name_that_signs() {
    let (dir, _) = keyed();
    let hub = plain(dir.path());
    let customer = Context {
        role: harness_core::Role::Customer,
        ..actor("mario")
    };
    let reply: ToolResult = hub.execute_via_gateway(&customer, part("plate"));
    refused(&reply, "must be signed");
}
