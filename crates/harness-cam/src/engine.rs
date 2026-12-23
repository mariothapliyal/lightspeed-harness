//! The CAM engine the hub calls in process ([`harness_core::job::CamEngine`]).
//!
//! It runs the stages one at a time, stops at the first that fails, and
//! hands back each stored report as JSON bytes. It never hands back the
//! program text: there is no program before release. Its findings and facts
//! are read from the stage outputs directly, so the hub's own reading of the
//! stored reports is a second, independent one.

use harness_core::canonical;
use harness_core::error::{Error, Result};
use harness_core::job::reads::quantity;
use harness_core::job::{
    AxisSpan, CamEngine, EngineRun, FindingRow, GateInput, GateOutcome, LibraryTool,
    ManifestSummary, OperationRef, ProfileIdentity, Program, Released, Stage, StockSize, Stopped,
    TypedTool, WorkEstimate, WORK_CAP,
};
use harness_core::research::Number;
use harness_cutting::MaterialToolSection;
use serde_json::{json, Value};

use crate::engine_revision::ENGINE_REVISION;
use crate::manifest::{
    CompiledManifest, JobManifest, StockBlankShape, Strategy3Axis, ToolDeclaration,
};
use crate::plan::{move_bound, plan_job, plan_toolpaths, PlannedJob};
use crate::verify::CamFinding;
use crate::{
    compare_decoded_to_plan, decode_program, export_release, post_program, DecodeAgreementReport,
    ReleaseRequest, ReverificationReport, VerificationBundle,
};

/// The most cells the stock grid code accepts (`harness-kinematics`).
const MAX_GRID_CELLS: u64 = 1 << 22;

/// The engine `lsh` gives the hub.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalCamEngine;

fn invalid(what: &'static str, error: impl std::fmt::Display) -> Error {
    Error::invalid(what, error.to_string())
}

fn parse(bytes: &[u8]) -> Result<JobManifest> {
    serde_json::from_slice(bytes).map_err(|error| invalid("job manifest", error))
}

/// Compiles a stored resolved manifest, requires its canonical bytes to be
/// the stored ones, and reads its stored plan.
fn compiled_with_plan(resolved: &[u8], plan: &[u8]) -> Result<(CompiledManifest, PlannedJob)> {
    let compiled = parse(resolved)?
        .compile()
        .map_err(|error| invalid("stored manifest", error))?;
    if compiled.canonical_bytes() != resolved {
        return Err(Error::invalid(
            "stored manifest",
            "it is not in canonical form, so its digest would not name it",
        ));
    }
    let plan: PlannedJob =
        serde_json::from_slice(plan).map_err(|error| invalid("stored plan", error))?;
    Ok((compiled, plan))
}

fn report<T: serde::de::DeserializeOwned>(what: &'static str, bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|error| invalid(what, error))
}

fn stock_size(shape: &StockBlankShape) -> StockSize {
    match shape {
        StockBlankShape::Box { outer, .. } => {
            let [min, max] = outer;
            StockSize::Box {
                size_mm: [max.0 - min.0, max.1 - min.1, max.2 - min.2],
            }
        }
        StockBlankShape::RoundBar { outer, .. } => StockSize::RoundBar {
            diameter_mm: 2.0 * outer.radius_mm,
            length_mm: outer.max_axial_mm - outer.min_axial_mm,
        },
    }
}

fn word<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(text)) => text,
        _ => String::new(),
    }
}

fn mm(value: f64) -> Value {
    quantity(value, "mm")
}

fn strategy_word(strategy: &Strategy3Axis) -> &'static str {
    match strategy {
        Strategy3Axis::Face { .. } => "Face",
        Strategy3Axis::PocketRect { .. } => "Rectangular pocket",
        Strategy3Axis::ContourRect { .. } => "Rectangular contour",
        Strategy3Axis::Drill { .. } => "Drill",
    }
}

