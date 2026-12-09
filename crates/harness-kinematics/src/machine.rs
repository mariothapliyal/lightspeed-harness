use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::math::{Vec3, EPS};

const MAX_ROTARY_DEG: f64 = 1e6;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Table,
    #[default]
    Head,
}

impl Side {
    fn is_head(&self) -> bool {
        *self == Self::Head
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotaryKind {
    #[default]
    Bounded,
    /// Travel bounds do not apply; inverse uses the winding nearest the reference.
    Continuous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    ThreeAxis,
    FourAxis(Side),
    TableTable,
    HeadTable,
    HeadHead,
}

/// An inclusive range in mm (linear) or degrees (rotary), inset by the margin.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Travel {
    pub min: f64,
    pub max: f64,
    #[serde(default)]
    pub margin: f64,
}

impl Travel {
    fn valid(self) -> bool {
        self.min.is_finite() && self.max.is_finite() && self.min < self.max
    }

    fn valid_margin(self) -> bool {
        let effective = self.effective();
        self.margin.is_finite()
            && self.margin >= 0.0
            && (self.margin == 0.0 || self.margin < self.max * 0.5 - self.min * 0.5)
            && effective.valid()
    }

    pub(crate) fn effective(self) -> Self {
        Self {
            min: self.min + self.margin,
            max: self.max - self.margin,
            margin: 0.0,
        }
    }

