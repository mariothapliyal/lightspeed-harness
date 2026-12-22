import AppKit
import SwiftUI
import UniformTypeIdentifiers

enum PartStep: Int, CaseIterable, Identifiable {
    case inspect, requirements, manufacture, quote

    var id: Int { rawValue }

    var title: String {
        switch self {
        case .inspect: "Inspect"
        case .requirements: "Requirements"
        case .manufacture: "Manufacturability"
        case .quote: "Quote"
        }
    }
}

enum StepState {
    case pending, passed, failed, running
    /// It ran, and something it rested on has changed since.
    case stale

    var tone: Tone {
        switch self {
        case .pending: .neutral
        case .passed: .positive
        case .failed, .stale: .warning
        case .running: .accent
        }
    }
}

struct PartPage: View {
    let partID: String
    @EnvironmentObject private var store: WorkspaceStore
    @State private var step: PartStep = .inspect
    @State private var selectedFeature: String?
    @State private var hoveredFeature: String?

    var body: some View {
        if let part = store.state.part(partID) {
            if let revision = store.revision(for: part) {
                content(part: part, revision: revision)
            } else {
                EmptyState(icon: "cube", title: "No revisions yet", message: "Import a file to create the first revision of \(part.name).") {
                    Button("Import file…") { store.importRequest = ImportRequest(existingPart: part.id) }
                        .buttonStyle(AccentButtonStyle())
                }
            }
        } else if store.loaded {
            EmptyState(icon: "questionmark.folder", title: "Part not found", message: "It may belong to another workspace.") {
                Button("Back to parts") { store.route = .parts }.buttonStyle(GhostButtonStyle())
            }
        } else {
            Spinner(size: 18).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func content(part: PartRecord, revision: RevisionRecord) -> some View {
        let inspection = store.inspection(for: revision.id)
        return ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                PartHeader(part: part, revision: revision, inspection: inspection)
                StepBar(step: $step, states: stepStates(part: part, revision: revision),
                        subtitles: stepSubtitles(part: part, revision: revision))
                HStack(alignment: .top, spacing: Metric.gutter) {
                    VStack(alignment: .leading, spacing: Metric.gutter) {
                        DrawingViewport(
                            drawing: store.drawing(for: revision),
                            inspection: inspection,
                            placeholder: inspectionPlaceholder(revision),
                            isWorking: store.isRendering(revision) || store.isBusy("inspect:\(revision.id)"),
                            selectedFeature: $selectedFeature,
                            hoveredFeature: hoveredFeature
                        )
                        .frame(height: 470)
                        stepContent(part: part, revision: revision, inspection: inspection)
                            .id(step)
                            .transition(.opacity)
                    }
                    .frame(maxWidth: .infinity)
                    PartRail(part: part, revision: revision, inspection: inspection, selectedFeature: $selectedFeature)
                        .frame(width: Metric.railWidth)
                }
            }
            .padding(24)
            .frame(maxWidth: 1480, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .animation(.easeOut(duration: 0.16), value: step)
        // The step left last time on this revision comes back (after a theme change too); a
        // revision opened fresh starts at the first step that has not passed.
        .onAppear {
            step = store.keptSteps[revision.id] ?? suggestedStep(part: part, revision: revision)
            // Kept at once, not only after a change, so a theme change reopens on the step shown.
            store.keptSteps[revision.id] = step
        }
        .onChange(of: step) { store.keptSteps[revision.id] = $0 }
        // Another revision shown from the menu keeps the step on screen.
        .onChange(of: revision.id) { newID in
            if store.keptSteps[newID] == nil { store.keptSteps[newID] = step }
        }
    }

    @ViewBuilder
    private func stepContent(part: PartRecord, revision: RevisionRecord, inspection: InspectionReport?) -> some View {
        switch step {
        case .inspect:
            InspectStep(revision: revision, inspection: inspection, selectedFeature: $selectedFeature, hoveredFeature: $hoveredFeature)
        case .requirements:
            RequirementsStep(part: part, revision: revision, inspection: inspection) { step = .manufacture }
        case .manufacture:
            ManufactureStep(part: part, revision: revision, inspection: inspection) { step = .quote }
        case .quote:
            QuoteStep(part: part, revision: revision) { next in step = next }
        }
    }

    private func inspectionPlaceholder(_ revision: RevisionRecord) -> String {
        guard let evidence = store.state.latestEvidence("geometry.inspect", for: revision.id) else {
            return "Inspect this revision to draw it"
        }
        return evidence.passed ? "No drawing yet" : "The inspection did not pass, so there is nothing to draw"
    }

    private func stepStates(part: PartRecord, revision: RevisionRecord) -> [PartStep: StepState] {
        let state = store.state
        func evidenceState(_ check: String, busyKey: String, stale: String? = nil) -> StepState {
            if store.isBusy(busyKey) { return .running }
            guard let evidence = state.latestEvidence(check, for: revision.id) else { return .pending }
            if stale != nil { return .stale }
            return evidence.passed ? .passed : .failed
        }
        var requirements = evidenceState("requirements.check", busyKey: "requirements-check:\(revision.id)",
                                         stale: store.staleRequirements(revision))
        // What the hub cannot check stops nothing.
        if requirements == .failed, store.requirementsVerdict(for: revision.id)?.allowsQuote == true { requirements = .passed }
        var quote: StepState = .pending
        if store.isBusy("quote:\(revision.id)") {
            quote = .running
        } else if state.quotes.contains(where: { $0.revision == revision.id && store.quoteAnswers[$0.id]?.standing == .valid }) {
            quote = .passed
        }
        return [
            .inspect: evidenceState("geometry.inspect", busyKey: "inspect:\(revision.id)"),
            .requirements: requirements,
            .manufacture: evidenceState("dfm.check", busyKey: "dfm:\(revision.id)", stale: store.staleManufacturability(revision)),
            .quote: quote
        ]
    }

    private func stepSubtitles(part: PartRecord, revision: RevisionRecord) -> [PartStep: String] {
        let state = store.state
        func line(_ check: String, pass: String, fail: String, stale: String? = nil) -> String {
            guard let evidence = state.latestEvidence(check, for: revision.id) else { return "Not run" }
            return "\(stale != nil ? "Check again" : evidence.passed ? pass : fail) · \(Format.short(evidence.id))"
        }
        var quote = "Not requested"
        if let latest = state.quotes.first(where: { $0.revision == revision.id }) {
            let status = store.quoteAnswers[latest.id].map(\.standing.label) ?? "Checking"
            quote = "\(status) · \(Format.short(latest.id))"
        }
        return [
            .inspect: line("geometry.inspect", pass: "Passed", fail: "Did not pass"),
            .requirements: line("requirements.check", pass: "Met",
                                fail: store.requirementsVerdict(for: revision.id)?.allowsQuote == true ? "Not all checked" : "Not met",
                                stale: store.staleRequirements(revision)),
            .manufacture: line("dfm.check", pass: "Capable", fail: "Blocked", stale: store.staleManufacturability(revision)),
            .quote: quote
        ]
    }

    private func suggestedStep(part: PartRecord, revision: RevisionRecord) -> PartStep {
        let states = stepStates(part: part, revision: revision)
        for candidate in PartStep.allCases where states[candidate] != .passed {
            return candidate
        }
        return .quote
    }
}

// MARK: - Header

private struct PartHeader: View {
    let part: PartRecord
    let revision: RevisionRecord
    let inspection: InspectionReport?
    @EnvironmentObject private var store: WorkspaceStore
    @State private var meshPrompt = false

    private var revisionNumber: Int { (part.revisions.firstIndex(of: revision.id) ?? 0) + 1 }
    private var isLatest: Bool { part.revisions.last == revision.id }

    var body: some View {
        HStack(alignment: .bottom, spacing: 14) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    Text(part.name).font(Typeface.display).tracking(-0.6).foregroundStyle(Palette.text)
                    StatusPill(text: store.status(of: part).title.uppercased(), tone: store.status(of: part).tone)
                }
                HStack(spacing: 10) {
                    MonoLabel(part.id)
                    dot
                    MonoLabel("Rev \(revisionNumber) of \(part.revisions.count)")
                    dot
                    MonoLabel(revision.material ?? "No material")
                    dot
                    MonoLabel(revision.quantity.map { "Qty \($0)" } ?? "No quantity")
                    if let size = inspection?.size, size.count == 3 {
                        dot
                        MonoLabel(size.map { Format.mm($0) }.joined(separator: " × ") + " mm")
                    }
                }
            }
            Spacer()
            revisionMenu
            // "Re-inspect" once an inspection is recorded, passed or not.
            let inspected = store.state.latestEvidence("geometry.inspect", for: revision.id) != nil
            CommandButton(inspected ? "Re-inspect" : "Inspect", systemImage: "viewfinder", key: "inspect:\(revision.id)") { Task { await store.inspect(revision.id) } }
                .buttonStyle(GhostButtonStyle())
            Menu {
                Button("Add a revision from a new file…") { store.importRequest = ImportRequest(existingPart: part.id) }
                if isLatest {
                    Button("Cross-check with an STL export…") { meshPrompt = true }
                } else {
                    Button("Cross-check: switch to the latest revision first") {}.disabled(true)
                }
                Divider()
                Button("Reveal stored geometry in Finder") { revealGeometry() }
                Button("Copy revision identifier") { copyToPasteboard(revision.id) }
                Button("Copy part identifier") { copyToPasteboard(part.id) }
            } label: {
                Image(systemName: "ellipsis").font(.system(size: 12, weight: .semibold)).frame(width: 26, height: 22)
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
            .padding(.horizontal, 4)
            .padding(.vertical, 3)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Palette.raised))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.hairline))
            .hoverWash()
            .help("More actions")
            .accessibilityLabel("More actions")
        }
        .sheet(isPresented: $meshPrompt) {
            CrossCheckSheet(revision: revision).environmentObject(store)
        }
    }

    private var dot: some View { Circle().fill(Palette.tertiary).frame(width: 3, height: 3) }

    private var revisionMenu: some View {
        RevisionMenu(revisions: part.revisions, shown: revision.id, number: revisionNumber, isLatest: isLatest) {
            store.selectedRevision[part.id] = $0
        }
        .help(isLatest ? "Latest revision" : "An older revision; quotes need the latest")
        .accessibilityLabel("Revision")
    }

    private func revealGeometry() {
        guard let geometry = revision.artifacts["geometry"] else { return }
        NSWorkspace.shared.activateFileViewerSelecting([store.artifactURL(geometry)])
    }
}

