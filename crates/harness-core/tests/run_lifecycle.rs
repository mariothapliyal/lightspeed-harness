//! Step 3 proof: run links are admitted and observed against replayed attempts.

#![allow(clippy::unwrap_used)]

use harness_core::event::{EventKind, FsEventLog};
use harness_core::ledger::{
    ApprovalDecision, AttemptFinish, AttemptOutcome, DeviationKind, LedgerEvent, ProcedureContent,
    ProcedureStep, Provenance, RunEnvironmentInput, RunFilter, RunIncompleteReason, RunOutcome,
};
use harness_core::{
    ActorId, Command, Context, Digest, Hub, LedgerCommand, PartId, ProcedureId, Role, RunId,
    RunLink, StepId, TenantId, ToolResult,
};

struct Fixture {
    dir: tempfile::TempDir,
    hub: Hub,
    log: FsEventLog,
    ctx: Context,
    procedure: Digest,
    run: RunId,
    step: StepId,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let log = FsEventLog::new(dir.path());
        let ctx = Context {
            tenant: TenantId::parse("tenant").unwrap(),
            actor: ActorId::parse("actor").unwrap(),
            role: Role::Staff,
            run: None,
        };
        let step = StepId::parse("input").unwrap();
        let content = ProcedureContent {
            name: ProcedureId::parse("procedure").unwrap(),
            parent: None,
            steps: vec![ProcedureStep {
                id: step.clone(),
                title: "Upload input".into(),
                expects: vec!["add_artifact".into(), "finish_attempt".into()],
                required: true,
            }],
        };
        let procedure = content.id().unwrap();
        accepted(hub.execute(
            &ctx,
            Command::Ledger(LedgerCommand::RegisterProcedure { content }),
        ));
        Self {
            dir,
            hub,
            log,
            ctx,
            procedure,
            step,
            run: RunId::parse("run").unwrap(),
        }
    }

    fn start_run(&self, environment: RunEnvironmentInput) -> LedgerCommand {
        LedgerCommand::StartRun {
            run: self.run.clone(),
            procedure: self.procedure.clone(),
            environment,
            resumes: None,
        }
    }

    fn start_attempt(&self, step: &StepId) -> LedgerCommand {
        LedgerCommand::StartAttempt {
            run: self.run.clone(),
            step: step.clone(),
        }
    }

    fn finish(&self, step: &StepId, outcome: AttemptOutcome) -> LedgerCommand {
        LedgerCommand::FinishAttempt {
            run: self.run.clone(),
            step: step.clone(),
            outcome,
            reason: None,
            result: None,
        }
    }

    fn deviation(&self, step: &StepId, kind: DeviationKind, reason: &str) -> LedgerCommand {
        LedgerCommand::RecordDeviation {
            run: self.run.clone(),
            step: step.clone(),
            kind,
            reason: reason.into(),
        }
    }

    fn link(&self, step: &StepId, number: u32) -> Context {
        Context {
            run: Some(RunLink {
                run: self.run.clone(),
                step: step.clone(),
                attempt: number,
            }),
            ..self.ctx.clone()
        }
    }

    fn execute(&self, command: LedgerCommand) -> ToolResult {
        self.hub.execute(&self.ctx, Command::Ledger(command))
    }

    fn refuse(&self, ctx: &Context, command: Command, reason: &str) -> ToolResult {
        let before = self.log.read(&ctx.tenant).unwrap();
        let result = self.hub.execute(ctx, command);
        assert!(!result.ok, "{}", result.summary);
        assert!(result.summary.contains(reason), "{}", result.summary);
        assert_eq!(self.log.read(&ctx.tenant).unwrap(), before);
        result
    }

    fn replay(&self) -> harness_core::state::TenantState {
        let replayed = Hub::open(self.dir.path()).verify(&self.ctx.tenant).unwrap();
        assert_eq!(self.hub.state(&self.ctx.tenant).unwrap(), replayed);
        replayed
    }
}

fn accepted(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{}", result.summary);
    result
}

fn upload() -> Command {
    Command::AddArtifact {
        bytes: b"test input".to_vec(),
        media_type: "text/plain".into(),
        name: None,
    }
}

fn create_part() -> Command {
    Command::CreatePart {
        part: PartId::parse("bracket").unwrap(),
        name: "Bracket".into(),
    }
}

fn finish_run(f: &Fixture) -> LedgerCommand {
    LedgerCommand::FinishRun { run: f.run.clone() }
}

fn approval(f: &Fixture, action: &Digest, seen: u64, decision: ApprovalDecision) -> LedgerCommand {
    LedgerCommand::DecideApproval {
        run: f.run.clone(),
        action: action.clone(),
        seen,
        decision,
        reason: "Reviewed the proposed action".into(),
    }
}

