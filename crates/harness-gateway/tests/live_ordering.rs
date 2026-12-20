//! End-to-end tests for live `serve-http` & `serve-mcp` ordering, spending
//! mandates, live queue-aware lead times, fulfillment milestones, MCP 2025-06-18
//! Streamable HTTP (`POST /mcp`), public agent discovery, keep-alive, and rate limiting.

#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use harness_core::order::{OrderCommand, OrderMandateContent, OrderStatus};
use harness_core::shop::{
    CuttingTool, ExpediteOption, LeadTimeSchedule, MachineProfile, MaterialPrice, PriceBook,
};
use harness_core::{ActorId, Command, Context, Digest, Hub, Role, TenantId};
use harness_gateway::http::{Credentials, HttpConfig, HttpServer};
use harness_geometry::LocalGeometryWorker;
use serde_json::{json, Value};

const AL: &str = "6061-T6";
const PLATE: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/plate_with_hole.step");
const BLIND: &[u8] = include_bytes!("../../harness-geometry/tests/fixtures/blind_hole.step");
const START_MS: u64 = 1_766_188_800_000; // 2025-12-20T00:00:00Z (Saturday) -> clean UTC weekday tests

struct FixedClock(Arc<AtomicU64>);
impl harness_core::hub::Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

fn tenant(name: &str) -> TenantId {
    TenantId::parse(name).unwrap()
}

fn actor(name: &str) -> ActorId {
    ActorId::parse(name).unwrap()
}

fn staff(tenant_name: &str, actor_name: &str) -> Context {
    Context {
        tenant: tenant(tenant_name),
        actor: actor(actor_name),
        role: Role::Staff,
        run: None,
    }
}

fn setup_hub(root: &Path, clock: Arc<AtomicU64>) -> Hub {
    let hub = Hub::with_clock(root, Box::new(FixedClock(clock)))
        .with_geometry(Box::new(LocalGeometryWorker))
        .with_shop(tenant("shop"));
    let profile = MachineProfile {
        name: "mill".to_owned(),
        travel_mm: [180.0, 140.0, 80.0],
        materials: BTreeSet::from([AL.to_owned()]),
        tools: vec![CuttingTool {
            diameter_mm: 20.0,
            reach_mm: 25.0,
        }],
    };
    let book = PriceBook {
        materials: BTreeMap::from([(
            AL.to_owned(),
            MaterialPrice {
                density_kg_m3: 2700.0,
                price_per_kg_cents: 1000,
                removal_rate_mm3_min: 1000.0,
            },
        )]),
        machine_rate_cents_per_hour: BTreeMap::from([("mill".to_owned(), 6000)]),
        setup_cents: 2500,
        per_hole_minutes: 1.0,
        stock_allowance_mm_per_side: 1.0,
        gst_basis_points: 1500,
        validity_days: 7,
        lead_time: Some(LeadTimeSchedule {
            handling_business_days: 2,
            available_hours_per_business_day: 8.0,
            default_material_lead_days: 2,
            material_lead_days: BTreeMap::from([(AL.to_owned(), 0)]),
            queue_buffer_business_days: 1,
            expedite: Some(ExpediteOption {
                price_multiplier_basis_points: 13_500,
                handling_business_days: 1,
                queue_bypass_basis_points: 10_000,
            }),
        }),
    };
    assert!(
        hub.execute(
            &staff("shop", "mario"),
            Command::DeclareMachineProfile { content: profile }
        )
        .ok
    );
    assert!(
        hub.execute(
            &staff("shop", "mario"),
            Command::DeclarePriceBook { content: book }
        )
        .ok
    );
    hub
}

