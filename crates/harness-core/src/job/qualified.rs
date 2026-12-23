//! Which recorded qualification steps count for a job.
//!
//! A step is evidence about one shop machine with one machine profile, post
//! and set of controller settings, and one spindle nose outline. The key a
//! step is recorded under holds a digest of the last two, so a job file that
//! names the same profile and post but changes, say, tool length
//! compensation or the rapid motion does not inherit the steps. A step
//! recorded before the key held them counts only for a job whose settings are
//! those of the step's own result, which the hub reads again to compare.

use serde_json::Value;

use super::engine::CamEngine;
use super::records::{PipelineResult, QualificationKey, QualificationStep};
use super::{JobFile, QUALIFICATION_STEPS};
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::Digest;
use crate::state::TenantState;

/// What reading the steps needs: the tenant's records, the engine and the
/// tenant's stored artifacts.
pub struct QualifiedEnv<'a> {
    pub state: &'a TenantState,
    pub cam: &'a dyn CamEngine,
    pub artifact: &'a dyn Fn(&Digest) -> Result<Vec<u8>>,
}

/// The steps that count for one job, and why others with the same profile
/// and post do not.
pub struct Qualified<'a> {
    pub key: QualificationKey,
    /// The counted steps in order from step 1, with none left out between.
    pub steps: Vec<&'a QualificationStep>,
    /// Each setting in which a step with the same profile and post differs.
    pub differences: Vec<String>,
}

impl Qualified<'_> {
    /// The next step to record, or none when all four count.
    pub fn next_step(&self) -> Option<u8> {
        (self.steps.len() < QUALIFICATION_STEPS.len()).then_some(self.steps.len() as u8 + 1)
    }

    /// Why recorded steps do not count, in the hub's words; none when no
    /// step was left out.
    pub fn differences_text(&self) -> Option<String> {
        (!self.differences.is_empty()).then(|| {
            format!(
                "Steps recorded for the same profile and post do not count, because what the machine was qualified with differs: {}.",
                self.differences.join("; ")
            )
        })
    }
}

/// The digest of a job file's spindle nose outline, or none when it gives none.
pub fn nose_digest(file: &JobFile) -> Result<Option<Digest>> {
    file.spindle_nose
        .as_ref()
        .map(|nose| {
            let points: Vec<[f64; 2]> = nose
                .profile
                .iter()
                .map(|point| [point.z_mm, point.radius_mm])
                .collect();
            canonical::digest(&points)
        })
        .transpose()
}

/// The full key of a result: its job's shop machine, what the engine reads
/// from its stored manifest, and its job file's spindle nose outline.
fn full_key(
    env: &QualifiedEnv,
    content: &PipelineResult,
    manifest: &[u8],
) -> Result<QualificationKey> {
    let machine = env.state.jobs.shop_machine(content)?.to_owned();
    let file = JobFile::parse(&(env.artifact)(&content.version)?)?;
    Ok(QualificationKey::new(
        machine,
        env.cam.profile(manifest)?,
        nose_digest(&file)?,
    ))
}

/// The steps that count for `content`, whose resolved manifest is `manifest`.
/// Refused for a job that names no shop machine.
pub fn qualified<'a>(
    env: &QualifiedEnv<'a>,
    content: &PipelineResult,
    manifest: &[u8],
) -> Result<Qualified<'a>> {
    let key = full_key(env, content, manifest)?;
    let mut steps: Vec<&QualificationStep> = Vec::new();
    let mut differences = Vec::new();
    let jobs = &env.state.jobs;
    for step in &jobs.qualifications {
        if !step.key.same_profile(&key) {
            continue;
        }
        let counts = if step.key.has_settings() {
            step.key.covers(&key)
        } else {
            // A step from before the key held the settings: those of its own
            // result decide. One whose files cannot be read shows nothing.
            let own = &jobs.result(&step.result)?.content;
            (own.manifest == content.manifest && own.version == content.version)
                || (env.artifact)(&own.manifest)
                    .and_then(|bytes| full_key(env, own, &bytes))
                    .is_ok_and(|own| own.covers(&key))
        };
        if !counts {
            for difference in differs(env, step, content, manifest) {
                if !differences.contains(&difference) {
                    differences.push(difference);
                }
            }
        } else if usize::from(step.step) == steps.len() + 1 {
            // In the order they were recorded, so a step never counts before
            // the one it follows.
            steps.push(step);
        }
    }
    Ok(Qualified {
        key,
        steps,
        differences,
    })
}