#[test]
fn decisions_require_the_runs_sequence_and_the_latest_rejection_blocks_only_its_action() {
    let f = Fixture::new();
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));
    let seq = || f.hub.state(&f.ctx.tenant).unwrap().ledger.runs[&f.run].last_event_seq;
    let before_attempt = seq();
    accepted(f.execute(f.start_attempt(&f.step)));
    assert_eq!(seq(), before_attempt + 1);
    let action = upload().digest().unwrap();
    let other = Command::AddArtifact {
        bytes: b"other input".to_vec(),
        media_type: "text/plain".into(),
        name: None,
    };
    assert_ne!(action, other.digest().unwrap());
    assert_eq!(
        action,
        harness_core::canonical::digest(&serde_json::json!({
            "kind": "add_artifact", "arguments": {
                "bytes": Digest::of(b"test input"), "media_type": "text/plain", "name": null
            }
        }))
        .unwrap()
    );
    let only_metadata_differs = Command::AddArtifact {
        bytes: b"test input".to_vec(),
        media_type: "text/plain".into(),
        name: Some("other".into()),
    };
    assert_ne!(action, only_metadata_differs.digest().unwrap());
    f.refuse(
        &f.ctx,
        Command::Ledger(approval(
            &f,
            &action,
            before_attempt,
            ApprovalDecision::Reject,
        )),
        "stale",
    );
    f.refuse(
        &f.ctx,
        Command::Ledger(approval(&f, &action, seq() + 1, ApprovalDecision::Reject)),
        "ahead of",
    );
    for (reason, message) in [("  ".into(), "empty"), ("a".repeat(2001), "exceeds")] {
        f.refuse(
            &f.ctx,
            Command::Ledger(LedgerCommand::DecideApproval {
                run: f.run.clone(),
                action: action.clone(),
                seen: seq(),
                decision: ApprovalDecision::Reject,
                reason,
            }),
            message,
        );
    }
    let actor = Context {
        actor: ActorId::parse("reviewer").unwrap(),
        ..f.ctx.clone()
    };
    let seen = seq();
    accepted(f.hub.execute(&f.ctx, create_part()));
    assert_eq!(seq(), seen);
    accepted(f.hub.execute(
        &actor,
        Command::Ledger(approval(&f, &action, seen, ApprovalDecision::Reject)),
    ));
    assert_eq!(seq(), seen + 2);
    let linked = f.link(&f.step, 1);
    f.refuse(&linked, upload(), "rejected");
    let seen = seq();
    accepted(f.hub.execute(&linked, other));
    f.refuse(
        &actor,
        Command::Ledger(approval(&f, &action, seen, ApprovalDecision::Approve)),
        "stale",
    );
    accepted(f.hub.execute(
        &actor,
        Command::Ledger(approval(&f, &action, seq(), ApprovalDecision::Approve)),
    ));
    accepted(f.hub.execute(&linked, upload()));
    accepted(f.execute(f.finish(&f.step, AttemptOutcome::Completed)));
    accepted(f.execute(finish_run(&f)));
    f.refuse(
        &f.ctx,
        Command::Ledger(approval(&f, &action, seq(), ApprovalDecision::Reject)),
        "finished",
    );
    let state = f.replay();
    let run = &state.ledger.runs[&f.run];
    assert_eq!(run.last_event_seq, state.seq);
    assert_eq!(run.approvals.len(), 2);
    assert_eq!(run.approvals[0].actor, actor.actor);
    assert!(run.approvals[0].link.is_none());
}

fn start_gated_run(f: &Fixture) {
    let mut content = f.hub.state(&f.ctx.tenant).unwrap().ledger.procedures[&f.procedure].clone();
    content.steps[0].expects = vec!["add_artifact".into(), "decide_approval".into()];
    let procedure = content.id().unwrap();
    accepted(f.execute(LedgerCommand::RegisterProcedure { content }));
    accepted(f.execute(LedgerCommand::StartRun {
        run: f.run.clone(),
        procedure,
        environment: RunEnvironmentInput::default(),
        resumes: None,
    }));
    accepted(f.execute(f.start_attempt(&f.step)));
}

