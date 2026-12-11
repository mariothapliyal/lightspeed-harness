//! Reads for a screen of the whole library: every assembly with whether it is
//! usable, every declared machine with each of its stations, and the
//! definitions and serials. Each is a pure function of the tenant's state, so
//! it gives the same answer live and after replay. The facts a screen shows
//! (status, use, limits, usability, staleness) are worked out here, never by
//! the screen.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{
    CapacityRecord, CutterKind, CutterSpec, CuttingDataRecord, HolderKind, HolderSpec, LifeLimit,
    Measurement, ToolStatus, ToolingEnv, ToolingState,
};
use crate::error::Result;
use crate::ids::{ActorId, CutterId, CutterSerial, Digest, HolderId, ToolAssemblyId};

/// One assembly as a list shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolSummary {
    pub assembly: ToolAssemblyId,
    pub cutter: CutterId,
    pub serial: CutterSerial,
    pub holder: HolderId,
    pub kind: CutterKind,
    pub diameter_mm: f64,
    pub reach_mm: f64,
    pub holder_kind: HolderKind,
    pub interface: String,
    pub stick_out_mm: f64,
    pub declared_gauge_mm: f64,
    /// The latest measured gauge length, if it was ever measured.
    pub measured_gauge_mm: Option<f64>,
    pub measurements: usize,
    /// Whether the latest measurement is inside the tolerances; none when never measured.
    pub within_tolerance: Option<bool>,
    pub machine: Option<String>,
    pub station: Option<u32>,
    pub dismantled: bool,
    pub status: ToolStatus,
    pub used_minutes: f64,
    pub used_count: u64,
    pub life_limit: Option<LifeLimit>,
    /// Usable where it is now. A tool in no machine is never usable.
    pub usable: bool,
    pub reasons: Vec<String>,
    pub notes: Vec<String>,
}

/// One station of a machine, empty or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Station {
    pub station: u32,
    pub assembly: Option<ToolAssemblyId>,
}

/// One declared machine and what it holds.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MachineTools {
    pub machine: String,
    /// The tool capacity in force, if one is declared.
    pub capacity: Option<CapacityRecord>,
    /// How many capacity declarations were made, the one in force included.
    pub declarations: usize,
    /// The machine profile was declared again after the capacity, so no tool on it is usable.
    pub stale: bool,
    /// Every station from 1, with what is in it.
    pub stations: Vec<Station>,
    pub loaded: usize,
    /// What the hub says about this machine's capacity, in words.
    pub findings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CutterEntry {
    pub cutter: CutterId,
    pub digest: Digest,
    pub spec: CutterSpec,
    pub by: ActorId,
    pub at_ms: u64,
    pub serials: Vec<CutterSerial>,
    pub cutting_data: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HolderEntry {
    pub holder: HolderId,
    pub digest: Digest,
    pub spec: HolderSpec,
    pub by: ActorId,
    pub at_ms: u64,
    /// Assemblies that use it and are not dismantled.
    pub in_use: usize,
}

/// One physical cutter.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SerialEntry {
    pub serial: CutterSerial,
    pub cutter: CutterId,
    pub status: ToolStatus,
    /// The assembly it is in now; none when it is out of every holder.
    pub assembly: Option<ToolAssemblyId>,
    pub assemblies: Vec<ToolAssemblyId>,
    pub used_minutes: f64,
    pub used_count: u64,
    pub life_limit: Option<LifeLimit>,
    pub over_life: Vec<String>,
}

/// One measurement with the hub's verdict on it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MeasurementEntry {
    /// Counted from 1, oldest first.
    pub number: usize,
    #[serde(flatten)]
    pub measurement: Measurement,
    pub within_tolerance: bool,
    pub deviations: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Overview {
    pub assemblies: Vec<ToolSummary>,
    pub machines: Vec<MachineTools>,
    pub cutters: Vec<CutterEntry>,
    pub holders: Vec<HolderEntry>,
    pub serials: Vec<SerialEntry>,
}

