//! Tool assemblies: one physical cutter, by serial, in one holder at one stick-out.

use serde::{Deserialize, Serialize};

use super::life::{LifeLimit, StatusChange, ToolStatus, Use};
use super::loading::{Closure, Loading};
use super::{positive, ToolingEnv, ToolingState};
use crate::error::{Error, Result};
use crate::ids::{ActorId, CutterId, CutterSerial, Digest, HolderId, ToolAssemblyId};
use crate::research::Number;
use crate::state::{nonblank, statement};

/// How a measurement was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasureMethod {
    /// An offline tool presetter.
    Presetter,
    /// The machine's own tool setter.
    OnMachineSetter,
    TouchProbe,
    /// By hand, with a height gauge or calipers.
    Manual,
}

/// What was measured on one assembly, and how. Who and when come from the event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasurementInput {
    pub gauge_length_mm: Number,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diameter_mm: Option<Number>,
    pub method: MeasureMethod,
    /// Which instrument, in words.
    pub instrument: String,
    /// The declared machine it was measured on, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// A stored artifact, such as a presetter printout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measurement {
    #[serde(flatten)]
    pub input: MeasurementInput,
    pub by: ActorId,
    pub at_ms: u64,
}

/// Whether `measured` is within `tolerance` of `nominal`, allowing the same
/// round-off as the engine's own measured-gauge check.
pub fn within(measured: f64, nominal: f64, tolerance: f64) -> bool {
    (measured - nominal).abs() <= tolerance + 2.0 * f64::EPSILON * nominal.max(1.0)
}

/// A difference of two decimal readings, rounded to a nanometre so binary
/// round-off (0.3100000000000023) does not reach a message.
fn tidy(difference: f64) -> f64 {
    (difference * 1e6).round() / 1e6
}

/// What goes in the spindle. A new stick-out is a new assembly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssemblySpec {
    pub cutter: CutterId,
    /// The physical cutter. Its use and status follow it into later assemblies.
    pub serial: CutterSerial,
    pub holder: HolderId,
    /// How far the cutter sticks out of the holder face.
    pub stick_out_mm: Number,
    /// How far a measured gauge length may be from the declared one.
    pub gauge_tolerance_mm: Number,
    /// How far a measured diameter may be from the nominal one.
    pub diameter_tolerance_mm: Number,
    /// Needed only to load into a machine that declares a mass limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mass_g: Option<Number>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyRecord {
    pub digest: Digest,
    pub spec: AssemblySpec,
    /// Holder projection plus stick-out.
    pub declared_gauge_mm: Number,
    pub by: ActorId,
    pub at_ms: u64,
    /// Every measurement, oldest first. Never overwritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measurements: Vec<Measurement>,
    /// The machine station it is in now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<Loading>,
    /// Set when the cutter is taken out of the holder. It then takes no more changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismantled: Option<Closure>,
}

impl AssemblyRecord {
    /// The measurement that counts: the latest.
    pub fn latest(&self) -> Option<&Measurement> {
        self.measurements.last()
    }

    /// Why a measurement is outside this assembly's tolerances, if it is.
    pub fn deviations(&self, nominal_diameter_mm: f64, input: &MeasurementInput) -> Vec<String> {
        let mut out = Vec::new();
        let declared = self.declared_gauge_mm.get();
        let tolerance = self.spec.gauge_tolerance_mm.get();
        let gauge = input.gauge_length_mm.get();
        if !within(gauge, declared, tolerance) {
            out.push(format!(
                "measured gauge length {gauge} mm is {:+} mm from the declared {declared} mm, outside the {tolerance} mm tolerance",
                tidy(gauge - declared)
            ));
        }
        if let Some(diameter) = input.diameter_mm.map(Number::get) {
            let tolerance = self.spec.diameter_tolerance_mm.get();
            if !within(diameter, nominal_diameter_mm, tolerance) {
                out.push(format!(
                    "measured diameter {diameter} mm is {:+} mm from the nominal {nominal_diameter_mm} mm, outside the {tolerance} mm tolerance",
                    tidy(diameter - nominal_diameter_mm)
                ));
            }
        }
        out
    }
}

/// One physical cutter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialRecord {
    pub cutter: CutterId,
    /// Every assembly it has been in, oldest first.
    pub assemblies: Vec<ToolAssemblyId>,
    /// Declared life limits, oldest first. The last is in force.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub life: Vec<LifeLimit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<Use>,
    /// Status changes, oldest first. A cutter is in service until the first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statuses: Vec<StatusChange>,
}

impl ToolingState {
    pub fn assembly(&self, id: &ToolAssemblyId) -> Result<&AssemblyRecord> {
        self.assemblies
            .get(id)
            .ok_or_else(|| Error::not_found("tool assembly", id))
    }

    pub fn serial(&self, serial: &CutterSerial) -> Result<&SerialRecord> {
        self.serials
            .get(serial)
            .ok_or_else(|| Error::not_found("cutter serial", serial))
    }

