//! R&D harness proof: an experiment is opened with its pass rule, trials go in
//! with evidence, the hub decides the verdict, and only a supported result
//! becomes a practice. Everything replays from the log.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;

use harness_core::event::{EventKind, FsEventLog};
use harness_core::hub::Clock;
use harness_core::research::{
    Better, Criterion, ExperimentSpec, Limit, Metric, Number, Outcome, ResearchCommand,
    ResearchEvent, ResearchState, Subject, TruthKind, Verdict,
};
use harness_core::ToolResult;
use harness_core::{
    ActorId, Command, Context, Digest, ExperimentId, Hub, PracticeId, Role, TenantId,
};

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_795_000_000_000
    }
}

fn hub(root: &Path) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock))
}

fn context(tenant: &str) -> Context {
    Context {
        tenant: TenantId::parse(tenant).unwrap(),
        actor: ActorId::parse("agent-1").unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn pairs(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn num(value: f64) -> Number {
    Number::new(value).unwrap()
}

/// Does adaptive clearing cut cycle time by 10% without spoiling the finish?
fn spec() -> ExperimentSpec {
    ExperimentSpec {
        title: "Adaptive clearing on pockets".into(),
        hypothesis: "Adaptive clearing cuts pocket cycle time by at least 10% at the same finish."
            .into(),
        subject: Subject::Strategy,
        conditions: pairs(&[("material", "6061-T6"), ("tool", "6mm-3-flute-carbide")]),
        metrics: BTreeMap::from([
            (
                "cycle_time_s".to_owned(),
                Metric {
                    unit: "s".into(),
                    better: Better::Lower,
                },
            ),
            (
                "roughness_ra_um".to_owned(),
                Metric {
                    unit: "um".into(),
                    better: Better::Lower,
                },
            ),
        ]),
        arms: BTreeMap::from([
            ("offset".to_owned(), pairs(&[("strategy", "offset")])),
            (
                "adaptive".to_owned(),
                pairs(&[("strategy", "adaptive"), ("stepover", "0.25")]),
            ),
        ]),
        baseline: "offset".into(),
        criterion: Criterion {
            primary: "cycle_time_s".into(),
            min_improvement_percent: num(10.0),
            min_trials: 3,
            max_failed_trials: 0,
            limits: vec![Limit {
                metric: "roughness_ra_um".into(),
                min: None,
                max: Some(num(1.6)),
            }],
            evidence: TruthKind::Measured,
        },
    }
}

fn exp(id: &str) -> ExperimentId {
    ExperimentId::parse(id).unwrap()
}

fn open(hub: &Hub, ctx: &Context, id: &str, spec: ExperimentSpec) -> ToolResult {
    hub.execute(
        ctx,
        Command::Research(ResearchCommand::OpenExperiment {
            experiment: exp(id),
            spec,
        }),
    )
}

fn evidence(hub: &Hub, ctx: &Context, text: &str) -> Digest {
    let result = hub.execute(
        ctx,
        Command::AddArtifact {
            bytes: text.as_bytes().to_vec(),
            media_type: "text/plain".into(),
            name: Some("report.txt".into()),
        },
    );
    assert!(result.ok, "{}", result.summary);
    result.artifacts[0].clone()
}

struct TrialInput<'a> {
    arm: &'a str,
    truth: TruthKind,
    time: f64,
    roughness: f64,
}

/// The number the arm's next trial must carry.
fn next_attempt(hub: &Hub, ctx: &Context, id: &str, arm: &str) -> u32 {
    let state = hub.state(&ctx.tenant).unwrap();
    let held = state.research.experiments.get(&exp(id));
    let trials = held.map_or(0, |found| {
        found.trials.iter().filter(|trial| trial.arm == arm).count()
    });
    trials as u32 + 1
}

fn trial(hub: &Hub, ctx: &Context, id: &str, input: TrialInput) -> ToolResult {
    let attempt = next_attempt(hub, ctx, id, input.arm);
    let report = evidence(
        hub,
        ctx,
        &format!(
            "{id} {} {attempt} {} {}",
            input.arm, input.time, input.roughness
        ),
    );
    hub.execute(
        ctx,
        Command::Research(ResearchCommand::RecordTrial {
            experiment: exp(id),
            arm: input.arm.into(),
            attempt,
            truth: input.truth,
            outcome: Outcome::Completed,
            measurements: BTreeMap::from([
                ("cycle_time_s".to_owned(), num(input.time)),
                ("roughness_ra_um".to_owned(), num(input.roughness)),
            ]),
            evidence: vec![report],
            note: None,
        }),
    )
}

fn measured(hub: &Hub, ctx: &Context, id: &str, arm: &str, times: &[f64], roughness: f64) {
    for time in times {
        let input = TrialInput {
            arm,
            truth: TruthKind::Measured,
            time: *time,
            roughness,
        };
        let result = trial(hub, ctx, id, input);
        assert!(result.ok, "{}", result.summary);
    }
}

fn failed(hub: &Hub, ctx: &Context, id: &str, arm: &str) -> ToolResult {
    hub.execute(
        ctx,
        Command::Research(ResearchCommand::RecordTrial {
            experiment: exp(id),
            arm: arm.into(),
            attempt: next_attempt(hub, ctx, id, arm),
            truth: TruthKind::Measured,
            outcome: Outcome::Failed {
                reason: "tool broke at 40% depth".into(),
            },
            measurements: BTreeMap::new(),
            evidence: Vec::new(),
            note: None,
        }),
    )
}

fn conclude(hub: &Hub, ctx: &Context, id: &str) -> ToolResult {
    hub.execute(
        ctx,
        Command::Research(ResearchCommand::ConcludeExperiment {
            experiment: exp(id),
        }),
    )
}

fn promote(hub: &Hub, ctx: &Context, id: &str, arm: &str, practice: &str) -> ToolResult {
    hub.execute(
        ctx,
        Command::Research(ResearchCommand::PromotePractice {
            practice: PracticeId::parse(practice).unwrap(),
            experiment: exp(id),
            arm: arm.into(),
            statement: "Use adaptive clearing at 25% stepover for 6061 pockets.".into(),
        }),
    )
}

fn verdict(hub: &Hub, ctx: &Context, id: &str) -> Verdict {
    let state = hub.state(&ctx.tenant).unwrap();
    let conclusion = state.research.experiments[&exp(id)]
        .conclusion
        .clone()
        .unwrap();
    conclusion.candidates[0].verdict.unwrap()
}

fn refused(result: &ToolResult, needle: &str) {
    assert!(!result.ok, "expected a refusal: {}", result.summary);
    assert!(
        result.summary.contains(needle),
        "{:?} does not mention {needle:?}",
        result.summary
    );
    assert!(result.recovery_hint.is_some());
}

/// Baseline about 100 s, candidate about 80 s, both with a good finish.
fn run_clear_win(hub: &Hub, ctx: &Context, id: &str) {
    assert!(open(hub, ctx, id, spec()).ok);
    measured(hub, ctx, id, "offset", &[100.0, 101.0, 99.0], 1.2);
    measured(hub, ctx, id, "adaptive", &[80.0, 81.0, 79.0], 1.3);
    assert!(conclude(hub, ctx, id).ok);
}

#[test]
fn a_clear_win_is_supported_promoted_and_found_by_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    run_clear_win(&hub, &ctx, "adaptive-pockets");
    assert_eq!(verdict(&hub, &ctx, "adaptive-pockets"), Verdict::Supported);

    let result = promote(&hub, &ctx, "adaptive-pockets", "adaptive", "adaptive-6061");
    assert!(result.ok, "{}", result.summary);

    let state = hub.state(&ctx.tenant).unwrap();
    let wanted = pairs(&[("material", "6061-T6")]);
    let found: Vec<_> = state
        .research
        .active_practices(Some(Subject::Strategy), &wanted)
        .collect();
    assert_eq!(found.len(), 1);
    let practice = found[0].1;
    assert_eq!(
        practice.parameters,
        pairs(&[("strategy", "adaptive"), ("stepover", "0.25")])
    );
    assert_eq!(practice.evidence, TruthKind::Measured);
    assert_eq!(practice.rule, harness_core::research::VERDICT_RULE);
    assert_eq!(practice.result.mean, Some(num(80.0)));
    assert_eq!(practice.baseline.mean, Some(num(100.0)));
    assert_eq!(practice.result.improvement_percent, Some(num(20.0)));
    assert!(practice.result.std_dev.is_some());
    assert!(practice.baseline.std_dev.is_some());
    let replayed = hub.verify(&ctx.tenant).unwrap();
    assert_eq!(
        replayed.research.practices[found[0].0].rule,
        harness_core::research::VERDICT_RULE
    );

    let other_material = pairs(&[("material", "7075-T6")]);
    assert_eq!(
        state
            .research
            .active_practices(None, &other_material)
            .count(),
        0
    );
    assert_eq!(
        state
            .research
            .active_practices(Some(Subject::Tool), &wanted)
            .count(),
        0
    );
}

#[test]
fn the_caller_cannot_choose_the_verdict_and_weak_results_are_not_promoted() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");

    // 5% faster: real, but below the 10% that was promised up front.
    assert!(open(&hub, &ctx, "small-gain", spec()).ok);
    measured(
        &hub,
        &ctx,
        "small-gain",
        "offset",
        &[100.0, 100.0, 100.0],
        1.2,
    );
    measured(
        &hub,
        &ctx,
        "small-gain",
        "adaptive",
        &[95.0, 95.0, 95.0],
        1.2,
    );
    let result = conclude(&hub, &ctx, "small-gain");
    assert!(result.ok);
    assert!(result.findings.iter().any(|f| f.contains("below")));
    assert_eq!(verdict(&hub, &ctx, "small-gain"), Verdict::NotSupported);
    refused(
        &promote(&hub, &ctx, "small-gain", "adaptive", "p1"),
        "only a supported result",
    );

    // Faster on average, but the trials scatter more than the gain.
    assert!(open(&hub, &ctx, "noisy", spec()).ok);
    measured(&hub, &ctx, "noisy", "offset", &[100.0, 140.0, 60.0], 1.2);
    measured(&hub, &ctx, "noisy", "adaptive", &[80.0, 120.0, 40.0], 1.2);
    assert!(conclude(&hub, &ctx, "noisy").ok);
    assert_eq!(verdict(&hub, &ctx, "noisy"), Verdict::Inconclusive);

    // Much faster, but one part came out too rough.
    assert!(open(&hub, &ctx, "rough", spec()).ok);
    measured(&hub, &ctx, "rough", "offset", &[100.0, 100.0, 100.0], 1.2);
    measured(&hub, &ctx, "rough", "adaptive", &[70.0, 70.0], 1.2);
    measured(&hub, &ctx, "rough", "adaptive", &[70.0], 2.4);
    assert!(conclude(&hub, &ctx, "rough").ok);
    assert_eq!(verdict(&hub, &ctx, "rough"), Verdict::NotSupported);

    // Much faster, but a tool broke.
    assert!(open(&hub, &ctx, "broke", spec()).ok);
    measured(&hub, &ctx, "broke", "offset", &[100.0, 100.0, 100.0], 1.2);
    measured(&hub, &ctx, "broke", "adaptive", &[70.0, 70.0, 70.0], 1.2);
    assert!(failed(&hub, &ctx, "broke", "adaptive").ok);
    assert!(conclude(&hub, &ctx, "broke").ok);
    assert_eq!(verdict(&hub, &ctx, "broke"), Verdict::NotSupported);

    // Too few trials.
    assert!(open(&hub, &ctx, "thin", spec()).ok);
    measured(&hub, &ctx, "thin", "offset", &[100.0, 100.0, 100.0], 1.2);
    measured(&hub, &ctx, "thin", "adaptive", &[70.0, 70.0], 1.2);
    assert!(conclude(&hub, &ctx, "thin").ok);
    assert_eq!(verdict(&hub, &ctx, "thin"), Verdict::Inconclusive);

    assert!(hub
        .state(&ctx.tenant)
        .unwrap()
        .research
        .practices
        .is_empty());
}

