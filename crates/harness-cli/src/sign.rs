//! How `lsh` signs what it writes in the name of a person who signs
//! (decision 0004). The hub asks only when it needs a signature, once it
//! knows exactly what would be written.
//!
//! - `--sign-key PATH` signs with a P-256 key in a PEM file.
//! - `--sign-with-caller` asks the program that started `lsh`, such as the
//!   Mac app, whose key is in the Secure Enclave: `lsh` prints one line of
//!   JSON, `{"sign": {...}}`, and reads one line of JSON back.

use std::fs::OpenOptions;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

use harness_core::hub::{KeySignature, PersonSigner, SigningRequest};
use harness_core::person_key::to_hex;
use harness_core::Error;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use serde::Deserialize;

/// The most `lsh` reads as the caller's answer.
const MAX_ANSWER_BYTES: u64 = 64 * 1024;

/// The signer the flags name, if any.
pub fn from_flags(
    key: Option<&Path>,
    caller: bool,
) -> Result<Option<Box<dyn PersonSigner>>, Error> {
    match (key, caller) {
        (_, true) => Ok(Some(Box::new(Caller))),
        (Some(path), false) => Ok(Some(Box::new(KeyFile(read_key(path)?)))),
        (None, false) => Ok(None),
    }
}

struct KeyFile(SigningKey);

impl PersonSigner for KeyFile {
    fn sign(&self, request: &SigningRequest) -> Result<KeySignature, Error> {
        let signature: Signature = self.0.sign(&request.message);
        Ok(KeySignature {
            public_key: public_key(&self.0),
            signature: to_hex(&signature.to_der().to_bytes()),
        })
    }
}

/// The program that started `lsh`.
struct Caller;

/// What the caller answers.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    /// The SEC1 public key, in hex.
    public_key: Option<String>,
    /// The DER signature, in hex.
    signature: Option<String>,
    /// Why nothing was signed, such as a cancelled Touch ID prompt.
    refused: Option<String>,
}

impl PersonSigner for Caller {
    fn sign(&self, request: &SigningRequest) -> Result<KeySignature, Error> {
        let mut out = io::stdout().lock();
        serde_json::to_writer(
            &mut out,
            &serde_json::json!({ "sign": {
                "tenant": request.tenant,
                "actor": request.actor,
                "summary": request.summary,
                "writes": request.writes,
                "message_hex": to_hex(&request.message),
            }}),
        )?;
        writeln!(out)?;
        out.flush()?;
        drop(out);
        let mut line = String::new();
        io::stdin()
            .lock()
            .take(MAX_ANSWER_BYTES)
            .read_line(&mut line)?;
        let answer: Answer = serde_json::from_str(&line).map_err(|error| {
            Error::invalid(
                "signature",
                format!("was not given: the caller's answer cannot be read ({error})"),
            )
        })?;
        match answer {
            Answer {
                public_key: Some(public_key),
                signature: Some(signature),
                refused: None,
            } => Ok(KeySignature {
                public_key,
                signature,
            }),
            Answer { refused, .. } => Err(Error::invalid(
                "signature",
                format!(
                    "was not given: {}. Nothing was written",
                    refused.unwrap_or_else(|| "the caller gave none".to_owned())
                ),
            )),
        }
    }
}

fn public_key(key: &SigningKey) -> String {
    to_hex(&key.verifying_key().to_sec1_bytes())
}

/// The public key of the key in the PEM file at `path`, in hex.
pub fn public_key_of(path: &Path) -> Result<String, Error> {
    read_key(path).map(|key| public_key(&key))
}

/// A key given as the hex of a public key, or as a PEM key file.
pub fn public_key_or_file(text: &str) -> Result<String, Error> {
    if text.len() >= 66 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(text.to_owned());
    }
    public_key_of(Path::new(text))
}

/// Makes a new key and writes it to `path`, which only this account may
/// read. Never writes over a file. Returns the public key, in hex.
pub fn new_key(path: &Path) -> Result<String, Error> {
    let bad = |what: String| Error::invalid("--out", format!("{}: {what}", path.display()));
    let key = loop {
        let mut bytes = [0u8; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        // Nearly every 32 bytes are a key; the few that are not are drawn again.
        if let Ok(key) = SigningKey::from_slice(&bytes) {
            break key;
        }
    };
    let pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|error| bad(format!("the key could not be written as PEM: {error}")))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(path)
        .map_err(|error| bad(format!("cannot be made: {error}")))?;
    file.write_all(pem.as_bytes())?;
    file.sync_all()?;
    Ok(public_key(&key))
}

/// Reads a P-256 private key from PEM: PKCS#8 (`BEGIN PRIVATE KEY`) or
/// SEC1 (`BEGIN EC PRIVATE KEY`, as `openssl ecparam -genkey` writes it,
/// with or without its parameters block).
fn read_key(path: &Path) -> Result<SigningKey, Error> {
    let bad = |why: String| Error::invalid("key file", format!("{}: {why}", path.display()));
    let text =
        std::fs::read_to_string(path).map_err(|error| bad(format!("cannot be read: {error}")))?;
    if let Some(block) = pem_block(&text, "EC PRIVATE KEY") {
        return p256::SecretKey::from_sec1_pem(block)
            .map(SigningKey::from)
            .map_err(|error| bad(format!("is not a P-256 SEC1 key ({error})")));
    }
    if let Some(block) = pem_block(&text, "PRIVATE KEY") {
        return SigningKey::from_pkcs8_pem(block)
            .map_err(|error| bad(format!("is not a P-256 PKCS#8 key ({error})")));
    }
    Err(bad("holds no PEM private key".into()))
}

/// The PEM block labelled `label`, with its delimiters.
fn pem_block<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = text.find(&begin)?;
    let stop = text.get(start..)?.find(&end)? + start + end.len();
    text.get(start..stop)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_pem_block_is_found_by_its_label_alone() {
        let text = "-----BEGIN EC PARAMETERS-----\nBggqhkjOPQMBBw==\n-----END EC PARAMETERS-----\n-----BEGIN EC PRIVATE KEY-----\nabc\n-----END EC PRIVATE KEY-----\n";
        assert_eq!(
            pem_block(text, "EC PRIVATE KEY"),
            Some("-----BEGIN EC PRIVATE KEY-----\nabc\n-----END EC PRIVATE KEY-----")
        );
        assert_eq!(pem_block(text, "PRIVATE KEY"), None);
    }

    #[test]
    fn a_new_key_reads_back_is_private_and_is_never_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("key.pem");
        let public = new_key(&path).unwrap();
        assert_eq!(public_key_of(&path).unwrap(), public);
        assert_eq!(public_key_or_file(path.to_str().unwrap()).unwrap(), public);
        assert_eq!(public_key_or_file(&public).unwrap(), public);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(new_key(&path).is_err());
        assert_eq!(public_key_of(&path).unwrap(), public);
    }
}
