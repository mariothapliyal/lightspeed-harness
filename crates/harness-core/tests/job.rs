//! Machining jobs on the hub (docs/21-jobs-and-setup-sheets.md, step A1):
//! import, the pipeline run, recheck and the reads, with a stand-in engine so
//! each rule can be driven exactly. The real engine is proved in
//! `harness-cam/tests/engine.rs` and end to end through `lsh`.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use common::{ok, refused};
use harness_core::canonical;
use harness_core::event::{EventKind, FsEventLog};
use harness_core::hub::Clock;
use harness_core::job::approval::ApprovalBasis;
use harness_core::job::release::GateFailure;
use harness_core::job::reports;
use harness_core::job::{
    AxisSpan, CamEngine, EngineRun, GateEvidence, GateInput, GateOutcome, JobCommand, JobEvent,
    LibraryTool, LibraryToolRef, ManifestSummary, OperationRef, ProfileIdentity, Program, Released,
    Stage, StockSize, Stopped, ToolCheck, TypedTool, WorkEstimate,
};
use harness_core::ledger::{
    ApprovalDecision, AttemptOutcome, ProcedureContent, ProcedureStep, RunEnvironmentInput,
};
use harness_core::product::ProductCommand;
use harness_core::sourcing::SourcingCommand;
use harness_core::state::TenantState;
use harness_core::tooling::ToolingCommand;
use harness_core::{
    ActorId, Command, Context, Digest, Error, Hub, JobId, LedgerCommand, PartId, ProcedureId, Role,
    RunId, RunLink, StepId, TenantId, ToolAssemblyId, ToolResult,
};
use serde_json::{json, Value};

/// Not common's clock: these tests rely on this time.
struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_797_000_000_000
    }
}

/// What the stand-in engine does on its next runs.
#[derive(Default)]
struct Script {
    /// Breaks the engine's own summary, so it disagrees with its reports:
    /// "findings" drops its findings, "matched" says the decode did not match.
    /// "outputs" leaves out the stage 8 report with no stop, and "reports"
    /// stores a stage 5 report that names another plan.
    lie: Option<&'static str>,
    /// Changes every digest, as a different engine build would.
    salt: String,
    revision: u32,
    /// Signals when a run starts, then waits for the go-ahead.
    pause: Option<(Sender<()>, Receiver<()>)>,
    runs: u32,
    /// Replaces the text `post` gives, as a changed post would.
    repost: Option<String>,
    /// The evidence each gate run was given, oldest first.
    gates: Vec<GateEvidence>,
    /// Makes `post` fail, as an engine that cannot post the plan again.
    post_fails: bool,
    /// Makes `release` name a release digest its record does not hash to.
    wrong_release_digest: bool,
}

#[derive(Clone, Default)]
struct StandIn(Arc<Mutex<Script>>);

fn d(text: &str) -> Digest {
    Digest::of(text.as_bytes())
}

impl CamEngine for StandIn {
    fn revision(&self) -> u32 {
        self.0.lock().unwrap().revision.max(1)
    }

    fn read(&self, manifest: &[u8]) -> Result<ManifestSummary, Error> {
        let value: Value = serde_json::from_slice(manifest)?;
        let field = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let typed: Vec<TypedTool> = serde_json::from_value(value["typed_tools"].clone())
            .map_err(|error| Error::invalid("job manifest", error.to_string()))?;
        Ok(ManifestSummary {
            tenant: TenantId::parse(&field("tenant"))?,
            job_id: field("job_id"),
            revision: Digest::parse(&field("revision"))?,
            machine_profile_id: "mill-1-profile".into(),
            machine_profile_version: "1".into(),
            // X 300, Y 200 and Z 150 unless the manifest names its `axes`.
            linear_axes: match value.get("axes") {
                Some(axes) => serde_json::from_value(axes.clone())
                    .map_err(|error| Error::invalid("job manifest", error.to_string()))?,
                None => [("X", 300.0), ("Y", 200.0), ("Z", 150.0)]
                    .map(|(name, span_mm)| AxisSpan {
                        name: name.into(),
                        span_mm,
                    })
                    .to_vec(),
            },
            dialect_id: "iso".into(),
            post_version: "1".into(),
            work_coordinate_code: "G54".into(),
            stock_record_id: field("stock"),
            divisions: serde_json::from_value(value["divisions"].clone()).unwrap_or([10, 10, 10]),
            fixture_record_ids: serde_json::from_value(value["fixtures"].clone())
                .unwrap_or_default(),
            typed_tools: typed,
            operations: vec![OperationRef {
                id: "op1".into(),
                tool_record_id: "t1".into(),
            }],
            material: match value.get("material") {
                Some(material) => material.as_str().map(str::to_owned),
                None => Some("6061-T6".into()),
            },
            stock_size: match value.get("stock_size") {
                Some(Value::Null) => None,
                Some(size) => Some(
                    serde_json::from_value(size.clone())
                        .map_err(|error| Error::invalid("job manifest", error.to_string()))?,
                ),
                None => Some(StockSize::Box {
                    size_mm: [40.0, 30.0, 12.0],
                }),
            },
            verification_subdivisions: 4,
            display: json!({"header": [{"label": "Material", "value": "6061-T6"}]}),
        })
    }

    /// The profile is `mill-1-profile` version 1 unless the manifest names
    /// another `profile_version`, and its digest follows the two.
    fn profile(&self, manifest: &[u8]) -> Result<ProfileIdentity, Error> {
        let value: Value = serde_json::from_slice(manifest)?;
        let version = value["manifest"]["profile_version"]
            .as_str()
            .unwrap_or("1")
            .to_owned();
        if version == "unreadable" {
            return Err(Error::invalid("job manifest", "its profile cannot be read"));
        }
        Ok(ProfileIdentity {
            machine_profile_id: "mill-1-profile".into(),
            machine_profile_digest: d(&format!("profile mill-1-profile {version}")),
            machine_profile_version: version,
            dialect_id: "iso".into(),
            post_version: "1".into(),
            // The other controller settings, "1" unless the manifest names some.
            controller_digest: d(&format!(
                "controller {}",
                value["manifest"]["controller"].as_str().unwrap_or("1")
            )),
        })
    }

    /// The marks are taken out here by hand, not by the hub's own code.
    fn check_marked(&self, resolved: &[u8], plan: &[u8], text: &str) -> Result<(), Error> {
        let kept: String = text
            .split_inclusive('\n')
            .skip_while(|line| line.starts_with('('))
            .collect();
        if kept == self.post(resolved, plan)?.text() {
            Ok(())
        } else {
            Err(Error::invalid(
                "marked program",
                "its moves are not the plan's",
            ))
        }
    }

    fn resolve(&self, manifest: &[u8], library: &[LibraryTool]) -> Result<Vec<u8>, Error> {
        let manifest: Value = serde_json::from_slice(manifest)?;
        let tools: Vec<Value> = library
            .iter()
            .map(|tool| {
                json!({"id": tool.record_id, "station": tool.station,
                       "tool": format!("{:?}", tool.tool),
                       "sections": tool.structural_sections.len()})
            })
            .collect();
        // The finished part envelope sits where the real engine's resolved
        // manifest holds it, for the gate's part size check.
        Ok(serde_json::to_vec(
            &json!({"manifest": manifest, "library": tools, "target": manifest["target"]}),
        )?)
    }

    fn estimate(&self, resolved: &[u8]) -> Result<Option<WorkEstimate>, Error> {
        let value: Value = serde_json::from_slice(resolved)?;
        let [x, y, z]: [u64; 3] =
            serde_json::from_value(value["manifest"]["divisions"].clone()).unwrap_or([10, 10, 10]);
        Ok(Some(WorkEstimate {
            cells: x * y * z,
            moves: value["manifest"]["moves"].as_u64().unwrap_or(10),
            subdivisions: 4,
            metal: value["manifest"]["metal"].as_u64().unwrap_or(0),
        }))
    }

    fn run(&self, resolved: &[u8]) -> Result<EngineRun, Error> {
        let (lie, salt) = {
            let mut script = self.0.lock().unwrap();
            script.runs += 1;
            if let Some((started, go)) = &script.pause {
                started.send(()).unwrap();
                go.recv_timeout(Duration::from_secs(30)).unwrap();
            }
            (script.lie, script.salt.clone())
        };
        let value: Value = serde_json::from_slice(resolved)?;
        let outcome = value["manifest"]["outcome"].as_str().unwrap_or("clean");
        let m = Digest::of(resolved);
        let key = |name: &str| d(&format!("{name}/{m}/{salt}"));
        let plan = json!({"manifest_digest": m, "plan_digest": key("plan"),
                          "estimated_cycle_time_s": 42.5, "operations": []});
        let finding = |stage: &str| {
            json!({"id": key(&format!("finding-{stage}")), "stage": stage,
                   "severity": "blocking", "code": "spindle_power_exceeded",
                   "operation_id": "op1", "move_index": 3,
                   "detail": "Needs 4.1 kW; the spindle gives 2.2 kW."})
        };
        let findings: Vec<Value> = match outcome {
            "findings" => vec![finding("stage5_plan")],
            "uncertain" => vec![{
                let mut f = finding("stage5_plan");
                f["severity"] = json!("uncertain");
                f["code"] = json!("target_leftover");
                f
            }],
            "many" => (0..value["manifest"]["findings"].as_u64().unwrap_or(0))
                .map(|n| finding(&format!("stage5_plan-{n}")))
                .map(|mut f| {
                    f["stage"] = json!("stage5_plan");
                    f
                })
                .collect(),
            _ => Vec::new(),
        };
        let stage5 = json!({"manifest_digest": m, "plan_digest": key("plan"),
            "verification_digest": key("stage5"), "simulation_completed": true,
            "findings": findings, "initial_stock_volume": {"lower_mm3": 1000.0}});
        let program = key("program");
        let agreement = json!({"manifest_digest": m, "plan_digest": key("plan"),
            "program_digest": program, "agreement_digest": key("agreement"),
            "matched": true, "mismatches": []});
        let stage8 = json!({"manifest_digest": m, "program_digest": program,
            "stage5_verification_digest": key("stage5"),
            "reverification_digest": key("stage8"), "simulation_completed": true,
            "agreed_with_stage5": true, "findings": [], "disagreements": []});
        let bytes = |value: &Value| serde_json::to_vec(value).unwrap();
        let mut run = if outcome == "compile" {
            EngineRun {
                stopped: Some(Stopped {
                    stage: Stage::Compile,
                    error: "the stock box is empty".into(),
                }),
                ..EngineRun::default()
            }
        } else if outcome == "stop" {
            EngineRun {
                stopped: Some(Stopped {
                    stage: Stage::Verify,
                    error: "the tool cannot reach the floor of the pocket".into(),
                }),
                plan: Some(bytes(&plan)),
                ..EngineRun::default()
            }
        } else {
            EngineRun {
                plan: Some(bytes(&plan)),
                stage5: Some(bytes(&stage5)),
                agreement: Some(bytes(&agreement)),
                stage8: Some(bytes(&stage8)),
                program_digest: Some(program.clone()),
                ..EngineRun::default()
            }
        };
        let derived = reports::derive(&m, run.program_digest.as_ref(), &run.outputs())?;
        run.findings = derived.findings;
        run.facts = derived.facts;
        match lie {
            Some("findings") => run.findings.clear(),
            Some("matched") => run.facts.decode_matched = Some(false),
            Some("outputs") => run.stage8 = None,
            Some("reports") => {
                let mut broken = stage5.clone();
                broken["plan_digest"] = json!(key("another plan"));
                run.stage5 = Some(bytes(&broken));
            }
            _ => {}
        }
        run.operations =
            json!([{"id": "op1", "time": {"value": 42.5, "unit": "s", "text": "42.5 s"}}]);
        Ok(run)
    }

    fn sheet(&self, resolved: &[u8], plan: &[u8]) -> Result<Value, Error> {
        let value: Value = serde_json::from_slice(resolved)?;
        let plan: Value = serde_json::from_slice(plan)?;
        if plan["manifest_digest"] != json!(Digest::of(resolved)) {
            return Err(Error::invalid(
                "setup sheet",
                "the stored plan is not for this manifest",
            ));
        }
        let tools: Vec<Value> = value["library"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| {
                json!({"record_id": tool["id"], "station": tool["station"],
                       "diameter": {"value": 6.0, "unit": "mm", "text": "6 mm"}, "flutes": 3,
                       "gauge_length": {"value": 70.0, "unit": "mm", "text": "70 mm"}})
            })
            .collect();
        Ok(json!({
            "header": {"machine_profile": "mill-1-profile version 1", "dialect": "iso",
                       "post_version": "1", "work_coordinate_code": "G54"},
            "stock": {"record_id": value["manifest"]["stock"], "size_text": "40 by 30 by 12 mm"},
            "cutting_material": "6061-T6",
            "work_zero": {"code": "G54"},
            "fixtures": [{"record_id": "vise-1", "frame": "part"}],
            "tools": tools,
            "operations": [{"id": "op1", "time": {"value": 42.5, "unit": "s", "text": "42.5 s"}}],
            "time": {"total": {"value": plan["estimated_cycle_time_s"], "unit": "s"}},
        }))
    }

    fn post(&self, resolved: &[u8], plan: &[u8]) -> Result<Program, Error> {
        if self.0.lock().unwrap().post_fails {
            return Err(Error::invalid("program", "the post cannot be run"));
        }
        let plan: Value = serde_json::from_slice(plan)?;
        if plan["manifest_digest"] != json!(Digest::of(resolved)) {
            return Err(Error::invalid(
                "program",
                "the stored plan is not for this manifest",
            ));
        }
        Ok(Program::new(self.program_text(resolved)))
    }

    fn release(&self, input: &GateInput<'_>) -> Result<GateOutcome, Error> {
        if input.program.text() != self.program_text(input.resolved) {
            return Err(Error::invalid(
                "program",
                "it is not the program the stored plan posts",
            ));
        }
        let wrong_release_digest = {
            let mut script = self.0.lock().unwrap();
            script.gates.push(input.evidence.clone());
            script.wrong_release_digest
        };
        stand_in_gate(input, wrong_release_digest)
    }
}

impl StandIn {
    /// The program text: the run hashes exactly this, so its digest is the
    /// result's program digest unless `repost` changes it.
    fn program_text(&self, resolved: &[u8]) -> String {
        let script = self.0.lock().unwrap();
        match &script.repost {
            Some(text) => text.clone(),
            None => format!("program/{}/{}", Digest::of(resolved), script.salt),
        }
    }

    /// The evidence the last gate run was given.
    fn last_gate(&self) -> GateEvidence {
        self.0.lock().unwrap().gates.last().cloned().unwrap()
    }
}

/// The stand-in's gate: a few of the real gate's rules, enough to see the
/// hub place each failure under its condition. Like the real gate, it fails
/// any acceptance or approval the hub gives it for another manifest or
/// program, so a hub that gives the wrong ones is caught here too. The real
/// gate is proved in `harness-cam` and through `lsh`.
fn stand_in_gate(input: &GateInput<'_>, wrong_release_digest: bool) -> Result<GateOutcome, Error> {
    let resolved: Value = serde_json::from_slice(input.resolved)?;
    let manifest = &resolved["manifest"];
    let m = Digest::of(input.resolved);
    let stage5: Value = serde_json::from_slice(input.stage5)?;
    let stage8: Value = serde_json::from_slice(input.stage8)?;
    let e = input.evidence;
    let mut failures = Vec::new();
    let clearance = &e.revision_clearance;
    if clearance.open_blocking_requirements + clearance.open_questions > 0 {
        failures.push(GateFailure::RevisionNotClear {
            detail: "open items".into(),
        });
    }
    if !e.geometry_check.passed {
        failures.push(GateFailure::GeometryNotPassed {
            detail: "not passed".into(),
        });
    }
    // As the real gate: an acceptance of another manifest, or of a finding
    // the result does not have, fails condition 4.
    for acceptance in &e.acceptances {
        let known = stage5["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["id"] == json!(acceptance.finding_id));
        if !known {
            failures.push(GateFailure::InvalidFindingAcceptance {
                finding_id: acceptance.finding_id.clone(),
                detail: "finding acceptance references an unknown finding_id".into(),
            });
        }
        if acceptance.manifest_digest != m {
            failures.push(GateFailure::StaleOrMismatchedHash {
                condition: 4,
                component: "finding_acceptance.manifest_digest".into(),
                expected: m.clone(),
                got: acceptance.manifest_digest.clone(),
            });
        }
    }
    for finding in stage5["findings"].as_array().unwrap() {
        let id = Digest::parse(finding["id"].as_str().unwrap()).unwrap();
        if finding["severity"] == "uncertain" {
            failures.push(GateFailure::UncertainFindingCannotBeReleased {
                finding_id: id,
                detail: "uncertain".into(),
            });
        } else if !e
            .acceptances
            .iter()
            .any(|a| a.finding_id == id && a.manifest_digest == m)
        {
            failures.push(GateFailure::UnacceptedFinding {
                finding_id: id,
                detail: "blocking".into(),
            });
        }
    }
    if stage8["program_digest"] != json!(input.program.digest()) {
        failures.push(GateFailure::StaleOrMismatchedHash {
            condition: 5,
            component: "stage8.program_digest".into(),
            expected: input.program.digest().clone(),
            got: Digest::parse(stage8["program_digest"].as_str().unwrap()).unwrap(),
        });
    }
    if e.qualification.check_order_and_completeness() != Ok(true) {
        failures.push(GateFailure::UnqualifiedMachineOrPost {
            detail: "all four ordered qualification steps must be completed".into(),
        });
    }
    let shop = &e.shop_records;
    let mut wanted = vec![("stock", manifest["stock"].as_str().unwrap().to_owned())];
    for fixture in manifest["fixtures"].as_array().unwrap() {
        wanted.push(("fixture", fixture.as_str().unwrap().to_owned()));
    }
    for tool in manifest["typed_tools"].as_array().unwrap() {
        wanted.push(("tool", tool["record_id"].as_str().unwrap().to_owned()));
    }
    for tool in resolved["library"].as_array().unwrap() {
        wanted.push(("tool", tool["id"].as_str().unwrap().to_owned()));
    }
    for (kind, record_id) in wanted {
        let records = match kind {
            "stock" => &shop.stock_records,
            "fixture" => &shop.fixture_records,
            _ => &shop.tool_records,
        };
        if !records.contains_key(&record_id) {
            failures.push(GateFailure::MissingShopRecord {
                kind: kind.into(),
                record_id,
            });
        }
    }
    // As the real gate: an approval of another manifest or program fails
    // condition 8, and only approvals of this manifest and program count.
    let mut approvers = Vec::new();
    for approval in &e.approvals {
        if approval.manifest_digest != m {
            failures.push(GateFailure::StaleOrMismatchedHash {
                condition: 8,
                component: "release_approval.manifest_digest".into(),
                expected: m.clone(),
                got: approval.manifest_digest.clone(),
            });
        } else if &approval.program_digest != input.program.digest() {
            failures.push(GateFailure::StaleOrMismatchedHash {
                condition: 8,
                component: "release_approval.program_digest".into(),
                expected: input.program.digest().clone(),
                got: approval.program_digest.clone(),
            });
        } else {
            approvers.push(approval.approver.clone());
        }
    }
    if approvers.is_empty() {
        failures.push(GateFailure::MissingApproval {
            detail: "no approval".into(),
        });
    }
    if !failures.is_empty() {
        return Ok(GateOutcome::Refused(failures));
    }
    // A release record and an evidence bundle shaped like the real gate's,
    // with the fields the hub checks on verify.
    let plan: Value = serde_json::from_slice(input.plan)?;
    let agreement: Value = serde_json::from_slice(input.agreement)?;
    let digests = json!({
        "tenant": e.tenant,
        "revision": clearance.revision,
        "manifest_digest": m,
        "program_digest": input.program.digest(),
        "stage5_verification_digest": stage5["verification_digest"],
        "decode_agreement_digest": agreement["agreement_digest"],
        "stage8_reverification_digest": stage8["reverification_digest"],
    });
    let mut record = digests.clone();
    record["autonomy_level"] = json!("a1");
    record["approvers"] = json!(approvers);
    let release_record = canonical::to_bytes(&record)?;
    let release_digest = if wrong_release_digest {
        d("not the record")
    } else {
        Digest::of(&release_record)
    };
    let mut evidence = digests;
    evidence["plan_digest"] = plan["plan_digest"].clone();
    evidence["approvals"] = json!(e.approvals.len());
    Ok(GateOutcome::Passed(Released {
        release_digest,
        release_record,
        evidence_bundle: serde_json::to_vec(&evidence)?,
        setup_sheet: b"{\"sheet\": \"the gate's own\"}".to_vec(),
    }))
}

fn tenant(name: &str) -> TenantId {
    TenantId::parse(name).unwrap()
}

fn staff(name: &str) -> Context {
    Context {
        tenant: tenant(name),
        actor: ActorId::parse("mario").unwrap(),
        role: Role::Staff,
        run: None,
    }
}

fn customer() -> Context {
    Context {
        role: Role::Customer,
        ..staff("acme")
    }
}

thread_local! {
    /// The data folder of the last hub this test opened, for [`old_step`].
    static ROOT: std::cell::RefCell<std::path::PathBuf> = Default::default();
}

fn hub_with(root: &Path, engine: &StandIn) -> Hub {
    ROOT.with(|last| *last.borrow_mut() = root.to_path_buf());
    Hub::with_clock(root, Box::new(FixedClock))
        .with_shop(tenant("shop"))
        .with_cam(Box::new(engine.clone()))
}

fn job(hub: &Hub, command: JobCommand) -> ToolResult {
    hub.execute(&staff("acme"), Command::Job(command))
}

fn tooling(hub: &Hub, command: Value) -> ToolResult {
    tooling_in(hub, "shop", command)
}

/// Builds a tooling command from its JSON form, `{"kind", "arguments"}`.
fn tooling_in(hub: &Hub, tenant: &str, command: Value) -> ToolResult {
    fn get<T: serde::de::DeserializeOwned>(args: &Value, key: &str) -> T {
        serde_json::from_value(args[key].clone()).unwrap()
    }
    let args = &command["arguments"];
    let assembly = || ToolAssemblyId::parse(args["assembly"].as_str().unwrap()).unwrap();
    let command = match command["kind"].as_str().unwrap() {
        "define_cutter" => ToolingCommand::DefineCutter {
            cutter: get(args, "cutter"),
            spec: get(args, "spec"),
        },
        "define_holder" => ToolingCommand::DefineHolder {
            holder: get(args, "holder"),
            spec: get(args, "spec"),
        },
        "declare_capacity" => ToolingCommand::DeclareCapacity {
            machine: get(args, "machine"),
            spec: get(args, "spec"),
        },
        "assemble" => ToolingCommand::Assemble {
            assembly: assembly(),
            spec: get(args, "spec"),
        },
        "load" => ToolingCommand::Load {
            assembly: assembly(),
            machine: get(args, "machine"),
            station: get(args, "station"),
        },
        "unload" => ToolingCommand::Unload {
            assembly: assembly(),
        },
        "measure" => ToolingCommand::Measure {
            assembly: assembly(),
            measurement: get(args, "measurement"),
        },
        "dismantle" => ToolingCommand::Dismantle {
            assembly: assembly(),
            reason: get(args, "reason"),
        },
        "set_status" => ToolingCommand::SetStatus {
            serial: get(args, "serial"),
            status: get(args, "status"),
            reason: get(args, "reason"),
        },
        other => panic!("no tooling command {other}"),
    };
    hub.execute(&staff(tenant), Command::Tooling(command))
}

fn job_id(text: &str) -> JobId {
    JobId::parse(text).unwrap()
}

fn seq(hub: &Hub, name: &str) -> u64 {
    hub.state(&tenant(name)).unwrap().seq
}

/// The shop: mill-1 with tool t1 loaded at station 1 and measured, and t2
/// assembled but not loaded.
fn shop_floor(hub: &Hub) {
    shop_floor_in(hub, "shop");
}

fn shop_floor_in(hub: &Hub, shop: &str) {
    let tooling = |hub: &Hub, command: Value| tooling_in(hub, shop, command);
    let machine: harness_core::shop::MachineProfile = serde_json::from_value(json!({
        "name": "mill-1", "travel_mm": [300.0, 200.0, 150.0], "materials": ["6061-T6"],
        "tools": [{"diameter_mm": 6.0, "reach_mm": 20.0}]
    }))
    .unwrap();
    ok(hub.execute(
        &staff(shop),
        Command::DeclareMachineProfile { content: machine },
    ));
    for command in [
        json!({"kind": "define_cutter", "arguments": {"cutter": "em6", "spec": {
            "kind": "flat", "diameter_mm": 6.0, "shank_diameter_mm": 6.0, "flutes": 3,
            "cutting_length_mm": 15.0, "overall_length_mm": 50.0, "substrate": "carbide"}}}),
        json!({"kind": "define_holder", "arguments": {"holder": "bt30-er", "spec": {
            "kind": "collet_chuck", "interface": "BT30", "clamp_min_mm": 3.0, "clamp_max_mm": 10.0,
            "projection_mm": 40.0,
            "body": [{"z_mm": 0.0, "radius_mm": 10.0}, {"z_mm": 15.0, "radius_mm": 10.0},
                     {"z_mm": 15.0, "radius_mm": 16.0}, {"z_mm": 40.0, "radius_mm": 16.0}],
            "min_grip_mm": 15.0, "mass_g": 820.0}}}),
        json!({"kind": "declare_capacity", "arguments": {"machine": "mill-1", "spec": {
            "changer": "automatic", "stations": 6, "spindle_interface": "BT30"}}}),
    ] {
        ok(tooling(hub, command));
    }
    for (id, serial) in [("t1", "em6-001"), ("t2", "em6-002")] {
        ok(tooling(
            hub,
            json!({"kind": "assemble", "arguments": {"assembly": id, "spec": {
                "cutter": "em6", "serial": serial, "holder": "bt30-er", "stick_out_mm": 30.0,
                "gauge_tolerance_mm": 0.05, "diameter_tolerance_mm": 0.02}}}),
        ));
    }
    ok(tooling(
        hub,
        json!({"kind": "load", "arguments": {"assembly": "t1", "machine": "mill-1", "station": 1}}),
    ));
    ok(measure_in(hub, shop, 70.0));
}

fn measure(hub: &Hub, gauge: f64) -> ToolResult {
    measure_in(hub, "shop", gauge)
}

fn measure_in(hub: &Hub, shop: &str, gauge: f64) -> ToolResult {
    tooling_in(
        hub,
        shop,
        json!({"kind": "measure", "arguments": {"assembly": "t1", "measurement": {
            "gauge_length_mm": gauge, "diameter_mm": 5.995, "method": "presetter",
            "instrument": "presetter PS-1"}}}),
    )
}

/// A part with one revision in tenant acme. Returns the revision.
fn workspace(hub: &Hub, part: &str) -> Digest {
    let ctx = staff("acme");
    ok(hub.execute(
        &ctx,
        Command::CreatePart {
            part: PartId::parse(part).unwrap(),
            name: format!("Part {part}"),
        },
    ));
    let added = ok(hub.execute(
        &ctx,
        Command::AddArtifact {
            bytes: format!("solid {part}").into_bytes(),
            media_type: "model/step".into(),
            name: Some(format!("{part}.step")),
        },
    ));
    let result = ok(hub.execute(
        &ctx,
        Command::CreateRevision {
            part: PartId::parse(part).unwrap(),
            parent: None,
            artifacts: BTreeMap::from([("geometry".to_owned(), added.artifacts[0].clone())]),
            material: Some("6061-T6".into()),
            quantity: Some(1),
            units: BTreeMap::new(),
        },
    ));
    Digest::parse(result.metadata["revision"].as_str().unwrap()).unwrap()
}

fn manifest(revision: &Digest) -> Value {
    json!({"tenant": "acme", "job_id": "bracket-op1", "revision": revision,
           "stock": "bar-6061", "fixtures": ["vise-1"], "divisions": [10, 10, 10],
           "typed_tools": [], "outcome": "clean", "moves": 10,
           // The finished part envelope, which the Shapes worker's 10 mm cube fits.
           "target": {"inner": [[0.0, 0.0, 0.0], [10.0, 10.0, 9.92]],
                      "outer": [[0.0, 0.0, 0.0], [10.0, 10.0, 10.08]],
                      "check_leftover": true}})
}

fn wrap(manifest: Value, tools: Value) -> Value {
    json!({"format": "lightspeed-job-1", "machine": "mill-1",
           "spindle_nose_mm": [{"z_mm": 0.0, "radius_mm": 25.0}, {"z_mm": 30.0, "radius_mm": 25.0}],
           "library_tools": tools, "manifest": manifest})
}

fn one_tool() -> Value {
    json!([{"assembly": "t1", "station": 1}])
}

fn import(hub: &Hub, file: &Value) -> ToolResult {
    job(
        hub,
        JobCommand::Import {
            bytes: serde_json::to_vec(file).unwrap(),
        },
    )
}

fn run(hub: &Hub) -> ToolResult {
    job(
        hub,
        JobCommand::Run {
            job: job_id("bracket-op1"),
            version: None,
        },
    )
}

fn result_id(result: &ToolResult) -> Digest {
    Digest::parse(result.metadata["result"].as_str().unwrap()).unwrap()
}

fn set_with(file: &Value, pointer: &str, value: Value) -> Value {
    let mut file = file.clone();
    *file.pointer_mut(pointer).unwrap() = value;
    file
}

fn ready(dir: &Path) -> (Hub, StandIn, Digest) {
    let engine = StandIn::default();
    let hub = hub_with(dir, &engine);
    shop_floor(&hub);
    let revision = workspace(&hub, "bracket");
    (hub, engine, revision)
}

#[test]
fn a_job_is_imported_run_and_read_and_the_state_replays_from_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    let imported = ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    assert_eq!(imported.metadata["job"], "bracket-op1");
    assert_eq!(imported.metadata["versions"], 1);

    let first = ok(run(&hub));
    assert_eq!(first.metadata["passed"], true, "{first:#?}");
    assert_eq!(first.metadata["state"], "clean");
    assert_eq!(first.metadata["tool_check"], "passed");
    let id = result_id(&first);

    // A rerun of the same inputs gives the same result, recorded again.
    let second = ok(run(&hub));
    assert_eq!(result_id(&second), id);

    let listed = ok(job(&hub, JobCommand::List));
    let row = &listed.metadata["jobs"][0];
    assert_eq!(row["state"], "clean");
    assert_eq!(row["latest_result"]["result"], json!(id));
    assert_eq!(row["part"], "bracket");

    let shown = ok(job(
        &hub,
        JobCommand::Show {
            job: job_id("bracket-op1"),
            version: None,
        },
    ));
    assert_eq!(shown.metadata["tools"][0]["source"], "library");
    assert_eq!(shown.metadata["tools"][0]["station"], 1);
    assert_eq!(shown.metadata["results"].as_array().unwrap().len(), 1);

    let read = ok(job(&hub, JobCommand::ShowResult { result: id.clone() }));
    assert_eq!(read.metadata["state"], "clean");
    assert_eq!(read.metadata["stages"].as_array().unwrap().len(), 7);
    assert_eq!(read.metadata["stages"][6]["state"], "done");
    assert_eq!(read.metadata["recordings"].as_array().unwrap().len(), 2);
    assert_eq!(read.metadata["library"][0]["assembly"], "t1");
    assert_eq!(read.metadata["tool_check"]["now"]["status"], "passed");
    assert_eq!(read.metadata["engine_current"], true);
    assert_eq!(read.metadata["facts"]["cycle_time_s"], 42.5);

    let live = hub.state(&tenant("acme")).unwrap();
    let reopened = Hub::open(dir.path());
    assert_eq!(reopened.state(&tenant("acme")).unwrap(), live);
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);
    let record = &live.jobs.results[&id];
    assert_eq!(record.recordings.len(), 2);
    assert_eq!(live.jobs.jobs[&job_id("bracket-op1")].results, [id]);
}

