//! Conservative material bounds on a Cartesian grid in part coordinates.

mod interval;

use thiserror::Error;

use self::interval::{norm, Interval as I, Vector};
use crate::{ToolAssembly, ToolError, ToolPose, Vec3};

const MAX_CELLS: usize = 1 << 22;
const MAX_SWEEP_STEPS: u32 = 1024;

/// The lower material set is the union of the Certain cells; the upper
/// material set also includes Possible cells. Empty cells are outside both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Material {
    Empty,
    Possible,
    Certain,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeBounds {
    /// Lower bound on the remaining stock volume (Certain cells only).
    pub certain_mm3: f64,
    /// Inclusive upper bound on the remaining stock volume (Certain and Possible cells).
    pub possible_mm3: f64,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StockError {
    #[error("stock requires finite, increasing bounds and a representable cell volume")]
    Bounds,
    #[error("stock requires at least one cell per dimension and at most {MAX_CELLS} total")]
    Resolution,
    #[error(transparent)]
    Placement(#[from] ToolError),
    #[error("sweep requires 1 to {MAX_SWEEP_STEPS} subdivisions")]
    SweepSteps,
    #[error("opposed tool axes have no unique interpolation; supply an intermediate pose")]
    OpposedAxes,
}

#[derive(Debug, Clone)]
pub struct Stock {
    axes: [Vec<I>; 3],
    cells: Vec<Material>,
    cell_volume: I,
}

impl Stock {
    /// An initially solid rectangular blank, split into equal cells along each axis.
    pub fn new(min_mm: Vec3, max_mm: Vec3, divisions: [u32; 3]) -> Result<Self, StockError> {
        let min = components(min_mm);
        let max = components(max_mm);
        if (0..3).any(|i| !min[i].is_finite() || !max[i].is_finite() || min[i] >= max[i]) {
            return Err(StockError::Bounds);
        }
        let count = divisions
            .into_iter()
            .try_fold(1usize, |count, n| count.checked_mul(n as usize))
            .filter(|&count| (1..=MAX_CELLS).contains(&count))
            .ok_or(StockError::Resolution)?;
        let widths: Vector = std::array::from_fn(|i| I::point(max[i]) - I::point(min[i]));
        let mut sides: Vector =
            std::array::from_fn(|i| widths[i] / I::point(f64::from(divisions[i])));
        sides.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo).then_with(|| a.hi.total_cmp(&b.hi)));
        let [smallest, middle, largest] = sides;
        // Balance the extreme sides before multiplying by the middle side.
        let cell_volume = (smallest * largest) * middle;
        if cell_volume.lo <= 0.0 || !(cell_volume * I::point(count as f64)).hi.is_finite() {
            return Err(StockError::Bounds);
        }
        let axes = std::array::from_fn(|i| {
            let edge = |j| match j {
                0 => I::point(min[i]),
                j if j == divisions[i] => I::point(max[i]),
                _ => {
                    let fraction = I::point(f64::from(j)) / I::point(f64::from(divisions[i]));
                    (I::point(min[i]) + widths[i] * fraction).clamp(min[i], max[i])
                }
            };
            (0..divisions[i])
                .map(|j| I::new(edge(j).lo, edge(j + 1).hi))
                .collect()
        });
        Ok(Self {
            axes,
            cells: vec![Material::Certain; count],
            cell_volume,
        })
    }

    /// Occupancy by zero-based [x, y, z] cell index. Out-of-grid indices return None.
    pub fn material_at(&self, index: [usize; 3]) -> Option<Material> {
        let [nx, ny, nz] = self.axes.each_ref().map(Vec::len);
        let [x, y, z] = index;
        if x < nx && y < ny && z < nz {
            self.cells.get((z * ny + y) * nx + x).copied()
        } else {
            None
        }
    }

    pub fn volume_bounds(&self) -> VolumeBounds {
        let mut certain = 0;
        let mut possible = 0;
        for cell in &self.cells {
            certain += usize::from(*cell == Material::Certain);
            possible += usize::from(*cell != Material::Empty);
        }
        VolumeBounds {
            certain_mm3: (self.cell_volume * I::point(certain as f64)).lo,
            possible_mm3: (self.cell_volume * I::point(possible as f64)).hi,
        }
    }

    /// Subtract only the cutter, at a single pose. The input stock is unchanged.
    pub fn cut_at(&self, tool: &ToolAssembly, pose: ToolPose) -> Result<Self, StockError> {
        tool.place(pose.tip_mm, pose.axis)?;
        let mut next = self.clone();
        let cutter = Cutter::new(tool);
        let placement = Motion::new(pose, pose).at(I::point(0.0));
        next.subtract(&cutter, placement, placement, placement);
        Ok(next)
    }

    /// Subtract a modelled sweep: linear tip motion and normalized linear
    /// interpolation of the axis, not controller motion. Each subspan encloses
    /// all possible removals; its endpoints witness definite removals.
    ///
    /// Exactly antiparallel supplied axes make the interpolated vector zero
    /// somewhere along the sweep and require an intermediate pose. Near-opposed
    /// axes are accepted, but can produce wider uncertainty bounds.
    pub fn cut_sweep(
        &self,
        tool: &ToolAssembly,
        start: ToolPose,
        end: ToolPose,
        subdivisions: u32,
    ) -> Result<Self, StockError> {
        tool.place(start.tip_mm, start.axis)?;
        tool.place(end.tip_mm, end.axis)?;
        if !(1..=MAX_SWEEP_STEPS).contains(&subdivisions) {
            return Err(StockError::SweepSteps);
        }
        if antiparallel(start.axis, end.axis) {
            return Err(StockError::OpposedAxes);
        }
        let motion = Motion::new(start, end);
        let cutter = Cutter::new(tool);
        let mut next = self.clone();
        let mut start_t = I::point(0.0);
        let mut from = motion.at(start_t);
        for i in 1..=subdivisions {
            let end_t =
                (I::point(f64::from(i)) / I::point(f64::from(subdivisions))).clamp(0.0, 1.0);
            let to = motion.at(end_t);
            next.subtract(&cutter, motion.at(I::new(start_t.lo, end_t.hi)), from, to);
            start_t = end_t;
            from = to;
        }
        Ok(next)
    }

    fn subtract(&mut self, cutter: &Cutter, span: Placement, from: Placement, to: Placement) {
        let ranges: [(usize, usize); 3] = std::array::from_fn(|i| {
            let envelope = span.tip[i] + I::new(-cutter.reach, cutter.reach);
            (
                self.axes[i].partition_point(|cell| cell.hi < envelope.lo),
                self.axes[i].partition_point(|cell| cell.lo <= envelope.hi),
            )
        });
        let [(x0, x1), (y0, y1), (z0, z1)] = ranges;
        let [nx, ny, _] = self.axes.each_ref().map(Vec::len);
        for z in z0..z1 {
            for y in y0..y1 {
                for x in x0..x1 {
                    let state = &mut self.cells[(z * ny + y) * nx + x];
                    if *state == Material::Empty {
                        continue;
                    }
                    let cell = [self.axes[0][x], self.axes[1][y], self.axes[2][z]];
                    if cutter.covers(cell, from) || cutter.covers(cell, to) {
                        *state = Material::Empty;
                    } else if *state == Material::Certain && cutter.may_touch(cell, span) {
                        *state = Material::Possible;
                    }
                }
            }
        }
    }
}

