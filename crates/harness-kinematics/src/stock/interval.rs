use std::ops::{Add, Div, Mul, Sub};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Interval {
    pub(super) lo: f64,
    pub(super) hi: f64,
}

pub(super) type Vector = [Interval; 3];

impl Interval {
    const WHOLE: Self = Self::new(f64::NEG_INFINITY, f64::INFINITY);
    const ZERO: Self = Self::point(0.0);
    const ONE: Self = Self::point(1.0);

    pub(super) const fn new(lo: f64, hi: f64) -> Self {
        Self { lo, hi }
    }

    pub(super) const fn point(x: f64) -> Self {
        Self::new(x, x)
    }

    pub(super) fn sum_points(a: f64, b: f64) -> Self {
        let (a, b) = if a.abs() >= b.abs() { (a, b) } else { (b, a) };
        let sum = a + b;
        if !sum.is_finite() {
            return Self::outward(sum, sum);
        }
        // FastTwoSum gives the exact residual when |a| >= |b|.
        let residual = b - (sum - a);
        if residual < 0.0 {
            Self::new(sum.next_down(), sum)
        } else if residual > 0.0 {
            Self::new(sum, sum.next_up())
        } else {
            Self::point(sum)
        }
    }

    /// The smallest interval that holds both.
    pub(super) fn hull(self, other: Self) -> Self {
        Self::new(self.lo.min(other.lo), self.hi.max(other.hi))
    }

    pub(super) fn clamp(self, lo: f64, hi: f64) -> Self {
        Self::new(self.lo.max(lo).min(hi), self.hi.max(lo).min(hi))
    }

    fn outward(lo: f64, hi: f64) -> Self {
        if lo.is_nan() || hi.is_nan() {
            Self::WHOLE
        } else {
            Self::new(lo.next_down(), hi.next_up())
        }
    }

    pub(super) fn square(self) -> Self {
        if self == Self::ZERO {
            return Self::ZERO;
        }
        if self == Self::ONE || self == Self::point(-1.0) {
            return Self::ONE;
        }
        let min = self.lo.max(0.0).max(-self.hi);
        let max = self.lo.abs().max(self.hi.abs());
        Self::outward(min * min, max * max).clamp(0.0, f64::INFINITY)
    }
}

impl Add for Interval {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        if self == Self::ZERO {
            rhs
        } else if rhs == Self::ZERO {
            self
        } else {
            Self::outward(self.lo + rhs.lo, self.hi + rhs.hi)
        }
    }
}

impl Sub for Interval {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        self + Self::new(-rhs.hi, -rhs.lo)
    }
}

impl Mul for Interval {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        if !self.lo.is_finite()
            || !self.hi.is_finite()
            || !rhs.lo.is_finite()
            || !rhs.hi.is_finite()
        {
            return Self::WHOLE;
        }
        if self == Self::ZERO || rhs == Self::ZERO {
            return Self::ZERO;
        }
        if self == Self::ONE {
            return rhs;
        }
        if rhs == Self::ONE {
            return self;
        }
        let products = [
            self.lo * rhs.lo,
            self.lo * rhs.hi,
            self.hi * rhs.lo,
            self.hi * rhs.hi,
        ];
        if products.iter().any(|p| p.is_nan()) {
            return Self::WHOLE;
        }
        Self::outward(
            products.into_iter().fold(f64::INFINITY, f64::min),
            products.into_iter().fold(f64::NEG_INFINITY, f64::max),
        )
    }
}

impl Div for Interval {
    type Output = Self;

    #[allow(clippy::suspicious_arithmetic_impl)]
    fn div(self, rhs: Self) -> Self {
        if rhs.lo <= 0.0 {
            Self::WHOLE
        } else if rhs == Self::ONE {
            self
        } else {
            self * Self::outward(1.0 / rhs.hi, 1.0 / rhs.lo).clamp(0.0, f64::INFINITY)
        }
    }
}

pub(super) fn norm([a, b, c]: Vector) -> Interval {
    let squared = a.square() + b.square() + c.square();
    if squared == Interval::ZERO {
        return Interval::ZERO;
    }
    if squared == Interval::ONE {
        return Interval::ONE;
    }
    Interval::outward(squared.lo.max(0.0).sqrt(), squared.hi.max(0.0).sqrt())
        .clamp(0.0, f64::INFINITY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_times_whole_remains_whole() {
        assert_eq!(Interval::ZERO * Interval::WHOLE, Interval::WHOLE);
        assert_eq!(Interval::WHOLE * Interval::ZERO, Interval::WHOLE);
        assert_eq!(
            Interval::ZERO * Interval::new(0.0, f64::INFINITY),
            Interval::WHOLE
        );
        assert_eq!(Interval::ZERO * Interval::point(5.0), Interval::ZERO);
    }
}
