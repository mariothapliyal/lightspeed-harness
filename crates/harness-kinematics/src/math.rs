use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul, Sub};

pub(crate) const EPS: f64 = 1e-12;
pub(crate) const UNIT_INPUT_TOLERANCE: f64 = 1e-6;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Vec3(pub f64, pub f64, pub f64);

impl Vec3 {
    pub fn dot(self, rhs: Self) -> f64 {
        self.0 * rhs.0 + self.1 * rhs.1 + self.2 * rhs.2
    }

    pub fn cross(self, rhs: Self) -> Self {
        Self(
            self.1 * rhs.2 - self.2 * rhs.1,
            self.2 * rhs.0 - self.0 * rhs.2,
            self.0 * rhs.1 - self.1 * rhs.0,
        )
    }

    pub fn norm(self) -> f64 {
        self.0.hypot(self.1).hypot(self.2)
    }

    pub(crate) fn is_finite(self) -> bool {
        self.0.is_finite() && self.1.is_finite() && self.2.is_finite()
    }

    pub(crate) fn unit_from_input(self) -> Result<Self, f64> {
        let norm = self.norm();
        if (norm - 1.0).abs() <= UNIT_INPUT_TOLERANCE {
            Ok(self * norm.recip())
        } else {
            Err(norm)
        }
    }

    pub(crate) fn angle_deg(self, other: Self) -> f64 {
        self.cross(other).norm().atan2(self.dot(other)).to_degrees()
    }

    pub(crate) fn rotate(self, axis: Self, degrees: f64) -> Self {
        let (sin, cos) = (degrees % 360.0).to_radians().sin_cos();
        self * cos + axis.cross(self) * sin + axis * (axis.dot(self) * (1.0 - cos))
    }
}

impl Add for Vec3 {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1, self.2 + rhs.2)
    }
}

impl Sub for Vec3 {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0, self.1 - rhs.1, self.2 - rhs.2)
    }
}

impl Mul<f64> for Vec3 {
    type Output = Self;

    fn mul(self, rhs: f64) -> Self {
        Self(self.0 * rhs, self.1 * rhs, self.2 * rhs)
    }
}
