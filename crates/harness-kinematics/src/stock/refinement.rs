use super::{
    box_contains, components, next_grid_id, GridVolume, Material, Stock, StockError, Vec3, I,
    MAX_CELLS,
};

/// Refine Cartesian slabs around every face of both protected target boxes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetRefinement {
    /// Distance on either side of each target face to refine.
    pub band_mm: f64,
    /// Maximum cell edge length along the refined axis inside a slab.
    pub max_cell_mm: f64,
}

impl Stock {
    /// Validates a refined rectangular blank and protected target without
    /// allocating the cell grid.
    pub fn validate_box_with_refined_target(
        inner: [Vec3; 2],
        outer: [Vec3; 2],
        divisions: [u32; 3],
        target_inner: [Vec3; 2],
        target_outer: [Vec3; 2],
        refinement: TargetRefinement,
    ) -> Result<(), StockError> {
        let _ = refined_axes_and_count(
            inner,
            outer,
            divisions,
            target_inner,
            target_outer,
            refinement,
        )?;
        Ok(())
    }

    /// Declare a bounded rectangular blank and a protected target on a shared
    /// grid, returned as (blank, target). Target box faces are exact grid edges;
    /// only slabs around those edges are subdivided further. Create this pair
    /// before replay: subdividing already cut stock cannot recover lost detail.
    /// All bounds are in part coordinates. The target must fit in the blank's
    /// outer envelope. The usual total cell limit also applies to this grid.
    pub fn box_with_refined_target(
        inner: [Vec3; 2],
        outer: [Vec3; 2],
        divisions: [u32; 3],
        target_inner: [Vec3; 2],
        target_outer: [Vec3; 2],
        refinement: TargetRefinement,
    ) -> Result<(Self, Self), StockError> {
        let (axes, count) = refined_axes_and_count(
            inner,
            outer,
            divisions,
            target_inner,
            target_outer,
            refinement,
        )?;
        let mut stock = Self {
            axes,
            cells: vec![Material::Certain; count],
            uniform_volume: None,
            outer_envelope: outer,
            last_verified_cut: None,
            grid_id: next_grid_id(),
        };
        stock.classify_box_blank(inner, outer);
        let target = stock.box_on_grid(target_inner, target_outer)?;
        Ok((stock, target))
    }

    /// Like [`Self::box_with_refined_target`], but constructs only the blank
    /// grid on the shared refined axes (skipping allocation of the target grid).
    pub fn refined_blank_for_target(
        inner: [Vec3; 2],
        outer: [Vec3; 2],
        divisions: [u32; 3],
        target_inner: [Vec3; 2],
        target_outer: [Vec3; 2],
        refinement: TargetRefinement,
    ) -> Result<Self, StockError> {
        let (axes, count) = refined_axes_and_count(
            inner,
            outer,
            divisions,
            target_inner,
            target_outer,
            refinement,
        )?;
        let mut stock = Self {
            axes,
            cells: vec![Material::Certain; count],
            uniform_volume: None,
            outer_envelope: outer,
            last_verified_cut: None,
            grid_id: next_grid_id(),
        };
        stock.classify_box_blank(inner, outer);
        Ok(stock)
    }
}

fn refined_axes_and_count(
    inner: [Vec3; 2],
    outer: [Vec3; 2],
    divisions: [u32; 3],
    target_inner: [Vec3; 2],
    target_outer: [Vec3; 2],
    refinement: TargetRefinement,
) -> Result<([Vec<I>; 3], usize), StockError> {
    if ![refinement.band_mm, refinement.max_cell_mm]
        .into_iter()
        .all(|size| size.is_finite() && size > 0.0)
    {
        return Err(StockError::Refinement);
    }
    let [min, max] = outer.map(components);
    if !(0..3).all(|i| min[i].is_finite() && max[i].is_finite() && min[i] < max[i]) {
        return Err(StockError::Bounds);
    }
    if !box_contains(outer, inner)
        || !box_contains(outer, target_outer)
        || !box_contains(target_outer, target_inner)
    {
        return Err(StockError::Envelope);
    }
    GridVolume::new(min, max, 1).ok_or(StockError::Bounds)?;
    let mut count = divisions
        .into_iter()
        .try_fold(1usize, |count, n| count.checked_mul(n as usize))
        .filter(|&count| (1..=MAX_CELLS).contains(&count))
        .ok_or(StockError::Resolution)?;
    let mut axes = std::array::from_fn(|_| Vec::new());
    let faces = [
        target_inner[0],
        target_inner[1],
        target_outer[0],
        target_outer[1],
    ]
    .map(components);
    for i in 0..3 {
        count /= divisions[i] as usize;
        axes[i] = refined_axis(
            min[i],
            max[i],
            divisions[i],
            faces.map(|face| face[i]),
            refinement,
            MAX_CELLS / count,
        )?;
        count *= axes[i].len();
    }
    Ok((axes, count))
}

fn refined_axis(
    min: f64,
    max: f64,
    divisions: u32,
    faces: [f64; 4],
    refinement: TargetRefinement,
    cap: usize,
) -> Result<Vec<I>, StockError> {
    let bands = faces.map(|face| {
        let lo = I::sum_points(face, -refinement.band_mm).lo.max(min);
        let hi = I::sum_points(face, refinement.band_mm).hi.min(max);
        I::new(lo, hi)
    });
    let mut edges = vec![min];
    for j in 1..divisions {
        let f = f64::from(j) / f64::from(divisions);
        let edge = if min < 0.0 && max > 0.0 {
            min * (1.0 - f) + max * f
        } else {
            min + (max - min) * f
        };
        let edge = edge.clamp(min, max);
        if edges.last().is_some_and(|&last| edge <= last) || edge >= max {
            return Err(StockError::Bounds);
        }
        edges.push(edge);
    }
    edges.push(max);
    edges.extend(faces);
    edges.extend(bands.into_iter().flat_map(|band| [band.lo, band.hi]));
    edges.sort_unstable_by(f64::total_cmp);
    edges.dedup();

    let mut cells = Vec::new();
    let mut pending = Vec::new();
    for pair in edges.windows(2) {
        let [lo, hi] = [pair[0], pair[1]];
        let refine = bands.iter().any(|band| band.lo <= lo && hi <= band.hi);
        pending.push(I::new(lo, hi));
        while let Some(cell) = pending.pop() {
            if cells.len() + pending.len() == cap {
                return Err(StockError::Resolution);
            }
            if refine && I::sum_points(cell.hi, -cell.lo).hi > refinement.max_cell_mm {
                let mid = cell.lo.midpoint(cell.hi);
                if mid <= cell.lo || mid >= cell.hi {
                    return Err(StockError::Bounds);
                }
                pending.push(I::new(mid, cell.hi));
                pending.push(I::new(cell.lo, mid));
            } else {
                cells.push(cell);
            }
        }
    }
    Ok(cells)
}
