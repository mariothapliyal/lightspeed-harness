import AppKit
import SwiftUI
import UniformTypeIdentifiers

// MARK: - Inspect

struct InspectStep: View {
    let revision: RevisionRecord
    let inspection: InspectionReport?
    @Binding var selectedFeature: String?
    @Binding var hoveredFeature: String?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let inspection {
            VStack(alignment: .leading, spacing: Metric.gutter) {
                if !inspection.valid { failure(inspection) }
                if ThemeSpec.current.viewport != .drawing { stats(inspection) }
                characteristics(inspection)
                HStack(alignment: .top, spacing: Metric.gutter) {
                    if !inspection.thinSections.isEmpty { thinSections(inspection).frame(maxWidth: .infinity) }
                    method(inspection).frame(maxWidth: .infinity)
                }
            }
        } else if let recorded = store.state.latestEvidence("geometry.inspect", for: revision.id) {
            // The log holds an inspection but its stored report cannot be read or fails its hash check.
            Panel("Inspection") {
                EmptyState(icon: "exclamationmark.triangle", title: "The stored inspection report cannot be read",
                           message: "The log records an inspection (\(Format.short(recorded.id))) but its report file is missing or damaged. Verify Ledger in Activity shows which. Inspecting again records a new one.") {
                    CommandButton("Inspect again", systemImage: "viewfinder", key: "inspect:\(revision.id)") { Task { await store.inspect(revision.id) } }
                        .buttonStyle(AccentButtonStyle())
                }
            }
        } else {
            Panel("Inspection") {
                EmptyState(icon: "viewfinder", title: "Not inspected yet",
                           message: "Inspection checks the solid is closed, measures it exactly and finds holes and bosses.") {
                    CommandButton("Inspect now", systemImage: "viewfinder", key: "inspect:\(revision.id)") { Task { await store.inspect(revision.id) } }
                        .buttonStyle(AccentButtonStyle())
                }
            }
        }
    }

    private func failure(_ inspection: InspectionReport) -> some View {
        Panel("The geometry did not pass", subtitle: "Fix the model and import it as a new revision.") {
            RecordedFindings(findings: inspection.findings, tone: .critical)
        }
    }

    private func stats(_ inspection: InspectionReport) -> some View {
        let size = inspection.size
        return HStack(spacing: Metric.gutter) {
            StatTile(label: "Volume", value: Format.mm(inspection.volume), unit: "mm³",
                     caption: inspection.valid ? "Closed solid" : "Not a closed solid",
                     tone: inspection.valid ? .positive : .critical, icon: "cube")
            StatTile(label: "Surface area", value: Format.mm(inspection.area), unit: "mm²", caption: "Exact faces", icon: "square.on.square")
            StatTile(label: "Envelope", value: size.count == 3 ? size.map { Format.mm($0) }.joined(separator: "×") : "—",
                     unit: "mm", caption: "X × Y × Z bounding box", icon: "move.3d")
            StatTile(label: "Features", value: "\(inspection.features.count)",
                     caption: inspection.thinSections.isEmpty ? "No thin sections" : "\(inspection.thinSections.count) thin sections",
                     icon: "circle.dashed")
        }
    }

    private func characteristics(_ inspection: InspectionReport) -> some View {
        let rows = Characteristic.rows(
            inspection: inspection,
            requirements: store.state.requirements(for: revision.part),
            outcomes: store.requirementOutcomes(for: revision.id)
        )
        return Panel("Characteristics", subtitle: "Numbers match the balloons on the drawing. Select a feature to highlight it.", accessory: {
            HStack(spacing: 8) {
                if let evidence = store.state.latestEvidence("geometry.inspect", for: revision.id) {
                    MonoLabel("Inspection \(Format.short(evidence.id))")
                }
            }
        }) {
            CharacteristicsTable(rows: rows, selectedFeature: $selectedFeature, hoveredFeature: $hoveredFeature)
            ReaderMeasurements(volume: inspection.volume.map { Format.mm($0) },
                               area: inspection.area.map { Format.mm($0) }, envelope: [],
                               closed: inspection.valid)
                .padding(.top, 4)
        }
    }

    private func thinSections(_ inspection: InspectionReport) -> some View {
        Panel("Thin sections") {
            ForEach(inspection.thinSections) { section in
                HStack {
                    Text(section.kind.capitalized).font(Typeface.caption).foregroundStyle(Palette.text)
                    Spacer()
                    Text("\(Format.mm(section.thickness)) mm thick").font(Typeface.mono(11)).foregroundStyle(Palette.secondary)
                    DigestLabel(digest: section.id, length: 14)
                }
            }
        }
    }

    private func method(_ inspection: InspectionReport) -> some View {
        Panel("Method") {
            VStack(alignment: .leading, spacing: 10) {
                KeyValueRow(key: "Primary", value: inspection.method.isEmpty ? "—" : inspection.method, mono: false)
                KeyValueRow(key: "Source unit", value: inspection.sourceUnit ?? "—")
                KeyValueRow(key: "Second method", value: inspection.crossCheckMethod ?? "None", mono: false)
                if !inspection.differences.isEmpty {
                    Divided()
                    ForEach(inspection.differences, id: \.self) { AlertRow(text: $0, tone: .warning) }
                }
                if inspection.crossCheckMethod == nil {
                    Text("Measured by one method only. Add an STL export from the ··· menu to cross-check before relying on the numbers.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }
}

struct ReaderMeasurements: View {
    let volume: String?
    let area: String?
    let envelope: [String]
    var closed: Bool?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let volume { KeyValueRow(key: "Volume", value: "\(volume) mm³") }
            if let area { KeyValueRow(key: "Surface area", value: "\(area) mm²") }
            if envelope.count == 3 {
                KeyValueRow(key: "Envelope", value: "\(envelope.joined(separator: " × ")) mm")
            }
            if let closed { KeyValueRow(key: "Closed solid", value: closed ? "Yes" : "No") }
        }
    }
}

struct RecordedFindings: View {
    let findings: [String]
    let tone: Tone

    var body: some View {
        ForEach(Array(findings.enumerated()), id: \.offset) { _, finding in
            AlertRow(text: finding, tone: tone)
        }
    }
}

// MARK: - Requirements

struct RequirementsStep: View {
    let part: PartRecord
    let revision: RevisionRecord
    let inspection: InspectionReport?
    let next: () -> Void
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        let requirements = store.state.requirements(for: part.id)
        let report = store.requirementsReport(for: revision.id)
        let outcomes = report?["outcomes"]?.array ?? []
        let check = store.state.latestEvidence("requirements.check", for: revision.id)
        let stale = store.staleRequirements(revision)
        VStack(alignment: .leading, spacing: Metric.gutter) {
            Panel("Requirements", subtitle: "Each requirement quotes its source and stays a claim until a person confirms it.", accessory: {
                HStack(spacing: 8) {
                    Button { readRequest() } label: { Label("Read a request…", systemImage: "doc.text.magnifyingglass") }
                        .buttonStyle(GhostButtonStyle())
                        .disabled(store.isBusy("requirements:\(part.id)"))
                        .help("Read a plain-text request into requirements and open questions")
                    CommandButton("Check requirements", systemImage: "checklist", key: "requirements-check:\(revision.id)") {
                        Task { await store.checkRequirements(revision.id) }
                    }
                        .buttonStyle(AccentButtonStyle())
                }
            }) {
                if requirements.isEmpty {
                    Text("No requirements yet. Add a dimension below, or read a customer's request. Without any, a quote assumes standard shop tolerances and says so.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    VStack(spacing: 8) {
                        ForEach(requirements) { requirement in
                            RequirementRow(requirement: requirement, inspection: inspection, checked: report != nil,
                                           outcome: outcomes.first { $0["requirement"]?.string == requirement.id })
                        }
                    }
                }
                if let check, let verdict = store.requirementsVerdict(for: revision.id) {
                    Divided()
                    HStack(spacing: 10) {
                        CheckPill(passed: check.passed, stale: stale, pass: "MET", fail: verdict.allowsQuote ? "NOT ALL CHECKED" : "NOT MET")
                        Text(stale ?? verdict.text ?? check.findings.first ?? "Confirm or correct the requirements, then check again.")
                            .font(Typeface.caption).foregroundStyle(Palette.secondary)
                        Spacer()
                        if verdict.allowsQuote, stale == nil {
                            Button("Continue to manufacturability", action: next).buttonStyle(GhostButtonStyle())
                        }
                    }
                }
            }
            HStack(alignment: .top, spacing: Metric.gutter) {
                DimensionForm(part: part, inspection: inspection).frame(maxWidth: .infinity)
                QuestionsPanel(part: part).frame(width: 320)
            }
        }
    }

    private func readRequest() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.plainText]
        panel.message = "Choose a plain-text request. Its lines are quoted exactly as data."
        if panel.runModal() == .OK, let url = panel.url {
            Task { await store.readIntake(part: part.id, file: url) }
        }
    }
}

