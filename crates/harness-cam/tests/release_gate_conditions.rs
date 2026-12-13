//! Every place the release gate pushes a failure says which of the eight
//! conditions it belongs to (`docs/21-jobs-and-setup-sheets.md`, the answer
//! condition by condition). One test per push site in `gate.rs`: each breaks
//! one input of a request that passes, and checks that the failure it names
//! carries its condition number.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::OnceLock;

use harness_cam::{
    execute_cam_stages, export_release, AutonomyLevel, AutonomyPolicy, CamFinding,
    CompiledManifest, DecodeAgreementReport, FindingAcceptance, FindingCode, FindingSeverity,
    GateFailure, GeometryCheckEvidence, PlannedJob, PostedProgram, QualificationRecord,
    ReleaseApproval, ReleaseRequest, ReverificationReport, RevisionClearanceEvidence,
    ShopInventoryRecords, VerificationBundle, VerificationStage,
};
use harness_core::ids::TenantId;
use harness_core::job::release::CONDITIONS;

use common::{actor, digest_tag, matching_gate_records, sample_facing_manifest, tenant};

/// Every input of one release request, owned, so a test can break one.
#[derive(Clone)]
struct Inputs {
    tenant: TenantId,
    compiled: CompiledManifest,
    plan: PlannedJob,
    stage5: VerificationBundle,
    posted: PostedProgram,
    agreement: DecodeAgreementReport,
    stage8: ReverificationReport,
    clearance: RevisionClearanceEvidence,
    geometry: GeometryCheckEvidence,
    qualification: QualificationRecord,
    shop: ShopInventoryRecords,
    acceptances: Vec<FindingAcceptance>,
    approvals: Vec<ReleaseApproval>,
    autonomy: AutonomyPolicy,
}

impl Inputs {
    /// The request that passes, made once: the stages run in a debug build.
    fn passing() -> Self {
        static PASSING: OnceLock<Inputs> = OnceLock::new();
        PASSING.get_or_init(Self::make).clone()
    }

    fn make() -> Self {
        let manifest = sample_facing_manifest();
        let artifacts = execute_cam_stages(&manifest).unwrap();
        let (clearance, geometry, qualification, shop, approvals, autonomy) =
            matching_gate_records(&artifacts.compiled, &artifacts.posted);
        let inputs = Self {
            tenant: manifest.tenant.clone(),
            compiled: artifacts.compiled,
            plan: artifacts.plan,
            stage5: artifacts.stage5,
            posted: artifacts.posted,
            agreement: artifacts.decode_agreement,
            stage8: artifacts.stage8,
            clearance,
            geometry,
            qualification,
            shop,
            acceptances: Vec::new(),
            approvals,
            autonomy,
        };
        assert!(inputs.failures().is_empty(), "the base request passes");
        inputs
    }

    fn failures(&self) -> Vec<GateFailure> {
        let request = ReleaseRequest {
            tenant: &self.tenant,
            compiled: &self.compiled,
            plan: &self.plan,
            stage5: &self.stage5,
            posted: &self.posted,
            decode_agreement: &self.agreement,
            stage8: &self.stage8,
            revision_clearance: &self.clearance,
            geometry_check: &self.geometry,
            qualification: &self.qualification,
            shop_records: &self.shop,
            finding_acceptances: &self.acceptances,
            approvals: &self.approvals,
            autonomy: &self.autonomy,
        };
        match export_release(&request) {
            Ok(_) => Vec::new(),
            Err(refusal) => refusal.failures,
        }
    }

    /// A finding of `severity` in stage 5, as the plan's verification gives it.
    fn add_stage5_finding(&mut self, severity: FindingSeverity) -> CamFinding {
        let finding = CamFinding {
            id: digest_tag(format!("finding {severity:?}").as_bytes()),
            stage: VerificationStage::Stage5Plan,
            severity,
            code: FindingCode::TargetLeftover,
            operation_id: Some("face-top".into()),
            move_index: Some(3),
            detail: "0.4 mm left above the target".into(),
        };
        self.stage5.findings.push(finding.clone());
        finding
    }

    fn accept(&self, finding: &CamFinding) -> FindingAcceptance {
        FindingAcceptance {
            tenant: self.tenant.clone(),
            manifest_digest: self.compiled.digest().clone(),
            finding_id: finding.id.clone(),
            accepted_by: actor("mario"),
            reason: "finished by the next operation".into(),
            accepted_at_utc: "2026-12-12T01:00:00.000Z".into(),
        }
    }
}

