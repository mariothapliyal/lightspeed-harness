import AppKit
import SwiftUI

@main
struct LightspeedHarnessApp: App {
    @StateObject private var store = WorkspaceStore()
    @AppStorage(SettingsKey.accent) private var accent = Accent.lime.rawValue
    @AppStorage(SettingsKey.appearance) private var appearance = Appearance.dark.rawValue

    var body: some Scene {
        Window("Lightspeed Harness", id: "main") {
            RootView()
                .environmentObject(store)
                .environment(\.accent, currentAccent.color)
                .tint(currentAccent.color)
                .preferredColorScheme(currentAppearance.colorScheme)
                .onAppear { NSApp.appearance = currentAppearance.nsAppearance }
                .onChange(of: appearance) { _ in NSApp.appearance = currentAppearance.nsAppearance }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1440, height: 900)
        .commands { HarnessCommands(store: store) }

        Settings {
            SettingsView()
                .environmentObject(store)
                .environment(\.accent, currentAccent.color)
                .tint(currentAccent.color)
                .preferredColorScheme(currentAppearance.colorScheme)
        }
    }

    private var currentAccent: Accent { Accent(rawValue: accent) ?? .lime }
    private var currentAppearance: Appearance { Appearance(rawValue: appearance) ?? .dark }
}

struct HarnessCommands: Commands {
    @ObservedObject var store: WorkspaceStore

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button("Import Part…") { store.importRequest = ImportRequest() }
                .keyboardShortcut("o")
            Button("Import Sample Part") { importSample() }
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
            Button("Overview") { store.route = .overview }.keyboardShortcut("1")
            Button("Parts") { store.route = .parts }.keyboardShortcut("2")
            Button("Quotes") { store.route = .quotes }.keyboardShortcut("3")
            Button("Shop") { store.route = .shop }.keyboardShortcut("4")
            Button("Research") { store.route = .research }.keyboardShortcut("5")
            Button("Activity") { store.route = .activity }.keyboardShortcut("6")
            Divider()
        }
    }

    private func importSample() {
        guard let sample = Bundle.main.url(forResource: "plate_with_hole", withExtension: "step") else { return }
        store.importRequest = ImportRequest(file: sample)
    }
}

// MARK: - Root layout

struct RootView: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        HStack(spacing: 0) {
            Sidebar()
                .frame(width: Metric.sidebarWidth)
            Rectangle().fill(Palette.hairline).frame(width: 1)
            VStack(spacing: 0) {
                TopBar()
                Rectangle().fill(Palette.hairline).frame(height: 1)
                ZStack(alignment: .bottom) {
                    page
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    BannerHost()
                }
            }
            .background(Palette.canvas)
        }
        .background(Palette.canvas)
        .ignoresSafeArea()
        .frame(minWidth: 1080, minHeight: 680)
        .task { await store.start() }
        .sheet(item: $store.importRequest) { request in
            ImportSheet(request: request).environmentObject(store)
        }
    }

    @ViewBuilder private var page: some View {
        switch store.route {
        case .overview: OverviewPage()
        case .parts: PartsPage()
        case .part(let id): PartPage(partID: id).id(id)
        case .quotes: QuotesPage()
        case .shop: ShopPage()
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
                    NavRow(icon: "doc.text", title: "Quotes", route: .quotes, badge: quoteBadge)
                    NavRow(icon: "gearshape.2", title: "Shop", route: .shop, badge: shopBadge)
                    NavRow(icon: "flask", title: "Research", route: .research)
                    NavRow(icon: "list.bullet.rectangle", title: "Activity", route: .activity)
                }
                .padding(.horizontal, 8)
            }
            Spacer(minLength: 0)
            footer
        }
        .background(Palette.sidebar)
    }

    private var brand: some View {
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
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(Palette.tertiary)
            TextField("Search parts", text: $search)
                .textFieldStyle(.plain)
                .font(Typeface.ui(12.5))
                .onSubmit(openFirstMatch)
            if !search.isEmpty {
                Button { search = "" } label: {
                    Image(systemName: "xmark.circle.fill").font(.system(size: 11)).foregroundStyle(Palette.tertiary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.hairline))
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
                MonoLabel("\(store.state.parts.count) parts · \(store.actor)")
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
        let valid = store.quoteStatus.values.filter { $0 == "valid" }.count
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
                Text(title).font(Typeface.ui(12.5, selected ? .semibold : .regular))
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
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Part \(part.name), \(status.title)")
    }
}

// MARK: - Top bar

struct TopBar: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        HStack(spacing: 10) {
            breadcrumb
            Spacer(minLength: 12)
            if let message = store.busy.values.sorted().first {
                HStack(spacing: 7) {
                    Spinner()
                    Text(message).font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary).lineLimit(1)
                }
                .transition(.opacity)
            }
            ledgerPill
            Button { Task { await store.refresh(); await store.refreshQuoteStatuses() } } label: {
                Image(systemName: "arrow.clockwise").font(.system(size: 11.5, weight: .medium)).frame(width: 18, height: 16)
            }
            .buttonStyle(GhostButtonStyle(compact: true))
            .help("Refresh (⇧⌘R)")
            .accessibilityLabel("Refresh")
            Button { store.importRequest = ImportRequest() } label: {
                Label("Import part", systemImage: "plus").labelStyle(.titleAndIcon)
            }
            .buttonStyle(PrimaryButtonStyle())
            .keyboardShortcut("i", modifiers: [.command, .shift])
            .help("Import a STEP or STL file (⌘O)")
        }
        .padding(.horizontal, 20)
        .frame(height: 52)
        .background(Palette.canvas)
        .animation(.easeOut(duration: 0.15), value: store.busy.isEmpty)
    }

    private var breadcrumb: some View {
        HStack(spacing: 8) {
            Image(systemName: "square.split.2x1").font(.system(size: 11)).foregroundStyle(Palette.tertiary)
            MonoLabel(store.tenant)
            MonoLabel("/")
            if case .part(let id) = store.route {
                Button { store.route = .parts } label: { MonoLabel("Parts") }.buttonStyle(.plain)
                MonoLabel("/")
                MonoLabel(store.state.part(id)?.name ?? id, color: Palette.text)
            } else {
                MonoLabel(store.route.title, color: Palette.text)
            }
        }
    }

    private var ledgerPill: some View {
        Button { Task { await store.verify() } } label: {
            HStack(spacing: 6) {
                Circle().fill(ledgerColor).frame(width: 6, height: 6)
                Text(ledgerText).font(Typeface.mono(10.5, .medium))
                Text("· \(store.state.seq) EVT").font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
            }
            .foregroundStyle(Palette.secondary)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Capsule().fill(Palette.raised))
            .overlay(Capsule().strokeBorder(Palette.hairline))
        }
        .buttonStyle(.plain)
        .help("Rebuild the state from the log and re-check every stored file")
        .accessibilityLabel("Verify ledger")
    }

    private var ledgerText: String {
        guard let result = store.verifyResult else { return "VERIFY LEDGER" }
        return result.ok ? "LEDGER VERIFIED" : "LEDGER FAILED"
    }

    private var ledgerColor: Color {
        guard let result = store.verifyResult else { return Palette.tertiary }
        return result.ok ? Palette.positive : Palette.critical
    }
}

// MARK: - Banners

struct BannerHost: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        Group {
            if let banner = store.banner {
                BannerView(banner: banner) { store.banner = nil }
                    .padding(.bottom, 18)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                    .task(id: banner.id) {
                        try? await Task.sleep(nanoseconds: banner.kind == .failure ? 9_000_000_000 : 4_500_000_000)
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