#[test]
fn only_a_current_linked_approve_in_a_completed_attempt_satisfies_the_gate() {
    use ApprovalDecision::{Approve, Reject};
    for (decisions, outcome) in [
        (vec![(Approve, true)], "completed"),
        (vec![(Reject, true)], "incomplete"),
        (vec![], "incomplete"),
        (vec![(Approve, false)], "incomplete"),
        (vec![(Approve, true), (Reject, false)], "incomplete"),
        (
            vec![(Approve, true), (Reject, false), (Approve, false)],
            "incomplete",
        ),
        (
            vec![(Approve, true), (Reject, false), (Approve, true)],
            "completed",
        ),
    ] {
        let f = Fixture::new();
        start_gated_run(&f);
        let linked = f.link(&f.step, 1);
        accepted(f.hub.execute(&linked, upload()));
        let action = upload().digest().unwrap();
        for (decision, link) in &decisions {
            let seen = f.hub.state(&f.ctx.tenant).unwrap().ledger.runs[&f.run].last_event_seq;
            let context = if *link { &linked } else { &f.ctx };
            accepted(f.hub.execute(
                context,
                Command::Ledger(approval(&f, &action, seen, *decision)),
            ));
        }
        accepted(f.execute(f.finish(&f.step, AttemptOutcome::Completed)));
        let result = accepted(f.execute(finish_run(&f)));
        let receipt = &result.artifacts[0];
        let bytes = f.hub.artifact(&f.ctx.tenant, receipt).unwrap();
        assert_eq!(&Digest::of(&bytes), receipt);
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["outcome"], outcome);
        let expected = if outcome == "completed" {
            serde_json::json!([])
        } else {
            serde_json::json!([RunIncompleteReason::NotApproved {
                step: f.step.clone()
            }])
        };
        assert_eq!(body["reasons"], expected);
        let state = f.replay();
        let run = &state.ledger.runs[&f.run];
        assert_eq!(run.receipt.as_ref(), Some(receipt));
        if decisions.is_empty() {
            assert!(body.get("approvals").is_none());
        } else {
            assert_eq!(body["approvals"], serde_json::json!(run.approvals));
            assert_eq!(body["approvals"][0]["action"], serde_json::json!(action));
            assert_eq!(
                body["approvals"][0]["reason"],
                "Reviewed the proposed action"
            );
            assert_eq!(body["approvals"][0]["actor"], "actor");
        }
    }
}

#[test]
fn one_current_action_can_approve_two_steps_and_one_rejection_revokes_both() {
    for reject in [false, true] {
        let f = Fixture::new();
        let second = StepId::parse("second").unwrap();
        let steps = [&f.step, &second];
        let content = ProcedureContent {
            name: ProcedureId::parse("two-approvals").unwrap(),
            parent: None,
            steps: steps
                .iter()
                .map(|step| ProcedureStep {
                    id: (*step).clone(),
                    title: "Review".into(),
                    expects: vec!["decide_approval".into()],
                    required: true,
                })
                .collect(),
        };
        let procedure = content.id().unwrap();
        accepted(f.execute(LedgerCommand::RegisterProcedure { content }));
        accepted(f.execute(LedgerCommand::StartRun {
            run: f.run.clone(),
            procedure,
            environment: RunEnvironmentInput::default(),
            resumes: None,
        }));
        let action = upload().digest().unwrap();
        let seq = || f.hub.state(&f.ctx.tenant).unwrap().ledger.runs[&f.run].last_event_seq;
        for step in steps {
            accepted(f.execute(f.start_attempt(step)));
            accepted(f.hub.execute(
                &f.link(step, 1),
                Command::Ledger(approval(&f, &action, seq(), ApprovalDecision::Approve)),
            ));
            accepted(f.execute(f.finish(step, AttemptOutcome::Completed)));
        }
        if reject {
            accepted(f.execute(approval(&f, &action, seq(), ApprovalDecision::Reject)));
        }
        let result = accepted(f.execute(finish_run(&f)));
        let bytes = f.hub.artifact(&f.ctx.tenant, &result.artifacts[0]).unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let reasons: Vec<_> = if reject {
            steps
                .iter()
                .map(|step| RunIncompleteReason::NotApproved {
                    step: (*step).clone(),
                })
                .collect()
        } else {
            Vec::new()
        };
        assert_eq!(body["reasons"], serde_json::json!(reasons));
        assert_eq!(
            body["outcome"],
            if reject { "incomplete" } else { "completed" }
        );
        f.replay();
    }
}

#[test]
fn an_approval_cannot_link_to_another_runs_open_attempt() {
    let f = Fixture::new();
    start_gated_run(&f);
    let open = f.hub.state(&f.ctx.tenant).unwrap();
    let other = RunId::parse("other").unwrap();
    accepted(f.execute(LedgerCommand::StartRun {
        run: other.clone(),
        procedure: open.ledger.runs[&f.run].environment.procedure.clone(),
        environment: RunEnvironmentInput::default(),
        resumes: None,
    }));
    accepted(f.execute(LedgerCommand::StartAttempt {
        run: other.clone(),
        step: f.step.clone(),
    }));
    let link = RunLink {
        run: other,
        step: f.step.clone(),
        attempt: 1,
    };
    let context = Context {
        run: Some(link.clone()),
        ..f.ctx.clone()
    };
    let command = Command::Ledger(approval(
        &f,
        &upload().digest().unwrap(),
        open.ledger.runs[&f.run].last_event_seq,
        ApprovalDecision::Approve,
    ));
    f.refuse(&context, command.clone(), "must name the same run");
    accepted(f.hub.execute(&f.link(&f.step, 1), command));
    f.replay();

    let mut events = f.log.read(&f.ctx.tenant).unwrap();
    let tampered = events.last_mut().unwrap();
    tampered.body.run = Some(link);
    tampered.digest = harness_core::canonical::digest(&tampered.body).unwrap();
    let error = harness_core::state::TenantState::replay(&events).unwrap_err();
    assert!(
        error.to_string().contains("must name the same run"),
        "{error}"
    );
}