#[test]
fn simulated_trials_do_not_count_towards_a_measured_experiment() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    assert!(open(&hub, &ctx, "sim", spec()).ok);
    measured(&hub, &ctx, "sim", "offset", &[100.0, 100.0, 100.0], 1.2);
    for _ in 0..3 {
        let input = TrialInput {
            arm: "adaptive",
            truth: TruthKind::Simulated,
            time: 60.0,
            roughness: 1.0,
        };
        let result = trial(&hub, &ctx, "sim", input);
        assert!(result.ok);
        assert!(result.findings.iter().any(|f| f.contains("not counted")));
    }
    assert!(conclude(&hub, &ctx, "sim").ok);
    assert_eq!(verdict(&hub, &ctx, "sim"), Verdict::Inconclusive);
    let state = hub.state(&ctx.tenant).unwrap();
    let conclusion = state.research.experiments[&exp("sim")]
        .conclusion
        .clone()
        .unwrap();
    assert_eq!(conclusion.candidates[0].counted, 0);
    assert_eq!(conclusion.candidates[0].excluded, 3);
}

#[test]
fn bad_experiments_and_trials_are_refused_and_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");

    let mut no_baseline = spec();
    no_baseline.baseline = "missing".into();
    refused(&open(&hub, &ctx, "e1", no_baseline), "not a declared arm");
    let mut few_trials = spec();
    few_trials.criterion.min_trials = 1;
    refused(&open(&hub, &ctx, "e1", few_trials), "at least 3 trials");
    let mut unknown_metric = spec();
    unknown_metric.criterion.primary = "speed".into();
    refused(
        &open(&hub, &ctx, "e1", unknown_metric),
        "not a declared metric",
    );
    let mut no_conditions = spec();
    no_conditions.conditions.clear();
    refused(&open(&hub, &ctx, "e1", no_conditions), "held fixed");
    let mut same_arms = spec();
    same_arms
        .arms
        .insert("adaptive".into(), pairs(&[("strategy", "offset")]));
    refused(&open(&hub, &ctx, "e1", same_arms), "same parameters");
    assert_eq!(hub.state(&ctx.tenant).unwrap().seq, 0);

    assert!(open(&hub, &ctx, "e1", spec()).ok);
    refused(&open(&hub, &ctx, "e1", spec()), "already exists");
    let before = hub.state(&ctx.tenant).unwrap();

    let record = |arm: &str, measurements: &[(&str, f64)], evidence: Vec<Digest>| {
        hub.execute(
            &ctx,
            Command::Research(ResearchCommand::RecordTrial {
                experiment: exp("e1"),
                arm: arm.into(),
                attempt: next_attempt(&hub, &ctx, "e1", arm),
                truth: TruthKind::Measured,
                outcome: Outcome::Completed,
                measurements: measurements
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), num(*value)))
                    .collect(),
                evidence,
                note: None,
            }),
        )
    };
    let full = [("cycle_time_s", 90.0), ("roughness_ra_um", 1.0)];
    refused(
        &record("adaptive", &full, Vec::new()),
        "at least one stored artifact",
    );
    refused(
        &record("adaptive", &full, vec![Digest::of(b"never stored")]),
        "was not found",
    );
    assert_eq!(hub.state(&ctx.tenant).unwrap(), before);

    let report = evidence(&hub, &ctx, "report");
    refused(
        &record("trochoidal", &full, vec![report.clone()]),
        "not an arm",
    );
    refused(
        &record("adaptive", &[("cycle_time_s", 90.0)], vec![report.clone()]),
        "must report roughness_ra_um",
    );
    refused(
        &record(
            "adaptive",
            &[
                ("cycle_time_s", 90.0),
                ("roughness_ra_um", 1.0),
                ("load", 1.0),
            ],
            vec![report.clone()],
        ),
        "not a metric",
    );
    refused(
        &promote(&hub, &ctx, "e1", "adaptive", "p1"),
        "not concluded",
    );
    assert!(
        hub.state(&ctx.tenant).unwrap().research.experiments[&exp("e1")]
            .trials
            .is_empty()
    );

    assert!(conclude(&hub, &ctx, "e1").ok);
    refused(&record("adaptive", &full, vec![report]), "is concluded");
    refused(&conclude(&hub, &ctx, "e1"), "is concluded");
    refused(&conclude(&hub, &ctx, "nope"), "was not found");
}

