//! Phase 0 exit proof: a file goes in, gets a hash and a revision, and every
//! action on it can be replayed from the log.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use harness_core::hub::Clock;
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, TenantId, ToolResult};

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
