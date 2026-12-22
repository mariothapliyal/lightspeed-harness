import AppKit
import SwiftUI
import UniformTypeIdentifiers

// MARK: - Research

struct ResearchPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var opening = false

    private var experiments: [(String, JSON)] {
        (store.state.experiments.object ?? [:]).sorted { $0.key < $1.key }
    }

    private var practices: [(String, JSON)] {
        (store.state.practices.object ?? [:]).sorted { $0.key < $1.key }
    }

    var body: some View {
        PageScaffold(title: "Research", subtitle: "Experiments fix their pass rule up front; the hub computes each verdict from recorded trials.") {
            Button { opening = true } label: { Label("Open experiment…", systemImage: "flask") }
                .buttonStyle(AccentButtonStyle())
        } content: {
            HStack(spacing: Metric.gutter) {
                StatTile(label: "Experiments", value: "\(experiments.count)", caption: "\(experiments.filter { $0.1["conclusion"]?.isNull == false && $0.1["conclusion"] != nil }.count) concluded", icon: "flask")
                StatTile(label: "Trials", value: "\(experiments.reduce(0) { $0 + ($1.1["trials"]?.array?.count ?? 0) })", caption: "Measured or simulated", icon: "waveform.path.ecg")
                StatTile(label: "Practices", value: "\(practices.count)", caption: "Promoted from supported arms", tone: practices.isEmpty ? .neutral : .positive, icon: "checkmark.seal")
            }
            HStack(alignment: .top, spacing: Metric.gutter) {
                Panel("Experiments") {
                    if experiments.isEmpty {
                        EmptyState(icon: "flask", title: "No experiments yet",
                                   message: "Open one from a JSON specification, or drive it with the Python R&D runner through lsh research.")
                    } else {
                        VStack(spacing: 10) {
                            ForEach(experiments, id: \.0) { ExperimentRow(id: $0.0, record: $0.1) }
                        }
                    }
                }
                .frame(maxWidth: .infinity)
                Panel("Practices in force") {
                    if practices.isEmpty {
                        Text("A practice appears once a supported arm is promoted.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                    } else {
                        VStack(alignment: .leading, spacing: 12) {
                            ForEach(practices, id: \.0) { id, practice in
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(practice["statement"]?.string ?? id).font(Typeface.ui(12.5, .medium)).foregroundStyle(Palette.text)
                                        .fixedSize(horizontal: false, vertical: true)
                                    HStack(spacing: 6) {
                                        MonoLabel(practice["evidence"]?.string ?? "")
                                        MonoLabel("· \(practice["arm"]?.string ?? "")")
                                        if practice["retired"]?.isNull == false, practice["retired"] != nil {
                                            StatusPill(text: "RETIRED", tone: .warning)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                .frame(width: 380)
            }
        }
        .sheet(isPresented: $opening) { OpenExperimentSheet().environmentObject(store) }
    }
}

private struct ExperimentRow: View {
    let id: String
    let record: JSON
    @State private var expanded = false

    var body: some View {
        let conclusion = record["conclusion"]
        let concluded = conclusion != nil && conclusion?.isNull == false
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Image(systemName: "flask").foregroundStyle(Palette.secondary)
                VStack(alignment: .leading, spacing: 2) {
                    Text(id).font(Typeface.mono(12, .semibold)).foregroundStyle(Palette.text)
                    MonoLabel("Opened by \(record["opened_by"]?.string ?? "?") · \(record["trials"]?.array?.count ?? 0) trials")
                }
                Spacer()
                StatusPill(text: concluded ? "CONCLUDED" : "OPEN", tone: concluded ? .positive : .accent)
                Button { expanded.toggle() } label: {
                    Image(systemName: expanded ? "chevron.up" : "chevron.down").font(.system(size: 10, weight: .semibold))
                }
                .buttonStyle(GhostButtonStyle(compact: true))
                .accessibilityLabel(expanded ? "Hide details" : "Show details")
            }
            if expanded {
                ScrollView(.horizontal) {
                    Text(record.prettyText).font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary).textSelection(.enabled)
                }
                .frame(maxHeight: 240)
                .padding(10)
                .background(RoundedRectangle(cornerRadius: 8).fill(Palette.well))
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.hairline))
    }
}

private struct OpenExperimentSheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var id = ""
    @State private var spec: URL?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Open an experiment").font(Typeface.title).foregroundStyle(Palette.text)
            Text("The specification fixes the arms and the pass rule before any trial is recorded. See docs/16-rnd-harness.md for the format.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            LabeledField(label: "Experiment identifier") {
                TextField("stepover-finish-2026", text: $id).fieldStyle().font(Typeface.mono(12))
            }
            if !id.isEmpty && !Format.isIdentifier(id) {
                MonoLabel("Use 1 to 64 characters from a to z, 0 to 9, - and _", color: Palette.critical)
            }
            HStack {
                Text(spec?.lastPathComponent ?? "No specification chosen").font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                Spacer()
                Button("Choose JSON…") {
                    let panel = NSOpenPanel()
                    panel.allowedContentTypes = [.json]
                    if panel.runModal() == .OK { spec = panel.url }
                }
                .buttonStyle(GhostButtonStyle())
            }
            .card(padding: 12, fill: Palette.well)
            SheetActions(title: "Open", systemImage: "play", enabled: Format.isIdentifier(id) && spec != nil) {
                guard let spec else { return false }
                return await store.openExperiment(id: id, spec: spec)
            }
        }
        .padding(24)
        .frame(width: 480)
        .background(Palette.card)
    }
}

