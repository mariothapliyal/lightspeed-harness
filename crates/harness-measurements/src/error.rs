use thiserror::Error;

use crate::report::MetricKind;
use crate::unit::UnitError;

/// Why a report was refused. `line` is the 1-based line in a CSV file.
#[derive(Debug, Error)]
pub enum ReadError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("{path} has no .csv or .json extension; name the format instead of guessing")]
    UnknownFormat { path: String },
    #[error("report is {bytes} bytes, over the {limit} byte limit")]
    TooLarge { bytes: u64, limit: u64 },
    #[error("report is not valid UTF-8")]
    NotUtf8,
    #[error("report has no metrics")]
    Empty,
    #[error("line {line}: {reason}")]
    Csv { line: usize, reason: String },
    #[error(
        "CSV header is neither long form (name, value, unit) nor wide form (`name [unit]` columns)"
    )]
    UnrecognisedLayout,
    #[error("JSON report: {0}")]
    Json(String),
    #[error("metric at {location} has an empty name")]
    EmptyName { location: String },
    #[error("metric `{name}` at {location}: `{text}` is not a finite number")]
    BadValue {
        name: String,
        location: String,
        text: String,
    },
    #[error("metric `{name}` at {location}: {source}")]
    Unit {
        name: String,
        location: String,
        source: UnitError,
    },
    #[error("`{text}` is not a report kind; use `measured` or `simulated`")]
    BadKind { text: String },
    #[error(
        "report does not say whether it is measured or simulated and the caller did not either"
    )]
    KindUndeclared,
    #[error("report says it is {found} but the caller expected {expected}")]
    KindMismatch {
        expected: MetricKind,
        found: MetricKind,
    },
    #[error("metric `{name}`{} appears more than once", sample_suffix(.sample))]
    Duplicate {
        name: String,
        sample: Option<String>,
    },
}

fn sample_suffix(sample: &Option<String>) -> String {
    match sample {
        Some(sample) => format!(" (sample `{sample}`)"),
        None => String::new(),
    }
}

/// Why a metric could not be taken from a report.
#[derive(Debug, Error, PartialEq)]
pub enum LookupError {
    #[error("report has no metric `{0}`")]
    Missing(String),
    #[error("metric `{name}` has no sample `{sample}`")]
    MissingSample { name: String, sample: String },
    #[error("metric `{name}` has {count} samples; pick one or use `samples`")]
    Ambiguous { name: String, count: usize },
    #[error(transparent)]
    Unit(#[from] UnitError),
}
