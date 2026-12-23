import CryptoKit
import Darwin
import Dispatch
import Foundation

enum STLUnit: String, CaseIterable, Identifiable, Sendable {
    case um, mm, cm, m, `in`, ft

    var id: Self { self }
    var label: String { self == .um ? "µm" : rawValue }
}

enum DesignLogWatch {
    static func inode(at log: URL) -> UInt64? {
        let attributes = try? FileManager.default.attributesOfItem(atPath: log.path)
        return (attributes?[.systemFileNumber] as? NSNumber)?.uint64Value
    }

    static func start(at log: URL, onChange: @escaping @Sendable () -> Void) -> [DispatchSourceFileSystemObject] {
        let tenant = log.deletingLastPathComponent()
        var sources = [log, tenant].compactMap { watch($0, onChange: onChange) }
        var ancestor = tenant.deletingLastPathComponent()
        while true {
            if let source = watch(ancestor, onChange: onChange) {
                sources.append(source)
                break
            }
            let parent = ancestor.deletingLastPathComponent()
            guard parent.path != ancestor.path else { break }
            ancestor = parent
        }
        return sources
    }

    private static func watch(_ url: URL, onChange: @escaping @Sendable () -> Void) -> DispatchSourceFileSystemObject? {
        let fd = Darwin.open(url.path, O_EVTONLY | O_CLOEXEC)
        guard fd >= 0 else { return nil }
        let source = DispatchSource.makeFileSystemObjectSource(
            fileDescriptor: fd, eventMask: [.write, .extend, .delete, .rename, .revoke], queue: .global(qos: .utility)
        )
        source.setEventHandler(handler: onChange)
        source.setCancelHandler { _ = Darwin.close(fd) }
        source.resume()
        return source
    }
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
    /// The hub's refusal: its summary, what it says to do next, and each finding it gave, such as
    /// every failed condition of a refused export.
    case refused(summary: String, hint: String?, findings: [String])
    case cancelled

    var errorDescription: String? {
        switch self {
        case .message(let text): text
        case .refused(let summary, _, _): summary
        case .cancelled: "Inspection cancelled."
        }
    }

    /// What the harness says to do next, when it said anything.
    var recoveryHint: String? {
        if case .refused(_, let hint, _) = self { return hint }
        return nil
    }

