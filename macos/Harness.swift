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
    case refused(summary: String, hint: String?)
    case cancelled

    var errorDescription: String? {
        switch self {
        case .message(let text): text
        case .refused(let summary, _): summary
        case .cancelled: "Inspection cancelled."
        }
    }

    /// What the harness says to do next, when it said anything.
    var recoveryHint: String? {
        if case .refused(_, let hint) = self { return hint }
        return nil
    }
}

/// Stops the `lsh` process a caller is waiting on. Cancelling before the
/// process starts makes the call throw `HarnessError.cancelled` instead.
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

/// The one-shot inspection the packaged smoke test exercises. It keeps each
/// file in its own throwaway part so a quick check never touches a workspace.
struct Harness: Sendable {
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
        let kind = try GeometryKind(file: file)
        let tenant = kind == .step ? "desktop-step" : "desktop-stl"
        var units: [String: String] = [:]
        if kind == .stl {
            guard let stlUnit else {
                throw HarnessError.message("Select the unit used to export the STL file.")
            }
            units["geometry"] = stlUnit.rawValue
        }

        try FileManager.default.createDirectory(at: storage, withIntermediateDirectories: true)
        let client = HarnessClient(
            executable: executable, root: storage, tenant: tenant, actor: "local", shop: nil,
            timeoutSeconds: timeoutSeconds, cancelToken: cancelToken
        )
        let part = "part-\(UUID().uuidString.lowercased())"
        let artifact = try client.addArtifact(file, mediaType: kind.mediaType)
        try client.createPart(part, name: file.lastPathComponent)
        let revision = try client.createRevision(part: part, artifacts: ["geometry": artifact], units: units)
        let reply = try client.inspect(revision)
        guard case .object = reply.metadata,
              var report = try? JSONDecoder().decode(Inspection.self, from: reply.metadataData) else {
            throw HarnessError.message("The harness returned an incomplete report.")
        }
        report.findings = reply.findings
        return report
    }
}

enum GeometryKind: Sendable, Equatable {
    case step, stl

    init(file: URL) throws {
        switch file.pathExtension.lowercased() {
        case "step", "stp": self = .step
        case "stl": self = .stl
        default: throw HarnessError.message("Choose a STEP (.step or .stp) or STL (.stl) file.")
        }
    }

    var mediaType: String { self == .step ? "model/step" : "model/stl" }
}

/// The standard reply every hub command prints.
struct Reply: Sendable {
    let ok: Bool
    let summary: String
    let artifacts: [String]
    let findings: [String]
    let metadata: JSON
    let nextActions: [String]
    let recoveryHint: String?
    let exitCode: Int32

    /// Exit code 3 means the check ran and did not pass.
    var checkPassed: Bool { exitCode == 0 }

    var metadataData: Data {
        (try? JSONEncoder().encode(metadata)) ?? Data("{}".utf8)
    }

    init(json: JSON, exitCode: Int32) throws {
        guard let ok = json["ok"]?.bool, let summary = json["summary"]?.string else {
            throw HarnessError.message("The harness returned an incomplete report.")
        }
        self.ok = ok
        self.summary = summary
        artifacts = json["artifacts"]?.strings ?? []
        findings = json["findings"]?.strings ?? []
        metadata = json["metadata"] ?? .object([:])
        nextActions = json["next_actions"]?.strings ?? []
        recoveryHint = json["recovery_hint"]?.string
        self.exitCode = exitCode
    }
}

/// Runs `lsh` for one tenant and actor. Every call passes its identity on the
/// command line, so nothing depends on the caller's environment.
struct HarnessClient: Sendable {
    let executable: URL
    let root: URL
    let tenant: String
    let actor: String
    let shop: String?
    /// How long one `lsh` call may run before it is stopped. Workspace calls
    /// have no limit, since a worker may be given minutes; the one-shot
    /// inspection sets one.
    var timeoutSeconds: Double? = nil
    var cancelToken: ProcessCancelToken? = nil

    func with(tenant: String, actor: String? = nil) -> HarnessClient {
        HarnessClient(
            executable: executable, root: root, tenant: tenant, actor: actor ?? self.actor, shop: shop,
            timeoutSeconds: timeoutSeconds, cancelToken: cancelToken
        )
    }

    // MARK: Parts, files and revisions

    func createPart(_ part: String, name: String) throws {
        _ = try command(["create-part", part, "--", name])
    }

    func addArtifact(_ file: URL, mediaType: String) throws -> String {
        let reply = try command(["add-artifact", file.path, "--media-type", mediaType])
        guard let digest = reply.artifacts.first else { throw incomplete }
        return digest
    }

