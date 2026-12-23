//! How a milling cutter leaves a level it has finished: off the wall, up at
//! feed, then a rapid. The cutters come from the tool library with the usual
//! 0.02 mm diameter tolerance, whose radius is therefore not exactly known.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{flat_endmill, sample_facing_manifest};
use harness_cam::{
    execute_cam_stages, plan_job, verify_plan, FindingCode, JobManifest, MillingDirection,
    PlannedMove, PlannedMoveKind, Strategy3Axis, ToolDeclaration,
};
use harness_core::research::ResearchState;
use harness_core::tooling::{AssemblySpec, CutterSpec, HolderSpec};
use harness_core::tooling::{ToolingEnv, ToolingEvent, ToolingState};
use harness_core::{canonical, ids::ActorId, CutterId, HolderId, ToolAssemblyId};
use harness_kinematics::{ProfilePoint, ToolSegment, Vec3};
use serde_json::{from_value, json};

/// Radius of the library cutter, and the radial tolerance it comes with.
const RADIUS_MM: f64 = 3.0;
const TOLERANCE_MM: f64 = 0.01;
/// Both tolerances and the clearance a lead-off opens when it has the room.
const LEAD_MM: f64 = 2.0 * TOLERANCE_MM + 0.2;

/// A 6 mm end mill as the hub hands it to a job, tolerance and all.
fn library_cutter() -> ToolDeclaration {
    let (profiles, artifacts) = (Default::default(), Default::default());
    let research = ResearchState::default();
    let env = ToolingEnv {
        machine_profiles: &profiles,
        artifacts: &artifacts,
        research: &research,
    };
    let cutter: CutterSpec = from_value(json!({
        "kind": "flat", "diameter_mm": 6.0, "shank_diameter_mm": 6.0, "flutes": 3,
        "cutting_length_mm": 16.0, "overall_length_mm": 75.0, "substrate": "carbide",
        "centre_cutting": true
    }))
    .unwrap();
    let holder: HolderSpec = from_value(json!({
        "kind": "collet_chuck", "interface": "BT30", "clamp_min_mm": 3.0, "clamp_max_mm": 12.0,
        "projection_mm": 40.0, "min_grip_mm": 20.0,
        "body": [{"z_mm": 0.0, "radius_mm": 12.0}, {"z_mm": 40.0, "radius_mm": 16.0}]
    }))
    .unwrap();
    let assembly: AssemblySpec = from_value(json!({
        "cutter": "em6", "serial": "em6-001", "holder": "bt30-er", "stick_out_mm": 35.0,
        "gauge_tolerance_mm": 0.05, "diameter_tolerance_mm": 0.02
    }))
    .unwrap();
    let id = ToolAssemblyId::parse("t1").unwrap();
    let mut state = ToolingState::default();
    for event in [
        ToolingEvent::CutterDefined {
            cutter: CutterId::parse("em6").unwrap(),
            digest: canonical::digest(&cutter).unwrap(),
            spec: cutter,
        },
        ToolingEvent::HolderDefined {
            holder: HolderId::parse("bt30-er").unwrap(),
            digest: canonical::digest(&holder).unwrap(),
            spec: holder,
        },
        ToolingEvent::Assembled {
            assembly: id.clone(),
            digest: canonical::digest(&assembly).unwrap(),
            spec: assembly,
        },
    ] {
        state.check(&event, &env).unwrap();
        state
            .apply(&event, &ActorId::parse("mario").unwrap(), 1)
            .unwrap();
    }
    let nose = ToolSegment {
        profile: [0.0, 20.0]
            .map(|z_mm| ProfilePoint {
                z_mm,
                radius_mm: 24.0,
            })
            .to_vec(),
    };
    let tool = ToolDeclaration::from_library("em6", 1, &state.engine_tool(&id, &nose).unwrap());
    assert_eq!(tool.cutter_radial_tolerance_mm, [TOLERANCE_MM; 2]);
    tool
}

/// A job of one operation on the sample's 40 x 30 x 12 mm blank, from its top.
fn job(tool: ToolDeclaration, strategy: Strategy3Axis) -> JobManifest {
    let mut manifest = sample_facing_manifest();
    manifest.stock.divisions = [20, 15, 8];
    manifest.verification_subdivisions = 4;
    manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 1.0)];
    manifest.target.outer = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 12.0)];
    manifest.home_position_part_mm = Vec3(0.0, 0.0, 30.0);
    let op = &mut manifest.operations[0];
    op.tool_record_id = tool.record_id.clone();
    op.cutting.feed_mm_min = 600.0;
    op.cutting.max_deflection_mm = None;
    op.strategy = strategy;
    manifest.tools = vec![tool];
    manifest
}

