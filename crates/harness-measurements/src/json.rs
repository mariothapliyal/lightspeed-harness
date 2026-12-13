use std::collections::HashSet;
use std::fmt;

use serde::de::{Deserialize, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value};

use crate::error::ReadError;
use crate::report::{finite, unit, validate_metrology, Metric, MetricKind, Parsed};

fn error(reason: impl Into<String>) -> ReadError {
    ReadError::Json(reason.into())
}

/// A JSON value read with repeated object keys refused and object members
/// kept in file order. `serde_json::Value` on its own keeps the last of a
/// repeated key and, without `preserve_order`, sorts the keys.
enum Node {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Node>),
    Object(Members),
}

struct Members(Vec<(String, Node)>);

impl Members {
    fn get(&self, key: &str) -> Option<&Node> {
        self.0
            .iter()
            .find_map(|(name, node)| (name == key).then_some(node))
    }
}

impl Node {
    fn as_object(&self) -> Option<&Members> {
        match self {
            Node::Object(members) => Some(members),
            _ => None,
        }
    }

    /// The value as compact JSON, for error messages.
    fn text(&self) -> String {
        match self {
            Node::Null => "null".to_string(),
            Node::Bool(value) => value.to_string(),
            Node::Number(value) => value.to_string(),
            Node::String(value) => Value::from(value.as_str()).to_string(),
            Node::Array(items) => {
                let items: Vec<String> = items.iter().map(Node::text).collect();
                format!("[{}]", items.join(","))
            }
            Node::Object(members) => {
                let members: Vec<String> = members
                    .0
                    .iter()
                    .map(|(key, node)| format!("{}:{}", Value::from(key.as_str()), node.text()))
                    .collect();
                format!("{{{}}}", members.join(","))
            }
        }
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(NodeVisitor)
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = Node;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Node, E> {
        Ok(Node::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Node, E> {
        Ok(Node::Number(value.into()))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Node, E> {
        Ok(Node::Number(value.into()))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Node, E> {
        Ok(Number::from_f64(value).map_or(Node::Null, Node::Number))
    }

    fn visit_str<E>(self, value: &str) -> Result<Node, E> {
        Ok(Node::String(value.to_string()))
    }

    fn visit_string<E>(self, value: String) -> Result<Node, E> {
        Ok(Node::String(value))
    }

    fn visit_unit<E>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Node::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Node, A::Error> {
        let mut seen = HashSet::new();
        let mut members = Vec::new();
        while let Some(key) = access.next_key::<String>()? {
            let value = access.next_value()?;
            if !seen.insert(key.clone()) {
                return Err(A::Error::custom(format!(
                    "key `{key}` appears more than once"
                )));
            }
            members.push((key, value));
        }
        Ok(Node::Object(Members(members)))
    }
}

/// Largest integer magnitude represented exactly in IEEE 754 `f64` (`2^53`).
const MAX_EXACT_F64_INT: f64 = 9_007_199_254_740_992.0;

/// A numeric sample label. Exact whole numbers are written without a fraction
/// or exponent so `1`, `1.0` and `1e0` are the same sample, as are `0` and `-0.0`.
/// Very large floats keep their compact representation rather than expanding hundreds of zeros.
fn sample_label(number: &Number) -> String {
    match number.as_f64() {
        Some(value) if number.is_f64() && value == 0.0 => "0".to_string(),
        Some(value)
            if number.is_f64()
                && value.is_finite()
                && value.fract() == 0.0
                && value.abs() <= MAX_EXACT_F64_INT =>
        {
            format!("{value:.0}")
        }
        _ => number.to_string(),
    }
}

fn optional_number(
    name: &str,
    location: &str,
    object: &Members,
    key: &str,
) -> Result<Option<f64>, ReadError> {
    let Some(raw) = object.get(key) else {
        return Ok(None);
    };
    if matches!(raw, Node::Null) {
        return Ok(None);
    }
    let value = match raw {
        Node::Number(number) => number.as_f64(),
        _ => None,
    }
    .ok_or_else(|| ReadError::BadValue {
        name: name.to_string(),
        location: format!("{location}/{key}"),
        text: raw.text(),
    })?;
    Ok(Some(finite(
        name,
        &format!("{location}/{key}"),
        value,
        &raw.text(),
    )?))
}

fn optional_string(
    location: &str,
    object: &Members,
    key: &str,
) -> Result<Option<String>, ReadError> {
    match object.get(key) {
        None | Some(Node::Null) => Ok(None),
        Some(Node::String(text)) => {
            let trimmed = text.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_string()))
        }
        Some(other) => Err(error(format!(
            "{location}: {key} {} is not a string",
            other.text()
        ))),
    }
}

/// Reads `{"value": number, "unit": "symbol"}` plus optional `sample` and
/// metrology metadata (`uncertainty`, `nominal`, `upper_tol`, `lower_tol`,
/// `feature`, `datum`). The value must be a JSON number: a number in a string is refused.
fn metric(name: &str, location: &str, object: &Members) -> Result<Metric, ReadError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(ReadError::EmptyName {
            location: location.to_string(),
        });
    }
    let raw = object
        .get("value")
        .ok_or_else(|| error(format!("{location} has no `value`")))?;
    let value = match raw {
        Node::Number(number) => number.as_f64(),
        _ => None,
    }
    .ok_or_else(|| ReadError::BadValue {
        name: name.to_string(),
        location: location.to_string(),
        text: raw.text(),
    })?;
    let value = finite(name, location, value, &raw.text())?;
    let symbol = match object.get("unit") {
        None | Some(Node::Null) => "",
        Some(Node::String(symbol)) => symbol,
        Some(other) => {
            return Err(error(format!(
                "{location}: unit {} is not a string",
                other.text()
            )))
        }
    };
    let sample = match object.get("sample") {
        None | Some(Node::Null) => None,
        Some(Node::String(sample)) if !sample.trim().is_empty() => Some(sample.trim().to_string()),
        Some(Node::Number(sample)) => Some(sample_label(sample)),
        Some(other) => {
            return Err(error(format!(
                "{location}: sample {} is not a label or number",
                other.text()
            )))
        }
    };
    let uncertainty = optional_number(name, location, object, "uncertainty")?;
    let nominal = optional_number(name, location, object, "nominal")?;
    let upper_tol = optional_number(name, location, object, "upper_tol")?;
    let lower_tol = optional_number(name, location, object, "lower_tol")?;
    validate_metrology(name, location, uncertainty, lower_tol, upper_tol)?;
    let feature = optional_string(location, object, "feature")?;
    let datum = optional_string(location, object, "datum")?;
    Ok(Metric {
        name: name.to_string(),
        value,
        unit: unit(name, location, symbol)?,
        sample,
        location: location.to_string(),
        uncertainty,
        nominal,
        upper_tol,
        lower_tol,
        feature,
        datum,
    })
}

fn parse_notes(root: &Members) -> Result<Vec<String>, ReadError> {
    match root.get("notes") {
        None | Some(Node::Null) => Ok(Vec::new()),
        Some(Node::String(text)) => {
            let trimmed = text.trim();
            Ok(if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            })
        }
        Some(Node::Array(items)) => {
            let mut notes = Vec::new();
            for (index, item) in items.iter().enumerate() {
                match item {
                    Node::String(text) => {
                        let trimmed = text.trim();
                        if !trimmed.is_empty() {
                            notes.push(trimmed.to_string());
                        }
                    }
                    other => {
                        return Err(error(format!(
                            "/notes/{index}: {} is not a string",
                            other.text()
                        )));
                    }
                }
            }
            Ok(notes)
        }
        Some(other) => Err(error(format!(
            "`notes` {} must be a string or list of strings",
            other.text()
        ))),
    }
}

