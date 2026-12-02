//! Step 11: a staff credential reaches product development over HTTP and MCP;
//! a customer credential cannot see it; no named-person decision is a tool.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, Command, Context, Digest, Hub, ProductCommand, Role, SourcingCommand, TenantId,
};
use harness_gateway::http::{Credentials, HttpServer};
use harness_gateway::{call, mcp, registered, tools, tools_for, CallError, Identity};
use serde_json::{json, Value};

const CREDENTIALS: &[u8] = br#"{
    "staff-token": {"tenant": "lightspeed", "actor": "agent-1", "role": "staff"},
    "other-staff": {"tenant": "other", "actor": "agent-2", "role": "staff"},
    "buyer-token": {"tenant": "buyer", "actor": "agent"}
}"#;

/// Hub commands that only a named person may decide, and shop and part
/// commands that were never on the gateway. None may be a tool.
const NEVER_TOOLS: &[&str] = &[
    "sourcing.declare_policy",
    "catalogue.prefer",
    "offer.approve_alternate",
    "offer.reject",
    "product.requirement.confirm",
    "product.requirement.withdraw",
    "assumption.answer",
    "build.receive",
    "build.finish",
    "build.confirm_assembly",
    "study.choose",
    "gate.accept",
    "autonomy.declare_class",
    "autonomy.assign",
    "autonomy.declare_versions",
    "autonomy.record_suite_run",
    "autonomy.set_level",
    "autonomy.record_finding",
    "autonomy.set_ceiling",
    "declare_machine_profile",
    "declare_price_book",
    "confirm_requirement",
];

const STAFF_TOOLS: &[&str] = &[
    "product.create",
    "product.revise",
    "product.update",
    "product.bom",
    "product.where_used",
    "product.import",
    "product.export",
    "product.impact",
    "cost.estimate",
    "cost.roll_up",
    "catalogue.add",
    "offer.record",
    "offer.show",
    "offer.list",
    "build.start",
    "build.set_status",
    "build.substitute",
    "build.as_built",
    "build.draft_procedure",
    "build.assign_serials",
    "build.install",
    "build.where_lot",
    "build.plan_assembly",
    "product.requirement.add",
    "verification.check",
    "verification.record",
    "verification.matrix",
    "verification.record_structural",
    "assumption.record",
    "assumption.rest_on",
    "assumption.list",
    "design.submit",
    "design.rebuild",
    "design.show",
    "interface.define",
    "assembly.check",
    "assembly.show",
    "assembly.import_step",
    "study.open",
    "study.add_candidate",
    "study.conclude",
    "study.show",
    "gate.check",
    "gate.show",
    "gate.pass",
    "autonomy.show",
];

fn tenant(name: &str) -> TenantId {
    TenantId::parse(name).unwrap()
}

fn person(name: &str) -> Context {
    Context {
        tenant: tenant("lightspeed"),
        actor: ActorId::parse(name).unwrap(),
        role: Role::Staff,
        run: None,
    }
}

/// What `lsh` does for a named person, straight on the hub.
fn as_person(hub: &Hub, name: &str, command: Command) -> Value {
    let result = hub.execute(&person(name), command);
    assert!(result.ok, "{result:#?}");
    json!(result)
}

fn declare_policy(hub: &Hub) {
    as_person(
        hub,
        "mario",
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({
                "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"], "fx": {}
            }))
            .unwrap(),
        })),
    );
}

fn request(address: SocketAddr, route: &str, token: &str, body: Option<&Value>) -> (u16, Value) {
    let mut client = TcpStream::connect_timeout(&address, Duration::from_secs(5)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let body = body.map(Value::to_string).unwrap_or_default();
    write!(client, "{method} {route} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap())
}

/// Serves HTTP for the length of `run`, which gets a POST and a GET helper.
fn with_server(
    hub: &Hub,
    run: impl FnOnce(&dyn Fn(&str, &str, Value) -> (u16, Value), &dyn Fn(&str) -> Value),
) {
    let server = HttpServer::bind(
        "127.0.0.1:0",
        hub,
        Credentials::from_json(CREDENTIALS).unwrap(),
    )
    .unwrap();
    let address = server.local_addr().unwrap();
    let done = AtomicBool::new(false);
    /// Stops the server even when an assertion in `run` panics.
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                server.serve_next(Duration::from_millis(50)).unwrap();
            }
        });
        let _stop = Stop(&done);
        let post = |token: &str, tool: &str, body: Value| {
            request(address, &format!("/v1/tools/{tool}"), token, Some(&body))
        };
        let list = |token: &str| {
            let (status, listed) = request(address, "/v1/tools", token, None);
            assert_eq!(status, 200);
            listed["tools"].clone()
        };
        run(&post, &list);
        done.store(true, Ordering::Relaxed);
    });
}

