//! The engine the hub calls (`LocalCamEngine`), on the real pipeline: the
//! resolved manifest's hash is its compiled digest, the hub reads the same
//! findings and facts from the stored reports as the engine gives, the
//! engine revision names its source, and the sample job files `lsh` and the
//! Mac app use are current.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use harness_cam::engine_revision::{is_current, source_digest};
use harness_cam::{JobManifest, LocalCamEngine, StockBlankShape, ENGINE_REVISION};
use harness_core::canonical;
use harness_core::ids::{ActorId, Digest, PartId};
use harness_core::job::reports::derive;
use harness_core::job::{CamEngine, EngineRun, JobFile, LibraryTool, Stage};
use harness_core::research::ResearchState;
use harness_core::revision::RevisionContent;
use harness_core::tooling::{ToolingEnv, ToolingEvent, ToolingState};
use harness_core::{CutterId, HolderId, ToolAssemblyId};
use harness_kinematics::Vec3;
use serde_json::{json, Value};

/// The library the job fixtures name: one 10 mm end mill, em10-a, measured.
/// `lsh`'s end-to-end test records the same through the hub.
fn library() -> ToolingState {
    let profiles = BTreeMap::new();
    let artifacts = BTreeMap::new();
    let research = ResearchState::default();
    let env = ToolingEnv {
        machine_profiles: &profiles,
        artifacts: &artifacts,
        research: &research,
    };
    let cutter: harness_core::tooling::CutterSpec =
        serde_json::from_value(fixture_records()["cutter"].clone()).unwrap();
    let holder: harness_core::tooling::HolderSpec =
        serde_json::from_value(fixture_records()["holder"].clone()).unwrap();
    let assembly: harness_core::tooling::AssemblySpec =
        serde_json::from_value(fixture_records()["assembly"].clone()).unwrap();
    let records = [
        ToolingEvent::CutterDefined {
            cutter: CutterId::parse("em10").unwrap(),
            digest: canonical::digest(&cutter).unwrap(),
            spec: cutter,
        },
        ToolingEvent::HolderDefined {
            holder: HolderId::parse("bt30-er").unwrap(),
            digest: canonical::digest(&holder).unwrap(),
            spec: holder,
        },
        ToolingEvent::Assembled {
            assembly: ToolAssemblyId::parse("em10-a").unwrap(),
            digest: canonical::digest(&assembly).unwrap(),
            spec: assembly,
        },
        ToolingEvent::Measured {
            assembly: ToolAssemblyId::parse("em10-a").unwrap(),
            measurement: serde_json::from_value(fixture_records()["measurement"].clone()).unwrap(),
        },
    ];
    let mut state = ToolingState::default();
    let actor = ActorId::parse("mario").unwrap();
    for record in &records {
        state.check(record, &env).unwrap();
        state.apply(record, &actor, 1).unwrap();
    }
    state
}

/// The shop records behind the fixtures, as `lsh` takes them.
fn fixture_records() -> Value {
    json!({
        "cutter": {"kind": "flat", "diameter_mm": 10.0, "shank_diameter_mm": 10.0, "flutes": 3,
                   "cutting_length_mm": 22.0, "overall_length_mm": 75.0, "substrate": "carbide"},
        "holder": {"kind": "collet_chuck", "interface": "BT30", "clamp_min_mm": 6.0,
                   "clamp_max_mm": 12.0, "projection_mm": 40.0, "min_grip_mm": 20.0,
                   "body": [{"z_mm": 0.0, "radius_mm": 12.0}, {"z_mm": 40.0, "radius_mm": 16.0}]},
        "assembly": {"cutter": "em10", "serial": "em10-001", "holder": "bt30-er",
                     "stick_out_mm": 35.0, "gauge_tolerance_mm": 0.05,
                     "diameter_tolerance_mm": 0.02},
        "measurement": {"gauge_length_mm": 75.01, "diameter_mm": 9.995,
                        "method": "presetter", "instrument": "presetter PS-1"}
    })
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../harness-cli/tests/fixtures")
}

/// The geometry the fixture revision holds: a stand-in file.
const GEOMETRY: &[u8] =
    b"Face plate, 40 x 30 x 10 mm, 6061-T6. Stand-in geometry for the job fixtures.\n";

/// The revision `lsh` records for part "plate" with that geometry.
fn fixture_revision() -> Digest {
    RevisionContent {
        part: PartId::parse("plate").unwrap(),
        parent: None,
        artifacts: BTreeMap::from([("geometry".to_owned(), Digest::of(GEOMETRY))]),
        material: Some("6061-T6".into()),
        quantity: Some(1),
        units: BTreeMap::new(),
    }
    .id()
    .unwrap()
}

/// The sample facing job with its tool taken from the library as em10-a.
fn library_manifest(revision: Digest) -> JobManifest {
    let mut manifest = common::sample_facing_manifest();
    manifest.revision = revision;
    manifest.tools.clear();
    for op in &mut manifest.operations {
        op.tool_record_id = "em10-a".into();
    }
    manifest
}

fn sections() -> Value {
    json!([{"length_mm": 35.0, "diameter_mm": 8.0, "youngs_modulus_gpa": 600.0, "poissons_ratio": 0.22}])
}

fn job_file(manifest: &JobManifest) -> Value {
    json!({
        "format": "lightspeed-job-1",
        "machine": "mill-1",
        "spindle_nose_mm": [{"z_mm": 0.0, "radius_mm": 24.0}, {"z_mm": 20.0, "radius_mm": 24.0}],
        "library_tools": [{"assembly": "em10-a", "station": 1, "structural_sections": sections()}],
        "manifest": manifest,
    })
}

/// Resolves a job file against [`library`] as the hub does.
fn resolve(file: &Value) -> (Vec<u8>, JobFile) {
    let file = JobFile::parse(&serde_json::to_vec(file).unwrap()).unwrap();
    let state = library();
    let nose = file.spindle_nose.clone().unwrap();
    let tools: Vec<LibraryTool> = file
        .library_tools
        .iter()
        .map(|spec| LibraryTool {
            record_id: spec.assembly.to_string(),
            station: spec.station,
            tool: {
                let mut tool = state.engine_tool(&spec.assembly, &nose).unwrap();
                tool.centre_cutting = tool.centre_cutting.or(spec.centre_cutting);
                tool
            },
            structural_sections: spec.structural_sections.clone(),
            structural_sections_from: spec.structural_sections_from,
        })
        .collect();
    let resolved = LocalCamEngine.resolve(&file.manifest, &tools).unwrap();
    (resolved, file)
}