fn display(manifest: &JobManifest) -> Value {
    let limits = &manifest.spindle_limits;
    let header = json!([
        {"label": "Machine profile", "value": format!("{} version {}", manifest.machine_profile_id, manifest.machine_profile_version)},
        {"label": "Controller", "value": format!("{} (post {})", manifest.dialect.dialect_id, manifest.dialect.post_version)},
        {"label": "Work offset", "value": manifest.dialect.work_coordinate_code},
        {"label": "Material", "value": manifest.material_cutting.as_ref().map_or("Not declared, so cutting forces are not checked", |m| m.name.as_str())},
        {"label": "Spindle", "value": format!("{} to {} rpm, {} kW, {} N·m", limits.min_rpm, limits.max_rpm, limits.max_power_kw, limits.max_torque_nm)},
        {"label": "Verification subdivisions", "value": manifest.verification_subdivisions},
    ]);
    let stock = &manifest.stock;
    let shape = match &stock.shape {
        StockBlankShape::Box { outer, .. } => {
            let [min, max] = outer;
            json!({"kind": "box", "text": format!(
                "Box {} by {} by {} mm",
                max.0 - min.0, max.1 - min.1, max.2 - min.2
            )})
        }
        StockBlankShape::RoundBar { .. } => json!({"kind": "round_bar", "text": "Round bar"}),
    };
    let stock = json!({
        "record_id": stock.record_id,
        "shape": shape,
        "divisions": stock.divisions,
        "cells": stock.divisions.iter().map(|&n| u64::from(n)).product::<u64>(),
        "refinement": stock.refinement.map(|r| json!({"band": mm(r.band_mm), "max_cell": mm(r.max_cell_mm)})),
    });
    let fixtures: Vec<Value> = manifest
        .fixtures
        .iter()
        .map(|fixture| {
            json!({
                "record_id": fixture.record_id,
                "frame": word(&fixture.frame),
                "min_mm": [fixture.min_mm.0, fixture.min_mm.1, fixture.min_mm.2],
                "max_mm": [fixture.max_mm.0, fixture.max_mm.1, fixture.max_mm.2],
                "allow_stock_contact": fixture.allow_stock_contact,
            })
        })
        .collect();
    let tools: Vec<Value> = manifest
        .tools
        .iter()
        .map(|tool| {
            json!({
                "record_id": tool.record_id,
                "source": "typed",
                "station": tool.tool_number,
                "diameter": mm(tool.nominal_diameter_mm),
                "flutes": tool.flutes,
                "gauge_length": mm(tool.gauge_length_mm),
                "cutting_length": mm(tool.cutter.cutting_length_mm),
                "structural_sections": tool.structural_sections.len(),
            })
        })
        .collect();
    let operations: Vec<Value> = manifest
        .operations
        .iter()
        .map(|op| {
            json!({
                "id": op.id,
                "tool_record_id": op.tool_record_id,
                "strategy": serde_json::to_value(&op.strategy).ok().and_then(|v| v.get("kind").cloned()),
                "strategy_text": strategy_word(&op.strategy),
                "max_deflection": op.cutting.max_deflection_mm.map(mm),
            })
        })
        .collect();
    json!({
        "header": header,
        "stock": stock,
        "fixtures": fixtures,
        "tools": tools,
        "operations": operations,
    })
}

fn section(section: &harness_core::job::StructuralSection) -> MaterialToolSection {
    MaterialToolSection {
        length_mm: section.length_mm.get(),
        diameter_mm: section.diameter_mm.get(),
        youngs_modulus_gpa: section.youngs_modulus_gpa.get(),
        poissons_ratio: section.poissons_ratio.get(),
    }
}

/// An upper bound on the stock grid cells, from the declaration alone.
fn cell_bound(manifest: &JobManifest) -> u64 {
    let stock = &manifest.stock;
    let divisions = stock.divisions.map(u64::from);
    let per_axis: [u64; 3] = match (&stock.shape, stock.refinement) {
        (StockBlankShape::Box { outer, .. }, Some(refinement)) if refinement.max_cell_mm > 0.0 => {
            let [min, max] = outer;
            let extent = [max.0 - min.0, max.1 - min.1, max.2 - min.2];
            std::array::from_fn(|i| {
                let band = (8.0 * refinement.band_mm).min(extent[i]).max(0.0);
                let fine = (2.0 * band / refinement.max_cell_mm).ceil();
                // Saturating: a silly declaration gives the largest bound, which is refused.
                // `as` saturates a finite float at u64::MAX, so the sum must saturate too.
                let fine = if fine.is_finite() {
                    fine as u64
                } else {
                    u64::MAX
                };
                (2 * (divisions[i] + 12)).saturating_add(fine)
            })
        }
        _ => divisions,
    };
    per_axis
        .iter()
        .fold(1u64, |cells, &n| cells.saturating_mul(n))
        .min(MAX_GRID_CELLS)
}

