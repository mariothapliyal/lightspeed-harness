//! Authenticated HTTP access to the tool registry. Each bearer token names a
//! tenant, an actor and, for staff, a role; nothing in a request can change them.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use harness_core::{ActorId, Digest, Error, Hub, TenantId, ToolResult};
use serde_json::{json, Value};

use crate::{call, tools_for, CallError, Identity, MAX_REQUEST_BYTES};

pub const DEFAULT_MAX_BODY_BYTES: u64 = MAX_REQUEST_BYTES;
const MAX_WORKERS: usize = 16;
const MAX_HEAD_BYTES: u64 = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Credentials(BTreeMap<Digest, Identity>);

impl Credentials {
    /// Parses a JSON object mapping each bearer token to its tenant and actor.
    pub fn from_json(bytes: &[u8]) -> harness_core::Result<Self> {
        let values: Value = serde_json::from_slice(bytes).map_err(|_| {
            Error::invalid(
                "credentials",
                "expected a JSON object of bearer tokens and identities",
            )
        })?;
        let values = values.as_object().ok_or_else(|| {
            Error::invalid(
                "credentials",
                "expected a JSON object of bearer tokens and identities",
            )
        })?;
        let entries = values
            .iter()
            .map(|(token, identity)| {
                if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
                    return Err(Error::invalid(
                        "credentials",
                        "bearer tokens must be nonempty and contain no whitespace",
                    ));
                }
                let shape = || {
                    Error::invalid(
                        "credentials",
                        "each token must map to tenant and actor strings, and optionally \"role\": \"staff\"",
                    )
                };
                let object = identity.as_object().ok_or_else(shape)?;
                let staff = match object.len() {
                    2 => false,
                    3 => match object.get("role").ok_or_else(shape)?.as_str() {
                        Some("staff") => true,
                        _ => {
                            return Err(Error::invalid(
                                "credentials",
                                "the only role a token may name is \"staff\"; leave role out for a customer",
                            ))
                        }
                    },
                    _ => return Err(shape()),
                };
                let (Some(tenant), Some(actor)) = (
                    object.get("tenant").and_then(Value::as_str),
                    object.get("actor").and_then(Value::as_str),
                ) else {
                    return Err(shape());
                };
                let (tenant, actor) = (TenantId::parse(tenant)?, ActorId::parse(actor)?);
                Ok((
                    Digest::of(token.as_bytes()),
                    if staff {
                        Identity::staff(tenant, actor)
                    } else {
                        Identity::new(tenant, actor)
                    },
                ))
            })
            .collect::<harness_core::Result<_>>()?;
        Ok(Self(entries))
    }

    /// How many tenants the tokens belong to.
    pub fn tenant_count(&self) -> usize {
        self.0
            .values()
            .map(Identity::tenant)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }

    fn identify(&self, headers: &[httparse::Header<'_>]) -> Option<&Identity> {
        let (scheme, token) = header(headers, "Authorization").ok()??.split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("Bearer") {
            return None;
        }
        self.0.get(&Digest::of(token.as_bytes()))
    }
}

pub struct HttpServer<'a> {
    listener: TcpListener,
    hub: &'a Hub,
    credentials: Credentials,
    max_body_bytes: u64,
}

impl<'a> HttpServer<'a> {
    pub fn bind(address: &str, hub: &'a Hub, credentials: Credentials) -> io::Result<Self> {
        Self::bind_with_body_limit(address, hub, credentials, DEFAULT_MAX_BODY_BYTES)
    }