    /// The declared gauge length an assembly would have, after checking every
    /// rule for a new assembly.
    pub(super) fn check_assembly(
        &self,
        assembly: &ToolAssemblyId,
        spec: &AssemblySpec,
    ) -> Result<Number> {
        if self.assemblies.contains_key(assembly) {
            return Err(Error::invalid(
                "tool assembly id",
                format!("tool assembly {assembly} already exists; a new stick-out or holder needs a new id"),
            ));
        }
        let cutter = &self.cutter(&spec.cutter)?.spec;
        let holder = &self.holder(&spec.holder)?.spec;
        let shank = cutter.shank_diameter_mm.get();
        if shank < holder.clamp_min_mm.get() || shank > holder.clamp_max_mm.get() {
            return Err(Error::invalid(
                "tool assembly",
                format!(
                    "the {shank} mm shank of cutter {} is outside the {} to {} mm clamp range of holder {}",
                    spec.cutter,
                    holder.clamp_min_mm.get(),
                    holder.clamp_max_mm.get(),
                    spec.holder
                ),
            ));
        }
        let stick_out = positive("tool assembly stick_out_mm", spec.stick_out_mm)?;
        let reach = cutter.reach();
        if stick_out <= reach {
            return Err(Error::invalid(
                "tool assembly stick_out_mm",
                format!("must be longer than the cutter's reach of {reach} mm, so no flute or neck is inside the holder"),
            ));
        }
        let overall = cutter.overall_length_mm.get();
        match holder.min_grip_mm {
            Some(grip) if overall - stick_out < grip.get() => {
                return Err(Error::invalid(
                    "tool assembly stick_out_mm",
                    format!(
                        "leaves {} mm of shank in the holder, less than its minimum grip of {} mm",
                        overall - stick_out,
                        grip.get()
                    ),
                ));
            }
            None if stick_out >= overall => {
                return Err(Error::invalid(
                    "tool assembly stick_out_mm",
                    format!("must be less than the cutter's overall length of {overall} mm"),
                ));
            }
            _ => {}
        }
        for (what, tolerance) in [
            ("tool assembly gauge_tolerance_mm", spec.gauge_tolerance_mm),
            (
                "tool assembly diameter_tolerance_mm",
                spec.diameter_tolerance_mm,
            ),
        ] {
            if tolerance.get() < 0.0 {
                return Err(Error::invalid(what, "must be zero or more"));
            }
        }
        if let Some(mass) = spec.mass_g {
            positive("tool assembly mass_g", mass)?;
        }
        if let Some(found) = self.serials.get(&spec.serial) {
            if found.cutter != spec.cutter {
                return Err(Error::invalid(
                    "cutter serial",
                    format!(
                        "{} is a {} cutter, not a {}",
                        spec.serial, found.cutter, spec.cutter
                    ),
                ));
            }
            if matches!(found.status(), ToolStatus::Broken | ToolStatus::Retired) {
                return Err(Error::invalid(
                    "cutter serial",
                    format!(
                        "{} is {}, so it cannot go in a new assembly",
                        spec.serial,
                        found.status().as_str()
                    ),
                ));
            }
            if let Some(current) = self.current_assembly(&spec.serial) {
                return Err(Error::invalid(
                    "cutter serial",
                    format!(
                        "{} is already in tool assembly {current}; dismantle that first",
                        spec.serial
                    ),
                ));
            }
        }
        Number::new(stick_out + holder.projection_mm.get())
    }

    pub(super) fn check_measurement(
        &self,
        assembly: &ToolAssemblyId,
        input: &MeasurementInput,
        env: &ToolingEnv,
    ) -> Result<()> {
        self.active_assembly(assembly)?;
        positive("measured gauge_length_mm", input.gauge_length_mm)?;
        if let Some(diameter) = input.diameter_mm {
            positive("measured diameter_mm", diameter)?;
        }
        nonblank("measurement instrument", &input.instrument)?;
        if let Some(note) = &input.note {
            statement("measurement note", note)?;
        }
        if let Some(machine) = &input.machine {
            if !env.machine_profiles.contains_key(machine) {
                return Err(Error::not_found("machine profile", machine));
            }
        }
        if let Some(evidence) = &input.evidence {
            if !env.artifacts.contains_key(evidence) {
                return Err(Error::not_found("artifact", evidence));
            }
        }
        Ok(())
    }

    /// An assembly that still holds its cutter.
    pub fn active_assembly(&self, id: &ToolAssemblyId) -> Result<&AssemblyRecord> {
        let record = self.assembly(id)?;
        if !self.is_active(id) {
            return Err(Error::invalid(
                "tool assembly",
                format!("{id} is dismantled"),
            ));
        }
        Ok(record)
    }

    /// The assembly a cutter is in now, if any.
    pub fn current_assembly(&self, serial: &CutterSerial) -> Option<&ToolAssemblyId> {
        self.serials
            .get(serial)?
            .assemblies
            .last()
            .filter(|id| self.is_active(id))
    }

    /// Whether an assembly still holds its cutter.
    pub fn is_active(&self, id: &ToolAssemblyId) -> bool {
        self.assemblies
            .get(id)
            .is_some_and(|record| record.dismantled.is_none())
    }

    pub(super) fn apply_assembly(
        &mut self,
        assembly: &ToolAssemblyId,
        digest: &Digest,
        spec: &AssemblySpec,
        declared_gauge_mm: Number,
        actor: &ActorId,
        at_ms: u64,
    ) {
        self.assemblies.insert(
            assembly.clone(),
            AssemblyRecord {
                digest: digest.clone(),
                spec: spec.clone(),
                declared_gauge_mm,
                by: actor.clone(),
                at_ms,
                measurements: Vec::new(),
                loaded: None,
                dismantled: None,
            },
        );
        self.serials
            .entry(spec.serial.clone())
            .or_insert_with(|| SerialRecord {
                cutter: spec.cutter.clone(),
                assemblies: Vec::new(),
                life: Vec::new(),
                uses: Vec::new(),
                statuses: Vec::new(),
            })
            .assemblies
            .push(assembly.clone());
    }
}
