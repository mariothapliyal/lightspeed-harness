import AppKit
import CryptoKit
import Dispatch
import Foundation
import SwiftUI

enum Route: Hashable {
    case overview, parts, part(String), products, product(String), quotes, shop, tools, tool(String), jobs, job(String), design, research, activity

    var title: String {
        switch self {
        case .overview: "Overview"
        case .parts, .part: "Parts"
        case .products, .product: "Products"
        case .quotes: "Quotes"
        case .shop: "Shop"
        case .tools, .tool: "Tools"
        case .jobs, .job: "Jobs"
        case .design: "Design"
        case .research: "Research"
        case .activity: "Activity"
        }
    }
}

struct Banner: Identifiable, Equatable {
    enum Kind { case success, failure, info }

    let id = UUID()
    let kind: Kind
    let title: String
    var detail: String?
    /// True for the notice that a command was not started because another was still running.
    var isBusyNotice = false
    /// Each finding of a refusal, in the hub's words, one line each: such as every failed condition
    /// of a refused export. Empty for anything else.
    var findings: [String] = []
}

extension Banner {
    /// The hub's summary, with each finding as the detail. Success when `passed`, or when it is not
    /// given and the hub found nothing.
    init(reply: Reply, passed: Bool? = nil) {
        self.init(kind: (passed ?? reply.findings.isEmpty) ? .success : .info, title: reply.summary,
                  detail: reply.findings.isEmpty ? nil : reply.findings.joined(separator: " "))
    }

    /// A call that failed or was refused: the error's words, the hub's hint as the detail, and each
    /// finding of a refusal.
    init(error: Error) {
        self.init(kind: .failure, title: error.localizedDescription, detail: (error as? HarnessError)?.recoveryHint,
                  findings: (error as? HarnessError)?.refusalFindings ?? [])
    }

    static let missingHarnessText = "This copy of the app is missing its bundled harness."

    /// A new banner each time, so two showings are two banners.
    static var missingHarness: Banner { Banner(kind: .failure, title: missingHarnessText) }
}

/// Keys for settings shared between the store and the Settings window.
enum SettingsKey {
    static let dataRoot = "dataRoot"
    static let tenant = "tenant"
    static let actor = "actor"
    static let shop = "shopTenant"
    static let theme = "interfaceTheme"
    static let appearance = "appearance"
    static let designAgentCommand = "designAgentCommand"
    static let build123dPython = "build123dPython"
    /// Read once at start, never written: where the app opens (docs/22-job-editor.md, part 3).
    static let openRoute = "openRoute"
    static let openTab = "openTab"
    static let openSheet = "openSheet"
}

extension LaunchTarget {
    /// The page the target names.
    var route: Route {
        switch page {
        case .overview: .overview
        case .parts: .parts
        case .part: .part(id ?? "")
        case .products: .products
        case .product: .product(id ?? "")
        case .quotes: .quotes
        case .shop: .shop
        case .tools: .tools
        case .tool: .tool(id ?? "")
        case .jobs: .jobs
        case .job: .job(id ?? "")
        case .design: .design
        case .research: .research
        case .activity: .activity
        }
    }
}

enum Defaults {
    static var dataRoot: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support")
        return base.appendingPathComponent("Lightspeed Harness")
    }

    /// The macOS short name, used as it is when the hub accepts it. Only a
    /// short name the hub would refuse is turned into a suggestion to change in Settings.
    static var actor: String {
        let name = NSUserName()
        return Format.isIdentifier(name) ? name : Format.slug(name, fallback: "staff")
    }
    static let tenant = "workspace"
    static let shop = "shop"
}

/// Everything read from disk in one refresh, built off the main thread.
/// A state that could not be read is nil, so the last good one stays on screen.
private struct Snapshot: Sendable {
    let state: WorkspaceState?
    let shopState: WorkspaceState?
    let ledgerCache: LedgerLogCache
    let profiles: [MachineProfile]
    let priceBook: PriceBook?
    let declarations: Declarations
    let error: String?
    let shopError: String?
}

/// The shop's machine profiles and price book as decoded, by the digest they are stored under. A stored
/// file's name is the hash of its bytes, so the same digest is always the same value and is read once.
private struct Declarations: Sendable {
    var profiles: [String: MachineProfile] = [:]
    var books: [String: PriceBook] = [:]
}

@MainActor
final class WorkspaceStore: ObservableObject {
    let designEditor = DesignEditor()
    private var designScope = DesignWorkspaceScope()
    private var designWatchWorkspace: String?
    private var designWatchID = UUID()
    private var designWatchSources: [DispatchSourceFileSystemObject] = []
    private var designDebounce: Task<Void, Never>?
    private var designSyncing = false
    private var designSyncAgain = false
    private var designCursor = 0
    private var designLogInode: UInt64?
    @Published private(set) var designSyncError: String?
    @Published var designAgentDraft = DesignAgentDraft()
    @Published private var designAgentRunStatus: DesignAgentStatus?
    @Published private var designAgentRun: UUID?
    private var designAgentCancel: ProcessCancelToken?
    @Published private var designAutoApplyByWorkspace: [String: DesignAutoApply] = [:]
    @Published private var designAutoApplyNotes: [String: String] = [:]
    @Published private var designAutoApplyStarting: Set<String> = []
    @Published var route: Route = .overview {
        didSet {
            if route != .design, designFullScreen { designFullScreen = false }
            if oldValue == .design, route != .design { try? client?.publishDesignTargets([]) }
        }
    }
    @Published private(set) var designFullScreen = false

    func toggleDesignFullScreen() {
        guard route == .design else { return }
        designFullScreen.toggle()
    }

    var designFullScreenTitle: String {
        designFullScreen ? "Exit Design Full Screen" : "Enter Design Full Screen"
    }

