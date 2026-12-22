//! Signed acts through `lsh` (decision 0004): with a key file
//! (`--sign-key`), or by the program that started `lsh`
//! (`--sign-with-caller`), as the Mac app does with a Secure Enclave key.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

use harness_core::person_key::to_hex;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{json, Value};

struct Lsh {
    root: tempfile::TempDir,
}

impl Lsh {
    /// A workspace whose policy names mario, and bob.
    fn new() -> Self {
        let lsh = Self {
            root: tempfile::tempdir().unwrap(),
        };
        let policy = lsh.file(
            "policy.json",
            json!({ "offer_validity_days": 30, "gst_basis_points": 1500, "approvers": ["mario", "bob"] })
                .to_string(),
        );
        lsh.ok("mario", &["offer", "policy", &policy]);
        lsh
    }

    fn path(&self, name: &str) -> String {
        self.root.path().join(name).to_str().unwrap().into()
    }

    fn file(&self, name: &str, bytes: impl AsRef<[u8]>) -> String {
        std::fs::write(self.path(name), bytes).unwrap();
        self.path(name)
    }

    fn command(&self, actor: &str, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lsh"));
        command
            .env_remove("LSH_SIGN_KEY")
            .args(["--root", &self.path("data"), "--tenant", "acme"])
            .args(["--shop", "acme", "--actor", actor])
            .args(args);
        command
    }

