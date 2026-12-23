use std::f64::consts::TAU;

use serde::{Deserialize, Serialize};

use crate::error::{finite, non_negative, positive, CuttingError, MIN_INPUT};
use crate::milling::{cutting_power_kw, edge_power_kw, engagement_angle_rad, PeakCuttingForces};
use crate::{MillingCut, SpecificCuttingForce};

/// One length of a cutter's edge, as its outline shows it. A square end mill
/// has one, straight up its side. A corner radius, a taper or a chamfer is
/// priced as several, because each stands at its own radius and lead angle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EdgeLength {
    /// Its distance from the tool axis, at its widest.
    pub radius_mm: f64,
    /// How much of the depth of cut it covers.
    pub height_mm: f64,
    /// Its own length, at least its height. The sine of its lead angle, the
    /// angle between it and the plane of the feed, is height over length: 1
    /// up a straight side, less where the edge leans.
    pub length_mm: f64,
}

impl EdgeLength {
    fn lead_sine(&self) -> Result<f64, CuttingError> {
        let height = positive("edge height", self.height_mm)?;
        let length = positive("edge length", self.length_mm)?;
        if length < height {
            return Err(CuttingError::EdgeShorterThanItsHeight);
        }
        Ok(height / length)
    }

    /// The part of `cut` this length makes, as a cut of a square cutter of its
    /// own radius, or none when the metal does not reach it. The metal's edge
    /// lies as far from the tool axis for every length, so a length nearer the
    /// axis stands that much less deep in it.
    fn share_of(&self, cut: &MillingCut) -> Result<Option<MillingCut>, CuttingError> {
        let radius = positive("edge radius", self.radius_mm)?;
        let nearer_the_axis = 0.5 * cut.tool_diameter_mm - radius;
        let radial_engagement_mm = (cut.radial_engagement_mm - nearer_the_axis).min(2.0 * radius);
        Ok((radial_engagement_mm >= MIN_INPUT).then_some(MillingCut {
            tool_diameter_mm: 2.0 * radius,
            radial_engagement_mm,
            axial_depth_mm: self.height_mm,
            ..*cut
        }))
    }
}

/// Power at the cutting edge of a sideways cut, over every length of the
/// edge in it: the chip, and the edge force where the material declares one.
///
/// On a length whose lead angle is `k` the chip is `sin k` times as thick as
/// on a straight side and as much wider, so the metal removed is the same and
/// its specific cutting force `sin k ^ -mc` times as high. The edge force
/// acts along the whole of the length. `cut.axial_depth_mm` is not used: the
/// heights of `edges` say how deep the cut is.
pub fn side_power_kw(
    cut: &MillingCut,
    edges: &[EdgeLength],
    kc1_1_n_mm2: f64,
    exponent_mc: f64,
    edge_force_n_per_mm: f64,
) -> Result<f64, CuttingError> {
    let mut power_kw = 0.0;
    for length in edges {
        let sine = length.lead_sine()?;
        let Some(share) = length.share_of(cut)? else {
            continue;
        };
        let metrics = share.metrics()?;
        let kc = SpecificCuttingForce::kienzle(
            kc1_1_n_mm2,
            exponent_mc,
            metrics.mean_chip_thickness_mm * sine,
        )?;
        power_kw += cutting_power_kw(metrics.material_removal_rate_cm3_min, kc)?
            + edge_power_kw(&share, edge_force_n_per_mm)? / sine;
    }
    finite("cutting power", power_kw)
}

/// Rotations tried over one tooth pitch before the best is refined.
const PEAK_ROTATIONS: u32 = 240;

/// The lengths of the edge still in the cut at some angle, added up, so that
/// the force on a tooth there needs one power of its chip thickness.
#[derive(Clone, Copy, Default)]
struct InTheCut {
    /// Where the innermost of these lengths leaves the cut.
    until: f64,
    /// Tangential force: the factor on `kc1.1 * h^(1 - mc)`, and the edge force.
    chip: f64,
    edge: f64,
    /// The same with each length's lead sine, for the force across the tool.
    chip_across: f64,
    edge_across: f64,
}

