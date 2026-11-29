//! Run a stock-model trial and use the ordinary hub commands to keep its evidence.

use std::collections::BTreeMap;

use harness_kinematics::{
    stock::{CylinderExtent, Stock, VolumeBounds},
    Cutter, JointPose, Machine, MachineProfile, ToolAssembly, ToolSegment, ToolSettings, Vec3,
    WorkOffset,
};
use serde::{Deserialize, Serialize};

use super::{Number, ResearchCommand, ResearchState, TruthKind, MAX_TRIALS};
use crate::canonical;
use crate::state::ArtifactInfo;
use crate::{Command, Context, Digest, Error, ExperimentId, Hub, Result, ToolResult};

const MODEL: &str = "stock-model/1";
const MEDIA_TYPE: &str = "application/json";
const EVIDENCE_NAME: &str = "stock-model-trial.json";
const MAX_CUTS: usize = 256;
const MAX_WORK: u64 = 1 << 24;
const CERTAIN: &str = "remaining_certain_mm3";
const POSSIBLE: &str = "remaining_possible_mm3";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StockTrialSpec {
    blank: Blank,
    divisions: [u32; 3],
    machine: MachineProfile,
    tool: Tool,
    work_offset: WorkOffset,
    cuts: Vec<Cut>,
}

/// Identities of the fixed setup and the full input, kept in the trial event
/// so comparison and repeat checks also work after a log replay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockRun {
    pub(super) setup: Digest,
    pub(super) input: Digest,
    pub(super) sweep_subdivisions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) remaining: Option<StockBounds>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockBounds {
    pub certain_mm3: Number,
    pub possible_mm3: Number,
}

impl StockBounds {
    fn named(self) -> [(&'static str, Number); 2] {
        [(CERTAIN, self.certain_mm3), (POSSIBLE, self.possible_mm3)]
    }
}

impl StockRun {
    pub(super) fn bounds(&self, measurements: &BTreeMap<String, Number>) -> Option<StockBounds> {
        self.remaining.or_else(|| {
            Some(StockBounds {
                certain_mm3: *measurements.get(CERTAIN)?,
                possible_mm3: *measurements.get(POSSIBLE)?,
            })
        })
    }

    pub(super) fn check_bounds(&self, measurements: &BTreeMap<String, Number>) -> Result<()> {
        if let Some(bounds) = self.bounds(measurements) {
            if bounds.certain_mm3.get() < 0.0
                || bounds.certain_mm3 > bounds.possible_mm3
                || bounds
                    .named()
                    .iter()
                    .any(|(name, value)| measurements.get(*name).is_some_and(|m| m != value))
            {
                return Err(Error::invalid(
                    "stock bounds",
                    "expected ordered nonnegative bounds matching declared measurements",
                ));
            }
        }
        Ok(())
    }
}

/// A computed trial prepared by this module, not a caller-provided result.
#[derive(Clone, Debug)]
pub struct StockTrial {
    pub(super) experiment: ExperimentId,
    pub(super) arm: String,
    pub(super) measurements: BTreeMap<String, Number>,
    pub(super) evidence: Digest,
    pub(super) run: StockRun,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Blank {
    Box {
        inner: [Vec3; 2],
        outer: [Vec3; 2],
    },
    RoundBar {
        origin_mm: Vec3,
        axis: Vec3,
        inner: CylinderExtent,
        outer: CylinderExtent,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    gauge_length_mm: f64,
    cutter: Cutter,
    shank: ToolSegment,
    holder: ToolSegment,
    spindle_nose: ToolSegment,
    #[serde(default)]
    settings: ToolSettings,
    /// [Inward, outward] radial tolerance; zero declares the profile exact.
    cutter_radial_tolerance_mm: [f64; 2],
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Cut {
    Stationary {
        joints: JointPose,
    },
    Sweep {
        start: JointPose,
        end: JointPose,
        subdivisions: u32,
    },
}

#[derive(Serialize)]
struct Evidence<'a> {
    model: &'static str,
    truth: TruthKind,
    experiment: &'a ExperimentId,
    arm: &'a str,
    input: &'a StockTrialSpec,
    initial: VolumeBounds,
    remaining: VolumeBounds,
    measurements: &'a BTreeMap<String, Number>,
    stock_model: &'a StockRun,
}

fn input_digest<T: Serialize>(value: &T) -> Result<Digest> {
    fn canonicalize_zero(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => fields.values_mut().for_each(canonicalize_zero),
            serde_json::Value::Array(items) => items.iter_mut().for_each(canonicalize_zero),
            serde_json::Value::Number(number)
                if number.is_f64() && number.as_f64() == Some(0.0) =>
            {
                *value = serde_json::Value::from(0.0);
            }
            _ => {}
        }
    }

    let mut value = serde_json::to_value(value)?;
    canonicalize_zero(&mut value);
    canonical::digest(&value)
}

impl StockTrialSpec {
    fn check_budget(&self) -> Result<()> {
        if !(1..=MAX_CUTS).contains(&self.cuts.len()) {
            return Err(Error::invalid(
                "stock trial cuts",
                format!("expected 1 to {MAX_CUTS} cuts"),
            ));
        }
        // Bound aggregate work, not just each sweep's subdivisions and grid size.
        let passes = self
            .cuts
            .iter()
            .map(|cut| match cut {
                Cut::Stationary { .. } => 1,
                Cut::Sweep { subdivisions, .. } => u64::from(*subdivisions),
            })
            .sum::<u64>();
        let segments = self.tool.cutter.segment.profile.len().saturating_sub(1) as u64;
        let work = self
            .divisions
            .into_iter()
            .map(u64::from)
            .fold(passes.saturating_mul(segments), u64::saturating_mul);
        if work > MAX_WORK {
            return Err(Error::invalid(
                "stock trial work",
                format!("grid cells times cut passes times cutter segments exceeds {MAX_WORK}"),
            ));
        }
        Ok(())
    }