fn finding_row(finding: &CamFinding) -> FindingRow {
    FindingRow {
        id: finding.id.clone(),
        stage: word(&finding.stage),
        severity: word(&finding.severity),
        code: word(&finding.code),
        operation: finding.operation_id.clone(),
        move_index: finding.move_index.map(|index| index as u64),
    }
}

fn operations(compiled: &CompiledManifest, plan: &PlannedJob) -> Value {
    let limits = &compiled.manifest().spindle_limits;
    let rows: Vec<Value> = plan
        .operations
        .iter()
        .map(|op| {
            let time: f64 = op.moves.iter().map(|m| m.duration_s).sum();
            let summary = &op.cutting_summary;
            json!({
                "id": op.operation_id,
                "tool_record_id": op.tool_record_id,
                "tool_number": op.tool_number,
                "moves": op.moves.len(),
                "time": quantity(time, "s"),
                "spindle_speed": quantity(op.spindle_rpm, "rpm"),
                "max_feed": quantity(op.max_feed_mm_min, "mm/min"),
                "plunge_feed": quantity(op.max_plunge_feed_mm_min, "mm/min"),
                "axial_passes": summary.axial_passes,
                "stepdown": mm(summary.actual_stepdown_mm),
                "radial_engagement": summary.max_radial_engagement_mm.map(mm),
                "axial_engagement": summary.max_axial_engagement_mm.map(mm),
                "power_from": summary.power_cut.map(|cut| cut.to_string()),
                "deflection_from": summary.force_cut.map(|cut| cut.to_string()),
                "power": summary.cutting_power_kw.map(|kw| quantity(kw, "kW")),
                "power_limit": quantity(limits.max_power_kw, "kW"),
                "torque": summary.spindle_torque_nm.map(|nm| quantity(nm, "N·m")),
                "torque_limit": quantity(limits.max_torque_nm, "N·m"),
                "tip_deflection": summary.tip_deflection_mm.map(mm),
                "material_removal_rate": summary.metrics.as_ref().map(|m| quantity(m.material_removal_rate_cm3_min, "cm³/min")),
            })
        })
        .collect();
    json!(rows)
}

fn bytes<T: serde::Serialize>(value: &T) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(value)?)
}

fn stop(run: &mut EngineRun, stage: Stage, error: impl std::fmt::Display) {
    run.stopped = Some(Stopped {
        stage,
        error: error.to_string(),
    });
}

impl CamEngine for LocalCamEngine {
    fn revision(&self) -> u32 {
        ENGINE_REVISION
    }

    fn read(&self, manifest: &[u8]) -> Result<ManifestSummary> {
        let manifest = parse(manifest)?;
        let linear_axes = manifest
            .machine_profile
            .linear
            .iter()
            .map(|axis| AxisSpan {
                name: axis.name.clone(),
                span_mm: axis.travel_mm.max - axis.travel_mm.min,
            })
            .collect();
        Ok(ManifestSummary {
            tenant: manifest.tenant.clone(),
            job_id: manifest.job_id.clone(),
            revision: manifest.revision.clone(),
            machine_profile_id: manifest.machine_profile_id.clone(),
            machine_profile_version: manifest.machine_profile_version.clone(),
            linear_axes,
            dialect_id: manifest.dialect.dialect_id.clone(),
            post_version: manifest.dialect.post_version.clone(),
            work_coordinate_code: manifest.dialect.work_coordinate_code.clone(),
            stock_record_id: manifest.stock.record_id.clone(),
            divisions: manifest.stock.divisions,
            fixture_record_ids: manifest
                .fixtures
                .iter()
                .map(|fixture| fixture.record_id.clone())
                .collect(),
            typed_tools: manifest
                .tools
                .iter()
                .map(|tool| TypedTool {
                    record_id: tool.record_id.clone(),
                    tool_number: tool.tool_number,
                })
                .collect(),
            operations: manifest
                .operations
                .iter()
                .map(|op| OperationRef {
                    id: op.id.clone(),
                    tool_record_id: op.tool_record_id.clone(),
                })
                .collect(),
            material: manifest
                .material_cutting
                .as_ref()
                .map(|material| material.name.clone()),
            stock_size: Some(stock_size(&manifest.stock.shape)),
            verification_subdivisions: manifest.verification_subdivisions,
            display: display(&manifest),
        })
    }

