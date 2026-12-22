//! Machine setups: what a job file must say about a shop machine (the
//! machine profile with its id and version, the spindle limits, the
//! controller dialect and the spindle nose outline), declared once in the
//! shop from a template the hub ships, so the first job on a machine does
//! not have to be imported as a file.
//!
//! A setup is a record of the shop tenant, declared by `job.declare_setup`
//! and never changed: a changed setup is a new id. The person types only
//! what the template cannot know; the hub's form (`job.setup_form`) sends
//! every field, unit, limit, default and word. The job editor offers the
//! declared setups and composes the same `lightspeed-job-1` file from them
//! as from a job version already imported, so import, run, gate and the
//! qualification key cannot tell the two apart. See
//! `docs/22-job-editor.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::editor::{
    choice, entered, fact, numbers_as_floats, typed_number, unknown_section_keys, with_fills, word,
    Choice, Column, Fact, Field, Finding, Reader, Rows, Section,
};
use super::reads::quantity_text;
use super::NosePoint;
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, SetupId, TenantId};
use crate::research::Number;
use crate::result::ToolResult;
use crate::shop::MachineProfile as ShopMachine;
use crate::state::{TenantState, MAX_STATEMENT_LEN};

/// The `format` word of a setup draft.
pub const SETUP_DRAFT_FORMAT: &str = "lightspeed-setup-draft-1";
/// The largest setup draft file `lsh` reads.
pub const MAX_SETUP_DRAFT_BYTES: usize = 64 * 1024;
/// The most points a spindle nose outline may have.
pub const MAX_NOSE_POINTS: usize = 64;
/// The refusal when a setup draft that is not ready is declared.
pub const NOT_READY: &str = "The setup is not ready to declare, so nothing was declared.";
/// What to do about it.
pub const NOT_READY_HINT: &str =
    "Fix each problem shown against its field, then declare the setup again.";

// The hub's ranges for a plausible machine. They catch typing mistakes only,
// and are checked on write, never on replay, so they may change.
const MAX_TRAVEL_MM: f64 = 10_000.0;
const MAX_RATE_MM_MIN: f64 = 200_000.0;
const MAX_ACCEL_MM_S2: f64 = 50_000.0;
const MAX_RPM: f64 = 200_000.0;
const MAX_POWER_KW: f64 = 1000.0;
const MAX_TORQUE_NM: f64 = 10_000.0;
const MAX_NOSE_MM: f64 = 1000.0;

/// One linear axis a template fixes: its name, the moving side as the job
/// file spells it (none for the head), its direction, and the hub's words.
pub struct TemplateAxis {
    pub name: &'static str,
    pub side: Option<&'static str>,
    pub direction: [f64; 3],
    pub words: &'static str,
}

/// A setup template the hub ships. Templates are only added: a changed
/// template is a new version, so a stored setup always names one the hub
/// still knows.
pub struct Template {
    pub id: &'static str,
    pub version: u32,
    pub title: &'static str,
    pub detail: &'static str,
    pub axes: [TemplateAxis; 3],
    pub tool_axis: [f64; 3],
    pub dialect_id: &'static str,
    pub family: &'static str,
    pub family_title: &'static str,
    pub post_version: &'static str,
    pub rotary_decimals: u8,
    pub use_tool_length_comp: bool,
}

/// Every template the hub ships, in the order it offers them.
pub const TEMPLATES: &[Template] = &[
    vmc_3_axis(1, "0.1.0", VMC_DETAIL_1),
    // The program cancels the tool length offset on every G53 retract and
    // turns it on again after it.
    vmc_3_axis(2, "0.2.0", VMC_DETAIL_2),
];

const VMC_DETAIL_1: &str = "X, Y and Z move the tool relative to the work; fits table-moving mills and gantry routers; the work coordinate is chosen per job; post 0.1.0";
const VMC_DETAIL_2: &str = "X, Y and Z move the tool relative to the work; fits table-moving mills and gantry routers; the work coordinate is chosen per job; post 0.2.0";

/// The 3-axis vertical mill, as each version of its template has it.
const fn vmc_3_axis(version: u32, post_version: &'static str, detail: &'static str) -> Template {
    Template {
        id: "vmc-3-axis-iso",
        version,
        title: "3-axis vertical mill, ISO RS-274 (G-code) controller",
        detail,
        axes: [
            TemplateAxis {
                name: "X",
                side: Some("table"),
                direction: [-1.0, 0.0, 0.0],
                words: "+X moves the tool to the right relative to the work (stored as the table moving, direction (-1, 0, 0))",
            },
            TemplateAxis {
                name: "Y",
                side: Some("table"),
                direction: [0.0, -1.0, 0.0],
                words: "+Y moves the tool away from the operator relative to the work (stored as the table moving, direction (0, -1, 0))",
            },
            TemplateAxis {
                name: "Z",
                side: None,
                direction: [0.0, 0.0, 1.0],
                words: "+Z moves the tool up, away from the work (stored as the head moving, direction (0, 0, 1))",
            },
        ],
        tool_axis: [0.0, 0.0, 1.0],
        dialect_id: "iso-rs274-g54",
        family: "iso_rs274",
        family_title: "ISO RS-274 (iso_rs274)",
        post_version,
        rotary_decimals: 4,
        use_tool_length_comp: true,
    }
}

/// The templates a new setup may use: the newest version of each. An older
/// version stays in [`TEMPLATES`] so that the setups made from it replay.
pub fn offered_templates() -> Vec<&'static Template> {
    TEMPLATES
        .iter()
        .filter(|t| {
            !TEMPLATES
                .iter()
                .any(|other| other.id == t.id && other.version > t.version)
        })
        .collect()
}

/// The template of a stored setup, when the hub ships it.
pub fn template(id: &str, version: u32) -> Option<&'static Template> {
    TEMPLATES
        .iter()
        .find(|t| t.id == id && t.version == version)
}

/// The spindle limits of a setup: harness-cam's `SpindleLimits`, which
/// `harness-core` cannot name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupSpindleLimits {
    pub min_rpm: Number,
    pub max_rpm: Number,
    pub max_power_kw: Number,
    pub max_torque_nm: Number,
}

/// The controller dialect of a setup: harness-cam's `ControllerDialect`
/// without the work coordinate, which each job chooses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupDialect {
    pub dialect_id: String,
    pub family: String,
    pub post_version: String,
    pub linear_decimals: u8,
    pub rotary_decimals: u8,
    pub feed_decimals: u8,
    pub spindle_decimals: u8,
    pub use_tool_length_comp: bool,
    /// The machine Z position, in the frame of the travel, that the post
    /// retracts the spindle to with `G53 G49 G00 Z` before a spindle stop, a tool
    /// length cancel, a tool change and the program end. Every setup declared
    /// now has it; one declared before it was asked for has none, still
    /// replays, and its jobs are refused at compile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_retract_machine_z_mm: Option<Number>,
}

/// The safe retract height's key in the setup form.
const SAFE_Z_KEY: &str = "safe_retract_z";

/// How a setup's controller is taken to move rapids. A setup does not say:
/// the engine then reads each axis as moving at its own rate, the safe
/// reading.
pub(crate) const RAPID_MOVES: &str =
    "Each axis at its own rate: each rapid is checked over the whole box between its ends";

/// A machine setup in full, as a job file carries it, apart from the work
/// coordinate. The profile is kept as the JSON the digest is taken over, so
/// a later change to the engine's types cannot move a stored digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupSpec {
    pub template: String,
    pub template_version: u32,
    pub machine_profile_id: String,
    pub machine_profile_version: String,
    pub machine_profile: Value,
    pub spindle_limits: SetupSpindleLimits,
    pub dialect: SetupDialect,
    pub spindle_nose_mm: Vec<NosePoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl SetupSpec {
    /// The six parts a job file carries, keyed as the job editor reads them
    /// from an imported job version: the profile id and version, the
    /// profile, the spindle limits, the dialect without its work coordinate,
    /// and the spindle nose outline.
    pub fn job_value(&self) -> Result<Value> {
        Ok(json!({
            "machine_profile_id": self.machine_profile_id,
            "machine_profile_version": self.machine_profile_version,
            "machine_profile": self.machine_profile,
            "spindle_limits": serde_json::to_value(self.spindle_limits)?,
            "dialect": serde_json::to_value(&self.dialect)?,
            "spindle_nose_mm": serde_json::to_value(&self.spindle_nose_mm)?,
        }))
    }

    /// The six parts with every number read as a float: two setups with the
    /// same meaning give the same value.
    pub fn meaning(&self) -> Result<Value> {
        Ok(numbers_as_floats(&self.job_value()?))
    }

    fn axes(&self) -> Vec<&Value> {
        self.machine_profile
            .get("linear")
            .and_then(Value::as_array)
            .map(|axes| axes.iter().collect())
            .unwrap_or_default()
    }
}

