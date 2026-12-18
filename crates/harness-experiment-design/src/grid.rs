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
            Level::Text(text) => LevelKey::Text(text.trim()),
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

/// Limbs of the whole-number arithmetic in [`interpolate`]: enough for the
/// largest double (2^1024) times a step count, in units of 2^-1074.
const LIMBS: usize = 34;
type Wide = [u64; LIMBS];

/// The sign of `x` and the magnitude of `x * weight` in units of 2^-1074, the
/// smallest double. Every finite double is a whole number of those units.
fn weighted(x: f64, weight: u64) -> (bool, Wide) {
    let bits = x.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as usize;
    let fraction = bits & ((1 << 52) - 1);
    let (mantissa, shift) = if exponent == 0 {
        (fraction, 0)
    } else {
        (fraction | (1 << 52), exponent - 1)
    };
    let product = u128::from(mantissa) * u128::from(weight);
    let (limb, offset) = (shift / 64, shift % 64);
    let mut wide = [0u64; LIMBS];
    for (k, part) in [product as u64, (product >> 64) as u64]
        .into_iter()
        .enumerate()
    {
        if let Some(slot) = wide.get_mut(limb + k) {
            *slot |= part << offset;
        }
        if offset > 0 {
            if let Some(slot) = wide.get_mut(limb + k + 1) {
                *slot |= part >> (64 - offset);
            }
        }
    }
    (bits >> 63 == 1, wide)
}

fn add(a: &Wide, b: &Wide) -> Wide {
    let mut out = [0u64; LIMBS];
    let mut carry = false;
    for ((slot, x), y) in out.iter_mut().zip(a).zip(b) {
        let (sum, first_carry) = x.overflowing_add(*y);
        let (sum, second_carry) = sum.overflowing_add(u64::from(carry));
        *slot = sum;
        carry = first_carry || second_carry;
    }
    out
}

/// `a - b`, for `a >= b`.
fn subtract(a: &Wide, b: &Wide) -> Wide {
    let mut out = [0u64; LIMBS];
    let mut borrow = false;
    for ((slot, x), y) in out.iter_mut().zip(a).zip(b) {
        let (difference, first_borrow) = x.overflowing_sub(*y);
        let (difference, second_borrow) = difference.overflowing_sub(u64::from(borrow));
        *slot = difference;
        borrow = first_borrow || second_borrow;
    }
    out
}

/// Exact IEEE-754 decoding of a finite double: `(negative, mantissa, exponent)`
/// where `value = (-1)^negative * mantissa * 2^exponent` and `exponent >= -1074`.
fn decode_f64(x: f64) -> (bool, u64, i32) {
    let bits = x.to_bits();
    let neg = (bits >> 63) == 1;
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    if exp == 0 {
        (neg, frac, -1074)
    } else {
        (neg, frac | (1u64 << 52), exp - 1075)
    }
}

/// Fast exact `u128` path for `(first * far + last * near) / steps` when both
/// endpoints fit in a shared 128-bit exponent frame and the result is a normal
/// finite `f64`. Returns `None` to delegate edge cases to [`interpolate_wide`].
fn try_interpolate_compact(first: f64, last: f64, far: u64, near: u64, steps: u64) -> Option<f64> {
    if far == 0 {
        return Some(last + 0.0);
    }
    if near == 0 {
        return Some(first + 0.0);
    }
    let (s1, m1, e1) = decode_f64(first);
    let (s2, m2, e2) = decode_f64(last);
    let e_base = match (m1, m2) {
        (0, 0) => return Some(0.0),
        (0, _) => e2,
        (_, 0) => e1,
        _ => e1.min(e2),
    };
    let sh1 = if m1 == 0 {
        0
    } else {
        u32::try_from(e1 - e_base).ok()?
    };
    let sh2 = if m2 == 0 {
        0
    } else {
        u32::try_from(e2 - e_base).ok()?
    };
    if sh1 > 60 || sh2 > 60 {
        return None;
    }
    let t1 = (u128::from(m1) << sh1).checked_mul(u128::from(far))?;
    let t2 = (u128::from(m2) << sh2).checked_mul(u128::from(near))?;
    let (neg, num) = if s1 == s2 {
        (s1, t1.checked_add(t2)?)
    } else if t1 >= t2 {
        (s1, t1 - t2)
    } else {
        (s2, t2 - t1)
    };
    if num == 0 {
        return Some(0.0);
    }
    // Shift left as far as u128 allows while keeping exponent >= -1074.
    let lz = num.leading_zeros() as i32;
    let shift = lz.min(e_base + 1074).max(0) as u32;
    let num_shifted = num << shift;
    let e = e_base - shift as i32;
    let steps_u128 = u128::from(steps);
    let q = num_shifted / steps_u128;
    let r = num_shifted % steps_u128;
    let q_bits = 128 - q.leading_zeros() as i32;
    if q_bits < 53 {
        return None;
    }
    let dropped = (q_bits - 53) as u32;
    let kept = (q >> dropped) as u64;
    let biased_exp = e + dropped as i32 + 1075;
    if !(1..=2046).contains(&biased_exp) {
        return None;
    }
    let round_up = if dropped == 0 {
        let twice = r * 2;
        twice > steps_u128 || (twice == steps_u128 && (kept & 1) == 1)
    } else {
        let half = 1u128 << (dropped - 1);
        let mask = (1u128 << dropped) - 1;
        let low = q & mask;
        low > half || (low == half && (r != 0 || (kept & 1) == 1))
    };
    let magnitude = (((biased_exp as u64) - 1) << 52) + kept + u64::from(round_up);
    if (magnitude >> 52) >= 2047 {
        return None;
    }
    Some(f64::from_bits(magnitude | (u64::from(neg) << 63)))
}

