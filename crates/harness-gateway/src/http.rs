//! Authenticated HTTP access to the tool registry. Each bearer token names a
//! tenant, an actor and, for staff, a role; nothing in a request can change them.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use harness_core::auth::{AuthRole, DEFAULT_TRIAL_TTL_MS};
use harness_core::{ActorId, Digest, Error, Hub, TenantId, ToolResult};
use serde_json::{json, Value};

use crate::discovery;
use crate::mcp;
use crate::registry::tool_list;
use crate::{call, has_tool, CallError, Identity, MAX_REQUEST_BYTES};

pub const DEFAULT_MAX_BODY_BYTES: u64 = MAX_REQUEST_BYTES;
pub const DEFAULT_MAX_WORKERS: usize = 64;
/// How many connections one client address may hold open at once.
pub const DEFAULT_MAX_CONNECTIONS_PER_ADDRESS: usize = 8;
#[cfg(test)]
const MAX_WORKERS: usize = 16;
const MAX_HEAD_BYTES: u64 = 16 * 1024;
const MAX_KEEPALIVE_REQUESTS: usize = 64;
/// How long a whole request, head and body, may take to arrive.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a request's head may take to arrive, counted from when the
/// server starts waiting for it. On a kept-alive connection this is also
/// how long the connection may sit idle between requests.
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
/// After answering, how long and how much of an unread request the server
/// still takes in before it closes the connection.
const LINGER: Duration = Duration::from_millis(250);
const LINGER_BYTES: usize = 1024 * 1024;
const DEFAULT_TRIAL_REGISTRATIONS_PER_MINUTE: u32 = 30;
/// Trial sign-ups one client address may make in an hour.
pub const DEFAULT_TRIAL_REGISTRATIONS_PER_ADDRESS_PER_HOUR: u32 = 5;
/// Calls a trial token may make in a minute.
pub const DEFAULT_TRIAL_RATE_LIMIT_PER_MINUTE: u32 = 60;
/// What a trial tenant may store, in bytes, before calls that write are refused.
pub const DEFAULT_TRIAL_STORAGE_QUOTA_BYTES: u64 = 16 * 1024 * 1024;
/// How long a trial tenant's state stays in memory after its last call.
const TRIAL_IDLE_EVICTION: Duration = Duration::from_secs(10 * 60);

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
    /// Rate limit for `POST /v1/tokens/trial` across all callers (default
    /// 30/min): a ceiling behind the per-address limit.
    pub trial_registrations_per_minute: u32,
    /// Trial sign-ups one client address may make in an hour (default 5).
    /// An IPv6 client is counted by its /64.
    pub trial_registrations_per_address_per_hour: u32,
    /// Calls one trial token may make in a minute (default 60), whatever
    /// `rate_limit_per_minute` says.
    pub trial_rate_limit_per_minute: u32,
    /// What a trial tenant may store, in bytes (default 16 MiB). A call that
    /// writes is refused once the tenant has stored this much, and a trial
    /// request body may be no larger.
    pub trial_storage_quota_bytes: u64,
    /// How long a trial tenant's state stays in memory after its last call.
    pub trial_idle_eviction: Duration,
    /// Expiration TTL for self-registered trial tokens in milliseconds.
    pub trial_ttl_ms: u64,
    /// Whether to authenticate bearer tokens against the hub's append-only
    /// auth registry (`lsh auth issue`). Disabled automatically when a
    /// single-tenant server runs an unsandboxed design/assembly worker.
    pub allow_hub_tokens: bool,
    /// How many connections one client address may hold open at once. An
    /// IPv6 client is counted by its /64 network. A trusted proxy's own
    /// connections count only towards `max_workers`.
    pub max_connections_per_address: usize,
    /// Addresses of reverse proxies in front of the server. Their
    /// connections are not limited per address, since they carry many
    /// clients' requests.
    pub trusted_proxies: Vec<IpAddr>,
    /// How long a request's head may take to arrive, and how long a kept-alive
    /// connection may sit idle.
    pub header_timeout: Duration,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            max_workers: DEFAULT_MAX_WORKERS,
            rate_limit_per_minute: None,
            public_url: None,
            access_log: false,
            allow_trial_registration: false,
            trial_registrations_per_minute: DEFAULT_TRIAL_REGISTRATIONS_PER_MINUTE,
            trial_registrations_per_address_per_hour:
                DEFAULT_TRIAL_REGISTRATIONS_PER_ADDRESS_PER_HOUR,
            trial_rate_limit_per_minute: DEFAULT_TRIAL_RATE_LIMIT_PER_MINUTE,
            trial_storage_quota_bytes: DEFAULT_TRIAL_STORAGE_QUOTA_BYTES,
            trial_idle_eviction: TRIAL_IDLE_EVICTION,
            trial_ttl_ms: DEFAULT_TRIAL_TTL_MS,
            allow_hub_tokens: true,
            max_connections_per_address: DEFAULT_MAX_CONNECTIONS_PER_ADDRESS,
            trusted_proxies: Vec::new(),
            header_timeout: HEADER_TIMEOUT,
        }
    }
}

struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
}

/// A token bucket for each key: `capacity` calls at once, refilled evenly
/// over `period`.
struct RateLimiter<K> {
    capacity: f64,
    refill_per_sec: f64,
    buckets: Mutex<Buckets<K>>,
}

