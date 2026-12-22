//! What metal the cutter meets on each move, worked out from the toolpath.
//!
//! The force, power and deflection checks need the width and depth of each
//! cut. What the job declares does not say: the outermost pass of a contour
//! meets whatever stock is there, the first pass of a face starts with the
//! cutter centred on an edge, and the stock may stand above the declared top.
//! So the planned moves are followed in order over the declared stock (its
//! outer, largest shape), and at places along each move the leading half of
//! the cutter is asked which of its points stand in metal no earlier move,
//! of this operation or one before it, has cut away.
//!
//! This is geometry on the planned path, not the simulated stock of the
//! verifier: that grid is as coarse as the job declares it, often a quarter
//! of the cutter, which is too coarse to measure a width of cut. Sizes are
//! nominal. A width is measured from the side of the cutter it reaches
//! from, so a cut in the middle of the cutter counts as wider than it is,
//! never narrower.

use std::cell::Cell;
use std::collections::HashMap;

use harness_kinematics::{stock::Stock, Vec3};

use crate::manifest::{CompiledTool, StockBlankShape};
use crate::plan::{written_alike, PlannedMove, PlannedMoveKind};

/// Lengths closer than this are the same place.
const SAME_MM: f64 = 1e-6;
/// Points of the leading half circle looked at in one place.
const LEADING_POINTS: usize = 32;
/// The places looked at along a move are this share of the radius apart.
const PLACE_SPACING: f64 = 0.2;
/// Halvings that place the edge of the metal between two of those points.
const EDGE_HALVINGS: usize = 20;
/// Places looked at along one move, at most.
const MOST_PLACES: usize = 512;
/// Points looked at under a cutter that goes straight down.
const UNDER_POINTS: usize = 200;
/// How many of those points' worth of metal can lie between them, at the
/// edges of the metal: at most 3.95 on 4000 random half planes, corners and
/// holes against 400 000 points. Added, so a share is never too small.
const UNSEEN_POINTS: usize = 4;
/// Squares along one side of the stock's plan view, at most.
const MOST_SQUARES: usize = 1024;
/// What following a move costs, for [`MetalLeft::work`]: a place looked at
/// along it, and beyond that each cut near the place; a point asked under a
/// plunge, and each cut near that. In the unit of the hub's work cap, about 4
/// ns of a release build. Fitted to twelve jobs, from a face to a pocket in
/// 0.02 mm steps, whose times came to 0.5 to 1.7 of what this gives.
const PLACE_WORK: usize = 800;
const PLACE_WORK_PER_CUT: usize = 8;
const UNDER_WORK: usize = 16;
const UNDER_WORK_PER_CUT: usize = 4;
/// Widths and depths are rounded up to this, less a fiftieth of it for the
/// error of placing an edge by halving, so 5 mm reads as 5 and not 5.0001.
const ROUND_UP_MM: f64 = 1e-4;

/// A sideways cut: how much of the cutter stands in metal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SideCut {
    /// The width of the cut, from the side of the cutter it reaches from.
    pub radial_mm: f64,
    /// The height of the metal above the tip.
    pub axial_mm: f64,
    pub move_index: usize,
}

/// A move straight down into metal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DownCut {
    /// The share of the cutter's end that stands over metal, up to 1.
    pub share: f64,
    pub feed_mm_min: f64,
    /// How far it goes down through metal, at the deepest.
    pub depth_mm: f64,
    /// Whether any of that metal is under the middle half of the cutter,
    /// where a cutter that is not centre-cutting has no edge.
    pub under_centre: bool,
    pub move_index: usize,
}

/// What one operation's moves meet.
#[derive(Debug, Clone, Default)]
pub(crate) struct MetalMet {
    /// The sideways cuts no other is both as wide and as deep as.
    pub side: Vec<SideCut>,
    /// The straight cuts down, in order.
    pub down: Vec<DownCut>,
}

impl MetalMet {
    /// The widest sideways cut's width.
    pub fn widest_mm(&self) -> Option<f64> {
        self.side.iter().map(|cut| cut.radial_mm).reduce(f64::max)
    }

