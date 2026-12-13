#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use harness_cam::{
    execute_cam_stages, export_release, AutonomyLevel, FindingAcceptance, FindingCode,
    FindingSeverity, GateFailure, JobClassGrant, ProvenRunEvidence, ReleaseRequest, Strategy3Axis,
};
use harness_kinematics::Vec3;

use common::{actor, digest_tag, matching_gate_records, sample_facing_manifest, tenant};

#[test]
fn clean_qualified_and_approved_job_exports_deterministic_release_bundle() {
    let manifest = sample_facing_manifest();
    let artifacts = execute_cam_stages(&manifest).unwrap();
    let (clearance, geom, qual, shop, approvals, autonomy) =
        matching_gate_records(&artifacts.compiled, &artifacts.posted);

    let req = ReleaseRequest {
        tenant: &manifest.tenant,
        compiled: &artifacts.compiled,
        plan: &artifacts.plan,
        stage5: &artifacts.stage5,
        posted: &artifacts.posted,
        decode_agreement: &artifacts.decode_agreement,
        stage8: &artifacts.stage8,
        revision_clearance: &clearance,
        geometry_check: &geom,
        qualification: &qual,
        shop_records: &shop,
        finding_acceptances: &[],
        approvals: &approvals,
        autonomy: &autonomy,
    };

    let mut approvals_a = approvals.clone();
    let mut second_approval = approvals[0].clone();
    second_approval.approver = actor("lead-eng");
    approvals_a.push(second_approval.clone());
    let approvals_b = vec![second_approval, approvals[0].clone()];

    let b1 = export_release(&ReleaseRequest {
        approvals: &approvals_a,
        ..req
    })
    .unwrap();
    let b2 = export_release(&ReleaseRequest {
        approvals: &approvals_b,
        ..req
    })
    .unwrap();
    assert_eq!(b1.release_digest, b2.release_digest);
    assert_eq!(b1.nc_program, artifacts.posted.text);
    assert_eq!(b1.setup_sheet.tools.len(), 1);
    assert_eq!(b1.setup_sheet.at_machine_checklist.len(), 5);
    assert_eq!(
        b1.evidence_bundle.manifest_digest,
        *artifacts.compiled.digest()
    );
}

