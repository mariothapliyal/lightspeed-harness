//! Authenticated HTTP access to the customer tool registry.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::net::SocketAddr;
use std::time::Duration;

use harness_core::{ActorId, Digest, Error, Hub, TenantId, ToolResult};
use serde_json::{json, Value};
use tiny_http::{Header, Method, Request, Response, Server};

use crate::{call, tools, CallError, Identity, MAX_REQUEST_BYTES};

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
}

impl<'a> HttpServer<'a> {
    pub fn bind(address: &str, hub: &'a Hub, credentials: Credentials) -> io::Result<Self> {
        let server = Server::http(address).map_err(io::Error::other)?;
        Ok(Self {
            server,
            hub,
            credentials,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.server
            .server_addr()
            .to_ip()
            .ok_or_else(|| io::Error::other("expected a TCP listener"))
    }

    pub fn serve(&self) -> io::Result<()> {
        loop {
            let request = self.server.recv()?;
            self.respond(request);
        }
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
                "Send no more than 16 MiB of JSON.",
            )
        };
        if request
            .body_length()
            .is_some_and(|len| len as u64 > MAX_REQUEST_BYTES)
        {
            return too_large();
        }
        let mut body = Vec::new();
        if request
            .as_reader()
            .take(MAX_REQUEST_BYTES + 1)
            .read_to_end(&mut body)
            .is_err()
        {
            return refusal(
                400,
                "Could not read the request body.",
                "Send a complete JSON object.",
            );
        }
        if body.len() as u64 > MAX_REQUEST_BYTES {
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