fn names(listed: &Value) -> Vec<String> {
    listed
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

fn ok(status_and_body: (u16, Value)) -> Value {
    let (status, body) = status_and_body;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], true, "{body:#}");
    body
}

#[test]
fn a_staff_token_drives_a_product_over_http_and_people_decide_on_the_hub() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    declare_policy(&hub);
    with_server(&hub, |post, list| {
        let staff = "staff-token";
        let listed = list(staff);
        assert_eq!(listed, tools_for(Role::Staff));
        let listed = names(&listed);
        let customer_tools = names(&tools());
        assert_eq!(&listed[..customer_tools.len()], &customer_tools[..]);
        assert_eq!(&listed[customer_tools.len()..], STAFF_TOOLS);

        ok(post(
            staff,
            "product.create",
            json!({"product": "stand", "name": "Stand"}),
        ));
        ok(post(
            staff,
            "catalogue.add",
            json!({
                "item": "m5x16-cap-screw",
                "content": {
                    "name": "M5 x 16 socket head cap screw", "class": "screw", "standard": "ISO 4762",
                    "attributes": {"thread": {"text": "M5"}, "length": {"value": 16, "unit": "mm"}}
                }
            }),
        ));
        let revision = ok(post(
            staff,
            "product.revise",
            json!({
                "product": "stand",
                "lines": [{"designator": "F1", "item": {"catalogue": "m5x16-cap-screw"},
                           "quantity": {"value": 4, "unit": "each"}, "route": "buy"}]
            }),
        ))["metadata"]["product_revision"]
            .as_str()
            .unwrap()
            .to_owned();
        let capture = b"<html>M5 x 16 cap screws, pack of 50, $10.00</html>";
        let offer = ok(post(
            staff,
            "offer.record",
            json!({
                "offer": {
                    "item": {"catalogue": "m5x16-cap-screw"}, "supplier": "fastener-co",
                    "url": "https://example.com/fastener-co/m5",
                    "price": {"minor_units": 1000, "currency": "NZD", "gst": "included"},
                    "pack": {"value": 50, "unit": "each"}, "lead_time_days": 3,
                    "attributes": {"thread": {"text": "m5"}, "length": {"value": 16, "unit": "mm"}}
                },
                "capture_base64": STANDARD.encode(capture),
                "media_type": "text/html"
            }),
        ));
        assert_eq!(offer["metadata"]["standing"], "match");
        // The capture is stored as an artifact under the hash of the decoded bytes.
        assert_eq!(offer["artifacts"][0], Digest::of(capture).as_str());
        let shown = ok(post(
            staff,
            "offer.show",
            json!({"offer": offer["metadata"]["offer"]}),
        ));
        assert_eq!(shown["metadata"]["recorded_by"], "agent-1", "{shown:#}");

        let cost = ok(post(
            staff,
            "cost.roll_up",
            json!({"revision": revision, "quantities": [1]}),
        ));
        // One pack of 50 at $10.00 incl GST: 1000 / 1.15 = 869.57, so 870 ex GST and 130 GST.
        let build = &cost["metadata"]["builds"][0];
        assert_eq!(build["complete"], true, "{cost:#}");
        assert_eq!(
            build["by_supplier"][0]["to_buy"],
            json!({"ex_gst_cents": 870, "gst_cents": 130, "incl_gst_cents": 1000})
        );
        ok(post(staff, "product.bom", json!({"revision": revision})));

        let proposed = ok(post(
            staff,
            "product.requirement.add",
            json!({"requirement": {
                "product": "stand", "statement": "One stand costs at most $12.00 ex GST to buy.",
                "source": "Brief", "method": "analysis",
                "check": {"check": "cost_at_most", "build_quantity": 1, "cents_ex_gst": 1200}
            }}),
        ));
        let requirement =
            Digest::parse(proposed["metadata"]["requirement"].as_str().unwrap()).unwrap();
        // The named person's decision is made on the hub, not through the gateway.
        as_person(
            &hub,
            "mario",
            Command::Product(ProductCommand::Verify(
                VerificationCommand::ConfirmRequirement {
                    requirement: requirement.clone(),
                },
            )),
        );
        let checked = ok(post(
            staff,
            "verification.check",
            json!({"revision": revision}),
        ));
        assert_eq!(checked["metadata"]["passed"], true, "{checked:#}");
        let matrix = ok(post(
            staff,
            "verification.matrix",
            json!({"revision": revision}),
        ));
        assert!(
            matrix.to_string().contains(requirement.as_str()),
            "{matrix:#}"
        );

        // Restrictions the hub would also refuse are refused before it.
        let state = hub.state(&tenant("lightspeed")).unwrap().seq;
        let (status, refusal) = post(
            staff,
            "gate.pass",
            json!({"revision": revision, "level": "pilot"}),
        );
        assert_eq!((status, &refusal["ok"]), (400, &json!(false)));
        assert!(refusal["summary"]
            .as_str()
            .unwrap()
            .contains("concept or prototype"));
        // gate.pass at concept reaches the hub, which refuses a non-approver.
        let (status, refusal) = post(
            staff,
            "gate.pass",
            json!({"revision": revision, "level": "concept"}),
        );
        assert_eq!((status, &refusal["ok"]), (200, &json!(false)));
        assert!(
            refusal["summary"]
                .as_str()
                .unwrap()
                .contains("not a declared approver"),
            "{refusal:#}"
        );
        ok(post(
            staff,
            "build.start",
            json!({"build": "b1", "revision": revision, "quantity": 1}),
        ));
        let line = json!({"item": {"catalogue": "m5x16-cap-screw"}});
        let (status, _) = post(
            staff,
            "build.set_status",
            json!({"build": "b1", "line": line, "status": "received"}),
        );
        assert_eq!(status, 400);
        ok(post(
            staff,
            "build.set_status",
            json!({"build": "b1", "line": line, "status": "ordered",
            "source": {"from": "offer", "offer": offer["metadata"]["offer"]}}),
        ));
        // Only build.start and the ordered status were recorded since the count.
        assert_eq!(hub.state(&tenant("lightspeed")).unwrap().seq, state + 2);

        // Another tenant's staff token cannot read this tenant's product.
        let (status, foreign) = post("other-staff", "product.bom", json!({"revision": revision}));
        assert_eq!((status, &foreign["ok"]), (200, &json!(false)));
        assert!(
            foreign["summary"].as_str().unwrap().contains("not found"),
            "{foreign:#}"
        );
        let (status, foreign) = post(
            "other-staff",
            "offer.show",
            json!({"offer": offer["metadata"]["offer"]}),
        );
        assert_eq!((status, &foreign["ok"]), (200, &json!(false)));
    });
}