/// A declared setup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupRecord {
    pub machine: String,
    /// The digest of the shop machine's record in force when it was declared.
    pub machine_record: Digest,
    pub digest: Digest,
    pub spec: SetupSpec,
    pub by: ActorId,
    pub at_ms: u64,
}

/// One problem of a setup, placed against a section and a field of the form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupProblem {
    pub section: &'static str,
    pub field: Option<String>,
    pub text: String,
}

fn problem(section: &'static str, field: Option<&str>, text: impl Into<String>) -> SetupProblem {
    SetupProblem {
        section,
        field: field.map(str::to_owned),
        text: text.into(),
    }
}

/// The first problem as the refusal of a declare.
pub fn refusal(problems: Vec<SetupProblem>) -> Result<()> {
    match problems.into_iter().next() {
        Some(found) => Err(Error::invalid("machine setup", found.text)),
        None => Ok(()),
    }
}

fn num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite())
}

/// Compile's identifier rule, as harness-cam's `check_identifier` has it.
fn identifier_ok(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && !value.starts_with('.')
}

fn identifier_text(label: &str) -> String {
    format!("The {label} must be 1 to 64 characters from A-Z, a-z, 0-9, '-', '_' and '.', not starting with a point.")
}

const LINEAR_DECIMALS: (u8, u8) = (3, 6);
const ROTARY_DECIMALS: (u8, u8) = (3, 6);
const FEED_DECIMALS: (u8, u8) = (1, 4);
const SPINDLE_DECIMALS: (u8, u8) = (0, 2);

/// The rules replay can check, beside the record's own: the template and
/// every value it fixes, the hub's structural check of the stored profile
/// (its copy of the parts of `MachineProfile::validate` a template setup can
/// break), compile's rules on identifiers, spindle limits and decimals, and
/// the nose outline. They hold on write and on replay.
pub fn structural(spec: &SetupSpec) -> Vec<SetupProblem> {
    let mut out = Vec::new();
    let Some(t) = template(&spec.template, spec.template_version) else {
        out.push(problem(
            "setup",
            Some("template"),
            format!(
                "Template {} version {} is not one the hub ships.",
                spec.template, spec.template_version
            ),
        ));
        return out;
    };
    let d = &spec.dialect;
    if d.dialect_id != t.dialect_id
        || d.family != t.family
        || d.post_version != t.post_version
        || d.rotary_decimals != t.rotary_decimals
        || d.use_tool_length_comp != t.use_tool_length_comp
    {
        out.push(problem(
            "controller",
            None,
            format!(
                "The controller of template {} version {} is {} post {}, family {}, rotary decimals {}, tool length compensation {}; this setup says otherwise.",
                t.id,
                t.version,
                t.dialect_id,
                t.post_version,
                t.family,
                t.rotary_decimals,
                if t.use_tool_length_comp { "used" } else { "not used" }
            ),
        ));
    }
    for (value, key, label) in [
        (&spec.machine_profile_id, "profile_id", "profile id"),
        (
            &spec.machine_profile_version,
            "profile_version",
            "profile version",
        ),
    ] {
        if !identifier_ok(value) {
            out.push(problem("profile", Some(key), identifier_text(label)));
        }
    }
    for (value, label) in [
        (&d.dialect_id, "dialect id"),
        (&d.post_version, "post version"),
    ] {
        if !identifier_ok(value) {
            out.push(problem("controller", None, identifier_text(label)));
        }
    }
    let limits = spec.spindle_limits;
    for (value, key, label) in [
        (limits.min_rpm, "min_rpm", "slowest speed"),
        (limits.max_rpm, "max_rpm", "fastest speed"),
        (limits.max_power_kw, "max_power_kw", "power"),
        (limits.max_torque_nm, "max_torque_nm", "torque"),
    ] {
        if value.get() <= 0.0 {
            out.push(problem(
                "spindle",
                Some(key),
                format!("The {label} must be more than 0."),
            ));
        }
    }
    if limits.min_rpm.get() > limits.max_rpm.get() {
        out.push(problem(
            "spindle",
            Some("min_rpm"),
            format!(
                "The slowest speed, {} rpm, is more than the fastest, {} rpm.",
                word(limits.min_rpm.get()),
                word(limits.max_rpm.get())
            ),
        ));
    }
    for (value, (low, high), key, label) in [
        (
            d.linear_decimals,
            LINEAR_DECIMALS,
            "linear_decimals",
            "linear decimals",
        ),
        (
            d.rotary_decimals,
            ROTARY_DECIMALS,
            "rotary_decimals",
            "rotary decimals",
        ),
        (
            d.feed_decimals,
            FEED_DECIMALS,
            "feed_decimals",
            "feed decimals",
        ),
        (
            d.spindle_decimals,
            SPINDLE_DECIMALS,
            "spindle_decimals",
            "spindle decimals",
        ),
    ] {
        if !(low..=high).contains(&value) {
            // Rotary decimals are the template's; the others are typed.
            let field = (key != "rotary_decimals").then_some(key);
            out.push(problem(
                "controller",
                field,
                format!("The {label} must be from {low} to {high}."),
            ));
        }
    }
    out.extend(profile_structure(spec, t));
    out.extend(nose_structure(&spec.spindle_nose_mm));
    out
}