/// Accepts `{"kind": ..., "metrics": [...]}` where `metrics` is either a list
/// of `{"name", "value", "unit", "sample"?}` or a map from name to
/// `{"value", "unit"}`, read in file order. `kind` may be left out when the caller states it.
pub(crate) fn parse(text: &str) -> Result<Parsed, ReadError> {
    let root: Node = serde_json::from_str(text).map_err(|source| error(source.to_string()))?;
    let root = root
        .as_object()
        .ok_or_else(|| error("top level is not an object"))?;
    let kind = match root.get("kind") {
        None | Some(Node::Null) => None,
        Some(Node::String(kind)) => Some(MetricKind::parse(kind)?),
        Some(other) => return Err(ReadError::BadKind { text: other.text() }),
    };
    let notes = parse_notes(root)?;
    let mut metrics = Vec::new();
    match root.get("metrics") {
        Some(Node::Array(items)) => {
            for (index, item) in items.iter().enumerate() {
                let location = format!("/metrics/{index}");
                let object = item
                    .as_object()
                    .ok_or_else(|| error(format!("{location} is not an object")))?;
                let name = object
                    .get("name")
                    .and_then(|name| match name {
                        Node::String(name) => Some(name.as_str()),
                        _ => None,
                    })
                    .ok_or_else(|| error(format!("{location} has no string `name`")))?;
                metrics.push(metric(name, &location, object)?);
            }
        }
        Some(Node::Object(map)) => {
            for (name, item) in &map.0 {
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
    Ok(Parsed {
        kind,
        metrics,
        notes,
    })
}
