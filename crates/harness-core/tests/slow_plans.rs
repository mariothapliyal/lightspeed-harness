//! A command that waits on a worker is planned on a copy of its tenant's
//! state, holding no lock, so it holds up no reader: not of its own tenant
//! and not of another tenant whose shop read goes through it.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use harness_core::geometry::{GeometryInput, GeometryReport, GeometryWorker};
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, Role, TenantId, ToolResult};

/// A geometry worker that, when it draws, says so and then waits to be let go.
struct GatedWorker {
    entered: Mutex<Sender<()>>,
    release: Mutex<Receiver<()>>,
}

impl GeometryWorker for GatedWorker {
    fn name(&self) -> &str {
        "gated"
    }

    fn version(&self) -> &str {
        "1"
    }

    fn inspect(&self, _input: &GeometryInput<'_>) -> harness_core::Result<GeometryReport> {
        Err(harness_core::Error::invalid(
            "geometry",
            "not measured here",
        ))
    }

    fn render(&self, _input: &GeometryInput<'_>) -> harness_core::Result<Vec<u8>> {
        let _ = self.entered.lock().unwrap().send(());
        let _ = self.release.lock().unwrap().recv();
        Ok(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec())
    }
}

fn context(tenant: &str) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{}", result.summary);
    result
}

/// Waits up to five seconds for `done`, then says whether it finished.
fn finishes(done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    done()
}

#[test]
fn a_slow_command_in_one_tenant_does_not_block_reads_in_another() {
    let dir = tempfile::tempdir().unwrap();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    let hub = Hub::open(dir.path())
        .with_shop(TenantId::parse("shop").unwrap())
        .with_geometry(Box::new(GatedWorker {
            entered: Mutex::new(entered_tx),
            release: Mutex::new(release_rx),
        }));
    let (slow, other) = (context("acme"), context("other"));
    ok(hub.execute(
        &slow,
        Command::CreatePart {
            part: PartId::parse("bracket").unwrap(),
            name: "Bracket".into(),
        },
    ));
    let file = ok(hub.execute(
        &slow,
        Command::AddArtifact {
            bytes: b"ISO-10303-21;\nEND-ISO-10303-21;\n".to_vec(),
            media_type: "model/step".into(),
            name: Some("bracket.step".into()),
        },
    ))
    .artifacts[0]
        .clone();
    let revision = ok(hub.execute(
        &slow,
        Command::CreateRevision {
            part: PartId::parse("bracket").unwrap(),
            parent: None,
            artifacts: BTreeMap::from([("geometry".to_owned(), file)]),
            material: None,
            quantity: None,
            units: BTreeMap::new(),
        },
    ))
    .metadata["revision"]
        .as_str()
        .map(|text| Digest::parse(text).unwrap())
        .unwrap();
    ok(hub.execute(
        &other,
        Command::CreatePart {
            part: PartId::parse("plate").unwrap(),
            name: "Plate".into(),
        },
    ));

    std::thread::scope(|scope| {
        let render = scope.spawn(|| {
            hub.execute(
                &slow,
                Command::RenderGeometry {
                    revision: revision.clone(),
                    role: "geometry".into(),
                },
            )
        });
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        // While the worker waits: a shop read from another tenant, which
        // brings the queue up to date from every tenant's orders, and reads
        // of the slow tenant itself.
        let reads = scope.spawn(|| {
            let capabilities = hub.execute(&other, Command::GetCapabilities);
            let parts = hub.state(&slow.tenant).unwrap().parts.len();
            let approver = hub.is_approver(&slow.tenant, &slow.actor).unwrap();
            (capabilities, parts, approver)
        });
        let finished = finishes(|| reads.is_finished());
        release.send(()).unwrap();
        assert!(finished, "a read waited on another tenant's slow command");
        let (capabilities, parts, approver) = reads.join().unwrap();
        assert!(capabilities.ok, "{}", capabilities.summary);
        assert_eq!((parts, approver), (1, false));
        let rendered = render.join().unwrap();
        assert!(rendered.ok, "{}", rendered.summary);
    });
    // The render was committed against the state it was planned on.
    let state = hub.verify(&slow.tenant).unwrap();
    assert_eq!(state.seq, 4);
}

