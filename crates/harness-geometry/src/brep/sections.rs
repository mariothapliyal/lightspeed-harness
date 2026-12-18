//! Thin walls and floors: material between opposed flat faces, found
//! column by column across a grid laid over the faces of one direction.

use std::collections::BTreeMap;

use harness_core::geometry::{SectionKind, ThinSection};
use harness_core::Digest;

use super::{canonical_direction, in_plane_axes, polygon, tidy, Model, Surface};
use crate::vector::{add, dot, scale, Vec3};

/// A section counts as thin when its governing span is at least this many thicknesses.
const SLENDER: f64 = 3.0;
/// Sections at most this thick are reported whatever their size.
const ALWAYS_THIN_MM: f64 = 1.0;
/// Grid lines per axis; finer outlines are sampled on a uniform grid instead.
const MAX_LINES: usize = 129;
/// Fewest cells across the faces of one direction, so slanted edges are sampled.
const MIN_CELLS: usize = 32;
/// Rectangles taken from one connected piece of material.
const MAX_PIECES: usize = 16;
/// Thicknesses joined into one piece differ by at most this factor: a shallow
/// groove, not a blind hole or a step.
const JOIN_RATIO: f64 = 1.5;
/// A narrow strip is also joined to material up to this many times its thickness
/// that shares a face with it: the web under a deep groove is the floor's weak line.
const GROOVE_RATIO: f64 = 4.0;

/// A flat face of the solid in any direction, to find edges held by material
/// that is not parallel to a section, such as the round base a wall stands on.
struct Plane {
    outward: Vec3,
    offset: f64,
    u: Vec3,
    v: Vec3,
    loops_2d: Vec<Vec<[f64; 2]>>,
    low: [f64; 2],
    high: [f64; 2],
}

/// The faces of one direction, gridded, and the solid they belong to.
struct Class<'a> {
    grid: Grid,
    direction: Vec3,
    u: Vec3,
    v: Vec3,
    tol: f64,
    planes: &'a [Plane],
}

struct Flat {
    /// Whether the outward normal is the class direction.
    up: bool,
    height: f64,
    loops_2d: Vec<Vec<[f64; 2]>>,
    low: [f64; 2],
    high: [f64; 2],
}

#[derive(Clone, Copy)]
struct Interval {
    bottom: f64,
    top: f64,
}

impl Interval {
    fn thickness(self) -> f64 {
        self.top - self.bottom
    }
}

/// A face's outward normal, height along its class direction and outline.
type Entry = (Vec3, f64, Vec<Vec<Vec3>>);

fn project_loops(
    loops: &[Vec<Vec3>],
    u: Vec3,
    v: Vec3,
) -> (Vec<Vec<[f64; 2]>>, [f64; 2], [f64; 2]) {
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    let projected = loops
        .iter()
        .map(|ring| {
            ring.iter()
                .map(|&p| {
                    let x = dot(p, u);
                    let y = dot(p, v);
                    low[0] = low[0].min(x);
                    high[0] = high[0].max(x);
                    low[1] = low[1].min(y);
                    high[1] = high[1].max(y);
                    [x, y]
                })
                .collect()
        })
        .collect();
    (projected, low, high)
}

fn contains_2d(loops: &[Vec<[f64; 2]>], point: [f64; 2]) -> bool {
    let mut inside = false;
    let px = point[0];
    let py = point[1];
    for ring in loops {
        let n = ring.len();
        if n < 2 {
            continue;
        }
        let mut prev = ring[n - 1];
        for &cur in ring {
            let (ax, ay) = (prev[0], prev[1]);
            let (bx, by) = (cur[0], cur[1]);
            if (ay > py) != (by > py) && px < ax + (py - ay) * (bx - ax) / (by - ay) {
                inside = !inside;
            }
            prev = cur;
        }
    }
    inside
}