/// The stored profile's own shape: exactly the keys the job file spells,
/// every value the template fixes, and the parts of the kinematics' rules a
/// template setup can break.
fn profile_structure(spec: &SetupSpec, t: &Template) -> Vec<SetupProblem> {
    let mut out = Vec::new();
    let profile = &spec.machine_profile;
    let Some(object) = profile.as_object() else {
        out.push(problem(
            "axes",
            None,
            "The machine profile is not an object.",
        ));
        return out;
    };
    let keys: Vec<&str> = object.keys().map(String::as_str).collect();
    let expected = [
        "linear",
        "pole_cone_deg",
        "rotary",
        "spindle_nose_mm",
        "tool_axis",
    ];
    if keys != expected {
        out.push(problem(
            "axes",
            None,
            format!(
                "The machine profile has the keys {}; a setup of template {} has {}.",
                keys.join(", "),
                t.id,
                expected.join(", ")
            ),
        ));
        return out;
    }
    if profile.get("rotary") != Some(&json!([]))
        || profile.get("pole_cone_deg") != Some(&Value::Null)
    {
        out.push(problem(
            "axes",
            None,
            format!(
                "Template {} version {} has no rotary axis and no pole cone; this setup says otherwise.",
                t.id, t.version
            ),
        ));
    }
    if numbers_as_floats(&profile["tool_axis"]) != numbers_as_floats(&json!(t.tool_axis)) {
        out.push(problem(
            "axes",
            None,
            format!(
                "The tool axis of template {} version {} is (0, 0, 1); this setup says otherwise.",
                t.id, t.version
            ),
        ));
    }
    let gauge = profile["spindle_nose_mm"].as_array();
    match gauge {
        Some(point) if point.len() == 3 => {
            for (index, axis) in AXIS_NAMES.iter().enumerate() {
                if num(point.get(index)).is_none() {
                    out.push(problem(
                        "spindle",
                        Some(&format!("gauge_{}", axis.to_lowercase())),
                        "The gauge line point must be a finite number on every axis.",
                    ));
                }
            }
        }
        _ => out.push(problem(
            "spindle",
            Some("gauge_x"),
            "The gauge line point must have three numbers, X, Y and Z.",
        )),
    }
    let axes = profile["linear"].as_array();
    let Some(axes) = axes.filter(|a| a.len() == 3) else {
        out.push(problem(
            "axes",
            None,
            format!(
                "Template {} has three linear axes, X, Y and Z; this setup does not.",
                t.id
            ),
        ));
        return out;
    };
    for (axis, fixed) in axes.iter().zip(&t.axes) {
        let key = fixed.name.to_lowercase();
        let field = |what: &str| format!("{key}_{what}");
        let Some(object) = axis.as_object() else {
            out.push(problem(
                "axes",
                None,
                format!("Axis {} is not an object.", fixed.name),
            ));
            continue;
        };
        let mut allowed = vec!["direction", "max_accel", "max_rate", "name", "travel_mm"];
        if fixed.side.is_some() {
            allowed.push("side");
            allowed.sort_unstable();
        }
        let keys: Vec<&str> = object.keys().map(String::as_str).collect();
        if keys != allowed {
            out.push(problem(
                "axes",
                None,
                format!(
                    "Axis {} has the keys {}; template {} gives it {}.",
                    fixed.name,
                    keys.join(", "),
                    t.id,
                    allowed.join(", ")
                ),
            ));
            continue;
        }
        let side = object.get("side").and_then(Value::as_str);
        if object.get("name").and_then(Value::as_str) != Some(fixed.name)
            || side != fixed.side
            || numbers_as_floats(&axis["direction"]) != numbers_as_floats(&json!(fixed.direction))
        {
            out.push(problem(
                "axes",
                None,
                format!(
                    "The {} axis of template {} version {} moves the {} in direction ({}); this setup says otherwise.",
                    fixed.name,
                    t.id,
                    t.version,
                    fixed.side.unwrap_or("head"),
                    fixed.direction.map(word).join(", ")
                ),
            ));
        }
        let travel = &axis["travel_mm"];
        let travel_keys: Vec<&str> = travel
            .as_object()
            .map(|o| o.keys().map(String::as_str).collect())
            .unwrap_or_default();
        let (min, max, margin) = (
            num(travel.get("min")),
            num(travel.get("max")),
            num(travel.get("margin")),
        );
        match (min, max, margin) {
            (Some(min), Some(max), Some(margin)) if travel_keys == ["margin", "max", "min"] => {
                if min >= max {
                    out.push(problem(
                        "axes",
                        Some(&field("min")),
                        format!(
                            "{} travel from {} mm must be less than travel to {} mm.",
                            fixed.name,
                            word(min),
                            word(max)
                        ),
                    ));
                } else if margin < 0.0 || margin >= (max - min) / 2.0 {
                    out.push(problem(
                        "axes",
                        Some(&field("margin")),
                        format!(
                            "The {} margin must be from 0 to less than half the travel, {} mm.",
                            fixed.name,
                            word((max - min) / 2.0)
                        ),
                    ));
                }
            }
            _ => out.push(problem(
                "axes",
                Some(&field("min")),
                format!(
                    "{} travel must have a finite from, to and margin, in mm.",
                    fixed.name
                ),
            )),
        }
        if !num(axis.get("max_rate")).is_some_and(|rate| rate > 0.0) {
            out.push(problem(
                "axes",
                Some(&field("rate")),
                format!(
                    "The fastest rate of {} must be a number more than 0.",
                    fixed.name
                ),
            ));
        }
        let accel = &axis["max_accel"];
        if !accel.is_null() && !num(Some(accel)).is_some_and(|a| a > 0.0) {
            out.push(problem(
                "axes",
                Some(&field("accel")),
                format!(
                    "The acceleration of {} must be more than 0, or left blank.",
                    fixed.name
                ),
            ));
        }
    }
    out
}

/// The nose outline as the tool library and the import need it: at least
/// two points, the first at the gauge line, heights never falling, the last
/// above the first, and no negative radius.
fn nose_structure(points: &[NosePoint]) -> Vec<SetupProblem> {
    let mut out = Vec::new();
    let place = |text: String| problem("nose", Some("rows"), text);
    if points.len() < 2 {
        out.push(place(
            "The spindle nose outline needs at least 2 points.".to_owned(),
        ));
        return out;
    }
    if points[0].z_mm.get() != 0.0 {
        out.push(place(
            "The spindle nose outline must start at height 0, the gauge line.".to_owned(),
        ));
    }
    for (index, pair) in points.windows(2).enumerate() {
        if pair[1].z_mm.get() < pair[0].z_mm.get() {
            out.push(place(format!(
                "Point {} is lower than point {}: heights never fall along the outline.",
                index + 2,
                index + 1
            )));
        }
    }
    if points[points.len() - 1].z_mm.get() <= points[0].z_mm.get() {
        out.push(place(
            "The last point of the spindle nose outline must be above the gauge line.".to_owned(),
        ));
    }
    for (index, point) in points.iter().enumerate() {
        if point.radius_mm.get() < 0.0 {
            out.push(place(format!(
                "The radius of point {} cannot be below 0.",
                index + 1
            )));
        }
    }
    out
}

/// The hub's ranges, on write only: a later change to them must not stop an
/// old record replaying.
pub fn ranges(spec: &SetupSpec) -> Vec<SetupProblem> {
    let mut out = Vec::new();
    for (index, axis) in spec.axes().into_iter().enumerate() {
        let name = AXIS_NAMES.get(index).copied().unwrap_or("?");
        let key = name.to_lowercase();
        let travel = &axis["travel_mm"];
        for (which, label) in [("min", "travel from"), ("max", "travel to")] {
            if num(travel.get(which)).is_some_and(|v| v.abs() > MAX_TRAVEL_MM) {
                out.push(problem(
                    "axes",
                    Some(&format!("{key}_{which}")),
                    format!(
                        "{name} {label} must be from -{} to {} mm.",
                        word(MAX_TRAVEL_MM),
                        word(MAX_TRAVEL_MM)
                    ),
                ));
            }
        }
        if num(axis.get("max_rate")).is_some_and(|v| v > MAX_RATE_MM_MIN) {
            out.push(problem(
                "axes",
                Some(&format!("{key}_rate")),
                format!(
                    "The fastest rate of {name} must be at most {} mm/min.",
                    word(MAX_RATE_MM_MIN)
                ),
            ));
        }
        if num(axis.get("max_accel")).is_some_and(|v| v > MAX_ACCEL_MM_S2) {
            out.push(problem(
                "axes",
                Some(&format!("{key}_accel")),
                format!(
                    "The acceleration of {name} must be at most {} mm/s².",
                    word(MAX_ACCEL_MM_S2)
                ),
            ));
        }
    }
    let limits = spec.spindle_limits;
    for (value, max, key, label, unit) in [
        (limits.min_rpm, MAX_RPM, "min_rpm", "slowest speed", "rpm"),
        (limits.max_rpm, MAX_RPM, "max_rpm", "fastest speed", "rpm"),
        (
            limits.max_power_kw,
            MAX_POWER_KW,
            "max_power_kw",
            "power",
            "kW",
        ),
        (
            limits.max_torque_nm,
            MAX_TORQUE_NM,
            "max_torque_nm",
            "torque",
            "N·m",
        ),
    ] {
        if value.get() > max {
            out.push(problem(
                "spindle",
                Some(key),
                format!("The {label} must be at most {} {unit}.", word(max)),
            ));
        }
    }
    if let Some(point) = spec.machine_profile["spindle_nose_mm"].as_array() {
        for (index, axis) in AXIS_NAMES.iter().enumerate() {
            if num(point.get(index)).is_some_and(|v| v.abs() > MAX_TRAVEL_MM) {
                out.push(problem(
                    "spindle",
                    Some(&format!("gauge_{}", axis.to_lowercase())),
                    format!(
                        "The gauge line point must be from -{} to {} mm on every axis.",
                        word(MAX_TRAVEL_MM),
                        word(MAX_TRAVEL_MM)
                    ),
                ));
            }
        }
    }
    let nose = &spec.spindle_nose_mm;
    if nose.len() > MAX_NOSE_POINTS {
        out.push(problem(
            "nose",
            Some("rows"),
            format!(
                "The spindle nose outline has {} points; at most {MAX_NOSE_POINTS} are allowed.",
                nose.len()
            ),
        ));
    }
    for (index, point) in nose.iter().enumerate() {
        // Below 0 is the structure's problem, said once there.
        if point.radius_mm.get() == 0.0 || point.radius_mm.get() > MAX_NOSE_MM {
            out.push(problem(
                "nose",
                Some("rows"),
                format!(
                    "The radius of point {} must be more than 0 and at most {} mm.",
                    index + 1,
                    word(MAX_NOSE_MM)
                ),
            ));
        }
        if point.z_mm.get() > MAX_NOSE_MM {
            out.push(problem(
                "nose",
                Some("rows"),
                format!(
                    "The height of point {} must be at most {} mm.",
                    index + 1,
                    word(MAX_NOSE_MM)
                ),
            ));
        }
    }
    out.extend(safe_retract_range(spec));
    if let Some(note) = &spec.note {
        if note.trim().is_empty() || note.len() > MAX_STATEMENT_LEN {
            out.push(problem(
                "setup",
                Some("note"),
                format!("The note must be 1 to {MAX_STATEMENT_LEN} bytes, or left out."),
            ));
        }
    }
    out
}