private struct RequirementRow: View {
    let requirement: RequirementRecord
    let inspection: InspectionReport?
    /// A requirements check of this revision has run. A confirmed requirement it gave no outcome for is not checked.
    let checked: Bool
    let outcome: JSON?
    @EnvironmentObject private var store: WorkspaceStore
    @State private var feature: String = ""

    var body: some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: icon)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Palette.secondary)
                .frame(width: 30, height: 30)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Palette.raised))
            VStack(alignment: .leading, spacing: 3) {
                RequirementReadout(requirement: requirement, outcome: outcome, showDetails: false)
                HStack(spacing: 6) {
                    if !requirement.sourceText.isEmpty {
                        Text("“\(requirement.sourceText)”").font(Typeface.caption).foregroundStyle(Palette.secondary).lineLimit(1)
                    }
                    if let feature = requirement.feature { MonoLabel(feature) }
                }
                if let detail = Characteristic.verdictDetail(of: requirement, outcome: outcome) {
                    Text(detail).font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary).lineLimit(2)
                        .fixedSize(horizontal: false, vertical: true).help(detail)
                }
            }
            Spacer(minLength: 8)
            if checked {
                switch Characteristic.status(of: requirement, outcome: outcome) {
                case .met: StatusPill(text: "MET", tone: .positive)
                case .notMet: StatusPill(text: "NOT MET", tone: .warning)
                case .notChecked: StatusPill(text: "NOT CHECKED", tone: .warning)
                case .unconfirmed, .reference: EmptyView()
                }
            }
            if requirement.isConfirmed {
                MonoLabel("Confirmed · \(requirement.confirmedBy ?? "")", color: Palette.positive)
            } else {
                if needsFeature {
                    Picker("Feature", selection: $feature) {
                        Text("No feature").tag("")
                        ForEach(inspection?.features ?? []) { Text("\($0.title) ⌀\(Format.mm($0.diameter))").tag($0.id) }
                    }
                    .labelsHidden()
                    .frame(width: 170)
                }
                Button("Confirm") {
                    Task { await store.confirm(requirement, feature: feature.isEmpty ? requirement.feature : feature) }
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(store.isBusy("confirm:\(requirement.id)"))
                .help("Confirm as a person that this requirement is right")
            }
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.hairline))
        .onAppear { feature = requirement.feature ?? "" }
    }

    private var needsFeature: Bool { requirement.kind == "dimension" && requirement.feature == nil }

    private var icon: String {
        switch requirement.kind {
        case "dimension": "ruler"
        case "material": "square.stack.3d.up"
        case "quantity": "number"
        default: "checklist"
        }
    }
}