#[test]
fn peak_stress_cannot_decide_an_experiment_when_it_is_opened() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("shop-a");
    let with_peak = || {
        let mut spec = spec();
        spec.metrics.insert(
            "peak_von_mises_mpa".into(),
            Metric {
                unit: "MPa".into(),
                better: Better::Lower,
            },
        );
        spec.criterion.evidence = TruthKind::Simulated;
        spec
    };
    let mut as_primary = with_peak();
    as_primary.criterion.primary = "peak_von_mises_mpa".into();
    refused(
        &open(&hub, &ctx, "exp-peak", as_primary),
        "does not converge",
    );
    let mut as_limit = with_peak();
    as_limit.criterion.limits.push(Limit {
        metric: "peak_von_mises_mpa".into(),
        min: None,
        max: Some(num(200.0)),
    });
    refused(&open(&hub, &ctx, "exp-peak", as_limit), "does not converge");
    // Reported alongside, it is accepted, and nothing was recorded by the refusals.
    let result = open(&hub, &ctx, "exp-peak", with_peak());
    assert!(result.ok, "{}", result.summary);
}

#[test]
fn a_peak_stress_experiment_already_in_a_log_still_replays() {
    let mut spec = spec();
    spec.metrics.insert(
        "peak_von_mises_mpa".into(),
        Metric {
            unit: "MPa".into(),
            better: Better::Lower,
        },
    );
    spec.criterion.primary = "peak_von_mises_mpa".into();
    let opened = ResearchEvent::ExperimentOpened {
        experiment: ExperimentId::parse("exp-old").unwrap(),
        spec,
    };
    ResearchState::default()
        .check(&opened, &BTreeMap::new())
        .unwrap();
}