    /// The findings of a refusal, in the hub's words; none for any other error.
    var refusalFindings: [String] {
        if case .refused(_, _, let findings) = self { return findings }
        return []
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

enum DesignDownload {
    static func save(_ source: URL, to destination: URL) throws {
        let files = FileManager.default
        guard files.fileExists(atPath: destination.path) else {
            try files.moveItem(at: source, to: destination)
            return
        }
        let staging = try files.url(for: .itemReplacementDirectory, in: .userDomainMask,
                                    appropriateFor: destination, create: true)
        defer { try? files.removeItem(at: staging) }
        let replacement = staging.appendingPathComponent(destination.lastPathComponent)
        try files.copyItem(at: source, to: replacement)
        _ = try files.replaceItemAt(destination, withItemAt: replacement)
    }
}

enum DesignModelImport {
    private static let maxSourceBytes = 4 * 1024 * 1024

    static func step(_ file: URL, worker: URL) throws -> String {
        guard ["step", "stp"].contains(file.pathExtension.lowercased()) else {
            throw HarnessError.message("Choose a STEP (.step or .stp) file.")
        }
        return try convert(file, worker: worker)
    }

    static func step(_ data: Data, worker: URL) throws -> String {
        let directory = try scratch()
        defer { try? FileManager.default.removeItem(at: directory) }
        let file = directory.appendingPathComponent("Model.step")
        try data.write(to: file)
        return try convert(file, worker: worker)
    }

    private static func convert(_ file: URL, worker: URL) throws -> String {
        let directory = try scratch()
        defer { try? FileManager.default.removeItem(at: directory) }
        let output = directory.appendingPathComponent("Imported.json")
        let params = try JSONEncoder().encode(JSON.object(["path": .string(file.path), "reuse_import": .bool(false)]))
        let result = try Lsh.run(worker.appendingPathComponent("solidcraft-cli"),
                                 ["exec", "--save", output.path, "doc.open", String(decoding: params, as: UTF8.self)],
                                 in: directory, timeoutSeconds: 130)
        guard result.exited, result.status == 0,
              let reply = try? JSON.parse(result.stdout), reply["errors"]?.int == 0,
              reply["bodies"]?.array?.isEmpty == false else {
            throw HarnessError.refused(summary: "Could not import \(file.lastPathComponent) as a STEP design.",
                                       hint: result.stderr.isEmpty ? nil : result.stderr, findings: [])
        }
        let text = try String(contentsOf: output, encoding: .utf8)
        guard text.utf8.count <= maxSourceBytes else {
            throw HarnessError.refused(summary: "The imported design exceeds the harness’s 4 MiB source limit.",
                                       hint: "Choose a smaller STEP model or simplify it before importing.", findings: [])
        }
        return text
    }

    private static func scratch() throws -> URL {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("lsh-design-import-\(UUID())")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                                attributes: [.posixPermissions: 0o700])
        return directory
    }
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

/// One option on an `lsh` command line. A value always travels as
/// `--name=value`, so text that starts with "-" is never read as a flag.
struct LshOption: Sendable, Equatable {
    let name: String
    let value: String?

    static func flag(_ name: String) -> LshOption { LshOption(name: name, value: nil) }
    static func value(_ name: String, _ value: String) -> LshOption { LshOption(name: name, value: value) }

    var argument: String { value.map { "--\(name)=\($0)" } ?? "--\(name)" }
}

enum Lsh {
    /// The one place an `lsh` argument list is built: identity, the
    /// subcommand words, every option as `--name=value`, then `--` and the
    /// positional values, so a name or file that starts with "-" stays a value.
    static func arguments(
        identity: [LshOption] = [], _ words: [String], options: [LshOption] = [], positionals: [String] = []
    ) -> [String] {
        identity.map(\.argument) + words + options.map(\.argument) + (positionals.isEmpty ? [] : ["--"] + positionals)
    }

    /// What a process printed on its error stream, cut to a readable length.
    static func errorText(_ data: Data, limit: Int = 600) -> String {
        let text = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard text.count > limit else { return text }
        return String(text.prefix(limit)) + "…"
    }

    /// The message shown when `lsh` printed no report, with what it said on stderr.
    static func stoppedMessage(_ stderr: String) -> String {
        let base = "The harness stopped before it could return a report."
        return stderr.isEmpty ? base : "\(base) It said: \(stderr)"
    }

    struct Output: Sendable {
        let stdout: Data
        let stderr: String
        let exited: Bool
        let status: Int32
    }

    /// Runs a program with an empty environment. Standard error goes to its own
    /// file so it cannot fill a pipe while standard output is read. A timeout
    /// stops the program and throws; a cancelled token stops it and throws
    /// `HarnessError.cancelled`.
    static func run(
        _ executable: URL, _ arguments: [String], in directory: URL? = nil,
        timeoutSeconds: Double? = nil, cancelToken: ProcessCancelToken? = nil, input: Data? = nil
    ) throws -> Output {
        let process = Process()
        let output = Pipe()
        let errorFile = FileManager.default.temporaryDirectory
            .appendingPathComponent("lsh-stderr-\(UUID().uuidString).txt")
        guard FileManager.default.createFile(atPath: errorFile.path, contents: nil) else {
            throw HarnessError.message("Could not prepare a file for the harness's messages.")
        }
        // Registered before the handle is opened, so the file goes even when opening it fails.
        defer { try? FileManager.default.removeItem(at: errorFile) }
        guard let errors = try? FileHandle(forWritingTo: errorFile) else {
            throw HarnessError.message("Could not prepare a file for the harness's messages.")
        }
        defer { try? errors.close() }
        process.executableURL = executable
        if let directory { process.currentDirectoryURL = directory }
        process.environment = [:]
        process.arguments = arguments
        process.standardOutput = output
        process.standardError = errors
        var inputFile: URL?
        defer { if let inputFile { try? FileManager.default.removeItem(at: inputFile) } }
        if let input {
            let file = FileManager.default.temporaryDirectory.appendingPathComponent("lsh-stdin-\(UUID()).jsonl")
            guard FileManager.default.createFile(atPath: file.path, contents: input, attributes: [.posixPermissions: 0o600]) else {
                throw HarnessError.message("Could not prepare the MCP request.")
            }
            inputFile = file
            process.standardInput = try FileHandle(forReadingFrom: file)
        }

        if let cancelToken, !cancelToken.attach(process) {
            throw HarnessError.cancelled
        }
        defer { cancelToken?.detach(process) }

        try process.run()
        if cancelToken?.isCancelled == true, process.isRunning { process.terminate() }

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

        let data = output.fileHandleForReading.readDataToEndOfFile()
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
        let stderr = errorText((try? Data(contentsOf: errorFile)) ?? Data())
        return Output(stdout: data, stderr: stderr, exited: process.terminationReason == .exit, status: process.terminationStatus)
    }

    /// The version line `lsh --version` prints, or "" when it cannot run.
    static func version(_ executable: URL?) -> String {
        guard let executable, let output = try? run(executable, ["--version"]) else { return "" }
        return String(decoding: output.stdout, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// The optional second design engine: a Python of the person's own that has build123d installed. The app
/// bundles only the worker script that runs it.
struct Build123dEngine: Sendable, Equatable {
    /// The name agents pass as `engine`.
    static let name = "build123d"

    let python: URL

    /// Nil when the setting is blank.
    init?(path: String) throws {
        let path = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !path.isEmpty else { return nil }
        guard path.hasPrefix("/"), FileManager.default.isExecutableFile(atPath: path) else {
            throw HarnessError.message("The build123d Python in Settings → Design Agent is not a program at a full path: \(path)")
        }
        // Not resolved: a virtual environment is found through the link in its bin folder.
        python = URL(fileURLWithPath: path)
    }

    func declaration(worker: URL) throws -> Data {
        let probe = "import importlib.metadata as m, sys; print(m.version('build123d')); print(sys.base_prefix)"
        let found = try Lsh.run(python, ["-I", "-c", probe], timeoutSeconds: 30)
        let lines = String(decoding: found.stdout, as: UTF8.self).split(separator: "\n").map(String.init)
        guard found.exited, found.status == 0, lines.count == 2 else {
            throw HarnessError.message("\(python.path) does not have build123d installed. Install it there, or clear the setting in Settings → Design Agent.")
        }
        var declaration: [String: Any] = [
            "name": Self.name, "version": lines[0], "sandbox": "macos", "timeout_seconds": 120,
            "command": [python.path, worker.appendingPathComponent("build123d_worker.py").path]
        ]
        // The sandbox opens an install that holds settings folders, as python.org's and conda's do, only when it
        // is listed. A shared tool folder is never listed, so the sandbox refuses it.
        let install = URL(fileURLWithPath: lines[1])
        if !["/usr/local", "/opt/homebrew"].contains(install.path),
           ["etc", "var"].contains(where: { FileManager.default.fileExists(atPath: install.appendingPathComponent($0).path) }) {
            declaration["read"] = [install.path]
        }
        return try JSONSerialization.data(withJSONObject: declaration, options: [.withoutEscapingSlashes])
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

    /// Where the hub keeps a stored file: `<root>/<tenant>/artifacts/<first two characters>/<digest>`.
    nonisolated static func artifactURL(root: URL, tenant: String, digest: String) -> URL {
        root.appendingPathComponent(tenant).appendingPathComponent("artifacts")
            .appendingPathComponent(String(digest.prefix(2))).appendingPathComponent(digest)
    }

    func with(tenant: String, actor: String? = nil) -> HarnessClient {
        HarnessClient(
            executable: executable, root: root, tenant: tenant, actor: actor ?? self.actor, shop: shop,
            timeoutSeconds: timeoutSeconds, cancelToken: cancelToken
        )
    }

    // MARK: Design agent (local MCP stdio)

    private var claudeServerName: String {
        let workspace = Data([root.standardizedFileURL.path, tenant, shop ?? ""].joined(separator: "\0").utf8)
        let suffix = Format.hexString(SHA256.hash(data: workspace).prefix(10))
        return "lsh-design-\(suffix)"
    }

    private var designAgentDirectory: URL {
        root.appendingPathComponent("Design Agent").appendingPathComponent(claudeServerName)
    }

    private var designActiveURL: URL { designAgentDirectory.appendingPathComponent("active.json") }

    static var claudeConfigURL: URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/Claude/claude_desktop_config.json")
    }

    func publishDesignTargets(_ targets: [DesignAgentTarget]) throws {
        // A workspace without a Claude connection does not need a target file.
        guard FileManager.default.fileExists(atPath: designAgentDirectory.path) else { return }
        try JSONEncoder().encode(targets).write(to: designActiveURL, options: .atomic)
    }

    func configureClaudeDesktop(worker: URL, build123d: Build123dEngine? = nil,
                                config: URL = HarnessClient.claudeConfigURL) throws {
        let files = FileManager.default
        guard files.fileExists(atPath: config.deletingLastPathComponent().path) else {
            throw HarnessError.message("Open Claude Desktop once, then try connecting again.")
        }
        var settings: [String: Any] = [:]
        do {
            let data = try Data(contentsOf: config)
            guard let existing = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw HarnessError.message("Claude Desktop settings must be a JSON object. The file was not changed.")
            }
            settings = existing
        } catch let error as NSError where error.domain == NSCocoaErrorDomain && error.code == NSFileReadNoSuchFileError {
        }
        var servers: [String: Any] = [:]
        if let existing = settings["mcpServers"] {
            guard let dictionary = existing as? [String: Any] else {
                throw HarnessError.message("Claude Desktop's mcpServers setting must be a JSON object. The file was not changed.")
            }
            servers = dictionary
        }
        // Claude keeps this registration, so an engine that cannot run is refused here, not in Claude, and
        // before the declaration a working connection already uses is replaced.
        let script = try build123d?.declaration(worker: worker)
        if let script { try checkBuild123d(script) }
        let engines = try writeDesignAgentWorkers(worker, build123d: script, at: build123dDeclarationURL)
        let agent = with(tenant: tenant, actor: "design-agent")
        let args = Lsh.arguments(identity: agent.identity, ["serve-mcp"], options:
            [.flag("staff")] + engines + [.value("design-active", designActiveURL.path)])
        servers[claudeServerName] = ["command": executable.path, "args": args]
        settings["mcpServers"] = servers
        try JSONSerialization.data(withJSONObject: settings, options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
            .write(to: config, options: .atomic)
    }

    private var solidCraftDeclarationURL: URL { designAgentDirectory.appendingPathComponent("worker.json") }
    private var build123dDeclarationURL: URL { designAgentDirectory.appendingPathComponent("build123d.json") }

    /// Declares the agent's design engines and gives the options that load them. SolidCraft comes first: it is
    /// the default.
    private func writeDesignAgentWorkers(_ worker: URL, build123d: Data?, at url: URL) throws -> [LshOption] {
        try FileManager.default.createDirectory(at: designAgentDirectory, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        let lookup = try Lsh.run(URL(fileURLWithPath: "/usr/bin/xcrun"), ["--find", "python3"], timeoutSeconds: 10)
        let python = String(decoding: lookup.stdout, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard lookup.exited, lookup.status == 0, python.hasPrefix("/"),
              FileManager.default.isExecutableFile(atPath: python) else {
            throw HarnessError.message("Could not find Python 3 for the sandboxed Design worker. Install Apple's command line tools.")
        }
        try designWorkerDeclaration(worker, python: python, sandbox: "macos")
            .write(to: solidCraftDeclarationURL, options: .atomic)
        try build123d?.write(to: url, options: .atomic)
        return designEngineOptions(build123d: build123d == nil ? nil : url)
    }

    private func designEngineOptions(build123d: URL?) -> [LshOption] {
        [.value("design-worker", solidCraftDeclarationURL.path)]
            + (build123d.map { [.value("design-worker", $0.path)] } ?? [])
    }

    /// Rebuilds a small box through the declared sandbox, in a workspace that is then removed.
    private func checkBuild123d(_ declaration: Data) throws {
        let workspace = FileManager.default.temporaryDirectory.appendingPathComponent("lsh-build123d-\(UUID())")
        defer { try? FileManager.default.removeItem(at: workspace) }
        let probe = HarnessClient(executable: executable, root: workspace, tenant: "check", actor: "check",
                                  shop: nil, timeoutSeconds: 180)
        do {
            _ = try probe.submitSource("from build123d import Box\nOUTPUTS = {\"check\": Box(1, 1, 1)}\n", entry: "main.py",
                                       outputs: ["check": "check"], declaration: declaration)
        } catch {
            throw HarnessError.message("build123d did not run in the design sandbox, so Claude was not connected. \(error.localizedDescription) Check its Python in Settings → Design Agent, or clear it to connect with SolidCraft only.")
        }
    }

    /// Whether this workspace's Claude connection loads build123d. Refuses when there is no connection.
    private func claudeHasBuild123d() throws -> Bool {
        let data = try? Data(contentsOf: Self.claudeConfigURL)
        let config = data.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        guard let server = (config?["mcpServers"] as? [String: Any])?[claudeServerName] as? [String: Any] else {
            throw HarnessError.message("Connect this workspace to Claude Desktop before copying a Claude prompt.")
        }
        return (server["args"] as? [String])?.contains("--design-worker=\(build123dDeclarationURL.path)") == true
    }

    func prepareDesignAgent(_ request: DesignAgentPrompt, worker: URL, build123d: Build123dEngine? = nil,
                            claude: Bool = false) throws -> DesignAgentSetup {
        let pin: [String: JSON] = ["part": .string(request.part), "revision": .string(request.revision)]
        let context = try designMCP("design.context", pin).metadata
        // Claude keeps the engines of its last connection, whatever Settings says now.
        let hasBuild123d = try claude ? claudeHasBuild123d() : build123d != nil
        let isScript = context["design_source"]?["engine"]?.string == Build123dEngine.name
        guard context["is_current"]?.bool == true else {
            throw HarnessError.refused(summary: "This saved revision is no longer current.",
                                       hint: "Open the current harness revision before asking an agent.",
                                       findings: [])
        }
        if isScript {
            guard hasBuild123d else {
                throw HarnessError.refused(summary: "This revision is a build123d script.",
                                           hint: claude
                                               ? "Set the Python that has build123d in Settings → Design Agent, then choose Connect Claude Desktop again."
                                               : "Set the Python that has build123d in Settings → Design Agent before asking an agent to edit it.",
                                           findings: [])
            }
        } else if context["design_json"]?.object == nil {
            throw HarnessError.refused(summary: "This revision has no editable SolidCraft design in the harness.",
                                       hint: "Open and save an editable SolidCraft design before asking an agent.",
                                       findings: [])
        }
        if let parameters = context["design_source"]?["parameters"]?.object, !parameters.isEmpty {
            throw HarnessError.refused(summary: "This revision has saved parameter overrides.",
                                       hint: context["design_json"]?.object == nil
                                           ? "Submit the script with those values written into it before asking an agent."
                                           : "Open it and save the editable SolidCraft design before asking an agent.",
                                       findings: [])
        }
        let engines: [LshOption]
        if claude {
            engines = designEngineOptions(build123d: hasBuild123d ? build123dDeclarationURL : nil)
        } else {
            // A build123d that has gone stops only the parts that need it.
            var script: Data?
            do { script = try build123d?.declaration(worker: worker) }
            catch { if isScript { throw error } }
            // Its own file: the one beside it belongs to the checked Claude connection.
            engines = try writeDesignAgentWorkers(worker, build123d: script,
                                                  at: designAgentDirectory.appendingPathComponent("runner-build123d.json"))
        }
        var args = pin
        args["goal"] = .string(request.goal)
        var targetText = "No geometry target was recorded."
        if let target = request.target {
            let data = try JSONEncoder().encode(target)
            args["target"] = try JSON.parse(data)
            targetText = "Saved geometry hint: \(String(decoding: data, as: UTF8.self))"
        }
        let guidance = try designMCPRequest("prompts/get", ["name": .string("design.autonomous")])
        guard let instructions = guidance["messages"]?.array?.first?["content"]?["text"]?.string else { throw incomplete }
        let reply = try designMCP("design.request", args)
        guard let id = reply.metadata["request_id"]?.string else { throw incomplete }
        let agent = with(tenant: tenant, actor: "design-agent")
        let serverArgs = Lsh.arguments(identity: agent.identity, ["serve-mcp"], options: [.flag("staff")] + engines + [
            .value("design-part", request.part), .value("design-revision", request.revision),
            .value("design-request", id)
        ])
        let config = try JSONSerialization.data(withJSONObject: [
            "mcpServers": ["lsh-design": ["command": executable.path, "args": serverArgs]]
        ], options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes])
        let prompt = """
        Work on the existing Design request \(id) for part \(request.part), saved revision \(request.revision).
        Use only the \(claude ? claudeServerName : "lsh-design") MCP server. This request is pinned; do not file a second request or change the pinned base.
        \(targetText)

        \(instructions)

        User's design goal:
        \(request.goal)
        """
        return DesignAgentSetup(prompt: prompt, configuration: config, requestID: id)
    }

    func runDesignAgent(_ runner: DesignAgentRunner, setup: DesignAgentSetup, cancelToken: ProcessCancelToken) throws -> Int32 {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("lsh-agent-\(UUID())")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let promptFile = directory.appendingPathComponent("prompt.txt")
        let configFile = directory.appendingPathComponent("mcp.json")
        try Data(setup.prompt.utf8).write(to: promptFile)
        try setup.configuration.write(to: configFile)

        let process = Process()
        process.executableURL = runner.executable
        process.currentDirectoryURL = directory
        process.arguments = runner.arguments(prompt: setup.prompt, promptFile: promptFile, mcpConfig: configFile)
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        guard cancelToken.attach(process) else { throw HarnessError.cancelled }
        defer { cancelToken.detach(process) }
        do { try process.run() }
        catch { throw HarnessError.message("Could not start the agent. Check its executable and permissions in Settings → Design Agent.") }
        if cancelToken.isCancelled, process.isRunning { process.terminate() }
        process.waitUntilExit()
        if cancelToken.isCancelled { throw HarnessError.cancelled }
        return process.terminationStatus
    }

    func designAgentProposal(part: String, requestID: String, afterSeq: Int) throws -> String? {
        var cursor = afterSeq
        while true {
            let reply = try command(["design", "changes"], [.value("part", part), .value("after-seq", String(cursor))])
            guard let page = DesignChangePage(metadata: reply.metadata, afterSeq: cursor),
                  let changes = reply.metadata["changes"]?.array else { throw incomplete }
            if let proposal = changes.compactMap({ change -> String? in
                guard change["kind"]?.string == "proposal", let event = change["event"],
                      event["content"]?["request_id"]?.string == requestID else { return nil }
                return event["proposal"]?.string
            }).first { return proposal }
            if !page.hasMore { return nil }
            cursor = page.nextSeq
        }
    }

    private func designMCP(_ name: String, _ args: [String: JSON]) throws -> Reply {
        let result = try designMCPRequest("tools/call", ["name": .string(name), "arguments": .object(args)])
        guard let structured = result["structuredContent"] else { throw incomplete }
        let reply = try Reply(json: structured, exitCode: 0)
        guard reply.ok else {
            throw HarnessError.refused(summary: reply.summary, hint: reply.recoveryHint, findings: reply.findings)
        }
        return reply
    }

    private func designMCPRequest(_ method: String, _ params: [String: JSON]) throws -> JSON {
        let calls: [JSON] = [
            .object(["jsonrpc": .string("2.0"), "id": .number(1), "method": .string("initialize"),
                     "params": .object(["protocolVersion": .string("2025-06-18"), "capabilities": .object([:]),
                                        "clientInfo": .object(["name": .string("Lightspeed Harness"), "version": .string("1")])])]),
            .object(["jsonrpc": .string("2.0"), "method": .string("notifications/initialized")]),
            .object(["jsonrpc": .string("2.0"), "id": .number(2), "method": .string(method), "params": .object(params)])
        ]
        var input = Data()
        for call in calls {
            input.append(try JSONEncoder().encode(call))
            input.append(10)
        }
        let promptClient = with(tenant: tenant, actor: "design-prompt")
        let server = Lsh.arguments(identity: promptClient.identity, ["serve-mcp"], options: [.flag("staff")])
        let output = try Lsh.run(executable, server,
                                 in: root, timeoutSeconds: 30, input: input)
        guard output.exited, output.status == 0 else {
            throw HarnessError.message("Could not start the local Design MCP server. \(output.stderr)")
        }
        let responses = try output.stdout.split(separator: 10).map { try JSON.parse(Data($0)) }
        guard responses.first(where: { $0["id"]?.int == 1 })?["result"]?["protocolVersion"]?.string == "2025-06-18",
              let response = responses.first(where: { $0["id"]?.int == 2 }) else { throw incomplete }
        if let error = response["error"]?["message"]?.string { throw HarnessError.message(error) }
        guard let result = response["result"] else { throw incomplete }
        return result
    }

    // MARK: Parts, files and revisions

    func createPart(_ part: String, name: String) throws {
        _ = try command(["create-part"], positionals: [part, name])
    }

    func designSource(_ source: DesignSourceRecord, worker: URL) throws -> String {
        guard let text = try editableDesignSource(source, worker: worker) else {
            throw HarnessError.message("This revision does not have an editable design saved as JSON.")
        }
        return text
    }

    /// Opens a saved design or proposal. One made by a script, such as build123d, opens as its rebuilt STEP.
    func openDesign(_ input: DesignRevision.Input, worker: URL) throws -> (text: String, source: DesignSourceRecord?) {
        switch input {
        case .design(let source, let geometry):
            guard let geometry else { return (try designSource(source, worker: worker), source) }
            if let text = try editableDesignSource(source, worker: worker) { return (text, source) }
            return (try designModel(geometry, worker: worker), nil)
        case .step(let geometry):
            return (try designModel(geometry, worker: worker), nil)
        }
    }

    private func editableDesignSource(_ source: DesignSourceRecord, worker: URL) throws -> String? {
        let tree = try JSON.parse(artifactBytes(source.tree))
        guard let entry = tree["entry"]?.string, let digest = tree["files"]?[entry]?.string else {
            throw incomplete
        }
        let data = try artifactBytes(digest)
        guard let format = (try? JSON.parse(data))?["format"]?.string, format.hasPrefix("solidcraft/"),
              let text = String(data: data, encoding: .utf8) else {
            return nil
        }
        guard !source.parameters.isEmpty else { return text }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("lsh-design-\(UUID())")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                                attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        try data.write(to: directory.appendingPathComponent("design.json"))
        try JSONEncoder().encode(source.parameters).write(to: directory.appendingPathComponent("parameters.json"))
        let result = try Lsh.run(URL(fileURLWithPath: "/usr/bin/python3"),
                                 [worker.appendingPathComponent("solidcraft_worker.py").path,
                                  worker.appendingPathComponent("solidcraft-cli").path, directory.path, "--materialize"],
                                 in: directory, timeoutSeconds: 130)
        guard result.status == 0 else { throw HarnessError.message(result.stderr) }
        return try String(contentsOf: directory.appendingPathComponent("editable.json"), encoding: .utf8)
    }

    var designLogURL: URL { root.appendingPathComponent(tenant).appendingPathComponent("events.jsonl") }

    func designChanges(afterSeq: Int, part: String? = nil) throws -> DesignChangePage {
        var options: [LshOption] = [.value("after-seq", String(afterSeq))]
        if let part { options.append(.value("part", part)) }
        let reply = try command(["design", "changes"], options)
        guard let page = DesignChangePage(metadata: reply.metadata, afterSeq: afterSeq) else { throw incomplete }
        return page
    }

    func designAutoApplyStart() throws -> DesignAutoApply {
        guard let seq = try state()["seq"]?.int, seq >= 0 else { throw incomplete }
        return DesignAutoApply(afterSeq: seq)
    }

    func drainDesignChanges(afterSeq: Int) throws -> (nextSeq: Int, hasChanges: Bool) {
        var cursor = afterSeq
        var changed = false
        while true {
            let page = try designChanges(afterSeq: cursor)
            cursor = page.nextSeq
            changed = changed || page.hasChanges
            if !page.hasMore { return (cursor, changed) }
        }
    }

    func adoptDesignProposal(_ id: String) throws -> Reply {
        try command(["design", "adopt"], positionals: [id])
    }

    func designProposalVerification(_ proposal: DesignProposal) throws -> DesignProposalVerification? {
        try DesignProposalVerification(JSON.parse(artifactBytes(proposal.verification)), output: proposal.output)
    }

    func declineDesignProposal(_ id: String, reason: String?) throws -> Reply {
        let options: [LshOption] = reason.map { [.value("reason", $0)] } ?? []
        return try command(["design", "decline"], options, positionals: [id])
    }

    func createDesignRequest(part: String, revision: String, goal: String, target: DesignTarget?) throws -> Reply {
        var options: [LshOption] = [.value("revision", revision), .value("goal", goal)]
        if let target {
            options.append(.value("target", String(decoding: try JSONEncoder().encode(target), as: UTF8.self)))
        }
        return try command(["design", "request"], options, positionals: [part])
    }

    func resolveDesignRequest(_ id: String, status: String, note: String? = nil, proposal: String? = nil) throws -> Reply {
        var options: [LshOption] = [.value("status", status)]
        if let note { options.append(.value("note", note)) }
        if let proposal { options.append(.value("proposal", proposal)) }
        return try command(["design", "resolve-request"], options, positionals: [id])
    }

    func designModel(_ digest: String, worker: URL) throws -> String {
        try DesignModelImport.step(artifactBytes(digest), worker: worker)
    }

    private func artifactBytes(_ digest: String) throws -> Data {
        let (json, status, _) = try execute(Lsh.arguments(["get-artifact"], positionals: [digest]))
        guard status == 0 else { throw refusal(from: json, status: status) }
        guard let text = json["bytes_base64"]?.string, let bytes = Data(base64Encoded: text) else {
            throw incomplete
        }
        return bytes
    }

    func submitDesign(_ text: String, outputs: [String: String], baseRevisions: [String: String],
                      materials: [String: String],
                      parameters: [String: JSON] = [:], worker: URL) throws -> Reply {
        try submitSource(text, entry: "design.json", outputs: outputs, baseRevisions: baseRevisions,
                         materials: materials, parameters: parameters, declaration: designWorkerDeclaration(worker))
    }

    /// Submits one source file, rebuilt by the declared engine.
    private func submitSource(_ text: String, entry: String, outputs: [String: String],
                              baseRevisions: [String: String] = [:], materials: [String: String] = [:],
                              parameters: [String: JSON] = [:], declaration: Data) throws -> Reply {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("lsh-design-\(UUID())")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                                attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let source = directory.appendingPathComponent("source")
        try FileManager.default.createDirectory(at: source, withIntermediateDirectories: false)
        try Data(text.utf8).write(to: source.appendingPathComponent(entry))
        let spec = directory.appendingPathComponent("submission.json")
        try JSONEncoder().encode([
            "entry": JSON.string(entry), "outputs": .object(outputs.mapValues(JSON.string)),
            "base_revisions": .object(outputs.mapValues { _ in JSON.null }
                .merging(baseRevisions.mapValues(JSON.string)) { _, base in base }),
            "materials": .object(materials.mapValues(JSON.string)), "parameters": .object(parameters)
        ]).write(to: spec)
        let engine = directory.appendingPathComponent("worker.json")
        try declaration.write(to: engine)
        return try command(["design", "submit"], [.value("source", source.path),
                                                  .value("design-worker", engine.path)],
                           positionals: [spec.path])
    }

    private func designWorkerDeclaration(_ worker: URL, python: String = "/usr/bin/python3",
                                         sandbox: String = "none") throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "name": "solidcraft", "version": "0.68.0", "sandbox": sandbox, "timeout_seconds": 280,
            "command": [python, worker.appendingPathComponent("solidcraft_worker.py").path,
                        worker.appendingPathComponent("solidcraft-cli").path]
        ])
    }

    func addArtifact(_ file: URL, mediaType: String) throws -> String {
        let reply = try command(["add-artifact"], [.value("media-type", mediaType)], positionals: [file.path])
        guard let digest = reply.artifacts.first else { throw incomplete }
        return digest
    }

    func createRevision(
        part: String, artifacts: [String: String], parent: String? = nil,
        material: String? = nil, quantity: Int? = nil, units: [String: String] = [:]
    ) throws -> String {
        var options: [LshOption] = []
        for (role, digest) in artifacts.sorted(by: { $0.key < $1.key }) {
            options.append(.value("artifact", "\(role)=\(digest)"))
        }
        for (role, unit) in units.sorted(by: { $0.key < $1.key }) {
            options.append(.value("unit", "\(role)=\(unit)"))
        }
        if let parent { options.append(.value("parent", parent)) }
        if let material, !material.isEmpty { options.append(.value("material", material)) }
        if let quantity { options.append(.value("quantity", String(quantity))) }
        let reply = try command(["create-revision"], options, positionals: [part])
        guard let revision = reply.metadata["revision"]?.string else { throw incomplete }
        return revision
    }

    // MARK: Checks

    func inspect(_ revision: String, crossCheck: String? = nil) throws -> Reply {
        try command(["inspect-geometry"], crossCheck.map { [.value("cross-check", $0)] } ?? [],
                    positionals: [revision], allowFailedCheck: true)
    }

    func render(_ revision: String) throws -> String {
        let reply = try command(["render-geometry"], positionals: [revision])
        guard let render = reply.metadata["render"]?.string ?? reply.artifacts.first else { throw incomplete }
        return render
    }

    func checkRequirements(_ revision: String) throws -> Reply {
        try command(["check-requirements"], positionals: [revision], allowFailedCheck: true)
    }

    func checkDFM(_ revision: String) throws -> Reply {
        try command(["check-dfm"], positionals: [revision], allowFailedCheck: true)
    }

    func proposeOptions(_ revision: String) throws -> Reply {
        try command(["propose-options"], positionals: [revision])
    }

    func requestQuote(_ revision: String, quantity: Int?) throws -> Reply {
        try command(["request-quote"], quantity.map { [.value("quantity", String($0))] } ?? [], positionals: [revision])
    }

    func getQuote(_ quote: String) throws -> Reply {
        try command(["get-quote"], positionals: [quote])
    }

    // MARK: Requirements and questions

    func addDimension(
        part: String, nominal: String, upper: String, lower: String,
        measure: String?, feature: String?, said: String
    ) throws -> String {
        var options: [LshOption] = [.value("said", said)]
        if let measure { options.append(.value("measure", measure)) }
        if let feature { options.append(.value("feature", feature)) }
        let reply = try command(["add-dimension"], options, positionals: [part, nominal, upper, lower])
        guard let requirement = reply.metadata["requirement"]?.string else { throw incomplete }
        return requirement
    }

    func confirmRequirement(_ requirement: String, feature: String?) throws -> Reply {
        try command(["confirm-requirement"], feature.map { [.value("feature", $0)] } ?? [], positionals: [requirement])
    }

    func answerQuestion(_ question: String, answer: String) throws -> Reply {
        try command(["answer-question"], positionals: [question, answer])
    }

    func readIntake(part: String, artifact: String) throws -> Reply {
        try command(["read-intake"], positionals: [part, artifact])
    }

    // MARK: Shop declarations (run as the shop tenant)

    func declareMachineProfile(_ file: URL) throws -> Reply {
        try command(["declare-machine-profile"], positionals: [file.path])
    }

    func declarePriceBook(_ file: URL) throws -> Reply {
        try command(["declare-price-book"], positionals: [file.path])
    }

    // MARK: Research

    func openExperiment(_ id: String, spec: URL) throws -> Reply {
        try command(["research", "open"], positionals: [id, spec.path])
    }

    // MARK: State

    /// The tenant's current state, rebuilt by the hub from its log.
    func state() throws -> JSON {
        let (json, status, _) = try execute(["state"])
        if status == 0, json["seq"] != nil { return json }
        throw refusal(from: json, status: status)
    }

    /// Rebuilds the state from the log and re-reads every stored file.
    func verify() throws -> VerifyResult {
        let (json, status, _) = try execute(["verify"])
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

    /// Runs one hub command. `words` are the subcommand path; every option
    /// goes as `--name=value` and every positional after `--`.
    func command(
        _ words: [String], _ options: [LshOption] = [], positionals: [String] = [], allowFailedCheck: Bool = false
    ) throws -> Reply {
        let (json, status, stderr) = try execute(Lsh.arguments(words, options: options, positionals: positionals))
        let reply: Reply
        do {
            reply = try Reply(json: json, exitCode: status)
        } catch {
            throw HarnessError.message(Lsh.stoppedMessage(stderr))
        }
        guard reply.ok else { throw HarnessError.refused(summary: reply.summary, hint: reply.recoveryHint, findings: reply.findings) }
        guard status == 0 || (allowFailedCheck && status == 3) else { throw incomplete }
        return reply
    }

    private func refusal(from json: JSON, status: Int32) -> HarnessError {
        if let reply = try? Reply(json: json, exitCode: status) {
            return .refused(summary: reply.summary, hint: reply.recoveryHint, findings: reply.findings)
        }
        return incomplete
    }

    private var identity: [LshOption] {
        var identity: [LshOption] = [.value("root", root.path), .value("tenant", tenant), .value("actor", actor)]
        if let shop { identity.append(.value("shop", shop)) }
        return identity
    }

    private func execute(_ arguments: [String]) throws -> (JSON, Int32, String) {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let output = try Lsh.run(
            executable, Lsh.arguments(identity: identity, []) + arguments, in: root,
            timeoutSeconds: timeoutSeconds, cancelToken: cancelToken
        )
        guard output.exited, let json = try? JSON.parse(output.stdout) else {
            throw HarnessError.message(Lsh.stoppedMessage(output.stderr))
        }
        return (json, output.status, output.stderr)
    }
}

struct VerifyResult: Sendable, Equatable {
    let ok: Bool
    let summary: String
    let eventCount: Int

    /// Whether this verification covers the log as it is now: it passed and no event was appended since.
    func isCurrent(seq: Int) -> Bool { ok && eventCount == seq }

    /// "verified" only while it covers every event; "verified at N" once more were appended.
    func status(seq: Int) -> String {
        guard ok else { return "verification failed" }
        return isCurrent(seq: seq) ? "verified" : "verified at \(eventCount)"
    }
}

// MARK: - Products

extension HarnessClient {
    func createProduct(_ id: String, name: String) throws -> Reply {
        try command(["product", "create"], positionals: [id, name])
    }

    /// Adds the rows of a bom.toml, CSV or Markdown parts list to a product.
    /// A product whose latest revision holds a gate level needs the reason for the change.
    func importPartsList(product: String, file: URL, reason: String? = nil) throws -> Reply {
        try command(["product", "import"], reason.map { [.value("reason", $0)] } ?? [], positionals: [product, file.path])
    }

    func updateProduct(_ id: String, reason: String? = nil) throws -> Reply {
        try command(["product", "update"], reason.map { [.value("reason", $0)] } ?? [], positionals: [id])
    }

    func productBOM(_ revision: String, flat: Bool) throws -> Reply {
        try command(["product", "bom"], flat ? [.flag("flat")] : [], positionals: [revision])
    }

    func productCost(_ revision: String, quantity: Int) throws -> Reply {
        try command(["product", "cost"], [.value("quantity", "\(quantity)")], positionals: [revision])
    }

    func exportProduct(_ revision: String, format: String, costQuantity: Int?, to file: URL) throws -> Reply {
        var options: [LshOption] = [.value("format", format), .value("out", file.path)]
        if let costQuantity { options.append(.value("cost-quantity", "\(costQuantity)")) }
        return try command(["product", "export"], options, positionals: [revision])
    }

    func declareSourcingPolicy(_ file: URL) throws -> Reply {
        try command(["offer", "policy"], positionals: [file.path])
    }

    func offers(for item: ItemRef) throws -> Reply {
        guard let options = item.options() else { throw HarnessError.message("A sub-assembly is priced from its own lines.") }
        return try command(["offer", "list"], options)
    }

    /// Records an offer, with the capture's media type as the app worked it out.
    func recordOffer(spec: URL, capture: URL, mediaType: String) throws -> Reply {
        try command(["offer", "record"], [.value("capture", capture.path), .value("media-type", mediaType)], positionals: [spec.path])
    }

    func approveOffer(_ offer: String) throws -> Reply {
        try command(["offer", "approve"], positionals: [offer])
    }

    func rejectOffer(_ offer: String, reason: String) throws -> Reply {
        try command(["offer", "reject"], [.value("reason", reason)], positionals: [offer])
    }

    func startBuild(_ id: String, revision: String, quantity: Int) throws -> Reply {
        try command(["build", "start"], [.value("quantity", "\(quantity)")], positionals: [id, revision])
    }

    func setBuildStatus(
        _ build: String, item: ItemRef, unit: String, route: String, status: String, source: BuildSource?
    ) throws -> Reply {
        guard let options = item.options() else { throw HarnessError.message("That line cannot be set from here.") }
        return try command(
            ["build", "status"],
            options + [.value("unit", unit), .value("route", route)] + (source?.options ?? []),
            positionals: [build, status]
        )
    }

    func finishBuild(_ id: String) throws -> Reply {
        try command(["build", "finish"], positionals: [id])
    }

    func asBuilt(_ id: String) throws -> Reply {
        try command(["build", "as-built"], positionals: [id])
    }

    func requirementMatrix(_ revision: String) throws -> Reply {
        try command(["requirement", "matrix"], positionals: [revision])
    }

    /// Runs the hub's own checks. Exit code 3 means they ran and not all passed.
    func runProductChecks(_ revision: String) throws -> Reply {
        try command(["requirement", "check"], positionals: [revision], allowFailedCheck: true)
    }

    func confirmProductRequirement(_ requirement: String) throws -> Reply {
        try command(["requirement", "confirm"], positionals: [requirement])
    }

    /// Confirms an assumption, or records the different answer.
    func answerAssumption(_ assumption: String, answer: String?) throws -> Reply {
        try command(["assume", "answer"], [answer.map { .value("answer", $0) } ?? .flag("confirm")], positionals: [assumption])
    }
}

// MARK: - Tools (run as the shop tenant, where machines are declared)

extension HarnessClient {
    /// Every assembly, machine station, definition and serial, with the hub's verdict on each.
    func toolingOverview() throws -> Reply {
        try command(["tooling", "overview"])
    }

    /// One assembly with its measurements, life, status history and cutting data.
    func toolingShow(_ assembly: String) throws -> Reply {
        try command(["tooling", "show"], positionals: [assembly])
    }

    func measureTool(_ assembly: String, _ draft: ToolMeasureDraft) throws -> Reply {
        guard let options = draft.options else { throw HarnessError.message("The measurement is not complete.") }
        return try command(["tooling", "measure"], options, positionals: [assembly])
    }

    /// Stores the evidence file in this tenant, then records the measurement naming its digest. Two hub
    /// commands: a refused measurement leaves the stored file behind, which changes nothing else.
    func measureTool(_ assembly: String, _ draft: ToolMeasureDraft, evidence file: URL) throws -> Reply {
        guard draft.options != nil else { throw HarnessError.message("The measurement is not complete.") }
        var draft = draft
        draft.evidence = try addArtifact(file, mediaType: ToolMeasureDraft.evidenceMediaType(file))
        return try measureTool(assembly, draft)
    }

    /// Defines a kind of cutter, from a specification file the app wrote.
    func defineCutter(_ cutter: String, spec: URL) throws -> Reply {
        try command(["tooling", "define-cutter"], positionals: [cutter, spec.path])
    }

    /// Defines a kind of holder, from a specification file the app wrote.
    func defineHolder(_ holder: String, spec: URL) throws -> Reply {
        try command(["tooling", "define-holder"], positionals: [holder, spec.path])
    }

    /// Declares a machine's tool capacity, from a specification file the app wrote. A new declaration
    /// replaces the one in force; the reply's findings name each limit left undeclared.
    func declareCapacity(machine: String, spec: URL) throws -> Reply {
        try command(["tooling", "declare-capacity"], positionals: [machine, spec.path])
    }

    /// Records cutting data for a cutter definition, from a specification file the app wrote.
    func recordCuttingData(cutter: String, spec: URL) throws -> Reply {
        try command(["tooling", "record-cutting-data"], positionals: [cutter, spec.path])
    }

    /// The R&D practices in force in this tenant, as the hub lists them: an object keyed by practice.
    /// It is a read with no reply envelope, so a refusal is told from it by the exit code.
    func researchPractices() throws -> JSON {
        let (json, status, _) = try execute(Lsh.arguments(["research", "practices"], options: [], positionals: []))
        if status == 0, json.object != nil { return json }
        throw refusal(from: json, status: status)
    }

    func loadTool(_ assembly: String, machine: String, station: Int) throws -> Reply {
        try command(["tooling", "load"], [.value("machine", machine), .value("station", "\(station)")], positionals: [assembly])
    }

    func unloadTool(_ assembly: String) throws -> Reply {
        try command(["tooling", "unload"], positionals: [assembly])
    }

    func dismantleTool(_ assembly: String, reason: String) throws -> Reply {
        try command(["tooling", "dismantle"], [.value("reason", reason)], positionals: [assembly])
    }

    func setToolStatus(serial: String, status: String, reason: String) throws -> Reply {
        try command(["tooling", "set-status"], [.value("status", status), .value("reason", reason)], positionals: [serial])
    }

    func recordToolUse(serial: String, _ draft: ToolAmountDraft) throws -> Reply {
        guard let options = draft.options(text: "note") else { throw HarnessError.message("Give minutes, a count or both.") }
        return try command(["tooling", "record-use"], options, positionals: [serial])
    }

    func setToolLife(serial: String, _ draft: ToolAmountDraft) throws -> Reply {
        guard let options = draft.options(text: "reason") else { throw HarnessError.message("Give minutes, a count or both, and a reason.") }
        return try command(["tooling", "set-life"], options, positionals: [serial])
    }

    /// Puts a physical cutter in a holder, from a specification file the app wrote.
    func assembleTool(_ assembly: String, spec: URL) throws -> Reply {
        try command(["tooling", "assemble"], positionals: [assembly, spec.path])
    }

    /// Whether every tool named is loaded on the machine and usable. Exit code 3 means it ran and did not pass.
    func checkJob(machine: String, tools: [JobToolPick]) throws -> Reply {
        try command(["tooling", "check-job"], [.value("machine", machine)] + tools.map(\.option), allowFailedCheck: true)
    }
}

// MARK: - Jobs (run as the workspace; the hub reads the shop for tools)

extension HarnessClient {
    /// The same identity with a cancel token of its own, for one long call. Stop on that token ends
    /// only the call made with this client; no other client is made from it.
    func withOwnCancelToken(_ token: ProcessCancelToken) -> HarnessClient {
        var copy = self
        copy.cancelToken = token
        return copy
    }

    /// Records a job file (a wrapped or bare job manifest) as a new version of its job.
    func jobImport(_ file: URL) throws -> Reply {
        try command(["job", "import"], positionals: [file.path])
    }

    /// Runs the CAM pipeline on a job version, the latest when none is named. Exit code 3 means the
    /// result was recorded and did not pass.
    func jobRun(_ job: String, version: String? = nil) throws -> Reply {
        try command(["job", "run"], version.map { [.value("version", $0)] } ?? [], positionals: [job], allowFailedCheck: true)
    }

    /// Runs the engine again on a result's stored manifest. Exit code 3 means a digest differed.
    func jobRecheck(_ result: String) throws -> Reply {
        try command(["job", "recheck"], positionals: [result], allowFailedCheck: true)
    }

    func jobList() throws -> Reply {
        try command(["job", "list"])
    }

    func jobShow(_ job: String, version: String? = nil) throws -> Reply {
        try command(["job", "show"], version.map { [.value("version", $0)] } ?? [], positionals: [job])
    }

    /// One result, worded by the hub. Exit code 3 means the result did not pass.
    func jobResult(_ result: String) throws -> Reply {
        try command(["job", "result"], positionals: [result], allowFailedCheck: true)
    }

    /// The setup sheet of one result, for the person at the machine, built by the hub. Before release
    /// it is built now and marked "Not released: do not run"; after release it is the stored sheet.
    /// Writes nothing.
    func jobSetupSheet(_ result: String) throws -> Reply {
        try command(["job", "setup-sheet"], positionals: [result])
    }

    /// The planned toolpath of one result, in part coordinates: the stock, envelope and fixtures as
    /// boxes, each operation's moves as the engine stored them, and the findings placed on their moves.
    /// A result that stopped before planning answers with the stage it stopped at. Writes nothing.
    func jobToolpath(_ result: String) throws -> Reply {
        try command(["job", "toolpath"], positionals: [result])
    }

    /// The release gate for one result, condition by condition, with the checks before it and what the
    /// hub would accept now. Exit code 3 means the gate did not pass. Writes nothing, and never holds
    /// the program.
    func jobGate(_ result: String) throws -> Reply {
        try command(["job", "gate"], positionals: [result], allowFailedCheck: true)
    }

    /// A named person accepts one blocking finding of a result, with a reason.
    func jobAcceptFinding(_ result: String, finding: String, reason: String) throws -> Reply {
        try command(["job", "accept-finding"], [.value("reason", reason)], positionals: [result, finding])
    }

    /// A named person approves a result's manifest and program for release.
    func jobApprove(_ result: String) throws -> Reply {
        try command(["job", "approve"], positionals: [result])
    }

    /// A named person records one qualification step, naming a file already stored in this tenant.
    func jobQualify(_ result: String, step: Int, evidence: String, note: String?) throws -> Reply {
        var options: [LshOption] = [.value("step", "\(step)"), .value("evidence", evidence)]
        if let note { options.append(.value("note", note)) }
        return try command(["job", "qualify"], options, positionals: [result])
    }

    /// Stores the evidence file in this tenant (the job's), then records the qualification step naming
    /// its digest. Two hub commands: a refused step leaves the stored file behind, which changes nothing else.
    func jobQualify(_ result: String, step: Int, evidenceFile file: URL, note: String?) throws -> Reply {
        let evidence = try addArtifact(file, mediaType: ToolMeasureDraft.evidenceMediaType(file))
        return try jobQualify(result, step: step, evidence: evidence, note: note)
    }

    /// Exports a released program to `file`. The hub runs the gate again under its locks; only when it
    /// passes does it store the release and give the text, which `lsh` writes to the file and reads back.
    /// The app never writes or holds the program: the text is dropped here if `lsh` sent it back (when the
    /// file could not be written). A refusal throws with each failure the hub named. A reply with a
    /// non-zero exit code is a release the hub recorded whose file is not good; its findings say why.
    func jobExport(_ result: String, to file: URL) throws -> Reply {
        let (json, status, stderr) = try execute(Lsh.arguments(["job", "export"], options: [.value("out", file.path)],
                                                               positionals: [result]))
        let reply: Reply
        do {
            reply = try Reply(json: Self.withoutProgramText(json), exitCode: status)
        } catch {
            throw HarnessError.message(Lsh.stoppedMessage(stderr))
        }
        guard reply.ok else { throw HarnessError.refused(summary: reply.summary, hint: reply.recoveryHint, findings: reply.findings) }
        return reply
    }

    /// An answer with `metadata.text` taken out, so no program text goes further than this client.
    static func withoutProgramText(_ json: JSON) -> JSON {
        guard case .object(var fields) = json, case .object(var metadata) = fields["metadata"] ?? .null else { return json }
        metadata["text"] = nil
        fields["metadata"] = .object(metadata)
        return .object(fields)
    }

    // Stock and fixtures are shop records: these run as the shop.

    /// Declares a blank in the shop, from a specification file the app wrote.
    func jobDeclareStock(_ stock: String, spec: URL) throws -> Reply {
        try command(["job", "declare-stock"], positionals: [stock, spec.path])
    }

    /// Declares a piece of workholding in the shop, from a specification file the app wrote.
    func jobDeclareFixture(_ fixture: String, spec: URL) throws -> Reply {
        try command(["job", "declare-fixture"], positionals: [fixture, spec.path])
    }

    /// The stock, fixture, machine setup and material force data records of this tenant, with the
    /// hub's facts for the stock and fixture forms.
    func jobShopRecords() throws -> Reply {
        try command(["job", "shop-records"])
    }

    /// The machine setup form: the hub's form for a setup draft file the app wrote (an empty draft
    /// when none is given), every problem against its field, and whether it is ready to declare.
    /// Writes nothing. Runs as the shop.
    func jobSetupForm(_ file: URL?) throws -> Reply {
        try command(["job", "setup-form"], positionals: file.map { [$0.path] } ?? [])
    }

    /// A setup draft filled from a declared setup, with its id and profile version left to the
    /// hub's fills, and the hub's answer for it.
    func jobSetupFormFrom(_ setup: String) throws -> Reply {
        try command(["job", "setup-form"], [.value("from", setup)])
    }

    /// Declares a setup: only when the hub says the draft is ready, `lsh` declares exactly the setup
    /// the answer names through `job.declare_setup`, which checks it again. Runs as the shop.
    func jobDeclareSetup(_ file: URL) throws -> Reply {
        try command(["job", "setup-form"], [.flag("declare")], positionals: [file.path])
    }

    /// The material force data form: the hub's form for a force data draft file the app wrote (an
    /// empty draft when none is given), every problem against its field, and whether it is ready to
    /// declare. Writes nothing. Runs as the shop.
    func jobMaterialForm(_ file: URL?) throws -> Reply {
        try command(["job", "material-form"], positionals: file.map { [$0.path] } ?? [])
    }

    /// Declares material force data: only when the hub says the draft is ready, `lsh` declares exactly
    /// the record the answer names through `job.declare_material_forces`, which checks it again.
    /// Runs as the shop.
    func jobDeclareMaterialForces(_ file: URL) throws -> Reply {
        try command(["job", "material-form"], [.flag("declare")], positionals: [file.path])
    }

    /// The job editor: the hub's form for a draft file the app wrote (an empty draft when none is
    /// given), every problem against its field, and whether it is ready to record. Writes nothing.
    func jobDraft(_ file: URL?) throws -> Reply {
        try command(["job", "draft"], positionals: file.map { [$0.path] } ?? [])
    }

    /// A draft filled from a stored job version, for its next version, with the hub's answer for it.
    func jobDraftFrom(_ job: String, version: String? = nil) throws -> Reply {
        try command(["job", "draft"], [.value("from", job)] + (version.map { [.value("version", $0)] } ?? []))
    }

    /// Records a draft: only when the hub says it is ready, `lsh` imports exactly the job file it
    /// composed, through `job import` and its own checks. A draft that is not ready is refused.
    func jobDraftRecord(_ file: URL) throws -> Reply {
        try command(["job", "draft"], [.flag("record")], positionals: [file.path])
    }
}