    func createRevision(
        part: String, artifacts: [String: String], parent: String? = nil,
        material: String? = nil, quantity: Int? = nil, units: [String: String] = [:]
    ) throws -> String {
        var arguments = ["create-revision", part]
        for (role, digest) in artifacts.sorted(by: { $0.key < $1.key }) {
            arguments += ["--artifact", "\(role)=\(digest)"]
        }
        for (role, unit) in units.sorted(by: { $0.key < $1.key }) {
            arguments += ["--unit", "\(role)=\(unit)"]
        }
        if let parent { arguments += ["--parent", parent] }
        if let material, !material.isEmpty { arguments += ["--material", material] }
        if let quantity { arguments += ["--quantity", String(quantity)] }
        let reply = try command(arguments)
        guard let revision = reply.metadata["revision"]?.string else { throw incomplete }
        return revision
    }

    // MARK: Checks

    func inspect(_ revision: String, crossCheck: String? = nil) throws -> Reply {
        var arguments = ["inspect-geometry", revision]
        if let crossCheck { arguments += ["--cross-check", crossCheck] }
        return try command(arguments, allowFailedCheck: true)
    }

    func render(_ revision: String) throws -> String {
        let reply = try command(["render-geometry", revision])
        guard let render = reply.metadata["render"]?.string ?? reply.artifacts.first else { throw incomplete }
        return render
    }

    func checkRequirements(_ revision: String) throws -> Reply {
        try command(["check-requirements", revision], allowFailedCheck: true)
    }

    func checkDFM(_ revision: String) throws -> Reply {
        try command(["check-dfm", revision], allowFailedCheck: true)
    }

    func proposeOptions(_ revision: String) throws -> Reply {
        try command(["propose-options", revision])
    }

    func requestQuote(_ revision: String, quantity: Int?) throws -> Reply {
        var arguments = ["request-quote", revision]
        if let quantity { arguments += ["--quantity", String(quantity)] }
        return try command(arguments)
    }

    func getQuote(_ quote: String) throws -> Reply {
        try command(["get-quote", quote])
    }

    // MARK: Requirements and questions

    func addDimension(
        part: String, nominal: String, upper: String, lower: String,
        measure: String?, feature: String?, said: String
    ) throws -> String {
        var arguments = ["add-dimension", part, nominal, upper, lower, "--said", said]
        if let measure { arguments += ["--measure", measure] }
        if let feature { arguments += ["--feature", feature] }
        let reply = try command(arguments)
        guard let requirement = reply.metadata["requirement"]?.string else { throw incomplete }
        return requirement
    }

    func confirmRequirement(_ requirement: String, feature: String?) throws -> Reply {
        var arguments = ["confirm-requirement", requirement]
        if let feature { arguments += ["--feature", feature] }
        return try command(arguments)
    }

    func answerQuestion(_ question: String, answer: String) throws -> Reply {
        try command(["answer-question", question, "--", answer])
    }

    func readIntake(part: String, artifact: String) throws -> Reply {
        try command(["read-intake", part, artifact])
    }

    // MARK: Shop declarations (run as the shop tenant)

    func declareMachineProfile(_ file: URL) throws -> Reply {
        try command(["declare-machine-profile", file.path])
    }

    func declarePriceBook(_ file: URL) throws -> Reply {
        try command(["declare-price-book", file.path])
    }

    // MARK: State

    /// The tenant's current state, rebuilt by the hub from its log.
    func state() throws -> JSON {
        let (json, status) = try execute(["state"])
        if status == 0, json["seq"] != nil { return json }
        throw refusal(from: json, status: status)
    }

    /// Rebuilds the state from the log and re-reads every stored file.
    func verify() throws -> VerifyResult {
        let (json, status) = try execute(["verify"])
        if status == 0, json["seq"] != nil {
            return VerifyResult(ok: true, summary: "Every event and stored file checks out.", eventCount: json["seq"]?.int ?? 0)
        }
        if let reply = try? Reply(json: json, exitCode: status) {
            return VerifyResult(ok: false, summary: reply.summary, eventCount: 0)
        }
        throw incomplete
    }

    // MARK: Running lsh

    private var incomplete: HarnessError {
        .message("The harness returned an incomplete report.")
    }

    func command(_ arguments: [String], allowFailedCheck: Bool = false) throws -> Reply {
        let (json, status) = try execute(arguments)
        let reply: Reply
        do {
            reply = try Reply(json: json, exitCode: status)
        } catch {
            throw HarnessError.message("The harness stopped before it could return a report.")
        }
        guard reply.ok else { throw HarnessError.refused(summary: reply.summary, hint: reply.recoveryHint) }
        guard status == 0 || (allowFailedCheck && status == 3) else { throw incomplete }
        return reply
    }

    private func refusal(from json: JSON, status: Int32) -> HarnessError {
        if let reply = try? Reply(json: json, exitCode: status) {
            return .refused(summary: reply.summary, hint: reply.recoveryHint)
        }
        return incomplete
    }

