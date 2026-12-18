use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{LookupError, ReadError};
use crate::unit::Unit;
use crate::{csv, json};

/// Largest report a reader accepts.
pub const MAX_REPORT_BYTES: u64 = 16 * 1024 * 1024;

/// Whether numbers came from a real part or machine, or from a simulation.
/// The two are never mixed in one report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetricKind {
    Measured,
    Simulated,
}

impl MetricKind {
    pub fn parse(text: &str) -> Result<Self, ReadError> {
        match text.trim().to_ascii_lowercase().as_str() {
            "measured" => Ok(Self::Measured),
            "simulated" => Ok(Self::Simulated),
            _ => Err(ReadError::BadKind {
                text: text.trim().to_string(),
            }),
        }
    }
}

impl fmt::Display for MetricKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Measured => "measured",
            Self::Simulated => "simulated",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Csv,
    Json,
}

/// One number from a report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    pub name: String,
    pub value: f64,
    pub unit: Unit,
    /// Which repeat of the metric this is, when the report holds several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<String>,
    /// Where in the file the value was read: a CSV line and column, or a JSON
    /// pointer (RFC 6901).
    pub location: String,
    /// Measurement uncertainty (±, in the metric's unit), when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncertainty: Option<f64>,
    /// Nominal or target value (in the metric's unit), when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal: Option<f64>,
    /// Upper tolerance deviation from nominal (in the metric's unit), when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upper_tol: Option<f64>,
    /// Lower tolerance deviation from nominal (in the metric's unit), when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lower_tol: Option<f64>,
    /// Feature identifier (for example a hole or wall id), when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    /// Datum label or datum reference frame, when stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datum: Option<String>,
}

impl Metric {
    pub fn value_in(&self, unit: Unit) -> Result<f64, LookupError> {
        Ok(self.unit.convert(self.value, unit)?)
    }
}

/// What the caller already knows about a report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadOptions {
    /// The kind the caller expects. A file that declares a different kind is
    /// refused; a file that declares none takes this one.
    pub kind: Option<MetricKind>,
}

impl ReadOptions {
    pub fn expecting(kind: MetricKind) -> Self {
        Self { kind: Some(kind) }
    }
}

/// The metrics read from one report file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub kind: MetricKind,
    pub format: Format,
    /// Lowercase hex SHA-256 of the file's bytes, the same digest the
    /// artifact store files it under.
    pub source_sha256: String,
    pub metrics: Vec<Metric>,
    /// File-level comments or notes preserved from the source report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Report {
    /// Every sample of `name`, in file order.
    pub fn samples<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Metric> {
        self.metrics
            .iter()
            .filter(move |metric| metric.name == name)
    }

    /// The one metric called `name`. Refuses when it is absent or repeated.
    pub fn get(&self, name: &str) -> Result<&Metric, LookupError> {
        let mut found = self.metrics.iter().filter(|metric| metric.name == name);
        match (found.next(), found.count()) {
            (None, _) => Err(LookupError::Missing(name.to_string())),
            (Some(metric), 0) => Ok(metric),
            (Some(_), more) => Err(LookupError::Ambiguous {
                name: name.to_string(),
                count: more + 1,
            }),
        }
    }

    /// The metric called `name` for one named `sample`.
    pub fn get_sample(&self, name: &str, sample: &str) -> Result<&Metric, LookupError> {
        let mut has_name = false;
        for metric in &self.metrics {
            if metric.name == name {
                has_name = true;
                if metric.sample.as_deref() == Some(sample) {
                    return Ok(metric);
                }
            }
        }
        if has_name {
            Err(LookupError::MissingSample {
                name: name.to_string(),
                sample: sample.to_string(),
            })
        } else {
            Err(LookupError::Missing(name.to_string()))
        }
    }

    /// The one metric called `name`, converted to `unit`.
    pub fn value_in(&self, name: &str, unit: Unit) -> Result<f64, LookupError> {
        self.get(name)?.value_in(unit)
    }

    /// Metric names in first-seen order, without repeats.
    pub fn names(&self) -> Vec<&str> {
        let mut seen = HashSet::new();
        self.metrics
            .iter()
            .map(|metric| metric.name.as_str())
            .filter(|name| seen.insert(*name))
            .collect()
    }
}

/// Metrics and the kind a file declared, before the caller's options apply.
pub(crate) struct Parsed {
    pub kind: Option<MetricKind>,
    pub metrics: Vec<Metric>,
    pub notes: Vec<String>,
}