#[test]
fn each_import_rule_is_refused_with_its_reason_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    let good = wrap(manifest(&revision), one_tool());
    let before = seq(&hub, "acme");
    let cases: Vec<(Value, &str)> = vec![
        (
            set_with(&good, "/format", json!("lightspeed-job-9")),
            "only lightspeed-job-1",
        ),
        (
            {
                let mut file = good.clone();
                file["extra"] = json!(1);
                file
            },
            "unknown field",
        ),
        (
            set_with(&good, "/manifest/tenant", json!("other")),
            "its tenant is other",
        ),
        (
            set_with(&good, "/manifest/revision", json!(d("nothing"))),
            "revision",
        ),
        (
            set_with(&good, "/manifest/job_id", json!("Bad Job")),
            "job id",
        ),
        (
            set_with(&good, "/manifest/stock", json!("bad stock")),
            "stock id",
        ),
        (
            set_with(&good, "/manifest/fixtures", json!(["Bad Fixture"])),
            "fixture id",
        ),
        (set_with(&good, "/machine", json!("mill-9")), "mill-9"),
        (
            {
                let mut file = good.clone();
                file.as_object_mut().unwrap().remove("spindle_nose_mm");
                file
            },
            "spindle_nose_mm",
        ),
        (
            set_with(&good, "/spindle_nose_mm/0/z_mm", json!(5.0)),
            "gauge line",
        ),
        (
            set_with(
                &good,
                "/library_tools",
                json!([{"assembly": "t1", "station": 1}, {"assembly": "t2", "station": 1}]),
            ),
            "station 1",
        ),
        (
            set_with(
                &good,
                "/library_tools",
                json!([{"assembly": "t1", "station": 1}, {"assembly": "t1", "station": 2}]),
            ),
            "named twice",
        ),
        (
            set_with(
                &good,
                "/library_tools",
                json!([{"assembly": "t1", "station": 0}]),
            ),
            "station 0",
        ),
        (
            set_with(
                &good,
                "/manifest/typed_tools",
                json!([{"record_id": "t9", "tool_number": 1}]),
            ),
            "station 1",
        ),
        (
            set_with(
                &good,
                "/manifest/typed_tools",
                json!([{"record_id": "t1", "tool_number": 7}]),
            ),
            "also a typed tool",
        ),
        (
            set_with(
                &good,
                "/library_tools",
                json!([{"assembly": "t7", "station": 1}]),
            ),
            "t7",
        ),
        (
            set_with(
                &good,
                "/library_tools",
                json!((1..=17)
                    .map(|n| json!({"assembly": format!("t{n}"), "station": n}))
                    .collect::<Vec<_>>()),
            ),
            "at most 16",
        ),
    ];
    for (file, needle) in cases {
        refused(&import(&hub, &file), needle);
    }
    refused(
        &job(
            &hub,
            JobCommand::Import {
                bytes: b"not json".to_vec(),
            },
        ),
        "not JSON",
    );
    refused(
        &job(
            &hub,
            JobCommand::Import {
                bytes: vec![b' '; 1024 * 1024 + 1],
            },
        ),
        "byte limit",
    );
    refused(
        &hub.execute(
            &customer(),
            Command::Job(JobCommand::Import {
                bytes: serde_json::to_vec(&good).unwrap(),
            }),
        ),
        "staff-only",
    );
    assert_eq!(seq(&hub, "acme"), before, "a refused import writes nothing");

    // A tool whose latest measurement is out of tolerance cannot be named.
    measure(&hub, 70.3);
    refused(&import(&hub, &good), "tolerance");
    ok(measure(&hub, 70.0));
    assert_eq!(seq(&hub, "acme"), before);

    // A dismantled tool cannot be named.
    ok(tooling(
        &hub,
        json!({"kind": "dismantle", "arguments": {"assembly": "t2", "reason": "worn out"}}),
    ));
    refused(
        &import(
            &hub,
            &set_with(
                &good,
                "/library_tools",
                json!([{"assembly": "t2", "station": 2}]),
            ),
        ),
        "dismantled",
    );

    // The same file twice, and a job id taken by another part.
    ok(import(&hub, &good));
    refused(&import(&hub, &good), "already imported");
    let other = workspace(&hub, "lid");
    refused(
        &import(&hub, &set_with(&good, "/manifest/revision", json!(other))),
        "is for part bracket",
    );
}

#[test]
fn a_hub_with_no_shop_or_no_engine_refuses_and_says_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let engine = StandIn::default();
    let full = hub_with(dir.path(), &engine);
    shop_floor(&full);
    let revision = workspace(&full, "bracket");
    let no_shop = Hub::with_clock(dir.path(), Box::new(FixedClock)).with_cam(Box::new(engine));
    let file = wrap(manifest(&revision), one_tool());
    let refusal = import(&no_shop, &file);
    refused(&refusal, "No shop is set");
    assert!(refusal.summary.contains("Set the shop tenant"));
    // A bare manifest needs no shop to import, but a run still does.
    ok(import(&no_shop, &manifest(&revision)));
    refused(&run(&no_shop), "No shop is set");
    let no_engine = Hub::with_clock(dir.path(), Box::new(FixedClock)).with_shop(tenant("shop"));
    refused(&import(&no_engine, &file), "no CAM engine");
    refused(&run(&no_engine), "no CAM engine");
    refused(
        &no_engine.execute(&customer(), Command::Job(JobCommand::List)),
        "staff-only",
    );
}

#[test]
fn a_run_over_the_grid_or_work_cap_is_refused_before_the_engine_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    let big = set_with(&manifest(&revision), "/divisions", json!([200, 200, 200]));
    ok(import(&hub, &big));
    let refusal = run(&hub);
    refused(&refusal, "over the cap of 2000000");
    assert!(refusal.summary.contains("200 by 200 by 200"));
    let busy = set_with(
        &set_with(&manifest(&revision), "/divisions", json!([100, 100, 100])),
        "/moves",
        json!(100_000),
    );
    ok(import(&hub, &busy));
    let refusal = run(&hub);
    refused(&refusal, "Work estimate");
    assert!(
        refusal.summary.contains("moves 100000"),
        "{}",
        refusal.summary
    );
    let hint = |refusal: &ToolResult| refusal.recovery_hint.clone().unwrap();
    assert!(hint(&refusal).starts_with("Coarsen the grid"));
    // A small grid and few moves, whose passes lie so close together that
    // finding the metal is the work: the refusal says what to change.
    let mut close = manifest(&revision);
    close["metal"] = json!(130_000_000_000_u64);
    ok(import(&hub, &close));
    let refusal = run(&hub);
    refused(
        &refusal,
        "and 1.30e11 to find the metal each move meets) is over the cap of 1.20e11. Nothing was run.",
    );
    assert!(
        hint(&refusal).starts_with("Widen the step-over (stepover_mm)"),
        "{refusal:?}"
    );
    assert_eq!(engine.0.lock().unwrap().runs, 0, "the engine never ran");
    assert!(hub.state(&tenant("acme")).unwrap().jobs.results.is_empty());
}

#[test]
fn an_engine_whose_summary_disagrees_with_its_reports_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    ok(import(
        &hub,
        &set_with(&manifest(&revision), "/outcome", json!("findings")),
    ));
    engine.0.lock().unwrap().lie = Some("findings");
    let before = seq(&hub, "acme");
    refused(&run(&hub), "does not match its own reports");
    assert_eq!(seq(&hub, "acme"), before);
    // A clean run whose summary says the decode did not match.
    let clean = set_with(&manifest(&revision), "/job_id", json!("bracket-op2"));
    ok(import(&hub, &clean));
    engine.0.lock().unwrap().lie = Some("matched");
    let before = seq(&hub, "acme");
    refused(
        &job(
            &hub,
            JobCommand::Run {
                job: job_id("bracket-op2"),
                version: None,
            },
        ),
        "does not match its own reports",
    );
    assert_eq!(seq(&hub, "acme"), before);
}

#[test]
fn findings_and_a_stopped_stage_are_recorded_and_worded() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(
        &hub,
        &set_with(&manifest(&revision), "/outcome", json!("findings")),
    ));
    let found = ok(run(&hub));
    assert_eq!(found.metadata["passed"], false);
    assert_eq!(found.metadata["state"], "findings");
    assert_eq!(found.metadata["tool_check"], "not_applicable");
    let read = ok(job(
        &hub,
        JobCommand::ShowResult {
            result: result_id(&found),
        },
    ));
    assert_eq!(read.metadata["state_text"], "Findings: 1 blocking");
    let finding = &read.metadata["findings"][0];
    assert_eq!(finding["code"], "spindle_power_exceeded");
    assert_eq!(finding["detail"], "Needs 4.1 kW; the spindle gives 2.2 kW.");
    assert_eq!(finding["move_index"], 3);

    let stop = set_with(
        &set_with(&manifest(&revision), "/outcome", json!("stop")),
        "/job_id",
        json!("bracket-op2"),
    );
    ok(import(&hub, &stop));
    let stopped = ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-op2"),
            version: None,
        },
    ));
    assert_eq!(stopped.metadata["state"], "stopped");
    assert!(stopped.findings[0].contains("cannot reach the floor"));
    let read = ok(job(
        &hub,
        JobCommand::ShowResult {
            result: result_id(&stopped),
        },
    ));
    let states: Vec<&str> = read.metadata["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|stage| stage["state"].as_str().unwrap())
        .collect();
    assert_eq!(
        states,
        [
            "done",
            "done",
            "stopped",
            "not_reached",
            "not_reached",
            "not_reached",
            "not_reached"
        ]
    );
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
    hub.verify(&tenant("acme")).unwrap();
}

/// Runs the job on its own thread with the engine paused. Returns the
/// thread and the go-ahead sender once the engine has started.
fn paused_run(dir: &Path, engine: &StandIn) -> (thread::JoinHandle<ToolResult>, Sender<()>) {
    let (started_tx, started_rx) = channel();
    let (go_tx, go_rx) = channel();
    engine.0.lock().unwrap().pause = Some((started_tx, go_rx));
    let runner = hub_with(dir, engine);
    let handle = thread::spawn(move || run(&runner));
    started_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    (handle, go_tx)
}

#[test]
fn a_tool_measured_again_while_the_job_runs_refuses_the_commit() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let (handle, go) = paused_run(dir.path(), &engine);
    // Another hub on the same root writes the shop and the workspace while
    // the engine runs: no file lock is held, so neither waits.
    let other = hub_with(dir.path(), &StandIn::default());
    ok(measure(&other, 70.01));
    go.send(()).unwrap();
    let refusal = handle.join().unwrap();
    refused(
        &refusal,
        "The tool library changed while the job ran: t1 was measured again",
    );
    assert!(hub.state(&tenant("acme")).unwrap().jobs.results.is_empty());
    engine.0.lock().unwrap().pause = None;
    // Run again against the new measurement: it records.
    ok(run(&hub));
}

#[test]
fn other_workspace_writes_during_a_run_do_not_refuse_it() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let (handle, go) = paused_run(dir.path(), &engine);
    let other = hub_with(dir.path(), &StandIn::default());
    workspace(&other, "lid");
    // A shop change that is not a library tool of this job.
    ok(tooling(
        &other,
        json!({"kind": "load", "arguments": {"assembly": "t2", "machine": "mill-1", "station": 2}}),
    ));
    go.send(()).unwrap();
    let recorded = handle.join().unwrap();
    assert!(recorded.ok, "{recorded:#?}");
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(live.jobs.results.len(), 1);
    assert!(live.parts.contains_key(&PartId::parse("lid").unwrap()));
}

#[test]
fn a_tool_unloaded_after_import_fails_the_tool_check_but_the_result_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    ok(tooling(
        &hub,
        json!({"kind": "unload", "arguments": {"assembly": "t1"}}),
    ));
    let result = ok(run(&hub));
    assert_eq!(result.metadata["tool_check"], "failed");
    let read = ok(job(
        &hub,
        JobCommand::ShowResult {
            result: result_id(&result),
        },
    ));
    let at_run = &read.metadata["tool_check"]["at_run"];
    assert_eq!(at_run["status"], "failed");
    assert_eq!(at_run["tools"][0]["passed"], false);
    assert!(!at_run["tools"][0]["reasons"].as_array().unwrap().is_empty());
    // Loading it again: the check now passes, and the result keeps what it found.
    ok(tooling(
        &hub,
        json!({"kind": "load", "arguments": {"assembly": "t1", "machine": "mill-1", "station": 1}}),
    ));
    let read = ok(job(
        &hub,
        JobCommand::ShowResult {
            result: result_id(&result),
        },
    ));
    assert_eq!(read.metadata["tool_check"]["now"]["status"], "passed");
    assert_eq!(read.metadata["tool_check"]["at_run"]["status"], "failed");
}

#[test]
fn a_recheck_records_whether_every_digest_agreed_and_names_the_engine_change() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let artifacts = hub.state(&tenant("acme")).unwrap().artifacts.len();
    let same = ok(job(&hub, JobCommand::Recheck { result: id.clone() }));
    assert_eq!(same.metadata["agreed"], true);
    assert_eq!(same.metadata["engine_changed"], false);
    {
        let mut script = engine.0.lock().unwrap();
        script.salt = "build-2".into();
        script.revision = 2;
    }
    let changed = ok(job(&hub, JobCommand::Recheck { result: id.clone() }));
    assert_eq!(changed.metadata["agreed"], false);
    assert_eq!(changed.metadata["engine_changed"], true);
    assert!(changed
        .summary
        .contains("engine change is the likely cause"));
    assert!(changed.metadata["differed"]
        .as_array()
        .unwrap()
        .contains(&json!("plan digest")));
    engine.0.lock().unwrap().revision = 1;
    let drifted = ok(job(&hub, JobCommand::Recheck { result: id.clone() }));
    assert!(drifted.summary.contains("same engine revision"));
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(live.artifacts.len(), artifacts, "a recheck stores nothing");
    assert_eq!(live.jobs.results[&id].rechecks.len(), 3);
    let read = ok(job(&hub, JobCommand::ShowResult { result: id }));
    assert_eq!(read.metadata["rechecks"].as_array().unwrap().len(), 3);
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
    refused(
        &hub.execute(
            &customer(),
            Command::Job(JobCommand::Recheck { result: d("x") }),
        ),
        "staff-only",
    );
}

#[test]
fn verify_derives_each_result_from_its_stored_reports_again() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(
        &hub,
        &set_with(&manifest(&revision), "/outcome", json!("findings")),
    ));
    let id = result_id(&ok(run(&hub)));
    let state = hub.verify(&tenant("acme")).unwrap();
    // A hand-written result that drops the finding its reports hold: it
    // replays, because replay does not read files, but verify refuses it.
    let mut content = state.jobs.results[&id].content.clone();
    content.findings.clear();
    content.finding_counts = Default::default();
    let forged = content.id().unwrap();
    FsEventLog::new(dir.path())
        .append_all(
            &tenant("acme"),
            &ActorId::parse("mario").unwrap(),
            1_797_000_000_001,
            None,
            vec![EventKind::Job {
                record: JobEvent::JobPipelineRecorded {
                    result: forged,
                    content: Box::new(content),
                },
            }],
        )
        .unwrap();
    let replayed =
        TenantState::replay(&FsEventLog::new(dir.path()).read(&tenant("acme")).unwrap()).unwrap();
    assert_eq!(replayed.jobs.results.len(), 2);
    let error = Hub::open(dir.path()).verify(&tenant("acme")).unwrap_err();
    assert!(
        error.to_string().contains("do not give the findings"),
        "{error}"
    );
}

#[test]
fn a_bare_manifest_runs_with_no_tool_check_and_its_import_says_it_cannot_export() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    let typed = set_with(
        &manifest(&revision),
        "/typed_tools",
        json!([{"record_id": "em10", "tool_number": 1}]),
    );
    let imported = ok(import(&hub, &typed));
    let joined = imported.findings.join("\n");
    assert!(joined.contains("can never be exported"), "{joined}");
    assert!(joined.contains("Tool em10 is typed"), "{joined}");
    let result = ok(run(&hub));
    assert_eq!(result.metadata["tool_check"], "not_applicable");
    let id = ToolAssemblyId::parse("t1").unwrap();
    assert!(hub
        .state(&tenant("shop"))
        .unwrap()
        .tooling
        .assemblies
        .contains_key(&id));
}

#[test]
fn a_maximum_size_job_file_imports_and_its_event_stays_small() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    let mut file = wrap(manifest(&revision), one_tool());
    let base = serde_json::to_vec(&file).unwrap().len();
    file["manifest"]["padding"] = json!("x".repeat(1024 * 1024 - base - 20));
    let bytes = serde_json::to_vec(&file).unwrap();
    assert!(
        bytes.len() <= 1024 * 1024 && bytes.len() > 1024 * 1024 - 64,
        "{}",
        bytes.len()
    );
    ok(job(&hub, JobCommand::Import { bytes }));
    let log = std::fs::read_to_string(dir.path().join("acme/events.jsonl")).unwrap();
    let longest = log.lines().map(str::len).max().unwrap();
    assert!(longest < 4096, "the import event is {longest} bytes");
}

#[test]
fn the_largest_result_the_finding_cap_allows_is_recorded_and_says_it_is_cut() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    let mut many = set_with(&manifest(&revision), "/outcome", json!("many"));
    many["findings"] = json!(250);
    ok(import(&hub, &many));
    let result = ok(run(&hub));
    assert!(
        result.findings.join("\n").contains("250 findings"),
        "{result:#?}"
    );
    let read = ok(job(
        &hub,
        JobCommand::ShowResult {
            result: result_id(&result),
        },
    ));
    assert_eq!(read.metadata["findings"].as_array().unwrap().len(), 200);
    assert_eq!(read.metadata["finding_counts"]["blocking"], 250);
    assert_eq!(read.metadata["findings_truncated"], true);
    let log = std::fs::read_to_string(dir.path().join("acme/events.jsonl")).unwrap();
    let longest = log.lines().map(str::len).max().unwrap();
    assert!(
        longest < harness_core::event::MAX_EVENT_LINE_BYTES / 2,
        "the result event is {longest} bytes"
    );
    hub.verify(&tenant("acme")).unwrap();
}

#[test]
fn with_the_shop_as_the_workspace_a_run_holds_no_lock_while_it_plans() {
    let dir = tempfile::tempdir().unwrap();
    let engine = StandIn::default();
    let one = |engine: &StandIn| {
        Hub::with_clock(dir.path(), Box::new(FixedClock))
            .with_shop(tenant("acme"))
            .with_cam(Box::new(engine.clone()))
    };
    let hub = one(&engine);
    shop_floor_in(&hub, "acme");
    let revision = workspace(&hub, "bracket");
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let (started_tx, started_rx) = channel();
    let (go_tx, go_rx) = channel();
    engine.0.lock().unwrap().pause = Some((started_tx, go_rx));
    let runner = one(&engine);
    let handle = thread::spawn(move || run(&runner));
    started_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    // Another hub writes the same tenant while the engine runs.
    let other = one(&StandIn::default());
    workspace(&other, "lid");
    go_tx.send(()).unwrap();
    let recorded = handle.join().unwrap();
    assert!(recorded.ok, "{recorded:#?}");
    assert_eq!(recorded.metadata["tool_check"], "passed");
}

#[test]
fn two_overlapping_runs_of_one_version_both_record() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let first = StandIn::default();
    let second = StandIn::default();
    let (a, go_a) = paused_run(dir.path(), &first);
    let (b, go_b) = paused_run(dir.path(), &second);
    go_a.send(()).unwrap();
    let a = a.join().unwrap();
    go_b.send(()).unwrap();
    let b = b.join().unwrap();
    assert!(a.ok && b.ok, "{a:#?} {b:#?}");
    assert_eq!(result_id(&a), result_id(&b));
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(live.jobs.results[&result_id(&a)].recordings.len(), 2);
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
}

#[test]
fn a_tampered_report_is_found_by_verify_and_another_tenant_sees_no_job() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let elsewhere = hub.execute(&staff("other"), Command::Job(JobCommand::List));
    assert_eq!(ok(elsewhere).metadata["jobs"], json!([]));
    refused(
        &hub.execute(
            &staff("other"),
            Command::Job(JobCommand::ShowResult { result: id.clone() }),
        ),
        "job result",
    );
    let state = hub.verify(&tenant("acme")).unwrap();
    let stage5 = state.jobs.results[&id]
        .content
        .output(Stage::Verify)
        .unwrap()
        .clone();
    let text = stage5.as_str();
    let path = dir
        .path()
        .join("acme/artifacts")
        .join(&text[..2])
        .join(text);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.push(b' ');
    std::fs::write(&path, bytes).unwrap();
    assert!(Hub::open(dir.path()).verify(&tenant("acme")).is_err());
}

fn sheet(hub: &Hub, id: &Digest) -> ToolResult {
    job(hub, JobCommand::SetupSheet { result: id.clone() })
}

#[test]
fn the_setup_sheet_is_not_released_and_flags_a_tool_measured_again_since_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let before = seq(&hub, "acme");

    let first = ok(sheet(&hub, &id));
    assert_eq!(seq(&hub, "acme"), before, "a read writes nothing");
    let page = &first.metadata["sheet"];
    assert_eq!(first.metadata["released"], false);
    assert_eq!(page["released"], false);
    assert_eq!(page["release"], Value::Null);
    assert_eq!(page["release_text"], "Not released: do not run");
    assert_eq!(page["format"], "lightspeed-setup-sheet-1");
    assert_eq!(page["job"], "bracket-op1");
    assert_eq!(page["result"], json!(id));
    // The stock: the manifest's cutting material beside the stock record,
    // which the shop does not hold here.
    assert_eq!(page["stock"]["cutting_material"], "6061-T6");
    assert_eq!(page["stock"]["record"], Value::Null);
    assert_eq!(
        page["stock"]["record_text"],
        "No stock record bar-6061 in the shop: its material and size are the manifest's only. Declare it before the job can be released."
    );
    // Tool t1 as it was at the run: station, stick-out, holder, declared
    // and measured gauge length and status.
    let tool = &page["tools"][0];
    assert_eq!(tool["source"], "library");
    assert_eq!(tool["station"], 1);
    assert_eq!(tool["assembly"], "t1");
    assert_eq!(tool["holder"], "bt30-er");
    assert_eq!(tool["stick_out"]["text"], "30 mm");
    assert_eq!(tool["declared_gauge_length"]["value"], 70.0);
    assert_eq!(tool["at_run"]["measured_gauge_length"]["value"], 70.0);
    assert_eq!(tool["at_run"]["measured_text"], "70 mm (measurement 1)");
    assert_eq!(tool["at_run"]["status"], "in_service");
    assert_eq!(tool["at_run"]["status_text"], "In service");
    assert_eq!(tool["now"], tool["at_run"]);
    assert_eq!(tool["changed"], false);
    assert_eq!(tool["changed_text"], "Unchanged since the run");
    assert_eq!(tool["cutter_text"], "em6: flat, 6 mm diameter, 3 flutes");
    assert_eq!(page["tools_changed"], false);
    // The footer ties the page to the job and the result.
    let footer: BTreeMap<String, Value> = page["footer"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["label"].as_str().unwrap().to_owned(),
                row["value"].clone(),
            )
        })
        .collect();
    let record = &hub.state(&tenant("acme")).unwrap().jobs.results[&id].content;
    assert_eq!(footer["Job version"], json!(record.version));
    assert_eq!(footer["Resolved manifest"], json!(record.manifest));
    assert_eq!(footer["Program"], json!(record.digests.program));
    assert_eq!(footer["Result"], json!(id));
    assert_eq!(footer["Engine revision"], json!(record.engine));
    assert_eq!(footer["Release"], "Not released");
    assert_eq!(page["at_the_machine"].as_array().unwrap().len(), 5);
    // The digest is the canonical digest of the sheet, and the same inputs
    // give the same digest.
    let digest = first.metadata["sheet_digest"].as_str().unwrap();
    assert_eq!(
        harness_core::canonical::digest(page).unwrap().as_str(),
        digest
    );
    assert_eq!(ok(sheet(&hub, &id)).metadata["sheet_digest"], digest);

    // Measured again at the same length: the program is the same, so the
    // sheet does not say to run again, and the gate does not either.
    ok(measure(&hub, 70.0));
    let same = ok(sheet(&hub, &id));
    let tool = &same.metadata["sheet"]["tools"][0];
    assert_eq!(tool["at_run"]["measured_diameter"]["text"], "5.995 mm");
    assert_eq!(tool["at_run"]["measurement"], 1);
    assert_eq!(tool["now"]["measurement"], 2);
    assert_eq!(tool["changed"], false);
    assert_eq!(
        tool["changed_text"],
        "Measured again, same length: the program does not change"
    );
    assert!(same.findings.is_empty(), "{same:#?}");

    // Measured again: the run-time values stay, the values now differ, and
    // the sheet says the tool changed since the run.
    ok(measure(&hub, 70.02));
    let after = ok(sheet(&hub, &id));
    let tool = &after.metadata["sheet"]["tools"][0];
    assert_eq!(tool["at_run"]["measured_gauge_length"]["value"], 70.0);
    assert_eq!(tool["now"]["measured_gauge_length"]["value"], 70.02);
    assert_eq!(tool["now"]["measured_text"], "70.02 mm (measurement 3)");
    assert_eq!(tool["changed"], true);
    assert_eq!(
        tool["changed_text"],
        "Changed since the run: t1 was measured again. Run the job again before it is released."
    );
    assert_eq!(after.metadata["sheet"]["tools_changed"], true);
    assert_eq!(after.findings.len(), 1, "{after:#?}");
    assert_ne!(after.metadata["sheet_digest"], json!(digest));

    // Dismantled: the sheet says why it cannot be used now.
    ok(tooling(
        &hub,
        json!({"kind": "unload", "arguments": {"assembly": "t1"}}),
    ));
    ok(tooling(
        &hub,
        json!({"kind": "dismantle", "arguments": {"assembly": "t1", "reason": "collet worn"}}),
    ));
    let gone = ok(sheet(&hub, &id));
    let tool = &gone.metadata["sheet"]["tools"][0];
    assert_eq!(tool["changed"], true);
    assert_eq!(tool["now"], Value::Null);
    assert!(
        tool["changed_text"]
            .as_str()
            .unwrap()
            .contains("t1 is dismantled: collet worn"),
        "{tool:#}"
    );
}

#[test]
fn a_setup_sheet_is_refused_before_a_plan_for_a_customer_and_in_another_tenant() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    let mut stopped = manifest(&revision);
    stopped["outcome"] = json!("compile");
    ok(import(&hub, &wrap(stopped, one_tool())));
    let id = result_id(&run(&hub));
    refused(
        &sheet(&hub, &id),
        "stopped at compile, before the toolpaths were planned, so it has no setup sheet",
    );

    // A result that stopped after the plan still has a sheet.
    let mut late = manifest(&revision);
    late["outcome"] = json!("stop");
    late["moves"] = json!(11);
    ok(import(&hub, &wrap(late, one_tool())));
    let late_id = result_id(&run(&hub));
    let late_sheet = ok(sheet(&hub, &late_id));
    assert_eq!(late_sheet.metadata["sheet"]["result_state"], "stopped");

    let customer = hub.execute(
        &customer(),
        Command::Job(JobCommand::SetupSheet {
            result: late_id.clone(),
        }),
    );
    refused(&customer, "staff-only");
    let other = hub.execute(
        &staff("other"),
        Command::Job(JobCommand::SetupSheet { result: late_id }),
    );
    assert!(!other.ok, "{other:#?}");
}

#[test]
fn an_engine_whose_outputs_or_reports_do_not_hold_together_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    ok(import(&hub, &manifest(&revision)));
    // No stop, but no stage 8 report: the outputs do not match the stage.
    engine.0.lock().unwrap().lie = Some("outputs");
    let before = seq(&hub, "acme");
    let refusal = run(&hub);
    refused(
        &refusal,
        "The engine's outputs do not match the stage it stopped at. Nothing was recorded.",
    );
    assert!(refusal.recovery_hint.unwrap().contains("do not retry"));
    // A stage 5 report that names another plan: the reports do not hold together.
    engine.0.lock().unwrap().lie = Some("reports");
    let refusal = run(&hub);
    refused(&refusal, "The engine's reports do not hold together: ");
    assert!(refusal.summary.contains("Nothing was recorded"));
    assert_eq!(seq(&hub, "acme"), before, "a refused run writes nothing");
    assert!(hub.state(&tenant("acme")).unwrap().jobs.results.is_empty());
}

#[test]
fn an_uncertain_finding_is_read_as_one_that_cannot_be_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(
        &hub,
        &set_with(&manifest(&revision), "/outcome", json!("uncertain")),
    ));
    let found = ok(run(&hub));
    assert_eq!(found.metadata["passed"], false);
    let read = ok(job(
        &hub,
        JobCommand::ShowResult {
            result: result_id(&found),
        },
    ));
    assert_eq!(read.metadata["finding_counts"]["uncertain"], 1);
    let finding = &read.metadata["findings"][0];
    assert_eq!(finding["severity"], "uncertain");
    assert_eq!(finding["cannot_accept"], true);
    assert_eq!(
        finding["cannot_accept_text"],
        "An uncertain finding cannot be accepted. Change the job so it does not arise."
    );
    assert_eq!(finding["acceptable"], false);
    assert!(finding["acceptable_text"]
        .as_str()
        .unwrap()
        .ends_with("is uncertain, and an uncertain finding cannot be accepted; change the job so it does not arise"));
    // A blocking finding can be accepted in time, so it says nothing of the kind.
    let blocking = set_with(
        &set_with(&manifest(&revision), "/outcome", json!("findings")),
        "/job_id",
        json!("bracket-op2"),
    );
    ok(import(&hub, &blocking));
    let found = ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-op2"),
            version: None,
        },
    ));
    let read = ok(job(
        &hub,
        JobCommand::ShowResult {
            result: result_id(&found),
        },
    ));
    let finding = &read.metadata["findings"][0];
    assert_eq!(finding["severity"], "blocking");
    assert_eq!(finding["cannot_accept"], false);
    assert_eq!(finding["cannot_accept_text"], Value::Null);
}

#[test]
fn a_result_made_by_another_engine_revision_reads_as_not_current() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let read = || ok(job(&hub, JobCommand::ShowResult { result: id.clone() }));
    assert_eq!(read().metadata["engine_current"], true);
    engine.0.lock().unwrap().revision = 2;
    let older = read();
    assert_eq!(older.metadata["engine"], 1);
    assert_eq!(older.metadata["engine_current"], false);
    engine.0.lock().unwrap().revision = 1;
    assert_eq!(read().metadata["engine_current"], true);
    // A hub with no engine cannot say.
    let no_engine = Hub::with_clock(dir.path(), Box::new(FixedClock)).with_shop(tenant("shop"));
    let unknown = ok(no_engine.execute(
        &staff("acme"),
        Command::Job(JobCommand::ShowResult { result: id.clone() }),
    ));
    assert_eq!(unknown.metadata["engine_current"], Value::Null);
}

/// The replay check of the live state, as `TenantState::replay` runs it.
fn replay_check(hub: &Hub, record: &JobEvent) -> String {
    let state = hub.state(&tenant("acme")).unwrap();
    let env = state.job_env();
    match state.jobs.check(record, &env) {
        Ok(()) => "accepted".to_owned(),
        Err(error) => error.to_string(),
    }
}

/// A new stored file in tenant acme, to name as a forged version or summary.
fn stored(hub: &Hub, text: &str) -> Digest {
    let added = ok(hub.execute(
        &staff("acme"),
        Command::AddArtifact {
            bytes: text.as_bytes().to_vec(),
            media_type: "application/json".into(),
            name: None,
        },
    ));
    added.artifacts[0].clone()
}

#[test]
fn a_hand_written_import_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let tool = |assembly: &str, station: u32| LibraryToolRef {
        assembly: ToolAssemblyId::parse(assembly).unwrap(),
        station,
    };
    let forged = |n: u32, machine: Option<&str>, tools: Vec<LibraryToolRef>| {
        let version = stored(&hub, &format!("forged version {n}"));
        let summary = stored(&hub, &format!("forged summary {n}"));
        JobEvent::JobImported {
            job: job_id("bracket-op1"),
            version,
            revision: revision.clone(),
            machine: machine.map(str::to_owned),
            library_tools: tools,
            summary,
            index: None,
        }
    };
    // The same record with good values is accepted, so each refusal below
    // is its own rule's.
    assert_eq!(
        replay_check(&hub, &forged(0, Some("mill-1"), vec![tool("t1", 1)])),
        "accepted"
    );
    for (n, machine, tools, needle) in [
        (1, Some(" "), vec![], "machine is not valid: it is empty"),
        (
            2,
            None,
            vec![tool("t1", 1)],
            "library tools need a shop machine",
        ),
        (
            3,
            Some("mill-1"),
            vec![tool("t1", 0)],
            "t1 names station 0; stations start at 1",
        ),
        (
            4,
            Some("mill-1"),
            vec![tool("t1", 1), tool("t1", 2)],
            "t1 is named twice",
        ),
        (
            5,
            Some("mill-1"),
            vec![tool("t1", 1), tool("t2", 1)],
            "two library tools are on station 1",
        ),
    ] {
        let message = replay_check(&hub, &forged(n, machine, tools));
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
}

