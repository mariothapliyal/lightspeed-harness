//! Step 2 proof: registration records immutable procedure versions.

#![allow(clippy::unwrap_used)]

use harness_core::event::{EventKind, FsEventLog};
use harness_core::ledger::{LedgerEvent, ProcedureContent, ProcedureStep};
use harness_core::{
    ActorId, Command, Context, Digest, Hub, LedgerCommand, Role, StepId, TenantId, ToolResult,
};

fn context(tenant: &str) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse("agent").unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn step(id: &str, title: &str, expects: &[&str], required: bool) -> ProcedureStep {
    ProcedureStep {
        id: StepId::parse(id).unwrap(),
        title: title.into(),
        expects: expects.iter().map(|kind| (*kind).into()).collect(),
        required,
    }
}

fn run_experiment() -> ProcedureContent {
    ProcedureContent {
        name: harness_core::ProcedureId::parse("run-experiment").unwrap(),
        parent: None,
        steps: vec![
            step("store-spec", "Store spec", &["add_artifact"], true),
            step(
                "open",
                "Open experiment",
                &["research.open_experiment"],
                true,
            ),
            step(
                "trial",
                "Record trial",
                &["add_artifact", "research.record_trial"],
                true,
            ),
            step(
                "conclude",
                "Conclude experiment",
                &["research.conclude_experiment"],
                true,
            ),
            step(
                "approve-promotion",
                "Approve promotion",
                &["decide_approval"],
                false,
            ),
            step(
                "promote",
                "Promote practice",
                &["research.promote_practice"],
                false,
            ),
        ],
    }
}

fn register(hub: &Hub, ctx: &Context, content: ProcedureContent) -> ToolResult {
    hub.execute(
        ctx,
        Command::Ledger(LedgerCommand::RegisterProcedure { content }),
    )
}

#[test]
fn the_rd_procedure_and_its_child_replay_with_stable_content_digests() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    let first = run_experiment();
    let first_id = first.id().unwrap();
    assert_eq!(run_experiment().id().unwrap(), first_id);
    let second = ProcedureContent {
        parent: Some(first_id.clone()),
        ..first.clone()
    };
    let second_id = second.id().unwrap();
    assert_ne!(first_id, second_id);

    let live = {
        let hub = Hub::open(dir.path());
        for (content, digest) in [(&first, &first_id), (&second, &second_id)] {
            let result = register(&hub, &ctx, content.clone());
            assert!(result.ok, "{}", result.summary);
            assert_eq!(result.metadata["procedure"], digest.as_str());
        }
        hub.state(&ctx.tenant).unwrap()
    };

    let log = FsEventLog::new(dir.path());
    let events = log.read(&ctx.tenant).unwrap();
    assert_eq!(events.len(), 2);
    for (event, content) in events.iter().zip([&first, &second]) {
        assert_eq!(
            event.body.kind,
            EventKind::Ledger {
                record: LedgerEvent::ProcedureRegistered {
                    procedure: content.id().unwrap(),
                    content: content.clone(),
                },
            }
        );
    }

    let reopened = Hub::open(dir.path());
    let replayed = reopened.verify(&ctx.tenant).unwrap();
    assert_eq!(replayed, live);
    assert_eq!(replayed.ledger.procedures[&first_id], first);
    let child = &replayed.ledger.procedures[&second_id];
    assert_eq!(child, &second);
    assert_eq!(child.parent.as_ref(), Some(&first_id));
    assert_eq!(child.id().unwrap(), second_id);

    let duplicate = register(&reopened, &ctx, first);
    assert!(!duplicate.ok);
    assert!(duplicate.summary.contains("identical procedure"));
    assert!(duplicate.summary.contains(first_id.as_str()));
    assert_eq!(log.read(&ctx.tenant).unwrap(), events);
}

#[test]
fn bad_procedures_leave_the_tenant_log_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let log = FsEventLog::new(dir.path());
    let ctx = context("acme");
    let good = run_experiment();

    let other = context("other");
    let other_id = good.id().unwrap();
    assert!(register(&hub, &other, good.clone()).ok);

    let mut at_limit = good.clone();
    at_limit.steps = (0..64)
        .map(|i| step(&format!("step-{i}"), "Store", &["add_artifact"], true))
        .collect();
    assert!(register(&hub, &ctx, at_limit.clone()).ok);
    let before = log.read(&ctx.tenant).unwrap();
    assert_eq!(before.len(), 1);

    let mut duplicate_ids = good.clone();
    duplicate_ids.steps.push(good.steps[0].clone());
    let mut unknown_kind = good.clone();
    unknown_kind.steps[0].expects.push("add_artifcat".into());
    let mut no_steps = good.clone();
    no_steps.steps.clear();
    let mut too_many = at_limit;
    too_many
        .steps
        .push(step("step-64", "Store", &["add_artifact"], true));
    let missing_parent = ProcedureContent {
        parent: Some(Digest::of(b"missing parent")),
        ..good.clone()
    };
    let foreign_parent = ProcedureContent {
        parent: Some(other_id),
        ..good
    };
    for (bad, reason) in [
        (duplicate_ids, "duplicate step id"),
        (unknown_kind, "unknown command kind"),
        (no_steps, "no steps"),
        (too_many, "more than 64 steps"),
        (missing_parent, "parent procedure"),
        (foreign_parent, "parent procedure"),
    ] {
        let result = register(&hub, &ctx, bad);
        assert!(!result.ok);
        assert!(result.summary.contains(reason), "{}", result.summary);
        assert_eq!(log.read(&ctx.tenant).unwrap(), before);
    }
}
