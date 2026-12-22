//! Phase 4 / Multi-axis Engine Step 4 CAM and verification pipeline (`docs/06-cam-and-verification.md`,
//! `docs/09-safety-and-release.md`, `docs/15-multi-axis-engine.md`).
//!
//! Pipeline stages:
//! 1. **Declare** ([`JobManifest`]): revision, machine profile, spindle limits, dialect, stock,
//!    protected target, fixtures, tool assemblies and operations — zero hidden defaults.
//! 2. **Compile** ([`JobManifest::compile`] -> [`CompiledManifest`]): deterministic validation and
//!    canonical SHA-256 digest identity.
//! 3. **Plan** ([`plan_job`] -> [`PlannedJob`]): 3-axis strategies (`Face`, `PocketRect`,
//!    `ContourRect`, `Drill` including peck drilling) solved on the 5-axis kinematic model and
//!    paired with `harness-cutting` force, power, torque and deflection metrics.
//! 4. **Simulate & 5. Verify** ([`verify_plan`] -> [`VerificationBundle`]): move-by-move conservative
//!    stock subtraction, collision/limit/target verification, cutting-physics checks and tolerance
//!    floor calculation.
//! 6. **Post** ([`post_program`] -> [`PostedProgram`]): explicit ISO 6983 / RS-274 machine code
//!    carrying the manifest and revision digests.
//! 7. **Decode** ([`decode_program`], [`compare_decoded_to_plan`]): independent G-code parser and
//!    modal interpreter recovering joint motion and proving agreement with the plan.
//! 8. **Re-verify** ([`reverify_decoded`] -> [`ReverificationReport`]): replays decoded motion
//!    through conservative stock and collision verification and checks agreement with Stage 5.
//! 9. **Export** ([`export_release`] -> [`ExportBundle`]): hard eight-condition release gate with no
//!    force or bypass option.

mod cutter_edge;
pub mod decode;
mod engagement;
pub mod engine;
pub mod engine_revision;
pub mod gate;
pub mod manifest;
pub mod motion;
pub mod plan;
pub mod post;
mod sheet;
pub mod verify;

pub use decode::{
    compare_decoded_to_plan, decode_program, reverify_decoded, DecodeAgreementReport, DecodeError,
    DecodedMove, DecodedProgram, DecodedToolSegment, ReverificationReport,
};
pub use engine::LocalCamEngine;
pub use engine_revision::ENGINE_REVISION;
pub use gate::{
    execute_cam_stages, export_release, AutonomyLevel, AutonomyPolicy, EvidenceBundle,
    ExportBundle, FindingAcceptance, GateFailure, GeometryCheckEvidence, JobClassGrant,
    PipelineArtifacts, PipelineError, ProvenRunEvidence, QualificationRecord, ReleaseApproval,
    ReleaseRecord, ReleaseRefusal, ReleaseRequest, RevisionClearanceEvidence, SetupSheet,
    SetupToolEntry, ShopInventoryRecords,
};
pub use manifest::{
    ClearanceHeights, CompileError, CompiledManifest, CompiledTool, ControllerDialect,
    DataSourceKind, DeclaredBodyFrame, DialectFamily, DrillRetract, FixtureDeclaration,
    JobManifest, MaterialCuttingDeclaration, MillingDirection, OperationCuttingParams,
    OperationDeclaration, RapidMotion, SectionsFrom, SpindleLimits, StockBlankShape,
    StockDeclaration, Strategy3Axis, TargetDeclaration, TargetRefinementSpec, ToolDeclaration,
    VerificationGrids, WorkpieceDeclaration,
};
pub use plan::{
    move_bound, plan_job, plan_toolpaths, OperationCuttingSummary, PlanError, PlannedJob,
    PlannedMove, PlannedMoveKind, PlannedOperation, Toolpaths, WorstCut,
};
pub use post::{post_program, PostError, PostedProgram, POST_VERSION};
pub use verify::{
    compute_tolerance_floor, verify_plan, CamFinding, FindingCode, FindingSeverity, RecordedScope,
    RecordedVolumeBounds, ToleranceFloor, VerificationBundle, VerificationStage, VerifyError,
};
