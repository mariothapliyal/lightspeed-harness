//! Cutting data: speeds and feeds for a cutter definition in a material,
//! labelled by where they came from. Entries of different kinds are kept
//! apart and never averaged (data model rule 3). A simulated or measured entry
//! may name the R&D practice it came from; the practice stays the evidence.

use serde::{Deserialize, Serialize};

use super::{positive, ToolingEnv, ToolingState};
use crate::error::{Error, Result};
use crate::ids::{ActorId, CutterId, PracticeId};
use crate::research::{Number, TruthKind};
use crate::state::{nonblank, statement};

/// Where cutting data came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataTruth {
    /// Stated by a person or a maker's catalogue.
    Declared,
    Simulated,
    Measured,
}

impl DataTruth {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Simulated => "simulated",
            Self::Measured => "measured",
        }
    }

    fn evidence(self) -> Option<TruthKind> {
        match self {
            Self::Declared => None,
            Self::Simulated => Some(TruthKind::Simulated),
            Self::Measured => Some(TruthKind::Measured),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CuttingDataSpec {
    pub material: String,
    /// A declared machine the data is for; absent when it is for any machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    pub truth: DataTruth,
    /// Where it came from, in words: a catalogue page, a trial, a calculation.
    pub source: String,
    /// The R&D practice it came from, for simulated or measured data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub practice: Option<PracticeId>,
    pub spindle_rpm: Number,
    pub feed_mm_min: Number,
    pub plunge_mm_min: Number,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepdown_mm: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepover_mm: Option<Number>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuttingDataRecord {
    #[serde(flatten)]
    pub spec: CuttingDataSpec,
    pub by: ActorId,
    pub at_ms: u64,
}

impl ToolingState {
    pub(super) fn check_cutting_data(
        &self,
        cutter: &CutterId,
        spec: &CuttingDataSpec,
        env: &ToolingEnv,
    ) -> Result<()> {
        self.cutter(cutter)?;
        nonblank("cutting data material", &spec.material)?;
        statement("cutting data source", &spec.source)?;
        positive("cutting data spindle_rpm", spec.spindle_rpm)?;
        positive("cutting data feed_mm_min", spec.feed_mm_min)?;
        positive("cutting data plunge_mm_min", spec.plunge_mm_min)?;
        if let Some(stepdown) = spec.stepdown_mm {
            positive("cutting data stepdown_mm", stepdown)?;
        }
        if let Some(stepover) = spec.stepover_mm {
            positive("cutting data stepover_mm", stepover)?;
        }
        if let Some(machine) = &spec.machine {
            if !env.machine_profiles.contains_key(machine) {
                return Err(Error::not_found("machine profile", machine));
            }
        }
        match (spec.truth.evidence(), &spec.practice) {
            (None, Some(practice)) => Err(Error::invalid(
                "cutting data",
                format!("declared data cannot name practice {practice}; a practice's data is simulated or measured"),
            )),
            (Some(kind), Some(practice)) => {
                let found = env
                    .research
                    .practices
                    .get(practice)
                    .ok_or_else(|| Error::not_found("practice", practice))?;
                if found.retired.is_some() {
                    return Err(Error::invalid(
                        "cutting data",
                        format!("practice {practice} is retired"),
                    ));
                }
                if found.evidence != kind {
                    return Err(Error::invalid(
                        "cutting data",
                        format!(
                            "practice {practice} rests on {} trials, so its data cannot be labelled {}",
                            match found.evidence {
                                TruthKind::Measured => "measured",
                                TruthKind::Simulated => "simulated",
                            },
                            spec.truth.as_str()
                        ),
                    ));
                }
                Ok(())
            }
            (_, None) => Ok(()),
        }
    }

    /// Cutting data for a cutter, newest first, narrowed by material and by
    /// machine (a machine also matches data stated for any machine).
    pub fn cutting_data_for<'a>(
        &'a self,
        cutter: &CutterId,
        material: Option<&'a str>,
        machine: Option<&'a str>,
    ) -> Vec<&'a CuttingDataRecord> {
        self.cutting_data
            .get(cutter)
            .map(|entries| {
                entries
                    .iter()
                    .rev()
                    .filter(|entry| material.is_none_or(|material| entry.spec.material == material))
                    .filter(|entry| {
                        machine.is_none_or(|machine| {
                            entry
                                .spec
                                .machine
                                .as_deref()
                                .is_none_or(|stated| stated == machine)
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}
