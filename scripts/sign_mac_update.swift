import CryptoKit
import Darwin
import Foundation

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

func loadPrivateKey() -> Curve25519.Signing.PrivateKey {
    guard let encoded = ProcessInfo.processInfo.environment["LIGHTSPEED_UPDATE_SIGNING_KEY"]?
        .trimmingCharacters(in: .whitespacesAndNewlines),
          !encoded.isEmpty else {
        fail("LIGHTSPEED_UPDATE_SIGNING_KEY is not set.")
    }
    guard let raw = Data(base64Encoded: encoded), raw.count == 32 else {
        fail("LIGHTSPEED_UPDATE_SIGNING_KEY must be a base64-encoded 32-byte Ed25519 private key.")
    }
    do {
        return try Curve25519.Signing.PrivateKey(rawRepresentation: raw)
    } catch {
        fail("Invalid Ed25519 private key: \(error)")
    }
}

let args = Array(CommandLine.arguments.dropFirst())
guard let command = args.first else {
    fail("Usage: sign_mac_update.swift <public-key|sign <archive> <sig-out>|verify <archive> <sig> <pubkey-base64>>")
}

switch command {
case "public-key":
    guard args.count == 1 else { fail("Usage: sign_mac_update.swift public-key") }
    let key = loadPrivateKey()
    print(key.publicKey.rawRepresentation.base64EncodedString())

case "sign":
    guard args.count == 3 else { fail("Usage: sign_mac_update.swift sign <archive> <sig-out>") }
    let key = loadPrivateKey()
    let archiveURL = URL(fileURLWithPath: args[1])
    let outputURL = URL(fileURLWithPath: args[2])
    do {
        let data = try Data(contentsOf: archiveURL, options: .mappedIfSafe)
        let signature = try key.signature(for: data)
        guard key.publicKey.isValidSignature(signature, for: data) else {
            fail("Self-verification of generated signature failed.")
        }
        try Data((signature.base64EncodedString() + "\n").utf8).write(to: outputURL, options: .atomic)
    } catch {
        fail("Failed to sign \(archiveURL.path): \(error)")
    }

case "verify":
    guard args.count == 4 else { fail("Usage: sign_mac_update.swift verify <archive> <sig> <pubkey-base64>") }
    let archiveURL = URL(fileURLWithPath: args[1])
    let sigURL = URL(fileURLWithPath: args[2])
    let pubBase64 = args[3].trimmingCharacters(in: .whitespacesAndNewlines)
    guard let pubRaw = Data(base64Encoded: pubBase64), pubRaw.count == 32 else {
        fail("Public key must be a base64-encoded 32-byte Ed25519 key.")
    }
    do {
        let publicKey = try Curve25519.Signing.PublicKey(rawRepresentation: pubRaw)
        let sigText = try String(contentsOf: sigURL, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        guard let sigData = Data(base64Encoded: sigText), sigData.count == 64 else {
            fail("Signature file is not a valid base64-encoded 64-byte Ed25519 signature.")
        }
        let data = try Data(contentsOf: archiveURL, options: .mappedIfSafe)
        guard publicKey.isValidSignature(sigData, for: data) else {
            fail("Ed25519 signature verification failed for \(archiveURL.path).")
        }
    } catch {
        fail("Failed to verify \(archiveURL.path): \(error)")
    }

default:
    fail("Unknown command: \(command)")
}
