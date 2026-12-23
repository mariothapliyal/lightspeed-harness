//! Foundations of the Lightspeed harness.
//!
//! - [`artifact`]: immutable files stored under the SHA-256 of their bytes.
//! - [`event`]: an append-only, hash-chained log per tenant.
//! - [`revision`]: exact part states identified by the hash of their contents.
//! - [`state`]: the current view, rebuilt by replaying the log.
//! - [`research`]: the R&D harness: experiments, trials, verdicts and promoted practices.
//! - [`ledger`]: versioned workflow procedures.
//! - [`product`]: products, their revisions and bills of materials.
//! - [`sourcing`]: catalogue items, supplier offers and product cost.
//! - [`exchange`]: bill of materials import and export as `bom.toml`, CSV and Markdown.
//! - [`build`]: built units, line status and the as-built bill of materials.
//! - [`verification`]: product requirements, the verification matrix and assumptions.
//! - [`lots`]: deliveries, lots, serial numbers and the order of assembly.
//! - [`design`]: design submissions and the worker that rebuilds them.
//! - [`assembly`]: placements, interfaces and assembly checks.
//! - [`joint`]: screwed joints, judged from the stack along each hole's axis.
//! - [`study`]: design studies, ranking and the review packet.
//! - [`gate`]: maturity gates and change impact.
//! - [`autonomy`]: design classes, design autonomy levels and product task suite results.
//! - [`tooling`]: cutting tool definitions, assemblies, measurements, loading and wear.
//! - [`job`]: machining job files, pipeline results and the release gate's inputs.
//! - [`hub`]: the only way to change anything, through typed commands.
//! - [`units`]: lengths that always carry their unit.
//! - [`requirement`]: requirements and open questions, each with its source.
//! - [`intake`]: reads plain-text requests into requirements and questions.
//! - [`evidence`]: the recorded outcome of a check, with what produced it.
//! - [`geometry`]: the contract with geometry workers and their reports.
//!
//! Every record belongs to one tenant. Nothing is edited in place.

// The helpers of the proofs in `tests/common` name this crate from outside.
#[cfg(test)]
extern crate self as harness_core;

/// Writes a domain's command names once. `kind()` on the command type and
/// the domain's `COMMAND_KINDS` list both come from the same
/// `pattern => "name"` list, so a name cannot be added to one and missed in
/// the other. The hub's router reads `COMMAND_KINDS`.
///
/// `reads` after the name says that the command only reads: it commits no
/// event and stores no artifact. The hub then runs it without the tenant's
/// lock, a person who signs is asked for nothing, and the gateway's tool list
/// tells agents so.
macro_rules! command_names {
    ($command:ty { $($variant:pat => $name:literal $($reads:ident)?),+ $(,)? }) => {
        impl $command {
            /// The command's stable name.
            pub fn kind(&self) -> &'static str {
                match self {
                    $($variant => $name,)+
                }
            }

            /// Whether the command only reads.
            pub fn is_read_only(&self) -> bool {
                match self {
                    $($variant => command_reads!($($reads)?),)+
                }
            }
        }

        /// Every hub command name of this domain, for the router's name list.
        pub const COMMAND_KINDS: &[&str] = &[$($name),+];

        /// The same names, each with whether the command only reads.
        pub(crate) const READS: &[(&str, bool)] = &[$(($name, command_reads!($($reads)?))),+];
    };
}

/// Whether a command's line in its list ends in `reads`.
macro_rules! command_reads {
    () => {
        false
    };
    (reads) => {
        true
    };
}

pub mod artifact;
pub mod assembly;
pub mod auth;
pub mod autonomy;
pub mod build;
pub mod canonical;
mod currency;
pub mod design;
pub mod error;
pub mod event;
pub mod evidence;
pub mod exchange;
pub mod gate;
pub mod geometry;
pub mod hub;
pub mod ids;
pub mod intake;
pub mod job;
pub mod joint;
pub mod ledger;
pub mod lots;
pub mod order;
pub mod person_key;
pub mod product;
pub mod requirement;
pub mod research;
pub mod result;
pub mod revision;
mod rules;
pub mod shop;
pub mod sourcing;
pub mod state;
pub mod study;
pub mod tooling;
pub mod units;
pub mod verification;

pub use error::{Error, Result};
pub use event::RunLink;
pub use hub::{Command, Context, Hub, Role};
pub use ids::{
    ActorId, BuildId, CatalogueId, CutterId, CutterSerial, DesignClassId, Digest, ExperimentId,
    FixtureId, HolderId, JobId, LotId, MaterialForcesId, PartId, PracticeId, ProcedureId,
    ProductId, RunId, SerialId, SetupId, StepId, StockId, StudyId, TenantId, ToolAssemblyId,
};
pub use ledger::LedgerCommand;
pub use order::OrderCommand;
pub use product::ProductCommand;
pub use research::ResearchCommand;
pub use result::ToolResult;
pub use sourcing::SourcingCommand;
pub use tooling::ToolingCommand;
pub use units::{Length, LengthUnit};

/// Git commit that built this harness, with `-dirty` for changed tracked files.
pub const HARNESS_COMMIT: Option<&str> = match option_env!("HARNESS_COMMIT") {
    Some(commit) if !commit.is_empty() => Some(commit),
    _ => None,
};