    fn profile(&self, manifest: &[u8]) -> Result<ProfileIdentity> {
        let manifest = parse(manifest)?;
        Ok(ProfileIdentity {
            machine_profile_digest: manifest
                .machine_profile_digest()
                .map_err(|error| invalid("job manifest", error))?,
            controller_digest: manifest
                .dialect
                .settings_digest()
                .map_err(|error| invalid("job manifest", error))?,
            machine_profile_id: manifest.machine_profile_id,
            machine_profile_version: manifest.machine_profile_version,
            dialect_id: manifest.dialect.dialect_id,
            post_version: manifest.dialect.post_version,
        })
    }

    fn resolve(&self, manifest: &[u8], library: &[LibraryTool]) -> Result<Vec<u8>> {
        let mut manifest = parse(manifest)?;
        for tool in library {
            let mut declared =
                ToolDeclaration::from_library(&tool.record_id, tool.station, &tool.tool);
            declared.structural_sections = tool.structural_sections.iter().map(section).collect();
            declared.structural_sections_from = tool.structural_sections_from;
            manifest.tools.push(declared);
        }
        // Canonical bytes, so their plain hash is the compiled manifest digest.
        canonical::to_bytes(&manifest)
    }

    fn estimate(&self, resolved: &[u8]) -> Result<Option<WorkEstimate>> {
        let manifest = parse(resolved)?;
        let cells = cell_bound(&manifest);
        // Compile and plan only: the stock grid is bounded by the grid code itself.
        let Ok(compiled) = manifest.compile() else {
            return Ok(None);
        };
        // A plan's size follows its declared step sizes, which have no lower
        // limit. When an upper bound on the moves already puts the run over
        // the work cap, give that bound and do not plan: the hub refuses it.
        let bound = WorkEstimate {
            cells,
            // `as` saturates, and a saturated count is still over the cap.
            moves: move_bound(&compiled) as u64,
            subdivisions: manifest.verification_subdivisions,
            metal: 0,
        };
        if bound.work() > WORK_CAP {
            return Ok(Some(bound));
        }
        // The moves alone: the run finds the metal they meet, once.
        let Ok(paths) = plan_toolpaths(&compiled) else {
            return Ok(None);
        };
        let Ok(metal) = paths.metal_work() else {
            return Ok(None);
        };
        Ok(Some(WorkEstimate {
            moves: paths.move_count() as u64,
            metal,
            ..bound
        }))
    }

    fn run(&self, resolved: &[u8]) -> Result<EngineRun> {
        let mut run = EngineRun::default();
        let manifest = parse(resolved)?;
        let compiled = match manifest.compile() {
            Ok(compiled) => compiled,
            Err(error) => {
                stop(&mut run, Stage::Compile, error);
                return Ok(run);
            }
        };
        if compiled.canonical_bytes() != resolved {
            return Err(Error::invalid(
                "resolved manifest",
                "it is not in canonical form, so its digest would not name it",
            ));
        }
        let plan = match plan_job(&compiled) {
            Ok(plan) => plan,
            Err(error) => {
                stop(&mut run, Stage::Plan, error);
                return Ok(run);
            }
        };
        run.plan = Some(bytes(&plan)?);
        run.facts.cycle_time_s = Some(Number::new(plan.estimated_cycle_time_s)?);
        run.operations = operations(&compiled, &plan);
        let grids = match compiled.build_verification_grids() {
            Ok(grids) => grids,
            Err(error) => {
                stop(&mut run, Stage::Verify, error);
                return Ok(run);
            }
        };
        let stage5 = match crate::verify::verify_plan_with_grids(&compiled, &plan, Some(&grids)) {
            Ok(stage5) => stage5,
            Err(error) => {
                stop(&mut run, Stage::Verify, error);
                return Ok(run);
            }
        };
        run.stage5 = Some(bytes(&stage5)?);
        run.facts.stage5_completed = Some(stage5.simulation_completed);
        run.findings.extend(stage5.findings.iter().map(finding_row));
        let posted = match post_program(&compiled, &plan) {
            Ok(posted) => posted,
            Err(error) => {
                stop(&mut run, Stage::Post, error);
                return Ok(run);
            }
        };
        run.program_digest = Some(posted.program_digest.clone());
        let decoded = match decode_program(&compiled, &posted.text) {
            Ok(decoded) => decoded,
            Err(error) => {
                stop(&mut run, Stage::Decode, error);
                return Ok(run);
            }
        };
        let agreement = match compare_decoded_to_plan(&compiled, &plan, &decoded) {
            Ok(agreement) => agreement,
            Err(error) => {
                stop(&mut run, Stage::Compare, error);
                return Ok(run);
            }
        };
        run.agreement = Some(bytes(&agreement)?);
        run.facts.decode_matched = Some(agreement.matched);
        let stage8 = match crate::decode::reverify_decoded_with_grids(
            &compiled,
            &plan,
            &decoded,
            &stage5,
            Some(&grids),
        ) {
            Ok(stage8) => stage8,
            Err(error) => {
                stop(&mut run, Stage::Reverify, error);
                return Ok(run);
            }
        };
        run.stage8 = Some(bytes(&stage8)?);
        run.facts.stage8_completed = Some(stage8.simulation_completed);
        run.facts.reverify_agreed = Some(stage8.agreed_with_stage5);
        run.findings.extend(stage8.findings.iter().map(finding_row));
        Ok(run)
    }