    @Published private(set) var state = WorkspaceState.empty {
        didSet { missingReports.removeAll() }
    }
    @Published private(set) var shopState = WorkspaceState.empty
    @Published private(set) var events: [LedgerEvent] = []
    @Published private(set) var profiles: [MachineProfile] = []
    @Published private(set) var priceBook: PriceBook?
    @Published private(set) var verifyResult: VerifyResult?
    @Published private(set) var quoteStatus: [String: String] = [:]
    @Published private(set) var options: [String: [DesignOption]] = [:]
    @Published private(set) var busy: [String: String] = [:]
    /// The engine runs going now, by workspace and job: each has its own cancel token, so Stop ends
    /// only that run, and a job with the same id in another workspace is not shown as running.
    @Published var jobRuns: [String: JobRun] = [:]
    /// What the last export of each result answered, by workspace and result: the hub's refusal word
    /// for word, or the release and the file. Shown on the Gate tab until the next export.
    @Published var jobExports: [String: Banner] = [:]
    @Published private(set) var loaded = false
    /// Why the last read of the workspace or shop failed. It stays until a read succeeds.
    @Published private(set) var readError: String?
    @Published private(set) var shopReadError: String?
    @Published var banner: Banner?
    @Published var importRequest: ImportRequest?
    @Published var selectedRevision: [String: String] = [:]
    @Published var harnessVersion = ""
    @Published private var renderIndex: [String: String] = [:]
    /// What the hub computed for the Products screens, by request. Not
    /// published: views read it while they draw, and the store announces each
    /// landed answer itself.
    var hubCache = HubCache()
    /// Caps concurrent background `lsh` queries launched by `hubInfo` so large pages do not spawn a storm.
    let hubGate = ConcurrencyGate(limit: 6)

    private var refreshOrder = ReadOrder()
    private var newestRead: Task<Void, Never>?
    /// At most one quote status read runs; one asked for meanwhile runs once more when it ends.
    private var statusFlight = SingleFlight()
    private var wakeObservers: [NSObjectProtocol] = []
    /// Asks for quote statuses again when the next valid quote runs out.
    private var expiryCheck: Task<Void, Never>?
    /// The workspace the state on screen was read from.
    private var stateWorkspace: String?
    private var shopWorkspace: String?
    private var ledgerCache = LedgerLogCache()

    /// What was typed or chosen on a part's screens, kept across a theme change (which rebuilds
    /// the window) and while moving between pages. Cleared for another workspace.
    /// The step last open on each revision.
    var keptSteps: [String: PartStep] = [:]
    var keptDimensions: [String: KeptDimension] = [:]
    var keptAnswers: [String: String] = [:]
    var keptQuantities: [String: String] = [:]

    private var reportCache: [String: JSON] = [:]
    /// Reports that could not be read since the state last changed; a render does not read them again.
    private var missingReports: Set<String> = []
    private var loadingReports: Set<String> = []
    /// Parsed inspection and DFM reports by digest; a stored report never changes.
    private var inspectionCache: [String: InspectionReport] = [:]
    private var dfmCache: [String: DFMReport] = [:]
    private var drawingCache: [String: Drawing] = [:]
    private var loadingDrawings: Set<String> = []
    private var rendering: Set<String> = []
    /// A render finished since the state was last read; the read waits until the batch of renders ends.
    private var renderFinished = false
    /// The refusal of the command that returned last, nil when it worked; read by a sheet that stays open.
    private(set) var commandFailure: Banner?
    /// Geometries whose render failed, with the log position; a redraw does not start them again.
    private var renderGate = RenderGate()
    private var declarations = Declarations()
    /// The page, tab and sheet the launch option names, until the page takes them. Read once: a theme
    /// change runs `start()` again, and must not open them again.
    private var launch: LaunchTarget?
    private var launchRead = false

    init() {
        _ = designScope.changed(to: workspaceKey)
        loadRenderIndex()
    }

    func event(seq: Int) -> LedgerEvent? {
        ledgerCache.event(seq: seq)
    }

    // MARK: Settings

    private var defaults: UserDefaults { .standard }

    var dataRoot: URL {
        if let path = defaults.string(forKey: SettingsKey.dataRoot), !path.isEmpty {
            return URL(fileURLWithPath: path, isDirectory: true)
        }
        return Defaults.dataRoot
    }

    var tenant: String { nonEmpty(defaults.string(forKey: SettingsKey.tenant)) ?? Defaults.tenant }
    var actor: String { nonEmpty(defaults.string(forKey: SettingsKey.actor)) ?? Defaults.actor }
    var shopTenant: String { nonEmpty(defaults.string(forKey: SettingsKey.shop)) ?? Defaults.shop }

    private func nonEmpty(_ value: String?) -> String? {
        guard let value = value?.trimmingCharacters(in: .whitespaces), !value.isEmpty else { return nil }
        return value
    }

    var executable: URL? { Bundle.main.url(forAuxiliaryExecutable: "lsh") }

    var client: HarnessClient? {
        executable.map { HarnessClient(executable: $0, root: dataRoot, tenant: tenant, actor: actor, shop: shopTenant) }
    }

    var shopClient: HarnessClient? { client?.with(tenant: shopTenant) }

    var isBusy: Bool { !busy.isEmpty }

    func isBusy(_ key: String) -> Bool { busy[key] != nil }

    // MARK: Loading

    func start() async {
        harnessVersion = await Task.detached { [executable] in
            Lsh.version(executable)
        }.value
        watchForWake()
        let opening = readLaunchTarget()
        await refresh()
        startDesignWatch()
        if let opening { route = opening.route }
        loaded = true
    }

    /// Reads `-openRoute`, `-openTab` and `-openSheet` once per launch and writes each problem to
    /// standard error. Gives the target the first time only.
    private func readLaunchTarget() -> LaunchTarget? {
        guard !launchRead else { return nil }
        launchRead = true
        let (target, problems) = LaunchTarget.parse(route: defaults.string(forKey: SettingsKey.openRoute),
                                                    tab: defaults.string(forKey: SettingsKey.openTab),
                                                    sheet: defaults.string(forKey: SettingsKey.openSheet))
        for problem in problems { FileHandle.standardError.write(Data((problem + "\n").utf8)) }
        launch = target
        return target
    }

    /// The tab the launch option names for this page, once: the store then forgets it.
    func takeLaunchTab(for page: Route) -> String? {
        guard let target = launch, target.route == page, let tab = target.tab else { return nil }
        launch = LaunchTarget(page: target.page, id: target.id, tab: nil, sheet: target.sheet)
        return tab
    }

