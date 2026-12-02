import AppKit
import Foundation
import UniformTypeIdentifiers

/// What a person enters to record a supplier's listing.
struct OfferDraft: Sendable {
    var item: ItemRef
    var supplier = ""
    var url = ""
    var price = ""
    var currency = "NZD"
    var gstIncluded = true
    var packSize = ""
    var packUnit = "each"
    var leadDays = ""
    var capture: URL?

    /// The price in the currency's smallest unit, when one is entered.
    var minorUnits: Int? {
        let text = price.trimmingCharacters(in: .whitespaces)
        guard text.wholeMatch(of: /[0-9]+(\.[0-9]{1,2})?/) != nil, let value = Decimal(string: text) else { return nil }
        let cents = NSDecimalNumber(decimal: value * 100).intValue
        return cents > 0 ? cents : nil
    }

    var isReady: Bool {
        !supplier.trimmingCharacters(in: .whitespaces).isEmpty && url.lowercased().hasPrefix("http") && capture != nil
            && (price.isEmpty || minorUnits != nil)
    }
}

extension WorkspaceStore {
    // MARK: What the hub computes

    /// Something the hub computes for the Products screens. The app shows the
    /// hub's answer as it is; it works nothing out itself.
    func hubInfo(_ key: String, _ work: @escaping @Sendable (HarnessClient) throws -> Reply) -> JSON? {
        if let cached = productInfo[key] {
            // An answer can depend on the clock (an offer expires), and a failure may be passing.
            let age = Date().timeIntervalSince(productInfoAt[key] ?? .distantPast)
            if age < (cached["ok"]?.bool == true ? 120 : 5) { return cached }
        }
        if !productLoading.contains(key), let client {
            productLoading.insert(key)
            let generation = productGeneration
            Task {
                let answer: JSON = await Task.detached {
                    do {
                        let reply = try work(client)
                        return .object([
                            "ok": .bool(true), "summary": .string(reply.summary), "metadata": reply.metadata,
                            "findings": .array(reply.findings.map(JSON.string))
                        ])
                    } catch {
                        return .object([
                            "ok": .bool(false), "summary": .string(error.localizedDescription),
                            "hint": .string((error as? HarnessError)?.recoveryHint ?? "")
                        ])
                    }
                }.value
                self.productLoading.remove(key)
                if generation == self.productGeneration {
                    self.productInfoAt[key] = Date()
                    self.productInfo[key] = answer
                } else {
                    // The log moved on while this was loading; ask again.
                    _ = self.hubInfo(key, work)
                }
            }
        }
        return productInfo[key] ?? productInfoStale[key]
    }

    /// Keeps the last answers on screen while fresh ones load.
    func invalidateProductInfo() {
        productGeneration += 1
        productInfoStale.merge(productInfo) { _, new in new }
        productInfoAt.removeAll()
        productInfo.removeAll()
    }