#[test]
fn a_hand_written_result_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let recorded = hub.state(&tenant("acme")).unwrap().jobs.results[&id]
        .content
        .clone();
    let event = |content: harness_core::job::PipelineResult| JobEvent::JobPipelineRecorded {
        result: content.id().unwrap(),
        content: Box::new(content),
    };
    assert_eq!(replay_check(&hub, &event(recorded.clone())), "accepted");

    let mut content = recorded.clone();
    content.stages[0].output = content.stages[1].output.clone();
    let message = replay_check(&hub, &event(content));
    assert!(
        message.contains("its compile stage must name the resolved manifest"),
        "{message}"
    );

    let mut content = recorded.clone();
    content.library_digest = Some(d("another library"));
    let message = replay_check(&hub, &event(content));
    assert!(
        message.contains("its library digest is not the hash of its library list"),
        "{message}"
    );

    let mut content = recorded.clone();
    content.library[0].station = 2;
    content.library_digest = Some(canonical::digest(&content.library).unwrap());
    let message = replay_check(&hub, &event(content));
    assert!(
        message.contains("its library list is not the job version's library tools"),
        "{message}"
    );

    let mut content = recorded.clone();
    content.tool_check = ToolCheck::NotApplicable;
    let message = replay_check(&hub, &event(content));
    assert!(
        message.contains(
            "its tool check is not applicable exactly when the job names no library tools"
        ),
        "{message}"
    );

    // A bare manifest's result must not claim a tool check.
    let bare = set_with(&manifest(&revision), "/job_id", json!("bracket-bare"));
    ok(import(&hub, &bare));
    let bare_id = result_id(&ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-bare"),
            version: None,
        },
    )));
    let mut content = hub.state(&tenant("acme")).unwrap().jobs.results[&bare_id]
        .content
        .clone();
    assert_eq!(replay_check(&hub, &event(content.clone())), "accepted");
    content.tool_check = recorded.tool_check.clone();
    let message = replay_check(&hub, &event(content));
    assert!(
        message.contains(
            "its tool check is not applicable exactly when the job names no library tools"
        ),
        "{message}"
    );
}

/// A ledger run in tenant acme whose step expects `job.run`, with its
/// attempt open. Returns the link a job run names.
fn ledger_run(hub: &Hub) -> RunLink {
    let ctx = staff("acme");
    let run = RunId::parse("run-1").unwrap();
    let step = StepId::parse("run-job").unwrap();
    let content = ProcedureContent {
        name: ProcedureId::parse("machining").unwrap(),
        parent: None,
        steps: vec![ProcedureStep {
            id: step.clone(),
            title: "Run the job".into(),
            expects: vec!["job.run".into()],
            required: true,
        }],
    };
    let procedure = content.id().unwrap();
    for command in [
        LedgerCommand::RegisterProcedure { content },
        LedgerCommand::StartRun {
            run: run.clone(),
            procedure,
            environment: RunEnvironmentInput::default(),
            resumes: None,
        },
        LedgerCommand::StartAttempt {
            run: run.clone(),
            step: step.clone(),
        },
    ] {
        ok(hub.execute(&ctx, Command::Ledger(command)));
    }
    RunLink {
        run,
        step,
        attempt: 1,
    }
}

#[test]
fn a_run_whose_ledger_attempt_closes_or_whose_action_is_rejected_while_it_works_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let link = ledger_run(&hub);
    let linked = Context {
        run: Some(link.clone()),
        ..staff("acme")
    };
    // With the attempt open, a linked run records against it.
    let recorded = hub.execute(
        &linked,
        Command::Job(JobCommand::Run {
            job: job_id("bracket-op1"),
            version: None,
        }),
    );
    assert!(recorded.ok, "{recorded:#?}");

    // The attempt is finished by another hub while the engine works.
    let (started_tx, started_rx) = channel();
    let (go_tx, go_rx) = channel();
    engine.0.lock().unwrap().pause = Some((started_tx, go_rx));
    let runner = hub_with(dir.path(), &engine);
    let context = linked.clone();
    let handle = thread::spawn(move || {
        runner.execute(
            &context,
            Command::Job(JobCommand::Run {
                job: job_id("bracket-op1"),
                version: None,
            }),
        )
    });
    started_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    let other = hub_with(dir.path(), &StandIn::default());
    ok(other.execute(
        &staff("acme"),
        Command::Ledger(LedgerCommand::FinishAttempt {
            run: link.run.clone(),
            step: link.step.clone(),
            outcome: AttemptOutcome::Completed,
            reason: None,
            result: None,
        }),
    ));
    let before = seq(&other, "acme");
    go_tx.send(()).unwrap();
    let refusal = handle.join().unwrap();
    refused(&refusal, "step run-job has no open attempt");
    assert_eq!(
        seq(&hub_with(dir.path(), &StandIn::default()), "acme"),
        before
    );
    let state = Hub::open(dir.path()).state(&tenant("acme")).unwrap();
    assert_eq!(
        state
            .jobs
            .results
            .values()
            .map(|r| r.recordings.len())
            .sum::<usize>(),
        1,
        "only the run made while the attempt was open is recorded"
    );

    // A new attempt, and the run's action rejected while the engine works:
    // the commit checks the link's run again and refuses.
    ok(other.execute(
        &staff("acme"),
        Command::Ledger(LedgerCommand::StartAttempt {
            run: link.run.clone(),
            step: link.step.clone(),
        }),
    ));
    let second = Context {
        run: Some(RunLink {
            attempt: 2,
            ..link.clone()
        }),
        ..staff("acme")
    };
    let command = Command::Job(JobCommand::Run {
        job: job_id("bracket-op1"),
        version: None,
    });
    let (started_tx, started_rx) = channel();
    let (go_tx, go_rx) = channel();
    engine.0.lock().unwrap().pause = Some((started_tx, go_rx));
    let runner = hub_with(dir.path(), &engine);
    let (context, sent) = (second.clone(), command.clone());
    let handle = thread::spawn(move || runner.execute(&context, sent));
    started_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    let seen = other.state(&tenant("acme")).unwrap().ledger.runs[&link.run].last_event_seq;
    ok(other.execute(
        &staff("acme"),
        Command::Ledger(LedgerCommand::DecideApproval {
            run: link.run.clone(),
            action: command.digest().unwrap(),
            seen,
            decision: ApprovalDecision::Reject,
            reason: "Not this version.".into(),
        }),
    ));
    let before = seq(&other, "acme");
    go_tx.send(()).unwrap();
    refused(&handle.join().unwrap(), "was rejected");
    assert_eq!(
        seq(&hub_with(dir.path(), &StandIn::default()), "acme"),
        before
    );
}

#[test]
fn a_declared_approver_cannot_run_or_recheck_a_job_through_the_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let policy = json!({
        "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"],
        "fx": {"USD": {"nzd_per_unit": "1.6", "source": "bank rate sheet", "as_of": "2026-12-02"}}
    });
    ok(hub.execute(
        &staff("acme"),
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(policy).unwrap(),
        })),
    ));
    let before = seq(&hub, "acme");
    for command in [
        JobCommand::Run {
            job: job_id("bracket-op1"),
            version: None,
        },
        JobCommand::Recheck { result: id.clone() },
    ] {
        let refusal = hub.execute_via_gateway(&staff("acme"), Command::Job(command));
        refused(&refusal, "mario is a declared approver of tenant acme");
    }
    assert_eq!(seq(&hub, "acme"), before);
    // The same person through lsh on the hub is not refused.
    ok(run(&hub));
}

// Step A2, first part: the records the release gate reads.

fn as_actor(name: &str, tenant_name: &str) -> Context {
    Context {
        actor: ActorId::parse(name).unwrap(),
        ..staff(tenant_name)
    }
}

/// Declares the sourcing policy of tenant acme, naming `approvers`.
fn policy(hub: &Hub, approvers: &[&str]) {
    let policy = json!({
        "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": approvers,
        "fx": {"USD": {"nzd_per_unit": "1.6", "source": "bank rate sheet", "as_of": "2026-12-02"}}
    });
    ok(hub.execute(
        &staff("acme"),
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(policy).unwrap(),
        })),
    ));
}

fn stock_spec() -> Value {
    json!({"material": "6061-T6", "shape": {"kind": "box", "size_mm": [40.0, 30.0, 12.0]},
           "supplier": "Ullrich"})
}

fn fixture_spec() -> Value {
    json!({"kind": "vise", "description": "100 mm machine vise, soft jaws"})
}

fn declare_stock(hub: &Hub, ctx: &Context, id: &str, spec: Value) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::DeclareStock {
            stock: harness_core::StockId::parse(id).unwrap(),
            spec: serde_json::from_value(spec).unwrap(),
        }),
    )
}

fn declare_fixture(hub: &Hub, ctx: &Context, id: &str, spec: Value) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::DeclareFixture {
            fixture: harness_core::FixtureId::parse(id).unwrap(),
            spec: serde_json::from_value(spec).unwrap(),
        }),
    )
}

fn accept(hub: &Hub, ctx: &Context, result: &Digest, finding: &Digest, reason: &str) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::AcceptFinding {
            result: result.clone(),
            finding: finding.clone(),
            reason: reason.into(),
        }),
    )
}

fn approve(hub: &Hub, ctx: &Context, result: &Digest) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::Approve {
            result: result.clone(),
        }),
    )
}

fn qualify(hub: &Hub, ctx: &Context, result: &Digest, step: u8, evidence: &Digest) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::Qualify {
            result: result.clone(),
            step,
            evidence: evidence.clone(),
            note: Some(format!("step {step} done")),
        }),
    )
}

/// Step 2 or 3 as the hub recorded it before it asked for the program the
/// step was run from: written to the log with no export, under step 1's key.
/// Such steps still count.
fn old_step(hub: &Hub, who: &Context, result: &Digest, step: u8, evidence: &Digest) {
    let state = hub.state(&who.tenant).unwrap();
    let mut keys = state.jobs.qualifications.iter().rev();
    let key = keys
        .find(|found| &found.result == result)
        .unwrap()
        .key
        .clone();
    let root = ROOT.with(|last| last.borrow().clone());
    assert!(root.is_absolute(), "this test did not say where its hub is");
    FsEventLog::new(root)
        .append(
            &who.tenant,
            &who.actor,
            1_797_000_000_000,
            EventKind::Job {
                record: JobEvent::JobQualificationRecorded {
                    result: result.clone(),
                    key,
                    step,
                    evidence: evidence.clone(),
                    note: Some(format!("step {step} done")),
                    export: None,
                },
            },
        )
        .unwrap();
}

/// All four steps, in order, with steps 2 and 3 as [`old_step`]s.
fn old_steps(hub: &Hub, who: &Context, result: &Digest, evidence: impl Fn(u8) -> Digest) {
    for step in 1..=4 {
        let evidence = evidence(step);
        match step {
            2 | 3 => old_step(hub, who, result, step, &evidence),
            _ => drop(ok(qualify(hub, who, result, step, &evidence))),
        }
    }
}

fn read_result(hub: &Hub, id: &Digest) -> ToolResult {
    ok(job(hub, JobCommand::ShowResult { result: id.clone() }))
}

fn allowed<'a>(read: &'a ToolResult, action: &str) -> &'a Value {
    read.metadata["allowed"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["action"] == action)
        .unwrap()
}

/// The shop's replay check of a hand-written record.
fn shop_replay_check(hub: &Hub, record: &JobEvent) -> String {
    let state = hub.state(&tenant("shop")).unwrap();
    match state.jobs.check(record, &state.job_env()) {
        Ok(()) => "accepted".to_owned(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn stock_and_fixtures_are_declared_in_the_shop_read_and_replayed() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    let shop = staff("shop");
    let declared = ok(declare_stock(&hub, &shop, "bar-6061", stock_spec()));
    assert_eq!(
        declared.summary,
        "Declared stock bar-6061: 6061-T6, 40 by 30 by 12 mm."
    );
    let spec: harness_core::job::StockSpec = serde_json::from_value(stock_spec()).unwrap();
    assert_eq!(
        declared.metadata["digest"],
        json!(canonical::digest(&spec).unwrap())
    );
    let fixture = ok(declare_fixture(&hub, &shop, "vise-1", fixture_spec()));
    assert_eq!(
        fixture.summary,
        "Declared fixture vise-1: Vise, 100 mm machine vise, soft jaws."
    );
    ok(declare_stock(
        &hub,
        &shop,
        "rod-25",
        json!({"material": "6061-T6", "note": "sawn to length",
               "shape": {"kind": "round_bar", "diameter_mm": 25.0, "length_mm": 60.5}}),
    ));

    let read = ok(hub.execute(&shop, Command::Job(JobCommand::ShopRecords)));
    assert_eq!(read.metadata["is_shop"], true);
    let stock = read.metadata["stock"].as_array().unwrap();
    assert_eq!(stock.len(), 2);
    assert_eq!(stock[0]["stock"], "bar-6061");
    assert_eq!(stock[0]["material"], "6061-T6");
    assert_eq!(stock[0]["size"]["x"]["text"], "40 mm");
    assert_eq!(stock[0]["supplier"], "Ullrich");
    assert_eq!(
        stock[1]["size_text"],
        "Round bar 25 mm across, 60.5 mm long"
    );
    assert_eq!(read.metadata["fixtures"][0]["kind"], "vise");
    assert_eq!(read.metadata["fixtures"][0]["kind_text"], "Vise");
    assert_eq!(read.metadata["fixtures"][0]["by"], "mario");
    // The forms list only the shapes and kinds the hub reads.
    let forms = &read.metadata["forms"];
    assert_eq!(
        forms["stock_shapes"],
        json!([{"kind": "box", "title": "Box"}, {"kind": "round_bar", "title": "Round bar"}])
    );
    let kinds: Vec<&str> = forms["fixture_kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["vise", "clamps", "fixture_plate", "chuck", "other"]);
    for kind in &kinds {
        let spec = json!({"kind": kind, "description": "Any"});
        serde_json::from_value::<harness_core::job::FixtureSpec>(spec).unwrap();
    }
    assert_eq!(forms["fixture_kinds"][2]["title"], "Fixture plate");

    // The setup sheet names the records it finds in the shop.
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let page = &ok(sheet(&hub, &id)).metadata["sheet"];
    assert_eq!(page["stock"]["record_material"], "6061-T6");
    assert_eq!(
        page["stock"]["record_text"],
        "Stock record bar-6061: 6061-T6, 40 by 30 by 12 mm."
    );
    assert_eq!(
        page["stock"]["record"]["digest"],
        declared.metadata["digest"]
    );

    let live = hub.state(&tenant("shop")).unwrap();
    assert_eq!(live.jobs.stock.len(), 2);
    assert_eq!(Hub::open(dir.path()).state(&tenant("shop")).unwrap(), live);
    assert_eq!(hub.verify(&tenant("shop")).unwrap(), live);
}

#[test]
fn each_stock_and_fixture_rule_is_refused_with_its_reason_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    let shop = staff("shop");
    ok(declare_stock(&hub, &shop, "bar-6061", stock_spec()));
    ok(declare_fixture(&hub, &shop, "vise-1", fixture_spec()));
    let before = seq(&hub, "shop");
    let mut zero = stock_spec();
    zero["shape"]["size_mm"][2] = json!(0.0);
    let mut blank = stock_spec();
    blank["material"] = json!("  ");
    let bar = json!({"material": "6061-T6",
                     "shape": {"kind": "round_bar", "diameter_mm": -3.0, "length_mm": 50.0}});
    for (id, spec, needle) in [
        (
            "bar-6061",
            stock_spec(),
            "stock bar-6061 is already declared; a changed blank needs a new id",
        ),
        (
            "bar-2",
            zero,
            "stock size z is not valid: it must be more than zero",
        ),
        ("bar-3", blank, "stock material is not valid: it is empty"),
        (
            "bar-4",
            bar,
            "stock diameter is not valid: it must be more than zero",
        ),
    ] {
        refused(&declare_stock(&hub, &shop, id, spec), needle);
    }
    let mut no_description = fixture_spec();
    no_description["description"] = json!("");
    refused(
        &declare_fixture(&hub, &shop, "vise-1", fixture_spec()),
        "fixture vise-1 is already declared; a changed fixture needs a new id",
    );
    refused(
        &declare_fixture(&hub, &shop, "vise-2", no_description),
        "fixture description is not valid: it is empty",
    );
    assert_eq!(seq(&hub, "shop"), before);
    // An unknown kind or field is refused when the spec is read.
    assert!(serde_json::from_value::<harness_core::job::FixtureSpec>(
        json!({"kind": "magnet", "description": "chuck"})
    )
    .is_err());
    assert!(serde_json::from_value::<harness_core::job::StockSpec>(
        json!({"material": "x", "shape": {"kind": "box", "size_mm": [1, 1, 1]}, "colour": "red"})
    )
    .is_err());

    // Stock and fixtures are the shop's: not in the workspace, not with no
    // shop set, and not by a customer.
    let before_acme = seq(&hub, "acme");
    refused(
        &declare_stock(&hub, &staff("acme"), "bar-9", stock_spec()),
        "Stock is declared in the shop tenant, shop, not in acme.",
    );
    refused(
        &declare_fixture(&hub, &staff("acme"), "vise-9", fixture_spec()),
        "A fixture is declared in the shop tenant, shop, not in acme.",
    );
    let no_shop =
        Hub::with_clock(dir.path(), Box::new(FixedClock)).with_cam(Box::new(StandIn::default()));
    refused(
        &declare_stock(&no_shop, &shop, "bar-9", stock_spec()),
        "Stock is declared in the shop tenant, and no shop is set.",
    );
    let customer_in_shop = Context {
        role: Role::Customer,
        ..staff("shop")
    };
    refused(
        &declare_stock(&hub, &customer_in_shop, "bar-9", stock_spec()),
        "Machining jobs are staff-only.",
    );
    refused(
        &hub.execute(&customer_in_shop, Command::Job(JobCommand::ShopRecords)),
        "Machining jobs are staff-only.",
    );
    assert_eq!(seq(&hub, "acme"), before_acme);
    assert_eq!(seq(&hub, "shop"), before);
}

#[test]
fn a_hand_written_stock_or_fixture_record_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    ok(declare_stock(
        &hub,
        &staff("shop"),
        "bar-6061",
        stock_spec(),
    ));
    ok(declare_fixture(
        &hub,
        &staff("shop"),
        "vise-1",
        fixture_spec(),
    ));
    let stock = |id: &str, spec: Value, digest: Option<Digest>| {
        let spec: harness_core::job::StockSpec = serde_json::from_value(spec).unwrap();
        JobEvent::StockDeclared {
            stock: harness_core::StockId::parse(id).unwrap(),
            digest: digest.unwrap_or_else(|| canonical::digest(&spec).unwrap()),
            spec,
        }
    };
    let fixture = |id: &str, spec: Value, digest: Option<Digest>| {
        let spec: harness_core::job::FixtureSpec = serde_json::from_value(spec).unwrap();
        JobEvent::FixtureDeclared {
            fixture: harness_core::FixtureId::parse(id).unwrap(),
            digest: digest.unwrap_or_else(|| canonical::digest(&spec).unwrap()),
            spec,
        }
    };
    assert_eq!(
        shop_replay_check(&hub, &stock("bar-2", stock_spec(), None)),
        "accepted"
    );
    assert_eq!(
        shop_replay_check(&hub, &fixture("vise-2", fixture_spec(), None)),
        "accepted"
    );
    let mut zero = stock_spec();
    zero["shape"]["size_mm"][0] = json!(0.0);
    let mut blank = fixture_spec();
    blank["description"] = json!(" ");
    for (record, needle) in [
        (stock("bar-6061", stock_spec(), None), "already declared"),
        (
            stock("bar-2", stock_spec(), Some(d("other"))),
            "its digest is not the hash of its specification",
        ),
        (stock("bar-2", zero, None), "stock size x is not valid"),
        (fixture("vise-1", fixture_spec(), None), "already declared"),
        (
            fixture("vise-2", fixture_spec(), Some(d("other"))),
            "its digest is not the hash of its specification",
        ),
        (
            fixture("vise-2", blank, None),
            "fixture description is not valid",
        ),
    ] {
        let message = shop_replay_check(&hub, &record);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
}

/// A job with one blocking finding, run, with mario a named person.
fn with_finding(dir: &Path) -> (Hub, StandIn, Digest, Digest) {
    let (hub, engine, revision) = ready(dir);
    policy(&hub, &["mario", "ana"]);
    ok(import(
        &hub,
        &wrap(
            set_with(&manifest(&revision), "/outcome", json!("findings")),
            one_tool(),
        ),
    ));
    let id = result_id(&ok(run(&hub)));
    let finding = Digest::parse(
        read_result(&hub, &id).metadata["findings"][0]["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    (hub, engine, id, finding)
}

#[test]
fn a_named_person_accepts_a_blocking_finding_and_the_result_says_who_and_why() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, id, finding) = with_finding(dir.path());
    let before = read_result(&hub, &id);
    assert_eq!(allowed(&before, "accept_finding")["allowed"], true);
    assert_eq!(before.metadata["findings"][0]["acceptance"], Value::Null);
    // The read says, finding by finding, whether it is open to acceptance.
    assert_eq!(before.metadata["findings"][0]["acceptable"], true);
    assert_eq!(
        before.metadata["findings"][0]["acceptable_text"],
        Value::Null
    );

    let accepted = ok(accept(
        &hub,
        &staff("acme"),
        &id,
        &finding,
        "Light finishing pass; the spindle copes at 2.2 kW in trials.",
    ));
    assert!(accepted.summary.starts_with(&format!(
        "Accepted finding {finding} (blocking spindle_power_exceeded) of job bracket-op1"
    )));
    assert!(accepted.findings.is_empty(), "{:?}", accepted.findings);

    let read = read_result(&hub, &id);
    let acceptance = &read.metadata["findings"][0]["acceptance"];
    assert_eq!(acceptance["by"], "mario");
    assert_eq!(
        acceptance["reason"],
        "Light finishing pass; the spindle copes at 2.2 kW in trials."
    );
    assert_eq!(acceptance["at_ms"], 1_797_000_000_000u64);
    let entry = allowed(&read, "accept_finding");
    assert_eq!(entry["allowed"], false);
    assert!(entry["reason"]
        .as_str()
        .unwrap()
        .starts_with("No finding of this result is open to acceptance"));
    assert_eq!(read.metadata["findings"][0]["acceptable"], false);
    assert_eq!(
        read.metadata["findings"][0]["acceptable_text"],
        format!("finding is not valid: {finding} of this manifest is already accepted, by mario")
    );

    // The same manifest run again gives the same finding, already accepted.
    let again = result_id(&ok(run(&hub)));
    assert_eq!(again, id);
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(live.jobs.acceptances.len(), 1);
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);
}

#[test]
fn each_acceptance_rule_is_refused_with_its_reason_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, id, finding) = with_finding(dir.path());
    let mario = staff("acme");
    let before = seq(&hub, "acme");
    refused(
        &accept(&hub, &as_actor("bob", "acme"), &id, &finding, "fine"),
        "bob is not a declared approver in this tenant's sourcing policy, so cannot accept a finding",
    );
    refused(
        &accept(&hub, &customer(), &id, &finding, "fine"),
        "Machining jobs are staff-only.",
    );
    refused(
        &accept(&hub, &mario, &id, &finding, "   "),
        "acceptance reason is not valid: it is empty",
    );
    refused(
        &accept(&hub, &mario, &id, &d("no such finding"), "fine"),
        "finding",
    );
    refused(
        &accept(&hub, &mario, &d("no such result"), &finding, "fine"),
        "job result",
    );
    // A named person may not accept through the gateway.
    refused(
        &hub.execute_via_gateway(
            &mario,
            Command::Job(JobCommand::AcceptFinding {
                result: id.clone(),
                finding: finding.clone(),
                reason: "fine".into(),
            }),
        ),
        "mario is a declared approver of tenant acme",
    );
    assert_eq!(seq(&hub, "acme"), before);
    ok(accept(&hub, &mario, &id, &finding, "fine"));
    refused(
        &accept(&hub, &as_actor("ana", "acme"), &id, &finding, "also fine"),
        "of this manifest is already accepted, by mario",
    );

    // An uncertain finding cannot be accepted.
    let revision = hub.state(&tenant("acme")).unwrap().jobs.results[&id]
        .content
        .revision
        .clone();
    let uncertain = set_with(
        &set_with(&manifest(&revision), "/outcome", json!("uncertain")),
        "/job_id",
        json!("bracket-op2"),
    );
    ok(import(&hub, &uncertain));
    let unsure = result_id(&ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-op2"),
            version: None,
        },
    )));
    let unsure_finding = Digest::parse(
        read_result(&hub, &unsure).metadata["findings"][0]["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    refused(
        &accept(&hub, &mario, &unsure, &unsure_finding, "fine"),
        "is uncertain, and an uncertain finding cannot be accepted",
    );
    let read = read_result(&hub, &unsure);
    assert_eq!(allowed(&read, "accept_finding")["allowed"], false);

    // A result whose findings are cut at the cap cannot be accepted one by one.
    let mut many = set_with(&manifest(&revision), "/outcome", json!("many"));
    many["findings"] = json!(250);
    many["job_id"] = json!("bracket-op3");
    ok(import(&hub, &many));
    let cut = result_id(&ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-op3"),
            version: None,
        },
    )));
    let first = Digest::parse(
        read_result(&hub, &cut).metadata["findings"][0]["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    refused(
        &accept(&hub, &mario, &cut, &first, "fine"),
        "has 250 findings and records only the first 200",
    );
    let read = read_result(&hub, &cut);
    assert!(allowed(&read, "accept_finding")["reason"]
        .as_str()
        .unwrap()
        .contains("250 findings"));
}

#[test]
fn a_named_person_approves_a_finished_result_once_and_a_stopped_one_cannot_be() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, id, finding) = with_finding(dir.path());
    let mario = staff("acme");
    let read = read_result(&hub, &id);
    assert_eq!(allowed(&read, "approve")["allowed"], true);
    let approved = ok(approve(&hub, &mario, &id));
    let program = read.metadata["digests"]["program"].as_str().unwrap();
    assert_eq!(
        approved.summary,
        format!(
            "Approved job bracket-op1: manifest {} and program {program}, as mario.",
            read.metadata["manifest"].as_str().unwrap()
        )
    );
    // It says what the gate will still want.
    assert_eq!(
        approved.findings,
        ["1 blocking finding(s) of this manifest are not accepted."]
    );
    let read = read_result(&hub, &id);
    assert_eq!(read.metadata["approvals"][0]["by"], "mario");
    let entry = allowed(&read, "approve");
    assert_eq!(entry["allowed"], false);
    assert_eq!(
        entry["reason"],
        "mario has already approved this manifest and program"
    );
    let before = seq(&hub, "acme");
    refused(
        &approve(&hub, &mario, &id),
        "mario has already approved this manifest and program",
    );
    refused(
        &approve(&hub, &as_actor("bob", "acme"), &id),
        "bob is not a declared approver in this tenant's sourcing policy, so cannot approve a job for release",
    );
    refused(
        &approve(&hub, &customer(), &id),
        "Machining jobs are staff-only.",
    );
    let bob_reads = ok(hub.execute(
        &as_actor("bob", "acme"),
        Command::Job(JobCommand::ShowResult { result: id.clone() }),
    ));
    assert!(allowed(&bob_reads, "approve")["reason"]
        .as_str()
        .unwrap()
        .starts_with("bob is not a declared approver"));
    assert_eq!(seq(&hub, "acme"), before);
    // A second named person approves too.
    ok(approve(&hub, &as_actor("ana", "acme"), &id));
    ok(accept(&hub, &mario, &id, &finding, "fine"));
    assert_eq!(
        read_result(&hub, &id).metadata["approvals"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // A result that stopped has no program to approve.
    let revision = hub.state(&tenant("acme")).unwrap().jobs.results[&id]
        .content
        .revision
        .clone();
    let stop = set_with(
        &set_with(&manifest(&revision), "/outcome", json!("stop")),
        "/job_id",
        json!("bracket-op2"),
    );
    ok(import(&hub, &stop));
    let stopped = result_id(&job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-op2"),
            version: None,
        },
    ));
    let before = seq(&hub, "acme");
    refused(
        &approve(&hub, &mario, &stopped),
        "stopped at verify, so it has no program to approve",
    );
    assert_eq!(seq(&hub, "acme"), before);
    let read = read_result(&hub, &stopped);
    assert_eq!(
        allowed(&read, "approve")["reason"],
        "The result stopped at verify, so it has no program to approve"
    );
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);
}

#[test]
fn a_hand_written_acceptance_or_approval_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, id, finding) = with_finding(dir.path());
    let state = hub.state(&tenant("acme")).unwrap();
    let content = &state.jobs.results[&id].content;
    let manifest = content.manifest.clone();
    let program = content.digests.program.clone().unwrap();
    let acceptance = |result: &Digest, manifest: &Digest, finding: &Digest, reason: &str| {
        JobEvent::JobFindingAccepted {
            result: result.clone(),
            manifest: manifest.clone(),
            finding: finding.clone(),
            reason: reason.into(),
        }
    };
    let approval = |manifest: &Digest, program: &Digest| JobEvent::JobApproved {
        result: id.clone(),
        manifest: manifest.clone(),
        program: program.clone(),
        basis: None,
    };
    assert_eq!(
        replay_check(&hub, &acceptance(&id, &manifest, &finding, "fine")),
        "accepted"
    );
    assert_eq!(
        replay_check(&hub, &approval(&manifest, &program)),
        "accepted"
    );
    for (record, needle) in [
        (
            acceptance(&d("none"), &manifest, &finding, "fine"),
            "job result",
        ),
        (
            acceptance(&id, &d("other"), &finding, "fine"),
            "is not the manifest of result",
        ),
        (acceptance(&id, &manifest, &d("other"), "fine"), "finding"),
        (
            acceptance(&id, &manifest, &finding, ""),
            "acceptance reason is not valid: it is empty",
        ),
        (
            approval(&d("other"), &program),
            "is not the manifest of result",
        ),
        (
            approval(&manifest, &d("other")),
            "is not the program of result",
        ),
    ] {
        let message = replay_check(&hub, &record);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
    // Who made it is checked too: a staff member the policy does not name.
    let bob = ActorId::parse("bob").unwrap();
    for record in [
        acceptance(&id, &manifest, &finding, "fine"),
        approval(&manifest, &program),
    ] {
        let message = state
            .jobs
            .check_actor(
                &record,
                &bob,
                &state.products.sourcing,
                &ApprovalBasis::default(),
            )
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("bob is not a declared approver"),
            "{message}"
        );
    }
    // And on replay of the log: an acceptance written by bob is refused.
    FsEventLog::new(dir.path())
        .append(
            &tenant("acme"),
            &bob,
            1_797_000_000_001,
            EventKind::Job {
                record: acceptance(&id, &manifest, &finding, "fine"),
            },
        )
        .unwrap();
    let error = TenantState::replay(&FsEventLog::new(dir.path()).read(&tenant("acme")).unwrap())
        .unwrap_err()
        .to_string();
    assert!(error.contains("bob is not a declared approver"), "{error}");
    assert!(Hub::open(dir.path()).verify(&tenant("acme")).is_err());
}

#[test]
fn a_named_person_records_the_four_qualification_steps_in_order_for_one_machine_and_profile() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    policy(&hub, &["mario"]);
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let mario = staff("acme");
    let read = read_result(&hub, &id);
    let qualification = &read.metadata["qualification"];
    assert_eq!(qualification["status"], "incomplete");
    assert_eq!(qualification["next_step"], 1);
    assert_eq!(qualification["key"]["machine"], "mill-1");
    assert_eq!(qualification["key"]["machine_profile_id"], "mill-1-profile");
    assert_eq!(
        qualification["key"]["machine_profile_digest"],
        json!(d("profile mill-1-profile 1"))
    );
    assert_eq!(
        qualification["steps"][0]["title"],
        "Decoder agreement on the fixed test suite"
    );
    assert_eq!(allowed(&read, "qualify")["allowed"], true);
    assert_eq!(allowed(&read, "qualify")["step"], 1);

    let evidence: Vec<Digest> = (1..=4)
        .map(|step| stored(&hub, &format!("qualification evidence {step}")))
        .collect();
    let before = seq(&hub, "acme");
    refused(
        &qualify(&hub, &mario, &id, 2, &evidence[1]),
        "step 2 cannot be recorded before step 1; the steps are recorded in order, 1 to 4",
    );
    refused(
        &qualify(&hub, &mario, &id, 5, &evidence[0]),
        "step 5 is not one of 1 to 4",
    );
    refused(&qualify(&hub, &mario, &id, 1, &d("not stored")), "artifact");
    refused(
        &qualify(&hub, &as_actor("bob", "acme"), &id, 1, &evidence[0]),
        "bob is not a declared approver in this tenant's sourcing policy, so cannot record a qualification step",
    );
    refused(
        &qualify(&hub, &customer(), &id, 1, &evidence[0]),
        "Machining jobs are staff-only.",
    );
    assert_eq!(seq(&hub, "acme"), before);

    let first = ok(qualify(&hub, &mario, &id, 1, &evidence[0]));
    assert_eq!(
        first.summary,
        "Recorded qualification step 1 of 4 (Decoder agreement on the fixed test suite) for shop machine mill-1 with profile mill-1-profile version 1 and post iso 1, as mario."
    );
    assert_eq!(
        first.next_actions,
        ["Save the program for step 2 with job.qualification_export, run it at the machine, then record the step: Supervised dry run in air at the machine."]
    );
    // Decision 3: each step is an attestation, not for real work before phase 5.
    assert_eq!(first.findings, [harness_core::job::QUALIFY_BEFORE_PHASE_5]);
    refused(
        &qualify(&hub, &mario, &id, 1, &evidence[0]),
        "step 1 is already recorded for mill-1 with this profile and post",
    );
    // No program was saved for the dry run, so it cannot have been run.
    let before = seq(&hub, "acme");
    refused(
        &qualify(&hub, &mario, &id, 2, &evidence[1]),
        "no program was saved for step 2 from this result of job bracket-op1",
    );
    assert_eq!(seq(&hub, "acme"), before);
    let read = read_result(&hub, &id);
    assert_eq!(
        allowed(&read, "qualify")["reason"],
        "Step 2 is run from the program: save the program for step 2 from this result first"
    );
    old_step(&hub, &mario, &id, 2, &evidence[1]);
    old_step(&hub, &mario, &id, 3, &evidence[2]);
    ok(qualify(&hub, &mario, &id, 4, &evidence[3]));
    let read = read_result(&hub, &id);
    let qualification = &read.metadata["qualification"];
    assert_eq!(qualification["status"], "qualified");
    assert_eq!(qualification["next_step"], Value::Null);
    assert_eq!(qualification["steps"][3]["evidence"], json!(evidence[3]));
    assert_eq!(qualification["steps"][3]["note"], "step 4 done");
    assert_eq!(qualification["steps"][3]["by"], "mario");
    assert_eq!(
        allowed(&read, "qualify")["reason"],
        "All four steps are recorded"
    );
    refused(
        &qualify(&hub, &mario, &id, 4, &evidence[3]),
        "step 4 is already recorded",
    );

    // Another version of the job on the same machine and profile shares
    // the steps; a changed profile does not.
    let mut changed = manifest(&revision);
    changed["profile_version"] = json!("2");
    ok(import(&hub, &wrap(changed, one_tool())));
    let other = result_id(&ok(run(&hub)));
    let read = read_result(&hub, &other);
    assert_eq!(read.metadata["qualification"]["next_step"], 1);
    assert_eq!(
        read.metadata["qualification"]["key"]["machine_profile_version"],
        "2"
    );

    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(live.jobs.qualifications.len(), 4);
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);
    // A damaged evidence file is found by verify.
    let text = evidence[2].as_str();
    let path = dir
        .path()
        .join("acme/artifacts")
        .join(&text[..2])
        .join(text);
    std::fs::write(&path, b"changed").unwrap();
    assert!(Hub::open(dir.path()).verify(&tenant("acme")).is_err());
}

