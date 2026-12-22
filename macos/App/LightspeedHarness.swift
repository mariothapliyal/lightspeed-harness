import AppKit
import SwiftUI

#if !HARNESS_SMOKE_TEST
@main
#endif
enum LightspeedHarnessEntry {
    @MainActor static func main() {
        let arguments = CommandLine.arguments.dropFirst()
        if arguments.first == MacUpdateInstaller.argument {
            MacUpdateInstaller.run(Array(arguments.dropFirst()))
        } else {
            LightspeedHarnessApp.main()
        }
    }
}

struct LightspeedHarnessApp: App {
    @NSApplicationDelegateAdaptor(HarnessAppDelegate.self) private var delegate
    @StateObject private var store = WorkspaceStore()
    @StateObject private var updates = MacUpdateController()
    @AppStorage(SettingsKey.theme) private var themeRaw = InterfaceTheme.studio.rawValue
    @AppStorage(SettingsKey.appearance) private var appearanceRaw = Appearance.system.rawValue

    var body: some Scene {
        let spec = activate()
        Window("Lightspeed Harness", id: "main") {
            // A theme change rebuilds the window, as views read the theme when they are built; what was
            // typed on a part is kept in the store. Studio's light and dark colours follow the appearance
            // by themselves, so an appearance change rebuilds nothing.
            RootView()
                .id(spec.theme.rawValue)
                .environmentObject(store)
                .environment(\.accent, spec.accent)
                .tint(spec.accent)
                .preferredColorScheme(spec.colorScheme)
                .background(WindowReader { delegate.watch($0) })
                .onAppear {
                    NSApp.appearance = spec.nsAppearance
                    delegate.store = store
                    updates.delegate = delegate
                }
                .task { await updates.checkOnLaunch() }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1440, height: 900)
        .commands { HarnessCommands(store: store, updates: updates) }

        Settings {
            // Not rebuilt on a theme change, so the open tab and unapplied fields stay.
            SettingsView()
                .environmentObject(store)
                .environment(\.accent, spec.accent)
                .tint(spec.accent)
                .preferredColorScheme(spec.colorScheme)
        }
    }

    /// Resolves the chosen theme and makes it the one views draw with.
    private func activate() -> ThemeSpec {
        let theme = InterfaceTheme(rawValue: themeRaw) ?? .studio
        let appearance = Appearance(rawValue: appearanceRaw) ?? .system
        let spec = ThemeSpec.make(theme, appearance: appearance)
        ThemeSpec.current = spec
        NSApp?.appearance = spec.nsAppearance
        return spec
    }
}

struct HarnessCommands: Commands {
    @ObservedObject var store: WorkspaceStore
    @ObservedObject var updates: MacUpdateController

    var body: some Commands {
        CommandGroup(after: .appInfo) {
            Button(updates.checking ? "Checking for Updates…" : "Check for Updates…") {
                Task { await updates.check() }
            }
            .disabled(updates.checking || updates.installing)
        }
        CommandGroup(replacing: .newItem) {
            Button("Import Part…") { store.importRequest = ImportRequest() }
                .keyboardShortcut("o")
            Button("Import Sample Part") { store.importSample() }
                .keyboardShortcut("o", modifiers: [.command, .shift])
        }
        CommandMenu("Workspace") {
            Button("Refresh") { Task { await store.refresh(); await store.refreshQuoteStatuses() } }
                .keyboardShortcut("r", modifiers: [.command, .shift])
            Button("Verify Ledger") { Task { await store.verify() } }
                .keyboardShortcut("v", modifiers: [.command, .option])
            Divider()
            Button("Reveal Data Folder") { store.revealDataFolder() }
        }
        CommandGroup(after: .sidebar) {
            Button("Overview") { store.open(.overview) }.keyboardShortcut("1")
            Button("Parts") { store.open(.parts) }.keyboardShortcut("2")
            Button("Products") { store.open(.products) }.keyboardShortcut("3")
            Button("Quotes") { store.open(.quotes) }.keyboardShortcut("4")
            Button("Shop") { store.open(.shop) }.keyboardShortcut("5")
            Button("Research") { store.open(.research) }.keyboardShortcut("6")
            Button("Activity") { store.open(.activity) }.keyboardShortcut("7")
            Button("Tools") { store.open(.tools) }.keyboardShortcut("8")
            Button("Jobs") { store.open(.jobs) }.keyboardShortcut("9")
            Button("Design") { store.open(.design) }
            Button(store.designFullScreenTitle) { store.toggleDesignFullScreen() }
                .keyboardShortcut("f", modifiers: [.command, .shift])
                .disabled(store.route != .design)
            Divider()
            Menu("Interface") {
                ForEach(Array(InterfaceTheme.allCases.enumerated()), id: \.element) { index, theme in
                    Button(theme.isPrimary ? "\(theme.title) (default)" : theme.title) {
                        store.setTheme(theme)
                    }
                    .keyboardShortcut(KeyEquivalent(Character(String(index + 1))), modifiers: [.command, .option])
                }
            }
            Divider()
        }
    }
}

