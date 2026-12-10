//! Builds the machining engine's tool model from tool management records.
//!
//! The engine type is never stored. It is built on demand, and the engine's
//! own constructors decide whether the result is a valid tool.

use std::f64::consts::FRAC_PI_2;

use harness_kinematics::{Cutter, ProfilePoint, ToolSegment};

use super::{CutterKind, CutterSpec};
use crate::error::{Error, Result};

/// Chords used to draw a quarter circle (a ball end or a bull-nose corner).
pub const ARC_CHORDS: usize = 32;

/// A cutter profile for the engine, with how far the real profile may lie
/// outside it because arcs are drawn as chords.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineCutter {
    pub cutter: Cutter,
    /// The largest radial gap between a chord and its arc, plus round-off.
    /// Zero when the profile has no arcs.
    pub chord_gap_mm: f64,
}

fn point(z_mm: f64, radius_mm: f64) -> ProfilePoint {
    ProfilePoint { z_mm, radius_mm }
}

/// A quarter circle of `radius` whose lowest point is at z 0 and radius `base`,
/// rising to z `radius` and radius `base + radius`. Returns the points after
/// the first and the largest radial gap between a chord and its arc.
///
/// A chord lies inside its arc, since the arc's radius is a concave function
/// of z. The radial gap at one height is largest where the arc's tangent is
/// parallel to the chord, which for a circle is the chord's middle angle.
fn quarter_arc(base: f64, radius: f64) -> (Vec<ProfilePoint>, f64) {
    let at = |angle: f64| (radius - radius * angle.cos(), base + radius * angle.sin());
    let step = FRAC_PI_2 / ARC_CHORDS as f64;
    let mut points = Vec::with_capacity(ARC_CHORDS);
    let mut gap = 0.0_f64;
    let mut previous = (0.0, base);
    for k in 1..=ARC_CHORDS {
        // The last vertex is the full radius exactly, so the profile's largest
        // radius equals the nominal one.
        let next = if k == ARC_CHORDS {
            (radius, base + radius)
        } else {
            at(k as f64 * step)
        };
        let (z_mid, r_mid) = at((k as f64 - 0.5) * step);
        let chord =
            previous.1 + (next.1 - previous.1) * (z_mid - previous.0) / (next.0 - previous.0);
        gap = gap.max(r_mid - chord);
        points.push(point(next.0, next.1));
        previous = next;
    }
    // Round-off in the sines and cosines above, bounded generously.
    let roundoff = 64.0 * f64::EPSILON * (base + radius).max(1.0);
    (points, gap + roundoff)
}

/// The cutting end and neck of a cutter definition, from the tip to its reach.
pub fn cutter(spec: &CutterSpec) -> Result<EngineCutter> {
    spec.validate()?;
    let radius = 0.5 * spec.diameter_mm.get();
    let cutting = spec.cutting_length_mm.get();
    let mut profile = Vec::new();
    let mut chord_gap_mm = 0.0;
    // The height at which the cutting edge reaches its full radius.
    let full_at = match spec.kind {
        CutterKind::Flat => {
            profile.push(point(0.0, radius));
            0.0
        }
        CutterKind::Ball | CutterKind::BullNose => {
            let corner = match spec.corner_radius_mm {
                Some(corner) => corner.get(),
                None => radius,
            };
            profile.push(point(0.0, radius - corner));
            let (arc, gap) = quarter_arc(radius - corner, corner);
            profile.extend(arc);
            chord_gap_mm = gap;
            corner
        }
        CutterKind::Drill | CutterKind::SpotDrill | CutterKind::Chamfer | CutterKind::Engraving => {
            let length = spec.point_length_mm().ok_or_else(|| {
                Error::invalid("cutter point_angle_deg", "a pointed cutter needs its angle")
            })?;
            let tip = 0.5 * spec.tip_diameter_mm.map_or(0.0, |tip| tip.get());
            profile.push(point(0.0, tip));
            profile.push(point(length, radius));
            length
        }
    };
    if cutting > full_at {
        profile.push(point(cutting, radius));
    }
    if let (Some(reach), Some(neck)) = (spec.reach_mm, spec.neck_diameter_mm) {
        // The step down to the neck is drawn at the end of the cutting edge.
        profile.push(point(cutting, 0.5 * neck.get()));
        profile.push(point(reach.get(), 0.5 * neck.get()));
    }
    Ok(EngineCutter {
        cutter: Cutter {
            segment: ToolSegment { profile },
            cutting_length_mm: cutting,
        },
        chord_gap_mm,
    })
}
