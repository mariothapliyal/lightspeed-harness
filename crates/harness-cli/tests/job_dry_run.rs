//! The program for one qualification step, through `lsh` on the real engine:
//! a new machine goes from nothing to a release with no step recorded that
//! did not have a program to run (docs/decisions/0008-qualification-export.md).

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use common::{gate, import_and_run_file, release_job, release_workspace, Lsh};
use serde_json::{json, Value};

fn save(lsh: &Lsh, result: &str, step: &str, name: &str) -> (i32, Value, std::path::PathBuf) {
    let out = lsh.root.path().join(name);
    let path = out.to_str().unwrap().to_owned();
    let args = [
        "job",
        "qualification-export",
        result,
        "--step",
        step,
        "--out",
        &path,
    ];
    let (code, answer) = lsh.run("acme", &args);
    (code, answer, out)
}

fn record(lsh: &Lsh, result: &str, step: &str) -> (i32, Value) {
    let path = lsh.write("evidence.json", &json!({"step": step}));
    let added = lsh.ok(
        "acme",
        &["add-artifact", &path, "--media-type", "application/json"],
    );
    let evidence = added["artifacts"][0].as_str().unwrap();
    lsh.run(
        "acme",
        &[
            "job",
            "qualify",
            result,
            "--step",
            step,
            "--evidence",
            evidence,
        ],
    )
}

fn refused(answer: &Value, needle: &str) {
    assert_eq!(answer["ok"], false, "{answer:#}");
    assert!(answer["metadata"].get("text").is_none());
    let words = format!("{} {}", answer["summary"], answer["findings"]);
    assert!(words.contains(needle), "{needle:?} not in {answer:#}");
}

fn action(gate: &Value, name: &str) -> Value {
    let all = gate["allowed"].as_array().unwrap();
    all.iter()
        .find(|entry| entry["action"] == name)
        .unwrap()
        .clone()
}

