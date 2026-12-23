//! The R&D harness: machining experiments whose outcome is decided by code.
//!
//! An experiment states its question, its arms and its pass rule before any
//! trial is run. Trials are appended with their evidence. The verdict is then
//! computed from the recorded trials, never chosen by the caller, and only a
//! supported result can be promoted to a practice that the rest of the harness
//! may look up.

use std::collections::BTreeMap;

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, ExperimentId, PracticeId};
use crate::ledger::check_no_credential;
use crate::result::ToolResult;
use crate::state::{check_text, ArtifactInfo};

pub mod stock_model;
use stock_model::{StockBounds, StockRun, StockTrial};

/// Names the rule used to reach a verdict, so old conclusions stay readable
/// when the rule changes.
pub const VERDICT_RULE: &str = "mean-threshold-2se/1";
pub const STOCK_VERDICT_RULE: &str = "stock-separated-mean-bounds/1";
/// Fewest trials per arm an experiment may ask for.
pub const MIN_TRIALS_FLOOR: u32 = 3;
pub const MAX_ARMS: usize = 8;
pub const MAX_METRICS: usize = 16;
pub const MAX_ENTRIES: usize = 32;
pub const MAX_TRIALS: usize = 1000;
pub const MAX_TRIAL_EVIDENCE: usize = 16;
pub const MAX_NAME_LEN: usize = 64;
pub const MAX_VALUE_LEN: usize = 256;
pub const MAX_TEXT_LEN: usize = 2000;
/// Largest magnitude a recorded number may have.
pub const MAX_MAGNITUDE: f64 = 1.0e12;
/// Most limit breaches listed in a verdict's reasons; the rest are counted.
pub const MAX_REASONS: usize = 8;

/// A finite number. Refuses NaN and infinities, so equality is total.
/// Simulated metrics reported for reference only: peak stress at a fixed
/// edge grows as the mesh is refined, so it cannot be a primary or a limit.
pub const UNCONVERGED_METRICS: &[&str] = &["peak_von_mises_mpa"];

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct Number(f64);

impl Eq for Number {}

impl Number {
    pub fn new(value: f64) -> Result<Self> {
        if value.is_finite() && value.abs() <= MAX_MAGNITUDE {
            // Negative zero would hash differently from zero.
            Ok(Self(if value == 0.0 { 0.0 } else { value }))
        } else {
            Err(Error::invalid(
                "number",
                format!("expected a finite value within +/-{MAX_MAGNITUDE:e}"),
            ))
        }
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for Number {
    type Error = Error;
    fn try_from(value: f64) -> Result<Self> {
        Self::new(value)
    }
}

impl From<Number> for f64 {
    fn from(value: Number) -> Self {
        value.0
    }
}

/// What an experiment varies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Strategy,
    Tool,
    Material,
    Setting,
    /// A product design variant: its arms may name a part or product revision.
    Design,
}

/// How a trial's numbers were obtained. The two kinds are never mixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TruthKind {
    /// Read from a real cut or a real instrument.
    Measured,
    /// Produced by a simulator or a calculation.
    Simulated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Better {
    Lower,
    Higher,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metric {
    pub unit: String,
    pub better: Better,
}

/// A bound every counted candidate trial must stay within.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub metric: String,
    pub min: Option<Number>,
    pub max: Option<Number>,
}

/// The pass rule, fixed when the experiment is opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    /// The metric the arms are compared on.
    pub primary: String,
    /// Least improvement of a candidate's mean over the baseline's, in percent.
    pub min_improvement_percent: Number,
    /// Completed trials each arm needs before a verdict is given.
    pub min_trials: u32,
    /// Failed candidate trials tolerated before the candidate is rejected.
    #[serde(default)]
    pub max_failed_trials: u32,
    #[serde(default)]
    pub limits: Vec<Limit>,
    /// The only kind of trial that counts towards the verdict.
    pub evidence: TruthKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentSpec {
    pub title: String,
    /// The question, stated so that the trials can answer it.
    pub hypothesis: String,
    pub subject: Subject,
    /// What was held fixed, for example material, machine profile and tool.
    /// A result is valid only for these conditions.
    pub conditions: BTreeMap<String, String>,
    pub metrics: BTreeMap<String, Metric>,
    /// Each arm's parameters by arm name.
    pub arms: BTreeMap<String, BTreeMap<String, String>>,
    /// The arm every other arm is compared against.
    pub baseline: String,
    pub criterion: Criterion,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    /// The trial could not finish, for example a broken tool or a stalled spindle.
    Failed {
        reason: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Supported,
    NotSupported,
    Inconclusive,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::NotSupported => "not supported",
            Self::Inconclusive => "inconclusive",
        }
    }
}

/// One arm's trials reduced to primary-metric statistics or stock-volume ranges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArmSummary {
    pub arm: String,
    /// Completed trials of the counted kind.
    pub counted: u32,
    /// Failed trials of the counted kind.
    pub failed: u32,
    /// Trials of the other kind, recorded but not counted.
    pub excluded: u32,
    pub mean: Option<Number>,
    pub min: Option<Number>,
    pub max: Option<Number>,
    /// Sample standard deviation. `None` for deterministic stock-model verdicts.
    pub std_dev: Option<Number>,
    /// Mean improvement, or guaranteed improvement for a stock comparison.
    /// `None` for the baseline.
    pub improvement_percent: Option<Number>,
    /// Range for the mean remaining volume of built-in stock trials only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_mean_bounds: Option<StockBounds>,
    /// Range for the minimum remaining volume of built-in stock trials only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_min_bounds: Option<StockBounds>,
    /// Range for the maximum remaining volume of built-in stock trials only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_max_bounds: Option<StockBounds>,
    /// `None` for the baseline.
    pub verdict: Option<Verdict>,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conclusion {
    pub rule: String,
    pub evidence: TruthKind,
    pub baseline: ArmSummary,
    /// Every other arm, in name order.
    pub candidates: Vec<ArmSummary>,
}