/// Records a completed trial backed by exactly these artifacts.
fn backed(
    hub: &Hub,
    ctx: &Context,
    id: &str,
    arm: &str,
    truth: TruthKind,
    evidence: &[&Digest],
) -> ToolResult {
    hub.execute(
        ctx,
        Command::Research(ResearchCommand::RecordTrial {
            experiment: exp(id),
            arm: arm.into(),
            attempt: next_attempt(hub, ctx, id, arm),
            truth,
            outcome: Outcome::Completed,
            measurements: BTreeMap::from([
                ("cycle_time_s".to_owned(), num(90.0)),
                ("roughness_ra_um".to_owned(), num(1.0)),
            ]),
            evidence: evidence.iter().map(|digest| (*digest).clone()).collect(),
            note: None,
        }),
    )
}

#[test]
fn one_result_recorded_again_is_not_another_trial() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    let [first, second, third, shared] =
        ["cut 1", "cut 2", "cut 3", "shared input"].map(|text| evidence(&hub, &ctx, text));

    // Measured: no file of another trial, on either arm, even beside a new one.
    assert!(open(&hub, &ctx, "cut", spec()).ok);
    let measured =
        |arm: &str, files: &[&Digest]| backed(&hub, &ctx, "cut", arm, TruthKind::Measured, files);
    assert!(measured("offset", &[&first, &shared]).ok);
    let before = hub.state(&ctx.tenant).unwrap();
    for (arm, files) in [
        ("offset", vec![&first]),
        ("adaptive", vec![&first]),
        ("offset", vec![&second, &shared]),
    ] {
        refused(&measured(arm, &files), "one measurement is one trial");
    }
    refused(
        &measured("adaptive", &[&first]),
        "already backs trial 1 on arm offset",
    );
    assert_eq!(hub.state(&ctx.tenant).unwrap(), before);
    assert!(measured("offset", &[&second]).ok);

    // Simulated: a shared input file is fine, a repeated answer is not.
    let mut simulated = spec();
    simulated.criterion.evidence = TruthKind::Simulated;
    assert!(open(&hub, &ctx, "model", simulated).ok);
    let solved = |arm: &str, files: &[&Digest]| {
        backed(&hub, &ctx, "model", arm, TruthKind::Simulated, files)
    };
    assert!(solved("offset", &[&first, &shared]).ok);
    refused(
        &solved("offset", &[&first, &shared]),
        "is one result, not another trial",
    );
    assert!(solved("offset", &[&third, &shared]).ok);

    // Another experiment may use the same files: it asks another question.
    assert!(open(&hub, &ctx, "later", spec()).ok);
    assert!(
        backed(
            &hub,
            &ctx,
            "later",
            "offset",
            TruthKind::Measured,
            &[&first]
        )
        .ok
    );

    // A failed try needs no evidence of its own.
    let broken = hub.execute(
        &ctx,
        Command::Research(ResearchCommand::RecordTrial {
            experiment: exp("cut"),
            arm: "offset".into(),
            attempt: next_attempt(&hub, &ctx, "cut", "offset"),
            truth: TruthKind::Measured,
            outcome: Outcome::Failed {
                reason: "tool broke".into(),
            },
            measurements: BTreeMap::new(),
            evidence: vec![first],
            note: None,
        }),
    );
    assert!(broken.ok, "{}", broken.summary);
}

