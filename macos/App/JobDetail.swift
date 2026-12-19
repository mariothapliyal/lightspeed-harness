import SwiftUI

// One job: its declaration, the pipeline results the hub recorded for it, the tool check, the
// release gate, the setup sheet and its history. Run starts the engine on the hub with a client of
// its own, so Stop ends only that run. Every word and number shown is the hub's, and every action
// is offered from the hub's `allowed` list.

enum JobTab: String, Hashable { case declaration, run, toolpath, tools, gate, sheet, history }

struct JobPage: View {
    let jobID: String
    @EnvironmentObject private var store: WorkspaceStore
    @State private var version: String?
    @State private var chosenResult: String?
    @State private var tab = JobTab.run
    @State private var sheet: JobSheet?
    @State private var editor: JobEditorStart?
    /// The move the Toolpath tab marks, kept while the job page is open with the result it was made on;
    /// the tab and "Show on toolpath" on the Run tab set it. Another result shown marks nothing.
    @State private var toolpathMark: KeptToolpathMark?

    var body: some View {
        let answer = store.jobAnswer(jobID, version: version)
        let declaration = answer.flatMap { $0["ok"]?.bool == true ? JobDeclaration(metadata: $0["metadata"] ?? .null) : nil }
        let resultID = shownResult(declaration)
        let result = resultID.flatMap { store.jobResultAnswer($0) }.flatMap {
            $0["ok"]?.bool == true ? JobResult(metadata: $0["metadata"] ?? .null) : nil
        }
        PageScaffold(title: jobID, subtitle: subtitle(declaration)) {
            actions(declaration: declaration, result: result)
        } content: {
            HubAnswer(answer: answer) { metadata in
                let shown = declaration ?? JobDeclaration(metadata: metadata)
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    if let run = store.jobRun(jobID) { RunningStrip(jobID: jobID, run: run) }
                    pickers(shown, resultID: resultID)
                    Segmented(options: [(JobTab.declaration, "DECLARATION"), (.run, "RUN"), (.toolpath, "TOOLPATH"), (.tools, "TOOLS"),
                                         (.gate, "GATE"), (.sheet, "SETUP SHEET"), (.history, "HISTORY")],
                              selection: $tab)
                    switch tab {
                    case .declaration: JobDeclarationTab(declaration: shown)
                    case .run: JobRunTab(resultID: resultID, declaration: shown, sheet: $sheet) { finding in
                        toolpathMark = resultID.map { KeptToolpathMark(result: $0, mark: .finding(finding.id)) }
                        tab = .toolpath
                    }
                    case .toolpath: JobToolpathTab(resultID: resultID, mark: toolpathMark(on: resultID))
                    case .tools: JobToolsTab(resultID: resultID, declaration: shown)
                    case .gate: JobGateTab(resultID: resultID, sheet: $sheet, tab: $tab)
                    case .sheet: JobSetupSheetTab(resultID: resultID)
                    case .history: JobHistoryTab(declaration: shown, result: result, chosen: $chosenResult, tab: $tab)
                    }
                }
            }
        }
        .sheet(item: $sheet) { sheet in JobSheetView(sheet: sheet).environmentObject(store) }
        .sheet(item: $editor) { start in
            // Once recorded, the page shows the latest version: the one just recorded.
            JobEditorSheet(start: start, onRecorded: {
                version = nil
                chosenResult = nil
            })
            .environmentObject(store)
        }
        .onAppear {
            // Opened by the launch option: its tab and sheet, once.
            if let launched = store.takeLaunchTab(for: .job(jobID)).flatMap(JobTab.init(rawValue:)) { tab = launched }
            switch store.takeLaunchSheet(for: .job(jobID)) {
            case .newJob: editor = .new
            case .newVersion: editor = .version(job: jobID, version: nil)
            case .declareApprovers: sheet = .declareApprovers
            default: break
            }
        }
    }

    /// The kept mark as the Toolpath tab of one result reads and writes it.
    private func toolpathMark(on resultID: String?) -> Binding<ToolpathMark?> {
        Binding(get: { toolpathMark?.mark(on: resultID) },
                set: { mark in toolpathMark = resultID.flatMap { id in mark.map { KeptToolpathMark(result: id, mark: $0) } } })
    }

    private func subtitle(_ declaration: JobDeclaration?) -> String {
        guard let declaration else { return "Machining job" }
        let name = store.state.part(declaration.part)?.name ?? declaration.part
        return "Part \(name) · revision \(Format.short(declaration.revision)) · shop machine \(declaration.machine ?? "none")"
    }

    /// The result the Run and Tools tabs show: the one picked, else the newest of the version shown.
    private func shownResult(_ declaration: JobDeclaration?) -> String? {
        guard let declaration else { return nil }
        if let chosenResult, declaration.results.contains(where: { $0.id == chosenResult && $0.version == declaration.version }) {
            return chosenResult
        }
        return declaration.latestResult?.id
    }

    @ViewBuilder private func actions(declaration: JobDeclaration?, result: JobResult?) -> some View {
        HStack(spacing: 8) {
            Button {
                editor = .version(job: jobID, version: declaration?.version)
            } label: {
                Label("New version…", systemImage: "square.and.pencil")
            }
            .buttonStyle(GhostButtonStyle())
            .help("Open the version shown in the editor, change it and record the next version")
            CommandButton("Import new version…", systemImage: "square.and.arrow.down", key: "jobs") {
                Task { await store.importJob() }
            }
            .buttonStyle(GhostButtonStyle())
            .help("Import a changed job file with the same job id; the hub records it as a new version")
            let recheck = result?.allows("recheck")
            if let result, let recheck {
                Button {
                    Task { await store.recheckJob(jobID, result: result.id) }
                } label: { Label("Recheck", systemImage: "arrow.triangle.2.circlepath") }
                .buttonStyle(GhostButtonStyle())
                .disabled(!recheck.allowed || store.isRunning(jobID))
                .help(recheck.reason ?? "Run the engine again on this result's stored manifest and record whether every digest agrees")
            }
            if let run = store.jobRun(jobID) {
                Button { store.stopJob(jobID) } label: {
                    HStack(spacing: 6) {
                        Spinner(size: 11)
                        Text("Stop")
                        Elapsed(since: run.started).foregroundStyle(Palette.secondary)
                    }
                }
                .buttonStyle(GhostButtonStyle())
                .help("Stop this \(run.kind). The hub records a run only when it finishes.")
                .accessibilityLabel("Stop the \(run.kind)")
            } else {
                let runAllowed = result?.allows("run")
                Button {
                    // The page then shows the result this run records, not one picked earlier.
                    chosenResult = nil
                    Task { await store.runJob(jobID, version: declaration?.version) }
                } label: { Label("Run", systemImage: "play.fill") }
                .buttonStyle(AccentButtonStyle())
                .disabled(declaration == nil || runAllowed?.allowed == false)
                .help(runAllowed?.reason ?? "Run the CAM pipeline on the version shown: compile, plan, verify, post, decode, compare and re-verify")
            }
        }
        // Each button's words on one line, even in the smallest window.
        .lineLimit(1)
        .fixedSize(horizontal: true, vertical: false)
    }

    @ViewBuilder private func pickers(_ declaration: JobDeclaration, resultID: String?) -> some View {
        let results = declaration.results.filter { $0.version == declaration.version }
        HStack(spacing: 14) {
            if declaration.versions.count > 1 {
                Picker("Version", selection: Binding(get: { version ?? declaration.version }, set: { picked in
                    version = declaration.versions.last?.id == picked ? nil : picked
                    chosenResult = nil
                })) {
                    ForEach(Array(declaration.versions.enumerated().reversed()), id: \.element.id) { index, row in
                        Text("Version \(index + 1) · \(Format.short(row.id))\(row.latest ? " · latest" : "")").tag(row.id)
                    }
                }
                .fixedSize()
            } else {
                MonoLabel("Version 1 · \(Format.short(declaration.version))")
            }
            if results.count > 1, let resultID {
                Picker("Result", selection: Binding(get: { resultID }, set: { chosenResult = $0 })) {
                    ForEach(results) { brief in
                        Text("\(ToolText.date(brief.at)) · \(brief.stateText)").tag(brief.id)
                    }
                }
                .fixedSize()
            }
            Spacer()
        }
        .font(Typeface.caption)
    }
}

