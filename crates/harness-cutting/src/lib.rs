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
//!
//! Every input must be finite and between [`MIN_INPUT`] and [`MAX_INPUT`] in
//! its own unit. That is far wider than any real cut, and inside it no
//! result is lost to floating-point overflow or rounded to zero. A result can
//! itself fall outside the range (a chip thickness of 1e-18 mm, say), and is
//! then refused as the input to another function.
//!
//! Two inputs are easy to get wrong, so the API keeps them apart. Force comes
//! as a revolution average ([`mean_tangential_force_n`], for power and
//! torque) and as a per-tooth peak ([`peak_tangential_force_n`], for
//! deflection and holding loads; [`peak_cutting_forces_n`] for several teeth
//! at once). Specific cutting force for power must be a
//! [`SpecificCuttingForce`], which is built at the cut's chip thickness and
//! not from a bare handbook number; the peak takes kc1.1 and its exponent,
//! because every tooth has its own chip.
//!
//! A square end mill's edge runs straight up its side. A corner radius or a
//! taper is given as several [`EdgeLength`]s, and [`side_power_kw`] and
//! [`peak_edge_forces_n`] price each at its own radius and chip.

mod deflection;
mod edge;
mod error;
mod milling;

pub use deflection::{
    second_moment_of_area_mm4, tip_deflection_mm, tip_deflection_with_shear_mm,
    MaterialToolSection, ToolSection,
};
pub use edge::{peak_edge_forces_n, side_power_kw, EdgeLength};
pub use error::{CuttingError, MAX_INPUT, MIN_INPUT};
pub use milling::{
    chip_load_mm, cutting_power_kw, edge_power_kw, feed_per_tooth_for_chip_thickness_mm,
    feed_rate_mm_min, material_removal_rate_cm3_min, max_chip_thickness_mm, mean_chip_thickness_mm,
    mean_tangential_force_n, peak_cutting_forces_n, peak_tangential_force_n, spindle_speed_rpm,
    spindle_torque_n_m, surface_speed_m_min, tooth_passing_frequency_hz, torque_at_power_n_m,
    AxialCut, CutMetrics, MillingCut, PeakCuttingForces, SpecificCuttingForce,
};
