import SwiftUI
import UniformTypeIdentifiers
import WebKit

struct DesignPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        DesignWorkspace(editor: store.designEditor, dark: colorScheme == .dark)
    }
}

private struct DesignWorkspace: View {
    @EnvironmentObject private var store: WorkspaceStore
    @ObservedObject var editor: DesignEditor
    let dark: Bool
    @State private var replacement: DesignReplacement?
    @State private var draftToSave: String?
    @State private var declining: DesignProposal?
    @State private var declineReason = ""
    @State private var requestDraft: DesignRequestDraft?

    var body: some View {
        let content = AnyView(workspaceContent)
        content
        .task(id: editor.ready ? dark : nil) {
            if editor.ready { _ = try? await editor.request("ui.set", ["dark": dark]) }
        }
        .task(id: editor.session) {
            let session = editor.session
            while !Task.isCancelled, session == editor.session {
                if editor.ready { try? await editor.refreshDocument() }
                try? await Task.sleep(for: .milliseconds(400))
            }
        }
        // The designs stay open behind the other pages: note what the last edits left unsaved.
        .onDisappear { Task { try? await editor.refreshDocument() } }
        .task(id: DesignTargetPublication(workspace: store.workspaceKey, targets: agentTargets)) {
            await publishAgentTargets()
        }
        .task(id: automaticProposal?.id) {
            considerAutomaticProposal()
        }
        .confirmationDialog("Replace the current design?", isPresented: Binding(
            get: { replacement != nil },
            set: { if !$0 { replacement = nil } }
        ), presenting: replacement) { replacement in
            Button("Discard changes and continue", role: .destructive) {
                run { session in try await open(replacement, session: session) }
            }
        } message: {
            _ in Text("Unsaved changes to the current design will be lost.")
        }
        .confirmationDialog("Save your draft before adopting?", isPresented: Binding(
            get: { draftToSave != nil },
            set: { if !$0 { draftToSave = nil } }
        ), presenting: draftToSave) { document in
            Button("Save draft first") {
                run { session in
                    try await editor.activateDocument(document)
                    guard editor.session == session else { return }
                    try await save(expectedDocument: document)
                }
            }
            Button("Keep my draft", role: .cancel) {}
        } message: { _ in
            Text("Adoption is blocked while there are unsaved edits. Save your draft to the harness, then review the proposal again, or keep your draft open without adopting.")
        }
        .alert("Decline proposal?", isPresented: Binding(
            get: { declining != nil },
            set: { if !$0 { declining = nil } }
        ), presenting: declining) { proposal in
            TextField("Reason (optional)", text: $declineReason)
            Button("Decline", role: .destructive) {
                let reason = declineReason.trimmingCharacters(in: .whitespacesAndNewlines)
                run { _ in
                    _ = await store.perform("design-decline", "Declining proposal…", success: "Proposal declined") {
                        try $0.declineDesignProposal(proposal.id, reason: reason.isEmpty ? nil : reason)
                    }
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Declining closes the proposal without changing the current revision.")
        }
        .sheet(item: $requestDraft) { draft in
            DesignRequestSheet(draft: draft)
        }
        .onChange(of: editor.session) { _ in
            replacement = nil
            draftToSave = nil
            declining = nil
            requestDraft = nil
        }
    }

    private var workspaceContent: some View {
        VStack(spacing: 0) {
            toolbar
            if let failure = editor.failure {
                Text(failure).foregroundStyle(Palette.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
            if let note = store.designAutoApplyNote {
                AlertRow(text: "Live auto-apply paused: \(note)", tone: .warning)
                    .padding(.horizontal, 16).padding(.vertical, 6)
            }
            Divider()
            editorPane
        }
    }

    private var toolbar: some View {
        let actionsDisabled = !editor.ready || editor.busy
        return HStack(spacing: 10) {
            Text("Design").font(Typeface.headline).foregroundStyle(Palette.text)
            Menu("Open in Design") {
                let revisions = store.state.designRevisions(events: store.events)
                Menu("Harness revision") {
                    if revisions.isEmpty { Text("No design or STEP revisions") }
                    ForEach(revisions) { revision in
                        Button("\(revision.name) · Revision \(revision.number)") { select(.revision(revision)) }
                    }
                }
                Button("Import STEP file…", action: chooseModel)
            }
            .disabled(actionsDisabled)
            Spacer()
            Toggle("Live auto-apply", isOn: Binding(
                get: { store.designAutoApply != nil },
                set: { store.setDesignAutoApply($0) }
            ))
            .toggleStyle(.switch).controlSize(.small)
            .tint(Palette.accent)
            .disabled(store.designAutoApply == nil &&
                      (actionsDisabled || !store.canEnableDesignAutoApply || store.isStartingDesignAutoApply))
            .help("Adopt new checked proposals as \(store.actor) while Design is open and has no unsaved edits.")
            if editor.busy || store.isStartingDesignAutoApply { ProgressView().controlSize(.small) }
            if !editor.ready, editor.failure == nil {
                Text("Starting editor…").foregroundStyle(Palette.secondary)
            }
            if editor.isPreview {
                Text("Proposal preview").font(Typeface.caption).foregroundStyle(Palette.secondary)
            } else if editor.documentVisible {
                Button("Request agent fix", action: startRequest)
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(actionsDisabled || requestPins.isEmpty)
                Button("Save to harness") { run { _ in try await save() } }
                    .buttonStyle(.borderedProminent)
                    .disabled(actionsDisabled)
            }
            Button { store.toggleDesignFullScreen() } label: {
                Label(store.designFullScreenTitle, systemImage: store.designFullScreen
                      ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right")
                    .labelStyle(.iconOnly)
            }
            .help("\(store.designFullScreenTitle) (⇧⌘F)")
        }
        .padding(.horizontal, 16)
        .padding(.leading, store.designFullScreen ? 64 : 0)
        .padding(.vertical, 9)
        .background(Palette.card)
    }

    private func publishAgentTargets() async {
        let targets = agentTargets
        let scope = store.workspaceKey
        guard let client = store.client else { return }
        while !Task.isCancelled, scope == store.workspaceKey, store.route == .design {
            do { try client.publishDesignTargets(targets) }
            catch {
                store.banner = Banner(error: error)
                return
            }
            if targets.isEmpty { return }
            try? await Task.sleep(for: .seconds(2))
        }
    }

    private func considerAutomaticProposal() {
        guard !Task.isCancelled, let proposal = automaticProposal else { return }
        editor.markAutoPreviewed(proposal.id)
        run { session in
            if let mode = store.designAutoApply,
               mode.next(in: store.designProposals, events: store.events,
                         openRevisions: editor.openSavedRevisions)?.id == proposal.id {
                if await autoApply(proposal, session: session, mode: mode.id) { return }
            }
            try await openPreview(proposal, session: session, automatically: true)
        }
    }

    private var editorPane: some View {
        HStack(spacing: 0) {
            DesignEditorView(editor: editor)
                .id(editor.session)
                .allowsHitTesting(!editor.busy)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            if !store.designFullScreen, editor.documentVisible || !store.designProposals.isEmpty || !store.designRequests.isEmpty {
                Divider()
                DesignResultsPanel(results: editor.results, actionsDisabled: !editor.ready || editor.busy,
                                   preview: { preview($0) }, adopt: adopt, decline: { proposal in
                                       declineReason = ""
                                       declining = proposal
                                   }, agentPins: requestPins, sendPrompt: sendPrompt, connectClaude: connectClaude)
                    .frame(width: 328)
            }
        }
    }

    private var requestPins: [DesignRequestDraft.Pin] {
        guard editor.documentVisible, !editor.isPreview else { return [] }
        return (editor.results?.bodies ?? []).compactMap { body in
            guard let revision = store.state.revisions[body.revision],
                  let part = store.state.part(revision.part),
                  let index = part.revisions.firstIndex(of: body.revision) else { return nil }
            return .init(id: body.revision, part: part.id, name: part.name, body: body.name, number: index + 1)
        }
    }

    private func startRequest() {
        run { session in
            requestDraft = try await captureRequest(session: session)
        }
    }

    private var agentTargets: [DesignAgentTarget] {
        store.state.designAgentTargets(savedRevisions: editor.openSavedRevisions)
    }

    private var automaticProposal: DesignProposal? {
        guard store.route == .design, editor.ready, !editor.busy,
              replacement == nil, draftToSave == nil, declining == nil, requestDraft == nil else { return nil }
        if let proposal = store.designAutoApply?.next(in: store.designProposals, events: store.events,
                                                     openRevisions: editor.openSavedRevisions) {
            return proposal
        }
        return store.state.liveDesignProposal(in: agentTargets, excluding: editor.autoPreviewed)
    }

    private func connectClaude() {
        run { session in
            let worker = try bundledWorker()
            guard await store.connectClaudeDesktop(worker: worker), editor.session == session else { return }
            try store.client?.publishDesignTargets(agentTargets)
        }
    }

    private func sendPrompt(_ draft: DesignAgentDraft, _ runner: DesignAgentRunner?, _ claude: Bool) {
        run { session in
            guard let captured = try await captureRequest(session: session, includeTarget: draft.includeTarget),
                  let pin = captured.pins.first(where: { $0.id == (draft.revision.isEmpty ? captured.preferred : draft.revision) }) else {
                throw HarnessError.message("The active design changed. Open or save the design and choose its revision again.")
            }
            let target = pin.id == captured.preferred ? captured.target : nil
            store.submitDesignAgent(.init(part: pin.part, revision: pin.id, goal: draft.goalText, target: target),
                                    worker: try bundledWorker(), runner: runner, claude: claude)
        }
    }

    private func captureRequest(session: UUID, includeTarget: Bool = true) async throws -> DesignRequestDraft? {
        try await editor.refreshDocument()
        let pins = requestPins
        guard let document = editor.active?.activeID, let first = pins.first,
              let record = editor.record(for: document), editor.session == session else { return nil }
        var pin = first
        var target: DesignTarget?
        if let before = try? await editor.request("document.revision"),
           before["document_id"]?.string == document, before["revision"]?.int == record.editorRevision,
           let selection = try? await editor.request("engine.execute", ["command": "selection.get"]),
           let picked = selection["items"]?.array?.lazy.compactMap({ SolidCraftTarget($0) }).first,
           let after = try? await editor.request("document.revision"), after == before {
            if let body = picked.body {
                if let matched = pins.first(where: { DesignOutput.name(for: $0.body) == DesignOutput.name(for: body) }) {
                    pin = matched
                    if includeTarget { target = picked.target }
                }
            } else if includeTarget {
                target = picked.target
            }
        }
        guard editor.session == session else { return nil }
        let after = try await editor.request("document.revision")
        guard editor.session == session, after["document_id"]?.string == document,
              editor.record(for: document)?.editorRevision == record.editorRevision else { return nil }
        if after["revision"]?.int != record.editorRevision { target = nil }
        return .init(pins: pins, preferred: pin.id, target: target)
    }

    private func chooseModel() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = ["step", "stp"].compactMap { UTType(filenameExtension: $0) }
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.message = "Choose a STEP file to open in Design"
        if panel.runModal() == .OK, let file = panel.url { select(.file(file)) }
    }

    private func select(_ action: DesignStartAction) {
        run { session in
            let documents = try await editor.request("engine.execute", ["command": "document.list"])
            let revision = try await editor.request("document.revision")
            guard editor.session == session else { return }
            guard let active = documents["documents"]?.array?.first(where: { $0["active"]?.bool == true }),
                  let document = active["document_id"]?.string, revision["document_id"]?.string == document,
                  let version = revision["revision"]?.int else {
                throw HarnessError.message("The active design changed. Choose the file or revision again.")
            }
            let opening = DesignReplacement(action: action, document: document, revision: version)
            if active["dirty"]?.bool != false {
                replacement = opening
            } else {
                try await open(opening, session: session)
            }
        }
    }

    private func run(_ action: @escaping @MainActor (UUID) async throws -> Void) {
        guard editor.ready, !editor.busy else { return }
        editor.busy = true
        editor.resignEditorFocus()
        let session = editor.session
        Task {
            defer { if editor.session == session { editor.busy = false } }
            do { try await action(session) }
            catch { if editor.session == session { store.banner = Banner(error: error) } }
        }
    }

    private func preview(_ proposal: DesignProposal) {
        run { session in try await openPreview(proposal, session: session, automatically: false) }
    }

    private func openPreview(_ proposal: DesignProposal, session: UUID, automatically: Bool) async throws {
        guard editor.session == session else { return }
        guard let client = store.client else { throw HarnessError.message(Banner.missingHarnessText) }
        let name = store.state.part(proposal.part)?.name ?? proposal.part
        let worker = try bundledWorker()
        if try await editor.showPreview(proposal.id, activate: !automatically) { return }
        let opened = try await Task.detached { try client.openDesign(proposal.input, worker: worker) }.value
        guard editor.session == session else { return }
        if automatically {
            try await editor.refreshDocument()
            guard store.route == .design, editor.session == session,
                  editor.openSavedRevisions.contains(proposal.base),
                  store.designProposals.contains(where: { $0.id == proposal.id }) else { return }
        }
        try await editor.preview(opened.text, name: "Proposal preview · \(name)", proposal: proposal.id)
    }

    private func autoApply(_ proposal: DesignProposal, session: UUID, mode: UUID) async -> Bool {
        guard let client = store.client else { return false }
        let verification = await Task.detached { try? client.designProposalVerification(proposal) }.value
        guard editor.session == session, store.route == .design, store.actor == client.actor,
              store.designAutoApply?.id == mode else { return false }
        store.markDesignAutoApplyReviewed(proposal.id)
        let documents: SolidCraftDocuments
        do { documents = try await editor.documents() }
        catch {
            if editor.session == session, store.actor == client.actor, store.designAutoApply?.id == mode {
                store.noteDesignAutoApplyPause("The editor could not check for unsaved edits.")
            }
            return false
        }
        guard editor.session == session, store.route == .design, store.actor == client.actor,
              store.designAutoApply?.id == mode, store.canEnableDesignAutoApply,
              store.designProposals.contains(where: { $0.id == proposal.id }),
              editor.openSavedRevisions.contains(proposal.base) else { return false }
        let check = DesignAutoApply.check(base: proposal.base, current: store.state.part(proposal.part)?.revisions.last,
                                          dirty: !documents.dirtyIDs.isEmpty, report: verification)
        if let reason = check.reason {
            store.noteDesignAutoApplyPause(reason)
            return false
        }
        let applied = await recordAdoption(proposal, session: session, client: client)
        if editor.session == session, store.actor == client.actor, store.designAutoApply?.id == mode {
            store.noteDesignAutoApplyPause(applied ? nil : "The hub refused adoption. Review the proposal in the inbox.")
        }
        return applied
    }

    private func adopt(_ proposal: DesignProposal) {
        run { session in
            let documents = try await editor.documents()
            guard editor.session == session else { return }
            if let draft = documents.dirtyIDs.first(where: { !editor.isPreview($0) }) {
                draftToSave = draft
                return
            }
            guard documents.dirtyIDs.isEmpty else {
                throw HarnessError.message("A proposal preview has unsaved edits. Undo the edits or close the preview before adopting.")
            }
            guard let client = store.client else { throw HarnessError.message(Banner.missingHarnessText) }
            _ = await recordAdoption(proposal, session: session, client: client)
        }
    }

    private func recordAdoption(_ proposal: DesignProposal, session: UUID, client: HarnessClient) async -> Bool {
        let reply = await store.perform("design-adopt", "Adopting proposal…", success: "Proposal adopted", as: client) {
            try $0.adoptDesignProposal(proposal.id)
        }
        guard reply != nil else { return false }
        guard editor.session == session else { return true }
        do {
            guard let revision = store.state.adoptedDesignRevision(proposal.id) else {
                throw HarnessError.message("The adopted revision is not available in the workspace yet.")
            }
            let worker = try bundledWorker()
            let opened = try await Task.detached { try client.openDesign(revision.input, worker: worker) }.value
            guard editor.session == session else { return true }
            try await editor.openAdoption(opened.text, name: revision.name,
                                          source: opened.source ?? proposal.source())
            store.designAgentDraft.revision = ""
        } catch {
            guard editor.session == session else { return true }
            store.banner = Banner(kind: .info, title: "Proposal adopted",
                                  detail: "Open the adopted revision from Harness revision. \(error.localizedDescription)")
        }
        return true
    }

    private func open(_ replacement: DesignReplacement, session: UUID) async throws {
        let worker = try bundledWorker()
        let text: String
        let name: String
        var source: DesignSourceRecord?
        switch replacement.action {
        case .revision(let revision):
            guard let client = store.client else { throw HarnessError.message(Banner.missingHarnessText) }
            let opened = try await Task.detached { try client.openDesign(revision.input, worker: worker) }.value
            text = opened.text
            source = opened.source
            name = revision.name
        case .file(let file):
            text = try await Task.detached { try DesignModelImport.step(file, worker: worker) }.value
            name = file.deletingPathExtension().lastPathComponent
        }
        guard editor.session == session else { return }
        let current = try await editor.request("document.revision")
        guard editor.session == session else { return }
        guard current["document_id"]?.string == replacement.document,
              current["revision"]?.int == replacement.revision else {
            throw HarnessError.message("The active design changed. Choose the file or revision again.")
        }
        let imported = try await editor.request("document.import", ["text": text, "name": name])
        guard editor.session == session else { return }
        let active = try await editor.request("document.revision")
        guard editor.session == session else { return }
        editor.forgetDocument(replacement.document)
        try await editor.refreshDocument()
        guard editor.session == session else { return }
        if case .revision(let selected) = replacement.action,
           let document = active["document_id"]?.string,
           let revision = imported["revision"]?.int, active["revision"]?.int == revision {
            let output = store.state.designProposals[selected.id]?.output ?? name
            let results = source?.results ?? DesignResults(
                outputs: .object([output: .object(["revision": .string(selected.id)])]), findings: [])
            editor.record(.init(outputs: source?.outputs ?? [:], baseRevisions: source?.baseRevisions ?? [:],
                                materials: source?.materials ?? [:], results: results, editorRevision: revision),
                          for: document)
        }
    }

    private func bundledWorker() throws -> URL {
        guard let worker = Bundle.main.resourceURL?.appendingPathComponent("DesignWorker") else {
            throw HarnessError.message("This copy of the app is missing its bundled design worker.")
        }
        return worker
    }

    private func save(expectedDocument: String? = nil) async throws {
        let session = editor.session
        try await editor.refreshDocument()
        guard editor.session == session, editor.documentVisible else { return }
        guard let activeID = editor.active?.activeID, !editor.isPreview(activeID),
              expectedDocument == nil || activeID == expectedDocument else {
            throw HarnessError.message("Choose the draft to save. Proposal previews cannot be saved to the harness.")
        }
        let exported = try await editor.request("document.export")
        let inspected = try await editor.request("document.inspect", ["timeline": false, "bodies": "names"])
        let current = try await editor.request("document.revision")
        guard editor.session == session else { return }
        guard let revision = exported["revision"]?.int, let document = exported["document_id"]?.string,
              exported["format"]?.string == "json", let text = exported["text"]?.string,
              let names = inspected["bodies"]?.array?.compactMap(\.string) else {
            throw HarnessError.message("The editor did not return a design and its body names.")
        }
        guard current["revision"]?.int == revision, current["document_id"]?.string == document,
              activeID == document else {
            throw HarnessError.message("The design changed while preparing the save. Save again to record the new version.")
        }
        let worker = try bundledWorker()
        let source = editor.record(for: document)
        var outputs: [String: String] = [:]
        for name in names.map(DesignOutput.name(for:)) where outputs[name] == nil {
            outputs[name] = source?.outputs[name] ?? "design-\(UUID().uuidString.lowercased())"
        }
        let mapping = outputs
        let baseRevisions = (source?.baseRevisions ?? [:]).filter { mapping[$0.key] != nil }
        let materials = (source?.materials ?? [:]).filter { mapping[$0.key] != nil }
        let reply = await store.perform("design-submit", "Rebuilding design") { client in
            try client.submitDesign(text, outputs: mapping, baseRevisions: baseRevisions,
                                    materials: materials, worker: worker)
        }
        guard let reply, editor.session == session else { return }
        let recorded = DesignOutput.summary(reply.metadata["outputs"])
        let results = DesignResults(outputs: reply.metadata["outputs"], findings: reply.findings)
        let savedBases = Dictionary(uniqueKeysWithValues: results.bodies.map { ($0.name, $0.revision) })
        editor.record(.init(outputs: mapping, baseRevisions: savedBases, materials: materials,
                            results: results, editorRevision: revision),
                      for: document)
        do {
            try await editor.refreshDocument()
            guard editor.session == session else { return }
            let after = try await editor.request("document.revision")
            guard editor.session == session else { return }
            guard after["document_id"]?.string == document else {
                throw HarnessError.message("The active design changed.")
            }
            _ = try await editor.request("document.saved", ["revision": revision])
            guard editor.session == session else { return }
            var banner = Banner(reply: reply, passed: true)
            banner.detail = ([recorded] + reply.findings).joined(separator: " ")
            store.banner = banner
        } catch {
            guard editor.session == session else { return }
            store.banner = Banner(kind: .info, title: reply.summary,
                                  detail: "\(recorded) The editor did not mark the design saved: \(error.localizedDescription)")
        }
    }
}

private struct DesignTargetPublication: Equatable {
    let workspace: String
    let targets: [DesignAgentTarget]
}

struct DesignRequestDraft: Identifiable {
    struct Pin: Identifiable {
        let id: String
        let part: String
        let name: String
        let body: String
        let number: Int
    }

    let id = UUID()
    let pins: [Pin]
    let preferred: String
    let target: DesignTarget?
}

private struct DesignRequestSheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    let draft: DesignRequestDraft
    @State private var revision: String
    @State private var includeTarget = true
    @State private var goal = ""

    init(draft: DesignRequestDraft) {
        self.draft = draft
        _revision = State(initialValue: draft.preferred)
    }

    var body: some View {
        let pin = draft.pins.first { $0.id == revision }
        let goalText = goal.trimmingCharacters(in: .whitespacesAndNewlines)
        ToolSheetFrame(title: "Request agent fix",
                       message: "File a goal for a staff agent to review. This does not edit the design.", width: 460) {
            if draft.pins.count > 1 {
                Picker("Part", selection: $revision) {
                    ForEach(draft.pins) { pin in
                        Text("\(pin.name) · \(pin.body)").tag(pin.id)
                    }
                }
            }
            if let pin {
                KeyValueRow(key: "Pinned revision", value: "\(pin.name) · Rev \(pin.number) · \(Format.short(pin.id))", mono: false)
            }
            if let target = draft.target, revision == draft.preferred {
                Toggle(isOn: $includeTarget) {
                    Text("Attach \(target.summary)").fixedSize(horizontal: false, vertical: true)
                }
                .font(Typeface.caption).foregroundStyle(Palette.text)
            } else {
                Text("No geometry attached. To attach a selection, choose geometry on the saved design.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            LabeledField(label: "Goal") {
                TextField("Describe what should change", text: $goal, axis: .vertical)
                    .lineLimit(2...5).textFieldStyle(.plain).fieldStyle()
            }
            SheetActions(title: "File request", systemImage: "plus", enabled: pin != nil && !goalText.isEmpty) {
                guard let pin else { return false }
                let part = pin.part, revision = pin.id
                let target = includeTarget && revision == draft.preferred ? draft.target : nil
                return await store.perform("design-request", "Filing design request…", success: "Design request filed") {
                    try $0.createDesignRequest(part: part, revision: revision, goal: goalText, target: target)
                } != nil
            }
        }
    }
}

private enum DesignStartAction {
    case revision(DesignRevision)
    case file(URL)
}

private struct DesignReplacement {
    let action: DesignStartAction
    let document: String
    let revision: Int
}

private struct DesignEditorView: NSViewRepresentable {
    let editor: DesignEditor
    func makeNSView(context: Context) -> WKWebView { editor.makeView() }
    func updateNSView(_ view: WKWebView, context: Context) {}
}

@MainActor
final class DesignEditor: NSObject, ObservableObject, WKNavigationDelegate, WKScriptMessageHandler, WKDownloadDelegate {
    struct Record {
        let outputs: [String: String]
        let baseRevisions: [String: String]
        let materials: [String: String]
        let results: DesignResults
        let editorRevision: Int
    }

    @Published private(set) var ready = false
    @Published private(set) var failure: String?
    @Published private(set) var session = UUID()
    @Published var busy = false
    @Published private(set) var active: SolidCraftDocuments?
    @Published private var records = SolidCraftRecords<Record>()
    @Published private var previews: [String: String] = [:]
    private(set) var autoPreviewed: Set<String> = []
    private var view: WKWebView?
    private var downloads: [ObjectIdentifier: (file: URL, name: String)] = [:]

    var documentVisible: Bool { ready && active?.startPage == false }
    var results: DesignResults? { active.flatMap { record(for: $0.activeID)?.results } }
    var openSavedRevisions: [String] {
        guard ready else { return [] }
        return records.openRecords.flatMap { $0.results.bodies.map(\.revision) }
    }
    var isPreview: Bool { active.map { isPreview($0.activeID) } ?? false }

    func isPreview(_ document: String) -> Bool { previews[document] != nil }
    func markAutoPreviewed(_ proposal: String) { autoPreviewed.insert(proposal) }

    /// Designs open here with edits the harness does not hold, as the editor last said.
    var unsavedDesigns: Int { active?.unsaved(besides: Set(previews.keys)) ?? 0 }

    func resignEditorFocus() {
        if let view, let responder = view.window?.firstResponder as? NSView, responder.isDescendant(of: view) {
            view.window?.makeFirstResponder(nil)
        }
    }

    func record(for document: String) -> Record? { records[document] }
    func record(_ record: Record, for document: String) {
        records[document] = record
    }
    func forgetDocument(_ document: String) { records[document] = nil }

    func documents() async throws -> SolidCraftDocuments {
        let documents = try await request("engine.execute", ["command": "document.list"])
        guard let parsed = SolidCraftDocuments(documents) else {
            throw HarnessError.message("The editor did not return its open designs.")
        }
        return parsed
    }

    func activateDocument(_ document: String) async throws {
        _ = try await request("engine.execute", ["command": "document.activate", "params": ["document_id": document]])
    }

    func refreshDocument() async throws {
        let session = self.session
        let state = try await documents()
        guard !Task.isCancelled, self.session == session, ready else { return }
        if active != state {
            records.update(state)
            previews = previews.filter { state.ids.contains($0.key) }
            active = state
        }
    }

    func showPreview(_ proposal: String, activate: Bool) async throws -> Bool {
        let state = try await documents()
        guard let id = previews.first(where: { $0.value == proposal && state.ids.contains($0.key) })?.key else {
            return false
        }
        if activate {
            try await activateDocument(id)
            try await refreshDocument()
        }
        return true
    }

    func preview(_ text: String, name: String, proposal: String) async throws {
        guard let imported = try await importInSeparateTab(text, name: name) else { return }
        previews[imported.id] = proposal
        markAutoPreviewed(proposal)
    }

    func openAdoption(_ text: String, name: String, source: DesignSourceRecord) async throws {
        let session = self.session
        guard let imported = try await importInSeparateTab(text, name: name), session == self.session else { return }
        _ = try await request("document.saved", ["revision": imported.revision])
        guard session == self.session else { return }
        record(.init(outputs: source.outputs, baseRevisions: source.baseRevisions,
                     materials: source.materials, results: source.results, editorRevision: imported.revision),
               for: imported.id)
        try await refreshDocument()
    }

    private func importInSeparateTab(_ text: String, name: String) async throws -> (id: String, revision: Int)? {
        let session = self.session
        let before = try await documents()
        guard self.session == session else { return nil }
        let created = try await request("engine.execute", ["command": "file.new", "params": ["new_tab": true]])
        guard self.session == session else { return nil }
        guard let blank = created["document_id"]?.string, !before.ids.contains(blank) else {
            throw HarnessError.message("SolidCraft did not open a separate tab.")
        }
        var openedID = blank
        do {
            let target = try await documents()
            guard self.session == session else { return nil }
            guard target.activeID == blank, !target.dirtyIDs.contains(blank) else {
                throw HarnessError.message("SolidCraft did not activate the separate blank tab.")
            }
            let imported = try await request("document.import", ["text": text, "name": name])
            guard self.session == session else { return nil }
            let after = try await documents()
            guard self.session == session else { return nil }
            guard let document = after.importedPreviewID(preserving: before, blank: blank) else {
                throw HarnessError.message("SolidCraft could not identify the imported tab.")
            }
            openedID = document
            if let errors = imported["errors"]?.int, errors > 0 {
                throw HarnessError.message("SolidCraft opened the design with \(errors) rebuild error(s).")
            }
            let current = try await request("document.revision")
            guard self.session == session else { return nil }
            guard let revision = imported["revision"]?.int, current["document_id"]?.string == document,
                  current["revision"]?.int == revision else {
                throw HarnessError.message("The active design changed while opening the separate tab.")
            }
            records.update(after)
            previews = previews.filter { after.ids.contains($0.key) }
            active = after
            return (document, revision)
        } catch {
            if self.session == session {
                _ = try? await request("document.close", ["document_id": openedID])
                if self.session == session { try? await refreshDocument() }
            }
            throw error
        }
    }

    func reset() {
        view?.stopLoading()
        view?.configuration.userContentController.removeScriptMessageHandler(forName: "designHost")
        for pending in downloads.values { try? FileManager.default.removeItem(at: pending.file) }
        downloads.removeAll()
        view = nil
        ready = false
        failure = nil
        active = nil
        records = .init()
        previews = [:]
        autoPreviewed = []
        busy = false
        session = UUID()
    }

    func makeView() -> WKWebView {
        if let view { return view }
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(DesignAssets(), forURLScheme: DesignAssets.scheme)
        config.userContentController.add(self, name: "designHost")
        config.userContentController.addUserScript(WKUserScript(source: """
            addEventListener("TrunkApplicationStarted", () => {
                const start = performance.now();
                function check() {
                    if (typeof window.solidcraft?.request === "function") {
                        webkit.messageHandlers.designHost.postMessage("ready");
                    } else if (performance.now() - start < 30000) {
                        requestAnimationFrame(check);
                    }
                }
                check();
            });
            """, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = self
        self.view = view
        if let url = DesignAssets.entry { view.load(URLRequest(url: url)) }
        return view
    }

    func request(_ method: String, _ params: [String: Any] = [:]) async throws -> JSON {
        guard ready, let view else { throw HarnessError.message("The design editor is not ready.") }
        let result = try await view.callAsyncJavaScript(
            """
            try {
                return JSON.stringify({value: await window.solidcraft.request(method, params)});
            } catch (error) {
                return JSON.stringify({error: String(error.message || error)});
            }
            """, arguments: ["method": method, "params": params], in: nil, contentWorld: .page)
        guard let string = result as? String else {
            throw HarnessError.message("The design editor did not return a reply.")
        }
        let reply = try JSON.parse(Data(string.utf8))
        if let error = reply["error"]?.string { throw HarnessError.message(error) }
        return reply["value"] ?? .null
    }

    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        guard webView === view else { return .cancel }
        if action.sourceFrame.isMainFrame, action.shouldPerformDownload,
           action.request.url?.scheme == "blob" { return .download }
        return action.targetFrame?.isMainFrame == true && action.request.url == DesignAssets.entry ? .allow : .cancel
    }

    func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
        guard webView === view else { return }
        download.delegate = self
    }

    func download(_ download: WKDownload, decideDestinationUsing response: URLResponse,
                  suggestedFilename: String) async -> URL? {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        downloads[ObjectIdentifier(download)] = (file, suggestedFilename)
        return file
    }

    func downloadDidFinish(_ download: WKDownload) {
        guard let pending = downloads.removeValue(forKey: ObjectIdentifier(download)) else { return }
        let files = FileManager.default
        defer { try? files.removeItem(at: pending.file) }
        let panel = NSSavePanel()
        panel.nameFieldStringValue = pending.name
        guard panel.runModal() == .OK, let destination = panel.url else { return }
        do {
            try DesignDownload.save(pending.file, to: destination)
        } catch {
            NSAlert(error: error).runModal()
        }
    }

    func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
        if let pending = downloads.removeValue(forKey: ObjectIdentifier(download)) {
            try? FileManager.default.removeItem(at: pending.file)
        }
        NSAlert(error: error).runModal()
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        if message.webView === view, message.frameInfo.isMainFrame, message.body as? String == "ready" {
            ready = true
        }
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        if webView === view { failure = error.localizedDescription }
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        if webView === view {
            ready = false
            active = nil
            failure = "The design editor stopped."
        }
    }
}

private final class DesignAssets: NSObject, WKURLSchemeHandler {
    static let scheme = "harness-design"
    static let entry = URL(string: "\(scheme)://editor/index.html")
    private let bundleRoot = Bundle.main.resourceURL?.appendingPathComponent("DesignEditor")
        .resolvingSymlinksInPath()

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard task.request.httpMethod == "GET",
              let url = task.request.url, url.scheme == Self.scheme, url.host == "editor",
              let root = bundleRoot else {
            task.didFailWithError(URLError(.unsupportedURL))
            return
        }
        let file = root.appendingPathComponent(String(url.path.dropFirst())).resolvingSymlinksInPath()
        guard file.path.hasPrefix(root.path + "/"), let type = Self.mimeTypes[file.pathExtension] else {
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        do {
            let data = try Data(contentsOf: file, options: .mappedIfSafe)
            let origin = "\(Self.scheme)://editor"
            let policy = [
                "default-src \(origin)", "script-src \(origin) 'unsafe-inline' 'wasm-unsafe-eval'",
                "style-src \(origin) 'unsafe-inline'", "img-src \(origin) data: blob:",
                "connect-src \(origin)", "worker-src \(origin)", "frame-src 'none'",
                "object-src 'none'", "base-uri 'none'", "form-action 'none'"
            ].joined(separator: "; ")
            guard let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1",
                                                headerFields: ["Content-Type": type,
                                                               "Content-Length": String(data.count),
                                                               "Access-Control-Allow-Origin": "*",
                                                               "Content-Security-Policy": policy]) else {
                task.didFailWithError(URLError(.badServerResponse))
                return
            }
            task.didReceive(response)
            task.didReceive(data)
            task.didFinish()
        } catch {
            task.didFailWithError(error)
        }
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}

    private static let mimeTypes = [
        "html": "text/html; charset=utf-8", "css": "text/css", "js": "text/javascript",
        "wasm": "application/wasm", "json": "application/json", "webmanifest": "application/manifest+json",
        "svg": "image/svg+xml", "png": "image/png", "otf": "font/otf", "ttf": "font/ttf",
        "txt": "text/plain"
    ]
}