/// The safe retract height on write: given, inside the Z travel less its
/// margin, and written exactly at the linear decimals, as compile needs it.
fn safe_retract_range(spec: &SetupSpec) -> Vec<SetupProblem> {
    let on_field = |text: String| vec![problem("controller", Some(SAFE_Z_KEY), text)];
    let Some(z) = spec.dialect.safe_retract_machine_z_mm.map(Number::get) else {
        return on_field("The safe retract height is required.".to_owned());
    };
    let Some(travel) = spec.axes().get(2).map(|axis| &axis["travel_mm"]) else {
        return Vec::new();
    };
    let (Some(min), Some(max), Some(margin)) = (
        num(travel.get("min")),
        num(travel.get("max")),
        num(travel.get("margin")),
    ) else {
        return Vec::new();
    };
    let (low, high) = (min + margin, max - margin);
    if z < low || z > high {
        return on_field(format!(
            "The safe retract height must be inside the Z travel less its margin, {} to {} mm.",
            word(low),
            word(high)
        ));
    }
    let decimals = spec.dialect.linear_decimals;
    let scale = 10_f64.powi(i32::from(decimals));
    if (z * scale - (z * scale).round()).abs() > 1e-6 {
        return on_field(format!(
            "The safe retract height must have at most {decimals} decimals, the linear decimals."
        ));
    }
    Vec::new()
}

/// The rules a setup is declared under, in order: the structure, then the
/// hub's ranges, then, only when those hold, the kinematics' own check, so
/// one mistake is not reported twice.
pub fn write_checks(spec: &SetupSpec) -> Vec<SetupProblem> {
    let mut out = structural(spec);
    out.extend(ranges(spec));
    if out.is_empty() {
        out.extend(kinematics(spec));
    }
    out
}

/// The kinematics' own check of the profile, on write only.
pub fn kinematics(spec: &SetupSpec) -> Vec<SetupProblem> {
    let mut out = Vec::new();
    match harness_kinematics::MachineProfile::deserialize(&spec.machine_profile) {
        Ok(profile) => {
            if let Err(error) = profile.validate() {
                out.push(problem(
                    "axes",
                    None,
                    format!("The machine profile does not hold: {error}."),
                ));
            }
        }
        Err(error) => out.push(problem(
            "axes",
            None,
            format!("The machine profile does not read: {error}."),
        )),
    }
    out
}

/// Every check on write, then each axis span against the shop machine's
/// travel for the axes whose travel from and to have no problem already, so
/// one mistyped end of an axis is said once, on its field.
pub fn checks_against(spec: &SetupSpec, machine: &ShopMachine) -> Vec<SetupProblem> {
    let mut out = write_checks(spec);
    let spans = travel(spec, machine);
    for found in spans {
        let axis = found
            .field
            .as_deref()
            .and_then(|field| field.strip_suffix("_max"))
            .unwrap_or("");
        let ends = [format!("{axis}_min"), format!("{axis}_max")];
        if !out
            .iter()
            .any(|p| p.field.as_ref().is_some_and(|f| ends.contains(f)))
        {
            out.push(found);
        }
    }
    out
}

/// Each axis span against the shop machine's declared travel, on write only:
/// replay cannot read the machine's record.
pub fn travel(spec: &SetupSpec, machine: &ShopMachine) -> Vec<SetupProblem> {
    over_travel(&spans(spec), machine)
        .map(|(name, span, travel)| {
            problem(
                "axes",
                Some(&format!("{}_max", name.to_lowercase())),
                format!(
                    "{name} spans {}, longer than {}'s {name} travel of {}.",
                    quantity_text(span, "mm"),
                    machine.name,
                    quantity_text(travel, "mm")
                ),
            )
        })
        .collect()
}

/// Each axis of `spans` that spans more than the shop machine's travel, by
/// its name, span and that travel. The declare and the editor word it each
/// their own way.
pub fn over_travel<'s>(
    spans: &'s [(usize, &'static str, f64)],
    machine: &'s ShopMachine,
) -> impl Iterator<Item = (&'static str, f64, f64)> + 's {
    spans
        .iter()
        .map(|&(index, name, span)| (name, span, machine.travel_mm[index]))
        .filter(|(_, span, travel)| span > travel)
}

/// Each linear axis by its place, name and span (to minus from).
pub fn spans(spec: &SetupSpec) -> Vec<(usize, &'static str, f64)> {
    spec.axes()
        .into_iter()
        .enumerate()
        .filter_map(|(index, axis)| {
            let name = AXIS_NAMES.get(index)?;
            let travel = &axis["travel_mm"];
            Some((
                index,
                *name,
                num(travel.get("max"))? - num(travel.get("min"))?,
            ))
        })
        .collect()
}

/// A setup declared earlier for the same machine with the same profile id
/// and version and other values. The qualification key tells the two apart,
/// but the gate's words name them by id and version only, so this rule keeps
/// one name to one set of values within the shop.
pub fn clash<'a>(
    setups: &'a BTreeMap<SetupId, SetupRecord>,
    machine: &str,
    spec: &SetupSpec,
) -> Result<Option<(&'a SetupId, &'a SetupRecord)>> {
    let meaning = spec.meaning()?;
    for (id, record) in setups {
        if record.machine == machine
            && record.spec.machine_profile_id == spec.machine_profile_id
            && record.spec.machine_profile_version == spec.machine_profile_version
            && record.spec.meaning()? != meaning
        {
            return Ok(Some((id, record)));
        }
    }
    Ok(None)
}

fn clash_text(spec: &SetupSpec, machine: &str) -> String {
    format!(
        "Profile {} version {} is already declared for {machine} with other values; give a new profile version.",
        spec.machine_profile_id, spec.machine_profile_version
    )
}

/// Checks a declaration against the shop's records and the replay-safe
/// rules, as `JobState::check` does on write and on replay.
pub fn check_record(
    setups: &BTreeMap<SetupId, SetupRecord>,
    machine_profiles: &BTreeMap<String, Digest>,
    setup: &SetupId,
    machine: &str,
    machine_record: &Digest,
    digest: &Digest,
    spec: &SetupSpec,
) -> Result<()> {
    super::records::check_declaration(
        ("setup id", "setup", "setup"),
        setup.as_str(),
        setups.contains_key(setup),
        digest,
        || canonical::digest(spec),
        || {
            match machine_profiles.get(machine) {
                None => return Err(Error::not_found("shop machine", machine)),
                Some(current) if current != machine_record => {
                    return Err(Error::invalid(
                        "machine setup",
                        format!("it names a record of {machine} that is no longer current"),
                    ))
                }
                Some(_) => {}
            }
            refusal(structural(spec))?;
            if clash(setups, machine, spec)?.is_some() {
                return Err(Error::invalid("machine setup", clash_text(spec, machine)));
            }
            Ok(())
        },
    )
}

// ---------------------------------------------------------------------------
// The form

