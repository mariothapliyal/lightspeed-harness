use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::error::{finite, positive, CuttingError};

/// A solid round length of the tool outside the holder. For a fluted length
/// the caller declares the equivalent solid diameter, which is smaller than
/// the cutting diameter (about 0.8 of it is a common figure for 2 to 4 flute
/// end mills). Stiffness goes with the fourth power, so passing the cutting
/// diameter for the flutes understates their deflection about 2.4 times.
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
/// holder. Sections are not checked for order: a reversed list gives a
/// plausible wrong answer, so a caller must know which end its list starts
/// from.
///
/// Pass the force while a tooth is cutting, such as
/// [`peak_tangential_force_n`](crate::peak_tangential_force_n) or a declared
/// radial force, never the revolution-averaged
/// [`mean_tangential_force_n`](crate::mean_tangential_force_n).
///
/// The result is neither an upper nor a lower bound. Loading the tip
/// overstates it, since the cutting force acts along the depth of cut. The
/// rigid clamp understates it, since holder, collet and spindle compliance
/// can be as large as the tool's own bending. It is static, so it says
/// nothing about chatter, and it ignores shear, which matters below a
/// stick-out of about 3 diameters.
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
        let length = positive("section length", section.length_mm)?;
        let inertia = second_moment_of_area_mm4(section.diameter_mm)?;
        // far^3 - near^3 with far = near + length, expanded so a short
        // section far from the tip is not lost to rounding.
        let cubes = length * (3.0 * near * near + 3.0 * near * length + length * length);
        sum += cubes / inertia;
        near += length;
    }
    finite("tip deflection", force * sum / (3.0 * modulus_n_mm2))
}

/// One solid round section of a multi-material stepped tool, with its own
/// elastic modulus and Poisson's ratio (for example, a carbide cutter in a
/// steel extension).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MaterialToolSection {
    pub length_mm: f64,
    pub diameter_mm: f64,
    pub youngs_modulus_gpa: f64,
    pub poissons_ratio: f64,
}

/// Sideways deflection of a stepped multi-material tool tip under a tip force,
/// including both Euler-Bernoulli bending and Timoshenko shear deformation.
///
/// For each solid round section with Poisson's ratio `nu`, the shear modulus is
/// `G = E / (2 * (1 + nu))` and Cowper's circular shear coefficient is
/// `kappa = 6 * (1 + nu) / (7 + 6 * nu)`. Sections run from tip to holder.
pub fn tip_deflection_with_shear_mm(
    force_n: f64,
    sections_from_tip: &[MaterialToolSection],
) -> Result<f64, CuttingError> {
    let force = positive("force", force_n)?;
    if sections_from_tip.is_empty() {
        return Err(CuttingError::NoSections);
    }
    let mut near = 0.0_f64;
    let mut bending_compliance = 0.0_f64;
    let mut shear_compliance = 0.0_f64;
    for section in sections_from_tip {
        let length = positive("section length", section.length_mm)?;
        let diameter = positive("section diameter", section.diameter_mm)?;
        let modulus_n_mm2 = positive("Young's modulus", section.youngs_modulus_gpa)? * 1000.0;
        let nu = section.poissons_ratio;
        if !(0.0..0.5).contains(&nu) {
            return Err(CuttingError::PoissonsRatio);
        }
        let inertia = second_moment_of_area_mm4(diameter)?;
        let area = finite("section area", PI * diameter * diameter / 4.0)?;
        let shear_modulus_n_mm2 = modulus_n_mm2 / (2.0 * (1.0 + nu));
        let kappa = 6.0 * (1.0 + nu) / (7.0 + 6.0 * nu);
        let cubes = length * (3.0 * near * near + 3.0 * near * length + length * length);
        bending_compliance += cubes / (3.0 * modulus_n_mm2 * inertia);
        shear_compliance += length / (kappa * shear_modulus_n_mm2 * area);
        near += length;
    }
    finite(
        "tip deflection",
        force * (bending_compliance + shear_compliance),
    )
}