/// A controller setting's name for people.
fn setting_words(key: &str) -> String {
    match key {
        "use_tool_length_comp" => "tool length compensation".to_owned(),
        "safe_retract_machine_z_mm" => "safe retract height".to_owned(),
        other => other.replace('_', " "),
    }
}

/// A setting's value as people read it; one left out is not a guess at its
/// default.
fn setting_value(value: &Value) -> String {
    match value {
        Value::Null => "not given".to_owned(),
        Value::Bool(true) => "used".to_owned(),
        Value::Bool(false) => "not used".to_owned(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// What differs between the settings a step was recorded with and a job's.
fn differs(
    env: &QualifiedEnv,
    step: &QualificationStep,
    content: &PipelineResult,
    manifest: &[u8],
) -> Vec<String> {
    let read = || -> Result<Vec<String>> {
        let own = &env.state.jobs.result(&step.result)?.content;
        let dialect = |bytes: &[u8]| -> Result<Value> {
            Ok(serde_json::from_slice::<Value>(bytes)?["dialect"].take())
        };
        let (theirs, ours) = (
            dialect(&(env.artifact)(&own.manifest)?)?,
            dialect(manifest)?,
        );
        let keys: std::collections::BTreeSet<&String> = [&theirs, &ours]
            .into_iter()
            .filter_map(Value::as_object)
            .flat_map(|object| object.keys())
            .collect();
        let mut out: Vec<String> = keys
            .into_iter()
            .filter(|key| *key != "work_coordinate_code" && theirs[*key] != ours[*key])
            .map(|key| {
                format!(
                    "{} ({} there, {} here)",
                    setting_words(key),
                    setting_value(&theirs[key]),
                    setting_value(&ours[key])
                )
            })
            .collect();
        let nose = |version: &Digest| -> Result<Option<Digest>> {
            nose_digest(&JobFile::parse(&(env.artifact)(version)?)?)
        };
        if nose(&own.version)? != nose(&content.version)? {
            out.push("spindle nose outline".to_owned());
        }
        Ok(out)
    };
    match read() {
        Ok(found) if !found.is_empty() => found,
        _ => vec!["controller settings or spindle nose outline".to_owned()],
    }
}

/// Refuses a step that cannot be recorded next, given the steps that count.
pub fn check_next(qualified: &Qualified, step: u8) -> Result<()> {
    let refuse = |reason: String| Err(Error::invalid("qualification step", reason));
    if qualified.steps.iter().any(|found| found.step == step) {
        return refuse(already_recorded(step, &qualified.key.machine));
    }
    match qualified.next_step() {
        Some(next) if step > next && usize::from(step) <= QUALIFICATION_STEPS.len() => {
            let mut reason = out_of_order(step, next);
            if let Some(why) = qualified.differences_text() {
                reason.push_str(&format!(". {}", why.trim_end_matches('.')));
            }
            refuse(reason)
        }
        _ => Ok(()),
    }
}

pub(super) fn already_recorded(step: u8, machine: &str) -> String {
    format!("step {step} is already recorded for {machine} with this profile and post")
}

pub(super) fn out_of_order(step: u8, next: u8) -> String {
    format!(
        "step {step} cannot be recorded before step {next}; the steps are recorded in order, 1 to 4"
    )
}
