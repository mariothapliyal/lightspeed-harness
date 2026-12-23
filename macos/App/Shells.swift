import AppKit
import SwiftUI

/// Navigation destinations shared by every shell.
struct NavItem: Identifiable {
    let route: Route
    let title: String
    let icon: String
    var id: String { title }

    static let all: [NavItem] = [
        NavItem(route: .overview, title: "Overview", icon: "square.grid.2x2"),
        NavItem(route: .parts, title: "Parts", icon: "cube"),
        NavItem(route: .products, title: "Products", icon: "shippingbox"),
        NavItem(route: .quotes, title: "Quotes", icon: "doc.text"),
        NavItem(route: .shop, title: "Shop", icon: "gearshape.2"),
        NavItem(route: .tools, title: "Tools", icon: "wrench.and.screwdriver"),
        NavItem(route: .jobs, title: "Jobs", icon: "list.bullet.clipboard"),
        NavItem(route: .design, title: "Design", icon: "pencil.and.ruler"),
        NavItem(route: .research, title: "Research", icon: "flask"),
        NavItem(route: .activity, title: "Log", icon: "list.bullet.rectangle")
    ]

    @MainActor
    func isSelected(in store: WorkspaceStore) -> Bool {
        if case .part = store.route { return route == .parts }
        if case .product = store.route { return route == .products }
        if case .tool = store.route { return route == .tools }
        if case .job = store.route { return route == .jobs }
        return store.route == route
    }
}

// MARK: - Drawing sheet: tabs across the top

struct TopTabsBar: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        // The tabs do not fit beside the name and the tenant at the narrowest window,
        // so the name goes first, then the tenant label, before any tab is cut short.
        ViewThatFits(in: .horizontal) {
            bar(brand: true, identity: true, spacing: 22)
            bar(brand: false, identity: true, spacing: 22)
            bar(brand: false, identity: false, spacing: 16)
        }
        .frame(height: 50)
        .background(Palette.sidebar)
        .overlay(alignment: .bottom) { Rectangle().fill(Palette.text).frame(height: 1) }
    }

    private func bar(brand: Bool, identity: Bool, spacing: CGFloat) -> some View {
        HStack(spacing: 26) {
            Color.clear.frame(width: 62, height: 1)
            if brand {
                Text("LIGHTSPEED HARNESS").font(Typeface.mono(11.5, .semibold)).tracking(1.6).foregroundStyle(Palette.text)
                    .lineLimit(1).fixedSize()
            }
            HStack(spacing: spacing) {
                ForEach(NavItem.all) { item in
                    let selected = item.isSelected(in: store)
                    Button { store.route = item.route } label: {
                        Text(item.title)
                            .font(Typeface.ui(13, selected ? .medium : .regular))
                            .foregroundStyle(selected ? Palette.text : Palette.secondary)
                            .lineLimit(1).fixedSize()
                            .padding(.vertical, 15)
                            .contentShape(Rectangle())
                            .overlay(alignment: .bottom) {
                                Rectangle().fill(selected ? Palette.text : .clear).frame(height: 2)
                            }
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(selected ? .isSelected : [])
                }
            }
            Spacer(minLength: 0)
            BusyIndicator()
            if identity { MonoLabel("\(store.tenant) · \(store.actor)").lineLimit(1).fixedSize() }
            LedgerButton()
            ImportButton()
        }
        .padding(.trailing, 24)
    }
}

// MARK: - Inspection report: icon rail

