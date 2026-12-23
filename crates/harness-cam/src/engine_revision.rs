//! The engine revision: a number for each version of the engine's source.
//!
//! A pipeline result records the engine revision that made it, so a recheck
//! can say whether the engine changed. The revision is tied to the source of
//! `harness-cam`, `harness-cutting` and `harness-kinematics`: the test
//! `engine_revision_names_the_source` hashes their `src/` folders and fails
//! when the hash is not the latest entry here. To change the engine, add a
//! new entry with the next number and the hash the test prints.

use harness_core::ids::Digest;

/// Each engine revision and the digest of its source, oldest first.
pub const ENGINE_REVISIONS: &[(u32, &str)] = &[
    (
        1,
        "ed24568d4d43aace2a61added1cd036a284c95354f648243e7fe09ba6554971a",
    ),
    // The setup sheet (`sheet.rs`, `CamEngine::sheet`).
    (
        2,
        "d09074649300fab4e134a833cf2199fed84d29c6f9d5ef26904575044f56077e",
    ),
    // The work estimate bounds the moves before planning, and the cell
    // bound saturates.
    (
        3,
        "b762016b330d71f89f1dac72066adaa9563d923a4e191747aec87c0011a9c605",
    ),
    // `CamEngine::profile`, the machine profile and post a qualification
    // step is keyed to, and `JobManifest::machine_profile_digest`, which
    // compile now calls. No output of a run changed.
    (
        4,
        "d61ef3ebcd46dfb2f8e8c8866bb93bd9cc88e85729f1bf339d97e4643f681f77",
    ),
    // Every release gate failure names its condition (`gate.rs`): the
    // condition field and the posted dialect and release record kinds.
    // No output of a run changed.
    (
        5,
        "f26d455991683984fb5afe5764d59225d35b1b02566d08458bac734e1e96ecd5",
    ),
    // `CamEngine::post` and `CamEngine::release`, which make the program
    // again in memory and run the gate on it, and the stock size `read`
    // gives. No output of a run changed.
    (
        6,
        "1a12d6159c6a4db8d69b8404eac02a43b2915ebd6c443839c9381240ba811ded",
    ),
    // In-place VerificationSession with tight axial AABB, Z-aligned fast path,
    // PreparedTransform hoisting, shared Stage 5/8 grids, zero-alloc compile
    // validation, exact exponent-normalized refined_bounds, oriented RoundBar
    // tolerance floor, and peak-velocity rotary move duration bound. Before
    // release: refined volumes on grids that mix compact and wide axes, a
    // fresh stock id for every clone, and a bare CR at the end of a program
    // refused again.
    (
        7,
        "5bb7532e11aec4e3f7a61e1d76e52419697bb048371673985fc73cb6bbffdec1",
    ),
    // The ISO RS-274 post has no rotation, tilted-plane or tool-centre-point
    // command, so compile refuses a work offset that turns the part, and the
    // post and the reader each refuse a pose with a rotary away from 0.
    // Jobs that ran before are unchanged; the refused ones would have cut
    // the unturned path.
    (
        8,
        "3cd599e74baee47d3f699d3b6e9947b817edd1fdd10410c0f8ac03efb7e30319",
    ),
    // Compile refuses operations that use more than one tool when the
    // dialect does not use tool length compensation: without G43 every tool
    // after the first would cut off by the difference in gauge length.
    (
        9,
        "ce7302e0d455a6085ee766e154a8f0ab8410890109ef8c6400198936f7d05426",
    ),
    // Compile caps a rectangular pocket's stepover at 0.85 of the cutter's
    // certain floor diameter: the rings have square corners, and above about
    // 0.8536 two rings leave an uncut pin at each corner no link crosses.
    // Plans of jobs that compiled before are unchanged.
    (
        10,
        "73f61bf7e8eb8670bafa773fbc7cc7faeb2f536b6e9cca2231232b148ea2c7f8",
    ),
    // The dialect declares a safe retract machine Z, with no default. The
    // plan ends each operation before a tool change or the program end with
    // a retract to it, the post writes it as G53 G00 Z, the reader refuses a
    // spindle stop, a tool length cancel, a tool change or the end without
    // it, and the stock and collision checks follow it. Jobs whose dialect
    // has no safe retract height are refused at compile.
    (
        11,
        "8753ab9a06e9a2205971ddb12f52e22a0e2da6fc3f9db87de431467c6ca8f3f1",
    ),
    // Rapids are checked over the whole box between their ends unless the
    // dialect declares interpolated rapids. After each tool change the post
    // writes G53 G00 Z to the safe machine Z, G00 X Y over home and G00 Z
    // down; the reader requires that approach, and verification checks the
    // new tool anywhere in the travel at or above the safe machine Z, then
    // the descent to home.
    (
        12,
        "777058f82df82839619609fa13050cba6b207baa3eec04db1943e68ef2a74305",
    ),
    // The reader turns words into axis positions with its own linear model
    // of the declared axes and times moves itself, sharing neither the
    // planner's pose solver nor its move timing.
    (
        13,
        "a3b8316cbaa072c53ab959e9fe9452e42b9288eecb20efd632d6c0a9b2c50f90",
    ),
    // The verifier has one check loop for cuts and traverses, with or without a
    // session. A rapid lift along a tilted tool out of its cut is no longer
    // refused for binary64 rounding of the joint positions. A straight cut with
    // the tool along Z removes its whole slot, however few its subdivisions,
    // also on a table or head that turns about Z, so the possible stock volume
    // of a run can be smaller than before. A milling cutter leaves each finished
    // level at feed, off the wall and up to the retract plane, before the rapid;
    // one that ends clear of the blank still lifts in a rapid. Plans of drills
    // and of such faces are unchanged.
    (
        14,
        "77ba41c75cb480b85924999ba70be57865fc258643e922851a885ccafeac5d06",
    ),
    // The profile a qualification step is keyed to carries a digest of every
    // controller setting but the work coordinate. The setup sheet prints what
    // the controller's work offset register must hold, how the program takes
    // tool length, the safe retract height, the rapid setting and the home
    // position. Compile refuses a speed, feed or floor height with more
    // decimals than the program has. No output of a run that compiles
    // changes.
    (
        15,
        "6f55640f76f58843e7227cf49f1fcde5968c9c66c5ef279197adf4a3ae0542b6",
    ),
    // The program is right whatever a control does with the tool length
    // offset at a G53 move: G49 cancels it on that block, and G43 H turns it
    // on again on the next block that moves Z in work coordinates. The modal
    // state is written again after every tool change. The reader runs the
    // offset both ways and refuses a program whose height depends on it.
    // Compile and the reader refuse axes that are not named X, Y and Z or
    // that move the tool another way than their words say. The reader
    // refuses a position or feed with no decimal point.
    // A plunge or drill feed above the cutting feed is no longer a finding.
    // Compile refuses a control point above the tip. It caps the stepover of a contour with more than one
    // pass as a pocket's, and a face's at the flat of the cutter.
    // Power and torque take in the edge force a material declares, in sideways
    // cuts, drilling and plunging, and the peak force prices every tooth at its
    // own chip. A corner radius, a taper or a ball end is priced length by
    // length of its edge, each at its own radius, chip and lean.
    // The width and depth of cut behind the power, torque and deflection
    // checks are those of the metal the planned moves meet over the declared
    // stock, not the declared stepover, and moves straight down are checked
    // for power and torque.
    // Structural sections run from the tip up to the holder face and must
    // reach it. A list that does not say which end it starts from is checked
    // in the worse of the two orders.
    // Planning refuses to send a tool straight down into metal unless it is
    // declared to cut at its centre or its edges run to a point.
    // Programs are post version 0.2.0, and compile refuses a dialect that
    // names another. A move shorter than the program can write is not
    // planned, and a plunge that starts that little beside its end is still
    // judged as straight down.
    // The metal the moves meet is found once a run, not again in the work
    // estimate, which counts what finding it will take instead.
    // `CamEngine::check_marked` reads the program saved for a qualification
    // step back and compares its moves with the plan.
    (
        16,
        "72a84d9f02d4b38497f3cd19af7b9122d5e638ee666f1ef53373c248ce80f8a4",
    ),
];

/// The engine revision in force: the last entry of [`ENGINE_REVISIONS`].
pub const ENGINE_REVISION: u32 = ENGINE_REVISIONS[ENGINE_REVISIONS.len() - 1].0;

/// The source digest of the engine: each file's path, length and bytes, in
/// path order. Paths are relative and use forward slashes, and this file is
/// left out, so adding a revision does not change the digest it records.
pub fn source_digest(files: &[(String, Vec<u8>)]) -> Digest {
    let mut sorted: Vec<&(String, Vec<u8>)> = files
        .iter()
        .filter(|(path, _)| !path.ends_with("harness-cam/src/engine_revision.rs"))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut all = Vec::new();
    for (path, bytes) in sorted {
        all.extend_from_slice(path.as_bytes());
        all.push(0);
        all.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        all.extend_from_slice(bytes);
    }
    Digest::of(&all)
}

/// Whether `digest` is the source the latest revision names.
pub fn is_current(digest: &Digest) -> bool {
    ENGINE_REVISIONS
        .last()
        .is_some_and(|&(_, recorded)| recorded == digest.as_str())
}
