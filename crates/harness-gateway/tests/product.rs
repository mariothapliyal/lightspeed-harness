//! Step 11: a staff credential reaches product development over HTTP and MCP;
//! a customer credential cannot see it; no named-person decision is a tool.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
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

mod common;
use common::request;

const CREDENTIALS: &[u8] = br#"{
    "staff-token": {"tenant": "lightspeed", "actor": "agent-1", "role": "staff"},
    "other-staff": {"tenant": "other", "actor": "agent-2", "role": "staff"},
    "buyer-staff": {"tenant": "buyer", "actor": "agent-3", "role": "staff"},
    "approver-token": {"tenant": "lightspeed", "actor": "mario", "role": "staff"},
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
    "order.declare_mandate",
    "order.advance",
    "order.queue",
    "order.job_draft",
    "handoff.resolve",
    "auth.issue_token",
    "auth.revoke_token",
    "auth.list_tokens",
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
    "design.decline",
    "design.request",
    "design.requests",
    "design.resolve_request",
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
            request(
                address,
                &format!("/v1/tools/{tool}"),
                Some(token),
                Some(&body),
            )
        };
        let list = |token: &str| {
            let (status, listed) = request(address, "/v1/tools", Some(token), None);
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
        // Saying that items are in hand is refused before the hub, for its
        // reason, not for a bad argument.
        for status in ["received", "made"] {
            let (code, refusal) = post(
                staff,
                "build.set_status",
                json!({"build": "b1", "line": line, "status": status,
                "source": {"from": "stock", "note": "Shelf B2."}}),
            );
            assert_eq!(code, 400, "{refusal:#}");
            assert!(
                refusal["summary"].as_str().unwrap().contains(
                    "Only a person named in the sourcing policy may mark a line received or made"
                ),
                "{refusal:#}"
            );
        }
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
    let listed_tools = responses[0]["result"]["tools"].as_array().unwrap();
    for tool in listed_tools {
        let name = tool["name"].as_str().unwrap();
        let metadata = &tool["outputSchema"]["properties"]["metadata"];
        let fields = metadata["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("missing metadata schema for {name}"));
        if STAFF_TOOLS.contains(&name) {
            assert_eq!(metadata["additionalProperties"], false, "{name}");
        }
        if matches!(
            name,
            "file.attach" | "cost.estimate" | "assumption.rest_on" | "interface.define"
        ) {
            assert_eq!(fields.len(), 2, "{name} only returns event fields");
        } else {
            assert!(
                fields.keys().any(|key| !key.starts_with("event_")),
                "{name} lacks output fields"
            );
        }
    }
    let schema_for = |name| {
        &listed_tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap()["outputSchema"]["properties"]["metadata"]["properties"]
    };
    for (name, response) in ["product.create", "assumption.list"]
        .into_iter()
        .zip(&responses[1..])
    {
        assert_eq!(response["result"]["isError"], false, "{response:#}");
        let value = response["result"]["structuredContent"]["metadata"]
            .as_object()
            .unwrap();
        for (key, value) in value {
            let field = &schema_for(name)[key];
            assert_eq!(
                field["type"],
                match value {
                    Value::String(_) => "string",
                    Value::Number(_) => "integer",
                    Value::Array(_) => "array",
                    _ => panic!("unexpected field {key}: {value}"),
                },
                "{name}.{key}"
            );
        }
    }
    assert_eq!(
        schema_for("assumption.list")["assumptions"]["items"]["properties"]["record"]["properties"]
            ["content"]["properties"]["assumed"]["type"],
        "string"
    );
    assert_eq!(
        schema_for("build.where_lot")["uses"]["items"]["properties"]["deliveries"]["items"]
            ["properties"]["quantity"]["type"],
        "string"
    );
    assert_eq!(
        schema_for("gate.check")["missing"]["items"]["properties"]["acceptable"]["type"],
        "boolean"
    );
    assert!(hub.state(&tenant("lightspeed")).unwrap().seq >= 1);

    let part = "source-part";
    as_person(
        &hub,
        "agent-1",
        Command::CreatePart {
            part: harness_core::PartId::parse(part).unwrap(),
            name: "Source part".to_owned(),
        },
    );
    let file = as_person(
        &hub,
        "agent-1",
        Command::AddArtifact {
            bytes: b"note".to_vec(),
            media_type: "text/plain".to_owned(),
            name: None,
        },
    );
    let sources = [
        json!({"from": "stated", "by": "agent-1", "text": "note"}),
        json!({"from": "artifact", "artifact": file["artifacts"][0], "start": 0, "end": 4, "excerpt": "note"}),
    ];
    for source in &sources {
        as_person(
            &hub,
            "agent-1",
            Command::AddRequirement {
                content: serde_json::from_value(json!({"part": part,
                "requirement": {"kind": "note", "text": "Keep flat"}, "source": source}))
                .unwrap(),
            },
        );
        as_person(
            &hub,
            "agent-1",
            Command::RaiseQuestion {
                content: serde_json::from_value(
                    json!({"part": part, "text": "How flat?", "source": source}),
                )
                .unwrap(),
            },
        );
    }
    let checks = [
        ("requirement.list", "requirements"),
        ("question.list", "questions"),
        ("design.context", "open_questions"),
    ];
    let requests: Vec<_> = checks
        .iter()
        .enumerate()
        .map(|(id, (name, _))| {
            rpc(
                id as u64 + 1,
                "tools/call",
                json!({"name": name, "arguments": {"part": part}}),
            )
        })
        .collect();
    for ((name, rows), response) in checks.into_iter().zip(mcp_session(&hub, &staff, &requests)) {
        assert_eq!(response["result"]["isError"], false, "{response:#}");
        let items = response["result"]["structuredContent"]["metadata"][rows]
            .as_array()
            .unwrap();
        assert_eq!(items.len(), 2, "{name}");
        let variants = &schema_for(name)[rows]["items"]["properties"]["source"]["oneOf"];
        for (index, expected) in sources.iter().enumerate() {
            let item = items
                .iter()
                .find(|row| row["source"]["from"] == expected["from"])
                .unwrap();
            assert_eq!(&item["source"], expected, "{name}");
            let variant = &variants[index];
            assert_eq!(
                variant["properties"]["from"]["const"], expected["from"],
                "{name}"
            );
            assert_eq!(variant["additionalProperties"], false, "{name}");
            let actual_fields: BTreeSet<_> = item["source"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            let required_fields: BTreeSet<_> = variant["required"]
                .as_array()
                .unwrap()
                .iter()
                .map(|field| field.as_str().unwrap())
                .collect();
            let allowed_fields: BTreeSet<_> = variant["properties"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(allowed_fields, actual_fields, "{name}");
            assert_eq!(required_fields, actual_fields, "{name}");
        }
    }
    let spoofed = call(
        &hub,
        &staff,
        "requirement.add",
        &json!({
            "part": part, "requirement": {"kind": "note", "text": "Spoofed"}, "source": sources[0],
        }),
    );
    assert!(matches!(spoofed, Err(CallError::InvalidArguments(_))));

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
fn design_submit_requires_a_base_and_rejects_a_stale_multi_output_save() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let identity = Identity::staff(tenant("lightspeed"), ActorId::parse("agent-1").unwrap());
    let submit = |arguments: &Value| call(&hub, &identity, "design.submit", arguments);
    let mut args = json!({
        "outputs": {"plate": "plate"},
        "exact_outputs": {"plate": STANDARD.encode(b"first geometry")},
    });
    assert!(
        matches!(submit(&args), Err(CallError::InvalidArguments(message))
        if message.contains("base_revisions"))
    );
    args["base_revisions"] = json!({"plate": "not-a-digest"});
    assert!(
        matches!(submit(&args), Err(CallError::InvalidArguments(message))
        if message.contains("base_revisions"))
    );
    args["base_revisions"] = json!({"plate": null});
    let first = submit(&args).unwrap();
    assert!(first.ok, "{first:#?}");
    let base = &first.metadata["outputs"]["plate"]["revision"];
    args["base_revisions"]["plate"] = base.clone();
    args["exact_outputs"]["plate"] = json!(STANDARD.encode(b"new geometry"));
    let second = submit(&args).unwrap();
    assert!(second.ok, "{second:#?}");
    let current = &second.metadata["outputs"]["plate"]["revision"];
    let before = hub.state(&tenant("lightspeed")).unwrap();

    args["outputs"]["lid"] = json!("lid");
    args["base_revisions"]["lid"] = Value::Null;
    args["exact_outputs"]["lid"] = json!(STANDARD.encode(b"never stored"));
    let refused = submit(&args).unwrap();
    assert!(!refused.ok, "{refused:#?}");
    assert_eq!(&refused.metadata["current_revision"], current);
    assert!(refused
        .summary
        .contains("stale base revision for output plate"));
    assert!(refused.summary.contains(current.as_str().unwrap()));
    assert!(refused
        .recovery_hint
        .unwrap()
        .contains("reconcile your edits"));
    assert_eq!(hub.state(&tenant("lightspeed")).unwrap(), before);
}

#[test]
fn every_staff_tool_refuses_missing_and_unknown_arguments_before_the_hub() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let identity = Identity::staff(tenant("lightspeed"), ActorId::parse("agent-1").unwrap());
    for name in STAFF_TOOLS {
        for arguments in [json!({}), json!({"bogus": 1})] {
            // A tool with no required arguments has nothing to be missing.
            if *name == "autonomy.show" && arguments == json!({}) {
                continue;
            }
            if *name == "design.changes" && arguments == json!({}) {
                let page = call(&hub, &identity, name, &arguments).unwrap();
                assert!(page.ok);
                assert_eq!(page.metadata["changes"], json!([]));
                continue;
            }
            if *name == "design.requests" && arguments == json!({}) {
                let listed = call(&hub, &identity, name, &arguments).unwrap();
                assert!(listed.ok);
                assert_eq!(listed.metadata["requests"], json!([]));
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

/// Every dotted hub command name in a result's guidance.
fn named_commands(result: &harness_core::ToolResult) -> Vec<String> {
    result
        .next_actions
        .iter()
        .chain(&result.recovery_hint)
        .flat_map(|text| {
            text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                .map(|word| word.trim_end_matches('.').to_owned())
                .filter(|word| word.contains('.') && Command::is_known_kind(word))
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn staff_guidance_names_only_tools_the_caller_can_use() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    declare_policy(&hub);
    let identity = Identity::staff(tenant("lightspeed"), ActorId::parse("agent-1").unwrap());
    let run = |name: &str, arguments: Value| {
        let result = call(&hub, &identity, name, &arguments).unwrap();
        assert!(result.ok, "{result:#?}");
        for named in named_commands(&result) {
            assert!(
                STAFF_TOOLS.contains(&named.as_str()),
                "{name}: guidance names {named}, which is not a staff tool: {result:#?}"
            );
        }
        result
    };
    run(
        "product.create",
        json!({"product": "stand", "name": "Stand"}),
    );
    run(
        "catalogue.add",
        json!({"item": "m5-screw", "content": {"name": "M5 screw", "class": "screw",
            "attributes": {"length": {"value": 16, "unit": "mm"}}}}),
    );
    // A longer screw: an alternate that waits for a named approver.
    let offer = run(
        "offer.record",
        json!({
            "offer": {"item": {"catalogue": "m5-screw"}, "supplier": "fastener-co",
                "url": "https://example.com/m5", "attributes": {"length": {"value": 20, "unit": "mm"}}},
            "capture_base64": STANDARD.encode(b"<html>M5 x 20</html>"),
            "media_type": "text/html"
        }),
    );
    assert_eq!(offer.metadata["standing"], "alternate_needs_approval");
    assert!(
        offer
            .next_actions
            .iter()
            .any(|text| text.contains("a command run outside the gateway")),
        "{offer:#?}"
    );
    let revision = run(
        "product.revise",
        json!({"product": "stand", "lines": [{"designator": "F1", "item": {"catalogue": "m5-screw"},
            "quantity": {"value": 4, "unit": "each"}, "route": "buy"}]}),
    )
    .metadata["product_revision"]
        .clone();
    run(
        "build.start",
        json!({"build": "b1", "revision": revision, "quantity": 1}),
    );
    run(
        "build.plan_assembly",
        json!({"revision": revision, "steps": [{"title": "Drive the screws", "tool": "by hand", "items": [{"catalogue": "m5-screw"}]}]}),
    );
}

#[test]
fn an_approver_identity_is_refused_by_the_gateway_on_every_call() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    declare_policy(&hub);
    let named = "named-person identities do not act through the gateway";
    let before = hub.state(&tenant("lightspeed")).unwrap().seq;
    // Over HTTP, with a staff token whose actor is an approver.
    with_server(&hub, |post, _| {
        for (tool, body) in [
            (
                "product.create",
                json!({"product": "stand", "name": "Stand"}),
            ),
            ("autonomy.show", json!({})),
        ] {
            let (status, refusal) = post("approver-token", tool, body);
            assert_eq!(
                (status, &refusal["ok"]),
                (200, &json!(false)),
                "{refusal:#}"
            );
            assert!(
                refusal["summary"].as_str().unwrap().contains(named),
                "{refusal:#}"
            );
        }
        // An agent's token on the same tenant still works.
        ok(post(
            "staff-token",
            "product.create",
            json!({"product": "stand", "name": "Stand"}),
        ));
    });
    // Over MCP, with `lsh serve-mcp --staff` run as the approver.
    let mario = Identity::staff(tenant("lightspeed"), ActorId::parse("mario").unwrap());
    let responses = mcp_session(
        &hub,
        &mario,
        &[rpc(
            1,
            "tools/call",
            json!({"name": "product.create", "arguments": {"product": "lamp", "name": "Lamp"}}),
        )],
    );
    assert_eq!(
        responses[0]["result"]["isError"], true,
        "{:#}",
        responses[0]
    );
    assert!(
        responses[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(named),
        "{:#}",
        responses[0]
    );
    // Only the agent's product was written.
    assert_eq!(hub.state(&tenant("lightspeed")).unwrap().seq, before + 1);
    // Checked per call: once mario is no longer an approver, he may call.
    as_person(
        &hub,
        "mario",
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({
                "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["priya"], "fx": {}
            }))
            .unwrap(),
        })),
    );
    let shown = call(&hub, &mario, "autonomy.show", &json!({})).unwrap();
    assert!(shown.ok, "{shown:#?}");
    let priya = Identity::staff(tenant("lightspeed"), ActorId::parse("priya").unwrap());
    let refused = call(&hub, &priya, "autonomy.show", &json!({})).unwrap();
    assert!(
        !refused.ok && refused.summary.contains(named),
        "{refused:#?}"
    );
}

#[test]
fn a_candidate_reports_the_spend_its_study_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    declare_policy(&hub);
    let identity = Identity::staff(tenant("lightspeed"), ActorId::parse("agent-1").unwrap());
    assert!(
        call(
            &hub,
            &identity,
            "product.create",
            &json!({"product": "stand", "name": "Stand"})
        )
        .unwrap()
        .ok
    );
    let open = |study: &str, budget: Value| {
        let opened = call(
            &hub,
            &identity,
            "study.open",
            &json!({"study": study, "content": {
                "product": "stand", "question": "Which hardware is cheapest?", "fixed": [],
                "measures": [{ "measure": "distinct_items", "better": "lower" }],
                "budget": budget
            }}),
        )
        .unwrap();
        assert!(opened.ok, "{opened:#?}");
    };
    open(
        "limited",
        json!({"max_candidates": 5, "wall_minutes": 60, "max_worker_seconds": 60, "max_model_cents": 100}),
    );
    open("open", json!({"max_candidates": 5, "wall_minutes": 60}));
    let revision = Digest::of(b"any revision").as_str().to_owned();
    for (left_out, given) in [
        ("worker_seconds", json!({"model_cents": 1})),
        ("model_cents", json!({"worker_seconds": 1})),
    ] {
        let mut arguments = json!({"study": "limited", "revision": revision});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(given.as_object().unwrap().clone());
        // The hub refuses it, as it does for the command line.
        let refused = call(&hub, &identity, "study.add_candidate", &arguments).unwrap();
        assert!(!refused.ok, "{refused:#?}");
        assert!(
            refused
                .summary
                .contains(&format!("{left_out} through the gateway"))
                && refused.summary.contains("budget"),
            "{refused:#?}"
        );
    }
    // Both given, or a study with no such budget: the call reaches the hub.
    for arguments in [
        json!({"study": "limited", "revision": revision, "worker_seconds": 1, "model_cents": 1}),
        json!({"study": "open", "revision": revision}),
    ] {
        let reached = call(&hub, &identity, "study.add_candidate", &arguments).unwrap();
        assert!(reached.summary.contains("not found"), "{reached:#?}");
    }
}

struct GatewaySolidCraftWorker {
    sandboxed: bool,
}

impl harness_core::design::DesignWorker for GatewaySolidCraftWorker {
    fn id(&self) -> harness_core::design::WorkerId {
        harness_core::design::WorkerId {
            name: "solidcraft-gateway-test".into(),
            version: "1".into(),
            sandboxed: self.sandboxed,
        }
    }

    fn rebuild(
        &self,
        input: &harness_core::design::RebuildInput<'_>,
    ) -> Result<std::collections::BTreeMap<String, Vec<u8>>, harness_core::Error> {
        let bytes = input
            .files
            .get(input.entry)
            .ok_or_else(|| harness_core::Error::invalid("entry", "missing entry"))?;
        let doc: Value = serde_json::from_slice(bytes)
            .map_err(|e| harness_core::Error::invalid("solidcraft", e.to_string()))?;
        let features = doc["features"]
            .as_array()
            .ok_or_else(|| harness_core::Error::invalid("solidcraft", "missing features"))?;
        let mut out = std::collections::BTreeMap::new();
        for feature in features {
            let names = feature["body_names"].as_array().unwrap();
            for name in names {
                let name = name.as_str().unwrap().replace(' ', "_");
                let size = ["length", "width", "height"]
                    .map(|key| feature[key].as_str().unwrap().parse::<f64>().unwrap());
                out.insert(name, serde_json::to_vec(&json!({ "size": size })).unwrap());
            }
        }
        Ok(out)
    }
}

struct GatewayStandInGeometry;

impl harness_core::geometry::GeometryWorker for GatewayStandInGeometry {
    fn name(&self) -> &str {
        "gateway-stand-in-geometry"
    }

    fn version(&self) -> &str {
        "1"
    }

    fn inspect(
        &self,
        input: &harness_core::geometry::GeometryInput<'_>,
    ) -> Result<harness_core::geometry::GeometryReport, harness_core::Error> {
        let doc: Value = serde_json::from_slice(input.bytes)
            .map_err(|e| harness_core::Error::invalid("geometry", e.to_string()))?;
        let arr = doc["size"].as_array().unwrap();
        let (x, y, z) = (
            arr[0].as_f64().unwrap(),
            arr[1].as_f64().unwrap(),
            arr[2].as_f64().unwrap(),
        );
        Ok(harness_core::geometry::GeometryReport {
            valid: true,
            method: "stand-in".into(),
            source_unit: harness_core::LengthUnit::Millimetre,
            measurements: Some(harness_core::geometry::Measurements {
                bbox_min_mm: [0.0, 0.0, 0.0],
                bbox_max_mm: [x, y, z],
                volume_mm3: x * y * z,
                area_mm2: 2.0 * (x * y + y * z + x * z),
            }),
            features: Vec::new(),
            thin_sections: Vec::new(),
            findings: Vec::new(),
        })
    }

    fn render(
        &self,
        _input: &harness_core::geometry::GeometryInput<'_>,
    ) -> Result<Vec<u8>, harness_core::Error> {
        Ok(b"<svg/>".to_vec())
    }
}

/// Gives the `shop` tenant one mill and a price book.
fn declare_design_shop(hub: &Hub) {
    let shop_staff = Context {
        tenant: tenant("shop"),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    };
    let profile: harness_core::shop::MachineProfile = serde_json::from_value(json!({
        "name": "haas-vf2",
        "travel_mm": [762.0, 406.0, 508.0],
        "tools": [{ "diameter_mm": 6.0, "reach_mm": 25.0 }],
        "materials": ["6061-T6"]
    }))
    .unwrap();
    assert!(
        hub.execute(
            &shop_staff,
            Command::DeclareMachineProfile { content: profile }
        )
        .ok
    );
    let price_book: harness_core::shop::PriceBook = serde_json::from_value(json!({
        "materials": {
            "6061-T6": {
                "density_kg_m3": 2700.0,
                "price_per_kg_cents": 1000,
                "removal_rate_mm3_min": 5000.0
            }
        },
        "machine_rate_cents_per_hour": { "haas-vf2": 6000 },
        "setup_cents": 2500,
        "per_hole_minutes": 0.25,
        "stock_allowance_mm_per_side": 1.0,
        "gst_basis_points": 1500,
        "validity_days": 14
    }))
    .unwrap();
    assert!(
        hub.execute(
            &shop_staff,
            Command::DeclarePriceBook {
                content: price_book
            }
        )
        .ok
    );
}

#[test]
fn design_edits_and_changes_are_tenant_scoped_over_rest_and_mcp() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path())
        .with_shop(tenant("shop"))
        .with_geometry(Box::new(GatewayStandInGeometry))
        .with_design_worker(Box::new(GatewaySolidCraftWorker { sandboxed: true }));

    declare_design_shop(&hub);

    let server = HttpServer::bind(
        "127.0.0.1:0",
        &hub,
        Credentials::from_json(CREDENTIALS).unwrap(),
    )
    .unwrap();
    let address = server.local_addr().unwrap();
    let done = AtomicBool::new(false);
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

        // 1. Submit a SolidCraft design over REST as staff.
        let doc_v1 = json!({
            "format": "solidcraft/1",
            "units": "mm",
            "features": [{ "type": "box", "body_names": ["Plate 2-A"], "length": "100", "width": "60", "height": "10" }]
        });
        let doc_v1_b64 = STANDARD.encode(serde_json::to_vec(&doc_v1).unwrap());
        let (status, submitted) = request(
            address,
            "/v1/tools/design.submit",
            Some("staff-token"),
            Some(&json!({
                "script_files": { "design.json": doc_v1_b64 },
                "entry": "design.json",
                "outputs": { "Plate_2-A": "plate" },
                "base_revisions": { "Plate_2-A": null },
                "materials": { "Plate_2-A": "6061-T6" }
            })),
        );
        assert_eq!(status, 200, "{submitted:#?}");
        assert!(submitted["ok"].as_bool().unwrap(), "{submitted:#?}");
        let rev1 = submitted["metadata"]["outputs"]["Plate_2-A"]["revision"]
            .as_str()
            .unwrap()
            .to_owned();

        // 2. Call design.context over REST as staff.
        let (status, ctx) = request(
            address,
            "/v1/tools/design.context",
            Some("staff-token"),
            Some(&json!({ "part": "plate" })),
        );
        assert_eq!(status, 200, "{ctx:#?}");
        assert!(ctx["ok"].as_bool().unwrap(), "{ctx:#?}");
        assert_eq!(ctx["metadata"]["current_revision"], rev1);
        assert_eq!(ctx["metadata"]["design_json"]["format"], "solidcraft/1");
        assert_eq!(ctx["metadata"]["body_names"], json!(["Plate 2-A"]));
        assert_eq!(ctx["metadata"]["output_name"], "Plate_2-A");

        // 3. Call design.preflight over REST as staff passing SolidCraft JSON object directly as `source`.
        let doc_v2_edit = json!({
            "format": "solidcraft/1",
            "units": "mm",
            "features": [{ "type": "box", "body_names": ["Plate 2-A"], "length": "125", "width": "60", "height": "10" }]
        });
        let (status, pf) = request(
            address,
            "/v1/tools/design.preflight",
            Some("staff-token"),
            Some(&json!({
                "source": doc_v2_edit,
                "base": rev1,
                "quantity": 3
            })),
        );
        assert_eq!(status, 200, "{pf:#?}");
        assert!(pf["ok"].as_bool().unwrap(), "{pf:#?}");
        assert_eq!(pf["metadata"]["committed"], false);
        assert_eq!(pf["metadata"]["passed"], true);
        assert!(
            pf["metadata"]["estimates"]["standard"]["price"]["total"]["ex_gst_cents"]
                .as_i64()
                .unwrap()
                > 0
        );

        // Verify design.context still reports rev1 (preflight wrote zero revisions).
        let (status, ctx_after) = request(
            address,
            "/v1/tools/design.context",
            Some("staff-token"),
            Some(&json!({ "part": "plate" })),
        );
        assert_eq!(status, 200);
        assert_eq!(ctx_after["metadata"]["current_revision"], rev1);

        declare_policy(&hub);
        let (status, proposed) = request(
            address,
            "/v1/tools/design.propose",
            Some("staff-token"),
            Some(&json!({
                "part": "plate", "source": doc_v2_edit, "base": rev1, "rationale": "Room for fastener",
                "predictions": {"Plate_2-A": {"bbox_mm": ["125", "60", "10"]}}
            })),
        );
        assert_eq!(status, 200, "{proposed:#?}");
        assert_eq!(proposed["ok"], true);
        assert_eq!(proposed["metadata"]["current_revision"], rev1);
        assert_eq!(proposed["metadata"]["primary_output"], "Plate_2-A");
        assert!(proposed["metadata"]["outputs"]["Plate_2-A"].is_object());
        let proposal = &proposed["metadata"]["proposal"];
        for token in ["staff-token", "approver-token", "buyer-token"] {
            let (status, adopt) = request(
                address,
                "/v1/tools/design.adopt",
                Some(token),
                Some(&json!({"proposal": proposal})),
            );
            assert_eq!(status, 404, "{adopt:#?}");
            assert_eq!(adopt["ok"], false, "{adopt:#?}");
            assert_eq!(adopt["summary"], "Unknown tool.", "{adopt:#?}");

            let (status, listed) = request(
                address,
                "/mcp",
                Some(token),
                Some(&rpc(1, "tools/list", json!({}))),
            );
            assert_eq!(status, 200, "{listed:#?}");
            let tools = listed["result"]["tools"].as_array().unwrap();
            assert!(tools.iter().any(|tool| tool["name"] == "design.propose"));
            assert!(tools.iter().all(|tool| tool["name"] != "design.adopt"));

            let (status, called) = request(
                address,
                "/mcp",
                Some(token),
                Some(&rpc(
                    2,
                    "tools/call",
                    json!({"name": "design.adopt", "arguments": {"proposal": proposal}}),
                )),
            );
            assert_eq!(status, 200, "{called:#?}");
            assert_eq!(called["error"]["code"], -32602, "{called:#?}");
            assert_eq!(called["error"]["message"], "Unknown tool", "{called:#?}");
        }
        let call_design = |name, arguments| {
            let (status, result) = request(
                address,
                "/mcp",
                Some("staff-token"),
                Some(&json!({
                    "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                    "params": {"name": name, "arguments": arguments}
                })),
            );
            assert_eq!(status, 200, "{result:#?}");
            result["result"]["structuredContent"].clone()
        };
        let proposal_context = call_design(
            "design.context",
            json!({"part": "plate", "revision": proposal}),
        );
        assert_eq!(proposal_context["ok"], true, "{proposal_context:#?}");
        assert_eq!(
            proposal_context["metadata"]["body_names"],
            json!(["Plate 2-A"])
        );
        assert_eq!(proposal_context["metadata"]["output_name"], "Plate_2-A");
        let declined = call_design(
            "design.decline",
            json!({"proposal": proposal, "reason": "Keep original"}),
        );
        assert_eq!(declined["ok"], true, "{declined:#?}");
        let declined_context = call_design(
            "design.context",
            json!({"part": "plate", "revision": proposal}),
        );
        let feed = call_design("design.changes", json!({"part": "plate", "after_seq": 0}));
        assert_eq!(
            call_design("design.changes", json!({"part": "plate"})),
            feed
        );
        let kinds = feed["metadata"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|change| change["kind"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(kinds, ["revision", "proposal", "decline"]);
        let cursor = &feed["metadata"]["next_cursor"];
        assert!(cursor.is_string());
        let resumed = call_design("design.changes", json!({"part": "plate", "cursor": cursor}));
        assert_eq!(resumed["ok"], true, "{resumed:#}");
        assert_eq!(resumed["metadata"]["changes"], json!([]));
        let unfiltered = call_design("design.changes", json!({"cursor": cursor}));
        assert_eq!(unfiltered["ok"], false, "{unfiltered:#}");
        assert!(unfiltered["summary"]
            .as_str()
            .unwrap()
            .contains("part filter"));

        let (status, filed) = request(
            address,
            "/v1/tools/design.request",
            Some("staff-token"),
            Some(&json!({
                "part": "plate", "revision": rev1, "goal": "Give the fastener clearance",
                "target": {"kind": "face", "entity_id": "face-3", "point_mm": [20, 40, 10]}
            })),
        );
        assert_eq!(status, 200, "{filed:#?}");
        assert_eq!(filed["ok"], true, "{filed:#?}");
        let request_id = &filed["metadata"]["request_id"];
        let open_requests = call_design(
            "design.requests",
            json!({"part": "plate", "status": "open"}),
        );
        let record = &open_requests["metadata"]["requests"][0];
        assert_eq!(&record["id"], request_id);
        assert_eq!(record["target"]["entity_id"], "face-3");
        let context = call_design("design.context", json!({"part": "plate"}));
        assert_eq!(&context["metadata"]["design_requests"][0], record);
        let closed = call_design(
            "design.resolve_request",
            json!({
                "request_id": request_id, "status": "dismissed", "note": "No longer needed"
            }),
        );
        assert_eq!(closed["ok"], true, "{closed:#?}");
        let listed = call_design(
            "design.requests",
            json!({"part": "plate", "status": "open"}),
        );
        assert_eq!(listed["metadata"]["requests"], json!([]));
        let request_feed = call_design("design.changes", json!({"part": "plate", "after_seq": 0}));
        let request_changes = request_feed["metadata"]["changes"].as_array().unwrap();
        assert_eq!(
            request_changes[3]["event"]["type"],
            "design_request_created"
        );
        assert_eq!(request_changes[4]["event"]["type"], "design_request_closed");

        // 4. Verify MCP tools/list, tools/call, and fix_dfm_blockers prompt over Streamable HTTP /mcp.
        let (status, mcp_list) = request(
            address,
            "/mcp",
            Some("staff-token"),
            Some(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} })),
        );
        assert_eq!(status, 200);
        let mcp_tools = mcp_list["result"]["tools"].as_array().unwrap();
        let output_schema =
            |name| &mcp_tools.iter().find(|tool| tool["name"] == name).unwrap()["outputSchema"];
        let schema_fields = |name| &output_schema(name)["properties"]["metadata"]["properties"];
        let context_validator =
            jsonschema::draft202012::new(output_schema("design.context")).unwrap();
        for result in [&proposal_context, &declined_context] {
            assert!(result["metadata"]["proposal"]["verification"].is_object());
            let errors: Vec<_> = context_validator.iter_errors(result).collect();
            assert!(errors.is_empty(), "{errors:#?}");
        }
        for (name, result) in [
            ("design.request", &filed),
            ("design.requests", &open_requests),
            ("design.requests", &listed),
            ("design.context", &context),
            ("design.resolve_request", &closed),
            ("design.changes", &request_feed),
        ] {
            let validator = jsonschema::draft202012::new(output_schema(name)).unwrap();
            let errors: Vec<_> = validator.iter_errors(result).collect();
            assert!(errors.is_empty(), "{name}: {errors:#?}");
        }
        assert_eq!(
            schema_fields("design.propose")["primary_output"]["pattern"],
            "^[A-Za-z0-9_-]{1,64}$"
        );
        assert_eq!(
            schema_fields("design.context")["body_names"]["items"],
            json!({"type": "string"})
        );
        for (name, result) in [
            ("design.propose", &proposed),
            ("design.decline", &declined),
            ("design.changes", &feed),
        ] {
            let fields = schema_fields(name);
            for field in result["metadata"].as_object().unwrap().keys() {
                assert!(!fields[field].is_null(), "{name}.{field}");
            }
        }
        let event_fields = &schema_fields("design.changes")["changes"]["items"]["properties"];
        for change in feed["metadata"]["changes"].as_array().unwrap() {
            assert!(event_fields["kind"]["enum"]
                .as_array()
                .unwrap()
                .contains(&change["kind"]));
            assert!(event_fields["event"]["properties"]["type"]["enum"]
                .as_array()
                .unwrap()
                .contains(&change["event"]["type"]));
        }
        for tool_name in [
            "design.context",
            "design.preflight",
            "design.changes",
            "design.requests",
        ] {
            let tool = mcp_tools
                .iter()
                .find(|t| t["name"] == tool_name)
                .unwrap_or_else(|| panic!("missing {tool_name} in staff MCP tools/list"));
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
        }

        let (status, mcp_call) = request(
            address,
            "/mcp",
            Some("staff-token"),
            Some(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "design.preflight",
                    "arguments": { "source": doc_v2_edit, "base": rev1 }
                }
            })),
        );
        assert_eq!(status, 200, "{mcp_call:#?}");
        assert_eq!(mcp_call["result"]["structuredContent"]["ok"], true);
        assert_eq!(
            mcp_call["result"]["structuredContent"]["metadata"]["committed"],
            false
        );

        let (status, mcp_prompt) = request(
            address,
            "/mcp",
            Some("staff-token"),
            Some(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "prompts/get",
                "params": { "name": "fix_dfm_blockers", "arguments": { "revision": rev1, "part": "plate" } }
            })),
        );
        assert_eq!(status, 200, "{mcp_prompt:#?}");
        let prompt_text = mcp_prompt["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(prompt_text.contains("SolidCraft"), "{prompt_text}");
        assert!(prompt_text.contains("feature history"), "{prompt_text}");
        assert!(prompt_text.contains("design.context"), "{prompt_text}");
        assert!(prompt_text.contains("design.preflight"), "{prompt_text}");
        assert!(prompt_text.contains("design.submit"), "{prompt_text}");

        // 5. Customer discovery and tenant scoping.
        let (status, cust_tools) = request(address, "/v1/tools", Some("buyer-token"), None);
        assert_eq!(status, 200);
        let cust_names: Vec<&str> = cust_tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        let customer_design_tools = [
            "design.context",
            "design.preflight",
            "design.propose",
            "design.changes",
        ];
        for tool_name in customer_design_tools {
            assert!(cust_names.contains(&tool_name));
        }
        let customer_call = |name, args| {
            request(
                address,
                &format!("/v1/tools/{name}"),
                Some("buyer-token"),
                Some(&args),
            )
        };
        let buyer_doc = json!({"format": "solidcraft/1", "features": [{
            "type": "box", "body_names": ["Plate 2-A"], "length": "80", "width": "60", "height": "10"
        }]});
        let buyer = ok(request(
            address,
            "/v1/tools/design.submit",
            Some("buyer-staff"),
            Some(&json!({
                "script_files": {"design.json": STANDARD.encode(buyer_doc.to_string())},
                "entry": "design.json", "outputs": {"Plate_2-A": "plate"},
                "base_revisions": {"Plate_2-A": null}, "materials": {"Plate_2-A": "6061-T6"},
            })),
        ));
        let buyer_base = &buyer["metadata"]["outputs"]["Plate_2-A"]["revision"];
        assert_ne!(buyer_base, &rev1);
        let buyer_context = ok(customer_call("design.context", json!({"part": "plate"})));
        assert_eq!(&buyer_context["metadata"]["current_revision"], buyer_base);
        let preflight = ok(customer_call(
            "design.preflight",
            json!({"source": buyer_doc, "base": buyer_base}),
        ));
        assert_eq!(preflight["metadata"]["committed"], false);
        assert!(
            preflight["next_actions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|action| {
                    action.as_str().is_some_and(|action| {
                        action.contains("parameter overrides directly in the SolidCraft source")
                            && action.contains("rerun design.preflight without overrides")
                            && action.contains("call design.propose with that source")
                    })
                }),
            "{preflight:#}"
        );
        for (name, args) in [
            ("design.context", json!({"part": "plate", "revision": rev1})),
            (
                "design.preflight",
                json!({"source": buyer_doc, "base": rev1}),
            ),
            (
                "design.propose",
                json!({"part": "plate", "source": buyer_doc, "base": rev1, "rationale": "test"}),
            ),
        ] {
            let (status, response) = customer_call(name, args);
            assert_eq!(status, 200, "{response:#}");
            assert_eq!(response["ok"], false, "{name}: {response:#}");
            assert!(
                response["metadata"]["design_json"].is_null(),
                "{response:#}"
            );
        }
        let buyer_identity = Identity::new(tenant("buyer"), ActorId::parse("agent").unwrap());
        let responses = mcp_session(
            &hub,
            &buyer_identity,
            &[
                rpc(1, "tools/list", json!({})),
                rpc(
                    2,
                    "tools/call",
                    json!({"name": "design.propose", "arguments": {
                        "part": "plate", "source": buyer_doc, "base": buyer_base, "rationale": "For review"
                    }}),
                ),
                rpc(
                    3,
                    "tools/call",
                    json!({"name": "design.changes", "arguments": {"after_seq": 0}}),
                ),
                rpc(
                    4,
                    "tools/call",
                    json!({"name": "design.adopt", "arguments": {"proposal": proposal}}),
                ),
            ],
        );
        let customer_mcp = &responses[0]["result"]["tools"];
        let buyer_proposal = &responses[1]["result"]["structuredContent"];
        let buyer_feed = &responses[2]["result"]["structuredContent"];
        assert_eq!(buyer_proposal["ok"], true, "{responses:#?}");
        assert_eq!(&buyer_proposal["metadata"]["current_revision"], buyer_base);
        assert!(responses[3]["error"].is_object(), "{responses:#?}");
        assert_eq!(buyer_feed["ok"], true, "{responses:#?}");
        let changes = buyer_feed["metadata"]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 2, "{changes:#?}");
        assert!(changes.iter().all(|change| change["tenant"] == "buyer"));
        assert!(!buyer_feed.to_string().contains(&rev1));
        for (name, result) in customer_design_tools.into_iter().zip([
            &buyer_context,
            &preflight,
            buyer_proposal,
            buyer_feed,
        ]) {
            let tool = customer_mcp
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            let schema = jsonschema::draft202012::new(&tool["outputSchema"]).unwrap();
            let errors: Vec<_> = schema.iter_errors(result).collect();
            assert!(errors.is_empty(), "{name}: {errors:#?}");
        }
        for tool_name in ["design.adopt", "design.decline", "design.submit"] {
            assert!(!cust_names.contains(&tool_name));
            let (status, _) = request(
                address,
                &format!("/v1/tools/{tool_name}"),
                Some("buyer-token"),
                Some(&json!({"proposal": buyer_proposal["metadata"]["proposal"]})),
            );
            assert_eq!(status, 404, "customer must not reach {tool_name}");
        }

        let (status, openapi) = request(address, "/v1/openapi.json", None, None);
        assert_eq!(status, 200);
        let paths = openapi["paths"].as_object().unwrap();
        for tool_name in customer_design_tools {
            assert_eq!(
                paths[&format!("/v1/tools/{tool_name}")]["post"]["responses"]["200"]["content"]
                    ["application/json"]["schema"],
                *output_schema(tool_name)
            );
        }
        for tool_name in [
            "design.adopt",
            "design.decline",
            "design.submit",
            "design.request",
            "design.requests",
            "design.resolve_request",
        ] {
            assert!(!paths.contains_key(&format!("/v1/tools/{tool_name}")));
        }

        done.store(true, Ordering::Relaxed);
    });
}

