//! Screwed joints, judged from the stack along each hole's axis.
//!
//! A worker reports holes as cylinders: a point, a direction, a diameter
//! and a length. The cylinders of one placed part that share an axis are one
//! bore, so a counterbored hole is one bore of two steps. Where bores of two
//! parts share an axis there is a joint, and this module works out from the
//! positions along that axis where the screw's head sits, what it passes
//! through, how far it reaches into the thread and what lies between.
//!
//! A joint is sound only when all of that is known and right. What cannot
//! be told from cylinders is uncertain, never a pass. See the fastener
//! check in `docs/19-product-development.md`.

use crate::assembly::{coaxial, dot, Hole};

/// Lengths closer than this are the same, in millimetres: placements are
/// held to six decimal places, rotations to about 0.2 milliradians.
const LENGTH_TOLERANCE_MM: f64 = 0.05;
/// A stretch between the holes no longer than this part of the thread size
/// is taken as the chamfer of a hole's mouth, which is a cone and so not
/// reported. A chamfer from the core to a normal clearance hole is shorter.
const CHAMFER_OF_THREAD: f64 = 0.2;
/// How much wider than the head a recess must be before the head is taken
/// to sit in it.
const RECESS_OF_HEAD: f64 = 1.1;
/// A head whose size is not listed is taken to be wider than this part of a
/// cap screw's, and to fit a recess this many times its thread wide. Of a
/// recess between the two it is not told whether the head goes in.
const LEAST_HEAD_OF_CAP: f64 = 0.9;
const WIDEST_HEAD_OF_THREAD: f64 = 3.0;
/// The height of a cap screw's head, as a part of its thread size.
const HEAD_HEIGHT_OF_THREAD: f64 = 1.0;
/// A hole that leaves less than this part of the thread's height holds nothing.
const LEAST_THREAD: f64 = 1.0 / 3.0;
const ROUNDING: f64 = 1e-6;

/// What the hub knows of one metric thread size.
struct Size {
    thread: f64,
    /// The clearance hole: closest, normal and loosest diameter.
    clearance: (f64, f64, f64),
    /// The pitch of the coarse thread.
    pitch: f64,
    /// The diameter of a cap screw's head.
    head: f64,
}

const SIZES: [Size; 7] = [
    size(3.0, (3.2, 3.4, 3.6), 0.5, 5.5),
    size(4.0, (4.3, 4.5, 4.8), 0.7, 7.0),
    size(5.0, (5.3, 5.5, 5.8), 0.8, 8.5),
    size(6.0, (6.4, 6.6, 7.0), 1.0, 10.0),
    size(8.0, (8.4, 9.0, 10.0), 1.25, 13.0),
    size(10.0, (10.5, 11.0, 12.0), 1.5, 16.0),
    size(12.0, (13.0, 13.5, 14.5), 1.75, 18.0),
];

const fn size(thread: f64, clearance: (f64, f64, f64), pitch: f64, head: f64) -> Size {
    Size {
        thread,
        clearance,
        pitch,
        head,
    }
}

/// How much wider than its basic size the core of an internal thread may
/// be, by pitch (tolerance 6H). A pitch not listed is not judged.
const CORE_TOLERANCE: [(f64, f64); 8] = [
    (0.5, 0.140),
    (0.7, 0.180),
    (0.75, 0.190),
    (0.8, 0.200),
    (1.0, 0.236),
    (1.25, 0.265),
    (1.5, 0.300),
    (1.75, 0.335),
];

/// The clearance hole a metric screw takes: closest, normal and loosest
/// diameter in millimetres, by thread size. Sizes not listed are not judged.
pub fn clearance_range_mm(thread_mm: f64) -> Option<(f64, f64, f64)> {
    listed(thread_mm).map(|size| size.clearance)
}

fn listed(thread_mm: f64) -> Option<&'static Size> {
    SIZES
        .iter()
        .find(|size| (size.thread - thread_mm).abs() < 1e-9)
}

