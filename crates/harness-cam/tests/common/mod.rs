#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod controller;
pub mod rng;

use std::collections::BTreeMap;

use harness_core::ids::{ActorId, Digest, TenantId};
use harness_cutting::MaterialToolSection;
use harness_kinematics::{
    Cutter, LinearAxis, MachineProfile, ProfilePoint, Side, ToolSegment, ToolSettings, Travel,
    Vec3, WorkOffset,
};

use harness_cam::{
    AutonomyLevel, AutonomyPolicy, ClearanceHeights, ControllerDialect, DataSourceKind,
    DeclaredBodyFrame, DialectFamily, FixtureDeclaration, GeometryCheckEvidence, JobManifest,
    MaterialCuttingDeclaration, OperationCuttingParams, OperationDeclaration, QualificationRecord,
    RapidMotion, ReleaseApproval, RevisionClearanceEvidence, SectionsFrom, ShopInventoryRecords,
    SpindleLimits, StockBlankShape, StockDeclaration, Strategy3Axis, TargetDeclaration,
    TargetRefinementSpec, ToolDeclaration,
};

pub fn digest_tag(tag: &[u8]) -> Digest {
    Digest::of(tag)
}

pub fn tenant(name: &str) -> TenantId {
    TenantId::parse(name).unwrap()
}

pub fn actor(name: &str) -> ActorId {
    ActorId::parse(name).unwrap()
}

pub fn three_axis_profile() -> MachineProfile {
    MachineProfile {
        linear: [
            LinearAxis {
                name: "X".into(),
                side: Side::Table,
                direction: Vec3(-1.0, 0.0, 0.0),
                travel_mm: Travel {
                    min: -150.0,
                    max: 150.0,
                    margin: 2.0,
                },
                max_rate: Some(6000.0),
                max_accel: Some(500.0),
            },
            LinearAxis {
                name: "Y".into(),
                side: Side::Table,
                direction: Vec3(0.0, -1.0, 0.0),
                travel_mm: Travel {
                    min: -150.0,
                    max: 150.0,
                    margin: 2.0,
                },
                max_rate: Some(6000.0),
                max_accel: Some(500.0),
            },
            LinearAxis {
                name: "Z".into(),
                side: Side::Head,
                direction: Vec3(0.0, 0.0, 1.0),
                travel_mm: Travel {
                    min: -120.0,
                    max: 120.0,
                    margin: 2.0,
                },
                max_rate: Some(4000.0),
                max_accel: Some(400.0),
            },
        ],
        rotary: Vec::new(),
        spindle_nose_mm: Vec3(0.0, 0.0, 90.0),
        tool_axis: Vec3(0.0, 0.0, 1.0),
        pole_cone_deg: None,
    }
}

pub fn flat_endmill(record_id: &str, tool_number: u32, diameter_mm: f64) -> ToolDeclaration {
    let r = 0.5 * diameter_mm;
    let seg = |z0, r0, z1, r1| ToolSegment {
        profile: vec![
            ProfilePoint {
                z_mm: z0,
                radius_mm: r0,
            },
            ProfilePoint {
                z_mm: z1,
                radius_mm: r1,
            },
        ],
    };
    ToolDeclaration {
        record_id: record_id.into(),
        tool_number,
        flutes: 3,
        nominal_diameter_mm: diameter_mm,
        gauge_length_mm: 50.0,
        cutter: Cutter {
            segment: seg(0.0, r, 16.0, r),
            cutting_length_mm: 15.0,
        },
        shank: seg(16.0, r * 0.9, 30.0, r * 0.9),
        holder: seg(30.0, 16.0, 50.0, 20.0),
        spindle_nose: seg(50.0, 24.0, 70.0, 24.0),
        settings: ToolSettings::default(),
        cutter_radial_tolerance_mm: [0.0, 0.0],
        centre_cutting: Some(true),
        structural_sections: vec![
            MaterialToolSection {
                length_mm: 16.0,
                diameter_mm: diameter_mm * 0.8,
                youngs_modulus_gpa: 600.0,
                poissons_ratio: 0.22,
            },
            MaterialToolSection {
                length_mm: 14.0,
                diameter_mm: diameter_mm * 0.9,
                youngs_modulus_gpa: 600.0,
                poissons_ratio: 0.22,
            },
        ],
        structural_sections_from: Some(SectionsFrom::Tip),
    }
}