/// A second engine. Its script is one line, `<output> <x> <y> <z>`, not JSON.
struct GatewayScriptWorker {
    sandboxed: bool,
}

impl harness_core::design::DesignWorker for GatewayScriptWorker {
    fn id(&self) -> harness_core::design::WorkerId {
        harness_core::design::WorkerId {
            name: "build123d".into(),
            version: "1".into(),
            sandboxed: self.sandboxed,
        }
    }

    fn rebuild(
        &self,
        input: &harness_core::design::RebuildInput<'_>,
    ) -> Result<std::collections::BTreeMap<String, Vec<u8>>, harness_core::Error> {
        assert_eq!(input.entry, "main.py", "a script defaults to main.py");
        let text = String::from_utf8(input.files[input.entry].clone()).unwrap();
        let words: Vec<&str> = text.split_whitespace().collect();
        let size: Vec<f64> = words[1..]
            .iter()
            .map(|word| word.parse().unwrap())
            .collect();
        Ok(std::collections::BTreeMap::from([(
            words[0].to_owned(),
            serde_json::to_vec(&json!({ "size": size })).unwrap(),
        )]))
    }
}

/// A hub with both engines, and a saved SolidCraft plate for `lightspeed`.
fn two_engines(root: &std::path::Path, script_sandboxed: bool) -> (Hub, Identity, String) {
    let hub = Hub::open(root)
        .with_shop(tenant("shop"))
        .with_geometry(Box::new(GatewayStandInGeometry))
        .with_design_worker(Box::new(GatewaySolidCraftWorker { sandboxed: true }))
        .with_design_worker(Box::new(GatewayScriptWorker {
            sandboxed: script_sandboxed,
        }));
    declare_design_shop(&hub);
    let staff = Identity::staff(tenant("lightspeed"), ActorId::parse("agent").unwrap());
    let saved = call(
        &hub,
        &staff,
        "design.submit",
        &json!({
            "script_files": {"design.json": STANDARD.encode(solidcraft_plate("100").to_string())},
            "entry": "design.json", "outputs": {"Plate": "plate"},
            "base_revisions": {"Plate": null}, "materials": {"Plate": "6061-T6"}
        }),
    )
    .unwrap();
    assert!(saved.ok, "{saved:#?}");
    let base = saved.metadata["outputs"]["Plate"]["revision"]
        .as_str()
        .unwrap()
        .to_owned();
    (hub, staff, base)
}

