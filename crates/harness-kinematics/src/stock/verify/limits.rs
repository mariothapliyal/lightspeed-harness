use num_bigint::{BigInt, Sign};

use super::{Evidence, JointMotion, JointMove, MotionMode, MoveKind, VerificationSetup};
use crate::stock::volume::{units, width};
use crate::stock::{interval::Interval as I, spans};
use crate::{RotaryKind, Side, Travel, Vec3, WorkpieceError, WorkpieceViolation};

#[derive(Debug, PartialEq)]
pub enum LimitFinding {
    Travel {
        axis: String,
        position: f64,
        allowed: Travel,
    },
    MissingRate {
        axis: String,
    },
    Rate {
        axis: String,
        evidence: Evidence,
    },
    RestToRestTime {
        axis: String,
        evidence: Evidence,
    },
    SynchronizedRestToRestTime {
        evidence: Evidence,
    },
    RapidCut,
    MissingCuttingLimits,
    InvalidCuttingLimits,
    CuttingFeed {
        evidence: Evidence,
    },
    CuttingPlunge {
        evidence: Evidence,
    },
    CuttingRestToRestTime {
        evidence: Evidence,
    },
    MissingWorkpiece {
        axis: String,
    },
    Workpiece {
        axis: String,
        violation: WorkpieceViolation,
    },
    InvalidWorkpiece {
        axis: String,
        error: WorkpieceError,
    },
}

struct Axis<'a> {
    name: &'a str,
    travel: Option<Travel>,
    max_rate: Option<f64>,
    max_accel: Option<f64>,
    from: f64,
    to: f64,
}

impl Axis<'_> {
    fn check(
        &self,
        duration_s: f64,
        findings: &mut Vec<LimitFinding>,
        progress: &mut SharedProgress,
    ) {
        if let Some(allowed) = self.travel.map(Travel::effective) {
            for position in [Some(self.from), (self.to != self.from).then_some(self.to)]
                .into_iter()
                .flatten()
            {
                if !allowed.contains(position) {
                    findings.push(LimitFinding::Travel {
                        axis: self.name.to_owned(),
                        position,
                        allowed,
                    });
                }
            }
        }
        if self.from == self.to {
            return;
        }
        let Some(rate) = self.max_rate else {
            findings.push(LimitFinding::MissingRate {
                axis: self.name.to_owned(),
            });
            return;
        };
        let (low, high) = (self.from.min(self.to), self.from.max(self.to));
        let distance = I::sum_points(high, -low);
        let duration = I::point(duration_s);
        let rate = I::point(rate);
        let speed = rate / I::point(60.0);
        let rate_finding =
            exceeds(distance * I::point(60.0), rate * duration).filter(|&evidence| {
                evidence != Evidence::Possible
                    || width(low, high) * units(60.0) != units(rate.lo) * units(duration_s)
            });
        if let Some(evidence) = rate_finding {
            findings.push(LimitFinding::Rate {
                axis: self.name.to_owned(),
                evidence,
            });
        } else if let Some(accel) = self.max_accel {
            let reachable = rest_to_rest_distance(duration, speed, I::point(accel));
            if let Some(evidence) = exceeds(distance, reachable) {
                findings.push(LimitFinding::RestToRestTime {
                    axis: self.name.to_owned(),
                    evidence,
                });
            }
        }
        progress.include(distance, speed, self.max_accel);
    }
}

#[derive(Default)]
struct SharedProgress {
    moving_axes: usize,
    speed: Option<I>,
    acceleration: Option<I>,
}

impl SharedProgress {
    fn tighten(bound: &mut Option<I>, next: I) {
        *bound = Some(bound.map_or(next, |i| I::new(i.lo.min(next.lo), i.hi.min(next.hi))));
    }

    fn include(&mut self, distance: I, speed: I, accel: Option<f64>) {
        self.moving_axes += 1;
        Self::tighten(&mut self.speed, speed / distance);
        if let Some(accel) = accel {
            Self::tighten(&mut self.acceleration, I::point(accel) / distance);
        }
    }

    fn check(&self, duration_s: f64) -> Option<LimitFinding> {
        if self.moving_axes < 2 {
            return None;
        }
        let reachable =
            rest_to_rest_distance(I::point(duration_s), self.speed?, self.acceleration?);
        exceeds(I::point(1.0), reachable)
            .map(|evidence| LimitFinding::SynchronizedRestToRestTime { evidence })
    }
}

fn cutting_speed(
    setup: &VerificationSetup<'_>,
    movement: &JointMove<'_>,
    motion: &JointMotion<'_>,
    findings: &mut Vec<LimitFinding>,
) -> Option<I> {
    if movement.kind != MoveKind::Cut {
        return None;
    }
    if movement.mode == MotionMode::Rapid {
        findings.push(LimitFinding::RapidCut);
        return None;
    }
    let Some(limits) = setup.cutting_limits else {
        findings.push(LimitFinding::MissingCuttingLimits);
        return None;
    };
    let rates = [limits.max_feed_mm_min, limits.max_plunge_mm_min];
    if rates.iter().any(|&rate| !rate.is_finite() || rate <= 0.0) {
        findings.push(LimitFinding::InvalidCuttingLimits);
        return None;
    }
    let distances = spans(setup.subdivisions).fold([I::point(0.0); 2], |max, [span, ..]| {
        let distances = motion.cutting_motion(span);
        std::array::from_fn(|i| {
            I::new(
                max[i].lo.max(distances[i].lo),
                max[i].hi.max(distances[i].hi),
            )
        })
    });
    let mut cap = None;
    for (i, (distance, rate)) in distances.into_iter().zip(rates).enumerate() {
        let distance = distance * I::point(60.0);
        let rate = I::point(rate);
        let finding = exceeds(distance, rate * I::point(movement.duration_s)).filter(|&evidence| {
            evidence != Evidence::Possible
                || i != 0
                || !exact_linear_feed(motion, rate.lo, movement.duration_s)
        });
        if let Some(evidence) = finding {
            findings.push(if i == 0 {
                LimitFinding::CuttingFeed { evidence }
            } else {
                LimitFinding::CuttingPlunge { evidence }
            });
        } else if distance.hi > 0.0 {
            let lo = (rate / I::point(distance.hi)).lo;
            let hi = if distance.lo > 0.0 {
                (rate / I::point(distance.lo)).hi
            } else {
                f64::INFINITY
            };
            SharedProgress::tighten(&mut cap, I::new(lo, hi));
        }
    }
    cap
}