/// What a person typed and chose in the setup form, as text. The hub reads
/// every value; the app checks nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupDraft {
    pub format: String,
    /// The declared setup a draft was filled from, for its note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<SetupId>,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    /// The spindle nose outline's rows: height, then radius.
    #[serde(default)]
    pub nose: Vec<Vec<String>>,
}

impl SetupDraft {
    pub fn empty() -> Self {
        Self {
            format: SETUP_DRAFT_FORMAT.to_owned(),
            ..Self::default()
        }
    }
}

/// What the setup form reads besides the draft.
pub struct SetupEnv<'a> {
    pub tenant: &'a TenantId,
    pub shop_tenant: Option<&'a TenantId>,
    /// The shop's state, when a shop is set.
    pub shop: Option<&'a TenantState>,
    /// The shop's declared machines.
    pub machines: Vec<ShopMachine>,
}

/// The id fill: lowercase letters, digits, '-' and '_' only.
fn id_word(text: &str) -> String {
    let mut out: String = text
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    out.truncate(40);
    out
}

fn setup_id_fill(setups: &BTreeMap<SetupId, SetupRecord>, machine: &str) -> Option<String> {
    let base = id_word(machine);
    if base.is_empty() {
        return None;
    }
    (1..=10_000)
        .map(|n| format!("{base}-setup-{n}"))
        .find(|id| SetupId::parse(id).is_ok_and(|id| !setups.contains_key(&id)))
}

fn profile_version_fill(
    setups: &BTreeMap<SetupId, SetupRecord>,
    machine: &str,
    profile_id: &str,
) -> String {
    (1..=10_000)
        .map(|n| n.to_string())
        .find(|version| {
            !setups.values().any(|record| {
                record.machine == machine
                    && record.spec.machine_profile_id == profile_id
                    && &record.spec.machine_profile_version == version
            })
        })
        .unwrap_or_else(|| "1".to_owned())
}

const AXIS_NAMES: [&str; 3] = ["X", "Y", "Z"];

/// What the gauge line is and which position the form asks for.
pub const GAUGE_HELP: &str = "The gauge line is the spindle's reference point that tool lengths are measured from. Give its X, Y and Z with every linear axis at 0, in the same machine frame as the travel and the work offset origin; not the controller's home position.";

const AXES_NOTE: &str = "Travel and the gauge line are machine positions, in the frame where every axis reads 0. On the sample machine X runs from -150 to 150 mm, a 300 mm span centred on 0, and the gauge line is at X 0, Y 0, Z 90 mm with every axis at 0. Jog to each end of an axis and read its machine position from the controller. The job's work offset origin is given in the same frame.";

/// A section's rows, read as numbers, each problem against the rows.
fn read_nose(rows: &[Vec<String>], findings: &mut Vec<Finding>) -> Option<Vec<NosePoint>> {
    if rows.len() > MAX_NOSE_POINTS {
        findings.push(Finding::on(
            "nose",
            None,
            Some("rows"),
            format!(
                "There are {} points; at most {MAX_NOSE_POINTS} are allowed.",
                rows.len()
            ),
        ));
        return None;
    }
    if rows.len() < 2 {
        findings.push(Finding::on(
            "nose",
            None,
            Some("rows"),
            "The spindle nose outline needs at least 2 points.".to_owned(),
        ));
    }
    let mut ok = rows.len() >= 2;
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let mut values = [0.0; 2];
        for (column, label) in ["height", "radius"].iter().enumerate() {
            let text = row.get(column).map(|t| t.trim()).unwrap_or("");
            match typed_number(text).and_then(|v| Number::new(v).ok().map(|_| v)) {
                Some(value) => values[column] = value,
                None => {
                    ok = false;
                    findings.push(Finding::on(
                        "nose",
                        None,
                        Some("rows"),
                        if text.is_empty() {
                            format!("Enter the {label} of point {}.", index + 1)
                        } else {
                            format!(
                                "The {label} of point {} reads \"{text}\", which is not a number.",
                                index + 1
                            )
                        },
                    ));
                }
            }
        }
        if let (Ok(z_mm), Ok(radius_mm)) = (Number::new(values[0]), Number::new(values[1])) {
            out.push(NosePoint { z_mm, radius_mm });
        }
    }
    ok.then_some(out)
}

fn number_of(value: f64) -> Option<Number> {
    Number::new(value).ok()
}

