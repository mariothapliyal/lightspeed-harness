//! What the job reads return. Every value the app shows is here, worded and
//! formatted by the hub: state words and their text, stage titles, finding
//! text and numbers with their units.

use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};

use super::approval;
use super::engine::{CamEngine, ManifestSummary, Stage};
use super::qualified::{self, QualifiedEnv};
use super::records::{
    not_named_text, JobRecord, PipelineResult, ResultRecord, ToolCheck, ACCEPT_FINDING,
    APPROVE_RELEASE, RECORD_QUALIFICATION, WITHDRAW_APPROVAL,
};
use super::{tool_check, JobFile, MAX_RECORDED_FINDINGS, QUALIFICATION_STEPS};
use crate::error::Result;
use crate::ids::{ActorId, Digest, JobId};
use crate::result::ToolResult;
use crate::state::TenantState;
use crate::study::rfc3339;

/// What a read may use.
pub struct ReadEnv<'a> {
    pub state: &'a TenantState,
    pub shop: Option<&'a TenantState>,
    /// Reads a stored artifact of this tenant.
    pub artifact: &'a dyn Fn(&Digest) -> Result<Vec<u8>>,
    /// The engine revision in force, if the hub has an engine.
    pub engine: Option<u32>,
    /// The engine, if the hub has one.
    pub cam: Option<&'a dyn CamEngine>,
    /// Who reads, for the actions the answer says they may take.
    pub actor: &'a ActorId,
}

impl ReadEnv<'_> {
    /// Reads a stored JSON artifact of this tenant.
    pub(crate) fn read<T: DeserializeOwned>(&self, digest: &Digest) -> Result<T> {
        Ok(serde_json::from_slice(&(self.artifact)(digest)?)?)
    }
}

/// The hub's text for a number and its unit: three decimals at most, with
/// trailing zeros dropped.
pub fn quantity_text(value: f64, unit: &str) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    // A value a hair below zero reads as zero.
    let text = if text == "-0" { "0" } else { text };
    format!("{text} {unit}")
}

/// Each library tool of a result with less life left than the job plans to
/// use, in words. A person's declared limit and recorded use on one side,
/// the plan's time with the tool, rapids included, on the other. It does not
/// stop a release: whether to fit a fresh cutter is the operator's choice.
pub(crate) fn short_life(
    env: &ReadEnv,
    content: &PipelineResult,
    operations: &Value,
) -> Vec<String> {
    let Some(shop) = env.shop else {
        return Vec::new();
    };
    content
        .library
        .iter()
        .filter_map(|entry| {
            let seconds = operations
                .as_array()?
                .iter()
                .filter(|op| op["tool_record_id"].as_str() == Some(entry.assembly.as_str()))
                .filter_map(|op| op["time"]["value"].as_f64())
                .fold(0.0, |total, time| total + time);
            let planned = seconds / 60.0;
            let assembly = shop.tooling.assembly(&entry.assembly).ok()?;
            let serial = shop.tooling.serial(&assembly.spec.serial).ok()?;
            let limit = serial.life_limit()?.minutes?.get();
            let left = (limit - serial.used_minutes()).max(0.0);
            (planned > left).then(|| {
                format!(
                    "Tool {} has {left:.1} of {limit} minutes of life left, and the job plans {planned:.1} minutes with it. Fit a fresh cutter, or be ready to change it.",
                    entry.assembly
                )
            })
        })
        .collect()
}

/// A number with its unit and the hub's text for it.
pub fn quantity(value: f64, unit: &str) -> Value {
    json!({ "value": value, "unit": unit, "text": quantity_text(value, unit) })
}