fn exact_linear_feed(motion: &JointMotion<'_>, rate: f64, duration_s: f64) -> bool {
    let profile = motion.machine.profile();
    if profile.rotary.iter().enumerate().any(|(i, joint)| {
        let start = motion.start.rotary_deg[i];
        start != motion.end.rotary_deg[i] || (joint.side == Side::Table && start != 0.0)
    }) {
        return false;
    }
    let signed_units = |value: f64| {
        let sign = if value < 0.0 { Sign::Minus } else { Sign::Plus };
        BigInt::from_biguint(sign, units(value))
    };
    let mut velocity = [BigInt::ZERO, BigInt::ZERO, BigInt::ZERO];
    for (i, joint) in profile.linear.iter().enumerate() {
        let delta = signed_units(motion.end.linear_mm[i]) - signed_units(motion.start.linear_mm[i]);
        let Vec3(x, y, z) = joint.tool_relative_direction();
        for (component, direction) in velocity.iter_mut().zip([x, y, z]) {
            *component += &delta * signed_units(direction);
        }
    }
    let squared_speed: BigInt = velocity.iter().map(|v| v * v).sum();
    // Both sides use two binary-coordinate factors before squaring.
    squared_speed.magnitude() * 3600u32 == (units(rate) * units(duration_s)).pow(2)
}

fn exceeds(value: I, bound: I) -> Option<Evidence> {
    if value.lo > bound.hi {
        Some(Evidence::Witnessed)
    } else if !value.hi.is_finite() || !bound.lo.is_finite() || value.hi > bound.lo {
        Some(Evidence::Possible)
    } else {
        None
    }
}

fn rest_to_rest_distance(duration: I, speed: I, acceleration: I) -> I {
    let half = duration * I::point(0.5);
    let ramp = speed / acceleration;
    let triangle = || acceleration * half.square();
    let trapezoid = || speed * (duration - ramp);
    if half.hi <= ramp.lo {
        triangle()
    } else if half.lo >= ramp.hi {
        trapezoid()
    } else {
        let (a, b) = (triangle(), trapezoid());
        I::new(a.lo.min(b.lo), a.hi.max(b.hi))
    }
}

pub(super) fn check(
    setup: &VerificationSetup<'_>,
    movement: &JointMove<'_>,
    motion: &JointMotion<'_>,
) -> Vec<LimitFinding> {
    let profile = setup.machine.profile();
    let mut findings = Vec::new();
    let mut progress = SharedProgress::default();
    for (i, axis) in profile.linear.iter().enumerate() {
        Axis {
            name: &axis.name,
            travel: Some(axis.travel_mm),
            max_rate: axis.max_rate,
            max_accel: axis.max_accel,
            from: movement.start.linear_mm[i],
            to: movement.end.linear_mm[i],
        }
        .check(movement.duration_s, &mut findings, &mut progress);
    }
    for (i, axis) in profile.rotary.iter().enumerate() {
        Axis {
            name: &axis.name,
            travel: (axis.kind == RotaryKind::Bounded).then_some(axis.travel_deg),
            max_rate: axis.max_rate,
            max_accel: axis.max_accel,
            from: movement.start.rotary_deg[i],
            to: movement.end.rotary_deg[i],
        }
        .check(movement.duration_s, &mut findings, &mut progress);
        if axis.load.is_none() && setup.rotary_workpieces[i].is_none() {
            continue;
        }
        let Some(workpiece) = &setup.rotary_workpieces[i] else {
            findings.push(LimitFinding::MissingWorkpiece {
                axis: axis.name.clone(),
            });
            continue;
        };
        match setup.machine.check_workpiece(i, workpiece) {
            Ok(violations) => {
                findings.extend(
                    violations
                        .into_iter()
                        .map(|violation| LimitFinding::Workpiece {
                            axis: axis.name.clone(),
                            violation,
                        }),
                )
            }
            Err(error) => findings.push(LimitFinding::InvalidWorkpiece {
                axis: axis.name.clone(),
                error,
            }),
        }
    }
    if !findings.iter().any(|finding| {
        matches!(
            finding,
            LimitFinding::MissingRate { .. }
                | LimitFinding::Rate { .. }
                | LimitFinding::RestToRestTime { .. }
        )
    }) {
        findings.extend(progress.check(movement.duration_s));
    }
    let cap = cutting_speed(setup, movement, motion, &mut findings);
    if let (true, Some(cap), Some(accel)) = (findings.is_empty(), cap, progress.acceleration) {
        SharedProgress::tighten(&mut progress.speed, cap);
        if let Some(speed) = progress.speed {
            let reachable = rest_to_rest_distance(I::point(movement.duration_s), speed, accel);
            if let Some(evidence) = exceeds(I::point(1.0), reachable) {
                findings.push(LimitFinding::CuttingRestToRestTime { evidence });
            }
        }
    }
    findings
}