struct Buckets<K> {
    map: HashMap<K, TokenBucket>,
    /// When the map grows to this many keys, keys whose buckets have
    /// refilled are dropped: a full bucket is the same as a new one.
    prune_at: usize,
}

/// The fewest keys a limiter holds before it drops refilled buckets.
const PRUNE_AT: usize = 1024;

impl<K: std::hash::Hash + Eq + Clone> RateLimiter<K> {
    fn per_minute(count: u32) -> Self {
        Self::new(count, Duration::from_secs(60))
    }

    fn new(capacity: u32, period: Duration) -> Self {
        let capacity = f64::from(capacity.max(1));
        Self {
            capacity,
            refill_per_sec: capacity / period.as_secs_f64().max(1.0),
            buckets: Mutex::new(Buckets {
                map: HashMap::new(),
                prune_at: PRUNE_AT,
            }),
        }
    }

    /// Returns `Ok(())` if a token was consumed, or `Err(retry_after_secs)` when limited.
    fn allow(&self, key: &K) -> Result<(), u64> {
        let now = Instant::now();
        // Nothing that holds the lock can panic, so a poisoned lock still
        // holds correct buckets.
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        if buckets.map.len() >= buckets.prune_at {
            let (capacity, rate) = (self.capacity, self.refill_per_sec);
            buckets.map.retain(|_, bucket| {
                let elapsed = now.saturating_duration_since(bucket.last_refill);
                bucket.tokens + elapsed.as_secs_f64() * rate < capacity
            });
            buckets.prune_at = buckets.map.len().saturating_mul(2).max(PRUNE_AT);
        }
        let bucket = buckets
            .map
            .entry(key.clone())
            .or_insert_with(|| TokenBucket {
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

    #[cfg(test)]
    fn keys(&self) -> usize {
        self.buckets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .map
            .len()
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
    rate_limiter: Option<RateLimiter<Digest>>,
    /// Trial sign-ups from all addresses together.
    trial_limiter: RateLimiter<()>,
    /// Trial sign-ups by client address.
    trial_address_limiter: RateLimiter<IpAddr>,
    /// Calls by trial token.
    trial_call_limiter: RateLimiter<Digest>,
    /// When each trial tenant last made a call, and when idle ones were last
    /// let go of.
    trial_activity: Mutex<TrialActivity>,
    request_counter: AtomicU64,
}

struct TrialActivity {
    last_call: HashMap<TenantId, Instant>,
    last_sweep: Instant,
}

/// Who a bearer token names.
struct Caller {
    digest: Digest,
    identity: Identity,
    trial: bool,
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
        if config.max_connections_per_address == 0
            || config.header_timeout.is_zero()
            || config.trial_registrations_per_address_per_hour == 0
            || config.trial_rate_limit_per_minute == 0
            || config.trial_storage_quota_bytes == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid HTTP connection limit, header timeout or trial limit",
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
            .map(RateLimiter::per_minute);
        let trial_limiter = RateLimiter::per_minute(config.trial_registrations_per_minute);
        let trial_address_limiter = RateLimiter::new(
            config.trial_registrations_per_address_per_hour,
            Duration::from_secs(3600),
        );
        let trial_call_limiter = RateLimiter::per_minute(config.trial_rate_limit_per_minute);
        Ok(Self {
            listener,
            hub,
            credentials,
            config,
            rate_limiter,
            trial_limiter,
            trial_address_limiter,
            trial_call_limiter,
            trial_activity: Mutex::new(TrialActivity {
                last_call: HashMap::new(),
                last_sweep: Instant::now(),
            }),
            request_counter: AtomicU64::new(1),
        })
    }

    /// Resolves a bearer token against static credentials first, then against
    /// the hub's live append-only auth registry (hot-reloaded via `TailRead::Delta`).
    fn authenticate(&self, headers: &[httparse::Header<'_>]) -> Option<Caller> {
        let digest = extract_bearer_digest(headers)?;
        if let Some(identity) = self.credentials.identify(&digest) {
            return Some(Caller {
                digest,
                identity,
                trial: false,
            });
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
        let identity = if record.trial {
            identity.with_storage_quota(self.config.trial_storage_quota_bytes)
        } else {
            identity
        };
        Some(Caller {
            digest,
            identity,
            trial: record.trial,
        })
    }

    /// Notes a trial tenant's call, and lets go of the state of trial
    /// tenants idle for `trial_idle_eviction`. Looked over at most once a
    /// minute (more often when the eviction time is shorter).
    fn note_trial_call(&self, tenant: Option<&TenantId>) {
        let now = Instant::now();
        let idle = self.config.trial_idle_eviction;
        let mut activity = self
            .trial_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(tenant) = tenant {
            activity.last_call.insert(tenant.clone(), now);
        }
        if now.saturating_duration_since(activity.last_sweep) < idle.min(Duration::from_secs(60)) {
            return;
        }
        activity.last_sweep = now;
        // A tenant still in use is kept, and looked at again next time.
        activity.last_call.retain(|tenant, last| {
            now.saturating_duration_since(*last) < idle || !self.hub.release_cached_state(tenant)
        });
    }

    /// The client's address: the peer's, or, when the peer is a trusted
    /// proxy, the last address in its `X-Forwarded-For` (the one the proxy
    /// saw). A missing or unreadable header leaves the proxy's own address.
    fn client_address(&self, peer: IpAddr, headers: &[httparse::Header<'_>]) -> IpAddr {
        let peer = canonical(peer);
        let trusted = self
            .config
            .trusted_proxies
            .iter()
            .any(|proxy| canonical(*proxy) == peer);
        if !trusted {
            return peer;
        }
        header(headers, "X-Forwarded-For")
            .ok()
            .flatten()
            .and_then(|list| list.rsplit(',').next())
            .and_then(|last| last.trim().parse::<IpAddr>().ok())
            .map_or(peer, canonical)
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
        let addressed = connections.into_iter().map(|connection| {
            connection.and_then(|stream| {
                let peer = stream.peer_addr()?.ip();
                Ok((stream, peer))
            })
        });
        self.serve_addressed(addressed, limit)
    }

    /// Serves connections, each with the address it came from. At most
    /// `limit` are open at once, and at most `max_connections_per_address`
    /// from one client address; any more are answered 503 and closed at
    /// once, so the accept loop never waits on them.
    fn serve_addressed(
        &self,
        connections: impl IntoIterator<Item = io::Result<(TcpStream, IpAddr)>>,
        limit: usize,
    ) -> io::Result<()> {
        let admission = Admission::new(limit, self.config.max_connections_per_address);
        thread::scope(|scope| {
            for connection in connections {
                let (stream, peer) = match connection {
                    Ok(connection) => connection,
                    // A connection already gone before its address was read
                    // is dropped like a transient accept error.
                    Err(error)
                        if is_transient_accept_error(&error)
                            || error.kind() == io::ErrorKind::NotConnected =>
                    {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let limited = self.connection_key(peer);
                dispatch(stream, &admission, limited, |stream, slot| {
                    thread::Builder::new().spawn_scoped(scope, move || {
                        let _slot = slot;
                        self.respond(stream, peer);
                    })?;
                    Ok(())
                });
            }
            Ok(())
        })
    }

    /// The key a connection from `peer` is counted under, or `None` for a
    /// trusted proxy, whose connections count only towards the total.
    fn connection_key(&self, peer: IpAddr) -> Option<IpAddr> {
        let peer = canonical(peer);
        if self
            .config
            .trusted_proxies
            .iter()
            .any(|proxy| canonical(*proxy) == peer)
        {
            return None;
        }
        Some(address_key(peer))
    }

    /// Handles at most one connection, for tests. Do not call it while `serve`
    /// or another `serve_next` runs: they would share how the listener blocks,
    /// and one of them could wait for ever.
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

    fn respond(&self, stream: TcpStream, peer: IpAddr) {
        self.respond_connection(stream, peer, true);
    }

    fn respond_before(&self, stream: TcpStream, deadline: Instant) {
        let Ok(peer) = stream.peer_addr() else {
            return;
        };
        self.respond_single(stream, peer.ip(), deadline);
    }

    fn respond_single(&self, stream: TcpStream, peer: IpAddr, deadline: Instant) {
        if stream.set_write_timeout(Some(IO_TIMEOUT)).is_err() {
            return;
        }
        let mut reader = BufReader::new(RequestReader {
            stream,
            deadline,
            head_deadline: None,
            expired: false,
            body_read: false,
        });
        let started = Instant::now();
        let outcome = self.read_request(&mut reader, peer, false, false);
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
                let _ = write_http_response(stream, &resp, None, elapsed_ms);
            }
        } else if let Some(handled) = outcome {
            let _ = write_http_response(
                stream,
                &handled.response,
                Some(&handled.request_id),
                elapsed_ms,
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

    fn respond_connection(&self, stream: TcpStream, peer: IpAddr, allow_keep_alive: bool) {
        let _ = stream.set_nodelay(true);
        if stream.set_write_timeout(Some(IO_TIMEOUT)).is_err() {
            return;
        }
        let mut reader = BufReader::new(RequestReader {
            stream,
            deadline: Instant::now() + IO_TIMEOUT,
            head_deadline: None,
            expired: false,
            body_read: false,
        });
        let mut served = 0_usize;
        let mut last_expired = false;
        while served < MAX_KEEPALIVE_REQUESTS {
            reader.get_mut().deadline = Instant::now() + IO_TIMEOUT;
            reader.get_mut().expired = false;
            let started = Instant::now();
            let can_keep_alive = allow_keep_alive && served + 1 < MAX_KEEPALIVE_REQUESTS;
            let outcome = self.read_request(&mut reader, peer, can_keep_alive, served > 0);
            let expired = reader.get_ref().expired;
            last_expired = expired;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            if expired {
                if served == 0 {
                    let stream = &mut reader.get_mut().stream;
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
                        let _ = write_http_response(stream, &resp, None, elapsed_ms);
                    }
                }
                break;
            }
            let Some(handled) = outcome else {
                // Clean EOF on idle keep-alive socket.
                break;
            };
            let keep_alive = handled.response.keep_alive.is_some();
            let stream = &mut reader.get_mut().stream;
            if write_http_response(
                stream,
                &handled.response,
                Some(&handled.request_id),
                elapsed_ms,
            )
            .is_err()
            {
                break;
            }
            self.maybe_log(&handled, elapsed_ms);
            served += 1;
            if !keep_alive {
                break;
            }
        }
        let stream = &mut reader.get_mut().stream;
        let _ = stream.shutdown(Shutdown::Write);
        if !last_expired {
            discard_unread(stream);
        }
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
        peer: IpAddr,
        allow_keep_alive: bool,
        allow_clean_eof: bool,
    ) -> Option<HandledRequest> {
        // The head must arrive within the header timeout; the body then has
        // what is left of the whole request's deadline.
        reader.get_mut().head_deadline = Some(Instant::now() + self.config.header_timeout);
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
        reader.get_mut().head_deadline = None;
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
        // The body's length must be read one way only. A request that names
        // it two ways, or in a way this server does not read, is refused and
        // its connection closed: a proxy in front may have read it the other
        // way, and the rest of the stream can no longer be trusted.
        let framing = match framing(request.headers) {
            Ok(Framing::Chunked) if request.version != Some(1) => None,
            Ok(framing) => Some(framing),
            Err(()) => None,
        };
        let Some(framing) = framing else {
            return Some(HandledRequest::anonymous(
                request_id,
                method,
                path,
                HttpResponse::from_tuple(bad_request()),
            ));
        };
        reader.get_mut().body_read = false;
        let client_wants_keep_alive = header(request.headers, "Connection")
            .ok()
            .flatten()
            .is_some_and(|v| {
                v.split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("keep-alive"))
            });
        let wants_keep_alive =
            allow_keep_alive && request.version == Some(1) && client_wants_keep_alive;
        let client = self.client_address(peer, request.headers);
        let (mut response, tenant, actor) =
            self.route(reader, client, method, path, request.headers);
        // The socket stays open only for a request handled without an error
        // whose body, if it had one, was read to its end. A body a route did
        // not read is never parsed as the next request: the connection closes.
        let body_done = framing == Framing::Empty || reader.get_ref().body_read;
        if wants_keep_alive && response.status < 400 && body_done {
            response.keep_alive = Some(self.config.header_timeout.as_secs().max(1));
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
        };
        let (length, chunked) = match framing(headers) {
            Ok(Framing::Empty) => (0, false),
            Ok(Framing::Length(length)) if length <= max_body_bytes => (length, false),
            Ok(Framing::Length(_)) => return Err(too_large()),
            Ok(Framing::Chunked) => (0, true),
            Err(()) => return Err(HttpResponse::from_tuple(bad_request())),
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
                    return Err(HttpResponse::from_tuple(bad_request()));
                }
            }
            _ => {
                return Err(HttpResponse::from_tuple(refusal(
                    417,
                    "Unsupported expectation.",
                    "Use Expect: 100-continue or omit the header.",
                )));
            }
        }
        let mut body = Vec::new();
        let read = if chunked {
            read_chunks(reader, &mut body, max_body_bytes)
        } else {
            read_bytes(reader, &mut body, length)
        };
        match read {
            Ok(()) => {
                reader.get_mut().body_read = true;
                Ok(body)
            }
            Err(BodyError::TooLarge) => Err(too_large()),
            Err(BodyError::Invalid) => Err(HttpResponse::from_tuple(bad_request())),
        }
    }

    fn route_public(
        &self,
        reader: &mut BufReader<RequestReader>,
        client: IpAddr,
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
            | "/oauth/register" => Some(HttpResponse::from_tuple(refusal(
                404,
                "OAuth is not provided by this server.",
                "See GET /.well-known/mcp.json for bearer credential options.",
            ))),
            "/v1/tokens/trial" => {
                if method != "POST" {
                    return Some(
                        HttpResponse::method_not_allowed(
                            "POST",
                            "Trial token issuance requires POST.",
                            "Send POST /v1/tokens/trial with an optional JSON body {\"client_name\": \"...\"}.",
                        ),
                    );
                }
                if !allow_trial {
                    return Some(
                        HttpResponse::from_tuple(refusal(
                            403,
                            "Trial token issuance is disabled on this server.",
                            "Request a bearer credential from shop staff, or launch serve-http with --allow-trial-registration.",
                        )),
                    );
                }
                // Each address has its own limit, so one caller cannot use up
                // the sign-ups of all others; the shared limit stays behind it
                // as a ceiling on all sign-ups together.
                let limited = self
                    .trial_address_limiter
                    .allow(&address_key(client))
                    .map_err(|retry_after| (retry_after, "from this address "))
                    .and_then(|()| {
                        self.trial_limiter
                            .allow(&())
                            .map_err(|retry_after| (retry_after, ""))
                    });
                if let Err((retry_after, whose)) = limited {
                    let mut resp = HttpResponse::from_tuple(refusal(
                        429,
                        &format!("Trial registration rate limit {whose}exceeded."),
                        &format!("Retry after {retry_after} second(s)."),
                    ));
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
        client: IpAddr,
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
                    )),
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
                    )),
                    None,
                    None,
                );
            }
        }
        if let Some(public_resp) = self.route_public(reader, client, method, path, headers) {
            return (public_resp, None, None);
        }
        // Idle trial tenants are let go of whoever calls, so memory is
        // given back even when trial callers stop.
        let caller = self.authenticate(headers);
        self.note_trial_call(
            caller
                .as_ref()
                .filter(|caller| caller.trial)
                .map(|caller| caller.identity.tenant()),
        );
        let Some(Caller {
            digest: token_digest,
            identity,
            trial,
        }) = caller
        else {
            let hint = if self.config.allow_trial_registration {
                "Supply a valid bearer token, call POST /v1/tokens/trial for a proprietary trial token, or inspect GET /.well-known/mcp.json."
            } else {
                "Supply a valid bearer token, or inspect public discovery at GET /.well-known/mcp.json."
            };
            return (
                HttpResponse::from_tuple(refusal(401, "Authentication required.", hint)),
                None,
                None,
            );
        };
        let tenant = Some(identity.tenant().as_str().to_owned());
        let actor = Some(identity.actor().as_str().to_owned());
        // A trial request may be no larger than everything a trial may store.
        let body_limit = if trial {
            self.config
                .max_body_bytes
                .min(self.config.trial_storage_quota_bytes)
        } else {
            self.config.max_body_bytes
        };
        let trial_limit = trial.then_some(&self.trial_call_limiter);
        for limiter in self.rate_limiter.iter().chain(trial_limit) {
            if let Err(retry_after) = limiter.allow(&token_digest) {
                let mut resp = HttpResponse::from_tuple(refusal(
                    429,
                    "Rate limit exceeded for this credential.",
                    &format!("Retry after {retry_after} second(s)."),
                ));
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
                    ),
                    tenant,
                    actor,
                );
            }
            let body = match self.read_body_with_limit(reader, headers, body_limit) {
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
            if let Some(list) = mcp::tool_list_reply(&identity, &request) {
                return (
                    HttpResponse::json_bytes(200, list).with_mcp_protocol(),
                    tenant,
                    actor,
                );
            }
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
                    HttpResponse::json_bytes(200, tool_list(identity.role()).to_vec()),
                    tenant,
                    actor,
                );
            }
            return (
                HttpResponse::method_not_allowed(
                    "GET",
                    "Listing tools requires GET.",
                    "Send GET /v1/tools.",
                ),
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
                    )),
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
                ),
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
                )),
                tenant,
                actor,
            );
        }
        let body = match self.read_body_with_limit(reader, headers, body_limit) {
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
    /// JSON already written out.
    JsonBytes(Vec<u8>),
    Text(String),
    Empty,
}

