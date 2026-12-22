use std::f64::consts::{PI, TAU};

use serde::{Deserialize, Serialize};

use crate::error::{finite, flute_count, non_negative, positive, CuttingError};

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

/// Tooth-passing frequency in Hz: `flutes * spindle_rpm / 60`.
/// Used to check proximity to workpiece or tool natural frequencies.
pub fn tooth_passing_frequency_hz(flutes: u32, spindle_rpm: f64) -> Result<f64, CuttingError> {
    let flutes = flute_count(flutes)?;
    let rpm = positive("spindle speed", spindle_rpm)?;
    finite("tooth-passing frequency", flutes * rpm / 60.0)
}

/// Chip load, also called feed per tooth: how far the tool advances between
/// one flute's cut and the next.
///
/// The feed is the speed of the tool relative to the work at the cut. On a
/// move that turns a rotary axis this is not the programmed feed.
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
/// cutter on a straight path. Below half the diameter of radial engagement the
/// chip is thinner than the chip load (radial chip thinning); from half upward
/// they are equal.
///
/// Axial thinning on ball, bull-nose and high-feed cutters is not modelled.
/// A result below the cutting edge radius means the edge rubs instead of
/// cutting; that radius is tool data this crate does not hold.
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
///
/// The result grows without limit as radial engagement goes to zero (5 times
/// the thickness at 1% of the diameter). The caller must cap it: flute chip
/// room, surface finish and machine acceleration limit the feed first, and in
/// an internal corner the real engagement is larger than the programmed one.
pub fn feed_per_tooth_for_chip_thickness_mm(
    max_chip_thickness_mm: f64,
    tool_diameter_mm: f64,
    radial_engagement_mm: f64,
) -> Result<f64, CuttingError> {
    let thickness = positive("chip thickness", max_chip_thickness_mm)?;
    let factor = thinning_factor(tool_diameter_mm, radial_engagement_mm)?;
    finite("chip load", thickness / factor)
}

/// Average chip thickness over the arc a tooth is cutting, for a cut that
/// starts or ends at zero thickness: chip load times `2r` over the engagement
/// angle `acos(1 - 2r)`, with `r = ae / D`.
/// This is the thickness a specific cutting force must be corrected to; see
/// [`SpecificCuttingForce`].
pub fn mean_chip_thickness_mm(
    chip_load_mm: f64,
    tool_diameter_mm: f64,
    radial_engagement_mm: f64,
) -> Result<f64, CuttingError> {
    let chip_load = positive("chip load", chip_load_mm)?;
    let factor = mean_factor(tool_diameter_mm, radial_engagement_mm)?;
    finite("mean chip thickness", chip_load * factor)
}

fn engagement_angle_rad(
    tool_diameter_mm: f64,
    radial_engagement_mm: f64,
) -> Result<(f64, f64), CuttingError> {
    let diameter = positive("tool diameter", tool_diameter_mm)?;
    let radial = positive("radial engagement", radial_engagement_mm)?;
    if radial > diameter {
        return Err(CuttingError::RadialExceedsDiameter);
    }
    let ratio = radial / diameter;
    // Two forms of the same angle: acos loses a small ratio to rounding, and
    // asin loses precision as the ratio nears 1.
    let angle = if ratio < 0.25 {
        2.0 * ratio.sqrt().asin()
    } else {
        (1.0 - 2.0 * ratio).acos()
    };
    Ok((ratio, angle))
}

fn mean_factor(tool_diameter_mm: f64, radial_engagement_mm: f64) -> Result<f64, CuttingError> {
    let (ratio, engagement_angle) = engagement_angle_rad(tool_diameter_mm, radial_engagement_mm)?;
    Ok(2.0 * ratio / engagement_angle)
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
        Ok(2.0 * (ratio * (1.0 - ratio)).sqrt())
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

/// Specific cutting force (kc, N/mm^2) valid at one chip thickness.
///
/// kc is not a material constant: it rises as the chip gets thinner. A
/// handbook figure is kc1.1, quoted at 1 mm chip thickness, and used as it
/// stands at a mean chip thickness of 0.02 mm it is about 2.7 times too low
/// (exponent 0.25). This type can only be built by correcting kc1.1 to the
/// cut, or by declaring that a value already applies at the cut's thickness.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpecificCuttingForce {
    n_mm2: f64,
}