/// The screw of a joint, from its catalogue item.
#[derive(Clone, Debug, PartialEq)]
pub struct Screw {
    pub thread_mm: f64,
    /// As stated, for example 1.25 in "M10x1.25"; the coarse one when not.
    pub pitch_mm: Option<f64>,
    pub length_mm: f64,
    pub head: Head,
}

/// What is known of a screw's head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Head {
    /// A socket cap head, whose size is listed.
    Cap,
    /// Another head with a flat face under it, such as a hexagon, pan or
    /// button head. Its size is not listed.
    Flat,
    /// It sits in a cone, which a worker does not report.
    Countersunk,
    NotStated,
}

/// A stretch of one diameter along a joint's axis. Positions run the way the
/// screw goes in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    from: f64,
    to: f64,
    diameter: f64,
}

/// The holes of one placed part that share an axis.
#[derive(Clone, Debug)]
pub struct Bore<'a> {
    /// The position of the placed part among the instances.
    pub instance: usize,
    pub holes: Vec<&'a Hole>,
}

/// The bores of one placed part.
pub fn bores(instance: usize, holes: &[Hole]) -> Vec<Bore<'_>> {
    let mut found: Vec<Bore<'_>> = Vec::new();
    for hole in holes {
        match found
            .iter_mut()
            .find(|bore| bore.holes.first().is_some_and(|first| coaxial(first, hole)))
        {
            Some(bore) => bore.holes.push(hole),
            None => found.push(Bore {
                instance,
                holes: vec![hole],
            }),
        }
    }
    found
}

/// Bores of side A on one side of a bore of side B, on its axis.
#[derive(Clone, Debug)]
pub struct Joint<'a> {
    through: Vec<&'a Bore<'a>>,
    into: &'a Bore<'a>,
    /// A point on the axis and the direction the screw goes in.
    origin: [f64; 3],
    way: [f64; 3],
}