#[test]
fn approval_free_receipts_keep_step_five_digests_and_legacy_finish_rules() {
    let f = Fixture::new();
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));
    let result = accepted(f.execute(finish_run(&f)));
    assert_eq!(
        result.artifacts[0].as_str(),
        "442b5cbc265161e1356c3a28df62d6e9d5b65ca056bae50573dd97322ec1b825"
    );
    f.replay();

    let f = Fixture::new();
    start_gated_run(&f);
    accepted(f.hub.execute(&f.link(&f.step, 1), upload()));
    accepted(f.execute(f.finish(&f.step, AttemptOutcome::Completed)));
    let receipt =
        Digest::parse("ad5a5d0711483a33a8dfe029aa06b6441e0b21dbb86724bf31c6bbe296087815").unwrap();
    f.log
        .append_all(
            &f.ctx.tenant,
            &f.ctx.actor,
            0,
            None,
            vec![
                EventKind::ArtifactAdded {
                    artifact: receipt.clone(),
                    size: 694,
                    media_type: "application/json".into(),
                    name: Some("run-receipt.json".into()),
                },
                EventKind::Ledger {
                    record: LedgerEvent::RunFinished {
                        run: f.run.clone(),
                        outcome: RunOutcome::Completed,
                        reasons: Vec::new(),
                        receipt: receipt.clone(),
                        approval_gated: false,
                    },
                },
            ],
        )
        .unwrap();
    let events = f.log.read(&f.ctx.tenant).unwrap();
    let state = harness_core::state::TenantState::replay(&events).unwrap();
    assert_eq!(state.ledger.runs[&f.run].receipt.as_ref(), Some(&receipt));
}

#[test]
fn reverse_lookups_use_exact_values_and_replayed_tenant_evidence() {
    let f = Fixture::new();
    let artifact = accepted(f.hub.execute(&f.ctx, upload())).artifacts[0].clone();
    let content = f.hub.state(&f.ctx.tenant).unwrap().ledger.procedures[&f.procedure].clone();
    let other = Context {
        tenant: TenantId::parse("other").unwrap(),
        ..f.ctx.clone()
    };
    accepted(f.hub.execute(&other, upload()));
    accepted(f.hub.execute(
        &other,
        Command::Ledger(LedgerCommand::RegisterProcedure { content }),
    ));
    let tagged = RunEnvironmentInput {
        skills: [("builder".into(), "3".into())].into(),
        models: [("planner".into(), "model-a".into())].into(),
        tools: [("worker".into(), "tool-a".into())].into(),
        inputs: [("source".into(), artifact.clone())].into(),
    };
    let start = |id: &str, environment| {
        Command::Ledger(LedgerCommand::StartRun {
            run: RunId::parse(id).unwrap(),
            procedure: f.procedure.clone(),
            environment,
            resumes: None,
        })
    };
    accepted(f.hub.execute(&f.ctx, start("z-input", tagged.clone())));
    accepted(f.hub.execute(&other, start("foreign", tagged)));
    accepted(
        f.hub.execute(
            &f.ctx,
            start(
                "a-output",
                RunEnvironmentInput {
                    skills: [
                        ("builder".into(), "30".into()),
                        ("other".into(), "3".into()),
                    ]
                    .into(),
                    models: [("model-a".into(), "model-aa".into())].into(),
                    tools: [("tool-a".into(), "tool-aa".into())].into(),
                    ..RunEnvironmentInput::default()
                },
            ),
        ),
    );
    let output = RunId::parse("a-output").unwrap();
    accepted(f.execute(LedgerCommand::StartAttempt {
        run: output.clone(),
        step: f.step.clone(),
    }));
    let linked = Context {
        run: Some(RunLink {
            run: output,
            step: f.step.clone(),
            attempt: 1,
        }),
        ..f.ctx.clone()
    };
    accepted(f.hub.execute(&linked, upload()));
    let state = f.replay();
    let foreign = Hub::open(f.dir.path()).verify(&other.tenant).unwrap();
    for (filter, expected) in [
        (
            RunFilter::Procedure(f.procedure.clone()),
            vec!["a-output", "z-input"],
        ),
        (
            RunFilter::Skill {
                name: "builder".into(),
                version: "3".into(),
            },
            vec!["z-input"],
        ),
        (RunFilter::Artifact(artifact), vec!["a-output", "z-input"]),
        (RunFilter::Model("model-a".into()), vec!["z-input"]),
        (RunFilter::Tool("tool-a".into()), vec!["z-input"]),
    ] {
        assert_eq!(
            state
                .ledger
                .find_runs(&filter)
                .map(RunId::as_str)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            foreign
                .ledger
                .find_runs(&filter)
                .map(RunId::as_str)
                .collect::<Vec<_>>(),
            ["foreign"]
        );
    }
    assert_eq!(
        state
            .ledger
            .find_runs(&RunFilter::Artifact(Digest::of(b"missing")))
            .count(),
        0
    );
}