    pub fn bind_with_body_limit(
        address: &str,
        hub: &'a Hub,
        credentials: Credentials,
        max_body_bytes: u64,
    ) -> io::Result<Self> {
        if max_body_bytes == 0 || max_body_bytes == u64::MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP body limit",
            ));
        }
        let listener = TcpListener::bind(address)?;
        Ok(Self {
            listener,
            hub,
            credentials,
            max_body_bytes,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn serve(&self) -> io::Result<()> {
        self.serve_connections(self.listener.incoming(), MAX_WORKERS)
    }

    fn serve_connections(
        &self,
        connections: impl IntoIterator<Item = io::Result<TcpStream>>,
        limit: usize,
    ) -> io::Result<()> {
        let active = AtomicUsize::new(0);
        thread::scope(|scope| {
            for connection in connections {
                let stream = connection?;
                dispatch(stream, &active, limit, |stream, slot| {
                    thread::Builder::new().spawn_scoped(scope, move || {
                        let _slot = slot;
                        self.respond(stream);
                    })?;
                    Ok(())
                });
            }
            Ok(())
        })
    }

    /// Handles at most one connection; do not call concurrently with `serve`.
    pub fn serve_next(&self, timeout: Duration) -> io::Result<bool> {
        let start = Instant::now();
        self.listener.set_nonblocking(true)?;
        let accepted = loop {
            match self.listener.accept() {
                Ok((stream, _)) => break Ok(Some(stream)),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    let remaining = timeout.saturating_sub(start.elapsed());
                    if remaining.is_zero() {
                        break Ok(None);
                    }
                    thread::sleep(remaining.min(Duration::from_millis(2)));
                }
                Err(err) => break Err(err),
            }
        };
        self.listener.set_nonblocking(false)?;
        if let Some(stream) = accepted? {
            stream.set_nonblocking(false)?;
            self.respond(stream);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn respond(&self, stream: TcpStream) {
        self.respond_before(stream, Instant::now() + IO_TIMEOUT);
    }

    fn respond_before(&self, stream: TcpStream, deadline: Instant) {
        if stream.set_write_timeout(Some(IO_TIMEOUT)).is_err() {
            return;
        }
        let mut reader = BufReader::new(RequestReader {
            stream,
            deadline,
            expired: false,
        });
        let (status, body) = self.read_request(&mut reader);
        if !reader.get_ref().expired {
            let _ = write_response(&mut reader.get_mut().stream, status, &body);
        }
    }

    fn read_request(&self, reader: &mut BufReader<RequestReader>) -> (u16, Value) {
        let mut head = Vec::new();
        loop {
            let start = head.len();
            match read_line(
                reader,
                &mut head,
                MAX_HEAD_BYTES.saturating_sub(start as u64),
            ) {
                Ok(()) if &head[start..] == b"\r\n" => break,
                Ok(()) => {}
                Err(_) => return bad_request(),
            }
        }
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut headers);
        if !matches!(request.parse(&head), Ok(httparse::Status::Complete(_))) {
            return bad_request();
        }
        let (Some(method), Some(path)) = (request.method, request.path) else {
            return bad_request();
        };
        self.route(reader, method, path, request.headers)
    }

    fn route(
        &self,
        reader: &mut BufReader<RequestReader>,
        method: &str,
        path: &str,
        headers: &[httparse::Header<'_>],
    ) -> (u16, Value) {
        let Some(identity) = self.credentials.identify(headers) else {
            return refusal(
                401,
                "Authentication required.",
                "Supply a valid bearer token.",
            );
        };
        if method == "GET" && path == "/v1/tools" {
            return (200, json!({"tools": tools_for(identity.role())}));
        }
        let Some(name) = path
            .strip_prefix("/v1/tools/")
            .filter(|name| !name.is_empty() && !name.contains('/'))
        else {
            return refusal(
                404,
                "Route not found.",
                "Use GET /v1/tools or POST /v1/tools/{name}.",
            );
        };
        if method != "POST" {
            return refusal(
                405,
                "Tool calls require POST.",
                "Send a POST request with a JSON object.",
            );
        }
        let too_large = || {
            refusal(
                413,
                "Request body is too large.",
                &format!("Send no more than {} bytes of JSON.", self.max_body_bytes),
            )
        };
        let Ok(length) = header(headers, "Content-Length") else {
            return bad_request();
        };
        let Ok(transfer) = header(headers, "Transfer-Encoding") else {
            return bad_request();
        };
        let (length, chunked) = match (length, transfer) {
            (None, None) => (0, false),
            (Some(len), None) if !len.is_empty() && len.bytes().all(|b| b.is_ascii_digit()) => {
                match len.parse::<u64>() {
                    Ok(len) if len <= self.max_body_bytes => (len, false),
                    _ => return too_large(),
                }
            }
            (None, Some(encoding)) if encoding.eq_ignore_ascii_case("chunked") => (0, true),
            _ => return bad_request(),
        };
        match header(headers, "Expect") {
            Ok(None) => {}
            Ok(Some(value)) if value.eq_ignore_ascii_case("100-continue") => {
                if reader
                    .get_mut()
                    .stream
                    .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
                    .is_err()
                {
                    return bad_request();
                }
            }
            _ => {
                return refusal(
                    417,
                    "Unsupported expectation.",
                    "Use Expect: 100-continue or omit the header.",
                )
            }
        }
        let mut body = Vec::new();
        let read = if chunked {
            read_chunks(reader, &mut body, self.max_body_bytes)
        } else {
            read_bytes(reader, &mut body, length)
        };
        match read {
            Ok(()) => {}
            Err(BodyError::TooLarge) => return too_large(),
            Err(BodyError::Invalid) => return bad_request(),
        }
        let Ok(arguments) = serde_json::from_slice(&body) else {
            return refusal(
                400,
                "Invalid JSON body.",
                "Send a JSON object of tool arguments.",
            );
        };
        match call(self.hub, identity, name, &arguments) {
            Ok(result) => (200, json!(result)),
            Err(CallError::UnknownTool) => refusal(
                404,
                "Unknown tool.",
                "List the available tools with GET /v1/tools.",
            ),
            Err(CallError::InvalidArguments(message)) => {
                refusal(400, &message, "Use the tool schema from GET /v1/tools.")
            }
            Err(CallError::Internal(message)) => refusal(
                500,
                &message,
                "This is a fault in the gateway, not in the request. Nothing was changed.",
            ),
        }
    }
}

struct RequestReader {
    stream: TcpStream,
    deadline: Instant,
    expired: bool,
}

impl RequestReader {
    fn remaining(&mut self) -> io::Result<Duration> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            self.expired = true;
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "HTTP request deadline expired",
            ))
        } else {
            Ok(remaining)
        }
    }
}

