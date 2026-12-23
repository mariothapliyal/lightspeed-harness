//! Tool capacity of a declared machine, and which assembly is in which station.

use serde::{Deserialize, Serialize};

use super::{positive, AssemblyRecord, ToolingEnv, ToolingState};
use crate::error::{Error, Result};
use crate::ids::{ActorId, Digest, ToolAssemblyId};
use crate::research::Number;
use crate::state::{nonblank, statement};

/// Most stations a machine may declare.
pub const MAX_STATIONS: u32 = 1000;

/// How tools reach the spindle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Changer {
    /// A tool changer: a station is a pocket.
    Automatic,
    /// By hand: a station is an entry in the tool table.
    Manual,
}

/// What a declared machine can hold. Declared beside the machine profile,
/// not in it, so declaring it does not make quotes bound to the profile stale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapacitySpec {
    pub changer: Changer,
    /// Stations are numbered from 1. The station is the tool number a program calls.
    pub stations: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_gauge_length_mm: Option<Number>,
    /// Checked against the largest diameter on the cutter: edge, neck or shank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_diameter_mm: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mass_g: Option<Number>,
    /// When declared, a holder's interface must be exactly this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spindle_interface: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapacityRecord {
    pub spec: CapacitySpec,
    /// The machine profile it was declared against.
    pub profile: Digest,
    pub by: ActorId,
    pub at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loading {
    pub machine: String,
    pub station: u32,
    pub by: ActorId,
    pub at_ms: u64,
}

/// Why and by whom something was closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closure {
    pub reason: String,
    pub by: ActorId,
    pub at_ms: u64,
}

impl CapacitySpec {
    pub fn validate(&self) -> Result<()> {
        if self.stations == 0 || crate::rules::over(self.stations as usize, MAX_STATIONS as usize) {
            return Err(Error::invalid(
                "tool capacity stations",
                format!("declare 1 to {MAX_STATIONS} stations"),
            ));
        }
        for (what, limit) in [
            (
                "tool capacity max_gauge_length_mm",
                self.max_gauge_length_mm,
            ),
            (
                "tool capacity max_tool_diameter_mm",
                self.max_tool_diameter_mm,
            ),
            ("tool capacity max_mass_g", self.max_mass_g),
        ] {
            if let Some(limit) = limit {
                positive(what, limit)?;
            }
        }
        if let Some(interface) = &self.spindle_interface {
            nonblank("tool capacity spindle_interface", interface)?;
        }
        Ok(())
    }
}

impl ToolingState {
    /// The tool capacity in force for a machine.
    pub fn capacity(&self, machine: &str) -> Option<&CapacityRecord> {
        self.capacities.get(machine)?.last()
    }

    /// Whether the machine profile was declared again after its tool capacity.
    pub fn capacity_is_stale(&self, machine: &str, env: &ToolingEnv) -> bool {
        self.capacity(machine)
            .is_none_or(|capacity| env.machine_profiles.get(machine) != Some(&capacity.profile))
    }

    /// The assembly in a station, if any.
    pub fn occupant(&self, machine: &str, station: u32) -> Option<&ToolAssemblyId> {
        self.assemblies.iter().find_map(|(id, record)| {
            record
                .loaded
                .as_ref()
                .filter(|loading| loading.machine == machine && loading.station == station)
                .map(|_| id)
        })
    }

