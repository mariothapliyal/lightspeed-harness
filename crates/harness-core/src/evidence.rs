//! Evidence: the recorded outcome of one check on one revision.

use serde::{Deserialize, Serialize};

use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::Digest;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceContent {
    pub revision: Digest,
    /// What was checked, for example "geometry.inspect".
    pub check: String,
    /// What did the checking, and which version of it.
    pub worker: String,
    pub worker_version: String,
    /// Artifacts the check read.
    pub inputs: Vec<Digest>,
    /// The full report, stored as an artifact.
    pub report: Digest,
    pub passed: bool,
    pub findings: Vec<String>,
    /// Identifiers of the geometry features the check found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
}

impl EvidenceContent {
    pub fn id(&self) -> Result<Digest> {
        canonical::digest(self)
    }

    pub fn validate(&self) -> Result<()> {
        if self.check.trim().is_empty() || self.worker.trim().is_empty() {
            return Err(Error::invalid(
                "evidence",
                "it does not say what was checked and by what",
            ));
        }
        if self.worker_version.trim().is_empty() {
            return Err(Error::invalid(
                "evidence",
                "it does not give the worker's version",
            ));
        }
        Ok(())
    }
}
