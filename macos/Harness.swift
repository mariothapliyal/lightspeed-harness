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
    }

    struct Feature: Decodable, Identifiable, Sendable {
        let id: String
        let kind: String
        let diameter_mm: Double
        let through: Bool?
    }

    let passed: Bool
    let measurements: Measurements?
    let features: [Feature]
    var findings: [String] = []

    private enum CodingKeys: String, CodingKey {
        case passed, measurements, features
    }

    static func formatMeasurement(_ value: Double) -> String {
        if value != 0 && abs(value) < 0.001 {
            return value.formatted(.number.precision(.significantDigits(1...4)))
        }
        return value.formatted(.number.precision(.fractionLength(0...3)))
    }
}

enum HarnessError: LocalizedError {
    case message(String)

    var errorDescription: String? {
        switch self {
        case .message(let text): text
        }
    }
}

struct Harness: Sendable {
    private struct Reply<Metadata: Decodable>: Decodable {
        let ok: Bool
        let summary: String
        let artifacts: [String]
        let findings: [String]
        let metadata: Metadata?
    }

    private struct Empty: Decodable {}
    private struct Revision: Decodable { let revision: String }

    let executable: URL
    let storage: URL

    func inspect(_ file: URL, stlUnit: STLUnit?) throws -> Inspection {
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
        let added: Reply<Empty> = try run(["add-artifact", file.path, "--media-type", format], tenant: tenant)
        guard let artifact = added.artifacts.first else { throw unexpectedReply }
        let _: Reply<Empty> = try run(["create-part", part, "--", fileName], tenant: tenant)
        let revision: Reply<Revision> = try run([
            "create-revision", part, "--artifact", "geometry=\(artifact)"
        ] + units, tenant: tenant)
        guard let revisionID = revision.metadata?.revision else { throw unexpectedReply }
        let reply: Reply<Inspection> = try run(["inspect-geometry", revisionID], tenant: tenant, inspection: true)
        guard var report = reply.metadata else { throw unexpectedReply }
        report.findings = reply.findings
        return report
    }

    private var unexpectedReply: HarnessError {
        .message("The harness returned an incomplete report.")
    }

    private func run<Metadata: Decodable>(
        _ arguments: [String], tenant: String, inspection: Bool = false
    ) throws -> Reply<Metadata> {
        let process = Process()
        let output = Pipe()
        process.executableURL = executable
        process.currentDirectoryURL = storage
        process.environment = [:]
        process.arguments = ["--root", storage.path, "--tenant", tenant, "--actor", "local"] + arguments
        process.standardOutput = output
        process.standardError = output
        try process.run()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()

        guard process.terminationReason == .exit,
              let status = try? JSONDecoder().decode(Reply<Empty>.self, from: data) else {
            throw HarnessError.message("The harness stopped before it could return a report.")
        }
        guard status.ok else { throw HarnessError.message(status.summary) }
        guard process.terminationStatus == 0 || (inspection && process.terminationStatus == 3),
              let reply = try? JSONDecoder().decode(Reply<Metadata>.self, from: data) else {
            throw unexpectedReply
        }
        return reply
    }
}