fn solidcraft_plate(length: &str) -> Value {
    json!({"format": "solidcraft/1", "features": [{
        "body_names": ["Plate"], "length": length, "width": "60", "height": "10"
    }]})
}

#[test]
fn an_agent_picks_the_design_engine_and_both_reach_the_same_proposal_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, staff, base) = two_engines(dir.path(), true);
    let run = |name: &str, args: Value| {
        let result = call(&hub, &staff, name, &args).unwrap();
        assert!(result.ok, "{name}: {result:#?}");
        result
    };

    // The context names the engines, the default first, and the one in use.
    let context = run("design.context", json!({"part": "plate"}));
    let engines = context.metadata["design_engines"].as_array().unwrap();
    assert_eq!(engines[0]["name"], "solidcraft-gateway-test");
    assert_eq!(engines[1]["name"], "build123d");
    let source = &context.metadata["design_source"];
    assert_eq!(source["engine"], "solidcraft-gateway-test");
    assert_eq!(source["files"], json!({}));

    // With no engine named, an edit stays on the default and keeps its history.
    let kept = run(
        "design.propose",
        json!({"part": "plate", "base": base, "source": solidcraft_plate("110"), "rationale": "Longer"}),
    );
    assert_eq!(kept.metadata["worker"]["name"], "solidcraft-gateway-test");
    assert_eq!(kept.metadata["replaces_feature_history"], false);

    // The named engine rebuilds a script, and the lost history is a finding.
    let script = json!({"base": base, "engine": "build123d", "source": "Plate 120 60 10"});
    let checked = run("design.preflight", script.clone());
    assert_eq!(checked.metadata["worker"]["name"], "build123d");
    assert_eq!(checked.metadata["replaces_feature_history"], true);
    assert!(checked
        .findings
        .iter()
        .any(|finding| finding.contains("feature history is not carried over")));
    let mut script = script;
    script["part"] = json!("plate");
    script["rationale"] = json!("Computed pattern");
    let proposed = run("design.propose", script);
    let proposal = proposed.metadata["proposal"].as_str().unwrap().to_owned();
    let state = hub.state(&tenant("lightspeed")).unwrap();
    assert_eq!(state.design_proposals.len(), 2);
    assert_eq!(
        state.parts[&harness_core::PartId::parse("plate").unwrap()]
            .revisions
            .last()
            .unwrap()
            .as_str(),
        base
    );

    // Once adopted, the script and its engine can be read back and edited.
    declare_policy(&hub);
    let adopted = hub.execute(
        &Context {
            tenant: tenant("lightspeed"),
            actor: ActorId::parse("mario").unwrap(),
            role: Role::Staff,
            run: None,
        },
        Command::Product(harness_core::product::ProductCommand::Design(
            harness_core::design::DesignCommand::Adopt {
                proposal: harness_core::Digest::parse(&proposal).unwrap(),
            },
        )),
    );
    assert!(adopted.ok, "{adopted:#?}");
    let context = run("design.context", json!({"part": "plate"}));
    assert_eq!(context.metadata["current_revision"], proposal);
    assert_eq!(context.metadata["design_json"], Value::Null);
    let source = &context.metadata["design_source"];
    assert_eq!(source["engine"], "build123d");
    assert_eq!(source["files"], json!({"main.py": "Plate 120 60 10"}));
    let again = run(
        "design.preflight",
        json!({"base": proposal, "engine": "build123d", "source": {"files": {"main.py": "Plate 130 60 10"}}}),
    );
    assert_eq!(again.metadata["replaces_feature_history"], false);
}

