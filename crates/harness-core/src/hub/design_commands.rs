//! Design submissions: the hub rebuilds the source with its own worker, and
//! only what the rebuild produced becomes part revisions.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::{Context, Hub, Plan, STEP_MEDIA_TYPE};
use crate::canonical;
use crate::design::{
    check_output_name, check_parameters, check_source_path, DesignCommand, DesignEvent, Measured,
    Output, Prediction, RebuildInput, SourceInput, SourceKind, SourceTree, SubmissionContent,
    SubmitInput, WorkerId, MAX_OUTPUTS, MAX_SOURCE_BYTES, MAX_SOURCE_FILES, PREDICTION_ABSOLUTE_MM,
    PREDICTION_RELATIVE,
};
use crate::error::{Error, Result};
use crate::event::EventKind;
use crate::geometry::GeometryInput;
use crate::ids::Digest;
use crate::product::{Decimal, ProductEvent};
use crate::result::ToolResult;
use crate::revision::RevisionContent;
use crate::state::TenantState;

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
        command: DesignCommand,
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
                SourceInput::Script { files, entry } => {
                    let total: usize = files.values().map(|file| file.0.len()).sum();
                    if files.is_empty()
                        || files.len() > MAX_SOURCE_FILES
                        || total > MAX_SOURCE_BYTES
                    {
                        return Err(Error::invalid(
                        "design source",
                        format!("give 1 to {MAX_SOURCE_FILES} files of at most {MAX_SOURCE_BYTES} bytes in all"),
                    ));
                    }
                    for path in files.keys() {
                        check_source_path(path)?;
                    }
                    if !files.contains_key(&entry) {
                        return Err(Error::invalid(
                            "design source",
                            format!("the entry file {entry} is not among the source files"),
                        ));
                    }
                    let worker = self.design_worker()?;
                    let files: BTreeMap<String, Vec<u8>> = files
                        .into_iter()
                        .map(|(path, file)| (path, file.0))
                        .collect();
                    let built = worker.rebuild(&RebuildInput {
                        files: &files,
                        entry: &entry,
                        parameters: &parameters,
                    })?;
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
