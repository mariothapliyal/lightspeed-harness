//! The current view of one tenant, built only by applying events in order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::event::{Event, EventKind};
use crate::ids::{Digest, PartId};
use crate::revision::RevisionContent;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub name: String,
    /// Revision identifiers, oldest first.
    pub revisions: Vec<Digest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInfo {
    pub size: u64,
    pub media_type: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantState {
    pub parts: BTreeMap<PartId, Part>,
    pub artifacts: BTreeMap<Digest, ArtifactInfo>,
    pub revisions: BTreeMap<Digest, RevisionContent>,
    /// Number of events applied.
    pub seq: u64,
}

impl TenantState {
    pub fn replay(events: &[Event]) -> Result<Self> {
        let mut state = Self::default();
        for event in events {
            state.apply(event)?;
        }
        Ok(state)
    }

    /// Checks that `kind` is allowed in this state. Used before an event is
    /// written and again when it is replayed, so both follow the same rules.
    pub fn check(&self, kind: &EventKind) -> Result<()> {
        match kind {
            EventKind::PartCreated { part, name } => {
                if name.trim().is_empty() {
                    return Err(Error::invalid("part name", "it is empty"));
                }
                if self.parts.contains_key(part) {
                    return Err(Error::invalid(
                        "part id",
                        format!("part {part} already exists"),
                    ));
                }
            }
            EventKind::ArtifactAdded {
                artifact,
                media_type,
                ..
            } => {
                if media_type.trim().is_empty() {
                    return Err(Error::invalid("media type", "it is empty"));
                }
                if self.artifacts.contains_key(artifact) {
                    return Err(Error::invalid(
                        "artifact",
                        format!("artifact {artifact} is already recorded"),
                    ));
                }
            }
            EventKind::RevisionCreated { revision, content } => {
                self.check_revision(revision, content)?;
            }
        }
        Ok(())
    }

    fn check_revision(&self, revision: &Digest, content: &RevisionContent) -> Result<()> {
        if &content.id()? != revision {
            return Err(Error::invalid(
                "revision",
                "its identifier is not the hash of its contents",
            ));
        }
        let part = self
            .parts
            .get(&content.part)
            .ok_or_else(|| Error::not_found("part", &content.part))?;
        if self.revisions.contains_key(revision) {
            return Err(Error::invalid(
                "revision",
                format!("an identical revision {revision} already exists"),
            ));
        }
        if content.artifacts.is_empty() {
            return Err(Error::invalid("revision", "it names no artifacts"));
        }
        for (role, artifact) in &content.artifacts {
            if role.trim().is_empty() {
                return Err(Error::invalid("revision", "an artifact role is empty"));
            }
            if !self.artifacts.contains_key(artifact) {
                return Err(Error::not_found("artifact", artifact));
            }
        }
        if content.quantity == Some(0) {
            return Err(Error::invalid("quantity", "it is zero"));
        }
        if let Some(material) = &content.material {
            if material.trim().is_empty() {
                return Err(Error::invalid("material", "it is empty"));
            }
        }
        match (&content.parent, part.revisions.is_empty()) {
            (None, true) => Ok(()),
            (None, false) => Err(Error::invalid(
                "revision",
                "the part already has revisions, so a parent revision must be named",
            )),
            (Some(parent), _) if part.revisions.contains(parent) => Ok(()),
            (Some(parent), _) => Err(Error::invalid(
                "parent revision",
                format!("{parent} is not a revision of part {}", content.part),
            )),
        }
    }

    pub fn apply(&mut self, event: &Event) -> Result<()> {
        self.check(&event.body.kind)?;
        match &event.body.kind {
            EventKind::PartCreated { part, name } => {
                self.parts.insert(
                    part.clone(),
                    Part {
                        name: name.clone(),
                        revisions: Vec::new(),
                    },
                );
            }
            EventKind::ArtifactAdded {
                artifact,
                size,
                media_type,
                name,
            } => {
                self.artifacts.insert(
                    artifact.clone(),
                    ArtifactInfo {
                        size: *size,
                        media_type: media_type.clone(),
                        name: name.clone(),
                    },
                );
            }
            EventKind::RevisionCreated { revision, content } => {
                if let Some(part) = self.parts.get_mut(&content.part) {
                    part.revisions.push(revision.clone());
                }
                self.revisions.insert(revision.clone(), content.clone());
            }
        }
        self.seq = event.body.seq;
        Ok(())
    }
}