struct HttpResponse {
    status: u16,
    allow: Option<&'static str>,
    retry_after: Option<u64>,
    mcp_protocol: bool,
    /// Seconds an idle kept-alive connection stays open; `None` closes it.
    keep_alive: Option<u64>,
    body: ResponseBody,
}

impl HttpResponse {
    fn new(status: u16, body: Value) -> Self {
        Self {
            status,
            allow: None,
            retry_after: None,
            mcp_protocol: false,
            keep_alive: None,
            body: ResponseBody::Json(body),
        }
    }

    fn json_bytes(status: u16, bytes: Vec<u8>) -> Self {
        Self {
            body: ResponseBody::JsonBytes(bytes),
            ..Self::empty(status)
        }
    }

    fn plain_text(status: u16, text: String) -> Self {
        Self {
            status,
            allow: None,
            retry_after: None,
            mcp_protocol: false,
            keep_alive: None,
            body: ResponseBody::Text(text),
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            allow: None,
            retry_after: None,
            mcp_protocol: false,
            keep_alive: None,
            body: ResponseBody::Empty,
        }
    }

    fn with_mcp_protocol(mut self) -> Self {
        self.mcp_protocol = true;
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
            keep_alive: None,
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
    /// When the whole request must have arrived.
    deadline: Instant,
    /// While the head is read, when it must have arrived.
    head_deadline: Option<Instant>,
    expired: bool,
    /// Whether the current request's body has been read to its end.
    body_read: bool,
}

/// How a request says the length of its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// No body: neither header, or `Content-Length: 0`.
    Empty,
    Length(u64),
    Chunked,
}