fn components(v: Vec3) -> [f64; 3] {
    [v.0, v.1, v.2]
}

fn antiparallel(start: Vec3, end: Vec3) -> bool {
    let a = components(start);
    let b = components(end);
    (0..3).any(|i| a[i] != 0.0 && b[i] != 0.0 && a[i].is_sign_negative() != b[i].is_sign_negative())
        && [(0, 1), (1, 2), (2, 0)]
            .into_iter()
            .all(|(i, j)| exact_product(a[i], b[j]) == exact_product(a[j], b[i]))
}

// A canonical finite binary64 product without rounding the cross-product terms.
fn exact_product(a: f64, b: f64) -> (bool, i32, u128) {
    fn parts(x: f64) -> (bool, i32, u128) {
        let bits = x.to_bits();
        let exponent = ((bits >> 52) & 0x7ff) as i32;
        let implicit_bit = u64::from(exponent != 0) << 52;
        let significand = (bits & ((1 << 52) - 1)) | implicit_bit;
        let power = exponent.max(1) - 1075;
        (x.is_sign_negative(), power, u128::from(significand))
    }

    let (a_negative, a_power, a_significand) = parts(a);
    let (b_negative, b_power, b_significand) = parts(b);
    let significand = a_significand * b_significand;
    if significand == 0 {
        return (false, 0, 0);
    }
    let shift = significand.trailing_zeros();
    (
        a_negative != b_negative,
        a_power + b_power + shift as i32,
        significand >> shift,
    )
}

