use super::{Body, BodyFrame, Evidence, JointMotion, MoveKind, VerificationSetup};
use crate::stock::{
    axial_bounds_in_grid,
    interval::{Interval as I, Vector},
    spans, vector, Cutter, Frustum, Material, Placement, Stock,
};
use crate::ToolAssembly;

const MAX_TOOL_BODY_SPLITS: u32 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMember {
    Cutter,
    Shank,
    Holder,
    SpindleNose,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obstacle {
    Stock,
    Target,
    Body(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub tool_member: Option<ToolMember>,
    pub obstacle: Obstacle,
    /// Set for body-stock, body-target and body-body contacts.
    pub moving_body: Option<String>,
    pub evidence: Evidence,
    /// Zero-based sweep subspan for the reported evidence.
    pub subspan: usize,
}

pub(super) struct ToolShape {
    member: ToolMember,
    frusta: Vec<(Frustum, [f64; 2])>,
    inward: I,
    outward: I,
    z_range: [f64; 2],
    max_radius_hi: f64,
}

impl ToolShape {
    fn assembly(tool: &ToolAssembly, noncutting_only: bool) -> Vec<Self> {
        let gauge_shift = tool.gauge_shift_mm();
        let cutter_end = tool.segments()[0].profile.last().map_or(0.0, |p| p.z_mm);
        let holder_start = tool.segments()[2]
            .profile
            .first()
            .map_or(0.0, |p| p.z_mm + gauge_shift);
        [
            ToolMember::Cutter,
            ToolMember::Shank,
            ToolMember::Holder,
            ToolMember::SpindleNose,
        ]
        .into_iter()
        .zip(tool.segments())
        .filter_map(|(member, segment)| {
            let cut_end = tool.cutting_length_mm();
            let [inward, outward] = if member == ToolMember::Cutter {
                tool.cutter_radial_tolerance_mm()
            } else {
                [0.0; 2]
            }
            .map(I::point);
            let z_offset = match member {
                ToolMember::Holder | ToolMember::SpindleNose => gauge_shift,
                ToolMember::Cutter | ToolMember::Shank => 0.0,
            };
            let mut frusta: Vec<_> = segment
                .profile
                .windows(2)
                .filter_map(|p| {
                    let z0 = p[0].z_mm + z_offset;
                    let z1 = p[1].z_mm + z_offset;
                    let (lo, hi) = if noncutting_only && member == ToolMember::Cutter {
                        if z1 <= cut_end {
                            return None;
                        }
                        (z0.max(cut_end), z1)
                    } else if member == ToolMember::Shank && gauge_shift < 0.0 {
                        // A tool seated deeper in the holder exposes less shank above the cutter.
                        let clipped_hi = z1.min(holder_start.max(cutter_end));
                        if z0 >= clipped_hi {
                            return None;
                        }
                        (z0, clipped_hi)
                    } else {
                        (z0, z1)
                    };
                    Some((
                        Frustum {
                            z0,
                            z1,
                            r0: p[0].radius_mm,
                            r1: p[1].radius_mm,
                        },
                        [lo, hi],
                    ))
                })
                .collect();
            // When measured gauge exceeds nominal, extend the upper shank to meet the shifted holder.
            if member == ToolMember::Shank && gauge_shift > 0.0 {
                if let Some(last) = segment.profile.last() {
                    let z0 = last.z_mm;
                    let z1 = holder_start;
                    if z1 > z0 {
                        frusta.push((
                            Frustum {
                                z0,
                                z1,
                                r0: last.radius_mm,
                                r1: last.radius_mm,
                            },
                            [z0, z1],
                        ));
                    }
                }
            }
            let z_lo = frusta.iter().map(|(_, [lo, _])| *lo).reduce(f64::min)?;
            let z_hi = frusta.iter().map(|(_, [_, hi])| *hi).reduce(f64::max)?;
            let max_radius_hi = frusta
                .iter()
                .map(|(f, _)| (I::point(f.r0.max(f.r1)) + outward).hi)
                .reduce(f64::max)?;
            Some(Self {
                member,
                frusta,
                inward,
                outward,
                z_range: [z_lo, z_hi],
                max_radius_hi,
            })
        })
        .collect()
    }

    fn bounds_in_grid(&self, span: Placement) -> Vector {
        axial_bounds_in_grid(self.z_range, self.max_radius_hi, span)
    }

    fn max_touch_r_sq_for_z(&self, z: I) -> Option<f64> {
        if z.hi < self.z_range[0] || z.lo > self.z_range[1] {
            return None;
        }
        let mut best: Option<f64> = None;
        for (f, [lo, hi]) in &self.frusta {
            if z.hi >= *lo && z.lo <= *hi {
                let r_hi = (f.radius_over(z.clamp(*lo, *hi)) + self.outward)
                    .hi
                    .max(0.0);
                let r_sq_hi = I::point(r_hi).square().hi;
                best = Some(best.map_or(r_sq_hi, |cur| cur.max(r_sq_hi)));
            }
        }
        best
    }

    fn cover_r_sq_for_z(&self, z: I) -> Option<f64> {
        if z.lo < self.z_range[0] || z.hi > self.z_range[1] || z.lo > z.hi {
            return None;
        }
        let mut covered_to = z.lo;
        let mut matched_any = false;
        let mut min_r_sq_lo = f64::INFINITY;
        for (f, [lo, hi]) in &self.frusta {
            if *lo >= *hi || *hi < z.lo {
                continue;
            }
            if *lo > z.hi {
                break;
            }
            if *lo > covered_to {
                return None;
            }
            let overlap = z.clamp(*lo, *hi);
            let r_lo = (f.radius_over(overlap) - self.inward).lo.max(0.0);
            min_r_sq_lo = min_r_sq_lo.min(I::point(r_lo).square().lo);
            covered_to = covered_to.max(*hi);
            matched_any = true;
        }
        (matched_any && covered_to >= z.hi).then_some(min_r_sq_lo)
    }

    fn may_touch(&self, region: Vector, placement: Placement) -> bool {
        let z = placement.axial_z(region);
        let Some(max_r_sq_hi) = self.max_touch_r_sq_for_z(z) else {
            return false;
        };
        let (_, r_sq) = placement.cutter_z_and_r_sq(region);
        r_sq.lo <= max_r_sq_hi
    }

    fn contains(&self, point: Vector, placement: Placement) -> bool {
        let z = placement.axial_z(point);
        let Some(r_sq_lo) = self.cover_r_sq_for_z(z) else {
            return false;
        };
        let (_, r_sq) = placement.cutter_z_and_r_sq(point);
        r_sq.hi <= r_sq_lo
    }
}

/// Reusable precomputed tool shapes, body bounds, and allowed-contact pairs for
/// verifying multiple moves without per-move heap allocations or repeated static checks.
pub(super) struct PreparedCollision {
    full_tool: Vec<ToolShape>,
    noncut_tool: Vec<ToolShape>,
    cutter: Cutter,
    body_bounds: Vec<Vector>,
    checked_pairs: Vec<(usize, usize)>,
    static_target_clear: bool,
    static_pairs_clear: bool,
    static_stock_clear_id: Option<u64>,
}

impl PreparedCollision {
    pub(super) fn new(setup: &VerificationSetup<'_>) -> Self {
        let body_bounds: Vec<Vector> = setup.bodies.iter().map(bounds).collect();
        let mut checked_pairs = Vec::new();
        for (i, body) in setup.bodies.iter().enumerate() {
            for (offset, other) in setup.bodies[i + 1..].iter().enumerate() {
                let j = i + 1 + offset;
                if !setup
                    .allowed_contacts
                    .iter()
                    .any(|&pair| pair == (body.id, other.id) || pair == (other.id, body.id))
                {
                    checked_pairs.push((i, j));
                }
            }
        }
        Self {
            full_tool: ToolShape::assembly(setup.tool, false),
            noncut_tool: ToolShape::assembly(setup.tool, true),
            cutter: Cutter::new(setup.tool),
            body_bounds,
            checked_pairs,
            static_target_clear: false,
            static_pairs_clear: false,
            static_stock_clear_id: None,
        }
    }
}

fn bounds(body: &Body<'_>) -> Vector {
    let lo = vector(body.min_mm);
    let hi = vector(body.max_mm);
    std::array::from_fn(|i| I::new(lo[i].lo, hi[i].hi))
}

fn center(region: Vector) -> Vector {
    region.map(|b| I::point((0.5 * b.lo + 0.5 * b.hi).clamp(b.lo, b.hi)))
}

fn disjoint(a: Vector, b: Vector) -> bool {
    (0..3).any(|i| a[i].hi < b[i].lo || b[i].hi < a[i].lo)
}

fn contains(region: Vector, p: Vector) -> bool {
    (0..3).all(|i| region[i].lo <= p[i].lo && p[i].hi <= region[i].hi)
}

fn tool_body(
    shape: &ToolShape,
    region: Vector,
    span: Placement,
    samples: &[Placement],
    splits: &mut u32,
) -> Option<Evidence> {
    if !shape.may_touch(region, span) {
        return None;
    }
    let midpoint = center(region);
    if samples.iter().any(|&at| shape.contains(midpoint, at)) {
        return Some(Evidence::Witnessed);
    }
    if *splits == 0 {
        return Some(Evidence::Possible);
    }
    let axis = (0..3).max_by(|&a, &b| {
        let width = |i: usize| region[i].hi - region[i].lo;
        width(a).total_cmp(&width(b))
    })?;
    let mid = midpoint[axis].lo;
    if mid <= region[axis].lo || mid >= region[axis].hi {
        return Some(Evidence::Possible);
    }
    *splits -= 1;
    let (mut lo, mut hi) = (region, region);
    lo[axis].hi = mid;
    hi[axis].lo = mid;
    let first = tool_body(shape, lo, span, samples, splits);
    if first == Some(Evidence::Witnessed) {
        return first;
    }
    tool_body(shape, hi, span, samples, splits).or(first)
}

fn cell_inner(stock: &Stock, x: usize, y: usize, z: usize, cell: Vector) -> Vector {
    std::array::from_fn(|axis| {
        let i = [x, y, z][axis];
        let cells = &stock.axes[axis];
        let lo = if i == 0 {
            cell[axis].lo
        } else {
            cells[i - 1].hi
        };
        let hi = cells.get(i + 1).map_or(cell[axis].hi, |c| c.lo);
        I::new(lo, hi)
    })
}

fn check_grid(
    stock: &Stock,
    region: Vector,
    may_touch: impl Fn(Vector) -> bool,
    witness: impl Fn(Vector) -> bool,
) -> Option<Evidence> {
    let [(x0, x1), (y0, y1), (z0, z1)] = stock.cell_ranges(region);
    if x0 >= x1 || y0 >= y1 || z0 >= z1 {
        return None;
    }
    let [nx, ny, _] = stock.axes.each_ref().map(Vec::len);
    let mut evidence = None;
    for z in z0..z1 {
        let cz = stock.axes[2][z];
        let z_base = z * ny;
        for y in y0..y1 {
            let cy = stock.axes[1][y];
            let row_base = (z_base + y) * nx;
            for x in x0..x1 {
                let material = stock.cells[row_base + x];
                if material == Material::Empty {
                    continue;
                }
                // A Possible cell can never upgrade Evidence::Possible to Witnessed.
                if material == Material::Possible && evidence.is_some() {
                    continue;
                }
                let cell = [stock.axes[0][x], cy, cz];
                if !may_touch(cell) {
                    continue;
                }
                evidence = Some(Evidence::Possible);
                if material == Material::Certain {
                    let inner = cell_inner(stock, x, y, z, cell);
                    if inner.iter().all(|r| r.lo <= r.hi) && witness(center(inner)) {
                        return Some(Evidence::Witnessed);
                    }
                }
            }
        }
    }
    evidence
}

fn tool_grid(
    shape: &ToolShape,
    stock: &Stock,
    span: Placement,
    samples: &[Placement],
    cut_end: Option<(Placement, f64)>,
) -> Option<Evidence> {
    let region = shape.bounds_in_grid(span);
    let [(x0, x1), (y0, y1), (z0, z1)] = stock.cell_ranges(region);
    if x0 >= x1 || y0 >= y1 || z0 >= z1 {
        return None;
    }

    // Fast Z-aligned path for 3-axis tool orientations: axial Z is constant per
    // Z-layer, and radial r^2 = dx^2 + dy^2 splits into separable X and Y scans.
    if let Some(sign) = span.z_axis_sign() {
        let cut_end_z = match cut_end {
            None => Some(None),
            Some((at, length)) => at
                .z_axis_sign()
                .map(|c_sign| Some((at.tip[2], c_sign, length))),
        };
        if let Some(cut_end_z) = cut_end_z {
            let [nx, ny, _] = stock.axes.each_ref().map(Vec::len);
            let x_count = x1 - x0;
            let mut dx_span_sq = Vec::with_capacity(x_count);
            for &cx in &stock.axes[0][x0..x1] {
                dx_span_sq.push((cx - span.tip[0]).square());
            }
            let z_coord = |cz: I, tip_z: I, s: f64| {
                if s > 0.0 {
                    cz - tip_z
                } else {
                    tip_z - cz
                }
            };
            let mut evidence = None;
            for z in z0..z1 {
                let cz = stock.axes[2][z];
                if let Some((tip_z, c_sign, length)) = cut_end_z {
                    if z_coord(cz, tip_z, c_sign).hi <= length {
                        continue;
                    }
                }
                let z_span = z_coord(cz, span.tip[2], sign);
                let Some(max_r_sq_hi) = shape.max_touch_r_sq_for_z(z_span) else {
                    continue;
                };
                let z_base = z * ny;
                for y in y0..y1 {
                    let cy = stock.axes[1][y];
                    let dy_span_sq = (cy - span.tip[1]).square();
                    if dy_span_sq.lo > max_r_sq_hi {
                        continue;
                    }
                    let row_base = (z_base + y) * nx;
                    for (ix, &dx_sq) in dx_span_sq.iter().enumerate() {
                        let x = x0 + ix;
                        let material = stock.cells[row_base + x];
                        if material == Material::Empty {
                            continue;
                        }
                        if material == Material::Possible && evidence.is_some() {
                            continue;
                        }
                        if (dx_sq + dy_span_sq).lo > max_r_sq_hi {
                            continue;
                        }
                        evidence = Some(Evidence::Possible);
                        if material == Material::Certain {
                            let cell = [stock.axes[0][x], cy, cz];
                            let inner = cell_inner(stock, x, y, z, cell);
                            if inner.iter().all(|r| r.lo <= r.hi) {
                                let p = center(inner);
                                if samples.iter().any(|&at| shape.contains(p, at)) {
                                    return Some(Evidence::Witnessed);
                                }
                            }
                        }
                    }
                }
            }
            return evidence;
        }
    }

    check_grid(
        stock,
        region,
        |cell| {
            // A constant-radius cutter moving away along its axis stays within
            // the old bore below its upper cap. It cannot move below the old tip.
            !cut_end.is_some_and(|(at, length)| at.axial_z(cell).hi <= length)
                && shape.may_touch(cell, span)
        },
        |p| samples.iter().any(|&at| shape.contains(p, at)),
    )
}

fn retract_cut_end(
    setup: &VerificationSetup<'_>,
    motion: &JointMotion<'_>,
    stock: &Stock,
) -> Option<(Placement, f64)> {
    let cut = stock.last_verified_cut.as_deref()?;
    let profile = &setup.tool.segments()[0].profile;
    (cut.joints == *motion.start
        && cut.profile == *setup.machine.profile()
        && cut.tool == *setup.tool
        && cut.work_offset == *setup.work_offset
        && setup.tool.cutter_radial_tolerance_mm() == [0.0; 2]
        && profile.windows(2).all(|p| p[0].radius_mm == p[1].radius_mm)
        && motion.is_axial_retract())
    .then(|| (motion.at(I::point(0.0)), setup.tool.cutting_length_mm()))
}

fn body_grid(
    motion: &JointMotion<'_>,
    body: &Body<'_>,
    local: Vector,
    stock: &Stock,
    span: I,
    samples: &[I],
) -> Option<Evidence> {
    let swept = motion.transform(local, body.frame, BodyFrame::Part, span);
    let [(x0, x1), (y0, y1), (z0, z1)] = stock.cell_ranges(swept);
    if x0 >= x1 || y0 >= y1 || z0 >= z1 {
        return None;
    }
    // Precompute affine/rotary transforms once per sample instead of per voxel.
    let prepared: Vec<_> = samples
        .iter()
        .map(|&t| motion.prepare_transform(BodyFrame::Part, body.frame, t))
        .collect();
    check_grid(
        stock,
        swept,
        |cell| !disjoint(cell, swept),
        |p| prepared.iter().any(|xf| contains(local, xf.apply(p))),
    )
}

fn clear_of_target_interior(body: &Body<'_>, jaw: Vector, target: &Stock) -> bool {
    if body.frame != BodyFrame::Part || !body.allow_stock_contact {
        return false;
    }
    let [min, max] = target.outer_envelope.map(vector);
    (0..3).any(|i| jaw[i].hi <= min[i].lo || max[i].hi <= jaw[i].lo)
}

fn body_pair(
    motion: &JointMotion<'_>,
    a: &Body<'_>,
    box_a: Vector,
    b: &Body<'_>,
    box_b: Vector,
    [span, from, to]: [I; 3],
) -> Option<Evidence> {
    let ab = |p, t| motion.transform(p, a.frame, b.frame, t);
    let ba = |p, t| motion.transform(p, b.frame, a.frame, t);
    if disjoint(ab(box_a, span), box_b) || disjoint(ba(box_b, span), box_a) {
        return None;
    }
    Some(
        if [from, to]
            .into_iter()
            .any(|t| contains(box_b, ab(center(box_a), t)) || contains(box_a, ba(center(box_b), t)))
        {
            Evidence::Witnessed
        } else {
            Evidence::Possible
        },
    )
}

fn has_witnessed(
    contacts: &[Contact],
    tool_member: Option<ToolMember>,
    obstacle: &Obstacle,
    moving_body: Option<&str>,
) -> bool {
    contacts.iter().any(|c| {
        c.evidence == Evidence::Witnessed
            && c.tool_member == tool_member
            && &c.obstacle == obstacle
            && c.moving_body.as_deref() == moving_body
    })
}

fn record_contact(
    contacts: &mut Vec<Contact>,
    subspan: usize,
    tool_member: Option<ToolMember>,
    obstacle: Obstacle,
    moving_body: Option<String>,
    evidence: Option<Evidence>,
) {
    let Some(evidence) = evidence else {
        return;
    };
    let contact = Contact {
        tool_member,
        obstacle,
        moving_body,
        evidence,
        subspan,
    };
    if let Some(previous) = contacts.iter_mut().find(|p| {
        p.tool_member == contact.tool_member
            && p.obstacle == contact.obstacle
            && p.moving_body == contact.moving_body
    }) {
        if previous.evidence == Evidence::Possible && evidence == Evidence::Witnessed {
            *previous = contact;
        }
    } else {
        contacts.push(contact);
    }
}

/// Checks collisions and updates `stock` in place (recording modified cell
/// indices into `undo` when provided).
impl PreparedCollision {
    /// `subdivisions` is the number of enclosures the move is swept in. One
    /// encloses every joint over its whole range at once: the box the joints
    /// span, with only the two ends as witnesses.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_in_place(
        &mut self,
        setup: &VerificationSetup<'_>,
        motion: &JointMotion<'_>,
        kind: MoveKind,
        rapid_traverse: bool,
        subdivisions: u32,
        stock: &mut Stock,
        mut undo: Option<&mut Vec<(usize, Material)>>,
    ) -> Vec<Contact> {
        let use_session_cache = undo.is_some();
        let prepared = self;
        let cutting = kind == MoveKind::Cut;
        let stock_tool = if cutting {
            &prepared.noncut_tool
        } else {
            &prepared.full_tool
        };
        let cut_end = rapid_traverse
            .then(|| retract_cut_end(setup, motion, stock))
            .flatten();
        let subdivisions = if motion.is_stationary() {
            1
        } else {
            subdivisions
        };
        let mut contacts: Vec<Contact> = Vec::new();
        let count = if cutting { 1 } else { 2 };

        let mut prev_part_to = motion.at(I::point(0.0));
        // Track per-body static clear within this move so subspan > 0 skips invariant checks.
        let mut body_stock_clear_this_move = vec![false; setup.bodies.len()];
        let mut frame_prev_to: Vec<(BodyFrame, Placement)> = Vec::new();
        for body in setup.bodies {
            if body.frame != BodyFrame::Part && !frame_prev_to.iter().any(|(f, _)| *f == body.frame)
            {
                frame_prev_to.push((body.frame, motion.tool_at(body.frame, I::point(0.0))));
            }
        }
        let mut frame_span_cache: Vec<(BodyFrame, Placement, [Placement; 2])> =
            Vec::with_capacity(frame_prev_to.len());

        let skip_static_target = use_session_cache && prepared.static_target_clear;
        let skip_static_pairs = use_session_cache && prepared.static_pairs_clear;
        let skip_static_stock =
            use_session_cache && prepared.static_stock_clear_id == Some(stock.grid_id);

        for (subspan, [span, from, to]) in spans(subdivisions).enumerate() {
            let part_from = prev_part_to;
            let part_to = if subdivisions == 1 && motion.is_stationary() {
                part_from
            } else {
                motion.at(to)
            };
            let part_span = if subdivisions == 1 && motion.is_stationary() {
                part_from
            } else {
                motion.at(span)
            };
            prev_part_to = part_to;
            let part_samples = [part_from, part_to];

            // Refresh non-Part tool_at cache once per distinct BodyFrame per subspan.
            frame_span_cache.clear();
            for (frame, prev_to) in &mut frame_prev_to {
                let f_from = *prev_to;
                let f_to = if subdivisions == 1 && motion.is_stationary() {
                    f_from
                } else {
                    motion.tool_at(*frame, to)
                };
                let f_span = if subdivisions == 1 && motion.is_stationary() {
                    f_from
                } else {
                    motion.tool_at(*frame, span)
                };
                *prev_to = f_to;
                frame_span_cache.push((*frame, f_span, [f_from, f_to]));
            }

            for shape in stock_tool {
                if has_witnessed(&contacts, Some(shape.member), &Obstacle::Stock, None) {
                    continue;
                }
                let evidence = tool_grid(
                    shape,
                    stock,
                    part_span,
                    &part_samples[..count],
                    cut_end.filter(|_| shape.member == ToolMember::Cutter),
                );
                record_contact(
                    &mut contacts,
                    subspan,
                    Some(shape.member),
                    Obstacle::Stock,
                    None,
                    evidence,
                );
            }
            for shape in &prepared.full_tool {
                if has_witnessed(&contacts, Some(shape.member), &Obstacle::Target, None) {
                    continue;
                }
                let evidence = tool_grid(shape, setup.target, part_span, &part_samples, None);
                record_contact(
                    &mut contacts,
                    subspan,
                    Some(shape.member),
                    Obstacle::Target,
                    None,
                    evidence,
                );
            }

            let samples = [from, to];
            for (i, body) in setup.bodies.iter().enumerate() {
                let body_bounds = prepared.body_bounds[i];
                let (tool_span, tool_samples) = if body.frame == BodyFrame::Part {
                    (part_span, part_samples)
                } else if let Some((_, s, smp)) =
                    frame_span_cache.iter().find(|(f, _, _)| *f == body.frame)
                {
                    (*s, *smp)
                } else {
                    (
                        motion.tool_at(body.frame, span),
                        [
                            motion.tool_at(body.frame, from),
                            motion.tool_at(body.frame, to),
                        ],
                    )
                };
                let obstacle_body = Obstacle::Body(body.id.to_owned());
                for shape in &prepared.full_tool {
                    if has_witnessed(&contacts, Some(shape.member), &obstacle_body, None) {
                        continue;
                    }
                    let mut splits = MAX_TOOL_BODY_SPLITS;
                    let evidence =
                        tool_body(shape, body_bounds, tool_span, &tool_samples, &mut splits);
                    if evidence.is_some() {
                        record_contact(
                            &mut contacts,
                            subspan,
                            Some(shape.member),
                            obstacle_body.clone(),
                            None,
                            evidence,
                        );
                    }
                }

                let body_moves_vs_part =
                    motion.relative_motion_between(body.frame, BodyFrame::Part);

                // Body vs Stock
                if !body.allow_stock_contact
                    && !(body.frame == BodyFrame::Part && skip_static_stock)
                    && !(subspan > 0
                        && !body_moves_vs_part
                        && (!cutting || body_stock_clear_this_move[i]))
                    && !has_witnessed(&contacts, None, &Obstacle::Stock, Some(body.id))
                {
                    let evidence =
                        body_grid(motion, body, body_bounds, stock, span, &samples[..count]);
                    if subspan == 0 && evidence.is_none() && !body_moves_vs_part {
                        body_stock_clear_this_move[i] = true;
                    }
                    if evidence.is_some() {
                        record_contact(
                            &mut contacts,
                            subspan,
                            None,
                            Obstacle::Stock,
                            Some(body.id.to_owned()),
                            evidence,
                        );
                    }
                }

                // Body vs Target
                if !clear_of_target_interior(body, body_bounds, setup.target)
                    && !(body.frame == BodyFrame::Part && skip_static_target)
                    && !(subspan > 0 && !body_moves_vs_part)
                    && !has_witnessed(&contacts, None, &Obstacle::Target, Some(body.id))
                {
                    let evidence =
                        body_grid(motion, body, body_bounds, setup.target, span, &samples[..]);
                    if evidence.is_some() {
                        record_contact(
                            &mut contacts,
                            subspan,
                            None,
                            Obstacle::Target,
                            Some(body.id.to_owned()),
                            evidence,
                        );
                    }
                }
            }

            for &(i, j) in &prepared.checked_pairs {
                let body = &setup.bodies[i];
                let other = &setup.bodies[j];
                if body.frame == other.frame && skip_static_pairs {
                    continue;
                }
                if subspan > 0 && !motion.relative_motion_between(body.frame, other.frame) {
                    continue;
                }
                let obs = Obstacle::Body(other.id.to_owned());
                if has_witnessed(&contacts, None, &obs, Some(body.id)) {
                    continue;
                }
                let evidence = body_pair(
                    motion,
                    body,
                    prepared.body_bounds[i],
                    other,
                    prepared.body_bounds[j],
                    [span, from, to],
                );
                if evidence.is_some() {
                    record_contact(
                        &mut contacts,
                        subspan,
                        None,
                        obs,
                        Some(body.id.to_owned()),
                        evidence,
                    );
                }
            }

            if cutting {
                stock.subtract(
                    &prepared.cutter,
                    part_span,
                    part_samples[0],
                    part_samples[1],
                    undo.as_deref_mut(),
                );
            }
        }

        if use_session_cache && contacts.is_empty() {
            prepared.static_target_clear = true;
            prepared.static_pairs_clear = true;
            prepared.static_stock_clear_id = Some(stock.grid_id);
        }

        contacts
    }
}

pub(super) fn check(
    setup: &VerificationSetup<'_>,
    motion: &JointMotion<'_>,
    kind: MoveKind,
    rapid_traverse: bool,
    stock: &Stock,
) -> (Vec<Contact>, Option<Stock>) {
    let mut prepared = PreparedCollision::new(setup);
    if kind == MoveKind::Cut {
        let mut next_stock = stock.clone();
        let contacts = prepared.check_in_place(
            setup,
            motion,
            kind,
            rapid_traverse,
            setup.subdivisions,
            &mut next_stock,
            None,
        );
        (contacts, Some(next_stock))
    } else {
        // Traverse moves never modify stock cells, so avoid cloning up to 4 MB upfront.
        let contacts = check_traverse_readonly(setup, &mut prepared, motion, rapid_traverse, stock);
        (contacts, None)
    }
}

fn check_traverse_readonly(
    setup: &VerificationSetup<'_>,
    prepared: &mut PreparedCollision,
    motion: &JointMotion<'_>,
    rapid_traverse: bool,
    stock: &Stock,
) -> Vec<Contact> {
    let cut_end = rapid_traverse
        .then(|| retract_cut_end(setup, motion, stock))
        .flatten();
    let subdivisions = if motion.is_stationary() {
        1
    } else {
        setup.subdivisions
    };
    let mut contacts: Vec<Contact> = Vec::new();

    let mut prev_part_to = motion.at(I::point(0.0));
    let mut frame_prev_to: Vec<(BodyFrame, Placement)> = Vec::new();
    for body in setup.bodies {
        if body.frame != BodyFrame::Part && !frame_prev_to.iter().any(|(f, _)| *f == body.frame) {
            frame_prev_to.push((body.frame, motion.tool_at(body.frame, I::point(0.0))));
        }
    }
    let mut frame_span_cache: Vec<(BodyFrame, Placement, [Placement; 2])> =
        Vec::with_capacity(frame_prev_to.len());

    for (subspan, [span, from, to]) in spans(subdivisions).enumerate() {
        let part_from = prev_part_to;
        let part_to = if subdivisions == 1 && motion.is_stationary() {
            part_from
        } else {
            motion.at(to)
        };
        let part_span = if subdivisions == 1 && motion.is_stationary() {
            part_from
        } else {
            motion.at(span)
        };
        prev_part_to = part_to;
        let part_samples = [part_from, part_to];

        frame_span_cache.clear();
        for (frame, prev_to) in &mut frame_prev_to {
            let f_from = *prev_to;
            let f_to = if subdivisions == 1 && motion.is_stationary() {
                f_from
            } else {
                motion.tool_at(*frame, to)
            };
            let f_span = if subdivisions == 1 && motion.is_stationary() {
                f_from
            } else {
                motion.tool_at(*frame, span)
            };
            *prev_to = f_to;
            frame_span_cache.push((*frame, f_span, [f_from, f_to]));
        }

        for shape in &prepared.full_tool {
            if !has_witnessed(&contacts, Some(shape.member), &Obstacle::Stock, None) {
                let evidence = tool_grid(
                    shape,
                    stock,
                    part_span,
                    &part_samples,
                    cut_end.filter(|_| shape.member == ToolMember::Cutter),
                );
                record_contact(
                    &mut contacts,
                    subspan,
                    Some(shape.member),
                    Obstacle::Stock,
                    None,
                    evidence,
                );
            }
            if !has_witnessed(&contacts, Some(shape.member), &Obstacle::Target, None) {
                let evidence = tool_grid(shape, setup.target, part_span, &part_samples, None);
                record_contact(
                    &mut contacts,
                    subspan,
                    Some(shape.member),
                    Obstacle::Target,
                    None,
                    evidence,
                );
            }
        }

        let samples = [from, to];
        for (i, body) in setup.bodies.iter().enumerate() {
            let body_bounds = prepared.body_bounds[i];
            let (tool_span, tool_samples) = if body.frame == BodyFrame::Part {
                (part_span, part_samples)
            } else if let Some((_, s, smp)) =
                frame_span_cache.iter().find(|(f, _, _)| *f == body.frame)
            {
                (*s, *smp)
            } else {
                (
                    motion.tool_at(body.frame, span),
                    [
                        motion.tool_at(body.frame, from),
                        motion.tool_at(body.frame, to),
                    ],
                )
            };
            let obstacle_body = Obstacle::Body(body.id.to_owned());
            for shape in &prepared.full_tool {
                if has_witnessed(&contacts, Some(shape.member), &obstacle_body, None) {
                    continue;
                }
                let mut splits = MAX_TOOL_BODY_SPLITS;
                let evidence = tool_body(shape, body_bounds, tool_span, &tool_samples, &mut splits);
                if evidence.is_some() {
                    record_contact(
                        &mut contacts,
                        subspan,
                        Some(shape.member),
                        obstacle_body.clone(),
                        None,
                        evidence,
                    );
                }
            }
            let body_moves_vs_part = motion.relative_motion_between(body.frame, BodyFrame::Part);
            if !body.allow_stock_contact
                && !(subspan > 0 && !body_moves_vs_part)
                && !has_witnessed(&contacts, None, &Obstacle::Stock, Some(body.id))
            {
                let evidence = body_grid(motion, body, body_bounds, stock, span, &samples);
                if evidence.is_some() {
                    record_contact(
                        &mut contacts,
                        subspan,
                        None,
                        Obstacle::Stock,
                        Some(body.id.to_owned()),
                        evidence,
                    );
                }
            }
            if !clear_of_target_interior(body, body_bounds, setup.target)
                && !(subspan > 0 && !body_moves_vs_part)
                && !has_witnessed(&contacts, None, &Obstacle::Target, Some(body.id))
            {
                let evidence = body_grid(motion, body, body_bounds, setup.target, span, &samples);
                if evidence.is_some() {
                    record_contact(
                        &mut contacts,
                        subspan,
                        None,
                        Obstacle::Target,
                        Some(body.id.to_owned()),
                        evidence,
                    );
                }
            }
        }

        for &(i, j) in &prepared.checked_pairs {
            let body = &setup.bodies[i];
            let other = &setup.bodies[j];
            if subspan > 0 && !motion.relative_motion_between(body.frame, other.frame) {
                continue;
            }
            let obs = Obstacle::Body(other.id.to_owned());
            if has_witnessed(&contacts, None, &obs, Some(body.id)) {
                continue;
            }
            let evidence = body_pair(
                motion,
                body,
                prepared.body_bounds[i],
                other,
                prepared.body_bounds[j],
                [span, from, to],
            );
            if evidence.is_some() {
                record_contact(
                    &mut contacts,
                    subspan,
                    None,
                    obs,
                    Some(body.id.to_owned()),
                    evidence,
                );
            }
        }
    }

    contacts
}
