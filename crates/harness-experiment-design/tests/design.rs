#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeSet;

use harness_experiment_design::{DesignError, Factor, Grid, Level, Plan, Strategy, HARD_ARM_LIMIT};

fn stepover_feed() -> Grid {
    Grid::new([
        Factor::new("stepover_mm", [0.5, 1.0, 2.0]),
        Factor::new("feed_mm_min", [800.0, 1200.0]),
    ])
}

fn pairs(plan: &Plan) -> Vec<(f64, f64)> {
    plan.arms
        .iter()
        .map(|arm| {
            let number = |name: &str| match arm.level(name) {
                Some(Level::Number(value)) => *value,
                other => panic!("{name}: {other:?}"),
            };
            (number("stepover_mm"), number("feed_mm_min"))
        })
        .collect()
}

#[test]
fn full_factorial_lists_every_combination_last_factor_fastest() {
    let plan = stepover_feed().plan(Strategy::FullFactorial, 6).unwrap();
    assert_eq!(
        pairs(&plan),
        vec![
            (0.5, 800.0),
            (0.5, 1200.0),
            (1.0, 800.0),
            (1.0, 1200.0),
            (2.0, 800.0),
            (2.0, 1200.0)
        ]
    );
    assert_eq!(plan.combinations, 6);
    assert!(!plan.partial);
    let ids: Vec<&str> = plan.arms.iter().map(|arm| arm.id.as_str()).collect();
    assert_eq!(
        ids,
        ["arm-0000", "arm-0001", "arm-0002", "arm-0003", "arm-0004", "arm-0005"]
    );
    assert_eq!(plan.arms[3].index, 3);
}

#[test]
fn full_factorial_over_the_limit_is_refused_not_truncated() {
    assert_eq!(
        stepover_feed().plan(Strategy::FullFactorial, 5),
        Err(DesignError::TooManyArms {
            required: 6,
            max_arms: 5
        })
    );
}

#[test]
fn one_factor_at_a_time_moves_one_factor_from_the_baseline() {
    let plan = stepover_feed().plan(Strategy::OneFactorAtATime, 4).unwrap();
    assert_eq!(
        pairs(&plan),
        vec![(0.5, 800.0), (1.0, 800.0), (2.0, 800.0), (0.5, 1200.0)]
    );
    assert!(plan.partial);
    assert_eq!(
        stepover_feed().plan(Strategy::OneFactorAtATime, 3),
        Err(DesignError::TooManyArms {
            required: 4,
            max_arms: 3
        })
    );
}

fn big_grid() -> Grid {
    Grid::new([
        Factor::linspace("stepover_mm", 0.2, 2.0, 10).unwrap(),
        Factor::linspace("feed_mm_min", 500.0, 2000.0, 16).unwrap(),
        Factor::new("strategy", ["adaptive", "raster", "spiral"]),
        Factor::linspace("depth_mm", 0.5, 4.0, 8).unwrap(),
    ])
}

#[test]
fn sampled_plan_is_bounded_distinct_and_repeatable() {
    let grid = big_grid();
    let plan = grid.plan(Strategy::Sampled { seed: 7 }, 25).unwrap();
    assert_eq!(plan.combinations, 3840);
    assert!(plan.partial);
    assert_eq!(plan.arms.len(), 25);
    assert!(plan.arms.iter().all(|arm| arm.settings.len() == 4));

    let distinct: BTreeSet<String> = plan
        .arms
        .iter()
        .map(|arm| serde_json::to_string(&arm.settings).unwrap())
        .collect();
    assert_eq!(distinct.len(), 25);

    assert_eq!(plan, grid.plan(Strategy::Sampled { seed: 7 }, 25).unwrap());
    assert_ne!(
        plan.arms,
        grid.plan(Strategy::Sampled { seed: 8 }, 25).unwrap().arms
    );
}

