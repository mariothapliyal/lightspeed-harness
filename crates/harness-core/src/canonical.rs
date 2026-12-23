//! Canonical bytes for hashing: compact JSON with object keys in sorted order.
//!
//! `serde_json::Value` keeps object keys sorted, so converting any value
//! through it gives the same bytes for the same content.

use std::io;

use serde::Serialize;
use serde_json::{Number, Value};
use sha2::{Digest as _, Sha256};

use crate::error::Result;
use crate::ids::Digest;

struct Sha256Writer(Sha256);

impl io::Write for Sha256Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn normalize(value: &mut Value) {
    match value {
        Value::Number(number) => {
            if number.is_f64()
                && number
                    .as_f64()
                    .is_some_and(|v| v == 0.0 && v.is_sign_negative())
            {
                if let Some(zero) = Number::from_f64(0.0) {
                    *number = zero;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                normalize(item);
            }
        }
        _ => {}
    }
}

pub fn to_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut tree = serde_json::to_value(value)?;
    normalize(&mut tree);
    Ok(serde_json::to_vec(&tree)?)
}

pub fn digest<T: Serialize>(value: &T) -> Result<Digest> {
    let mut tree = serde_json::to_value(value)?;
    digest_tree(&mut tree)
}

/// The digest of JSON already read into a tree, as [`digest`] gives for the
/// value it came from. Normalises the tree in place.
pub(crate) fn digest_tree(tree: &mut Value) -> Result<Digest> {
    normalize(tree);
    let mut writer = Sha256Writer(Sha256::new());
    serde_json::to_writer(&mut writer, tree)?;
    let hash = writer.0.finalize();
    Ok(Digest::from_hash(&hash))
}

pub(crate) fn serialize_bytes_digest<S: serde::Serializer>(
    bytes: &[u8],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    Digest::of(bytes).serialize(serializer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_order_does_not_change_the_digest() {
        let a: serde_json::Value = serde_json::from_str(r#"{"b":1,"a":{"y":2,"x":3}}"#).unwrap();
        let b: serde_json::Value = serde_json::from_str(r#"{"a":{"x":3,"y":2},"b":1}"#).unwrap();
        assert_eq!(digest(&a).unwrap(), digest(&b).unwrap());
        assert_eq!(to_bytes(&a).unwrap(), br#"{"a":{"x":3,"y":2},"b":1}"#);
    }

    #[test]
    fn negative_zero_hashes_identically_to_positive_zero() {
        let neg = serde_json::json!({"v": -0.0_f64, "nested": [-0.0_f64, 0u64]});
        let pos = serde_json::json!({"v": 0.0_f64, "nested": [0.0_f64, 0u64]});
        assert_eq!(to_bytes(&neg).unwrap(), to_bytes(&pos).unwrap());
        assert_eq!(digest(&neg).unwrap(), digest(&pos).unwrap());
        assert_eq!(to_bytes(&neg).unwrap(), br#"{"nested":[0.0,0],"v":0.0}"#);
    }
}