struct RequirementReadout: View {
    let requirement: RequirementRecord
    let outcome: JSON?
    var showDetails = true

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(requirement.statement).font(Typeface.ui(12.5, .medium)).foregroundStyle(Palette.text)
            if showDetails {
                Text(requirement.isConfirmed ? "Confirmed" : "Unconfirmed")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
                if let detail = Characteristic.verdictDetail(of: requirement, outcome: outcome) {
                    Text(detail).font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }
}

private struct DimensionForm: View {
    let part: PartRecord
    let inspection: InspectionReport?
    @EnvironmentObject private var store: WorkspaceStore
    @State private var feature = ""
    @State private var measure = "diameter"
    @State private var draft = DimensionDraft()
    @State private var nominalEdited = false
    @State private var said = ""

    var body: some View {
        Panel("Add a dimension", subtitle: "Recorded as you state it, then confirmed separately.") {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .top, spacing: 10) {
                    LabeledField(label: "Feature") {
                        Picker("Feature", selection: $feature) {
                            Text("Whole part").tag("")
                            ForEach(inspection?.features ?? []) { item in
                                Text("\(item.title) ⌀\(Format.mm(item.diameter)) · \(item.id)").tag(item.id)
                            }
                        }
                        .labelsHidden()
                        .onChange(of: feature) { _ in prefill() }
                    }
                    LabeledField(label: "Measures") {
                        Segmented(options: [("diameter", "DIAMETER"), ("length", "DEPTH")], selection: $measure)
                            .onChange(of: measure) { _ in prefill() }
                    }
                }
                HStack(alignment: .top, spacing: 10) {
                    LabeledField(label: "Nominal") {
                        TextField("20", text: Binding(get: { draft.nominal }, set: { draft.nominal = $0; nominalEdited = true }))
                            .fieldStyle().font(Typeface.mono(12))
                    }
                    LabeledField(label: "+ Upper") { TextField("0.021", text: $draft.upper).fieldStyle().font(Typeface.mono(12)) }
                    LabeledField(label: "− Lower") {
                        TextField("0", text: $draft.lower).fieldStyle().font(Typeface.mono(12))
                            .help("Digits alone are recorded below the nominal. Type + to record a lower deviation above it.")
                    }
                    LabeledField(label: "Unit") {
                        Segmented(options: [("mm", "MM"), ("um", "µM"), ("in", "IN")], selection: $draft.unit)
                            .onChange(of: draft.unit) { _ in prefill() }
                    }
                }
                LabeledField(label: "As stated · required") {
                    TextField("e.g. Bore 20 H7, from the customer's drawing", text: $said).fieldStyle()
                }
                ForEach(draft.problems, id: \.self) { Text($0).font(Typeface.caption).foregroundStyle(Palette.warning) }
                HStack {
                    Text(draft.preview).font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
                    Spacer()
                    Button("Record dimension") { submit() }
                        .buttonStyle(PrimaryButtonStyle())
                        .disabled(!valid || store.isBusy("requirements:\(part.id)"))
                        .help(valid ? "" : "Give the nominal size, each deviation as a number, and the words the requirement was stated in.")
                }
            }
        }
        .onAppear(perform: restore)
        .onChange(of: draft) { _ in keep() }
        .onChange(of: said) { _ in keep() }
    }

    /// The form as it stands, kept in the store so a theme change does not lose it.
    private var kept: KeptDimension {
        KeptDimension(feature: feature, measure: measure, draft: draft, nominalEdited: nominalEdited, said: said)
    }

    private func keep() { store.keptDimensions[part.id] = kept }

    private func restore() {
        guard let saved = store.keptDimensions[part.id] else { return }
        feature = saved.feature
        measure = saved.measure
        draft = saved.draft
        nominalEdited = saved.nominalEdited
        said = saved.said
    }

    private var valid: Bool {
        draft.arguments != nil && !said.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// Fills the nominal from the chosen feature, in the chosen unit, until the person types one.
    private func prefill() {
        defer { keep() }
        let chosen = inspection?.features.first(where: { $0.id == feature })
        draft.prefillNominal(mm: measure == "diameter" ? chosen?.diameter : chosen?.length, edited: nominalEdited)
    }

    private func submit() {
        guard let arguments = draft.arguments else { return }
        let partID = part.id
        let feature = feature.isEmpty ? nil : feature
        let measure = measure
        let saidText = said
        Task {
            // The form keeps what was typed until the hub has recorded it.
            guard await store.addDimension(part: partID, nominal: arguments.nominal, upper: arguments.upper,
                                           lower: arguments.lower, measure: measure, feature: feature, said: saidText) else { return }
            draft = DimensionDraft(unit: draft.unit)
            nominalEdited = false
            said = ""
            store.keptDimensions[partID] = nil
        }
    }
}

