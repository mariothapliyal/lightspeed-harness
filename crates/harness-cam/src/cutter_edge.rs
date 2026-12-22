//! The edge of a declared cutter as the cutting maths wants it: in lengths,
//! each with its own radius and lean, read from the cutter's outline. A
//! corner radius cuts a thinner chip on a longer edge than a straight side
//! does, so it needs more force for the same metal.

use harness_cutting::EdgeLength;
use harness_kinematics::ProfilePoint;

use crate::manifest::CompiledTool;

/// The most one length's radius may grow, as a share of the cutter's radius.
/// Each length is priced at its widest, so the sum is never too low and at
/// most about this much too high.
const WIDEST_STEP: f64 = 0.01;

/// Heights closer than this are the same.
const SAME_MM: f64 = 1e-9;

fn outline(tool: &CompiledTool) -> &[ProfilePoint] {
    &tool.assembly.segments()[0].profile
}

/// The lengths of edge up the side of the cutter in a cut `depth_mm` deep,
/// from the tip up. A square end mill has one.
pub(crate) fn up_the_side(tool: &CompiledTool, depth_mm: f64) -> Vec<EdgeLength> {
    let widest_step_mm = WIDEST_STEP * tool.max_cutter_radius_mm;
    let mut out = Vec::new();
    let mut covered_mm = 0.0;
    for pair in outline(tool).windows(2) {
        let [a, b] = pair else { continue };
        let top = b.z_mm.min(depth_mm);
        if top - a.z_mm <= SAME_MM {
            continue;
        }
        let radius_at =
            |z: f64| a.radius_mm + (b.radius_mm - a.radius_mm) * (z - a.z_mm) / (b.z_mm - a.z_mm);
        let across = (radius_at(top) - a.radius_mm).abs();
        let parts = (across / widest_step_mm).ceil().max(1.0) as usize;
        let height_mm = (top - a.z_mm) / parts as f64;
        for part in 0..parts {
            let from = radius_at(a.z_mm + height_mm * part as f64);
            let to = radius_at(a.z_mm + height_mm * (part + 1) as f64);
            out.push(EdgeLength {
                radius_mm: from.max(to),
                height_mm,
                length_mm: height_mm.hypot(to - from),
            });
        }
        covered_mm = top;
    }
    // Metal above the outline's end is taken as met by a straight side.
    if depth_mm - covered_mm > SAME_MM {
        out.push(EdgeLength {
            radius_mm: tool.max_cutter_radius_mm,
            height_mm: depth_mm - covered_mm,
            length_mm: depth_mm - covered_mm,
        });
    }
    out
}

/// The rings of the cutter's end that a move straight down through `depth_mm`
/// of metal cuts with: each ring's share of the area under the whole cutter,
/// and the angle between its edge and the tool axis, half the point angle of
/// a drill and 90 for a flat end.
pub(crate) fn under_the_end(tool: &CompiledTool, depth_mm: f64) -> Vec<(f64, f64)> {
    let area = |radius: f64| (radius / tool.max_cutter_radius_mm).powi(2);
    let mut widest = tool.tip_radius_mm;
    let mut out = Vec::new();
    if widest > 0.0 {
        out.push((area(widest), 90.0));
    }
    for pair in outline(tool).windows(2) {
        let [a, b] = pair else { continue };
        if a.z_mm >= depth_mm || b.radius_mm <= widest {
            continue;
        }
        let (across, up) = (b.radius_mm - a.radius_mm, b.z_mm - a.z_mm);
        // No wider than the outline is at the top of the metal.
        let deep = if up > 0.0 {
            ((depth_mm - a.z_mm) / up).min(1.0)
        } else {
            1.0
        };
        let to = (a.radius_mm + across * deep).max(widest);
        let lip_angle_deg = across.atan2(up).to_degrees().clamp(1.0, 90.0);
        out.push((area(to) - area(widest), lip_angle_deg));
        widest = to;
    }
    out
}
