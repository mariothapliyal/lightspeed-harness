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

    var body: some View {
        let actionsDisabled = !editor.ready || editor.busy
        VStack(spacing: 0) {
            HStack(spacing: 10) {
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
                if editor.busy { ProgressView().controlSize(.small) }
                if !editor.ready, editor.failure == nil {
                    Text("Starting editor…").foregroundStyle(Palette.secondary)
                }
                if editor.documentVisible {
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
            if let failure = editor.failure {
                Text(failure).foregroundStyle(Palette.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
            Divider()
            editorPane
        }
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
        .onChange(of: editor.session) { _ in replacement = nil }
    }

    private var editorPane: some View {
        HStack(spacing: 0) {
            DesignEditorView(editor: editor)
                .id(editor.session)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            if !store.designFullScreen, editor.documentVisible {
                Divider()
                DesignResultsPanel(results: editor.results)
                    .frame(width: 328)
            }
        }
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
        let session = editor.session
        Task {
            defer { if editor.session == session { editor.busy = false } }
            do { try await action(session) }
            catch { if editor.session == session { store.banner = Banner(error: error) } }
        }
    }

    private func open(_ replacement: DesignReplacement, session: UUID) async throws {
        let worker = try bundledWorker()
        let text: String
        let name: String
        var source: DesignSourceRecord?
        switch replacement.action {
        case .revision(let revision):
            guard let client = store.client else { throw HarnessError.message(Banner.missingHarnessText) }
            text = try await Task.detached {
                switch revision.input {
                case .design(let source): try client.designSource(source, worker: worker)
                case .step(let digest): try client.designModel(digest, worker: worker)
                }
            }.value
            name = revision.name
            if case .design(let recorded) = revision.input { source = recorded }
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
        if let source, let document = active["document_id"]?.string,
           let revision = imported["revision"]?.int, active["revision"]?.int == revision {
            editor.record(.init(outputs: source.outputs, baseRevisions: source.baseRevisions,
                                materials: source.materials, results: source.results),
                          for: document)
        }
    }

    private func bundledWorker() throws -> URL {
        guard let worker = Bundle.main.resourceURL?.appendingPathComponent("DesignWorker") else {
            throw HarnessError.message("This copy of the app is missing its bundled design worker.")
        }
        return worker
    }

    private func save() async throws {
        let session = editor.session
        try await editor.refreshDocument()
        guard editor.session == session, editor.documentVisible else { return }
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
              editor.active?.activeID == document else {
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
        editor.record(.init(outputs: mapping, baseRevisions: savedBases, materials: materials, results: results),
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
    }

    @Published private(set) var ready = false
    @Published private(set) var failure: String?
    @Published private(set) var session = UUID()
    @Published var busy = false
    @Published private(set) var active: SolidCraftDocuments?
    @Published private var records = SolidCraftRecords<Record>()
    private var view: WKWebView?
    private var downloads: [ObjectIdentifier: (file: URL, name: String)] = [:]

    var documentVisible: Bool { ready && active?.startPage == false }
    var results: DesignResults? { active.flatMap { record(for: $0.activeID)?.results } }

    func record(for document: String) -> Record? { records[document] }
    func record(_ record: Record, for document: String) {
        records[document] = record
    }
    func forgetDocument(_ document: String) { records[document] = nil }

    func refreshDocument() async throws {
        let session = self.session
        let documents = try await request("engine.execute", ["command": "document.list"])
        guard !Task.isCancelled, self.session == session, ready,
              let state = SolidCraftDocuments(documents) else { return }
        if active != state {
            records.update(state)
            active = state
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