fn hub_reading(manifest: &Digest, run: &EngineRun) -> harness_core::job::reports::Derived {
    derive(manifest, run.program_digest.as_ref(), &run.outputs()).unwrap()
}

fn passing_fixture() -> Value {
    job_file(&library_manifest(fixture_revision()))
}

/// The same job on a spindle too weak for the cut.
fn failing_fixture() -> Value {
    let mut manifest = library_manifest(fixture_revision());
    manifest.job_id = "job-face-plate-weak".into();
    manifest.spindle_limits.max_power_kw = 0.05;
    job_file(&manifest)
}

/// The STEP file of the release fixtures, `job-plate.step` itself: the
/// finished face plate, a box 40 x 30 x 10 mm centred on the origin
/// (written by Open CASCADE's STEP writer), so the geometry inspection of
/// the revision passes and the inspected part fits the sample job's
/// finished part envelope.
const STEP: &[u8] = include_bytes!("../../harness-cli/tests/fixtures/job-plate.step");

/// The revision `lsh` records for part "plate" with that STEP file.
fn step_revision() -> Digest {
    RevisionContent {
        part: PartId::parse("plate").unwrap(),
        parent: None,
        artifacts: BTreeMap::from([("geometry".to_owned(), Digest::of(STEP))]),
        material: Some("6061-T6".into()),
        quantity: Some(1),
        units: BTreeMap::new(),
    }
    .id()
    .unwrap()
}

/// The job a CLI test drives from import to release.
fn release_fixture() -> Value {
    let mut manifest = library_manifest(step_revision());
    manifest.job_id = "job-face-plate-release".into();
    job_file(&manifest)
}

/// The same job with its tool typed in the manifest rather than taken from
/// the library. It runs, but condition 7 always fails for it, so the gate
/// never passes and export is always refused.
fn typed_tool_fixture() -> Value {
    let mut manifest = common::sample_facing_manifest();
    manifest.revision = step_revision();
    manifest.job_id = "job-face-plate-typed".into();
    json!({
        "format": "lightspeed-job-1",
        "machine": "mill-1",
        "manifest": manifest,
    })
}

/// The records the release fixtures need besides the tool library: the shop
/// machine (the sample profile's axes span X 300, Y 300 and Z 240 mm), the
/// stock and fixtures the manifest names, and a sourcing policy naming the
/// approver.
fn release_records() -> Value {
    json!({
        "machine_profile": {"name": "mill-1", "travel_mm": [400, 300, 300], "materials": ["6061-T6"],
                            "tools": [{"diameter_mm": 10, "reach_mm": 30}]},
        "capacity": {"changer": "automatic", "stations": 6, "spindle_interface": "BT30"},
        "stock": {"stock-al6061-40x30x12": {"material": "6061-T6",
                                            "shape": {"kind": "box", "size_mm": [40, 30, 12]}}},
        "fixtures": {"vise-jaw-front": {"kind": "vise", "description": "Vise jaw, 100 mm machine vise"},
                     "vise-jaw-rear": {"kind": "vise", "description": "Vise jaw, 100 mm machine vise"}},
        "policy": {"offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"],
                   "fx": {"USD": {"nzd_per_unit": "1.6", "source": "bank rate sheet", "as_of": "2026-12-02"}}}
    })
}

#[test]
fn the_engine_runs_a_library_job_and_the_hub_reads_the_same_findings_and_facts() {
    let (resolved, file) = resolve(&passing_fixture());
    let summary = LocalCamEngine.read(&file.manifest).unwrap();
    assert_eq!(summary.job_id, "job-face-plate-01");
    assert!(summary.typed_tools.is_empty());
    assert_eq!(summary.divisions, [16, 12, 6]);
    let manifest: JobManifest = serde_json::from_slice(&resolved).unwrap();
    let compiled = manifest.compile().unwrap();
    // The plain hash of the resolved bytes names the compiled manifest.
    assert_eq!(&Digest::of(&resolved), compiled.digest());
    assert_eq!(manifest.tools[0].record_id, "em10-a");
    assert_eq!(manifest.tools[0].tool_number, 1);
    assert_eq!(manifest.tools[0].settings.measured_gauge_mm, Some(75.01));
    assert_eq!(manifest.tools[0].structural_sections.len(), 1);

    let run = LocalCamEngine.run(&resolved).unwrap();
    assert_eq!(run.stopped, None);
    assert!(run.findings.is_empty(), "{:#?}", run.findings);
    assert!(run.facts.all_passed(), "{:?}", run.facts);
    let read = hub_reading(&Digest::of(&resolved), &run);
    assert_eq!(read.findings, run.findings);
    assert_eq!(read.facts, run.facts);
    assert!(read.digests.program.is_some());
    assert_eq!(run.operations[0]["id"], "op1-face-top");
    assert!(run.operations[0]["time"]["value"].as_f64().unwrap() > 0.0);
    // The same inputs give the same reports, byte for byte.
    assert_eq!(LocalCamEngine.run(&resolved).unwrap(), run);
}

#[test]
fn a_spindle_too_weak_for_the_cut_gives_a_blocking_finding_the_hub_also_reads() {
    let (resolved, _) = resolve(&failing_fixture());
    let run = LocalCamEngine.run(&resolved).unwrap();
    assert_eq!(run.stopped, None);
    let codes: Vec<(&str, &str)> = run
        .findings
        .iter()
        .map(|f| (f.severity.as_str(), f.code.as_str()))
        .collect();
    assert!(
        codes.contains(&("blocking", "spindle_power_exceeded")),
        "{codes:?}"
    );
    let read = hub_reading(&Digest::of(&resolved), &run);
    assert_eq!(read.findings, run.findings);
    assert_eq!(read.facts, run.facts);
}