#[test]
fn each_of_the_eight_release_gate_conditions_blocks_export_when_violated_or_stale() {
    let manifest = sample_facing_manifest();
    let artifacts = execute_cam_stages(&manifest).unwrap();
    let (clearance, geom, qual, shop, approvals, autonomy) =
        matching_gate_records(&artifacts.compiled, &artifacts.posted);

    let base_req = || ReleaseRequest {
        tenant: &manifest.tenant,
        compiled: &artifacts.compiled,
        plan: &artifacts.plan,
        stage5: &artifacts.stage5,
        posted: &artifacts.posted,
        decode_agreement: &artifacts.decode_agreement,
        stage8: &artifacts.stage8,
        revision_clearance: &clearance,
        geometry_check: &geom,
        qualification: &qual,
        shop_records: &shop,
        finding_acceptances: &[],
        approvals: &approvals,
        autonomy: &autonomy,
    };

    // Gate 1: Open question or conflicting requirement blocks release
    let mut bad_clear = clearance.clone();
    bad_clear.open_questions = 1;
    let err = export_release(&ReleaseRequest {
        revision_clearance: &bad_clear,
        ..base_req()
    })
    .unwrap_err();
    assert!(err
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::RevisionNotClear { .. })));

    let mut conflict_clear = clearance.clone();
    conflict_clear.conflicting_requirements = 1;
    assert!(export_release(&ReleaseRequest {
        revision_clearance: &conflict_clear,
        ..base_req()
    })
    .is_err());

    // Gate 2: Failed or stale geometry evidence blocks release
    let mut bad_geom = geom.clone();
    bad_geom.passed = false;
    let err = export_release(&ReleaseRequest {
        geometry_check: &bad_geom,
        ..base_req()
    })
    .unwrap_err();
    assert!(err
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::GeometryNotPassed { .. })));

    let mut stale_geom = geom.clone();
    stale_geom.revision = digest_tag(b"older-revision");
    let err = export_release(&ReleaseRequest {
        geometry_check: &stale_geom,
        ..base_req()
    })
    .unwrap_err();
    assert!(err
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::StaleOrMismatchedHash { component, .. } if component == "geometry_check.revision")));

    // Gate 3: Cross-tenant call is refused
    let other_tenant = tenant("other-shop");
    let err = export_release(&ReleaseRequest {
        tenant: &other_tenant,
        ..base_req()
    })
    .unwrap_err();
    assert!(err
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::TenantMismatch { .. })));

    // Gate 5: Tampering with posted program bytes without recomputing digest is caught
    let mut tampered_post = artifacts.posted.clone();
    tampered_post.text.push_str("\n(injected)\n");
    let err = export_release(&ReleaseRequest {
        posted: &tampered_post,
        ..base_req()
    })
    .unwrap_err();
    assert!(err.failures.iter().any(|f| matches!(
        f,
        GateFailure::StaleOrMismatchedHash { component, .. } if component == "posted.program_digest"
    )));

    // Gate 6: Incomplete qualification, out-of-order qualification, or stale profile/post digest refuses
    let mut incomplete_qual = qual.clone();
    incomplete_qual.test_part_inspection_evidence = None;
    let err = export_release(&ReleaseRequest {
        qualification: &incomplete_qual,
        ..base_req()
    })
    .unwrap_err();
    assert!(err
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::UnqualifiedMachineOrPost { .. })));

    let mut out_of_order_qual = qual.clone();
    out_of_order_qual.air_cut_dry_run_evidence = None;
    let err = export_release(&ReleaseRequest {
        qualification: &out_of_order_qual,
        ..base_req()
    })
    .unwrap_err();
    assert!(err.failures.iter().any(|f| matches!(
        f,
        GateFailure::UnqualifiedMachineOrPost { detail } if detail.contains("strict 1..=4 order")
    )));

    let mut stale_profile_qual = qual.clone();
    stale_profile_qual.machine_profile_digest = digest_tag(b"different-travel");
    let err = export_release(&ReleaseRequest {
        qualification: &stale_profile_qual,
        ..base_req()
    })
    .unwrap_err();
    assert!(err.failures.iter().any(|f| matches!(
        f,
        GateFailure::StaleOrMismatchedHash { component, .. } if component == "qualification.machine_profile_digest"
    )));

    // Gate 7: Missing tool, stock or fixture record in shop inventory blocks release
    let mut missing_tool_shop = shop.clone();
    missing_tool_shop.tool_records.clear();
    let err = export_release(&ReleaseRequest {
        shop_records: &missing_tool_shop,
        ..base_req()
    })
    .unwrap_err();
    assert!(err.failures.iter().any(|f| matches!(
        f,
        GateFailure::MissingShopRecord { kind, .. } if kind == "tool"
    )));

    // Gate 8: Autonomy A0 always refuses; A1 without approval refuses; A2 checks exact proven hashes; A3 checks class grant
    let mut a0 = autonomy.clone();
    a0.level = AutonomyLevel::A0;
    let err = export_release(&ReleaseRequest {
        autonomy: &a0,
        ..base_req()
    })
    .unwrap_err();
    assert!(err.failures.contains(&GateFailure::AutonomyDraftOnly));

    let err = export_release(&ReleaseRequest {
        approvals: &[],
        ..base_req()
    })
    .unwrap_err();
    assert!(err
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::MissingApproval { .. })));

    let mut a2 = autonomy.clone();
    a2.level = AutonomyLevel::A2;
    a2.proven_repeat_run = Some(ProvenRunEvidence {
        tenant: manifest.tenant.clone(),
        manifest_digest: artifacts.compiled.digest().clone(),
        program_digest: artifacts.posted.program_digest.clone(),
        run_evidence_digest: digest_tag(b"run-01"),
        inspection_evidence_digest: digest_tag(b"insp-01"),
    });
    assert!(export_release(&ReleaseRequest {
        approvals: &[],
        autonomy: &a2,
        ..base_req()
    })
    .is_ok());

    // Stale A2 proven run (from an earlier manifest digest) is refused without fresh human approval
    a2.proven_repeat_run.as_mut().unwrap().manifest_digest = digest_tag(b"old-manifest");
    assert!(export_release(&ReleaseRequest {
        approvals: &[],
        autonomy: &a2,
        ..base_req()
    })
    .is_err());

    let mut a3 = autonomy.clone();
    a3.level = AutonomyLevel::A3;
    a3.job_class = Some("prismatic-al6061-3x".into());
    a3.class_grant = Some(JobClassGrant {
        tenant: manifest.tenant.clone(),
        job_class: "prismatic-al6061-3x".into(),
        granted_by: actor("mario"),
        yield_evidence_digest: digest_tag(b"yield-suite-pass"),
    });
    assert!(export_release(&ReleaseRequest {
        approvals: &[],
        autonomy: &a3,
        ..base_req()
    })
    .is_ok());
}

