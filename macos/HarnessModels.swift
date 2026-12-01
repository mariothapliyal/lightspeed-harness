import Foundation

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
        try JSONDecoder().decode(JSON.self, from: data)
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

    var int: Int? { double.map { Int($0) } }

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
        guard let json, let ex = json["ex_gst_cents"]?.int else { return nil }
        exGST = ex
        gst = json["gst_cents"]?.int ?? 0
        inclGST = json["incl_gst_cents"]?.int ?? ex
    }

    static func dollars(_ cents: Int) -> String {
        let value = Double(cents) / 100
        return value.formatted(.currency(code: "NZD").presentation(.narrow).locale(Locale(identifier: "en_NZ")))
    }
}

struct PriceBreakdown: Sendable, Equatable {
    let quantity: Int
    let gstBasisPoints: Int
    let setup: Amount?
    let material: Amount?
    let machining: Amount?
    let perPart: Amount?
    let total: Amount?
    let machiningMinutesPerPart: Double?

    init?(_ json: JSON?) {
        guard let json, json["total"] != nil else { return nil }
        quantity = json["quantity"]?.int ?? 0
        gstBasisPoints = json["gst_basis_points"]?.int ?? 0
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
    let inputs: [String]
    let worker: String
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

struct Tolerance: Sendable, Equatable {
    let value: Double
    let unit: String

    init?(_ json: JSON?) {
        guard let json, let value = json["value"]?.double else { return nil }
        self.value = value
        unit = json["unit"]?.string ?? "mm"
    }

    var text: String { "\(Inspection.formatMeasurement(value)) \(unit)" }
}

struct RequirementRecord: Identifiable, Sendable, Equatable {
    let id: String
    let part: String
    let feature: String?
    let kind: String
    let confirmedBy: String?
    let sourceText: String
    let sourceBy: String?
    let detail: JSON

    init(id: String, json: JSON) {
        self.id = id
        let content = json["content"] ?? .null
        part = content["part"]?.string ?? ""
        feature = content["feature"]?.string
        detail = content["requirement"] ?? .null
        kind = detail["kind"]?.string ?? "requirement"
        confirmedBy = json["confirmed_by"]?.string
        sourceText = content["source"]?["text"]?.string ?? ""
        sourceBy = content["source"]?["by"]?.string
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
                text += "  +\(Inspection.formatMeasurement(upper.value)) / −\(Inspection.formatMeasurement(abs(lower.value))) \(upper.unit)"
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

struct QuoteRecord: Identifiable, Sendable, Equatable {
    let id: String
    let revision: String
    let shop: String
    let profileName: String
    let createdAt: Date?
    let expiresAt: Date?
    let assumptions: [String]
    let openQuestions: [String]
    let price: PriceBreakdown?

    init(id: String, json: JSON) {
        self.id = id
        revision = json["revision"]?.string ?? ""
        shop = json["shop"]?.string ?? ""
        profileName = json["profile_name"]?.string ?? ""
        createdAt = json["created_at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) }
        expiresAt = json["expires_at_ms"]?.double.map { Date(timeIntervalSince1970: $0 / 1000) }
        assumptions = json["assumptions"]?.strings ?? []
        openQuestions = json["open_questions"]?.strings ?? []
        price = PriceBreakdown(json["price"])
    }
}

struct WorkspaceState: Sendable, Equatable {
    let seq: Int
    let parts: [PartRecord]
    let revisions: [String: RevisionRecord]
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

    static let empty = WorkspaceState(json: .object([:]))

    init(json: JSON) {
        seq = json["seq"]?.int ?? 0
        parts = (json["parts"]?.object ?? [:]).map { id, value in
            PartRecord(id: id, name: value["name"]?.string ?? id, revisions: value["revisions"]?.strings ?? [])
        }.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        revisions = (json["revisions"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            result[entry.key] = RevisionRecord(id: entry.key, json: entry.value)
        }
        artifacts = (json["artifacts"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            result[entry.key] = ArtifactRecord(
                id: entry.key, name: entry.value["name"]?.string ?? entry.key,
                mediaType: entry.value["media_type"]?.string ?? "", size: entry.value["size"]?.int ?? 0
            )
        }
        evidence = (json["evidence"]?.object ?? [:]).reduce(into: [:]) { result, entry in
            let value = entry.value
            result[entry.key] = EvidenceRecord(
                id: entry.key, revision: value["revision"]?.string ?? "", check: value["check"]?.string ?? "",
                passed: value["passed"]?.bool ?? false, findings: value["findings"]?.strings ?? [],
                report: value["report"]?.string, inputs: value["inputs"]?.strings ?? [],
                worker: value["worker"]?.string ?? "", features: value["features"]?.strings ?? []
            )
        }
        evidenceOrder = json["evidence_order"]?.strings ?? []
        requirements = (json["requirements"]?.object ?? [:])
            .map { RequirementRecord(id: $0.key, json: $0.value) }
            .sorted { $0.id < $1.id }
        questions = (json["questions"]?.object ?? [:])
            .map { QuestionRecord(id: $0.key, json: $0.value) }
            .sorted { $0.id < $1.id }
        quotes = (json["quotes"]?.object ?? [:])
            .map { QuoteRecord(id: $0.key, json: $0.value) }
            .sorted { ($0.createdAt ?? .distantPast) > ($1.createdAt ?? .distantPast) }
        experiments = json["research"]?["experiments"] ?? .object([:])
        practices = json["research"]?["practices"] ?? .object([:])
        machineProfiles = json["machine_profiles"]?.object?.compactMapValues(\.string) ?? [:]
        priceBook = json["price_book"]?.string
    }

    func part(_ id: String) -> PartRecord? { parts.first { $0.id == id } }

    func latestRevision(of part: PartRecord) -> RevisionRecord? {
        part.revisions.last.flatMap { revisions[$0] }
    }

    /// The most recent evidence of one kind for a revision.
    func latestEvidence(_ check: String, for revision: String) -> EvidenceRecord? {
        evidenceOrder.reversed().lazy.compactMap { evidence[$0] }.first {
            $0.revision == revision && $0.check == check
        }
    }

    func evidence(for revision: String) -> [EvidenceRecord] {
        evidenceOrder.reversed().compactMap { evidence[$0] }.filter { $0.revision == revision }
    }

    func requirements(for part: String) -> [RequirementRecord] { requirements.filter { $0.part == part } }
    func questions(for part: String) -> [QuestionRecord] { questions.filter { $0.part == part } }

    func quotes(for part: PartRecord) -> [QuoteRecord] {
        let ids = Set(part.revisions)
        return quotes.filter { ids.contains($0.revision) }
    }

    func partID(forRevision revision: String) -> String? { revisions[revision]?.part }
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

    init(json: JSON) {
        let report = json["report"] ?? json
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
    let remainingFindings: Int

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
        remainingFindings = json["remaining_findings"]?.array?.count ?? 0
    }

    /// A material change can be applied as a new revision without editing CAD.
    var proposedMaterial: String? { changeKind == "material" ? change["material"]?.string : nil }
}

// MARK: - Shop declarations

struct MachineProfile: Identifiable, Sendable, Equatable, Codable {
    struct Tool: Sendable, Equatable, Codable, Hashable {
        var diameter_mm: Double
        var reach_mm: Double
    }

    var name: String
    var travel_mm: [Double]
    var materials: [String]
    var tools: [Tool]

    var id: String { name }
}

struct PriceBook: Sendable, Equatable, Codable {
    struct Material: Sendable, Equatable, Codable {
        var density_kg_m3: Double
        var price_per_kg_cents: Int
        var removal_rate_mm3_min: Double
    }

    var materials: [String: Material]
    var machine_rate_cents_per_hour: [String: Int]
    var setup_cents: Int
    var per_hole_minutes: Double
    var stock_allowance_mm_per_side: Double
    var gst_basis_points: Int
    var validity_days: Int
}

// MARK: - The event log

struct LedgerEvent: Identifiable, Sendable, Equatable {
    let seq: Int
    let date: Date
    let actor: String
    let type: String
    let digest: String
    let kind: JSON

    var id: Int { seq }

    init?(line: Data) {
        guard let json = try? JSON.parse(line), let seq = json["seq"]?.int else { return nil }
        self.seq = seq
        date = Date(timeIntervalSince1970: (json["at_ms"]?.double ?? 0) / 1000)
        actor = json["actor"]?.string ?? ""
        kind = json["kind"] ?? .null
        type = kind["type"]?.string ?? "event"
        digest = json["digest"]?.string ?? ""
    }

    var category: Category {
        switch type {
        case "part_created", "revision_created", "artifact_added": .design
        case "evidence_recorded": .evidence
        case "requirement_added", "requirement_confirmed", "question_answered", "question_added": .requirements
        case "quote_recorded": .commercial
        default: type.contains("machine") || type.contains("price") ? .shop : .other
        }
    }

    enum Category: String, CaseIterable, Sendable {
        case design = "Design", evidence = "Evidence", requirements = "Requirements"
        case commercial = "Quotes", shop = "Shop", other = "Other"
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
                id: "", revision: "", check: check, passed: passed, findings: [], report: nil, inputs: [], worker: ""
            ).checkTitle
            return "\(name) \(passed ? "passed" : "did not pass")"
        case "requirement_added": return "Recorded a requirement on \(kind["content"]?["part"]?.string ?? "a part")"
        case "requirement_confirmed": return "Confirmed a requirement"
        case "quote_recorded": return "Recorded a quote on \(kind["content"]?["profile_name"]?.string ?? "the shop")"
        default: return type.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    static func read(from url: URL) -> [LedgerEvent] {
        guard let data = try? Data(contentsOf: url) else { return [] }
        return data.split(separator: UInt8(ascii: "\n")).compactMap { LedgerEvent(line: Data($0)) }
    }
}

// MARK: - Formatting

enum Format {
    static func mm(_ value: Double?) -> String {
        guard let value else { return "—" }
        return Inspection.formatMeasurement(value)
    }

    static func short(_ digest: String, _ length: Int = 8) -> String {
        String(digest.prefix(length))
    }

    /// A readable identifier made from a file or part name.
    static func slug(_ text: String) -> String {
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
        while result.hasSuffix("-") { result.removeLast() }
        return result.isEmpty ? "part" : String(result.prefix(48))
    }
}
