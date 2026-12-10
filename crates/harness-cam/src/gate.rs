//! Stage 9: Hard release and export gate (`docs/06-cam-and-verification.md` &
//! `docs/09-safety-and-release.md`).
//!
//! No machine program, setup sheet or release bundle can be exported unless all
//! eight gate conditions hold simultaneously for the exact SHA-256 digests of
//! the revision, compiled manifest, machine profile, post version, verification
//! reports and posted program bytes. There is no force or bypass flag.

use std::collections::{BTreeMap, BTreeSet};

use harness_core::canonical;
use harness_core::ids::{ActorId, Digest, TenantId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::decode::{
    compare_decoded_to_plan, decode_program, reverify_decoded, DecodeAgreementReport, DecodeError,
    DecodedProgram, ReverificationReport,
};
use crate::manifest::{CompileError, CompiledManifest, JobManifest};
use crate::plan::{plan_job, PlanError, PlannedJob};
use crate::post::{post_program, PostError, PostedProgram};
use crate::verify::{
    verify_plan, CamFinding, FindingSeverity, RecordedScope, ToleranceFloor, VerificationBundle,
    VerifyError,
};

/// Gate Condition 1: revision requirements and open-question status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionClearanceEvidence {
    pub tenant: TenantId,
    pub revision: Digest,
    pub open_blocking_requirements: usize,
    pub open_questions: usize,
    pub conflicting_requirements: usize,
}

/// Gate Condition 2: geometry inspection status for the exact revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeometryCheckEvidence {
    pub tenant: TenantId,
    pub revision: Digest,
    pub evidence_digest: Digest,
    pub passed: bool,
}

/// Explicit override of one non-uncertain [`CamFinding`] by a named person,
/// bound to the exact manifest and finding digests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingAcceptance {
    pub tenant: TenantId,
    pub manifest_digest: Digest,
    pub finding_id: Digest,
    pub accepted_by: ActorId,
    pub reason: String,
    pub accepted_at_utc: String,
}

/// Gate Condition 6: four-step ordered qualification of a machine profile and post
/// (`docs/06-cam-and-verification.md` "Qualifying a machine and post").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualificationRecord {
    pub tenant: TenantId,
    pub machine_profile_id: String,
    pub machine_profile_version: String,
    pub machine_profile_digest: Digest,
    pub dialect_id: String,
    pub post_version: String,
    /// Step 1: decoder agreement on fixed test suite.
    pub decoder_suite_evidence: Option<Digest>,
    /// Step 2: supervised dry run in air at the machine.
    pub air_cut_dry_run_evidence: Option<Digest>,
    /// Step 3: cutting standard test part in soft material.
    pub soft_material_test_cut_evidence: Option<Digest>,
    /// Step 4: measured inspection of the cut test part.
    pub test_part_inspection_evidence: Option<Digest>,
}

impl QualificationRecord {
    /// Checks strict sequential order (step `k` cannot be recorded before `1..k-1`)
    /// and returns whether all four qualification steps are complete.
    pub fn check_order_and_completeness(&self) -> Result<bool, &'static str> {
        let steps = [
            self.decoder_suite_evidence.is_some(),
            self.air_cut_dry_run_evidence.is_some(),
            self.soft_material_test_cut_evidence.is_some(),
            self.test_part_inspection_evidence.is_some(),
        ];
        let mut seen_missing = false;
        for present in steps {
            if !present {
                seen_missing = true;
            } else if seen_missing {
                return Err("qualification steps must be completed in strict 1..=4 order");
            }
        }
        Ok(steps.into_iter().all(|p| p))
    }
}

/// Gate Condition 7: registered shop records for tools, stock blanks and fixtures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShopInventoryRecords {
    pub tenant: TenantId,
    /// Map of `record_id -> record_digest`.
    pub tool_records: BTreeMap<String, Digest>,
    pub stock_records: BTreeMap<String, Digest>,
    pub fixture_records: BTreeMap<String, Digest>,
}