pub(crate) fn finite(name: &str, location: &str, value: f64, text: &str) -> Result<f64, ReadError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(ReadError::BadValue {
            name: name.to_string(),
            location: location.to_string(),
            text: text.to_string(),
        })
    }
}

pub(crate) fn validate_metrology(
    name: &str,
    location: &str,
    uncertainty: Option<f64>,
    lower_tol: Option<f64>,
    upper_tol: Option<f64>,
) -> Result<(), ReadError> {
    if let Some(u) = uncertainty {
        if u < 0.0 {
            return Err(ReadError::BadValue {
                name: name.to_string(),
                location: location.to_string(),
                text: format!("uncertainty {u} must be >= 0"),
            });
        }
    }
    if let (Some(lo), Some(hi)) = (lower_tol, upper_tol) {
        if lo > hi {
            return Err(ReadError::BadValue {
                name: name.to_string(),
                location: location.to_string(),
                text: format!("lower_tol ({lo}) exceeds upper_tol ({hi})"),
            });
        }
    }
    Ok(())
}

pub(crate) fn unit(name: &str, location: &str, text: &str) -> Result<Unit, ReadError> {
    Unit::parse(text).map_err(|source| ReadError::Unit {
        name: name.to_string(),
        location: location.to_string(),
        source,
    })
}

/// Sets a kind found in a file, refusing a second, different declaration.
pub(crate) fn declare(slot: &mut Option<MetricKind>, found: MetricKind) -> Result<(), ReadError> {
    match *slot {
        Some(expected) if expected != found => Err(ReadError::KindMismatch { expected, found }),
        _ => {
            *slot = Some(found);
            Ok(())
        }
    }
}

fn finish(
    bytes: &[u8],
    format: Format,
    parsed: Parsed,
    options: ReadOptions,
) -> Result<Report, ReadError> {
    let kind = match (options.kind, parsed.kind) {
        (Some(expected), Some(found)) if expected != found => {
            return Err(ReadError::KindMismatch { expected, found })
        }
        (_, Some(kind)) | (Some(kind), None) => kind,
        (None, None) => return Err(ReadError::KindUndeclared),
    };
    if parsed.metrics.is_empty() {
        return Err(ReadError::Empty);
    }
    let mut seen = HashSet::new();
    for metric in &parsed.metrics {
        if !seen.insert((metric.name.as_str(), metric.sample.as_deref())) {
            return Err(ReadError::Duplicate {
                name: metric.name.clone(),
                sample: metric.sample.clone(),
            });
        }
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut source_sha256 = String::with_capacity(64);
    for &b in &digest {
        source_sha256.push(HEX[(b >> 4) as usize] as char);
        source_sha256.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(Report {
        kind,
        format,
        source_sha256,
        metrics: parsed.metrics,
        notes: parsed.notes,
    })
}

fn text(bytes: &[u8]) -> Result<&str, ReadError> {
    if bytes.len() as u64 > MAX_REPORT_BYTES {
        return Err(ReadError::TooLarge {
            bytes: bytes.len() as u64,
            limit: MAX_REPORT_BYTES,
        });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ReadError::NotUtf8)?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}

/// Reads a CSV report. See the crate README for the two accepted layouts.
pub fn read_csv(bytes: &[u8], options: ReadOptions) -> Result<Report, ReadError> {
    let parsed = csv::parse(text(bytes)?)?;
    finish(bytes, Format::Csv, parsed, options)
}

/// Reads a JSON report. See the crate README for the accepted shapes.
pub fn read_json(bytes: &[u8], options: ReadOptions) -> Result<Report, ReadError> {
    let parsed = json::parse(text(bytes)?)?;
    finish(bytes, Format::Json, parsed, options)
}

/// Reads a report file, choosing the reader by its `.csv` or `.json` extension.
pub fn read_path(path: &Path, options: ReadOptions) -> Result<Report, ReadError> {
    let shown = path.display().to_string();
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    let format = match extension.as_deref() {
        Some("csv") => Format::Csv,
        Some("json") => Format::Json,
        _ => return Err(ReadError::UnknownFormat { path: shown }),
    };
    let io = |source| ReadError::Io {
        path: shown.clone(),
        source,
    };
    let file = std::fs::File::open(path).map_err(io)?;
    if let Ok(meta) = file.metadata() {
        if meta.is_file() && meta.len() > MAX_REPORT_BYTES {
            return Err(ReadError::TooLarge {
                bytes: meta.len(),
                limit: MAX_REPORT_BYTES,
            });
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_REPORT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    match format {
        Format::Csv => read_csv(&bytes, options),
        Format::Json => read_json(&bytes, options),
    }
}