    /// Every assembly loaded on a machine, by station.
    pub fn loaded_on<'a>(
        &'a self,
        machine: &'a str,
    ) -> impl Iterator<Item = (&'a ToolAssemblyId, &'a AssemblyRecord, u32)> + 'a {
        self.assemblies.iter().filter_map(move |(id, record)| {
            let loading = record.loaded.as_ref()?;
            (loading.machine == machine).then_some((id, record, loading.station))
        })
    }

    /// The gauge length that counts for limits: the latest measured, or the declared.
    pub fn effective_gauge_mm(record: &AssemblyRecord) -> f64 {
        record
            .latest()
            .map_or(record.declared_gauge_mm, |m| m.input.gauge_length_mm)
            .get()
    }

    /// Why an assembly cannot go in a station under a capacity, if it cannot.
    fn misfit(
        &self,
        id: &ToolAssemblyId,
        record: &AssemblyRecord,
        station: u32,
        capacity: &CapacitySpec,
    ) -> Result<()> {
        if station == 0 || station > capacity.stations {
            return Err(Error::invalid(
                "station",
                format!("{station} is outside stations 1 to {}", capacity.stations),
            ));
        }
        let cutter = &self.cutter(&record.spec.cutter)?.spec;
        let holder = &self.holder(&record.spec.holder)?.spec;
        if let Some(limit) = capacity.max_gauge_length_mm.map(Number::get) {
            let gauge = Self::effective_gauge_mm(record);
            if gauge > limit {
                return Err(Error::invalid(
                    "tool assembly",
                    format!("{id} is {gauge} mm long, more than the machine's {limit} mm limit"),
                ));
            }
        }
        if let Some(limit) = capacity.max_tool_diameter_mm.map(Number::get) {
            let diameter = cutter.largest_diameter_mm();
            if diameter > limit {
                return Err(Error::invalid(
                    "tool assembly",
                    format!(
                        "{id}'s cutter is {diameter} mm across, more than the machine's {limit} mm limit"
                    ),
                ));
            }
        }
        if let Some(limit) = capacity.max_mass_g.map(Number::get) {
            let Some(mass) = record.spec.mass_g.map(Number::get) else {
                return Err(Error::invalid(
                    "tool assembly",
                    format!("{id} states no mass, and the machine declares a {limit} g limit; declare a new assembly with mass_g"),
                ));
            };
            if mass > limit {
                return Err(Error::invalid(
                    "tool assembly",
                    format!("{id} weighs {mass} g, more than the machine's {limit} g limit"),
                ));
            }
        }
        if let Some(interface) = &capacity.spindle_interface {
            if &holder.interface != interface {
                return Err(Error::invalid(
                    "tool assembly",
                    format!(
                        "{id}'s holder is {}, and the machine's spindle takes {interface}",
                        holder.interface
                    ),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn check_capacity(
        &self,
        machine: &str,
        profile: &Digest,
        spec: &CapacitySpec,
        env: &ToolingEnv,
    ) -> Result<()> {
        let current = env
            .machine_profiles
            .get(machine)
            .ok_or_else(|| Error::not_found("machine profile", machine))?;
        if current != profile {
            return Err(Error::invalid(
                "tool capacity",
                format!("it names a profile of {machine} that is no longer current"),
            ));
        }
        spec.validate()?;
        if self
            .capacity(machine)
            .is_some_and(|found| &found.spec == spec && &found.profile == profile)
        {
            return Err(Error::invalid(
                "tool capacity",
                format!("the same capacity for {machine} is already current"),
            ));
        }
        for (id, record, station) in self.loaded_on(machine) {
            self.misfit(id, record, station, spec).map_err(|error| {
                Error::invalid(
                    "tool capacity",
                    format!(
                        "{id} in station {station} would no longer fit ({error}); unload it first"
                    ),
                )
            })?;
        }
        Ok(())
    }

    pub(super) fn check_load(
        &self,
        assembly: &ToolAssemblyId,
        machine: &str,
        station: u32,
        env: &ToolingEnv,
    ) -> Result<()> {
        let record = self.active_assembly(assembly)?;
        if let Some(loading) = &record.loaded {
            return Err(Error::invalid(
                "tool assembly",
                format!(
                    "{assembly} is already in station {} of {}; unload it first",
                    loading.station, loading.machine
                ),
            ));
        }
        let capacity = self.capacity(machine).ok_or_else(|| {
            Error::invalid(
                "machine",
                format!("{machine} has no tool capacity; declare it with tooling.declare_capacity"),
            )
        })?;
        if self.capacity_is_stale(machine, env) {
            return Err(Error::invalid(
                "machine",
                format!("{machine}'s profile was declared again after its tool capacity; declare the capacity again"),
            ));
        }
        self.check_in_service(&record.spec.serial, "loaded")?;
        self.misfit(assembly, record, station, &capacity.spec)?;
        if let Some(occupant) = self.occupant(machine, station) {
            return Err(Error::invalid(
                "station",
                format!("station {station} of {machine} already holds {occupant}"),
            ));
        }
        Ok(())
    }

    pub(super) fn check_unload(&self, assembly: &ToolAssemblyId) -> Result<()> {
        if self.assembly(assembly)?.loaded.is_none() {
            return Err(Error::invalid(
                "tool assembly",
                format!("{assembly} is not loaded"),
            ));
        }
        Ok(())
    }

    pub(super) fn check_dismantle(&self, assembly: &ToolAssemblyId, reason: &str) -> Result<()> {
        let record = self.active_assembly(assembly)?;
        if let Some(loading) = &record.loaded {
            return Err(Error::invalid(
                "tool assembly",
                format!(
                    "{assembly} is in station {} of {}; unload it first",
                    loading.station, loading.machine
                ),
            ));
        }
        statement("dismantle reason", reason)
    }
}