/// Job-class autonomy level (`docs/09-safety-and-release.md` "Earning autonomy").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AutonomyLevel {
    /// Agent drafts; a person does the work (program release always refused).
    A0,
    /// Agent does the work; a named person approves every release.
    A1,
    /// Repeat jobs unchanged from a proven run release automatically; anything changed needs a person.
    A2,
    /// Defined job class with a recorded grant releases clean jobs automatically.
    A3,
}

/// Named-person approval of a specific compiled manifest and posted program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseApproval {
    pub tenant: TenantId,
    pub manifest_digest: Digest,
    pub program_digest: Digest,
    pub approver: ActorId,
    pub approved_at_utc: String,
}

/// Evidence of a previously proven physical run for `A2` repeat-job release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProvenRunEvidence {
    pub tenant: TenantId,
    pub manifest_digest: Digest,
    pub program_digest: Digest,
    pub run_evidence_digest: Digest,
    pub inspection_evidence_digest: Digest,
}

/// Named-person grant authorizing `A3` release for a defined job class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobClassGrant {
    pub tenant: TenantId,
    pub job_class: String,
    pub granted_by: ActorId,
    pub yield_evidence_digest: Digest,
}

/// Gate Condition 8: autonomy level and approval inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutonomyPolicy {
    pub level: AutonomyLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_class: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proven_repeat_run: Option<ProvenRunEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_grant: Option<JobClassGrant>,
}

impl Default for AutonomyPolicy {
    fn default() -> Self {
        Self {
            level: AutonomyLevel::A1,
            job_class: None,
            proven_repeat_run: None,
            class_grant: None,
        }
    }
}

/// Structured failure reasons reported when the release gate refuses export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "gate", rename_all = "snake_case")]
pub enum GateFailure {
    TenantMismatch {
        component: String,
        expected: TenantId,
        got: TenantId,
    },
    RevisionNotClear {
        detail: String,
    },
    GeometryNotPassed {
        detail: String,
    },
    ManifestIntegrityFailed,
    StaleOrMismatchedHash {
        component: String,
        expected: Digest,
        got: Digest,
    },
    SimulationIncomplete {
        stage: String,
    },
    UncertainFindingCannotBeReleased {
        finding_id: Digest,
        detail: String,
    },
    UnacceptedFinding {
        finding_id: Digest,
        detail: String,
    },
    InvalidFindingAcceptance {
        finding_id: Digest,
        detail: String,
    },
    DecodeMismatch {
        detail: String,
    },
    ReverificationDisagreed {
        detail: String,
    },
    UnqualifiedMachineOrPost {
        detail: String,
    },
    MissingShopRecord {
        kind: String,
        record_id: String,
    },
    AutonomyDraftOnly,
    MissingApproval {
        detail: String,
    },
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("release gate refused export ({} failure(s)): {failures:?}", failures.len())]
pub struct ReleaseRefusal {
    pub failures: Vec<GateFailure>,
}

/// Complete input to Stage 9 [`export_release`].
pub struct ReleaseRequest<'a> {
    pub tenant: &'a TenantId,
    pub compiled: &'a CompiledManifest,
    pub plan: &'a PlannedJob,
    pub stage5: &'a VerificationBundle,
    pub posted: &'a PostedProgram,
    pub decode_agreement: &'a DecodeAgreementReport,
    pub stage8: &'a ReverificationReport,
    pub revision_clearance: &'a RevisionClearanceEvidence,
    pub geometry_check: &'a GeometryCheckEvidence,
    pub qualification: &'a QualificationRecord,
    pub shop_records: &'a ShopInventoryRecords,
    pub finding_acceptances: &'a [FindingAcceptance],
    pub approvals: &'a [ReleaseApproval],
    pub autonomy: &'a AutonomyPolicy,
}

