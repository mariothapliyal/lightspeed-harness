use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::error::{finite, flute_count, positive, CuttingError};

/// Speed of the cutting edge at the tool's outside diameter.
pub fn surface_speed_m_min(tool_diameter_mm: f64, spindle_rpm: f64) -> Result<f64, CuttingError> {
    let diameter = positive("tool diameter", tool_diameter_mm)?;
    let rpm = positive("spindle speed", spindle_rpm)?;
    finite("surface speed", PI * diameter * rpm / 1000.0)
}

/// Spindle speed that gives the wanted surface speed. Inverse of
/// [`surface_speed_m_min`].
pub fn spindle_speed_rpm(
    surface_speed_m_min: f64,
    tool_diameter_mm: f64,
) -> Result<f64, CuttingError> {
    let speed = positive("surface speed", surface_speed_m_min)?;
    let diameter = positive("tool diameter", tool_diameter_mm)?;
    finite("spindle speed", speed * 1000.0 / (PI * diameter))
}

/// Chip load, also called feed per tooth: how far the tool advances between
/// one flute's cut and the next.
pub fn chip_load_mm(feed_mm_min: f64, flutes: u32, spindle_rpm: f64) -> Result<f64, CuttingError> {
    let feed = positive("feed rate", feed_mm_min)?;
    let flutes = flute_count(flutes)?;
    let rpm = positive("spindle speed", spindle_rpm)?;
    finite("chip load", feed / (flutes * rpm))
}

/// Feed rate that gives the wanted chip load. Inverse of [`chip_load_mm`].
pub fn feed_rate_mm_min(
    chip_load_mm: f64,
    flutes: u32,
    spindle_rpm: f64,
) -> Result<f64, CuttingError> {
    let chip_load = positive("chip load", chip_load_mm)?;
    let flutes = flute_count(flutes)?;
    let rpm = positive("spindle speed", spindle_rpm)?;
    finite("feed rate", chip_load * flutes * rpm)
}

/// Thickest point of the chip in peripheral milling with a straight-sided
/// cutter. Below half the diameter of radial engagement the chip is thinner
/// than the chip load (radial chip thinning); from half upward they are equal.
pub fn max_chip_thickness_mm(
    chip_load_mm: f64,
    tool_diameter_mm: f64,
    radial_engagement_mm: f64,
) -> Result<f64, CuttingError> {
    let chip_load = positive("chip load", chip_load_mm)?;
    let factor = thinning_factor(tool_diameter_mm, radial_engagement_mm)?;
    Ok(chip_load * factor)
}

/// Chip load that gives the wanted maximum chip thickness. Inverse of
/// [`max_chip_thickness_mm`].
pub fn feed_per_tooth_for_chip_thickness_mm(
    max_chip_thickness_mm: f64,
    tool_diameter_mm: f64,
    radial_engagement_mm: f64,
) -> Result<f64, CuttingError> {
    let thickness = positive("chip thickness", max_chip_thickness_mm)?;
    let factor = thinning_factor(tool_diameter_mm, radial_engagement_mm)?;
    finite("chip load", positive("chip load", thickness / factor)?)
}

fn thinning_factor(tool_diameter_mm: f64, radial_engagement_mm: f64) -> Result<f64, CuttingError> {
    let diameter = positive("tool diameter", tool_diameter_mm)?;
    let radial = positive("radial engagement", radial_engagement_mm)?;
    if radial > diameter {
        return Err(CuttingError::RadialExceedsDiameter);
    }
    let ratio = radial / diameter;
    if ratio >= 0.5 {
        Ok(1.0)
    } else {
        positive("radial engagement", 2.0 * (ratio * (1.0 - ratio)).sqrt())
    }
}

/// Volume of material removed per minute by a cut of constant cross-section.
pub fn material_removal_rate_cm3_min(
    radial_engagement_mm: f64,
    axial_depth_mm: f64,
    feed_mm_min: f64,
) -> Result<f64, CuttingError> {
    let radial = positive("radial engagement", radial_engagement_mm)?;
    let axial = positive("axial depth", axial_depth_mm)?;
    let feed = positive("feed rate", feed_mm_min)?;
    finite("material removal rate", radial * axial * feed / 1000.0)
}

/// Power at the cutting edge: removal rate times the specific cutting force
/// declared for the material. Spindle and drive losses are not included.
pub fn cutting_power_kw(
    material_removal_rate_cm3_min: f64,
    specific_cutting_force_n_mm2: f64,
) -> Result<f64, CuttingError> {
    let rate = positive("material removal rate", material_removal_rate_cm3_min)?;
    let force = positive("specific cutting force", specific_cutting_force_n_mm2)?;
    finite("cutting power", rate * force / 60_000.0)
}

/// Mean tangential force on the cutter: cutting power divided by surface speed.
pub fn tangential_force_n(
    cutting_power_kw: f64,
    surface_speed_m_min: f64,
) -> Result<f64, CuttingError> {
    let power = positive("cutting power", cutting_power_kw)?;
    let speed = positive("surface speed", surface_speed_m_min)?;
    finite("tangential force", power * 60_000.0 / speed)
}

/// The declared parameters of one peripheral milling cut.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MillingCut {
    pub tool_diameter_mm: f64,
    pub flutes: u32,
    pub spindle_rpm: f64,
    pub feed_mm_min: f64,
    pub radial_engagement_mm: f64,
    pub axial_depth_mm: f64,
}

/// Metrics derived from a [`MillingCut`] alone, with no material data.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CutMetrics {
    pub surface_speed_m_min: f64,
    pub chip_load_mm: f64,
    pub max_chip_thickness_mm: f64,
    pub material_removal_rate_cm3_min: f64,
}

impl MillingCut {
    pub fn metrics(&self) -> Result<CutMetrics, CuttingError> {
        let chip_load_mm = chip_load_mm(self.feed_mm_min, self.flutes, self.spindle_rpm)?;
        Ok(CutMetrics {
            surface_speed_m_min: surface_speed_m_min(self.tool_diameter_mm, self.spindle_rpm)?,
            chip_load_mm,
            max_chip_thickness_mm: max_chip_thickness_mm(
                chip_load_mm,
                self.tool_diameter_mm,
                self.radial_engagement_mm,
            )?,
            material_removal_rate_cm3_min: material_removal_rate_cm3_min(
                self.radial_engagement_mm,
                self.axial_depth_mm,
                self.feed_mm_min,
            )?,
        })
    }
}