#[test]
fn a_log_that_repeats_a_trials_evidence_still_replays() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    {
        let hub = hub(dir.path());
        let proof = evidence(&hub, &ctx, "the only cut made");
        assert!(open(&hub, &ctx, "e1", spec()).ok);
        assert!(backed(&hub, &ctx, "e1", "offset", TruthKind::Measured, &[&proof]).ok);
        // As a hub from before the rule wrote it.
        let again = ResearchEvent::TrialRecorded {
            experiment: exp("e1"),
            n: 2,
            arm: "offset".into(),
            truth: TruthKind::Measured,
            outcome: Outcome::Completed,
            measurements: BTreeMap::from([
                ("cycle_time_s".to_owned(), num(90.0)),
                ("roughness_ra_um".to_owned(), num(1.0)),
            ]),
            evidence: vec![proof],
            note: None,
            stock_model: None,
            attempt: Some(2),
        };
        FsEventLog::new(dir.path())
            .append(
                &ctx.tenant,
                &ctx.actor,
                1_795_000_000_000,
                EventKind::Research { record: again },
            )
            .unwrap();
    }
    let hub = hub(dir.path());
    let state = hub.verify(&ctx.tenant).unwrap();
    assert_eq!(state.research.experiments[&exp("e1")].trials.len(), 2);
}

#[test]
fn a_trial_record_that_holds_a_credential_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    assert!(open(&hub, &ctx, "e1", spec()).ok);
    let before = hub.state(&ctx.tenant).unwrap();
    let secret = "the solver said 401 for ghp_madeup0123456789";
    let record = |reason: &str, note: Option<&str>| {
        hub.execute(
            &ctx,
            Command::Research(ResearchCommand::RecordTrial {
                experiment: exp("e1"),
                arm: "offset".into(),
                attempt: 1,
                truth: TruthKind::Measured,
                outcome: Outcome::Failed {
                    reason: reason.into(),
                },
                measurements: BTreeMap::new(),
                evidence: Vec::new(),
                note: note.map(str::to_owned),
            }),
        )
    };
    for refusal in [record(secret, None), record("tool broke", Some(secret))] {
        refused(&refusal, "credential pattern");
        assert!(!refusal.summary.contains("ghp_"));
    }
    assert_eq!(hub.state(&ctx.tenant).unwrap(), before);
    assert!(record("tool broke", Some("first pass")).ok);
}

#[test]
fn a_practice_is_promoted_once_and_retiring_it_removes_it_from_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    run_clear_win(&hub, &ctx, "win");
    refused(
        &promote(&hub, &ctx, "win", "offset", "p1"),
        "not a candidate arm",
    );
    assert!(promote(&hub, &ctx, "win", "adaptive", "p1").ok);
    refused(
        &promote(&hub, &ctx, "win", "adaptive", "p1"),
        "already exists",
    );
    refused(
        &promote(&hub, &ctx, "win", "adaptive", "p2"),
        "already in force",
    );

    let retire = |reason: &str| {
        hub.execute(
            &ctx,
            Command::Research(ResearchCommand::RetirePractice {
                practice: PracticeId::parse("p1").unwrap(),
                reason: reason.into(),
            }),
        )
    };
    refused(&retire(" "), "empty");
    refused(
        &retire("Found with ghp_madeup0123456789."),
        "credential pattern",
    );
    assert!(retire("Chatter on thin walls in production.").ok);
    refused(&retire("again"), "already retired");

    let state = hub.state(&ctx.tenant).unwrap();
    assert_eq!(
        state
            .research
            .active_practices(None, &BTreeMap::new())
            .count(),
        0
    );
    // The record stays, with who retired it and why.
    let kept = &state.research.practices[&PracticeId::parse("p1").unwrap()];
    assert_eq!(
        kept.retired.clone().unwrap().reason,
        "Chatter on thin walls in production."
    );
}

