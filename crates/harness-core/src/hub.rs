//! The hub is the only way to change anything.
//!
//! A command is checked against the tenant's current state, written to the
//! event log, and only then applied. A refused command writes nothing.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::artifact::{ArtifactStore, FsArtifactStore};
use crate::error::{Error, Result};
use crate::event::{EventKind, FsEventLog};
use crate::ids::{ActorId, Digest, PartId, TenantId};
use crate::research::ResearchCommand;
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::state::TenantState;

/// Who is asking, and for which tenant.
#[derive(Clone, Debug)]
pub struct Context {
    pub tenant: TenantId,
    pub actor: ActorId,
}

#[derive(Clone, Debug)]
pub enum Command {
    CreatePart {
        part: PartId,
        name: String,
    },
    AddArtifact {
        bytes: Vec<u8>,
        media_type: String,
        name: Option<String>,
    },
    CreateRevision {
        part: PartId,
        parent: Option<Digest>,
        artifacts: BTreeMap<String, Digest>,
        material: Option<String>,
        quantity: Option<u32>,
    },
    /// A command of the R&D harness.
    Research(ResearchCommand),
}

pub trait Clock: Send + Sync {
    /// Milliseconds since the Unix epoch, UTC.
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0)
    }
}

pub struct Hub {
    artifacts: Box<dyn ArtifactStore>,
    log: FsEventLog,
    clock: Box<dyn Clock>,
    states: Mutex<HashMap<TenantId, TenantState>>,
}

impl Hub {
    /// Opens a hub that keeps everything under `root`.
    pub fn open(root: &Path) -> Self {
        Self::with_clock(root, Box::new(SystemClock))
    }

    pub fn with_clock(root: &Path, clock: Box<dyn Clock>) -> Self {
        Self {
            artifacts: Box::new(FsArtifactStore::new(root)),
            log: FsEventLog::new(root),
            clock,
            states: Mutex::new(HashMap::new()),
        }
    }

    /// Runs one command. Never panics; a failure comes back as a refusal
    /// that says what went wrong and what to do about it.
    pub fn execute(&self, context: &Context, command: Command) -> ToolResult {
        match self.run(context, command) {
            Ok(result) => result,
            Err(error) => refusal(&error),
        }
    }

    /// The tenant's current state.
    pub fn state(&self, tenant: &TenantId) -> Result<TenantState> {
        let mut states = self.lock()?;
        Ok(self.loaded(&mut states, tenant)?.clone())
    }

    /// Reads a stored artifact that this tenant has recorded.
    pub fn artifact(&self, tenant: &TenantId, digest: &Digest) -> Result<Vec<u8>> {
        if !self.state(tenant)?.artifacts.contains_key(digest) {
            return Err(Error::not_found("artifact", digest));
        }
        self.artifacts.get(tenant, digest)
    }

