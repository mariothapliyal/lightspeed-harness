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
                    KeyValueRow(key: "Signed", value: event.signedBy.map { "With key \(Format.short($0))" }
                                ?? event.signedWith.map { "With entry \($0)" } ?? "Not signed")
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
        // Another tenant or shop is another workspace: the designs open for this one are closed.
        if draftTenant != tenant || draftShop != shop {
            guard store.mayLeave(.workspace) else { return }
        }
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
    @State private var loaded: EnclaveActSigner?
    @State private var asking: Question?
    @State private var admitting = false
    /// What went wrong, shown here: the main window's banner may be behind this one.
    @State private var failure: String?

    private enum Question: Equatable {
        case recovery
        case revoke(person: String, digest: String)
    }

    /// The key made for the actor shown now, never one loaded for the name before it was changed.
    private var key: EnclaveActSigner? { loaded?.actor == store.actor ? loaded : nil }

    private var registered: [String] { store.state.personKeys[store.actor] ?? [] }

    private var state: SigningKeyState { .of(local: key, registered: registered, known: store.state.knownKeys) }

    var body: some View {
        Section {
            if !SigningKeys.isAvailable {
                Text("This Mac has no Secure Enclave. Sign with lsh --sign-key and a key file instead.")
                    .foregroundStyle(.secondary)
            } else {
                if let key { row("This Mac’s key", key.keyDigest) }
                here
            }
            if let failure {
                Text(failure).foregroundStyle(Palette.critical).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
            if state == .registered {
                ForEach(people, id: \.digest) { held in
                    LabeledContent("\(held.person)’s key") {
                        HStack {
                            Text(held.digest.prefix(12)).font(.system(.body, design: .monospaced))
                            Button("Revoke…") { asking = .revoke(person: held.person, digest: held.digest) }.disabled(store.isBusy)
                        }
                    }
                }
                Button("Add a key…") { admitting = true }.disabled(store.isBusy)
            }
        } header: {
            // These hang on one view: on the section, SwiftUI may give them to each of its rows.
            Text("Signing key")
                .task(id: store.actor) {
                    loaded = SigningKeys.enclaveKey(actor: store.actor)
                    failure = nil
                }
                .confirmationDialog(title, isPresented: Binding(get: { asking != nil }, set: { if !$0 { asking = nil } }), presenting: asking) { question in
                    switch question {
                    case .recovery:
                        Button("Register with a recovery key…") { registerWithRecovery() }
                        Button("Register without one", role: .destructive) { register(recovery: nil) }
                    case .revoke(let person, let digest):
                        Button("Revoke", role: .destructive) { revoke(person, digest: digest) }
                    }
                } message: { question in
                    switch question {
                    case .recovery:
                        Text("This Mac’s key cannot be copied. If the Mac is lost, a recovery key kept somewhere else is the only way you can approve, accept or release anything here again. The app makes one and saves it as a file: move it off this Mac.")
                    case .revoke(let person, _):
                        Text("Nothing more can be signed with this key, and it cannot be registered again. Do this when it is lost. If it is \(person)’s only key, nothing can be written in their name until someone who signs adds a new one.")
                    }
                }
                .sheet(isPresented: $admitting) { AdmitKeySheet(actor: store.actor) }
        } footer: {
            Text("Once anyone registers a key here, nothing is written in an approver’s name without their signature. Each act asks for Touch ID or your login password and says what it does. Files you choose and measurements of a new revision are recorded as the app, unsigned. The key never leaves this Mac.")
                .font(.caption).foregroundStyle(.secondary)
        }
    }

    /// What this Mac's key can do in the workspace, and the one next step.
    @ViewBuilder private var here: some View {
        switch state {
        case .noKey:
            Button("Create signing key") { create() }
        case .unregistered:
            LabeledContent("In \(store.tenant)", value: "Not registered")
            Button("Register in \(store.tenant)…") { asking = .recovery }.disabled(store.isBusy)
        case .registered:
            LabeledContent("In \(store.tenant)", value: "Registered")
        case .waiting:
            LabeledContent("In \(store.tenant)", value: "Not registered")
            if let key {
                Button("Copy public key") { copyToPasteboard(key.publicKeyHex) }
                Text(registered.isEmpty
                     ? "People sign here, so an approver who has a key adds yours: send them your public key, for Settings → General → Add a key."
                     : "Your registered key is not on this Mac, so nothing can be written in your name from here. Add this Mac’s public key from the Mac that has it, or with your recovery key: lsh --sign-key FILE person register-key --public-key KEY.")
                    .foregroundStyle(Palette.warning).fixedSize(horizontal: false, vertical: true)
            }
        case .revoked:
            LabeledContent("In \(store.tenant)", value: "Revoked")
            Button("Make a new key") { replace() }
        }
    }

    private var title: String { asking == .recovery ? "Keep a recovery key too?" : "Revoke this key?" }

    /// Everyone's registered keys, the actor's own first.
    private var people: [(person: String, digest: String)] {
        store.state.personKeys.sorted { ($0.key == store.actor ? 0 : 1, $0.key) < ($1.key == store.actor ? 0 : 1, $1.key) }
            .flatMap { person, keys in keys.compactMap(SigningKeyState.digest(of:)).map { (person: person, digest: $0) } }
    }

    private func row(_ label: String, _ digest: String) -> some View {
        LabeledContent(label) {
            Text(digest.prefix(12)).font(.system(.body, design: .monospaced)).textSelection(.enabled)
        }
    }

    private func create() {
        do {
            loaded = try SigningKeys.create(actor: store.actor)
            failure = nil
        } catch {
            failure = error.localizedDescription
        }
    }

    private func replace() {
        do {
            try SigningKeys.removeRevoked(actor: store.actor)
            loaded = nil
        } catch {
            failure = error.localizedDescription
            return
        }
        create()
    }

    private func registerWithRecovery() {
        let panel = NSSavePanel()
        panel.title = "Save the recovery key"
        panel.message = "Move this file off this Mac afterwards, such as to a USB drive in a safe. Anyone who has it can sign as \(store.actor)."
        panel.nameFieldStringValue = "\(store.actor) \(store.tenant) recovery key.pem"
        guard panel.runModal() == .OK, let file = panel.url else { return }
        // The panel has asked about a file already there; lsh never writes over one.
        try? FileManager.default.removeItem(at: file)
        register(recovery: file)
    }

    private func register(recovery: URL?) {
        guard let key else { return }
        run("Registering your signing key…", success: "Your signing key is registered.") { client in
            if let recovery { try client.newKeyFile(at: recovery) }
            return try client.registerPersonKey(key, recovery: recovery)
        }
    }

    private func revoke(_ person: String, digest: String) {
        run("Revoking \(person)’s key…", success: "\(person)’s key is revoked.") { client in
            try client.revokePersonKey(person, digest: digest)
        }
    }

    private func run(_ message: String, success: String, _ work: @escaping @Sendable (HarnessClient) throws -> Reply) {
        failure = nil
        Task {
            let done: Reply? = await store.perform("signing-key", message, success: success, work)
            if done == nil, let shown = store.failureBanner {
                failure = ([shown.title, shown.detail].compactMap { $0 } + shown.findings).joined(separator: "\n")
            }
        }
    }
}

