//! Authenticated HTTP access to the customer tool registry.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::net::SocketAddr;
use std::thread;
use std::time::Duration;

use harness_core::{ActorId, Digest, Error, Hub, TenantId, ToolResult};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::{call, tools, CallError, Identity, MAX_REQUEST_BYTES};

pub const DEFAULT_MAX_BODY_BYTES: u64 = MAX_REQUEST_BYTES;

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
                let Some((tenant, actor)) = identity
                    .as_object()
                    .filter(|object| object.len() == 2)
                    .and_then(|object| {
                        Some((
                            object.get("tenant")?.as_str()?,
                            object.get("actor")?.as_str()?,
                        ))
                    })
                else {
                    return Err(Error::invalid(
                        "credentials",
                        "each token must map to exactly two strings, tenant and actor",
                    ));
                };
                Ok((
                    Digest::of(token.as_bytes()),
                    Identity::new(TenantId::parse(tenant)?, ActorId::parse(actor)?),
                ))
            })
            .collect::<harness_core::Result<_>>()?;
        Ok(Self(entries))
    }

    fn identify(&self, request: &Request) -> Option<&Identity> {
        let mut headers = request
            .headers()
            .iter()
            .filter(|header| header.field.equiv("Authorization"));
        let header = headers.next()?;
        if headers.next().is_some() {
            return None;
        }
        let (scheme, token) = header.value.as_str().split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("Bearer") {
            return None;
        }
        self.0.get(&Digest::of(token.as_bytes()))
    }
}

pub struct HttpServer<'a> {
    server: Server,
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
        let server = Server::http(address).map_err(io::Error::other)?;
        Ok(Self {
            server,
            hub,
            credentials,
            max_body_bytes,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.server
            .server_addr()
            .to_ip()
            .ok_or_else(|| io::Error::other("expected a TCP listener"))
    }

    pub fn serve(&self) -> io::Result<()> {
        self.serve_requests(std::iter::repeat_with(|| self.server.recv()))
    }

    fn serve_requests(
        &self,
        requests: impl IntoIterator<Item = io::Result<Request>>,
    ) -> io::Result<()> {
        thread::scope(|scope| {
            for request in requests {
                let request = request?;
                thread::Builder::new().spawn_scoped(scope, move || self.respond(request))?;
            }
            Ok(())
        })
    }

    /// Handles at most one request; returns false if no request arrived in time.
    pub fn serve_next(&self, timeout: Duration) -> io::Result<bool> {
        if let Some(request) = self.server.recv_timeout(timeout)? {
            self.respond(request);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn respond(&self, mut request: Request) {
        let (status, body) = self.route(&mut request);
        let mut response = Response::from_string(body.to_string()).with_status_code(status);
        if let Ok(header) = Header::from_bytes("Content-Type", "application/json") {
            response.add_header(header);
        }
        if status == 401 {
            if let Ok(header) = Header::from_bytes("WWW-Authenticate", "Bearer") {
                response.add_header(header);
            }
        }
        // A client disconnect must not stop the listener.
        let _ = request.respond(response);
    }

    fn route(&self, request: &mut Request) -> (u16, Value) {
        let Some(identity) = self.credentials.identify(request) else {
            return refusal(
                401,
                "Authentication required.",
                "Supply a valid bearer token.",
            );
        };
        let path = request.url();
        if request.method() == &Method::Get && path == "/v1/tools" {
            return (200, json!({"tools": tools()}));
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
        if request.method() != &Method::Post {
            return refusal(
                405,
                "Tool calls require POST.",
                "Send a POST request with a JSON object.",
            );
        }
        let name = name.to_owned();
        let too_large = || {
            refusal(
                413,
                "Request body is too large.",
                &format!("Send no more than {} bytes of JSON.", self.max_body_bytes),
            )
        };
        if request
            .body_length()
            .is_some_and(|len| len as u64 > self.max_body_bytes)
        {
            return too_large();
        }
        let mut body = Vec::new();
        if request
            .as_reader()
            .take(self.max_body_bytes + 1)
            .read_to_end(&mut body)
            .is_err()
        {
            return refusal(
                400,
                "Could not read the request body.",
                "Send a complete JSON object.",
            );
        }
        if body.len() as u64 > self.max_body_bytes {
            return too_large();
        }
        let Ok(arguments) = serde_json::from_slice(&body) else {
            return refusal(
                400,
                "Invalid JSON body.",
                "Send a JSON object of tool arguments.",
            );
        };
        match call(self.hub, identity, &name, &arguments) {
            Ok(result) => (200, json!(result)),
            Err(CallError::UnknownTool) => refusal(
                404,
                "Unknown tool.",
                "List the available tools with GET /v1/tools.",
            ),
            Err(CallError::InvalidArguments(message)) => {
                refusal(400, &message, "Use the tool schema from GET /v1/tools.")
            }
        }
    }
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

    #[test]
    fn stalled_body_does_not_delay_other_responses_and_body_limits_apply() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let credentials =
            Credentials::from_json(br#"{"token":{"tenant":"buyer","actor":"agent"}}"#).unwrap();
        let server = HttpServer::bind_with_body_limit("127.0.0.1:0", &hub, credentials, 4).unwrap();
        let address = server.local_addr().unwrap();
        let send = |method_path: &str, headers: &str| {
            let mut socket = TcpStream::connect(address).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write!(socket, "{method_path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer token\r\n{headers}").unwrap();
            BufReader::new(socket)
        };
        let status = |reader: &mut BufReader<TcpStream>| {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            line.split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u16>()
                .unwrap()
        };
        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_requests((0..5).map(|_| {
                        server
                            .server
                            .recv_timeout(Duration::from_secs(3))?
                            .ok_or_else(|| io::Error::other("no request"))
                    }))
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
}