#[test]
fn sampled_plan_is_pinned_to_known_arms() {
    // Guards against the generator or ordering changing between releases.
    let grid = Grid::new([
        Factor::new("a", [0.0, 1.0, 2.0, 3.0, 4.0]),
        Factor::new("b", [0.0, 1.0, 2.0, 3.0, 4.0]),
    ]);
    let plan = grid.plan(Strategy::Sampled { seed: 1 }, 4).unwrap();
    let ranks: Vec<u64> = plan
        .arms
        .iter()
        .map(|arm| match (arm.level("a"), arm.level("b")) {
            (Some(Level::Number(a)), Some(Level::Number(b))) => (*a * 5.0 + *b) as u64,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ranks, PINNED_RANKS);
}

const PINNED_RANKS: [u64; 4] = [10, 11, 15, 19];

#[test]
fn sampled_plan_is_the_full_factorial_when_it_fits() {
    let grid = stepover_feed();
    let sampled = grid.plan(Strategy::Sampled { seed: 99 }, 6).unwrap();
    let full = grid.plan(Strategy::FullFactorial, 6).unwrap();
    assert_eq!(sampled.arms, full.arms);
    assert!(!sampled.partial);
}

#[test]
fn sampling_one_short_of_everything_terminates() {
    let plan = stepover_feed()
        .plan(Strategy::Sampled { seed: 0 }, 5)
        .unwrap();
    assert_eq!(plan.arms.len(), 5);
    let all = pairs(&stepover_feed().plan(Strategy::FullFactorial, 6).unwrap());
    let mut last = None;
    for pair in pairs(&plan) {
        let position = all.iter().position(|candidate| *candidate == pair);
        assert!(
            position.is_some() && position > last,
            "sampled arms keep grid order"
        );
        last = position;
    }
}

#[test]
fn linspace_hits_both_ends_and_can_step_down() {
    let up = Factor::linspace("feed", 0.1, 0.7, 4).unwrap();
    assert_eq!(up.levels.first(), Some(&Level::Number(0.1)));
    assert_eq!(up.levels.last(), Some(&Level::Number(0.7)));
    assert_eq!(up.levels.len(), 4);
    let down = Factor::linspace("feed", 3.0, 1.0, 3).unwrap();
    assert_eq!(
        down.levels,
        vec![Level::Number(3.0), Level::Number(2.0), Level::Number(1.0)]
    );
    for (first, last, count) in [
        (1.0, 1.0, 3),
        (1.0, 2.0, 1),
        (f64::NAN, 2.0, 3),
        (0.0, f64::INFINITY, 3),
    ] {
        assert_eq!(
            Factor::linspace("feed", first, last, count),
            Err(DesignError::InvalidRange {
                factor: "feed".into()
            })
        );
    }
}

#[test]
fn linspace_is_exact_across_the_whole_double_range() {
    let values = |first: f64, last: f64, count: usize| -> Option<Vec<u64>> {
        let factor = Factor::linspace("x", first, last, count).ok()?;
        Some(
            factor
                .levels
                .iter()
                .map(|level| match level {
                    Level::Number(value) => value.to_bits(),
                    Level::Text(_) => panic!("numeric levels expected"),
                })
                .collect(),
        )
    };
    let tiny = f64::from_bits(1);

    // The smallest and largest doubles together: neither end is disturbed.
    assert_eq!(values(tiny, f64::MAX, 2).unwrap(), [1, f64::MAX.to_bits()]);
    assert_eq!(
        values(tiny, f64::MAX, 3).unwrap(),
        [1, 0x7FDF_FFFF_FFFF_FFFF, f64::MAX.to_bits()]
    );
    // A level halfway between two doubles rounds to the even one.
    assert_eq!(values(0.0, 3.0 * tiny, 3).unwrap(), [0, 2, 3]);
    // The exact thirds of 0..1, correctly rounded.
    assert_eq!(
        values(0.0, 1.0, 4).unwrap(),
        [
            0,
            (1.0_f64 / 3.0).to_bits(),
            (2.0_f64 / 3.0).to_bits(),
            1.0_f64.to_bits()
        ]
    );

    let ends = [
        0.0,
        tiny,
        37.0 * tiny,
        f64::MIN_POSITIVE,
        f64::MIN_POSITIVE - tiny,
        1e-300,
        0.1,
        1.0,
        1e300,
        f64::MAX / 2.0,
        f64::MAX,
    ];
    let signed = ends
        .iter()
        .flat_map(|end| [*end, -*end])
        .collect::<Vec<_>>();
    let mut accepted = 0;
    for &first in &signed {
        for &last in &signed {
            for count in [2, 3, 4, 7, 10, 257] {
                let Some(levels) = values(first, last, count) else {
                    continue;
                };
                accepted += 1;
                let case = format!("{first:?} to {last:?} in {count}");
                assert_eq!(levels[0], (first + 0.0).to_bits(), "{case}");
                assert_eq!(levels[count - 1], (last + 0.0).to_bits(), "{case}");
                // The same range backwards is the same levels backwards.
                let mut backwards = values(last, first, count).unwrap();
                backwards.reverse();
                assert_eq!(levels, backwards, "{case}");
                // The mirrored range is the mirrored levels.
                let mirrored = values(-first, -last, count)
                    .unwrap()
                    .into_iter()
                    .map(|bits| (0.0 - f64::from_bits(bits)).to_bits())
                    .collect::<Vec<_>>();
                assert_eq!(levels, mirrored, "{case}");
            }
        }
    }
    // Only ranges too narrow for the count are refused.
    assert!(accepted > 2000, "{accepted} ranges accepted");
    assert_eq!(values(tiny, 3.0 * tiny, 4), None);
}

#[test]
fn linspace_survives_extreme_ranges_and_counts() {
    let wide = Factor::linspace("x", -f64::MAX, f64::MAX, 3).unwrap();
    assert_eq!(
        wide.levels,
        vec![
            Level::Number(-f64::MAX),
            Level::Number(0.0),
            Level::Number(f64::MAX)
        ]
    );

    let refused = Err(DesignError::InvalidRange { factor: "x".into() });
    // Adjacent floats: there is no third distinct value between them.
    let next = f64::from_bits(1.0_f64.to_bits() + 1);
    assert_eq!(Factor::linspace("x", 1.0, next, 3), refused);
    assert_eq!(Factor::linspace("x", next, 1.0, 3), refused);
    assert_eq!(Factor::linspace("x", 1.0, next, 2).unwrap().levels.len(), 2);

    assert_eq!(Factor::linspace("x", 0.0, 1.0, usize::MAX), refused);
    assert_eq!(Factor::linspace("x", 0.0, 1.0, HARD_ARM_LIMIT + 1), refused);
    let most = Factor::linspace("x", 0.0, 1.0, HARD_ARM_LIMIT).unwrap();
    assert_eq!(most.levels.len(), HARD_ARM_LIMIT);
    assert!(Grid::new([most])
        .plan(Strategy::FullFactorial, HARD_ARM_LIMIT)
        .is_ok());
}

#[test]
fn linspace_keeps_exactly_spaced_levels_exact() {
    let bits = |factor: Factor| -> Vec<u64> {
        factor
            .levels
            .iter()
            .map(|level| match level {
                Level::Number(value) => value.to_bits(),
                other => panic!("{other:?}"),
            })
            .collect()
    };
    let start = 1.25_f64.to_bits();
    let adjacent =
        Factor::linspace("x", f64::from_bits(start), f64::from_bits(start + 3), 4).unwrap();
    assert_eq!(bits(adjacent), [start, start + 1, start + 2, start + 3]);
    let down = Factor::linspace("x", f64::from_bits(start + 3), f64::from_bits(start), 4).unwrap();
    assert_eq!(bits(down), [start + 3, start + 2, start + 1, start]);
    let subnormal = Factor::linspace("x", f64::from_bits(1), f64::from_bits(5), 5).unwrap();
    assert_eq!(bits(subnormal), [1, 2, 3, 4, 5]);

    // A span that is finite but overflows when multiplied by the step number.
    let huge = Factor::linspace("x", 0.0, f64::MAX, 5).unwrap();
    assert_eq!(huge.levels[2], Level::Number(f64::MAX / 2.0));
    let tenths = Factor::linspace("x", 0.0, 1.0, 11).unwrap();
    assert_eq!(tenths.levels[3], Level::Number(0.3));
    assert_eq!(tenths.levels[7], Level::Number(0.7));

    // Zero is a level whenever the ends put it exactly on a step.
    let through_zero = Factor::linspace("x", -1.08, 0.81, 8).unwrap();
    assert_eq!(through_zero.levels[4], Level::Number(0.0));
    let quarters = Factor::linspace("x", -0.75, 0.5, 6).unwrap();
    assert_eq!(
        bits(quarters)
            .into_iter()
            .map(f64::from_bits)
            .collect::<Vec<_>>(),
        [-0.75, -0.5, -0.25, 0.0, 0.25, 0.5]
    );
    let top = Factor::linspace("x", f64::MAX / 2.0, f64::MAX, 3).unwrap();
    assert_eq!(top.levels[1], Level::Number(f64::MAX * 0.75));

    // A sweep symmetric about zero contains zero and mirrors itself.
    for count in [3, 5, 7, 9, 101] {
        let sweep = Factor::linspace("x", -1.9, 1.9, count).unwrap();
        assert_eq!(
            sweep.levels[count / 2],
            Level::Number(0.0),
            "{count} levels"
        );
        let values = bits(sweep)
            .into_iter()
            .map(f64::from_bits)
            .collect::<Vec<_>>();
        for (low, high) in values.iter().zip(values.iter().rev()) {
            assert_eq!(*low, -*high, "{count} levels");
        }
    }
}

#[test]
fn bad_grids_and_limits_are_refused() {
    let plan = |grid: Grid| grid.plan(Strategy::FullFactorial, 10);
    let none: [f64; 0] = [];
    assert_eq!(plan(Grid::new([])), Err(DesignError::NoFactors));
    assert_eq!(
        plan(Grid::new([Factor::new(" ", [1.0])])),
        Err(DesignError::EmptyFactorName)
    );
    assert_eq!(
        plan(Grid::new([Factor::new("feed", none)])),
        Err(DesignError::NoLevels {
            factor: "feed".into()
        })
    );
    assert_eq!(
        plan(Grid::new([Factor::new("feed", [1.0, f64::NAN])])),
        Err(DesignError::InvalidLevel {
            factor: "feed".into(),
            index: 1
        })
    );
    assert_eq!(
        plan(Grid::new([Factor::new("tool", ["a", ""])])),
        Err(DesignError::InvalidLevel {
            factor: "tool".into(),
            index: 1
        })
    );
    assert_eq!(
        plan(Grid::new([Factor::new("feed", [0.0, 1.0, -0.0])])),
        Err(DesignError::DuplicateLevel {
            factor: "feed".into(),
            index: 2
        })
    );
    assert_eq!(
        plan(Grid::new([
            Factor::new("feed", [1.0]),
            Factor::new("feed", [2.0])
        ])),
        Err(DesignError::DuplicateFactor {
            factor: "feed".into()
        })
    );
    for max_arms in [0, HARD_ARM_LIMIT + 1] {
        assert_eq!(
            stepover_feed().plan(Strategy::FullFactorial, max_arms),
            Err(DesignError::InvalidLimit { max_arms })
        );
    }
}

#[test]
fn a_grid_too_large_to_count_is_refused() {
    let wide: Vec<f64> = (0..70_000).map(f64::from).collect();
    let grid = Grid::new((0..4).map(|i| Factor::new(format!("f{i}"), wide.clone())));
    assert_eq!(grid.combinations(), None);
    assert_eq!(
        grid.plan(Strategy::Sampled { seed: 1 }, 10),
        Err(DesignError::GridTooLarge)
    );
}

#[test]
fn grid_and_plan_round_trip_through_json() {
    let json = r#"{"factors":[
        {"name":"stepover_mm","levels":[0.5,1.0]},
        {"name":"tool","levels":["6mm flat","6mm ball"]}]}"#;
    let grid: Grid = serde_json::from_str(json).unwrap();
    assert_eq!(grid.factors[1].levels[0], Level::Text("6mm flat".into()));
    let plan = grid.plan(Strategy::Sampled { seed: 3 }, 3).unwrap();
    let text = serde_json::to_string(&plan).unwrap();
    assert!(
        text.contains(r#""strategy":{"kind":"sampled","seed":3}"#),
        "{text}"
    );
    assert_eq!(serde_json::from_str::<Plan>(&text).unwrap(), plan);
}