impl SpecificCuttingForce {
    /// Kienzle correction at mean chip thickness: `kc = kc1.1 * hm^-mc`, with
    /// `hm` from [`mean_chip_thickness_mm`] and the exponent `mc` declared for
    /// the material (from 0 up to, not including, 1). Use this for power and
    /// mean torque.
    pub fn kienzle(
        kc1_1_n_mm2: f64,
        exponent_mc: f64,
        mean_chip_thickness_mm: f64,
    ) -> Result<Self, CuttingError> {
        let kc1_1 = positive("kc1.1", kc1_1_n_mm2)?;
        let thickness = positive("mean chip thickness", mean_chip_thickness_mm)?;
        if !(0.0..1.0).contains(&exponent_mc) {
            return Err(CuttingError::KienzleExponent);
        }
        let n_mm2 = finite(
            "specific cutting force",
            kc1_1 * thickness.powf(-exponent_mc),
        )?;
        Ok(Self { n_mm2 })
    }

    /// Kienzle correction at maximum chip thickness: `kc(h_max) = kc1.1 * h_max^-mc`.
    /// Use this with [`peak_tangential_force_n`] so the force on one tooth is
    /// evaluated at `h_max` rather than overstated by `kc(h_m)`.
    pub fn kienzle_at_max(
        kc1_1_n_mm2: f64,
        exponent_mc: f64,
        max_chip_thickness_mm: f64,
    ) -> Result<Self, CuttingError> {
        let kc1_1 = positive("kc1.1", kc1_1_n_mm2)?;
        let thickness = positive("max chip thickness", max_chip_thickness_mm)?;
        if !(0.0..1.0).contains(&exponent_mc) {
            return Err(CuttingError::KienzleExponent);
        }
        let n_mm2 = finite(
            "specific cutting force",
            kc1_1 * thickness.powf(-exponent_mc),
        )?;
        Ok(Self { n_mm2 })
    }

    /// A value the caller declares is already valid at the chip thickness of
    /// the cut it is used for, such as one measured in a trial at that
    /// thickness. Never pass a handbook kc1.1 here.
    pub fn at_cut_chip_thickness(kc_n_mm2: f64) -> Result<Self, CuttingError> {
        Ok(Self {
            n_mm2: positive("specific cutting force", kc_n_mm2)?,
        })
    }

    pub fn n_mm2(&self) -> f64 {
        self.n_mm2
    }
}

/// Power at the cutting edge: removal rate times the specific cutting force
/// at the cut's mean chip thickness. Spindle and drive losses are not
/// included.
pub fn cutting_power_kw(
    material_removal_rate_cm3_min: f64,
    specific_cutting_force: SpecificCuttingForce,
) -> Result<f64, CuttingError> {
    let rate = positive("material removal rate", material_removal_rate_cm3_min)?;
    finite(
        "cutting power",
        rate * specific_cutting_force.n_mm2() / 60_000.0,
    )
}

/// Tangential force averaged over a whole revolution, including the time no
/// tooth is cutting: cutting power divided by surface speed.
///
/// Use it for power and [`spindle_torque_n_m`] only. It is not the load that
/// deflects the tool or that a rotary axis must hold: at low radial
/// engagement the force while a tooth cuts is 2 to 6 times higher. Use
/// [`peak_tangential_force_n`] or [`peak_cutting_forces_n`] for those.
pub fn mean_tangential_force_n(
    cutting_power_kw: f64,
    surface_speed_m_min: f64,
) -> Result<f64, CuttingError> {
    let power = positive("cutting power", cutting_power_kw)?;
    let speed = positive("surface speed", surface_speed_m_min)?;
    finite("mean tangential force", power * 60_000.0 / speed)
}

/// Highest tangential force on one tooth, taking the whole axial depth at
/// maximum chip thickness at once: `kc * ap * h_max`. That is exact for a
/// straight flute and an upper bound for a helical one. It assumes one tooth
/// in the cut; with several engaged at once use [`peak_cutting_forces_n`].
pub fn peak_tangential_force_n(
    specific_cutting_force: SpecificCuttingForce,
    axial_depth_mm: f64,
    max_chip_thickness_mm: f64,
) -> Result<f64, CuttingError> {
    let axial = positive("axial depth", axial_depth_mm)?;
    let thickness = positive("chip thickness", max_chip_thickness_mm)?;
    finite(
        "peak tangential force",
        specific_cutting_force.n_mm2() * axial * thickness,
    )
}

/// Peak simultaneous cutting forces across all flutes engaged in the cut,
/// including radial load and optional ploughing edge force.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PeakCuttingForces {
    /// The largest sum of the tangential forces on the teeth cutting at once.
    pub tangential_n: f64,
    /// That sum times the radial-to-tangential ratio.
    pub radial_n: f64,
    /// The largest sideways load on the tool: the length of the vector sum
    /// of every cutting tooth's tangential and radial force. Teeth on
    /// opposite sides of the cut pull against each other, so with several
    /// teeth cutting it is less than the two sums above would give.
    pub resultant_n: f64,
    pub teeth_engaged_max: u32,
}

/// Rotations tried over one tooth pitch before the best is refined.
const PEAK_ROTATIONS: u32 = 240;

