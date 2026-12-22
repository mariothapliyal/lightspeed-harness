//! A workspace written by an earlier release must keep loading.
//!
//! `tests/fixtures/golden-v1` was made once by `golden-v1.seed.py` with `lsh`
//! built at commit 5c9f5b0, in event format 1. It holds a shop and a customer
//! with parts, a quote, orders and the shop queue, a released job, tooling,
//! products, a run and an experiment. These tests replay it as it is on disk.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};

use harness_core::event::{FsEventLog, LogLimits};
use harness_core::order::OrderStatus;
use harness_core::state::TenantState;
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, Role, TenantId};

const ACME_HEAD: &str = "1f8d3f274c5369a59f76fd8fdbe8669fa789bd2aafba34368d6060547a63f3f0";
const SHOP_HEAD: &str = "83012a6b21e34bac2b01d4bbd9fe5dc66c4e0d57fdb780565de52a58f5e9383d";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/golden-v1")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A copy of the golden workspace, so a test never changes the fixture.
pub fn golden_copy() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&fixture(), dir.path());
    dir
}

fn tenant(name: &str) -> TenantId {
    TenantId::parse(name).unwrap()
}

/// Every file of a folder with its bytes, for comparing before and after.
fn files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                stack.push(entry.path());
            } else if entry.file_name() != "events.lock" {
                let bytes = std::fs::read(entry.path()).unwrap();
                found.push((entry.path().strip_prefix(root).unwrap().to_owned(), bytes));
            }
        }
    }
    found.sort();
    found
}

fn check_acme(state: &TenantState) {
    assert_eq!(state.seq, 67);
    assert_eq!(state.parts.len(), 1);
    assert_eq!(state.revisions.len(), 1);
    assert_eq!(state.artifacts.len(), 23);
    assert_eq!(state.evidence.len(), 2);
    assert_eq!(state.requirements.len(), 1);
    assert!(state
        .requirements
        .values()
        .all(|r| r.confirmed_by.is_some()));
    assert!(state.questions.values().all(|q| q.answer.is_some()));
    assert_eq!(state.quotes.len(), 1);
    let mut statuses: Vec<OrderStatus> = state.orders.orders.values().map(|o| o.status).collect();
    statuses.sort_by_key(|status| status.as_str());
    assert_eq!(statuses, [OrderStatus::Cancelled, OrderStatus::Scheduled]);
    assert!(state.orders.mandate.is_some());
    assert_eq!(state.orders.handoffs.len(), 1);
    assert_eq!(state.jobs.jobs.len(), 1);
    assert_eq!(state.jobs.results.len(), 1);
    assert_eq!(state.jobs.qualifications.len(), 4);
    assert_eq!(state.jobs.approvals.len(), 1);
    assert_eq!(state.jobs.releases.len(), 1);
    assert_eq!(state.products.products.len(), 1);
    assert_eq!(state.products.revisions.len(), 1);
    assert_eq!(state.ledger.runs.len(), 1);
    assert_eq!(state.research.experiments.len(), 1);
}

fn check_shop(state: &TenantState) {
    assert_eq!(state.seq, 17);
    assert_eq!(state.machine_profiles.len(), 1);
    assert!(state.price_book.is_some());
    assert_eq!(state.tooling.cutters.len(), 1);
    assert_eq!(state.tooling.assemblies.len(), 1);
    assert_eq!(state.jobs.stock.len(), 1);
    assert_eq!(state.jobs.fixtures.len(), 2);
    assert_eq!(state.auth.tokens.len(), 1);
    let queued: Vec<_> = state
        .orders
        .shop_queue
        .values()
        .flat_map(|q| q.values())
        .collect();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].status, OrderStatus::Scheduled);
}

#[test]
fn the_golden_logs_read_with_their_recorded_heads() {
    let dir = golden_copy();
    let log = FsEventLog::new(dir.path());
    for (name, seq, head) in [("acme", 67, ACME_HEAD), ("shop", 17, SHOP_HEAD)] {
        let events = log.read(&tenant(name)).unwrap();
        assert_eq!(events.len(), seq);
        assert_eq!(events.last().unwrap().digest, Digest::parse(head).unwrap());
    }
    check_acme(&TenantState::replay(&log.read(&tenant("acme")).unwrap()).unwrap());
    check_shop(&TenantState::replay(&log.read(&tenant("shop")).unwrap()).unwrap());
}

#[test]
fn the_golden_workspace_verifies_and_is_left_byte_for_byte() {
    let dir = golden_copy();
    let before = files(dir.path());
    let hub = Hub::open(dir.path()).with_shop(tenant("shop"));
    check_acme(&hub.verify(&tenant("acme")).unwrap());
    check_shop(&hub.verify(&tenant("shop")).unwrap());
    check_acme(&hub.state(&tenant("acme")).unwrap());
    assert_eq!(files(dir.path()), before);
}

/// A log written before segments is segment 0. Once it is past the segment
/// size, new entries go on in a new segment and the old file is not touched.
#[test]
fn the_golden_log_goes_on_in_a_new_segment_and_still_verifies() {
    let dir = golden_copy();
    let acme = tenant("acme");
    let first = std::fs::read(dir.path().join("acme/events.jsonl")).unwrap();
    let hub = Hub::open(dir.path())
        .with_shop(tenant("shop"))
        .with_log_limits(LogLimits {
            segment_bytes: 4096,
            ..LogLimits::default()
        });
    let context = Context {
        tenant: acme.clone(),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    };
    for part in ["bracket", "spacer"] {
        let result = hub.execute(
            &context,
            Command::CreatePart {
                part: PartId::parse(part).unwrap(),
                name: part.to_owned(),
            },
        );
        assert!(result.ok, "{}", result.summary);
    }
    assert_eq!(
        std::fs::read(dir.path().join("acme/events.jsonl")).unwrap(),
        first
    );
    let segments = FsEventLog::new(dir.path()).segment_files(&acme);
    assert_eq!(segments.len(), 2, "{segments:?}");
    let second = std::fs::read_to_string(&segments[1]).unwrap();
    assert_eq!(second.lines().count(), 2);
    // A hub with the default limits reads and verifies all of it.
    let reopened = Hub::open(dir.path()).with_shop(tenant("shop"));
    let state = reopened.verify(&acme).unwrap();
    assert_eq!(state.seq, 69);
    assert_eq!(state.parts.len(), 3);
}
