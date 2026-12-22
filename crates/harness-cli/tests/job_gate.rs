//! What must not pass the release gate, driven through `lsh` on the real
//! engine: each test starts from a job with every record in place and
//! changes one thing (docs/21-jobs-and-setup-sheets.md, the release gate).

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{
    gate, import_and_run_file, needed, qualify_all, refused_for, release, release_job,
    release_workspace, Lsh,
};
use serde_json::json;

/// The release fixture's job, run, qualified, approved and shown to pass.
fn passing(lsh: &Lsh) -> (String, String) {
    let revision = release_workspace(lsh);
    let result = import_and_run_file(lsh, &release_job("plate-op1", &revision));
    qualify_all(lsh, &result);
    lsh.ok("acme", &["job", "approve", &result]);
    assert_eq!(gate(lsh, &result)["passed"], true);
    (revision, result)
}

#[test]
fn steps_recorded_with_other_controller_settings_do_not_qualify_a_job() {
    let lsh = Lsh::new();
    let (revision, _) = passing(&lsh);
    // Each job file names the same profile, dialect and post as the qualified one.
    for (id, field, value, words) in [
        (
            "no-comp",
            "use_tool_length_comp",
            json!(false),
            "tool length compensation (used there, not used here)",
        ),
        (
            "rapids",
            "rapid_motion",
            json!("interpolated"),
            "rapid motion (not given there, interpolated here)",
        ),
        (
            "retract",
            "safe_retract_machine_z_mm",
            json!(60.0),
            "safe retract height (118.0 there, 60.0 here)",
        ),
        (
            "decimals",
            "linear_decimals",
            json!(3),
            "linear decimals (4 there, 3 here)",
        ),
    ] {
        let mut file = release_job(id, &revision);
        file["manifest"]["dialect"][field] = value;
        let result = import_and_run_file(&lsh, &file);
        lsh.ok("acme", &["job", "approve", &result]);
        refused_for(
            &lsh,
            &result,
            &format!("0 of 4 qualification steps are recorded for shop machine mill-1 with profile mill-3x-v1 version 1.0.0 and post iso-rs274-g54 0.1.0; step 1 is next. Steps recorded for the same profile and post do not count, because what the machine was qualified with differs: {words}."),
        );
    }
    let mut file = release_job("nose", &revision);
    file["spindle_nose_mm"][1]["radius_mm"] = json!(30.0);
    let result = import_and_run_file(&lsh, &file);
    lsh.ok("acme", &["job", "approve", &result]);
    refused_for(&lsh, &result, "differs: spindle nose outline.");
    // Another work coordinate is the job's own choice, not a setting.
    let mut file = release_job("g57", &revision);
    file["manifest"]["dialect"]["work_coordinate_code"] = json!("G57");
    let result = import_and_run_file(&lsh, &file);
    lsh.ok("acme", &["job", "approve", &result]);
    release(&lsh, &result);
}

#[test]
fn a_rapid_that_may_hit_a_clamp_is_not_released_by_naming_another_rapid_motion() {
    let lsh = Lsh::new();
    let (revision, _) = passing(&lsh);
    // The rear jaw stands in the box of the first rapid, off its straight line.
    let clamp = |id: &str, motion: Option<&str>| {
        let mut file = release_job(id, &revision);
        file["manifest"]["home_position_part_mm"] = json!([60.0, 60.0, 35.0]);
        file["manifest"]["fixtures"][1]["min_mm"] = json!([-30.0, 45.0, -5.0]);
        file["manifest"]["fixtures"][1]["max_mm"] = json!([0.0, 70.0, 40.0]);
        if let Some(motion) = motion {
            file["manifest"]["dialect"]["rapid_motion"] = json!(motion);
        }
        let result = import_and_run_file(&lsh, &file);
        lsh.ok("acme", &["job", "approve", &result]);
        needed(&gate(&lsh, &result))
    };
    let blocked = clamp("clamp", None);
    assert!(
        blocked[0].starts_with("Condition 4"),
        "a possible collision: {blocked:#?}"
    );
    let named = clamp("clamp-straight", Some("interpolated"));
    assert_eq!(named.len(), 1, "{named:#?}");
    assert!(named[0].starts_with("Condition 6"), "{named:#?}");
}