/// `(first * far + last * near) / (far + near)`, correctly rounded: the double
/// nearest the exact answer, ties to even.
///
/// The arithmetic is done in whole numbers, so nothing overflows, underflows
/// or cancels on the way. Both ends come back unchanged, a level that is
/// exactly representable comes out exact, the levels never step backwards,
/// and a zero level is `+0.0`.
fn interpolate(first: f64, last: f64, far: u64, near: u64) -> f64 {
    let steps = far + near;
    if steps == 0 {
        return first + 0.0;
    }
    if let Some(exact) = try_interpolate_compact(first, last, far, near, steps) {
        return exact;
    }
    interpolate_wide(first, last, far, near, steps)
}

fn interpolate_wide(first: f64, last: f64, far: u64, near: u64, steps: u64) -> f64 {
    let (first_negative, a) = weighted(first, far);
    let (last_negative, b) = weighted(last, near);
    // Most significant limb first.
    let a_is_larger = a.iter().rev().cmp(b.iter().rev()).is_ge();
    let (negative, numerator) = if first_negative == last_negative {
        (first_negative, add(&a, &b))
    } else if a_is_larger {
        (first_negative, subtract(&a, &b))
    } else {
        (last_negative, subtract(&b, &a))
    };

    let mut quotient = numerator;
    let mut remainder: u128 = 0;
    for limb in quotient.iter_mut().rev() {
        let part = (remainder << 64) | u128::from(*limb);
        *limb = (part / u128::from(steps)) as u64;
        remainder = part % u128::from(steps);
    }

    let bit = |i: usize| {
        quotient
            .get(i / 64)
            .is_some_and(|limb| (limb >> (i % 64)) & 1 == 1)
    };
    let length = quotient
        .iter()
        .rposition(|limb| *limb != 0)
        .map_or(0, |top| {
            top * 64 + 64 - quotient[top].leading_zeros() as usize
        });
    // The top 53 bits are the mantissa and the number of bits dropped is the
    // exponent, so adding one to the bit pattern rounds up, carrying into the
    // exponent when the mantissa is full.
    let dropped = length.saturating_sub(53);
    let kept = (0..53).fold(0u64, |acc, i| acc | (u64::from(bit(dropped + i)) << i));
    let round_up = if dropped == 0 {
        let twice = remainder * 2;
        twice > u128::from(steps) || (twice == u128::from(steps) && kept & 1 == 1)
    } else {
        let below_half = remainder != 0 || (0..dropped - 1).any(bit);
        bit(dropped - 1) && (below_half || kept & 1 == 1)
    };
    let magnitude = ((dropped as u64) << 52) + kept + u64::from(round_up);
    if magnitude == 0 {
        0.0
    } else {
        f64::from_bits(magnitude | (u64::from(negative) << 63))
    }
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
            .map(|i| interpolate(first, last, (count - 1 - i) as u64, i as u64))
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
                .any(|seen| seen.name.trim() == factor.name.trim())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_interpolate_matches_wide_reference_bit_for_bit() {
        let pairs: &[(f64, f64)] = &[
            (0.0, 1.0),
            (1.0, 0.0),
            (-10.0, 10.0),
            (0.1, 0.3),
            (-std::f64::consts::PI, std::f64::consts::E),
            (1e-6, 1e6),
            (1.0, 1.0 + 1e-12),
            (-1e100, 1e100),
        ];
        for &(first, last) in pairs {
            for steps in [1u64, 2, 3, 7, 10, 97, 999] {
                for near in [0u64, 1, steps / 2, steps - 1, steps] {
                    let far = steps - near;
                    let fast = interpolate(first, last, far, near);
                    let wide = interpolate_wide(first, last, far, near, steps);
                    assert_eq!(
                        fast.to_bits(),
                        wide.to_bits(),
                        "mismatch for ({first}, {last}, {far}, {near}): fast={fast} wide={wide}"
                    );
                }
            }
        }
    }
}
