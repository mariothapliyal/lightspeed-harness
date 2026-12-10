import Foundation

// Tools are the shop's records: machines are declared only in the shop tenant, so every
// tooling read and command runs as the shop. The app shows the hub's answer and decides nothing.

extension WorkspaceStore {
    /// The hub's overview of the shop's tools: every assembly, machine station, definition and serial.
    var toolsAnswer: JSON? {
        let shop = shopTenant
        return hubInfo("tools:\(shop)") { try $0.with(tenant: shop).toolingOverview() }
    }

    /// The hub's full record of one assembly.
    func toolAnswer(_ assembly: String) -> JSON? {
        let shop = shopTenant
        return hubInfo("tool:\(shop):\(assembly)") { try $0.with(tenant: shop).toolingShow(assembly) }
    }

    /// The overview as records, once the hub has answered.
    var toolsOverview: ToolsOverview? {
        guard let answer = toolsAnswer, answer["ok"]?.bool == true else { return nil }
        return ToolsOverview(metadata: answer["metadata"] ?? .null)
    }

    /// Runs one tooling command as the shop. The banner carries the hub's summary and, when the
    /// command worked but the hub found something (out of tolerance, past a life limit, not yet
    /// measured), each finding: that is the result that matters.
    @discardableResult
    func runTooling(_ message: String, _ work: @escaping @Sendable (HarnessClient) throws -> Reply) async -> Reply? {
        guard let shopClient else {
            banner = Banner(kind: .failure, title: "This copy of the app is missing its bundled harness.")
            return nil
        }
        let reply: Reply? = await perform("tools", message, as: shopClient, work)
        if let reply {
            banner = Banner(kind: reply.findings.isEmpty ? .success : .info, title: reply.summary,
                            detail: reply.findings.isEmpty ? nil : reply.findings.joined(separator: " "))
        }
        return reply
    }

    func measureTool(_ assembly: String, _ draft: ToolMeasureDraft) async -> Bool {
        await runTooling("Recording the measurement…") { try $0.measureTool(assembly, draft) } != nil
    }

    func loadTool(_ assembly: String, machine: String, station: Int) async -> Bool {
        await runTooling("Loading \(assembly)…") { try $0.loadTool(assembly, machine: machine, station: station) } != nil
    }

    func unloadTool(_ assembly: String) async {
        await runTooling("Unloading \(assembly)…") { try $0.unloadTool(assembly) }
    }

    func dismantleTool(_ assembly: String, reason: String) async -> Bool {
        await runTooling("Dismantling \(assembly)…") { try $0.dismantleTool(assembly, reason: reason) } != nil
    }

    func setToolStatus(serial: String, status: String, reason: String) async -> Bool {
        await runTooling("Changing the status of \(serial)…") { try $0.setToolStatus(serial: serial, status: status, reason: reason) } != nil
    }

    func recordToolUse(serial: String, _ draft: ToolAmountDraft) async -> Bool {
        await runTooling("Recording use…") { try $0.recordToolUse(serial: serial, draft) } != nil
    }

    func setToolLife(serial: String, _ draft: ToolAmountDraft) async -> Bool {
        await runTooling("Setting the life limit…") { try $0.setToolLife(serial: serial, draft) } != nil
    }

    /// Puts a cutter in a holder, then shows the new assembly.
    func assembleTool(_ draft: AssemblyDraft) async -> Bool {
        guard let spec = draft.spec, let file = writeDeclaration(spec, name: "assembly") else { return false }
        defer { try? FileManager.default.removeItem(at: file) }
        let id = draft.id
        guard await runTooling("Assembling \(id)…", { try $0.assembleTool(id, spec: file) }) != nil else { return false }
        route = .tool(id)
        return true
    }

    /// Asks the hub whether every tool named is loaded on the machine and usable. Writes nothing.
    func checkJob(machine: String, tools: [JobToolPick]) async -> Reply? {
        guard let shopClient else { return nil }
        let reply: Reply? = await perform("tools:check", "Checking the job's tools…", as: shopClient, changesState: false) { client in
            try client.checkJob(machine: machine, tools: tools)
        }
        if let reply { banner = Banner(kind: reply.checkPassed ? .success : .info, title: reply.summary) }
        return reply
    }
}