// MARK: - Activity

struct ActivityPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var category: String = "all"
    @State private var query = ""
    @State private var selected: Int?

    private var events: [LedgerEvent] {
        store.events.reversed().filter { event in
            (category == "all" || event.category.rawValue == category)
                && (query.isEmpty || event.title.localizedCaseInsensitiveContains(query) || event.actor.localizedCaseInsensitiveContains(query)
                    || event.digest.hasPrefix(query.lowercased()))
        }
    }

    var body: some View {
        let events = events
        return PageScaffold(title: "Activity", subtitle: "The append-only event log. Each entry names the hash of the one before it.") {
            HStack(spacing: 8) {
                Button { store.revealDataFolder() } label: { Label("Reveal data", systemImage: "folder") }
                    .buttonStyle(GhostButtonStyle())
                Button { Task { await store.verify() } } label: { Label("Verify ledger", systemImage: "checkmark.shield") }
                    .buttonStyle(AccentButtonStyle())
                    .disabled(store.isBusy("verify"))
            }
        } content: {
            verifyBanner
            HStack(spacing: 10) {
                HStack(spacing: 7) {
                    Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(Palette.tertiary)
                    TextField("Search events, actors or a digest", text: $query).textFieldStyle(.plain).font(Typeface.ui(12.5))
                }
                .fieldStyle()
                .frame(maxWidth: 340)
                Segmented(options: [("all", "ALL")] + LedgerEvent.Category.allCases.map { ($0.rawValue, $0.rawValue.uppercased()) }, selection: $category)
                Spacer()
                MonoLabel(events.count > 400 ? "Newest 400 of \(events.count) shown · search for older" : "\(events.count) of \(store.events.count)")
            }
            HStack(alignment: .top, spacing: Metric.gutter) {
                timeline(events).frame(maxWidth: .infinity)
                detail.frame(width: 420)
            }
        }
    }

    private var verifyBanner: some View {
        let result = store.verifyResult
        let seq = store.state.seq
        let current = result?.isCurrent(seq: seq) == true
        return HStack(spacing: 12) {
            Image(systemName: result?.ok == false ? "xmark.shield" : "checkmark.shield")
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(result.map { $0.ok ? (current ? Palette.positive : Palette.tertiary) : Palette.critical } ?? Palette.tertiary)
            VStack(alignment: .leading, spacing: 2) {
                Text(result.map { $0.ok ? (current ? "Ledger verified" : "Ledger verified at event \($0.eventCount)") : "Verification failed" }
                     ?? "Not verified this session")
                    .font(Typeface.headline).foregroundStyle(Palette.text)
                Text(result.map { $0.ok && !current && seq > $0.eventCount
                        ? "\(seq - $0.eventCount) events were added since. Verify again to cover them." : $0.summary }
                     ?? "Verification rebuilds the state from the log and re-checks the hash of every stored file.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            Spacer()
            MonoLabel("Tenant · \(store.tenant)")
        }
        .card()
    }

    private func timeline(_ events: [LedgerEvent]) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if events.isEmpty {
                EmptyState(icon: "list.bullet.rectangle", title: "No events", message: "Events appear as you import parts and run checks.")
            } else {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(groupedDays(events), id: \.0) { day, items in
                        MonoLabel(day.formatted(date: .complete, time: .omitted)).padding(.horizontal, 16).padding(.top, 14).padding(.bottom, 6)
                        ForEach(items) { event in
                            Button { selected = event.seq } label: {
                                HStack(spacing: 12) {
                                    Text("#\(event.seq)").font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary).frame(width: 42, alignment: .leading)
                                    EventLine(event: event)
                                    Text(event.date.formatted(date: .omitted, time: .standard)).font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
                                }
                                .padding(.horizontal, 16)
                                .padding(.vertical, 8)
                                .background(selected == event.seq ? Palette.raised : Color.clear)
                                .rowHover(radius: 0, enabled: selected != event.seq)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }
        }
        .padding(.bottom, 8)
        .card(padding: 0)
    }

    private func groupedDays(_ events: [LedgerEvent]) -> [(Date, [LedgerEvent])] {
        let calendar = Calendar.current
        let groups = Dictionary(grouping: events.prefix(400)) { calendar.startOfDay(for: $0.date) }
        return groups.sorted { $0.key > $1.key }.map { ($0.key, $0.value.sorted { $0.seq > $1.seq }) }
    }

    private var detail: some View {
        let selectedEvent = selected.flatMap { store.event(seq: $0) }
        return Panel("Event", accessory: {
            if let event = selectedEvent {
                Button { copyToPasteboard(event.kind.prettyText) } label: { Label("Copy JSON", systemImage: "doc.on.doc") }
                    .buttonStyle(GhostButtonStyle(compact: true))
            }
        }) {
            if let event = selectedEvent {
                VStack(alignment: .leading, spacing: 10) {
                    Text(event.title).font(Typeface.ui(14, .semibold)).foregroundStyle(Palette.text)
                    KeyValueRow(key: "Sequence", value: "#\(event.seq)")
                    KeyValueRow(key: "Recorded", value: event.date.formatted(date: .abbreviated, time: .standard))
                    KeyValueRow(key: "Actor", value: event.actor)
                    KeyValueRow(key: "Signed", value: event.signedBy.map { "With key \(Format.short($0))" } ?? "Not signed")
                    KeyValueRow(key: "Type", value: event.type)
                    HStack {
                        Text("Digest").font(Typeface.caption).foregroundStyle(Palette.secondary)
                        Spacer()
                        DigestLabel(digest: event.digest, length: 16)
                    }
                    ScrollView([.horizontal, .vertical]) {
                        Text(event.kind.prettyText).font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary)
                            .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(height: 300)
                    .padding(10)
                    .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Palette.well))
                }
            } else {
                Text("Select an event to see what was recorded.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
            }
        }
    }
}

