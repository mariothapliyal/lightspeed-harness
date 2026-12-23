import SwiftUI

// The Gate tab of a job: the release gate for one result as the hub answers it. The checks before
// the gate, then conditions 1 to 8 in order, each with the hub's text and its failures word for word,
// and what is still needed. Every button comes from the hub's `allowed` list, with its reason as help.
// Export asks the hub, which runs the gate again; `lsh` writes the file only when it passes.

extension Tone {
    /// The colour for a gate check or condition state word from the hub.
    static func forGateState(_ state: String) -> Tone {
        switch state {
        case "passed": .positive
        case "failed": .critical
        default: .neutral
        }
    }
}

struct JobGateTab: View {
    let resultID: String?
    @Binding var sheet: JobSheet?
    @Binding var tab: JobTab
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let resultID {
            let answer = store.jobGateAnswer(resultID)
            HubAnswer(answer: answer) { metadata in
                let gate = JobGate(metadata: metadata, summary: answer?["summary"]?.string ?? "")
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    headline(gate)
                    if let outcome = store.jobExport(resultID) {
                        Panel("Last export", subtitle: "What the hub answered when this result was last exported") {
                            if outcome.kind == .failure {
                                JobRefusal(banner: outcome)
                            } else {
                                AlertRow(text: outcome.title, tone: .positive, detail: nil)
                                ForEach(outcome.findings, id: \.self) { finding in
                                    Text(finding).font(Typeface.caption).foregroundStyle(Palette.text)
                                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                                }
                                if let detail = outcome.detail {
                                    Text(detail).font(Typeface.caption).foregroundStyle(Palette.secondary)
                                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                                }
                            }
                        }
                    }
                    needed(gate)
                    checks(gate)
                    conditions(gate)
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .top, spacing: Metric.gutter) {
                            qualification(gate)
                            people(gate)
                        }
                        VStack(alignment: .leading, spacing: Metric.gutter) {
                            qualification(gate)
                            people(gate)
                        }
                    }
                    if !gate.releases.isEmpty { releases(gate) }
                }
            }
        } else {
            Panel("Not run yet") {
                EmptyState(icon: "checkmark.shield", title: "No gate to read yet",
                           message: "The release gate reads a result: run the job first. The program is released only when every condition passes, and only through Export. For a new machine, a named person can save it for a dry run or a test cut only.")
            }
        }
    }

    // MARK: Headline and export

    private func headline(_ gate: JobGate) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                // The gate's state now, as the hub words it; an earlier release is a separate fact.
                StatusPill(text: "GATE \(readable(gate.state).uppercased())", tone: .forGateState(gate.state))
                if gate.released { StatusPill(text: "RELEASED", tone: .neutral) }
                Spacer(minLength: 8)
                if let export = gate.allows("export") {
                    Button {
                        Task { await store.exportJob(job: gate.job, result: gate.result) }
                    } label: { Label("Export G-code…", systemImage: "square.and.arrow.up") }
                    .buttonStyle(AccentButtonStyle())
                    .disabled(!export.allowed || store.isExporting(gate.result))
                    .help(export.reason ?? "Write the released program to a file. The hub runs the gate again first and stores the release; nothing is written unless it passes.")
                }
            }
            // Times in local time, as the Run tab shows them; the hub's UTC text on hover.
            let headline = JobText.localTimes(in: gate.stateText)
            Text(headline)
                .font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                .help(headline == gate.stateText ? "" : gate.stateText)
            // Once: what did not pass, by name. Export's own refusal, which names the conditions by
            // number only, stays on the disabled button's help.
            Text(gate.failedText ?? gate.summary).font(Typeface.caption).foregroundStyle(Palette.secondary)
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            // Stored releases, with their digests, are in the Releases panel below.
            HStack(spacing: 14) {
                if let program = gate.program { MonoLabel("Program \(Format.short(program, 16))") }
                Spacer()
            }
        }
        .card(padding: 14)
    }

    // MARK: Still needed, and the actions the hub accepts

    @ViewBuilder private func needed(_ gate: JobGate) -> some View {
        // An action the hub marks done has nothing left to do, so it is not offered.
        // Taking an approval back is not something still needed: its button is beside the approvals.
        let actions = gate.allowed.filter { !["export", "withdraw_approval"].contains($0.action) && !$0.done }
        // The reader is not a declared approver and a named person's act is still to do (from the gate read):
        // with no policy, offer the sourcing policy's form; with one, say who can add them.
        let route = gate.approverRoute
        if !gate.needed.isEmpty {
            Panel("Still needed", subtitle: "Each failure, in the hub's words, then what the hub would accept now") {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(gate.needed, id: \.self) { line in
                        AlertRow(text: line, tone: .critical)
                    }
                    if !actions.isEmpty {
                        Divided()
                        FlowRow(spacing: 8) {
                            if route == .declare {
                                Button { sheet = .declareApprovers } label: { Label("Declare approvers…", systemImage: "person.badge.key").lineLimit(1) }
                                    .buttonStyle(GhostButtonStyle())
                                    .fixedSize()
                                    .help("Name the people who may accept findings, approve and record qualification steps, in this workspace's sourcing policy")
                            }
                            ForEach(Array(actions.enumerated()), id: \.offset) { _, entry in button(entry, gate) }
                        }
                        if case .ask(let names) = route {
                            Text(askApprovers(names))
                                .font(Typeface.caption).foregroundStyle(Palette.text)
                                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        }
                        // Why the hub would refuse each action it does not allow now, in its words.
                        ForEach(Array(actions.filter { !$0.allowed && $0.reason != nil }.enumerated()), id: \.offset) { _, entry in
                            Text("\(title(entry)): \(entry.reason ?? "")").font(Typeface.caption).foregroundStyle(Palette.secondary)
                                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        }
                    }
                }
            }
            .onAppear { _ = store.jobShopRecordsAnswer }
        }
    }

    /// Who can make the reader an approver, when a policy that does not name them is declared.
    private func askApprovers(_ names: [String]) -> String {
        let list = names.count > 1 ? names.dropLast().joined(separator: ", ") + " and " + names.last! : names.joined()
        return "Only a person named in the sourcing policy can accept findings, approve or record qualification steps. "
            + "It names \(list), and you are \(store.actor). One of them can add you on a product's Sourcing tab, "
            + "or, if you are one of them, change your actor name in Settings."
    }

    /// One action from the hub's list: enabled when allowed, with the hub's reason as help when not.
    @ViewBuilder private func button(_ entry: JobAllowed, _ gate: JobGate) -> some View {
        let icon: String? = switch entry.action {
        case "accept_finding": "checkmark.circle"
        case "approve": "checkmark.seal"
        case "qualify": "list.number"
        case "qualification_export": "square.and.arrow.up"
        case "declare_stock": "shippingbox"
        case "declare_fixture": "square.stack.3d.up"
        case "inspect_geometry": "viewfinder"
        default: nil
        }
        if let icon {
            Button { open(entry, gate) } label: { Label("\(title(entry))…", systemImage: icon).lineLimit(1) }
                .buttonStyle(GhostButtonStyle())
                .fixedSize()
                .disabled(!entry.allowed || (entry.action == "qualification_export" && store.isExporting(gate.result)))
                .help(entry.reason ?? help(entry))
        }
    }

    private func title(_ entry: JobAllowed) -> String {
        switch entry.action {
        case "accept_finding": "Accept a finding"
        case "approve": "Approve"
        case "qualify": "Record qualification step\(entry.step.map { " \($0)" } ?? "")"
        case "qualification_export":
            switch entry.step {
            case 2: "Save dry run program"
            case 3: "Save test cut program"
            default: "Save program for a qualification step"
            }
        case "declare_stock": "Declare stock \(entry.recordID ?? "")"
        case "declare_fixture": "Declare fixture \(entry.recordID ?? "")"
        case "inspect_geometry": "Inspect on the part's page"
        default: readable(entry.action)
        }
    }

    private func help(_ entry: JobAllowed) -> String {
        switch entry.action {
        case "accept_finding": "Opens the Run tab, where each blocking finding the hub leaves open has Accept"
        case "approve": "Approve this manifest and program as a named person"
        case "qualify": "Record the next qualification step for this shop machine, profile and post, with its evidence file"
        case "qualification_export":
            entry.step == 2 ? "Save the approved program for a dry run with no stock in the machine. The file and the setup sheet say so. It is not a release."
                : "Save the approved program for a test cut in soft material. The file and the setup sheet say so. It is not a release."
        case "declare_stock": "Declare this blank in the shop, \(entry.tenant ?? store.shopTenant)"
        case "declare_fixture": "Declare this workholding in the shop, \(entry.tenant ?? store.shopTenant)"
        case "inspect_geometry": "Opens the part's page, where Inspect reads the revision's geometry"
        default: ""
        }
    }

    private func open(_ entry: JobAllowed, _ gate: JobGate) {
        switch entry.action {
        case "accept_finding": tab = .run
        case "approve": sheet = .approve(result: gate.result, manifest: gate.manifest, program: gate.program,
                                                 notChecked: gate.requirementsNotChecked)
        case "qualify":
            if let step = entry.step { sheet = .qualify(result: gate.result, step: step, qualification: gate.qualification) }
        case "qualification_export":
            if let step = entry.step { Task { await store.saveStepProgram(job: gate.job, result: gate.result, step: step) } }
        case "declare_stock": if let id = entry.recordID { sheet = .declareStock(id: id) }
        case "declare_fixture": if let id = entry.recordID { sheet = .declareFixture(id: id) }
        case "inspect_geometry": if let part = entry.part { store.route = .part(part) }
        default: break
        }
    }

    // MARK: Checks and conditions

    private func checks(_ gate: JobGate) -> some View {
        Panel("Checks before the gate", subtitle: "The hub's own checks; export is refused when any fails") {
            VStack(spacing: 0) {
                ForEach(gate.beforeGate) { check in
                    StateLine(title: check.title, state: check.state, text: check.text)
                    if check.id != gate.beforeGate.last?.id { Divided() }
                }
            }
        }
    }

    private func conditions(_ gate: JobGate) -> some View {
        Panel("Release gate", subtitle: "Conditions 1 to 8, each answered by the gate from the hub's records") {
            VStack(spacing: 0) {
                if let why = gate.notRun {
                    AlertRow(text: why, tone: .warning).padding(.bottom, 8)
                }
                ForEach(gate.conditions) { condition in
                    VStack(alignment: .leading, spacing: 6) {
                        StateLine(number: condition.id, title: condition.title, state: condition.state,
                                  text: condition.state == "failed" ? nil : condition.text)
                        ForEach(Array(condition.failures.enumerated()), id: \.offset) { _, failure in
                            AlertRow(text: failure.text, tone: .critical).padding(.leading, 30)
                        }
                    }
                    .padding(.bottom, condition.failures.isEmpty ? 0 : 8)
                    if condition.id != gate.conditions.last?.id { Divided() }
                }
            }
        }
    }

    // MARK: Qualification, approvals and releases

    private func qualification(_ gate: JobGate) -> some View {
        let qualification = gate.qualification
        return Panel("Qualification", subtitle: qualification.statusText) {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(qualification.key, id: \.label) { row in
                    KeyValueRow(key: row.label, value: row.label == JobQualification.digestLabel ? Format.short(row.value, 16) : row.value)
                }
                if !qualification.steps.isEmpty { Divided() }
                ForEach(qualification.steps) { step in
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text("\(step.id)").font(Typeface.mono(11.5)).foregroundStyle(Palette.tertiary).frame(width: 14, alignment: .leading)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(step.title).font(Typeface.ui(12.5)).foregroundStyle(Palette.text)
                                .fixedSize(horizontal: false, vertical: true)
                            if step.recorded {
                                Text("\(ToolText.date(step.at)), by \(step.by ?? "—")\(step.note.map { ". \($0)" } ?? "")")
                                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                                if let evidence = step.evidence { MonoLabel("Evidence \(Format.short(evidence, 16))") }
                            }
                        }
                        Spacer(minLength: 8)
                        StatusPill(text: step.recorded ? "RECORDED" : "NOT RECORDED", tone: step.recorded ? .positive : .neutral)
                    }
                }
            }
        }
    }

    private func people(_ gate: JobGate) -> some View {
        Panel("Approvals and acceptances", subtitle: "A named person's acts on this manifest and program") {
            VStack(alignment: .leading, spacing: 8) {
                if gate.approvals.isEmpty {
                    Text("No approval yet.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                ForEach(Array(gate.approvals.enumerated()), id: \.offset) { _, approval in
                    VStack(alignment: .leading, spacing: 2) {
                        KeyValueRow(key: "Approved by \(approval["by"]?.string ?? "—")", value: ToolText.date(approval["at_ms"]))
                        // Why it does not count now, in the hub's words.
                        if let why = approval["why_not"]?.string {
                            Text("Does not count now: \(JobText.localTimes(in: why)).").font(Typeface.caption).foregroundStyle(Palette.text)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                if let undo = gate.allows("withdraw_approval"), !undo.done {
                    Button {
                        let givers = gate.approvals.filter { $0["withdrawn"] == nil || $0["withdrawn"] == .null }.compactMap { $0["by"]?.string }
                        sheet = .withdrawApproval(result: gate.result, givenBy: Array(Set(givers)).sorted(), released: gate.released)
                    } label: { Label("Take back approval…", systemImage: "arrow.uturn.backward").lineLimit(1) }
                        .buttonStyle(GhostButtonStyle())
                        .fixedSize()
                        .disabled(!undo.allowed)
                        .help(undo.reason ?? "Take back the approval of this program, with a reason. It cannot be exported until someone approves it again.")
                }
                Divided()
                if gate.acceptances.isEmpty {
                    Text("No finding accepted.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                ForEach(Array(gate.acceptances.enumerated()), id: \.offset) { _, acceptance in
                    VStack(alignment: .leading, spacing: 2) {
                        KeyValueRow(key: "Finding \(Format.short(acceptance["finding"]?.string ?? ""))",
                                    value: "\(acceptance["by"]?.string ?? "—") · \(ToolText.date(acceptance["at_ms"]))")
                        Text(acceptance["reason"]?.string ?? "").font(Typeface.caption).foregroundStyle(Palette.text)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
    }

    private func releases(_ gate: JobGate) -> some View {
        Panel("Releases", subtitle: "Every export of this result, oldest first; each stored the program, the release record, the evidence and the sheet") {
            VStack(spacing: 0) {
                ForEach(gate.releases) { release in
                    HStack(alignment: .firstTextBaseline, spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("\(ToolText.date(release.atMs)), by \(release.by)").font(Typeface.ui(12.5)).foregroundStyle(Palette.text)
                            MonoLabel("Release \(Format.short(release.release, 16)) · program \(Format.short(release.program, 16))")
                            if let taken = release.withdrawnText {
                                AlertRow(text: JobText.localTimes(in: taken), tone: .critical)
                            }
                            if !release.shop.isEmpty {
                                Text("Shop records from \(release.shop)").font(Typeface.caption).foregroundStyle(Palette.secondary)
                            }
                        }
                        Spacer()
                        MonoLabel("Sheet \(Format.short(release.sheet, 16))")
                    }
                    .padding(.vertical, 7)
                    if release.id != gate.releases.last?.id { Divided() }
                }
            }
        }
    }
}

/// One check or condition: its number, title, the hub's state as a pill and the hub's text.
private struct StateLine: View {
    var number: Int?
    let title: String
    let state: String
    let text: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                if let number {
                    Text("\(number)").font(Typeface.mono(11.5)).foregroundStyle(Palette.tertiary).frame(width: 18, alignment: .leading)
                }
                Text(title).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                StatusPill(text: readable(state).uppercased(), tone: .forGateState(state))
            }
            if let text, !text.isEmpty {
                Text(text).font(Typeface.caption).foregroundStyle(Palette.secondary)
                    .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    .padding(.leading, number == nil ? 0 : 30)
            }
        }
        .padding(.vertical, 7)
    }
}

/// Views in a row that wraps onto more lines when it is narrow, each at its own width.
private struct FlowRow: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, line: CGFloat = 0, widest: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width { y += line + spacing; x = 0; line = 0 }
            x += size.width + spacing
            line = max(line, size.height)
            widest = max(widest, x - spacing)
        }
        return CGSize(width: proposal.width ?? widest, height: y + line)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, line: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(.unspecified)
            if x > bounds.minX && x + size.width > bounds.maxX { y += line + spacing; x = bounds.minX; line = 0 }
            view.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
            x += size.width + spacing
            line = max(line, size.height)
        }
    }
}