pub(super) fn thin_sections(model: &Model) -> Vec<ThinSection> {
    let mut found = BTreeMap::new();
    for faces in &model.solids {
        let mut classes: Vec<(Vec3, Vec<Entry>)> = Vec::new();
        let mut planes = Vec::new();
        for face in faces {
            let Surface::Plane { frame } = &face.surface else {
                continue;
            };
            let outward = scale(frame.axis, if face.same_sense { 1.0 } else { -1.0 });
            let loops: Vec<Vec<Vec3>> = face
                .loops
                .iter()
                .map(|steps| polygon(steps))
                .filter(|ring| ring.len() >= 3)
                .collect();
            if loops.is_empty() {
                continue;
            }
            let (u, v) = in_plane_axes(outward);
            let (loops_2d, low, high) = project_loops(&loops, u, v);
            planes.push(Plane {
                outward,
                offset: dot(frame.origin, outward),
                u,
                v,
                loops_2d,
                low,
                high,
            });
            if !(outward[2].abs() > 1.0 - 1e-9 || outward[2].abs() < 1e-9) {
                continue;
            }
            let direction = canonical_direction(outward);
            let entry = (outward, dot(frame.origin, direction), loops);
            match classes
                .iter_mut()
                .find(|(d, _)| dot(*d, direction) > 1.0 - 1e-9)
            {
                Some((_, list)) => list.push(entry),
                None => classes.push((direction, vec![entry])),
            }
        }
        for (direction, entries) in classes {
            let (u, v) = in_plane_axes(direction);
            let flats: Vec<Flat> = entries
                .into_iter()
                .map(|(outward, height, loops)| {
                    let (loops_2d, low, high) = project_loops(&loops, u, v);
                    Flat {
                        up: dot(outward, direction) > 0.0,
                        height,
                        loops_2d,
                        low,
                        high,
                    }
                })
                .collect();
            for section in direction_sections(direction, u, v, &flats, &planes) {
                found.entry(section.id.clone()).or_insert(section);
            }
        }
    }
    found.into_values().collect()
}

/// Grid lines along one axis (`coord`: 0 for u, 1 for v): every outline corner,
/// at least [`MIN_CELLS`] across.
fn lines(flats: &[Flat], coord: usize, tol: f64) -> Vec<f64> {
    let mut values: Vec<f64> = flats
        .iter()
        .flat_map(|f| f.loops_2d.iter().flatten())
        .map(|p| p[coord])
        .collect();
    values.sort_by(f64::total_cmp);
    values.dedup_by(|a, b| (*a - *b).abs() <= tol);
    spread(values)
}

/// Thins sorted lines to at most [`MAX_LINES`], keeping isolated ones (the
/// edges of a narrow lip) and dropping crowded ones (an arc's chords), then
/// splits wide gaps so a slanted edge never meets a cell only at its centre.
pub(super) fn spread(values: Vec<f64>) -> Vec<f64> {
    let (Some(&first), Some(&last)) = (values.first(), values.last()) else {
        return values;
    };
    let span = last - first;
    let mut kept = values;
    if kept.len() > MAX_LINES {
        let gap = span / (MAX_LINES - 1) as f64;
        let mut thinned: Vec<f64> = Vec::with_capacity(MAX_LINES);
        for x in kept {
            if thinned.last().is_none_or(|&k| x - k >= gap) {
                thinned.push(x);
            }
        }
        if thinned.last() != Some(&last) {
            if thinned.len() > 1 {
                thinned.pop();
            }
            thinned.push(last);
        }
        kept = thinned;
    }
    let step = span / MIN_CELLS as f64;
    let parts = |w: &[f64]| ((w[1] - w[0]) / step).ceil().max(1.0) as usize;
    if step > 0.0 && kept.windows(2).map(parts).sum::<usize>() < MAX_LINES {
        let mut fine = vec![first];
        for w in kept.windows(2) {
            let n = parts(w);
            fine.extend((1..=n).map(|k| {
                if k == n {
                    w[1]
                } else {
                    w[0] + (w[1] - w[0]) * k as f64 / n as f64
                }
            }));
        }
        kept = fine;
    }
    kept
}

struct Grid {
    us: Vec<f64>,
    vs: Vec<f64>,
    /// Material intervals of each cell, `i * nv + j`.
    cells: Vec<Vec<Interval>>,
}

impl Grid {
    fn nu(&self) -> usize {
        self.us.len() - 1
    }

    fn nv(&self) -> usize {
        self.vs.len() - 1
    }

    fn centre(&self, i: usize, j: usize) -> [f64; 2] {
        [
            0.5 * (self.us[i] + self.us[i + 1]),
            0.5 * (self.vs[j] + self.vs[j + 1]),
        ]
    }
}

