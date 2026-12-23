//! Inside corners that only a tool running along them can cut.
//!
//! Where two walls meet with air between them, a round tool that runs along
//! the corner leaves its own radius there. The corner can still be cut from
//! the side, by standing the tool on one wall and letting its edge run
//! against the other, as long as nothing faces that wall: a sharp one with a
//! square-ended tool, a fillet with one whose end has its radius. The corners
//! of a closed pocket have no such side. They are what is found here: sharp
//! ones, between two flat walls, and rounded ones, which are part of a
//! cylinder. The fillet along a pocket's floor is open upward, so it is not.
//!
//! Rays decide what is in the way, as if a tool had no width. So a corner is
//! left out when a thin tool could just reach it from the side, and the reader
//! never claims a corner is closed when it is not.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use harness_core::geometry::InsideCorner;
use harness_core::Digest;

use super::{
    blocked_cached, build_planar_polys, canonical_direction, closest_to_origin, sweep, tidy, Curve,
    Face, Frame, Model, PlanarPoly, Surface,
};
use crate::vector::{add, cross, distance, dot, scale, sub, unit, Vec3};

/// Walls that open wider than this are nearly one wall: a tool leaves no more
/// than a few hundredths of a millimetre between them.
const WIDEST_CORNER: f64 = 170.0 * PI / 180.0;
/// The most corners looked at in one solid, and the most times a ray is held
/// against a face for them. Past either the reader says so.
const MAX_CORNERS: usize = 2000;
const MAX_TESTS: usize = 200_000_000;
/// Where along a corner it is looked at from the side.
const SAMPLES: [f64; 5] = [0.02, 0.25, 0.5, 0.75, 0.98];

/// A piece of a cylinder's surface, for rays to hit.
struct Patch<'a> {
    axis: Vec3,
    origin: Vec3,
    radius: f64,
    low: f64,
    high: f64,
    /// Each arc round it: the circle, the angle it starts at and how far it goes.
    arcs: Vec<(&'a Frame, f64, f64)>,
}

impl<'a> Patch<'a> {
    fn of(face: &'a Face) -> Option<Self> {
        let Surface::Cylinder { frame, radius } = &face.surface else {
            return None;
        };
        let axis = unit(frame.axis)?;
        let steps = || face.loops.iter().flatten();
        let height = |p: Vec3| dot(sub(p, frame.origin), axis);
        let heights = || steps().flat_map(|step| [step.from, step.to]).map(height);
        let arcs = steps()
            .filter_map(|step| match &step.curve {
                Curve::Circle { frame: circle, .. } => {
                    let start = if step.with_curve { step.from } else { step.to };
                    let swept = sweep(circle, step.from, step.to, step.with_curve);
                    Some((circle, circle.angle(start), swept))
                }
                _ => None,
            })
            .collect();
        Some(Self {
            axis,
            origin: frame.origin,
            radius: *radius,
            low: heights().fold(f64::INFINITY, f64::min),
            high: heights().fold(f64::NEG_INFINITY, f64::max),
            arcs,
        })
    }

    /// Whether the ray from `from` along the unit vector `ray` meets it past `tol`.
    fn blocks(&self, from: Vec3, ray: Vec3, tol: f64) -> bool {
        let flat = |v: Vec3| sub(v, scale(self.axis, dot(v, self.axis)));
        let (p, d) = (flat(sub(from, self.origin)), flat(ray));
        let a = dot(d, d);
        if a <= 1e-18 {
            return false;
        }
        let b = dot(p, d);
        let inside = b * b - a * (dot(p, p) - self.radius * self.radius);
        if inside < 0.0 {
            return false;
        }
        [-1.0, 1.0].into_iter().any(|side| {
            let s = (-b + side * inside.sqrt()) / a;
            if s <= tol {
                return false;
            }
            let hit = add(from, scale(ray, s));
            let height = dot(sub(hit, self.origin), self.axis);
            height >= self.low - tol
                && height <= self.high + tol
                && self.arcs.iter().any(|(circle, start, swept)| {
                    (circle.angle(hit) - start).rem_euclid(TAU) <= *swept
                })
        })
    }
}

/// What a ray may hit in one solid.
struct Walls<'a> {
    flat: Vec<PlanarPoly<'a>>,
    round: Vec<Patch<'a>>,
    tol: f64,
}

impl Walls<'_> {
    fn block(&self, from: Vec3, ray: Vec3) -> bool {
        blocked_cached(&self.flat, from, ray, self.tol)
            || self
                .round
                .iter()
                .any(|patch| patch.blocks(from, ray, self.tol))
    }
}

