use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::math::Vec3;

/// A point on the meridian of a revolved shape.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfilePoint {
    pub z_mm: f64,
    pub radius_mm: f64,
}

/// Piecewise linear meridian, with z measured from the tool tip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSegment {
    pub profile: Vec<ProfilePoint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cutter {
    pub segment: ToolSegment,
    pub cutting_length_mm: f64,
}

/// Control point on the tool axis, measured from the physical tip toward the spindle.
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlPoint {
    #[default]
    Tip,
    OnAxis {
        z_mm: f64,
    },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSettings {
    #[serde(default)]
    pub control_point: ControlPoint,
    #[serde(default)]
    pub measured_gauge_mm: Option<f64>,
    #[serde(default)]
    pub measured_tolerance_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolAssembly {
    gauge_length_mm: f64,
    cutting_length_mm: f64,
    settings: ToolSettings,
    segments: [ToolSegment; 4],
    cutter_radial_tolerance_mm: [f64; 2],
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
    #[error("cutting length must be finite, positive and no longer than the cutter segment")]
    CuttingLength,
    #[error("control point must be a finite distance at or above the tip")]
    ControlPoint,
    #[error("measured gauge length requires a finite nonnegative tolerance")]
    MeasuredTolerance,
    #[error("measured gauge length must be finite, positive and within the declared tolerance of nominal")]
    MeasuredGauge,
    #[error("invalid revolved profile for {0}")]
    Profile(&'static str),
    #[error("tool profiles must start at the tip and meet in order: {0}")]
    Discontinuous(&'static str),
    #[error("tool placement requires a finite tip")]
    Placement,
    #[error("tool placement requires a unit axis within 1e-6 (norm {norm})")]
    AxisNorm { norm: f64 },
    #[error("cutter inward and outward radial tolerances must be finite and nonnegative")]
    CutterRadialTolerance,
}

impl ToolAssembly {
    /// The gauge length is measured from the tip to the holder/spindle-nose
    /// junction and must match the profiles there within 1e-9 mm.
    pub fn new(
        gauge_length_mm: f64,
        cutter: Cutter,
        shank: ToolSegment,
        holder: ToolSegment,
        spindle_nose: ToolSegment,
    ) -> Result<Self, ToolError> {
        if !gauge_length_mm.is_finite() || gauge_length_mm <= 0.0 {
            return Err(ToolError::GaugeLength);
        }
        let Cutter {
            segment,
            cutting_length_mm,
        } = cutter;
        let segments = [segment, shank, holder, spindle_nose];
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
            if name == "cutter"
                && (!cutting_length_mm.is_finite()
                    || cutting_length_mm <= 0.0
                    || cutting_length_mm > last.z_mm - first.z_mm)
            {
                return Err(ToolError::CuttingLength);
            }
            if name == "cutter" && segment.profile.iter().all(|p| p.radius_mm == 0.0) {
                return Err(ToolError::Profile(name));
            }
            if name == "spindle nose" && (gauge_length_mm - first.z_mm).abs() > 1e-9 {
                return Err(ToolError::GaugeGeometry);
            }
            end = last.z_mm;
        }
        Ok(Self {
            gauge_length_mm,
            cutting_length_mm,
            settings: ToolSettings::default(),
            segments,
            cutter_radial_tolerance_mm: [0.0; 2],
        })
    }

    pub fn with_settings(mut self, settings: ToolSettings) -> Result<Self, ToolError> {
        if let ControlPoint::OnAxis { z_mm } = settings.control_point {
            if !z_mm.is_finite() || z_mm < 0.0 {
                return Err(ToolError::ControlPoint);
            }
        }
        if settings
            .measured_tolerance_mm
            .is_some_and(|tolerance| !tolerance.is_finite() || tolerance < 0.0)
        {
            return Err(ToolError::MeasuredTolerance);
        }
        if let Some(gauge) = settings.measured_gauge_mm {
            let tolerance = settings
                .measured_tolerance_mm
                .ok_or(ToolError::MeasuredTolerance)?;
            let roundoff_mm = 2.0 * f64::EPSILON * self.gauge_length_mm.max(1.0);
            let holder_start = self.segments[2].profile.first().map_or(0.0, |p| p.z_mm);
            let shifted_holder_start = holder_start + (gauge - self.gauge_length_mm);
            if !gauge.is_finite()
                || gauge <= 0.0
                || shifted_holder_start <= 0.0
                || (gauge - self.gauge_length_mm).abs() > tolerance + roundoff_mm
            {
                return Err(ToolError::MeasuredGauge);
            }
        }
        self.settings = settings;
        Ok(self)
    }

    /// Declare radial error bounds relative to the nominal cutter profile.
    /// At each axial position the real radius must lie between the nominal
    /// radius minus the inward tolerance (clamped to zero) and the nominal
    /// radius plus the outward tolerance. Include arc approximation error,
    /// wear and runout as needed; the axial extent is unchanged.
    pub fn with_cutter_radial_tolerance(
        mut self,
        inward_mm: f64,
        outward_mm: f64,
    ) -> Result<Self, ToolError> {
        if ![inward_mm, outward_mm]
            .into_iter()
            .all(|r| r.is_finite() && r >= 0.0)
        {
            return Err(ToolError::CutterRadialTolerance);
        }
        self.cutter_radial_tolerance_mm = [inward_mm, outward_mm];
        Ok(self)
    }

    /// [Inward, outward] radial error of the nominal cutter profile.
    pub fn cutter_radial_tolerance_mm(&self) -> [f64; 2] {
        self.cutter_radial_tolerance_mm
    }

    /// Nominal distance from the physical tip to the holder/spindle-nose junction.
    pub fn gauge_length_mm(&self) -> f64 {
        self.gauge_length_mm
    }

    pub fn cutting_length_mm(&self) -> f64 {
        self.cutting_length_mm
    }

    pub fn settings(&self) -> ToolSettings {
        self.settings
    }

    pub(crate) fn control_point_offset_mm(&self) -> f64 {
        match self.settings.control_point {
            ControlPoint::Tip => 0.0,
            ControlPoint::OnAxis { z_mm } => z_mm,
        }
    }

    pub(crate) fn physical_gauge_mm(&self) -> f64 {
        self.settings
            .measured_gauge_mm
            .unwrap_or(self.gauge_length_mm)
    }

    /// Shift of spindle-anchored members (`Holder`, `SpindleNose`) relative to the physical tip.
    pub(crate) fn gauge_shift_mm(&self) -> f64 {
        self.physical_gauge_mm() - self.gauge_length_mm
    }

    pub(crate) fn control_gauge_mm(&self) -> f64 {
        self.physical_gauge_mm() - self.control_point_offset_mm()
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