private struct QuestionsPanel: View {
    let part: PartRecord
    @EnvironmentObject private var store: WorkspaceStore
    @State private var answers: [String: String] = [:]

    var body: some View {
        let questions = store.state.questions(for: part.id)
        Panel("Open questions", accessory: {
            let open = questions.filter { $0.answer == nil }.count
            MonoLabel(open == 0 ? "None open" : "\(open) open", color: open == 0 ? Palette.positive : Palette.warning)
        }) {
            if questions.isEmpty {
                Text("What a request leaves unclear becomes a question here. A part with open questions cannot be quoted.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(questions) { question in
                        VStack(alignment: .leading, spacing: 6) {
                            Text(question.text).font(Typeface.caption).foregroundStyle(Palette.text)
                                .fixedSize(horizontal: false, vertical: true)
                            if let answer = question.answer {
                                MonoLabel("Answered · \(answer)", color: Palette.positive)
                            } else {
                                HStack(spacing: 6) {
                                    TextField("Answer", text: binding(question.id)).fieldStyle()
                                    Button("Answer") {
                                        let text = answers[question.id] ?? store.keptAnswers[question.id] ?? ""
                                        Task { await store.answer(question, with: text) }
                                    }
                                    .buttonStyle(GhostButtonStyle(compact: true))
                                    .disabled((answers[question.id] ?? store.keptAnswers[question.id] ?? "").trimmingCharacters(in: .whitespaces).isEmpty
                                              || store.isBusy("answer:\(question.id)"))
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Answers being typed are kept in the store too, so a theme change does not lose them.
    private func binding(_ id: String) -> Binding<String> {
        Binding(get: { answers[id] ?? store.keptAnswers[id] ?? "" }, set: { answers[id] = $0; store.keptAnswers[id] = $0 })
    }
}

// MARK: - Manufacturability

struct ManufactureStep: View {
    let part: PartRecord
    let revision: RevisionRecord
    let inspection: InspectionReport?
    let next: () -> Void
    @EnvironmentObject private var store: WorkspaceStore

    private var stepModel: Bool { store.state.hasStepModel(revision) }

    var body: some View {
        let report = store.dfm(for: revision.id)
        let evidence = store.state.latestEvidence("dfm.check", for: revision.id)
        let stale = store.staleManufacturability(revision)
        VStack(alignment: .leading, spacing: Metric.gutter) {
            Panel("Manufacturability", subtitle: "Checks the part against the shop's declared machines: travel, material, and tool diameter and reach.", accessory: {
                CommandButton("Run check", systemImage: "gearshape.2", key: "dfm:\(revision.id)",
                              enabled: !store.profiles.isEmpty && stepModel) { Task { await store.checkDFM(revision.id) } }
                    .buttonStyle(AccentButtonStyle())
            }) {
                if store.profiles.isEmpty {
                    EmptyState(icon: "gearshape.2", title: "No machines declared",
                               message: "Declare at least one machine profile in Shop. The harness never assumes a machine.") {
                        Button("Open Shop") { store.route = .shop }.buttonStyle(GhostButtonStyle())
                    }
                } else if !stepModel {
                    AlertRow(text: "Manufacturability needs a feature-bearing STEP model. An STL mesh can be measured but not checked or quoted.", tone: .warning)
                } else if let evidence {
                    HStack(spacing: 10) {
                        CheckPill(passed: evidence.passed, stale: stale, pass: "MAKEABLE", fail: "BLOCKED")
                        Text(stale ?? summary(report)).font(Typeface.caption).foregroundStyle(Palette.secondary)
                        Spacer()
                        if evidence.passed, stale == nil { Button("Continue to quote", action: next).buttonStyle(GhostButtonStyle()) }
                    }
                } else {
                    Text("Not checked yet.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                }
            }
            if let report, stepModel {
                profileGrid(report)
                OptionsPanel(revision: revision)
                if !report.assumptions.isEmpty {
                    Panel("Assumptions") {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(report.assumptions, id: \.self) { AlertRow(text: $0, tone: .neutral) }
                        }
                    }
                }
            }
        }
    }

    private func summary(_ report: DFMReport?) -> String {
        guard let report else { return "" }
        let capable = report.capableProfiles
        return capable.isEmpty ? "None of the declared machines can make this revision."
            : "Can be made on \(capable.joined(separator: ", "))."
    }

    private func profileGrid(_ report: DFMReport) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 300), spacing: Metric.gutter)], spacing: Metric.gutter) {
            ForEach(report.profiles) { result in
                ProfileFitCard(result: result, profile: store.profiles.first { $0.name == result.id },
                               inspection: inspection, allowance: store.priceBook?.stock_allowance_mm_per_side ?? 0,
                               material: revision.material)
            }
        }
    }
}

private struct ProfileFitCard: View {
    let result: DFMReport.Profile
    let profile: MachineProfile?
    let inspection: InspectionReport?
    let allowance: Double
    let material: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Image(systemName: "cube.transparent").foregroundStyle(Palette.secondary)
                Text(result.id).font(Typeface.ui(13.5, .semibold)).foregroundStyle(Palette.text)
                Spacer()
                StatusPill(text: result.capable ? "CAPABLE" : "BLOCKED", tone: result.capable ? .positive : .critical)
            }
            if let profile, let size = inspection?.size, size.count == 3, profile.travel_mm.count == 3 {
                VStack(spacing: 9) {
                    ForEach(0..<3, id: \.self) { axis in
                        let needed = size[axis] + 2 * allowance
                        Meter(label: "\(["X", "Y", "Z"][axis]) travel",
                              fraction: profile.travel_mm[axis] > 0 ? needed / profile.travel_mm[axis] : 2,
                              value: "\(Format.mm(needed)) / \(Format.mm(profile.travel_mm[axis])) mm")
                    }
                }
            }
            if let profile {
                HStack(spacing: 6) {
                    MonoLabel("Materials")
                    ForEach(profile.materials, id: \.self) { item in
                        Text(item).font(Typeface.mono(10.5))
                            .foregroundStyle(item == material ? Palette.text : Palette.secondary)
                            .padding(.horizontal, 6).padding(.vertical, 2)
                            .background(Capsule().fill(item == material ? Palette.positive.opacity(0.15) : Palette.raised))
                    }
                }
                MonoLabel("Tools · " + profile.tools.map { "⌀\(Format.mm($0.diameter_mm)) × \(Format.mm($0.reach_mm))" }.joined(separator: "  "))
            }
            if !result.findings.isEmpty {
                Divided()
                ForEach(result.findings) { DFMFindingRow(finding: $0) }
            }
            Text("Bars are computed for display; the verdict is the hub's.")
                .font(Typeface.mono(9.5)).foregroundStyle(Palette.tertiary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .card()
    }
}

struct DFMFindingRow: View {
    let finding: DFMFinding

    var body: some View {
        AlertRow(text: finding.reason, tone: finding.severity == "blocking" ? .critical : .warning,
                 detail: "\(finding.severity == "blocking" ? "" : "Advisory · ")\(finding.kind) · \(finding.location)")
    }
}

private struct OptionsPanel: View {
    let revision: RevisionRecord
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        let options = store.options[revision.id]
        Panel("Options", subtitle: "Estimated effects of changes. No CAD is edited and feasibility is not guaranteed.", accessory: {
            CommandButton("Estimate options", systemImage: "wand.and.stars", key: "options:\(revision.id)") { Task { await store.proposeOptions(revision.id) } }
                .buttonStyle(GhostButtonStyle())
        }) {
            if let options {
                if options.isEmpty {
                    Text("No blocking findings to address.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                } else {
                    VStack(spacing: 10) {
                        ForEach(options) { OptionRow(option: $0, revision: revision) }
                    }
                }
            } else {
                Text("Estimate options to see changes that would clear the findings, with their cost effects.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
        }
    }
}

private struct OptionRow: View {
    let option: DesignOption
    let revision: RevisionRecord
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 6) {
                    MonoLabel(option.changeKind)
                    MonoLabel("· \(option.afterProfile ?? option.profile)")
                }
                Text(option.reason).font(Typeface.ui(12.5, .medium)).foregroundStyle(Palette.text)
                ForEach(option.estimateLimits, id: \.self) { limit in
                    Text(limit).font(Typeface.caption).foregroundStyle(Palette.tertiary)
                }
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 4) {
                if let total = option.after?.total {
                    MonoLabel("Estimate ex GST")
                    Text(Amount.dollars(total.exGST)).font(Typeface.ui(16, .semibold)).foregroundStyle(Palette.text)
                    Text("\(Amount.dollars(total.inclGST)) incl GST").font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary)
                }
                if let before = option.before?.total, let after = option.after?.total {
                    let delta = after.exGST - before.exGST
                    let deltaIncl = after.inclGST - before.inclGST
                    Text("\(delta >= 0 ? "+" : "−")\(Amount.dollars(abs(delta))) ex · \(deltaIncl >= 0 ? "+" : "−")\(Amount.dollars(abs(deltaIncl))) incl vs now")
                        .font(Typeface.mono(10.5)).foregroundStyle(delta > 0 ? Palette.warning : Palette.positive)
                }
                if let material = option.proposedMaterial {
                    if store.state.isLatest(revision) {
                        Button("Create revision in \(material)") {
                            Task { await store.revise(revision, material: material, quantity: revision.quantity) }
                        }
                        .buttonStyle(PrimaryButtonStyle())
                        .disabled(store.isBusy("revise:\(revision.id)"))
                        .padding(.top, 4)
                    } else {
                        // A revision made from an older one would drop the later revisions' changes.
                        Text("Switch to the latest revision to create one in \(material).")
                            .font(Typeface.caption).foregroundStyle(Palette.tertiary).multilineTextAlignment(.trailing)
                            .fixedSize(horizontal: false, vertical: true).padding(.top, 4)
                    }
                }
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.hairline))
    }
}