struct IconRail: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        VStack(spacing: 4) {
            Color.clear.frame(height: 30)
            Text("LH")
                .font(Typeface.ui(12, .bold))
                .foregroundStyle(Palette.onPrimary)
                .frame(width: 30, height: 30)
                .background(RoundedRectangle(cornerRadius: 6).fill(Palette.text))
                .padding(.bottom, 12)
            ForEach(NavItem.all) { item in
                let selected = item.isSelected(in: store)
                Button { store.route = item.route } label: {
                    VStack(spacing: 4) {
                        Image(systemName: item.icon).font(.system(size: 15))
                        Text(item.title).font(Typeface.ui(10))
                    }
                    .foregroundStyle(selected ? Palette.text : Palette.secondary)
                    .frame(width: 64, height: 54)
                    .background(selected ? Palette.canvas : .clear)
                    .overlay(alignment: .leading) { Rectangle().fill(selected ? Palette.accent : .clear).frame(width: 2) }
                    .rowHover(radius: 0, enabled: !selected)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(item.title)
            }
            Spacer()
            SettingsButton {
                Image(systemName: "slider.horizontal.3").font(.system(size: 14)).foregroundStyle(Palette.secondary)
                    .frame(width: 64, height: 40).contentShape(Rectangle())
            }
            .accessibilityLabel("Settings")
            .padding(.bottom, 14)
        }
        .frame(width: 64)
        .background(Palette.sidebar)
    }
}

// MARK: - Workstation: ribbon and model tree

struct RibbonBar: View {
    @EnvironmentObject private var store: WorkspaceStore

    private var revision: RevisionRecord? {
        guard case .part(let id) = store.route, let part = store.state.part(id) else { return nil }
        return store.revision(for: part)
    }

    /// Manufacturability needs a feature-bearing STEP model, as on the step page.
    private var hasStepModel: Bool { revision.map(store.state.hasStepModel) ?? false }

    /// Whether a tool can run now: a revision is open and the same command is not already running.
    private func ready(_ key: (RevisionRecord) -> String) -> Bool {
        guard let revision else { return false }
        return !store.isBusy(key(revision))
    }

    /// Why a tool that needs an open revision is off, for its help text.
    private func why(_ key: (RevisionRecord) -> String) -> String {
        revision == nil ? "Open a part first." : "This is already running."
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 2) {
                Color.clear.frame(width: 70, height: 1)
                Text("Lightspeed Harness").font(Typeface.ui(12, .semibold)).foregroundStyle(Palette.text).padding(.trailing, 14)
                ForEach(NavItem.all) { item in
                    let selected = item.isSelected(in: store)
                    Button { store.route = item.route } label: {
                        Text(item.title)
                            .font(Typeface.ui(11.5))
                            .foregroundStyle(selected ? Palette.text : Palette.secondary)
                            .padding(.horizontal, 12).padding(.vertical, 6)
                            .background(UnevenTop(radius: 5).fill(selected ? Palette.canvas : .clear))
                    }
                    .buttonStyle(.plain)
                }
                Spacer()
                BusyIndicator()
                MonoLabel("\(store.tenant) / \(store.actor)").padding(.trailing, 12)
            }
            .frame(height: 34, alignment: .bottom)
            .background(Palette.well)
            HStack(alignment: .top, spacing: 0) {
                group("File") {
                    tool("Import", "square.and.arrow.down") { store.importRequest = ImportRequest() }
                    tool("Revision", "doc.badge.plus", enabled: revision != nil, reason: "Open a part first.") {
                        if let revision { store.importRequest = ImportRequest(existingPart: revision.part) }
                    }
                }
                group("Measure") {
                    tool("Inspect", "viewfinder", enabled: ready { "inspect:\($0.id)" }, reason: why { "inspect:\($0.id)" }) {
                        if let revision { Task { await store.inspect(revision.id) } }
                    }
                }
                group("Make") {
                    tool("Run DFM", "gearshape.2", enabled: ready { "dfm:\($0.id)" } && hasStepModel && !store.profiles.isEmpty,
                         reason: revision == nil ? "Open a part first."
                             : (!hasStepModel ? "Needs a STEP model of this revision."
                                : (store.profiles.isEmpty ? "Declare a machine in Shop first." : "This is already running."))) {
                        if let revision { Task { await store.checkDFM(revision.id) } }
                    }
                    tool("Options", "list.bullet.indent", enabled: ready { "options:\($0.id)" }, reason: why { "options:\($0.id)" }) {
                        if let revision { Task { await store.proposeOptions(revision.id) } }
                    }
                }
                group("Commercial") {
                    tool("Quote", "doc.text", enabled: ready { "quote:\($0.id)" }, reason: why { "quote:\($0.id)" }) {
                        if let revision {
                            let quantity = Format.quoteQuantity(typed: store.keptQuantities[revision.id], revision: revision.quantity)
                            Task { await store.requestQuote(revision.id, quantity: quantity) }
                        }
                    }
                    tool("Quotes", "tray.full") { store.route = .quotes }
                }
                group("Ledger", last: true) {
                    tool("Verify", "checkmark.shield", enabled: !store.isBusy("verify"), reason: "This is already running.") { Task { await store.verify() } }
                    tool("Reveal", "folder") { store.revealDataFolder() }
                }
                Spacer()
            }
            .padding(.vertical, 6)
            .background(Palette.sidebar)
            Rectangle().fill(Color.black.opacity(0.5)).frame(height: 1)
        }
    }

    private func group<Content: View>(_ title: String, last: Bool = false, @ViewBuilder _ content: () -> Content) -> some View {
        VStack(spacing: 2) {
            HStack(spacing: 0) { content() }
            Text(title.uppercased()).font(Typeface.ui(9.5, .medium)).tracking(0.6).foregroundStyle(Palette.tertiary)
        }
        .padding(.horizontal, 8)
        .overlay(alignment: .trailing) { if !last { Rectangle().fill(Palette.hairline).frame(width: 1) } }
    }

    private func tool(_ title: String, _ icon: String, enabled: Bool = true, reason: String? = nil,
                      action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: icon).font(.system(size: 17, weight: .light))
                Text(title).font(Typeface.ui(10.5))
            }
            .foregroundStyle(Palette.text)
            .frame(minWidth: 56)
            .padding(.vertical, 5)
            .rowHover(radius: 4, enabled: enabled)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.4)
        .accessibilityLabel(title)
        .help(enabled ? "" : (reason ?? ""))
    }
}

