// Stands in for Apple's CryptoKit on Linux, for scripts/check_swift.sh only: the few names the Mac
// app's client uses, with real SHA-256 and, through the openssl command, real P-256 signatures.
// Never part of the app.
import Foundation

public struct SHA256Digest: Sequence, Sendable {
    let bytes: [UInt8]
    public func makeIterator() -> IndexingIterator<[UInt8]> { bytes.makeIterator() }
}

public struct SHA256 {
    private var data: [UInt8] = []

    public init() {}

    public mutating func update<D: DataProtocol>(data: D) { self.data += Array(data) }

    public func finalize() -> SHA256Digest { SHA256Digest(bytes: Self.digest(data)) }

    public static func hash<D: DataProtocol>(data: D) -> SHA256Digest { SHA256Digest(bytes: digest(Array(data))) }

    /// The first 32 bits of the fractional parts of the cube roots of the first 64 primes (FIPS 180-4).
    private static let k: [UInt32] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2
    ]

    private static func digest(_ message: [UInt8]) -> [UInt8] {
        var h: [UInt32] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19]
        var padded = message + [0x80]
        while padded.count % 64 != 56 { padded.append(0) }
        let bits = UInt64(message.count) * 8
        for shift in stride(from: 56, through: 0, by: -8) { padded.append(UInt8(truncatingIfNeeded: bits >> UInt64(shift))) }
        func rotate(_ x: UInt32, _ n: UInt32) -> UInt32 { x >> n | x << (32 - n) }
        for block in stride(from: 0, to: padded.count, by: 64) {
            var w = [UInt32](repeating: 0, count: 64)
            for i in 0..<16 {
                for j in 0..<4 { w[i] = w[i] << 8 | UInt32(padded[block + i * 4 + j]) }
            }
            for i in 16..<64 {
                let a = rotate(w[i - 15], 7) ^ rotate(w[i - 15], 18) ^ w[i - 15] >> 3
                let b = rotate(w[i - 2], 17) ^ rotate(w[i - 2], 19) ^ w[i - 2] >> 10
                w[i] = w[i - 16] &+ a &+ w[i - 7] &+ b
            }
            var v = h
            for i in 0..<64 {
                let s1 = rotate(v[4], 6) ^ rotate(v[4], 11) ^ rotate(v[4], 25)
                let t1 = v[7] &+ s1 &+ (v[4] & v[5] ^ ~v[4] & v[6]) &+ k[i] &+ w[i]
                let s0 = rotate(v[0], 2) ^ rotate(v[0], 13) ^ rotate(v[0], 22)
                let t2 = s0 &+ (v[0] & v[1] ^ v[0] & v[2] ^ v[1] & v[2])
                v = [t1 &+ t2, v[0], v[1], v[2], v[3] &+ t1, v[4], v[5], v[6]]
            }
            for i in 0..<8 { h[i] = h[i] &+ v[i] }
        }
        return h.flatMap { word in [24, 16, 8, 0].map { UInt8(truncatingIfNeeded: word >> UInt32($0)) } }
    }
}

public enum P256 {
    public enum Signing {
        public struct ECDSASignature: Sendable { public let derRepresentation: Data }
        public struct PublicKey: Sendable { public let x963Representation: Data }

        public struct PrivateKey: Sendable {
            public let rawRepresentation: Data
            public let publicKey: PublicKey

            public init() {
                // Nearly every 32 bytes are a key.
                while true {
                    let bytes = Data((0..<32).map { _ in UInt8.random(in: 0...255) })
                    if let key = try? PrivateKey(rawRepresentation: bytes) { self = key; return }
                }
            }

            public init<D: ContiguousBytes>(rawRepresentation: D) throws {
                let raw = rawRepresentation.withUnsafeBytes { Data($0) }
                self.rawRepresentation = raw
                let spki = try Self.openssl(["ec", "-pubout", "-outform", "DER", "-conv_form", "uncompressed"], key: raw, input: Data(), keyFlag: "-in")
                publicKey = PublicKey(x963Representation: Data(spki.suffix(65)))
            }

            public func signature<D: DataProtocol>(for data: D) throws -> ECDSASignature {
                ECDSASignature(derRepresentation: try Self.openssl(["dgst", "-sha256"], key: rawRepresentation, input: Data(data), keyFlag: "-sign"))
            }

            /// Runs openssl with the key as a SEC1 PEM file and `input` on its standard input.
            private static func openssl(_ arguments: [String], key: Data, input: Data, keyFlag: String) throws -> Data {
                let der = Data([0x30, 0x31, 0x02, 0x01, 0x01, 0x04, 0x20]) + key
                    + Data([0xa0, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07])
                let file = FileManager.default.temporaryDirectory.appendingPathComponent("p256-\(UUID()).pem")
                try "-----BEGIN EC PRIVATE KEY-----\n\(der.base64EncodedString())\n-----END EC PRIVATE KEY-----\n"
                    .write(to: file, atomically: true, encoding: .utf8)
                defer { try? FileManager.default.removeItem(at: file) }
                let (process, stdin, stdout) = (Process(), Pipe(), Pipe())
                process.executableURL = URL(fileURLWithPath: "/usr/bin/openssl")
                process.arguments = arguments + [keyFlag, file.path]
                process.standardInput = stdin
                process.standardOutput = stdout
                process.standardError = FileHandle.nullDevice
                try process.run()
                stdin.fileHandleForWriting.write(input)
                try stdin.fileHandleForWriting.close()
                let result = stdout.fileHandleForReading.readDataToEndOfFile()
                process.waitUntilExit()
                guard process.terminationStatus == 0 else { throw CocoaError(.featureUnsupported) }
                return result
            }
        }
    }
}