fn direction_sections(
    direction: Vec3,
    u: Vec3,
    v: Vec3,
    flats: &[Flat],
    planes: &[Plane],
) -> Vec<ThinSection> {
    let extent = flats
        .iter()
        .map(|f| (f.high[0] - f.low[0]).max(f.high[1] - f.low[1]))
        .fold(1.0, f64::max);
    let tol = 1e-7 * extent;
    let (us, vs) = (lines(flats, 0, tol), lines(flats, 1, tol));
    if us.len() < 2 || vs.len() < 2 {
        return Vec::new();
    }
    let nu = us.len() - 1;
    let nv = vs.len() - 1;
    let u_centres: Vec<f64> = (0..nu).map(|i| 0.5 * (us[i] + us[i + 1])).collect();
    let v_centres: Vec<f64> = (0..nv).map(|j| 0.5 * (vs[j] + vs[j + 1])).collect();
    let mut cell_hits: Vec<Vec<(f64, bool)>> = vec![Vec::new(); nu * nv];
    for f in flats {
        let i0 = u_centres.partition_point(|&c| c < f.low[0]);
        let i1 = u_centres.partition_point(|&c| c <= f.high[0]);
        let j0 = v_centres.partition_point(|&c| c < f.low[1]);
        let j1 = v_centres.partition_point(|&c| c <= f.high[1]);
        for (i, &cu) in u_centres.iter().enumerate().take(i1).skip(i0) {
            let row = i * nv;
            for (j, &cv) in v_centres.iter().enumerate().take(j1).skip(j0) {
                if contains_2d(&f.loops_2d, [cu, cv]) {
                    cell_hits[row + j].push((f.height, f.up));
                }
            }
        }
    }
    let mut grid = Grid {
        cells: vec![Vec::new(); nu * nv],
        us,
        vs,
    };
    for (idx, mut hits) in cell_hits.into_iter().enumerate() {
        if hits.is_empty() {
            continue;
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut bottom = None;
        for (height, up) in hits {
            if !up {
                bottom = Some(height);
            } else if let Some(b) = bottom.take() {
                if height - b > tol {
                    grid.cells[idx].push(Interval {
                        bottom: b,
                        top: height,
                    });
                }
            }
        }
    }
    let pieces = components(&grid, tol);
    let class = Class {
        grid,
        direction,
        u,
        v,
        tol,
        planes,
    };
    let mut sections = Vec::new();
    for component in pieces {
        sections.extend(component_sections(&class, &component));
    }
    sections
}

/// Overlapping material on one face plane, the thicker at most `ratio` times the thinner.
fn shares(a: Interval, b: Interval, tol: f64, ratio: f64) -> bool {
    let (ta, tb) = (a.thickness(), b.thickness());
    a.bottom < b.top - tol
        && b.bottom < a.top - tol
        && ((a.bottom - b.bottom).abs() <= tol || (a.top - b.top).abs() <= tol)
        && ta.max(tb) <= ratio * ta.min(tb)
}

/// Connected pieces of material, each as the interval it has in each of its cells.
fn components(grid: &Grid, tol: f64) -> Vec<BTreeMap<(usize, usize), Interval>> {
    let nv = grid.nv();
    let mut nodes = Vec::new();
    let mut first = Vec::with_capacity(grid.cells.len() + 1);
    for (index, cell) in grid.cells.iter().enumerate() {
        first.push(nodes.len());
        for &interval in cell {
            nodes.push((index / nv, index % nv, interval));
        }
    }
    first.push(nodes.len());
    let mut parent: Vec<usize> = (0..nodes.len()).collect();
    fn root(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    fn join(parent: &mut [usize], a: usize, b: usize) {
        let (ra, rb) = (root(parent, a), root(parent, b));
        parent[ra.max(rb)] = ra.min(rb);
    }
    let mut touching = Vec::new();
    for (a, &(i, j, _)) in nodes.iter().enumerate() {
        for (ni, nj) in [(i + 1, j), (i, j + 1)] {
            if ni >= grid.nu() || nj >= nv {
                continue;
            }
            let cell = ni * nv + nj;
            touching.extend((first[cell]..first[cell + 1]).map(|b| (a, b)));
        }
    }
    for &(a, b) in &touching {
        if shares(nodes[a].2, nodes[b].2, tol, JOIN_RATIO) {
            join(&mut parent, a, b);
        }
    }
    // Long strips too narrow to bend on their own, such as the web under a groove,
    // from each piece's (low i, high i, low j, high j, thinnest).
    let mut extents: BTreeMap<usize, (usize, usize, usize, usize, f64)> = BTreeMap::new();
    for (index, &(i, j, interval)) in nodes.iter().enumerate() {
        let r = root(&mut parent, index);
        let e = extents
            .entry(r)
            .or_insert((i, i, j, j, interval.thickness()));
        *e = (
            e.0.min(i),
            e.1.max(i),
            e.2.min(j),
            e.3.max(j),
            e.4.min(interval.thickness()),
        );
    }
    let narrow: Vec<bool> = (0..nodes.len())
        .map(|index| {
            let r = root(&mut parent, index);
            extents.get(&r).is_some_and(|&(i0, i1, j0, j1, t)| {
                let sides = [grid.us[i1 + 1] - grid.us[i0], grid.vs[j1 + 1] - grid.vs[j0]];
                let (along, across) = (sides[0].max(sides[1]), sides[0].min(sides[1]));
                across < SLENDER * t && along >= SLENDER * across
            })
        })
        .collect();
    for &(a, b) in &touching {
        let (ia, ib) = (nodes[a].2, nodes[b].2);
        let thinner = if ia.thickness() <= ib.thickness() {
            a
        } else {
            b
        };
        if narrow[thinner] && shares(ia, ib, tol, GROOVE_RATIO) {
            join(&mut parent, a, b);
        }
    }
    let mut groups: BTreeMap<usize, BTreeMap<(usize, usize), Interval>> = BTreeMap::new();
    for (index, &(i, j, interval)) in nodes.iter().enumerate() {
        let r = root(&mut parent, index);
        groups
            .entry(r)
            .or_default()
            .entry((i, j))
            .or_insert(interval);
    }
    groups.into_values().collect()
}

fn component_sections(
    class: &Class,
    material: &BTreeMap<(usize, usize), Interval>,
) -> Vec<ThinSection> {
    let grid = &class.grid;
    let Some((i_low, i_high, j_low, j_high)) = material.keys().fold(None, |acc, &(i, j)| {
        Some(match acc {
            None => (i, i, j, j),
            Some((a, b, c, d)) => (i.min(a), i.max(b), j.min(c), j.max(d)),
        })
    }) else {
        return Vec::new();
    };
    let (w, h) = (i_high - i_low + 1, j_high - j_low + 1);
    let at = |i: usize, j: usize| (i - i_low) * h + (j - j_low);
    let width = |i: usize| grid.us[i + 1] - grid.us[i];
    let depth = |j: usize| grid.vs[j + 1] - grid.vs[j];
    let mut usable = vec![false; w * h];
    for &(i, j) in material.keys() {
        usable[at(i, j)] = true;
    }
    fill_small_holes(
        &mut usable,
        w,
        h,
        |i| width(i + i_low),
        |j| depth(j + j_low),
    );
    let whole = usable.clone();
    let total: f64 = (0..w)
        .flat_map(|i| (0..h).map(move |j| (i, j)))
        .filter(|&(i, j)| usable[i * h + j])
        .map(|(i, j)| width(i + i_low) * depth(j + j_low))
        .sum();
    let mut sections: Vec<(ThinSection, [usize; 4])> = Vec::new();
    for _ in 0..MAX_PIECES {
        let Some((a0, a1, b0, b1, area)) =
            largest_rectangle(&usable, w, h, |i| width(i + i_low), |j| depth(j + j_low))
        else {
            break;
        };
        if area < 0.005 * total {
            break;
        }
        let piece = Piece {
            material,
            whole: &whole,
            open: usable.clone(),
            low: (i_low, j_low),
            size: (w, h),
        };
        for i in a0..=a1 {
            for j in b0..=b1 {
                usable[i * h + j] = false;
            }
        }
        let (i0, i1, j0, j1) = (a0 + i_low, a1 + i_low, b0 + j_low, b1 + j_low);
        let Some((section, reach)) = rectangle_section(class, &piece, (i0, i1, j0, j1)) else {
            continue;
        };
        // A sliver whose reach lies inside a larger piece's, no thinner, is that piece again.
        let inside = sections.iter().any(|(kept, r)| {
            r[0] <= reach[0]
                && reach[1] <= r[1]
                && r[2] <= reach[2]
                && reach[3] <= r[3]
                && section.thickness_mm >= kept.thickness_mm - class.tol
        });
        if !inside {
            sections.push((section, reach));
        }
    }
    sections.into_iter().map(|(section, _)| section).collect()
}

/// One connected piece of material: its interval in each cell, the cells it
/// covers once small holes are filled, and those no larger rectangle has taken,
/// over the box from `low` of `size` cells.
struct Piece<'a> {
    material: &'a BTreeMap<(usize, usize), Interval>,
    whole: &'a [bool],
    open: Vec<bool>,
    low: (usize, usize),
    size: (usize, usize),
}

impl Piece<'_> {
    fn index(&self, i: usize, j: usize) -> Option<usize> {
        let (i_low, j_low) = self.low;
        let (w, h) = self.size;
        (i >= i_low && j >= j_low && i - i_low < w && j - j_low < h)
            .then(|| (i - i_low) * h + (j - j_low))
    }

    /// Not yet taken by a larger rectangle, so this one reaches over it.
    fn covers(&self, i: usize, j: usize) -> bool {
        self.index(i, j).is_some_and(|k| self.open[k])
    }

    /// Taken by a larger rectangle of the same piece, which holds this one.
    fn taken(&self, i: usize, j: usize) -> bool {
        self.index(i, j)
            .is_some_and(|k| self.whole[k] && !self.open[k])
    }

    /// The first and last cell of the piece's run through (i, j) along u.
    fn run_u(&self, i: usize, j: usize) -> (usize, usize) {
        let (mut first, mut last) = (i, i);
        while first > 0 && self.covers(first - 1, j) {
            first -= 1;
        }
        while self.covers(last + 1, j) {
            last += 1;
        }
        (first, last)
    }

    fn run_v(&self, i: usize, j: usize) -> (usize, usize) {
        let (mut first, mut last) = (j, j);
        while first > 0 && self.covers(i, first - 1) {
            first -= 1;
        }
        while self.covers(i, last + 1) {
            last += 1;
        }
        (first, last)
    }
}