#[test]
fn the_profile_a_qualification_is_keyed_to_is_the_one_compile_gives() {
    let (resolved, _) = resolve(&passing_fixture());
    let manifest: JobManifest = serde_json::from_slice(&resolved).unwrap();
    let compiled = manifest.compile().unwrap();
    let profile = LocalCamEngine.profile(&resolved).unwrap();
    // The release gate compares a qualification's profile digest with the
    // compiled manifest's, so the two must be the same digest.
    assert_eq!(
        &profile.machine_profile_digest,
        compiled.machine_profile_digest()
    );
    assert_eq!(profile.machine_profile_id, manifest.machine_profile_id);
    assert_eq!(
        profile.machine_profile_version,
        manifest.machine_profile_version
    );
    assert_eq!(profile.dialect_id, manifest.dialect.dialect_id);
    assert_eq!(profile.post_version, manifest.dialect.post_version);
    // Weaker spindle limits are a different profile digest, so a
    // qualification of one does not count for the other.
    let (weak, _) = resolve(&failing_fixture());
    assert_ne!(
        LocalCamEngine
            .profile(&weak)
            .unwrap()
            .machine_profile_digest,
        profile.machine_profile_digest
    );
    assert!(LocalCamEngine.profile(b"{\"job_id\": 1}").is_err());
}

#[test]
fn a_manifest_that_does_not_compile_stops_at_compile_with_its_reason() {
    let mut manifest = library_manifest(fixture_revision());
    manifest.spindle_limits.min_rpm = 50_000.0;
    let (resolved, _) = resolve(&job_file(&manifest));
    let run = LocalCamEngine.run(&resolved).unwrap();
    let stopped = run.stopped.unwrap();
    assert_eq!(stopped.stage, Stage::Compile);
    assert!(stopped.error.contains("spindle"), "{}", stopped.error);
    assert!(run.plan.is_none() && run.program_digest.is_none());
    // A manifest the engine cannot read at all is an error, not a stage.
    assert!(LocalCamEngine.read(b"{\"job_id\": 1}").is_err());
}

#[test]
fn the_estimate_bounds_the_grid_and_counts_the_moves() {
    let (resolved, _) = resolve(&passing_fixture());
    let estimate = LocalCamEngine.estimate(&resolved).unwrap().unwrap();
    assert!(estimate.cells >= 16 * 12 * 6, "{estimate:?}");
    assert!(estimate.cells <= 1 << 22);
    assert!(estimate.moves > 0);
    assert_eq!(estimate.subdivisions, 32);
}

#[test]
fn a_refined_cell_too_small_to_count_gives_the_largest_bound_and_no_overflow() {
    let mut manifest = library_manifest(fixture_revision());
    // Positive, so it passes the guard, and so small the fine cell count
    // is finite but past u64::MAX.
    manifest.stock.refinement = Some(harness_cam::TargetRefinementSpec {
        band_mm: 1.0,
        max_cell_mm: 1e-300,
    });
    let (resolved, _) = resolve(&job_file(&manifest));
    // Compile refuses the refined grid, so there is no estimate; the cell
    // bound before compile must not overflow on the way.
    assert_eq!(LocalCamEngine.estimate(&resolved).unwrap(), None);
}

/// Runs the estimate on its own thread, so a run that tries to plan a huge
/// job fails the test instead of hanging it.
fn estimate_in_time(resolved: Vec<u8>) -> harness_core::job::WorkEstimate {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(LocalCamEngine.estimate(&resolved));
    });
    rx.recv_timeout(std::time::Duration::from_secs(20))
        .expect("the estimate should not plan a job this large")
        .unwrap()
        .expect("the job compiles")
}

#[test]
fn a_job_too_large_to_plan_is_estimated_over_the_work_cap_without_planning() {
    for (stepover, stepdown) in [(1e-5, 1.0), (5.0, 1e-5)] {
        let mut manifest = library_manifest(fixture_revision());
        if let harness_cam::Strategy3Axis::Face {
            stepover_mm,
            max_stepdown_mm,
            ..
        } = &mut manifest.operations[0].strategy
        {
            *stepover_mm = stepover;
            *max_stepdown_mm = stepdown;
        }
        let (resolved, _) = resolve(&job_file(&manifest));
        let estimate = estimate_in_time(resolved);
        // Millions of moves: the bound, not a plan.
        assert!(estimate.moves > 1_000_000, "{estimate:?}");
        assert!(
            estimate.work() > harness_core::job::WORK_CAP,
            "{estimate:?}"
        );
    }
    // The sample job is planned as before, and its moves are the plan's.
    let (resolved, _) = resolve(&passing_fixture());
    let estimate = estimate_in_time(resolved.clone());
    let run = LocalCamEngine.run(&resolved).unwrap();
    let plan: harness_cam::PlannedJob = serde_json::from_slice(&run.plan.unwrap()).unwrap();
    let planned: usize = plan.operations.iter().map(|op| op.moves.len()).sum();
    assert_eq!(estimate.moves, planned as u64);
    let manifest: JobManifest = serde_json::from_slice(&resolved).unwrap();
    let bound = harness_cam::move_bound(&manifest.compile().unwrap());
    assert!(bound >= planned as f64, "{bound} < {planned}");
}

/// Passes so close together that every point is measured from thousands of
/// cuts take far longer to follow through the metal than to run through the
/// stock grid. That is worked out before the run does it, counted against the
/// work cap, and small for a step-over a person would choose.
#[test]
fn finding_the_metal_between_close_passes_counts_against_the_work_cap() {
    let estimate = |stepover: f64| {
        let mut manifest = library_manifest(fixture_revision());
        manifest.stock.refinement = None;
        if let harness_cam::Strategy3Axis::Face { stepover_mm, .. } =
            &mut manifest.operations[0].strategy
        {
            *stepover_mm = stepover;
        }
        let (resolved, _) = resolve(&job_file(&manifest));
        estimate_in_time(resolved)
    };
    let cap = harness_core::job::WORK_CAP;
    let usual = estimate(5.0);
    assert!(usual.metal > 0, "{usual:?}");
    assert!((usual.metal as f64) < 1e-4 * cap, "{usual:?}");
    // 0.001 mm typed for 1 mm: the grid's part alone would let it run.
    let close = estimate(0.001);
    assert!(close.simulation() < 0.1 * cap, "{close:?}");
    assert!(close.work() > cap, "{close:?}");
    // Twice as close is twice the passes, each near twice the cuts.
    let (one, two) = (estimate(0.02), estimate(0.01));
    let grown = two.metal as f64 / one.metal as f64;
    assert!((3.0..4.5).contains(&grown), "{grown}");
    assert!(two.work() < cap, "{two:?}");
}

