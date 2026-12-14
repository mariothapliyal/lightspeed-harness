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

/// Decomposes a finite `f64` into `(is_negative, significand, shift)` such that
/// `|x| = significand * 2^(shift - 1074)` (or `(false, 0, 0)` when `x == 0.0`).
fn coord_parts(x: f64) -> (bool, u64, usize) {
    if x == 0.0 {
        return (false, 0, 0);
    }
    let bits = x.abs().to_bits();
    let exponent = (bits >> FRACTION_BITS) as usize;
    let implicit = u64::from(exponent != 0) << FRACTION_BITS;
    let significand = (bits & ((1 << FRACTION_BITS) - 1)) | implicit;
    (x < 0.0, significand, exponent.saturating_sub(1))
}

/// Precomputed exact representation of one axis's cell bounds.
enum AxisCoords {
    /// Every coordinate fits exactly in `i128` after shifting out `shift` low bits
    /// (i.e. values are in units of `2^(shift - 1074)`).
    Compact {
        shift: usize,
        lo: Vec<i128>,
        hi: Vec<i128>,
        widths: Vec<u128>,
    },
    /// Fallback for extreme dynamic ranges (> 2^70 span on a single axis).
    Wide,
}

impl AxisCoords {
    fn from_axis(axis: &[Interval]) -> Self {
        let mut min_shift = usize::MAX;
        let mut max_shift = 0usize;
        for cell in axis {
            for v in [cell.lo, cell.hi] {
                let (_, sig, shift) = coord_parts(v);
                if sig != 0 {
                    min_shift = min_shift.min(shift);
                    max_shift = max_shift.max(shift);
                }
            }
        }
        if min_shift == usize::MAX {
            min_shift = 0;
        }
        // `sig` has at most 53 bits; shifting by at most 70 keeps |value| < 2^123,
        // leaving safe headroom inside signed `i128` (and differences inside `u128`).
        if max_shift.saturating_sub(min_shift) <= 70 {
            let to_i128 = |v: f64| -> i128 {
                let (neg, sig, shift) = coord_parts(v);
                if sig == 0 {
                    return 0;
                }
                let scaled = i128::from(sig) << (shift - min_shift);
                if neg {
                    -scaled
                } else {
                    scaled
                }
            };
            let mut lo = Vec::with_capacity(axis.len());
            let mut hi = Vec::with_capacity(axis.len());
            let mut widths = Vec::with_capacity(axis.len());
            for cell in axis {
                let l = to_i128(cell.lo);
                let h = to_i128(cell.hi);
                lo.push(l);
                hi.push(h);
                widths.push((h - l) as u128);
            }
            Self::Compact {
                shift: min_shift,
                lo,
                hi,
                widths,
            }
        } else {
            Self::Wide
        }
    }

    fn shift(&self) -> usize {
        match self {
            Self::Compact { shift, .. } => *shift,
            Self::Wide => 0,
        }
    }
}

pub(super) fn refined_bounds(stock: &Stock) -> VolumeBounds {
    let [xs, ys, zs] = stock.axes.each_ref();
    let ax = AxisCoords::from_axis(xs);
    let ay = AxisCoords::from_axis(ys);
    let az = AxisCoords::from_axis(zs);
    let total_shift = ax.shift() + ay.shift() + az.shift();

    let (certain, possible) = match (&ax, &ay, &az) {
        (
            AxisCoords::Compact {
                lo: x_lo, hi: x_hi, ..
            },
            AxisCoords::Compact { widths: dy_all, .. },
            AxisCoords::Compact { widths: dz_all, .. },
        ) => refined_bounds_compact(stock, xs.len(), ys.len(), x_lo, x_hi, dy_all, dz_all),
        _ => refined_bounds_wide(stock, xs, ys, zs),
    };

    let (certain_lo, possible_hi) = if total_shift <= VOLUME_TO_BINARY64_SHIFT {
        let divisor = BigUint::from(1u8) << (VOLUME_TO_BINARY64_SHIFT - total_shift);
        (
            rounded(&certain, &divisor).lo,
            rounded(&possible, &divisor).hi,
        )
    } else {
        let up = total_shift - VOLUME_TO_BINARY64_SHIFT;
        let one = BigUint::from(1u8);
        (
            rounded(&(certain << up), &one).lo,
            rounded(&(possible << up), &one).hi,
        )
    };
    VolumeBounds {
        certain_mm3: certain_lo,
        possible_mm3: possible_hi,
    }
}