// MARK: - Quote

struct QuoteStep: View {
    let part: PartRecord
    let revision: RevisionRecord
    let go: (PartStep) -> Void
    @EnvironmentObject private var store: WorkspaceStore
    @State private var quantity = ""
    /// The refusal of the last "Price this job" on this revision, shown beside the button.
    @State private var refusal: Banner?

    private var checklist: [(String, Bool, PartStep?)] {
        let state = store.state
        return [
            ("Latest revision of the part", part.revisions.last == revision.id, nil),
            ("No requirement stops a quote", state.requirements(for: part.id).isEmpty
                || (store.requirementsVerdict(for: revision.id)?.allowsQuote == true && store.staleRequirements(revision) == nil),
             .requirements),
            ("Latest manufacturability check passed", state.latestEvidence("dfm.check", for: revision.id)?.passed == true
                && store.staleManufacturability(revision) == nil, .manufacture),
            ("No open questions", state.questions(for: part.id).allSatisfy { $0.answer != nil }, .requirements),
            ("Price book declared", store.priceBook != nil, nil)
        ]
    }

    var body: some View {
        let quotes = store.state.quotes.filter { $0.revision == revision.id }
        VStack(alignment: .leading, spacing: Metric.gutter) {
            HStack(alignment: .top, spacing: Metric.gutter) {
                readiness.frame(maxWidth: .infinity)
                request.frame(width: 320)
            }
            if let latest = quotes.first {
                QuoteCard(quote: latest, answer: store.quoteAnswers[latest.id])
            }
            if quotes.count > 1 {
                Panel("Earlier quotes on this revision") {
                    ForEach(quotes.dropFirst()) { quote in
                        QuoteLine(quote: quote, answer: store.quoteAnswers[quote.id])
                    }
                }
            }
        }
        // The quantity belongs to the revision shown: another revision starts from its own.
        .onAppear(perform: loadQuantity)
        .onChange(of: revision.id) { _ in loadQuantity(); refusal = nil }
        .onChange(of: quantity) { store.keptQuantities[revision.id] = $0 }
    }

