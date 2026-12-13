//! Phase 0 exit proof: a file goes in, gets a hash and a revision, and every
//! action on it can be replayed from the log.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use harness_core::hub::Clock;
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, Role, TenantId, ToolResult};

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_795_000_000_000
    }
}

fn hub(root: &Path) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock))
}

fn context(tenant: &str) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn part(name: &str) -> PartId {
    PartId::parse(name).unwrap()
}

fn create_part(hub: &Hub, ctx: &Context, id: &str) -> ToolResult {
    hub.execute(
        ctx,
        Command::CreatePart {
            part: part(id),
            name: format!("Part {id}"),
        },
    )
}

fn add(hub: &Hub, ctx: &Context, bytes: &[u8]) -> Digest {
    let result = hub.execute(
        ctx,
        Command::AddArtifact {
            bytes: bytes.to_vec(),
            media_type: "model/step".into(),
            name: Some("bracket.step".into()),
        },
    );
    assert!(result.ok, "{}", result.summary);
    result.artifacts[0].clone()
}

fn revise(
    hub: &Hub,
    ctx: &Context,
    id: &str,
    parent: Option<Digest>,
    geometry: &Digest,
) -> ToolResult {
    hub.execute(
        ctx,
        Command::CreateRevision {
            part: part(id),
            parent,
            artifacts: BTreeMap::from([("geometry".to_owned(), geometry.clone())]),
            material: Some("6061-T6".into()),
            quantity: Some(10),
            units: BTreeMap::new(),
        },
    )
}

fn revision_id(result: &ToolResult) -> Digest {
    assert!(result.ok, "{}", result.summary);
    Digest::parse(result.metadata["revision"].as_str().unwrap()).unwrap()
}

#[test]
fn a_file_gets_a_hash_and_a_revision_and_the_state_replays_from_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    let live = {
        let hub = hub(dir.path());
        assert!(create_part(&hub, &ctx, "bracket").ok);
        let first = add(&hub, &ctx, b"step file, first version");
        assert_eq!(first, Digest::of(b"step file, first version"));
        let rev1 = revision_id(&revise(&hub, &ctx, "bracket", None, &first));
        let second = add(&hub, &ctx, b"step file, second version");
        let rev2 = revision_id(&revise(&hub, &ctx, "bracket", Some(rev1.clone()), &second));

        let state = hub.state(&ctx.tenant).unwrap();
        assert_eq!(
            state.parts[&part("bracket")].revisions,
            vec![rev1.clone(), rev2.clone()]
        );
        assert_eq!(state.revisions[&rev2].parent, Some(rev1));
        assert_eq!(state.seq, 5);
        assert_eq!(
            hub.artifact(&ctx.tenant, &first).unwrap(),
            b"step file, first version"
        );
        state
    };

    // A new hub knows nothing except what is on disk.
    let reopened = hub(dir.path());
    assert_eq!(reopened.state(&ctx.tenant).unwrap(), live);
    assert_eq!(reopened.verify(&ctx.tenant).unwrap(), live);
}

#[test]
fn a_refused_command_explains_itself_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    assert!(create_part(&hub, &ctx, "bracket").ok);
    let geometry = add(&hub, &ctx, b"step");
    let before = hub.state(&ctx.tenant).unwrap();

    let unknown = Digest::of(b"never stored");
    let refusals = [
        create_part(&hub, &ctx, "bracket"),
        revise(&hub, &ctx, "missing", None, &geometry),
        revise(&hub, &ctx, "bracket", None, &unknown),
        revise(&hub, &ctx, "bracket", Some(unknown.clone()), &geometry),
        hub.execute(
            &ctx,
            Command::CreateRevision {
                part: part("bracket"),
                parent: None,
                artifacts: BTreeMap::new(),
                material: None,
                quantity: Some(0),
                units: BTreeMap::new(),
            },
        ),
    ];
    for result in &refusals {
        assert!(!result.ok);
        assert!(result.summary.starts_with("Refused:"), "{}", result.summary);
        assert!(result.recovery_hint.is_some());
    }
    assert_eq!(hub.state(&ctx.tenant).unwrap(), before);
    assert_eq!(hub.verify(&ctx.tenant).unwrap(), before);
}

