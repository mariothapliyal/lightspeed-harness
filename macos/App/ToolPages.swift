import SwiftUI

// Tools: the shop's cutting tools. These screens show what the hub holds and works out
// (`lsh tooling overview` and `lsh tooling show`, run as the shop tenant): status,
// usability and every reason come from the hub. They decide nothing themselves.

extension Tone {
    static func forToolStatus(_ status: String) -> Tone {
        switch status {
        case "in_service": .positive
        case "worn": .warning
        case "broken": .critical
        default: .neutral
        }
    }

    static func forTruth(_ truth: String) -> Tone {
        switch truth {
        case "measured": .positive
        case "simulated": .accent
        default: .neutral
        }
    }
}

enum ToolText {
    static func status(_ status: String) -> String { readable(status).uppercased() }

    static func cutter(kind: String, diameter: Double?) -> String {
        "\(readable(kind)) ⌀\(Format.mm(diameter))"
    }

    static func date(_ ms: JSON?) -> String {
        guard let ms = ms?.double else { return "—" }
        return JobText.localTime(Date(timeIntervalSince1970: ms / 1000))
    }

    static func number(_ value: JSON?, unit: String = "") -> String {
        guard let value = value?.double else { return "—" }
        return unit.isEmpty ? Format.mm(value) : "\(Format.mm(value)) \(unit)"
    }

    /// Minutes and a count of use, as the hub gave them.
    static func amounts(minutes: Double?, count: Int?) -> String {
        var parts: [String] = []
        if let minutes { parts.append("\(Format.mm(minutes)) min") }
        if let count { parts.append("\(count) use\(count == 1 ? "" : "s")") }
        return parts.isEmpty ? "—" : parts.joined(separator: " · ")
    }
}

struct UsablePill: View {
    let usable: Bool
    var dismantled = false

    var body: some View {
        if dismantled {
            StatusPill(text: "DISMANTLED", tone: .neutral)
        } else {
            StatusPill(text: usable ? "USABLE" : "NOT USABLE", tone: usable ? .positive : .warning)
        }
    }
}

// MARK: - Tools page

enum ToolsTab: String, Hashable { case tools, machines, library, check }

/// One sheet of the Tools screens, with what it acts on.
enum ToolSheet: Identifiable {
    case assemble
    case measure(String)
    case load(assembly: String?, machine: String?, station: Int?)
    case status(serial: String, current: String, allowed: [String])
    case use(String)
    case life(String)
    case dismantle(String)
    case defineCutter
    case defineHolder
    case capacity(ToolMachine)
    /// Cutting data for one cutter definition; nil to choose the cutter in the sheet.
    case cuttingData(String?)
    /// A machine setup of this machine, filled from a declared setup when one is named.
    case setup(machine: String, from: String?)
    /// Material force data, declared in the shop.
    case forces

    var id: String {
        switch self {
        case .assemble: "assemble"
        case .measure(let id): "measure:\(id)"
        case .load(let assembly, let machine, let station): "load:\(assembly ?? ""):\(machine ?? ""):\(station ?? 0)"
        case .status(let serial, _, _): "status:\(serial)"
        case .use(let serial): "use:\(serial)"
        case .life(let serial): "life:\(serial)"
        case .dismantle(let id): "dismantle:\(id)"
        case .defineCutter: "define-cutter"
        case .defineHolder: "define-holder"
        case .capacity(let machine): "capacity:\(machine.id)"
        case .cuttingData(let cutter): "cutting-data:\(cutter ?? "")"
        case .setup(let machine, let from): "setup:\(machine):\(from ?? "")"
        case .forces: "forces"
        }
    }
}