#[test]
fn named_person_can_accept_blocking_leftover_finding_but_uncertain_finding_blocks_unconditionally()
{
    // 1. Roughing job leaves 0.4 mm stock above target.outer -> Blocking TargetLeftover finding
    // in both Stage 5 and Stage 8.
    let mut roughing = sample_facing_manifest();
    roughing.operations[0].strategy = Strategy3Axis::Face {
        min_xy_mm: [0.0, 0.0],
        max_xy_mm: [40.0, 30.0],
        bottom_z_mm: 10.50,
        max_stepdown_mm: 1.0,
        stepover_mm: 6.0,
        overhang_mm: 6.0,
    };
    let artifacts = execute_cam_stages(&roughing).unwrap();
    assert_eq!(artifacts.stage5.findings.len(), 1);
    assert_eq!(
        artifacts.stage5.findings[0].code,
        FindingCode::TargetLeftover
    );
    assert_eq!(
        artifacts.stage5.findings[0].severity,
        FindingSeverity::Blocking
    );
    assert_eq!(artifacts.stage8.findings.len(), 1);

    let (clearance, geom, qual, shop, approvals, autonomy) =
        matching_gate_records(&artifacts.compiled, &artifacts.posted);

    // Without acceptances, Gate 4 refuses export.
    let unaccepted = export_release(&ReleaseRequest {
        tenant: &roughing.tenant,
        compiled: &artifacts.compiled,
        plan: &artifacts.plan,
        stage5: &artifacts.stage5,
        posted: &artifacts.posted,
        decode_agreement: &artifacts.decode_agreement,
        stage8: &artifacts.stage8,
        revision_clearance: &clearance,
        geometry_check: &geom,
        qualification: &qual,
        shop_records: &shop,
        finding_acceptances: &[],
        approvals: &approvals,
        autonomy: &autonomy,
    })
    .unwrap_err();
    assert!(unaccepted
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::UnacceptedFinding { .. })));

    // Explicit named-person acceptances for exact (manifest_digest, finding_id) allow export.
    let acceptances: Vec<FindingAcceptance> = artifacts
        .stage5
        .findings
        .iter()
        .chain(&artifacts.stage8.findings)
        .map(|f| FindingAcceptance {
            tenant: roughing.tenant.clone(),
            manifest_digest: artifacts.compiled.digest().clone(),
            finding_id: f.id.clone(),
            accepted_by: actor("mario"),
            reason: "Op 10 roughing setup only; Op 20 finishes top face".into(),
            accepted_at_utc: "2026-12-09T04:10:00Z".into(),
        })
        .collect();

    let exported = export_release(&ReleaseRequest {
        tenant: &roughing.tenant,
        compiled: &artifacts.compiled,
        plan: &artifacts.plan,
        stage5: &artifacts.stage5,
        posted: &artifacts.posted,
        decode_agreement: &artifacts.decode_agreement,
        stage8: &artifacts.stage8,
        revision_clearance: &clearance,
        geometry_check: &geom,
        qualification: &qual,
        shop_records: &shop,
        finding_acceptances: &acceptances,
        approvals: &approvals,
        autonomy: &autonomy,
    })
    .unwrap();
    assert_eq!(exported.evidence_bundle.accepted_findings.len(), 2);

    // 2. Unrefined coarse grid where outer blank tolerance overlaps target boundary produces an
    // Uncertain (Possible) leftover finding. Even with a signed FindingAcceptance, Gate 4 MUST refuse!
    let mut uncertain_job = sample_facing_manifest();
    uncertain_job.stock.refinement = None;
    uncertain_job.stock.divisions = [8, 6, 3];
    // Outer blank is 0.4 mm taller in X/Y than inner blank, creating Possible boundary cells outside target.
    uncertain_job.stock.shape = harness_cam::StockBlankShape::Box {
        inner: [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 12.0)],
        outer: [Vec3(-0.4, -0.4, 0.0), Vec3(40.4, 30.4, 12.0)],
    };
    uncertain_job.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 9.0)];
    uncertain_job.target.outer = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 10.2)];

    let u_art = execute_cam_stages(&uncertain_job).unwrap();
    assert!(
        u_art.stage5.has_uncertain(),
        "expected Uncertain finding on coarse unrefined grid, got {:?}",
        u_art.stage5.findings
    );

    let (u_clear, u_geom, u_qual, u_shop, u_apps, u_auto) =
        matching_gate_records(&u_art.compiled, &u_art.posted);
    let attempted_acceptances: Vec<FindingAcceptance> = u_art
        .stage5
        .findings
        .iter()
        .chain(&u_art.stage8.findings)
        .map(|f| FindingAcceptance {
            tenant: uncertain_job.tenant.clone(),
            manifest_digest: u_art.compiled.digest().clone(),
            finding_id: f.id.clone(),
            accepted_by: actor("mario"),
            reason: "attempted override of uncertain grid".into(),
            accepted_at_utc: "2026-12-09T04:15:00Z".into(),
        })
        .collect();

    let refused = export_release(&ReleaseRequest {
        tenant: &uncertain_job.tenant,
        compiled: &u_art.compiled,
        plan: &u_art.plan,
        stage5: &u_art.stage5,
        posted: &u_art.posted,
        decode_agreement: &u_art.decode_agreement,
        stage8: &u_art.stage8,
        revision_clearance: &u_clear,
        geometry_check: &u_geom,
        qualification: &u_qual,
        shop_records: &u_shop,
        finding_acceptances: &attempted_acceptances,
        approvals: &u_apps,
        autonomy: &u_auto,
    })
    .unwrap_err();
    assert!(refused
        .failures
        .iter()
        .any(|f| matches!(f, GateFailure::UncertainFindingCannotBeReleased { .. })));
}