/// A corner before it is known whether anything closes it off.
struct Candidate {
    radius: f64,
    /// The corner's line: its point nearest the origin, and its direction.
    point: Vec3,
    direction: Vec3,
    low: f64,
    high: f64,
    /// The ways a tool standing on a wall could come in: the normals of a
    /// sharp corner's two walls; for a rounded one, those of its arc at each
    /// end, where it meets a wall, and in the middle.
    sides: Vec<Vec3>,
    /// The way out of the corner, between its walls.
    out: Vec3,
    /// How far round a rounded one goes.
    swept: f64,
}

impl Candidate {
    /// The other piece of the same corner, cut in two along it or round it.
    fn continues(&self, other: &Self) -> bool {
        let size = self.radius.max(1.0);
        let along = self.low <= other.high + 1e-7 * size && other.low <= self.high + 1e-7 * size;
        along
            && (self.radius - other.radius).abs() <= 1e-9 * size
            && distance(self.point, other.point) <= 1e-7 * size
            && dot(self.direction, other.direction) > 1.0 - 1e-12
            && (self.radius > 0.0
                || self
                    .sides
                    .iter()
                    .all(|side| other.sides.iter().any(|o| dot(*side, *o) > 1.0 - 1e-9)))
    }

    /// Whether the other lies round the same part of the axis, not further along it.
    fn beside(&self, other: &Self) -> bool {
        let size = 1e-7 * self.radius.max(1.0);
        self.low < other.high - size && other.low < self.high - size
    }

    fn absorb(&mut self, other: Self) {
        if self.radius > 0.0 && self.beside(&other) {
            // The way out of an arc in two pieces is between theirs.
            let out = add(scale(self.out, self.swept), scale(other.out, other.swept));
            self.out = unit(out).unwrap_or(self.out);
            self.sides.extend(other.sides);
            self.swept += other.swept;
        }
        self.low = self.low.min(other.low);
        self.high = self.high.max(other.high);
    }

    fn at(&self, height: f64) -> Vec3 {
        add(self.point, scale(self.direction, height))
    }
}

/// The outward normal of a flat face.
fn outward(face: &Face) -> Option<Vec3> {
    let Surface::Plane { frame } = &face.surface else {
        return None;
    };
    unit(scale(frame.axis, if face.same_sense { 1.0 } else { -1.0 }))
}

/// The direction in `face`, square to its edge along `along`, that leads from
/// `at` on that edge into the face.
fn into_face(poly: &PlanarPoly<'_>, normal: Vec3, along: Vec3, at: Vec3, step: f64) -> Vec3 {
    let side = cross(normal, along);
    let p = sub(add(at, scale(side, step)), poly.frame.origin);
    let (u, v) = (dot(p, poly.frame.x), dot(p, poly.frame.y));
    let mut inside = false;
    for ring in &poly.rings {
        for (i, &(au, av)) in ring.iter().enumerate() {
            let (bu, bv) = ring[(i + 1) % ring.len()];
            if (av > v) != (bv > v) && u < au + (v - av) * (bu - au) / (bv - av) {
                inside = !inside;
            }
        }
    }
    if inside {
        side
    } else {
        scale(side, -1.0)
    }
}

/// Adds a corner, joined to any piece of it already found.
fn keep(found: &mut Vec<Candidate>, mut corner: Candidate) {
    while let Some(at) = found.iter().position(|other| other.continues(&corner)) {
        corner.absorb(found.swap_remove(at));
    }
    found.push(corner);
}