/// Whether a flat face of another direction carries the edge at `point`: one
/// facing back across it, on the edge's plane, just past the section's faces,
/// so a narrow shoulder still holds it.
fn held_across(class: &Class, point: Vec3, outward: Vec3, beside: [f64; 2]) -> bool {
    let reach = 1e3 * class.tol;
    class.planes.iter().any(|plane| {
        dot(plane.outward, outward) < -1.0 + 1e-6
            && (dot(point, plane.outward) - plane.offset).abs() <= reach
            && beside.into_iter().any(|offset| {
                let probe = add(point, scale(class.direction, offset));
                let p = [dot(probe, plane.u), dot(probe, plane.v)];
                p[0] >= plane.low[0]
                    && p[0] <= plane.high[0]
                    && p[1] >= plane.low[1]
                    && p[1] <= plane.high[1]
                    && contains_2d(&plane.loops_2d, p)
            })
    })
}

/// Fills enclosed gaps much smaller than the piece around them, such as a bolt hole in a plate.
fn fill_small_holes(
    usable: &mut [bool],
    w: usize,
    h: usize,
    width: impl Fn(usize) -> f64,
    depth: impl Fn(usize) -> f64,
) {
    let full_u: f64 = (0..w).map(&width).sum();
    let full_v: f64 = (0..h).map(&depth).sum();
    let limit = 0.5 * full_u.min(full_v);
    let mut region = vec![usize::MAX; w * h];
    let mut next = 0;
    for start in 0..w * h {
        if usable[start] || region[start] != usize::MAX {
            continue;
        }
        let mut stack = vec![start];
        let mut members = Vec::new();
        let mut open = false;
        region[start] = next;
        while let Some(cell) = stack.pop() {
            members.push(cell);
            let (i, j) = (cell / h, cell % h);
            if i == 0 || j == 0 || i == w - 1 || j == h - 1 {
                open = true;
            }
            let neighbours = [
                (i > 0).then(|| cell - h),
                (i + 1 < w).then(|| cell + h),
                (j > 0).then(|| cell - 1),
                (j + 1 < h).then(|| cell + 1),
            ];
            for n in neighbours.into_iter().flatten() {
                if !usable[n] && region[n] == usize::MAX {
                    region[n] = next;
                    stack.push(n);
                }
            }
        }
        next += 1;
        if open {
            continue;
        }
        let (mut lo_i, mut hi_i, mut lo_j, mut hi_j) = (w, 0, h, 0);
        for &cell in &members {
            let (i, j) = (cell / h, cell % h);
            (lo_i, hi_i, lo_j, hi_j) = (lo_i.min(i), hi_i.max(i), lo_j.min(j), hi_j.max(j));
        }
        let span_u: f64 = (lo_i..=hi_i).map(&width).sum();
        let span_v: f64 = (lo_j..=hi_j).map(&depth).sum();
        if span_u.max(span_v) < limit {
            for cell in members {
                usable[cell] = true;
            }
        }
    }
}

