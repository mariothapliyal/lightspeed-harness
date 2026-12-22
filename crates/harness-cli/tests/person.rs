//! Signed acts through `lsh` (decision 0004): a person registers a key from
//! a PEM file and signs each command with `--sign-key`, or asks for the
//! message with `--signing-request` and gives a signature made elsewhere
//! with `--signature` and `--signed-seq`, as the Mac app does.

#![allow(clippy::unwrap_used)]

use std::process::Command;

use harness_core::person_key::to_hex;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::{EncodePrivateKey, LineEnding};
use serde_json::{json, Value};

struct Lsh {
    root: tempfile::TempDir,
}

impl Lsh {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> String {
        let path = self.root.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().into()
    }

    fn run(&self, actor: &str, args: &[&str]) -> (i32, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_lsh"))
            .env_remove("LSH_SIGN_KEY")
            .args([
                "--root",
                self.root.path().to_str().unwrap(),
                "--tenant",
                "acme",
                "--actor",
                actor,
            ])
            .args(args)
            .output()
            .unwrap();
        (
            output.status.code().unwrap(),
            serde_json::from_slice(&output.stdout).unwrap_or(Value::Null),
        )
    }

    fn ok(&self, actor: &str, args: &[&str]) -> Value {
        let (code, value) = self.run(actor, args);
        assert_eq!(code, 0, "{args:?}: {value:#}");
        value
    }

    fn refused(&self, actor: &str, args: &[&str], needle: &str) {
        let (code, value) = self.run(actor, args);
        assert_eq!(code, 1, "{args:?}: {value:#}");
        let summary = value["summary"].as_str().unwrap();
        assert!(
            summary.contains(needle),
            "{summary:?} does not mention {needle:?}"
        );
    }
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_slice(&[seed; 32]).unwrap()
}

#[test]
fn a_person_registers_a_key_and_signs_with_it_or_elsewhere() {
    let lsh = Lsh::new();
    let policy = lsh.file(
        "policy.json",
        json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario"] })
            .to_string(),
    );
    lsh.ok("mario", &["offer", "policy", &policy]);

    let mario = key(5);
    let pem = mario.to_pkcs8_pem(LineEnding::LF).unwrap();
    let pem = lsh.file("mario.pem", pem.as_bytes());
    let registered = lsh.ok("mario", &["--sign-key", &pem, "person", "register-key"]);
    assert_eq!(
        registered["metadata"]["key"],
        json!(harness_core::Digest::of(&mario.verifying_key().to_sec1_bytes()).as_str())
    );

    // Unsigned, mario is refused; signed with the key file, he is not.
    lsh.refused(
        "mario",
        &["create-part", "plate", "Plate"],
        "must be signed",
    );
    lsh.ok(
        "mario",
        &["--sign-key", &pem, "create-part", "plate", "Plate"],
    );
    // Reads need no signature.
    let keys = lsh.ok("mario", &["person", "keys"]);
    assert_eq!(keys["metadata"]["keys"][0]["person"], "mario");

    // Asked what to sign for a read, lsh runs the read: there is nothing to sign.
    let asked = lsh.ok("mario", &["--signing-request", "person", "keys"]);
    assert_eq!(
        asked["metadata"]["keys"], keys["metadata"]["keys"],
        "{asked:#}"
    );

    // Signed elsewhere: ask what to sign, which runs nothing.
    let request = lsh.ok("mario", &["--signing-request", "create-part", "lid", "Lid"]);
    let seq = request["metadata"]["signed_seq"].as_u64().unwrap();
    let message = hex(request["metadata"]["signing_message_hex"].as_str().unwrap());
    let state = lsh.ok("mario", &["state"]);
    assert!(state["parts"].get("lid").is_none(), "nothing was run");
    let signature: Signature = mario.sign(&message);
    let der = to_hex(&signature.to_der().to_bytes());
    let seq = seq.to_string();
    let signed = ["--signature", der.as_str(), "--signed-seq", seq.as_str()];
    lsh.ok(
        "mario",
        &[&signed[..], &["create-part", "lid", "Lid"]].concat(),
    );
    // The same signature twice: the log moved on.
    lsh.refused(
        "mario",
        &[&signed[..], &["create-part", "lid2", "Lid"]].concat(),
        "sign the command again",
    );
    // A signature without the entry it names.
    lsh.refused(
        "mario",
        &["--signature", &der, "create-part", "x", "X"],
        "--signed-seq",
    );

    // Asking what to sign for an export leaves its file alone.
    let out = lsh.root.path().join("never.nc");
    lsh.run(
        "mario",
        &[
            "--signing-request",
            "job",
            "export",
            "0000000000000000000000000000000000000000000000000000000000000000",
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert!(!out.exists(), "the export file was not created");

    // The log replays with every signature checked again.
    lsh.ok("mario", &["verify"]);
}

#[test]
fn a_key_file_that_is_not_p256_is_refused_before_the_hub() {
    let lsh = Lsh::new();
    let bad = lsh.file(
        "bad.pem",
        "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
    );
    lsh.refused(
        "mario",
        &["--sign-key", &bad, "person", "keys"],
        "--sign-key",
    );
    lsh.refused("mario", &["person", "register-key"], "--public-key");
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}