struct ToolsPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var tab = ToolsTab.tools
    @State private var sheet: ToolSheet?

    var body: some View {
        let overview = store.toolsOverview
        let canAssemble = !(overview?.cutters.isEmpty ?? true) && !(overview?.holders.isEmpty ?? true)
        PageScaffold(title: "Tools", subtitle: "Recorded in the shop tenant, \(store.shopTenant): each physical cutter in its holder, where it is loaded, and whether the hub counts it usable.") {
            CommandButton("New assembly…", systemImage: "plus", key: "tools", enabled: canAssemble) { sheet = .assemble }
                .buttonStyle(GhostButtonStyle())
                .help(canAssemble ? "Put a physical cutter in a holder at a stick-out"
                      : "Needs at least one cutter and one holder definition; define them on the Library tab")
        } content: {
            HubAnswer(answer: store.toolsAnswer) { metadata in
                let overview = ToolsOverview(metadata: metadata)
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    summary(overview)
                    Segmented(options: [(ToolsTab.tools, "TOOLS"), (.machines, "MACHINES"), (.library, "LIBRARY"), (.check, "JOB CHECK")],
                              selection: $tab)
                    switch tab {
                    case .tools: ToolListTab(overview: overview, sheet: $sheet, tab: $tab)
                    case .machines: MachinesTab(overview: overview, sheet: $sheet)
                    case .library: LibraryTab(overview: overview, sheet: $sheet)
                    case .check: JobCheckTab(overview: overview)
                    }
                }
            }
        }
        .sheet(item: $sheet) { sheet in ToolSheetView(sheet: sheet).environmentObject(store) }
        .onAppear {
            // Opened by the launch option: its tab and sheet, once.
            if let launched = store.takeLaunchTab(for: .tools).flatMap(ToolsTab.init(rawValue:)) { tab = launched }
            switch store.takeLaunchSheet(for: .tools) {
            case .declareSetup(let machine): sheet = .setup(machine: machine, from: nil)
            case .declareMaterialForces: sheet = .forces
            default: break
            }
        }
    }

    private func summary(_ overview: ToolsOverview) -> some View {
        let live = overview.tools.filter { !$0.dismantled }
        let loaded = live.filter { $0.station != nil }
        let usable = loaded.filter(\.usable).count
        let blocked = loaded.count - usable
        let withCapacity = overview.machines.filter(\.hasCapacity).count
        let stale = overview.machines.filter(\.stale).count
        let setups = store.machineSetups.map { " · \($0.count) setup\($0.count == 1 ? "" : "s")" } ?? ""
        return HStack(spacing: Metric.gutter) {
            StatTile(label: "Tool assemblies", value: "\(live.count)",
                     caption: "\(loaded.count) loaded · \(overview.tools.count - live.count) dismantled", icon: "wrench.and.screwdriver")
            StatTile(label: "Usable", value: "\(usable)", unit: "of \(loaded.count) loaded",
                     caption: loaded.isEmpty ? "No tool is loaded" : "As the hub counts it",
                     tone: loaded.isEmpty ? .neutral : (blocked == 0 ? .positive : .neutral), icon: "checkmark.circle")
            StatTile(label: "Loaded, not usable", value: "\(blocked)", caption: blocked == 0 ? "None" : "Each with the hub's reason",
                     tone: blocked == 0 ? .neutral : .warning, icon: "exclamationmark.triangle")
            StatTile(label: "Machines", value: "\(overview.machines.count)",
                     caption: (stale > 0 ? "\(withCapacity) with tool capacity · \(stale) stale" : "\(withCapacity) with tool capacity") + setups,
                     tone: stale > 0 ? .warning : .neutral, icon: "gearshape.2")
        }
    }
}

// MARK: - Tool list

private struct ToolListTab: View {
    let overview: ToolsOverview
    @Binding var sheet: ToolSheet?
    @Binding var tab: ToolsTab
    @EnvironmentObject private var store: WorkspaceStore
    @State private var machine = "*"
    @State private var usability = "all"
    @State private var status = "any"
    @State private var showDismantled = false

    private static let notLoaded = "-"

    private var filtered: [ToolRow] {
        overview.tools.filter { tool in
            (showDismantled || !tool.dismantled)
                && (machine == "*" || (machine == Self.notLoaded ? tool.machine == nil : tool.machine == machine))
                && (usability == "all" || (usability == "usable") == tool.usable)
                && (status == "any" || tool.status == status)
        }
    }

