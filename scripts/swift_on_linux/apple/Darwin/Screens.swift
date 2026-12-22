// What the app uses of Darwin beyond ../../Darwin.swift. To check types only.

// On a Mac these come with Foundation. The one file of the app that asks the network imports Darwin too.
@_exported import FoundationNetworking

public let RENAME_SWAP: Int32 = 2
public func renameatx_np(
    _ from: Int32, _ fromPath: UnsafePointer<CChar>, _ to: Int32, _ toPath: UnsafePointer<CChar>, _ flags: UInt32
) -> Int32 { -1 }
