//! Lookups other parts of the harness need. Each is a pure function of the
//! tenant's state, so it gives the same answer live and after replay.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{CutterKind, CuttingDataRecord, ToolStatus, ToolingEnv, ToolingState};
use crate::error::{Error, Result};
use crate::ids::{CutterId, CutterSerial, ToolAssemblyId};
use crate::research::Number;

/// What a job needs a tool to do. Every field that is given must be met.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolNeed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CutterKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_diameter_mm: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_diameter_mm: Option<Number>,
    /// The depth it must reach before its shank: the cutter's reach.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_reach_mm: Option<Number>,
    /// A material the tool must have cutting data for, on this machine or any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

/// One tool a job names, and the station it expects, if any.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobTool {
    pub assembly: ToolAssemblyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station: Option<u32>,
}

/// Whether one assembly can be used on one machine now, and why not.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Usability {
    pub assembly: ToolAssemblyId,
    /// The station it is in on this machine, if it is.
    pub station: Option<u32>,
    pub usable: bool,
    /// Each reason it is not usable.
    pub reasons: Vec<String>,
    /// Things worth knowing that do not stop it being used.
    pub notes: Vec<String>,
}

/// A loaded tool that meets a need.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Candidate {
    #[serde(flatten)]
    pub usability: Usability,
    pub cutter: CutterId,
    pub serial: CutterSerial,
    pub kind: CutterKind,
    pub diameter_mm: f64,
    pub reach_mm: f64,
    /// The latest measured gauge length, or the declared one when none is measured.
    pub gauge_mm: f64,
    /// Cutting data for the needed material, newest first.
    pub cutting_data: Vec<CuttingDataRecord>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JobToolCheck {
    pub assembly: ToolAssemblyId,
    pub expected_station: Option<u32>,
    pub station: Option<u32>,
    pub passed: bool,
    pub reasons: Vec<String>,
    pub notes: Vec<String>,
}

impl ToolingState {
    fn known_machine(machine: &str, env: &ToolingEnv) -> Result<()> {
        if env.machine_profiles.contains_key(machine) {
            Ok(())
        } else {
            Err(Error::not_found("machine profile", machine))
        }
    }

    /// Whether an assembly can be used on `machine` now.
    ///
    /// Usable means: loaded on this machine, its cutter in service and under
    /// every declared life limit, measured with the latest measurement inside
    /// its tolerances, and the machine's tool capacity not stale.
    pub fn usability(
        &self,
        assembly: &ToolAssemblyId,
        machine: &str,
        env: &ToolingEnv,
    ) -> Result<Usability> {
        self.assess(assembly, Some(machine), env)
    }

    /// Whether an assembly is usable where it is now: on the machine it is
    /// loaded in, or, when it is in none, every reason it is not usable
    /// anywhere. The same rule as [`Self::usability`].
    pub fn standing(&self, assembly: &ToolAssemblyId, env: &ToolingEnv) -> Result<Usability> {
        match &self.assembly(assembly)?.loaded {
            Some(loading) => self.assess(assembly, Some(&loading.machine), env),
            None => self.assess(assembly, None, env),
        }
    }

    fn assess(
        &self,
        assembly: &ToolAssemblyId,
        machine: Option<&str>,
        env: &ToolingEnv,
    ) -> Result<Usability> {
        let record = self.assembly(assembly)?;
        let mut reasons = Vec::new();
        let mut notes = Vec::new();
        if let Some(closed) = &record.dismantled {
            reasons.push(format!("dismantled: {}", closed.reason));
        }
        let station = match (&record.loaded, machine) {
            (Some(loading), Some(machine)) if loading.machine == machine => Some(loading.station),
            (Some(loading), Some(machine)) => {
                reasons.push(format!(
                    "loaded on {}, station {}, not on {machine}",
                    loading.machine, loading.station
                ));
                None
            }
            (None, Some(machine)) => {
                reasons.push(format!("not loaded on {machine}"));
                None
            }
            (_, None) => {
                if record.dismantled.is_none() {
                    reasons.push("not loaded in any machine".into());
                }
                None
            }
        };
        if let (Some(_), Some(machine)) = (station, machine) {
            if self.capacity_is_stale(machine, env) {
                reasons.push(format!(
                    "{machine}'s profile was declared again after its tool capacity"
                ));
            }
        }
        let serial = self.serial(&record.spec.serial)?;
        let status = serial.status();
        if status != ToolStatus::InService {
            let why = serial
                .statuses
                .last()
                .map(|change| format!(": {}", change.reason))
                .unwrap_or_default();
            reasons.push(format!(
                "cutter {} is {}{why}",
                record.spec.serial,
                status.as_str()
            ));
        }
        for over in serial.over_life() {
            reasons.push(format!("cutter {}: {over}", record.spec.serial));
        }
        if serial.life_limit().is_none() {
            notes.push(format!(
                "no life limit is declared for cutter {}",
                record.spec.serial
            ));
        }
        match record.latest() {
            None => reasons.push("not measured; only its declared gauge length is known".into()),
            Some(latest) => {
                let nominal = self.cutter(&record.spec.cutter)?.spec.diameter_mm.get();
                for deviation in record.deviations(nominal, &latest.input) {
                    reasons.push(format!("latest measurement out of tolerance: {deviation}"));
                }
            }
        }
        Ok(Usability {
            assembly: assembly.clone(),
            station,
            usable: reasons.is_empty(),
            reasons,
            notes,
        })
    }