/// Setup sheet generated alongside a released program (`docs/06-cam-and-verification.md` Stage 9
/// and `docs/09-safety-and-release.md` "At the machine").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupToolEntry {
    pub tool_number: u32,
    pub record_id: String,
    pub nominal_diameter_mm: f64,
    pub flutes: u32,
    pub gauge_length_mm: f64,
    pub cutting_length_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupSheet {
    pub tenant: TenantId,
    pub job_id: String,
    pub revision: Digest,
    pub manifest_digest: Digest,
    pub program_digest: Digest,
    pub machine_profile_id: String,
    pub machine_profile_version: String,
    pub work_coordinate_code: String,
    pub stock_record_id: String,
    pub fixture_record_ids: Vec<String>,
    pub tools: Vec<SetupToolEntry>,
    pub operation_ids: Vec<String>,
    pub estimated_cycle_time_s: f64,
    pub at_machine_checklist: Vec<String>,
}

/// Auditable evidence bundle tying every check, tolerance floor and approval together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceBundle {
    pub tenant: TenantId,
    pub revision: Digest,
    pub geometry_evidence_digest: Digest,
    pub manifest_digest: Digest,
    pub machine_profile_digest: Digest,
    pub plan_digest: Digest,
    pub stage5_verification_digest: Digest,
    pub program_digest: Digest,
    pub decode_agreement_digest: Digest,
    pub stage8_reverification_digest: Digest,
    pub scope: RecordedScope,
    pub tolerance_floor: ToleranceFloor,
    pub initial_stock_volume: crate::verify::RecordedVolumeBounds,
    pub stage5_final_stock_volume: crate::verify::RecordedVolumeBounds,
    pub stage8_final_stock_volume: crate::verify::RecordedVolumeBounds,
    pub qualification_evidence_digests: [Digest; 4],
    pub accepted_findings: Vec<FindingAcceptance>,
    pub approvals: Vec<ReleaseApproval>,
}

/// Canonical release record hashed to produce `release_digest`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRecord {
    pub tenant: TenantId,
    pub revision: Digest,
    pub manifest_digest: Digest,
    pub program_digest: Digest,
    pub stage5_verification_digest: Digest,
    pub decode_agreement_digest: Digest,
    pub stage8_reverification_digest: Digest,
    pub autonomy_level: AutonomyLevel,
    pub approvers: Vec<ActorId>,
}

/// Released deliverable produced ONLY when all eight release gate conditions pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportBundle {
    pub release_digest: Digest,
    pub release_record: ReleaseRecord,
    pub nc_program: String,
    pub setup_sheet: SetupSheet,
    pub evidence_bundle: EvidenceBundle,
}

