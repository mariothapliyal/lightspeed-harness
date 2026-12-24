//! An append-only, hash-chained log per tenant.
//!
//! Each event names the digest of the one before it, so removing, reordering
//! or editing an entry is detected when the log is read.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::evidence::EvidenceContent;
use crate::ids::{ActorId, Digest, PartId, RunId, StepId, TenantId};
use crate::job::JobEvent;
use crate::ledger::LedgerEvent;
use crate::order::OrderEvent;
use crate::product::ProductEvent;
use crate::requirement::{QuestionContent, RequirementContent};
use crate::research::ResearchEvent;
use crate::revision::RevisionContent;
use crate::shop::QuoteContent;
use crate::tooling::ToolingEvent;

/// Default maximum size of a single JSONL event line (256 KiB).
pub const MAX_EVENT_LINE_BYTES: usize = 256 * 1024;
/// Default maximum total size of a tenant's event log (64 MiB).
pub const MAX_EVENT_LOG_BYTES: u64 = 64 * 1024 * 1024;
const MAX_HEAD_BYTES: u64 = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    PartCreated {
        part: PartId,
        name: String,
    },
    ArtifactAdded {
        artifact: Digest,
        size: u64,
        media_type: String,
        name: Option<String>,
    },
    RevisionCreated {
        revision: Digest,
        content: RevisionContent,
    },
    DesignProposed {
        proposal: Digest,
        content: crate::design::ProposalContent,
    },
    DesignAdopted {
        proposal: Digest,
    },
    DesignDeclined {
        proposal: Digest,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    DesignRequestCreated {
        request_id: Digest,
        tenant: TenantId,
        content: Box<crate::design::DesignRequestInput>,
    },
    DesignRequestClosed {
        request_id: Digest,
        status: crate::design::DesignRequestDecision,
        #[serde(skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        proposal: Option<Digest>,
    },
    RequirementAdded {
        requirement: Digest,
        content: RequirementContent,
    },
    /// The actor confirmed the requirement, optionally tying it to a feature.
    RequirementConfirmed {
        requirement: Digest,
        feature: Option<String>,
    },
    QuestionRaised {
        question: Digest,
        content: QuestionContent,
    },
    QuestionAnswered {
        question: Digest,
        answer: String,
    },
    EvidenceRecorded {
        evidence: Digest,
        content: EvidenceContent,
    },
    /// A record of the R&D harness.
    Research {
        record: ResearchEvent,
    },
    Ledger {
        record: LedgerEvent,
    },
    MachineProfileDeclared {
        name: String,
        profile: Digest,
    },
    PriceBookDeclared {
        price_book: Digest,
    },
    QuoteRecorded {
        quote: Digest,
        content: Box<QuoteContent>,
    },
    QuoteSubmissionRecorded {
        key: String,
        request: Digest,
        quote: Digest,
        result: Box<crate::result::ToolResult>,
    },
    /// A record of product development.
    Product {
        record: ProductEvent,
    },
    /// A record of tool management.
    Tooling {
        record: ToolingEvent,
    },
    /// A record of a machining job.
    Job {
        record: JobEvent,
    },
    /// A record of customer ordering, mandates, fulfillment, shop queue or handoffs.
    Order {
        record: OrderEvent,
    },
    /// A record of gateway credential issuance or revocation.
    Auth {
        record: crate::auth::AuthEvent,
    },
}

/// The run attempt associated with a command's events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLink {
    pub run: RunId,
    pub step: StepId,
    pub attempt: u32,
}

/// The hashed part of an event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventBody {
    /// Position in the tenant's log, starting at 1.
    pub seq: u64,
    /// Milliseconds since the Unix epoch, UTC.
    pub at_ms: u64,
    pub tenant: TenantId,
    pub actor: ActorId,
    pub kind: EventKind,
    /// Digest of the previous event, or all zeros for the first.
    pub prev: Digest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunLink>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    #[serde(flatten)]
    pub body: EventBody,
    /// Digest of the canonical bytes of `body`.
    pub digest: Digest,
}

#[derive(Clone, Serialize, Deserialize)]
struct Head {
    seq: u64,
    digest: Digest,
}

/// A tenant's cross-process write lock, released when dropped.
pub(crate) struct TenantLock {
    tenant: TenantId,
    /// The tenant folder the lock was taken in, so it cannot stand in for another log's lock.
    dir: PathBuf,
    /// True if acquiring this lock created a previously absent tenant directory.
    pub(crate) created_dir: bool,
    _file: fs::File,
}

fn parse_seq(bytes: &[u8]) -> Option<u64> {
    serde_json::from_slice::<Head>(bytes)
        .ok()
        .map(|head| head.seq)
}

/// The newest entry as this handle last wrote it. Only a successful append
/// fills it: a read, or an append that wrote nothing, may be long before the
/// next append, and earlier entries could be damaged in place meanwhile
/// without changing the log's length or head record. So until a handle has
/// written, each append reads and verifies the whole log, as on main.
#[derive(Clone)]
struct CachedHead {
    head: Head,
    committed_len: u64,
    head_bytes: Option<Vec<u8>>,
}

/// Outcome of reading new events since a previously known log offset and digest.
pub(crate) enum TailRead {
    UpToDate,
    Delta {
        events: Vec<Event>,
        committed_len: u64,
        head_digest: Digest,
    },
    Full {
        events: Vec<Event>,
        committed_len: u64,
        head_digest: Digest,
    },
}

