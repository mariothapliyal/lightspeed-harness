use super::{Evidence, JointMove, VerificationSetup};
use crate::stock::interval::Interval as I;
use crate::stock::volume::{units, width};
use crate::{RotaryKind, Travel, WorkpieceError, WorkpieceViolation};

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
    fn include(&mut self, distance: I, speed: I, accel: Option<f64>) {
        fn tighten(bound: &mut Option<I>, next: I) {
            *bound = Some(bound.map_or(next, |i| I::new(i.lo.min(next.lo), i.hi.min(next.hi))));
        }

        self.moving_axes += 1;
        tighten(&mut self.speed, speed / distance);
        if let Some(accel) = accel {
            tighten(&mut self.acceleration, I::point(accel) / distance);
        }
    }

    fn check(self, duration_s: f64) -> Option<LimitFinding> {
        if self.moving_axes < 2 {
            return None;
        }
        let reachable =
            rest_to_rest_distance(I::point(duration_s), self.speed?, self.acceleration?);
        exceeds(I::point(1.0), reachable)
            .map(|evidence| LimitFinding::SynchronizedRestToRestTime { evidence })
    }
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

pub(super) fn check(setup: &VerificationSetup<'_>, movement: &JointMove<'_>) -> Vec<LimitFinding> {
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
    findings
}