/// Reads the body framing from the headers. Refused (`Err`): both
/// `Content-Length` and `Transfer-Encoding`, either header twice, a length
/// that is not plain digits, and any transfer coding but `chunked` alone.
fn framing(headers: &[httparse::Header<'_>]) -> Result<Framing, ()> {
    match (
        header(headers, "Content-Length")?,
        header(headers, "Transfer-Encoding")?,
    ) {
        (None, None) => Ok(Framing::Empty),
        (Some(length), None)
            if !length.is_empty() && length.bytes().all(|b| b.is_ascii_digit()) =>
        {
            // All digits, so only a number too large for u64 fails: it is
            // larger than any limit, and refused as too large if read.
            match length.parse::<u64>().unwrap_or(u64::MAX) {
                0 => Ok(Framing::Empty),
                length => Ok(Framing::Length(length)),
            }
        }
        (None, Some(coding)) if coding.eq_ignore_ascii_case("chunked") => Ok(Framing::Chunked),
        _ => Err(()),
    }
}

impl RequestReader {
    fn remaining(&mut self) -> io::Result<Duration> {
        let deadline = self
            .head_deadline
            .map_or(self.deadline, |head| head.min(self.deadline));
        let remaining = deadline.saturating_duration_since(Instant::now());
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

/// The connections open now, in all and by client address. A connection
/// comes in only while both counts are under their limits.
struct Admission {
    total: usize,
    per_address: usize,
    open: Mutex<(usize, HashMap<IpAddr, usize>)>,
}

/// Why a connection was not let in.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    /// Every connection the server takes is in use.
    Busy,
    /// The client's address holds as many connections as it may.
    Address,
}

impl Admission {
    fn new(total: usize, per_address: usize) -> Self {
        Self {
            total,
            per_address,
            open: Mutex::new((0, HashMap::new())),
        }
    }

    fn counts(&self) -> MutexGuard<'_, (usize, HashMap<IpAddr, usize>)> {
        // Nothing that holds the lock can panic, so a poisoned lock still
        // holds correct counts.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a place for a connection counted under `address` (`None`: a
    /// trusted proxy, counted only in the total).
    fn admit(&self, address: Option<IpAddr>) -> Result<Slot<'_>, Refused> {
        let mut counts = self.counts();
        let (total, by_address) = &mut *counts;
        if *total >= self.total {
            return Err(Refused::Busy);
        }
        if let Some(address) = address {
            let held = by_address.entry(address).or_insert(0);
            if *held >= self.per_address {
                return Err(Refused::Address);
            }
            *held += 1;
        }
        *total += 1;
        Ok(Slot {
            admission: self,
            address,
        })
    }
}

/// A connection's place, given back when it closes.
struct Slot<'a> {
    admission: &'a Admission,
    address: Option<IpAddr>,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        let mut counts = self.admission.counts();
        let (total, by_address) = &mut *counts;
        *total = total.saturating_sub(1);
        if let Some(address) = self.address {
            if let Some(held) = by_address.get_mut(&address) {
                *held = held.saturating_sub(1);
                if *held == 0 {
                    by_address.remove(&address);
                }
            }
        }
    }
}

