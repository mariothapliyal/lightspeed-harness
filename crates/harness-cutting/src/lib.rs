//! Feeds and speeds maths for milling with a rotating cutter. Every function
//! is pure and refuses non-finite or out-of-range input instead of guessing.
//!
//! Units are in the names: lengths in mm, spindle speed in rev/min, feed in
//! mm/min, surface speed in m/min, removal rate in cm^3/min, force in N,
//! power in kW, specific cutting force in N/mm^2 and Young's modulus in GPa.
//!
//! The formulas are the standard textbook ones. They carry no material or
//! tool data: specific cutting force and modulus are inputs the caller
//! declares with their source.

mod deflection;
mod error;
mod milling;

pub use deflection::{second_moment_of_area_mm4, tip_deflection_mm, ToolSection};
pub use error::CuttingError;
pub use milling::{
    chip_load_mm, cutting_power_kw, feed_per_tooth_for_chip_thickness_mm, feed_rate_mm_min,
    material_removal_rate_cm3_min, max_chip_thickness_mm, spindle_speed_rpm, surface_speed_m_min,
    tangential_force_n, CutMetrics, MillingCut,
};
