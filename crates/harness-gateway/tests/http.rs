#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::thread;
use std::time::Duration;

use harness_core::Hub;
use harness_gateway::http::{Credentials, HttpServer};
use serde_json::{json, Value};

fn request(
    address: SocketAddr,
    route: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let mut client = TcpStream::connect_timeout(&address, Duration::from_secs(5)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let method = if body.is_some() { "POST" } else { "GET" };
    let bearer = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let body = body.map(|body| body.to_string()).unwrap_or_default();
    write!(client, "{method} {route} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n{bearer}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap())
}

#[test]
fn bearer_identities_scope_every_tool_call_to_its_own_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::open(dir.path());
    let credentials = Credentials::from_json(
        br#"{
        "first-token": {"tenant": "first", "actor": "alice"},
        "second-token": {"tenant": "second", "actor": "bob"}
    }"#,
    )
    .unwrap();
    let server = HttpServer::bind("127.0.0.1:0", &hub, credentials).unwrap();
    let address = server.local_addr().unwrap();
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            for _ in 0..14 {
                assert!(server.serve_next(Duration::from_secs(5)).unwrap());
            }
        });
        for token in [None, Some("not-a-token")] {
            let (status, refusal) = request(address, "/v1/tools", token, None);
            assert_eq!(status, 401);
            assert_eq!(refusal["ok"], false);
        }
        let (status, list) = request(address, "/v1/tools", Some("first-token"), None);
        assert_eq!(status, 200);
        assert_eq!(list["tools"], harness_gateway::tools());
        let post = |name: &str, token: &str, body: Value| {
            request(
                address,
                &format!("/v1/tools/{name}"),
                Some(token),
                Some(body),
            )
        };
        let make_revision = |part: &str, token: &str| {
            let (status, created) = post("part.create", token, json!({"part": part, "name": part}));
            assert_eq!((status, &created["ok"]), (200, &json!(true)));
            let (status, attached) = post(
                "file.attach",
                token,
                json!({"bytes_base64": "cGFydA==", "media_type": "text/plain"}),
            );
            assert_eq!((status, &attached["ok"]), (200, &json!(true)));
            let (status, created) = post(
                "revision.create",
                token,
                json!({
                    "part": part, "artifacts": {"geometry": attached["artifacts"][0]},
                }),
            );
            assert_eq!((status, &created["ok"]), (200, &json!(true)));
            created["metadata"]["revision"].clone()
        };
        let first = make_revision("alpha", "first-token");
        let second = make_revision("beta", "second-token");
        for (token, other) in [("first-token", &second), ("second-token", &first)] {
            let (status, result) = post("geometry.summary", token, json!({"revision": other}));
            assert_eq!(status, 200);
            assert_eq!(result["ok"], false);
            assert!(result["summary"]
                .as_str()
                .unwrap()
                .contains("was not found"));
        }
        let (status, refusal) = post(
            "part.create",
            "first-token",
            json!({"part": "forged", "name": "Forged", "tenant": "second"}),
        );
        assert_eq!(status, 400);
        assert_eq!(refusal["ok"], false);
        let (status, refusal) = post("declare_machine_profile", "first-token", json!({}));
        assert_eq!(status, 404);
        assert_eq!(refusal["ok"], false);
        let (status, empty) = post(
            "geometry.summary",
            "second-token",
            json!({"revision": second}),
        );
        assert_eq!(status, 200);
        assert_eq!(empty["ok"], false);
        assert!(empty["recovery_hint"]
            .as_str()
            .unwrap()
            .contains("geometry.inspect"));
        worker.join().unwrap();
    });
}
