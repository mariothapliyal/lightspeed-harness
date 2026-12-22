//! An append-only, hash-chained log per tenant.
//!
//! Each event names the digest of the one before it, so removing, reordering
//! or editing an entry is detected when the log is read. Each entry's digest
//! is checked against its JSON as stored (see [`line`]).
//!
//! The log is kept in segments. Segment 0 is `events.jsonl`, the file a log
//! written before segments has; segment `k` is `events.k.jsonl`. A writer
//! begins the next segment when the batch it writes would take the current
//! one past [`LogLimits::segment_bytes`]. A batch is never split. The first
//! entry of a segment names the digest of the last entry of the one before,
//! as every entry does, so the segments form one chain and a reader reads
//! them in turn as one log.

mod line;

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::evidence::EvidenceContent;
use crate::ids::{ActorId, Digest, PartId, RunId, StepId, TenantId};
use crate::job::JobEvent;
use crate::ledger::LedgerEvent;
use crate::order::OrderEvent;
use crate::person_key::ActSignature;
use crate::product::ProductEvent;
use crate::requirement::{QuestionContent, RequirementContent};
use crate::research::ResearchEvent;
use crate::revision::RevisionContent;
use crate::shop::QuoteContent;
use crate::tooling::ToolingEvent;

pub use line::EVENT_FORMAT;

/// Default maximum size of a single JSONL event line (256 KiB).
pub const MAX_EVENT_LINE_BYTES: usize = 256 * 1024;
/// Default largest segment a reader accepts (64 MiB). Before the log had
/// segments this was the most a tenant's whole log could hold, so a log
/// written then reads as one segment within it.
pub const MAX_EVENT_LOG_BYTES: u64 = 64 * 1024 * 1024;
/// Default size past which a writer begins a new segment (16 MiB).
pub const SEGMENT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_HEAD_BYTES: u64 = 4096;
/// How the files that hold what a stopped writer left are named.
const SET_ASIDE: &str = "events.set-aside-";

/// How large entries and segments of a log may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogLimits {
    /// The largest entry, with its line break. A longer entry is refused on
    /// write and taken as damage on read.
    pub max_line_bytes: usize,
    /// A writer begins a new segment when a batch would take the current one
    /// past this. Held to at most `max_segment_bytes`.
    pub segment_bytes: u64,
    /// The largest segment a reader accepts. A batch too large for an empty
    /// segment is refused. A reader with a lower limit than the writer had
    /// takes the log as damaged, so lower it only for a new log.
    pub max_segment_bytes: u64,
}

impl Default for LogLimits {
    fn default() -> Self {
        Self {
            max_line_bytes: MAX_EVENT_LINE_BYTES,
            segment_bytes: SEGMENT_BYTES,
            max_segment_bytes: MAX_EVENT_LOG_BYTES,
        }
    }
}

/// Where the committed entries end: a segment and the byte offset in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LogPosition {
    pub(crate) segment: u32,
    pub(crate) offset: u64,
}

/// What a scan of the log found wrong: the entry's number and why.
struct Damage {
    seq: u64,
    reason: String,
}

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
    /// A requirement stops applying to its part. The record of it stays.
    RequirementWithdrawn {
        requirement: Digest,
        reason: String,
    },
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
    /// A named person's signing key registered or revoked (decision 0004).
    PersonKey {
        record: crate::person_key::PersonKeyEvent,
    },
}

/// The run attempt associated with a command's events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunLink {
    pub run: RunId,
    pub step: StepId,
    pub attempt: u32,
}

impl EventKind {
    /// What the entry records, for a person to read, such as `part_created`
    /// or `job: job_approved`.
    pub(crate) fn name(&self) -> Result<String> {
        let value = serde_json::to_value(self)?;
        let text = |value: &serde_json::Value, key: &str| {
            value
                .get(key)
                .and_then(|found| found.as_str())
                .map(str::to_owned)
        };
        let name = text(&value, "type").unwrap_or_default();
        Ok(
            match value.get("record").and_then(|record| text(record, "kind")) {
                Some(kind) => format!("{name}: {kind}"),
                None => name,
            },
        )
    }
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
    /// The signature of the person in whose name this was written, over
    /// everything their act wrote (see [`crate::person_key`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<crate::person_key::ActSignature>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    #[serde(flatten)]
    pub body: EventBody,
    /// Digest of the canonical JSON of the stored entry without its digest.
    /// For an entry written in the current format, that is the digest of `body`.
    pub digest: Digest,
    /// Digest of the canonical JSON of the stored entry's `kind`, for an
    /// entry that carries a signature: what the signature is over.
    #[serde(skip)]
    pub content: Option<Digest>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Head {
    seq: u64,
    digest: Digest,
}

/// What an entry carries besides its kind: the run it belongs to and the
/// signature of the person who wrote it.
#[derive(Clone, Copy, Default)]
pub(crate) struct Attached<'a> {
    pub(crate) run: Option<&'a RunLink>,
    /// What the caller read of the log under the same lock: the newest
    /// entry, and where the entries end. It is not read again.
    pub(crate) known: Option<(u64, &'a Digest, LogPosition)>,
    /// One signature over all the entries written together.
    pub(crate) signed: Option<&'a crate::person_key::BatchSignature>,
}

/// Reads one line of the log, with its line break, as entry `seq` of
/// `tenant` following `prev`. The error says what is wrong with it.
fn parse_entry(
    buf: &[u8],
    seq: u64,
    tenant: &TenantId,
    prev: &Digest,
) -> std::result::Result<Event, String> {
    let text = std::str::from_utf8(buf).map_err(|error| error.to_string())?;
    let text = text.trim_end_matches('\n').trim_end_matches('\r');
    let event = line::decode(text.as_bytes())?;
    if event.body.seq != seq {
        return Err(format!("entry is numbered {}", event.body.seq));
    }
    if &event.body.tenant != tenant {
        return Err(format!("entry belongs to tenant {}", event.body.tenant));
    }
    if &event.body.prev != prev {
        return Err("entry does not follow the one before it".into());
    }
    Ok(event)
}

/// A tenant's cross-process write lock, released when dropped.
pub(crate) struct TenantLock {
    tenant: TenantId,
    /// The tenant folder the lock was taken in, so it cannot stand in for another log's lock.
    dir: PathBuf,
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
    end: LogPosition,
    head_bytes: Option<Vec<u8>>,
}

/// Outcome of reading new events since a previously known log position and digest.
pub(crate) enum TailRead {
    UpToDate,
    Delta {
        events: Vec<Event>,
        end: LogPosition,
        head_digest: Digest,
    },
    Full {
        events: Vec<Event>,
        end: LogPosition,
        head_digest: Digest,
    },
}

type TenantHeadSlot = Arc<Mutex<Option<CachedHead>>>;

/// Stores each tenant's log as one JSON object per line in
/// `<root>/<tenant>/events.jsonl` and, once that grows past a segment, in
/// `events.1.jsonl`, `events.2.jsonl` and so on.
///
/// `<root>/<tenant>/events.head` records the newest entry, so a log that has
/// lost entries from its end is detected too.
pub struct FsEventLog {
    root: PathBuf,
    limits: LogLimits,
    heads: Mutex<HashMap<TenantId, TenantHeadSlot>>,
    #[cfg(test)]
    fail_dir_sync: std::sync::atomic::AtomicBool,
}

impl FsEventLog {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_settings(root, LogLimits::default())
    }