#[test]
fn receipt_distinguishes_missing_skipped_and_reported_steps() {
    let f = Fixture::new();
    let reported = StepId::parse("reported").unwrap();
    let skipped = StepId::parse("skipped").unwrap();
    let mut content = f.hub.state(&f.ctx.tenant).unwrap().ledger.procedures[&f.procedure].clone();
    content.parent = Some(f.procedure.clone());
    for id in [&reported, &skipped] {
        content.steps.push(ProcedureStep {
            id: id.clone(),
            ..content.steps[0].clone()
        });
    }
    let procedure = content.id().unwrap();
    accepted(f.execute(LedgerCommand::RegisterProcedure {
        content: content.clone(),
    }));
    accepted(f.execute(LedgerCommand::StartRun {
        run: f.run.clone(),
        procedure: procedure.clone(),
        environment: RunEnvironmentInput::default(),
        resumes: None,
    }));
    accepted(f.execute(f.start_attempt(&reported)));
    let artifact = accepted(f.hub.execute(&f.link(&reported, 1), upload())).artifacts[0].clone();
    accepted(f.execute(LedgerCommand::FinishAttempt {
        run: f.run.clone(),
        step: reported.clone(),
        outcome: AttemptOutcome::Failed,
        reason: Some("Tool failed after uploading".into()),
        result: Some(artifact.clone()),
    }));
    accepted(f.execute(f.start_attempt(&reported)));
    accepted(f.execute(f.finish(&reported, AttemptOutcome::Refused)));

    accepted(f.execute(f.start_attempt(&skipped)));
    accepted(f.hub.execute(&f.link(&skipped, 1), upload()));
    accepted(f.execute(f.finish(&skipped, AttemptOutcome::Completed)));
    accepted(f.execute(f.deviation(&skipped, DeviationKind::Skipped, "No longer applicable")));
    let result = accepted(f.execute(finish_run(&f)));
    let digest = &result.artifacts[0];
    let reasons = vec![
        RunIncompleteReason::Missing {
            step: f.step.clone(),
        },
        RunIncompleteReason::NoObservedCompletion { step: reported },
        RunIncompleteReason::Skipped {
            step: skipped,
            deviation_index: 0,
        },
    ];
    let events = f.log.read(&f.ctx.tenant).unwrap();
    assert_eq!(
        events.last().unwrap().body.kind,
        EventKind::Ledger {
            record: LedgerEvent::RunFinished {
                run: f.run.clone(),
                outcome: RunOutcome::Incomplete,
                reasons: reasons.clone(),
                receipt: digest.clone(),
                approval_gated: true,
            },
        }
    );
    let bytes = f.hub.artifact(&f.ctx.tenant, digest).unwrap();
    assert_eq!(&Digest::of(&bytes), digest);
    let receipt: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(receipt["procedure"], serde_json::json!(procedure));
    assert_eq!(receipt["steps"], serde_json::json!(content.steps));
    assert_eq!(receipt["outcome"], "incomplete");
    assert_eq!(receipt["reasons"], serde_json::json!(reasons));
    assert_eq!(receipt["deviations"][0]["reason"], "No longer applicable");
    let run = &f.replay().ledger.runs[&f.run];
    assert_eq!(run.receipt.as_ref(), Some(digest));
    assert_eq!(receipt["environment"], serde_json::json!(run.environment));
    assert_eq!(receipt["attempts"], serde_json::json!(run.attempts));
    let attempt = &receipt["attempts"]["reported"][0];
    assert_eq!(attempt["finish"]["provenance"], "reported");
    assert_eq!(attempt["finish"]["reason"], "Tool failed after uploading");
    assert_eq!(attempt["finish"]["result"], serde_json::json!(artifact));
}