// MARK: - Root layout

struct RootView: View {
    @EnvironmentObject private var store: WorkspaceStore
    private let spec = ThemeSpec.current

    var body: some View {
        VStack(spacing: 0) {
            shell
            if spec.statusBar, !store.designFullScreen { StatusBar() }
        }
        .background(background)
        .ignoresSafeArea()
        .frame(minWidth: 1080, minHeight: 680)
        .task { await store.start() }
        .sheet(item: $store.importRequest) { request in
            ImportSheet(request: request).environmentObject(store)
        }
    }

    @ViewBuilder private var shell: some View {
        switch spec.nav {
        case .sidebar, .bracket:
            HStack(spacing: 0) {
                if !store.designFullScreen {
                    Sidebar().frame(width: Metric.sidebarWidth)
                    Rectangle().fill(Palette.hairline).frame(width: 1)
                }
                content(topBar: true)
            }
        case .glass:
            HStack(spacing: 0) {
                if !store.designFullScreen {
                    Sidebar().frame(width: Metric.sidebarWidth)
                        .padding(.leading, 12).padding(.vertical, 12)
                }
                content(topBar: true)
            }
        case .rail:
            HStack(spacing: 0) {
                if !store.designFullScreen {
                    IconRail()
                    Rectangle().fill(Palette.hairline).frame(width: 1)
                }
                content(topBar: true)
            }
        case .topTabs:
            VStack(spacing: 0) {
                if !store.designFullScreen { TopTabsBar() }
                content(topBar: false)
            }
        case .ribbon:
            VStack(spacing: 0) {
                if !store.designFullScreen { RibbonBar() }
                HStack(spacing: 0) {
                    if !store.designFullScreen {
                        ModelTree().frame(width: 264)
                        Rectangle().fill(Palette.hairline).frame(width: 1)
                    }
                    content(topBar: false)
                }
            }
        }
    }

    private func content(topBar: Bool) -> some View {
        VStack(spacing: 0) {
            if topBar, !store.designFullScreen {
                TopBar()
                Rectangle().fill(spec.nav == .glass ? Color.clear : Palette.hairline).frame(height: 1)
            }
            ReadErrorStrip().padding(.leading, store.designFullScreen ? 64 : 0)
            ZStack(alignment: .bottom) {
                page.frame(maxWidth: .infinity, maxHeight: .infinity)
                BannerHost()
            }
        }
    }

    @ViewBuilder private var background: some View {
        if spec.nav == .glass {
            RadialGradient(colors: [Color(hex: 0x2C302B), Color(hex: 0x141614), Color(hex: 0x0E0F0E)],
                           center: UnitPoint(x: 0.6, y: 0.35), startRadius: 0, endRadius: 1100)
        } else {
            Palette.canvas
        }
    }

    @ViewBuilder private var page: some View {
        switch store.route {
        case .overview: OverviewPage()
        case .parts: PartsPage()
        case .part(let id): PartPage(partID: id).id(id)
        case .products: ProductsPage()
        case .product(let id): ProductPage(productID: id).id(id)
        case .quotes: QuotesPage()
        case .shop: ShopPage()
        case .tools: ToolsPage()
        case .tool(let id): ToolPage(assemblyID: id).id(id)
        case .jobs: JobsPage()
        case .job(let id): JobPage(jobID: id).id(id)
        case .design: DesignPage()
        case .research: ResearchPage()
        case .activity: ActivityPage()
        }
    }
}

// MARK: - Sidebar