/// Peak simultaneous tangential, radial, and resultant cutting forces for a
/// straight-flute peripheral milling cut.
///
/// Each tooth in the cut is priced at its own chip thickness: at angle `phi`
/// from the start of the engagement its tangential force is
/// `ap * (kc1.1 * h^(1 - mc) + edge)` with `h = fz * sin(phi)`, and its radial
/// force is `radial_to_tangential_ratio` times that (commonly 0.3 to 0.5 for
/// sharp end mills, higher for worn edges). `edge_force_n_per_mm` is an
/// optional ploughing force (`K_te`, in N per mm of axial engagement per
/// tooth). The forces are summed over the teeth in the cut and the peak is
/// searched over one tooth pitch, trying each rotation at which a tooth
/// leaves the cut. A helical flute spreads the same forces over a range of
/// rotations, so its peak is never higher.
pub fn peak_cutting_forces_n(
    cut: &MillingCut,
    kc1_1_n_mm2: f64,
    exponent_mc: f64,
    radial_to_tangential_ratio: f64,
    edge_force_n_per_mm: Option<f64>,
) -> Result<PeakCuttingForces, CuttingError> {
    let metrics = cut.metrics()?;
    let kc1_1 = positive("kc1.1", kc1_1_n_mm2)?;
    if !(0.0..1.0).contains(&exponent_mc) {
        return Err(CuttingError::KienzleExponent);
    }
    let radial_ratio = non_negative("radial-to-tangential ratio", radial_to_tangential_ratio)?;
    let edge_n_mm = match edge_force_n_per_mm {
        Some(value) => non_negative("edge force", value)?,
        None => 0.0,
    };
    let (_, phi_e) = engagement_angle_rad(cut.tool_diameter_mm, cut.radial_engagement_mm)?;
    let phi_p = TAU / f64::from(cut.flutes);

    // The summed tangential force and the length of the summed force vector
    // with the first tooth at `first`.
    let at = |first: f64| {
        let (mut tangential, mut x, mut y) = (0.0, 0.0, 0.0);
        for k in 0..cut.flutes {
            let phi = first + f64::from(k) * phi_p;
            if phi > phi_e + 1e-12 {
                break;
            }
            let thickness = metrics.chip_load_mm * phi.sin().max(0.0);
            let force =
                cut.axial_depth_mm * (kc1_1 * thickness.powf(1.0 - exponent_mc) + edge_n_mm);
            let radial = radial_ratio * force;
            tangential += force;
            x -= force * phi.cos() + radial * phi.sin();
            y += force * phi.sin() - radial * phi.cos();
        }
        (tangential, x.hypot(y))
    };
    // The largest of `value` over one pitch. The sums jump only where a tooth
    // enters or leaves, so those rotations are tried exactly, and between
    // them the best of an even spread is refined.
    let peak = |value: &dyn Fn(f64) -> f64| {
        let last_tooth_leaves = phi_e - (phi_e / phi_p).floor() * phi_p;
        let step = phi_p / f64::from(PEAK_ROTATIONS);
        let mut best = (0.0, value(0.0));
        for first in (1..PEAK_ROTATIONS)
            .map(|i| f64::from(i) * step)
            .chain([last_tooth_leaves])
        {
            let found = value(first);
            if found > best.1 {
                best = (first, found);
            }
        }
        let (mut low, mut high) = ((best.0 - step).max(0.0), (best.0 + step).min(phi_p));
        for _ in 0..40 {
            let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
            let (at_a, at_b) = (value(a), value(b));
            best.1 = best.1.max(at_a).max(at_b);
            if at_a < at_b {
                low = a;
            } else {
                high = b;
            }
        }
        best.1
    };
    let tangential_n = finite("peak tangential force", peak(&|first| at(first).0))?;
    let resultant_n = finite("peak resultant force", peak(&|first| at(first).1))?;
    Ok(PeakCuttingForces {
        tangential_n,
        radial_n: finite("peak radial force", tangential_n * radial_ratio)?,
        resultant_n,
        teeth_engaged_max: ((phi_e / phi_p).ceil() as u32).clamp(1, cut.flutes),
    })
}

/// Power spent on ploughing at the cutting edges: the edge force of every
/// tooth in the cut, averaged over a revolution, at the surface speed. Add it
/// to [`cutting_power_kw`] when the material declares an edge force beside
/// its specific cutting force.
pub fn edge_power_kw(cut: &MillingCut, edge_force_n_per_mm: f64) -> Result<f64, CuttingError> {
    let edge = non_negative("edge force", edge_force_n_per_mm)?;
    let metrics = cut.metrics()?;
    let (_, phi_e) = engagement_angle_rad(cut.tool_diameter_mm, cut.radial_engagement_mm)?;
    let mean_force_n = edge * cut.axial_depth_mm * f64::from(cut.flutes) * phi_e / TAU;
    finite(
        "edge power",
        mean_force_n * metrics.surface_speed_m_min / 60_000.0,
    )
}