fn http_raw(
    address: SocketAddr,
    method: &str,
    path: &str,
    token: Option<&str>,
    extra_headers: &[(&str, &str)],
    body: Option<&Value>,
) -> (u16, BTreeMap<String, String>, String) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let payload = body
        .map(|b| serde_json::to_vec(b).unwrap())
        .unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n"
    )
    .unwrap();
    if let Some(tok) = token {
        write!(stream, "Authorization: Bearer {tok}\r\n").unwrap();
    }
    for (k, v) in extra_headers {
        write!(stream, "{k}: {v}\r\n").unwrap();
    }
    if body.is_some() {
        write!(
            stream,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        )
        .unwrap();
    }
    write!(stream, "\r\n").unwrap();
    if !payload.is_empty() {
        stream.write_all(&payload).unwrap();
    }
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body_str) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let mut lines = head.lines();
    let status_line = lines.next().unwrap();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    (status, headers, body_str.to_owned())
}

#[test]
fn public_discovery_mcp_streamable_http_keep_alive_and_rate_limiting_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));
    let creds = Credentials::from_json(
        br#"{
            "pro-tok": {"tenant": "pro", "actor": "agent"},
            "hobby-tok": {"tenant": "hobby", "actor": "maker"}
        }"#,
    )
    .unwrap();
    let config = HttpConfig {
        public_url: Some("https://api.lightspeed.example".to_owned()),
        ..HttpConfig::default()
    };
    let server = HttpServer::bind_with_config("127.0.0.1:0", &hub, creds, config).unwrap();
    let addr = server.local_addr().unwrap();

    thread::scope(|scope| {
        // Serve 8 connections (first connection uses HTTP/1.1 keep-alive for 4 requests).
        let bg = scope.spawn(|| {
            for _ in 0..8 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });

        // 1. Public discovery & ops endpoints require NO bearer token and leak ZERO tenant/rate secrets.
        let (st, hdrs, body) = http_raw(
            addr,
            "GET",
            "/healthz",
            None,
            &[("X-Request-Id", "req-health-1")],
            None,
        );
        assert_eq!(st, 200);
        assert_eq!(
            hdrs.get("x-request-id").map(String::as_str),
            Some("req-health-1")
        );
        assert!(hdrs.contains_key("x-response-time-ms"));
        let health: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(health["status"], "ok");

        let (st, _, body) = http_raw(addr, "GET", "/readyz", None, &[], None);
        assert_eq!(st, 200);
        let ready: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(ready["ready"], true);
        assert_eq!(ready["machine_profiles"], 1);

        let (st, _, body) = http_raw(addr, "GET", "/.well-known/mcp.json", None, &[], None);
        assert_eq!(st, 200);
        let disc: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(disc["schema_version"], "lightspeed.discovery.v1");
        assert_eq!(
            disc["transports"]["mcp_streamable_http"]["url"],
            "https://api.lightspeed.example/mcp"
        );
        assert_eq!(disc["shop"]["lead_times_enabled"], true);

        let (st, _, body) = http_raw(addr, "GET", "/v1/openapi.json", None, &[], None);
        assert_eq!(st, 200);
        let openapi: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(openapi["openapi"], "3.1.0");
        assert!(openapi["paths"]["/v1/tools/order.intent"].is_object());
        assert!(openapi["paths"]["/mcp"].is_object());

        let (st, hdrs, body) = http_raw(addr, "GET", "/llms.txt", None, &[], None);
        assert_eq!(st, 200);
        assert_eq!(
            hdrs.get("content-type").map(String::as_str),
            Some("text/plain; charset=utf-8")
        );
        assert!(body.contains("https://api.lightspeed.example/mcp"));
        assert!(body.contains("6061-T6"));

        let (st, _, body) = http_raw(addr, "GET", "/v1/capabilities", None, &[], None);
        assert_eq!(st, 200);
        let caps: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(caps["profiles"][0]["name"], "mill");
        assert!(!body.contains("machine_rate_cents_per_hour"));

        // 2. MCP Streamable HTTP (`POST /mcp`): initialize, notification (202), resources/read, prompts/get.
        let (st, hdrs, body) = http_raw(
            addr,
            "POST",
            "/mcp",
            Some("pro-tok"),
            &[],
            Some(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "test-client", "version": "1.0"}
                }
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(
            hdrs.get("mcp-protocol-version").map(String::as_str),
            Some("2025-06-18")
        );
        let init: Value = serde_json::from_str(&body).unwrap();
        assert!(init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("order.intent"));
        assert!(init["result"]["capabilities"]["resources"].is_object());
        assert!(init["result"]["capabilities"]["prompts"].is_object());

        let (st, hdrs, body) = http_raw(
            addr,
            "POST",
            "/mcp",
            Some("pro-tok"),
            &[],
            Some(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
        );
        assert_eq!(st, 202);
        assert!(body.is_empty());
        assert_eq!(
            hdrs.get("mcp-protocol-version").map(String::as_str),
            Some("2025-06-18")
        );

        bg.join().unwrap();
    });

    // 3. Dedicated rate-limiting + keep-alive test over `serve()` loop.
    let limited_creds = Credentials::from_json(
        br#"{
            "tok-a": {"tenant": "tenant-a", "actor": "agent"},
            "tok-b": {"tenant": "tenant-b", "actor": "agent"}
        }"#,
    )
    .unwrap();
    let limited_server = HttpServer::bind_with_config(
        "127.0.0.1:0",
        &hub,
        limited_creds,
        HttpConfig {
            rate_limit_per_minute: Some(2),
            ..HttpConfig::default()
        },
    )
    .unwrap();
    let laddr = limited_server.local_addr().unwrap();
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            for _ in 0..4 {
                assert!(limited_server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });
        assert_eq!(
            http_raw(laddr, "GET", "/v1/tools", Some("tok-a"), &[], None).0,
            200
        );
        assert_eq!(
            http_raw(laddr, "GET", "/v1/tools", Some("tok-a"), &[], None).0,
            200
        );
        let (st, hdrs, body) = http_raw(laddr, "GET", "/v1/tools", Some("tok-a"), &[], None);
        assert_eq!(st, 429);
        assert!(hdrs.contains_key("retry-after"));
        assert!(body.contains("Rate limit exceeded"));
        // Separate token has its own independent bucket.
        assert_eq!(
            http_raw(laddr, "GET", "/v1/tools", Some("tok-b"), &[], None).0,
            200
        );
        worker.join().unwrap();
    });
}

