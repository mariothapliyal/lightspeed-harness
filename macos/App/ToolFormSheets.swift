import AppKit
import SwiftUI

// The forms that define the tool library: a cutter, a holder, a machine's tool capacity and
// cutting data. Each sends one `lsh tooling` command as the shop. The app checks syntax only
// (numbers, identifiers, required fields); every other rule is the hub's, and a refusal is shown
// in the sheet word for word. Every placeholder is an example to type over: nothing is sent
// that was not typed.

/// A long form: the title and what it records, the fields in a scroll area, and the problems and
/// the action pinned at the foot, so it fits the smallest window.
private struct ToolFormFrame<Content: View, Foot: View>: View {
    let title: String
    let message: String
    var width: CGFloat = 620
    var height: CGFloat = 600
    @ViewBuilder var content: () -> Content
    @ViewBuilder var foot: () -> Foot

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                Text(title).font(Typeface.title).foregroundStyle(Palette.text)
                Text(message).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .padding(22)
            Divided()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) { content() }.padding(22)
            }
            Divided()
            VStack(alignment: .leading, spacing: 10) { foot() }.padding(.horizontal, 22).padding(.vertical, 14)
        }
        .frame(width: width, height: height)
        .background(Palette.card)
    }
}

/// One group of fields under a small heading.
private struct FormGroup<Content: View>: View {
    let title: String
    var note: String?
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            MonoLabel(title, color: Palette.secondary)
            content()
            if let note {
                Text(note).font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// A number or short text field with its label (which carries the unit) and an example as
/// placeholder. The example starts with "e.g." so it never reads as a value already typed.
/// The Tools forms and the job record sheets share it.
struct FormField: View {
    let label: String
    let example: String
    @Binding var text: String
    var mono = true

    var body: some View {
        LabeledField(label: label) {
            TextField("e.g. \(example)", text: $text).textFieldStyle(.plain).fieldStyle().font(mono ? Typeface.mono(12) : Typeface.ui(12.5))
        }
    }
}

/// A choice from a fixed list, with nothing chosen until the person chooses.
private struct ChoicePicker: View {
    let options: [(String, String)]
    @Binding var selection: String

    var body: some View {
        Picker("", selection: $selection) {
            Text("Choose…").tag("")
            ForEach(options, id: \.0) { option in Text(readable(option.0).capitalized).tag(option.0) }
        }
        .labelsHidden().fixedSize()
    }
}

// MARK: - Define cutter

struct DefineCutterSheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var draft: CutterDraft
    @State private var touched = false

    /// `facts` are the hub's rules for the form, from the Tools overview.
    init(facts: ToolFormFacts?) {
        _draft = State(initialValue: CutterDraft(facts: facts))
    }

    var body: some View {
        ToolFormFrame(title: "Define a cutter",
                      message: "A kind of cutter, by its nominal sizes. A definition is never edited: a changed cutter is a new identifier. Physical cutters of this kind are then put in holders with New assembly.") {
            FormGroup(title: "Identity") {
                HStack(alignment: .top, spacing: 12) {
                    FormField(label: "Cutter identifier", example: "em6", text: $draft.id)
                    LabeledField(label: "Kind") { ChoicePicker(options: CutterDraft.kinds, selection: $draft.kind) }
                }
            }
            FormGroup(title: "Size") {
                HStack(spacing: 12) {
                    FormField(label: "Cutting diameter · mm", example: "6", text: $draft.diameter)
                    FormField(label: "Shank diameter · mm", example: "6", text: $draft.shank)
                    FormField(label: "Flutes", example: "3", text: $draft.flutes)
                }
                HStack(spacing: 12) {
                    FormField(label: "Cutting length · mm", example: "15", text: $draft.cuttingLength)
                    FormField(label: "Overall length · mm", example: "50", text: $draft.overallLength)
                }
            }
            FormGroup(title: "Reduced neck · optional",
                      note: "Give both when the cutter has a neck narrower than its cut, reaching past the cutting length. Leave both empty when it has none.") {
                HStack(spacing: 12) {
                    FormField(label: "Reach from the tip · mm", example: "24", text: $draft.reach)
                    FormField(label: "Neck diameter · mm", example: "5.8", text: $draft.neck)
                }
            }
            FormGroup(title: "Tip", note: tipNote) {
                if draft.takesCornerRadius || draft.takesPointAngle || draft.takesTipDiameter {
                    HStack(spacing: 12) {
                        if draft.takesCornerRadius {
                            FormField(label: "Corner radius · mm", example: "0.5", text: $draft.cornerRadius)
                        }
                        if draft.takesPointAngle {
                            FormField(label: "Point angle · °", example: "118", text: $draft.pointAngle)
                        }
                        if draft.takesTipDiameter {
                            FormField(label: "Tip diameter · mm · optional", example: "0.1", text: $draft.tipDiameter)
                        }
                    }
                }
            }
            if draft.takesCentreCutting {
                FormGroup(title: "Plunging · optional",
                          note: "Whether the maker says it cuts at its centre. Yes may be sent straight down into metal, No never is. Not said, only a cutter whose edges run to a point, such as a ball, may be.") {
                    LabeledField(label: "Cuts at its centre") {
                        Picker("", selection: $draft.centreCutting) {
                            ForEach(CutterDraft.centreChoices, id: \.0) { choice in Text(choice.1).tag(choice.0) }
                        }
                        .labelsHidden().fixedSize()
                    }
                }
            }
            FormGroup(title: "Material and maker") {
                HStack(spacing: 12) {
                    FormField(label: "Substrate", example: "carbide", text: $draft.substrate, mono: false)
                    FormField(label: "Coating · optional", example: "AlTiN", text: $draft.coating, mono: false)
                    FormField(label: "Mass · g · optional", example: "28", text: $draft.mass)
                }
                HStack(spacing: 12) {
                    FormField(label: "Maker · optional", example: "Acme Tools", text: $draft.maker, mono: false)
                    FormField(label: "Part number · optional", example: "EM-0600-3F", text: $draft.partNumber)
                }
                FormField(label: "Note · optional", example: "For aluminium only", text: $draft.note, mono: false)
            }
        } foot: {
            if touched { Problems(problems: draft.problems) }
            SheetActions(title: "Define cutter", systemImage: "plus", enabled: draft.spec != nil) {
                await store.defineCutter(draft)
            }
        }
        .onChange(of: draft) { _ in touched = true }
    }

    /// Which tip fields show, in words, from the hub's facts for the kind chosen.
    private var tipNote: String {
        if draft.facts == nil { return noFormFacts }
        if draft.kind.isEmpty { return "Choose a kind to see the tip fields the hub says it takes." }
        if !(draft.takesCornerRadius || draft.takesPointAngle || draft.takesTipDiameter) {
            return "The hub takes no tip fields for a \(readable(draft.kind)) cutter."
        }
        return "The tip fields the hub takes for a \(readable(draft.kind)) cutter."
    }
}

// MARK: - Define holder

struct DefineHolderSheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var draft: HolderDraft
    @State private var touched = false

