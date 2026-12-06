//! Thin walls and floors: material between opposed flat faces, found
//! column by column across a grid laid over the faces of one direction.

use std::collections::BTreeMap;

use harness_core::geometry::{SectionKind, ThinSection};
use harness_core::Digest;

use super::{canonical_direction, contains, in_plane_axes, polygon, tidy, Model, Surface};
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

struct Flat {
    /// Whether the outward normal is the class direction.
    up: bool,
    height: f64,
    loops: Vec<Vec<Vec3>>,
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

pub(super) fn thin_sections(model: &Model) -> Vec<ThinSection> {
    let mut found = BTreeMap::new();
    for faces in &model.solids {
        let mut classes: Vec<(Vec3, Vec<Entry>)> = Vec::new();
        for face in faces {
            let Surface::Plane { frame } = &face.surface else {
                continue;
            };
            let outward = scale(frame.axis, if face.same_sense { 1.0 } else { -1.0 });
            if !(outward[2].abs() > 1.0 - 1e-9 || outward[2].abs() < 1e-9) {
                continue;
            }
            let loops: Vec<Vec<Vec3>> = face
                .loops
                .iter()
                .map(|steps| polygon(steps))
                .filter(|ring| ring.len() >= 3)
                .collect();
            if loops.is_empty() {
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
                    let (low, high) = bounds(&loops, u, v);
                    Flat {
                        up: dot(outward, direction) > 0.0,
                        height,
                        loops,
                        low,
                        high,
                    }
                })
                .collect();
            for section in direction_sections(direction, u, v, &flats) {
                found.entry(section.id.clone()).or_insert(section);
            }
        }
    }
    found.into_values().collect()
}

fn bounds(loops: &[Vec<Vec3>], u: Vec3, v: Vec3) -> ([f64; 2], [f64; 2]) {
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    for &p in loops.iter().flatten() {
        for (axis, direction) in [u, v].into_iter().enumerate() {
            let x = dot(p, direction);
            low[axis] = low[axis].min(x);
            high[axis] = high[axis].max(x);
        }
    }
    (low, high)
}

