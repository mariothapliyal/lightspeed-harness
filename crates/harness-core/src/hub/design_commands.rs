//! Design submissions: the hub rebuilds the source with its own worker, and
//! only what the rebuild produced becomes part revisions.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::shop_commands::{profile_required, quote_standing, shop_required, StepPreflightOutcome};
use super::{Context, Hub, InspectionReport, Plan, STEP_MEDIA_TYPE};

pub(super) type ShopRef<'a> = Option<(&'a TenantId, &'a TenantState)>;
use crate::canonical;
use crate::design::{
    check_output_name, check_parameters, check_source, check_source_path, DesignCommand,
    DesignEvent, Measured, Output, Parameter, ParameterEdit, Prediction, PreflightInput,
    RebuildInput, SourceInput, SourceKind, SourceTree, SubmissionContent, SubmissionRecord,
    SubmitInput, WorkerId, MAX_OUTPUTS, MAX_SOURCE_BYTES, MAX_SOURCE_FILES, PREDICTION_ABSOLUTE_MM,
    PREDICTION_RELATIVE,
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
    pub primary: String,
    pub geometry: Vec<u8>,
    pub parameters: BTreeMap<String, Parameter>,
    /// What was inherited from the base, in words for the summary.
    pub inherited: String,
}

/// What the hub's worker built a part revision from.
struct Recipe<'a> {
    /// "submission" or "proposal".
    what: &'static str,
    id: &'a Digest,
    tree: &'a Digest,
    parameters: Cow<'a, BTreeMap<String, Parameter>>,
    /// The geometry each recorded output came out as.
    outputs: BTreeMap<&'a str, &'a Digest>,
    /// The worker that built it, where that is known.
    worker: Option<WorkerId>,
}

/// What an edit took from its base because the caller did not say, and what
/// of the base's it does not carry on.
#[derive(Default)]
struct Inherited {
    parameters: BTreeMap<String, Parameter>,
    left_out: BTreeMap<String, Parameter>,
    materials: BTreeMap<String, String>,
    quantities: BTreeMap<String, u32>,
}

fn listed(parameters: &BTreeMap<String, Parameter>) -> String {
    let named: Vec<String> = parameters
        .iter()
        .map(|(name, parameter)| format!("{name} = {} {}", parameter.value, parameter.unit))
        .collect();
    super::bounded_list(&named, ", ", "parameter(s)")
}

impl Inherited {
    /// The parameters an edit is built with, noting what came from the base
    /// and what was dropped.
    fn parameters(
        &mut self,
        edit: ParameterEdit,
        base: &BTreeMap<String, Parameter>,
    ) -> BTreeMap<String, Parameter> {
        let given: BTreeSet<String> = edit
            .0
            .iter()
            .flat_map(|given| given.keys().cloned())
            .collect();
        let used = edit.over(base);
        for (name, parameter) in base {
            if !used.contains_key(name) {
                self.left_out.insert(name.clone(), parameter.clone());
            } else if !given.contains(name) {
                self.parameters.insert(name.clone(), parameter.clone());
            }
        }
        used
    }

