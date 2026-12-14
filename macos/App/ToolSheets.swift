import SwiftUI

// Each sheet sends one `lsh tooling` command as the shop. It stays open with the hub's refusal
// shown verbatim, and closes when the command is recorded; the banner then carries the hub's
// summary and any finding (out of tolerance, past a life limit, not yet measured).

struct ToolSheetView: View {
    let sheet: ToolSheet
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        switch sheet {
        case .assemble: AssembleSheet()
        case .measure(let id): MeasureSheet(assembly: id)
        case .load(let assembly, let machine, let station): LoadSheet(fixedAssembly: assembly, machine: machine ?? "", station: station)
        case .status(let serial, let current, let allowed): StatusSheet(serial: serial, current: current, allowed: allowed)
        case .use(let serial): AmountSheet(serial: serial, life: false)
        case .life(let serial): AmountSheet(serial: serial, life: true)
        case .defineCutter: DefineCutterSheet(facts: store.toolsOverview?.forms)
        case .defineHolder: DefineHolderSheet(facts: store.toolsOverview?.forms)
        case .capacity(let machine): CapacitySheet(machine: machine)
        case .cuttingData(let cutter): CuttingDataSheet(fixedCutter: cutter)
        case .setup(let machine, let from): MachineSetupSheet(form: .setup(machine: machine, from: from))
        case .forces: MachineSetupSheet(form: .forces(material: nil))
        case .dismantle(let id):
            TextPromptSheet(
                title: "Dismantle \(id)?",
                message: "The cutter comes out of the holder. The assembly then takes no more changes, and the cutter, with its use and status, may go into a new assembly. The reason is recorded with your name.",
                placeholder: "Collet changed", action: "Dismantle"
            ) { reason in await store.dismantleTool(id, reason: reason) }
        }
    }
}

/// The frame every short Tools sheet shares.
struct ToolSheetFrame<Content: View>: View {
    let title: String
    let message: String
    var width: CGFloat = 500
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title).font(Typeface.title).foregroundStyle(Palette.text)
            Text(message).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            content()
        }
        .padding(24)
        .frame(width: width)
        .background(Palette.card)
    }
}

struct Problems: View {
    let problems: [String]

    var body: some View {
        ForEach(problems, id: \.self) { problem in
            Text(problem).font(Typeface.caption).foregroundStyle(Palette.warning).fixedSize(horizontal: false, vertical: true)
        }
    }
}

// MARK: - Measure

private struct MeasureSheet: View {
    let assembly: String
    @EnvironmentObject private var store: WorkspaceStore
    @State private var draft = ToolMeasureDraft()
    @State private var touched = false
    @State private var evidence: URL?

