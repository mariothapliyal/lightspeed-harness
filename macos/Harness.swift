import Dispatch
import Foundation

enum STLUnit: String, CaseIterable, Identifiable, Sendable {
    case um, mm, cm, m, `in`, ft

    var id: Self { self }
    var label: String { self == .um ? "µm" : rawValue }
}

struct Inspection: Decodable, Sendable {
    struct Measurements: Decodable, Sendable {
        let volume_mm3: Double
        let area_mm2: Double
        let bbox_min_mm: [Double]?
        let bbox_max_mm: [Double]?

        var bboxDimensionsMM: [Double]? {
            guard let min = bbox_min_mm, let max = bbox_max_mm,
                  min.count == 3, max.count == 3 else {
                return nil
            }
            return [max[0] - min[0], max[1] - min[1], max[2] - min[2]]
        }
    }

    struct Feature: Decodable, Identifiable, Sendable {
        let id: String
        let kind: String
        let diameter_mm: Double
        let length_mm: Double?
        let through: Bool?
    }

    struct ThinSection: Decodable, Identifiable, Sendable {
        let id: String
        let kind: String
        let thickness_mm: Double
        let span_mm: [Double]
    }

    let passed: Bool
    let measurements: Measurements?
    let features: [Feature]
    let thin_sections: [ThinSection]
    var findings: [String] = []

    private enum CodingKeys: String, CodingKey {
        case passed, measurements, features, thin_sections
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        passed = try container.decode(Bool.self, forKey: .passed)
        measurements = try container.decodeIfPresent(Measurements.self, forKey: .measurements)
        features = try container.decodeIfPresent([Feature].self, forKey: .features) ?? []
        thin_sections = try container.decodeIfPresent([ThinSection].self, forKey: .thin_sections) ?? []
        findings = []
    }

    static func formatMeasurement(_ value: Double) -> String {
        if value != 0 && abs(value) < 0.001 {
            return value.formatted(.number.precision(.significantDigits(1...4)))
        }
        return value.formatted(.number.precision(.fractionLength(0...3)))
    }
}

enum HarnessError: LocalizedError, Sendable {
    case message(String)
    case cancelled

    var errorDescription: String? {
        switch self {
        case .message(let text): text
        case .cancelled: "Inspection cancelled."
        }
    }
}

final class ProcessCancelToken: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var activeProcess: Process?

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    fileprivate func attach(_ process: Process) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if cancelled {
            return false
        }
        activeProcess = process
        return true
    }

    fileprivate func detach(_ process: Process) {
        lock.lock()
        defer { lock.unlock() }
        if activeProcess === process {
            activeProcess = nil
        }
    }

    func cancel() {
        let processToStop: Process?
        lock.lock()
        cancelled = true
        processToStop = activeProcess
        lock.unlock()
        if let processToStop, processToStop.isRunning {
            processToStop.terminate()
        }
    }
}

private final class SendableBox<Value>: @unchecked Sendable {
    let value: Value
    init(_ value: Value) { self.value = value }
}

private final class LockedDataBox: @unchecked Sendable {
    private let lock = NSLock()
    private var storage = Data()

    func set(_ data: Data) {
        lock.lock()
        storage = data
        lock.unlock()
    }

    func get() -> Data {
        lock.lock()
        defer { lock.unlock() }
        return storage
    }
}

private final class LockedFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var flag = false

    func set() {
        lock.lock()
        flag = true
        lock.unlock()
    }

    func get() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return flag
    }
}

struct Harness: Sendable {
    private struct Reply<Metadata: Decodable>: Decodable {
        let ok: Bool
        let summary: String
        let recovery_hint: String?
        let artifacts: [String]
        let findings: [String]
        let metadata: Metadata?
    }

    private struct Empty: Decodable {}
    private struct Revision: Decodable { let revision: String }

    let executable: URL
    let storage: URL