/// A line's holes that meet another's: each bore of side A with the nearest
/// bore of side B on its axis. Bores of A on the same side of one bore of B
/// are one joint, since one screw passes through them all.
pub fn joints<'a>(a: &'a [Bore<'a>], b: &'a [Bore<'a>]) -> Vec<Joint<'a>> {
    let mut found: Vec<(usize, bool, Joint<'a>)> = Vec::new();
    for bore in a {
        let Some(hole) = bore.holes.first() else {
            continue;
        };
        let nearest = b
            .iter()
            .enumerate()
            .filter_map(|(index, other)| {
                let on = other.holes.first()?;
                coaxial(hole, on).then(|| {
                    let line = (on.origin_mm, on.axis);
                    let ((a0, a1), (b0, b1)) = (span(bore, line), span(other, line));
                    // How far apart along the axis, and which side A is on.
                    let apart = (a0.max(b0) - a1.min(b1)).max(0.0);
                    (apart, index, other, a0 + a1 < b0 + b1)
                })
            })
            .min_by(|x, y| x.0.total_cmp(&y.0));
        let Some((_, index, other, before)) = nearest else {
            continue;
        };
        if let Some((_, _, joint)) = found
            .iter_mut()
            .find(|(at, side, _)| (*at, *side) == (index, before))
        {
            joint.through.push(bore);
            continue;
        }
        let Some(on) = other.holes.first() else {
            continue;
        };
        found.push((
            index,
            before,
            Joint {
                through: vec![bore],
                into: other,
                origin: on.origin_mm,
                way: if before {
                    on.axis
                } else {
                    on.axis.map(|part| -part)
                },
            },
        ));
    }
    found.into_iter().map(|(_, _, joint)| joint).collect()
}

/// Where a hole lies along a line, from its lower to its upper end.
fn extent(hole: &Hole, (origin, way): ([f64; 3], [f64; 3])) -> (f64, f64) {
    let offset = [0, 1, 2].map(|axis| hole.origin_mm[axis] - origin[axis]);
    let start = dot(offset, way);
    let end = start + dot(hole.axis, way) * hole.length_mm;
    (start.min(end), start.max(end))
}

/// Where a bore lies along a line, over all its steps.
fn span(bore: &Bore<'_>, line: ([f64; 3], [f64; 3])) -> (f64, f64) {
    bore.holes
        .iter()
        .map(|hole| extent(hole, line))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (a, b)| {
            (lo.min(a), hi.max(b))
        })
}

/// What a joint comes to with a screw in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The length of thread engaged, and anything taken as read.
    Sound {
        engaged_mm: f64,
        note: Option<String>,
    },
    Fails(String),
    /// What cannot be told.
    Unknown(String),
}

impl<'a> Joint<'a> {
    fn steps<'b>(&self, holes: impl IntoIterator<Item = &'b &'b Hole>) -> Vec<Step> {
        let mut steps: Vec<Step> = holes
            .into_iter()
            .map(|hole| {
                let (from, to) = extent(hole, (self.origin, self.way));
                Step {
                    from,
                    to,
                    diameter: hole.diameter_mm,
                }
            })
            .collect();
        steps.sort_by(|a, b| a.from.total_cmp(&b.from).then(a.to.total_cmp(&b.to)));
        steps
    }

    /// Whether the diameters are those of a joint for this thread: the
    /// narrowest part of side A clears it, and side B leaves it material.
    /// Tells the screws' holes from others on the same two parts, such as
    /// those of dowels.
    pub fn takes(&self, thread_mm: f64) -> bool {
        let Some((closest, _, loosest)) = clearance_range_mm(thread_mm) else {
            return false;
        };
        let narrowest = self
            .through
            .iter()
            .flat_map(|bore| &bore.holes)
            .map(|hole| hole.diameter_mm)
            .fold(f64::INFINITY, f64::min);
        (closest - ROUNDING..=loosest + ROUNDING).contains(&narrowest)
            && self
                .into
                .holes
                .iter()
                .any(|hole| hole.diameter_mm < thread_mm - ROUNDING)
    }

    /// Whether every bore of this joint is one of `other`'s, whichever side
    /// each was named as.
    pub fn is_within(&self, other: &Joint<'_>) -> bool {
        let same = |a: &Bore<'_>, b: &Bore<'_>| {
            a.instance == b.instance
                && matches!((a.holes.first(), b.holes.first()), (Some(a), Some(b)) if std::ptr::eq(*a, *b))
        };
        self.through.iter().copied().chain([self.into]).all(|mine| {
            other
                .through
                .iter()
                .copied()
                .chain([other.into])
                .any(|its| same(mine, its))
        })
    }

    /// Whether the placed part at `instance` is one this joint joins.
    pub fn joins(&self, instance: usize) -> bool {
        self.into.instance == instance || self.through.iter().any(|bore| bore.instance == instance)
    }

    /// The holes of other placed parts on this joint's axis, among `others`.
    pub fn on_axis<'b>(&self, others: impl IntoIterator<Item = &'b Hole>) -> Vec<&'b Hole> {
        others
            .into_iter()
            .filter(|hole| self.into.holes.first().is_some_and(|on| coaxial(on, hole)))
            .collect()
    }

    /// Judges the joint with `screw` in it, needing `least` millimetres of
    /// thread engaged. `between` are the holes other placed parts have on
    /// its axis, wherever they lie along it.
    pub fn judge(&self, screw: &Screw, least: f64, between: &[&Hole]) -> Verdict {
        let thread = screw.thread_mm;
        let Some(size) = listed(thread) else {
            return Verdict::Unknown(format!(
                "no clearance hole size is listed for an M{thread} thread, so the joint is not judged"
            ));
        };
        let (closest, _, loosest) = size.clearance;
        let through = self.steps(self.through.iter().flat_map(|bore| &bore.holes));
        let into = self.steps(&self.into.holes);

        // Side A: its narrowest part clears the thread.
        let narrowest = through
            .iter()
            .map(|step| step.diameter)
            .fold(f64::INFINITY, f64::min);
        if narrowest < closest - ROUNDING {
            return Verdict::Fails(format!(
                "the clearance hole is {narrowest:.3} mm, too tight for M{thread} (at least {closest})"
            ));
        }
        if narrowest > loosest + ROUNDING {
            return Verdict::Fails(format!(
                "the clearance hole is {narrowest:.3} mm, too loose for M{thread} (at most {loosest})"
            ));
        }

        // Side B: the first part the thread bites in.
        let Some((at, core)) = into
            .iter()
            .enumerate()
            .find(|(_, step)| step.diameter < thread - ROUNDING)
        else {
            let narrowest = into
                .iter()
                .map(|step| step.diameter)
                .fold(f64::INFINITY, f64::min);
            return Verdict::Fails(format!(
                "the hole the screw goes into is {narrowest:.3} mm, so it leaves no material for an M{thread} thread"
            ));
        };
        if let Some(verdict) = core_verdict(core.diameter, thread, screw.pitch_mm, size.pitch) {
            return verdict;
        }

        // Where the head sits: it goes in as far as the first step it does
        // not fit in, so on the face, or on the floor of the deepest recess
        // it reaches.
        let (narrower, wide_enough) = match screw.head {
            Head::Cap => (size.head, size.head * RECESS_OF_HEAD - ROUNDING),
            Head::Flat => (size.head * LEAST_HEAD_OF_CAP, thread * WIDEST_HEAD_OF_THREAD),
            Head::Countersunk => return Verdict::Unknown(
                "the screw's head is countersunk, and the cone it sits in is not reported, so how deep it sits is not known".to_owned(),
            ),
            Head::NotStated => return Verdict::Unknown(
                "nothing says what head the screw has, so how deep it sits is not known; use a catalogue item that names its standard, such as ISO 4762, or has a head attribute, such as cap, hex or countersunk".to_owned(),
            ),
        };
        let Some(stop) = through.iter().find(|step| step.diameter < wide_enough) else {
            return Verdict::Unknown("nothing on side A holds the screw's head".to_owned());
        };
        if stop.diameter >= narrower {
            return Verdict::Unknown(format!(
                "a recess of {:.3} mm may or may not take the head of this M{thread} screw (a cap screw's is {} mm), so where it sits is not known",
                stop.diameter, size.head
            ));
        }
        let seat = stop.from;
        // Another placed part may lie where the head goes.
        let between = self.steps(between);
        let under = seat - thread * HEAD_HEIGHT_OF_THREAD + LENGTH_TOLERANCE_MM;
        if let Some(step) = between.iter().find(|step| {
            step.from < seat - LENGTH_TOLERANCE_MM && step.to > under && step.diameter < wide_enough
        }) {
            return Verdict::Unknown(format!(
                "another placed part has a hole of {:.3} mm where the screw's head would sit on side A, so the head sits on that part or does not fit; name the outermost part the screw passes through as side A",
                step.diameter
            ));
        }

        // How far the screw goes into the thread, and how far it may.
        let grip = core.from - seat;
        let engaged = (screw.length_mm - grip).min(core.to - core.from);
        if engaged < least - ROUNDING {
            return Verdict::Fails(format!(
                "the screw is {} mm and passes through {grip:.3} mm, leaving {:.3} mm of thread engaged; at least {least} is needed",
                screw.length_mm,
                engaged.max(0.0)
            ));
        }
        let mut floor = core.to;
        for step in into.iter().skip(at + 1) {
            if step.from <= floor + LENGTH_TOLERANCE_MM && step.diameter >= core.diameter - ROUNDING
            {
                floor = floor.max(step.to);
            }
        }
        let (tip, depth) = (screw.length_mm - grip, floor - core.from);
        if tip > depth + ROUNDING {
            return Verdict::Fails(format!(
                "the screw would go {tip:.3} mm into a hole {depth:.3} mm deep"
            ));
        }

        // What lies between: side A may not end inside the thread, and
        // every other stretch must be a hole the screw passes.
        let exit = through
            .iter()
            .filter(|step| step.diameter <= loosest + ROUNDING)
            .map(|step| step.to)
            .fold(f64::NEG_INFINITY, f64::max);
        if exit > core.from + LENGTH_TOLERANCE_MM {
            return Verdict::Unknown(format!(
                "the clearance hole reaches {:.3} mm past the start of the threaded hole, so the two do not meet face to face",
                exit - core.from
            ));
        }
        let mut open: Vec<Step> = through;
        open.extend(into.iter().take(at).copied());
        open.extend(
            between
                .into_iter()
                .filter(|step| step.diameter >= closest - ROUNDING),
        );
        let closed = uncovered(seat, core.from, open);
        if closed > thread * CHAMFER_OF_THREAD + LENGTH_TOLERANCE_MM {
            return Verdict::Unknown(format!(
                "{closed:.3} mm between the two holes is not a hole of any placed part: a gap, a part that is not placed or solid metal"
            ));
        }
        Verdict::Sound {
            engaged_mm: engaged,
            note: (closed > LENGTH_TOLERANCE_MM)
                .then(|| format!("{closed:.3} mm between the holes is taken as a chamfer")),
        }
    }
}