/// Seconds since a run started, counted while it runs.
private struct Elapsed: View {
    let since: Date

    var body: some View {
        TimelineView(.periodic(from: since, by: 1)) { context in
            let seconds = max(0, Int(context.date.timeIntervalSince(since)))
            Text(String(format: "%d:%02d", seconds / 60, seconds % 60)).font(Typeface.mono(11)).monospacedDigit()
        }
    }
}

/// Says a run is going, for how long, and how to stop it.
private struct RunningStrip: View {
    let jobID: String
    let run: JobRun

    var body: some View {
        HStack(spacing: 10) {
            Spinner(size: 12)
            Text(run.kind == "run" ? "The engine is running this job." : "The engine is rechecking a result.")
                .font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
            Elapsed(since: run.started).foregroundStyle(Palette.secondary)
            Text("The engine gives no progress, only the time so far. Stop ends it; nothing is recorded until it finishes.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).lineLimit(2)
            Spacer()
        }
        .card(padding: 12)
    }
}

// MARK: - Shared table bits

private struct JobTable<Row: Identifiable, Cells: View>: View {
    let columns: [Column]
    let rows: [Row]
    @ViewBuilder var cells: (Row) -> Cells

    var body: some View {
        VStack(spacing: 0) {
            TableHeader(columns: columns)
            Divided()
            ForEach(rows) { row in
                HStack(alignment: .firstTextBaseline, spacing: 12) { cells(row) }
                    .font(Typeface.mono(11.5))
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 14).padding(.vertical, 9)
                if row.id != rows.last?.id { Divided() }
            }
        }
        .card(padding: 0)
    }
}

