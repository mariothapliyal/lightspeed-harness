use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::math::{Vec3, UNIT_INPUT_TOLERANCE};

/// The part frame in the table frame at rotary zero, or in the machine
/// frame for a machine with no table rotary.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkOffset {
    pub origin_mm: Vec3,
    pub x_axis: Vec3,
    pub z_axis: Vec3,
}

#[derive(Debug, Error, PartialEq)]
pub enum WorkOffsetError {
    #[error("the work offset origin must be finite")]
    Origin,
    #[error("work offset {axis} axis must be unit length within 1e-6 (norm {norm})")]
    AxisNorm { axis: &'static str, norm: f64 },
    #[error("work offset axes must be perpendicular within a dot product of 1e-6 (dot {dot})")]
    Perpendicular { dot: f64 },
}

impl WorkOffset {
    pub const fn identity() -> Self {
        Self {
            origin_mm: Vec3(0.0, 0.0, 0.0),
            x_axis: Vec3(1.0, 0.0, 0.0),
            z_axis: Vec3(0.0, 0.0, 1.0),
        }
    }

    pub fn validate(&self) -> Result<(), WorkOffsetError> {
        self.frame().map(|_| ())
    }

    pub(crate) fn frame(&self) -> Result<PartFrame, WorkOffsetError> {
        if !self.origin_mm.is_finite() {
            return Err(WorkOffsetError::Origin);
        }
        let x = self
            .x_axis
            .unit_from_input()
            .map_err(|norm| WorkOffsetError::AxisNorm { axis: "X", norm })?;
        let z = self
            .z_axis
            .unit_from_input()
            .map_err(|norm| WorkOffsetError::AxisNorm { axis: "Z", norm })?;
        let dot = x.dot(z);
        if dot.abs() > UNIT_INPUT_TOLERANCE {
            return Err(WorkOffsetError::Perpendicular { dot });
        }
        let y = z.cross(x);
        let y = y * y.norm().recip();
        Ok(PartFrame {
            origin_mm: self.origin_mm,
            x,
            y,
            z: x.cross(y),
        })
    }
}

pub(crate) struct PartFrame {
    pub(crate) origin_mm: Vec3,
    x: Vec3,
    y: Vec3,
    z: Vec3,
}

impl PartFrame {
    pub(crate) fn to_table(&self, vector: Vec3) -> Vec3 {
        self.x * vector.0 + self.y * vector.1 + self.z * vector.2
    }

    pub(crate) fn to_part(&self, vector: Vec3) -> Vec3 {
        Vec3(vector.dot(self.x), vector.dot(self.y), vector.dot(self.z))
    }
}
