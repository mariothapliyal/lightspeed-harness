use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::grid::{Grid, Level};

/// No plan holds more arms than this, whatever limit the caller passes.
pub const HARD_ARM_LIMIT: usize = 10_000;

/// How a grid is turned into arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Strategy {
    /// Every combination. Refused if there are more than the limit allows.
    FullFactorial,
    /// The baseline arm (first level of every factor), then each factor moved
    /// through its other levels while the rest stay at baseline.
    OneFactorAtATime,
    /// The full factorial when it fits; otherwise exactly `max_arms` distinct
    /// combinations chosen by `seed`. The same seed always picks the same arms.
    Sampled { seed: u64 },
    /// Stratified space-filling sample where every factor level appears evenly
    /// (floor(n/L) or ceil(n/L) times) across `max_arms` arms. Falls back to
    /// full factorial when the entire grid fits within `max_arms`.
    LatinHypercube { seed: u64 },
}

/// One factor's value in an arm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub factor: String,
    pub level: Level,
}

/// One combination of settings to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Arm {
    /// Position in the plan, from 0.
    pub index: usize,
    /// `arm-0000`, `arm-0001`, ... in plan order.
    pub id: String,
    /// One setting per factor, in grid order.
    pub settings: Vec<Setting>,
}

impl Arm {
    pub fn level(&self, factor: &str) -> Option<&Level> {
        self.settings
            .iter()
            .find(|setting| setting.factor == factor)
            .map(|setting| &setting.level)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub strategy: Strategy,
    pub max_arms: usize,
    /// Size of the full factorial of the grid (`u64::MAX` when saturated for
    /// strategies that do not enumerate the full grid).
    pub combinations: u64,
    /// True when the plan leaves out some of the full factorial.
    pub partial: bool,
    pub arms: Vec<Arm>,
}

impl Plan {
    /// Returns a copy of this plan with its arms in deterministic shuffled
    /// execution order, preserving each arm's stable `id` while updating `index`.
    pub fn shuffled(&self, seed: u64) -> Self {
        let mut arms = self.arms.clone();
        let mut state = seed;
        fisher_yates(&mut arms, &mut state);
        for (index, arm) in arms.iter_mut().enumerate() {
            arm.index = index;
        }
        Self {
            strategy: self.strategy,
            max_arms: self.max_arms,
            combinations: self.combinations,
            partial: self.partial,
            arms,
        }
    }

