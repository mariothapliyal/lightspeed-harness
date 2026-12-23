//! One stored line of a tenant's log, and the event format it is written in.
//!
//! A line is one JSON object: the event body's fields, a `format` field when
//! the format is not 1, and `digest`. The digest is the SHA-256 of the
//! canonical JSON (sorted keys, compact) of that object without `digest`.
//! It is checked against the JSON as it is stored, never against today's
//! Rust types written out again, so a change to a type cannot make an old
//! entry stop matching its digest. Only after the digest matches is the body
//! brought up to the current format and read into the types.

use serde::Serialize;
use serde_json::{Map, Value};

use super::{Event, EventBody};
use crate::canonical;
use crate::error::{Error, Result};
use crate::ids::Digest;

/// The event format this code writes. Format 1 is every log written before
/// formats were numbered; such entries carry no `format` field. Every format
/// stays readable forever.
pub const EVENT_FORMAT: u32 = 1;

/// A function that turns a body of one format into the next.
type Upgrade = fn(Map<String, Value>) -> std::result::Result<Map<String, Value>, String>;

/// `UPGRADES[n - 1]` turns a body of format `n` into format `n + 1`. Each is
/// kept for good. There are none while format 1 is the current one.
const UPGRADES: &[Upgrade] = &[];

/// What a line holds besides the body, in the order the line is written.
#[derive(Serialize)]
struct Stored<'a> {
    #[serde(flatten)]
    body: &'a EventBody,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    digest: Option<&'a Digest>,
}

/// The `format` field of a line in `format`: none for format 1.
fn format_field(format: u32) -> Option<u32> {
    (format != 1).then_some(format)
}

/// The event for `body` and the bytes of its line, without its line break.
/// Refuses a body whose line would not read back as it was written.
pub(crate) fn encode(body: EventBody) -> Result<(Event, Vec<u8>)> {
    let format = format_field(EVENT_FORMAT);
    let digest = canonical::digest(&Stored {
        body: &body,
        format,
        digest: None,
    })?;
    let line = serde_json::to_vec(&Stored {
        body: &body,
        format,
        digest: Some(&digest),
    })?;
    match decode(&line) {
        Ok(event) if event.digest == digest && event.body == body => Ok((event, line)),
        Ok(_) => Err(Error::invalid(
            "event",
            "the entry would not read back as it was written",
        )),
        Err(reason) => Err(Error::invalid(
            "event",
            format!("the entry would not read back as it was written: {reason}"),
        )),
    }
}

/// Reads one line, without its line break: checks the stored JSON against
/// its digest, brings it up to the current format and reads the event.
/// The error says what is wrong with the line.
pub(crate) fn decode(line: &[u8]) -> std::result::Result<Event, String> {
    let value: Value = serde_json::from_slice(line).map_err(|error| error.to_string())?;
    let Value::Object(mut object) = value else {
        return Err("the entry is not a JSON object".into());
    };
    let digest = match object.remove("digest") {
        Some(Value::String(text)) => {
            Digest::parse(&text).map_err(|_| "the entry's digest is not a digest".to_owned())?
        }
        _ => return Err("the entry has no digest".into()),
    };
    let mut hashed = Value::Object(object);
    if canonical::digest_tree(&mut hashed).map_err(|error| error.to_string())? != digest {
        return Err("entry content does not match its digest".into());
    }
    let Value::Object(mut object) = hashed else {
        return Err("the entry is not a JSON object".into());
    };
    let format = match object.remove("format") {
        None => 1,
        Some(value) => value
            .as_u64()
            .and_then(|format| u32::try_from(format).ok())
            .filter(|format| *format >= 1)
            .ok_or_else(|| "the entry's format is not a format number".to_owned())?,
    };
    // A signature is over the entry's content as it was stored, not as a
    // later format reads it.
    let content = match (object.get("signed"), object.get("kind")) {
        (Some(_), Some(kind)) => Some(canonical::digest(kind).map_err(|error| error.to_string())?),
        _ => None,
    };
    let object = upgrade(UPGRADES, format, object)?;
    let body: EventBody =
        serde_json::from_value(Value::Object(object)).map_err(|error| error.to_string())?;
    Ok(Event {
        body,
        digest,
        content,
    })
}