#[test]
fn linked_reupload_is_observed_and_a_closed_run_rejects_further_writes() {
    let f = Fixture::new();
    f.refuse(&f.ctx, Command::Ledger(finish_run(&f)), "was not found");
    let artifact = accepted(f.hub.execute(&f.ctx, upload())).artifacts[0].clone();
    let before = f.log.read(&f.ctx.tenant).unwrap();
    assert_eq!(
        accepted(f.hub.execute(&f.ctx, upload()))
            .artifacts
            .as_slice(),
        std::slice::from_ref(&artifact)
    );
    assert_eq!(f.log.read(&f.ctx.tenant).unwrap(), before);
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));
    accepted(f.execute(f.start_attempt(&f.step)));
    let linked = f.link(&f.step, 1);
    f.refuse(&f.ctx, Command::Ledger(finish_run(&f)), "open attempt");
    accepted(f.hub.execute(&linked, upload()));
    let events = f.log.read(&f.ctx.tenant).unwrap();
    let reference = &events.last().unwrap().body;
    assert_eq!(reference.run, linked.run);
    assert_eq!(
        reference.kind,
        EventKind::Ledger {
            record: LedgerEvent::ArtifactReferenced {
                artifact: artifact.clone()
            },
        }
    );
    accepted(f.execute(f.finish(&f.step, AttemptOutcome::Completed)));
    let result = accepted(f.execute(finish_run(&f)));
    let bytes = f.hub.artifact(&f.ctx.tenant, &result.artifacts[0]).unwrap();
    let receipt: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(receipt["outcome"], "completed");
    assert_eq!(receipt["reasons"], serde_json::json!([]));
    let attempt = &receipt["attempts"]["input"][0];
    assert_eq!(attempt["number"], 1);
    assert_eq!(attempt["linked_events"], serde_json::json!([reference.seq]));
    assert_eq!(
        attempt["linked_artifacts"][reference.seq.to_string()],
        serde_json::json!(artifact)
    );
    assert_eq!(attempt["finish"]["outcome"], "completed");
    assert_eq!(attempt["finish"]["provenance"], "observed");
    for command in [
        finish_run(&f),
        f.start_attempt(&f.step),
        f.finish(&f.step, AttemptOutcome::Failed),
        f.deviation(&f.step, DeviationKind::Changed, "no"),
    ] {
        f.refuse(&f.ctx, Command::Ledger(command), "finished");
    }
    f.refuse(&linked, upload(), "finished");
    assert!(f.replay().ledger.runs[&f.run].finished);
}

#[test]
fn a_valid_event_chain_with_a_wrong_receipt_digest_fails_replay() {
    let f = Fixture::new();
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));
    accepted(f.execute(finish_run(&f)));
    let dir = tempfile::tempdir().unwrap();
    let log = FsEventLog::new(dir.path());
    for event in f.log.read(&f.ctx.tenant).unwrap() {
        let mut kind = event.body.kind;
        if let EventKind::Ledger {
            record: LedgerEvent::RunFinished { receipt, .. },
        } = &mut kind
        {
            *receipt = Digest::of(b"wrong receipt");
        }
        log.append(&f.ctx.tenant, &event.body.actor, event.body.at_ms, kind)
            .unwrap();
    }
    assert_eq!(log.read(&f.ctx.tenant).unwrap().len(), 4);
    let error = Hub::open(dir.path()).verify(&f.ctx.tenant).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("does not match the replayed run"),
        "{error}"
    );
}

