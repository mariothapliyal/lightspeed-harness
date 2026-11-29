//! Canonical bytes for hashing: compact JSON with object keys in sorted order.
//!
//! `serde_json::Value` keeps object keys sorted, so converting any value
//! through it gives the same bytes for the same content.

use serde::Serialize;

use crate::error::Result;
use crate::ids::Digest;

pub fn to_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let tree = serde_json::to_value(value)?;
    Ok(serde_json::to_vec(&tree)?)
}

pub fn digest<T: Serialize>(value: &T) -> Result<Digest> {
    Ok(Digest::of(&to_bytes(value)?))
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
}