/// A pocket about (20, 15), 1.5 mm deep per level, whose cutter centre may
/// move `room` either side of the middle in X and in Y.
fn pocket(room: [f64; 2], levels: u32, direction: MillingDirection) -> Strategy3Axis {
    let half = room.map(|room| room + RADIUS_MM + TOLERANCE_MM);
    Strategy3Axis::PocketRect {
        min_xy_mm: [20.0 - half[0], 15.0 - half[1]],
        max_xy_mm: [20.0 + half[0], 15.0 + half[1]],
        bottom_z_mm: 12.0 - 1.5 * f64::from(levels),
        max_stepdown_mm: 1.5,
        stepover_mm: 3.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction,
    }
}

const BOSS: [[f64; 2]; 2] = [[10.0, 10.0], [30.0, 20.0]];

fn contour(levels: u32, passes: u32, direction: MillingDirection) -> Strategy3Axis {
    Strategy3Axis::ContourRect {
        boss_min_xy_mm: BOSS[0],
        boss_max_xy_mm: BOSS[1],
        bottom_z_mm: 12.0 - 1.5 * f64::from(levels),
        max_stepdown_mm: 1.5,
        radial_offset_passes: passes,
        stepover_mm: 3.0,
        radial_stock_to_leave_mm: 0.0,
        axial_stock_to_leave_mm: 0.0,
        direction,
    }
}

/// The boss itself is protected, less a margin that a grid cell can settle.
fn protect_boss(manifest: &mut JobManifest) {
    manifest.target.inner = [
        Vec3(BOSS[0][0] + 0.1, BOSS[0][1] + 0.1, 0.0),
        Vec3(BOSS[1][0] - 0.1, BOSS[1][1] - 0.1, 12.0),
    ];
}

/// Runs every stage and returns the plan's moves, with nothing found in the
/// plan or in the posted program read back.
fn moves_of_a_clean_run(name: &str, manifest: &JobManifest) -> Vec<PlannedMove> {
    let run = execute_cam_stages(manifest).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(
        run.stage5.findings.is_empty(),
        "{name}: {:?}",
        run.stage5.findings
    );
    assert!(run.stage8.findings.is_empty(), "{name}");
    assert!(run.stage8.agreed_with_stage5, "{name}");
    run.plan.operations[0].moves.clone()
}

/// Every rapid up from the work must start at or above the retract plane. For
/// each, the moves before it: the lead-off if there is one, and the lift.
fn lift_offs(name: &str, moves: &[PlannedMove]) -> Vec<(Option<PlannedMove>, PlannedMove)> {
    let retract = sample_facing_manifest().operations[0].heights.retract_z_mm;
    let mut found = Vec::new();
    for (i, up) in moves.iter().enumerate() {
        let rises = up.end_part_tip_mm.2 > up.start_part_tip_mm.2;
        if up.kind != PlannedMoveKind::RapidTraverse || !rises || i == 0 {
            continue;
        }
        assert!(
            up.start_part_tip_mm.2 >= retract,
            "{name}: a rapid leaves the work from z {}",
            up.start_part_tip_mm.2
        );
        let lift = &moves[i - 1];
        if lift.kind != PlannedMoveKind::FeedCut {
            continue;
        }
        let sideways = |m: &PlannedMove| m.start_part_tip_mm.2 == m.end_part_tip_mm.2;
        assert!(!sideways(lift), "{name}: {lift:?}");
        // A lead-off is no longer than the lead in X and in Y; a pass is.
        let before = &moves[i - 2];
        let step = before.end_part_tip_mm - before.start_part_tip_mm;
        let short = sideways(before) && step.0.abs().max(step.1.abs()) <= LEAD_MM + 1e-9;
        found.push((short.then(|| before.clone()), lift.clone()));
    }
    found
}

