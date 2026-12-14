import SwiftUI

// The job editor: a new job from nothing, or the next version of a job, made in the app. The hub
// describes every section, field, choice, unit and word (`lsh job draft`); the app shows them, sends
// what was typed back after each change, and shows each problem the hub finds against its field.
// Record sends the draft to `lsh job draft --record`, which imports exactly the job file the hub
// composed, through `job import` and its own checks. The app checks nothing and decides nothing.

/// Where the editor starts: an empty draft, or a draft the hub fills from a stored job version.
enum JobEditorStart: Identifiable, Equatable {
    case new
    case version(job: String, version: String?)

    var id: String {
        switch self {
        case .new: "new"
        case .version(let job, let version): "version:\(job):\(version ?? "latest")"
        }
    }
}

struct JobEditorSheet: View {
    let start: JobEditorStart
    /// Called once the hub has recorded the draft, before the sheet closes.
    var onRecorded: () -> Void = {}
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var draft: JobEditorDraft?
    @State private var answer: JobEditorAnswer?
    /// The draft and log positions the shown answer is for.
    @State private var shown = JobEditorCheck()
    /// A failure to ask the hub: the shown answer is then not for the draft as it stands.
    @State private var failure: Banner?
    @State private var checking = false
    /// Counts the checks started, so only the latest one hides the spinner and shows its answer.
    @State private var generation = 0
    @State private var recording = false
    @State private var recordFailure: Banner?
    @State private var jump: String?

    /// What a check asks about: the draft, and the workspace and shop as they are now, so a change
    /// in the hub made elsewhere asks again.
    private struct CheckKey: Equatable {
        let draft: JobEditorDraft?
        let seqs: [Int]
    }

    private var seqs: [Int] { [store.state.seq, store.shopState.seq] }

    var body: some View {
        // Read once per drawing: it compares the whole draft with the one the answer is for.
        let answerShown = shown.showsAnswer(draft, seqs: seqs, failed: failure != nil)
        VStack(spacing: 0) {
            header(answerShown: answerShown)
            Divided()
            HStack(spacing: 0) {
                navigation
                Rectangle().fill(Palette.hairline).frame(width: 1)
                content
            }
            Divided()
            footer(answerShown: answerShown)
        }
        .frame(minWidth: 940, idealWidth: 1080, maxWidth: 1240, minHeight: 600, idealHeight: 800)
        .background(Palette.canvas)
        .interactiveDismissDisabled(recording)
        .task { await load() }
        .task(id: CheckKey(draft: draft, seqs: seqs)) { await check() }
    }

