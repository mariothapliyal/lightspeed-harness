//! Conservative material bounds on a Cartesian grid in part coordinates.

mod interval;
mod kinematic;
mod refinement;
pub mod verify;
mod volume;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use self::interval::{norm, Interval as I, Vector};
use self::kinematic::JointMotion;
use self::volume::GridVolume;
use crate::math::EPS;
use crate::{
    JointPose, Machine, MachineProfile, SolveError, ToolAssembly, ToolError, ToolPose, Vec3,
    WorkOffset,
};
pub use refinement::TargetRefinement;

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

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct VolumeBounds {
    /// Lower bound on the remaining stock volume (Certain cells only).
    pub certain_mm3: f64,
    /// Inclusive upper bound on the remaining stock volume (Certain and Possible cells).
    pub possible_mm3: f64,
}

/// The axial interval from a round bar's reference point, and its radius.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

    fn aligned_caps(self, origin: f64, direction: f64) -> [I; 2] {
        let [lo, hi] = if direction > 0.0 {
            [self.min_axial_mm, self.max_axial_mm]
        } else {
            [-self.max_axial_mm, -self.min_axial_mm]
        };
        [I::sum_points(origin, lo), I::sum_points(origin, hi)]
    }
}

#[derive(Debug, Error, PartialEq)]
pub enum StockError {
    #[error("stock requires finite, increasing bounds and a representable cell volume")]
    Bounds,
    #[error("the certain blank must be nonempty, finite and inside the possible blank")]
    Envelope,
    #[error("round stock requires a finite origin and a unit axis")]
    CylinderAxis,
    #[error("stock requires at least one cell per dimension and at most {MAX_CELLS} total")]
    Resolution,
    #[error("target refinement requires finite, positive band and cell sizes")]
    Refinement,
    #[error(transparent)]
    Placement(#[from] ToolError),
    #[error("sweep requires 1 to {MAX_SWEEP_STEPS} subdivisions")]
    SweepSteps,
    #[error(transparent)]
    Kinematics(#[from] SolveError),
}

use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_GRID_ID: AtomicU64 = AtomicU64::new(1);

pub(super) fn next_grid_id() -> u64 {
    NEXT_GRID_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub struct Stock {
    axes: [Vec<I>; 3],
    cells: Vec<Material>,
    uniform_volume: Option<GridVolume>,
    outer_envelope: [Vec3; 2],
    last_verified_cut: Option<Box<VerifiedCutEnd>>,
    /// Identifies this one instance, never a copy: every constructor and every
    /// clone takes a fresh id. In-place changes only remove material (a session
    /// move, or its rollback to the state before that move), so a verification
    /// session may reuse "clear of this stock" for the same id. A clone can be
    /// cut differently from (or keep material removed from) its source, so it
    /// must never share the id.
    pub(super) grid_id: u64,
}

impl Clone for Stock {
    fn clone(&self) -> Self {
        Self {
            axes: self.axes.clone(),
            cells: self.cells.clone(),
            uniform_volume: self.uniform_volume.clone(),
            outer_envelope: self.outer_envelope,
            last_verified_cut: self.last_verified_cut.clone(),
            grid_id: next_grid_id(),
        }
    }
}

#[derive(Debug, Clone)]
struct VerifiedCutEnd {
    profile: MachineProfile,
    tool: ToolAssembly,
    work_offset: WorkOffset,
    joints: JointPose,
}

impl Stock {
    /// An initially solid rectangular blank, split into equal cells along each
    /// axis. The cell and total volumes must be within the positive finite
    /// binary64 range.
    pub fn new(min_mm: Vec3, max_mm: Vec3, divisions: [u32; 3]) -> Result<Self, StockError> {
        let min = components(min_mm);
        let max = components(max_mm);
        let (count, volume) = validate_uniform_grid(min_mm, max_mm, divisions)?;
        let axes = std::array::from_fn(|i| {
            let edge = |j| match j {
                0 => I::point(min[i]),
                j if j == divisions[i] => I::point(max[i]),
                _ => {
                    let fraction = I::point(f64::from(j)) / I::point(f64::from(divisions[i]));
                    let a = I::point(min[i]);
                    let b = I::point(max[i]);
                    if min[i] < 0.0 && max[i] > 0.0 {
                        (a * (I::point(1.0) - fraction) + b * fraction).clamp(min[i], max[i])
                    } else {
                        (a + (b - a) * fraction).clamp(min[i], max[i])
                    }
                }
            };
            (0..divisions[i])
                .map(|j| I::new(edge(j).lo, edge(j + 1).hi))
                .collect()
        });
        Ok(Self {
            axes,
            cells: vec![Material::Certain; count],
            uniform_volume: Some(volume),
            outer_envelope: [min_mm, max_mm],
            last_verified_cut: None,
            grid_id: next_grid_id(),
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
        if !box_contains(outer, inner) {
            return Err(StockError::Envelope);
        }
        let mut stock = Self::new(outer[0], outer[1], divisions)?;
        stock.classify_box_blank(inner, outer);
        Ok(stock)
    }

    fn classify_box_blank(&mut self, inner: [Vec3; 2], outer: [Vec3; 2]) {
        if inner != outer {
            let [min, max] = inner.map(components);
            self.classify_blank(|cell| {
                if (0..3).all(|i| min[i] <= cell[i].lo && cell[i].hi <= max[i]) {
                    Material::Certain
                } else {
                    Material::Possible
                }
            });
        }
    }

    /// Validates a bounded rectangular blank and target bounds without
    /// allocating the cell grid.
    pub fn validate_box_with_bounds(
        inner: [Vec3; 2],
        outer: [Vec3; 2],
        divisions: [u32; 3],
        target_inner: [Vec3; 2],
        target_outer: [Vec3; 2],
    ) -> Result<(), StockError> {
        if !box_contains(outer, inner) {
            return Err(StockError::Envelope);
        }
        let _ = validate_uniform_grid(outer[0], outer[1], divisions)?;
        if !box_contains(outer, target_outer) || !box_contains(target_outer, target_inner) {
            return Err(StockError::Envelope);
        }
        Ok(())
    }

    /// Validates that a box fits on this stock's grid without allocating a copy.
    pub fn validate_box_on_grid(
        &self,
        inner: [Vec3; 2],
        outer: [Vec3; 2],
    ) -> Result<(), StockError> {
        let [min, max] = inner.map(components);
        let [outer_min, outer_max] = outer.map(components);
        if !(0..3).all(|i| {
            self.axes[i].first().is_some_and(|c| c.lo <= outer_min[i])
                && self.axes[i].last().is_some_and(|c| outer_max[i] <= c.hi)
                && outer_min[i] <= min[i]
                && min[i] < max[i]
                && max[i] <= outer_max[i]
        }) {
            return Err(StockError::Envelope);
        }
        Ok(())
    }

    /// Declare an independent rectangular material region on this stock's grid,
    /// for example a protected target. The grid must enclose the outer box.
    pub fn box_on_grid(&self, inner: [Vec3; 2], outer: [Vec3; 2]) -> Result<Self, StockError> {
        self.validate_box_on_grid(inner, outer)?;
        let [min, max] = inner.map(components);
        let [outer_min, outer_max] = outer.map(components);
        let exact_edges = self.uniform_volume.is_none();
        let mut target = self.clone();
        target.outer_envelope = outer;
        target.last_verified_cut = None;
        target.classify_blank(|cell| {
            if (0..3).any(|i| {
                if exact_edges {
                    cell[i].hi <= outer_min[i] || cell[i].lo >= outer_max[i]
                } else {
                    cell[i].hi < outer_min[i] || cell[i].lo > outer_max[i]
                }
            }) {
                Material::Empty
            } else if (0..3).all(|i| min[i] <= cell[i].lo && cell[i].hi <= max[i]) {
                Material::Certain
            } else {
                Material::Possible
            }
        });
        Ok(target)
    }

    /// Returns the oriented axis-aligned bounding box `[min_mm, max_mm]` enclosing
    /// a round bar with the given origin, unit axis, and outer cylinder extent.
    pub fn round_bar_envelope(
        origin_mm: Vec3,
        axis: Vec3,
        outer: CylinderExtent,
    ) -> Result<[Vec3; 2], StockError> {
        if !origin_mm.is_finite() || !axis.is_finite() || (axis.norm() - 1.0).abs() > EPS {
            return Err(StockError::CylinderAxis);
        }
        if !outer.is_valid() {
            return Err(StockError::Envelope);
        }
        let axis_components = components(axis);
        let aligned = (0..3)
            .find(|&i| axis_components[(i + 1) % 3] == 0.0 && axis_components[(i + 2) % 3] == 0.0)
            .map(|i| {
                let origin = components(origin_mm)[i];
                let direction = axis_components[i];
                (i, outer.aligned_caps(origin, direction))
            });
        let placement = Placement {
            tip: vector(origin_mm),
            axis: normalize(vector(axis)),
        };
        let envelope: Vector = std::array::from_fn(|i| {
            if let Some((j, [lo, hi])) = aligned {
                if i == j {
                    return I::new(lo.lo, hi.hi);
                }
            }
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
        Ok([Vec3(x.lo, y.lo, z.lo), Vec3(x.hi, y.hi, z.hi)])
    }

    /// Validates a round bar blank and target bounds without allocating the cell grid.
    pub fn validate_round_bar(
        origin_mm: Vec3,
        axis: Vec3,
        inner: CylinderExtent,
        outer: CylinderExtent,
        divisions: [u32; 3],
        target_inner: [Vec3; 2],
        target_outer: [Vec3; 2],
    ) -> Result<(), StockError> {
        if !origin_mm.is_finite() || !axis.is_finite() || (axis.norm() - 1.0).abs() > EPS {
            return Err(StockError::CylinderAxis);
        }
        if !inner.is_valid() || !outer.is_valid() || !outer.contains(inner) {
            return Err(StockError::Envelope);
        }
        let env = Self::round_bar_envelope(origin_mm, axis, outer)?;
        let _ = validate_uniform_grid(env[0], env[1], divisions)?;
        if !box_contains(env, target_outer) || !box_contains(target_outer, target_inner) {
            return Err(StockError::Envelope);
        }
        Ok(())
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
        if !origin_mm.is_finite() || !axis.is_finite() || (axis.norm() - 1.0).abs() > EPS {
            return Err(StockError::CylinderAxis);
        }
        if !inner.is_valid() || !outer.is_valid() || !outer.contains(inner) {
            return Err(StockError::Envelope);
        }
        let axis_components = components(axis);
        let aligned = (0..3)
            .find(|&i| axis_components[(i + 1) % 3] == 0.0 && axis_components[(i + 2) % 3] == 0.0)
            .map(|i| {
                let origin = components(origin_mm)[i];
                let direction = axis_components[i];
                (
                    i,
                    inner.aligned_caps(origin, direction),
                    outer.aligned_caps(origin, direction),
                )
            });
        let placement = Placement {
            tip: vector(origin_mm),
            axis: normalize(vector(axis)),
        };
        let [env_min, env_max] = Self::round_bar_envelope(origin_mm, axis, outer)?;
        let mut stock = Self::new(env_min, env_max, divisions)?;
        stock.classify_blank(|cell| {
            let (z, r) = placement.cutter_coordinates(cell);
            let (outside_caps, inside_caps) =
                if let Some((i, [inner_lo, inner_hi], [outer_lo, outer_hi])) = aligned {
                    let axial = cell[i];
                    (
                        axial.hi < outer_lo.lo || axial.lo > outer_hi.hi,
                        axial.lo >= inner_lo.hi && axial.hi <= inner_hi.lo,
                    )
                } else {
                    (
                        z.hi < outer.min_axial_mm || z.lo > outer.max_axial_mm,
                        z.lo >= inner.min_axial_mm && z.hi <= inner.max_axial_mm,
                    )
                };
            if outside_caps || r.lo > outer.radius_mm {
                Material::Empty
            } else if inside_caps && r.hi <= inner.radius_mm {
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
        let Some(volume) = &self.uniform_volume else {
            return volume::refined_bounds(self);
        };
        let mut certain = 0;
        let mut possible = 0;
        for cell in &self.cells {
            certain += usize::from(*cell == Material::Certain);
            possible += usize::from(*cell != Material::Empty);
        }
        VolumeBounds {
            certain_mm3: volume.bounds(certain).lo,
            possible_mm3: volume.bounds(possible).hi,
        }
    }

    /// Subtract only the cutter at an exact, caller-supplied tool control-point
    /// pose in the part frame. The input stock is unchanged.
    ///
    /// For a solver-derived pose, use [`Self::cut_at_joints`] instead.
    /// [`Machine::forward`] returns a rounded pose without its error bounds.
    pub fn cut_at(&self, tool: &ToolAssembly, pose: ToolPose) -> Result<Self, StockError> {
        tool.place(pose.tip_mm, pose.axis)?;
        let mut next = self.clone();
        let cutter = Cutter::new(tool);
        let placement = Placement::from_control_point(vector(pose.tip_mm), vector(pose.axis), tool);
        next.subtract(&cutter, placement, placement, placement, None, None);
        Ok(next)
    }

    /// Subtract only the cutter at one machine joint pose, in the work offset's
    /// part frame. Uses the same outward-rounded kinematics as [`Self::cut_sweep`]
    /// to enclose the physical tip and tool axis. The input stock is unchanged.
    pub fn cut_at_joints(
        &self,
        machine: &Machine,
        tool: &ToolAssembly,
        work_offset: &WorkOffset,
        joints: &JointPose,
    ) -> Result<Self, StockError> {
        self.cut_sweep(machine, tool, work_offset, joints, joints, 1)
    }

    /// Subtract a sweep with linear interpolation of all machine joints,
    /// including unwrapped rotary angles. Enclose the declared forward
    /// kinematics over each subspan and use its endpoint poses to witness
    /// definite removals. The work offset locates the stock's part frame.
    ///
    /// This does not model tool-centre-point compensation or verify travel.
    /// Every removal comes from an endpoint pose, also on a straight line where
    /// the verifier removes the whole slot: recorded stock trials compare
    /// sweeps of one subdivision count, so they keep to one rule.
    pub fn cut_sweep(
        &self,
        machine: &Machine,
        tool: &ToolAssembly,
        work_offset: &WorkOffset,
        start: &JointPose,
        end: &JointPose,
        subdivisions: u32,
    ) -> Result<Self, StockError> {
        if !(1..=MAX_SWEEP_STEPS).contains(&subdivisions) {
            return Err(StockError::SweepSteps);
        }
        machine.forward(start, tool, work_offset)?;
        machine.forward(end, tool, work_offset)?;
        let frame = work_offset.frame().map_err(SolveError::from)?;
        let motion = JointMotion {
            machine,
            tool,
            frame: &frame,
            start,
            end,
        };
        let cutter = Cutter::new(tool);
        let mut next = self.clone();
        if motion.is_stationary() {
            let at = motion.at(I::point(0.0));
            next.subtract(&cutter, at, at, at, None, None);
            return Ok(next);
        }
        let mut from = motion.at(I::point(0.0));
        for [span, _, to] in spans(subdivisions) {
            let to = motion.at(to);
            next.subtract(&cutter, motion.at(span), from, to, None, None);
            from = to;
        }
        Ok(next)
    }

    /// Subtracts one subspan of a cut: `span` encloses it, `from` and `to` are
    /// its ends. A cell is removed when the cutter covers it at either end.
    ///
    /// `straight_from` is where the cut started, given only when the tip has
    /// moved in a straight line with a fixed tool axis since then. For a tool
    /// along Z, a cell inside the slot cut so far is then removed as well.
    fn subtract(
        &mut self,
        cutter: &Cutter,
        span: Placement,
        from: Placement,
        to: Placement,
        straight_from: Option<Placement>,
        mut undo: Option<&mut Vec<(usize, Material)>>,
    ) {
        let Some(bounds) = cutter.bounds_in_grid(span) else {
            return;
        };
        let [(x0, x1), (y0, y1), (z0, z1)] = self.cell_ranges(bounds);
        if x0 >= x1 || y0 >= y1 || z0 >= z1 {
            return;
        }
        let [nx, ny, _] = self.axes.each_ref().map(Vec::len);

        // Ultra-fast Z-aligned 3-axis path: axial Z depends only on cell[2],
        // and radial r^2 = dx^2 + dy^2 splits into separable X and Y arrays.
        if let Some(sign) = span.z_axis_sign() {
            let x_count = x1 - x0;
            let mut dx_span_sq = Vec::with_capacity(x_count);
            let mut dx_from_sq = Vec::with_capacity(x_count);
            let mut dx_to_sq = Vec::with_capacity(x_count);
            for &cx in &self.axes[0][x0..x1] {
                dx_span_sq.push((cx - span.tip[0]).square());
                dx_from_sq.push((cx - from.tip[0]).square());
                dx_to_sq.push((cx - to.tip[0]).square());
            }
            let z_coord = |cz: I, tip_z: I| {
                if sign > 0.0 {
                    cz - tip_z
                } else {
                    tip_z - cz
                }
            };
            let slot = straight_from.map(|start| Slot {
                from: start.tip,
                to: to.tip,
            });
            // How far each column of cells reaches from the slot's line, the same
            // at every layer, worked out when first asked for.
            let mut slot_reach_sq = vec![None; slot.as_ref().map_or(0, |_| x_count * (y1 - y0))];
            for z in z0..z1 {
                let cz = self.axes[2][z];
                let z_span = z_coord(cz, span.tip[2]);
                let Some(max_r_sq_hi) = cutter.max_touch_r_sq_for_z(z_span) else {
                    continue;
                };
                // The least radius the cutter has at this layer anywhere along
                // the slot, so the layer's slot is at least that wide throughout.
                let slot = slot.as_ref().and_then(|slot| {
                    let tip_z = slot.from[2].hull(slot.to[2]);
                    Some((slot, cutter.cover_r_sq_for_z(z_coord(cz, tip_z))?))
                });
                let z_from = z_coord(cz, from.tip[2]);
                let z_to = z_coord(cz, to.tip[2]);
                let from_cover_r_sq = cutter.cover_r_sq_for_z(z_from);
                let to_cover_r_sq = cutter.cover_r_sq_for_z(z_to);
                let z_base = z * ny;
                for y in y0..y1 {
                    let cy = self.axes[1][y];
                    let dy_span_sq = (cy - span.tip[1]).square();
                    if dy_span_sq.lo > max_r_sq_hi {
                        continue;
                    }
                    let dy_from_sq = from_cover_r_sq.map(|_| (cy - from.tip[1]).square());
                    let dy_to_sq = to_cover_r_sq.map(|_| (cy - to.tip[1]).square());
                    let row_base = (z_base + y) * nx;
                    for ix in 0..x_count {
                        let idx = row_base + x0 + ix;
                        let prev = self.cells[idx];
                        if prev == Material::Empty {
                            continue;
                        }
                        if (dx_span_sq[ix] + dy_span_sq).lo > max_r_sq_hi {
                            continue;
                        }
                        let covered = from_cover_r_sq
                            .zip(dy_from_sq)
                            .is_some_and(|(r_sq_lo, dy)| (dx_from_sq[ix] + dy).hi <= r_sq_lo)
                            || to_cover_r_sq
                                .zip(dy_to_sq)
                                .is_some_and(|(r_sq_lo, dy)| (dx_to_sq[ix] + dy).hi <= r_sq_lo)
                            || slot.is_some_and(|(slot, r_sq_lo)| {
                                let column = (y - y0) * x_count + ix;
                                let reach = slot_reach_sq[column].get_or_insert_with(|| {
                                    slot.farthest_sq([self.axes[0][x0 + ix], cy])
                                });
                                *reach <= r_sq_lo
                            });
                        if covered {
                            if let Some(log) = undo.as_deref_mut() {
                                log.push((idx, prev));
                            }
                            self.cells[idx] = Material::Empty;
                        } else if prev == Material::Certain {
                            if let Some(log) = undo.as_deref_mut() {
                                log.push((idx, prev));
                            }
                            self.cells[idx] = Material::Possible;
                        }
                    }
                }
            }
            return;
        }

        // General 5-axis path: test may_touch(span) FIRST before endpoint covers.
        for z in z0..z1 {
            let cz = self.axes[2][z];
            let z_base = z * ny;
            for y in y0..y1 {
                let cy = self.axes[1][y];
                let row_base = (z_base + y) * nx;
                for x in x0..x1 {
                    let idx = row_base + x;
                    let prev = self.cells[idx];
                    if prev == Material::Empty {
                        continue;
                    }
                    let cell = [self.axes[0][x], cy, cz];
                    if !cutter.may_touch(cell, span) {
                        continue;
                    }
                    if cutter.covers(cell, from) || cutter.covers(cell, to) {
                        if let Some(log) = undo.as_deref_mut() {
                            log.push((idx, prev));
                        }
                        self.cells[idx] = Material::Empty;
                    } else if prev == Material::Certain {
                        if let Some(log) = undo.as_deref_mut() {
                            log.push((idx, prev));
                        }
                        self.cells[idx] = Material::Possible;
                    }
                }
            }
        }
    }

    pub(super) fn rollback(&mut self, undo: &[(usize, Material)]) {
        for &(idx, prev) in undo.iter().rev() {
            if let Some(slot) = self.cells.get_mut(idx) {
                *slot = prev;
            }
        }
    }

    fn cell_ranges(&self, bounds: Vector) -> [(usize, usize); 3] {
        std::array::from_fn(|i| {
            let envelope = bounds[i];
            (
                self.axes[i].partition_point(|cell| cell.hi < envelope.lo),
                self.axes[i].partition_point(|cell| cell.lo <= envelope.hi),
            )
        })
    }
}

fn validate_uniform_grid(
    min_mm: Vec3,
    max_mm: Vec3,
    divisions: [u32; 3],
) -> Result<(usize, GridVolume), StockError> {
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
    let volume = GridVolume::new(min, max, count).ok_or(StockError::Bounds)?;
    Ok((count, volume))
}

fn spans(subdivisions: u32) -> impl Iterator<Item = [I; 3]> {
    let mut from = I::point(0.0);
    (1..=subdivisions).map(move |i| {
        let to = if i == subdivisions {
            I::point(1.0)
        } else {
            (I::point(f64::from(i)) / I::point(f64::from(subdivisions))).clamp(0.0, 1.0)
        };
        let span = I::new(from.lo, to.hi);
        let result = [span, from, to];
        from = to;
        result
    })
}

fn components(v: Vec3) -> [f64; 3] {
    [v.0, v.1, v.2]
}

fn box_contains(outer: [Vec3; 2], inner: [Vec3; 2]) -> bool {
    let [min, max] = inner.map(components);
    let [outer_min, outer_max] = outer.map(components);
    (0..3).all(|i| outer_min[i] <= min[i] && min[i] < max[i] && max[i] <= outer_max[i])
}

fn vector(v: Vec3) -> Vector {
    components(v).map(I::point)
}

fn normalize(axis: Vector) -> Vector {
    let length = norm(axis);
    axis.map(|a| (a / length).clamp(-1.0, 1.0))
}

/// Sound axis-aligned bounding box in part coordinates enclosing a body of
/// revolution spanning `z_range` along `span.axis` with outer radius `max_radius_hi`.
fn axial_bounds_in_grid(z_range: [f64; 2], max_radius_hi: f64, span: Placement) -> Vector {
    let z_span = I::new(z_range[0], z_range[1]);
    std::array::from_fn(|i| {
        let axial = span.axis[i] * z_span;
        let perp_hi = (I::point(1.0) - span.axis[i].square()).clamp(0.0, 1.0).hi;
        let perp = if perp_hi == 0.0 {
            0.0
        } else {
            perp_hi.sqrt().next_up()
        };
        let radial = (I::point(perp) * I::point(max_radius_hi)).hi;
        span.tip[i] + axial + I::new(-radial, radial)
    })
}

#[derive(Clone, Copy)]
struct Placement {
    tip: Vector,
    axis: Vector,
}

impl Placement {
    fn from_control_point(control_point: Vector, axis: Vector, tool: &ToolAssembly) -> Self {
        let axis = normalize(axis);
        let offset = I::point(tool.control_point_offset_mm());
        let tip = std::array::from_fn(|i| control_point[i] - axis[i] * offset);
        Self { tip, axis }
    }

    /// Returns `Some(1.0)` when the tool axis is exactly `+Z`, `Some(-1.0)` when
    /// `-Z`, and `None` otherwise.
    fn z_axis_sign(self) -> Option<f64> {
        let zero = I::point(0.0);
        if self.axis[0] == zero && self.axis[1] == zero {
            if self.axis[2] == I::point(1.0) {
                return Some(1.0);
            }
            if self.axis[2] == I::point(-1.0) {
                return Some(-1.0);
            }
        }
        None
    }

    fn axial_z(self, cell: Vector) -> I {
        let [a, b, c] = self.axis;
        (cell[0] - self.tip[0]) * a + (cell[1] - self.tip[1]) * b + (cell[2] - self.tip[2]) * c
    }

    fn cutter_z_and_r_sq(self, cell: Vector) -> (I, I) {
        let d: Vector = std::array::from_fn(|i| cell[i] - self.tip[i]);
        let [a, b, c] = self.axis;
        let z = d[0] * a + d[1] * b + d[2] * c;
        let cx = d[1] * c - d[2] * b;
        let cy = d[2] * a - d[0] * c;
        let cz = d[0] * b - d[1] * a;
        let r_sq = cx.square() + cy.square() + cz.square();
        (z, r_sq)
    }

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

/// The straight line the tip of a tool along Z has followed, between the
/// enclosures of its two ends.
struct Slot {
    from: Vector,
    to: Vector,
}

impl Slot {
    /// An upper bound on the squared distance from the line to the farthest
    /// point of the rectangle `cell`. A disc swept along the line covers the
    /// whole rectangle when its squared radius is at least this: the swept disc
    /// is convex, so it holds the rectangle when it holds the four corners.
    /// Each corner is measured from a point that is on the line whatever the
    /// ends are within their enclosures, so a rounded choice of that point can
    /// only miss a cover, never invent one.
    fn farthest_sq(&self, cell: [I; 2]) -> f64 {
        let start = [self.from[0].lo, self.from[1].lo];
        let along = [self.to[0].lo - start[0], self.to[1].lo - start[1]];
        let length_sq = along[0] * along[0] + along[1] * along[1];
        let corners = [cell[0].lo, cell[0].hi]
            .into_iter()
            .flat_map(|x| [[x, cell[1].lo], [x, cell[1].hi]]);
        corners
            .map(|corner| {
                let t = ((corner[0] - start[0]) * along[0] + (corner[1] - start[1]) * along[1])
                    / length_sq;
                let t = I::point(if t.is_finite() {
                    t.clamp(0.0, 1.0)
                } else {
                    0.0
                });
                let distance = |i: usize| {
                    let nearest = self.from[i] + (self.to[i] - self.from[i]) * t;
                    (I::point(corner[i]) - nearest).square()
                };
                (distance(0) + distance(1)).hi
            })
            .fold(0.0, f64::max)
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
    cutting_length: f64,
    z_range: Option<[f64; 2]>,
    max_radius_hi: f64,
    inward: I,
    outward: I,
}

impl Cutter {
    fn new(tool: &ToolAssembly) -> Self {
        let profile = &tool.segments()[0].profile;
        let [inward, outward] = tool.cutter_radial_tolerance_mm().map(I::point);
        let cutting_length = tool.cutting_length_mm();
        let frusta: Vec<Frustum> = profile
            .windows(2)
            .map(|p| Frustum {
                z0: p[0].z_mm,
                z1: p[1].z_mm,
                r0: p[0].radius_mm,
                r1: p[1].radius_mm,
            })
            .collect();
        let mut z_lo = f64::INFINITY;
        let mut z_hi = f64::NEG_INFINITY;
        let mut max_radius_hi = 0.0_f64;
        for f in &frusta {
            let end = f.z1.min(cutting_length);
            if f.z0 <= end {
                z_lo = z_lo.min(f.z0);
                z_hi = z_hi.max(end);
                let r_hi = (f.radius_over(I::new(f.z0, end)) + outward).hi;
                max_radius_hi = max_radius_hi.max(r_hi);
            }
        }
        let z_range = (z_lo <= z_hi).then_some([z_lo, z_hi]);
        Self {
            frusta,
            cutting_length,
            z_range,
            max_radius_hi,
            inward,
            outward,
        }
    }

    fn bounds_in_grid(&self, span: Placement) -> Option<Vector> {
        let z_range = self.z_range?;
        Some(axial_bounds_in_grid(z_range, self.max_radius_hi, span))
    }

    /// Maximum squared outer radius over frusta overlapping `z`, or `None` if no
    /// cutting frustum overlaps `z`.
    fn max_touch_r_sq_for_z(&self, z: I) -> Option<f64> {
        let [z_lo, z_hi] = self.z_range?;
        if z.hi < z_lo || z.lo > z_hi {
            return None;
        }
        let mut best: Option<f64> = None;
        for f in &self.frusta {
            let end = f.z1.min(self.cutting_length);
            if f.z0 <= end && z.hi >= f.z0 && z.lo <= end {
                let r_hi = (f.radius_over(z.clamp(f.z0, end)) + self.outward)
                    .hi
                    .max(0.0);
                let r_sq_hi = I::point(r_hi).square().hi;
                best = Some(best.map_or(r_sq_hi, |cur| cur.max(r_sq_hi)));
            }
        }
        best
    }

    /// Squared inner radius that covers the entire axial interval `z`, or `None`
    /// if `z` is not fully covered axially by contiguous cutting frusta.
    fn cover_r_sq_for_z(&self, z: I) -> Option<f64> {
        let [min_z, max_z] = self.z_range?;
        if z.lo < min_z || z.hi > max_z || z.lo > z.hi {
            return None;
        }
        let mut covered_to = z.lo;
        let mut matched_any = false;
        let mut min_r_sq_lo = f64::INFINITY;
        for f in &self.frusta {
            let f_hi = f.z1.min(self.cutting_length);
            if f.z0 >= f_hi || f_hi < z.lo {
                continue;
            }
            if f.z0 > z.hi {
                break;
            }
            if f.z0 > covered_to {
                return None;
            }
            let overlap = z.clamp(f.z0, f_hi);
            let r_lo = (f.radius_over(overlap) - self.inward).lo.max(0.0);
            min_r_sq_lo = min_r_sq_lo.min(I::point(r_lo).square().lo);
            covered_to = covered_to.max(f_hi);
            matched_any = true;
        }
        (matched_any && covered_to >= z.hi).then_some(min_r_sq_lo)
    }

    fn covers(&self, cell: Vector, at: Placement) -> bool {
        let z = at.axial_z(cell);
        let Some(r_sq_lo) = self.cover_r_sq_for_z(z) else {
            return false;
        };
        let (_, r_sq) = at.cutter_z_and_r_sq(cell);
        r_sq.hi <= r_sq_lo
    }

    fn may_touch(&self, cell: Vector, span: Placement) -> bool {
        let z = span.axial_z(cell);
        let Some(max_r_sq_hi) = self.max_touch_r_sq_for_z(z) else {
            return false;
        };
        let (_, r_sq) = span.cutter_z_and_r_sq(cell);
        r_sq.lo <= max_r_sq_hi
    }
}