    /// The deepest sideways cut's depth.
    pub fn deepest_mm(&self) -> Option<f64> {
        self.side.iter().map(|cut| cut.axial_mm).reduce(f64::max)
    }

    fn add_side(&mut self, cut: SideCut) {
        let covers =
            |a: &SideCut, b: &SideCut| a.radial_mm >= b.radial_mm && a.axial_mm >= b.axial_mm;
        if self.side.iter().any(|kept| covers(kept, &cut)) {
            return;
        }
        self.side.retain(|kept| !covers(&cut, kept));
        self.side.push(cut);
    }
}

/// Where the declared stock's outer shape begins and ends in height.
#[derive(Debug, Clone)]
enum StockHeights {
    Box {
        min: Vec3,
        max: Vec3,
    },
    /// A round bar standing along Z.
    Disc {
        x: f64,
        y: f64,
        radius: f64,
        heights: [f64; 2],
    },
}

impl StockHeights {
    fn of(shape: &StockBlankShape) -> Self {
        match shape {
            StockBlankShape::Box { outer, .. } => Self::Box {
                min: outer[0],
                max: outer[1],
            },
            StockBlankShape::RoundBar {
                origin_mm,
                axis,
                outer,
                ..
            } => {
                if axis.0.abs() < 1e-9 && axis.1.abs() < 1e-9 {
                    let ends =
                        [outer.min_axial_mm, outer.max_axial_mm].map(|a| origin_mm.2 + a * axis.2);
                    return Self::Disc {
                        x: origin_mm.0,
                        y: origin_mm.1,
                        radius: outer.radius_mm,
                        heights: [ends[0].min(ends[1]), ends[0].max(ends[1])],
                    };
                }
                // A bar lying over: the box around it, which holds more.
                // Compile has made the same box; the other is larger still.
                let far = outer.radius_mm + outer.min_axial_mm.abs().max(outer.max_axial_mm.abs());
                let far = Vec3(far, far, far);
                let [min, max] = Stock::round_bar_envelope(*origin_mm, *axis, *outer)
                    .unwrap_or([*origin_mm - far, *origin_mm + far]);
                Self::Box { min, max }
            }
        }
    }

    /// The corners of the box around the stock, seen from above.
    fn plan_box(&self) -> ((f64, f64), (f64, f64)) {
        match self {
            Self::Box { min, max } => ((min.0, min.1), (max.0, max.1)),
            Self::Disc { x, y, radius, .. } => ((x - radius, y - radius), (x + radius, y + radius)),
        }
    }

    /// The bottom and top of the metal here, or none outside the stock.
    fn at(&self, x: f64, y: f64) -> Option<[f64; 2]> {
        match self {
            Self::Box { min, max } => (x > min.0 + SAME_MM
                && x < max.0 - SAME_MM
                && y > min.1 + SAME_MM
                && y < max.1 - SAME_MM)
                .then_some([min.2, max.2]),
            Self::Disc {
                x: cx,
                y: cy,
                radius,
                heights,
            } => ((x - cx).hypot(y - cy) < radius - SAME_MM).then_some(*heights),
        }
    }
}

/// A cutter's shape as steps: within this radius it reaches down to this
/// height above its tip.
type Steps = Vec<(f64, f64)>;

fn steps(tool: &CompiledTool) -> Steps {
    const PARTS: usize = 16;
    let profile = &tool.assembly.segments()[0].profile;
    let mut out: Steps = Vec::new();
    let mut widest = -1.0;
    let mut add = |radius: f64, height: f64| {
        if radius > widest && height <= tool.assembly.cutting_length_mm() + SAME_MM {
            widest = radius;
            out.push((radius, height));
        }
    };
    for pair in profile.windows(2) {
        let [a, b] = pair else { continue };
        for part in 0..=PARTS {
            let t = part as f64 / PARTS as f64;
            add(
                a.radius_mm + (b.radius_mm - a.radius_mm) * t,
                a.z_mm + (b.z_mm - a.z_mm) * t,
            );
        }
    }
    out
}