// MARK: - Step bar

private struct StepBar: View {
    @Binding var step: PartStep
    let states: [PartStep: StepState]
    let subtitles: [PartStep: String]
    private let spec = ThemeSpec.current

    var body: some View {
        switch spec.steps {
        case .rail: rail
        case .strip: strip
        case .pipeline: pipeline
        case .tabs: tabs
        }
    }

    // Studio: a progress rule with evidence beneath each step.
    private var rail: some View {
        HStack(alignment: .top, spacing: 0) {
            ForEach(PartStep.allCases) { item in
                let selected = item == step
                Button { step = item } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Rectangle().fill(selected ? Palette.accent : (states[item] == .passed ? Palette.text : Palette.hairlineStrong))
                            .frame(height: 2)
                        HStack(spacing: 8) {
                            icon(item, selected: selected)
                            Text(item.title).font(Typeface.ui(13, .semibold))
                                .foregroundStyle(selected ? Palette.accent : Palette.text)
                        }
                        .padding(.top, 8)
                        Text(subtitles[item] ?? "").font(Typeface.mono(11)).foregroundStyle(Palette.secondary)
                            .padding(.leading, 26)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.bottom, 6)
                    .contentShape(Rectangle())
                    .rowHover(radius: 6, enabled: !selected)
                }
                .buttonStyle(.plain)
                .help("\(item.title): \(subtitles[item] ?? "")")
                .accessibilityLabel("Step \(item.rawValue + 1), \(item.title), \(subtitles[item] ?? "")")
            }
        }
    }

    // Drawing sheet: boxed segments like a sheet index.
    private var strip: some View {
        HStack(spacing: 0) {
            ForEach(PartStep.allCases) { item in
                let selected = item == step
                Button { step = item } label: {
                    HStack(spacing: 10) {
                        Text(String(format: "%02d", item.rawValue + 1)).font(Typeface.mono(12, .semibold))
                        Text(item.title).font(Typeface.ui(12.5))
                        Spacer()
                        Text((subtitles[item] ?? "").split(separator: "·").first.map { String($0).uppercased() } ?? "")
                            .font(Typeface.mono(10.5))
                    }
                    .foregroundStyle(selected ? Palette.onPrimary : Palette.text)
                    .padding(.horizontal, 14).padding(.vertical, 10)
                    .background(selected ? Palette.primary : Palette.card)
                    .rowHover(radius: 0, enabled: !selected)
                    .overlay(alignment: .trailing) { Rectangle().fill(Palette.text).frame(width: 1) }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .overlay(Rectangle().strokeBorder(Palette.text, lineWidth: 1))
    }

    // Watch station: monospaced pipeline cells.
    private var pipeline: some View {
        HStack(spacing: 4) {
            ForEach(PartStep.allCases) { item in
                let selected = item == step
                Button { step = item } label: {
                    VStack(alignment: .leading, spacing: 3) {
                        Text("\(String(format: "%02d", item.rawValue + 1)) \(item.title.uppercased())").font(Typeface.mono(11.5, .medium))
                        Text((subtitles[item] ?? "").uppercased()).font(Typeface.mono(10)).opacity(0.75)
                    }
                    .foregroundStyle(selected ? Palette.onAccent : Palette.text)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 10).padding(.vertical, 8)
                    .background(selected ? Palette.accent : Palette.card)
                    .rowHover(radius: 0, enabled: !selected)
                    .overlay(Rectangle().strokeBorder(selected ? Palette.accent : Palette.hairlineStrong))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
    }

    // Other themes: pill tabs.
    private var tabs: some View {
        HStack(spacing: 6) {
            ForEach(PartStep.allCases) { item in
                let selected = item == step
                Button { step = item } label: {
                    HStack(spacing: 8) {
                        icon(item, selected: selected)
                        Text(item.title).font(Typeface.ui(12.5, selected ? .semibold : .medium))
                            .foregroundStyle(selected ? Palette.text : Palette.secondary)
                    }
                    .padding(.leading, 6).padding(.trailing, 12).padding(.vertical, 6)
                    .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(selected ? Palette.raised : .clear))
                    .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).strokeBorder(selected ? Palette.hairlineStrong : .clear))
                    .rowHover(radius: Metric.smallRadius, enabled: !selected)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Step \(item.rawValue + 1), \(item.title)")
            }
            Spacer()
        }
        .padding(5)
        .card(padding: 0)
    }

    @ViewBuilder private func icon(_ item: PartStep, selected: Bool) -> some View {
        let state = states[item] ?? .pending
        ZStack {
            switch state {
            case .passed:
                Circle().fill(selected ? Palette.accent : Palette.inverse).frame(width: 18, height: 18)
                Image(systemName: "checkmark").font(.system(size: 8.5, weight: .bold))
                    .foregroundStyle(selected ? Palette.onAccent : Palette.onInverse)
            case .failed, .stale:
                Circle().fill(Palette.warning).frame(width: 18, height: 18)
                Image(systemName: "exclamationmark").font(.system(size: 8.5, weight: .bold)).foregroundStyle(Palette.canvas)
            case .running:
                Spinner(size: 12)
            case .pending:
                Circle().strokeBorder(selected ? Palette.accent : Palette.hairlineStrong, lineWidth: 1.4).frame(width: 18, height: 18)
                Text("\(item.rawValue + 1)").font(Typeface.mono(9.5, .bold)).foregroundStyle(selected ? Palette.accent : Palette.secondary)
            }
        }
        .frame(width: 18, height: 18)
    }
}

// MARK: - Right rail

private struct PartRail: View {
    let part: PartRecord
    let revision: RevisionRecord
    let inspection: InspectionReport?
    @Binding var selectedFeature: String?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        VStack(spacing: Metric.gutter) {
            summary
            QuoteSummaryCard(revision: revision)
            MachineFitCard(revision: revision, inspection: inspection)
            alerts
            evidenceTrail
        }
    }

    private var summary: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                MonoLabel("Part · \(part.id)")
                Spacer()
                MonoLabel(Format.short(revision.id), color: Palette.secondary)
            }
            Text(headline).font(Typeface.ui(16, .semibold)).foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
            Text(subline).font(Typeface.caption).foregroundStyle(Palette.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 0) {
                railFigure("Volume", inspection?.volume.map { compact($0 / 1000) } ?? "—", "cm³")
                railFigure("Area", inspection?.area.map { compact($0 / 100) } ?? "—", "cm²")
                railFigure("Features", inspection.map { "\($0.features.count)" } ?? "—", nil)
            }
        }
        .card()
    }

    private func railFigure(_ label: String, _ value: String, _ unit: String?) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            MonoLabel(label)
            Figure(value: value, unit: unit, size: 20)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func compact(_ value: Double) -> String {
        value.formatted(.number.precision(.significantDigits(1...4)))
    }

    private var headline: String {
        guard let evidence = store.state.latestEvidence("geometry.inspect", for: revision.id) else {
            return "Not inspected yet"
        }
        if !evidence.passed { return "The geometry did not pass inspection" }
        if store.state.latestEvidence("dfm.check", for: revision.id)?.passed == false { return "No declared machine can make it yet" }
        if store.state.quotes(for: part).contains(where: { $0.revision == revision.id && store.quoteAnswers[$0.id]?.standing == .valid }) {
            return "Quoted and ready"
        }
        return "Inspected and measured"
    }

    private var subline: String {
        let checks = store.state.latestEvidence(for: revision.id)
        let passed = checks.filter(\.passed).count
        return checks.isEmpty ? "Run the steps on the left to build its evidence." : "\(passed) of \(checks.count) checks pass on this revision, by their latest run."
    }

    /// What needs attention: open questions, unconfirmed requirements and the findings of
    /// the latest run of each check. A superseded run's findings are not repeated.
    private var findings: [(String, Tone, String)] {
        var result: [(String, Tone, String)] = []
        for evidence in store.state.latestEvidence(for: revision.id) {
            let tone: Tone = store.needsAttention(evidence) ? .warning : .neutral
            for finding in evidence.findings {
                result.append((finding, tone, evidence.checkTitle))
            }
        }
        let open = store.state.questions(for: part.id).filter { $0.answer == nil }
        result.insert(contentsOf: open.map { ("Open question: \($0.text)", Tone.warning, "Requirements") }, at: 0)
        let unconfirmed = store.state.requirements(for: part.id).filter { !$0.isConfirmed }.count
        if unconfirmed > 0 {
            result.insert(("\(unconfirmed) requirement\(unconfirmed == 1 ? "" : "s") waiting for a person to confirm", .warning, "Requirements"), at: 0)
        }
        var seen = Set<String>()
        return result.filter { seen.insert($0.0).inserted }
    }

    private var alerts: some View {
        let findings = findings
        return Panel("Alerts", accessory: {
            let count = findings.filter { $0.1 != .neutral }.count
            MonoLabel(count == 0 ? "Clear" : "\(count) open", color: count == 0 ? Palette.positive : Palette.warning)
        }) {
            if findings.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark.seal").foregroundStyle(Palette.positive)
                    Text("Nothing needs your attention.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
            } else {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(Array(findings.prefix(8).enumerated()), id: \.offset) { _, item in
                        AlertRow(text: item.0, tone: item.1 == .neutral ? .accent : item.1, detail: item.2)
                    }
                    if findings.count > 8 {
                        Text("and \(findings.count - 8) more").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                    }
                }
            }
        }
    }

    private var evidenceTrail: some View {
        Panel("Evidence", subtitle: "Every check is recorded in the log with its inputs.") {
            let records = store.state.evidence(for: revision.id)
            if records.isEmpty {
                Text("No evidence yet.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(records.prefix(8).enumerated()), id: \.element.id) { index, record in
                        HStack(alignment: .top, spacing: 10) {
                            VStack(spacing: 0) {
                                Circle().fill(record.passed ? Palette.positive : Palette.warning).frame(width: 7, height: 7).padding(.top, 4)
                                Rectangle()
                                    .fill(index < min(records.count, 8) - 1 ? Palette.hairlineStrong : .clear)
                                    .frame(width: 1, height: 34)
                            }
                            .frame(width: 8)
                            VStack(alignment: .leading, spacing: 3) {
                                Text(record.checkTitle).font(Typeface.ui(12, .medium)).foregroundStyle(Palette.text)
                                HStack(spacing: 6) {
                                    MonoLabel(record.passed ? "Passed" : "Did not pass", color: record.passed ? Palette.positive : Palette.warning)
                                    DigestLabel(digest: record.id)
                                }
                            }
                            .padding(.bottom, 12)
                            Spacer(minLength: 0)
                        }
                    }
                }
            }
        }
    }
}

// MARK: - Cross-check sheet

private struct CrossCheckSheet: View {
    let revision: RevisionRecord
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var file: URL?
    @State private var unit: STLUnit?

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text("Cross-check with a mesh").font(Typeface.title).foregroundStyle(Palette.text)
            Text("Adds an STL export of the same part to a new revision and measures it by a second method. The harness compares volume, area and box between the two.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                Text(file?.lastPathComponent ?? "No file chosen").font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                Spacer()
                Button("Choose STL…", action: choose).buttonStyle(GhostButtonStyle())
            }
            .card(padding: 12, fill: Palette.well)
            LabeledField(label: "STL export unit · required") {
                STLUnitPicker(selection: $unit)
            }
            SheetActions(title: "Cross-check", systemImage: "arrow.triangle.2.circlepath", enabled: file != nil && unit != nil) {
                guard let file, let unit else { return false }
                return await store.crossCheck(revision, mesh: file, unit: unit)
            }
        }
        .padding(24)
        .frame(width: 480)
        .background(Palette.card)
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "stl")].compactMap { $0 }
        if panel.runModal() == .OK { file = panel.url }
    }
}