#[test]
fn a_saved_script_keeps_its_engine_values_and_files_visible() {
    let dir = tempfile::tempdir().unwrap();
    // Saved when build123d was the only engine, and so the default.
    let first = Hub::open(dir.path())
        .with_shop(tenant("shop"))
        .with_geometry(Box::new(GatewayStandInGeometry))
        .with_design_worker(Box::new(GatewayScriptWorker { sandboxed: true }));
    declare_design_shop(&first);
    let staff = Identity::staff(tenant("lightspeed"), ActorId::parse("agent").unwrap());
    let saved = call(
        &first,
        &staff,
        "design.submit",
        &json!({
            "script_files": {
                "main.py": STANDARD.encode("Gear 30 30 5"), "table.bin": STANDARD.encode([0xff, 0xfe])
            },
            "entry": "main.py", "outputs": {"Gear": "gear"}, "base_revisions": {"Gear": null},
            "materials": {"Gear": "6061-T6"}, "parameters": {"wall": {"value": "3", "unit": "mm"}}
        }),
    )
    .unwrap();
    assert!(saved.ok, "{saved:#?}");
    let hub = Hub::open(dir.path())
        .with_shop(tenant("shop"))
        .with_geometry(Box::new(GatewayStandInGeometry))
        .with_design_worker(Box::new(GatewaySolidCraftWorker { sandboxed: true }))
        .with_design_worker(Box::new(GatewayScriptWorker { sandboxed: true }));
    let context = call(&hub, &staff, "design.context", &json!({"part": "gear"})).unwrap();
    let source = &context.metadata["design_source"];
    assert_eq!(source["engine"], "build123d");
    assert_eq!(source["files"], json!({"main.py": "Gear 30 30 5"}));
    assert_eq!(source["omitted_files"], json!(["table.bin"]));

    let base = &saved.metadata["outputs"]["Gear"]["revision"];
    let mut edit = json!({"base": base, "engine": "build123d", "source": "Gear 31 30 5"});
    let values = "parameter values (wall = 3 mm)";
    let warns = |result: &harness_core::ToolResult| {
        result.findings.iter().any(|text| text.contains(values))
    };
    assert!(warns(
        &call(&hub, &staff, "design.preflight", &edit).unwrap()
    ));
    edit["parameters"] = json!({"wall": {"value": "3", "unit": "mm"}});
    assert!(!warns(
        &call(&hub, &staff, "design.preflight", &edit).unwrap()
    ));
}