/// The usable rectangle of cells with the largest area: (i0, i1, j0, j1, area).
/// Exact O(w * h) monotone-stack histogram algorithm over weighted row widths
/// and column depths.
fn largest_rectangle(
    usable: &[bool],
    w: usize,
    h: usize,
    width: impl Fn(usize) -> f64,
    depth: impl Fn(usize) -> f64,
) -> Option<(usize, usize, usize, usize, f64)> {
    if w == 0 || h == 0 {
        return None;
    }
    let mut pre_u = Vec::with_capacity(w + 1);
    pre_u.push(0.0);
    for i in 0..w {
        pre_u.push(pre_u[i] + width(i));
    }
    let mut pre_v = Vec::with_capacity(h + 1);
    pre_v.push(0.0);
    for j in 0..h {
        pre_v.push(pre_v[j] + depth(j));
    }

    let mut top_row = vec![usize::MAX; h];
    let mut stack: Vec<(usize, usize)> = Vec::with_capacity(h);
    let mut best: Option<(usize, usize, usize, usize, f64)> = None;

    for i1 in 0..w {
        let row_offset = i1 * h;
        for (j, slot) in top_row.iter_mut().enumerate() {
            if usable[row_offset + j] {
                if *slot == usize::MAX {
                    *slot = i1;
                }
            } else {
                *slot = usize::MAX;
            }
        }
        stack.clear();
        for j in 0..=h {
            let cur_top = if j < h { top_row[j] } else { usize::MAX };
            let mut start_j = j;
            while let Some(&(prev_j, prev_top)) = stack.last() {
                if prev_top < cur_top {
                    stack.pop();
                    let span_u = pre_u[i1 + 1] - pre_u[prev_top];
                    let span_v = pre_v[j] - pre_v[prev_j];
                    let area = span_u * span_v;
                    let candidate = (prev_top, i1, prev_j, j - 1, area);
                    let better = match best {
                        None => true,
                        Some(b) => {
                            if area > b.4 * (1.0 + 1e-12) {
                                true
                            } else if b.4 <= area * (1.0 + 1e-12) {
                                (candidate.0, candidate.1, candidate.2) < (b.0, b.1, b.2)
                            } else {
                                false
                            }
                        }
                    };
                    if better {
                        best = Some(candidate);
                    }
                    start_j = prev_j;
                } else {
                    break;
                }
            }
            if cur_top != usize::MAX && stack.last().is_none_or(|&(_, t)| t > cur_top) {
                stack.push((start_j, cur_top));
            }
        }
    }
    best
}