    /// Tools by machine, in the hub's machine order, then those in no machine, then the dismantled.
    private var groups: [(title: String, subtitle: String?, tools: [ToolRow])] {
        let tools = filtered
        var out: [(String, String?, [ToolRow])] = []
        for machine in overview.machines {
            let here = tools.filter { $0.machine == machine.id && !$0.dismantled }.sorted { ($0.station ?? 0) < ($1.station ?? 0) }
            if !here.isEmpty {
                let capacity = machine.stationCount.map { "\(machine.loaded) of \($0) stations loaded" }
                out.append((machine.id, machine.stale ? "Tool capacity stale · \(capacity ?? "")" : capacity, here))
            }
        }
        let loose = tools.filter { $0.machine == nil && !$0.dismantled }
        if !loose.isEmpty { out.append(("Not loaded", "In no machine, so not usable anywhere", loose)) }
        let gone = tools.filter(\.dismantled)
        if !gone.isEmpty { out.append(("Dismantled", "Cutter out of the holder; takes no more changes", gone)) }
        return out
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            if overview.tools.isEmpty {
                Panel("No tools yet") {
                    EmptyState(icon: "wrench.and.screwdriver", title: "Record the first tool",
                               message: "Define a cutter and a holder on the Library tab. Then put a cutter in a holder here with New assembly, measure it and load it.") {
                        HStack(spacing: 10) {
                            if overview.cutters.isEmpty || overview.holders.isEmpty {
                                Button("Open Library") { tab = .library }.buttonStyle(PrimaryButtonStyle())
                            } else {
                                Button("New assembly…") { sheet = .assemble }.buttonStyle(PrimaryButtonStyle())
                            }
                        }
                    }
                }
            } else {
                filters
                if groups.isEmpty {
                    Text("No tool matches these filters.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                        .frame(maxWidth: .infinity, minHeight: 80)
                        .card()
                }
                ForEach(groups, id: \.title) { group in
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 8) {
                            Text(group.title).font(Typeface.headline).foregroundStyle(Palette.text)
                            if let subtitle = group.subtitle { MonoLabel(subtitle) }
                            Spacer()
                            MonoLabel("\(group.tools.count) tool\(group.tools.count == 1 ? "" : "s")")
                        }
                        table(group.tools)
                    }
                }
            }
        }
    }

    private var filters: some View {
        HStack(spacing: 10) {
            Picker("", selection: $machine) {
                Text("All machines").tag("*")
                ForEach(overview.machines) { Text($0.id).tag($0.id) }
                Text("Not loaded").tag(Self.notLoaded)
            }
            .labelsHidden().fixedSize()
            .accessibilityLabel("Machine")
            Segmented(options: [("all", "ALL"), ("usable", "USABLE"), ("blocked", "NOT USABLE")], selection: $usability)
            Picker("", selection: $status) {
                Text("Any status").tag("any")
                ForEach(["in_service", "worn", "broken", "retired"], id: \.self) { Text(readable($0).capitalized).tag($0) }
            }
            .labelsHidden().fixedSize()
            .accessibilityLabel("Cutter status")
            Toggle("Show dismantled", isOn: $showDismantled).toggleStyle(.checkbox).font(Typeface.caption)
            Spacer()
        }
    }

    /// The narrow table puts the cutter and holder under the tool, so the page fits the smallest
    /// window (1080 points wide) without cutting off either edge.
    private func columns(narrow: Bool) -> [Column] {
        [Column(title: "Station", width: 58), Column(title: narrow ? "Tool · cutter · holder" : "Tool")]
            + (narrow ? [] : [Column(title: "Cutter", width: 130), Column(title: "Holder", width: 130)])
            + [Column(title: "Stick-out", width: 74, alignment: .trailing),
               Column(title: "Gauge · meas / decl", width: 140, alignment: .trailing),
               Column(title: "Status", width: 104, alignment: .trailing), Column(title: "Usable", width: 112, alignment: .trailing)]
    }

    private func table(_ tools: [ToolRow]) -> some View {
        // The wide table when the tool column keeps room for its name; else the narrow one.
        ViewThatFits(in: .horizontal) {
            table(tools, narrow: false)
            table(tools, narrow: true)
        }
    }

    private func table(_ tools: [ToolRow], narrow: Bool) -> some View {
        VStack(spacing: 0) {
            TableHeader(columns: columns(narrow: narrow))
            Divided()
            ForEach(tools) { tool in
                row(tool, narrow: narrow)
                if tool.id != tools.last?.id { Divided() }
            }
        }
        .card(padding: 0)
    }

    private func row(_ tool: ToolRow, narrow: Bool) -> some View {
        Button { store.route = .tool(tool.id) } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 12) {
                    Text(tool.station.map { "T\($0)" } ?? "—").font(Typeface.mono(12, .semibold)).frame(width: 58, alignment: .leading)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(tool.id).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                        MonoLabel("\(tool.cutter) · serial \(tool.serial)").lineLimit(1)
                        if narrow {
                            MonoLabel("\(ToolText.cutter(kind: tool.kind, diameter: tool.diameter)) · \(tool.holder) \(tool.interface)").lineLimit(1)
                        }
                    }
                    .frame(minWidth: 160, maxWidth: .infinity, alignment: .leading)
                    if !narrow {
                        Text(ToolText.cutter(kind: tool.kind, diameter: tool.diameter)).lineLimit(1).frame(width: 130, alignment: .leading)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(tool.holder).lineLimit(1)
                            MonoLabel(tool.interface)
                        }
                        .frame(width: 130, alignment: .leading)
                    }
                    Text(Format.mm(tool.stickOut)).frame(width: 74, alignment: .trailing)
                    HStack(spacing: 4) {
                        Text(tool.measuredGauge.map(Format.mm) ?? "not measured")
                            .foregroundStyle(tool.withinTolerance == false ? Palette.warning : (tool.measuredGauge == nil ? Palette.tertiary : Palette.text))
                        Text("/ \(Format.mm(tool.declaredGauge))").foregroundStyle(Palette.secondary)
                    }
                    .lineLimit(1)
                    .frame(width: 140, alignment: .trailing)
                    HStack { Spacer(); StatusPill(text: ToolText.status(tool.status), tone: .forToolStatus(tool.status)) }.frame(width: 104)
                    HStack { Spacer(); UsablePill(usable: tool.usable, dismantled: tool.dismantled) }.frame(width: 112)
                }
                if !tool.usable && !tool.reasons.isEmpty && !tool.dismantled {
                    Text(tool.reasons.joined(separator: "; "))
                        .font(Typeface.caption).foregroundStyle(Palette.warning).lineLimit(2)
                        .padding(.leading, 70)
                }
            }
            .font(Typeface.mono(11.5))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .rowHover(radius: 0)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open tool \(tool.id)")
    }
}