/// A cut already made: metal over it is gone down to `z`, higher where the
/// cutter is narrower than the distance from its path.
#[derive(Debug, Clone)]
struct Swept {
    from: (f64, f64),
    to: (f64, f64),
    z: f64,
    cutter: usize,
}

impl Swept {
    fn distance(&self, x: f64, y: f64) -> f64 {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let length_sq = dx * dx + dy * dy;
        let t = if length_sq > 0.0 {
            (((x - self.from.0) * dx + (y - self.from.1) * dy) / length_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (x - self.from.0 - t * dx).hypot(y - self.from.1 - t * dy)
    }
}

/// How many places are looked at along a move, less one.
fn places(length_mm: f64, radius_mm: f64) -> usize {
    ((length_mm / (PLACE_SPACING * radius_mm)).ceil() as usize).clamp(2, MOST_PLACES)
}

/// The declared stock less every cut followed so far.
#[derive(Debug)]
pub(crate) struct MetalLeft {
    stock: StockHeights,
    /// How many decimals the program writes a position with.
    decimals: u8,
    cutters: Vec<Steps>,
    cutter_ids: HashMap<String, usize>,
    swept: Vec<Swept>,
    /// The same path cut again, deeper: only the deepest counts.
    by_path: HashMap<[i64; 5], usize>,
    squares: Squares,
    /// The cut that last cleared a point: most often the next point's too.
    last_cleared: Cell<usize>,
}

/// The stock's plan view in squares, each with the cuts that reach into it.
#[derive(Debug)]
struct Squares {
    low: (f64, f64),
    size: (f64, f64),
    count: (usize, usize),
    cuts: Vec<Vec<u32>>,
}

impl Squares {
    /// Squares of about `about_mm`, or larger when the stock would need more
    /// than [`MOST_SQUARES`] a side.
    fn new(stock: &StockHeights, about_mm: f64) -> Self {
        let (low, high) = stock.plan_box();
        let side = |span: f64| {
            let count = (span / about_mm).ceil().clamp(1.0, MOST_SQUARES as f64) as usize;
            (count, span / count as f64)
        };
        let (nx, size_x) = side(high.0 - low.0);
        let (ny, size_y) = side(high.1 - low.1);
        Self {
            low,
            size: (size_x, size_y),
            count: (nx, ny),
            cuts: vec![Vec::new(); nx * ny],
        }
    }

    /// The square along one side, kept to those there are. `as` takes a
    /// place before the first to 0.
    fn along(place: f64, low: f64, size: f64, count: usize) -> usize {
        (((place - low) / size) as usize).min(count - 1)
    }

    fn at(&self, x: f64, y: f64) -> &[u32] {
        let column = Self::along(x, self.low.0, self.size.0, self.count.0);
        let row = Self::along(y, self.low.1, self.size.1, self.count.1);
        &self.cuts[row * self.count.0 + column]
    }

    /// Adds a cut to every square within `reach` of the box from `a` to `b`.
    fn add(&mut self, cut: u32, a: (f64, f64), b: (f64, f64), reach: f64) {
        let columns = [a.0.min(b.0) - reach, a.0.max(b.0) + reach]
            .map(|x| Self::along(x, self.low.0, self.size.0, self.count.0));
        let rows = [a.1.min(b.1) - reach, a.1.max(b.1) + reach]
            .map(|y| Self::along(y, self.low.1, self.size.1, self.count.1));
        for row in rows[0]..=rows[1] {
            for column in columns[0]..=columns[1] {
                self.cuts[row * self.count.0 + column].push(cut);
            }
        }
    }
}

impl MetalLeft {
    /// `narrowest_mm` is the smallest cutter diameter of the job, and its
    /// program writes positions with `decimals`.
    pub fn new(shape: &StockBlankShape, narrowest_mm: f64, decimals: u8) -> Self {
        let stock = StockHeights::of(shape);
        Self {
            decimals,
            squares: Squares::new(&stock, (0.25 * narrowest_mm).max(0.05)),
            stock,
            cutters: Vec::new(),
            cutter_ids: HashMap::new(),
            swept: Vec::new(),
            by_path: HashMap::new(),
            last_cleared: Cell::new(0),
        }
    }

    /// The height this cut leaves metal at over a point, when it reaches it.
    fn cleared_to(&self, index: usize, x: f64, y: f64) -> Option<f64> {
        let swept = self.swept.get(index)?;
        let distance = swept.distance(x, y);
        self.cutters[swept.cutter]
            .iter()
            .find(|(radius, _)| distance <= radius + SAME_MM)
            .map(|(_, height)| swept.z + height)
    }

    /// How high metal stands over `floor` at this point.
    fn height_over(&self, x: f64, y: f64, floor: f64) -> f64 {
        let Some([bottom, mut top]) = self.stock.at(x, y) else {
            return 0.0;
        };
        let floor = floor.max(bottom) + SAME_MM;
        if top <= floor
            || self
                .cleared_to(self.last_cleared.get(), x, y)
                .is_some_and(|z| z <= floor)
        {
            return 0.0;
        }
        // The latest cuts first: what lies beside a pass is most often gone
        // with the pass before it.
        for &index in self.squares.at(x, y).iter().rev() {
            let index = index as usize;
            if self.swept[index].z >= top {
                continue;
            }
            if let Some(z) = self.cleared_to(index, x, y) {
                top = top.min(z);
                if top <= floor {
                    self.last_cleared.set(index);
                    return 0.0;
                }
            }
        }
        top - (floor - SAME_MM)
    }

    /// Whether the program writes the same X and Y at both ends of a move, so
    /// that the machine goes straight up or down. The planner leaves out a
    /// move too short to write, and the next one may then start that little
    /// beside where it ends.
    fn upright(&self, mv: &PlannedMove) -> bool {
        let level = |tip: Vec3| Vec3(tip.0, tip.1, 0.0);
        written_alike(
            level(mv.start_part_tip_mm),
            level(mv.end_part_tip_mm),
            self.decimals,
        )
    }

    fn cut(&mut self, mv: &PlannedMove, cutter: usize) {
        let (a, b) = (mv.start_part_tip_mm, mv.end_part_tip_mm);
        let same_place = self.upright(mv);
        // A move straight down clears to its lower end. One that slopes is
        // taken as clearing to its higher end only.
        let z = if same_place {
            a.2.min(b.2)
        } else {
            a.2.max(b.2)
        };
        let (mut from, mut to) = ((a.0, a.1), (b.0, b.1));
        if to < from {
            std::mem::swap(&mut from, &mut to);
        }
        let name = |v: f64| (v / SAME_MM).round() as i64;
        let path = [
            name(from.0),
            name(from.1),
            name(to.0),
            name(to.1),
            cutter as i64,
        ];
        if let Some(&index) = self.by_path.get(&path) {
            let swept = &mut self.swept[index];
            swept.z = swept.z.min(z);
            return;
        }
        let index = self.swept.len();
        self.by_path.insert(path, index);
        self.swept.push(Swept {
            from,
            to,
            z,
            cutter,
        });
        let reach = self.cutters[cutter].last().map_or(0.0, |step| step.0) + SAME_MM;
        // The hub's work cap keeps a plan far below 2^32 moves.
        let id = u32::try_from(index).unwrap_or(u32::MAX);
        self.squares.add(id, from, to, reach);
    }

    fn cutter(&mut self, tool: &CompiledTool) -> usize {
        match self.cutter_ids.get(&tool.declaration.record_id) {
            Some(&id) => id,
            None => {
                let id = self.cutters.len();
                self.cutters.push(steps(tool));
                self.cutter_ids
                    .insert(tool.declaration.record_id.clone(), id);
                id
            }
        }
    }

    /// About how much work [`Self::follow`] will be on these moves, in the unit
    /// of the hub's work cap, without doing it. A point in metal is measured
    /// from every cut near it, so this grows faster than the moves when the
    /// passes lie close together. It cuts the moves away as following does.
    pub fn work(&mut self, moves: &[PlannedMove], tool: &CompiledTool) -> u64 {
        let cutter = self.cutter(tool);
        let radius = 0.5 * tool.declaration.nominal_diameter_mm;
        let mut work = 0;
        for mv in moves {
            if mv.kind != PlannedMoveKind::FeedCut {
                continue;
            }
            let (a, b) = (mv.start_part_tip_mm, mv.end_part_tip_mm);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            if self.upright(mv) {
                if b.2 < a.2 {
                    let near = self.cuts_near(b, (0.0, radius));
                    work += UNDER_POINTS * (UNDER_WORK + UNDER_WORK_PER_CUT * near);
                }
            } else {
                let length = dx.hypot(dy);
                let ahead = (dx / length * radius, dy / length * radius);
                let places = places(length, radius);
                for place in 0..=places {
                    let t = place as f64 / places as f64;
                    let at = Vec3(a.0 + dx * t, a.1 + dy * t, a.2);
                    work += PLACE_WORK + PLACE_WORK_PER_CUT * self.cuts_near(at, ahead);
                }
            }
            self.cut(mv, cutter);
        }
        work as u64
    }

    /// The most cuts in any square of the stock under the leading half of a
    /// cutter whose foremost point is `ahead` of `at`.
    fn cuts_near(&self, at: Vec3, ahead: (f64, f64)) -> usize {
        const PART: f64 = std::f64::consts::FRAC_1_SQRT_2;
        [
            (1.0, 0.0),
            (PART, PART),
            (0.0, 1.0),
            (PART, -PART),
            (0.0, -1.0),
        ]
        .into_iter()
        .map(|(front, side)| {
            (
                at.0 + ahead.0 * front + ahead.1 * side,
                at.1 + ahead.1 * front - ahead.0 * side,
            )
        })
        .filter(|&(x, y)| self.stock.at(x, y).is_some())
        .map(|(x, y)| self.squares.at(x, y).len())
        .max()
        .unwrap_or(0)
    }

    /// Follows one operation's moves, cutting the metal away behind them.
    pub fn follow(&mut self, moves: &[PlannedMove], tool: &CompiledTool) -> MetalMet {
        let cutter = self.cutter(tool);
        let radius = 0.5 * tool.declaration.nominal_diameter_mm;
        let mut met = MetalMet::default();
        for mv in moves {
            if mv.kind != PlannedMoveKind::FeedCut {
                continue;
            }
            let (a, b) = (mv.start_part_tip_mm, mv.end_part_tip_mm);
            if !self.upright(mv) {
                self.look_along(mv, radius, &mut met);
            } else if b.2 < a.2 {
                if let Some(down) = self.look_under(mv, radius) {
                    met.down.push(down);
                }
            }
            self.cut(mv, cutter);
        }
        met
    }

    /// The metal a move straight down goes through.
    fn look_under(&self, mv: &PlannedMove, radius: f64) -> Option<DownCut> {
        let at = mv.end_part_tip_mm;
        // Points spread evenly over the disc, none on its rim.
        let turn = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
        let (mut over, mut depth_mm, mut under_centre) = (0usize, 0.0_f64, false);
        for i in 0..UNDER_POINTS {
            let r = radius * ((i as f64 + 0.5) / UNDER_POINTS as f64).sqrt();
            let (sin, cos) = (i as f64 * turn).sin_cos();
            let height = self.height_over(at.0 + r * cos, at.1 + r * sin, at.2);
            if height > 0.0 {
                over += 1;
                depth_mm = depth_mm.max(height);
                under_centre |= r <= 0.5 * radius;
            }
        }
        (over > 0).then(|| DownCut {
            share: ((over + UNSEEN_POINTS) as f64 / UNDER_POINTS as f64).min(1.0),
            feed_mm_min: mv.feed_mm_min.unwrap_or(0.0),
            depth_mm: depth_mm.min((mv.start_part_tip_mm.2 - at.2).max(0.0)),
            under_centre,
            move_index: mv.index,
        })
    }

    fn look_along(&self, mv: &PlannedMove, radius: f64, met: &mut MetalMet) {
        let (a, b) = (mv.start_part_tip_mm, mv.end_part_tip_mm);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let length = dx.hypot(dy);
        let (ux, uy) = (dx / length, dy / length);
        let floor = a.2.min(b.2);
        let mut turn = 0.0;
        // Looks at one place, records what it meets and gives the width.
        let mut look = |at: f64| {
            let centre = (a.0 + ux * at, a.1 + uy * at);
            // Each place looks between the angles the last one looked at, so
            // a thin strip across the path is not stepped over every time.
            turn = (turn + 0.618_033_988_749_895) % 1.0;
            let Some((radial, axial)) = self.look_ahead(centre, (ux, uy), floor, radius, turn)
            else {
                return 0.0;
            };
            let up = |mm: f64| (mm / ROUND_UP_MM - 0.02).ceil().max(1.0) * ROUND_UP_MM;
            met.add_side(SideCut {
                radial_mm: up(radial).min(2.0 * radius),
                axial_mm: up(axial),
                move_index: mv.index,
            });
            radial
        };
        let places = places(length, radius);
        let spacing = length / places as f64;
        let (mut widest_at, mut widest) = (0.0, 0.0);
        for place in 0..=places {
            let at = spacing * place as f64;
            let width = look(at);
            if width > widest {
                (widest_at, widest) = (at, width);
            }
        }
        // The width changes fastest near a corner, so look again on both
        // sides of the widest place.
        if widest > 0.0 {
            const FINER: i32 = 8;
            for part in (-FINER..=FINER).filter(|part| *part != 0) {
                let at = widest_at + spacing * f64::from(part) / f64::from(FINER);
                if (0.0..=length).contains(&at) {
                    look(at);
                }
            }
        }
    }

    /// The width and depth of metal on the leading half of a cutter here.
    fn look_ahead(
        &self,
        centre: (f64, f64),
        ahead: (f64, f64),
        floor: f64,
        radius: f64,
        turn: f64,
    ) -> Option<(f64, f64)> {
        // `angle` runs over the leading half from the right side of the
        // cutter (0) through straight ahead to its left side (pi).
        let height = |angle: f64| {
            let (sin, cos) = angle.sin_cos();
            let (right, front) = (radius * cos, radius * sin);
            self.height_over(
                centre.0 + ahead.0 * front + ahead.1 * right,
                centre.1 + ahead.1 * front - ahead.0 * right,
                floor,
            )
        };
        let angle_of =
            |point: usize| std::f64::consts::PI * (point as f64 + turn) / LEADING_POINTS as f64;
        let (mut first, mut last, mut deepest) = (None, None, 0.0_f64);
        for point in 0..LEADING_POINTS {
            let found = height(angle_of(point));
            if found > 0.0 {
                first = first.or(Some(point));
                last = Some(point);
                deepest = deepest.max(found);
            }
        }
        let (first, last) = first.zip(last)?;
        // The edge of the metal between a point in it and one outside it.
        let edge = |mut inside: f64, mut outside: f64| {
            for _ in 0..EDGE_HALVINGS {
                let middle = 0.5 * (inside + outside);
                if height(middle) > 0.0 {
                    inside = middle;
                } else {
                    outside = middle;
                }
            }
            outside
        };
        let from = match first.checked_sub(1) {
            Some(before) => edge(angle_of(first), angle_of(before)),
            None => 0.0,
        };
        let to = if last + 1 < LEADING_POINTS {
            edge(angle_of(last), angle_of(last + 1))
        } else {
            std::f64::consts::PI
        };
        // Measured from each side of the cutter to the far edge of the metal.
        let from_right = radius * (1.0 - to.cos());
        let from_left = radius * (1.0 + from.cos());
        Some((from_right.min(from_left), deepest))
    }
}