/// The form's answer for a setup draft: the form, every problem against its
/// field, and, when nothing is wrong, the arguments of `job.declare_setup`.
pub fn answer(env: &SetupEnv, draft: &SetupDraft) -> Result<ToolResult> {
    if draft.format != SETUP_DRAFT_FORMAT {
        return Err(Error::invalid(
            "setup draft",
            format!(
                "its format is {:?}, and only {SETUP_DRAFT_FORMAT} is read",
                draft.format
            ),
        ));
    }
    let empty = BTreeMap::new();
    let setups = env.shop.map_or(&empty, |shop| &shop.jobs.setups);
    let mut findings = Vec::new();
    let mut notes = Vec::new();
    if let Some(from) = &draft.from {
        if !setups.contains_key(from) {
            return Err(Error::not_found("machine setup", from));
        }
        notes.push(format!(
            "Filled from setup {from}. A changed setup is declared under a new id."
        ));
    }

    // Fills the hub can work out before reading: the template while there
    // is one, the margins and the decimals.
    let mut fills: BTreeMap<String, (String, String)> = BTreeMap::new();
    let offered = offered_templates();
    if let [only] = offered.as_slice() {
        fills.insert(
            "template".to_owned(),
            (
                only.id.to_owned(),
                "The only template the hub ships".to_owned(),
            ),
        );
    }
    for axis in AXIS_NAMES {
        fills.insert(
            format!("{}_margin", axis.to_lowercase()),
            ("0".to_owned(), "The template's default".to_owned()),
        );
    }
    for (key, value) in [
        ("linear_decimals", "4"),
        ("feed_decimals", "1"),
        ("spindle_decimals", "0"),
    ] {
        fills.insert(
            key.to_owned(),
            (value.to_owned(), "The template's default".to_owned()),
        );
    }
    let raw = |key: &str| entered(&draft.values, key);
    // The top of the Z travel inside its margin: the highest the program may
    // send the spindle, so the safest retract height there is.
    let typed = |key: &str| raw(key).and_then(|text| text.trim().parse::<f64>().ok());
    if let Some(max) = typed("z_max") {
        let margin = typed("z_margin").unwrap_or(0.0);
        if (max - margin).is_finite() {
            fills.insert(
                SAFE_Z_KEY.to_owned(),
                (
                    word(max - margin),
                    "The top of the Z travel inside its margin".to_owned(),
                ),
            );
        }
    }
    let machine_typed = raw("machine").map(str::to_owned);
    let machine_known = machine_typed
        .as_ref()
        .and_then(|name| env.machines.iter().find(|m| &m.name == name));
    if let Some(machine) = machine_known {
        if let Some(id) = setup_id_fill(setups, &machine.name) {
            fills.insert(
                "setup_id".to_owned(),
                (
                    id,
                    "The next setup number not declared for this machine".to_owned(),
                ),
            );
        }
        let profile_id = format!("{}-3x", id_word(&machine.name));
        let effective_profile = raw("profile_id").map_or(profile_id.clone(), str::to_owned);
        fills.insert(
            "profile_id".to_owned(),
            (
                profile_id,
                "The machine's name, for a 3-axis profile".to_owned(),
            ),
        );
        fills.insert(
            "profile_version".to_owned(),
            (
                profile_version_fill(setups, &machine.name, &effective_profile),
                "The next version not declared for this profile on this machine".to_owned(),
            ),
        );
    }
    let fill_values: BTreeMap<String, String> = fills
        .iter()
        .map(|(key, (value, _))| (key.clone(), value.clone()))
        .collect();
    let values = with_fills(&draft.values, &fill_values);
    let filled = |field: Field, key: &str| -> Field {
        match fills.get(key) {
            Some((value, from)) => field.fill(value.clone(), from.clone()),
            None => field,
        }
    };

    // Setup
    let mut setup_section = Section::new("setup", "Setup");
    setup_section.note = Some("A machine setup is what a job says about a shop machine: its kinematics with their id and version, the spindle limits, the controller and the spindle nose. It is declared once from a template and never changed; a changed setup is a new id.".to_owned());
    let mut reader = Reader::new(&values, "setup", None, &mut findings);
    match env.shop_tenant {
        None => reader.problem(
            None,
            "No shop is set, so a machine setup cannot be declared. Set the shop tenant in the app's Settings.".to_owned(),
        ),
        Some(shop) if shop != env.tenant => reader.problem(
            None,
            format!(
                "A machine setup is declared in the shop tenant, {shop}, not in {}.",
                env.tenant
            ),
        ),
        Some(_) => {}
    }
    let setup_id =
        reader
            .text("setup_id", "Setup id")
            .and_then(|text| match SetupId::parse(&text) {
                Ok(id) if setups.contains_key(&id) => {
                    reader.problem(
                        Some("setup_id"),
                        format!("Setup {id} is already declared; a changed setup needs a new id."),
                    );
                    None
                }
                Ok(id) => Some(id),
                Err(_) => {
                    reader.problem(
                        Some("setup_id"),
                        "The setup id must be 1 to 64 characters from a-z, 0-9, '-' and '_'."
                            .to_owned(),
                    );
                    None
                }
            });
    let machine_choices: Vec<Choice> = env
        .machines
        .iter()
        .map(|m| {
            let [x, y, z] = m.travel_mm;
            choice(
                m.name.clone(),
                m.name.clone(),
                Some(format!(
                    "Travel {} by {} by {}",
                    quantity_text(x, "mm").trim_end_matches(" mm"),
                    quantity_text(y, "mm").trim_end_matches(" mm"),
                    quantity_text(z, "mm")
                )),
            )
        })
        .collect();
    let machine = reader
        .choice("machine", "Shop machine", &machine_choices)
        .and_then(|name| env.machines.iter().find(|m| m.name == name));
    let template_choices: Vec<Choice> = offered
        .iter()
        .map(|t| choice(t.id, t.title, Some(t.detail.to_owned())))
        .collect();
    let chosen_template = reader
        .choice("template", "Template", &template_choices)
        .and_then(|id| offered.iter().copied().find(|t| t.id == id));
    let note = reader.raw("note").map(str::to_owned);
    if note.as_ref().is_some_and(|n| n.len() > MAX_STATEMENT_LEN) {
        reader.problem(
            Some("note"),
            format!("The note must be at most {MAX_STATEMENT_LEN} bytes."),
        );
    }
    let setup_ok = reader.ok;
    setup_section.fields = vec![
        filled(Field::text("setup_id", "Setup id"), "setup_id").help(
            "1 to 64 characters from a-z, 0-9, '-' and '_'. It names the setup only and is not part of the qualification key.",
        ),
        Field::choice("machine", "Shop machine", machine_choices),
        filled(
            Field::choice("template", "Template", template_choices),
            "template",
        ),
        Field::text("note", "Note")
            .optional()
            .help(format!("Optional, in words; at most {MAX_STATEMENT_LEN} bytes.")),
    ];
    let template = chosen_template
        .or(offered.first().copied())
        .unwrap_or(&TEMPLATES[0]);

    // Machine profile
    let mut profile_section = Section::new("profile", "Machine profile");
    profile_section.note = Some("These name this machine's kinematics in the qualification key. A new version needs the four qualification steps again.".to_owned());
    let mut reader = Reader::new(&values, "profile", None, &mut findings);
    let profile_id = reader.text("profile_id", "Profile id");
    let profile_version = reader.text("profile_version", "Profile version");
    let profile_ok = reader.ok;
    let id_help =
        "1 to 64 characters from A-Z, a-z, 0-9, '-', '_' and '.', not starting with a point.";
    profile_section.fields = vec![
        filled(Field::text("profile_id", "Profile id"), "profile_id").help(id_help),
        filled(
            Field::text("profile_version", "Profile version"),
            "profile_version",
        )
        .help(format!(
            "{id_help} The same id and version name one set of values on a machine."
        )),
    ];

    // Axes
    let mut axes_section = Section::new("axes", "Axes");
    axes_section.note = Some(AXES_NOTE.to_owned());
    axes_section.facts = template
        .axes
        .iter()
        .map(|a| fact(a.name, a.words))
        .chain([
            fact("Tool axis", "+Z, (0, 0, 1)"),
            fact(
                "Fits",
                "Table-moving mills and gantry routers alike: the hub uses only each linear axis's motion of the tool relative to the work",
            ),
        ])
        .collect();
    let mut reader = Reader::new(&values, "axes", None, &mut findings);
    let mut axis_values = Vec::new();
    let mut axis_fields = Vec::new();
    for (index, name) in AXIS_NAMES.iter().enumerate() {
        let key = name.to_lowercase();
        let row = format!("{name} axis");
        let min = reader.number(&format!("{key}_min"), &format!("{name} travel from"));
        let max = reader.number(&format!("{key}_max"), &format!("{name} travel to"));
        let margin = reader.number(&format!("{key}_margin"), &format!("{name} margin"));
        let rate = reader.number(&format!("{key}_rate"), &format!("{name} fastest rate"));
        let accel =
            reader.optional_number(&format!("{key}_accel"), &format!("{name} acceleration"));
        axis_values.push((min, max, margin, rate, accel));
        let machine_fact = machine.map(|m| {
            vec![fact(
                m.name.clone(),
                format!(
                    "declares {} of {name} travel",
                    quantity_text(m.travel_mm[index], "mm")
                ),
            )]
        });
        // The help is the same for every axis, so it is given once, under the
        // first axis's row, and the others' rows are left plain.
        let help = |field: Field, text: &str| if index == 0 { field.help(text) } else { field };
        axis_fields.push(help(
            Field::number(&format!("{key}_min"), "Travel from", "mm").row(&row),
            "A machine position, -10000 to 10000 mm.",
        ));
        let mut to = help(
            Field::number(&format!("{key}_max"), "Travel to", "mm").row(&row),
            "More than travel from. The span may be no longer than the shop machine's travel.",
        );
        if let Some(facts) = machine_fact {
            to = to.facts(facts);
        }
        axis_fields.push(to);
        axis_fields.push(help(
            filled(
                Field::number(&format!("{key}_margin"), "Margin", "mm").row(&row),
                &format!("{key}_margin"),
            ),
            "0 to less than half the travel.",
        ));
        axis_fields.push(help(
            Field::number(&format!("{key}_rate"), "Fastest rate", "mm/min").row(&row),
            "More than 0, at most 200000 mm/min.",
        ));
        axis_fields.push(help(
            Field::number(&format!("{key}_accel"), "Acceleration", "mm/s²")
                .row(&row)
                .optional(),
            "Optional. Leave it blank if you do not know it: move times are then worked from the rates alone, so they are shorter than the machine takes. It is part of the profile digest, so a later change is a new profile version.",
        ));
    }
    let axes_ok = reader.ok;
    axes_section.fields = axis_fields;

    // Spindle
    let mut spindle_section = Section::new("spindle", "Spindle");
    spindle_section.note = Some(
        "The limits every operation's spindle speed, power and torque are checked against."
            .to_owned(),
    );
    let mut reader = Reader::new(&values, "spindle", None, &mut findings);
    let min_rpm = reader.number("min_rpm", "Slowest speed");
    let max_rpm = reader.number("max_rpm", "Fastest speed");
    let power = reader.number("max_power_kw", "Power");
    let torque = reader.number("max_torque_nm", "Torque");
    let gauge = reader.xyz("gauge", "Gauge line");
    let spindle_ok = reader.ok;
    let mut spindle_fields = vec![
        Field::number("min_rpm", "Slowest speed", "rpm")
            .help("More than 0, at most 200000 rpm, and no more than the fastest."),
        Field::number("max_rpm", "Fastest speed", "rpm").help("More than 0, at most 200000 rpm."),
        Field::number("max_power_kw", "Power", "kW").help("More than 0, at most 1000 kW."),
        Field::number("max_torque_nm", "Torque", "N·m").help("More than 0, at most 10000 N·m."),
    ];
    // One help for the row, the same on each axis, so the app shows it once.
    for axis in AXIS_NAMES {
        spindle_fields.push(
            Field::number(&format!("gauge_{}", axis.to_lowercase()), axis, "mm")
                .row("Gauge line with every axis at 0")
                .help(GAUGE_HELP),
        );
    }
    spindle_section.fields = spindle_fields;

    // Spindle nose outline
    let mut nose_section = Section::new("nose", "Spindle nose outline");
    nose_section.note = Some("The outline of the spindle nose from the gauge line up, checked against the work for every library tool.".to_owned());
    nose_section.rows = Some(Rows {
        key: "nose",
        title: "Points from the gauge line",
        add_title: "Add a point",
        columns: vec![
            Column {
                key: "z",
                label: "Height",
                unit: Some("mm"),
            },
            Column {
                key: "radius",
                label: "Radius",
                unit: Some("mm"),
            },
        ],
        max: MAX_NOSE_POINTS,
        help: Some("2 to 64 points. The first at height 0, the gauge line; heights never fall; the last above 0. Radius more than 0, at most 1000 mm; height at most 1000 mm."),
    });
    let nose = read_nose(&draft.nose, &mut findings);

    // Controller
    let mut controller_section = Section::new("controller", "Controller");
    controller_section.facts = vec![
        fact("Family", template.family_title),
        fact(
            "Dialect id and post version",
            format!(
                "{}, post {}. The dialect id names the controller dialect, not the work coordinate: the post writes it into every program header.",
                template.dialect_id, template.post_version
            ),
        ),
        fact(
            "Rotary decimals",
            format!(
                "{} (compile needs 3 to 6 even with no rotary axis)",
                template.rotary_decimals
            ),
        ),
        fact(
            "Tool length compensation",
            if template.use_tool_length_comp {
                "Used (G43 Hn)"
            } else {
                "Not used"
            },
        ),
        fact("Rapid moves", RAPID_MOVES),
        fact(
            "Work coordinate",
            "Not part of the setup: each job chooses G54 to G59 in the job editor",
        ),
    ];
    let mut reader = Reader::new(&values, "controller", None, &mut findings);
    let linear_decimals = reader.integer("linear_decimals", "Linear decimals", 0, 255);
    let feed_decimals = reader.integer("feed_decimals", "Feed decimals", 0, 255);
    let spindle_decimals = reader.integer("spindle_decimals", "Spindle decimals", 0, 255);
    let safe_z = reader.number(SAFE_Z_KEY, "Safe retract height");
    let controller_ok = reader.ok;
    controller_section.fields = vec![
        filled(
            Field::integer("linear_decimals", "Linear decimals"),
            "linear_decimals",
        )
        .help("3 to 6 digits after the point for X, Y and Z."),
        filled(
            Field::integer("feed_decimals", "Feed decimals"),
            "feed_decimals",
        )
        .help("1 to 4 digits after the point for feeds."),
        filled(
            Field::integer("spindle_decimals", "Spindle decimals"),
            "spindle_decimals",
        )
        .help("0 to 2 digits after the point for spindle speeds."),
        filled(
            Field::number(SAFE_Z_KEY, "Safe retract height (machine Z)", "mm"),
            SAFE_Z_KEY,
        )
        .help("A machine Z position, in the same frame as the travel, inside the Z travel less its margin. Before every spindle stop, tool change and the program end the post lifts the spindle straight up to it with G53 G00 Z. It must clear every fixture and the work at any X and Y, and be above the home position of every job."),
    ];

    // The setup, when every field reads.
    let mut declare = None;
    let mut spec_built = None;
    let all_read = setup_ok && profile_ok && axes_ok && spindle_ok && controller_ok;
    if let (
        true,
        Some(setup_id),
        Some(machine),
        Some(template),
        Some(profile_id),
        Some(profile_version),
        Some(nose),
    ) = (
        all_read,
        &setup_id,
        machine,
        chosen_template,
        &profile_id,
        &profile_version,
        &nose,
    ) {
        let mut linear = Vec::new();
        for ((min, max, margin, rate, accel), fixed) in axis_values.iter().zip(&template.axes) {
            let (Some(min), Some(max), Some(margin), Some(rate), Some(accel)) =
                (min, max, margin, rate, accel)
            else {
                continue;
            };
            let mut axis = serde_json::Map::new();
            axis.insert("name".to_owned(), json!(fixed.name));
            if let Some(side) = fixed.side {
                axis.insert("side".to_owned(), json!(side));
            }
            axis.insert("direction".to_owned(), json!(fixed.direction));
            axis.insert(
                "travel_mm".to_owned(),
                json!({"min": min, "max": max, "margin": margin}),
            );
            axis.insert("max_rate".to_owned(), json!(rate));
            axis.insert("max_accel".to_owned(), json!(accel));
            linear.push(Value::Object(axis));
        }
        let limits = (
            min_rpm.and_then(number_of),
            max_rpm.and_then(number_of),
            power.and_then(number_of),
            torque.and_then(number_of),
        );
        let decimals = (
            linear_decimals.and_then(|v| u8::try_from(v).ok()),
            feed_decimals.and_then(|v| u8::try_from(v).ok()),
            spindle_decimals.and_then(|v| u8::try_from(v).ok()),
        );
        if let (
            3,
            Some(gauge),
            (Some(min_rpm), Some(max_rpm), Some(max_power_kw), Some(max_torque_nm)),
            (Some(linear_decimals), Some(feed_decimals), Some(spindle_decimals)),
            Some(safe_z),
        ) = (
            linear.len(),
            gauge,
            limits,
            decimals,
            safe_z.and_then(number_of),
        ) {
            let spec = SetupSpec {
                template: template.id.to_owned(),
                template_version: template.version,
                machine_profile_id: profile_id.clone(),
                machine_profile_version: profile_version.clone(),
                machine_profile: json!({
                    "linear": linear,
                    "rotary": [],
                    "spindle_nose_mm": gauge,
                    "tool_axis": template.tool_axis,
                    "pole_cone_deg": null,
                }),
                spindle_limits: SetupSpindleLimits {
                    min_rpm,
                    max_rpm,
                    max_power_kw,
                    max_torque_nm,
                },
                dialect: SetupDialect {
                    dialect_id: template.dialect_id.to_owned(),
                    family: template.family.to_owned(),
                    post_version: template.post_version.to_owned(),
                    linear_decimals,
                    rotary_decimals: template.rotary_decimals,
                    feed_decimals,
                    spindle_decimals,
                    use_tool_length_comp: template.use_tool_length_comp,
                    safe_retract_machine_z_mm: Some(safe_z),
                },
                spindle_nose_mm: nose.clone(),
                note: note.clone(),
            };
            let mut problems = checks_against(&spec, machine);
            if clash(setups, &machine.name, &spec)?.is_some() {
                problems.push(problem(
                    "profile",
                    Some("profile_version"),
                    clash_text(&spec, &machine.name),
                ));
            }
            for found in problems {
                findings.push(Finding::on(
                    found.section,
                    None,
                    found.field.as_deref(),
                    found.text,
                ));
            }
            spec_built = Some((setup_id.clone(), machine.name.clone(), spec));
        }
    }
    let sections = vec![
        setup_section,
        profile_section,
        axes_section,
        spindle_section,
        nose_section,
        controller_section,
    ];
    unknown_section_keys(&draft.values, &sections, &mut findings);
    if findings.is_empty() {
        if let Some((setup, machine, spec)) = &spec_built {
            declare = Some(json!({"setup": setup, "machine": machine, "spec": spec}));
        }
    }
    let ready = declare.is_some();
    let machine_word = machine.map(|m| m.name.clone());
    let ready_text = if ready {
        format!(
            "Ready to declare. Jobs for {} can use this setup once it is declared.",
            machine_word.as_deref().unwrap_or("this machine")
        )
    } else if findings.len() == 1 {
        "1 problem to fix before the setup can be declared.".to_owned()
    } else {
        format!(
            "{} problems to fix before the setup can be declared.",
            findings.len()
        )
    };
    let record_title = match &setup_id {
        Some(id) => format!("Declare setup {id}"),
        None => "Declare the setup".to_owned(),
    };
    let summary = match &setup_id {
        Some(id) => format!("Setup {id}: {ready_text}"),
        None => format!("New machine setup: {ready_text}"),
    };
    let words = json!({
        "title": "Declare a machine setup",
        "optional": "optional",
        "choose": "Choose…",
        "waiting": "Waiting for the hub to read this item.",
        "checking": "Asking the hub about the setup as it is now…",
    });
    Ok(ToolResult::success(summary)
        .meta("words", words)
        .meta("draft", serde_json::to_value(draft)?)
        .meta("sections", serde_json::to_value(&sections)?)
        .meta("findings", serde_json::to_value(&findings)?)
        .meta("notes", notes)
        .meta("ready", ready)
        .meta("ready_text", ready_text)
        .meta("record_title", record_title)
        .meta("declare", declare))
}