// MARK: - Settings

struct SettingsView: View {
    @AppStorage("settingsTab") private var tab = "general"

    var body: some View {
        TabView(selection: $tab) {
            GeneralSettings().tabItem { Label("General", systemImage: "gearshape") }.tag("general")
            AppearanceSettings().tabItem { Label("Appearance", systemImage: "paintpalette") }.tag("appearance")
            DesignAgentSettings().tabItem { Label("Design Agent", systemImage: "bubble.left") }.tag("designAgent")
            AdvancedSettings().tabItem { Label("Advanced", systemImage: "wrench.and.screwdriver") }.tag("advanced")
        }
        .frame(width: 600, height: 560)
    }
}

private struct GeneralSettings: View {
    @EnvironmentObject private var store: WorkspaceStore
    @AppStorage(SettingsKey.tenant) private var tenant = Defaults.tenant
    @AppStorage(SettingsKey.actor) private var actor = Defaults.actor
    @AppStorage(SettingsKey.shop) private var shop = Defaults.shop
    @State private var draftTenant = ""
    @State private var draftActor = ""
    @State private var draftShop = ""

    var body: some View {
        Form {
            Section {
                TextField("Workspace tenant", text: $draftTenant)
                TextField("Shop tenant", text: $draftShop)
                TextField("Your actor name", text: $draftActor)
            } header: {
                Text("Identity")
            } footer: {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Every command is recorded with the tenant and actor. Parts live in the workspace tenant; machines and prices in the shop tenant.")
                        .font(.caption).foregroundStyle(.secondary)
                    if !valid {
                        Text("Each name may use only a to z, 0 to 9, - and _, up to 64 characters. It is used exactly as typed: the actor must match the name in the sourcing policy.")
                            .font(.caption).foregroundStyle(Palette.warning)
                    }
                }
            }
            HStack {
                Spacer()
                Button("Apply") { apply() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!changed || !valid)
            }
            SigningKeySection()
        }
        .formStyle(.grouped)
        .onAppear {
            draftTenant = tenant
            draftActor = actor
            draftShop = shop
        }
    }

    private var changed: Bool { draftTenant != tenant || draftActor != actor || draftShop != shop }
    /// Checked with the hub's rule and used as typed, never rewritten.
    private var valid: Bool { [draftTenant, draftActor, draftShop].allSatisfy(Format.isIdentifier) }

    private func apply() {
        guard valid else { return }
        tenant = draftTenant
        actor = draftActor
        shop = draftShop
        Task { await store.reloadForSettings() }
    }
}