    /// `facts` are the hub's rules for the form, from the Tools overview.
    init(facts: ToolFormFacts?) {
        _draft = State(initialValue: HolderDraft(facts: facts))
    }

    var body: some View {
        ToolFormFrame(title: "Define a holder",
                      message: "A kind of holder. Its body runs from the face, where the cutter comes out, up to the gauge line. A definition is never edited: a changed holder is a new identifier.") {
            FormGroup(title: "Identity") {
                HStack(alignment: .top, spacing: 12) {
                    FormField(label: "Holder identifier", example: "bt30-er20", text: $draft.id)
                    LabeledField(label: "Kind") { ChoicePicker(options: HolderDraft.kinds, selection: $draft.kind) }
                    FormField(label: "Spindle interface", example: "BT30", text: $draft.interface)
                }
            }
            FormGroup(title: "Clamping") {
                HStack(spacing: 12) {
                    FormField(label: "Smallest shank · mm", example: "1", text: $draft.clampMin)
                    FormField(label: "Largest shank · mm", example: "13", text: $draft.clampMax)
                }
                HStack(spacing: 12) {
                    FormField(label: "Projection to gauge line · mm", example: "45", text: $draft.projection)
                    FormField(label: "Least grip · mm · optional", example: "20", text: $draft.minGrip)
                }
            }
            FormGroup(title: "Body profile · mm",
                      note: bodyNote) {
                VStack(spacing: 6) {
                    HStack(spacing: 8) {
                        MonoLabel("#").frame(width: 22, alignment: .leading)
                        MonoLabel("z · mm").frame(maxWidth: .infinity, alignment: .leading)
                        MonoLabel("Radius · mm").frame(maxWidth: .infinity, alignment: .leading)
                        Color.clear.frame(width: 28)
                    }
                    ForEach(draft.body) { row in
                        let index = draft.body.firstIndex { $0.id == row.id } ?? 0
                        HStack(spacing: 8) {
                            Text("\(index + 1)").font(Typeface.mono(11)).foregroundStyle(Palette.tertiary).frame(width: 22, alignment: .leading)
                            TextField(index == 0 ? "e.g. 0" : "e.g. 45", text: field(row.id, \.z)).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                            TextField(index == 0 ? "e.g. 10" : "e.g. 16", text: field(row.id, \.radius)).textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
                            IconButton(systemImage: "minus", label: "Remove body row \(index + 1)") {
                                draft.body.removeAll { $0.id == row.id }
                            }
                            .disabled(!draft.canRemoveRow)
                        }
                    }
                    Button { draft.body.append(HolderBodyRow()) } label: { Label("Add row", systemImage: "plus") }
                        .buttonStyle(GhostButtonStyle(compact: true))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .disabled(!draft.canAddRow)
                }
            }
            FormGroup(title: "Maker") {
                HStack(spacing: 12) {
                    FormField(label: "Maker · optional", example: "Acme Tools", text: $draft.maker, mono: false)
                    FormField(label: "Part number · optional", example: "BT30-ER20-45", text: $draft.partNumber)
                    FormField(label: "Mass · g · optional", example: "900", text: $draft.mass)
                }
            }
        } foot: {
            if touched { Problems(problems: draft.problems) }
            SheetActions(title: "Define holder", systemImage: "plus", enabled: draft.spec != nil) {
                await store.defineHolder(draft)
            }
        }
        .onChange(of: draft) { _ in touched = true }
    }