    func inspect(
        _ file: URL,
        stlUnit: STLUnit?,
        timeoutSeconds: Double = 60.0,
        cancelToken: ProcessCancelToken? = nil
    ) throws -> Inspection {
        if cancelToken?.isCancelled == true {
            throw HarnessError.cancelled
        }
        let format: String
        let tenant: String
        let units: [String]
        switch file.pathExtension.lowercased() {
        case "step", "stp":
            format = "model/step"
            tenant = "desktop-step"
            units = []
        case "stl":
            guard let stlUnit else {
                throw HarnessError.message("Select the unit used to export the STL file.")
            }
            format = "model/stl"
            tenant = "desktop-stl"
            units = ["--unit", "geometry=\(stlUnit.rawValue)"]
        default:
            throw HarnessError.message("Choose a STEP (.step or .stp) or STL (.stl) file.")
        }

        try FileManager.default.createDirectory(at: storage, withIntermediateDirectories: true)
        let part = "part-\(UUID().uuidString.lowercased())"
        let fileName = file.lastPathComponent
        let added: Reply<Empty> = try run(
            ["add-artifact", file.path, "--media-type", format],
            tenant: tenant,
            timeoutSeconds: timeoutSeconds,
            cancelToken: cancelToken
        )
        guard let artifact = added.artifacts.first else { throw unexpectedReply }
        let _: Reply<Empty> = try run(
            ["create-part", part, "--", fileName],
            tenant: tenant,
            timeoutSeconds: timeoutSeconds,
            cancelToken: cancelToken
        )
        let revision: Reply<Revision> = try run(
            ["create-revision", part, "--artifact", "geometry=\(artifact)"] + units,
            tenant: tenant,
            timeoutSeconds: timeoutSeconds,
            cancelToken: cancelToken
        )
        guard let revisionID = revision.metadata?.revision else { throw unexpectedReply }
        let reply: Reply<Inspection> = try run(
            ["inspect-geometry", revisionID],
            tenant: tenant,
            inspection: true,
            timeoutSeconds: timeoutSeconds,
            cancelToken: cancelToken
        )
        guard var report = reply.metadata else { throw unexpectedReply }
        report.findings = reply.findings
        return report
    }

    private var unexpectedReply: HarnessError {
        .message("The harness returned an incomplete report.")
    }

    private func run<Metadata: Decodable>(
        _ arguments: [String],
        tenant: String,
        inspection: Bool = false,
        timeoutSeconds: Double = 60.0,
        cancelToken: ProcessCancelToken? = nil
    ) throws -> Reply<Metadata> {
        let process = Process()
        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        process.executableURL = executable
        process.currentDirectoryURL = storage
        process.environment = [:]
        process.arguments = ["--root", storage.path, "--tenant", tenant, "--actor", "local"] + arguments
        process.standardOutput = stdoutPipe
        process.standardError = stderrPipe

        if let cancelToken, !cancelToken.attach(process) {
            throw HarnessError.cancelled
        }
        defer { cancelToken?.detach(process) }

        try process.run()

        let timedOut = LockedFlag()
        let processBox = SendableBox(process)
        let timer = DispatchSource.makeTimerSource(queue: DispatchQueue.global(qos: .utility))
        timer.schedule(deadline: .now() + max(timeoutSeconds, 0.1))
        timer.setEventHandler {
            timedOut.set()
            let proc = processBox.value
            if proc.isRunning {
                proc.terminate()
            }
        }
        timer.resume()
        defer { timer.cancel() }

        let stderrBox = LockedDataBox()
        let stderrHandleBox = SendableBox(stderrPipe.fileHandleForReading)
        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global(qos: .utility).async {
            defer { group.leave() }
            stderrBox.set(stderrHandleBox.value.readDataToEndOfFile())
        }
        let data = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
        group.wait()
        process.waitUntilExit()
        timer.cancel()

        if cancelToken?.isCancelled == true {
            throw HarnessError.cancelled
        }
        if timedOut.get() {
            throw HarnessError.message(
                "The inspection timed out after \(Int(timeoutSeconds.rounded())) seconds."
            )
        }

        guard process.terminationReason == .exit,
              let status = try? JSONDecoder().decode(Reply<Empty>.self, from: data) else {
            let errText = String(data: stderrBox.get(), encoding: .utf8)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !errText.isEmpty {
                let snippet = String(errText.prefix(400))
                throw HarnessError.message(
                    "The harness stopped before it could return a report: \(snippet)"
                )
            }
            throw HarnessError.message("The harness stopped before it could return a report.")
        }
        guard status.ok else {
            if let hint = status.recovery_hint, !hint.isEmpty {
                throw HarnessError.message("\(status.summary)\n\n\(hint)")
            }
            throw HarnessError.message(status.summary)
        }
        guard process.terminationStatus == 0 || (inspection && process.terminationStatus == 3),
              let reply = try? JSONDecoder().decode(Reply<Metadata>.self, from: data) else {
            throw unexpectedReply
        }
        return reply
    }
}