    /// The sheet the launch option names for this page, once: the store then forgets it.
    func takeLaunchSheet(for page: Route) -> LaunchTarget.Sheet? {
        guard let target = launch, target.route == page, let sheet = target.sheet else { return nil }
        launch = LaunchTarget(page: target.page, id: target.id, tab: target.tab, sheet: nil)
        return sheet
    }

    /// A Mac that slept, or an app brought forward again, may hold a quote that ran out meanwhile.
    private func watchForWake() {
        guard wakeObservers.isEmpty else { return }
        let ask: @Sendable (Notification) -> Void = { [weak self] _ in
            Task { @MainActor in
                if let self { self.queueDesignSync(self.designWatchID) }
                await self?.refreshQuoteStatuses()
            }
        }
        wakeObservers = [
            NSWorkspace.shared.notificationCenter.addObserver(
                forName: NSWorkspace.didWakeNotification, object: nil, queue: .main, using: ask),
            NotificationCenter.default.addObserver(
                forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main, using: ask)
        ]
    }

    /// Re-reads the workspace and shop state after settings change or a command runs.
    func reloadForSettings() async {
        reportCache.removeAll()
        missingReports.removeAll()
        loadingReports.removeAll()
        inspectionCache.removeAll()
        dfmCache.removeAll()
        drawingCache.removeAll()
        loadingDrawings.removeAll()
        ledgerCache = LedgerLogCache()
        options.removeAll()
        quoteStatus.removeAll()
        expiryCheck?.cancel()
        verifyResult = nil
        selectedRevision.removeAll()
        keptSteps.removeAll()
        keptDimensions.removeAll()
        keptAnswers.removeAll()
        keptQuantities.removeAll()
        if designScope.changed(to: workspaceKey) {
            designAgentCancel?.cancel()
            designAgentRun = nil
            designAgentCancel = nil
            designAgentRunStatus = nil
            designAgentDraft = DesignAgentDraft()
            designEditor.reset()
            stopDesignWatch()
        }
        objectWillChange.send()
        hubCache.reset()
        loadRenderIndex()
        await refresh()
        startDesignWatch()
        await refreshQuoteStatuses()
        if case .part(let id) = route, state.part(id) == nil { route = .parts }
        if case .product(let id) = route, state.products.product(id) == nil { route = .products }
        if case .tool = route { route = .tools }
        if case .job = route { route = .jobs }
    }

    /// Names the data folder, tenant and shop a read is for.
    var workspaceKey: String { "\(dataRoot.path)\n\(tenant)\n\(shopTenant)" }

    var designProposals: [DesignProposal] { stateWorkspace == workspaceKey ? state.openDesignProposals : [] }

    private var designAutoApplyKey: String { workspaceKey + "\n" + actor }
    var designAutoApply: DesignAutoApply? { designAutoApplyByWorkspace[designAutoApplyKey] }
    var designAutoApplyNote: String? { designAutoApplyNotes[designAutoApplyKey] }
    var isStartingDesignAutoApply: Bool { designAutoApplyStarting.contains(designAutoApplyKey) }
    var canEnableDesignAutoApply: Bool { stateWorkspace == workspaceKey && readError == nil }

    func setDesignAutoApply(_ enabled: Bool) {
        let key = designAutoApplyKey
        guard enabled else {
            designAutoApplyByWorkspace[key] = nil
            designAutoApplyNotes[key] = nil
            return
        }
        guard canEnableDesignAutoApply, designAutoApply == nil, !isStartingDesignAutoApply, let client else { return }
        designAutoApplyStarting.insert(key)
        designAutoApplyNotes[key] = nil
        Task {
            defer { designAutoApplyStarting.remove(key) }
            let result = await Task.detached { Result { try client.designAutoApplyStart() } }.value
            guard key == designAutoApplyKey else { return }
            switch result {
            case .success(let mode):
                designAutoApplyByWorkspace[key] = mode
            case .failure:
                designAutoApplyNotes[key] = "Could not read the latest proposal sequence from the hub. Try enabling it again."
            }
        }
    }

    func markDesignAutoApplyReviewed(_ id: String) {
        designAutoApplyByWorkspace[designAutoApplyKey]?.markReviewed(id)
    }

    func noteDesignAutoApplyPause(_ note: String?) {
        designAutoApplyNotes[designAutoApplyKey] = note
    }

    var designAgentStatus: DesignAgentStatus? { designAgentRunStatus?.visible(in: designProposals) }
    var designAgentRunning: Bool { designAgentRun != nil }
    var designAgentCanCancel: Bool { designAgentCancel?.isCancelled == false }

    private var build123dPython: String { UserDefaults.standard.string(forKey: SettingsKey.build123dPython) ?? "" }

    func connectClaudeDesktop(worker: URL) async -> Bool {
        let python = build123dPython
        let engines = python.isEmpty ? "SolidCraft" : "SolidCraft and build123d"
        return await perform("design-connect-claude", "Connecting Claude Desktop…",
                             success: "Claude Desktop configured with \(engines). Restart Claude once to load this connection.",
                             changesState: false) {
            try $0.configureClaudeDesktop(worker: worker, build123d: Build123dEngine(path: python))
        } != nil
    }