    private var bodyNote: String {
        let rows = draft.facts.map { "\($0.fewestBodyRows) to \($0.mostBodyRows) rows, as the hub allows, " } ?? ""
        return "Rows from the face (z 0) up to the gauge line (z equal to the projection), each with the body's radius there. \(rows)sent in the order typed."
    }

    /// One cell of a body row, found by the row's identity so a removed row never leaves a stale index.
    private func field(_ id: UUID, _ key: WritableKeyPath<HolderBodyRow, String>) -> Binding<String> {
        Binding(get: { draft.body.first { $0.id == id }?[keyPath: key] ?? "" },
                set: { value in
                    guard let index = draft.body.firstIndex(where: { $0.id == id }) else { return }
                    draft.body[index][keyPath: key] = value
                })
    }
}

// MARK: - Declare tool capacity

struct CapacitySheet: View {
    let machine: String
    @EnvironmentObject private var store: WorkspaceStore
    @State private var draft: CapacityDraft
    @State private var touched = false
    private let declared: Bool

    init(machine: ToolMachine) {
        self.machine = machine.id
        declared = machine.hasCapacity
        _draft = State(initialValue: CapacityDraft(current: machine))
    }

    var body: some View {
        ToolSheetFrame(title: declared ? "Declare the tool capacity of \(machine) again" : "Declare the tool capacity of \(machine)",
                       message: declared
                           ? "The form starts from the capacity in force. A new declaration replaces it; both stay recorded. The hub refuses one that a loaded tool would no longer fit."
                           : "What the machine can hold: how tools reach the spindle, how many stations, and any limit on the tools it takes. It is declared beside the machine profile, against the profile in force.",
                       width: 560) {
            HStack(alignment: .top, spacing: 12) {
                LabeledField(label: "Tool change") {
                    Segmented(options: CapacityDraft.changers, selection: $draft.changer)
                }
                FormField(label: "Stations", example: "12", text: $draft.stations)
            }
            FormGroup(title: "Limits · optional",
                      note: "A limit left empty is not declared, and the hub checks nothing against it. Its reply then says so for each one.") {
                HStack(spacing: 12) {
                    FormField(label: "Longest gauge length · mm", example: "120", text: $draft.maxGauge)
                    FormField(label: "Largest tool diameter · mm", example: "20", text: $draft.maxDiameter)
                }
                HStack(spacing: 12) {
                    FormField(label: "Heaviest tool · g", example: "1500", text: $draft.maxMass)
                    FormField(label: "Spindle interface", example: "BT30", text: $draft.interface)
                }
            }
            if touched { Problems(problems: draft.problems) }
            SheetActions(title: "Declare capacity", systemImage: "square.grid.3x3", enabled: draft.spec != nil) {
                await store.declareCapacity(machine: machine, draft)
            }
        }
        .onChange(of: draft) { _ in touched = true }
    }
}