private struct UnevenTop: Shape {
    let radius: CGFloat

    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.minX, y: rect.maxY))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.minY + radius))
        path.addQuadCurve(to: CGPoint(x: rect.minX + radius, y: rect.minY), control: CGPoint(x: rect.minX, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX - radius, y: rect.minY))
        path.addQuadCurve(to: CGPoint(x: rect.maxX, y: rect.minY + radius), control: CGPoint(x: rect.maxX, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY))
        path.closeSubpath()
        return path
    }
}

/// Parts, revisions, features, evidence and quotes as a browsable tree.
struct ModelTree: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var collapsed: Set<String> = []

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 1) {
                HStack {
                    MonoLabel("Browser")
                    Spacer()
                    MonoLabel(Format.counted(store.state.parts.count, "part"))
                }
                .padding(.horizontal, 10).padding(.vertical, 8)
                ForEach(store.state.parts) { part in partNode(part) }
                if store.state.parts.isEmpty {
                    Text("No parts. Use Import on the ribbon.").font(Typeface.caption).foregroundStyle(Palette.tertiary).padding(10)
                }
            }
        }
        .safeAreaInset(edge: .bottom) {
            VStack(alignment: .leading, spacing: 3) {
                MonoLabel("Shop · \(store.shopTenant)")
                Text(store.profiles.first.map { "\($0.name) · \($0.travel_mm.map { Format.mm($0) }.joined(separator: " × ")) mm" } ?? "No machine declared")
                    .font(Typeface.caption).foregroundStyle(Palette.text)
                Text(store.priceBook == nil ? "No price book" : "Price book declared").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(10)
            .background(Palette.sidebar)
            .overlay(alignment: .top) { Rectangle().fill(Palette.hairline).frame(height: 1) }
        }
        .background(Palette.sidebar)
    }

    @ViewBuilder private func partNode(_ part: PartRecord) -> some View {
        let open = store.route == .part(part.id) && !collapsed.contains(part.id)
        row(depth: 0, disclosure: open ? "▾" : "▸", selected: store.route == .part(part.id)) {
            Text(part.name).font(Typeface.ui(12, open ? .medium : .regular))
            Spacer()
            statusSquare(store.status(of: part).tone)
            Text("R\(part.revisions.count)").font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
        } action: {
            if store.route == .part(part.id) {
                if collapsed.contains(part.id) { collapsed.remove(part.id) } else { collapsed.insert(part.id) }
            } else {
                store.route = .part(part.id)
                collapsed.remove(part.id)
            }
        }
        if open, let revision = store.revision(for: part) {
            revisionNodes(part, revision)
        }
    }

    @ViewBuilder private func revisionNodes(_ part: PartRecord, _ revision: RevisionRecord) -> some View {
        ForEach(Array(part.revisions.enumerated().reversed()), id: \.element) { index, id in
            row(depth: 1, disclosure: id == revision.id ? "▾" : "▸", selected: false) {
                Text("Rev \(index + 1)").font(Typeface.ui(12))
                Text(Format.short(id)).font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
                Spacer()
                if id == part.revisions.last { MonoLabel("latest", color: Palette.positive) }
            } action: { store.selectedRevision[part.id] = id }
        }
        if let inspection = store.inspection(for: revision.id) {
            row(depth: 2, disclosure: "", selected: false) { Text("Features").font(Typeface.ui(12)).foregroundStyle(Palette.secondary) } action: {}
            ForEach(inspection.features) { feature in
                row(depth: 3, disclosure: "○", selected: false) {
                    Text(feature.id).font(Typeface.mono(11))
                    Spacer()
                    Text("⌀\(Format.mm(feature.diameter))").font(Typeface.mono(11)).foregroundStyle(Palette.secondary)
                } action: {}
            }
        }
        let evidence = store.state.evidence(for: revision.id)
        if !evidence.isEmpty {
            row(depth: 2, disclosure: "", selected: false) { Text("Evidence").font(Typeface.ui(12)).foregroundStyle(Palette.secondary) } action: {}
            ForEach(evidence) { record in
                row(depth: 3, disclosure: "", selected: false) {
                    statusSquare(record.passed ? .positive : .warning)
                    Text(record.checkTitle).font(Typeface.ui(11.5))
                    Spacer()
                    Text(Format.short(record.id)).font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
                } action: { copyToPasteboard(record.id) }
            }
        }
        let quotes = store.state.quotes.filter { $0.revision == revision.id }
        ForEach(quotes) { quote in
            row(depth: 2, disclosure: "", selected: false) {
                statusSquare(store.quoteAnswers[quote.id]?.standing == .valid ? .positive : .neutral)
                Text("Quote \(Format.short(quote.id))").font(Typeface.ui(11.5))
                Spacer()
                if let total = quote.price?.total {
                    // Two lines, ex GST first: both figures do not fit the tree's width on one.
                    VStack(alignment: .trailing, spacing: 1) {
                        Text("\(Amount.dollars(total.exGST)) ex").foregroundStyle(Palette.text)
                        Text("\(Amount.dollars(total.inclGST)) incl").foregroundStyle(Palette.secondary)
                    }
                    .font(Typeface.mono(10.5)).lineLimit(1).minimumScaleFactor(0.8)
                }
            } action: { store.route = .quotes }
        }
    }

    private func statusSquare(_ tone: Tone) -> some View {
        RoundedRectangle(cornerRadius: 1.5).fill(tone == .neutral ? Palette.tertiary : tone.color).frame(width: 8, height: 8)
    }

    private func row<Content: View>(
        depth: Int, disclosure: String, selected: Bool,
        @ViewBuilder _ content: () -> Content, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Text(disclosure).font(Typeface.ui(10)).foregroundStyle(Palette.tertiary).frame(width: 10)
                content()
            }
            .foregroundStyle(Palette.text)
            .padding(.leading, 10 + CGFloat(depth) * 16)
            .padding(.trailing, 10)
            .padding(.vertical, 4)
            .background(selected ? Palette.accent.opacity(0.28) : .clear)
            .rowHover(radius: 0, enabled: !selected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Shared bits

struct StatusBar: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        HStack(spacing: 18) {
            HStack(spacing: 6) {
                Circle().fill(store.isBusy ? Palette.warning : Palette.positive).frame(width: 6, height: 6)
                Text(store.busy.values.sorted().first ?? "Ready")
            }
            Text("tenant \(store.tenant)")
            Text("shop \(store.shopTenant)")
            Text("seq \(store.state.seq)\(store.verifyResult.map { " · \($0.status(seq: store.state.seq))" } ?? "")")
            Spacer()
            if case .part(let id) = store.route { Text("part \(id)") }
            if case .product(let id) = store.route { Text("product \(id)") }
            if case .tool(let id) = store.route { Text("tool \(id)") }
            if case .job(let id) = store.route { Text("job \(id)") }
            Text("units mm")
            Text(store.harnessVersion.isEmpty ? "lsh" : store.harnessVersion)
        }
        .font(Typeface.mono(10.5))
        .foregroundStyle(Palette.secondary)
        .lineLimit(1)
        .padding(.horizontal, 14)
        .frame(height: 26)
        .background(Palette.sidebar)
        .overlay(alignment: .top) { Rectangle().fill(Palette.hairline).frame(height: 1) }
    }
}