// MARK: - Machines

private struct MachinesTab: View {
    let overview: ToolsOverview
    @Binding var sheet: ToolSheet?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            if overview.machines.isEmpty {
                Panel("No machine declared") {
                    EmptyState(icon: "gearshape.2", title: "Declare a machine first",
                               message: "Declare a machine profile on the Shop page. Its tool capacity is then declared here, beside it.") {
                        Button("Open Shop") { store.route = .shop }.buttonStyle(PrimaryButtonStyle())
                    }
                }
            }
            // The shop's setups are read once for every machine's card.
            let setups = store.machineSetups
            ForEach(overview.machines) { machine in panel(machine, setups: setups?.filter { $0.machine == machine.id }) }
        }
    }

    private func panel(_ machine: ToolMachine, setups: [MachineSetupRow]?) -> some View {
        Panel(machine.id, subtitle: capacityLine(machine)) {
            HStack(spacing: 10) {
                if !machine.hasCapacity {
                    StatusPill(text: "NO TOOL CAPACITY", tone: .neutral)
                } else if machine.stale {
                    StatusPill(text: "CAPACITY STALE", tone: .critical)
                } else {
                    StatusPill(text: "CAPACITY CURRENT", tone: .positive)
                }
                CommandButton(machine.hasCapacity ? "Declare again…" : "Declare tool capacity…", systemImage: "square.grid.3x3", key: "tools") {
                    sheet = .capacity(machine)
                }
                .buttonStyle(GhostButtonStyle(compact: true))
                .fixedSize()
                .help(machine.stale ? "Declare the capacity again against the profile in force" : "Declare what the machine can hold")
                CommandButton("Declare setup…", systemImage: "gearshape.2", key: "job-record") {
                    sheet = .setup(machine: machine.id, from: nil)
                }
                .buttonStyle(GhostButtonStyle(compact: true))
                .fixedSize()
                .help("Declare what a job says about this machine: its axes, spindle, controller and spindle nose")
            }
        } content: {
            VStack(alignment: .leading, spacing: Metric.gutter) {
                // Side by side when the stations table has room; otherwise the table goes below.
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .top, spacing: Metric.gutter) {
                        details(machine).frame(width: 300)
                        stations(machine).frame(minWidth: 520, maxWidth: .infinity)
                    }
                    VStack(alignment: .leading, spacing: Metric.gutter) {
                        details(machine).frame(maxWidth: 520)
                        stations(machine).frame(maxWidth: .infinity)
                    }
                }
                MachineSetupsBlock(setups: setups, sheet: $sheet)
            }
        }
    }

    private func details(_ machine: ToolMachine) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            KeyValueRow(key: "Tool change", value: machine.changer.map { readable($0).capitalized } ?? "—")
            KeyValueRow(key: "Stations", value: machine.stationCount.map { "\($0)" } ?? "—")
            KeyValueRow(key: "Longest gauge length", value: limit(machine, machine.maxGauge, "mm"))
            KeyValueRow(key: "Largest tool diameter", value: limit(machine, machine.maxDiameter, "mm"))
            KeyValueRow(key: "Heaviest tool", value: limit(machine, machine.maxMass, "g"))
            KeyValueRow(key: "Spindle interface", value: machine.hasCapacity ? (machine.interface ?? "Not declared") : "—")
            if machine.hasCapacity {
                Divided()
                KeyValueRow(key: "Declared by", value: machine.declaredBy ?? "—")
                KeyValueRow(key: "Declared", value: machine.declaredAt?.formatted(date: .abbreviated, time: .shortened) ?? "—")
                KeyValueRow(key: "Declarations", value: "\(machine.declarations)")
            }
            if !machine.findings.isEmpty {
                Divided()
                ForEach(machine.findings, id: \.self) { finding in
                    AlertRow(text: finding, tone: machine.stale && finding == machine.findings.first ? .critical : .neutral)
                }
            }
        }
    }

    private func capacityLine(_ machine: ToolMachine) -> String {
        guard machine.hasCapacity, let count = machine.stationCount else { return "No tool capacity declared" }
        return "\(machine.loaded) of \(count) stations loaded"
    }

    private func limit(_ machine: ToolMachine, _ value: Double?, _ unit: String) -> String {
        guard machine.hasCapacity else { return "—" }
        return value.map { "\(Format.mm($0)) \(unit)" } ?? "Not declared"
    }

    @ViewBuilder private func stations(_ machine: ToolMachine) -> some View {
        if machine.stations.isEmpty {
            Text("No stations: declare its tool capacity with Declare tool capacity, above.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, minHeight: 80).card(fill: Palette.well)
        } else {
            VStack(spacing: 0) {
                TableHeader(columns: [Column(title: "Station", width: 58), Column(title: "Tool"),
                                      Column(title: "Status", width: 104, alignment: .trailing),
                                      Column(title: "Usable", width: 112, alignment: .trailing), Column(title: "", width: 100, alignment: .trailing)])
                Divided()
                ForEach(machine.stations) { station in
                    stationRow(machine, station)
                    if station.id != machine.stations.last?.id { Divided() }
                }
            }
            .wellCard()
        }
    }

    private func stationRow(_ machine: ToolMachine, _ station: ToolMachine.Station) -> some View {
        let tool = station.assembly.flatMap(overview.tool)
        return HStack(spacing: 12) {
            Text("T\(station.number)").font(Typeface.mono(12, .semibold)).frame(width: 58, alignment: .leading)
            if let id = station.assembly {
                Button { store.route = .tool(id) } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(id).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                        MonoLabel(tool.map { "\(ToolText.cutter(kind: $0.kind, diameter: $0.diameter)) · \($0.serial)" } ?? "")
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .pointerCursor()
                HStack { Spacer(); if let tool { StatusPill(text: ToolText.status(tool.status), tone: .forToolStatus(tool.status)) } }.frame(width: 104)
                HStack { Spacer(); if let tool { UsablePill(usable: tool.usable) } }.frame(width: 112)
                HStack {
                    Spacer()
                    CommandButton("Unload", systemImage: "arrow.up.bin", key: "tools") { Task { await store.unloadTool(id) } }
                        .buttonStyle(GhostButtonStyle(compact: true))
                        .fixedSize()
                }
                .frame(width: 100)
            } else {
                Text("Empty").font(Typeface.caption).foregroundStyle(Palette.tertiary).lineLimit(1).fixedSize()
                    .frame(maxWidth: .infinity, alignment: .leading)
                HStack {
                    Spacer()
                    CommandButton("Load…", systemImage: "arrow.down.to.line", key: "tools", enabled: !machine.stale) {
                        sheet = .load(assembly: nil, machine: machine.id, station: station.number)
                    }
                    .buttonStyle(GhostButtonStyle(compact: true))
                    .fixedSize()
                    .help(machine.stale ? "The hub refuses to load into a machine whose profile was declared again after its tool capacity; declare the capacity again first" : "Load a tool into station \(station.number)")
                }
                .frame(maxWidth: 104 + 112 + 100 + 24)
            }
        }
        .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
        .padding(.horizontal, 12).padding(.vertical, 8)
    }
}