#[test]
fn linked_commands_require_an_expected_kind_and_the_current_open_attempt() {
    let f = Fixture::new();
    let linked = f.link(&f.step, 1);
    f.refuse(&linked, upload(), "was not found");
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));

    let extra = StepId::parse("unknown").unwrap();
    f.refuse(
        &f.ctx,
        Command::Ledger(f.start_attempt(&extra)),
        "step unknown",
    );
    f.refuse(&f.link(&extra, 1), upload(), "step unknown");
    f.refuse(
        &f.ctx,
        Command::Ledger(f.finish(&f.step, AttemptOutcome::Failed)),
        "no open attempt",
    );
    assert_eq!(
        accepted(f.execute(f.start_attempt(&f.step))).metadata["attempt"],
        1
    );
    f.refuse(
        &f.ctx,
        Command::Ledger(f.start_attempt(&f.step)),
        "already has an open attempt",
    );
    f.refuse(&linked, create_part(), "does not expect");
    f.refuse(
        &linked,
        Command::Ledger(f.finish(&f.step, AttemptOutcome::Completed)),
        "completion needs an observed linked event",
    );

    let mut failed = f.finish(&f.step, AttemptOutcome::Failed);
    if let LedgerCommand::FinishAttempt { reason, result, .. } = &mut failed {
        *reason = Some("not tried".into());
        *result = Some(Digest::of(b"reported result"));
    }
    accepted(f.execute(failed));
    f.refuse(&linked, upload(), "no open attempt");
    assert_eq!(
        accepted(f.execute(f.start_attempt(&f.step))).metadata["attempt"],
        2
    );
    f.refuse(&linked, upload(), "does not name the open attempt");
    let mut foreign = f.link(&f.step, 2);
    foreign.tenant = TenantId::parse("other-tenant").unwrap();
    f.refuse(&foreign, upload(), "was not found");
    let added = accepted(f.hub.execute(&f.link(&f.step, 2), upload()));
    accepted(f.execute(f.finish(&f.step, AttemptOutcome::Completed)));

    let state = f.replay();
    let attempts = &state.ledger.runs[&f.run].attempts[&f.step];
    let failed = attempts[0].finish.as_ref().unwrap();
    assert_eq!(failed.outcome, AttemptOutcome::Failed);
    assert_eq!(failed.provenance, Provenance::Reported);
    assert_eq!(failed.reason.as_deref(), Some("not tried"));
    assert_eq!(failed.result, Some(Digest::of(b"reported result")));
    assert!(attempts[0].linked_events.is_empty());
    assert_eq!(
        attempts[1].linked_events,
        vec![added.metadata["event_seq"].as_u64().unwrap()]
    );
    assert_eq!(
        attempts[1].finish.as_ref().unwrap().provenance,
        Provenance::Observed
    );
}

#[test]
fn a_deviation_allows_an_extra_step_or_changes_a_planned_steps_commands() {
    let f = Fixture::new();
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));
    let extra = StepId::parse("extra").unwrap();
    f.refuse(
        &f.ctx,
        Command::Ledger(f.deviation(&extra, DeviationKind::Added, " ")),
        "reason is empty",
    );
    f.refuse(
        &f.ctx,
        Command::Ledger(f.deviation(&extra, DeviationKind::Added, &"é".repeat(1001))),
        "exceeds 2000 bytes",
    );
    accepted(f.execute(f.deviation(&extra, DeviationKind::Skipped, "No longer needed")));
    f.refuse(
        &f.ctx,
        Command::Ledger(f.start_attempt(&extra)),
        "step extra",
    );
    accepted(f.execute(f.deviation(&extra, DeviationKind::Changed, "Alternate command")));
    f.refuse(
        &f.ctx,
        Command::Ledger(f.start_attempt(&extra)),
        "step extra",
    );
    accepted(f.execute(f.deviation(&extra, DeviationKind::Added, "Gather another input")));
    assert_eq!(
        accepted(f.execute(f.start_attempt(&extra))).metadata["attempt"],
        1
    );
    accepted(f.hub.execute(&f.link(&extra, 1), upload()));
    accepted(f.execute(f.finish(&extra, AttemptOutcome::Completed)));

    accepted(f.execute(f.start_attempt(&f.step)));
    f.refuse(&f.link(&f.step, 1), create_part(), "does not expect");
    accepted(f.execute(f.deviation(
        &f.step,
        DeviationKind::Changed,
        "Use a part instead of a file",
    )));
    accepted(f.hub.execute(&f.link(&f.step, 1), create_part()));
    let run = &f.replay().ledger.runs[&f.run];
    assert_eq!(run.deviations.len(), 4);
    assert_eq!(run.attempts[&extra][0].linked_events.len(), 1);
    assert_eq!(run.attempts[&f.step][0].linked_events.len(), 1);
}

#[test]
fn a_reason_that_holds_a_credential_is_refused_but_an_old_one_still_replays() {
    let f = Fixture::new();
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));
    accepted(f.execute(f.start_attempt(&f.step)));
    let secret = "401 for Authorization: Bearer sk-made-up-0123456789";
    let finish = |reason: &str| LedgerCommand::FinishAttempt {
        run: f.run.clone(),
        step: f.step.clone(),
        outcome: AttemptOutcome::Failed,
        reason: Some(reason.into()),
        result: None,
    };
    let seen = f.hub.state(&f.ctx.tenant).unwrap().ledger.runs[&f.run].last_event_seq;
    for command in [
        finish(secret),
        f.deviation(&f.step, DeviationKind::Changed, secret),
        LedgerCommand::DecideApproval {
            run: f.run.clone(),
            action: Digest::of(b"action"),
            seen,
            decision: ApprovalDecision::Approve,
            reason: secret.into(),
        },
    ] {
        let refusal = f.refuse(&f.ctx, Command::Ledger(command), "credential pattern");
        assert!(!refusal.summary.contains("sk-made-up"));
    }

    // A log written before the rule holds the same text and still reads.
    f.log
        .append(
            &f.ctx.tenant,
            &f.ctx.actor,
            1_795_000_000_000,
            EventKind::Ledger {
                record: LedgerEvent::AttemptFinished {
                    run: f.run.clone(),
                    step: f.step.clone(),
                    attempt: 1,
                    finish: AttemptFinish {
                        outcome: AttemptOutcome::Failed,
                        provenance: Provenance::Reported,
                        reason: Some(secret.into()),
                        result: None,
                    },
                },
            },
        )
        .unwrap();
    let old = Hub::open(f.dir.path()).verify(&f.ctx.tenant).unwrap();
    let finish = old.ledger.runs[&f.run].attempts[&f.step][0].finish.as_ref();
    assert_eq!(finish.unwrap().reason.as_deref(), Some(secret));
}