/// Breaks the passing request with `change`, then finds the one failure
/// `pick` names and returns its condition.
fn condition_of(change: impl FnOnce(&mut Inputs), pick: impl Fn(&GateFailure) -> bool) -> u8 {
    let mut inputs = Inputs::passing();
    change(&mut inputs);
    let failures = inputs.failures();
    let picked: Vec<&GateFailure> = failures.iter().filter(|f| pick(f)).collect();
    assert_eq!(picked.len(), 1, "one failure picked from {failures:#?}");
    picked[0].condition()
}

fn stale(component: &'static str) -> impl Fn(&GateFailure) -> bool {
    move |f| matches!(f, GateFailure::StaleOrMismatchedHash { component: c, .. } if c == component)
}

fn tenant_of(component: &'static str) -> impl Fn(&GateFailure) -> bool {
    move |f| matches!(f, GateFailure::TenantMismatch { component: c, .. } if c == component)
}

/// One break of the passing request.
type Change = fn(&mut Inputs);

fn other() -> TenantId {
    tenant("other-shop")
}

// Condition 3: the manifest.

#[test]
fn a_manifest_of_another_tenant_is_condition_3() {
    // Every evidence record moves to the other tenant with the request, so
    // only the manifest's own tenant differs.
    let condition = condition_of(
        |i| {
            i.tenant = other();
            i.clearance.tenant = other();
            i.geometry.tenant = other();
            i.qualification.tenant = other();
            i.shop.tenant = other();
            for approval in &mut i.approvals {
                approval.tenant = other();
            }
        },
        tenant_of("manifest"),
    );
    assert_eq!(condition, 3);
}

#[test]
fn a_manifest_that_fails_its_integrity_check_is_condition_3() {
    // A `CompiledManifest` cannot be built with bytes that differ from its
    // manifest, so this push site is not driven; its condition is fixed.
    assert_eq!(GateFailure::ManifestIntegrityFailed.condition(), 3);
}

// Condition 1: the revision.

#[test]
fn revision_clearance_of_another_tenant_is_condition_1() {
    let condition = condition_of(
        |i| i.clearance.tenant = other(),
        tenant_of("revision_clearance"),
    );
    assert_eq!(condition, 1);
}

#[test]
fn revision_clearance_of_another_revision_is_condition_1() {
    let condition = condition_of(
        |i| i.clearance.revision = digest_tag(b"older revision"),
        stale("revision_clearance.revision"),
    );
    assert_eq!(condition, 1);
}

#[test]
fn an_open_requirement_question_or_conflict_is_condition_1() {
    let changes: [fn(&mut Inputs); 3] = [
        |i: &mut Inputs| i.clearance.open_blocking_requirements = 1,
        |i: &mut Inputs| i.clearance.open_questions = 2,
        |i: &mut Inputs| i.clearance.conflicting_requirements = 1,
    ];
    for change in changes {
        let condition = condition_of(change, |f| {
            matches!(f, GateFailure::RevisionNotClear { .. })
        });
        assert_eq!(condition, 1);
    }
}

// Condition 2: geometry.

#[test]
fn geometry_evidence_of_another_tenant_is_condition_2() {
    let condition = condition_of(|i| i.geometry.tenant = other(), tenant_of("geometry_check"));
    assert_eq!(condition, 2);
}

#[test]
fn geometry_evidence_of_another_revision_is_condition_2() {
    let condition = condition_of(
        |i| i.geometry.revision = digest_tag(b"older revision"),
        stale("geometry_check.revision"),
    );
    assert_eq!(condition, 2);
}

#[test]
fn geometry_that_did_not_pass_is_condition_2() {
    let condition = condition_of(
        |i| i.geometry.passed = false,
        |f| matches!(f, GateFailure::GeometryNotPassed { .. }),
    );
    assert_eq!(condition, 2);
}

// Condition 4: simulation and verification.

#[test]
fn a_plan_of_another_manifest_is_condition_4() {
    let condition = condition_of(
        |i| i.plan.manifest_digest = digest_tag(b"another manifest"),
        stale("plan.manifest_digest"),
    );
    assert_eq!(condition, 4);
}

#[test]
fn a_stage5_report_of_another_manifest_is_condition_4() {
    let condition = condition_of(
        |i| i.stage5.manifest_digest = digest_tag(b"another manifest"),
        stale("stage5.manifest_digest"),
    );
    assert_eq!(condition, 4);
}

#[test]
fn a_stage5_report_of_another_plan_is_condition_4() {
    let condition = condition_of(
        |i| i.stage5.plan_digest = digest_tag(b"another plan"),
        stale("stage5.plan_digest"),
    );
    assert_eq!(condition, 4);
}

