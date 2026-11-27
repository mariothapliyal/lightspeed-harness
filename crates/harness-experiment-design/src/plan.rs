use std::collections::BTreeSet;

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
    /// Size of the full factorial of the grid.
    pub combinations: u64,
    /// True when the plan leaves out some of the full factorial.
    pub partial: bool,
    pub arms: Vec<Arm>,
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
    #[error("the plan needs {required} arms but at most {max_arms} are allowed")]
    TooManyArms { required: u64, max_arms: usize },
    #[error("the grid has more combinations than can be counted")]
    GridTooLarge,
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
        let combinations = self.combinations().ok_or(DesignError::GridTooLarge)?;
        let limit = max_arms as u64;

        let choices: Vec<Vec<usize>> = match strategy {
            Strategy::FullFactorial => {
                if combinations > limit {
                    return Err(DesignError::TooManyArms {
                        required: combinations,
                        max_arms,
                    });
                }
                (0..combinations).map(|rank| self.unrank(rank)).collect()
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
                choices
            }
            Strategy::Sampled { seed } => {
                if combinations <= limit {
                    (0..combinations).map(|rank| self.unrank(rank)).collect()
                } else {
                    sample_ranks(seed, combinations, max_arms)
                        .into_iter()
                        .map(|rank| self.unrank(rank))
                        .collect()
                }
            }
        };

        let arms: Vec<Arm> = choices
            .into_iter()
            .enumerate()
            .map(|(index, choice)| Arm {
                index,
                id: format!("arm-{index:04}"),
                settings: self
                    .factors
                    .iter()
                    .zip(choice)
                    .filter_map(|(factor, level)| {
                        factor.levels.get(level).map(|level| Setting {
                            factor: factor.name.clone(),
                            level: level.clone(),
                        })
                    })
                    .collect(),
            })
            .collect();

        Ok(Plan {
            strategy,
            max_arms,
            combinations,
            partial: (arms.len() as u64) < combinations,
            arms,
        })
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
