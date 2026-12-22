//! The posted program must put the tool in the same place whatever a control
//! does with the tool length offset where controls are known to differ.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use common::controller::{every_control, run, AtG53, Control, Registers};
use common::{flat_endmill, sample_facing_manifest};
use harness_cam::{
    decode_program, execute_cam_stages, DecodeError, DrillRetract, JobManifest, PipelineArtifacts,
    Strategy3Axis,
};
use harness_kinematics::Vec3;

/// The sample face job, then two bores with a longer tool.
fn two_tools() -> JobManifest {
    let mut manifest = sample_facing_manifest();
    let mut second = flat_endmill("tool-em6-3f", 2, 6.0);
    // 12.5 mm longer than the first: the holder and nose move up with it.
    second.gauge_length_mm += 12.5;
    second.shank.profile[1].z_mm += 12.5;
    for segment in [&mut second.holder, &mut second.spindle_nose] {
        for point in &mut segment.profile {
            point.z_mm += 12.5;
        }
    }
    second.structural_sections.clear();
    manifest.tools.push(second);
    manifest.target.inner = [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 5.8)];
    let mut drill = manifest.operations[0].clone();
    drill.id = "op2-drill-bores".into();
    drill.tool_record_id = "tool-em6-3f".into();
    drill.cutting.max_deflection_mm = None;
    drill.cutting.plunge_feed_mm_min = 180.0;
    drill.heights.top_z_mm = 10.0;
    drill.heights.retract_z_mm = 12.5;
    drill.strategy = Strategy3Axis::Drill {
        holes_xy_mm: vec![[12.0, 15.0], [28.0, 15.0]],
        bottom_z_mm: 6.0,
        peck_depth_mm: Some(2.0),
        retract: DrillRetract::Rapid,
    };
    manifest.operations.push(drill);
    manifest.work_offset.origin_mm = Vec3(7.0, -11.0, 3.0);
    manifest
}

/// What the operator sets for the sample machine, by hand: each axis reads
/// 0 with the gauge line at machine Z 90, and X, Y and Z words move the tool
/// toward +X, +Y and +Z. With the gauge line on the part zero the axes read
/// the work offset less the gauge line point. With no length offsets the one
/// tool's length is in the Z register instead.
fn registers(manifest: &JobManifest) -> Registers {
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
    Registers { work, length }
}

fn close(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= 1.01e-4)
}

