//! What the job reads return. Every value the app shows is here, worded and
//! formatted by the hub: state words and their text, stage titles, finding
//! text and numbers with their units.

use serde_json::{json, Map, Value};

use super::engine::{ManifestSummary, Stage};
use super::records::{JobRecord, PipelineResult, ResultRecord, ToolCheck};
use super::{tool_check, JobFile, MAX_RECORDED_FINDINGS};
use crate::error::{Error, Result};
use crate::ids::{Digest, JobId};
use crate::result::ToolResult;
use crate::state::TenantState;

/// What a read may use.
pub struct ReadEnv<'a> {
    pub state: &'a TenantState,
    pub shop: Option<&'a TenantState>,
    /// Reads a stored artifact of this tenant.
    pub artifact: &'a dyn Fn(&Digest) -> Result<Vec<u8>>,
    /// The engine revision in force, if the hub has an engine.
    pub engine: Option<u32>,
}

impl ReadEnv<'_> {
    fn json(&self, digest: &Digest) -> Result<Value> {
        Ok(serde_json::from_slice(&(self.artifact)(digest)?)?)
    }

    fn summary(&self, digest: &Digest) -> Result<ManifestSummary> {
        Ok(serde_json::from_slice(&(self.artifact)(digest)?)?)
    }
}

/// A number with its unit and the hub's text for it.
pub fn quantity(value: f64, unit: &str) -> Value {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    json!({ "value": value, "unit": unit, "text": format!("{text} {unit}") })
}

/// A time in seconds with the hub's text for it, in hours, minutes and seconds.
pub fn duration(seconds: f64) -> Value {
    let tenths = (seconds * 10.0).round().max(0.0);
    let text = if tenths < 600.0 {
        format!("{:.1} s", tenths / 10.0)
    } else {
        let whole = (tenths / 10.0).round() as u64;
        let (hours, minutes, secs) = (whole / 3600, (whole % 3600) / 60, whole % 60);
        if hours > 0 {
            format!("{hours} h {minutes} min {secs} s")
        } else {
            format!("{minutes} min {secs} s")
        }
    };
    json!({ "value": seconds, "unit": "s", "text": text })
}

/// A result's state word and its text.
pub fn state_text(content: &PipelineResult) -> (&'static str, String) {
    let word = content.state();
    let text = match (&content.stopped, word) {
        (Some(stopped), _) => format!("Stopped at {}", stopped.stage.title().to_lowercase()),
        (None, "clean") => "Clean: every stage done, no findings".to_owned(),
        (None, _) => {
            let counts = content.finding_counts;
            let mut parts = Vec::new();
            if counts.blocking > 0 {
                parts.push(format!("{} blocking", counts.blocking));
            }
            if counts.uncertain > 0 {
                parts.push(format!("{} uncertain", counts.uncertain));
            }
            for (fact, words) in [
                (
                    content.facts.decode_matched,
                    "the decoded program does not match the plan",
                ),
                (
                    content.facts.reverify_agreed,
                    "re-verification disagrees with stage 5",
                ),
                (
                    content.facts.stage5_completed,
                    "stage 5 simulation did not complete",
                ),
                (
                    content.facts.stage8_completed,
                    "stage 8 simulation did not complete",
                ),
            ] {
                if fact == Some(false) {
                    parts.push(words.to_owned());
                }
            }
            if counts.total() > 0 {
                format!("Findings: {}", parts.join(", "))
            } else {
                format!("Not passed: {}", parts.join(", "))
            }
        }
    };
    (word, text)
}

fn latest_result<'a>(
    state: &'a TenantState,
    record: &JobRecord,
    version: &Digest,
) -> Option<(&'a Digest, &'a ResultRecord)> {
    record.results.iter().rev().find_map(|id| {
        state
            .jobs
            .results
            .get_key_value(id)
            .filter(|(_, found)| &found.content.version == version)
    })
}

fn result_brief(id: &Digest, record: &ResultRecord) -> Value {
    let content = &record.content;
    let (word, text) = state_text(content);
    let last = record.recordings.last();
    json!({
        "result": id,
        "version": content.version,
        "state": word,
        "state_text": text,
        "passed": content.passed(),
        "blocking": content.finding_counts.blocking,
        "uncertain": content.finding_counts.uncertain,
        "at_ms": last.map(|r| r.at_ms),
        "by": last.map(|r| r.by.as_str()),
    })
}

/// `job.list`: every job with the state the hub gives it.
pub fn list(env: &ReadEnv) -> Result<ToolResult> {
    let mut jobs = Vec::new();
    for (job, record) in &env.state.jobs.jobs {
        let Some(latest) = record.latest() else {
            continue;
        };
        let part_name = env
            .state
            .parts
            .get(&record.part)
            .map(|part| part.name.as_str());
        let result = latest_result(env.state, record, &latest.version);
        let (state, state_text) = match result {
            Some((_, found)) => {
                let (word, text) = state_text(&found.content);
                (word, text)
            }
            None => ("imported", "Imported; not run yet".to_owned()),
        };
        jobs.push(json!({
            "job": job,
            "part": record.part,
            "part_name": part_name,
            "revision": latest.revision,
            "version": latest.version,
            "versions": record.versions.len(),
            "machine": latest.machine,
            "state": state,
            "state_text": state_text,
            "latest_result": result.map(|(id, found)| result_brief(id, found)),
            "latest_release": Value::Null,
        }));
    }
    Ok(ToolResult::success(format!("{} job(s).", jobs.len())).meta("jobs", jobs))
}