#[test]
fn a_submission_is_rebuilt_by_the_engine_that_first_built_it() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, staff, _) = two_engines(dir.path(), true);
    let submitted = call(
        &hub,
        &staff,
        "design.submit",
        &json!({
            "script_files": {"main.py": STANDARD.encode("Gear 30 30 5")}, "entry": "main.py",
            "engine": "build123d", "outputs": {"Gear": "gear"}, "base_revisions": {"Gear": null}
        }),
    )
    .unwrap();
    assert!(submitted.ok, "{submitted:#?}");
    let submission = json!({"submission": submitted.metadata["submission"]});
    let rebuilt = call(&hub, &staff, "design.rebuild", &submission).unwrap();
    assert_eq!(rebuilt.metadata["passed"], true, "{rebuilt:#?}");
    assert_eq!(rebuilt.metadata["worker"]["name"], "build123d");

    // A hub without that engine says so; it does not try the source on another.
    let other = Hub::open(dir.path())
        .with_design_worker(Box::new(GatewaySolidCraftWorker { sandboxed: true }));
    let refused = call(&other, &staff, "design.rebuild", &submission).unwrap();
    assert!(!refused.ok);
    assert!(
        refused.summary.contains("\"build123d\" is not configured"),
        "{refused:#?}"
    );
}