/// Evaluates all eight release gate conditions (`docs/09-safety-and-release.md`).
/// Collects every failure if any check fails and withholds all output on error.
pub fn export_release(req: &ReleaseRequest<'_>) -> Result<ExportBundle, ReleaseRefusal> {
    let mut failures = Vec::new();
    let manifest = req.compiled.manifest();
    let manifest_digest = req.compiled.digest();

    // Gate 3: Compiled manifest integrity & tenant ownership
    if &manifest.tenant != req.tenant {
        failures.push(GateFailure::TenantMismatch {
            component: "manifest".into(),
            expected: req.tenant.clone(),
            got: manifest.tenant.clone(),
        });
    }
    if !req.compiled.verify_integrity() {
        failures.push(GateFailure::ManifestIntegrityFailed);
    }

    // Gate 1: Revision has no open blocking requirement, open question or conflict
    if &req.revision_clearance.tenant != req.tenant {
        failures.push(GateFailure::TenantMismatch {
            component: "revision_clearance".into(),
            expected: req.tenant.clone(),
            got: req.revision_clearance.tenant.clone(),
        });
    }
    if req.revision_clearance.revision != manifest.revision {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "revision_clearance.revision".into(),
            expected: manifest.revision.clone(),
            got: req.revision_clearance.revision.clone(),
        });
    }
    if req.revision_clearance.open_blocking_requirements > 0
        || req.revision_clearance.open_questions > 0
        || req.revision_clearance.conflicting_requirements > 0
    {
        failures.push(GateFailure::RevisionNotClear {
            detail: format!(
                "open_blocking_requirements={}, open_questions={}, conflicting_requirements={}",
                req.revision_clearance.open_blocking_requirements,
                req.revision_clearance.open_questions,
                req.revision_clearance.conflicting_requirements
            ),
        });
    }

    // Gate 2: Geometry checks passed for this exact revision
    if &req.geometry_check.tenant != req.tenant {
        failures.push(GateFailure::TenantMismatch {
            component: "geometry_check".into(),
            expected: req.tenant.clone(),
            got: req.geometry_check.tenant.clone(),
        });
    }
    if req.geometry_check.revision != manifest.revision {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "geometry_check.revision".into(),
            expected: manifest.revision.clone(),
            got: req.geometry_check.revision.clone(),
        });
    }
    if !req.geometry_check.passed {
        failures.push(GateFailure::GeometryNotPassed {
            detail: format!(
                "geometry inspection evidence {} did not pass",
                req.geometry_check.evidence_digest
            ),
        });
    }

    // Plan binding check
    if &req.plan.manifest_digest != manifest_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "plan.manifest_digest".into(),
            expected: manifest_digest.clone(),
            got: req.plan.manifest_digest.clone(),
        });
    }

    // Gate 4: Stage 5 simulation and verification (no unaccepted finding, no uncertain result)
    if &req.stage5.manifest_digest != manifest_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "stage5.manifest_digest".into(),
            expected: manifest_digest.clone(),
            got: req.stage5.manifest_digest.clone(),
        });
    }
    if req.stage5.plan_digest != req.plan.plan_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "stage5.plan_digest".into(),
            expected: req.plan.plan_digest.clone(),
            got: req.stage5.plan_digest.clone(),
        });
    }
    if !req.stage5.simulation_completed {
        failures.push(GateFailure::SimulationIncomplete {
            stage: "stage5".into(),
        });
    }

    // Validate finding acceptances and index valid ones by finding_id
    let all_findings: Vec<&CamFinding> = req
        .stage5
        .findings
        .iter()
        .chain(req.stage8.findings.iter())
        .collect();
    let known_findings: BTreeMap<&Digest, &CamFinding> =
        all_findings.iter().map(|f| (&f.id, *f)).collect();
    let mut valid_acceptances: BTreeMap<Digest, FindingAcceptance> = BTreeMap::new();

    for acc in req.finding_acceptances {
        if &acc.tenant != req.tenant {
            failures.push(GateFailure::TenantMismatch {
                component: "finding_acceptance".into(),
                expected: req.tenant.clone(),
                got: acc.tenant.clone(),
            });
            continue;
        }
        if &acc.manifest_digest != manifest_digest {
            failures.push(GateFailure::StaleOrMismatchedHash {
                component: "finding_acceptance.manifest_digest".into(),
                expected: manifest_digest.clone(),
                got: acc.manifest_digest.clone(),
            });
            continue;
        }
        if acc.reason.trim().is_empty() || acc.accepted_at_utc.trim().is_empty() {
            failures.push(GateFailure::InvalidFindingAcceptance {
                finding_id: acc.finding_id.clone(),
                detail: "finding acceptance requires a non-empty reason and timestamp".into(),
            });
            continue;
        }
        let Some(target_finding) = known_findings.get(&acc.finding_id) else {
            failures.push(GateFailure::InvalidFindingAcceptance {
                finding_id: acc.finding_id.clone(),
                detail: "finding acceptance references an unknown finding_id".into(),
            });
            continue;
        };
        if target_finding.severity == FindingSeverity::Uncertain {
            failures.push(GateFailure::InvalidFindingAcceptance {
                finding_id: acc.finding_id.clone(),
                detail:
                    "uncertain (Evidence::Possible) findings cannot be overridden by acceptance"
                        .into(),
            });
            continue;
        }
        valid_acceptances.insert(acc.finding_id.clone(), acc.clone());
    }

    for finding in &all_findings {
        match finding.severity {
            FindingSeverity::Uncertain => {
                failures.push(GateFailure::UncertainFindingCannotBeReleased {
                    finding_id: finding.id.clone(),
                    detail: finding.detail.clone(),
                });
            }
            FindingSeverity::Blocking => {
                if !valid_acceptances.contains_key(&finding.id) {
                    failures.push(GateFailure::UnacceptedFinding {
                        finding_id: finding.id.clone(),
                        detail: finding.detail.clone(),
                    });
                }
            }
        }
    }

    // Gate 5: Posted program integrity, independent decode match, and Stage 8 re-verification
    let actual_program_digest = Digest::of(req.posted.text.as_bytes());
    if req.posted.program_digest != actual_program_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "posted.program_digest".into(),
            expected: actual_program_digest,
            got: req.posted.program_digest.clone(),
        });
    }
    if &req.posted.manifest_digest != manifest_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "posted.manifest_digest".into(),
            expected: manifest_digest.clone(),
            got: req.posted.manifest_digest.clone(),
        });
    }
    if req.posted.plan_digest != req.plan.plan_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "posted.plan_digest".into(),
            expected: req.plan.plan_digest.clone(),
            got: req.posted.plan_digest.clone(),
        });
    }
    if req.posted.dialect_id != manifest.dialect.dialect_id
        || req.posted.post_version != manifest.dialect.post_version
    {
        failures.push(GateFailure::UnqualifiedMachineOrPost {
            detail: "posted program dialect_id or post_version does not match manifest".into(),
        });
    }

    if &req.decode_agreement.manifest_digest != manifest_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "decode_agreement.manifest_digest".into(),
            expected: manifest_digest.clone(),
            got: req.decode_agreement.manifest_digest.clone(),
        });
    }
    if req.decode_agreement.plan_digest != req.plan.plan_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "decode_agreement.plan_digest".into(),
            expected: req.plan.plan_digest.clone(),
            got: req.decode_agreement.plan_digest.clone(),
        });
    }
    if req.decode_agreement.program_digest != req.posted.program_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "decode_agreement.program_digest".into(),
            expected: req.posted.program_digest.clone(),
            got: req.decode_agreement.program_digest.clone(),
        });
    }
    if !req.decode_agreement.matched {
        failures.push(GateFailure::DecodeMismatch {
            detail: req.decode_agreement.mismatches.join("; "),
        });
    }

    if &req.stage8.manifest_digest != manifest_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "stage8.manifest_digest".into(),
            expected: manifest_digest.clone(),
            got: req.stage8.manifest_digest.clone(),
        });
    }
    if req.stage8.program_digest != req.posted.program_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "stage8.program_digest".into(),
            expected: req.posted.program_digest.clone(),
            got: req.stage8.program_digest.clone(),
        });
    }
    if req.stage8.stage5_verification_digest != req.stage5.verification_digest {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "stage8.stage5_verification_digest".into(),
            expected: req.stage5.verification_digest.clone(),
            got: req.stage8.stage5_verification_digest.clone(),
        });
    }
    if !req.stage8.simulation_completed {
        failures.push(GateFailure::SimulationIncomplete {
            stage: "stage8".into(),
        });
    }
    if !req.stage8.agreed_with_stage5 {
        failures.push(GateFailure::ReverificationDisagreed {
            detail: req.stage8.disagreements.join("; "),
        });
    }

    // Gate 6: Machine profile version and post version are qualified across all 4 steps
    if &req.qualification.tenant != req.tenant {
        failures.push(GateFailure::TenantMismatch {
            component: "qualification".into(),
            expected: req.tenant.clone(),
            got: req.qualification.tenant.clone(),
        });
    }
    if req.qualification.machine_profile_id != manifest.machine_profile_id
        || req.qualification.machine_profile_version != manifest.machine_profile_version
    {
        failures.push(GateFailure::UnqualifiedMachineOrPost {
            detail: format!(
                "qualification covers {}@{} instead of manifest {}@{}",
                req.qualification.machine_profile_id,
                req.qualification.machine_profile_version,
                manifest.machine_profile_id,
                manifest.machine_profile_version
            ),
        });
    }
    if &req.qualification.machine_profile_digest != req.compiled.machine_profile_digest() {
        failures.push(GateFailure::StaleOrMismatchedHash {
            component: "qualification.machine_profile_digest".into(),
            expected: req.compiled.machine_profile_digest().clone(),
            got: req.qualification.machine_profile_digest.clone(),
        });
    }
    if req.qualification.dialect_id != manifest.dialect.dialect_id
        || req.qualification.post_version != manifest.dialect.post_version
    {
        failures.push(GateFailure::UnqualifiedMachineOrPost {
            detail: format!(
                "qualification covers post {}@{} instead of manifest {}@{}",
                req.qualification.dialect_id,
                req.qualification.post_version,
                manifest.dialect.dialect_id,
                manifest.dialect.post_version
            ),
        });
    }
    let qual_digests = match req.qualification.check_order_and_completeness() {
        Err(msg) => {
            failures.push(GateFailure::UnqualifiedMachineOrPost {
                detail: msg.to_owned(),
            });
            None
        }
        Ok(false) => {
            failures.push(GateFailure::UnqualifiedMachineOrPost {
                detail: "all four ordered qualification steps (decoder suite, air dry run, soft test cut, measured inspection) must be completed".into(),
            });
            None
        }
        Ok(true) => match (
            &req.qualification.decoder_suite_evidence,
            &req.qualification.air_cut_dry_run_evidence,
            &req.qualification.soft_material_test_cut_evidence,
            &req.qualification.test_part_inspection_evidence,
        ) {
            (Some(s1), Some(s2), Some(s3), Some(s4)) => {
                Some([s1.clone(), s2.clone(), s3.clone(), s4.clone()])
            }
            _ => None,
        },
    };

    // Gate 7: Tool, stock and fixture records exist in shop inventory
    if &req.shop_records.tenant != req.tenant {
        failures.push(GateFailure::TenantMismatch {
            component: "shop_records".into(),
            expected: req.tenant.clone(),
            got: req.shop_records.tenant.clone(),
        });
    }
    if !req
        .shop_records
        .stock_records
        .contains_key(&manifest.stock.record_id)
    {
        failures.push(GateFailure::MissingShopRecord {
            kind: "stock".into(),
            record_id: manifest.stock.record_id.clone(),
        });
    }
    for tool in &manifest.tools {
        if !req.shop_records.tool_records.contains_key(&tool.record_id) {
            failures.push(GateFailure::MissingShopRecord {
                kind: "tool".into(),
                record_id: tool.record_id.clone(),
            });
        }
    }
    for fixture in &manifest.fixtures {
        if !req
            .shop_records
            .fixture_records
            .contains_key(&fixture.record_id)
        {
            failures.push(GateFailure::MissingShopRecord {
                kind: "fixture".into(),
                record_id: fixture.record_id.clone(),
            });
        }
    }

    // Gate 8: Required approvals and autonomy level rules
    let mut valid_approvals = Vec::new();
    for app in req.approvals {
        if &app.tenant != req.tenant {
            failures.push(GateFailure::TenantMismatch {
                component: "release_approval".into(),
                expected: req.tenant.clone(),
                got: app.tenant.clone(),
            });
            continue;
        }
        if &app.manifest_digest != manifest_digest {
            failures.push(GateFailure::StaleOrMismatchedHash {
                component: "release_approval.manifest_digest".into(),
                expected: manifest_digest.clone(),
                got: app.manifest_digest.clone(),
            });
            continue;
        }
        if app.program_digest != req.posted.program_digest {
            failures.push(GateFailure::StaleOrMismatchedHash {
                component: "release_approval.program_digest".into(),
                expected: req.posted.program_digest.clone(),
                got: app.program_digest.clone(),
            });
            continue;
        }
        if app.approved_at_utc.trim().is_empty() {
            failures.push(GateFailure::MissingApproval {
                detail: "release approval is missing approved_at_utc".into(),
            });
            continue;
        }
        valid_approvals.push(app.clone());
    }

    match req.autonomy.level {
        AutonomyLevel::A0 => {
            failures.push(GateFailure::AutonomyDraftOnly);
        }
        AutonomyLevel::A1 => {
            if valid_approvals.is_empty() {
                failures.push(GateFailure::MissingApproval {
                    detail: "autonomy level A1 requires a named person's release approval for this exact manifest and program digest".into(),
                });
            }
        }
        AutonomyLevel::A2 => {
            if valid_approvals.is_empty() {
                match &req.autonomy.proven_repeat_run {
                    Some(proven)
                        if &proven.tenant == req.tenant
                            && &proven.manifest_digest == manifest_digest
                            && proven.program_digest == req.posted.program_digest => {}
                    _ => {
                        failures.push(GateFailure::MissingApproval {
                            detail: "autonomy level A2 requires either a named person's approval or a proven repeat-run record matching this exact manifest and program digest".into(),
                        });
                    }
                }
            }
        }
        AutonomyLevel::A3 => {
            if valid_approvals.is_empty() {
                let clean_of_findings = all_findings.is_empty();
                let grant_ok = match (&req.autonomy.job_class, &req.autonomy.class_grant) {
                    (Some(cls), Some(grant)) => {
                        !cls.trim().is_empty()
                            && &grant.tenant == req.tenant
                            && &grant.job_class == cls
                    }
                    _ => false,
                };
                if !clean_of_findings || !grant_ok {
                    failures.push(GateFailure::MissingApproval {
                        detail: "autonomy level A3 without human approval requires a matching job-class grant and zero verification findings".into(),
                    });
                }
            }
        }
    }

    let Some(qualification_evidence_digests) = qual_digests.filter(|_| failures.is_empty()) else {
        return Err(ReleaseRefusal { failures });
    };

    let approvers: Vec<ActorId> = valid_approvals
        .iter()
        .map(|a| a.approver.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let release_record = ReleaseRecord {
        tenant: req.tenant.clone(),
        revision: manifest.revision.clone(),
        manifest_digest: manifest_digest.clone(),
        program_digest: req.posted.program_digest.clone(),
        stage5_verification_digest: req.stage5.verification_digest.clone(),
        decode_agreement_digest: req.decode_agreement.agreement_digest.clone(),
        stage8_reverification_digest: req.stage8.reverification_digest.clone(),
        autonomy_level: req.autonomy.level,
        approvers,
    };
    let release_digest = canonical::digest(&release_record).map_err(|_| ReleaseRefusal {
        failures: vec![GateFailure::ManifestIntegrityFailed],
    })?;

    let mut tools: Vec<SetupToolEntry> = manifest
        .tools
        .iter()
        .filter_map(|t| {
            let compiled_tool = req.compiled.tool_by_id(&t.record_id)?;
            Some(SetupToolEntry {
                tool_number: t.tool_number,
                record_id: t.record_id.clone(),
                nominal_diameter_mm: t.nominal_diameter_mm,
                flutes: t.flutes,
                gauge_length_mm: t.gauge_length_mm,
                cutting_length_mm: compiled_tool.assembly.cutting_length_mm(),
            })
        })
        .collect();
    tools.sort_by_key(|t| t.tool_number);

    let setup_sheet = SetupSheet {
        tenant: req.tenant.clone(),
        job_id: manifest.job_id.clone(),
        revision: manifest.revision.clone(),
        manifest_digest: manifest_digest.clone(),
        program_digest: req.posted.program_digest.clone(),
        machine_profile_id: manifest.machine_profile_id.clone(),
        machine_profile_version: manifest.machine_profile_version.clone(),
        work_coordinate_code: manifest.dialect.work_coordinate_code.clone(),
        stock_record_id: manifest.stock.record_id.clone(),
        fixture_record_ids: manifest
            .fixtures
            .iter()
            .map(|f| f.record_id.clone())
            .collect(),
        tools,
        operation_ids: manifest.operations.iter().map(|o| o.id.clone()).collect(),
        estimated_cycle_time_s: req.plan.estimated_cycle_time_s,
        at_machine_checklist: vec![
            "Measure every tool length and diameter and compare against the setup sheet.".into(),
            format!(
                "Probe or confirm active work offset {}.",
                manifest.dialect.work_coordinate_code
            ),
            "Confirm physical stock blank dimensions and fixture clamping positions.".into(),
            "Supervise first article run at reduced feed override where practical.".into(),
            "Inspect first finished part before running subsequent parts.".into(),
        ],
    };

    let accepted_findings: Vec<FindingAcceptance> = valid_acceptances.into_values().collect();
    let evidence_bundle = EvidenceBundle {
        tenant: req.tenant.clone(),
        revision: manifest.revision.clone(),
        geometry_evidence_digest: req.geometry_check.evidence_digest.clone(),
        manifest_digest: manifest_digest.clone(),
        machine_profile_digest: req.compiled.machine_profile_digest().clone(),
        plan_digest: req.plan.plan_digest.clone(),
        stage5_verification_digest: req.stage5.verification_digest.clone(),
        program_digest: req.posted.program_digest.clone(),
        decode_agreement_digest: req.decode_agreement.agreement_digest.clone(),
        stage8_reverification_digest: req.stage8.reverification_digest.clone(),
        scope: req.stage5.scope,
        tolerance_floor: req.stage5.tolerance_floor,
        initial_stock_volume: req.stage5.initial_stock_volume,
        stage5_final_stock_volume: req.stage5.final_stock_volume,
        stage8_final_stock_volume: req.stage8.final_stock_volume,
        qualification_evidence_digests,
        accepted_findings,
        approvals: valid_approvals,
    };

    Ok(ExportBundle {
        release_digest,
        release_record,
        nc_program: req.posted.text.clone(),
        setup_sheet,
        evidence_bundle,
    })
}