/// Adds another approver's key, or the actor's key on another Mac, signed by the actor.
private struct AdmitKeySheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var person: String
    @State private var publicKey = ""

    init(actor: String) { _person = State(initialValue: actor) }

    private var approvers: [String] { store.state.products.policy?["approvers"]?.strings.sorted() ?? [] }
    private var text: String { publicKey.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Add a key").font(Typeface.title)
            Text("Ask the person for the public key their Settings shows, over something you trust. Whoever holds the key signs as them.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            Picker("Whose key", selection: $person) { ForEach(approvers, id: \.self) { Text($0).tag($0) } }
            LabeledField(label: "Public key") {
                TextField("04…", text: $publicKey).fieldStyle().font(Typeface.mono(12))
            }
            if let digest = SigningKeyState.digest(of: text), !text.isEmpty {
                Text("Key \(digest.prefix(12)). Check these characters with the person.").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            SheetActions(title: "Add key", systemImage: "key", enabled: approvers.contains(person) && Hex.decode(text)?.isEmpty == false) {
                let (key, name) = (text, person)
                let done: Reply? = await store.perform("signing-key", "Adding \(name)’s key…", success: "\(name)’s key is registered.") { client in
                    try client.admitPersonKey(key, for: name)
                }
                return done != nil
            }
        }
        .padding(22)
        .frame(width: 460)
    }
}

private struct AppearanceSettings: View {
    @EnvironmentObject private var store: WorkspaceStore
    @AppStorage(SettingsKey.theme) private var themeRaw = InterfaceTheme.studio.rawValue
    @AppStorage(SettingsKey.appearance) private var appearanceRaw = Appearance.system.rawValue

    private var theme: InterfaceTheme { InterfaceTheme(rawValue: themeRaw) ?? .studio }

    var body: some View {
        Form {
            Section {
                ForEach(Array(InterfaceTheme.allCases.enumerated()), id: \.element) { index, option in
                    Button { store.setTheme(option) } label: {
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
                            guard store.mayLeave(.workspace) else { return }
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
        if panel.runModal() == .OK, let url = panel.url, url.path != store.dataRoot.path, store.mayLeave(.workspace) {
            dataRoot = url.path
            Task { await store.reloadForSettings() }
        }
    }
}