// MARK: - Machine setups

/// Who declared a shop record and when, as the lists of declared records show it.
private func declaredByLabel(by: String, at: Date?) -> String {
    "Declared by \(by)\(at.map { " · \($0.formatted(date: .abbreviated, time: .shortened))" } ?? "")"
}

/// The declared setups of one machine, from the shop records the hub gives: each with the hub's
/// title, who declared it and when, "Not current" when the machine was declared again since, and
/// its facts under a disclosure.
private struct MachineSetupsBlock: View {
    /// The machine's setups, once the shop has answered.
    let setups: [MachineSetupRow]?
    @Binding var sheet: ToolSheet?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text("Machine setups").font(Typeface.headline).foregroundStyle(Palette.text)
                if let setups { MonoLabel("\(setups.count)") }
                Spacer()
            }
            if let setups {
                if setups.isEmpty {
                    Text(store.noSetupText ?? "").font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .padding(.horizontal, 12)
                        .card(fill: Palette.well)
                } else {
                    VStack(spacing: 0) {
                        ForEach(setups) { setup in
                            row(setup)
                            if setup.id != setups.last?.id { Divided() }
                        }
                    }
                    .wellCard()
                }
            } else {
                Spinner(size: 11)
            }
        }
    }

    private func row(_ setup: MachineSetupRow) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(setup.facts, id: \.label) { fact in
                    KeyValueRow(key: fact.label, value: fact.value, mono: false)
                }
                KeyValueRow(key: "Template", value: setup.template, mono: false)
                if let note = setup.note { KeyValueRow(key: "Note", value: note, mono: false) }
                Text(setup.currentText).font(Typeface.caption).foregroundStyle(setup.current ? Palette.secondary : Palette.warning)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.top, 6)
        } label: {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(setup.title).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(2)
                    MonoLabel(declaredByLabel(by: setup.by, at: setup.at))
                }
                Spacer(minLength: 8)
                if !setup.current { StatusPill(text: "NOT CURRENT", tone: .warning) }
                CommandButton("Declare from this…", systemImage: "doc.on.doc", key: "job-record") {
                    sheet = .setup(machine: setup.machine, from: setup.id)
                }
                .buttonStyle(GhostButtonStyle(compact: true))
                .fixedSize()
                .help("A new setup filled from this one; a changed setup is declared under a new id")
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }
}

// MARK: - Material force data

