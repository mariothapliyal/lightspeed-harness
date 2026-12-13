use super::{Body, BodyFrame, Evidence, JointMotion, MoveKind, VerificationSetup};
use crate::stock::{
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

struct ToolShape {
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
        let z_span = I::new(self.z_range[0], self.z_range[1]);
        std::array::from_fn(|i| {
            let axial = span.axis[i] * z_span;
            let perp_hi = (I::point(1.0) - span.axis[i].square()).clamp(0.0, 1.0).hi;
            let perp = if perp_hi == 0.0 {
                0.0
            } else {
                perp_hi.sqrt().next_up()
            };
            let radial = (I::point(perp) * I::point(self.max_radius_hi)).hi;
            span.tip[i] + axial + I::new(-radial, radial)
        })
    }

    fn may_touch(&self, region: Vector, placement: Placement) -> bool {
        let (z, r) = placement.cutter_coordinates(region);
        self.frusta.iter().any(|(f, [lo, hi])| {
            z.hi >= *lo
                && z.lo <= *hi
                && r.lo <= (f.radius_over(z.clamp(*lo, *hi)) + self.outward).hi
        })
    }

    fn contains(&self, point: Vector, placement: Placement) -> bool {
        let (z, r) = placement.cutter_coordinates(point);
        if z.lo < self.z_range[0] || z.hi > self.z_range[1] || z.lo > z.hi {
            return false;
        }
        let mut covered_to = z.lo;
        let mut matched_any = false;
        for (f, [lo, hi]) in &self.frusta {
            if *lo >= *hi || *hi < z.lo {
                continue;
            }
            if *lo > z.hi {
                break;
            }
            if *lo > covered_to {
                return false;
            }
            let overlap = z.clamp(*lo, *hi);
            if r.hi > (f.radius_over(overlap) - self.inward).lo {
                return false;
            }
            covered_to = covered_to.max(*hi);
            matched_any = true;
        }
        matched_any && covered_to >= z.hi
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

fn check_grid(
    stock: &Stock,
    region: Vector,
    may_touch: impl Fn(Vector) -> bool,
    witness: impl Fn(Vector) -> bool,
) -> Option<Evidence> {
    let [(x0, x1), (y0, y1), (z0, z1)] = stock.cell_ranges(region);
    let [nx, ny, _] = stock.axes.each_ref().map(Vec::len);
    let mut evidence = None;
    for z in z0..z1 {
        for y in y0..y1 {
            for x in x0..x1 {
                let material = stock.cells[(z * ny + y) * nx + x];
                if material == Material::Empty {
                    continue;
                }
                let cell = [stock.axes[0][x], stock.axes[1][y], stock.axes[2][z]];
                if !may_touch(cell) {
                    continue;
                }
                evidence = Some(Evidence::Possible);
                if material == Material::Certain {
                    let inner = std::array::from_fn(|axis| {
                        let i = [x, y, z][axis];
                        let cells = &stock.axes[axis];
                        let lo = if i == 0 {
                            cell[axis].lo
                        } else {
                            cells[i - 1].hi
                        };
                        let hi = cells.get(i + 1).map_or(cell[axis].hi, |c| c.lo);
                        I::new(lo, hi)
                    });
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
    check_grid(
        stock,
        shape.bounds_in_grid(span),
        |cell| {
            // A constant-radius cutter moving away along its axis stays within
            // the old bore below its upper cap. It cannot move below the old tip.
            !cut_end.is_some_and(|(at, length)| at.cutter_coordinates(cell).0.hi <= length)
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
    stock: &Stock,
    [span, ..]: [I; 3],
    samples: &[I],
) -> Option<Evidence> {
    let local = bounds(body);
    let swept = motion.transform(local, body.frame, BodyFrame::Part, span);
    check_grid(
        stock,
        swept,
        |cell| !disjoint(cell, swept),
        |p| {
            samples
                .iter()
                .any(|&t| contains(local, motion.transform(p, BodyFrame::Part, body.frame, t)))
        },
    )
}

fn clear_of_target_interior(body: &Body<'_>, target: &Stock) -> bool {
    if body.frame != BodyFrame::Part || !body.allow_stock_contact {
        return false;
    }
    let jaw = bounds(body);
    let [min, max] = target.outer_envelope.map(vector);
    (0..3).any(|i| jaw[i].hi <= min[i].lo || max[i].hi <= jaw[i].lo)
}

fn body_pair(
    motion: &JointMotion<'_>,
    a: &Body<'_>,
    b: &Body<'_>,
    [span, from, to]: [I; 3],
) -> Option<Evidence> {
    let box_a = bounds(a);
    let box_b = bounds(b);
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

pub(super) fn check(
    setup: &VerificationSetup<'_>,
    motion: &JointMotion<'_>,
    kind: MoveKind,
    rapid_traverse: bool,
    stock: &Stock,
) -> (Vec<Contact>, Stock) {
    let cutting = kind == MoveKind::Cut;
    let full_tool = ToolShape::assembly(setup.tool, false);
    let stock_tool = ToolShape::assembly(setup.tool, cutting);
    let cutter = cutting.then(|| Cutter::new(setup.tool));
    let cut_end = rapid_traverse
        .then(|| retract_cut_end(setup, motion, stock))
        .flatten();
    let mut next_stock = stock.clone();
    let mut contacts: Vec<Contact> = Vec::new();
    for (subspan, [span, from, to]) in spans(setup.subdivisions).enumerate() {
        let mut record = |tool_member, obstacle, moving_body, evidence| {
            if let Some(evidence) = evidence {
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
        };
        let part_span = motion.at(span);
        let part_samples = [motion.at(from), motion.at(to)];
        let count = if cutting { 1 } else { 2 };
        for shape in &stock_tool {
            record(
                Some(shape.member),
                Obstacle::Stock,
                None,
                tool_grid(
                    shape,
                    &next_stock,
                    part_span,
                    &part_samples[..count],
                    cut_end.filter(|_| shape.member == ToolMember::Cutter),
                ),
            );
        }
        for shape in &full_tool {
            record(
                Some(shape.member),
                Obstacle::Target,
                None,
                tool_grid(shape, setup.target, part_span, &part_samples, None),
            );
        }
        for (i, body) in setup.bodies.iter().enumerate() {
            let obstacle = || Obstacle::Body(body.id.to_owned());
            let body_bounds = bounds(body);
            let tool_span = motion.tool_at(body.frame, span);
            let tool_samples = [
                motion.tool_at(body.frame, from),
                motion.tool_at(body.frame, to),
            ];
            for shape in &full_tool {
                let mut splits = MAX_TOOL_BODY_SPLITS;
                let evidence = tool_body(shape, body_bounds, tool_span, &tool_samples, &mut splits);
                record(Some(shape.member), obstacle(), None, evidence);
            }
            let samples = [from, to];
            for (material, grid, times) in [
                (Obstacle::Stock, &next_stock, &samples[..count]),
                (Obstacle::Target, setup.target, &samples[..]),
            ] {
                if match material {
                    Obstacle::Stock => body.allow_stock_contact,
                    Obstacle::Target => clear_of_target_interior(body, grid),
                    Obstacle::Body(_) => false,
                } {
                    continue;
                }
                record(
                    None,
                    material,
                    Some(body.id.to_owned()),
                    body_grid(motion, body, grid, [span, from, to], times),
                );
            }
            for other in &setup.bodies[i + 1..] {
                if !setup
                    .allowed_contacts
                    .iter()
                    .any(|&pair| pair == (body.id, other.id) || pair == (other.id, body.id))
                {
                    record(
                        None,
                        Obstacle::Body(other.id.to_owned()),
                        Some(body.id.to_owned()),
                        body_pair(motion, body, other, [span, from, to]),
                    );
                }
            }
        }
        if let Some(cutter) = &cutter {
            next_stock.subtract(cutter, part_span, part_samples[0], part_samples[1]);
        }
    }
    (contacts, next_stock)
}