/// A draft filled from a declared setup, with its setup id and profile
/// version left blank, so they take their fills.
pub fn draft_from(env: &SetupEnv, from: &SetupId) -> Result<SetupDraft> {
    let record = env
        .shop
        .and_then(|shop| shop.jobs.setups.get(from))
        .ok_or_else(|| Error::not_found("machine setup", from))?;
    let spec = &record.spec;
    let mut draft = SetupDraft::empty();
    draft.from = Some(from.clone());
    let v = &mut draft.values;
    let mut put = |key: &str, value: String| {
        v.insert(key.to_owned(), value);
    };
    put("machine", record.machine.clone());
    put("template", spec.template.clone());
    if let Some(note) = &spec.note {
        put("note", note.clone());
    }
    put("profile_id", spec.machine_profile_id.clone());
    for (axis, name) in spec.axes().into_iter().zip(AXIS_NAMES) {
        let key = name.to_lowercase();
        let travel = &axis["travel_mm"];
        for (which, value) in [
            ("min", travel.get("min")),
            ("max", travel.get("max")),
            ("margin", travel.get("margin")),
            ("rate", axis.get("max_rate")),
            ("accel", axis.get("max_accel")),
        ] {
            if let Some(n) = num(value) {
                put(&format!("{key}_{which}"), word(n));
            }
        }
    }
    let l = spec.spindle_limits;
    put("min_rpm", word(l.min_rpm.get()));
    put("max_rpm", word(l.max_rpm.get()));
    put("max_power_kw", word(l.max_power_kw.get()));
    put("max_torque_nm", word(l.max_torque_nm.get()));
    if let Some(point) = spec.machine_profile["spindle_nose_mm"].as_array() {
        for (index, axis) in AXIS_NAMES.iter().enumerate() {
            if let Some(n) = num(point.get(index)) {
                put(&format!("gauge_{}", axis.to_lowercase()), word(n));
            }
        }
    }
    put("linear_decimals", spec.dialect.linear_decimals.to_string());
    put("feed_decimals", spec.dialect.feed_decimals.to_string());
    put(
        "spindle_decimals",
        spec.dialect.spindle_decimals.to_string(),
    );
    if let Some(z) = spec.dialect.safe_retract_machine_z_mm {
        put(SAFE_Z_KEY, word(z.get()));
    }
    draft.nose = spec
        .spindle_nose_mm
        .iter()
        .map(|p| vec![word(p.z_mm.get()), word(p.radius_mm.get())])
        .collect();
    Ok(draft)
}