fn source_files(crate_dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
    let mut stack = vec![crate_dir.join("src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let relative = path.strip_prefix(crate_dir).unwrap();
                let name = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((format!("{prefix}/{name}"), std::fs::read(&path).unwrap()));
            }
        }
    }
}

#[test]
fn engine_revision_names_the_source() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in ["harness-cam", "harness-cutting", "harness-kinematics"] {
        source_files(&crates.join(name), name, &mut files);
    }
    assert!(files.len() > 10);
    let digest = source_digest(&files);
    assert!(
        is_current(&digest),
        "The engine source changed. Add revision {} to ENGINE_REVISIONS in \
         crates/harness-cam/src/engine_revision.rs with digest {digest}.",
        ENGINE_REVISION + 1
    );
    // Revision numbers rise strictly and no digest appears twice.
    let revisions = harness_cam::engine_revision::ENGINE_REVISIONS;
    assert!(revisions.windows(2).all(|pair| pair[0].0 < pair[1].0));
    let digests: std::collections::BTreeSet<&str> = revisions.iter().map(|r| r.1).collect();
    assert_eq!(digests.len(), revisions.len());
    assert_eq!(revisions.last().map(|r| r.0), Some(ENGINE_REVISION));
    // The checker itself: order does not matter, and the revision file is left out.
    let mut shuffled = files.clone();
    shuffled.reverse();
    shuffled.push((
        "harness-cam/src/engine_revision.rs".into(),
        b"anything".to_vec(),
    ));
    assert_eq!(source_digest(&shuffled), digest);
    shuffled[0].1.push(b' ');
    assert_ne!(source_digest(&shuffled), digest);
    let nested = files
        .iter()
        .position(|(path, _)| path.starts_with("harness-kinematics/src/stock/"))
        .expect("a file in a subfolder is hashed");
    let mut changed = files.clone();
    changed[nested].1.push(b'\n');
    assert_ne!(source_digest(&changed), digest);
}

/// Writes the job fixtures when LSH_WRITE_FIXTURES is set; otherwise checks
/// the files on disk are what this test would write.
#[test]
fn the_job_fixtures_are_current() {
    let dir = fixtures_dir();
    let files = [
        ("job-face-plate.json", passing_fixture()),
        ("job-face-plate-weak-spindle.json", failing_fixture()),
        ("job-shop-records.json", fixture_records()),
        ("job-face-plate-release.json", release_fixture()),
        ("job-face-plate-typed-tool.json", typed_tool_fixture()),
        ("job-release-records.json", release_records()),
    ];
    let write = std::env::var_os("LSH_WRITE_FIXTURES").is_some();
    // job-plate.step is the STEP source itself, so only the text is written.
    let geometry = dir.join("job-plate-geometry.txt");
    if write {
        std::fs::write(&geometry, GEOMETRY).unwrap();
    }
    assert_eq!(
        std::fs::read(&geometry).unwrap(),
        GEOMETRY,
        "job-plate-geometry.txt is out of date: run this test with LSH_WRITE_FIXTURES=1"
    );
    for (name, value) in files {
        let path = dir.join(name);
        if write {
            let mut text = serde_json::to_string_pretty(&value).unwrap();
            text.push('\n');
            std::fs::write(&path, text).unwrap();
        }
        let on_disk: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            on_disk, value,
            "{name} is out of date: run this test with LSH_WRITE_FIXTURES=1"
        );
    }
}

/// Times release-build runs of the sample job scaled up, to set the work cap
/// in harness-core. Run with:
/// `cargo test --release -p harness-cam --test engine -- --ignored --nocapture measure_the_work_cap`
#[test]
#[ignore = "timing measurement, run by hand in release"]
fn measure_the_work_cap() {
    for (scale, divisions, subdivisions, stepover) in [
        (1.0, [16, 12, 6], 32, 5.0),
        (2.5, [100, 75, 30], 32, 5.0),
        (2.5, [160, 120, 48], 32, 5.0),
        (2.5, [160, 120, 48], 32, 2.0),
        (2.5, [160, 120, 48], 64, 1.0),
    ] {
        let mut manifest = library_manifest(fixture_revision());
        let blank = [Vec3(0.0, 0.0, 0.0), Vec3(40.0 * scale, 30.0 * scale, 12.0)];
        if let StockBlankShape::Box { inner, outer } = &mut manifest.stock.shape {
            *inner = blank;
            *outer = blank;
        }
        manifest.stock.divisions = divisions;
        if let harness_cam::Strategy3Axis::Face {
            max_xy_mm,
            stepover_mm,
            ..
        } = &mut manifest.operations[0].strategy
        {
            *max_xy_mm = [40.0 * scale, 30.0 * scale];
            *stepover_mm = stepover;
        }
        manifest.verification_subdivisions = subdivisions;
        let (resolved, _) = resolve(&job_file(&manifest));
        let Some(estimate) = LocalCamEngine.estimate(&resolved).unwrap() else {
            println!("scale {scale} {divisions:?}: does not compile or plan");
            continue;
        };
        let work = estimate.work();
        let start = Instant::now();
        let run = LocalCamEngine.run(&resolved).unwrap();
        println!(
            "scale {scale} {divisions:?}: cells {} moves {} subdivisions {} work {work:.2e} took {:.1} s, stopped {:?}",
            estimate.cells,
            estimate.moves,
            estimate.subdivisions,
            start.elapsed().as_secs_f64(),
            run.stopped.map(|s| s.stage)
        );
    }
}

/// The resolved manifest and its stored plan, as the hub holds them.
fn planned(file: &Value) -> (Vec<u8>, Vec<u8>, harness_cam::PlannedJob) {
    let (resolved, _) = resolve(file);
    let manifest: JobManifest = serde_json::from_slice(&resolved).unwrap();
    let plan = harness_cam::plan_job(&manifest.compile().unwrap()).unwrap();
    (resolved, serde_json::to_vec(&plan).unwrap(), plan)
}

