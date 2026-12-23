//! Builds the machining engine's tool model from tool management records.
//!
//! The engine type is never stored. It is built on demand, and the engine's
//! own constructors decide whether the result is a valid tool.

use std::f64::consts::FRAC_PI_2;

use harness_kinematics::{
    ControlPoint, Cutter, ProfilePoint, ToolAssembly, ToolSegment, ToolSettings,
};

use super::{CutterKind, CutterSpec, ToolingState};
use crate::error::{Error, Result};
use crate::ids::ToolAssemblyId;

/// Each chord of an arc is split until it lies within this distance of the
/// arc, measured radially at one height.
pub const ARC_TARGET_GAP_MM: f64 = 0.001;
/// Most chords used to draw a quarter circle. Past this the reported gap is
/// whatever the chords reach.
pub const MAX_ARC_CHORDS: usize = 256;
/// Equal chords a quarter circle starts from before it is split.
const START_CHORDS: usize = 8;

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
/// parallel to the chord, which for a circle is the chord's middle angle, so
/// each chord's gap is computed exactly there. Near the tip the gap shrinks
/// only in proportion to the chord's angle, so chords are split where needed
/// rather than drawn equal.
fn quarter_arc(base: f64, radius: f64) -> (Vec<ProfilePoint>, f64) {
    let at = |angle: f64| {
        if angle == FRAC_PI_2 {
            // The full radius exactly, so the profile's largest radius is the nominal one.
            (radius, base + radius)
        } else {
            (radius - radius * angle.cos(), base + radius * angle.sin())
        }
    };
    let gap = |low: f64, high: f64| {
        let (a, b) = (at(low), at(high));
        let (z_mid, r_mid) = at(0.5 * (low + high));
        r_mid - (a.1 + (b.1 - a.1) * (z_mid - a.0) / (b.0 - a.0))
    };
    let mut angles: Vec<f64> = (0..=START_CHORDS)
        .map(|k| {
            if k == START_CHORDS {
                FRAC_PI_2
            } else {
                FRAC_PI_2 * k as f64 / START_CHORDS as f64
            }
        })
        .collect();
    loop {
        let mut split = Vec::with_capacity(2 * angles.len());
        let mut changed = false;
        for pair in angles.windows(2) {
            split.push(pair[0]);
            if gap(pair[0], pair[1]) > ARC_TARGET_GAP_MM {
                split.push(0.5 * (pair[0] + pair[1]));
                changed = true;
            }
        }
        split.extend(angles.last().copied());
        if !changed || split.len() > MAX_ARC_CHORDS + 1 {
            break;
        }
        angles = split;
    }
    let largest = angles
        .windows(2)
        .map(|pair| gap(pair[0], pair[1]))
        .fold(0.0_f64, f64::max);
    let points = angles
        .iter()
        .skip(1)
        .map(|&angle| {
            let (z, r) = at(angle);
            point(z, r)
        })
        .collect();
    // Round-off in the sines and cosines above, bounded generously.
    let roundoff = 64.0 * f64::EPSILON * (base + radius).max(1.0);
    (points, largest + roundoff)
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

/// Whether a cutter's edges run to a point on its axis, as a ball's and a
/// drill's do. The planner sends such a cutter straight down into metal
/// unless somebody says that it does not cut at its centre
/// (`CompiledTool::cuts_at_centre` in `harness-cam` reads the same outline).
pub fn runs_to_a_point(spec: &CutterSpec) -> bool {
    cutter(spec).is_ok_and(|built| {
        built
            .cutter
            .segment
            .profile
            .first()
            .is_some_and(|tip| tip.radius_mm <= 0.0)
    })
}

/// The engine's model of one tool assembly, with what a job manifest also needs.
#[derive(Clone, Debug, PartialEq)]
pub struct EngineTool {
    pub assembly: ToolAssembly,
    pub nominal_diameter_mm: f64,
    pub flutes: u32,
    /// The [inward, outward] radial tolerance given to the engine.
    pub cutter_radial_tolerance_mm: [f64; 2],
    /// Whether the cutter's record says it cuts at its centre.
    pub centre_cutting: Option<bool>,
}

fn engine_error(error: harness_kinematics::ToolError) -> Error {
    Error::invalid("engine tool", error.to_string())
}

impl ToolingState {
    /// Builds the engine's tool assembly from a library assembly.
    ///
    /// `spindle_nose` belongs to the machine, so the caller supplies it, with
    /// z measured from the gauge line (its first point at z 0). The cutter's
    /// radial tolerance is half the diameter tolerance inward, and half the
    /// diameter tolerance plus the chord gap outward.
    ///
    /// The latest measurement, if any, is the measured gauge length, with the
    /// assembly's gauge tolerance. A latest measurement outside a tolerance is
    /// refused rather than replaced by the nominal length, because it says the
    /// nominal length is wrong.
    pub fn engine_tool(
        &self,
        id: &ToolAssemblyId,
        spindle_nose: &ToolSegment,
    ) -> Result<EngineTool> {
        let record = self.assembly(id)?;
        let cutter = &self.cutter(&record.spec.cutter)?.spec;
        let holder = &self.holder(&record.spec.holder)?.spec;
        if spindle_nose.profile.first().map(|p| p.z_mm) != Some(0.0) {
            return Err(Error::invalid(
                "spindle nose",
                "its profile must start at z 0, the gauge line",
            ));
        }
        let built = self::cutter(cutter)?;
        let stick_out = record.spec.stick_out_mm.get();
        let gauge = record.declared_gauge_mm.get();
        let shank_radius = 0.5 * cutter.shank_diameter_mm.get();
        let shank = ToolSegment {
            profile: vec![
                point(cutter.reach(), shank_radius),
                point(stick_out, shank_radius),
            ],
        };
        let holder_segment = ToolSegment {
            profile: holder
                .body
                .iter()
                .map(|p| point(p.z_mm.get() + stick_out, p.radius_mm.get()))
                .collect(),
        };
        let nose = ToolSegment {
            profile: spindle_nose
                .profile
                .iter()
                .map(|p| point(p.z_mm + gauge, p.radius_mm))
                .collect(),
        };
        let mut settings = ToolSettings {
            control_point: ControlPoint::Tip,
            measured_gauge_mm: None,
            measured_tolerance_mm: None,
        };
        if let Some(latest) = record.latest() {
            let deviations = record.deviations(cutter.diameter_mm.get(), &latest.input);
            if !deviations.is_empty() {
                return Err(Error::invalid(
                    "tool assembly",
                    format!(
                        "{id}'s latest measurement (by {} at {} ms) is out of tolerance: {}; measure it again or declare a new assembly",
                        latest.by,
                        latest.at_ms,
                        deviations.join("; ")
                    ),
                ));
            }
            settings.measured_gauge_mm = Some(latest.input.gauge_length_mm.get());
            settings.measured_tolerance_mm = Some(record.spec.gauge_tolerance_mm.get());
        }
        let half = 0.5 * record.spec.diameter_tolerance_mm.get();
        let tolerance = [half, half + built.chord_gap_mm];
        let assembly = ToolAssembly::new(gauge, built.cutter, shank, holder_segment, nose)
            .and_then(|tool| tool.with_settings(settings))
            .and_then(|tool| tool.with_cutter_radial_tolerance(tolerance[0], tolerance[1]))
            .map_err(engine_error)?;
        Ok(EngineTool {
            assembly,
            nominal_diameter_mm: cutter.diameter_mm.get(),
            flutes: cutter.flutes,
            cutter_radial_tolerance_mm: tolerance,
            centre_cutting: cutter.centre_cutting,
        })
    }
}
