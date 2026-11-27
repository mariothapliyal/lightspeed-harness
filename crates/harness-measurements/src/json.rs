use serde_json::{Map, Value};

use crate::error::ReadError;
use crate::report::{finite, unit, Metric, MetricKind, Parsed};

fn error(reason: impl Into<String>) -> ReadError {
    ReadError::Json(reason.into())
}

/// Reads `{"value": number, "unit": "symbol"}` plus an optional `sample`.
/// The value must be a JSON number: a number in a string is refused.
fn metric(name: &str, location: &str, object: &Map<String, Value>) -> Result<Metric, ReadError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ReadError::EmptyName {
            location: location.to_string(),
        });
    }
    let raw = object
        .get("value")
        .ok_or_else(|| error(format!("{location} has no `value`")))?;
    let value = raw.as_f64().ok_or_else(|| ReadError::BadValue {
        name: name.to_string(),
        location: location.to_string(),
        text: raw.to_string(),
    })?;
    let value = finite(name, location, value, &raw.to_string())?;
    let symbol = match object.get("unit") {
        None | Some(Value::Null) => "",
        Some(Value::String(symbol)) => symbol,
        Some(other) => return Err(error(format!("{location}: unit {other} is not a string"))),
    };
    let sample = match object.get("sample") {
        None | Some(Value::Null) => None,
        Some(Value::String(sample)) if !sample.trim().is_empty() => Some(sample.trim().to_string()),
        Some(Value::Number(sample)) => Some(sample.to_string()),
        Some(other) => {
            return Err(error(format!(
                "{location}: sample {other} is not a label or number"
            )))
        }
    };
    Ok(Metric {
        name: name.to_string(),
        value,
        unit: unit(name, location, symbol)?,
        sample,
        location: location.to_string(),
    })
}

/// Accepts `{"kind": ..., "metrics": [...]}` where `metrics` is either a list
/// of `{"name", "value", "unit", "sample"?}` or a map from name to
/// `{"value", "unit"}`. `kind` may be left out when the caller states it.
pub(crate) fn parse(text: &str) -> Result<Parsed, ReadError> {
    let root: Value = serde_json::from_str(text).map_err(|source| error(source.to_string()))?;
    let root = root
        .as_object()
        .ok_or_else(|| error("top level is not an object"))?;
    let kind = match root.get("kind") {
        None | Some(Value::Null) => None,
        Some(Value::String(kind)) => Some(MetricKind::parse(kind)?),
        Some(other) => {
            return Err(ReadError::BadKind {
                text: other.to_string(),
            })
        }
    };
    let mut metrics = Vec::new();
    match root.get("metrics") {
        Some(Value::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                let location = format!("/metrics/{index}");
                let object = item
                    .as_object()
                    .ok_or_else(|| error(format!("{location} is not an object")))?;
                let name = object
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| error(format!("{location} has no string `name`")))?;
                metrics.push(metric(name, &location, object)?);
            }
        }
        Some(Value::Object(map)) => {
            for (name, item) in map {
                let location = format!("/metrics/{name}");
                let object = item
                    .as_object()
                    .ok_or_else(|| error(format!("{location} is not an object")))?;
                metrics.push(metric(name, &location, object)?);
            }
        }
        _ => return Err(error("no `metrics` list or object")),
    }
    Ok(Parsed { kind, metrics })
}