impl Read for RequestReader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let remaining = self.remaining()?;
        self.stream.set_read_timeout(Some(remaining))?;
        let read = self.stream.read(bytes);
        if read.as_ref().is_err_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            )
        }) {
            self.expired = true;
        }
        read
    }
}

struct Slot<'a>(&'a AtomicUsize);

impl<'a> Slot<'a> {
    fn acquire(active: &'a AtomicUsize, limit: usize) -> Option<Self> {
        let mut count = active.load(Ordering::Relaxed);
        while count < limit {
            match active.compare_exchange_weak(
                count,
                count + 1,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self(active)),
                Err(actual) => count = actual,
            }
        }
        None
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

fn dispatch<'a>(
    mut stream: TcpStream,
    active: &'a AtomicUsize,
    limit: usize,
    launch: impl FnOnce(TcpStream, Slot<'a>) -> io::Result<()>,
) {
    if let Some(slot) = Slot::acquire(active, limit) {
        if stream
            .try_clone()
            .and_then(|worker_stream| launch(worker_stream, slot))
            .is_ok()
        {
            return;
        }
    }
    let (status, body) = refusal(503, "HTTP service is busy.", "Retry the request later.");
    if stream
        .set_write_timeout(Some(Duration::from_millis(100)))
        .is_ok()
    {
        let _ = write_response(&mut stream, status, &body);
        let _ = stream.shutdown(Shutdown::Write);
    }
}

fn header<'a>(headers: &[httparse::Header<'a>], name: &str) -> Result<Option<&'a str>, ()> {
    let mut found = headers.iter().filter(|h| h.name.eq_ignore_ascii_case(name));
    let Some(head) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() {
        return Err(());
    }
    Ok(Some(
        std::str::from_utf8(head.value)
            .map_err(|_| ())?
            .trim_matches([' ', '\t']),
    ))
}