#[test]
fn a_library_cutter_leads_off_the_corner_of_a_pocket_and_passes_every_stage() {
    for direction in [MillingDirection::Climb, MillingDirection::Conventional] {
        for levels in [1, 3] {
            let name = format!("pocket, {levels} levels, {direction:?}");
            let manifest = job(library_cutter(), pocket([7.0, 4.0], levels, direction));
            let moves = moves_of_a_clean_run(&name, &manifest);
            let found = lift_offs(&name, &moves);
            assert_eq!(found.len(), levels as usize, "{name}");
            for (lead, lift) in found {
                // It ends in the inside corner of high X and low Y, against two
                // walls, and leaves both by the whole lead.
                let lead = lead.unwrap_or_else(|| panic!("{name}: no lead-off before {lift:?}"));
                let (from, to) = (lead.start_part_tip_mm, lead.end_part_tip_mm);
                assert!((from.0 - 27.0).abs() < 1e-9 && (from.1 - 11.0).abs() < 1e-9);
                assert!((from.0 - to.0 - LEAD_MM).abs() < 1e-9, "{name}: {lead:?}");
                assert!((to.1 - from.1 - LEAD_MM).abs() < 1e-9, "{name}: {lead:?}");
                assert_eq!(lift.start_part_tip_mm, to);
            }
        }
    }
}

#[test]
fn a_pocket_with_almost_no_room_still_lets_its_cutter_out() {
    // Room for the cutter's centre either side of the middle: none but for
    // rounding (a pocket as wide as the cutter), less than the 0.0001 mm the
    // program can write, than the tolerance, than the lead, and more than it.
    let rooms = [1e-13, 0.000_08, 0.004, 0.05, 0.3];
    for x in rooms {
        for y in rooms {
            let name = format!("room {x} by {y}");
            let strategy = pocket([x, y], 2, MillingDirection::Climb);
            let moves = moves_of_a_clean_run(&name, &job(library_cutter(), strategy));
            assert_eq!(lift_offs(&name, &moves).len(), 2, "{name}");
            // Nothing at depth goes past the finished walls.
            for m in moves.iter().filter(|m| m.end_part_tip_mm.2 < 12.0) {
                let tip = m.end_part_tip_mm;
                assert!(
                    (tip.0 - 20.0).abs() <= x + 1e-9 && (tip.1 - 15.0).abs() <= y + 1e-9,
                    "{name}: {tip:?}"
                );
            }
        }
    }
}

#[test]
fn a_library_cutter_leads_off_a_contour_without_nearing_the_boss() {
    for direction in [MillingDirection::Climb, MillingDirection::Conventional] {
        for (levels, passes) in [(1, 1), (3, 1), (2, 2)] {
            let name = format!("contour, {levels} levels, {passes} passes, {direction:?}");
            let mut manifest = job(library_cutter(), contour(levels, passes, direction));
            protect_boss(&mut manifest);
            let moves = moves_of_a_clean_run(&name, &manifest);
            let found = lift_offs(&name, &moves);
            assert_eq!(found.len(), levels as usize, "{name}");
            for (lead, _) in found {
                let lead = lead.unwrap_or_else(|| panic!("{name}: no lead-off"));
                let (from, to) = (lead.start_part_tip_mm, lead.end_part_tip_mm);
                let inward = [to.0 - from.0, to.1 - from.1];
                assert!(inward.iter().all(|d| (d - LEAD_MM).abs() < 1e-9), "{name}");
                // The largest cutter keeps more than the clearance to the boss.
                let gap = (BOSS[0][0] - to.0).hypot(BOSS[0][1] - to.1) - RADIUS_MM - TOLERANCE_MM;
                assert!(gap > 0.2, "{name}: {gap} mm from the boss");
                // And it stays in the two slots it cut: no point of its rim is
                // beyond both of them.
                let reached = (0..360).map(|deg| {
                    let (sin, cos) = f64::from(deg).to_radians().sin_cos();
                    let beyond = |lead: f64, part: f64| lead + RADIUS_MM * part - RADIUS_MM;
                    beyond(inward[0], cos).min(beyond(inward[1], sin))
                });
                assert!(reached.fold(f64::MIN, f64::max) < 0.0, "{name}");
            }
        }
    }
}