/// Whether a hole suits as the core of a thread: `None` when it does.
fn core_verdict(core: f64, thread: f64, stated: Option<f64>, coarse: f64) -> Option<Verdict> {
    let pitch = stated.unwrap_or(coarse);
    let Some((_, tolerance)) = CORE_TOLERANCE
        .iter()
        .find(|(listed, _)| (listed - pitch).abs() < 1e-9)
    else {
        return Some(Verdict::Unknown(format!(
            "no core size is listed for a pitch of {pitch} mm, so the hole the screw goes into is not judged"
        )));
    };
    // The basic minor diameter of the metric thread form, and its height.
    let height = 5.0 / 8.0 * 3.0_f64.sqrt() / 2.0 * pitch;
    let (least, most) = (thread - 2.0 * height, thread - 2.0 * height + tolerance);
    if core < least - LENGTH_TOLERANCE_MM / 2.0 {
        return Some(Verdict::Fails(format!(
            "the hole the screw goes into is {core:.3} mm, too small for an M{thread} thread of pitch {pitch} (at least {least:.3})"
        )));
    }
    if core <= most + LENGTH_TOLERANCE_MM / 2.0 {
        return None;
    }
    let left = (thread - core) / 2.0;
    let what = format!(
        "the hole the screw goes into is {core:.3} mm, which leaves {left:.3} mm of thread a side; an M{thread} thread of pitch {pitch} wants {least:.3} to {most:.3}"
    );
    Some(if left < height * LEAST_THREAD {
        Verdict::Fails(what)
    } else {
        Verdict::Unknown(format!(
            "{what}. State the pitch in the screw's thread attribute, such as M{thread}x{coarse}, if it is another; a hole for a thread-forming screw is not judged"
        ))
    })
}