#[test]
fn a_second_revision_must_name_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    create_part(&hub, &ctx, "bracket");
    let first = add(&hub, &ctx, b"one");
    let second = add(&hub, &ctx, b"two");
    assert!(revise(&hub, &ctx, "bracket", None, &first).ok);
    let result = revise(&hub, &ctx, "bracket", None, &second);
    assert!(!result.ok);
    assert!(result.summary.contains("parent"), "{}", result.summary);
}

#[test]
fn a_revision_cannot_name_an_artifact_whose_file_is_missing_or_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    create_part(&hub, &ctx, "bracket");
    let geometry = add(&hub, &ctx, b"original");
    let file = dir
        .path()
        .join("acme/artifacts")
        .join(&geometry.as_str()[..2])
        .join(geometry.as_str());

    fs::write(&file, b"tampered").unwrap();
    assert!(!revise(&hub, &ctx, "bracket", None, &geometry).ok);
    fs::remove_file(&file).unwrap();
    assert!(!revise(&hub, &ctx, "bracket", None, &geometry).ok);
    assert_eq!(hub.state(&ctx.tenant).unwrap().seq, 2);

    // Adding the original bytes again restores the file.
    assert_eq!(add(&hub, &ctx, b"original"), geometry);
    assert!(revise(&hub, &ctx, "bracket", None, &geometry).ok);
}

#[test]
fn adding_the_same_bytes_twice_records_one_event() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    assert_eq!(add(&hub, &ctx, b"same"), add(&hub, &ctx, b"same"));
    assert_eq!(hub.state(&ctx.tenant).unwrap().seq, 1);
}

#[test]
fn tenants_do_not_see_each_others_records() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let acme = context("acme");
    let other = context("other");
    create_part(&hub, &acme, "bracket");
    let geometry = add(&hub, &acme, b"acme geometry");

    assert!(hub.state(&other.tenant).unwrap().parts.is_empty());
    assert!(hub.artifact(&other.tenant, &geometry).is_err());
    assert!(!revise(&hub, &other, "bracket", None, &geometry).ok);
    // The same part id is free for another tenant, and still cannot use acme's file.
    assert!(create_part(&hub, &other, "bracket").ok);
    assert!(!revise(&hub, &other, "bracket", None, &geometry).ok);
}

#[test]
fn tenant_ids_cannot_escape_the_storage_root() {
    for bad in ["", "..", "../x", "a/b", "A", "a b", &"x".repeat(65)] {
        assert!(TenantId::parse(bad).is_err(), "{bad:?} was accepted");
    }
}

#[test]
fn verify_detects_a_damaged_artifact_and_an_edited_log() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    let digest = {
        let hub = hub(dir.path());
        create_part(&hub, &ctx, "bracket");
        add(&hub, &ctx, b"original")
    };
    let file = dir
        .path()
        .join("acme/artifacts")
        .join(&digest.as_str()[..2])
        .join(digest.as_str());
    fs::write(&file, b"tampered").unwrap();
    assert!(hub(dir.path()).verify(&ctx.tenant).is_err());
    fs::write(&file, b"original").unwrap();
    assert!(hub(dir.path()).verify(&ctx.tenant).is_ok());

    let log = dir.path().join("acme/events.jsonl");
    let text = fs::read_to_string(&log).unwrap();
    fs::write(&log, text.replace("Part bracket", "Part widget")).unwrap();
    let reopened = hub(dir.path());
    assert!(reopened.verify(&ctx.tenant).is_err());
    let result = create_part(&reopened, &ctx, "second");
    assert!(!result.ok);
    assert!(result.recovery_hint.unwrap().contains("do not retry"));
}

#[test]
fn verify_detects_deleted_log_and_deleted_head() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    let hub_instance = hub(dir.path());
    assert!(create_part(&hub_instance, &ctx, "bracket").ok);

    let log_path = dir.path().join("acme/events.jsonl");
    let head_path = dir.path().join("acme/events.head");
    let saved_log = fs::read(&log_path).unwrap();

    fs::remove_file(&log_path).unwrap();
    assert!(hub(dir.path()).verify(&ctx.tenant).is_err());

    fs::write(&log_path, saved_log).unwrap();
    fs::remove_file(&head_path).unwrap();
    assert!(hub(dir.path()).verify(&ctx.tenant).is_err());
}