fn read_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>, limit: u64) -> io::Result<()> {
    let start = bytes.len();
    reader.take(limit).read_until(b'\n', bytes)?;
    if bytes[start..].ends_with(b"\r\n") {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unterminated HTTP line",
        ))
    }
}

enum BodyError {
    Invalid,
    TooLarge,
}

fn read_bytes(reader: &mut impl Read, body: &mut Vec<u8>, length: u64) -> Result<(), BodyError> {
    let count = reader
        .take(length)
        .read_to_end(body)
        .map_err(|_| BodyError::Invalid)?;
    if count as u64 == length {
        Ok(())
    } else {
        Err(BodyError::Invalid)
    }
}

fn read_chunks(reader: &mut impl BufRead, body: &mut Vec<u8>, limit: u64) -> Result<(), BodyError> {
    let mut line = Vec::new();
    loop {
        line.clear();
        read_line(reader, &mut line, MAX_HEAD_BYTES).map_err(|_| BodyError::Invalid)?;
        let size = line[..line.len() - 2]
            .split(|&b| b == b';')
            .next()
            .unwrap_or_default();
        if size.is_empty() || !size.iter().all(u8::is_ascii_hexdigit) {
            return Err(BodyError::Invalid);
        }
        let size = std::str::from_utf8(size).map_err(|_| BodyError::Invalid)?;
        let length = u64::from_str_radix(size, 16).map_err(|_| BodyError::TooLarge)?;
        if length > limit - body.len() as u64 {
            return Err(BodyError::TooLarge);
        }
        if length == 0 {
            let mut remaining = MAX_HEAD_BYTES;
            loop {
                line.clear();
                read_line(reader, &mut line, remaining).map_err(|_| BodyError::Invalid)?;
                if line == b"\r\n" {
                    return Ok(());
                }
                remaining -= line.len() as u64;
            }
        }
        read_bytes(reader, body, length)?;
        let mut ending = [0; 2];
        reader
            .read_exact(&mut ending)
            .map_err(|_| BodyError::Invalid)?;
        if ending != *b"\r\n" {
            return Err(BodyError::Invalid);
        }
    }
}

fn write_response(stream: &mut TcpStream, status: u16, body: &Value) -> io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        417 => "Expectation Failed",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let auth = if status == 401 {
        "WWW-Authenticate: Bearer\r\n"
    } else {
        ""
    };
    let body = body.to_string();
    let response = format!("HTTP/1.1 {status} {reason}\r\n{auth}Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    stream.write_all(response.as_bytes())
}

fn bad_request() -> (u16, Value) {
    refusal(
        400,
        "Could not read the request.",
        "Send a complete HTTP request with a JSON object for tool arguments.",
    )
}