    func submitDesignAgent(_ prompt: DesignAgentPrompt, worker: URL, runner: DesignAgentRunner?, claude: Bool) {
        guard designAgentRun == nil, let client else { return }
        let token = ProcessCancelToken()
        let python = build123dPython
        let run = UUID()
        let seq = stateWorkspace == workspaceKey ? state.seq : 0
        designAgentRun = run
        designAgentCancel = runner == nil ? nil : token
        designAgentRunStatus = .running(runner == nil ? "Preparing MCP prompt…" : "Filing design request…")
        Task {
            defer {
                if designAgentRun == run {
                    designAgentRun = nil
                    designAgentCancel = nil
                }
            }
            do {
                let setup = try await Task.detached {
                    // A bad path stops only a build123d part, which then says to set it.
                    try client.prepareDesignAgent(prompt, worker: worker, build123d: try? Build123dEngine(path: python),
                                                  claude: claude)
                }.value
                guard designAgentRun == run else { return }
                if let runner {
                    if !token.isCancelled { designAgentRunStatus = .running("Agent running…") }
                    let result = await Task.detached {
                        Result { try client.runDesignAgent(runner, setup: setup, cancelToken: token) }
                    }.value
                    guard designAgentRun == run else { return }
                    let proposal = try await Task.detached {
                        try client.designAgentProposal(part: prompt.part, requestID: setup.requestID, afterSeq: seq)
                    }.value
                    guard designAgentRun == run else { return }
                    if let proposal {
                        designAgentRunStatus = .proposalReady(proposal)
                    } else if token.isCancelled {
                        designAgentRunStatus = .finished("Cancelled. The filed request remains open.")
                    } else {
                        let code = try result.get()
                        designAgentRunStatus = .failed(code == 0
                            ? "The agent finished without a checked proposal. The request remains open."
                            : "The agent exited with status \(code). Check its MCP configuration and sign-in. The request remains open.")
                    }
                } else {
                    let clipboard = NSPasteboard.general
                    clipboard.clearContents()
                    guard clipboard.setString(claude ? setup.prompt : setup.copyText, forType: .string) else {
                        throw HarnessError.message("The request was filed, but the MCP prompt could not be copied.")
                    }
                    designAgentRunStatus = .finished(claude ? "Request filed. Paste the prompt in Claude Desktop."
                                                     : "Request filed. MCP prompt and setup copied.")
                }
            } catch {
                guard designAgentRun == run else { return }
                let hint = (error as? HarnessError)?.recoveryHint
                designAgentRunStatus = .failed([error.localizedDescription, hint].compactMap { $0 }.joined(separator: " "))
            }
            if designAgentRun == run { await refresh() }
        }
    }

    func cancelDesignAgent() {
        guard let designAgentCancel else { return }
        designAgentCancel.cancel()
        designAgentRunStatus = .running("Stopping agent…")
    }

    var designRequests: [DesignRequestRecord] {
        guard stateWorkspace == workspaceKey else { return [] }
        return state.designRequests.values.filter { $0.status == .open }.sorted {
            $0.createdAt == $1.createdAt ? $0.id < $1.id : $0.createdAt > $1.createdAt
        }
    }

    private func startDesignWatch() {
        guard designWatchWorkspace != workspaceKey, let client else { return }
        stopDesignWatch()
        designWatchWorkspace = workspaceKey
        designCursor = stateWorkspace == workspaceKey ? state.seq : 0
        designLogInode = DesignLogWatch.inode(at: client.designLogURL)
        armDesignWatch(client, id: designWatchID)
        queueDesignSync(designWatchID)
    }

    private func stopDesignWatch() {
        designWatchID = UUID()
        designWatchWorkspace = nil
        designWatchSources.forEach { $0.cancel() }
        designWatchSources = []
        designDebounce?.cancel()
        designDebounce = nil
        designSyncing = false
        designSyncAgain = false
        designLogInode = nil
        designSyncError = nil
    }

    private func armDesignWatch(_ client: HarnessClient, id: UUID) {
        let previous = designWatchSources
        designWatchSources = DesignLogWatch.start(at: client.designLogURL) { [weak self] in
            Task { @MainActor in self?.queueDesignSync(id) }
        }
        previous.forEach { $0.cancel() }
    }

