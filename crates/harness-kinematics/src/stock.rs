//! Conservative material bounds on a Cartesian grid in part coordinates.

mod interval;
mod kinematic;

use thiserror::Error;

use self::interval::{norm, Interval as I, Vector};
use self::kinematic::JointMotion;
use crate::{JointPose, Machine, SolveError, ToolAssembly, ToolError, ToolPose, Vec3};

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

/// The axial interval from a round bar's reference point, and its radius.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CylinderExtent {
    pub min_axial_mm: f64,
    pub max_axial_mm: f64,
    pub radius_mm: f64,
}

impl CylinderExtent {
    fn is_valid(self) -> bool {
        self.min_axial_mm.is_finite()
            && self.max_axial_mm.is_finite()
            && self.min_axial_mm < self.max_axial_mm
            && self.radius_mm.is_finite()
            && self.radius_mm > 0.0
    }

    fn contains(self, other: Self) -> bool {
        self.min_axial_mm <= other.min_axial_mm
            && self.max_axial_mm >= other.max_axial_mm
            && self.radius_mm >= other.radius_mm
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StockError {
    #[error("stock requires finite, increasing bounds and a representable cell volume")]
    Bounds,
    #[error("the certain blank must be nonempty, finite and inside the possible blank")]
    Envelope,
    #[error("round stock requires a finite origin and a unit axis")]
    CylinderAxis,
    #[error("stock requires at least one cell per dimension and at most {MAX_CELLS} total")]
    Resolution,
    #[error(transparent)]
    Placement(#[from] ToolError),
    #[error("sweep requires 1 to {MAX_SWEEP_STEPS} subdivisions")]
    SweepSteps,
    #[error(transparent)]
    Kinematics(#[from] SolveError),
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

    /// Bound a rectangular blank by two boxes, each declared as [min, max].
    /// The inner box is guaranteed material; the actual blank must fit within
    /// the outer box, including dimensional and setup-position uncertainty.
    pub fn box_with_bounds(
        inner: [Vec3; 2],
        outer: [Vec3; 2],
        divisions: [u32; 3],
    ) -> Result<Self, StockError> {
        let [min, max] = inner.map(components);
        let [outer_min, outer_max] = outer.map(components);
        if !(0..3).all(|i| outer_min[i] <= min[i] && min[i] < max[i] && max[i] <= outer_max[i]) {
            return Err(StockError::Envelope);
        }
        let mut stock = Self::new(outer[0], outer[1], divisions)?;
        if inner != outer {
            stock.classify_blank(|cell| {
                if (0..3).all(|i| min[i] <= cell[i].lo && cell[i].hi <= max[i]) {
                    Material::Certain
                } else {
                    Material::Possible
                }
            });
        }
        Ok(stock)
    }

    /// Bound a round blank by coaxial inner and outer cylinders. The caller
    /// must include size and setup-position uncertainty in the two extents.
    pub fn round_bar(
        origin_mm: Vec3,
        axis: Vec3,
        inner: CylinderExtent,
        outer: CylinderExtent,
        divisions: [u32; 3],
    ) -> Result<Self, StockError> {
        if !origin_mm.is_finite() || !axis.is_unit() {
            return Err(StockError::CylinderAxis);
        }
        if !inner.is_valid() || !outer.is_valid() || !outer.contains(inner) {
            return Err(StockError::Envelope);
        }
        let placement = Placement {
            tip: vector(origin_mm),
            axis: normalize(vector(axis)),
        };
        let envelope: Vector = std::array::from_fn(|i| {
            let axial = I::new(outer.min_axial_mm, outer.max_axial_mm) * placement.axis[i];
            let radial = I::point(outer.radius_mm)
                * norm([
                    placement.axis[(i + 1) % 3],
                    placement.axis[(i + 2) % 3],
                    I::point(0.0),
                ]);
            placement.tip[i] + axial + I::new(-radial.hi, radial.hi)
        });
        let [x, y, z] = envelope;
        let mut stock = Self::new(Vec3(x.lo, y.lo, z.lo), Vec3(x.hi, y.hi, z.hi), divisions)?;
        stock.classify_blank(|cell| {
            let (z, r) = placement.cutter_coordinates(cell);
            if z.hi < outer.min_axial_mm || z.lo > outer.max_axial_mm || r.lo > outer.radius_mm {
                Material::Empty
            } else if z.lo >= inner.min_axial_mm
                && z.hi <= inner.max_axial_mm
                && r.hi <= inner.radius_mm
            {
                Material::Certain
            } else {
                Material::Possible
            }
        });
        Ok(stock)
    }

    fn classify_blank(&mut self, classify: impl Fn(Vector) -> Material) {
        let [nx, ny, _] = self.axes.each_ref().map(Vec::len);
        for (i, cell) in self.cells.iter_mut().enumerate() {
            *cell = classify([
                self.axes[0][i % nx],
                self.axes[1][(i / nx) % ny],
                self.axes[2][i / (nx * ny)],
            ]);
        }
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
        let placement = Placement {
            tip: vector(pose.tip_mm),
            axis: normalize(vector(pose.axis)),
        };
        next.subtract(&cutter, placement, placement, placement);
        Ok(next)
    }

    /// Subtract a sweep with linear interpolation of all machine joints,
    /// including unwrapped rotary angles. Enclose the declared forward
    /// kinematics over each subspan and use its endpoint poses to witness
    /// definite removals.
    ///
    /// This does not model tool-centre-point compensation or verify travel.
    pub fn cut_sweep(
        &self,
        machine: &Machine,
        tool: &ToolAssembly,
        start: &JointPose,
        end: &JointPose,
        subdivisions: u32,
    ) -> Result<Self, StockError> {
        if !(1..=MAX_SWEEP_STEPS).contains(&subdivisions) {
            return Err(StockError::SweepSteps);
        }
        machine.forward(start, tool)?;
        machine.forward(end, tool)?;
        let motion = JointMotion {
            machine,
            tool,
            start,
            end,
        };
        let cutter = Cutter::new(tool);
        let mut next = self.clone();
        let mut start_t = I::point(0.0);
        let mut from = motion.at(start_t);
        for i in 1..=subdivisions {
            let end_t = if i == subdivisions {
                I::point(1.0)
            } else {
                (I::point(f64::from(i)) / I::point(f64::from(subdivisions))).clamp(0.0, 1.0)
            };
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

fn vector(v: Vec3) -> Vector {
    components(v).map(I::point)
}

fn normalize(axis: Vector) -> Vector {
    let length = norm(axis);
    axis.map(|a| (a / length).clamp(-1.0, 1.0))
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
    inward: I,
    outward: I,
}

impl Cutter {
    fn new(tool: &ToolAssembly) -> Self {
        let profile = &tool.segments()[0].profile;
        let [inward, outward] = tool.cutter_radial_tolerance_mm().map(I::point);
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
            .map(|p| (I::point(p.z_mm) + I::point(p.radius_mm) + outward).hi)
            .fold(0.0, f64::max);
        Self {
            frusta,
            reach,
            inward,
            outward,
        }
    }

    fn covers(&self, cell: Vector, at: Placement) -> bool {
        let (z, r) = at.cutter_coordinates(cell);
        self.frusta.iter().any(|f| {
            f.z0 < f.z1
                && z.lo >= f.z0
                && z.hi <= f.z1
                && r.hi <= (f.radius_over(z) - self.inward).lo.max(0.0)
        })
    }

    fn may_touch(&self, cell: Vector, span: Placement) -> bool {
        let (z, r) = span.cutter_coordinates(cell);
        self.frusta.iter().any(|f| {
            z.hi >= f.z0
                && z.lo <= f.z1
                && r.lo <= (f.radius_over(z.clamp(f.z0, f.z1)) + self.outward).hi
        })
    }
}