impl Conclusion {
    pub fn candidate(&self, arm: &str) -> Option<&ArmSummary> {
        self.candidates.iter().find(|summary| summary.arm == arm)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    /// Position in the experiment, starting at 1.
    pub n: u32,
    pub arm: String,
    pub truth: TruthKind,
    pub outcome: Outcome,
    pub measurements: BTreeMap<String, Number>,
    pub evidence: Vec<Digest>,
    pub note: Option<String>,
    pub actor: ActorId,
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stock_model: Option<StockRun>,
    /// Which try on its arm the caller said this was, starting at 1. Absent on
    /// stock-model trials and on trials recorded before the hub asked for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Experiment {
    pub spec: ExperimentSpec,
    pub opened_by: ActorId,
    pub opened_at_ms: u64,
    pub trials: Vec<Trial>,
    pub conclusion: Option<Conclusion>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Retirement {
    pub reason: String,
    pub by: ActorId,
    pub at_ms: u64,
}

/// A result that passed its experiment and that planners may look up.
/// It is advice with evidence: it never replaces a check or a gate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Practice {
    pub experiment: ExperimentId,
    pub arm: String,
    /// What to do, in one or two sentences.
    pub statement: String,
    pub subject: Subject,
    pub conditions: BTreeMap<String, String>,
    pub parameters: BTreeMap<String, String>,
    /// Whether the supporting trials were measured or simulated.
    pub evidence: TruthKind,
    /// Verdict rule that supported this practice.
    pub rule: String,
    pub result: ArmSummary,
    pub baseline: ArmSummary,
    pub promoted_by: ActorId,
    pub promoted_at_ms: u64,
    pub retired: Option<Retirement>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResearchEvent {
    ExperimentOpened {
        experiment: ExperimentId,
        spec: ExperimentSpec,
    },
    TrialRecorded {
        experiment: ExperimentId,
        n: u32,
        arm: String,
        truth: TruthKind,
        outcome: Outcome,
        measurements: BTreeMap<String, Number>,
        evidence: Vec<Digest>,
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stock_model: Option<StockRun>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<u32>,
    },
    ExperimentConcluded {
        experiment: ExperimentId,
        conclusion: Conclusion,
    },
    PracticePromoted {
        practice: PracticeId,
        experiment: ExperimentId,
        arm: String,
        statement: String,
    },
    PracticeRetired {
        practice: PracticeId,
        reason: String,
    },
}

impl ResearchEvent {
    /// Artifacts this record relies on, which must be readable when it is written.
    pub fn evidence(&self) -> &[Digest] {
        match self {
            Self::TrialRecorded { evidence, .. } => evidence,
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "arguments", rename_all = "snake_case")]
pub enum ResearchCommand {
    OpenExperiment {
        experiment: ExperimentId,
        spec: ExperimentSpec,
    },
    RecordTrial {
        experiment: ExperimentId,
        arm: String,
        /// Which try on this arm the trial is: one more than the trials the arm
        /// already holds. The hub refuses any other number, so two callers working
        /// on one experiment cannot both record the same try.
        attempt: u32,
        truth: TruthKind,
        outcome: Outcome,
        measurements: BTreeMap<String, Number>,
        evidence: Vec<Digest>,
        note: Option<String>,
    },
    RecordStockTrial(StockTrial),
    /// Closes the experiment. The hub computes the verdict.
    ConcludeExperiment {
        experiment: ExperimentId,
    },
    PromotePractice {
        practice: PracticeId,
        experiment: ExperimentId,
        arm: String,
        statement: String,
    },
    RetirePractice {
        practice: PracticeId,
        reason: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchState {
    pub experiments: BTreeMap<ExperimentId, Experiment>,
    pub practices: BTreeMap<PracticeId, Practice>,
}

fn check_name(what: &'static str, text: &str) -> Result<()> {
    let valid = !text.is_empty()
        && !crate::rules::over(text.len(), MAX_NAME_LEN)
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if valid {
        Ok(())
    } else {
        Err(Error::invalid(
            what,
            format!("use 1 to {MAX_NAME_LEN} characters from a-z, 0-9, '-' and '_'"),
        ))
    }
}

fn check_entries(what: &'static str, entries: &BTreeMap<String, String>) -> Result<()> {
    if crate::rules::over(entries.len(), MAX_ENTRIES) {
        return Err(Error::invalid(
            what,
            format!("has more than {MAX_ENTRIES} entries"),
        ));
    }
    for (key, value) in entries {
        check_name(what, key)?;
        check_text(what, value, MAX_VALUE_LEN)?;
    }
    Ok(())
}

impl ExperimentSpec {
    /// Checks that the experiment can be decided: a baseline, at least one
    /// other arm, and a pass rule that names declared metrics.
    /// Refuses a new experiment decided by a metric that does not converge.
    /// Checked when it is opened, not on replay, so experiments already in a
    /// log still load.
    pub fn check_decisive(&self) -> Result<()> {
        let criterion = &self.criterion;
        match std::iter::once(&criterion.primary)
            .chain(criterion.limits.iter().map(|limit| &limit.metric))
            .find(|metric| UNCONVERGED_METRICS.contains(&metric.as_str()))
        {
            Some(metric) => Err(Error::invalid(
                "criterion",
                format!("{metric} does not converge as the mesh is refined, so it cannot decide an experiment"),
            )),
            None => Ok(()),
        }
    }

    pub fn validate(&self) -> Result<()> {
        check_text("experiment title", &self.title, MAX_VALUE_LEN)?;
        check_text("hypothesis", &self.hypothesis, MAX_TEXT_LEN)?;
        if self.conditions.is_empty() {
            return Err(Error::invalid(
                "conditions",
                "state what was held fixed, for example material and machine",
            ));
        }
        check_entries("condition", &self.conditions)?;
        if self.metrics.is_empty() || crate::rules::over(self.metrics.len(), MAX_METRICS) {
            return Err(Error::invalid(
                "metrics",
                format!("declare 1 to {MAX_METRICS} metrics"),
            ));
        }
        for (name, metric) in &self.metrics {
            check_name("metric name", name)?;
            check_text("metric unit", &metric.unit, MAX_NAME_LEN)?;
        }
        if self.arms.len() < 2 || crate::rules::over(self.arms.len(), MAX_ARMS) {
            return Err(Error::invalid(
                "arms",
                format!("declare a baseline and 1 to {} other arms", MAX_ARMS - 1),
            ));
        }
        for (name, parameters) in &self.arms {
            check_name("arm name", name)?;
            check_entries("arm parameter", parameters)?;
        }
        if !self.arms.contains_key(&self.baseline) {
            return Err(Error::invalid(
                "baseline",
                format!("{} is not a declared arm", self.baseline),
            ));
        }
        let mut seen = BTreeMap::new();
        for (name, parameters) in &self.arms {
            if let Some(other) = seen.insert(parameters, name) {
                return Err(Error::invalid(
                    "arms",
                    format!("{other} and {name} have the same parameters"),
                ));
            }
        }
        let criterion = &self.criterion;
        if !self.metrics.contains_key(&criterion.primary) {
            return Err(Error::invalid(
                "primary metric",
                format!("{} is not a declared metric", criterion.primary),
            ));
        }
        if criterion.min_improvement_percent.get() < 0.0 {
            return Err(Error::invalid("minimum improvement", "it is negative"));
        }
        if criterion.min_trials < MIN_TRIALS_FLOOR {
            return Err(Error::invalid(
                "minimum trials",
                format!("at least {MIN_TRIALS_FLOOR} trials per arm are needed to see noise"),
            ));
        }
        if crate::rules::over(
            (criterion.min_trials as usize).saturating_mul(self.arms.len()),
            MAX_TRIALS,
        ) {
            return Err(Error::invalid(
                "minimum trials",
                format!("an experiment holds at most {MAX_TRIALS} trials"),
            ));
        }
        if crate::rules::over(criterion.limits.len(), MAX_METRICS) {
            return Err(Error::invalid("limits", "there are too many"));
        }
        for limit in &criterion.limits {
            if !self.metrics.contains_key(&limit.metric) {
                return Err(Error::invalid(
                    "limit",
                    format!("{} is not a declared metric", limit.metric),
                ));
            }
            match (limit.min, limit.max) {
                (None, None) => {
                    return Err(Error::invalid("limit", "it has neither a min nor a max"))
                }
                (Some(min), Some(max)) if min > max => {
                    return Err(Error::invalid("limit", "its min is above its max"))
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Metrics every completed trial must report.
    fn required_metrics(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.criterion.primary.as_str()).chain(
            self.criterion
                .limits
                .iter()
                .map(|limit| limit.metric.as_str()),
        )
    }
}

struct Stats {
    mean: f64,
    min: f64,
    max: f64,
    variance: f64,
}

fn stats(values: &[f64]) -> Option<Stats> {
    let count = values.len() as f64;
    if values.is_empty() {
        return None;
    }
    let mean = values.iter().sum::<f64>() / count;
    let variance = if values.len() > 1 {
        values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (count - 1.0)
    } else {
        0.0
    };
    Some(Stats {
        mean,
        min: values.iter().copied().fold(f64::INFINITY, f64::min),
        max: values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        variance,
    })
}

/// A recorded number as the exact decimal the log shows for it. Verdicts use
/// this value, so 0.1 means one tenth and a verdict can be checked by hand
/// from the log. The text comes from the log's own encoder: where two
/// shortest decimals are equally close, another formatter may pick the other.
fn decimal(value: f64) -> Option<BigRational> {
    let text = serde_json::to_string(&value).ok()?;
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.as_str()),
    };
    let (mantissa, exponent) = match digits.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
        None => (digits, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let numerator: BigInt = format!("{whole}{fraction}").parse().ok()?;
    let exponent = i64::from(exponent) - i64::try_from(fraction.len()).ok()?;
    let power = num_traits::pow(
        BigInt::from(10),
        usize::try_from(exponent.unsigned_abs()).ok()?,
    );
    let value = if exponent < 0 {
        BigRational::new(numerator, power)
    } else {
        BigRational::from_integer(numerator * power)
    };
    Some(if negative { -value } else { value })
}

/// The mean and sample variance of an arm as exact fractions of the recorded
/// decimals, so the verdict is decided without rounding: no accumulated error
/// at many trials and no underflow at tiny magnitudes.
struct Exact {
    mean: BigRational,
    variance: BigRational,
    count: BigRational,
}

fn exact(values: &[f64]) -> Option<Exact> {
    if values.is_empty() {
        return None;
    }
    let mut sum = BigRational::zero();
    let mut squares = BigRational::zero();
    for value in values {
        let value = decimal(*value)?;
        squares += &value * &value;
        sum += value;
    }
    let count = BigRational::from_integer(BigInt::from(values.len()));
    let variance = if values.len() > 1 {
        (squares - &sum * &sum / &count) / (&count - BigRational::one())
    } else {
        BigRational::zero()
    };
    Some(Exact {
        mean: sum / &count,
        variance,
        count,
    })
}

fn exact_stock_bounds(bounds: StockBounds) -> Option<(BigRational, BigRational)> {
    Some((
        BigRational::from_float(bounds.certain_mm3.get())?,
        BigRational::from_float(bounds.possible_mm3.get())?,
    ))
}

fn published_stock_bound(value: &BigRational, lower: bool) -> Option<Number> {
    let rounded = value.to_f64()?;
    let binary = BigRational::from_float(rounded)?;
    let text = decimal(rounded)?;
    let outward = if lower && (&binary > value || &text > value) {
        rounded.next_down()
    } else if !lower && (&binary < value || &text < value) {
        rounded.next_up()
    } else {
        rounded
    };
    Number::new(outward).ok()
}

fn published_stock_range((lower, upper): &(BigRational, BigRational)) -> Option<StockBounds> {
    Some(StockBounds {
        certain_mm3: published_stock_bound(lower, true)?,
        possible_mm3: published_stock_bound(upper, false)?,
    })
}

struct ArmData {
    summary: ArmSummary,
    exact: Option<Exact>,
    stock_bounds: Option<(BigRational, BigRational)>,
    limit_breaches: Vec<String>,
}

struct TrialInput {
    truth: TruthKind,
    outcome: Outcome,
    measurements: BTreeMap<String, Number>,
    evidence: Vec<Digest>,
    note: Option<String>,
    stock_model: Option<StockRun>,
    attempt: Option<u32>,
}

impl ArmData {
    /// The limit breaches to report: the first few, then a count of the rest.
    fn breaches(&self) -> Vec<String> {
        let mut listed: Vec<String> = self
            .limit_breaches
            .iter()
            .take(MAX_REASONS)
            .cloned()
            .collect();
        let more = self.limit_breaches.len() - listed.len();
        if more > 0 {
            listed.push(format!("and {more} more trial value(s) outside a limit"));
        }
        listed
    }
}

impl Experiment {
    /// A trial must be the next try on its arm. A number already used means someone
    /// else recorded that try, so recording it again would count one try twice.
    fn check_attempt(&self, arm: &str, attempt: u32) -> Result<()> {
        let held: Vec<&Trial> = self
            .trials
            .iter()
            .filter(|trial| trial.arm == arm)
            .collect();
        let next = held.len() + 1;
        if attempt as usize == next {
            return Ok(());
        }
        let detail = match attempt.checked_sub(1).and_then(|at| held.get(at as usize)) {
            Some(trial) => format!(
                "attempt {attempt} on arm {arm} is already recorded as trial {} by {}; the next is attempt {next}. Another runner may be working on this experiment: do not record this result as a later attempt",
                trial.n, trial.actor
            ),
            None => format!("attempt {attempt} on arm {arm} is out of order; the next is attempt {next}"),
        };
        Err(Error::invalid("attempt", detail))
    }

    /// A completed trial must bring something of its own. The noise test reads
    /// the spread between trials, and one result recorded three times has none.
    ///
    /// A measured trial may share no evidence with another: one measurement is
    /// one trial. A simulated trial may share an input file, but not all of its
    /// evidence: a calculation that gives the same files gave the same result.
    fn check_evidence_is_new(&self, truth: TruthKind, evidence: &[Digest]) -> Result<()> {
        let used_by = |digest: &Digest| {
            self.trials
                .iter()
                .find(|trial| trial.evidence.contains(digest))
        };
        let used: Vec<(&Digest, &Trial)> = evidence
            .iter()
            .filter_map(|digest| used_by(digest).map(|trial| (digest, trial)))
            .collect();
        let Some((digest, trial)) = used.first() else {
            return Ok(());
        };
        let held = format!(
            "{digest} already backs trial {} on arm {}",
            trial.n, trial.arm
        );
        match truth {
            TruthKind::Measured => Err(Error::invalid(
                "trial evidence",
                format!("{held}: one measurement is one trial. Measure again and store the new report; if every trial shares a file, such as a calibration certificate, name it in the note instead"),
            )),
            TruthKind::Simulated if used.len() == evidence.len() => Err(Error::invalid(
                "trial evidence",
                format!("{held}, and this trial has no other: a calculation that gives the same files again is one result, not another trial. Change an input the comparison varies, and change it on every arm"),
            )),
            TruthKind::Simulated => Ok(()),
        }
    }

    fn check_stock_trial(&self, arm: &str, run: &StockRun) -> Result<()> {
        for trial in &self.trials {
            if let Some(previous) = &trial.stock_model {
                if previous.setup != run.setup {
                    return Err(Error::invalid(
                        "stock trial setup",
                        "use the same blank, grid, machine, work offset and tool tolerances across all arms",
                    ));
                }
                if let (Some(current), Some(previous)) =
                    (run.sweep_subdivisions, previous.sweep_subdivisions)
                {
                    if current != previous {
                        return Err(Error::invalid(
                            "stock trial sweep",
                            "all sweeps in an experiment must use the same subdivision count",
                        ));
                    }
                }
                if trial.arm == arm && previous.input == run.input {
                    return Err(Error::invalid(
                        "stock trial input",
                        format!("already recorded as trial {} on arm {arm}", trial.n),
                    ));
                }
            } else if self.spec.criterion.evidence == TruthKind::Simulated
                && trial.truth == TruthKind::Simulated
                && trial.outcome == Outcome::Completed
            {
                return Err(Error::invalid(
                    "stock trial evidence",
                    "cannot mix completed stock-model and externally supplied trials in a simulated verdict",
                ));
            }
        }
        Ok(())
    }

    fn arm_data(&self, arm: &str, stock: bool) -> Result<ArmData> {
        let criterion = &self.spec.criterion;
        let mut values = Vec::new();
        let mut failed = 0;
        let mut excluded = 0;
        let mut limit_breaches = Vec::new();
        let mut stock_lower = BigRational::zero();
        let mut stock_upper = BigRational::zero();
        let mut stock_count = 0;
        let mut stock_min: Option<StockBounds> = None;
        let mut stock_max: Option<StockBounds> = None;
        for trial in self.trials.iter().filter(|trial| trial.arm == arm) {
            if trial.truth != criterion.evidence {
                excluded += 1;
                continue;
            }
            if matches!(trial.outcome, Outcome::Failed { .. }) {
                failed += 1;
                continue;
            }
            if let Some(value) = trial.measurements.get(&criterion.primary) {
                values.push(value.get());
                if stock {
                    if let Some((bounds, (lower, upper))) = trial
                        .stock_model
                        .as_ref()
                        .and_then(|run| run.bounds(&trial.measurements))
                        .and_then(|bounds| Some((bounds, exact_stock_bounds(bounds)?)))
                    {
                        stock_lower += lower;
                        stock_upper += upper;
                        stock_count += 1;
                        stock_min = Some(
                            stock_min
                                .map_or(bounds, |min| min.component_extreme(bounds, |a, b| a < b)),
                        );
                        stock_max = Some(
                            stock_max
                                .map_or(bounds, |max| max.component_extreme(bounds, |a, b| a > b)),
                        );
                    }
                }
            }
            for limit in &criterion.limits {
                let Some(value) = trial.measurements.get(&limit.metric) else {
                    continue;
                };
                let below = limit.min.is_some_and(|min| *value < min);
                let above = limit.max.is_some_and(|max| *value > max);
                if below || above {
                    limit_breaches.push(format!(
                        "trial {} has {} = {}, outside its limit",
                        trial.n,
                        limit.metric,
                        value.get()
                    ));
                }
            }
        }
        let stats = if stock { None } else { stats(&values) };
        let number =
            |pick: fn(&Stats) -> f64| stats.as_ref().map(pick).map(Number::new).transpose();
        // Widely scattered trials can have a spread above the largest
        // recordable number. It is then left out; the verdict does not use it.
        let std_dev = stats
            .as_ref()
            .and_then(|s| Number::new(s.variance.sqrt()).ok());
        let stock_bounds = (stock_count != 0 && stock_count == values.len()).then(|| {
            let count = BigInt::from(stock_count);
            (stock_lower / &count, stock_upper / &count)
        });
        let stock_mean_bounds = stock_bounds.as_ref().and_then(published_stock_range);
        let publish_extreme = |bounds| published_stock_range(&exact_stock_bounds(bounds)?);
        Ok(ArmData {
            summary: ArmSummary {
                arm: arm.to_owned(),
                counted: values.len() as u32,
                failed,
                excluded,
                mean: number(|s| s.mean)?,
                min: number(|s| s.min)?,
                max: number(|s| s.max)?,
                std_dev,
                improvement_percent: None,
                stock_mean_bounds,
                stock_min_bounds: stock_bounds
                    .as_ref()
                    .and(stock_min)
                    .and_then(publish_extreme),
                stock_max_bounds: stock_bounds
                    .as_ref()
                    .and(stock_max)
                    .and_then(publish_extreme),
                verdict: None,
                reasons: Vec::new(),
            },
            exact: if stock { None } else { exact(&values) },
            stock_bounds,
            limit_breaches,
        })
    }

    /// Reduces the recorded trials to a verdict for each candidate arm,
    /// using only the rule fixed when the experiment was opened.
    pub fn conclude(&self) -> Result<Conclusion> {
        let criterion = &self.spec.criterion;
        let better = self
            .spec
            .metrics
            .get(&criterion.primary)
            .map(|metric| metric.better)
            .ok_or_else(|| Error::not_found("metric", &criterion.primary))?;
        let stock = criterion.evidence == TruthKind::Simulated
            && self.trials.iter().any(|trial| trial.stock_model.is_some());
        let mut baseline = self.arm_data(&self.spec.baseline, stock)?;
        // Limits say what a candidate must achieve to be promoted. The
        // baseline is the comparison, so its breaches are reported, not judged.
        baseline.summary.reasons = baseline.breaches();
        let mut candidates = Vec::new();
        for arm in self
            .spec
            .arms
            .keys()
            .filter(|arm| **arm != self.spec.baseline)
        {
            let mut data = self.arm_data(arm, stock)?;
            let (verdict, reasons, improvement) = if stock {
                judge_stock(criterion, better, &baseline, &data)?
            } else {
                judge(criterion, better, &baseline, &data)?
            };
            data.summary.verdict = Some(verdict);
            data.summary.reasons = reasons;
            data.summary.improvement_percent = improvement;
            candidates.push(data.summary);
        }
        Ok(Conclusion {
            rule: if stock {
                STOCK_VERDICT_RULE
            } else {
                VERDICT_RULE
            }
            .to_owned(),
            evidence: criterion.evidence,
            baseline: baseline.summary,
            candidates,
        })
    }
}

fn judgment_prerequisites(
    criterion: &Criterion,
    baseline: &ArmData,
    candidate: &ArmData,
) -> Option<(Verdict, Vec<String>)> {
    if candidate.summary.failed > criterion.max_failed_trials {
        let reason = format!(
            "{} trial(s) failed; the experiment tolerates {}",
            candidate.summary.failed, criterion.max_failed_trials
        );
        return Some((Verdict::NotSupported, vec![reason]));
    }
    if !candidate.limit_breaches.is_empty() {
        return Some((Verdict::NotSupported, candidate.breaches()));
    }
    let mut missing = Vec::new();
    for (name, data) in [("baseline", baseline), ("candidate", candidate)] {
        if data.summary.counted < criterion.min_trials {
            missing.push(format!(
                "the {name} has {} counted trial(s) of the {} needed",
                data.summary.counted, criterion.min_trials
            ));
        }
    }
    (!missing.is_empty()).then_some((Verdict::Inconclusive, missing))
}

fn judge_stock(
    criterion: &Criterion,
    better: Better,
    baseline: &ArmData,
    candidate: &ArmData,
) -> Result<(Verdict, Vec<String>, Option<Number>)> {
    if let Some((verdict, reasons)) = judgment_prerequisites(criterion, baseline, candidate) {
        return Ok((verdict, reasons, None));
    }
    let reason = |verdict, message: &str| (verdict, vec![message.to_owned()], None);
    let (Some((base_lo, base_hi)), Some((cand_lo, cand_hi))) =
        (&baseline.stock_bounds, &candidate.stock_bounds)
    else {
        return Ok(reason(
            Verdict::Inconclusive,
            "both remaining-volume bounds are required for every counted stock trial",
        ));
    };
    let (gain, scale, worse) = match better {
        Better::Lower => (base_lo - cand_hi, base_lo, cand_lo > base_hi),
        Better::Higher => (cand_lo - base_hi, base_hi, cand_hi < base_lo),
    };
    if worse {
        return Ok(reason(
            Verdict::NotSupported,
            "the candidate's mean stock-volume range is strictly worse than the baseline's",
        ));
    }
    if !gain.is_positive() {
        return Ok(reason(
            Verdict::Inconclusive,
            "the mean stock-volume ranges overlap or touch",
        ));
    }
    if scale.is_zero() {
        return Ok(reason(
            Verdict::Inconclusive,
            "the compared baseline bound is zero, so a percentage cannot be formed",
        ));
    }
    let required = criterion.min_improvement_percent.get();
    let threshold = decimal(required)
        .ok_or_else(|| Error::invalid("criterion", "the required improvement is not finite"))?;
    let percent = gain * BigInt::from(100) / scale;
    let display_percent = percent.to_f64().and_then(|p| Number::new(p).ok());
    let shown = display_percent.map_or_else(
        || "too large to show".to_owned(),
        |p| format!("about {}%", p.get()),
    );
    if percent < threshold {
        let reason = format!("guaranteed improvement is {shown}, below the {required}% required");
        return Ok((Verdict::NotSupported, vec![reason], display_percent));
    }
    let reason = format!(
        "the mean stock-volume ranges separate with guaranteed improvement of {shown}, at least the {required}% required"
    );
    Ok((Verdict::Supported, vec![reason], display_percent))
}

fn judge(
    criterion: &Criterion,
    better: Better,
    baseline: &ArmData,
    candidate: &ArmData,
) -> Result<(Verdict, Vec<String>, Option<Number>)> {
    // Decided in exact fractions. The recorded percentage is the nearest
    // number for display, left out when it is too large to record.
    let hundred = BigRational::from_integer(BigInt::from(100));
    let mut compared = None;
    let mut percent = None;
    if let (Some(base), Some(cand)) = (&baseline.exact, &candidate.exact) {
        let gain = match better {
            Better::Lower => &base.mean - &cand.mean,
            Better::Higher => &cand.mean - &base.mean,
        };
        let scale = base.mean.abs();
        if !scale.is_zero() {
            percent = (&gain * &hundred / &scale).to_f64();
        }
        let error_squared = &base.variance / &base.count + &cand.variance / &cand.count;
        compared = Some((gain, scale, error_squared));
    }
    let improvement = percent.and_then(|value| Number::new(value).ok());

    if let Some((verdict, reasons)) = judgment_prerequisites(criterion, baseline, candidate) {
        return Ok((verdict, reasons, improvement));
    }
    let Some((gain, scale, error_squared)) = compared else {
        return Ok((
            Verdict::Inconclusive,
            vec!["there are no counted trials".to_owned()],
            improvement,
        ));
    };
    if scale.is_zero() {
        let reason = "the baseline mean is zero, so a percentage cannot be formed";
        return Ok((Verdict::Inconclusive, vec![reason.to_owned()], None));
    }
    let required = criterion.min_improvement_percent.get();
    let shown = percent.map_or_else(|| "too large to show".to_owned(), |p| format!("about {p}%"));
    let threshold = decimal(required)
        .ok_or_else(|| Error::invalid("criterion", "the required improvement is not finite"))?;
    if &gain * &hundred < threshold * &scale {
        let reason = format!("improvement is {shown}, below the {required}% required");
        return Ok((Verdict::NotSupported, vec![reason], improvement));
    }
    // gain > 2 standard errors, compared as squares so no root is taken.
    let four = BigRational::from_integer(BigInt::from(4));
    if !gain.is_positive() {
        let reason = "the candidate is not better than the baseline";
        return Ok((Verdict::Inconclusive, vec![reason.to_owned()], improvement));
    }
    let noise_squared = four * &error_squared;
    if &gain * &gain <= noise_squared {
        // Shown as a ratio, which has no unit and cannot underflow.
        let ratio = (noise_squared / (&gain * &gain))
            .to_f64()
            .map_or(f64::NAN, f64::sqrt);
        let reason = format!(
            "the difference is within trial-to-trial noise (2 standard errors are {ratio:.2} times the difference); run more trials"
        );
        return Ok((Verdict::Inconclusive, vec![reason], improvement));
    }
    let reason =
        format!("improvement is {shown}, at least the {required}% required, and clear of noise");
    Ok((Verdict::Supported, vec![reason], improvement))
}

impl ResearchState {
    /// Works out each recorded conclusion again from its trials, for
    /// `verify`. A conclusion made by a rule this code does not know is left
    /// as it was recorded.
    pub(crate) fn rederive_conclusions(&self) -> Result<()> {
        for (id, record) in &self.experiments {
            let Some(conclusion) = &record.conclusion else {
                continue;
            };
            if ![VERDICT_RULE, STOCK_VERDICT_RULE].contains(&conclusion.rule.as_str()) {
                continue;
            }
            if record.conclude()? != *conclusion {
                return Err(Error::invalid(
                    "conclusion",
                    format!("of experiment {id} does not follow from its recorded trials"),
                ));
            }
        }
        Ok(())
    }

    fn experiment(&self, id: &ExperimentId) -> Result<&Experiment> {
        self.experiments
            .get(id)
            .ok_or_else(|| Error::not_found("experiment", id))
    }

    fn open_experiment(&self, id: &ExperimentId) -> Result<&Experiment> {
        let experiment = self.experiment(id)?;
        if experiment.conclusion.is_some() {
            return Err(Error::invalid(
                "experiment",
                format!("{id} is concluded; open a new experiment to continue the work"),
            ));
        }
        Ok(experiment)
    }

    /// Practices in force for a subject whose conditions include every given pair.
    pub fn active_practices<'a>(
        &'a self,
        subject: Option<Subject>,
        conditions: &'a BTreeMap<String, String>,
    ) -> impl Iterator<Item = (&'a PracticeId, &'a Practice)> {
        self.practices.iter().filter(move |(_, practice)| {
            practice.retired.is_none()
                && subject.is_none_or(|subject| practice.subject == subject)
                && conditions
                    .iter()
                    .all(|(key, value)| practice.conditions.get(key) == Some(value))
        })
    }

    fn plan_trial(
        &self,
        experiment: ExperimentId,
        arm: String,
        input: TrialInput,
    ) -> Result<(ResearchEvent, ToolResult)> {
        let found = self.open_experiment(&experiment)?;
        let n = found.trials.len() as u32 + 1;
        let summary = if input.stock_model.is_some() {
            format!("Recorded simulated stock trial {n} of {experiment} on arm {arm}.")
        } else {
            format!("Recorded trial {n} of {experiment} on arm {arm}.")
        };
        let mut result = ToolResult::success(summary)
            .meta("experiment", experiment.as_str())
            .meta("trial", n)
            .next("Record further trials, or close the experiment with conclude_experiment.");
        if input.stock_model.is_some() {
            result = result.meta("truth", "simulated");
        }
        if input.truth != found.spec.criterion.evidence {
            result.findings.push(format!(
                "This trial is {} and the experiment counts only {} trials, so it is kept but not counted.",
                truth_name(input.truth),
                truth_name(found.spec.criterion.evidence)
            ));
        }
        result.artifacts = input.evidence.clone();
        let record = ResearchEvent::TrialRecorded {
            experiment,
            n,
            arm,
            truth: input.truth,
            outcome: input.outcome,
            measurements: input.measurements,
            evidence: input.evidence,
            note: input.note,
            stock_model: input.stock_model,
            attempt: input.attempt,
        };
        Ok((record, result))
    }

    /// Turns a command into the record to append and the reply to give.
    /// Changes nothing.
    pub fn plan(&self, command: ResearchCommand) -> Result<(ResearchEvent, ToolResult)> {
        Ok(match command {
            ResearchCommand::OpenExperiment { experiment, spec } => {
                spec.check_decisive()?;
                let result = ToolResult::success(format!(
                    "Opened experiment {experiment} with {} arms; each needs {} {} trials.",
                    spec.arms.len(),
                    spec.criterion.min_trials,
                    truth_name(spec.criterion.evidence)
                ))
                .meta("experiment", experiment.as_str())
                .next("Store each trial's evidence with add_artifact, then record it with record_trial.");
                (ResearchEvent::ExperimentOpened { experiment, spec }, result)
            }
            ResearchCommand::RecordTrial {
                experiment,
                arm,
                attempt,
                truth,
                outcome,
                measurements,
                evidence,
                note,
            } => self.plan_trial(
                experiment,
                arm,
                TrialInput {
                    truth,
                    outcome,
                    measurements,
                    evidence,
                    note,
                    stock_model: None,
                    attempt: Some(attempt),
                },
            )?,
            ResearchCommand::RecordStockTrial(stock) => self.plan_trial(
                stock.experiment,
                stock.arm,
                TrialInput {
                    truth: TruthKind::Simulated,
                    outcome: Outcome::Completed,
                    measurements: stock.measurements,
                    evidence: vec![stock.evidence],
                    note: None,
                    stock_model: Some(stock.run),
                    attempt: None,
                },
            )?,
            ResearchCommand::ConcludeExperiment { experiment } => {
                let conclusion = self.open_experiment(&experiment)?.conclude()?;
                let verdicts: Vec<String> = conclusion
                    .candidates
                    .iter()
                    .map(|summary| {
                        let verdict = summary.verdict.map_or("unjudged", Verdict::as_str);
                        format!("{} is {verdict}", summary.arm)
                    })
                    .collect();
                let mut result = ToolResult::success(format!(
                    "Concluded experiment {experiment}: {}.",
                    verdicts.join(", ")
                ))
                .meta("experiment", experiment.as_str())
                .meta("conclusion", serde_json::to_value(&conclusion)?);
                for reason in &conclusion.baseline.reasons {
                    result
                        .findings
                        .push(format!("baseline {}: {reason}", conclusion.baseline.arm));
                }
                for summary in &conclusion.candidates {
                    for reason in &summary.reasons {
                        result.findings.push(format!("{}: {reason}", summary.arm));
                    }
                    if summary.verdict == Some(Verdict::Supported) {
                        result = result.next(format!(
                            "Promote arm {} with promote_practice so planners can find it.",
                            summary.arm
                        ));
                    }
                }
                if result.next_actions.is_empty() {
                    result = result.next(
                        "Nothing can be promoted. Open a new experiment to test a changed idea or gather more trials.",
                    );
                }
                let record = ResearchEvent::ExperimentConcluded {
                    experiment,
                    conclusion,
                };
                (record, result)
            }
            ResearchCommand::PromotePractice {
                practice,
                experiment,
                arm,
                statement,
            } => {
                let result = ToolResult::success(format!(
                    "Promoted arm {arm} of experiment {experiment} to practice {practice}."
                ))
                .meta("practice", practice.as_str())
                .meta("experiment", experiment.as_str());
                let record = ResearchEvent::PracticePromoted {
                    practice,
                    experiment,
                    arm,
                    statement,
                };
                (record, result)
            }
            ResearchCommand::RetirePractice { practice, reason } => {
                let result = ToolResult::success(format!("Retired practice {practice}."))
                    .meta("practice", practice.as_str());
                (ResearchEvent::PracticeRetired { practice, reason }, result)
            }
        })
    }

    /// Size limits for new records. Kept apart from [`Self::check`] so older
    /// records still replay if a limit is tightened.
    pub fn check_limits(record: &ResearchEvent) -> Result<()> {
        match record {
            ResearchEvent::ExperimentOpened { .. } | ResearchEvent::ExperimentConcluded { .. } => {}
            ResearchEvent::TrialRecorded {
                outcome,
                evidence,
                note,
                ..
            } => {
                if crate::rules::over(evidence.len(), MAX_TRIAL_EVIDENCE) {
                    return Err(Error::invalid(
                        "trial evidence",
                        format!("names more than {MAX_TRIAL_EVIDENCE} artifacts"),
                    ));
                }
                if let Outcome::Failed { reason } = outcome {
                    check_text("failure reason", reason, MAX_TEXT_LEN)?;
                    check_no_credential("failure reason", reason)?;
                }
                if let Some(note) = note {
                    check_text("trial note", note, MAX_TEXT_LEN)?;
                    check_no_credential("trial note", note)?;
                }
            }
            ResearchEvent::PracticePromoted { statement, .. } => {
                check_text("practice statement", statement, MAX_TEXT_LEN)?;
                check_no_credential("practice statement", statement)?;
            }
            ResearchEvent::PracticeRetired { reason, .. } => {
                check_text("retirement reason", reason, MAX_TEXT_LEN)?;
                check_no_credential("retirement reason", reason)?;
            }
        }
        Ok(())
    }

    /// Checks that `record` is allowed in this state. Used before a record is
    /// written and again when it is replayed.
    pub fn check(
        &self,
        record: &ResearchEvent,
        artifacts: &BTreeMap<Digest, ArtifactInfo>,
    ) -> Result<()> {
        match record {
            ResearchEvent::ExperimentOpened { experiment, spec } => {
                if self.experiments.contains_key(experiment) {
                    return Err(Error::invalid(
                        "experiment id",
                        format!("experiment {experiment} already exists"),
                    ));
                }
                spec.validate()
            }
            ResearchEvent::TrialRecorded {
                experiment,
                n,
                arm,
                outcome,
                measurements,
                evidence,
                stock_model,
                truth,
                attempt,
                ..
            } => {
                let found = self.open_experiment(experiment)?;
                if crate::rules::over(found.trials.len() + 1, MAX_TRIALS) {
                    return Err(Error::invalid(
                        "trial",
                        format!("the experiment already holds {MAX_TRIALS} trials"),
                    ));
                }
                if *n as usize != found.trials.len() + 1 {
                    return Err(Error::invalid("trial", "its number is out of order"));
                }
                if !found.spec.arms.contains_key(arm) {
                    return Err(Error::invalid(
                        "arm",
                        format!("{arm} is not an arm of experiment {experiment}"),
                    ));
                }
                if let Some(attempt) = attempt {
                    found.check_attempt(arm, *attempt)?;
                }
                if let Some(run) = stock_model {
                    if *truth != TruthKind::Simulated || *outcome != Outcome::Completed {
                        return Err(Error::invalid(
                            "stock trial",
                            "a stock-model trial must be completed and simulated",
                        ));
                    }
                    found.check_stock_trial(arm, run)?;
                    run.check_bounds(measurements)?;
                } else if *truth == TruthKind::Simulated
                    && *outcome == Outcome::Completed
                    && found.spec.criterion.evidence == TruthKind::Simulated
                    && found.trials.iter().any(|trial| trial.stock_model.is_some())
                {
                    return Err(Error::invalid(
                        "stock trial evidence",
                        "cannot mix completed stock-model and externally supplied trials in a simulated verdict",
                    ));
                }
                for metric in measurements.keys() {
                    if !found.spec.metrics.contains_key(metric) {
                        return Err(Error::invalid(
                            "measurement",
                            format!("{metric} is not a metric of experiment {experiment}"),
                        ));
                    }
                }
                match outcome {
                    Outcome::Completed => {
                        for metric in found.spec.required_metrics() {
                            if !measurements.contains_key(metric) {
                                return Err(Error::invalid(
                                    "measurement",
                                    format!("a completed trial must report {metric}"),
                                ));
                            }
                        }
                        if evidence.is_empty() {
                            return Err(Error::invalid(
                                "trial evidence",
                                "a completed trial must name at least one stored artifact, such as a measurement report or a simulation log",
                            ));
                        }
                    }
                    Outcome::Failed { reason } => {
                        if reason.trim().is_empty() {
                            return Err(Error::invalid("failure reason", "it is empty"));
                        }
                    }
                }
                for artifact in evidence {
                    if !artifacts.contains_key(artifact) {
                        return Err(Error::not_found("artifact", artifact));
                    }
                }
                // Older logs may hold a trial that repeats another's evidence; they still read.
                if crate::rules::admitting() && *outcome == Outcome::Completed {
                    found.check_evidence_is_new(*truth, evidence)?;
                }
                Ok(())
            }
            ResearchEvent::ExperimentConcluded {
                experiment,
                conclusion,
            } => {
                let found = self.open_experiment(experiment)?;
                let arms_match = conclusion.baseline.arm == found.spec.baseline
                    && conclusion.candidates.len() + 1 == found.spec.arms.len()
                    && conclusion
                        .candidates
                        .iter()
                        .all(|summary| found.spec.arms.contains_key(&summary.arm));
                if !arms_match || conclusion.evidence != found.spec.criterion.evidence {
                    return Err(Error::invalid(
                        "conclusion",
                        "it does not match the experiment's arms and pass rule",
                    ));
                }
                Ok(())
            }
            ResearchEvent::PracticePromoted {
                practice,
                experiment,
                arm,
                statement,
            } => {
                if self.practices.contains_key(practice) {
                    return Err(Error::invalid(
                        "practice id",
                        format!("practice {practice} already exists"),
                    ));
                }
                if statement.trim().is_empty() {
                    return Err(Error::invalid("practice statement", "it is empty"));
                }
                let found = self.experiment(experiment)?;
                let Some(conclusion) = &found.conclusion else {
                    return Err(Error::invalid(
                        "experiment",
                        format!("{experiment} is not concluded; run conclude_experiment first"),
                    ));
                };
                let summary = conclusion.candidate(arm).ok_or_else(|| {
                    Error::invalid(
                        "arm",
                        format!("{arm} is not a candidate arm of experiment {experiment}"),
                    )
                })?;
                if summary.verdict != Some(Verdict::Supported) {
                    return Err(Error::invalid(
                        "arm",
                        format!(
                            "{arm} was {}; only a supported result can be promoted",
                            summary.verdict.map_or("unjudged", Verdict::as_str)
                        ),
                    ));
                }
                let already = self.practices.iter().find(|(_, existing)| {
                    existing.experiment == *experiment
                        && existing.arm == *arm
                        && existing.retired.is_none()
                });
                if let Some((existing, _)) = already {
                    return Err(Error::invalid(
                        "practice",
                        format!("this result is already in force as practice {existing}"),
                    ));
                }
                Ok(())
            }
            ResearchEvent::PracticeRetired { practice, reason } => {
                let found = self
                    .practices
                    .get(practice)
                    .ok_or_else(|| Error::not_found("practice", practice))?;
                if found.retired.is_some() {
                    return Err(Error::invalid(
                        "practice",
                        format!("{practice} is already retired"),
                    ));
                }
                if reason.trim().is_empty() {
                    return Err(Error::invalid("retirement reason", "it is empty"));
                }
                Ok(())
            }
        }
    }

    /// Applies a record that has passed [`Self::check`].
    pub fn apply(&mut self, record: &ResearchEvent, actor: &ActorId, at_ms: u64) -> Result<()> {
        match record {
            ResearchEvent::ExperimentOpened { experiment, spec } => {
                self.experiments.insert(
                    experiment.clone(),
                    Experiment {
                        spec: spec.clone(),
                        opened_by: actor.clone(),
                        opened_at_ms: at_ms,
                        trials: Vec::new(),
                        conclusion: None,
                    },
                );
            }
            ResearchEvent::TrialRecorded {
                experiment,
                n,
                arm,
                truth,
                outcome,
                measurements,
                evidence,
                note,
                stock_model,
                attempt,
            } => {
                let found = self
                    .experiments
                    .get_mut(experiment)
                    .ok_or_else(|| Error::not_found("experiment", experiment))?;
                found.trials.push(Trial {
                    n: *n,
                    arm: arm.clone(),
                    truth: *truth,
                    outcome: outcome.clone(),
                    measurements: measurements.clone(),
                    evidence: evidence.clone(),
                    note: note.clone(),
                    actor: actor.clone(),
                    at_ms,
                    stock_model: stock_model.clone(),
                    attempt: *attempt,
                });
            }
            ResearchEvent::ExperimentConcluded {
                experiment,
                conclusion,
            } => {
                let found = self
                    .experiments
                    .get_mut(experiment)
                    .ok_or_else(|| Error::not_found("experiment", experiment))?;
                found.conclusion = Some(conclusion.clone());
            }
            ResearchEvent::PracticePromoted {
                practice,
                experiment,
                arm,
                statement,
            } => {
                let found = self.experiment(experiment)?;
                let conclusion = found
                    .conclusion
                    .as_ref()
                    .ok_or_else(|| Error::not_found("conclusion", experiment))?;
                let result = conclusion
                    .candidate(arm)
                    .ok_or_else(|| Error::not_found("arm", arm))?;
                let promoted = Practice {
                    experiment: experiment.clone(),
                    arm: arm.clone(),
                    statement: statement.clone(),
                    subject: found.spec.subject,
                    conditions: found.spec.conditions.clone(),
                    parameters: found.spec.arms.get(arm).cloned().unwrap_or_default(),
                    evidence: conclusion.evidence,
                    rule: conclusion.rule.clone(),
                    result: result.clone(),
                    baseline: conclusion.baseline.clone(),
                    promoted_by: actor.clone(),
                    promoted_at_ms: at_ms,
                    retired: None,
                };
                self.practices.insert(practice.clone(), promoted);
            }
            ResearchEvent::PracticeRetired { practice, reason } => {
                let found = self
                    .practices
                    .get_mut(practice)
                    .ok_or_else(|| Error::not_found("practice", practice))?;
                found.retired = Some(Retirement {
                    reason: reason.clone(),
                    by: actor.clone(),
                    at_ms,
                });
            }
        }
        Ok(())
    }
}

fn truth_name(truth: TruthKind) -> &'static str {
    match truth {
        TruthKind::Measured => "measured",
        TruthKind::Simulated => "simulated",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_refuse_nan_and_infinity_and_fold_negative_zero() {
        assert!(Number::new(f64::NAN).is_err());
        assert!(Number::new(f64::INFINITY).is_err());
        assert!(serde_json::from_str::<Number>("1e400").is_err());
        let zero = Number::new(-0.0).unwrap();
        assert_eq!(serde_json::to_string(&zero).unwrap(), "0.0");
    }

    #[test]
    fn stats_use_the_sample_variance() {
        let found = stats(&[2.0, 4.0, 6.0]).unwrap();
        assert_eq!(found.mean, 4.0);
        assert_eq!(found.variance, 4.0);
        assert_eq!((found.min, found.max), (2.0, 6.0));
        assert!(stats(&[]).is_none());
    }

    #[test]
    fn stock_judgment_uses_the_least_favorable_endpoints_and_exact_threshold() {
        let criterion = Criterion {
            primary: "remaining_possible_mm3".into(),
            min_improvement_percent: Number::new(10.0).unwrap(),
            min_trials: 3,
            max_failed_trials: 0,
            limits: Vec::new(),
            evidence: TruthKind::Simulated,
        };
        let data = |lower: i32, upper: i32| ArmData {
            summary: ArmSummary {
                arm: String::new(),
                counted: 3,
                failed: 0,
                excluded: 0,
                mean: None,
                min: None,
                max: None,
                std_dev: None,
                improvement_percent: None,
                stock_mean_bounds: None,
                stock_min_bounds: None,
                stock_max_bounds: None,
                verdict: None,
                reasons: Vec::new(),
            },
            exact: None,
            stock_bounds: Some((
                BigRational::from_integer(lower.into()),
                BigRational::from_integer(upper.into()),
            )),
            limit_breaches: Vec::new(),
        };
        let base = data(100, 110);
        for (better, limits, verdict, percent) in [
            (Better::Lower, (70, 90), Verdict::Supported, Some(10.0)),
            (Better::Lower, (70, 91), Verdict::NotSupported, Some(9.0)),
            (Better::Lower, (70, 100), Verdict::Inconclusive, None),
            (Better::Higher, (121, 150), Verdict::Supported, Some(10.0)),
            (Better::Higher, (110, 150), Verdict::Inconclusive, None),
            (Better::Higher, (70, 90), Verdict::NotSupported, None),
        ] {
            let (actual, _, improvement) =
                judge_stock(&criterion, better, &base, &data(limits.0, limits.1)).unwrap();
            assert_eq!(actual, verdict);
            assert_eq!(improvement.map(Number::get), percent);
        }
        let point = |value| {
            let mut arm = data(0, 0);
            let value = Number::new(value).unwrap();
            arm.stock_bounds = exact_stock_bounds(StockBounds {
                certain_mm3: value,
                possible_mm3: value,
            });
            arm
        };
        // Exactly 10% lower in binary; shortest decimal endpoints give <10%.
        let base = point(10.0 / 16_777_216.0);
        let candidate = point(9.0 / 16_777_216.0);
        let (verdict, _, improvement) =
            judge_stock(&criterion, Better::Lower, &base, &candidate).unwrap();
        assert_eq!(verdict, Verdict::Supported);
        assert_eq!(improvement.map(Number::get), Some(10.0));
    }

    #[test]
    fn published_stock_bounds_enclose_the_exact_mean() {
        for value in [
            BigRational::new(1.into(), 3.into()),
            BigRational::new(5.into(), 3.into()),
            BigRational::from_float(0.1).unwrap(),
        ] {
            let lower = published_stock_bound(&value, true).unwrap().get();
            let upper = published_stock_bound(&value, false).unwrap().get();
            assert!(BigRational::from_float(lower).unwrap() <= value);
            assert!(BigRational::from_float(upper).unwrap() >= value);
            assert!(decimal(lower).unwrap() <= value);
            assert!(decimal(upper).unwrap() >= value);
        }
    }

    #[test]
    fn stock_extrema_enclose_the_modeled_volume_in_decimal() {
        let spec = serde_json::from_value(serde_json::json!({
            "title": "Stock extrema",
            "hypothesis": "A cut reduces stock volume.",
            "subject": "strategy",
            "conditions": {},
            "metrics": { "remaining_possible_mm3": {"unit": "mm3", "better": "lower"} },
            "arms": { "base": {}, "candidate": {} },
            "baseline": "base",
            "criterion": {
                "primary": "remaining_possible_mm3",
                "min_improvement_percent": 10,
                "min_trials": 3,
                "evidence": "simulated"
            }
        }))
        .unwrap();
        let actor = ActorId::parse("operator").unwrap();
        let lower = Number::new(0.3).unwrap();
        let upper = Number::new(0.4).unwrap();
        let experiment = Experiment {
            spec,
            opened_by: actor.clone(),
            opened_at_ms: 0,
            trials: vec![Trial {
                n: 1,
                arm: "base".to_owned(),
                truth: TruthKind::Simulated,
                outcome: Outcome::Completed,
                measurements: BTreeMap::from([("remaining_possible_mm3".to_owned(), upper)]),
                evidence: vec![],
                note: None,
                actor,
                at_ms: 0,
                stock_model: Some(StockRun {
                    setup: Digest::of(b"setup"),
                    input: Digest::of(b"input"),
                    sweep_subdivisions: None,
                    remaining: Some(StockBounds {
                        certain_mm3: lower,
                        possible_mm3: upper,
                    }),
                }),
                attempt: None,
            }],
            conclusion: None,
        };
        let summary = experiment.conclude().unwrap().baseline;
        let exact_lower = BigRational::from_float(lower.get()).unwrap();
        let exact_upper = BigRational::from_float(upper.get()).unwrap();
        assert!(decimal(lower.get()).unwrap() > exact_lower);
        assert!(decimal(upper.get()).unwrap() < exact_upper);
        for published in [summary.stock_min_bounds, summary.stock_max_bounds] {
            let published = published.unwrap();
            assert!(decimal(published.certain_mm3.get()).unwrap() <= exact_lower);
            assert!(decimal(published.possible_mm3.get()).unwrap() >= exact_upper);
        }
    }
}
