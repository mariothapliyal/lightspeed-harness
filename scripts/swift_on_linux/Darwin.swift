// Stands in for Apple's Darwin module on Linux, for scripts/check_swift.sh only.
@_exported import Glibc
import Dispatch

public let O_EVTONLY: Int32 = O_RDONLY
/// Linux has no such flag for a pipe; the test ignores the signal instead (see `ignoreBrokenPipes`).
public let F_SETNOSIGPIPE: Int32 = 73

public protocol DispatchSourceFileSystemObject: DispatchSourceProtocol {}

public struct FileSystemEvent: OptionSet, Sendable {
    public let rawValue: UInt
    public init(rawValue: UInt) { self.rawValue = rawValue }
    public static let delete = Self(rawValue: 1), write = Self(rawValue: 2), extend = Self(rawValue: 4)
    public static let rename = Self(rawValue: 32), revoke = Self(rawValue: 64)
}

/// Watches a file by asking for its size and times: Linux has no kqueue.
private final class PollingSource: DispatchSourceFileSystemObject, @unchecked Sendable {
    private let timer: DispatchSourceTimer
    private let descriptor: Int32
    private var last: [Int]
    private var event: (() -> Void)?

    init(descriptor: Int32, queue: DispatchQueue?) {
        self.descriptor = descriptor
        timer = DispatchSource.makeTimerSource(queue: queue)
        last = Self.look(descriptor)
        timer.schedule(deadline: .now() + 0.02, repeating: 0.02)
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            let now = Self.look(self.descriptor)
            if now != self.last {
                self.last = now
                self.event?()
            }
        }
    }

    private static func look(_ descriptor: Int32) -> [Int] {
        var info = stat()
        guard fstat(descriptor, &info) == 0 else { return [] }
        return [Int(info.st_size), info.st_mtim.tv_sec, info.st_mtim.tv_nsec, info.st_ctim.tv_sec, info.st_ctim.tv_nsec, Int(info.st_nlink)]
    }

    var handle: UInt { UInt(descriptor) }
    var mask: UInt { 0 }
    var data: UInt { 0 }
    var isCancelled: Bool { timer.isCancelled }
    func setEventHandler(qos: DispatchQoS, flags: DispatchWorkItemFlags, handler: DispatchSourceHandler?) { event = handler }
    func setEventHandler(handler: DispatchWorkItem) { event = { handler.perform() } }
    func setCancelHandler(qos: DispatchQoS, flags: DispatchWorkItemFlags, handler: DispatchSourceHandler?) {
        timer.setCancelHandler(qos: qos, flags: flags, handler: handler)
    }
    func setCancelHandler(handler: DispatchWorkItem) { timer.setCancelHandler(handler: handler) }
    func setRegistrationHandler(qos: DispatchQoS, flags: DispatchWorkItemFlags, handler: DispatchSourceHandler?) {}
    func setRegistrationHandler(handler: DispatchWorkItem) {}
    func cancel() { timer.cancel() }
    func resume() { timer.resume() }
    func suspend() { timer.suspend() }
    func activate() { timer.activate() }
}

extension DispatchSource {
    public class func makeFileSystemObjectSource(
        fileDescriptor: Int32, eventMask: Darwin.FileSystemEvent, queue: DispatchQueue? = nil
    ) -> DispatchSourceFileSystemObject {
        PollingSource(descriptor: fileDescriptor, queue: queue)
    }
}