    /// The loaded tools on `machine` that meet `need`: usable ones first, by
    /// station, then the ones that meet it but are not usable, with why.
    pub fn find(
        &self,
        machine: &str,
        need: &ToolNeed,
        env: &ToolingEnv,
    ) -> Result<(Vec<Candidate>, Vec<Candidate>)> {
        Self::known_machine(machine, env)?;
        let mut usable = Vec::new();
        let mut unusable = Vec::new();
        let mut loaded: Vec<_> = self.loaded_on(machine).collect();
        loaded.sort_by_key(|(_, _, station)| *station);
        for (id, record, _) in loaded {
            let cutter = &self.cutter(&record.spec.cutter)?.spec;
            let diameter = cutter.diameter_mm.get();
            let cutting_data: Vec<CuttingDataRecord> = match &need.material {
                Some(material) => self
                    .cutting_data_for(&record.spec.cutter, Some(material), Some(machine))
                    .into_iter()
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            let fits = need.kind.is_none_or(|kind| kind == cutter.kind)
                && need.min_diameter_mm.is_none_or(|low| diameter >= low.get())
                && need
                    .max_diameter_mm
                    .is_none_or(|high| diameter <= high.get())
                && need
                    .min_reach_mm
                    .is_none_or(|reach| cutter.reach() >= reach.get())
                && (need.material.is_none() || !cutting_data.is_empty());
            if !fits {
                continue;
            }
            let candidate = Candidate {
                usability: self.usability(id, machine, env)?,
                cutter: record.spec.cutter.clone(),
                serial: record.spec.serial.clone(),
                kind: cutter.kind,
                diameter_mm: diameter,
                reach_mm: cutter.reach(),
                gauge_mm: Self::effective_gauge_mm(record),
                cutting_data,
            };
            if candidate.usability.usable {
                usable.push(candidate);
            } else {
                unusable.push(candidate);
            }
        }
        Ok((usable, unusable))
    }

    /// Whether every tool a job names is loaded on `machine` and usable, in
    /// the station it expects where it names one. There is no job manifest
    /// record yet, so the job is a plain list.
    pub fn check_job(
        &self,
        machine: &str,
        tools: &[JobTool],
        env: &ToolingEnv,
    ) -> Result<(bool, Vec<JobToolCheck>)> {
        Self::known_machine(machine, env)?;
        if tools.is_empty() {
            return Err(Error::invalid("job", "name at least one tool"));
        }
        let mut seen = BTreeSet::new();
        let mut checks = Vec::new();
        for wanted in tools {
            let mut check = JobToolCheck {
                assembly: wanted.assembly.clone(),
                expected_station: wanted.station,
                station: None,
                passed: false,
                reasons: Vec::new(),
                notes: Vec::new(),
            };
            if !seen.insert(&wanted.assembly) {
                check.reasons.push("named twice in the job".into());
            }
            match self.usability(&wanted.assembly, machine, env) {
                Ok(usability) => {
                    check.station = usability.station;
                    check.reasons.extend(usability.reasons);
                    check.notes = usability.notes;
                    if let (Some(expected), Some(found)) = (wanted.station, usability.station) {
                        if expected != found {
                            check.reasons.push(format!(
                                "the job expects station {expected}, and it is in station {found}"
                            ));
                        }
                    }
                }
                Err(Error::NotFound { .. }) => check
                    .reasons
                    .push(format!("tool assembly {} is not recorded", wanted.assembly)),
                Err(error) => return Err(error),
            }
            check.passed = check.reasons.is_empty();
            checks.push(check);
        }
        let passed = checks.iter().all(|check| check.passed);
        Ok((passed, checks))
    }
}