#[test]
fn a_qualification_counts_only_for_the_shop_machine_it_was_recorded_on_and_a_bare_job_has_none() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    policy(&hub, &["mario"]);
    let mill2: harness_core::shop::MachineProfile = serde_json::from_value(json!({
        "name": "mill-2", "travel_mm": [300.0, 200.0, 150.0], "materials": ["6061-T6"],
        "tools": [{"diameter_mm": 6.0, "reach_mm": 20.0}]
    }))
    .unwrap();
    ok(hub.execute(
        &staff("shop"),
        Command::DeclareMachineProfile { content: mill2 },
    ));
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let on_mill1 = result_id(&ok(run(&hub)));
    let mut on_mill2 = wrap(
        set_with(&manifest(&revision), "/job_id", json!("bracket-op2")),
        json!([]),
    );
    on_mill2["machine"] = json!("mill-2");
    ok(import(&hub, &on_mill2));
    let on_mill2 = result_id(&ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-op2"),
            version: None,
        },
    )));
    let evidence = stored(&hub, "decoder agreement report");
    ok(qualify(&hub, &staff("acme"), &on_mill1, 1, &evidence));
    assert_eq!(
        read_result(&hub, &on_mill1).metadata["qualification"]["next_step"],
        2
    );
    let read = read_result(&hub, &on_mill2);
    assert_eq!(read.metadata["qualification"]["key"]["machine"], "mill-2");
    assert_eq!(read.metadata["qualification"]["next_step"], 1);

    // A bare manifest names no shop machine, so there is nothing to qualify.
    let bare = set_with(&manifest(&revision), "/job_id", json!("bracket-bare"));
    ok(import(&hub, &bare));
    let bare = result_id(&ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-bare"),
            version: None,
        },
    )));
    let before = seq(&hub, "acme");
    refused(
        &qualify(&hub, &staff("acme"), &bare, 1, &evidence),
        "job bracket-bare names no shop machine (a bare manifest), so there is no machine to qualify",
    );
    assert_eq!(seq(&hub, "acme"), before);
    let read = read_result(&hub, &bare);
    assert_eq!(read.metadata["qualification"]["status"], "no_machine");
    assert_eq!(allowed(&read, "qualify")["allowed"], false);
}

/// Runs job `id`, the sample with `change` made to its file.
fn run_changed(hub: &Hub, revision: &Digest, id: &str, change: impl Fn(&mut Value)) -> Digest {
    let mut file = wrap(
        set_with(&manifest(revision), "/job_id", json!(id)),
        one_tool(),
    );
    change(&mut file);
    ok(import(hub, &file));
    result_id(&ok(job(
        hub,
        JobCommand::Run {
            job: job_id(id),
            version: None,
        },
    )))
}

/// The steps a result's read counts, and why others were left out.
fn counted(hub: &Hub, id: &Digest) -> (usize, Value) {
    let qualification = read_result(hub, id).metadata["qualification"].clone();
    let steps = qualification["steps"].as_array().unwrap();
    (
        steps.iter().filter(|s| s["recorded"] == true).count(),
        qualification["not_counted_text"].clone(),
    )
}

#[test]
fn a_step_counts_only_for_the_controller_settings_and_spindle_nose_it_was_recorded_with() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    policy(&hub, &["mario"]);
    let first = run_changed(&hub, &revision, "bracket-op1", |_| {});
    let evidence = stored(&hub, "witnessed");
    ok(qualify(&hub, &staff("acme"), &first, 1, &evidence));
    old_step(&hub, &staff("acme"), &first, 2, &evidence);

    let same = run_changed(&hub, &revision, "same", |_| {});
    assert_eq!(counted(&hub, &same), (2, Value::Null));
    // The profile id, version and digest, dialect id and post version are the
    // same words in each of these.
    let controller = run_changed(&hub, &revision, "controller", |file| {
        file["manifest"]["controller"] = json!("2");
    });
    let nose = run_changed(&hub, &revision, "nose", |file| {
        file["spindle_nose_mm"][1]["radius_mm"] = json!(40.0);
    });
    for (other, what) in [
        (&controller, "controller settings or spindle nose outline"),
        (&nose, "spindle nose outline"),
    ] {
        assert_eq!(
            counted(&hub, other),
            (0, json!(format!("Steps recorded for the same profile and post do not count, because what the machine was qualified with differs: {what}.")))
        );
        refused(
            &qualify(&hub, &staff("acme"), other, 3, &evidence),
            "step 3 cannot be recorded before step 1",
        );
    }
    for other in [&controller, &nose] {
        ok(qualify(&hub, &staff("acme"), other, 1, &evidence));
        assert_eq!(counted(&hub, other).0, 1);
    }
    // The first job's own steps go on where they were.
    old_step(&hub, &staff("acme"), &first, 3, &evidence);
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
}

#[test]
fn a_step_from_before_the_key_held_the_settings_counts_only_where_its_own_result_agrees() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    policy(&hub, &["mario"]);
    let first = run_changed(&hub, &revision, "bracket-op1", |_| {});
    let evidence = stored(&hub, "witnessed");
    // As an earlier release wrote them: no digest of the settings.
    let mut key = harness_core::job::QualificationKey::new(
        "mill-1".into(),
        engine
            .profile(&serde_json::to_vec(&json!({"manifest": {}})).unwrap())
            .unwrap(),
        None,
    );
    key.controller_digest = None;
    let written = serde_json::to_value(&key).unwrap();
    assert_eq!(written.as_object().unwrap().len(), 6, "{written}");
    for step in 1..=2 {
        FsEventLog::new(dir.path())
            .append(
                &tenant("acme"),
                &staff("acme").actor,
                1_797_000_000_000,
                EventKind::Job {
                    record: JobEvent::JobQualificationRecorded {
                        result: first.clone(),
                        key: key.clone(),
                        step,
                        evidence: evidence.clone(),
                        note: None,
                        export: None,
                    },
                },
            )
            .unwrap();
    }
    let hub = hub_with(dir.path(), &engine);
    let same = run_changed(&hub, &revision, "same", |_| {});
    let other = run_changed(&hub, &revision, "other", |file| {
        file["manifest"]["controller"] = json!("2");
    });
    assert_eq!(counted(&hub, &first), (2, Value::Null));
    assert_eq!(counted(&hub, &same), (2, Value::Null));
    assert_eq!(counted(&hub, &other).0, 0);
    // The next step follows the old ones for the settings they were for, and
    // starts again for others.
    refused(
        &qualify(&hub, &staff("acme"), &same, 2, &evidence),
        "step 2 is already recorded for mill-1",
    );
    refused(
        &qualify(&hub, &staff("acme"), &same, 3, &evidence),
        "no program was saved for step 3",
    );
    FsEventLog::new(dir.path())
        .append(
            &tenant("acme"),
            &staff("acme").actor,
            1_797_000_000_000,
            EventKind::Job {
                record: JobEvent::JobQualificationRecorded {
                    result: same.clone(),
                    key: serde_json::from_value(
                        read_result(&hub, &same).metadata["qualification"]["key"].clone(),
                    )
                    .unwrap(),
                    step: 3,
                    evidence: evidence.clone(),
                    note: None,
                    export: None,
                },
            },
        )
        .unwrap();
    refused(
        &qualify(&hub, &staff("acme"), &other, 3, &evidence),
        "step 3 cannot be recorded before step 1",
    );
    ok(qualify(&hub, &staff("acme"), &other, 1, &evidence));
    assert_eq!(counted(&hub, &first).0, 3);
    assert_eq!(counted(&hub, &other).0, 1);
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
}

#[test]
fn a_hand_written_qualification_step_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = ready(dir.path());
    policy(&hub, &["mario"]);
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let evidence = stored(&hub, "decoder agreement report");
    let profile = engine
        .profile(&serde_json::to_vec(&json!({"manifest": {}})).unwrap())
        .unwrap();
    let key = harness_core::job::QualificationKey::new("mill-1".into(), profile, None);
    let step = |key: &harness_core::job::QualificationKey,
                step: u8,
                evidence: &Digest,
                note: Option<&str>| {
        JobEvent::JobQualificationRecorded {
            result: id.clone(),
            key: key.clone(),
            step,
            evidence: evidence.clone(),
            note: note.map(str::to_owned),
            export: None,
        }
    };
    assert_eq!(
        replay_check(&hub, &step(&key, 1, &evidence, None)),
        "accepted"
    );
    let mut elsewhere = key.clone();
    elsewhere.machine = "mill-2".into();
    let mut blank = key.clone();
    blank.dialect_id = " ".into();
    for (record, needle) in [
        (
            step(&key, 2, &evidence, None),
            "step 2 cannot be recorded before step 1",
        ),
        (
            step(&key, 0, &evidence, None),
            "step 0 is not one of 1 to 4",
        ),
        (step(&key, 1, &d("not stored"), None), "artifact"),
        (
            step(&key, 1, &evidence, Some("")),
            "qualification note is not valid: it is empty",
        ),
        (
            step(&elsewhere, 1, &evidence, None),
            "it names shop machine mill-2, and the job of result",
        ),
        (
            step(&blank, 1, &evidence, None),
            "dialect id is not valid: it is empty",
        ),
    ] {
        let message = replay_check(&hub, &record);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
    let state = hub.state(&tenant("acme")).unwrap();
    let message = state
        .jobs
        .check_actor(
            &step(&key, 1, &evidence, None),
            &ActorId::parse("bob").unwrap(),
            &state.products.sourcing,
            &ApprovalBasis::default(),
        )
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("bob is not a declared approver"),
        "{message}"
    );
}

#[test]
fn record_text_over_its_limit_a_blank_optional_field_and_qualify_with_no_engine_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, id, finding) = with_finding(dir.path());
    let mario = staff("acme");
    let shop = staff("shop");
    let evidence = stored(&hub, "decoder agreement report");
    let (before, before_shop) = (seq(&hub, "acme"), seq(&hub, "shop"));
    let long = "x".repeat(1025);
    refused(
        &accept(&hub, &mario, &id, &finding, &long),
        "acceptance reason is not valid: exceeds maximum length of 1024 bytes",
    );
    refused(
        &hub.execute(
            &mario,
            Command::Job(JobCommand::Qualify {
                result: id.clone(),
                step: 1,
                evidence: evidence.clone(),
                note: Some(long.clone()),
            }),
        ),
        "qualification note is not valid: exceeds maximum length of 1024 bytes",
    );
    refused(
        &hub.execute(
            &mario,
            Command::Job(JobCommand::Qualify {
                result: id.clone(),
                step: 1,
                evidence: evidence.clone(),
                note: Some(" ".into()),
            }),
        ),
        "qualification note is not valid: it is empty",
    );
    let mut supplier = stock_spec();
    supplier["supplier"] = json!(" ");
    let mut stock_note = stock_spec();
    stock_note["note"] = json!("");
    let mut fixture_note = fixture_spec();
    fixture_note["note"] = json!("  ");
    let mut long_material = stock_spec();
    long_material["material"] = json!("x".repeat(257));
    refused(
        &declare_stock(&hub, &shop, "bar-1", supplier),
        "stock supplier is not valid: it is empty",
    );
    refused(
        &declare_stock(&hub, &shop, "bar-1", stock_note),
        "stock note is not valid: it is empty",
    );
    refused(
        &declare_stock(&hub, &shop, "bar-1", long_material),
        "stock material is not valid: exceeds maximum length of 256 bytes",
    );
    refused(
        &declare_fixture(&hub, &shop, "vise-1", fixture_note),
        "fixture note is not valid: it is empty",
    );
    // A hub with no engine cannot read the profile a step is keyed to.
    let no_engine = Hub::with_clock(dir.path(), Box::new(FixedClock)).with_shop(tenant("shop"));
    refused(
        &qualify(&no_engine, &mario, &id, 1, &evidence),
        "This hub has no CAM engine",
    );
    assert_eq!(seq(&hub, "acme"), before);
    assert_eq!(seq(&hub, "shop"), before_shop);
}

#[test]
fn a_manifest_whose_profile_cannot_be_read_leaves_the_result_read_standing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = ready(dir.path());
    policy(&hub, &["mario"]);
    let mut unreadable = manifest(&revision);
    unreadable["profile_version"] = json!("unreadable");
    ok(import(&hub, &wrap(unreadable, one_tool())));
    let id = result_id(&ok(run(&hub)));
    let read = read_result(&hub, &id);
    assert_eq!(read.metadata["state"], "clean");
    assert_eq!(read.metadata["qualification"]["status"], "unknown");
    assert_eq!(
        read.metadata["qualification"]["status_text"],
        "The machine profile of this result's manifest cannot be read: job manifest is not valid: its profile cannot be read"
    );
    let entry = allowed(&read, "qualify");
    assert_eq!(entry["allowed"], false);
    assert_eq!(
        entry["reason"],
        read.metadata["qualification"]["status_text"]
    );
    let evidence = stored(&hub, "decoder agreement report");
    let before = seq(&hub, "acme");
    refused(
        &qualify(&hub, &staff("acme"), &id, 1, &evidence),
        "its profile cannot be read",
    );
    assert_eq!(seq(&hub, "acme"), before);
}

// The release gate read, `job.gate` (page 21, step A2).

/// A geometry worker that passes every file except one that says "broken",
/// and measures each as a box of its size from the origin.
struct Shapes([f64; 3]);

/// The size most tests use: a 10 mm cube.
const CUBE: Shapes = Shapes([10.0; 3]);

impl harness_core::geometry::GeometryWorker for Shapes {
    fn name(&self) -> &str {
        "shapes"
    }

    fn version(&self) -> &str {
        "1"
    }

    fn inspect(
        &self,
        input: &harness_core::geometry::GeometryInput<'_>,
    ) -> Result<harness_core::geometry::GeometryReport, Error> {
        let broken = String::from_utf8_lossy(input.bytes).contains("broken");
        Ok(harness_core::geometry::GeometryReport {
            method: "stand-in".into(),
            source_unit: harness_core::LengthUnit::Millimetre,
            valid: !broken,
            findings: Vec::new(),
            measurements: Some(harness_core::geometry::Measurements {
                volume_mm3: 1000.0,
                area_mm2: 600.0,
                bbox_min_mm: [0.0; 3],
                bbox_max_mm: self.0,
            }),
            features: Vec::new(),
            thin_sections: Vec::new(),
            corners: Vec::new(),
        })
    }

    fn render(&self, _: &harness_core::geometry::GeometryInput<'_>) -> Result<Vec<u8>, Error> {
        Ok(Vec::new())
    }
}

fn gate(hub: &Hub, id: &Digest) -> ToolResult {
    ok(job(hub, JobCommand::Gate { result: id.clone() }))
}

fn export(hub: &Hub, id: &Digest) -> ToolResult {
    job(hub, JobCommand::Export { result: id.clone() })
}

/// What either tenant holds: its sequence and its artifacts.
fn holdings(hub: &Hub) -> (u64, u64, Vec<Digest>, Vec<Digest>) {
    let acme = hub.state(&tenant("acme")).unwrap();
    let shop = hub.state(&tenant("shop")).unwrap();
    (
        acme.seq,
        shop.seq,
        acme.artifacts.keys().cloned().collect(),
        shop.artifacts.keys().cloned().collect(),
    )
}

/// Exports `id` and requires a refusal that names `needle` in its summary or
/// failures, holds no program text, and stores nothing in either tenant.
fn export_refused(hub: &Hub, id: &Digest, needle: &str) -> ToolResult {
    let before = holdings(hub);
    let refusal = export(hub, id);
    assert!(!refusal.ok, "the export was not refused: {refusal:#?}");
    let words = format!("{}\n{}", refusal.summary, refusal.findings.join("\n"));
    assert!(words.contains(needle), "{needle:?} not in:\n{words}");
    assert!(
        !refusal.metadata.contains_key("text"),
        "a refusal holds no program text"
    );
    let answer = serde_json::to_string(&refusal).unwrap();
    assert!(!answer.contains("program/"), "{answer}");
    assert!(!answer.contains("SECRET"), "{answer}");
    assert_eq!(holdings(hub), before, "a refused export stores nothing");
    let state = hub.state(&tenant("acme")).unwrap();
    if let Some(program) = state
        .jobs
        .results
        .get(id)
        .and_then(|found| found.content.digests.program.as_ref())
    {
        assert!(!state.artifacts.contains_key(program));
        assert!(hub.artifact(&tenant("acme"), program).is_err());
    }
    refusal
}

fn check<'a>(read: &'a ToolResult, name: &str) -> &'a Value {
    read.metadata["before_gate"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["check"] == name)
        .unwrap_or_else(|| panic!("no check {name}"))
}

fn condition(read: &ToolResult, number: u8) -> &Value {
    &read.metadata["conditions"][usize::from(number) - 1]
}