    pub(crate) fn contains(self, value: f64) -> bool {
        value >= self.min && value <= self.max
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinearAxis {
    pub name: String,
    /// The moving chain. Omitted side retains the head-moving model.
    #[serde(default, skip_serializing_if = "Side::is_head")]
    pub side: Side,
    /// Direction of positive travel of the declared moving body in the base frame.
    pub direction: Vec3,
    pub travel_mm: Travel,
    /// Maximum speed in mm/min.
    #[serde(default)]
    pub max_rate: Option<f64>,
    /// Maximum acceleration in mm/s².
    #[serde(default)]
    pub max_accel: Option<f64>,
}

impl LinearAxis {
    pub(crate) fn tool_relative_direction(&self) -> Vec3 {
        match self.side {
            Side::Head => self.direction,
            Side::Table => self.direction * -1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotaryAxis {
    pub name: String,
    pub side: Side,
    /// Positive angles follow the right-hand rule for the moving body (table
    /// or head) about this direction. For an ISO 841 convention (positive is
    /// tool motion relative to the work), declare the reversed direction on
    /// table axes.
    pub direction: Vec3,
    pub pivot_mm: Vec3,
    #[serde(default)]
    pub kind: RotaryKind,
    /// Bounded limits must not exceed ±1,000,000 degrees, to preserve angle precision.
    pub travel_deg: Travel,
    /// Maximum speed in degrees/min.
    #[serde(default)]
    pub max_rate: Option<f64>,
    /// Maximum acceleration in degrees/s².
    #[serde(default)]
    pub max_accel: Option<f64>,
    #[serde(default)]
    pub load: Option<RotaryLoad>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotaryLoad {
    pub max_torque_nm: f64,
    pub max_load_kg: f64,
    #[serde(default)]
    pub centre_height_mm: Option<f64>,
    pub envelopes: Vec<RotaryEnvelope>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RotaryEnvelope {
    pub tailstock: bool,
    pub max_diameter_mm: f64,
    pub max_length_mm: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Workpiece {
    pub mass_kg: f64,
    pub diameter_mm: f64,
    pub length_mm: f64,
    /// Radial distance from the rotary axis to the centre of mass, in mm.
    pub com_offset_mm: f64,
    pub tailstock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorkpieceViolation {
    Mass {
        mass_kg: f64,
        max_load_kg: f64,
    },
    Envelope {
        tailstock: bool,
        diameter_mm: f64,
        length_mm: f64,
    },
    CentreHeight {
        radius_mm: f64,
        centre_height_mm: f64,
    },
    StaticTorque {
        torque_nm: f64,
        max_torque_nm: f64,
    },
}

#[derive(Debug, Error, PartialEq)]
pub enum WorkpieceError {
    #[error("no rotary axis at profile index {0}")]
    AxisIndex(usize),
    #[error("rotary axis {0} does not declare load limits")]
    MissingLoad(String),
    #[error("workpiece dimensions must be finite and positive; mass and offset must be finite and nonnegative")]
    InvalidWorkpiece,
}

impl RotaryLoad {
    fn valid(&self) -> bool {
        positive(self.max_torque_nm)
            && positive(self.max_load_kg)
            && self
                .centre_height_mm
                .is_none_or(|height| height.is_finite() && height >= 0.0)
            && self.envelopes.iter().all(|envelope| {
                positive(envelope.max_diameter_mm) && positive(envelope.max_length_mm)
            })
    }

    pub(crate) fn check_workpiece(
        &self,
        workpiece: &Workpiece,
    ) -> Result<Vec<WorkpieceViolation>, WorkpieceError> {
        let Workpiece {
            mass_kg,
            diameter_mm,
            length_mm,
            com_offset_mm,
            tailstock,
        } = *workpiece;
        if !positive(diameter_mm)
            || !positive(length_mm)
            || !mass_kg.is_finite()
            || mass_kg < 0.0
            || !com_offset_mm.is_finite()
            || com_offset_mm < 0.0
        {
            return Err(WorkpieceError::InvalidWorkpiece);
        }
        let mut violations = Vec::new();
        if mass_kg > self.max_load_kg {
            violations.push(WorkpieceViolation::Mass {
                mass_kg,
                max_load_kg: self.max_load_kg,
            });
        }
        if !self.envelopes.iter().any(|envelope| {
            envelope.tailstock == tailstock
                && diameter_mm <= envelope.max_diameter_mm
                && length_mm <= envelope.max_length_mm
        }) {
            violations.push(WorkpieceViolation::Envelope {
                tailstock,
                diameter_mm,
                length_mm,
            });
        }
        if let Some(centre_height_mm) = self.centre_height_mm {
            let radius_mm = diameter_mm * 0.5;
            if radius_mm > centre_height_mm {
                violations.push(WorkpieceViolation::CentreHeight {
                    radius_mm,
                    centre_height_mm,
                });
            }
        }
        let torque_nm = mass_kg * (com_offset_mm / 1000.0) * 9.80665;
        if torque_nm > self.max_torque_nm {
            violations.push(WorkpieceViolation::StaticTorque {
                torque_nm,
                max_torque_nm: self.max_torque_nm,
            });
        }
        Ok(violations)
    }
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineProfile {
    pub linear: [LinearAxis; 3],
    /// Within each side, enter the carrying axis before the carried axis.
    /// Head and table axes are independent chains.
    pub rotary: Vec<RotaryAxis>,
    pub spindle_nose_mm: Vec3,
    /// Unit vector pointing from the tool tip toward the spindle at home.
    pub tool_axis: Vec3,
    /// Warning cone half-angle in degrees, required only for two rotary axes.
    #[serde(default)]
    pub pole_cone_deg: Option<f64>,
}

#[derive(Debug, Error, PartialEq)]
pub enum ProfileError {
    #[error("expected at most two rotary axes")]
    RotaryCount,
    #[error("axis names must be nonempty and unique: {0:?}")]
    AxisName(String),
    #[error("axis {axis} requires a unit direction within 1e-6 (norm {norm})")]
    AxisDirection { axis: String, norm: f64 },
    #[error("axis {0} requires finite, increasing travel limits")]
    Travel(String),
    #[error("axis {0} requires a finite travel margin from zero to less than half the range")]
    TravelMargin(String),
    #[error("axis {0} requires finite, positive rates and accelerations when declared")]
    AxisMotion(String),
    #[error("rotary axis {0} has invalid load limits")]
    RotaryLoad(String),
    #[error("a pole cone strictly between 0 and 90 degrees is required for two rotary axes only")]
    PoleCone,
    #[error("linear axes must be linearly independent")]
    LinearBasis,
    #[error("rotary axes must not be parallel")]
    ParallelRotaries,
    #[error("rotary axis {0} exceeds the precision bound of {MAX_ROTARY_DEG} degrees")]
    RotaryTravelPrecision(String),
    #[error("axis {0} requires a finite pivot")]
    Pivot(String),
    #[error("the home spindle nose must be finite")]
    SpindleHome,
    #[error("the home tool axis requires a unit direction within 1e-6 (norm {norm})")]
    HomeToolAxis { norm: f64 },
}

impl MachineProfile {
    pub fn validate(&self) -> Result<(), ProfileError> {
        self.clone().into_validated().map(|_| ())
    }

    pub(crate) fn into_validated(mut self) -> Result<Self, ProfileError> {
        if self.rotary.len() > 2 {
            return Err(ProfileError::RotaryCount);
        }
        match (self.rotary.len(), self.pole_cone_deg) {
            (2, Some(cone)) if cone > 0.0 && cone < 90.0 => {}
            (0 | 1, None) => {}
            _ => return Err(ProfileError::PoleCone),
        }
        if !self.spindle_nose_mm.is_finite() {
            return Err(ProfileError::SpindleHome);
        }
        self.tool_axis = self
            .tool_axis
            .unit_from_input()
            .map_err(|norm| ProfileError::HomeToolAxis { norm })?;
        let mut names = HashSet::new();
        for (name, direction, travel, max_rate, max_accel) in self
            .linear
            .iter_mut()
            .map(|axis| {
                (
                    &axis.name,
                    &mut axis.direction,
                    axis.travel_mm,
                    axis.max_rate,
                    axis.max_accel,
                )
            })
            .chain(self.rotary.iter_mut().map(|axis| {
                (
                    &axis.name,
                    &mut axis.direction,
                    axis.travel_deg,
                    axis.max_rate,
                    axis.max_accel,
                )
            }))
        {
            if name.trim().is_empty() || !names.insert(name) {
                return Err(ProfileError::AxisName(name.clone()));
            }
            *direction =
                direction
                    .unit_from_input()
                    .map_err(|norm| ProfileError::AxisDirection {
                        axis: name.clone(),
                        norm,
                    })?;
            if !travel.valid() {
                return Err(ProfileError::Travel(name.clone()));
            }
            if !travel.valid_margin() {
                return Err(ProfileError::TravelMargin(name.clone()));
            }
            if !max_rate.is_none_or(positive) || !max_accel.is_none_or(positive) {
                return Err(ProfileError::AxisMotion(name.clone()));
            }
        }
        let [a, b, c] = self.linear.each_ref().map(|axis| axis.direction);
        if a.dot(b.cross(c)).abs() <= EPS {
            return Err(ProfileError::LinearBasis);
        }
        if let [first, second] = self.rotary.as_slice() {
            if first.direction.cross(second.direction).norm() <= EPS {
                return Err(ProfileError::ParallelRotaries);
            }
        }
        for axis in &self.rotary {
            if axis.kind == RotaryKind::Bounded
                && axis.travel_deg.min.abs().max(axis.travel_deg.max.abs()) > MAX_ROTARY_DEG
            {
                return Err(ProfileError::RotaryTravelPrecision(axis.name.clone()));
            }
            if !axis.pivot_mm.is_finite() {
                return Err(ProfileError::Pivot(axis.name.clone()));
            }
            if axis.load.as_ref().is_some_and(|load| !load.valid()) {
                return Err(ProfileError::RotaryLoad(axis.name.clone()));
            }
        }
        Ok(self)
    }

    pub(crate) fn layout(&self) -> Layout {
        match self.rotary.as_slice() {
            [] => Layout::ThreeAxis,
            [axis] => Layout::FourAxis(axis.side),
            [first, second] if first.side == Side::Table && second.side == Side::Table => {
                Layout::TableTable
            }
            [first, second] if first.side == Side::Head && second.side == Side::Head => {
                Layout::HeadHead
            }
            _ => Layout::HeadTable,
        }
    }
}