#[test]
fn a_customer_token_cannot_see_or_reach_a_staff_tool_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    with_server(&hub, |post, list| {
        let listed = list("buyer-token");
        assert_eq!(listed, tools());
        assert!(names(&listed)
            .iter()
            .all(|name| !STAFF_TOOLS.contains(&name.as_str())));
        let unknown = post("buyer-token", "no.such.tool", json!({}));
        assert_eq!(unknown.0, 404);
        for body in [
            json!({"product": "stand", "name": "Stand"}),
            json!({"bogus": 1}),
            json!({}),
        ] {
            assert_eq!(post("buyer-token", "product.create", body.clone()), unknown);
        }
        assert_eq!(
            post("buyer-token", "gate.pass", json!({"level": "pilot"})),
            unknown
        );
    });
    assert_eq!(hub.state(&tenant("buyer")).unwrap().seq, 0);
}

fn mcp_session(hub: &Hub, identity: &Identity, requests: &[Value]) -> Vec<Value> {
    let input: String = requests
        .iter()
        .map(|request| format!("{request}\n"))
        .collect();
    let mut out = Vec::new();
    mcp::serve(hub, identity, input.as_bytes(), &mut out).unwrap();
    out.split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

#[test]
fn mcp_reaches_the_hub_for_staff_and_hides_staff_tools_from_customers() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let actor = ActorId::parse("agent-1").unwrap();
    let staff = Identity::staff(tenant("lightspeed"), actor.clone());
    let responses = mcp_session(
        &hub,
        &staff,
        &[
            rpc(1, "tools/list", json!({})),
            rpc(
                2,
                "tools/call",
                json!({"name": "product.create", "arguments": {"product": "lamp", "name": "Lamp"}}),
            ),
            rpc(
                3,
                "tools/call",
                json!({"name": "assumption.list", "arguments": {"product": "lamp"}}),
            ),
        ],
    );
    assert_eq!(responses[0]["result"]["tools"], tools_for(Role::Staff));
    for response in &responses[1..] {
        assert_eq!(response["result"]["isError"], false, "{response:#}");
    }
    assert!(hub.state(&tenant("lightspeed")).unwrap().seq >= 1);

    let customer = Identity::new(tenant("lightspeed"), actor);
    let responses = mcp_session(
        &hub,
        &customer,
        &[
            rpc(1, "tools/list", json!({})),
            rpc(
                2,
                "tools/call",
                json!({"name": "no.such.tool", "arguments": {}}),
            ),
            rpc(
                2,
                "tools/call",
                json!({"name": "product.create", "arguments": {"product": "x", "name": "X"}}),
            ),
            rpc(
                2,
                "tools/call",
                json!({"name": "assumption.list", "arguments": {"bogus": true}}),
            ),
        ],
    );
    assert_eq!(responses[0]["result"]["tools"], tools());
    assert_eq!(responses[2], responses[1]);
    assert_eq!(responses[3], responses[1]);
    assert_eq!(responses[1]["error"]["message"], "Unknown tool");
}

