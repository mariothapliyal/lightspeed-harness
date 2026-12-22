import AppKit
import Foundation
import UniformTypeIdentifiers

/// Limits how many background `lsh` queries run concurrently so large pages (such as a BOM with
/// dozens of bought lines) do not spawn an unbounded burst of child processes at once.
actor ConcurrencyGate {
    private let limit: Int
    private var active = 0
    private var waiters: [CheckedContinuation<Void, Never>] = []

    init(limit: Int) {
        self.limit = max(1, limit)
    }

    func acquire() async {
        if active < limit {
            active += 1
            return
        }
        await withCheckedContinuation { continuation in
            waiters.append(continuation)
        }
    }

    func release() {
        if !waiters.isEmpty {
            let next = waiters.removeFirst()
            next.resume()
        } else if active > 0 {
            active -= 1
        }
    }
}

extension WorkspaceStore {
    // MARK: What the hub computes

    /// Something the hub computes for the Products screens. The app shows the
    /// hub's answer as it is; it works nothing out itself.
    func hubInfo(_ key: String, _ work: @escaping @Sendable (HarnessClient) throws -> Reply) -> JSON? {
        if hubCache.needsLoad(key, now: Date()), let client {
            let generation = hubCache.startLoad(key)
            let gate = hubGate
            Task {
                await gate.acquire()
                let outcome: HubOutcome = await Task.detached {
                    do {
                        let reply = try work(client)
                        return .answer(.object([
                            "ok": .bool(true), "summary": .string(reply.summary), "metadata": reply.metadata,
                            "findings": .array(reply.findings.map(JSON.string))
                        ]))
                    } catch HarnessError.refused(let summary, let hint, let findings) {
                        return .answer(.object([
                            "ok": .bool(false), "summary": .string(summary), "hint": .string(hint ?? ""),
                            "findings": .array(findings.map(JSON.string))
                        ]))
                    } catch {
                        return .failure(error.localizedDescription)
                    }
                }.value
                await gate.release()
                self.objectWillChange.send()
                let applied = self.hubCache.finish(key, outcome, generation: generation, now: Date())
                if applied, case .failure = outcome {
                    // Ask again once the retry time has passed, if a view still shows this.
                    try? await Task.sleep(nanoseconds: 5_200_000_000)
                    self.objectWillChange.send()
                }
            }
        }
        return hubCache.shown(key)
    }

    /// Keeps the last answers on screen while fresh ones load.
    func invalidateProductInfo() {
        objectWillChange.send()
        hubCache.invalidate()
    }

    /// Where a product revision stands at the gates, as the hub judges it now.
    func gateAnswer(_ revision: String) -> JSON? {
        hubInfo("gate-show:\(tenant):\(revision)") { try $0.gateShow(revision) }
    }

    // MARK: Products

    /// Creates a product under the identifier the person chose. True when it was recorded.
    func createProduct(id: String, name: String, partsList: URL?, reason: String? = nil) async -> Bool {
        let made: Bool? = await perform("product", "Creating \(name)…") { client in
            _ = try client.createProduct(id, name: name)
            return true
        }
        guard made == true else { return false }
        route = .product(id)
        if let partsList {
            _ = await importPartsList(product: id, file: partsList, reason: reason)
        } else {
            banner = Banner(kind: .success, title: "Created product \(name)")
        }
        return true
    }

    /// Adds a parts list as a new revision of the product's latest revision, and shows that revision.
    func importPartsList(product: String, file: URL, reason: String? = nil) async -> Bool {
        let reply: Reply? = await perform("product", "Importing \(file.lastPathComponent)…") { client in
            try client.importPartsList(product: product, file: file, reason: reason)
        }
        guard let reply else { return false }
        showRecordedRevision(reply, product: product)
        let refused = reply.metadata["refused"]?.array?.count ?? 0
        banner = Banner(
            kind: refused == 0 ? .success : .info,
            title: reply.summary,
            detail: refused == 0 ? nil : reply.findings.prefix(3).joined(separator: " ")
        )
        return true
    }

