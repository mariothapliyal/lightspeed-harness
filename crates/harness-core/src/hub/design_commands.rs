//! Design submissions: the hub rebuilds the source with its own worker, and
//! only what the rebuild produced becomes part revisions.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::shop_commands::{profile_required, quote_status, shop_required, StepPreflightOutcome};
use super::{Context, Hub, InspectionReport, Plan, Role, INSPECT_CHECK, STEP_MEDIA_TYPE};

pub(super) type ShopRef<'a> = Option<(&'a TenantId, &'a TenantState)>;
use crate::canonical;
use crate::design::{
    check_output_name, check_parameters, check_source, check_source_path, DesignCommand,
    DesignEvent, Measured, Output, Prediction, PreflightInput, RebuildInput, SourceInput,
    SourceKind, SourceTree, SubmissionContent, SubmissionRecord, SubmitInput, WorkerId,
    MAX_OUTPUTS, MAX_SOURCE_BYTES, MAX_SOURCE_FILES, PREDICTION_ABSOLUTE_MM, PREDICTION_RELATIVE,
};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::geometry::GeometryInput;
use crate::ids::{Digest, PartId, TenantId};
use crate::product::{Decimal, Item, ProductEvent};
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::shop::{DfmReport, DFM_CHECK};
use crate::state::TenantState;

pub(super) struct RebuiltEdit {
    pub files: BTreeMap<String, Vec<u8>>,
    pub entry: String,
    pub engine: Option<String>,
    pub primary: String,
    pub geometry: Vec<u8>,
}

#[derive(Clone, Copy)]
struct MatchedSubmission<'a> {
    id: &'a Digest,
    record: &'a SubmissionRecord,
    through_proposal: bool,
}

fn decimal(value: f64) -> Option<Decimal> {
    // `abs` turns -0.0 (which passes `>= 0.0`) into 0, which formats without
    // the sign `Decimal::parse` refuses.
    (value.is_finite() && value >= 0.0)
        .then(|| Decimal::parse(&format!("{:.6}", value.abs())).ok())
        .flatten()
}

/// Where a prediction and a measurement disagree beyond the tolerances.
fn compare(name: &str, prediction: &Prediction, measured: &Measured) -> Vec<String> {
    let mut findings = Vec::new();
    if let Some(predicted) = prediction.volume_mm3 {
        let (a, b) = (predicted.as_f64(), measured.volume_mm3.as_f64());
        if (a - b).abs() > a.abs().max(b.abs()) * PREDICTION_RELATIVE {
            findings.push(format!(
                "Output {name}: predicted volume {predicted} mm3, measured {}.",
                measured.volume_mm3
            ));
        }
    }
    if let Some(predicted) = &prediction.bbox_mm {
        for (axis, (want, got)) in ["X", "Y", "Z"]
            .iter()
            .zip(predicted.iter().zip(&measured.bbox_mm))
        {
            if (want.as_f64() - got.as_f64()).abs() > PREDICTION_ABSOLUTE_MM {
                findings.push(format!(
                    "Output {name}: predicted {axis} size {want} mm, measured {got}."
                ));
            }
        }
    }
    findings
}

impl Hub {
    /// The worker for the named engine, or the default one.
    fn design_worker(&self, engine: Option<&str>) -> Result<&dyn crate::design::DesignWorker> {
        let default = self.design.first().ok_or_else(|| {
            Error::invalid(
                "hub",
                "it has no design worker, so it cannot rebuild a script; configure one, or submit exact geometry",
            )
        })?;
        let Some(engine) = engine else {
            return Ok(default.as_ref());
        };
        self.design
            .iter()
            .find(|worker| worker.id().name == engine)
            .map(AsRef::as_ref)
            .ok_or_else(|| {
                let names: Vec<_> = self.design.iter().map(|worker| worker.id().name).collect();
                Error::invalid(
                    "design engine",
                    format!(
                        "{engine:?} is not configured on this hub, which has {}",
                        names.join(", ")
                    ),
                )
            })
    }

    /// Refuses a gateway or customer call that would run source on an engine
    /// without a sandbox, or a customer's call to any but the default engine:
    /// an engine added beside the default runs programs, not design data.
    pub(super) fn check_design_engine(
        &self,
        context: &Context,
        state: &TenantState,
        command: &DesignCommand,
    ) -> Result<()> {
        let engine = match command {
            DesignCommand::Preflight(input) => input.engine.as_deref(),
            DesignCommand::Propose(input) => input.source.engine.as_deref(),
            DesignCommand::Submit(input) => match &input.source {
                SourceInput::Script { engine, .. } => engine.as_deref(),
                SourceInput::Exact { .. } => return Ok(()),
            },
            DesignCommand::Rebuild { submission } => state
                .products
                .designs
                .submissions
                .get(submission)
                .and_then(|record| record.content.worker.as_ref())
                .map(|worker| worker.name.as_str()),
            _ => return Ok(()),
        };
        let unsandboxed = || {
            Error::invalid(
                "design worker",
                "this command requires a configured sandboxed design worker",
            )
        };
        let open = self.design_engines(context);
        let default = open.first().ok_or_else(unsandboxed)?;
        if context.role == Role::Customer
            && engine.is_some_and(|engine| open.iter().all(|worker| worker.name != engine))
        {
            return Err(Error::invalid(
                "design engine",
                format!(
                    "customer agents may use only this hub's default engine, {}",
                    default.name
                ),
            ));
        }
        if self.design_worker(engine)?.id().sandboxed {
            Ok(())
        } else {
            Err(unsandboxed())
        }
    }

    /// The engines this caller may name, the default first.
    fn design_engines(&self, context: &Context) -> Vec<WorkerId> {
        let open = if context.role == Role::Customer {
            1
        } else {
            self.design.len()
        };
        self.design
            .iter()
            .take(open)
            .map(|worker| worker.id())
            .collect()
    }

    /// The stored source tree and its entry file's bytes, if it holds one.
    fn stored_entry(&self, context: &Context, tree: &Digest) -> Result<(SourceTree, Vec<u8>)> {
        let manifest: SourceTree =
            serde_json::from_slice(&self.artifacts.get(&context.tenant, tree)?)?;
        let entry = match manifest.files.get(&manifest.entry) {
            Some(digest) => self.artifacts.get(&context.tenant, digest)?,
            None => Vec::new(),
        };
        Ok((manifest, entry))
    }

    /// The engine to record with a source tree. A SolidCraft design rebuilt by
    /// the default engine records none, so saving it again keeps its digest;
    /// a script always names its engine, whichever is the default today.
    fn recorded_engine(
        &self,
        worker: &dyn crate::design::DesignWorker,
        entry: Option<&Vec<u8>>,
    ) -> Option<String> {
        let name = worker.id().name;
        let default = self
            .design
            .first()
            .is_some_and(|worker| worker.id().name == name);
        let solidcraft = entry.is_some_and(|bytes| solidcraft_design(bytes).is_some());
        (!default || !solidcraft).then_some(name)
    }