fn refusal(status: u16, summary: &str, hint: &str) -> (u16, Value) {
    (status, json!(ToolResult::refusal(summary, hint)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;

    fn server(hub: &Hub) -> HttpServer<'_> {
        let credentials =
            Credentials::from_json(br#"{"token":{"tenant":"buyer","actor":"agent"}}"#).unwrap();
        HttpServer::bind_with_body_limit("127.0.0.1:0", hub, credentials, 4).unwrap()
    }

    fn send(address: SocketAddr, method_path: &str, headers: &str) -> BufReader<TcpStream> {
        let mut socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(socket, "{method_path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer token\r\n{headers}").unwrap();
        BufReader::new(socket)
    }

    fn status(reader: &mut BufReader<TcpStream>) -> u16 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap()
    }

    #[test]
    fn stalled_body_does_not_delay_other_responses_and_body_limits_apply() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let send = |path, headers| send(address, path, headers);
        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(server.listener.incoming().take(5), MAX_WORKERS)
                    .unwrap()
            });
            let post = "POST /v1/tools/capabilities.get";
            let mut stalled = send(post, "Content-Length: 2\r\nExpect: 100-continue\r\n\r\n");
            assert_eq!(status(&mut stalled), 100);
            assert_eq!(status(&mut send("GET /v1/tools", "\r\n")), 200);
            assert_eq!(
                status(&mut send(
                    post,
                    "Content-Length: 5\r\nExpect: 100-continue\r\n\r\n"
                )),
                413
            );
            assert_eq!(
                status(&mut send(
                    post,
                    "Transfer-Encoding: chunked\r\n\r\n5\r\n{}   \r\n0\r\n\r\n"
                )),
                413
            );
            assert_eq!(
                status(&mut send(post, "Content-Length: 4\r\n\r\n{}  ")),
                200
            );
        });
    }

    #[test]
    fn a_held_tenant_log_lock_does_not_stall_another_tenants_http_write() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        assert_progress_during_lock_wait(
            dir.path(),
            &hub,
            "buyer-a",
            "a",
            "part.create",
            json!({"part":"first","name":"First"}),
        );
    }

    #[test]
    fn a_quote_waiting_on_the_shop_lock_does_not_stall_another_tenants_http_write() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        use harness_core::{Command, Context, Role};
        use harness_geometry::LocalGeometryWorker;

        let dir = tempfile::tempdir().unwrap();
        let shop = TenantId::parse("shop").unwrap();
        let buyer = TenantId::parse("buyer-b").unwrap();
        let actor = ActorId::parse("agent").unwrap();
        let hub = Hub::open(dir.path())
            .with_geometry(Box::new(LocalGeometryWorker))
            .with_shop(shop.clone());
        let staff = |tenant| Context {
            tenant,
            actor: actor.clone(),
            role: Role::Staff,
            run: None,
        };
        let profile = Command::DeclareMachineProfile {
            content: serde_json::from_value(json!({
                "name":"mill", "travel_mm":[120,80,50], "materials":["6061-T6"],
                "tools":[{"diameter_mm":20,"reach_mm":15}]
            }))
            .unwrap(),
        };
        let prices = Command::DeclarePriceBook { content: serde_json::from_value(json!({
            "materials":{"6061-T6":{"density_kg_m3":2700,"price_per_kg_cents":1000,"removal_rate_mm3_min":5000}},
            "machine_rate_cents_per_hour":{"mill":6000}, "setup_cents":250, "per_hole_minutes":0.25,
            "stock_allowance_mm_per_side":1, "gst_basis_points":1500, "validity_days":2
        })).unwrap() };
        for command in [profile, prices] {
            let result = hub.execute(&staff(shop.clone()), command);
            assert!(result.ok, "{result:?}");
        }
        let identity = Identity::new(buyer.clone(), actor.clone());
        let setup = |tool, args| {
            let result = call(&hub, &identity, tool, &args).unwrap();
            assert!(result.ok, "{result:?}");
            result
        };
        setup("part.create", json!({"part":"plate","name":"Plate"}));
        let file = setup(
            "file.attach",
            json!({
                "bytes_base64": STANDARD.encode(include_bytes!("../../harness-geometry/tests/fixtures/plate_with_hole.step")),
                "media_type":"model/step"
            }),
        );
        let rev = setup("revision.create", json!({
            "part":"plate","artifacts":{"geometry":file.artifacts[0]},"material":"6061-T6","quantity":2
        })).metadata["revision"].clone();
        let claim = setup(
            "requirement.add",
            json!({
                "part":"plate","requirement":{"kind":"material","spec":"6061-T6"},
                "source":{"from":"stated","text":"Use 6061-T6"}
            }),
        );
        let confirmed = hub.execute(
            &staff(buyer),
            Command::ConfirmRequirement {
                requirement: Digest::parse(claim.metadata["requirement"].as_str().unwrap())
                    .unwrap(),
                feature: None,
            },
        );
        assert!(confirmed.ok, "{confirmed:?}");
        for check in ["geometry.inspect", "requirements.check", "dfm.check"] {
            assert_eq!(
                setup(check, json!({"revision":rev})).metadata["passed"],
                true
            );
        }
        let quote = assert_progress_during_lock_wait(
            dir.path(),
            &hub,
            "shop",
            "b",
            "quote.request",
            json!({"revision":rev}),
        );
        assert_eq!(quote["metadata"]["status"], "valid");
    }

    /// Long enough for a loaded CI disk; only reached when a test is failing.
    const PATIENCE: Duration = Duration::from_secs(30);

    fn assert_progress_during_lock_wait(
        root: &std::path::Path,
        hub: &Hub,
        locked_tenant: &str,
        waiting_token: &str,
        tool: &str,
        args: Value,
    ) -> Value {
        let lock_dir = root.join(locked_tenant);
        std::fs::create_dir_all(&lock_dir).unwrap();
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_dir.join("events.lock"))
            .unwrap();
        lock.lock().unwrap();
        let credentials = Credentials::from_json(
            br#"{"a":{"tenant":"buyer-a","actor":"agent"},"b":{"tenant":"buyer-b","actor":"agent"}}"#,
        )
        .unwrap();
        let server = HttpServer::bind("127.0.0.1:0", hub, credentials).unwrap();
        let address = server.local_addr().unwrap();
        let send = |token, tool, body: &str| {
            let mut socket = TcpStream::connect(address).unwrap();
            socket.set_read_timeout(Some(PATIENCE)).unwrap();
            write!(socket, "POST /v1/tools/{tool} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\nExpect: 100-continue\r\n\r\n", body.len()).unwrap();
            let mut reader = BufReader::new(socket);
            assert_eq!(status(&mut reader), 100);
            let mut separator = String::new();
            reader.read_line(&mut separator).unwrap();
            assert_eq!(separator, "\r\n");
            reader.get_mut().write_all(body.as_bytes()).unwrap();
            reader
        };
        let response = |reader: &mut BufReader<TcpStream>| {
            assert_eq!(status(reader), 200);
            let mut rest = String::new();
            reader.read_to_string(&mut rest).unwrap();
            let result: Value =
                serde_json::from_str(rest.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert_eq!(result["ok"], true, "{result}");
            result
        };
        let other_token = if waiting_token == "a" { "b" } else { "a" };
        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(server.listener.incoming().take(3), MAX_WORKERS)
                    .unwrap()
            });
            let control = r#"{"part":"control","name":"Control"}"#;
            response(&mut send(other_token, "part.create", control));

            let mut first_response = send(waiting_token, tool, &args.to_string());
            first_response
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            let blocked = first_response.get_ref().peek(&mut [0]);

            // The lock stays held until the unrelated tenant has answered, so a
            // slow disk only costs time; a write stalled behind the lock never
            // answers and fails the wait below.
            let second = r#"{"part":"second","name":"Second"}"#;
            let mut second_response = send(other_token, "part.create", second);
            second_response
                .get_ref()
                .set_read_timeout(Some(PATIENCE))
                .unwrap();
            let progress = second_response.get_ref().peek(&mut [0]);
            first_response.get_ref().set_nonblocking(true).unwrap();
            let still_blocked = first_response.get_ref().peek(&mut [0]);
            first_response.get_ref().set_nonblocking(false).unwrap();
            drop(lock);

            first_response
                .get_ref()
                .set_read_timeout(Some(PATIENCE))
                .unwrap();
            let first = response(&mut first_response);
            response(&mut second_response);
            let waiting = |peeked: &io::Result<usize>| matches!(peeked, Err(error) if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock));
            assert!(
                waiting(&blocked),
                "{tool} answered while the {locked_tenant} lock was held: {blocked:?}"
            );
            assert!(matches!(progress, Ok(1)), "unrelated tenant did not respond while {tool} waited on the {locked_tenant} lock: {progress:?}");
            assert!(
                waiting(&still_blocked),
                "{tool} answered before the {locked_tenant} lock was released: {still_blocked:?}"
            );
            first
        })
    }

    #[test]
    fn a_buffered_upload_is_handled_even_after_the_read_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let mut server = server(&hub);
        server.max_body_bytes = 256;
        let address = server.local_addr().unwrap();
        let mut client = TcpStream::connect(address).unwrap();
        let body = br#"{"part":"plate","name":"Plate"}"#;
        client.write_all(body).unwrap();
        let stream = server.listener.accept().unwrap().0;
        let mut reader = BufReader::new(RequestReader {
            stream,
            deadline: Instant::now() + Duration::from_secs(2),
            expired: false,
        });
        assert_eq!(reader.fill_buf().unwrap(), body);
        reader.get_mut().deadline = Instant::now();

        let length = body.len().to_string();
        let headers = [
            httparse::Header {
                name: "Authorization",
                value: b"Bearer token",
            },
            httparse::Header {
                name: "Content-Length",
                value: length.as_bytes(),
            },
        ];
        let (status, result) = server.route(&mut reader, "POST", "/v1/tools/part.create", &headers);
        assert_eq!(status, 200);
        assert_eq!(result["ok"], true);
        assert!(!reader.get_ref().expired);
        assert_eq!(
            hub.state(&TenantId::parse("buyer").unwrap()).unwrap().seq,
            1
        );
    }

    #[test]
    fn the_same_deadline_bounds_trickled_headers_and_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        for initial in [
            "GET /v1/tools HTTP/1.1\r\nHost: localhost\r\nX-Padding:",
            "POST /v1/tools/capabilities.get HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer token\r\nContent-Length: 4\r\n\r\n",
        ] {
            thread::scope(|scope| {
                let mut client = TcpStream::connect(address).unwrap();
                client.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let worker = scope.spawn(|| {
                    let stream = server.listener.accept().unwrap().0;
                    server.respond_before(stream, Instant::now() + Duration::from_millis(320));
                });
                client.write_all(initial.as_bytes()).unwrap();
                for _ in 0..3 {
                    thread::sleep(Duration::from_millis(100));
                    if client.write_all(b" ").is_err() {
                        break;
                    }
                }
                let mut byte = [0; 1];
                match client.read(&mut byte) {
                    Ok(0) => {}
                    Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
                    result => assert!(matches!(result, Ok(0)), "expected a closed connection, got {result:?}"),
                }
                worker.join().unwrap();
            });
        }
    }

    #[test]
    fn excess_connections_get_503_without_reading_their_body() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let post = "POST /v1/tools/capabilities.get";
        thread::scope(|scope| {
            let (advance, wait) = std::sync::mpsc::channel();
            let server = &server;
            scope.spawn(move || {
                server
                    .serve_connections(
                        server
                            .listener
                            .incoming()
                            .take(3)
                            .enumerate()
                            .map(|(i, connection)| {
                                if i == 1 {
                                    wait.recv().unwrap();
                                }
                                connection
                            }),
                        1,
                    )
                    .unwrap()
            });
            let mut stalled = send(
                address,
                post,
                "Content-Length: 2\r\nExpect: 100-continue\r\n\r\n",
            );
            assert_eq!(status(&mut stalled), 100);
            let mut rejected = send(
                address,
                post,
                "Content-Length: 2\r\nExpect: 100-continue\r\n\r\n",
            );
            let mut also_rejected = send(address, "GET /v1/tools", "\r\n");
            advance.send(()).unwrap();
            assert_eq!(status(&mut rejected), 503);
            assert_eq!(status(&mut also_rejected), 503);
            stalled.get_mut().write_all(b"{}").unwrap();
            let mut rest = String::new();
            stalled.read_to_string(&mut rest).unwrap();
            assert!(rest.starts_with("\r\nHTTP/1.1 200 OK\r\n"));
        });
    }

    #[test]
    fn a_spawn_failure_rejects_one_connection_and_releases_its_slot() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let active = AtomicUsize::new(0);
        let mut failed = send(address, "GET /v1/tools", "\r\n");
        dispatch(server.listener.accept().unwrap().0, &active, 1, |_, _| {
            Err(io::Error::other("spawn failed"))
        });
        assert_eq!(status(&mut failed), 503);
        let mut next = send(address, "GET /v1/tools", "\r\n");
        dispatch(
            server.listener.accept().unwrap().0,
            &active,
            1,
            |stream, _slot| {
                server.respond(stream);
                Ok(())
            },
        );
        assert_eq!(status(&mut next), 200);
    }
}