/// The hub's words for the failures of one condition.
fn failure_texts(read: &ToolResult, number: u8) -> Vec<String> {
    condition(read, number)["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["text"].as_str().unwrap().to_owned())
        .collect()
}

/// The numbers of the conditions that failed.
fn failed_conditions(read: &ToolResult) -> Vec<u64> {
    read.metadata["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|found| found["state"] == "failed")
        .map(|found| found["number"].as_u64().unwrap())
        .collect()
}

/// The checks before the gate that did not pass, with their state.
fn checks_not_passed(read: &ToolResult) -> Vec<(String, String)> {
    read.metadata["before_gate"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|found| found["state"] != "passed")
        .map(|found| {
            (
                found["check"].as_str().unwrap().to_owned(),
                found["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn inspect(hub: &Hub, revision: &Digest) {
    ok(hub.execute(
        &staff("acme"),
        Command::InspectGeometry {
            revision: revision.clone(),
            role: "geometry".into(),
            cross_check: None,
        },
    ));
}

/// A hub with a geometry worker, the shop floor, part bracket, mario named
/// in the sourcing policy and the bracket's geometry inspected.
fn gate_ready(dir: &Path) -> (Hub, StandIn, Digest) {
    gate_ready_with(dir, Box::new(CUBE))
}

/// [`gate_ready`] with another geometry worker.
fn gate_ready_with(
    dir: &Path,
    worker: Box<dyn harness_core::geometry::GeometryWorker>,
) -> (Hub, StandIn, Digest) {
    let (hub, engine, revision) = gate_floor(dir, worker, "bracket");
    inspect(&hub, &revision);
    (hub, engine, revision)
}

/// [`gate_ready_with`] for part `part`, up to its inspection: nothing is
/// inspected.
fn gate_floor(
    dir: &Path,
    worker: Box<dyn harness_core::geometry::GeometryWorker>,
    part: &str,
) -> (Hub, StandIn, Digest) {
    let engine = StandIn::default();
    let hub = hub_with(dir, &engine).with_geometry(worker);
    shop_floor(&hub);
    let revision = workspace(&hub, part);
    policy(&hub, &["mario"]);
    (hub, engine, revision)
}

/// Declares the stock and the fixture the sample manifest names.
fn shop_records(hub: &Hub, stock: Value) {
    ok(declare_stock(hub, &staff("shop"), "bar-6061", stock));
    ok(declare_fixture(
        hub,
        &staff("shop"),
        "vise-1",
        fixture_spec(),
    ));
}

/// Records the four qualification steps for a result's machine and profile.
fn qualify_all(hub: &Hub, result: &Digest) {
    old_steps(hub, &staff("acme"), result, |step| {
        stored(hub, &format!("qualification step {step} of {result}"))
    });
}

/// Imports and runs `file`, then qualifies and approves the result.
fn released_ready(hub: &Hub, file: &Value) -> Digest {
    ok(import(hub, file));
    let id = result_id(&ok(job(
        hub,
        JobCommand::Run {
            job: job_id(file["manifest"]["job_id"].as_str().unwrap()),
            version: None,
        },
    )));
    qualify_all(hub, &id);
    ok(approve(hub, &staff("acme"), &id));
    id
}

/// Everything in place: the gate passes.
fn passing(dir: &Path) -> (Hub, StandIn, Digest, Digest) {
    let (hub, engine, revision) = gate_ready(dir);
    shop_records(&hub, stock_spec());
    let id = released_ready(&hub, &wrap(manifest(&revision), one_tool()));
    (hub, engine, revision, id)
}

#[test]
fn with_every_record_in_place_the_gate_passes_and_the_read_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision, id) = passing(dir.path());
    let before = (seq(&hub, "acme"), seq(&hub, "shop"));
    let artifacts = hub.state(&tenant("acme")).unwrap().artifacts.len();
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert!(
        read.summary.starts_with("The release gate passed"),
        "{}",
        read.summary
    );
    assert!(checks_not_passed(&read).is_empty(), "{read:#?}");
    assert!(failed_conditions(&read).is_empty());
    for number in 1..=8 {
        assert_eq!(condition(&read, number)["state"], "passed");
        assert_eq!(condition(&read, number)["number"], number);
    }
    assert_eq!(
        condition(&read, 1)["title"],
        "The revision has no open blocking requirement or question"
    );
    assert!(read.metadata["release_digest"].is_string());
    assert_eq!(read.metadata["released"], false);
    assert_eq!(read.metadata["needed"], json!([]));
    // The read writes nothing, in either tenant.
    assert_eq!((seq(&hub, "acme"), seq(&hub, "shop")), before);
    assert_eq!(
        hub.state(&tenant("acme")).unwrap().artifacts.len(),
        artifacts
    );
    // The program text is made in memory and never put in the answer.
    let content = &hub.state(&tenant("acme")).unwrap().jobs.results[&id].content;
    let resolved = hub.artifact(&tenant("acme"), &content.manifest).unwrap();
    let text = format!("program/{}/", Digest::of(&resolved));
    assert!(!serde_json::to_string(&read).unwrap().contains(&text));
    assert_eq!(read.metadata["program"], json!(content.digests.program));
    assert_eq!(
        condition(&read, 5)["inputs"]["made_again"],
        json!(content.digests.program)
    );

    // The evidence the hub built from its records.
    let evidence = engine.last_gate();
    assert_eq!(evidence.tenant, tenant("acme"));
    assert_eq!(evidence.revision_clearance.revision, revision);
    assert_eq!(evidence.revision_clearance.open_blocking_requirements, 0);
    assert!(evidence.geometry_check.passed);
    let state = hub.state(&tenant("acme")).unwrap();
    assert!(state
        .evidence
        .contains_key(&evidence.geometry_check.evidence_digest));
    let shop = hub.state(&tenant("shop")).unwrap();
    let stock = &shop.jobs.stock[&harness_core::StockId::parse("bar-6061").unwrap()];
    assert_eq!(
        evidence.shop_records.stock_records["bar-6061"],
        stock.digest
    );
    assert_eq!(evidence.shop_records.tenant, tenant("acme"));
    let t1 = shop
        .tooling
        .assembly(&ToolAssemblyId::parse("t1").unwrap())
        .unwrap();
    assert_eq!(evidence.shop_records.tool_records["t1"], t1.digest);
    assert_eq!(
        evidence
            .shop_records
            .fixture_records
            .keys()
            .collect::<Vec<_>>(),
        ["vise-1"]
    );
    assert_eq!(
        evidence.qualification.check_order_and_completeness(),
        Ok(true)
    );
    assert_eq!(evidence.approvals.len(), 1);
    assert_eq!(
        evidence.approvals[0].approver,
        ActorId::parse("mario").unwrap()
    );
    // Times in RFC 3339, from the hub's clock.
    assert_eq!(
        evidence.approvals[0].approved_at_utc,
        "2026-12-11T14:40:00.000Z"
    );

    // Each action the hub would take now, with its reason when not.
    let export = allowed(&read, "export");
    assert_eq!(export["allowed"], true);
    assert_eq!(export["reason"], Value::Null);
    assert_eq!(allowed(&read, "approve")["allowed"], false);
    assert_eq!(allowed(&read, "qualify")["allowed"], false);
    assert_eq!(allowed(&read, "accept_finding")["allowed"], false);
    let stock = allowed(&read, "declare_stock");
    assert_eq!(stock["allowed"], false);
    assert_eq!(stock["record_id"], "bar-6061");
    assert_eq!(stock["tenant"], "shop");
    assert_eq!(
        stock["reason"],
        "Stock bar-6061 is already declared in the shop, shop."
    );
    assert_eq!(allowed(&read, "declare_fixture")["record_id"], "vise-1");
    assert_eq!(read.metadata["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(read.metadata["qualification"]["status"], "qualified");

    // Customers are refused, as for every job command.
    refused(
        &hub.execute(&customer(), Command::Job(JobCommand::Gate { result: id })),
        "staff-only",
    );
}

#[test]
fn with_no_records_the_gate_names_each_missing_one_and_offers_to_declare_it() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = gate_ready(dir.path());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["passed"], false);
    assert_eq!(failed_conditions(&read), [6, 7, 8]);
    assert_eq!(
        failure_texts(&read, 7),
        [
            "There is no stock record bar-6061 in the shop. Declare it there.",
            "There is no fixture record vise-1 in the shop. Declare it there."
        ]
    );
    assert_eq!(
        failure_texts(&read, 6),
        ["0 of 4 qualification steps are recorded for shop machine mill-1 with profile mill-1-profile version 1 and post iso 1; step 1 is next."]
    );
    assert_eq!(
        failure_texts(&read, 8),
        ["No named person has approved this manifest and program. A person named in the sourcing policy approves it."]
    );
    // The checks that need the stock record are not made, and say why.
    assert_eq!(
        checks_not_passed(&read),
        [
            ("machine_material".to_owned(), "not_checked".to_owned()),
            ("cutting_material".to_owned(), "not_checked".to_owned()),
            ("part_material".to_owned(), "not_checked".to_owned()),
            ("stock_size".to_owned(), "not_checked".to_owned()),
        ]
    );
    assert_eq!(
        check(&read, "stock_size")["text"],
        "Not checked: there is no stock record bar-6061 in the shop. Declare it there."
    );
    let stock = allowed(&read, "declare_stock");
    assert_eq!(stock["allowed"], true);
    assert_eq!(stock["record_id"], "bar-6061");
    assert_eq!(stock["tenant"], "shop");
    let fixture = allowed(&read, "declare_fixture");
    assert_eq!(
        (fixture["allowed"].clone(), fixture["record_id"].clone()),
        (json!(true), json!("vise-1"))
    );
    assert_eq!(allowed(&read, "approve")["allowed"], true);
    assert_eq!(allowed(&read, "qualify")["allowed"], true);
    assert_eq!(allowed(&read, "qualify")["step"], 1);
    let export = allowed(&read, "export");
    assert_eq!(export["allowed"], false);
    assert_eq!(
        export["reason"],
        "The gate did not pass: conditions failed: 6, 7, 8."
    );
    assert_eq!(
        read.summary,
        format!("The release gate did not pass for result {id} of job bracket-op1: conditions failed: 6, 7, 8.")
    );
    assert!(read.ok);
    // What is still needed, one line per failure, in the gate's words.
    let needed: Vec<&str> = read.metadata["needed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    assert_eq!(
        needed,
        [
            "Condition 6 (The machine profile version and post version are qualified): 0 of 4 qualification steps are recorded for shop machine mill-1 with profile mill-1-profile version 1 and post iso 1; step 1 is next.",
            "Condition 7 (Tool, stock and fixture records exist for what the manifest names): There is no stock record bar-6061 in the shop. Declare it there.",
            "Condition 7 (Tool, stock and fixture records exist for what the manifest names): There is no fixture record vise-1 in the shop. Declare it there.",
            "Condition 8 (Required approvals are recorded): No named person has approved this manifest and program. A person named in the sourcing policy approves it.",
        ]
    );
    // Export is refused with every failure, in the gate's words.
    let refusal = export_refused(&hub, &id, "conditions failed: 6, 7, 8");
    assert_eq!(
        refusal.summary,
        format!("Export refused for result {id} of job bracket-op1: conditions failed: 6, 7, 8. Nothing was exported or stored.")
    );
    assert_eq!(
        refusal.findings,
        [
            "Condition 6 (The machine profile version and post version are qualified): 0 of 4 qualification steps are recorded for shop machine mill-1 with profile mill-1-profile version 1 and post iso 1; step 1 is next.",
            "Condition 7 (Tool, stock and fixture records exist for what the manifest names): There is no stock record bar-6061 in the shop. Declare it there.",
            "Condition 7 (Tool, stock and fixture records exist for what the manifest names): There is no fixture record vise-1 in the shop. Declare it there.",
            "Condition 8 (Required approvals are recorded): No named person has approved this manifest and program. A person named in the sourcing policy approves it.",
        ]
    );
    assert_eq!(refusal.metadata["conditions"], read.metadata["conditions"]);

    // A named person outside the policy is told why they cannot approve.
    let other = hub.execute(
        &as_actor("sam", "acme"),
        Command::Job(JobCommand::Gate { result: id.clone() }),
    );
    let reason = allowed(&other, "approve")["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reason.contains("sam is not a declared approver"),
        "{reason}"
    );

    // Declaring the records clears condition 7 and the record checks.
    shop_records(&hub, stock_spec());
    let read = gate(&hub, &id);
    assert_eq!(failed_conditions(&read), [6, 8]);
    assert!(checks_not_passed(&read).is_empty());
}

/// A hub after one run of the sample job, changed by `change`, with `stock`
/// declared: qualified and approved when the run finished.
struct Case {
    _dir: tempfile::TempDir,
    hub: Hub,
    engine: StandIn,
    revision: Digest,
    id: Digest,
}

impl Case {
    fn new(change: impl Fn(Value) -> Value, stock: Value) -> Self {
        Self::with_worker(Box::new(CUBE), change, stock)
    }

    /// The sample job for a part the worker measures as a box of `size`.
    fn with_part(size: [f64; 3], change: impl Fn(Value) -> Value) -> Self {
        Self::with_worker(Box::new(Shapes(size)), change, stock_spec())
    }

    fn with_worker(
        worker: Box<dyn harness_core::geometry::GeometryWorker>,
        change: impl Fn(Value) -> Value,
        stock: Value,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (hub, engine, revision) = gate_ready_with(dir.path(), worker);
        shop_records(&hub, stock);
        ok(import(&hub, &change(wrap(manifest(&revision), one_tool()))));
        let id = result_id(&ok(run(&hub)));
        let finished = hub.state(&tenant("acme")).unwrap().jobs.results[&id]
            .content
            .stopped
            .is_none();
        if finished {
            qualify_all(&hub, &id);
            ok(approve(&hub, &staff("acme"), &id));
        }
        Self {
            _dir: dir,
            hub,
            engine,
            revision,
            id,
        }
    }

    fn sample() -> Self {
        Self::new(|file| file, stock_spec())
    }

    fn gate(&self) -> ToolResult {
        gate(&self.hub, &self.id)
    }

    /// Rechecks the result with an engine whose digests hold `salt`, then
    /// puts the engine back as it was.
    fn recheck(&self, salt: &str) {
        self.engine.0.lock().unwrap().salt = salt.into();
        let done = ok(job(
            &self.hub,
            JobCommand::Recheck {
                result: self.id.clone(),
            },
        ));
        self.engine.0.lock().unwrap().salt = String::new();
        assert_eq!(done.metadata["agreed"], json!(salt.is_empty()));
    }

    fn export_refused(&self, needle: &str) -> ToolResult {
        export_refused(&self.hub, &self.id, needle)
    }

    /// Only condition 8 fails, for want of an approval that counts.
    fn gate_says_no_approval_counts(&self) {
        let read = self.gate();
        assert_eq!(read.metadata["passed"], false);
        for number in 1..=8 {
            let state = if number == 8 { "failed" } else { "passed" };
            assert_eq!(condition(&read, number)["state"], state, "{read:#?}");
        }
    }
}

/// Sets `key` of the job file's manifest.
fn with_key(key: &'static str, value: Value) -> impl Fn(Value) -> Value {
    move |mut file| {
        file["manifest"][key] = value.clone();
        file
    }
}

fn stock_of(size: [f64; 3], material: &str) -> Value {
    json!({"material": material, "shape": {"kind": "box", "size_mm": size}})
}

/// The one check before the gate that failed, with its text.
fn the_failed_check(read: &ToolResult) -> (String, String) {
    let failed: Vec<&Value> = read.metadata["before_gate"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|found| found["state"] == "failed")
        .collect();
    assert_eq!(failed.len(), 1, "{:#?}", read.metadata["before_gate"]);
    (
        failed[0]["check"].as_str().unwrap().to_owned(),
        failed[0]["text"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn a_stopped_result_has_no_program_so_the_gate_is_not_run() {
    let case = Case::new(with_key("outcome", json!("stop")), stock_spec());
    let read = case.gate();
    assert_eq!(read.metadata["passed"], false);
    assert_eq!(
        the_failed_check(&read),
        (
            "finished".to_owned(),
            "The result stopped at verify before stage 8, so there is no program. Fix the job and run it again.".to_owned()
        )
    );
    assert_eq!(check(&read, "program_unchanged")["state"], "not_checked");
    for number in 1..=8 {
        assert_eq!(condition(&read, number)["state"], "not_run");
        assert_eq!(
            condition(&read, number)["text"],
            "The result has no program, so the gate was not run."
        );
    }
    assert_eq!(
        allowed(&read, "export")["reason"],
        "The gate did not pass: checks failed: Finished; The result has no program, so the gate was not run."
    );
    // A stopped result cannot be exported.
    case.export_refused("Finished: The result stopped at verify before stage 8");
}

#[test]
fn a_newer_job_version_or_part_revision_fails_its_check() {
    let case = Case::sample();
    // A second version of the job.
    ok(import(
        &case.hub,
        &with_key("moves", json!(11))(wrap(manifest(&case.revision), one_tool())),
    ));
    let read = case.gate();
    let (name, text) = the_failed_check(&read);
    assert_eq!(name, "latest_version");
    assert!(
        text.starts_with("A newer version of job bracket-op1 was imported ("),
        "{text}"
    );
    assert!(
        text.ends_with(
            "). Run the newest version, or import this version's job file again to go back to it."
        ),
        "{text}"
    );
    case.export_refused("Latest version: A newer version of job bracket-op1 was imported");
    // Going back: the first file imported again is the third version, and
    // its result, qualification and approval are the job's again.
    let first = wrap(manifest(&case.revision), one_tool());
    let back = ok(import(&case.hub, &first));
    assert!(
        back.summary
            .starts_with("Imported job bracket-op1, version 3, ")
            && back
                .summary
                .ends_with("It is the job file of version 1 again."),
        "{}",
        back.summary
    );
    refused(&import(&case.hub, &first), "already imported");
    assert_eq!(case.gate().metadata["passed"], true);
    ok(export(&case.hub, &case.id));
    // Read by its file it is version 3, and one version is the latest.
    let shown = ok(job(
        &case.hub,
        JobCommand::Show {
            job: JobId::parse("bracket-op1").unwrap(),
            version: Some(serde_json::from_value(back.metadata["version"].clone()).unwrap()),
        },
    ));
    assert_eq!(shown.summary, "Job bracket-op1, version 3 of 3.");
    let latest: Vec<&Value> = shown.metadata["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| &v["latest"])
        .collect();
    assert_eq!(latest, [&json!(false), &json!(false), &json!(true)]);
    case.hub.verify(&tenant("acme")).unwrap();

    let case = Case::sample();
    let added = ok(case.hub.execute(
        &staff("acme"),
        Command::AddArtifact {
            bytes: b"solid bracket, revised".to_vec(),
            media_type: "model/step".into(),
            name: Some("bracket-b.step".into()),
        },
    ));
    ok(case.hub.execute(
        &staff("acme"),
        Command::CreateRevision {
            part: PartId::parse("bracket").unwrap(),
            parent: Some(case.revision.clone()),
            artifacts: BTreeMap::from([("geometry".to_owned(), added.artifacts[0].clone())]),
            material: Some("6061-T6".into()),
            quantity: Some(1),
            units: BTreeMap::new(),
        },
    ));
    assert_eq!(
        the_failed_check(&case.gate()),
        (
            "latest_revision".to_owned(),
            "A newer revision of part bracket was recorded. Import the job for the newest revision and run it.".to_owned()
        )
    );
    case.export_refused("Latest revision: A newer revision of part bracket was recorded.");
}

#[test]
fn a_bare_manifest_names_no_shop_machine_and_can_never_pass() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = gate_ready(dir.path());
    shop_records(&hub, stock_spec());
    ok(import(
        &hub,
        &set_with(&manifest(&revision), "/job_id", json!("bracket-bare")),
    ));
    let id = result_id(&ok(job(
        &hub,
        JobCommand::Run {
            job: job_id("bracket-bare"),
            version: None,
        },
    )));
    ok(approve(&hub, &staff("acme"), &id));
    let read = gate(&hub, &id);
    assert_eq!(
        the_failed_check(&read),
        (
            "shop_machine".to_owned(),
            "The job names no shop machine (a bare manifest), so it can never be exported."
                .to_owned()
        )
    );
    assert_eq!(
        check(&read, "travel")["text"],
        "Not checked: the job names no shop machine."
    );
    assert_eq!(check(&read, "machine_material")["state"], "not_checked");
    assert_eq!(failed_conditions(&read), [6]);
    assert_eq!(
        failure_texts(&read, 6),
        ["The job names no shop machine, so no qualification counts for it."]
    );
    export_refused(
        &hub,
        &id,
        "Shop machine: The job names no shop machine (a bare manifest), so it can never be exported.",
    );
    // A hand-written release of it is refused on replay, though it is
    // approved and names four stored, different files.
    let files: Vec<Digest> = (0..4)
        .map(|n| stored(&hub, &format!("{{\"bare file\": {n}}}")))
        .collect();
    let program = hub.state(&tenant("acme")).unwrap().jobs.results[&id]
        .content
        .digests
        .program
        .clone()
        .unwrap();
    let message = replay_check(
        &hub,
        &JobEvent::JobReleased {
            result: id.clone(),
            release: files[0].clone(),
            program,
            evidence: files[1].clone(),
            sheet: files[2].clone(),
            shop: tenant("shop"),
            engine: 1,
        },
    );
    assert!(
        message.contains(
            "job bracket-bare names no shop machine (a bare manifest), so it can never be released"
        ),
        "{message}"
    );
}

#[test]
fn a_tool_changed_since_the_run_fails_library_unchanged() {
    let case = Case::sample();
    ok(measure(&case.hub, 70.02));
    assert_eq!(
        the_failed_check(&case.gate()),
        (
            "library_unchanged".to_owned(),
            "The tool library changed since this result: t1 was measured again. Run the job again."
                .to_owned()
        )
    );
    case.export_refused(
        "Library unchanged: The tool library changed since this result: t1 was measured again.",
    );
}

#[test]
fn a_tool_that_no_longer_passes_the_tool_check_is_left_out_of_condition_7() {
    let case = Case::sample();
    ok(tooling(
        &case.hub,
        json!({"kind": "unload", "arguments": {"assembly": "t1"}}),
    ));
    let read = case.gate();
    assert_eq!(
        failure_texts(&read, 7),
        ["Tool t1 does not pass the tool check on mill-1 now, so it does not count: not loaded on mill-1."]
    );
    assert!(case.engine.last_gate().shop_records.tool_records.is_empty());
    case.export_refused("Tool t1 does not pass the tool check on mill-1 now");
}

#[test]
fn a_result_of_an_older_engine_passes_only_after_a_recheck_under_the_new_one_agrees() {
    let case = Case::sample();
    case.engine.0.lock().unwrap().revision = 2;
    assert_eq!(
        the_failed_check(&case.gate()),
        (
            "engine_unchanged".to_owned(),
            "This result was made by an older engine (revision 1; revision 2 is in force). Run the job again, or recheck it under the engine in force.".to_owned()
        )
    );
    case.export_refused("Engine unchanged: This result was made by an older engine (revision 1; revision 2 is in force).");
    // A recheck under the new engine that does not agree is no help.
    case.engine.0.lock().unwrap().salt = "build-2".into();
    let differed = ok(job(
        &case.hub,
        JobCommand::Recheck {
            result: case.id.clone(),
        },
    ));
    assert_eq!(differed.metadata["agreed"], false);
    case.export_refused("Engine unchanged: This result was made by an older engine (revision 1; revision 2 is in force).");
    case.engine.0.lock().unwrap().salt = String::new();
    ok(job(
        &case.hub,
        JobCommand::Recheck {
            result: case.id.clone(),
        },
    ));
    let read = case.gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert_eq!(
        check(&read, "engine_unchanged")["text"],
        "Made by engine revision 1; a recheck under revision 2, the one in force, agreed."
    );
    // The same result exports once a recheck under the engine in force agreed.
    let released = ok(export(&case.hub, &case.id));
    assert_eq!(released.metadata["released"], true);
    // A later recheck under it that does not agree undoes the earlier one.
    case.recheck("another build");
    assert_eq!(
        the_failed_check(&case.gate()).1,
        "This result was made by an older engine (revision 1; revision 2 is in force). Run the job again, or recheck it under the engine in force."
    );
}

#[test]
fn a_recheck_that_disagrees_under_the_engine_in_force_closes_the_gate_until_one_agrees() {
    let case = Case::sample();
    case.recheck("another build of revision 1");
    case.export_refused("Engine unchanged: The latest recheck under engine revision 1, the one in force, did not agree: plan digest, verification digest, program digest");
    case.recheck("");
    assert_eq!(case.gate().metadata["passed"], true);
    ok(export(&case.hub, &case.id));
}

#[test]
fn an_acceptance_of_a_finding_a_rerun_words_differently_does_not_hold_the_rerun_back() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = gate_ready(dir.path());
    shop_records(&hub, stock_spec());
    let file = wrap(
        set_with(&manifest(&revision), "/outcome", json!("findings")),
        one_tool(),
    );
    ok(import(&hub, &file));
    let first = result_id(&ok(run(&hub)));
    qualify_all(&hub, &first);
    let old = hub_finding(&hub, &first);
    ok(accept(
        &hub,
        &staff("acme"),
        &first,
        &old,
        "seen and agreed",
    ));
    ok(approve(&hub, &staff("acme"), &first));
    assert_eq!(gate(&hub, &first).metadata["passed"], true);

    // An engine update that gives the same finding of the same manifest
    // another id, as a changed word does.
    {
        let mut script = engine.0.lock().unwrap();
        script.revision = 2;
        script.salt = "build-2".into();
    }
    let second = result_id(&ok(run(&hub)));
    let content = |id: &Digest| {
        hub.state(&tenant("acme")).unwrap().jobs.results[id]
            .content
            .clone()
    };
    assert_eq!(content(&first).manifest, content(&second).manifest);
    let new = hub_finding(&hub, &second);
    assert_ne!(old, new);
    ok(accept(&hub, &staff("acme"), &second, &new, "seen again"));
    ok(approve(&hub, &staff("acme"), &second));
    let read = gate(&hub, &second);
    assert_eq!(read.metadata["acceptances"].as_array().unwrap().len(), 1);
    let given = engine.0.lock().unwrap().gates.last().unwrap().clone();
    let given: Vec<&Digest> = given.acceptances.iter().map(|a| &a.finding_id).collect();
    assert_eq!(given, [&new], "only what this result has reaches the gate");
}

#[test]
fn a_program_that_posts_differently_fails_program_unchanged_and_condition_5_and_is_never_shown() {
    let case = Case::sample();
    let secret = "G0 X0 Y0 (SECRET PROGRAM TEXT)";
    case.engine.0.lock().unwrap().repost = Some(secret.into());
    let read = case.gate();
    assert_eq!(
        the_failed_check(&read),
        (
            "program_unchanged".to_owned(),
            "The program made again does not match the verified program. Nothing was exported."
                .to_owned()
        )
    );
    // The approval names the recorded program, not the one made again, so
    // condition 8 fails as well, as it does in the real gate.
    assert_eq!(failed_conditions(&read), [5, 8]);
    assert_eq!(
        condition(&read, 8)["failures"][0]["gate"]["component"],
        "release_approval.program_digest"
    );
    assert_eq!(
        condition(&read, 5)["failures"][0]["kind"],
        "stale_or_mismatched_hash"
    );
    assert_eq!(
        condition(&read, 5)["inputs"]["made_again"],
        json!(Digest::of(secret.as_bytes()))
    );
    assert!(!serde_json::to_string(&read).unwrap().contains("SECRET"));
    case.export_refused(
        "Program unchanged: The program made again does not match the verified program.",
    );
}

#[test]
fn travel_is_matched_by_axis_name_and_an_axis_longer_than_the_travel_fails() {
    let axes = |spans: Value| with_key("axes", spans);
    // A span equal to the travel fits.
    let read = Case::new(
        axes(json!([{"name": "X", "span_mm": 300.0}, {"name": "Y", "span_mm": 200.0}])),
        stock_spec(),
    )
    .gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert_eq!(
        check(&read, "travel")["text"],
        "Every linear axis of profile mill-1-profile fits shop machine mill-1's travel (X 300 mm, Y 200 mm, Z 150 mm)."
    );
    let read = Case::new(
        axes(json!([{"name": "Y", "span_mm": 200.5}, {"name": "A", "span_mm": 10.0}])),
        stock_spec(),
    )
    .gate();
    assert_eq!(
        the_failed_check(&read),
        (
            "travel".to_owned(),
            "Shop machine mill-1: axis Y of profile mill-1-profile spans 200.5 mm, longer than the machine's Y travel of 200 mm; axis A of profile mill-1-profile is not X, Y or Z, so it cannot be matched with the machine's travel.".to_owned()
        )
    );
    Case::new(axes(json!([{"name": "Y", "span_mm": 200.5}])), stock_spec()).export_refused(
        "Travel: Shop machine mill-1: axis Y of profile mill-1-profile spans 200.5 mm",
    );
    let read = Case::new(axes(json!([])), stock_spec()).gate();
    assert_eq!(
        the_failed_check(&read).1,
        "Profile mill-1-profile names no linear axis, so its travel cannot be checked against shop machine mill-1."
    );
}

#[test]
fn the_stock_material_must_be_one_the_machine_takes_and_the_one_cut() {
    let case = Case::new(
        with_key("material", json!("7075-T6")),
        stock_of([40.0, 30.0, 12.0], "7075-T6"),
    );
    case.export_refused(
        "Machine material: Stock material 7075-T6 is not one shop machine mill-1 takes",
    );
    let read = case.gate();
    assert_eq!(
        check(&read, "machine_material")["text"],
        "Stock material 7075-T6 is not one shop machine mill-1 takes (6061-T6)."
    );
    // The part is to be 6061-T6, so the stock is not the part's either.
    assert_eq!(
        checks_not_passed(&read),
        ["machine_material", "part_material"].map(|name| (name.to_owned(), "failed".to_owned()))
    );
    assert_eq!(check(&read, "cutting_material")["state"], "passed");

    let case = Case::new(with_key("material", json!("6061-T651")), stock_spec());
    case.export_refused("Cutting material: The manifest's cutting material is 6061-T651");
    let read = case.gate();
    assert_eq!(
        the_failed_check(&read),
        (
            "cutting_material".to_owned(),
            "The manifest's cutting material is 6061-T651, and stock record bar-6061 is 6061-T6."
                .to_owned()
        )
    );
    let read = Case::new(with_key("material", Value::Null), stock_spec()).gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert_eq!(
        check(&read, "cutting_material")["text"],
        "The manifest gives no material_cutting, so there is nothing to compare."
    );
}

/// Sets the manifest's finished part envelope to boxes from the origin of
/// sizes `inner` and `outer`.
fn with_envelope(inner: [f64; 3], outer: [f64; 3]) -> impl Fn(Value) -> Value {
    with_key(
        "target",
        json!({"inner": [[0.0, 0.0, 0.0], inner], "outer": [[0.0, 0.0, 0.0], outer],
               "check_leftover": true}),
    )
}

#[test]
fn the_inspected_part_fits_the_finished_part_envelope_whichever_way_it_is_turned() {
    let read = Case::sample().gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert_eq!(check(&read, "part_size")["state"], "passed");
    assert_eq!(
        check(&read, "part_size")["text"],
        "The inspected part, 10 by 10 by 10 mm, fits the job's finished part envelope, 10 by 10 by 9.92 mm to 10 by 10 by 10.08 mm, within 0.01 mm. Only sizes are compared: nothing compares the finished shape with the part's model. The run checked that no cut enters the protected inner box and that no stock is left outside the outer one."
    );
    // It is listed right after the stock size.
    let order: Vec<&str> = read.metadata["before_gate"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| found["check"].as_str().unwrap())
        .collect();
    assert_eq!(order[order.len() - 2..], ["stock_size", "part_size"]);

    // A 40 by 30 by 10 mm part, with its envelope declared turned a quarter
    // turn about Z, and stood on its side.
    for (inner, outer) in [
        ([30.0, 40.0, 9.92], [30.0, 40.0, 10.08]),
        ([9.92, 40.0, 30.0], [10.08, 40.0, 30.0]),
    ] {
        let read = Case::with_part([40.0, 30.0, 10.0], with_envelope(inner, outer)).gate();
        assert_eq!(read.metadata["passed"], true, "{inner:?}: {read:#?}");
        assert_eq!(check(&read, "part_size")["state"], "passed", "{inner:?}");
    }
    let read = Case::with_part(
        [40.0, 30.0, 10.0],
        with_envelope([30.0, 40.0, 9.92], [30.0, 40.0, 10.08]),
    )
    .gate();
    let text = check(&read, "part_size")["text"].as_str().unwrap();
    assert!(
        text.starts_with("The inspected part, 40 by 30 by 10 mm, fits the job's finished part envelope, 30 by 40 by 9.92 mm to 30 by 40 by 10.08 mm, within 0.01 mm."),
        "{text}"
    );
}

#[test]
fn an_envelope_that_leaves_more_than_a_tenth_of_a_millimetre_on_the_part_fails() {
    let part = [40.0, 30.0, 10.0];
    let inner = [40.0, 30.0, 9.92];
    // The blank's own 12 mm declared as the finished height: a job that
    // faces nothing would leave no stock outside it.
    let case = Case::with_part(part, with_envelope(inner, [40.0, 30.0, 12.0]));
    let text = "The outer box of the job's finished part envelope, 40 by 30 by 9.92 mm to 40 by 30 by 12 mm, is too large for the inspected part, 40 by 30 by 10 mm: it leaves 2 mm on its smallest size, 10 mm, and at most 0.1 mm may be left, or stock still on the part would pass as finished. Sizes are compared largest to smallest, so it does not matter which way the part is turned. Make a new job version with the right envelope, or import the right revision of the part.";
    assert_eq!(
        the_failed_check(&case.gate()),
        ("part_size".to_owned(), text.to_owned())
    );
    case.export_refused("Part size: The outer box of the job's finished part envelope");
    let read = Case::with_part(part, with_envelope(inner, [40.1, 30.1, 10.1])).gate();
    assert_eq!(check(&read, "part_size")["state"], "passed");
    // The protected box may be as small as a pocket needs, and a job may
    // leave leftover unchecked: the check says what that means.
    let read = Case::with_part(part, |file| {
        let mut file = with_envelope([10.0, 10.0, 2.0], [40.0, 30.0, 10.08])(file);
        file["manifest"]["target"]["check_leftover"] = json!(false);
        file
    })
    .gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert!(check(&read, "part_size")["text"].as_str().unwrap().ends_with(
        "nothing compares the finished shape with the part's model. The run checked that no cut enters the protected inner box and nothing about stock left on the part, because this job does not check leftover."
    ));
}

#[test]
fn a_part_of_the_wrong_height_fails_the_part_size_check_and_export_is_refused() {
    // The sample workspace's mistake: a 20 mm high part for a 10 mm plate.
    let case = Case::with_part(
        [40.0, 30.0, 20.0],
        with_envelope([40.0, 30.0, 9.92], [40.0, 30.0, 10.08]),
    );
    let read = case.gate();
    assert_eq!(read.metadata["passed"], false);
    let text = "The inspected part, 40 by 30 by 20 mm, does not fit the job's finished part envelope, 40 by 30 by 9.92 mm to 40 by 30 by 10.08 mm: its smallest size, 20 mm, is more than 0.01 mm outside 9.92 to 10.08 mm. Sizes are compared largest to smallest, so it does not matter which way the part is turned. Make a new job version with the right envelope, or import the right revision of the part.";
    assert_eq!(
        the_failed_check(&read),
        ("part_size".to_owned(), text.to_owned())
    );
    // Both boxes apply even when leftover stock is not checked.
    let read = Case::with_part([40.0, 30.0, 20.0], |file| {
        let mut file = with_envelope([40.0, 30.0, 9.92], [40.0, 30.0, 10.08])(file);
        file["manifest"]["target"]["check_leftover"] = json!(false);
        file
    })
    .gate();
    assert_eq!(
        the_failed_check(&read),
        ("part_size".to_owned(), text.to_owned())
    );
    case.export_refused(&format!("Part size: {text}"));
}

#[test]
fn the_part_size_may_be_a_hundredth_of_a_millimetre_outside_the_envelope_and_no_more() {
    let part = [40.0, 30.0, 10.0];
    let state = |inner: [f64; 3], outer: [f64; 3]| {
        let read = Case::with_part(part, with_envelope(inner, outer)).gate();
        let found = check(&read, "part_size");
        (
            found["state"].as_str().unwrap().to_owned(),
            found["text"].as_str().unwrap().to_owned(),
        )
    };
    let outer = [40.0, 30.0, 10.08];
    assert_eq!(state([40.0, 30.0, 10.009], outer).0, "passed");
    assert_eq!(
        state([40.0, 30.0, 10.011], outer),
        (
            "failed".to_owned(),
            "The inspected part, 40 by 30 by 10 mm, does not fit the job's finished part envelope, 40 by 30 by 10.011 mm to 40 by 30 by 10.08 mm: its smallest size, 10 mm, is more than 0.01 mm outside 10.011 to 10.08 mm. Sizes are compared largest to smallest, so it does not matter which way the part is turned. Make a new job version with the right envelope, or import the right revision of the part.".to_owned()
        )
    );
    let inner = [39.9, 29.9, 9.92];
    assert_eq!(state(inner, [39.991, 30.0, 10.08]).0, "passed");
    assert_eq!(
        state(inner, [39.989, 30.0, 10.08]),
        (
            "failed".to_owned(),
            "The inspected part, 40 by 30 by 10 mm, does not fit the job's finished part envelope, 39.9 by 29.9 by 9.92 mm to 39.989 by 30 by 10.08 mm: its largest size, 40 mm, is more than 0.01 mm outside 39.9 to 39.989 mm. Sizes are compared largest to smallest, so it does not matter which way the part is turned. Make a new job version with the right envelope, or import the right revision of the part.".to_owned()
        )
    );
}

#[test]
fn before_the_part_is_inspected_its_size_is_not_checked_and_the_check_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = gate_floor(dir.path(), Box::new(CUBE), "bracket");
    shop_records(&hub, stock_spec());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    qualify_all(&hub, &id);
    ok(approve(&hub, &staff("acme"), &id));
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["passed"], false);
    assert_eq!(
        checks_not_passed(&read),
        [("part_size".to_owned(), "not_checked".to_owned())]
    );
    assert_eq!(
        check(&read, "part_size")["text"],
        "Not checked: the part's geometry has not been inspected, so its size is not known. Inspect it on the part's page; condition 2 needs that too."
    );
    assert_eq!(failed_conditions(&read), [2]);
    // As for the other checks, a check not made is not listed in the
    // refusal: the condition that names the missing inspection is.
    export_refused(&hub, &id, "Condition 2 (Geometry checks passed)");
    // Inspected, and approved with the inspection to read, it passes.
    inspect(&hub, &revision);
    assert_eq!(failed_conditions(&gate(&hub, &id)), [8]);
    ok(approve(&hub, &staff("acme"), &id));
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert_eq!(check(&read, "part_size")["state"], "passed");
}

#[test]
fn after_a_failed_inspection_the_part_size_is_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    // Shapes finds a file that says "broken" not valid.
    let (hub, _engine, revision) = gate_floor(dir.path(), Box::new(CUBE), "broken-bracket");
    shop_records(&hub, stock_spec());
    hub.execute(
        &staff("acme"),
        Command::InspectGeometry {
            revision: revision.clone(),
            role: "geometry".into(),
            cross_check: None,
        },
    );
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let read = gate(&hub, &id);
    assert_eq!(check(&read, "part_size")["state"], "not_checked");
    assert_eq!(
        check(&read, "part_size")["text"],
        "Not checked: the latest geometry inspection of the part did not pass, so its size is not used. Condition 2 says why."
    );
}

#[test]
fn a_passed_inspection_with_no_usable_size_fails_the_part_size_check() {
    // A flat bounding box: no size above zero across Z. Nothing else fails,
    // so the check itself names the cause.
    let case = Case::with_part([40.0, 30.0, 0.0], |file| file);
    let read = case.gate();
    let text = "The latest geometry inspection of the part gives no usable size: no bounding box with three sizes above zero. Inspect the part again.";
    assert_eq!(
        the_failed_check(&read),
        ("part_size".to_owned(), text.to_owned())
    );
    case.export_refused(&format!("Part size: {text}"));
}

#[test]
fn the_stock_size_agrees_within_a_hundredth_of_a_millimetre_on_the_gate_and_the_sheet() {
    let size = |value: Value| with_key("stock_size", value);
    let case = Case::new(
        size(json!({"kind": "box", "size_mm": [40.009, 30.0, 12.0]})),
        stock_spec(),
    );
    let read = case.gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    let agrees = "The manifest's stock, 40.009 by 30 by 12 mm, agrees with stock record bar-6061, 40 by 30 by 12 mm, within 0.01 mm.";
    assert_eq!(check(&read, "stock_size")["text"], agrees);
    let page = ok(sheet(&case.hub, &case.id));
    assert_eq!(page.metadata["sheet"]["stock"]["agreement"], true);
    assert_eq!(page.metadata["sheet"]["stock"]["agreement_text"], agrees);

    let case = Case::new(
        size(json!({"kind": "box", "size_mm": [40.011, 30.0, 12.0]})),
        stock_spec(),
    );
    let differs = "The manifest's stock is 40.011 by 30 by 12 mm and stock record bar-6061 is 40 by 30 by 12 mm: X differs by 0.011 mm, more than 0.01 mm.";
    assert_eq!(
        the_failed_check(&case.gate()),
        ("stock_size".to_owned(), differs.to_owned())
    );
    case.export_refused(&format!("Stock size: {differs}"));
    let page = ok(sheet(&case.hub, &case.id));
    assert_eq!(page.metadata["sheet"]["stock"]["agreement"], false);
    assert_eq!(page.metadata["sheet"]["stock"]["agreement_text"], differs);

    let read = Case::new(
        size(json!({"kind": "round_bar", "diameter_mm": 40.0, "length_mm": 12.0})),
        stock_spec(),
    )
    .gate();
    assert_eq!(
        the_failed_check(&read).1,
        "The manifest's stock is a round bar and stock record bar-6061 is a box."
    );

    // A version imported before sizes were recorded fails closed.
    let case = Case::new(size(Value::Null), stock_spec());
    assert_eq!(
        the_failed_check(&case.gate()).1,
        "This job version was imported before stock sizes were recorded. Import the job file again."
    );
    let page = ok(sheet(&case.hub, &case.id));
    assert_eq!(page.metadata["sheet"]["stock"]["agreement"], Value::Null);
}

#[test]
fn an_open_question_or_a_geometry_inspection_that_did_not_pass_fails_conditions_1_and_2() {
    let case = Case::sample();
    let raised = ok(case.hub.execute(
        &staff("acme"),
        Command::RaiseQuestion {
            content: serde_json::from_value(json!({"part": "bracket",
                "text": "Which face is the datum?",
                "source": {"from": "stated", "by": "mario", "text": "Which face is the datum?"}}))
            .unwrap(),
        },
    ));
    let read = case.gate();
    // The question is newer than the approval, so that lapses too.
    assert_eq!(failed_conditions(&read), [1, 8]);
    assert_eq!(
        failure_texts(&read, 1),
        ["The part has 0 requirement(s) nobody has confirmed and 1 unanswered question(s). Confirm or answer each, then read the gate again."]
    );
    assert_eq!(condition(&read, 1)["inputs"]["open_questions"], 1);
    case.export_refused("Condition 1 (The revision has no open blocking requirement or question): The part has 0 requirement(s)");
    let question = Digest::parse(raised.metadata["question"].as_str().unwrap()).unwrap();
    ok(case.hub.execute(
        &staff("acme"),
        Command::AnswerQuestion {
            question,
            answer: "The bottom face.".into(),
        },
    ));
    ok(approve_again(&case));
    assert!(failed_conditions(&case.gate()).is_empty());

    // No inspection recorded, then one that did not pass.
    let dir = tempfile::tempdir().unwrap();
    let engine = StandIn::default();
    let hub = hub_with(dir.path(), &engine).with_geometry(Box::new(CUBE));
    shop_floor(&hub);
    policy(&hub, &["mario"]);
    shop_records(&hub, stock_spec());
    let revision = workspace(&hub, "broken");
    let id = released_ready(&hub, &wrap(manifest(&revision), one_tool()));
    let read = gate(&hub, &id);
    assert_eq!(failed_conditions(&read), [2]);
    assert_eq!(
        failure_texts(&read, 2),
        [format!(
            "No geometry inspection is recorded for revision {revision}. Inspect its geometry."
        )]
    );
    assert!(!engine.last_gate().geometry_check.passed);
    // The gate offers to inspect, on the part's page, only while no
    // inspection is recorded.
    let entry = allowed(&read, "inspect_geometry");
    assert_eq!(entry["allowed"], true);
    assert_eq!(entry["part"], "broken");
    assert_eq!(entry["revision"], revision.as_str());
    export_refused(
        &hub,
        &id,
        "Condition 2 (Geometry checks passed): No geometry inspection is recorded",
    );
    inspect(&hub, &revision);
    let read = gate(&hub, &id);
    assert!(read.metadata["allowed"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["action"] != "inspect_geometry"));
    let text = &failure_texts(&read, 2)[0];
    assert!(
        text.starts_with(&format!(
            "The latest geometry inspection of revision {revision} ("
        )) && text.ends_with(") did not pass."),
        "{text}"
    );

    // A newer revision of the part: condition 2 still fails for the job's
    // revision, but the part's page shows the newer one, so no inspect entry.
    let dir = tempfile::tempdir().unwrap();
    let engine = StandIn::default();
    let hub = hub_with(dir.path(), &engine).with_geometry(Box::new(CUBE));
    shop_floor(&hub);
    policy(&hub, &["mario"]);
    shop_records(&hub, stock_spec());
    let revision = workspace(&hub, "broken");
    let id = released_ready(&hub, &wrap(manifest(&revision), one_tool()));
    let added = ok(hub.execute(
        &staff("acme"),
        Command::AddArtifact {
            bytes: b"solid broken, revised".to_vec(),
            media_type: "model/step".into(),
            name: Some("broken-b.step".into()),
        },
    ));
    ok(hub.execute(
        &staff("acme"),
        Command::CreateRevision {
            part: PartId::parse("broken").unwrap(),
            parent: Some(revision.clone()),
            artifacts: BTreeMap::from([("geometry".to_owned(), added.artifacts[0].clone())]),
            material: Some("6061-T6".into()),
            quantity: Some(1),
            units: BTreeMap::new(),
        },
    ));
    let read = gate(&hub, &id);
    assert_eq!(failed_conditions(&read), [2]);
    assert!(read.metadata["allowed"]
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["action"] != "inspect_geometry"));
}

#[test]
fn the_released_sheet_says_what_finding_was_accepted_by_whom_and_why() {
    let case = Case::new(with_key("outcome", json!("findings")), stock_spec());
    // Not accepted yet: nothing to say, and nothing to release.
    let before = ok(sheet(&case.hub, &case.id));
    assert_eq!(before.metadata["sheet"]["accepted_findings"], json!([]));
    let finding = hub_finding(&case.hub, &case.id);
    ok(accept(
        &case.hub,
        &staff("acme"),
        &case.id,
        &finding,
        "Watch the load meter; stop above 90 percent.",
    ));
    ok(approve_again(&case));
    ok(export(&case.hub, &case.id));
    let page = ok(sheet(&case.hub, &case.id)).metadata["sheet"].clone();
    assert_eq!(page["released"], true);
    let found = &page["accepted_findings"][0];
    assert_eq!(found["finding"], json!(finding));
    assert_eq!(found["by"], "mario");
    let text = found["text"].as_str().unwrap();
    assert!(
        text.ends_with("Accepted by mario: \"Watch the load meter; stop above 90 percent.\""),
        "{text}"
    );
    assert!(
        page["header"]
            .as_array()
            .unwrap()
            .contains(&json!({"label": "Accepted finding", "value": text})),
        "{:#}",
        page["header"]
    );
}

/// The stored sheet is never changed, so what the shop measured after the
/// release is told beside it. Without that, "measured now" on a sheet printed
/// today is what was measured on the day of the release.
#[test]
fn a_released_sheet_names_each_tool_that_changed_after_the_release() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    ok(export(&hub, &id));
    let released = ok(sheet(&hub, &id));
    assert!(released.findings.is_empty(), "{:?}", released.findings);
    // Measured again at the same length and diameter: nothing on the sheet is wrong.
    ok(measure(&hub, 70.0));
    let same = ok(sheet(&hub, &id));
    assert!(same.findings.is_empty(), "{:?}", same.findings);

    ok(measure(&hub, 69.0));
    let changed = ok(sheet(&hub, &id));
    assert_eq!(
        changed.findings,
        ["Tool t1 (T1) changed after the release: gauge length 69 mm now, 70 mm on this sheet."]
    );
    assert!(changed.next_actions[0].starts_with("Compare every tool at the machine"));
    // The sheet itself is still the one the release names, word for word.
    assert_eq!(changed.metadata["sheet"], released.metadata["sheet"]);
    assert_eq!(
        changed.metadata["sheet_digest"],
        released.metadata["sheet_digest"]
    );

    let serial = hub.state(&tenant("shop")).unwrap().tooling.assemblies
        [&ToolAssemblyId::parse("t1").unwrap()]
        .spec
        .serial
        .clone();
    ok(tooling(
        &hub,
        json!({"kind": "set_status", "arguments": {"serial": serial, "status": "worn", "reason": "Chipped edge"}}),
    ));
    let worn = ok(sheet(&hub, &id)).findings;
    assert_eq!(worn.len(), 1);
    assert!(
        worn[0].contains("69 mm now")
            && worn[0].contains("status Worn now, In service on this sheet"),
        "{worn:?}"
    );
    ok(tooling(
        &hub,
        json!({"kind": "unload", "arguments": {"assembly": "t1"}}),
    ));
    ok(tooling(
        &hub,
        json!({"kind": "dismantle", "arguments": {"assembly": "t1", "reason": "Worn out"}}),
    ));
    let gone = ok(sheet(&hub, &id)).findings;
    assert_eq!(gone.len(), 1);
    assert!(
        gone[0].starts_with("Tool t1 (T1) cannot be used now")
            && gone[0].contains("t1 is dismantled: Worn out"),
        "{gone:?}"
    );
}

/// A requirement of part bracket, confirmed by mario.
fn requires(hub: &Hub, requirement: Value) -> Digest {
    let added = ok(hub.execute(
        &staff("acme"),
        Command::AddRequirement {
            content: serde_json::from_value(json!({"part": "bracket", "requirement": requirement,
                "source": {"from": "stated", "by": "mario", "text": "the order"}}))
            .unwrap(),
        },
    ));
    let id = Digest::parse(added.metadata["requirement"].as_str().unwrap()).unwrap();
    ok(hub.execute(
        &staff("acme"),
        Command::ConfirmRequirement {
            requirement: id.clone(),
            feature: None,
        },
    ));
    id
}

fn check_requirements(case: &Case) {
    ok(case.hub.execute(
        &staff("acme"),
        Command::CheckRequirements {
            revision: case.revision.clone(),
        },
    ));
}

/// The state and text of the check "Requirements met".
fn requirements_met(case: &Case) -> (String, String) {
    let read = case.gate();
    let found = check(&read, "requirements_met");
    (
        found["state"].as_str().unwrap().to_owned(),
        found["text"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn a_part_that_does_not_meet_its_requirements_is_not_released() {
    let case = Case::sample();
    // No requirement at all passes, and says so.
    assert_eq!(
        requirements_met(&case),
        (
            "passed".to_owned(),
            "Part bracket has no recorded requirement, so there is nothing to check it against."
                .to_owned()
        )
    );
    requires(&case.hub, json!({"kind": "material", "spec": "6061-t6"}));
    let (state, text) = requirements_met(&case);
    assert_eq!(state, "failed");
    assert!(
        text.starts_with(
            "Part bracket has 1 requirement(s), and none was checked against this revision. Run it with lsh check-requirements"
        ),
        "{text}"
    );
    check_requirements(&case);
    assert_eq!(requirements_met(&case).0, "passed");
    // A requirement recorded after the check: the check does not count, even
    // one the part would meet.
    requires(&case.hub, json!({"kind": "quantity", "count": 1}));
    let (state, text) = requirements_met(&case);
    assert_eq!(state, "failed");
    assert!(
        text.contains("no longer counts, because since it was made requirement")
            && text.contains("was added"),
        "{text}"
    );
    check_requirements(&case);
    assert_eq!(requirements_met(&case).0, "passed");
    requires(&case.hub, json!({"kind": "material", "spec": "Ti-6Al-4V"}));
    check_requirements(&case);
    ok(approve_again(&case));
    case.export_refused("Requirements met: The part does not meet 1 of its requirements. material Ti-6Al-4V: the revision's material is 6061-T6, not Ti-6Al-4V.");
}

/// The same person approves the case's result again, as it is now.
fn approve_again(case: &Case) -> ToolResult {
    approve(&case.hub, &staff("acme"), &case.id)
}

/// Why each approval of the case's result does not count now, oldest first;
/// null for one that does.
fn approvals_lapsed(case: &Case) -> Vec<Value> {
    let read = case.gate();
    read.metadata["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .inspect(|found| assert_eq!(found["counts"], json!(found["why_not"].is_null())))
        .map(|found| found["why_not"].clone())
        .collect()
}

#[test]
fn an_approval_counts_only_while_nothing_it_rests_on_has_changed() {
    let case = Case::sample();
    requires(&case.hub, json!({"kind": "material", "spec": "6061-T6"}));
    check_requirements(&case);
    // The part gained a requirement after mario approved. It is met, but he
    // never saw it.
    let since = "since mario gave it, a requirement of the part was recorded or confirmed; the part's requirements were checked with another outcome";
    assert_eq!(approvals_lapsed(&case), [json!(since)]);
    let read = case.gate();
    assert_eq!(condition(&read, 8)["state"], "failed");
    assert_eq!(
        condition(&read, 8)["failures"][0]["text"],
        format!("No approval of this manifest and program counts now: {since}. A person named in the sourcing policy approves it again.")
    );
    case.export_refused("No approval of this manifest and program counts now");
    // He may approve it again, and that one counts.
    let again = allowed(&read, "approve");
    assert_eq!(
        (&again["allowed"], &again["done"]),
        (&json!(true), &json!(false))
    );
    ok(approve_again(&case));
    assert_eq!(approvals_lapsed(&case), [json!(since), Value::Null]);
    refused(&approve_again(&case), "mario has already approved");
    // Repeating the same inspection or check changes nothing it rests on.
    inspect(&case.hub, &case.revision);
    check_requirements(&case);
    assert_eq!(approvals_lapsed(&case), [json!(since), Value::Null]);
    // A question about the part does, and so does its answer.
    let raised = ok(case.hub.execute(
        &staff("acme"),
        Command::RaiseQuestion {
            content: serde_json::from_value(json!({"part": "bracket", "text": "Which face is A?",
                "source": {"from": "stated", "by": "mario", "text": "the drawing"}}))
            .unwrap(),
        },
    ));
    let asked = json!("since mario gave it, a question about the part was raised or answered");
    assert_eq!(approvals_lapsed(&case)[1], asked);
    ok(case.hub.execute(
        &staff("acme"),
        Command::AnswerQuestion {
            question: Digest::parse(raised.metadata["question"].as_str().unwrap()).unwrap(),
            answer: "The top".into(),
        },
    ));
    check_requirements(&case);
    assert_eq!(approvals_lapsed(&case)[1], asked);
    ok(approve_again(&case));
    // Another hub reading the log judges each one the same.
    let hub = hub_with(case._dir.path(), &case.engine);
    let read = gate(&hub, &case.id);
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert_eq!(read.metadata["approvals"][1]["why_not"], asked);
    ok(export(&hub, &case.id));
    // What was released stays released when the part changes later.
    requires(&hub, json!({"kind": "quantity", "count": 1}));
    assert_eq!(
        approvals_lapsed(&case)
            .iter()
            .filter(|w| w.is_null())
            .count(),
        0
    );
    hub.verify(&tenant("acme")).unwrap();
}

/// Two alike machines: the program is the same, and so is its digest, but
/// nobody approved running it on the other one.
#[test]
fn an_approval_is_for_the_shop_machine_the_job_names() {
    let case = Case::sample();
    let machine: harness_core::shop::MachineProfile = serde_json::from_value(json!({
        "name": "mill-2", "travel_mm": [300.0, 200.0, 150.0], "materials": ["6061-T6"],
        "tools": [{"diameter_mm": 6.0, "reach_mm": 20.0}]
    }))
    .unwrap();
    ok(case.hub.execute(
        &staff("shop"),
        Command::DeclareMachineProfile { content: machine },
    ));
    for command in [
        json!({"kind": "declare_capacity", "arguments": {"machine": "mill-2", "spec": {
            "changer": "automatic", "stations": 6, "spindle_interface": "BT30"}}}),
        json!({"kind": "unload", "arguments": {"assembly": "t1"}}),
        json!({"kind": "load", "arguments": {"assembly": "t1", "machine": "mill-2", "station": 1}}),
    ] {
        ok(tooling(&case.hub, command));
    }
    let mut file = wrap(manifest(&case.revision), one_tool());
    file["machine"] = json!("mill-2");
    ok(import(&case.hub, &file));
    let other = result_id(&ok(run(&case.hub)));
    assert_ne!(other, case.id);
    let program = |id: &Digest| {
        let state = case.hub.state(&tenant("acme")).unwrap();
        state.jobs.results[id].content.digests.program.clone()
    };
    assert_eq!(program(&other), program(&case.id));
    let approvals = gate(&case.hub, &other).metadata["approvals"].clone();
    assert_eq!(
        approvals[0]["why_not"],
        "since mario gave it, the job is for another shop machine"
    );
    assert_eq!(approvals_lapsed(&case), [Value::Null]);
}

/// The entry says what the approval rested on, so that it cannot be written,
/// or moved, behind something its maker had not seen.
#[test]
fn an_approval_says_what_it_rests_on_and_holds_nowhere_else_in_the_log() {
    let case = Case::sample();
    let state = case.hub.state(&tenant("acme")).unwrap();
    let approval = FsEventLog::new(case._dir.path())
        .read(&tenant("acme"))
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|event| match event.body.kind {
            EventKind::Job {
                record: record @ JobEvent::JobApproved { .. },
            } => Some(record),
            _ => None,
        })
        .unwrap();
    assert!(matches!(
        &approval,
        JobEvent::JobApproved { basis: Some(_), .. }
    ));
    let elsewhere = state.jobs.check_actor(
        &approval,
        &ActorId::parse("mario").unwrap(),
        &state.products.sourcing,
        &ApprovalBasis::default(),
    );
    assert!(elsewhere
        .unwrap_err()
        .to_string()
        .contains("rests on other records of the part"));
}

/// Signs with one key, and counts.
struct Hand(
    p256::ecdsa::SigningKey,
    Arc<std::sync::atomic::AtomicUsize>,
    Box<dyn Fn(usize) + Send + Sync>,
);

impl harness_core::hub::PersonSigner for Hand {
    fn sign(
        &self,
        request: &harness_core::hub::SigningRequest,
    ) -> Result<harness_core::hub::KeySignature, harness_core::Error> {
        use p256::ecdsa::signature::Signer;
        let asked = self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (self.2)(asked);
        let signature: p256::ecdsa::Signature = self.0.sign(&request.message);
        Ok(harness_core::hub::KeySignature {
            public_key: harness_core::person_key::to_hex(&self.0.verifying_key().to_sec1_bytes()),
            signature: harness_core::person_key::to_hex(&signature.to_der().to_bytes()),
        })
    }
}

/// Anyone could write in an approver's name before the approvers signed. An
/// approval from then does not count once they do, not even after its maker
/// has a key; a signed one does. While mario signs it, an agent asks and
/// answers a question about the part: he is asked again, for what then holds.
#[test]
fn once_approvers_sign_only_a_signed_approval_of_what_its_maker_saw_counts() {
    let case = Case::sample();
    assert_eq!(approvals_lapsed(&case), [Value::Null]);
    // What was released on it stays released, and the log still verifies.
    ok(export(&case.hub, &case.id));
    let key = p256::ecdsa::SigningKey::from_slice(&[7; 32]).unwrap();
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let signs = |meanwhile: Box<dyn Fn(usize) + Send + Sync>| {
        asked.store(0, std::sync::atomic::Ordering::SeqCst);
        hub_with(case._dir.path(), &case.engine).with_person_signer(Box::new(Hand(
            key.clone(),
            Arc::clone(&asked),
            meanwhile,
        )))
    };
    ok(signs(Box::new(|_| ())).execute(
        &staff("acme"),
        Command::RegisterPersonKey {
            public_key: harness_core::person_key::to_hex(&key.verifying_key().to_sec1_bytes()),
            person: None,
            recovery_key: None,
            no_recovery: true,
        },
    ));
    let lapsed = approvals_lapsed(&case);
    assert!(
        lapsed[0]
            .as_str()
            .unwrap()
            .contains("before approvers signed here"),
        "{lapsed:?}"
    );

    let (root, engine) = (case._dir.path().to_owned(), case.engine.clone());
    let hub = signs(Box::new(move |asked| {
        if asked == 0 {
            let agent = Context {
                actor: ActorId::parse("claude").unwrap(),
                ..staff("acme")
            };
            let hub = hub_with(&root, &engine);
            let raised = ok(hub.execute(
                &agent,
                Command::RaiseQuestion {
                    content: serde_json::from_value(json!({"part": "bracket",
                        "text": "May the holes be left out?",
                        "source": {"from": "stated", "by": "claude", "text": "a guess"}}))
                    .unwrap(),
                },
            ));
            ok(hub.execute(
                &agent,
                Command::AnswerQuestion {
                    question: Digest::parse(raised.metadata["question"].as_str().unwrap()).unwrap(),
                    answer: "Yes.".into(),
                },
            ));
        }
    }));
    ok(approve(&hub, &staff("acme"), &case.id));
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 2);
    let lapsed = approvals_lapsed(&case);
    assert!(lapsed[0].is_string() && lapsed[1].is_null(), "{lapsed:?}");
    hub.verify(&tenant("acme")).unwrap();
}

#[test]
fn an_approval_counts_only_while_its_maker_is_an_approver() {
    let case = Case::sample();
    ok(export(&case.hub, &case.id));
    policy(&case.hub, &["ana"]);
    assert_eq!(
        approvals_lapsed(&case),
        [json!(
            "mario is no longer an approver in the sourcing policy"
        )]
    );
    case.gate_says_no_approval_counts();
    // The release he approved while he was one still verifies.
    case.hub.verify(&tenant("acme")).unwrap();
    // The release record names only the approvers that count.
    ok(approve(&case.hub, &as_actor("ana", "acme"), &case.id));
    let released = ok(export(&case.hub, &case.id));
    let approvers = &sheet(&case.hub, &case.id).metadata["sheet"]["release"]["approvers"];
    assert_eq!(approvers.as_array().unwrap().len(), 1, "{released:#?}");
    assert_eq!(approvers[0]["by"], "ana", "{approvers:#}");
    case.hub.verify(&tenant("acme")).unwrap();
}

#[test]
fn a_requirement_the_hub_cannot_check_is_named_to_whoever_approves_and_runs_the_job() {
    let case = Case::sample();
    requires(&case.hub, json!({"kind": "thread", "designation": "M6"}));
    requires(
        &case.hub,
        json!({"kind": "note", "text": "Break all edges"}),
    );
    check_requirements(&case);
    let (state, text) = requirements_met(&case);
    assert_eq!(state, "passed", "{text}");
    for part in [
        "The hub can check none of part bracket's requirements.",
        "so whoever approves the release covers them",
        "thread M6: the geometry does not carry this",
        "note \"Break all edges\": the geometry does not carry this",
    ] {
        assert!(text.contains(part), "{part:?} not in {text}");
    }
    let approved = ok(approve_again(&case));
    assert_eq!(approved.findings.len(), 2, "{:#?}", approved.findings);
    assert!(
        approved.findings.iter().any(|f| f.starts_with(
            "The hub cannot check this requirement, so your approval covers it: thread M6"
        )),
        "{:#?}",
        approved.findings
    );
    ok(export(&case.hub, &case.id));
    let sheet = sheet(&case.hub, &case.id).metadata["sheet"].clone();
    let listed = sheet["requirements_not_checked"].as_array().unwrap();
    assert_eq!(listed.len(), 2);
    let machine = sheet["at_the_machine"].as_array().unwrap();
    assert_eq!(machine.len(), 7);
    assert!(
        machine.iter().any(|line| line
            .as_str()
            .unwrap()
            .starts_with("Check this requirement of the part; the hub could not: thread M6")),
        "{machine:#?}"
    );
}

/// A question the check did not know of, raised and answered since, leaves the
/// check as it was. One that was open when it ran is in what it says, so the
/// answer undoes it.
#[test]
fn a_question_open_when_the_check_ran_undoes_it_once_answered() {
    let case = Case::sample();
    let ask = |text: &str| {
        let raised = ok(case.hub.execute(
            &staff("acme"),
            Command::RaiseQuestion {
                content: serde_json::from_value(json!({"part": "bracket", "text": text,
                    "source": {"from": "stated", "by": "mario", "text": "the drawing"}}))
                .unwrap(),
            },
        ));
        Digest::parse(raised.metadata["question"].as_str().unwrap()).unwrap()
    };
    let answer = |question: &Digest| {
        ok(case.hub.execute(
            &staff("acme"),
            Command::AnswerQuestion {
                question: question.clone(),
                answer: "The top".into(),
            },
        ));
    };
    requires(&case.hub, json!({"kind": "material", "spec": "6061-T6"}));
    let open_then = ask("Which face is A?");
    check_requirements(&case);
    answer(&open_then);
    let (state, text) = requirements_met(&case);
    assert_eq!(state, "failed", "{text}");
    assert!(
        text.contains(&format!("question {} was answered", open_then.short())),
        "{text}"
    );
    check_requirements(&case);
    assert_eq!(requirements_met(&case).0, "passed");
    answer(&ask("Which face is B?"));
    assert_eq!(requirements_met(&case).0, "passed");
}

/// While a question is open, condition 1 names it and the check is not read.
#[test]
fn an_open_question_holds_the_requirements_and_its_answer_lets_them_count() {
    let case = Case::sample();
    requires(&case.hub, json!({"kind": "material", "spec": "6061-T6"}));
    check_requirements(&case);
    let raised = ok(case.hub.execute(
        &staff("acme"),
        Command::RaiseQuestion {
            content: serde_json::from_value(json!({"part": "bracket", "text": "Which face is A?",
                "source": {"from": "stated", "by": "mario", "text": "the drawing"}}))
            .unwrap(),
        },
    ));
    // While it is open, condition 1 names it.
    assert_eq!(requirements_met(&case).0, "not_checked");
    ok(case.hub.execute(
        &staff("acme"),
        Command::AnswerQuestion {
            question: Digest::parse(raised.metadata["question"].as_str().unwrap()).unwrap(),
            answer: "The top".into(),
        },
    ));
    assert_eq!(requirements_met(&case).0, "passed");
    requires(&case.hub, json!({"kind": "quantity", "count": 1}));
    assert_eq!(requirements_met(&case).0, "failed");
    // It is worked out from the log, so another hub reading it says the same.
    let hub = hub_with(case._dir.path(), &case.engine);
    assert_eq!(
        check(&gate(&hub, &case.id), "requirements_met")["state"],
        "failed"
    );
    check_requirements(&case);
    assert_eq!(requirements_met(&case).0, "passed");
}

#[test]
fn the_stock_must_be_of_the_material_the_part_is_to_be_made_of() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _) = gate_ready(dir.path());
    shop_records(&hub, stock_spec());
    let revision = revised(&hub, "bracket", "316L");
    inspect(&hub, &revision);
    let id = released_ready(&hub, &wrap(manifest(&revision), one_tool()));
    let read = gate(&hub, &id);
    assert_eq!(
        the_failed_check(&read),
        (
            "part_material".to_owned(),
            "The part's revision is to be made of 316L, and stock record bar-6061 is 6061-T6. Make a job version with stock of the part's material, or record a revision with the right one.".to_owned()
        )
    );
    export_refused(
        &hub,
        &id,
        "Part material: The part's revision is to be made of 316L",
    );
}

/// The next revision of `part`, the same file in another material.
fn revised(hub: &Hub, part: &str, material: &str) -> Digest {
    let state = hub.state(&tenant("acme")).unwrap();
    let part = PartId::parse(part).unwrap();
    let parent = state.parts[&part].revisions.last().unwrap().clone();
    let result = ok(hub.execute(
        &staff("acme"),
        Command::CreateRevision {
            part,
            artifacts: state.revisions[&parent].artifacts.clone(),
            parent: Some(parent),
            material: Some(material.into()),
            quantity: Some(1),
            units: BTreeMap::new(),
        },
    ));
    Digest::parse(result.metadata["revision"].as_str().unwrap()).unwrap()
}

#[test]
fn a_blocking_finding_passes_condition_4_only_once_accepted_and_an_uncertain_one_never() {
    let case = Case::new(with_key("outcome", json!("findings")), stock_spec());
    let read = case.gate();
    assert_eq!(failed_conditions(&read), [4]);
    assert_eq!(
        condition(&read, 4)["failures"][0]["kind"],
        "unaccepted_finding"
    );
    case.export_refused("conditions failed: 4");
    assert_eq!(allowed(&read, "accept_finding")["allowed"], true);
    let finding = hub_finding(&case.hub, &case.id);
    ok(accept(
        &case.hub,
        &staff("acme"),
        &case.id,
        &finding,
        "Light passes; checked by hand.",
    ));
    // Whoever approved had not seen it accepted, so they approve again.
    assert_eq!(failed_conditions(&case.gate()), [8]);
    ok(approve_again(&case));
    let read = case.gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert_eq!(read.metadata["acceptances"][0]["finding"], json!(finding));
    assert_eq!(case.engine.last_gate().acceptances.len(), 1);

    let case = Case::new(with_key("outcome", json!("uncertain")), stock_spec());
    let read = case.gate();
    assert_eq!(failed_conditions(&read), [4]);
    assert_eq!(
        condition(&read, 4)["failures"][0]["kind"],
        "uncertain_finding_cannot_be_released"
    );
    case.export_refused("conditions failed: 4");
}

fn hub_finding(hub: &Hub, id: &Digest) -> Digest {
    hub.state(&tenant("acme")).unwrap().jobs.results[id]
        .content
        .findings[0]
        .id
        .clone()
}

#[test]
fn a_qualification_on_another_shop_machine_does_not_count_and_a_typed_tool_has_no_record() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = gate_ready(dir.path());
    shop_records(&hub, stock_spec());
    let mill2: harness_core::shop::MachineProfile = serde_json::from_value(json!({
        "name": "mill-2", "travel_mm": [300.0, 200.0, 150.0], "materials": ["6061-T6"],
        "tools": [{"diameter_mm": 6.0, "reach_mm": 20.0}]
    }))
    .unwrap();
    ok(hub.execute(
        &staff("shop"),
        Command::DeclareMachineProfile { content: mill2 },
    ));
    let mut on_mill2 = wrap(
        set_with(&manifest(&revision), "/job_id", json!("bracket-op2")),
        json!([]),
    );
    on_mill2["machine"] = json!("mill-2");
    let qualified = released_ready(&hub, &on_mill2);
    assert_eq!(gate(&hub, &qualified).metadata["passed"], true);
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    ok(approve(&hub, &staff("acme"), &id));
    let read = gate(&hub, &id);
    assert_eq!(failed_conditions(&read), [6]);
    assert_eq!(condition(&read, 6)["inputs"]["key"]["machine"], "mill-1");
    assert_eq!(condition(&read, 6)["inputs"]["next_step"], 1);
    assert_eq!(
        engine.last_gate().qualification.decoder_suite_evidence,
        None
    );
    export_refused(&hub, &id, "Condition 6 (The machine profile version and post version are qualified): 0 of 4 qualification steps are recorded for shop machine mill-1");

    let typed = set_with(
        &with_key("job_id", json!("bracket-typed"))(wrap(manifest(&revision), one_tool())),
        "/manifest/typed_tools",
        json!([{"record_id": "typed-1", "tool_number": 2}]),
    );
    let id = released_ready(&hub, &typed);
    let read = gate(&hub, &id);
    assert_eq!(failed_conditions(&read), [7]);
    assert_eq!(
        failure_texts(&read, 7),
        ["Tool typed-1 is typed in the manifest, not taken from the tool library, so it has no shop record. A job with a typed tool cannot be exported."]
    );
    export_refused(&hub, &id, "Tool typed-1 is typed in the manifest");
}

