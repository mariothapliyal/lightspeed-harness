use std::fmt;
use std::io::Read;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::error::{Error, Result};

const HASH_CHUNK_BYTES: usize = 64 * 1024;

const HEX: &[u8; 16] = b"0123456789abcdef";

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// A SHA-256 hash as 64 lowercase hex characters.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digest(String);

impl Digest {
    /// The first 12 hex characters, for messages.
    pub fn short(&self) -> &str {
        self.0.get(..12).unwrap_or(&self.0)
    }

    pub(crate) fn from_hash(hash: &[u8]) -> Self {
        Self(encode_hex(hash))
    }

    pub fn of(bytes: &[u8]) -> Self {
        let hash = Sha256::digest(bytes);
        Self::from_hash(&hash)
    }

    /// Streams bytes from `reader`, returning their SHA-256 digest and total length.
    /// Refuses input larger than `max_bytes` without buffering the whole stream.
    pub fn of_reader(
        reader: &mut impl Read,
        max_bytes: u64,
        what: &'static str,
    ) -> Result<(Self, u64)> {
        let mut hasher = Sha256::new();
        let mut buf = [0u8; HASH_CHUNK_BYTES];
        let mut total: u64 = 0;
        loop {
            let read = reader.read(&mut buf)?;
            if read == 0 {
                break;
            }
            total = total.saturating_add(read as u64);
            if total > max_bytes {
                return Err(Error::invalid(
                    what,
                    format!("exceeds maximum size of {max_bytes} bytes"),
                ));
            }
            hasher.update(&buf[..read]);
        }
        let hash = hasher.finalize();
        Ok((Self::from_hash(&hash), total))
    }

    fn is_valid_hex(text: &str) -> bool {
        text.len() == 64
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    pub fn parse(text: &str) -> Result<Self> {
        if Self::is_valid_hex(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err(Error::invalid(
                "digest",
                "expected 64 lowercase hex characters",
            ))
        }
    }

    fn from_owned(value: String) -> Result<Self> {
        if Self::is_valid_hex(&value) {
            Ok(Self(value))
        } else {
            Err(Error::invalid(
                "digest",
                "expected 64 lowercase hex characters",
            ))
        }
    }

    /// The digest that precedes the first event in a log.
    pub fn zero() -> Self {
        Self("0".repeat(64))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for Digest {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_owned(value).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Digest {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        Self::from_owned(value)
    }
}

impl From<Digest> for String {
    fn from(value: Digest) -> Self {
        value.0
    }
}

/// Lowercase letters, digits and single dashes from any text, cut to at most
/// `max` characters, with no dash at either end. Empty when the text holds no
/// letter or digit; each caller decides what that means.
pub(crate) fn slug(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    // Only ASCII is pushed, so every byte index is a character boundary.
    out.get(..out.len().min(max))
        .unwrap_or_default()
        .trim_end_matches('-')
        .to_owned()
}

fn check_name(what: &'static str, text: &str) -> Result<()> {
    let valid = !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if valid {
        Ok(())
    } else {
        Err(Error::invalid(
            what,
            "use 1 to 64 characters from a-z, 0-9, '-' and '_'",
        ))
    }
}

macro_rules! name_id {
    ($name:ident, $what:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn parse(text: &str) -> Result<Self> {
                check_name($what, text)?;
                Ok(Self(text.to_owned()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(
                &self,
                serializer: S,
            ) -> std::result::Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> std::result::Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                check_name($what, &value).map_err(serde::de::Error::custom)?;
                Ok(Self(value))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl TryFrom<String> for $name {
            type Error = Error;
            fn try_from(value: String) -> Result<Self> {
                check_name($what, &value)?;
                Ok(Self(value))
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

name_id!(
    TenantId,
    "tenant id",
    "The owner of a record. Also a directory name, so its characters are restricted."
);
name_id!(
    ActorId,
    "actor id",
    "The person or agent that issued a command."
);
name_id!(PartId, "part id", "A part, unique within its tenant.");
name_id!(BuildId, "build id", "A build, unique within its tenant.");
name_id!(
    LotId,
    "lot id",
    "A lot of delivered items, as the supplier or shop names it."
);
name_id!(
    SerialId,
    "serial number",
    "One built unit, unique within its tenant."
);
name_id!(
    CatalogueId,
    "catalogue id",
    "A bought-in item's specification, unique within its tenant."
);
name_id!(
    ProductId,
    "product id",
    "A product, unique within its tenant."
);
name_id!(
    ExperimentId,
    "experiment id",
    "An R&D experiment, unique within its tenant."
);
name_id!(
    PracticeId,
    "practice id",
    "A promoted R&D result, unique within its tenant."
);
name_id!(
    ProcedureId,
    "procedure id",
    "A named procedure within a tenant."
);
name_id!(RunId, "run id", "A run, unique within its tenant.");
name_id!(
    StudyId,
    "study id",
    "A design study, unique within its tenant."
);
name_id!(StepId, "step id", "A stable step within a procedure.");
name_id!(
    CutterId,
    "cutter id",
    "A cutter definition: a kind of cutting tool, unique within its tenant."
);
name_id!(
    HolderId,
    "holder id",
    "A holder definition, unique within its tenant."
);
name_id!(
    ToolAssemblyId,
    "tool assembly id",
    "One physical cutter in one holder at one stick-out, unique within its tenant."
);
name_id!(
    CutterSerial,
    "cutter serial",
    "One physical cutter, unique within its tenant."
);
name_id!(
    DesignClassId,
    "design class id",
    "A design class, declared as data, unique within its tenant."
);
name_id!(
    JobId,
    "job id",
    "A machining job: the job id of its manifest, unique within its tenant."
);
name_id!(
    StockId,
    "stock id",
    "A stock blank record, unique within the shop tenant."
);
name_id!(
    FixtureId,
    "fixture id",
    "A piece of workholding, unique within the shop tenant."
);
name_id!(
    SetupId,
    "setup id",
    "A machine setup of a shop machine, unique within the shop tenant."
);
name_id!(
    MaterialForcesId,
    "force data id",
    "A material's declared cutting force data, unique within the shop tenant."
);
