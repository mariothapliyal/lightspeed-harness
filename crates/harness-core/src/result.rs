use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ids::Digest;

/// The one shape every command returns, for people and agents alike.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub ok: bool,
    /// One or two sentences saying what happened.
    pub summary: String,
    /// Artifacts created or referenced by this command.
    pub artifacts: Vec<Digest>,
    /// Problems or warnings the caller should know about.
    pub findings: Vec<String>,
    /// What the caller can usefully do next.
    pub next_actions: Vec<String>,
    /// On failure: the likely cause and a safe way forward.
    pub recovery_hint: Option<String>,
    /// Structured details, such as new identifiers.
    pub metadata: Map<String, Value>,
}

impl ToolResult {
    pub fn success(summary: impl Into<String>) -> Self {
        Self {
            ok: true,
            summary: summary.into(),
            artifacts: Vec::new(),
            findings: Vec::new(),
            next_actions: Vec::new(),
            recovery_hint: None,
            metadata: Map::new(),
        }
    }

    pub fn refusal(summary: impl Into<String>, recovery_hint: impl Into<String>) -> Self {
        Self {
            ok: false,
            recovery_hint: Some(recovery_hint.into()),
            ..Self::success(summary)
        }
    }

    pub fn artifact(mut self, digest: Digest) -> Self {
        self.artifacts.push(digest);
        self
    }

    pub fn next(mut self, action: impl Into<String>) -> Self {
        self.next_actions.push(action.into());
        self
    }

    pub fn meta(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.metadata.insert(key.to_owned(), value.into());
        self
    }
}