#[test]
fn a_stage5_simulation_that_did_not_complete_is_condition_4() {
    let condition = condition_of(
        |i| i.stage5.simulation_completed = false,
        |f| matches!(f, GateFailure::SimulationIncomplete { stage, .. } if stage == "stage5"),
    );
    assert_eq!(condition, 4);
}

#[test]
fn an_acceptance_of_another_tenant_is_condition_4() {
    let condition = condition_of(
        |i| {
            let finding = i.add_stage5_finding(FindingSeverity::Blocking);
            let mut acceptance = i.accept(&finding);
            acceptance.tenant = other();
            i.acceptances.push(acceptance);
        },
        tenant_of("finding_acceptance"),
    );
    assert_eq!(condition, 4);
}

#[test]
fn an_acceptance_of_another_manifest_is_condition_4() {
    let condition = condition_of(
        |i| {
            let finding = i.add_stage5_finding(FindingSeverity::Blocking);
            let mut acceptance = i.accept(&finding);
            acceptance.manifest_digest = digest_tag(b"another manifest");
            i.acceptances.push(acceptance);
        },
        stale("finding_acceptance.manifest_digest"),
    );
    assert_eq!(condition, 4);
}

#[test]
fn an_acceptance_with_no_reason_is_condition_4() {
    let condition = condition_of(
        |i| {
            let finding = i.add_stage5_finding(FindingSeverity::Blocking);
            let mut acceptance = i.accept(&finding);
            acceptance.reason = "  ".into();
            i.acceptances.push(acceptance);
        },
        |f| matches!(f, GateFailure::InvalidFindingAcceptance { detail, .. } if detail.contains("non-empty reason")),
    );
    assert_eq!(condition, 4);
}

#[test]
fn an_acceptance_of_an_unknown_finding_is_condition_4() {
    let condition = condition_of(
        |i| {
            let mut acceptance = i.accept(&CamFinding {
                id: digest_tag(b"no such finding"),
                stage: VerificationStage::Stage5Plan,
                severity: FindingSeverity::Blocking,
                code: FindingCode::TargetLeftover,
                operation_id: None,
                move_index: None,
                detail: String::new(),
            });
            acceptance.reason = "accepted".into();
            i.acceptances.push(acceptance);
        },
        |f| matches!(f, GateFailure::InvalidFindingAcceptance { detail, .. } if detail.contains("unknown finding_id")),
    );
    assert_eq!(condition, 4);
}

#[test]
fn an_acceptance_of_an_uncertain_finding_is_condition_4() {
    let condition = condition_of(
        |i| {
            let finding = i.add_stage5_finding(FindingSeverity::Uncertain);
            let acceptance = i.accept(&finding);
            i.acceptances.push(acceptance);
        },
        |f| matches!(f, GateFailure::InvalidFindingAcceptance { detail, .. } if detail.contains("uncertain")),
    );
    assert_eq!(condition, 4);
}

#[test]
fn an_uncertain_finding_is_condition_4() {
    let condition = condition_of(
        |i| {
            i.add_stage5_finding(FindingSeverity::Uncertain);
        },
        |f| matches!(f, GateFailure::UncertainFindingCannotBeReleased { .. }),
    );
    assert_eq!(condition, 4);
}

#[test]
fn a_blocking_finding_nobody_accepted_is_condition_4() {
    let condition = condition_of(
        |i| {
            i.add_stage5_finding(FindingSeverity::Blocking);
        },
        |f| matches!(f, GateFailure::UnacceptedFinding { .. }),
    );
    assert_eq!(condition, 4);
}

// Condition 5: the posted program, its decode and stage 8.