/// The corners between walls of one solid, up to one more than are looked at.
fn candidates(faces: &[Face], edges: &HashMap<u64, Vec<usize>>, near: f64) -> Vec<Candidate> {
    let polys: HashMap<usize, PlanarPoly<'_>> = faces
        .iter()
        .enumerate()
        .filter_map(|(at, face)| {
            let poly = build_planar_polys(std::slice::from_ref(face)).pop()?;
            Some((at, poly))
        })
        .collect();
    let mut found: Vec<Candidate> = Vec::new();
    for (at, face) in faces.iter().enumerate() {
        if found.len() > MAX_CORNERS {
            break;
        }
        match &face.surface {
            Surface::Plane { .. } => {
                for step in face.loops.iter().flatten() {
                    // Each edge once, from the first of its two faces.
                    let Some(&[first, second]) = edges.get(&step.edge).map(Vec::as_slice) else {
                        continue;
                    };
                    if first != at || !matches!(step.curve, Curve::Line { .. }) {
                        continue;
                    }
                    let (Some(a), Some(b), Some(pa), Some(pb), Some(along)) = (
                        outward(face),
                        faces.get(second).and_then(outward),
                        polys.get(&at),
                        polys.get(&second),
                        unit(sub(step.to, step.from)),
                    ) else {
                        continue;
                    };
                    let middle = scale(add(step.from, step.to), 0.5);
                    let ta = into_face(pa, a, along, middle, near);
                    let tb = into_face(pb, b, along, middle, near);
                    // Air lies between the walls when one leads out past the other.
                    if dot(ta, b) <= 1e-9 || dot(ta, tb) <= WIDEST_CORNER.cos() {
                        continue;
                    }
                    let Some(out) = unit(add(a, b)) else {
                        continue;
                    };
                    let direction = canonical_direction(along);
                    let point = closest_to_origin(step.from, direction);
                    let height = |p: Vec3| dot(sub(p, point), direction);
                    keep(
                        &mut found,
                        Candidate {
                            radius: 0.0,
                            point,
                            direction,
                            low: height(step.from).min(height(step.to)),
                            high: height(step.from).max(height(step.to)),
                            sides: vec![a, b],
                            out,
                            swept: 0.0,
                        },
                    );
                }
            }
            Surface::Cylinder { frame, radius } if !face.same_sense => {
                let Some(patch) = Patch::of(face) else {
                    continue;
                };
                // The arc at one end, and the way from a part of it to the axis.
                let Some((circle, start, swept)) = patch
                    .arcs
                    .iter()
                    .max_by(|a, b| a.2.total_cmp(&b.2))
                    .copied()
                else {
                    continue;
                };
                let inward = |part: f64| sub(circle.origin, circle.at(start + swept * part, 1.0));
                let direction = canonical_direction(frame.axis);
                let point = closest_to_origin(frame.origin, direction);
                let heights = [patch.low, patch.high].map(|height| {
                    dot(
                        sub(add(patch.origin, scale(patch.axis, height)), point),
                        direction,
                    )
                });
                if patch.high - patch.low <= near {
                    continue;
                }
                keep(
                    &mut found,
                    Candidate {
                        radius: *radius,
                        point,
                        direction,
                        low: heights[0].min(heights[1]),
                        high: heights[0].max(heights[1]),
                        sides: [0.0, 0.5, 1.0].map(inward).into(),
                        out: inward(0.5),
                        swept,
                    },
                );
            }
            _ => {}
        }
    }
    found
}

/// Every inside corner that only a tool along it can cut, and whether some were
/// left unlooked at because there are too many.
pub(super) fn inside_corners(
    model: &Model,
    edges: &[HashMap<u64, Vec<usize>>],
    size: f64,
) -> (Vec<InsideCorner>, bool) {
    // Far enough off the walls to miss them, near enough to be in the corner.
    let near = 1e-5 * size;
    let mut corners = Vec::new();
    let mut cut_short = false;
    for (faces, map) in model.solids.iter().zip(edges) {
        let walls = Walls {
            flat: build_planar_polys(faces),
            round: faces.iter().filter_map(Patch::of).collect(),
            tol: near / 10.0,
        };
        let mut found = candidates(faces, map, near);
        // A whole bore is a hole, not a corner.
        found.retain(|corner| corner.swept <= TAU - 1e-6);
        let mut tests_left = MAX_TESTS;
        for (looked_at, corner) in found.into_iter().enumerate() {
            let rays = SAMPLES.len() * corner.sides.len() + 2;
            let Some(left) = tests_left
                .checked_sub(rays * faces.len())
                .filter(|_| looked_at < MAX_CORNERS)
            else {
                cut_short = true;
                break;
            };
            tests_left = left;
            let depth = corner.high - corner.low;
            // A point just off the corner's walls.
            let out = corner.out;
            let off_wall = |height: f64| add(corner.at(height), scale(out, near - corner.radius));
            let open_from = |side: Vec3| {
                SAMPLES
                    .iter()
                    .all(|part| !walls.block(off_wall(corner.low + part * depth), side))
            };
            if corner.sides.iter().any(|side| open_from(*side)) {
                continue;
            }
            let middle = off_wall(corner.low + depth / 2.0);
            let open_ends =
                [-1.0, 1.0].map(|way| !walls.block(middle, scale(corner.direction, way)));
            let origin = off_wall(corner.low);
            let origin = sub(origin, scale(out, near));
            let key = format!(
                "corner|{}|{},{},{}|{},{},{}|{}",
                tidy(corner.radius),
                tidy(origin[0]),
                tidy(origin[1]),
                tidy(origin[2]),
                tidy(corner.direction[0]),
                tidy(corner.direction[1]),
                tidy(corner.direction[2]),
                tidy(depth),
            );
            let digest = Digest::of(key.as_bytes());
            corners.push(InsideCorner {
                id: format!("corner-{}", &digest.as_str()[..8]),
                radius_mm: corner.radius,
                depth_mm: depth,
                open_ends,
                origin_mm: origin,
                // Adding zero turns a negative zero into a plain one.
                direction: corner.direction.map(|v| v + 0.0),
            });
        }
    }
    corners.sort_by(|a, b| a.id.cmp(&b.id));
    (corners, cut_short)
}
