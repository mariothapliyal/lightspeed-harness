//! Authenticated HTTP access to the tool registry. Each bearer token names a
//! tenant, an actor and, for staff, a role; nothing in a request can change them.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use harness_core::auth::{AuthRole, DEFAULT_TRIAL_TTL_MS};
use harness_core::{ActorId, Digest, Error, Hub, TenantId, ToolResult};
use mio::net::TcpStream as MioTcpStream;
use mio::{Events, Interest, Poll, Token, Waker};
use serde_json::{json, Value};

use crate::discovery;
use crate::mcp;
use crate::{call, has_tool, tools_for, CallError, Identity, MAX_REQUEST_BYTES};

pub const DEFAULT_MAX_BODY_BYTES: u64 = MAX_REQUEST_BYTES;
pub const DEFAULT_MAX_WORKERS: usize = 64;
pub const DEFAULT_MAX_CONNECTIONS: usize = 1024;
#[cfg(test)]
const MAX_WORKERS: usize = 16;
const MAX_HEAD_BYTES: u64 = 16 * 1024;
const MAX_KEEPALIVE_REQUESTS: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_KEEPALIVE_IDLE_TIMEOUT: Duration = IO_TIMEOUT;
const WAKER_TOKEN: Token = Token(0);
/// After answering, how long and how much of an unread request the server
/// still takes in before it closes the connection.
const LINGER: Duration = Duration::from_millis(250);
const LINGER_BYTES: usize = 1024 * 1024;
const DEFAULT_TRIAL_REGISTRATIONS_PER_MINUTE: u32 = 30;

fn mcp_origin_authority<'a>(scheme: &str, authority: &'a str) -> Option<&'a str> {
    let default_port = match scheme {
        "http" => ":80",
        "https" => ":443",
        _ => return None,
    };
    let authority = authority.strip_suffix(default_port).unwrap_or(authority);
    (!authority.is_empty()
        && authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')))
    .then_some(authority)
}

/// Configuration for [`HttpServer`].
#[derive(Clone, Debug)]
pub struct HttpConfig {
    pub max_body_bytes: u64,
    pub max_workers: usize,
    /// Maximum total tracked TCP connections (active + parked idle keep-alive).
    pub max_connections: usize,
    /// How long an idle keep-alive socket remains parked before being closed.
    pub keepalive_idle_timeout: Duration,
    /// Optional per-token rate limit in requests per minute (None = unlimited).
    pub rate_limit_per_minute: Option<u32>,
    /// Public base URL (e.g. `https://api.lightspeed.nz`) advertised in discovery
    /// manifests and OpenAPI when deployed behind a TLS reverse proxy.
    pub public_url: Option<String>,
    /// Emit structured JSON access logs (without tokens) to stderr.
    pub access_log: bool,
    /// Allow proprietary trial onboarding (`POST /v1/tokens/trial`) minting
    /// isolated `$0`-mandate trial tokens.
    pub allow_trial_registration: bool,
    /// Rate limit for `POST /v1/tokens/trial` across all callers (default 30/min).
    pub trial_registrations_per_minute: u32,
    /// Expiration TTL for self-registered trial tokens in milliseconds.
    pub trial_ttl_ms: u64,
    /// Whether to authenticate bearer tokens against the hub's append-only
    /// auth registry (`lsh auth issue`). Disabled automatically when a
    /// single-tenant server runs an unsandboxed design/assembly worker.
    pub allow_hub_tokens: bool,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            max_workers: DEFAULT_MAX_WORKERS,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            keepalive_idle_timeout: DEFAULT_KEEPALIVE_IDLE_TIMEOUT,
            rate_limit_per_minute: None,
            public_url: None,
            access_log: false,
            allow_trial_registration: false,
            trial_registrations_per_minute: DEFAULT_TRIAL_REGISTRATIONS_PER_MINUTE,
            trial_ttl_ms: DEFAULT_TRIAL_TTL_MS,
            allow_hub_tokens: true,
        }
    }
}

struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

struct RateLimiter {
    capacity: f64,
    refill_per_sec: f64,
    buckets: Mutex<HashMap<Digest, TokenBucket>>,
}

impl RateLimiter {
    fn new(per_minute: u32) -> Self {
        let cap = f64::from(per_minute.max(1));
        Self {
            capacity: cap,
            refill_per_sec: cap / 60.0,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Returns `Ok(())` if a token was consumed, or `Err(retry_after_secs)` when limited.
    fn allow(&self, key: &Digest) -> Result<(), u64> {
        let now = Instant::now();
        let Ok(mut map) = self.buckets.lock() else {
            return Ok(());
        };
        let bucket = map.entry(key.clone()).or_insert_with(|| TokenBucket {
            tokens: self.capacity,
            last_refill: now,
        });
        let elapsed = now
            .saturating_duration_since(bucket.last_refill)
            .as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        bucket.last_refill = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            let needed = (1.0 - bucket.tokens).max(0.0);
            let wait_secs = (needed / self.refill_per_sec).ceil().max(1.0) as u64;
            Err(wait_secs)
        }
    }
}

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
        if values.is_empty() {
            return Err(Error::invalid(
                "credentials",
                "at least one bearer token is required",
            ));
        }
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

    /// An empty static credential map for servers using hub-backed tokens or
    /// dynamic trial registration exclusively.
    pub fn empty() -> Self {
        Self(BTreeMap::new())
    }

    /// How many tenants the tokens belong to.
    pub fn tenant_count(&self) -> usize {
        self.0
            .values()
            .map(Identity::tenant)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }

    pub fn has_tenant(&self, tenant: &TenantId) -> bool {
        self.0.values().any(|identity| identity.tenant() == tenant)
    }

    fn identify(&self, digest: &Digest) -> Option<Identity> {
        self.0.get(digest).cloned()
    }
}

fn extract_bearer_digest(headers: &[httparse::Header<'_>]) -> Option<Digest> {
    let (scheme, token) = header(headers, "Authorization").ok()??.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer") || token.is_empty() {
        return None;
    }
    Some(Digest::of(token.as_bytes()))
}

