use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::error::{finite, positive, CuttingError};

/// A solid round length of the tool outside the holder. For a fluted length
/// the caller declares the equivalent solid diameter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ToolSection {
    pub length_mm: f64,
    pub diameter_mm: f64,
}

/// Second moment of area of a solid round section about a diameter.
pub fn second_moment_of_area_mm4(diameter_mm: f64) -> Result<f64, CuttingError> {
    let diameter = positive("section diameter", diameter_mm)?;
    finite("second moment of area", PI * diameter.powi(4) / 64.0)
}

/// Sideways deflection of the tool tip under a force applied at the tip,
/// treating the tool as a stepped cantilever held rigidly at the holder face
/// (Euler-Bernoulli bending, one material). Sections run from the tip to the
/// holder. Holder, spindle and machine compliance are not included, and a
/// force spread along the flutes deflects the tip less than this.
pub fn tip_deflection_mm(
    force_n: f64,
    youngs_modulus_gpa: f64,
    sections_from_tip: &[ToolSection],
) -> Result<f64, CuttingError> {
    let force = positive("force", force_n)?;
    let modulus_n_mm2 = positive("Young's modulus", youngs_modulus_gpa)? * 1000.0;
    if sections_from_tip.is_empty() {
        return Err(CuttingError::NoSections);
    }
    let mut near = 0.0_f64;
    let mut sum = 0.0;
    for section in sections_from_tip {
        let far = near + positive("section length", section.length_mm)?;
        let inertia = second_moment_of_area_mm4(section.diameter_mm)?;
        sum += (far.powi(3) - near.powi(3)) / inertia;
        near = far;
    }
    finite("tip deflection", force * sum / (3.0 * modulus_n_mm2))
}