#[test]
fn an_engine_is_refused_when_unknown_unsandboxed_or_not_open_to_the_caller() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, staff, base) = two_engines(dir.path(), false);
    let seq = hub.state(&tenant("lightspeed")).unwrap().seq;
    let preflight = |who: &Identity, engine: &str| {
        let args = json!({"base": base, "engine": engine, "source": "Plate 120 60 10"});
        call(&hub, who, "design.preflight", &args).unwrap()
    };
    let unknown = preflight(&staff, "openscad");
    assert!(
        unknown
            .summary
            .contains("which has solidcraft-gateway-test, build123d"),
        "{unknown:#?}"
    );
    // The default's sandbox does not cover the engine that would run.
    let open = preflight(&staff, "build123d");
    assert!(
        open.summary
            .contains("requires a configured sandboxed design worker"),
        "{open:#?}"
    );
    let kept = call(
        &hub,
        &staff,
        "design.preflight",
        &json!({"base": base, "source": solidcraft_plate("110")}),
    )
    .unwrap();
    assert!(kept.ok, "{kept:#?}");

    // A customer's agent gets the default engine only, sandboxed or not.
    let sandboxed = tempfile::tempdir().unwrap();
    let (hub, _, base) = two_engines(sandboxed.path(), true);
    let customer = Identity::new(tenant("lightspeed"), ActorId::parse("buyer").unwrap());
    let args = json!({"base": base, "engine": "build123d", "source": "Plate 120 60 10"});
    let refused = call(&hub, &customer, "design.preflight", &args).unwrap();
    assert!(!refused.ok);
    assert!(
        refused.summary.contains("only this hub's default engine"),
        "{refused:#?}"
    );
    let context = call(&hub, &customer, "design.context", &json!({"part": "plate"})).unwrap();
    assert_eq!(
        context.metadata["design_engines"].as_array().unwrap().len(),
        1
    );
    assert_eq!(hub.state(&tenant("lightspeed")).unwrap().seq, seq);
}