#[test]
fn with_no_shop_set_the_gate_says_so_and_checks_nothing_it_needs_the_shop_for() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, engine, revision) = gate_ready(dir.path());
    let hub = hub_with(dir.path(), &engine).with_geometry(Box::new(CUBE));
    shop_records(&hub, stock_spec());
    let id = released_ready(&hub, &wrap(manifest(&revision), one_tool()));
    let no_shop =
        Hub::with_clock(dir.path(), Box::new(FixedClock)).with_cam(Box::new(engine.clone()));
    let read_id = id.clone();
    let read = ok(no_shop.execute(
        &staff("acme"),
        Command::Job(JobCommand::Gate { result: id }),
    ));
    assert_eq!(read.metadata["passed"], false);
    assert_eq!(read.metadata["shop"], Value::Null);
    assert_eq!(check(&read, "shop")["state"], "failed");
    assert_eq!(check(&read, "shop")["text"], harness_core::job::NO_SHOP);
    for name in ["library_unchanged", "shop_machine", "travel", "stock_size"] {
        assert_eq!(check(&read, name)["state"], "not_checked", "{name}");
    }
    assert_eq!(failed_conditions(&read), [7]);
    assert_eq!(
        failure_texts(&read, 7),
        [
            "The stock record bar-6061 is not checked: no shop is set.",
            "The fixture record vise-1 is not checked: no shop is set.",
            "The tool record t1 is not checked: no shop is set.",
        ]
    );
    assert_eq!(
        allowed(&read, "declare_stock")["reason"],
        harness_core::job::NO_SHOP
    );
    export_refused(
        &no_shop,
        &read_id,
        &format!("Shop set: {}", harness_core::job::NO_SHOP),
    );
}

#[test]
fn a_rerun_after_a_re_measure_is_a_new_manifest_that_the_old_approval_does_not_cover() {
    let case = Case::sample();
    ok(measure(&case.hub, 70.02));
    let rerun = result_id(&ok(run(&case.hub)));
    let read = gate(&case.hub, &rerun);
    assert!(checks_not_passed(&read).is_empty(), "{read:#?}");
    // The qualification is keyed to the profile, not the manifest, so it holds.
    assert_eq!(failed_conditions(&read), [8]);
    assert!(case.engine.last_gate().approvals.is_empty());
    export_refused(
        &case.hub,
        &rerun,
        "Condition 8 (Required approvals are recorded): No named person has approved",
    );
    // The old result is refused too: its manifest is not the library's now.
    case.export_refused("Library unchanged: The tool library changed since this result");
    ok(approve(&case.hub, &staff("acme"), &rerun));
    assert_eq!(gate(&case.hub, &rerun).metadata["passed"], true);
    ok(export(&case.hub, &rerun));
}

#[test]
fn a_gate_is_not_run_when_the_profile_cannot_be_read_or_the_program_cannot_be_made_again() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, revision) = gate_ready(dir.path());
    shop_records(&hub, stock_spec());
    ok(import(
        &hub,
        &with_key("profile_version", json!("unreadable"))(wrap(manifest(&revision), one_tool())),
    ));
    let id = result_id(&ok(run(&hub)));
    ok(approve(&hub, &staff("acme"), &id));
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["passed"], false);
    let why = "The machine profile of this result's manifest cannot be read, so the gate was not run: job manifest is not valid: its profile cannot be read.";
    for number in 1..=8 {
        assert_eq!(condition(&read, number)["state"], "not_run");
        assert_eq!(condition(&read, number)["text"], why);
    }
    assert_eq!(read.metadata["not_run"], why);
    assert_eq!(
        allowed(&read, "export")["reason"],
        format!("The gate did not pass: {}.", why.trim_end_matches('.'))
    );
    assert!(engine.0.lock().unwrap().gates.is_empty());
    export_refused(&hub, &id, why);

    let case = Case::sample();
    let gates = case.engine.0.lock().unwrap().gates.len();
    case.engine.0.lock().unwrap().post_fails = true;
    let read = case.gate();
    assert_eq!(
        the_failed_check(&read),
        (
            "program_unchanged".to_owned(),
            "The program could not be made again: program is not valid: the post cannot be run."
                .to_owned()
        )
    );
    for number in 1..=8 {
        assert_eq!(
            condition(&read, number)["text"],
            "The program could not be made again, so the gate was not run."
        );
    }
    // A program that cannot be made again never reaches the gate.
    assert_eq!(case.engine.0.lock().unwrap().gates.len(), gates);
    case.export_refused("Program unchanged: The program could not be made again");
}

// Step A2, last part, and step C: export.

/// The events tenant acme appended after `after`.
fn events_after(dir: &Path, after: u64) -> Vec<harness_core::event::Event> {
    FsEventLog::new(dir)
        .read(&tenant("acme"))
        .unwrap()
        .into_iter()
        .filter(|event| event.body.seq > after)
        .collect()
}

fn header_value(sheet: &Value, label: &str) -> Value {
    sheet["header"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["label"] == label)
        .map(|row| row["value"].clone())
        .unwrap_or(Value::Null)
}

