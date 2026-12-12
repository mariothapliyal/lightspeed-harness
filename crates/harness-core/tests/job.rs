//! Machining jobs on the hub (docs/21-jobs-and-setup-sheets.md, step A1):
//! import, the pipeline run, recheck and the reads, with a stand-in engine so
//! each rule can be driven exactly. The real engine is proved in
//! `harness-cam/tests/engine.rs` and end to end through `lsh`.

#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use harness_core::canonical;
use harness_core::event::{EventKind, FsEventLog};
use harness_core::hub::Clock;
use harness_core::job::reports::{self, Outputs};
use harness_core::job::{
    CamEngine, EngineRun, JobCommand, JobEnv, JobEvent, LibraryTool, LibraryToolRef,
    ManifestSummary, OperationRef, Stage, Stopped, ToolCheck, TypedTool, WorkEstimate,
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
            linear_axes: Vec::new(),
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
            material: Some("6061-T6".into()),
            verification_subdivisions: 4,
            display: json!({"header": [{"label": "Material", "value": "6061-T6"}]}),
        })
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
        Ok(serde_json::to_vec(
            &json!({"manifest": manifest, "library": tools}),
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
        let derived = reports::derive(
            &m,
            run.program_digest.as_ref(),
            &Outputs {
                plan: run.plan.as_deref(),
                stage5: run.stage5.as_deref(),
                agreement: run.agreement.as_deref(),
                stage8: run.stage8.as_deref(),
            },
        )?;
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

fn hub_with(root: &Path, engine: &StandIn) -> Hub {
    Hub::with_clock(root, Box::new(FixedClock))
        .with_shop(tenant("shop"))
        .with_cam(Box::new(engine.clone()))
}

fn ok(result: ToolResult) -> ToolResult {
    assert!(result.ok, "{result:#?}");
    result
}

fn refused(result: &ToolResult, needle: &str) {
    assert!(!result.ok, "accepted: {result:#?}");
    assert!(
        result.summary.contains(needle),
        "{:?} does not mention {needle:?}",
        result.summary
    );
    assert!(result.recovery_hint.is_some());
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
           "typed_tools": [], "outcome": "clean", "moves": 10})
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
    // which the hub does not hold yet.
    assert_eq!(page["stock"]["cutting_material"], "6061-T6");
    assert_eq!(page["stock"]["record"], Value::Null);
    assert!(page["stock"]["record_text"]
        .as_str()
        .unwrap()
        .contains("no stock records yet"));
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

    // Measured again: the run-time values stay, the values now differ, and
    // the sheet says the tool changed since the run.
    ok(measure(&hub, 70.02));
    let after = ok(sheet(&hub, &id));
    let tool = &after.metadata["sheet"]["tools"][0];
    assert_eq!(tool["at_run"]["measured_gauge_length"]["value"], 70.0);
    assert_eq!(tool["now"]["measured_gauge_length"]["value"], 70.02);
    assert_eq!(tool["now"]["measured_text"], "70.02 mm (measurement 2)");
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
    let env = JobEnv {
        revisions: &state.revisions,
        artifacts: &state.artifacts,
    };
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