    pub(super) fn plan_design(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        command: DesignCommand,
        now_ms: u64,
    ) -> Result<Plan> {
        match command {
            DesignCommand::Submit(input) => self.plan_design_submit(state, *input),
            DesignCommand::Rebuild { submission } => {
                self.plan_design_rebuild(context, state, &submission)
            }
            DesignCommand::Show { submission } => {
                let record = state.products.designs.submission(&submission)?;
                Ok(Plan::new(
                    ToolResult::success(format!(
                        "Design submission {submission} has {} output(s).",
                        record.content.outputs.len()
                    ))
                    .meta("submission", submission.as_str())
                    .meta("record", serde_json::to_value(record)?),
                ))
            }
            DesignCommand::Context { part, revision } => {
                self.plan_design_context(context, state, shop, &part, revision.as_ref(), now_ms)
            }
            DesignCommand::Preflight(input) => {
                self.plan_design_preflight(context, state, shop, *input, now_ms, None)
            }
            DesignCommand::Propose(input) => {
                self.plan_design_propose(context, state, shop, *input, now_ms)
            }
            DesignCommand::Adopt { proposal } => self.plan_design_adopt(context, state, proposal),
            DesignCommand::Decline { proposal, reason } => {
                self.plan_design_decline(state, proposal, reason)
            }
            DesignCommand::Changes { part, after_seq } => {
                self.plan_design_changes(context, state, part.as_ref(), after_seq)
            }
            DesignCommand::ChangesCursor { part, cursor } => {
                self.plan_design_changes_cursor(context, state, part.as_ref(), cursor.as_deref())
            }
            DesignCommand::Request(content) => self.plan_design_request(context, state, content),
            DesignCommand::Requests { part, status } => {
                self.plan_design_requests(state, part.as_ref(), status)
            }
            DesignCommand::ResolveRequest {
                request_id,
                status,
                note,
                proposal,
            } => Ok(self.plan_close_design_request(request_id, status, note, proposal)),
        }
    }