/// The shop's declared material force data, from the shop records the hub gives: each with the hub's
/// title, who declared it and when, and its numbers under a disclosure. The job editor offers the
/// force data of the stock's material.
private struct MaterialForcesPanel: View {
    @Binding var sheet: ToolSheet?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        let records = store.materialForces
        Panel("Material force data", subtitle: "Cutting force coefficients of a material, with where they come from. A job takes one of the stock's material.") {
            CommandButton("Declare force data…", systemImage: "plus", key: "job-record") { sheet = .forces }
                .buttonStyle(GhostButtonStyle(compact: true))
                .fixedSize()
        } content: {
            if let records {
                if records.isEmpty {
                    Text(store.noForcesText ?? "").font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    VStack(spacing: 0) {
                        ForEach(records) { record in
                            row(record)
                            if record.id != records.last?.id { Divided() }
                        }
                    }
                    .wellCard()
                }
            } else {
                Spinner(size: 11)
            }
        }
    }

    private func row(_ record: MaterialForcesRow) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(record.facts, id: \.label) { fact in
                    KeyValueRow(key: fact.label, value: fact.value, mono: false)
                }
            }
            .padding(.top, 6)
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(record.title).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(2)
                MonoLabel(declaredByLabel(by: record.by, at: record.at))
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }
}

// MARK: - Library

private struct LibraryTab: View {
    let overview: ToolsOverview
    @Binding var sheet: ToolSheet?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            Panel("Cutter definitions", subtitle: "Kinds of cutter, by nominal size. A changed definition is a new identifier.") {
                HStack(spacing: 8) {
                    CommandButton("Record cutting data…", systemImage: "gauge.with.dots.needle.33percent", key: "tools", enabled: !overview.cutters.isEmpty) {
                        sheet = .cuttingData(nil)
                    }
                    .buttonStyle(GhostButtonStyle(compact: true))
                    .fixedSize()
                    .help(overview.cutters.isEmpty ? "Define a cutter first" : "Speeds and feeds for a cutter definition in one material")
                    CommandButton("Define cutter…", systemImage: "plus", key: "tools") { sheet = .defineCutter }
                        .buttonStyle(GhostButtonStyle(compact: true))
                        .fixedSize()
                }
            } content: {
                if overview.cutters.isEmpty {
                    empty("No cutter is defined. Define one with Define cutter.")
                } else {
                    cutterTable
                }
            }
            Panel("Holder definitions", subtitle: "Kinds of holder. A holder is not tracked as a physical item and does not wear.") {
                CommandButton("Define holder…", systemImage: "plus", key: "tools") { sheet = .defineHolder }
                    .buttonStyle(GhostButtonStyle(compact: true))
                    .fixedSize()
            } content: {
                if overview.holders.isEmpty {
                    empty("No holder is defined. Define one with Define holder.")
                } else {
                    holderTable
                }
            }
            MaterialForcesPanel(sheet: $sheet)
            Panel("Cutters out of every holder", subtitle: "Physical cutters, by serial, in no assembly now. Their use and status stay with them.") {
                if overview.looseSerials.isEmpty {
                    empty("Every recorded cutter is in a holder.")
                } else {
                    serialTable
                }
            }
        }
    }

    private func empty(_ text: String) -> some View {
        Text(text).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
    }

    private var cutterTable: some View {
        VStack(spacing: 0) {
            TableHeader(columns: [Column(title: "Cutter"), Column(title: "Kind", width: 92), Column(title: "⌀ · shank", width: 96, alignment: .trailing),
                                  Column(title: "Flutes", width: 50, alignment: .trailing), Column(title: "Cut · reach · OAL", width: 130, alignment: .trailing),
                                  Column(title: "Material", width: 110), Column(title: "Serials", width: 56, alignment: .trailing),
                                  Column(title: "Data", width: 46, alignment: .trailing)])
            Divided()
            ForEach(overview.cutters.indices, id: \.self) { index in
                let entry = overview.cutters[index]
                let spec = entry["spec"]
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(entry["cutter"]?.string ?? "").font(Typeface.ui(12.5, .semibold)).lineLimit(1)
                        MonoLabel([spec?["maker"]?.string, spec?["part_number"]?.string].compactMap { $0 }.joined(separator: " · ")).lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Text(readable(spec?["kind"]?.string ?? "")).frame(width: 92, alignment: .leading)
                    Text("\(ToolText.number(spec?["diameter_mm"])) · \(ToolText.number(spec?["shank_diameter_mm"]))").frame(width: 96, alignment: .trailing)
                    Text(spec?["flutes"]?.int.map { "\($0)" } ?? "—").frame(width: 50, alignment: .trailing)
                    Text("\(ToolText.number(spec?["cutting_length_mm"])) · \(ToolText.number(spec?["reach_mm"])) · \(ToolText.number(spec?["overall_length_mm"]))")
                        .frame(width: 130, alignment: .trailing)
                    Text([spec?["substrate"]?.string, spec?["coating"]?.string].compactMap { $0 }.joined(separator: " · ")).lineLimit(1)
                        .frame(width: 110, alignment: .leading)
                    Text("\(entry["serials"]?.array?.count ?? 0)").frame(width: 56, alignment: .trailing)
                    Text("\(entry["cutting_data"]?.int ?? 0)").frame(width: 46, alignment: .trailing)
                }
                .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                .padding(.horizontal, 14).padding(.vertical, 9)
                if index != overview.cutters.count - 1 { Divided() }
            }
        }
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
    }

    private var holderTable: some View {
        VStack(spacing: 0) {
            TableHeader(columns: [Column(title: "Holder"), Column(title: "Kind", width: 110), Column(title: "Interface", width: 100),
                                  Column(title: "Clamps", width: 100, alignment: .trailing), Column(title: "Projection", width: 84, alignment: .trailing),
                                  Column(title: "Min grip", width: 70, alignment: .trailing), Column(title: "In use", width: 56, alignment: .trailing)])
            Divided()
            ForEach(overview.holders.indices, id: \.self) { index in
                let entry = overview.holders[index]
                let spec = entry["spec"]
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(entry["holder"]?.string ?? "").font(Typeface.ui(12.5, .semibold))
                        MonoLabel([spec?["maker"]?.string, spec?["part_number"]?.string].compactMap { $0 }.joined(separator: " · "))
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Text(readable(spec?["kind"]?.string ?? "")).frame(width: 110, alignment: .leading)
                    Text(spec?["interface"]?.string ?? "").lineLimit(1).frame(width: 100, alignment: .leading)
                    Text("\(ToolText.number(spec?["clamp_min_mm"]))–\(ToolText.number(spec?["clamp_max_mm"])) mm").frame(width: 100, alignment: .trailing)
                    Text(ToolText.number(spec?["projection_mm"], unit: "mm")).frame(width: 84, alignment: .trailing)
                    Text(ToolText.number(spec?["min_grip_mm"])).frame(width: 70, alignment: .trailing)
                    Text("\(entry["in_use"]?.int ?? 0)").frame(width: 56, alignment: .trailing)
                }
                .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                .padding(.horizontal, 14).padding(.vertical, 9)
                if index != overview.holders.count - 1 { Divided() }
            }
        }
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
    }

    private var serialTable: some View {
        let serials = overview.looseSerials
        return VStack(spacing: 0) {
            TableHeader(columns: [Column(title: "Serial"), Column(title: "Cutter", width: 120), Column(title: "Used", width: 150, alignment: .trailing),
                                  Column(title: "Last assembly", width: 120, alignment: .trailing), Column(title: "Status", width: 104, alignment: .trailing)])
            Divided()
            ForEach(serials.indices, id: \.self) { index in
                let entry = serials[index]
                let status = entry["status"]?.string ?? ""
                let last = entry["assemblies"]?.strings.last
                HStack(spacing: 12) {
                    Text(entry["serial"]?.string ?? "").font(Typeface.ui(12.5, .semibold)).frame(maxWidth: .infinity, alignment: .leading)
                    Text(entry["cutter"]?.string ?? "").frame(width: 120, alignment: .leading)
                    Text(ToolText.amounts(minutes: entry["used_minutes"]?.double, count: entry["used_count"]?.int)).frame(width: 150, alignment: .trailing)
                    HStack {
                        Spacer()
                        if let last {
                            Button(last) { store.route = .tool(last) }.buttonStyle(.plain).foregroundStyle(Palette.accent).pointerCursor()
                        } else {
                            Text("—")
                        }
                    }
                    .frame(width: 120)
                    HStack { Spacer(); StatusPill(text: ToolText.status(status), tone: .forToolStatus(status)) }.frame(width: 104)
                }
                .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                .padding(.horizontal, 14).padding(.vertical, 9)
                if index != serials.count - 1 { Divided() }
            }
        }
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
    }
}