#[test]
fn research_replays_from_the_log_and_stays_inside_its_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let live = {
        let hub = hub(dir.path());
        let ctx = context("acme");
        run_clear_win(&hub, &ctx, "win");
        assert!(failed(&hub, &ctx, "win", "adaptive")
            .summary
            .contains("concluded"));
        assert!(promote(&hub, &ctx, "win", "adaptive", "p1").ok);
        hub.state(&ctx.tenant).unwrap()
    };
    let reopened = hub(dir.path());
    let acme = TenantId::parse("acme").unwrap();
    assert_eq!(reopened.verify(&acme).unwrap(), live);
    assert_eq!(live.research.practices.len(), 1);

    let other = context("globex");
    assert!(reopened
        .state(&other.tenant)
        .unwrap()
        .research
        .experiments
        .is_empty());
    refused(&conclude(&reopened, &other, "win"), "was not found");
    refused(
        &promote(&reopened, &other, "win", "adaptive", "p1"),
        "was not found",
    );
}

#[test]
fn an_edited_measurement_in_the_log_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    {
        let hub = hub(dir.path());
        run_clear_win(&hub, &context("acme"), "win");
    }
    let path = dir.path().join("acme").join("events.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("\"cycle_time_s\":80.0"));
    std::fs::write(
        &path,
        text.replace("\"cycle_time_s\":80.0", "\"cycle_time_s\":50.0"),
    )
    .unwrap();
    let acme = TenantId::parse("acme").unwrap();
    assert!(hub(dir.path()).verify(&acme).is_err());
}

fn judged(hub: &Hub, ctx: &Context, id: &str) -> Verdict {
    let result = conclude(hub, ctx, id);
    assert!(result.ok, "{}", result.summary);
    verdict(hub, ctx, id)
}

/// Opens a one-metric experiment where higher is better and records `base`
/// and `cand` as the two arms' trials.
fn compare(hub: &Hub, ctx: &Context, id: &str, required: f64, base: &[f64], cand: &[f64]) {
    let mut spec = spec();
    spec.metrics.remove("roughness_ra_um");
    spec.criterion.limits.clear();
    spec.criterion.min_improvement_percent = num(required);
    if let Some(metric) = spec.metrics.get_mut("cycle_time_s") {
        metric.better = Better::Higher;
    }
    assert!(open(hub, ctx, id, spec).ok);
    for (arm, values) in [("offset", base), ("adaptive", cand)] {
        for value in values {
            let attempt = next_attempt(hub, ctx, id, arm);
            let proof = evidence(hub, ctx, &format!("{id} {arm} {attempt} {value}"));
            let result = hub.execute(
                ctx,
                Command::Research(ResearchCommand::RecordTrial {
                    experiment: exp(id),
                    arm: arm.into(),
                    attempt,
                    truth: TruthKind::Measured,
                    outcome: Outcome::Completed,
                    measurements: BTreeMap::from([("cycle_time_s".to_owned(), num(*value))]),
                    evidence: vec![proof],
                    note: None,
                }),
            );
            assert!(result.ok, "{}", result.summary);
        }
    }
}

#[test]
fn decimals_that_are_hard_to_print_survive_replay() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context("acme");
    // Each of these read back one step away without exact float parsing.
    let hard = [394301.33835633675, 212918.90726713458, 198136.40638684994];
    {
        let hub = hub(dir.path());
        compare(
            &hub,
            &ctx,
            "hard",
            10.0,
            &hard,
            &[902747.4764568267, 902747.0, 902748.0],
        );
    }
    let hub = hub(dir.path());
    hub.verify(&ctx.tenant).unwrap();
    let state = hub.state(&ctx.tenant).unwrap();
    let recorded: Vec<f64> = state.research.experiments[&exp("hard")]
        .trials
        .iter()
        .take(3)
        .map(|trial| trial.measurements["cycle_time_s"].get())
        .collect();
    assert_eq!(recorded, hard);
    assert!(conclude(&hub, &ctx, "hard").ok);
}

#[test]
fn a_misspelled_field_in_a_specification_is_refused() {
    let good = serde_json::to_value(spec()).unwrap();
    assert!(serde_json::from_value::<ExperimentSpec>(good.clone()).is_ok());

    let mut misspelled = good.clone();
    let criterion = misspelled["criterion"].as_object_mut().unwrap();
    let limits = criterion.remove("limits").unwrap();
    criterion.insert("limit".into(), limits);
    assert!(serde_json::from_value::<ExperimentSpec>(misspelled).is_err());

    let mut misspelled = good;
    let limit = misspelled["criterion"]["limits"][0]
        .as_object_mut()
        .unwrap();
    limit.insert("maximum".into(), 1.0.into());
    assert!(serde_json::from_value::<ExperimentSpec>(misspelled).is_err());
}

#[test]
fn extreme_numbers_still_get_a_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");

    // A tiny baseline makes the percentage too large to record.
    compare(
        &hub,
        &ctx,
        "tiny",
        10.0,
        &[1.0e-9, 1.1e-9, 0.9e-9],
        &[1.0e6, 1.1e6, 0.9e6],
    );
    assert_eq!(judged(&hub, &ctx, "tiny"), Verdict::Supported);

    // Trials at both ends of the range have a spread too large to record.
    compare(
        &hub,
        &ctx,
        "wide",
        10.0,
        &[1.0e12, -1.0e12, 1.0e12],
        &[1.0, 2.0, 3.0],
    );
    assert_eq!(judged(&hub, &ctx, "wide"), Verdict::NotSupported);
    hub.verify(&ctx.tenant).unwrap();
}

