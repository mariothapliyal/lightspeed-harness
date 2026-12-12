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

/// The eight release gate conditions, in order, with their titles from
/// `docs/09-safety-and-release.md`. Condition `n` is at index `n - 1`.
pub const CONDITIONS: [&str; 8] = [
    "The revision has no open blocking requirement or question",
    "Geometry checks passed",
    "The job manifest compiled with no missing values",
    "Simulation and verification passed with no unaccepted finding and no uncertain result",
    "The posted program decoded and matched the plan",
    "The machine profile version and post version are qualified",
    "Tool, stock and fixture records exist for what the manifest names",
    "Required approvals are recorded",
];

/// Structured failure reasons reported when the release gate refuses export.
///
/// Every failure belongs to one of the eight conditions: [`Self::condition`].
/// The kinds pushed for more than one condition carry it as a field, set
/// where the gate pushes them, so nothing has to read detail text to place it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "gate", rename_all = "snake_case")]
pub enum GateFailure {
    TenantMismatch {
        condition: u8,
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
        condition: u8,
        component: String,
        expected: Digest,
        got: Digest,
    },
    /// Stage 5 (condition 4) or stage 8 (condition 5) did not complete.
    SimulationIncomplete {
        condition: u8,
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
    /// The posted program's dialect or post version is not the manifest's.
    PostedDialectMismatch {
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
    /// The release record, which the approvals sign, could not be hashed.
    ReleaseRecordDigestFailed,
}

impl GateFailure {
    /// The condition, 1 to 8, this failure belongs to.
    pub fn condition(&self) -> u8 {
        match self {
            Self::TenantMismatch { condition, .. }
            | Self::StaleOrMismatchedHash { condition, .. }
            | Self::SimulationIncomplete { condition, .. } => *condition,
            Self::RevisionNotClear { .. } => 1,
            Self::GeometryNotPassed { .. } => 2,
            Self::ManifestIntegrityFailed => 3,
            Self::UncertainFindingCannotBeReleased { .. }
            | Self::UnacceptedFinding { .. }
            | Self::InvalidFindingAcceptance { .. } => 4,
            Self::DecodeMismatch { .. }
            | Self::ReverificationDisagreed { .. }
            | Self::PostedDialectMismatch { .. } => 5,
            Self::UnqualifiedMachineOrPost { .. } => 6,
            Self::MissingShopRecord { .. } => 7,
            Self::AutonomyDraftOnly
            | Self::MissingApproval { .. }
            | Self::ReleaseRecordDigestFailed => 8,
        }
    }

    /// The kind's word, as it is serialized.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::TenantMismatch { .. } => "tenant_mismatch",
            Self::RevisionNotClear { .. } => "revision_not_clear",
            Self::GeometryNotPassed { .. } => "geometry_not_passed",
            Self::ManifestIntegrityFailed => "manifest_integrity_failed",
            Self::StaleOrMismatchedHash { .. } => "stale_or_mismatched_hash",
            Self::SimulationIncomplete { .. } => "simulation_incomplete",
            Self::UncertainFindingCannotBeReleased { .. } => "uncertain_finding_cannot_be_released",
            Self::UnacceptedFinding { .. } => "unaccepted_finding",
            Self::InvalidFindingAcceptance { .. } => "invalid_finding_acceptance",
            Self::DecodeMismatch { .. } => "decode_mismatch",
            Self::ReverificationDisagreed { .. } => "reverification_disagreed",
            Self::PostedDialectMismatch { .. } => "posted_dialect_mismatch",
            Self::UnqualifiedMachineOrPost { .. } => "unqualified_machine_or_post",
            Self::MissingShopRecord { .. } => "missing_shop_record",
            Self::AutonomyDraftOnly => "autonomy_draft_only",
            Self::MissingApproval { .. } => "missing_approval",
            Self::ReleaseRecordDigestFailed => "release_record_digest_failed",
        }
    }

    /// The failure in plain words, as the hub says it: one or more
    /// sentences, ending with a full stop.
    pub fn text(&self) -> String {
        let text = self.words();
        let text = text.trim_end();
        if text.ends_with('.') {
            text.to_owned()
        } else {
            format!("{text}.")
        }
    }

    fn words(&self) -> String {
        match self {
            Self::TenantMismatch {
                component,
                expected,
                got,
                ..
            } => format!("The {component} evidence is for tenant {got}, not {expected}."),
            Self::RevisionNotClear { detail } => {
                format!("The revision is not clear of open items: {detail}.")
            }
            Self::GeometryNotPassed { detail } => format!("Geometry check: {detail}."),
            Self::ManifestIntegrityFailed => {
                "The stored manifest does not compile to the bytes it was stored as.".to_owned()
            }
            Self::StaleOrMismatchedHash {
                component,
                expected,
                got,
                ..
            } => format!("{component} is {got}, and the gate expected {expected}."),
            Self::SimulationIncomplete { stage, .. } => {
                format!("The {stage} simulation did not complete.")
            }
            Self::UncertainFindingCannotBeReleased { finding_id, detail } => format!(
                "Finding {finding_id} is uncertain, and an uncertain finding blocks release: {detail}"
            ),
            Self::UnacceptedFinding { finding_id, detail } => format!(
                "Finding {finding_id} is blocking and no named person has accepted it: {detail}"
            ),
            Self::InvalidFindingAcceptance { finding_id, detail } => {
                format!("The acceptance of finding {finding_id} does not count: {detail}.")
            }
            Self::DecodeMismatch { detail } => {
                format!("The decoded program does not match the plan: {detail}.")
            }
            Self::ReverificationDisagreed { detail } => {
                format!("Re-verification of the decoded program disagrees with stage 5: {detail}.")
            }
            Self::PostedDialectMismatch { detail } => format!("The posted program: {detail}."),
            Self::UnqualifiedMachineOrPost { detail } => {
                format!("The machine and post are not qualified: {detail}.")
            }
            Self::MissingShopRecord { kind, record_id } => {
                format!("No {kind} record {record_id} counts in the shop.")
            }
            Self::AutonomyDraftOnly => {
                "Autonomy level A0 only drafts; a person does the work, so nothing is released."
                    .to_owned()
            }
            Self::MissingApproval { detail } => format!("No approval counts: {detail}."),
            Self::ReleaseRecordDigestFailed => {
                "The release record could not be hashed, so nothing can sign it.".to_owned()
            }
        }
    }
}