#[test]
fn a_new_machine_is_qualified_from_programs_saved_for_each_step_and_then_released() {
    let lsh = Lsh::new();
    let revision = release_workspace(&lsh);
    let result = import_and_run_file(&lsh, &release_job("plate-op1", &revision));

    // Not before step 1, nor before a named person approved the program.
    let (code, answer, out) = save(&lsh, &result, "2", "dry.nc");
    assert_eq!(code, 1);
    refused(&answer, "record step 1 first");
    assert!(!out.exists(), "a refusal leaves no file");
    assert_eq!(record(&lsh, &result, "1").0, 0);
    let (_, answer, out) = save(&lsh, &result, "2", "dry.nc");
    refused(
        &answer,
        "No named person has approved this manifest and program.",
    );
    let lines = answer["findings"].as_array().unwrap();
    assert_eq!(
        lines.len(),
        1,
        "the machine itself is not held against it: {answer:#}"
    );
    assert!(!out.exists());
    lsh.ok("acme", &["job", "approve", &result]);

    // The step cannot be recorded until its program was saved.
    refused(
        &record(&lsh, &result, "2").1,
        "no program was saved for step 2",
    );
    let read = gate(&lsh, &result);
    assert_eq!(action(&read, "qualify")["allowed"], false);
    let offered = action(&read, "qualification_export");
    assert_eq!(
        (&offered["allowed"], &offered["step"]),
        (&json!(true), &json!(2))
    );
    refused(&save(&lsh, &result, "3", "cut.nc").1, "record step 2 first");
    refused(
        &save(&lsh, &result, "4", "cut.nc").1,
        "step 4 runs no program",
    );

    let mut marked = Vec::new();
    for (step, words) in [
        ("2", "(NO STOCK IN THE MACHINE)"),
        ("3", "(SOFT TEST MATERIAL ONLY)"),
    ] {
        let (code, answer, out) = save(&lsh, &result, step, &format!("step-{step}.nc"));
        assert_eq!(code, 0, "{answer:#}");
        assert_eq!(answer["metadata"]["released"], false);
        assert!(answer["metadata"].get("text").is_none());
        let said = answer["findings"].to_string();
        assert!(
            said.contains(&format!(
                "is the program for qualification step {step} only"
            )),
            "{said}"
        );
        assert!(!said.contains("is the released program"), "{said}");
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(
            text.starts_with(&format!("%\n(QUALIFICATION STEP {step} ONLY: ")),
            "{text}"
        );
        assert!(text.contains(words) && text.contains("(NOT RELEASED FOR CUTTING PARTS)"));

        // The sheet for the machine says the same, until the step is recorded.
        let sheet = lsh.ok("acme", &["job", "setup-sheet", &result]);
        assert_eq!(sheet["metadata"]["released"], false);
        let page = &sheet["metadata"]["sheet"];
        let line = page["release_text"].as_str().unwrap();
        assert!(
            line.starts_with(&format!("Qualification step {step} only: ")),
            "{line}"
        );
        assert!(line.ends_with("Not released"), "{line}");
        assert_eq!(
            page["qualification_export"]["file"],
            answer["metadata"]["program"]
        );
        let release = ["job", "export", &result, "--out", "/dev/null"];
        refused(&lsh.run("acme", &release).1, "conditions failed: 6");

        let (code, recorded) = record(&lsh, &result, step);
        assert_eq!(code, 0, "{recorded:#}");
        assert_eq!(
            recorded["metadata"]["export"],
            answer["metadata"]["program"]
        );
        marked.push(text);
        let sheet = lsh.ok("acme", &["job", "setup-sheet", &result]);
        assert_eq!(
            sheet["metadata"]["sheet"]["release_text"],
            "Not released: do not run"
        );
        refused(&save(&lsh, &result, step, "again.nc").1, "already recorded");
    }

    // Neither file made the job read as released, and the approved program
    // itself is still not to be had.
    let read = gate(&lsh, &result);
    assert_eq!(read["released"], false);
    assert_eq!(action(&read, "qualification_export")["done"], true);
    let program = read["program"].as_str().unwrap();
    assert_eq!(lsh.run("acme", &["get-artifact", program]).0, 1);
    assert_eq!(record(&lsh, &result, "4").0, 0);

    let out = lsh.root.path().join("released.nc");
    lsh.ok(
        "acme",
        &["job", "export", &result, "--out", out.to_str().unwrap()],
    );
    let released = std::fs::read_to_string(&out).unwrap();
    assert!(!released.contains("QUALIFICATION"), "{released}");
    // Only comment lines were added: every other line is the released program's.
    for text in &marked {
        let extra = text.lines().count() - released.lines().count();
        assert_eq!(extra, 4);
        let kept: Vec<&str> = text
            .lines()
            .take(1)
            .chain(text.lines().skip(1 + extra))
            .collect();
        assert_eq!(kept, released.lines().collect::<Vec<_>>());
        for line in text.lines().skip(1).take(extra) {
            assert!(
                line.starts_with('(') && line.ends_with(')') && line.len() <= 40,
                "{line}"
            );
        }
    }
    // Taken back, it cannot leave again until it is approved again.
    let undo = [
        "job",
        "withdraw-approval",
        &result,
        "--reason",
        "Wrong stock",
    ];
    let taken = lsh.ok("acme", &undo);
    let said = taken["findings"].to_string();
    assert!(
        said.contains("saved for qualification step 2") && said.contains("released at"),
        "{said}"
    );
    let again = lsh.root.path().join("again.nc");
    let export = ["job", "export", &result, "--out", again.to_str().unwrap()];
    refused(&lsh.run("acme", &export).1, "mario took it back at");
    assert!(!again.exists());
    lsh.ok("acme", &["job", "approve", &result]);
    lsh.ok("acme", &export);
    let verified = lsh.ok("acme", &["verify"]);
    let count = |key: &str| verified["jobs"][key].as_array().unwrap().len();
    assert_eq!((count("qualification_exports"), count("releases")), (2, 2));
}

#[test]
fn the_real_reader_finds_a_move_changed_in_a_marked_program() {
    use harness_core::job::{qualification_export::mark, CamEngine, Stage};
    let lsh = Lsh::new();
    let revision = release_workspace(&lsh);
    let result = import_and_run_file(&lsh, &release_job("plate-op1", &revision));
    let hub = harness_core::Hub::open(lsh.root.path());
    let acme = harness_core::TenantId::parse("acme").unwrap();
    let state = hub.state(&acme).unwrap();
    let content = &state.jobs.results[&harness_core::Digest::parse(&result).unwrap()].content;
    let manifest = hub.artifact(&acme, &content.manifest).unwrap();
    let plan = hub
        .artifact(&acme, content.output(Stage::Plan).unwrap())
        .unwrap();
    let engine = harness_cam::LocalCamEngine;
    let program = engine.post(&manifest, &plan).unwrap();
    let marked = mark(program.text(), 2).unwrap();
    engine.check_marked(&manifest, &plan, &marked).unwrap();
    let line = marked.lines().rfind(|line| line.contains('X')).unwrap();
    let at = line.find('X').unwrap() + 1;
    let moved = format!("{}9{}", &line[..at], line[at..].trim_start_matches('-'));
    let changed = marked.replacen(line, &moved, 1);
    assert_ne!(changed, marked);
    assert!(engine.check_marked(&manifest, &plan, &changed).is_err());
}