    /// The answer's summary is shown only while it is for the draft as it stands.
    private func header(answerShown: Bool) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(answer?.words.title ?? "").font(Typeface.title).foregroundStyle(Palette.text)
                if let answer {
                    Text(answerShown ? answer.summary : answer.words.checking).font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
            }
            Spacer(minLength: 8)
            if checking { Spinner() }
        }
        .padding(.horizontal, 22).padding(.vertical, 16)
        .background(Palette.card)
    }

    // MARK: Navigation

    private var navigation: some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(answer?.sections ?? []) { section in
                Button {
                    jump = section.key
                } label: {
                    HStack(spacing: 8) {
                        Text(section.title).font(Typeface.ui(12.5)).foregroundStyle(Palette.text)
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        let count = answer?.count(section.key) ?? 0
                        if count > 0 {
                            Text("\(count)").font(Typeface.mono(10.5, .semibold)).foregroundStyle(Palette.warning)
                                .padding(.horizontal, 6).padding(.vertical, 1)
                                .background(Capsule().fill(Palette.warning.opacity(0.12)))
                        } else {
                            Image(systemName: "checkmark").font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(Palette.positive)
                        }
                    }
                    .padding(.horizontal, 10).padding(.vertical, 7)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous)
                    .fill(jump == section.key ? Palette.well : Color.clear))
            }
            Spacer(minLength: 0)
        }
        .padding(10)
        .frame(width: 220)
        .background(Palette.sidebar)
    }

    // MARK: Sections

    @ViewBuilder private var content: some View {
        if let failure, answer == nil {
            VStack(alignment: .leading) {
                JobRefusal(banner: failure)
                Spacer()
            }
            .padding(22)
            .frame(maxWidth: .infinity, alignment: .leading)
        } else if let answer, draft != nil {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: Metric.gutter) {
                        ForEach(answer.notes, id: \.self) { note in
                            AlertRow(text: note, tone: .neutral)
                        }
                        ForEach(answer.sections) { section in
                            sectionView(section, answer: answer).id(section.key)
                        }
                    }
                    .padding(20)
                }
                .onChange(of: jump) { key in
                    guard let key else { return }
                    withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo(key, anchor: .top) }
                }
            }
            // While Record runs, nothing changes under it: what is recorded is what is shown.
            .disabled(recording)
        } else {
            VStack { Spacer(); Spinner(); Spacer() }.frame(maxWidth: .infinity)
        }
    }

    private func sectionView(_ section: JobEditorSection, answer: JobEditorAnswer) -> some View {
        Panel(section.title, subtitle: section.note) {
            VStack(alignment: .leading, spacing: 14) {
                if !section.facts.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(section.facts, id: \.label) { fact in
                            KeyValueRow(key: fact.label, value: fact.value, mono: false)
                        }
                    }
                    .padding(12)
                    .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
                }
                if !section.fields.isEmpty {
                    EditorFields(fields: section.fields, words: answer.words, values: valuesBinding(), findings: { key in
                        answer.findings(section.key, field: key)
                    })
                }
                if let list = section.list {
                    listView(section, list: list, answer: answer)
                }
                EditorProblems(problems: answer.general(section.key))
            }
        }
    }

    private func listView(_ section: JobEditorSection, list: JobEditorList, answer: JobEditorAnswer) -> some View {
        let items = draft?.items(section.key) ?? []
        let forms = answer.itemForms(section.key, answered: shown.answered)
        return VStack(alignment: .leading, spacing: 12) {
            if items.isEmpty {
                Text(list.empty).font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            ForEach(items) { item in
                // The form and problems the hub gave this item, found by the item itself, not by
                // where it now sits in the list.
                let placed = forms[item.id]
                VStack(alignment: .leading, spacing: 12) {
                    HStack {
                        if let placed {
                            Text(placed.form.title).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                        } else {
                            HStack(spacing: 8) {
                                Spinner(size: 11)
                                Text(answer.words.waiting).font(Typeface.caption).foregroundStyle(Palette.secondary)
                            }
                        }
                        Spacer()
                        Button {
                            removeItem(section.key, id: item.id)
                        } label: {
                            Label(list.removeTitle, systemImage: "minus.circle").labelStyle(.iconOnly)
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(Palette.secondary)
                        .help(list.removeTitle)
                    }
                    if let placed {
                        EditorFields(fields: placed.form.fields, words: answer.words, values: itemBinding(section.key, id: item.id),
                                     findings: { key in answer.findings(section.key, item: placed.index, field: key) })
                        if let rows = placed.form.rows {
                            EditorRows(rows: rows, values: rowsBinding(section.key, id: item.id),
                                       problems: answer.findings(section.key, item: placed.index, field: "rows"))
                        }
                        EditorProblems(problems: answer.general(section.key, item: placed.index))
                    }
                }
                .padding(14)
                .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well.opacity(0.6)))
                .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).strokeBorder(Palette.hairline))
            }
            Button {
                addItem(section.key)
            } label: {
                Label(list.addTitle, systemImage: "plus")
            }
            .buttonStyle(GhostButtonStyle())
            .disabled(items.count >= list.max)
        }
    }

    // MARK: Footer

    /// The ready words are shown, and Record offered, only for the draft the hub has answered, as it
    /// stands now.
    private func footer(answerShown: Bool) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let recordFailure { JobRefusal(banner: recordFailure) }
            // A failed check: the answer above is for an earlier draft, so its ready words are not shown.
            if let failure, answer != nil { JobRefusal(banner: failure) }
            HStack(alignment: .center, spacing: 12) {
                if let answer, answerShown {
                    Image(systemName: answer.ready ? "checkmark.circle" : "exclamationmark.triangle")
                        .foregroundStyle(answer.ready ? Palette.positive : Palette.warning)
                    Text(answer.readyText).font(Typeface.caption).foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true)
                } else if let answer, failure == nil {
                    // A change the hub has not answered yet: its words on the earlier draft are not shown.
                    Spinner(size: 11)
                    Text(answer.words.checking).font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                Spacer(minLength: 12)
                // No Escape shortcut: one key press would drop the whole draft, which is saved nowhere.
                Button("Cancel") { dismiss() }.buttonStyle(GhostButtonStyle()).disabled(recording)
                Button {
                    Task { await record() }
                } label: {
                    BusyLabel(title: answer?.recordTitle ?? "", systemImage: "square.and.arrow.down", busy: recording)
                }
                .buttonStyle(AccentButtonStyle())
                .disabled(!shown.recordable(answer, shown: answerShown, checking: checking) || recording)
            }
        }
        .padding(.horizontal, 22).padding(.vertical, 14)
        .background(Palette.card)
    }

    // MARK: Talking to the hub

    private func load() async {
        let outcome: JobEditorOutcome
        switch start {
        case .new: outcome = await store.jobEditorAnswer(nil)
        case .version(let job, let version): outcome = await store.jobEditorAnswer(from: job, version: version)
        }
        switch outcome {
        case .answer(let loaded):
            answer = loaded
            draft = loaded.draft
            shown = JobEditorCheck(answered: loaded.draft, answeredSeqs: seqs)
        case .failed(let banner):
            failure = banner
        }
    }

    /// Asks the hub about the draft a moment after the last change, so typing is not interrupted. A
    /// check overtaken by a newer one is cancelled, which stops its `lsh` call, and only the newest
    /// check hides the spinner and shows its answer.
    private func check(waiting: Bool = true) async {
        guard let sent = draft, !recording else { return }
        let asked = seqs
        if shown.current(sent, seqs: asked) {
            // Back to the draft the shown answer is for: that answer is current again.
            failure = nil
            return
        }
        if waiting {
            try? await Task.sleep(nanoseconds: 350_000_000)
            guard !Task.isCancelled, sent == draft else { return }
        }
        generation += 1
        let mine = generation
        checking = true
        let outcome = await store.jobEditorAnswer(sent)
        guard mine == generation else { return }
        checking = false
        guard !Task.isCancelled, sent == draft else { return }
        switch outcome {
        case .answer(let checked):
            answer = checked
            shown = JobEditorCheck(answered: sent, answeredSeqs: asked)
            failure = nil
            // A change after a refused Record: the refusal was about the draft before it.
            if waiting { recordFailure = nil }
        case .failed(let banner):
            failure = banner
        }
    }

    private func record() async {
        guard let draft else { return }
        recording = true
        recordFailure = nil
        let done = await store.recordJobDraft(draft)
        if done {
            onRecorded()
            dismiss()
        } else {
            recording = false
            recordFailure = store.failureBanner
            // The hub refused what it had called ready, so something changed in the hub meanwhile: ask
            // again, so each field and Record show the hub's answer now.
            shown = JobEditorCheck()
            await check(waiting: false)
        }
    }

    // MARK: Bindings into the draft

    private func valuesBinding() -> Binding<[String: String]> {
        Binding(get: { draft?.values ?? [:] }, set: { draft?.values = $0 })
    }

    private func itemBinding(_ section: String, id: UUID) -> Binding<[String: String]> {
        Binding(get: { item(section, id)?.values ?? [:] }, set: { setItem(section, id, \.values, $0) })
    }

    private func rowsBinding(_ section: String, id: UUID) -> Binding<[[String]]> {
        Binding(get: { item(section, id)?.rows ?? [] }, set: { setItem(section, id, \.rows, $0) })
    }

    private func item(_ section: String, _ id: UUID) -> JobEditorItem? {
        draft?.items(section).first { $0.id == id }
    }

    /// Changes one part of one item in place, on every keystroke in it.
    private func setItem<T>(_ section: String, _ id: UUID, _ part: WritableKeyPath<JobEditorItem, T>, _ value: T) {
        guard let index = draft?.lists[section]?.firstIndex(where: { $0.id == id }) else { return }
        draft?.lists[section]?[index][keyPath: part] = value
    }

    private func editItems(_ section: String, _ change: (inout [JobEditorItem]) -> Void) {
        guard var items = draft?.items(section) else { return }
        change(&items)
        draft?.setItems(section, items)
    }

    private func addItem(_ section: String) {
        editItems(section) { $0.append(JobEditorItem()) }
    }

    private func removeItem(_ section: String, id: UUID) {
        editItems(section) { $0.removeAll { $0.id == id } }
    }
}