/// Peak simultaneous tangential, radial and resultant cutting forces of a
/// sideways cut, over every length of the edge in it.
///
/// Each tooth in the cut is priced at its own chip thickness: at angle `phi`
/// from the start of the engagement a length of edge `ap` high with a lead
/// angle `k` has the tangential force
/// `ap / sin k * (kc1.1 * h^(1 - mc) + edge)` with `h = fz * sin phi * sin k`,
/// and across the tool `radial_to_tangential_ratio * sin k` times that (the
/// ratio is commonly 0.3 to 0.5 for sharp end mills, higher for worn edges;
/// the rest pushes along the tool). `edge_force_n_per_mm` is an optional
/// ploughing force (`K_te`, in N per mm of edge per tooth). The forces are
/// summed over the teeth in the cut and the peak is searched over one tooth
/// pitch, trying each rotation at which a length of a tooth leaves the cut. A
/// helical flute spreads the same forces over a range of rotations, so its
/// peak is never higher.
pub fn peak_edge_forces_n(
    cut: &MillingCut,
    edges: &[EdgeLength],
    kc1_1_n_mm2: f64,
    exponent_mc: f64,
    radial_to_tangential_ratio: f64,
    edge_force_n_per_mm: Option<f64>,
) -> Result<PeakCuttingForces, CuttingError> {
    let chip_load_mm = cut.metrics()?.chip_load_mm;
    let kc1_1 = positive("kc1.1", kc1_1_n_mm2)?;
    if !(0.0..1.0).contains(&exponent_mc) {
        return Err(CuttingError::KienzleExponent);
    }
    let radial_ratio = non_negative("radial-to-tangential ratio", radial_to_tangential_ratio)?;
    let edge_n_mm = match edge_force_n_per_mm {
        Some(value) => non_negative("edge force", value)?,
        None => 0.0,
    };
    let mut lengths = Vec::with_capacity(edges.len());
    for length in edges {
        let sine = length.lead_sine()?;
        if let Some(share) = length.share_of(cut)? {
            let (_, until) =
                engagement_angle_rad(share.tool_diameter_mm, share.radial_engagement_mm)?;
            let chip = length.height_mm * sine.powf(-exponent_mc);
            let edge = edge_n_mm * length.length_mm;
            lengths.push(InTheCut {
                until,
                chip,
                edge,
                chip_across: chip * sine,
                edge_across: edge * sine,
            });
        }
    }
    // From the length that stays in the cut longest to the one that leaves
    // first, each with the sum of those before it.
    lengths.sort_by(|a, b| b.until.total_cmp(&a.until));
    let mut sum = InTheCut::default();
    for length in &mut lengths {
        sum.chip += length.chip;
        sum.edge += length.edge;
        sum.chip_across += length.chip_across;
        sum.edge_across += length.edge_across;
        *length = InTheCut {
            until: length.until,
            ..sum
        };
    }
    let phi_e = lengths.first().map_or(0.0, |length| length.until);
    let phi_p = TAU / f64::from(cut.flutes);

    // The summed tangential force, the summed force across the tool and the
    // length of the summed force vector with the first tooth at `first`.
    let at = |first: f64| {
        let (mut tangential, mut across, mut x, mut y) = (0.0, 0.0, 0.0, 0.0);
        for k in 0..cut.flutes {
            let phi = first + f64::from(k) * phi_p;
            let in_the_cut = lengths.partition_point(|length| phi <= length.until + 1e-12);
            let Some(met) = in_the_cut.checked_sub(1).and_then(|last| lengths.get(last)) else {
                break;
            };
            let chip = kc1_1 * (chip_load_mm * phi.sin().max(0.0)).powf(1.0 - exponent_mc);
            let force = chip * met.chip + met.edge;
            let radial = radial_ratio * (chip * met.chip_across + met.edge_across);
            tangential += force;
            across += radial;
            x -= force * phi.cos() + radial * phi.sin();
            y += force * phi.sin() - radial * phi.cos();
        }
        [tangential, across, x.hypot(y)]
    };
    // The largest of each sum over one pitch. The sums jump only where a
    // length enters or leaves, so those rotations are tried exactly, and
    // between them the best of an even spread is refined.
    let step = phi_p / f64::from(PEAK_ROTATIONS);
    let mut best = [(0.0, 0.0); 3];
    let mut last_until = f64::NAN;
    let leaves = lengths.iter().filter_map(|length| {
        let new = length.until != last_until;
        last_until = length.until;
        new.then(|| length.until - (length.until / phi_p).floor() * phi_p)
    });
    for first in (0..PEAK_ROTATIONS)
        .map(|i| f64::from(i) * step)
        .chain(leaves)
    {
        for (best, found) in best.iter_mut().zip(at(first)) {
            if found > best.1 {
                *best = (first, found);
            }
        }
    }
    for (i, best) in best.iter_mut().enumerate() {
        let (mut low, mut high) = ((best.0 - step).max(0.0), (best.0 + step).min(phi_p));
        for _ in 0..40 {
            let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
            let (at_a, at_b) = (at(a)[i], at(b)[i]);
            best.1 = best.1.max(at_a).max(at_b);
            if at_a < at_b {
                low = a;
            } else {
                high = b;
            }
        }
    }
    let [(_, tangential_n), (_, radial_n), (_, resultant_n)] = best;
    Ok(PeakCuttingForces {
        tangential_n: finite("peak tangential force", tangential_n)?,
        radial_n: finite("peak radial force", radial_n)?,
        resultant_n: finite("peak resultant force", resultant_n)?,
        teeth_engaged_max: ((phi_e / phi_p).ceil() as u32).clamp(1, cut.flutes),
    })
}