#[test]
fn oversized_metadata_fields_and_artifact_counts_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let hub_instance = hub(dir.path());
    let ctx = context("acme");
    assert!(create_part(&hub_instance, &ctx, "bracket").ok);
    let geometry = add(&hub_instance, &ctx, b"step");
    let before = hub_instance.state(&ctx.tenant).unwrap();

    let long = "x".repeat(harness_core::state::MAX_FIELD_LEN + 1);
    let mut too_many = BTreeMap::new();
    for i in 0..=harness_core::state::MAX_REVISION_ARTIFACTS {
        too_many.insert(format!("role-{i}"), geometry.clone());
    }

    let refusals = [
        hub_instance.execute(
            &ctx,
            Command::CreatePart {
                part: part("second"),
                name: long.clone(),
            },
        ),
        hub_instance.execute(
            &ctx,
            Command::AddArtifact {
                bytes: b"other".to_vec(),
                media_type: long.clone(),
                name: None,
            },
        ),
        hub_instance.execute(
            &ctx,
            Command::AddArtifact {
                bytes: b"other".to_vec(),
                media_type: "model/step".into(),
                name: Some(long.clone()),
            },
        ),
        hub_instance.execute(
            &ctx,
            Command::CreateRevision {
                part: part("bracket"),
                parent: None,
                artifacts: BTreeMap::from([(long.clone(), geometry.clone())]),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        ),
        hub_instance.execute(
            &ctx,
            Command::CreateRevision {
                part: part("bracket"),
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), geometry)]),
                material: Some(long),
                quantity: None,
                units: BTreeMap::new(),
            },
        ),
        hub_instance.execute(
            &ctx,
            Command::CreateRevision {
                part: part("bracket"),
                parent: None,
                artifacts: too_many,
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        ),
    ];

    for result in &refusals {
        assert!(!result.ok, "{}", result.summary);
    }
    assert_eq!(hub_instance.state(&ctx.tenant).unwrap(), before);
}

#[test]
fn historical_events_exceeding_new_metadata_limits_still_replay() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    let log = harness_core::event::FsEventLog::new(dir.path());
    let long_name = "x".repeat(harness_core::state::MAX_FIELD_LEN + 32);
    log.append(
        &ctx.tenant,
        &ctx.actor,
        1,
        harness_core::event::EventKind::PartCreated {
            part: part("legacy"),
            name: long_name.clone(),
        },
    )
    .unwrap();

    let hub_instance = hub(dir.path());
    let state = hub_instance.verify(&ctx.tenant).unwrap();
    assert_eq!(state.parts[&part("legacy")].name, long_name);
    assert!(create_part(&hub_instance, &ctx, "new-part").ok);
}

#[test]
fn a_hub_that_has_only_read_rechecks_against_another_hubs_commit() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    let first = hub(dir.path());
    let second = hub(dir.path());
    assert!(create_part(&first, &ctx, "seed").ok);
    assert_eq!(second.state(&ctx.tenant).unwrap().parts.len(), 1);
    assert!(create_part(&first, &ctx, "target").ok);
    let stale = create_part(&second, &ctx, "target");
    assert!(!stale.ok);
    assert!(format!("{stale:?}").contains("already exists"), "{stale:?}");
    assert!(create_part(&second, &ctx, "other").ok);
    assert_eq!(hub(dir.path()).verify(&ctx.tenant).unwrap().parts.len(), 3);
}

#[test]
fn hubs_writing_at_once_keep_every_commit_and_one_creation_per_part() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    assert!(create_part(&hub(dir.path()), &ctx, "seed").ok);
    let results: Vec<(bool, bool)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|index| {
                let ctx = ctx.clone();
                let root = dir.path();
                scope.spawn(move || {
                    let hub = hub(root);
                    let same = create_part(&hub, &ctx, "target").ok;
                    let own = create_part(&hub, &ctx, &format!("own{index}")).ok;
                    (same, own)
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect()
    });
    assert_eq!(results.iter().filter(|(same, _)| *same).count(), 1);
    assert!(results.iter().all(|(_, own)| *own));
    let state = hub(dir.path()).verify(&ctx.tenant).unwrap();
    assert_eq!(state.parts.len(), 10);
    assert_eq!(state.seq, 10);
}