/// Gives a tool of [`flat_endmill`]'s shape another gauge length: the shank is
/// longer or shorter, and the holder and spindle nose move with it.
pub fn set_gauge(tool: &mut ToolDeclaration, gauge_length_mm: f64) {
    let by = gauge_length_mm - tool.gauge_length_mm;
    tool.gauge_length_mm = gauge_length_mm;
    if let Some(end) = tool.shank.profile.last_mut() {
        end.z_mm += by;
    }
    for segment in [&mut tool.holder, &mut tool.spindle_nose] {
        for point in &mut segment.profile {
            point.z_mm += by;
        }
    }
}

/// What the operator sets for the sample machine, by hand: each axis reads
/// 0 with the gauge line at machine Z 90, and X, Y and Z words move the tool
/// toward +X, +Y and +Z. With the gauge line on the part zero the axes read
/// the work offset less the gauge line point. With no length offsets the one
/// tool's length is in the Z register instead.
pub fn registers(manifest: &JobManifest) -> controller::Registers {
    let origin = manifest.work_offset.origin_mm;
    let nose = manifest.machine_profile.spindle_nose_mm;
    let mut work = [origin.0 - nose.0, origin.1 - nose.1, origin.2 - nose.2];
    let mut length = BTreeMap::new();
    for tool in &manifest.tools {
        let gauge = tool
            .settings
            .measured_gauge_mm
            .unwrap_or(tool.gauge_length_mm);
        length.insert(tool.tool_number, gauge);
        if !manifest.dialect.use_tool_length_comp {
            work[2] += gauge;
        }
    }
    controller::Registers { work, length }
}

/// Baseline single-operation facing manifest: faces a `40 x 30 x 12 mm` blank
/// down to `z = 10.00 mm` inside a `[9.92, 10.08] mm` target tolerance band,
/// clamped by two side vise jaws below `z = 8.0 mm`.
pub fn sample_facing_manifest() -> JobManifest {
    let blank = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 12.0)];
    JobManifest {
        tenant: tenant("acme"),
        job_id: "job-face-plate-01".into(),
        revision: digest_tag(b"rev-plate-01"),
        machine_profile_id: "mill-3x-v1".into(),
        machine_profile_version: "1.0.0".into(),
        machine_profile: three_axis_profile(),
        spindle_limits: SpindleLimits {
            min_rpm: 1000.0,
            max_rpm: 18000.0,
            max_power_kw: 3.5,
            max_torque_nm: 4.5,
        },
        dialect: ControllerDialect {
            dialect_id: "iso-rs274-g54".into(),
            family: DialectFamily::IsoRs274,
            post_version: harness_cam::POST_VERSION.into(),
            work_coordinate_code: "G54".into(),
            linear_decimals: 4,
            rotary_decimals: 4,
            feed_decimals: 1,
            spindle_decimals: 0,
            use_tool_length_comp: true,
            // The top of the Z travel inside its 2 mm margin.
            safe_retract_machine_z_mm: Some(118.0),
            rapid_motion: RapidMotion::Independent,
        },
        work_offset: WorkOffset::identity(),
        stock: StockDeclaration {
            record_id: "stock-al6061-40x30x12".into(),
            shape: StockBlankShape::Box {
                inner: blank,
                outer: blank,
            },
            divisions: [16, 12, 6],
            refinement: Some(TargetRefinementSpec {
                band_mm: 0.16,
                max_cell_mm: 0.08,
            }),
        },
        target: TargetDeclaration {
            inner: [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 9.92)],
            outer: [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 10.08)],
            check_leftover: true,
        },
        fixtures: vec![
            FixtureDeclaration {
                record_id: "vise-jaw-front".into(),
                frame: DeclaredBodyFrame::Part,
                min_mm: Vec3(-5.0, -12.0, -5.0),
                max_mm: Vec3(45.0, 0.0, 7.0),
                allow_stock_contact: true,
            },
            FixtureDeclaration {
                record_id: "vise-jaw-rear".into(),
                frame: DeclaredBodyFrame::Part,
                min_mm: Vec3(-5.0, 30.0, -5.0),
                max_mm: Vec3(45.0, 42.0, 7.0),
                allow_stock_contact: true,
            },
        ],
        allowed_body_contacts: Vec::new(),
        rotary_workpieces: Vec::new(),
        tools: vec![flat_endmill("tool-em10-3f", 1, 10.0)],
        material_cutting: Some(MaterialCuttingDeclaration {
            name: "6061-T6".into(),
            source: DataSourceKind::MakerData,
            kc1_1_n_mm2: 750.0,
            kienzle_mc: 0.23,
            radial_to_tangential_ratio: 0.35,
            edge_force_n_per_mm: Some(5.0),
        }),
        home_position_part_mm: Vec3(0.0, 0.0, 35.0),
        tool_axis_part: Vec3(0.0, 0.0, 1.0),
        verification_subdivisions: 32,
        operations: vec![OperationDeclaration {
            id: "op1-face-top".into(),
            tool_record_id: "tool-em10-3f".into(),
            cutting: OperationCuttingParams {
                source: DataSourceKind::MakerData,
                spindle_rpm: 10000.0,
                feed_mm_min: 1200.0,
                plunge_feed_mm_min: 300.0,
                max_deflection_mm: Some(0.02),
            },
            heights: ClearanceHeights {
                clearance_z_mm: 20.0,
                retract_z_mm: 14.0,
                top_z_mm: 12.0,
            },
            strategy: Strategy3Axis::Face {
                min_xy_mm: [0.0, 0.0],
                max_xy_mm: [40.0, 30.0],
                bottom_z_mm: 10.0,
                max_stepdown_mm: 1.0,
                stepover_mm: 5.0,
                overhang_mm: 6.0,
            },
        }],
    }
}