struct Motion {
    start: Placement,
    end: Placement,
}

impl Motion {
    fn new(start: ToolPose, end: ToolPose) -> Self {
        let raw = |pose: ToolPose| Placement {
            tip: components(pose.tip_mm).map(I::point),
            axis: components(pose.axis).map(I::point),
        };
        Self {
            start: raw(start),
            end: raw(end),
        }
    }

    fn at(&self, t: I) -> Placement {
        let lerp = |a: I, b: I| {
            if a.lo == b.lo || t.hi == 0.0 {
                a
            } else if t.lo == 1.0 {
                b
            } else {
                (a + (b - a) * t).clamp(a.lo.min(b.lo), a.hi.max(b.hi))
            }
        };
        let axis = std::array::from_fn(|i| lerp(self.start.axis[i], self.end.axis[i]));
        let length = norm(axis);
        Placement {
            tip: std::array::from_fn(|i| lerp(self.start.tip[i], self.end.tip[i])),
            axis: axis.map(|a| (a / length).clamp(-1.0, 1.0)),
        }
    }
}

#[derive(Clone, Copy)]
struct Placement {
    tip: Vector,
    axis: Vector,
}

impl Placement {
    fn cutter_coordinates(self, cell: Vector) -> (I, I) {
        let d: Vector = std::array::from_fn(|i| cell[i] - self.tip[i]);
        let [a, b, c] = self.axis;
        let z = d[0] * a + d[1] * b + d[2] * c;
        let r = norm([
            d[1] * c - d[2] * b,
            d[2] * a - d[0] * c,
            d[0] * b - d[1] * a,
        ]);
        (z, r)
    }
}

struct Frustum {
    z0: f64,
    z1: f64,
    r0: f64,
    r1: f64,
}

impl Frustum {
    fn radius_over(&self, z: I) -> I {
        if self.z0 == self.z1 {
            return I::point(self.r0.max(self.r1));
        }
        if self.r0 == self.r1 {
            return I::point(self.r0);
        }
        let t = ((z - I::point(self.z0)) / (I::point(self.z1) - I::point(self.z0))).clamp(0.0, 1.0);
        let r = I::point(self.r0) + t * (I::point(self.r1) - I::point(self.r0));
        r.clamp(self.r0.min(self.r1), self.r0.max(self.r1))
    }
}

struct Cutter {
    frusta: Vec<Frustum>,
    reach: f64,
}

impl Cutter {
    fn new(tool: &ToolAssembly) -> Self {
        let profile = &tool.segments()[0].profile;
        let frusta = profile
            .windows(2)
            .map(|p| Frustum {
                z0: p[0].z_mm,
                z1: p[1].z_mm,
                r0: p[0].radius_mm,
                r1: p[1].radius_mm,
            })
            .collect();
        let reach = profile
            .iter()
            .map(|p| (I::point(p.z_mm) + I::point(p.radius_mm)).hi)
            .fold(0.0, f64::max);
        Self { frusta, reach }
    }

    fn covers(&self, cell: Vector, at: Placement) -> bool {
        let (z, r) = at.cutter_coordinates(cell);
        self.frusta
            .iter()
            .any(|f| f.z0 < f.z1 && z.lo >= f.z0 && z.hi <= f.z1 && r.hi <= f.radius_over(z).lo)
    }

    fn may_touch(&self, cell: Vector, span: Placement) -> bool {
        let (z, r) = span.cutter_coordinates(cell);
        self.frusta
            .iter()
            .any(|f| z.hi >= f.z0 && z.lo <= f.z1 && r.lo <= f.radius_over(z.clamp(f.z0, f.z1)).hi)
    }
}
