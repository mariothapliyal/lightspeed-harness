import SwiftUI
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
    @State private var opening = false
    @State private var starting = false

    private var revisions: [(id: String, label: String)] {
        store.state.parts.flatMap { part in
            part.revisions.enumerated().reversed().compactMap { index, id in
                guard store.state.designSources[id] != nil else { return nil }
                return (id, "\(part.name) · Revision \(index + 1)")
            }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button("New design") { starting = true }
                Button("Open from revision…") { opening = true }
                Spacer()
                if editor.busy { ProgressView().controlSize(.small) }
                if !editor.ready, editor.failure == nil {
                    Text("Starting editor…").foregroundStyle(Palette.secondary)
                }
                Button("Save to harness") { run { try await save() } }
                    .buttonStyle(.borderedProminent)
            }
            .disabled(!editor.ready || editor.busy)
            .padding(.horizontal, 16)
            .padding(.vertical, 9)
            .background(Palette.card)
            if let failure = editor.failure {
                Text(failure).foregroundStyle(Palette.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
            Divider()
            HStack(spacing: 0) {
                DesignEditorView(editor: editor)
                    .id(editor.session)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                Divider()
                DesignResultsPanel(results: editor.results)
                    .frame(width: 328)
            }
        }
        .task(id: editor.ready ? dark : nil) {
            if editor.ready { _ = try? await editor.request("ui.set", ["dark": dark]) }
        }
        .confirmationDialog("Start a new design?", isPresented: $starting) {
            Button("New design", role: .destructive) {
                run {
                    _ = try await editor.request("engine.execute", ["command": "file.new"])
                    editor.source = nil
                }
            }
        } message: {
            Text("Unsaved changes to the current design will be lost.")
        }
        .sheet(isPresented: $opening) {
            DesignOpenSheet(revisions: revisions) { id in
                guard let source = store.state.designSources[id],
                      let part = store.state.revisions[id]?.part else { return }
                opening = false
                run { try await open(source, name: store.state.part(part)?.name ?? part) }
            }
        }
    }

    private func run(_ action: @escaping @MainActor () async throws -> Void) {
        guard !editor.busy else { return }
        editor.busy = true
        let session = editor.session
        Task {
            defer { if editor.session == session { editor.busy = false } }
            do { try await action() }
            catch { if editor.session == session { store.banner = Banner(error: error) } }
        }
    }

    private func open(_ source: DesignSourceRecord, name: String) async throws {
        let session = editor.session
        guard let client = store.client else { throw HarnessError.message(Banner.missingHarnessText) }
        let worker = try bundledWorker()
        let text = try await Task.detached { try client.designSource(source, worker: worker) }.value
        guard editor.session == session else { return }
        _ = try await editor.request("document.import", ["text": text, "name": name])
        guard editor.session == session else { return }
        editor.source = (source.outputs, source.materials)
        editor.results = source.results
    }

    private func bundledWorker() throws -> URL {
        guard let worker = Bundle.main.resourceURL?.appendingPathComponent("DesignWorker") else {
            throw HarnessError.message("This copy of the app is missing its bundled design worker.")
        }
        return worker
    }

    private func save() async throws {
        let session = editor.session
        let exported = try await editor.request("document.export")
        let inspected = try await editor.request("document.inspect", ["timeline": false, "bodies": "names"])
        let current = try await editor.request("document.revision")
        guard editor.session == session else { return }
        guard let revision = exported["revision"]?.int, let document = exported["document_id"]?.string,
              exported["format"]?.string == "json", let text = exported["text"]?.string,
              let names = inspected["bodies"]?.array?.compactMap(\.string) else {
            throw HarnessError.message("The editor did not return a design and its body names.")
        }
        guard current["revision"]?.int == revision, current["document_id"]?.string == document else {
            throw HarnessError.message("The design changed while preparing the save. Save again to record the new version.")
        }
        let worker = try bundledWorker()
        var outputs: [String: String] = [:]
        for name in names.map(DesignOutput.name(for:)) where outputs[name] == nil {
            outputs[name] = editor.source?.outputs[name] ?? "design-\(UUID().uuidString.lowercased())"
        }
        let mapping = outputs
        let materials = (editor.source?.materials ?? [:]).filter { mapping[$0.key] != nil }
        let reply = await store.perform("design-submit", "Rebuilding design") { client in
            try client.submitDesign(text, outputs: mapping, materials: materials, worker: worker)
        }
        guard let reply, editor.session == session else { return }
        editor.source = (mapping, materials)
        editor.results = DesignResults(outputs: reply.metadata["outputs"], findings: reply.findings)
        let recorded = DesignOutput.summary(reply.metadata["outputs"])
        do {
            let after = try await editor.request("document.revision")
            guard after["document_id"]?.string == document else {
                throw HarnessError.message("The active design changed.")
            }
            _ = try await editor.request("document.saved", ["revision": revision])
            var banner = Banner(reply: reply, passed: true)
            banner.detail = ([recorded] + reply.findings).joined(separator: " ")
            store.banner = banner
        } catch {
            store.banner = Banner(kind: .info, title: reply.summary,
                                  detail: "\(recorded) The editor did not mark the design saved: \(error.localizedDescription)")
        }
    }
}

private struct DesignOpenSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State private var selection: String
    let revisions: [(id: String, label: String)]
    let open: (String) -> Void

    init(revisions: [(id: String, label: String)], open: @escaping (String) -> Void) {
        self.revisions = revisions
        self.open = open
        _selection = State(initialValue: revisions.first?.id ?? "")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Open from revision").font(.headline)
            if revisions.isEmpty {
                Text("There are no revisions with design source in this workspace.")
                    .foregroundStyle(Palette.secondary)
            } else {
                Picker("Part revision", selection: $selection) {
                    ForEach(revisions, id: \.id) { row in Text(row.label).tag(row.id) }
                }
                Text("Unsaved changes to the current design will be lost.")
                    .foregroundStyle(Palette.secondary)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                Button("Open") { open(selection) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(selection.isEmpty)
            }
        }
        .padding(20)
        .frame(minWidth: 380)
    }
}

private struct DesignEditorView: NSViewRepresentable {
    let editor: DesignEditor
    func makeNSView(context: Context) -> WKWebView { editor.makeView() }
    func updateNSView(_ view: WKWebView, context: Context) {}
}

@MainActor
final class DesignEditor: NSObject, ObservableObject, WKNavigationDelegate, WKScriptMessageHandler {
    @Published private(set) var ready = false
    @Published private(set) var failure: String?
    @Published private(set) var session = UUID()
    @Published var busy = false
    @Published var results: DesignResults?
    var source: (outputs: [String: String], materials: [String: String])?
    private var view: WKWebView?

    func reset() {
        view?.stopLoading()
        view?.configuration.userContentController.removeScriptMessageHandler(forName: "designHost")
        view = nil
        ready = false
        failure = nil
        source = nil
        results = nil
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
        action.targetFrame?.isMainFrame == true && action.request.url == DesignAssets.entry ? .allow : .cancel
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
            failure = "The design editor stopped."
        }
    }
}

private final class DesignAssets: NSObject, WKURLSchemeHandler {
    static let scheme = "harness-design"
    static let entry = URL(string: "\(scheme)://editor/index.html?embed=editor")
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