pub fn matching_gate_records(
    compiled: &harness_cam::CompiledManifest,
    posted: &harness_cam::PostedProgram,
) -> (
    RevisionClearanceEvidence,
    GeometryCheckEvidence,
    QualificationRecord,
    ShopInventoryRecords,
    Vec<ReleaseApproval>,
    AutonomyPolicy,
) {
    let m = compiled.manifest();
    let clearance = RevisionClearanceEvidence {
        tenant: m.tenant.clone(),
        revision: m.revision.clone(),
        open_blocking_requirements: 0,
        open_questions: 0,
        conflicting_requirements: 0,
    };
    let geom = GeometryCheckEvidence {
        tenant: m.tenant.clone(),
        revision: m.revision.clone(),
        evidence_digest: digest_tag(b"geom-evidence-pass"),
        passed: true,
    };
    let qual = QualificationRecord {
        tenant: m.tenant.clone(),
        machine_profile_id: m.machine_profile_id.clone(),
        machine_profile_version: m.machine_profile_version.clone(),
        machine_profile_digest: compiled.machine_profile_digest().clone(),
        dialect_id: m.dialect.dialect_id.clone(),
        post_version: m.dialect.post_version.clone(),
        decoder_suite_evidence: Some(digest_tag(b"qual-step1-decoder")),
        air_cut_dry_run_evidence: Some(digest_tag(b"qual-step2-air")),
        soft_material_test_cut_evidence: Some(digest_tag(b"qual-step3-soft")),
        test_part_inspection_evidence: Some(digest_tag(b"qual-step4-cmm")),
    };
    let mut tool_records = BTreeMap::new();
    for t in &m.tools {
        tool_records.insert(t.record_id.clone(), digest_tag(t.record_id.as_bytes()));
    }
    let mut stock_records = BTreeMap::new();
    stock_records.insert(
        m.stock.record_id.clone(),
        digest_tag(m.stock.record_id.as_bytes()),
    );
    let mut fixture_records = BTreeMap::new();
    for f in &m.fixtures {
        fixture_records.insert(f.record_id.clone(), digest_tag(f.record_id.as_bytes()));
    }
    let shop = ShopInventoryRecords {
        tenant: m.tenant.clone(),
        tool_records,
        stock_records,
        fixture_records,
    };
    let approvals = vec![ReleaseApproval {
        tenant: m.tenant.clone(),
        manifest_digest: compiled.digest().clone(),
        program_digest: posted.program_digest.clone(),
        approver: actor("mario"),
        approved_at_utc: "2026-12-09T04:00:00Z".into(),
    }];
    let autonomy = AutonomyPolicy {
        level: AutonomyLevel::A1,
        job_class: None,
        proven_repeat_run: None,
        class_grant: None,
    };
    (clearance, geom, qual, shop, approvals, autonomy)
}