#[test]
fn an_improvement_exactly_at_the_threshold_passes() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    // Exactly 10% apart as written, whether or not binary can hold them.
    for (id, base, cand) in [
        ("exact-a", 10.0, 11.0),
        ("exact-b", 2.7, 2.97),
        ("exact-c", 0.3, 0.33),
    ] {
        compare(&hub, &ctx, id, 10.0, &[base; 3], &[cand; 3]);
        assert_eq!(judged(&hub, &ctx, id), Verdict::Supported, "{id}");
    }
    compare(&hub, &ctx, "short", 10.0, &[100.0; 3], &[109.99; 3]);
    assert_eq!(judged(&hub, &ctx, "short"), Verdict::NotSupported);
    // A real shortfall fails however small: a billionth of a percentage point.
    compare(&hub, &ctx, "hair", 10.0, &[100.0; 3], &[109.999_999_999; 3]);
    assert_eq!(judged(&hub, &ctx, "hair"), Verdict::NotSupported);
    // The largest number below 110 is still a shortfall.
    let under = f64::from_bits(110.0_f64.to_bits() - 1);
    compare(&hub, &ctx, "ulp", 10.0, &[100.0; 3], &[under; 3]);
    assert_eq!(judged(&hub, &ctx, "ulp"), Verdict::NotSupported);
    // A threshold written as a decimal means that decimal: 1000 to 1001 is 0.1%.
    compare(&hub, &ctx, "tenth", 0.1, &[1000.0; 3], &[1001.0; 3]);
    assert_eq!(judged(&hub, &ctx, "tenth"), Verdict::Supported);
}

/// The lower-is-better form of `compare`, as in the default specification.
fn compare_lower(hub: &Hub, ctx: &Context, id: &str, required: f64, base: &[f64], cand: &[f64]) {
    let mut spec = spec();
    spec.criterion.min_improvement_percent = num(required);
    assert!(open(hub, ctx, id, spec).ok);
    for (arm, values) in [("offset", base), ("adaptive", cand)] {
        measured(hub, ctx, id, arm, values, 1.0);
    }
}

#[test]
fn the_threshold_is_exact_when_lower_is_better_and_at_any_trial_count() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    // Exactly a 10% gain as written, 300 trials per arm.
    compare_lower(
        &hub,
        &ctx,
        "many",
        10.0,
        &[1.000_000_000_002_113; 300],
        &[0.900_000_000_001_901_7; 300],
    );
    assert_eq!(judged(&hub, &ctx, "many"), Verdict::Supported);
    assert!(promote(&hub, &ctx, "many", "adaptive", "many").ok);

    // 0.3 to 0.27 is 10% as written, though not in binary.
    compare_lower(&hub, &ctx, "written", 10.0, &[0.3; 3], &[0.27; 3]);
    assert_eq!(judged(&hub, &ctx, "written"), Verdict::Supported);

    // The candidate sits halfway between two shortest decimals; the log writes
    // the one ending in 2, which is exactly 20% under the baseline.
    let tie = 1_076_070_440_661.0_f64 / 256.0;
    assert_eq!(serde_json::to_string(&tie).unwrap(), "4203400158.8320312");
    let base = 5_254_250_198.540_039;
    assert_eq!(serde_json::to_string(&base).unwrap(), "5254250198.540039");
    compare_lower(&hub, &ctx, "tie", 20.0, &[base; 3], &[tie; 3]);
    assert_eq!(judged(&hub, &ctx, "tie"), Verdict::Supported);

    // Just short of 10%, by an amount a recorded number can express.
    compare_lower(
        &hub,
        &ctx,
        "short",
        10.0,
        &[100.0; 3],
        &[90.000_000_000_000_1; 3],
    );
    assert_eq!(judged(&hub, &ctx, "short"), Verdict::NotSupported);
    assert!(!promote(&hub, &ctx, "short", "adaptive", "short").ok);
    // Short by 5 parts in 10^17 as written: 90% of the baseline would end in ...190125.
    compare_lower(
        &hub,
        &ctx,
        "last-digit",
        10.0,
        &[1.000_000_000_002_112_5; 3],
        &[0.900_000_000_001_901_3; 3],
    );
    assert_eq!(judged(&hub, &ctx, "last-digit"), Verdict::NotSupported);
}

#[test]
fn the_noise_test_does_not_depend_on_the_size_of_the_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    // The same scattered result at ordinary and at tiny magnitudes.
    compare_lower(&hub, &ctx, "plain", 9.0, &[1.0; 3], &[0.3, 0.9, 1.5]);
    assert_eq!(judged(&hub, &ctx, "plain"), Verdict::Inconclusive);
    compare_lower(
        &hub,
        &ctx,
        "tiny",
        9.0,
        &[1e-200; 3],
        &[3e-201, 9e-201, 1.5e-200],
    );
    assert_eq!(judged(&hub, &ctx, "tiny"), Verdict::Inconclusive);
    assert!(!promote(&hub, &ctx, "tiny", "adaptive", "tiny").ok);
}