    fn plan_design_submit(&self, state: &TenantState, input: SubmitInput) -> Result<Plan> {
        let SubmitInput {
            source,
            parameters,
            outputs: declared,
            base_revisions,
            materials,
            predictions,
            claimed,
        } = input;
        if declared.is_empty() || declared.len() > MAX_OUTPUTS {
            return Err(Error::invalid(
                "design submission",
                format!("declare 1 to {MAX_OUTPUTS} outputs"),
            ));
        }
        for name in declared.keys() {
            check_output_name(name)?;
        }
        let parts: BTreeSet<_> = declared.values().collect();
        if parts.len() != declared.len() {
            return Err(Error::invalid(
                "design submission",
                "two outputs name the same part; one output is one part",
            ));
        }
        for name in base_revisions.keys() {
            if !declared.contains_key(name) {
                return Err(Error::invalid(
                    "design submission",
                    format!("base_revisions names undeclared output {name}"),
                ));
            }
        }
        for (name, part) in &declared {
            let expected = base_revisions.get(name).ok_or_else(|| {
                Error::invalid(
                    "design submission",
                    format!("base_revisions must give a revision for output {name}, or null if its part has no revisions"),
                )
            })?;
            let current = state
                .parts
                .get(part)
                .and_then(|record| record.revisions.last());
            if expected.as_ref() != current {
                let label = |revision: Option<&Digest>| {
                    revision.map_or_else(|| "none".to_owned(), ToString::to_string)
                };
                return Ok(Plan::new(
                    ToolResult::refusal(
                        format!(
                            "Refused: stale base revision for output {name} (part {part}): expected {}, current revision is {}.",
                            label(expected.as_ref()),
                            label(current),
                        ),
                        "Open the current revision and reconcile your edits before saving again. Nothing was changed.",
                    )
                    .meta("output", name.as_str())
                    .meta("part", part.as_str())
                    .meta("current_revision", json!(current)),
                ));
            }
        }
        check_parameters(&parameters)?;
        for name in predictions
            .keys()
            .chain(claimed.keys())
            .chain(materials.keys())
        {
            if !declared.contains_key(name) {
                return Err(Error::invalid(
                    "design submission",
                    format!("{name} is given a prediction, a claim or a material but is not a declared output"),
                ));
            }
        }

        let mut plan = Plan::new(ToolResult::success(""));
        let (kind, tree, worker, built): (_, _, Option<WorkerId>, BTreeMap<String, Vec<u8>>) =
            match source {
                SourceInput::Script {
                    files,
                    entry,
                    engine,
                } => {
                    let worker = self.design_worker(engine.as_deref())?;
                    check_source(&files, &entry)?;
                    let files: BTreeMap<String, Vec<u8>> = files
                        .into_iter()
                        .map(|(path, file)| (path, file.0))
                        .collect();
                    let built = worker.rebuild(&RebuildInput {
                        files: &files,
                        entry: &entry,
                        parameters: &parameters,
                    })?;
                    let engine = self.recorded_engine(worker, files.get(&entry));
                    let mut listed = BTreeMap::new();
                    for (path, bytes) in files {
                        listed.insert(
                            path.clone(),
                            plan.add_artifact(state, bytes, "text/plain", &path),
                        );
                    }
                    let manifest = canonical::to_bytes(&SourceTree {
                        entry,
                        files: listed,
                        engine,
                    })?;
                    let tree = plan.add_artifact(
                        state,
                        manifest,
                        "application/json",
                        "design-source.json",
                    );
                    (SourceKind::Script, Some(tree), Some(worker.id()), built)
                }
                SourceInput::Exact { outputs } => {
                    if !parameters.is_empty() {
                        return Err(Error::invalid(
                            "design submission",
                            "exact geometry has no recipe, so it takes no parameters",
                        ));
                    }
                    let built = outputs
                        .into_iter()
                        .map(|(name, file)| (name, file.0))
                        .collect();
                    (SourceKind::Exact, None, None, built)
                }
            };

        // The rebuild must produce exactly what was declared: no more, no less.
        let produced: BTreeSet<&String> = built.keys().collect();
        let wanted: BTreeSet<&String> = declared.keys().collect();
        if produced != wanted {
            let list = |names: Vec<&&String>| {
                names
                    .iter()
                    .map(|name| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(Error::invalid(
                "design submission",
                format!(
                    "the declared outputs do not match what was produced (missing: [{}]; not declared: [{}])",
                    list(wanted.difference(&produced).collect()),
                    list(produced.difference(&wanted).collect())
                ),
            ));
        }
        // The agent's own outputs count for nothing, and may not differ.
        for (name, digest) in &claimed {
            let rebuilt = built.get(name).map(|bytes| Digest::of(bytes));
            if rebuilt.as_ref() != Some(digest) {
                return Err(Error::invalid(
                    "design submission",
                    format!("the output {name} sent with the submission differs from the rebuild; only the rebuild counts"),
                ));
            }
        }

        let mut recipe_matches = BTreeMap::new();
        for record in state.products.designs.submissions.values() {
            let matches = record.content.parameters == parameters;
            for output in record.content.outputs.values() {
                recipe_matches
                    .entry(&output.revision)
                    .and_modify(|same| *same &= matches)
                    .or_insert(matches);
            }
        }
        let mut findings = Vec::new();
        let mut outputs = BTreeMap::new();
        for (name, bytes) in built {
            let part = declared
                .get(&name)
                .ok_or_else(|| Error::not_found("output", &name))?
                .clone();
            let prediction = predictions.get(&name).cloned();
            let measured = match &self.geometry {
                None => {
                    if prediction.is_some() {
                        findings.push(format!(
                            "Output {name}: not measured, because the hub has no geometry worker."
                        ));
                    }
                    None
                }
                Some(worker) => match worker.inspect(&GeometryInput {
                    media_type: STEP_MEDIA_TYPE,
                    bytes: &bytes,
                    declared_unit: None,
                }) {
                    // Bytes that are not STEP at all are not stored; STEP the
                    // worker cannot read or measure is stored, unmeasured.
                    Err(error) => {
                        if let Err(not_step) = worker.parse_step(&bytes) {
                            return Err(Error::invalid(
                                "design submission",
                                format!("output {name} is not STEP ({not_step}); only STEP outputs are recorded"),
                            ));
                        }
                        if prediction.is_some() {
                            findings.push(format!("Output {name}: not measured ({error})."));
                        }
                        None
                    }
                    Ok(report) if !report.valid => {
                        return Err(Error::invalid(
                            "design submission",
                            format!(
                                "output {name} is not a valid solid: {}",
                                report.findings.join("; ")
                            ),
                        ));
                    }
                    Ok(report) => {
                        let measured = report.measurements.as_ref().and_then(|m| {
                            let size =
                                |axis: usize| decimal(m.bbox_max_mm[axis] - m.bbox_min_mm[axis]);
                            Some(Measured {
                                volume_mm3: decimal(m.volume_mm3)?,
                                bbox_mm: [size(0)?, size(1)?, size(2)?],
                            })
                        });
                        // A prediction that could not be compared is a finding, with the reason.
                        if measured.is_none() && prediction.is_some() {
                            let reason = if report.measurements.is_none() {
                                super::bounded_list(&report.findings, "; ", "reason(s)")
                            } else {
                                String::new()
                            };
                            let reason = if reason.is_empty() {
                                "the geometry worker gave no measurement that can be held exactly"
                                    .to_owned()
                            } else {
                                reason
                            };
                            findings.push(format!("Output {name}: not measured ({reason})."));
                        }
                        measured
                    }
                },
            };
            if let (Some(prediction), Some(measured)) = (&prediction, &measured) {
                findings.extend(compare(&name, prediction, measured));
            }
            let geometry =
                plan.add_artifact(state, bytes, STEP_MEDIA_TYPE, &format!("{name}.step"));
            let mut artifacts = BTreeMap::from([("geometry".to_owned(), geometry.clone())]);
            if let Some(tree) = &tree {
                artifacts.insert("design_source".to_owned(), tree.clone());
            }
            let latest = state
                .parts
                .get(&part)
                .and_then(|record| record.revisions.last());
            let unchanged = latest
                .and_then(|id| state.revisions.get(id).map(|content| (id, content)))
                .is_some_and(|(id, content)| {
                    if content.material.as_ref() != materials.get(&name) {
                        return false;
                    }
                    if tree.is_none() {
                        return content.artifacts == artifacts;
                    }
                    let retains_design = |candidate: &RevisionContent| {
                        candidate.part == part
                            && candidate
                                .artifacts
                                .iter()
                                .filter(|(role, _)| *role != "mesh")
                                .eq(artifacts.iter())
                    };
                    let mut ancestor = (id, content);
                    while retains_design(ancestor.1) {
                        if let Some(matches) = recipe_matches.get(ancestor.0) {
                            return *matches;
                        }
                        let Some(parent) = ancestor.1.parent.as_ref() else {
                            break;
                        };
                        let Some(revision) = state.revisions.get(parent) else {
                            break;
                        };
                        ancestor = (parent, revision);
                    }
                    false
                });
            let revision = match (latest, unchanged) {
                (Some(latest), true) => latest.clone(),
                _ => {
                    if !state.parts.contains_key(&part) {
                        plan.kinds.push(EventKind::PartCreated {
                            part: part.clone(),
                            name: name.clone(),
                        });
                    }
                    let content = RevisionContent {
                        part: part.clone(),
                        parent: latest.cloned(),
                        artifacts,
                        material: materials.get(&name).cloned(),
                        quantity: None,
                        units: BTreeMap::new(),
                    };
                    let revision = content.id()?;
                    plan.kinds.push(EventKind::RevisionCreated {
                        revision: revision.clone(),
                        content,
                    });
                    revision
                }
            };
            outputs.insert(
                name,
                Output {
                    part,
                    geometry,
                    revision,
                    prediction,
                    measured,
                },
            );
        }

        let content = SubmissionContent {
            kind,
            tree,
            parameters,
            worker,
            outputs,
            findings: findings.clone(),
        };
        let submission = content.id()?;
        let mut result = ToolResult::success(format!(
            "Recorded design submission {submission}: {} output(s) {}, {} finding(s).",
            content.outputs.len(),
            if kind == SourceKind::Script {
                "rebuilt by the hub's worker"
            } else {
                "taken as exact geometry with no recipe"
            },
            findings.len()
        ))
        .meta("submission", submission.as_str())
        .meta("kind", json!(kind))
        .meta("worker", json!(content.worker))
        .meta("outputs", json!(content.outputs))
        .meta("predictions_hold", findings.is_empty())
        .next("Use the part revisions as lines with product.revise or product.update.");
        if kind == SourceKind::Exact {
            result.findings.push(
                "Exact geometry has no recipe: it cannot be rebuilt or re-parameterised."
                    .to_owned(),
            );
        }
        if content
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.sandboxed)
        {
            result.findings.push(
                "The design worker ran without a sandbox. Do not run source you have not read."
                    .to_owned(),
            );
        }
        result.findings.extend(findings);
        plan.result = result;
        Ok(plan.event(EventKind::Product {
            record: ProductEvent::Design {
                record: DesignEvent::Submitted {
                    submission,
                    content,
                },
            },
        }))
    }

    fn plan_design_rebuild(
        &self,
        context: &Context,
        state: &TenantState,
        submission: &Digest,
    ) -> Result<Plan> {
        let record = state.products.designs.submission(submission)?;
        let tree = record.content.tree.as_ref().ok_or_else(|| {
            Error::invalid(
                "design submission",
                "exact geometry has no recipe to rebuild",
            )
        })?;
        // Source runs only on the engine it was written for.
        let recorded = record.content.worker.as_ref();
        let worker = self.design_worker(recorded.map(|worker| worker.name.as_str()))?;
        let manifest: SourceTree =
            serde_json::from_slice(&self.artifacts.get(&context.tenant, tree)?)?;
        // The stored tree is checked again before any file reaches the worker.
        if manifest.files.is_empty() || manifest.files.len() > MAX_SOURCE_FILES {
            return Err(Error::invalid(
                "design source",
                format!("the stored source tree must list 1 to {MAX_SOURCE_FILES} files"),
            ));
        }
        for path in manifest.files.keys() {
            check_source_path(path)?;
        }
        if !manifest.files.contains_key(&manifest.entry) {
            return Err(Error::invalid(
                "design source",
                format!(
                    "the entry file {} is not among the source files",
                    manifest.entry
                ),
            ));
        }
        let mut files = BTreeMap::new();
        let mut total = 0_usize;
        for (path, digest) in &manifest.files {
            let bytes = self.artifacts.get(&context.tenant, digest)?;
            total = total.saturating_add(bytes.len());
            if total > MAX_SOURCE_BYTES {
                return Err(Error::invalid(
                    "design source",
                    format!("the stored source tree holds more than {MAX_SOURCE_BYTES} bytes"),
                ));
            }
            files.insert(path.clone(), bytes);
        }
        let built = worker.rebuild(&RebuildInput {
            files: &files,
            entry: &manifest.entry,
            parameters: &record.content.parameters,
        })?;
        let mut differences = Vec::new();
        for (name, output) in &record.content.outputs {
            match built.get(name) {
                None => differences.push(format!("Output {name} was not produced this time.")),
                Some(bytes) if Digest::of(bytes) != output.geometry => {
                    differences.push(format!("Output {name} came out as different bytes."));
                }
                Some(_) => {}
            }
        }
        for name in built
            .keys()
            .filter(|name| !record.content.outputs.contains_key(*name))
        {
            differences.push(format!("An extra output {name} was produced this time."));
        }
        let reproduced = differences.is_empty();
        let id = worker.id();
        let mut result = ToolResult::success(format!(
            "Rebuilt design submission {submission}: {}.",
            if reproduced {
                "the same files came out"
            } else {
                "the files differ, so this source is not reproducible with this worker"
            }
        ))
        .meta("submission", submission.as_str())
        .meta("passed", reproduced)
        .meta("worker", json!(id))
        .meta(
            "same_worker_version",
            json!(record.content.worker.as_ref() == Some(&id)),
        );
        result.findings = differences;
        Ok(Plan::new(result).event(EventKind::Product {
            record: ProductEvent::Design {
                record: DesignEvent::Rebuilt {
                    submission: submission.clone(),
                    reproduced,
                    worker: id,
                },
            },
        }))
    }

    fn plan_design_context(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        part: &PartId,
        requested_revision: Option<&Digest>,
        now_ms: u64,
    ) -> Result<Plan> {
        let part_record = state
            .parts
            .get(part)
            .ok_or_else(|| Error::not_found("part", part))?;
        let current_revision = part_record.revisions.last().cloned();
        let revision_id = match requested_revision {
            Some(rev) => {
                let rev_content = state
                    .revisions
                    .get(rev)
                    .ok_or_else(|| Error::not_found("part revision", rev))?;
                if &rev_content.part != part {
                    return Err(Error::invalid(
                        "revision",
                        format!(
                            "revision {rev} belongs to part {}, not {part}",
                            rev_content.part
                        ),
                    ));
                }
                Some(rev.clone())
            }
            None => current_revision.clone(),
        };
        let is_current = revision_id.is_some() && revision_id == current_revision;

        let open_questions: Vec<serde_json::Value> = state
            .questions
            .iter()
            .filter(|(_, q)| &q.content.part == part && q.answer.is_none())
            .map(|(digest, q)| {
                json!({
                    "question": digest.as_str(),
                    "text": q.content.text,
                    "source": q.content.source,
                })
            })
            .collect();

        let mut outstanding_requests: Vec<serde_json::Value> = state
            .orders
            .handoffs
            .iter()
            .filter(|(_, h)| {
                h.resolved_at_ms.is_none()
                    && (h.content.part.as_ref() == Some(part)
                        || revision_id
                            .as_ref()
                            .is_some_and(|rev| h.content.revision.as_ref() == Some(rev))
                        || h.content.quote.as_ref().is_some_and(|quote_id| {
                            state
                                .quotes
                                .get(quote_id)
                                .is_some_and(|qc| revision_id.as_ref() == Some(&qc.revision))
                        })
                        || h.content.order.as_ref().is_some_and(|order_id| {
                            state.orders.orders.get(order_id).is_some_and(|ord| {
                                revision_id
                                    .as_ref()
                                    .map_or(&ord.content.part == part, |rev| {
                                        &ord.content.revision == rev
                                    })
                            })
                        }))
            })
            .map(|(digest, h)| {
                json!({
                    "kind": "handoff",
                    "handoff": digest.as_str(),
                    "topic": h.content.topic,
                    "summary": h.content.summary,
                    "part": h.content.part,
                    "revision": h.content.revision,
                    "quote": h.content.quote,
                    "order": h.content.order,
                    "created_by": h.created_by,
                    "created_at_ms": h.created_at_ms,
                })
            })
            .collect();

        let mut design_json = serde_json::Value::Null;
        let mut design_source = serde_json::Value::Null;
        let mut body_names: Vec<String> = Vec::new();
        let mut output_name: Option<String> = None;
        let mut sibling_outputs = serde_json::Map::new();
        let mut measurements = serde_json::Value::Null;
        let mut dfm = serde_json::Value::Null;
        let mut dfm_findings: Vec<String> = Vec::new();
        let mut current_quote = serde_json::Value::Null;
        let mut proposal = serde_json::Value::Null;
        let mut fieldcraft_results: Vec<serde_json::Value> = Vec::new();
        let mut material: Option<String> = None;
        let mut quantity: Option<u32> = None;

        if let Some(rev_id) = &revision_id {
            let rev_content = state
                .revisions
                .get(rev_id)
                .ok_or_else(|| Error::not_found("part revision", rev_id))?;
            material = rev_content.material.clone();
            quantity = rev_content.quantity;

            let matched_submission = find_submission_for_revision(state, rev_id, rev_content);
            if let Some(record) = state.design_proposals.get(rev_id) {
                let report = rev_content
                    .artifacts
                    .get("design_verification")
                    .ok_or_else(|| {
                        Error::invalid("design proposal", "missing verification artifact")
                    })?;
                let verification: serde_json::Value =
                    serde_json::from_slice(&self.stored_report(context, state, report)?)?;
                output_name = Some(record.content.output.clone());
                proposal =
                    json!({ "record": record, "report": report, "verification": verification });
            }
            if let Some(tree_digest) = rev_content.artifacts.get("design_source") {
                let (manifest, entry) = self.stored_entry(context, tree_digest)?;
                let design = solidcraft_design(&entry);
                let is_solidcraft = design.is_some();
                design_json = design.unwrap_or_default();
                // A script is edited as text, so an agent needs the text itself.
                let mut files = serde_json::Map::new();
                let mut omitted_files = Vec::new();
                if !is_solidcraft {
                    for (path, digest) in &manifest.files {
                        let bytes = if *path == manifest.entry {
                            entry.clone()
                        } else {
                            self.artifacts.get(&context.tenant, digest)?
                        };
                        match String::from_utf8(bytes) {
                            Ok(text) => {
                                files.insert(path.clone(), json!(text));
                            }
                            Err(_) => omitted_files.push(path.as_str()),
                        }
                    }
                }
                design_source = json!({
                    "tree": tree_digest.as_str(),
                    "entry": manifest.entry,
                    "submission": matched_submission.map(|submission| submission.id.as_str()),
                    "parameters": matched_submission
                        .filter(|submission| !submission.through_proposal)
                        .map(|submission| &submission.record.content.parameters),
                    "is_solidcraft_json": is_solidcraft,
                    // A source saved before engines were recorded is known by its submission.
                    "engine": manifest.engine.as_deref().or_else(|| {
                        matched_submission
                            .filter(|submission| !submission.through_proposal)
                            .and_then(|submission| submission.record.content.worker.as_ref())
                            .map(|worker| worker.name.as_str())
                    }),
                    "files": files,
                    "omitted_files": omitted_files,
                });
            }

            body_names = extract_solidcraft_body_names(&design_json);
            if let Some(MatchedSubmission { record, .. }) = matched_submission {
                if body_names.is_empty() {
                    body_names = record.content.outputs.keys().cloned().collect();
                }
                for (name, output) in &record.content.outputs {
                    if &output.part == part {
                        output_name = Some(name.clone());
                    }
                    let latest_for_sibling = state
                        .parts
                        .get(&output.part)
                        .and_then(|p| p.revisions.last());
                    sibling_outputs.insert(
                        name.clone(),
                        json!({
                            "part": output.part.as_str(),
                            "revision": output.revision.as_str(),
                            "current_revision": latest_for_sibling.map(Digest::as_str),
                        }),
                    );
                }
            }

            if let Some((ev_id, ev)) = state.latest_check_with_id(rev_id, INSPECT_CHECK) {
                let report: InspectionReport =
                    serde_json::from_slice(&self.stored_report(context, state, &ev.report)?)?;
                measurements = json!({
                    "recorded": true,
                    "evidence": ev_id.as_str(),
                    "valid": report.primary.valid,
                    "measurements": report.primary.measurements,
                    "features": report.primary.features,
                    "thin_sections": report.primary.thin_sections,
                    "findings": report.primary.findings,
                });
            } else if let Some(MatchedSubmission { record, .. }) = matched_submission {
                if let Some(measured) = record
                    .content
                    .outputs
                    .values()
                    .find(|o| &o.part == part)
                    .and_then(|o| o.measured.as_ref())
                {
                    measurements = json!({
                        "recorded": false,
                        "submission_measured": measured,
                    });
                }
            }

            if let Some((ev_id, ev)) = state.latest_check_with_id(rev_id, DFM_CHECK) {
                let report: DfmReport =
                    serde_json::from_slice(&self.stored_report(context, state, &ev.report)?)?;
                dfm_findings = ev.findings.clone();
                dfm = json!({
                    "recorded": true,
                    "evidence": ev_id.as_str(),
                    "passed": ev.passed,
                    "findings": ev.findings,
                    "profiles": report.profiles,
                    "assumptions": report.assumptions,
                });
            }

            // Pick the best quote for this revision (prefer valid > expired > void,
            // then latest expiry).
            let mut best_quote: Option<(&Digest, &crate::shop::QuoteContent, &'static str, u8)> =
                None;
            for (quote_id, quote_content) in &state.quotes {
                if &quote_content.revision != rev_id {
                    continue;
                }
                let status = if shop.is_some() {
                    quote_status(state, shop, quote_content, now_ms)?
                } else {
                    "unknown"
                };
                let rank = match status {
                    "valid" => 3,
                    "expired" => 2,
                    "unknown" => 1,
                    _ => 0,
                };
                let better = best_quote.is_none_or(|(best_id, best_content, _, best_rank)| {
                    (rank, quote_content.expires_at_ms, quote_id.as_str())
                        > (best_rank, best_content.expires_at_ms, best_id.as_str())
                });
                if better {
                    best_quote = Some((quote_id, quote_content, status, rank));
                }
            }
            if let Some((quote_id, quote_content, status, _)) = best_quote {
                current_quote = json!({
                    "quote": quote_id.as_str(),
                    "status": status,
                    "record": quote_content,
                });
            }

            fieldcraft_results = state
                .products
                .verification
                .structural
                .iter()
                .filter(|record| &record.content.part_revision == rev_id)
                .map(|record| {
                    json!({
                        "simulated": true,
                        "advisory": true,
                        "product_revision": record.content.product_revision.as_str(),
                        "part_revision": record.content.part_revision.as_str(),
                        "feature": record.content.feature,
                        "report": record.content.report.as_str(),
                        "engine": record.content.engine,
                        "converged": record.content.converged,
                        "failure": record.content.failure,
                        "measurements": record.content.measurements,
                        "recorded": record.recorded,
                    })
                })
                .collect();

            // Include open product assumptions resting on any product revision using this part
            // revision directly, through nested sub-assemblies, or inherited along product lineage.
            let mut referencing_product_revs: BTreeSet<&Digest> = state
                .products
                .revisions
                .iter()
                .filter(|(_, pr)| {
                    pr.lines
                        .iter()
                        .any(|line| line.item == Item::PartRevision(rev_id.clone()))
                })
                .map(|(pr_id, _)| pr_id)
                .collect();
            loop {
                let mut added = false;
                for (pr_id, pr) in &state.products.revisions {
                    if referencing_product_revs.contains(pr_id) {
                        continue;
                    }
                    let uses_child = pr.lines.iter().any(|line| {
                        matches!(
                            &line.item,
                            Item::ProductRevision(child) if referencing_product_revs.contains(child)
                        )
                    });
                    if uses_child {
                        referencing_product_revs.insert(pr_id);
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }
            if !referencing_product_revs.is_empty() {
                let mut seen_assumptions: BTreeSet<&Digest> = BTreeSet::new();
                for pr_id in &referencing_product_revs {
                    for (assumption_id, assumption) in state.products.assumptions_under(pr_id) {
                        if assumption.is_open() && seen_assumptions.insert(assumption_id) {
                            outstanding_requests.push(json!({
                                "kind": "assumption",
                                "assumption": assumption_id.as_str(),
                                "product": assumption.content.product.as_str(),
                                "question": assumption.content.question,
                                "assumed": assumption.content.assumed,
                                "recorded": assumption.recorded,
                            }));
                        }
                    }
                }
            }
        }

        let design_requests: Vec<_> = state
            .design_requests
            .values()
            .filter(|request| {
                &request.content.part == part
                    && request.status == crate::design::DesignRequestStatus::Open
            })
            .collect();
        outstanding_requests.extend(
            design_requests
                .iter()
                .map(|request| json!({ "kind": "design_request", "request": request })),
        );
        let summary = match &revision_id {
            Some(rev_id) => format!(
                "Design context for part {part} (revision {rev_id}): {} body(s), {} DFM finding(s), {} open question(s), {} simulated FieldCraft result(s), {} outstanding request(s).",
                body_names.len(),
                dfm_findings.len(),
                open_questions.len(),
                fieldcraft_results.len(),
                outstanding_requests.len(),
            ),
            None => format!(
                "Design context for part {part}: no revisions recorded yet, {} open question(s), {} outstanding request(s).",
                open_questions.len(),
                outstanding_requests.len(),
            ),
        };
        let mut result = ToolResult::success(summary)
            .meta("part", part.as_str())
            .meta("part_name", part_record.name.as_str())
            .meta("current_revision", json!(current_revision))
            .meta("revision", json!(revision_id))
            .meta("is_current", is_current)
            .meta("material", json!(material))
            .meta("quantity", json!(quantity))
            .meta("design_json", design_json.clone())
            .meta("design_source", design_source)
            .meta("design_engines", json!(self.design_engines(context)))
            .meta("body_names", json!(body_names))
            .meta("output_name", json!(output_name))
            .meta(
                "sibling_outputs",
                serde_json::Value::Object(sibling_outputs),
            )
            .meta("measurements", measurements)
            .meta("dfm", dfm)
            .meta("dfm_findings", json!(dfm_findings))
            .meta("open_questions", json!(open_questions))
            .meta("current_quote", current_quote)
            .meta("fieldcraft_results", json!(fieldcraft_results))
            .meta("design_requests", json!(design_requests))
            .meta("outstanding_requests", json!(outstanding_requests));
        if !design_json.is_null() {
            result = result.next(
                "Edit the SolidCraft design JSON (preserving CAD feature history) and test it with design.preflight before saving with design.submit.",
            );
        }
        if !proposal.is_null() {
            result = result.meta("proposal", proposal);
        }
        Ok(Plan::new(result))
    }

    pub(super) fn plan_design_preflight(
        &self,
        context: &Context,
        state: &TenantState,
        shop: ShopRef<'_>,
        input: PreflightInput,
        now_ms: u64,
        rebuilt: Option<&mut Option<RebuiltEdit>>,
    ) -> Result<Plan> {
        let PreflightInput {
            files,
            entry,
            engine,
            base,
            parameters,
            output: requested_output,
            material: material_override,
            quantity: quantity_override,
            predictions,
        } = input;

        let Some(base_rev) = state.revisions.get(&base) else {
            return Ok(Plan::new(
                ToolResult::refusal(
                    format!("Refused: base revision {base} was not found."),
                    "Call design.context to read the part's current revision before preflighting. Nothing was changed.",
                )
                .meta("committed", false)
                .meta("stale", true)
                .meta("base_revision", base.as_str()),
            ));
        };
        let part = base_rev.part.clone();
        let current = state
            .parts
            .get(&part)
            .and_then(|record| record.revisions.last());
        if current != Some(&base) {
            let current_label = current.map_or_else(|| "none".to_owned(), ToString::to_string);
            return Ok(Plan::new(
                ToolResult::refusal(
                    format!(
                        "Refused: stale base revision for part {part}: expected {base}, current revision is {current_label}."
                    ),
                    "Call design.context to inspect the current revision and reconcile your edits before preflighting again. Nothing was changed.",
                )
                .meta("committed", false)
                .meta("stale", true)
                .meta("part", part.as_str())
                .meta("base_revision", base.as_str())
                .meta("current_revision", json!(current)),
            ));
        }

        check_parameters(&parameters)?;
        check_source(&files, &entry)?;
        if quantity_override == Some(0) {
            return Ok(Plan::new(
                ToolResult::refusal(
                    "Design preflight requires a positive quantity.",
                    "Supply a quantity of at least 1, or omit quantity to use the base revision's quantity.",
                )
                .meta("committed", false),
            ));
        }
        if let Some(ref mat) = material_override {
            if mat.trim().is_empty() {
                return Ok(Plan::new(
                    ToolResult::refusal(
                        "Design preflight material cannot be blank.",
                        "Supply a material supported by shop capabilities, or omit material to inherit from the base revision.",
                    )
                    .meta("committed", false),
                ));
            }
        }
        let Some((shop_tenant, shop_state)) = shop else {
            return Ok(shop_required());
        };
        if shop_state.machine_profiles.is_empty() {
            return Ok(profile_required());
        }

        let effective_material = material_override.or_else(|| base_rev.material.clone());
        let effective_quantity = quantity_override.or(base_rev.quantity).unwrap_or(1);

        let worker = self.design_worker(engine.as_deref())?;
        let raw_files: BTreeMap<String, Vec<u8>> = files
            .into_iter()
            .map(|(path, file)| (path, file.0))
            .collect();
        let mut built = worker.rebuild(&RebuildInput {
            files: &raw_files,
            entry: &entry,
            parameters: &parameters,
        })?;
        if built.is_empty() {
            return Err(Error::invalid(
                "design preflight",
                "the design worker produced no outputs",
            ));
        }
        for name in predictions.keys() {
            if !built.contains_key(name) {
                return Err(Error::invalid(
                    "design preflight",
                    format!("prediction names output {name}, which the rebuild did not produce"),
                ));
            }
        }
        let (proposal_output, matched_submission) = if rebuilt.is_some() {
            proposal_output_mapping(state, &base, base_rev)
        } else {
            (None, find_submission_for_revision(state, &base, base_rev))
        };
        if rebuilt.is_some() {
            if built.len() > MAX_OUTPUTS {
                return Err(Error::invalid(
                    "design proposal",
                    format!("the rebuild exceeds {MAX_OUTPUTS} outputs"),
                ));
            }
            for name in built.keys() {
                check_output_name(name)?;
            }
        }
        let primary_name = match requested_output {
            Some(name) => {
                if !built.contains_key(&name) {
                    return Err(Error::invalid(
                        "design preflight",
                        format!("requested output {name} was not produced by the rebuild"),
                    ));
                }
                name
            }
            None if built.len() == 1 => {
                let name = built.keys().next().cloned().unwrap_or_default();
                if rebuilt.is_some()
                    && matched_submission
                        .and_then(|submission| submission.record.content.outputs.get(&name))
                        .is_some_and(|output| output.part != part)
                {
                    return Err(Error::invalid(
                        "design proposal",
                        format!(
                            "the only rebuilt output {name} belongs to a sibling, not part {part}"
                        ),
                    ));
                }
                name
            }
            None if rebuilt.is_some() => {
                proposal_output.or_else(|| matched_submission
                    .and_then(|submission| submission.record.content.outputs.iter()
                        .find(|(_, out)| out.part == part).map(|(name, _)| name)))
                    .or_else(|| built.get_key_value(part.as_str()).map(|(name, _)| name))
                    .filter(|name| built.contains_key(*name))
                    .cloned()
                    .ok_or_else(|| Error::invalid("design proposal", "the rebuild has multiple outputs and none can be identified as the part's body"))?
            }
            None => matched_submission
                .and_then(|submission| {
                    submission.record.content
                        .outputs
                        .iter()
                        .find(|(name, out)| out.part == part && built.contains_key(*name))
                        .map(|(name, _)| name.clone())
                })
                .or_else(|| {
                    built
                        .contains_key(part.as_str())
                        .then(|| part.as_str().to_owned())
                })
                .or_else(|| built.keys().next().cloned())
                .unwrap_or_default(),
        };

        let mut all_passed = true;
        let mut all_findings = Vec::new();
        let mut outputs_json = serde_json::Map::new();
        let mut primary_json = serde_json::Value::Null;

        for (name, bytes) in &built {
            let sibling_rev = (name != &primary_name)
                .then(|| {
                    matched_submission
                        .and_then(|submission| submission.record.content.outputs.get(name))
                        .and_then(|out| {
                            state
                                .parts
                                .get(&out.part)
                                .and_then(|p| p.revisions.last())
                                .and_then(|rev_id| state.revisions.get(rev_id))
                                .or_else(|| state.revisions.get(&out.revision))
                        })
                })
                .flatten();
            let output_material = if name == &primary_name {
                effective_material.as_deref()
            } else {
                sibling_rev
                    .and_then(|rev| rev.material.as_deref())
                    .or(effective_material.as_deref())
            };
            let output_quantity = if name == &primary_name {
                effective_quantity
            } else {
                sibling_rev
                    .and_then(|rev| rev.quantity)
                    .unwrap_or(effective_quantity)
            };
            let outcome = self.preflight_step_geometry(
                shop_tenant,
                shop_state,
                bytes,
                STEP_MEDIA_TYPE,
                output_material,
                output_quantity,
                None,
                now_ms,
            )?;
            let StepPreflightOutcome {
                geometry_valid,
                passed,
                report,
                capable_profiles,
                profile_checks,
                estimates,
                findings,
            } = outcome;
            let mut prediction_findings = Vec::new();
            if let Some(prediction) = predictions.get(name) {
                let measured = report.measurements.as_ref().and_then(|m| {
                    let size = |axis: usize| decimal(m.bbox_max_mm[axis] - m.bbox_min_mm[axis]);
                    Some(Measured {
                        volume_mm3: decimal(m.volume_mm3)?,
                        bbox_mm: [size(0)?, size(1)?, size(2)?],
                    })
                });
                match measured {
                    Some(measured) => {
                        prediction_findings.extend(compare(name, prediction, &measured));
                    }
                    None => {
                        prediction_findings.push(format!(
                            "Output {name}: prediction could not be compared because geometry had no measurements."
                        ));
                    }
                }
            }
            all_passed &= geometry_valid && passed;
            for f in &findings {
                all_findings.push(format!("{name}: {f}"));
            }
            all_findings.extend(prediction_findings.iter().cloned());

            let entry_json = json!({
                "geometry_valid": geometry_valid,
                "passed": passed,
                "material": output_material,
                "quantity": output_quantity,
                "measurements": report.measurements,
                "features": report.features,
                "thin_sections": report.thin_sections,
                "capable_profiles": capable_profiles,
                "profiles": profile_checks,
                "estimates": serde_json::Value::Object(estimates),
                "findings": findings,
                "prediction_findings": prediction_findings,
            });
            if name == &primary_name {
                primary_json = entry_json.clone();
            }
            outputs_json.insert(name.clone(), entry_json);
        }

        let feature_history = raw_files
            .get(&entry)
            .is_some_and(|bytes| solidcraft_design(bytes).is_some());
        if let Some(rebuilt) = rebuilt {
            let geometry = built
                .remove(&primary_name)
                .ok_or_else(|| Error::not_found("rebuilt design output", &primary_name))?;
            let engine = self.recorded_engine(worker, raw_files.get(&entry));
            *rebuilt = Some(RebuiltEdit {
                files: raw_files,
                entry,
                engine,
                primary: primary_name.clone(),
                geometry,
            });
        }

        let replaces_feature_history = !feature_history
            && match base_rev.artifacts.get("design_source") {
                Some(tree) => solidcraft_design(&self.stored_entry(context, tree)?.1).is_some(),
                None => false,
            };

        let summary = if all_passed {
            if let Some(std_est) = primary_json["estimates"].get("standard") {
                let ex = std_est["price"]["total"]["ex_gst_cents"]
                    .as_i64()
                    .unwrap_or(0);
                let inc = std_est["price"]["total"]["incl_gst_cents"]
                    .as_i64()
                    .unwrap_or(0);
                let days = std_est["lead_time"]["total_business_days"].as_u64();
                let lt_note = days
                    .map(|d| format!(", est. {d} business day(s)"))
                    .unwrap_or_default();
                if outputs_json.len() == 1 {
                    format!(
                        "Design preflight passed for 1 output against base {base}: est. NZD ${:.2} ex GST (NZD ${:.2} incl GST){lt_note}. Nothing was committed.",
                        ex as f64 / 100.0,
                        inc as f64 / 100.0,
                    )
                } else {
                    format!(
                        "Design preflight passed for {} outputs against base {base} (primary output '{primary_name}': est. NZD ${:.2} ex GST / NZD ${:.2} incl GST{lt_note}; see outputs for per-body estimates). Nothing was committed.",
                        outputs_json.len(),
                        ex as f64 / 100.0,
                        inc as f64 / 100.0,
                    )
                }
            } else {
                format!(
                    "Design preflight passed for {} output(s) against base {base}. Nothing was committed.",
                    outputs_json.len(),
                )
            }
        } else {
            format!(
                "Design preflight blocked for part {part} against base {base}: {} finding(s). Nothing was committed.",
                all_findings.len(),
            )
        };

        let mut result = ToolResult::success(summary)
            .meta("committed", false)
            .meta("passed", all_passed)
            .meta("part", part.as_str())
            .meta("base_revision", base.as_str())
            .meta("primary_output", primary_name.as_str())
            .meta("material", json!(effective_material))
            .meta("quantity", effective_quantity)
            .meta("worker", json!(worker.id()))
            .meta("replaces_feature_history", replaces_feature_history)
            .meta("geometry_valid", primary_json["geometry_valid"].clone())
            .meta("measurements", primary_json["measurements"].clone())
            .meta("features", primary_json["features"].clone())
            .meta("thin_sections", primary_json["thin_sections"].clone())
            .meta("capable_profiles", primary_json["capable_profiles"].clone())
            .meta("profiles", primary_json["profiles"].clone())
            .meta("estimates", primary_json["estimates"].clone())
            .meta("outputs", serde_json::Value::Object(outputs_json));
        if !worker.id().sandboxed {
            result.findings.push(
                "The design worker ran without a sandbox. Do not run source you have not read."
                    .to_owned(),
            );
        }
        // A saved script's values are part of its shape, and a proposal carries none.
        let saved_values = matched_submission
            .filter(|submission| !submission.through_proposal)
            .map(|submission| &submission.record.content.parameters)
            .filter(|saved| !saved.is_empty() && parameters.is_empty() && !feature_history);
        if let Some(saved) = saved_values {
            let values: Vec<_> = saved
                .iter()
                .map(|(name, value)| format!("{name} = {} {}", value.value, value.unit))
                .collect();
            result.findings.push(format!(
                "The base was saved with parameter values ({}), and this rebuild did not use them. Write them into the script.",
                values.join(", ")
            ));
        }
        if replaces_feature_history {
            result.findings.push(format!(
                "This {} source replaces the part's editable SolidCraft design: its feature history is not carried over, and the Design tab opens the result as STEP geometry.",
                worker.id().name
            ));
        }
        result.findings.extend(all_findings);
        Ok(Plan::new(result.next(match (feature_history, all_passed) {
            (true, true) => "Call design.submit with the edited SolidCraft source and base_revisions to record a new revision while preserving CAD feature history.",
            (true, false) => "Edit the SolidCraft design source to resolve each blocking finding (preserving CAD feature history instead of uploading bare STEP) and call design.preflight again.",
            (false, true) => "Call design.propose with this source, its engine and the current base for a named person to review.",
            (false, false) => "Edit the source to resolve each blocking finding and call design.preflight again with the same engine.",
        })))
    }
}

/// The entry file as a SolidCraft design document, if it is one.
fn solidcraft_design(entry: &[u8]) -> Option<serde_json::Value> {
    serde_json::from_slice(entry)
        .ok()
        .filter(is_solidcraft_design_json)
}

/// Returns true when `value` is a SolidCraft design JSON document (`{"format": "solidcraft/N", ...}`).
fn is_solidcraft_design_json(value: &serde_json::Value) -> bool {
    let Some(format) = value
        .as_object()
        .and_then(|obj| obj.get("format"))
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    let Some(version) = format.strip_prefix("solidcraft/") else {
        return false;
    };
    !version.is_empty() && version.len() <= 6 && version.bytes().all(|byte| byte.is_ascii_digit())
}

fn extract_solidcraft_body_names(value: &serde_json::Value) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let names: Vec<_> = value["features"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|feature| feature["body_names"].as_array().into_iter().flatten())
        .filter_map(serde_json::Value::as_str)
        .filter(|name| seen.insert(*name))
        .map(str::to_owned)
        .collect();
    if !names.is_empty() {
        return names;
    }
    value["bodies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|body| body["name"].as_str())
        .map(str::to_owned)
        .collect()
}

fn proposal_output_mapping<'a>(
    state: &'a TenantState,
    mut revision: &'a Digest,
    mut content: &'a RevisionContent,
) -> (Option<&'a String>, Option<MatchedSubmission<'a>>) {
    let mut output = None;
    loop {
        if let Some(submission) = find_submission_for_revision(state, revision, content) {
            return (output, Some(submission));
        }
        let tree = content.artifacts.get("design_source");
        loop {
            let Some(parent_id) = content.parent.as_ref() else {
                return (output, None);
            };
            let Some(parent) = state
                .revisions
                .get(parent_id)
                .filter(|parent| parent.part == content.part)
            else {
                return (output, None);
            };
            if let Some(proposal) = state.design_proposals.get(revision) {
                output.get_or_insert(&proposal.content.output);
                revision = parent_id;
                content = parent;
                break;
            }
            if tree.is_none() || parent.artifacts.get("design_source") != tree {
                return (output, None);
            }
            revision = parent_id;
            content = parent;
        }
    }
}

/// Finds the latest design submission that produced `rev_id` or an ancestor
/// retaining the same `design_source` artifact for the same part.
fn find_submission_for_revision<'a>(
    state: &'a TenantState,
    rev_id: &'a Digest,
    rev_content: &'a RevisionContent,
) -> Option<MatchedSubmission<'a>> {
    let mut candidate_revs = Vec::new();
    let tree = rev_content.artifacts.get("design_source");
    let mut current = Some((rev_id, rev_content));
    while let Some((id, content)) = current {
        candidate_revs.push(id);
        let Some(parent_id) = content.parent.as_ref() else {
            break;
        };
        let Some(parent) = state.revisions.get(parent_id) else {
            break;
        };
        if parent.part != rev_content.part
            || tree.is_none()
            || parent.artifacts.get("design_source") != tree
        {
            break;
        }
        current = Some((parent_id, parent));
    }
    let mut through_proposal = false;
    for candidate in candidate_revs {
        through_proposal |= state.design_proposals.contains_key(candidate);
        let mut best: Option<(&Digest, &SubmissionRecord)> = None;
        for (sub_id, record) in &state.products.designs.submissions {
            if record
                .content
                .outputs
                .values()
                .any(|output| &output.revision == candidate)
            {
                let better = best.is_none_or(|(best_id, best_rec)| {
                    (record.at_ms, sub_id.as_str()) > (best_rec.at_ms, best_id.as_str())
                });
                if better {
                    best = Some((sub_id, record));
                }
            }
        }
        if let Some((id, record)) = best {
            return Some(MatchedSubmission {
                id,
                record,
                through_proposal,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::PartId;

    #[test]
    fn a_negative_zero_measurement_is_zero() {
        assert_eq!(
            decimal(-0.0).map(|value| value.to_string()),
            Some("0".to_owned())
        );
        assert_eq!(
            decimal(1.5).map(|value| value.to_string()),
            Some("1.5".to_owned())
        );
        assert_eq!(decimal(-1.0), None);
    }

    #[test]
    fn every_output_requires_an_explicit_base_before_the_worker_runs() {
        let root = tempfile::tempdir().unwrap();
        let hub = Hub::open(root.path());
        let state = TenantState::default();
        let mut input = SubmitInput {
            source: SourceInput::Script {
                files: BTreeMap::from([("design.json".into(), crate::design::FileBytes(vec![]))]),
                entry: "design.json".into(),
                engine: None,
            },
            parameters: BTreeMap::new(),
            outputs: BTreeMap::from([("plate".into(), PartId::parse("plate").unwrap())]),
            base_revisions: BTreeMap::new(),
            materials: BTreeMap::new(),
            predictions: BTreeMap::new(),
            claimed: BTreeMap::new(),
        };
        let error = hub.plan_design_submit(&state, input.clone()).err().unwrap();
        assert!(error
            .to_string()
            .contains("give a revision for output plate"));
        input.base_revisions.insert("typo".into(), None);
        let error = hub.plan_design_submit(&state, input.clone()).err().unwrap();
        assert!(error.to_string().contains("undeclared output typo"));
        input.base_revisions = BTreeMap::from([("plate".into(), None)]);
        let error = hub.plan_design_submit(&state, input).err().unwrap();
        assert!(error.to_string().contains("no design worker"));
    }
}
