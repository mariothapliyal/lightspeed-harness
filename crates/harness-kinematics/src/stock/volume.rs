use num_bigint::BigUint;

use super::interval::Interval;
use super::{Material, Stock, VolumeBounds};

const FRACTION_BITS: usize = 52;
// Coordinates are in units of 2^-1074; volumes in units of 2^-3222.
const VOLUME_TO_BINARY64_SHIFT: usize = 2 * 1074;

#[derive(Debug, Clone)]
pub(super) struct GridVolume {
    numerator: BigUint,
    cell_divisor: BigUint,
}

impl GridVolume {
    pub(super) fn new(min: [f64; 3], max: [f64; 3], cells: usize) -> Option<Self> {
        let numerator = min
            .into_iter()
            .zip(max)
            .map(|(lo, hi)| width(lo, hi))
            .product();
        let cell_divisor = BigUint::from(cells) << VOLUME_TO_BINARY64_SHIFT;
        if numerator < cell_divisor || numerator > units(f64::MAX) << VOLUME_TO_BINARY64_SHIFT {
            return None;
        }
        Some(Self {
            numerator,
            cell_divisor,
        })
    }

    pub(super) fn bounds(&self, cells: usize) -> Interval {
        if cells == 0 {
            return Interval::point(0.0);
        }
        let numerator = &self.numerator * cells;
        rounded(&numerator, &self.cell_divisor)
    }
}

pub(super) fn refined_bounds(stock: &Stock) -> VolumeBounds {
    let [xs, ys, zs] = stock.axes.each_ref();
    let mut certain = BigUint::ZERO;
    let mut possible = BigUint::ZERO;
    for (layer, z) in stock.cells.chunks_exact(xs.len() * ys.len()).zip(zs) {
        let mut certain_area = BigUint::ZERO;
        let mut possible_area = BigUint::ZERO;
        for (row, y) in layer.chunks_exact(xs.len()).zip(ys) {
            let mut certain_length = BigUint::ZERO;
            let mut possible_length = BigUint::ZERO;
            let mut start = 0;
            for run in row.chunk_by(|a, b| a == b) {
                let end = start + run.len();
                if run[0] != Material::Empty {
                    let dx = width(xs[start].lo, xs[end - 1].hi);
                    if run[0] == Material::Certain {
                        certain_length += &dx;
                    }
                    possible_length += dx;
                }
                start = end;
            }
            let dy = width(y.lo, y.hi);
            certain_area += certain_length * &dy;
            possible_area += possible_length * dy;
        }
        let dz = width(z.lo, z.hi);
        certain += certain_area * &dz;
        possible += possible_area * dz;
    }
    let divisor = BigUint::from(1u8) << VOLUME_TO_BINARY64_SHIFT;
    VolumeBounds {
        certain_mm3: rounded(&certain, &divisor).lo,
        possible_mm3: rounded(&possible, &divisor).hi,
    }
}

fn rounded(numerator: &BigUint, divisor: &BigUint) -> Interval {
    let whole_units = numerator / divisor;
    let shift = (whole_units.bits() as usize).saturating_sub(FRACTION_BITS + 1);
    let significand = (&whole_units >> shift)
        .iter_u64_digits()
        .next()
        .unwrap_or(0);
    let lo = f64::from_bits(((shift as u64) << FRACTION_BITS) + significand);
    let exact = (BigUint::from(significand) << shift) * divisor == *numerator;
    Interval::new(lo, if exact { lo } else { lo.next_up() })
}

pub(super) fn units(x: f64) -> BigUint {
    let bits = x.abs().to_bits();
    let exponent = (bits >> FRACTION_BITS) as usize;
    let implicit = u64::from(exponent != 0) << FRACTION_BITS;
    let significand = (bits & ((1 << FRACTION_BITS) - 1)) | implicit;
    BigUint::from(significand) << exponent.saturating_sub(1)
}

pub(super) fn width(lo: f64, hi: f64) -> BigUint {
    if lo >= 0.0 {
        units(hi) - units(lo)
    } else if hi <= 0.0 {
        units(lo) - units(hi)
    } else {
        units(lo) + units(hi)
    }
}