#[test]
fn a_tenant_waiting_on_its_lock_does_not_stall_other_tenants() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let (busy, free) = (context("acme"), context("other"));
    assert!(create_part(&hub, &busy, "seed").ok);
    assert!(create_part(&hub, &free, "seed").ok);
    let held = fs::File::options()
        .write(true)
        .open(dir.path().join("acme").join("events.lock"))
        .unwrap();
    held.lock().unwrap();
    std::thread::scope(|scope| {
        let stalled = scope.spawn(|| create_part(&hub, &busy, "waiting"));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!stalled.is_finished());
        let other = scope.spawn(|| {
            let created = create_part(&hub, &free, "free").ok;
            let parts = hub.state(&free.tenant).unwrap().parts.len();
            (created, parts, hub.verify(&free.tenant).unwrap().seq)
        });
        let start = std::time::Instant::now();
        while !other.is_finished() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let finished = other.is_finished();
        held.unlock().unwrap();
        assert!(finished, "another tenant waited on acme's lock");
        assert_eq!(other.join().unwrap(), (true, 2, 2));
        assert!(stalled.join().unwrap().ok);
    });
    assert_eq!(hub.verify(&busy.tenant).unwrap().seq, 2);
}

#[test]
fn threads_sharing_one_hub_keep_every_commit_and_one_creation_per_part() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    assert!(create_part(&hub, &ctx, "seed").ok);
    let results: Vec<(bool, bool)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|index| {
                let (hub, ctx) = (&hub, &ctx);
                scope.spawn(move || {
                    let same = create_part(hub, ctx, "target").ok;
                    let own = create_part(hub, ctx, &format!("own{index}")).ok;
                    (same, own)
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect()
    });
    assert_eq!(results.iter().filter(|(same, _)| *same).count(), 1);
    assert!(results.iter().all(|(_, own)| *own));
    let state = hub.verify(&ctx.tenant).unwrap();
    assert_eq!((state.parts.len(), state.seq), (10, 10));
}

#[test]
fn customer_role_is_refused_for_staff_only_hub_commands() {
    use harness_core::ledger::{LedgerCommand, ProcedureContent, ProcedureStep};
    use harness_core::research::ResearchCommand;
    use harness_core::{ExperimentId, ProcedureId, Role, StepId};

    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let customer = Context {
        role: Role::Customer,
        ..context("acme")
    };
    let confirm = hub.execute(
        &customer,
        Command::ConfirmRequirement {
            requirement: Digest::of(b"req"),
            feature: None,
        },
    );
    assert!(!confirm.ok);
    assert!(confirm.summary.contains("staff-only"), "{confirm:?}");

    let research = hub.execute(
        &customer,
        Command::Research(ResearchCommand::ConcludeExperiment {
            experiment: ExperimentId::parse("exp1").unwrap(),
        }),
    );
    assert!(!research.ok);
    assert!(research.summary.contains("staff-only"), "{research:?}");

    let ledger = hub.execute(
        &customer,
        Command::Ledger(LedgerCommand::RegisterProcedure {
            content: ProcedureContent {
                name: ProcedureId::parse("proc1").unwrap(),
                parent: None,
                steps: vec![ProcedureStep {
                    id: StepId::parse("s1").unwrap(),
                    title: "step".into(),
                    expects: vec!["create_part".into()],
                    required: true,
                }],
            },
        }),
    );
    assert!(!ledger.ok);
    assert!(ledger.summary.contains("staff-only"), "{ledger:?}");
}

#[test]
fn corrupt_head_is_detected_even_on_a_cached_empty_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let tenant = TenantId::parse("acme").unwrap();
    // Prime the hub cache with an empty tenant (seq == 0).
    assert_eq!(hub.state(&tenant).unwrap().seq, 0);
    // Corrupt events.head on disk; state() must return DamagedLog instead of cached empty state.
    let tenant_dir = dir.path().join("acme");
    std::fs::create_dir_all(&tenant_dir).unwrap();
    std::fs::write(tenant_dir.join("events.head"), b"{not valid json").unwrap();
    assert!(matches!(
        hub.state(&tenant),
        Err(harness_core::Error::DamagedLog { .. })
    ));
}