    fn sheet(&self, resolved: &[u8], plan: &[u8]) -> Result<Value> {
        let manifest = parse(resolved)?;
        let plan: PlannedJob =
            serde_json::from_slice(plan).map_err(|error| invalid("stored plan", error))?;
        crate::sheet::sheet(resolved, &manifest, &plan)
    }

    fn post(&self, resolved: &[u8], plan: &[u8]) -> Result<Program> {
        let (compiled, plan) = compiled_with_plan(resolved, plan)?;
        let posted = post_program(&compiled, &plan).map_err(|error| invalid("program", error))?;
        Ok(Program::new(posted.text))
    }

    fn check_marked(&self, resolved: &[u8], plan: &[u8], text: &str) -> Result<()> {
        let (compiled, plan) = compiled_with_plan(resolved, plan)?;
        let decoded =
            decode_program(&compiled, text).map_err(|error| invalid("marked program", error))?;
        let agreement = compare_decoded_to_plan(&compiled, &plan, &decoded)
            .map_err(|error| invalid("marked program", error))?;
        if agreement.matched {
            Ok(())
        } else {
            Err(Error::invalid(
                "marked program",
                "its moves are not the stored plan's",
            ))
        }
    }

    fn release(&self, input: &GateInput<'_>) -> Result<GateOutcome> {
        let (compiled, plan) = compiled_with_plan(input.resolved, input.plan)?;
        let stage5: VerificationBundle = report("stored stage 5 report", input.stage5)?;
        let agreement: DecodeAgreementReport = report("stored agreement report", input.agreement)?;
        let stage8: ReverificationReport = report("stored stage 8 report", input.stage8)?;
        // The gate runs on the program the stored plan posts, and on no other.
        let posted = post_program(&compiled, &plan).map_err(|error| invalid("program", error))?;
        if posted.text != input.program.text() {
            return Err(Error::invalid(
                "program",
                "it is not the program the stored plan posts",
            ));
        }
        let evidence = input.evidence;
        let request = ReleaseRequest {
            tenant: &evidence.tenant,
            compiled: &compiled,
            plan: &plan,
            stage5: &stage5,
            posted: &posted,
            decode_agreement: &agreement,
            stage8: &stage8,
            revision_clearance: &evidence.revision_clearance,
            geometry_check: &evidence.geometry_check,
            qualification: &evidence.qualification,
            shop_records: &evidence.shop_records,
            finding_acceptances: &evidence.acceptances,
            approvals: &evidence.approvals,
            autonomy: &evidence.autonomy,
        };
        match export_release(&request) {
            Err(refusal) => Ok(GateOutcome::Refused(refusal.failures)),
            // The bundle's copy of the program text is dropped here.
            Ok(bundle) => Ok(GateOutcome::Passed(Released {
                release_digest: bundle.release_digest,
                release_record: canonical::to_bytes(&bundle.release_record)?,
                evidence_bundle: bytes(&bundle.evidence_bundle)?,
                setup_sheet: bytes(&bundle.setup_sheet)?,
            })),
        }
    }
}