/// This Mac's Secure Enclave key for the actor, and whether the workspace
/// holds it as theirs (decision 0004).
private struct SigningKeySection: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var key: EnclaveActSigner?

    var body: some View {
        Section {
            if !SigningKeys.isAvailable {
                Text("This Mac has no Secure Enclave. Sign with lsh --sign-key and a key file instead.")
                    .foregroundStyle(.secondary)
            } else if let key {
                LabeledContent("This Mac’s key") {
                    Text(key.shortDigest).font(.system(.body, design: .monospaced)).textSelection(.enabled)
                }
                LabeledContent("In \(store.tenant)", value: registered(key) ? "Registered" : "Not registered")
                if !registered(key) {
                    Button("Register in \(store.tenant)") { register(key) }
                        .disabled(store.isBusy)
                }
            } else {
                Button("Create signing key") { create() }
            }
        } header: {
            Text("Signing key")
        } footer: {
            Text("Once your key is registered, every change in your name is signed with it, and each asks for Touch ID or your login password. Only an approver named in the sourcing policy registers a key, and the key never leaves this Mac.")
                .font(.caption).foregroundStyle(.secondary)
        }
        .onAppear { key = SigningKeys.enclaveKey(actor: store.actor) }
    }

    private func registered(_ key: EnclaveActSigner) -> Bool {
        store.state.personKeys[store.actor] == key.publicKeyHex
    }

    private func create() {
        do {
            key = try SigningKeys.create(actor: store.actor)
        } catch {
            store.banner = Banner(error: error)
        }
    }

    private func register(_ key: EnclaveActSigner) {
        Task {
            _ = await store.perform("signing-key", "Registering your signing key…",
                                    success: "Your signing key is registered.") { client in
                try client.registerPersonKey(key)
            }
        }
    }
}