struct BusyIndicator: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let message = store.busy.values.sorted().first {
            HStack(spacing: 7) {
                Spinner()
                Text(message).font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary).lineLimit(1)
            }
        }
    }
}

struct ImportButton: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        Button { store.importRequest = ImportRequest() } label: {
            Label("Import part", systemImage: "plus").labelStyle(.titleAndIcon)
        }
        .buttonStyle(PrimaryButtonStyle())
        .help("Import a STEP or STL file (⌘O)")
    }
}

struct LedgerButton: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var hovering = false

    var body: some View {
        Button { Task { await store.verify() } } label: {
            HStack(spacing: 6) {
                if store.isBusy("verify") {
                    Spinner(size: 8)
                } else {
                    Circle().fill(color).frame(width: 6, height: 6)
                }
                Text(store.isBusy("verify") ? "VERIFYING" : text).font(Typeface.mono(10.5, .medium))
                Text("· \(store.state.seq)").font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
            }
            .foregroundStyle(Palette.secondary)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: max(Metric.smallRadius, 0) + 6).fill(Palette.raised))
            .overlay(RoundedRectangle(cornerRadius: max(Metric.smallRadius, 0) + 6)
                .strokeBorder(hovering ? Palette.hairlineStrong : Palette.hairline))
            .onHover { hovering = $0 }
            .animation(.easeOut(duration: 0.12), value: hovering)
        }
        .buttonStyle(.plain)
        .disabled(store.isBusy("verify"))
        .help("Rebuild the state from the log and re-check every stored file")
        .accessibilityLabel("Verify ledger")
    }

    private var text: String {
        guard let result = store.verifyResult else { return "VERIFY LEDGER" }
        if !result.ok { return "LEDGER FAILED" }
        return result.isCurrent(seq: store.state.seq) ? "LEDGER VERIFIED" : "VERIFIED AT \(result.eventCount)"
    }

    private var color: Color {
        guard let result = store.verifyResult else { return Palette.tertiary }
        if !result.ok { return Palette.critical }
        return result.isCurrent(seq: store.state.seq) ? Palette.positive : Palette.tertiary
    }
}