#[test]
fn cutters_that_are_not_plain_cylinders_get_out_of_a_pocket_too() {
    let shaped = |points: &[(f64, f64)], cutting_length_mm: f64| {
        let mut tool = flat_endmill("t6", 1, 6.0);
        tool.cutter.segment.profile = points
            .iter()
            .map(|&(z_mm, radius_mm)| ProfilePoint { z_mm, radius_mm })
            .collect();
        tool.cutter.cutting_length_mm = cutting_length_mm;
        tool
    };
    let bull_nose = shaped(&[(0.0, 2.5), (0.5, 3.0), (16.0, 3.0)], 15.0);
    let necked = shaped(&[(0.0, 3.0), (10.0, 3.0), (10.0, 2.7), (16.0, 2.7)], 10.0);
    let mut nearly_exact = flat_endmill("t6", 1, 6.0);
    nearly_exact.cutter_radial_tolerance_mm = [1e-6; 2];
    let exact = flat_endmill("t6", 1, 6.0);
    for (name, tool) in [
        ("bull nose", bull_nose),
        ("necked", necked),
        ("1e-6 mm tolerance", nearly_exact),
        ("exact cylinder", exact),
    ] {
        let strategy = pocket([7.0, 4.0], 2, MillingDirection::Climb);
        let moves = moves_of_a_clean_run(name, &job(tool, strategy));
        assert_eq!(lift_offs(name, &moves).len(), 2, "{name}");
    }
}

/// A facing cut that ends with the cutter wholly off the blank has nothing to
/// leave, so it still goes up in one rapid. One that ends over it does not.
#[test]
fn a_facing_cut_lifts_at_feed_only_while_it_is_over_the_blank() {
    for (overhang_mm, feed_lifts) in [(3.5, 0), (3.01, 1), (2.0, 1), (0.0, 1)] {
        let name = format!("face, overhang {overhang_mm}");
        let manifest = job(
            library_cutter(),
            Strategy3Axis::Face {
                min_xy_mm: [0.0, 0.0],
                max_xy_mm: [40.0, 30.0],
                bottom_z_mm: 11.0,
                max_stepdown_mm: 1.0,
                stepover_mm: 3.0,
                overhang_mm,
            },
        );
        let run = execute_cam_stages(&manifest).unwrap();
        assert!(run.stage5.findings.is_empty(), "{:?}", run.stage5.findings);
        assert!(run.stage8.findings.is_empty(), "{name}");
        let up_at_feed = run.plan.operations[0].moves.iter().filter(|m| {
            m.kind == PlannedMoveKind::FeedCut && m.end_part_tip_mm.2 > m.start_part_tip_mm.2
        });
        assert_eq!(up_at_feed.count(), feed_lifts, "{name}");
    }
    // The blank is wider than the area faced: the cutter ends over the rest.
    let mut part_face = job(
        library_cutter(),
        Strategy3Axis::Face {
            min_xy_mm: [10.0, 10.0],
            max_xy_mm: [30.0, 20.0],
            bottom_z_mm: 11.0,
            max_stepdown_mm: 1.0,
            stepover_mm: 3.0,
            overhang_mm: 3.5,
        },
    );
    part_face.target.check_leftover = false;
    moves_of_a_clean_run("part of the blank faced", &part_face);
}

/// The lead-off is a cut like any other: stage 5 checks it against the part.
#[test]
fn a_lead_off_driven_into_the_boss_is_a_gouge() {
    let mut manifest = job(library_cutter(), contour(1, 1, MillingDirection::Climb));
    protect_boss(&mut manifest);
    let compiled = manifest.compile().unwrap();
    let mut plan = plan_job(&compiled).unwrap();
    assert!(verify_plan(&compiled, &plan).unwrap().findings.is_empty());
    let moves = &mut plan.operations[0].moves;
    let lift = moves
        .iter()
        .position(|m| {
            m.kind == PlannedMoveKind::FeedCut && m.end_part_tip_mm.2 > m.start_part_tip_mm.2
        })
        .unwrap();
    // Ten times the lead in X and in Y: 2.2 mm towards the boss.
    let lead = &mut moves[lift - 1];
    for axis in [0, 1] {
        let from = lead.start_joints.linear_mm[axis];
        lead.end_joints.linear_mm[axis] += 9.0 * (lead.end_joints.linear_mm[axis] - from);
    }
    lead.duration_s = 10.0;
    let findings = verify_plan(&compiled, &plan).unwrap().findings;
    assert!(
        findings
            .iter()
            .any(|f| f.code == FindingCode::TargetCollision && f.move_index == Some(lift - 1)),
        "{findings:?}"
    );
}