    func choosePartsList() -> URL? {
        let panel = NSOpenPanel()
        panel.message = "Choose a parts list: a cad-to-bom bom.toml, a CSV or a Markdown table."
        panel.allowedContentTypes = ["toml", "csv", "md"].compactMap { UTType(filenameExtension: $0) }
        guard panel.runModal() == .OK else { return nil }
        return panel.url
    }

    func updateProduct(_ id: String, reason: String? = nil) async -> Bool {
        let reply: Reply? = await perform("product", "Updating to the latest parts…",
                                          success: "Recorded a revision that names the latest parts") { client in
            try client.updateProduct(id, reason: reason)
        }
        guard let reply else { return false }
        showRecordedRevision(reply, product: id)
        return true
    }

    /// After a command records a product revision, the page shows that revision.
    private func showRecordedRevision(_ reply: Reply, product: String) {
        if let revision = reply.metadata["product_revision"]?.string {
            selectedRevision["product:\(product)"] = revision
        }
    }

    func exportProduct(revision: String, name: String, format: String, costQuantity: Int?) async {
        let panel = NSSavePanel()
        let ending = format == "markdown" ? "md" : (format == "bom-toml" ? "toml" : "csv")
        panel.nameFieldStringValue = "\(Format.slug(name, fallback: "product"))-\(costQuantity == nil ? "bom" : "cost").\(ending)"
        guard panel.runModal() == .OK, let file = panel.url else { return }
        await perform("product", "Exporting…", success: "Saved \(file.lastPathComponent)") { client in
            try client.exportProduct(revision, format: format, costQuantity: costQuantity, to: file)
        }
    }

    // MARK: Sourcing

    /// `started` is the policy the form began from, nil for a first one: nothing is sent when another is now declared.
    func declareSourcingPolicy(validityDays: Int, gstBasisPoints: Int, approvers: [String], startedFrom started: JSON?) async -> Bool {
        let policy = SourcingPolicyForm.json(
            keeping: started, validityDays: validityDays, gstBasisPoints: gstBasisPoints, approvers: approvers
        )
        guard let file = writeDeclaration(policy, name: "sourcing-policy") else { return false }
        let done: Reply? = await perform("sourcing", "Declaring the sourcing policy…", success: "Declared the sourcing policy") { client in
            let now = WorkspaceState(json: try client.state()).products.policy
            try DeclarationBasis.check("The sourcing policy", started: started, now: now)
            return try client.declareSourcingPolicy(file)
        }
        try? FileManager.default.removeItem(at: file)
        return done != nil
    }

    func recordOffer(_ draft: OfferDraft) async -> Bool {
        guard draft.isReady, let capture = draft.capture, let mediaType = draft.captureMediaType,
              let file = writeDeclaration(draft.spec, name: "offer") else { return false }
        let reply: Reply? = await perform("sourcing", "Recording the offer…") { client in
            try client.recordOffer(spec: file, capture: capture, mediaType: mediaType)
        }
        try? FileManager.default.removeItem(at: file)
        if let reply { banner = Banner(kind: .success, title: reply.summary) }
        return reply != nil
    }

    func approveOffer(_ offer: String) async {
        await perform("sourcing", "Approving the alternate…", success: "Approved the alternate") { try $0.approveOffer(offer) }
    }

    func rejectOffer(_ offer: String, reason: String) async -> Bool {
        await perform("sourcing", "Rejecting the offer…", success: "Rejected the offer") { try $0.rejectOffer(offer, reason: reason) } != nil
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

    @discardableResult
    func setBuildStatus(build: String, line: BuildLineRecord, status: String, source: BuildSource?) async -> Bool {
        await perform("build:\(build)", "Updating the line…") { client in
            try client.setBuildStatus(build, item: line.item, unit: line.unit, route: line.route, status: status, source: source)
        } != nil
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

    @discardableResult
    func answerAssumption(_ assumption: String, answer: String?) async -> Bool {
        await perform("assumption", "Recording the answer…", success: answer == nil ? "Confirmed the assumption" : "Recorded a different answer") { client in
            try client.answerAssumption(assumption, answer: answer)
        } != nil
    }
}