// MARK: - Fields

/// The hub's fields in its order, neighbours on one row grouped under the row's name, each with the
/// problems the hub placed on it.
private struct EditorFields: View {
    let fields: [JobEditorField]
    let words: JobEditorWords
    @Binding var values: [String: String]
    let findings: (String) -> [String]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(JobEditorField.groups(fields)) { group in
                if let row = group.row {
                    VStack(alignment: .leading, spacing: 6) {
                        MonoLabel(row, color: Palette.secondary)
                        HStack(alignment: .top, spacing: 10) {
                            ForEach(group.fields, id: \.key) { field in fieldView(field, inRow: true) }
                        }
                    }
                } else {
                    ForEach(group.fields, id: \.key) { field in fieldView(field, inRow: false) }
                }
            }
        }
    }

    private func fieldView(_ field: JobEditorField, inRow: Bool) -> EditorField {
        EditorField(field: field, words: words, text: binding(field.key), problems: findings(field.key), inRow: inRow)
    }

    private func binding(_ key: String) -> Binding<String> {
        Binding(get: { values[key] ?? "" }, set: { values[key] = $0 })
    }
}

private struct EditorField: View {
    let field: JobEditorField
    let words: JobEditorWords
    @Binding var text: String
    let problems: [String]
    let inRow: Bool
    /// Wide enough for a row field's label with its unit and the hub's optional mark on one line.
    static let rowWidth: CGFloat = 196