fn chosen<'a>(
    record: &'a JobRecord,
    job: &JobId,
    version: Option<&Digest>,
) -> Result<&'a super::JobVersion> {
    match version {
        Some(version) => record
            .version(version)
            .ok_or_else(|| Error::not_found("job version", format!("{version} of {job}"))),
        None => record
            .latest()
            .ok_or_else(|| Error::not_found("job version", job)),
    }
}

/// `job.show`: the declaration of one version, its versions and its results.
pub fn show(env: &ReadEnv, job: &JobId, version: Option<&Digest>) -> Result<ToolResult> {
    let record = env.state.jobs.job(job)?;
    let found = chosen(record, job, version)?;
    let summary = env.summary(&found.summary)?;
    let file = JobFile::parse(&(env.artifact)(&found.version)?)?;
    let display = &summary.display;
    let mut tools: Vec<Value> = display
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for spec in &file.library_tools {
        let mut row = Map::new();
        row.insert("record_id".into(), json!(spec.assembly));
        row.insert("source".into(), json!("library"));
        row.insert("assembly".into(), json!(spec.assembly));
        row.insert("station".into(), json!(spec.station));
        let library = env.shop.and_then(|shop| {
            shop.tooling
                .assemblies
                .get(&spec.assembly)
                .map(|a| (shop, a))
        });
        if let Some((shop, assembly)) = library {
            if let Ok(cutter) = shop.tooling.cutter(&assembly.spec.cutter) {
                row.insert(
                    "diameter".into(),
                    quantity(cutter.spec.diameter_mm.get(), "mm"),
                );
                row.insert("flutes".into(), json!(cutter.spec.flutes));
                row.insert(
                    "cutting_length".into(),
                    quantity(cutter.spec.cutting_length_mm.get(), "mm"),
                );
            }
            row.insert(
                "gauge_length".into(),
                quantity(assembly.declared_gauge_mm.get(), "mm"),
            );
            if let Some(latest) = assembly.latest() {
                row.insert(
                    "measured_gauge_length".into(),
                    quantity(latest.input.gauge_length_mm.get(), "mm"),
                );
            }
        }
        row.insert(
            "structural_sections".into(),
            json!(spec.structural_sections.len()),
        );
        tools.push(Value::Object(row));
    }
    let versions: Vec<Value> = record
        .versions
        .iter()
        .map(|v| {
            json!({
                "version": v.version,
                "revision": v.revision,
                "machine": v.machine,
                "library_tools": v.library_tools,
                "by": v.by,
                "at_ms": v.at_ms,
                "latest": record.latest().is_some_and(|latest| latest.version == v.version),
            })
        })
        .collect();
    let results: Vec<Value> = record
        .results
        .iter()
        .rev()
        .filter_map(|id| env.state.jobs.results.get(id).map(|r| result_brief(id, r)))
        .collect();
    let mut header = vec![
        json!({"label": "Job", "value": job}),
        json!({"label": "Part", "value": record.part}),
        json!({"label": "Revision", "value": found.revision}),
        json!({"label": "Shop machine", "value": found.machine.as_deref().unwrap_or("None: a bare manifest, which can run but never export")}),
    ];
    if let Some(rows) = display.get("header").and_then(Value::as_array) {
        header.extend(rows.iter().cloned());
    }
    Ok(ToolResult::success(format!(
        "Job {job}, version {} of {}.",
        record
            .versions
            .iter()
            .position(|v| v.version == found.version)
            .map_or(0, |index| index + 1),
        record.versions.len()
    ))
    .meta("job", job.as_str())
    .meta("part", record.part.as_str())
    .meta("version", found.version.as_str())
    .meta("revision", found.revision.as_str())
    .meta("machine", found.machine.clone())
    .meta("header", header)
    .meta(
        "stock",
        display.get("stock").cloned().unwrap_or(Value::Null),
    )
    .meta(
        "fixtures",
        display.get("fixtures").cloned().unwrap_or(json!([])),
    )
    .meta("tools", tools)
    .meta(
        "operations",
        display.get("operations").cloned().unwrap_or(json!([])),
    )
    .meta("versions", versions)
    .meta("results", results))
}

fn tool_check_value(check: &ToolCheck) -> Value {
    let mut value = serde_json::to_value(check).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.insert("status".into(), json!(check.word()));
        let text = match check {
            ToolCheck::NotApplicable => "Not applicable: the job names no library tools".to_owned(),
            ToolCheck::Checked {
                passed: true,
                machine,
                ..
            } => {
                format!("Every library tool is loaded on {machine} at its station and usable")
            }
            ToolCheck::Checked { machine, .. } => {
                format!("Not every library tool is ready on {machine}")
            }
        };
        map.insert("status_text".into(), json!(text));
    }
    value
}