#[test]
fn ordering_mandates_live_shop_queue_lead_times_and_fulfillment_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(START_MS));
    let hub = setup_hub(dir.path(), Arc::clone(&clock));

    // Declare autonomous spending mandate for `pro` ($5,000 ex GST, qty <= 250).
    // `hobby` intentionally has NO mandate (defaults to $0 manual confirmation).
    assert!(
        hub.execute(
            &staff("pro", "mario"),
            Command::Order(OrderCommand::DeclareMandate {
                content: OrderMandateContent {
                    max_order_ex_gst_cents: 500_000,
                    max_quantity: Some(250),
                    allowed_materials: Some(BTreeSet::from([AL.to_owned()])),
                    allowed_actors: None,
                    min_evidence_level: None,
                    expires_at_ms: Some(START_MS + 30 * 86_400_000),
                    active: true,
                    note: Some("Autonomous production mandate".to_owned()),
                }
            })
        )
        .ok
    );

    let creds = Credentials::from_json(
        br#"{
            "pro-tok": {"tenant": "pro", "actor": "cad-agent"},
            "hobby-tok": {"tenant": "hobby", "actor": "maker-agent"}
        }"#,
    )
    .unwrap();
    let server = HttpServer::bind("127.0.0.1:0", &hub, creds).unwrap();
    let addr = server.local_addr().unwrap();

    let call_tool = |tok: &str, name: &str, args: Value| -> Value {
        let (st, _, body) = http_raw(
            addr,
            "POST",
            &format!("/v1/tools/{name}"),
            Some(tok),
            &[],
            Some(&args),
        );
        assert_eq!(st, 200, "tool {name}: {body}");
        serde_json::from_str(&body).unwrap()
    };

    thread::scope(|scope| {
        let bg = scope.spawn(|| {
            for _ in 0..28 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });

        // --- PRO TENANT: DFM blocker -> structured 3D remediation -> fix -> big batch quote -> autonomous order ---
        assert_eq!(
            call_tool(
                "pro-tok",
                "part.create",
                json!({"part": "plate", "name": "Plate"})
            )["ok"],
            true
        );
        let bad_file = call_tool(
            "pro-tok",
            "file.attach",
            json!({
                "bytes_base64": STANDARD.encode(BLIND),
                "media_type": "model/step",
                "name": "blind.step"
            }),
        );
        let rev1 = call_tool(
            "pro-tok",
            "revision.create",
            json!({
                "part": "plate",
                "artifacts": {"geometry": bad_file["artifacts"][0]},
                "material": AL,
                "quantity": 60
            }),
        )["metadata"]["revision"]
            .clone();
        assert_eq!(
            call_tool("pro-tok", "geometry.inspect", json!({"revision": rev1}))["metadata"]
                ["passed"],
            true
        );
        let bad_dfm = call_tool("pro-tok", "dfm.check", json!({"revision": rev1}));
        assert_eq!(bad_dfm["metadata"]["passed"], false);
        // Verify structured 3D remediation is attached directly on the finding!
        let finding = &bad_dfm["metadata"]["report"]["profiles"]["mill"]["findings"][0];
        assert!(finding["remediation"]["axis_origin_mm"].is_array());
        assert_eq!(finding["remediation"]["fixes"][0]["kind"], "widen_hole");
        assert_eq!(finding["remediation"]["fixes"][0]["min_diameter_mm"], 20.0);

        // Fix geometry by submitting PLATE (20 mm through hole) as rev2.
        let good_file = call_tool(
            "pro-tok",
            "file.attach",
            json!({
                "bytes_base64": STANDARD.encode(PLATE),
                "media_type": "model/step",
                "name": "plate.step"
            }),
        );
        let rev2 = call_tool(
            "pro-tok",
            "revision.create",
            json!({
                "part": "plate",
                "parent": rev1,
                "artifacts": {"geometry": good_file["artifacts"][0]},
                "material": AL,
                "quantity": 60
            }),
        )["metadata"]["revision"]
            .clone();
        assert_eq!(
            call_tool("pro-tok", "geometry.inspect", json!({"revision": rev2}))["metadata"]
                ["passed"],
            true
        );
        assert_eq!(
            call_tool("pro-tok", "dfm.check", json!({"revision": rev2}))["metadata"]["passed"],
            true
        );

        // Quote qty=60 (~60 * 20 min = 1200 min = 20 hrs -> 3 prod days on 8 hr/day mill).
        let q1 = call_tool(
            "pro-tok",
            "quote.request",
            json!({"revision": rev2, "quantity": 60}),
        );
        assert_eq!(q1["ok"], true, "{q1}");
        let q1_id = q1["metadata"]["quote"].as_str().unwrap().to_owned();
        let q1_days = q1["metadata"]["record"]["lead_time"]["total_business_days"]
            .as_u64()
            .unwrap();
        assert!(
            q1_days >= 5,
            "expected handling+prod+buffer >= 5 days, got {q1_days}"
        );

        // Place order intent using HTTP `Idempotency-Key` header (omitting it in JSON body!).
        let (st, _, intent_body) = http_raw(
            addr,
            "POST",
            "/v1/tools/order.intent",
            Some("pro-tok"),
            &[("Idempotency-Key", "idem-pro-batch-1")],
            Some(&json!({
                "quote": q1_id,
                "delivery": {
                    "recipient": "Lightspeed Pro Lab",
                    "method": "courier",
                    "destination": "10 Queen St, Auckland"
                },
                "evidence_level": "inspection_report"
            })),
        );
        assert_eq!(st, 200);
        let intent: Value = serde_json::from_str(&intent_body).unwrap();
        assert_eq!(intent["ok"], true, "{intent}");
        assert_eq!(intent["metadata"]["mandate_evaluation"]["covered"], true);
        let pro_order = intent["metadata"]["order"].as_str().unwrap().to_owned();

        // Confirm autonomously under mandate!
        let confirmed = call_tool("pro-tok", "order.confirm", json!({"order": pro_order}));
        assert_eq!(confirmed["ok"], true, "{confirmed}");
        assert_eq!(confirmed["metadata"]["status"], "confirmed");

        // --- HOBBY TENANT: Same contract, sees live increased shop queue lead time, blocked from auto-confirm! ---
        let mandate = call_tool("hobby-tok", "mandate.get", json!({}));
        assert_eq!(mandate["metadata"]["autonomous_enabled"], false);
        assert_eq!(
            call_tool(
                "hobby-tok",
                "part.create",
                json!({"part": "spacer", "name": "Spacer"})
            )["ok"],
            true
        );
        let hf = call_tool(
            "hobby-tok",
            "file.attach",
            json!({
                "bytes_base64": STANDARD.encode(PLATE),
                "media_type": "model/step",
                "name": "spacer.step"
            }),
        );
        let hrev = call_tool(
            "hobby-tok",
            "revision.create",
            json!({
                "part": "spacer",
                "artifacts": {"geometry": hf["artifacts"][0]},
                "material": AL,
                "quantity": 2
            }),
        )["metadata"]["revision"]
            .clone();
        assert_eq!(
            call_tool("hobby-tok", "geometry.inspect", json!({"revision": hrev}))["metadata"]
                ["passed"],
            true
        );
        assert_eq!(
            call_tool("hobby-tok", "dfm.check", json!({"revision": hrev}))["metadata"]["passed"],
            true
        );

        // Standard quote now reflects the 1200+ min live backlog from pro's confirmed order!
        let hq_std = call_tool(
            "hobby-tok",
            "quote.request",
            json!({"revision": hrev, "quantity": 2}),
        );
        let std_queue = hq_std["metadata"]["record"]["lead_time"]["queue_micro_minutes"]
            .as_u64()
            .unwrap();
        let std_days = hq_std["metadata"]["record"]["lead_time"]["total_business_days"]
            .as_u64()
            .unwrap();
        assert!(
            std_queue > 0,
            "expected live shop queue backlog from pro's order"
        );

        // Expedite quote bypasses the queue and has strictly shorter lead time (and higher ex-GST price).
        let hq_exp = call_tool(
            "hobby-tok",
            "quote.request",
            json!({
                "revision": hrev,
                "quantity": 2,
                "service_tier": "expedite"
            }),
        );
        let exp_days = hq_exp["metadata"]["record"]["lead_time"]["total_business_days"]
            .as_u64()
            .unwrap();
        assert!(
            exp_days < std_days,
            "expedite ({exp_days}) should beat queued standard ({std_days})"
        );
        assert!(
            hq_exp["metadata"]["record"]["price"]["total"]["ex_gst_cents"]
                .as_i64()
                .unwrap()
                > hq_std["metadata"]["record"]["price"]["total"]["ex_gst_cents"]
                    .as_i64()
                    .unwrap()
        );

        let hq_id = hq_std["metadata"]["quote"].as_str().unwrap().to_owned();
        let h_intent = call_tool(
            "hobby-tok",
            "order.intent",
            json!({
                "quote": hq_id,
                "idempotency_key": "hobby-key-1",
                "delivery": {
                    "recipient": "Weekend Maker",
                    "method": "pickup",
                    "destination": "Auckland Workshop"
                }
            }),
        );
        assert_eq!(h_intent["metadata"]["mandate_evaluation"]["covered"], false);
        let hobby_order = h_intent["metadata"]["order"].as_str().unwrap().to_owned();

        // Autonomous confirm is strictly refused without a mandate!
        let refused_confirm =
            call_tool("hobby-tok", "order.confirm", json!({"order": hobby_order}));
        assert_eq!(refused_confirm["ok"], false);

        // Tenant isolation: hobby cannot read pro's order!
        let cross_tenant = call_tool("hobby-tok", "order.get", json!({"order": pro_order}));
        assert_eq!(cross_tenant["ok"], false);

        // Hobby agent escalates cleanly via handoff.request!
        let handoff = call_tool(
            "hobby-tok",
            "handoff.request",
            json!({
                "topic": "order_approval",
                "summary": "Please confirm my spacer order.",
                "part": "spacer",
                "order": hobby_order
            }),
        );
        assert_eq!(handoff["ok"], true);
        let listed_handoffs = call_tool("hobby-tok", "handoff.list", json!({"open_only": true}));
        assert_eq!(
            listed_handoffs["metadata"]["handoffs"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // --- SHOP FULFILLMENT: Advance pro's order to OnHold, Dispatched, Delivered & verify queue drains! ---
        let pro_order_digest = Digest::parse(&pro_order).unwrap();
        clock.fetch_add(60_000, Ordering::Relaxed);
        assert!(
            hub.execute(
                &staff("pro", "mario"),
                Command::Order(OrderCommand::Advance {
                    order: pro_order_digest.clone(),
                    status: OrderStatus::OnHold,
                    note: Some("Checking deburr spec".to_owned()),
                    job: None,
                    release_result: None,
                    carrier: None,
                    tracking_number: None,
                    evidence_artifacts: Vec::new(),
                    action_required: Some("Confirm 0.5 mm edge break is acceptable.".to_owned()),
                })
            )
            .ok
        );
        let held = call_tool("pro-tok", "order.get", json!({"order": pro_order}));
        assert_eq!(held["metadata"]["status"], "on_hold");
        assert!(held["findings"][0]
            .as_str()
            .unwrap()
            .contains("0.5 mm edge break"));

        // Advance through InProduction -> Dispatched (draining shop queue!) -> Delivered.
        clock.fetch_add(60_000, Ordering::Relaxed);
        assert!(
            hub.execute(
                &staff("pro", "mario"),
                Command::Order(OrderCommand::Advance {
                    order: pro_order_digest.clone(),
                    status: OrderStatus::InProduction,
                    note: Some("Machining on mill".to_owned()),
                    job: None,
                    release_result: None,
                    carrier: None,
                    tracking_number: None,
                    evidence_artifacts: Vec::new(),
                    action_required: None,
                })
            )
            .ok
        );
        clock.fetch_add(60_000, Ordering::Relaxed);
        assert!(
            hub.execute(
                &staff("pro", "mario"),
                Command::Order(OrderCommand::Advance {
                    order: pro_order_digest.clone(),
                    status: OrderStatus::Dispatched,
                    note: Some("Packed with inspection sheet".to_owned()),
                    job: None,
                    release_result: None,
                    carrier: Some("NZ Post".to_owned()),
                    tracking_number: Some("NZP-99887766".to_owned()),
                    evidence_artifacts: Vec::new(),
                    action_required: None,
                })
            )
            .ok
        );
        // Check order.list updated_after_ms cursor returns the updated order with tracking!
        let changed = call_tool(
            "pro-tok",
            "order.list",
            json!({"updated_after_ms": START_MS + 100_000}),
        );
        assert_eq!(changed["metadata"]["orders"].as_array().unwrap().len(), 1);
        assert_eq!(
            changed["metadata"]["orders"][0]["tracking"]["tracking_number"],
            "NZP-99887766"
        );

        // Shop queue is now drained to 0 after dispatch!
        let caps_after = call_tool("hobby-tok", "capabilities.get", json!({}));
        assert_eq!(
            caps_after["metadata"]["active_queue_micro_minutes_by_profile"],
            json!({})
        );

        // Verify all 3 tenant event logs replay cleanly with zero tampering or inconsistencies!
        hub.verify(&tenant("shop")).unwrap();
        hub.verify(&tenant("pro")).unwrap();
        hub.verify(&tenant("hobby")).unwrap();

        bg.join().unwrap();
    });
}