// MARK: - Job check

private struct JobCheckTab: View {
    let overview: ToolsOverview
    @EnvironmentObject private var store: WorkspaceStore
    @State private var machine = ""
    @State private var picked: Set<String> = []
    @State private var stations: [String: String] = [:]
    /// The last answer, with what was asked for it.
    @State private var answered: (request: JobCheckRequest, reply: Reply)?

    private var candidates: [ToolRow] { overview.tools.filter { !$0.dismantled } }
    /// Until one is chosen: the first machine with a tool capacity, as only those can hold a tool.
    private var chosenMachine: String {
        machine.isEmpty ? ((overview.machines.first(where: \.hasCapacity) ?? overview.machines.first)?.id ?? "") : machine
    }

    /// The tools named, in list order, or nil while an expected station does not read as a whole number.
    private var picks: [JobToolPick]? {
        var out: [JobToolPick] = []
        for tool in candidates where picked.contains(tool.id) {
            let typed = (stations[tool.id] ?? "").trimmingCharacters(in: .whitespaces)
            if typed.isEmpty {
                out.append(JobToolPick(assembly: tool.id))
            } else if let station = Format.wholeCount(typed) {
                out.append(JobToolPick(assembly: tool.id, station: station))
            } else {
                return nil
            }
        }
        return out
    }