    private var readiness: some View {
        Panel("Ready to quote?", subtitle: "These show the latest run of each check. The hub checks them again when the job is priced, and refuses if one is out of date.") {
            VStack(spacing: 8) {
                ForEach(checklist, id: \.0) { item in
                    HStack(spacing: 10) {
                        Image(systemName: item.1 ? "checkmark.circle.fill" : "circle.dashed")
                            .foregroundStyle(item.1 ? Palette.positive : Palette.tertiary)
                        Text(item.0).font(Typeface.caption).foregroundStyle(item.1 ? Palette.text : Palette.secondary)
                        Spacer()
                        if !item.1, let step = item.2 {
                            Button("Go") { go(step) }.buttonStyle(GhostButtonStyle(compact: true))
                        } else if !item.1, item.0.hasPrefix("Price") {
                            Button("Open Shop") { store.route = .shop }.buttonStyle(GhostButtonStyle(compact: true))
                        }
                    }
                }
            }
        }
    }

    private var request: some View {
        Panel("Request a quote") {
            VStack(alignment: .leading, spacing: 12) {
                LabeledField(label: "Quantity") {
                    HStack(spacing: 6) {
                        IconButton(systemImage: "minus", label: "Fewer") { step(-1) }
                        TextField("10", text: $quantity).fieldStyle().font(Typeface.mono(13)).multilineTextAlignment(.center)
                        IconButton(systemImage: "plus", label: "More") { step(1) }
                    }
                }
                Button {
                    refusal = nil
                    Task {
                        let revisionID = revision.id
                        let priced = await store.requestQuote(revisionID, quantity: Format.wholeCount(quantity))
                        if !priced, revisionID == revision.id { refusal = store.failureBanner }
                    }
                } label: {
                    BusyLabel(title: "Price this job", systemImage: "dollarsign.circle", busy: store.isBusy("quote:\(revision.id)")).frame(maxWidth: .infinity)
                }
                .buttonStyle(AccentButtonStyle())
                .disabled((Format.wholeCount(quantity) ?? 0) <= 0 || store.isBusy("quote:\(revision.id)"))
                if (Format.wholeCount(quantity) ?? 0) <= 0 {
                    Text("The quantity must be a whole number above zero, in digits only, such as 10.")
                        .font(Typeface.caption).foregroundStyle(Palette.warning).fixedSize(horizontal: false, vertical: true)
                }
                SheetFailure(banner: refusal)
                Text("NZD, from the shop's declared rates. A quote is void once a newer revision exists.")
                    .font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func loadQuantity() {
        quantity = store.keptQuantities[revision.id] ?? revision.quantity.map(String.init) ?? ""
    }

    private func step(_ delta: Int) {
        let current = Format.wholeCount(quantity) ?? 0
        let (next, overflow) = current.addingReportingOverflow(delta)
        quantity = String(overflow || next > Int(UInt32.max) ? max(1, current) : max(1, next))
    }
}

struct QuoteCard: View {
    let quote: QuoteRecord
    /// What the hub said of it when last asked; nil until it has been.
    let answer: QuoteAnswer?
    var compact = false
    @Environment(\.accent) private var accent

    var body: some View {
        let header = compact ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            : AnyLayout(HStackLayout(alignment: .top))
        let footer = compact ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
            : AnyLayout(HStackLayout())
        return VStack(alignment: .leading, spacing: compact ? 8 : 18) {
            header {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        MonoLabel("Quote · \(Format.short(quote.id))")
                        QuoteStatusPill(answer: answer)
                    }
                    if let total = quote.price?.total {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(Amount.dollars(total.exGST)).font(.system(size: compact ? 24 : 40, weight: .medium)).tracking(-1)
                                .foregroundStyle(Palette.text).monospacedDigit()
                                .lineLimit(1).minimumScaleFactor(0.5)
                            Text("ex GST").font(Typeface.ui(13, .medium)).foregroundStyle(Palette.secondary)
                        }
                        Text("\(Amount.dollars(total.inclGST)) incl GST  ·  GST \(Amount.dollars(total.gst))")
                            .font(Typeface.mono(11.5)).foregroundStyle(Palette.secondary)
                    }
                }
                if !compact { Spacer() }
                VStack(alignment: .trailing, spacing: 6) {
                    KeyValueRow(key: "Machine", value: quote.profileName)
                    KeyValueRow(key: "Quantity", value: quote.price.map { "\($0.quantity)" } ?? "—")
                    if let minutes = quote.price?.machiningMinutesPerPart {
                        KeyValueRow(key: "Machining / part", value: "\(minutes.formatted(.number.precision(.fractionLength(1)))) min")
                    }
                    if let lead = quote.leadTime {
                        KeyValueRow(key: "Service", value: lead.text)
                        if let ships = answer?.shipText { KeyValueRow(key: "Ships about", value: ships) }
                    }
                    if let expires = quote.expiresAt {
                        KeyValueRow(key: "Valid until", value: expires.formatted(date: .abbreviated, time: .shortened))
                    }
                }
                .frame(width: compact ? nil : 260)
                .frame(maxWidth: compact ? .infinity : nil, alignment: .leading)
            }
            if let answer, answer.standing == .requote {
                AlertRow(text: answer.findings.first ?? "This quote cannot be ordered.", tone: .warning, detail: answer.nextActions.first)
            }
            if let price = quote.price { breakdown(price) }
            if !quote.assumptions.isEmpty {
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(quote.assumptions, id: \.self) { Text("• \($0)").font(Typeface.caption).foregroundStyle(Palette.secondary) }
                    }
                    .padding(.top, 6)
                } label: {
                    MonoLabel("\(quote.assumptions.count) assumptions", color: Palette.secondary)
                }
            }
            footer {
                Button { copyToPasteboard(summaryText) } label: { Label("Copy summary", systemImage: "doc.on.doc") }
                    .buttonStyle(GhostButtonStyle())
                if !compact { Spacer() }
                DigestLabel(digest: quote.id, length: 16)
            }
        }
        .card(padding: compact ? 0 : 20)
        .overlay(alignment: .topLeading) {
            if !compact { Rectangle().fill(accent).frame(width: 64, height: 2).padding(.leading, 20) }
        }
    }

    private func breakdown(_ price: PriceBreakdown) -> some View {
        VStack(spacing: 0) {
            if !compact {
                HStack {
                    MonoLabel("Line").frame(maxWidth: .infinity, alignment: .leading)
                    MonoLabel("Ex GST").frame(width: 110, alignment: .trailing)
                    MonoLabel("GST").frame(width: 90, alignment: .trailing)
                    MonoLabel("Incl GST").frame(width: 110, alignment: .trailing)
                }
                .padding(.bottom, 8)
            }
            line("Setup", price.setup)
            line("Material", price.material)
            line("Machining", price.machining)
            Divided().padding(.vertical, 4)
            line("Total", price.total, bold: true)
            line("Per part", price.perPart, muted: true)
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Palette.well))
    }

    private func line(_ name: String, _ amount: Amount?, bold: Bool = false, muted: Bool = false) -> some View {
        Group {
            if compact {
                VStack(alignment: .leading, spacing: 3) {
                    Text(name).font(Typeface.ui(12.5, bold ? .semibold : .regular))
                    if let amount {
                        KeyValueRow(key: "Ex GST", value: Amount.dollars(amount.exGST))
                        KeyValueRow(key: "GST", value: Amount.dollars(amount.gst))
                        KeyValueRow(key: "Incl GST", value: Amount.dollars(amount.inclGST))
                    } else {
                        Text("—")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                HStack {
                    Text(name).font(Typeface.ui(12.5, bold ? .semibold : .regular)).frame(maxWidth: .infinity, alignment: .leading)
                    Text(amount.map { Amount.dollars($0.exGST) } ?? "—").frame(width: 110, alignment: .trailing)
                    Text(amount.map { Amount.dollars($0.gst) } ?? "—").frame(width: 90, alignment: .trailing)
                    Text(amount.map { Amount.dollars($0.inclGST) } ?? "—").frame(width: 110, alignment: .trailing)
                }
            }
        }
        .font(Typeface.mono(12, bold ? .semibold : .regular))
        .foregroundStyle(muted ? Palette.secondary : Palette.text)
        .padding(.vertical, 5)
    }

    private var summaryText: String {
        var lines = ["Lightspeed quote \(quote.id)"]
        if let price = quote.price, let total = price.total {
            lines.append("Quantity \(price.quantity) on \(quote.profileName)")
            lines.append("Total \(Amount.dollars(total.exGST)) ex GST, \(Amount.dollars(total.gst)) GST, \(Amount.dollars(total.inclGST)) incl GST")
        }
        if let lead = quote.leadTime {
            lines.append("Service: \(lead.text)" + (answer?.shipText.map { ", ships about \($0)" } ?? ""))
        }
        if let answer { lines.append("Status: \(answer.statusText)") }
        if let expires = quote.expiresAt { lines.append("Valid until \(expires.formatted(date: .long, time: .shortened))") }
        lines.append("Revision \(quote.revision)")
        return lines.joined(separator: "\n")
    }
}

struct QuoteStatusPill: View {
    let answer: QuoteAnswer?

    var body: some View {
        switch answer?.standing {
        case .valid: StatusPill(text: "VALID", tone: .positive)
        case .requote: StatusPill(text: "QUOTE AGAIN", tone: .warning).help(answer?.findings.joined(separator: " ") ?? "")
        case .expired: StatusPill(text: "EXPIRED", tone: .warning)
        case .void: StatusPill(text: "VOID", tone: .critical)
        case .unknown: StatusPill(text: "UNKNOWN", tone: .neutral)
        case nil: StatusPill(text: "CHECKING", tone: .neutral)
        }
    }
}

struct QuoteLine: View {
    let quote: QuoteRecord
    /// What the hub said of it when last asked; nil until it has been.
    let answer: QuoteAnswer?

    var body: some View {
        HStack(spacing: 12) {
            QuoteStatusPill(answer: answer)
            Text(quote.createdAt?.formatted(date: .abbreviated, time: .shortened) ?? "").font(Typeface.mono(11)).foregroundStyle(Palette.secondary)
            if let lead = quote.leadTime {
                Text(lead.text).font(Typeface.caption).foregroundStyle(Palette.text).lineLimit(1)
            }
            Spacer()
            if let total = quote.price?.total {
                Text(Amount.dollars(total.exGST)).font(Typeface.mono(12, .semibold)).foregroundStyle(Palette.text)
                Text("\(Amount.dollars(total.inclGST)) incl").font(Typeface.mono(11)).foregroundStyle(Palette.secondary)
            }
            DigestLabel(digest: quote.id)
        }
        .padding(.vertical, 4)
    }
}