#[test]
fn a_command_planned_while_its_tenant_changed_is_planned_again() {
    let dir = tempfile::tempdir().unwrap();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    let hub = Hub::open(dir.path()).with_geometry(Box::new(GatedWorker {
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
    }));
    let tenant = context("acme");
    ok(hub.execute(
        &tenant,
        Command::CreatePart {
            part: PartId::parse("bracket").unwrap(),
            name: "Bracket".into(),
        },
    ));
    let file = ok(hub.execute(
        &tenant,
        Command::AddArtifact {
            bytes: b"ISO-10303-21;\nEND-ISO-10303-21;\n".to_vec(),
            media_type: "model/step".into(),
            name: Some("bracket.step".into()),
        },
    ))
    .artifacts[0]
        .clone();
    let revision = Digest::parse(
        ok(hub.execute(
            &tenant,
            Command::CreateRevision {
                part: PartId::parse("bracket").unwrap(),
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), file)]),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        ))
        .metadata["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    std::thread::scope(|scope| {
        let render = scope.spawn(|| {
            hub.execute(
                &tenant,
                Command::RenderGeometry {
                    revision: revision.clone(),
                    role: "geometry".into(),
                },
            )
        });
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        // The tenant takes a command of its own while the render waits.
        let created = scope.spawn(|| {
            hub.execute(
                &tenant,
                Command::CreatePart {
                    part: PartId::parse("plate").unwrap(),
                    name: "Plate".into(),
                },
            )
        });
        let finished = finishes(|| created.is_finished());
        if !finished {
            // Let the render go, so a failure ends instead of waiting for ever.
            release.send(()).unwrap();
        }
        assert!(finished, "a writer waited on a plan");
        assert!(created.join().unwrap().ok);
        // The first plan no longer fits the log, so the render is planned again.
        release.send(()).unwrap();
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
        let rendered = render.join().unwrap();
        assert!(rendered.ok, "{}", rendered.summary);
    });
    let events = harness_core::event::FsEventLog::new(dir.path())
        .read(&tenant.tenant)
        .unwrap();
    assert_eq!(events.len(), 5);
    assert!(matches!(
        events[4].body.kind,
        harness_core::event::EventKind::ArtifactAdded { .. }
    ));
}

#[test]
fn a_command_whose_worker_ran_is_planned_again_only_holding_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    let hub = Hub::open(dir.path()).with_geometry(Box::new(GatedWorker {
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
    }));
    let tenant = context("acme");
    let part = |name: &str| Command::CreatePart {
        part: PartId::parse(name).unwrap(),
        name: name.into(),
    };
    ok(hub.execute(&tenant, part("bracket")));
    let file = ok(hub.execute(
        &tenant,
        Command::AddArtifact {
            bytes: b"ISO-10303-21;\nEND-ISO-10303-21;\n".to_vec(),
            media_type: "model/step".into(),
            name: Some("bracket.step".into()),
        },
    ))
    .artifacts[0]
        .clone();
    let revision = Digest::parse(
        ok(hub.execute(
            &tenant,
            Command::CreateRevision {
                part: PartId::parse("bracket").unwrap(),
                parent: None,
                artifacts: BTreeMap::from([("geometry".to_owned(), file)]),
                material: None,
                quantity: None,
                units: BTreeMap::new(),
            },
        ))
        .metadata["revision"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut third_run = false;
    let mut writer_waited = false;
    std::thread::scope(|scope| {
        let render = scope.spawn(|| {
            hub.execute(
                &tenant,
                Command::RenderGeometry {
                    revision: revision.clone(),
                    role: "geometry".into(),
                },
            )
        });
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        // The tenant changes while the worker runs, so this plan cannot be committed.
        ok(hub.execute(&tenant, part("plate")));
        release.send(()).unwrap();
        // The worker runs again, now with the tenant's lock held: a writer waits for it.
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let blocked = scope.spawn(|| hub.execute(&tenant, part("cover")));
        std::thread::sleep(Duration::from_millis(300));
        writer_waited = !blocked.is_finished();
        release.send(()).unwrap();
        if entered.recv_timeout(Duration::from_secs(1)).is_ok() {
            third_run = true;
            release.send(()).unwrap();
        }
        assert!(render.join().unwrap().ok);
        assert!(blocked.join().unwrap().ok);
    });
    assert!(writer_waited, "the second plan was made with no lock held");
    assert!(!third_run, "the worker ran a third time");
}