/// A JSON row with a stable identity, for tables of what the hub sent.
private struct Indexed: Identifiable {
    let id: Int
    let json: JSON

    static func rows(_ items: [JSON]) -> [Indexed] { items.enumerated().map { Indexed(id: $0.offset, json: $0.element) } }
}


// MARK: - Declaration

private struct JobDeclarationTab: View {
    let declaration: JobDeclaration

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            HStack(alignment: .top, spacing: Metric.gutter) {
                Panel("Job") {
                    VStack(spacing: 8) {
                        ForEach(declaration.header.indices, id: \.self) { index in
                            KeyValueRow(key: declaration.header[index].label, value: declaration.header[index].value)
                        }
                    }
                }
                stock
            }
            Panel("Fixtures", subtitle: "Each fixture's box as the job file declares it, in the frame it names") {
                if declaration.fixtures.isEmpty {
                    Text("The job declares no fixtures.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                } else {
                    JobTable(columns: [Column(title: "Record"), Column(title: "Frame", width: 110), Column(title: "Min corner, mm", width: 150),
                                       Column(title: "Max corner, mm", width: 150), Column(title: "Stock contact", width: 100, alignment: .trailing)],
                             rows: Indexed.rows(declaration.fixtures)) { row in
                        Text(row.json["record_id"]?.string ?? "—").frame(maxWidth: .infinity, alignment: .leading)
                        Text(JobText.of(row.json["frame"])).frame(width: 110, alignment: .leading)
                        Text(JobText.numbers(row.json["min_mm"])).frame(width: 150, alignment: .leading)
                        Text(JobText.numbers(row.json["max_mm"])).frame(width: 150, alignment: .leading)
                        Text(JobText.of(row.json["allow_stock_contact"])).frame(width: 100, alignment: .trailing)
                    }
                }
            }
            Panel("Tools", subtitle: "Library tools come from the shop's tool library; typed tools are declared in the job file alone") {
                JobTable(columns: [Column(title: "Station", width: 58), Column(title: "Tool"), Column(title: "Source", width: 70),
                                   Column(title: "Diameter", width: 80, alignment: .trailing), Column(title: "Flutes", width: 50, alignment: .trailing),
                                   Column(title: "Cutting length", width: 100, alignment: .trailing),
                                   Column(title: "Gauge length", width: 110, alignment: .trailing),
                                   Column(title: "Measured", width: 90, alignment: .trailing)],
                         rows: Indexed.rows(declaration.tools)) { row in
                    Text(row.json["station"]?.int.map { "T\($0)" } ?? "—").font(Typeface.mono(12, .semibold)).frame(width: 58, alignment: .leading)
                    Text(row.json["record_id"]?.string ?? "—").frame(maxWidth: .infinity, alignment: .leading)
                    Text(JobText.of(row.json["source"])).frame(width: 70, alignment: .leading)
                    Text(JobText.of(row.json["diameter"])).frame(width: 80, alignment: .trailing)
                    Text(JobText.of(row.json["flutes"])).frame(width: 50, alignment: .trailing)
                    Text(JobText.of(row.json["cutting_length"])).frame(width: 100, alignment: .trailing)
                    Text(JobText.of(row.json["gauge_length"])).frame(width: 110, alignment: .trailing)
                    Text(JobText.of(row.json["measured_gauge_length"])).frame(width: 90, alignment: .trailing)
                }
            }
            Panel("Operations", subtitle: "In the order they run") {
                JobTable(columns: [Column(title: "#", width: 28), Column(title: "Operation"), Column(title: "Strategy", width: 160),
                                   Column(title: "Tool", width: 120), Column(title: "Max deflection", width: 110, alignment: .trailing)],
                         rows: Indexed.rows(declaration.operations)) { row in
                    Text("\(row.id + 1)").foregroundStyle(Palette.secondary).frame(width: 28, alignment: .leading)
                    Text(row.json["id"]?.string ?? "—").frame(maxWidth: .infinity, alignment: .leading)
                    Text(JobText.of(row.json["strategy_text"])).frame(width: 160, alignment: .leading)
                    Text(JobText.of(row.json["tool_record_id"])).frame(width: 120, alignment: .leading)
                    Text(JobText.of(row.json["max_deflection"])).frame(width: 110, alignment: .trailing)
                }
            }
        }
    }

    private var stock: some View {
        let stock = declaration.stock
        return Panel("Stock") {
            VStack(spacing: 8) {
                KeyValueRow(key: "Record", value: JobText.of(stock["record_id"]))
                KeyValueRow(key: "Shape", value: JobText.of(stock["shape"]))
                KeyValueRow(key: "Grid divisions", value: (stock["divisions"]?.array ?? []).map { JobText.of($0) }.joined(separator: " × "))
                KeyValueRow(key: "Grid cells", value: JobText.of(stock["cells"]))
                KeyValueRow(key: "Refinement band", value: JobText.of(stock["refinement"]?["band"]))
                KeyValueRow(key: "Refined cell, largest", value: JobText.of(stock["refinement"]?["max_cell"]))
            }
        }
        .frame(maxWidth: 420)
    }
}

