use thiserror::Error;

use crate::math::Vec3;

/// A point on the meridian of a revolved shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfilePoint {
    pub z_mm: f64,
    pub radius_mm: f64,
}

/// Piecewise linear meridian, with z measured from the tool tip.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSegment {
    pub profile: Vec<ProfilePoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolAssembly {
    gauge_length_mm: f64,
    segments: [ToolSegment; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedTool<'a> {
    pub assembly: &'a ToolAssembly,
    pub tip_mm: Vec3,
    pub axis: Vec3,
}

impl PlacedTool<'_> {
    pub fn center_at_z(&self, z_mm: f64) -> Vec3 {
        self.tip_mm + self.axis * z_mm
    }
}

#[derive(Debug, Error, PartialEq)]
pub enum ToolError {
    #[error("gauge length must be finite and positive")]
    GaugeLength,
    #[error("gauge length must match the holder/spindle-nose junction within 1e-9 mm")]
    GaugeGeometry,
    #[error("invalid revolved profile for {0}")]
    Profile(&'static str),
    #[error("tool profiles must start at the tip and meet in order: {0}")]
    Discontinuous(&'static str),
    #[error("tool placement requires a finite tip")]
    Placement,
    #[error("tool placement requires a unit axis within 1e-6 (norm {norm})")]
    AxisNorm { norm: f64 },
}

impl ToolAssembly {
    /// The gauge length is measured from the tip to the holder/spindle-nose
    /// junction and must match the profiles there within 1e-9 mm.
    pub fn new(
        gauge_length_mm: f64,
        cutter: ToolSegment,
        shank: ToolSegment,
        holder: ToolSegment,
        spindle_nose: ToolSegment,
    ) -> Result<Self, ToolError> {
        if !gauge_length_mm.is_finite() || gauge_length_mm <= 0.0 {
            return Err(ToolError::GaugeLength);
        }
        let segments = [cutter, shank, holder, spindle_nose];
        let mut end = 0.0;
        for (segment, name) in segments
            .iter()
            .zip(["cutter", "shank", "holder", "spindle nose"])
        {
            let Some((first, last)) = segment.profile.first().zip(segment.profile.last()) else {
                return Err(ToolError::Profile(name));
            };
            if first.z_mm >= last.z_mm
                || segment
                    .profile
                    .iter()
                    .any(|p| !p.z_mm.is_finite() || !p.radius_mm.is_finite() || p.radius_mm < 0.0)
                || segment.profile.windows(2).any(|p| p[0].z_mm > p[1].z_mm)
            {
                return Err(ToolError::Profile(name));
            }
            if first.z_mm != end {
                return Err(ToolError::Discontinuous(name));
            }
            if name == "spindle nose" && (gauge_length_mm - first.z_mm).abs() > 1e-9 {
                return Err(ToolError::GaugeGeometry);
            }
            end = last.z_mm;
        }
        Ok(Self {
            gauge_length_mm,
            segments,
        })
    }

    /// Distance along the tool axis from the tip to the holder/spindle-nose junction.
    pub fn gauge_length_mm(&self) -> f64 {
        self.gauge_length_mm
    }

    /// Cutter, shank, holder and spindle nose, in that order.
    pub fn segments(&self) -> &[ToolSegment; 4] {
        &self.segments
    }

    pub fn place(&self, tip_mm: Vec3, axis: Vec3) -> Result<PlacedTool<'_>, ToolError> {
        if !tip_mm.is_finite() {
            return Err(ToolError::Placement);
        }
        let axis = axis
            .unit_from_input()
            .map_err(|norm| ToolError::AxisNorm { norm })?;
        Ok(PlacedTool {
            assembly: self,
            tip_mm,
            axis,
        })
    }
}
