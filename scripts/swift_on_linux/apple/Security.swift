// Stands in for Apple's Security on Linux, to check types only. Nothing here runs. See README.md.
import Foundation

public typealias CFError = NSError
public final class SecAccessControl {}
public struct SecAccessControlCreateFlags: OptionSet, Sendable {
    public let rawValue: UInt
    public init(rawValue: UInt) { self.rawValue = rawValue }
    public static let privateKeyUsage = Self(rawValue: 1), userPresence = Self(rawValue: 2)
}
public let kSecAttrAccessibleWhenUnlockedThisDeviceOnly = ""
public func SecAccessControlCreateWithFlags(
    _ allocator: Any?, _ protection: Any, _ flags: SecAccessControlCreateFlags,
    _ error: UnsafeMutablePointer<Unmanaged<CFError>?>?
) -> SecAccessControl? { nil }