#[test]
fn a_staff_token_reads_the_autonomy_levels_and_cannot_change_them() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let identity = Identity::staff(tenant("lightspeed"), ActorId::parse("agent-1").unwrap());
    let shown = call(&hub, &identity, "autonomy.show", &json!({})).unwrap();
    assert!(shown.ok, "{}", shown.summary);
    // Decision 8's default: no class goes above D2 until a person decides.
    assert_eq!(shown.metadata["ceiling"], "D2");
    for decision in [
        "autonomy.set_level",
        "autonomy.set_ceiling",
        "autonomy.declare_class",
        "autonomy.record_suite_run",
    ] {
        assert_eq!(
            call(&hub, &identity, decision, &json!({})).err(),
            Some(CallError::UnknownTool),
            "{decision}"
        );
    }
    assert_eq!(hub.state(&tenant("lightspeed")).unwrap().seq, 0);
}

#[test]
fn no_named_person_decision_is_a_gateway_tool() {
    let registered = registered();
    let hub_names: BTreeSet<_> = registered.iter().map(|(_, hub, _)| *hub).collect();
    for decision in NEVER_TOOLS {
        assert!(
            !hub_names.contains(decision),
            "{decision} is a gateway tool"
        );
    }
    let staff: Vec<_> = registered
        .iter()
        .filter(|(_, _, staff_only)| *staff_only)
        .map(|(name, hub, _)| {
            assert_eq!(name, hub, "a product tool is named after its hub command");
            *name
        })
        .collect();
    assert_eq!(staff, STAFF_TOOLS);
}

#[test]
fn every_staff_tool_refuses_missing_and_unknown_arguments_before_the_hub() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let identity = Identity::staff(tenant("lightspeed"), ActorId::parse("agent-1").unwrap());
    for name in STAFF_TOOLS {
        for arguments in [json!({}), json!({"bogus": 1})] {
            // The one tool with no arguments has nothing to be missing.
            if *name == "autonomy.show" && arguments == json!({}) {
                continue;
            }
            match call(&hub, &identity, name, &arguments) {
                Err(CallError::InvalidArguments(message)) => {
                    if arguments == json!({}) {
                        assert!(
                            message.contains("Missing") || message.contains("exactly one"),
                            "{name}: {message}"
                        );
                    } else {
                        assert!(message.contains("Unknown argument"), "{name}: {message}");
                    }
                }
                other => panic!("{name} with {arguments}: {other:?}"),
            }
        }
    }
    assert_eq!(hub.state(&tenant("lightspeed")).unwrap().seq, 0);
}

#[test]
fn a_bad_credentials_file_is_refused_at_load() {
    for bad in [
        r#"{"t": {"tenant": "a", "actor": "b", "role": "admin"}}"#,
        r#"{"t": {"tenant": "a", "actor": "b", "role": "customer"}}"#,
        r#"{"t": {"tenant": "a", "actor": "b", "role": true}}"#,
        r#"{"t": {"tenant": "a", "actor": "b", "staff": "role"}}"#,
        r#"{"t": {"tenant": "a", "actor": "b", "role": "staff", "extra": "x"}}"#,
        r#"{"t": {"tenant": "a"}}"#,
        r#"{"t": ["a", "b", "staff"]}"#,
    ] {
        assert!(Credentials::from_json(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(Credentials::from_json(CREDENTIALS).is_ok());
}
