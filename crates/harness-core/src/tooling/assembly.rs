//! Tool assemblies: one physical cutter, by serial, in one holder at one stick-out.

use serde::{Deserialize, Serialize};

use super::{positive, ToolingState};
use crate::error::{Error, Result};
use crate::ids::{ActorId, CutterId, CutterSerial, Digest, HolderId, ToolAssemblyId};
use crate::research::Number;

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
}

/// One physical cutter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialRecord {
    pub cutter: CutterId,
    /// Every assembly it has been in, oldest first.
    pub assemblies: Vec<ToolAssemblyId>,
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
        self.assemblies.contains_key(id)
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
            },
        );
        self.serials
            .entry(spec.serial.clone())
            .or_insert_with(|| SerialRecord {
                cutter: spec.cutter.clone(),
                assemblies: Vec::new(),
            })
            .assemblies
            .push(assembly.clone());
    }
}
