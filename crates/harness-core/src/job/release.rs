//! The release gate's evidence inputs and failure kinds.
//!
//! They use only core types, so the hub can build them from its own records.
//! `harness-cam`'s `gate` module re-exports them under the same names. See
//! `docs/21-jobs-and-setup-sheets.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::{ActorId, Digest, TenantId};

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