// MARK: - Run

/// A result's stages, findings, cutting numbers and verification, read from `lsh job result`.
private struct JobRunTab: View {
    let resultID: String?
    let declaration: JobDeclaration
    @Binding var sheet: JobSheet?
    /// Opens the Toolpath tab at a finding's move.
    let showOnToolpath: (JobFinding) -> Void
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let resultID {
            HubAnswer(answer: store.jobResultAnswer(resultID)) { metadata in
                JobResultView(result: JobResult(metadata: metadata), sheet: $sheet, showOnToolpath: showOnToolpath)
            }
        } else {
            Panel("Not run yet") {
                EmptyState(icon: "play.circle", title: "Run this version",
                           message: "Run compiles the manifest, plans the toolpaths, verifies them, posts and decodes the program, compares it with the plan and verifies again. The hub records every stage, finding and number. The program text is not kept.") {
                    Button("Run") { Task { await store.runJob(declaration.job, version: declaration.version) } }
                        .buttonStyle(PrimaryButtonStyle())
                        .disabled(store.isRunning(declaration.job))
                }
            }
        }
    }
}

private struct JobResultView: View {
    let result: JobResult
    @Binding var sheet: JobSheet?
    let showOnToolpath: (JobFinding) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            headline
            stages
            findings
            operations
            HStack(alignment: .top, spacing: Metric.gutter) {
                verification
                work
            }
        }
    }

    private var headline: some View {
        let recorded = result.recordings.last
        return HStack(spacing: 12) {
            JobStatePill(state: result.state)
            Text(result.stateText).font(Typeface.ui(13, .semibold)).foregroundStyle(Palette.text)
            Spacer()
            MonoLabel("Result \(Format.short(result.id)) · \(ToolText.date(recorded?["at_ms"])) · by \(recorded?["by"]?.string ?? "—")")
            MonoLabel("Engine revision \(result.engine.map { "\($0)" } ?? "—")\(result.engineCurrent == false ? " · not current" : "")",
                      color: result.engineCurrent == false ? Palette.warning : Palette.tertiary)
        }
        .card(padding: 12)
    }

    private var stages: some View {
        Panel("Stages", subtitle: "Each stage's output digest ties it to the stored report") {
            VStack(spacing: 0) {
                ForEach(Array(result.stages.enumerated()), id: \.element.id) { index, stage in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 12) {
                            Text("\(index + 1)").font(Typeface.mono(11.5)).foregroundStyle(Palette.tertiary).frame(width: 18, alignment: .leading)
                            Text(stage.title).font(Typeface.ui(12.5)).foregroundStyle(Palette.text)
                            Spacer()
                            if let digest = stage.digest { DigestLabel(digest: digest) }
                            StatusPill(text: readable(stage.state).uppercased(), tone: .forStage(stage.state)).frame(width: 110, alignment: .trailing)
                        }
                        if let text = stage.text {
                            Text(text).font(Typeface.caption).foregroundStyle(Palette.critical).textSelection(.enabled)
                                .padding(.leading, 30).fixedSize(horizontal: false, vertical: true)
                                .help(stage.engineText.map { "The engine's words: \($0)" } ?? "")
                        }
                    }
                    .padding(.vertical, 7)
                    if stage.id != result.stages.last?.id { Divided() }
                }
            }
        }
    }

    private var findings: some View {
        Panel("Findings", subtitle: "\(result.blocking) blocking · \(result.uncertain) uncertain, read by the hub from the stored reports") {
            VStack(alignment: .leading, spacing: 10) {
                if result.findingsTruncated {
                    AlertRow(text: "Only the first \(result.findings.count) findings are recorded one by one; the counts above cover them all.",
                             tone: .warning)
                }
                if result.findings.isEmpty {
                    Text(result.blocking + result.uncertain == 0 ? "No findings." : "No finding is recorded one by one.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary)
                } else {
                    VStack(spacing: 0) {
                        ForEach(result.findings) { finding in
                            VStack(alignment: .leading, spacing: 4) {
                                HStack(spacing: 10) {
                                    StatusPill(text: finding.severity.uppercased(), tone: .forSeverity(finding.severity))
                                    Text(readable(finding.code)).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                                    Spacer()
                                    MonoLabel([finding.operation.map { "operation \($0)" }, finding.move.map { "move \($0)" },
                                               readable(finding.stage)].compactMap { $0 }.joined(separator: " · "))
                                    if finding.operation != nil && finding.move != nil {
                                        Button("Show on toolpath") { showOnToolpath(finding) }
                                            .buttonStyle(GhostButtonStyle(compact: true))
                                            .help("Open the Toolpath tab with this finding's move marked")
                                    }
                                }
                                if let detail = finding.detail {
                                    Text(detail).font(Typeface.caption).foregroundStyle(Palette.text).textSelection(.enabled)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                if let text = finding.cannotAcceptText {
                                    Text(text).font(Typeface.caption).foregroundStyle(Palette.secondary)
                                }
                                acceptance(finding)
                            }
                            .padding(.vertical, 8)
                            if finding.id != result.findings.last?.id { Divided() }
                        }
                    }
                }
            }
        }
    }

    /// Who accepted a finding and why; or Accept, offered only where the hub's `allowed` list names
    /// `accept_finding`, enabled when the hub allows it and leaves this finding open, with its reason.
    @ViewBuilder private func acceptance(_ finding: JobFinding) -> some View {
        if let by = finding.acceptedBy {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                StatusPill(text: "ACCEPTED", tone: .positive)
                Text("By \(by), \(ToolText.date(finding.acceptedAt)): \(finding.acceptedReason ?? "")")
                    .font(Typeface.caption).foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            }
        } else if let entry = result.allows("accept_finding"), !finding.cannotAccept {
            HStack {
                Button("Accept…") { sheet = .accept(result: result.id, finding: finding) }
                    .buttonStyle(GhostButtonStyle(compact: true))
                    .disabled(!(entry.allowed && finding.acceptable))
                    .help(!finding.acceptable ? (finding.acceptableText ?? "") : (entry.reason ?? "Accept this blocking finding as a named person, with a reason"))
                if !(entry.allowed && finding.acceptable), let why = finding.acceptable ? entry.reason : finding.acceptableText {
                    Text(why).font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer()
            }
        }
    }

    private static let numbers: [(key: String, label: String)] = [
        ("time", "Time"), ("moves", "Moves"), ("spindle_speed", "Spindle speed"), ("max_feed", "Feed, largest"),
        ("plunge_feed", "Plunge feed"), ("stepdown", "Step-down"), ("axial_passes", "Axial passes"),
        ("radial_engagement", "Radial engagement"), ("material_removal_rate", "Removal rate"), ("tip_deflection", "Tip deflection"),
        ("power", "Power"), ("power_limit", "Spindle power limit"), ("torque", "Torque"), ("torque_limit", "Spindle torque limit")
    ]

    private var operations: some View {
        Panel("Cutting numbers per operation", subtitle: "As the hub worked them out from the plan, with the spindle's declared limits") {
            VStack(spacing: Metric.gutter) {
                if result.operations.isEmpty {
                    Text("No operation was planned.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                ForEach(Indexed.rows(result.operations)) { row in
                    let op = row.json
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 10) {
                            Text(op["id"]?.string ?? "—").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                            MonoLabel("tool \(JobText.of(op["tool_record_id"])) · T\(JobText.of(op["tool_number"]))")
                            Spacer()
                        }
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: 18)], alignment: .leading, spacing: 8) {
                            ForEach(Self.numbers.filter { op[$0.key] != nil }, id: \.key) { item in
                                KeyValueRow(key: item.label, value: JobText.of(op[item.key]))
                            }
                        }
                    }
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
                }
            }
        }
    }

    private var verification: some View {
        let stage5 = result.reports["stage5"] ?? .null
        let stage8 = result.reports["stage8"] ?? .null
        let floor = stage5["tolerance_floor"] ?? .null
        let volume = { (value: JSON?) -> String in
            guard let value, value != .null else { return "—" }
            return "\(JobText.of(value["certain_mm3"])) certain · \(JobText.of(value["possible_mm3"])) possible mm³"
        }
        return Panel("Verification", subtitle: "From the stored stage 5 and stage 8 reports") {
            VStack(spacing: 8) {
                KeyValueRow(key: "Stock volume before", value: volume(stage5["initial_stock_volume"]))
                KeyValueRow(key: "Stock volume after, stage 5", value: volume(stage5["final_stock_volume"]))
                KeyValueRow(key: "Stock volume after, stage 8", value: volume(stage8["final_stock_volume"]))
                KeyValueRow(key: "Decoded program matches the plan", value: JobText.of(result.facts["decode_matched"]))
                KeyValueRow(key: "Stage 8 agrees with stage 5", value: JobText.of(result.facts["reverify_agreed"]))
                KeyValueRow(key: "Program mismatches", value: result.mismatchesText)
                KeyValueRow(key: "Stage 8 disagreements", value: result.disagreementsText)
                KeyValueRow(key: "Grid scope", value: readable(stage5["scope"]?.string ?? "—"))
                KeyValueRow(key: "Stock cell edge, largest", value: JobText.mm(floor["max_stock_cell_edge_mm"]))
                KeyValueRow(key: "Target band cell edge", value: JobText.mm(floor["target_band_cell_edge_mm"]))
                KeyValueRow(key: "Program tip floor", value: JobText.mm(floor["program_3d_tip_floor_mm"]))
            }
        }
    }

    private var work: some View {
        Panel("Work estimate", subtitle: "Cells × moves × subdivisions, twice for stage 8, against the hub's cap") {
            VStack(spacing: 8) {
                KeyValueRow(key: "Grid divisions", value: (result.work["divisions"]?.array ?? []).map { JobText.of($0) }.joined(separator: " × "))
                KeyValueRow(key: "Cells, upper bound", value: JobText.of(result.work["cells"]))
                KeyValueRow(key: "Planned moves", value: JobText.of(result.work["moves"]))
                KeyValueRow(key: "Verification subdivisions", value: JobText.of(result.work["subdivisions"]))
                KeyValueRow(key: "Work", value: JobText.of(result.work["work_text"]))
                KeyValueRow(key: "Cap", value: JobText.of(result.work["cap_text"]))
                Divided()
                KeyValueRow(key: "Manifest", value: Format.short(result.manifest, 16))
                KeyValueRow(key: "Program", value: Format.short(result.stages.first { $0.id == "post" }?.digest ?? "—", 16))
            }
        }
        .frame(maxWidth: 440)
    }
}

