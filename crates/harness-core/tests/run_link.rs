//! Step 1 proof: old event bytes are stable and new links belong to the event chain.

#![allow(clippy::unwrap_used)]

use std::fs;

use harness_core::canonical;
use harness_core::event::{EventKind, FsEventLog};
use harness_core::{
    ActorId, Command, Context, Hub, PartId, ProcedureId, Role, RunId, RunLink, StepId, TenantId,
};

#[test]
fn a_log_written_before_run_links_replays_and_rewrites_with_identical_bytes() {
    // Captured with lsh from main at 78d4808d39b2d0376490d4c92cd50d75f64d6282.
    let legacy_log = br#"{"seq":1,"at_ms":1795771920494,"tenant":"acme","actor":"mario","kind":{"type":"part_created","part":"bracket","name":"Bracket"},"prev":"0000000000000000000000000000000000000000000000000000000000000000","digest":"fcfec95e7c0b4d7b4f61a26405baa3252d635500e6abf03bbbfef27959b37e6e"}
{"seq":2,"at_ms":1795771920498,"tenant":"acme","actor":"mario","kind":{"type":"part_created","part":"plate","name":"Plate"},"prev":"fcfec95e7c0b4d7b4f61a26405baa3252d635500e6abf03bbbfef27959b37e6e","digest":"6c0d6752c5bdecb0c2035f1b3fb6b4a16f87208548c2767c5e1ea7181f71c52f"}
"#;
    let legacy_head =
        br#"{"seq":2,"digest":"6c0d6752c5bdecb0c2035f1b3fb6b4a16f87208548c2767c5e1ea7181f71c52f"}"#;
    let dir = tempfile::tempdir().unwrap();
    let tenant = TenantId::parse("acme").unwrap();
    let tenant_dir = dir.path().join(tenant.as_str());
    fs::create_dir(&tenant_dir).unwrap();
    fs::write(tenant_dir.join("events.jsonl"), legacy_log).unwrap();
    fs::write(tenant_dir.join("events.head"), legacy_head).unwrap();

    let events = FsEventLog::new(dir.path()).read(&tenant).unwrap();
    let state = Hub::open(dir.path()).verify(&tenant).unwrap();
    assert_eq!(state.seq, 2);
    assert!(state.parts.contains_key(&PartId::parse("bracket").unwrap()));
    assert!(state.parts.contains_key(&PartId::parse("plate").unwrap()));

    let new_dir = tempfile::tempdir().unwrap();
    let new_log = FsEventLog::new(new_dir.path());
    for event in events {
        assert_eq!(event.body.run, None);
        let new = new_log
            .append(
                &tenant,
                &event.body.actor,
                event.body.at_ms,
                event.body.kind.clone(),
            )
            .unwrap();
        assert_eq!(new, event);
    }
    let new_tenant_dir = new_dir.path().join(tenant.as_str());
    assert_eq!(
        fs::read(new_tenant_dir.join("events.jsonl")).unwrap(),
        legacy_log
    );
    assert_eq!(
        fs::read(new_tenant_dir.join("events.head")).unwrap(),
        legacy_head
    );
}

#[test]
fn a_multi_event_command_hashes_the_same_run_link_into_each_event() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let mut context = Context {
        tenant: TenantId::parse("acme").unwrap(),
        actor: ActorId::parse("agent-1").unwrap(),
        role: Role::Staff,
        run: None,
    };
    let part = PartId::parse("bracket").unwrap();
    let create = Command::CreatePart {
        part: part.clone(),
        name: "Bracket".into(),
    };
    assert!(hub.execute(&context, create.clone()).ok);
    let added = hub.execute(
        &context,
        Command::AddArtifact {
            bytes: b"Material: 6061-T6\nQuantity: unknown\n".to_vec(),
            media_type: "text/plain".into(),
            name: None,
        },
    );
    assert!(added.ok, "{}", added.summary);
    let intake = Command::ReadIntake {
        part,
        artifact: added.artifacts[0].clone(),
    };
    context.run = Some(RunLink {
        run: RunId::parse("run-1").unwrap(),
        step: StepId::parse("read-intake").unwrap(),
        attempt: 2,
    });
    let result = hub.execute(&context, intake.clone());
    assert!(result.ok, "{}", result.summary);

    let log = FsEventLog::new(dir.path());
    let events = log.read(&context.tenant).unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(events[0].body.run, None);
    assert_eq!(events[1].body.run, None);
    assert!(matches!(
        events[2].body.kind,
        EventKind::RequirementAdded { .. }
    ));
    assert!(matches!(
        events[3].body.kind,
        EventKind::QuestionRaised { .. }
    ));
    for index in 2..events.len() {
        let event = &events[index];
        assert_eq!(event.body.run, context.run);
        assert_eq!(event.body.prev, events[index - 1].digest);
        let mut unlinked = event.body.clone();
        unlinked.run = None;
        assert_ne!(event.digest, canonical::digest(&unlinked).unwrap());
    }
    assert_eq!(hub.verify(&context.tenant).unwrap().seq, 4);

    assert!(hub.execute(&context, intake).ok);
    assert!(!hub.execute(&context, create).ok);
    assert_eq!(log.read(&context.tenant).unwrap(), events);
}

#[test]
fn run_links_and_ids_round_trip_and_malformed_ids_are_rejected() {
    macro_rules! check_id {
        ($id:ident, $valid:literal) => {{
            let id = $id::parse($valid).unwrap();
            let encoded = serde_json::to_string(&id).unwrap();
            assert_eq!(encoded, concat!("\x22", $valid, "\x22"));
            assert_eq!(serde_json::from_str::<$id>(&encoded).unwrap(), id);
            for bad in ["", "Run-1", "an/id", &"a".repeat(65)] {
                assert!($id::parse(bad).is_err());
                assert!(serde_json::from_value::<$id>(serde_json::json!(bad)).is_err());
            }
            id
        }};
    }
    check_id!(ProcedureId, "run-experiment");
    let link = RunLink {
        run: check_id!(RunId, "run_01"),
        step: check_id!(StepId, "store-spec"),
        attempt: 1,
    };
    let encoded = serde_json::json!({"run": "run_01", "step": "store-spec", "attempt": 1});
    assert_eq!(serde_json::to_value(&link).unwrap(), encoded);
    assert_eq!(serde_json::from_value::<RunLink>(encoded).unwrap(), link);
    for bad in [
        serde_json::json!({"run": "BAD", "step": "store-spec", "attempt": 1}),
        serde_json::json!({"run": "run_01", "step": "../step", "attempt": 1}),
    ] {
        assert!(serde_json::from_value::<RunLink>(bad).is_err());
    }
}
