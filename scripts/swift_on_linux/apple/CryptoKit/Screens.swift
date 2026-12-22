// What the app uses of CryptoKit beyond ../../CryptoKit.swift: the Secure Enclave. To check types only.
import Foundation
import LocalAuthentication
import Security

public enum SecureEnclave {
    public static var isAvailable: Bool { false }
    public enum P256 {
        public enum Signing {
            public struct PrivateKey {
                public init(dataRepresentation: Data, authenticationContext: LAContext? = nil) throws {}
                public init(accessControl: SecAccessControl, authenticationContext: LAContext? = nil) throws {}
                public var dataRepresentation: Data { Data() }
                public var publicKey: CryptoKit.P256.Signing.PublicKey { fatalError() }
                public func signature<D: DataProtocol>(for data: D) throws -> CryptoKit.P256.Signing.ECDSASignature { fatalError() }
            }
        }
    }
}