    var body: some View {
        let shown = store.toolAnswer(assembly)?["metadata"]
        let declared = shown?["assembly"]?["declared_gauge_mm"]
        let tolerance = shown?["assembly"]?["spec"]?["gauge_tolerance_mm"]
        ToolSheetFrame(title: "Measure \(assembly)",
                       message: "Record what was measured. A value outside tolerance is recorded, never refused, and the hub then counts the tool not usable until a measurement inside tolerance is recorded. Declared gauge length \(ToolText.number(declared, unit: "mm")), tolerance ± \(ToolText.number(tolerance, unit: "mm")).") {
            HStack(spacing: 12) {
                LabeledField(label: "Gauge length · mm") {
                    TextField("", text: $draft.gauge).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
                LabeledField(label: "Diameter · mm · optional") {
                    TextField("", text: $draft.diameter).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
            }
            LabeledField(label: "How") {
                Segmented(options: ToolMeasureDraft.methods, selection: $draft.method)
            }
            LabeledField(label: "Instrument") {
                TextField("Presetter PS-1", text: $draft.instrument).textFieldStyle(.plain).fieldStyle()
            }
            LabeledField(label: "Measured on a machine · optional") {
                Picker("", selection: $draft.machine) {
                    Text("Not on a machine").tag("")
                    ForEach(store.toolsOverview?.machines ?? []) { Text($0.id).tag($0.id) }
                }
                .labelsHidden().fixedSize()
            }
            LabeledField(label: "Note · optional") {
                TextField("", text: $draft.note).textFieldStyle(.plain).fieldStyle()
            }
            EvidenceChooser(file: $evidence)
            Text("Evidence, such as a presetter printout, is stored in the shop first; the measurement then names its digest, shown on this tool's page. If the hub refuses the measurement, the stored file stays and nothing else changes.")
                .font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
            if touched { Problems(problems: draft.problems) }
            SheetActions(title: "Record measurement", systemImage: "ruler", enabled: draft.options != nil) {
                await store.measureTool(assembly, draft, evidence: evidence)
            }
        }
        .onChange(of: draft) { _ in touched = true }
    }
}

// MARK: - Load

private struct LoadSheet: View {
    /// Set when the sheet was opened from a tool; nil when opened from an empty station.
    let fixedAssembly: String?
    @State var machine: String
    @State var station: Int?
    @EnvironmentObject private var store: WorkspaceStore
    @State private var assembly = ""

    init(fixedAssembly: String?, machine: String, station: Int?) {
        self.fixedAssembly = fixedAssembly
        _machine = State(initialValue: machine)
        _station = State(initialValue: station)
    }

    var body: some View {
        let overview = store.toolsOverview
        let machines = overview?.machines.filter(\.hasCapacity) ?? []
        let chosen = machines.first { $0.id == machine }
        // Tools in no station and not dismantled; the hub checks the rest and says why when it refuses.
        let loose = (overview?.tools ?? []).filter { $0.station == nil && !$0.dismantled }
        let tool = fixedAssembly ?? assembly
        ToolSheetFrame(title: fixedAssembly.map { "Load \($0)" } ?? "Load station \(station.map { "T\($0)" } ?? "") of \(machine)",
                       message: "The station is the tool number a program calls. The hub refuses a tool whose cutter is not in service, or that is longer, wider or heavier than the machine's declared limits, or whose holder does not fit its spindle; the refusal is shown here.") {
            if fixedAssembly == nil {
                LabeledField(label: "Tool") {
                    if loose.isEmpty {
                        Text("Every tool assembly is loaded or dismantled. Make a new one with New assembly.")
                            .font(Typeface.caption).foregroundStyle(Palette.warning)
                    } else {
                        Picker("", selection: $assembly) {
                            Text("Choose…").tag("")
                            ForEach(loose) { tool in
                                Text("\(tool.id) · \(ToolText.cutter(kind: tool.kind, diameter: tool.diameter)) · \(readable(tool.status))").tag(tool.id)
                            }
                        }
                        .labelsHidden().fixedSize()
                    }
                }
            }
            HStack(alignment: .top, spacing: 12) {
                LabeledField(label: "Machine") {
                    if machines.isEmpty {
                        Text("No machine has a tool capacity. Declare one on the Machines tab of Tools.")
                            .font(Typeface.caption).foregroundStyle(Palette.warning).fixedSize(horizontal: false, vertical: true)
                    } else {
                        Picker("", selection: Binding(get: { machine }, set: { machine = $0; station = nil })) {
                            Text("Choose…").tag("")
                            ForEach(machines) { Text($0.stale ? "\($0.id) · capacity stale" : $0.id).tag($0.id) }
                        }
                        .labelsHidden().fixedSize()
                    }
                }
                LabeledField(label: "Empty station") {
                    Picker("", selection: $station) {
                        Text("Choose…").tag(Int?.none)
                        ForEach(chosen?.emptyStations ?? [], id: \.self) { Text("T\($0)").tag(Int?.some($0)) }
                    }
                    .labelsHidden().fixedSize()
                    .disabled(chosen == nil)
                }
            }
            if let chosen, chosen.stale {
                AlertRow(text: chosen.findings.first ?? "This machine's tool capacity is stale.", tone: .critical)
            } else if let chosen, chosen.emptyStations.isEmpty {
                AlertRow(text: "Every station of \(chosen.id) is taken. Unload a tool first.", tone: .warning)
            }
            SheetActions(title: "Load", systemImage: "arrow.down.to.line",
                         enabled: !tool.isEmpty && chosen != nil && station != nil) {
                guard let station else { return false }
                return await store.loadTool(tool, machine: machine, station: station)
            }
        }
    }
}

// MARK: - Status

private struct StatusSheet: View {
    let serial: String
    let current: String
    /// The statuses the hub says this cutter may move to.
    let allowed: [String]
    @EnvironmentObject private var store: WorkspaceStore
    @State private var status = ""
    @State private var reason = ""

    var body: some View {
        ToolSheetFrame(title: "Change the status of cutter \(serial)",
                       message: "It is \(readable(current)) now. The hub allows only the changes listed. A worn, broken or retired cutter is not usable and cannot be loaded; one still in a station stays there until it is unloaded. The reason is recorded with your name.") {
            LabeledField(label: "New status") {
                Segmented(options: allowed.map { ($0, ToolText.status($0)) }, selection: $status)
            }
            LabeledField(label: "Reason") {
                TextField("Edge chipped on the last job", text: $reason).textFieldStyle(.plain).fieldStyle()
            }
            SheetActions(title: "Change status", systemImage: "flag",
                         enabled: !status.isEmpty && !reason.trimmingCharacters(in: .whitespaces).isEmpty) {
                await store.setToolStatus(serial: serial, status: status, reason: reason.trimmingCharacters(in: .whitespaces))
            }
        }
    }
}

// MARK: - Use and life

private struct AmountSheet: View {
    let serial: String
    /// True to declare a life limit; false to record use.
    let life: Bool
    @EnvironmentObject private var store: WorkspaceStore
    @State private var draft = ToolAmountDraft()
    @State private var touched = false

    var body: some View {
        ToolSheetFrame(title: life ? "Life limit of cutter \(serial)" : "Record use of cutter \(serial)",
                       message: life
                           ? "Minutes of cutting, a count of uses (holes, parts), or both. A new limit replaces the one in force; both stay recorded. Reaching it is a finding: the status changes only when a person changes it."
                           : "Cutting time, a count of uses (holes, parts), or both. Use adds up on the physical cutter. Passing its life limit is a finding; the status is unchanged.") {
            HStack(spacing: 12) {
                LabeledField(label: "Minutes") {
                    TextField(life ? "60" : "12.5", text: $draft.minutes).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
                LabeledField(label: "Count") {
                    TextField(life ? "500" : "8", text: $draft.count).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
            }
            LabeledField(label: life ? "Reason" : "Note · optional") {
                TextField(life ? "Maker's guidance for 6061" : "Bracket job, op 2", text: $draft.text).textFieldStyle(.plain).fieldStyle()
            }
            if touched { Problems(problems: draft.problems) }
            SheetActions(title: life ? "Set life limit" : "Record use", systemImage: life ? "hourglass" : "timer",
                         enabled: draft.options(text: life ? "reason" : "note") != nil) {
                if life { return await store.setToolLife(serial: serial, draft) }
                return await store.recordToolUse(serial: serial, draft)
            }
        }
        .onAppear { draft.textRequired = life }
        .onChange(of: draft) { _ in touched = true }
    }
}

// MARK: - Assemble

private struct AssembleSheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var draft = AssemblyDraft()
    @State private var touched = false

    var body: some View {
        let overview = store.toolsOverview
        let cutters = overview?.cutters.compactMap { $0["cutter"]?.string } ?? []
        let holders = overview?.holders.compactMap { $0["holder"]?.string } ?? []
        let loose = (overview?.looseSerials ?? []).filter { $0["cutter"]?.string == draft.cutter }.compactMap { $0["serial"]?.string }
        let taken = overview?.tool(draft.id) != nil
        ToolSheetFrame(title: "New tool assembly",
                       message: "One physical cutter, by its serial, in one holder at one stick-out. Its declared gauge length is the holder's projection plus the stick-out. A new serial is recorded by this assembly; a serial already recorded keeps its use and status.",
                       width: 560) {
            HStack(spacing: 12) {
                LabeledField(label: "Assembly identifier") {
                    TextField("t7", text: $draft.id).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
                LabeledField(label: "Cutter serial") {
                    TextField("em6-001", text: $draft.serial).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
            }
            if !loose.isEmpty {
                HStack(spacing: 6) {
                    MonoLabel("Out of every holder")
                    ForEach(loose, id: \.self) { serial in
                        Button(serial) { draft.serial = serial }.buttonStyle(GhostButtonStyle(compact: true))
                    }
                }
            }
            HStack(spacing: 12) {
                LabeledField(label: "Cutter definition") {
                    Picker("", selection: $draft.cutter) {
                        Text("Choose…").tag("")
                        ForEach(cutters, id: \.self) { Text($0).tag($0) }
                    }
                    .labelsHidden()
                }
                LabeledField(label: "Holder definition") {
                    Picker("", selection: $draft.holder) {
                        Text("Choose…").tag("")
                        ForEach(holders, id: \.self) { Text($0).tag($0) }
                    }
                    .labelsHidden()
                }
            }
            HStack(spacing: 12) {
                LabeledField(label: "Stick-out · mm") {
                    TextField("30", text: $draft.stickOut).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
                LabeledField(label: "Gauge tol · mm") {
                    TextField("", text: $draft.gaugeTolerance).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
                LabeledField(label: "Dia tol · mm") {
                    TextField("", text: $draft.diameterTolerance).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
                LabeledField(label: "Mass · g") {
                    TextField("", text: $draft.mass).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                }
            }
            Text("Tolerances (±, in mm) have no default: each is declared here. A mass is optional, and needed only to load into a machine that declares a mass limit.")
                .font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
            if taken {
                Text("An assembly with this identifier exists.").font(Typeface.caption).foregroundStyle(Palette.critical)
            }
            if touched { Problems(problems: draft.problems) }
            SheetActions(title: "Assemble", systemImage: "plus", enabled: draft.spec != nil && !taken) {
                await store.assembleTool(draft)
            }
        }
        .onChange(of: draft) { _ in touched = true }
    }
}
