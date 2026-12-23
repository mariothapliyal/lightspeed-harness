//! `lsh`: a command-line client for the harness hub. Prints each result as JSON.

mod auth;
mod command_catalogue;
mod job;
mod job_check;
mod order;
mod run_ledger;
#[cfg(target_os = "linux")]
mod sandbox_linux;
mod sign;
mod tooling;
mod worker;

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use base64::{engine::general_purpose::STANDARD, Engine};
use clap::{Args, Parser, Subcommand};
use harness_cam::LocalCamEngine;
use harness_core::artifact::MAX_ARTIFACT_BYTES;
use harness_core::assembly::AssemblyCommand;
use harness_core::autonomy::{AutonomyCommand, ClassContent, DesignLevel, Versions};
use harness_core::build::{BuildCommand, LineRef, Source as BuildSource};
use harness_core::design::{
    DesignCommand, DesignRequestInput, FileBytes, ParameterEdit, Prediction, PreflightInput,
    ProposalInput, ProposalSource, SourceInput, SubmitInput, MAX_SOURCE_BYTES, MAX_SOURCE_FILES,
};
use harness_core::exchange::{self, Format};
use harness_core::gate::{ChangeRequest, GateCommand, GateTarget, Level};
use harness_core::lots::UnitCommand;
use harness_core::product::{Item, Line, ProductCommand, Target};
use harness_core::requirement::{
    Measure, QuestionContent, RequirementContent, RequirementKind, Source,
};
use harness_core::research::stock_model::{record_stock_trial, StockTrialSpec};
use harness_core::research::{Number, Outcome, ResearchCommand, Subject, TruthKind};
use harness_core::shop::ServiceTier;
use harness_core::sourcing::SourcingCommand;
use harness_core::study::{Reported, StudyCommand};
use harness_core::verification::VerificationCommand;
use harness_core::{
    ActorId, BuildId, CatalogueId, Command, Context, DesignClassId, Digest, Error, ExperimentId,
    Hub, Length, LengthUnit, PartId, PracticeId, ProductId, Role, StudyId, TenantId,
};
use harness_gateway::http::{
    Credentials, HttpConfig, HttpServer, DEFAULT_MAX_BODY_BYTES,
    DEFAULT_MAX_CONNECTIONS_PER_ADDRESS, DEFAULT_MAX_WORKERS, DEFAULT_TRIAL_RATE_LIMIT_PER_MINUTE,
    DEFAULT_TRIAL_REGISTRATIONS_PER_ADDRESS_PER_HOUR, DEFAULT_TRIAL_STORAGE_QUOTA_BYTES,
};
use harness_gateway::{mcp, Identity};
use harness_geometry::LocalGeometryWorker;

#[derive(Parser)]
#[command(name = "lsh", version, about = "Lightspeed harness command line")]
struct Cli {
    /// Directory that holds the harness data.
    #[arg(long, env = "LSH_ROOT", global = true)]
    root: Option<PathBuf>,
    /// Tenant the command runs for.
    #[arg(long, env = "LSH_TENANT", global = true)]
    tenant: Option<String>,
    /// Person or agent issuing the command.
    #[arg(long, env = "LSH_ACTOR", global = true)]
    actor: Option<String>,
    /// Tenant holding the shop's declared machine profiles and price book.
    #[arg(long, env = "LSH_SHOP", global = true)]
    shop: Option<String>,
    /// The design worker's declaration file, for rebuilding submitted design source.
    #[arg(long, env = "LSH_DESIGN_WORKER", global = true)]
    design_worker: Option<PathBuf>,
    /// The assembly worker's declaration file, for reading exact geometry.
    #[arg(long, env = "LSH_ASSEMBLY_WORKER", global = true)]
    assembly_worker: Option<PathBuf>,
    /// Link a hub command to an open attempt as RUN/STEP/ATTEMPT.
    #[arg(long, global = true, value_name = "RUN/STEP/ATTEMPT")]
    link: Option<String>,
    /// Sign the command with this P-256 private key (PEM), as a person with a registered key.
    #[arg(long, env = "LSH_SIGN_KEY", global = true, value_name = "PATH")]
    sign_key: Option<PathBuf>,
    /// Ask the program that started lsh for a signature when one is needed: lsh prints one line of JSON, {"sign": ...}, and reads one line back.
    #[arg(long, global = true, conflicts_with = "sign_key")]
    sign_with_caller: bool,
    #[command(subcommand)]
    action: Action,
}

/// A named person's signing key (decision 0004).
#[derive(Subcommand)]
enum Person {
    /// Make a new P-256 key in a PEM file only this account may read, and print its public key.
    NewKey {
        #[arg(long)]
        out: PathBuf,
    },
    /// Register a key that signs an approver's acts from now on. The first in a tenant is signed with itself; later ones by an approver who has a key.
    RegisterKey {
        /// The SEC1 P-256 public key in hex. Defaults to the public half of --sign-key.
        #[arg(long)]
        public_key: Option<String>,
        /// Whose key it is, when you admit another approver's. Defaults to you.
        #[arg(long)]
        person: Option<String>,
        /// A second key for the same person, kept somewhere else: a key file, or a public key in hex.
        #[arg(long, value_name = "PATH|HEX")]
        recovery_key: Option<String>,
        /// Go ahead though this would be the only key that can sign in the tenant.
        #[arg(long, conflicts_with = "recovery_key")]
        no_recovery: bool,
    },
    /// Revoke a key: your own, or another approver's lost one.
    RevokeKey { person: String, key: String },
    /// List the tenant's signing keys.
    Keys,
}