fn refined_bounds_compact(
    stock: &Stock,
    nx: usize,
    ny: usize,
    x_lo: &[i128],
    x_hi: &[i128],
    dy_all: &[u128],
    dz_all: &[u128],
) -> (BigUint, BigUint) {
    let mut certain = BigUint::ZERO;
    let mut possible = BigUint::ZERO;
    for (layer, &dz) in stock.cells.chunks_exact(nx * ny).zip(dz_all) {
        let mut certain_area: u128 = 0;
        let mut possible_area: u128 = 0;
        let mut area_overflow = false;
        let mut certain_area_big = BigUint::ZERO;
        let mut possible_area_big = BigUint::ZERO;
        for (row, &dy) in layer.chunks_exact(nx).zip(dy_all) {
            let mut certain_len: u128 = 0;
            let mut possible_len: u128 = 0;
            let mut len_overflow = false;
            let mut certain_len_big = BigUint::ZERO;
            let mut possible_len_big = BigUint::ZERO;
            let mut start = 0;
            for run in row.chunk_by(|a, b| a == b) {
                let end = start + run.len();
                let mat = run[0];
                if mat != Material::Empty {
                    let dx = (x_hi[end - 1] - x_lo[start]) as u128;
                    if !len_overflow {
                        let next_p = possible_len.checked_add(dx);
                        let next_c = if mat == Material::Certain {
                            certain_len.checked_add(dx)
                        } else {
                            Some(certain_len)
                        };
                        if let (Some(c), Some(p)) = (next_c, next_p) {
                            certain_len = c;
                            possible_len = p;
                        } else {
                            len_overflow = true;
                            certain_len_big = BigUint::from(certain_len);
                            possible_len_big = BigUint::from(possible_len);
                            if mat == Material::Certain {
                                certain_len_big += dx;
                            }
                            possible_len_big += dx;
                        }
                    } else {
                        if mat == Material::Certain {
                            certain_len_big += dx;
                        }
                        possible_len_big += dx;
                    }
                }
                start = end;
            }
            if !len_overflow && !area_overflow {
                let add_p = possible_len
                    .checked_mul(dy)
                    .and_then(|v| possible_area.checked_add(v));
                let add_c = certain_len
                    .checked_mul(dy)
                    .and_then(|v| certain_area.checked_add(v));
                if let (Some(c), Some(p)) = (add_c, add_p) {
                    certain_area = c;
                    possible_area = p;
                    continue;
                }
                area_overflow = true;
                certain_area_big = BigUint::from(certain_area);
                possible_area_big = BigUint::from(possible_area);
            }
            if !area_overflow {
                area_overflow = true;
                certain_area_big = BigUint::from(certain_area);
                possible_area_big = BigUint::from(possible_area);
            }
            if len_overflow {
                certain_area_big += certain_len_big * dy;
                possible_area_big += possible_len_big * dy;
            } else {
                certain_area_big += BigUint::from(certain_len) * dy;
                possible_area_big += BigUint::from(possible_len) * dy;
            }
        }
        if !area_overflow {
            if certain_area != 0 {
                certain += BigUint::from(certain_area) * dz;
            }
            if possible_area != 0 {
                possible += BigUint::from(possible_area) * dz;
            }
        } else {
            certain += &certain_area_big * dz;
            possible += &possible_area_big * dz;
        }
    }
    (certain, possible)
}

fn refined_bounds_wide(
    stock: &Stock,
    xs: &[Interval],
    ys: &[Interval],
    zs: &[Interval],
) -> (BigUint, BigUint) {
    let dy_all: Vec<BigUint> = ys.iter().map(|y| width(y.lo, y.hi)).collect();
    let dz_all: Vec<BigUint> = zs.iter().map(|z| width(z.lo, z.hi)).collect();
    let mut certain = BigUint::ZERO;
    let mut possible = BigUint::ZERO;
    for (layer, dz) in stock.cells.chunks_exact(xs.len() * ys.len()).zip(&dz_all) {
        let mut certain_area = BigUint::ZERO;
        let mut possible_area = BigUint::ZERO;
        for (row, dy) in layer.chunks_exact(xs.len()).zip(&dy_all) {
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
            if certain_length != BigUint::ZERO {
                certain_area += certain_length * dy;
            }
            if possible_length != BigUint::ZERO {
                possible_area += possible_length * dy;
            }
        }
        if certain_area != BigUint::ZERO {
            certain += certain_area * dz;
        }
        if possible_area != BigUint::ZERO {
            possible += possible_area * dz;
        }
    }
    (certain, possible)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock::TargetRefinement;
    use crate::Vec3;

    #[test]
    fn compact_refined_bounds_matches_wide_reference_bit_for_bit() {
        let (mut stock, _target) = Stock::box_with_refined_target(
            [Vec3(-12.3, -7.7, -2.5), Vec3(47.2, 31.9, 18.4)],
            [Vec3(-15.0, -10.0, -5.0), Vec3(50.0, 35.0, 20.0)],
            [12, 10, 8],
            [Vec3(-4.0, -2.0, 1.0), Vec3(24.0, 14.0, 9.0)],
            [Vec3(-5.0, -3.0, 0.0), Vec3(25.0, 15.0, 10.0)],
            TargetRefinement {
                band_mm: 2.0,
                max_cell_mm: 1.0,
            },
        )
        .unwrap();
        // Mix Empty, Possible, and Certain cells across layers.
        for (i, cell) in stock.cells.iter_mut().enumerate() {
            if i % 7 == 0 {
                *cell = Material::Empty;
            } else if i % 5 == 0 {
                *cell = Material::Possible;
            }
        }
        let fast = refined_bounds(&stock);
        let [xs, ys, zs] = stock.axes.each_ref();
        let (c_ref, p_ref) = refined_bounds_wide(&stock, xs, ys, zs);
        let divisor = BigUint::from(1u8) << VOLUME_TO_BINARY64_SHIFT;
        assert_eq!(
            fast.certain_mm3.to_bits(),
            rounded(&c_ref, &divisor).lo.to_bits()
        );
        assert_eq!(
            fast.possible_mm3.to_bits(),
            rounded(&p_ref, &divisor).hi.to_bits()
        );
    }
}