pub struct HttpServer<'a> {
    listener: TcpListener,
    hub: &'a Hub,
    credentials: Credentials,
    config: HttpConfig,
    rate_limiter: Option<RateLimiter>,
    trial_limiter: RateLimiter,
    request_counter: AtomicU64,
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
        Self::bind_with_config(
            address,
            hub,
            credentials,
            HttpConfig {
                max_body_bytes,
                ..HttpConfig::default()
            },
        )
    }

    pub fn bind_with_config(
        address: &str,
        hub: &'a Hub,
        credentials: Credentials,
        config: HttpConfig,
    ) -> io::Result<Self> {
        if config.max_body_bytes == 0 || config.max_body_bytes == u64::MAX {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP body limit",
            ));
        }
        if config.max_workers == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP worker limit",
            ));
        }
        if config.max_connections == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP connection limit",
            ));
        }
        if let Some(shop) = hub.shop() {
            if credentials.has_tenant(shop) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "customer credentials must not grant access to the shop tenant {shop:?}"
                    ),
                ));
            }
        }
        let listener = TcpListener::bind(address)?;
        let rate_limiter = config
            .rate_limit_per_minute
            .filter(|&limit| limit > 0)
            .map(RateLimiter::new);
        let trial_limiter = RateLimiter::new(config.trial_registrations_per_minute.max(1));
        Ok(Self {
            listener,
            hub,
            credentials,
            config,
            rate_limiter,
            trial_limiter,
            request_counter: AtomicU64::new(1),
        })
    }

    /// Resolves a bearer token against static credentials first, then against
    /// the hub's live append-only auth registry (hot-reloaded via `TailRead::Delta`).
    fn authenticate(&self, headers: &[httparse::Header<'_>]) -> Option<(Digest, Identity)> {
        let digest = extract_bearer_digest(headers)?;
        if let Some(identity) = self.credentials.identify(&digest) {
            return Some((digest, identity));
        }
        if !self.config.allow_hub_tokens {
            return None;
        }
        let record = self.hub.authenticate_token(&digest).ok().flatten()?;
        if self.hub.shop() == Some(&record.tenant) {
            return None;
        }
        if record.trial && record.role != AuthRole::Customer {
            return None;
        }
        let identity = match record.role {
            AuthRole::Customer => Identity::new(record.tenant, record.actor),
            AuthRole::Staff => Identity::staff(record.tenant, record.actor),
        };
        Some((digest, identity))
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn serve(&self) -> io::Result<()> {
        self.serve_connections(self.listener.incoming(), self.config.max_workers)
    }

    fn serve_connections(
        &self,
        connections: impl IntoIterator<Item = io::Result<TcpStream>>,
        limit: usize,
    ) -> io::Result<()> {
        let active = AtomicUsize::new(0);
        let tracked = AtomicUsize::new(0);
        let accept_done = AtomicBool::new(false);
        let abort = AtomicBool::new(false);
        let max_connections = self.config.max_connections;
        let idle_timeout = self.config.keepalive_idle_timeout;

        let mut poll = Poll::new()?;
        let waker = Arc::new(Waker::new(poll.registry(), WAKER_TOKEN)?);
        let (job_tx, job_rx) = mpsc::channel::<WorkerJob<'_>>();
        let job_rx = Mutex::new(job_rx);
        let (return_tx, return_rx) = mpsc::channel::<(ConnectionState, ConnectionSlot<'_>)>();

        thread::scope(|scope| {
            // Fixed pool of `limit` scoped worker threads.
            for _ in 0..limit {
                let job_rx = &job_rx;
                let return_tx = return_tx.clone();
                let waker = Arc::clone(&waker);
                thread::Builder::new().spawn_scoped(scope, move || loop {
                    let job = {
                        let Ok(rx) = job_rx.lock() else {
                            break;
                        };
                        match rx.recv() {
                            Ok(job) => job,
                            Err(_) => break,
                        }
                    };
                    let WorkerJob {
                        mut conn,
                        _slot,
                        conn_slot,
                    } = job;
                    if matches!(
                        self.respond_connection(&mut conn),
                        ConnectionCycle::KeepAlive
                    ) && return_tx.send((conn, conn_slot)).is_ok()
                    {
                        let _ = waker.wake();
                    }
                    // `_slot` drops here, immediately freeing this worker slot.
                })?;
            }
            drop(return_tx);

            // Readiness poller thread: parks idle keep-alive sockets without
            // holding a worker thread or active Slot.
            let poller_job_tx = job_tx.clone();
            let active_ref = &active;
            let tracked_ref = &tracked;
            let accept_done_ref = &accept_done;
            let abort_ref = &abort;
            thread::Builder::new().spawn_scoped(scope, move || {
                let mut parked: HashMap<Token, ParkedConnection<'_>> = HashMap::new();
                let mut next_token: usize = 1;
                let mut events = Events::with_capacity(128);

                loop {
                    if abort_ref.load(Ordering::SeqCst) {
                        for (_, mut entry) in parked.drain() {
                            let _ = poll.registry().deregister(&mut entry.mio_stream);
                        }
                        break;
                    }

                    // Drain newly returned keep-alive connections from workers.
                    while let Ok((conn, conn_slot)) = return_rx.try_recv() {
                        park_or_dispatch(
                            conn,
                            conn_slot,
                            Instant::now() + idle_timeout,
                            &poll,
                            &mut parked,
                            &mut next_token,
                            active_ref,
                            limit,
                            &poller_job_tx,
                        );
                    }

                    // Close any parked sockets whose idle deadline has expired.
                    let now = Instant::now();
                    let expired_tokens: Vec<Token> = parked
                        .iter()
                        .filter_map(|(&token, entry)| (now >= entry.idle_deadline).then_some(token))
                        .collect();
                    for token in expired_tokens {
                        if let Some(mut entry) = parked.remove(&token) {
                            let _ = poll.registry().deregister(&mut entry.mio_stream);
                        }
                    }

                    if accept_done_ref.load(Ordering::SeqCst)
                        && parked.is_empty()
                        && tracked_ref.load(Ordering::SeqCst) == 0
                    {
                        break;
                    }

                    let timeout = parked
                        .values()
                        .map(|entry| entry.idle_deadline.saturating_duration_since(now))
                        .min();

                    match poll.poll(&mut events, timeout) {
                        Ok(()) => {}
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }

                    for event in &events {
                        let token = event.token();
                        if token == WAKER_TOKEN {
                            continue;
                        }
                        let Some(mut entry) = parked.remove(&token) else {
                            continue;
                        };
                        let _ = poll.registry().deregister(&mut entry.mio_stream);
                        drop(entry.mio_stream);

                        if event.is_error() {
                            continue;
                        }

                        let mut probe = [0_u8; 1];
                        match entry.conn.reader.get_ref().stream.peek(&mut probe) {
                            Ok(0) => {
                                // Clean EOF on idle keep-alive socket: close directly
                                // without consuming a worker slot.
                            }
                            Ok(_) => {
                                if entry
                                    .conn
                                    .reader
                                    .get_ref()
                                    .stream
                                    .set_nonblocking(false)
                                    .is_ok()
                                {
                                    dispatch_resumed(
                                        entry.conn,
                                        entry.conn_slot,
                                        active_ref,
                                        limit,
                                        &poller_job_tx,
                                    );
                                }
                            }
                            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                                if !event.is_read_closed() {
                                    park_or_dispatch(
                                        entry.conn,
                                        entry.conn_slot,
                                        entry.idle_deadline,
                                        &poll,
                                        &mut parked,
                                        &mut next_token,
                                        active_ref,
                                        limit,
                                        &poller_job_tx,
                                    );
                                }
                            }
                            Err(_) => {
                                // Socket error: drop directly without consuming a worker slot.
                            }
                        }
                    }
                }
                drop(poller_job_tx);
            })?;

            // Accept loop on the calling thread.
            let mut accept_err = None;
            for connection in connections {
                let stream = match connection {
                    Ok(stream) => stream,
                    Err(error) if is_transient_accept_error(&error) => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(error) => {
                        accept_err = Some(error);
                        break;
                    }
                };
                let Some(conn_slot) = ConnectionSlot::acquire(
                    &tracked,
                    max_connections,
                    &accept_done,
                    Arc::clone(&waker),
                ) else {
                    let mut stream = stream;
                    send_service_unavailable(&mut stream);
                    continue;
                };
                dispatch(stream, &active, limit, |worker_stream, slot| {
                    job_tx
                        .send(WorkerJob {
                            conn: ConnectionState::new(worker_stream, true),
                            _slot: slot,
                            conn_slot,
                        })
                        .map_err(|_| io::Error::other("worker pool closed"))
                });
            }

            drop(job_tx);
            if accept_err.is_some() {
                abort.store(true, Ordering::SeqCst);
            }
            accept_done.store(true, Ordering::SeqCst);
            let _ = waker.wake();

            match accept_err {
                Some(err) => Err(err),
                None => Ok(()),
            }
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
            self.respond_before(stream, Instant::now() + IO_TIMEOUT);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    #[cfg(test)]
    fn respond(&self, stream: TcpStream) {
        let mut conn = ConnectionState::new(stream, true);
        while matches!(
            self.respond_connection(&mut conn),
            ConnectionCycle::KeepAlive
        ) {}
    }

    fn respond_before(&self, stream: TcpStream, deadline: Instant) {
        self.respond_single(stream, deadline);
    }

    fn respond_single(&self, stream: TcpStream, deadline: Instant) {
        if stream.set_write_timeout(Some(IO_TIMEOUT)).is_err() {
            return;
        }
        let mut reader = BufReader::new(RequestReader {
            stream,
            deadline,
            expired: false,
        });
        let started = Instant::now();
        let outcome = self.read_request(&mut reader, false, false);
        let expired = reader.get_ref().expired;
        let stream = &mut reader.get_mut().stream;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        if expired {
            if stream
                .set_write_timeout(Some(Duration::from_millis(100)))
                .is_ok()
            {
                let (status, body) = refusal(
                    408,
                    "Request timed out.",
                    "Send the complete HTTP request within the timeout.",
                );
                let resp = HttpResponse::new(status, body);
                let _ = write_http_response(
                    stream,
                    &resp,
                    None,
                    elapsed_ms,
                    self.config.keepalive_idle_timeout,
                );
            }
        } else if let Some(handled) = outcome {
            let _ = write_http_response(
                stream,
                &handled.response,
                Some(&handled.request_id),
                elapsed_ms,
                self.config.keepalive_idle_timeout,
            );
            self.maybe_log(&handled, elapsed_ms);
        }
        let _ = stream.shutdown(Shutdown::Write);
        // Always drain before closing, even when the request was read to its
        // end: a client may still send trailing or pipelined bytes, and closing
        // with them unread resets the connection, which can discard the answer.
        if !expired {
            discard_unread(stream);
        }
    }

    fn respond_connection(&self, conn: &mut ConnectionState) -> ConnectionCycle {
        let _ = conn.reader.get_ref().stream.set_nodelay(true);
        if conn
            .reader
            .get_ref()
            .stream
            .set_write_timeout(Some(IO_TIMEOUT))
            .is_err()
        {
            return ConnectionCycle::Closed;
        }
        while conn.served < MAX_KEEPALIVE_REQUESTS {
            conn.reader.get_mut().deadline = Instant::now() + IO_TIMEOUT;
            conn.reader.get_mut().expired = false;
            let started = Instant::now();
            let can_keep_alive = conn.allow_keep_alive && conn.served + 1 < MAX_KEEPALIVE_REQUESTS;
            let outcome = self.read_request(&mut conn.reader, can_keep_alive, conn.served > 0);
            let expired = conn.reader.get_ref().expired;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            if expired {
                if conn.served == 0 {
                    let stream = &mut conn.reader.get_mut().stream;
                    if stream
                        .set_write_timeout(Some(Duration::from_millis(100)))
                        .is_ok()
                    {
                        let (status, body) = refusal(
                            408,
                            "Request timed out.",
                            "Send the complete HTTP request within the timeout.",
                        );
                        let resp = HttpResponse::new(status, body);
                        let _ = write_http_response(
                            stream,
                            &resp,
                            None,
                            elapsed_ms,
                            self.config.keepalive_idle_timeout,
                        );
                    }
                }
                let stream = &mut conn.reader.get_mut().stream;
                let _ = stream.shutdown(Shutdown::Write);
                return ConnectionCycle::Closed;
            }
            let Some(handled) = outcome else {
                // Clean EOF on idle keep-alive socket.
                let stream = &mut conn.reader.get_mut().stream;
                let _ = stream.shutdown(Shutdown::Write);
                discard_unread(stream);
                return ConnectionCycle::Closed;
            };
            let keep_alive = handled.response.keep_alive;
            let stream = &mut conn.reader.get_mut().stream;
            if write_http_response(
                stream,
                &handled.response,
                Some(&handled.request_id),
                elapsed_ms,
                self.config.keepalive_idle_timeout,
            )
            .is_err()
            {
                let _ = stream.shutdown(Shutdown::Write);
                return ConnectionCycle::Closed;
            }
            self.maybe_log(&handled, elapsed_ms);
            conn.served += 1;
            if !keep_alive || conn.served >= MAX_KEEPALIVE_REQUESTS {
                let stream = &mut conn.reader.get_mut().stream;
                let _ = stream.shutdown(Shutdown::Write);
                discard_unread(stream);
                return ConnectionCycle::Closed;
            }
            // Preserve any already-buffered bytes in BufReader so pipelined
            // requests run immediately before parking the socket.
            if conn.reader.buffer().is_empty() {
                return ConnectionCycle::KeepAlive;
            }
        }
        let stream = &mut conn.reader.get_mut().stream;
        let _ = stream.shutdown(Shutdown::Write);
        discard_unread(stream);
        ConnectionCycle::Closed
    }

    fn next_request_id(&self, headers: &[httparse::Header<'_>]) -> String {
        if let Ok(Some(client_id)) = header(headers, "X-Request-Id") {
            if !client_id.is_empty()
                && client_id.len() <= 128
                && client_id.bytes().all(|b| b.is_ascii_graphic())
            {
                return client_id.to_owned();
            }
        }
        let seq = self.request_counter.fetch_add(1, Ordering::Relaxed);
        format!("lsh-{seq:08x}")
    }

    fn maybe_log(&self, handled: &HandledRequest, elapsed_ms: f64) {
        if !self.config.access_log {
            return;
        }
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let entry = json!({
            "ts_ms": ts_ms,
            "request_id": handled.request_id,
            "method": handled.method,
            "path": handled.path,
            "status": handled.response.status,
            "duration_ms": (elapsed_ms * 1000.0).round() / 1000.0,
            "tenant": handled.tenant,
            "actor": handled.actor,
        });
        let _ = writeln!(io::stderr().lock(), "{entry}");
    }

    fn read_request(
        &self,
        reader: &mut BufReader<RequestReader>,
        allow_keep_alive: bool,
        allow_clean_eof: bool,
    ) -> Option<HandledRequest> {
        let mut head = Vec::new();
        loop {
            let start = head.len();
            let remaining = MAX_HEAD_BYTES.saturating_sub(start as u64);
            match read_line(reader, &mut head, remaining) {
                Ok(()) if &head[start..] == b"\r\n" => break,
                Ok(()) => {}
                Err(LineError::Eof) if allow_clean_eof && head.is_empty() => return None,
                Err(LineError::TooLong) => {
                    return Some(HandledRequest::anonymous(
                        self.next_request_id(&[]),
                        "",
                        "",
                        HttpResponse::new(
                            431,
                            json!(ToolResult::refusal(
                                "Request headers are too large.",
                                format!(
                                    "Send no more than {MAX_HEAD_BYTES} bytes of HTTP headers."
                                ),
                            )),
                        ),
                    ));
                }
                Err(LineError::Invalid | LineError::Eof) => {
                    return Some(HandledRequest::anonymous(
                        self.next_request_id(&[]),
                        "",
                        "",
                        HttpResponse::from_tuple(bad_request()),
                    ));
                }
            }
        }
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut request = httparse::Request::new(&mut headers);
        match request.parse(&head) {
            Ok(httparse::Status::Complete(_)) => {}
            Err(httparse::Error::TooManyHeaders) => {
                return Some(HandledRequest::anonymous(
                    self.next_request_id(&[]),
                    "",
                    "",
                    HttpResponse::new(
                        431,
                        json!(ToolResult::refusal(
                            "Request has too many headers.",
                            "Send at most 64 HTTP headers.",
                        )),
                    ),
                ));
            }
            _ => {
                return Some(HandledRequest::anonymous(
                    self.next_request_id(&[]),
                    "",
                    "",
                    HttpResponse::from_tuple(bad_request()),
                ));
            }
        }
        let request_id = self.next_request_id(request.headers);
        if request.version == Some(1) {
            match header(request.headers, "Host") {
                Ok(Some(host)) if !host.is_empty() => {}
                _ => {
                    return Some(HandledRequest::anonymous(
                        request_id,
                        request.method.unwrap_or(""),
                        request.path.unwrap_or(""),
                        HttpResponse::from_tuple(bad_request()),
                    ));
                }
            }
        }
        let (Some(method), Some(raw_path)) = (request.method, request.path) else {
            return Some(HandledRequest::anonymous(
                request_id,
                "",
                "",
                HttpResponse::from_tuple(bad_request()),
            ));
        };
        let path = raw_path.split_once('?').map_or(raw_path, |(p, _)| p);
        let client_wants_keep_alive = header(request.headers, "Connection")
            .ok()
            .flatten()
            .is_some_and(|v| {
                v.split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("keep-alive"))
            });
        let wants_keep_alive =
            allow_keep_alive && request.version == Some(1) && client_wants_keep_alive;
        let (mut response, tenant, actor) = self.route(reader, method, path, request.headers);
        // Only keep the socket alive when the full request was cleanly handled without 4xx/5xx errors.
        if wants_keep_alive && response.status < 400 && response.body_consumed {
            response.keep_alive = true;
        }
        Some(HandledRequest {
            request_id,
            method: method.to_owned(),
            path: path.to_owned(),
            tenant,
            actor,
            response,
        })
    }

    fn read_body(
        &self,
        reader: &mut BufReader<RequestReader>,
        headers: &[httparse::Header<'_>],
    ) -> Result<Vec<u8>, HttpResponse> {
        self.read_body_with_limit(reader, headers, self.config.max_body_bytes)
    }

    fn read_body_with_limit(
        &self,
        reader: &mut BufReader<RequestReader>,
        headers: &[httparse::Header<'_>],
        max_body_bytes: u64,
    ) -> Result<Vec<u8>, HttpResponse> {
        let too_large = || {
            HttpResponse::from_tuple(refusal(
                413,
                "Request body is too large.",
                &format!("Send no more than {max_body_bytes} bytes of JSON."),
            ))
            .unconsumed()
        };
        let Ok(length) = header(headers, "Content-Length") else {
            return Err(HttpResponse::from_tuple(bad_request()).unconsumed());
        };
        let Ok(transfer) = header(headers, "Transfer-Encoding") else {
            return Err(HttpResponse::from_tuple(bad_request()).unconsumed());
        };
        let (length, chunked) = match (length, transfer) {
            (None, None) => (0, false),
            (Some(len), None) if !len.is_empty() && len.bytes().all(|b| b.is_ascii_digit()) => {
                match len.parse::<u64>() {
                    Ok(len) if len <= max_body_bytes => (len, false),
                    _ => return Err(too_large()),
                }
            }
            (None, Some(encoding)) if encoding.eq_ignore_ascii_case("chunked") => (0, true),
            _ => return Err(HttpResponse::from_tuple(bad_request()).unconsumed()),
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
                    return Err(HttpResponse::from_tuple(bad_request()).unconsumed());
                }
            }
            _ => {
                return Err(HttpResponse::from_tuple(refusal(
                    417,
                    "Unsupported expectation.",
                    "Use Expect: 100-continue or omit the header.",
                ))
                .unconsumed());
            }
        }
        let mut body = Vec::new();
        let read = if chunked {
            read_chunks(reader, &mut body, max_body_bytes)
        } else {
            read_bytes(reader, &mut body, length)
        };
        match read {
            Ok(()) => Ok(body),
            Err(BodyError::TooLarge) => Err(too_large()),
            Err(BodyError::Invalid) => Err(HttpResponse::from_tuple(bad_request()).unconsumed()),
        }
    }

    fn route_public(
        &self,
        reader: &mut BufReader<RequestReader>,
        method: &str,
        path: &str,
        headers: &[httparse::Header<'_>],
    ) -> Option<HttpResponse> {
        let public_url = self.config.public_url.as_deref();
        let allow_trial = self.config.allow_trial_registration;
        match path {
            "/healthz" => {
                if method == "GET" {
                    Some(HttpResponse::new(200, discovery::healthz()))
                } else {
                    Some(HttpResponse::method_not_allowed(
                        "GET",
                        "Health check requires GET.",
                        "Send GET /healthz.",
                    ))
                }
            }
            "/readyz" => {
                if method == "GET" {
                    let (status, body) = discovery::readyz(self.hub);
                    Some(HttpResponse::new(status, body))
                } else {
                    Some(HttpResponse::method_not_allowed(
                        "GET",
                        "Readiness check requires GET.",
                        "Send GET /readyz.",
                    ))
                }
            }
            "/.well-known/mcp.json" | "/.well-known/agent-card.json" | "/v1/discovery" => {
                if method == "GET" {
                    Some(HttpResponse::new(
                        200,
                        discovery::well_known_manifest(self.hub, public_url, allow_trial),
                    ))
                } else {
                    Some(HttpResponse::method_not_allowed(
                        "GET",
                        "Discovery manifest requires GET.",
                        "Send GET /.well-known/mcp.json.",
                    ))
                }
            }
            "/.well-known/oauth-protected-resource"
            | "/.well-known/oauth-protected-resource/mcp"
            | "/.well-known/oauth-authorization-server"
            | "/oauth/register" => Some(
                HttpResponse::from_tuple(refusal(
                    404,
                    "OAuth is not provided by this server.",
                    "See GET /.well-known/mcp.json for bearer credential options.",
                ))
                .unconsumed(),
            ),
            "/v1/tokens/trial" => {
                if method != "POST" {
                    return Some(
                        HttpResponse::method_not_allowed(
                            "POST",
                            "Trial token issuance requires POST.",
                            "Send POST /v1/tokens/trial with an optional JSON body {\"client_name\": \"...\"}.",
                        )
                        .unconsumed(),
                    );
                }
                if !allow_trial {
                    return Some(
                        HttpResponse::from_tuple(refusal(
                            403,
                            "Trial token issuance is disabled on this server.",
                            "Request a bearer credential from shop staff, or launch serve-http with --allow-trial-registration.",
                        ))
                        .unconsumed(),
                    );
                }
                let global_bucket = Digest::of(b"trial-token-issuance");
                if let Err(retry_after) = self.trial_limiter.allow(&global_bucket) {
                    let mut resp = HttpResponse::from_tuple(refusal(
                        429,
                        "Trial registration rate limit exceeded.",
                        &format!("Retry after {retry_after} second(s)."),
                    ))
                    .unconsumed();
                    resp.retry_after = Some(retry_after);
                    return Some(resp);
                }
                // Tight 4 KiB cap on unauthenticated dynamic registration payloads.
                const MAX_TRIAL_REGISTER_BODY_BYTES: u64 = 4096;
                let body = match self.read_body_with_limit(
                    reader,
                    headers,
                    MAX_TRIAL_REGISTER_BODY_BYTES.min(self.config.max_body_bytes),
                ) {
                    Ok(body) => body,
                    Err(resp) => return Some(resp),
                };
                let client_name = if body.iter().all(u8::is_ascii_whitespace) {
                    None
                } else {
                    match serde_json::from_slice::<Value>(&body) {
                        Ok(Value::Object(map)) => match map.get("client_name") {
                            None | Some(Value::Null) => None,
                            Some(Value::String(s)) => Some(s.clone()),
                            Some(_) => {
                                return Some(HttpResponse::from_tuple(refusal(
                                    400,
                                    "client_name must be a string.",
                                    "Send {\"client_name\": \"your-agent-name\"} or an empty object.",
                                )));
                            }
                        },
                        _ => {
                            return Some(HttpResponse::from_tuple(refusal(
                                400,
                                "Invalid JSON body.",
                                "Send a JSON object such as {\"client_name\": \"my-agent\"}.",
                            )));
                        }
                    }
                };
                let clean_name =
                    match harness_core::auth::validate_client_name(client_name.as_deref()) {
                        Ok(name) => name,
                        Err(err) => {
                            return Some(HttpResponse::from_tuple(refusal(
                                400,
                                &format!("Invalid client_name: {err}"),
                                "Provide a printable client_name up to 128 characters, or omit it.",
                            )));
                        }
                    };
                let effective_ttl_ms =
                    harness_core::auth::clamp_trial_ttl_ms(self.config.trial_ttl_ms);
                match self.hub.issue_trial_token(clean_name, effective_ttl_ms) {
                    Ok(issued) => Some(HttpResponse::new(
                        201,
                        json!({
                            "token_id": issued.token_id,
                            "access_token": issued.access_token,
                            "token_type": "Bearer",
                            "expires_in": effective_ttl_ms / 1000,
                            "expires_at_ms": issued.expires_at_ms,
                            "tenant": issued.tenant,
                            "actor": issued.actor,
                            "trial": true,
                            "mandate_limit_ex_gst_cents": 0,
                            "next_steps": [
                                "Use Authorization: Bearer <access_token> on POST /mcp, POST /v1/preflight, or POST /v1/tools/{name}.",
                                "This isolated trial tenant defaults to $0 autonomous spend: you can preflight, quote, and record order.intent immediately, then call handoff.request for human confirmation."
                            ]
                        }),
                    )),
                    Err(err) => Some(HttpResponse::from_tuple(refusal(
                        503,
                        &format!("Could not mint trial credential: {err}"),
                        "Ensure the server is configured with a shop tenant.",
                    ))),
                }
            }
            "/v1/openapi.json" => {
                if method == "GET" {
                    Some(HttpResponse::new(
                        200,
                        discovery::openapi_spec(public_url, allow_trial),
                    ))
                } else {
                    Some(HttpResponse::method_not_allowed(
                        "GET",
                        "OpenAPI specification requires GET.",
                        "Send GET /v1/openapi.json.",
                    ))
                }
            }
            "/llms.txt" => {
                if method == "GET" {
                    Some(HttpResponse::plain_text(
                        200,
                        discovery::llms_txt(self.hub, public_url, allow_trial),
                    ))
                } else {
                    Some(HttpResponse::method_not_allowed(
                        "GET",
                        "/llms.txt requires GET.",
                        "Send GET /llms.txt.",
                    ))
                }
            }
            "/v1/capabilities" => {
                if method == "GET" {
                    match discovery::public_capabilities(self.hub) {
                        Ok(caps) => Some(HttpResponse::new(200, caps)),
                        Err((status, msg)) => Some(HttpResponse::from_tuple(refusal(
                            status,
                            &msg,
                            "Ask shop staff to configure the shop tenant and declare machine profiles.",
                        ))),
                    }
                } else {
                    Some(HttpResponse::method_not_allowed(
                        "GET",
                        "Public capabilities require GET.",
                        "Send GET /v1/capabilities.",
                    ))
                }
            }
            _ => None,
        }
    }

    fn allowed_mcp_origin(&self, origin: &str) -> bool {
        let Some((origin_scheme, origin_authority)) = origin.split_once("://") else {
            return false;
        };
        let Some(origin_authority) = mcp_origin_authority(origin_scheme, origin_authority) else {
            return false;
        };
        if let Some((scheme, rest)) = self
            .config
            .public_url
            .as_deref()
            .and_then(|url| url.split_once("://"))
        {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
            if scheme == origin_scheme
                && mcp_origin_authority(scheme, authority) == Some(origin_authority)
            {
                return true;
            }
        }
        self.listener.local_addr().is_ok_and(|addr| {
            origin_scheme == "http"
                && addr.ip().is_loopback()
                && [&addr.to_string(), &format!("localhost:{}", addr.port())]
                    .into_iter()
                    .any(|authority| {
                        mcp_origin_authority("http", authority) == Some(origin_authority)
                    })
        })
    }

    fn route(
        &self,
        reader: &mut BufReader<RequestReader>,
        method: &str,
        path: &str,
        headers: &[httparse::Header<'_>],
    ) -> (HttpResponse, Option<String>, Option<String>) {
        if path == "/mcp" {
            let origin = header(headers, "Origin");
            if !matches!(origin, Ok(None))
                && !origin.is_ok_and(|origin| origin.is_some_and(|o| self.allowed_mcp_origin(o)))
            {
                return (
                    HttpResponse::from_tuple(refusal(
                        403,
                        "MCP request Origin is not allowed.",
                        "Omit Origin for non-browser clients or use the server's allowed origin.",
                    ))
                    .unconsumed(),
                    None,
                    None,
                );
            }
            if !matches!(
                header(headers, "MCP-Protocol-Version"),
                Ok(None | Some(mcp::PROTOCOL_VERSION))
            ) {
                return (
                    HttpResponse::from_tuple(refusal(
                        400,
                        "Invalid or unsupported MCP-Protocol-Version header.",
                        "Send one MCP-Protocol-Version: 2025-06-18 header after initialization.",
                    ))
                    .unconsumed(),
                    None,
                    None,
                );
            }
        }
        if let Some(public_resp) = self.route_public(reader, method, path, headers) {
            return (public_resp, None, None);
        }
        let Some((token_digest, identity)) = self.authenticate(headers) else {
            let hint = if self.config.allow_trial_registration {
                "Supply a valid bearer token, call POST /v1/tokens/trial for a proprietary trial token, or inspect GET /.well-known/mcp.json."
            } else {
                "Supply a valid bearer token, or inspect public discovery at GET /.well-known/mcp.json."
            };
            return (
                HttpResponse::from_tuple(refusal(401, "Authentication required.", hint))
                    .unconsumed(),
                None,
                None,
            );
        };
        let tenant = Some(identity.tenant().as_str().to_owned());
        let actor = Some(identity.actor().as_str().to_owned());
        if let Some(limiter) = &self.rate_limiter {
            if let Err(retry_after) = limiter.allow(&token_digest) {
                let mut resp = HttpResponse::from_tuple(refusal(
                    429,
                    "Rate limit exceeded for this credential.",
                    &format!("Retry after {retry_after} second(s)."),
                ))
                .unconsumed();
                resp.retry_after = Some(retry_after);
                return (resp, tenant, actor);
            }
        }
        if path == "/mcp" {
            if method != "POST" {
                return (
                    HttpResponse::method_not_allowed(
                        "POST",
                        "MCP Streamable HTTP requests require POST.",
                        "Send a POST /mcp JSON-RPC 2.0 request with Authorization: Bearer <token>.",
                    )
                    .unconsumed(),
                    tenant,
                    actor,
                );
            }
            let body = match self.read_body(reader, headers) {
                Ok(body) => body,
                Err(resp) => return (resp, tenant, actor),
            };
            let request: Value = match serde_json::from_slice(&body) {
                Ok(val) => val,
                Err(_) => {
                    return (
                        HttpResponse::new(
                            200,
                            json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}),
                        )
                        .with_mcp_protocol(),
                        tenant,
                        actor,
                    );
                }
            };
            let resp = match mcp::handle_request(self.hub, &identity, &request) {
                Ok(Some(reply)) => HttpResponse::new(200, reply).with_mcp_protocol(),
                Ok(None) => HttpResponse::empty(202).with_mcp_protocol(),
                Err(err) => HttpResponse::from_tuple(refusal(
                    500,
                    &format!("MCP handler error: {err}"),
                    "Retry the request or inspect server logs.",
                )),
            };
            return (resp, tenant, actor);
        }
        if path == "/v1/tools" {
            if method == "GET" {
                return (
                    HttpResponse::new(200, json!({"tools": tools_for(identity.role())})),
                    tenant,
                    actor,
                );
            }
            return (
                HttpResponse::method_not_allowed(
                    "GET",
                    "Listing tools requires GET.",
                    "Send GET /v1/tools.",
                )
                .unconsumed(),
                tenant,
                actor,
            );
        }
        let name = if path == "/v1/preflight" {
            "part.preflight"
        } else {
            let Some(name) = path
                .strip_prefix("/v1/tools/")
                .filter(|name| !name.is_empty() && !name.contains('/'))
            else {
                return (
                    HttpResponse::from_tuple(refusal(
                        404,
                        "Route not found.",
                        "Use GET /.well-known/mcp.json, POST /v1/preflight, GET /v1/tools, POST /v1/tools/{name}, or POST /mcp.",
                    ))
                    .unconsumed(),
                    tenant,
                    actor,
                );
            };
            name
        };
        if method != "POST" {
            return (
                HttpResponse::method_not_allowed(
                    "POST",
                    "Tool calls require POST.",
                    "Send a POST request with a JSON object.",
                )
                .unconsumed(),
                tenant,
                actor,
            );
        }
        if !has_tool(identity.role(), name) {
            return (
                HttpResponse::from_tuple(refusal(
                    404,
                    "Unknown tool.",
                    "List the available tools with GET /v1/tools.",
                ))
                .unconsumed(),
                tenant,
                actor,
            );
        }
        let body = match self.read_body(reader, headers) {
            Ok(body) => body,
            Err(resp) => return (resp, tenant, actor),
        };
        let Ok(mut arguments) = serde_json::from_slice::<Value>(&body) else {
            return (
                HttpResponse::from_tuple(refusal(
                    400,
                    "Invalid JSON body.",
                    "Send a JSON object of tool arguments.",
                )),
                tenant,
                actor,
            );
        };
        if matches!(name, "order.intent" | "quote.submit") {
            let header_key = match header(headers, "Idempotency-Key") {
                Ok(key) => key,
                Err(()) => {
                    return (
                        HttpResponse::from_tuple(refusal(
                            400,
                            "Duplicate or invalid Idempotency-Key header.",
                            "Send at most one Idempotency-Key header.",
                        )),
                        tenant,
                        actor,
                    );
                }
            };
            if let Some(header_key) = header_key {
                if let Some(obj) = arguments.as_object_mut() {
                    match obj.get("idempotency_key") {
                        None => {
                            obj.insert(
                                "idempotency_key".to_owned(),
                                Value::String(header_key.to_owned()),
                            );
                        }
                        Some(body_key) if body_key.as_str() != Some(header_key) => {
                            return (
                                HttpResponse::from_tuple(refusal(
                                    400,
                                    "Idempotency-Key header does not match body idempotency_key.",
                                    "Send matching idempotency keys or supply it in one place only.",
                                )),
                                tenant,
                                actor,
                            );
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        let resp = match call(self.hub, &identity, name, &arguments) {
            Ok(result) => HttpResponse::new(200, json!(result)),
            Err(CallError::Internal(result)) => HttpResponse::new(500, json!(result)),
            Err(CallError::UnknownTool) => HttpResponse::from_tuple(refusal(
                404,
                "Unknown tool.",
                "List the available tools with GET /v1/tools.",
            )),
            Err(CallError::InvalidArguments(message)) => HttpResponse::from_tuple(refusal(
                400,
                &message,
                "Use the tool schema from GET /v1/tools.",
            )),
            Err(CallError::Fault(message)) => HttpResponse::from_tuple(refusal(
                500,
                &message,
                "This is a fault in the gateway, not in the request. Nothing was changed.",
            )),
        };
        (resp, tenant, actor)
    }
}

struct HandledRequest {
    request_id: String,
    method: String,
    path: String,
    tenant: Option<String>,
    actor: Option<String>,
    response: HttpResponse,
}

impl HandledRequest {
    fn anonymous(request_id: String, method: &str, path: &str, response: HttpResponse) -> Self {
        Self {
            request_id,
            method: method.to_owned(),
            path: path.to_owned(),
            tenant: None,
            actor: None,
            response,
        }
    }
}

enum ResponseBody {
    Json(Value),
    Text(String),
    Empty,
}

struct HttpResponse {
    status: u16,
    allow: Option<&'static str>,
    retry_after: Option<u64>,
    mcp_protocol: bool,
    keep_alive: bool,
    body_consumed: bool,
    body: ResponseBody,
}

impl HttpResponse {
    fn new(status: u16, body: Value) -> Self {
        Self {
            status,
            allow: None,
            retry_after: None,
            mcp_protocol: false,
            keep_alive: false,
            body_consumed: true,
            body: ResponseBody::Json(body),
        }
    }

    fn plain_text(status: u16, text: String) -> Self {
        Self {
            status,
            allow: None,
            retry_after: None,
            mcp_protocol: false,
            keep_alive: false,
            body_consumed: true,
            body: ResponseBody::Text(text),
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            allow: None,
            retry_after: None,
            mcp_protocol: false,
            keep_alive: false,
            body_consumed: true,
            body: ResponseBody::Empty,
        }
    }

    fn with_mcp_protocol(mut self) -> Self {
        self.mcp_protocol = true;
        self
    }

    fn unconsumed(mut self) -> Self {
        self.body_consumed = false;
        self
    }

    fn from_tuple((status, body): (u16, Value)) -> Self {
        Self::new(status, body)
    }

    fn method_not_allowed(allow: &'static str, summary: &str, hint: &str) -> Self {
        let (status, body) = refusal(405, summary, hint);
        Self {
            status,
            allow: Some(allow),
            retry_after: None,
            mcp_protocol: false,
            keep_alive: false,
            body_consumed: true,
            body: ResponseBody::Json(body),
        }
    }
}

/// Takes in what the client is still sending and throws it away.
///
/// A refusal can go out before the request body is read. Closing a socket
/// with unread bytes resets the connection, and the client can then lose the
/// answer it was just sent. Reading the rest first, within `LINGER` and
/// `LINGER_BYTES`, lets the close be an ordinary one.
fn discard_unread(stream: &mut TcpStream) {
    let deadline = Instant::now() + LINGER;
    let mut scratch = [0_u8; 8 * 1024];
    let mut left = LINGER_BYTES;
    while left > 0 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || stream.set_read_timeout(Some(remaining)).is_err() {
            return;
        }
        match stream.read(&mut scratch) {
            Ok(0) | Err(_) => return,
            Ok(count) => left = left.saturating_sub(count),
        }
    }
}

fn is_transient_accept_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::TimedOut
    ) || matches!(error.raw_os_error(), Some(23 | 24))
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

struct ConnectionState {
    reader: BufReader<RequestReader>,
    served: usize,
    allow_keep_alive: bool,
}

impl ConnectionState {
    fn new(stream: TcpStream, allow_keep_alive: bool) -> Self {
        Self {
            reader: BufReader::new(RequestReader {
                stream,
                deadline: Instant::now() + IO_TIMEOUT,
                expired: false,
            }),
            served: 0,
            allow_keep_alive,
        }
    }
}

enum ConnectionCycle {
    KeepAlive,
    Closed,
}

struct WorkerJob<'a> {
    conn: ConnectionState,
    _slot: Slot<'a>,
    conn_slot: ConnectionSlot<'a>,
}

struct ParkedConnection<'a> {
    conn: ConnectionState,
    mio_stream: MioTcpStream,
    conn_slot: ConnectionSlot<'a>,
    idle_deadline: Instant,
}

struct ConnectionSlot<'a> {
    tracked: &'a AtomicUsize,
    accept_done: &'a AtomicBool,
    waker: Arc<Waker>,
}

impl<'a> ConnectionSlot<'a> {
    fn acquire(
        tracked: &'a AtomicUsize,
        limit: usize,
        accept_done: &'a AtomicBool,
        waker: Arc<Waker>,
    ) -> Option<Self> {
        let mut count = tracked.load(Ordering::Relaxed);
        while count < limit {
            match tracked.compare_exchange_weak(
                count,
                count + 1,
                Ordering::SeqCst,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(Self {
                        tracked,
                        accept_done,
                        waker,
                    });
                }
                Err(actual) => count = actual,
            }
        }
        None
    }
}

impl Drop for ConnectionSlot<'_> {
    fn drop(&mut self) {
        let prev = self.tracked.fetch_sub(1, Ordering::SeqCst);
        if prev == 1 && self.accept_done.load(Ordering::SeqCst) {
            let _ = self.waker.wake();
        }
    }
}

fn next_poll_token(next_token: &mut usize, parked: &HashMap<Token, ParkedConnection<'_>>) -> Token {
    loop {
        let raw = *next_token;
        *next_token = raw.wrapping_add(1).max(1);
        let token = Token(raw);
        if token != WAKER_TOKEN && !parked.contains_key(&token) {
            return token;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn park_or_dispatch<'a>(
    conn: ConnectionState,
    conn_slot: ConnectionSlot<'a>,
    idle_deadline: Instant,
    poll: &Poll,
    parked: &mut HashMap<Token, ParkedConnection<'a>>,
    next_token: &mut usize,
    active: &'a AtomicUsize,
    limit: usize,
    job_tx: &mpsc::Sender<WorkerJob<'a>>,
) {
    if Instant::now() >= idle_deadline {
        return;
    }
    if conn.reader.get_ref().stream.set_nonblocking(true).is_err() {
        return;
    }
    let mut probe = [0_u8; 1];
    match conn.reader.get_ref().stream.peek(&mut probe) {
        Ok(0) => {
            // Peer already sent clean EOF.
            return;
        }
        Ok(_) => {
            // Next request bytes are already readable; dispatch immediately.
            if conn.reader.get_ref().stream.set_nonblocking(false).is_ok() {
                dispatch_resumed(conn, conn_slot, active, limit, job_tx);
            }
            return;
        }
        Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
        Err(_) => return,
    }
    let Ok(cloned) = conn.reader.get_ref().stream.try_clone() else {
        return;
    };
    let mut mio_stream = MioTcpStream::from_std(cloned);
    let token = next_poll_token(next_token, parked);
    if poll
        .registry()
        .register(&mut mio_stream, token, Interest::READABLE)
        .is_err()
    {
        return;
    }
    parked.insert(
        token,
        ParkedConnection {
            conn,
            mio_stream,
            conn_slot,
            idle_deadline,
        },
    );
}

fn dispatch_resumed<'a>(
    mut conn: ConnectionState,
    conn_slot: ConnectionSlot<'a>,
    active: &'a AtomicUsize,
    limit: usize,
    job_tx: &mpsc::Sender<WorkerJob<'a>>,
) {
    if let Some(slot) = Slot::acquire(active, limit) {
        match job_tx.send(WorkerJob {
            conn,
            _slot: slot,
            conn_slot,
        }) {
            Ok(()) => return,
            Err(err) => {
                let mut job = err.0;
                send_service_unavailable(&mut job.conn.reader.get_mut().stream);
                return;
            }
        }
    }
    send_service_unavailable(&mut conn.reader.get_mut().stream);
}

fn send_service_unavailable(stream: &mut TcpStream) {
    let (status, body) = refusal(503, "HTTP service is busy.", "Retry the request later.");
    if stream
        .set_write_timeout(Some(Duration::from_millis(100)))
        .is_ok()
    {
        let _ = write_response(stream, status, None, &body);
        let _ = stream.shutdown(Shutdown::Write);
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
    send_service_unavailable(&mut stream);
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

enum LineError {
    Eof,
    Invalid,
    TooLong,
}

fn read_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>, limit: u64) -> Result<(), LineError> {
    if limit == 0 {
        return Err(LineError::TooLong);
    }
    let start = bytes.len();
    let count = reader
        .take(limit)
        .read_until(b'\n', bytes)
        .map_err(|_| LineError::Invalid)?;
    if count == 0 {
        return Err(LineError::Eof);
    }
    if bytes[start..].ends_with(b"\r\n") {
        Ok(())
    } else if count as u64 == limit {
        Err(LineError::TooLong)
    } else {
        Err(LineError::Invalid)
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
    let mut framing_budget = MAX_HEAD_BYTES;
    loop {
        line.clear();
        read_line(reader, &mut line, framing_budget).map_err(|err| match err {
            LineError::TooLong => BodyError::TooLarge,
            LineError::Invalid | LineError::Eof => BodyError::Invalid,
        })?;
        framing_budget = framing_budget.saturating_sub(line.len() as u64);
        let raw_size = line[..line.len() - 2]
            .split(|&b| b == b';')
            .next()
            .unwrap_or_default();
        // RFC 9112 §7.1.1 allows BWS (SP / HTAB) before `;` chunk extensions.
        let mut size_end = raw_size.len();
        while size_end > 0 && matches!(raw_size[size_end - 1], b' ' | b'\t') {
            size_end -= 1;
        }
        let size = &raw_size[..size_end];
        if size.is_empty() || !size.iter().all(u8::is_ascii_hexdigit) {
            return Err(BodyError::Invalid);
        }
        let size = std::str::from_utf8(size).map_err(|_| BodyError::Invalid)?;
        let length = u64::from_str_radix(size, 16).map_err(|_| BodyError::TooLarge)?;
        if length > limit - body.len() as u64 {
            return Err(BodyError::TooLarge);
        }
        if length == 0 {
            loop {
                line.clear();
                read_line(reader, &mut line, framing_budget).map_err(|err| match err {
                    LineError::TooLong => BodyError::TooLarge,
                    LineError::Invalid | LineError::Eof => BodyError::Invalid,
                })?;
                framing_budget = framing_budget.saturating_sub(line.len() as u64);
                if line == b"\r\n" {
                    return Ok(());
                }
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
        if framing_budget < 2 {
            return Err(BodyError::TooLarge);
        }
        framing_budget -= 2;
    }
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        413 => "Content Too Large",
        417 => "Expectation Failed",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    response: &HttpResponse,
    request_id: Option<&str>,
    elapsed_ms: f64,
    keepalive_idle_timeout: Duration,
) -> io::Result<()> {
    let status = response.status;
    let reason = status_reason(status);
    let auth = if status == 401 {
        "WWW-Authenticate: Bearer\r\n"
    } else {
        ""
    };
    let allow_header = response
        .allow
        .map(|methods| format!("Allow: {methods}\r\n"))
        .unwrap_or_default();
    let retry_header = response
        .retry_after
        .map(|secs| format!("Retry-After: {secs}\r\n"))
        .unwrap_or_default();
    let mcp_header = if response.mcp_protocol {
        format!("MCP-Protocol-Version: {}\r\n", mcp::PROTOCOL_VERSION)
    } else {
        String::new()
    };
    let req_id_header = request_id
        .map(|id| format!("X-Request-Id: {id}\r\n"))
        .unwrap_or_default();
    let connection = if response.keep_alive {
        format!(
            "Connection: keep-alive\r\nKeep-Alive: timeout={}, max={MAX_KEEPALIVE_REQUESTS}\r\n",
            keepalive_idle_timeout.as_secs()
        )
    } else {
        "Connection: close\r\n".to_owned()
    };
    let (content_type, body_bytes): (Option<&str>, Vec<u8>) = match &response.body {
        ResponseBody::Json(value) => (
            Some("application/json"),
            serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
        ),
        ResponseBody::Text(text) => (Some("text/plain; charset=utf-8"), text.as_bytes().to_vec()),
        ResponseBody::Empty => (None, Vec::new()),
    };
    let content_type_header = content_type
        .map(|ct| format!("Content-Type: {ct}\r\n"))
        .unwrap_or_default();
    let headers = format!(
        "HTTP/1.1 {status} {reason}\r\n{auth}{allow_header}{retry_header}{mcp_header}{req_id_header}X-Response-Time-Ms: {elapsed_ms:.3}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n{connection}{content_type_header}Content-Length: {}\r\n\r\n",
        body_bytes.len()
    );
    let mut wire = Vec::with_capacity(headers.len() + body_bytes.len());
    wire.extend_from_slice(headers.as_bytes());
    wire.extend_from_slice(&body_bytes);
    stream.write_all(&wire)?;
    Ok(())
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    allow: Option<&str>,
    body: &Value,
) -> io::Result<()> {
    let mut resp = HttpResponse::new(status, body.clone());
    resp.allow = allow.map(|a| match a {
        "GET" => "GET",
        "POST" => "POST",
        _ => "",
    });
    write_http_response(stream, &resp, None, 0.0, DEFAULT_KEEPALIVE_IDLE_TIMEOUT)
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
        server.config.max_body_bytes = 256;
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
        let (response, _, _) = server.route(&mut reader, "POST", "/v1/tools/part.create", &headers);
        assert_eq!(response.status, 200);
        let ResponseBody::Json(json_body) = response.body else {
            panic!("expected JSON response");
        };
        assert_eq!(json_body["ok"], true);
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
                let mut response = String::new();
                match client.read_to_string(&mut response) {
                    Ok(0) => {}
                    Ok(_) => assert!(
                        response.starts_with("HTTP/1.1 408 Request Timeout\r\n"),
                        "expected 408 or closed connection, got {response:?}"
                    ),
                    Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
                    result => assert!(
                        matches!(result, Ok(0)),
                        "expected 408 or closed connection, got {result:?}"
                    ),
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

    fn send_raw(address: SocketAddr, raw: &str) -> String {
        let mut socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let _ = socket.write_all(raw.as_bytes());
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match socket.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(error) => {
                    assert_eq!(
                        error.kind(),
                        io::ErrorKind::ConnectionReset,
                        "send_raw read failed: {error}"
                    );
                    break;
                }
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn credentials_reject_empty_map_and_shop_tenant_token() {
        assert!(Credentials::from_json(b"{}").is_err());

        let dir = tempfile::tempdir().unwrap();
        let shop = TenantId::parse("shop").unwrap();
        let hub = Hub::open(dir.path()).with_shop(shop);
        let creds =
            Credentials::from_json(br#"{"shop-tok":{"tenant":"shop","actor":"a"}}"#).unwrap();
        let err = HttpServer::bind("127.0.0.1:0", &hub, creds).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(err.to_string().contains("shop"));
    }

    #[test]
    fn transient_accept_errors_do_not_terminate_serve_connections() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                let injected = std::iter::once(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "transient",
                )))
                .chain(server.listener.incoming().take(1));
                server.serve_connections(injected, MAX_WORKERS).unwrap();
            });
            assert_eq!(status(&mut send(address, "GET /v1/tools", "\r\n")), 200);
        });
    }

    #[test]
    fn chunked_framing_limits_amplification_and_accepts_bws_before_extensions() {
        let mut out = Vec::new();
        let mut valid_bws = &b"2 \t;ext=1\r\n{}\r\n0 ;end\r\n\r\n"[..];
        assert!(read_chunks(&mut valid_bws, &mut out, 16).is_ok());
        assert_eq!(out, b"{}");

        // Many tiny 0-extension lines exceeding MAX_HEAD_BYTES must be rejected as TooLarge.
        let mut huge_framing = String::new();
        for _ in 0..400 {
            huge_framing.push_str("1;");
            huge_framing.push_str(&"x".repeat(60));
            huge_framing.push_str("\r\na\r\n");
        }
        huge_framing.push_str("0\r\n\r\n");
        let mut reader = huge_framing.as_bytes();
        let mut body = Vec::new();
        assert!(matches!(
            read_chunks(&mut reader, &mut body, 10_000),
            Err(BodyError::TooLarge)
        ));
    }

    /// A request read to its end can still be followed by bytes the client
    /// sends later. Closing with them unread resets the connection, which can
    /// discard the answer, so the server drains before it closes.
    #[test]
    fn trailing_bytes_after_a_complete_request_do_not_lose_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(server.listener.incoming().take(1), MAX_WORKERS)
                    .unwrap();
            });
            let mut socket = TcpStream::connect(address).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write!(
                socket,
                "GET /v1/tools HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\n\r\n"
            )
            .unwrap();
            // Let the server answer and close its side before the stray bytes,
            // well inside its 250 ms linger.
            thread::sleep(Duration::from_millis(30));
            let _ = socket.write_all(b"GET /v1/tools HTTP/1.1\r\n\r\n");
            thread::sleep(Duration::from_millis(20));
            let mut out = Vec::new();
            let read = socket.read_to_end(&mut out);
            let text = String::from_utf8_lossy(&out);
            assert!(read.is_ok(), "{read:?} after {} bytes", out.len());
            assert!(text.starts_with("HTTP/1.1 200"), "{text}");
            assert!(text.contains("\"tools\""), "{text}");
        });
    }

    #[test]
    fn http_protocol_status_codes_headers_and_storage_errors() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();

        let (unknown, too_big_head, wrong_tools, wrong_call, no_host, with_query, internal_err) =
            thread::scope(|scope| {
                scope.spawn(|| {
                    server
                        .serve_connections(server.listener.incoming().take(7), MAX_WORKERS)
                        .unwrap();
                });

                let unknown = send_raw(
                    address,
                    &format!(
                        "POST /v1/tools/no.such.tool HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\n"
                    ),
                );
                let big = "a".repeat(MAX_HEAD_BYTES as usize + 64);
                let too_big_head = send_raw(
                    address,
                    &format!(
                        "GET /v1/tools HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\nX-Big: {big}\r\n\r\n"
                    ),
                );
                let wrong_tools = send_raw(
                    address,
                    &format!(
                        "POST /v1/tools HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\nContent-Length: 0\r\n\r\n"
                    ),
                );
                let wrong_call = send_raw(
                    address,
                    &format!(
                        "GET /v1/tools/capabilities.get HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\n\r\n"
                    ),
                );
                let no_host = send_raw(
                    address,
                    "GET /v1/tools HTTP/1.1\r\nAuthorization: Bearer token\r\n\r\n",
                );
                let with_query = send_raw(
                    address,
                    &format!(
                        "GET /v1/tools?foo=bar HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\n\r\n"
                    ),
                );
                let buyer_dir = dir.path().join("buyer");
                std::fs::create_dir_all(&buyer_dir).unwrap();
                std::fs::write(buyer_dir.join("events.head"), b"corrupt-head\n").unwrap();
                let internal_err = send_raw(
                    address,
                    &format!(
                        "POST /v1/tools/part.list HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\nContent-Length: 2\r\n\r\n{{}}"
                    ),
                );

                (
                    unknown,
                    too_big_head,
                    wrong_tools,
                    wrong_call,
                    no_host,
                    with_query,
                    internal_err,
                )
            });

        assert!(
            unknown.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{unknown}"
        );
        assert!(
            too_big_head.starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"),
            "{too_big_head}"
        );
        assert!(
            wrong_tools.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"),
            "{wrong_tools}"
        );
        assert!(wrong_tools.contains("Allow: GET\r\n"), "{wrong_tools}");
        assert!(
            wrong_call.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"),
            "{wrong_call}"
        );
        assert!(wrong_call.contains("Allow: POST\r\n"), "{wrong_call}");
        assert!(
            no_host.starts_with("HTTP/1.1 400 Bad Request\r\n"),
            "{no_host}"
        );
        assert!(
            with_query.starts_with("HTTP/1.1 200 OK\r\n"),
            "{with_query}"
        );
        assert!(
            with_query.contains("X-Content-Type-Options: nosniff\r\n"),
            "{with_query}"
        );
        assert!(
            with_query.contains("Cache-Control: no-store\r\n"),
            "{with_query}"
        );
        assert!(
            internal_err.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "{internal_err}"
        );
    }

    #[test]
    fn a_refusal_sent_before_the_body_is_read_still_reaches_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let rounds = 20;
        // More than the server reads in one go, so part of it is still unread
        // when the server has refused the unknown tool and is ready to close.
        let body = "x".repeat(64 * 1024);
        let lost: Vec<String> = thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(server.listener.incoming().take(rounds), MAX_WORKERS)
                    .unwrap()
            });
            (0..rounds)
                .filter_map(|round| {
                    let mut socket = TcpStream::connect(address).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let _ = write!(socket, "POST /v1/tools/no.such.tool HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer token\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                    thread::sleep(Duration::from_millis(20));
                    let mut response = String::new();
                    let read = socket.read_to_string(&mut response);
                    (read.is_err() || !response.starts_with("HTTP/1.1 404 "))
                        .then(|| format!("round {round}: {read:?} {:?}", response.get(..20)))
                })
                .collect()
        });
        assert!(lost.is_empty(), "{lost:#?}");
    }

    #[test]
    fn http_keep_alive_serves_multiple_requests_on_one_socket() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let mut server = server(&hub);
        server.config.max_body_bytes = 1024;
        let address = server.local_addr().unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                // Accept exactly ONE TCP connection and serve 3 requests over it.
                server
                    .serve_connections(server.listener.incoming().take(1), MAX_WORKERS)
                    .unwrap();
            });
            let mut socket = TcpStream::connect(address).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());

            let read_resp = |reader: &mut BufReader<TcpStream>| -> (u16, String, String) {
                let mut status_line = String::new();
                reader.read_line(&mut status_line).unwrap();
                let code: u16 = status_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut conn = String::new();
                let mut len = 0_usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            len = v.trim().parse().unwrap();
                        } else if k.eq_ignore_ascii_case("connection") {
                            conn = v.trim().to_ascii_lowercase();
                        }
                    }
                }
                let mut body = vec![0_u8; len];
                reader.read_exact(&mut body).unwrap();
                (code, conn, String::from_utf8(body).unwrap())
            };

            write!(
                socket,
                "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\n\r\n"
            )
            .unwrap();
            let (st1, conn1, body1) = read_resp(&mut reader);
            assert_eq!(st1, 200);
            assert_eq!(conn1, "keep-alive");
            assert!(body1.contains("\"ok\""));

            write!(
                socket,
                "GET /v1/tools HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\nAuthorization: Bearer token\r\n\r\n"
            )
            .unwrap();
            let (st2, conn2, body2) = read_resp(&mut reader);
            assert_eq!(st2, 200);
            assert_eq!(conn2, "keep-alive");
            assert!(body2.contains("\"tools\""));

            let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"keepalive-test","version":"1.0"}}}"#;
            write!(
                socket,
                "POST /mcp HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer token\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{init}",
                init.len()
            )
            .unwrap();
            let (st3, conn3, body3) = read_resp(&mut reader);
            assert_eq!(st3, 200);
            assert_eq!(conn3, "close");
            assert!(body3.contains("2025-06-18"));
        });
    }

    fn read_http_resp(reader: &mut BufReader<TcpStream>) -> (u16, HashMap<String, String>, String) {
        let mut status_line = String::new();
        reader.read_line(&mut status_line).unwrap();
        let code: u16 = status_line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let mut headers = HashMap::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
            }
        }
        let len: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let mut body = vec![0_u8; len];
        reader.read_exact(&mut body).unwrap();
        (code, headers, String::from_utf8(body).unwrap())
    }

    #[test]
    fn idle_keep_alive_sockets_beyond_max_workers_do_not_cause_503_and_remain_reusable() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let credentials =
            Credentials::from_json(br#"{"token":{"tenant":"buyer","actor":"agent"}}"#).unwrap();
        let config = HttpConfig {
            max_workers: 8,
            max_connections: 64,
            ..HttpConfig::default()
        };
        let server =
            HttpServer::bind_with_config("127.0.0.1:0", &hub, credentials, config).unwrap();
        let address = server.local_addr().unwrap();
        let idle_count = 32_usize;

        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(
                        server.listener.incoming().take(idle_count + 1),
                        server.config.max_workers,
                    )
                    .unwrap();
            });

            let mut idle_sockets = Vec::with_capacity(idle_count);
            for _ in 0..idle_count {
                let mut socket = TcpStream::connect(address).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                write!(
                    socket,
                    "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\n\r\n"
                )
                .unwrap();
                let mut reader = BufReader::new(socket);
                let (code, headers, body) = read_http_resp(&mut reader);
                assert_eq!(code, 200);
                assert_eq!(
                    headers.get("connection").map(String::as_str),
                    Some("keep-alive")
                );
                assert_eq!(
                    headers.get("keep-alive").map(String::as_str),
                    Some("timeout=10, max=64")
                );
                assert!(body.contains("\"ok\""));
                idle_sockets.push(reader);
            }

            // All 32 idle sockets remain open (> max_workers=8); a new client must still get 200 OK.
            assert_eq!(status(&mut send(address, "GET /v1/tools", "\r\n")), 200);

            // Each idle socket can send another request on the same TCP connection.
            for reader in &mut idle_sockets {
                write!(
                    reader.get_mut(),
                    "GET /v1/tools HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer token\r\n\r\n"
                )
                .unwrap();
                let (code, headers, body) = read_http_resp(reader);
                assert_eq!(code, 200);
                assert_eq!(headers.get("connection").map(String::as_str), Some("close"));
                assert!(body.contains("\"tools\""));
            }
        });
    }

    #[test]
    fn parked_idle_keep_alive_sockets_close_after_idle_timeout_without_blocking_workers() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let credentials =
            Credentials::from_json(br#"{"token":{"tenant":"buyer","actor":"agent"}}"#).unwrap();
        let config = HttpConfig {
            max_workers: 2,
            max_connections: 32,
            keepalive_idle_timeout: Duration::from_millis(150),
            ..HttpConfig::default()
        };
        let server =
            HttpServer::bind_with_config("127.0.0.1:0", &hub, credentials, config).unwrap();
        let address = server.local_addr().unwrap();
        let idle_count = 8_usize;

        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(
                        server.listener.incoming().take(idle_count + 1),
                        server.config.max_workers,
                    )
                    .unwrap();
            });

            let mut idle_sockets = Vec::with_capacity(idle_count);
            for _ in 0..idle_count {
                let mut socket = TcpStream::connect(address).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                write!(
                    socket,
                    "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\n\r\n"
                )
                .unwrap();
                let mut reader = BufReader::new(socket);
                let (code, _, _) = read_http_resp(&mut reader);
                assert_eq!(code, 200);
                idle_sockets.push(reader);
            }

            // Workers are not blocked by the 8 parked sockets.
            assert_eq!(status(&mut send(address, "GET /v1/tools", "\r\n")), 200);

            // Wait for the poller to close all parked idle sockets after keepalive_idle_timeout.
            for reader in &mut idle_sockets {
                let mut buf = [0_u8; 16];
                let res = reader.read(&mut buf);
                assert!(
                    matches!(res, Ok(0))
                        || matches!(&res, Err(e) if e.kind() == io::ErrorKind::ConnectionReset),
                    "expected idle socket to close after timeout, got {res:?}"
                );
            }
        });
    }

    #[test]
    fn max_connections_limit_rejects_excess_connections_with_503() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let credentials =
            Credentials::from_json(br#"{"token":{"tenant":"buyer","actor":"agent"}}"#).unwrap();
        let config = HttpConfig {
            max_workers: 2,
            max_connections: 4,
            ..HttpConfig::default()
        };
        let server =
            HttpServer::bind_with_config("127.0.0.1:0", &hub, credentials, config).unwrap();
        let address = server.local_addr().unwrap();

        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(
                        server.listener.incoming().take(5),
                        server.config.max_workers,
                    )
                    .unwrap();
            });

            let mut idle_sockets = Vec::new();
            for _ in 0..4 {
                let mut socket = TcpStream::connect(address).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                write!(
                    socket,
                    "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\n\r\n"
                )
                .unwrap();
                let mut reader = BufReader::new(socket);
                let (code, _, _) = read_http_resp(&mut reader);
                assert_eq!(code, 200);
                idle_sockets.push(reader);
            }

            // 5th connection exceeds max_connections = 4 and must receive 503.
            let rejected = send_raw(
                address,
                &format!(
                    "GET /v1/tools HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nAuthorization: Bearer token\r\n\r\n"
                ),
            );
            assert!(
                rejected.starts_with("HTTP/1.1 503 Service Unavailable\r\n"),
                "expected 503, got {rejected:?}"
            );

            // Drop idle sockets so the poller sees clean EOF and exits cleanly.
            drop(idle_sockets);
        });
    }

    #[test]
    fn pipelined_keep_alive_requests_and_custom_timeout_header_work() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let credentials =
            Credentials::from_json(br#"{"token":{"tenant":"buyer","actor":"agent"}}"#).unwrap();
        let config = HttpConfig {
            max_workers: 2,
            max_connections: 16,
            keepalive_idle_timeout: Duration::from_secs(25),
            ..HttpConfig::default()
        };
        let server =
            HttpServer::bind_with_config("127.0.0.1:0", &hub, credentials, config).unwrap();
        let address = server.local_addr().unwrap();

        thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(
                        server.listener.incoming().take(1),
                        server.config.max_workers,
                    )
                    .unwrap();
            });

            let mut socket = TcpStream::connect(address).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            // Send two requests back-to-back in a single write so the second is
            // already buffered in BufReader when the first finishes.
            let pipelined = format!(
                "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\n\r\n\
                 GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(pipelined.as_bytes()).unwrap();
            let mut reader = BufReader::new(socket);

            let (code1, headers1, _) = read_http_resp(&mut reader);
            assert_eq!(code1, 200);
            assert_eq!(
                headers1.get("keep-alive").map(String::as_str),
                Some("timeout=25, max=64")
            );

            let (code2, headers2, _) = read_http_resp(&mut reader);
            assert_eq!(code2, 200);
            assert_eq!(
                headers2.get("connection").map(String::as_str),
                Some("close")
            );
        });
    }
}
