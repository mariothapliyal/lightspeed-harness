// Stands in for Apple's CoreGraphics and CoreFoundation on Linux, for scripts/check_swift.sh only.
@_exported import Foundation

/// A JSON true or false is held as a boolean number, whose Objective-C type is "c".
public func CFGetTypeID(_ value: NSNumber) -> UInt { String(cString: value.objCType) == "c" ? 21 : 22 }
public func CFBooleanGetTypeID() -> UInt { 21 }
