//! Experiment design for the R&D harness: turns a parameter grid (for example
//! stepover x feed) into the list of arms an experiment will run.
//!
//! The output is bounded and deterministic. The caller states the most arms it
//! will accept, and the same grid, strategy and limit always give the same arms
//! in the same order. Nothing here reads a clock, a file or a random source.
//!
//! This crate only plans. It does not know what a factor means, so it does not
//! check that a level is safe to cut with.

mod grid;
mod plan;

pub use grid::{Factor, Grid, Level};
pub use plan::{Arm, DesignError, Plan, Setting, Strategy, HARD_ARM_LIMIT};