#[derive(Subcommand)]
enum Action {
    /// Create a part.
    CreatePart { part: String, name: String },
    /// Store a file and record it.
    AddArtifact {
        file: PathBuf,
        #[arg(long)]
        media_type: String,
    },
    /// Read a stored artifact's metadata and bytes (base64 JSON, or written to --out).
    GetArtifact {
        artifact: String,
        /// Write raw artifact bytes to this file instead of returning bytes_base64 in JSON.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Create a revision of a part.
    CreateRevision {
        part: String,
        /// The revision this one replaces. Required unless it is the part's first.
        #[arg(long)]
        parent: Option<String>,
        /// An artifact as ROLE=DIGEST. May be given more than once.
        #[arg(long = "artifact", required = true)]
        artifacts: Vec<String>,
        #[arg(long)]
        material: Option<String>,
        #[arg(long)]
        quantity: Option<u32>,
        /// The length unit of a role whose file has none, as ROLE=UNIT (um, mm, cm, m, in, ft).
        #[arg(long = "unit")]
        units: Vec<String>,
    },
    /// Read a recorded plain-text request into unconfirmed requirements and open questions.
    ReadIntake { part: String, artifact: String },
    /// Record a dimension you state, as NOMINAL UPPER LOWER with units, e.g. "20 mm" "0.021 mm" "0 mm".
    AddDimension {
        part: String,
        nominal: String,
        #[arg(allow_hyphen_values = true)]
        upper: String,
        #[arg(allow_hyphen_values = true)]
        lower: String,
        /// What the size measures: diameter, or length (a hole's depth).
        #[arg(long)]
        measure: Option<String>,
        /// The feature it applies to, as named by inspect-geometry.
        #[arg(long)]
        feature: Option<String>,
        /// What you were told or read, in your words.
        #[arg(long)]
        said: String,
    },
    /// Record a requirement a recorded file states, quoting bytes START..END of it exactly.
    /// REQUIREMENT is its JSON, e.g. {"kind":"material","spec":"Aluminium 6061-T6"}.
    AddFileRequirement {
        part: String,
        artifact: String,
        #[arg(long)]
        start: u64,
        #[arg(long)]
        end: u64,
        #[arg(long, allow_hyphen_values = true)]
        excerpt: String,
        #[arg(long)]
        requirement: String,
        /// The feature it applies to, as named by inspect-geometry.
        #[arg(long)]
        feature: Option<String>,
    },
    /// Take back a requirement of a part that no longer applies, saying why
    WithdrawRequirement {
        requirement: String,
        #[arg(long)]
        reason: String,
    },
    /// Raise an open question about a part.
    RaiseQuestion {
        part: String,
        text: String,
        /// Why it is asked, in your words.
        #[arg(long)]
        said: String,
    },
    /// Confirm a requirement, optionally tying it to a feature.
    ConfirmRequirement {
        requirement: String,
        #[arg(long)]
        feature: Option<String>,
    },
    /// Answer an open question.
    AnswerQuestion { question: String, answer: String },
    /// Check, measure and find features in a revision's file.
    InspectGeometry {
        revision: String,
        #[arg(long, default_value = "geometry")]
        role: String,
        /// A second file of the same part to measure by another method and compare.
        #[arg(long)]
        cross_check: Option<String>,
    },
    /// Read a revision's latest recorded geometry inspection.
    SummarizeGeometry { revision: String },
    /// Draw a revision's file as SVG, for display only.
    RenderGeometry {
        revision: String,
        #[arg(long, default_value = "geometry")]
        role: String,
    },
    /// Check the part's requirements against a revision.
    CheckRequirements { revision: String },
    /// Run R&D experiments and manage the practices they prove.
    #[command(subcommand)]
    Research(Research),
    /// Keep the tool library, machine loading, tool life and cutting data.
    #[command(subcommand)]
    Tooling(tooling::Action),
    /// Import machining jobs, run the CAM pipeline on them and read the results.
    #[command(subcommand)]
    Job(job::Action),
    /// Record and inspect as-run workflows.
    #[command(subcommand)]
    Run(run_ledger::Action),
    /// Record products, their bills of materials and where items are used.
    #[command(subcommand)]
    Product(Product),
    /// Record a built unit: what was ordered, received, made and substituted.
    #[command(subcommand)]
    Build(Build),
    /// Record product requirements and how each is verified.
    #[command(subcommand)]
    Requirement(Requirement),
    /// Record what work assumes, and a person's answers.
    #[command(subcommand)]
    Assume(Assume),
    /// Check how a product's items fit together, and import STEP assemblies.
    #[command(subcommand)]
    Assembly(Assembly),
    /// Compare many candidates for one question; the hub ranks them.
    #[command(subcommand)]
    Study(Study),
    /// Check, accept findings of and pass a product revision's maturity gates.
    #[command(subcommand)]
    Gate(Gate),
    /// Design classes, autonomy levels, versions in force and suite runs.
    #[command(subcommand)]
    Autonomy(Autonomy),
    /// Hand in a design for the hub to rebuild and check.
    #[command(subcommand)]
    Design(Design),
    /// Record what bought-in items must be.
    #[command(subcommand)]
    Catalogue(Catalogue),
    /// Record and review supplier offers.
    #[command(subcommand)]
    Offer(Offer),
    /// Declare a shop machine profile from its JSON file.
    DeclareMachineProfile { file: PathBuf },
    /// Declare the shop price book from its JSON file.
    DeclarePriceBook { file: PathBuf },
    /// List declared shop machine profiles and materials.
    GetCapabilities,
    /// Check a revision against the declared shop machines.
    CheckDfm { revision: String },
    /// Propose changes addressing DFM findings and estimate their cost effects.
    ProposeOptions { revision: String },
    /// Request an NZD quote for a checked revision.
    RequestQuote {
        revision: String,
        #[arg(long)]
        quantity: Option<u32>,
        /// standard or expedite.
        #[arg(long)]
        service_tier: Option<String>,
    },
    /// Read a quote, including whether it is valid, expired, or void.
    GetQuote { quote: String },
    /// Compare two recorded quotes and show price and quantity deltas.
    CompareQuotes { a: String, b: String },
    /// Manage customer orders, spending mandates, fulfillment, shop queue and handoffs.
    #[command(subcommand)]
    Order(order::Action),
    /// Manage hub-backed gateway bearer credentials (issue, revoke, list; zero-downtime).
    #[command(subcommand)]
    Auth(auth::Action),
    /// Register and revoke the keys that sign a named person's acts.
    #[command(subcommand)]
    Person(Person),
    /// Serve MCP tools over stdio for the configured tenant and actor, as a customer.
    ServeMcp {
        /// Serve as Lightspeed staff, which adds the product development tools.
        #[arg(long)]
        staff: bool,
        /// Restrict staff MCP to the Design tools for this part, revision and request.
        #[arg(long, requires_all = ["staff", "design_revision", "design_request"])]
        design_part: Option<String>,
        #[arg(long, requires = "design_part")]
        design_revision: Option<String>,
        #[arg(long, requires = "design_part")]
        design_request: Option<String>,
        /// Restrict staff MCP to the saved parts and revisions in this Mac Design target file.
        #[arg(long, requires = "staff", conflicts_with = "design_part")]
        design_active: Option<PathBuf>,
    },
    /// Serve tools and MCP Streamable HTTP over HTTP; keep it on loopback or behind a TLS proxy.
    ServeHttp {
        #[arg(long, default_value = "127.0.0.1:8080")]
        bind: String,
        /// Optional JSON mapping of static bearer tokens to tenant, actor and, for staff, "role": "staff".
        /// Hub-backed tokens (`lsh auth issue`) and trial tokens also authenticate live when --shop is set.
        #[arg(long)]
        credentials: Option<PathBuf>,
        /// Maximum HTTP request body size, in bytes.
        #[arg(long, default_value_t = DEFAULT_MAX_BODY_BYTES)]
        max_body_bytes: u64,
        /// Maximum concurrent HTTP worker threads, which is also the most
        /// connections open at once; more are answered 503.
        #[arg(long, default_value_t = DEFAULT_MAX_WORKERS)]
        max_workers: usize,
        /// Most connections one client address may hold open at once (an
        /// IPv6 client is counted by its /64). A trusted proxy is not limited.
        #[arg(long, default_value_t = DEFAULT_MAX_CONNECTIONS_PER_ADDRESS)]
        max_connections_per_address: usize,
        /// Address of a reverse proxy in front of the server (repeat for
        /// more). Its connections are not limited per address.
        #[arg(long = "trusted-proxy", value_name = "IP")]
        trusted_proxies: Vec<std::net::IpAddr>,
        /// Optional per-token rate limit (requests per minute; omit for unlimited).
        #[arg(long)]
        rate_limit_per_minute: Option<u32>,
        /// Public base URL (e.g. https://api.lightspeed.nz) advertised in discovery manifests and OpenAPI.
        #[arg(long, env = "LSH_PUBLIC_URL")]
        public_url: Option<String>,
        /// Emit structured JSON access logs (without tokens) to stderr.
        #[arg(long)]
        access_log: bool,
        /// Enable proprietary trial onboarding (POST /v1/tokens/trial)
        /// minting isolated $0-mandate trial credentials.
        #[arg(long)]
        allow_trial_registration: bool,
        /// Rate limit for POST /v1/tokens/trial across all callers (requests
        /// per minute): a ceiling behind the per-address limit.
        #[arg(long, default_value_t = 30)]
        trial_registrations_per_minute: u32,
        /// Trial sign-ups one client address may make in an hour (an IPv6
        /// client is counted by its /64; behind a --trusted-proxy, the address
        /// is the last in X-Forwarded-For).
        #[arg(long, default_value_t = DEFAULT_TRIAL_REGISTRATIONS_PER_ADDRESS_PER_HOUR)]
        trial_registrations_per_address_per_hour: u32,
        /// Calls one trial token may make in a minute.
        #[arg(long, default_value_t = DEFAULT_TRIAL_RATE_LIMIT_PER_MINUTE)]
        trial_rate_limit_per_minute: u32,
        /// What one trial tenant may store, in MiB, before calls that write
        /// are refused; a trial request body may be no larger.
        #[arg(long, default_value_t = DEFAULT_TRIAL_STORAGE_QUOTA_BYTES / (1024 * 1024))]
        trial_storage_quota_mib: u64,
        /// Lifetime in hours for self-registered trial tokens.
        #[arg(long, default_value_t = 24)]
        trial_ttl_hours: u64,
        /// For local development only: run a design or assembly worker
        /// declared "sandbox": "none", which runs with this account's files
        /// and network. Still refused for more than one tenant.
        #[arg(long)]
        allow_unsandboxed_workers: bool,
    },
    /// Show the tenant's current state.
    State,
    /// Rebuild the state from the log and check every stored artifact.
    Verify {
        /// First record the newest entry again, when events.head is an old copy: every entry after it is read and checked, and none is lost.
        #[arg(long)]
        restore_head: bool,
    },
    /// Print, as JSON, every lsh command and flag, every hub command name and
    /// every gateway tool with its input schema. Reads no data.
    Commands,
}

#[derive(Subcommand)]
enum Research {
    /// Open an experiment from a JSON specification that fixes its pass rule.
    Open { experiment: String, spec: PathBuf },
    /// Record one trial of one arm.
    Trial {
        experiment: String,
        #[arg(long)]
        arm: String,
        /// Which try on this arm the trial is, starting at 1. The hub refuses a
        /// number that is not the arm's next, so one try is never recorded twice.
        #[arg(long)]
        attempt: u32,
        /// How the numbers were obtained: measured or simulated.
        #[arg(long)]
        truth: String,
        /// A measurement as METRIC=VALUE. May be given more than once.
        #[arg(long = "measure")]
        measurements: Vec<String>,
        /// Digest of a stored artifact that proves the trial. May be given more than once.
        #[arg(long = "evidence")]
        evidence: Vec<String>,
        /// Record the trial as failed, with the reason.
        #[arg(long)]
        failed: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Run a stock-model JSON specification and record a simulated trial.
    SimulateStock {
        experiment: String,
        #[arg(long)]
        arm: String,
        spec: PathBuf,
    },
    /// Close an experiment. The hub computes the verdict from the recorded trials.
    Conclude { experiment: String },
    /// Promote a supported arm to a practice.
    Promote {
        experiment: String,
        #[arg(long)]
        arm: String,
        #[arg(long)]
        practice: String,
        #[arg(long)]
        statement: String,
    },
    /// Retire a practice that should no longer be used.
    Retire {
        practice: String,
        #[arg(long)]
        reason: String,
    },
    /// Print one experiment: its specification, trials and conclusion.
    Show { experiment: String },
    /// List practices in force, narrowed by subject and conditions.
    Practices {
        /// strategy, tool, material, setting or design.
        #[arg(long)]
        subject: Option<String>,
        /// A condition as KEY=VALUE. May be given more than once.
        #[arg(long = "condition")]
        conditions: Vec<String>,
    },
}

#[derive(Subcommand)]
enum Product {
    /// Create a product.
    Create { product: String, name: String },
    /// Record a product revision from a JSON list of lines.
    Revise {
        product: String,
        /// A JSON file holding a list of lines, each with designator, item, quantity and route.
        lines: PathBuf,
        /// The product revision this one replaces. Required unless it is the product's first.
        #[arg(long)]
        parent: Option<String>,
        #[command(flatten)]
        change: ChangeArgs,
    },
    /// Record a product revision whose lines name the latest revision of each part and sub-assembly.
    Update {
        product: String,
        #[command(flatten)]
        change: ChangeArgs,
    },
    /// Show what a change from one product revision to another makes stale.
    Impact { from: String, to: String },
    /// Show the engineering bill of materials of a product revision.
    Bom {
        revision: String,
        /// Also total every item through all sub-assemblies.
        #[arg(long)]
        flat: bool,
    },
    /// Add the rows of a parts list (bom.toml, CSV or a Markdown table) to a product.
    Import {
        product: String,
        file: PathBuf,
        /// bom-toml, csv or markdown. Taken from the file name when left out.
        #[arg(long)]
        format: Option<String>,
        #[command(flatten)]
        change: ChangeArgs,
    },
    /// Write a product revision's bill of materials, or its cost, as text.
    Export {
        revision: String,
        /// csv, markdown or bom-toml.
        #[arg(long)]
        format: String,
        /// Export the cost at this build quantity instead of the bill of materials.
        #[arg(long)]
        cost_quantity: Option<u32>,
        /// Write the text to this file instead of putting it in the reply.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Record a provisional cost for an item from a JSON file, with its reasoning.
    Estimate { estimate: PathBuf },
    /// Cost a product revision in NZD, ex GST first, at each build quantity.
    Cost {
        revision: String,
        /// A build quantity. May be given more than once.
        #[arg(long = "quantity", required = true)]
        quantities: Vec<u32>,
    },
    /// Find every product revision that uses an item. Give exactly one option.
    WhereUsed {
        /// Any revision of this part.
        #[arg(long, group = "target")]
        part: Option<String>,
        /// Any revision of this product.
        #[arg(long, group = "target")]
        product: Option<String>,
        /// One exact part revision.
        #[arg(long, group = "target")]
        part_revision: Option<String>,
        /// One exact product revision.
        #[arg(long, group = "target")]
        product_revision: Option<String>,
        /// One stored file used as an external item.
        #[arg(long, group = "target")]
        artifact: Option<String>,
    },
}

/// Why a new revision of a baselined product is made, and what it closes.
#[derive(Args)]
struct ChangeArgs {
    /// Why this change is made. Required once the product is baselined, until a change from
    /// that baseline is recorded.
    #[arg(long)]
    reason: Option<String>,
    /// A gate finding key, or a failed requirement, this change closes. May be given more than once.
    #[arg(long = "closes", requires = "reason")]
    closes: Vec<String>,
}

impl ChangeArgs {
    fn request(self) -> Option<ChangeRequest> {
        self.reason.map(|reason| ChangeRequest {
            reason,
            closes: self.closes,
        })
    }
}

/// One line of a build, named by its item. Give exactly one of the first three.
#[derive(Args)]
struct LineArgs {
    #[arg(long, group = "line_item")]
    catalogue: Option<String>,
    #[arg(long, group = "line_item")]
    part_revision: Option<String>,
    #[arg(long, group = "line_item")]
    artifact: Option<String>,
    /// Needed only when the item is on more than one line: each, mm, g or ml.
    #[arg(long)]
    unit: Option<String>,
    /// Needed only when the item is on more than one line: make, buy or buy_custom.
    #[arg(long)]
    route: Option<String>,
}

#[derive(Subcommand)]
enum Build {
    /// Start a build of a product revision.
    Start {
        build: String,
        revision: String,
        /// How many units the build makes.
        #[arg(long)]
        quantity: u32,
    },
    /// Set a line's status: to_get, ordered, received, to_make, in_work or made.
    Status {
        build: String,
        status: String,
        #[command(flatten)]
        line: LineArgs,
        /// The recorded offer the items were bought against.
        #[arg(long, group = "source")]
        offer: Option<String>,
        /// The supplier's order number, with --offer.
        #[arg(long, requires = "offer")]
        order_reference: Option<String>,
        /// The recorded run that made the items.
        #[arg(long, group = "source")]
        run: Option<String>,
        /// The items came from stock on hand; say which.
        #[arg(long, group = "source")]
        stock: Option<String>,
    },
    /// Record that a different item was used on a line, with the reason.
    Substitute {
        build: String,
        #[command(flatten)]
        line: LineArgs,
        #[arg(long, group = "with")]
        with_catalogue: Option<String>,
        #[arg(long, group = "with")]
        with_part_revision: Option<String>,
        #[arg(long, group = "with")]
        with_artifact: Option<String>,
        #[arg(long)]
        reason: String,
    },
    /// Record one delivery of some of a line's items, from one lot.
    Receive {
        build: String,
        #[command(flatten)]
        line: LineArgs,
        /// How much arrived, in the line's unit.
        #[arg(long)]
        quantity: String,
        /// The lot the items came from, as the supplier or shop names it.
        #[arg(long)]
        lot: String,
        #[arg(long, group = "source")]
        offer: Option<String>,
        #[arg(long, requires = "offer")]
        order_reference: Option<String>,
        #[arg(long, group = "source")]
        run: Option<String>,
        #[arg(long, group = "source")]
        stock: Option<String>,
        /// Why more arrived, once the line is in hand or the build finished.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Correct a delivery that was recorded wrong. What you give replaces what
    /// was recorded; give nothing to withdraw it. Only a person named in the
    /// sourcing policy may.
    CorrectDelivery {
        build: String,
        #[command(flatten)]
        line: LineArgs,
        /// Its place in the line's deliveries, from 0, as as-built lists them.
        #[arg(long)]
        delivery: usize,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        quantity: Option<String>,
        #[arg(long)]
        lot: Option<String>,
        #[arg(long, group = "source")]
        offer: Option<String>,
        #[arg(long, requires = "offer")]
        order_reference: Option<String>,
        #[arg(long, group = "source")]
        run: Option<String>,
        #[arg(long, group = "source")]
        stock: Option<String>,
    },
    /// Correct an install that was recorded wrong, or record that a part was
    /// taken out and what was fitted instead. Only a person named in the
    /// sourcing policy may.
    CorrectInstall {
        build: String,
        #[command(flatten)]
        line: LineArgs,
        /// Its place in the line's installs, from 0, as as-built lists them.
        #[arg(long)]
        install: usize,
        #[arg(long)]
        reason: String,
        /// The part was in the unit and was taken out. Without this, the
        /// record was wrong from the start.
        #[arg(long)]
        taken_out: bool,
        /// The unit that holds the part.
        #[arg(long)]
        serial: Option<String>,
        /// The lot it is from.
        #[arg(long)]
        lot: Option<String>,
        #[arg(long)]
        quantity: Option<String>,
    },
    /// Give each unit of a build its serial number.
    Serials { build: String, serials: Vec<String> },
    /// Record that a unit holds some of a lot.
    Install {
        build: String,
        #[command(flatten)]
        line: LineArgs,
        #[arg(long)]
        serial: String,
        #[arg(long)]
        lot: String,
        #[arg(long)]
        quantity: String,
    },
    /// Find every delivery of a lot and every unit that holds it.
    WhereLot { lot: String },
    /// Propose the order of assembly from a JSON list of steps, each with title, tool and items.
    PlanAssembly { revision: String, steps: PathBuf },
    /// Confirm the assembly order. Only a person named in the sourcing policy may.
    ConfirmAssembly {
        revision: String,
        /// The digest of the plan that was read, as plan-assembly returned it.
        #[arg(long)]
        plan: String,
    },
    /// Finish a build once every line is received or made.
    Finish { build: String },
    /// Show what went into a build and how it differs from the design.
    AsBuilt { build: String },
    /// Draft an assembly procedure for the run ledger from a product revision.
    DraftProcedure { revision: String },
}

#[derive(Subcommand)]
enum Requirement {
    /// Propose a product requirement from a JSON file: product, statement, source, and optionally method and check.
    Add { requirement: PathBuf },
    /// Confirm a proposed requirement. Only a person named in the sourcing policy may.
    Confirm { requirement: String },
    /// Withdraw a requirement, with the reason.
    Withdraw {
        requirement: String,
        #[arg(long)]
        reason: String,
    },
    /// Run every hub check of the product's confirmed requirements on a product revision.
    Check { revision: String },
    /// Record an inspection, test, demonstration or outside analysis from a JSON file.
    Record { result: PathBuf },
    /// Show each requirement's state for a product revision.
    Matrix { revision: String },
    /// Have the hub read a stored FieldCraft report about a part of a product revision.
    Structural {
        product_revision: String,
        /// Digest of the stored report, as the FieldCraft worker wrote it.
        report: String,
    },
}

#[derive(Subcommand)]
enum Assume {
    /// Record an assumption from a JSON file: product, question and assumed answer.
    Record {
        assumption: PathBuf,
        /// A product revision that rests on it. May be given more than once.
        #[arg(long = "revision")]
        revisions: Vec<String>,
    },
    /// Record that a product revision rests on an assumption.
    RestOn {
        assumption: String,
        revision: String,
    },
    /// Answer an assumption: confirm it, or give the different answer.
    Answer {
        assumption: String,
        #[arg(long, group = "reply", required = true)]
        confirm: bool,
        #[arg(long, group = "reply")]
        answer: Option<String>,
    },
    /// List a product's assumptions: the questions waiting for a person.
    List {
        product: String,
        /// Only those nobody has answered.
        #[arg(long)]
        open: bool,
    },
}

#[derive(Subcommand)]
enum Assembly {
    /// Define how two lines of a product meet, from a JSON file.
    Interface { interface: PathBuf },
    /// Run the assembly checks on a product revision.
    Check { revision: String },
    /// Show the latest assembly check of a product revision.
    Show { revision: String },
    /// Make a product revision from a STEP assembly: one line per distinct part.
    Import {
        product: String,
        step: PathBuf,
        #[command(flatten)]
        change: ChangeArgs,
    },
}

fn assembly(action: Assembly) -> Result<Request, Error> {
    let command = match action {
        Assembly::Interface { interface } => AssemblyCommand::DefineInterface {
            content: spec_file(&interface)?,
        },
        Assembly::Check { revision } => AssemblyCommand::Check {
            revision: Digest::parse(&revision)?,
        },
        Assembly::Show { revision } => AssemblyCommand::Show {
            revision: Digest::parse(&revision)?,
        },
        Assembly::Import {
            product,
            step,
            change,
        } => AssemblyCommand::ImportStep {
            product: ProductId::parse(&product)?,
            step: FileBytes(read_bounded("STEP assembly", &step, MAX_ARTIFACT_BYTES)?),
            change: change.request(),
        },
    };
    product_request(ProductCommand::Assembly(command))
}

#[derive(Subcommand)]
enum Study {
    /// Open a study from a JSON file: product, question, fixed requirements, measures and budget.
    Open { study: String, content: PathBuf },
    /// Add a product revision as a candidate. The hub checks and measures it.
    Add {
        study: String,
        revision: String,
        #[arg(long)]
        note: Option<String>,
        /// Worker time this candidate took, as you report it. Required when the
        /// study has a worker-time budget.
        #[arg(long)]
        worker_seconds: Option<u64>,
        /// Model spend this candidate took, in cents, as you report it. Required
        /// when the study has a model-spend budget.
        #[arg(long)]
        model_cents: Option<u64>,
    },
    /// Close the study: the hub ranks the candidates and writes the review packet.
    Conclude {
        study: String,
        /// Write the review packet to this file instead of putting it in the reply.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Pick one of the finalists. Only a person named in the sourcing policy may.
    Choose { study: String, revision: String },
    /// Show a study: its candidates, the ranking so far and the budget used.
    Show { study: String },
}

fn study(action: Study) -> Result<Request, Error> {
    let id = |text: &str| StudyId::parse(text);
    let command = match action {
        Study::Open { study, content } => StudyCommand::Open {
            study: id(&study)?,
            content: spec_file(&content)?,
        },
        Study::Add {
            study,
            revision,
            note,
            worker_seconds,
            model_cents,
        } => StudyCommand::AddCandidate {
            study: id(&study)?,
            revision: Digest::parse(&revision)?,
            spend: Reported {
                worker_seconds,
                model_cents,
            },
            note,
        },
        Study::Conclude { study, out } => {
            let command = StudyCommand::Conclude { study: id(&study)? };
            return Ok(export_or_command(
                Command::Product(ProductCommand::Study(command)),
                out,
            ));
        }
        Study::Choose { study, revision } => StudyCommand::Choose {
            study: id(&study)?,
            revision: Digest::parse(&revision)?,
        },
        Study::Show { study } => StudyCommand::Show { study: id(&study)? },
    };
    product_request(ProductCommand::Study(command))
}

#[derive(Subcommand)]
enum Gate {
    /// List every condition of a gate for one exact revision: what is met and what is missing.
    Check {
        revision: String,
        /// concept, prototype, pilot or production.
        level: String,
    },
    /// Accept one missing finding the hub marks acceptable. Only a person named in the sourcing policy may.
    Accept {
        revision: String,
        level: String,
        /// The finding's key, as gate check lists it.
        #[arg(long)]
        finding: String,
        #[arg(long)]
        reason: String,
    },
    /// Record the gate as passed when nothing is missing. Only a person named in the sourcing policy may.
    Pass { revision: String, level: String },
    /// Show the levels a product's revisions hold, who passed them and when, and acceptances.
    Show {
        /// A product id, or one product revision.
        target: String,
    },
}

fn gate(action: Gate) -> Result<Request, Error> {
    let command = match action {
        Gate::Check { revision, level } => GateCommand::Check {
            revision: Digest::parse(&revision)?,
            level: Level::parse(&level)?,
        },
        Gate::Accept {
            revision,
            level,
            finding,
            reason,
        } => GateCommand::Accept {
            revision: Digest::parse(&revision)?,
            level: Level::parse(&level)?,
            key: finding,
            reason,
        },
        Gate::Pass { revision, level } => GateCommand::Pass {
            revision: Digest::parse(&revision)?,
            level: Level::parse(&level)?,
        },
        Gate::Show { target } => GateCommand::Show {
            target: match Digest::parse(&target) {
                Ok(revision) => GateTarget::Revision(revision),
                Err(_) => GateTarget::Product(ProductId::parse(&target)?),
            },
        },
    };
    product_request(ProductCommand::Gate(command))
}

#[derive(Subcommand)]
enum Autonomy {
    /// Declare a design class. It starts at D0 or D1. Only a person named in the sourcing policy may.
    Class {
        class: String,
        /// What the class covers, for example "bolted assembly of up to ten parts".
        #[arg(long)]
        statement: String,
        /// D0 or D1.
        #[arg(long)]
        level: String,
    },
    /// Assign a product to a design class, or move it to another. Only a named person may.
    Assign { product: String, class: String },
    /// Declare the model, harness and skills versions in force. Only a named person may.
    Versions {
        #[arg(long)]
        model: String,
        #[arg(long)]
        harness: String,
        #[arg(long)]
        skills: String,
    },
    /// Record a suite run: the hub reads the stored suite report. Any staff actor may.
    Run {
        /// The digest of the stored suite report.
        report: String,
    },
    /// Set a class's level. A raise names the suite run it rests on; a lowering gives a reason. Only a named person may.
    Level {
        class: String,
        /// D0, D1, D2, D3 or D4.
        level: String,
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Record a serious finding against a class, on a product revision. Only a named person may.
    Finding {
        class: String,
        revision: String,
        #[arg(long)]
        statement: String,
    },
    /// Set the highest level any class may reach. Above D2 needs a finished build of a product in a class. Only a named person may.
    Ceiling {
        /// D0, D1, D2, D3 or D4.
        level: String,
        #[arg(long)]
        reason: String,
    },
    /// Show each class with its set and effective level, the evidence, products, runs and findings.
    Show,
}

fn autonomy(action: Autonomy) -> Result<Request, Error> {
    let class_id = |text: &str| DesignClassId::parse(text);
    let command = match action {
        Autonomy::Class {
            class,
            statement,
            level,
        } => AutonomyCommand::DeclareClass {
            class: class_id(&class)?,
            content: ClassContent {
                statement,
                level: DesignLevel::parse(&level)?,
            },
        },
        Autonomy::Assign { product, class } => AutonomyCommand::Assign {
            product: ProductId::parse(&product)?,
            class: class_id(&class)?,
        },
        Autonomy::Versions {
            model,
            harness,
            skills,
        } => AutonomyCommand::DeclareVersions {
            versions: Versions {
                model,
                harness,
                skills,
            },
        },
        Autonomy::Run { report } => AutonomyCommand::RecordSuiteRun {
            report: Digest::parse(&report)?,
        },
        Autonomy::Level {
            class,
            level,
            run,
            reason,
        } => AutonomyCommand::SetLevel {
            class: class_id(&class)?,
            level: DesignLevel::parse(&level)?,
            run: run.as_deref().map(Digest::parse).transpose()?,
            reason,
        },
        Autonomy::Finding {
            class,
            revision,
            statement,
        } => AutonomyCommand::RecordFinding {
            class: class_id(&class)?,
            product_revision: Digest::parse(&revision)?,
            statement,
        },
        Autonomy::Ceiling { level, reason } => AutonomyCommand::SetCeiling {
            level: DesignLevel::parse(&level)?,
            reason,
        },
        Autonomy::Show => AutonomyCommand::Show,
    };
    product_request(ProductCommand::Autonomy(command))
}

#[derive(Subcommand)]
enum Design {
    /// Submit a design from a JSON file: outputs, and optionally entry, parameters and predictions.
    Submit {
        spec: PathBuf,
        /// A folder of script source. The hub's design worker rebuilds it.
        #[arg(long, group = "design_source")]
        source: Option<PathBuf>,
        /// Exact geometry with no recipe, as NAME=FILE.step. May be given more than once.
        #[arg(long = "exact", group = "design_source")]
        exact: Vec<String>,
        /// Your own copy of an output, as NAME=FILE.step. It must equal the rebuild.
        #[arg(long = "claim")]
        claimed: Vec<String>,
    },
    /// Rebuild a design again and check that the same files come out. Name a
    /// submission, a proposal, or a part revision either of them made.
    Rebuild { submission: String },
    /// Show a submission with its outputs, measurements and rebuild checks.
    Show { submission: String },
    /// Read a part's design context (revision, SolidCraft JSON, bodies, measurements, DFM, questions, quote, FieldCraft, requests).
    Context {
        part: String,
        #[arg(long)]
        revision: Option<String>,
    },
    /// Dry-run a SolidCraft edit in memory against a base revision without committing any event.
    Preflight {
        /// A SolidCraft design JSON file or a folder of source files.
        #[arg(long)]
        source: PathBuf,
        /// Expected current part revision digest; fails cleanly on stale base.
        #[arg(long)]
        base: String,
        /// Entry file when --source is a folder (defaults to design.json).
        #[arg(long)]
        entry: Option<String>,
        /// Primary output name when multi-body.
        #[arg(long)]
        output: Option<String>,
        /// Material override for DFM and pricing.
        #[arg(long)]
        material: Option<String>,
        /// Quantity override for pricing.
        #[arg(long)]
        quantity: Option<u32>,
        /// JSON file of parameters to change, as in design submit's `parameters`. The rest are the base's.
        #[arg(long)]
        parameters: Option<PathBuf>,
    },
    /// Rebuild and record a checked, non-current revision for review.
    Propose {
        part: String,
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        base: String,
        #[arg(long)]
        rationale: String,
        /// Entry file when --source is a folder (defaults to design.json).
        #[arg(long)]
        entry: Option<String>,
        /// JSON file of parameters to change, as in design submit's `parameters`. The rest are the base's.
        #[arg(long)]
        parameters: Option<PathBuf>,
        /// Optional JSON file of predictions by output name.
        #[arg(long)]
        predictions: Option<PathBuf>,
        /// Open design request addressed by this proposal.
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Adopt a proposal as the named person if its base is still current.
    Adopt { proposal: String },
    /// Close a proposal without changing the current revision.
    Decline {
        proposal: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Read the tenant's design changes after the given sequence cursor.
    Changes {
        #[arg(long)]
        part: Option<String>,
        #[arg(long)]
        after_seq: u64,
    },
    /// File a goal pinned to a saved revision, with optional selected geometry.
    Request {
        part: String,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        goal: String,
        /// Selected geometry as a JSON object.
        #[arg(long)]
        target: Option<String>,
    },
    /// List design requests, optionally filtered by part and status.
    Requests {
        #[arg(long)]
        part: Option<String>,
        #[arg(long, value_parser = ["open", "resolved", "dismissed"])]
        status: Option<String>,
    },
    /// Resolve or dismiss an open design request.
    ResolveRequest {
        request_id: String,
        #[arg(long, value_parser = ["resolved", "dismissed"])]
        status: String,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        proposal: Option<String>,
    },
}

fn proposal_source(source: &Path, entry: Option<String>) -> Result<ProposalSource, Error> {
    if source.is_dir() {
        return Ok(ProposalSource {
            files: source_files(source)?,
            entry: entry.unwrap_or_else(|| "design.json".to_owned()),
        });
    }
    let entry = entry.unwrap_or_else(|| {
        source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("design.json")
            .to_owned()
    });
    let bytes = std::fs::read(source)?;
    Ok(ProposalSource {
        files: BTreeMap::from([(entry.clone(), FileBytes(bytes))]),
        entry,
    })
}

/// The JSON a caller writes for `design submit`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DesignSpec {
    /// The file the worker runs, for script source.
    #[serde(default)]
    entry: Option<String>,
    /// Left out, those the base was built with. An empty list means none; a
    /// list changes the ones it names, and drops one given as null.
    #[serde(default)]
    parameters: ParameterEdit,
    /// Each output name and the part it is a revision of.
    outputs: BTreeMap<String, String>,
    /// Expected part revision by output name; null means the part has no revisions.
    base_revisions: BTreeMap<String, Option<Digest>>,
    /// The material of an output, by output name. One left out keeps its
    /// base's; null means none.
    #[serde(default)]
    materials: BTreeMap<String, Option<String>>,
    /// The quantity of an output, by output name, as for its material.
    #[serde(default)]
    quantities: BTreeMap<String, Option<u32>>,
    #[serde(default)]
    predictions: BTreeMap<String, Prediction>,
}

/// Every file under `root`, by relative path. Hidden files and caches are
/// left out. Links are refused, not followed, and reading stops at the hub's
/// limits on the number and total size of source files.
fn source_files(root: &Path) -> Result<BTreeMap<String, FileBytes>, Error> {
    let mut files = BTreeMap::new();
    let mut total: usize = 0;
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let path = entry?.path();
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.starts_with('.') || name == "__pycache__" {
                continue;
            }
            let kind = std::fs::symlink_metadata(&path)?.file_type();
            if kind.is_symlink() {
                return Err(Error::invalid(
                    "design source",
                    format!(
                        "{} is a link; copy what it points to into the folder instead",
                        path.display()
                    ),
                ));
            }
            if kind.is_dir() {
                folders.push(path);
            } else if !kind.is_file() {
                return Err(Error::invalid(
                    "design source",
                    format!(
                        "{} is not a regular file (a pipe, a socket or a device); remove it from the folder",
                        path.display()
                    ),
                ));
            } else {
                if files.len() >= MAX_SOURCE_FILES {
                    return Err(Error::invalid(
                        "design source",
                        format!("the folder holds more than {MAX_SOURCE_FILES} files"),
                    ));
                }
                let relative = path
                    .strip_prefix(root)
                    .map_err(|_| {
                        Error::invalid("design source", "a file is outside the source folder")
                    })?
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = read_bounded("design source", &path, MAX_ARTIFACT_BYTES)?;
                total = total.saturating_add(bytes.len());
                if total > MAX_SOURCE_BYTES {
                    return Err(Error::invalid(
                        "design source",
                        format!("the files total more than {MAX_SOURCE_BYTES} bytes"),
                    ));
                }
                files.insert(relative, FileBytes(bytes));
            }
        }
    }
    Ok(files)
}

/// What a file says about an edit's parameters; with no file, nothing.
fn parameter_edit(file: Option<&Path>) -> Result<ParameterEdit, Error> {
    Ok(file.map(spec_file).transpose()?.unwrap_or_default())
}

fn design(action: Design) -> Result<Request, Error> {
    let command = match action {
        Design::Submit {
            spec,
            source,
            exact,
            claimed,
        } => {
            let spec: DesignSpec = spec_file(&spec)?;
            // NAME=FILE entries, each file read; a name given twice is refused.
            let named_files = |what: &'static str,
                               entries: &[String]|
             -> Result<BTreeMap<String, Vec<u8>>, Error> {
                let mut files = BTreeMap::new();
                for entry in entries {
                    let (name, file) = key_value(what, entry)?;
                    let bytes = read_bounded(what, Path::new(file), MAX_ARTIFACT_BYTES)?;
                    if files.insert(name.to_owned(), bytes).is_some() {
                        return Err(Error::invalid(what, format!("{name} is given twice")));
                    }
                }
                Ok(files)
            };
            if source.is_none() && spec.entry.is_some() {
                return Err(Error::invalid(
                    "design",
                    "the JSON names an entry file, which is for script source; leave it out with --exact",
                ));
            }
            let source = match source {
                Some(folder) => SourceInput::Script {
                    files: source_files(&folder)?,
                    entry: spec
                        .entry
                        .ok_or_else(|| Error::invalid("design", "script source needs an entry file in the JSON"))?,
                },
                None if exact.is_empty() => {
                    return Err(Error::invalid(
                        "design",
                        "give --source <folder> for a script, or --exact NAME=FILE.step for exact geometry",
                    ))
                }
                None => SourceInput::Exact {
                    outputs: named_files("exact output", &exact)?
                        .into_iter()
                        .map(|(name, bytes)| (name, FileBytes(bytes)))
                        .collect(),
                },
            };
            let claims = named_files("claimed output", &claimed)?
                .into_iter()
                .map(|(name, bytes)| (name, Digest::of(&bytes)))
                .collect();
            let mut outputs = BTreeMap::new();
            for (name, part) in &spec.outputs {
                outputs.insert(name.clone(), PartId::parse(part)?);
            }
            DesignCommand::Submit(Box::new(SubmitInput {
                source,
                parameters: spec.parameters,
                outputs,
                base_revisions: spec.base_revisions,
                materials: spec.materials,
                quantities: spec.quantities,
                predictions: spec.predictions,
                claimed: claims,
            }))
        }
        Design::Rebuild { submission } => DesignCommand::Rebuild {
            submission: Digest::parse(&submission)?,
        },
        Design::Show { submission } => DesignCommand::Show {
            submission: Digest::parse(&submission)?,
        },
        Design::Context { part, revision } => DesignCommand::Context {
            part: PartId::parse(&part)?,
            revision: revision.as_deref().map(Digest::parse).transpose()?,
        },
        Design::Preflight {
            source,
            base,
            entry,
            output,
            material,
            quantity,
            parameters,
        } => {
            let ProposalSource { files, entry } = proposal_source(&source, entry)?;
            DesignCommand::Preflight(Box::new(PreflightInput {
                files,
                entry,
                base: Digest::parse(&base)?,
                parameters: parameter_edit(parameters.as_deref())?,
                output,
                material,
                quantity,
                predictions: BTreeMap::new(),
            }))
        }
        Design::Propose {
            part,
            source,
            base,
            rationale,
            entry,
            parameters,
            predictions,
            request_id,
        } => DesignCommand::Propose(Box::new(ProposalInput {
            part: PartId::parse(&part)?,
            source: proposal_source(&source, entry)?,
            base: Digest::parse(&base)?,
            rationale,
            parameters: parameter_edit(parameters.as_deref())?,
            predictions: predictions
                .as_deref()
                .map(spec_file)
                .transpose()?
                .unwrap_or_default(),
            request_id: request_id.as_deref().map(Digest::parse).transpose()?,
        })),
        Design::Adopt { proposal } => DesignCommand::Adopt {
            proposal: Digest::parse(&proposal)?,
        },
        Design::Decline { proposal, reason } => DesignCommand::Decline {
            proposal: Digest::parse(&proposal)?,
            reason,
        },
        Design::Changes { part, after_seq } => DesignCommand::Changes {
            part: part.as_deref().map(PartId::parse).transpose()?,
            after_seq,
        },
        Design::Request {
            part,
            revision,
            goal,
            target,
        } => DesignCommand::Request(Box::new(DesignRequestInput {
            part: PartId::parse(&part)?,
            revision: Digest::parse(&revision)?,
            goal,
            target: target.as_deref().map(serde_json::from_str).transpose()?,
        })),
        Design::Requests { part, status } => DesignCommand::Requests {
            part: part.as_deref().map(PartId::parse).transpose()?,
            status: status
                .map(|value| serde_json::from_value(serde_json::Value::String(value)))
                .transpose()?,
        },
        Design::ResolveRequest {
            request_id,
            status,
            note,
            proposal,
        } => DesignCommand::ResolveRequest {
            request_id: Digest::parse(&request_id)?,
            status: serde_json::from_value(serde_json::Value::String(status))?,
            note,
            proposal: proposal.as_deref().map(Digest::parse).transpose()?,
        },
    };
    product_request(ProductCommand::Design(command))
}

#[derive(Subcommand)]
enum Catalogue {
    /// Add a catalogue item from a JSON file: name, class, attributes and an optional standard.
    Add { item: String, spec: PathBuf },
    /// Mark a catalogue item as preferred. Only a declared approver may.
    Prefer {
        item: String,
        /// Remove the mark instead.
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum Offer {
    /// Declare the sourcing policy from a JSON file: offer validity, GST rate, approvers and exchange rates.
    Policy { policy: PathBuf },
    /// Record a supplier's listing from a JSON file, with a saved copy of the listing.
    Record {
        offer: PathBuf,
        /// The saved copy of the listing, such as the page's HTML or a PDF.
        #[arg(long)]
        capture: PathBuf,
        /// The capture's media type. Without it, told from the file name:
        /// .html, .htm, .pdf, .txt, .png, .jpg or .jpeg.
        #[arg(long)]
        media_type: Option<String>,
    },
    /// Approve an offer that does not fully match. Only a declared approver who did not record it may.
    Approve { offer: String },
    /// Reject an offer, with the reason.
    Reject {
        offer: String,
        #[arg(long)]
        reason: String,
    },
    /// Show one offer with its attribute comparison and standing.
    Show { offer: String },
    /// List the offers for an item. Give exactly one option.
    List {
        #[arg(long, group = "item")]
        catalogue: Option<String>,
        #[arg(long, group = "item")]
        part_revision: Option<String>,
        #[arg(long, group = "item")]
        artifact: Option<String>,
    },
}

/// A read that does not go through a command.
enum Query {
    State,
    Verify {
        restore_head: bool,
    },
    GetArtifact {
        artifact: Digest,
        out: Option<PathBuf>,
    },
    Run(run_ledger::Query),
    Experiment(ExperimentId),
    Practices {
        subject: Option<Subject>,
        conditions: BTreeMap<String, String>,
    },
}

enum Request {
    Command(Box<Command>),
    /// A command whose reply text goes to a file.
    Export(Box<Command>, PathBuf),
    /// A job editor draft read, then, only when it is ready, `job.import`
    /// of exactly the job file it composed.
    RecordDraft(Box<Command>),
    /// A setup form read, then, only when it is ready, `job.declare_setup`
    /// of exactly the setup it would declare.
    DeclareSetup(Box<Command>),
    /// A force data form read, then, only when it is ready,
    /// `job.declare_material_forces` of exactly the record it would declare.
    DeclareMaterialForces(Box<Command>),
    Query(Query),
    SimulateStock {
        experiment: ExperimentId,
        arm: String,
        input: Box<StockTrialSpec>,
    },
}

fn key_value<'a>(what: &'static str, entry: &'a str) -> Result<(&'a str, &'a str), Error> {
    entry
        .split_once('=')
        .ok_or_else(|| Error::invalid(what, "expected NAME=VALUE"))
}

fn word<T: serde::de::DeserializeOwned>(what: &'static str, text: &str) -> Result<T, Error> {
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .map_err(|_| Error::invalid(what, format!("{text} is not one of the allowed values")))
}

fn research(action: Research) -> Result<Request, Error> {
    let command = match action {
        Research::Open { experiment, spec } => ResearchCommand::OpenExperiment {
            experiment: ExperimentId::parse(&experiment)?,
            spec: spec_file(&spec)?,
        },
        Research::Trial {
            experiment,
            arm,
            attempt,
            truth,
            measurements,
            evidence,
            failed,
            note,
        } => {
            let mut by_metric = BTreeMap::new();
            for entry in &measurements {
                let (metric, value) = key_value("measurement", entry)?;
                let value: f64 = value.parse().map_err(|_| {
                    Error::invalid("measurement", format!("{value} is not a number"))
                })?;
                if by_metric
                    .insert(metric.to_owned(), Number::new(value)?)
                    .is_some()
                {
                    return Err(Error::invalid(
                        "measurement",
                        format!("{metric} is given twice"),
                    ));
                }
            }
            ResearchCommand::RecordTrial {
                experiment: ExperimentId::parse(&experiment)?,
                arm,
                attempt,
                truth: word::<TruthKind>("truth", &truth)?,
                outcome: match failed {
                    Some(reason) => Outcome::Failed { reason },
                    None => Outcome::Completed,
                },
                measurements: by_metric,
                evidence: evidence
                    .iter()
                    .map(|digest| Digest::parse(digest))
                    .collect::<Result<_, _>>()?,
                note,
            }
        }
        Research::SimulateStock {
            experiment,
            arm,
            spec,
        } => {
            return Ok(Request::SimulateStock {
                experiment: ExperimentId::parse(&experiment)?,
                arm,
                input: spec_file(&spec)?,
            });
        }
        Research::Conclude { experiment } => ResearchCommand::ConcludeExperiment {
            experiment: ExperimentId::parse(&experiment)?,
        },
        Research::Promote {
            experiment,
            arm,
            practice,
            statement,
        } => ResearchCommand::PromotePractice {
            practice: PracticeId::parse(&practice)?,
            experiment: ExperimentId::parse(&experiment)?,
            arm,
            statement,
        },
        Research::Retire { practice, reason } => ResearchCommand::RetirePractice {
            practice: PracticeId::parse(&practice)?,
            reason,
        },
        Research::Show { experiment } => {
            return Ok(Request::Query(Query::Experiment(ExperimentId::parse(
                &experiment,
            )?)));
        }
        Research::Practices {
            subject,
            conditions,
        } => {
            let mut wanted = BTreeMap::new();
            for entry in &conditions {
                let (key, value) = key_value("condition", entry)?;
                if wanted.insert(key.to_owned(), value.to_owned()).is_some() {
                    return Err(Error::invalid("condition", format!("{key} is given twice")));
                }
            }
            return Ok(Request::Query(Query::Practices {
                subject: subject
                    .as_deref()
                    .map(|text| word::<Subject>("subject", text))
                    .transpose()?,
                conditions: wanted,
            }));
        }
    };
    Ok(Request::Command(Box::new(Command::Research(command))))
}

/// Reads an exported program back from the file it was written to and puts
/// its SHA-256 beside the program digest the hub released. Says whether they
/// agree, in a finding either way. A pipe or a device cannot be read back,
/// and is reported as such.
fn read_back(mut result: harness_core::ToolResult, out: &Path) -> (harness_core::ToolResult, bool) {
    let program = released_program(&result);
    let what = exported_words(&result);
    if !is_regular(out) {
        result.findings.push(format!(
            "{} is not a regular file, so the program was not read back from it.",
            out.display()
        ));
        return (
            result.meta("read_back_digest", serde_json::Value::Null),
            true,
        );
    }
    match std::fs::read(out) {
        Ok(bytes) => {
            let digest = Digest::of(&bytes);
            let agrees = digest.as_str() == program;
            result.findings.push(if agrees {
                format!(
                    "Written to {} and read back: SHA-256 {digest} is {what}.",
                    out.display()
                )
            } else {
                format!(
                    "The file read back from {} has SHA-256 {digest}, not {what} {program}. Do not run it; export again.",
                    out.display()
                )
            });
            (result.meta("read_back_digest", digest.as_str()), agrees)
        }
        Err(error) => {
            result.findings.push(format!(
                "The program was written to {} but could not be read back ({error}). Do not run it; export again.",
                out.display()
            ));
            (
                result.meta("read_back_digest", serde_json::Value::Null),
                false,
            )
        }
    }
}

/// What a job export's answer gave: a released program, or the program for
/// one qualification step, which is never called released.
fn exported_words(result: &harness_core::ToolResult) -> String {
    match result.metadata.get("step") {
        Some(step) => format!("the program for qualification step {step} only"),
        None => "the released program".to_owned(),
    }
}

/// The program digest a job export's answer names.
fn released_program(result: &harness_core::ToolResult) -> String {
    result
        .metadata
        .get("program")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Whether `path` is a regular file, not a pipe, a device or missing.
fn is_regular(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
}

/// Empties a file opened for `--out` when it is a regular file. A pipe or a
/// device (`/dev/stdout`) cannot be emptied, and need not be.
fn empty_if_regular(file: &mut std::fs::File) -> io::Result<()> {
    if file.metadata()?.is_file() {
        file.set_len(0)
    } else {
        Ok(())
    }
}

/// Clears a job export's file that is not good, so no partial or wrong
/// program stays under the name the person chose: removed when this export
/// created it, emptied when it was there before. Says what was done.
fn clear_bad_program(out: &Path, existed: bool) -> String {
    let shown = out.display();
    if !is_regular(out) {
        return format!(
            "{shown} is not a regular file, so it could not be cleared: do not run what it received."
        );
    }
    if !existed && std::fs::remove_file(out).is_ok() {
        return format!("The partly written file {shown} was removed.");
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .open(out)
        .and_then(|file| file.set_len(0))
    {
        Ok(()) => format!("{shown} was emptied, so no part of the program is left in it."),
        Err(error) => {
            format!("{shown} could not be cleared ({error}): delete it by hand and do not run it.")
        }
    }
}

/// Writes a released program to the file opened for it, then reads it back.
/// A regular file is emptied first. When the write fails part way, or the
/// file does not read back as the released program, the file is cleared and
/// the answer says so. The program text is never put back in the answer: the
/// release is recorded, and exporting again writes it. Says whether the file
/// is good.
fn write_released_program(
    mut result: harness_core::ToolResult,
    file: &mut std::fs::File,
    out: &Path,
    existed: bool,
    text: &str,
    write: impl FnOnce(&mut std::fs::File, &[u8]) -> io::Result<()>,
) -> (harness_core::ToolResult, bool) {
    // Only a regular file is synced: a pipe or a device (`/dev/stdout`) has
    // already taken the bytes, and syncing one fails after it has.
    let written = empty_if_regular(file)
        .and_then(|()| write(file, text.as_bytes()))
        .and_then(|()| {
            if file.metadata()?.is_file() {
                file.sync_all()
            } else {
                Ok(())
            }
        });
    if let Err(error) = written {
        let cleared = clear_bad_program(out, existed);
        let program = released_program(&result);
        result.findings.push(format!(
            "The {} is recorded, but the program could not be written to {} ({error}). {cleared} The program is stored in the hub as artifact {program}: export again to write it.",
            if result.metadata.contains_key("step") {
                "export"
            } else {
                "release"
            },
            out.display()
        ));
        return (result, false);
    }
    let result = result.meta("written_to", out.to_string_lossy().into_owned());
    let (mut result, agrees) = read_back(result, out);
    if !agrees {
        result.findings.push(clear_bad_program(out, existed));
    }
    (result, agrees)
}

/// The command's reply written to `out` when given, or the command alone.
fn export_or_command(command: Command, out: Option<PathBuf>) -> Request {
    match out {
        Some(out) => Request::Export(Box::new(command), out),
        None => Request::Command(Box::new(command)),
    }
}

fn product_request(command: ProductCommand) -> Result<Request, Error> {
    Ok(Request::Command(Box::new(Command::Product(command))))
}

fn sourcing(command: SourcingCommand) -> Result<Request, Error> {
    product_request(ProductCommand::Sourcing(command))
}

fn spec_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, Error> {
    Ok(serde_json::from_slice(&read_bounded(
        "input file",
        path,
        MAX_SPEC_BYTES,
    )?)?)
}

fn one_item(
    what: &'static str,
    catalogue: Option<String>,
    part_revision: Option<String>,
    artifact: Option<String>,
) -> Result<Item, Error> {
    if let Some(id) = catalogue {
        Ok(Item::Catalogue(CatalogueId::parse(&id)?))
    } else if let Some(revision) = part_revision {
        Ok(Item::PartRevision(Digest::parse(&revision)?))
    } else if let Some(artifact) = artifact {
        Ok(Item::External(Digest::parse(&artifact)?))
    } else {
        Err(Error::invalid(
            what,
            "name the item with a catalogue id, a part revision or an artifact",
        ))
    }
}

fn line_ref(line: LineArgs) -> Result<LineRef, Error> {
    Ok(LineRef {
        item: one_item(
            "build line",
            line.catalogue,
            line.part_revision,
            line.artifact,
        )?,
        unit: line
            .unit
            .as_deref()
            .map(|text| word("unit", text))
            .transpose()?,
        route: line
            .route
            .as_deref()
            .map(|text| word("route", text))
            .transpose()?,
    })
}

fn build_source(
    offer: Option<String>,
    order_reference: Option<String>,
    run: Option<String>,
    stock: Option<String>,
) -> Result<Option<BuildSource>, Error> {
    Ok(if let Some(offer) = offer {
        Some(BuildSource::Offer {
            offer: Digest::parse(&offer)?,
            order_reference,
        })
    } else if let Some(run) = run {
        Some(BuildSource::Run {
            run: harness_core::RunId::parse(&run)?,
        })
    } else {
        stock.map(|note| BuildSource::Stock { note })
    })
}

fn build(action: Build) -> Result<Request, Error> {
    let id = |text: &str| BuildId::parse(text);
    let amount = |text: &str| harness_core::product::Decimal::parse(text);
    let units = |command| BuildCommand::Units(command);
    let command = match action {
        Build::Receive {
            build,
            line,
            quantity,
            lot,
            offer,
            order_reference,
            run,
            stock,
            reason,
        } => units(UnitCommand::Receive {
            build: id(&build)?,
            line: line_ref(line)?,
            quantity: amount(&quantity)?,
            lot: harness_core::LotId::parse(&lot)?,
            source: build_source(offer, order_reference, run, stock)?
                .ok_or_else(|| Error::invalid("source", "give --offer, --run or --stock"))?,
            reason,
        }),
        Build::CorrectDelivery {
            build,
            line,
            delivery,
            reason,
            quantity,
            lot,
            offer,
            order_reference,
            run,
            stock,
        } => units(UnitCommand::CorrectDelivery {
            build: id(&build)?,
            line: line_ref(line)?,
            delivery,
            reason,
            quantity: quantity.as_deref().map(amount).transpose()?,
            lot: lot.as_deref().map(harness_core::LotId::parse).transpose()?,
            source: build_source(offer, order_reference, run, stock)?,
        }),
        Build::CorrectInstall {
            build,
            line,
            install,
            reason,
            taken_out,
            serial,
            lot,
            quantity,
        } => units(UnitCommand::CorrectInstall {
            build: id(&build)?,
            line: line_ref(line)?,
            install,
            reason,
            taken_out,
            unit: serial
                .as_deref()
                .map(harness_core::SerialId::parse)
                .transpose()?,
            lot: lot.as_deref().map(harness_core::LotId::parse).transpose()?,
            quantity: quantity.as_deref().map(amount).transpose()?,
        }),
        Build::Serials { build, serials } => units(UnitCommand::AssignSerials {
            build: id(&build)?,
            serials: serials
                .iter()
                .map(|serial| harness_core::SerialId::parse(serial))
                .collect::<Result<_, _>>()?,
        }),
        Build::Install {
            build,
            line,
            serial,
            lot,
            quantity,
        } => units(UnitCommand::Install {
            build: id(&build)?,
            line: line_ref(line)?,
            unit: harness_core::SerialId::parse(&serial)?,
            lot: harness_core::LotId::parse(&lot)?,
            quantity: amount(&quantity)?,
        }),
        Build::WhereLot { lot } => units(UnitCommand::WhereLot {
            lot: harness_core::LotId::parse(&lot)?,
        }),
        Build::PlanAssembly { revision, steps } => units(UnitCommand::PlanAssembly {
            revision: Digest::parse(&revision)?,
            steps: spec_file(&steps)?,
        }),
        Build::ConfirmAssembly { revision, plan } => units(UnitCommand::ConfirmAssembly {
            revision: Digest::parse(&revision)?,
            plan: Digest::parse(&plan)?,
        }),
        Build::Start {
            build,
            revision,
            quantity,
        } => BuildCommand::Start {
            build: id(&build)?,
            revision: Digest::parse(&revision)?,
            quantity,
        },
        Build::Status {
            build,
            status,
            line,
            offer,
            order_reference,
            run,
            stock,
        } => BuildCommand::SetStatus {
            build: id(&build)?,
            line: line_ref(line)?,
            status: word("status", &status)?,
            source: build_source(offer, order_reference, run, stock)?,
        },
        Build::Substitute {
            build,
            line,
            with_catalogue,
            with_part_revision,
            with_artifact,
            reason,
        } => BuildCommand::Substitute {
            build: id(&build)?,
            line: line_ref(line)?,
            with: one_item(
                "substitute",
                with_catalogue,
                with_part_revision,
                with_artifact,
            )?,
            reason,
        },
        Build::Finish { build } => BuildCommand::Finish { build: id(&build)? },
        Build::AsBuilt { build } => BuildCommand::AsBuilt { build: id(&build)? },
        Build::DraftProcedure { revision } => BuildCommand::DraftProcedure {
            revision: Digest::parse(&revision)?,
        },
    };
    product_request(ProductCommand::Build(command))
}

fn verification(command: VerificationCommand) -> Result<Request, Error> {
    product_request(ProductCommand::Verify(command))
}

fn requirement(action: Requirement) -> Result<Request, Error> {
    verification(match action {
        Requirement::Add { requirement } => VerificationCommand::AddRequirement {
            content: spec_file(&requirement)?,
        },
        Requirement::Confirm { requirement } => VerificationCommand::ConfirmRequirement {
            requirement: Digest::parse(&requirement)?,
        },
        Requirement::Withdraw {
            requirement,
            reason,
        } => VerificationCommand::WithdrawRequirement {
            requirement: Digest::parse(&requirement)?,
            reason,
        },
        Requirement::Check { revision } => VerificationCommand::RunChecks {
            revision: Digest::parse(&revision)?,
        },
        Requirement::Record { result } => VerificationCommand::RecordResult {
            content: spec_file(&result)?,
        },
        Requirement::Matrix { revision } => VerificationCommand::Matrix {
            revision: Digest::parse(&revision)?,
        },
        Requirement::Structural {
            product_revision,
            report,
        } => VerificationCommand::RecordStructural {
            product_revision: Digest::parse(&product_revision)?,
            report: Digest::parse(&report)?,
        },
    })
}

fn assume(action: Assume) -> Result<Request, Error> {
    verification(match action {
        Assume::Record {
            assumption,
            revisions,
        } => VerificationCommand::RecordAssumption {
            content: spec_file(&assumption)?,
            revisions: revisions
                .iter()
                .map(|revision| Digest::parse(revision))
                .collect::<Result<_, _>>()?,
        },
        Assume::RestOn {
            assumption,
            revision,
        } => VerificationCommand::RestOn {
            assumption: Digest::parse(&assumption)?,
            revision: Digest::parse(&revision)?,
        },
        Assume::Answer {
            assumption,
            confirm: _,
            answer,
        } => VerificationCommand::AnswerAssumption {
            assumption: Digest::parse(&assumption)?,
            answer,
        },
        Assume::List { product, open } => VerificationCommand::ListAssumptions {
            product: ProductId::parse(&product)?,
            open_only: open,
        },
    })
}

fn catalogue(action: Catalogue) -> Result<Request, Error> {
    sourcing(match action {
        Catalogue::Add { item, spec } => SourcingCommand::AddCatalogueItem {
            item: CatalogueId::parse(&item)?,
            content: spec_file(&spec)?,
        },
        Catalogue::Prefer { item, clear } => SourcingCommand::Prefer {
            item: CatalogueId::parse(&item)?,
            preferred: !clear,
        },
    })
}

/// The media type of a saved listing, told from its file name.
fn capture_media_type(capture: &Path) -> Result<String, Error> {
    let extension = capture
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase());
    let known = match extension.as_deref() {
        Some("html" | "htm") => "text/html",
        Some("pdf") => "application/pdf",
        Some("txt") => "text/plain",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => {
            return Err(Error::invalid(
                "capture",
                format!(
                    "the media type of {} cannot be told from its name; give --media-type",
                    capture.display()
                ),
            ))
        }
    };
    Ok(known.to_owned())
}

fn offer(action: Offer) -> Result<Request, Error> {
    sourcing(match action {
        Offer::Policy { policy } => SourcingCommand::DeclarePolicy {
            content: spec_file(&policy)?,
        },
        Offer::Record {
            offer,
            capture,
            media_type,
        } => SourcingCommand::RecordOffer {
            spec: spec_file(&offer)?,
            capture_media_type: match media_type {
                Some(stated) => stated,
                None => capture_media_type(&capture)?,
            },
            capture: read_bounded("capture", &capture, MAX_ARTIFACT_BYTES)?,
        },
        Offer::Approve { offer } => SourcingCommand::ApproveAlternate {
            offer: Digest::parse(&offer)?,
        },
        Offer::Reject { offer, reason } => SourcingCommand::RejectOffer {
            offer: Digest::parse(&offer)?,
            reason,
        },
        Offer::Show { offer } => SourcingCommand::ShowOffer {
            offer: Digest::parse(&offer)?,
        },
        Offer::List {
            catalogue,
            part_revision,
            artifact,
        } => SourcingCommand::ListOffers {
            item: if let Some(id) = catalogue {
                Item::Catalogue(CatalogueId::parse(&id)?)
            } else if let Some(revision) = part_revision {
                Item::PartRevision(Digest::parse(&revision)?)
            } else if let Some(artifact) = artifact {
                Item::External(Digest::parse(&artifact)?)
            } else {
                return Err(Error::invalid(
                    "offer list",
                    "give one of --catalogue, --part-revision or --artifact",
                ));
            },
        },
    })
}

fn format(name: &str) -> Result<Format, Error> {
    match name.to_lowercase().as_str() {
        "csv" => Ok(Format::Csv),
        "markdown" | "md" => Ok(Format::Markdown),
        "bom-toml" | "bom_toml" | "toml" => Ok(Format::BomToml),
        other => Err(Error::invalid(
            "format",
            format!("{other} is not csv, markdown or bom-toml"),
        )),
    }
}

fn product(action: Product) -> Result<Request, Error> {
    let command = match action {
        Product::Import {
            product,
            file,
            format: stated,
            change,
        } => {
            let stated = match stated {
                Some(stated) => stated,
                None => file
                    .extension()
                    .map(|extension| extension.to_string_lossy().into_owned())
                    .ok_or_else(|| {
                        Error::invalid("format", "give --format; the file name has no extension")
                    })?,
            };
            let bytes = read_bounded("import file", &file, MAX_SPEC_BYTES)?;
            let text = String::from_utf8(bytes)
                .map_err(|_| Error::invalid("import file", "it is not UTF-8 text"))?;
            ProductCommand::Import {
                product: ProductId::parse(&product)?,
                doc: exchange::parse(format(&stated)?, &text)?,
                change: change.request(),
            }
        }
        Product::Export {
            revision,
            format: stated,
            cost_quantity,
            out,
        } => {
            let command = Command::Product(ProductCommand::Export {
                revision: Digest::parse(&revision)?,
                format: format(&stated)?,
                cost_at: cost_quantity,
            });
            return Ok(export_or_command(command, out));
        }
        Product::Estimate { estimate } => {
            return sourcing(SourcingCommand::RecordEstimate {
                content: spec_file(&estimate)?,
            })
        }
        Product::Cost {
            revision,
            quantities,
        } => {
            return sourcing(SourcingCommand::RollUp {
                revision: Digest::parse(&revision)?,
                quantities,
            })
        }
        Product::Create { product, name } => ProductCommand::Create {
            product: ProductId::parse(&product)?,
            name,
        },
        Product::Revise {
            product,
            lines,
            parent,
            change,
        } => ProductCommand::Revise {
            product: ProductId::parse(&product)?,
            parent: parent.as_deref().map(Digest::parse).transpose()?,
            lines: spec_file::<Vec<Line>>(&lines)?,
            change: change.request(),
        },
        Product::Update { product, change } => ProductCommand::Update {
            product: ProductId::parse(&product)?,
            change: change.request(),
        },
        Product::Impact { from, to } => ProductCommand::Impact {
            from: Digest::parse(&from)?,
            to: Digest::parse(&to)?,
        },
        Product::Bom { revision, flat } => ProductCommand::Bom {
            revision: Digest::parse(&revision)?,
            flatten: flat,
        },
        Product::WhereUsed {
            part,
            product,
            part_revision,
            product_revision,
            artifact,
        } => {
            let digest = |text: &str| Digest::parse(text);
            let target = if let Some(part) = part {
                Target::Part(PartId::parse(&part)?)
            } else if let Some(product) = product {
                Target::Product(ProductId::parse(&product)?)
            } else if let Some(revision) = part_revision {
                Target::Item(Item::PartRevision(digest(&revision)?))
            } else if let Some(revision) = product_revision {
                Target::Item(Item::ProductRevision(digest(&revision)?))
            } else if let Some(artifact) = artifact {
                Target::Item(Item::External(digest(&artifact)?))
            } else {
                return Err(Error::invalid(
                    "where-used",
                    "give one of --part, --product, --part-revision, --product-revision or --artifact",
                ));
            };
            ProductCommand::WhereUsed { target }
        }
    };
    product_request(command)
}

/// Largest JSON specification file accepted.
const MAX_SPEC_BYTES: u64 = 128 * 1024;
/// Largest JSON configuration file accepted (machine profile, price book, credentials).
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Reads a file of at most `max_bytes`; a larger one is refused as `what`.
fn read_bounded(what: &'static str, path: &Path, max_bytes: u64) -> Result<Vec<u8>, Error> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(Error::invalid(
            what,
            format!(
                "{} exceeds maximum size of {max_bytes} bytes",
                path.display()
            ),
        ));
    }
    Ok(bytes)
}

/// Reads a form's draft file of at most `max_bytes`; a draft that does not
/// parse is refused under the same label as one that is too big.
fn draft_file<T: serde::de::DeserializeOwned>(
    what: &'static str,
    path: &Path,
    max_bytes: usize,
) -> Result<T, Error> {
    serde_json::from_slice(&read_bounded(what, path, max_bytes as u64)?)
        .map_err(|error| Error::invalid(what, error.to_string()))
}

fn request(action: Action, actor: &ActorId) -> Result<Request, Error> {
    Ok(Request::Command(Box::new(match action {
        Action::CreatePart { part, name } => Command::CreatePart {
            part: PartId::parse(&part)?,
            name,
        },
        Action::AddArtifact { file, media_type } => Command::AddArtifact {
            bytes: read_bounded("artifact", &file, MAX_ARTIFACT_BYTES)?,
            media_type,
            name: file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
        },
        Action::GetArtifact { artifact, out } => {
            return Ok(Request::Query(Query::GetArtifact {
                artifact: Digest::parse(&artifact)?,
                out,
            }));
        }
        Action::CreateRevision {
            part,
            parent,
            artifacts,
            material,
            quantity,
            units,
        } => {
            let mut unit_by_role = BTreeMap::new();
            for entry in units {
                let (role, unit) = entry
                    .split_once('=')
                    .ok_or_else(|| Error::invalid("unit", "expected ROLE=UNIT"))?;
                if unit_by_role
                    .insert(role.to_owned(), LengthUnit::parse(unit)?)
                    .is_some()
                {
                    return Err(Error::invalid(
                        "unit",
                        format!("role {role} is given a unit twice"),
                    ));
                }
            }
            let mut by_role = BTreeMap::new();
            for entry in artifacts {
                let (role, digest) = entry
                    .split_once('=')
                    .ok_or_else(|| Error::invalid("artifact", "expected ROLE=DIGEST"))?;
                if by_role
                    .insert(role.to_owned(), Digest::parse(digest)?)
                    .is_some()
                {
                    return Err(Error::invalid(
                        "artifact",
                        format!("role {role} is given twice"),
                    ));
                }
            }
            Command::CreateRevision {
                part: PartId::parse(&part)?,
                parent: parent.as_deref().map(Digest::parse).transpose()?,
                artifacts: by_role,
                material,
                quantity,
                units: unit_by_role,
            }
        }
        Action::ReadIntake { part, artifact } => Command::ReadIntake {
            part: PartId::parse(&part)?,
            artifact: Digest::parse(&artifact)?,
        },
        Action::AddDimension {
            part,
            nominal,
            upper,
            lower,
            measure,
            feature,
            said,
        } => Command::AddRequirement {
            content: RequirementContent {
                part: PartId::parse(&part)?,
                feature,
                requirement: RequirementKind::Dimension {
                    nominal: Length::parse(&nominal)?,
                    upper: Length::parse(&upper)?,
                    lower: Length::parse(&lower)?,
                    measure: measure.as_deref().map(Measure::parse).transpose()?,
                },
                source: Source::Stated {
                    by: actor.clone(),
                    text: said,
                },
            },
        },
        Action::WithdrawRequirement {
            requirement,
            reason,
        } => Command::WithdrawRequirement {
            requirement: Digest::parse(&requirement)?,
            reason,
        },
        Action::ConfirmRequirement {
            requirement,
            feature,
        } => Command::ConfirmRequirement {
            requirement: Digest::parse(&requirement)?,
            feature,
        },
        Action::AddFileRequirement {
            part,
            artifact,
            start,
            end,
            excerpt,
            requirement,
            feature,
        } => Command::AddRequirement {
            content: RequirementContent {
                part: PartId::parse(&part)?,
                feature,
                requirement: serde_json::from_str(&requirement).map_err(|error| {
                    Error::invalid("requirement", format!("it is not a requirement: {error}"))
                })?,
                source: Source::Artifact {
                    artifact: Digest::parse(&artifact)?,
                    start,
                    end,
                    excerpt,
                },
            },
        },
        Action::RaiseQuestion { part, text, said } => Command::RaiseQuestion {
            content: QuestionContent {
                part: PartId::parse(&part)?,
                text,
                source: Source::Stated {
                    by: actor.clone(),
                    text: said,
                },
            },
        },
        Action::AnswerQuestion { question, answer } => Command::AnswerQuestion {
            question: Digest::parse(&question)?,
            answer,
        },
        Action::InspectGeometry {
            revision,
            role,
            cross_check,
        } => Command::InspectGeometry {
            revision: Digest::parse(&revision)?,
            role,
            cross_check,
        },
        Action::SummarizeGeometry { revision } => Command::SummarizeGeometry {
            revision: Digest::parse(&revision)?,
        },
        Action::RenderGeometry { revision, role } => Command::RenderGeometry {
            revision: Digest::parse(&revision)?,
            role,
        },
        Action::CheckRequirements { revision } => Command::CheckRequirements {
            revision: Digest::parse(&revision)?,
        },
        Action::DeclareMachineProfile { file } => Command::DeclareMachineProfile {
            content: serde_json::from_slice(&read_bounded(
                "machine profile",
                &file,
                MAX_CONFIG_BYTES,
            )?)?,
        },
        Action::DeclarePriceBook { file } => Command::DeclarePriceBook {
            content: serde_json::from_slice(&read_bounded("price book", &file, MAX_CONFIG_BYTES)?)?,
        },
        Action::GetCapabilities => Command::GetCapabilities,
        Action::Person(Person::RegisterKey {
            public_key,
            person,
            recovery_key,
            no_recovery,
        }) => Command::RegisterPersonKey {
            public_key: public_key.ok_or_else(|| {
                Error::invalid(
                    "--public-key",
                    "give the public key, or --sign-key to register its public half",
                )
            })?,
            person: person.as_deref().map(ActorId::parse).transpose()?,
            recovery_key: recovery_key
                .as_deref()
                .map(sign::public_key_or_file)
                .transpose()?,
            no_recovery,
        },
        Action::Person(Person::RevokeKey { person, key }) => Command::RevokePersonKey {
            person: ActorId::parse(&person)?,
            key: Digest::parse(&key)?,
        },
        Action::Person(Person::Keys) => Command::PersonKeys,
        Action::Person(Person::NewKey { .. }) => {
            return Err(Error::invalid(
                "lsh person new-key",
                "is answered before any data is read",
            ))
        }
        Action::CheckDfm { revision } => Command::CheckDfm {
            revision: Digest::parse(&revision)?,
        },
        Action::ProposeOptions { revision } => Command::ProposeOptions {
            revision: Digest::parse(&revision)?,
        },
        Action::RequestQuote {
            revision,
            quantity,
            service_tier,
        } => Command::RequestQuote {
            revision: Digest::parse(&revision)?,
            quantity,
            service_tier: service_tier
                .as_deref()
                .map(|tier| match tier {
                    "standard" => Ok(ServiceTier::Standard),
                    "expedite" => Ok(ServiceTier::Expedite),
                    _ => Err(Error::invalid(
                        "service tier",
                        "expected 'standard' or 'expedite'",
                    )),
                })
                .transpose()?,
        },
        Action::GetQuote { quote } => Command::GetQuote {
            quote: Digest::parse(&quote)?,
        },
        Action::CompareQuotes { a, b } => Command::CompareQuotes {
            a: Digest::parse(&a)?,
            b: Digest::parse(&b)?,
        },
        Action::Order(action) => return order::request(action),
        Action::Auth(action) => auth::to_command(action)?,
        Action::ServeMcp { .. } | Action::ServeHttp { .. } => {
            return Err(Error::invalid(
                "command",
                "server actions are handled at startup",
            ));
        }
        Action::Research(action) => return research(action),
        Action::Tooling(action) => return tooling::request(action),
        Action::Job(action) => return job::request(action),
        Action::Run(action) => return run_ledger::request(action),
        Action::Product(action) => return product(action),
        Action::Build(action) => return build(action),
        Action::Design(action) => return design(action),
        Action::Study(action) => return study(action),
        Action::Gate(action) => return gate(action),
        Action::Autonomy(action) => return autonomy(action),
        Action::Assembly(action) => return assembly(action),
        Action::Requirement(action) => return requirement(action),
        Action::Assume(action) => return assume(action),
        Action::Catalogue(action) => return catalogue(action),
        Action::Offer(action) => return offer(action),
        Action::State => return Ok(Request::Query(Query::State)),
        Action::Verify { restore_head } => {
            return Ok(Request::Query(Query::Verify { restore_head }))
        }
        Action::Commands => {
            return Err(Error::invalid(
                "lsh commands",
                "is answered before any data is read",
            ))
        }
    })))
}

/// Exit code for a refused command.
const REFUSED: u8 = 1;
/// Exit code for a check or inspection that ran and did not pass.
const NOT_PASSED: u8 = 3;

/// Reads a job editor draft and, only when the hub says it is ready, imports
/// the job file it composed, byte for byte, through `job.import` and its own
/// checks. A draft that is not ready records nothing.
fn record_draft(hub: &Hub, context: &Context, command: Command) -> harness_core::ToolResult {
    use harness_core::job::editor::{NOT_READY, NOT_READY_HINT};
    let draft = hub.execute(context, command);
    if !draft.ok {
        return draft;
    }
    let ready = draft.metadata.get("ready") == Some(&serde_json::Value::Bool(true));
    match draft
        .metadata
        .get("job_file")
        .and_then(serde_json::Value::as_str)
    {
        Some(text) if ready => hub.execute(
            context,
            Command::Job(harness_core::job::JobCommand::Import {
                bytes: text.as_bytes().to_vec(),
            }),
        ),
        _ => not_ready(&draft, NOT_READY, NOT_READY_HINT),
    }
}

/// Reads a setup draft and, only when the hub says it is ready, declares
/// exactly the setup the answer names through `job.declare_setup`, which
/// runs every check again. A draft that is not ready declares nothing.
fn declare_setup(hub: &Hub, context: &Context, command: Command) -> harness_core::ToolResult {
    use harness_core::job::setup::{SetupSpec, NOT_READY, NOT_READY_HINT};
    /// The arguments of `job.declare_setup`, as the form's answer gives them.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Declare {
        setup: harness_core::SetupId,
        machine: String,
        spec: SetupSpec,
    }
    declare_from_form(
        hub,
        context,
        command,
        "setup",
        (NOT_READY, NOT_READY_HINT),
        |Declare {
             setup,
             machine,
             spec,
         }| {
            Command::Job(harness_core::job::JobCommand::DeclareSetup {
                setup,
                machine,
                spec,
            })
        },
    )
}

/// Reads a force data draft and, only when the hub says it is ready,
/// declares exactly the record the answer names through
/// `job.declare_material_forces`, which runs every check again. A draft
/// that is not ready declares nothing.
fn declare_material_forces(
    hub: &Hub,
    context: &Context,
    command: Command,
) -> harness_core::ToolResult {
    use harness_core::job::forces::{MaterialForcesSpec, NOT_READY, NOT_READY_HINT};
    /// The arguments of `job.declare_material_forces`, as the form's answer gives them.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Declare {
        forces: harness_core::MaterialForcesId,
        spec: MaterialForcesSpec,
    }
    declare_from_form(
        hub,
        context,
        command,
        "force data",
        (NOT_READY, NOT_READY_HINT),
        |Declare { forces, spec }| {
            Command::Job(harness_core::job::JobCommand::DeclareMaterialForces { forces, spec })
        },
    )
}

/// Runs a shop form and, only when its answer is ready, runs the write
/// command built from the answer's `declare` arguments. A form that is not
/// ready declares nothing and its problems become the refusal's findings;
/// arguments that do not read back are a fault in the hub, named by `noun`.
fn declare_from_form<D: serde::de::DeserializeOwned>(
    hub: &Hub,
    context: &Context,
    command: Command,
    noun: &str,
    (text, hint): (&str, &str),
    build: impl FnOnce(D) -> Command,
) -> harness_core::ToolResult {
    let form = hub.execute(context, command);
    if !form.ok {
        return form;
    }
    let ready = form.metadata.get("ready") == Some(&serde_json::Value::Bool(true));
    let declare = form
        .metadata
        .get("declare")
        .filter(|_| ready)
        .map(D::deserialize);
    match declare {
        Some(Ok(declare)) => hub.execute(context, build(declare)),
        Some(Err(error)) => harness_core::ToolResult::refusal(
            format!("The hub's {noun} could not be read back: {error}. Nothing was declared."),
            "This is a fault in the hub. Ask a person to look at it; do not retry.",
        ),
        None => not_ready(&form, text, hint),
    }
}

/// The problems of a form's answer as the findings of a refusal that says
/// nothing was declared.
fn not_ready(form: &harness_core::ToolResult, text: &str, hint: &str) -> harness_core::ToolResult {
    let mut refusal = harness_core::ToolResult::refusal(text, hint);
    if let Some(serde_json::Value::Array(findings)) = form.metadata.get("findings") {
        refusal.findings = findings
            .iter()
            .filter_map(|f| f.get("text").and_then(serde_json::Value::as_str))
            .map(str::to_owned)
            .collect();
    }
    refusal
}

fn run(cli: Cli) -> Result<Option<(serde_json::Value, u8)>, Error> {
    if matches!(cli.action, Action::Commands) {
        let tree = <Cli as clap::CommandFactory>::command();
        return Ok(Some((command_catalogue::catalogue(&tree), 0)));
    }
    let link = cli
        .link
        .as_deref()
        .map(run_ledger::parse_link)
        .transpose()?;
    if link.is_some()
        && matches!(
            cli.action,
            Action::ServeMcp { .. } | Action::ServeHttp { .. }
        )
    {
        return Err(Error::invalid("run link", "cannot be set for a server"));
    }
    if let Action::Person(Person::NewKey { out }) = &cli.action {
        let public_key = sign::new_key(out)?;
        let result = harness_core::ToolResult::success(format!(
            "Made a new key in {}.",
            out.display()
        ))
        .meta("public_key", public_key)
        .next(
            "Keep the file somewhere only you can reach. Register it with lsh person register-key.",
        );
        return Ok(Some((serde_json::to_value(result)?, 0)));
    }
    let mut cli = cli;
    if let Action::Person(Person::RegisterKey {
        public_key: public_key @ None,
        ..
    }) = &mut cli.action
    {
        *public_key = cli
            .sign_key
            .as_deref()
            .map(sign::public_key_of)
            .transpose()?;
    }
    let root = cli
        .root
        .as_deref()
        .ok_or_else(|| Error::invalid("root", "set --root or LSH_ROOT"))?;
    let hub = Hub::open(root)
        .with_geometry(Box::new(LocalGeometryWorker))
        .with_cam(Box::new(LocalCamEngine))
        .with_manifest_check(Box::new(job_check::CompileCheck));
    let hub = match cli.shop {
        Some(shop) => hub.with_shop(TenantId::parse(&shop)?),
        None => hub,
    };
    // A worker is loaded only for a command that may run it (a script
    // submitted or rebuilt runs the design worker, an assembly checked or
    // imported the assembly worker, a server either), so a bad declaration
    // does not stop `state`, `verify` or any other command.
    let serves = matches!(
        cli.action,
        Action::ServeMcp { .. } | Action::ServeHttp { .. }
    );
    // A server signs for nobody: only a person at their own machine does.
    let signer = if serves {
        None
    } else {
        sign::from_flags(cli.sign_key.as_deref(), cli.sign_with_caller)?
    };
    let hub = match signer {
        Some(signer) => hub.with_person_signer(signer),
        None => hub,
    };
    let uses_design_worker = serves
        || matches!(
            cli.action,
            Action::Design(Design::Submit {
                source: Some(_),
                ..
            }) | Action::Design(Design::Rebuild { .. })
                | Action::Design(Design::Preflight { .. })
                | Action::Design(Design::Propose { .. })
        );
    let uses_assembly_worker = serves
        || matches!(
            cli.action,
            Action::Assembly(Assembly::Check { .. }) | Action::Assembly(Assembly::Import { .. })
        );
    let design_worker = cli
        .design_worker
        .as_ref()
        .filter(|_| uses_design_worker)
        .map(|declaration| worker::ProcessWorker::load("design worker", declaration))
        .transpose()?;
    let unsandboxed_design = design_worker
        .as_ref()
        .is_some_and(|worker| !harness_core::design::DesignWorker::id(worker).sandboxed);
    let hub = match design_worker {
        Some(worker) => hub.with_design_worker(Box::new(worker)),
        None => hub,
    };
    let assembly_worker = cli
        .assembly_worker
        .as_ref()
        .filter(|_| uses_assembly_worker)
        .map(|declaration| worker::ProcessWorker::load("assembly worker", declaration))
        .transpose()?;
    let unsandboxed_assembly = assembly_worker
        .as_ref()
        .is_some_and(|worker| !harness_core::assembly::AssemblyWorker::id(worker).sandboxed);
    let hub = match assembly_worker {
        Some(worker) => hub.with_assembly_worker(Box::new(worker)),
        None => hub,
    };
    if let Action::ServeHttp {
        bind,
        credentials,
        max_body_bytes,
        max_workers,
        max_connections_per_address,
        trusted_proxies,
        rate_limit_per_minute,
        public_url,
        access_log,
        allow_trial_registration,
        trial_registrations_per_minute,
        trial_registrations_per_address_per_hour,
        trial_rate_limit_per_minute,
        trial_storage_quota_mib,
        trial_ttl_hours,
        allow_unsandboxed_workers,
    } = &cli.action
    {
        let credentials = match credentials {
            Some(path) => {
                let raw = read_bounded("credentials", path, MAX_CONFIG_BYTES)?;
                Credentials::from_json(&raw)?
            }
            None => {
                if hub.shop().is_none() {
                    return Err(Error::invalid(
                        "credentials",
                        "pass --credentials <file>, or configure --shop to authenticate hub-issued / trial tokens",
                    ));
                }
                Credentials::empty()
            }
        };
        if *allow_trial_registration && hub.shop().is_none() {
            return Err(Error::invalid(
                "allow-trial-registration",
                "--allow-trial-registration requires --shop <tenant>",
            ));
        }
        // Customer tenants only, as before: the shop's commands run no design
        // or assembly source, and a token for the shop is refused below.
        // Trial registration or pure hub-backed auth (no static credentials)
        // serves arbitrary tenants and therefore forbids unsandboxed workers.
        // When a single-tenant static credentials file is used alongside an
        // unsandboxed worker, hub-backed tokens are disabled so a second
        // tenant can never authenticate to that worker.
        let allow_hub_tokens = !(unsandboxed_design || unsandboxed_assembly)
            || *allow_trial_registration
            || credentials.tenant_count() == 0;
        let tenants = if *allow_trial_registration || credentials.tenant_count() == 0 {
            credentials.tenant_count().max(2)
        } else {
            credentials.tenant_count()
        };
        check_shared_design_worker(tenants, unsandboxed_design)?;
        check_shared_assembly_worker(tenants, unsandboxed_assembly)?;
        check_sandboxed_workers(
            *allow_unsandboxed_workers,
            unsandboxed_design,
            unsandboxed_assembly,
        )?;
        let trial_ttl_ms = (*trial_ttl_hours)
            .max(1)
            .checked_mul(3_600_000)
            .ok_or_else(|| Error::invalid("trial-ttl-hours", "trial lifetime overflowed"))?;
        let config = HttpConfig {
            max_body_bytes: *max_body_bytes,
            max_workers: *max_workers,
            rate_limit_per_minute: *rate_limit_per_minute,
            public_url: public_url.clone(),
            access_log: *access_log,
            allow_trial_registration: *allow_trial_registration,
            trial_registrations_per_minute: *trial_registrations_per_minute,
            trial_ttl_ms,
            allow_hub_tokens,
            max_connections_per_address: *max_connections_per_address,
            trusted_proxies: trusted_proxies.clone(),
            trial_registrations_per_address_per_hour: *trial_registrations_per_address_per_hour,
            trial_rate_limit_per_minute: *trial_rate_limit_per_minute,
            trial_storage_quota_bytes: trial_storage_quota_mib
                .checked_mul(1024 * 1024)
                .ok_or_else(|| Error::invalid("trial-storage-quota-mib", "too large"))?,
            ..HttpConfig::default()
        };
        let server = HttpServer::bind_with_config(bind, &hub, credentials, config)?;
        let address = server.local_addr()?;
        let _ = writeln!(io::stderr().lock(), "Listening on http://{address}");
        server.serve()?;
        return Ok(None);
    }
    let tenant = TenantId::parse(
        cli.tenant
            .as_deref()
            .ok_or_else(|| Error::invalid("tenant", "set --tenant or LSH_TENANT"))?,
    )?;
    let actor = ActorId::parse(
        cli.actor
            .as_deref()
            .ok_or_else(|| Error::invalid("actor", "set --actor or LSH_ACTOR"))?,
    )?;
    if let Action::Auth(auth::Action::Issue {
        for_tenant,
        for_actor,
        role,
        client_name,
        ttl_hours,
    }) = cli.action
    {
        if hub.shop() != Some(&tenant) {
            return Err(Error::invalid(
                "tenant",
                "lsh auth issue must run against the configured --shop tenant",
            ));
        }
        return auth::run_issue(
            &hub,
            actor,
            &for_tenant,
            &for_actor,
            &role,
            client_name,
            ttl_hours,
        )
        .map(Some);
    }
    if let Action::ServeMcp {
        staff,
        ref design_part,
        ref design_revision,
        ref design_request,
        ref design_active,
    } = cli.action
    {
        if hub.shop() == Some(&tenant) {
            return Err(Error::invalid(
                "tenant",
                format!(
                    "MCP gateway credentials must not grant access to the shop tenant {:?}",
                    tenant.as_str()
                ),
            ));
        }
        let identity = if staff {
            Identity::staff(tenant, actor)
        } else {
            Identity::new(tenant, actor)
        };
        if let Some(active) = design_active {
            mcp::serve_design_workspace(
                &hub,
                &identity,
                active,
                io::stdin().lock(),
                io::stdout().lock(),
            )?;
        } else if let (Some(part), Some(revision), Some(request)) =
            (design_part, design_revision, design_request)
        {
            let scope = mcp::DesignScope {
                part: PartId::parse(part)?,
                revision: Digest::parse(revision)?,
                request: Digest::parse(request)?,
            };
            mcp::serve_design(
                &hub,
                &identity,
                &scope,
                io::stdin().lock(),
                io::stdout().lock(),
            )?;
        } else {
            mcp::serve(&hub, &identity, io::stdin().lock(), io::stdout().lock())?;
        }
        return Ok(None);
    }
    let context = Context {
        tenant,
        actor,
        role: Role::Staff,
        run: link,
    };
    match request(cli.action, &context.actor).map_err(bad_input)? {
        Request::Command(command) => {
            let result = hub.execute(&context, *command);
            let code = if !result.ok {
                REFUSED
            } else if result.metadata.get("passed") == Some(&serde_json::Value::Bool(false)) {
                NOT_PASSED
            } else {
                0
            };
            Ok((serde_json::to_value(result)?, code))
        }
        Request::Export(command, out) => {
            // The file is opened before the hub is asked, so a path that
            // cannot be written is refused with nothing changed.
            // A link counts as there before, even one to nothing.
            let existed = std::fs::symlink_metadata(&out).is_ok();
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&out)
                .map_err(|error| {
                    Error::invalid("--out", format!("{} cannot be written: {error}", out.display()))
                })?;
            let is_job_export = matches!(*command, Command::Job(harness_core::job::JobCommand::Export { .. } | harness_core::job::JobCommand::QualificationExport { .. }));
            let mut result = hub.execute(&context, *command);
            let mut code = if result.ok { 0 } else { REFUSED };
            if !result.ok && !existed {
                let _ = std::fs::remove_file(&out);
            }
            if result.ok {
                if let Some(serde_json::Value::String(text)) = result.metadata.remove("text") {
                    if is_job_export {
                        // G-code: a partial or wrong file is cleared, and the
                        // text never goes to the printed answer.
                        let (written, good) = write_released_program(
                            result,
                            &mut file,
                            &out,
                            existed,
                            &text,
                            |file, bytes| file.write_all(bytes),
                        );
                        if !good {
                            code = REFUSED;
                        }
                        return Ok(Some((serde_json::to_value(written)?, code)));
                    }
                    // Only a regular file is emptied first.
                    let written = empty_if_regular(&mut file)
                        .and_then(|()| file.write_all(text.as_bytes()));
                    result = match written {
                        Ok(()) => result.meta("written_to", out.to_string_lossy().into_owned()),
                        // The hub has applied the command: say so, and keep the text.
                        Err(error) => {
                            code = REFUSED;
                            let mut result = result.meta("text", text);
                            result.findings.push(format!(
                                "The command was applied, but {} could not be written ({error}); the text is in metadata.text.",
                                out.display()
                            ));
                            result
                        }
                    };
                }
            }
            Ok((serde_json::to_value(result)?, code))
        }
        Request::RecordDraft(command) => {
            let result = record_draft(&hub, &context, *command);
            let code = if result.ok { 0 } else { REFUSED };
            Ok((serde_json::to_value(result)?, code))
        }
        Request::DeclareSetup(command) => {
            let result = declare_setup(&hub, &context, *command);
            let code = if result.ok { 0 } else { REFUSED };
            Ok((serde_json::to_value(result)?, code))
        }
        Request::DeclareMaterialForces(command) => {
            let result = declare_material_forces(&hub, &context, *command);
            let code = if result.ok { 0 } else { REFUSED };
            Ok((serde_json::to_value(result)?, code))
        }
        Request::SimulateStock {
            experiment,
            arm,
            input,
        } => {
            let result = record_stock_trial(&hub, &context, experiment, arm, &input)?;
            let code = if result.ok { 0 } else { REFUSED };
            Ok((serde_json::to_value(result)?, code))
        }
        Request::Query(_) if context.run.is_some() => {
            return Err(Error::invalid(
                "run link",
                "cannot be set on read-only queries",
            ));
        }
        Request::Query(Query::Verify { restore_head }) => {
            if restore_head {
                let newest = hub.restore_head(&context.tenant)?;
                eprintln!("The newest entry is recorded as entry {newest}.");
            }
            let state = hub.verify(&context.tenant)?;
            for file in hub.set_aside_files(&context.tenant)? {
                eprintln!(
                    "{} holds what a command that was stopped part-way had written. It never happened; the file may be removed.",
                    file.display()
                );
            }
            Ok((serde_json::to_value(state)?, 0))
        }
        Request::Query(Query::State) => Ok((serde_json::to_value(hub.state(&context.tenant)?)?, 0)),
        Request::Query(Query::GetArtifact { artifact, out }) => {
            let state = hub.state(&context.tenant)?;
            let info = state
                .artifacts
                .get(&artifact)
                .ok_or_else(|| Error::not_found("artifact", &artifact))?;
            let bytes = hub.artifact(&context.tenant, &artifact)?;
            let value = if let Some(path) = out {
                std::fs::write(&path, &bytes)?;
                serde_json::json!({
                    "artifact": artifact.as_str(),
                    "media_type": info.media_type.as_str(),
                    "name": info.name.as_deref(),
                    "size": info.size,
                    "out": path.display().to_string(),
                })
            } else {
                serde_json::json!({
                    "artifact": artifact.as_str(),
                    "media_type": info.media_type.as_str(),
                    "name": info.name.as_deref(),
                    "size": info.size,
                    "bytes_base64": STANDARD.encode(&bytes),
                })
            };
            Ok((value, 0))
        }
        Request::Query(Query::Run(query)) => Ok((query.execute(&hub, &context)?, 0)),
        Request::Query(Query::Experiment(experiment)) => {
            let state = hub.state(&context.tenant)?;
            let found = state
                .research
                .experiments
                .get(&experiment)
                .ok_or_else(|| Error::not_found("experiment", &experiment))?;
            Ok((serde_json::to_value(found)?, 0))
        }
        Request::Query(Query::Practices {
            subject,
            conditions,
        }) => {
            let state = hub.state(&context.tenant)?;
            let found: BTreeMap<_, _> = state
                .research
                .active_practices(subject, &conditions)
                .collect();
            Ok((serde_json::to_value(found)?, 0))
        }
    }
    .map(Some)
}

/// Nothing has reached the hub while a command is being read, so a file that
/// cannot be read or parsed is bad input, not failed storage.
fn bad_input(error: Error) -> Error {
    match error {
        Error::Io(error) => Error::invalid("input file", format!("cannot be read: {error}")),
        Error::Json(error) => Error::invalid("input file", format!("cannot be parsed: {error}")),
        other => other,
    }
}

/// A refusal before the hub is reached has the same shape as one from it.
fn refused(error: &Error) -> serde_json::Value {
    serde_json::to_value(harness_core::hub::refusal(error)).unwrap_or_else(
        |_| serde_json::json!({ "ok": false, "summary": format!("Refused: {error}.") }),
    )
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let serving = matches!(
        cli.action,
        Action::ServeMcp { .. } | Action::ServeHttp { .. }
    );
    let (value, code) = match run(cli) {
        Ok(Some(output)) => output,
        Ok(None) => return ExitCode::SUCCESS,
        Err(error) if serving => {
            let _ = writeln!(io::stderr().lock(), "Refused: {error}.");
            return ExitCode::FAILURE;
        }
        Err(error) => (refused(&error), REFUSED),
    };
    let printed = serde_json::to_string_pretty(&value)
        .map_err(std::io::Error::from)
        .and_then(|text| writeln!(std::io::stdout().lock(), "{text}"));
    // The reader may have gone away, for example a closed pipe.
    if printed.is_ok() {
        ExitCode::from(code)
    } else {
        ExitCode::FAILURE
    }
}

/// A staff caller's design source runs with the server account's files, so
/// an unsandboxed design worker would let one tenant reach another's.
fn check_shared_design_worker(tenants: usize, unsandboxed: bool) -> Result<(), Error> {
    if tenants > 1 && unsandboxed {
        return Err(Error::invalid(
            "design worker",
            "it is declared with \"sandbox\": \"none\", and the credentials name more than one tenant; serve one tenant, from an account that can reach only that tenant's files, or declare a sandboxed design worker",
        ));
    }
    Ok(())
}

/// An unsandboxed assembly worker runs with the server account's files, so
/// it must not be shared across multiple tenants.
fn check_shared_assembly_worker(tenants: usize, unsandboxed: bool) -> Result<(), Error> {
    if tenants > 1 && unsandboxed {
        return Err(Error::invalid(
            "assembly worker",
            "it is declared with \"sandbox\": \"none\", and the credentials name more than one tenant; serve one tenant, from an account that can reach only that tenant's files, or declare a sandboxed assembly worker",
        ));
    }
    Ok(())
}

/// `serve-http` answers callers over the network, so it runs a worker only
/// in a sandbox, unless it is told otherwise for local development.
fn check_sandboxed_workers(allowed: bool, design: bool, assembly: bool) -> Result<(), Error> {
    let unsandboxed = [("design worker", design), ("assembly worker", assembly)]
        .into_iter()
        .find(|(_, unsandboxed)| *unsandboxed);
    match unsandboxed {
        Some((what, _)) if !allowed => Err(Error::invalid(
            what,
            "it is declared with \"sandbox\": \"none\", and serve-http runs a worker only in a sandbox; declare the sandbox this system has (\"linux\" or \"macos\"), or, for local development only, pass --allow-unsandboxed-workers",
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_http_runs_an_unsandboxed_worker_only_when_told_to() {
        assert!(check_sandboxed_workers(false, false, false).is_ok());
        assert!(check_sandboxed_workers(true, true, true).is_ok());
        for (design, assembly) in [(true, false), (false, true), (true, true)] {
            assert!(matches!(
                check_sandboxed_workers(false, design, assembly),
                Err(Error::Invalid { .. })
            ));
        }
    }

    #[test]
    fn only_a_shared_gateway_refuses_an_unsandboxed_design_worker() {
        assert!(check_shared_design_worker(1, true).is_ok());
        assert!(check_shared_design_worker(2, false).is_ok());
        assert!(check_shared_design_worker(0, true).is_ok());
        assert!(matches!(
            check_shared_design_worker(2, true),
            Err(Error::Invalid { .. })
        ));
        assert!(check_shared_assembly_worker(1, true).is_ok());
        assert!(check_shared_assembly_worker(2, false).is_ok());
        assert!(matches!(
            check_shared_assembly_worker(2, true),
            Err(Error::Invalid { .. })
        ));
    }

    #[test]
    fn an_exported_program_read_back_with_another_digest_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plate.nc");
        std::fs::write(&path, b"G0 X0\n").unwrap();
        let released = |program: &Digest| {
            harness_core::ToolResult::success("Released.").meta("program", program.as_str())
        };
        // The same bytes: agreed, and the digest read back is reported.
        let (result, agrees) = read_back(released(&Digest::of(b"G0 X0\n")), &path);
        assert!(agrees);
        assert_eq!(
            result.metadata["read_back_digest"],
            Digest::of(b"G0 X0\n").as_str()
        );
        assert_eq!(
            result.findings,
            [format!(
                "Written to {} and read back: SHA-256 {} is the released program.",
                path.display(),
                Digest::of(b"G0 X0\n")
            )]
        );
        // Other bytes on disk: not agreed, with a finding that says not to run it.
        let (result, agrees) = read_back(released(&Digest::of(b"G0 X1\n")), &path);
        assert!(!agrees);
        assert!(
            result.findings[0].contains("not the released program"),
            "{:?}",
            result.findings
        );
        // A path that is not a regular file is not read back, and says so.
        let (result, agrees) = read_back(released(&Digest::of(b"")), &dir.path().join("gone"));
        assert!(agrees, "not a regular file, so nothing to compare");
        assert!(result.findings[0].contains("not a regular file"));
    }

    /// A released program written part way, or not as released, is cleared
    /// from the chosen path, and the answer never holds the program text.
    #[test]
    fn a_program_written_part_way_or_wrongly_is_cleared_and_its_text_is_not_printed() {
        let dir = tempfile::tempdir().unwrap();
        let text = "G0 X0\nG1 X10 F100\nG1 Y10\nM30\n";
        let program = Digest::of(text.as_bytes());
        let released =
            || harness_core::ToolResult::success("Released.").meta("program", program.as_str());
        // Writes the first ten bytes, then fails as a full disk does.
        let part_way = |file: &mut std::fs::File, bytes: &[u8]| {
            file.write_all(&bytes[..10])?;
            Err(io::Error::other("No space left on device"))
        };
        let open = |path: &Path| {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .unwrap()
        };

        // A file this export created is removed.
        let new = dir.path().join("new.nc");
        let mut file = open(&new);
        let (result, good) =
            write_released_program(released(), &mut file, &new, false, text, part_way);
        assert!(!good);
        assert!(
            !new.exists(),
            "a partly written program is left at the path"
        );
        let answer = serde_json::to_string(&result).unwrap();
        assert!(!answer.contains("G1 X10"), "{answer}");
        assert!(!result.metadata.contains_key("text"));
        assert!(
            result.findings[0]
                .contains("The release is recorded, but the program could not be written")
                && result.findings[0].contains("No space left on device")
                && result.findings[0].contains("was removed")
                && result.findings[0].contains("export again to write it"),
            "{:?}",
            result.findings
        );

        // A file that was there before is emptied, not left half written.
        let old = dir.path().join("old.nc");
        std::fs::write(&old, b"an older program, much longer than ten bytes").unwrap();
        let mut file = open(&old);
        let (result, good) =
            write_released_program(released(), &mut file, &old, true, text, part_way);
        assert!(!good);
        assert_eq!(std::fs::read(&old).unwrap(), b"");
        assert!(
            result.findings[0].contains("was emptied"),
            "{:?}",
            result.findings
        );

        // Bytes that are not the released program are found on read back and cleared.
        let wrong = dir.path().join("wrong.nc");
        let mut file = open(&wrong);
        let (result, good) =
            write_released_program(released(), &mut file, &wrong, false, text, |file, bytes| {
                file.write_all(&bytes[1..])
            });
        assert!(!good);
        assert!(!wrong.exists());
        assert!(result.findings[0].contains("not the released program"));
        assert!(
            result.findings[1].contains("was removed"),
            "{:?}",
            result.findings
        );

        // A good write is kept, and says so.
        let good_path = dir.path().join("good.nc");
        let mut file = open(&good_path);
        let (result, good) = write_released_program(
            released(),
            &mut file,
            &good_path,
            false,
            text,
            |file, bytes| file.write_all(bytes),
        );
        assert!(good);
        assert_eq!(std::fs::read(&good_path).unwrap(), text.as_bytes());
        assert_eq!(
            result.metadata["written_to"],
            good_path.to_string_lossy().as_ref()
        );
        assert!(result.findings[0].starts_with("Written to"));
    }

    /// docs/21: --out may be a pipe. The bytes reach the reader and the export
    /// succeeds; a pipe cannot be synced, and need not be.
    #[test]
    fn a_program_written_to_a_pipe_is_delivered_and_not_synced() {
        let text = "G0 X0\nM30\n";
        let program = Digest::of(text.as_bytes());
        let released =
            harness_core::ToolResult::success("Released.").meta("program", program.as_str());
        let (mut reader, writer) = io::pipe().unwrap();
        let mut file = std::fs::File::from(std::os::fd::OwnedFd::from(writer));
        assert!(file.sync_all().is_err(), "a pipe accepted a sync");
        let (result, good) = write_released_program(
            released,
            &mut file,
            // Names a device, as `/dev/stdout` does, but never the test
            // runner's own output, which may be a regular file.
            Path::new("/dev/null"),
            true,
            text,
            |file, bytes| file.write_all(bytes),
        );
        drop(file);
        assert!(good, "{:?}", result.findings);
        let mut received = String::new();
        io::Read::read_to_string(&mut reader, &mut received).unwrap();
        assert_eq!(received, text);
    }

    #[test]
    fn read_bounded_rejects_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.bin");
        std::fs::write(&path, b"0123456789").unwrap();
        assert_eq!(read_bounded("artifact", &path, 10).unwrap(), b"0123456789");
        assert!(matches!(
            read_bounded("artifact", &path, 9),
            Err(Error::Invalid { .. })
        ));
        assert!(matches!(
            read_bounded("credentials", &path, 9),
            Err(Error::Invalid {
                what: "credentials",
                ..
            })
        ));
    }

    /// An oversized spec is refused as what it is, naming the file.
    #[test]
    fn an_oversized_input_file_is_refused_as_what_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spec.json");
        std::fs::write(&path, vec![b' '; (MAX_SPEC_BYTES + 1) as usize]).unwrap();
        let refused = spec_file::<serde_json::Value>(&path)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("input file"), "{refused}");
        assert!(refused.contains("spec.json"), "{refused}");
        assert!(!refused.contains("artifact"), "{refused}");
    }