/// A length in millimetres, as [`quantity`] gives it.
pub fn mm(value: f64) -> Value {
    quantity(value, "mm")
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
    let mut latest_release_by_result: std::collections::HashMap<
        &Digest,
        (usize, &super::records::Release),
    > = std::collections::HashMap::with_capacity(env.state.jobs.releases.len());
    for (idx, release) in env.state.jobs.releases.iter().enumerate() {
        latest_release_by_result.insert(&release.result, (idx, release));
    }
    let mut jobs = Vec::with_capacity(env.state.jobs.jobs.len());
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
        let released = result.and_then(|(id, _)| {
            latest_release_by_result
                .get(id)
                .map(|(_, release)| *release)
        });
        let (state, state_text) = match (result, released) {
            (Some(_), Some(release)) => (
                "released",
                format!("Released {} by {}", rfc3339(release.at_ms), release.by),
            ),
            (Some((_, found)), None) => {
                let (word, text) = state_text(&found.content);
                (word, text)
            }
            (None, _) => ("imported", "Imported; not run yet".to_owned()),
        };
        // The latest export of any result of this job.
        let latest_release = record
            .results
            .iter()
            .filter_map(|id| latest_release_by_result.get(id).copied())
            .max_by_key(|(idx, _)| *idx)
            .map(|(_, found)| {
                json!({"result": found.result, "release": found.release,
                       "at_ms": found.at_ms, "at": rfc3339(found.at_ms), "by": found.by})
            });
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
            "latest_release": latest_release,
        }));
    }
    Ok(ToolResult::success(format!("{} job(s).", jobs.len())).meta("jobs", jobs))
}

/// `job.show`: the declaration of one version, its versions and its results.
pub fn show(env: &ReadEnv, job: &JobId, version: Option<&Digest>) -> Result<ToolResult> {
    let record = env.state.jobs.job(job)?;
    let found = record.chosen(job, version)?;
    let summary: ManifestSummary = env.read(&found.summary)?;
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
        let said = spec.centre_cutting.or_else(|| {
            let (shop, assembly) = library?;
            shop.tooling
                .cutter(&assembly.spec.cutter)
                .ok()?
                .spec
                .centre_cutting
        });
        if let Some(said) = said {
            row.insert("centre_cutting".into(), json!(said));
        }
        tools.push(Value::Object(row));
    }
    let versions: Vec<Value> = record
        .versions
        .iter()
        .enumerate()
        .map(|(index, v)| {
            json!({
                "version": v.version,
                "revision": v.revision,
                "machine": v.machine,
                "library_tools": v.library_tools,
                "by": v.by,
                "at_ms": v.at_ms,
                "latest": index + 1 == record.versions.len(),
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
        record.number(&found.version).unwrap_or_default(),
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
    let mut summary: Value = env.read(&content.summary)?;
    let details = summary
        .pointer("/reports/finding_details")
        .unwrap_or(&Value::Null);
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
            let stopped = content.stopped.as_ref().filter(|s| s.stage == stage.stage);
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
                "text": stopped.map(|s| super::plain::shown(&s.error)),
                "engine_text": stopped.map(|s| s.error.as_str()),
                "digest": if stage.done { digest } else { None },
                "output": stage.output,
            })
        })
        .collect();
    let mut acceptances_by_finding: std::collections::HashMap<
        &Digest,
        &super::records::Acceptance,
    > = std::collections::HashMap::new();
    for acceptance in &env.state.jobs.acceptances {
        if acceptance.manifest == content.manifest {
            acceptances_by_finding.insert(&acceptance.finding, acceptance);
        }
    }
    let findings: Vec<Value> = content
        .findings
        .iter()
        .map(|finding| {
            // Whether this finding is open to acceptance on the record alone;
            // who may accept is the `accept_finding` entry of `allowed`.
            let acceptable = env.state.jobs.acceptable(id, &finding.id);
            json!({
                "acceptable": acceptable.is_ok(),
                "acceptable_text": acceptable.err().map(|error| error.to_string()),
                "id": finding.id,
                "stage": finding.stage,
                "severity": finding.severity,
                "code": finding.code,
                "operation": finding.operation,
                "move_index": finding.move_index,
                "detail": details.get(finding.id.as_str()).cloned().unwrap_or(Value::Null),
                "acceptance": acceptances_by_finding.get(&finding.id).map(|found| json!({
                    "by": found.by,
                    "at_ms": found.at_ms,
                    "reason": found.reason,
                    "result": found.result,
                })),
                "cannot_accept": finding.severity == "uncertain",
                "cannot_accept_text": (finding.severity == "uncertain").then_some(
                    "An uncertain finding cannot be accepted. Change the job so it does not arise."
                ),
            })
        })
        .collect();
    // The summary is not needed after this, so its parts move into the answer.
    let operations = summary.get_mut("operations").map_or(json!([]), Value::take);
    let reports = summary.get_mut("reports").map_or(Value::Null, Value::take);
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
            "metal": work.metal,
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
    let qualification = qualification_value(env, id, content)?;
    let allowed = allowed_actions(env, id, content, &qualification);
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
        .meta("operations", operations)
        .meta("reports", reports)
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
        .meta("approvals", approvals_value(env, content)?)
        .meta("qualification", qualification)
        .meta("releases", super::release_gate::releases_value(env, id))
        .meta("allowed", allowed);
    for artifact in content.artifacts() {
        if !result.artifacts.contains(artifact) {
            result.artifacts.push(artifact.clone());
        }
    }
    Ok(result)
}