fn setting<'a>(operation: &'a Value, label: &str) -> &'a str {
    operation["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["label"] == label)
        .unwrap_or_else(|| panic!("no {label} row in {operation:#}"))["value"]
        .as_str()
        .unwrap()
}

#[test]
fn the_setup_sheet_has_the_fixture_jobs_stock_work_zero_fixtures_tools_and_operations() {
    let (resolved, plan_bytes, plan) = planned(&passing_fixture());
    let sheet = LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap();

    // Stock: the 40 by 30 by 12 mm box, beside the manifest's cutting material.
    let stock = &sheet["stock"];
    assert_eq!(stock["record_id"], "stock-al6061-40x30x12");
    assert_eq!(stock["shape"], "box");
    let size: Vec<f64> = stock["size"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["value"].as_f64().unwrap())
        .collect();
    assert_eq!(size, [40.0, 30.0, 12.0]);
    assert_eq!(stock["size_text"], "40 by 30 by 12 mm");
    assert_eq!(stock["inner_text"], Value::Null);
    assert_eq!(sheet["cutting_material"], "6061-T6");

    // Work zero: what G54 must hold, the gauge line's 90 mm below the
    // planned origin; the origin's own place, with what it is measured from;
    // and the part origin on the stock's lower corner.
    let zero = &sheet["work_zero"];
    assert_eq!(zero["code"], "G54");
    assert_eq!(zero["frame"], "machine");
    assert_eq!(zero["register"]["text"], "G54 X 0 Y 0 Z -90 mm");
    assert!(zero["register"]["assumes"]
        .as_str()
        .unwrap()
        .contains("each tool length offset H is that tool's length from the gauge line"));
    assert_eq!(
        zero["place_text"],
        "The part origin is planned at X 0 Y 0 Z 0 mm, measured in the machine's frame, where the gauge line is at X 0 Y 0 Z 90 mm when every axis reads 0."
    );
    assert_eq!(zero["origin_text"], "X 0 Y 0 Z 0 mm");
    assert_eq!(zero["x_axis_text"], "(1, 0, 0)");
    assert_eq!(zero["z_axis_text"], "(0, 0, 1)");
    assert!(
        zero["rule"].as_str().unwrap().starts_with(
            "Probe G54 and compare the controller's G54 register with the values above. If they differ, do not run"
        ),
        "{zero:#}"
    );
    let origin = &zero["part_origin"];
    assert_eq!(origin["at_lower_corner"], true);
    assert_eq!(
        origin["text"],
        "The part origin (X0 Y0 Z0) is at the stock's lower corner: minimum X, minimum Y and minimum Z."
    );
    assert_eq!(origin["from_stock_min"][2]["value"], 0.0);

    // Fixtures: the two vise jaws in the part frame, named, and converted
    // through the identity offset to the same corners.
    let fixtures = sheet["fixtures"].as_array().unwrap();
    assert_eq!(fixtures.len(), 2);
    assert_eq!(fixtures[0]["record_id"], "vise-jaw-front");
    assert_eq!(fixtures[0]["frame"], "part");
    assert_eq!(fixtures[0]["frame_text"], "Part (from the part origin)");
    assert_eq!(fixtures[0]["min_text"], "X -5 Y -12 Z -5 mm");
    assert_eq!(fixtures[0]["max_text"], "X 45 Y 0 Z 7 mm");
    assert_eq!(fixtures[1]["min_text"], "X -5 Y 30 Z -5 mm");
    assert_eq!(fixtures[1]["max_text"], "X 45 Y 42 Z 7 mm");
    assert_eq!(fixtures[0]["converted"]["frame"], "machine");
    assert_eq!(fixtures[0]["converted"]["min_text"], "X -5 Y -12 Z -5 mm");
    assert_eq!(fixtures[0]["contact_text"], "May touch the stock");

    // Tools: em10-a on station 1: declared gauge length 35 mm stick-out plus
    // the 40 mm holder projection, and the 75.01 mm it was measured at.
    let tools = sheet["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["record_id"], "em10-a");
    assert_eq!(tools[0]["station"], 1);
    assert_eq!(tools[0]["gauge_length"]["value"], 75.0);
    assert_eq!(tools[0]["measured_gauge_length"]["value"], 75.01);
    assert_eq!(tools[0]["diameter"]["text"], "10 mm");

    // Operations: the one face pass, worked out by hand from the manifest:
    // top 12, bottom 10, at most 1 mm a pass, so two passes of 1 mm.
    let operations = sheet["operations"].as_array().unwrap();
    assert_eq!(operations.len(), 1);
    let op = &operations[0];
    assert_eq!(op["number"], 1);
    assert_eq!(op["id"], "op1-face-top");
    assert_eq!(op["station"], 1);
    assert_eq!(op["strategy_text"], "Face");
    assert_eq!(setting(op, "Area"), "X 0 to 40, Y 0 to 30 mm");
    assert_eq!(setting(op, "Top"), "Z 12 mm");
    assert_eq!(setting(op, "Bottom"), "Z 10 mm");
    assert_eq!(setting(op, "Depth"), "2 mm");
    assert_eq!(setting(op, "Step-down"), "1 mm in 2 passes (at most 1 mm)");
    assert_eq!(setting(op, "Step-over"), "5 mm");
    assert_eq!(setting(op, "Overhang"), "6 mm");
    assert_eq!(setting(op, "Spindle speed"), "10000 rpm");
    assert_eq!(setting(op, "Feed"), "1200 mm/min");
    assert_eq!(setting(op, "Plunge feed"), "300 mm/min");
    assert_eq!(setting(op, "Clearance height"), "Z 20 mm");
    assert_eq!(setting(op, "Retract height"), "Z 14 mm");
    assert_eq!(setting(op, "Cutting data"), "Maker data");
    assert_eq!(setting(op, "Deflection limit"), "0.02 mm");

    // Time: the total is the plan's estimated cycle time, and the sum of the
    // operation times.
    let total = sheet["time"]["total"]["value"].as_f64().unwrap();
    assert_eq!(total, plan.estimated_cycle_time_s);
    let per_op: f64 = plan.operations[0].moves.iter().map(|m| m.duration_s).sum();
    assert_eq!(op["time"]["value"].as_f64().unwrap(), per_op);
    assert!((sheet["time"]["operations_sum"]["value"].as_f64().unwrap() - total).abs() < 1e-9);
    assert!(total > 0.0);
    assert!(sheet["time"]["note"]
        .as_str()
        .unwrap()
        .contains("tool changes"));

    // The same inputs give the same sheet.
    assert_eq!(LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap(), sheet);
}

#[test]
fn a_part_frame_fixture_is_converted_through_the_work_offset_and_others_are_named_only() {
    let mut manifest = library_manifest(fixture_revision());
    // The work zero is shifted from the machine's zero; the axes stay the
    // machine's, the only work offset the ISO RS-274 post can run.
    manifest.work_offset.origin_mm = Vec3(20.0, 10.0, -5.0);
    let mut machine_fixture = manifest.fixtures[0].clone();
    machine_fixture.record_id = "table-stop".into();
    machine_fixture.frame = harness_cam::DeclaredBodyFrame::Machine;
    let mut moving = manifest.fixtures[0].clone();
    moving.record_id = "head-guard".into();
    moving.frame = harness_cam::DeclaredBodyFrame::HeadLinear;
    manifest.fixtures.push(machine_fixture);
    manifest.fixtures.push(moving);
    let (resolved, plan_bytes, _) = planned(&job_file(&manifest));
    let sheet = LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap();
    let fixtures = sheet["fixtures"].as_array().unwrap();

    // The front jaw, part X -5 to 45, Y -12 to 0, Z -5 to 7, worked by hand:
    // machine X = 20 + part X, machine Y = 10 + part Y, machine Z = -5 + part Z.
    let jaw = &fixtures[0];
    assert_eq!(jaw["min_text"], "X -5 Y -12 Z -5 mm");
    assert_eq!(jaw["converted"]["min_text"], "X 15 Y -2 Z -10 mm");
    assert_eq!(jaw["converted"]["max_text"], "X 65 Y 10 Z 2 mm");
    assert!(jaw["converted_text"]
        .as_str()
        .unwrap()
        .starts_with("In the machine's frame through the planned work offset"));
    assert_eq!(sheet["work_zero"]["origin_text"], "X 20 Y 10 Z -5 mm");
    assert_eq!(sheet["work_zero"]["x_axis_text"], "(1, 0, 0)");

    let stop = &fixtures[2];
    assert_eq!(stop["frame"], "machine");
    assert_eq!(stop["converted"], Value::Null);
    assert_eq!(
        stop["converted_text"],
        "Given in the machine's frame. Not converted."
    );
    let guard = &fixtures[3];
    assert_eq!(guard["frame_text"], "Head, on the linear axes");
    assert_eq!(guard["converted"], Value::Null);
    assert!(guard["converted_text"]
        .as_str()
        .unwrap()
        .starts_with("Not converted: this frame moves with a machine axis"));
}

#[test]
fn the_register_on_the_sheet_puts_every_axis_where_the_plan_has_it() {
    for (gauge_line, origin, text) in [
        // The sample machine, and one whose axes read 0 with the spindle
        // over the middle of its table.
        (
            Vec3(0.0, 0.0, 90.0),
            Vec3(12.5, -7.25, 4.0),
            "G54 X 12.5 Y -7.25 Z -86 mm",
        ),
        (
            Vec3(150.0, 100.0, 412.5),
            Vec3(130.0, 95.125, 330.0),
            "G54 X -20 Y -4.875 Z -82.5 mm",
        ),
    ] {
        let mut manifest = library_manifest(fixture_revision());
        manifest.machine_profile.spindle_nose_mm = gauge_line;
        manifest.work_offset.origin_mm = origin;
        let (resolved, plan_bytes, plan) = planned(&job_file(&manifest));
        let sheet = LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap();
        let register = &sheet["work_zero"]["register"];
        assert_eq!(register["text"], text);
        let value = |axis: usize| register["values"][axis]["value"].as_f64().unwrap();
        // What the operator enters for the tool: its measured length.
        let offset_h = sheet["tools"][0]["measured_gauge_length"]["value"]
            .as_f64()
            .unwrap();
        let mut compared = 0;
        for op in &plan.operations {
            for mv in op.moves.iter().filter(|mv| !mv.machine_retract) {
                // The program's words are the tip in part coordinates.
                let word = [
                    mv.end_part_tip_mm.0,
                    mv.end_part_tip_mm.1,
                    mv.end_part_tip_mm.2,
                ];
                for (axis, word) in word.into_iter().enumerate() {
                    let length = if axis == 2 { offset_h } else { 0.0 };
                    let controller = value(axis) + word + length;
                    let planned = mv.end_joints.linear_mm[axis];
                    assert!(
                        (controller - planned).abs() < 1e-9,
                        "{} move {} axis {axis}: {controller} against {planned}",
                        op.operation_id,
                        mv.index
                    );
                    compared += 1;
                }
            }
        }
        assert!(compared > 90, "{compared}");
    }
    // With no compensation the one tool's length is in Z, and nothing is added.
    let mut manifest = library_manifest(fixture_revision());
    manifest.dialect.use_tool_length_comp = false;
    let (resolved, plan_bytes, plan) = planned(&job_file(&manifest));
    let sheet = LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap();
    let register = &sheet["work_zero"]["register"];
    assert_eq!(
        register["text"],
        "G54 X 0 Y 0 Z -14.99 mm, with em10-a in the spindle, 75.01 mm from the gauge line to its tip"
    );
    for mv in plan.operations[0]
        .moves
        .iter()
        .filter(|mv| !mv.machine_retract)
    {
        let z = register["values"][2]["value"].as_f64().unwrap() + mv.end_part_tip_mm.2;
        assert!(
            (z - mv.end_joints.linear_mm[2]).abs() < 1e-9,
            "{}",
            mv.index
        );
    }
    // Every machine compile takes has one: a direction worked out from
    // measurements may miss a whole number by a hair. One it refuses has none.
    for (lean, compiles) in [(0.0, true), (2e-7, true), (9e-7, true), (2e-6, false)] {
        let mut manifest = library_manifest(fixture_revision());
        manifest.machine_profile.linear[0].direction = Vec3(-1.0, lean, 0.0);
        let (resolved, _) = resolve(&job_file(&manifest));
        let mut stored: Value = serde_json::from_slice(&plan_bytes).unwrap();
        stored["manifest_digest"] = json!(Digest::of(&resolved));
        let sheet = LocalCamEngine
            .sheet(&resolved, &serde_json::to_vec(&stored).unwrap())
            .unwrap();
        let register = &sheet["work_zero"]["register"];
        let taken: JobManifest = serde_json::from_slice(&resolved).unwrap();
        assert_eq!(taken.compile().is_ok(), compiles, "{lean}");
        assert_eq!(
            register["values"].is_array(),
            compiles,
            "{lean}: {register}"
        );
    }
    // An axis that runs the other way has no one register value. Compile
    // refuses such a machine now; a job stored before it did can still be read.
    let mut stored: Value = serde_json::from_slice(&resolved).unwrap();
    stored["machine_profile"]["linear"][0]["direction"] = json!([1.0, 0.0, 0.0]);
    let resolved = serde_json::to_vec(&stored).unwrap();
    let mut plan: Value = serde_json::from_slice(&plan_bytes).unwrap();
    plan["manifest_digest"] = json!(Digest::of(&resolved));
    let plan_bytes = serde_json::to_vec(&plan).unwrap();
    let sheet = LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap();
    assert_eq!(
        sheet["work_zero"]["register"]["text"],
        "Not given: axis X moves the tool along (-1, 0, 0) relative to the work, not +X, so no one number per axis puts the work zero there."
    );
}

#[test]
fn the_sheet_prints_every_decimal_the_program_has() {
    let mut manifest = library_manifest(fixture_revision());
    manifest.dialect.feed_decimals = 4;
    manifest.operations[0].cutting.feed_mm_min = 1199.8125;
    let harness_cam::Strategy3Axis::Face { bottom_z_mm, .. } = &mut manifest.operations[0].strategy
    else {
        panic!("the sample faces");
    };
    *bottom_z_mm = 10.0004;
    let (resolved, plan_bytes, _) = planned(&job_file(&manifest));
    let sheet = LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap();
    let op = &sheet["operations"][0];
    assert_eq!(setting(op, "Feed"), "1199.8125 mm/min");
    assert_eq!(setting(op, "Bottom"), "Z 10.0004 mm");
    let program = LocalCamEngine.post(&resolved, &plan_bytes).unwrap();
    for word in ["F1199.8125", "Z10.0004"] {
        assert!(
            program.text().contains(word),
            "{word} is not in the program"
        );
    }
}

#[test]
fn the_sheet_gives_the_floor_and_the_feed_the_program_cuts_with() {
    use harness_cam::{DrillRetract, MillingDirection, Strategy3Axis};
    let sheet_of = |strategy: Strategy3Axis| {
        let mut manifest = library_manifest(fixture_revision());
        manifest.target.check_leftover = false;
        manifest.operations[0].strategy = strategy;
        manifest.operations[0].cutting.plunge_feed_mm_min = 250.0;
        manifest.operations[0].cutting.max_deflection_mm = None;
        let mut file = job_file(&manifest);
        file["library_tools"][0]["centre_cutting"] = json!(true);
        let (resolved, plan_bytes, _) = planned(&file);
        let sheet = LocalCamEngine.sheet(&resolved, &plan_bytes).unwrap();
        let program = LocalCamEngine.post(&resolved, &plan_bytes).unwrap();
        (sheet["operations"][0].clone(), program.text().to_owned())
    };
    // A pocket with stock left on its floor is cut to where that stock ends.
    let (pocket, program) = sheet_of(Strategy3Axis::PocketRect {
        min_xy_mm: [5.0, 5.0],
        max_xy_mm: [35.0, 25.0],
        bottom_z_mm: 10.0,
        max_stepdown_mm: 1.0,
        stepover_mm: 5.0,
        radial_stock_to_leave_mm: 0.2,
        axial_stock_to_leave_mm: 0.3,
        direction: MillingDirection::Climb,
    });
    assert_eq!(
        setting(&pocket, "Bottom"),
        "Z 10.3 mm, leaving 0.3 mm on Z 10 mm"
    );
    assert_eq!(setting(&pocket, "Depth"), "1.7 mm");
    assert!(program.contains("Z10.3000") && !program.contains("Z10.0000"));
    // A drill moves down at the plunge feed, so no other feed is printed.
    let (drill, program) = sheet_of(Strategy3Axis::Drill {
        holes_xy_mm: vec![[20.0, 15.0]],
        bottom_z_mm: 11.0,
        peck_depth_mm: None,
        retract: DrillRetract::Feed { feed_mm_min: 400.0 },
    });
    let labels: Vec<&str> = drill["settings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["label"].as_str().unwrap())
        .collect();
    assert!(!labels.contains(&"Feed"), "{labels:?}");
    assert_eq!(setting(&drill, "Plunge feed"), "250 mm/min");
    assert!(program.contains("F250.0") && !program.contains("F1200"));
}

#[test]
fn a_setup_sheet_is_refused_for_a_plan_of_another_manifest() {
    let (resolved, _, _) = planned(&passing_fixture());
    let (_, other_plan, _) = planned(&failing_fixture());
    let error = LocalCamEngine.sheet(&resolved, &other_plan).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("the stored plan is not for this manifest"),
        "{error}"
    );
}

/// The hub's evidence for the passing fixture's gate, every record in place.
fn gate_evidence(resolved: &[u8], program: &Digest) -> harness_core::job::GateEvidence {
    use harness_core::job::release::{
        AutonomyPolicy, GeometryCheckEvidence, QualificationRecord, ReleaseApproval,
        RevisionClearanceEvidence, ShopInventoryRecords,
    };
    let manifest: JobManifest = serde_json::from_slice(resolved).unwrap();
    let profile = LocalCamEngine.profile(resolved).unwrap();
    let tenant = manifest.tenant.clone();
    let tag = |text: &str| Digest::of(text.as_bytes());
    let records = |ids: Vec<String>| ids.into_iter().map(|id| (id.clone(), tag(&id))).collect();
    harness_core::job::GateEvidence {
        tenant: tenant.clone(),
        revision_clearance: RevisionClearanceEvidence {
            tenant: tenant.clone(),
            revision: manifest.revision.clone(),
            open_blocking_requirements: 0,
            open_questions: 0,
            conflicting_requirements: 0,
        },
        geometry_check: GeometryCheckEvidence {
            tenant: tenant.clone(),
            revision: manifest.revision.clone(),
            evidence_digest: tag("geometry"),
            passed: true,
        },
        qualification: QualificationRecord {
            tenant: tenant.clone(),
            machine_profile_id: profile.machine_profile_id,
            machine_profile_version: profile.machine_profile_version,
            machine_profile_digest: profile.machine_profile_digest,
            dialect_id: profile.dialect_id,
            post_version: profile.post_version,
            decoder_suite_evidence: Some(tag("step 1")),
            air_cut_dry_run_evidence: Some(tag("step 2")),
            soft_material_test_cut_evidence: Some(tag("step 3")),
            test_part_inspection_evidence: Some(tag("step 4")),
        },
        shop_records: ShopInventoryRecords {
            tenant: tenant.clone(),
            tool_records: records(manifest.tools.iter().map(|t| t.record_id.clone()).collect()),
            stock_records: records(vec![manifest.stock.record_id.clone()]),
            fixture_records: records(
                manifest
                    .fixtures
                    .iter()
                    .map(|f| f.record_id.clone())
                    .collect(),
            ),
        },
        acceptances: Vec::new(),
        approvals: vec![ReleaseApproval {
            tenant,
            manifest_digest: Digest::of(resolved),
            program_digest: program.clone(),
            approver: ActorId::parse("mario").unwrap(),
            approved_at_utc: "2026-12-12T01:00:00.000Z".into(),
        }],
        autonomy: AutonomyPolicy::default(),
    }
}

#[test]
fn post_makes_the_program_the_run_verified_and_release_runs_the_gate_on_it() {
    use harness_core::job::{GateInput, GateOutcome, Program};
    let (resolved, _) = resolve(&passing_fixture());
    let run = LocalCamEngine.run(&resolved).unwrap();
    let plan = run.plan.clone().unwrap();
    let program = LocalCamEngine.post(&resolved, &plan).unwrap();
    // The same text the run posted, hashed, and the same every time.
    assert_eq!(Some(program.digest()), run.program_digest.as_ref());
    assert_eq!(
        LocalCamEngine.post(&resolved, &plan).unwrap().text(),
        program.text()
    );
    // Its Debug shows the digest and never a line of the text.
    let debug = format!("{program:?}");
    assert!(debug.contains(program.digest().as_str()));
    assert!(program
        .text()
        .lines()
        .filter(|line| line.len() > 3)
        .all(|line| !debug.contains(line)));

    let evidence = gate_evidence(&resolved, program.digest());
    type Stored<'a> = (&'a [u8], &'a [u8], &'a [u8], &'a [u8], &'a [u8]);
    fn input<'a>(
        (resolved, plan, stage5, agreement, stage8): Stored<'a>,
        program: &'a Program,
        evidence: &'a harness_core::job::GateEvidence,
    ) -> GateInput<'a> {
        GateInput {
            resolved,
            plan,
            stage5,
            agreement,
            stage8,
            program,
            evidence,
        }
    }
    let stored: Stored = (
        &resolved,
        &plan,
        run.stage5.as_deref().unwrap(),
        run.agreement.as_deref().unwrap(),
        run.stage8.as_deref().unwrap(),
    );
    let GateOutcome::Passed(released) = LocalCamEngine
        .release(&input(stored, &program, &evidence))
        .unwrap()
    else {
        panic!("the gate passes with every record in place");
    };
    // The release record names the program; the outputs hold no program text.
    let record: Value = serde_json::from_slice(&released.release_record).unwrap();
    assert_eq!(record["program_digest"], json!(program.digest()));
    for bytes in [
        &released.release_record,
        &released.evidence_bundle,
        &released.setup_sheet,
    ] {
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(!text.contains(program.text().lines().nth(2).unwrap()));
    }
    // The same inputs give the same release digest.
    let GateOutcome::Passed(again) = LocalCamEngine
        .release(&input(stored, &program, &evidence))
        .unwrap()
    else {
        panic!("the gate passes again");
    };
    assert_eq!(again.release_digest, released.release_digest);

    // With no approval the gate refuses, on condition 8.
    let mut unapproved = evidence.clone();
    unapproved.approvals.clear();
    let GateOutcome::Refused(failures) = LocalCamEngine
        .release(&input(stored, &program, &unapproved))
        .unwrap()
    else {
        panic!("no approval is refused");
    };
    assert_eq!(
        failures.iter().map(|f| f.condition()).collect::<Vec<_>>(),
        [8]
    );

    // A program that is not the one the stored plan posts is not gated.
    let other = Program::new(format!("{}\n(changed)\n", program.text()));
    let error = LocalCamEngine
        .release(&input(stored, &other, &evidence))
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("not the program the stored plan posts"));
    // A plan of another manifest is not posted.
    let (weak, _) = resolve(&failing_fixture());
    assert!(LocalCamEngine.post(&weak, &plan).is_err());
}

#[test]
fn read_gives_the_outer_size_of_the_stock() {
    use harness_core::job::StockSize;
    let (_, file) = resolve(&passing_fixture());
    let summary = LocalCamEngine.read(&file.manifest).unwrap();
    assert_eq!(
        summary.stock_size,
        Some(StockSize::Box {
            size_mm: [40.0, 30.0, 12.0]
        })
    );
    let mut manifest = library_manifest(fixture_revision());
    manifest.stock.shape = StockBlankShape::Box {
        inner: [Vec3(0.0, 0.0, 0.0), Vec3(40.0, 30.0, 12.0)],
        outer: [Vec3(-0.5, -0.5, 0.0), Vec3(40.5, 30.5, 12.5)],
    };
    let summary = LocalCamEngine
        .read(&serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    assert_eq!(
        summary.stock_size,
        Some(StockSize::Box {
            size_mm: [41.0, 31.0, 12.5]
        })
    );
}