#[test]
fn export_stores_the_program_release_evidence_and_sheet_in_one_commit() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    let state = hub.state(&tenant("acme")).unwrap();
    let content = state.jobs.results[&id].content.clone();
    let program = content.digests.program.clone().unwrap();
    // Before release no reader gives the program.
    assert!(!state.artifacts.contains_key(&program));
    assert!(hub.artifact(&tenant("acme"), &program).is_err());
    let before_sheet = ok(sheet(&hub, &id));
    assert_eq!(before_sheet.metadata["released"], false);
    // Every job read before release, to search for the text once it is known.
    let job_name = job_id("bracket-op1");
    let reads_before = [
        gate(&hub, &id),
        ok(job(&hub, JobCommand::List)),
        ok(job(
            &hub,
            JobCommand::Show {
                job: job_name,
                version: None,
            },
        )),
        ok(job(&hub, JobCommand::ShowResult { result: id.clone() })),
        before_sheet.clone(),
    ];
    let shop_seq = seq(&hub, "shop");
    let acme_seq = seq(&hub, "acme");

    let released = ok(export(&hub, &id));
    let text = released.metadata["text"].as_str().unwrap().to_owned();
    assert_eq!(Digest::of(text.as_bytes()), program);
    for answer in &reads_before {
        assert!(
            !serde_json::to_string(answer).unwrap().contains(&text),
            "a read before release held the program: {answer:#?}"
        );
    }
    assert_eq!(released.metadata["program"], json!(program));
    assert_eq!(released.metadata["released"], true);
    assert_eq!(released.metadata["released_at"], "2026-12-11T14:40:00.000Z");
    assert_eq!(released.metadata["by"], "mario");
    assert_eq!(
        released.summary,
        format!(
            "Released job bracket-op1, result {id}: program {program} (1 lines), release {}, at 2026-12-11T14:40:00.000Z.",
            released.metadata["release_digest"].as_str().unwrap()
        )
    );

    // One commit: four stored files, then job_released, at one time.
    let appended = events_after(dir.path(), acme_seq);
    assert_eq!(appended.len(), 5, "{appended:#?}");
    assert!(appended
        .iter()
        .all(|event| event.body.at_ms == 1_797_000_000_000));
    let EventKind::Job {
        record:
            JobEvent::JobReleased {
                result,
                release,
                program: stored_program,
                evidence,
                sheet: stored_sheet,
                shop: released_shop,
                engine: released_engine,
            },
    } = &appended[4].body.kind
    else {
        panic!("the last event is not job_released: {appended:#?}");
    };
    assert_eq!(result, &id);
    assert_eq!(stored_program, &program);
    assert_eq!(seq(&hub, "shop"), shop_seq, "the shop is not written");
    // The release names the shop its records came from, and the engine.
    assert_eq!(released_shop, &tenant("shop"));
    assert_eq!(*released_engine, 1);
    assert_eq!(released.metadata["shop"], "shop");
    assert_eq!(released.metadata["engine"], 1);

    // After release the program is readable, exactly as exported.
    assert_eq!(
        hub.artifact(&tenant("acme"), &program).unwrap(),
        text.as_bytes()
    );
    let state = hub.state(&tenant("acme")).unwrap();
    assert_eq!(state.artifacts[&program].media_type, "text/plain");
    assert_eq!(
        state.artifacts[&program].name.as_deref(),
        Some("bracket-op1.nc")
    );
    let record = hub.artifact(&tenant("acme"), release).unwrap();
    assert_eq!(&Digest::of(&record), release);
    assert_eq!(released.metadata["release_digest"], json!(release));
    let bundle: Value =
        serde_json::from_slice(&hub.artifact(&tenant("acme"), evidence).unwrap()).unwrap();
    assert_eq!(bundle["program_digest"], json!(program));

    // The sheet read returns the stored sheet, released.
    let after = ok(sheet(&hub, &id));
    assert_eq!(after.metadata["released"], true);
    assert_eq!(after.metadata["sheet_digest"], json!(stored_sheet));
    assert_eq!(after.artifacts, std::slice::from_ref(stored_sheet));
    let stored: Value =
        serde_json::from_slice(&hub.artifact(&tenant("acme"), stored_sheet).unwrap()).unwrap();
    assert_eq!(after.metadata["sheet"], stored);
    assert_eq!(canonical::digest(&stored).unwrap(), *stored_sheet);
    assert_eq!(stored["released"], true);
    assert_eq!(stored["release"]["digest"], json!(release));
    assert_eq!(stored["release"]["by"], "mario");
    assert_eq!(stored["release"]["at"], "2026-12-11T14:40:00.000Z");
    assert_eq!(stored["release"]["approvers"][0]["by"], "mario");
    // The sheet names the shop tenant and the record digests condition 7 read.
    let shop_state = hub.state(&tenant("shop")).unwrap();
    assert_eq!(stored["release"]["shop"], "shop");
    assert_eq!(header_value(&stored, "Shop records from"), "shop");
    assert_eq!(
        stored["release"]["shop_records"]["stock"]["bar-6061"],
        json!(shop_state.jobs.stock.values().next().unwrap().digest)
    );
    assert_eq!(
        stored["release"]["shop_records"]["fixtures"]["vise-1"],
        json!(shop_state.jobs.fixtures.values().next().unwrap().digest)
    );
    assert_eq!(
        stored["release"]["shop_records"]["tools"]["t1"],
        json!(
            shop_state
                .tooling
                .assembly(&ToolAssemblyId::parse("t1").unwrap())
                .unwrap()
                .digest
        )
    );
    assert_eq!(
        stored["release_text"],
        "Released 2026-12-11T14:40:00.000Z by mario, approved by mario"
    );
    assert_eq!(
        header_value(&stored, "Released at"),
        "2026-12-11T14:40:00.000Z"
    );
    assert_eq!(header_value(&stored, "Released by"), "mario");
    assert_eq!(
        header_value(&stored, "Approved by"),
        "mario (2026-12-11T14:40:00.000Z)"
    );
    // Apart from the release, it is the sheet the person read before.
    let mut unreleased = stored.clone();
    for key in ["released", "release", "release_text", "header", "footer"] {
        unreleased[key] = before_sheet.metadata["sheet"][key].clone();
    }
    assert_eq!(unreleased, before_sheet.metadata["sheet"]);
    assert!(!serde_json::to_string(&stored).unwrap().contains(&text));

    // The gate and the job reads say it is released, and hold no program text.
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["released"], true);
    assert_eq!(read.metadata["releases"][0]["release"], json!(release));
    let listed = ok(job(&hub, JobCommand::List));
    let row = &listed.metadata["jobs"][0];
    assert_eq!(row["state"], "released");
    assert_eq!(row["latest_release"]["release"], json!(release));
    let shown = ok(job(&hub, JobCommand::ShowResult { result: id.clone() }));
    assert_eq!(shown.metadata["releases"][0]["program"], json!(program));
    for answer in [&read, &listed, &shown, &after] {
        assert!(!serde_json::to_string(answer).unwrap().contains(&text));
    }

    // The log replays to the same state, and verify re-derives the release.
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(live.jobs.releases.len(), 1);
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);

    // A second export is recorded too, with its own sheet.
    let again = ok(export(&hub, &id));
    assert_eq!(again.metadata["text"], json!(text));
    let state = hub.state(&tenant("acme")).unwrap();
    assert_eq!(state.jobs.releases.len(), 2);
    assert_eq!(
        state.jobs.latest_release(&id).unwrap().at_ms,
        1_797_000_000_000
    );
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), state);
}

#[test]
fn export_is_staff_only_and_refused_to_an_approver_through_the_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    let before = holdings(&hub);
    refused(
        &hub.execute(
            &customer(),
            Command::Job(JobCommand::Export { result: id.clone() }),
        ),
        "staff-only",
    );
    refused(
        &hub.execute_via_gateway(
            &staff("acme"),
            Command::Job(JobCommand::Export { result: id.clone() }),
        ),
        "mario is a declared approver of tenant acme",
    );
    assert_eq!(holdings(&hub), before);
    ok(export(&hub, &id));
}

#[test]
fn a_hand_written_release_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    let state = hub.state(&tenant("acme")).unwrap();
    let program = state.jobs.results[&id]
        .content
        .digests
        .program
        .clone()
        .unwrap();
    let files: Vec<Digest> = (0..4)
        .map(|n| stored(&hub, &format!("{{\"file\": {n}}}")))
        .collect();
    let release = |result: &Digest, program: &Digest, files: [&Digest; 3]| JobEvent::JobReleased {
        result: result.clone(),
        release: files[0].clone(),
        program: program.clone(),
        evidence: files[1].clone(),
        sheet: files[2].clone(),
        shop: tenant("shop"),
        engine: 1,
    };
    // The program itself is not stored, so a release naming it is refused.
    let message = replay_check(
        &hub,
        &release(&id, &program, [&files[0], &files[1], &files[2]]),
    );
    assert!(message.contains(&format!("{program}")), "{message}");
    for (record, needle) in [
        (
            release(&d("none"), &files[3], [&files[0], &files[1], &files[2]]),
            "job result",
        ),
        (
            release(&id, &files[3], [&files[0], &files[1], &files[2]]),
            "is not the program of result",
        ),
        (
            release(&id, &program, [&files[0], &files[0], &files[2]]),
            "must be four different files",
        ),
    ] {
        let message = replay_check(&hub, &record);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
}

#[test]
fn a_release_needs_an_approval_and_a_result_with_a_program_on_replay() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, revision) = gate_ready(dir.path());
    shop_records(&hub, stock_spec());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let program = hub.state(&tenant("acme")).unwrap().jobs.results[&id]
        .content
        .digests
        .program
        .clone()
        .unwrap();
    let files: Vec<Digest> = (0..3)
        .map(|n| stored(&hub, &format!("{{\"file\": {n}}}")))
        .collect();
    let record = JobEvent::JobReleased {
        result: id.clone(),
        release: files[0].clone(),
        program,
        evidence: files[1].clone(),
        sheet: files[2].clone(),
        shop: tenant("shop"),
        engine: 1,
    };
    let message = replay_check(&hub, &record);
    assert!(
        message.contains(&format!(
            "no named person has approved the manifest and program of result {id}"
        )),
        "{message}"
    );
}

#[test]
fn verify_finds_a_release_whose_stored_files_do_not_describe_it() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, _revision, id) = passing(dir.path());
    let released = ok(export(&hub, &id));
    let state = hub.state(&tenant("acme")).unwrap();
    let found = state.jobs.latest_release(&id).unwrap().clone();
    assert_eq!(released.metadata["sheet"], json!(found.sheet));
    // A second release names the real program and record, but an evidence
    // bundle and a sheet of something else. Replay accepts its shape; verify
    // reads the files and refuses it.
    let other_evidence = stored(&hub, "{\"tenant\": \"acme\"}");
    let other_sheet = stored(&hub, "{\"released\": true}");
    FsEventLog::new(dir.path())
        .append(
            &tenant("acme"),
            &ActorId::parse("mario").unwrap(),
            1_797_000_000_001,
            EventKind::Job {
                record: JobEvent::JobReleased {
                    result: id.clone(),
                    release: found.release.clone(),
                    program: found.program.clone(),
                    evidence: other_evidence,
                    sheet: other_sheet,
                    shop: tenant("shop"),
                    engine: 1,
                },
            },
        )
        .unwrap();
    let reopened = Hub::open(dir.path());
    assert!(reopened.state(&tenant("acme")).is_ok());
    let error = reopened.verify(&tenant("acme")).unwrap_err().to_string();
    assert!(error.contains("evidence bundle"), "{error}");
    // The sheet read finds the latest release's sheet is not canonical.
    let read = hub_with(dir.path(), &engine).execute(
        &staff("acme"),
        Command::Job(JobCommand::SetupSheet { result: id.clone() }),
    );
    assert!(!read.ok);
    assert!(
        read.summary.contains("is not in canonical form"),
        "{read:#?}"
    );
}

#[test]
fn a_release_record_that_does_not_hash_to_its_digest_is_refused_as_an_engine_fault() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, _revision, id) = passing(dir.path());
    engine.0.lock().unwrap().wrong_release_digest = true;
    let refusal = export_refused(
        &hub,
        &id,
        "The engine's release record does not hash to its release digest. Nothing was exported or stored.",
    );
    assert_eq!(
        refusal.recovery_hint.as_deref(),
        Some("This is a fault in the engine. Ask a person to look at it; do not retry.")
    );
    engine.0.lock().unwrap().wrong_release_digest = false;
    ok(export(&hub, &id));
}

#[test]
fn verify_posts_the_stored_plan_again_and_finds_a_different_program() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, _revision, id) = passing(dir.path());
    ok(export(&hub, &id));
    assert!(hub.verify(&tenant("acme")).is_ok());
    // The engine now posts other text for the same plan.
    engine.0.lock().unwrap().repost = Some("G0 X1".into());
    let error = hub.verify(&tenant("acme")).unwrap_err().to_string();
    assert!(
        error.contains("the stored program is not the text the stored plan posts"),
        "{error}"
    );
    // A later engine revision may word the same toolpath differently. The
    // release was made by revision 1, so revision 2 does not post it again,
    // and the release still verifies.
    engine.0.lock().unwrap().revision = 2;
    assert!(hub.verify(&tenant("acme")).is_ok());
}

/// A settable clock, for a clock set back between records.
struct SteppingClock(Arc<std::sync::atomic::AtomicU64>);

impl Clock for SteppingClock {
    fn now_ms(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[test]
fn an_export_is_refused_when_the_clock_reads_earlier_than_an_approval() {
    let dir = tempfile::tempdir().unwrap();
    let start = 1_797_000_000_000;
    let now = Arc::new(std::sync::atomic::AtomicU64::new(start));
    ROOT.with(|last| *last.borrow_mut() = dir.path().to_path_buf());
    let engine = StandIn::default();
    let hub = Hub::with_clock(dir.path(), Box::new(SteppingClock(now.clone())))
        .with_shop(tenant("shop"))
        .with_cam(Box::new(engine.clone()))
        .with_geometry(Box::new(CUBE));
    shop_floor(&hub);
    let revision = workspace(&hub, "bracket");
    policy(&hub, &["mario"]);
    inspect(&hub, &revision);
    shop_records(&hub, stock_spec());
    let id = released_ready(&hub, &wrap(manifest(&revision), one_tool()));
    // The clock is set back half a second after the approval.
    now.store(start - 500, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(gate(&hub, &id).metadata["passed"], true);
    let refusal = export_refused(
        &hub,
        &id,
        "The hub's clock reads 2026-12-11T14:39:59.500Z, earlier than when mario approved at 2026-12-11T14:40:00.000Z. A release cannot be older than the records it rests on. Nothing was exported or stored.",
    );
    assert_eq!(
        refusal.recovery_hint.as_deref(),
        Some("Check this computer's clock, then export again.")
    );
    // At the approval's time or after, it exports, and the release verifies.
    now.store(start, std::sync::atomic::Ordering::SeqCst);
    ok(export(&hub, &id));
    assert!(hub.verify(&tenant("acme")).is_ok());
}

#[test]
fn the_gate_says_its_state_now_and_an_earlier_release_never_makes_a_failing_gate_read_as_good() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["state"], "passed");
    assert_eq!(
        read.metadata["state_text"],
        "The gate passes now. Nothing has been exported yet."
    );
    assert_eq!(read.metadata["released"], false);
    assert_eq!(read.metadata["failed_text"], Value::Null);
    ok(export(&hub, &id));
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["state"], "passed");
    assert_eq!(
        read.metadata["state_text"],
        "The gate passes now. Last exported 2026-12-11T14:40:00.000Z by mario."
    );
    // The tool is taken out of the machine after the release: the gate fails
    // now, and says so first, though the result was released.
    ok(tooling(
        &hub,
        json!({"kind": "unload", "arguments": {"assembly": "t1"}}),
    ));
    let read = job(&hub, JobCommand::Gate { result: id.clone() });
    assert_eq!(read.metadata["passed"], false);
    assert_eq!(read.metadata["released"], true);
    assert_eq!(read.metadata["state"], "failed");
    assert_eq!(
        read.metadata["state_text"],
        "The gate does not pass now. Last exported 2026-12-11T14:40:00.000Z by mario. Something it rests on has changed since: do not export it again until each failure is put right."
    );
    // What failed is named once, by condition title, not only by number.
    let failed = read.metadata["failed_text"].as_str().unwrap();
    assert!(
        failed.starts_with("Not met: condition 7 (Tool, stock and fixture records exist for what the manifest names)")
            && failed.ends_with("Each is under Release gate below, and what would put it right under Still needed."),
        "{failed}"
    );
    assert_eq!(allowed(&read, "export")["allowed"], false);
}

#[test]
fn the_gate_says_whether_the_reader_is_an_approver_and_marks_actions_already_done() {
    let dir = tempfile::tempdir().unwrap();
    let engine = StandIn::default();
    let hub = hub_with(dir.path(), &engine).with_geometry(Box::new(CUBE));
    shop_floor(&hub);
    let revision = workspace(&hub, "bracket");
    inspect(&hub, &revision);
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    let person = ["accept_finding", "approve", "qualify"];
    let flags = |read: &ToolResult, action: &str| {
        let entry = allowed(read, action);
        (entry["allowed"].clone(), entry["done"].clone())
    };

    // No sourcing policy: the reader is not an approver, and each named
    // person's act is refused and not done.
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["reader_is_approver"], false);
    assert_eq!(read.metadata["approvers"], Value::Null);
    for action in person {
        assert_eq!(
            flags(&read, action),
            (json!(false), json!(false)),
            "{action}"
        );
    }
    // A policy that names someone else: still not an approver.
    policy(&hub, &["bob"]);
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["reader_is_approver"], false);
    assert_eq!(read.metadata["approvers"], json!(["bob"]));
    // Named, by bob: only a named person may change the policy.
    ok(hub.execute(
        &as_actor("bob", "acme"),
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({
                "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["bob", "mario"],
            }))
            .unwrap(),
        })),
    ));
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["reader_is_approver"], true);
    assert_eq!(read.metadata["approvers"], json!(["bob", "mario"]));
    assert_eq!(flags(&read, "approve"), (json!(true), json!(false)));
    assert_eq!(flags(&read, "qualify"), (json!(true), json!(false)));
    // Stock and fixture not declared: to do.
    assert_eq!(flags(&read, "declare_stock").1, json!(false));
    assert_eq!(flags(&read, "declare_fixture").1, json!(false));

    // Declared, qualified and approved: each is done, and not allowed.
    shop_records(&hub, stock_spec());
    qualify_all(&hub, &id);
    ok(approve(&hub, &staff("acme"), &id));
    let read = gate(&hub, &id);
    for action in ["declare_stock", "declare_fixture", "approve", "qualify"] {
        assert_eq!(
            flags(&read, action),
            (json!(false), json!(true)),
            "{action}"
        );
    }
    // Finding acceptance is never marked done: its refusal mixes reasons.
    assert_eq!(allowed(&read, "accept_finding")["done"], false);
    // Qualification is done for every reader; an approval only for the
    // person who gave it: sam is not named and has approved nothing.
    let other = ok(hub.execute(
        &as_actor("sam", "acme"),
        Command::Job(JobCommand::Gate { result: id.clone() }),
    ));
    assert_eq!(other.metadata["reader_is_approver"], false);
    assert_eq!(flags(&other, "qualify"), (json!(false), json!(true)));
    assert_eq!(flags(&other, "approve"), (json!(false), json!(false)));
}

#[test]
fn only_the_acceptances_of_this_manifest_reach_the_gate() {
    let case = Case::sample();
    // Another job in the workspace, whose blocking finding is accepted.
    let other = set_with(
        &set_with(
            &wrap(manifest(&case.revision), one_tool()),
            "/manifest/job_id",
            json!("other-op1"),
        ),
        "/manifest/outcome",
        json!("findings"),
    );
    ok(import(&case.hub, &other));
    let other_id = result_id(&ok(job(
        &case.hub,
        JobCommand::Run {
            job: job_id("other-op1"),
            version: None,
        },
    )));
    let finding = hub_finding(&case.hub, &other_id);
    ok(accept(
        &case.hub,
        &staff("acme"),
        &other_id,
        &finding,
        "Light passes; checked by hand.",
    ));
    // The sample job's gate is given no acceptance of the other manifest,
    // which the gate would refuse under condition 4.
    let read = case.gate();
    assert_eq!(read.metadata["passed"], true, "{read:#?}");
    assert!(case.engine.last_gate().acceptances.is_empty());
    assert_eq!(read.metadata["acceptances"], json!([]));
    ok(export(&case.hub, &case.id));
}

#[test]
fn an_approval_counts_only_for_the_program_it_names() {
    let case = Case::sample();
    // The same manifest, run by an engine whose post gives another program.
    case.engine.0.lock().unwrap().salt = "another post".into();
    let rerun = result_id(&ok(run(&case.hub)));
    let state = case.hub.state(&tenant("acme")).unwrap();
    let (first, second) = (
        &state.jobs.results[&case.id].content,
        &state.jobs.results[&rerun].content,
    );
    assert_eq!(first.manifest, second.manifest);
    assert_ne!(first.digests.program, second.digests.program);
    // The approval of the first program does not count for the second.
    let read = gate(&case.hub, &rerun);
    assert_eq!(failed_conditions(&read), [8]);
    assert!(case.engine.last_gate().approvals.is_empty());
    let message = replay_check(
        &case.hub,
        &JobEvent::JobReleased {
            result: rerun.clone(),
            release: stored(&case.hub, "{\"forged\": 1}"),
            program: second.digests.program.clone().unwrap(),
            evidence: stored(&case.hub, "{\"forged\": 2}"),
            sheet: stored(&case.hub, "{\"forged\": 3}"),
            shop: tenant("shop"),
            engine: 1,
        },
    );
    assert!(
        message.contains(&format!(
            "no named person has approved the manifest and program of result {rerun}"
        )),
        "{message}"
    );
    // So the same person may approve the second program: it is not a repeat.
    ok(approve(&case.hub, &staff("acme"), &rerun));
    assert_eq!(gate(&case.hub, &rerun).metadata["passed"], true);
}

/// A copy of a released result's latest release, appended to the log by
/// hand with `record` as its release record and `at_ms` as its time, then
/// verified by a fresh hub.
fn verify_forged_release(
    dir: &Path,
    engine: &StandIn,
    hub: &Hub,
    id: &Digest,
    record: Option<Value>,
    at_ms: u64,
    shop: &str,
) -> Result<TenantState, Error> {
    let found = hub
        .state(&tenant("acme"))
        .unwrap()
        .jobs
        .latest_release(id)
        .unwrap()
        .clone();
    let release = match record {
        Some(record) => stored(
            hub,
            std::str::from_utf8(&canonical::to_bytes(&record).unwrap()).unwrap(),
        ),
        None => found.release.clone(),
    };
    FsEventLog::new(dir)
        .append(
            &tenant("acme"),
            &ActorId::parse("mario").unwrap(),
            at_ms,
            EventKind::Job {
                record: JobEvent::JobReleased {
                    result: id.clone(),
                    release,
                    program: found.program,
                    evidence: found.evidence,
                    sheet: found.sheet,
                    shop: tenant(shop),
                    engine: found.engine,
                },
            },
        )
        .unwrap();
    hub_with(dir, engine).verify(&tenant("acme"))
}

#[test]
fn verify_finds_a_release_naming_an_approver_who_had_not_approved_by_then_or_another_shop() {
    let at = 1_797_000_000_000;
    let record = |hub: &Hub, id: &Digest| -> Value {
        let found = hub
            .state(&tenant("acme"))
            .unwrap()
            .jobs
            .latest_release(id)
            .unwrap()
            .clone();
        serde_json::from_slice(&hub.artifact(&tenant("acme"), &found.release).unwrap()).unwrap()
    };
    // The same files again at the same time verify: the check does not misfire.
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, _revision, id) = passing(dir.path());
    ok(export(&hub, &id));
    assert!(verify_forged_release(dir.path(), &engine, &hub, &id, None, at, "shop").is_ok());

    for (change, at_ms, shop, needle) in [
        // eve never approved.
        (
            Some(json!(["mario", "eve"])),
            at,
            "shop",
            "release record's approvers",
        ),
        // A release record that names no approver.
        (Some(json!([])), at, "shop", "release record's approvers"),
        // mario approved a millisecond after the release time.
        (None, at - 1, "shop", "release record's approvers"),
        // The release says its records came from another shop than its sheet.
        (None, at, "other-shop", "setup sheet"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (hub, engine, _revision, id) = passing(dir.path());
        ok(export(&hub, &id));
        let forged = change.map(|approvers| {
            let mut forged = record(&hub, &id);
            forged["approvers"] = approvers;
            forged
        });
        let error = verify_forged_release(dir.path(), &engine, &hub, &id, forged, at_ms, shop)
            .unwrap_err()
            .to_string();
        assert!(error.contains(needle), "{needle:?}: {error}");
    }
}

/// The job editor's reads (docs/22-job-editor.md): staff only, and only on a
/// hub with an engine. They write nothing. The CLI tests cover a ready draft,
/// the real compile check and a hub with no compile check.
#[test]
fn the_job_editor_reads_are_staff_only_need_an_engine_and_write_nothing() {
    use harness_core::job::editor::Draft;
    let dir = tempfile::tempdir().unwrap();
    let hub = hub_with(dir.path(), &StandIn::default());
    let draft = || {
        Command::Job(JobCommand::Draft {
            draft: Draft::empty(),
        })
    };
    refused(
        &hub.execute(&customer(), draft()),
        "Machining jobs are staff-only.",
    );
    refused(
        &hub.execute(
            &customer(),
            Command::Job(JobCommand::DraftFrom {
                job: harness_core::JobId::parse("job-1").unwrap(),
                version: None,
            }),
        ),
        "Machining jobs are staff-only.",
    );
    let no_engine = Hub::with_clock(dir.path(), Box::new(FixedClock));
    refused(
        &no_engine.execute(&staff("acme"), draft()),
        "This hub has no CAM engine",
    );
    let answer = hub.execute(&staff("acme"), draft());
    assert!(answer.ok, "{answer:?}");
    assert_eq!(answer.metadata["ready"], false);
    assert_eq!(answer.metadata["compiled"], Value::Null);
    let wrong = hub.execute(
        &staff("acme"),
        Command::Job(JobCommand::Draft {
            draft: Draft {
                format: "lightspeed-job-1".to_owned(),
                ..Draft::empty()
            },
        }),
    );
    refused(&wrong, "only lightspeed-job-draft-1 is read");
    let missing = hub.execute(
        &staff("acme"),
        Command::Job(JobCommand::DraftFrom {
            job: harness_core::JobId::parse("job-1").unwrap(),
            version: None,
        }),
    );
    assert!(!missing.ok);
    assert_eq!(seq(&hub, "acme"), 0);
}

// ---------------------------------------------------------------------------
// Machine setups (docs/22-job-editor.md, Step S)

/// A setup of template vmc-3-axis-iso that fits mill-1 of `shop_floor`
/// (300 by 200 by 150 mm).
fn setup_spec() -> Value {
    let axis = |name: &str, side: Option<&str>, direction: [f64; 3], half: f64, rate: f64| {
        let mut axis = json!({"name": name, "direction": direction,
            "travel_mm": {"min": -half, "max": half, "margin": 2.0},
            "max_rate": rate, "max_accel": 500.0});
        if let Some(side) = side {
            axis["side"] = json!(side);
        }
        axis
    };
    json!({
        "template": "vmc-3-axis-iso", "template_version": 1,
        "machine_profile_id": "mill-1-3x", "machine_profile_version": "1",
        "machine_profile": {
            "linear": [
                axis("X", Some("table"), [-1.0, 0.0, 0.0], 100.0, 6000.0),
                axis("Y", Some("table"), [0.0, -1.0, 0.0], 80.0, 6000.0),
                axis("Z", None, [0.0, 0.0, 1.0], 60.0, 4000.0),
            ],
            "rotary": [], "spindle_nose_mm": [0.0, 0.0, 90.0], "tool_axis": [0.0, 0.0, 1.0],
            "pole_cone_deg": null
        },
        "spindle_limits": {"min_rpm": 1000.0, "max_rpm": 18000.0, "max_power_kw": 3.5, "max_torque_nm": 4.5},
        "dialect": {"dialect_id": "iso-rs274-g54", "family": "iso_rs274", "post_version": "0.1.0",
                    "linear_decimals": 4, "rotary_decimals": 4, "feed_decimals": 1,
                    "spindle_decimals": 0, "use_tool_length_comp": true,
                    "safe_retract_machine_z_mm": 58.0},
        "spindle_nose_mm": [{"z_mm": 0.0, "radius_mm": 24.0}, {"z_mm": 20.0, "radius_mm": 24.0}]
    })
}

fn declare_setup(hub: &Hub, ctx: &Context, id: &str, machine: &str, spec: Value) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::DeclareSetup {
            setup: harness_core::SetupId::parse(id).unwrap(),
            machine: machine.to_owned(),
            spec: serde_json::from_value(spec).unwrap(),
        }),
    )
}

fn setup_form(hub: &Hub, ctx: &Context) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::SetupForm {
            draft: harness_core::job::setup::SetupDraft::empty(),
            from: None,
        }),
    )
}

/// mill-1 declared again with other travel: a new record in force.
fn redeclare_mill(hub: &Hub) {
    let machine: harness_core::shop::MachineProfile = serde_json::from_value(json!({
        "name": "mill-1", "travel_mm": [310.0, 200.0, 150.0], "materials": ["6061-T6"],
        "tools": [{"diameter_mm": 6.0, "reach_mm": 20.0}]
    }))
    .unwrap();
    ok(hub.execute(
        &staff("shop"),
        Command::DeclareMachineProfile { content: machine },
    ));
}

#[test]
fn a_machine_setup_is_declared_in_the_shop_and_read_and_its_form_is_staff_only_and_writes_nothing()
{
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    let shop = staff("shop");
    let before = seq(&hub, "shop");
    // The form needs no engine, is staff only and writes nothing.
    let no_engine = Hub::with_clock(dir.path(), Box::new(FixedClock)).with_shop(tenant("shop"));
    let form = ok(setup_form(&no_engine, &shop));
    assert_eq!(form.metadata["ready"], false);
    assert_eq!(form.metadata["words"]["title"], "Declare a machine setup");
    let customer_in_shop = Context {
        role: Role::Customer,
        ..staff("shop")
    };
    refused(
        &setup_form(&hub, &customer_in_shop),
        "Machining jobs are staff-only.",
    );
    assert_eq!(seq(&hub, "shop"), before);

    let declared = ok(declare_setup(
        &hub,
        &shop,
        "mill-1-setup-1",
        "mill-1",
        setup_spec(),
    ));
    assert_eq!(
        declared.summary,
        "Declared machine setup mill-1-setup-1: mill-1-3x version 1, iso-rs274-g54 post 0.1.0."
    );
    let records = ok(hub.execute(&shop, Command::Job(JobCommand::ShopRecords)));
    let setups = records.metadata["setups"].as_array().unwrap();
    assert_eq!(setups.len(), 1);
    assert_eq!(setups[0]["setup"], "mill-1-setup-1");
    assert_eq!(setups[0]["current"], true);
    assert_eq!(
        setups[0]["facts"][1]["value"],
        "1000 to 18000 rpm, 3.5 kW, 4.5 N·m"
    );
    // The state replays from the log with the setup in it.
    let replayed =
        TenantState::replay(&FsEventLog::new(dir.path()).read(&tenant("shop")).unwrap()).unwrap();
    assert_eq!(replayed.jobs.setups.len(), 1);

    // The machine declared again: the setup is kept, marked not current.
    redeclare_mill(&hub);
    let records = ok(hub.execute(&shop, Command::Job(JobCommand::ShopRecords)));
    assert_eq!(records.metadata["setups"][0]["current"], false);
    assert!(records.metadata["setups"][0]["current_text"]
        .as_str()
        .unwrap()
        .starts_with("Declared against an earlier record of mill-1."));
}

#[test]
fn each_refusal_of_job_declare_setup_comes_from_its_own_rule_and_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    let shop = staff("shop");
    ok(declare_setup(
        &hub,
        &shop,
        "mill-1-setup-1",
        "mill-1",
        setup_spec(),
    ));
    let before = seq(&hub, "shop");
    let before_acme = seq(&hub, "acme");
    let with = |pointer: &str, value: Value| {
        let mut spec = setup_spec();
        *spec.pointer_mut(pointer).unwrap() = value;
        spec
    };
    let without = |pointer: &str, key: &str| {
        let mut spec = setup_spec();
        spec.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        spec
    };
    refused(
        &declare_setup(&hub, &staff("acme"), "s-2", "mill-1", setup_spec()),
        "A machine setup is declared in the shop tenant, shop, not in acme.",
    );
    let no_shop =
        Hub::with_clock(dir.path(), Box::new(FixedClock)).with_cam(Box::new(StandIn::default()));
    refused(
        &declare_setup(&no_shop, &shop, "s-2", "mill-1", setup_spec()),
        "A machine setup is declared in the shop tenant, and no shop is set.",
    );
    let customer_in_shop = Context {
        role: Role::Customer,
        ..staff("shop")
    };
    refused(
        &declare_setup(&hub, &customer_in_shop, "s-2", "mill-1", setup_spec()),
        "Machining jobs are staff-only.",
    );
    for (id, machine, spec, needle) in [
        ("s-2", "mill-9", setup_spec(), "shop machine mill-9 was not found"),
        (
            "mill-1-setup-1",
            "mill-1",
            setup_spec(),
            "setup mill-1-setup-1 is already declared; a changed setup needs a new id",
        ),
        (
            "s-2",
            "mill-1",
            with("/spindle_nose_mm/1/radius_mm", json!(30.0)),
            "Profile mill-1-3x version 1 is already declared for mill-1 with other values",
        ),
        (
            "s-2",
            "mill-1",
            with("/dialect/feed_decimals", json!(2)),
            "Profile mill-1-3x version 1 is already declared for mill-1 with other values",
        ),
        (
            "s-2",
            "mill-1",
            with("/template", json!("lathe-2-axis")),
            "Template lathe-2-axis version 1 is not one the hub ships.",
        ),
        (
            "s-2",
            "mill-1",
            with("/machine_profile/linear/0/direction", json!([1.0, 0.0, 0.0])),
            "The X axis of template vmc-3-axis-iso version 1 moves the table in direction (-1, 0, 0); this setup says otherwise.",
        ),
        (
            "s-2",
            "mill-1",
            with("/machine_profile/linear/1/travel_mm/min", json!(90.0)),
            "Y travel from 90 mm must be less than travel to 80 mm.",
        ),
        (
            "s-2",
            "mill-1",
            with("/spindle_nose_mm/0/z_mm", json!(5.0)),
            "The spindle nose outline must start at height 0, the gauge line.",
        ),
        (
            "s-2",
            "mill-1",
            with("/machine_profile/linear/1/travel_mm/max", json!(130.0)),
            "Y spans 210 mm, longer than mill-1's Y travel of 200 mm.",
        ),
        (
            "s-2",
            "mill-1",
            with("/spindle_limits/max_rpm", json!(250000.0)),
            "The fastest speed must be at most 200000 rpm.",
        ),
        // The safe retract height: given, inside Z travel -60 to 60 less its
        // 2 mm margin, and exact at the 4 linear decimals.
        (
            "s-2",
            "mill-1",
            without("/dialect", "safe_retract_machine_z_mm"),
            "The safe retract height is required.",
        ),
        (
            "s-2",
            "mill-1",
            with("/dialect/safe_retract_machine_z_mm", json!(59.0)),
            "The safe retract height must be inside the Z travel less its margin, -58 to 58 mm.",
        ),
        (
            "s-2",
            "mill-1",
            with("/dialect/safe_retract_machine_z_mm", json!(57.00001)),
            "The safe retract height must have at most 4 decimals, the linear decimals.",
        ),
    ] {
        let mut spec = spec;
        if id == "s-2" && !needle.starts_with("Profile") {
            // Another profile version, so the rule on one profile id and
            // version does not answer first.
            spec["machine_profile_version"] = json!("2");
        }
        refused(&declare_setup(&hub, &shop, id, machine, spec), needle);
    }
    assert_eq!(seq(&hub, "shop"), before);
    assert_eq!(seq(&hub, "acme"), before_acme);
    // The same profile id and version with the same values is allowed.
    let mut noted = setup_spec();
    noted["note"] = json!("The same machine, a second name");
    ok(declare_setup(
        &hub,
        &shop,
        "mill-1-setup-2",
        "mill-1",
        noted,
    ));
}