/// How much of `from..to` none of `steps` covers.
fn uncovered(from: f64, to: f64, mut steps: Vec<Step>) -> f64 {
    steps.sort_by(|a, b| a.from.total_cmp(&b.from));
    let (mut reached, mut open) = (from, 0.0);
    for step in steps {
        if step.from > reached {
            open += step.from.min(to) - reached;
        }
        reached = reached.max(step.to.min(to));
        if reached >= to {
            return open;
        }
    }
    open + (to - reached).max(0.0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    /// A vertical hole from `bottom` up, as `[bottom, diameter, length]`.
    fn drilled(steps: &[[f64; 3]]) -> Vec<Hole> {
        steps
            .iter()
            .map(|[bottom, diameter, length]| Hole {
                origin_mm: [0.0, 0.0, *bottom],
                axis: [0.0, 0.0, 1.0],
                diameter_mm: *diameter,
                length_mm: *length,
            })
            .collect()
    }

    fn m5(length_mm: f64) -> Screw {
        Screw {
            thread_mm: 5.0,
            pitch_mm: None,
            length_mm,
            head: Head::Cap,
        }
    }

    /// The one joint of a cover and a base, with a screw in it.
    fn judge(
        cover: &[[f64; 3]],
        base: &[[f64; 3]],
        screw: &Screw,
        between: &[[f64; 3]],
    ) -> Verdict {
        let (cover, base, between) = (drilled(cover), drilled(base), drilled(between));
        let (a, b) = (bores(0, &cover), bores(1, &base));
        let found = joints(&a, &b);
        assert_eq!(found.len(), 1);
        found[0].judge(screw, 5.0, &found[0].on_axis(&between))
    }

    fn says(verdict: Verdict, needle: &str) {
        match &verdict {
            Verdict::Fails(why) | Verdict::Unknown(why) if why.contains(needle) => {}
            other => panic!("{needle:?} is not in {other:?}"),
        }
    }

    /// The base is tapped 10 mm deep from its top face at 6; the cover is
    /// 10 mm thick and rests on it.
    const COVER: [[f64; 3]; 1] = [[6.0, 5.5, 10.0]];
    const BASE: [[f64; 3]; 1] = [[-4.0, 4.2, 10.0]];

    #[test]
    fn a_joint_is_sound_only_with_the_right_holes_length_and_nothing_unknown_between() {
        let on = |cover, base, length| judge(cover, base, &m5(length), &[]);
        assert_eq!(
            on(&COVER, &BASE, 16.0),
            Verdict::Sound {
                engaged_mm: 6.0,
                note: None
            }
        );
        let fails = |verdict: Verdict, needle| {
            assert!(matches!(verdict, Verdict::Fails(_)), "{verdict:?}");
            says(verdict, needle);
        };
        let unknown = |verdict: Verdict, needle| {
            assert!(matches!(verdict, Verdict::Unknown(_)), "{verdict:?}");
            says(verdict, needle);
        };
        fails(on(&COVER, &BASE, 12.0), "leaving 2.000 mm");
        fails(
            on(&COVER, &BASE, 25.0),
            "15.000 mm into a hole 10.000 mm deep",
        );
        fails(on(&[[6.0, 5.1, 10.0]], &BASE, 16.0), "too tight");
        fails(on(&[[6.0, 6.5, 10.0]], &BASE, 16.0), "too loose");
        // The hole the screw goes into: a tap drill of 4.2 and the thread's
        // own core of 4.134 suit; the rest do not, or cannot be told.
        assert!(matches!(
            on(&COVER, &[[-4.0, 4.134, 10.0]], 16.0),
            Verdict::Sound { .. }
        ));
        fails(on(&COVER, &[[-4.0, 1.0, 10.0]], 16.0), "too small");
        fails(on(&COVER, &[[-4.0, 4.95, 10.0]], 16.0), "leaves 0.025 mm");
        fails(on(&COVER, &[[-4.0, 5.5, 10.0]], 16.0), "no material");
        unknown(on(&COVER, &[[-4.0, 4.6, 10.0]], 16.0), "State the pitch");
        // The cover 4 mm above the base: 16 - 10 - 4 = 2 mm. A longer screw
        // reaches, but nothing says what is in the gap.
        let raised = [[10.0, 5.5, 10.0]];
        fails(on(&raised, &BASE, 16.0), "leaving 2.000 mm");
        unknown(on(&raised, &BASE, 20.0), "4.000 mm between the two holes");
        fails(on(&[[1006.0, 5.5, 10.0]], &BASE, 16.0), "leaving 0.000 mm");
        // A placed spacer with a hole the screw passes accounts for the gap.
        assert_eq!(
            judge(&raised, &BASE, &m5(20.0), &[[6.0, 5.5, 4.0]]),
            Verdict::Sound {
                engaged_mm: 6.0,
                note: None
            }
        );
        unknown(
            judge(&raised, &BASE, &m5(20.0), &[[6.0, 3.0, 4.0]]),
            "4.000 mm between the two holes",
        );
        // A plate on the cover: the head can only sit on it, so 16 - 14 = 2 mm
        // engages, not the 6 mm of a head on the cover.
        let topped = |bottom, diameter| judge(&COVER, &BASE, &m5(16.0), &[[bottom, diameter, 4.0]]);
        unknown(topped(16.0, 5.5), "where the screw's head would sit");
        unknown(topped(19.0, 5.5), "where the screw's head would sit");
        // One the head passes through, and one above the head, change nothing.
        for clear in [topped(16.0, 10.0), topped(21.0, 5.5)] {
            assert_eq!(
                clear,
                Verdict::Sound {
                    engaged_mm: 6.0,
                    note: None
                }
            );
        }
        // The cover under the base, whose blind holes open at the top: 2 mm
        // of solid metal is in the way.
        unknown(on(&[[-16.0, 5.5, 10.0]], &BASE, 20.0), "2.000 mm between");
        // The cover sunk into the base: not a face to face joint.
        unknown(on(&[[4.0, 5.5, 10.0]], &BASE, 16.0), "2.000 mm past");
        // The mouth of the tapped hole is chamfered, which is not reported.
        match on(&COVER, &[[-4.0, 4.2, 9.1]], 16.0) {
            Verdict::Sound {
                engaged_mm,
                note: Some(note),
            } => {
                assert!((engaged_mm - 5.1).abs() < 1e-9);
                assert_eq!(note, "0.900 mm between the holes is taken as a chamfer");
            }
            other => panic!("{other:?}"),
        }
        unknown(
            judge(
                &COVER,
                &BASE,
                &Screw {
                    head: Head::Countersunk,
                    ..m5(16.0)
                },
                &[],
            ),
            "countersunk",
        );
        unknown(
            judge(
                &COVER,
                &BASE,
                &Screw {
                    thread_mm: 7.0,
                    ..m5(16.0)
                },
                &[],
            ),
            "no clearance hole size is listed",
        );
    }

    #[test]
    fn a_counterbored_hole_is_one_hole_and_the_head_sits_in_its_recess() {
        // A 10 mm cover: 5.5 through the lower 4.5 mm, a 10 mm recess above.
        let recessed = [[6.0, 5.5, 4.5], [10.5, 10.0, 5.5]];
        assert_eq!(
            judge(&recessed, &BASE, &m5(12.0), &[]),
            Verdict::Sound {
                engaged_mm: 7.5,
                note: None
            }
        );
        // The order the steps are listed in does not matter, nor does relief
        // cut in the base around the thread.
        assert_eq!(
            judge(
                &[recessed[1], recessed[0]],
                &[[5.5, 5.5, 0.5], [-4.0, 4.2, 9.5]],
                &m5(12.0),
                &[]
            ),
            Verdict::Sound {
                engaged_mm: 7.0,
                note: None
            }
        );
        // A step too narrow for the head leaves it on the face: 12 - 10 = 2.
        says(
            judge(&[[6.0, 5.5, 4.5], [10.5, 6.5, 5.5]], &BASE, &m5(12.0), &[]),
            "leaving 2.000 mm",
        );
        says(
            judge(&[[6.0, 5.5, 4.5], [10.5, 9.0, 5.5]], &BASE, &m5(12.0), &[]),
            "may or may not take the head",
        );
        // Two steps: the head passes the wide one and stops on the narrow
        // one, 5 mm above the base, whatever lies below that. 16 - 5 = 11
        // is past the bottom of the hole; 12 - 5 = 7 is not.
        let stepped = [[6.0, 5.5, 3.0], [9.0, 6.5, 2.0], [11.0, 10.0, 5.0]];
        says(
            judge(&stepped, &BASE, &m5(16.0), &[]),
            "11.000 mm into a hole 10.000 mm deep",
        );
        assert_eq!(
            judge(&stepped, &BASE, &m5(12.0), &[]),
            Verdict::Sound {
                engaged_mm: 7.0,
                note: None
            }
        );
        // A recess the head cannot reach does not lower it.
        says(
            judge(
                &[[6.0, 5.5, 3.0], [9.0, 10.0, 2.0], [11.0, 6.5, 5.0]],
                &BASE,
                &m5(12.0),
                &[],
            ),
            "leaving 2.000 mm",
        );
        // Turned over, the recess faces the base and the head sits on the face.
        says(
            judge(&[[11.5, 5.5, 4.5], [6.0, 10.0, 5.5]], &BASE, &m5(12.0), &[]),
            "leaving 2.000 mm",
        );
    }

    #[test]
    fn a_head_that_is_not_a_cap_screws_is_not_judged_as_one() {
        let with = |head, cover: &[[f64; 3]]| {
            let screw = Screw { head, ..m5(16.0) };
            judge(cover, &BASE, &screw, &[])
        };
        let sound = |engaged_mm| Verdict::Sound {
            engaged_mm,
            note: None,
        };
        // On the face its size does not matter.
        assert_eq!(with(Head::Flat, &COVER), sound(6.0));
        // A recess that takes a cap screw's head may not take a pan head; a
        // pocket takes any.
        let recessed = |diameter| [[6.0, 5.5, 7.0], [13.0, diameter, 3.0]];
        assert_eq!(with(Head::Cap, &recessed(10.0)), sound(9.0));
        says(with(Head::Flat, &recessed(10.0)), "may or may not take");
        assert_eq!(with(Head::Flat, &recessed(15.0)), sound(9.0));
        says(with(Head::NotStated, &COVER), "nothing says what head");
        // Too short is too short, once the head is known to sit flat.
        says(with(Head::NotStated, &[[6.0, 5.1, 10.0]]), "too tight");
    }

    #[test]
    fn a_fine_thread_is_judged_by_its_stated_pitch() {
        let m10 = |pitch_mm| Screw {
            thread_mm: 10.0,
            pitch_mm,
            length_mm: 20.0,
            head: Head::Cap,
        };
        let cover = [[6.0, 11.0, 10.0]];
        let base = [[-14.0, 8.8, 20.0]];
        assert!(matches!(
            judge(&cover, &base, &m10(Some(1.25)), &[]),
            Verdict::Sound { .. }
        ));
        says(judge(&cover, &base, &m10(None), &[]), "State the pitch");
    }

    #[test]
    fn covers_on_one_side_share_a_screw_and_covers_on_both_do_not() {
        let base = drilled(&[[-6.0, 4.2, 12.0]]);
        let above = drilled(&[[6.0, 5.5, 4.0]]);
        let further = drilled(&[[10.0, 5.5, 4.0]]);
        let below = drilled(&[[-10.0, 5.5, 4.0]]);
        let b = bores(0, &base);
        let stacked: Vec<Bore<'_>> = [bores(1, &further), bores(2, &above)].concat();
        let found = joints(&stacked, &b);
        assert_eq!(found.len(), 1);
        // 14 mm through 8 mm of cover.
        assert_eq!(
            found[0].judge(&m5(14.0), 5.0, &[]),
            Verdict::Sound {
                engaged_mm: 6.0,
                note: None
            }
        );
        let both: Vec<Bore<'_>> = [bores(1, &above), bores(2, &below)].concat();
        assert_eq!(joints(&both, &b).len(), 2);
    }
}