/// Grid lines along one axis: every outline corner, at least [`MIN_CELLS`] across.
fn lines(flats: &[Flat], axis: Vec3, tol: f64) -> Vec<f64> {
    let mut values: Vec<f64> = flats
        .iter()
        .flat_map(|f| f.loops.iter().flatten())
        .map(|&p| dot(p, axis))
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

fn direction_sections(direction: Vec3, u: Vec3, v: Vec3, flats: &[Flat]) -> Vec<ThinSection> {
    let extent = flats
        .iter()
        .map(|f| (f.high[0] - f.low[0]).max(f.high[1] - f.low[1]))
        .fold(1.0, f64::max);
    let tol = 1e-7 * extent;
    let (us, vs) = (lines(flats, u, tol), lines(flats, v, tol));
    if us.len() < 2 || vs.len() < 2 {
        return Vec::new();
    }
    let mut grid = Grid {
        cells: vec![Vec::new(); (us.len() - 1) * (vs.len() - 1)],
        us,
        vs,
    };
    let nv = grid.nv();
    for i in 0..grid.nu() {
        for j in 0..nv {
            let p = grid.centre(i, j);
            let mut hits: Vec<(f64, bool)> = flats
                .iter()
                .filter(|f| {
                    (0..2).all(|a| p[a] >= f.low[a] && p[a] <= f.high[a])
                        && contains(&f.loops, u, v, p)
                })
                .map(|f| (f.height, f.up))
                .collect();
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut bottom = None;
            for (height, up) in hits {
                if !up {
                    bottom = Some(height);
                } else if let Some(b) = bottom.take() {
                    if height - b > tol {
                        grid.cells[i * nv + j].push(Interval {
                            bottom: b,
                            top: height,
                        });
                    }
                }
            }
        }
    }
    let mut sections = Vec::new();
    for component in components(&grid, tol) {
        sections.extend(component_sections(&grid, &component, direction, u, v, tol));
    }
    sections
}

fn joinable(a: Interval, b: Interval, tol: f64) -> bool {
    let (ta, tb) = (a.thickness(), b.thickness());
    a.bottom < b.top - tol
        && b.bottom < a.top - tol
        && ((a.bottom - b.bottom).abs() <= tol || (a.top - b.top).abs() <= tol)
        && ta.max(tb) <= JOIN_RATIO * ta.min(tb)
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
    for a in 0..nodes.len() {
        let (i, j, interval) = nodes[a];
        for (ni, nj) in [(i + 1, j), (i, j + 1)] {
            if ni >= grid.nu() || nj >= nv {
                continue;
            }
            let cell = ni * nv + nj;
            let range = first[cell]..first[cell + 1];
            for (b, node) in nodes.iter().enumerate().take(range.end).skip(range.start) {
                if joinable(interval, node.2, tol) {
                    let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                    parent[ra.max(rb)] = ra.min(rb);
                }
            }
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
    grid: &Grid,
    material: &BTreeMap<(usize, usize), Interval>,
    direction: Vec3,
    u: Vec3,
    v: Vec3,
    tol: f64,
) -> Vec<ThinSection> {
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
    let total: f64 = (0..w)
        .flat_map(|i| (0..h).map(move |j| (i, j)))
        .filter(|&(i, j)| usable[i * h + j])
        .map(|(i, j)| width(i + i_low) * depth(j + j_low))
        .sum();
    let mut sections = Vec::new();
    for _ in 0..MAX_PIECES {
        let Some((a0, a1, b0, b1, area)) =
            largest_rectangle(&usable, w, h, |i| width(i + i_low), |j| depth(j + j_low))
        else {
            break;
        };
        if area < 0.005 * total {
            break;
        }
        for i in a0..=a1 {
            for j in b0..=b1 {
                usable[i * h + j] = false;
            }
        }
        let (i0, i1, j0, j1) = (a0 + i_low, a1 + i_low, b0 + j_low, b1 + j_low);
        if let Some(section) =
            rectangle_section(grid, material, (i0, i1, j0, j1), direction, u, v, tol)
        {
            sections.push(section);
        }
    }
    sections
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
fn largest_rectangle(
    usable: &[bool],
    w: usize,
    h: usize,
    width: impl Fn(usize) -> f64,
    depth: impl Fn(usize) -> f64,
) -> Option<(usize, usize, usize, usize, f64)> {
    let mut best: Option<(usize, usize, usize, usize, f64)> = None;
    for i0 in 0..w {
        let mut columns = vec![true; h];
        let mut span_u = 0.0;
        for i1 in i0..w {
            span_u += width(i1);
            for (j, open) in columns.iter_mut().enumerate() {
                *open = *open && usable[i1 * h + j];
            }
            let mut j = 0;
            while j < h {
                if !columns[j] {
                    j += 1;
                    continue;
                }
                let start = j;
                let mut span_v = 0.0;
                while j < h && columns[j] {
                    span_v += depth(j);
                    j += 1;
                }
                let area = span_u * span_v;
                if best.is_none_or(|b| area > b.4 * (1.0 + 1e-12)) {
                    best = Some((i0, i1, start, j - 1, area));
                }
            }
        }
    }
    best
}

fn rectangle_section(
    grid: &Grid,
    material: &BTreeMap<(usize, usize), Interval>,
    (i0, i1, j0, j1): (usize, usize, usize, usize),
    direction: Vec3,
    u: Vec3,
    v: Vec3,
    tol: f64,
) -> Option<ThinSection> {
    let middle = [
        0.5 * (grid.us[i0] + grid.us[i1 + 1]),
        0.5 * (grid.vs[j0] + grid.vs[j1 + 1]),
    ];
    let mut thickness = f64::INFINITY;
    let (mut lowest, mut highest) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut nearest: Option<([f64; 2], Interval, f64)> = None;
    for i in i0..=i1 {
        for j in j0..=j1 {
            let Some(&interval) = material.get(&(i, j)) else {
                continue;
            };
            thickness = thickness.min(interval.thickness());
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
    let nv = grid.nv();
    let solid = |i: usize, j: usize| {
        grid.cells[i * nv + j]
            .iter()
            .any(|m| m.bottom < highest - tol && lowest < m.top - tol)
    };
    let attached = [
        [
            i0 > 0 && (j0..=j1).any(|j| solid(i0 - 1, j)),
            i1 + 1 < grid.nu() && (j0..=j1).any(|j| solid(i1 + 1, j)),
        ],
        [
            j0 > 0 && (i0..=i1).any(|i| solid(i, j0 - 1)),
            j1 + 1 < nv && (i0..=i1).any(|i| solid(i, j1 + 1)),
        ],
    ];
    let spans = [grid.us[i1 + 1] - grid.us[i0], grid.vs[j1 + 1] - grid.vs[j0]];
    let held: Vec<usize> = (0..2)
        .flat_map(|axis| attached[axis].iter().filter(|&&a| a).map(move |_| axis))
        .collect();
    // A piece held along one edge only bends away from it, like a fin or a cantilever.
    let governing = match held.as_slice() {
        [axis] => spans[*axis],
        _ => spans[0].min(spans[1]),
    };
    if SLENDER * thickness > governing && thickness > ALWAYS_THIN_MM {
        return None;
    }
    let mid = 0.5 * (interval.bottom + interval.top);
    let centre = add(
        scale(direction, mid),
        add(scale(u, site[0]), scale(v, site[1])),
    );
    let rectangle_middle = add(
        scale(direction, mid),
        add(scale(u, middle[0]), scale(v, middle[1])),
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
    Some(ThinSection {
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
        middle_mm: Some(rectangle_middle.map(|c| c + 0.0)),
    })
}