/// A rectangle of a piece as a section, with how far the piece reaches through
/// its middle, which sets its spans, as cells (first u, last u, first v, last v).
fn rectangle_section(
    class: &Class,
    piece: &Piece,
    (i0, i1, j0, j1): (usize, usize, usize, usize),
) -> Option<(ThinSection, [usize; 4])> {
    let (grid, direction, u, v, tol) = (&class.grid, class.direction, class.u, class.v, class.tol);
    let middle = [
        0.5 * (grid.us[i0] + grid.us[i1 + 1]),
        0.5 * (grid.vs[j0] + grid.vs[j1 + 1]),
    ];
    let mut thickness = f64::INFINITY;
    let (mut lowest, mut highest) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut nearest: Option<([f64; 2], Interval, f64)> = None;
    let mut thinnest: Option<Interval> = None;
    for i in i0..=i1 {
        for j in j0..=j1 {
            let Some(&interval) = piece.material.get(&(i, j)) else {
                continue;
            };
            if interval.thickness() < thickness {
                thickness = interval.thickness();
                thinnest = Some(interval);
            }
            lowest = lowest.min(interval.bottom);
            highest = highest.max(interval.top);
            let c = grid.centre(i, j);
            let inside = (grid.us[i]..=grid.us[i + 1]).contains(&middle[0])
                && (grid.vs[j]..=grid.vs[j + 1]).contains(&middle[1]);
            let away = if inside {
                0.0
            } else {
                (c[0] - middle[0]).hypot(c[1] - middle[1])
            };
            if nearest.is_none_or(|n| away < n.2) {
                nearest = Some((if inside { middle } else { c }, interval, away));
            }
        }
    }
    let (site, interval, _) = nearest?;
    // Where the site is thicker than the web under a groove, the section sits on
    // the face they share, so a face lies half its thickness either side of it.
    let mid = match thinnest {
        Some(web) if interval.thickness() > thickness + tol => {
            if (web.bottom - interval.bottom).abs() <= tol {
                interval.bottom + 0.5 * thickness
            } else {
                interval.top - 0.5 * thickness
            }
        }
        _ => 0.5 * (interval.bottom + interval.top),
    };
    let nv = grid.nv();
    let solid = |i: usize, j: usize| {
        piece.taken(i, j)
            || (piece.index(i, j).is_none_or(|k| !piece.whole[k])
                && grid.cells[i * nv + j]
                    .iter()
                    .any(|m| m.bottom < highest - tol && lowest < m.top - tol))
    };
    // The piece reaches past the rectangle through its middle row and column:
    // the full width of a round floor or a slanted gusset, not the rectangle inside it.
    let im = (i0..=i1)
        .find(|&i| grid.us[i + 1] >= middle[0])
        .unwrap_or(i1);
    let jm = (j0..=j1)
        .find(|&j| grid.vs[j + 1] >= middle[1])
        .unwrap_or(j1);
    let (u_first, u_last) = piece.run_u(i0, jm);
    let (u_first, u_last) = (u_first, piece.run_u(i1, jm).1.max(u_last));
    let (v_first, v_last) = piece.run_v(im, j0);
    let (v_first, v_last) = (v_first, piece.run_v(im, j1).1.max(v_last));
    let at = |x: f64, y: f64| add(scale(direction, mid), add(scale(u, x), scale(v, y)));
    // Just past the section's outermost faces, which a thicker foot puts further out than the web.
    let beside = [
        highest - mid + 0.1 * thickness,
        lowest - mid - 0.1 * thickness,
    ];
    let across = |point: Vec3, outward: Vec3| held_across(class, point, outward, beside);
    // An edge is held where other material carries on past it, in this direction
    // or across it, or a larger rectangle of the same piece does.
    let attached = [
        [
            (j0..=j1).any(|j| {
                let first = piece.run_u(i0, j).0;
                first > 0 && solid(first - 1, j)
            }) || across(at(grid.us[u_first], middle[1]), scale(u, -1.0)),
            (j0..=j1).any(|j| {
                let last = piece.run_u(i1, j).1;
                last + 1 < grid.nu() && solid(last + 1, j)
            }) || across(at(grid.us[u_last + 1], middle[1]), u),
        ],
        [
            (i0..=i1).any(|i| {
                let first = piece.run_v(i, j0).0;
                first > 0 && solid(i, first - 1)
            }) || across(at(middle[0], grid.vs[v_first]), scale(v, -1.0)),
            (i0..=i1).any(|i| {
                let last = piece.run_v(i, j1).1;
                last + 1 < nv && solid(i, last + 1)
            }) || across(at(middle[0], grid.vs[v_last + 1]), v),
        ],
    ];
    let spans = [
        grid.us[u_last + 1] - grid.us[u_first],
        grid.vs[v_last + 1] - grid.vs[v_first],
    ];
    let held = attached.map(|ends| ends[0] || ends[1]);
    // Held along one direction only, a piece bends away from its holds, like a
    // fin or a strut between two bodies. Held nowhere, a bar slender across both
    // its sides is measured along its length, and anything else as a plate.
    let governing = match held {
        [true, false] => spans[0],
        [false, true] => spans[1],
        [false, false] => {
            let (long, short) = (spans[0].max(spans[1]), spans[0].min(spans[1]));
            if long >= SLENDER * short.max(thickness) {
                long
            } else {
                short
            }
        }
        [true, true] => spans[0].min(spans[1]),
    };
    if SLENDER * thickness > governing && thickness > ALWAYS_THIN_MM {
        return None;
    }
    let centre = add(
        scale(direction, mid),
        add(scale(u, site[0]), scale(v, site[1])),
    );
    // The middle of the reach, which the spans are centred on.
    let reach_middle = add(
        scale(direction, mid),
        add(
            scale(u, 0.5 * (grid.us[u_first] + grid.us[u_last + 1])),
            scale(v, 0.5 * (grid.vs[v_first] + grid.vs[v_last + 1])),
        ),
    );
    let order = if spans[0] >= spans[1] { [0, 1] } else { [1, 0] };
    let axes = [u, v];
    let kind = if direction[2].abs() > 0.5 {
        SectionKind::Floor
    } else {
        SectionKind::Wall
    };
    let name = match kind {
        SectionKind::Wall => "wall",
        SectionKind::Floor => "floor",
    };
    let normal = direction.map(|c| c + 0.0);
    let key = format!(
        "{name}|{}|{},{},{}|{},{},{}|{},{}",
        tidy(thickness),
        tidy(centre[0]),
        tidy(centre[1]),
        tidy(centre[2]),
        tidy(normal[0]),
        tidy(normal[1]),
        tidy(normal[2]),
        tidy(spans[order[0]]),
        tidy(spans[order[1]]),
    );
    let section = ThinSection {
        id: format!("{name}-{}", &Digest::of(key.as_bytes()).as_str()[..8]),
        kind,
        thickness_mm: thickness,
        span_mm: [spans[order[0]], spans[order[1]]],
        centre_mm: centre,
        normal,
        span_directions: [
            axes[order[0]].map(|c| c + 0.0),
            axes[order[1]].map(|c| c + 0.0),
        ],
        attached: [attached[order[0]], attached[order[1]]],
        middle_mm: Some(reach_middle.map(|c| c + 0.0)),
    };
    Some((section, [u_first, u_last, v_first, v_last]))
}

