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

        // A hub number that an Int cannot hold exactly is not shown as one.
        precondition(JSON.number(1.8446744073709552e19).int == nil, "A u64 above Int.max must not trap")
        precondition(JSON.number(9_007_199_254_740_994).int == nil, "Above 2^53 the digits are already lost")
        precondition(JSON.number(2.5).int == nil && JSON.number(.nan).int == nil, "A fraction is not a whole number")
        precondition(JSON.number(42).int == 42 && JSON.number(-7).int == -7, "Whole numbers read as they are")
        precondition(Format.whole(1e300) == nil && Format.whole(.infinity) == nil && Format.whole(12.9) == 12,
                     "A computed figure out of range is not known")
        precondition(Format.cents(fromDecimalText: "1e300") == nil && Format.cents(fromDecimalText: "12.5") == 1250,
                     "A typed amount that cannot be held is refused")

        // A read is applied only when it is the newest one and for the workspace now shown.
        var order = ReadOrder()
        let older = order.next(workspace: "a")
        let newer = order.next(workspace: "a")
        precondition(!order.isCurrent(older, workspace: "a") && order.isCurrent(newer, workspace: "a"),
                     "An older read finishing last is dropped")
        precondition(!order.isCurrent(newer, workspace: "b"), "A read for another workspace is dropped")

        try hubCacheRules()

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
        precondition(report.features.contains { $0.kind == "hole" && abs($0.diameter_mm - 20) < 1e-9 },
                     "The sample should have a 20 mm hole")
        precondition(!report.findings.isEmpty, "The single-method warning must be shown")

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

        print("Packaged harness passed STEP, STL, refusal, failed-inspection, workspace and product smoke tests.")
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
        do {
            _ = try workspace.productCost(productRevision, quantity: 1)
            preconditionFailure("A cost needs a declared sourcing policy")
        } catch let error as HarnessError {
            precondition(!(error.errorDescription ?? "").isEmpty)
        }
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

        _ = try workspace.startBuild("stand-b1", revision: productRevision, quantity: 2)
        state = WorkspaceState(json: try workspace.state())
        guard let build = state.products.builds.first, let buildLine = build.lines.first else {
            preconditionFailure("The build and its frozen lines should be in the workspace state")
        }
        precondition(buildLine.need == "8" && buildLine.status == "to_get", "Two units need eight screws")
        do {
            _ = try workspace.setBuildStatus("stand-b1", item: buildLine.item, unit: buildLine.unit, route: buildLine.route,
                                             status: "received", source: nil)
            preconditionFailure("A line is in hand only with a source")
        } catch let error as HarnessError {
            precondition(!(error.errorDescription ?? "").isEmpty)
        }
        _ = try workspace.setBuildStatus("stand-b1", item: buildLine.item, unit: buildLine.unit, route: buildLine.route,
                                         status: "received", source: .stock("Bin 12"))
        _ = try workspace.finishBuild("stand-b1")
        let built = try workspace.asBuilt("stand-b1")
        precondition(built.metadata["all_lines_in_hand"]?.bool == true && built.metadata["differences"]?.array?.isEmpty == true,
                     "The as-built view should show every line in hand")
        let matrix = try workspace.requirementMatrix(productRevision)
        precondition(matrix.metadata["all_verified"]?.bool == false, "A product with no requirement is not verified")
        state = WorkspaceState(json: try workspace.state())
        precondition(state.products.builds.first?.finished == true, "The finished build should be in the workspace state")
        let productEvents = LedgerEvent.read(from: data.appendingPathComponent("workspace/events.jsonl"))
        precondition(productEvents.count == state.seq && productEvents.contains { $0.title == "Created product Stand" },
                     "Product events should read as sentences in the log")
    }
}
