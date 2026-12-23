import CoreGraphics
import Foundation
import UniformTypeIdentifiers

// MARK: - JSON

/// A JSON value. The hub's records grow over time, so the app reads them
/// tolerantly instead of failing on a field it does not know yet.
enum JSON: Codable, Sendable, Equatable {
    case object([String: JSON])
    case array([JSON])
    case string(String)
    case number(Double)
    case bool(Bool)
    case null

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSON].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSON].self))
        }
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .object(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .bool(let value): try container.encode(value)
        case .null: try container.encodeNil()
        }
    }

    static func parse(_ data: Data) throws -> JSON {
        JSON(any: try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]))
    }

    /// One value out of `JSONSerialization`. A JSON true or false is the system's boolean
    /// object; a 1 or a 0 is an ordinary number and stays one.
    private init(any value: Any) {
        switch value {
        case let text as String: self = .string(text)
        case let number as NSNumber:
            self = CFGetTypeID(number) == CFBooleanGetTypeID() ? .bool(number.boolValue) : .number(number.doubleValue)
        case let items as [Any]: self = .array(items.map { JSON(any: $0) })
        case let fields as [String: Any]: self = .object(fields.mapValues { JSON(any: $0) })
        default: self = .null
        }
    }

    subscript(key: String) -> JSON? {
        if case .object(let object) = self { return object[key] }
        return nil
    }

    var string: String? {
        if case .string(let value) = self { return value }
        return nil
    }

    var double: Double? {
        if case .number(let value) = self { return value }
        return nil
    }

    /// The number as an Int, only when it is whole and a Double holds it
    /// exactly (up to 2^53). Anything else is nil, so it shows as "—".
    var int: Int? {
        guard let value = double, value.magnitude <= Format.exactLimit else { return nil }
        return Int(exactly: value)
    }

    var bool: Bool? {
        if case .bool(let value) = self { return value }
        return nil
    }

    var array: [JSON]? {
        if case .array(let value) = self { return value }
        return nil
    }

    var object: [String: JSON]? {
        if case .object(let value) = self { return value }
        return nil
    }

    var strings: [String] { array?.compactMap(\.string) ?? [] }
    var doubles: [Double] { array?.compactMap(\.double) ?? [] }
    var isNull: Bool { self == .null }

    /// Pretty-printed text, for "copy as JSON" and raw evidence views.
    var prettyText: String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(self) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }
}

// MARK: - Money

/// NZD amounts arrive as integer cents. Ex GST is always shown first.
struct Amount: Sendable, Equatable {
    let exGST: Int
    let gst: Int
    let inclGST: Int

    init(exGST: Int, gst: Int, inclGST: Int) {
        self.exGST = exGST
        self.gst = gst
        self.inclGST = inclGST
    }

    init?(_ json: JSON?) {
        // An amount is shown only when all three figures read: a missing GST is not shown as zero.
        guard let json, let ex = json["ex_gst_cents"]?.int, let gst = json["gst_cents"]?.int,
              let incl = json["incl_gst_cents"]?.int else { return nil }
        exGST = ex
        self.gst = gst
        inclGST = incl
    }

    static func dollars(_ cents: Int) -> String {
        let value = Double(cents) / 100
        return value.formatted(.currency(code: "NZD").presentation(.narrow).locale(Locale(identifier: "en_NZ")))
    }
}

struct PriceBreakdown: Sendable, Equatable {
    let quantity: Int
    let setup: Amount?
    let material: Amount?
    let machining: Amount?
    let perPart: Amount?
    let total: Amount?
    let machiningMinutesPerPart: Double?

    init?(_ json: JSON?) {
        guard let json, json["total"] != nil else { return nil }
        quantity = json["quantity"]?.int ?? 0
        setup = Amount(json["setup"])
        material = Amount(json["material"])
        machining = Amount(json["machining"])
        perPart = Amount(json["per_part"])
        total = Amount(json["total"])
        machiningMinutesPerPart = json["machining_micro_minutes_per_part"]?.double.map { $0 / 1_000_000 }
    }
}

// MARK: - Workspace state

struct PartRecord: Identifiable, Sendable, Equatable {
    let id: String
    let name: String
    let revisions: [String]
}

struct RevisionRecord: Identifiable, Sendable, Equatable {
    let id: String
    let part: String
    let parent: String?
    let artifacts: [String: String]
    let material: String?
    let quantity: Int?
    let units: [String: String]

    init(id: String, json: JSON) {
        self.id = id
        part = json["part"]?.string ?? ""
        parent = json["parent"]?.string
        artifacts = json["artifacts"]?.object?.compactMapValues(\.string) ?? [:]
        material = json["material"]?.string
        quantity = json["quantity"]?.int
        units = json["units"]?.object?.compactMapValues(\.string) ?? [:]
    }
}

struct DesignSourceRecord: Sendable, Equatable {
    let tree: String
    let outputs: [String: String]
    let baseRevisions: [String: String]
    let materials: [String: String]
    let parameters: [String: JSON]
    let results: DesignResults
}

struct DesignProposal: Identifiable, Sendable, Equatable {
    let id: String
    let part: String
    let base: String
    let output: String
    let author: String
    let rationale: String
    let verification: String
    let tree: String
    let geometry: String
    let material: String?
    /// What it was built with, for the editor to apply when it is opened.
    let parameters: [String: JSON]
    let proposedAt: Int
    let decision: String?

    init?(id: String, record: JSON) {
        guard let content = record["content"], let revision = content["revision"],
              let part = revision["part"]?.string, let base = revision["parent"]?.string,
              let output = content["output"]?.string, let rationale = content["rationale"]?.string,
              let author = record["proposed_by"]?.string, let proposedAt = record["proposed_at_ms"]?.int,
              let tree = revision["artifacts"]?["design_source"]?.string,
              let geometry = revision["artifacts"]?["geometry"]?.string,
              let verification = revision["artifacts"]?["design_verification"]?.string else { return nil }
        self.id = id
        self.part = part
        self.base = base
        self.output = output
        self.author = author
        self.rationale = rationale
        self.verification = verification
        self.tree = tree
        self.geometry = geometry
        self.material = revision["material"]?.string
        self.parameters = content["parameters"]?.object ?? [:]
        self.proposedAt = proposedAt
        if let decision = record["decision"], !decision.isNull {
            guard let status = decision.array?.first?["status"]?.string else { return nil }
            self.decision = status
        } else {
            self.decision = nil
        }
    }

    var input: DesignRevision.Input { .proposal(source(), geometry: geometry) }

    func source(inheriting earlier: DesignSourceRecord? = nil) -> DesignSourceRecord {
        let siblings = earlier?.outputs.filter { $0.value != part } ?? [:]
        var outputs = siblings
        var bases = earlier?.baseRevisions.filter { siblings[$0.key] != nil } ?? [:]
        var materials = earlier?.materials.filter { siblings[$0.key] != nil } ?? [:]
        outputs[output] = part
        bases[output] = id
        materials[output] = material
        let results = DesignResults(outputs: .object([output: .object(["revision": .string(id)])]), findings: [])
        return DesignSourceRecord(tree: tree, outputs: outputs, baseRevisions: bases,
                                  materials: materials, parameters: parameters, results: results)
    }
}

struct DesignProposalVerification: Sendable, Equatable {
    struct Measurements: Sendable, Equatable {
        let volume: Double?
        let area: Double?
        let envelope: [Double]?

        init?(_ json: JSON?) {
            guard let json, json.object != nil else { return nil }
            volume = json["volume_mm3"]?.double
            area = json["area_mm2"]?.double
            let min = json["bbox_min_mm"]?.doubles ?? [], max = json["bbox_max_mm"]?.doubles ?? []
            envelope = min.count == 3 && max.count == 3 ? zip(max, min).map { $0.0 - $0.1 } : nil
        }
    }

    struct PriceDelta: Identifiable, Sendable, Equatable {
        let id: String
        let exGST: Int
        let inclGST: Int
    }

    let base: Measurements?
    let proposed: Measurements?
    let cleared: [String]?
    let added: [String]?
    let prices: [PriceDelta]
    let geometryValid: Bool?
    let predictionsVerified: Bool?
    let dfmPassed: Bool?
    let allOutputsPassed: Bool?
    let sandboxed: Bool?
    let currentWarnings: [String]

    init?(_ report: JSON, output: String) {
        guard let verification = report["verification"],
              let body = verification["outputs"]?[output] else { return nil }
        base = Measurements(verification["base_measurements"])
        proposed = Measurements(body["measurements"])
        currentWarnings = body["findings"]?.strings ?? []
        if let previous = verification["base_dfm_findings"], previous.array != nil, body["findings"]?.array != nil {
            let before = Set(previous.strings), after = Set(currentWarnings)
            let beforeKeys = Set(before.map(Self.findingKey)), afterKeys = Set(after.map(Self.findingKey))
            cleared = before.filter { !afterKeys.contains(Self.findingKey($0)) }.sorted()
            added = after.filter { !beforeKeys.contains(Self.findingKey($0)) }.sorted()
        } else {
            cleared = nil
            added = nil
        }
        prices = (verification["quote_delta"]?.object ?? [:]).sorted { $0.key < $1.key }.compactMap { tier, delta in
            guard delta["currency"]?.string == "NZD", let ex = delta["ex_gst_cents"]?.int,
                  let incl = delta["incl_gst_cents"]?.int else { return nil }
            return PriceDelta(id: tier, exGST: ex, inclGST: incl)
        }
        geometryValid = body["geometry_valid"]?.bool
        predictionsVerified = verification["predictions_verified"]?.bool
        dfmPassed = body["passed"]?.bool
        allOutputsPassed = verification["passed"]?.bool
        sandboxed = verification["worker"]?["sandboxed"]?.bool
    }

    private static func findingKey(_ finding: String) -> String {
        guard let required = finding.range(of: #"(?<=: Part \(including stock\) needs )[0-9]+\.[0-9]{3}(?= mm on [XYZ];)"#,
                                           options: .regularExpression),
              let axisEnd = finding[required.upperBound...].firstIndex(of: ";") else { return finding }
        return String(finding[..<required.lowerBound]) + String(finding[required.upperBound...axisEnd])
    }
}

struct DesignTarget: Codable, Sendable, Equatable {
    enum Kind: String, Codable, Sendable { case face, edge, body, point }

    let kind: Kind
    let entityID: String?
    let label: String?
    let pointMM: [Double]?
    let normal: [Double]?

    enum CodingKeys: String, CodingKey {
        case kind, label, normal
        case entityID = "entity_id"
        case pointMM = "point_mm"
    }

    var summary: String {
        let name = (entityID ?? label).map { " · \($0)" } ?? ""
        let point = pointMM.map { " · (\($0.map(Inspection.formatMeasurement).joined(separator: ", "))) mm" } ?? ""
        return kind.rawValue.capitalized + name + point
    }
}

struct DesignAgentRunner: Sendable {
    let executable: URL
    let arguments: [String]

    init(_ template: String) throws {
        guard let command = try? JSONDecoder().decode([String].self, from: Data(template.utf8)),
              let path = command.first, path.hasPrefix("/"),
              command.dropFirst().contains(where: { $0.contains("{prompt}") || $0.contains("{promptFile}") }),
              command.dropFirst().contains(where: { $0.contains("{mcpConfig}") }) else {
            throw HarnessError.message("Enter a JSON array with an absolute executable path, {prompt} or {promptFile}, and {mcpConfig}.")
        }
        executable = URL(fileURLWithPath: path)
        arguments = Array(command.dropFirst())
    }

    func arguments(prompt: String, promptFile: URL, mcpConfig: URL) -> [String] {
        let replacements = ["{prompt}": prompt, "{promptFile}": promptFile.path, "{mcpConfig}": mcpConfig.path]
        return arguments.map { argument in
            var expanded = ""
            var remaining = argument[...]
            while let start = remaining.firstIndex(of: "{") {
                expanded += remaining[..<start]
                remaining = remaining[start...]
                if let key = replacements.keys.first(where: { remaining.hasPrefix($0) }),
                   let value = replacements[key] {
                    expanded += value
                    remaining = remaining.dropFirst(key.count)
                } else {
                    expanded += "{"
                    remaining = remaining.dropFirst()
                }
            }
            return expanded + String(remaining)
        }
    }
}

struct DesignAgentDraft: Equatable {
    var goal = ""
    var revision = ""
    var includeTarget = true

    var goalText: String { goal.trimmingCharacters(in: .whitespacesAndNewlines) }
}

struct DesignAgentTarget: Codable, Equatable, Sendable {
    let part: String
    let revision: String
}

struct DesignAutoApply {
    enum Check: Equatable {
        case apply, stale, unsaved, unverified

        var reason: String? {
            switch self {
            case .apply: nil
            case .stale: "The proposal’s base is no longer current."
            case .unsaved: "There are unsaved edits in Design."
            case .unverified: "The proposal did not pass all hub checks, or its report is unavailable."
            }
        }
    }

    let afterSeq: Int
    let id = UUID()
    private(set) var reviewed: Set<String> = []

    mutating func markReviewed(_ id: String) { reviewed.insert(id) }

    func next(in proposals: [DesignProposal], events: [LedgerEvent], openRevisions: [String]) -> DesignProposal? {
        let pending = Dictionary(uniqueKeysWithValues: proposals.map { ($0.id, $0) })
        let open = Set(openRevisions)
        return events.lazy.filter { $0.seq > afterSeq && $0.type == "design_proposed" }
            .compactMap { $0.kind["proposal"]?.string }
            .filter { !reviewed.contains($0) }
            .compactMap { pending[$0] }
            .first { open.contains($0.base) }
    }

    static func check(base: String, current: String?, dirty: Bool, report: DesignProposalVerification?) -> Check {
        guard base == current else { return .stale }
        guard !dirty else { return .unsaved }
        guard report?.allOutputsPassed == true, report?.predictionsVerified == true else { return .unverified }
        return .apply
    }
}

struct DesignAgentPrompt: Sendable {
    let part: String
    let revision: String
    let goal: String
    let target: DesignTarget?
}

struct DesignAgentSetup: Sendable {
    let prompt: String
    let configuration: Data
    let requestID: String

    var copyText: String {
        """
        Register this local stdio MCP server in your agent's MCP settings:

        \(String(decoding: configuration, as: UTF8.self))

        Prompt:

        \(prompt)
        """
    }
}

enum DesignAgentStatus {
    case running(String)
    case finished(String)
    case proposalReady(String)
    case failed(String)

    func visible(in pendingProposals: [DesignProposal]) -> Self? {
        if case .proposalReady(let id) = self, !pendingProposals.contains(where: { $0.id == id }) {
            return nil
        }
        return self
    }
}

struct SolidCraftTarget: Sendable, Equatable {
    let body: String?
    let target: DesignTarget

    init?(_ item: JSON) {
        let kind: DesignTarget.Kind
        switch item["kind"]?.string {
        case "face": kind = .face
        case "edge": kind = .edge
        case "body": kind = .body
        case "vertex", "sketch_point", "sketch_midpoint", "construction_point", "point_cloud_point": kind = .point
        default: return nil
        }
        let name = item["name"]?.string
        let pickedBody = item["body"]?.string ?? (kind == .body ? name : nil)
        body = item["source_body"]?.string ?? pickedBody
        let index = item["index"]?.int.map(String.init)
        let identity = name ?? item["id"]?.string ?? item["id"]?.int.map(String.init)
            ?? index.map { "\(kind.rawValue)[\($0)]" }
        let entityID = kind == .body ? pickedBody : identity.map { id in
            pickedBody.map { "\($0)/\(id)" } ?? id
        }
        let point = Self.vector(item["point"]) ?? Self.vector(item["position"])
        guard entityID != nil || point != nil else { return nil }
        target = DesignTarget(kind: kind, entityID: entityID, label: pickedBody ?? name, pointMM: point,
                              normal: Self.vector(item["normal"]) ?? Self.vector(item["surface"]?["normal"]))
    }

    private static func vector(_ json: JSON?) -> [Double]? {
        let coordinates = json?.array ?? ["x", "y", "z"].compactMap { json?[$0] }
        let values = coordinates.compactMap(\.double)
        return coordinates.count == 3 && values.count == 3 && values.allSatisfy(\.isFinite) ? values : nil
    }
}

struct DesignRequestRecord: Codable, Identifiable, Sendable, Equatable {
    enum Status: String, Codable, Sendable { case open, resolved, dismissed }

    let id: String
    let tenant: String
    let part: String
    let revision: String
    let goal: String
    let target: DesignTarget?
    let author: String
    let createdAt: Int
    let status: Status
    let resolutionNote: String?
    let resolvedByProposal: String?
    let closedBy: String?
    let closedAt: Int?

    enum CodingKeys: String, CodingKey {
        case id, tenant, part, revision, goal, target, author, status
        case createdAt = "created_at_ms"
        case resolutionNote = "resolution_note"
        case resolvedByProposal = "resolved_by_proposal"
        case closedBy = "closed_by"
        case closedAt = "closed_at_ms"
    }
}

struct DesignChangePage: Sendable, Equatable {
    let nextSeq: Int
    let hasMore: Bool
    let hasChanges: Bool

    init?(metadata: JSON, afterSeq: Int) {
        guard let next = metadata["next_seq"]?.int, next >= afterSeq,
              let more = metadata["has_more"]?.bool, let changes = metadata["changes"]?.array,
              (!more && changes.isEmpty) || next > afterSeq else { return nil }
        nextSeq = next
        hasMore = more
        hasChanges = !changes.isEmpty
    }
}

struct SolidCraftDocuments: Equatable {
    let activeID: String
    let startPage: Bool
    let ids: [String]
    let dirtyIDs: [String]

    init?(_ json: JSON) {
        guard let activeID = json["active_document_id"]?.string,
              let startPage = json["start_page"]?.bool,
              let documents = json["documents"]?.array else { return nil }
        let ids = documents.compactMap { $0["document_id"]?.string }
        guard ids.count == documents.count, ids.contains(activeID) else { return nil }
        self.activeID = activeID
        self.startPage = startPage
        self.ids = ids
        dirtyIDs = documents.filter { $0["dirty"]?.bool != false }.compactMap { $0["document_id"]?.string }
    }

    func importedPreviewID(preserving prior: Self, blank: String) -> String? {
        guard !prior.ids.contains(activeID), !ids.contains(blank),
              ids.filter({ $0 != activeID }).sorted() == prior.ids.sorted(),
              ids.count == prior.ids.count + 1 else { return nil }
        return activeID
    }
}

extension SolidCraftDocuments {
    /// How many designs hold edits the harness does not. A proposal's preview is a copy that cannot be
    /// saved, so it is not counted.
    func unsaved(besides previews: Set<String>) -> Int {
        dirtyIDs.filter { !previews.contains($0) }.count
    }
}

struct SolidCraftRecords<Record> {
    private var duplicatedIDs: Set<String> = []
    private var openIDs: Set<String> = []
    private var records: [String: Record] = [:]

    var openRecords: Dictionary<String, Record>.Values { records.values }

    mutating func update(_ documents: SolidCraftDocuments) {
        openIDs.removeAll()
        for id in documents.ids where !openIDs.insert(id).inserted {
            duplicatedIDs.insert(id)
        }
        records = records.filter { openIDs.contains($0.key) && !duplicatedIDs.contains($0.key) }
    }

    subscript(id: String) -> Record? {
        get { records[id] }
        set {
            if openIDs.contains(id), !duplicatedIDs.contains(id) { records[id] = newValue }
        }
    }
}

struct DesignResults: Sendable, Equatable {
    private static let unsandboxedFinding = "The design worker ran without a sandbox. Do not run source you have not read."

    struct Body: Identifiable, Sendable, Equatable {
        let name: String
        let revision: String
        let volume: String?
        let envelope: [String]

        var id: String { name }

        func inspectionFindings(_ evidence: EvidenceRecord?, report: InspectionReport?) -> [String] {
            guard evidence?.revision == revision else { return [] }
            let recorded = (report?.findings ?? []) + (report?.differences ?? []) + (evidence?.findings ?? [])
            var seen: Set<String> = []
            return recorded.filter { seen.insert($0).inserted }
        }
    }

    let bodies: [Body]
    let findings: [String]

    init(submission: JSON) {
        var findings = submission["findings"]?.strings ?? []
        if submission["worker"]?["sandboxed"]?.bool == false {
            findings.insert(Self.unsandboxedFinding, at: 0)
        }
        self.init(outputs: submission["outputs"], findings: findings)
    }

    init(outputs: JSON?, findings: [String]) {
        self.findings = findings
        bodies = (outputs?.object ?? [:]).sorted { $0.key < $1.key }.compactMap { name, value in
            guard let revision = value["revision"]?.string else { return nil }
            let measured = value["measured"]
            return Body(name: name, revision: revision, volume: measured?["volume_mm3"]?.string,
                        envelope: measured?["bbox_mm"]?.strings ?? [])
        }
    }

    func usingRevisions(_ revisions: [String: String]) -> DesignResults {
        DesignResults(bodies: bodies.map { body in
            Body(name: body.name, revision: revisions[body.name] ?? body.revision,
                 volume: body.volume, envelope: body.envelope)
        }, findings: findings)
    }

    private init(bodies: [Body], findings: [String]) {
        self.bodies = bodies
        self.findings = findings
    }
}

enum DesignOutput {
    static func name(for body: String) -> String {
        let replaced = body.replacingOccurrences(of: "[^A-Za-z0-9_-]+", with: "_", options: .regularExpression)
        if replaced == body, (1...64).contains(body.utf8.count) { return body }
        let name = replaced.trimmingCharacters(in: CharacterSet(charactersIn: "_")).prefix(64)
        return name.isEmpty ? "Body" : String(name)
    }

    static func summary(_ outputs: JSON?) -> String {
        let names = (outputs?.object ?? [:]).keys.sorted().joined(separator: ", ")
        return "Recorded outputs: \(names)."
    }
}

struct DesignWorkspaceScope {
    private var workspace: String?

    mutating func changed(to next: String) -> Bool {
        defer { workspace = next }
        return workspace.map { $0 != next } ?? false
    }
}

struct DesignRevision: Identifiable, Sendable, Equatable {
    enum Input: Sendable, Equatable {
        case design(DesignSourceRecord)
        case proposal(DesignSourceRecord, geometry: String)
        case step(String)
    }

    let id: String
    let name: String
    let number: Int
    let input: Input
}

struct ArtifactRecord: Identifiable, Sendable, Equatable {
    let id: String
    let name: String
    let mediaType: String
    let size: Int
}

struct EvidenceRecord: Identifiable, Sendable, Equatable {
    let id: String
    let revision: String
    let check: String
    let passed: Bool
    let findings: [String]
    let report: String?
    var features: [String] = []

    var checkTitle: String {
        switch check {
        case "geometry.inspect": "Geometry inspection"
        case "requirements.check": "Requirements check"
        case "dfm.check": "Manufacturability check"
        default: check
        }
    }
}

/// A length exactly as the hub stored it: the stated number and its unit symbol.
struct Tolerance: Sendable, Equatable {
    let value: Double
    let unit: String

    init(value: Double, unit: String) {
        self.value = value
        self.unit = unit
    }

    init?(_ json: JSON?) {
        guard let json, let value = json["value"]?.double else { return nil }
        self.value = value
        unit = json["unit"]?.string ?? "mm"
    }

    /// The stated figure in full, never rounded, with its unit.
    var text: String { "\(Format.exact(value)) \(unit)" }

    /// A deviation with its own sign, such as "+0.021" or "−0.007". Zero takes the sign of its place:
    /// "+0" as an upper deviation, "−0" as a lower one.
    func deviation(upper: Bool, withUnit: Bool = false) -> String {
        let sign = value < 0 ? "−" : (value > 0 ? "+" : (upper ? "+" : "−"))
        return "\(sign)\(Format.exact(abs(value)))" + (withUnit ? " \(unit)" : "")
    }

    /// "+0.021 / −0.007 mm" for deviations in one unit; each keeps its own unit when they differ.
    static func band(upper: Tolerance, lower: Tolerance) -> String {
        let shared = upper.unit == lower.unit
        let text = "\(upper.deviation(upper: true, withUnit: !shared)) / \(lower.deviation(upper: false, withUnit: !shared))"
        return text + (shared ? " \(upper.unit)" : "")
    }

    /// Millimetres in one of a unit the hub writes (`units.rs`), or nil for any other.
    static func mmPerUnit(_ unit: String) -> Double? {
        switch unit {
        case "um", "µm": 0.001
        case "mm": 1
        case "cm": 10
        case "m": 1000
        case "in": 25.4
        case "ft": 304.8
        default: nil
        }
    }

    /// The length in millimetres, as the hub compares it, or nil for an unknown unit.
    var mm: Double? { Self.mmPerUnit(unit).map { value * $0 } }
}

struct RequirementRecord: Identifiable, Sendable, Equatable {
    let id: String
    let part: String
    let feature: String?
    let kind: String
    let confirmedBy: String?
    let sourceText: String
    let detail: JSON

    init(id: String, json: JSON) {
        self.id = id
        let content = json["content"] ?? .null
        part = content["part"]?.string ?? ""
        // A feature named at confirmation is kept on the record itself; the one stated with it is in the content.
        feature = json["feature"]?.string ?? content["feature"]?.string
        detail = content["requirement"] ?? .null
        kind = detail["kind"]?.string ?? "requirement"
        confirmedBy = json["confirmed_by"]?.string
        sourceText = content["source"]?["text"]?.string ?? ""
    }

    var isConfirmed: Bool { confirmedBy != nil }

    /// A one-line statement of what is required.
    var statement: String {
        switch kind {
        case "dimension":
            let measure = detail["measure"]?.string ?? "size"
            let nominal = Tolerance(detail["nominal"])
            let upper = Tolerance(detail["upper"])
            let lower = Tolerance(detail["lower"])
            var text = "\(measure.capitalized) \(nominal?.text ?? "?")"
            if let upper, let lower {
                text += "  \(Tolerance.band(upper: upper, lower: lower))"
            }
            return text
        case "material":
            return "Material \(detail["spec"]?.string ?? "?")"
        case "quantity":
            return "Quantity \(detail["count"]?.int.map(String.init) ?? "?")"
        default:
            return kind.capitalized
        }
    }
}

struct QuestionRecord: Identifiable, Sendable, Equatable {
    let id: String
    let part: String
    let text: String
    let answer: String?

    init(id: String, json: JSON) {
        self.id = id
        part = json["content"]?["part"]?.string ?? ""
        text = json["content"]?["text"]?.string ?? ""
        let answer = json["answer"]
        self.answer = answer?["text"]?.string ?? answer?.string
    }
}

/// The service a quote was priced for and the days it promises, as the hub worked them out. Two quotes for
/// the same part and quantity can differ only in this and the price. The promise is counted from the day the
/// quote is confirmed, so it has no date of its own (`QuoteAnswer.shipsAt`).
struct LeadTime: Sendable, Equatable {
    /// "standard" or "expedite".
    let tier: String
    let workingDays: Int

    /// Nil when the price book the quote was priced from declares no lead times.
    init?(_ json: JSON?) {
        guard let json, let tier = json["service_tier"]?.string, let days = json["total_business_days"]?.int else { return nil }
        self.tier = tier
        workingDays = days
    }

    /// Such as "Expedite · 6 working days from confirmation".
    var text: String { "\(tier.capitalized) · \(Format.counted(workingDays, "working day")) from confirmation" }
}

/// What the hub says of a quote when it is asked (`quote.get`): a quote never changes, and what became of it does.
struct QuoteAnswer: Sendable, Equatable {
    enum Standing: String, Sendable {
        case valid, expired, void
        /// Still valid, but the shop's backlog has grown past the days it promised, so the hub refuses its order.
        case requote
        /// The hub could not be asked. It never reads as valid.
        case unknown

        /// It runs out at the time the quote carries.
        var canExpire: Bool { self == .valid || self == .requote }
        var label: String { self == .requote ? "Quote again" : rawValue.capitalized }
    }

    let standing: Standing
    /// When it would ship if it were confirmed when the hub was asked.
    let shipsAt: Date?
    let askedAt: Date
    /// Why it cannot be ordered and what to do, in the hub's words.
    let findings: [String]
    let nextActions: [String]

    static let unknown = QuoteAnswer(.unknown)

    init(_ standing: Standing) {
        self.standing = standing
        shipsAt = nil
        askedAt = .distantPast
        findings = []
        nextActions = []
    }

    /// Nil when the answer gives no status. `reply` is the hub's whole result.
    init?(reply: JSON?, askedAt: Date) {
        guard let reply, let metadata = reply["metadata"], let status = metadata["status"]?.string else { return nil }
        let standing = Standing(rawValue: status) ?? .unknown
        self.standing = standing == .valid && metadata["orderable"]?.bool == false ? .requote : standing
        shipsAt = self.standing == .valid
            ? metadata["current_lead_time"]?["estimated_ship_at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) } : nil
        self.askedAt = askedAt
        findings = reply["findings"]?.strings ?? []
        nextActions = reply["next_actions"]?.strings ?? []
    }

    /// The date with the day it holds for, such as "30 Dec 2026 if confirmed 22 Dec 2026".
    var shipText: String? {
        shipsAt.map { "\(Self.day($0)) if confirmed \(Self.day(askedAt))" }
    }

    /// Such as "valid", or why a valid quote cannot be ordered.
    var statusText: String {
        standing == .requote ? "valid, but it cannot be ordered. " + findings.joined(separator: " ") : standing.rawValue
    }

    private static func day(_ date: Date) -> String { date.formatted(date: .abbreviated, time: .omitted) }
}

struct QuoteRecord: Identifiable, Sendable, Equatable {
    let id: String
    let revision: String
    let shop: String
    let profileName: String
    let createdAt: Date?
    let expiresAt: Date?
    let assumptions: [String]
    let price: PriceBreakdown?
    let leadTime: LeadTime?