#[test]
fn a_customer_cannot_run_a_worker_declared_without_a_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path())
        .with_design_worker(Box::new(GatewaySolidCraftWorker { sandboxed: false }));
    let buyer = Identity::new(tenant("buyer"), ActorId::parse("agent").unwrap());
    let base = harness_core::Digest::of(b"base");
    let source = json!({"format": "solidcraft/1"});
    for (name, args) in [
        ("design.preflight", json!({"source": source, "base": base})),
        (
            "design.propose",
            json!({"part": "plate", "source": source, "base": base, "rationale": "test"}),
        ),
    ] {
        let refused = call(&hub, &buyer, name, &args).unwrap();
        assert!(!refused.ok);
        assert!(
            refused
                .summary
                .contains("requires a configured sandboxed design worker"),
            "{refused:#?}"
        );
    }
    assert_eq!(hub.state(&tenant("buyer")).unwrap().seq, 0);
}

#[test]
fn a_staff_gateway_caller_cannot_rebuild_without_a_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path())
        .with_design_worker(Box::new(GatewaySolidCraftWorker { sandboxed: false }));
    let staff = Identity::staff(tenant("buyer"), ActorId::parse("agent").unwrap());
    let refused = call(
        &hub,
        &staff,
        "design.rebuild",
        &json!({"submission": harness_core::Digest::of(b"submission")}),
    )
    .unwrap();
    assert!(!refused.ok);
    assert!(
        refused
            .summary
            .contains("requires a configured sandboxed design worker"),
        "{refused:#?}"
    );
    assert_eq!(hub.state(&tenant("buyer")).unwrap().seq, 0);
}