struct Sidebar: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var search = ""
    @State private var partsExpanded = true
    @FocusState private var searchFocused: Bool
    @Environment(\.accent) private var accent

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Color.clear.frame(height: 30)
            brand
                .padding(.horizontal, 14)
                .padding(.bottom, 14)
            searchField
                .padding(.horizontal, 12)
                .padding(.bottom, 12)
            workspaceCard
                .padding(.horizontal, 12)
                .padding(.bottom, 14)
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    NavRow(icon: "square.grid.2x2", title: "Overview", route: .overview)
                    partsSection
                    NavRow(icon: "shippingbox", title: "Products", route: .products,
                           badge: store.state.products.products.isEmpty ? nil : "\(store.state.products.products.count)")
                    NavRow(icon: "doc.text", title: "Quotes", route: .quotes, badge: quoteBadge)
                    NavRow(icon: "gearshape.2", title: "Shop", route: .shop, badge: shopBadge)
                    NavRow(icon: "wrench.and.screwdriver", title: "Tools", route: .tools)
                    NavRow(icon: "list.bullet.clipboard", title: "Jobs", route: .jobs)
                    NavRow(icon: "pencil.and.ruler", title: "Design", route: .design)
                    NavRow(icon: "flask", title: "Research", route: .research)
                    NavRow(icon: "list.bullet.rectangle", title: "Activity", route: .activity)
                }
                .padding(.horizontal, 8)
            }
            Spacer(minLength: 0)
            footer
        }
        .background {
            if ThemeSpec.current.cardStyle == .glass {
                RoundedRectangle(cornerRadius: Metric.radius, style: .continuous).fill(.ultraThinMaterial)
                    .overlay(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous).fill(Palette.card))
                    .overlay(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous).strokeBorder(Palette.hairline))
            } else {
                Palette.sidebar
            }
        }
    }

    @ViewBuilder private var brand: some View {
        if ThemeSpec.current.nav == .bracket {
            HStack {
                Text("[WORKSPACE]").font(Typeface.mono(15)).foregroundStyle(Palette.text)
                Spacer()
                Image(systemName: "chevron.left.2").font(.system(size: 12, weight: .bold)).foregroundStyle(Palette.accent)
            }
        } else {
            standardBrand
        }
    }

    private var standardBrand: some View {
        HStack(spacing: 9) {
            ZStack {
                RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Palette.inverse)
                Image(systemName: "bolt.fill").font(.system(size: 11, weight: .bold)).foregroundStyle(Palette.onInverse)
            }
            .frame(width: 24, height: 24)
            VStack(alignment: .leading, spacing: 1) {
                Text("Lightspeed").font(Typeface.ui(13.5, .semibold)).foregroundStyle(Palette.text)
                MonoLabel("Harness")
            }
            Spacer()
        }
    }

    private var searchField: some View {
        let shape = RoundedRectangle(cornerRadius: min(8, Metric.smallRadius + 1), style: .continuous)
        return HStack(spacing: 7) {
            Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(searchFocused ? Palette.text : Palette.tertiary)
            TextField("Search parts", text: $search)
                .textFieldStyle(.plain)
                .font(Typeface.ui(12.5))
                .focused($searchFocused)
                .onSubmit(openFirstMatch)
                .onExitCommand {
                    search = ""
                    searchFocused = false
                }
            if !search.isEmpty {
                Button { search = "" } label: {
                    Image(systemName: "xmark.circle.fill").font(.system(size: 11)).foregroundStyle(Palette.tertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            } else if !searchFocused {
                Text("⌘K")
                    .font(Typeface.mono(10, .medium))
                    .foregroundStyle(Palette.tertiary)
                    .padding(.horizontal, 5).padding(.vertical, 1)
                    .background(RoundedRectangle(cornerRadius: 4).strokeBorder(Palette.hairlineStrong))
                    .accessibilityHidden(true)
            }
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 6)
        .background(shape.fill(searchFocused ? Palette.card : Palette.well))
        .overlay(shape.strokeBorder(searchFocused ? Palette.accent : Palette.hairline, lineWidth: searchFocused ? 1.2 : 1))
        .background(shape.stroke(Palette.accent.opacity(searchFocused ? 0.22 : 0), lineWidth: 4))
        .animation(.easeOut(duration: 0.12), value: searchFocused)
        .background {
            Button("Search parts") { searchFocused = true }
                .keyboardShortcut("k")
                .opacity(0)
                .accessibilityHidden(true)
        }
        .onAppear {
            // Don't take keyboard focus at launch; ⌘K or a click brings it here.
            DispatchQueue.main.async { searchFocused = false }
        }
    }

    private var workspaceCard: some View {
        HStack(spacing: 9) {
            Text(String(store.tenant.prefix(1)).uppercased())
                .font(Typeface.mono(11, .bold))
                .foregroundStyle(accent)
                .frame(width: 26, height: 26)
                .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(accent.opacity(0.14)))
            VStack(alignment: .leading, spacing: 1) {
                Text(store.tenant).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                MonoLabel("\(Format.counted(store.state.parts.count, "part")) · \(store.actor)")
            }
            Spacer(minLength: 0)
            SettingsButton {
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 10)).foregroundStyle(Palette.tertiary)
                    .frame(width: 18, height: 22).contentShape(Rectangle())
            }
            .help("Change workspace in Settings")
            .accessibilityLabel("Workspace settings")
        }
        .padding(8)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Palette.raised))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.hairline))
        .hoverWash(radius: 10)
    }

    private var filteredParts: [PartRecord] {
        let query = search.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty else { return store.state.parts }
        return store.state.parts.filter {
            $0.name.localizedCaseInsensitiveContains(query) || $0.id.localizedCaseInsensitiveContains(query)
        }
    }

    private var partsSection: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 0) {
                NavRow(icon: "cube", title: "Parts", route: .parts, badge: store.state.parts.isEmpty ? nil : "\(store.state.parts.count)")
                Button { withAnimation(.easeOut(duration: 0.15)) { partsExpanded.toggle() } } label: {
                    Image(systemName: partsExpanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(Palette.tertiary)
                        .frame(width: 22, height: 28)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(partsExpanded ? "Collapse parts" : "Expand parts")
            }
            if partsExpanded || !search.isEmpty {
                ForEach(filteredParts.prefix(14)) { part in
                    PartTreeRow(part: part)
                }
                if filteredParts.isEmpty && !search.isEmpty {
                    Text("No parts match").font(Typeface.caption).foregroundStyle(Palette.tertiary).padding(.leading, 34).padding(.vertical, 4)
                }
            }
        }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 2) {
            SettingsButton {
                Label("Settings", systemImage: "slider.horizontal.3")
                    .font(Typeface.ui(12.5))
                    .foregroundStyle(Palette.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .contentShape(Rectangle())
                    .rowHover(radius: 8)
            }
            Rectangle().fill(Palette.hairline).frame(height: 1).padding(.vertical, 8)
            HStack(spacing: 9) {
                Text(initials)
                    .font(Typeface.mono(10.5, .semibold))
                    .foregroundStyle(Palette.text)
                    .frame(width: 28, height: 28)
                    .background(Circle().fill(Palette.raised))
                    .overlay(Circle().strokeBorder(Palette.hairline))
                VStack(alignment: .leading, spacing: 1) {
                    Text(NSFullUserName().isEmpty ? store.actor : NSFullUserName())
                        .font(Typeface.ui(12, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                    MonoLabel("Actor · \(store.actor)")
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 6)
        }
        .padding(.horizontal, 8)
        .padding(.bottom, 14)
    }

    private var initials: String {
        let name = NSFullUserName().isEmpty ? store.actor : NSFullUserName()
        let letters = name.split(separator: " ").prefix(2).compactMap(\.first)
        return String(letters).uppercased()
    }

    private var quoteBadge: String? {
        let valid = store.quoteAnswers.values.filter { $0.standing == .valid }.count
        return valid > 0 ? "\(valid)" : nil
    }

    private var shopBadge: String? {
        store.profiles.isEmpty || store.priceBook == nil ? "Set up" : nil
    }

    private func openFirstMatch() {
        if let first = filteredParts.first { store.route = .part(first.id) }
    }

}

/// Opens the Settings window: SettingsLink on macOS 14 and later, the menu action on 13.
struct SettingsButton<Label: View>: View {
    @ViewBuilder var label: () -> Label

    var body: some View {
        if #available(macOS 14.0, *) {
            SettingsLink(label: label).buttonStyle(.plain)
        } else {
            Button {
                NSApp.sendAction(Selector(("showSettingsWindow:")), to: nil, from: nil)
            } label: {
                label()
            }
            .buttonStyle(.plain)
        }
    }
}

struct NavRow: View {
    let icon: String
    let title: String
    let route: Route
    var badge: String?
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.accent) private var accent

    private var selected: Bool {
        switch (store.route, route) {
        case (.part, .parts): return false
        case (.product, .products): return true
        case (.tool, .tools): return true
        case (.job, .jobs): return true
        default: return store.route == route
        }
    }

    var body: some View {
        Button { store.route = route } label: {
            HStack(spacing: 9) {
                Image(systemName: icon)
                    .font(.system(size: 12, weight: .medium))
                    .frame(width: 16)
                    .foregroundStyle(selected ? accent : Palette.secondary)
                Text(ThemeSpec.current.uppercaseTitles ? title.uppercased() : title).font(Typeface.ui(12.5, selected ? .semibold : .regular))
                    .foregroundStyle(selected ? Palette.text : Palette.secondary)
                Spacer(minLength: 0)
                if let badge {
                    Text(badge)
                        .font(Typeface.mono(9.5, .medium))
                        .foregroundStyle(Palette.secondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Capsule().fill(Palette.raised))
                        .overlay(Capsule().strokeBorder(Palette.hairline))
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous).fill(selected ? Palette.raised : .clear)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(selected ? Palette.hairline : .clear)
            )
            .contentShape(Rectangle())
            .rowHover(radius: 8, enabled: !selected)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct PartTreeRow: View {
    let part: PartRecord
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.accent) private var accent

    private var selected: Bool { store.route == .part(part.id) }

    var body: some View {
        let status = store.status(of: part)
        Button { store.route = .part(part.id) } label: {
            HStack(spacing: 8) {
                Rectangle().fill(Palette.hairlineStrong).frame(width: 1, height: 22).padding(.leading, 17)
                Circle()
                    .fill(status.tone == .accent ? accent : (status.tone == .neutral ? Palette.tertiary : status.tone.color))
                    .frame(width: 6, height: 6)
                Text(part.name)
                    .font(Typeface.ui(12, selected ? .semibold : .regular))
                    .foregroundStyle(selected ? Palette.text : Palette.secondary)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text("R\(part.revisions.count)")
                    .font(Typeface.mono(9.5))
                    .foregroundStyle(Palette.tertiary)
            }
            .padding(.trailing, 10)
            .padding(.vertical, 1)
            .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(selected ? Palette.raised : .clear))
            .contentShape(Rectangle())
            .rowHover(radius: 7, enabled: !selected)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Part \(part.name), \(status.title)")
    }
}

// MARK: - Top bar

struct TopBar: View {
    @EnvironmentObject private var store: WorkspaceStore
    private let spec = ThemeSpec.current

    var body: some View {
        HStack(spacing: 10) {
            if spec.nav == .bracket { watchPath } else { breadcrumb }
            Spacer(minLength: 12)
            BusyIndicator()
            LedgerButton()
            Button { Task { await store.refresh(); await store.refreshQuoteStatuses() } } label: {
                Image(systemName: "arrow.clockwise").font(.system(size: 11.5, weight: .medium)).frame(width: 18, height: 16)
            }
            .buttonStyle(GhostButtonStyle(compact: true))
            .help("Refresh (⇧⌘R)")
            .accessibilityLabel("Refresh")
            if spec.nav == .bracket { alertsButton }
            ImportButton()
        }
        .padding(.horizontal, 20)
        .frame(height: 52)
        .background(spec.nav == .glass ? Color.clear : Palette.canvas)
    }

    private var breadcrumb: some View {
        HStack(spacing: 8) {
            MonoLabel(store.tenant)
            MonoLabel("/")
            if case .part(let id) = store.route {
                Button { store.route = .parts } label: { MonoLabel("Parts") }.buttonStyle(.plain).pointerCursor()
                MonoLabel("/")
                MonoLabel(store.state.part(id)?.name ?? id, color: Palette.text)
            } else if case .product(let id) = store.route {
                Button { store.route = .products } label: { MonoLabel("Products") }.buttonStyle(.plain).pointerCursor()
                MonoLabel("/")
                MonoLabel(store.state.products.product(id)?.name ?? id, color: Palette.text)
            } else if case .tool(let id) = store.route {
                Button { store.route = .tools } label: { MonoLabel("Tools") }.buttonStyle(.plain).pointerCursor()
                MonoLabel("/")
                MonoLabel(id, color: Palette.text)
            } else if case .job(let id) = store.route {
                Button { store.route = .jobs } label: { MonoLabel("Jobs") }.buttonStyle(.plain).pointerCursor()
                MonoLabel("/")
                MonoLabel(id, color: Palette.text)
            } else {
                MonoLabel(store.route.title, color: Palette.text)
            }
        }
    }

    private var watchPath: some View {
        HStack(spacing: 0) {
            Text("Lightspeed Harness/\(store.route.title)/").foregroundStyle(Palette.secondary)
            if case .part(let id) = store.route {
                Text(store.state.part(id)?.name ?? id).foregroundStyle(Palette.text)
            }
            if case .product(let id) = store.route {
                Text(store.state.products.product(id)?.name ?? id).foregroundStyle(Palette.text)
            }
            if case .tool(let id) = store.route {
                Text(id).foregroundStyle(Palette.text)
            }
            if case .job(let id) = store.route {
                Text(id).foregroundStyle(Palette.text)
            }
        }
        .font(Typeface.mono(12.5))
    }

    private var alertCount: Int {
        let state = store.state
        let failing = state.parts.compactMap { state.latestRevision(of: $0) }.flatMap { revision in
            ["geometry.inspect", "requirements.check", "dfm.check"].compactMap { state.latestEvidence($0, for: revision.id) }
        }.filter(store.needsAttention).count
        return failing + state.questions.filter { $0.answer == nil }.count + state.requirements.filter { !$0.isConfirmed }.count
    }

    private var alertsButton: some View {
        Button { store.route = .activity } label: {
            Label("ALERTS · \(alertCount)", systemImage: "bell.fill").font(Typeface.mono(11.5, .semibold))
                .padding(.horizontal, 12).padding(.vertical, 7)
                .foregroundStyle(Palette.onAccent)
                .background(Rectangle().fill(Palette.accent))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(alertCount) alerts")
    }
}

// MARK: - Banners

/// Stays on screen while the last read of the workspace or shop failed, so the
/// state shown is known to be the last good one, not the current log.
struct ReadErrorStrip: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if store.readError != nil || store.shopReadError != nil {
            VStack(alignment: .leading, spacing: 6) {
                if let error = store.readError {
                    AlertRow(text: "Could not read the workspace. What is shown is the last good read.", tone: .critical, detail: error)
                }
                if let error = store.shopReadError {
                    AlertRow(text: "Could not read the shop. Machines and prices shown are the last good read.", tone: .warning, detail: error)
                }
            }
            .padding(.horizontal, 24).padding(.vertical, 10)
            .background(Palette.raised)
            .overlay(alignment: .bottom) { Divided() }
        }
    }
}

struct BannerHost: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var hovering = false

    var body: some View {
        Group {
            if let banner = store.banner {
                BannerView(banner: banner) { store.banner = nil }
                    .onHover { hovering = $0 }
                    .padding(.bottom, 18)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                    .task(id: banner.id) {
                        try? await Task.sleep(nanoseconds: banner.kind == .failure ? 9_000_000_000 : 4_500_000_000)
                        // Hold the banner while the pointer rests on it.
                        while hovering && !Task.isCancelled {
                            try? await Task.sleep(nanoseconds: 400_000_000)
                        }
                        if store.banner?.id == banner.id { store.banner = nil }
                    }
            }
        }
        .animation(.spring(response: 0.3, dampingFraction: 0.85), value: store.banner)
    }
}

