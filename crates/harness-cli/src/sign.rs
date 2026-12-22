//! How `lsh` signs the commands it runs in the name of a person with a
//! registered key (decision 0004).
//!
//! - `--sign-key PATH` signs each command with a P-256 key in a PEM file.
//! - `--signing-request` prints what to sign and runs nothing that writes,
//!   for a signer outside `lsh`, such as the Mac app's Secure Enclave key.
//! - `--signature HEX --signed-seq N` runs the command with that signature.

use std::path::Path;

use harness_core::hub::{Signed, SigningRequest};
use harness_core::person_key::to_hex;
use harness_core::{Command, Context, Error, Hub, ToolResult};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::DecodePrivateKey;

pub enum Signer {
    /// No signature: the actor has no key.
    Unsigned,
    /// Sign each command with this key.
    Key(Box<SigningKey>),
    /// A signature made outside `lsh`.
    Given(Signed),
    /// Print what to sign; run only reads.
    Request,
}

impl Signer {
    /// The signer the flags name; at most one way is given (clap checks).
    pub fn from_flags(
        key: Option<&Path>,
        signature: Option<String>,
        signed_seq: Option<u64>,
        request: bool,
    ) -> Result<Self, Error> {
        if request {
            return Ok(Self::Request);
        }
        if let Some(path) = key {
            return read_key(path).map(|key| Self::Key(Box::new(key)));
        }
        match (signature, signed_seq) {
            (Some(signature), Some(seq)) => Ok(Self::Given(Signed { seq, signature })),
            (None, None) => Ok(Self::Unsigned),
            _ => Err(Error::invalid(
                "--signature",
                "and --signed-seq go together: the signature names the entry it was made at",
            )),
        }
    }

    /// Whether the flags ask only what to sign.
    pub fn only_asks(&self) -> bool {
        matches!(self, Self::Request)
    }

    /// The public key of `--sign-key`, in hex, for registering it.
    pub fn public_key(&self) -> Option<String> {
        match self {
            Self::Key(key) => Some(to_hex(&key.verifying_key().to_sec1_bytes())),
            _ => None,
        }
    }

    /// Runs `command` as `context.actor`, signed the way the flags say.
    pub fn execute(&self, hub: &Hub, context: &Context, command: Command) -> ToolResult {
        match self {
            Self::Unsigned => hub.execute(context, command),
            Self::Given(signed) => hub.execute_signed(context, command, Some(signed.clone())),
            Self::Request if command.is_read_only() => hub.execute(context, command),
            Self::Request => match hub.signing_request(context, &command) {
                Ok(request) => request_result(context, &command, &request),
                Err(error) => harness_core::hub::refusal(&error),
            },
            Self::Key(key) => match hub.signing_request(context, &command) {
                Ok(request) => {
                    let signature: Signature = key.sign(&request.message);
                    let signed = Signed {
                        seq: request.seq,
                        signature: to_hex(&signature.to_der().to_bytes()),
                    };
                    hub.execute_signed(context, command, Some(signed))
                }
                Err(error) => harness_core::hub::refusal(&error),
            },
        }
    }
}

fn request_result(context: &Context, command: &Command, request: &SigningRequest) -> ToolResult {
    ToolResult::success(format!(
        "Sign this to run {} as {} at entry {}. Nothing was run.",
        command.kind(),
        context.actor,
        request.seq
    ))
    .meta("signing_message_hex", to_hex(&request.message))
    .meta("signed_seq", request.seq)
    .meta("command", request.command.as_str())
    .meta("command_kind", command.kind())
    .next(format!(
        "Sign the message's bytes with ECDSA P-256 and SHA-256, then run the same command again with --signature DER_HEX --signed-seq {}.",
        request.seq
    ))
}

/// Reads a P-256 private key from PEM: PKCS#8 (`BEGIN PRIVATE KEY`) or
/// SEC1 (`BEGIN EC PRIVATE KEY`, as `openssl ecparam -genkey` writes it,
/// with or without its parameters block).
fn read_key(path: &Path) -> Result<SigningKey, Error> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        Error::invalid(
            "--sign-key",
            format!("{} cannot be read: {error}", path.display()),
        )
    })?;
    let bad = |why: String| Error::invalid("--sign-key", format!("{}: {why}", path.display()));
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
}