    /// Rebuilds the tenant's state from the log on disk and checks that every
    /// recorded artifact is present and undamaged. Returns the rebuilt state.
    pub fn verify(&self, tenant: &TenantId) -> Result<TenantState> {
        let mut states = self.lock()?;
        let rebuilt = TenantState::replay(&self.log.read(tenant)?)?;
        for (digest, info) in &rebuilt.artifacts {
            let size = self.artifacts.verify(tenant, digest)?;
            if size != info.size {
                return Err(Error::invalid(
                    "artifact",
                    format!("{digest} is {size} bytes but was recorded as {}", info.size),
                ));
            }
        }
        states.insert(tenant.clone(), rebuilt.clone());
        Ok(rebuilt)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<TenantId, TenantState>>> {
        self.states
            .lock()
            .map_err(|_| Error::invalid("hub", "an earlier command failed part-way; reopen it"))
    }

    fn loaded<'a>(
        &self,
        states: &'a mut HashMap<TenantId, TenantState>,
        tenant: &TenantId,
    ) -> Result<&'a mut TenantState> {
        if !states.contains_key(tenant) {
            let state = TenantState::replay(&self.log.read(tenant)?)?;
            states.insert(tenant.clone(), state);
        }
        states
            .get_mut(tenant)
            .ok_or_else(|| Error::not_found("tenant", tenant))
    }

    fn run(&self, context: &Context, command: Command) -> Result<ToolResult> {
        let mut states = self.lock()?;
        let state = self.loaded(&mut states, &context.tenant)?;
        let (kind, result) = match command {
            Command::CreatePart { part, name } => {
                let result = ToolResult::success(format!("Created part {part}."))
                    .meta("part", part.as_str())
                    .next("Add the part's files with add_artifact.");
                (EventKind::PartCreated { part, name }, result)
            }
            Command::AddArtifact {
                bytes,
                media_type,
                name,
            } => {
                let digest = Digest::of(&bytes);
                if state.artifacts.contains_key(&digest) {
                    self.artifacts.put(&context.tenant, &bytes)?;
                    return Ok(ToolResult::success(format!(
                        "Artifact {digest} was already stored; nothing changed."
                    ))
                    .artifact(digest));
                }
                let kind = EventKind::ArtifactAdded {
                    artifact: digest.clone(),
                    size: bytes.len() as u64,
                    media_type,
                    name,
                };
                TenantState::check_limits(&kind)?;
                state.check(&kind)?;
                self.artifacts.put(&context.tenant, &bytes)?;
                let result = ToolResult::success(format!(
                    "Stored artifact {digest} ({} bytes).",
                    bytes.len()
                ))
                .artifact(digest)
                .next("Reference it from a revision with create_revision.");
                (kind, result)
            }
            Command::CreateRevision {
                part,
                parent,
                artifacts,
                material,
                quantity,
            } => {
                let content = RevisionContent {
                    part,
                    parent,
                    artifacts,
                    material,
                    quantity,
                };
                let revision = content.id()?;
                let mut result = ToolResult::success(format!(
                    "Created revision {revision} of part {}.",
                    content.part
                ))
                .meta("revision", revision.as_str())
                .meta("part", content.part.as_str());
                result.artifacts = content.artifacts.values().cloned().collect();
                (EventKind::RevisionCreated { revision, content }, result)
            }
            Command::Research(command) => {
                let (record, result) = state.research.plan(command)?;
                (EventKind::Research { record }, result)
            }
        };
        TenantState::check_limits(&kind)?;
        state.check(&kind)?;
        if let EventKind::RevisionCreated { content, .. } = &kind {
            // A revision may only name files that can still be read intact.
            for artifact in content.artifacts.values() {
                self.artifacts.verify(&context.tenant, artifact)?;
            }
        }
        if let EventKind::Research { record } = &kind {
            // Evidence must still be readable intact when a trial relies on it.
            for artifact in record.evidence() {
                self.artifacts.verify(&context.tenant, artifact)?;
            }
        }
        let appended = self
            .log
            .append(&context.tenant, &context.actor, self.clock.now_ms(), kind);
        let event = match appended {
            Ok(event) => event,
            Err(error) => {
                // The entry may or may not be on disk, so reload before the next command.
                states.remove(&context.tenant);
                return Err(error);
            }
        };
        state.apply(&event)?;
        Ok(result
            .meta("event_seq", event.body.seq)
            .meta("event_digest", event.digest.as_str()))
    }
}

/// The standard result for a command that was refused.
pub fn refusal(error: &Error) -> ToolResult {
    let hint = match error {
        Error::Invalid { .. } => "Correct the input and send the command again. Nothing was changed.",
        Error::NotFound { .. } => {
            "Check the identifier, or create the missing record first. Nothing was changed."
        }
        Error::DamagedArtifact { .. } | Error::DamagedLog { .. } => {
            "Stored data has been altered or is incomplete. Stop and ask a person to restore it from backup; do not retry."
        }
        Error::Io(_) | Error::Json(_) => {
            "Storage failed. Run verify to see what was recorded before trying again."
        }
    };
    ToolResult::refusal(format!("Refused: {error}."), hint)
}