#[test]
fn a_hand_written_setup_record_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    ok(declare_setup(
        &hub,
        &staff("shop"),
        "mill-1-setup-1",
        "mill-1",
        setup_spec(),
    ));
    let state = hub.state(&tenant("shop")).unwrap();
    let in_force = state.machine_profiles["mill-1"].clone();
    let record = |id: &str, machine: &str, spec: Value, digest: Option<Digest>, at: &Digest| {
        let spec: harness_core::job::setup::SetupSpec = serde_json::from_value(spec).unwrap();
        JobEvent::MachineSetupDeclared {
            setup: harness_core::SetupId::parse(id).unwrap(),
            machine: machine.to_owned(),
            machine_record: at.clone(),
            digest: digest.unwrap_or_else(|| canonical::digest(&spec).unwrap()),
            spec,
        }
    };
    let with = |pointer: &str, value: Value| {
        let mut spec = setup_spec();
        spec["machine_profile_version"] = json!("2");
        *spec.pointer_mut(pointer).unwrap() = value;
        spec
    };
    let mut other = setup_spec();
    other["machine_profile_version"] = json!("2");
    assert_eq!(
        shop_replay_check(
            &hub,
            &record("s-2", "mill-1", other.clone(), None, &in_force)
        ),
        "accepted"
    );
    // A setup declared before the safe retract height was asked for has
    // none, and still replays: only a new declaration needs it.
    let mut before_safe_z = other.clone();
    before_safe_z["dialect"]
        .as_object_mut()
        .unwrap()
        .remove("safe_retract_machine_z_mm");
    assert_eq!(
        shop_replay_check(
            &hub,
            &record("s-2", "mill-1", before_safe_z, None, &in_force)
        ),
        "accepted"
    );
    // The hub's ranges are not replay's: an old record past one still replays.
    assert_eq!(
        shop_replay_check(
            &hub,
            &record(
                "s-2",
                "mill-1",
                with("/spindle_limits/max_rpm", json!(250000.0)),
                None,
                &in_force
            )
        ),
        "accepted"
    );
    let mut without_rate = setup_spec();
    without_rate["machine_profile_version"] = json!("2");
    without_rate["machine_profile"]["linear"][0]
        .as_object_mut()
        .unwrap()
        .remove("max_rate");
    for (event, needle) in [
        (
            record("s-2", "mill-1", other.clone(), Some(d("other")), &in_force),
            "its digest is not the hash of its specification",
        ),
        (
            record(
                "s-2",
                "mill-1",
                with("/machine_profile/tool_axis", json!([1.0, 0.0, 0.0])),
                None,
                &in_force,
            ),
            "The tool axis of template vmc-3-axis-iso version 1 is (0, 0, 1)",
        ),
        (
            record("mill-1-setup-1", "mill-1", other.clone(), None, &in_force),
            "setup mill-1-setup-1 is already declared",
        ),
        (
            record(
                "s-2",
                "mill-1",
                {
                    let mut clash = setup_spec();
                    clash["spindle_limits"]["max_torque_nm"] = json!(9.0);
                    clash
                },
                None,
                &in_force,
            ),
            "Profile mill-1-3x version 1 is already declared for mill-1 with other values",
        ),
        (
            record("s-2", "mill-9", other.clone(), None, &in_force),
            "shop machine mill-9 was not found",
        ),
        (
            record("s-2", "mill-1", other.clone(), None, &d("an older record")),
            "it names a record of mill-1 that is no longer current",
        ),
        (
            record(
                "s-2",
                "mill-1",
                with("/machine_profile/linear/2/travel_mm/max", json!(-70.0)),
                None,
                &in_force,
            ),
            "Z travel from -60 mm must be less than travel to -70 mm.",
        ),
        (
            record("s-2", "mill-1", without_rate, None, &in_force),
            "Axis X has the keys",
        ),
        (
            record(
                "s-2",
                "mill-1",
                with("/machine_profile/linear/0/max_rate", json!(0.0)),
                None,
                &in_force,
            ),
            "The fastest rate of X must be a number more than 0.",
        ),
        (
            record(
                "s-2",
                "mill-1",
                with("/dialect/linear_decimals", json!(7)),
                None,
                &in_force,
            ),
            "The linear decimals must be from 3 to 6.",
        ),
        (
            record(
                "s-2",
                "mill-1",
                with("/dialect/spindle_decimals", json!(3)),
                None,
                &in_force,
            ),
            "The spindle decimals must be from 0 to 2.",
        ),
    ] {
        let message = shop_replay_check(&hub, &event);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
    // A record of the machine declared again names a record not in force.
    redeclare_mill(&hub);
    let message = shop_replay_check(&hub, &record("s-2", "mill-1", other, None, &in_force));
    assert!(message.contains("no longer current"), "{message}");
}

/// Every profile shape the setup's structural check refuses as not a valid
/// profile, the kinematics' own `MachineProfile::validate` refuses too; the
/// values a template fixes are the hub's own rule and not checked here.
#[test]
fn every_profile_the_setup_structure_refuses_the_kinematics_refuse_too() {
    let base = setup_spec();
    let spec_of = |value: &Value| -> harness_core::job::setup::SetupSpec {
        serde_json::from_value(value.clone()).unwrap()
    };
    assert!(harness_core::job::setup::structural(&spec_of(&base)).is_empty());
    for (pointer, value) in [
        ("/machine_profile/linear/0/travel_mm/max", json!(-150.0)),
        ("/machine_profile/linear/0/travel_mm/min", json!(100.0)),
        ("/machine_profile/linear/1/travel_mm/margin", json!(80.0)),
        ("/machine_profile/linear/1/travel_mm/margin", json!(-1.0)),
        ("/machine_profile/linear/2/max_rate", json!(0.0)),
        ("/machine_profile/linear/2/max_rate", json!(-5.0)),
        ("/machine_profile/linear/0/max_accel", json!(0.0)),
    ] {
        let mut changed = base.clone();
        *changed.pointer_mut(pointer).unwrap() = value.clone();
        let spec = spec_of(&changed);
        assert!(
            !harness_core::job::setup::structural(&spec).is_empty(),
            "{pointer}={value}: the structure takes it"
        );
        let profile: harness_kinematics::MachineProfile =
            serde_json::from_value(changed["machine_profile"].clone()).unwrap();
        assert!(
            profile.validate().is_err(),
            "{pointer}={value}: the kinematics take it"
        );
    }
}

// ---------------------------------------------------------------------------
// Material force data (docs/22-job-editor.md, Step C)

fn forces_spec() -> Value {
    json!({"material": "6061-T6", "source": "maker_data",
           "reference": "Maker's table for 6061-T6, page 4",
           "kc1_1_n_mm2": 750.0, "kienzle_mc": 0.23, "radial_to_tangential_ratio": 0.35,
           "edge_force_n_per_mm": 5.0})
}

fn declare_forces(hub: &Hub, ctx: &Context, id: &str, spec: Value) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::DeclareMaterialForces {
            forces: harness_core::MaterialForcesId::parse(id).unwrap(),
            spec: serde_json::from_value(spec).unwrap(),
        }),
    )
}

fn forces_form(hub: &Hub, ctx: &Context) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::MaterialForm {
            draft: harness_core::job::forces::ForcesDraft::empty(),
        }),
    )
}

#[test]
fn material_force_data_is_declared_in_the_shop_read_and_replayed_and_its_form_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    let shop = staff("shop");
    ok(declare_stock(&hub, &shop, "bar-6061", stock_spec()));
    let before = seq(&hub, "shop");
    // The form needs no engine, is staff only and writes nothing.
    let no_engine = Hub::with_clock(dir.path(), Box::new(FixedClock)).with_shop(tenant("shop"));
    let form = ok(forces_form(&no_engine, &shop));
    assert_eq!(form.metadata["ready"], false);
    assert_eq!(
        form.metadata["words"]["title"],
        "Declare material force data"
    );
    let customer_in_shop = Context {
        role: Role::Customer,
        ..staff("shop")
    };
    refused(
        &forces_form(&hub, &customer_in_shop),
        "Machining jobs are staff-only.",
    );
    assert_eq!(seq(&hub, "shop"), before);

    let declared = ok(declare_forces(&hub, &shop, "al6061-maker", forces_spec()));
    assert_eq!(
        declared.summary,
        "Declared material force data al6061-maker: 6061-T6: kc1.1 750 N/mm², mc 0.23, radial ratio 0.35, edge force 5 N/mm."
    );
    let records = ok(hub.execute(&shop, Command::Job(JobCommand::ShopRecords)));
    let forces = records.metadata["material_forces"].as_array().unwrap();
    assert_eq!(forces.len(), 1);
    assert_eq!(forces[0]["forces"], "al6061-maker");
    assert_eq!(forces[0]["material"], "6061-T6");
    assert_eq!(
        records.metadata["no_forces_text"],
        harness_core::job::forces::NO_FORCES_TEXT
    );
    let replayed =
        TenantState::replay(&FsEventLog::new(dir.path()).read(&tenant("shop")).unwrap()).unwrap();
    assert_eq!(replayed.jobs.material_forces.len(), 1);
}

#[test]
fn each_refusal_of_job_declare_material_forces_comes_from_its_own_rule_and_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    let shop = staff("shop");
    ok(declare_stock(&hub, &shop, "bar-6061", stock_spec()));
    ok(declare_forces(&hub, &shop, "al6061-maker", forces_spec()));
    let before = seq(&hub, "shop");
    let before_acme = seq(&hub, "acme");
    let with = |key: &str, value: Value| {
        let mut spec = forces_spec();
        spec[key] = value;
        spec
    };
    refused(
        &declare_forces(&hub, &staff("acme"), "f-2", forces_spec()),
        "Material force data is declared in the shop tenant, shop, not in acme.",
    );
    let no_shop =
        Hub::with_clock(dir.path(), Box::new(FixedClock)).with_cam(Box::new(StandIn::default()));
    refused(
        &declare_forces(&no_shop, &shop, "f-2", forces_spec()),
        "Material force data is declared in the shop tenant, and no shop is set.",
    );
    let customer_in_shop = Context {
        role: Role::Customer,
        ..staff("shop")
    };
    refused(
        &declare_forces(&hub, &customer_in_shop, "f-2", forces_spec()),
        "Machining jobs are staff-only.",
    );
    for (id, spec, needle) in [
        (
            "al6061-maker",
            forces_spec(),
            "force data al6061-maker is already declared; changed force data needs a new id",
        ),
        (
            "f-2",
            with("kienzle_mc", json!(1.0)),
            "mc reads 1; it must be from 0 to less than 1.",
        ),
        (
            "f-2",
            with("kc1_1_n_mm2", json!(0.0)),
            "kc1.1 must be more than 0.",
        ),
        (
            "f-2",
            with("radial_to_tangential_ratio", json!(-0.1)),
            "The radial ratio cannot be below 0.",
        ),
        (
            "f-2",
            with("edge_force_n_per_mm", json!(-1.0)),
            "The edge force cannot be below 0.",
        ),
        (
            "f-2",
            with("reference", json!(" ")),
            "Say where the numbers come from.",
        ),
        (
            "f-2",
            with("material", json!("7075-T6")),
            "No stock record of the shop is 7075-T6.",
        ),
        (
            "f-2",
            with("kc1_1_n_mm2", json!(20000.0)),
            "kc1.1 must be at most 10000 N/mm².",
        ),
        (
            "f-2",
            with("radial_to_tangential_ratio", json!(11.0)),
            "The radial ratio must be at most 10.",
        ),
        (
            "f-2",
            with("edge_force_n_per_mm", json!(1001.0)),
            "The edge force must be at most 1000 N/mm.",
        ),
    ] {
        refused(&declare_forces(&hub, &shop, id, spec), needle);
    }
    assert_eq!(seq(&hub, "shop"), before);
    assert_eq!(seq(&hub, "acme"), before_acme);
    // Another id with the same values is allowed: force data is never edited.
    ok(declare_forces(&hub, &shop, "al6061-again", forces_spec()));
}

#[test]
fn a_hand_written_force_data_record_is_refused_on_replay_by_each_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision) = ready(dir.path());
    let shop = staff("shop");
    ok(declare_stock(&hub, &shop, "bar-6061", stock_spec()));
    ok(declare_forces(&hub, &shop, "al6061-maker", forces_spec()));
    let record = |id: &str, spec: Value, digest: Option<Digest>| {
        let spec: harness_core::job::forces::MaterialForcesSpec =
            serde_json::from_value(spec).unwrap();
        JobEvent::MaterialForcesDeclared {
            forces: harness_core::MaterialForcesId::parse(id).unwrap(),
            digest: digest.unwrap_or_else(|| canonical::digest(&spec).unwrap()),
            spec,
        }
    };
    let with = |key: &str, value: Value| {
        let mut spec = forces_spec();
        spec[key] = value;
        spec
    };
    assert_eq!(
        shop_replay_check(&hub, &record("f-2", forces_spec(), None)),
        "accepted"
    );
    // The hub's ranges are not replay's: an old record past one still replays.
    assert_eq!(
        shop_replay_check(
            &hub,
            &record("f-2", with("kc1_1_n_mm2", json!(20000.0)), None)
        ),
        "accepted"
    );
    for (event, needle) in [
        (
            record("f-2", forces_spec(), Some(d("other"))),
            "its digest is not the hash of its specification",
        ),
        (
            record("al6061-maker", forces_spec(), None),
            "force data al6061-maker is already declared",
        ),
        (
            record("f-2", with("kienzle_mc", json!(1.0)), None),
            "mc reads 1; it must be from 0 to less than 1.",
        ),
        (
            record("f-2", with("kc1_1_n_mm2", json!(-5.0)), None),
            "kc1.1 must be more than 0.",
        ),
        (
            record("f-2", with("material", json!("7075-T6")), None),
            "No stock record of the shop is 7075-T6.",
        ),
    ] {
        let message = shop_replay_check(&hub, &event);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
}

/// An order with full traceability is dispatched only with the released result
/// of a job for its own part: the copy the shop made of it, requirements and
/// all, and not another part's.
#[test]
fn an_order_is_dispatched_with_the_released_result_of_its_own_part_only() {
    use harness_core::order::{EvidenceLevel, OrderCommand, OrderStatus};

    let dir = tempfile::tempdir().unwrap();
    let engine = StandIn::default();
    let hub = hub_with(dir.path(), &engine).with_geometry(Box::new(CUBE));
    shop_floor(&hub);
    let get = |result: &ToolResult, key: &str| {
        Digest::parse(result.metadata[key].as_str().unwrap()).unwrap()
    };
    let order = |tenant: &str, command| hub.execute(&staff(tenant), Command::Order(command));
    let advance = |id: &Digest, status, release: Option<&Digest>, file: Option<&Digest>| {
        order(
            "acme",
            OrderCommand::Advance {
                order: id.clone(),
                status,
                note: None,
                job: None,
                release_result: release.cloned(),
                carrier: None,
                tracking_number: None,
                evidence_artifacts: file.cloned().into_iter().collect(),
                action_required: None,
                without_evidence: None,
            },
        )
    };
    ok(hub.execute(
        &staff("shop"),
        Command::DeclarePriceBook {
            content: serde_json::from_value(json!({
                "materials": {"6061-T6": {"density_kg_m3": 2700.0, "price_per_kg_cents": 1000,
                                          "removal_rate_mm3_min": 1000.0}},
                "machine_rate_cents_per_hour": {"mill-1": 6000}, "setup_cents": 2500,
                "per_hole_minutes": 1.0, "stock_allowance_mm_per_side": 1.0,
                "gst_basis_points": 1500, "validity_days": 14
            }))
            .unwrap(),
        },
    ));
    ok(hub.execute(
        &staff("shop"),
        Command::Product(ProductCommand::Sourcing(SourcingCommand::DeclarePolicy {
            content: serde_json::from_value(json!({
                "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"]
            }))
            .unwrap(),
        })),
    ));
    shop_records(&hub, stock_spec());

    // Two parts are ordered; the bracket has a thread the shop must take on.
    let revisions = ["bracket", "lid"].map(|part| workspace(&hub, part));
    requires(&hub, json!({"kind": "thread", "designation": "M6"}));
    let orders = revisions.each_ref().map(|revision| {
        inspect(&hub, revision);
        for command in [
            Command::CheckRequirements {
                revision: revision.clone(),
            },
            Command::CheckDfm {
                revision: revision.clone(),
            },
        ] {
            ok(hub.execute(&staff("acme"), command));
        }
        let quote = ok(hub.execute(
            &staff("acme"),
            Command::RequestQuote {
                revision: revision.clone(),
                quantity: None,
                service_tier: None,
            },
        ));
        let intent = ok(order(
            "acme",
            OrderCommand::RecordIntent {
                quote: get(&quote, "quote"),
                idempotency_key: format!("order-{}", revision.short()),
                delivery: serde_json::from_value(
                    json!({"recipient": "Receiving", "destination": "Auckland"}),
                )
                .unwrap(),
                evidence_level: EvidenceLevel::FullTraceability,
                repeat: false,
            },
        ));
        let id = get(&intent, "order");
        ok(order("acme", OrderCommand::Confirm { order: id.clone() }));
        ok(advance(&id, OrderStatus::InProduction, None, None));
        id
    });

    // The bracket's job is made, run and released in the shop, on the shop's copy.
    let draft = ok(order(
        "shop",
        OrderCommand::JobDraft {
            order: orders[0].clone(),
            customer: None,
        },
    ));
    let values = &draft.metadata["draft"]["values"];
    let made = Digest::parse(values["revision"].as_str().unwrap()).unwrap();
    let state = hub.state(&tenant("shop")).unwrap();
    let part = PartId::parse(values["part"].as_str().unwrap()).unwrap();
    let carried = state.requirements_of(&part).next().unwrap().0.clone();
    for command in [
        Command::InspectGeometry {
            revision: made.clone(),
            role: "geometry".into(),
            cross_check: None,
        },
        Command::ConfirmRequirement {
            requirement: carried,
            feature: None,
        },
        Command::CheckRequirements {
            revision: made.clone(),
        },
    ] {
        ok(hub.execute(&staff("shop"), command));
    }
    let run_job = |command| hub.execute(&staff("shop"), Command::Job(command));
    let mut manifest = manifest(&made);
    manifest["tenant"] = json!("shop");
    ok(run_job(JobCommand::Import {
        bytes: serde_json::to_vec(&wrap(manifest, one_tool())).unwrap(),
    }));
    let result = result_id(&ok(run_job(JobCommand::Run {
        job: job_id("bracket-op1"),
        version: None,
    })));
    let file = |tenant: &str, text: &str| {
        ok(hub.execute(
            &staff(tenant),
            Command::AddArtifact {
                bytes: text.as_bytes().to_vec(),
                media_type: "text/plain".into(),
                name: Some("inspection.txt".into()),
            },
        ))
        .artifacts[0]
            .clone()
    };
    old_steps(&hub, &staff("shop"), &result, |step| {
        file("shop", &format!("step {step}"))
    });
    ok(approve(&hub, &staff("shop"), &result));
    let report = file("acme", "bore 20.004 mm");
    let dispatch = |id: &Digest| advance(id, OrderStatus::Dispatched, Some(&result), Some(&report));
    // Finished and approved is not released.
    refused(
        &dispatch(&orders[0]),
        "is not a released result, in the shop, of a job for the part",
    );
    ok(run_job(JobCommand::Export {
        result: result.clone(),
    }));
    refused(
        &dispatch(&orders[1]),
        "is not a released result, in the shop, of a job for the part",
    );
    ok(dispatch(&orders[0]));
    let seen = ok(order(
        "acme",
        OrderCommand::Get {
            order: orders[0].clone(),
        },
    ));
    assert_eq!(
        seen.findings,
        [
            format!("Evidence sent: inspection.txt ({report}, at dispatched). Read a file with artifact.get."),
            format!("Made with released job result {result}."),
        ]
    );
    for name in ["acme", "shop"] {
        hub.verify(&tenant(name)).unwrap();
    }
}

// The program for one qualification step (decision 0008).

fn save_step(hub: &Hub, ctx: &Context, id: &Digest, step: u8) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::QualificationExport {
            result: id.clone(),
            step,
        }),
    )
}

/// Everything in place but the machine, whose step 1 is recorded.
fn new_machine(dir: &Path) -> (Hub, StandIn, Digest) {
    let (hub, engine, revision) = gate_ready(dir);
    shop_records(&hub, stock_spec());
    ok(import(&hub, &wrap(manifest(&revision), one_tool())));
    let id = result_id(&ok(run(&hub)));
    ok(approve(&hub, &staff("acme"), &id));
    let evidence = stored(&hub, "decoder agreement report");
    ok(qualify(&hub, &staff("acme"), &id, 1, &evidence));
    (hub, engine, id)
}

#[test]
fn a_program_for_a_step_is_saved_only_by_a_named_person_when_all_but_the_machine_passes() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, engine, id) = new_machine(dir.path());
    let mario = staff("acme");
    let before = holdings(&hub);
    refused(
        &save_step(&hub, &as_actor("bob", "acme"), &id, 2),
        "bob is not a declared approver in this tenant's sourcing policy, so cannot save a program for a qualification step",
    );
    refused(
        &save_step(&hub, &customer(), &id, 2),
        "Machining jobs are staff-only.",
    );
    for step in [0, 1, 4, 5] {
        refused(&save_step(&hub, &mario, &id, step), "runs no program");
    }
    refused(&save_step(&hub, &mario, &id, 3), "record step 2 first");
    // A program that is not the approved one is never given.
    engine.0.lock().unwrap().repost = Some("SECRET other program\n".into());
    let changed = save_step(&hub, &mario, &id, 2);
    refused(&changed, "leaving the machine's qualification aside");
    assert!(
        changed
            .findings
            .iter()
            .any(|line| line.starts_with("Program unchanged")),
        "{changed:#?}"
    );
    assert!(!serde_json::to_string(&changed).unwrap().contains("SECRET"));
    engine.0.lock().unwrap().repost = None;
    assert_eq!(holdings(&hub), before, "a refusal stores nothing");

    let saved = ok(save_step(&hub, &mario, &id, 2));
    assert_eq!(saved.metadata["released"], false);
    let live = hub.state(&tenant("acme")).unwrap();
    assert!(live.jobs.releases.is_empty());
    let export = &live.jobs.qualification_exports[0];
    assert_eq!((export.step, export.by.as_str()), (2, "mario"));
    // It may be saved again while the step is still to be done.
    ok(save_step(&hub, &mario, &id, 2));
    ok(qualify(
        &hub,
        &mario,
        &id,
        2,
        &stored(&hub, "dry run witnessed"),
    ));
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(
        live.jobs.qualifications[1].export.as_ref(),
        Some(&live.jobs.qualification_exports[1].file)
    );
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
}

#[test]
fn a_hand_written_program_for_a_step_is_refused_on_replay_or_found_by_verify() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, id) = new_machine(dir.path());
    ok(save_step(&hub, &staff("acme"), &id, 2));
    let state = hub.state(&tenant("acme")).unwrap();
    let honest = state.jobs.qualification_exports[0].clone();
    let record = |change: &dyn Fn(&mut harness_core::job::QualificationExport)| {
        let mut e = honest.clone();
        change(&mut e);
        JobEvent::JobQualificationExported {
            result: e.result,
            key: e.key,
            step: e.step,
            program: e.program,
            file: e.file,
            sheet: e.sheet,
            shop: e.shop,
            engine: e.engine,
        }
    };
    assert_eq!(replay_check(&hub, &record(&|_| {})), "accepted");
    for (forged, needle) in [
        (record(&|e| e.step = 4), "runs no program"),
        (record(&|e| e.step = 3), "before step 2"),
        (record(&|e| e.key.machine = "mill-9".into()), "is on mill-1"),
        (
            record(&|e| e.program = d("other")),
            "is not the program of result",
        ),
        (record(&|e| e.file = d("not stored")), "artifact"),
        (record(&|e| e.file = e.program.clone()), "must differ"),
        (record(&|e| e.sheet = d("not stored")), "artifact"),
    ] {
        let message = replay_check(&hub, &forged);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
    // A step that names a file nobody saved for it.
    let step = JobEvent::JobQualificationRecorded {
        result: id.clone(),
        key: honest.key.clone(),
        step: 2,
        evidence: honest.sheet.clone(),
        note: None,
        export: Some(honest.sheet.clone()),
    };
    assert!(replay_check(&hub, &step).contains("is not a program saved for step 2"));
    // A stored file that is not the marked program passes replay, which reads
    // no files, and verify finds it.
    let other = stored(&hub, "(QUALIFICATION STEP 2 ONLY: DRY RUN)\nG01 X999\n");
    FsEventLog::new(dir.path())
        .append(
            &tenant("acme"),
            &staff("acme").actor,
            1_797_000_000_000,
            EventKind::Job {
                record: record(&|e| e.file = other.clone()),
            },
        )
        .unwrap();
    let error = hub.verify(&tenant("acme")).unwrap_err().to_string();
    assert!(
        error.contains("does not hold the marks of its step"),
        "{error}"
    );
}

// Taking an approval back (decision 0008, second question).

fn withdraw(hub: &Hub, ctx: &Context, id: &Digest, reason: &str) -> ToolResult {
    hub.execute(
        ctx,
        Command::Job(JobCommand::WithdrawApproval {
            result: id.clone(),
            reason: reason.into(),
        }),
    )
}

#[test]
fn an_approval_taken_back_closes_the_gate_until_someone_approves_again() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    let (mario, bob) = (staff("acme"), as_actor("bob", "acme"));
    policy(&hub, &["mario", "bob"]);
    ok(approve(&hub, &bob, &id));
    let before = holdings(&hub);
    refused(
        &withdraw(&hub, &as_actor("sam", "acme"), &id, "why"),
        "sam is not a declared approver in this tenant's sourcing policy, so cannot take back an approval",
    );
    refused(&withdraw(&hub, &customer(), &id, "why"), "staff-only");
    refused(
        &withdraw(&hub, &mario, &id, " "),
        "withdrawal reason is not valid: it is empty",
    );
    refused(
        &withdraw(&hub, &mario, &id, &"x".repeat(1025)),
        "withdrawal reason is not valid: exceeds maximum length",
    );
    assert_eq!(holdings(&hub), before);
    assert_eq!(
        allowed(&gate(&hub, &id), "withdraw_approval")["allowed"],
        true
    );

    // One person takes back every approval, whoever gave it.
    let taken = ok(withdraw(&hub, &bob, &id, "The vise is cracked."));
    assert_eq!(taken.metadata["given_by"], json!(["bob", "mario"]));
    assert!(taken.findings.is_empty(), "nothing had left the hub");
    let read = gate(&hub, &id);
    assert_eq!(failed_conditions(&read), [8]);
    let text = condition(&read, 8)["failures"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("bob took it back at 2026-12-11T14:40:00.000Z: The vise is cracked"),
        "{text}"
    );
    for found in read.metadata["approvals"].as_array().unwrap() {
        assert_eq!(found["counts"], false);
        assert_eq!(found["withdrawn"]["by"], "bob");
    }
    let offered = allowed(&read, "withdraw_approval");
    assert_eq!(
        (&offered["allowed"], &offered["done"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(allowed(&read, "approve")["allowed"], true);
    export_refused(&hub, &id, "The vise is cracked");
    let once = seq(&hub, "acme");
    refused(
        &withdraw(&hub, &mario, &id, "again"),
        "has no approval to take back",
    );
    assert_eq!(seq(&hub, "acme"), once);

    // The same person may approve again, and the program then leaves.
    ok(approve(&hub, &mario, &id));
    assert_eq!(gate(&hub, &id).metadata["passed"], true);
    ok(export(&hub, &id));
    let live = hub.state(&tenant("acme")).unwrap();
    assert!(
        live.jobs.releases[0].withdrawn.is_none(),
        "taken back before, not after"
    );
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);
    assert_eq!(Hub::open(dir.path()).state(&tenant("acme")).unwrap(), live);
}

#[test]
fn taking_an_approval_back_after_a_release_warns_and_leaves_the_release_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    let mario = staff("acme");
    let released = ok(export(&hub, &id));
    let taken = ok(withdraw(&hub, &mario, &id, "Wrong stock"));
    assert!(
        taken.findings[0]
            .contains("does not stop those files: released at 2026-12-11T14:40:00.000Z by mario"),
        "{taken:#?}"
    );
    let warning = "The approval behind this release no longer stands: mario took it back at 2026-12-11T14:40:00.000Z: Wrong stock. Do not run its program.";
    let read = gate(&hub, &id);
    assert_eq!(read.metadata["released"], true);
    assert_eq!(
        read.metadata["releases"][0]["approval_withdrawn_text"],
        warning
    );
    assert!(read.metadata["state_text"]
        .as_str()
        .unwrap()
        .ends_with(warning));
    let sheet = ok(job(&hub, JobCommand::SetupSheet { result: id.clone() }));
    assert_eq!(sheet.findings[0], warning);
    // The stored sheet and release are what they were, and still verify.
    assert_eq!(sheet.metadata["sheet_digest"], released.metadata["sheet"]);
    let live = hub.state(&tenant("acme")).unwrap();
    assert_eq!(hub.verify(&tenant("acme")).unwrap(), live);
    // A new approval and export stand on their own; the old line stays.
    ok(approve(&hub, &mario, &id));
    ok(export(&hub, &id));
    let read = gate(&hub, &id);
    assert_eq!(
        read.metadata["releases"][0]["approval_withdrawn_text"],
        warning
    );
    assert_eq!(
        read.metadata["releases"][1]["approval_withdrawn_text"],
        Value::Null
    );
    let sheet = ok(job(&hub, JobCommand::SetupSheet { result: id.clone() }));
    assert!(sheet.findings.is_empty(), "{sheet:#?}");
    hub.verify(&tenant("acme")).unwrap();
}

#[test]
fn a_dry_run_program_is_not_to_be_run_once_its_approval_is_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, id) = new_machine(dir.path());
    let mario = staff("acme");
    ok(save_step(&hub, &mario, &id, 2));
    let line = |hub: &Hub| {
        let read = ok(job(hub, JobCommand::SetupSheet { result: id.clone() }));
        read.metadata["sheet"]["release_text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(line(&hub).starts_with("Qualification step 2 only"));
    let taken = ok(withdraw(&hub, &mario, &id, "Wrong fixture"));
    assert!(taken.findings[0].contains("saved for qualification step 2 at"));
    assert_eq!(line(&hub), "Not released: do not run");
    refused(
        &save_step(&hub, &mario, &id, 2),
        "leaving the machine's qualification aside",
    );
}

#[test]
fn a_hand_written_withdrawal_and_an_approval_that_had_not_seen_it_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _engine, _revision, id) = passing(dir.path());
    let mario = staff("acme");
    let state = hub.state(&tenant("acme")).unwrap();
    let content = state.jobs.results[&id].content.clone();
    let program = content.digests.program.clone().unwrap();
    let record =
        |manifest: &Digest, program: &Digest, reason: &str| JobEvent::JobApprovalWithdrawn {
            result: id.clone(),
            manifest: manifest.clone(),
            program: program.clone(),
            reason: reason.into(),
        };
    assert_eq!(
        replay_check(&hub, &record(&content.manifest, &program, "ok")),
        "accepted"
    );
    for (forged, needle) in [
        (
            record(&d("other"), &program, "why"),
            "is not the manifest of result",
        ),
        (
            record(&content.manifest, &d("other"), "why"),
            "is not the program of result",
        ),
        (record(&content.manifest, &program, ""), "it is empty"),
    ] {
        let message = replay_check(&hub, &forged);
        assert!(message.contains(needle), "{needle:?}: {message}");
    }
    // What mario's approval rested on before the withdrawal is not what it
    // would rest on after: one signed meanwhile does not undo it unseen.
    let before = ApprovalBasis::of(&state, &content).unwrap();
    ok(withdraw(&hub, &mario, &id, "Wrong stock"));
    assert!(
        replay_check(&hub, &record(&content.manifest, &program, "ok"))
            .contains("no approval to take back")
    );
    FsEventLog::new(dir.path())
        .append(
            &tenant("acme"),
            &mario.actor,
            1_797_000_000_000,
            EventKind::Job {
                record: JobEvent::JobApproved {
                    result: id.clone(),
                    manifest: content.manifest.clone(),
                    program,
                    basis: Some(Box::new(before)),
                },
            },
        )
        .unwrap();
    let error = Hub::open(dir.path())
        .state(&tenant("acme"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("rests on other records"), "{error}");
}
