import CryptoKit
import Dispatch
import Foundation

@main
struct HarnessSmokeTest {
    @MainActor static func main() throws {
        let tinyVolume = 0.04 * 0.03 * 0.02
        precondition(Inspection.formatMeasurement(tinyVolume) ==
                     0.000024.formatted(.number.precision(.fractionLength(6))),
                     "Tiny positive volumes must not round to zero")
        precondition(Inspection.formatMeasurement(20) == 20.formatted(),
                     "Ordinary feature dimensions should remain unchanged")

        // A hub number that an Int cannot hold exactly is not shown as one.
        precondition(JSON.number(1.8446744073709552e19).int == nil, "A u64 above Int.max must not trap")
        precondition(JSON.number(9_007_199_254_740_994).int == nil, "Above 2^53 the digits are already lost")
        precondition(JSON.number(2.5).int == nil && JSON.number(.nan).int == nil, "A fraction is not a whole number")
        precondition(JSON.number(42).int == 42 && JSON.number(-7).int == -7, "Whole numbers read as they are")
        precondition(Format.whole(1e300) == nil && Format.whole(.infinity) == nil && Format.whole(12.9) == 12,
                     "A computed figure out of range is not known")
        precondition(Format.cents(fromMoneyText: "1e300") == nil && Format.cents(fromMoneyText: "12.5") == 1250,
                     "A typed amount that cannot be held is refused")

        solidCraftRecordRules()
        #if HARNESS_SMOKE_TEST
        designAgentDraftRules()
        try openWorkRules()
        refusalRules()
        #endif

        // A read is applied only when it is the newest one and for the workspace now shown.
        var order = ReadOrder()
        let older = order.next(workspace: "a")
        let newer = order.next(workspace: "a")
        precondition(!order.isCurrent(older, workspace: "a") && order.isCurrent(newer, workspace: "a"),
                     "An older read finishing last is dropped")
        precondition(!order.isCurrent(newer, workspace: "b"), "A read for another workspace is dropped")

        // A render that failed is not started again by a redraw, only once the log has moved on.
        var renders = RenderGate()
        precondition(renders.mayStart("g", seq: 4), "A geometry never tried may start")
        renders.failed("g", seq: 4)
        precondition(!renders.mayStart("g", seq: 4) && renders.mayStart("h", seq: 4) && renders.mayStart("g", seq: 5),
                     "A failed render waits for a change in the log, and only for its own geometry")
        renders.succeeded("g")
        precondition(renders.mayStart("g", seq: 4), "A render that worked clears the failure")

        try jsonRules()
        try hubCacheRules()
        let gateLine = Data(#"{"seq":1,"kind":{"type":"product","record":{"record":{"gate_event":"passed"}}}}"#.utf8)
        precondition(LedgerEvent(line: gateLine)?.title == "Product: passed", "A gate event reads as a sentence in Activity")
        let keyLine = Data(#"{"seq":3,"kind":{"type":"person_key","record":{"kind":"registered","person":"mario","key":"abcdef0123456789"}},"signed":{"key":"abcdef0123456789"}}"#.utf8)
        precondition(LedgerEvent(line: keyLine)?.title == "Registered signing key \(Format.short("abcdef0123456789")) for mario"
                     && LedgerEvent(line: keyLine)?.signedBy == "abcdef0123456789"
                     && LedgerEvent(line: gateLine)?.signedBy == nil, "A key event reads as a sentence and its signature is read")
        let raised = Data(#"{"seq":2,"kind":{"type":"question_raised"}}"#.utf8)
        precondition(LedgerEvent(line: raised)?.category == .requirements, "A raised question files under Requirements with its answer")
        precondition(!LedgerEvent.Category.allCases.map(\.rawValue).contains("Shop"),
                     "The workspace log never holds shop events, so Activity has no Shop series")
        formRules()
        toolFormRules()
        characteristicRules()
        try inspectionNoticeRules()
        dimensionRules()
        shopDraftRules()
        themeRules()
        jobModelRules()
        #if HARNESS_SMOKE_TEST
        try setupSheetPageRules()
        #endif
        approverRules()
        toolpathRules()

        let app = URL(fileURLWithPath: CommandLine.arguments[1])
        let root = URL(fileURLWithPath: CommandLine.arguments[2])
        let stlFixture = URL(fileURLWithPath: CommandLine.arguments[3])
        let jobFixtures = URL(fileURLWithPath: CommandLine.arguments[4], isDirectory: true)
        #if !os(Linux)
        // Foundation on Linux replaces a file by other steps, so what it does there says nothing.
        try designDownloadRules(root: root)
        #endif
        #if HARNESS_SMOKE_TEST
        try updaterRules(app: app, root: root)
        #endif
        try optimizationRules(root: root)
        let harness = Harness(
            executable: app.appendingPathComponent("Contents/MacOS/lsh"),
            storage: root.appendingPathComponent("Lightspeed data")
        )

        let step = root.appendingPathComponent("-sample part.STP")
        try FileManager.default.copyItem(
            at: app.appendingPathComponent("Contents/Resources/plate_with_hole.step"), to: step
        )
        let mislabeled = root.appendingPathComponent("sample part.stl")
        try FileManager.default.copyItem(at: step, to: mislabeled)
        do {
            _ = try harness.inspect(mislabeled, stlUnit: .mm)
            preconditionFailure("A STEP file labeled STL should be refused")
        } catch let error as HarnessError {
            precondition(error.localizedDescription.contains("Refused:"))
        }
        let report = try harness.inspect(step, stlUnit: nil)
        precondition(report.passed && report.measurements != nil, "The packaged sample should pass")
        if let dims = report.measurements?.bboxDimensionsMM {
            precondition(dims.allSatisfy { $0 > 0 }, "Bounding box dimensions should be positive")
        } else {
            preconditionFailure("The sample report should include bounding box dimensions")
        }
        precondition(report.features.contains {
            $0.kind == "hole" && abs($0.diameter_mm - 20) < 1e-9 && ($0.length_mm ?? 0) > 0
        }, "The sample should have a 20 mm hole with positive length")
        precondition(!report.findings.isEmpty, "The single-method warning must be shown")

        let cancelled = ProcessCancelToken()
        cancelled.cancel()
        do {
            _ = try harness.inspect(step, stlUnit: nil, cancelToken: cancelled)
            preconditionFailure("A pre-cancelled inspection should throw HarnessError.cancelled")
        } catch HarnessError.cancelled {
            // Expected.
        }

        let invalid = root.appendingPathComponent("unreadable.step")
        try Data("not a STEP file".utf8).write(to: invalid)
        do {
            _ = try harness.inspect(invalid, stlUnit: nil)
            preconditionFailure("Malformed STEP should be refused")
        } catch let error as HarnessError {
            precondition(error.localizedDescription.contains("Refused:"))
        }

        let mesh = root.appendingPathComponent("mesh.stl")
        try FileManager.default.copyItem(at: stlFixture, to: mesh)
        do {
            _ = try harness.inspect(mesh, stlUnit: nil)
            preconditionFailure("STL should require an explicit unit")
        } catch let error as HarnessError {
            precondition(error.localizedDescription.contains("export"))
        }
        let inches = try harness.inspect(mesh, stlUnit: .in)
        let millimetres = try harness.inspect(mesh, stlUnit: .mm)
        precondition(inches.passed && millimetres.passed)
        if let inVolume = inches.measurements?.volume_mm3, let mmVolume = millimetres.measurements?.volume_mm3 {
            precondition(abs(inVolume / mmVolume - pow(25.4, 3)) < 1e-6, "Use the selected export unit")
        } else {
            preconditionFailure("STL inspections must include measurements")
        }

        let openMesh = root.appendingPathComponent("open mesh.stl")
        try """
        solid open
          facet normal 0 0 1
            outer loop
              vertex 0 0 0
              vertex 1 0 0
              vertex 0 1 0
            endloop
          endfacet
        endsolid open
        """.write(to: openMesh, atomically: true, encoding: .utf8)
        let openReport = try harness.inspect(openMesh, stlUnit: .mm)
        precondition(!openReport.passed && !openReport.findings.isEmpty,
                     "An open mesh should return a failed inspection report, not a refusal")

        try workspaceFlow(app: app, root: root, step: step)
        #if HARNESS_SMOKE_TEST
        try storeFlow(app: app, root: root, step: step)
        #endif
        try signingFlow(app: app, root: root)
        let job = try jobFlow(app: app, root: root, fixtures: jobFixtures)
        #if HARNESS_SMOKE_TEST
        try paperFlow(workspace: job.workspace, result: job.result)
        #endif
        try releaseFlow(app: app, root: root, fixtures: jobFixtures)
        try jobEditorModelRules()
        try jobEditorFlow(app: app, root: root, fixtures: jobFixtures)
        try setupModelRules()
        try cuttingModelRules()
        launchTargetRules()
        try setupFlow(app: app, root: root, fixtures: jobFixtures)
        var designScope = DesignWorkspaceScope()
        precondition(!designScope.changed(to: "workspace-a"))
        precondition(!designScope.changed(to: "workspace-a"), "Reloading the same workspace keeps the design editor")
        precondition(designScope.changed(to: "workspace-b"), "A different workspace clears the design editor")
        precondition(designScope.changed(to: "workspace-a"), "Returning to a workspace starts a fresh editor")
        try structuralPartNames()
        try gateFlow(app: app, root: root, step: step)
        try requirementsFlow(app: app, root: root, step: step)
        try quoteFlow(app: app, root: root, step: step)
        #if !os(Linux)
        // These need the SolidCraft editor and worker the app bundles, which are built for a Mac.
        try designFlow(app: app, root: root, stlFixture: stlFixture)
        try designProposalFlow(app: app, root: root, fixtures: jobFixtures)
        #endif

        #if os(Linux)
        print("The Mac app's client passed every flow but the app's own screens, the updater and the Design tab.")
        #else
        print("Packaged harness passed STEP, STL, refusal, failed-inspection, workspace, signing, product, tool, job, release, job editor, machine setup, cutting data, force data, launch option, design, proposal inbox, design request and Design agent MCP smoke tests.")
        #endif
    }

    /// A signer that keeps what it was asked to sign, or refuses as a cancelled prompt does.
    final class CountingSigner: ActSigner, @unchecked Sendable {
        private let key: SoftwareActSigner
        private let cancels: Bool
        private(set) var reasons: [String] = []
        /// What somebody else does while the next prompt is on screen.
        var meanwhile: (() throws -> Void)?

        init(_ key: SoftwareActSigner, cancels: Bool = false) {
            self.key = key
            self.cancels = cancels
        }

        var actor: String { key.actor }
        var publicKeyHex: String { key.publicKeyHex }

        func sign(_ message: Data, reason: String) throws -> Data {
            reasons.append(reason)
            let other = meanwhile
            meanwhile = nil
            try other?()
            if cancels { throw HarnessError.message("The prompt was cancelled.") }
            return try key.sign(message, reason: reason)
        }
    }

    /// Decision 0004 through the client: a key and a recovery key registered, a change refused unsigned
    /// and recorded once signed, a cancelled prompt, and a new Mac's key added and the old one revoked.
    /// A software key stands in for the Secure Enclave, which CI Macs do not have.
    static func signingFlow(app: URL, root: URL) throws {
        precondition(Hex.decode("00ff7Fa0") == Data([0x00, 0xff, 0x7f, 0xa0]) && Hex.decode("abc") == nil
                     && Hex.decode("zz") == nil && Hex.decode("") == Data(), "Hex reads both cases and refuses odd or bad digits")
        let unsigned = HarnessClient(executable: app.appendingPathComponent("Contents/MacOS/lsh"),
                                     root: root.appendingPathComponent("Signing data"), tenant: "acme", actor: "mario", shop: nil)
        let policyFile = root.appendingPathComponent("signing-policy.json")
        try JSONEncoder().encode(JSON.object([
            "offer_validity_days": .number(30), "gst_basis_points": .number(1500), "approvers": .array([.string("mario")])
        ])).write(to: policyFile)
        _ = try unsigned.declareSourcingPolicy(policyFile)
        let key = SoftwareActSigner(actor: "mario")
        let hex = key.publicKeyHex
        precondition(SigningKeyState.of(local: nil, registered: [hex], known: [key.keyDigest]) == .noKey
                     && SigningKeyState.of(local: key, registered: [], known: []) == .unregistered
                     && SigningKeyState.of(local: key, registered: ["04", hex], known: ["x", key.keyDigest]) == .registered
                     && SigningKeyState.of(local: key, registered: ["04"], known: ["x"]) == .waiting
                     && SigningKeyState.of(local: key, registered: [], known: [key.keyDigest]) == .revoked,
                     "Settings offers what fits the key here and what the log says")
        precondition(Set(STLUnit.choices) == Set(STLUnit.allCases) && Set(STLUnit.choices.map(\.name)).count == STLUnit.allCases.count
                     && !STLUnit.choices.contains { $0.name.contains("\u{39C}") || $0.name.contains("µ") },
                     "Every STL unit has a name that cannot be read as another")
        precondition(key.publicKeyHex.count == 130 && key.publicKeyHex.hasPrefix("04"), "A public key is uncompressed SEC1 hex")
        let recoveryFile = root.appendingPathComponent("recovery key.pem")
        try unsigned.newKeyFile(at: recoveryFile)
        let registered = try unsigned.registerPersonKey(key, recovery: recoveryFile)
        precondition(registered.summary.contains("recovery key"), registered.summary)
        let keys = try unsigned.personKeys()
        precondition(keys["mario"]?.count == 2 && keys["mario"]?.contains(hex) == true, "Both keys read back as mario's: \(keys)")
        precondition(HarnessClient.signingReason(.object(["actor": .string("mario"), "tenant": .string("acme"), "summary": .string("Created part plate.")]))
                     == "sign as mario in acme: Created part plate.", "The prompt says who signs what, where")
        let long = "Approved job job-face-plate-release: manifest \(String(repeating: "4d", count: 32)) and program \(String(repeating: "08", count: 32)), as mario."
        precondition(HarnessClient.signingReason(.object(["actor": .string("mario"), "tenant": .string("acme"), "summary": .string(long)]))
                     == "sign as mario in acme: Approved job job-face-plate-release: manifest 4d4d4d4d4d4d… and program 080808080808…, as mario.",
                     "Digests are cut, so that the prompt holds the whole act")
        let summary = try refusal("An unsigned change by a person with a key is refused") {
            try unsigned.command(["create-part"], positionals: ["plate", "Plate"])
        }
        precondition(summary.contains("must be signed"), summary)
        let counting = CountingSigner(key)
        let signed = unsigned.with(tenant: "acme", signer: counting)
        _ = try signed.command(["create-part"], positionals: ["plate", "Plate"])
        precondition(counting.reasons == ["sign as mario in acme: Created part plate."], "Asked once, and told what for: \(counting.reasons)")
        let state = WorkspaceState(json: try signed.state())
        precondition(state.parts.contains { $0.id == "plate" } && state.personKeys["mario"]?.contains(hex) == true && counting.reasons.count == 1,
                     "The signed change is recorded, and a read asks for nothing")
        // Each act has its own prompt, and a file stored for one asks for none.
        _ = try signed.storeFile(policyFile, mediaType: "application/json")
        _ = try signed.command(["create-part"], positionals: ["cover", "Cover"])
        precondition(counting.reasons.count == 2 && counting.reasons.last == "sign as mario in acme: Created part cover.",
                     "The prompt is about the act: \(counting.reasons)")
        // A person who cancels the prompt writes nothing, and reads why.
        let cancelled = try refusal("A cancelled prompt writes nothing") {
            try unsigned.with(tenant: "acme", signer: CountingSigner(key, cancels: true)).command(["create-part"], positionals: ["lid", "Lid"])
        }
        let unchanged = WorkspaceState(json: try unsigned.state())
        precondition(cancelled.contains("was cancelled") && !unchanged.parts.contains { $0.id == "lid" }, cancelled)
        // Drawing a part to show it is nobody's act: it runs as the app, unsigned.
        let drawing = signed.with(tenant: "acme", actor: HarnessClient.appActor)
        _ = try drawing.command(["create-part"], positionals: ["shown", "Shown"])
        // A key made under one name signs for no other, before anything is sent.
        do {
            _ = try unsigned.with(tenant: "acme", signer: SoftwareActSigner(actor: "mariot"))
                .command(["create-part"], positionals: ["other", "Other"])
            preconditionFailure("A key made for mariot must not sign for mario")
        } catch HarnessError.message(let text) {
            precondition(text.contains("mariot’s"), text)
        }
        let other = SoftwareActSigner(actor: "mario")
        let wrong = try refusal("A change signed with another key is refused") {
            try unsigned.with(tenant: "acme", signer: other).command(["create-part"], positionals: ["lid", "Lid"])
        }
        precondition(wrong.contains("not a key of mario"), wrong)
        // A new Mac's key is added with one that signs; the old one is then revoked, and is spent.
        _ = try signed.admitPersonKey(other.publicKeyHex, for: "mario")
        _ = try unsigned.with(tenant: "acme", signer: other).revokePersonKey("mario", digest: key.keyDigest)
        let after = WorkspaceState(json: try unsigned.state())
        precondition(after.personKeys["mario"]?.contains(hex) == false && after.personKeys["mario"]?.contains(other.publicKeyHex) == true
                     && SigningKeyState.of(local: key, registered: after.personKeys["mario"] ?? [], known: after.knownKeys) == .revoked,
                     "A revoked key reads as revoked")
        _ = try unsigned.verify()
    }

    static func refusal(_ expected: String, _ call: () throws -> Reply) throws -> String {
        do { _ = try call() } catch HarnessError.refused(let summary, _, _) { return summary }
        preconditionFailure(expected)
    }

    /// A quote promises working days from the day it is confirmed. The date comes from what the hub answers
    /// now, and a quote the backlog has overtaken does not read as one that can be ordered.
    static func quoteFlow(app: URL, root: URL, step: URL) throws {
        let client = HarnessClient(executable: app.appendingPathComponent("Contents/MacOS/lsh"),
                                   root: root.appendingPathComponent("Quote data"), tenant: "acme", actor: "mario", shop: "shop")
        let shop = client.with(tenant: "shop", actor: "staff")
        let profile = MachineProfile(name: "example-mill", travel_mm: [300, 200, 150], materials: ["6061-T6"],
                                     tools: [.init(diameter_mm: 20, reach_mm: 15)])
        let profileFile = root.appendingPathComponent("quote-profile.json"), bookFile = root.appendingPathComponent("quote-book.json")
        try JSONEncoder().encode(profile).write(to: profileFile)
        try Data(#"""
        {"materials": {"6061-T6": {"density_kg_m3": 2700, "price_per_kg_cents": 1000, "removal_rate_mm3_min": 5000}},
         "machine_rate_cents_per_hour": {"example-mill": 6000}, "setup_cents": 250, "per_hole_minutes": 0.25,
         "stock_allowance_mm_per_side": 1, "gst_basis_points": 1500, "validity_days": 14,
         "lead_time": {"handling_business_days": 2, "available_hours_per_business_day": 1, "default_material_lead_days": 3}}
        """#.utf8).write(to: bookFile)
        _ = try shop.declareMachineProfile(profileFile)
        _ = try shop.declarePriceBook(bookFile)
        try client.createPart("plate", name: "Plate")
        let revision = try client.createRevision(part: "plate", artifacts: ["geometry": client.addArtifact(step, mediaType: "model/step")],
                                                 material: "6061-T6", quantity: 40)
        _ = try client.inspect(revision)
        _ = try client.checkDFM(revision)
        let quotes = try [40, 41].map { quantity in
            let reply = try client.requestQuote(revision, quantity: quantity)
            guard let id = reply.metadata["quote"]?.string else { preconditionFailure("A quote names itself: \(reply.summary)") }
            return id
        }
        guard let lead = WorkspaceState(json: try client.state()).quotes.first(where: { $0.id == quotes[1] })?.leadTime else {
            preconditionFailure("The book declares lead times, so the quote has one")
        }
        precondition(lead.text == "Standard · \(lead.workingDays) working days from confirmation", "The promise is days, not a date: \(lead.text)")
        let before = try client.quoteAnswers(quotes)
        precondition(quotes.allSatisfy { before[$0]?.standing == .valid && (before[$0]?.shipsAt ?? .distantPast) > Date()
                                            && before[$0]?.shipText?.contains(" if confirmed ") == true },
                     "While it can be ordered the hub gives a date for today: \(before)")

        let intent = try client.command(["order", "intent"], [.value("idempotency-key", "first"), .value("recipient", "Goods in"),
                                                              .value("destination", "1 Example Street")], positionals: [quotes[0]])
        guard let order = intent.metadata["order"]?.string else { preconditionFailure("An intent names its order: \(intent.metadata.prettyText)") }
        _ = try client.command(["order", "confirm"], positionals: [order])
        let after = try client.quoteAnswers(quotes)
        guard let overtaken = after[quotes[1]] else { preconditionFailure("The hub answers for each quote") }
        precondition(overtaken.standing == .requote && overtaken.shipsAt == nil && overtaken.shipText == nil
                     && overtaken.findings.first?.hasPrefix("The shop's backlog has grown: this job now needs ") == true
                     && overtaken.nextActions == ["Request a fresh quote; this one cannot be ordered."]
                     && overtaken.statusText.hasPrefix("valid, but it cannot be ordered. The shop's backlog"),
                     "A valid quote that confirmation would refuse does not read as valid, and says why: \(overtaken)")
        precondition(QuoteAnswer(reply: nil, askedAt: Date()) == nil && LeadTime(nil) == nil && LeadTime(.null) == nil,
                     "No answer and no lead time are neither a status nor a promise")
    }

    /// What a requirements check says of a part whose only open requirement is one the hub cannot check: the
    /// hub's words, and not that the requirements are not met.
    static func requirementsFlow(app: URL, root: URL, step: URL) throws {
        let data = root.appendingPathComponent("Requirement data")
        let client = HarnessClient(executable: app.appendingPathComponent("Contents/MacOS/lsh"),
                                   root: data, tenant: "acme", actor: "mario", shop: nil)
        try client.createPart("plate", name: "Plate")
        let revision = try client.createRevision(part: "plate", artifacts: ["geometry": client.addArtifact(step, mediaType: "model/step")],
                                                 material: "6061-T6", quantity: 1)
        _ = try client.inspect(revision)
        let request = root.appendingPathComponent("thread.txt")
        try Data("- Tapped M6\n".utf8).write(to: request)
        _ = try client.readIntake(part: "plate", artifact: client.storeFile(request, mediaType: "text/plain"))
        let requirements = { WorkspaceState(json: try client.state()).requirements(for: "plate") }
        guard let thread = try requirements().first?.id else { preconditionFailure("The request states a thread") }
        _ = try client.confirmRequirement(thread, feature: nil)
        let checked = try client.checkRequirements(revision)
        let notice = InspectionNotice.requirementsChecked(checked)
        let state = WorkspaceState(json: try client.state())
        guard let check = state.latestEvidence("requirements.check", for: revision), let digest = check.report else {
            preconditionFailure("The check is recorded with its report")
        }
        let report = try JSON.parse(Data(contentsOf: HarnessClient.artifactURL(root: data, tenant: "acme", digest: digest)))
        precondition(!notice.passed && notice.title == checked.summary && notice.title.hasSuffix("the hub can check; 1 cannot be checked here.")
                     && RequirementsVerdict(passed: check.passed, report: report) == .notChecked(1),
                     "The notice says what the hub said: \(notice)")
    }

    /// A gate level that was passed reads as standing only while the hub says that it does.
    static func gateFlow(app: URL, root: URL, step: URL) throws {
        let client = HarnessClient(executable: app.appendingPathComponent("Contents/MacOS/lsh"),
                                   root: root.appendingPathComponent("Gate data"), tenant: "acme", actor: "mario", shop: nil)
        func file(_ name: String, _ json: JSON) throws -> String {
            let url = root.appendingPathComponent("gate-\(name).json")
            try JSONEncoder().encode(json).write(to: url)
            return url.path
        }
        _ = try client.declareSourcingPolicy(URL(fileURLWithPath: file("policy", .object([
            "offer_validity_days": .number(30), "gst_basis_points": .number(1500), "approvers": .array([.string("mario")])]))))
        try client.createPart("plate", name: "Plate")
        let part = try client.createRevision(part: "plate", artifacts: ["geometry": client.addArtifact(step, mediaType: "model/step")],
                                             material: "6061-T6", quantity: 1)
        _ = try client.inspect(part)
        _ = try client.createProduct("stand", name: "Stand")
        let made = try client.command(["product", "revise"], positionals: ["stand", file("lines", .array([.object([
            "designator": .string("P1"), "item": .object(["part_revision": .string(part)]), "route": .string("make"),
            "quantity": .object(["value": .string("1"), "unit": .string("each")])])]))])
        let added = try client.command(["requirement", "add"], positionals: [file("requirement", .object([
            "product": .string("stand"), "statement": .string("Holds a 10 kg load"), "source": .string("brief")]))])
        guard let revision = made.metadata["product_revision"]?.string, let requirement = added.metadata["requirement"]?.string else {
            preconditionFailure("The product and its requirement name themselves")
        }
        _ = try client.confirmProductRequirement(requirement)
        let none = GateStanding(metadata: try client.gateShow(revision).metadata, revision: revision)
        _ = try client.command(["gate", "pass"], positionals: [revision, "concept"])
        let passed = GateStanding(metadata: try client.gateShow(revision).metadata, revision: revision)
        precondition(none?.text == "No level passed yet" && passed?.text == "Concept" && passed?.lapsed.isEmpty == true,
                     "A passed level that stands is shown: \(String(describing: passed))")
        _ = try client.command(["requirement", "withdraw"], [.value("reason", "No load now")], positionals: [requirement])
        let lapsed = GateStanding(metadata: try client.gateShow(revision).metadata, revision: revision)
        precondition(lapsed?.text == "No level stands now" && lapsed?.holds == "concept" && lapsed?.lapsed.map(\.level) == ["concept"]
                     && lapsed?.lapsed.first?.reasons.first?.contains("has no confirmed requirement") == true,
                     "A level that lapsed does not read as held, and says why: \(String(describing: lapsed))")
        let state = WorkspaceState(json: try client.state())
        precondition(state.products.heldLevel(of: revision) == "concept" && state.products.product("stand").map(state.products.changeNeedsReason) == true,
                     "A change still needs its reason, as the hub asks for one after any level passed")
    }

    static func structuralPartNames() throws {
        let state = try WorkspaceState(json: JSON.parse(Data("""
            {
              "parts": {
                "plate": {"name":"Plate","revisions":["plate-rev"]},
                "bracket": {"name":"Bracket","revisions":["bracket-rev"]}
              },
              "revisions": {"plate-rev":{"part":"plate"}, "bracket-rev":{"part":"bracket"}},
              "products": {"verification":{"structural":[
                {"content":{"product_revision":"product-rev","part_revision":"plate-rev","feature":"Hole1","report":"plate-report"}},
                {"content":{"product_revision":"product-rev","part_revision":"bracket-rev","feature":"Hole1","report":"bracket-report"}}
              ]}}
            }
            """.utf8)))
        let results = state.products.structuralResults
        precondition(results.map(\.feature) == ["Hole1", "Hole1"])
        precondition(results.compactMap { state.partName(forRevision: $0.partRevision) } == ["Plate", "Bracket"],
                     "Simulations of identically named features must name the part of each")
    }

    static func solidCraftRecordRules() {
        func documents(_ ids: [String], active: String, start: Bool = false) -> SolidCraftDocuments {
            SolidCraftDocuments(.object([
                "active_document_id": .string(active),
                "start_page": .bool(start),
                "documents": .array(ids.map { .object(["document_id": .string($0)]) })
            ]))!
        }
        let start = documents(["sample", "new-design"], active: "new-design", start: true)
        precondition(start.startPage && start.activeID == "new-design",
                     "SolidCraft reports Start separately from the active design")
        var records = SolidCraftRecords<String>()
        records.update(start)
        records["sample"] = "part-one"
        records["new-design"] = "part-two"
        precondition(Set(records.openRecords) == ["part-one", "part-two"],
                     "Both open saved designs are visible even from Start")
        precondition(records["sample"] == "part-one", "An unambiguous design keeps its part")
        records.update(documents(["sample", "sample", "new-design"], active: "sample"))
        precondition(records["sample"] == nil && records["new-design"] == "part-two",
                     "Only a duplicated ID loses its links")
        records.update(documents(["sample", "new-design"], active: "sample"))
        precondition(records["sample"] == nil, "A survivor must never inherit the former links")
        records["sample"] = "part-three"
        precondition(records["sample"] == nil, "Saving a survivor must not reattach links to a duplicated ID")
        records.update(documents(["sample"], active: "sample"))
        precondition(records["new-design"] == nil, "A closed design loses its links")
        precondition(records.openRecords.isEmpty, "Closed and ambiguous designs cannot become agent targets")
        records.update(documents(["new-design"], active: "new-design"))
        records.update(documents(["sample", "new-design"], active: "sample"))
        records["sample"] = "part-four"
        precondition(records["sample"] == nil, "Reopening a duplicate does not clear the session rule")

        let draft = documents(["draft"], active: "draft")
        let preview = documents(["draft", "preview"], active: "preview")
        var draftLinks = SolidCraftRecords<String>()
        draftLinks.update(draft)
        draftLinks["draft"] = "unsaved draft's part"
        draftLinks.update(preview)
        precondition(preview.importedPreviewID(preserving: draft, blank: "blank") == "preview")
        precondition(draftLinks["draft"] == "unsaved draft's part" && draftLinks["preview"] == nil,
                     "Opening a preview must keep the draft's links and not assign them to the preview")
        precondition(documents(["preview"], active: "preview").importedPreviewID(preserving: draft, blank: "blank") == nil,
                     "Replacing the draft is not a preview")
        precondition(documents(["draft", "blank"], active: "blank").importedPreviewID(preserving: draft, blank: "blank") == nil,
                     "A blank tab is not an imported preview")
        let dirty = SolidCraftDocuments(.object([
            "active_document_id": .string("preview"), "start_page": .bool(false),
            "documents": .array([.object(["document_id": .string("draft"), "dirty": .bool(true)]),
                                 .object(["document_id": .string("preview"), "dirty": .bool(false)])])
        ]))
        precondition(dirty?.dirtyIDs == ["draft"], "A clean active preview must not hide a draft's unsaved edits")
    }

    static func designDownloadRules(root: URL) throws {
        let source = root.appendingPathComponent("design-download")
        let destination = root.appendingPathComponent("downloaded-design.sc")
        let original = Data("first export".utf8)
        try original.write(to: source)
        try DesignDownload.save(source, to: destination)
        let created = try Data(contentsOf: destination)
        precondition(created == original, "Download must create a new file")
        let replacement = Data("second export".utf8)
        try replacement.write(to: source)
        try DesignDownload.save(source, to: destination)
        let replaced = try Data(contentsOf: destination)
        precondition(replaced == replacement, "Download must replace an existing file with the new bytes")
    }

    static func designProposalFlow(app: URL, root: URL, fixtures: URL) throws {
        let client = HarnessClient(executable: app.appendingPathComponent("Contents/MacOS/lsh"),
                                   root: root.appendingPathComponent("Proposal workspace"),
                                   tenant: "review", actor: "mario", shop: "review-shop")
        let shop = client.with(tenant: "review-shop")
        let agent = client.with(tenant: client.tenant, actor: "review-agent")
        let worker = app.appendingPathComponent("Contents/Resources/DesignWorker")
        let fixture = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-release-records.json")))
        func write(_ json: JSON, name: String) throws -> URL {
            let path = root.appendingPathComponent("proposal-\(name).json")
            try JSONEncoder().encode(json).write(to: path)
            return path
        }
        func seed(_ name: String, length: Int) throws -> URL {
            let commands = try write(.object(["commands": .array([.object([
                "command": .string("solid.box"),
                "params": .object(["length": .number(Double(length)), "width": .number(10),
                                   "height": .number(10), "body_name": .string("Plate")])
            ]), .object([
                "command": .string("solid.box"),
                "params": .object(["length": .number(12), "width": .number(10), "height": .number(10),
                                   "corner": .array([.number(40), .number(0), .number(0)]), "body_name": .string("Mate")])
            ])])]), name: "\(name)-commands")
            let source = root.appendingPathComponent("proposal-\(name).json")
            let result = try Lsh.run(worker.appendingPathComponent("solidcraft-cli"),
                                     ["run", commands.path, "--save", source.path, "--quiet"], in: root)
            guard result.status == 0 else { throw HarnessError.message(result.stderr) }
            return source
        }
        let appeared = DispatchSemaphore(value: 0)
        let fallback = LogWatch.start(at: client.logURL) { appeared.signal() }
        defer { fallback.forEach { $0.cancel() } }
        try client.createPart("plate", name: "Plate")
        precondition(appeared.wait(timeout: .now() + 5) == .success, "A new tenant log must wake its directory watcher")
        _ = try client.declareSourcingPolicy(write(fixture["policy"] ?? .null, name: "policy"))
        _ = try shop.declareMachineProfile(write(fixture["machine_profile"] ?? .null, name: "mill"))
        let declaration = try write(.object([
            "name": .string("solidcraft"), "version": .string("0.68.0"), "sandbox": .string("none"),
            "timeout_seconds": .number(280), "command": .array([
                .string("/usr/bin/python3"), .string(worker.appendingPathComponent("solidcraft_worker.py").path),
                .string(worker.appendingPathComponent("solidcraft-cli").path)
            ])
        ]), name: "worker")
        let baseSource = try seed("base", length: 20)
        let saved = try client.submitDesign(String(contentsOf: baseSource, encoding: .utf8),
                                            outputs: ["Plate": "plate", "Mate": "mate"], baseRevisions: [:],
                                            materials: ["Plate": "6061-T6"], worker: worker)
        let base = saved.metadata["outputs"]?["Plate"]?["revision"]?.string ?? ""
        try claudeDesignSetup(client: client, worker: worker, root: root, base: base)
        let baseline = try client.drainDesignChanges(afterSeq: 0)
        let empty = try client.designChanges(afterSeq: baseline.nextSeq)
        precondition(baseline.hasChanges && !empty.hasChanges && !empty.hasMore && empty.nextSeq == baseline.nextSeq)

        let selection = try JSON.parse(Data(#"{"kind":"face","body":"Plate","index":2,"name":"Extrude.Top","point":[10,5,10],"surface":{"normal":[0,0,1]}}"#.utf8))
        guard let picked = SolidCraftTarget(selection) else { throw HarnessError.message("The SolidCraft face did not decode.") }
        let target = picked.target
        precondition(picked.body == "Plate" && target.kind == .face && target.entityID == "Plate/Extrude.Top"
                     && target.pointMM == [10, 5, 10] && target.normal == [0, 0, 1])
        precondition(SolidCraftTarget(.object([:])) == nil && WorkspaceState.empty.designRequests.isEmpty)
        let badTarget = try JSON.parse(Data(#"{"kind":"vertex","point":[10,"not a coordinate",10]}"#.utf8))
        precondition(SolidCraftTarget(badTarget) == nil)
        let ignoredRequest = try client.createDesignRequest(part: "plate", revision: base,
                                                             goal: "Check stock clearance", target: nil)
        let faceRequest = try client.createDesignRequest(part: "plate", revision: base,
                                                         goal: "Add clearance to this face", target: target)
        guard let ignoredID = ignoredRequest.metadata["request_id"]?.string,
              let faceID = faceRequest.metadata["request_id"]?.string else {
            throw HarnessError.message("The design request was not filed.")
        }
        let listed = try agent.command(["design", "requests"], [.value("part", "plate"), .value("status", "open")])
        precondition(Set(listed.metadata["requests"]?.array?.compactMap { $0["id"]?.string } ?? []) == Set([ignoredID, faceID]))
        let requests = try WorkspaceState(json: client.state()).designRequests
        precondition(requests[faceID]?.target == target && requests[faceID]?.status == .open
                     && requests[faceID]?.revision == base && requests[faceID]?.part == "plate"
                     && requests[faceID]?.author == client.actor && requests[faceID]?.tenant == client.tenant
                     && requests[faceID]?.goal == "Add clearance to this face")
        _ = try client.resolveDesignRequest(ignoredID, status: "dismissed", note: "Already checked")
        let requestChanges = try client.drainDesignChanges(afterSeq: baseline.nextSeq)
        precondition(requestChanges.hasChanges)

        let changed = DispatchSemaphore(value: 0)
        let watch = LogWatch.start(at: client.logURL) { changed.signal() }
        defer { watch.forEach { $0.cancel() } }
        func propose(_ name: String, length: Int, requestID: String? = nil) throws -> (String, String) {
            let source = try seed(name, length: length)
            var options: [LshOption] = [
                .value("source", source.path), .value("base", base),
                .value("rationale", "Review \(name)"), .value("design-worker", declaration.path)
            ]
            if let requestID { options.append(.value("request-id", requestID)) }
            let reply = try agent.command(["design", "propose"], options, positionals: ["plate"])
            guard let id = reply.metadata["proposal"]?.string else { throw HarnessError.message(reply.summary) }
            return (id, try String(contentsOf: source, encoding: .utf8))
        }
        let (id, previewText) = try propose("longer", length: 25, requestID: faceID)
        precondition(changed.wait(timeout: .now() + 5) == .success, "A proposal from another client must wake the log watcher")
        let proposedCursor = try client.drainDesignChanges(afterSeq: requestChanges.nextSeq)
        precondition(proposedCursor.hasChanges && proposedCursor.nextSeq > requestChanges.nextSeq)
        let optIn = try client.designAutoApplyStart()
        let (declined, _) = try propose("shorter", length: 15)
        let pending = try WorkspaceState(json: client.state())
        precondition(Set(pending.openDesignProposals.map(\.id)) == Set([id, declined]))
        let adoptionStatus = DesignAgentStatus.proposalReady(id)
        let declineStatus = DesignAgentStatus.proposalReady(declined)
        precondition(adoptionStatus.visible(in: pending.openDesignProposals) != nil
                     && declineStatus.visible(in: pending.openDesignProposals) != nil)
        precondition(pending.part("plate")?.revisions == [base] && pending.designSources[id] == nil)
        guard let proposal = pending.openDesignProposals.first(where: { $0.id == id }) else {
            throw HarnessError.message("The proposal is missing from the inbox.")
        }
        precondition(proposal.author == "review-agent" && proposal.rationale == "Review longer" && proposal.base == base)
        let liveTarget = DesignAgentTarget(part: proposal.part, revision: base)
        let ledger = LedgerEvent.read(from: client.logURL)
        precondition(optIn.afterSeq == proposedCursor.nextSeq && optIn.afterSeq > requestChanges.nextSeq)
        precondition(optIn.next(in: pending.openDesignProposals, events: ledger, openRevisions: [base])?.id == declined,
                     "A proposal already on the hub at opt-in must stay manual even if the inbox has not refreshed")
        var autoApply = DesignAutoApply(afterSeq: requestChanges.nextSeq)
        precondition(autoApply.next(in: pending.openDesignProposals, events: ledger, openRevisions: [base])?.id == id)
        precondition(autoApply.next(in: pending.openDesignProposals, events: ledger, openRevisions: []) == nil)
        autoApply.markReviewed(id)
        precondition(autoApply.next(in: pending.openDesignProposals, events: ledger, openRevisions: [base])?.id == declined)
        let afterBoth = DesignAutoApply(afterSeq: pending.seq)
        precondition(afterBoth.next(in: pending.openDesignProposals, events: ledger, openRevisions: [base]) == nil)
        let savedIDs = saved.metadata["outputs"]?.object?.values.compactMap { $0["revision"]?.string } ?? []
        let allTargets = pending.designAgentTargets(savedRevisions: savedIDs + [base])
        precondition(allTargets.map(\.part).sorted() == ["mate", "plate"] && allTargets.contains(liveTarget))
        precondition(pending.liveDesignProposal(in: allTargets, excluding: [declined])?.id == id)
        precondition(pending.liveDesignProposal(in: [liveTarget], excluding: [declined])?.id == id)
        precondition(pending.liveDesignProposal(in: [liveTarget], excluding: [id, declined]) == nil)
        precondition(pending.liveDesignProposal(in: [.init(part: "unrelated", revision: base)], excluding: []) == nil)
        precondition(pending.adoptedDesignRevision(id) == nil)
        let openedPreview = try client.openDesign(proposal.input, worker: worker)
        precondition(openedPreview.text == previewText && openedPreview.source != nil)
        let report = try JSON.parse(Data(contentsOf: HarnessClient.artifactURL(
            root: client.root, tenant: client.tenant, digest: proposal.verification
        )))
        guard let verified = DesignProposalVerification(report, output: proposal.output),
              let before = verified.base?.volume, let after = verified.proposed?.volume else {
            throw HarnessError.message("The proposal report has no comparison.")
        }
        precondition(abs(before - 2000) < 0.01 && abs(after - 2500) < 0.01)
        precondition(verified.geometryValid == true && verified.predictionsVerified == true
                     && verified.cleared == [] && verified.added == [])
        let unavailable = DesignProposalVerification(.object([:]), output: "Plate")
        precondition(unavailable == nil)
        let deltas = try JSON.parse(Data(#"{"verification":{"base_dfm_findings":["M: Old","M: Same"],"outputs":{"Plate":{"findings":["M: Same","M: New"]}},"quote_delta":{"standard":{"currency":"NZD","ex_gst_cents":-100,"incl_gst_cents":-115}}}}"#.utf8))
        let compared = DesignProposalVerification(deltas, output: "Plate")
        precondition(compared?.cleared == ["M: Old"] && compared?.added == ["M: New"])
        precondition(compared?.prices == [.init(id: "standard", exGST: -100, inclGST: -115)])
        precondition(compared?.base == nil && compared?.predictionsVerified == nil)
        func travel(_ axis: String, _ required: String) -> String {
            "mill-1: Part (including stock) needs \(required) mm on \(axis); Mill has 200.000 mm of travel. Reduce part \(axis) dimension to at most 198.000 mm (allowing 1.000 mm stock per side)."
        }
        let stillBlocked = travel("X", "220.000")
        let removed = travel("Y", "250.000")
        let introduced = travel("Z", "230.000")
        let travelReport = JSON.object(["verification": .object([
            "base_dfm_findings": .array([.string(travel("X", "240.000")), .string(removed)]),
            "outputs": .object(["Plate": .object(["findings": .array([.string(stillBlocked), .string(introduced)])])])
        ])])
        let travelComparison = DesignProposalVerification(travelReport, output: "Plate")
        precondition(travelComparison?.cleared == [removed] && travelComparison?.added == [introduced]
                     && travelComparison?.currentWarnings == [stillBlocked, introduced],
                     "Changing the required travel must not clear or add a blocker on the same axis")

        _ = try refusalInFull("An unnamed actor cannot adopt") { try agent.adoptDesignProposal(id) }
        _ = try client.declineDesignProposal(declined, reason: "Keep the longer plate")
        let afterDecline = try WorkspaceState(json: client.state())
        precondition(declineStatus.visible(in: afterDecline.openDesignProposals) == nil
                     && adoptionStatus.visible(in: afterDecline.openDesignProposals) != nil,
                     "Declining clears only the ready status for the declined proposal")
        guard let mateID = saved.metadata["outputs"]?["Mate"]?["revision"]?.string,
              let mate = pending.revisions[mateID] else { throw HarnessError.message("The mate revision is missing.") }
        let materialID = try client.createRevision(part: mate.part, artifacts: mate.artifacts, parent: mate.id,
                                                   material: "6061-T6")
        _ = try client.adoptDesignProposal(id)
        let decisions = try client.drainDesignChanges(afterSeq: proposedCursor.nextSeq)
        let decided = try WorkspaceState(json: client.state())
        precondition(decisions.hasChanges && decisions.nextSeq == decided.seq && decided.openDesignProposals.isEmpty)
        precondition(adoptionStatus.visible(in: decided.openDesignProposals) == nil,
                     "Adopting clears the ready status for the adopted proposal")
        precondition(decided.designRequests[ignoredID]?.status == .dismissed
                     && decided.designRequests[ignoredID]?.resolutionNote == "Already checked"
                     && decided.designRequests[faceID]?.status == .resolved
                     && decided.designRequests[faceID]?.resolvedByProposal == id
                     && decided.designRequests[faceID]?.closedBy == client.actor
                     && decided.designRequests[faceID]?.closedAt != nil)
        let events = LedgerEvent.read(from: client.logURL)
        precondition(events.contains { $0.type == "design_declined" && $0.kind["reason"]?.string == "Keep the longer plate" })
        guard let revision = decided.designRevisions(events: events).first, revision.id == id, revision.number == 2 else {
            throw HarnessError.message("The adopted revision did not appear in the Design revision picker.")
        }
        precondition(decided.adoptedDesignRevision(id) == revision,
                     "Immediate adoption must open the same editable revision as the picker")
        precondition(decided.adoptedDesignRevision(declined) == nil)
        precondition(decided.latestEvidence("geometry.inspect", for: id) == nil
                     && decided.latestEvidence("dfm.check", for: id) == nil)
        let fallbackReport = decided.adoptedDesignVerification(for: revision.id) {
            $0 == proposal.verification ? report : nil
        }
        precondition(fallbackReport?.proposed == verified.proposed && fallbackReport?.proposed?.area != nil
                     && fallbackReport?.proposed?.envelope?.count == 3 && fallbackReport?.dfmPassed == true
                     && fallbackReport?.currentWarnings == verified.currentWarnings)
        let blockedReport = try JSON.parse(Data(#"{"verification":{"outputs":{"Plate":{"passed":false,"findings":["No capable profile"]}}}}"#.utf8))
        let blocked = decided.adoptedDesignVerification(for: revision.id) { _ in blockedReport }
        precondition(blocked?.dfmPassed == false && blocked?.currentWarnings == ["No capable profile"])
        precondition(DesignAutoApply.check(base: base, current: base, dirty: false, report: verified) == .apply)
        precondition(DesignAutoApply.check(base: base, current: id, dirty: false, report: verified) == .stale)
        precondition(DesignAutoApply.check(base: base, current: base, dirty: true, report: verified) == .unsaved)
        precondition(DesignAutoApply.check(base: base, current: base, dirty: false, report: blocked) == .unverified)
        let siblingFailure = try JSON.parse(Data(#"{"verification":{"passed":false,"predictions_verified":true,"outputs":{"Plate":{"geometry_valid":true,"passed":true},"Mate":{"geometry_valid":true,"passed":false}}}}"#.utf8))
        let targetPassed = DesignProposalVerification(siblingFailure, output: "Plate")
        precondition(targetPassed?.dfmPassed == true)
        precondition(DesignAutoApply.check(base: base, current: base, dirty: false, report: targetPassed) == .unverified,
                     "A passing target body must not hide a sibling's failed DFM")
        precondition(DesignAutoApply.check(base: base, current: base, dirty: false, report: nil) == .unverified)
        precondition(decided.adoptedDesignVerification(for: declined) { _ in report } == nil
                     && decided.adoptedDesignVerification(for: revision.id) { _ in nil } == nil)
        let opened = try client.openDesign(revision.input, worker: worker)
        guard let recipe = opened.source else { throw HarnessError.message("The editable recipe is missing.") }
        let reopened = opened.text
        precondition(reopened == previewText && recipe.baseRevisions["Plate"] == id)
        precondition(recipe.outputs["Mate"] == mate.part && recipe.baseRevisions["Mate"] == materialID
                     && recipe.materials["Mate"] == "6061-T6",
                     "A retained sibling must use the latest base and material when reopening an adoption")
        _ = try client.submitDesign(reopened, outputs: recipe.outputs, baseRevisions: recipe.baseRevisions,
                                    materials: recipe.materials, worker: worker)

        guard let current = try WorkspaceState(json: client.state()).part("plate")?.revisions.last else {
            throw HarnessError.message("The current plate revision is missing.")
        }
        let scriptSource = try write(.object(["commands": .array([.object([
            "command": .string("solid.box"),
            "params": .object(["length": .number(26), "width": .number(10),
                               "height": .number(10), "body_name": .string("Plate")])
        ])])]), name: "command-script")
        let scriptReply = try agent.command(["design", "propose"], [
            .value("source", scriptSource.path), .value("base", current),
            .value("rationale", "Rebuild a plate from a command script"), .value("design-worker", declaration.path)
        ], positionals: ["plate"])
        let scriptState = try WorkspaceState(json: client.state())
        guard let scriptID = scriptReply.metadata["proposal"]?.string,
              let script = scriptState.openDesignProposals.first(where: { $0.id == scriptID }) else {
            throw HarnessError.message("The command-script proposal is missing.")
        }
        let scriptPreview = try client.openDesign(script.input, worker: worker)
        let imported = try JSON.parse(Data(scriptPreview.text.utf8))
        guard let step = imported["features"]?.array?.first?["step"]?.string else {
            throw HarnessError.message("The command-script preview does not contain STEP geometry.")
        }
        precondition(scriptPreview.source == nil && !step.isEmpty,
                     "A command-script proposal previews its recorded STEP, not the script")
        _ = try client.adoptDesignProposal(scriptID)
        let scriptAdopted = try WorkspaceState(json: client.state())
        guard let picked = scriptAdopted.designRevisions(events: LedgerEvent.read(from: client.logURL)).first,
              picked.id == scriptID else { throw HarnessError.message("The adopted command script is missing from the picker.") }
        let scriptReopened = try client.openDesign(picked.input, worker: worker)
        let reimported = try JSON.parse(Data(scriptReopened.text.utf8))
        precondition(scriptReopened.source == nil && reimported["features"]?.array?.first?["step"]?.string == step,
                     "The adopted command script also opens from the verified STEP")

        // A feed can cross a page boundary and can advance over unrelated events without matches.
        let afterSave = try client.drainDesignChanges(afterSeq: decisions.nextSeq)
        try client.createPart("cursor", name: "Cursor coverage")
        let artifact = try client.addArtifact(baseSource, mediaType: "application/json")
        var parent: String?
        for quantity in 1...101 {
            parent = try client.createRevision(part: "cursor", artifacts: ["source": artifact], parent: parent, quantity: quantity)
        }
        let firstPage = try client.designChanges(afterSeq: afterSave.nextSeq)
        let drained = try client.drainDesignChanges(afterSeq: afterSave.nextSeq)
        let filtered = try client.designChanges(afterSeq: afterSave.nextSeq, part: "plate")
        precondition(firstPage.hasMore && firstPage.hasChanges && drained.hasChanges && drained.nextSeq > firstPage.nextSeq)
        precondition(!filtered.hasMore && !filtered.hasChanges && filtered.nextSeq == drained.nextSeq)
        _ = try refusalInFull("A future design cursor must be refused") {
            try client.designChanges(afterSeq: drained.nextSeq + 1)
        }
        try designAgentFlow(client: client, worker: worker, root: root, original: baseSource, target: target,
                            source: seed("agent-edit", length: 28), draft: seed("unsaved-draft", length: 37))
    }

    static func claudeDesignSetup(client: HarnessClient, worker: URL, root: URL, base: String) throws {
        let config = root.appendingPathComponent("claude_desktop_config.json")
        let original = Data(#"{"mcpServers":{"other":{"command":"/bin/true"}},"preferences":{"theme":"dark"}}"#.utf8)
        try original.write(to: config)
        try client.configureClaudeDesktop(worker: worker, config: config)
        let configured = try JSON.parse(Data(contentsOf: config))
        precondition(configured["preferences"]?["theme"]?.string == "dark")
        let servers = configured["mcpServers"]?.object ?? [:]
        precondition(servers.count == 2 && servers["other"]?["command"]?.string == "/bin/true")
        let args = servers.first(where: { $0.key.hasPrefix("lsh-design-") })?.value["args"]?.strings ?? []
        guard let path = args.first(where: { $0.hasPrefix("--design-active=") })?.dropFirst("--design-active=".count) else {
            throw HarnessError.message("Claude Desktop did not get a workspace-scoped registration.")
        }
        precondition(!args.contains(where: { $0.contains(base) || $0.hasPrefix("--design-request") }))
        let target = DesignAgentTarget(part: "plate", revision: base)
        try client.publishDesignTargets([target])
        let targets = try JSONDecoder().decode([DesignAgentTarget].self,
                                               from: Data(contentsOf: URL(fileURLWithPath: String(path))))
        precondition(targets == [target])
        try client.configureClaudeDesktop(worker: worker, config: config)
        let repeated = try JSON.parse(Data(contentsOf: config))
        precondition(repeated == configured, "Connecting again updates the same server without affecting other settings")
        let malformed = Data(#"{"mcpServers":[]}"#.utf8)
        try malformed.write(to: config)
        do {
            try client.configureClaudeDesktop(worker: worker, config: config)
            preconditionFailure("Invalid Claude settings must be refused")
        } catch HarnessError.message(let message) {
            precondition(message.contains("mcpServers"))
        }
        let preserved = try Data(contentsOf: config)
        precondition(preserved == malformed)
    }

    static func designAgentFlow(client: HarnessClient, worker: URL, root: URL, original: URL, target: DesignTarget,
                                source: URL, draft: URL) throws {
        let part = "agent-plate"
        let saved = try client.submitDesign(String(contentsOf: original, encoding: .utf8),
                                            outputs: ["Plate": part, "Mate": "agent-mate"], baseRevisions: [:],
                                            materials: ["Plate": "6061-T6"], worker: worker)
        guard let base = saved.metadata["outputs"]?["Plate"]?["revision"]?.string else {
            throw HarnessError.message("The mock agent's base revision was not saved.")
        }
        let initial = try WorkspaceState(json: client.state())
        let unsaved = try Data(contentsOf: draft)
        let goal = "Leave more clearance near the selected face. Keep {mcpConfig} as literal text."
        let fixture = root.appendingPathComponent("mock-design-agent.py")
        try #"""
        import json
        import subprocess
        import sys

        prompt, config, source_path = sys.argv[1:]
        assert "Keep {mcpConfig} as literal text." in prompt
        with open(config) as stream:
            server = json.load(stream)["mcpServers"]["lsh-design"]
        args = dict(arg.split("=", 1) for arg in server["args"] if "=" in arg)
        part = args["--design-part"]
        base = args["--design-revision"]
        request = args["--design-request"]
        assert all(value in prompt for value in (part, base, request))
        with open(source_path) as stream:
            source = json.load(stream)
        proc = subprocess.Popen([server["command"], *server["args"]], stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, text=True)
        def rpc(method, params, id=None):
            message = {"jsonrpc": "2.0", "method": method, "params": params}
            if id is not None:
                message["id"] = id
            proc.stdin.write(json.dumps(message) + "\n")
            proc.stdin.flush()
            if id is not None:
                response = json.loads(proc.stdout.readline())
                assert "error" not in response, response
                return response["result"]
        def tool(id, name, args):
            response = rpc("tools/call", {"name": name, "arguments": args}, id)
            assert not response["isError"], response
            return response["structuredContent"]["metadata"]
        try:
            init = rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                      "clientInfo": {"name": "mock-design-agent", "version": "1"}}, 1)
            assert init["protocolVersion"] == "2025-06-18"
            rpc("notifications/initialized", {})
            context = tool(2, "design.context", {"part": part, "revision": base})
            assert context["is_current"] and context["design_json"]
            linked = next(r for r in context["design_requests"] if r["id"] == request)
            assert linked["revision"] == base and linked["target"]["entity_id"] == "Plate/Extrude.Top"
            predictions = {"Plate": {"volume_mm3": 2800}}
            preflight = tool(3, "design.preflight", {"base": base, "source": source, "predictions": predictions})
            assert not preflight["committed"]
            assert preflight["worker"]["sandboxed"], preflight
            proposal = tool(4, "design.propose", {"part": part, "base": base, "source": source,
                            "rationale": "Mock clearance check", "predictions": predictions, "request_id": request})
            assert proposal["committed"] and proposal["current_revision"] == base
        finally:
            proc.stdin.close()
            assert proc.wait(timeout=10) == 0
        """#.write(to: fixture, atomically: true, encoding: .utf8)
        let template = try JSONEncoder().encode(["/usr/bin/python3", fixture.path, "{prompt}", "{mcpConfig}", source.path])
        let runner = try DesignAgentRunner(String(decoding: template, as: UTF8.self))
        let setup = try client.prepareDesignAgent(.init(part: part, revision: base, goal: goal, target: target),
                                                  worker: worker)
        precondition(setup.copyText.contains("lsh-design") && setup.copyText.contains(goal))
        precondition(setup.copyText.contains("Never ask the user clarifying questions.")
                     && setup.prompt.contains("the assumptions you made and the choices left open"),
                     "Both copied and runner prompts must carry the autonomous MCP guidance")
        let preCancelled = ProcessCancelToken()
        preCancelled.cancel()
        do {
            _ = try client.runDesignAgent(runner, setup: setup, cancelToken: preCancelled)
            preconditionFailure("A cancelled run must not launch the agent.")
        } catch HarnessError.cancelled {}
        let beforeRun = try client.designAgentProposal(part: part, requestID: setup.requestID, afterSeq: initial.seq)
        precondition(beforeRun == nil)
        let code = try client.runDesignAgent(runner, setup: setup, cancelToken: ProcessCancelToken())
        precondition(code == 0, "Mock MCP agent exited with status \(code).")
        let state = try WorkspaceState(json: client.state())
        guard let id = try client.designAgentProposal(part: part, requestID: setup.requestID, afterSeq: initial.seq),
              let proposal = state.openDesignProposals.first(where: { $0.id == id }) else {
            throw HarnessError.message("The mock MCP agent's proposal is missing from the live inbox.")
        }
        let report = try JSON.parse(Data(contentsOf: HarnessClient.artifactURL(
            root: client.root, tenant: client.tenant, digest: proposal.verification
        )))
        let verification = DesignProposalVerification(report, output: proposal.output)
        precondition(proposal.base == base && proposal.author == "design-agent"
                     && verification?.geometryValid == true && verification?.predictionsVerified == true)
        precondition(state.designRequests[setup.requestID]?.target == target
                     && state.designRequests[setup.requestID]?.author == "design-prompt"
                     && state.designRequests[setup.requestID]?.status == .open)
        let unchanged = try Data(contentsOf: draft)
        precondition(state.part(part)?.revisions == initial.part(part)?.revisions && unchanged == unsaved,
                     "The run must leave both the saved revision and the unsaved draft alone.")
        let verified = try client.verify()
        precondition(verified.ok)
    }

    static func designFlow(app: URL, root: URL, stlFixture: URL) throws {
        let resources = app.appendingPathComponent("Contents/Resources")
        let editor = resources.appendingPathComponent("DesignEditor")
        let build = try JSON.parse(Data(contentsOf: editor.appendingPathComponent("build.json")))
        precondition(build["version"]?.string == "0.68.0-15d9c15905ce32c6")
        let worker = resources.appendingPathComponent("DesignWorker")
        let client = HarnessClient(executable: app.appendingPathComponent("Contents/MacOS/lsh"),
                                   root: root, tenant: "design-smoke", actor: "mario", shop: nil)
        let script = root.appendingPathComponent("test-design-commands.json")
        let design = root.appendingPathComponent("test-design.json")
        let input = root.appendingPathComponent("test-design-input.json")
        let body = "Body1 (2)"
        let output = DesignOutput.name(for: body)
        func runDesign(_ commands: String, startingAt source: String? = nil) throws -> String {
            try commands.write(to: script, atomically: true, encoding: .utf8)
            var args = ["run", script.path, "--save", design.path, "--quiet"]
            if let source {
                try source.write(to: input, atomically: true, encoding: .utf8)
                args += ["--in", input.path]
            }
            let result = try Lsh.run(worker.appendingPathComponent("solidcraft-cli"),
                                     args, in: root)
            guard result.status == 0 else { throw HarnessError.message(result.stderr) }
            return try String(contentsOf: design, encoding: .utf8)
        }
        func volume(_ reply: Reply) -> Decimal? {
            reply.metadata["outputs"]?[output]?["measured"]?["volume_mm3"]?.string.flatMap { Decimal(string: $0) }
        }
        let text = try runDesign("""
            {"commands":[{"command":"parameters.add","params":{"name":"base","expression":"10","unit":"mm"}},
            {"command":"parameters.add","params":{"name":"wall","expression":"base","unit":"mm"}},
            {"command":"solid.box","params":{"length":30,"width":"base * 2","height":"wall","body_name":"\(body)"}}]}
            """)
        let outputs = [output: "design-box"]
        precondition(DesignOutput.name(for: "_Plate") == "_Plate")
        precondition(output == "Body1_2")
        precondition(DesignOutput.name(for: " é / ") == "Body")
        precondition(DesignOutput.name(for: String(repeating: "A", count: 65)) == String(repeating: "A", count: 64))
        let parameters: [String: JSON] = [
            "wall": .object(["value": .string("20"), "unit": .string("mm"), "min": .string("5"), "max": .string("30")]),
            "d1": .object(["value": .string("40"), "unit": .string("mm")])
        ]
        let first = try client.submitDesign(text, outputs: outputs, baseRevisions: [:],
                                            materials: [:], parameters: parameters, worker: worker)
        precondition(volume(first) == 16_000, "The hub applies both the parameter and the feature dimension overrides")
        precondition(DesignOutput.summary(first.metadata["outputs"]) == "Recorded outputs: Body1_2.")
        let firstID = first.metadata["outputs"]?[output]?["revision"]?.string ?? ""
        let saved = DesignResults(outputs: first.metadata["outputs"], findings: first.findings)
        precondition(saved.bodies.map(\.name) == [output] && saved.bodies.map(\.revision) == [firstID])
        precondition(saved.bodies.first?.volume.flatMap { Decimal(string: $0) } == 16_000)
        precondition(saved.findings.contains("The design worker ran without a sandbox. Do not run source you have not read."),
                     "The results panel must show the finding from the save that recorded this revision")
        let state = try WorkspaceState(json: client.state())
        let overrides = try refusalInFull("Saved overrides must not be dropped by the agent") {
            try client.prepareDesignAgent(.init(part: "design-box", revision: firstID, goal: "Edit the wall", target: nil),
                                          worker: worker)
        }
        precondition(overrides.summary.contains("saved parameter overrides"))
        let afterOverrides = try WorkspaceState(json: client.state())
        precondition(afterOverrides.seq == state.seq, "Refusing an overridden revision must not file a request")
        guard let recipe = state.designSources[firstID] else {
            throw HarnessError.message("The recorded revision has no design source.")
        }
        let opened = try client.designSource(recipe, worker: worker)
        precondition(recipe.outputs == outputs, "Open must keep the original part mapping")
        precondition(recipe.parameters == parameters, "Open must retain the recorded parameter overrides")
        precondition(recipe.results.bodies == saved.bodies, "Open must use the submission's output revisions")
        precondition(recipe.results.findings == saved.findings, "Open must keep the recorded worker's sandbox warning")
        let renamed = try runDesign("""
            {"commands":[{"command":"parameters.change","params":{"name":"base","new_name":"stock"}},
            {"command":"parameters.change","params":{"name":"stock","expression":"12 mm"}}]}
            """, startingAt: opened)
        let second = try client.submitDesign(renamed, outputs: recipe.outputs, baseRevisions: recipe.baseRevisions,
                                             materials: [:], worker: worker)
        precondition(volume(second) == 19_200, "Both overrides survive a dependency rename without a submission override")
        let secondID = second.metadata["outputs"]?[output]?["revision"]?.string ?? ""
        let revised = try WorkspaceState(json: client.state())
        precondition(revised.revisions[secondID]?.parent == firstID && secondID != firstID)
        let historical = try refusalInFull("The agent cannot propose against a historical revision") {
            try client.prepareDesignAgent(.init(part: "design-box", revision: firstID, goal: "Edit the wall", target: nil),
                                          worker: worker)
        }
        precondition(historical.summary.contains("no longer current"))
        let afterHistorical = try WorkspaceState(json: client.state())
        precondition(afterHistorical.seq == revised.seq, "Refusing a historical revision must not file a request")
        let resaved = DesignResults(outputs: second.metadata["outputs"], findings: second.findings)
        precondition(resaved.bodies.map(\.revision) == [secondID], "A later save refreshes the panel to the new revision")
        let oldInspection = try client.inspect(firstID)
        let inspected = try WorkspaceState(json: client.state())
        let oldEvidence = inspected.latestEvidence("geometry.inspect", for: firstID)
        precondition(oldEvidence != nil && oldInspection.checkPassed)
        precondition(resaved.bodies.first?.inspectionFindings(oldEvidence, report: nil) == [],
                     "A later revision must not show inspection findings from its predecessor")
        let edited = try runDesign("""
            {"commands":[{"command":"parameters.change","params":{"name":"wall","expression":"15 mm"}}]}
            """, startingAt: renamed)
        let stale = try refusalInFull("The originally opened revision is now stale") {
            try client.submitDesign(edited, outputs: recipe.outputs, baseRevisions: recipe.baseRevisions,
                                    materials: [:], worker: worker)
        }
        precondition(stale.summary.contains("stale base revision") && stale.summary.contains(secondID))
        let third = try client.submitDesign(edited, outputs: recipe.outputs, baseRevisions: [output: secondID],
                                            materials: [:], worker: worker)
        precondition(volume(third) == 14_400, "A new wall expression must supersede the recorded override")
        let beforeRefusal = try WorkspaceState(json: client.state())
        let refused = try refusal("A missing body must be refused") {
            try client.submitDesign(text, outputs: ["Missing": "design-box"],
                                    baseRevisions: ["Missing": third.metadata["outputs"]?[output]?["revision"]?.string ?? ""],
                                    materials: [:], worker: worker)
        }
        let afterRefusal = try WorkspaceState(json: client.state())
        precondition(refused.contains("Missing") && afterRefusal.seq == beforeRefusal.seq)

        precondition(WorkspaceState.empty.designRevisions(events: []).isEmpty)
        let log = root.appendingPathComponent("design-smoke/events.jsonl")
        let recent = afterRefusal.designRevisions(events: LedgerEvent.read(from: log))
        precondition(recent.map(\.number) == [3, 2, 1] && recent.last?.input == .design(recipe),
                     "Recent design revisions should be newest first and open their exact source")

        guard let thirdID = third.metadata["outputs"]?[output]?["revision"]?.string,
              let original = afterRefusal.revisions[thirdID] else {
            throw HarnessError.message("The last design submission did not record a revision.")
        }
        let materialID = try client.createRevision(part: original.part, artifacts: original.artifacts,
                                                   parent: thirdID, material: "6061-T6", quantity: original.quantity,
                                                   units: original.units)
        var meshArtifacts = original.artifacts
        meshArtifacts["mesh"] = try client.addArtifact(stlFixture, mediaType: "model/stl")
        let meshID = try client.createRevision(part: original.part, artifacts: meshArtifacts, parent: materialID,
                                               material: "6061-T6", units: ["mesh": "mm"])
        let derived = try WorkspaceState(json: client.state()).designRevisions(events: LedgerEvent.read(from: log))
        precondition(derived.prefix(2).map(\.id) == [meshID, materialID])
        for (id, entry) in zip([meshID, materialID], derived.prefix(2)) {
            guard entry.id == id, case .design(let source) = entry.input else {
                throw HarnessError.message("A derived design revision did not open its retained source.")
            }
            precondition(source.outputs == outputs && source.materials == [output: "6061-T6"])
            precondition(source.results.bodies.first?.revision == id)
            let reopened = try client.designSource(source, worker: worker)
            precondition(reopened == edited, "Derived revisions preserve the original editable design")
            if id == meshID {
                let saved = try client.submitDesign(reopened, outputs: source.outputs, baseRevisions: source.baseRevisions,
                                                    materials: source.materials, worker: worker)
                let savedID = saved.metadata["outputs"]?[output]?["revision"]?.string ?? ""
                let resaved = try WorkspaceState(json: client.state()).revisions[savedID]
                precondition(savedID == meshID && resaved?.part == original.part && resaved?.material == "6061-T6",
                             "An unchanged save must keep the cross-checked revision")
            }
        }

        let multiBody = try runDesign("""
            {"commands":[{"command":"solid.box","params":{"length":10,"width":10,"height":10,"body_name":"Base"}},
            {"command":"solid.box","params":{"length":15,"width":10,"height":10,"body_name":"Cover"}},
            {"command":"solid.box","params":{"length":20,"width":10,"height":10,"body_name":"Spacer"}}]}
            """)
        let multiOutputs = ["Base": "multi-base", "Cover": "multi-cover", "Spacer": "multi-spacer"]
        let multi = try client.submitDesign(multiBody, outputs: multiOutputs, baseRevisions: [:],
                                            materials: ["Cover": "6061-T6", "Spacer": "6061-T6"], worker: worker)
        let multiState = try WorkspaceState(json: client.state())
        func crossCheckRevision(_ body: String, material: String?) throws -> String {
            guard let id = multi.metadata["outputs"]?[body]?["revision"]?.string,
                  let revision = multiState.revisions[id] else {
                throw HarnessError.message("No revision for \(body).")
            }
            var artifacts = revision.artifacts
            artifacts["mesh"] = meshArtifacts["mesh"]
            let checked = try client.createRevision(part: revision.part, artifacts: artifacts,
                                                    parent: id, material: material, units: ["mesh": "mm"])
            _ = try client.inspect(checked, crossCheck: "mesh")
            return checked
        }
        let baseID = try crossCheckRevision("Base", material: "6061-T6")
        let coverID = try crossCheckRevision("Cover", material: "7075-T6")
        let spacerID = try crossCheckRevision("Spacer", material: nil)
        let checkedState = try WorkspaceState(json: client.state())
        let multiRevisions = try checkedState.designRevisions(events: LedgerEvent.read(from: log))
        guard let base = multiRevisions.first(where: { $0.id == baseID }), case .design(let multiSource) = base.input else {
            throw HarnessError.message("A derived multi-body revision did not open its retained source.")
        }
        precondition(multiSource.materials == ["Base": "6061-T6", "Cover": "7075-T6"],
                     "Opening a derived revision must keep sibling materials, even when they were cleared")
        precondition(multiSource.baseRevisions == ["Base": baseID, "Cover": coverID, "Spacer": spacerID],
                     "Opening a cross-checked design must use the derived sibling bases")
        for body in multiSource.results.bodies {
            precondition(body.revision == multiSource.baseRevisions[body.name],
                         "Results must link to the revision opened for each body")
            precondition(checkedState.latestEvidence("geometry.inspect", for: body.revision) != nil,
                         "Results must be able to find each body's recorded inspection")
        }
        let reopenedMulti = try client.designSource(multiSource, worker: worker)
        let savedMulti = try client.submitDesign(reopenedMulti, outputs: multiSource.outputs,
                                                 baseRevisions: multiSource.baseRevisions,
                                                 materials: multiSource.materials, worker: worker)
        let savedMultiState = try WorkspaceState(json: client.state())
        let savedMaterials = multiOutputs.keys.reduce(into: [String: String]()) { materials, name in
            let id = savedMulti.metadata["outputs"]?[name]?["revision"]?.string ?? ""
            materials[name] = savedMultiState.revisions[id]?.material
        }
        precondition(savedMaterials == multiSource.materials, "Saving must not revert a sibling's material change")

        let plate = resources.appendingPathComponent("plate_with_hole.step")
        let bracket = resources.appendingPathComponent("l_bracket.step")
        for file in [plate, bracket] {
            let model = try DesignModelImport.step(file, worker: worker)
            let parsed = try JSON.parse(Data(model.utf8))
            let feature = parsed["features"]?.array?.first
            precondition(feature?["step"]?.string?.hasPrefix("ISO-10303-21") == true,
                         "A sample or local STEP import should embed the geometry in the design JSON")
        }
        let invalid = root.appendingPathComponent("invalid-design.step")
        try Data("not a STEP model".utf8).write(to: invalid)
        let importFailure = try refusalInFull("A malformed design import must be refused") {
            try DesignModelImport.step(invalid, worker: worker)
        }
        precondition(importFailure.summary.contains("Could not import invalid-design.step"))

        let oversized = root.appendingPathComponent("oversized-design.step")
        let raw = try String(contentsOf: plate, encoding: .utf8)
        let comment = "/* " + String(repeating: "STEP model padding ", count: 50) + "*/\n"
        let padded = raw.replacingOccurrences(of: "\nHEADER;", with: "\n" + String(repeating: comment, count: 4500) + "HEADER;")
        try padded.write(to: oversized, atomically: true, encoding: .utf8)
        let sizeFailure = try refusalInFull("A STEP import exceeding the design source limit must be refused") {
            try DesignModelImport.step(oversized, worker: worker)
        }
        precondition(sizeFailure.summary.contains("4 MiB"))

        try client.createPart("step-plate", name: "STEP plate")
        let geometry = try client.addArtifact(plate, mediaType: "model/step")
        let stepID = try client.createRevision(part: "step-plate", artifacts: ["geometry": geometry])
        let withStep = try WorkspaceState(json: client.state())
        let stepOnly = try refusalInFull("The agent needs editable SolidCraft source, not just STEP") {
            try client.prepareDesignAgent(.init(part: "step-plate", revision: stepID, goal: "Edit the plate", target: nil),
                                          worker: worker)
        }
        precondition(stepOnly.summary.contains("no editable SolidCraft design"))
        let afterStepOnly = try WorkspaceState(json: client.state())
        precondition(afterStepOnly.seq == withStep.seq, "Refusing STEP-only source must not file a request")
        let newest = withStep.designRevisions(events: LedgerEvent.read(from: log)).first
        precondition(newest == DesignRevision(id: stepID, name: "STEP plate", number: 1, input: .step(geometry)))
        let imported = try client.designModel(geometry, worker: worker)
        let openedStep = try JSON.parse(Data(imported.utf8))
        precondition(openedStep["features"]?.array?.first?["step"]?.string?.isEmpty == false)
    }

    /// What the forms accept before anything is sent to the hub.
    static func formRules() {
        precondition(Format.isIdentifier("john_smith") && Format.isIdentifier(String(repeating: "a", count: 64)),
                     "The hub's rule allows a-z, 0-9, - and _ up to 64 characters")
        precondition(!Format.isIdentifier("John") && !Format.isIdentifier("") && !Format.isIdentifier("a b")
                     && !Format.isIdentifier("é") && !Format.isIdentifier(String(repeating: "a", count: 65)),
                     "Anything else is refused, never rewritten")
        let cut = String(repeating: "a", count: 47) + " b"
        precondition(Format.slug(cut) == String(repeating: "a", count: 47) && Format.isIdentifier(Format.slug(cut)),
                     "A slug that is cut at 48 characters never ends in a dash: \(Format.slug(cut))")
        precondition(Format.slug("台灯", fallback: "") == "" && Format.slug("Stand A") == "stand-a",
                     "A name with no ASCII letters suggests no identifier")

        precondition(OfferDraft.minorUnits("11.50") == 1150 && OfferDraft.minorUnits("0.01") == 1
                     && OfferDraft.minorUnits("999999999999.99") == 99_999_999_999_999, "Prices become whole cents")
        precondition(OfferDraft.minorUnits("0") == nil && OfferDraft.minorUnits("1e3") == nil
                     && OfferDraft.minorUnits("12345678901234567890123") == nil && OfferDraft.minorUnits("1.234") == nil,
                     "A zero, sub-cent or too long price is refused, not wrapped")
        precondition(Format.wholeCount("10") == 10 && Format.wholeCount("+5") == nil && Format.wholeCount("99999999999") == nil
                     && Format.wholeCount("1,000") == nil && Format.wholeCount("") == nil && Format.wholeCount("4294967295") == 4_294_967_295
                     && Format.wholeCount("4294967296") == nil, "A count is digits only and fits the hub's u32")
        precondition(Format.quoteQuantity(typed: "50", revision: 4) == 50 && Format.quoteQuantity(typed: nil, revision: 4) == 4
                     && Format.quoteQuantity(typed: "x", revision: 4) == 4 && Format.quoteQuantity(typed: "0", revision: nil) == nil,
                     "A quantity typed in the Quote step is the one quoted")
        let staleBuild = JSON.object(["stale_lines": .number(1),
                                      "lead_time": .object(["longest_stated_days": .number(3), "not_stated": .array([])])])
        let currentBuild = JSON.object(["stale_lines": .number(0),
                                        "lead_time": .object(["longest_stated_days": .number(3), "not_stated": .array([.string("A2")])])])
        precondition(LeadTimeSummary(build: staleBuild).days == nil && !LeadTimeSummary(build: staleBuild).certain
                     && LeadTimeSummary(build: staleBuild).caption == "Not known: 1 line uses a stale offer",
                     "A lead time that rests on a stale offer is not shown")
        precondition(LeadTimeSummary(build: currentBuild).days == 3 && !LeadTimeSummary(build: currentBuild).certain
                     && LeadTimeSummary(build: currentBuild).caption == "1 line states none",
                     "A current lead time is shown, with the lines that state none")
        precondition(OfferDraft.leadDays("14") == 14 && OfferDraft.leadDays("14 days") == nil
                     && OfferDraft.leadDays("2 weeks") == nil && OfferDraft.leadDays("4294967296") == nil,
                     "A lead time is a whole number of days the hub can hold")
        var draft = OfferDraft(item: ItemRef(kind: "catalogue", reference: "m5"), supplier: "fastener-co",
                               url: "HTTPS://example.com", price: "11.50", currency: "nzd ", gstIncluded: true, packSize: "50",
                               leadDays: "2 weeks", capture: URL(fileURLWithPath: "/tmp/listing.zzqx9"))
        precondition(draft.problems.count == 3 && !draft.isReady, "Link, lead time and a capture with no usable type are refused before sending")
        for (name, type) in [("a.HTML", "text/html"), ("a.jpeg", "image/jpeg"), ("a.pdf", "application/pdf"),
                             ("a.webarchive", "application/x-webarchive"), ("a.webp", "image/webp"), ("a.gif", "image/gif")] {
            precondition(OfferDraft.mediaType(for: URL(fileURLWithPath: "/tmp/\(name)")) == type,
                         "\(name) is recorded as \(type): \(String(describing: OfferDraft.mediaType(for: URL(fileURLWithPath: "/tmp/\(name)"))))")
        }
        precondition(OfferDraft.mediaType(for: URL(fileURLWithPath: "/tmp/listing")) == nil, "A file with no extension has no usable type")
        draft.url = " https://example.com/m5 "
        draft.leadDays = "3"
        draft.capture = URL(fileURLWithPath: "/tmp/listing.HTML")
        precondition(draft.isReady && draft.currencyCode == "NZD", "A valid draft is ready, with the currency trimmed")
        draft.gstIncluded = nil
        precondition(!draft.isReady && draft.problems.contains { $0.contains("includes GST") } && draft.spec["price"] == nil,
                     "A price with no GST basis chosen is not recorded, and nothing is assumed")
        draft.gstIncluded = false
        precondition(draft.isReady && draft.spec["price"]?["gst"]?.string == "excluded", "Ex GST is sent when chosen")
        draft.gstIncluded = true
        precondition(draft.spec["url"]?.string == "https://example.com/m5" && draft.spec["lead_time_days"]?.int == 3
                     && draft.spec["price"]?["minor_units"]?.int == 1150 && draft.spec["price"]?["currency"]?.string == "NZD",
                     "The offer file holds what was typed, checked")

        precondition(Format.basisPoints(fromPercent: "12.5") == 1250 && Format.basisPoints(fromPercent: "15") == 1500
                     && Format.basisPoints(fromPercent: "12,5") == 1250 && Format.basisPoints(fromPercent: "100.01") == nil,
                     "GST is read the same in every locale")
        precondition(Format.percentText(basisPoints: 1250) == "12.5" && Format.percentText(basisPoints: 1500) == "15",
                     "GST is shown the same in every locale")
        let existing = JSON.object([
            "offer_validity_days": .number(30), "gst_basis_points": .number(1500), "approvers": .array([.string("a")]),
            "fx": .object(["USD": .object(["nzd_per_unit": .string("1.7"), "source": .string("bank"), "as_of": .string("2026-12-01")])])
        ])
        let changed = SourcingPolicyForm.json(keeping: existing, validityDays: 10, gstBasisPoints: 1250, approvers: ["b"])
        precondition(changed["fx"] == existing["fx"] && changed["offer_validity_days"]?.int == 10
                     && changed["approvers"]?.strings == ["b"], "A policy change keeps the exchange rates the form does not show")

        let gated = ProductsModel(json: .object([
            "products": .object(["p": .object(["name": .string("P"), "revisions": .array([.string("r1"), .string("r2")])])]),
            "gates": .object(["passes": .array([
                .object(["product_revision": .string("r1"), "level": .string("pilot")]),
                .object(["product_revision": .string("r2"), "level": .string("concept")]),
                .object(["product_revision": .string("r2"), "level": .string("prototype")])
            ])])
        ]))
        precondition(gated.heldLevel(of: "r2") == "prototype" && gated.heldLevel(of: "r1") == "pilot"
                     && gated.heldLevel(of: "r3") == nil, "The highest level a revision holds is read from the state")
        precondition(gated.product("p").map(gated.changeNeedsReason) == true, "A new revision after a held level needs a reason")
        // r1 passed concept after r2 was made from it; r3 is r2 changed, with a reason.
        func baseline(_ ids: [String], changes: [String: JSON], parents: [String: String] = ["r2": "r1", "r3": "r2"]) -> String? {
            let model = ProductsModel(json: .object([
                "products": .object(["p": .object(["name": .string("P"), "revisions": .array(ids.map(JSON.string))])]),
                "revisions": .object(Dictionary(uniqueKeysWithValues: ids.map { id in
                    (id, .object(["product": .string("p"), "parent": parents[id].map(JSON.string) ?? .null, "lines": .array([])]))
                })),
                "gates": .object([
                    "passes": .array([.object(["product_revision": .string("r1"), "level": .string("concept")])]),
                    "changes": .object(changes)
                ])
            ]))
            return model.product("p").flatMap(model.baseline)
        }
        precondition(baseline(["r1", "r2"], changes: [:]) == "r1", "A level behind the latest revision asks for a reason")
        precondition(baseline(["r1", "r2", "r3"], changes: ["r3": .object([:])]) == nil, "A recorded change is gone on with")
        precondition(baseline(["r1", "r2"], changes: [:], parents: [:]) == "r1", "So does a level beside it")
        let settled = ProductsModel(json: .object([
            "sourcing": .object(["offers": .object([
                "o1": .object(["approved_by": .string("ann")]), "o2": .object(["approved_by": .null, "rejected": .null]),
                "o3": .object(["rejected": .object(["reason": .string("no")])])])]),
            "verification": .object([
                "requirements": .object(["q1": .object(["confirmed": .object([:])]), "q2": .object(["confirmed": .null])]),
                "assumptions": .object(["a1": .object(["answer": .object([:])]), "a2": .object(["answer": .null])])])
        ]))
        precondition(settled.isSettled("o1") && settled.isSettled("o3") && !settled.isSettled("o2")
                     && settled.isSettled("q1") && !settled.isSettled("q2")
                     && settled.isSettled("a1") && !settled.isSettled("a2"),
                     "An offer approved or rejected, a requirement confirmed and an assumption answered are done in the state")
    }

    /// A hub length: a value and its unit.
    static func length(_ value: Double, _ unit: String) -> JSON { .object(["value": .number(value), "unit": .string(unit)]) }

    /// The Inspect table: bands in mm whatever the stated unit, the hub's verdict, every requirement shown.
    /// An inspection that ran and did not pass (exit code 3) is never announced as a success.
    static func inspectionNoticeRules() throws {
        func reply(_ exitCode: Int32, _ findings: [String]) throws -> Reply {
            try Reply(json: .object(["ok": .bool(true), "summary": .string("s"), "findings": .array(findings.map(JSON.string)),
                                     "artifacts": .array([]), "next_actions": .array([]), "recovery_hint": .null,
                                     "metadata": .object([:])]), exitCode: exitCode)
        }
        let differs = "The two methods disagree: volume (mm3) differs: 56858.407346 against 24000.000000."
        let bad = try reply(3, [differs]), good = try reply(0, [])
        precondition(InspectionNotice.crossChecked(bad) != InspectionNotice.crossChecked(good)
                     && !InspectionNotice.crossChecked(bad).passed && InspectionNotice.crossChecked(bad).detail == differs,
                     "Two methods that disagree say so")
        #if HARNESS_SMOKE_TEST
        precondition(Banner(.crossChecked(bad)).kind == .info && Banner(.crossChecked(good)).kind == .success,
                     "Only a cross-check that passed is a success")
        #endif
        precondition(!InspectionNotice.inspected(bad).passed && InspectionNotice.inspected(good).passed
                     && InspectionNotice.revised("0123456789", bad).title == "Created revision 01234567, but its inspection did not pass"
                     && InspectionNotice.revised("0123456789", good).title == "Created revision 01234567",
                     "An inspection and a new revision say what the inspection found")
    }

    static func characteristicRules() {
        func requirement(_ id: String, nominal: JSON, upper: JSON, lower: JSON, confirmedBy: String?) -> RequirementRecord {
            var record: [String: JSON] = ["content": .object([
                "part": .string("plate"), "feature": .string("f1"),
                "source": .object(["text": .string("Bore"), "by": .string("customer")]),
                "requirement": .object(["kind": .string("dimension"), "measure": .string("diameter"),
                                        "nominal": nominal, "upper": upper, "lower": lower])
            ])]
            if let confirmedBy { record["confirmed_by"] = .string(confirmedBy) }
            return RequirementRecord(id: id, json: .object(record))
        }
        let inspection = InspectionReport(json: .object(["features": .array([
            .object(["id": .string("f1"), "kind": .string("hole"), "diameter_mm": .number(20.0), "through": .bool(true)])
        ])]))
        let inches = requirement("a-inch", nominal: length(0.7874, "in"), upper: length(0.0008, "in"), lower: length(0, "in"),
                                 confirmedBy: "mario")
        let microns = requirement("b-um", nominal: length(20, "mm"), upper: length(21, "um"), lower: length(0, "um"),
                                  confirmedBy: "mario")
        let unconfirmed = requirement("c-new", nominal: length(20, "mm"), upper: length(0.1, "mm"), lower: length(-0.1, "mm"),
                                      confirmedBy: nil)
        let outcomes: [JSON] = [
            .object(["requirement": .string("a-inch"), "confirmed": .bool(true), "status": .string("met")]),
            .object(["requirement": .string("b-um"), "confirmed": .bool(false), "status": .string("met")])
        ]
        let rows = Characteristic.rows(inspection: inspection, requirements: [inches, microns, unconfirmed], outcomes: outcomes)
        let featureRows = rows.filter { $0.featureID == "f1" }
        precondition(featureRows.count == 3 && Set(featureRows.map(\.id)).count == 3,
                     "Every requirement on a feature gets its own row: \(featureRows.map(\.id))")
        guard let inch = featureRows.first(where: { $0.id.hasSuffix("a-inch") }),
              let micron = featureRows.first(where: { $0.id.hasSuffix("b-um") }),
              let fresh = featureRows.first(where: { $0.id.hasSuffix("c-new") }) else {
            preconditionFailure("Each requirement's row is found by its id")
        }
        guard let position = inch.bandPosition, position >= 0, position <= 1 else {
            preconditionFailure("0.7874 in +0.0008/-0 holds a 20.0 mm bore: \(String(describing: inch.bandPosition))")
        }
        precondition(abs(position - (20.0 - 19.99996) / 0.02032) < 1e-6, "The band is computed in mm")
        precondition(inch.status == .met && inch.nominalText == "0.7874 in" && inch.toleranceText == "+0.0008 / −0 in",
                     "The stated figures are shown as stated, with their unit: \(inch.nominalText) \(inch.toleranceText)")
        precondition(micron.status == .met && micron.detail?.hasSuffix("checked before it was confirmed") == true
                     && inch.detail?.contains("checked before") == false,
                     "A verdict recorded before the confirmation is shown as it is, with a note: \(String(describing: micron.detail))")
        precondition(micron.bandPosition.map { abs($0) < 1e-9 } == true, "A 20 mm bore sits at the bottom of 20 mm +21/-0 µm")
        precondition(fresh.status == .unconfirmed, "An unconfirmed requirement reads as unconfirmed")
        let unchecked = Characteristic.rows(inspection: inspection, requirements: [inches], outcomes: [
            .object(["requirement": .string("a-inch"), "confirmed": .bool(true), "status": .string("unchecked")])
        ])
        precondition(unchecked.first?.status == .notChecked, "The hub's \"unchecked\" is not \"not met\"")
        let none = Characteristic.rows(inspection: inspection, requirements: [inches], outcomes: [])
        precondition(none.first?.status == .notChecked, "A confirmed requirement with no check yet is not checked")
        // The Requirements step row asks with the one outcome it holds: the same rule as the table.
        precondition(Characteristic.status(of: microns, outcome: outcomes[1]) == .met,
                     "A row shows the hub's status whether the check ran before or after the confirmation")
        // The hub's not_met is never hidden, confirmed or not, and its detail line is kept.
        let notMet: JSON = .object(["requirement": .string("a-inch"), "confirmed": .bool(false), "status": .string("not_met"),
                                    "detail": .string("feature is 19.5 mm, outside 20 to 20.021 mm")])
        precondition(Characteristic.status(of: inches, outcome: notMet) == .notMet
                     && Characteristic.status(of: unconfirmed, outcome: notMet) == .notMet
                     && Characteristic.rows(inspection: inspection, requirements: [inches], outcomes: [notMet]).first?.status == .notMet,
                     "A not_met outcome reads NOT MET in the row and in the table")
        precondition(Characteristic.verdictDetail(of: inches, outcome: notMet)
                     == "feature is 19.5 mm, outside 20 to 20.021 mm · checked before it was confirmed"
                     && Characteristic.verdictDetail(of: inches, outcome: outcomes[0]) == nil
                     && Characteristic.verdictDetail(of: unconfirmed, outcome: notMet) == "feature is 19.5 mm, outside 20 to 20.021 mm",
                     "The outcome's detail is kept; the note is added only for a confirmed requirement checked earlier")
        // A feature named when the requirement was confirmed is kept on the record, and gets its row.
        let named = RequirementRecord(id: "e-named", json: .object([
            "content": .object(["part": .string("plate"), "source": .object(["text": .string("Bore"), "by": .string("customer")]),
                                "requirement": .object(["kind": .string("dimension"), "measure": .string("diameter"),
                                                        "nominal": length(20, "mm"), "upper": length(0.1, "mm"), "lower": length(-0.1, "mm")])]),
            "confirmed_by": .string("mario"), "feature": .string("f1")
        ]))
        precondition(named.feature == "f1"
                     && Characteristic.rows(inspection: inspection, requirements: [named], outcomes: []).contains { $0.id.hasSuffix("e-named") },
                     "A requirement whose feature was named at confirmation gets its Inspect row")
        precondition(Characteristic.status(of: inches, outcome: outcomes[0]) == .met
                     && Characteristic.status(of: inches, outcome: nil) == .notChecked
                     && Characteristic.status(of: unconfirmed, outcome: nil) == .unconfirmed,
                     "The row rule gives met, not checked and unconfirmed as the table does")
        // The measured figure has its unit, the requirement's own too, and never rounds onto a limit it is past.
        func places(_ value: Double, _ decimals: Int) -> String { value.formatted(.number.precision(.fractionLength(0...decimals))) }
        precondition(fresh.measuredText == "\(places(20, 3)) mm" && fresh.measuredAsStated == nil && inch.measuredText == "\(places(20, 3)) mm"
                     && inch.measuredAsStated == "\(places(20 / 25.4, 6)) in",
                     "A measurement is in mm, and in inches beside a requirement in inches: \(String(describing: inch.measuredAsStated))")
        let bigger = InspectionReport(json: .object(["features": .array([
            .object(["id": .string("f1"), "kind": .string("hole"), "diameter_mm": .number(20.0214), "through": .bool(true)])
        ])]))
        let past = Characteristic.rows(inspection: bigger, requirements: [microns], outcomes: []).first
        precondition(past?.measuredText == "\(places(20.0214, 4)) mm", "20.0214 mm against 20.021 does not read as 20.021: \(String(describing: past))")
        let middle = Characteristic.rows(inspection: bigger, requirements: [unconfirmed], outcomes: []).first
        precondition(middle?.measuredText == "\(places(20.0214, 3)) mm", "Well inside its band it keeps three decimals")
        precondition(Format.measured(0.0004, limits: [], decimals: 3) == places(0.0004, 4), "A small measurement is not shown as zero")

        let odd = requirement("d-odd", nominal: length(20, "furlong"), upper: length(1, "furlong"), lower: length(0, "furlong"),
                              confirmedBy: "mario")
        precondition(Characteristic.rows(inspection: inspection, requirements: [odd], outcomes: []).first?.bandPosition == nil,
                     "A unit the app does not know draws no band")
    }

    /// The dimension form sends what was typed: never rounded, never regrouped, the lower deviation negative.
    static func dimensionRules() {
        for value in [1016.0, 1.5875, 0.0008, 0.00001, 12.5, 20 / 25.4, -0.007, 1.5e20] {
            precondition(Double(Format.exact(value)) == value && !Format.exact(value).contains("e")
                         && !Format.exact(value).contains(","), "\(value) is written so it reads back exactly: \(Format.exact(value))")
        }
        let inches = DimensionDraft(nominal: "20", upper: "0.0015", lower: "0.0015", unit: "in")
        precondition(inches.arguments.map { [$0.nominal, $0.upper, $0.lower] } == ["20 in", "0.0015 in", "-0.0015 in"],
                     "The lower deviation keeps every typed digit: \(String(describing: inches.arguments))")
        let signed = DimensionDraft(nominal: " 20 ", upper: "+0.021", lower: "−0.0015", unit: "mm")
        precondition(signed.arguments.map { [$0.nominal, $0.upper, $0.lower] } == ["20 mm", "0.021 mm", "-0.0015 mm"],
                     "Typed signs are normalised, not doubled")
        let shaft = DimensionDraft(nominal: "20", upper: "-0.007", lower: "0.020", unit: "mm")
        precondition(shaft.arguments.map { [$0.upper, $0.lower] } == ["-0.007 mm", "-0.020 mm"], "An upper deviation below nominal keeps its sign")
        let empty = DimensionDraft(nominal: "20", upper: "", lower: "0.000", unit: "um")
        precondition(empty.arguments.map { [$0.upper, $0.lower] } == ["0 um", "0 um"], "An empty or zero deviation is zero")
        for bad in ["1,234.5", "—", "nan", "inf", "1e5", "0x10", "-20", "12,5"] {
            precondition(DimensionDraft(nominal: bad, unit: "mm").arguments == nil
                         && !DimensionDraft(nominal: bad, unit: "mm").problems.isEmpty, "\(bad) is refused with a reason")
        }
        // Each deviation is printed with its own sign; no "+-", and a positive lower shows "+".
        func shown(_ upper: Double, _ lower: Double, unit: String = "mm") -> RequirementRecord {
            RequirementRecord(id: "s", json: .object(["content": .object([
                "part": .string("p"), "requirement": .object(["kind": .string("dimension"), "measure": .string("diameter"),
                    "nominal": length(20, unit), "upper": length(upper, unit), "lower": length(lower, unit)])])]))
        }
        precondition(shown(0.021, 0).statement == "Diameter 20 mm  +0.021 / −0 mm"
                     && shown(-0.007, -0.02).statement == "Diameter 20 mm  −0.007 / −0.02 mm"
                     && shown(0.03, 0.008).statement == "Diameter 20 mm  +0.03 / +0.008 mm",
                     "A deviation is printed with its own sign: \(shown(-0.007, -0.02).statement)")
        let mixed = RequirementRecord(id: "m", json: .object(["content": .object([
            "part": .string("p"), "requirement": .object(["kind": .string("dimension"), "measure": .string("diameter"),
                "nominal": length(20, "mm"), "upper": length(0.021, "mm"), "lower": length(-0.0005, "in")])])]))
        precondition(mixed.statement == "Diameter 20 mm  +0.021 mm / −0.0005 in",
                     "A lower deviation in another unit keeps its unit in the statement: \(mixed.statement)")
        func tolerance(_ upper: Double, _ lower: Double) -> String {
            let record = shown(upper, lower)
            guard let stated = Tolerance(record.detail["upper"]).flatMap({ up in
                Tolerance(record.detail["lower"]).map { (up, $0) } }) else { return "" }
            return Characteristic(id: "x", balloon: "1", title: "", detail: nil, featureID: nil,
                                  stated: (Tolerance(record.detail["nominal"]) ?? stated.0, stated.0, stated.1),
                                  measured: nil, status: .reference).toleranceText
        }
        precondition(tolerance(-0.007, -0.02) == "−0.007 / −0.02 mm" && tolerance(0.021, 0) == "+0.021 / −0 mm"
                     && tolerance(0.03, 0.008) == "+0.03 / +0.008 mm" && !tolerance(-0.007, -0.02).contains("+-"),
                     "The Inspect table prints the same signs: \(tolerance(-0.007, -0.02))")
        // An explicit "+" on the lower deviation is recorded above the nominal; bare digits stay below it.
        let plus = DimensionDraft(nominal: "20", upper: "+0.035", lower: "+0.022", unit: "mm")
        precondition(plus.arguments.map { [$0.upper, $0.lower] } == ["0.035 mm", "0.022 mm"] && plus.problems.isEmpty
                     && plus.preview == "RECORDS 20 mm  +0.035 mm  +0.022 mm (above the nominal)",
                     "A + on the lower deviation is sent positive and the preview says so: \(String(describing: plus.arguments)) \(plus.preview)")
        let bare = DimensionDraft(nominal: "20", upper: "0.021", lower: "0.008", unit: "mm")
        precondition(bare.arguments?.lower == "-0.008 mm" && bare.preview == "RECORDS 20 mm  +0.021 mm  −0.008 mm",
                     "Bare digits on the lower deviation stay negative: \(bare.preview)")
        precondition(DimensionDraft(nominal: "20", upper: "0.021", lower: "+", unit: "mm").arguments == nil
                     && DimensionDraft(nominal: "20", upper: "0.021", lower: "+x", unit: "mm").arguments == nil
                     && DimensionDraft(nominal: "20", upper: "0.021", lower: "+0", unit: "mm").arguments?.lower == "0 mm",
                     "A lone + is not a number, and +0 is zero")
        let prefilled = DimensionDraft(unit: "in").prefill(mm: 20)
        precondition(DimensionDraft(nominal: prefilled, unit: "in").arguments != nil && Double(prefilled) == 20 / 25.4,
                     "A prefilled size is in the chosen unit and can be sent as it is: \(prefilled)")
        var stale = DimensionDraft(nominal: "20", unit: "mm")
        stale.prefillNominal(mm: nil, edited: false)
        var typed = DimensionDraft(nominal: "18", unit: "mm")
        typed.prefillNominal(mm: nil, edited: true)
        var filled = DimensionDraft(unit: "mm")
        filled.prefillNominal(mm: 12.5, edited: false)
        precondition(stale.nominal == "" && typed.nominal == "18" && filled.nominal == "12.5",
                     "A prefilled nominal is cleared when the new choice has no size, and a typed one is kept")
        precondition(DimensionDraft(unit: "mm").prefill(mm: 1234.5) == "1234.5", "A prefilled size is never grouped")

        func quote(_ id: String, expires: Double) -> QuoteRecord {
            QuoteRecord(id: id, json: .object(["revision": .string("r"), "expires_at_ms": .number(expires)]))
        }
        let quotes = [quote("a", expires: 5_000), quote("b", expires: 2_000), quote("c", expires: 1_000)]
        precondition(QuoteRecord.nextExpiry(quotes, answers: ["a": QuoteAnswer(.valid), "b": QuoteAnswer(.valid), "c": QuoteAnswer(.expired)])
                     == Date(timeIntervalSince1970: 2), "The status is asked again when the next valid quote runs out")
        precondition(QuoteRecord.nextExpiry(quotes, answers: ["a": .unknown]) == nil,
                     "A quote whose status is unknown is not treated as valid")
        let heads = LogHeads(workspace: LogHead(seq: 4, digest: "d4"), shop: LogHead(seq: 2, digest: "s2"))
        let read = QuoteStatusRead(workspace: "w", heads: heads)
        func old(_ standings: [String: QuoteAnswer.Standing], at seconds: Double, workspace: String = "w", heads now: LogHeads? = nil) -> Bool {
            read.isOld(workspace: workspace, heads: now ?? heads, quotes: quotes, answers: standings.mapValues { QuoteAnswer($0) }, now: Date(timeIntervalSince1970: seconds))
        }
        let known: [String: QuoteAnswer.Standing] = ["a": .valid, "b": .void, "c": .expired]
        precondition(!old(known, at: 4), "Nothing moved and none ran out: the statuses stand")
        precondition(old(known, at: 5) && old(["a": .requote, "b": .void, "c": .expired], at: 5), "A valid quote that ran out is asked about again")
        precondition(old(["a": .valid, "b": .void], at: 4) && old(["a": .valid, "b": .void, "c": .unknown], at: 4),
                     "A quote with no status, or an unknown one, is asked about")
        precondition(old(known, at: 4, workspace: "other")
                     && old(known, at: 4, heads: LogHeads(workspace: heads.workspace, shop: LogHead(seq: 3, digest: "s3"))),
                     "A change in the shop, or another workspace, asks again")

        func record(_ check: String, _ passed: Bool, _ findings: [String]) -> JSON {
            .object(["revision": .string("r"), "check": .string(check), "passed": .bool(passed), "findings": .array(findings.map(JSON.string))])
        }
        // A check no longer holds once a requirement was added, confirmed or withdrawn, and it says which.
        func requirement(_ id: String, confirmed: Bool) -> RequirementRecord {
            RequirementRecord(id: id, json: confirmed ? .object(["confirmed_by": .string("mario")]) : .object([:]))
        }
        let checkedReport = JSON.object(["outcomes": .array(["a", "b"].map { .object(["requirement": .string($0), "confirmed": .bool(true)]) })])
        let overtook = { (now: [RequirementRecord]) in
            StaleCheck.requirements(report: checkedReport, requirements: now, questions: [], inspection: nil)
        }
        let a = requirement("a", confirmed: true), b = requirement("b", confirmed: true), c = requirement("c", confirmed: false)
        precondition(overtook([a, b]) == nil && overtook([a]) == "A requirement was withdrawn after this check."
                     && overtook([a, b, c]) == "A requirement was added or confirmed after this check."
                     && overtook([a, c]) == "Requirements were withdrawn, and added or confirmed, after this check.",
                     "What overtook a check is named: \(overtook([a]) ?? "")")
        let superseded = WorkspaceState(json: .object([
            "evidence": .object(["e1": record("dfm.check", false, ["No machine"]), "e2": record("geometry.inspect", true, []),
                                 "e3": record("dfm.check", true, [])]),
            "evidence_order": .array([.string("e1"), .string("e2"), .string("e3")])
        ]))
        let twoRevisions = WorkspaceState(json: .object([
            "parts": .object(["p": .object(["name": .string("P"), "revisions": .array([.string("r1"), .string("r2")])])]),
            "revisions": .object(["r1": .object(["part": .string("p")]), "r2": .object(["part": .string("p")])])
        ]))
        precondition(twoRevisions.revisions["r1"].map(twoRevisions.isLatest) == false
                     && twoRevisions.revisions["r2"].map(twoRevisions.isLatest) == true,
                     "Only a part's newest revision is the latest")
        precondition(superseded.latestEvidence(for: "r").map(\.id) == ["e3", "e2"]
                     && superseded.latestEvidence(for: "r").allSatisfy(\.passed),
                     "Alerts come from the latest run of each check, not from superseded ones")
        precondition(superseded.latestEvidence("dfm.check", for: "r")?.id == "e3" && superseded.latestEvidence("dfm.check", for: "x") == nil,
                     "The latest record of a check is the last one in the log's order")
        var flight = SingleFlight()
        precondition(flight.request() && !flight.request() && !flight.request() && flight.dirty,
                     "A second and third request while one read runs do not start another")
        precondition(flight.finish() && !flight.finish() && flight.request(),
                     "The read runs once more for the requests made meanwhile, then the gate opens")
        let verified = VerifyResult(ok: true, summary: "", eventCount: 50)
        precondition(verified.isCurrent(seq: 50) && verified.status(seq: 50) == "verified"
                     && !verified.isCurrent(seq: 57) && verified.status(seq: 57) == "verified at 50"
                     && !VerifyResult(ok: false, summary: "", eventCount: 0).isCurrent(seq: 0),
                     "Verified is shown only while it covers every event in the log")
        // The sheet view at Studio's default size: 400 pt high, 54 pt inset. A cube's views are 340 by 340 in the render.
        let cube = SheetLayout.rows(height: 400, topHeight: 340, frontHeight: 340, inset: 54)
        precondition(cube.top == 200 && cube.front == 200, "A cube's top and front rows are the same height: \(cube)")
        let cubeScale = min(
            SheetLayout.fitScale(extentWidth: 340, extentHeight: 340, width: 400, height: cube.top, inset: 54),
            SheetLayout.fitScale(extentWidth: 340, extentHeight: 340, width: 400, height: cube.front, inset: 54)
        )
        precondition(abs(cubeScale * 340 - 92) < 0.5, "A cube is drawn about 92 pt square, not 36: \(cubeScale * 340)")
        let plate = SheetLayout.rows(height: 400, topHeight: 204, frontHeight: 34, inset: 54)
        precondition(abs(plate.top + plate.front - 400) < 1e-9 && abs((plate.top - 108) / 204 - (plate.front - 108) / 34) < 1e-9,
                     "The rows share the height so both views get one scale: \(plate)")
    }

    /// The machine and price book editors: an edit round trip changes nothing, and what the hub would refuse is refused here.
    static func shopDraftRules() {
        let machine = MachineProfile(name: "Haas VF-2", travel_mm: [1016, 508, 635], materials: ["6061-T6", "7075-T6"],
                                     tools: [.init(diameter_mm: 1.5875, reach_mm: 12.7), .init(diameter_mm: 12, reach_mm: 36)])
        let revised = ProfileDraft(profile: machine)
        precondition(revised.x == "1016" && revised.tools.first?.diameter == "1.5875",
                     "Editor fields are written in full, without grouping: \(revised.x) \(revised.tools.first?.diameter ?? "")")
        precondition(revised.profile == machine, "Revising a machine without edits declares the same machine: \(String(describing: revised.profile))")
        // A field the form does not show is kept, at every level, when a machine or the book is revised.
        for (what, text, revise) in [
            ("machine", #"{"name":"m","travel_mm":[300,200,150],"materials":["6061-T6"],"tools":[{"diameter_mm":6,"reach_mm":24,"later":"x"}],"min_wall_thickness_mm":2,"max_thin_aspect_ratio":12.5,"setup_id":"vise"}"#,
             { (data: Data) in try JSONEncoder().encode(ProfileDraft(profile: try JSONDecoder().decode(MachineProfile.self, from: data)).profile) }),
            ("price book", #"{"materials":{"6061-T6":{"density_kg_m3":2700,"price_per_kg_cents":1250,"removal_rate_mm3_min":8000,"later":true}},"machine_rate_cents_per_hour":{"m":9500},"setup_cents":4500,"per_hole_minutes":0.5,"stock_allowance_mm_per_side":1.5,"gst_basis_points":1500,"validity_days":14,"lead_time":{"handling_business_days":2,"expedite":{"queue_bypass_basis_points":10000}},"physics_pricing":{"drilling_feed_mm_per_min":120}}"#,
             { (data: Data) in try JSONEncoder().encode(BookDraft(book: try JSONDecoder().decode(PriceBook.self, from: data), profiles: ["m"]).book) })
        ] as [(String, String, (Data) throws -> Data)] {
            let declared = Data(text.utf8)
            let again = try? revise(declared)
            precondition(again.flatMap { try? JSON.parse($0) } == (try? JSON.parse(declared)),
                         "Revising a \(what) keeps every declared field: \(again.map { String(decoding: $0, as: UTF8.self) } ?? "nil")")
        }
        precondition(KeptFields.text(["min_wall_thickness_mm": .number(2), "lead_time": .object([:])]) == ["Lead time", "Min wall thickness mm: 2"],
                     "The kept fields read as words")
        var halfTool = revised
        halfTool.tools.append(.init(diameter: "6", reach: ""))
        precondition(halfTool.profile == nil && halfTool.problems.contains { $0.contains("tool") },
                     "A half-filled tool row is refused with a reason, not dropped: \(halfTool.problems)")
        var fresh = ProfileDraft()
        fresh.name = " Mill 2 "
        fresh.x = "300"; fresh.y = "200"; fresh.z = "0"
        fresh.materials = "6061-T6"
        fresh.tools = [.init(diameter: "6", reach: "24")]
        precondition(fresh.profile == nil && !fresh.problems.isEmpty, "A zero travel is refused as the hub would")
        fresh.z = "150"
        precondition(fresh.profile?.name == "Mill 2", "A new machine keeps its name as typed, trimmed")

        let book = PriceBook(
            materials: ["6061-T6": .init(density_kg_m3: 2700, price_per_kg_cents: 1250, removal_rate_mm3_min: 8000.5)],
            machine_rate_cents_per_hour: ["Haas VF-2": 12_000], setup_cents: 125_050, per_hole_minutes: 0.25,
            stock_allowance_mm_per_side: 1.5875, gst_basis_points: 1250, validity_days: 14
        )
        let draft = BookDraft(book: book, profiles: ["Haas VF-2"])
        precondition(draft.setup == "1250.50" && draft.gstPercent == "12.5" && draft.allowance == "1.5875",
                     "Money, GST and sizes are written the same in every locale: \(draft.setup) \(draft.gstPercent) \(draft.allowance)")
        precondition(draft.book == book, "Revising a price book without edits declares the same book: \(String(describing: draft.book))")
        precondition(Format.cents(fromMoneyText: "$1250.5") == 125_050 && Format.cents(fromMoneyText: "0") == 0
                     && Format.cents(fromMoneyText: "12,50") == nil && Format.cents(fromMoneyText: "1,250.50") == nil
                     && Format.cents(fromMoneyText: "1e3") == nil && Format.cents(fromMoneyText: "1.234") == nil,
                     "Money is read as an exact decimal and a comma is refused, not dropped")
        precondition(OfferDraft.minorUnits("0.40") == 40, "A price under a dollar is read as cents")

        var firstSetup = BookDraft(book: nil, profiles: [])
        firstSetup.materials = [.init(name: "6061-T6", density: "2700", pricePerKg: "12.00", removalRate: "8000")]
        firstSetup.setup = "45.00"; firstSetup.perHole = "0.5"; firstSetup.allowance = "1.5"
        precondition(firstSetup.book == nil && firstSetup.problems.contains { $0.contains("machine") },
                     "With no machine to rate, the book is refused here, not after the sheet closes: \(firstSetup.problems)")
        for (change, reason) in [
            ({ (d: inout BookDraft) in d.gstPercent = "100.01" }, "GST above 100%"),
            ({ (d: inout BookDraft) in d.validity = "0" }, "zero validity"),
            ({ (d: inout BookDraft) in d.allowance = "-1" }, "negative allowance"),
            ({ (d: inout BookDraft) in d.perHole = "-0.5" }, "negative time per hole"),
            ({ (d: inout BookDraft) in d.materials[0].pricePerKg = "12,50" }, "a comma in a price"),
            ({ (d: inout BookDraft) in d.materials[0].density = "0.0000001" }, "a density of zero at six decimals"),
            ({ (d: inout BookDraft) in d.materials.append(.init(name: "", density: "2800")) }, "a material row with no name"),
            ({ (d: inout BookDraft) in d.rates[0].hourly = "" }, "no hourly rate at all")
        ] {
            var edited = draft
            change(&edited)
            precondition(edited.book == nil && !edited.problems.isEmpty, "The editor refuses \(reason), as the hub would")
        }
    }

    /// Every theme's text is readable on its grounds and its chart series can be told apart.
    /// Minimums: text, secondary and tertiary text 4.5:1 on canvas, sidebar, card, raised and well
    /// (WCAG AA for small text); text on accent, primary and inverse 4.5:1; status and accent colours,
    /// used as marks and bold labels, 3:1; series colours 3:1 against the card and at least 20 apart (CIE76).
    static func themeRules() {
        precondition(abs(ColorMath.contrast(0x000000, 0xFFFFFF) - 21) < 1e-9 && abs(ColorMath.contrast(0x5B9BFF, 0xFFFFFF) - 2.77) < 0.01,
                     "Contrast is the WCAG ratio")
        for (name, ink) in ThemeInks.all {
            let grounds = [ink.canvas, ink.sidebar, ink.shownCard, ink.raised, ink.well]
            for (label, color, minimum) in [("text", ink.text, 4.5), ("secondary", ink.secondary, 4.5), ("tertiary", ink.tertiary, 4.5),
                                            ("positive", ink.positive, 3.0), ("warning", ink.warning, 3.0),
                                            ("critical", ink.critical, 3.0), ("accent", ink.accent, 3.0)] {
                for ground in grounds {
                    let ratio = ColorMath.contrast(color, ground)
                    precondition(ratio >= minimum, "\(name): \(label) on \(String(ground, radix: 16)) is \(ratio), below \(minimum)")
                }
            }
            for (label, fore, back) in [("on accent", ink.onAccent, ink.accent), ("on primary", ink.onPrimary, ink.primary),
                                        ("on inverse", ink.onInverse, ink.inverse)] {
                let ratio = ColorMath.contrast(fore, back)
                precondition(ratio >= 4.5, "\(name): \(label) is \(ratio), below 4.5")
            }
            precondition(ink.series.count == LedgerEvent.Category.allCases.count, "\(name): one series colour per Activity category")
            for (index, color) in ink.series.enumerated() {
                precondition(ColorMath.contrast(color, ink.shownCard) >= 3, "\(name): series \(index) is too faint on the card")
                for other in ink.series[(index + 1)...] {
                    let difference = ColorMath.deltaE(color, other)
                    precondition(difference >= 20, "\(name): series \(String(color, radix: 16)) and \(String(other, radix: 16)) differ by \(difference)")
                }
            }
        }
    }

    /// What the hub's JSON text becomes: a true is a bool and a 1 stays a number, and so on.
    static func jsonRules() throws {
        let cases: [(String, JSON)] = [
            ("true", .bool(true)), ("false", .bool(false)), ("1", .number(1)), ("0", .number(0)),
            ("[true,1,false,0]", .array([.bool(true), .number(1), .bool(false), .number(0)])),
            ("null", .null), ("42", .number(42)), ("-7", .number(-7)), ("0.5", .number(0.5)), ("2.25e2", .number(225)),
            ("9007199254740993", .number(9_007_199_254_740_992)),
            ("18446744073709551615", .number(1.8446744073709552e19)),
            ("{}", .object([:])), ("[]", .array([])), ("\"\"", .string("")),
            ("\"123\"", .string("123")), ("\"true\"", .string("true")), ("\"null\"", .string("null")),
            ("\"a\\u00e9\\n\"", .string("a\u{e9}\n")),
            (#"{"a":{"b":[1,{"c":null},"x",[]],"d":false},"e":1.5,"f":"2"}"#,
             .object(["a": .object(["b": .array([.number(1), .object(["c": .null]), .string("x"), .array([])]),
                                    "d": .bool(false)]),
                      "e": .number(1.5), "f": .string("2")])),
        ]
        for (text, expected) in cases {
            let read = try JSON.parse(Data(text.utf8))
            precondition(read == expected, "JSON text \(text) must read as \(expected)")
        }
        for text in ["", "{", "[1,", "nope", "{\"a\":}", "1 2"] {
            precondition((try? JSON.parse(Data(text.utf8))) == nil, "JSON text \"\(text)\" is not JSON and must be refused")
        }
    }

    /// The Products screens' cache: answers expire, a failed run never replaces a
    /// good answer, and an answer loaded across a log change is dropped.
    static func hubCacheRules() throws {
        let start = Date(timeIntervalSince1970: 1_000)
        let good = JSON.object(["ok": .bool(true), "metadata": .object(["n": .number(1)])])
        var cache = HubCache()
        precondition(cache.needsLoad("k", now: start) && cache.shown("k") == nil, "Nothing is known before the first answer")
        var ticket = cache.startLoad("k")
        precondition(!cache.needsLoad("k", now: start), "A key that is loading is not asked again")
        precondition(cache.finish("k", .answer(good), generation: ticket, now: start) && cache.shown("k") == good)
        precondition(!cache.needsLoad("k", now: start.addingTimeInterval(119)) && cache.needsLoad("k", now: start.addingTimeInterval(121)),
                     "A good answer is asked again after 120 seconds")

        ticket = cache.startLoad("k")
        cache.invalidate()
        precondition(cache.shown("k") == good, "The last answer stays on screen while a fresh one loads")
        precondition(!cache.finish("k", .answer(.object(["ok": .bool(true)])), generation: ticket, now: start),
                     "An answer loaded across a log change is dropped")
        precondition(cache.shown("k") == good && cache.needsLoad("k", now: start), "The dropped answer is asked again")

        ticket = cache.startLoad("k")
        precondition(cache.finish("k", .failure("lsh did not run"), generation: ticket, now: start))
        precondition(cache.shown("k")?["metadata"] == good["metadata"] && cache.shown("k")?["refresh_error"]?.string == "lsh did not run",
                     "A failed run keeps the good answer and says it could not refresh")
        precondition(!cache.needsLoad("k", now: start.addingTimeInterval(4)) && cache.needsLoad("k", now: start.addingTimeInterval(6)),
                     "A failed run is tried again after 5 seconds")
        cache.invalidate()
        precondition(cache.shown("k")?["metadata"] == good["metadata"], "A failure is never merged over the stale answer")

        let first = cache.startLoad("other")
        precondition(cache.finish("other", .failure("no report"), generation: first, now: start))
        precondition(cache.shown("other")?["failed"]?.bool == true && cache.shown("other")?["ok"]?.bool == false,
                     "A failure with nothing to keep is shown as a failure, not a refusal")
        let refused = JSON.object(["ok": .bool(false), "summary": .string("Refused: no policy")])
        let again = cache.startLoad("other")
        precondition(cache.finish("other", .answer(refused), generation: again, now: start) && cache.shown("other") == refused)
        precondition(cache.needsLoad("other", now: start.addingTimeInterval(6)), "A refusal is asked again after 5 seconds")

        cache.reset()
        precondition(cache.shown("k") == nil, "A workspace switch forgets every answer")
    }

    static func workspaceFlow(app: URL, root: URL, step: URL) throws {
        let data = root.appendingPathComponent("Workspace data")
        let workspace = HarnessClient(
            executable: app.appendingPathComponent("Contents/MacOS/lsh"),
            root: data, tenant: "workspace", actor: "tester", shop: "shop"
        )
        let shop = workspace.with(tenant: "shop", actor: "staff")

        let profile = MachineProfile(
            name: "example-mill", travel_mm: [300, 200, 150], materials: ["6061-T6"],
            tools: [.init(diameter_mm: 20, reach_mm: 15)]
        )
        let book = PriceBook(
            materials: ["6061-T6": .init(density_kg_m3: 2700, price_per_kg_cents: 1000, removal_rate_mm3_min: 5000)],
            machine_rate_cents_per_hour: ["example-mill": 6000], setup_cents: 250, per_hole_minutes: 0.25,
            stock_allowance_mm_per_side: 1, gst_basis_points: 1500, validity_days: 2
        )
        let profileFile = root.appendingPathComponent("profile.json")
        let bookFile = root.appendingPathComponent("book.json")
        // What the editors produce from these, untouched, is what is declared.
        guard let editedProfile = ProfileDraft(profile: profile).profile, let editedBook = BookDraft(book: book, profiles: []).book else {
            preconditionFailure("The editors should accept a valid machine and price book as they are")
        }
        try JSONEncoder().encode(editedProfile).write(to: profileFile)
        try JSONEncoder().encode(editedBook).write(to: bookFile)
        let declared = try shop.declareMachineProfile(profileFile)
        precondition(declared.ok, "The shop profile should be declared")
        let priced = try shop.declarePriceBook(bookFile)
        precondition(priced.ok, "The price book should be declared")
        let shopState = WorkspaceState(json: try shop.state())
        precondition(shopState.machineProfiles["example-mill"] != nil && shopState.priceBook != nil,
                     "Shop state should list the declarations")

        try workspace.createPart("plate", name: "Sample plate")
        let file = try workspace.addArtifact(step, mediaType: "model/step")
        let revision = try workspace.createRevision(
            part: "plate", artifacts: ["geometry": file], material: "6061-T6", quantity: 4
        )
        let inspected = try workspace.inspect(revision)
        precondition(inspected.checkPassed, "The sample should inspect cleanly")
        // The inspection that counts, as the hub picks it: a later one of another file does not hide the part's own,
        // and measuring by one method again does not undo a cross-check that failed.
        let counted = { (order: [String]) -> String? in
            let record = { (inputs: [String], passed: Bool) -> JSON in
                .object(["revision": .string("r"), "check": .string("geometry.inspect"), "passed": .bool(passed),
                         "inputs": .array(inputs.map(JSON.string))])
            }
            return WorkspaceState(json: .object([
                "revisions": .object(["r": .object(["part": .string("p"), "artifacts": .object(["geometry": .string("g")])])]),
                "evidence": .object(["own": record(["g"], true), "fixture": record(["f"], true),
                                     "clash": record(["g", "f"], false), "agreed": record(["g", "f"], true),
                                     "turned": record(["f", "g"], true)]),
                "evidence_order": .array(order.map(JSON.string))
            ])).latestEvidence("geometry.inspect", for: "r")?.id
        }
        precondition(counted(["own", "fixture"]) == "own" && counted(["fixture"]) == "fixture"
                     && counted(["clash", "own"]) == "clash" && counted(["clash", "agreed", "own"]) == "own"
                     && counted(["own", "turned"]) == "own" && counted(["clash", "own", "turned"]) == "own",
                     "The inspection that counts is the hub's")
        let render = try workspace.render(revision)
        precondition(render.count == 64, "A render should be stored by digest")
        // The app's parser puts each of render.rs's four quadrants in its own view.
        let svg = try Data(contentsOf: HarnessClient.artifactURL(root: data, tenant: "workspace", digest: render))
        let drawing = Drawing(svg: svg)
        precondition(Drawing.View.allCases.allSatisfy { !drawing.lines($0).polylines.isEmpty }, "Every view of the plate has lines")
        let top = drawing.lines(.top).bounds, front = drawing.lines(.front).bounds, side = drawing.lines(.right).bounds
        precondition(abs(top.width / top.height - 100.0 / 60) < 0.02 && abs(front.width / front.height - 100.0 / 10) < 0.2
                     && abs(side.width / side.height - 60.0 / 10) < 0.2,
                     "Top, front and right are the 100 x 60 x 10 plate seen along Z, Y and X: \(top) \(front) \(side)")

        let unchecked = try workspace.checkRequirements(revision)
        precondition(!unchecked.checkPassed, "A part with no requirements cannot pass its check")
        let verdict = { () throws -> RequirementsVerdict? in
            let now = WorkspaceState(json: try workspace.state())
            guard let check = now.latestEvidence("requirements.check", for: revision), let report = check.report else { return nil }
            let bytes = try Data(contentsOf: HarnessClient.artifactURL(root: data, tenant: "workspace", digest: report))
            return RequirementsVerdict(passed: check.passed, report: try JSON.parse(bytes))
        }
        let noRequirements = try verdict()
        precondition(noRequirements == .notChecked(0), "No requirement at all stops no quote, and the app says so")
        let quoteRefusal = try refusal("A quote needs a passing DFM check") {
            try workspace.requestQuote(revision, quantity: 4)
        }
        precondition(quoteRefusal.contains("DFM"), "The quote refusal should say why: \(quoteRefusal)")

        var state = WorkspaceState(json: try workspace.state())
        guard let inspection = state.latestEvidence("geometry.inspect", for: revision),
              let hole = inspection.features.first else {
            preconditionFailure("The inspection should be recorded with its features")
        }
        guard let typed = DimensionDraft(nominal: "20", upper: "0.05", lower: "0", unit: "mm").arguments else {
            preconditionFailure("The form's draft should give the three lengths")
        }
        let requirement = try workspace.addDimension(
            part: "plate", nominal: typed.nominal, upper: typed.upper, lower: typed.lower,
            measure: "diameter", feature: hole, said: "-Bore 20 mm"
        )
        state = WorkspaceState(json: try workspace.state())
        precondition(state.requirements(for: "plate").contains { $0.id == requirement && !$0.isConfirmed },
                     "A stated dimension stays unconfirmed until a person confirms it")
        _ = try workspace.checkRequirements(revision)
        let unconfirmed = try verdict()
        precondition(unconfirmed == .notMet, "An unconfirmed requirement stops a quote")
        _ = try workspace.confirmRequirement(requirement, feature: hole)
        let checked = try workspace.checkRequirements(revision)
        precondition(checked.checkPassed, "The bore is within tolerance")
        let met = try verdict()
        precondition(met == .met, "A passing check is met")

        let dfm = try workspace.checkDFM(revision)
        precondition(dfm.checkPassed && DFMReport(json: dfm.metadata).capableProfiles == ["example-mill"],
                     "The example mill should be able to make the plate")
        let quote = try workspace.requestQuote(revision, quantity: 4)
        guard let id = quote.metadata["quote"]?.string,
              let price = PriceBreakdown(quote.metadata["record"]?["price"]),
              let total = price.total else {
            preconditionFailure("A quote should carry its price breakdown")
        }
        precondition(total.exGST + total.gst == total.inclGST && price.quantity == 4 && total.gst > 0,
                     "Totals show ex GST, GST and incl GST")
        let cents = { (fields: [String: JSON]) in Amount(.object(fields)) }
        precondition(cents(["ex_gst_cents": .number(1000), "gst_cents": .number(150), "incl_gst_cents": .number(1150)])?.gst == 150
                     && cents(["ex_gst_cents": .number(1000), "incl_gst_cents": .number(1150)]) == nil
                     && cents(["ex_gst_cents": .number(1000), "gst_cents": .number(150)]) == nil
                     && cents(["ex_gst_cents": .number(1000), "gst_cents": .number(150), "incl_gst_cents": .string("x")]) == nil,
                     "An amount missing a figure is not shown as one with GST of zero")
        let fetched = try workspace.getQuote(id)
        precondition(fetched.metadata["status"]?.string == "valid",
                     "A fresh quote should be valid")

        state = WorkspaceState(json: try workspace.state())
        precondition(state.quotes.contains { $0.id == id }, "The quote should be in the workspace state")
        let breakdown = state.quotes.first { $0.id == id && $0.revision == revision }?.price
        precondition(breakdown?.quantity == 4 && breakdown?.setup != nil && breakdown?.material != nil
                     && breakdown?.machining != nil && breakdown?.perPart != nil && breakdown?.total != nil,
                     "The shared quote card must have the recorded quantity and full price breakdown")
        let events = LedgerEvent.read(from: data.appendingPathComponent("workspace/events.jsonl"))
        precondition(events.count == state.seq && events.last?.type == "quote_recorded",
                     "The event log should match the state")

        // A real hub reply: the state dump reads as the same value after it is written out and read again.
        let raw = try Lsh.run(app.appendingPathComponent("Contents/MacOS/lsh"),
                              Lsh.arguments(identity: [.value("root", data.path), .value("tenant", "workspace"),
                                                       .value("actor", "tester")], ["state"]), in: data)
        let dump = try JSON.parse(raw.stdout)
        precondition(dump["seq"]?.int == state.seq && dump.object?.isEmpty == false && dump["seq"]?.bool == nil,
                     "A state dump keeps its sequence number as a number")
        let again = try JSON.parse(Data(dump.prettyText.utf8))
        precondition(again == dump, "A real hub reply reads the same after a round trip")
        let verified = try workspace.verify()
        precondition(verified.ok, "The workspace log and files should verify")

        // Products: a parts list becomes a product, the hub costs it, and a unit is built.
        let list = root.appendingPathComponent("parts.csv")
        try Data("Name,Qty\nM5 screw,4\nZip ties,about 60\n".utf8).write(to: list)
        // Text that starts with "-" is text, not an option.
        let dashed = try workspace.createProduct("supply", name: "-48V supply")
        precondition(dashed.ok, "A product name that starts with a dash should be recorded as typed")
        let dashedState = WorkspaceState(json: try workspace.state())
        precondition(dashedState.products.product("supply")?.name == "-48V supply",
                     "The dashed name should be stored unchanged")
        do {
            _ = try workspace.command(["product", "create"], positionals: ["only-one"])
            preconditionFailure("A command missing an argument should fail")
        } catch HarnessError.message(let text) {
            precondition(text.contains("required arguments"), "The harness's own message should be shown: \(text)")
        }
        precondition(Lsh.arguments(identity: [.value("actor", "-a")], ["offer", "reject"], options: [.value("reason", "- wrong pitch"), .flag("x")],
                                   positionals: ["-o"])
                     == ["--actor=-a", "offer", "reject", "--reason=- wrong pitch", "--x", "--", "-o"],
                     "Option values go as --name=value and positionals after --")
        _ = try workspace.createProduct("stand", name: "Stand")
        let imported = try workspace.importPartsList(product: "stand", file: list)
        guard let productRevision = imported.metadata["product_revision"]?.string else {
            preconditionFailure("An import should record a product revision")
        }
        precondition(imported.metadata["refused"]?.array?.count == 1, "A quantity given as text is refused, not guessed")
        state = WorkspaceState(json: try workspace.state())
        precondition(state.products.product("stand")?.revisions == [productRevision]
                     && state.products.catalogue["m5-screw"] != nil
                     && state.products.revisions[productRevision]?.lines.first?.quantity == "4",
                     "The product, its line and the catalogue item should be in the workspace state")
        let bom = try workspace.productBOM(productRevision, flat: true)
        precondition(bom.metadata["lines"]?.array?.count == 1 && bom.metadata["flat"]?.array?.count == 1,
                     "The hub should return the bill of materials")
        let costRefusal = try refusal("A cost needs a declared sourcing policy") {
            try workspace.productCost(productRevision, quantity: 1)
        }
        precondition(costRefusal.contains("sourcing policy"), "The cost refusal should say why: \(costRefusal)")
        let policyFile = root.appendingPathComponent("policy.json")
        let policy = JSON.object([
            "offer_validity_days": .number(30), "gst_basis_points": .number(1500),
            "approvers": .array([.string(workspace.actor)])
        ])
        try JSONEncoder().encode(policy).write(to: policyFile)
        _ = try workspace.declareSourcingPolicy(policyFile)
        let cost = try workspace.productCost(productRevision, quantity: 10)
        precondition(cost.metadata["complete"]?.bool == false
                     && cost.metadata["builds"]?.array?.first?["unpriced_lines"]?.int == 1,
                     "A line with no offer makes the cost incomplete")
        let listed = try workspace.offers(for: ItemRef(kind: "catalogue", reference: "m5-screw"))
        precondition(listed.metadata["offers"]?.array?.isEmpty == true, "No offer is recorded yet")

        // The offer file the app writes is the one the hub records; a reason starting with "-" is kept.
        let capture = root.appendingPathComponent("listing.html")
        try Data("<html>M5 screw, pack of 50, $11.50</html>".utf8).write(to: capture)
        func record(_ draft: OfferDraft, as client: HarnessClient) throws -> String {
            precondition(draft.isReady, "The draft should be ready: \(draft.problems)")
            guard let file = draft.capture, let type = draft.captureMediaType else {
                preconditionFailure("The draft should name a capture of a known type")
            }
            let specFile = root.appendingPathComponent("offer-\(UUID().uuidString).json")
            try JSONEncoder().encode(draft.spec).write(to: specFile)
            guard let id = try client.recordOffer(spec: specFile, capture: file, mediaType: type).metadata["offer"]?.string else {
                preconditionFailure("An offer should be recorded with its identifier")
            }
            return id
        }
        let screw = ItemRef(kind: "catalogue", reference: "m5-screw")
        let first = try record(OfferDraft(item: screw, supplier: "fastener-co", url: "https://example.com/m5", price: "11.50",
                                          gstIncluded: true, packSize: "50", leadDays: "3", capture: capture), as: workspace)
        // A Safari page save is recorded under the system's type for it, which the CLI cannot tell from the name.
        let archive = root.appendingPathComponent("listing.webarchive")
        try Data("<html>M5 screw, pack of 50, $11.50</html>".utf8).write(to: archive)
        _ = try record(OfferDraft(item: screw, supplier: "page-co", url: "https://example.com/p", price: "12.00", gstIncluded: true,
                                  packSize: "50", capture: archive), as: workspace)
        _ = try workspace.rejectOffer(first, reason: "- wrong pitch")
        let agent = workspace.with(tenant: workspace.tenant, actor: "agent-1")
        let second = try record(OfferDraft(item: screw, supplier: "bolt-co", url: "https://example.com/b", price: "0.40", gstIncluded: true,
                                           packSize: "1", capture: capture), as: agent)
        _ = try workspace.approveOffer(second)
        let offers = try workspace.offers(for: screw).metadata["offers"]?.array ?? []
        let rejected = offers.first { $0["offer"]?.string == first }
        precondition(rejected?["rejected"]?["reason"]?.string == "- wrong pitch"
                     && rejected?["content"]?["spec"]?["price"]?["minor_units"]?.int == 1150
                     && rejected?["content"]?["spec"]?["lead_time_days"]?.int == 3,
                     "The hub holds the offer as typed and the reason as written")
        precondition(offers.first { $0["offer"]?.string == second }?["standing"]?.string == "approved_alternate",
                     "An approver approves an offer another actor recorded")

        // A policy change from the form keeps the declared exchange rates.
        let withRates = SourcingPolicyForm.json(keeping: policy, validityDays: 30, gstBasisPoints: 1500, approvers: [workspace.actor])
        var fields = withRates.object ?? [:]
        fields["fx"] = .object(["USD": .object(["nzd_per_unit": .string("1.7"), "source": .string("bank"), "as_of": .string("2026-12-01")])])
        try JSONEncoder().encode(JSON.object(fields)).write(to: policyFile)
        _ = try workspace.declareSourcingPolicy(policyFile)
        let declaredPolicy = WorkspaceState(json: try workspace.state()).products.policy
        let changed = SourcingPolicyForm.json(keeping: declaredPolicy, validityDays: 14, gstBasisPoints: 1250, approvers: [workspace.actor])
        try JSONEncoder().encode(changed).write(to: policyFile)
        _ = try workspace.declareSourcingPolicy(policyFile)
        let after = WorkspaceState(json: try workspace.state()).products.policy
        precondition(after?["fx"]?["USD"] != nil && after?["gst_basis_points"]?.int == 1250,
                     "The hub accepts the changed policy with its exchange rates kept")

        _ = try workspace.startBuild("stand-b1", revision: productRevision, quantity: 2)
        state = WorkspaceState(json: try workspace.state())
        guard let build = state.products.builds.first, let buildLine = build.lines.first else {
            preconditionFailure("The build and its frozen lines should be in the workspace state")
        }
        precondition(buildLine.need == "8" && buildLine.status == "to_get", "Two units need eight screws")
        let receiptRefusal = try refusal("A line is in hand only with a source") {
            try workspace.setBuildStatus("stand-b1", item: buildLine.item, unit: buildLine.unit, route: buildLine.route,
                                         status: "received", source: nil)
        }
        precondition(receiptRefusal.contains("where its items came from"), "The receipt refusal should say why: \(receiptRefusal)")
        _ = try workspace.setBuildStatus("stand-b1", item: buildLine.item, unit: buildLine.unit, route: buildLine.route,
                                         status: "received", source: .offer(second, orderReference: "-PO 7"))
        let sourced = WorkspaceState(json: try workspace.state()).products.builds.first?.lines.first
        precondition(sourced?.inHand == true, "A line received from an approved offer is in hand")
        // The other two sources are run too: stock with a note that starts with "-", and a run the hub does not know.
        _ = try workspace.startBuild("stand-b2", revision: productRevision, quantity: 1)
        guard let other = WorkspaceState(json: try workspace.state()).products.builds.first(where: { $0.id == "stand-b2" })?.lines.first else {
            preconditionFailure("The second build should hold its frozen lines")
        }
        // The hub read --run= and refused the run, rather than the call being malformed.
        let runRefusal = try refusal("A run the hub does not hold is not a source") {
            try workspace.setBuildStatus("stand-b2", item: other.item, unit: other.unit, route: other.route,
                                         status: "received", source: .run("no-such-run"))
        }
        precondition(runRefusal.contains("no-such-run"), "The refusal names the run it could not find: \(runRefusal)")
        _ = try workspace.setBuildStatus("stand-b2", item: other.item, unit: other.unit, route: other.route,
                                         status: "received", source: .stock("-from the shelf"))
        let fromStock = WorkspaceState(json: try workspace.state()).products.builds.first(where: { $0.id == "stand-b2" })?.lines.first
        precondition(fromStock?.inHand == true,
                     "A line received from stock is in hand, with its note as written")
        _ = try workspace.finishBuild("stand-b1")
        let built = try workspace.asBuilt("stand-b1")
        precondition(built.metadata["all_lines_in_hand"]?.bool == true && built.metadata["differences"]?.array?.isEmpty == true,
                     "The as-built view should show every line in hand")
        let matrix = try workspace.requirementMatrix(productRevision)
        precondition(matrix.metadata["all_verified"]?.bool == false, "A product with no requirement is not verified")
        state = WorkspaceState(json: try workspace.state())
        precondition(state.products.builds.first(where: { $0.id == "stand-b1" })?.finished == true, "The finished build should be in the workspace state")
        let productEvents = LedgerEvent.read(from: data.appendingPathComponent("workspace/events.jsonl"))
        precondition(productEvents.count == state.seq && productEvents.contains { $0.title == "Created product Stand" },
                     "Product events should read as sentences in the log")

        try toolingFlow(shop: shop, root: root)
    }

    /// What the Tools forms accept before anything is sent to the hub.
    static func toolFormRules() {
        var measure = ToolMeasureDraft()
        precondition(measure.options == nil && measure.problems.count == 3, "An empty measurement is not sent: \(measure.problems)")
        measure.gauge = " 70.01 "
        measure.instrument = "PS-1"
        precondition(measure.options == nil && measure.problems == ["Say how it was measured."],
                     "No method is preselected, so none is assumed")
        measure.method = "presetter"
        measure.diameter = "6,0"
        precondition(measure.options == nil, "A diameter that is not a plain decimal is refused before sending")
        measure.diameter = ""
        measure.note = "-reset after crash"
        precondition(measure.options == [.value("gauge-length", "70.01"), .value("method", "presetter"),
                                         .value("instrument", "PS-1"), .value("note", "-reset after crash")],
                     "A measurement goes as typed, trimmed, with no machine or diameter when none is given")
        var use = ToolAmountDraft()
        precondition(use.options(text: "note") == nil, "Use needs minutes, a count or both")
        use.count = "1.5"
        precondition(use.options(text: "note") == nil, "A count is a whole number")
        use.count = "3"
        precondition(use.options(text: "note") == [.value("count", "3")], "A count alone is enough")
        var life = ToolAmountDraft(minutes: "60", textRequired: true)
        precondition(life.options(text: "reason") == nil && life.problems == ["Give the reason."], "A life limit needs its reason")
        life.text = "maker guidance"
        precondition(life.options(text: "reason") == [.value("minutes", "60"), .value("reason", "maker guidance")],
                     "A life limit goes with its reason")
        precondition(JobToolPick(assembly: "t1", station: 2).option == .value("tool", "t1@2")
                     && JobToolPick(assembly: "t1").option == .value("tool", "t1"), "A job tool names its expected station only when given")
        var assembly = AssemblyDraft(id: "T1", cutter: "em6", serial: "em6-001", holder: "er", stickOut: "30",
                                     gaugeTolerance: "0.05", diameterTolerance: "0.02")
        precondition(assembly.spec == nil, "An identifier the hub would refuse is refused before sending")
        assembly.id = "t1"
        precondition(assembly.spec?["stick_out_mm"]?.double == 30 && assembly.spec?["mass_g"] == nil,
                     "An assembly with no mass sends none")
        let row = ToolRow(json: .object(["assembly": .string("t9"), "dismantled": .bool(true), "station": .number(2), "machine": .string("m")]))
        precondition(row.placeText == "Dismantled" && ToolRow(json: .object(["assembly": .string("t8")])).placeText == "Not loaded",
                     "Where a tool is reads from the hub's fields")
        measure.evidence = "ab12"
        precondition(measure.options == [.value("gauge-length", "70.01"), .value("method", "presetter"), .value("instrument", "PS-1"),
                                         .value("evidence", "ab12"), .value("note", "-reset after crash")],
                     "Evidence goes as the stored file's digest")
        precondition(ToolMeasureDraft.evidenceMediaType(URL(fileURLWithPath: "/x/print.pdf")) == "application/pdf"
                     && ToolMeasureDraft.evidenceMediaType(URL(fileURLWithPath: "/x/print")) == "application/octet-stream",
                     "An evidence file is stored under the type its name gives, or as plain bytes")
        toolDefinitionRules()
    }

    /// The define-cutter, define-holder, declare-capacity and cutting data forms: the exact
    /// specification each sends, and the exact problems that keep it from sending.
    /// The form facts in the shape `lsh tooling overview` gives them. `toolingFlow` checks that the
    /// real hub gives these same facts, so the rules below are tested against the hub's own.
    static let hubFormFacts: JSON = .object([
        "cutter_kinds": .array([
            ("flat", false, false, false), ("ball", false, false, false), ("bull_nose", true, false, false),
            ("drill", false, true, false), ("spot_drill", false, true, false), ("chamfer", false, true, true),
            ("engraving", false, true, true)
        ].map { kind, corner, point, tip in
            .object(["kind": .string(kind), "corner_radius": .bool(corner), "point_angle": .bool(point), "tip_diameter": .bool(tip),
                     "centre_cutting": .bool(!kind.hasSuffix("drill"))])
        }),
        "holder_body_points": .object(["fewest": .number(2), "most": .number(64)])
    ])

    static func toolDefinitionRules() {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        func text(_ json: JSON?) -> String { json.flatMap { try? encoder.encode($0) }.map { String(decoding: $0, as: UTF8.self) } ?? "nil" }

        precondition(ToolFormFacts(json: nil) == nil && ToolFormFacts(json: .object([:])) == nil
                     && ToolFormFacts(json: .object(["cutter_kinds": .array([]), "holder_body_points": .object(["fewest": .number(2), "most": .number(64)])])) == nil,
                     "No facts, or none the app reads, are no facts")
        guard let facts = ToolFormFacts(json: hubFormFacts) else { preconditionFailure("The hub's form facts read") }
        precondition(facts.cutterKinds.count == 7 && facts.fewestBodyRows == 2 && facts.mostBodyRows == 64, "Every kind and the row limits are read")
        let blind = CutterDraft(id: "em6", kind: "flat", diameter: "6", shank: "6", flutes: "3", cuttingLength: "15", overallLength: "50",
                                substrate: "carbide")
        precondition(blind.spec == nil && blind.problems == [noFormFacts] && !blind.takesCornerRadius && !blind.takesPointAngle,
                     "Without the hub's facts the form sends nothing and shows no tip field: \(blind.problems)")

        var cutter = CutterDraft(facts: facts)
        precondition(cutter.spec == nil && cutter.problems == [
            "Name the cutter with 1 to 64 characters from a to z, 0 to 9, - and _.", "Choose the kind of cutter.",
            "Type the cutting diameter in millimetres, digits only.", "Type the shank diameter in millimetres, digits only.",
            "Type the number of flutes as a whole number.", "Type the cutting length in millimetres, digits only.",
            "Type the overall length in millimetres, digits only.", "Name the cutter's material, such as carbide or HSS."
        ], "An empty cutter form names every required field and no kind is chosen: \(cutter.problems)")
        cutter = CutterDraft(facts: facts, id: "em6", kind: "flat", diameter: "6", shank: "6", flutes: "3", cuttingLength: "15", overallLength: " 50 ",
                             pointAngle: "118", substrate: " carbide ", coating: "  ")
        precondition(text(cutter.spec) == #"{"cutting_length_mm":15,"diameter_mm":6,"flutes":3,"kind":"flat","overall_length_mm":50,"shank_diameter_mm":6,"substrate":"carbide"}"#,
                     "A flat cutter sends its fields trimmed, leaves out blank optionals and the point angle it does not take: \(text(cutter.spec))")
        cutter.centreCutting = "true"
        precondition(cutter.spec?["centre_cutting"] == .bool(true), "A flat cutter can be said to cut at its centre")
        cutter.centreCutting = "false"
        precondition(cutter.spec?["centre_cutting"] == .bool(false), "Or not to")
        cutter.kind = "drill"
        precondition(cutter.takesCentreCutting == false && cutter.spec?["centre_cutting"] == nil, "A drill cuts at its centre by what it is")
        let flat = { (said: JSON?) in JSON.object(["kind": .string("flat"), "centre_cutting": said ?? .null]) }
        precondition(facts.centreCutting(flat(.bool(true))) == "Yes" && facts.centreCutting(flat(.bool(false))) == "No"
                     && facts.centreCutting(flat(nil)) == "Not said" && facts.centreCutting(.object(["kind": .string("drill")])) == nil,
                     "A cutter's page says whether it may be sent straight down into metal, as it was defined")
        precondition(cutter.spec?["point_angle_deg"] == .number(118) && cutter.spec?["kind"] == .string("drill"),
                     "A drill sends the point angle typed earlier")
        cutter.kind = "chamfer"
        cutter.tipDiameter = "0.2"
        cutter.cornerRadius = "1"
        precondition(cutter.spec?["tip_diameter_mm"] == .number(0.2) && cutter.spec?["corner_radius_mm"] == nil,
                     "A chamfer sends a tip diameter and no corner radius")
        cutter.kind = "bull_nose"
        cutter.cornerRadius = ""
        precondition(cutter.spec != nil && cutter.spec?["corner_radius_mm"] == nil && cutter.spec?["point_angle_deg"] == nil,
                     "Whether a bull-nose needs its corner radius is the hub's rule, not the form's")
        cutter.flutes = "2.5"
        cutter.reach = "20"
        cutter.mass = "12g"
        precondition(cutter.spec == nil && cutter.problems == ["Type the number of flutes as a whole number.",
                                                               "Type the mass in grams, digits only, or leave it empty."],
                     "Only syntax is checked: reach without a neck goes to the hub: \(cutter.problems)")

        let blindHolder = HolderDraft(id: "er20", kind: "collet_chuck", interface: "ISO20", clampMin: "1", clampMax: "13", projection: "40",
                                      body: [HolderBodyRow(z: "0", radius: "10"), HolderBodyRow(z: "40", radius: "16")])
        precondition(blindHolder.spec == nil && blindHolder.problems == [noFormFacts] && !blindHolder.canAddRow && !blindHolder.canRemoveRow,
                     "Without the hub's facts the holder form sends nothing and changes no rows: \(blindHolder.problems)")
        var holder = HolderDraft(facts: facts)
        precondition(holder.body.count == 2 && holder.spec == nil && holder.problems == [
            "Name the holder with 1 to 64 characters from a to z, 0 to 9, - and _.", "Choose the kind of holder.",
            "Name the spindle interface, such as BT30.", "Type the smallest shank it clamps in millimetres, digits only.",
            "Type the largest shank it clamps in millimetres, digits only.", "Type the projection to the gauge line in millimetres, digits only.",
            "Body row 1: type z and radius in millimetres, digits only.", "Body row 2: type z and radius in millimetres, digits only."
        ], "An empty holder form starts with two empty body rows: \(holder.problems)")
        precondition(!holder.canRemoveRow && holder.canAddRow, "A holder body keeps at least two rows")
        holder = HolderDraft(facts: facts, id: "er20", kind: "collet_chuck", interface: "ISO20", clampMin: "1", clampMax: "13", projection: "40",
                             body: [HolderBodyRow(z: "40", radius: "16"), HolderBodyRow(z: "0", radius: "10")])
        precondition(text(holder.spec) == #"{"body":[{"radius_mm":16,"z_mm":40},{"radius_mm":10,"z_mm":0}],"clamp_max_mm":13,"clamp_min_mm":1,"interface":"ISO20","kind":"collet_chuck","projection_mm":40}"#,
                     "Body rows go in the order typed, never sorted: \(text(holder.spec))")
        holder.body.swapAt(0, 1)
        holder.minGrip = "12"
        precondition(holder.spec?["body"] == .array([.object(["z_mm": .number(0), "radius_mm": .number(10)]),
                                                     .object(["z_mm": .number(40), "radius_mm": .number(16)])])
                     && holder.spec?["min_grip_mm"] == .number(12), "The least grip is sent when typed")
        holder.body.append(HolderBodyRow(z: "50", radius: "x"))
        precondition(holder.canRemoveRow && holder.problems == ["Body row 3: type z and radius in millimetres, digits only."],
                     "A row that does not read is named by its number")
        holder.body = Array(repeating: HolderBodyRow(z: "1", radius: "1"), count: facts.mostBodyRows)
        precondition(!holder.canAddRow && facts.mostBodyRows == 64, "A holder body has at most 64 rows, as the hub says")

        var capacity = CapacityDraft()
        precondition(capacity.spec == nil && capacity.problems == ["Say how tools reach the spindle.", "Type the number of stations as a whole number."],
                     "No changer is chosen until the person chooses: \(capacity.problems)")
        capacity = CapacityDraft(changer: "manual", stations: "4", interface: " ")
        precondition(text(capacity.spec) == #"{"changer":"manual","stations":4}"#, "Each limit left empty stays undeclared: \(text(capacity.spec))")
        capacity.maxGauge = "120.5"
        capacity.maxMass = "heavy"
        precondition(capacity.problems == ["Type the heaviest tool in grams, digits only, or leave it empty."], "A limit that does not read is refused before sending")
        let declared = ToolMachine(json: .object(["machine": .string("m"), "capacity": .object(["spec": .object([
            "changer": .string("automatic"), "stations": .number(12), "max_gauge_length_mm": .number(120.5), "spindle_interface": .string("BT30")
        ])])]))
        let again = CapacityDraft(current: declared)
        precondition(text(again.spec) == #"{"changer":"automatic","max_gauge_length_mm":120.5,"spindle_interface":"BT30","stations":12}"#,
                     "Declaring again starts from the capacity in force, as the hub lists it: \(text(again.spec))")
        precondition(CapacityDraft(current: ToolMachine(json: .object(["machine": .string("m"), "capacity": .null]))) == CapacityDraft(),
                     "A machine with no capacity starts from an empty form")

        var data = CuttingDataDraft()
        precondition(data.spec == nil && data.problems == [
            "Name the material, such as 6061-T6.", "Say where the data came from: declared, simulated or measured.",
            "Say where it came from in words, such as a catalogue page.", "Type the spindle speed in rpm, digits only.",
            "Type the feed in mm/min, digits only.", "Type the plunge feed in mm/min, digits only."
        ], "An empty cutting data form names every required field: \(data.problems)")
        data = CuttingDataDraft(material: "6061-T6", truth: "declared", source: "Maker catalogue p. 12", rpm: "18000", feed: "1200", plunge: "300", stepdown: "0.5")
        precondition(text(data.spec) == #"{"feed_mm_min":1200,"material":"6061-T6","plunge_mm_min":300,"source":"Maker catalogue p. 12","spindle_rpm":18000,"stepdown_mm":0.5,"truth":"declared"}"#,
                     "Cutting data for any machine names no machine and no practice: \(text(data.spec))")
        data.machine = "mill-1"
        data.practice = "p-face"
        precondition(data.spec?["machine"] == .string("mill-1") && data.spec?["practice"] == .string("p-face"),
                     "A machine and a practice are sent when chosen; whether a declared entry may name a practice is the hub's rule")

        let practices = PracticeChoice.list(.object([
            "p2": .object(["statement": .string("Climb mill"), "subject": .string("strategy"), "evidence": .string("simulated")]),
            "p1": .object(["statement": .string("Use 3 flutes"), "subject": .string("tool"), "evidence": .string("measured")])
        ]))
        precondition(practices.map(\.id) == ["p1", "p2"] && practices[0].evidence == "measured" && practices[1].statement == "Climb mill",
                     "Practices are listed in identifier order, none left out")
    }

    /// The Tools section's commands, run as the shop against the real hub.
    static func toolingFlow(shop: HarnessClient, root: URL) throws {
        var overview = ToolsOverview(metadata: try shop.toolingOverview().metadata)
        let checked = ToolFormFacts(json: hubFormFacts)
        precondition(overview.forms != nil && overview.forms?.cutterKinds == checked?.cutterKinds
                     && overview.forms?.fewestBodyRows == checked?.fewestBodyRows && overview.forms?.mostBodyRows == checked?.mostBodyRows
                     && overview.forms?.otherMaterial == "Other…",
                     "The hub gives the form facts the form rules were checked with: \(String(describing: overview.forms))")
        precondition(overview.tools.isEmpty && overview.machine("example-mill")?.hasCapacity == false
                     && overview.machine("example-mill")?.findings.first?.contains("No tool capacity") == true,
                     "An empty library lists the declared machine with no capacity: \(overview)")
        let write = { (name: String, json: JSON) -> String in
            let file = root.appendingPathComponent("\(name).json")
            try JSONEncoder().encode(json).write(to: file)
            return file.path
        }
        let specFile = { (name: String, spec: JSON?) -> URL in
            guard let spec else { preconditionFailure("The \(name) form should read") }
            return URL(fileURLWithPath: try write(name, spec))
        }
        // Each form's command, as the app sends it, with one refusal from the hub each.
        let facts = overview.forms
        var bullNose = CutterDraft(facts: facts, id: "bn6", kind: "bull_nose", diameter: "6", shank: "6", flutes: "4", cuttingLength: "15",
                                   overallLength: "50", substrate: "carbide")
        let noCorner = try refusal("A bull-nose with no corner radius is refused by the hub") {
            try shop.defineCutter(bullNose.id, spec: specFile("bn6", bullNose.spec))
        }
        precondition(noCorner == "Refused: cutter corner_radius_mm is not valid: a bull-nose must declare its corner radius.",
                     "The hub's refusal is given word for word: \(noCorner)")
        bullNose.cornerRadius = "0.5"
        let definedBullNose = try shop.defineCutter(bullNose.id, spec: specFile("bn6", bullNose.spec))
        precondition(definedBullNose.metadata["cutter"]?.string == "bn6", "A bull-nose with its corner radius is defined")
        let em6 = CutterDraft(facts: facts, id: "em6", kind: "flat", diameter: "6", shank: "6", flutes: "3", cuttingLength: "15",
                              overallLength: "50", substrate: "carbide", centreCutting: "true")
        let defined = try shop.defineCutter(em6.id, spec: specFile("em6", em6.spec))
        precondition(defined.summary == "Defined cutter em6: flat 6 mm, 3 flute(s).", "The hub's summary: \(defined.summary)")
        let redefined = try refusal("A cutter id cannot be defined twice") { try shop.defineCutter(em6.id, spec: specFile("em6", em6.spec)) }
        precondition(redefined.contains("cutter em6 is already defined; a changed definition needs a new id"), "Refused: \(redefined)")
        var er20 = HolderDraft(facts: facts, id: "er20", kind: "collet_chuck", interface: "ISO20", clampMin: "1", clampMax: "13", projection: "40",
                               body: [HolderBodyRow(z: "0", radius: "10"), HolderBodyRow(z: "35", radius: "16")])
        let short = try refusal("A body that does not reach the gauge line is refused") {
            try shop.defineHolder(er20.id, spec: specFile("er20", er20.spec))
        }
        precondition(short.contains("must start at z 0 (the face) and end at z equal to projection_mm (the gauge line)"), "Refused: \(short)")
        er20.body[1].z = "40"
        _ = try shop.defineHolder(er20.id, spec: specFile("er20", er20.spec))
        let manual = CapacityDraft(changer: "manual", stations: "4")
        let declaredCapacity = try shop.declareCapacity(machine: "example-mill", spec: specFile("capacity", manual.spec))
        precondition(declaredCapacity.findings.count == 3 && declaredCapacity.findings.allSatisfy { $0.hasPrefix("No ") && $0.hasSuffix(" limit is declared, so none is checked.") },
                     "Each limit left undeclared comes back as a finding of the hub's: \(declaredCapacity.findings)")
        let same = try refusal("The same capacity twice is refused") {
            try shop.declareCapacity(machine: "example-mill", spec: specFile("capacity", manual.spec))
        }
        precondition(same.contains("the same capacity for example-mill is already current"), "Refused: \(same)")
        var data = CuttingDataDraft(material: "6061-T6", machine: "example-mill", truth: "declared", source: "Maker catalogue p. 12",
                                    practice: "p-face", rpm: "18000", feed: "1200", plunge: "300")
        let named = try refusal("Declared data cannot name a practice") {
            try shop.recordCuttingData(cutter: "em6", spec: specFile("data", data.spec))
        }
        precondition(named.contains("declared data cannot name practice p-face"), "Refused: \(named)")
        data.practice = ""
        _ = try shop.recordCuttingData(cutter: "em6", spec: specFile("data", data.spec))
        let practices = PracticeChoice.list(try shop.researchPractices())
        precondition(practices.isEmpty, "The shop has no practice in force, and the read says so")
        let otherTenant = try refusal("Practices are read only with a known identity") {
            _ = try shop.with(tenant: "Bad Tenant").researchPractices()
            return try shop.toolingOverview()
        }
        precondition(otherTenant.hasPrefix("Refused:"), "A refused read is given as the hub's refusal: \(otherTenant)")
        let draft = AssemblyDraft(id: "t1", cutter: "em6", serial: "em6-001", holder: "er20", stickOut: "30",
                                  gaugeTolerance: "0.05", diameterTolerance: "0.02")
        guard let spec = draft.spec else { preconditionFailure("The assembly draft should read: \(draft.problems)") }
        let assembled = try shop.assembleTool("t1", spec: URL(fileURLWithPath: try write("t1", spec)))
        precondition(assembled.metadata["declared_gauge_mm"]?.double == 70, "The hub declares projection plus stick-out")
        overview = ToolsOverview(metadata: try shop.toolingOverview().metadata)
        guard let fresh = overview.tool("t1"), let mill = overview.machine("example-mill") else {
            preconditionFailure("The overview should list the tool and the machine")
        }
        precondition(!fresh.usable && fresh.machine == nil && fresh.reasons.contains("not loaded in any machine")
                     && fresh.withinTolerance == nil && fresh.status == "in_service" && fresh.declaredGauge == 70,
                     "An unloaded tool is not usable, with the hub's reasons: \(fresh)")
        precondition(mill.hasCapacity && mill.changer == "manual" && mill.emptyStations == [1, 2, 3, 4] && !mill.stale,
                     "Every station is listed, empty ones included: \(mill)")
        let loaded = try shop.loadTool("t1", machine: "example-mill", station: 2)
        precondition(loaded.findings.contains { $0.contains("not been measured") }, "Loading an unmeasured tool says so: \(loaded.findings)")
        let unready = try shop.checkJob(machine: "example-mill", tools: [JobToolPick(assembly: "t1", station: 2)])
        precondition(!unready.checkPassed && unready.metadata["passed"]?.bool == false, "An unmeasured tool fails the job check")
        let out = try shop.measureTool("t1", ToolMeasureDraft(gauge: "70.3", method: "manual", instrument: "height gauge"))
        precondition(out.metadata["within_tolerance"]?.bool == false && out.findings.first?.hasPrefix("Out of tolerance") == true,
                     "An out-of-tolerance measurement is recorded with a finding")
        _ = try shop.measureTool("t1", ToolMeasureDraft(gauge: "70.01", diameter: "5.995", method: "presetter",
                                                       instrument: "PS-1", machine: "example-mill", note: "-after reset"))
        let ready = try shop.checkJob(machine: "example-mill", tools: [JobToolPick(assembly: "t1", station: 2)])
        precondition(ready.checkPassed && ready.metadata["tools"]?.array?.first?["passed"]?.bool == true, "A measured, loaded tool passes")
        let wrongStation = try shop.checkJob(machine: "example-mill", tools: [JobToolPick(assembly: "t1", station: 3)])
        precondition(!wrongStation.checkPassed && wrongStation.findings.first?.contains("expects station 3") == true,
                     "The job check names a wrong station")
        let shown = try shop.toolingShow("t1").metadata
        let history = shown["measurements"]?.array ?? []
        precondition(history.count == 2 && history[0]["within_tolerance"]?.bool == false && history[1]["note"]?.string == "-after reset"
                     && shown["standing"]?["usable"]?.bool == true && shown["may_become"]?.strings == ["worn", "broken", "retired"],
                     "Show gives each measurement's verdict and the statuses the cutter may take: \(shown.prettyText)")
        // The Measure sheet's evidence: the file is stored in the shop, then the measurement names it.
        let printout = root.appendingPathComponent("presetter-t1.pdf")
        try Data("%PDF-1.4\npresetter PS-1, t1, gauge 70.012 mm\n".utf8).write(to: printout)
        let evidenced = try shop.measureTool("t1", ToolMeasureDraft(gauge: "70.012", method: "presetter", instrument: "PS-1"), evidence: printout)
        let digest = try shop.addArtifact(printout, mediaType: "application/pdf")
        precondition(evidenced.artifacts == [digest], "The measurement names the stored file's digest: \(evidenced.artifacts)")
        let withEvidence = try shop.toolingShow("t1").metadata["measurements"]?.array ?? []
        precondition(withEvidence.count == 3 && withEvidence[2]["evidence"]?.string == digest && withEvidence[2]["within_tolerance"]?.bool == true,
                     "The tool's page shows the evidence digest on the measurement: \(withEvidence.last?.prettyText ?? "")")
        let unknown = try refusal("A measurement of an unknown tool is refused, evidence or not") {
            try shop.measureTool("t404", ToolMeasureDraft(gauge: "70", method: "manual", instrument: "rule"), evidence: printout)
        }
        precondition(unknown.contains("t404"), "The refusal names the tool: \(unknown)")
        let twice = try refusal("A loaded tool cannot be loaded again") { try shop.loadTool("t1", machine: "example-mill", station: 3) }
        precondition(twice.contains("already in station 2"), "The refusal says where it is: \(twice)")
        let used = try shop.recordToolUse(serial: "em6-001", ToolAmountDraft(minutes: "12.5", count: "3", text: "-first job"))
        precondition(used.metadata["used_minutes"]?.double == 12.5 && used.metadata["used_count"]?.int == 3, "Use adds up on the hub")
        let limited = try shop.setToolLife(serial: "em6-001", ToolAmountDraft(minutes: "10", text: "maker guidance", textRequired: true))
        precondition(limited.ok, "A life limit is recorded")
        let over = ToolsOverview(metadata: try shop.toolingOverview().metadata).tool("t1")
        precondition(over?.usable == false && over?.lifeMinutes == 10 && over?.reasons.contains { $0.contains("life limit") } == true,
                     "Past its life limit the tool is not usable, by the hub's rule: \(String(describing: over))")
        _ = try shop.setToolStatus(serial: "em6-001", status: "broken", reason: "snapped in a slot")
        let back = try refusal("A broken cutter cannot go back in service") {
            try shop.setToolStatus(serial: "em6-001", status: "in_service", reason: "looks fine")
        }
        precondition(back.contains("may become retired"), "The refusal says what is allowed: \(back)")
        let notLoaded = try refusal("A loaded tool cannot be dismantled") { try shop.dismantleTool("t1", reason: "regrind") }
        precondition(notLoaded.contains("unload it first"), "The refusal says why: \(notLoaded)")
        _ = try shop.unloadTool("t1")
        _ = try shop.dismantleTool("t1", reason: "-regrind")
        overview = ToolsOverview(metadata: try shop.toolingOverview().metadata)
        precondition(overview.tool("t1")?.dismantled == true && overview.tool("t1")?.status == "broken"
                     && overview.looseSerials.first?["serial"]?.string == "em6-001"
                     && overview.machine("example-mill")?.emptyStations == [1, 2, 3, 4],
                     "A dismantled tool frees its station and its cutter")
        let replayed = try shop.verify()
        precondition(replayed.ok, "The shop log replays with the tool records")
    }

    /// What the job models read from the hub's JSON, before any hub is asked.
    /// The Toolpath tab's model and geometry maths (docs/21-jobs-and-setup-sheets.md, the toolpath tab):
    /// parsing the hub's read, the bounds the views fit, the strip's mapping between time and width,
    /// and which move a strip position or a finding marks.
    static func toolpathRules() {
        func move(_ index: Int, _ kind: String, _ start: [Double], _ end: [Double], _ seconds: Double, feed: Double? = nil) -> JSON {
            .object(["index": .number(Double(index)), "kind": .string(kind), "start": .array(start.map(JSON.number)),
                     "end": .array(end.map(JSON.number)), "duration_s": .number(seconds), "feed_mm_min": feed.map(JSON.number) ?? .null])
        }
        func box(_ low: [Double], _ high: [Double]) -> JSON {
            .object(["min": .array(low.map(JSON.number)), "max": .array(high.map(JSON.number))])
        }
        let read = JSON.object([
            "result": .string("r1"), "planned": .bool(true), "frame_text": .string("Part coordinates"),
            "stock": .object(["kind": .string("box"), "outer": box([0, 0, 0], [40, 30, 12]), "inner": box([0, 0, 0], [40, 30, 12])]),
            "envelope": .object(["inner": box([0, 0, 0], [40, 30, 9.92]), "outer": box([0, 0, 0], [40, 30, 10.08])]),
            "fixtures": .array([
                .object(["record_id": .string("jaw"), "frame": .string("part"), "drawn": .bool(true), "box": box([-5, -12, -5], [45, 0, 7])]),
                .object(["record_id": .string("probe"), "frame": .string("machine"), "drawn": .bool(false), "box": .null])
            ]),
            "operations": .array([
                .object(["id": .string("a"), "tool_record_id": .string("em10"), "cutter_diameter": .object(["value": .number(10), "text": .string("10 mm")]),
                         "heights": .object(["clearance": .object(["value": .number(20)]), "retract": .object(["value": .number(14)]),
                                             "top": .null, "bottom": .object(["value": .number(10)])]),
                         "moves": .array([
                            move(0, "rapid", [0, 0, 35], [-6, -6, 20], 1),
                            move(1, "feed", [-6, -6, 20], [-6, -6, 11], 2, feed: 300),
                            move(2, "feed", [-6, -6, 11], [-6, -6, 11], 0, feed: 300),
                            move(3, "feed", [-6, -6, 11], [46, -6, 11], 4, feed: 1200)
                         ])]),
                .object(["id": .string("b"), "tool_record_id": .string("em6"), "cutter_diameter": .object(["value": .number(6)]),
                         "moves": .array([move(0, "rapid", [46, -6, 11], [50, 40, 20], 3)])])
            ]),
            "findings": .array([
                .object(["id": .string("f1"), "stage": .string("stage5_plan"), "severity": .string("blocking"), "code": .string("fixture_collision"),
                         "operation": .string("a"), "move_index": .number(3),
                         "placed": .object(["operation": .string("a"), "move_index": .number(3)])]),
                .object(["id": .string("f2"), "stage": .string("stage8_decoded"), "severity": .string("blocking"), "code": .string("fixture_collision"),
                         "operation": .string("decoded.b"), "move_index": .number(4),
                         "placed": .object(["operation": .string("b"), "move_index": .number(0)])]),
                .object(["id": .string("f3"), "stage": .string("stage5_plan"), "severity": .string("uncertain"), "code": .string("stock_collision"),
                         "operation": .string("a"), "move_index": .null, "placed": .null])
            ])
        ])
        let path = JobToolpath(metadata: read)
        precondition(path.planned && path.operations.map(\.id) == ["a", "b"] && path.moves.count == 5
                     && path.operations[0].moves == 0..<4 && path.operations[1].moves == 4..<5
                     && path.fixtures.map { $0.box != nil } == [true, false],
                     "The toolpath read parses into operations, moves in program order and drawn fixtures")
        precondition(path.operations[0].heights.map(\.label) == ["Clearance", "Retract", "Floor"]
                     && path.operations[0].heights.map(\.z) == [20, 14, 10],
                     "Only the heights an operation declares are drawn, top first")
        precondition(path.totalTime == 10 && path.moves.map(\.startTime) == [0, 1, 3, 3, 7],
                     "Each move starts when the one before it ends")
        precondition(path.findings.map(\.move) == [3, 4, nil],
                     "A finding is marked on the move the hub placed it on, by operation and plan index")
        precondition(path.move(operation: "b", index: 0) == 4 && path.move(operation: "b", index: 1) == nil
                     && path.move(operation: "c", index: 0) == nil, "A move is found by operation and index")

        // Bounds: stock, envelope, drawn fixtures and the shown moves, widened by the cutter radius in X and Y.
        let all = path.bounds()
        precondition(all.min == JobToolpath.Point(x: -11, y: -17, z: -5) && all.max == JobToolpath.Point(x: 55, y: 45, z: 35),
                     "Every move counts, with the largest cutter radius: \(all)")
        let onlyB = path.bounds("b")
        precondition(onlyB.min.x == -5 - 3 && onlyB.max.x == 50 + 3 && onlyB.max.z == 20,
                     "A filter keeps the boxes and that operation's moves and cutter: \(onlyB)")
        precondition(path.shown("b") == 4..<5 && path.shown(nil) == 0..<5 && path.shown("missing") == 0..<5,
                     "The filter shows one operation or all")
        precondition(path.bounds("missing") == all && path.tipHeights == 11...35
                     && path.operations[1].tips == JobToolpath.Box(min: .init(x: 46, y: -6, z: 11), max: .init(x: 50, y: 40, z: 20)),
                     "Tip boxes and heights are worked out once from the moves")

        // The strip: time to width and back, clamped to the program.
        let strip = ToolpathStrip(total: path.totalTime, left: 40, width: 500)
        precondition(strip.x(0) == 40 && strip.x(10) == 540 && strip.x(5) == 290 && strip.x(-3) == 40 && strip.x(99) == 540,
                     "Time maps across the strip and stays on it")
        precondition(strip.time(290) == 5 && strip.time(0) == 0 && strip.time(1000) == 10,
                     "A strip position maps back to a time")
        precondition(ToolpathStrip(total: 0, left: 10, width: 100).x(5) == 10, "An empty program draws at the strip's start")

        // Which move a strip position marks: the one running then; one of no duration is skipped.
        precondition(path.move(at: 0) == 0 && path.move(at: 0.5) == 0 && path.move(at: 1) == 1 && path.move(at: 2.9) == 1,
                     "The move running at a time is marked")
        precondition(path.move(at: 3) == 3 && path.move(at: 6.99) == 3,
                     "A move of no duration is not marked from the strip: \(String(describing: path.move(at: 3)))")
        precondition(path.move(at: 7) == 4 && path.move(at: 10) == 4 && path.move(at: 50) == 4 && path.move(at: -1) == 0,
                     "Times at or past the ends mark the first and last moves")
        precondition(path.move(at: strip.time(strip.x(8))) == 4, "Strip position and move lookup agree")

        let line = path.readout(3)
        precondition(line == "Operation a · move 3 of moves 0 to 3 · feed cut · from X -6 Y -6 Z 11 to X 46 Y -6 Z 11 mm · feed 1200 mm/min · 0:03.0 to 0:07.0 of 0:10.0",
                     "The readout names operation, move, kind, ends, feed and time: \(line)")
        precondition(path.readout(0).contains("rapid") && path.readout(0).contains("no programmed feed") && path.readout(9).isEmpty,
                     "A rapid has no feed; a move that is not there reads as nothing")

        precondition(ToolpathScale.nice(7) == 5 && ToolpathScale.nice(23) == 20 && ToolpathScale.nice(0.13) == 0.1 && ToolpathScale.nice(1) == 1,
                     "Scale bars and ticks are 1, 2 or 5 times a power of ten")
        let spread = ToolpathScale.spread([100, 104, 50, 200], gap: 12, low: 0, high: 300)
        precondition(spread == [100, 112, 50, 200], "Close labels are pushed apart: \(spread)")
        let squeezed = ToolpathScale.spread([95, 98], gap: 12, low: 0, high: 100)
        precondition(squeezed == [88, 100], "Labels pushed past the end come back inside: \(squeezed)")
        precondition(ToolpathScale.fit([CGSize(width: 50, height: 40)], in: [CGSize(width: 520, height: 420)], inset: 10) == 10,
                     "The fit leaves the inset on every side")

        // Marks: kept by operation and index, so they outlive the view; a filter that hides one is dropped.
        precondition(path.position(.finding("f2")) == 4 && path.position(.finding("f3")) == nil
                     && path.position(.move(operation: "a", index: 3)) == 3 && path.position(.move(operation: "z", index: 0)) == nil
                     && path.position(nil) == nil, "A mark names a finding's move or a move by operation and index")
        precondition(path.mark(4) == .move(operation: "b", index: 0) && path.mark(9) == nil && path.mark(nil) == nil
                     && path.position(path.mark(2)) == 2, "A marked move is kept as its operation and index")
        precondition(path.filter("a", showing: 4) == nil && path.filter("b", showing: 4) == "b"
                     && path.filter(nil, showing: 4) == nil && path.filter("a", showing: nil) == "a",
                     "A filter that hides the marked move gives way to every operation")
        // Marking the finding already marked, after the filter was changed to hide its move, still shows it.
        precondition(path.filter("a", revealing: .finding("f2")) == nil && path.filter("b", revealing: .finding("f2")) == "b"
                     && path.filter("a", revealing: .finding("f3")) == "a",
                     "Every act of marking shows the move, even with the mark unchanged")
        // A kept mark belongs to the result it was made on: another result's move 3 of operation a is not this one.
        let kept = KeptToolpathMark(result: "r1", mark: .move(operation: "a", index: 3))
        precondition(kept.mark(on: "r1") == .move(operation: "a", index: 3) && kept.mark(on: "r2") == nil && kept.mark(on: nil) == nil,
                     "A mark made on one result marks nothing on another")

        let stopped = JobToolpath(metadata: .object(["planned": .bool(false), "text": .string("No plan."),
                                                     "stopped_stage_title": .string("Compile the manifest")]))
        precondition(!stopped.planned && stopped.moves.isEmpty && stopped.move(at: 1) == nil && stopped.tipHeights == nil && stopped.text == "No plan."
                     && stopped.stoppedStageTitle == "Compile the manifest",
                     "A result with no plan has no moves and says why")
        precondition(JobToolpath.number(-0.0001) == "0" && JobToolpath.number(9.92) == "9.92" && JobToolpath.number(12) == "12",
                     "Numbers read as the hub writes them")
    }

    /// Who a sourcing policy names, from what was typed.
    static func approverRules() {
        func names(_ typed: String, changing: Bool) -> [String]? {
            SourcingPolicyForm.approvers(typed: typed, actor: "mario", changing: changing).names
        }
        precondition(names(" ann, bob ,", changing: true) == ["ann", "bob"] && names("Ann", changing: true) == nil,
                     "Names are read as typed and checked, never rewritten")
        precondition(names(" ", changing: false) == ["mario"], "A first policy may name the person declaring it")
        precondition(names(" ", changing: true) == nil
                     && SourcingPolicyForm.approvers(typed: "", actor: "mario", changing: true).problem == "Name at least one person who may approve.",
                     "Clearing the field does not make one person the only approver")
        precondition(JobCheckRequest(machine: "m", tools: [.init(assembly: "t1")])
                     != JobCheckRequest(machine: "m", tools: [.init(assembly: "t1", station: 3)]),
                     "A job check's answer is not shown for another list")
    }

    static func jobModelRules() {
        precondition(JobText.of(.object(["value": .number(75.01), "unit": .string("mm"), "text": .string("75.01 mm")])) == "75.01 mm",
                     "A quantity shows the hub's own text")
        precondition(JobText.of(.number(32)) == "32" && JobText.of(.string("G54")) == "G54" && JobText.of(.string("")) == "—"
                     && JobText.of(nil) == "—" && JobText.of(.null) == "—", "Plain values show as they are; an empty one as a dash")
        let allowed = [JobAllowed(json: .object(["action": .string("run"), "allowed": .bool(true), "reason": .null])),
                       JobAllowed(json: .object(["action": .string("recheck"), "allowed": .bool(false), "reason": .string("No.")]))]
        precondition(JobAllowed.find("run", in: allowed)?.allowed == true && JobAllowed.find("recheck", in: allowed)?.reason == "No."
                     && JobAllowed.find("export", in: allowed) == nil, "An action the hub did not list is not offered")
        let row = JobRow(json: .object(["job": .string("j1"), "latest_result": .null, "versions": .number(2)]))
        precondition(row.latestResult == nil && row.versions == 2 && row.machine == nil, "A job never run has no latest result")
        let imported = Data(#"{"seq":5,"kind":{"type":"job","record":{"kind":"job_imported","job":"face-01"}}}"#.utf8)
        let ran = Data(#"{"seq":6,"kind":{"type":"job","record":{"kind":"job_pipeline_recorded","result":"ab","content":{"job":"face-01"}}}}"#.utf8)
        let rechecked = Data(#"{"seq":7,"kind":{"type":"job","record":{"kind":"job_pipeline_rechecked","result":"abcdef0123456789","agreed":false}}}"#.utf8)
        precondition(LedgerEvent(line: imported)?.title == "Imported job face-01" && LedgerEvent(line: imported)?.category == .design,
                     "A job import reads as a sentence and files under Design")
        precondition(LedgerEvent(line: ran)?.title == "Ran job face-01" && LedgerEvent(line: ran)?.category == .evidence,
                     "A pipeline result reads as a sentence and files under Evidence")
        precondition(LedgerEvent(line: rechecked)?.title == "Rechecked job result abcdef01: a digest differed", "A recheck says whether it agreed")

        // Plain numbers are printed exactly as the hub sent them: no rounding, no grouping.
        precondition(JobText.mm(.number(0.0125)) == "0.0125 mm" && JobText.of(.number(12.0004)) == "12.0004"
                     && JobText.numbers(.array([.number(12.0004), .number(0), .number(-5)])) == "12.0004, 0, -5"
                     && JobText.of(.number(12345.5)) == "12345.5" && JobText.numbers(nil) == "—",
                     "Tolerance figures and corners are the hub's numbers, exactly")
        precondition(JobText.count(.array([.string("a"), .string("b")])) == "2" && JobText.count(.array([])) == "0"
                     && JobText.count(nil) == "—" && JobText.count(.null) == "—", "A list the hub did not send is a dash, not zero")

        // A result that stopped part way, in the shape `lsh job result` gives it.
        let stage = { (id: String, state: String, text: String?) -> JSON in
            .object(["stage": .string(id), "title": .string(id.capitalized), "state": .string(state),
                     "text": text.map { .string($0) } ?? .null, "digest": .null])
        }
        let stopped = JobResult(metadata: .object([
            "result": .string("r1"), "state": .string("stopped"), "passed": .bool(false),
            "stages": .array([stage("compile", "done", nil), stage("plan", "stopped", "the tool cannot reach the floor"),
                              stage("verify", "not_reached", nil)]),
            "findings": .array([.object(["id": .string("f1"), "stage": .string("stage5_plan"), "severity": .string("uncertain"),
                                         "code": .string("target_leftover"), "cannot_accept": .bool(true),
                                         "cannot_accept_text": .string("An uncertain finding cannot be accepted. Change the job so it does not arise.")])]),
            "findings_truncated": .bool(true), "finding_counts": .object(["blocking": .number(1000), "uncertain": .number(1)]),
            "reports": .object(["stage5": .object(["scope": .string("whole_stock")])]),
            "tool_check": .object(["at_run": .object(["status": .string("failed"), "status_text": .string("Not every library tool is ready on m1"),
                                                      "machine": .string("m1"), "reasons": .array([.string("machine m1 has no tool capacity declared")]),
                                                      "tools": .array([])]),
                                   "now": .object(["status": .string("unknown"), "status_text": .string("No shop is set.")])]),
            "engine": .number(2), "engine_current": .bool(false)
        ]))
        precondition(stopped.stages.map(\.state) == ["done", "stopped", "not_reached"]
                     && stopped.stages[1].text == "the tool cannot reach the floor" && stopped.stages[2].text == nil,
                     "A stopped stage keeps the hub's reason; the ones after it are not reached")
        precondition(stopped.findingsTruncated && stopped.blocking == 1000 && stopped.uncertain == 1
                     && stopped.findings.first?.cannotAccept == true
                     && stopped.findings.first?.cannotAcceptText == "An uncertain finding cannot be accepted. Change the job so it does not arise.",
                     "A cut finding list and an uncertain finding read as the hub sent them")
        precondition(stopped.engine == 2 && stopped.engineCurrent == false, "An older engine's result reads as not current")
        precondition(stopped.mismatchesText == "—" && stopped.disagreementsText == "—",
                     "A comparison that never ran reads as a dash, not as zero mismatches")
        precondition(stopped.toolCheckAtRun.reasons == ["machine m1 has no tool capacity declared"] && stopped.toolCheckAtRun.tools.isEmpty
                     && stopped.toolCheckNow.reasons.isEmpty && stopped.toolCheckNow.status == "unknown",
                     "A tool check that failed as a whole keeps the hub's reason")
        releaseModelRules()
    }

    /// The gate, export and record forms as models: what they read, and what the forms send.
    static func releaseModelRules() {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        func text(_ json: JSON?) -> String { json.flatMap { try? encoder.encode($0) }.map { String(decoding: $0, as: UTF8.self) } ?? "nil" }

        // The client drops any program text an export answer carries, before the reply leaves it.
        let answer = JSON.object(["ok": .bool(true), "summary": .string("s"),
                                  "metadata": .object(["text": .string("G0 X0\nM30\n"), "program": .string("ab")])])
        let stripped = HarnessClient.withoutProgramText(answer)
        precondition(stripped["metadata"]?["text"] == nil && stripped["metadata"]?["program"]?.string == "ab",
                     "No program text goes further than the client")
        let exported = JobExported(reply: try! Reply(json: stripped, exitCode: 1))
        precondition(!exported.fileGood && exported.program == "ab", "A non-zero exit is lsh saying the file is not good")

        // The gate as the hub gives it: entries carry the record id, the shop and the next step.
        let gate = JobGate(metadata: .object([
            "result": .string("r1"), "job": .string("j1"), "manifest": .string("m1"), "passed": .bool(false),
            "released": .bool(false), "program": .string("p1"), "not_run": .null,
            "before_gate": .array([.object(["check": .string("shop"), "title": .string("Shop set"), "state": .string("passed"),
                                            "text": .string("The shop is shop.")])]),
            "conditions": .array([.object(["number": .number(7), "title": .string("Tool, stock and fixture records exist"),
                                           "state": .string("failed"), "text": .string("1 failure(s)."),
                                           "failures": .array([.object(["kind": .string("missing_shop_record"),
                                                                        "text": .string("There is no stock record s1 in the shop. Declare it there.")])])])]),
            "needed": .array([.string("Condition 7 (Tool, stock and fixture records exist): There is no stock record s1 in the shop. Declare it there.")]),
            "requirements_not_checked": .array([.string("thread M6: the geometry does not carry this")]),
            "qualification": .object(["status": .string("incomplete"), "status_text": .string("0 of 4 steps recorded; step 1 is next"),
                                      "key": .object(["machine": .string("mill-1"), "machine_profile_id": .string("p"),
                                                      "machine_profile_version": .string("1"), "machine_profile_digest": .string("d"),
                                                      "dialect_id": .string("iso"), "post_version": .string("1")]),
                                      "steps": .array([.object(["step": .number(1), "title": .string("Decoder agreement"), "recorded": .bool(false)])]),
                                      "next_step": .number(1)]),
            "allowed": .array([.object(["action": .string("qualify"), "allowed": .bool(true), "reason": .null, "step": .number(1)]),
                               .object(["action": .string("declare_stock"), "allowed": .bool(true), "reason": .null,
                                        "record_id": .string("s1"), "tenant": .string("shop")]),
                               .object(["action": .string("export"), "allowed": .bool(false), "reason": .string("The gate did not pass.")])])
        ]), summary: "The release gate did not pass.")
        precondition(gate.conditions.first?.failures.first?.text == "There is no stock record s1 in the shop. Declare it there."
                     && gate.beforeGate.first?.state == "passed" && gate.needed.count == 1 && gate.manifest == "m1"
                     && gate.requirementsNotChecked == ["thread M6: the geometry does not carry this"]
                     && gate.allows("qualify")?.step == 1 && gate.declarations.map(\.recordID) == ["s1"]
                     && gate.declarations.first?.tenant == "shop" && gate.allows("export")?.allowed == false
                     && gate.allows("export")?.reason == "The gate did not pass." && gate.allows("approve") == nil
                     && gate.qualification.key.first == SheetRow(label: "Shop machine", value: "mill-1") && gate.qualification.nextStep == 1,
                     "The gate reads every word and entry as the hub sent it: \(gate)")

        // The gate's state now is the hub's word, whatever was released before; and two exports with the
        // same release digest (the same approvers) are two rows, each with its own identity.
        let exportedTwice = JobGate(metadata: .object([
            "passed": .bool(false), "state": .string("failed"), "released": .bool(true),
            "state_text": .string("The gate does not pass now. Last exported 2026-12-11T14:40:00.000Z by mario."),
            "releases": .array([.object(["release": .string("r"), "sheet": .string("s1"), "at_ms": .number(1), "shop": .string("shop")]),
                                .object(["release": .string("r"), "sheet": .string("s2"), "at_ms": .number(2), "shop": .string("shop")])])
        ]))
        precondition(exportedTwice.state == "failed" && exportedTwice.released
                     && exportedTwice.stateText.hasPrefix("The gate does not pass now.")
                     && exportedTwice.releases.map(\.id) == [0, 1] && Set(exportedTwice.releases.map(\.id)).count == 2
                     && exportedTwice.releases.map(\.release) == ["r", "r"] && exportedTwice.releases.map(\.sheet) == ["s1", "s2"],
                     "A failing gate reads as failing after a release, and every export is its own row: \(exportedTwice)")
        // The hub's flags: done on its entries, the part to inspect, and whether the reader is an approver.
        let flagged = JobGate(metadata: .object([
            "allowed": .array([.object(["action": .string("approve"), "allowed": .bool(false), "done": .bool(false)]),
                               .object(["action": .string("qualify"), "allowed": .bool(false), "done": .bool(true)]),
                               .object(["action": .string("inspect_geometry"), "allowed": .bool(true), "part": .string("plate"),
                                        "revision": .string("rev1")])]),
            "reader_is_approver": .bool(false),
        ]))
        precondition(flagged.allows("approve")?.done == false && flagged.allows("qualify")?.done == true
                     && flagged.allows("inspect_geometry")?.part == "plate" && flagged.allows("inspect_geometry")?.done == false
                     && !flagged.readerIsApprover && !exportedTwice.readerIsApprover && flagged.approvers == nil,
                     "The entries' flags and the reader's standing read as the hub sent them: \(flagged)")
        // How an unnamed reader becomes an approver: declare a first policy, or ask a person the policy names.
        func route(_ approvers: JSON, named: Bool = false, approveDone: Bool = false) -> ApproverRoute? {
            JobGate(metadata: .object([
                "allowed": .array([.object(["action": .string("approve"), "allowed": .bool(false), "done": .bool(approveDone)]),
                                   .object(["action": .string("qualify"), "allowed": .bool(false), "done": .bool(true)])]),
                "reader_is_approver": .bool(named), "approvers": approvers,
            ])).approverRoute
        }
        precondition(flagged.approverRoute == .declare && route(.null) == .declare
                     && route(.array([.string("sam"), .string("bob")])) == .ask(["sam", "bob"])
                     && route(.array([.string("mario")]), named: true) == nil
                     && route(.null, approveDone: true) == nil && route(.array([.string("sam")]), approveDone: true) == nil,
                     "Declare approvers only with no policy, ask a named person with one, and nothing once named or done")
        // Hub sentences with UTC times show them in local time, in the one format the app uses for times.
        let utc = ISO8601DateFormatter()
        utc.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let at = JobText.localTime(utc.date(from: "2026-12-11T14:40:00.000Z")!)
        precondition(JobText.localTimes(in: "The gate passes now. Last exported 2026-12-11T14:40:00.000Z by mario.")
                         == "The gate passes now. Last exported \(at) by mario."
                     && JobText.localTimes(in: "Released 2026-12-11T14:40:00Z by mario") == "Released \(at) by mario"
                     && JobText.localTimes(in: "Released 2026-12-11T14:40:00.123456Z by mario, approved by mario")
                         == "Released \(JobText.localTime(utc.date(from: "2026-12-11T14:40:00.123Z")!)) by mario, approved by mario"
                     && JobText.localTimes(in: "Nothing has been exported yet.") == "Nothing has been exported yet."
                     && JobText.localTimes(in: "At 2026-13-45T99:99:99Z, not a time.") == "At 2026-13-45T99:99:99Z, not a time.",
                     "Hub times show in local time, and other text is unchanged")

        // An export whose file lsh cleared: the reply is shown as lsh worded it, with no text of the app's.
        let cleared = JobExported(reply: try! Reply(json: .object([
            "ok": .bool(true), "summary": .string("Released job j1."),
            "findings": .array([.string("The release is recorded, but the program could not be written to /x.nc (disk full). The partly written file /x.nc was removed. The program is stored in the hub as artifact ab: export again to write it.")]),
            "metadata": .object(["program": .string("ab")])]), exitCode: 1))
        precondition(!cleared.fileGood && cleared.readBack == nil && cleared.findings.first?.hasSuffix("export again to write it.") == true,
                     "A file lsh could not write is a failure, in lsh's words")

        // A finding's acceptance and whether the hub leaves it open.
        let accepted = JobFinding(json: .object(["id": .string("f1"), "acceptable": .bool(false),
                                                 "acceptable_text": .string("finding is not valid: f1 of this manifest is already accepted, by mario"),
                                                 "acceptance": .object(["by": .string("mario"), "at_ms": .number(1), "reason": .string("Light pass.")])]))
        precondition(!accepted.acceptable && accepted.acceptedBy == "mario" && accepted.acceptedReason == "Light pass."
                     && accepted.acceptableText?.hasSuffix("already accepted, by mario") == true, "An accepted finding says who and why")
        let open = JobFinding(json: .object(["id": .string("f2"), "acceptable": .bool(true), "acceptance": .null]))
        precondition(open.acceptable && open.acceptedBy == nil, "An open finding has no acceptance")

        // The record forms send only what was typed, in the shapes the hub lists; nothing without the hub's facts.
        let facts = JobRecordFormFacts(json: .object([
            "stock_shapes": .array([.object(["kind": .string("box"), "title": .string("Box")]),
                                    .object(["kind": .string("round_bar"), "title": .string("Round bar")])]),
            "fixture_kinds": .array([.object(["kind": .string("vise"), "title": .string("Vise")])])
        ]))
        precondition(facts?.stockShapes.map(\.0) == ["box", "round_bar"] && facts?.fixtureKinds.map(\.1) == ["Vise"], "The facts read")
        precondition(JobRecordFormFacts(json: .object(["stock_shapes": .array([.object(["kind": .string("box")])])])) == nil,
                     "Facts in a shape the app does not read are not used")
        var stock = StockDraft(id: "s1", facts: nil)
        stock.material = "6061-T6"; stock.shape = "box"; stock.x = "40"; stock.y = "30"; stock.z = "12"
        precondition(stock.spec == nil && stock.problems.contains(noRecordFormFacts), "Without the hub's facts the form sends nothing")
        stock.facts = facts
        precondition(text(stock.spec) == #"{"material":"6061-T6","shape":{"kind":"box","size_mm":[40,30,12]}}"#,
                     "A box goes as its three sizes: \(text(stock.spec))")
        stock.shape = "round_bar"
        precondition(stock.spec == nil && stock.problems == ["Type the bar's diameter in millimetres, digits only.",
                                                             "Type the bar's length in millimetres, digits only."],
                     "A round bar needs its own sizes: \(stock.problems)")
        stock.diameter = "25"; stock.length = "60.5"; stock.supplier = " Merchant "; stock.note = ""
        precondition(text(stock.spec) == #"{"material":"6061-T6","shape":{"diameter_mm":25,"kind":"round_bar","length_mm":60.5},"supplier":"Merchant"}"#,
                     "A round bar goes as its diameter and length; a blank note is left out: \(text(stock.spec))")
        stock.shape = "hexagon"
        precondition(stock.problems.contains("Choose the stock's shape."), "A shape the hub does not list is not sent")
        let empty = StockDraft(id: "s1", facts: facts)
        precondition(empty.problems == ["Name the stock's material, such as 6061-T6.", "Choose the stock's shape."],
                     "Nothing is filled in: \(empty.problems)")
        var fixture = FixtureDraft(id: "v1", facts: facts)
        precondition(fixture.problems == ["Choose the kind of workholding.", "Describe the workholding, such as the vise and its jaws."],
                     "A fixture needs a kind and a description")
        fixture.kind = "vise"; fixture.description = "Vise jaw"
        precondition(text(fixture.spec) == #"{"description":"Vise jaw","kind":"vise"}"#, "A fixture goes as typed: \(text(fixture.spec))")
        fixture.kind = "clamps"
        precondition(fixture.spec == nil, "A kind the hub did not list is not sent")

        // Activity reads the new job events as sentences.
        let line = { (record: String) -> Data in Data((#"{"seq":9,"kind":{"type":"job","record":"# + record + "}}").utf8) }
        precondition(LedgerEvent(line: line(#"{"kind":"job_finding_accepted","result":"abcdef0123","finding":"0123456789ab"}"#))?.title
                     == "Accepted finding 01234567 of job result abcdef01", "An acceptance reads as a sentence")
        precondition(LedgerEvent(line: line(#"{"kind":"job_approved","result":"abcdef0123"}"#))?.title == "Approved job result abcdef01 for release",
                     "An approval reads as a sentence")
        precondition(LedgerEvent(line: line(#"{"kind":"job_qualification_recorded","step":2,"key":{"machine":"mill-1"}}"#))?.title
                     == "Recorded qualification step 2 for shop machine mill-1", "A qualification step reads as a sentence")
        precondition(LedgerEvent(line: line(#"{"kind":"job_released","result":"abcdef0123","program":"9876543210"}"#))?.title
                     == "Released job result abcdef01, program 98765432"
                     && LedgerEvent(line: line(#"{"kind":"job_released"}"#))?.category == .evidence, "A release reads as a sentence")
    }

    /// The Jobs section's client calls against the real hub: the shop's tool library and a part
    /// revision as the job fixtures name them, then import, list, show, run, result, recheck and the
    /// setup sheet, a refused import, a re-measure the sheet flags, and a run stopped by its own
    /// cancel token while a read on another client goes on.
    /// Gives the workspace's client and the result that passed.
    static func jobFlow(app: URL, root: URL, fixtures: URL) throws -> (workspace: HarnessClient, result: String) {
        let workspace = HarnessClient(
            executable: app.appendingPathComponent("Contents/MacOS/lsh"),
            root: root.appendingPathComponent("Job data"), tenant: "acme", actor: "mario", shop: "shop"
        )
        let shop = workspace.with(tenant: "shop")
        let records = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-shop-records.json")))
        let write = { (name: String, json: JSON) -> URL in
            let file = root.appendingPathComponent("job-\(name).json")
            try JSONEncoder().encode(json).write(to: file)
            return file
        }
        let revision = try prepareJobShop(workspace: workspace, records: records, fixtures: fixtures, write: write)
        let passingFile = fixtures.appendingPathComponent("job-face-plate.json")
        let passingJob = try JSON.parse(Data(contentsOf: passingFile))
        precondition(passingJob["manifest"]?["revision"]?.string == revision, "The fixture names the revision the hub records")

        let none = JobRow.list(try workspace.jobList().metadata)
        precondition(none.isEmpty, "A new workspace has no jobs")
        let imported = try workspace.jobImport(passingFile)
        precondition(imported.metadata["job"]?.string == "job-face-plate-01" && imported.metadata["machine"]?.string == "mill-1",
                     "Import names the job and its shop machine: \(imported.metadata.prettyText)")
        let twice = try refusal("The same job file cannot be imported twice") { try workspace.jobImport(passingFile) }
        precondition(twice == "Refused: job file is not valid: this version is already imported, as a version of job job-face-plate-01.",
                     "The refusal is the hub's text, word for word: \(twice)")
        let other = try refusal("A job file for another tenant is refused") {
            try workspace.with(tenant: "elsewhere").jobImport(passingFile)
        }
        precondition(other.hasPrefix("Refused:"), "Another tenant's job file is refused by the hub: \(other)")
        _ = try workspace.jobImport(fixtures.appendingPathComponent("job-face-plate-weak-spindle.json"))

        var jobs = JobRow.list(try workspace.jobList().metadata)
        precondition(jobs.map(\.id).sorted() == ["job-face-plate-01", "job-face-plate-weak"]
                     && jobs.allSatisfy { $0.state == "imported" && $0.latestResult == nil && $0.partName == "Plate" },
                     "Both jobs are listed as imported, with their part: \(jobs)")
        let declared = JobDeclaration(metadata: try workspace.jobShow("job-face-plate-01").metadata)
        precondition(declared.machine == "mill-1" && declared.versions.count == 1 && declared.versions[0].latest
                     && declared.results.isEmpty && declared.tools.first?["source"]?.string == "library"
                     && declared.tools.first?["station"]?.int == 1
                     && JobText.of(declared.tools.first?["measured_gauge_length"]) == "75.01 mm"
                     && declared.header.contains { $0.label == "Shop machine" && $0.value == "mill-1" }
                     && declared.operations.first?["strategy_text"]?.string == "Face"
                     && JobText.of(declared.stock["shape"]) == "Box 40 by 30 by 12 mm",
                     "Show gives the declaration in the hub's words: \(declared)")
        let shownAgain = try workspace.jobShow("job-face-plate-01", version: declared.version)
        precondition(shownAgain.metadata["version"]?.string == declared.version, "A version can be named")

        let ran = try workspace.jobRun("job-face-plate-01")
        precondition(ran.checkPassed && ran.metadata["state"]?.string == "clean" && ran.metadata["tool_check"]?.string == "passed",
                     "The sample job runs clean on the real engine: \(ran.metadata.prettyText)")
        guard let passedID = ran.metadata["result"]?.string else { preconditionFailure("A run names its result") }
        let passed = JobResult(metadata: try workspace.jobResult(passedID).metadata)
        precondition(passed.passed && passed.stages.count == 7 && passed.stages.allSatisfy { $0.state == "done" && $0.digest != nil }
                     && passed.findings.isEmpty && passed.toolCheckAtRun.status == "passed" && passed.toolCheckNow.status == "passed"
                     && passed.toolCheckAtRun.tools.first?.expectedStation == 1 && passed.engineCurrent == true
                     && passed.allows("run")?.allowed == true && passed.allows("recheck")?.allowed == true
                     && passed.allows("export") == nil && JobText.of(passed.operations.first?["spindle_speed"]) == "10000 rpm"
                     && JobText.mm(passed.library.first?["stick_out_mm"]) == "35 mm",
                     "The result reads every stage done, the tool check passed and the engine current: \(passed)")

        let weak = try workspace.jobRun("job-face-plate-weak")
        precondition(!weak.checkPassed && weak.metadata["state"]?.string == "findings", "A result with a blocking finding exits 3")
        guard let weakID = weak.metadata["result"]?.string else { preconditionFailure("A run names its result") }
        let failed = JobResult(metadata: try workspace.jobResult(weakID).metadata)
        precondition(!failed.passed && failed.blocking == 1 && failed.stateText == "Findings: 1 blocking"
                     && failed.findings.first?.code == "spindle_power_exceeded" && failed.findings.first?.severity == "blocking"
                     && failed.findings.first?.detail?.contains("exceeds declared spindle max_power_kw") == true
                     && failed.findings.first?.cannotAccept == false,
                     "The finding is the hub's, with its detail: \(failed.findings)")

        precondition(passed.mismatchesText == "0" && passed.disagreementsText == "0",
                     "A run that compared the program counts its mismatches: \(passed.reports)")

        // A job that stops at compile: the stage that stopped carries the hub's reason, the rest are
        // not reached, and the checks that never ran read as dashes.
        guard case .object(var stopping) = passingJob, case .object(var stoppingManifest) = stopping["manifest"] ?? .null,
              case .object(var limits) = stoppingManifest["spindle_limits"] ?? .null else {
            preconditionFailure("The fixture is a wrapped job file with spindle limits")
        }
        stoppingManifest["job_id"] = .string("job-face-plate-stops")
        limits["min_rpm"] = .number(50000)
        stoppingManifest["spindle_limits"] = .object(limits)
        stopping["manifest"] = .object(stoppingManifest)
        _ = try workspace.jobImport(write("stops", .object(stopping)))
        let stoppedRun = try workspace.jobRun("job-face-plate-stops")
        precondition(!stoppedRun.checkPassed && stoppedRun.metadata["state"]?.string == "stopped", "A run that stops is recorded and not passed")
        guard let stoppedID = stoppedRun.metadata["result"]?.string else { preconditionFailure("A run names its result") }
        let stoppedResult = JobResult(metadata: try workspace.jobResult(stoppedID).metadata)
        precondition(stoppedResult.stages.first?.state == "stopped" && stoppedResult.stages.first?.text?.contains("spindle") == true
                     && stoppedResult.stages.dropFirst().allSatisfy { $0.state == "not_reached" && $0.text == nil && $0.digest == nil }
                     && stoppedResult.operations.isEmpty && stoppedResult.mismatchesText == "—" && stoppedResult.disagreementsText == "—",
                     "A stopped result reads as the hub recorded it: \(stoppedResult.stages)")

        // The grid cap and the work cap refuse before the engine runs, in the hub's words.
        guard case .object(var coarse) = passingJob, case .object(var coarseManifest) = coarse["manifest"] ?? .null,
              case .object(var stock) = coarseManifest["stock"] ?? .null else {
            preconditionFailure("The fixture is a wrapped job file with a stock")
        }
        coarseManifest["job_id"] = .string("job-face-plate-grid")
        stock["divisions"] = .array([.number(200), .number(200), .number(200)])
        coarseManifest["stock"] = .object(stock)
        coarse["manifest"] = .object(coarseManifest)
        _ = try workspace.jobImport(write("grid", .object(coarse)))
        let gridCap = try refusal("A grid over the cap is refused") { try workspace.jobRun("job-face-plate-grid") }
        precondition(gridCap.contains("over the cap of 2000000") && gridCap.contains("200 by 200 by 200"), "The grid cap refusal: \(gridCap)")
        guard case .object(var fine) = passingJob, case .object(var fineManifest) = fine["manifest"] ?? .null,
              case .array(var operations) = fineManifest["operations"] ?? .null, case .object(var face) = operations.first ?? .null,
              case .object(var strategy) = face["strategy"] ?? .null else {
            preconditionFailure("The fixture is a wrapped job file with a face operation")
        }
        fineManifest["job_id"] = .string("job-face-plate-fine")
        strategy["stepover_mm"] = .number(0.00001)
        face["strategy"] = .object(strategy)
        operations[0] = .object(face)
        fineManifest["operations"] = .array(operations)
        fine["manifest"] = .object(fineManifest)
        _ = try workspace.jobImport(write("fine", .object(fine)))
        let workCap = try refusal("A job too large to plan is refused on the work cap") { try workspace.jobRun("job-face-plate-fine") }
        precondition(workCap.contains("Work estimate") && workCap.contains("Nothing was run"), "The work cap refusal: \(workCap)")

        let rechecked = try workspace.jobRecheck(passedID)
        precondition(rechecked.checkPassed && rechecked.metadata["agreed"]?.bool == true && rechecked.metadata["engine_changed"]?.bool == false,
                     "A recheck under the same engine agrees")
        let withRecheck = JobResult(metadata: try workspace.jobResult(passedID).metadata)
        precondition(withRecheck.rechecks.first?["agreed"]?.bool == true, "The result lists its recheck")
        let unknown = try refusal("An unknown job cannot be run") { try workspace.jobRun("no-such-job") }
        precondition(unknown.contains("no-such-job"), "The refusal names the job: \(unknown)")
        jobs = JobRow.list(try workspace.jobList().metadata)
        precondition(jobs.first { $0.id == "job-face-plate-01" }?.state == "clean"
                     && jobs.first { $0.id == "job-face-plate-weak" }?.latestResult?.blocking == 1,
                     "The list shows each job's latest result in the hub's words: \(jobs)")

        // The setup sheet of the clean result, built by the hub and read through the client. There
        // is no export yet, so it is the live sheet, marked not released.
        let sheetReply = try workspace.jobSetupSheet(passedID)
        let sheet = JobSetupSheet(metadata: sheetReply.metadata, findings: sheetReply.findings)
        precondition(sheetReply.ok && !sheet.released && sheet.releaseText == "Not released: do not run"
                     && sheet.result == passedID && sheet.job == "job-face-plate-01"
                     && sheet.header.contains { $0.label == "Release" && $0.value == "Not released: do not run" }
                     && sheet.stockRows.contains { $0.label == "Size" && $0.value == "40 by 30 by 12 mm" }
                     && sheet.stockRows.contains { $0.label == "Cutting material" && $0.value == "6061-T6" }
                     && sheet.workZeroRows.contains { $0.label == "Planned origin" && $0.value == "X 0 Y 0 Z 0 mm, in the machine's frame, where the gauge line is at X 0 Y 0 Z 90 mm when every axis reads 0" }
                     && sheet.workZeroRows.contains { $0.label == "Controller register" && $0.value == "G54 X 0 Y 0 Z -90 mm" }
                     && sheet.workZeroRule.hasPrefix("Probe G54")
                     && sheet.fixtures.map(\.id) == ["vise-jaw-front", "vise-jaw-rear"]
                     && sheet.fixtures.first?.minText == "X -5 Y -12 Z -5 mm"
                     && sheet.tools.count == 1 && sheet.tools[0].station == "T1" && sheet.tools[0].id == "em10-a"
                     && sheet.tools[0].holder == "bt30-er" && sheet.tools[0].stickOut == "35 mm"
                     && sheet.tools[0].declaredGauge == "75 mm" && sheet.tools[0].measuredAtRun == "75.01 mm (measurement 1)"
                     && sheet.tools[0].statusAtRun == "In service" && sheet.tools[0].changed == false
                     && sheet.operations.count == 1 && sheet.operations[0].id == "op1-face-top" && sheet.operations[0].station == "T1"
                     && sheet.operations[0].settings.contains { $0.label == "Step-down" && $0.value == "1 mm in 2 passes (at most 1 mm)" }
                     && sheet.atTheMachine.count == 6
                     && sheet.atTheMachine.contains("Each tool's length offset is in the controller: H1 is 75.01 mm, for em10-a.")
                     && sheet.tools[0].lengthComp == "G43 H1" && sheet.tools[0].diameterAtRun == "9.995 mm"
                     && sheet.header.contains { $0.label == "Safe retract height" && $0.value.hasPrefix("Machine Z 118 mm") }
                     && sheet.footer.contains { $0.label == "Result" && $0.value == passedID }
                     && sheet.sheetDigest.count == 64 && sheet.findings.isEmpty,
                     "The setup sheet is the hub's, worded and numbered by it: \(sheetReply.metadata.prettyText)")
        // The toolpath of the clean result, read through the client from the stored plan.
        let toolpathReply = try workspace.jobToolpath(passedID)
        let toolpath = JobToolpath(metadata: toolpathReply.metadata)
        precondition(toolpathReply.ok && toolpath.planned && toolpath.operations.map(\.id) == ["op1-face-top"]
                     && toolpath.operations[0].cutterDiameter == 10 && !toolpath.moves.isEmpty
                     && toolpath.moves.contains { $0.kind == .rapid } && toolpath.moves.contains { $0.kind == .feed }
                     && toolpath.stockOuter == JobToolpath.Box(min: .init(x: 0, y: 0, z: 0), max: .init(x: 40, y: 30, z: 12))
                     && toolpath.fixtures.map(\.id) == ["vise-jaw-front", "vise-jaw-rear"] && toolpath.findings.isEmpty
                     && toolpath.totalTime > 0 && toolpath.move(at: toolpath.totalTime / 2) != nil,
                     "The toolpath of the sample job is the hub's: \(toolpathReply.summary)")
        let sheetAgain = JobSetupSheet(metadata: try workspace.jobSetupSheet(passedID).metadata)
        precondition(sheetAgain.sheetDigest == sheet.sheetDigest, "The same inputs give the same sheet digest")
        let noSheet = try refusal("A setup sheet of an unknown result is refused") {
            try workspace.jobSetupSheet(String(repeating: "0", count: 64))
        }
        precondition(noSheet.hasPrefix("Refused:") && noSheet.contains("job result"), "The refusal is the hub's: \(noSheet)")

        // A run that takes seconds, stopped by its own token, records nothing. A read on the
        // workspace client meanwhile shares no token, so it is not stopped.
        guard case .object(var slow) = passingJob, case .object(var manifest) = slow["manifest"] ?? .null else {
            preconditionFailure("The fixture is a wrapped job file")
        }
        manifest["job_id"] = .string("job-face-plate-slow")
        manifest["verification_subdivisions"] = .number(1024)
        if case .object(var stock) = manifest["stock"] {
            stock["divisions"] = .array([.number(64), .number(48), .number(24)])
            stock["refinement"] = .null
            manifest["stock"] = .object(stock)
        }
        if case .array(var ops) = manifest["operations"], !ops.isEmpty,
           case .object(var op0) = ops[0],
           case .object(var strategy) = op0["strategy"] {
            strategy["max_stepdown_mm"] = .number(0.2)
            strategy["stepover_mm"] = .number(1.0)
            op0["strategy"] = .object(strategy)
            ops[0] = .object(op0)
            manifest["operations"] = .array(ops)
        }
        slow["manifest"] = .object(manifest)
        _ = try workspace.jobImport(write("slow", .object(slow)))
        let token = ProcessCancelToken()
        let runner = workspace.withOwnCancelToken(token)
        precondition(workspace.cancelToken == nil && runner.cancelToken === token, "Only the run's client holds the token")
        let outcome = OutcomeBox()
        let finished = DispatchSemaphore(value: 0)
        // A thread, not a dispatch queue: on Linux a program started from a queue's thread ignores being stopped.
        Thread.detachNewThread {
            do {
                _ = try runner.jobRun("job-face-plate-slow")
                outcome.set("finished")
            } catch HarnessError.cancelled {
                outcome.set("cancelled")
            } catch {
                outcome.set("failed: \(error.localizedDescription)")
            }
            finished.signal()
        }
        Thread.sleep(forTimeInterval: 1.0)
        precondition(outcome.get() == nil, "The slow run should still be running after a second")
        let during = JobRow.list(try workspace.jobList().metadata)
        precondition(during.count == 6 && outcome.get() == nil, "A read on another client works while the run goes on")
        token.cancel()
        finished.wait()
        precondition(outcome.get() == "cancelled", "Stop ends the run: \(outcome.get() ?? "nothing")")
        let stopped = JobDeclaration(metadata: try workspace.jobShow("job-face-plate-slow").metadata)
        precondition(stopped.results.isEmpty, "A stopped run records nothing")
        let after = try workspace.jobList()
        precondition(after.ok, "The workspace client still works after the run was stopped")

        // Measured again: the sheet keeps the length the program was verified with, shows the new
        // one beside it and says the tool changed since the run.
        _ = try shop.measureTool("em10-a", ToolMeasureDraft(gauge: "75.03", diameter: "9.995", method: "presetter", instrument: "presetter PS-1"))
        let remeasured = try workspace.jobSetupSheet(passedID)
        let changedSheet = JobSetupSheet(metadata: remeasured.metadata, findings: remeasured.findings)
        precondition(changedSheet.tools.first?.measuredAtRun == "75.01 mm (measurement 1)"
                     && changedSheet.tools.first?.measuredNow == "75.03 mm (measurement 2)"
                     && changedSheet.tools.first?.changed == true && changedSheet.toolsChanged
                     && changedSheet.tools.first?.changedText == "Changed since the run: em10-a was measured again. Run the job again before it is released."
                     && changedSheet.findings.count == 1 && changedSheet.sheetDigest != sheet.sheetDigest,
                     "A re-measure is flagged on the sheet in the hub's words: \(remeasured.metadata.prettyText)")

        let replayed = try workspace.verify()
        let shopReplayed = try shop.verify()
        precondition(replayed.ok && shopReplayed.ok, "Both logs replay with the job records")
        return (workspace, passedID)
    }

    /// The shop machine, the em10-a tool loaded and measured, and part plate with the revision the
    /// job fixtures name: what the job fixtures and the job editor need. Gives the revision.
    static func prepareJobShop(workspace: HarnessClient, records: JSON, fixtures: URL,
                               write: (String, JSON) throws -> URL) throws -> String {
        let shop = workspace.with(tenant: "shop")
        _ = try shop.declareMachineProfile(write("mill", .object([
            "name": .string("mill-1"), "travel_mm": .array([.number(400), .number(300), .number(300)]),
            "materials": .array([.string("6061-T6")]),
            "tools": .array([.object(["diameter_mm": .number(10), "reach_mm": .number(30)])])
        ])))
        _ = try shop.command(["tooling", "define-cutter"], positionals: ["em10", try write("em10", records["cutter"] ?? .null).path])
        _ = try shop.command(["tooling", "define-holder"], positionals: ["bt30-er", try write("bt30", records["holder"] ?? .null).path])
        _ = try shop.assembleTool("em10-a", spec: try write("em10-a", records["assembly"] ?? .null))
        _ = try shop.command(["tooling", "declare-capacity"], positionals: ["mill-1", try write("capacity", .object([
            "changer": .string("automatic"), "stations": .number(6), "spindle_interface": .string("BT30")
        ])).path])
        _ = try shop.loadTool("em10-a", machine: "mill-1", station: 1)
        let measured = records["measurement"] ?? .null
        _ = try shop.measureTool("em10-a", ToolMeasureDraft(
            gauge: Format.exact(measured["gauge_length_mm"]?.double ?? 0), diameter: Format.exact(measured["diameter_mm"]?.double ?? 0),
            method: measured["method"]?.string ?? "", instrument: measured["instrument"]?.string ?? ""))

        try workspace.createPart("plate", name: "Plate")
        let geometry = try workspace.addArtifact(fixtures.appendingPathComponent("job-plate-geometry.txt"), mediaType: "text/plain")
        let revision = try workspace.createRevision(part: "plate", artifacts: ["geometry": geometry], material: "6061-T6", quantity: 1)
        return revision
    }

    /// How the app reads the job editor's answer: sections, fields grouped by row, list forms with
    /// their rows, and each finding against its section, item and field. No rule lives in the app.
    static func jobEditorModelRules() throws {
        let reply = try Reply(json: try JSON.parse(Data("""
        {"ok": true, "summary": "New job draft: 2 problems to fix before the job can be recorded.", "metadata":
        {"words": {"title": "New version of job j1", "optional": "optional", "choose": "Choose…", "waiting": "Waiting.", "checking": "Asking."},
         "draft": {"format": "lightspeed-job-draft-1", "from": {"job": "j1", "version": "abc"}, "values": {"job_id": "j1"},
                   "fixtures": [], "tools": [{"values": {"assembly": "em10-a"}, "rows": [["35", "8"]]}], "operations": []},
         "sections": [
          {"key": "work_offset", "title": "Work offset", "fields": [
            {"key": "work_coordinate_code", "label": "Work offset", "kind": "choice", "required": true,
             "choices": [{"value": "G54", "title": "G54"}]},
            {"key": "refine", "label": "Refine", "kind": "toggle", "required": false, "on": "true", "off": "false"},
            {"key": "origin_x", "label": "X", "kind": "number", "required": true, "row": "Origin", "unit": "mm"},
            {"key": "origin_y", "label": "Y", "kind": "number", "required": true, "row": "Origin", "unit": "mm"}]},
          {"key": "tools", "title": "Tools", "list": {"add_title": "Add tool", "remove_title": "Remove tool", "max": 8,
            "empty": "No tools yet.", "items": [{"title": "Tool 1", "fields": [], "rows": {"key": "sections",
              "title": "Structural sections", "add_title": "Add section",
              "columns": [{"key": "length", "label": "Length", "unit": "mm"}], "max": 16}}]}}],
         "findings": [
          {"section": "work_offset", "field": "origin_x", "text": "Origin X is not a number."},
          {"section": "tools", "item": 0, "field": "rows", "text": "A section is too short."}],
         "notes": [], "ready": false, "ready_text": "2 problems to fix before the job can be recorded.",
         "compiled": null, "record_title": "Record job j1", "job": "j1"}}
        """.utf8)), exitCode: 0)
        let answer = JobEditorAnswer(reply: reply)
        precondition(answer.sections.map { $0.key } == ["work_offset", "tools"] && !answer.ready && answer.recordTitle == "Record job j1",
                     "The sections and the record word are the hub's")
        let groups = JobEditorField.groups(answer.sections[0].fields)
        precondition(groups.map { $0.row } == [nil, nil, "Origin"] && groups[2].fields.map { $0.key } == ["origin_x", "origin_y"],
                     "Neighbours on one row are grouped under the row's name")
        func rowField(_ key: String, _ label: String, _ help: String?) -> JobEditorField {
            JobEditorField(json: .object(["key": .string(key), "label": .string(label), "kind": .string("number"),
                                          "help": help.map(JSON.string) ?? .null]))!
        }
        precondition(JobEditorField.rowHelp([rowField("a", "X", "Same."), rowField("b", "Y", "Same.")]) == ["Same."]
                     && JobEditorField.rowHelp([rowField("a", "From", "One."), rowField("b", "To", nil), rowField("c", "Rate", "Two.")])
                        == ["From: One.", "Rate: Two."]
                     && JobEditorField.rowHelp([rowField("a", "X", "Same."), rowField("b", "Y", nil)]) == ["X: Same."],
                     "A row's help is shown once under it when its fields share it, else per field with its label")
        precondition(Format.counted(1, "version") == "1 version" && Format.counted(2, "version") == "2 versions"
                     && Format.counted(0, "part") == "0 parts" && Format.counted(1, "body", plural: "bodies") == "1 body"
                     && Format.counted(3, "body", plural: "bodies") == "3 bodies", "A count reads singular for one")
        let toggle = answer.sections[0].fields[1]
        precondition(toggle.on == "true" && toggle.off == "false" && answer.words.title == "New version of job j1"
                     && answer.words.optional == "optional" && answer.words.choose == "Choose…" && answer.words.checking == "Asking.",
                     "A toggle's values and the editor's own words are the hub's")
        precondition(answer.findings("work_offset", field: "origin_x") == ["Origin X is not a number."]
                     && answer.findings("work_offset", field: "origin_y").isEmpty
                     && answer.findings("tools", item: 0, field: "rows") == ["A section is too short."]
                     && answer.count("tools") == 1, "Each finding shows against its own field")
        let rows = answer.sections[1].list?.items.first?.rows
        precondition(rows?.columns.map { $0.key } == ["length"] && rows?.max == 16 && answer.sections[1].list?.max == 8, "The list form is the hub's")
        guard var draft = answer.draft else { preconditionFailure("The hub's draft is read") }
        precondition(draft.items("tools").first?.rows == [["35", "8"]] && Set(draft.lists.keys) == ["fixtures", "tools", "operations"],
                     "Every list of the hub's draft is read, with a tool's rows as typed")
        draft.values["job_id"] = "j2"
        draft.setItems("operations", draft.items("operations") + [JobEditorItem(values: ["id": "op1"])])
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let text = (try? encoder.encode(draft.json)).map { String(decoding: $0, as: UTF8.self) } ?? ""
        precondition(text == #"{"fixtures":[],"format":"lightspeed-job-draft-1","from":{"job":"j1","version":"abc"},"#
                     + #""operations":[{"rows":[],"values":{"id":"op1"}}],"#
                     + #""tools":[{"rows":[["35","8"]],"values":{"assembly":"em10-a"}}],"values":{"job_id":"j2"}}"#,
                     "The draft goes back as typed, every value text, with what else the hub put in it: \(text)")

        // A list the hub adds later is read and sent back like the others.
        let probes = JobEditorDraft(json: try JSON.parse(Data(#"{"format": "f", "values": {}, "probes": [{"values": {"a": "1"}}]}"#.utf8)))
        precondition(probes?.items("probes").first?.values == ["a": "1"], "Which sections are lists is the hub's")

        // Each item keeps its own form and problems after another is removed, until the hub answers again.
        let twoTools = try JSON.parse(Data("""
        {"ok": true, "summary": "s", "metadata": {"draft": {"format": "f", "values": {},
          "tools": [{"values": {"assembly": "a"}}, {"values": {"assembly": "b"}}]},
         "sections": [{"key": "tools", "title": "Tools", "list": {"add_title": "Add", "remove_title": "Remove", "max": 8, "empty": "",
           "items": [{"title": "Tool 1: a", "fields": []}, {"title": "Tool 2: b", "fields": []}]}}],
         "findings": [{"section": "tools", "item": 1, "field": "station", "text": "b's problem"}],
         "ready": true, "ready_text": "Ready", "record_title": "Record"}}
        """.utf8))
        let listed = JobEditorAnswer(reply: try Reply(json: twoTools, exitCode: 0))
        guard let answered = listed.draft else { preconditionFailure("The hub's draft is read") }
        var edited = answered
        let second = answered.items("tools")[1]
        edited.setItems("tools", [second])
        let placed = listed.itemForm("tools", id: second.id, answered: answered)
        precondition(placed?.index == 1 && placed?.form.title == "Tool 2: b"
                     && listed.findings("tools", item: placed?.index, field: "station") == ["b's problem"],
                     "After tool 1 is removed, tool b keeps its own form and problems")
        edited.setItems("tools", [second, JobEditorItem()])
        precondition(listed.itemForm("tools", id: edited.items("tools")[1].id, answered: answered) == nil,
                     "An item the hub has not read has no form yet")

        // Record is offered only for the draft the hub answered ready, as it stands now, with the
        // workspace and the shop as they were when the hub answered, and no check going or failed.
        let shown = JobEditorCheck(answered: answered, answeredSeqs: [4, 7])
        precondition(shown.recordable(listed, draft: answered, seqs: [4, 7], checking: false, failed: false),
                     "A ready answer for the draft shown offers Record")
        precondition(!shown.recordable(listed, draft: edited, seqs: [4, 7], checking: false, failed: false),
                     "Not after a change the hub has not answered")
        precondition(!shown.recordable(listed, draft: answered, seqs: [5, 7], checking: false, failed: false)
                     && !shown.recordable(listed, draft: answered, seqs: [4, 8], checking: false, failed: false),
                     "Not after the workspace or the shop changed")
        precondition(!shown.recordable(listed, draft: answered, seqs: [4, 7], checking: true, failed: false)
                     && !shown.recordable(listed, draft: answered, seqs: [4, 7], checking: false, failed: true),
                     "Not while a check is going, nor after a check failed")
        precondition(!JobEditorCheck().recordable(listed, draft: answered, seqs: [4, 7], checking: false, failed: false),
                     "Not after a refused Record, which forgets the answer until the hub answers again")
        precondition(!shown.recordable(answer, draft: answered, seqs: [4, 7], checking: false, failed: false),
                     "Not when the hub's answer is not ready")
        precondition(shown.showsAnswer(answered, seqs: [4, 7], failed: false)
                     && !shown.showsAnswer(edited, seqs: [4, 7], failed: false)
                     && !shown.showsAnswer(answered, seqs: [5, 7], failed: false)
                     && !shown.showsAnswer(answered, seqs: [4, 7], failed: true),
                     "The ready words show only for the draft and log the hub answered, with no failed check since")
    }

    /// The job editor through the client calls the editor sheet makes, against the packaged `lsh`:
    /// the empty draft, a job made from nothing to ready, recorded through import and run clean, a
    /// refused record that writes nothing, and the next version filled from the stored one.
    static func jobEditorFlow(app: URL, root: URL, fixtures: URL) throws {
        let workspace = HarnessClient(
            executable: app.appendingPathComponent("Contents/MacOS/lsh"),
            root: root.appendingPathComponent("Editor data"), tenant: "acme", actor: "mario", shop: "shop"
        )
        let records = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-shop-records.json")))
        let write = { (name: String, json: JSON) -> URL in
            let file = root.appendingPathComponent("editor-\(name).json")
            try JSONEncoder().encode(json).write(to: file)
            return file
        }
        let revision = try prepareJobShop(workspace: workspace, records: records, fixtures: fixtures, write: write)
        let shop = workspace.with(tenant: "shop")
        let shopRecords = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-release-records.json")))
        for (id, spec) in shopRecords["stock"]?.object ?? [:] { _ = try shop.jobDeclareStock(id, spec: try write(id, spec)) }
        for (id, spec) in shopRecords["fixtures"]?.object ?? [:] { _ = try shop.jobDeclareFixture(id, spec: try write(id, spec)) }

        // Nothing imported for the machine yet: the hub says so against the setup field.
        let empty = JobEditorAnswer(reply: try workspace.jobDraft(nil))
        precondition(empty.sections.map(\.key) == ["job", "machine", "work_offset", "stock", "target", "fixtures", "tools", "operations"],
                     "The empty draft has every section, in the hub's order: \(empty.sections.map(\.key))")
        precondition(!empty.ready && !empty.findings.isEmpty
                     && empty.draft?.values == ["origin_x": "0", "origin_y": "0", "origin_z": "0", "x_axis_x": "1", "x_axis_y": "0", "x_axis_z": "0",
                                                "z_axis_x": "0", "z_axis_y": "0", "z_axis_z": "1", "corner_x": "0", "corner_y": "0", "corner_z": "0"],
                     "A new job starts with only the hub's work offset and stock corner filled, and nothing is ready: \(String(describing: empty.draft?.values))")

        // The first job on the machine is imported once; its setup and cutting data are then offered.
        _ = try workspace.jobImport(fixtures.appendingPathComponent("job-face-plate.json"))
        func values(_ pairs: [(String, String)]) -> [String: String] { Dictionary(uniqueKeysWithValues: pairs) }
        guard var draft = empty.draft else { preconditionFailure("The hub echoes the draft") }
        draft.values = values([
            ("job_id", "job-plate-editor"), ("part", "plate"), ("revision", revision), ("machine", "mill-1"),
            ("work_coordinate_code", "G54"), ("origin_x", "0"), ("origin_y", "0"), ("origin_z", "0"),
            ("x_axis_x", "1"), ("x_axis_y", "0"), ("x_axis_z", "0"), ("z_axis_x", "0"), ("z_axis_y", "0"), ("z_axis_z", "1"),
            ("home_x", "0"), ("home_y", "0"), ("home_z", "35"),
            ("stock", "stock-al6061-40x30x12"), ("corner_x", "0"), ("corner_y", "0"), ("corner_z", "0"), ("inner_margin", "0"),
            ("divisions_x", "16"), ("divisions_y", "12"), ("divisions_z", "6"), ("refine", "true"), ("band", "0.16"), ("max_cell", "0.08"),
            ("verification_subdivisions", "32"),
            ("inner_min_x", "0"), ("inner_min_y", "0"), ("inner_min_z", "0"), ("inner_max_x", "40"), ("inner_max_y", "30"), ("inner_max_z", "9.92"),
            ("outer_min_x", "0"), ("outer_min_y", "0"), ("outer_min_z", "0"), ("outer_max_x", "40"), ("outer_max_y", "30"), ("outer_max_z", "10.08"),
            ("check_leftover", "true"),
        ])
        draft.setItems("fixtures", [
            JobEditorItem(values: values([("record", "vise-jaw-front"), ("frame", "part"), ("min_x", "-5"), ("min_y", "-12"), ("min_z", "-5"),
                                          ("max_x", "45"), ("max_y", "0"), ("max_z", "7"), ("allow_stock_contact", "true")])),
            JobEditorItem(values: values([("record", "vise-jaw-rear"), ("frame", "part"), ("min_x", "-5"), ("min_y", "30"), ("min_z", "-5"),
                                          ("max_x", "45"), ("max_y", "42"), ("max_z", "7"), ("allow_stock_contact", "true")])),
        ])
        draft.setItems("tools", [JobEditorItem(values: values([("assembly", "em10-a"), ("station", "1")]), rows: [["35", "8", "600", "0.22"]])])
        draft.setItems("operations", [JobEditorItem(values: values([
            ("id", "op1-face-top"), ("tool", "em10-a"), ("kind", "face"), ("source", "maker_data"), ("spindle_rpm", "10000"),
            ("feed", "1200"), ("plunge_feed", "300"), ("max_deflection", "0.02"), ("top_z", "12"), ("retract_z", "14"),
            ("clearance_z", "20"), ("min_x", "0"), ("min_y", "0"), ("max_x", "40"), ("max_y", "30"), ("bottom_z", "10"),
            ("max_stepdown", "1"), ("stepover", "5"), ("overhang", "6"),
        ]))])
        let choosing = JobEditorAnswer(reply: try workspace.jobDraft(write("choosing", draft.json)))
        let setupField = choosing.sections.first { $0.key == "machine" }?.fields.first { $0.key == "setup" }
        let materialField = choosing.sections.first { $0.key == "stock" }?.fields.first { $0.key == "material" }
        precondition(setupField?.choices.count == 1 && materialField?.choices.map(\.value).first == "none"
                     && materialField?.choices.count == 2 && !choosing.findings("machine", field: "setup").isEmpty,
                     "The hub offers the setup and cutting data of the imported version, and asks for a setup")

        // Before it is ready, Record is refused in the hub's words and nothing is recorded.
        let notReady = try refusalInFull("A draft that is not ready is refused") {
            try workspace.jobDraftRecord(write("not-ready", draft.json))
        }
        precondition(notReady.summary.contains("The draft is not ready to record, so nothing was recorded.")
                     && notReady.findings.count == choosing.findings.count,
                     "The refusal says why, with every problem: \(notReady)")
        let listed = JobRow.list(try workspace.jobList().metadata)
        precondition(listed.count == 1, "A refused record writes nothing")

        draft.values["setup"] = setupField?.choices.first?.value ?? ""
        draft.values["material"] = materialField?.choices.last?.value ?? ""
        let ready = JobEditorAnswer(reply: try workspace.jobDraft(write("ready", draft.json)))
        precondition(ready.ready && ready.findings.isEmpty && ready.compiled == true && ready.recordTitle == "Record job job-plate-editor",
                     "The draft is ready, checked as import checks it and compiled: \(ready.findings)")
        let recorded = try workspace.jobDraftRecord(write("record", draft.json))
        precondition(recorded.metadata["job"]?.string == "job-plate-editor" && recorded.metadata["machine"]?.string == "mill-1",
                     "Record imports the job: \(recorded.metadata.prettyText)")
        let twice = try refusalInFull("The same draft is refused the second time") {
            try workspace.jobDraftRecord(write("again", draft.json))
        }
        precondition(twice.findings.contains { $0.contains("nothing has changed") }, "A draft that changes nothing is refused: \(twice)")
        let ran = try workspace.jobRun("job-plate-editor")
        precondition(ran.checkPassed && ran.metadata["state"]?.string == "clean",
                     "The job made in the editor runs clean on the real engine: \(ran.metadata.prettyText)")

        // New version: the editor is filled from the stored version; change one number and record it.
        let from = JobEditorAnswer(reply: try workspace.jobDraftFrom("job-plate-editor"))
        guard var next = from.draft else { preconditionFailure("The hub fills the draft from the stored version") }
        precondition(next.values == draft.values && next.lists == draft.lists && next.rest["from"]?["job"]?.string == "job-plate-editor"
                     && from.notes.contains { $0.hasPrefix("Filled from version 1 of job job-plate-editor.") },
                     "The stored version reads back as the draft that made it, naming the version: \(from.notes)")
        var operations = next.items("operations")
        operations[0].values["spindle_rpm"] = "9000"
        next.setItems("operations", operations)
        let nextAnswer = JobEditorAnswer(reply: try workspace.jobDraft(write("next", next.json)))
        precondition(nextAnswer.ready && nextAnswer.recordTitle == "Record version 2 of job job-plate-editor"
                     && nextAnswer.notes == from.notes && nextAnswer.words.title == "New version of job job-plate-editor",
                     "The next version is ready, and the hub's notes and title stay after the change: \(nextAnswer.findings)")
        _ = try workspace.jobDraftRecord(write("next-record", next.json))
        let shown = JobDeclaration(metadata: try workspace.jobShow("job-plate-editor").metadata)
        precondition(shown.versions.count == 2, "The editor recorded the second version")
        let replayed = try workspace.verify()
        precondition(replayed.ok, "The log replays with the jobs the editor recorded")
    }

    /// How the app reads the machine setup form's answer with the editor's model: a field's fill,
    /// facts and action, a section's own rows, and the draft's rows sent back as typed.
    static func setupModelRules() throws {
        let reply = try Reply(json: try JSON.parse(Data("""
        {"ok": true, "summary": "Setup s1: 1 problem.", "metadata":
        {"words": {"title": "Declare a machine setup", "optional": "optional", "choose": "Choose…", "waiting": "W.", "checking": "Asking."},
         "draft": {"format": "lightspeed-setup-draft-1", "from": null, "values": {"machine": "mill-1"}, "nose": []},
         "sections": [
          {"key": "axes", "title": "Axes", "facts": [{"label": "Tool axis", "value": "+Z"}], "fields": [
            {"key": "x_margin", "label": "Margin", "kind": "number", "required": true, "row": "X axis", "unit": "mm",
             "fill": {"value": "0", "from": "The template's default"},
             "facts": [{"label": "Machine", "value": "declares 400 mm of X travel"}]},
            {"key": "setup", "label": "Setup", "kind": "choice", "required": true, "choices": [],
             "action": {"kind": "declare_setup", "title": "Declare setup…", "machine": "mill-1"}}]},
          {"key": "nose", "title": "Spindle nose outline", "rows": {"key": "nose", "title": "Points", "add_title": "Add point",
            "columns": [{"key": "z", "label": "Height", "unit": "mm"}, {"key": "radius", "label": "Radius", "unit": "mm"}], "max": 64}}],
         "findings": [{"section": "nose", "field": "rows", "text": "The spindle nose outline needs at least 2 points."}],
         "notes": [], "ready": false, "ready_text": "1 problem.", "record_title": "Declare the setup", "declare": null}}
        """.utf8)), exitCode: 0)
        let answer = JobEditorAnswer(reply: reply)
        let margin = answer.sections[0].fields[0]
        precondition(margin.fill?.value == "0" && margin.fill?.from == "The template's default"
                     && margin.facts.first?.value == "declares 400 mm of X travel", "A field's fill and facts are the hub's")
        let action = answer.sections[0].fields[1].action
        precondition(action?.kind == "declare_setup" && action?.title == "Declare setup…" && action?.machine == "mill-1",
                     "A field's action is the hub's")
        precondition(action.flatMap(JobEditorActionTarget.init) == .setup(machine: "mill-1")
                     && JobEditorAction(json: .object(["kind": .string("declare_stock"), "title": .string("S")])).flatMap(JobEditorActionTarget.init) == .stock
                     && JobEditorAction(json: .object(["kind": .string("unknown"), "title": .string("U")])).flatMap(JobEditorActionTarget.init) == nil,
                     "The editor opens a sheet only for an action it knows")
        let rows = answer.sections[1].rows
        precondition(rows?.key == "nose" && rows?.columns.map(\.key) == ["z", "radius"] && rows?.max == 64
                     && answer.findings("nose", field: "rows").count == 1 && answer.recordTitle == "Declare the setup",
                     "A section's own rows and their problems are the hub's")
        guard var draft = answer.draft else { preconditionFailure("The hub's draft is read") }
        precondition(draft.sectionRows("nose").isEmpty && draft.items("nose").isEmpty, "An empty nose reads as nothing typed")
        draft.rows["nose"] = [["0", "24"], ["20", "24"]]
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let text = (try? encoder.encode(draft.json)).map { String(decoding: $0, as: UTF8.self) } ?? ""
        precondition(text == #"{"format":"lightspeed-setup-draft-1","from":null,"nose":[["0","24"],["20","24"]],"values":{"machine":"mill-1"}}"#,
                     "The nose rows go back as typed, not as list items: \(text)")
        let reread = JobEditorDraft(json: try JSON.parse(Data(text.utf8)))
        precondition(reread?.sectionRows("nose") == [["0", "24"], ["20", "24"]] && reread?.lists["nose"] == nil,
                     "Rows the hub echoes read back as rows")
    }

    /// Machine setups through the client calls the setup sheet and the editor's sheets make, against
    /// the packaged `lsh`: the empty form, a refused declare that writes nothing, the sample's values
    /// declared, the same id refused word for word, and a first job made in the editor from an empty
    /// shop (the setup, stock and fixtures declared as the sheets declare them), recorded and run clean.
    static func setupFlow(app: URL, root: URL, fixtures: URL) throws {
        let workspace = HarnessClient(
            executable: app.appendingPathComponent("Contents/MacOS/lsh"),
            root: root.appendingPathComponent("Setup data"), tenant: "acme", actor: "mario", shop: "shop"
        )
        let records = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-shop-records.json")))
        let write = { (name: String, json: JSON) -> URL in
            let file = root.appendingPathComponent("setup-\(name).json")
            try JSONEncoder().encode(json).write(to: file)
            return file
        }
        let revision = try prepareJobShop(workspace: workspace, records: records, fixtures: fixtures, write: write)
        let shop = workspace.with(tenant: "shop")

        // The empty form, from the hub, as the sheet first asks for it.
        let empty = JobEditorAnswer(reply: try shop.jobSetupForm(nil))
        precondition(empty.sections.map(\.key) == ["setup", "profile", "axes", "spindle", "nose", "controller"]
                     && !empty.ready && empty.words.title == "Declare a machine setup"
                     && empty.sections.first { $0.key == "nose" }?.rows?.key == "nose",
                     "The empty setup form has every section, in the hub's order: \(empty.sections.map(\.key))")

        // The sample job's machine fields, typed as a person types them.
        guard var draft = empty.draft else { preconditionFailure("The hub echoes the setup draft") }
        draft.values = [
            "machine": "mill-1", "profile_id": "mill-3x-v1", "profile_version": "1.0.0",
            "x_min": "-150", "x_max": "150", "x_margin": "2", "x_rate": "6000", "x_accel": "500",
            "y_min": "-150", "y_max": "150", "y_margin": "2", "y_rate": "6000", "y_accel": "500",
            "z_min": "-120", "z_max": "120", "z_margin": "2", "z_rate": "4000", "z_accel": "400",
            "min_rpm": "1000", "max_rpm": "18000", "max_power_kw": "3.5", "max_torque_nm": "4.5",
            "gauge_x": "0", "gauge_y": "0", "gauge_z": "90",
        ]
        // Without the nose outline it is not ready: the refused declare writes nothing.
        let before = try shop.verify()
        let refused = try refusalInFull("A setup that is not ready is refused") {
            try shop.jobDeclareSetup(write("not-ready", draft.json))
        }
        precondition(refused.summary.contains("The setup is not ready to declare, so nothing was declared.")
                     && refused.findings.contains("The spindle nose outline needs at least 2 points."),
                     "The refusal says why: \(refused)")
        let after = try shop.verify()
        precondition(after.eventCount == before.eventCount, "A refused declare writes nothing")

        draft.rows["nose"] = [["0", "24"], ["20", "24"]]
        let ready = JobEditorAnswer(reply: try shop.jobSetupForm(write("ready", draft.json)))
        precondition(ready.ready && ready.findings.isEmpty && ready.recordTitle == "Declare setup mill-1-setup-1",
                     "The sample's values are ready, under the id the hub fills: \(ready.findings)")
        let declared = try shop.jobDeclareSetup(write("declare", draft.json))
        precondition(declared.summary == "Declared machine setup mill-1-setup-1: mill-3x-v1 version 1.0.0, iso-rs274-g54 post 0.2.0.",
                     "The setup is declared: \(declared.summary)")
        draft.values["setup_id"] = "mill-1-setup-1"
        let again = try refusalInFull("The same id is refused") {
            try shop.jobDeclareSetup(write("again", draft.json))
        }
        precondition(again.findings == ["Setup mill-1-setup-1 is already declared; a changed setup needs a new id."],
                     "The same id is refused word for word: \(again)")
        let listed = MachineSetupRow.list(try shop.jobShopRecords().metadata)
        precondition(listed.map(\.id) == ["mill-1-setup-1"] && listed[0].current && listed[0].machine == "mill-1"
                     && !listed[0].facts.isEmpty, "The shop records list the setup with its facts")

        // A job from an empty shop: the editor names each declare action, then stock and fixtures are
        // declared as the editor's sheets declare them, and the job is recorded and run clean.
        func values(_ pairs: [(String, String)]) -> [String: String] { Dictionary(uniqueKeysWithValues: pairs) }
        guard var job = JobEditorAnswer(reply: try workspace.jobDraft(nil)).draft else {
            preconditionFailure("The hub echoes the job draft")
        }
        job.values = values([
            ("job_id", "job-first"), ("part", "plate"), ("revision", revision), ("machine", "mill-1"),
            ("setup", "shop:mill-1-setup-1"), ("material", "none"),
            ("work_coordinate_code", "G54"), ("origin_x", "0"), ("origin_y", "0"), ("origin_z", "0"),
            ("x_axis_x", "1"), ("x_axis_y", "0"), ("x_axis_z", "0"), ("z_axis_x", "0"), ("z_axis_y", "0"), ("z_axis_z", "1"),
            ("home_x", "0"), ("home_y", "0"), ("home_z", "35"),
            ("stock", "stock-al6061-40x30x12"), ("corner_x", "0"), ("corner_y", "0"), ("corner_z", "0"), ("inner_margin", "0"),
            ("divisions_x", "16"), ("divisions_y", "12"), ("divisions_z", "6"), ("refine", "true"), ("band", "0.16"), ("max_cell", "0.08"),
            ("verification_subdivisions", "32"),
            ("inner_min_x", "0"), ("inner_min_y", "0"), ("inner_min_z", "0"), ("inner_max_x", "40"), ("inner_max_y", "30"), ("inner_max_z", "9.92"),
            ("outer_min_x", "0"), ("outer_min_y", "0"), ("outer_min_z", "0"), ("outer_max_x", "40"), ("outer_max_y", "30"), ("outer_max_z", "10.08"),
            ("check_leftover", "true"),
        ])
        job.setItems("fixtures", [
            JobEditorItem(values: values([("record", "vise-jaw-front"), ("frame", "part"), ("min_x", "-5"), ("min_y", "-12"), ("min_z", "-5"),
                                          ("max_x", "45"), ("max_y", "0"), ("max_z", "7"), ("allow_stock_contact", "true")])),
            JobEditorItem(values: values([("record", "vise-jaw-rear"), ("frame", "part"), ("min_x", "-5"), ("min_y", "30"), ("min_z", "-5"),
                                          ("max_x", "45"), ("max_y", "42"), ("max_z", "7"), ("allow_stock_contact", "true")])),
        ])
        job.setItems("tools", [JobEditorItem(values: values([("assembly", "em10-a"), ("station", "1")]), rows: [["35", "8", "600", "0.22"]])])
        job.setItems("operations", [JobEditorItem(values: values([
            ("id", "op1-face-top"), ("tool", "em10-a"), ("kind", "face"), ("source", "maker_data"), ("spindle_rpm", "10000"),
            ("feed", "1200"), ("plunge_feed", "300"), ("top_z", "12"), ("retract_z", "14"),
            ("clearance_z", "20"), ("min_x", "0"), ("min_y", "0"), ("max_x", "40"), ("max_y", "30"), ("bottom_z", "10"),
            ("max_stepdown", "1"), ("stepover", "5"), ("overhang", "6"),
        ]))])
        let noRecords = JobEditorAnswer(reply: try workspace.jobDraft(write("no-records", job.json)))
        let stockField = noRecords.sections.first { $0.key == "stock" }?.fields.first { $0.key == "stock" }
        precondition(stockField?.action?.kind == "declare_stock"
                     && noRecords.findings("stock", field: "stock").contains { $0.contains("Declare stock…") }
                     && noRecords.findings("fixtures", item: 0, field: "record").contains { $0.contains("Declare fixture…") },
                     "With nothing declared, the editor names each declare action: \(noRecords.findings)")
        let release = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-release-records.json")))
        for (id, spec) in release["stock"]?.object ?? [:] { _ = try shop.jobDeclareStock(id, spec: try write(id, spec)) }
        for (id, spec) in release["fixtures"]?.object ?? [:] { _ = try shop.jobDeclareFixture(id, spec: try write(id, spec)) }
        let readyJob = JobEditorAnswer(reply: try workspace.jobDraft(write("job-ready", job.json)))
        precondition(readyJob.ready && readyJob.findings.isEmpty && readyJob.compiled == true,
                     "The first job is ready with the declared setup: \(readyJob.findings)")
        let recorded = try workspace.jobDraftRecord(write("job-record", job.json))
        precondition(recorded.metadata["job"]?.string == "job-first", "Record imports the job: \(recorded.metadata.prettyText)")
        let ran = try workspace.jobRun("job-first")
        precondition(ran.checkPassed && ran.metadata["state"]?.string == "clean",
                     "The first job runs clean on the real engine: \(ran.metadata.prettyText)")
        let jobs = JobRow.list(try workspace.jobList().metadata)
        precondition(jobs.count == 1, "No job file was imported")
        let replayed = try workspace.verify()
        let shopReplayed = try shop.verify()
        precondition(replayed.ok && shopReplayed.ok, "Both logs replay with the setup and the job")
        try cuttingFlow(workspace: workspace, job: job, write: write)
    }

    /// The model rules of cutting numbers from the tool library and force data: a fill's note on a
    /// typed value and its Use words, the stamp the hub asks for, the sheets a field's action opens,
    /// the cutting data form's material picker, and the force data the shop records list.
    /// Where `-openRoute`, `-openTab` and `-openSheet` open the app (docs/22-job-editor.md, part 3).
    static func launchTargetRules() {
        let nothing = LaunchTarget.parse(route: nil, tab: nil, sheet: nil)
        precondition(nothing.target == nil && nothing.problems.isEmpty, "Nothing given opens the app as it always opens")
        let blank = LaunchTarget.parse(route: " ", tab: "", sheet: nil)
        precondition(blank.target == nil && blank.problems.isEmpty, "Blank values are not given")
        for page in LaunchTarget.Page.allCases {
            let route = page.takesID ? "\(page.rawValue)/rec-1" : page.rawValue
            let parsed = LaunchTarget.parse(route: route, tab: nil, sheet: nil)
            precondition(parsed.problems.isEmpty && parsed.target == LaunchTarget(page: page, id: page.takesID ? "rec-1" : nil, tab: nil, sheet: nil),
                         "Every page opens by its route: \(route)")
            for tab in page.tabs {
                let tabbed = LaunchTarget.parse(route: route, tab: tab, sheet: nil)
                precondition(tabbed.problems.isEmpty && tabbed.target?.tab == tab, "Every tab of \(route) opens: \(tab)")
            }
            if page.tabs.isEmpty {
                let wrong = LaunchTarget.parse(route: route, tab: "gate", sheet: nil)
                precondition(wrong.target?.page == page && wrong.target?.tab == nil && wrong.problems.count == 1
                             && wrong.problems[0].hasPrefix(LaunchTarget.problemPrefix), "A page without tabs opens without one: \(route)")
            }
        }
        precondition(LaunchTarget.Page.job.tabs == ["declaration", "run", "toolpath", "tools", "gate", "sheet", "history"]
                     && LaunchTarget.Page.tools.tabs == ["tools", "machines", "library", "check"]
                     && LaunchTarget.Page.product.tabs == ["bom", "cost", "sourcing", "build", "requirements"],
                     "The tabs are the pages' tabs, in order")
        let gate = LaunchTarget.parse(route: "job/job-face-plate-01", tab: "gate", sheet: nil)
        precondition(gate.target == LaunchTarget(page: .job, id: "job-face-plate-01", tab: "gate", sheet: nil) && gate.problems.isEmpty,
                     "A job opens on its Gate tab")
        let sheets: [(String, String, LaunchTarget.Sheet, String?)] = [
            ("jobs", "new-job", .newJob, nil), ("job/j1", "new-job", .newJob, nil), ("job/j1", "new-version", .newVersion, nil),
            ("tools", "declare-setup/mill-1", .declareSetup(machine: "mill-1"), "machines"),
            ("tools", "declare-material-forces", .declareMaterialForces, "library"),
            ("job/j1", "declare-approvers", .declareApprovers, "gate"),
        ]
        for (route, text, sheet, tab) in sheets {
            let parsed = LaunchTarget.parse(route: route, tab: nil, sheet: text)
            precondition(parsed.problems.isEmpty && parsed.target?.sheet == sheet && parsed.target?.tab == tab,
                         "\(text) opens on \(route), on its tab")
        }
        for (route, text) in [("jobs", "new-version"), ("tools", "new-job"), ("job/j1", "declare-material-forces"), ("jobs", "declare-approvers"),
                              ("overview", "declare-setup/mill-1"), ("tools", "declare-setup/"), ("tools", "declare-setup/a b"),
                              ("jobs", "print")] {
            let parsed = LaunchTarget.parse(route: route, tab: nil, sheet: text)
            let plain = LaunchTarget.parse(route: route, tab: nil, sheet: nil).target
            precondition(parsed.target?.page == plain?.page && parsed.target?.id == plain?.id
                         && parsed.target?.sheet == nil && parsed.problems.count == 1
                         && parsed.problems[0].hasPrefix(LaunchTarget.problemPrefix),
                         "A sheet on the wrong page, or not a sheet, is left out with its problem: \(route) \(text)")
        }
        let clash = LaunchTarget.parse(route: "tools", tab: "check", sheet: "declare-setup/mill-1")
        precondition(clash.target?.tab == "machines" && clash.target?.sheet == .declareSetup(machine: "mill-1") && clash.problems.count == 1,
                     "A sheet opens on its own tab; another tab is left out with its problem")
        let wrongTab = LaunchTarget.parse(route: "tools", tab: "gate", sheet: nil)
        precondition(wrongTab.target == LaunchTarget(page: .tools, id: nil, tab: nil, sheet: nil) && wrongTab.problems.count == 1,
                     "A tab the page does not have is left out with its problem")
        for route in ["jobz", "job", "job/", "job/a/b", "jobs/j1", "overview/x", "job/a b"] {
            let parsed = LaunchTarget.parse(route: route, tab: "gate", sheet: "new-job")
            precondition(parsed.target?.page == .overview && parsed.target?.id == nil && parsed.target?.tab == nil
                         && parsed.target?.sheet == nil && parsed.problems.count == 3
                         && parsed.problems.allSatisfy { $0.hasPrefix(LaunchTarget.problemPrefix) },
                         "An unknown route opens the default page, and its tab and sheet are left out: \(route)")
        }
        let tabOnly = LaunchTarget.parse(route: nil, tab: "gate", sheet: nil)
        precondition(tabOnly.target == LaunchTarget(page: .overview, id: nil, tab: nil, sheet: nil) && tabOnly.problems.count == 1,
                     "A tab with no route is left out on the default page")
    }

    static func cuttingModelRules() throws {
        let fill = JobEditorFill(json: try JSON.parse(Data("""
        {"value": "10000", "from": "Tool library: measured", "typed_over": "You typed 9000; the tool library gives 10000.", "use": "Use 10000"}
        """.utf8)))
        precondition(fill?.typedOverNote("9000")?.note == "You typed 9000; the tool library gives 10000."
                     && fill?.typedOverNote("9000")?.use == "Use 10000" && fill?.typedOverNote("") == nil,
                     "A note on a typed value is the hub's, and is shown only while a value is typed")
        let plain = JobEditorFill(json: .object(["value": .string("5"), "from": .string("F")]))
        precondition(plain?.typedOver == nil && plain?.typedOverNote("4") == nil && plain?.title == nil,
                     "No note and no title unless the hub gives them")
        guard let stamp = JobEditorStamp(json: try JSON.parse(Data("""
        {"from": "tool", "none": "(none)", "keys": {"spindle_rpm": "spindle_rpm_typed_for", "feed": "feed_typed_for"}}
        """.utf8))) else { preconditionFailure("The hub's stamp is read") }
        let old = ["tool": "em10-a", "spindle_rpm": "", "feed": "800", "feed_typed_for": "em10-a"]
        let typedRpm = stamp.stamped(old.merging(["spindle_rpm": "9000"]) { $1 }, was: old)
        precondition(typedRpm["spindle_rpm_typed_for"] == "em10-a" && typedRpm["feed_typed_for"] == "em10-a",
                     "Typing a number writes its own stamp, the tool in the draft now")
        // The tool changed and one number typed again before the hub answers: that number is stamped
        // with the tool now in the draft, and the other keeps its own stamp.
        let moved = old.merging(["tool": "em6-a"]) { $1 }
        let retyped = stamp.stamped(moved.merging(["spindle_rpm": "15000"]) { $1 }, was: moved)
        precondition(retyped["spindle_rpm_typed_for"] == "em6-a" && retyped["feed_typed_for"] == "em10-a",
                     "One number typed again vouches for that number only: \(retyped)")
        precondition(stamp.stamped(moved, was: old)["spindle_rpm_typed_for"] == nil,
                     "Changing another field writes no stamp")
        let noTool = ["tool": "", "spindle_rpm": ""]
        precondition(stamp.stamped(["tool": "", "spindle_rpm": "18000"], was: noTool)["spindle_rpm_typed_for"] == "(none)",
                     "A number typed with no tool is stamped with the hub's word for none")
        precondition(stamp.stamped(["tool": "em10-a", "spindle_rpm": "", "feed": "800"],
                                   was: ["tool": "em10-a", "spindle_rpm": "9000", "feed": "800"])["spindle_rpm_typed_for"] == "em10-a",
                     "Clearing a number with Use writes its stamp too")
        let record = JobEditorAction(json: try JSON.parse(Data("""
        {"kind": "record_cutting_data", "title": "Record cutting data…", "machine": "mill-1", "cutter": "em10", "material": "6061-T6"}
        """.utf8)))
        precondition(record.flatMap(JobEditorActionTarget.init) == .cuttingData(cutter: "em10", material: "6061-T6", machine: "mill-1"),
                     "Record cutting data opens with the cutter, material and machine the hub names")
        let forces = JobEditorAction(json: try JSON.parse(Data("""
        {"kind": "declare_material_forces", "title": "Declare force data…", "material": "6061-T6"}
        """.utf8)))
        precondition(forces.flatMap(JobEditorActionTarget.init) == .forces(material: "6061-T6") && record?.id != forces?.id,
                     "Declare force data opens with the material the hub names")
        let facts = ToolFormFacts(json: try JSON.parse(Data("""
        {"cutter_kinds": [{"kind": "flat", "corner_radius": false, "point_angle": false, "tip_diameter": false}],
         "holder_body_points": {"fewest": 2, "most": 32}, "materials": ["6061-T6", "PEEK"], "other_material": "Other…"}
        """.utf8)))
        precondition(facts?.materials == ["6061-T6", "PEEK"] && facts?.otherMaterial == "Other…",
                     "The cutting data form's materials are the hub's")
        let materials = facts?.materials ?? []
        var data = CuttingDataDraft()
        precondition(data.materialSelection(in: materials) == "", "Nothing is chosen before a choice")
        data.chooseMaterial("PEEK", in: materials)
        precondition(data.material == "PEEK" && data.materialSelection(in: materials) == "PEEK", "A listed material is chosen")
        data.chooseMaterial(CuttingDataDraft.otherMaterialTag, in: materials)
        precondition(data.material == "" && data.materialSelection(in: materials) == CuttingDataDraft.otherMaterialTag,
                     "Other clears a listed material for the person to type")
        data.material = "7075-T6"
        precondition(data.materialSelection(in: materials) == CuttingDataDraft.otherMaterialTag && data.material == "7075-T6",
                     "A typed material stays under Other")
        let preset = CuttingDataDraft(material: "Ti-6Al-4V", machine: "mill-1")
        precondition(preset.materialSelection(in: materials) == CuttingDataDraft.otherMaterialTag,
                     "A material the editor names that the hub does not list shows as typed")
        let rows = MaterialForcesRow.list(try JSON.parse(Data("""
        {"material_forces": [{"forces": "al6061-maker", "material": "6061-T6", "title": "al6061-maker: 6061-T6",
          "facts": [{"label": "kc1.1", "value": "750 N/mm²"}], "by": "mario", "at_ms": 0}]}
        """.utf8)))
        precondition(rows.map(\.id) == ["al6061-maker"] && rows[0].material == "6061-T6" && rows[0].facts.count == 1,
                     "The shop records' force data is read as the hub gives it")
    }

    /// Cutting numbers and force data through the client calls the cutting data sheet, the force data
    /// sheet and the editor make, against the packaged `lsh`: the shop's materials offered, cutting
    /// data recorded as the sheet sends it, force data declared (a refused one writes nothing), and a
    /// second job with its numbers left blank read back filled from the tool library, typed over and
    /// noted, then recorded with the declared force data and run clean.
    static func cuttingFlow(workspace: HarnessClient, job: JobEditorDraft, write: (String, JSON) throws -> URL) throws {
        let shop = workspace.with(tenant: "shop")
        let overview = ToolsOverview(metadata: try shop.toolingOverview().metadata)
        precondition(overview.forms?.materials == ["6061-T6"] && overview.forms?.otherMaterial == "Other…",
                     "The cutting data form offers the shop's materials: \(String(describing: overview.forms))")
        var data = CuttingDataDraft(material: "6061-T6", machine: "mill-1", truth: "measured", source: "Trial T-12 on the plate fixture",
                                    rpm: "10000", feed: "1200", plunge: "300", stepdown: "1", stepover: "5")
        data.chooseMaterial("6061-T6", in: overview.forms?.materials ?? [])
        guard let spec = data.spec else { preconditionFailure("The cutting data form reads: \(data.problems)") }
        _ = try shop.recordCuttingData(cutter: "em10", spec: try write("cutting-data", spec))

        // Force data, from the empty form to a declared record.
        let empty = JobEditorAnswer(reply: try shop.jobMaterialForm(nil))
        precondition(empty.words.title == "Declare material force data" && !empty.ready
                     && empty.sections.map(\.key) == ["forces"], "The empty force data form is the hub's")
        guard var forces = empty.draft else { preconditionFailure("The hub echoes the force data draft") }
        forces.values = ["forces": "al6061-maker", "material": "6061-T6", "source": "maker_data",
                         "reference": "Maker's table for 6061-T6", "kc1_1_n_mm2": "750", "kienzle_mc": "1",
                         "radial_to_tangential_ratio": "0.35", "edge_force_n_per_mm": "5"]
        let before = try shop.verify()
        let refused = try refusalInFull("Force data that is not ready is refused") {
            try shop.jobDeclareMaterialForces(write("forces-not-ready", forces.json))
        }
        precondition(refused.summary.contains("The force data is not ready to declare, so nothing was declared.")
                     && refused.findings.contains("mc reads 1; it must be from 0 to less than 1."),
                     "The refusal says why: \(refused)")
        let after = try shop.verify()
        precondition(after.eventCount == before.eventCount, "A refused declare writes nothing")
        forces.values["kienzle_mc"] = "0.23"
        let declared = try shop.jobDeclareMaterialForces(write("forces", forces.json))
        precondition(declared.summary.hasPrefix("Declared material force data al6061-maker"), "Declared: \(declared.summary)")
        let listed = MaterialForcesRow.list(try shop.jobShopRecords().metadata)
        precondition(listed.map(\.id) == ["al6061-maker"] && !listed[0].facts.isEmpty, "The shop records list the force data")

        // A second job with its numbers blank: the hub fills them from the tool library.
        var second = job
        second.values["job_id"] = "job-second"
        second.values["material"] = "shop:al6061-maker"
        var op = second.items("operations")[0]
        for key in ["spindle_rpm", "feed", "plunge_feed", "max_stepdown", "stepover", "source"] { op.values[key] = nil }
        second.setItems("operations", [op])
        let filled = JobEditorAnswer(reply: try workspace.jobDraft(write("second", second.json)))
        let form = filled.sections.first { $0.key == "operations" }?.list?.items.first
        let field = { (key: String) in form?.fields.first { $0.key == key } }
        precondition(filled.ready && filled.findings.isEmpty, "Blank numbers are filled, so it is ready: \(filled.findings)")
        precondition(field("spindle_rpm")?.fill?.value == "10000" && field("stepover")?.fill?.value == "5"
                     && field("spindle_rpm")?.fill?.from.hasPrefix("Tool library: measured, em10 in 6061-T6 on mill-1") == true
                     && field("source")?.fill?.value == "measured_trial" && field("source")?.fill?.title == "Filled: Measured trial"
                     && field("cutting_data")?.choices.count == 2,
                     "Each number is filled with its source named: \(String(describing: field("spindle_rpm")))")
        let material = filled.sections.first { $0.key == "stock" }?.fields.first { $0.key == "material" }
        precondition(material?.choices.map(\.value).contains("shop:al6061-maker") == true
                     && material?.action?.kind == "declare_material_forces", "The editor offers the declared force data")
        // Typed over: noted with the hub's Use words, and the stamp is written as the editor writes it.
        guard let stamp = form?.stamp else { preconditionFailure("The hub asks for each number's tool") }
        var typed = op
        typed.values = stamp.stamped(op.values.merging(["spindle_rpm": "9000"]) { $1 }, was: op.values)
        precondition(typed.values["spindle_rpm_typed_for"] == op.values["tool"] && typed.values["feed_typed_for"] == nil,
                     "Typing a number stamps that number with the tool: \(typed.values)")
        var over = second
        over.setItems("operations", [typed])
        let noted = JobEditorAnswer(reply: try workspace.jobDraft(write("typed-over", over.json)))
        let rpm = noted.sections.first { $0.key == "operations" }?.list?.items.first?.fields.first { $0.key == "spindle_rpm" }
        precondition(rpm?.fill?.typedOverNote("9000")?.note == "You typed 9000; the tool library gives 10000."
                     && rpm?.fill?.typedOverNote("9000")?.use == "Use 10000"
                     && noted.findings("operations", item: 0, field: "source")
                        == ["You typed over the tool library's numbers, so choose where these numbers come from."],
                     "A typed-over number is noted and the source is the person's: \(noted.findings)")
        // Recorded with the numbers blank, and run clean on the real engine.
        let recorded = try workspace.jobDraftRecord(write("second-record", second.json))
        precondition(recorded.metadata["job"]?.string == "job-second", "Record imports the second job")
        let ran = try workspace.jobRun("job-second")
        precondition(ran.checkPassed && ran.metadata["state"]?.string == "clean",
                     "The second job runs clean with the tool library's numbers: \(ran.metadata.prettyText)")
        let replayed = try workspace.verify()
        let shopReplayed = try shop.verify()
        precondition(replayed.ok && shopReplayed.ok, "Both logs replay with the cutting data and force data")
    }

    /// Runs a call the hub must refuse, and gives the refusal as the app shows it: the summary, each
    /// finding and the hint. Any other error goes on up.
    static func refusalInFull(_ expected: String, _ call: () throws -> Any) throws -> (summary: String, findings: [String]) {
        do { _ = try call() } catch HarnessError.refused(let summary, _, let findings) { return (summary, findings) }
        preconditionFailure(expected)
    }

    /// The release fixtures from import to export through the client calls the Gate tab and its sheets
    /// make, against the packaged `lsh`: a gate that names what is missing, a refused export that writes
    /// nothing, each record made as the sheets make it (with one refusal each), the gate passing, the
    /// export written by `lsh` and read back, the stored sheet read after release, and a job whose gate
    /// always fails refused.
    static func releaseFlow(app: URL, root: URL, fixtures: URL) throws {
        var workspace = HarnessClient(
            executable: app.appendingPathComponent("Contents/MacOS/lsh"),
            root: root.appendingPathComponent("Release data"), tenant: "acme", actor: "mario", shop: "shop"
        )
        let shop = workspace.with(tenant: "shop")
        let tools = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-shop-records.json")))
        let records = try JSON.parse(Data(contentsOf: fixtures.appendingPathComponent("job-release-records.json")))
        let scratch = root.appendingPathComponent("release-scratch", isDirectory: true)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        let write = { (name: String, json: JSON) -> URL in
            let file = scratch.appendingPathComponent("\(name).json")
            try JSONEncoder().encode(json).write(to: file)
            return file
        }
        _ = try shop.declareMachineProfile(write("mill", records["machine_profile"] ?? .null))
        _ = try shop.command(["tooling", "define-cutter"], positionals: ["em10", try write("em10", tools["cutter"] ?? .null).path])
        _ = try shop.command(["tooling", "define-holder"], positionals: ["bt30-er", try write("bt30", tools["holder"] ?? .null).path])
        _ = try shop.assembleTool("em10-a", spec: try write("em10-a", tools["assembly"] ?? .null))
        _ = try shop.declareCapacity(machine: "mill-1", spec: try write("capacity", records["capacity"] ?? .null))
        _ = try shop.loadTool("em10-a", machine: "mill-1", station: 1)
        let measured = tools["measurement"] ?? .null
        _ = try shop.measureTool("em10-a", ToolMeasureDraft(
            gauge: Format.exact(measured["gauge_length_mm"]?.double ?? 0), diameter: Format.exact(measured["diameter_mm"]?.double ?? 0),
            method: measured["method"]?.string ?? "", instrument: measured["instrument"]?.string ?? ""))

        try workspace.createPart("plate", name: "Plate")
        let geometry = try workspace.addArtifact(fixtures.appendingPathComponent("job-plate.step"), mediaType: "model/step")
        let revision = try workspace.createRevision(part: "plate", artifacts: ["geometry": geometry], material: "6061-T6", quantity: 1)
        let releaseFile = fixtures.appendingPathComponent("job-face-plate-release.json")
        let releaseJob = try JSON.parse(Data(contentsOf: releaseFile))
        precondition(releaseJob["manifest"]?["revision"]?.string == revision, "The release fixture names the revision of job-plate.step")
        _ = try workspace.jobImport(releaseFile)
        let ran = try workspace.jobRun("job-face-plate-release")
        guard ran.checkPassed, let result = ran.metadata["result"]?.string else { preconditionFailure("The release job runs clean: \(ran.summary)") }

        // Before any record: the gate names each missing one and offers to declare it.
        let first = try workspace.jobGate(result)
        var gate = JobGate(metadata: first.metadata, summary: first.summary)
        precondition(!first.checkPassed && !gate.passed && gate.conditions.filter { $0.state == "failed" }.map(\.id) == [2, 6, 7, 8]
                     && gate.conditions.count == 8 && gate.beforeGate.allSatisfy { $0.state != "failed" }
                     && gate.declarations.map(\.recordID) == ["stock-al6061-40x30x12", "vise-jaw-front", "vise-jaw-rear"]
                     && gate.declarations.allSatisfy { $0.allowed && $0.tenant == "shop" }
                     && gate.allows("export")?.allowed == false
                     && gate.allows("export")?.reason == "The gate did not pass: conditions failed: 2, 6, 7, 8."
                     && gate.allows("approve")?.allowed == false
                     && gate.allows("approve")?.reason?.hasPrefix("mario is not a declared approver") == true
                     && !gate.readerIsApprover && gate.approvers == nil && gate.approverRoute == .declare
                     // Everything is still to do, but there is no approval yet to take back.
                     && gate.allowed.filter(\.done).map(\.action) == ["withdraw_approval"]
                     && gate.allows("inspect_geometry")?.part == "plate"
                     && gate.needed.count == gate.conditions.reduce(0) { $0 + $1.failures.count }
                     && gate.needed.contains { $0.hasPrefix("Condition 7 (") && $0.contains("There is no stock record stock-al6061-40x30x12 in the shop") },
                     "The gate names what is missing, in the hub's words: \(first.metadata.prettyText)")
        // Part size comes right after stock size, and waits for the inspection.
        let checkIDs = gate.beforeGate.map(\.id)
        precondition(checkIDs.suffix(2) == ["stock_size", "part_size"]
                     && gate.beforeGate.last?.title == "Part size" && gate.beforeGate.last?.state == "not_checked"
                     && gate.beforeGate.last?.text.hasPrefix("Not checked: the part's geometry has not been inspected") == true,
                     "The packaged hub lists Part size, not checked before inspection: \(first.metadata.prettyText)")

        // A refused export writes nothing: a new file is not left, an existing one is unchanged.
        let out = scratch.appendingPathComponent("plate.nc")
        let refused = try refusalInFull("An export whose gate fails is refused") { try workspace.jobExport(result, to: out) }
        precondition(refused.summary == "Export refused for result \(result) of job job-face-plate-release: conditions failed: 2, 6, 7, 8. Nothing was exported or stored."
                     && refused.findings == gate.needed && !FileManager.default.fileExists(atPath: out.path),
                     "The refusal is the hub's, word for word, with each failure, and no file is left: \(refused)")
        let own = Data("the person's own file\n".utf8)
        try own.write(to: out)
        _ = try refusalInFull("The export is refused again") { try workspace.jobExport(result, to: out) }
        let kept = try Data(contentsOf: out)
        precondition(kept == own, "An existing file is left as it was")
        try FileManager.default.removeItem(at: out)

        // One refusal for each sheet, in the hub's words, before the records are in place.
        let notNamed = try refusalInFull("Approval by a person the policy does not name is refused") { try workspace.jobApprove(result) }
        precondition(notNamed.summary.contains("mario is not a declared approver in this tenant's sourcing policy, so cannot approve a job for release"),
                     "The approve refusal is the hub's: \(notNamed)")
        let evidenceFile = try write("step-evidence", .object(["passed": .bool(true)]))
        let notQualified = try refusalInFull("A qualification step by a person the policy does not name is refused") {
            try workspace.jobQualify(result, step: 1, evidenceFile: evidenceFile, note: nil)
        }
        precondition(notQualified.summary.contains("mario is not a declared approver"), "The qualify refusal is the hub's: \(notQualified)")
        let noFinding = try refusalInFull("A clean result has no finding to accept") {
            try workspace.jobAcceptFinding(result, finding: String(repeating: "0", count: 64), reason: "Checked.")
        }
        precondition(noFinding.summary.hasPrefix("Refused:"), "The accept refusal is the hub's: \(noFinding)")
        let shopRecords = try shop.jobShopRecords()
        guard let facts = JobRecordFormFacts(json: shopRecords.metadata["forms"]) else {
            preconditionFailure("The shop gives the record forms' facts: \(shopRecords.metadata.prettyText)")
        }
        precondition(facts.stockShapes.map(\.0) == ["box", "round_bar"]
                     && facts.fixtureKinds.map(\.0) == ["vise", "clamps", "fixture_plate", "chuck", "other"], "The hub lists the shapes and kinds")
        var zero = StockDraft(id: "stock-al6061-40x30x12", facts: facts)
        zero.material = "6061-T6"; zero.shape = "box"; zero.x = "0"; zero.y = "30"; zero.z = "12"
        let badStock = try refusalInFull("A stock size of zero is refused by the hub") {
            try shop.jobDeclareStock(zero.id, spec: try write("zero", zero.spec ?? .null))
        }
        precondition(badStock.summary == "Refused: stock size x is not valid: it must be more than zero.",
                     "The stock refusal is the hub's, word for word: \(badStock)")
        let notShop = try refusalInFull("Stock is declared only in the shop") {
            try workspace.jobDeclareStock(zero.id, spec: try write("zero", zero.spec ?? .null))
        }
        precondition(notShop.summary.contains("shop"), "The refusal names the shop: \(notShop)")

        // The records, as the sheets send them.
        _ = try workspace.inspect(revision)
        for entry in gate.declarations {
            guard let id = entry.recordID else { preconditionFailure("Each declaration names its record") }
            if entry.action == "declare_stock" {
                let declared = records["stock"]?[id] ?? .null
                var draft = StockDraft(id: id, facts: facts)
                draft.material = declared["material"]?.string ?? ""
                draft.shape = declared["shape"]?["kind"]?.string ?? ""
                let size = declared["shape"]?["size_mm"]?.doubles ?? []
                (draft.x, draft.y, draft.z) = (Format.exact(size[0]), Format.exact(size[1]), Format.exact(size[2]))
                _ = try shop.jobDeclareStock(id, spec: try write(id, draft.spec ?? .null))
            } else {
                let declared = records["fixtures"]?[id] ?? .null
                var draft = FixtureDraft(id: id, facts: facts)
                draft.kind = declared["kind"]?.string ?? ""
                draft.description = declared["description"]?.string ?? ""
                _ = try shop.jobDeclareFixture(id, spec: try write(id, draft.spec ?? .null))
            }
        }
        var again = FixtureDraft(id: "vise-jaw-front", facts: facts)
        again.kind = "vise"; again.description = "Another vise"
        let twice = try refusalInFull("A fixture id is declared once") { try shop.jobDeclareFixture(again.id, spec: try write("again", again.spec ?? .null)) }
        precondition(twice.summary.contains("vise-jaw-front"), "The fixture refusal is the hub's: \(twice)")
        _ = try workspace.declareSourcingPolicy(write("policy", records["policy"] ?? .null))
        let recorded = try workspace.jobGate(result)
        gate = JobGate(metadata: recorded.metadata, summary: recorded.summary)
        precondition(gate.conditions.filter { $0.state == "failed" }.map(\.id) == [6, 8]
                     && gate.declarations.allSatisfy { !$0.allowed && $0.done && $0.reason?.contains("already declared in the shop") == true }
                     && gate.readerIsApprover && gate.approvers?.contains("mario") == true && gate.approverRoute == nil
                     && gate.allows("qualify")?.step == 1 && gate.allows("approve")?.allowed == true,
                     "With the records and the policy, qualification and approval remain: \(recorded.metadata.prettyText)")

        // From here mario signs: every act asks once, in words that name it.
        let counting = CountingSigner(SoftwareActSigner(actor: "mario"))
        _ = try workspace.registerPersonKey(counting, recovery: nil)
        workspace = workspace.with(tenant: "acme", signer: counting)
        precondition(counting.reasons.count == 1 && counting.reasons[0].hasPrefix("sign as mario in acme: Registered"),
                     "Registering a key says so: \(counting.reasons)")

        // The four qualification steps, each with its evidence stored first, the step from the hub.
        let outOfOrder = try refusalInFull("A step out of order is refused") {
            try workspace.jobQualify(result, step: 2, evidenceFile: evidenceFile, note: nil)
        }
        precondition(outOfOrder.summary.contains("step 1"), "The qualify refusal is the hub's: \(outOfOrder)")
        // Steps 2 and 3 are run from a program, so the hub gives one for each, for that step only.
        func saveProgram(_ step: Int) throws {
            let offered = JobGate(metadata: try workspace.jobGate(result).metadata)
            precondition(offered.allows("qualification_export")?.allowed == true && offered.allows("qualification_export")?.step == step
                         && offered.allows("qualify")?.allowed == false && !offered.released,
                         "Step \(step) waits for its program: \(offered)")
            let file = scratch.appendingPathComponent("step-\(step)-only.nc")
            let saved = try workspace.jobQualificationExport(result, step: step, to: file)
            let text = String(decoding: try Data(contentsOf: file), as: UTF8.self)
            let sheet = JobSetupSheet(metadata: try workspace.jobSetupSheet(result).metadata)
            precondition(saved.exitCode == 0 && saved.metadata["text"] == nil && saved.metadata["released"]?.bool == false
                         && text.contains("(QUALIFICATION STEP \(step) ONLY: ") && !sheet.released
                         && sheet.releaseText.hasPrefix("Qualification step \(step) only: ") && sheet.qualificationStep == step
                         && PaperSheet(sheet: sheet, readAt: Date()).readLine.hasPrefix("Measurements are from when the program was saved, not from today."),
                         "The file and the sheet say what they are for: \(saved.metadata.prettyText)")
        }
        let tooEarly = try refusalInFull("No program before step 1") {
            try workspace.jobQualificationExport(result, step: 2, to: scratch.appendingPathComponent("early.nc"))
        }
        precondition(tooEarly.summary.contains("record step 1 first"), "The refusal is the hub's: \(tooEarly)")
        func approveWhileAnAgentWrites() throws {
            // While the approver reads the prompt, an agent asks and answers a question about the part. The approval
            // rests on the answers, so the person is asked again, and told so; nothing is signed unseen.
            counting.meanwhile = {
                let agent = workspace.with(tenant: "acme", actor: "agent")
                let raised = try agent.command(["raise-question"], [.value("said", "supplier's email")], positionals: ["plate", "May the bottom stay as sawn?"])
                guard let question = raised.metadata["question"]?.string else { preconditionFailure("A question names itself: \(raised.metadata.prettyText)") }
                _ = try agent.answerQuestion(question, answer: "Yes, as sawn.")
            }
            _ = try workspace.jobApprove(result)
            let approvals = Array(counting.reasons.dropFirst(2))
            precondition(approvals.count == 2 && approvals[0].hasPrefix("sign as mario in acme: Approved job job-face-plate-release: manifest ")
                         && approvals[1].hasPrefix("sign again as mario in acme, because something it rests on changed, or too long passed, while you signed: Approved job "),
                         "An approval that changed while it was signed asks again: \(approvals)")
        }
        for expected in 1...4 {
            if expected == 2 { try approveWhileAnAgentWrites() }
            if expected == 2 || expected == 3 { try saveProgram(expected) }
            let read = JobGate(metadata: try workspace.jobGate(result).metadata)
            guard let step = read.allows("qualify")?.step else { preconditionFailure("The hub names the next step") }
            let evidence = try write("step-\(step)", .object(["step": .number(Double(step)), "passed": .bool(true)]))
            _ = try workspace.jobQualify(result, step: step, evidenceFile: evidence, note: step == 1 ? "Decoder agreement checked by hand" : nil)
        }
        let steps = counting.reasons.filter { $0.contains(": Recorded qualification step ") }
        let saves = counting.reasons.filter { $0.contains(": Saved the program of job job-face-plate-release for qualification step ") }
        precondition(saves.count == 2, "One prompt for each program, and it says which step it is for: \(counting.reasons)")
        precondition(steps.count == 4 && zip(steps, 1...4).allSatisfy { $0.hasPrefix("sign as mario in acme: Recorded qualification step \($1) of 4 (") },
                     "One prompt for each step, and it names the step, not the file stored for it: \(steps)")
        let qualified = JobGate(metadata: try workspace.jobGate(result).metadata)
        precondition(qualified.qualification.status == "qualified" && qualified.qualification.steps.allSatisfy { $0.recorded && $0.by == "mario" }
                     && qualified.qualification.steps.first?.note == "Decoder agreement checked by hand"
                     && qualified.allows("qualify")?.allowed == false && qualified.allows("qualify")?.done == true
                     && qualified.conditions.allSatisfy { $0.state != "failed" },
                     "Four steps recorded and approved: \(qualified)")
        let approvedTwice = try refusalInFull("The same person approves once") { try workspace.jobApprove(result) }
        precondition(approvedTwice.summary.contains("already approved"), "The second approval is refused: \(approvedTwice)")

        // The gate passes; every read before export holds no line of the program.
        let passing = try workspace.jobGate(result)
        gate = JobGate(metadata: passing.metadata, summary: passing.summary)
        precondition(passing.checkPassed && gate.passed && !gate.released && gate.needed.isEmpty
                     && gate.conditions.allSatisfy { $0.state == "passed" } && gate.beforeGate.allSatisfy { $0.state == "passed" }
                     && gate.allows("export")?.allowed == true && gate.allows("export")?.reason == nil && gate.releaseIfExported != nil
                     && gate.state == "passed" && gate.stateText == "The gate passes now. Nothing has been exported yet."
                     && gate.approvals.first?["by"]?.string == "mario",
                     "With every record the gate passes and export is allowed: \(passing.metadata.prettyText)")
        precondition(gate.beforeGate.first { $0.id == "part_size" }?.text
                     == "The inspected part, 40 by 30 by 10 mm, fits the job's finished part envelope, 40 by 30 by 9.92 mm to 40 by 30 by 10.08 mm, within 0.01 mm. Only sizes are compared: nothing compares the finished shape with the part's model. The run checked that no cut enters the protected inner box and that no stock is left outside the outer one.",
                     "After inspection the sample part fits its envelope: \(passing.metadata.prettyText)")
        let readsBefore = [passing.metadata, try workspace.jobResult(result).metadata, try workspace.jobSetupSheet(result).metadata,
                           try workspace.jobList().metadata, try workspace.jobShow("job-face-plate-release").metadata, try workspace.state()]
        let unreleased = JobSetupSheet(metadata: readsBefore[2])
        precondition(!unreleased.released && unreleased.nowTitle == "Measured now, status"
                     && PaperSheet(sheet: unreleased, readAt: Date()).readLine.hasPrefix("Read from the hub "), "Before export the sheet is not released")

        // Export: lsh writes the file and reads it back; the reply holds no program text.
        let exported = try workspace.jobExport(result, to: out)
        let release = JobExported(reply: exported)
        let written = try Data(contentsOf: out)
        let digest = SHA256.hash(data: written).map { String(format: "%02x", $0) }.joined()
        precondition(release.fileGood && exported.metadata["text"] == nil && release.program == gate.program
                     && release.readBack == release.program && digest == release.program && release.writtenTo == out.path
                     && release.by == "mario" && !release.releaseDigest.isEmpty
                     && release.findings.contains("Written to \(out.path) and read back: SHA-256 \(digest) is the released program."),
                     "The written file is the released program, read back, in lsh's words: \(exported.metadata.prettyText) \(release.findings)")
        let lines = String(decoding: written, as: UTF8.self).split(separator: "\n").map(String.init).filter { $0.count > 8 }
        precondition(lines.count > 10, "The program has lines to look for")
        for read in readsBefore {
            let text = read.prettyText
            for line in lines { precondition(!text.contains(line), "\(line) was in a read before release") }
        }

        // After release: the stored sheet, released, with its digest the one the release names.
        let sheetReply = try workspace.jobSetupSheet(result)
        let sheet = JobSetupSheet(metadata: sheetReply.metadata, findings: sheetReply.findings)
        let after = JobGate(metadata: try workspace.jobGate(result).metadata)
        precondition(sheet.released && sheet.releaseText.hasPrefix("Released ") && sheet.releaseText.hasSuffix("by mario, approved by mario")
                     && sheet.releaseDigest == release.releaseDigest && sheet.sheetDigest == release.sheetDigest
                     && after.released && after.releases.first?.sheet == sheet.sheetDigest && after.releases.first?.release == release.releaseDigest
                     && after.releases.first?.shop == "shop" && after.state == "passed" && after.stateText.hasPrefix("The gate passes now. Last exported ")
                     && JobText.localTimes(in: after.stateText) != after.stateText
                     && JobText.localTimes(in: sheet.releaseText) != sheet.releaseText
                     && sheet.header.contains { $0.label == "Shop records from" && $0.value == "shop" }
                     && after.releases.first?.program == release.program
                     && sheet.header.contains { $0.label == "Released by" && $0.value == "mario" }
                     && sheet.header.contains { $0.label == "Released at" && $0.value == release.releasedAt }
                     && sheet.footer.contains { $0.label == "Release" && $0.value == release.releaseDigest },
                     "The released sheet is the stored one: \(sheetReply.metadata.prettyText)")
        // The stored sheet never changes, so its paper says that, and what the hub says has changed since.
        let paper = PaperSheet(sheet: sheet, readAt: Date())
        precondition(paper.warning == nil && paper.readLine.hasPrefix("Measurements are from the release, not from today.")
                     && paper.readLine.hasSuffix("the hub named no tool changed since.") && sheet.nowTitle == "Measured at the release, status",
                     "A released page never says its figures are of the minute it was read: \(paper.readLine)")
        _ = try shop.measureTool("em10-a", ToolMeasureDraft(gauge: "74.01", diameter: "9.995", method: "presetter", instrument: "presetter PS-1"))
        let later = try workspace.jobSetupSheet(result)
        let laterPaper = PaperSheet(sheet: JobSetupSheet(metadata: later.metadata, findings: later.findings), readAt: Date())
        precondition(laterPaper.warning == "Tool em10-a (T1) changed after the release: gauge length 74.01 mm now, 75.01 mm on this sheet."
                     && laterPaper.sheet.sheetDigest == sheet.sheetDigest && laterPaper.readLine.contains("Page 1 says what the hub named as changed"),
                     "A tool measured after the release is named before its sheet is printed: \(laterPaper.warning ?? "nothing")")
        let listed = JobRow.list(try workspace.jobList().metadata)
        precondition(listed.first?.state == "released", "The list says released")

        // A job whose gate always fails: its tool is typed in the manifest, so condition 7 fails.
        _ = try workspace.jobImport(fixtures.appendingPathComponent("job-face-plate-typed-tool.json"))
        let typedRun = try workspace.jobRun("job-face-plate-typed")
        guard let typed = typedRun.metadata["result"]?.string else { preconditionFailure("The typed-tool job runs: \(typedRun.summary)") }
        _ = try workspace.jobApprove(typed)
        let typedGate = JobGate(metadata: try workspace.jobGate(typed).metadata)
        precondition(typedGate.conditions.filter { $0.state == "failed" }.map(\.id) == [7] && typedGate.allows("export")?.allowed == false,
                     "Only condition 7 fails for a typed tool: \(typedGate)")
        let typedOut = scratch.appendingPathComponent("typed.nc")
        let typedRefusal = try refusalInFull("A typed tool's export is refused") { try workspace.jobExport(typed, to: typedOut) }
        precondition(typedRefusal.summary.contains("conditions failed: 7") && typedRefusal.findings.contains { $0.contains("is typed in the manifest") }
                     && !FileManager.default.fileExists(atPath: typedOut.path),
                     "The refusal names the typed tool and no file is left: \(typedRefusal)")

        // An approval taken back: the gate closes, and the release already made says so beside it.
        precondition(after.allows("withdraw_approval")?.allowed == true, "A standing approval can be taken back: \(after)")
        _ = try workspace.jobWithdrawApproval(result, reason: "The vise jaw is cracked")
        precondition(counting.reasons.last?.hasPrefix("sign as mario in acme: Took back the approval of job job-face-plate-release given by mario") == true,
                     "The prompt says what is taken back: \(counting.reasons.last ?? "nothing")")
        let closed = JobGate(metadata: try workspace.jobGate(result).metadata)
        let takenSheet = try workspace.jobSetupSheet(result)
        precondition(closed.conditions.filter { $0.state == "failed" }.map(\.id).contains(8) && closed.released
                     && closed.allows("withdraw_approval")?.done == true && closed.allows("export")?.allowed == false
                     && closed.releases.first?.withdrawnText?.contains("The vise jaw is cracked. Do not run its program.") == true
                     && PaperSheet(sheet: JobSetupSheet(metadata: takenSheet.metadata, findings: takenSheet.findings), readAt: Date())
                        .warning?.contains("The approval behind this release no longer stands") == true,
                     "The gate, the release and the paper say the approval was taken back: \(closed)")

        let replayed = try workspace.verify()
        let shopReplayed = try shop.verify()
        precondition(replayed.ok && shopReplayed.ok, "Both logs replay with the release")
    }

    /// Tests for the indexed models, incremental ledger log reader, fast hex encoder, drawing quadrant
    /// identities, and stable job-editor row identities.
    static func optimizationRules(root: URL) throws {
        // 1. Format.hexString matches SHA256 lowercase hex across arbitrary byte values.
        let sampleBytes = Data((0...255).map(UInt8.init))
        let digest = SHA256.hash(data: sampleBytes)
        let expectedHex = digest.map { String(format: "%02x", $0) }.joined()
        precondition(Format.hexString(digest) == expectedHex, "Format.hexString must match SHA256 lowercase hex")
        precondition(Format.hexString([UInt8]()) == "", "Empty sequence encodes as empty hex string")
        precondition(Format.hexString([0x00, 0x0a, 0x7f, 0xff]) == "000a7fff", "Hex digits encode leading zeroes and lowercase letters")

        // 2. WorkspaceState indexed lookups match full scans, including quotes(for:) synthetic fallback.
        let state = WorkspaceState(json: .object([
            "seq": .number(4),
            "parts": .object([
                "p1": .object(["name": .string("Bracket"), "revisions": .array([.string("r1"), .string("r2")])]),
                "p2": .object(["name": .string("Plate"), "revisions": .array([.string("r3")])])
            ]),
            "revisions": .object([
                "r1": .object(["part": .string("p1")]),
                "r2": .object(["part": .string("p1")]),
                "r3": .object(["part": .string("p2")])
            ]),
            "evidence": .object([
                "e1": .object(["revision": .string("r1"), "check": .string("geometry.inspect"), "passed": .bool(false)]),
                "e2": .object(["revision": .string("r1"), "check": .string("geometry.inspect"), "passed": .bool(true)]),
                "e3": .object(["revision": .string("r1"), "check": .string("dfm.check"), "passed": .bool(true)])
            ]),
            "evidence_order": .array([.string("e1"), .string("e2"), .string("e3")]),
            "requirements": .object([
                "req1": .object(["content": .object(["part": .string("p1"), "requirement": .object(["kind": .string("material"), "spec": .string("6061")])])]),
                "req2": .object(["content": .object(["part": .string("p2"), "requirement": .object(["kind": .string("material"), "spec": .string("7075")])])])
            ]),
            "questions": .object([
                "q1": .object(["content": .object(["part": .string("p1"), "text": .string("Finish?")])])
            ]),
            "quotes": .object([
                "qt1": .object(["revision": .string("r1"), "created_at_ms": .number(1000)]),
                "qt2": .object(["revision": .string("r2"), "created_at_ms": .number(2000)]),
                "qt3": .object(["revision": .string("r3"), "created_at_ms": .number(3000)])
            ])
        ]))
        guard let p1 = state.part("p1"), let p2 = state.part("p2") else {
            preconditionFailure("Indexed part lookup must find stored parts")
        }
        precondition(state.part("missing") == nil, "Unknown part lookup returns nil")
        precondition(state.evidence(for: "r1").map(\.id) == ["e3", "e2", "e1"], "Evidence for revision stays newest-first")
        precondition(state.latestEvidence(for: "r1").map(\.id) == ["e3", "e2"], "Latest evidence keeps newest per check")
        precondition(state.requirements(for: "p1").map(\.id) == ["req1"] && state.requirements(for: "p2").map(\.id) == ["req2"],
                     "Requirements index partitions by part")
        precondition(state.questions(for: "p1").map(\.id) == ["q1"] && state.questions(for: "p2").isEmpty,
                     "Questions index partitions by part")
        precondition(state.quotes(for: p1).map(\.id) == ["qt2", "qt1"] && state.quotes(for: p2).map(\.id) == ["qt3"],
                     "Quotes index returns newest-first quotes for each part")
        let syntheticPart = PartRecord(id: "p1", name: "Bracket", revisions: ["r1"])
        precondition(state.quotes(for: syntheticPart).map(\.id) == ["qt1"],
                     "Synthetic PartRecord with subset revisions falls back cleanly")

        // 3. ProductsModel indexed product & builds lookups.
        let products = ProductsModel(json: .object([
            "products": .object([
                "prod-a": .object(["name": .string("Alpha"), "revisions": .array([.string("pr1"), .string("pr2")])]),
                "prod-b": .object(["name": .string("Beta"), "revisions": .array([.string("pr3")])])
            ]),
            "builds": .object(["builds": .object([
                "b1": .object(["product_revision": .string("pr1"), "quantity": .number(1), "started": .object(["at_ms": .number(1000)])]),
                "b2": .object(["product_revision": .string("pr2"), "quantity": .number(5), "started": .object(["at_ms": .number(2000)])]),
                "b3": .object(["product_revision": .string("pr3"), "quantity": .number(2), "started": .object(["at_ms": .number(3000)])])
            ])])
        ]))
        guard let prodA = products.product("prod-a"), let prodB = products.product("prod-b") else {
            preconditionFailure("Indexed product lookup must find stored products")
        }
        precondition(products.builds(of: prodA).map(\.id) == ["b2", "b1"] && products.builds(of: prodB).map(\.id) == ["b3"],
                     "Indexed builds(of:) preserves newest-first ordering per product")

        // 4. Drawing SVG bounds and distinct per-quadrant renderIDs.
        let svg = Data("""
        <svg>
          <polyline points="10,20 110,70"/>
          <polyline points="420,30 520,80"/>
          <polyline points="15,410 65,460"/>
          <polyline points="410,420 510,520"/>
        </svg>
        """.utf8)
        let d1 = Drawing(svg: svg)
        let d2 = Drawing(svg: svg)
        precondition(d1 == d2, "Two drawings parsed from identical SVG remain equal despite distinct renderIDs")
        let ids = Set(Drawing.View.allCases.map { d1.lines($0).renderID })
        precondition(ids.count == 4, "Every quadrant of a Drawing must have a unique renderID")
        precondition(abs(d1.lines(.top).bounds.width - 100) < 1e-9 && abs(d1.lines(.top).bounds.height - 50) < 1e-9,
                     "Top quadrant bounds must be exact")
        precondition(abs(d1.lines(.iso).bounds.minX - 10) < 1e-9 && abs(d1.lines(.iso).bounds.height - 100) < 1e-9,
                     "Isometric quadrant bounds must be offset to local quadrant coordinates")

        // 5. Incremental LedgerLogCache reader: initial, unchanged hit, append tail, and truncation fallback.
        let logURL = root.appendingPathComponent("incremental-events.jsonl")
        let line1 = #"{"seq":1,"at_ms":1000,"actor":"alice","prev":"d0","digest":"d1","kind":{"type":"part_created","name":"A"}}"# + "\n"
        let line2 = #"{"seq":2,"at_ms":2000,"actor":"alice","prev":"d1","digest":"d2","kind":{"type":"part_created","name":"B"}}"# + "\n"
        let line3 = #"{"seq":3,"at_ms":3000,"actor":"bob","prev":"d2","digest":"d3","kind":{"type":"quote_recorded"}}"# + "\n"
        try Data(line1.utf8).write(to: logURL)
        defer { try? FileManager.default.removeItem(at: logURL) }
        let c1 = LedgerEvent.readIncremental(from: logURL, cache: LedgerLogCache())
        precondition(c1.events.map(\.seq) == [1] && c1.event(seq: 1)?.actor == "alice" && c1.offset == UInt64(line1.utf8.count),
                     "Initial incremental read parses line 1 and caches byte offset")
        let c1Hit = LedgerEvent.readIncremental(from: logURL, cache: c1)
        precondition(c1Hit == c1, "Unchanged log file returns identical cache")
        let handle = try FileHandle(forWritingTo: logURL)
        try handle.seekToEnd()
        try handle.write(contentsOf: Data((line2 + line3).utf8))
        try handle.close()
        let c2 = LedgerEvent.readIncremental(from: logURL, cache: c1)
        precondition(c2.events.map(\.seq) == [1, 2, 3] && c2.event(seq: 3)?.actor == "bob"
                     && c2.offset == UInt64((line1 + line2 + line3).utf8.count),
                     "Appended lines are read incrementally and indexed by seq")
        // Overwriting with a shorter log forces full re-read fallback.
        try Data(line1.utf8).write(to: logURL)
        let c3 = LedgerEvent.readIncremental(from: logURL, cache: c2)
        precondition(c3.events.map(\.seq) == [1] && c3.event(seq: 2) == nil,
                     "Truncated log falls back cleanly to a full read")
        // A line left after the head by an interrupted writer is cut off by the hub and replaced by
        // different, longer entries. The next read must match a fresh full read, with no trace of it.
        let phantom = #"{"seq":3,"at_ms":3000,"actor":"eve","prev":"d2","digest":"x3","kind":{"type":"quote_recorded"}}"# + "\n"
        let real3 = #"{"seq":3,"at_ms":3500,"actor":"carol","prev":"d2","digest":"r3","kind":{"type":"part_created","name":"Longer C"}}"# + "\n"
        let real4 = #"{"seq":4,"at_ms":4000,"actor":"carol","prev":"r3","digest":"r4","kind":{"type":"quote_recorded"}}"# + "\n"
        let headURL = root.appendingPathComponent("events.head")
        for withHead in [false, true] {
            try Data((line1 + line2).utf8).write(to: logURL)
            if withHead {
                try Data(#"{"seq":2,"digest":"d2"}"#.utf8).write(to: headURL)
            } else {
                try? FileManager.default.removeItem(at: headURL)
            }
            let append = try FileHandle(forWritingTo: logURL)
            try append.seekToEnd()
            try append.write(contentsOf: Data(phantom.utf8))
            try append.close()
            let cached = LedgerEvent.readIncremental(from: logURL, cache: LedgerLogCache())
            precondition(cached.events.map(\.seq) == (withHead ? [1, 2] : [1, 2, 3]),
                         "Only the entries the head commits are cached, and every entry when there is no head")
            let rewrite = try FileHandle(forWritingTo: logURL)
            try rewrite.truncate(atOffset: UInt64((line1 + line2).utf8.count))
            try rewrite.seekToEnd()
            try rewrite.write(contentsOf: Data((real3 + real4).utf8))
            try rewrite.close()
            if withHead { try Data(#"{"seq":4,"digest":"r4"}"#.utf8).write(to: headURL) }
            let reread = LedgerEvent.readIncremental(from: logURL, cache: cached)
            let fresh = LedgerEvent.readIncremental(from: logURL, cache: LedgerLogCache())
            precondition(reread == fresh && reread.events.map(\.digest) == ["d1", "d2", "r3", "r4"]
                         && reread.event(seq: 3)?.actor == "carol",
                         "A rewritten tail is read again in full and holds no phantom entry")
        }
        try? FileManager.default.removeItem(at: headURL)

        // The Design tab's Python check: the build machine has the Command Line Tools, so it finds Python;
        // the message a person sees otherwise names the fix.
        #if !os(Linux)
        precondition(DesignPython.problem() == nil, "This Mac has the Command Line Tools, so the Design tab's Python runs")
        #endif
        precondition(DesignPython.missingMessage.contains("xcode-select --install"),
                     "The message names the command that installs Python")

        // A log of more than one segment: entries go on in `<name>.1.jsonl`, one chain across both.
        let segmentURL = root.appendingPathComponent("incremental-events.1.jsonl")
        try Data((line1 + line2).utf8).write(to: logURL)
        try Data(line3.utf8).write(to: segmentURL)
        defer { try? FileManager.default.removeItem(at: segmentURL) }
        precondition(LedgerEvent.segmentURLs(of: logURL).map(\.path) == [logURL.path, segmentURL.path], "Segments are found in order")
        let s1 = LedgerEvent.readIncremental(from: logURL, cache: c3)
        precondition(s1.events.map(\.seq) == [1, 2, 3] && s1.event(seq: 3)?.actor == "bob",
                     "Every segment is read, in order")
        precondition(LedgerEvent.readIncremental(from: logURL, cache: s1) == s1, "An unchanged log returns the same cache")
        let line4 = #"{"seq":4,"at_ms":4000,"actor":"bob","prev":"d3","digest":"d4","kind":{"type":"quote_recorded"}}"# + "\n"
        let grow = try FileHandle(forWritingTo: segmentURL)
        try grow.seekToEnd()
        try grow.write(contentsOf: Data(line4.utf8))
        try grow.close()
        // Segment 0 overwritten in place: a read of every segment would stop at its first line, so
        // finding every entry shows only the last segment's new bytes were read.
        try Data((String(repeating: "x", count: (line1 + line2).utf8.count - 1) + "\n").utf8).write(to: logURL)
        let s2 = LedgerEvent.readIncremental(from: logURL, cache: s1)
        precondition(s2.events.map(\.seq) == [1, 2, 3, 4] && s2.event(seq: 4)?.digest == "d4",
                     "An entry appended to the last segment is read, and only it")
        precondition(s2.offset == UInt64((line3 + line4).utf8.count), "The cache goes on from the end of the last segment")
        try Data((line1 + line2).utf8).write(to: logURL)
        try Data(#"{"seq":3,"digest":"d3"}"#.utf8).write(to: headURL)
        let s3 = LedgerEvent.readIncremental(from: logURL, cache: s2)
        precondition(s3.events.map(\.seq) == [1, 2, 3], "Only the entries the head commits are kept across segments")
        try? FileManager.default.removeItem(at: headURL)
        try? FileManager.default.removeItem(at: segmentURL)
        precondition(LedgerEvent.readIncremental(from: logURL, cache: s3).events.map(\.seq) == [1, 2],
                     "With one segment again, the log is read as one file")

        // 6. JobEditorItem stable rowIDs across append, middle deletion, and cell edit.
        var item = JobEditorItem(values: ["id": "drill-1"], rows: [["10", "20"], ["30", "40"], ["50", "60"]])
        let beforeIDs = item.identifiedRows.map(\.id)
        precondition(beforeIDs.count == 3 && Set(beforeIDs).count == 3, "Each row receives a unique stable UUID")
        item.removeRow(id: beforeIDs[1])
        precondition(item.identifiedRows.map(\.id) == [beforeIDs[0], beforeIDs[2]]
                     && item.rows == [["10", "20"], ["50", "60"]],
                     "Removing a middle row keeps the surviving rows' exact UUIDs")
        item.setRowCell(id: beforeIDs[2], column: 1, text: "99")
        precondition(item.rowCell(id: beforeIDs[2], column: 1) == "99" && item.rows == [["10", "20"], ["50", "99"]],
                     "Cell edits by row UUID target the surviving row accurately")
        item.appendRow(["70", "80"])
        precondition(item.identifiedRows.count == 3 && item.identifiedRows[0].id == beforeIDs[0]
                     && item.identifiedRows[1].id == beforeIDs[2],
                     "Appending a row preserves existing row UUIDs")
        let sameValues = JobEditorItem(values: ["id": "drill-1"], rows: [["10", "20"], ["50", "99"], ["70", "80"]])
        precondition(item == sameValues, "JobEditorItem equality stays value-based and ignores rowIDs")
    }
}

/// A value a main actor task hands back to the test.
@MainActor final class MainBox<T> {
    var value: T?
}

/// The design change feed, as an agent reads it. The app itself compares the logs' heads (`LogHeads`).
private extension HarnessClient {
    func designChanges(afterSeq: Int, part: String? = nil) throws -> DesignChangePage {
        let reply = try command(["design", "changes"],
                                [.value("after-seq", String(afterSeq))] + (part.map { [.value("part", $0)] } ?? []))
        guard let page = DesignChangePage(metadata: reply.metadata, afterSeq: afterSeq) else {
            throw HarnessError.message("The change feed is not complete: \(reply.summary)")
        }
        return page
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
}

/// One outcome written by a background call and read by the test.
private final class OutcomeBox: @unchecked Sendable {
    private let lock = NSLock()
    private var value: String?

    func set(_ text: String) {
        lock.lock()
        value = text
        lock.unlock()
    }

    func get() -> String? {
        lock.lock()
        defer { lock.unlock() }
        return value
    }
}
