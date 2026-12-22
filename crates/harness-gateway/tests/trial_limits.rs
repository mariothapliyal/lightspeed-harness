//! Limits on anonymous trial sign-up and on what a trial token may do:
//! sign-ups limited per client address, calls limited per trial token, a
//! storage quota per trial tenant, expiry, and idle trial state let go of.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use harness_core::hub::Clock;
use harness_core::{Hub, TenantId};
use harness_gateway::http::{Credentials, HttpConfig, HttpServer};
use serde_json::{json, Value};

const START_MS: u64 = 1_796_000_000_000;

struct ControlledClock(Arc<AtomicU64>);

impl Clock for ControlledClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

fn hub(root: &std::path::Path, clock: &Arc<AtomicU64>) -> Hub {
    Hub::with_clock(root, Box::new(ControlledClock(Arc::clone(clock))))
        .with_shop(TenantId::parse("shop").unwrap())
}

/// A server with trial sign-up on, behind a trusted proxy on loopback, so
/// each request names its client in `X-Forwarded-For`.
fn config() -> HttpConfig {
    HttpConfig {
        allow_trial_registration: true,
        trusted_proxies: vec![IpAddr::from([127, 0, 0, 1])],
        ..HttpConfig::default()
    }
}

/// Serves connections one at a time until the test is done, or has failed.
fn serving<T>(server: &HttpServer<'_>, test: impl FnOnce(SocketAddr) -> T) -> T {
    struct Done<'a>(&'a AtomicBool);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let address = server.local_addr().unwrap();
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                server.serve_next(Duration::from_millis(50)).unwrap();
            }
        });
        let _done = Done(&done);
        test(address)
    })
}

/// One request; the status and the JSON body.
fn call(
    address: SocketAddr,
    path: &str,
    client: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let bearer = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let body = body.map(Value::to_string).unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nX-Forwarded-For: {client}\r\n{bearer}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn register(address: SocketAddr, client: &str) -> (u16, Value) {
    call(
        address,
        "/v1/tokens/trial",
        client,
        None,
        Some(&json!({"client_name": "trial agent"})),
    )
}

/// One caller signing up again and again uses up only its own address's
/// sign-ups, not everyone's.
#[test]
fn one_address_cannot_use_up_the_sign_ups_of_every_other() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = hub(dir.path(), &clock);
    let server =
        HttpServer::bind_with_config("127.0.0.1:0", &hub, Credentials::empty(), config()).unwrap();
    let (flood, other) = serving(&server, |address| {
        let flood: Vec<u16> = (0..31)
            .map(|_| register(address, "198.51.100.7").0)
            .collect();
        (flood, register(address, "203.0.113.20"))
    });
    let created = flood.iter().filter(|&&status| status == 201).count();
    assert_eq!(created, 5, "{flood:?}");
    assert!(flood[5..].iter().all(|&status| status == 429), "{flood:?}");
    assert_eq!(other.0, 201, "{}", other.1);
}

/// The shared limit stays behind the per-address one as a ceiling on all
/// sign-ups together.
#[test]
fn the_shared_sign_up_limit_still_caps_all_addresses_together() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = hub(dir.path(), &clock);
    let server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        Credentials::empty(),
        HttpConfig {
            trial_registrations_per_minute: 3,
            ..config()
        },
    )
    .unwrap();
    let statuses: Vec<u16> = serving(&server, |address| {
        (1..=5)
            .map(|n| register(address, &format!("192.0.2.{n}")).0)
            .collect()
    });
    assert_eq!(statuses, [201, 201, 201, 429, 429]);
}