    init(id: String, json: JSON) {
        self.id = id
        leadTime = LeadTime(json["lead_time"])
        revision = json["revision"]?.string ?? ""
        shop = json["shop"]?.string ?? ""
        profileName = json["profile_name"]?.string ?? ""
        createdAt = json["created_at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) }
        expiresAt = json["expires_at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) }
        assumptions = json["assumptions"]?.strings ?? []
        price = PriceBreakdown(json["price"])
    }
}

extension QuoteRecord {
    /// When the next quote the hub last called valid runs out, so it is asked again then.
    static func nextExpiry(_ quotes: [QuoteRecord], answers: [String: QuoteAnswer]) -> Date? {
        quotes.filter { answers[$0.id]?.standing.canExpire == true }.compactMap(\.expiresAt).min()
    }
}

struct WorkspaceState: Sendable, Equatable {
    let seq: Int
    let parts: [PartRecord]
    let revisions: [String: RevisionRecord]
    let designSources: [String: DesignSourceRecord]
    let openDesignProposals: [DesignProposal]
    let designProposals: [String: DesignProposal]
    let designRequests: [String: DesignRequestRecord]
    let artifacts: [String: ArtifactRecord]
    let evidence: [String: EvidenceRecord]
    let evidenceOrder: [String]
    let requirements: [RequirementRecord]
    let questions: [QuestionRecord]
    let quotes: [QuoteRecord]
    let experiments: JSON
    let practices: JSON
    let machineProfiles: [String: String]
    let priceBook: String?
    let products: ProductsModel
    /// Each person's registered signing key, as uncompressed SEC1 hex (decision 0004).
    let personKeys: [String: [String]]
    /// The digest of every signing key ever registered, revoked ones too: none is registered twice.
    let knownKeys: Set<String>
    /// The newest evidence id for each revision and check, built once when the state is read.
    private let latestByCheck: [String: String]
    private let partsByID: [String: PartRecord]
    private let evidenceByRevision: [String: [EvidenceRecord]]
    private let requirementsByPart: [String: [RequirementRecord]]
    private let questionsByPart: [String: [QuestionRecord]]
    private let quotesByPart: [String: [QuoteRecord]]

    static let empty = WorkspaceState(json: .object([:]))

    init(json: JSON) {
        seq = json["seq"]?.int ?? 0
        products = ProductsModel(json: json["products"] ?? .null)
        personKeys = (json["person_keys"]?["current"]?.object ?? [:]).mapValues { ($0.array ?? []).compactMap { $0["public_key"]?.string } }
        knownKeys = Set((json["person_keys"]?["known"]?.object ?? [:]).keys)
        let submissions = json["products"]?["designs"]?["submissions"]?.object ?? [:]
        var sources: [String: DesignSourceRecord] = [:]
        for (_, record) in submissions.sorted(by: {
            let left = $0.value["at_ms"]?.double ?? 0, right = $1.value["at_ms"]?.double ?? 0
            return left == right ? $0.key < $1.key : left < right
        }) {
            guard let content = record["content"], let tree = content["tree"]?.string,
                  let outputs = content["outputs"]?.object else { continue }
            let revisions = outputs.compactMapValues { $0["revision"]?.string }
            let parts = outputs.compactMapValues { $0["part"]?.string }
            let materials = revisions.compactMapValues { json["revisions"]?[$0]?["material"]?.string }
            let parameters = content["parameters"]?.object ?? [:]
            let results = DesignResults(submission: content)
            let source = DesignSourceRecord(tree: tree, outputs: parts, baseRevisions: revisions, materials: materials,
                                            parameters: parameters, results: results)
            for id in revisions.values { sources[id] = source }
        }
        let proposals = (json["design_proposals"]?.object ?? [:])
            .compactMap { DesignProposal(id: $0.key, record: $0.value) }
            .sorted { $0.proposedAt == $1.proposedAt ? $0.id < $1.id : $0.proposedAt > $1.proposedAt }
        openDesignProposals = proposals.filter { $0.decision == nil }
        designProposals = Dictionary(uniqueKeysWithValues: proposals.map { ($0.id, $0) })
        designRequests = (json["design_requests"]?.object ?? [:]).compactMapValues { record in
            guard let data = try? JSONEncoder().encode(record) else { return nil }
            return try? JSONDecoder().decode(DesignRequestRecord.self, from: data)
        }
        let adopted = Dictionary(uniqueKeysWithValues: proposals.filter { $0.decision == "adopted" }.map { ($0.id, $0) })
        // Part history orders adoptions even when their proposal timestamps tie.
        for part in (json["parts"]?.object ?? [:]).values {
            for id in part["revisions"]?.strings ?? [] {
                guard let proposal = adopted[id] else { continue }
                var ancestor = proposal.base
                while sources[ancestor] == nil,
                      let revision = json["revisions"]?[ancestor],
                      let parent = revision["parent"]?.string,
                      let tree = revision["artifacts"]?["design_source"]?.string,
                      json["revisions"]?[parent]?["artifacts"]?["design_source"]?.string == tree {
                    ancestor = parent
                }
                sources[id] = proposal.source(inheriting: sources[ancestor])
            }
        }
        designSources = sources
        let sortedParts = (json["parts"]?.object ?? [:]).map { id, value in
            PartRecord(id: id, name: value["name"]?.string ?? id, revisions: value["revisions"]?.strings ?? [])
        }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        parts = sortedParts
        var partIndex: [String: PartRecord] = Dictionary(minimumCapacity: sortedParts.count)
        var revisionToPart: [String: String] = [:]
        for part in sortedParts {
            partIndex[part.id] = part
            for revID in part.revisions { revisionToPart[revID] = part.id }
        }
        partsByID = partIndex
        revisions = (json["revisions"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            result[entry.key] = RevisionRecord(id: entry.key, json: entry.value)
        }
        artifacts = (json["artifacts"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            result[entry.key] = ArtifactRecord(
                id: entry.key, name: entry.value["name"]?.string ?? entry.key,
                mediaType: entry.value["media_type"]?.string ?? "", size: entry.value["size"]?.int ?? 0
            )
        }
        let evidenceMap: [String: EvidenceRecord] = (json["evidence"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            let value = entry.value
            result[entry.key] = EvidenceRecord(
                id: entry.key, revision: value["revision"]?.string ?? "", check: value["check"]?.string ?? "",
                passed: value["passed"]?.bool ?? false, findings: value["findings"]?.strings ?? [],
                report: value["report"]?.string, features: value["features"]?.strings ?? []
            )
        }
        evidence = evidenceMap
        let order = json["evidence_order"]?.strings ?? []
        evidenceOrder = order
        var latest: [String: String] = [:]
        for id in order {
            if let record = evidenceMap[id] { latest["\(record.revision)\n\(record.check)"] = id }
        }
        for (revision, id) in Self.countedInspections(json, order: order, evidence: evidenceMap, revisions: revisions) {
            latest["\(revision)\ngeometry.inspect"] = id
        }
        latestByCheck = latest
        var evByRev: [String: [EvidenceRecord]] = [:]
        for id in order.reversed() {
            if let record = evidenceMap[id] {
                evByRev[record.revision, default: []].append(record)
            }
        }
        evidenceByRevision = evByRev
        let sortedRequirements = (json["requirements"]?.object ?? [:])
            .map { RequirementRecord(id: $0.key, json: $0.value) }
            .sorted { $0.id < $1.id }
        requirements = sortedRequirements
        requirementsByPart = Dictionary(grouping: sortedRequirements, by: \.part)
        let sortedQuestions = (json["questions"]?.object ?? [:])
            .map { QuestionRecord(id: $0.key, json: $0.value) }
            .sorted { $0.id < $1.id }
        questions = sortedQuestions
        questionsByPart = Dictionary(grouping: sortedQuestions, by: \.part)
        let sortedQuotes = (json["quotes"]?.object ?? [:])
            .map { QuoteRecord(id: $0.key, json: $0.value) }
            .sorted { ($0.createdAt ?? .distantPast) > ($1.createdAt ?? .distantPast) }
        quotes = sortedQuotes
        var quotesMap: [String: [QuoteRecord]] = [:]
        for quote in sortedQuotes {
            if let partID = revisionToPart[quote.revision] {
                quotesMap[partID, default: []].append(quote)
            }
        }
        quotesByPart = quotesMap
        experiments = json["research"]?["experiments"] ?? .object([:])
        practices = json["research"]?["practices"] ?? .object([:])
        machineProfiles = json["machine_profiles"]?.object?.compactMapValues(\.string) ?? [:]
        priceBook = json["price_book"]?.string
    }

    func part(_ id: String) -> PartRecord? { partsByID[id] }

    func designAgentTargets(savedRevisions: [String]) -> [DesignAgentTarget] {
        Set(savedRevisions).sorted().compactMap { id in
            guard let revision = revisions[id],
                  part(revision.part)?.revisions.last == id else { return nil }
            return DesignAgentTarget(part: revision.part, revision: id)
        }
    }

    func liveDesignProposal(in targets: [DesignAgentTarget], excluding previewed: Set<String>) -> DesignProposal? {
        openDesignProposals.first { proposal in
            !previewed.contains(proposal.id)
                && targets.contains(.init(part: proposal.part, revision: proposal.base))
                && part(proposal.part)?.revisions.last == proposal.base
        }
    }

    func adoptedDesignRevision(_ id: String) -> DesignRevision? {
        guard let proposal = designProposals[id], proposal.decision == "adopted",
              let revision = revisions[id], let part = part(proposal.part),
              let index = part.revisions.firstIndex(of: id), let source = designSource(for: revision) else { return nil }
        return DesignRevision(id: id, name: part.name, number: index + 1,
                              input: .proposal(source, geometry: proposal.geometry))
    }

    func adoptedDesignVerification(for revision: String, report: (String) -> JSON?) -> DesignProposalVerification? {
        guard let proposal = designProposals[revision], proposal.decision == "adopted",
              let stored = report(proposal.verification) else { return nil }
        return DesignProposalVerification(stored, output: proposal.output)
    }

    func designRevisions(events: [LedgerEvent]) -> [DesignRevision] {
        var numbers: [String: Int] = [:]
        for part in parts {
            for (index, id) in part.revisions.enumerated() { numbers[id] = index + 1 }
        }
        return events.reversed().compactMap { event in
            let id = switch event.type {
            case "revision_created": event.kind["revision"]?.string
            case "design_adopted": event.kind["proposal"]?.string
            default: nil as String?
            }
            guard let id,
                  let revision = revisions[id], let number = numbers[id],
                  let part = part(revision.part) else { return nil }
            let input: DesignRevision.Input
            if let source = designSource(for: revision) {
                if revision.artifacts["design_verification"] != nil,
                   let geometry = revision.artifacts["geometry"], hasStepModel(revision) {
                    input = .proposal(source, geometry: geometry)
                } else {
                    input = .design(source)
                }
            } else if let geometry = revision.artifacts["geometry"], hasStepModel(revision) {
                input = .step(geometry)
            } else {
                return nil
            }
            return DesignRevision(id: id, name: part.name, number: number, input: input)
        }
    }

    private func designSource(for revision: RevisionRecord) -> DesignSourceRecord? {
        if let source = designSources[revision.id] { return advancingProposalSiblings(source, for: revision) }
        guard let tree = revision.artifacts["design_source"], let geometry = revision.artifacts["geometry"] else {
            return nil
        }
        var ancestor = revision
        while let parentID = ancestor.parent, let parent = revisions[parentID],
              parent.part == revision.part, parent.artifacts["design_source"] == tree,
              parent.artifacts["geometry"] == geometry {
            if let source = designSources[parentID] {
                let source = advancingProposalSiblings(source, for: parent)
                var materials = source.materials
                var baseRevisions = source.baseRevisions
                for body in source.results.bodies {
                    if body.revision == parentID {
                        materials[body.name] = revision.material
                        baseRevisions[body.name] = revision.id
                    } else if let partID = source.outputs[body.name], let sibling = part(partID),
                              let latest = latestRevision(of: sibling) {
                        materials[body.name] = latest.material
                        if retainsDesign(from: body.revision, through: latest) {
                            baseRevisions[body.name] = latest.id
                        }
                    }
                }
                return DesignSourceRecord(tree: source.tree, outputs: source.outputs,
                                          baseRevisions: baseRevisions, materials: materials,
                                          parameters: source.parameters,
                                          results: source.results.usingRevisions(baseRevisions))
            }
            ancestor = parent
        }
        return nil
    }

    private func advancingProposalSiblings(_ source: DesignSourceRecord, for revision: RevisionRecord) -> DesignSourceRecord {
        guard revision.artifacts["design_verification"] != nil else { return source }
        var bases = source.baseRevisions
        var materials = source.materials
        for (output, partID) in source.outputs where partID != revision.part {
            guard let base = bases[output], let sibling = part(partID), let latest = latestRevision(of: sibling),
                  retainsDesign(from: base, through: latest) else { continue }
            bases[output] = latest.id
            materials[output] = latest.material
        }
        return DesignSourceRecord(tree: source.tree, outputs: source.outputs, baseRevisions: bases,
                                  materials: materials, parameters: source.parameters, results: source.results)
    }

    private func retainsDesign(from original: String, through latest: RevisionRecord) -> Bool {
        guard let base = revisions[original] else { return false }
        let designArtifacts = base.artifacts.filter { $0.key != "mesh" }
        var current = latest
        while current.id != original {
            guard designSources[current.id] == nil, current.part == base.part,
                  current.artifacts.filter({ $0.key != "mesh" }) == designArtifacts,
                  let parent = current.parent, let revision = revisions[parent] else { return false }
            current = revision
        }
        return true
    }

    func latestRevision(of part: PartRecord) -> RevisionRecord? {
        part.revisions.last.flatMap { revisions[$0] }
    }

    /// True when the revision is its part's newest. New revisions are made from the latest one only.
    func isLatest(_ revision: RevisionRecord) -> Bool { part(revision.part)?.revisions.last == revision.id }

    /// The inspection that counts for each revision, as the hub picks it (`TenantState::counted_inspection`): the
    /// latest of the part's own file, while a cross-check that failed stands until one passes. A revision whose own
    /// file was never inspected has none.
    private static func countedInspections(_ json: JSON, order: [String], evidence: [String: EvidenceRecord],
                                           revisions: [String: RevisionRecord]) -> [String: String] {
        var counted: [String: String] = [:]
        var settled = Set<String>(), done = Set<String>()
        for id in order.reversed() {
            guard let record = evidence[id], record.check == "geometry.inspect", !done.contains(record.revision),
                  let geometry = revisions[record.revision]?.artifacts["geometry"] else { continue }
            let inputs = json["evidence"]?[id]?["inputs"]?.strings ?? []
            let compared = inputs.count > 1 && inputs.contains(geometry)
            if compared, !record.passed {
                // A later cross-check that agreed settles it; otherwise it stands.
                if settled.contains(record.revision) { continue }
                counted[record.revision] = id
                done.insert(record.revision)
                continue
            }
            if compared { settled.insert(record.revision) }
            if counted[record.revision] == nil, inputs.first == geometry { counted[record.revision] = id }
            if settled.contains(record.revision), counted[record.revision] != nil { done.insert(record.revision) }
        }
        return counted
    }

    /// The most recent evidence of one kind for a revision; of its inspections, the one that counts.
    func latestEvidence(_ check: String, for revision: String) -> EvidenceRecord? {
        latestByCheck["\(revision)\n\(check)"].flatMap { evidence[$0] }
    }

    /// Manufacturability needs a revision whose geometry is a STEP model.
    func hasStepModel(_ revision: RevisionRecord) -> Bool {
        guard let geometry = revision.artifacts["geometry"] else { return false }
        return artifacts[geometry]?.mediaType == "model/step"
    }

    func evidence(for revision: String) -> [EvidenceRecord] {
        evidenceByRevision[revision] ?? []
    }

    /// The newest record of each check kind for a revision, newest first. Older runs are superseded.
    func latestEvidence(for revision: String) -> [EvidenceRecord] {
        var seen = Set<String>()
        return evidence(for: revision).filter { seen.insert($0.check).inserted }
    }

    func requirements(for part: String) -> [RequirementRecord] { requirementsByPart[part] ?? [] }
    func questions(for part: String) -> [QuestionRecord] { questionsByPart[part] ?? [] }

    func quotes(for part: PartRecord) -> [QuoteRecord] {
        if let indexed = partsByID[part.id], indexed.revisions == part.revisions {
            return quotesByPart[part.id] ?? []
        }
        let ids = Set(part.revisions)
        return quotes.filter { ids.contains($0.revision) }
    }

    func partID(forRevision revision: String) -> String? { revisions[revision]?.part }

    func partName(forRevision revision: String) -> String? {
        partID(forRevision: revision).flatMap { part($0)?.name }
    }
}

// MARK: - Reports stored as artifacts

struct InspectionReport: Sendable, Equatable {
    struct Feature: Identifiable, Sendable, Equatable {
        let id: String
        let kind: String
        let diameter: Double
        let length: Double?
        let through: Bool?
        let axisOrigin: [Double]
        let axisDirection: [Double]

        var title: String {
            if kind == "hole", let through { return through ? "Through hole" : "Blind hole" }
            return kind.capitalized
        }
    }

    struct ThinSection: Identifiable, Sendable, Equatable {
        let id: String
        let kind: String
        let thickness: Double
    }

    let valid: Bool
    let method: String
    let sourceUnit: String?
    let findings: [String]
    let volume: Double?
    let area: Double?
    let bboxMin: [Double]
    let bboxMax: [Double]
    let features: [Feature]
    let thinSections: [ThinSection]
    let crossCheckMethod: String?
    let differences: [String]

    init(json: JSON) {
        let primary = json["primary"] ?? json
        valid = primary["valid"]?.bool ?? primary["passed"]?.bool ?? false
        method = primary["method"]?.string ?? ""
        sourceUnit = primary["source_unit"]?.string
        findings = primary["findings"]?.strings ?? []
        let measurements = primary["measurements"]
        volume = measurements?["volume_mm3"]?.double
        area = measurements?["area_mm2"]?.double
        bboxMin = measurements?["bbox_min_mm"]?.doubles ?? []
        bboxMax = measurements?["bbox_max_mm"]?.doubles ?? []
        features = (primary["features"]?.array ?? []).map { feature in
            Feature(
                id: feature["id"]?.string ?? "", kind: feature["kind"]?.string ?? "feature",
                diameter: feature["diameter_mm"]?.double ?? 0, length: feature["length_mm"]?.double,
                through: feature["through"]?.bool, axisOrigin: feature["axis_origin_mm"]?.doubles ?? [],
                axisDirection: feature["axis_direction"]?.doubles ?? []
            )
        }
        thinSections = (primary["thin_sections"]?.array ?? []).map { section in
            ThinSection(
                id: section["id"]?.string ?? "", kind: section["kind"]?.string ?? "section",
                thickness: section["thickness_mm"]?.double ?? 0
            )
        }
        crossCheckMethod = json["second"]?["method"]?.string
        differences = (json["differences"]?.array ?? []).map { $0.string ?? $0.prettyText }
    }

    /// The X, Y and Z extents of the bounding box in millimetres.
    var size: [Double] {
        guard bboxMin.count == 3, bboxMax.count == 3 else { return [] }
        return (0..<3).map { bboxMax[$0] - bboxMin[$0] }
    }
}

struct DFMFinding: Identifiable, Sendable, Equatable {
    let id: String
    let profile: String
    let kind: String
    let location: String
    let reason: String
    let severity: String
    let raw: JSON

    init(profile: String, index: Int, json: JSON) {
        self.profile = profile
        id = "\(profile)#\(index)"
        kind = json["issue"]?["kind"]?.string ?? "issue"
        location = json["location"]?.string ?? ""
        reason = json["reason"]?.string ?? ""
        severity = json["severity"]?.string ?? "blocking"
        raw = json
    }
}

struct DFMReport: Sendable, Equatable {
    struct Profile: Identifiable, Sendable, Equatable {
        let id: String
        let capable: Bool
        let digest: String
        let findings: [DFMFinding]
    }

    let assumptions: [String]
    let profiles: [Profile]
    let shop: String
    /// What the check rested on: the inspection's evidence and the shop's price book, by digest.
    let inspection: String?
    let priceBook: String?

    init(json: JSON) {
        let report = json["report"] ?? json
        inspection = report["inspection"]?.string
        priceBook = report["price_book"]?.string
        assumptions = report["assumptions"]?.strings ?? []
        shop = report["shop"]?.string ?? ""
        profiles = (report["profiles"]?.object ?? [:]).map { name, value in
            Profile(
                id: name, capable: value["capable"]?.bool ?? false, digest: value["profile"]?.string ?? "",
                findings: (value["findings"]?.array ?? []).enumerated().map {
                    DFMFinding(profile: name, index: $0.offset, json: $0.element)
                }
            )
        }.sorted { $0.id < $1.id }
    }

    var capableProfiles: [String] { profiles.filter(\.capable).map(\.id) }
}

/// What to tell the person once an inspection or check they asked for has run. One that does not pass is
/// recorded and its command works, so the hub's verdict is read from the reply, never taken from success.
struct InspectionNotice: Sendable, Equatable {
    let passed: Bool
    let title: String
    let detail: String?

    private init(_ reply: Reply, passed done: String, failed: String, next: String? = nil) {
        passed = reply.checkPassed
        title = passed ? done : failed
        detail = passed ? next : (reply.findings.isEmpty ? reply.nextActions.first : reply.findings.joined(separator: " "))
    }

    /// A requirements check, in the hub's words: a part can hold a requirement it cannot check, which is
    /// neither met nor not met.
    static func requirementsChecked(_ reply: Reply) -> InspectionNotice {
        InspectionNotice(reply, passed: reply.summary, failed: reply.summary)
    }

    static func inspected(_ reply: Reply) -> InspectionNotice {
        InspectionNotice(reply, passed: "Inspection passed and recorded", failed: "The inspection did not pass")
    }

    static func crossChecked(_ reply: Reply) -> InspectionNotice {
        InspectionNotice(reply, passed: "Created a revision with the mesh, and the two methods agree",
                         failed: "Created a revision with the mesh, but the cross-check did not pass")
    }

    static func revised(_ revision: String, _ reply: Reply) -> InspectionNotice {
        InspectionNotice(reply, passed: "Created revision \(Format.short(revision))",
                         failed: "Created revision \(Format.short(revision)), but its inspection did not pass",
                         next: "Run the requirement and manufacturability checks on it before quoting.")
    }
}

/// Why a stored check no longer says how things stand, or nil while nothing it rested on has moved.
/// What a requirements check says about quoting the part. The hub cannot check a thread, a finish or a note: that
/// stops no quote, and the quote names each one.
enum RequirementsVerdict: Sendable, Equatable {
    case met
    /// Nothing stops a quote, and the hub could not check this many requirements.
    case notChecked(Int)
    case notMet

    /// `report` is the check's stored report. One from before it listed what stops a quote says only met or not met.
    init(passed: Bool, report: JSON?) {
        if passed {
            self = .met
        } else if report?["blockers"]?.array?.isEmpty == true {
            self = .notChecked(report?["counts"]?["not_checked"]?.int ?? 0)
        } else {
            self = .notMet
        }
    }

    var allowsQuote: Bool { self != .notMet }

    /// One sentence for people; nil when the check's own findings say it better.
    var text: String? {
        switch self {
        case .met: "This revision meets every confirmed requirement."
        case .notChecked(0): "The part has no requirements. A quote assumes standard shop tolerances and says so."
        case .notChecked(1): "Nothing stops a quote. The hub cannot check one requirement: the quote names it and does not price it."
        case .notChecked(let count): "Nothing stops a quote. The hub cannot check \(count) requirements: the quote names each and does not price it."
        case .notMet: nil
        }
    }
}

/// Evidence is never changed, so a check that passed still says so after a requirement, the shop or the
/// inspection has. The hub looks at the same things before it prices a part (`plan_quote` and
/// `current_dfm` in crates/harness-core/src/hub/shop_commands.rs).
enum StaleCheck {
    private static let inspectedAgain = "The revision was inspected again after this check."

    /// `inspection` is the evidence of the revision's latest inspection.
    static func requirements(report: JSON, requirements: [RequirementRecord], questions: [QuestionRecord],
                             inspection: String?) -> String? {
        if let used = report["inspection_evidence"]?.string, used != inspection { return inspectedAgain }
        var checked: [String: Bool] = [:]
        for outcome in report["outcomes"]?.array ?? [] {
            if let id = outcome["requirement"]?.string { checked[id] = outcome["confirmed"]?.bool ?? false }
        }
        var now: [String: Bool] = [:]
        for requirement in requirements { now[requirement.id] = requirement.isConfirmed }
        if checked != now {
            if now.allSatisfy({ checked[$0.key] == $0.value }) { return "A requirement was withdrawn after this check." }
            return checked.keys.allSatisfy({ now[$0] != nil }) ? "A requirement was added or confirmed after this check."
                : "Requirements were withdrawn, and added or confirmed, after this check."
        }
        let open = Set(questions.filter { $0.answer == nil }.map(\.id))
        if Set(report["open_questions"]?.strings ?? []) != open { return "A question was raised or answered after this check." }
        return nil
    }

    /// `profiles` and `priceBook` are the digests the shop holds now.
    static func manufacturability(report: DFMReport, inspection: String?, shop: String, profiles: [String: String],
                                  priceBook: String?) -> String? {
        if report.inspection != inspection { return inspectedAgain }
        if report.shop != shop { return "This check was made against shop \(report.shop)." }
        var checked: [String: String] = [:]
        for profile in report.profiles { checked[profile.id] = profile.digest }
        if checked != profiles || report.priceBook != priceBook {
            return "The shop's machines or price book changed after this check."
        }
        return nil
    }
}

struct DesignOption: Identifiable, Sendable, Equatable {
    let id: String
    let profile: String
    let reason: String
    let changeKind: String
    let change: JSON
    let before: PriceBreakdown?
    let after: PriceBreakdown?
    let afterProfile: String?
    let estimateLimits: [String]

    init(index: Int, json: JSON) {
        id = "option-\(index)"
        profile = json["profile"]?.string ?? ""
        reason = json["reason"]?.string ?? ""
        change = json["change"] ?? .null
        changeKind = change["kind"]?.string ?? "change"
        before = PriceBreakdown(json["before"])
        after = PriceBreakdown(json["after"])
        afterProfile = json["after_profile"]?.string
        estimateLimits = json["estimate_limits"]?.strings ?? []
    }

    /// A material change can be applied as a new revision without editing CAD.
    var proposedMaterial: String? { changeKind == "material" ? change["material"]?.string : nil }
}

// MARK: - Inspection characteristics

/// One measured characteristic, numbered to match the balloons on the drawing.
struct Characteristic: Identifiable, Sendable {
    /// `notChecked`: confirmed, but the latest requirements check gave no verdict on it.
    enum Status: Sendable { case met, notMet, notChecked, unconfirmed, reference }

    let id: String
    let balloon: String
    let title: String
    let detail: String?
    let featureID: String?
    /// The requirement's figures as stated, with their own unit.
    let stated: (nominal: Tolerance, upper: Tolerance, lower: Tolerance)?
    let measured: Double?
    let status: Status

    var nominalText: String { stated.map { $0.nominal.text } ?? "—" }

    var toleranceText: String {
        guard let stated else { return "—" }
        return Tolerance.band(upper: stated.upper, lower: stated.lower)
    }

    /// Where the measurement sits in its tolerance band, 0 at the lower limit and 1 at the upper,
    /// worked out in millimetres. Nil when there is no band or a unit is not known.
    var bandPosition: Double? {
        guard let stated, let measured, let nominal = stated.nominal.mm, let upper = stated.upper.mm,
              let lower = stated.lower.mm, upper - lower > 1e-12 else { return nil }
        return (measured - (nominal + lower)) / (upper - lower)
    }

    /// The lower and upper limits in millimetres; empty without a requirement, or with a unit that is not known.
    private var limitsMM: [Double] {
        guard let stated, let nominal = stated.nominal.mm, let upper = stated.upper.mm, let lower = stated.lower.mm else { return [] }
        return [nominal + lower, nominal + upper]
    }

    /// The measurement with its unit, such as "20.01 mm", with enough decimals to agree with the verdict beside it.
    var measuredText: String? {
        measured.map { "\(Format.measured($0, limits: limitsMM, decimals: 3)) mm" }
    }

    /// The same measurement in the unit the requirement is stated in, when that is not mm, such as "0.7878 in".
    var measuredAsStated: String? {
        guard let measured, let stated, stated.nominal.unit != "mm", !limitsMM.isEmpty,
              let scale = Tolerance.mmPerUnit(stated.nominal.unit) else { return nil }
        let decimals = [stated.nominal, stated.upper, stated.lower]
            .filter { $0.unit == stated.nominal.unit }.map { Format.decimals($0.value) }.max() ?? 0
        return "\(Format.measured(measured / scale, limits: limitsMM.map { $0 / scale }, decimals: decimals)) \(stated.nominal.unit)"
    }

    /// Builds the rows from the inspection, the part's requirements and the latest check outcomes.
    /// A feature gets one row per requirement on it, or one reference row when it has none.
    static func rows(inspection: InspectionReport, requirements: [RequirementRecord], outcomes: [JSON]) -> [Characteristic] {
        var diameterByFeature: [String: [RequirementRecord]] = [:]
        var lengthByFeature: [String: [RequirementRecord]] = [:]
        for req in requirements where req.kind == "dimension" {
            guard let featureID = req.feature else { continue }
            let measure = req.detail["measure"]?.string ?? "diameter"
            if measure == "diameter" {
                diameterByFeature[featureID, default: []].append(req)
            } else if measure == "length" {
                lengthByFeature[featureID, default: []].append(req)
            }
        }
        var outcomeByReq: [String: JSON] = Dictionary(minimumCapacity: outcomes.count)
        for outcome in outcomes {
            if let reqID = outcome["requirement"]?.string, outcomeByReq[reqID] == nil {
                outcomeByReq[reqID] = outcome
            }
        }
        var rows: [Characteristic] = []
        rows.reserveCapacity(inspection.features.count * 2 + 3)
        for (index, feature) in inspection.features.enumerated() {
            let number = "\(index + 1)"
            let diameter = diameterByFeature[feature.id] ?? []
            rows += group(number, "\(feature.title) ⌀", feature, measured: feature.diameter,
                          requirements: diameter, outcomeByReq: outcomeByReq)
            if let length = feature.length {
                let depth = lengthByFeature[feature.id] ?? []
                rows += group(number, feature.through == true ? "Bore length · through" : "Depth", feature,
                              measured: length, requirements: depth, outcomeByReq: outcomeByReq, suffix: "-depth")
            }
        }
        let size = inspection.size
        let names = ["Length X", "Width Y", "Thickness Z"]
        if size.count == 3 {
            for axis in 0..<3 {
                rows.append(Characteristic(
                    id: "envelope-\(axis)", balloon: "\(inspection.features.count + axis + 1)", title: names[axis],
                    detail: "Bounding box", featureID: nil, stated: nil, measured: size[axis], status: .reference
                ))
            }
        }
        return rows
    }

    private static func group(
        _ balloon: String, _ title: String, _ feature: InspectionReport.Feature, measured: Double,
        requirements: [RequirementRecord], outcomeByReq: [String: JSON], suffix: String = ""
    ) -> [Characteristic] {
        guard !requirements.isEmpty else {
            return [Characteristic(id: feature.id + suffix, balloon: balloon, title: title, detail: feature.id,
                                   featureID: feature.id, stated: nil, measured: measured, status: .reference)]
        }
        return requirements.map { requirement in
            let outcome = outcomeByReq[requirement.id]
            var detail = "“\(requirement.sourceText)” · \(requirement.isConfirmed ? "confirmed by \(requirement.confirmedBy ?? "")" : "not confirmed")"
            if requirement.isConfirmed, outcome?["status"]?.string != nil, outcome?["confirmed"]?.bool == false {
                detail += " · \(checkedEarlier)"
            }
            var stated: (Tolerance, Tolerance, Tolerance)?
            if let nominal = Tolerance(requirement.detail["nominal"]), let upper = Tolerance(requirement.detail["upper"]),
               let lower = Tolerance(requirement.detail["lower"]) {
                stated = (nominal, upper, lower)
            }
            return Characteristic(
                id: "\(feature.id)\(suffix)-\(requirement.id)", balloon: balloon, title: title, detail: detail,
                featureID: feature.id, stated: stated, measured: measured,
                status: status(of: requirement, outcome: outcome)
            )
        }
    }

    /// The same rule for the one outcome the hub holds for this requirement, if any. The hub's own
    /// status decides: met and not_met are shown as they are, whether the check ran before or after
    /// the requirement was confirmed. Without a verdict ("unchecked", or no outcome) a confirmed
    /// requirement is not checked and an unconfirmed one is unconfirmed.
    static func status(of requirement: RequirementRecord, outcome: JSON?) -> Status {
        switch outcome?["status"]?.string {
        case "met": return .met
        case "not_met": return .notMet
        default: return requirement.isConfirmed ? .notChecked : .unconfirmed
        }
    }

    /// Words for the outcome the hub holds for a confirmed requirement that was checked before it was confirmed.
    static let checkedEarlier = "checked before it was confirmed"

    /// The hub's detail line for the outcome, with a note when the check ran before the confirmation.
    static func verdictDetail(of requirement: RequirementRecord, outcome: JSON?) -> String? {
        guard let outcome else { return nil }
        let detail = outcome["detail"]?.string.flatMap { $0.isEmpty ? nil : $0 }
        guard requirement.isConfirmed, outcome["confirmed"]?.bool == false else { return detail }
        return [detail, checkedEarlier].compactMap { $0 }.joined(separator: " · ")
    }
}

/// What a person types to record a dimension. The numbers go to the hub exactly as
/// typed; only the sign is normalised (the lower deviation is sent negative).
struct DimensionDraft: Sendable, Equatable {
    var nominal = ""
    var upper = ""
    var lower = ""
    var unit = "mm"

    /// The digits of a typed decimal without its sign, such as "0.0015" from "-0.0015",
    /// or nil for anything else: no exponent, grouping, comma, "nan" or "inf".
    static func magnitude(_ text: String) -> String? {
        var typed = Substring(text.trimmingCharacters(in: .whitespaces))
        if let first = typed.first, "+-−".contains(first) { typed = typed.dropFirst() }
        guard Format.isPlainDecimal(typed) else { return nil }
        return String(typed)
    }

    private static func isZero(_ digits: String) -> Bool { digits.allSatisfy { $0 == "0" || $0 == "." } }

    /// The nominal size: unsigned, as typed.
    var nominalText: String? {
        let typed = nominal.trimmingCharacters(in: .whitespaces)
        guard !typed.hasPrefix("-"), !typed.hasPrefix("−"), let digits = Self.magnitude(typed) else { return nil }
        return "\(digits) \(unit)"
    }

    /// The upper deviation, signed as typed ("+" dropped); empty means zero.
    var upperText: String? {
        let typed = upper.trimmingCharacters(in: .whitespaces)
        if typed.isEmpty { return "0 \(unit)" }
        guard let digits = Self.magnitude(typed) else { return nil }
        let negative = (typed.hasPrefix("-") || typed.hasPrefix("−")) && !Self.isZero(digits)
        return "\(negative ? "-" : "")\(digits) \(unit)"
    }

    /// The lower deviation: below the nominal unless it is typed with an explicit "+", so "0.0015" and
    /// "-0.0015" both send "-0.0015" and "+0.0015" sends "0.0015".
    var lowerText: String? {
        let typed = lower.trimmingCharacters(in: .whitespaces)
        if typed.isEmpty { return "0 \(unit)" }
        guard let digits = Self.magnitude(typed) else { return nil }
        if Self.isZero(digits) { return "0 \(unit)" }
        return typed.hasPrefix("+") ? "\(digits) \(unit)" : "-\(digits) \(unit)"
    }

    /// The three lengths for `add-dimension`, or nil while one cannot be sent as typed.
    var arguments: (nominal: String, upper: String, lower: String)? {
        guard let nominalText, let upperText, let lowerText else { return nil }
        return (nominalText, upperText, lowerText)
    }

    /// What is wrong with what has been typed so far, in words.
    var problems: [String] {
        var found: [String] = []
        if !nominal.trimmingCharacters(in: .whitespaces).isEmpty && nominalText == nil {
            found.append("The nominal must be a number such as 20 or 0.7874, with a point for decimals.")
        }
        if upperText == nil || lowerText == nil {
            found.append("Each deviation must be a number such as 0.021, with a point for decimals.")
        }
        return found
    }

    /// What will be recorded, exactly as it will be sent: a lower deviation above the nominal says so.
    var preview: String {
        guard let arguments else { return "Enter a nominal size" }
        func isZero(_ text: String) -> Bool { Self.isZero(text.split(separator: " ").first.map(String.init) ?? "") }
        func shown(_ text: String, zero: String) -> String {
            if text.hasPrefix("-") { return "−" + text.dropFirst() }
            return (isZero(text) ? zero : "+") + text
        }
        let above = !arguments.lower.hasPrefix("-") && !isZero(arguments.lower)
        return "RECORDS \(arguments.nominal)  \(shown(arguments.upper, zero: "+"))  \(shown(arguments.lower, zero: "−"))"
            + (above ? " (above the nominal)" : "")
    }

    /// Fills the nominal from the chosen feature's size until the person has typed one. With no size
    /// to offer (whole part, or a feature without that measure) a prefilled value is cleared, not kept.
    mutating func prefillNominal(mm: Double?, edited: Bool) {
        guard !edited else { return }
        nominal = mm.map(prefill(mm:)) ?? ""
    }

    /// A measured size in millimetres written in this draft's unit, in full, for a field.
    func prefill(mm: Double) -> String {
        guard let per = Tolerance.mmPerUnit(unit), per > 0 else { return "" }
        return Format.exact(mm / per)
    }
}

// MARK: - Drawings

/// The harness's SVG render (top, front, right and isometric views in four
/// quadrants), parsed into line sets so the app can draw them in its own style.
struct Drawing: Sendable, Equatable {
    enum View: Int, CaseIterable, Identifiable, Sendable {
        case top, front, right, iso

        var id: Int { rawValue }

        var title: String {
            switch self {
            case .top: "TOP"
            case .front: "FRONT"
            case .right: "RIGHT"
            case .iso: "ISO"
            }
        }

        var axes: String {
            switch self {
            case .top: "X → · Y ↑"
            case .front: "X → · Z ↑"
            case .right: "Y → · Z ↑"
            case .iso: "ISOMETRIC"
            }
        }

        /// Model axes along the view's right and up directions, for orthographic views.
        var modelAxes: (right: Int, up: Int, normal: Int)? {
            switch self {
            case .top: (0, 1, 2)
            case .front: (0, 2, 1)
            case .right: (1, 2, 0)
            case .iso: nil
            }
        }
    }

    struct Lines: Sendable, Equatable {
        let renderID = UUID()
        var polylines: [[CGPoint]] = []
        var bounds = CGRect.null

        static func == (lhs: Lines, rhs: Lines) -> Bool {
            lhs.polylines == rhs.polylines && lhs.bounds == rhs.bounds
        }
    }

    private(set) var views: [Lines] = (0..<4).map { _ in Lines() }

    var isEmpty: Bool { views.allSatisfy { $0.polylines.isEmpty } }

    init(svg data: Data) {
        let text = String(decoding: data, as: UTF8.self)
        let cell: CGFloat = 400
        var minX: [CGFloat] = [ .infinity, .infinity, .infinity, .infinity ]
        var minY: [CGFloat] = [ .infinity, .infinity, .infinity, .infinity ]
        var maxX: [CGFloat] = [ -.infinity, -.infinity, -.infinity, -.infinity ]
        var maxY: [CGFloat] = [ -.infinity, -.infinity, -.infinity, -.infinity ]
        var cursor = text.startIndex
        while let start = text.range(of: "points=\"", range: cursor..<text.endIndex),
              let end = text.range(of: "\"", range: start.upperBound..<text.endIndex) {
            cursor = end.upperBound
            var points: [CGPoint] = []
            for pair in text[start.upperBound..<end.lowerBound].split(separator: " ") {
                guard let comma = pair.firstIndex(of: ",") else { continue }
                let rest = pair[pair.index(after: comma)...]
                guard rest.firstIndex(of: ",") == nil,
                      let x = Double(pair[..<comma]), let y = Double(rest) else { continue }
                points.append(CGPoint(x: x, y: y))
            }
            guard let first = points.first, points.count > 1 else { continue }
            let column = first.x >= cell ? 1 : 0
            let row = first.y >= cell ? 1 : 0
            let index = row * 2 + column
            let ox = CGFloat(column) * cell
            let oy = CGFloat(row) * cell
            var local: [CGPoint] = []
            local.reserveCapacity(points.count)
            for p in points {
                local.append(CGPoint(x: p.x - ox, y: p.y - oy))
            }
            if local.count == 2, local[0] == local[1] { continue }
            views[index].polylines.append(local)
            var loX = minX[index], loY = minY[index], hiX = maxX[index], hiY = maxY[index]
            for point in local {
                if point.x < loX { loX = point.x }
                if point.x > hiX { hiX = point.x }
                if point.y < loY { loY = point.y }
                if point.y > hiY { hiY = point.y }
            }
            minX[index] = loX
            minY[index] = loY
            maxX[index] = hiX
            maxY[index] = hiY
        }
        for i in 0..<4 where !views[i].polylines.isEmpty {
            views[i].bounds = CGRect(x: minX[i], y: minY[i], width: maxX[i] - minX[i], height: maxY[i] - minY[i])
        }
    }

    func lines(_ view: View) -> Lines { views[view.rawValue] }
}

// MARK: - Drawing sheet layout

/// How the drawing sheet splits its left column between the top view and the front view.
enum SheetLayout {
    /// Row heights that let the top and front views share one scale, as large as the height allows:
    /// each row keeps `inset` above and below its drawing, and the rest of the height is shared in
    /// proportion to the two views' heights. Falls back to 64% and 36% when a view has no extent.
    static func rows(height: Double, topHeight: Double, frontHeight: Double, inset: Double) -> (top: Double, front: Double) {
        let drawn = height - 4 * inset
        let total = topHeight + frontHeight
        guard drawn > 0, total > 0, topHeight >= 0, frontHeight >= 0 else { return (height * 0.64, height * 0.36) }
        return (2 * inset + drawn * topHeight / total, 2 * inset + drawn * frontHeight / total)
    }

    /// The scale that fits a drawing of the given extent into a view, keeping `inset` on every side.
    /// The app's drawing canvas uses this same function.
    static func fitScale(extentWidth: Double, extentHeight: Double, width: Double, height: Double, inset: Double) -> Double {
        max(0.01, min((width - inset * 2) / max(extentWidth, 1), (height - inset * 2) / max(extentHeight, 1)))
    }
}

// MARK: - Theme colours

/// The sRGB colours a theme draws text, backgrounds, accents, statuses and chart series
/// with, as hex. `ThemeSpec` builds its colours from these, so the smoke test checks the
/// values the app draws with.
struct ThemeInk: Sendable {
    let canvas, sidebar, card, raised, well: UInt32
    let text, secondary, tertiary: UInt32
    let inverse, onInverse: UInt32
    let positive, warning, critical: UInt32
    let accent, onAccent, primary, onPrimary: UInt32
    /// One colour per Activity chart category (design, evidence, requirements, quotes, shop, other).
    let series: [UInt32]
    /// The card's opacity over the canvas: Field console's panels are glass.
    var cardOpacity = 1.0

    /// The card as it looks over the canvas.
    var shownCard: UInt32 { ColorMath.over(card, opacity: cardOpacity, on: canvas) }
}

enum ThemeInks {
    /// Sober categorical tones for light grounds: slate, teal, ochre, plum, olive, warm grey.
    static let lightSeries: [UInt32] = [0x2E5A9C, 0x2F7D72, 0xA5701C, 0x7D4F8A, 0x6E6A64]
    /// The same tones lifted for dark grounds.
    static let darkSeries: [UInt32] = [0x84A7E0, 0x67B8AC, 0xD9A95A, 0xB792C4, 0xA7A29B]

    static let studioLight = ThemeInk(
        canvas: 0xF5F5F3, sidebar: 0xFBFBFA, card: 0xFFFFFF, raised: 0xF2F2EF, well: 0xF7F7F5,
        text: 0x16181D, secondary: 0x5E636B, tertiary: 0x686D75, inverse: 0x16181D, onInverse: 0xFFFFFF,
        positive: 0x1F7A4D, warning: 0xB4580A, critical: 0xC2362B,
        accent: 0x2459D6, onAccent: 0xFFFFFF, primary: 0x16181D, onPrimary: 0xFFFFFF, series: lightSeries
    )
    static let studioDark = ThemeInk(
        canvas: 0x111214, sidebar: 0x0D0E10, card: 0x17181B, raised: 0x1F2125, well: 0x131417,
        text: 0xECEDEF, secondary: 0x9EA3AB, tertiary: 0x8A8F97, inverse: 0xECEDEF, onInverse: 0x111214,
        positive: 0x52B788, warning: 0xE39A4B, critical: 0xE8716A,
        accent: 0x7AA2FF, onAccent: 0x0D1530, primary: 0xECEDEF, onPrimary: 0x111214, series: darkSeries
    )
    static let drawing = ThemeInk(
        canvas: 0xF4F3EF, sidebar: 0xFFFFFF, card: 0xFFFFFF, raised: 0xF4F3EF, well: 0xFAFAF7,
        text: 0x111111, secondary: 0x4A4A45, tertiary: 0x5F5F5A, inverse: 0x111111, onInverse: 0xFFFFFF,
        positive: 0x2F6B3A, warning: 0xC2410C, critical: 0xB91C1C,
        accent: 0xC2410C, onAccent: 0xFFFFFF, primary: 0x111111, onPrimary: 0xFFFFFF, series: lightSeries
    )
    static let workstation = ThemeInk(
        canvas: 0x26282C, sidebar: 0x2B2D31, card: 0x2B2D31, raised: 0x34373C, well: 0x1F2124,
        text: 0xE6E8EB, secondary: 0xA3A8AF, tertiary: 0x9DA2AA, inverse: 0xE6E8EB, onInverse: 0x1F2124,
        positive: 0x6DB47E, warning: 0xD49A45, critical: 0xE0726B,
        accent: 0x5B9BFF, onAccent: 0x1F2124, primary: 0x3D6FD1, onPrimary: 0xFFFFFF, series: darkSeries
    )
    static let report = ThemeInk(
        canvas: 0xEEF1F4, sidebar: 0xFFFFFF, card: 0xFFFFFF, raised: 0xF6F8FA, well: 0xF6F8FA,
        text: 0x0B1220, secondary: 0x4B5563, tertiary: 0x5B6472, inverse: 0x0B1220, onInverse: 0xFFFFFF,
        positive: 0x1E6B45, warning: 0xB45309, critical: 0xB42318,
        accent: 0x1F3A5F, onAccent: 0xFFFFFF, primary: 0x1F3A5F, onPrimary: 0xFFFFFF, series: lightSeries
    )
    static let field = ThemeInk(
        canvas: 0x121412, sidebar: 0x121412, card: 0x1E201E, raised: 0x2A2D29, well: 0x191B19,
        text: 0xEEF0EA, secondary: 0xA4A9A0, tertiary: 0x939890, inverse: 0xEEF0EA, onInverse: 0x151714,
        positive: 0xD9EF7E, warning: 0xE09A5A, critical: 0xE87A68,
        accent: 0xD9EF7E, onAccent: 0x151714, primary: 0xD9EF7E, onPrimary: 0x151714, series: darkSeries,
        cardOpacity: 0.78
    )
    static let watch = ThemeInk(
        canvas: 0x070707, sidebar: 0x0F0F0E, card: 0x0F0F0E, raised: 0x1C1C1A, well: 0x050505,
        text: 0xE9E8E3, secondary: 0x9A9A95, tertiary: 0x8C8C88, inverse: 0xE9E8E3, onInverse: 0x070707,
        positive: 0xE9E8E3, warning: 0xFFB37A, critical: 0xFF5A1F,
        accent: 0xFF5A1F, onAccent: 0x140A05, primary: 0xFF5A1F, onPrimary: 0x140A05, series: darkSeries
    )

    /// Every theme and appearance, by name.
    static let all: [(name: String, ink: ThemeInk)] = [
        ("Studio light", studioLight), ("Studio dark", studioDark), ("Drawing sheet", drawing),
        ("Workstation", workstation), ("Inspection report", report), ("Field console", field), ("Watch station", watch)
    ]
}

/// Contrast and colour difference of sRGB hex colours, as WCAG 2 and CIE 1976 define them.
enum ColorMath {
    private static func channels(_ hex: UInt32) -> [Double] {
        [Double((hex >> 16) & 0xFF), Double((hex >> 8) & 0xFF), Double(hex & 0xFF)].map { $0 / 255 }
    }

    private static func linear(_ value: Double) -> Double {
        value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
    }

    static func luminance(_ hex: UInt32) -> Double {
        let rgb = channels(hex).map(linear)
        return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
    }

    /// The WCAG contrast ratio, from 1 to 21.
    static func contrast(_ first: UInt32, _ second: UInt32) -> Double {
        let (a, b) = (luminance(first), luminance(second))
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    private static func lab(_ hex: UInt32) -> [Double] {
        let rgb = channels(hex).map(linear)
        let x = (0.4124 * rgb[0] + 0.3576 * rgb[1] + 0.1805 * rgb[2]) / 0.95047
        let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
        let z = (0.0193 * rgb[0] + 0.1192 * rgb[1] + 0.9505 * rgb[2]) / 1.08883
        func f(_ t: Double) -> Double { t > 0.008856 ? cbrt(t) : 7.787 * t + 16 / 116 }
        return [116 * f(y) - 16, 500 * (f(x) - f(y)), 200 * (f(y) - f(z))]
    }

    /// The CIE 1976 colour difference; about 2 is just noticeable, 20 and more is plainly distinct.
    static func deltaE(_ first: UInt32, _ second: UInt32) -> Double {
        let (a, b) = (lab(first), lab(second))
        return sqrt(zip(a, b).map { ($0 - $1) * ($0 - $1) }.reduce(0, +))
    }

    /// A colour at some opacity laid over another, as it shows.
    static func over(_ top: UInt32, opacity: Double, on bottom: UInt32) -> UInt32 {
        guard opacity < 1 else { return top }
        let mixed = zip(channels(top), channels(bottom)).map { UInt32((($0 * opacity + $1 * (1 - opacity)) * 255).rounded()) }
        return mixed[0] << 16 | mixed[1] << 8 | mixed[2]
    }
}

// MARK: - Shop declarations

/// The fields of a declared record that the app has no editor for. A declaration replaces the
/// whole record, so a revision that left them out would delete them: they are read, carried
/// through the editor and written back as the shop holds them.
enum KeptFields {
    private struct Name: CodingKey {
        let stringValue: String
        let intValue: Int? = nil
        init(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { return nil }
    }

    static func read<Known: CodingKey & CaseIterable>(_ decoder: Decoder, besides known: Known.Type) throws -> [String: JSON] {
        let names = Set(known.allCases.map(\.stringValue))
        let container = try decoder.container(keyedBy: Name.self)
        var kept: [String: JSON] = [:]
        for key in container.allKeys where !names.contains(key.stringValue) {
            kept[key.stringValue] = try container.decode(JSON.self, forKey: key)
        }
        return kept
    }

    static func write(_ kept: [String: JSON], to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: Name.self)
        for (name, value) in kept { try container.encode(value, forKey: Name(stringValue: name)) }
    }

    /// The kept fields for a person to read, such as "Min wall thickness mm: 2" and "Lead time".
    static func text(_ kept: [String: JSON]) -> [String] {
        kept.sorted { $0.key < $1.key }.map { name, value in
            let words = name.replacingOccurrences(of: "_", with: " ")
            let title = words.prefix(1).uppercased() + words.dropFirst()
            if let number = value.double { return "\(title): \(Format.exact(number))" }
            if let text = value.string { return "\(title): \(text)" }
            return title
        }
    }
}

struct MachineProfile: Identifiable, Sendable, Equatable {
    struct Tool: Sendable, Equatable {
        var diameter_mm: Double
        var reach_mm: Double
        var kept: [String: JSON] = [:]
    }

    var name: String
    var travel_mm: [Double]
    var materials: [String]
    var tools: [Tool]
    /// Declared fields the app has no editor for (`KeptFields`).
    var kept: [String: JSON] = [:]

    var id: String { name }
}

extension MachineProfile: Codable {
    private enum Field: String, CodingKey, CaseIterable { case name, travel_mm, materials, tools }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        name = try fields.decode(String.self, forKey: .name)
        travel_mm = try fields.decode([Double].self, forKey: .travel_mm)
        materials = try fields.decode([String].self, forKey: .materials)
        tools = try fields.decode([Tool].self, forKey: .tools)
        kept = try KeptFields.read(decoder, besides: Field.self)
    }

    func encode(to encoder: Encoder) throws {
        try KeptFields.write(kept, to: encoder)
        var fields = encoder.container(keyedBy: Field.self)
        try fields.encode(name, forKey: .name)
        try fields.encode(travel_mm, forKey: .travel_mm)
        try fields.encode(materials, forKey: .materials)
        try fields.encode(tools, forKey: .tools)
    }
}

extension MachineProfile.Tool: Codable {
    private enum Field: String, CodingKey, CaseIterable { case diameter_mm, reach_mm }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        diameter_mm = try fields.decode(Double.self, forKey: .diameter_mm)
        reach_mm = try fields.decode(Double.self, forKey: .reach_mm)
        kept = try KeptFields.read(decoder, besides: Field.self)
    }

    func encode(to encoder: Encoder) throws {
        try KeptFields.write(kept, to: encoder)
        var fields = encoder.container(keyedBy: Field.self)
        try fields.encode(diameter_mm, forKey: .diameter_mm)
        try fields.encode(reach_mm, forKey: .reach_mm)
    }
}

struct PriceBook: Sendable, Equatable {
    struct Material: Sendable, Equatable {
        var density_kg_m3: Double
        var price_per_kg_cents: Int
        var removal_rate_mm3_min: Double
        var kept: [String: JSON] = [:]
    }

    var materials: [String: Material]
    var machine_rate_cents_per_hour: [String: Int]
    var setup_cents: Int
    var per_hole_minutes: Double
    var stock_allowance_mm_per_side: Double
    var gst_basis_points: Int
    var validity_days: Int
    /// Declared fields the app has no editor for (`KeptFields`).
    var kept: [String: JSON] = [:]
}

extension PriceBook: Codable {
    private enum Field: String, CodingKey, CaseIterable {
        case materials, machine_rate_cents_per_hour, setup_cents, per_hole_minutes
        case stock_allowance_mm_per_side, gst_basis_points, validity_days
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        materials = try fields.decode([String: Material].self, forKey: .materials)
        machine_rate_cents_per_hour = try fields.decode([String: Int].self, forKey: .machine_rate_cents_per_hour)
        setup_cents = try fields.decode(Int.self, forKey: .setup_cents)
        per_hole_minutes = try fields.decode(Double.self, forKey: .per_hole_minutes)
        stock_allowance_mm_per_side = try fields.decode(Double.self, forKey: .stock_allowance_mm_per_side)
        gst_basis_points = try fields.decode(Int.self, forKey: .gst_basis_points)
        validity_days = try fields.decode(Int.self, forKey: .validity_days)
        kept = try KeptFields.read(decoder, besides: Field.self)
    }

    func encode(to encoder: Encoder) throws {
        try KeptFields.write(kept, to: encoder)
        var fields = encoder.container(keyedBy: Field.self)
        try fields.encode(materials, forKey: .materials)
        try fields.encode(machine_rate_cents_per_hour, forKey: .machine_rate_cents_per_hour)
        try fields.encode(setup_cents, forKey: .setup_cents)
        try fields.encode(per_hole_minutes, forKey: .per_hole_minutes)
        try fields.encode(stock_allowance_mm_per_side, forKey: .stock_allowance_mm_per_side)
        try fields.encode(gst_basis_points, forKey: .gst_basis_points)
        try fields.encode(validity_days, forKey: .validity_days)
    }
}

extension PriceBook.Material: Codable {
    private enum Field: String, CodingKey, CaseIterable { case density_kg_m3, price_per_kg_cents, removal_rate_mm3_min }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: Field.self)
        density_kg_m3 = try fields.decode(Double.self, forKey: .density_kg_m3)
        price_per_kg_cents = try fields.decode(Int.self, forKey: .price_per_kg_cents)
        removal_rate_mm3_min = try fields.decode(Double.self, forKey: .removal_rate_mm3_min)
        kept = try KeptFields.read(decoder, besides: Field.self)
    }

    func encode(to encoder: Encoder) throws {
        try KeptFields.write(kept, to: encoder)
        var fields = encoder.container(keyedBy: Field.self)
        try fields.encode(density_kg_m3, forKey: .density_kg_m3)
        try fields.encode(price_per_kg_cents, forKey: .price_per_kg_cents)
        try fields.encode(removal_rate_mm3_min, forKey: .removal_rate_mm3_min)
    }
}

// MARK: - Shop declaration drafts

/// What a declaration may replace. It replaces the whole record, so one that began from an older
/// record would undo what somebody else declared since, and say nothing. The app asks what is declared
/// now before it sends one. The hub is not told which record the form began from, so another writer can
/// still land between that question and the declaration.
enum DeclarationBasis {
    /// Refuses a declaration that began from `started` when `now` is what is declared. Nil is no record.
    static func check<Record: Equatable>(_ record: String, started: Record?, now: Record?) throws {
        guard started != now else { return }
        throw HarnessError.refused(
            summary: started == nil ? "\(record) is already declared." : "\(record) was declared again while this form was open.",
            hint: "Nothing was sent. Keep a note of what you typed, close this form, and start again from what is declared now.",
            findings: [])
    }
}

/// What a person types to declare or revise a machine. Fields are written in full in
/// POSIX form, and everything the hub would refuse is refused here, with a reason.
struct ProfileDraft: Identifiable, Sendable {
    struct ToolRow: Identifiable, Sendable {
        let id = UUID()
        var diameter = ""
        var reach = ""
        var kept: [String: JSON] = [:]
    }

    let id = UUID()
    var name = ""
    var x = "", y = "", z = ""
    var materials = ""
    var tools: [ToolRow] = [ToolRow()]
    /// The declared name a revision keeps, exactly as the hub holds it.
    private(set) var originalName: String?
    /// The digest of the declaration a revision began from.
    private(set) var basedOn: String?
    /// The declared fields a revision keeps because the form does not show them.
    private(set) var kept: [String: JSON] = [:]

    var isRevision: Bool { originalName != nil }

    init() {}

    init(profile: MachineProfile, digest: String? = nil) {
        name = profile.name
        basedOn = digest
        originalName = profile.name
        kept = profile.kept
        if profile.travel_mm.count == 3 {
            x = Format.exact(profile.travel_mm[0]); y = Format.exact(profile.travel_mm[1]); z = Format.exact(profile.travel_mm[2])
        }
        materials = profile.materials.joined(separator: ", ")
        tools = profile.tools.map { ToolRow(diameter: Format.exact($0.diameter_mm), reach: Format.exact($0.reach_mm), kept: $0.kept) }
    }

    /// A new machine's name as typed, trimmed; a revision's name unchanged.
    private var declaredName: String { originalName ?? name.trimmingCharacters(in: .whitespaces) }

    private var travel: [Double]? {
        let values = [x, y, z].compactMap(Format.decimal)
        return values.count == 3 && values.allSatisfy({ $0 > 0 }) ? values : nil
    }

    private var materialList: [String] {
        materials.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    /// Every filled tool row, or nil when a row is half filled or not a positive size. Blank rows are left out.
    private var toolList: [MachineProfile.Tool]? {
        var list: [MachineProfile.Tool] = []
        for row in tools {
            let blank = row.diameter.trimmingCharacters(in: .whitespaces).isEmpty && row.reach.trimmingCharacters(in: .whitespaces).isEmpty
            if blank { continue }
            guard let diameter = Format.decimal(row.diameter), let reach = Format.decimal(row.reach),
                  diameter > 0, reach > 0 else { return nil }
            list.append(MachineProfile.Tool(diameter_mm: diameter, reach_mm: reach, kept: row.kept))
        }
        return list
    }

    /// What the hub would refuse, in words (`MachineProfile::validate`).
    var problems: [String] {
        var found: [String] = []
        if declaredName.isEmpty { found.append("Give the machine a name.") }
        if travel == nil { found.append("Travel must be three numbers above zero, in mm, with a point for decimals.") }
        if materialList.isEmpty { found.append("Name at least one material the machine is set up to cut.") }
        if let tools = toolList {
            if tools.isEmpty { found.append("Declare at least one tool.") }
        } else {
            found.append("Each tool needs a diameter and a reach above zero, in mm. Fill in or remove a half-filled row.")
        }
        return found
    }

    var profile: MachineProfile? {
        guard problems.isEmpty, let travel, let tools = toolList else { return nil }
        return MachineProfile(name: declaredName, travel_mm: travel, materials: materialList, tools: tools, kept: kept)
    }
}

/// What a person types to declare or revise the price book. NZD, ex GST.
struct BookDraft: Identifiable, Sendable {
    struct MaterialRow: Identifiable, Sendable {
        let id = UUID()
        var name = ""
        var density = ""
        var pricePerKg = ""
        var removalRate = ""
        var kept: [String: JSON] = [:]

        var isBlank: Bool { [name, density, pricePerKg, removalRate].allSatisfy { $0.trimmingCharacters(in: .whitespaces).isEmpty } }
    }

    struct RateRow: Identifiable, Sendable {
        let id = UUID()
        var profile = ""
        var hourly = ""
    }

    let id = UUID()
    var materials: [MaterialRow] = [MaterialRow()]
    var rates: [RateRow] = []
    var setup = ""
    var perHole = ""
    var allowance = ""
    var gstPercent = "15"
    var validity = "14"
    /// True when it starts from a declared price book; the example numbers are only for a first one.
    private(set) var isRevision = false
    /// The digest of the price book it began from.
    private(set) var basedOn: String?
    /// The declared fields a revision keeps because the form does not show them.
    private(set) var kept: [String: JSON] = [:]

    init(book: PriceBook?, digest: String? = nil, profiles: [String]) {
        isRevision = book != nil
        if isRevision { basedOn = digest }
        if let book {
            kept = book.kept
            materials = book.materials.keys.sorted().compactMap { name in
                book.materials[name].map {
                    MaterialRow(name: name, density: Format.exact($0.density_kg_m3),
                                pricePerKg: Format.money(cents: $0.price_per_kg_cents), removalRate: Format.exact($0.removal_rate_mm3_min),
                                kept: $0.kept)
                }
            }
            setup = Format.money(cents: book.setup_cents)
            perHole = Format.exact(book.per_hole_minutes)
            allowance = Format.exact(book.stock_allowance_mm_per_side)
            gstPercent = Format.percentText(basisPoints: book.gst_basis_points)
            validity = "\(book.validity_days)"
        }
        let names = Set(profiles).union(book.map { Array($0.machine_rate_cents_per_hour.keys) } ?? [])
        rates = names.sorted().map { RateRow(profile: $0, hourly: book?.machine_rate_cents_per_hour[$0].map(Format.money(cents:)) ?? "") }
        if materials.isEmpty { materials = [MaterialRow()] }
    }

    /// A figure the hub keeps to six decimals (`shop.rs` `micro`): zero or more and small enough to hold.
    private static func holdsInMicro(_ value: Double) -> Bool { value >= 0 && (value * 1_000_000).rounded() < Double(UInt64.max) }

    private static let moneyProblem = "Amounts are dollars and cents, such as 12.50, with no commas."

    /// The book and what the hub would refuse in it, in words (`PriceBook::validate`).
    private var checked: (book: PriceBook?, problems: [String]) {
        var found: [String] = []
        func add(_ text: String) { if !found.contains(text) { found.append(text) } }
        var materialMap: [String: PriceBook.Material] = [:]
        for row in materials where !row.isBlank {
            let name = row.name.trimmingCharacters(in: .whitespaces)
            if name.isEmpty { add("Give every material row a name, or remove the row.") }
            if materialMap[name] != nil { add("Name each material once.") }
            let price = Format.cents(fromMoneyText: row.pricePerKg)
            if price == nil { add(Self.moneyProblem) }
            guard let density = Format.decimal(row.density), let rate = Format.decimal(row.removalRate),
                  Self.holdsInMicro(density), Self.holdsInMicro(rate),
                  (density * 1_000_000).rounded() > 0, (rate * 1_000_000).rounded() > 0 else {
                add("Density and removal rate must be numbers above zero (to six decimals), with a point for decimals.")
                continue
            }
            if let price, !name.isEmpty {
                materialMap[name] = PriceBook.Material(density_kg_m3: density, price_per_kg_cents: price,
                                                               removal_rate_mm3_min: rate, kept: row.kept)
            }
        }
        if materials.allSatisfy(\.isBlank) { add("Price at least one material.") }
        var rateMap: [String: Int] = [:]
        for row in rates where !row.hourly.trimmingCharacters(in: .whitespaces).isEmpty {
            if let value = Format.cents(fromMoneyText: row.hourly) { rateMap[row.profile] = value } else { add(Self.moneyProblem) }
        }
        if rates.isEmpty {
            add("Declare a machine first: the price book needs an hourly rate for at least one machine.")
        } else if rates.allSatisfy({ $0.hourly.trimmingCharacters(in: .whitespaces).isEmpty }) {
            add("Give at least one machine an hourly rate.")
        }
        let setupCents = Format.cents(fromMoneyText: setup)
        if setupCents == nil { add(Self.moneyProblem) }
        let perHoleMinutes = Format.decimal(perHole).flatMap { Self.holdsInMicro($0) ? $0 : nil }
        if perHoleMinutes == nil { add("Time per hole must be a number of minutes, zero or more.") }
        let allowanceMM = Format.decimal(allowance)
        if allowanceMM == nil { add("Stock allowance must be a number of mm per side, zero or more.") }
        let gst = Format.basisPoints(fromPercent: gstPercent)
        if gst == nil { add("GST must be a percentage from 0 to 100, such as 15.") }
        let days = OfferDraft.leadDays(validity).flatMap { $0 > 0 ? $0 : nil }
        if days == nil { add("Quote validity must be a whole number of days above zero.") }
        guard found.isEmpty, let setupCents, let perHoleMinutes, let allowanceMM, let gst, let days else { return (nil, found) }
        return (PriceBook(materials: materialMap, machine_rate_cents_per_hour: rateMap, setup_cents: setupCents,
                          per_hole_minutes: perHoleMinutes, stock_allowance_mm_per_side: allowanceMM,
                          gst_basis_points: gst, validity_days: days, kept: kept), [])
    }

    var problems: [String] { checked.problems }
    var book: PriceBook? { checked.book }
}

// MARK: - The event log

struct LedgerEvent: Identifiable, Sendable, Equatable {
    let seq: Int
    let date: Date
    let actor: String
    let type: String
    let digest: String
    /// The digest of the entry before this one, as the hub chains them.
    let prev: String
    let kind: JSON
    /// The digest of the key that signed this entry, when its person has one (decision 0004).
    let signedBy: String?
    /// For a later entry of one act: the entry whose signature covers it.
    let signedWith: Int?

    var id: Int { seq }

    init?(line: Data) {
        guard let json = try? JSON.parse(line), let seq = json["seq"]?.int else { return nil }
        self.seq = seq
        date = Date(timeIntervalSince1970: (json["at_ms"]?.double ?? 0) / 1000)
        actor = json["actor"]?.string ?? ""
        kind = json["kind"] ?? .null
        type = kind["type"]?.string ?? "event"
        digest = json["digest"]?.string ?? ""
        prev = json["prev"]?.string ?? ""
        signedBy = json["signed"]?["key"]?.string
        signedWith = json["signed"]?["with"]?.int
    }

    var category: Category {
        switch type {
        case "part_created", "revision_created", "artifact_added": .design
        case "evidence_recorded": .evidence
        case "requirement_added", "requirement_confirmed", "question_answered", "question_raised": .requirements
        case "quote_recorded": .commercial
        case "product": .design
        case "job": kind["record"]?["kind"]?.string == "job_imported" ? .design : .evidence
        default: .other
        }
    }

    enum Category: String, CaseIterable, Sendable {
        case design = "Design", evidence = "Evidence", requirements = "Requirements"
        case commercial = "Quotes", other = "Other"
    }

    /// A short human sentence describing the event.
    var title: String {
        switch type {
        case "part_created": return "Created part \(kind["name"]?.string ?? kind["part"]?.string ?? "")"
        case "artifact_added": return "Stored \(kind["name"]?.string ?? "a file")"
        case "revision_created": return "New revision of \(kind["content"]?["part"]?.string ?? "a part")"
        case "evidence_recorded":
            let content = kind["content"] ?? .null
            let check = content["check"]?.string ?? "check"
            let passed = content["passed"]?.bool ?? false
            let name = EvidenceRecord(
                id: "", revision: "", check: check, passed: passed, findings: [], report: nil
            ).checkTitle
            return "\(name) \(passed ? "passed" : "did not pass")"
        case "requirement_added": return "Recorded a requirement on \(kind["content"]?["part"]?.string ?? "a part")"
        case "requirement_confirmed": return "Confirmed a requirement"
        case "quote_recorded": return "Recorded a quote on \(kind["content"]?["profile_name"]?.string ?? "the shop")"
        case "product": return productTitle
        case "job": return jobTitle
        case "person_key":
            let record = kind["record"] ?? .null
            let person = record["person"]?.string ?? ""
            let key = Format.short(record["key"]?.string ?? "")
            return record["kind"]?.string == "revoked" ? "Revoked \(person)'s signing key \(key)"
                : "Registered signing key \(key) for \(person)"
        default: return type.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    /// Job events carry their kind one level down; a result names its job in its content.
    private var jobTitle: String {
        let record = kind["record"] ?? .null
        let job = record["job"]?.string ?? record["content"]?["job"]?.string
        switch record["kind"]?.string {
        case "job_imported": return "Imported job \(job ?? "")"
        case "job_pipeline_recorded": return "Ran job \(job ?? "")"
        case "job_pipeline_rechecked":
            return "Rechecked job result \(Format.short(record["result"]?.string ?? "")): \(record["agreed"]?.bool == true ? "every digest agreed" : "a digest differed")"
        case "job_finding_accepted":
            return "Accepted finding \(Format.short(record["finding"]?.string ?? "")) of job result \(Format.short(record["result"]?.string ?? ""))"
        case "job_approved": return "Approved job result \(Format.short(record["result"]?.string ?? "")) for release"
        case "job_approval_withdrawn":
            return "Took back the approval of job result \(Format.short(record["result"]?.string ?? ""))"
        case "job_qualification_recorded":
            return "Recorded qualification step \(record["step"]?.int.map(String.init) ?? "") for shop machine \(record["key"]?["machine"]?.string ?? "")"
        case "job_qualification_exported":
            return "Saved the program of job result \(Format.short(record["result"]?.string ?? "")) for qualification step \(record["step"]?.int.map(String.init) ?? "") only"
        case "job_released":
            return "Released job result \(Format.short(record["result"]?.string ?? "")), program \(Format.short(record["program"]?.string ?? ""))"
        default: return "Job record"
        }
    }

    /// Product events nest their own kind one or two levels down.
    private var productTitle: String {
        let record = kind["record"] ?? .null
        let name = record["product"]?.string ?? record["content"]?["product"]?.string
        switch record["kind"]?.string {
        case "created": return "Created product \(record["name"]?.string ?? name ?? "")"
        case "revision_created": return "New revision of product \(name ?? "")"
        default: break
        }
        var inner = record["record"] ?? .null
        if let deeper = inner["record"], inner["build_event"]?.string == "units" { inner = deeper }
        for tag in ["sourcing", "build_event", "unit_event", "verification", "design_event", "assembly_event", "study_event",
                    "gate_event", "autonomy_event"] {
            if let what = inner[tag]?.string {
                return "Product: \(what.replacingOccurrences(of: "_", with: " "))"
            }
        }
        return "Product record"
    }

    static func read(from url: URL) -> [LedgerEvent] {
        guard let data = try? Data(contentsOf: url) else { return [] }
        return data.split(separator: UInt8(ascii: "\n")).compactMap { LedgerEvent(line: Data($0)) }
    }

    /// Reads only newly appended lines from `events.jsonl` when the file grew in place, and falls back
    /// to a full read whenever the new lines do not provably continue the cached ones.
    ///
    /// The hub commits entries by naming the newest one in `events.head`, and cuts the log back to
    /// that point before it appends, so lines past the head may be replaced. Like the hub, this reads
    /// the head first and keeps only the entries it commits; with no readable head it keeps every entry.
    ///
    /// A log longer than one segment goes on in `events.1.jsonl`, `events.2.jsonl` and so on, one
    /// hash chain across them. Such a log is read whole, every segment in order, whenever its last
    /// segment changed.
    static func readIncremental(from url: URL, cache: LedgerLogCache) -> LedgerLogCache {
        let segments = segmentURLs(of: url)
        if segments.count > 1 {
            return readSegments(segments, of: url, cache: cache)
        }
        let committed = LogHead.read(beside: url)?.seq
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
              let sizeNum = attrs[.size] as? NSNumber else {
            return LedgerLogCache(url: url)
        }
        let fileSize = sizeNum.uint64Value
        let inode = (attrs[.systemFileNumber] as? NSNumber)?.uint64Value
        let modTime = attrs[.modificationDate] as? Date
        if cache.url == url, cache.segment == 0, cache.inode == inode, fileSize == cache.offset, cache.offset > 0,
           modTime == cache.modTime {
            return cache
        }
        if cache.url == url, cache.segment == 0, cache.inode == inode, fileSize > cache.offset, cache.offset > 0,
           let next = readTail(of: url, after: cache, committed: committed, modTime: modTime) {
            return next
        }
        guard let data = try? Data(contentsOf: url) else { return LedgerLogCache(url: url) }
        var parsed: [LedgerEvent] = []
        var index: [Int: Int] = [:]
        var offset = 0
        for (line, end) in completeLines(data[...]) {
            guard let event = LedgerEvent(line: Data(line)) else {
                offset = end
                continue
            }
            if let committed, event.seq > committed { break }
            index[event.seq] = parsed.count
            parsed.append(event)
            offset = end
        }
        return LedgerLogCache(
            url: url, inode: inode, modTime: modTime, offset: UInt64(offset),
            events: parsed, indexBySeq: index
        )
    }

    /// The log's segment files in order: `url` itself, then `<name>.1.jsonl`, `<name>.2.jsonl` and
    /// so on, up to the first that is missing.
    static func segmentURLs(of url: URL) -> [URL] {
        var urls = [url]
        let folder = url.deletingLastPathComponent()
        let name = url.lastPathComponent
        guard name.hasSuffix(".jsonl") else { return urls }
        let stem = String(name.dropLast(".jsonl".count))
        var number = 1
        while true {
            let next = folder.appendingPathComponent("\(stem).\(number).jsonl")
            guard FileManager.default.fileExists(atPath: next.path) else { return urls }
            urls.append(next)
            number += 1
        }
    }

    /// The cache with the entries appended to `file` after `cache.offset`, or nil when they do not
    /// provably continue the cached ones, so the caller reads the whole log again.
    private static func readTail(
        of file: URL, after cache: LedgerLogCache, committed: Int?, modTime: Date?
    ) -> LedgerLogCache? {
        guard let last = cache.events.last, committed.map({ $0 >= last.seq }) ?? true,
              let handle = try? FileHandle(forReadingFrom: file) else { return nil }
        defer { try? handle.close() }
        // Read from one byte early: the cached part must still end at a line break here.
        guard (try? handle.seek(toOffset: cache.offset - 1)) != nil,
              let data = try? handle.readToEnd(),
              data.first == UInt8(ascii: "\n"),
              let tail = continuation(of: last, in: data.dropFirst(), committed: committed) else { return nil }
        var next = cache
        next.offset = cache.offset + UInt64(tail.bytes)
        next.modTime = modTime
        next.events.reserveCapacity(next.events.count + tail.events.count)
        for event in tail.events {
            next.indexBySeq[event.seq] = next.events.count
            next.events.append(event)
        }
        return next
    }

    /// Reads a log of more than one segment. While the number of segments is unchanged, only what
    /// was appended to the last one is read, as for a one-file log; otherwise every segment is read
    /// again in order. Like the hub, it keeps only the entries the head commits, and stops at a line
    /// that does not follow the one before it.
    private static func readSegments(_ segments: [URL], of url: URL, cache: LedgerLogCache) -> LedgerLogCache {
        let committed = LogHead.read(beside: url)?.seq
        let lastIndex = segments.count - 1
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: segments[lastIndex].path),
              let sizeNum = attrs[.size] as? NSNumber else {
            return LedgerLogCache(url: url)
        }
        let size = sizeNum.uint64Value
        let inode = (attrs[.systemFileNumber] as? NSNumber)?.uint64Value
        let modTime = attrs[.modificationDate] as? Date
        // A head that commits fewer entries than are cached means the log was cut back: read it again.
        let cutBack = committed.map { $0 < (cache.events.last?.seq ?? 0) } ?? false
        if cache.url == url, cache.segment == lastIndex, cache.inode == inode, cache.offset > 0, !cutBack {
            if size == cache.offset, modTime == cache.modTime {
                return cache
            }
            if size > cache.offset,
               let next = readTail(of: segments[lastIndex], after: cache, committed: committed, modTime: modTime) {
                return next
            }
        }
        var parsed: [LedgerEvent] = []
        var index: [Int: Int] = [:]
        // Where the entries read end in the last segment, so the next read goes on from there.
        var offset = 0
        reading: for (number, segment) in segments.enumerated() {
            guard let data = try? Data(contentsOf: segment) else { break }
            for (line, end) in completeLines(data[...]) {
                guard let event = LedgerEvent(line: Data(line)) else { continue }
                if let committed, event.seq > committed { break reading }
                if let previous = parsed.last, event.seq != previous.seq + 1 || event.prev != previous.digest {
                    break reading
                }
                index[event.seq] = parsed.count
                parsed.append(event)
                if number == lastIndex { offset = end }
            }
        }
        return LedgerLogCache(
            url: url, inode: inode, modTime: modTime, offset: UInt64(offset),
            events: parsed, indexBySeq: index, segment: lastIndex
        )
    }

    /// The new entries in `data`, read after the cached entry `last`, and the bytes they take up.
    /// Nil when any line fails to parse or does not follow the one before it, so the caller reads
    /// the whole log again. Stops before a line that is not finished or not committed yet.
    private static func continuation(
        of last: LedgerEvent, in data: Data.SubSequence, committed: Int?
    ) -> (events: [LedgerEvent], bytes: Int)? {
        var events: [LedgerEvent] = []
        var previous = last
        var consumed = 0
        for (line, end) in completeLines(data) {
            guard let event = LedgerEvent(line: Data(line)),
                  event.seq == previous.seq + 1, event.prev == previous.digest else { return nil }
            if let committed, event.seq > committed { break }
            events.append(event)
            previous = event
            consumed = end - data.startIndex
        }
        return (events, consumed)
    }

    /// Each line of `data` that ends in a line break, without the break, with the index just past it.
    private static func completeLines(_ data: Data.SubSequence) -> [(line: Data.SubSequence, end: Int)] {
        var lines: [(Data.SubSequence, Int)] = []
        var start = data.startIndex
        while let newline = data[start...].firstIndex(of: UInt8(ascii: "\n")) {
            if newline > start { lines.append((data[start..<newline], newline + 1)) }
            start = newline + 1
        }
        return lines
    }
}

/// Cached event log state for O(delta) incremental tail reads and O(1) lookup by sequence number.
struct LedgerLogCache: Sendable, Equatable {
    var url: URL?
    var inode: UInt64?
    var modTime: Date?
    var offset: UInt64 = 0
    var events: [LedgerEvent] = []
    var indexBySeq: [Int: Int] = [:]
    /// Which segment `inode`, `modTime` and `offset` describe: 0 for `events.jsonl`, k for
    /// `events.k.jsonl`, the last one when the log has more than one.
    var segment: Int = 0

    func event(seq: Int) -> LedgerEvent? {
        guard let idx = indexBySeq[seq], idx < events.count else { return nil }
        return events[idx]
    }
}

/// The newest entry a log commits, from the `events.head` beside it.
struct LogHead: Sendable, Equatable {
    let seq: Int
    let digest: String

    /// Nil when there is no head to read, as before anyone has written.
    static func read(beside log: URL) -> LogHead? {
        let head = log.deletingLastPathComponent().appendingPathComponent("events.head")
        guard let data = try? Data(contentsOf: head), let json = try? JSON.parse(data),
              let seq = json["seq"]?.int else { return nil }
        return LogHead(seq: seq, digest: json["digest"]?.string ?? "")
    }
}

/// Where the logs stood when the quotes' statuses were last asked for. A quote becomes void when its part or
/// the shop's prices or machine change, and each of those moves a log; it expires at a time it carries. So
/// the hub is asked again only then, and for a quote whose status is not known.
struct QuoteStatusRead: Sendable, Equatable {
    let workspace: String
    let heads: LogHeads

    func isOld(workspace: String, heads: LogHeads, quotes: [QuoteRecord], answers: [String: QuoteAnswer], now: Date) -> Bool {
        guard self == QuoteStatusRead(workspace: workspace, heads: heads) else { return true }
        return quotes.contains { quote in
            guard let standing = answers[quote.id]?.standing, standing != .unknown else { return true }
            return standing.canExpire && quote.expiresAt.map { $0 <= now } ?? false
        }
    }
}

/// The heads of the workspace's log and the shop's. The app is not the only writer: an agent, a
/// script or another person may write to either. The heads the screens were read at are compared with
/// the heads now, and the screens are read again when either differs, whatever kind of entry it was.
/// Comparing runs no command.
struct LogHeads: Sendable, Equatable {
    var workspace: LogHead?
    var shop: LogHead?

    static func read(workspace: URL, shop: URL) -> LogHeads {
        LogHeads(workspace: LogHead.read(beside: workspace), shop: LogHead.read(beside: shop))
    }
}

// MARK: - Leaving

/// What is open and not finished, and so what the person loses by leaving now. The one rule for every
/// way out: the app asks when `lost(by:)` gives a line, and does not when it gives none.
struct OpenWork: Sendable, Equatable {
    enum Step: Sendable, CaseIterable {
        /// Quit, or close the only window.
        case quit
        /// Restart to install an update.
        case update
        /// Another tenant, shop or data folder.
        case workspace
        /// Another page, from a menu command.
        case page
        /// Another interface theme, which builds the window again.
        case theme

        var question: String {
            switch self {
            case .quit: "Quit Lightspeed Harness?"
            case .update: "Restart to install the update?"
            case .workspace: "Change workspace?"
            case .page: "Leave this page?"
            case .theme: "Change the interface?"
            }
        }

        /// The button that goes on and loses what is listed.
        var goOn: String {
            switch self {
            case .quit: "Quit Anyway"
            case .update: "Restart Anyway"
            case .workspace, .theme: "Change Anyway"
            case .page: "Leave Anyway"
            }
        }
    }

    /// Designs in the Design tab with edits the harness does not hold.
    var unsavedDesigns = 0
    /// A form or a question is open over the main window.
    var formOpen = false
    /// What the commands running now are doing, as the app words it on screen.
    var commands: [String] = []
    /// A design agent started from the Design tab is still at work.
    var agentRunning = false

    /// One line for each thing `step` loses. A page or theme change closes the form over the page and
    /// nothing else: the designs, the commands and the agent go on. Commands also go on, and report, when
    /// the workspace changes.
    func lost(by step: Step) -> [String] {
        var lines: [String] = []
        let leavesApp = step == .quit || step == .update
        if formOpen { lines.append("A form is open. What you typed in it is not saved.") }
        if leavesApp || step == .workspace {
            if unsavedDesigns > 0 {
                lines.append("\(Format.counted(unsavedDesigns, "design")) \(unsavedDesigns == 1 ? "has" : "have") changes that are not saved to the harness.")
            }
            if agentRunning { lines.append("A design agent is still running. Its answer would not be shown.") }
        }
        if leavesApp {
            lines += commands.map { "Still running: \($0) Leaving now can leave it half done." }
        }
        return lines
    }
}

// MARK: - Reads in order

/// Which workspace a read was asked for, and its place in the order reads were asked.
struct ReadTicket: Sendable, Equatable {
    let workspace: String
    let number: Int
}

/// Hands out read tickets. An answer is applied only when its ticket is the
/// newest one asked for and names the workspace that is current now, so a
/// slow read for another workspace, or an older read, never lands on screen.
struct ReadOrder: Sendable {
    private(set) var latest = 0

    mutating func next(workspace: String) -> ReadTicket {
        latest += 1
        return ReadTicket(workspace: workspace, number: latest)
    }

    func isCurrent(_ ticket: ReadTicket, workspace: String) -> Bool {
        ticket.number == latest && ticket.workspace == workspace
    }
}

/// At most one read of a kind in flight. A request made while one runs is not started; it marks the
/// read dirty, and the read runs once more when it ends.
/// Which geometries failed to render and at which log position, so a failed render is not started
/// again by every redraw of the view, only after the log has changed.
struct RenderGate: Sendable, Equatable {
    private var failedAt: [String: Int] = [:]

    func mayStart(_ geometry: String, seq: Int) -> Bool { failedAt[geometry] != seq }

    mutating func failed(_ geometry: String, seq: Int) { failedAt[geometry] = seq }

    mutating func succeeded(_ geometry: String) { failedAt[geometry] = nil }
}

struct SingleFlight: Sendable, Equatable {
    private(set) var running = false
    private(set) var dirty = false

    /// True when the caller should start the read now; false when one is running and will run again.
    mutating func request() -> Bool {
        if running {
            dirty = true
            return false
        }
        running = true
        dirty = false
        return true
    }

    /// Called when a read ends: true when it must run once more.
    mutating func finish() -> Bool {
        if dirty {
            dirty = false
            return true
        }
        running = false
        return false
    }
}

// MARK: - What the hub computed for the Products screens

/// One run of a hub query: the hub's answer (a result or a refusal), or a run
/// that produced no answer at all (lsh did not start, printed no report).
enum HubOutcome: Sendable, Equatable {
    case answer(JSON)
    case failure(String)
}

/// The answers the Products screens show, by request. A good answer is asked
/// again after 120 s, a refusal or failed run after 5 s; a log change keeps
/// every answer on screen but asks again; a failed run never replaces an answer.
struct HubCache: Sendable {
    struct Entry: Sendable {
        var answer: JSON?
        var answeredAt: Date?
        var current = false
        var failure: String?
        var failedAt: Date?
        var loading = false
    }

    private(set) var entries: [String: Entry] = [:]
    private(set) var generation = 0

    func needsLoad(_ key: String, now: Date) -> Bool {
        guard let entry = entries[key] else { return true }
        if entry.loading { return false }
        if let failedAt = entry.failedAt, now.timeIntervalSince(failedAt) < 5 { return false }
        guard entry.current, let answer = entry.answer, let at = entry.answeredAt else { return true }
        return now.timeIntervalSince(at) >= (answer["ok"]?.bool == true ? 120 : 5)
    }

    /// Marks a key as loading and returns the generation the load belongs to.
    mutating func startLoad(_ key: String) -> Int {
        entries[key, default: Entry()].loading = true
        return generation
    }

    /// Applies a finished load. False when the log changed while it ran: the
    /// outcome is dropped and the key is asked again.
    @discardableResult
    mutating func finish(_ key: String, _ outcome: HubOutcome, generation loaded: Int, now: Date) -> Bool {
        entries[key]?.loading = false
        guard loaded == generation else { return false }
        var entry = entries[key] ?? Entry()
        switch outcome {
        case .answer(let json):
            entry.answer = json
            entry.answeredAt = now
            entry.current = true
            entry.failure = nil
            entry.failedAt = nil
        case .failure(let text):
            entry.failure = text
            entry.failedAt = now
        }
        entries[key] = entry
        return true
    }

    /// The log changed: answers stay on screen, but each is asked again.
    mutating func invalidate() {
        generation += 1
        for key in entries.keys { entries[key]?.current = false }
    }

    /// Another workspace: nothing known carries over.
    mutating func reset() {
        generation += 1
        entries.removeAll()
    }

    /// What a view shows: the last answer (with `refresh_error` when the last
    /// run failed), a failure (`failed: true`) when nothing was ever answered,
    /// or nil while the first answer loads.
    func shown(_ key: String) -> JSON? {
        guard let entry = entries[key] else { return nil }
        if let answer = entry.answer {
            guard let failure = entry.failure, case .object(var fields) = answer else { return answer }
            fields["refresh_error"] = .string(failure)
            return .object(fields)
        }
        if let failure = entry.failure {
            return .object(["ok": .bool(false), "failed": .bool(true), "summary": .string(failure)])
        }
        return nil
    }
}

// MARK: - Formatting

enum Format {
    /// A count with its noun, singular for one: "1 version", "2 versions".
    static func counted(_ count: Int, _ noun: String, plural: String? = nil) -> String {
        "\(count) \(count == 1 ? noun : plural ?? noun + "s")"
    }

    /// The quantity a quote is asked for: the one typed in the Quote step when it reads, else the revision's own.
    static func quoteQuantity(typed: String?, revision: Int?) -> Int? {
        if let typed, let count = wholeCount(typed), count > 0 { return count }
        return revision
    }

    /// A whole number typed as digits only (no sign, no group marks) that the hub can hold as a u32.
    static func wholeCount(_ text: String) -> Int? {
        let typed = text.trimmingCharacters(in: .whitespaces)
        guard typed.wholeMatch(of: /[0-9]{1,10}/) != nil, let count = UInt32(typed) else { return nil }
        return Int(count)
    }

    static func mm(_ value: Double?) -> String {
        guard let value else { return "—" }
        return Inspection.formatMeasurement(value)
    }

    /// A number as plain text that reads back exactly: POSIX digits, no grouping, no
    /// rounding and no exponent, such as "1016", "1.5875" or "0.00001". "—" when not finite.
    static func exact(_ value: Double) -> String {
        guard value.isFinite else { return "—" }
        if value == value.rounded(), value.magnitude < 1e15 { return String(Int64(value)) }
        let text = String(value)
        guard text.contains("e") else { return text }
        return Decimal(string: text).map { NSDecimalNumber(decimal: $0).stringValue } ?? text
    }

    /// How many decimals a figure has when it is written in full.
    static func decimals(_ value: Double) -> Int {
        let parts = exact(value).split(separator: ".")
        return parts.count == 2 ? parts[1].count : 0
    }

    /// A measured figure to `decimals` places, or to as many more as it takes not to round onto or past a
    /// limit the figure itself is clear of: 20.0214 against 20.021 shows "20.0214", not "20.021". A figure
    /// that is not zero never shows as zero.
    static func measured(_ value: Double, limits: [Double], decimals: Int) -> String {
        func side(_ figure: Double, of limit: Double) -> Int {
            abs(figure - limit) <= 1e-9 * max(abs(limit), 1) ? 0 : (figure < limit ? -1 : 1)
        }
        let marks = limits + [0]
        var places = decimals
        while places < decimals + 6 {
            let scale = pow(10, Double(places))
            let shown = (value * scale).rounded(.toNearestOrEven) / scale
            if marks.allSatisfy({ side(shown, of: $0) == side(value, of: $0) }) { break }
            places += 1
        }
        return value.formatted(.number.precision(.fractionLength(0...places)))
    }

    /// The largest magnitude a Double holds with every whole number exact.
    static let exactLimit = 9_007_199_254_740_992.0

    /// A computed figure cut to a whole number, or nil when it is not finite or
    /// too large to hold exactly. Never traps, unlike `Int(_: Double)`.
    static func whole(_ value: Double) -> Int? {
        guard value.isFinite, value.magnitude <= exactLimit else { return nil }
        return Int(exactly: value.rounded(.towardZero))
    }

    /// Typed dollars, such as "12.50" or "$12.5", as whole cents: up to 12 digits and 2
    /// decimals, zero allowed, read with integer maths. A comma or anything else is nil.
    static func cents(fromMoneyText text: String) -> Int? {
        var typed = Substring(text.trimmingCharacters(in: .whitespaces))
        if typed.first == "$" { typed = typed.dropFirst() }
        guard typed.wholeMatch(of: /[0-9]{1,12}(\.[0-9]{1,2})?/) != nil else { return nil }
        return hundredths(typed)
    }

    /// "whole.fraction" as hundredths, the fraction padded to two digits. The caller has checked the shape.
    private static func hundredths(_ typed: Substring) -> Int? {
        let parts = typed.split(separator: ".", omittingEmptySubsequences: false)
        guard let whole = parts.first.flatMap({ Int($0) }) else { return nil }
        let fraction = parts.count > 1 ? Int(parts[1].padding(toLength: 2, withPad: "0", startingAt: 0)) ?? 0 : 0
        return whole * 100 + fraction
    }

    /// Whole cents as dollars for a form field, such as "1250.50": no grouping, no symbol, every locale alike.
    static func money(cents: Int) -> String {
        let fraction = abs(cents % 100)
        return "\(cents < 0 ? "-" : "")\(abs(cents / 100)).\(fraction < 10 ? "0" : "")\(fraction)"
    }

    /// Whether text is a plain unsigned decimal: digits with an optional point, no exponent,
    /// grouping, comma, "nan" or "inf".
    static func isPlainDecimal(_ text: Substring) -> Bool {
        text.wholeMatch(of: /[0-9]{1,15}(\.[0-9]{1,17})?|\.[0-9]{1,17}/) != nil
    }

    /// A typed unsigned decimal, trimmed, or nil for anything else.
    static func decimal(_ text: String) -> Double? {
        let typed = Substring(text.trimmingCharacters(in: .whitespaces))
        return isPlainDecimal(typed) ? Double(typed) : nil
    }

    static func short(_ digest: String, _ length: Int = 8) -> String {
        String(digest.prefix(length))
    }

    private static let hexDigits: [UInt8] = Array("0123456789abcdef".utf8)

    /// Encodes bytes as lowercase hex in a single allocation without `String(format:)`.
    static func hexString<S: Sequence>(_ bytes: S) -> String where S.Element == UInt8 {
        var out: [UInt8] = []
        out.reserveCapacity(bytes.underestimatedCount * 2)
        for byte in bytes {
            out.append(hexDigits[Int(byte >> 4)])
            out.append(hexDigits[Int(byte & 0x0F)])
        }
        return String(decoding: out, as: UTF8.self)
    }

    /// The hub's rule for a tenant, actor, product or other name: 1 to 64
    /// characters from a-z, 0-9, - and _. Checked, never rewritten.
    static func isIdentifier(_ text: String) -> Bool {
        !text.isEmpty && text.utf8.count <= 64 && text.utf8.allSatisfy {
            ($0 >= 0x61 && $0 <= 0x7A) || ($0 >= 0x30 && $0 <= 0x39) || $0 == 0x2D || $0 == 0x5F
        }
    }

    /// A percentage typed as "12.5" (or "12,5") as basis points, the same in every locale; at most 100%.
    static func basisPoints(fromPercent text: String) -> Int? {
        let typed = text.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: ",", with: ".")
        guard typed.wholeMatch(of: /[0-9]{1,3}(\.[0-9]{1,2})?/) != nil else { return nil }
        guard let points = hundredths(Substring(typed)) else { return nil }
        return points <= 10_000 ? points : nil
    }

    /// Basis points as a percentage, such as "12.5", the same in every locale.
    static func percentText(basisPoints: Int) -> String {
        let whole = basisPoints / 100
        let fraction = abs(basisPoints % 100)
        guard fraction != 0 else { return "\(whole)" }
        let digits = fraction % 10 == 0 ? "\(fraction / 10)" : String(format: "%02d", fraction)
        return "\(whole).\(digits)"
    }

    /// A readable identifier made from a file or part name, or `fallback` when
    /// the name has no ASCII letters or digits.
    static func slug(_ text: String, fallback: String = "part") -> String {
        let lowered = text.lowercased()
        var result = ""
        var lastWasDash = false
        for scalar in lowered.unicodeScalars {
            if CharacterSet.alphanumerics.contains(scalar) && scalar.isASCII {
                result.unicodeScalars.append(scalar)
                lastWasDash = false
            } else if !lastWasDash && !result.isEmpty {
                result.append("-")
                lastWasDash = true
            }
        }
        var cut = String(result.prefix(48))
        while cut.hasSuffix("-") { cut.removeLast() }
        return cut.isEmpty ? fallback : cut
    }
}

// MARK: - Products

/// The one thing a bill of materials line names.
struct ItemRef: Hashable, Sendable {
    let kind: String
    let reference: String

    init(kind: String, reference: String) {
        self.kind = kind
        self.reference = reference
    }

    init?(_ json: JSON?) {
        guard let object = json?.object, let entry = object.first, let reference = entry.value.string else { return nil }
        kind = entry.key
        self.reference = reference
    }

    var key: String { "\(kind):\(reference)" }

    /// The `lsh` option that names this item, for example `--catalogue=m5x16`.
    func options() -> [LshOption]? {
        switch kind {
        case "catalogue": [.value("catalogue", reference)]
        case "part_revision": [.value("part-revision", reference)]
        case "external": [.value("artifact", reference)]
        default: nil
        }
    }

    var kindTitle: String {
        switch kind {
        case "catalogue": "Bought item"
        case "part_revision": "Made part"
        case "product_revision": "Sub-assembly"
        case "external": "Attached file"
        default: kind
        }
    }
}

struct ProductLine: Identifiable, Sendable, Equatable {
    let designator: String
    let item: ItemRef
    let quantity: String
    let unit: String
    let route: String
    let note: String?
    let placements: Int

    var id: String { designator }

    init?(json: JSON) {
        guard let designator = json["designator"]?.string, let item = ItemRef(json["item"]) else { return nil }
        self.designator = designator
        self.item = item
        quantity = json["quantity"]?["value"]?.string ?? ""
        unit = json["quantity"]?["unit"]?.string ?? ""
        route = json["route"]?.string ?? ""
        note = json["note"]?.string
        placements = json["placements"]?.array?.count ?? 0
    }
}

struct ProductRevisionRecord: Identifiable, Sendable, Equatable {
    let id: String
    let product: String
    let parent: String?
    let lines: [ProductLine]
}

struct ProductRecord: Identifiable, Sendable, Equatable {
    let id: String
    let name: String
    let revisions: [String]
}

struct CatalogueAttribute: Sendable, Equatable {
    let key: String
    let value: String
}

struct StructuralResult: Identifiable, Sendable, Equatable {
    let id: String
    let productRevision: String
    let partRevision: String
    let feature: String
    let converged: Bool
    let failure: String?
    let measurements: JSON

    init?(json: JSON) {
        guard let content = json["content"], let report = content["report"]?.string,
              let product = content["product_revision"]?.string,
              let part = content["part_revision"]?.string else { return nil }
        id = report
        productRevision = product
        partRevision = part
        feature = content["feature"]?.string ?? ""
        converged = content["converged"]?.bool == true
        failure = content["failure"]?.string
        measurements = content["measurements"] ?? .null
    }
}

struct CatalogueEntry: Identifiable, Sendable, Equatable {
    let id: String
    let name: String
    let itemClass: String
    let standard: String?
    let preferred: Bool
    /// Each attribute as readable text, such as "16 mm".
    let attributes: [CatalogueAttribute]

    static func text(_ value: JSON) -> String {
        if let text = value["text"]?.string { return text }
        return "\(value["value"]?.string ?? "") \(value["unit"]?.string ?? "")".trimmingCharacters(in: .whitespaces)
    }
}

struct BuildLineRecord: Identifiable, Sendable, Equatable {
    let index: Int
    let item: ItemRef
    let unit: String
    let route: String
    let need: String
    let status: String
    /// What was used in place of the designed item, when a substitution is recorded.
    let substitute: ItemRef?

    var id: Int { index }
    /// The item a source must be for. Commands still name the designed item.
    var usedItem: ItemRef { substitute ?? item }
    var inHand: Bool { status == "received" || status == "made" }
}

struct BuildRecord: Identifiable, Sendable, Equatable {
    let id: String
    let productRevision: String
    let quantity: Int
    let startedAt: Date?
    let finished: Bool
    let lines: [BuildLineRecord]

    var inHand: Int { lines.filter(\.inHand).count }
}

/// Where one product revision stands at the gates, from `lsh gate show`. A level that was passed lapses when
/// something it rested on changes, and holds again once that is put right.
struct GateStanding: Sendable, Equatable {
    struct Lapsed: Identifiable, Sendable, Equatable {
        let level: String
        /// Why the revision would not pass it now, in the hub's words.
        let reasons: [String]
        var id: String { level }
    }

    /// The highest level it passed.
    let holds: String?
    /// The highest level it passed and would pass now.
    let standsAt: String?
    let lapsed: [Lapsed]

    /// Nil when the answer does not name the revision.
    init?(metadata: JSON, revision: String) {
        guard let row = metadata["revisions"]?.array?.first(where: { $0["product_revision"]?.string == revision }) else { return nil }
        holds = row["holds"]?.string
        standsAt = row["stands_at"]?.string
        lapsed = (row["levels"]?.array ?? []).filter { $0["stands"]?.bool == false }.map { level in
            Lapsed(level: level["level"]?.string ?? "", reasons: (level["lapsed_because"]?.array ?? []).compactMap { $0["text"]?.string })
        }
    }

    var text: String {
        if let standsAt { return standsAt.capitalized }
        return holds == nil ? "No level passed yet" : "No level stands now"
    }
}

/// Products and everything recorded about them, read tolerantly from the workspace state.
struct ProductsModel: Sendable, Equatable {
    let products: [ProductRecord]
    let revisions: [String: ProductRevisionRecord]
    let catalogue: [String: CatalogueEntry]
    let offerCount: [String: Int]
    let policy: JSON?
    let builds: [BuildRecord]
    /// The highest gate level each product revision holds.
    let heldLevels: [String: String]
    /// The revisions recorded as a change, with its reason.
    private let changedRevisions: Set<String>
    let structuralResults: [StructuralResult]
    private let productsByItem: [ItemRef: Set<String>]
    /// Offers approved or rejected, requirements confirmed and assumptions answered, as the state now shows.
    let settledIDs: Set<String>
    private let productsByID: [String: ProductRecord]
    private let buildsByProduct: [String: [BuildRecord]]

    static let levelOrder = ["concept", "prototype", "pilot", "production"]

    init(json: JSON) {
        let sortedProducts = (json["products"]?.object ?? [:]).map { id, value in
            ProductRecord(id: id, name: value["name"]?.string ?? id, revisions: value["revisions"]?.strings ?? [])
        }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        products = sortedProducts
        var prodIndex: [String: ProductRecord] = Dictionary(minimumCapacity: sortedProducts.count)
        var revToProduct: [String: String] = [:]
        for product in sortedProducts {
            prodIndex[product.id] = product
            for revID in product.revisions { revToProduct[revID] = product.id }
        }
        productsByID = prodIndex
        revisions = (json["revisions"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            result[entry.key] = ProductRevisionRecord(
                id: entry.key, product: entry.value["product"]?.string ?? "",
                parent: entry.value["parent"]?.string,
                lines: (entry.value["lines"]?.array ?? []).compactMap(ProductLine.init(json:))
            )
        }
        productsByItem = revisions.values.reduce(into: [:]) { index, revision in
            for line in revision.lines {
                index[line.item, default: []].insert(revision.id)
            }
        }
        structuralResults = (json["verification"]?["structural"]?.array ?? []).compactMap(StructuralResult.init(json:))
        let sourcing = json["sourcing"] ?? .null
        catalogue = (sourcing["catalogue"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            let content = entry.value["content"] ?? .null
            result[entry.key] = CatalogueEntry(
                id: entry.key, name: content["name"]?.string ?? entry.key,
                itemClass: content["class"]?.string ?? "", standard: content["standard"]?.string,
                preferred: entry.value["preferred"]?.bool ?? false,
                attributes: (content["attributes"]?.object ?? [:]).sorted { $0.key < $1.key }
                    .map { CatalogueAttribute(key: $0.key, value: CatalogueEntry.text($0.value)) }
            )
        }
        var counts: [String: Int] = [:]
        for offer in (sourcing["offers"]?.object ?? [:]).values {
            if let item = ItemRef(offer["content"]?["spec"]?["item"]) { counts[item.key, default: 0] += 1 }
        }
        offerCount = counts
        policy = sourcing["policy"].flatMap { $0.isNull ? nil : $0 }
        let sortedBuilds = (json["builds"]?["builds"]?.object ?? [:]).map { id, value in
            let lines = (value["lines"]?.array ?? []).enumerated().compactMap { index, line -> BuildLineRecord? in
                guard let item = ItemRef(line["planned"]?["item"]) else { return nil }
                return BuildLineRecord(
                    index: index, item: item, unit: line["planned"]?["unit"]?.string ?? "",
                    route: line["planned"]?["route"]?.string ?? "", need: line["planned"]?["need"]?.string ?? "",
                    status: line["status"]?.string ?? "", substitute: ItemRef(line["substitution"]?["item"])
                )
            }
            return BuildRecord(
                id: id, productRevision: value["product_revision"]?.string ?? "",
                quantity: value["quantity"]?.int ?? 0,
                startedAt: value["started"]?["at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) },
                finished: !(value["finished"]?.isNull ?? true), lines: lines
            )
        }.sorted { ($0.startedAt ?? .distantPast) > ($1.startedAt ?? .distantPast) }
        builds = sortedBuilds
        var buildsMap: [String: [BuildRecord]] = [:]
        for build in sortedBuilds {
            if let prodID = revToProduct[build.productRevision] {
                buildsMap[prodID, default: []].append(build)
            }
        }
        buildsByProduct = buildsMap
        var held: [String: String] = [:]
        for pass in json["gates"]?["passes"]?.array ?? [] {
            guard let revision = pass["product_revision"]?.string, let level = pass["level"]?.string else { continue }
            let rank = Self.levelOrder.firstIndex(of: level) ?? -1
            if let known = held[revision], (Self.levelOrder.firstIndex(of: known) ?? -1) >= rank { continue }
            held[revision] = level
        }
        heldLevels = held
        changedRevisions = Set((json["gates"]?["changes"]?.object ?? [:]).keys)
        var settled: Set<String> = []
        func settle(_ records: JSON?, when fields: [String]) {
            for (id, record) in records?.object ?? [:] where fields.contains(where: { !(record[$0]?.isNull ?? true) }) {
                settled.insert(id)
            }
        }
        settle(sourcing["offers"], when: ["approved_by", "rejected"])
        settle(json["verification"]?["requirements"], when: ["confirmed"])
        settle(json["verification"]?["assumptions"], when: ["answer"])
        settledIDs = settled
    }

    /// True once the state shows the offer decided, the requirement confirmed or the assumption answered: its
    /// action is hidden then, though the answer on screen has not yet caught up.
    func isSettled(_ id: String) -> Bool { settledIDs.contains(id) }

    func product(_ id: String) -> ProductRecord? { productsByID[id] }

    /// The highest gate level a product revision passed, if any: what the hub goes by when it asks for a
    /// change's reason. Whether the level still stands is the hub's to say (`GateStanding`).
    func heldLevel(of revision: String) -> String? {
        heldLevels[revision]
    }

    func revisions(containingPart revision: String) -> [ProductRevisionRecord] {
        var seen: Set<String> = []
        var remaining = Array(productsByItem[ItemRef(kind: "part_revision", reference: revision)] ?? [])
        while let id = remaining.popLast() {
            guard seen.insert(id).inserted else { continue }
            remaining.append(contentsOf: productsByItem[ItemRef(kind: "product_revision", reference: id)] ?? [])
        }
        return products.flatMap { product in
            product.revisions.reversed().filter { seen.contains($0) }.compactMap { revisions[$0] }
        }
    }

    /// The revision whose gate level makes a new revision of this product a change that needs a reason, as
    /// the hub asks for it: the latest or one it came from, unless a change was recorded since. Where the
    /// latest came from none that holds a level, any other revision of the product that does.
    func baseline(of product: ProductRecord) -> String? {
        var next = product.revisions.last
        var seen: Set<String> = []
        while let id = next, seen.insert(id).inserted {
            if heldLevels[id] != nil { return id }
            if changedRevisions.contains(id) { return nil }
            next = revisions[id]?.parent
        }
        return product.revisions.last { heldLevels[$0] != nil }
    }

    func changeNeedsReason(_ product: ProductRecord) -> Bool {
        baseline(of: product) != nil
    }

    func latestRevision(of product: ProductRecord) -> ProductRevisionRecord? {
        product.revisions.last.flatMap { revisions[$0] }
    }

    func builds(of product: ProductRecord) -> [BuildRecord] {
        if let indexed = productsByID[product.id], indexed.revisions == product.revisions {
            return buildsByProduct[product.id] ?? []
        }
        let ids = Set(product.revisions)
        return builds.filter { ids.contains($0.productRevision) }
    }
}

/// The lead-time tile of a cost roll-up. While a line is costed from a stale offer the longest lead
/// time is not known: the hub's own lead-time check reads the same roll-up as uncertain.
struct LeadTimeSummary: Sendable, Equatable {
    let days: Int?
    let caption: String
    let certain: Bool

    init(build: JSON) {
        let stale = build["stale_lines"]?.int ?? 0
        let unstated = build["lead_time"]?["not_stated"]?.array?.count ?? 0
        if stale > 0 {
            days = nil
            caption = stale == 1 ? "Not known: 1 line uses a stale offer" : "Not known: \(stale) lines use a stale offer"
        } else {
            days = build["lead_time"]?["longest_stated_days"]?.int
            caption = unstated == 0 ? "Every line states one" : "\(unstated) line\(unstated == 1 ? " states" : "s state") none"
        }
        certain = stale == 0 && unstated == 0
    }
}

/// What a person enters to record a supplier's listing. Everything is checked
/// here before it is sent, so a refusal never costs what was typed.
struct OfferDraft: Sendable {
    var item: ItemRef
    var supplier = ""
    var url = ""
    var price = ""
    var currency = "NZD"
    /// Whether the listed price includes GST; nothing is assumed until the person says.
    var gstIncluded: Bool?
    var packSize = ""
    var packUnit = "each"
    var leadDays = ""
    var capture: URL?

    /// The types the CLI tells from a file name. Any other file is sent with the type the system gives it.
    private static let knownCaptureTypes = [
        "html": "text/html", "htm": "text/html", "pdf": "application/pdf", "txt": "text/plain",
        "png": "image/png", "jpg": "image/jpeg", "jpeg": "image/jpeg"
    ]

    /// The media type to record a saved copy under: the CLI's own for its seven extensions, else the
    /// system's MIME type for the file's extension. Nil when there is no usable type.
    static func mediaType(for capture: URL) -> String? {
        let ending = capture.pathExtension.lowercased()
        if let known = knownCaptureTypes[ending] { return known }
        guard !ending.isEmpty, let mime = UTType(filenameExtension: ending)?.preferredMIMEType, !mime.isEmpty else { return nil }
        return mime
    }

    /// The media type of the chosen file, if it has a usable one.
    var captureMediaType: String? { capture.flatMap(Self.mediaType(for:)) }

    /// A price of one pack as whole cents: up to 12 digits and 2 decimals, above zero.
    static func minorUnits(_ text: String) -> Int? {
        let typed = text.trimmingCharacters(in: .whitespaces)
        guard !typed.hasPrefix("$"), let cents = Format.cents(fromMoneyText: typed) else { return nil }
        return cents > 0 ? cents : nil
    }

    /// A lead time as a whole number of days the hub can hold (a u32).
    static func leadDays(_ text: String) -> Int? { Format.wholeCount(text) }

    var minorUnits: Int? { Self.minorUnits(price) }

    /// The link, when it starts exactly with https:// or http:// as the hub requires.
    var link: String? {
        let typed = url.trimmingCharacters(in: .whitespaces)
        return typed.hasPrefix("https://") || typed.hasPrefix("http://") ? typed : nil
    }

    /// The currency as a three-letter code, such as NZD.
    var currencyCode: String? {
        let code = currency.trimmingCharacters(in: .whitespaces).uppercased()
        return code.wholeMatch(of: /[A-Z]{3}/) != nil ? code : nil
    }

    private func filled(_ text: String) -> Bool { !text.trimmingCharacters(in: .whitespaces).isEmpty }

    /// What is wrong with what has been typed so far, in words.
    var problems: [String] {
        var found: [String] = []
        if filled(url) && link == nil { found.append("The link must start with https:// or http://.") }
        if filled(price) && minorUnits == nil {
            found.append("The price must be a number above zero, with up to 12 digits and 2 decimals, such as 11.50.")
        }
        if filled(price) && currencyCode == nil { found.append("The currency must be a three-letter code, such as NZD.") }
        if filled(price) && gstIncluded == nil { found.append("Say whether the listed price includes GST or not.") }
        if filled(leadDays) && Self.leadDays(leadDays) == nil { found.append("The lead time must be a whole number of days, such as 14.") }
        if let capture, captureMediaType == nil {
            found.append("The system does not know the type of \(capture.lastPathComponent). Save the listing as a page (.html, .webarchive), .pdf, .txt or an image, or give the file an extension that says what it is.")
        }
        return found
    }

    var isReady: Bool { problems.isEmpty && filled(supplier) && link != nil && captureMediaType != nil }

    /// The offer file the hub reads.
    var spec: JSON {
        var fields: [String: JSON] = [
            "item": .object([item.kind: .string(item.reference)]),
            "supplier": .string(supplier.trimmingCharacters(in: .whitespaces)),
            "url": .string(link ?? url.trimmingCharacters(in: .whitespaces))
        ]
        if let minor = minorUnits, let code = currencyCode, let gstIncluded {
            fields["price"] = .object([
                "minor_units": .number(Double(minor)), "currency": .string(code),
                "gst": .string(gstIncluded ? "included" : "excluded")
            ])
        }
        if filled(packSize) {
            fields["pack"] = .object(["value": .string(packSize.trimmingCharacters(in: .whitespaces)), "unit": .string(packUnit)])
        }
        if let days = Self.leadDays(leadDays) { fields["lead_time_days"] = .number(Double(days)) }
        return .object(fields)
    }
}

/// The sourcing policy file the form writes.
enum SourcingPolicyForm {
    /// A change keeps what the form does not show, such as declared exchange rates.
    static func json(keeping existing: JSON?, validityDays: Int, gstBasisPoints: Int, approvers: [String]) -> JSON {
        var fields = existing?.object ?? [:]
        fields["offer_validity_days"] = .number(Double(validityDays))
        fields["gst_basis_points"] = .number(Double(gstBasisPoints))
        fields["approvers"] = .array(approvers.map(JSON.string))
        return .object(fields)
    }

    /// The approvers as typed, separated by commas, or why they cannot be sent. Names are checked, never
    /// rewritten. In a first policy an empty field names the person declaring it, as its placeholder shows.
    /// A change that clears the field would hand every approval to one person unasked, so it is not sent.
    static func approvers(typed: String, actor: String, changing: Bool) -> (names: [String]?, problem: String?) {
        let names = typed.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard names.allSatisfy(Format.isIdentifier) else {
            return (nil, "A name may use only a to z, 0 to 9, - and _, up to 64 characters. It must be exactly the name the person acts under.")
        }
        if names.isEmpty { return changing ? (nil, "Name at least one person who may approve.") : ([actor], nil) }
        return (names, nil)
    }
}

/// Where a build line's items came from, as the person states it.
enum BuildSource: Sendable, Equatable {
    case stock(String)
    case offer(String, orderReference: String?)
    case run(String)

    var options: [LshOption] {
        switch self {
        case .stock(let note): [.value("stock", note)]
        case .offer(let offer, let reference):
            [.value("offer", offer)] + (reference.map { [.value("order-reference", $0)] } ?? [])
        case .run(let run): [.value("run", run)]
        }
    }
}

// MARK: - Tools

/// What the hub returns from `lsh tooling overview`, read as it is. Every
/// status, usability verdict, staleness and reason comes from the hub.
struct ToolsOverview: Sendable, Equatable {
    let tools: [ToolRow]
    let machines: [ToolMachine]
    let cutters: [JSON]
    let holders: [JSON]
    let serials: [JSON]
    /// What the define forms may send, as the hub's rules say; nil when the hub gave none.
    let forms: ToolFormFacts?

    init(metadata: JSON) {
        tools = (metadata["assemblies"]?.array ?? []).map(ToolRow.init(json:))
        machines = (metadata["machines"]?.array ?? []).map(ToolMachine.init(json:))
        cutters = metadata["cutters"]?.array ?? []
        holders = metadata["holders"]?.array ?? []
        serials = metadata["serials"]?.array ?? []
        forms = ToolFormFacts(json: metadata["forms"])
    }

    func tool(_ id: String) -> ToolRow? { tools.first { $0.id == id } }
    func machine(_ name: String) -> ToolMachine? { machines.first { $0.id == name } }

    /// Physical cutters the hub lists as in no holder now.
    var looseSerials: [JSON] { serials.filter { $0["assembly"]?.isNull ?? true } }
}

/// One tool assembly as the hub lists it.
struct ToolRow: Identifiable, Sendable, Equatable {
    let id: String
    let cutter: String
    let serial: String
    let holder: String
    let kind: String
    let diameter: Double?
    let reach: Double?
    let holderKind: String
    let interface: String
    let stickOut: Double?
    let declaredGauge: Double?
    let measuredGauge: Double?
    let measurements: Int
    /// The hub's verdict on the latest measurement; nil when never measured.
    let withinTolerance: Bool?
    let machine: String?
    let station: Int?
    let dismantled: Bool
    let status: String
    let usedMinutes: Double?
    let usedCount: Int?
    let lifeMinutes: Double?
    let lifeCount: Int?
    let usable: Bool
    let reasons: [String]
    let notes: [String]

    init(json: JSON) {
        id = json["assembly"]?.string ?? ""
        cutter = json["cutter"]?.string ?? ""
        serial = json["serial"]?.string ?? ""
        holder = json["holder"]?.string ?? ""
        kind = json["kind"]?.string ?? ""
        diameter = json["diameter_mm"]?.double
        reach = json["reach_mm"]?.double
        holderKind = json["holder_kind"]?.string ?? ""
        interface = json["interface"]?.string ?? ""
        stickOut = json["stick_out_mm"]?.double
        declaredGauge = json["declared_gauge_mm"]?.double
        measuredGauge = json["measured_gauge_mm"]?.double
        measurements = json["measurements"]?.int ?? 0
        withinTolerance = json["within_tolerance"]?.bool
        machine = json["machine"]?.string
        station = json["station"]?.int
        dismantled = json["dismantled"]?.bool ?? false
        status = json["status"]?.string ?? ""
        usedMinutes = json["used_minutes"]?.double
        usedCount = json["used_count"]?.int
        lifeMinutes = json["life_limit"]?["minutes"]?.double
        lifeCount = json["life_limit"]?["count"]?.int
        usable = json["usable"]?.bool ?? false
        reasons = json["reasons"]?.strings ?? []
        notes = json["notes"]?.strings ?? []
    }

    /// Where the tool is, in words, for a list.
    var placeText: String {
        if dismantled { return "Dismantled" }
        guard let machine, let station else { return "Not loaded" }
        return "T\(station) · \(machine)"
    }
}

/// One declared machine and its stations, as the hub lists them.
struct ToolMachine: Identifiable, Sendable, Equatable {
    struct Station: Identifiable, Sendable, Equatable {
        let number: Int
        let assembly: String?
        var id: Int { number }
    }

    let id: String
    let hasCapacity: Bool
    let changer: String?
    let stationCount: Int?
    let maxGauge: Double?
    let maxDiameter: Double?
    let maxMass: Double?
    let interface: String?
    let declaredBy: String?
    let declaredAt: Date?
    let declarations: Int
    let stale: Bool
    let stations: [Station]
    let loaded: Int
    let findings: [String]

    init(json: JSON) {
        id = json["machine"]?.string ?? ""
        let capacity = json["capacity"]
        hasCapacity = !(capacity?.isNull ?? true)
        let spec = capacity?["spec"]
        changer = spec?["changer"]?.string
        stationCount = spec?["stations"]?.int
        maxGauge = spec?["max_gauge_length_mm"]?.double
        maxDiameter = spec?["max_tool_diameter_mm"]?.double
        maxMass = spec?["max_mass_g"]?.double
        interface = spec?["spindle_interface"]?.string
        declaredBy = capacity?["by"]?.string
        declaredAt = capacity?["at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) }
        declarations = json["declarations"]?.int ?? 0
        stale = json["stale"]?.bool ?? false
        stations = (json["stations"]?.array ?? []).compactMap { station in
            station["station"]?.int.map { Station(number: $0, assembly: station["assembly"]?.string) }
        }
        loaded = json["loaded"]?.int ?? 0
        findings = json["findings"]?.strings ?? []
    }

    var emptyStations: [Int] { stations.filter { $0.assembly == nil }.map(\.number) }
}

/// The measurement form. Numbers go to the hub as typed, once they read as plain decimals.
struct ToolMeasureDraft: Sendable, Equatable {
    static let methods: [(String, String)] = [
        ("presetter", "PRESETTER"), ("on_machine_setter", "MACHINE SETTER"), ("touch_probe", "TOUCH PROBE"), ("manual", "MANUAL")
    ]

    var gauge = ""
    var diameter = ""
    /// Nothing is chosen until the person says how it was measured.
    var method = ""
    var instrument = ""
    /// Empty when it was not measured on a machine.
    var machine = ""
    var note = ""
    /// The digest of a file already stored in the shop, such as a presetter printout; empty for none.
    /// The app sets it from the add-artifact reply, never from typing.
    var evidence = ""

    private func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespaces) }

    var problems: [String] {
        var out: [String] = []
        if Format.decimal(gauge) == nil { out.append("Type the measured gauge length in millimetres, digits only.") }
        if !trimmed(diameter).isEmpty && Format.decimal(diameter) == nil { out.append("Type the measured diameter in millimetres, digits only, or leave it empty.") }
        if !Self.methods.contains(where: { $0.0 == method }) { out.append("Say how it was measured.") }
        if trimmed(instrument).isEmpty { out.append("Name the instrument.") }
        return out
    }

    var options: [LshOption]? {
        guard problems.isEmpty else { return nil }
        var options: [LshOption] = [.value("gauge-length", trimmed(gauge)), .value("method", method), .value("instrument", trimmed(instrument))]
        if !trimmed(diameter).isEmpty { options.append(.value("diameter", trimmed(diameter))) }
        if !trimmed(machine).isEmpty { options.append(.value("machine", trimmed(machine))) }
        if !evidence.isEmpty { options.append(.value("evidence", evidence)) }
        if !trimmed(note).isEmpty { options.append(.value("note", trimmed(note))) }
        return options
    }

    /// The media type an evidence file is stored under: the type the CLI or the system gives its
    /// extension, or a plain byte stream when neither knows it. The hub checks only that it is given.
    static func evidenceMediaType(_ file: URL) -> String {
        OfferDraft.mediaType(for: file) ?? "application/octet-stream"
    }
}

/// Minutes, a count or both, with a note (use) or a reason (life limit).
struct ToolAmountDraft: Sendable, Equatable {
    var minutes = ""
    var count = ""
    var text = ""
    /// True for a life limit, whose reason the hub requires.
    var textRequired = false

    private func trimmed(_ value: String) -> String { value.trimmingCharacters(in: .whitespaces) }

    var problems: [String] {
        var out: [String] = []
        let hasMinutes = !trimmed(minutes).isEmpty, hasCount = !trimmed(count).isEmpty
        if !hasMinutes && !hasCount { out.append("Give minutes, a count or both.") }
        if hasMinutes && Format.decimal(minutes) == nil { out.append("Type minutes as digits, such as 12.5.") }
        if hasCount && Format.wholeCount(count) == nil { out.append("Type the count as a whole number.") }
        if textRequired && trimmed(text).isEmpty { out.append("Give the reason.") }
        return out
    }

    func options(text name: String) -> [LshOption]? {
        guard problems.isEmpty else { return nil }
        var options: [LshOption] = []
        if !trimmed(minutes).isEmpty { options.append(.value("minutes", trimmed(minutes))) }
        if let count = Format.wholeCount(count) { options.append(.value("count", "\(count)")) }
        if !trimmed(text).isEmpty { options.append(.value(name, trimmed(text))) }
        return options
    }
}

/// One tool a job check names, with the station the job expects, if any.
struct JobToolPick: Sendable, Equatable {
    let assembly: String
    var station: Int?

    var option: LshOption { .value("tool", station.map { "\(assembly)@\($0)" } ?? assembly) }
}

/// What a job check was asked: its answer is shown only while the same machine, tools and stations are chosen.
struct JobCheckRequest: Sendable, Equatable {
    let machine: String
    let tools: [JobToolPick]
}

/// The new-assembly form: one physical cutter in one holder at one stick-out.
struct AssemblyDraft: Sendable, Equatable {
    var id = ""
    var cutter = ""
    var serial = ""
    var holder = ""
    var stickOut = ""
    var gaugeTolerance = ""
    var diameterTolerance = ""
    var mass = ""

    var problems: [String] {
        var out: [String] = []
        if !Format.isIdentifier(id) { out.append("Name the assembly with 1 to 64 characters from a to z, 0 to 9, - and _.") }
        if cutter.isEmpty { out.append("Choose the cutter definition.") }
        if !Format.isIdentifier(serial) { out.append("Give the cutter's serial with 1 to 64 characters from a to z, 0 to 9, - and _.") }
        if holder.isEmpty { out.append("Choose the holder definition.") }
        if Format.decimal(stickOut) == nil { out.append("Type the stick-out in millimetres.") }
        if Format.decimal(gaugeTolerance) == nil { out.append("Type the gauge length tolerance in millimetres.") }
        if Format.decimal(diameterTolerance) == nil { out.append("Type the diameter tolerance in millimetres.") }
        if !mass.trimmingCharacters(in: .whitespaces).isEmpty && Format.decimal(mass) == nil { out.append("Type the mass in grams, or leave it empty.") }
        return out
    }

    /// The specification file `lsh tooling assemble` reads; nil until the form reads.
    var spec: JSON? {
        guard problems.isEmpty, let stick = Format.decimal(stickOut), let gauge = Format.decimal(gaugeTolerance),
              let diameter = Format.decimal(diameterTolerance) else { return nil }
        var fields: [String: JSON] = [
            "cutter": .string(cutter), "serial": .string(serial), "holder": .string(holder),
            "stick_out_mm": .number(stick), "gauge_tolerance_mm": .number(gauge), "diameter_tolerance_mm": .number(diameter)
        ]
        if let grams = Format.decimal(mass) { fields["mass_g"] = .number(grams) }
        return .object(fields)
    }
}

/// Builds a specification object from typed text. It checks syntax only: a required number reads as
/// a plain decimal, a required text is not blank. A blank optional is left out of the object, never
/// sent as null or zero. Every other rule is the hub's.
struct SpecFields {
    private(set) var fields: [String: JSON] = [:]
    private(set) var problems: [String] = []

    static func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespaces) }

    mutating func number(_ key: String, _ text: String, _ problem: String) {
        if let value = Format.decimal(text) { fields[key] = .number(value) } else { problems.append(problem) }
    }

    mutating func optionalNumber(_ key: String, _ text: String, _ problem: String) {
        guard !Self.trimmed(text).isEmpty else { return }
        number(key, text, problem)
    }

    mutating func whole(_ key: String, _ text: String, _ problem: String) {
        if let value = Format.wholeCount(text) { fields[key] = .number(Double(value)) } else { problems.append(problem) }
    }

    mutating func text(_ key: String, _ text: String, _ problem: String) {
        let typed = Self.trimmed(text)
        if typed.isEmpty { problems.append(problem) } else { fields[key] = .string(typed) }
    }

    mutating func optionalText(_ key: String, _ text: String) {
        let typed = Self.trimmed(text)
        if !typed.isEmpty { fields[key] = .string(typed) }
    }

    /// A choice from a fixed list; nothing is chosen until the person chooses.
    mutating func choice(_ key: String, _ value: String, in options: [(String, String)], _ problem: String) {
        if options.contains(where: { $0.0 == value }) { fields[key] = .string(value) } else { problems.append(problem) }
    }

    mutating func problem(_ text: String) { problems.append(text) }

    /// A value built outside the typed fields, such as a holder's body rows.
    mutating func set(_ key: String, _ value: JSON) { fields[key] = value }

    var spec: JSON? { problems.isEmpty ? .object(fields) : nil }
}

/// What the hub says each tool form may send, from `lsh tooling overview`: the tip fields each
/// cutter kind takes and how many body rows a holder has. The app keeps no copy of these rules.
struct ToolFormFacts: Sendable, Equatable {
    struct CutterKind: Sendable, Equatable {
        let cornerRadius: Bool
        let pointAngle: Bool
        let tipDiameter: Bool
        /// Whether a cutter of this kind must be said to cut at its centre before it may plunge. False from an older hub.
        let centreCutting: Bool
    }

    let cutterKinds: [String: CutterKind]
    let fewestBodyRows: Int
    let mostBodyRows: Int
    /// The shop's materials the cutting data form offers: its stock records' and its machines',
    /// each once, in the hub's order. Empty when the hub gave none.
    let materials: [String]
    /// The hub's words for a material the person types; nil when the hub gave none.
    let otherMaterial: String?

    /// Nil when the hub gave no facts, or gave them in a shape the app does not read.
    init?(json: JSON?) {
        guard let json, let kinds = json["cutter_kinds"]?.array, !kinds.isEmpty,
              let fewest = json["holder_body_points"]?["fewest"]?.int,
              let most = json["holder_body_points"]?["most"]?.int else { return nil }
        var read: [String: CutterKind] = [:]
        for kind in kinds {
            guard let name = kind["kind"]?.string, let corner = kind["corner_radius"]?.bool,
                  let point = kind["point_angle"]?.bool, let tip = kind["tip_diameter"]?.bool else { return nil }
            read[name] = CutterKind(cornerRadius: corner, pointAngle: point, tipDiameter: tip,
                                    centreCutting: kind["centre_cutting"]?.bool ?? false)
        }
        cutterKinds = read
        fewestBodyRows = fewest
        mostBodyRows = most
        materials = json["materials"]?.strings ?? []
        otherMaterial = json["other_material"]?.string
    }

    func cutter(_ kind: String) -> CutterKind? { cutterKinds[kind] }

    /// Whether a defined cutter is said to cut at its centre, and so may be sent straight down into metal.
    /// Nil for a kind the hub does not ask it of.
    func centreCutting(_ spec: JSON) -> String? {
        let said = spec["centre_cutting"]?.bool
        guard said != nil || cutter(spec["kind"]?.string ?? "")?.centreCutting == true else { return nil }
        let choice = said.map { $0 ? "true" : "false" } ?? ""
        return CutterDraft.centreChoices.first { $0.0 == choice }?.1
    }
}

/// The refusal before sending when the app has not read the hub's form facts.
let noFormFacts = "The app has not read the hub's rules for this form. Close it, let the Tools section load, and open it again."

/// The define-cutter form. The kind picker shows the fields the hub says a kind takes; a field
/// hidden for the kind chosen keeps what was typed but is not sent. The rules are the hub's.
struct CutterDraft: Sendable, Equatable {
    static let kinds: [(String, String)] = [
        ("flat", "FLAT"), ("ball", "BALL"), ("bull_nose", "BULL-NOSE"), ("drill", "DRILL"),
        ("spot_drill", "SPOT DRILL"), ("chamfer", "CHAMFER"), ("engraving", "ENGRAVING")
    ]
    /// What the maker says about plunging. The empty choice leaves it unsaid.
    static let centreChoices: [(String, String)] = [("", "Not said"), ("true", "Yes"), ("false", "No")]

    /// The hub's facts for the kind chosen; nil until a kind is chosen and the facts are read.
    private var kindFacts: ToolFormFacts.CutterKind? { facts?.cutter(kind) }
    var takesCornerRadius: Bool { kindFacts?.cornerRadius ?? false }
    var takesPointAngle: Bool { kindFacts?.pointAngle ?? false }
    var takesTipDiameter: Bool { kindFacts?.tipDiameter ?? false }
    var takesCentreCutting: Bool { kindFacts?.centreCutting ?? false }

    /// From the hub's overview; without it the form sends nothing.
    var facts: ToolFormFacts?
    var id = ""
    var kind = ""
    var diameter = ""
    var shank = ""
    var flutes = ""
    var cuttingLength = ""
    var overallLength = ""
    var reach = ""
    var neck = ""
    var cornerRadius = ""
    var pointAngle = ""
    var tipDiameter = ""
    var substrate = ""
    var coating = ""
    var maker = ""
    var partNumber = ""
    var mass = ""
    var note = ""
    /// One of `centreChoices`.
    var centreCutting = ""

    private var built: SpecFields {
        var out = SpecFields()
        if !Format.isIdentifier(id) { out.problem("Name the cutter with 1 to 64 characters from a to z, 0 to 9, - and _.") }
        out.choice("kind", kind, in: Self.kinds, "Choose the kind of cutter.")
        out.number("diameter_mm", diameter, "Type the cutting diameter in millimetres, digits only.")
        out.number("shank_diameter_mm", shank, "Type the shank diameter in millimetres, digits only.")
        out.whole("flutes", flutes, "Type the number of flutes as a whole number.")
        out.number("cutting_length_mm", cuttingLength, "Type the cutting length in millimetres, digits only.")
        out.number("overall_length_mm", overallLength, "Type the overall length in millimetres, digits only.")
        out.optionalNumber("reach_mm", reach, "Type the reach in millimetres, digits only, or leave it empty.")
        out.optionalNumber("neck_diameter_mm", neck, "Type the neck diameter in millimetres, digits only, or leave it empty.")
        if facts == nil {
            out.problem(noFormFacts)
        } else if !kind.isEmpty && kindFacts == nil {
            out.problem("The hub does not list the kind \(kind). Choose another kind.")
        }
        if takesCornerRadius {
            out.optionalNumber("corner_radius_mm", cornerRadius, "Type the corner radius in millimetres, digits only.")
        }
        if takesPointAngle {
            out.optionalNumber("point_angle_deg", pointAngle, "Type the point angle in degrees, digits only.")
        }
        if takesTipDiameter {
            out.optionalNumber("tip_diameter_mm", tipDiameter, "Type the tip diameter in millimetres, digits only, or leave it empty.")
        }
        if takesCentreCutting && !centreCutting.isEmpty { out.set("centre_cutting", .bool(centreCutting == "true")) }
        out.text("substrate", substrate, "Name the cutter's material, such as carbide or HSS.")
        out.optionalText("coating", coating)
        out.optionalText("maker", maker)
        out.optionalText("part_number", partNumber)
        out.optionalNumber("mass_g", mass, "Type the mass in grams, digits only, or leave it empty.")
        out.optionalText("note", note)
        return out
    }

    var problems: [String] { built.problems }
    /// The specification file `lsh tooling define-cutter` reads; nil until the form reads.
    var spec: JSON? { built.spec }
}

/// One point of a holder's body profile, as typed.
struct HolderBodyRow: Identifiable, Sendable, Equatable {
    let id: UUID
    var z: String
    var radius: String

    init(z: String = "", radius: String = "") {
        id = UUID()
        self.z = z
        self.radius = radius
    }
}

/// The define-holder form. The body rows go to the hub in the order typed; nothing is sorted or added.
struct HolderDraft: Sendable, Equatable {
    static let kinds: [(String, String)] = [
        ("collet_chuck", "COLLET"), ("side_lock", "SIDE LOCK"), ("shrink_fit", "SHRINK FIT"),
        ("hydraulic", "HYDRAULIC"), ("milling_chuck", "MILLING CHUCK"), ("other", "OTHER")
    ]
    /// From the hub's overview: how many body rows a holder has. Without it the form sends nothing.
    var facts: ToolFormFacts?
    var id = ""
    var kind = ""
    var interface = ""
    var clampMin = ""
    var clampMax = ""
    var projection = ""
    var body = [HolderBodyRow(), HolderBodyRow()]
    var minGrip = ""
    var maker = ""
    var partNumber = ""
    var mass = ""

    var canAddRow: Bool { facts.map { body.count < $0.mostBodyRows } ?? false }
    var canRemoveRow: Bool { facts.map { body.count > $0.fewestBodyRows } ?? false }

    private var built: SpecFields {
        var out = SpecFields()
        if !Format.isIdentifier(id) { out.problem("Name the holder with 1 to 64 characters from a to z, 0 to 9, - and _.") }
        out.choice("kind", kind, in: Self.kinds, "Choose the kind of holder.")
        out.text("interface", interface, "Name the spindle interface, such as BT30.")
        out.number("clamp_min_mm", clampMin, "Type the smallest shank it clamps in millimetres, digits only.")
        out.number("clamp_max_mm", clampMax, "Type the largest shank it clamps in millimetres, digits only.")
        out.number("projection_mm", projection, "Type the projection to the gauge line in millimetres, digits only.")
        var points: [JSON] = []
        for (index, row) in body.enumerated() {
            guard let z = Format.decimal(row.z), let radius = Format.decimal(row.radius) else {
                out.problem("Body row \(index + 1): type z and radius in millimetres, digits only.")
                continue
            }
            points.append(.object(["z_mm": .number(z), "radius_mm": .number(radius)]))
        }
        out.set("body", .array(points))
        out.optionalNumber("min_grip_mm", minGrip, "Type the least grip in millimetres, digits only, or leave it empty.")
        out.optionalText("maker", maker)
        out.optionalText("part_number", partNumber)
        out.optionalNumber("mass_g", mass, "Type the mass in grams, digits only, or leave it empty.")
        if facts == nil { out.problem(noFormFacts) }
        return out
    }

    var problems: [String] { built.problems }
    /// The specification file `lsh tooling define-holder` reads; nil until the form reads.
    var spec: JSON? { built.spec }
}

/// The declare-capacity form for one machine. Each limit left empty stays undeclared; the hub then
/// says so in its findings.
struct CapacityDraft: Sendable, Equatable {
    static let changers: [(String, String)] = [("automatic", "AUTOMATIC"), ("manual", "MANUAL")]

    var changer = ""
    var stations = ""
    var maxGauge = ""
    var maxDiameter = ""
    var maxMass = ""
    var interface = ""

    init(changer: String = "", stations: String = "", maxGauge: String = "", maxDiameter: String = "",
         maxMass: String = "", interface: String = "") {
        self.changer = changer
        self.stations = stations
        self.maxGauge = maxGauge
        self.maxDiameter = maxDiameter
        self.maxMass = maxMass
        self.interface = interface
    }

    /// The capacity in force, as the hub lists it, to declare again with changes. Empty when there is none.
    init(current machine: ToolMachine) {
        self.init(changer: machine.changer ?? "", stations: machine.stationCount.map { "\($0)" } ?? "",
                  maxGauge: machine.maxGauge.map(Format.exact) ?? "", maxDiameter: machine.maxDiameter.map(Format.exact) ?? "",
                  maxMass: machine.maxMass.map(Format.exact) ?? "", interface: machine.interface ?? "")
    }

    private var built: SpecFields {
        var out = SpecFields()
        out.choice("changer", changer, in: Self.changers, "Say how tools reach the spindle.")
        out.whole("stations", stations, "Type the number of stations as a whole number.")
        out.optionalNumber("max_gauge_length_mm", maxGauge, "Type the longest gauge length in millimetres, digits only, or leave it empty.")
        out.optionalNumber("max_tool_diameter_mm", maxDiameter, "Type the largest tool diameter in millimetres, digits only, or leave it empty.")
        out.optionalNumber("max_mass_g", maxMass, "Type the heaviest tool in grams, digits only, or leave it empty.")
        out.optionalText("spindle_interface", interface)
        return out
    }

    var problems: [String] { built.problems }
    /// The specification file `lsh tooling declare-capacity` reads; nil until the form reads.
    var spec: JSON? { built.spec }
}

/// The record-cutting-data form for one cutter definition.
struct CuttingDataDraft: Sendable, Equatable {
    static let truths: [(String, String)] = [("declared", "DECLARED"), ("simulated", "SIMULATED"), ("measured", "MEASURED")]

    var material = ""
    /// Empty when the data is for any machine.
    var machine = ""
    var truth = ""
    var source = ""
    /// Empty when no R&D practice is named.
    var practice = ""
    var rpm = ""
    var feed = ""
    var plunge = ""
    var stepdown = ""
    var stepover = ""
    /// True once the person chose the hub's words for another material, to type its name.
    var typesOtherMaterial = false

    /// The material picker's tag for the hub's "Other…" choice; never a material name.
    static let otherMaterialTag = "\u{0}other"

    /// What the material picker shows: the material when the hub lists it, nothing before a choice,
    /// and the "Other…" tag for a material typed by hand, or preset and not in the hub's list.
    func materialSelection(in materials: [String]) -> String {
        if !typesOtherMaterial && (material.isEmpty || materials.contains(material)) { return material }
        return Self.otherMaterialTag
    }

    /// A choice in the material picker: one of the hub's materials, or "Other…", which keeps a typed
    /// name and clears a listed one for the person to type.
    mutating func chooseMaterial(_ value: String, in materials: [String]) {
        if value == Self.otherMaterialTag {
            if materials.contains(material) { material = "" }
            typesOtherMaterial = true
        } else {
            material = value
            typesOtherMaterial = false
        }
    }

    private var built: SpecFields {
        var out = SpecFields()
        out.text("material", material, "Name the material, such as 6061-T6.")
        out.optionalText("machine", machine)
        out.choice("truth", truth, in: Self.truths, "Say where the data came from: declared, simulated or measured.")
        out.text("source", source, "Say where it came from in words, such as a catalogue page.")
        out.optionalText("practice", practice)
        out.number("spindle_rpm", rpm, "Type the spindle speed in rpm, digits only.")
        out.number("feed_mm_min", feed, "Type the feed in mm/min, digits only.")
        out.number("plunge_mm_min", plunge, "Type the plunge feed in mm/min, digits only.")
        out.optionalNumber("stepdown_mm", stepdown, "Type the depth of cut in millimetres, digits only, or leave it empty.")
        out.optionalNumber("stepover_mm", stepover, "Type the width of cut in millimetres, digits only, or leave it empty.")
        return out
    }

    var problems: [String] { built.problems }
    /// The specification file `lsh tooling record-cutting-data` reads; nil until the form reads.
    var spec: JSON? { built.spec }
}

/// One R&D practice in force in the shop, as `lsh research practices` lists it, for the cutting data picker.
/// Nothing is filtered: the hub refuses a practice whose evidence does not match the data's label.
struct PracticeChoice: Identifiable, Sendable, Equatable {
    let id: String
    let statement: String
    let subject: String
    let evidence: String

    /// Every practice in the hub's answer, in identifier order.
    static func list(_ answer: JSON) -> [PracticeChoice] {
        (answer.object ?? [:]).sorted { $0.key < $1.key }.map { id, practice in
            PracticeChoice(id: id, statement: practice["statement"]?.string ?? "",
                           subject: practice["subject"]?.string ?? "", evidence: practice["evidence"]?.string ?? "")
        }
    }
}

// MARK: - Jobs

/// Text the hub gave for one value: a quantity's own `text`, a string as it is, a plain number exactly as
/// sent, with no rounding or grouping; any other value shows as "—". The one change made to the hub's words
/// is showing its UTC times in local time.
enum JobText {
    /// A time as the app shows it, in local time: the one format `ToolText.date` and the hub's sentences share.
    static func localTime(_ date: Date) -> String { date.formatted(date: .abbreviated, time: .shortened) }

    /// The hub's sentence with every RFC 3339 UTC time in it shown in local time. A sentence with no such
    /// time, or a time that does not parse, comes back unchanged.
    static func localTimes(in text: String) -> String {
        guard let pattern = utcPattern else { return text }
        var shown = text
        for match in pattern.matches(in: text, range: NSRange(text.startIndex..., in: text)).reversed() {
            guard let range = Range(match.range, in: text) else { continue }
            let stamp = String(text[range])
            guard let date = (try? fractionalUTC.parse(stamp)) ?? (try? wholeUTC.parse(stamp)),
                  let target = Range(match.range, in: shown) else { continue }
            shown.replaceSubrange(target, with: localTime(date))
        }
        return shown
    }

    // Made once: the Jobs list reads times on every row each time it is drawn.
    private static let utcPattern = try? NSRegularExpression(pattern: #"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z"#)
    private static let wholeUTC = Date.ISO8601FormatStyle()
    private static let fractionalUTC = Date.ISO8601FormatStyle(includingFractionalSeconds: true)

    static func of(_ value: JSON?) -> String {
        guard let value else { return "—" }
        if let text = value["text"]?.string { return text }
        if let text = value.string { return text.isEmpty ? "—" : text }
        if let whole = value.int { return "\(whole)" }
        if let number = value.double { return Format.exact(number) }
        if let flag = value.bool { return flag ? "Yes" : "No" }
        return "—"
    }

    /// A raw millimetre figure the hub sent as a plain number, such as a library tool's stick-out,
    /// printed exactly as sent.
    static func mm(_ value: JSON?) -> String {
        guard let number = value?.double else { return "—" }
        return "\(Format.exact(number)) mm"
    }

    /// Plain numbers the hub sent as a list, such as a fixture corner, printed exactly and joined.
    static func numbers(_ value: JSON?) -> String {
        let numbers = value?.doubles ?? []
        return numbers.isEmpty ? "—" : numbers.map { Format.exact($0) }.joined(separator: ", ")
    }

    /// The length of a list the hub sent; "—" when it sent none, so a check that did not run never reads as zero.
    static func count(_ value: JSON?) -> String {
        guard let items = value?.array else { return "—" }
        return "\(items.count)"
    }
}

/// One action the hub says it would accept now, with its reason when not.
struct JobAllowed: Sendable, Equatable {
    let action: String
    let allowed: Bool
    let reason: String?
    /// For `declare_stock` and `declare_fixture`: the record id the gate wants, and the shop tenant.
    let recordID: String?
    let tenant: String?
    /// For `qualify`: the step the hub records next. For `qualification_export`: the step the program is for.
    let step: Int?
    /// The hub says there is nothing left to do for this action, so the app does not offer it.
    let done: Bool
    /// For `inspect_geometry`: the part whose page inspects the revision.
    let part: String?

    init(json: JSON) {
        action = json["action"]?.string ?? ""
        allowed = json["allowed"]?.bool ?? false
        reason = json["reason"]?.string
        recordID = json["record_id"]?.string
        tenant = json["tenant"]?.string
        step = json["step"]?.int
        done = json["done"]?.bool ?? false
        part = json["part"]?.string
    }

    /// The entry for one action, or nil when the hub did not list it (so the app does not offer it).
    static func find(_ action: String, in list: [JobAllowed]) -> JobAllowed? { list.first { $0.action == action } }
}

/// A short line about one pipeline result, as `job.list` and `job.show` give it.
struct JobResultBrief: Identifiable, Sendable, Equatable {
    let id: String
    let version: String
    let state: String
    let stateText: String
    let passed: Bool
    let blocking: Int
    let uncertain: Int
    let at: JSON
    let by: String?

    init(json: JSON) {
        id = json["result"]?.string ?? ""
        version = json["version"]?.string ?? ""
        state = json["state"]?.string ?? ""
        stateText = json["state_text"]?.string ?? ""
        passed = json["passed"]?.bool ?? false
        blocking = json["blocking"]?.int ?? 0
        uncertain = json["uncertain"]?.int ?? 0
        at = json["at_ms"] ?? .null
        by = json["by"]?.string
    }
}

/// One job as `lsh job list` gives it.
struct JobRow: Identifiable, Sendable, Equatable {
    let id: String
    let part: String
    let partName: String?
    let revision: String
    let version: String
    let versions: Int
    let machine: String?
    let state: String
    let stateText: String
    let latestResult: JobResultBrief?

    init(json: JSON) {
        id = json["job"]?.string ?? ""
        part = json["part"]?.string ?? ""
        partName = json["part_name"]?.string
        revision = json["revision"]?.string ?? ""
        version = json["version"]?.string ?? ""
        versions = json["versions"]?.int ?? 0
        machine = json["machine"]?.string
        state = json["state"]?.string ?? ""
        stateText = json["state_text"]?.string ?? ""
        latestResult = json["latest_result"].flatMap { $0.isNull ? nil : JobResultBrief(json: $0) }
    }

    static func list(_ metadata: JSON) -> [JobRow] { (metadata["jobs"]?.array ?? []).map(JobRow.init(json:)) }
}

/// One imported version of a job, as `lsh job show` lists them, oldest first.
struct JobVersionRow: Identifiable, Sendable, Equatable {
    let id: String
    /// Its place among the job's versions, 1 for the first.
    let number: Int
    let revision: String
    let machine: String?
    let libraryTools: [JSON]
    let by: String
    let at: JSON
    let latest: Bool

    init(json: JSON, number: Int) {
        id = json["version"]?.string ?? ""
        self.number = number
        revision = json["revision"]?.string ?? ""
        machine = json["machine"]?.string
        libraryTools = json["library_tools"]?.array ?? []
        by = json["by"]?.string ?? ""
        at = json["at_ms"] ?? .null
        latest = json["latest"]?.bool ?? false
    }
}

/// One job version's declaration, versions and results, as `lsh job show` gives them.
struct JobDeclaration: Sendable, Equatable {
    let job: String
    let part: String
    let version: String
    let revision: String
    let machine: String?
    /// Label and the hub's text for each header row.
    let header: [SheetRow]
    let stock: JSON
    let fixtures: [JSON]
    let tools: [JSON]
    let operations: [JSON]
    let versions: [JobVersionRow]
    /// Newest first, as the hub lists them.
    let results: [JobResultBrief]

    init(metadata: JSON) {
        job = metadata["job"]?.string ?? ""
        part = metadata["part"]?.string ?? ""
        version = metadata["version"]?.string ?? ""
        revision = metadata["revision"]?.string ?? ""
        machine = metadata["machine"]?.string
        header = SheetRow.rows(metadata["header"])
        stock = metadata["stock"] ?? .null
        fixtures = metadata["fixtures"]?.array ?? []
        tools = metadata["tools"]?.array ?? []
        operations = metadata["operations"]?.array ?? []
        // A job file imported again to go back to it is listed once, at its last place.
        let imported = (metadata["versions"]?.array ?? []).enumerated().map { JobVersionRow(json: $1, number: $0 + 1) }
        versions = imported.filter { row in !imported.contains { $0.id == row.id && $0.number > row.number } }
        results = (metadata["results"]?.array ?? []).map(JobResultBrief.init(json:))
    }

    static func == (lhs: JobDeclaration, rhs: JobDeclaration) -> Bool {
        lhs.job == rhs.job && lhs.version == rhs.version && lhs.results == rhs.results && lhs.versions == rhs.versions
            && lhs.header == rhs.header
    }

    /// The newest result of this version, as the hub lists them.
    var latestResult: JobResultBrief? { results.first { $0.version == version } }
}

/// One of the seven stages of a result.
struct JobStage: Identifiable, Sendable, Equatable {
    let id: String
    let title: String
    /// done, stopped or not_reached.
    let state: String
    /// Why it stopped, in the hub's plain words where it knows the engine's text.
    let text: String?
    /// The engine's own words for the stop.
    let engineText: String?
    let digest: String?

    init(json: JSON) {
        id = json["stage"]?.string ?? ""
        title = json["title"]?.string ?? ""
        state = json["state"]?.string ?? ""
        text = json["text"]?.string
        engineText = json["engine_text"]?.string
        digest = json["digest"]?.string
    }
}

/// One finding of a result, read by the hub from the stored reports.
struct JobFinding: Identifiable, Sendable, Equatable {
    let id: String
    let stage: String
    let severity: String
    let code: String
    let operation: String?
    let move: Int?
    let detail: String?
    let cannotAccept: Bool
    let cannotAcceptText: String?
    /// Whether the hub's record leaves this finding open to acceptance, and why not when it does not.
    /// Who may accept is the `accept_finding` entry of the result's `allowed` list.
    let acceptable: Bool
    let acceptableText: String?
    /// Who accepted it, when and why; nil while it is not accepted.
    let acceptedBy: String?
    let acceptedAt: JSON
    let acceptedReason: String?

    init(json: JSON) {
        id = json["id"]?.string ?? ""
        stage = json["stage"]?.string ?? ""
        severity = json["severity"]?.string ?? ""
        code = json["code"]?.string ?? ""
        operation = json["operation"]?.string
        move = json["move_index"]?.int
        detail = json["detail"]?.string
        cannotAccept = json["cannot_accept"]?.bool ?? false
        cannotAcceptText = json["cannot_accept_text"]?.string
        acceptable = json["acceptable"]?.bool ?? false
        acceptableText = json["acceptable_text"]?.string
        let acceptance = json["acceptance"].flatMap { $0.isNull ? nil : $0 }
        acceptedBy = acceptance?["by"]?.string
        acceptedAt = acceptance?["at_ms"] ?? .null
        acceptedReason = acceptance?["reason"]?.string
    }
}

/// One tool in a tool check: where the job expects it, where it is, and the hub's reasons.
struct JobToolCheckRow: Identifiable, Sendable, Equatable {
    let id: String
    let expectedStation: Int?
    let station: Int?
    let passed: Bool
    let reasons: [String]

    init(json: JSON) {
        id = json["assembly"]?.string ?? ""
        expectedStation = json["expected_station"]?.int
        station = json["station"]?.int
        passed = json["passed"]?.bool ?? false
        reasons = json["reasons"]?.strings ?? []
    }
}

/// A tool check as the hub recorded it at run time or answers it now.
struct JobToolCheck: Sendable, Equatable {
    /// passed, failed, not_applicable or unknown.
    let status: String
    let statusText: String
    let machine: String?
    /// Why the hub could not check the machine as a whole, such as a machine with no tool capacity.
    let reasons: [String]
    let tools: [JobToolCheckRow]

    init(json: JSON) {
        status = json["status"]?.string ?? ""
        statusText = json["status_text"]?.string ?? ""
        machine = json["machine"]?.string
        reasons = json["reasons"]?.strings ?? []
        tools = (json["tools"]?.array ?? []).map(JobToolCheckRow.init(json:))
    }
}

/// One pipeline result, as `lsh job result` gives it.
struct JobResult: Sendable, Equatable {
    let id: String
    let job: String
    let version: String
    let manifest: String
    let state: String
    let stateText: String
    let passed: Bool
    let stages: [JobStage]
    let findings: [JobFinding]
    let findingsTruncated: Bool
    let blocking: Int
    let uncertain: Int
    let facts: JSON
    let operations: [JSON]
    let reports: JSON
    let library: [JSON]
    let toolCheckAtRun: JobToolCheck
    let toolCheckNow: JobToolCheck
    let work: JSON
    let engine: Int?
    let engineCurrent: Bool?
    let rechecks: [JSON]
    let recordings: [JSON]
    let allowed: [JobAllowed]

    init(metadata: JSON) {
        id = metadata["result"]?.string ?? ""
        job = metadata["job"]?.string ?? ""
        version = metadata["version"]?.string ?? ""
        manifest = metadata["manifest"]?.string ?? ""
        state = metadata["state"]?.string ?? ""
        stateText = metadata["state_text"]?.string ?? ""
        passed = metadata["passed"]?.bool ?? false
        stages = (metadata["stages"]?.array ?? []).map(JobStage.init(json:))
        findings = (metadata["findings"]?.array ?? []).map(JobFinding.init(json:))
        findingsTruncated = metadata["findings_truncated"]?.bool ?? false
        blocking = metadata["finding_counts"]?["blocking"]?.int ?? 0
        uncertain = metadata["finding_counts"]?["uncertain"]?.int ?? 0
        facts = metadata["facts"] ?? .null
        operations = metadata["operations"]?.array ?? []
        reports = metadata["reports"] ?? .null
        library = metadata["library"]?.array ?? []
        toolCheckAtRun = JobToolCheck(json: metadata["tool_check"]?["at_run"] ?? .null)
        toolCheckNow = JobToolCheck(json: metadata["tool_check"]?["now"] ?? .null)
        work = metadata["work"] ?? .null
        engine = metadata["engine"]?.int
        engineCurrent = metadata["engine_current"]?.bool
        rechecks = metadata["rechecks"]?.array ?? []
        recordings = metadata["recordings"]?.array ?? []
        allowed = (metadata["allowed"]?.array ?? []).map(JobAllowed.init(json:))
    }

    func allows(_ action: String) -> JobAllowed? { JobAllowed.find(action, in: allowed) }

    /// How many program mismatches the stored decode agreement lists; "—" when the hub sent none,
    /// because the run stopped before the comparison.
    var mismatchesText: String { JobText.count(reports["mismatches"]) }

    /// How many disagreements the stored stage 8 report lists; "—" when stage 8 did not run.
    var disagreementsText: String { JobText.count(reports["stage8"]?["disagreements"]) }
}

// MARK: - Setup sheet

/// A label and the hub's text for it, as one line of the setup sheet.
struct SheetRow: Sendable, Equatable {
    let label: String
    let value: String

    static func rows(_ json: JSON?) -> [SheetRow] {
        (json?.array ?? []).map { SheetRow(label: $0["label"]?.string ?? "", value: JobText.of($0["value"])) }
    }
}

/// One fixture on the setup sheet: its box in the frame it names, and in the work offset's frame
/// where the hub converted it.
struct SheetFixture: Sendable, Equatable {
    let id: String
    let frameText: String
    let minText: String
    let maxText: String
    let contactText: String
    let convertedFrameText: String?
    let convertedMinText: String?
    let convertedMaxText: String?
    let convertedText: String
    let recordText: String

    init(json: JSON) {
        id = json["record_id"]?.string ?? ""
        frameText = JobText.of(json["frame_text"])
        minText = JobText.of(json["min_text"])
        maxText = JobText.of(json["max_text"])
        contactText = JobText.of(json["contact_text"])
        let converted = json["converted"].flatMap { $0.isNull ? nil : $0 }
        convertedFrameText = converted?["frame_text"]?.string
        convertedMinText = converted?["min_text"]?.string
        convertedMaxText = converted?["max_text"]?.string
        convertedText = JobText.of(json["converted_text"])
        recordText = JobText.of(json["record_text"])
    }

    /// The corners converted to the machine, under the frame the hub names for them, such as "machine
    /// coordinates": they are not measured from the work offset. Or why the hub did not convert them.
    var convertedCorners: String {
        guard let frame = convertedFrameText, let min = convertedMinText, let max = convertedMaxText else { return convertedText }
        return "In \(frame):\n\(min)\nto \(max)"
    }
}

/// One tool on the setup sheet: as the program was verified with it, and as the shop has it now.
struct SheetTool: Sendable, Equatable {
    let station: String
    let id: String
    let sourceText: String
    let cutterText: String
    let holder: String
    let stickOut: String
    let declaredGauge: String
    /// How the program takes the tool's length: "G43 H1", or "No G43". Empty in an older sheet.
    let lengthComp: String
    /// The diameter measured with that length, or empty when none was.
    let diameterAtRun: String
    let measuredAtRun: String
    let statusAtRun: String
    let measuredNow: String
    let statusNow: String
    /// True, false, or nil when there is nothing to compare with.
    let changed: Bool?
    let changedText: String

    init(json: JSON) {
        station = json["station"]?.int.map { "T\($0)" } ?? "—"
        id = json["record_id"]?.string ?? ""
        sourceText = JobText.of(json["source_text"])
        cutterText = json["cutter_text"]?.string ?? JobText.of(json["diameter"])
        holder = JobText.of(json["holder"])
        stickOut = JobText.of(json["stick_out"])
        declaredGauge = JobText.of(json["declared_gauge_length"])
        lengthComp = json["length_comp"]?["short"]?.string ?? ""
        diameterAtRun = json["at_run"]?["measured_diameter"]?["text"]?.string ?? ""
        measuredAtRun = JobText.of(json["at_run"]?["measured_text"])
        statusAtRun = JobText.of(json["at_run"]?["status_text"])
        let now = json["now"].flatMap { $0.isNull ? nil : $0 }
        measuredNow = JobText.of(now?["measured_text"])
        statusNow = JobText.of(now?["status_text"])
        changed = json["changed"]?.bool
        changedText = JobText.of(json["changed_text"])
    }
}

/// One operation on the setup sheet, in the order it runs, with the hub's key settings.
struct SheetOperation: Sendable, Equatable {
    let number: Int
    let id: String
    let station: String
    let strategyText: String
    let time: String
    let settings: [SheetRow]

    init(json: JSON) {
        number = json["number"]?.int ?? 0
        id = json["id"]?.string ?? ""
        station = json["station"]?.int.map { "T\($0)" } ?? "—"
        strategyText = JobText.of(json["strategy_text"])
        time = JobText.of(json["time"])
        settings = SheetRow.rows(json["settings"])
    }
}

/// The setup sheet of one result, as `lsh job setup-sheet` gives it. The app lays it out and prints
/// it; every word and number is the hub's. Labels in `stockRows` and `workZeroRows` are layout only.
struct JobSetupSheet: Sendable, Equatable {
    let result: String
    let job: String
    let released: Bool
    let releaseText: String
    let resultStateText: String
    let header: [SheetRow]
    let stockRows: [SheetRow]
    let workZeroRows: [SheetRow]
    let workZeroRule: String
    let fixtures: [SheetFixture]
    let tools: [SheetTool]
    let toolsChanged: Bool
    let operations: [SheetOperation]
    let totalTime: String
    let timeNote: String
    let atTheMachine: [String]
    let footer: [SheetRow]
    let sheetDigest: String
    /// The release digest after release; nil before.
    let releaseDigest: String?
    /// What the hub says beside the sheet, such as a tool that changed since the run, or since the release.
    let findings: [String]
    /// The qualification step this sheet was stored for, with the program saved for that step only.
    let qualificationStep: Int?
    /// Whether the hub stored this sheet earlier, so its measurements are from then.
    var isStored: Bool { released || qualificationStep != nil }
    /// What the "now" column holds: a stored sheet's was read when it was stored.
    var nowTitle: String {
        released ? "Measured at the release, status" : isStored ? "Measured when the program was saved, status" : "Measured now, status"
    }

    init(metadata: JSON, findings: [String] = []) {
        let sheet = metadata["sheet"] ?? .null
        result = sheet["result"]?.string ?? ""
        job = sheet["job"]?.string ?? ""
        released = sheet["released"]?.bool ?? false
        releaseText = JobText.of(sheet["release_text"])
        resultStateText = JobText.of(sheet["result_state_text"])
        header = SheetRow.rows(sheet["header"])
        let stock = sheet["stock"] ?? .null
        var stockRows = [
            SheetRow(label: "Record", value: JobText.of(stock["record_id"])),
            SheetRow(label: "Record material", value: stock["record_material"]?.string ?? JobText.of(stock["record_text"])),
            SheetRow(label: "Cutting material", value: JobText.of(stock["cutting_material_text"])),
            SheetRow(label: "Shape", value: JobText.of(stock["shape_text"])),
            SheetRow(label: "Size", value: JobText.of(stock["size_text"])),
            SheetRow(label: "Record agrees", value: JobText.of(stock["agreement_text"])),
        ]
        if let inner = stock["inner_text"]?.string { stockRows.append(SheetRow(label: "Certain stock", value: inner)) }
        self.stockRows = stockRows
        let zero = sheet["work_zero"] ?? .null
        let frame = zero["frame_text"]?.string
        var workZeroRows = [SheetRow(label: "Work offset", value: JobText.of(zero["code"]))]
        // What the controller must hold, apart from where the part is. A sheet stored before the
        // hub gave it has neither row.
        if let register = zero["register"]?["text"]?.string {
            workZeroRows.append(SheetRow(label: "Controller register", value: register))
        }
        if let assumes = zero["register"]?["assumes"]?.string {
            workZeroRows.append(SheetRow(label: "Register assumes", value: assumes))
        }
        workZeroRows += [
            SheetRow(label: "Planned origin", value: JobText.of(zero["origin_text"]) + (frame.map { ", in \($0)" } ?? "")),
            SheetRow(label: "Part X axis", value: JobText.of(zero["x_axis_text"])),
            SheetRow(label: "Part Z axis", value: JobText.of(zero["z_axis_text"])),
            SheetRow(label: "Part origin", value: JobText.of(zero["part_origin"]?["text"])),
        ]
        self.workZeroRows = workZeroRows
        workZeroRule = JobText.of(zero["rule"])
        fixtures = (sheet["fixtures"]?.array ?? []).map(SheetFixture.init(json:))
        tools = (sheet["tools"]?.array ?? []).map(SheetTool.init(json:))
        toolsChanged = sheet["tools_changed"]?.bool ?? false
        operations = (sheet["operations"]?.array ?? []).map(SheetOperation.init(json:))
        totalTime = JobText.of(sheet["time"]?["total"])
        timeNote = JobText.of(sheet["time"]?["note"])
        atTheMachine = sheet["at_the_machine"]?.strings ?? []
        footer = SheetRow.rows(sheet["footer"])
        sheetDigest = metadata["sheet_digest"]?.string ?? ""
        releaseDigest = sheet["release"]?["digest"]?.string
        qualificationStep = sheet["qualification_export"]?["step"]?.int
        self.findings = findings
    }
}

/// A setup sheet to print or save, with the time the hub was asked for it.
struct PaperSheet: Sendable, Equatable {
    let sheet: JobSetupSheet
    let readAt: Date

    /// At the head of every page. Paper does not change when the shop does, so it says how old it is. A
    /// released sheet is as old as its release, however lately it was read: the hub stored it then.
    var readLine: String {
        let read = JobText.localTime(readAt)
        guard sheet.isStored else {
            return "Read from the hub \(read). A tool, work offset or release changed since then is not on this page."
        }
        let then = sheet.released ? "the release" : "when the program was saved"
        return sheet.findings.isEmpty
            ? "Measurements are from \(then), not from today. When read on \(read), the hub named no tool changed since."
            : "Measurements are from \(then), not from today. Page 1 says what the hub named as changed by \(read)."
    }

    /// What to say before this goes to paper: why a stored sheet is not how the shop stands, in the
    /// hub's words. Nil when the hub said nothing.
    var warning: String? {
        sheet.isStored && !sheet.findings.isEmpty ? sheet.findings.joined(separator: "\n") : nil
    }
}

// MARK: - Release gate

/// One of the hub's checks before the gate: passed, failed or not_checked, with the hub's text.
struct JobGateCheck: Identifiable, Sendable, Equatable {
    let id: String
    let title: String
    let state: String
    let text: String

    init(json: JSON) {
        id = json["check"]?.string ?? ""
        title = json["title"]?.string ?? ""
        state = json["state"]?.string ?? ""
        text = json["text"]?.string ?? ""
    }
}

/// One of the gate's eight conditions: passed, failed or not_run, with each failure in the hub's words.
struct JobGateCondition: Identifiable, Sendable, Equatable {
    struct Failure: Sendable, Equatable {
        let kind: String
        let text: String
    }

    let id: Int
    let title: String
    let state: String
    let text: String
    let failures: [Failure]

    init(json: JSON) {
        id = json["number"]?.int ?? 0
        title = json["title"]?.string ?? ""
        state = json["state"]?.string ?? ""
        text = json["text"]?.string ?? ""
        failures = (json["failures"]?.array ?? []).map {
            Failure(kind: $0["kind"]?.string ?? "", text: $0["text"]?.string ?? "")
        }
    }
}

/// One of the four qualification steps for a shop machine, profile and post.
struct JobQualificationStep: Identifiable, Sendable, Equatable {
    let id: Int
    let title: String
    let recorded: Bool
    let by: String?
    let at: JSON
    let evidence: String?
    let note: String?

    init(json: JSON) {
        id = json["step"]?.int ?? 0
        title = json["title"]?.string ?? ""
        recorded = json["recorded"]?.bool ?? false
        by = json["by"]?.string
        at = json["at_ms"] ?? .null
        evidence = json["evidence"]?.string
        note = json["note"]?.string
    }
}

/// The qualification the hub reads for a result: what it is keyed to, each step and the next.
struct JobQualification: Sendable, Equatable {
    /// incomplete, qualified, no_machine or unknown.
    let status: String
    let statusText: String
    /// The key's fields as label and the hub's value, in a fixed order.
    let key: [SheetRow]
    let steps: [JobQualificationStep]
    let nextStep: Int?

    /// The label of the key's one digest row, which the views show as a digest.
    static let digestLabel = "Profile digest"

    init(json: JSON) {
        status = json["status"]?.string ?? ""
        statusText = json["status_text"]?.string ?? ""
        let key = json["key"] ?? .null
        self.key = key == .null ? [] : [
            ("Shop machine", "machine"), ("Machine profile", "machine_profile_id"), ("Profile version", "machine_profile_version"),
            (Self.digestLabel, "machine_profile_digest"), ("Dialect", "dialect_id"), ("Post version", "post_version")
        ].map { SheetRow(label: $0.0, value: JobText.of(key[$0.1])) }
        steps = (json["steps"]?.array ?? []).map(JobQualificationStep.init(json:))
        nextStep = json["next_step"]?.int
    }
}

/// One export of a result: the release and the files it stored, who and when. The release digest is
/// not unique: two exports of one result with the same approvers have the same one. So the identity is
/// the export's place in the hub's list, oldest first.
struct JobRelease: Identifiable, Sendable, Equatable {
    let id: Int
    let release: String
    let program: String
    let evidence: String
    let sheet: String
    /// The shop tenant the release was judged against.
    let shop: String
    let by: String
    let at: String
    let atMs: JSON
    /// That the approval behind it was taken back since, in the hub's words; nil when it was not.
    let withdrawnText: String?

    init(json: JSON, position: Int) {
        id = position
        withdrawnText = json["approval_withdrawn_text"]?.string
        release = json["release"]?.string ?? ""
        shop = json["shop"]?.string ?? ""
        atMs = json["at_ms"] ?? .null
        program = json["program"]?.string ?? ""
        evidence = json["evidence"]?.string ?? ""
        sheet = json["sheet"]?.string ?? ""
        by = json["by"]?.string ?? ""
        at = json["at"]?.string ?? ""
    }
}

/// What the Gate tab offers a reader the sourcing policy does not name, while a named person's act is still
/// to do. Anyone on staff may declare the first policy; after that only a person it names may change it.
enum ApproverRoute: Sendable, Equatable {
    /// No policy is declared: the reader can declare one.
    case declare
    /// A policy names these people: one of them must add the reader.
    case ask([String])
}

/// The release gate for one result, as `lsh job gate` gives it. Every word is the hub's; the app
/// shows each check and condition in order and offers only the actions in `allowed`.
struct JobGate: Sendable, Equatable {
    let result: String
    let job: String
    let manifest: String
    let summary: String
    let passed: Bool
    /// The gate's state now, a hub word (`passed`, `failed`, `not_run`), and its line in the hub's words.
    /// An earlier release does not change it.
    let state: String
    let stateText: String
    /// What did not pass, by name, once, when the gate does not pass.
    let failedText: String?
    /// Whether this result was ever exported: a separate fact from the gate's state now.
    let released: Bool
    let program: String?
    /// The release digest an export now would record, when the gate passes. Not a stored release:
    /// those are in `releases`.
    let releaseIfExported: String?
    /// Why the gate was not run, when it was not.
    let notRun: String?
    let beforeGate: [JobGateCheck]
    let conditions: [JobGateCondition]
    /// What is still needed before export, one line each in the hub's words.
    let needed: [String]
    let approvals: [JSON]
    /// The part's requirements the hub could not check, in its words: an approval covers them.
    let requirementsNotChecked: [String]
    let acceptances: [JSON]
    let qualification: JobQualification
    let allowed: [JobAllowed]
    let releases: [JobRelease]
    /// Whether the sourcing policy names the person reading; false when no policy is declared.
    let readerIsApprover: Bool
    /// The people the sourcing policy names; nil when no policy is declared.
    let approvers: [String]?

    init(metadata: JSON, summary: String = "") {
        result = metadata["result"]?.string ?? ""
        job = metadata["job"]?.string ?? ""
        manifest = metadata["manifest"]?.string ?? ""
        self.summary = summary
        passed = metadata["passed"]?.bool ?? false
        state = metadata["state"]?.string ?? "unknown"
        stateText = metadata["state_text"]?.string ?? ""
        failedText = metadata["failed_text"]?.string
        released = metadata["released"]?.bool ?? false
        program = metadata["program"]?.string
        releaseIfExported = metadata["release_digest"]?.string
        notRun = metadata["not_run"]?.string
        beforeGate = (metadata["before_gate"]?.array ?? []).map(JobGateCheck.init(json:))
        conditions = (metadata["conditions"]?.array ?? []).map(JobGateCondition.init(json:))
        needed = metadata["needed"]?.strings ?? []
        approvals = metadata["approvals"]?.array ?? []
        requirementsNotChecked = metadata["requirements_not_checked"]?.array?.compactMap(\.string) ?? []
        acceptances = metadata["acceptances"]?.array ?? []
        qualification = JobQualification(json: metadata["qualification"] ?? .null)
        allowed = (metadata["allowed"]?.array ?? []).map(JobAllowed.init(json:))
        releases = (metadata["releases"]?.array ?? []).enumerated().map { JobRelease(json: $1, position: $0) }
        readerIsApprover = metadata["reader_is_approver"]?.bool ?? false
        approvers = metadata["approvers"]?.array?.compactMap(\.string)
    }

    func allows(_ action: String) -> JobAllowed? { JobAllowed.find(action, in: allowed) }

    /// Nil when the reader is named in the sourcing policy, or no named person's act is left to do (a
    /// released, finished gate does not ask); otherwise how the reader can become an approver.
    var approverRoute: ApproverRoute? {
        let waiting = allowed.contains { ["accept_finding", "approve", "qualify", "qualification_export"].contains($0.action) && !$0.done }
        guard !readerIsApprover, waiting else { return nil }
        return approvers.map { .ask($0) } ?? .declare
    }

    /// The stock and fixture records the gate asks for, each with the id the hub gave, in its order.
    var declarations: [JobAllowed] { allowed.filter { $0.action == "declare_stock" || $0.action == "declare_fixture" } }
}

/// What an export answered: the release the hub recorded, the file `lsh` wrote and the digest it read
/// back. `fileGood` is `lsh`'s own verdict (its exit code), not worked out here. What the file holds is
/// said in `lsh`'s findings, which the app shows word for word.
struct JobExported: Sendable, Equatable {
    let summary: String
    let findings: [String]
    let program: String
    let readBack: String?
    let writtenTo: String?
    let releaseDigest: String
    let sheetDigest: String
    let releasedAt: String
    let by: String
    let fileGood: Bool

    init(reply: Reply) {
        summary = reply.summary
        findings = reply.findings
        program = reply.metadata["program"]?.string ?? ""
        readBack = reply.metadata["read_back_digest"]?.string
        writtenTo = reply.metadata["written_to"]?.string
        releaseDigest = reply.metadata["release_digest"]?.string ?? ""
        sheetDigest = reply.metadata["sheet_digest"]?.string ?? ""
        releasedAt = reply.metadata["released_at"]?.string ?? ""
        by = reply.metadata["by"]?.string ?? ""
        fileGood = reply.exitCode == 0
    }
}

// MARK: - Stock and fixture forms

/// What the hub says the stock and fixture forms may send, from `lsh job shop-records`: the stock
/// shapes and fixture kinds it reads, each with its name. The app keeps no copy of these lists.
struct JobRecordFormFacts: Sendable, Equatable {
    let stockShapes: [(String, String)]
    let fixtureKinds: [(String, String)]

    /// Nil when the hub gave no facts, or gave them in a shape the app does not read.
    init?(json: JSON?) {
        func pairs(_ list: JSON?) -> [(String, String)]? {
            guard let items = list?.array, !items.isEmpty else { return nil }
            let read = items.compactMap { item -> (String, String)? in
                guard let kind = item["kind"]?.string, let title = item["title"]?.string else { return nil }
                return (kind, title)
            }
            return read.count == items.count ? read : nil
        }
        guard let json, let shapes = pairs(json["stock_shapes"]), let kinds = pairs(json["fixture_kinds"]) else { return nil }
        stockShapes = shapes
        fixtureKinds = kinds
    }

    static func == (lhs: JobRecordFormFacts, rhs: JobRecordFormFacts) -> Bool {
        lhs.stockShapes.map(\.0) == rhs.stockShapes.map(\.0) && lhs.stockShapes.map(\.1) == rhs.stockShapes.map(\.1)
            && lhs.fixtureKinds.map(\.0) == rhs.fixtureKinds.map(\.0) && lhs.fixtureKinds.map(\.1) == rhs.fixtureKinds.map(\.1)
    }
}

/// The refusal before sending when the app has not read the hub's facts for the stock and fixture forms.
let noRecordFormFacts = "The app has not read the hub's rules for this form from the shop. Close it, check that the shop is set in Settings, and open it again."

/// The declare-stock form. The id is the one the gate asked for and is not typed. Nothing is filled in
/// from the job: the material and size are what the shop has, and the gate compares them with the job.
struct StockDraft: Sendable, Equatable {
    var facts: JobRecordFormFacts?
    /// Fixed when the gate names it; typed when declared from the job editor.
    var id: String
    var material = ""
    /// box or round_bar, as the hub lists them; nothing until the person chooses.
    var shape = ""
    var x = ""
    var y = ""
    var z = ""
    var diameter = ""
    var length = ""
    var supplier = ""
    var note = ""

    init(id: String, facts: JobRecordFormFacts?) {
        self.id = id
        self.facts = facts
    }

    private var built: SpecFields {
        var out = SpecFields()
        if facts == nil { out.problem(noRecordFormFacts) }
        if SpecFields.trimmed(id).isEmpty { out.problem("Type the stock id.") }
        out.text("material", material, "Name the stock's material, such as 6061-T6.")
        var shapeFields = SpecFields()
        shapeFields.choice("kind", shape, in: facts?.stockShapes ?? [], "Choose the stock's shape.")
        switch shape {
        case "box":
            var sizes = SpecFields()
            sizes.number("x", x, "Type the size in X in millimetres, digits only.")
            sizes.number("y", y, "Type the size in Y in millimetres, digits only.")
            sizes.number("z", z, "Type the size in Z in millimetres, digits only.")
            sizes.problems.forEach { shapeFields.problem($0) }
            if let spec = sizes.spec {
                shapeFields.set("size_mm", .array(["x", "y", "z"].map { spec[$0] ?? .null }))
            }
        case "round_bar":
            shapeFields.number("diameter_mm", diameter, "Type the bar's diameter in millimetres, digits only.")
            shapeFields.number("length_mm", length, "Type the bar's length in millimetres, digits only.")
        default:
            break
        }
        shapeFields.problems.forEach { out.problem($0) }
        if let shapeSpec = shapeFields.spec { out.set("shape", shapeSpec) }
        out.optionalText("supplier", supplier)
        out.optionalText("note", note)
        return out
    }

    var problems: [String] { built.problems }
    /// The specification file `lsh job declare-stock` reads; nil until the form reads.
    var spec: JSON? { built.spec }
}

/// The declare-fixture form. The id is the one the gate asked for and is not typed.
struct FixtureDraft: Sendable, Equatable {
    var facts: JobRecordFormFacts?
    /// Fixed when the gate names it; typed when declared from the job editor.
    var id: String
    var kind = ""
    var description = ""
    var note = ""

    init(id: String, facts: JobRecordFormFacts?) {
        self.id = id
        self.facts = facts
    }

    private var built: SpecFields {
        var out = SpecFields()
        if facts == nil { out.problem(noRecordFormFacts) }
        if SpecFields.trimmed(id).isEmpty { out.problem("Type the fixture id.") }
        out.choice("kind", kind, in: facts?.fixtureKinds ?? [], "Choose the kind of workholding.")
        out.text("description", description, "Describe the workholding, such as the vise and its jaws.")
        out.optionalText("note", note)
        return out
    }

    var problems: [String] { built.problems }
    /// The specification file `lsh job declare-fixture` reads; nil until the form reads.
    var spec: JSON? { built.spec }
}

// MARK: - Job editor

/// One fixture, tool or operation of a job editor draft: what was typed and chosen, as text, and its
/// rows (a tool's structural sections or a drill operation's holes). The hub reads every value.
struct JobEditorItem: Sendable, Equatable, Identifiable {
    let id = UUID()
    var values: [String: String] = [:]
    var rows: [[String]] = []
    /// Stable per-row identities for SwiftUI lists, ignored by `Equatable` (like `id`).
    var rowIDs: [UUID] = []

    static func == (lhs: JobEditorItem, rhs: JobEditorItem) -> Bool {
        lhs.values == rhs.values && lhs.rows == rhs.rows
    }

    init(values: [String: String] = [:], rows: [[String]] = []) {
        self.values = values
        self.rows = rows
        self.rowIDs = rows.map { _ in UUID() }
    }

    init(json: JSON) {
        values = (json["values"]?.object ?? [:]).compactMapValues(\.string)
        let parsedRows = (json["rows"]?.array ?? []).map { $0.strings }
        rows = parsedRows
        rowIDs = parsedRows.map { _ in UUID() }
    }

    struct IdentifiedRow: Identifiable, Sendable, Equatable {
        let id: UUID
        let index: Int
    }

    var identifiedRows: [IdentifiedRow] {
        rows.indices.map { idx in
            IdentifiedRow(id: idx < rowIDs.count ? rowIDs[idx] : UUID(), index: idx)
        }
    }

    func rowCell(id rowID: UUID, column: Int) -> String {
        guard let idx = rowIDs.firstIndex(of: rowID), idx < rows.count, column < rows[idx].count else { return "" }
        return rows[idx][column]
    }

    mutating func appendRow(_ row: [String]) {
        syncRowIDs()
        rows.append(row)
        rowIDs.append(UUID())
    }

    mutating func removeRow(id rowID: UUID) {
        syncRowIDs()
        guard let idx = rowIDs.firstIndex(of: rowID), idx < rows.count else { return }
        rows.remove(at: idx)
        rowIDs.remove(at: idx)
    }

    mutating func setRowCell(id rowID: UUID, column: Int, text: String) {
        syncRowIDs()
        guard let idx = rowIDs.firstIndex(of: rowID), idx < rows.count else { return }
        var updated = rows[idx]
        while updated.count <= column { updated.append("") }
        updated[column] = text
        rows[idx] = updated
    }

    private mutating func syncRowIDs() {
        if rowIDs.count < rows.count {
            rowIDs.append(contentsOf: (rowIDs.count..<rows.count).map { _ in UUID() })
        } else if rowIDs.count > rows.count {
            rowIDs.removeLast(rowIDs.count - rows.count)
        }
    }

    var json: JSON {
        .object(["values": .object(values.mapValues { .string($0) }),
                 "rows": .array(rows.map { .array($0.map { .string($0) }) })])
    }
}

/// What the person typed and chose in the job editor or the machine setup form. The app keeps no
/// rule, choice or default: it starts from the draft the hub echoes, and sends this back to the hub on
/// every change. Which sections are lists is the hub's: an array of objects in the draft is one list
/// section's items, and an array of rows (arrays of text) is a section's own rows, by its key.
struct JobEditorDraft: Sendable, Equatable {
    /// The hub's format word, as the hub echoed it.
    var format: String
    var values: [String: String]
    /// Each list section's items, by the hub's key for the section.
    var lists: [String: [JobEditorItem]]
    /// The rows of a section itself, such as a setup's spindle nose outline, by the rows' key.
    var rows: [String: [[String]]] = [:]
    /// Anything else the hub put in the draft, such as the version a new version was filled from,
    /// sent back as it came.
    var rest: [String: JSON]

    /// Nil unless the hub sent a draft.
    init?(json: JSON?) {
        guard let json, let object = json.object, let format = json["format"]?.string else { return nil }
        self.format = format
        values = (json["values"]?.object ?? [:]).compactMapValues(\.string)
        var lists: [String: [JobEditorItem]] = [:]
        var rows: [String: [[String]]] = [:]
        var rest: [String: JSON] = [:]
        for (key, value) in object where key != "format" && key != "values" {
            if let items = value.array {
                // Rows are arrays of text; an empty array is read as an empty list, which is sent
                // back the same, until the person adds a row to the section that names it.
                if let first = items.first, first.array != nil {
                    rows[key] = items.map(\.strings)
                } else {
                    lists[key] = items.map(JobEditorItem.init(json:))
                }
            } else {
                rest[key] = value
            }
        }
        self.lists = lists
        self.rows = rows
        self.rest = rest
    }

    /// The draft file `lsh job draft` reads.
    var json: JSON {
        var object = rest
        object["format"] = .string(format)
        object["values"] = .object(values.mapValues { .string($0) })
        for (key, items) in lists where rows[key] == nil { object[key] = .array(items.map(\.json)) }
        for (key, rows) in rows { object[key] = .array(rows.map { .array($0.map { .string($0) }) }) }
        return .object(object)
    }

    /// The rows of a section itself, by the rows' key the hub gave the section.
    func sectionRows(_ key: String) -> [[String]] { rows[key] ?? [] }

    /// The items of a list section, by the hub's section key.
    func items(_ section: String) -> [JobEditorItem] { lists[section] ?? [] }

    mutating func setItems(_ section: String, _ items: [JobEditorItem]) { lists[section] = items }
}

struct JobEditorChoice: Sendable, Equatable {
    let value: String
    let title: String
    let detail: String?
}

/// The value the hub reads for a field left blank, and where that value comes from. When the field
/// holds a typed value that differs from it, the hub says so and gives the words of the button that
/// clears the field, so the fill is read instead.
struct JobEditorFill: Sendable, Equatable {
    let value: String
    let from: String
    /// The hub's note on a typed value that differs from the fill, such as "You typed 9000; the
    /// tool library gives 10000."; nil when nothing differs.
    let typedOver: String?
    /// The words of the button that clears the typed value; shown only with the note.
    let use: String?
    /// On a choice field, the hub's words for the empty choice while the field is blank, naming the
    /// choice it reads; nil on other fields.
    let title: String?

    init?(json: JSON?) {
        guard let value = json?["value"]?.string, let from = json?["from"]?.string else { return nil }
        self.value = value
        self.from = from
        typedOver = json?["typed_over"]?.string
        use = json?["use"]?.string
        title = json?["title"]?.string
    }

    /// The note and the button's words shown under a field holding `text`: only for a typed value,
    /// and only when the hub gave both. Use clears the field.
    func typedOverNote(_ text: String) -> (note: String, use: String)? {
        guard !text.isEmpty, let typedOver, let use else { return nil }
        return (typedOver, use)
    }
}

/// What the hub asks the app to write into an item when the person types into, or clears, one of its
/// fields: under that field's own stamp key, the item's value of `from` as the draft holds it at that
/// moment (the operation's tool), or the hub's `none` when that value is blank. So the hub can tell,
/// number by number, which tool each was typed for. The app copies; it decides nothing.
struct JobEditorStamp: Sendable, Equatable {
    let from: String
    let none: String
    /// Each stamped field, by key, and the key its stamp is written under.
    let keys: [String: String]

    init?(json: JSON?) {
        guard let from = json?["from"]?.string, let none = json?["none"]?.string,
              let object = json?["keys"]?.object else { return nil }
        var keys: [String: String] = [:]
        for (field, key) in object {
            guard let key = key.string else { return nil }
            keys[field] = key
        }
        self.from = from
        self.none = none
        self.keys = keys
    }

    /// The item's values after a change: each stamped field that changed gets its stamp, the value
    /// of `from` in the new values.
    func stamped(_ new: [String: String], was old: [String: String]) -> [String: String] {
        var out = new
        let source = (new[from] ?? "").trimmingCharacters(in: .whitespaces)
        for (field, key) in keys where new[field] ?? "" != old[field] ?? "" {
            out[key] = source.isEmpty ? none : source
        }
        return out
    }
}

/// A command the hub offers under a field, such as declaring the setup the field has none of: its
/// kind, the button's words, and the machine, cutter and material it is for when the hub names them.
struct JobEditorAction: Sendable, Equatable, Identifiable {
    let kind: String
    let title: String
    let machine: String?
    let cutter: String?
    let material: String?
    var id: String { "\(kind):\(machine ?? ""):\(cutter ?? ""):\(material ?? "")" }

    init?(json: JSON?) {
        guard let kind = json?["kind"]?.string, let title = json?["title"]?.string else { return nil }
        self.kind = kind
        self.title = title
        machine = json?["machine"]?.string
        cutter = json?["cutter"]?.string
        material = json?["material"]?.string
    }
}

/// What a field's action opens: a machine setup sheet for the machine the hub names, a stock or
/// fixture sheet with an id the person types, the cutting data sheet for the cutter, material and
/// machine the hub names, or the force data sheet for its material. Nil for an action kind this app
/// does not know.
enum JobEditorActionTarget: Sendable, Equatable {
    case setup(machine: String?)
    case stock
    case fixture
    case cuttingData(cutter: String?, material: String?, machine: String?)
    case forces(material: String?)

    init?(_ action: JobEditorAction) {
        switch action.kind {
        case "declare_setup": self = .setup(machine: action.machine)
        case "declare_stock": self = .stock
        case "declare_fixture": self = .fixture
        case "record_cutting_data": self = .cuttingData(cutter: action.cutter, material: action.material, machine: action.machine)
        case "declare_material_forces": self = .forces(material: action.material)
        default: return nil
        }
    }
}

/// One field as the hub describes it: its key, label, kind (text, number, integer, choice or toggle),
/// unit, choices, help and the row it shares with its neighbours.
struct JobEditorField: Sendable, Equatable {
    let key: String
    let label: String
    let kind: String
    let required: Bool
    let row: String?
    let unit: String?
    let choices: [JobEditorChoice]
    let help: String?
    /// A toggle's values when on and off, as the hub reads them.
    let on: String?
    let off: String?
    /// The value read when the field is left blank, and where it comes from.
    let fill: JobEditorFill?
    /// What the hub knows about the field, such as the machine's travel beside an axis.
    let facts: [JobEditorFact]
    /// A command offered under the field.
    let action: JobEditorAction?

    init?(json: JSON) {
        guard let key = json["key"]?.string, let label = json["label"]?.string, let kind = json["kind"]?.string else { return nil }
        self.key = key
        self.label = label
        self.kind = kind
        required = json["required"]?.bool ?? false
        row = json["row"]?.string
        unit = json["unit"]?.string
        choices = (json["choices"]?.array ?? []).compactMap { choice in
            guard let value = choice["value"]?.string, let title = choice["title"]?.string else { return nil }
            return JobEditorChoice(value: value, title: title, detail: choice["detail"]?.string)
        }
        help = json["help"]?.string
        on = json["on"]?.string
        off = json["off"]?.string
        fill = JobEditorFill(json: json["fill"])
        facts = JobEditorFact.list(json["facts"])
        action = JobEditorAction(json: json["action"])
    }

    /// The help of a row's fields, shown under the row: once when every field has the same help,
    /// else one line per field that has any, led by its label.
    static func rowHelp(_ fields: [JobEditorField]) -> [String] {
        let helps = fields.compactMap(\.help)
        if let first = helps.first, helps.count == fields.count, helps.allSatisfy({ $0 == first }) { return [first] }
        return fields.compactMap { field in field.help.map { "\(field.label): \($0)" } }
    }

    /// Fields in the hub's order, with neighbours that name the same row grouped on one line.
    static func groups(_ fields: [JobEditorField]) -> [JobEditorFieldGroup] {
        var out: [JobEditorFieldGroup] = []
        for field in fields {
            if let row = field.row, let last = out.last, last.row == row {
                out[out.count - 1].fields.append(field)
            } else {
                out.append(JobEditorFieldGroup(row: field.row, fields: [field]))
            }
        }
        return out
    }
}

struct JobEditorFieldGroup: Sendable, Equatable, Identifiable {
    let row: String?
    var fields: [JobEditorField]
    var id: String { fields.first?.key ?? row ?? "" }
}

struct JobEditorFact: Sendable, Equatable {
    let label: String
    let value: String

    static func list(_ json: JSON?) -> [JobEditorFact] {
        (json?.array ?? []).compactMap { fact in
            guard let label = fact["label"]?.string, let value = fact["value"]?.string else { return nil }
            return JobEditorFact(label: label, value: value)
        }
    }
}

/// The rows of one item as the hub describes them: a tool's structural sections or a drill's holes.
struct JobEditorRows: Sendable, Equatable {
    struct Column: Sendable, Equatable {
        let key: String
        let label: String
        let unit: String?
    }

    /// The draft's key for a section's own rows; an item's rows are under the item.
    let key: String?
    let title: String
    let addTitle: String
    let columns: [Column]
    let max: Int
    let help: String?

    init?(json: JSON?) {
        guard let json, let title = json["title"]?.string, let addTitle = json["add_title"]?.string else { return nil }
        key = json["key"]?.string
        self.title = title
        self.addTitle = addTitle
        columns = (json["columns"]?.array ?? []).compactMap { column in
            guard let key = column["key"]?.string, let label = column["label"]?.string else { return nil }
            return Column(key: key, label: label, unit: column["unit"]?.string)
        }
        max = json["max"]?.int ?? 0
        help = json["help"]?.string
    }
}

struct JobEditorItemForm: Sendable, Equatable {
    let title: String
    let fields: [JobEditorField]
    let rows: JobEditorRows?
    /// What to write into the item when one of the named fields is typed; nil when the hub asks none.
    var stamp: JobEditorStamp? = nil
}

struct JobEditorList: Sendable, Equatable {
    let addTitle: String
    let removeTitle: String
    let max: Int
    let empty: String
    let items: [JobEditorItemForm]
}

/// One section of the editor as the hub describes it.
struct JobEditorSection: Sendable, Equatable, Identifiable {
    let key: String
    let title: String
    let note: String?
    let facts: [JobEditorFact]
    let fields: [JobEditorField]
    let list: JobEditorList?
    /// The section's own rows, such as a setup's spindle nose outline; the draft holds them under
    /// the rows' key.
    let rows: JobEditorRows?
    var id: String { key }

    init?(json: JSON) {
        guard let key = json["key"]?.string, let title = json["title"]?.string else { return nil }
        self.key = key
        self.title = title
        note = json["note"]?.string
        facts = JobEditorFact.list(json["facts"])
        fields = (json["fields"]?.array ?? []).compactMap(JobEditorField.init(json:))
        if let form = json["list"] {
            list = JobEditorList(
                addTitle: form["add_title"]?.string ?? "",
                removeTitle: form["remove_title"]?.string ?? "",
                max: form["max"]?.int ?? 0,
                empty: form["empty"]?.string ?? "",
                items: (form["items"]?.array ?? []).map { item in
                    JobEditorItemForm(title: item["title"]?.string ?? "",
                                      fields: (item["fields"]?.array ?? []).compactMap(JobEditorField.init(json:)),
                                      rows: JobEditorRows(json: item["rows"]),
                                      stamp: JobEditorStamp(json: item["stamp"]))
                })
        } else {
            list = nil
        }
        rows = JobEditorRows(json: json["rows"])
    }
}

/// One problem the hub found, placed against a section, an item of a list section and a field.
struct JobEditorFinding: Sendable, Equatable, Hashable {
    let section: String
    let item: Int?
    let field: String?
    let text: String
}

/// The hub's words for the editor's own parts: the sheet's title, the mark of an optional field, the
/// empty choice and an item the hub has not read yet.
struct JobEditorWords: Sendable, Equatable {
    let title: String
    let optional: String
    let choose: String
    let waiting: String
    /// Shown in place of the ready words while the answer is for an earlier draft.
    let checking: String

    init(json: JSON?) {
        title = json?["title"]?.string ?? ""
        optional = json?["optional"]?.string ?? ""
        choose = json?["choose"]?.string ?? ""
        waiting = json?["waiting"]?.string ?? ""
        checking = json?["checking"]?.string ?? ""
    }
}

/// The hub's answer for a draft (`lsh job draft`): the form, every problem against its field, and
/// whether it is ready to record, with the hub's words for each.
struct JobEditorAnswer: Sendable, Equatable {
    let summary: String
    let words: JobEditorWords
    let draft: JobEditorDraft?
    let sections: [JobEditorSection]
    let findings: [JobEditorFinding]
    let notes: [String]
    let ready: Bool
    let readyText: String
    let compiled: Bool?
    let recordTitle: String
    /// Where a finding is shown: its section, item and field (nil for one that names no field).
    private struct Place: Hashable, Sendable {
        let section: String
        let item: Int?
        let field: String?
    }
    /// The findings' texts by where each is shown, in the hub's order, read once per answer.
    private let placed: [Place: [String]]
    private let counts: [String: Int]
    private let sectionsByKey: [String: JobEditorSection]

    init(reply: Reply) {
        let meta = reply.metadata
        summary = reply.summary
        words = JobEditorWords(json: meta["words"])
        draft = JobEditorDraft(json: meta["draft"])
        let parsedSections = (meta["sections"]?.array ?? []).compactMap(JobEditorSection.init(json:))
        sections = parsedSections
        var secMap: [String: JobEditorSection] = Dictionary(minimumCapacity: parsedSections.count)
        for section in parsedSections { secMap[section.key] = section }
        sectionsByKey = secMap
        let findings: [JobEditorFinding] = (meta["findings"]?.array ?? []).compactMap { finding in
            guard let section = finding["section"]?.string, let text = finding["text"]?.string else { return nil }
            return JobEditorFinding(section: section, item: finding["item"]?.int, field: finding["field"]?.string, text: text)
        }
        self.findings = findings
        notes = meta["notes"]?.strings ?? []
        ready = meta["ready"]?.bool ?? false
        readyText = meta["ready_text"]?.string ?? reply.summary
        compiled = meta["compiled"]?.bool
        recordTitle = meta["record_title"]?.string ?? ""
        var placed: [Place: [String]] = [:]
        var counts: [String: Int] = [:]
        for finding in findings {
            placed[Place(section: finding.section, item: finding.item, field: finding.field), default: []].append(finding.text)
            counts[finding.section, default: 0] += 1
        }
        self.placed = placed
        self.counts = counts
    }

    /// The problems shown against one field.
    func findings(_ section: String, item: Int? = nil, field: String) -> [String] {
        placed[Place(section: section, item: item, field: field)] ?? []
    }

    /// The problems of a section or an item that name no field.
    func general(_ section: String, item: Int? = nil) -> [String] {
        placed[Place(section: section, item: item, field: nil)] ?? []
    }

    /// Every problem in a section, its items included.
    func count(_ section: String) -> Int {
        counts[section] ?? 0
    }

    /// The hub's form for one item of a list section, and its place in the draft the hub answered,
    /// found by the item's identity: after an item is removed or added, the others keep their own
    /// form and problems until the hub answers again. Nil for an item the hub has not read yet.
    func itemForm(_ section: String, id: UUID, answered: JobEditorDraft?) -> (index: Int, form: JobEditorItemForm)? {
        itemForms(section, answered: answered)[id]
    }

    /// The same for every item of a list section at once, by the item's identity.
    func itemForms(_ section: String, answered: JobEditorDraft?) -> [UUID: (index: Int, form: JobEditorItemForm)] {
        guard let forms = sectionsByKey[section]?.list?.items else { return [:] }
        var out: [UUID: (index: Int, form: JobEditorItemForm)] = [:]
        for (index, item) in (answered?.items(section) ?? []).enumerated() where index < forms.count {
            out[item.id] = (index, forms[index])
        }
        return out
    }
}

/// What the editor knows about its last answer, and the rule for Record: it is offered only when the
/// hub answered "ready" for the draft as it stands now, with the workspace and the shop as they are
/// now, and no check is going.
struct JobEditorCheck: Sendable, Equatable {
    /// The draft the shown answer is for.
    var answered: JobEditorDraft?
    /// The workspace and shop log positions the shown answer was read at.
    var answeredSeqs: [Int]?

    /// True when the shown answer is for this draft and these log positions.
    func current(_ draft: JobEditorDraft?, seqs: [Int]) -> Bool {
        draft != nil && answered == draft && answeredSeqs == seqs
    }

    /// True when the answer's summary and ready words may be shown as the hub's word on the draft
    /// as it stands: the answer is for this draft and these log positions, and no check failed since.
    func showsAnswer(_ draft: JobEditorDraft?, seqs: [Int], failed: Bool) -> Bool {
        current(draft, seqs: seqs) && !failed
    }

    func recordable(_ answer: JobEditorAnswer?, draft: JobEditorDraft?, seqs: [Int], checking: Bool, failed: Bool) -> Bool {
        recordable(answer, shown: showsAnswer(draft, seqs: seqs, failed: failed), checking: checking)
    }

    /// The same, given whether the answer is shown as the hub's word on the draft as it stands.
    func recordable(_ answer: JobEditorAnswer?, shown: Bool, checking: Bool) -> Bool {
        answer?.ready == true && shown && !checking
    }
}

// MARK: - Machine setups

/// One declared machine setup as `job.shop_records` gives it: the hub's title, facts and words, who
/// declared it and when, and whether the machine record it was declared against is still in force.
struct MachineSetupRow: Sendable, Equatable, Identifiable {
    let id: String
    let machine: String
    let title: String
    let template: String
    let facts: [JobEditorFact]
    let current: Bool
    let currentText: String
    let note: String?
    let by: String
    let at: Date?

    init?(json: JSON) {
        guard let id = json["setup"]?.string, let machine = json["machine"]?.string else { return nil }
        self.id = id
        self.machine = machine
        title = json["title"]?.string ?? id
        template = json["template"]?.string ?? ""
        facts = JobEditorFact.list(json["facts"])
        current = json["current"]?.bool ?? true
        currentText = json["current_text"]?.string ?? ""
        note = json["note"]?.string
        by = json["by"]?.string ?? ""
        at = json["at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) }
    }

    /// Every setup of the shop records read, in the hub's order.
    static func list(_ metadata: JSON?) -> [MachineSetupRow] {
        (metadata?["setups"]?.array ?? []).compactMap(MachineSetupRow.init(json:))
    }
}

// MARK: - Material force data

/// One declared material force data record as `job.shop_records` gives it: the hub's title and facts,
/// and who declared it and when.
struct MaterialForcesRow: Sendable, Equatable, Identifiable {
    let id: String
    let material: String
    let title: String
    let facts: [JobEditorFact]
    let by: String
    let at: Date?

    init?(json: JSON) {
        guard let id = json["forces"]?.string, let material = json["material"]?.string else { return nil }
        self.id = id
        self.material = material
        title = json["title"]?.string ?? id
        facts = JobEditorFact.list(json["facts"])
        by = json["by"]?.string ?? ""
        at = json["at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) }
    }

    /// Every force data record of the shop records read, in the hub's order.
    static func list(_ metadata: JSON?) -> [MaterialForcesRow] {
        (metadata?["material_forces"]?.array ?? []).compactMap(MaterialForcesRow.init(json:))
    }
}

// MARK: - Opening the app at a page

/// Where the app opens when it is started with `-openRoute`, `-openTab` and `-openSheet`
/// (docs/22-job-editor.md, part 3). These are for agents and the run skill: the app reads them once
/// at start, never writes them, and does what it always does when none is given. A value that does
/// not fit is left out with one problem line, and the app opens as far as the rest allows.
struct LaunchTarget: Sendable, Equatable {
    /// Every page the app has, named as in `-openRoute`. A page with a record takes its id after a slash.
    enum Page: String, Sendable, CaseIterable {
        case overview, parts, part, products, product, quotes, shop, tools, tool, jobs, job, design, research, activity

        /// True for the pages of one record, such as `job/<job id>`.
        var takesID: Bool { [.part, .product, .tool, .job].contains(self) }

        /// The tabs of the page, as `-openTab` names them, in the page's order.
        var tabs: [String] {
            switch self {
            case .job: ["declaration", "run", "toolpath", "tools", "gate", "sheet", "history"]
            case .tools: ["tools", "machines", "library", "check"]
            case .product: ["bom", "cost", "sourcing", "build", "requirements"]
            default: []
            }
        }
    }

    /// A sheet the page opens once it is shown.
    enum Sheet: Sendable, Equatable {
        /// The job editor on an empty draft, on `jobs` or `job/<id>`.
        case newJob
        /// The job editor filled from the version the job's page shows, on `job/<id>`.
        case newVersion
        /// The declare setup sheet for a shop machine, on `tools`, which opens on its Machines tab.
        case declareSetup(machine: String)
        /// The declare force data sheet, on `tools`, which opens on its Library tab.
        case declareMaterialForces
        /// The sourcing policy's form to declare approvers, on `job/<id>`, which opens on its Gate tab.
        case declareApprovers

        init?(_ text: String) {
            switch text {
            case "new-job": self = .newJob
            case "new-version": self = .newVersion
            case "declare-material-forces": self = .declareMaterialForces
            case "declare-approvers": self = .declareApprovers
            default:
                let prefix = "declare-setup/"
                guard text.hasPrefix(prefix), LaunchTarget.isID(String(text.dropFirst(prefix.count))) else { return nil }
                self = .declareSetup(machine: String(text.dropFirst(prefix.count)))
            }
        }

        /// The pages the sheet opens on.
        var pages: [Page] {
            switch self {
            case .newJob: [.jobs, .job]
            case .newVersion, .declareApprovers: [.job]
            case .declareSetup, .declareMaterialForces: [.tools]
            }
        }

        /// The tab the page shows the sheet over, when it is not the page's first.
        var tab: String? {
            switch self {
            case .declareSetup: "machines"
            case .declareMaterialForces: "library"
            case .declareApprovers: "gate"
            case .newJob, .newVersion: nil
            }
        }
    }

    /// The start of every problem line, written to standard error.
    static let problemPrefix = "Lightspeed Harness launch option:"
    static let sheets = "new-job, new-version, declare-setup/<machine>, declare-material-forces, declare-approvers"

    let page: Page
    let id: String?
    let tab: String?
    let sheet: Sheet?

    /// A record id as a route carries it: not empty, with no space or slash.
    static func isID(_ text: String) -> Bool {
        !text.isEmpty && !text.contains("/") && text.rangeOfCharacter(from: .whitespacesAndNewlines) == nil
    }

    /// The target the three launch values name, and one problem for each value left out. No target
    /// when none is given. An unknown route opens the default page, the overview.
    static func parse(route: String?, tab: String?, sheet: String?) -> (target: LaunchTarget?, problems: [String]) {
        func given(_ text: String?) -> String? {
            guard let text = text?.trimmingCharacters(in: .whitespaces), !text.isEmpty else { return nil }
            return text
        }
        let route = given(route), tab = given(tab), sheet = given(sheet)
        guard route != nil || tab != nil || sheet != nil else { return (nil, []) }
        var problems: [String] = []
        var page = Page.overview
        var id: String?
        if let route {
            let parts = route.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            let named = Page(rawValue: parts[0])
            let recordID = parts.count > 1 ? parts[1] : nil
            if let named, named.takesID, let recordID, isID(recordID) {
                page = named
                id = recordID
            } else if let named, !named.takesID, recordID == nil {
                page = named
            } else if let named, named.takesID {
                problems.append("\(problemPrefix) -openRoute \(route) needs one record id, as in \(named.rawValue)/<id>; the overview opens.")
            } else {
                let pages = Page.allCases.map { $0.takesID ? "\($0.rawValue)/<id>" : $0.rawValue }.joined(separator: ", ")
                problems.append("\(problemPrefix) -openRoute \(route) is not a page of the app; the overview opens. The pages are \(pages).")
            }
        }
        var openSheet: Sheet?
        if let sheet {
            if let named = Sheet(sheet) {
                if named.pages.contains(page) {
                    openSheet = named
                } else {
                    let pages = named.pages.map { $0.takesID ? "\($0.rawValue)/<id>" : $0.rawValue }.joined(separator: " or ")
                    problems.append("\(problemPrefix) -openSheet \(sheet) opens on \(pages), not on \(page.rawValue); it is left out.")
                }
            } else {
                problems.append("\(problemPrefix) -openSheet \(sheet) is not a sheet the app opens at start; it is left out. The sheets are \(sheets).")
            }
        }
        var openTab: String?
        if let tab {
            if !page.tabs.contains(tab) {
                let tabs = page.tabs.isEmpty ? "it has no tabs" : "its tabs are \(page.tabs.joined(separator: ", "))"
                problems.append("\(problemPrefix) -openTab \(tab) is not a tab of \(page.rawValue); it is left out, as \(tabs).")
            } else if let needed = openSheet?.tab, needed != tab {
                problems.append("\(problemPrefix) -openTab \(tab) is left out: the sheet \(sheet ?? "") opens on the \(needed) tab.")
            } else {
                openTab = tab
            }
        }
        return (LaunchTarget(page: page, id: id, tab: openTab ?? openSheet?.tab, sheet: openSheet), problems)
    }
}

// MARK: - Toolpath

/// What the Toolpath tab marks: a finding by its id, or a move by its operation and the plan's index.
/// The job page keeps it, so leaving the tab and coming back shows the same move marked.
enum ToolpathMark: Sendable, Equatable {
    case finding(String)
    case move(operation: String, index: Int)
}

/// The job page's mark with the result it was made on. It marks only while that result is shown, so a
/// move marked on one result never marks the move with the same operation and index in another.
struct KeptToolpathMark: Sendable, Equatable {
    let result: String
    let mark: ToolpathMark

    /// The mark for the result shown, or nil when it was made on another result.
    func mark(on shown: String?) -> ToolpathMark? { shown == result ? mark : nil }
}

/// The planned toolpath of one result, as `lsh job toolpath` gives it (docs/21-jobs-and-setup-sheets.md,
/// the toolpath read): boxes and tool tip positions in part coordinates, in millimetres, as the engine
/// stored them. The geometry maths the Toolpath tab draws with lives here, so the smoke test can check it.
struct JobToolpath: Sendable, Equatable {
    struct Point: Sendable, Equatable {
        var x: Double, y: Double, z: Double

        init(x: Double, y: Double, z: Double) {
            self.x = x
            self.y = y
            self.z = z
        }

        init?(_ json: JSON?) {
            guard let values = json?.array?.compactMap(\.double), values.count == 3,
                  values.allSatisfy(\.isFinite) else { return nil }
            self.init(x: values[0], y: values[1], z: values[2])
        }

        /// The coordinate along a model axis: 0 is X, 1 Y, 2 Z.
        subscript(axis: Int) -> Double { axis == 0 ? x : axis == 1 ? y : z }

        /// "X 0 Y -6 Z 12" with the hub's three decimals at most.
        var text: String { "X \(JobToolpath.number(x)) Y \(JobToolpath.number(y)) Z \(JobToolpath.number(z))" }
    }

    /// An axis-aligned box in part coordinates.
    struct Box: Sendable, Equatable {
        var min: Point, max: Point

        init(min: Point, max: Point) {
            self.min = min
            self.max = max
        }

        init?(_ json: JSON?) {
            guard let low = Point(json?["min"]), let high = Point(json?["max"]) else { return nil }
            self.init(min: low, max: high)
        }

        init(points: [Point]) {
            var box = Box(min: Point(x: .infinity, y: .infinity, z: .infinity),
                          max: Point(x: -.infinity, y: -.infinity, z: -.infinity))
            for point in points { box.add(point) }
            self = box
        }

        var isEmpty: Bool { !(min.x <= max.x && min.y <= max.y && min.z <= max.z) }

        mutating func add(_ point: Point) {
            min = Point(x: Swift.min(min.x, point.x), y: Swift.min(min.y, point.y), z: Swift.min(min.z, point.z))
            max = Point(x: Swift.max(max.x, point.x), y: Swift.max(max.y, point.y), z: Swift.max(max.z, point.z))
        }

        mutating func add(_ box: Box?) {
            guard let box, !box.isEmpty else { return }
            add(box.min)
            add(box.max)
        }

        /// The box seen along one view: its extent on the view's right and up axes.
        func rect(right: Int, up: Int) -> CGRect {
            CGRect(x: min[right], y: min[up], width: max[right] - min[right], height: max[up] - min[up])
        }
    }

    enum Kind: String, Sendable { case rapid, feed }

    struct Move: Identifiable, Sendable, Equatable {
        /// The move's place in the whole program, from 0.
        let id: Int
        /// The position of its operation in `operations`.
        let operation: Int
        /// The move's index in its operation, as the plan numbers it.
        let index: Int
        let kind: Kind
        let start: Point
        let end: Point
        let feed: Double?
        let duration: Double
        /// Seconds from the program start to the start of this move, summed from the plan's durations.
        let startTime: Double

        var endTime: Double { startTime + duration }
    }

    struct Height: Sendable, Equatable {
        let label: String
        let z: Double
    }

    struct Operation: Identifiable, Sendable, Equatable {
        let id: String
        let tool: String
        let toolNumber: Int?
        let cutterDiameter: Double?
        let cutterText: String
        let spindleText: String
        let feedText: String
        let timeText: String
        /// Clearance, retract, top and floor heights the operation declares, top first.
        let heights: [Height]
        /// The positions of its moves in `moves`.
        let moves: Range<Int>
        /// The box around its tool tip path, worked out once so a redraw need not walk every move.
        let tips: Box
    }

    struct Fixture: Identifiable, Sendable, Equatable {
        let id: String
        let frame: String
        let box: Box?
        let text: String
    }

    struct Finding: Identifiable, Sendable, Equatable {
        let id: String
        let stage: String
        let severity: String
        let code: String
        let detail: String?
        let operation: String?
        let moveIndex: Int?
        /// The move it is marked on, as a position in `moves`; nil when it names no move of the plan.
        let move: Int?
        let placedText: String
    }

    let result: String
    let planned: Bool
    /// For a result with no plan: the hub's sentence, the stage it stopped at, and the engine's error.
    let text: String
    let stoppedStageTitle: String?
    let stoppedError: String?
    let frameText: String
    let stockKind: String?
    let stockText: String
    let stockOuter: Box?
    let stockInner: Box?
    let envelopeText: String
    let envelopeInner: Box?
    let envelopeOuter: Box?
    let fixtures: [Fixture]
    let operations: [Operation]
    let moves: [Move]
    let findings: [Finding]
    let findingsTruncated: Bool
    let cycleTimeText: String
    /// The sum of every move's duration: the length of the height strip.
    let totalTime: Double
    /// The lowest and highest tool tip Z of the whole program, for the height strip; nil with no moves.
    let tipHeights: ClosedRange<Double>?

    init(metadata: JSON) {
        result = metadata["result"]?.string ?? ""
        planned = metadata["planned"]?.bool ?? false
        text = metadata["text"]?.string ?? ""
        stoppedStageTitle = metadata["stopped_stage_title"]?.string
        stoppedError = metadata["stopped_error"]?.string
        frameText = metadata["frame_text"]?.string ?? ""
        let stock = metadata["stock"]
        stockKind = stock?["kind"]?.string
        stockText = stock?["text"]?.string ?? ""
        stockOuter = Box(stock?["outer"])
        stockInner = Box(stock?["inner"])
        let envelope = metadata["envelope"]
        envelopeText = envelope?["text"]?.string ?? ""
        envelopeInner = Box(envelope?["inner"])
        envelopeOuter = Box(envelope?["outer"])
        fixtures = (metadata["fixtures"]?.array ?? []).map { json in
            Fixture(id: json["record_id"]?.string ?? "", frame: json["frame"]?.string ?? "",
                    box: json["drawn"]?.bool == true ? Box(json["box"]) : nil, text: json["text"]?.string ?? "")
        }
        var moves: [Move] = []
        var operations: [Operation] = []
        var clock = 0.0
        for (position, json) in (metadata["operations"]?.array ?? []).enumerated() {
            let first = moves.count
            var tips = Box(points: [])
            for move in json["moves"]?.array ?? [] {
                guard let start = Point(move["start"]), let end = Point(move["end"]) else { continue }
                tips.add(start)
                tips.add(end)
                let duration = max(0, move["duration_s"]?.double ?? 0)
                moves.append(Move(id: moves.count, operation: position, index: move["index"]?.int ?? moves.count - first,
                                  kind: Kind(rawValue: move["kind"]?.string ?? "") ?? .feed, start: start, end: end,
                                  feed: move["feed_mm_min"]?.double, duration: duration, startTime: clock))
                clock += duration
            }
            let heights = [("Clearance", "clearance"), ("Retract", "retract"), ("Top", "top"), ("Floor", "bottom")]
                .compactMap { label, key in json["heights"]?[key]?["value"]?.double.map { Height(label: label, z: $0) } }
            operations.append(Operation(
                id: json["id"]?.string ?? "", tool: json["tool_record_id"]?.string ?? "", toolNumber: json["tool_number"]?.int,
                cutterDiameter: json["cutter_diameter"]?["value"]?.double,
                cutterText: json["cutter_diameter"]?["text"]?.string ?? "not declared",
                spindleText: json["spindle_speed"]?["text"]?.string ?? "—", feedText: json["max_feed"]?["text"]?.string ?? "—",
                timeText: json["time"]?["text"]?.string ?? "—", heights: heights, moves: first..<moves.count, tips: tips))
        }
        self.moves = moves
        self.operations = operations
        totalTime = clock
        var allTips = Box(points: [])
        for operation in operations { allTips.add(operation.tips) }
        tipHeights = allTips.isEmpty ? nil : allTips.min.z...allTips.max.z
        let byOperation = Dictionary(operations.enumerated().map { ($0.element.id, $0.offset) }, uniquingKeysWith: { first, _ in first })
        findings = (metadata["findings"]?.array ?? []).map { json in
            let placed = json["placed"]
            var move: Int?
            if let name = placed?["operation"]?.string, let at = byOperation[name], let index = placed?["move_index"]?.int {
                move = operations[at].moves.first { moves[$0].index == index }
            }
            return Finding(id: json["id"]?.string ?? "", stage: json["stage"]?.string ?? "", severity: json["severity"]?.string ?? "",
                           code: json["code"]?.string ?? "", detail: json["detail"]?.string, operation: json["operation"]?.string,
                           moveIndex: json["move_index"]?.int, move: move, placedText: json["placed_text"]?.string ?? "")
        }
        findingsTruncated = metadata["findings_truncated"]?.bool ?? false
        cycleTimeText = metadata["cycle_time"]?["text"]?.string ?? "—"
    }

    /// The hub's number text: three decimals at most, trailing zeros dropped.
    static func number(_ value: Double) -> String {
        var text = String(format: "%.3f", value)
        while text.contains(".") && (text.hasSuffix("0") || text.hasSuffix(".")) { text.removeLast() }
        return text == "-0" ? "0" : text
    }

    /// The positions in `moves` an operation filter shows: every move, or one operation's.
    func shown(_ operation: String?) -> Range<Int> {
        guard let operation, let found = operations.first(where: { $0.id == operation }) else { return 0..<moves.count }
        return found.moves
    }

    /// What the views must hold: the stock, the envelope, the fixtures drawn and the tool tip path shown,
    /// widened by the largest cutter radius in the plane.
    func bounds(_ operation: String? = nil) -> Box {
        var box = Box(points: [])
        box.add(stockOuter)
        box.add(envelopeOuter)
        for fixture in fixtures { box.add(fixture.box) }
        // As `shown`: the named operation, or every one when none or an unknown one is named.
        let selected = operation.flatMap { name in operations.first { $0.id == name } }.map { [$0] } ?? operations
        var radius = 0.0
        for shown in selected where !shown.moves.isEmpty {
            box.add(shown.tips)
            radius = max(radius, (shown.cutterDiameter ?? 0) / 2)
        }
        guard !box.isEmpty else { return Box(min: Point(x: 0, y: 0, z: 0), max: Point(x: 1, y: 1, z: 1)) }
        box.min = Point(x: box.min.x - radius, y: box.min.y - radius, z: box.min.z)
        box.max = Point(x: box.max.x + radius, y: box.max.y + radius, z: box.max.z)
        return box
    }

    /// The move under the program time `time`: the one running then. A move of no duration is never
    /// under a time on its own; past the end it is the last move.
    func move(at time: Double) -> Int? {
        guard !moves.isEmpty else { return nil }
        if time <= 0 { return moves.firstIndex { $0.duration > 0 } ?? 0 }
        if time >= totalTime { return moves.count - 1 }
        var low = 0, high = moves.count - 1
        // The last move that starts at or before `time`.
        while low < high {
            let middle = (low + high + 1) / 2
            if moves[middle].startTime <= time { low = middle } else { high = middle - 1 }
        }
        // Moves of no duration share their start with the next; step back to the one that runs.
        while low > 0 && moves[low].duration == 0 { low -= 1 }
        return low
    }

    /// The move a finding names, by operation id and the plan's index in it.
    func move(operation: String, index: Int) -> Int? {
        guard let found = operations.first(where: { $0.id == operation }) else { return nil }
        return found.moves.first { moves[$0].index == index }
    }

    /// The position in `moves` a mark names; nil when this result has no such finding or move, so a
    /// mark kept from another result marks nothing.
    func position(_ mark: ToolpathMark?) -> Int? {
        switch mark {
        case .finding(let id): findings.first { $0.id == id }?.move
        case .move(let operation, let index): move(operation: operation, index: index)
        case nil: nil
        }
    }

    /// The mark for a position in `moves`: its operation and the plan's index, which outlive this view.
    func mark(_ position: Int?) -> ToolpathMark? {
        guard let position, moves.indices.contains(position) else { return nil }
        return .move(operation: operations[moves[position].operation].id, index: moves[position].index)
    }

    /// The operation filter that keeps a marked move in view: the one given, or every operation when
    /// the given one hides the move.
    func filter(_ filter: String?, showing position: Int?) -> String? {
        guard let position, filter != nil, !shown(filter).contains(position) else { return filter }
        return nil
    }

    /// The operation filter after marking: every act of marking shows the move, even when the mark is
    /// the one already kept and the filter was changed since to hide it.
    func filter(_ filter: String?, revealing mark: ToolpathMark?) -> String? {
        self.filter(filter, showing: position(mark))
    }

    /// One line for a marked move: operation, move, kind, start and end, feed and time.
    func readout(_ position: Int) -> String {
        guard moves.indices.contains(position) else { return "" }
        let move = moves[position]
        let operation = operations[move.operation]
        let kind = move.kind == .rapid ? "rapid" : "feed cut"
        let feed = move.feed.map { "feed \(JobToolpath.number($0)) mm/min" } ?? "no programmed feed"
        return "Operation \(operation.id) · move \(move.index) of moves 0 to \(operation.moves.count - 1) · \(kind) · "
            + "from \(move.start.text) to \(move.end.text) mm · \(feed) · "
            + "\(JobToolpath.clock(move.startTime)) to \(JobToolpath.clock(move.endTime)) of \(JobToolpath.clock(totalTime))"
    }

    /// Elapsed time as minutes and seconds to a tenth: "1:05.3".
    static func clock(_ seconds: Double) -> String {
        let tenths = Int((max(0, seconds) * 10).rounded())
        return String(format: "%d:%02d.%d", tenths / 600, (tenths / 10) % 60, tenths % 10)
    }
}

/// Maps program time to the height strip's width and back.
struct ToolpathStrip: Sendable, Equatable {
    let total: Double
    let left: Double
    let width: Double

    func x(_ time: Double) -> Double {
        guard total > 0 else { return left }
        return left + min(max(time / total, 0), 1) * width
    }

    func time(_ x: Double) -> Double {
        guard width > 0 else { return 0 }
        return min(max((x - left) / width, 0), 1) * total
    }

    /// Round tick spacing in seconds for about `count` ticks.
    static func tick(total: Double, count: Int) -> Double {
        guard total > 0, count > 0 else { return 1 }
        return ToolpathScale.nice(total / Double(count))
    }
}

enum ToolpathScale {
    /// The nearest 1, 2 or 5 times a power of ten at or below `value`.
    static func nice(_ value: Double) -> Double {
        guard value.isFinite, value > 0 else { return 1 }
        let power = pow(10, floor(log10(value)))
        let digit = value / power
        return (digit >= 5 ? 5 : digit >= 2 ? 2 : 1) * power
    }

    /// The scale, in points per millimetre, that fits both rectangles in their boxes with a margin.
    static func fit(_ extents: [CGSize], in boxes: [CGSize], inset: Double) -> Double {
        var scale = Double.infinity
        for (extent, box) in zip(extents, boxes) {
            let width = max(Double(extent.width), 1e-6), height = max(Double(extent.height), 1e-6)
            scale = min(scale, (Double(box.width) - 2 * inset) / width, (Double(box.height) - 2 * inset) / height)
        }
        return scale.isFinite ? max(scale, 0.01) : 1
    }

    /// Labels placed along one axis at their wanted positions, pushed apart to `gap` without leaving
    /// `low`...`high`. Returns the positions in the order given.
    static func spread(_ wanted: [Double], gap: Double, low: Double, high: Double) -> [Double] {
        let order = wanted.indices.sorted { wanted[$0] < wanted[$1] }
        var placed = wanted
        var last = -Double.infinity
        for index in order {
            placed[index] = max(wanted[index], last + gap, low)
            last = placed[index]
        }
        // Pull back from the far end if the last ones were pushed past it.
        var next = Double.infinity
        for index in order.reversed() {
            placed[index] = min(placed[index], next - gap, high)
            next = placed[index]
        }
        return placed
    }
}