/// A tool fed straight down into solid metal: a drill, or an end mill
/// plunging.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AxialCut {
    pub tool_diameter_mm: f64,
    pub flutes: u32,
    pub spindle_rpm: f64,
    pub feed_mm_min: f64,
    /// The angle between the cutting lips and the tool axis: half the point
    /// angle of a drill, 90 for a flat end.
    pub lip_angle_deg: f64,
}

impl AxialCut {
    /// Power at the cutting edge over the whole area under the tool: the chip,
    /// with the specific cutting force at the chip thickness of one lip, and
    /// the edge force of every lip along its length.
    ///
    /// The chip is `h = feed / (flutes * rpm) * sin(lip angle)` thick, which
    /// gives the usual drilling formula `Pc = fn * vc * D * kc / 240 000`. A lip
    /// runs from the axis to the rim, `D / 2 / sin(lip angle)` long, so
    /// `edge_force_n_per_mm` on it has a mean arm of `D / 4`. Pass 0 when the
    /// material declares none.
    pub fn power_kw(
        &self,
        kc1_1_n_mm2: f64,
        exponent_mc: f64,
        edge_force_n_per_mm: f64,
    ) -> Result<f64, CuttingError> {
        let diameter = positive("tool diameter", self.tool_diameter_mm)?;
        let edge = non_negative("edge force", edge_force_n_per_mm)?;
        let lip = positive("lip angle", self.lip_angle_deg)?;
        if lip > 90.0 {
            return Err(CuttingError::LipAngle);
        }
        let sin_lip = lip.to_radians().sin();
        let chip = chip_load_mm(self.feed_mm_min, self.flutes, self.spindle_rpm)? * sin_lip;
        let kc = SpecificCuttingForce::kienzle(kc1_1_n_mm2, exponent_mc, chip)?;
        let rate = finite(
            "material removal rate",
            PI * diameter * diameter / 4.0 * self.feed_mm_min / 1000.0,
        )?;
        let edge_torque_n_mm =
            f64::from(self.flutes) * edge * diameter * diameter / (8.0 * sin_lip);
        let edge_kw = edge_torque_n_mm * TAU * self.spindle_rpm / 60.0 / 1e6;
        finite("cutting power", cutting_power_kw(rate, kc)? + edge_kw)
    }
}

/// Torque at the spindle that gives this power at this speed.
pub fn torque_at_power_n_m(power_kw: f64, spindle_rpm: f64) -> Result<f64, CuttingError> {
    let power = positive("cutting power", power_kw)?;
    let rpm = positive("spindle speed", spindle_rpm)?;
    finite("spindle torque", power * 60_000.0 / (TAU * rpm))
}

/// Mean spindle torque from the revolution-averaged tangential force acting
/// at the tool radius. Equal to cutting power divided by angular speed.
pub fn spindle_torque_n_m(
    mean_tangential_force_n: f64,
    tool_diameter_mm: f64,
) -> Result<f64, CuttingError> {
    let force = positive("mean tangential force", mean_tangential_force_n)?;
    let diameter = positive("tool diameter", tool_diameter_mm)?;
    finite("spindle torque", force * diameter / 2000.0)
}

/// The declared parameters of one peripheral milling cut with a square end
/// mill. `tool_diameter_mm` is the diameter that is cutting: for a ball nose
/// at shallow depth that is smaller than the nominal diameter. `feed_mm_min`
/// is the speed of the tool relative to the work at the cut, which differs
/// from the programmed feed on a move that turns a rotary axis.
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
    pub mean_chip_thickness_mm: f64,
    pub material_removal_rate_cm3_min: f64,
}

impl MillingCut {
    /// Only the declared fields are held to the input range. The chip load
    /// derived from them is used as it comes, so a cut whose fields are all
    /// in range is never refused for it.
    pub fn metrics(&self) -> Result<CutMetrics, CuttingError> {
        let chip_load_mm = chip_load_mm(self.feed_mm_min, self.flutes, self.spindle_rpm)?;
        Ok(CutMetrics {
            surface_speed_m_min: surface_speed_m_min(self.tool_diameter_mm, self.spindle_rpm)?,
            chip_load_mm,
            max_chip_thickness_mm: chip_load_mm
                * thinning_factor(self.tool_diameter_mm, self.radial_engagement_mm)?,
            mean_chip_thickness_mm: chip_load_mm
                * mean_factor(self.tool_diameter_mm, self.radial_engagement_mm)?,
            material_removal_rate_cm3_min: material_removal_rate_cm3_min(
                self.radial_engagement_mm,
                self.axial_depth_mm,
                self.feed_mm_min,
            )?,
        })
    }
}
