//! Foundations of the Lightspeed harness.
//!
//! - [`artifact`]: immutable files stored under the SHA-256 of their bytes.
//! - [`event`]: an append-only, hash-chained log per tenant.
//! - [`revision`]: exact part states identified by the hash of their contents.
//! - [`state`]: the current view, rebuilt by replaying the log.
//! - [`research`]: the R&D harness: experiments, trials, verdicts and promoted practices.
//! - [`hub`]: the only way to change anything, through typed commands.
//!
//! Every record belongs to one tenant. Nothing is edited in place.

pub mod artifact;
pub mod canonical;
pub mod error;
pub mod event;
pub mod hub;
pub mod ids;
pub mod research;
pub mod result;
pub mod revision;
pub mod state;

pub use error::{Error, Result};
pub use hub::{Command, Context, Hub};
pub use ids::{ActorId, Digest, ExperimentId, PartId, PracticeId, TenantId};
pub use research::ResearchCommand;
pub use result::ToolResult;