    private var label: String {
        var label = field.label
        if let unit = field.unit { label += " · \(unit)" }
        if !field.required && field.kind != "toggle" && !words.optional.isEmpty { label += " · \(words.optional)" }
        return label
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            switch field.kind {
            case "toggle":
                Toggle(isOn: Binding(get: { text == field.on }, set: { text = ($0 ? field.on : field.off) ?? "" })) {
                    Text(field.label).font(Typeface.ui(12.5)).foregroundStyle(Palette.text)
                }
                .toggleStyle(.checkbox)
            case "choice":
                LabeledField(label: label) {
                    Picker("", selection: $text) {
                        Text(words.choose).tag("")
                        if !text.isEmpty && !field.choices.contains(where: { $0.value == text }) {
                            Text(text).tag(text)
                        }
                        ForEach(field.choices, id: \.value) { choice in Text(choice.title).tag(choice.value) }
                    }
                    .labelsHidden()
                    .frame(maxWidth: 460, alignment: .leading)
                    if let detail = field.choices.first(where: { $0.value == text })?.detail {
                        Text(detail).font(Typeface.caption).foregroundStyle(Palette.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            default:
                LabeledField(label: label) {
                    TextField("", text: $text)
                        .fieldStyle()
                        .font(field.kind == "text" ? Typeface.ui(12.5) : Typeface.mono(12))
                        .overlay(RoundedRectangle(cornerRadius: max(Metric.smallRadius - 1, 0), style: .continuous)
                            .strokeBorder(problems.isEmpty ? Color.clear : Palette.warning, lineWidth: 1))
                        .frame(maxWidth: inRow ? Self.rowWidth : (field.kind == "text" ? 360 : 180), alignment: .leading)
                }
            }
            if let help = field.help {
                Text(help).font(Typeface.caption).foregroundStyle(Palette.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            EditorProblems(problems: problems)
        }
        .frame(maxWidth: inRow ? Self.rowWidth : nil, alignment: .leading)
    }
}

/// A table of rows as the hub describes its columns, with add and remove.
private struct EditorRows: View {
    let rows: JobEditorRows
    @Binding var values: [[String]]
    let problems: [String]

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            MonoLabel(rows.title, color: Palette.secondary)
            if let help = rows.help {
                Text(help).font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
            }
            if !values.isEmpty {
                HStack(alignment: .bottom, spacing: 8) {
                    Text("").frame(width: 22)
                    ForEach(rows.columns, id: \.key) { column in
                        MonoLabel(column.unit.map { "\(column.label) · \($0)" } ?? column.label, lines: 2)
                            .frame(width: 150, alignment: .leading)
                    }
                }
            }
            // Drawn as they scroll into view: a drill may have up to the hub's limit of holes.
            LazyVStack(alignment: .leading, spacing: 6) {
            ForEach(values.indices, id: \.self) { index in
                HStack(spacing: 8) {
                    Text("\(index + 1)").font(Typeface.mono(11)).foregroundStyle(Palette.tertiary).frame(width: 22, alignment: .trailing)
                    ForEach(rows.columns.indices, id: \.self) { column in
                        TextField("", text: cell(index, column)).fieldStyle().font(Typeface.mono(12)).frame(width: 150)
                    }
                    Button {
                        values.remove(at: index)
                    } label: {
                        Image(systemName: "minus.circle")
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(Palette.secondary)
                }
            }
            }
            Button {
                values.append(Array(repeating: "", count: rows.columns.count))
            } label: {
                Label(rows.addTitle, systemImage: "plus")
            }
            .buttonStyle(GhostButtonStyle())
            .disabled(values.count >= rows.max)
            EditorProblems(problems: problems)
        }
    }

    private func cell(_ row: Int, _ column: Int) -> Binding<String> {
        Binding(get: {
            row < values.count && column < values[row].count ? values[row][column] : ""
        }, set: { text in
            guard row < values.count else { return }
            var updated = values[row]
            while updated.count <= column { updated.append("") }
            updated[column] = text
            values[row] = updated
        })
    }
}

/// The hub's problems, word for word, one line each.
private struct EditorProblems: View {
    let problems: [String]

    var body: some View {
        ForEach(problems, id: \.self) { problem in
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "exclamationmark.triangle.fill").font(.system(size: 9)).foregroundStyle(Palette.warning)
                Text(problem).font(Typeface.caption).foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
        }
    }
}
