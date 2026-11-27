use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::plan::{DesignError, HARD_ARM_LIMIT};

/// One value a factor can take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Level {
    Number(f64),
    Text(String),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum LevelKey<'a> {
    Number(u64),
    Text(&'a str),
}

impl Level {
    fn key(&self) -> LevelKey<'_> {
        match self {
            // Adding 0.0 turns -0.0 into 0.0, so both count as one level.
            Level::Number(value) => LevelKey::Number((value + 0.0).to_bits()),
            Level::Text(text) => LevelKey::Text(text),
        }
    }
}

impl From<f64> for Level {
    fn from(value: f64) -> Self {
        Level::Number(value)
    }
}

impl From<&str> for Level {
    fn from(value: &str) -> Self {
        Level::Text(value.to_string())
    }
}

impl From<String> for Level {
    fn from(value: String) -> Self {
        Level::Text(value)
    }
}

/// `(first * far + last * near) / (far + near)` for whole, non-negative `far`
/// and `near` of at most [`HARD_ARM_LIMIT`], rounded once at the end.
///
/// The sum is carried in two doubles (value and rounding error), so a level
/// that is exactly representable comes out exact: both ends, a zero crossing,
/// and levels one bit apart.
fn interpolate(first: f64, last: f64, far: f64, near: f64) -> f64 {
    // Ends near the top of the range are scaled down by a power of two, which
    // is exact, so that multiplying by a step count cannot overflow.
    const SHRINK: f64 = 1.0 / 16384.0;
    let scale = if first.abs().max(last.abs()) > 1e300 {
        SHRINK
    } else {
        1.0
    };
    let (first, last) = (first * scale, last * scale);

    let (a, b) = (first * far, last * near);
    let (a_err, b_err) = (first.mul_add(far, -a), last.mul_add(near, -b));
    let sum = a + b;
    let b_part = sum - a;
    let sum_err = (a - (sum - b_part)) + (b - b_part);
    let low = sum_err + a_err + b_err;
    let high = sum + low;
    let low = low - (high - sum);

    let steps = far + near;
    let quotient = high / steps;
    let remainder = (-quotient).mul_add(steps, high) + low;
    (quotient + remainder / steps) / scale + 0.0
}

/// A named parameter and the levels to try. The first level is the baseline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Factor {
    pub name: String,
    pub levels: Vec<Level>,
}

impl Factor {
    pub fn new<L: Into<Level>>(
        name: impl Into<String>,
        levels: impl IntoIterator<Item = L>,
    ) -> Self {
        Factor {
            name: name.into(),
            levels: levels.into_iter().map(Into::into).collect(),
        }
    }

    /// `count` evenly spaced numeric levels from `first` to `last` inclusive.
    /// `first` is the baseline, so pass a larger `first` to step downwards.
    ///
    /// Refused unless the ends are finite and different, `count` is between 2
    /// and [`HARD_ARM_LIMIT`], and the ends are far enough apart to hold
    /// `count` distinct values.
    pub fn linspace(
        name: impl Into<String>,
        first: f64,
        last: f64,
        count: usize,
    ) -> Result<Self, DesignError> {
        let name = name.into();
        let valid = (2..=HARD_ARM_LIMIT).contains(&count)
            && first.is_finite()
            && last.is_finite()
            && first != last;
        if !valid {
            return Err(DesignError::InvalidRange { factor: name });
        }
        let values: Vec<f64> = (0..count)
            .map(|i| interpolate(first, last, (count - 1 - i) as f64, i as f64))
            .collect();
        let rising = first < last;
        let ordered = values
            .windows(2)
            .all(|pair| pair[0].is_finite() && (pair[0] < pair[1]) == rising && pair[0] != pair[1]);
        if !ordered {
            return Err(DesignError::InvalidRange { factor: name });
        }
        Ok(Factor {
            name,
            levels: values.into_iter().map(Level::Number).collect(),
        })
    }

    pub(crate) fn validate(&self) -> Result<(), DesignError> {
        if self.name.trim().is_empty() {
            return Err(DesignError::EmptyFactorName);
        }
        if self.levels.is_empty() {
            return Err(DesignError::NoLevels {
                factor: self.name.clone(),
            });
        }
        let mut seen = BTreeSet::new();
        for (index, level) in self.levels.iter().enumerate() {
            let bad = match level {
                Level::Number(value) => !value.is_finite(),
                Level::Text(text) => text.trim().is_empty(),
            };
            if bad {
                return Err(DesignError::InvalidLevel {
                    factor: self.name.clone(),
                    index,
                });
            }
            if !seen.insert(level.key()) {
                return Err(DesignError::DuplicateLevel {
                    factor: self.name.clone(),
                    index,
                });
            }
        }
        Ok(())
    }
}

/// The factors of one experiment, in the order the caller lists them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub factors: Vec<Factor>,
}

impl Grid {
    pub fn new(factors: impl IntoIterator<Item = Factor>) -> Self {
        Grid {
            factors: factors.into_iter().collect(),
        }
    }

    pub(crate) fn validate(&self) -> Result<(), DesignError> {
        if self.factors.is_empty() {
            return Err(DesignError::NoFactors);
        }
        for (index, factor) in self.factors.iter().enumerate() {
            factor.validate()?;
            if self.factors[..index]
                .iter()
                .any(|seen| seen.name == factor.name)
            {
                return Err(DesignError::DuplicateFactor {
                    factor: factor.name.clone(),
                });
            }
        }
        Ok(())
    }

    /// Number of arms in the full factorial, or `None` if it does not fit in a `u64`.
    pub fn combinations(&self) -> Option<u64> {
        self.factors.iter().try_fold(1u64, |total, factor| {
            total.checked_mul(u64::try_from(factor.levels.len()).ok()?)
        })
    }
}
