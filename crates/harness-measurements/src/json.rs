use std::fmt;

use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use crate::error::ReadError;
use crate::report::{finite, unit, Metric, MetricKind, Parsed};

fn error(reason: impl Into<String>) -> ReadError {
    ReadError::Json(reason.into())
}

/// A JSON value read with repeated object keys refused. `serde_json::Value`
/// on its own keeps the last of a repeated key and drops the others.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Number::from_f64(value).map_or(Value::Null, Value::Number))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_string()))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Value, A::Error> {
        let mut map = Map::new();
        while let Some(key) = access.next_key::<String>()? {
            let Strict(value) = access.next_value()?;
            if map.contains_key(&key) {
                return Err(A::Error::custom(format!(
                    "key `{key}` appears more than once"
                )));
            }
            map.insert(key, value);
        }
        Ok(Value::Object(map))
    }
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
    let Strict(root) = serde_json::from_str(text).map_err(|source| error(source.to_string()))?;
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
                // RFC 6901: `~` and `/` inside a key are written `~0` and `~1`.
                let location = format!("/metrics/{}", name.replace('~', "~0").replace('/', "~1"));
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