#[cfg(test)]
mod tests {
    use super::largest_rectangle;

    fn brute_force_largest_rectangle(
        usable: &[bool],
        w: usize,
        h: usize,
        width: impl Fn(usize) -> f64,
        depth: impl Fn(usize) -> f64,
    ) -> Option<(usize, usize, usize, usize, f64)> {
        let mut best: Option<(usize, usize, usize, usize, f64)> = None;
        for i0 in 0..w {
            let mut open = vec![true; h];
            let mut span_u = 0.0;
            for i1 in i0..w {
                span_u += width(i1);
                let mut run_start = None;
                let mut span_v = 0.0;
                for j in 0..h {
                    open[j] = open[j] && usable[i1 * h + j];
                    if open[j] {
                        let start = *run_start.get_or_insert(j);
                        span_v += depth(j);
                        let area = span_u * span_v;
                        if best.is_none_or(|b| area > b.4) {
                            best = Some((i0, i1, start, j, area));
                        }
                    } else {
                        run_start = None;
                        span_v = 0.0;
                    }
                }
            }
        }
        best
    }

    #[test]
    fn monotone_stack_largest_rectangle_matches_brute_force() {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for case in 0..64 {
            let w = 1 + (next() as usize % 14);
            let h = 1 + (next() as usize % 14);
            let widths: Vec<f64> = (0..w).map(|_| 0.25 + (next() % 20) as f64 * 0.37).collect();
            let depths: Vec<f64> = (0..h).map(|_| 0.25 + (next() % 20) as f64 * 0.41).collect();
            let density = match case % 4 {
                0 => 20,
                1 => 50,
                2 => 80,
                _ => 100,
            };
            let usable: Vec<bool> = (0..w * h).map(|_| (next() % 100) < density).collect();

            let fast = largest_rectangle(&usable, w, h, |i| widths[i], |j| depths[j]);
            let slow = brute_force_largest_rectangle(&usable, w, h, |i| widths[i], |j| depths[j]);
            match (fast, slow) {
                (None, None) => {}
                (Some((a0, a1, b0, b1, fa)), Some((_, _, _, _, sa))) => {
                    assert!(
                        (fa - sa).abs() <= 1e-9 * sa.max(1.0),
                        "case {case}: fast={fa} slow={sa}"
                    );
                    for i in a0..=a1 {
                        for j in b0..=b1 {
                            assert!(usable[i * h + j], "case {case}: cell ({i},{j}) not usable");
                        }
                    }
                }
                _ => panic!("case {case}: mismatch fast={fast:?} slow={slow:?}"),
            }
        }
    }
}