// ---------------------------------------------------------------------------
// Reads

/// A setup's title: its id, profile, dialect and post.
pub fn title(id: &SetupId, spec: &SetupSpec) -> String {
    format!(
        "{id}: {} version {}, {} post {}",
        spec.machine_profile_id,
        spec.machine_profile_version,
        spec.dialect.dialect_id,
        spec.dialect.post_version
    )
}

fn template_text(spec: &SetupSpec) -> String {
    match template(&spec.template, spec.template_version) {
        Some(t) => format!("{}, version {}", t.title, t.version),
        None => format!("{} version {}", spec.template, spec.template_version),
    }
}

/// The facts a person reads about a setup.
pub(super) fn facts(spec: &SetupSpec) -> Vec<Fact> {
    let axes: Vec<String> = spec
        .axes()
        .into_iter()
        .zip(AXIS_NAMES)
        .map(|(axis, name)| {
            let travel = &axis["travel_mm"];
            let n = |v: Option<&Value>| num(v).map(word).unwrap_or_default();
            let accel = match num(axis.get("max_accel")) {
                Some(a) => format!(", {} mm/s²", word(a)),
                None => ", acceleration not given".to_owned(),
            };
            format!(
                "{name} {} to {} mm (margin {} mm), {} mm/min{accel}",
                n(travel.get("min")),
                n(travel.get("max")),
                n(travel.get("margin")),
                n(axis.get("max_rate")),
            )
        })
        .collect();
    let l = spec.spindle_limits;
    let gauge = spec.machine_profile["spindle_nose_mm"]
        .as_array()
        .map(|p| {
            let n = |i: usize| num(p.get(i)).map(word).unwrap_or_default();
            format!("X {}, Y {}, Z {} mm", n(0), n(1), n(2))
        })
        .unwrap_or_default();
    let nose = &spec.spindle_nose_mm;
    let top = nose.last().map_or(0.0, |p| p.z_mm.get());
    let radii: Vec<f64> = nose.iter().map(|p| p.radius_mm.get()).collect();
    let (low, high) = radii
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), r| {
            (lo.min(*r), hi.max(*r))
        });
    let radius = if low == high {
        format!("radius {} mm", word(low))
    } else {
        format!("radius {} to {} mm", word(low), word(high))
    };
    let d = &spec.dialect;
    vec![
        fact("Linear axes", axes.join("; ")),
        fact(
            "Spindle",
            format!(
                "{} to {} rpm, {} kW, {} N·m",
                word(l.min_rpm.get()),
                word(l.max_rpm.get()),
                word(l.max_power_kw.get()),
                word(l.max_torque_nm.get())
            ),
        ),
        fact("Gauge line with every axis at 0", gauge),
        fact(
            "Spindle nose outline",
            format!(
                "{} points, 0 to {} mm above the gauge line, {radius}",
                nose.len(),
                word(top)
            ),
        ),
        fact(
            "Decimals",
            format!(
                "linear {}, rotary {}, feed {}, spindle {}",
                d.linear_decimals, d.rotary_decimals, d.feed_decimals, d.spindle_decimals
            ),
        ),
        fact(
            "Tool length compensation",
            if d.use_tool_length_comp {
                "Used"
            } else {
                "Not used"
            },
        ),
        fact("Rapid moves", RAPID_MOVES),
        fact(
            "Safe retract height",
            match d.safe_retract_machine_z_mm {
                Some(z) => format!("machine Z {} mm (G53 G49 G00 Z)", word(z.get())),
                None => "Not declared: this setup was declared before it was asked for, so its jobs are refused at compile. Declare a new setup with it.".to_owned(),
            },
        ),
    ]
}

impl SetupRecord {
    /// Whether the shop machine's record in force is the one it was declared against.
    pub fn current(&self, machine_profiles: &BTreeMap<String, Digest>) -> bool {
        machine_profiles.get(&self.machine) == Some(&self.machine_record)
    }

    /// The setup as `job.shop_records` lists it.
    pub fn view(&self, id: &SetupId, current: bool) -> Result<Value> {
        let current_text = if current {
            format!("Declared against {} as it is declared now.", self.machine)
        } else {
            format!(
                "Declared against an earlier record of {0}. Jobs still use it; its travel is checked against {0} as declared now.",
                self.machine
            )
        };
        Ok(json!({
            "setup": id,
            "machine": self.machine,
            "digest": self.digest,
            "title": title(id, &self.spec),
            "template": template_text(&self.spec),
            "facts": serde_json::to_value(facts(&self.spec))?,
            "current": current,
            "current_text": current_text,
            "note": self.spec.note,
            "by": self.by,
            "at_ms": self.at_ms,
        }))
    }
}

/// The words of the Machines tab's setups block for a machine with none.
pub const NO_SETUP_TEXT: &str =
    "No machine setup is declared for this machine. A job made in the editor for it needs one.";