private struct BannerView: View {
    let banner: Banner
    let dismiss: () -> Void
    @Environment(\.accent) private var accent

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: icon).font(.system(size: 13, weight: .semibold)).foregroundStyle(color)
            VStack(alignment: .leading, spacing: 3) {
                Text(banner.title).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                ForEach(banner.findings, id: \.self) { finding in
                    Text(finding).font(Typeface.caption).foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let detail = banner.detail {
                    Text(detail).font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            Button(action: dismiss) {
                Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).foregroundStyle(Palette.tertiary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 11)
        .frame(maxWidth: 520)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Palette.raised))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(color.opacity(0.35)))
        .shadow(color: .black.opacity(0.35), radius: 24, y: 10)
    }

    private var icon: String {
        switch banner.kind {
        case .success: "checkmark.circle.fill"
        case .failure: "exclamationmark.octagon.fill"
        case .info: "info.circle.fill"
        }
    }

    private var color: Color {
        switch banner.kind {
        case .success: Palette.positive
        case .failure: Palette.critical
        case .info: accent
        }
    }
}

/// The standard page frame: a scrolling column with a title block.
struct PageScaffold<Actions: View, Content: View>: View {
    let title: String
    var subtitle: String?
    @ViewBuilder var actions: () -> Actions
    @ViewBuilder var content: () -> Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                HStack(alignment: .bottom, spacing: 12) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(title).font(Typeface.display).tracking(-0.6).foregroundStyle(Palette.text)
                        if let subtitle {
                            Text(subtitle).font(Typeface.body).foregroundStyle(Palette.secondary)
                        }
                    }
                    Spacer()
                    actions()
                }
                content()
            }
            .padding(24)
            .frame(maxWidth: 1480, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
    }
}