#[test]
fn start_run_pins_the_environment_and_refuses_invalid_inputs_without_writing() {
    let f = Fixture::new();
    let start = |env| Command::Ledger(f.start_run(env));
    let mut unknown_input = RunEnvironmentInput::default();
    unknown_input
        .inputs
        .insert("spec".into(), Digest::of(b"not stored"));
    f.refuse(&f.ctx, start(unknown_input), "run input artifact");

    let mut secret = RunEnvironmentInput::default();
    let fake_credential = "ghp_synthetic_test_marker";
    secret
        .models
        .insert("planner".into(), fake_credential.into());
    let refusal = f.refuse(&f.ctx, start(secret), "credential pattern");
    assert!(!refusal.summary.contains(fake_credential));

    let mut too_many = RunEnvironmentInput::default();
    for i in 0..33 {
        too_many.skills.insert(format!("skill-{i}"), "1".into());
    }
    f.refuse(&f.ctx, start(too_many), "more than 32 entries");
    let mut too_long = RunEnvironmentInput::default();
    too_long.tools.insert("x".into(), "é".repeat(128));
    f.refuse(&f.ctx, start(too_long), "exceeds 256 bytes");

    let input = accepted(f.hub.execute(&f.ctx, upload())).artifacts[0].clone();
    let mut env = RunEnvironmentInput::default();
    env.inputs.insert("spec".into(), input.clone());
    env.models.insert("planner".into(), "model@version".into());
    env.tools.insert("driver".into(), "1".into());
    env.skills.insert("prepare".into(), "3".into());

    let resume = |resumes| {
        Command::Ledger(LedgerCommand::StartRun {
            run: RunId::parse("continuation").unwrap(),
            procedure: f.procedure.clone(),
            environment: RunEnvironmentInput::default(),
            resumes: Some(resumes),
        })
    };
    f.refuse(&f.ctx, resume(f.run.clone()), "resumed run");
    f.refuse(
        &f.ctx,
        Command::Ledger(LedgerCommand::StartRun {
            run: f.run.clone(),
            procedure: Digest::of(b"not registered"),
            environment: RunEnvironmentInput::default(),
            resumes: None,
        }),
        "procedure",
    );

    accepted(f.hub.execute(&f.ctx, start(env.clone())));
    f.refuse(&f.ctx, start(env.clone()), "already exists");
    accepted(f.hub.execute(&f.ctx, resume(f.run.clone())));
    let replayed = f.replay();
    let environment = &replayed.ledger.runs[&f.run].environment;
    assert_eq!(environment.harness_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(environment.procedure, f.procedure);
    assert_eq!(environment.skills, env.skills);
    assert_eq!(environment.models.reported, env.models);
    assert_eq!(environment.tools.reported, env.tools);
    assert_eq!(environment.inputs["spec"], input);
    assert_eq!(
        replayed.ledger.runs[&RunId::parse("continuation").unwrap()].resumes,
        Some(f.run)
    );
}

#[test]
fn reported_refusals_never_reopen_and_attempts_are_capped_per_step() {
    let f = Fixture::new();
    accepted(f.execute(f.start_run(RunEnvironmentInput::default())));
    let limit = 2 * harness_core::research::MAX_TRIALS;
    for n in 1..=limit {
        assert_eq!(
            accepted(f.execute(f.start_attempt(&f.step))).metadata["attempt"],
            n
        );
        accepted(f.execute(f.finish(&f.step, AttemptOutcome::Refused)));
    }
    f.refuse(
        &f.ctx,
        Command::Ledger(f.start_attempt(&f.step)),
        &format!("already has {limit} attempts"),
    );
    let replayed = f.replay();
    let attempts = &replayed.ledger.runs[&f.run].attempts[&f.step];
    assert_eq!(attempts.len(), limit);
    let finish = attempts[limit - 1].finish.as_ref().unwrap();
    assert_eq!(finish.outcome, AttemptOutcome::Refused);
    assert_eq!(finish.provenance, Provenance::Reported);
}