// MARK: - Tools

/// Whether every tool the job names is loaded and usable: at run time, and as the hub answers now.
private struct JobToolsTab: View {
    let resultID: String?
    let declaration: JobDeclaration
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let resultID {
            HubAnswer(answer: store.jobResultAnswer(resultID)) { metadata in
                let result = JobResult(metadata: metadata)
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    check("Tool check now", subtitle: "Asked of the shop's tool library just now", result.toolCheckNow)
                    check("Tool check at run time", subtitle: "Recorded with the result", result.toolCheckAtRun)
                    library(result.library)
                }
            }
        } else {
            Panel("Not run yet") {
                EmptyState(icon: "wrench.and.screwdriver", title: "No tool check yet",
                           message: "The hub checks the job's library tools against the shop's tool library when it runs the job, and again each time the result is read.")
            }
        }
    }

    private func check(_ title: String, subtitle: String, _ check: JobToolCheck) -> some View {
        Panel(title, subtitle: subtitle) {
            StatusPill(text: readable(check.status).uppercased(), tone: .forToolCheck(check.status))
        } content: {
            VStack(alignment: .leading, spacing: 10) {
                Text(check.statusText).font(Typeface.ui(12.5)).foregroundStyle(Palette.text)
                ForEach(check.reasons, id: \.self) { reason in
                    AlertRow(text: reason, tone: .warning)
                }
                if !check.tools.isEmpty {
                    JobTable(columns: [Column(title: "Tool"), Column(title: "Expected station", width: 120, alignment: .trailing),
                                       Column(title: "Station now", width: 100, alignment: .trailing),
                                       Column(title: "Usable", width: 112, alignment: .trailing)],
                             rows: check.tools) { tool in
                        VStack(alignment: .leading, spacing: 3) {
                            Button { store.route = .tool(tool.id) } label: {
                                Text(tool.id).font(Typeface.ui(12.5, .semibold)).underline()
                            }
                            .buttonStyle(.plain).pointerCursor()
                            .help("Open \(tool.id) in Tools")
                            ForEach(tool.reasons, id: \.self) { reason in
                                Text(reason).font(Typeface.caption).foregroundStyle(Palette.warning)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        Text(tool.expectedStation.map { "T\($0)" } ?? "—").frame(width: 120, alignment: .trailing)
                        Text(tool.station.map { "T\($0)" } ?? "—").frame(width: 100, alignment: .trailing)
                        HStack { Spacer(); UsablePill(usable: tool.passed) }.frame(width: 112)
                    }
                }
            }
        }
    }

    private func library(_ rows: [JSON]) -> some View {
        Panel("Library tools as run", subtitle: "Each assembly's record and its latest measurement when the job ran") {
            if rows.isEmpty {
                Text("The job names no library tools.").font(Typeface.caption).foregroundStyle(Palette.secondary)
            } else {
                JobTable(columns: [Column(title: "Station", width: 58), Column(title: "Assembly"), Column(title: "Cutter · holder", width: 130),
                                   Column(title: "Stick-out", width: 70, alignment: .trailing),
                                   Column(title: "Gauge length", width: 90, alignment: .trailing),
                                   Column(title: "Measured", width: 160, alignment: .trailing),
                                   Column(title: "Status", width: 104, alignment: .trailing)],
                         rows: Indexed.rows(rows)) { row in
                    let tool = row.json
                    Text(tool["station"]?.int.map { "T\($0)" } ?? "—").font(Typeface.mono(12, .semibold)).frame(width: 58, alignment: .leading)
                    Text(tool["assembly"]?.string ?? "—").frame(maxWidth: .infinity, alignment: .leading)
                    Text("\(tool["cutter"]?.string ?? "—") · \(tool["holder"]?.string ?? "—")").lineLimit(1).frame(width: 130, alignment: .leading)
                    Text(JobText.mm(tool["stick_out_mm"])).frame(width: 70, alignment: .trailing)
                    Text(JobText.mm(tool["declared_gauge_mm"])).frame(width: 90, alignment: .trailing)
                    VStack(alignment: .trailing, spacing: 2) {
                        Text(tool["measurement"]?["gauge_length_mm"] == nil ? "not measured" : JobText.mm(tool["measurement"]?["gauge_length_mm"]))
                        if let measurement = tool["measurement"] {
                            Text("\(ToolText.date(measurement["at_ms"])), by \(measurement["by"]?.string ?? "—")")
                                .font(Typeface.caption).foregroundStyle(Palette.secondary)
                                .lineLimit(2).multilineTextAlignment(.trailing)
                        }
                    }
                    .frame(width: 160, alignment: .trailing)
                    HStack {
                        Spacer()
                        StatusPill(text: ToolText.status(tool["status"]?.string ?? ""), tone: .forToolStatus(tool["status"]?.string ?? ""))
                    }
                    .frame(width: 104)
                }
            }
        }
    }
}

// MARK: - History

private struct JobHistoryTab: View {
    let declaration: JobDeclaration
    let result: JobResult?
    @Binding var chosen: String?
    @Binding var tab: JobTab

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            Panel("Versions", subtitle: "Each imported job file, oldest first. A new file with the same job id is a new version.") {
                JobTable(columns: [Column(title: "#", width: 28), Column(title: "Version"), Column(title: "Revision", width: 100),
                                   Column(title: "Machine", width: 90), Column(title: "Library tools", width: 100, alignment: .trailing),
                                   Column(title: "Imported", width: 170, alignment: .trailing)],
                         rows: declaration.versions) { version in
                    let number = (declaration.versions.firstIndex { $0.id == version.id } ?? 0) + 1
                    Text("\(number)").foregroundStyle(Palette.secondary).frame(width: 28, alignment: .leading)
                    HStack(spacing: 6) {
                        DigestLabel(digest: version.id, length: 12)
                        if version.latest { StatusPill(text: "LATEST", tone: .accent) }
                        if version.id == declaration.version { MonoLabel("shown") }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Text(Format.short(version.revision)).frame(width: 100, alignment: .leading)
                    Text(version.machine ?? "None").frame(width: 90, alignment: .leading)
                    Text("\(version.libraryTools.count)").frame(width: 100, alignment: .trailing)
                    VStack(alignment: .trailing, spacing: 2) {
                        Text(ToolText.date(version.at)).lineLimit(1)
                        MonoLabel("by \(version.by)")
                    }
                    .frame(width: 170, alignment: .trailing)
                }
            }
            Panel("Results", subtitle: "Every pipeline result of this job, newest first") {
                if declaration.results.isEmpty {
                    Text("No result yet.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                } else {
                    JobTable(columns: [Column(title: "Result"), Column(title: "Version", width: 90), Column(title: "Findings", width: 100, alignment: .trailing),
                                       Column(title: "Recorded", width: 170, alignment: .trailing), Column(title: "State", width: 110, alignment: .trailing)],
                             rows: declaration.results) { brief in
                        HStack(spacing: 8) {
                            DigestLabel(digest: brief.id, length: 12)
                            Text(brief.stateText).font(Typeface.caption).foregroundStyle(Palette.secondary).lineLimit(1)
                            if brief.version == declaration.version {
                                Button("Show") {
                                    chosen = brief.id
                                    tab = .run
                                }
                                .buttonStyle(GhostButtonStyle(compact: true))
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        Text(Format.short(brief.version)).frame(width: 90, alignment: .leading)
                        VStack(alignment: .trailing, spacing: 2) {
                            Text("\(brief.blocking) blocking").lineLimit(1)
                            MonoLabel("\(brief.uncertain) uncertain")
                        }
                        .foregroundStyle(Palette.secondary).frame(width: 100, alignment: .trailing)
                        VStack(alignment: .trailing, spacing: 2) {
                            Text(ToolText.date(brief.at)).lineLimit(1)
                            MonoLabel("by \(brief.by ?? "—")")
                        }
                        .frame(width: 170, alignment: .trailing)
                        HStack { Spacer(); JobStatePill(state: brief.state) }.frame(width: 110)
                    }
                }
            }
            if let result {
                Panel("Rechecks of result \(Format.short(result.id))", subtitle: "The engine run again on the stored manifest; agreement means every digest matched") {
                    if result.rechecks.isEmpty {
                        Text("Not rechecked.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                    } else {
                        JobTable(columns: [Column(title: "When"), Column(title: "Engine revision", width: 120, alignment: .trailing),
                                           Column(title: "Engine changed", width: 120, alignment: .trailing),
                                           Column(title: "Agreed", width: 110, alignment: .trailing)],
                                 rows: Indexed.rows(result.rechecks)) { row in
                            VStack(alignment: .leading, spacing: 3) {
                                Text("\(ToolText.date(row.json["at_ms"])) · \(row.json["by"]?.string ?? "—")")
                                if let differed = row.json["differed"]?.strings, !differed.isEmpty {
                                    Text("Differed: \(differed.joined(separator: ", "))")
                                        .font(Typeface.caption).foregroundStyle(Palette.warning)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            Text(JobText.of(row.json["engine"])).frame(width: 120, alignment: .trailing)
                            Text(JobText.of(row.json["engine_changed"])).frame(width: 120, alignment: .trailing)
                            HStack {
                                Spacer()
                                StatusPill(text: row.json["agreed"]?.bool == true ? "AGREED" : "DIFFERED",
                                           tone: row.json["agreed"]?.bool == true ? .positive : .warning)
                            }
                            .frame(width: 110)
                        }
                    }
                }
            }
        }
    }
}