impl ToolingState {
    /// Every record of the library, with what the hub works out about each.
    pub fn overview(&self, env: &ToolingEnv) -> Result<Overview> {
        let mut assemblies = Vec::new();
        for (id, record) in &self.assemblies {
            let cutter = &self.cutter(&record.spec.cutter)?.spec;
            let holder = &self.holder(&record.spec.holder)?.spec;
            let serial = self.serial(&record.spec.serial)?;
            let standing = self.standing(id, env)?;
            let latest = record.latest();
            assemblies.push(ToolSummary {
                assembly: id.clone(),
                cutter: record.spec.cutter.clone(),
                serial: record.spec.serial.clone(),
                holder: record.spec.holder.clone(),
                kind: cutter.kind,
                diameter_mm: cutter.diameter_mm.get(),
                reach_mm: cutter.reach(),
                holder_kind: holder.kind,
                interface: holder.interface.clone(),
                stick_out_mm: record.spec.stick_out_mm.get(),
                declared_gauge_mm: record.declared_gauge_mm.get(),
                measured_gauge_mm: latest.map(|m| m.input.gauge_length_mm.get()),
                measurements: record.measurements.len(),
                within_tolerance: latest.map(|m| {
                    record
                        .deviations(cutter.diameter_mm.get(), &m.input)
                        .is_empty()
                }),
                machine: record.loaded.as_ref().map(|l| l.machine.clone()),
                station: record.loaded.as_ref().map(|l| l.station),
                dismantled: record.dismantled.is_some(),
                status: serial.status(),
                used_minutes: serial.used_minutes(),
                used_count: serial.used_count(),
                life_limit: serial.life_limit().cloned(),
                usable: standing.usable,
                reasons: standing.reasons,
                notes: standing.notes,
            });
        }
        let machines = env
            .machine_profiles
            .keys()
            .map(|machine| self.machine_tools(machine, env))
            .collect();
        let cutters = self
            .cutters
            .iter()
            .map(|(id, record)| CutterEntry {
                cutter: id.clone(),
                digest: record.digest.clone(),
                spec: record.spec.clone(),
                by: record.by.clone(),
                at_ms: record.at_ms,
                serials: self
                    .serials
                    .iter()
                    .filter(|(_, serial)| &serial.cutter == id)
                    .map(|(serial, _)| serial.clone())
                    .collect(),
                cutting_data: self.cutting_data.get(id).map_or(0, Vec::len),
            })
            .collect();
        let holders = self
            .holders
            .iter()
            .map(|(id, record)| HolderEntry {
                holder: id.clone(),
                digest: record.digest.clone(),
                spec: record.spec.clone(),
                by: record.by.clone(),
                at_ms: record.at_ms,
                in_use: self
                    .assemblies
                    .values()
                    .filter(|a| &a.spec.holder == id && a.dismantled.is_none())
                    .count(),
            })
            .collect();
        let serials = self
            .serials
            .iter()
            .map(|(id, serial)| SerialEntry {
                serial: id.clone(),
                cutter: serial.cutter.clone(),
                status: serial.status(),
                assembly: self.current_assembly(id).cloned(),
                assemblies: serial.assemblies.clone(),
                used_minutes: serial.used_minutes(),
                used_count: serial.used_count(),
                life_limit: serial.life_limit().cloned(),
                over_life: serial.over_life(),
            })
            .collect();
        Ok(Overview {
            assemblies,
            machines,
            cutters,
            holders,
            serials,
        })
    }

    fn machine_tools(&self, machine: &str, env: &ToolingEnv) -> MachineTools {
        let capacity = self.capacity(machine).cloned();
        let occupants: BTreeMap<u32, &ToolAssemblyId> = self
            .loaded_on(machine)
            .map(|(id, _, station)| (station, id))
            .collect();
        let count = capacity.as_ref().map_or(0, |c| c.spec.stations);
        let stations = (1..=count)
            .map(|station| Station {
                station,
                assembly: occupants.get(&station).map(|id| (*id).clone()),
            })
            .collect();
        let stale = capacity.is_some() && self.capacity_is_stale(machine, env);
        let mut findings = Vec::new();
        match &capacity {
            None => findings.push(format!(
                "No tool capacity is declared for {machine}, so no tool can be loaded into it."
            )),
            Some(record) => {
                if stale {
                    findings.push(format!(
                        "{machine}'s profile was declared again after its tool capacity, so no tool on it is usable until the capacity is declared again."
                    ));
                }
                for (limit, value) in [
                    ("gauge length", record.spec.max_gauge_length_mm),
                    ("tool diameter", record.spec.max_tool_diameter_mm),
                    ("mass", record.spec.max_mass_g),
                ] {
                    if value.is_none() {
                        findings.push(format!("No {limit} limit is declared, so none is checked."));
                    }
                }
                if record.spec.spindle_interface.is_none() {
                    findings
                        .push("No spindle interface is declared, so none is checked.".to_owned());
                }
            }
        }
        MachineTools {
            machine: machine.to_owned(),
            declarations: self.capacities.get(machine).map_or(0, Vec::len),
            stale,
            loaded: occupants.len(),
            stations,
            capacity,
            findings,
        }
    }

    /// Every measurement of an assembly, oldest first, each with the hub's verdict.
    pub fn measurement_entries(&self, assembly: &ToolAssemblyId) -> Result<Vec<MeasurementEntry>> {
        let record = self.assembly(assembly)?;
        let nominal = self.cutter(&record.spec.cutter)?.spec.diameter_mm.get();
        Ok(record
            .measurements
            .iter()
            .enumerate()
            .map(|(index, measurement)| {
                let deviations = record.deviations(nominal, &measurement.input);
                MeasurementEntry {
                    number: index + 1,
                    measurement: measurement.clone(),
                    within_tolerance: deviations.is_empty(),
                    deviations,
                }
            })
            .collect())
    }

    /// Every cutting data entry of a cutter definition, newest first.
    pub fn all_cutting_data(&self, cutter: &CutterId) -> Vec<&CuttingDataRecord> {
        self.cutting_data_for(cutter, None, None)
    }
}