    private func queueDesignSync(_ id: UUID) {
        guard id == designWatchID, designWatchWorkspace == workspaceKey else { return }
        if designSyncing {
            designSyncAgain = true
            return
        }
        designDebounce?.cancel()
        designDebounce = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(180)) } catch { return }
            await self?.syncDesignChanges(id)
        }
    }

    private func syncDesignChanges(_ id: UUID) async {
        guard id == designWatchID, designWatchWorkspace == workspaceKey, let client else { return }
        designDebounce = nil
        designSyncing = true
        armDesignWatch(client, id: id)
        let inode = DesignLogWatch.inode(at: client.designLogURL)
        let logReplaced = designLogInode != inode
        let cursor = logReplaced ? 0 : designCursor
        let result = await Task.detached {
            Result {
                do { return try client.drainDesignChanges(afterSeq: cursor) }
                catch {
                    guard let seq = try? client.state()["seq"]?.int, seq < cursor else { throw error }
                    let reset = try client.drainDesignChanges(afterSeq: 0)
                    return (nextSeq: reset.nextSeq, hasChanges: true)
                }
            }
        }.value
        guard id == designWatchID, designWatchWorkspace == workspaceKey else { return }
        switch result {
        case .success(let page):
            let needsRefresh = logReplaced || page.hasChanges
            if needsRefresh { await refresh() }
            guard id == designWatchID, designWatchWorkspace == workspaceKey else { return }
            if needsRefresh, let readError {
                designSyncError = readError
            } else {
                designCursor = page.nextSeq
                designLogInode = inode
                designSyncError = nil
            }
        case .failure(let error):
            designSyncError = error.localizedDescription
        }
        designSyncing = false
        if designSyncAgain {
            designSyncAgain = false
            queueDesignSync(id)
        }
    }

    func refresh() async {
        guard client != nil, shopClient != nil else {
            banner = .missingHarness
            return
        }
        let ticket = refreshOrder.next(workspace: workspaceKey)
        let mine = Task { await self.read(ticket) }
        newestRead = mine
        await mine.value
        // A newer read replaced this one: wait for it, so a caller that looks at the state next sees
        // what the command it just ran recorded.
        var waited = mine
        while let newer = newestRead, newer != waited {
            waited = newer
            await newer.value
        }
    }

    private func read(_ ticket: ReadTicket) async {
        guard let client, let shopClient else { return }
        let root = dataRoot
        let workspace = ticket.workspace
        let known = declarations
        let priorLedger = stateWorkspace == workspace ? ledgerCache : LedgerLogCache()
        let snapshot = await Self.loadSnapshot(
            client: client, shopClient: shopClient, root: root, known: known, priorLedger: priorLedger
        )
        // A newer read was asked for, or the workspace changed, while this one ran.
        guard refreshOrder.isCurrent(ticket, workspace: workspaceKey) else { return }
        var moved = false
        if let read = snapshot.state {
            moved = moved || read.seq != state.seq || stateWorkspace != workspace
            state = read
            ledgerCache = snapshot.ledgerCache
            events = snapshot.ledgerCache.events
            stateWorkspace = workspace
            readError = nil
        } else {
            if stateWorkspace != workspace {
                // Never show another workspace's state under this one's name.
                moved = moved || state != .empty
                state = .empty
                ledgerCache = LedgerLogCache()
                events = []
                stateWorkspace = nil
            }
            readError = snapshot.error ?? "The workspace could not be read."
        }
        if let read = snapshot.shopState {
            moved = moved || read.seq != shopState.seq || shopWorkspace != workspace
            shopState = read
            profiles = snapshot.profiles
            priceBook = snapshot.priceBook
            declarations = snapshot.declarations
            shopWorkspace = workspace
            shopReadError = nil
        } else {
            if shopWorkspace != workspace {
                moved = moved || shopState != .empty
                shopState = .empty
                profiles = []
                priceBook = nil
                shopWorkspace = nil
            }
            shopReadError = snapshot.shopError ?? "The shop could not be read."
        }
        if moved { invalidateProductInfo() }
        // A quote that arrived without a command of ours (a render, another writer) has no status yet.
        if state.quotes.contains(where: { quoteStatus[$0.id] == nil }) {
            Task { await self.refreshQuoteStatuses() }
        }
    }

    nonisolated private static func loadSnapshot(
        client: HarnessClient, shopClient: HarnessClient, root: URL, known: Declarations, priorLedger: LedgerLogCache
    ) async -> Snapshot {
        async let workspaceTask = Task.detached { () -> (WorkspaceState?, String?, LedgerLogCache) in
            do {
                let state = WorkspaceState(json: try client.state())
                let ledger = LedgerEvent.readIncremental(from: client.designLogURL, cache: priorLedger)
                return (state, nil, ledger)
            } catch let failure {
                return (nil, failure.localizedDescription, LedgerLogCache())
            }
        }.value
        async let shopTask = Task.detached { () -> (WorkspaceState?, String?, [MachineProfile], PriceBook?, Declarations) in
            var shopError: String?
            var shopState: WorkspaceState?
            do {
                shopState = WorkspaceState(json: try shopClient.state())
            } catch let failure {
                shopError = failure.localizedDescription
            }
            let decoder = JSONDecoder()
            var declarations = Declarations()
            let profiles = (shopState?.machineProfiles.values.map { $0 } ?? []).compactMap { digest -> MachineProfile? in
                if let profile = known.profiles[digest] ?? readArtifact(root: root, tenant: shopClient.tenant, digest: digest)
                    .flatMap({ try? decoder.decode(MachineProfile.self, from: $0) }) {
                    declarations.profiles[digest] = profile
                    return profile
                }
                return nil
            }.sorted { $0.name < $1.name }
            let book = shopState?.priceBook.flatMap { digest -> PriceBook? in
                guard let book = known.books[digest] ?? readArtifact(root: root, tenant: shopClient.tenant, digest: digest)
                    .flatMap({ try? decoder.decode(PriceBook.self, from: $0) }) else { return nil }
                declarations.books[digest] = book
                return book
            }
            return (shopState, shopError, profiles, book, declarations)
        }.value
        let (state, error, ledger) = await workspaceTask
        let (shopState, shopError, profiles, book, declarations) = await shopTask
        return Snapshot(state: state, shopState: shopState, ledgerCache: ledger, profiles: profiles, priceBook: book,
                        declarations: declarations, error: error, shopError: shopError)
    }

    // MARK: Stored files

    /// Reads a stored file and checks that its bytes still hash to its name.
    nonisolated static func readArtifact(root: URL, tenant: String, digest: String) -> Data? {
        guard digest.count == 64 else { return nil }
        let url = HarnessClient.artifactURL(root: root, tenant: tenant, digest: digest)
        guard let data = try? Data(contentsOf: url) else { return nil }
        let hash = Format.hexString(SHA256.hash(data: data))
        return hash == digest ? data : nil
    }

    func artifactURL(_ digest: String) -> URL {
        HarnessClient.artifactURL(root: dataRoot, tenant: tenant, digest: digest)
    }

    /// Returns a cached report JSON immediately or loads and verifies it off the main thread.
    func report(_ digest: String?) -> JSON? {
        guard let digest else { return nil }
        if let cached = reportCache[digest] { return cached }
        if missingReports.contains(digest) || loadingReports.contains(digest) { return nil }
        loadingReports.insert(digest)
        let root = dataRoot
        let currentTenant = tenant
        let workspace = workspaceKey
        Task {
            let parsed = await Task.detached { () -> JSON? in
                guard let data = Self.readArtifact(root: root, tenant: currentTenant, digest: digest) else { return nil }
                return try? JSON.parse(data)
            }.value
            self.loadingReports.remove(digest)
            guard workspace == self.workspaceKey else { return }
            if let parsed {
                self.reportCache[digest] = parsed
                self.missingReports.remove(digest)
            } else {
                self.missingReports.insert(digest)
            }
            self.objectWillChange.send()
        }
        return nil
    }

    func inspection(for revision: String) -> InspectionReport? {
        guard let digest = state.latestEvidence("geometry.inspect", for: revision)?.report else { return nil }
        if let parsed = inspectionCache[digest] { return parsed }
        guard let json = report(digest) else { return nil }
        let parsed = InspectionReport(json: json)
        inspectionCache[digest] = parsed
        return parsed
    }

    func dfm(for revision: String) -> DFMReport? {
        guard let digest = state.latestEvidence("dfm.check", for: revision)?.report else { return nil }
        if let parsed = dfmCache[digest] { return parsed }
        guard let json = report(digest) else { return nil }
        let parsed = DFMReport(json: json)
        dfmCache[digest] = parsed
        return parsed
    }

    func requirementOutcomes(for revision: String) -> [JSON] {
        report(state.latestEvidence("requirements.check", for: revision)?.report)?["outcomes"]?.array ?? []
    }

    // MARK: Drawings

    private var renderIndexKey: String { "renderIndex.\(dataRoot.path).\(tenant)" }

    private func loadRenderIndex() {
        renderIndex = (defaults.dictionary(forKey: renderIndexKey) as? [String: String]) ?? [:]
    }

    /// The drawing of a revision's geometry, loading cached SVGs off the main thread and rendering once if needed.
    func drawing(for revision: RevisionRecord) -> Drawing? {
        guard let geometry = revision.artifacts["geometry"] else { return nil }
        if let cached = drawingCache[geometry] { return cached }
        if let render = renderIndex[geometry] {
            if !loadingDrawings.contains(geometry) {
                loadingDrawings.insert(geometry)
                let root = dataRoot
                let currentTenant = tenant
                let workspace = workspaceKey
                Task {
                    let parsed = await Task.detached { () -> Drawing? in
                        guard let data = Self.readArtifact(root: root, tenant: currentTenant, digest: render) else { return nil }
                        return Drawing(svg: data)
                    }.value
                    self.loadingDrawings.remove(geometry)
                    guard workspace == self.workspaceKey else { return }
                    if let parsed {
                        self.drawingCache[geometry] = parsed
                        self.objectWillChange.send()
                    } else {
                        self.renderIndex.removeValue(forKey: geometry)
                        self.defaults.set(self.renderIndex, forKey: self.renderIndexKey)
                        self.startRenderIfEligible(revision, geometry: geometry)
                    }
                }
            }
            return nil
        }
        startRenderIfEligible(revision, geometry: geometry)
        return nil
    }

    private func startRenderIfEligible(_ revision: RevisionRecord, geometry: String) {
        if !rendering.contains(geometry), renderGate.mayStart(geometry, seq: state.seq),
           state.latestEvidence("geometry.inspect", for: revision.id)?.passed == true {
            rendering.insert(geometry)
            Task { await self.render(revision, geometry: geometry) }
        }
    }

    func isRendering(_ revision: RevisionRecord) -> Bool {
        revision.artifacts["geometry"].map(rendering.contains) ?? false
    }

    private func render(_ revision: RevisionRecord, geometry: String) async {
        guard let client else {
            rendering.remove(geometry)
            renderGate.failed(geometry, seq: state.seq)
            return
        }
        let id = revision.id
        let seq = state.seq
        let root = dataRoot
        let currentTenant = tenant
        let workspace = workspaceKey
        let rendered = await Task.detached { () -> (String, Drawing?)? in
            guard let digest = try? client.render(id) else { return nil }
            let drawing = Self.readArtifact(root: root, tenant: currentTenant, digest: digest).map(Drawing.init(svg:))
            return (digest, drawing)
        }.value
        rendering.remove(geometry)
        if rendered == nil { renderGate.failed(geometry, seq: seq) } else { renderGate.succeeded(geometry) }
        if let (result, drawing) = rendered, workspace == workspaceKey {
            if let drawing { drawingCache[geometry] = drawing }
            renderIndex[geometry] = result
            defaults.set(renderIndex, forKey: renderIndexKey)
            renderFinished = true
        }
        // `rendering` is not published: tell the views that the spinner has stopped (and drawing arrived).
        objectWillChange.send()
        // The drawing shows from the render index; the state is read once, when the batch of renders ends.
        if rendering.isEmpty, renderFinished {
            renderFinished = false
            await refresh()
        }
    }

    // MARK: Running commands

    @discardableResult
    func perform<T: Sendable>(
        _ key: String, _ message: String, success: String? = nil,
        as identity: HarnessClient? = nil,
        changesState: Bool = true,
        _ work: @escaping @Sendable (HarnessClient) throws -> T
    ) async -> T? {
        guard let runner = identity ?? client else {
            banner = .missingHarness
            commandFailure = banner
            return nil
        }
        // A second click while the first is still running does nothing.
        if let running = busy[key] {
            banner = Banner(kind: .info, title: "Another command is still running",
                            detail: "\(running) Try again when it has finished.", isBusyNotice: true)
            commandFailure = banner
            return nil
        }
        busy[key] = message
        defer { busy[key] = nil }
        // Taken before the command runs: another read may land its event while it works.
        let seen = (state.seq, shopState.seq)
        let outcome = await Task.detached { Result { try work(runner) } }.value
        // The banner is set before the state is read again, whether the command worked or not.
        let value: T?
        let failure: Banner?
        switch outcome {
        case .success(let result):
            if let success { banner = Banner(kind: .success, title: success) }
            value = result
            failure = nil
        case .failure(let error):
            let shown = Banner(error: error)
            banner = shown
            value = nil
            failure = shown
        }
        await refresh()
        // Any change can void or replace a quote: the hub is asked again, after the command returns, so
        // the command's own wait does not include one status read per quote. A command can also fail after
        // part of it was recorded, such as an import whose inspection failed.
        if changesState, (state.seq, shopState.seq) != seen { Task { await self.refreshQuoteStatuses() } }
        // Set in the step that returns, so a sheet reads this command's own refusal: the shared banner may
        // meanwhile have been replaced by another command or cleared by its timer.
        commandFailure = failure
        return value
    }

    // MARK: Parts

    /// Opens the import sheet on the sample plate, or says the sample is missing.
    func importSample() {
        guard let sample = Bundle.main.url(forResource: "plate_with_hole", withExtension: "step") else {
            banner = Banner(kind: .failure, title: "The sample file is missing from this copy of the app.")
            return
        }
        importRequest = ImportRequest(file: sample)
    }

    /// True once the part is imported and inspected.
    @discardableResult
    func importPart(_ request: ImportDraft) async -> Bool {
        let file = request.file
        let existing = request.existingPart.flatMap { state.part($0) }
        let parent = existing.flatMap { state.latestRevision(of: $0) }
        let partID = existing?.id ?? request.partID
        let name = request.name
        let material = request.material
        let quantity = request.quantity
        let units = request.stlUnit.map { ["geometry": $0.rawValue] } ?? [:]
        let isNew = existing == nil
        let revision: String? = await perform("import", "Importing \(file.lastPathComponent)…") { client in
            let kind = try GeometryKind(file: file)
            let artifact = try client.addArtifact(file, mediaType: kind.mediaType)
            if isNew { try client.createPart(partID, name: name) }
            let revision = try client.createRevision(
                part: partID, artifacts: ["geometry": artifact], parent: parent?.id,
                material: material, quantity: quantity, units: units
            )
            _ = try client.inspect(revision)
            return revision
        }
        guard let revision else { return false }
        selectedRevision[partID] = revision
        route = .part(partID)
        let passed = state.latestEvidence("geometry.inspect", for: revision)?.passed ?? false
        banner = Banner(
            kind: passed ? .success : .info,
            title: passed ? "Imported and inspected \(name)" : "Imported \(name); the inspection did not pass",
            detail: passed ? nil : "Open the Inspect step to see why."
        )
        return true
    }

    func inspect(_ revision: String) async {
        await perform("inspect:\(revision)", "Inspecting…", success: "Inspection recorded") { client in
            try client.inspect(revision)
        }
    }

    /// Adds a mesh export to a new revision and measures the part by both methods.
    /// True once the revision is made and measured.
    @discardableResult
    func crossCheck(_ revision: RevisionRecord, mesh: URL, unit: STLUnit) async -> Bool {
        let existing = revision.artifacts
        var meshUnits = revision.units
        meshUnits["mesh"] = unit.rawValue
        let units = meshUnits
        let parent = revision.id
        let part = revision.part
        let material = revision.material
        let quantity = revision.quantity
        let created: String? = await perform("inspect:\(revision.id)", "Cross-checking with \(mesh.lastPathComponent)…") { client in
            var artifacts = existing
            artifacts["mesh"] = try client.addArtifact(mesh, mediaType: "model/stl")
            let next = try client.createRevision(
                part: part, artifacts: artifacts, parent: parent, material: material, quantity: quantity, units: units
            )
            _ = try client.inspect(next, crossCheck: "mesh")
            return next
        }
        guard let created else { return false }
        selectedRevision[part] = created
        banner = Banner(kind: .success, title: "Created a revision with the mesh and cross-checked it")
        return true
    }

    /// Records a new revision with a different material, quantity or both, keeping the same files.
    func revise(_ revision: RevisionRecord, material: String?, quantity: Int?) async {
        let artifacts = revision.artifacts
        let units = revision.units
        let parent = revision.id
        let part = revision.part
        let created: String? = await perform("revise:\(revision.id)", "Creating a revision…") { client in
            let next = try client.createRevision(
                part: part, artifacts: artifacts, parent: parent, material: material, quantity: quantity, units: units
            )
            _ = try client.inspect(next)
            return next
        }
        if let created {
            selectedRevision[part] = created
            banner = Banner(kind: .success, title: "Created revision \(Format.short(created))",
                            detail: "Run the requirement and manufacturability checks on it before quoting.")
        }
    }

    // MARK: Requirements

    /// True once the hub has recorded the dimension.
    func addDimension(part: String, nominal: String, upper: String, lower: String,
                      measure: String?, feature: String?, said: String) async -> Bool {
        await perform("requirements:\(part)", "Recording the dimension…",
                      success: "Recorded the dimension. Confirm it to treat it as fact.") { client in
            try client.addDimension(part: part, nominal: nominal, upper: upper, lower: lower,
                                    measure: measure, feature: feature, said: said)
        } != nil
    }

    func confirm(_ requirement: RequirementRecord, feature: String?) async {
        await perform("confirm:\(requirement.id)", "Confirming…", success: "Requirement confirmed") { client in
            try client.confirmRequirement(requirement.id, feature: feature)
        }
    }

    func answer(_ question: QuestionRecord, with text: String) async {
        await perform("answer:\(question.id)", "Recording the answer…", success: "Answer recorded") { client in
            try client.answerQuestion(question.id, answer: text)
        }
    }

    func readIntake(part: String, file: URL) async {
        let reply: Reply? = await perform("requirements:\(part)", "Reading \(file.lastPathComponent)…") { client in
            let artifact = try client.addArtifact(file, mediaType: "text/plain")
            return try client.readIntake(part: part, artifact: artifact)
        }
        if let reply { banner = Banner(kind: .success, title: reply.summary) }
    }

    func checkRequirements(_ revision: String) async {
        let reply: Reply? = await perform("requirements-check:\(revision)", "Checking requirements…") { client in
            try client.checkRequirements(revision)
        }
        if let reply {
            banner = Banner(kind: reply.checkPassed ? .success : .info, title: reply.checkPassed
                            ? "Every confirmed requirement is met" : "The requirements are not met yet",
                            detail: reply.checkPassed ? nil : (reply.findings.first ?? reply.nextActions.first))
        }
    }

    // MARK: Manufacturability and quotes

    func checkDFM(_ revision: String) async {
        let reply: Reply? = await perform("dfm:\(revision)", "Checking against the shop's machines…") { client in
            try client.checkDFM(revision)
        }
        guard let reply else { return }
        banner = Banner(kind: reply.checkPassed ? .success : .info, title: reply.summary)
        if !reply.checkPassed { await proposeOptions(revision) }
    }

    func proposeOptions(_ revision: String) async {
        let reply: Reply? = await perform("options:\(revision)", "Estimating changes…") { client in
            try client.proposeOptions(revision)
        }
        if let reply {
            options[revision] = (reply.metadata["options"]?.array ?? []).enumerated().map {
                DesignOption(index: $0.offset, json: $0.element)
            }
        }
    }

    /// True once the hub has recorded the quote.
    @discardableResult
    func requestQuote(_ revision: String, quantity: Int?) async -> Bool {
        let reply: Reply? = await perform("quote:\(revision)", "Pricing the job…") { client in
            try client.requestQuote(revision, quantity: quantity)
        }
        guard let reply, let id = reply.metadata["quote"]?.string else { return false }
        quoteStatus[id] = reply.metadata["status"]?.string
        banner = Banner(kind: .success, title: "Quote recorded", detail: reply.summary)
        return true
    }

    /// Asks the hub whether each quote is valid, expired or void. A quote it could not
    /// be asked about is "unknown", never left showing an older answer.
    func refreshQuoteStatuses() async {
        guard statusFlight.request() else { return }
        repeat {
            // The client is read with the workspace each time round: a rerun for a new workspace must not ask the old one.
            let workspace = workspaceKey
            let ids = state.quotes.map(\.id)
            if let client {
                // At most six `lsh` queries run at once, however many quotes there are.
                let gate = ConcurrencyGate(limit: 6)
                let statuses = await withTaskGroup(of: (String, String).self, returning: [String: String].self) { group in
                    for id in ids {
                        group.addTask {
                            await gate.acquire()
                            let status = await Task.detached {
                                (try? client.getQuote(id).metadata["status"]?.string) ?? QuoteRecord.unknownStatus
                            }.value
                            await gate.release()
                            return (id, status)
                        }
                    }
                    var result: [String: String] = Dictionary(minimumCapacity: ids.count)
                    for await (id, status) in group { result[id] = status }
                    return result
                }
                // A read asked for meanwhile runs next and lands instead.
                if workspace == workspaceKey, !statusFlight.dirty {
                    quoteStatus = statuses
                    scheduleExpiryCheck()
                }
            }
        } while statusFlight.finish()
    }

    private func scheduleExpiryCheck() {
        expiryCheck?.cancel()
        guard let next = QuoteRecord.nextExpiry(state.quotes, statuses: quoteStatus) else { return }
        // A second past the end, as the hub counts a quote expired from its expiry instant; at most a day ahead.
        let seconds = min(max(next.timeIntervalSinceNow, 0) + 1, 86_400)
        expiryCheck = Task { [weak self] in
            // The continuous clock keeps counting while the Mac sleeps.
            try? await Task.sleep(until: .now + .seconds(seconds), clock: .continuous)
            guard !Task.isCancelled else { return }
            await self?.refreshQuoteStatuses()
        }
    }

    // MARK: Shop

    /// True once the shop has recorded the machine.
    func declare(profile: MachineProfile) async -> Bool {
        guard let shopClient, let file = writeDeclaration(profile, name: "machine-profile") else { return false }
        defer { try? FileManager.default.removeItem(at: file) }
        return await perform("shop", "Declaring \(profile.name)…", success: "Declared machine profile \(profile.name)",
                             as: shopClient) { client in
            try client.declareMachineProfile(file)
        } != nil
    }

    /// True once the shop has recorded the price book.
    func declare(priceBook: PriceBook) async -> Bool {
        guard let shopClient, let file = writeDeclaration(priceBook, name: "price-book") else { return false }
        defer { try? FileManager.default.removeItem(at: file) }
        return await perform("shop", "Declaring the price book…", success: "Declared the price book", as: shopClient) { client in
            try client.declarePriceBook(file)
        } != nil
    }

    /// Writes a request file for one lsh call to the temporary folder.
    func writeDeclaration<T: Encodable>(_ value: T, name: String) -> URL? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        do {
            return try Self.writeRequestFile(value, name: name, encoder: encoder)
        } catch {
            noteFailure(Banner(kind: .failure, title: "Could not prepare the request", detail: error.localizedDescription))
            return nil
        }
    }

    /// Writes `value` as a request file for one lsh call, named `<name>-<UUID>.json` in the app's
    /// temporary folder. Callable off the main thread.
    nonisolated static func writeRequestFile<T: Encodable>(_ value: T, name: String, encoder: JSONEncoder) throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("lightspeed-harness", isDirectory: true)
        let file = folder.appendingPathComponent("\(name)-\(UUID().uuidString).json")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try encoder.encode(value).write(to: file)
        return file
    }

    /// Shows a failure that stopped a command before it reached the hub, and keeps it as that
    /// command's refusal, so a sheet that stays open shows this and not an earlier command's.
    func noteFailure(_ failure: Banner) {
        banner = failure
        commandFailure = failure
    }

    // MARK: Research and ledger

    /// True once the experiment is open.
    func openExperiment(id: String, spec: URL) async -> Bool {
        await perform("research", "Opening experiment \(id)…", success: "Opened experiment \(id)") { client in
            try client.openExperiment(id, spec: spec)
        } != nil
    }

    func verify() async {
        let result: VerifyResult? = await perform("verify", "Verifying the log and stored files…", changesState: false) { client in
            try client.verify()
        }
        if let result {
            verifyResult = result
            banner = Banner(kind: result.ok ? .success : .failure,
                            title: result.ok ? "Ledger verified: \(result.eventCount) events" : "Verification failed",
                            detail: result.ok ? nil : result.summary)
        }
    }

    func revealDataFolder() {
        try? FileManager.default.createDirectory(at: dataRoot, withIntermediateDirectories: true)
        NSWorkspace.shared.activateFileViewerSelecting([dataRoot.appendingPathComponent(tenant)])
    }

    // MARK: Derived

    func revision(for part: PartRecord) -> RevisionRecord? {
        if let chosen = selectedRevision[part.id], let revision = state.revisions[chosen] { return revision }
        return state.latestRevision(of: part)
    }

    func status(of part: PartRecord) -> PartStatus {
        guard let revision = state.latestRevision(of: part) else { return .draft }
        if state.quotes(for: part).contains(where: { quoteStatus[$0.id] == "valid" && $0.revision == revision.id }) {
            return .quoted
        }
        guard let inspection = state.latestEvidence("geometry.inspect", for: revision.id) else { return .draft }
        if !inspection.passed { return .attention }
        if state.latestEvidence("dfm.check", for: revision.id)?.passed == false { return .attention }
        return .inspected
    }
}

enum PartStatus {
    case draft, inspected, attention, quoted

    var title: String {
        switch self {
        case .draft: "Draft"
        case .inspected: "Inspected"
        case .attention: "Needs attention"
        case .quoted: "Quoted"
        }
    }

    var tone: Tone {
        switch self {
        case .draft: .neutral
        case .inspected: .neutral
        case .attention: .warning
        case .quoted: .positive
        }
    }
}

/// The dimension form as it was left on one part.
struct KeptDimension {
    var feature = ""
    var measure = "diameter"
    var draft = DimensionDraft()
    var nominalEdited = false
    var said = ""
}

/// What the import sheet hands back to the store.
struct ImportDraft: Sendable {
    var file: URL
    var name: String
    var partID: String
    var material: String?
    var quantity: Int?
    var stlUnit: STLUnit?
    var existingPart: String?
}

/// Opens the import sheet, optionally aimed at an existing part or a file.
struct ImportRequest: Identifiable {
    let id = UUID()
    var file: URL?
    var existingPart: String?
}