/// A trial token is rate limited even when the server sets no limit for
/// other tokens. The test uses a lower limit than the default (60 a minute),
/// so a bucket refilled while the calls are made cannot hide the limit: at 2
/// a minute, one call comes back every 30 seconds.
#[test]
fn a_trial_token_is_rate_limited_by_default() {
    assert_eq!(HttpConfig::default().rate_limit_per_minute, None);
    assert_eq!(HttpConfig::default().trial_rate_limit_per_minute, 60);
    let limit = 2;
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = hub(dir.path(), &clock);
    let server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        Credentials::empty(),
        HttpConfig {
            trial_rate_limit_per_minute: limit,
            ..config()
        },
    )
    .unwrap();
    let statuses: Vec<u16> = serving(&server, |address| {
        let (status, registered) = register(address, "198.51.100.7");
        assert_eq!(status, 201, "{registered}");
        let token = registered["access_token"].as_str().unwrap().to_owned();
        (0..=limit)
            .map(|_| call(address, "/v1/tools", "198.51.100.7", Some(&token), None).0)
            .collect()
    });
    assert!(statuses[..limit as usize]
        .iter()
        .all(|&status| status == 200));
    assert_eq!(statuses[limit as usize], 429);
}

/// A trial tenant that has stored its quota can write nothing more, over
/// REST or MCP, but can still read; a body larger than the quota is refused.
#[test]
fn a_trial_tenant_stops_writing_at_its_storage_quota() {
    assert_eq!(
        HttpConfig::default().trial_storage_quota_bytes,
        16 * 1024 * 1024
    );
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = hub(dir.path(), &clock);
    let quota = 64 * 1024;
    let server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        Credentials::empty(),
        HttpConfig {
            trial_storage_quota_bytes: quota,
            ..config()
        },
    )
    .unwrap();
    let client = "198.51.100.7";
    let (tenant, results) = serving(&server, |address| {
        let (status, registered) = register(address, client);
        assert_eq!(status, 201, "{registered}");
        let token = registered["access_token"].as_str().unwrap().to_owned();
        let attach = |n: u8| {
            let bytes = vec![n; 40 * 1024];
            call(
                address,
                "/v1/tools/file.attach",
                client,
                Some(&token),
                Some(&json!({"bytes_base64": STANDARD.encode(bytes), "media_type": "text/plain"})),
            )
        };
        let mut results = vec![attach(1), attach(2), attach(3)];
        results.push(call(
            address,
            "/mcp",
            client,
            Some(&token),
            Some(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "part.create", "arguments": {"part": "p", "name": "P"}}
            })),
        ));
        results.push(call(
            address,
            "/v1/tools/part.list",
            client,
            Some(&token),
            Some(&json!({})),
        ));
        let oversized = vec![0_u8; quota as usize];
        results.push(call(
            address,
            "/v1/tools/file.attach",
            client,
            Some(&token),
            Some(&json!({"bytes_base64": STANDARD.encode(oversized), "media_type": "text/plain"})),
        ));
        (registered["tenant"].as_str().unwrap().to_owned(), results)
    });
    let [first, second, third, mcp, read, oversized] = &results[..] else {
        panic!("{results:?}");
    };
    assert_eq!((first.0, &first.1["ok"]), (200, &json!(true)), "{first:?}");
    assert_eq!(
        (second.0, &second.1["ok"]),
        (200, &json!(true)),
        "{second:?}"
    );
    // Checked before each call: the second took the tenant past its quota.
    let tenant = TenantId::parse(&tenant).unwrap();
    let stored = hub.stored_bytes(&tenant).unwrap();
    assert!(stored >= quota, "{stored}");
    assert_eq!(third.0, 200);
    assert_eq!(third.1["ok"], false);
    assert!(
        third.1["summary"].as_str().unwrap().contains("limit"),
        "{third:?}"
    );
    let refused = &mcp.1["result"]["structuredContent"];
    assert_eq!(refused["ok"], false, "{mcp:?}");
    assert!(
        refused["summary"].as_str().unwrap().contains("limit"),
        "{mcp:?}"
    );
    assert_eq!((read.0, &read.1["ok"]), (200, &json!(true)), "{read:?}");
    assert_eq!(oversized.0, 413, "{oversized:?}");
    assert_eq!(hub.stored_bytes(&tenant).unwrap(), stored);
}

