use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::math::{Vec3, EPS};

const MAX_ROTARY_DEG: f64 = 1e6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Table,
    Head,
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
pub struct LinearAxis {
    pub name: String,
    pub direction: Vec3,
    pub travel_mm: Travel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RotaryAxis {
    pub name: String,
    pub side: Side,
    pub direction: Vec3,
    pub pivot_mm: Vec3,
    #[serde(default)]
    pub kind: RotaryKind,
    /// Bounded limits must not exceed ±1,000,000 degrees, to preserve angle precision.
    pub travel_deg: Travel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
        for (name, direction, travel) in self
            .linear
            .iter_mut()
            .map(|axis| (&axis.name, &mut axis.direction, axis.travel_mm))
            .chain(
                self.rotary
                    .iter_mut()
                    .map(|axis| (&axis.name, &mut axis.direction, axis.travel_deg)),
            )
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