    /// A log whose lines are at most `max_line_bytes` and whose segments are
    /// at most `max_segment_bytes`, beginning a new segment at the default
    /// size or at `max_segment_bytes` if that is smaller.
    pub fn with_limits(
        root: impl Into<PathBuf>,
        max_line_bytes: usize,
        max_segment_bytes: u64,
    ) -> Self {
        Self::with_settings(
            root,
            LogLimits {
                max_line_bytes,
                segment_bytes: SEGMENT_BYTES,
                max_segment_bytes,
            },
        )
    }

    pub fn with_settings(root: impl Into<PathBuf>, limits: LogLimits) -> Self {
        Self {
            root: root.into(),
            limits: LogLimits {
                segment_bytes: limits.segment_bytes.min(limits.max_segment_bytes),
                ..limits
            },
            heads: Mutex::new(HashMap::new()),
            #[cfg(test)]
            fail_dir_sync: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The limits this log reads and writes with.
    pub fn limits(&self) -> LogLimits {
        self.limits
    }

    pub(crate) fn root(&self) -> &std::path::Path {
        &self.root
    }

    fn head_slot(&self, tenant: &TenantId) -> Result<TenantHeadSlot> {
        let mut map = self
            .heads
            .lock()
            .map_err(|_| Error::invalid("event log", "an earlier write failed part-way"))?;
        Ok(Arc::clone(map.entry(tenant.clone()).or_default()))
    }

    /// Segment 0 is `events.jsonl`, as before the log had segments.
    fn segment_path(&self, tenant: &TenantId, segment: u32) -> PathBuf {
        let dir = self.root.join(tenant.as_str());
        if segment == 0 {
            dir.join("events.jsonl")
        } else {
            dir.join(format!("events.{segment}.jsonl"))
        }
    }

    /// The segment files of the tenant's log, in order, up to the first that
    /// is missing. Some at the end may hold only entries never committed.
    pub fn segment_files(&self, tenant: &TenantId) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut segment: u32 = 0;
        loop {
            let path = self.segment_path(tenant, segment);
            if !path.exists() {
                return files;
            }
            files.push(path);
            match segment.checked_add(1) {
                Some(next) => segment = next,
                None => return files,
            }
        }
    }

    /// The bytes of the tenant's log up to `end`: each whole segment before
    /// it, and its own segment up to its offset.
    pub(crate) fn bytes_to(&self, tenant: &TenantId, end: LogPosition) -> Result<u64> {
        let mut bytes = end.offset;
        for segment in 0..end.segment {
            let length = fs::metadata(self.segment_path(tenant, segment))?.len();
            bytes = bytes.saturating_add(length);
        }
        Ok(bytes)
    }

    fn head_path(&self, tenant: &TenantId) -> PathBuf {
        self.root.join(tenant.as_str()).join("events.head")
    }

    pub(crate) fn tenants(&self) -> Result<Vec<TenantId>> {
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

    /// The newest committed entry's number and digest, `Ok(None)` when no
    /// head exists yet. Reads only the head record, not the log.
    pub(crate) fn committed_head(&self, tenant: &TenantId) -> Result<Option<(u64, Digest)>> {
        let Some(bytes) = self.head_bytes(tenant)? else {
            return Ok(None);
        };
        let head = Self::parse_head_bytes(&bytes, 1)?;
        Ok(Some((head.seq, head.digest)))
    }

    /// Reads and verifies the whole log for a tenant.
    pub fn read(&self, tenant: &TenantId) -> Result<Vec<Event>> {
        Ok(self.read_committed_with_offset(tenant)?.0)
    }

    /// Reads and verifies the whole committed log, returning events, where
    /// the committed entries end, and the head digest.
    pub(crate) fn read_committed_with_offset(
        &self,
        tenant: &TenantId,
    ) -> Result<(Vec<Event>, LogPosition, Digest)> {
        let head_bytes = self.head_bytes(tenant)?;
        let (events, end) = self.read_against(tenant, head_bytes.as_deref())?;
        let digest = events
            .last()
            .map_or_else(Digest::zero, |last| last.digest.clone());
        Ok((events, end, digest))
    }

    /// Reads only newly appended events after `(known_seq, known_digest, known_end)`,
    /// falling back to a full verified read if the log does not continue cleanly.
    pub(crate) fn read_tail_since(
        &self,
        tenant: &TenantId,
        known_seq: u64,
        known_digest: &Digest,
        known_end: LogPosition,
    ) -> Result<TailRead> {
        let head_bytes = self.head_bytes(tenant)?;
        let Some(ref raw_head) = head_bytes else {
            if known_seq == 0
                && known_end == LogPosition::default()
                && !self.segment_path(tenant, 0).exists()
            {
                return Ok(TailRead::UpToDate);
            }
            let (events, end, head_digest) = self.read_committed_with_offset(tenant)?;
            return Ok(TailRead::Full {
                events,
                end,
                head_digest,
            });
        };
        let head = Self::parse_head_bytes(raw_head, known_seq + 1)?;
        if head.seq == known_seq && &head.digest == known_digest {
            return Ok(TailRead::UpToDate);
        }
        if head.seq > known_seq {
            if let Some((events, end)) =
                self.try_read_tail(tenant, &head, known_seq, known_digest, known_end)?
            {
                return Ok(TailRead::Delta {
                    events,
                    end,
                    head_digest: head.digest,
                });
            }
        }
        // Fallback: full verified read against the head we already read.
        let (events, end) = self.read_against(tenant, head_bytes.as_deref())?;
        let head_digest = events
            .last()
            .map_or_else(Digest::zero, |last| last.digest.clone());
        Ok(TailRead::Full {
            events,
            end,
            head_digest,
        })
    }

    fn try_read_tail(
        &self,
        tenant: &TenantId,
        head: &Head,
        known_seq: u64,
        known_digest: &Digest,
        known_end: LogPosition,
    ) -> Result<Option<(Vec<Event>, LogPosition)>> {
        match fs::metadata(self.segment_path(tenant, known_end.segment)) {
            Ok(meta) if meta.len() >= known_end.offset => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let want = head.seq - known_seq;
        match self.scan(tenant, known_end, known_seq, known_digest, want)? {
            Ok((events, end))
                if events.len() as u64 == want
                    && events.last().is_some_and(|last| last.digest == head.digest) =>
            {
                Ok(Some((events, end)))
            }
            _ => Ok(None),
        }
    }

    /// Reads up to `want` entries from `from` on, after entry `after_seq`
    /// whose digest is `prev`, going on into later segments, and says where
    /// the entries read end. Stops early at the end of the last segment.
    fn scan(
        &self,
        tenant: &TenantId,
        from: LogPosition,
        after_seq: u64,
        prev: &Digest,
        want: u64,
    ) -> Result<std::result::Result<(Vec<Event>, LogPosition), Damage>> {
        let limits = self.limits;
        let line_cap = (limits.max_line_bytes as u64).saturating_add(1);
        let mut events: Vec<Event> = Vec::new();
        let mut prev = prev.clone();
        let mut end = from;
        let mut at = from;
        let mut buf = Vec::new();
        while (events.len() as u64) < want {
            let file = match fs::File::open(self.segment_path(tenant, at.segment)) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => return Err(error.into()),
            };
            if file.metadata()?.len() < at.offset {
                return Ok(Err(Damage {
                    seq: after_seq + events.len() as u64 + 1,
                    reason: format!("segment {} is shorter than its entries", at.segment),
                }));
            }
            let mut reader = BufReader::new(file);
            reader.seek(SeekFrom::Start(at.offset))?;
            let mut segment_bytes = at.offset;
            while (events.len() as u64) < want {
                buf.clear();
                let read = (&mut reader).take(line_cap).read_until(b'\n', &mut buf)?;
                if read == 0 {
                    break;
                }
                let seq = after_seq + events.len() as u64 + 1;
                let damage = |reason: String| Ok(Err(Damage { seq, reason }));
                if buf.len() > limits.max_line_bytes {
                    return damage(format!(
                        "entry exceeds maximum line size of {} bytes",
                        limits.max_line_bytes
                    ));
                }
                segment_bytes = segment_bytes.saturating_add(buf.len() as u64);
                if segment_bytes > limits.max_segment_bytes {
                    return damage(format!(
                        "event log segment {} exceeds maximum size of {} bytes",
                        at.segment, limits.max_segment_bytes
                    ));
                }
                if !buf.ends_with(b"\n") {
                    return damage("the last entry is not complete".into());
                }
                match parse_entry(&buf, seq, tenant, &prev) {
                    Ok(event) => {
                        prev = event.digest.clone();
                        events.push(event);
                    }
                    Err(reason) => return damage(reason),
                }
            }
            end = LogPosition {
                segment: at.segment,
                offset: segment_bytes,
            };
            if (events.len() as u64) >= want {
                break;
            }
            let Some(next) = at.segment.checked_add(1) else {
                break;
            };
            at = LogPosition {
                segment: next,
                offset: 0,
            };
        }
        Ok(Ok((events, end)))
    }

    /// Reads the log against a head record read before it. Returns the
    /// entries the head commits and where they end. Anything after them was
    /// being written when a writer stopped, so it never happened.
    fn read_against(
        &self,
        tenant: &TenantId,
        head: Option<&[u8]>,
    ) -> Result<(Vec<Event>, LogPosition)> {
        match fs::metadata(self.segment_path(tenant, 0)) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.check_head(&[], head)?;
                if self.segment_path(tenant, 1).exists() {
                    return Err(Error::DamagedLog {
                        seq: 1,
                        reason:
                            "the first segment (events.jsonl) is missing but later ones are there"
                                .into(),
                    });
                }
                return Ok((Vec::new(), LogPosition::default()));
            }
            Err(error) => return Err(error.into()),
        }
        if head.is_none() && self.head_bytes(tenant)?.is_some() {
            // The first writer records an empty head before it opens the log, so this
            // log was begun after the head was read: nothing was committed then.
            return Ok((Vec::new(), LogPosition::default()));
        }
        let committed = head.and_then(parse_seq).unwrap_or(u64::MAX);
        let (events, end) = match self.scan(
            tenant,
            LogPosition::default(),
            0,
            &Digest::zero(),
            committed,
        )? {
            Ok(found) => found,
            Err(Damage { seq, reason }) => return Err(Error::DamagedLog { seq, reason }),
        };
        self.check_head(&events, head)?;
        Ok((events, end))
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
            .append_all_locked(&lock, actor, at_ms, base_seq, Attached::default(), kinds)?
            .0)
    }

    /// Refuses entries too long for one line of the log, before anybody is
    /// asked to sign them. What stands round an entry's content is allowed
    /// for, so a few that would only just fit are refused too.
    pub(crate) fn check_size(&self, kinds: &[EventKind]) -> Result<()> {
        let around = 2048 + 80 * kinds.len();
        for kind in kinds {
            if serde_json::to_vec(kind)?.len() + around > self.limits.max_line_bytes {
                return Err(Error::invalid(
                    "event",
                    format!(
                        "entry exceeds maximum line size of {} bytes",
                        self.limits.max_line_bytes
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Refuses a log whose entries go on past `head` by more than one
    /// command, or by a whole act that a person signed. A writer that stops
    /// part-way leaves at most the one it was writing, so a head with more
    /// after it is an old one: a file restored from a backup, or put back by
    /// a sync tool. The entries after it happened. So did a signed act that
    /// is all there: its person gave it, whether the head is old or the
    /// writer stopped just before it recorded the head. `head` is read again
    /// last: a second command can only have begun once it had moved on.
    pub(crate) fn check_tail(
        &self,
        tenant: &TenantId,
        end: LogPosition,
        seq: u64,
        digest: &Digest,
    ) -> Result<()> {
        let before = self.head_bytes(tenant)?;
        let (mut at, mut last, mut prev) = (end, seq, digest.clone());
        let mut first: Option<EventBody> = None;
        let mut read = 0;
        let what = loop {
            // A line that does not read or follow is what a stopped writer left.
            let next = self.scan(tenant, at, last, &prev, 1)?.ok();
            let Some((event, next)) =
                next.and_then(|(mut found, next)| found.pop().map(|event| (event, next)))
            else {
                let signed = first.as_ref().and_then(|first| match &first.signed {
                    Some(ActSignature::Batch(batch)) => Some((&first.actor, batch)),
                    _ => None,
                });
                match signed {
                    Some((actor, batch)) if batch.entries.len() == read => {
                        break format!("a whole act that {actor} signed follows it");
                    }
                    _ => return Ok(()),
                }
            };
            let one_command = first.as_ref().is_none_or(|first| {
                first.at_ms == event.body.at_ms
                    && first.actor == event.body.actor
                    && first.run == event.body.run
                    && !matches!(event.body.signed, Some(ActSignature::Batch(_)))
            });
            if !one_command {
                break "entries of more than one later command follow it".to_owned();
            }
            (at, last, prev) = (next, event.body.seq, event.digest);
            read += 1;
            first.get_or_insert(event.body);
        };
        if self.head_bytes(tenant)? != before {
            return Ok(());
        }
        Err(Error::DamagedLog {
            seq: seq + 1,
            reason: format!(
                "events.head names entry {seq} as the newest, but {what}, so it is an old copy or a program stopped just before it was written; nothing is lost: lsh verify --restore-head reads every entry and records the newest"
            ),
        })
    }

    /// Records the newest entry anew, for a log whose head is an old copy
    /// (see [`FsEventLog::check_tail`]). `accept` is given every entry that
    /// reads and follows the one before it, and refuses if they are not a
    /// sound log. A last signed act that is not all there is left out: its
    /// writer stopped part-way, and the next one sets it aside. Returns the
    /// number of the newest.
    pub(crate) fn restore_head(
        &self,
        lock: &TenantLock,
        accept: impl FnOnce(&[Event]) -> Result<()>,
    ) -> Result<u64> {
        let tenant = &lock.tenant;
        let head = self
            .head_bytes(tenant)?
            .ok_or_else(|| Error::invalid("event log", "it has no events.head to restore from"))?;
        let (mut events, end) = self.read_against(tenant, Some(&head))?;
        let (mut at, mut prev) = (
            end,
            events
                .last()
                .map_or_else(Digest::zero, |last| last.digest.clone()),
        );
        while let Ok((mut found, next)) = self.scan(tenant, at, events.len() as u64, &prev, 1)? {
            let Some(event) = found.pop() else { break };
            (at, prev) = (next, event.digest.clone());
            events.push(event);
        }
        let committed = parse_seq(&head).and_then(|seq| usize::try_from(seq).ok());
        let cut =
            events
                .iter()
                .enumerate()
                .rev()
                .find_map(|(at, event)| match &event.body.signed {
                    Some(ActSignature::Batch(batch)) => {
                        Some((at, at + batch.entries.len() > events.len()))
                    }
                    _ => None,
                });
        if let Some((at, true)) = cut {
            if committed.is_none_or(|committed| at >= committed) {
                events.truncate(at);
            }
        }
        accept(&events)?;
        let Some(last) = events.last() else {
            return Ok(0);
        };
        let (seq, digest) = (last.body.seq, last.digest.clone());
        *self
            .head_slot(tenant)?
            .lock()
            .map_err(|_| Error::invalid("event log", "an earlier write failed part-way"))? = None;
        self.publish_head(tenant, &Head { seq, digest })?;
        Ok(seq)
    }

    /// The files that hold what stopped writers left, set aside.
    pub fn set_aside_files(&self, tenant: &TenantId) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        match fs::read_dir(self.root.join(tenant.as_str())) {
            Ok(listing) => {
                for entry in listing {
                    let entry = entry?;
                    if entry.file_name().to_string_lossy().starts_with(SET_ASIDE) {
                        files.push(entry.path());
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        files.sort();
        Ok(files)
    }

    /// Moves what a writer that stopped part-way left after the committed
    /// entries out of the log, into a file of its own: bytes past `end` in
    /// its segment, and any later segment. Its command was never answered,
    /// so the entries never happened, but nothing is thrown away.
    fn set_aside_uncommitted(
        &self,
        tenant: &TenantId,
        end: LogPosition,
        head: &Head,
    ) -> Result<()> {
        let here = self.segment_path(tenant, end.segment);
        let length = match fs::metadata(&here) {
            Ok(meta) => meta.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error.into()),
        };
        let mut later = Vec::new();
        let mut segment = end.segment.checked_add(1);
        while let Some(path) = segment
            .map(|segment| self.segment_path(tenant, segment))
            .filter(|path| path.exists())
        {
            later.push(path);
            segment = segment.and_then(|segment| segment.checked_add(1));
        }
        if length <= end.offset && later.is_empty() {
            return Ok(());
        }
        self.check_tail(tenant, end, head.seq, &head.digest)?;
        let mut aside = self.new_set_aside(tenant, head.seq + 1)?;
        if length > end.offset {
            let mut file = fs::File::open(&here)?;
            file.seek(SeekFrom::Start(end.offset))?;
            std::io::copy(&mut file, &mut aside)?;
        }
        for path in &later {
            std::io::copy(&mut fs::File::open(path)?, &mut aside)?;
        }
        aside.sync_all()?;
        self.sync_dir(tenant)?;
        if length > end.offset {
            let file = OpenOptions::new().write(true).open(&here)?;
            file.set_len(end.offset)?;
            file.sync_all()?;
        }
        // The last first: a stop here leaves no gap a reader could stumble on.
        for path in later.iter().rev() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// A new file for what was found from entry `seq` on.
    fn new_set_aside(&self, tenant: &TenantId, seq: u64) -> Result<fs::File> {
        let dir = self.root.join(tenant.as_str());
        for copy in 0..u32::MAX {
            let name = match copy {
                0 => format!("{SET_ASIDE}{seq}.jsonl"),
                _ => format!("{SET_ASIDE}{seq}-{copy}.jsonl"),
            };
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dir.join(name))
            {
                Ok(file) => return Ok(file),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(Error::invalid("event log", "has too many files set aside"))
    }

    /// Takes back entries written at `at` for a batch that was not committed.
    fn undo_write(&self, file: &fs::File, tenant: &TenantId, at: LogPosition) {
        if at.offset == 0 && at.segment > 0 {
            let _ = fs::remove_file(self.segment_path(tenant, at.segment));
        } else {
            let _ = file.set_len(at.offset).and_then(|()| file.sync_all());
        }
    }

    /// `append_all` for a caller that already holds the tenant's lock.
    /// Returns the appended events and where the committed entries now end.
    pub(crate) fn append_all_locked(
        &self,
        lock: &TenantLock,
        actor: &ActorId,
        at_ms: u64,
        base_seq: Option<u64>,
        attached: Attached<'_>,
        kinds: Vec<EventKind>,
    ) -> Result<(Vec<Event>, LogPosition)> {
        let Attached { run, signed, known } = attached;
        let tenant = &lock.tenant;
        if lock.dir != self.root.join(tenant.as_str()) {
            return Err(Error::invalid(
                "event log",
                "the lock held was taken on a different log",
            ));
        }
        let limits = self.limits;
        let slot = self.head_slot(tenant)?;
        let mut cached_head = slot
            .lock()
            .map_err(|_| Error::invalid("event log", "an earlier write failed part-way"))?;
        let current_head_bytes = self.head_bytes(tenant)?;
        let cached = cached_head.as_ref().filter(|cached| {
            let on_disk = fs::metadata(self.segment_path(tenant, cached.end.segment))
                .map_or(0, |meta| meta.len());
            cached.end.offset == on_disk && cached.head_bytes == current_head_bytes
        });
        let known = known.filter(|(seq, digest, _)| {
            current_head_bytes
                .as_deref()
                .and_then(|bytes| Self::parse_head_bytes(bytes, 0).ok())
                .is_some_and(|head| head.seq == *seq && head.digest == **digest)
        });
        let (mut head, committed) = match (cached, known) {
            (Some(cached), _) => (cached.head.clone(), cached.end),
            (None, Some((seq, digest, end))) => (
                Head {
                    seq,
                    digest: digest.clone(),
                },
                end,
            ),
            (None, None) => {
                let (events, end) = self.read_against(tenant, current_head_bytes.as_deref())?;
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
                (head, end)
            }
        };
        if base_seq.is_some_and(|base| base != head.seq) {
            *cached_head = None;
            return Err(Error::invalid(
                "event log",
                "another writer changed it since it was last read; read it again and retry",
            ));
        }
        let committed_head = head.clone();
        let head_seq_before = head.seq;
        let first = head.seq + 1;
        let mut events = Vec::with_capacity(kinds.len());
        let mut lines = Vec::new();
        for kind in kinds {
            let body = EventBody {
                seq: head.seq + 1,
                at_ms,
                tenant: tenant.clone(),
                actor: actor.clone(),
                kind,
                prev: head.digest.clone(),
                run: run.cloned(),
                signed: signed.map(|batch| {
                    if head.seq + 1 == first {
                        ActSignature::Batch(Box::new(batch.clone()))
                    } else {
                        ActSignature::With { with: first }
                    }
                }),
            };
            let (event, mut line) = line::encode(body)?;
            line.push(b'\n');
            if line.len() > limits.max_line_bytes {
                return Err(Error::invalid(
                    "event",
                    format!(
                        "entry exceeds maximum line size of {} bytes",
                        limits.max_line_bytes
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
            return Ok((events, committed));
        }
        let batch = lines.len() as u64;
        if batch > limits.max_segment_bytes {
            return Err(Error::invalid(
                "event log",
                format!(
                    "the entries take {batch} bytes, more than a segment's maximum size of {} bytes",
                    limits.max_segment_bytes
                ),
            ));
        }
        // A batch that would take the current segment past its size begins
        // the next one, so a batch is never split across segments.
        let rolls =
            committed.offset > 0 && committed.offset.saturating_add(batch) > limits.segment_bytes;
        let at = if rolls {
            let segment = committed.segment.checked_add(1).ok_or_else(|| {
                Error::invalid("event log", "it has as many segments as it can number")
            })?;
            LogPosition { segment, offset: 0 }
        } else {
            committed
        };
        fs::create_dir_all(self.root.join(tenant.as_str()))?;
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
        // A reader reads a segment to its end before the next one, so nothing
        // uncommitted may stay after the committed entries.
        self.set_aside_uncommitted(tenant, committed, &committed_head)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.segment_path(tenant, at.segment))?;
        let written = file.write_all(&lines).and_then(|()| file.sync_all());
        // A new segment's file must be on disk before the head names its entries.
        let written = written.and_then(|()| if rolls { self.sync_dir(tenant) } else { Ok(()) });
        if let Err(error) = written {
            // Remove any partial entry so the earlier history stays readable.
            self.undo_write(&file, tenant, at);
            *cached_head = None;
            return Err(error.into());
        }
        let published_bytes = match self.publish_head(tenant, &head) {
            Ok(bytes) => bytes,
            Err(error) => {
                // The entries must not outlive a refused command, so take them back out.
                self.undo_write(&file, tenant, at);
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
        let end = LogPosition {
            segment: at.segment,
            offset: at.offset + batch,
        };
        *cached_head = Some(CachedHead {
            head,
            end,
            head_bytes: Some(published_bytes),
        });
        Ok((events, end))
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
        let path = log.segment_path(&tenant(), 0);
        let lines = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect();
        fs::write(&path, change(lines).join("\n") + "\n").unwrap();
    }

    /// An older writer's types had a field today's do not. Its entries hold
    /// the field and a digest over it; they must still read, and the log
    /// must still take new entries after them.
    #[test]
    fn an_entry_with_a_field_todays_type_does_not_have_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let mut last: serde_json::Value = serde_json::from_str(
            fs::read_to_string(log.segment_path(&tenant(), 0))
                .unwrap()
                .lines()
                .last()
                .unwrap(),
        )
        .unwrap();
        let object = last.as_object_mut().unwrap();
        object.remove("digest");
        object["kind"]
            .as_object_mut()
            .unwrap()
            .insert("finish".into(), "anodised".into());
        let digest = crate::canonical::digest(&last).unwrap();
        last["digest"] = digest.as_str().into();
        rewrite(&log, |mut lines| {
            lines[2] = last.to_string();
            lines
        });
        fs::write(
            log.head_path(&tenant()),
            serde_json::to_vec(&Head {
                seq: 3,
                digest: digest.clone(),
            })
            .unwrap(),
        )
        .unwrap();

        let fresh = FsEventLog::new(dir.path());
        let events = fresh.read(&tenant()).unwrap();
        assert_eq!(events[2].digest, digest);
        assert_eq!(events[2].body.kind, part_created("c"));
        let actor = ActorId::parse("mario").unwrap();
        let fourth = fresh
            .append(&tenant(), &actor, 9, part_created("d"))
            .unwrap();
        assert_eq!(fourth.body.prev, digest);
        assert_eq!(
            FsEventLog::new(dir.path()).read(&tenant()).unwrap().len(),
            4
        );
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
            let before = fs::metadata(log.segment_path(&tenant(), 0)).unwrap().len();
            rewrite(log, |mut lines| {
                lines[1] = lines[1].replace(from, to);
                lines
            });
            assert_eq!(
                fs::metadata(log.segment_path(&tenant(), 0)).unwrap().len(),
                before
            );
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
        let path = log.segment_path(&tenant(), 0);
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
            .open(log.segment_path(&tenant(), 0))
            .unwrap();
        file.write_all(b"{\"digest\":\"torn").unwrap();

        let fresh = FsEventLog::new(dir.path());
        assert_eq!(fresh.read(&tenant()).unwrap().len(), 3);
        let fourth = fresh
            .append(&tenant(), &actor, 10, part_created("e"))
            .unwrap();
        assert_eq!(fourth.body.seq, 4);
        assert_eq!(fresh.read(&tenant()).unwrap().len(), 4);
        let text = fs::read_to_string(fresh.segment_path(&tenant(), 0)).unwrap();
        assert_eq!(text.lines().count(), 4);
        assert!(!text.contains("torn"));
        // What was dropped is kept beside the log.
        let aside = fresh.set_aside_files(&tenant()).unwrap();
        assert_eq!(aside.len(), 1);
        let kept = fs::read_to_string(&aside[0]).unwrap();
        assert!(kept.contains("\"d\"") && kept.ends_with("torn"), "{kept}");
    }

    /// A head put back from a copy, or a sync tool's, with the entries of
    /// several commands after it: the entries happened, so nothing may be
    /// written over them, and they come back.
    #[test]
    fn an_old_head_is_refused_and_restored_and_its_entries_are_never_cut() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let old = fs::read(log.head_path(&tenant())).unwrap();
        let actor = ActorId::parse("mario").unwrap();
        for at in 10..14 {
            log.append(&tenant(), &actor, at, part_created(&format!("p{at}")))
                .unwrap();
        }
        let whole = fs::read(log.segment_path(&tenant(), 0)).unwrap();
        fs::write(log.head_path(&tenant()), old).unwrap();

        let fresh = FsEventLog::new(dir.path());
        let refused = fresh
            .append(&tenant(), &actor, 20, part_created("e"))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("--restore-head"), "{refused}");
        assert_eq!(fs::read(fresh.segment_path(&tenant(), 0)).unwrap(), whole);
        assert!(fresh.set_aside_files(&tenant()).unwrap().is_empty());

        let lock = fresh.lock_tenant(&tenant()).unwrap();
        assert!(fresh
            .restore_head(&lock, |_| Err(Error::invalid("log", "is not sound")))
            .is_err());
        assert_eq!(fresh.read(&tenant()).unwrap().len(), 3);
        assert_eq!(fresh.restore_head(&lock, |_| Ok(())).unwrap(), 7);
        drop(lock);
        fresh
            .append(&tenant(), &actor, 20, part_created("e"))
            .unwrap();
        assert_eq!(fresh.read(&tenant()).unwrap().len(), 8);
    }

    #[test]
    fn a_log_without_its_first_segment_is_not_an_empty_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        fs::rename(
            log.segment_path(&tenant(), 0),
            log.segment_path(&tenant(), 1),
        )
        .unwrap();
        fs::remove_file(log.head_path(&tenant())).unwrap();
        let fresh = FsEventLog::new(dir.path());
        assert!(fresh.read(&tenant()).is_err());
        let actor = ActorId::parse("mario").unwrap();
        assert!(fresh
            .append(&tenant(), &actor, 9, part_created("d"))
            .is_err());
        assert!(fresh.segment_path(&tenant(), 1).exists());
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
        assert_eq!(len, LogPosition::default());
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
        let refused = log.append_all_locked(
            &wrong,
            &actor,
            9,
            None,
            Attached::default(),
            vec![part_created("d")],
        );
        assert!(matches!(refused, Err(Error::Invalid { .. })), "{refused:?}");
        assert_eq!(log.read(&tenant()).unwrap().len(), 3);
        let right = log.lock_tenant(&tenant()).unwrap();
        let (appended, _) = log
            .append_all_locked(
                &right,
                &actor,
                9,
                None,
                Attached::default(),
                vec![part_created("d")],
            )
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
        fs::remove_file(log.segment_path(&tenant(), 0)).unwrap();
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
    fn append_refuses_a_long_line_or_a_batch_larger_than_a_segment() {
        let dir = tempfile::tempdir().unwrap();
        let actor = ActorId::parse("mario").unwrap();

        let small_line = FsEventLog::with_limits(dir.path(), 32, MAX_EVENT_LOG_BYTES);
        assert!(matches!(
            small_line.append(&tenant(), &actor, 1, part_created("a")),
            Err(Error::Invalid { .. })
        ));
        assert!(small_line.read(&tenant()).unwrap().is_empty());

        let log = log_with_three(dir.path());
        let one_line = fs::metadata(log.segment_path(&tenant(), 0)).unwrap().len() / 3;
        let narrow = FsEventLog::with_limits(dir.path(), MAX_EVENT_LINE_BYTES, one_line * 3 + 5);
        assert!(matches!(
            narrow.append_all(
                &tenant(),
                &actor,
                5,
                None,
                (0..4).map(|n| part_created(&format!("big-{n}"))).collect()
            ),
            Err(Error::Invalid { .. })
        ));
        assert_eq!(narrow.read(&tenant()).unwrap().len(), 3);
        assert_eq!(narrow.segment_files(&tenant()).len(), 1);
    }

    fn small_segments(dir: &std::path::Path, segment_bytes: u64) -> FsEventLog {
        FsEventLog::with_settings(
            dir,
            LogLimits {
                segment_bytes,
                ..LogLimits::default()
            },
        )
    }

    /// A log that once filled its whole allowance goes on in new segments,
    /// and every reader reads them as one chain.
    #[test]
    fn a_log_past_its_segment_size_goes_on_in_a_new_segment() {
        let dir = tempfile::tempdir().unwrap();
        // Three entries written as before segments, in events.jsonl alone.
        let log = log_with_three(dir.path());
        let three = fs::metadata(log.segment_path(&tenant(), 0)).unwrap().len();
        let one_line = three / 3;
        let actor = ActorId::parse("mario").unwrap();
        let small = small_segments(dir.path(), one_line * 2 + one_line / 2);
        for n in 0..5 {
            small
                .append(&tenant(), &actor, 10 + n, part_created(&format!("p{n}")))
                .unwrap();
        }
        // A batch is never split, even when it is larger than a segment.
        small
            .append_all(
                &tenant(),
                &actor,
                20,
                None,
                (0..3).map(|n| part_created(&format!("q{n}"))).collect(),
            )
            .unwrap();
        let files = small.segment_files(&tenant());
        assert_eq!(files.len(), 5, "{files:?}");
        assert_eq!(fs::metadata(&files[0]).unwrap().len(), three);
        assert!(files[1].ends_with("events.1.jsonl"));
        let per_segment: Vec<usize> = files
            .iter()
            .map(|file| fs::read_to_string(file).unwrap().lines().count())
            .collect();
        assert_eq!(per_segment, [3, 2, 2, 1, 3]);

        // A reader with the default limits reads every segment in order, and
        // each segment begins where the one before ended.
        let events = FsEventLog::new(dir.path()).read(&tenant()).unwrap();
        assert_eq!(events.len(), 11);
        let mut seen = 0;
        for (file, count) in files.iter().zip(&per_segment) {
            let first: serde_json::Value =
                serde_json::from_str(fs::read_to_string(file).unwrap().lines().next().unwrap())
                    .unwrap();
            let before = if seen == 0 {
                Digest::zero()
            } else {
                events[seen - 1].digest.clone()
            };
            assert_eq!(first["prev"], before.as_str());
            seen += count;
        }
        // A default writer goes on in the newest segment.
        let next = FsEventLog::new(dir.path())
            .append(&tenant(), &actor, 30, part_created("r"))
            .unwrap();
        assert_eq!(next.body.seq, 12);
        assert_eq!(
            fs::read_to_string(&files[4]).unwrap().lines().count(),
            4,
            "the newest segment takes the entry"
        );
    }

    #[test]
    fn a_reader_follows_new_entries_into_a_new_segment() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let one_line = fs::metadata(log.segment_path(&tenant(), 0)).unwrap().len() / 3;
        let writer = small_segments(dir.path(), one_line * 3 + one_line / 2);
        let reader = FsEventLog::new(dir.path());
        let (_, end, digest) = reader.read_committed_with_offset(&tenant()).unwrap();
        let actor = ActorId::parse("mario").unwrap();
        for n in 0..3 {
            writer
                .append(&tenant(), &actor, 10 + n, part_created(&format!("p{n}")))
                .unwrap();
        }
        assert_eq!(writer.segment_files(&tenant()).len(), 2);
        match reader.read_tail_since(&tenant(), 3, &digest, end).unwrap() {
            TailRead::Delta { events, end, .. } => {
                assert_eq!(events.len(), 3);
                assert_eq!(events[0].body.seq, 4);
                assert_eq!(end.segment, 1);
                assert_eq!(
                    end.offset,
                    fs::metadata(writer.segment_path(&tenant(), 1))
                        .unwrap()
                        .len()
                );
            }
            _ => panic!("expected the new entries alone"),
        }
    }

    #[test]
    fn a_missing_or_edited_segment_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let one_line = fs::metadata(log.segment_path(&tenant(), 0)).unwrap().len() / 3;
        let small = small_segments(dir.path(), one_line * 3 + one_line / 2);
        let actor = ActorId::parse("mario").unwrap();
        for n in 0..4 {
            small
                .append(&tenant(), &actor, 10 + n, part_created(&format!("p{n}")))
                .unwrap();
        }
        let files = small.segment_files(&tenant());
        assert_eq!(files.len(), 3);
        let middle = fs::read(&files[1]).unwrap();

        // An entry edited in place.
        let edited = String::from_utf8(middle.clone())
            .unwrap()
            .replacen("p0", "px", 2);
        fs::write(&files[1], edited).unwrap();
        assert!(matches!(
            FsEventLog::new(dir.path()).read(&tenant()),
            Err(Error::DamagedLog { seq: 4, .. })
        ));

        // A segment removed: the entries after it do not follow on.
        fs::remove_file(&files[1]).unwrap();
        assert!(matches!(
            FsEventLog::new(dir.path()).read(&tenant()),
            Err(Error::DamagedLog { seq: 4, .. })
        ));

        // The last segment removed: the head names entries that are missing.
        fs::write(&files[1], &middle).unwrap();
        fs::remove_file(&files[2]).unwrap();
        assert!(matches!(
            FsEventLog::new(dir.path()).read(&tenant()),
            Err(Error::DamagedLog { seq: 7, .. })
        ));
    }

    /// A writer that stopped after it began a segment, before the head named
    /// its entries, left entries that never happened.
    #[test]
    fn a_segment_a_stopped_writer_began_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let log = log_with_three(dir.path());
        let one_line = fs::metadata(log.segment_path(&tenant(), 0)).unwrap().len() / 3;
        let lines = fs::read(log.segment_path(&tenant(), 0)).unwrap();
        // Uncommitted entries in a segment 1 and a segment 2.
        fs::write(log.segment_path(&tenant(), 1), &lines).unwrap();
        fs::write(log.segment_path(&tenant(), 2), &lines).unwrap();
        assert_eq!(
            FsEventLog::new(dir.path()).read(&tenant()).unwrap().len(),
            3
        );

        // An entry that fits in segment 0 goes there, and the others go.
        let actor = ActorId::parse("mario").unwrap();
        let fresh = FsEventLog::new(dir.path());
        fresh
            .append(&tenant(), &actor, 4, part_created("d"))
            .unwrap();
        assert_eq!(fresh.segment_files(&tenant()).len(), 1);

        // Left again, then overwritten by a writer that begins segment 1.
        fs::write(log.segment_path(&tenant(), 1), &lines).unwrap();
        let small = small_segments(dir.path(), one_line * 4 + one_line / 2);
        small
            .append(&tenant(), &actor, 5, part_created("e"))
            .unwrap();
        assert_eq!(
            fs::read_to_string(small.segment_path(&tenant(), 1))
                .unwrap()
                .lines()
                .count(),
            1
        );
        let events = FsEventLog::new(dir.path()).read(&tenant()).unwrap();
        assert_eq!(events.len(), 5);
        assert_eq!(events[4].body.prev, events[3].digest);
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
                end,
                head_digest,
            } => {
                assert_eq!(events.len(), 2);
                assert_eq!(events[0].body.seq, 4);
                assert_eq!(events[1].body.seq, 5);
                assert!(end.segment == offset.segment && end.offset > offset.offset);
                assert_eq!(head_digest, events[1].digest);
            }
            _ => panic!("expected incremental TailRead::Delta"),
        }
    }
}