#[test]
fn gateway_tool_input_schemas_do_not_use_top_level_combinators() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let staff = Identity::staff(tenant("buyer"), ActorId::parse("agent").unwrap());
    let responses = mcp_session(&hub, &staff, &[rpc(1, "tools/list", json!({}))]);
    for tool in responses[0]["result"]["tools"].as_array().unwrap() {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{}", tool["name"]);
        for keyword in ["oneOf", "anyOf", "allOf"] {
            assert!(schema.get(keyword).is_none(), "{}: {keyword}", tool["name"]);
        }
    }
}

#[test]
fn design_changes_rejects_conflicting_pagination_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let buyer = Identity::new(tenant("buyer"), ActorId::parse("agent").unwrap());
    let first = call(&hub, &buyer, "design.changes", &json!({})).unwrap();
    assert!(first.ok);
    assert!(matches!(
        call(&hub, &buyer, "design.changes", &json!({
            "after_seq": 0,
            "cursor": first.metadata["next_cursor"]
        })),
        Err(CallError::InvalidArguments(message)) if message == "Do not send both after_seq and cursor."
    ));
}

#[test]
fn design_changes_schema_accepts_assumptions_and_product_line_designators() {
    use harness_core::event::EventKind;

    let id = Digest::of(b"record");
    let product_event = |record| json!({"type": "product", "record": record});
    let assumption_event =
        |record| product_event(json!({"kind": "verification", "record": record}));
    let events = [
        (
            "design_request",
            assumption_event(json!({
                "verification": "assumption_recorded", "assumption": id,
                "content": {"product": "lamp", "question": "What finish?", "assumed": "Plain"}
            })),
        ),
        (
            "design_request",
            assumption_event(json!({
                "verification": "assumption_rested_on", "assumption": id, "revision": id
            })),
        ),
        (
            "design_request_resolved",
            assumption_event(json!({
                "verification": "assumption_answered", "assumption": id, "confirmed": true, "answer": null
            })),
        ),
        (
            "design_request",
            product_event(json!({
                "kind": "revision_created", "revision": id,
                "content": {"product": "lamp", "parent": null, "lines": [
                {"designator": "P1.2", "item": {"part_revision": id},
                 "quantity": {"value": "1", "unit": "each"}, "route": "make"}
                ]}
            })),
        ),
    ];
    let changes: Vec<_> = events.into_iter().enumerate().map(|(i, (kind, event))| {
        let event: EventKind = serde_json::from_value(event).unwrap();
        json!({"seq": i + 1, "at_ms": 0, "tenant": "buyer", "actor": "agent", "kind": kind, "event": event})
    }).collect();
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let buyer = Identity::new(tenant("buyer"), ActorId::parse("agent").unwrap());
    let responses = mcp_session(&hub, &buyer, &[rpc(1, "tools/list", json!({}))]);
    let tool = responses[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "design.changes")
        .unwrap();
    let schema = jsonschema::draft202012::new(&tool["outputSchema"]).unwrap();
    let mut page = json!({"ok": true, "summary": "Read design changes.",
        "artifacts": [], "findings": [], "next_actions": [], "recovery_hint": null,
        "metadata": {"next_seq": 4, "has_more": false, "changes": changes}
    });
    let errors: Vec<_> = schema.iter_errors(&page).collect();
    assert!(errors.is_empty(), "{errors:#?}");
    page["metadata"]["changes"][3]["event"]["record"]["content"]["lines"][0]["designator"] =
        json!("invalid/line");
    assert!(!schema.is_valid(&page));
}