    private var request: JobCheckRequest? { picks.map { JobCheckRequest(machine: chosenMachine, tools: $0) } }
    /// Nil once the machine, a tick or a station differs from what was asked.
    private var result: Reply? { answered.flatMap { $0.request == request ? $0.reply : nil } }

    var body: some View {
        HStack(alignment: .top, spacing: Metric.gutter) {
            Panel("Tools the job names", subtitle: "Tick each tool, and type the station the job expects when it expects one.") {
                VStack(alignment: .leading, spacing: 12) {
                    HStack(spacing: 10) {
                        MonoLabel("Machine")
                        Picker("", selection: Binding(get: { chosenMachine }, set: { machine = $0 })) {
                            ForEach(overview.machines) { Text($0.id).tag($0.id) }
                        }
                        .labelsHidden().fixedSize()
                        .disabled(overview.machines.isEmpty)
                        Spacer()
                        CommandButton("Run the check", systemImage: "checklist", key: "tools:check",
                                      enabled: !chosenMachine.isEmpty && !(picks?.isEmpty ?? true)) {
                            guard let request else { return }
                            Task {
                                guard let reply = await store.checkJob(machine: request.machine, tools: request.tools) else { return }
                                answered = (request, reply)
                            }
                        }
                        .buttonStyle(PrimaryButtonStyle())
                    }
                    if candidates.isEmpty {
                        Text("No tool assembly is recorded yet.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                    } else {
                        VStack(spacing: 0) {
                            ForEach(candidates) { tool in
                                pickRow(tool)
                                if tool.id != candidates.last?.id { Divided() }
                            }
                        }
                        .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
                    }
                    if picks == nil {
                        Text("Type an expected station as a whole number, or leave it empty.").font(Typeface.caption).foregroundStyle(Palette.warning)
                    }
                    Text("This checks the list ticked here, for a job still being planned; running a job checks the tools its own file names. The hub checks that each tool is loaded on the machine, in the station expected, its cutter in service and under its life limit, its latest measurement inside tolerance, and the machine's tool capacity current. The check writes nothing.")
                        .font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity)
            answer.frame(width: 420)
        }
    }

    private func pickRow(_ tool: ToolRow) -> some View {
        HStack(spacing: 10) {
            Toggle("", isOn: Binding(get: { picked.contains(tool.id) }, set: { on in
                if on { picked.insert(tool.id) } else { picked.remove(tool.id) }
            }))
            .toggleStyle(.checkbox).labelsHidden()
            .accessibilityLabel("Include \(tool.id)")
            VStack(alignment: .leading, spacing: 2) {
                Text(tool.id).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                MonoLabel("\(ToolText.cutter(kind: tool.kind, diameter: tool.diameter)) · \(tool.placeText)", lines: 2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 8)
            // The label over its field, so neither is cut off in the smallest window.
            VStack(alignment: .trailing, spacing: 4) {
                MonoLabel("Expects station").fixedSize()
                TextField("any", text: Binding(get: { stations[tool.id] ?? "" }, set: { stations[tool.id] = $0 }))
                    .textFieldStyle(.plain).fieldStyle().frame(width: 60)
                    .disabled(!picked.contains(tool.id))
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
    }

    @ViewBuilder private var answer: some View {
        if let result {
            let checks = result.metadata["tools"]?.array ?? []
            Panel("The hub's answer", subtitle: result.metadata["machine"]?.string) {
                StatusPill(text: result.checkPassed ? "PASSED" : "NOT READY", tone: result.checkPassed ? .positive : .warning)
            } content: {
                VStack(alignment: .leading, spacing: 12) {
                    Text(result.summary).font(Typeface.body).foregroundStyle(Palette.text).fixedSize(horizontal: false, vertical: true)
                    ForEach(checks.indices, id: \.self) { index in
                        let check = checks[index]
                        let passed = check["passed"]?.bool == true
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(check["assembly"]?.string ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                                MonoLabel(stationText(check))
                                Spacer()
                                StatusPill(text: passed ? "PASS" : "FAIL", tone: passed ? .positive : .warning)
                            }
                            ForEach(check["reasons"]?.strings ?? [], id: \.self) { AlertRow(text: $0, tone: .warning) }
                            ForEach(check["notes"]?.strings ?? [], id: \.self) { AlertRow(text: $0, tone: .neutral) }
                        }
                        if index != checks.count - 1 { Divided() }
                    }
                }
            }
        } else {
            Panel("The hub's answer") {
                Text("Choose the machine and the tools, then run the check.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                    .frame(maxWidth: .infinity, minHeight: 80)
            }
        }
    }

    private func stationText(_ check: JSON) -> String {
        let found = check["station"]?.int.map { "in T\($0)" } ?? "not in a station here"
        guard let expected = check["expected_station"]?.int else { return found }
        return "expects T\(expected) · \(found)"
    }
}