    private func writeJSON(_ value: JSON, name: String) -> URL? {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("lightspeed-harness", isDirectory: true)
        let file = folder.appendingPathComponent("\(name)-\(UUID().uuidString).json")
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try JSONEncoder().encode(value).write(to: file)
            return file
        } catch {
            banner = Banner(kind: .failure, title: "Could not prepare the request", detail: error.localizedDescription)
            return nil
        }
    }

    // MARK: Products

    func createProduct(name: String, partsList: URL?) async {
        let id = Format.slug(name)
        let made: Bool? = await perform("product", "Creating \(name)…") { client in
            _ = try client.createProduct(id, name: name)
            return true
        }
        guard made == true else { return }
        if let partsList {
            await importPartsList(product: id, file: partsList)
        } else {
            banner = Banner(kind: .success, title: "Created product \(name)")
        }
        route = .product(id)
    }

    func importPartsList(product: String, file: URL) async {
        let reply: Reply? = await perform("product", "Importing \(file.lastPathComponent)…") { client in
            try client.importPartsList(product: product, file: file)
        }
        guard let reply else { return }
        let refused = reply.metadata["refused"]?.array?.count ?? 0
        banner = Banner(
            kind: refused == 0 ? .success : .info,
            title: reply.summary,
            detail: refused == 0 ? nil : reply.findings.prefix(3).joined(separator: " ")
        )
    }

    func chooseAndImportPartsList(product: String) async {
        let panel = NSOpenPanel()
        panel.message = "Choose a parts list: a cad-to-bom bom.toml, a CSV or a Markdown table."
        panel.allowedContentTypes = ["toml", "csv", "md"].compactMap { UTType(filenameExtension: $0) }
        guard panel.runModal() == .OK, let file = panel.url else { return }
        await importPartsList(product: product, file: file)
    }

    func updateProduct(_ id: String) async {
        await perform("product", "Updating to the latest parts…", success: "Recorded a revision that names the latest parts") { client in
            try client.updateProduct(id)
        }
    }

    func exportProduct(revision: String, name: String, format: String, costQuantity: Int?) async {
        let panel = NSSavePanel()
        let ending = format == "markdown" ? "md" : (format == "bom-toml" ? "toml" : "csv")
        panel.nameFieldStringValue = "\(Format.slug(name))-\(costQuantity == nil ? "bom" : "cost").\(ending)"
        guard panel.runModal() == .OK, let file = panel.url else { return }
        await perform("product", "Exporting…", success: "Saved \(file.lastPathComponent)") { client in
            try client.exportProduct(revision, format: format, costQuantity: costQuantity, to: file)
        }
    }

    // MARK: Sourcing

    func declareSourcingPolicy(validityDays: Int, gstPercent: Double, approvers: [String]) async {
        // A change keeps what this form does not show, such as declared exchange rates.
        var fields = state.products.policy?.object ?? [:]
        fields["offer_validity_days"] = .number(Double(validityDays))
        fields["gst_basis_points"] = .number((gstPercent * 100).rounded())
        fields["approvers"] = .array(approvers.map(JSON.string))
        let policy = JSON.object(fields)
        guard let file = writeJSON(policy, name: "sourcing-policy") else { return }
        await perform("sourcing", "Declaring the sourcing policy…", success: "Declared the sourcing policy") { client in
            try client.declareSourcingPolicy(file)
        }
        try? FileManager.default.removeItem(at: file)
    }

    func recordOffer(_ draft: OfferDraft) async {
        guard let capture = draft.capture else { return }
        var spec: [String: JSON] = [
            "item": .object([draft.item.kind: .string(draft.item.reference)]),
            "supplier": .string(draft.supplier.trimmingCharacters(in: .whitespaces)),
            "url": .string(draft.url.trimmingCharacters(in: .whitespaces))
        ]
        if let minor = draft.minorUnits {
            spec["price"] = .object([
                "minor_units": .number(Double(minor)), "currency": .string(draft.currency.uppercased()),
                "gst": .string(draft.gstIncluded ? "included" : "excluded")
            ])
        }
        if !draft.packSize.trimmingCharacters(in: .whitespaces).isEmpty {
            spec["pack"] = .object(["value": .string(draft.packSize.trimmingCharacters(in: .whitespaces)), "unit": .string(draft.packUnit)])
        }
        if let days = Int(draft.leadDays.trimmingCharacters(in: .whitespaces)) {
            spec["lead_time_days"] = .number(Double(days))
        }
        guard let file = writeJSON(.object(spec), name: "offer") else { return }
        let type = UTType(filenameExtension: capture.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        let reply: Reply? = await perform("sourcing", "Recording the offer…") { client in
            try client.recordOffer(spec: file, capture: capture, mediaType: type)
        }
        try? FileManager.default.removeItem(at: file)
        if let reply { banner = Banner(kind: .success, title: reply.summary) }
    }

    func approveOffer(_ offer: String) async {
        await perform("sourcing", "Approving the alternate…", success: "Approved the alternate") { try $0.approveOffer(offer) }
    }

    func rejectOffer(_ offer: String, reason: String) async {
        await perform("sourcing", "Rejecting the offer…", success: "Rejected the offer") { try $0.rejectOffer(offer, reason: reason) }
    }

    // MARK: Builds

    func startBuild(product: ProductRecord, revision: String, quantity: Int) async -> String? {
        let taken = Set(state.products.builds.map(\.id))
        var number = state.products.builds(of: product).count + 1
        var id = "\(product.id.prefix(52))-b\(number)"
        while taken.contains(id) {
            number += 1
            id = "\(product.id.prefix(52))-b\(number)"
        }
        let build = id
        let reply: Reply? = await perform("build", "Starting build \(build)…", success: "Started build \(build)") { client in
            try client.startBuild(build, revision: revision, quantity: quantity)
        }
        return reply == nil ? nil : build
    }

    func setBuildStatus(build: String, line: BuildLineRecord, status: String, source: BuildSource?) async {
        await perform("build:\(build)", "Updating the line…") { client in
            try client.setBuildStatus(build, item: line.item, unit: line.unit, route: line.route, status: status, source: source)
        }
    }

    func finishBuild(_ build: String) async {
        await perform("build:\(build)", "Finishing the build…", success: "Finished build \(build)") { try $0.finishBuild(build) }
    }

    // MARK: Requirements

    func runProductChecks(_ revision: String) async {
        let reply: Reply? = await perform("checks:\(revision)", "Running the hub's checks…") { try $0.runProductChecks(revision) }
        if let reply {
            banner = Banner(kind: reply.checkPassed ? .success : .info, title: reply.summary)
        }
    }

    func confirmProductRequirement(_ requirement: String) async {
        await perform("requirement", "Confirming the requirement…", success: "Confirmed the requirement") { client in
            try client.confirmProductRequirement(requirement)
        }
    }

    func answerAssumption(_ assumption: String, answer: String?) async {
        await perform("assumption", "Recording the answer…", success: answer == nil ? "Confirmed the assumption" : "Recorded a different answer") { client in
            try client.answerAssumption(assumption, answer: answer)
        }
    }
}