/// Every approval of a result's manifest and program, oldest first, each
/// with whether it counts now and why not.
pub(crate) fn approvals_value(env: &ReadEnv, content: &PipelineResult) -> Result<Value> {
    Ok(approval::judged(env.state, content)?
        .into_iter()
        .map(|found| {
            let given = found.approval;
            json!({"by": given.by, "at_ms": given.at_ms, "result": given.result,
                   "withdrawn": given.withdrawn,
                   "counts": found.why_not.is_none(), "why_not": found.why_not})
        })
        .collect())
}

/// The qualification steps recorded for a result's shop machine, machine
/// profile and post: what they are keyed to, each step, and the next.
pub(crate) fn qualification_value(
    env: &ReadEnv,
    id: &Digest,
    content: &PipelineResult,
) -> Result<Value> {
    if env.state.jobs.machine_of(content)?.is_none() {
        return Ok(json!({
            "status": "no_machine",
            "status_text": "The job names no shop machine (a bare manifest), so there is no machine to qualify",
        }));
    }
    let Some(cam) = env.cam else {
        return Ok(json!({
            "status": "unknown",
            "status_text": "This hub has no CAM engine, so the machine profile cannot be read",
        }));
    };
    let steps = QualifiedEnv {
        state: env.state,
        cam,
        artifact: env.artifact,
    };
    // A manifest the engine cannot read leaves the rest of the read standing.
    let found = match (env.artifact)(&content.manifest)
        .and_then(|bytes| qualified::qualified(&steps, content, &bytes))
    {
        Ok(found) => found,
        Err(error) => {
            return Ok(json!({
                "status": "unknown",
                "status_text": format!("The machine profile of this result's manifest cannot be read: {error}"),
            }))
        }
    };
    let steps: Vec<Value> = QUALIFICATION_STEPS
        .iter()
        .enumerate()
        .map(|(index, title)| {
            let number = index as u8 + 1;
            let found = found.steps.iter().find(|step| step.step == number);
            json!({
                "step": number,
                "title": title,
                "recorded": found.is_some(),
                "by": found.map(|step| &step.by),
                "at_ms": found.map(|step| step.at_ms),
                "evidence": found.map(|step| &step.evidence),
                "note": found.and_then(|step| step.note.as_ref()),
            })
        })
        .collect();
    let next = found.next_step();
    // The program saved for the next step, when that step runs one.
    let export = next.and_then(|step| env.state.jobs.exported_for(id, step).next_back());
    Ok(json!({
        "status": if next.is_none() { "qualified" } else { "incomplete" },
        "status_text": match next {
            None => "All four steps are recorded for this shop machine, profile, post and controller settings".to_owned(),
            Some(step) => format!("{} of 4 steps recorded; step {step} is next", step - 1),
        },
        "key": found.key,
        "steps": steps,
        "next_step": next,
        // The program saved from this result for the next step, if any.
        "exported": export.map(|found| json!({
            "step": found.step, "file": found.file, "sheet": found.sheet,
            "by": found.by, "at_ms": found.at_ms,
        })),
        // Why steps recorded for the same profile and post were left out.
        "not_counted_text": found.differences_text(),
    }))
}

