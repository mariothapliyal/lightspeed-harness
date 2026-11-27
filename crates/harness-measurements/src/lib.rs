//! Readers for measurement and simulation reports. A report file (CSV or
//! JSON) becomes a list of named metric values with units, labelled measured
//! or simulated and tied to the SHA-256 of the file's bytes, so trial numbers
//! come from files instead of being typed. A reader refuses a file it would
//! have to guess about: a missing or unknown unit, a value that is not a
//! finite number, a repeated metric, or an undeclared kind.

mod csv;
mod error;
mod json;
mod report;
mod unit;

pub use error::{LookupError, ReadError};
pub use report::{
    read_csv, read_json, read_path, Format, Metric, MetricKind, ReadOptions, Report,
    MAX_REPORT_BYTES,
};
pub use unit::{Dimension, Unit, UnitError};