// MARK: - Record cutting data

struct CuttingDataSheet: View {
    /// Set when opened from a tool's page or the job editor; nil when opened from the library, which
    /// offers a picker.
    let fixedCutter: String?
    @EnvironmentObject private var store: WorkspaceStore
    @State private var cutter = ""
    @State private var draft: CuttingDataDraft
    @State private var touched = false

    /// Opened from the job editor, the hub names the material and machine the operation needs.
    init(fixedCutter: String?, material: String? = nil, machine: String? = nil) {
        self.fixedCutter = fixedCutter
        _draft = State(initialValue: CuttingDataDraft(material: material ?? "", machine: machine ?? ""))
    }
    @State private var practices: [PracticeChoice] = []
    @State private var practiceRefusal: String?

    var body: some View {
        let overview = store.toolsOverview
        let cutters = overview?.cutters.compactMap { $0["cutter"]?.string } ?? []
        let chosen = fixedCutter ?? cutter
        ToolFormFrame(title: fixedCutter.map { "Record cutting data for \($0)" } ?? "Record cutting data",
                      message: "Speeds and feeds for this cutter definition in one material, labelled by where they came from. Entries are kept apart and never averaged. They are copied as given, not checked against the spindle or the cutting maths.",
                      width: 600, height: 580) {
            FormGroup(title: "What it is for") {
                HStack(alignment: .top, spacing: 12) {
                    if fixedCutter == nil {
                        LabeledField(label: "Cutter definition") {
                            Picker("", selection: $cutter) {
                                Text("Choose…").tag("")
                                ForEach(cutters, id: \.self) { Text($0).tag($0) }
                            }
                            .labelsHidden().fixedSize()
                        }
                    }
                    materialField(overview?.forms)
                    LabeledField(label: "Machine") {
                        Picker("", selection: $draft.machine) {
                            Text("Any machine").tag("")
                            let machines = overview?.machines.map(\.id) ?? []
                            // A machine the job editor named before the overview is read.
                            if !draft.machine.isEmpty && !machines.contains(draft.machine) {
                                Text(draft.machine).tag(draft.machine)
                            }
                            ForEach(machines, id: \.self) { Text($0).tag($0) }
                        }
                        .labelsHidden().fixedSize()
                    }
                }
            }
            FormGroup(title: "Where it came from") {
                LabeledField(label: "Kind") {
                    Segmented(options: CuttingDataDraft.truths, selection: $draft.truth)
                }
                FormField(label: "Source", example: "Maker catalogue, page 12", text: $draft.source, mono: false)
                LabeledField(label: "R&D practice · optional") {
                    Picker("", selection: $draft.practice) {
                        Text("None").tag("")
                        ForEach(practices) { practice in
                            Text("\(practice.id) · \(practice.evidence) · \(practice.statement)").tag(practice.id)
                        }
                    }
                    .labelsHidden().frame(maxWidth: 420, alignment: .leading)
                }
                Text(practiceNote).font(Typeface.caption).foregroundStyle(practiceRefusal == nil ? Palette.tertiary : Palette.warning)
                    .fixedSize(horizontal: false, vertical: true)
            }
            FormGroup(title: "Speeds and feeds") {
                HStack(spacing: 12) {
                    FormField(label: "Spindle · rpm", example: "18000", text: $draft.rpm)
                    FormField(label: "Feed · mm/min", example: "1200", text: $draft.feed)
                    FormField(label: "Plunge · mm/min", example: "300", text: $draft.plunge)
                }
                HStack(spacing: 12) {
                    FormField(label: "Depth of cut · mm · optional", example: "0.5", text: $draft.stepdown)
                    FormField(label: "Width of cut · mm · optional", example: "3", text: $draft.stepover)
                }
            }
        } foot: {
            if touched {
                Problems(problems: (chosen.isEmpty ? ["Choose the cutter definition."] : []) + draft.problems)
            }
            SheetActions(title: "Record cutting data", systemImage: "gauge.with.dots.needle.33percent",
                         enabled: draft.spec != nil && !chosen.isEmpty) {
                await store.recordCuttingData(cutter: chosen, draft)
            }
        }
        .onChange(of: draft) { _ in touched = true }
        .task {
            let answer = await store.shopPractices()
            practices = answer.practices
            practiceRefusal = answer.refusal
        }
    }