/// Every planned move is found, in order, at its planned axis positions.
fn follows_the_plan(
    artifacts: &PipelineArtifacts,
    text: &str,
    control: Control,
    left_on: f64,
) -> bool {
    let steps = run(
        text,
        &registers(artifacts.compiled.manifest()),
        control,
        left_on,
    );
    let planned: Vec<[f64; 3]> = artifacts
        .plan
        .operations
        .iter()
        .flat_map(|op| &op.moves)
        .map(|mv| mv.end_joints.linear_mm)
        .collect();
    // After each change come the approach's three blocks: up, across, down.
    let mut at = 0;
    let mut tool = 0;
    let mut skip = 1;
    for step in &steps {
        if step.tool != tool {
            tool = step.tool;
            skip = 3;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        if at >= planned.len() || !close(step.to, planned[at]) {
            return false;
        }
        at += 1;
    }
    at == planned.len()
}

#[test]
fn the_program_goes_to_the_planned_positions_on_every_control() {
    let mut one_tool_no_offsets = sample_facing_manifest();
    one_tool_no_offsets.dialect.use_tool_length_comp = false;
    for manifest in [sample_facing_manifest(), two_tools(), one_tool_no_offsets] {
        let artifacts = execute_cam_stages(&manifest).unwrap();
        assert!(
            artifacts.stage5.findings.is_empty(),
            "{:?}",
            artifacts.stage5.findings
        );
        assert!(artifacts.decode_agreement.matched);
        for control in every_control() {
            for left_on in [0.0, 75.0, -210.0] {
                assert!(
                    follows_the_plan(&artifacts, &artifacts.posted.text, control, left_on),
                    "{control:?} with {left_on} left on by an earlier program"
                );
            }
        }
    }
}

/// The order the post used before engine revision 14: the offset is turned on
/// at the tool change, and nothing turns it on again after the machine move.
fn offset_on_before_the_machine_move(text: &str) -> String {
    text.replace("G53 G49 ", "G53 ")
        .replace("T1 M06\n", "T1 M06\nG43 H1\n")
        .replace("G43 H1 G00 Z", "G00 Z")
}

#[test]
fn the_old_order_differs_between_controls_and_the_reader_refuses_it() {
    let artifacts = execute_cam_stages(&sample_facing_manifest()).unwrap();
    let old = offset_on_before_the_machine_move(&artifacts.posted.text);
    let control = |at_g53| Control {
        at_g53,
        bare_offset_moves_z: false,
        change_cancels: true,
    };
    assert!(follows_the_plan(
        &artifacts,
        &old,
        control(AtG53::Keeps),
        0.0
    ));
    // The tool comes down a whole tool length too low.
    assert!(!follows_the_plan(
        &artifacts,
        &old,
        control(AtG53::CancelsUntilH),
        0.0
    ));
    let home = |at_g53| {
        run(
            &old,
            &registers(artifacts.compiled.manifest()),
            control(at_g53),
            0.0,
        )
        .into_iter()
        .find(|step| step.line == "G00 Z35.0000")
        .unwrap()
        .to[2]
    };
    assert_eq!(home(AtG53::Keeps) - home(AtG53::CancelsUntilH), 50.0);
    assert!(decode_program(&artifacts.compiled, &old).is_err());
}

#[test]
fn the_reader_refuses_a_program_whose_height_depends_on_the_control() {
    let artifacts = execute_cam_stages(&sample_facing_manifest()).unwrap();
    let text = &artifacts.posted.text;
    let down = "G43 H1 G00 Z35.0000";
    for (from, to, says) in [
        // Never turned on.
        (
            down,
            "G00 Z35.0000".to_owned(),
            "needs tool length offset H1 (G43 H), and the one in force is none",
        ),
        // Turned on or off on a block that gives Z no target.
        (
            down,
            "G43 H1\nG00 Z35.0000".to_owned(),
            "G43 is read only on a G90 block with a Z word",
        ),
        (
            "M30",
            "G49\nM30".to_owned(),
            "G49 is read only on a G53 G00 Z block",
        ),
        (
            "G90 G21 G17 G94 G40 G80\nG54\nG53",
            "G90 G21 G17 G94 G40 G49 G80\nG54\nG53".to_owned(),
            "G49 is read only on a G53 G00 Z block",
        ),
    ] {
        let changed = text.replacen(from, &to, 1);
        assert_ne!(&changed, text, "{from}");
        match decode_program(&artifacts.compiled, &changed) {
            Err(DecodeError::ModalState { reason, .. }) => {
                assert!(reason.contains(says), "{to}: {reason}");
            }
            other => panic!("{to:?}: {:?}", other.map(|d| d.total_moves)),
        }
    }

    // A machine move with no G49 leaves the offset on with one control and
    // off with another. With none said at all, an earlier program's may be on.
    let artifacts = execute_cam_stages(&two_tools()).unwrap();
    let text = &artifacts.posted.text;
    let (first, rest) = text.split_once("T1 M06").unwrap();
    let bare = |part: &str| part.replace("G53 G49 ", "G53 ");
    for (changed, says) in [
        (
            format!("{first}T1 M06{}", bare(rest)),
            "one that keeps it through G53 and M06 has H1, one that cancels it has none",
        ),
        (bare(text), "has whatever an earlier program left"),
    ] {
        match decode_program(&artifacts.compiled, &changed) {
            Err(DecodeError::ModalState { reason, .. }) => {
                assert!(reason.contains(says), "{reason}");
            }
            other => panic!("{says}: {:?}", other.map(|d| d.total_moves)),
        }
    }
}

/// A tool change macro may leave any mode changed, and a program may be
/// started again from a tool change, so each change is followed by the whole
/// modal state and the reader takes none of it as read.
#[test]
fn the_modal_state_is_written_again_after_every_tool_change_and_the_reader_needs_it() {
    let artifacts = execute_cam_stages(&two_tools()).unwrap();
    let text = &artifacts.posted.text;
    for change in ["T1 M06", "T2 M06"] {
        let modals = format!("{change}\nG90 G21 G17 G94 G40 G80\nG54\n");
        assert!(text.contains(&modals), "{text}");
        for (without, says) in [
            ("G90 ", "G53 needs G21 and G90"),
            ("G21 ", "G53 needs G21 and G90"),
            ("G17 ", "safe modal preamble"),
            ("G94 ", "G94 feed-per-minute"),
            ("G40 ", "safe modal preamble"),
            ("G80", "safe modal preamble"),
            ("G54\n", "active work coordinate None"),
        ] {
            let changed = text.replacen(&modals, &modals.replacen(without, "", 1), 1);
            let error = decode_program(&artifacts.compiled, &changed)
                .unwrap_err()
                .to_string();
            assert!(error.contains(says), "{change} without {without}: {error}");
        }
    }
}