    #[test]
    fn a_refusal_before_the_hub_has_the_standard_result_shape() {
        let Err(error) = parse(&["open", "e1", "no-such-spec.json"]) else {
            panic!("expected a refusal");
        };
        let error = bad_input(error);
        assert!(matches!(error, Error::Invalid { .. }));
        assert!(matches!(
            bad_input(serde_json::from_str::<u8>("{").unwrap_err().into()),
            Error::Invalid { .. }
        ));
        let value = refused(&error);
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "artifacts",
                "findings",
                "metadata",
                "next_actions",
                "ok",
                "recovery_hint",
                "summary"
            ]
        );
        assert_eq!(value["ok"], false);
    }

    fn parse(args: &[&str]) -> Result<Request, Error> {
        let base = [
            "lsh", "--root", "r", "--tenant", "t", "--actor", "a", "research",
        ];
        let cli = Cli::try_parse_from(base.iter().chain(args)).unwrap();
        request(cli.action, &ActorId::parse("a").unwrap())
    }

    #[test]
    fn a_trial_is_read_from_its_flags() {
        let digest = Digest::of(b"report");
        let parsed = parse(&[
            "trial",
            "e1",
            "--arm",
            "adaptive",
            "--attempt",
            "2",
            "--truth",
            "measured",
            "--measure",
            "cycle_time_s=80.5",
            "--evidence",
            digest.as_str(),
        ])
        .unwrap();
        let Request::Command(command) = parsed else {
            panic!("expected a command");
        };
        let Command::Research(ResearchCommand::RecordTrial {
            attempt,
            truth,
            outcome,
            measurements,
            evidence,
            ..
        }) = *command
        else {
            panic!("expected a trial");
        };
        assert_eq!(attempt, 2);
        assert_eq!(truth, TruthKind::Measured);
        assert_eq!(outcome, Outcome::Completed);
        assert_eq!(measurements["cycle_time_s"].get(), 80.5);
        assert_eq!(evidence, vec![digest]);
    }

    #[test]
    fn bad_trial_flags_are_refused() {
        let trial = ["trial", "e1", "--arm", "a", "--attempt", "1"];
        let with = |extra: &[&str]| parse(&[&trial[..], extra].concat());
        assert!(with(&["--truth", "guessed"]).is_err());
        assert!(with(&["--truth", "measured", "--measure", "time"]).is_err());
        assert!(with(&["--truth", "measured", "--measure", "time=fast"]).is_err());
        assert!(with(&["--truth", "measured", "--measure", "time=nan"]).is_err());
        assert!(with(&[
            "--truth",
            "measured",
            "--measure",
            "t=1",
            "--measure",
            "t=2"
        ])
        .is_err());
        assert!(with(&["--truth", "simulated", "--failed", "tool broke"]).is_ok());
        assert!(parse(&["practices", "--subject", "colour"]).is_err());
        assert!(parse(&["practices", "--subject", "design"]).is_ok());
        assert!(parse(&[
            "practices",
            "--subject",
            "tool",
            "--condition",
            "material=6061"
        ])
        .is_ok());
    }
}