    /// Repeats each arm `replicates` times for repeated-trial measurement of
    /// experimental variance, refusing counts below 1 or plans exceeding
    /// [`HARD_ARM_LIMIT`].
    pub fn with_replicates(&self, replicates: usize) -> Result<Self, DesignError> {
        if replicates == 0 {
            return Err(DesignError::InvalidReplicates { replicates });
        }
        let total = self
            .arms
            .len()
            .checked_mul(replicates)
            .ok_or(DesignError::InvalidLimit {
                max_arms: HARD_ARM_LIMIT,
            })?;
        if total > HARD_ARM_LIMIT {
            return Err(DesignError::TooManyArms {
                required: total as u64,
                max_arms: HARD_ARM_LIMIT,
            });
        }
        let mut arms = Vec::with_capacity(total);
        for rep in 1..=replicates {
            for arm in &self.arms {
                let index = arms.len();
                let id = if replicates == 1 {
                    arm.id.clone()
                } else {
                    format!("{}-r{rep}", arm.id)
                };
                arms.push(Arm {
                    index,
                    id,
                    settings: arm.settings.clone(),
                });
            }
        }
        Ok(Self {
            strategy: self.strategy,
            max_arms: self.max_arms.max(total),
            combinations: self.combinations,
            partial: self.partial,
            arms,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DesignError {
    #[error("the grid has no factors")]
    NoFactors,
    #[error("a factor has an empty name")]
    EmptyFactorName,
    #[error("factor `{factor}` is listed more than once")]
    DuplicateFactor { factor: String },
    #[error("factor `{factor}` has no levels")]
    NoLevels { factor: String },
    #[error("factor `{factor}` level {index} is not a finite number or non-empty text")]
    InvalidLevel { factor: String, index: usize },
    #[error("factor `{factor}` level {index} repeats an earlier level")]
    DuplicateLevel { factor: String, index: usize },
    #[error("factor `{factor}` needs two different finite ends and 2 to {HARD_ARM_LIMIT} levels that all differ")]
    InvalidRange { factor: String },
    #[error("max_arms must be between 1 and {HARD_ARM_LIMIT}, got {max_arms}")]
    InvalidLimit { max_arms: usize },
    #[error("replicates must be at least 1, got {replicates}")]
    InvalidReplicates { replicates: usize },
    #[error("the plan needs {required} arms but at most {max_arms} are allowed")]
    TooManyArms { required: u64, max_arms: usize },
    #[error("the grid has more combinations than can be counted")]
    GridTooLarge,
    #[error("no arms satisfied the feasibility filter")]
    NoFeasibleArms,
}

impl Grid {
    /// Expands the grid into at most `max_arms` arms.
    ///
    /// Full factorial and sampled arms come out in grid order with the last
    /// factor varying fastest, so stepover [a, b] x feed [x, y] gives (a,x),
    /// (a,y), (b,x), (b,y). One-factor-at-a-time arms start with the baseline
    /// and then take the factors in the order listed: (a,x), (b,x), (a,y).
    pub fn plan(&self, strategy: Strategy, max_arms: usize) -> Result<Plan, DesignError> {
        if max_arms == 0 || max_arms > HARD_ARM_LIMIT {
            return Err(DesignError::InvalidLimit { max_arms });
        }
        self.validate()?;
        let exact_combinations = self.combinations();
        let limit = max_arms as u64;

        let (combinations, choices): (u64, Vec<Vec<usize>>) = match strategy {
            Strategy::FullFactorial => {
                let combinations = exact_combinations.ok_or(DesignError::GridTooLarge)?;
                if combinations > limit {
                    return Err(DesignError::TooManyArms {
                        required: combinations,
                        max_arms,
                    });
                }
                (
                    combinations,
                    (0..combinations).map(|rank| self.unrank(rank)).collect(),
                )
            }
            Strategy::OneFactorAtATime => {
                let required = self
                    .factors
                    .iter()
                    .fold(1u64, |sum, f| sum.saturating_add(f.levels.len() as u64 - 1));
                if required > limit {
                    return Err(DesignError::TooManyArms { required, max_arms });
                }
                let baseline = vec![0usize; self.factors.len()];
                let mut choices = vec![baseline.clone()];
                for (position, factor) in self.factors.iter().enumerate() {
                    for level in 1..factor.levels.len() {
                        let mut choice = baseline.clone();
                        choice[position] = level;
                        choices.push(choice);
                    }
                }
                (exact_combinations.unwrap_or(u64::MAX), choices)
            }
            Strategy::Sampled { seed } => {
                let combinations = exact_combinations.ok_or(DesignError::GridTooLarge)?;
                let choices = if combinations <= limit {
                    (0..combinations).map(|rank| self.unrank(rank)).collect()
                } else {
                    sample_ranks(seed, combinations, max_arms)
                        .into_iter()
                        .map(|rank| self.unrank(rank))
                        .collect()
                };
                (combinations, choices)
            }
            Strategy::LatinHypercube { seed } => {
                let choices = if let Some(combinations) = exact_combinations {
                    if combinations <= limit {
                        (0..combinations).map(|rank| self.unrank(rank)).collect()
                    } else {
                        self.latin_hypercube(seed, max_arms)
                    }
                } else {
                    self.latin_hypercube(seed, max_arms)
                };
                (exact_combinations.unwrap_or(u64::MAX), choices)
            }
        };

        let arms: Vec<Arm> = choices
            .into_iter()
            .enumerate()
            .map(|(index, choice)| Arm {
                index,
                id: format!("arm-{index:04}"),
                settings: self.settings_for(&choice),
            })
            .collect();

        Ok(Plan {
            strategy,
            max_arms,
            combinations,
            partial: exact_combinations.is_none_or(|total| (arms.len() as u64) < total),
            arms,
        })
    }

    /// Expands the grid and keeps only arms that satisfy `keep`, refusing when
    /// no arms are feasible.
    pub fn plan_filtered<F>(
        &self,
        strategy: Strategy,
        max_arms: usize,
        keep: F,
    ) -> Result<Plan, DesignError>
    where
        F: Fn(&[Setting]) -> bool,
    {
        let mut plan = self.plan(strategy, max_arms)?;
        let kept: Vec<Arm> = plan
            .arms
            .into_iter()
            .filter(|arm| keep(&arm.settings))
            .enumerate()
            .map(|(index, mut arm)| {
                arm.index = index;
                arm.id = format!("arm-{index:04}");
                arm
            })
            .collect();
        if kept.is_empty() {
            return Err(DesignError::NoFeasibleArms);
        }
        plan.partial = plan.partial || (kept.len() as u64) < plan.combinations;
        plan.arms = kept;
        Ok(plan)
    }

    fn settings_for(&self, choice: &[usize]) -> Vec<Setting> {
        self.factors
            .iter()
            .zip(choice)
            .filter_map(|(factor, &level)| {
                factor.levels.get(level).map(|level| Setting {
                    factor: factor.name.clone(),
                    level: level.clone(),
                })
            })
            .collect()
    }

    fn latin_hypercube(&self, seed: u64, count: usize) -> Vec<Vec<usize>> {
        let mut state = seed;
        let columns: Vec<Vec<usize>> = self
            .factors
            .iter()
            .map(|factor| {
                let levels = factor.levels.len();
                let mut col: Vec<usize> = (0..count).map(|i| i % levels).collect();
                fisher_yates(&mut col, &mut state);
                col
            })
            .collect();
        let mut rows: Vec<Vec<usize>> = (0..count)
            .map(|row| columns.iter().map(|col| col[row]).collect())
            .collect();
        let n = rows.len();
        let f = self.factors.len();
        // The same seed always picks the same arms: first resolve duplicates
        // exactly as earlier releases did, swapping one column entry with a
        // later row. Only when that leaves duplicates does the fuller search
        // below run.
        let mut seen: HashSet<Vec<usize>> = HashSet::with_capacity(n);
        for i in 0..n {
            if seen.insert(rows[i].clone()) {
                continue;
            }
            'first: for col in 0..f {
                for j in (i + 1)..n {
                    let (a, b) = (rows[i][col], rows[j][col]);
                    if a == b {
                        continue;
                    }
                    rows[i][col] = b;
                    rows[j][col] = a;
                    if !seen.contains(&rows[i]) && rows[i] != rows[j] {
                        seen.insert(rows[i].clone());
                        break 'first;
                    }
                    rows[i][col] = a;
                    rows[j][col] = b;
                }
            }
        }
        // A processed row never changes again, so every row is distinct
        // exactly when every row went into `seen`.
        if seen.len() == n {
            return rows;
        }
        // Resolve the remaining duplicate rows deterministically by swapping
        // column entries between rows while preserving exact column level counts.
        seen.clear();
        let mut in_seen = vec![false; n];
        let mut dups = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            if seen.insert(row.clone()) {
                in_seen[i] = true;
            } else {
                dups.push(i);
            }
        }
        // Pass 1: resolve every duplicate possible with a single column swap.
        let mut remaining = Vec::new();
        for i in dups {
            if in_seen[i] {
                continue;
            }
            if seen.insert(rows[i].clone()) {
                in_seen[i] = true;
                continue;
            }
            let mut resolved = false;
            'resolve: for col in 0..f {
                for j in ((i + 1)..n).chain(0..i) {
                    let a = rows[i][col];
                    let b = rows[j][col];
                    if a == b {
                        continue;
                    }
                    rows[i][col] = b;
                    rows[j][col] = a;
                    let ok = rows[i] != rows[j]
                        && !seen.contains(&rows[i])
                        && (!in_seen[j] || !seen.contains(&rows[j]));
                    if ok {
                        if in_seen[j] {
                            rows[j][col] = b;
                            seen.remove(&rows[j]);
                            rows[j][col] = a;
                            seen.insert(rows[j].clone());
                        }
                        seen.insert(rows[i].clone());
                        in_seen[i] = true;
                        resolved = true;
                        break 'resolve;
                    }
                    rows[i][col] = a;
                    rows[j][col] = b;
                }
            }
            if !resolved {
                remaining.push(i);
            }
        }
        // Pass 2 (ultra-dense grids where missing combinations are >=2 edits away):
        // perform bounded column-preserving augmenting walks until all duplicates clear.
        let mut walk_state = state ^ 0xA5A5_5A5A_1234_5678;
        let max_steps = remaining.len().saturating_mul(64).max(64);
        let mut steps = 0usize;
        while let Some(i) = remaining.pop() {
            if in_seen[i] {
                continue;
            }
            if seen.insert(rows[i].clone()) {
                in_seen[i] = true;
                continue;
            }
            let mut resolved = false;
            'direct: for col in 0..f {
                for j in ((i + 1)..n).chain(0..i) {
                    let a = rows[i][col];
                    let b = rows[j][col];
                    if a == b {
                        continue;
                    }
                    rows[i][col] = b;
                    rows[j][col] = a;
                    let ok = rows[i] != rows[j]
                        && !seen.contains(&rows[i])
                        && (!in_seen[j] || !seen.contains(&rows[j]));
                    if ok {
                        if in_seen[j] {
                            rows[j][col] = b;
                            seen.remove(&rows[j]);
                            rows[j][col] = a;
                            seen.insert(rows[j].clone());
                        }
                        seen.insert(rows[i].clone());
                        in_seen[i] = true;
                        resolved = true;
                        break 'direct;
                    }
                    rows[i][col] = a;
                    rows[j][col] = b;
                }
            }
            if resolved || steps >= max_steps {
                continue;
            }
            // No 1-hop swap worked; kick along a deterministic column swap to escape
            // the local neighborhood while keeping exact column level counts.
            let col = (splitmix64(&mut walk_state) as usize) % f;
            let start_j = (splitmix64(&mut walk_state) as usize) % n;
            let mut kicked = false;
            for offset in 0..n {
                let j = (start_j + offset) % n;
                if j == i || rows[i][col] == rows[j][col] {
                    continue;
                }
                let a = rows[i][col];
                let b = rows[j][col];
                if in_seen[j] {
                    seen.remove(&rows[j]);
                    in_seen[j] = false;
                }
                rows[i][col] = b;
                rows[j][col] = a;
                if seen.insert(rows[i].clone()) {
                    in_seen[i] = true;
                } else {
                    remaining.push(i);
                }
                if seen.insert(rows[j].clone()) {
                    in_seen[j] = true;
                } else {
                    remaining.push(j);
                }
                kicked = true;
                break;
            }
            if !kicked {
                break;
            }
            steps += 1;
        }
        rows
    }