    /// The shop's materials from the hub, then its words for another, which opens a field to type
    /// the name. Without the hub's list the name is typed.
    @ViewBuilder private func materialField(_ facts: ToolFormFacts?) -> some View {
        let materials = facts?.materials ?? []
        if let other = facts?.otherMaterial, !materials.isEmpty {
            let selection = draft.materialSelection(in: materials)
            VStack(alignment: .leading, spacing: 6) {
                LabeledField(label: "Material") {
                    Picker("", selection: Binding(get: { selection }, set: { draft.chooseMaterial($0, in: materials) })) {
                        Text("Choose…").tag("")
                        ForEach(materials, id: \.self) { Text($0).tag($0) }
                        Text(other).tag(CuttingDataDraft.otherMaterialTag)
                    }
                    .labelsHidden().fixedSize()
                }
                if selection == CuttingDataDraft.otherMaterialTag {
                    FormField(label: "Other material", example: "6061-T6", text: $draft.material)
                }
            }
        } else {
            FormField(label: "Material", example: "6061-T6", text: $draft.material)
        }
    }

    private var practiceNote: String {
        if let practiceRefusal { return "Could not list the shop's practices: \(practiceRefusal)" }
        if practices.isEmpty { return "The shop has no R&D practice in force, so none can be named." }
        return "Practices in force in the shop, with the kind of trials they rest on. Only simulated or measured data may name one, and the kinds must match: the hub checks."
    }
}

// MARK: - Evidence file

/// The evidence chooser in the Measure sheet: a file stored in the shop when the measurement is recorded.
struct EvidenceChooser: View {
    @Binding var file: URL?
    var label = "Evidence file · optional"
    var message = "Choose the evidence for this measurement, such as a presetter printout."

    var body: some View {
        LabeledField(label: label) {
            HStack(spacing: 8) {
                if let file {
                    Image(systemName: "doc").font(.system(size: 11)).foregroundStyle(Palette.secondary)
                    Text(file.lastPathComponent).font(Typeface.mono(12)).foregroundStyle(Palette.text).lineLimit(1).truncationMode(.middle)
                    Button("Remove") { self.file = nil }.buttonStyle(GhostButtonStyle(compact: true))
                } else {
                    Text("None").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                }
                Button(file == nil ? "Choose…" : "Change…") { choose() }.buttonStyle(GhostButtonStyle(compact: true))
                Spacer(minLength: 0)
            }
        }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.message = message
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK, let url = panel.url { file = url }
    }
}