/// Uploads that arrive together pass the quota by at most one of them, as
/// uploads one after another do: none is checked against what the tenant had
/// stored before the others.
#[test]
fn uploads_at_once_pass_a_trial_tenants_quota_by_at_most_one() {
    const UPLOADS: u8 = 8;
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = hub(dir.path(), &clock);
    let (quota, size) = (1024 * 1024, 700 * 1024);
    let server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        Credentials::empty(),
        HttpConfig {
            trial_storage_quota_bytes: quota,
            max_connections_per_address: usize::from(UPLOADS),
            ..config()
        },
    )
    .unwrap();
    let client = "198.51.100.9";
    let (tenant, accepted) = serving(&server, |address| {
        let (status, registered) = register(address, client);
        assert_eq!(status, 201, "{registered}");
        let token = registered["access_token"].as_str().unwrap().to_owned();
        let tenant = registered["tenant"].as_str().unwrap().to_owned();
        let ready = std::sync::Barrier::new(usize::from(UPLOADS));
        let accepted = thread::scope(|scope| {
            let uploads: Vec<_> = (0..UPLOADS)
                .map(|n| {
                    let (ready, token, server) = (&ready, &token, &server);
                    // Each upload has a server thread of its own.
                    scope.spawn(move || server.serve_next(Duration::from_secs(20)));
                    scope.spawn(move || {
                        let body = json!({
                            "bytes_base64": STANDARD.encode(vec![n; size]),
                            "media_type": "text/plain"
                        });
                        ready.wait();
                        let path = "/v1/tools/file.attach";
                        call(address, path, client, Some(token), Some(&body)).1["ok"] == true
                    })
                })
                .collect();
            uploads
                .into_iter()
                .map(|upload| upload.join().unwrap())
                .filter(|accepted| *accepted)
                .count()
        });
        (tenant, accepted)
    });
    let stored = hub
        .stored_bytes(&TenantId::parse(&tenant).unwrap())
        .unwrap();
    assert_eq!(accepted, 2, "{stored} bytes stored of a quota of {quota}");
    assert!(stored < quota + size as u64, "{stored}");
}

/// A trial token stops working when its lifetime, 24 hours by default, is up.
#[test]
fn a_trial_token_expires_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = hub(dir.path(), &clock);
    let server =
        HttpServer::bind_with_config("127.0.0.1:0", &hub, Credentials::empty(), config()).unwrap();
    let (before, after, expires_in) = serving(&server, |address| {
        let (status, registered) = register(address, "198.51.100.7");
        assert_eq!(status, 201, "{registered}");
        let token = registered["access_token"].as_str().unwrap().to_owned();
        let before = call(address, "/v1/tools", "198.51.100.7", Some(&token), None).0;
        clock.fetch_add(24 * 3_600_000 + 1, Ordering::Relaxed);
        let after = call(address, "/v1/tools", "198.51.100.7", Some(&token), None).0;
        (before, after, registered["expires_in"].clone())
    });
    assert_eq!(expires_in, 24 * 3600);
    assert_eq!((before, after), (200, 401));
}

/// A trial tenant's state is let go of from memory once it has been idle,
/// and read again from its log when it calls next.
#[test]
fn an_idle_trial_tenants_state_is_let_go_of() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = hub(dir.path(), &clock);
    let server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        Credentials::empty(),
        HttpConfig {
            trial_idle_eviction: Duration::from_millis(50),
            ..config()
        },
    )
    .unwrap();
    let held = |tenant: &str| hub.holds_state(&TenantId::parse(tenant).unwrap());
    serving(&server, |address| {
        let mut trials = Vec::new();
        for client in ["198.51.100.7", "203.0.113.20"] {
            let (status, registered) = register(address, client);
            assert_eq!(status, 201, "{registered}");
            let token = registered["access_token"].as_str().unwrap().to_owned();
            let tenant = registered["tenant"].as_str().unwrap().to_owned();
            trials.push((client, token, tenant));
        }
        let part_list = |(client, token, _): &(&str, String, String)| {
            let (status, listed) = call(
                address,
                "/v1/tools/part.list",
                client,
                Some(token),
                Some(&json!({})),
            );
            assert_eq!((status, &listed["ok"]), (200, &json!(true)), "{listed}");
        };
        part_list(&trials[0]);
        assert!(held(&trials[0].2));
        thread::sleep(Duration::from_millis(120));
        part_list(&trials[1]);
        assert!(!held(&trials[0].2), "an idle trial tenant is still held");
        assert!(held(&trials[1].2));
        // Its next call reads it again.
        part_list(&trials[0]);
        assert!(held(&trials[0].2));
    });
}