/// Brings a body of `format` up to the format the upgrades end at.
fn upgrade(
    upgrades: &[Upgrade],
    format: u32,
    mut object: Map<String, Value>,
) -> std::result::Result<Map<String, Value>, String> {
    let current = upgrades.len() + 1;
    let steps = (format as usize)
        .checked_sub(1)
        .and_then(|from| upgrades.get(from..))
        .ok_or_else(|| {
            format!(
                "the entry is in event format {format}, newer than this harness reads (up to {current}); use a newer lsh"
            )
        })?;
    for step in steps {
        object = step(object)?;
    }
    Ok(object)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::EventKind;
    use crate::ids::{ActorId, PartId, TenantId};

    fn body(name: &str) -> EventBody {
        EventBody {
            seq: 1,
            at_ms: 1_797_000_000_000,
            tenant: TenantId::parse("acme").unwrap(),
            actor: ActorId::parse("mario").unwrap(),
            kind: EventKind::PartCreated {
                part: PartId::parse("plate").unwrap(),
                name: name.to_owned(),
            },
            prev: Digest::zero(),
            run: None,
            signed: None,
        }
    }

    /// A line as a writer of another version might have stored it: `edit`
    /// changes the body's JSON, and the digest is taken over the result.
    fn stored_as(body: &EventBody, edit: impl Fn(&mut Map<String, Value>)) -> Vec<u8> {
        let Value::Object(mut object) = serde_json::to_value(body).unwrap() else {
            panic!("a body is an object");
        };
        edit(&mut object);
        let digest = canonical::digest(&object).unwrap();
        object.insert("digest".into(), Value::String(digest.as_str().into()));
        serde_json::to_vec(&object).unwrap()
    }

    #[test]
    fn the_upgrades_end_at_the_current_format() {
        assert_eq!(UPGRADES.len() + 1, EVENT_FORMAT as usize);
    }

    #[test]
    fn a_format_1_line_is_written_as_before_formats_were_numbered() {
        let body = body("Plate");
        let (event, line) = encode(body.clone()).unwrap();
        let digest = event.digest;
        let event = Event {
            body: body.clone(),
            digest: digest.clone(),
            content: None,
        };
        assert_eq!(line, serde_json::to_vec(&event).unwrap());
        assert_eq!(digest, canonical::digest(&body).unwrap());
        assert_eq!(decode(&line).unwrap(), event);
    }

    /// A field a later version took out of the type is still in old entries.
    /// Written out again from the type, the entry would lose it and stop
    /// matching its digest; read from the stored JSON, it matches.
    #[test]
    fn an_entry_with_a_field_the_type_no_longer_has_still_matches_its_digest() {
        let body = body("Plate");
        let line = stored_as(&body, |object| {
            if let Some(Value::Object(kind)) = object.get_mut("kind") {
                kind.insert("finish".into(), Value::String("anodised".into()));
            }
        });
        let event = decode(&line).unwrap();
        assert_eq!(event.body, body);
        assert_ne!(canonical::digest(&event.body).unwrap(), event.digest);
    }

    #[test]
    fn a_changed_value_whitespace_or_key_order_is_judged_on_the_json_it_makes() {
        let (_, line) = encode(body("Plate")).unwrap();
        let text = String::from_utf8(line).unwrap();
        let edited = text.replace("\"Plate\"", "\"Plates\"");
        assert_eq!(
            decode(edited.as_bytes()).unwrap_err(),
            "entry content does not match its digest"
        );
        // The same JSON written another way is the same entry.
        let spaced = text
            .replace(",\"", ", \"")
            .replace("{\"seq\":1,", "{\"seq\" : 1 ,");
        assert_eq!(
            decode(spaced.as_bytes()).unwrap(),
            decode(text.as_bytes()).unwrap()
        );
    }

    #[test]
    fn a_line_in_a_newer_format_is_refused_not_misread() {
        let line = stored_as(&body("Plate"), |object| {
            object.insert("format".into(), Value::from(EVENT_FORMAT + 1));
        });
        let refused = decode(&line).unwrap_err();
        assert!(
            refused.contains("newer than this harness reads"),
            "{refused}"
        );
        let line = stored_as(&body("Plate"), |object| {
            object.insert("format".into(), Value::from(0));
        });
        assert!(decode(&line).unwrap_err().contains("format number"));
        // Format 1 may be written out; it is the same as no format field.
        let line = stored_as(&body("Plate"), |object| {
            object.insert("format".into(), Value::from(1));
        });
        assert_eq!(decode(&line).unwrap().body, body("Plate"));
    }

    #[test]
    fn upgrades_run_in_order_from_the_entrys_own_format() {
        fn rename(
            mut object: Map<String, Value>,
        ) -> std::result::Result<Map<String, Value>, String> {
            let who = object.remove("who").ok_or("no who")?;
            object.insert("actor".into(), who);
            Ok(object)
        }
        fn stamp(
            mut object: Map<String, Value>,
        ) -> std::result::Result<Map<String, Value>, String> {
            object.insert("stamped".into(), Value::Bool(true));
            Ok(object)
        }
        let table: &[Upgrade] = &[rename, stamp];
        let mut first = Map::new();
        first.insert("who".into(), Value::from("mario"));
        let upgraded = upgrade(table, 1, first).unwrap();
        assert_eq!(upgraded.get("actor"), Some(&Value::from("mario")));
        assert_eq!(upgraded.get("stamped"), Some(&Value::Bool(true)));
        let mut second = Map::new();
        second.insert("actor".into(), Value::from("mario"));
        let upgraded = upgrade(table, 2, second).unwrap();
        assert_eq!(upgraded.get("stamped"), Some(&Value::Bool(true)));
        assert!(upgrade(table, 3, Map::new()).unwrap().is_empty());
        assert!(upgrade(table, 4, Map::new()).is_err());
    }

    /// A small fixed-seed generator, so the property tests need no new crate.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    fn random_text(rng: &mut Rng) -> String {
        const PIECES: &[&str] = &[
            "a", "Z", "0", " ", "\"", "\\", "/", "\n", "\t", "\u{0}", "\u{1f}", "é", "→", "𝄞",
            "\u{2028}", "{", "}", "[", "]", ",", ":", "digest", "format",
        ];
        (0..rng.below(12))
            .map(|_| PIECES[rng.below(PIECES.len() as u64) as usize])
            .collect()
    }

    fn random_value(rng: &mut Rng, depth: u32) -> Value {
        match rng.below(if depth == 0 { 5 } else { 7 }) {
            0 => Value::Null,
            1 => Value::Bool(rng.below(2) == 0),
            2 => Value::from(rng.next() as i64 >> rng.below(64)),
            3 => {
                let float = f64::from_bits(rng.next());
                serde_json::Number::from_f64(float).map_or(Value::Null, Value::Number)
            }
            4 => Value::String(random_text(rng)),
            5 => Value::Array(
                (0..rng.below(4))
                    .map(|_| random_value(rng, depth - 1))
                    .collect(),
            ),
            _ => Value::Object(
                (0..rng.below(4))
                    .map(|_| (random_text(rng), random_value(rng, depth - 1)))
                    .collect(),
            ),
        }
    }

    /// Any JSON a body may hold, floats and escapes included, hashes the same
    /// read back from its stored bytes as it did when it was written.
    #[test]
    fn stored_json_hashes_as_the_value_it_was_written_from() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..3000 {
            let value = random_value(&mut rng, 3);
            let written = canonical::digest(&value).unwrap();
            let mut read: Value =
                serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert_eq!(
                canonical::digest_tree(&mut read).unwrap(),
                written,
                "{value}"
            );
        }
    }

    /// A damaged line is refused or read as the very same entry; it never
    /// panics and is never read as different content.
    #[test]
    fn a_damaged_line_is_never_read_as_other_content() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let originals: Vec<(Vec<u8>, Event)> = ["Plate", "a \"quoted\"\n name", "é→𝄞"]
            .iter()
            .map(|name| {
                let (_, line) = encode(body(name)).unwrap();
                let event = decode(&line).unwrap();
                (line, event)
            })
            .collect();
        for round in 0..6000 {
            let (line, event) = &originals[round % originals.len()];
            let mut damaged = line.clone();
            for _ in 0..=rng.below(3) {
                let at = rng.below(damaged.len() as u64 + 1) as usize;
                match rng.below(4) {
                    0 if at < damaged.len() => damaged[at] ^= 1 << rng.below(8),
                    1 if at < damaged.len() => {
                        damaged.remove(at);
                    }
                    2 => damaged.insert(at, rng.below(256) as u8),
                    _ => damaged.truncate(at),
                }
            }
            if let Ok(read) = decode(&damaged) {
                assert_eq!(&read, event, "{}", String::from_utf8_lossy(&damaged));
            }
        }
    }
}