    /// In words, for a summary: empty when nothing was inherited.
    fn text(&self) -> String {
        let mut parts = Vec::new();
        if !self.parameters.is_empty() {
            parts.push(listed(&self.parameters));
        }
        for (name, material) in &self.materials {
            parts.push(format!("material {material} of {name}"));
        }
        for (name, quantity) in &self.quantities {
            parts.push(format!("quantity {quantity} of {name}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!(
                " Inherited from the base: {}.",
                super::bounded_list(&parts, ", ", "value(s)")
            )
        }
    }

    /// What the base was built with that this edit is not.
    fn finding(&self) -> Option<String> {
        (!self.left_out.is_empty()).then(|| {
            format!(
                "The base was built with {}, which this edit leaves out, so the design's own values stand.",
                listed(&self.left_out)
            )
        })
    }

    fn json(&self) -> serde_json::Value {
        json!({
            "parameters": self.parameters,
            "parameters_left_out": self.left_out,
            "materials": self.materials,
            "quantities": self.quantities,
        })
    }

    /// A worker's refusal, saying which parameters it was given that the
    /// caller did not name: the edited source may no longer have them.
    fn explain(&self, error: Error) -> Error {
        match error {
            Error::Invalid { what, reason } if !self.parameters.is_empty() => Error::invalid(
                what,
                format!(
                    "{reason} (built with {}, inherited from the base; give \"parameters\": {{}} for none, or null for one the source no longer has)",
                    listed(&self.parameters)
                ),
            ),
            other => other,
        }
    }
}

#[derive(Clone, Copy)]
struct MatchedSubmission<'a> {
    id: &'a Digest,
    record: &'a SubmissionRecord,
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
    fn design_worker(&self) -> Result<&dyn crate::design::DesignWorker> {
        super::note_worker_call();
        self.design.as_deref().ok_or_else(|| {
            Error::invalid(
                "hub",
                "it has no design worker, so it cannot rebuild a script; configure one, or submit exact geometry",
            )
        })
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
                self.plan_design_preflight(state, shop, *input, now_ms, None)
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
            quantities,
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
        for name in predictions
            .keys()
            .chain(claimed.keys())
            .chain(materials.keys())
            .chain(quantities.keys())
        {
            if !declared.contains_key(name) {
                return Err(Error::invalid(
                    "design submission",
                    format!("{name} is given a prediction, a claim, a material or a quantity but is not a declared output"),
                ));
            }
        }
        // What the caller does not say, the edit takes from its base.
        let mut inherited = Inherited::default();
        let mut state_of: BTreeMap<&String, (Option<String>, Option<u32>)> = BTreeMap::new();
        let mut recipes: Vec<&BTreeMap<String, Parameter>> = Vec::new();
        for (name, part) in &declared {
            let base = state
                .parts
                .get(part)
                .and_then(|record| record.revisions.last())
                .and_then(|id| state.revisions.get_key_value(id));
            if let Some(recipe) = base.and_then(|(id, content)| built_with(state, id, content)) {
                if !recipes.contains(&recipe) {
                    recipes.push(recipe);
                }
            }
            let base = base.map(|(_, content)| content);
            let material = materials.get(name).cloned().unwrap_or_else(|| {
                let kept = base.and_then(|content| content.material.clone());
                if let Some(kept) = &kept {
                    inherited.materials.insert(name.clone(), kept.clone());
                }
                kept
            });
            let quantity = quantities.get(name).copied().unwrap_or_else(|| {
                let kept = base.and_then(|content| content.quantity);
                if let Some(kept) = kept {
                    inherited.quantities.insert(name.clone(), kept);
                }
                kept
            });
            state_of.insert(name, (material, quantity));
        }
        let parameters = match (&source, recipes.as_slice()) {
            // Exact geometry has no recipe to inherit; parameters given with it are refused below.
            (SourceInput::Exact { .. }, _) => parameters.over(&BTreeMap::new()),
            (_, []) => parameters.over(&BTreeMap::new()),
            (_, [recipe]) => inherited.parameters(parameters, recipe),
            // An empty list says none, whatever each was built with.
            (_, _) if parameters == ParameterEdit::none() => BTreeMap::new(),
            (_, [first, second, ..]) => {
                let shown = |recipe: &BTreeMap<String, Parameter>| {
                    if recipe.is_empty() {
                        "none".to_owned()
                    } else {
                        listed(recipe)
                    }
                };
                return Err(Error::invalid(
                    "design submission",
                    format!("its outputs were last built with different parameters ({}; {}), so none can be inherited; state every parameter, or give \"parameters\": {{}} and submit each output's design on its own", shown(first), shown(second)),
                ));
            }
        };
        check_parameters(&parameters)?;

        let mut plan = Plan::new(ToolResult::success(""));
        let (kind, tree, worker, built): (_, _, Option<WorkerId>, BTreeMap<String, Vec<u8>>) =
            match source {
                SourceInput::Script { files, entry } => {
                    let worker = self.design_worker()?;
                    check_source(&files, &entry)?;
                    let files: BTreeMap<String, Vec<u8>> = files
                        .into_iter()
                        .map(|(path, file)| (path, file.0))
                        .collect();
                    let built = worker
                        .rebuild(&RebuildInput {
                            files: &files,
                            entry: &entry,
                            parameters: &parameters,
                        })
                        .map_err(|error| inherited.explain(error))?;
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
            if self.geometry.is_some() {
                super::note_worker_call();
            }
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
            let (material, quantity) = state_of.get(&name).cloned().unwrap_or_default();
            let latest = state
                .parts
                .get(&part)
                .and_then(|record| record.revisions.last());
            let unchanged = latest
                .and_then(|id| state.revisions.get(id).map(|content| (id, content)))
                .is_some_and(|(id, content)| {
                    if content.material != material || content.quantity != quantity {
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
                        material,
                        quantity,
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
        // Saved again with nothing changed: every output is the revision it
        // already was, so there is nothing to record.
        let unchanged = state.products.designs.submissions.contains_key(&submission);
        let mut result = ToolResult::success(format!(
            "{}: {} output(s) {}, {} finding(s).{}",
            if unchanged {
                format!(
                    "Nothing changed: this design is already recorded as submission {submission}"
                )
            } else {
                format!("Recorded design submission {submission}")
            },
            content.outputs.len(),
            if kind == SourceKind::Script {
                "rebuilt by the hub's worker"
            } else {
                "taken as exact geometry with no recipe"
            },
            findings.len(),
            inherited.text()
        ))
        .meta("unchanged", unchanged)
        .meta("submission", submission.as_str())
        .meta("kind", json!(kind))
        .meta("worker", json!(content.worker))
        .meta("outputs", json!(content.outputs))
        .meta("predictions_hold", findings.is_empty())
        .meta("parameters", json!(content.parameters))
        .meta("inherited", inherited.json())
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
        result.findings.extend(inherited.finding());
        result.findings.extend(findings);
        if unchanged {
            return Ok(Plan::new(result));
        }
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

    /// What a submission, a proposal or a part revision one of them made was
    /// built from.
    fn recipe<'a>(
        &self,
        context: &Context,
        state: &'a TenantState,
        named: &'a Digest,
    ) -> Result<Recipe<'a>> {
        let submissions = &state.products.designs.submissions;
        let mut at = named;
        loop {
            // A part revision's latest submission, as design.context gives it.
            let submission = submissions.get_key_value(at).or_else(|| {
                submissions
                    .iter()
                    .filter(|(_, record)| {
                        record.content.outputs.values().any(|o| &o.revision == at)
                    })
                    .max_by_key(|(id, record)| (record.at_ms, *id))
            });
            if let Some((id, record)) = submission {
                let content = &record.content;
                return Ok(Recipe {
                    what: "submission",
                    id,
                    tree: content.tree.as_ref().ok_or_else(|| {
                        Error::invalid(
                            "design submission",
                            "exact geometry has no recipe to rebuild",
                        )
                    })?,
                    parameters: Cow::Borrowed(&content.parameters),
                    outputs: content
                        .outputs
                        .iter()
                        .map(|(name, output)| (name.as_str(), &output.geometry))
                        .collect(),
                    worker: content.worker.clone(),
                });
            }
            if let Some((id, record)) = state.design_proposals.get_key_value(at) {
                let content = &record.content;
                let artifact = |name: &'static str| {
                    let found = content.revision.artifacts.get(name);
                    found.ok_or_else(|| {
                        Error::invalid("design proposal", format!("it has no {name}"))
                    })
                };
                let report: serde_json::Value = serde_json::from_slice(&self.stored_report(
                    context,
                    state,
                    artifact("design_verification")?,
                )?)?;
                return Ok(Recipe {
                    what: "proposal",
                    id,
                    tree: artifact("design_source")?,
                    parameters: content
                        .parameters
                        .as_ref()
                        .map_or_else(|| Cow::Owned(BTreeMap::new()), Cow::Borrowed),
                    outputs: BTreeMap::from([(content.output.as_str(), artifact("geometry")?)]),
                    worker: serde_json::from_value(report["verification"]["worker"].clone()).ok(),
                });
            }
            at = state.same_design_before(at).ok_or_else(|| {
                if state.revisions.contains_key(named) {
                    Error::invalid("part revision", "it was not made by a design submission or proposal, so it has no recipe to rebuild")
                } else {
                    Error::not_found("design submission, proposal or part revision", named)
                }
            })?;
        }
    }

    fn plan_design_rebuild(
        &self,
        context: &Context,
        state: &TenantState,
        named: &Digest,
    ) -> Result<Plan> {
        let recipe = self.recipe(context, state, named)?;
        let (what, id) = (recipe.what, recipe.id);
        let tree = recipe.tree;
        let worker = self.design_worker()?;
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
            parameters: &recipe.parameters,
        })?;
        let mut differences = Vec::new();
        for (name, geometry) in &recipe.outputs {
            match built.get(*name) {
                None => differences.push(format!("Output {name} was not produced this time.")),
                Some(bytes) if &Digest::of(bytes) != *geometry => {
                    differences.push(format!("Output {name} came out as different bytes."));
                }
                Some(_) => {}
            }
        }
        // A proposal records one of the outputs its source makes.
        for name in built
            .keys()
            .filter(|name| what == "submission" && !recipe.outputs.contains_key(name.as_str()))
        {
            differences.push(format!("An extra output {name} was produced this time."));
        }
        let reproduced = differences.is_empty();
        let by = worker.id();
        let mut result = ToolResult::success(format!(
            "Rebuilt design {what} {id}: {}.",
            if reproduced {
                "the same files came out"
            } else {
                "the files differ, so this source is not reproducible with this worker"
            }
        ))
        .meta(what, id.as_str())
        .meta("passed", reproduced)
        .meta("worker", json!(by))
        .meta(
            "same_worker_version",
            json!(recipe.worker.as_ref() == Some(&by)),
        );
        result.findings = differences;
        Ok(Plan::new(result).event(EventKind::Product {
            record: ProductEvent::Design {
                record: if what == "submission" {
                    DesignEvent::Rebuilt {
                        submission: id.clone(),
                        reproduced,
                        worker: by,
                    }
                } else {
                    DesignEvent::ProposalRebuilt {
                        proposal: id.clone(),
                        reproduced,
                        worker: by,
                    }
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
                let manifest: SourceTree =
                    serde_json::from_slice(&self.artifacts.get(&context.tenant, tree_digest)?)?;
                let is_solidcraft = if let Some(entry_digest) = manifest.files.get(&manifest.entry)
                {
                    let bytes = self.artifacts.get(&context.tenant, entry_digest)?;
                    match serde_json::from_slice::<serde_json::Value>(&bytes) {
                        Ok(value) if is_solidcraft_design_json(&value) => {
                            design_json = value;
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                design_source = json!({
                    "tree": tree_digest.as_str(),
                    "entry": manifest.entry,
                    "submission": matched_submission.map(|submission| submission.id.as_str()),
                    "parameters": built_with(state, rev_id, rev_content),
                    "is_solidcraft_json": is_solidcraft,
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

            if let Some((ev_id, ev)) = state.shown_inspection(rev_id) {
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
                    quote_standing(state, shop, quote_content, now_ms)?.status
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
                    for (assumption_id, assumption) in state.products.own_assumptions(pr_id) {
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
        state: &TenantState,
        shop: ShopRef<'_>,
        input: PreflightInput,
        now_ms: u64,
        rebuilt: Option<&mut Option<RebuiltEdit>>,
    ) -> Result<Plan> {
        let PreflightInput {
            files,
            entry,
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

        let mut inherited = Inherited::default();
        let parameters = inherited.parameters(
            parameters,
            built_with(state, &base, base_rev).unwrap_or(&BTreeMap::new()),
        );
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

        // The part these are of is the one the base is a revision of.
        let named = part.as_str().to_owned();
        if let (None, Some(material)) = (&material_override, &base_rev.material) {
            inherited.materials.insert(named.clone(), material.clone());
        }
        if let (None, Some(quantity)) = (quantity_override, base_rev.quantity) {
            inherited.quantities.insert(named, quantity);
        }
        let effective_material = material_override.or_else(|| base_rev.material.clone());
        let effective_quantity = quantity_override.or(base_rev.quantity).unwrap_or(1);

        let worker = self.design_worker()?;
        let raw_files: BTreeMap<String, Vec<u8>> = files
            .into_iter()
            .map(|(path, file)| (path, file.0))
            .collect();
        let mut built = worker
            .rebuild(&RebuildInput {
                files: &raw_files,
                entry: &entry,
                parameters: &parameters,
            })
            .map_err(|error| inherited.explain(error))?;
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

        if let Some(rebuilt) = rebuilt {
            let geometry = built
                .remove(&primary_name)
                .ok_or_else(|| Error::not_found("rebuilt design output", &primary_name))?;
            *rebuilt = Some(RebuiltEdit {
                files: raw_files,
                entry,
                primary: primary_name.clone(),
                geometry,
                parameters: parameters.clone(),
                inherited: inherited.text(),
            });
        }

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

        let mut result = ToolResult::success(format!("{summary}{}", inherited.text()))
            .meta("parameters", json!(parameters))
            .meta("inherited", inherited.json())
            .meta("committed", false)
            .meta("passed", all_passed)
            .meta("part", part.as_str())
            .meta("base_revision", base.as_str())
            .meta("primary_output", primary_name.as_str())
            .meta("material", json!(effective_material))
            .meta("quantity", effective_quantity)
            .meta("worker", json!(worker.id()))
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
        result.findings.extend(inherited.finding());
        result.findings.extend(all_findings);
        result = if all_passed {
            result.next(
                "Call design.submit with the edited SolidCraft source and base_revisions to record a new revision while preserving CAD feature history.",
            )
        } else {
            result.next(
                "Edit the SolidCraft design source to resolve each blocking finding (preserving CAD feature history instead of uploading bare STEP) and call design.preflight again.",
            )
        };
        Ok(Plan::new(result))
    }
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

/// The parameters a part revision was built with: those of the submission or
/// proposal that made it, or made the revision it was derived from with the
/// same source. `None` when that is not known: it has no design source, or
/// is a proposal from before parameters were kept.
fn built_with<'a>(
    state: &'a TenantState,
    rev_id: &'a Digest,
    rev_content: &'a RevisionContent,
) -> Option<&'a BTreeMap<String, Parameter>> {
    let tree = rev_content.artifacts.get("design_source")?;
    let (mut id, mut content) = (rev_id, rev_content);
    loop {
        if let Some(proposal) = state.design_proposals.get(id) {
            return proposal.content.parameters.as_ref();
        }
        let made = state
            .products
            .designs
            .submissions
            .iter()
            .filter(|(_, record)| record.content.outputs.values().any(|o| &o.revision == id))
            .max_by_key(|(submission, record)| (record.at_ms, *submission));
        if let Some((_, record)) = made {
            return Some(&record.content.parameters);
        }
        (id, content) = state.revisions.get_key_value(content.parent.as_ref()?)?;
        if content.part != rev_content.part || content.artifacts.get("design_source") != Some(tree)
        {
            return None;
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
    for candidate in candidate_revs {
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
            return Some(MatchedSubmission { id, record });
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
            },
            parameters: ParameterEdit::default(),
            outputs: BTreeMap::from([("plate".into(), PartId::parse("plate").unwrap())]),
            base_revisions: BTreeMap::new(),
            materials: BTreeMap::new(),
            quantities: BTreeMap::new(),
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