    /// Level index per factor for the `rank`-th combination, last factor fastest.
    fn unrank(&self, mut rank: u64) -> Vec<usize> {
        let mut choice = vec![0usize; self.factors.len()];
        for (slot, factor) in choice.iter_mut().zip(&self.factors).rev() {
            let radix = factor.levels.len() as u64;
            *slot = (rank % radix) as usize;
            rank /= radix;
        }
        choice
    }
}

fn fisher_yates<T>(items: &mut [T], state: &mut u64) {
    for i in (1..items.len()).rev() {
        let bound = (i + 1) as u64;
        let zone = u64::MAX - u64::MAX % bound;
        let pick = loop {
            let draw = splitmix64(state);
            if draw < zone {
                break (draw % bound) as usize;
            }
        };
        items.swap(i, pick);
    }
}

/// `count` distinct ranks below `total`, ascending. Requires `count < total`.
fn sample_ranks(seed: u64, total: u64, count: usize) -> Vec<u64> {
    let mut state = seed;
    // Largest multiple of `total` that fits, so `% total` is unbiased.
    let zone = u64::MAX - u64::MAX % total;
    let mut picked = BTreeSet::new();
    while picked.len() < count {
        let draw = splitmix64(&mut state);
        if draw < zone {
            picked.insert(draw % total);
        }
    }
    picked.into_iter().collect()
}

/// SplitMix64, fixed here so plans never change with a dependency upgrade.
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Factor, Grid, Level};

    /// origin/main's latin hypercube, kept to check the same seed still picks
    /// the same arms wherever it gave no duplicates.
    fn latin_hypercube_main(grid: &Grid, seed: u64, count: usize) -> Vec<Vec<usize>> {
        let mut state = seed;
        let columns: Vec<Vec<usize>> = grid
            .factors
            .iter()
            .map(|factor| {
                let levels = factor.levels.len();
                let mut col: Vec<usize> = (0..count).map(|i| i % levels).collect();
                fisher_yates(&mut col, &mut state);
                col
            })
            .collect();
        let mut rows: Vec<Vec<usize>> = (0..count)
            .map(|row| columns.iter().map(|col| col[row]).collect())
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..rows.len() {
            if seen.insert(rows[i].clone()) {
                continue;
            }
            'resolve: for col in 0..grid.factors.len() {
                for j in (i + 1)..rows.len() {
                    if rows[i][col] == rows[j][col] {
                        continue;
                    }
                    let mut cand_i = rows[i].clone();
                    let mut cand_j = rows[j].clone();
                    std::mem::swap(&mut cand_i[col], &mut cand_j[col]);
                    if !seen.contains(&cand_i) && cand_i != cand_j {
                        rows[i] = cand_i;
                        rows[j] = cand_j;
                        seen.insert(rows[i].clone());
                        break 'resolve;
                    }
                }
            }
        }
        rows
    }

    #[test]
    fn latin_hypercube_matches_main_wherever_main_had_no_duplicates() {
        let numbers = |n: usize| (0..n).map(|i| Level::Number(i as f64)).collect::<Vec<_>>();
        let mut state = 0x1a7_1e5u64;
        let (mut same, mut resolved) = (0, 0);
        for case in 0..3000 {
            let factors = 1 + (splitmix64(&mut state) % 4) as usize;
            let levels: Vec<usize> = (0..factors)
                .map(|_| 2 + (splitmix64(&mut state) % 4) as usize)
                .collect();
            let total: usize = levels.iter().product();
            let count = 1 + (splitmix64(&mut state) as usize) % total;
            let seed = splitmix64(&mut state);
            let grid = Grid::new(
                levels
                    .iter()
                    .enumerate()
                    .map(|(i, &n)| Factor::new(format!("f{i}"), numbers(n)))
                    .collect::<Vec<_>>(),
            );
            let old = latin_hypercube_main(&grid, seed, count);
            let new = grid.latin_hypercube(seed, count);
            let distinct = |rows: &[Vec<usize>]| rows.iter().collect::<HashSet<_>>().len();
            if distinct(&old) == count {
                assert_eq!(new, old, "case {case}: levels {levels:?} count {count}");
                same += 1;
            } else {
                assert_eq!(distinct(&new), count, "case {case}: levels {levels:?}");
                for col in 0..factors {
                    let tally = |rows: &[Vec<usize>]| {
                        let mut t = vec![0; levels[col]];
                        rows.iter().for_each(|row| t[row[col]] += 1);
                        t
                    };
                    assert_eq!(tally(&new), tally(&old));
                }
                resolved += 1;
            }
        }
        assert!(same > 0 && resolved > 0, "{same} {resolved}");

        // The reported case: levels [4, 4], seed 15, 11 arms.
        let grid = Grid::new(vec![
            Factor::new("a", numbers(4)),
            Factor::new("b", numbers(4)),
        ]);
        let old = latin_hypercube_main(&grid, 15, 11);
        assert_eq!(old.iter().collect::<HashSet<_>>().len(), 11);
        assert_eq!(grid.latin_hypercube(15, 11), old);
    }

    #[test]
    fn latin_hypercube_resolves_all_duplicates_including_tail_rows() {
        // 3x3x3 = 27 combinations; requesting 26 arms forces many collisions,
        // frequently landing on the final row.
        let grid = Grid::new(vec![
            Factor::new(
                "a",
                vec![Level::Number(1.0), Level::Number(2.0), Level::Number(3.0)],
            ),
            Factor::new(
                "b",
                vec![Level::Number(1.0), Level::Number(2.0), Level::Number(3.0)],
            ),
            Factor::new(
                "c",
                vec![Level::Number(1.0), Level::Number(2.0), Level::Number(3.0)],
            ),
        ]);
        for seed in 0..32u64 {
            let plan = grid.plan(Strategy::LatinHypercube { seed }, 26).unwrap();
            assert_eq!(plan.arms.len(), 26);
            let unique: HashSet<String> = plan
                .arms
                .iter()
                .map(|arm| serde_json::to_string(&arm.settings).unwrap())
                .collect();
            assert_eq!(unique.len(), 26, "seed {seed} produced duplicate arm(s)");
        }
    }
}