pub(crate) fn action(name: &str, refusal: Option<String>) -> Value {
    json!({"action": name, "allowed": refusal.is_none(), "reason": refusal})
}

/// The actions the hub would accept now from this reader, each with the
/// reason when not.
pub(crate) fn allowed_actions(
    env: &ReadEnv,
    id: &Digest,
    content: &PipelineResult,
    qualification: &Value,
) -> Value {
    let named = env.state.products.sourcing.is_approver(env.actor);
    let person = |act: &str| (!named).then(|| not_named_text(env.actor, act));
    let accept = person(ACCEPT_FINDING).or_else(|| {
        let total = content.finding_counts.total();
        if total > content.findings.len() as u64 {
            Some(format!(
                "The result has {total} findings and records only the first {MAX_RECORDED_FINDINGS}, so they cannot be accepted one by one"
            ))
        } else if content
            .findings
            .iter()
            .any(|row| env.state.jobs.acceptable(id, &row.id).is_ok())
        {
            None
        } else {
            Some("No finding of this result is open to acceptance: there are none, or each is accepted already or uncertain".to_owned())
        }
    });
    // Done already, so the app hides it: this reader approved, or every step is recorded.
    let approved = approval::counted(env.state, content)
        .is_ok_and(|given| given.iter().any(|found| &found.by == env.actor));
    let qualified = qualification["status"].as_str() == Some("qualified");
    let approve =
        person(APPROVE_RELEASE).or_else(|| match (&content.stopped, &content.digests.program) {
            (Some(stopped), _) => Some(format!(
                "The result stopped at {}, so it has no program to approve",
                stopped.stage.as_str()
            )),
            (None, None) => Some("The result has no program to approve".to_owned()),
            (None, Some(_)) => approved.then(|| {
                format!(
                    "{} has already approved this manifest and program",
                    env.actor
                )
            }),
        });
    let standing = content.digests.program.as_ref().is_some_and(|program| {
        let mut all = env
            .state
            .jobs
            .standing_approvals(&content.manifest, program);
        all.next().is_some()
    });
    let withdraw = person(WITHDRAW_APPROVAL)
        .or_else(|| (!standing).then(|| "There is no approval to take back".to_owned()));
    let qualify = person(RECORD_QUALIFICATION).or_else(|| {
        if qualified {
            Some("All four steps are recorded".to_owned())
        } else if qualification["status"].as_str() == Some("incomplete") {
            match qualification["next_step"].as_u64() {
                Some(step @ (2 | 3)) if qualification["exported"].is_null() => Some(format!(
                    "Step {step} is run from the program: save the program for step {step} from this result first"
                )),
                _ => None,
            }
        } else {
            qualification["status_text"].as_str().map(str::to_owned)
        }
    });
    // A named person's act, with whether it has nothing left to do.
    let by_person = |name: &str, refusal: Option<String>, done: bool| {
        let mut entry = action(name, refusal);
        entry["done"] = json!(done);
        entry
    };
    let mut qualify = by_person("qualify", qualify, qualified);
    qualify["step"] = qualification["next_step"].clone();
    json!([
        action("run", None),
        action("recheck", None),
        by_person("accept_finding", accept, false),
        by_person("approve", approve, approved),
        by_person("withdraw_approval", withdraw, !standing),
        qualify,
    ])
}

#[cfg(test)]
mod tests {
    use super::quantity_text;

    #[test]
    fn a_value_a_hair_below_zero_reads_as_zero() {
        assert_eq!(quantity_text(-0.0, "mm"), "0 mm");
        assert_eq!(quantity_text(-0.0004, "mm"), "0 mm");
        assert_eq!(quantity_text(-0.5, "mm"), "-0.5 mm");
    }
}