#[test]
fn limits_bind_the_candidate_and_a_baseline_outside_them_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    assert!(open(&hub, &ctx, "rough-base", spec()).ok);
    measured(
        &hub,
        &ctx,
        "rough-base",
        "offset",
        &[100.0, 101.0, 99.0],
        1.7,
    );
    measured(
        &hub,
        &ctx,
        "rough-base",
        "adaptive",
        &[80.0, 81.0, 79.0],
        1.6,
    );
    let result = conclude(&hub, &ctx, "rough-base");
    assert!(result.ok, "{}", result.summary);
    assert_eq!(verdict(&hub, &ctx, "rough-base"), Verdict::Supported);
    let state = hub.state(&ctx.tenant).unwrap();
    let conclusion = state.research.experiments[&exp("rough-base")]
        .conclusion
        .clone()
        .unwrap();
    assert_eq!(conclusion.baseline.reasons.len(), 3);
    assert!(conclusion.baseline.reasons[0].contains("outside its limit"));
    assert!(result
        .findings
        .iter()
        .any(|finding| finding.contains("baseline")));
}

#[test]
fn many_limit_breaches_still_close_the_experiment() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let ctx = context("acme");
    assert!(open(&hub, &ctx, "rough", spec()).ok);
    measured(&hub, &ctx, "rough", "offset", &[100.0, 101.0, 99.0], 1.0);
    let times: Vec<f64> = (0..40).map(|n| 80.0 + f64::from(n) * 0.01).collect();
    measured(&hub, &ctx, "rough", "adaptive", &times, 9.0);
    let result = conclude(&hub, &ctx, "rough");
    assert!(result.ok, "{}", result.summary);
    let state = hub.state(&ctx.tenant).unwrap();
    let conclusion = state.research.experiments[&exp("rough")]
        .conclusion
        .as_ref()
        .unwrap();
    let candidate = &conclusion.candidates[0];
    assert_eq!(candidate.verdict, Some(Verdict::NotSupported));
    assert_eq!(candidate.reasons.len(), 9);
    assert!(candidate.reasons[8].contains("32 more"));
}

fn attempt(hub: &Hub, ctx: &Context, arm: &str, attempt: u32, time: f64) -> ToolResult {
    let report = evidence(hub, ctx, &format!("{arm} {attempt} {time}"));
    hub.execute(
        ctx,
        Command::Research(ResearchCommand::RecordTrial {
            experiment: exp("e1"),
            arm: arm.into(),
            attempt,
            truth: TruthKind::Measured,
            outcome: Outcome::Completed,
            measurements: BTreeMap::from([
                ("cycle_time_s".to_owned(), num(time)),
                ("roughness_ra_um".to_owned(), num(1.0)),
            ]),
            evidence: vec![report],
            note: None,
        }),
    )
}

#[test]
fn an_attempt_is_recorded_once_so_a_second_runner_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let hub = hub(dir.path());
    let first = context("acme");
    let mut second = context("acme");
    second.actor = harness_core::ActorId::parse("second-runner").unwrap();
    assert!(open(&hub, &first, "e1", spec()).ok);

    refused(&attempt(&hub, &first, "offset", 0, 100.0), "out of order");
    refused(&attempt(&hub, &first, "offset", 2, 100.0), "out of order");
    assert!(attempt(&hub, &first, "offset", 1, 100.0).ok);

    // A second runner that read the experiment before that trial landed.
    let before = hub.state(&first.tenant).unwrap();
    let again = attempt(&hub, &second, "offset", 1, 100.0);
    refused(
        &again,
        "attempt 1 on arm offset is already recorded as trial 1",
    );
    refused(&again, "Another runner");
    // The same result under the next number is a new try, which the hub cannot tell
    // from an honest one; the refusal above is what tells the caller not to send it.
    assert_eq!(hub.state(&first.tenant).unwrap().research, before.research);

    // Each arm counts its own tries, and two callers taking turns are accepted.
    assert!(attempt(&hub, &second, "adaptive", 1, 80.0).ok);
    assert!(attempt(&hub, &first, "offset", 2, 101.0).ok);
    refused(
        &attempt(&hub, &second, "adaptive", 1, 80.0),
        "already recorded",
    );
    let state = hub.state(&first.tenant).unwrap();
    let attempts: Vec<(String, Option<u32>)> = state.research.experiments[&exp("e1")]
        .trials
        .iter()
        .map(|trial| (trial.arm.clone(), trial.attempt))
        .collect();
    assert_eq!(
        attempts,
        [
            ("offset".to_owned(), Some(1)),
            ("adaptive".to_owned(), Some(1)),
            ("offset".to_owned(), Some(2)),
        ]
    );
    hub.verify(&first.tenant).unwrap();
}

#[test]
fn a_trial_recorded_before_attempts_existed_still_reads_and_keeps_its_bytes() {
    let old = serde_json::json!({
        "kind": "trial_recorded",
        "experiment": "e1",
        "n": 1,
        "arm": "offset",
        "truth": "measured",
        "outcome": {"status": "failed", "reason": "tool broke"},
        "measurements": {},
        "evidence": [],
        "note": null
    });
    let read: harness_core::research::ResearchEvent = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), old);
}