/// All artifacts produced by running Stages 1 through 8 on a [`JobManifest`],
/// ready to be submitted to Stage 9 [`export_release`].
#[derive(Debug, Clone)]
pub struct PipelineArtifacts {
    pub compiled: CompiledManifest,
    pub plan: PlannedJob,
    pub stage5: VerificationBundle,
    pub posted: PostedProgram,
    pub decoded: DecodedProgram,
    pub decode_agreement: DecodeAgreementReport,
    pub stage8: ReverificationReport,
}

#[derive(Debug, Error)]
pub enum PipelineError {
    #[error(transparent)]
    Compile(#[from] CompileError),
    #[error(transparent)]
    Plan(#[from] PlanError),
    #[error(transparent)]
    Verify(#[from] VerifyError),
    #[error(transparent)]
    Post(#[from] PostError),
    #[error(transparent)]
    Decode(#[from] DecodeError),
}

/// Runs Stages 1 through 8 deterministically on `manifest`.
pub fn execute_cam_stages(manifest: &JobManifest) -> Result<PipelineArtifacts, PipelineError> {
    let compiled = manifest.compile()?;
    let plan = plan_job(&compiled)?;
    let stage5 = verify_plan(&compiled, &plan)?;
    let posted = post_program(&compiled, &plan)?;
    let decoded = decode_program(&compiled, &posted.text)?;
    let decode_agreement = compare_decoded_to_plan(&compiled, &plan, &decoded)?;
    let stage8 = reverify_decoded(&compiled, &plan, &decoded, &stage5)?;
    Ok(PipelineArtifacts {
        compiled,
        plan,
        stage5,
        posted,
        decoded,
        decode_agreement,
        stage8,
    })
}
