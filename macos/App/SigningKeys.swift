import CryptoKit
import Foundation
import LocalAuthentication
import Security

/// A key in this Mac's Secure Enclave (decision 0004). The private key never
/// leaves the enclave; each signature asks for Touch ID or the login password.
struct EnclaveActSigner: ActSigner {
    /// The enclave's wrapped key: usable only by this Mac's enclave.
    let blob: Data
    let publicKeyHex: String

    func sign(_ message: Data, reason: String) throws -> Data {
        let context = LAContext()
        context.localizedReason = reason
        let key = try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: blob, authenticationContext: context)
        return try key.signature(for: message).derRepresentation
    }

    /// The first characters of the key's digest, as the hub names it.
    var shortDigest: String {
        guard let bytes = Hex.decode(publicKeyHex) else { return "" }
        return String(Format.hexString(SHA256.hash(data: bytes)).prefix(12))
    }
}

/// Where this Mac keeps each actor's enclave key: its wrapped blob and its
/// public key, outside the data folder, which may be shared.
enum SigningKeys {
    private struct Stored: Codable {
        let blob: Data
        let publicKey: String
    }

    static var isAvailable: Bool { SecureEnclave.isAvailable }

    private static var folder: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support")
        return base.appendingPathComponent("Lightspeed Harness Keys")
    }

    private static func file(actor: String) -> URL {
        folder.appendingPathComponent("\(actor).enclave-key.json")
    }

    static func enclaveKey(actor: String) -> EnclaveActSigner? {
        guard let data = try? Data(contentsOf: file(actor: actor)),
              let stored = try? JSONDecoder().decode(Stored.self, from: data) else { return nil }
        return EnclaveActSigner(blob: stored.blob, publicKeyHex: stored.publicKey)
    }

    /// Makes a new enclave key for `actor`, which signs only with the person present.
    static func create(actor: String) throws -> EnclaveActSigner {
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(
            nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, [.privateKeyUsage, .userPresence], &error
        ) else {
            throw HarnessError.message("This Mac could not set up a signing key: \(error?.takeRetainedValue().localizedDescription ?? "unknown error").")
        }
        let key = try SecureEnclave.P256.Signing.PrivateKey(accessControl: access)
        let signer = EnclaveActSigner(blob: key.dataRepresentation,
                                      publicKeyHex: Format.hexString(key.publicKey.x963Representation))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        let data = try JSONEncoder().encode(Stored(blob: signer.blob, publicKey: signer.publicKeyHex))
        try data.write(to: file(actor: actor), options: [.atomic, .withoutOverwriting])
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file(actor: actor).path)
        return signer
    }

    /// Forgets this Mac's key for `actor`. A key still registered in a
    /// workspace is revoked there with `lsh person revoke-key`.
    static func remove(actor: String) throws {
        try FileManager.default.removeItem(at: file(actor: actor))
    }
}