    fn run_identity(&self) -> Result<StockRun> {
        let mut sweep_subdivisions = None;
        for cut in &self.cuts {
            if let Cut::Sweep { subdivisions, .. } = *cut {
                if sweep_subdivisions.is_some_and(|previous| previous != subdivisions) {
                    return Err(Error::invalid(
                        "stock trial sweep",
                        "all sweeps in an experiment must use the same subdivision count",
                    ));
                }
                sweep_subdivisions = Some(subdivisions);
            }
        }
        let setup = input_digest(&(
            MODEL,
            &self.blank,
            self.divisions,
            &self.machine,
            self.work_offset,
            self.tool.cutter_radial_tolerance_mm,
            self.tool.settings.measured_tolerance_mm,
        ))?;
        let input = input_digest(self)?;
        Ok(StockRun {
            setup,
            input,
            sweep_subdivisions,
            remaining: None,
        })
    }

    fn simulate(&self) -> Result<(VolumeBounds, VolumeBounds)> {
        let machine = Machine::new(self.machine.clone())
            .map_err(|e| Error::invalid("machine profile", e.to_string()))?;
        let [inward, outward] = self.tool.cutter_radial_tolerance_mm;
        let tool = ToolAssembly::new(
            self.tool.gauge_length_mm,
            self.tool.cutter.clone(),
            self.tool.shank.clone(),
            self.tool.holder.clone(),
            self.tool.spindle_nose.clone(),
        )
        .and_then(|tool| tool.with_settings(self.tool.settings))
        .and_then(|tool| tool.with_cutter_radial_tolerance(inward, outward))
        .map_err(|e| Error::invalid("tool", e.to_string()))?;

        let mut stock = match self.blank {
            Blank::Box { inner, outer } => Stock::box_with_bounds(inner, outer, self.divisions),
            Blank::RoundBar {
                origin_mm,
                axis,
                inner,
                outer,
            } => Stock::round_bar(origin_mm, axis, inner, outer, self.divisions),
        }
        .map_err(|e| Error::invalid("blank", e.to_string()))?;
        let initial = stock.volume_bounds();
        for (index, cut) in self.cuts.iter().enumerate() {
            let result = match cut {
                Cut::Stationary { joints } => {
                    stock.cut_at_joints(&machine, &tool, &self.work_offset, joints)
                }
                Cut::Sweep {
                    start,
                    end,
                    subdivisions,
                } => stock.cut_sweep(
                    &machine,
                    &tool,
                    &self.work_offset,
                    start,
                    end,
                    *subdivisions,
                ),
            };
            stock = result.map_err(|e| {
                Error::invalid("stock trial cut", format!("cut {}: {e}", index + 1))
            })?;
        }
        Ok((initial, stock.volume_bounds()))
    }
}

/// Calculate a completed simulated trial. Store its versioned report and
/// append the trial through the hub. The two appends are not transactional.
pub fn record_stock_trial(
    hub: &Hub,
    context: &Context,
    experiment: ExperimentId,
    arm: String,
    input: &StockTrialSpec,
) -> Result<ToolResult> {
    let mut state = hub.state(&context.tenant)?;
    let found = state.research.open_experiment(&experiment)?;
    if !found.spec.arms.contains_key(&arm) {
        return Err(Error::invalid(
            "arm",
            format!("{arm} is not an arm of experiment {experiment}"),
        ));
    }
    if found.trials.len() >= MAX_TRIALS {
        return Err(Error::invalid(
            "trial",
            format!("the experiment already holds {MAX_TRIALS} trials"),
        ));
    }
    for required in found.spec.required_metrics() {
        if ![CERTAIN, POSSIBLE].contains(&required) {
            return Err(Error::invalid(
                "stock trial metric",
                format!("the stock model does not report the required metric {required}"),
            ));
        }
    }
    for metric in [CERTAIN, POSSIBLE] {
        if let Some(declared) = found.spec.metrics.get(metric) {
            if declared.unit != "mm3" {
                return Err(Error::invalid(
                    "stock trial metric",
                    format!("{metric} must use unit mm3"),
                ));
            }
        }
    }

    input.check_budget()?;
    let mut run = input.run_identity()?;
    found.check_stock_trial(&arm, &run)?;
    let (initial, remaining) = input.simulate()?;
    let bounds = StockBounds {
        certain_mm3: Number::new(remaining.certain_mm3)?,
        possible_mm3: Number::new(remaining.possible_mm3)?,
    };
    let measurements = bounds
        .named()
        .into_iter()
        .filter(|(name, _)| found.spec.metrics.contains_key(*name))
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    let bytes = serde_json::to_vec(&Evidence {
        model: MODEL,
        truth: TruthKind::Simulated,
        experiment: &experiment,
        arm: &arm,
        input,
        initial,
        remaining,
        measurements: &measurements,
        stock_model: &run,
    })?;
    let digest = Digest::of(&bytes);
    // The report already carries both endpoints; keep its digest stable.
    run.remaining = Some(bounds);
    let command = ResearchCommand::RecordStockTrial(StockTrial {
        experiment,
        arm,
        measurements,
        evidence: digest.clone(),
        run,
    });
    // Check the exact trial against the state it would see after AddArtifact.
    // The hub still validates the real record and verifies the evidence bytes.
    state
        .artifacts
        .entry(digest.clone())
        .or_insert(ArtifactInfo {
            size: bytes.len() as u64,
            media_type: MEDIA_TYPE.into(),
            name: Some(EVIDENCE_NAME.into()),
        });
    let (record, _) = state.research.plan(command.clone())?;
    ResearchState::check_limits(&record)?;
    state.research.check(&record, &state.artifacts)?;
    let command = Command::Research(command);
    if let Some(link) = &context.run {
        state.ledger.check_link(link, command.kind())?;
    }

    let stored = hub.execute(
        context,
        Command::AddArtifact {
            bytes,
            media_type: MEDIA_TYPE.into(),
            name: Some(EVIDENCE_NAME.into()),
        },
    );
    if !stored.ok {
        return Ok(stored);
    }
    let mut result = hub.execute(context, command);
    if result.ok {
        return Ok(result.meta("truth", "simulated"));
    }
    result.artifacts.push(digest);
    result
        .findings
        .push("The evidence is stored, but trial recording did not return success.".into());
    result.recovery_hint = Some("Run verify to see what was recorded before trying again.".into());
    Ok(result)
}
