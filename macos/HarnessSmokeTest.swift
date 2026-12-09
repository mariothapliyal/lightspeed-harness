import Foundation

@main
struct HarnessSmokeTest {
    static func main() throws {
        let tinyVolume = 0.04 * 0.03 * 0.02
        precondition(Inspection.formatMeasurement(tinyVolume) ==
                     0.000024.formatted(.number.precision(.fractionLength(6))),
                     "Tiny positive volumes must not round to zero")
        precondition(Inspection.formatMeasurement(20) == 20.formatted(),
                     "Ordinary feature dimensions should remain unchanged")

        let app = URL(fileURLWithPath: CommandLine.arguments[1])
        let root = URL(fileURLWithPath: CommandLine.arguments[2])
        let stlFixture = URL(fileURLWithPath: CommandLine.arguments[3])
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

        print("Packaged harness passed STEP, STL, refusal, failed-inspection and workspace smoke tests.")
    }

    /// Drives the app's workspace path: shop declarations, a part, its checks and a quote.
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
        try JSONEncoder().encode(profile).write(to: profileFile)
        try JSONEncoder().encode(book).write(to: bookFile)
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
        let render = try workspace.render(revision)
        precondition(render.count == 64, "A render should be stored by digest")

        let unchecked = try workspace.checkRequirements(revision)
        precondition(!unchecked.checkPassed, "A part with no requirements cannot pass its check")
        do {
            _ = try workspace.requestQuote(revision, quantity: 4)
            preconditionFailure("A quote needs passing requirement and DFM checks")
        } catch let error as HarnessError {
            precondition(!(error.errorDescription ?? "").isEmpty)
        }

        var state = WorkspaceState(json: try workspace.state())
        guard let inspection = state.latestEvidence("geometry.inspect", for: revision),
              let hole = inspection.features.first else {
            preconditionFailure("The inspection should be recorded with its features")
        }
        let requirement = try workspace.addDimension(
            part: "plate", nominal: "20 mm", upper: "0.05 mm", lower: "0 mm",
            measure: "diameter", feature: hole, said: "Bore 20 mm"
        )
        state = WorkspaceState(json: try workspace.state())
        precondition(state.requirements(for: "plate").contains { $0.id == requirement && !$0.isConfirmed },
                     "A stated dimension stays unconfirmed until a person confirms it")
        _ = try workspace.confirmRequirement(requirement, feature: hole)
        let checked = try workspace.checkRequirements(revision)
        precondition(checked.checkPassed, "The bore is within tolerance")

        let dfm = try workspace.checkDFM(revision)
        precondition(dfm.checkPassed && DFMReport(json: dfm.metadata).capableProfiles == ["example-mill"],
                     "The example mill should be able to make the plate")
        let quote = try workspace.requestQuote(revision, quantity: 4)
        guard let id = quote.metadata["quote"]?.string,
              let price = PriceBreakdown(quote.metadata["record"]?["price"]),
              let total = price.total else {
            preconditionFailure("A quote should carry its price breakdown")
        }
        precondition(total.exGST + total.gst == total.inclGST && price.quantity == 4,
                     "Totals show ex GST, GST and incl GST")
        let fetched = try workspace.getQuote(id)
        precondition(fetched.metadata["status"]?.string == "valid",
                     "A fresh quote should be valid")

        state = WorkspaceState(json: try workspace.state())
        precondition(state.quotes.contains { $0.id == id }, "The quote should be in the workspace state")
        let events = LedgerEvent.read(from: data.appendingPathComponent("workspace/events.jsonl"))
        precondition(events.count == state.seq && events.last?.type == "quote_recorded",
                     "The event log should match the state")
        let verified = try workspace.verify()
        precondition(verified.ok, "The workspace log and files should verify")
    }
}