    fn run(&self, actor: &str, args: &[&str]) -> (i32, Value) {
        let output = self.command(actor, args).output().unwrap();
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

    /// Runs `lsh` as the Mac app does: answers what it asks to be signed
    /// with `answer`, and gives how often it asked and its reply.
    fn as_caller(&self, args: &[&str], answer: impl Fn(&Value) -> Value) -> (usize, i32, Value) {
        let mut child = self
            .command("mario", &[&["--sign-with-caller"], args].concat())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut asked = 0;
        let reply = loop {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            match serde_json::from_str::<Value>(&line) {
                Ok(request) if request.get("sign").is_some() => {
                    asked += 1;
                    writeln!(stdin, "{}", answer(&request["sign"])).unwrap();
                }
                _ => {
                    stdout.read_to_string(&mut line).unwrap();
                    break serde_json::from_str(&line).unwrap();
                }
            }
        };
        (asked, child.wait().unwrap().code().unwrap(), reply)
    }
}

fn sign(key: &SigningKey, request: &Value) -> Value {
    let text = request["message_hex"].as_str().unwrap();
    let message: Vec<u8> = (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect();
    let signature: Signature = key.sign(&message);
    json!({
        "public_key": to_hex(&key.verifying_key().to_sec1_bytes()),
        "signature": to_hex(&signature.to_der().to_bytes()),
    })
}

#[test]
fn a_person_makes_a_key_registers_it_and_signs_with_the_file() {
    let lsh = Lsh::new();
    let (mac, safe) = (lsh.path("mac.pem"), lsh.path("safe.pem"));
    // Making a key needs no workspace.
    let made = lsh.ok("mario", &["person", "new-key", "--out", &mac]);
    lsh.ok("mario", &["person", "new-key", "--out", &safe]);
    lsh.refused(
        "mario",
        &["person", "new-key", "--out", &mac],
        "cannot be made",
    );

    let sign = ["--sign-key", mac.as_str()];
    let signed = |args: &[&'static str]| [&sign[..], args].concat();
    lsh.refused(
        "mario",
        &signed(&["person", "register-key"]),
        "only key that can sign",
    );
    let registered = lsh.ok(
        "mario",
        &[
            &sign[..],
            &["person", "register-key", "--recovery-key", &safe],
        ]
        .concat(),
    );
    assert!(
        registered["findings"][1]
            .as_str()
            .unwrap()
            .starts_with("bob cannot act here"),
        "{registered:#}"
    );
    let keys = lsh.ok("claude", &["person", "keys"]);
    assert_eq!(
        keys["metadata"]["keys"][0]["public_key"],
        made["metadata"]["public_key"]
    );
    assert_eq!(keys["metadata"]["keys"].as_array().unwrap().len(), 2);

    lsh.refused(
        "mario",
        &["create-part", "plate", "Plate"],
        "must be signed",
    );
    lsh.ok("mario", &signed(&["create-part", "plate", "Plate"]));
    // The other key signs too, and revokes the first.
    let first = keys["metadata"]["keys"][0]["key"].as_str().unwrap();
    lsh.ok(
        "mario",
        &["--sign-key", &safe, "person", "revoke-key", "mario", first],
    );
    lsh.refused(
        "mario",
        &signed(&["create-part", "lid", "Lid"]),
        "not a key of mario's",
    );
    lsh.ok("claude", &["verify"]);
}

/// The Mac app's side of the exchange: asked once, only when there is
/// something to sign, and told what it is.
#[test]
fn the_program_that_started_lsh_signs_when_it_is_asked() {
    let lsh = Lsh::new();
    let key = SigningKey::from_slice(&[5; 32]).unwrap();
    let public = to_hex(&key.verifying_key().to_sec1_bytes());
    let register = [
        "person",
        "register-key",
        "--public-key",
        &public,
        "--no-recovery",
    ];
    let (asked, code, reply) = lsh.as_caller(&register, |request| sign(&key, request));
    assert_eq!((asked, code), (1, 0), "{reply:#}");

    let (asked, code, reply) = lsh.as_caller(&["create-part", "plate", "Plate"], |request| {
        assert_eq!(request["summary"], "Created part plate.");
        assert_eq!(request["writes"], json!(["part_created"]));
        assert_eq!(
            (&request["actor"], &request["tenant"]),
            (&json!("mario"), &json!("acme"))
        );
        sign(&key, request)
    });
    assert_eq!((asked, code), (1, 0), "{reply:#}");
    for read in [&["person", "keys"][..], &["state"], &["verify"]] {
        let (asked, code, _) = lsh.as_caller(read, |_| panic!("a read asks for nothing"));
        assert_eq!((asked, code), (0, 0), "{read:?}");
    }

    // A cancelled prompt, an answer that is none, and another key's.
    let other = SigningKey::from_slice(&[6; 32]).unwrap();
    for (answer, needle) in [
        (
            json!({ "refused": "the prompt was cancelled" }),
            "the prompt was cancelled",
        ),
        (json!({ "what": 1 }), "cannot be read"),
        (json!({}), "gave none"),
    ] {
        let (asked, code, reply) =
            lsh.as_caller(&["create-part", "lid", "Lid"], |_| answer.clone());
        assert_eq!((asked, code), (1, 1), "{reply:#}");
        assert!(
            reply["summary"].as_str().unwrap().contains(needle),
            "{reply:#}"
        );
    }
    let (_, code, reply) = lsh.as_caller(&["create-part", "lid", "Lid"], |request| {
        sign(&other, request)
    });
    assert_eq!(code, 1, "{reply:#}");
    assert!(lsh.ok("mario", &["state"])["parts"].get("lid").is_none());
}

/// Every way `lsh` writes in a person's name is signed, the ones that are
/// not one hub command too.
#[test]
fn a_gateway_token_is_issued_only_with_the_persons_signature() {
    let lsh = Lsh::new();
    let pem = lsh.path("key.pem");
    lsh.ok("mario", &["person", "new-key", "--out", &pem]);
    lsh.ok(
        "mario",
        &[
            "--sign-key",
            &pem,
            "person",
            "register-key",
            "--no-recovery",
        ],
    );
    let issue = [
        "auth",
        "issue",
        "--for-tenant",
        "buyer",
        "--for-actor",
        "agent",
    ];
    lsh.refused("mario", &issue, "must be signed");
    let tokens = |lsh: &Lsh| {
        lsh.ok("claude", &["auth", "list"])["metadata"]["tokens"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(tokens(&lsh), 0);
    lsh.ok("mario", &[&["--sign-key", &pem][..], &issue].concat());
    assert_eq!(tokens(&lsh), 1);
}

#[test]
fn a_key_file_that_is_not_p256_is_refused_before_the_hub() {
    let lsh = Lsh::new();
    let bad = lsh.file(
        "bad.pem",
        "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
    );
    lsh.refused("mario", &["--sign-key", &bad, "person", "keys"], "key file");
    lsh.refused("mario", &["person", "register-key"], "--public-key");
}