#[test]
fn program_text_that_does_not_hash_to_its_digest_is_condition_5() {
    let condition = condition_of(
        |i| i.posted.text.push_str("\n(injected)\n"),
        stale("posted.program_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_program_posted_from_another_manifest_is_condition_5() {
    let condition = condition_of(
        |i| i.posted.manifest_digest = digest_tag(b"another manifest"),
        stale("posted.manifest_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_program_posted_from_another_plan_is_condition_5() {
    let condition = condition_of(
        |i| i.posted.plan_digest = digest_tag(b"another plan"),
        stale("posted.plan_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_program_posted_for_another_dialect_is_condition_5_not_6() {
    let changes: [fn(&mut Inputs); 2] = [
        |i: &mut Inputs| i.posted.dialect_id = "fanuc".into(),
        |i: &mut Inputs| i.posted.post_version = "0.0.1".into(),
    ];
    for change in changes {
        let condition = condition_of(change, |f| {
            matches!(f, GateFailure::PostedDialectMismatch { .. })
        });
        assert_eq!(condition, 5);
    }
    // The qualification is not blamed for a posting mismatch.
    let mut inputs = Inputs::passing();
    inputs.posted.dialect_id = "fanuc".into();
    assert!(!inputs
        .failures()
        .iter()
        .any(|f| matches!(f, GateFailure::UnqualifiedMachineOrPost { .. })));
}

#[test]
fn an_agreement_report_of_another_manifest_is_condition_5() {
    let condition = condition_of(
        |i| i.agreement.manifest_digest = digest_tag(b"another manifest"),
        stale("decode_agreement.manifest_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn an_agreement_report_of_another_plan_is_condition_5() {
    let condition = condition_of(
        |i| i.agreement.plan_digest = digest_tag(b"another plan"),
        stale("decode_agreement.plan_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn an_agreement_report_of_another_program_is_condition_5() {
    let condition = condition_of(
        |i| i.agreement.program_digest = digest_tag(b"another program"),
        stale("decode_agreement.program_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_decode_that_did_not_match_is_condition_5() {
    let condition = condition_of(
        |i| {
            i.agreement.matched = false;
            i.agreement.mismatches = vec!["move 3 differs".into()];
        },
        |f| matches!(f, GateFailure::DecodeMismatch { .. }),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_stage8_report_of_another_manifest_is_condition_5() {
    let condition = condition_of(
        |i| i.stage8.manifest_digest = digest_tag(b"another manifest"),
        stale("stage8.manifest_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_stage8_report_of_another_program_is_condition_5() {
    let condition = condition_of(
        |i| i.stage8.program_digest = digest_tag(b"another program"),
        stale("stage8.program_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_stage8_report_of_another_stage5_report_is_condition_5() {
    let condition = condition_of(
        |i| i.stage8.stage5_verification_digest = digest_tag(b"another stage 5"),
        stale("stage8.stage5_verification_digest"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_stage8_simulation_that_did_not_complete_is_condition_5() {
    let condition = condition_of(
        |i| i.stage8.simulation_completed = false,
        |f| matches!(f, GateFailure::SimulationIncomplete { stage, .. } if stage == "stage8"),
    );
    assert_eq!(condition, 5);
}

#[test]
fn a_stage8_that_disagrees_with_stage5_is_condition_5() {
    let condition = condition_of(
        |i| {
            i.stage8.agreed_with_stage5 = false;
            i.stage8.disagreements = vec!["volume differs".into()];
        },
        |f| matches!(f, GateFailure::ReverificationDisagreed { .. }),
    );
    assert_eq!(condition, 5);
}

// Condition 6: qualification.

#[test]
fn a_qualification_of_another_tenant_is_condition_6() {
    let condition = condition_of(
        |i| i.qualification.tenant = other(),
        tenant_of("qualification"),
    );
    assert_eq!(condition, 6);
}

#[test]
fn a_qualification_of_another_profile_is_condition_6() {
    let condition = condition_of(
        |i| i.qualification.machine_profile_version = "9".into(),
        |f| matches!(f, GateFailure::UnqualifiedMachineOrPost { detail } if detail.contains("qualification covers") && !detail.contains("post")),
    );
    assert_eq!(condition, 6);
}

#[test]
fn a_qualification_of_another_profile_digest_is_condition_6() {
    let condition = condition_of(
        |i| i.qualification.machine_profile_digest = digest_tag(b"different travel"),
        stale("qualification.machine_profile_digest"),
    );
    assert_eq!(condition, 6);
}

#[test]
fn a_qualification_of_another_post_is_condition_6() {
    let condition = condition_of(
        |i| i.qualification.post_version = "0.0.1".into(),
        |f| matches!(f, GateFailure::UnqualifiedMachineOrPost { detail } if detail.contains("qualification covers post")),
    );
    assert_eq!(condition, 6);
}

#[test]
fn qualification_steps_out_of_order_are_condition_6() {
    let condition = condition_of(
        |i| i.qualification.air_cut_dry_run_evidence = None,
        |f| matches!(f, GateFailure::UnqualifiedMachineOrPost { detail } if detail.contains("strict 1..=4 order")),
    );
    assert_eq!(condition, 6);
}

#[test]
fn qualification_steps_not_all_recorded_are_condition_6() {
    let condition = condition_of(
        |i| i.qualification.test_part_inspection_evidence = None,
        |f| matches!(f, GateFailure::UnqualifiedMachineOrPost { detail } if detail.contains("all four")),
    );
    assert_eq!(condition, 6);
}

// Condition 7: shop records.

#[test]
fn shop_records_of_another_tenant_are_condition_7() {
    let condition = condition_of(|i| i.shop.tenant = other(), tenant_of("shop_records"));
    assert_eq!(condition, 7);
}

#[test]
fn a_missing_stock_tool_or_fixture_record_is_condition_7() {
    let changes: [(&str, Change); 3] = [
        ("stock", |i: &mut Inputs| i.shop.stock_records.clear()),
        ("tool", |i: &mut Inputs| i.shop.tool_records.clear()),
        ("fixture", |i: &mut Inputs| {
            i.shop.fixture_records.pop_first();
        }),
    ];
    for (kind, change) in changes {
        let condition = condition_of(change, |f| {
            matches!(f, GateFailure::MissingShopRecord { kind: k, .. } if k == kind)
                && matches!(f, GateFailure::MissingShopRecord { record_id, .. } if !record_id.is_empty())
        });
        assert_eq!(condition, 7, "{kind}");
    }
}

// Condition 8: approvals and autonomy.

#[test]
fn an_approval_of_another_tenant_is_condition_8() {
    let condition = condition_of(
        |i| i.approvals[0].tenant = other(),
        tenant_of("release_approval"),
    );
    assert_eq!(condition, 8);
}

#[test]
fn an_approval_of_another_manifest_is_condition_8() {
    let condition = condition_of(
        |i| i.approvals[0].manifest_digest = digest_tag(b"another manifest"),
        stale("release_approval.manifest_digest"),
    );
    assert_eq!(condition, 8);
}

#[test]
fn an_approval_of_another_program_is_condition_8() {
    let condition = condition_of(
        |i| i.approvals[0].program_digest = digest_tag(b"another program"),
        stale("release_approval.program_digest"),
    );
    assert_eq!(condition, 8);
}

#[test]
fn an_approval_with_no_time_is_condition_8() {
    let condition = condition_of(
        |i| {
            i.approvals[0].approved_at_utc = " ".into();
            i.approvals.push(ReleaseApproval {
                approver: actor("lead-eng"),
                ..i.approvals[0].clone()
            });
            i.approvals[1].approved_at_utc = "2026-12-12T01:00:00.000Z".into();
        },
        |f| matches!(f, GateFailure::MissingApproval { detail } if detail.contains("approved_at_utc")),
    );
    assert_eq!(condition, 8);
}

#[test]
fn autonomy_a0_is_condition_8() {
    let condition = condition_of(
        |i| i.autonomy.level = AutonomyLevel::A0,
        |f| matches!(f, GateFailure::AutonomyDraftOnly),
    );
    assert_eq!(condition, 8);
}

#[test]
fn no_approval_at_each_autonomy_level_is_condition_8() {
    for level in [AutonomyLevel::A1, AutonomyLevel::A2, AutonomyLevel::A3] {
        let condition = condition_of(
            |i| {
                i.approvals.clear();
                i.autonomy.level = level;
            },
            |f| matches!(f, GateFailure::MissingApproval { .. }),
        );
        assert_eq!(condition, 8, "{level:?}");
    }
}

#[test]
fn a_release_record_that_cannot_be_hashed_is_condition_8() {
    // The release record holds only text and digests, so hashing it cannot
    // fail and this push site is not driven; its condition is fixed.
    assert_eq!(GateFailure::ReleaseRecordDigestFailed.condition(), 8);
}

#[test]
fn every_failure_belongs_to_a_condition_with_a_title_and_plain_words() {
    let mut inputs = Inputs::passing();
    inputs.tenant = other();
    inputs.stage5.simulation_completed = false;
    inputs.posted.dialect_id = "fanuc".into();
    inputs.agreement.matched = false;
    inputs.qualification.test_part_inspection_evidence = None;
    inputs.shop.stock_records.clear();
    inputs.approvals.clear();
    inputs.clearance.open_questions = 1;
    inputs.geometry.passed = false;
    let failures = inputs.failures();
    let mut seen: Vec<u8> = failures.iter().map(GateFailure::condition).collect();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen, [1, 2, 3, 4, 5, 6, 7, 8]);
    for failure in &failures {
        let index = usize::from(failure.condition()) - 1;
        assert!(!CONDITIONS[index].is_empty());
        let text = failure.text();
        assert!(text.ends_with('.') && !text.contains('—'), "{text}");
        let value = serde_json::to_value(failure).unwrap();
        assert_eq!(value["gate"], failure.kind());
    }
}