/// `job.result`: one pipeline result, worded for people.
pub fn result(env: &ReadEnv, id: &Digest) -> Result<ToolResult> {
    let record = env.state.jobs.result(id)?;
    let content = &record.content;
    let summary = env.json(&content.summary)?;
    let details = summary
        .pointer("/reports/finding_details")
        .cloned()
        .unwrap_or(Value::Null);
    let stopped_at = content.stopped.as_ref().map(|stopped| stopped.stage);
    let stages: Vec<Value> = content
        .stages
        .iter()
        .map(|stage| {
            let state = if stage.done {
                "done"
            } else if Some(stage.stage) == stopped_at {
                "stopped"
            } else {
                "not_reached"
            };
            let digest = match stage.stage {
                Stage::Compile => Some(&content.manifest),
                Stage::Plan => content.digests.plan.as_ref(),
                Stage::Verify => content.digests.verification.as_ref(),
                Stage::Post | Stage::Decode => content.digests.program.as_ref(),
                Stage::Compare => content.digests.agreement.as_ref(),
                Stage::Reverify => content.digests.reverification.as_ref(),
            };
            json!({
                "stage": stage.stage,
                "title": stage.stage.title(),
                "state": state,
                "text": content.stopped.as_ref().filter(|s| s.stage == stage.stage).map(|s| s.error.as_str()),
                "digest": if stage.done { digest } else { None },
                "output": stage.output,
            })
        })
        .collect();
    let findings: Vec<Value> = content
        .findings
        .iter()
        .map(|finding| {
            json!({
                "id": finding.id,
                "stage": finding.stage,
                "severity": finding.severity,
                "code": finding.code,
                "operation": finding.operation,
                "move_index": finding.move_index,
                "detail": details.get(finding.id.as_str()).cloned().unwrap_or(Value::Null),
                "acceptance": Value::Null,
                "cannot_accept": finding.severity == "uncertain",
                "cannot_accept_text": (finding.severity == "uncertain").then_some(
                    "An uncertain finding cannot be accepted. Change the job so it does not arise."
                ),
            })
        })
        .collect();
    let job_record = env.state.jobs.job(&content.job)?;
    let version = job_record.version(&content.version);
    let now = match (env.shop, version) {
        (Some(shop), Some(version)) => tool_check_value(&tool_check(
            shop,
            version.machine.as_deref(),
            &version.library_tools,
        )),
        (None, Some(version)) if !version.library_tools.is_empty() => {
            json!({"status": "unknown", "status_text": super::NO_SHOP})
        }
        _ => tool_check_value(&ToolCheck::NotApplicable),
    };
    let engine_current = env.engine.map(|engine| engine == content.engine);
    let (word, text) = state_text(content);
    let work = content.work.map(|work| {
        json!({
            "divisions": work.divisions,
            "cells": work.cells,
            "moves": work.moves,
            "subdivisions": work.subdivisions,
            "work": work.work,
            "work_text": format!("{:.2e}", work.work.get()),
            "cap": super::WORK_CAP,
            "cap_text": format!("{:.2e}", super::WORK_CAP),
        })
    });
    let rechecks: Vec<Value> = record
        .rechecks
        .iter()
        .map(|recheck| serde_json::to_value(recheck).unwrap_or(Value::Null))
        .collect();
    let mut result = ToolResult::success(format!("Result {id} of job {}: {text}.", content.job))
        .meta("result", id.as_str())
        .meta("job", content.job.as_str())
        .meta("version", content.version.as_str())
        .meta("revision", content.revision.as_str())
        .meta("manifest", content.manifest.as_str())
        .meta("state", word)
        .meta("state_text", text)
        .meta("passed", content.passed())
        .meta("stages", stages)
        .meta("findings", findings)
        .meta(
            "findings_truncated",
            content.finding_counts.total() > content.findings.len() as u64,
        )
        .meta("finding_cap", MAX_RECORDED_FINDINGS)
        .meta(
            "finding_counts",
            serde_json::to_value(content.finding_counts)?,
        )
        .meta("facts", serde_json::to_value(content.facts)?)
        .meta("digests", serde_json::to_value(&content.digests)?)
        .meta(
            "operations",
            summary.get("operations").cloned().unwrap_or(json!([])),
        )
        .meta(
            "reports",
            summary.get("reports").cloned().unwrap_or(Value::Null),
        )
        .meta("library", serde_json::to_value(&content.library)?)
        .meta(
            "tool_check",
            json!({ "at_run": tool_check_value(&content.tool_check), "now": now }),
        )
        .meta("work", work)
        .meta("engine", content.engine)
        .meta("engine_current", engine_current)
        .meta("rechecks", rechecks)
        .meta("recordings", serde_json::to_value(&record.recordings)?)
        .meta(
            "allowed",
            json!([
                {"action": "run", "allowed": true, "reason": Value::Null},
                {"action": "recheck", "allowed": true, "reason": Value::Null},
            ]),
        );
    for artifact in content.artifacts() {
        if !result.artifacts.contains(artifact) {
            result.artifacts.push(artifact.clone());
        }
    }
    Ok(result)
}
