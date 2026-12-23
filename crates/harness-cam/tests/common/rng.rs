//! A small random number generator with a fixed start, so a random test makes
//! the same jobs on every run.
#![allow(dead_code)]

/// Marsaglia's xorshift, 64 bits.
pub struct Rng(pub u64);

impl Rng {
    /// From 0 up to, not including, 1.
    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }

    /// One of `count` choices, by its place.
    pub fn pick(&mut self, count: usize) -> usize {
        ((self.unit() * count as f64) as usize).min(count - 1)
    }

    /// Two numbers in order, at least `least` apart.
    pub fn span(&mut self, low: f64, high: f64, least: f64) -> [f64; 2] {
        loop {
            let (a, b) = (self.range(low, high), self.range(low, high));
            if (a - b).abs() >= least {
                return [a.min(b), a.max(b)];
            }
        }
    }
}