    private func execute(_ arguments: [String]) throws -> (JSON, Int32) {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let process = Process()
        let stdoutPipe = Pipe()
        let stderrPipe = Pipe()
        process.executableURL = executable
        process.currentDirectoryURL = root
        process.environment = [:]
        var identity = ["--root", root.path, "--tenant", tenant, "--actor", actor]
        if let shop { identity += ["--shop", shop] }
        process.arguments = identity + arguments
        process.standardOutput = stdoutPipe
        process.standardError = stderrPipe

        if let cancelToken, !cancelToken.attach(process) {
            throw HarnessError.cancelled
        }
        defer { cancelToken?.detach(process) }

        try process.run()

        let timedOut = LockedFlag()
        let processBox = SendableBox(process)
        var timer: DispatchSourceTimer?
        if let timeoutSeconds {
            let source = DispatchSource.makeTimerSource(queue: DispatchQueue.global(qos: .utility))
            source.schedule(deadline: .now() + max(timeoutSeconds, 0.1))
            source.setEventHandler {
                timedOut.set()
                let proc = processBox.value
                if proc.isRunning {
                    proc.terminate()
                }
            }
            source.resume()
            timer = source
        }
        defer { timer?.cancel() }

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
        timer?.cancel()

        if cancelToken?.isCancelled == true {
            throw HarnessError.cancelled
        }
        if timedOut.get(), let timeoutSeconds {
            throw HarnessError.message(
                "The harness timed out after \(Int(timeoutSeconds.rounded())) seconds."
            )
        }
        guard process.terminationReason == .exit, let json = try? JSON.parse(data) else {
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
        return (json, process.terminationStatus)
    }
}

struct VerifyResult: Sendable, Equatable {
    let ok: Bool
    let summary: String
    let eventCount: Int
}

// MARK: - Products

extension HarnessClient {
    func createProduct(_ id: String, name: String) throws -> Reply {
        try command(["product", "create", id, name])
    }

    /// Adds the rows of a bom.toml, CSV or Markdown parts list to a product.
    func importPartsList(product: String, file: URL) throws -> Reply {
        try command(["product", "import", product, file.path])
    }

    func updateProduct(_ id: String) throws -> Reply {
        try command(["product", "update", id])
    }

    func productBOM(_ revision: String, flat: Bool) throws -> Reply {
        try command(["product", "bom", revision] + (flat ? ["--flat"] : []))
    }

    func productCost(_ revision: String, quantity: Int) throws -> Reply {
        try command(["product", "cost", revision, "--quantity", "\(quantity)"])
    }

    func exportProduct(_ revision: String, format: String, costQuantity: Int?, to file: URL) throws -> Reply {
        var arguments = ["product", "export", revision, "--format", format, "--out", file.path]
        if let costQuantity { arguments += ["--cost-quantity", "\(costQuantity)"] }
        return try command(arguments)
    }

    func declareSourcingPolicy(_ file: URL) throws -> Reply {
        try command(["offer", "policy", file.path])
    }

    func offers(for item: ItemRef) throws -> Reply {
        guard let flags = item.flags() else { throw HarnessError.message("A sub-assembly is priced from its own lines.") }
        return try command(["offer", "list"] + flags)
    }

    func recordOffer(spec: URL, capture: URL, mediaType: String) throws -> Reply {
        try command(["offer", "record", spec.path, "--capture", capture.path, "--media-type", mediaType])
    }

    func approveOffer(_ offer: String) throws -> Reply {
        try command(["offer", "approve", offer])
    }

    func rejectOffer(_ offer: String, reason: String) throws -> Reply {
        try command(["offer", "reject", offer, "--reason", reason])
    }

    func startBuild(_ id: String, revision: String, quantity: Int) throws -> Reply {
        try command(["build", "start", id, revision, "--quantity", "\(quantity)"])
    }

    func setBuildStatus(
        _ build: String, item: ItemRef, unit: String, route: String, status: String, source: BuildSource?
    ) throws -> Reply {
        guard let flags = item.flags() else { throw HarnessError.message("That line cannot be set from here.") }
        return try command(
            ["build", "status", build, status] + flags + ["--unit", unit, "--route", route] + (source?.arguments ?? [])
        )
    }

    func finishBuild(_ id: String) throws -> Reply {
        try command(["build", "finish", id])
    }

    func asBuilt(_ id: String) throws -> Reply {
        try command(["build", "as-built", id])
    }

    func requirementMatrix(_ revision: String) throws -> Reply {
        try command(["requirement", "matrix", revision])
    }

    /// Runs the hub's own checks. Exit code 3 means they ran and not all passed.
    func runProductChecks(_ revision: String) throws -> Reply {
        try command(["requirement", "check", revision], allowFailedCheck: true)
    }

    func confirmProductRequirement(_ requirement: String) throws -> Reply {
        try command(["requirement", "confirm", requirement])
    }

    /// Confirms an assumption, or records the different answer.
    func answerAssumption(_ assumption: String, answer: String?) throws -> Reply {
        try command(["assume", "answer", assumption] + (answer.map { ["--answer", $0] } ?? ["--confirm"]))
    }
}