#[test]
fn shuffled_replicates_lhs_filtered_huge_grids_and_trimmed_duplicates() {
    // 1. Deterministic shuffling changes run order while keeping arm IDs and settings intact.
    let base = stepover_feed().plan(Strategy::FullFactorial, 6).unwrap();
    let s1 = base.shuffled(42);
    let s2 = base.shuffled(42);
    assert_eq!(s1, s2);
    assert_ne!(pairs(&s1), pairs(&base));
    assert_eq!(
        s1.arms.iter().map(|a| a.index).collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 4, 5]
    );
    let ids: BTreeSet<&str> = s1.arms.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids.len(), 6);

    // 2. Replicates repeat every arm and refuse 0.
    assert_eq!(
        base.with_replicates(0),
        Err(DesignError::InvalidReplicates { replicates: 0 })
    );
    let reps = base.with_replicates(3).unwrap();
    assert_eq!(reps.arms.len(), 18);
    assert_eq!(reps.arms[0].id, "arm-0000-r1");
    assert_eq!(reps.arms[6].id, "arm-0000-r2");
    assert_eq!(reps.arms[12].id, "arm-0000-r3");

    // 3. LatinHypercube covers every level of every factor evenly.
    let grid = big_grid();
    let lhs = grid
        .plan(Strategy::LatinHypercube { seed: 99 }, 30)
        .unwrap();
    assert_eq!(lhs.arms.len(), 30);
    assert!(lhs.partial);
    for factor in &grid.factors {
        let seen: BTreeSet<String> = lhs
            .arms
            .iter()
            .map(|arm| serde_json::to_string(arm.level(&factor.name).unwrap()).unwrap())
            .collect();
        assert_eq!(
            seen.len(),
            factor.levels.len(),
            "LHS missed a level for {}",
            factor.name
        );
    }

    // 4. plan_filtered removes infeasible settings and refuses empty feasible sets.
    let filtered = stepover_feed()
        .plan_filtered(Strategy::FullFactorial, 6, |settings| {
            let stepover = match settings[0].level {
                Level::Number(v) => v,
                _ => 0.0,
            };
            let feed = match settings[1].level {
                Level::Number(v) => v,
                _ => 0.0,
            };
            stepover * feed <= 1600.0
        })
        .unwrap();
    assert_eq!(filtered.arms.len(), 5);
    assert!(filtered.partial);
    assert_eq!(
        stepover_feed().plan_filtered(Strategy::FullFactorial, 6, |_| false),
        Err(DesignError::NoFeasibleArms)
    );

    // 5. Huge 25x10 grid (> u64::MAX combinations) succeeds for OFAT and LatinHypercube.
    let huge =
        Grid::new((0..25).map(|i| Factor::linspace(format!("f{i}"), 1.0, 10.0, 10).unwrap()));
    assert_eq!(huge.combinations(), None);
    let ofat = huge.plan(Strategy::OneFactorAtATime, 300).unwrap();
    assert_eq!(ofat.arms.len(), 1 + 25 * 9);
    assert!(ofat.partial);
    let huge_lhs = huge.plan(Strategy::LatinHypercube { seed: 7 }, 20).unwrap();
    assert_eq!(huge_lhs.arms.len(), 20);
    assert!(huge_lhs.partial);

    // 6. Trimmed duplicate levels and factor names are refused.
    assert_eq!(
        Grid::new([Factor::new("mat", ["6061", " 6061 "])]).plan(Strategy::FullFactorial, 10),
        Err(DesignError::DuplicateLevel {
            factor: "mat".into(),
            index: 1
        })
    );
    assert_eq!(
        Grid::new([Factor::new("feed", [1.0]), Factor::new(" feed ", [2.0])])
            .plan(Strategy::FullFactorial, 10),
        Err(DesignError::DuplicateFactor {
            factor: " feed ".into()
        })
    );
}