private struct AppearanceSettings: View {
    @AppStorage(SettingsKey.theme) private var themeRaw = InterfaceTheme.studio.rawValue
    @AppStorage(SettingsKey.appearance) private var appearanceRaw = Appearance.system.rawValue

    private var theme: InterfaceTheme { InterfaceTheme(rawValue: themeRaw) ?? .studio }

    var body: some View {
        Form {
            Section {
                ForEach(Array(InterfaceTheme.allCases.enumerated()), id: \.element) { index, option in
                    Button { themeRaw = option.rawValue } label: {
                        HStack(spacing: 12) {
                            ThemeSwatch(theme: option)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Text(option.title).fontWeight(.medium)
                                    if option.isPrimary {
                                        Text("Default").font(.caption2.weight(.semibold))
                                            .padding(.horizontal, 6).padding(.vertical, 1)
                                            .background(Capsule().fill(Color.secondary.opacity(0.18)))
                                    }
                                }
                                Text(option.summary).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text("⌥⌘\(index + 1)").font(.caption.monospaced()).foregroundStyle(.secondary)
                            Image(systemName: theme == option ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(theme == option ? Color.accentColor : .secondary)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("\(option.title) interface\(theme == option ? ", selected" : "")")
                }
            } header: {
                Text("Interface")
            } footer: {
                Text("Studio is the primary interface and is kept current first. The others share its screens with a different look.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section("Studio appearance") {
                Picker("Appearance", selection: $appearanceRaw) {
                    ForEach(Appearance.allCases) { Text($0.title).tag($0.rawValue) }
                }
                .pickerStyle(.segmented)
                .disabled(theme != .studio)
            }
        }
        .formStyle(.grouped)
    }
}

/// A small preview of a theme's ground, ink and accent.
private struct ThemeSwatch: View {
    let theme: InterfaceTheme

    var body: some View {
        let spec = ThemeSpec.make(theme, appearance: theme == .studio ? .light : .system)
        ZStack(alignment: .bottomTrailing) {
            RoundedRectangle(cornerRadius: 6).fill(spec.canvas)
            VStack(alignment: .leading, spacing: 3) {
                RoundedRectangle(cornerRadius: 1).fill(spec.ink).frame(width: 22, height: 3)
                RoundedRectangle(cornerRadius: 1).fill(spec.secondary).frame(width: 14, height: 3)
            }
            .padding(6)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            Circle().fill(spec.accent).frame(width: 9, height: 9).padding(5)
        }
        .frame(width: 44, height: 32)
        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Color.primary.opacity(0.15)))
        .accessibilityHidden(true)
    }
}

private struct AdvancedSettings: View {
    @EnvironmentObject private var store: WorkspaceStore
    @AppStorage(SettingsKey.dataRoot) private var dataRoot = ""

    var body: some View {
        Form {
            Section {
                LabeledContent("Folder") {
                    Text(store.dataRoot.path).font(.system(.caption, design: .monospaced)).textSelection(.enabled).lineLimit(2)
                }
                HStack {
                    Button("Choose…") { choose() }
                    Button("Reveal in Finder") { store.revealDataFolder() }
                    if !dataRoot.isEmpty {
                        Button("Use default") {
                            dataRoot = ""
                            Task { await store.reloadForSettings() }
                        }
                    }
                }
            } header: {
                Text("Data")
            } footer: {
                Text("Files are stored once under the SHA-256 of their bytes. Nothing in the folder is edited in place.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            Section("Harness") {
                LabeledContent("Bundled CLI", value: store.harnessVersion.isEmpty ? "Unknown" : store.harnessVersion)
                LabeledContent("App version", value: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "—")
                Button("Verify ledger now") { Task { await store.verify() } }
            }
        }
        .formStyle(.grouped)
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "Use Folder"
        if panel.runModal() == .OK, let url = panel.url {
            dataRoot = url.path
            Task { await store.reloadForSettings() }
        }
    }
}