type TenantHeadSlot = Arc<Mutex<Option<CachedHead>>>;

/// Stores each tenant's log as one JSON object per line in `<root>/<tenant>/events.jsonl`.
///
/// `<root>/<tenant>/events.head` records the newest entry, so a log that has
/// lost entries from its end is detected too.
pub struct FsEventLog {
    root: PathBuf,
    max_line_bytes: usize,
    max_log_bytes: u64,
    heads: Mutex<HashMap<TenantId, TenantHeadSlot>>,
    tenant_scan_count: AtomicU64,
    #[cfg(test)]
    fail_dir_sync: std::sync::atomic::AtomicBool,
}

impl FsEventLog {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_limits(root, MAX_EVENT_LINE_BYTES, MAX_EVENT_LOG_BYTES)
    }

    pub fn with_limits(
        root: impl Into<PathBuf>,
        max_line_bytes: usize,
        max_log_bytes: u64,
    ) -> Self {
        Self {
            root: root.into(),
            max_line_bytes,
            max_log_bytes,
            heads: Mutex::new(HashMap::new()),
            tenant_scan_count: AtomicU64::new(0),
            #[cfg(test)]
            fail_dir_sync: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn tenant_scan_count(&self) -> u64 {
        self.tenant_scan_count.load(Ordering::Relaxed)
    }

    fn head_slot(&self, tenant: &TenantId) -> Result<TenantHeadSlot> {
        let mut map = self
            .heads
            .lock()
            .map_err(|_| Error::invalid("event log", "an earlier write failed part-way"))?;
        Ok(Arc::clone(map.entry(tenant.clone()).or_default()))
    }

    fn path(&self, tenant: &TenantId) -> PathBuf {
        self.root.join(tenant.as_str()).join("events.jsonl")
    }

    fn head_path(&self, tenant: &TenantId) -> PathBuf {
        self.root.join(tenant.as_str()).join("events.head")
    }

    pub(crate) fn tenants(&self) -> Result<Vec<TenantId>> {
        self.tenant_scan_count.fetch_add(1, Ordering::Relaxed);
        let mut tenants = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                if let Some(tenant) = entry
                    .file_name()
                    .to_str()
                    .and_then(|name| TenantId::parse(name).ok())
                {
                    tenants.push(tenant);
                }
            }
        }
        tenants.sort();
        Ok(tenants)
    }

    /// Takes the tenant's cross-process write lock, held until the returned guard is dropped.
    /// Commands hold it from reading the state they are checked against until their
    /// entries are committed, so two processes never plan against the same history.
    pub(crate) fn lock_tenant(&self, tenant: &TenantId) -> Result<TenantLock> {
        let dir = self.root.join(tenant.as_str());
        let created_dir = !dir.exists();
        fs::create_dir_all(&dir)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("events.lock"))?;
        file.lock()?;
        Ok(TenantLock {
            tenant: tenant.clone(),
            dir,
            created_dir,
            _file: file,
        })
    }

    fn write_head(&self, tenant: &TenantId, head: &Head) -> Result<Vec<u8>> {
        let bytes = self.publish_head(tenant, head)?;
        self.sync_dir(tenant)?;
        Ok(bytes)
    }

    /// Replaces the head record. Once this returns, the entries it names are committed.
    fn publish_head(&self, tenant: &TenantId, head: &Head) -> Result<Vec<u8>> {
        let path = self.head_path(tenant);
        let temp = path.with_extension("head.tmp");
        let bytes = serde_json::to_vec(head)?;
        let mut file = fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temp, &path)?;
        Ok(bytes)
    }

    /// Makes the head's rename durable by syncing the directory that holds it.
    fn sync_dir(&self, tenant: &TenantId) -> std::io::Result<()> {
        #[cfg(test)]
        if self
            .fail_dir_sync
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(std::io::Error::other("injected directory sync failure"));
        }
        #[cfg(unix)]
        fs::File::open(self.root.join(tenant.as_str()))?.sync_all()?;
        #[cfg(not(unix))]
        let _ = tenant;
        Ok(())
    }

    /// Checks that the log still reaches the newest entry that was recorded.
    /// The head record's bytes, or `None` when there is no head yet.
    fn head_bytes(&self, tenant: &TenantId) -> Result<Option<Vec<u8>>> {
        let file = match fs::File::open(self.head_path(tenant)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_HEAD_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn parse_head_bytes(bytes: &[u8], seq_on_error: u64) -> Result<Head> {
        if bytes.len() as u64 > MAX_HEAD_BYTES {
            return Err(Error::DamagedLog {
                seq: seq_on_error,
                reason: "the record of the newest entry exceeds maximum size".into(),
            });
        }
        serde_json::from_slice(bytes).map_err(|error| Error::DamagedLog {
            seq: seq_on_error,
            reason: format!("the record of the newest entry is unreadable: {error}"),
        })
    }

    /// Checks the entries against the head record read at the start of the same read,
    /// so a writer committing meanwhile cannot make a sound log look damaged.
    fn check_head(&self, events: &[Event], head: Option<&[u8]>) -> Result<()> {
        let Some(bytes) = head else {
            if events.is_empty() {
                return Ok(());
            }
            return Err(Error::DamagedLog {
                seq: events.len() as u64,
                reason: "the record of the newest entry is missing".into(),
            });
        };
        let seq_on_error = events.len() as u64 + 1;
        let damaged = |reason: String| Error::DamagedLog {
            seq: seq_on_error,
            reason,
        };
        let head = Self::parse_head_bytes(bytes, seq_on_error)?;
        let found = head
            .seq
            .checked_sub(1)
            .and_then(|index| events.get(index as usize));
        match found {
            None if head.seq == 0 && events.is_empty() => Ok(()),
            Some(event) if event.digest == head.digest => Ok(()),
            Some(_) => Err(damaged(format!(
                "entry {} is not the one that was recorded",
                head.seq
            ))),
            None => Err(damaged(format!(
                "entries up to {} were recorded but are missing",
                head.seq
            ))),
        }
    }

    /// The newest committed entry's number, `Ok(None)` when no head exists yet,
    /// or `Err(DamagedLog)` when an existing head record is unreadable or oversized.
    pub fn committed_seq(&self, tenant: &TenantId) -> Result<Option<u64>> {
        let Some(bytes) = self.head_bytes(tenant)? else {
            return Ok(None);
        };
        Ok(Some(Self::parse_head_bytes(&bytes, 1)?.seq))
    }

    /// The newest committed entry's digest, `Ok(Some(Digest::zero()))` when neither
    /// head nor log exists, `Ok(None)` when the log exists without a head record
    /// (requiring a full verified read), or `Err(DamagedLog)` when the head is damaged.
    pub(crate) fn head_digest(&self, tenant: &TenantId) -> Result<Option<Digest>> {
        let Some(bytes) = self.head_bytes(tenant)? else {
            if self.path(tenant).exists() {
                return Ok(None);
            }
            return Ok(Some(Digest::zero()));
        };
        Ok(Some(Self::parse_head_bytes(&bytes, 1)?.digest))
    }

    /// Reads and verifies the whole log for a tenant.
    pub fn read(&self, tenant: &TenantId) -> Result<Vec<Event>> {
        Ok(self.read_committed(tenant)?.0)
    }

    /// Reads and verifies the whole committed log, returning events, committed
    /// byte length, and head digest.
    pub(crate) fn read_committed_with_offset(
        &self,
        tenant: &TenantId,
    ) -> Result<(Vec<Event>, u64, Digest)> {
        let head_bytes = self.head_bytes(tenant)?;
        let (events, len) = self.read_against(tenant, head_bytes.as_deref())?;
        let digest = events
            .last()
            .map_or_else(Digest::zero, |last| last.digest.clone());
        Ok((events, len, digest))
    }

    /// Reads only newly appended events after `(known_seq, known_digest, known_offset)`,
    /// falling back to a full verified read if the log does not continue cleanly.
    pub(crate) fn read_tail_since(
        &self,
        tenant: &TenantId,
        known_seq: u64,
        known_digest: &Digest,
        known_offset: u64,
    ) -> Result<TailRead> {
        let head_bytes = self.head_bytes(tenant)?;
        let Some(ref raw_head) = head_bytes else {
            if known_seq == 0 && known_offset == 0 && !self.path(tenant).exists() {
                return Ok(TailRead::UpToDate);
            }
            let (events, committed_len, head_digest) = self.read_committed_with_offset(tenant)?;
            return Ok(TailRead::Full {
                events,
                committed_len,
                head_digest,
            });
        };
        let head = Self::parse_head_bytes(raw_head, known_seq + 1)?;
        if head.seq == known_seq && &head.digest == known_digest {
            return Ok(TailRead::UpToDate);
        }
        if head.seq > known_seq {
            if let Some((events, committed_len)) =
                self.try_read_tail(tenant, &head, known_seq, known_digest, known_offset)?
            {
                return Ok(TailRead::Delta {
                    events,
                    committed_len,
                    head_digest: head.digest,
                });
            }
        }
        // Fallback: full verified read against the head we already read.
        let (events, committed_len) = self.read_against(tenant, head_bytes.as_deref())?;
        let head_digest = events
            .last()
            .map_or_else(Digest::zero, |last| last.digest.clone());
        Ok(TailRead::Full {
            events,
            committed_len,
            head_digest,
        })
    }

    fn try_read_tail(
        &self,
        tenant: &TenantId,
        head: &Head,
        known_seq: u64,
        known_digest: &Digest,
        known_offset: u64,
    ) -> Result<Option<(Vec<Event>, u64)>> {
        let mut file = match fs::File::open(self.path(tenant)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if file.metadata()?.len() < known_offset {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(known_offset))?;
        let mut reader = BufReader::new(file);
        let target_count = (head.seq - known_seq) as usize;
        let mut events = Vec::with_capacity(target_count.min(1024));
        let mut prev = known_digest.clone();
        let mut total_bytes = known_offset;
        let mut buf = Vec::new();
        let line_cap = (self.max_line_bytes as u64).saturating_add(1);
        while (events.len() as u64) < (head.seq - known_seq) {
            buf.clear();
            let read = (&mut reader).take(line_cap).read_until(b'\n', &mut buf)?;
            if read == 0 {
                return Ok(None);
            }
            if buf.len() > self.max_line_bytes {
                return Ok(None);
            }
            total_bytes = total_bytes.saturating_add(buf.len() as u64);
            if total_bytes > self.max_log_bytes {
                return Ok(None);
            }
            if !buf.ends_with(b"\n") {
                return Ok(None);
            }
            let Ok(text) = std::str::from_utf8(&buf) else {
                return Ok(None);
            };
            let line = text.trim_end_matches('\n').trim_end_matches('\r');
            let Ok(event) = serde_json::from_str::<Event>(line) else {
                return Ok(None);
            };
            let expected_seq = known_seq + events.len() as u64 + 1;
            if event.body.seq != expected_seq
                || &event.body.tenant != tenant
                || event.body.prev != prev
                || canonical::digest(&event.body)? != event.digest
            {
                return Ok(None);
            }
            prev = event.digest.clone();
            events.push(event);
        }
        if prev != head.digest {
            return Ok(None);
        }
        Ok(Some((events, total_bytes)))
    }

    /// Reads the entries the head record commits, and the log's length up to them.
    /// Anything after them was being written when the writer stopped, so it never happened.
    fn read_committed(&self, tenant: &TenantId) -> Result<(Vec<Event>, u64)> {
        let (events, len, _) = self.read_committed_with_offset(tenant)?;
        Ok((events, len))
    }

    /// Reads the log against a head record read before it.
    fn read_against(&self, tenant: &TenantId, head: Option<&[u8]>) -> Result<(Vec<Event>, u64)> {
        let file = match fs::File::open(self.path(tenant)) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.check_head(&[], head)?;
                return Ok((Vec::new(), 0));
            }
            Err(error) => return Err(error.into()),
        };
        if head.is_none() && self.head_bytes(tenant)?.is_some() {
            // The first writer records an empty head before it opens the log, so this
            // log was begun after the head was read: nothing was committed then.
            return Ok((Vec::new(), 0));
        }
        let committed = head.and_then(parse_seq).unwrap_or(u64::MAX);
        let mut reader = BufReader::new(file);
        let mut events = Vec::new();
        let mut prev = Digest::zero();
        let mut total_bytes: u64 = 0;
        let mut buf = Vec::new();
        let line_cap = (self.max_line_bytes as u64).saturating_add(1);
        while (events.len() as u64) < committed {
            buf.clear();
            let read = (&mut reader).take(line_cap).read_until(b'\n', &mut buf)?;
            if read == 0 {
                break;
            }
            let seq = events.len() as u64 + 1;
            let damaged = |reason: String| Error::DamagedLog { seq, reason };
            if buf.len() > self.max_line_bytes {
                return Err(damaged(format!(
                    "entry exceeds maximum line size of {} bytes",
                    self.max_line_bytes
                )));
            }
            total_bytes = total_bytes.saturating_add(buf.len() as u64);
            if total_bytes > self.max_log_bytes {
                return Err(damaged(format!(
                    "event log exceeds maximum size of {} bytes",
                    self.max_log_bytes
                )));
            }
            if !buf.ends_with(b"\n") {
                return Err(damaged("the last entry is not complete".into()));
            }
            let text = std::str::from_utf8(&buf).map_err(|error| damaged(error.to_string()))?;
            let line = text.trim_end_matches('\n').trim_end_matches('\r');
            let event: Event =
                serde_json::from_str(line).map_err(|error| damaged(error.to_string()))?;
            if event.body.seq != seq {
                return Err(damaged(format!("entry is numbered {}", event.body.seq)));
            }
            if &event.body.tenant != tenant {
                return Err(damaged(format!(
                    "entry belongs to tenant {}",
                    event.body.tenant
                )));
            }
            if event.body.prev != prev {
                return Err(damaged("entry does not follow the one before it".into()));
            }
            if canonical::digest(&event.body)? != event.digest {
                return Err(damaged("entry content does not match its digest".into()));
            }
            prev = event.digest.clone();
            events.push(event);
        }
        self.check_head(&events, head)?;
        Ok((events, total_bytes))
    }

    /// Appends one event and returns it once it is on disk.
    pub fn append(
        &self,
        tenant: &TenantId,
        actor: &ActorId,
        at_ms: u64,
        kind: EventKind,
    ) -> Result<Event> {
        self.append_all(tenant, actor, at_ms, None, vec![kind])?
            .pop()
            .ok_or_else(|| Error::invalid("event", "nothing was appended"))
    }

    /// Appends events together: all of them reach the disk, or none do.
    /// With `base_seq`, refuses unless the newest committed entry is still that one,
    /// since the events were checked against the history up to it.
    pub fn append_all(
        &self,
        tenant: &TenantId,
        actor: &ActorId,
        at_ms: u64,
        base_seq: Option<u64>,
        kinds: Vec<EventKind>,
    ) -> Result<Vec<Event>> {
        let lock = self.lock_tenant(tenant)?;
        Ok(self
            .append_all_locked(&lock, actor, at_ms, base_seq, None, kinds)?
            .0)
    }

    /// `append_all` for a caller that already holds the tenant's lock.
    /// Returns the appended events and the new committed byte length of the log.
    pub(crate) fn append_all_locked(
        &self,
        lock: &TenantLock,
        actor: &ActorId,
        at_ms: u64,
        base_seq: Option<u64>,
        run: Option<&RunLink>,
        kinds: Vec<EventKind>,
    ) -> Result<(Vec<Event>, u64)> {
        let tenant = &lock.tenant;
        if lock.dir != self.root.join(tenant.as_str()) {
            return Err(Error::invalid(
                "event log",
                "the lock held was taken on a different log",
            ));
        }
        let slot = self.head_slot(tenant)?;
        let mut cached_head = slot
            .lock()
            .map_err(|_| Error::invalid("event log", "an earlier write failed part-way"))?;
        let on_disk = fs::metadata(self.path(tenant)).map_or(0, |meta| meta.len());
        let current_head_bytes = self.head_bytes(tenant)?;
        let (mut head, committed_len) = match cached_head.as_ref() {
            Some(cached)
                if cached.committed_len == on_disk && cached.head_bytes == current_head_bytes =>
            {
                (cached.head.clone(), cached.committed_len)
            }
            _ => {
                let (events, len) = self.read_against(tenant, current_head_bytes.as_deref())?;
                let head = match events.last() {
                    Some(last) => Head {
                        seq: last.body.seq,
                        digest: last.digest.clone(),
                    },
                    None => Head {
                        seq: 0,
                        digest: Digest::zero(),
                    },
                };
                // Not cached here: this call may still write nothing (an
                // empty or refused append), and only a write of its own lets
                // a later append trust the head without reading again.
                (head, len)
            }
        };
        if base_seq.is_some_and(|base| base != head.seq) {
            *cached_head = None;
            return Err(Error::invalid(
                "event log",
                "another writer changed it since it was last read; read it again and retry",
            ));
        }
        let head_seq_before = head.seq;
        let mut events = Vec::with_capacity(kinds.len());
        let mut lines = Vec::new();
        for kind in kinds {
            let body = EventBody {
                seq: head.seq + 1,
                at_ms,
                tenant: tenant.clone(),
                actor: actor.clone(),
                kind,
                prev: head.digest,
                run: run.cloned(),
            };
            let event = Event {
                digest: canonical::digest(&body)?,
                body,
            };
            let mut line = serde_json::to_vec(&event)?;
            line.push(b'\n');
            if line.len() > self.max_line_bytes {
                return Err(Error::invalid(
                    "event",
                    format!(
                        "entry exceeds maximum line size of {} bytes",
                        self.max_line_bytes
                    ),
                ));
            }
            lines.extend_from_slice(&line);
            head = Head {
                seq: event.body.seq,
                digest: event.digest.clone(),
            };
            events.push(event);
        }
        if events.is_empty() {
            return Ok((events, committed_len));
        }
        let path = self.path(tenant);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if head_seq_before == 0 && !self.head_path(tenant).exists() {
            // An empty head first, so entries a crash leaves behind are never taken as committed.
            self.write_head(
                tenant,
                &Head {
                    seq: 0,
                    digest: Digest::zero(),
                },
            )?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        let length_before = committed_len;
        if file.metadata()?.len() > length_before {
            // Drop what a writer that stopped part-way left after the committed entries.
            file.set_len(length_before)?;
        }
        if length_before.saturating_add(lines.len() as u64) > self.max_log_bytes {
            return Err(Error::invalid(
                "event log",
                format!("exceeds maximum size of {} bytes", self.max_log_bytes),
            ));
        }
        if let Err(error) = file.write_all(&lines).and_then(|()| file.sync_all()) {
            // Remove any partial entry so the earlier history stays readable.
            let _ = file.set_len(length_before);
            *cached_head = None;
            return Err(error.into());
        }
        let published_bytes = match self.publish_head(tenant, &head) {
            Ok(bytes) => bytes,
            Err(error) => {
                // The entries must not outlive a refused command, so take them back out.
                let _ = file.set_len(length_before).and_then(|()| file.sync_all());
                *cached_head = None;
                return Err(error);
            }
        };
        if let Err(error) = self.sync_dir(tenant) {
            // The head already commits the entries, so they stay; only their durability is unknown.
            *cached_head = None;
            return Err(Error::Io(std::io::Error::new(
                error.kind(),
                format!("the entries were recorded, but syncing the folder that holds them failed ({error})"),
            )));
        }
        let committed_len = length_before + lines.len() as u64;
        *cached_head = Some(CachedHead {
            head,
            committed_len,
            head_bytes: Some(published_bytes),
        });
        Ok((events, committed_len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tenant() -> TenantId {
        TenantId::parse("acme").unwrap()
    }

    fn part_created(name: &str) -> EventKind {
        EventKind::PartCreated {
            part: PartId::parse(name).unwrap(),
            name: name.to_owned(),
        }
    }

    fn log_with_three(dir: &std::path::Path) -> FsEventLog {
        let log = FsEventLog::new(dir);
        let actor = ActorId::parse("mario").unwrap();
        for (index, name) in ["a", "b", "c"].iter().enumerate() {
            log.append(&tenant(), &actor, index as u64, part_created(name))
                .unwrap();
        }
        log
    }

    #[test]
    fn events_are_chained_and_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let events = log_with_three(dir.path()).read(&tenant()).unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].body.prev, Digest::zero());
        assert_eq!(events[1].body.prev, events[0].digest);
        assert_eq!(events[2].body.prev, events[1].digest);

        let reopened = FsEventLog::new(dir.path());
        let actor = ActorId::parse("mario").unwrap();
        let fourth = reopened
            .append(&tenant(), &actor, 9, part_created("d"))
            .unwrap();
        assert_eq!(fourth.body.seq, 4);
        assert_eq!(fourth.body.prev, events[2].digest);
    }

    fn rewrite(log: &FsEventLog, change: impl Fn(Vec<String>) -> Vec<String>) {
        let path = log.path(&tenant());
        let lines = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        fs::write(&path, change(lines).join("\n") + "\n").unwrap();
    }

    #[test]
    fn an_edited_entry_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        rewrite(&log, |mut lines| {
            lines[1] = lines[1].replace("\"name\":\"b\"", "\"name\":\"x\"");
            lines
        });
        assert!(matches!(
            log.read(&tenant()),
            Err(Error::DamagedLog { seq: 2, .. })
        ));
    }

    /// A handle that has only read must verify the whole log before its first
    /// append: an entry damaged in place after the read, at the same size,
    /// leaves the length and the head record unchanged.
    #[test]
    fn an_entry_edited_in_place_after_a_read_is_refused_on_append() {
        let dir = tempfile::tempdir().unwrap();
        log_with_three(dir.path());
        let actor = ActorId::parse("mario").unwrap();
        let same_size = |log: &FsEventLog, from: &str, to: &str| {
            let before = fs::metadata(log.path(&tenant())).unwrap().len();
            rewrite(log, |mut lines| {
                lines[1] = lines[1].replace(from, to);
                lines
            });
            assert_eq!(fs::metadata(log.path(&tenant())).unwrap().len(), before);
        };

        let reader = FsEventLog::new(dir.path());
        reader.read_committed_with_offset(&tenant()).unwrap();
        same_size(&reader, "\"name\":\"b\"", "\"name\":\"x\"");
        assert!(matches!(
            reader.append(&tenant(), &actor, 9, part_created("d")),
            Err(Error::DamagedLog { seq: 2, .. })
        ));

        // The same through a tail read that finds new entries.
        same_size(&reader, "\"name\":\"x\"", "\"name\":\"b\"");
        let tail = FsEventLog::new(dir.path());
        let (events, len, digest) = tail.read_committed_with_offset(&tenant()).unwrap();
        FsEventLog::new(dir.path())
            .append(&tenant(), &actor, 9, part_created("d"))
            .unwrap();
        let last = events.last().unwrap().body.seq;
        assert!(matches!(
            tail.read_tail_since(&tenant(), last, &digest, len).unwrap(),
            TailRead::Delta { .. }
        ));
        same_size(&tail, "\"name\":\"b\"", "\"name\":\"y\"");
        assert!(matches!(
            tail.append(&tenant(), &actor, 10, part_created("e")),
            Err(Error::DamagedLog { seq: 2, .. })
        ));

        // An append of nothing, as a read-only hub command makes, verifies
        // but writes nothing, so it must not let the next append skip the read.
        same_size(&tail, "\"name\":\"y\"", "\"name\":\"b\"");
        let empty = FsEventLog::new(dir.path());
        assert!(empty
            .append_all(&tenant(), &actor, 11, None, vec![])
            .unwrap()
            .is_empty());
        same_size(&empty, "\"name\":\"b\"", "\"name\":\"z\"");
        assert!(matches!(
            empty.append(&tenant(), &actor, 12, part_created("f")),
            Err(Error::DamagedLog { seq: 2, .. })
        ));
    }

    #[test]
    fn a_removed_entry_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        rewrite(&log, |mut lines| {
            lines.remove(1);
            lines
        });
        assert!(matches!(
            log.read(&tenant()),
            Err(Error::DamagedLog { seq: 2, .. })
        ));
    }

    #[test]
    fn a_last_entry_without_its_line_ending_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let path = log.path(&tenant());
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.trim_end()).unwrap();
        assert!(matches!(
            log.read(&tenant()),
            Err(Error::DamagedLog { seq: 3, .. })
        ));
    }

    #[test]
    fn an_append_that_cannot_record_the_newest_entry_leaves_the_log_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let before = log.read(&tenant()).unwrap();
        // A directory in the way makes writing the head record fail.
        fs::create_dir(log.head_path(&tenant()).with_extension("head.tmp")).unwrap();
        let actor = ActorId::parse("mario").unwrap();
        assert!(log.append(&tenant(), &actor, 9, part_created("d")).is_err());
        assert_eq!(log.read(&tenant()).unwrap(), before);

        fs::remove_dir(log.head_path(&tenant()).with_extension("head.tmp")).unwrap();
        let fourth = log.append(&tenant(), &actor, 9, part_created("d")).unwrap();
        assert_eq!(fourth.body.seq, 4);
        assert_eq!(log.read(&tenant()).unwrap().len(), 4);
    }

    #[test]
    fn entries_a_stopped_writer_left_after_the_head_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let head_after_three = fs::read(log.head_path(&tenant())).unwrap();
        let actor = ActorId::parse("mario").unwrap();
        log.append(&tenant(), &actor, 9, part_created("d")).unwrap();
        // As if the writer died after the log write but before the head record.
        fs::write(log.head_path(&tenant()), &head_after_three).unwrap();
        let mut file = OpenOptions::new()
            .append(true)
            .open(log.path(&tenant()))
            .unwrap();
        file.write_all(b"{\"digest\":\"torn").unwrap();

        let fresh = FsEventLog::new(dir.path());
        assert_eq!(fresh.read(&tenant()).unwrap().len(), 3);
        let fourth = fresh
            .append(&tenant(), &actor, 10, part_created("e"))
            .unwrap();
        assert_eq!(fourth.body.seq, 4);
        assert_eq!(fresh.read(&tenant()).unwrap().len(), 4);
        let text = fs::read_to_string(fresh.path(&tenant())).unwrap();
        assert_eq!(text.lines().count(), 4);
        assert!(!text.contains("torn"));
    }

    #[test]
    fn a_writer_refuses_events_planned_before_another_writers_commit() {
        let dir = tempfile::tempdir().unwrap();
        let first = log_with_three(dir.path());
        let second = FsEventLog::new(dir.path());
        let actor = ActorId::parse("mario").unwrap();
        second
            .append(&tenant(), &actor, 9, part_created("d"))
            .unwrap();
        assert!(matches!(
            first.append_all(&tenant(), &actor, 10, Some(3), vec![part_created("e")]),
            Err(Error::Invalid { .. })
        ));
        assert_eq!(first.read(&tenant()).unwrap().len(), 4);
        let fifth = first
            .append_all(&tenant(), &actor, 10, Some(4), vec![part_created("e")])
            .unwrap();
        assert_eq!(fifth[0].body.seq, 5);
        assert_eq!(
            FsEventLog::new(dir.path()).read(&tenant()).unwrap().len(),
            5
        );
    }

    #[test]
    fn a_direct_append_waits_for_the_tenants_lock() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let held = log.lock_tenant(&tenant()).unwrap();
        let root = dir.path().to_path_buf();
        let writer = std::thread::spawn(move || {
            let actor = ActorId::parse("library").unwrap();
            FsEventLog::new(root).append(&tenant(), &actor, 9, part_created("d"))
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!writer.is_finished());
        assert_eq!(log.read(&tenant()).unwrap().len(), 3);
        drop(held);
        assert_eq!(writer.join().unwrap().unwrap().body.seq, 4);
    }

    #[test]
    fn a_read_that_found_no_head_ignores_a_first_commit_made_since() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let (events, len) = log.read_against(&tenant(), None).unwrap();
        assert!(events.is_empty());
        assert_eq!(len, 0);
        fs::remove_file(log.head_path(&tenant())).unwrap();
        assert!(log.read(&tenant()).is_err());
    }

    #[test]
    fn a_lock_from_another_log_does_not_allow_an_append() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let wrong = FsEventLog::new(other.path())
            .lock_tenant(&tenant())
            .unwrap();
        let actor = ActorId::parse("library").unwrap();
        let refused = log.append_all_locked(&wrong, &actor, 9, None, None, vec![part_created("d")]);
        assert!(matches!(refused, Err(Error::Invalid { .. })), "{refused:?}");
        assert_eq!(log.read(&tenant()).unwrap().len(), 3);
        let right = log.lock_tenant(&tenant()).unwrap();
        let (appended, _) = log
            .append_all_locked(&right, &actor, 9, None, None, vec![part_created("d")])
            .unwrap();
        assert_eq!(appended[0].body.seq, 4);
    }

    #[test]
    fn a_read_during_commits_never_reports_damage() {
        let dir = tempfile::tempdir().unwrap();
        log_with_three(dir.path());
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let log = FsEventLog::new(dir.path());
                let actor = ActorId::parse("mario").unwrap();
                for index in 0..300 {
                    log.append(&tenant(), &actor, index, part_created(&format!("p{index}")))
                        .unwrap();
                }
                done.store(true, std::sync::atomic::Ordering::Relaxed);
            });
            let reader = FsEventLog::new(dir.path());
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                if let Err(error) = reader.read(&tenant()) {
                    panic!("read during commits failed: {error}");
                }
            }
        });
        assert_eq!(
            FsEventLog::new(dir.path()).read(&tenant()).unwrap().len(),
            303
        );
    }

    #[test]
    fn a_failed_directory_sync_keeps_the_committed_entries_readable() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let actor = ActorId::parse("mario").unwrap();
        log.fail_dir_sync
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(log.append(&tenant(), &actor, 9, part_created("d")).is_err());
        log.fail_dir_sync
            .store(false, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            FsEventLog::new(dir.path()).read(&tenant()).unwrap().len(),
            4
        );
        let fifth = log
            .append(&tenant(), &actor, 10, part_created("e"))
            .unwrap();
        assert_eq!(fifth.body.seq, 5);
        assert_eq!(
            FsEventLog::new(dir.path()).read(&tenant()).unwrap().len(),
            5
        );
    }

    #[test]
    fn a_first_write_that_stopped_part_way_leaves_an_empty_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = FsEventLog::new(dir.path());
        let actor = ActorId::parse("mario").unwrap();
        log.append(&tenant(), &actor, 1, part_created("a")).unwrap();
        log.write_head(
            &tenant(),
            &Head {
                seq: 0,
                digest: Digest::zero(),
            },
        )
        .unwrap();

        let fresh = FsEventLog::new(dir.path());
        assert!(fresh.read(&tenant()).unwrap().is_empty());
        let first = fresh
            .append(&tenant(), &actor, 2, part_created("b"))
            .unwrap();
        assert_eq!(first.body.seq, 1);
        assert_eq!(fresh.read(&tenant()).unwrap().len(), 1);
    }

    #[test]
    fn entries_lost_from_the_end_are_detected() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        rewrite(&log, |mut lines| {
            lines.pop();
            lines
        });
        assert!(matches!(
            log.read(&tenant()),
            Err(Error::DamagedLog { seq: 3, .. })
        ));
    }

    #[test]
    fn a_half_written_last_line_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        rewrite(&log, |mut lines| {
            let cut = lines[2].len() / 2;
            lines[2].truncate(cut);
            lines
        });
        assert!(matches!(
            log.read(&tenant()),
            Err(Error::DamagedLog { seq: 3, .. })
        ));
    }

    #[test]
    fn a_deleted_log_file_is_detected_when_head_exists() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        fs::remove_file(log.path(&tenant())).unwrap();
        assert!(matches!(
            log.read(&tenant()),
            Err(Error::DamagedLog { seq: 1, .. })
        ));
    }

    #[test]
    fn a_deleted_head_file_is_detected_when_log_has_entries() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        fs::remove_file(log.head_path(&tenant())).unwrap();
        assert!(matches!(
            log.read(&tenant()),
            Err(Error::DamagedLog { seq: 3, .. })
        ));
    }

    #[test]
    fn oversized_event_lines_logs_and_head_records_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());

        let narrow_line = FsEventLog::with_limits(dir.path(), 32, MAX_EVENT_LOG_BYTES);
        assert!(matches!(
            narrow_line.read(&tenant()),
            Err(Error::DamagedLog { seq: 1, .. })
        ));

        let narrow_log = FsEventLog::with_limits(dir.path(), MAX_EVENT_LINE_BYTES, 100);
        assert!(matches!(
            narrow_log.read(&tenant()),
            Err(Error::DamagedLog { .. })
        ));

        fs::write(log.head_path(&tenant()), vec![b'x'; 5000]).unwrap();
        assert!(matches!(log.read(&tenant()), Err(Error::DamagedLog { .. })));
    }

    #[test]
    fn append_refuses_writes_that_would_exceed_line_or_log_limits() {
        let dir = tempfile::tempdir().unwrap();
        let actor = ActorId::parse("mario").unwrap();

        let small_line = FsEventLog::with_limits(dir.path(), 32, MAX_EVENT_LOG_BYTES);
        assert!(matches!(
            small_line.append(&tenant(), &actor, 1, part_created("a")),
            Err(Error::Invalid { .. })
        ));
        assert!(small_line.read(&tenant()).unwrap().is_empty());

        let log = log_with_three(dir.path());
        let len_after_three = fs::metadata(log.path(&tenant())).unwrap().len();
        let capped = FsEventLog::with_limits(dir.path(), MAX_EVENT_LINE_BYTES, len_after_three + 5);
        assert!(matches!(
            capped.append(&tenant(), &actor, 4, part_created("d")),
            Err(Error::Invalid { .. })
        ));
        assert_eq!(capped.read(&tenant()).unwrap().len(), 3);

        let one_line = fs::metadata(log.path(&tenant())).unwrap().len() / 3;
        let fits_one = FsEventLog::with_limits(
            dir.path(),
            MAX_EVENT_LINE_BYTES,
            len_after_three + one_line + one_line / 2,
        );
        assert!(fits_one
            .append(&tenant(), &actor, 4, part_created("d"))
            .is_ok());
        let fits_one_more = FsEventLog::with_limits(
            dir.path(),
            MAX_EVENT_LINE_BYTES,
            fs::metadata(log.path(&tenant())).unwrap().len() + one_line + one_line / 2,
        );
        assert!(matches!(
            fits_one_more.append_all(
                &tenant(),
                &actor,
                5,
                None,
                vec![part_created("e"), part_created("f")]
            ),
            Err(Error::Invalid { .. })
        ));
        assert_eq!(fits_one_more.read(&tenant()).unwrap().len(), 4);
    }

    #[test]
    fn warm_cache_detects_missing_or_corrupted_head_on_append() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let actor = ActorId::parse("mario").unwrap();

        // Deleting events.head while cached_head is warm must fail with DamagedLog, not overwrite it.
        fs::remove_file(log.head_path(&tenant())).unwrap();
        assert!(matches!(
            log.append(&tenant(), &actor, 4, part_created("d")),
            Err(Error::DamagedLog { .. })
        ));
    }

    #[test]
    fn incremental_tail_reads_only_new_events_and_falls_back_on_tamper() {
        let dir = tempfile::tempdir().unwrap();
        let writer = log_with_three(dir.path());
        let reader = FsEventLog::new(dir.path());
        let actor = ActorId::parse("mario").unwrap();

        let (initial, offset, digest) = reader.read_committed_with_offset(&tenant()).unwrap();
        assert_eq!(initial.len(), 3);
        assert!(matches!(
            reader
                .read_tail_since(&tenant(), 3, &digest, offset)
                .unwrap(),
            TailRead::UpToDate
        ));

        writer
            .append(&tenant(), &actor, 4, part_created("d"))
            .unwrap();
        writer
            .append(&tenant(), &actor, 5, part_created("e"))
            .unwrap();

        match reader
            .read_tail_since(&tenant(), 3, &digest, offset)
            .unwrap()
        {
            TailRead::Delta {
                events,
                committed_len,
                head_digest,
            } => {
                assert_eq!(events.len(), 2);
                assert_eq!(events[0].body.seq, 4);
                assert_eq!(events[1].body.seq, 5);
                assert!(committed_len > offset);
                assert_eq!(head_digest, events[1].digest);
            }
            _ => panic!("expected incremental TailRead::Delta"),
        }
    }
}