/// The key a client address is limited under: the address itself, or for
/// IPv6 its /64 network, since one IPv6 client usually holds a whole /64.
fn address_key(address: IpAddr) -> IpAddr {
    match canonical(address) {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    }
}

/// The address a client is known by: an IPv4 address written as IPv6 is
/// read as IPv4.
fn canonical(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(address, IpAddr::V4),
        IpAddr::V4(_) => address,
    }
}

/// Lets a connection in and starts its handler, or answers 503 at once. The
/// answer is written without waiting: a client that does not read it cannot
/// hold up the accept loop.
fn dispatch<'a>(
    mut stream: TcpStream,
    admission: &'a Admission,
    address: Option<IpAddr>,
    launch: impl FnOnce(TcpStream, Slot<'a>) -> io::Result<()>,
) {
    let (status, body) = match admission.admit(address) {
        Ok(slot) => {
            if stream
                .try_clone()
                .and_then(|worker_stream| launch(worker_stream, slot))
                .is_ok()
            {
                return;
            }
            refusal(503, "HTTP service is busy.", "Retry the request later.")
        }
        Err(Refused::Busy) => refusal(503, "HTTP service is busy.", "Retry the request later."),
        Err(Refused::Address) => refusal(
            503,
            "Too many open connections from this address.",
            &format!(
                "Close idle connections and retry; one address may hold {} at once.",
                admission.per_address
            ),
        ),
    };
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let mut response = HttpResponse::new(status, body);
    response.retry_after = Some(1);
    let _ = write_http_response(&mut stream, &response, None, 0.0);
    let _ = stream.shutdown(Shutdown::Write);
    // What the client has already sent is taken in, without waiting, so that
    // closing does not reset the connection and lose the answer.
    let mut scratch = [0_u8; 8 * 1024];
    for _ in 0..8 {
        if !matches!(stream.read(&mut scratch), Ok(count) if count > 0) {
            break;
        }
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
    let connection = match response.keep_alive {
        Some(idle) => {
            format!("Connection: keep-alive\r\nKeep-Alive: timeout={idle}, max={MAX_KEEPALIVE_REQUESTS}\r\n")
        }
        None => "Connection: close\r\n".to_owned(),
    };
    let (content_type, body_bytes): (Option<&str>, Vec<u8>) = match &response.body {
        ResponseBody::Json(value) => (
            Some("application/json"),
            serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec()),
        ),
        ResponseBody::JsonBytes(bytes) => (Some("application/json"), bytes.clone()),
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
            head_deadline: None,
            expired: false,
            body_read: false,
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
        let client = IpAddr::from([127, 0, 0, 1]);
        let (response, _, _) = server.route(
            &mut reader,
            client,
            "POST",
            "/v1/tools/part.create",
            &headers,
        );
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
        let admission = Admission::new(1, 1);
        let peer = IpAddr::from([203, 0, 113, 7]);
        let client = Some(peer);
        let mut failed = send(address, "GET /v1/tools", "\r\n");
        dispatch(
            server.listener.accept().unwrap().0,
            &admission,
            client,
            |_, _| Err(io::Error::other("spawn failed")),
        );
        assert_eq!(status(&mut failed), 503);
        let mut next = send(address, "GET /v1/tools", "\r\n");
        dispatch(
            server.listener.accept().unwrap().0,
            &admission,
            client,
            |stream, _slot| {
                server.respond(stream, peer);
                Ok(())
            },
        );
        assert_eq!(status(&mut next), 200);
        assert_eq!(*admission.counts(), (0, HashMap::new()));
    }

    /// One address holds at most its share of connections, a trusted proxy
    /// only the total, and an IPv6 client is counted by its /64.
    #[test]
    fn connections_are_limited_in_all_and_by_address() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let mut server = server(&hub);
        server.config.trusted_proxies = vec![IpAddr::from([127, 0, 0, 1])];
        let key = |text: &str| server.connection_key(text.parse().unwrap());
        assert_eq!(key("127.0.0.1"), None);
        assert_eq!(key("::ffff:127.0.0.1"), None);
        assert_eq!(key("::ffff:192.0.2.1"), key("192.0.2.1"));
        assert_eq!(key("2001:db8:1:2::1"), key("2001:db8:1:2:ffff::9"));
        assert_ne!(key("2001:db8:1:2::1"), key("2001:db8:1:3::1"));

        let admission = Admission::new(4, 2);
        let a = key("192.0.2.1");
        let b = key("2001:db8:1:2::1");
        let first = admission.admit(a).unwrap();
        let _second = admission.admit(a).unwrap();
        assert_eq!(admission.admit(a).err(), Some(Refused::Address));
        let _other = admission.admit(b).unwrap();
        let _proxied = admission.admit(key("127.0.0.1")).unwrap();
        assert_eq!(admission.admit(b).err(), Some(Refused::Busy));
        drop(first);
        assert!(admission.admit(a).is_ok());
    }

    /// `X-Forwarded-For` names the client only when a trusted proxy sent it,
    /// and only its last entry, which that proxy wrote, is read.
    #[test]
    fn a_forwarded_address_is_believed_only_from_a_trusted_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let mut server = server(&hub);
        server.config.trusted_proxies = vec![IpAddr::from([127, 0, 0, 1])];
        let client = |peer: &str, forwarded: &str| {
            let headers = [httparse::Header {
                name: "X-Forwarded-For",
                value: forwarded.as_bytes(),
            }];
            server
                .client_address(peer.parse().unwrap(), &headers)
                .to_string()
        };
        assert_eq!(client("192.0.2.1", "198.51.100.7"), "192.0.2.1");
        assert_eq!(client("127.0.0.1", "198.51.100.7"), "198.51.100.7");
        assert_eq!(
            client("::ffff:127.0.0.1", "203.0.113.5, 198.51.100.7"),
            "198.51.100.7"
        );
        assert_eq!(client("127.0.0.1", "::ffff:198.51.100.7"), "198.51.100.7");
        assert_eq!(client("127.0.0.1", "not an address"), "127.0.0.1");
    }

    /// A limiter keyed by caller does not grow without end: once it holds
    /// many keys, the ones whose buckets have refilled are dropped, and a
    /// key still limited stays limited.
    #[test]
    fn a_rate_limiter_drops_refilled_buckets() {
        let limiter = RateLimiter::new(1, Duration::from_secs(1));
        let last = PRUNE_AT - 1;
        for key in 0..last {
            assert!(limiter.allow(&key).is_ok());
        }
        assert!(limiter.allow(&0).is_err());
        thread::sleep(Duration::from_millis(1100));
        assert!(limiter.allow(&last).is_ok());
        assert_eq!(limiter.keys(), PRUNE_AT);
        assert!(limiter.allow(&PRUNE_AT).is_ok());
        assert_eq!(limiter.keys(), 2);
        assert!(limiter.allow(&last).is_err());
    }

    /// Many stalled connections from one address fill only that address's
    /// share: the rest are refused at once, and a request from another
    /// address is answered while they wait.
    #[test]
    fn stalled_connections_from_one_address_do_not_shut_out_another() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let stalled_count = 70;
        let attacker = IpAddr::from([203, 0, 113, 7]);
        let client = IpAddr::from([198, 51, 100, 9]);
        thread::scope(|scope| {
            scope.spawn(|| {
                let incoming = server
                    .listener
                    .incoming()
                    .take(stalled_count + 1)
                    .enumerate()
                    .map(|(index, connection)| {
                        let from = if index < stalled_count {
                            attacker
                        } else {
                            client
                        };
                        connection.map(|stream| (stream, from))
                    });
                server.serve_addressed(incoming, MAX_WORKERS).unwrap()
            });
            let started = Instant::now();
            let mut stalled: Vec<BufReader<TcpStream>> = (0..stalled_count)
                .map(|_| {
                    let socket = TcpStream::connect(address).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    BufReader::new(socket)
                })
                .collect();
            assert_eq!(status(&mut send(address, "GET /v1/tools", "\r\n")), 200);
            assert!(
                started.elapsed() < HEADER_TIMEOUT,
                "answered only after the stalled connections timed out"
            );
            // The address's share is held; every connection past it was
            // refused at once.
            let refused = stalled
                .iter_mut()
                .skip(DEFAULT_MAX_CONNECTIONS_PER_ADDRESS)
                .map(status)
                .filter(|&code| code == 503)
                .count();
            assert_eq!(refused, stalled_count - DEFAULT_MAX_CONNECTIONS_PER_ADDRESS);
            // Closing them ends the held handlers without waiting out the timeout.
            drop(stalled);
        });
    }

    /// A connection that sends no complete head within the header timeout is
    /// answered 408 and closed, and its place goes to the next one.
    #[test]
    fn a_stalled_head_is_closed_after_the_header_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let mut server = server(&hub);
        server.config.max_connections_per_address = 2;
        server.config.header_timeout = Duration::from_millis(300);
        let address = server.local_addr().unwrap();
        // Every status is read without panicking, so a failure ends the test
        // rather than leaving the server waiting for its fourth connection.
        let answer = |reader: &mut BufReader<TcpStream>| {
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let mut rest = String::new();
            let _ = reader.read_to_string(&mut rest);
            line
        };
        let (refused, timed_out, later) = thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(server.listener.incoming().take(4), MAX_WORKERS)
                    .unwrap()
            });
            let mut stalled: Vec<BufReader<TcpStream>> = (0..2)
                .map(|_| {
                    let mut socket = TcpStream::connect(address).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    // Half a head, trickled no further.
                    socket.write_all(b"GET /v1/tools HTTP/1.1\r\n").unwrap();
                    BufReader::new(socket)
                })
                .collect();
            let refused = answer(&mut send(address, "GET /v1/tools", "\r\n"));
            let timed_out: Vec<String> = stalled.iter_mut().map(answer).collect();
            drop(stalled);
            // The handler gives its place back just after it closes.
            thread::sleep(Duration::from_millis(100));
            let later = answer(&mut send(address, "GET /v1/tools", "\r\n"));
            (refused, timed_out, later)
        });
        assert!(refused.starts_with("HTTP/1.1 503 "), "{refused}");
        for line in timed_out {
            assert!(line.starts_with("HTTP/1.1 408 "), "{line}");
        }
        assert!(later.starts_with("HTTP/1.1 200 "), "{later}");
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

    /// Behind a proxy that keeps its connection to the server open, a body
    /// the server ignores must never be read as the next request: a request
    /// hidden in it would be answered as if the proxy had sent it.
    #[test]
    fn a_request_hidden_in_an_ignored_body_is_never_answered() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let hidden = format!(
            "GET /v1/tools HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer token\r\n\r\n"
        );
        let chunked = format!("{:x}\r\n{hidden}\r\n0\r\n\r\n", hidden.len());
        let attempts = [
            format!("Content-Length: {}\r\n\r\n{hidden}", hidden.len()),
            format!("Transfer-Encoding: chunked\r\n\r\n{chunked}"),
        ];
        let answers: Vec<String> = thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(server.listener.incoming().take(attempts.len()), MAX_WORKERS)
                    .unwrap()
            });
            attempts
                .iter()
                .map(|rest| {
                    send_raw(
                        address,
                        &format!(
                            "GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\n{rest}"
                        ),
                    )
                })
                .collect()
        });
        for answer in answers {
            assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
            assert!(answer.contains("Connection: close\r\n"), "{answer}");
            assert_eq!(answer.matches("HTTP/1.1 ").count(), 1, "{answer}");
            assert!(!answer.contains("\"tools\""), "{answer}");
        }
    }

    /// A request whose body length can be read two ways, or not at all, is
    /// refused and its connection closed, on every route.
    #[test]
    fn ambiguous_body_framing_is_refused_and_the_connection_closed() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let framings = [
            "Content-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
            "Transfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n{}",
            "Transfer-Encoding: gzip, chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
            "Transfer-Encoding: identity\r\n\r\n{}",
            "Transfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
            "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            "Content-Length: 2, 2\r\n\r\n{}",
            "Content-Length: +2\r\n\r\n{}",
            "Content-Length: \r\n\r\n{}",
        ];
        let routes = ["GET /healthz", "POST /v1/tools/capabilities.get"];
        let answers: Vec<(String, String)> = thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(
                        server
                            .listener
                            .incoming()
                            .take(framings.len() * routes.len() + 1),
                        MAX_WORKERS,
                    )
                    .unwrap()
            });
            let mut answers = Vec::new();
            for route in routes {
                for framing in framings {
                    let raw = format!(
                        "{route} HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\nAuthorization: Bearer token\r\n{framing}GET /healthz HTTP/1.1\r\nHost: {address}\r\n\r\n"
                    );
                    answers.push((format!("{route} {framing:?}"), send_raw(address, &raw)));
                }
            }
            // An HTTP/1.0 request cannot be chunked.
            answers.push((
                "HTTP/1.0 chunked".to_owned(),
                send_raw(
                    address,
                    "POST /v1/tools/capabilities.get HTTP/1.0\r\nAuthorization: Bearer token\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n",
                ),
            ));
            answers
        });
        for (sent, answer) in answers {
            assert!(
                answer.starts_with("HTTP/1.1 400 Bad Request\r\n"),
                "{sent}: {answer}"
            );
            assert!(answer.contains("Connection: close\r\n"), "{sent}: {answer}");
            assert_eq!(answer.matches("HTTP/1.1 ").count(), 1, "{sent}: {answer}");
        }
    }

    /// A body read to its end still lets the connection serve the next request.
    #[test]
    fn a_body_read_to_its_end_keeps_the_connection_alive() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let server = server(&hub);
        let address = server.local_addr().unwrap();
        let answer = thread::scope(|scope| {
            scope.spawn(|| {
                server
                    .serve_connections(server.listener.incoming().take(1), MAX_WORKERS)
                    .unwrap()
            });
            send_raw(
                address,
                &format!(
                    "POST /v1/tools/capabilities.get HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\nAuthorization: Bearer token\r\nContent-Length: 2\r\n\r\n{{}}\
                     POST /v1/tools/capabilities.get HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\nAuthorization: Bearer token\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{{}}\r\n0\r\n\r\n\
                     GET /healthz HTTP/1.1\r\nHost: {address}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                ),
            )
        });
        assert_eq!(answer.matches("HTTP/1.1 200 OK\r\n").count(), 3, "{answer}");
        assert_eq!(
            answer.matches("Connection: keep-alive\r\n").count(),
            2,
            "{answer}"
        );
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
}
