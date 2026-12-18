import SwiftUI

// The views of a form the hub describes, shared by the job editor and the machine setup sheet: the
// hub's fields in its order, a table of rows, and the hub's problems word for word. Every label,
// unit, choice, help and problem is the hub's; these views only draw them and keep what was typed.

// MARK: - Fields

/// The hub's fields in its order, neighbours on one row grouped under the row's name, each with the
/// problems the hub placed on it.
struct EditorFields: View {
    let fields: [JobEditorField]
    let words: JobEditorWords
    @Binding var values: [String: String]
    let findings: (String) -> [String]
    /// What a field's action button does; nil where the form offers none.
    var onAction: ((JobEditorAction) -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(JobEditorField.groups(fields)) { group in
                if let row = group.row {
                    VStack(alignment: .leading, spacing: 6) {
                        MonoLabel(row, color: Palette.secondary)
                        // Labels may wrap in a narrow row; the inputs stay on one line.
                        HStack(alignment: .fieldTop, spacing: 10) {
                            ForEach(group.fields, id: \.key) { field in fieldView(field, inRow: true) }
                        }
                        // The fields' help under the row, at the row's width, not squeezed under each field.
                        ForEach(JobEditorField.rowHelp(group.fields), id: \.self) { help in
                            Text(help).font(Typeface.caption).foregroundStyle(Palette.tertiary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                } else {
                    ForEach(group.fields, id: \.key) { field in fieldView(field, inRow: false) }
                }
            }
        }
    }

    private func fieldView(_ field: JobEditorField, inRow: Bool) -> EditorField {
        EditorField(field: field, words: words, text: binding(field.key), problems: findings(field.key), inRow: inRow,
                    onAction: onAction)
    }

    private func binding(_ key: String) -> Binding<String> {
        Binding(get: { values[key] ?? "" }, set: { values[key] = $0 })
    }
}

struct EditorField: View {
    let field: JobEditorField
    let words: JobEditorWords
    @Binding var text: String
    let problems: [String]
    let inRow: Bool
    var onAction: ((JobEditorAction) -> Void)? = nil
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
                LabeledField(label: label, lines: inRow ? 3 : 1) {
                    // Left blank, the hub reads its fill, so the empty choice carries the hub's words
                    // naming it. Every choice the hub sent is listed, so the fill's own can be chosen.
                    let filled = field.fill?.value
                    Picker("", selection: $text) {
                        Text(field.fill?.title ?? words.choose).tag("")
                        if !text.isEmpty && !field.choices.contains(where: { $0.value == text }) {
                            Text(text).tag(text)
                        }
                        ForEach(field.choices, id: \.value) { choice in Text(choice.title).tag(choice.value) }
                    }
                    .labelsHidden()
                    .frame(maxWidth: 460, alignment: .leading)
                    .alignmentGuide(.fieldTop) { $0[.top] }
                    if let detail = field.choices.first(where: { $0.value == (text.isEmpty ? filled ?? "" : text) })?.detail {
                        Text(detail).font(Typeface.caption).foregroundStyle(Palette.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    // Left blank, the hub reads its fill: where it comes from.
                    if text.isEmpty, let fill = field.fill {
                        Text(fill.from).font(Typeface.caption).foregroundStyle(Palette.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            default:
                LabeledField(label: label, lines: inRow ? 3 : 1) {
                    TextField("", text: $text, prompt: field.fill.map { Text($0.value) })
                        .fieldStyle()
                        .font(field.kind == "text" ? Typeface.ui(12.5) : Typeface.mono(12))
                        .overlay(RoundedRectangle(cornerRadius: max(Metric.smallRadius - 1, 0), style: .continuous)
                            .strokeBorder(problems.isEmpty ? Color.clear : Palette.warning, lineWidth: 1))
                        .frame(maxWidth: inRow ? Self.rowWidth : (field.kind == "text" ? 360 : 180), alignment: .leading)
                        .alignmentGuide(.fieldTop) { $0[.top] }
                    // Left blank, the hub reads its fill, shown in the field: where it comes from.
                    if text.isEmpty, let fill = field.fill {
                        Text(fill.from).font(Typeface.caption).foregroundStyle(Palette.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    // Typed over the fill: the hub's note, and its button that clears the field so
                    // the fill is read instead.
                    if let typed = field.fill?.typedOverNote(text) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text(typed.note).font(Typeface.caption).foregroundStyle(Palette.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                            Button(typed.use) { text = "" }
                                .buttonStyle(GhostButtonStyle(compact: true))
                                .fixedSize()
                        }
                    }
                }
            }
            ForEach(field.facts, id: \.label) { fact in
                Text("\(fact.label): \(fact.value)").font(Typeface.caption).foregroundStyle(Palette.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let help = field.help, !inRow {
                Text(help).font(Typeface.caption).foregroundStyle(Palette.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            EditorProblems(problems: problems)
            if let action = field.action, let onAction {
                Button {
                    onAction(action)
                } label: {
                    Label(action.title, systemImage: "plus.square.on.square")
                }
                .buttonStyle(GhostButtonStyle(compact: true))
                .fixedSize()
            }
        }
        .frame(maxWidth: inRow ? Self.rowWidth : nil, alignment: .leading)
    }
}

/// A table of rows as the hub describes its columns, with add and remove.
struct EditorRows: View {
    /// A cell is as wide as the room allows up to the most, so four columns fit the narrowest sheet.
    static let cellMin: CGFloat = 84
    static let cellMax: CGFloat = 150
    let rows: JobEditorRows
    @Binding var values: [[String]]
    let problems: [String]
    private let externalIDs: Binding<[UUID]>?
    @State private var localIDs: [UUID]

    init(rows: JobEditorRows, values: Binding<[[String]]>, problems: [String]) {
        self.rows = rows
        self._values = values
        self.problems = problems
        self.externalIDs = nil
        self._localIDs = State(initialValue: values.wrappedValue.map { _ in UUID() })
    }

    init(rows: JobEditorRows, item: Binding<JobEditorItem>, problems: [String]) {
        self.rows = rows
        self._values = Binding(get: { item.wrappedValue.rows }, set: { item.wrappedValue.rows = $0 })
        self.problems = problems
        self.externalIDs = Binding(get: { item.wrappedValue.rowIDs }, set: { item.wrappedValue.rowIDs = $0 })
        self._localIDs = State(initialValue: [])
    }

    /// The row identities: the item's own when editing an item, else ones kept by this view.
    private var ids: Binding<[UUID]> { externalIDs ?? $localIDs }

    private var entries: [JobEditorItem.IdentifiedRow] {
        let ids = ids.wrappedValue
        return values.indices.map { idx in
            JobEditorItem.IdentifiedRow(id: idx < ids.count ? ids[idx] : UUID(), index: idx)
        }
    }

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
                            .frame(minWidth: Self.cellMin, maxWidth: Self.cellMax, alignment: .leading)
                    }
                    // The width of a row's remove button, so the headings sit over their cells.
                    Image(systemName: "minus.circle").hidden()
                }
            }
            // Drawn as they scroll into view: a drill may have up to the hub's limit of holes.
            LazyVStack(alignment: .leading, spacing: 6) {
                ForEach(entries) { entry in
                    HStack(spacing: 8) {
                        Text("\(entry.index + 1)").font(Typeface.mono(11)).foregroundStyle(Palette.tertiary).frame(width: 22, alignment: .trailing)
                        ForEach(rows.columns.indices, id: \.self) { column in
                            TextField("", text: cell(entry.id, entry.index, column)).fieldStyle().font(Typeface.mono(12))
                                .frame(minWidth: Self.cellMin, maxWidth: Self.cellMax)
                        }
                        Button {
                            removeRow(id: entry.id, fallbackIndex: entry.index)
                        } label: {
                            Image(systemName: "minus.circle")
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(Palette.secondary)
                    }
                }
            }
            Button {
                appendRow()
            } label: {
                Label(rows.addTitle, systemImage: "plus")
            }
            .buttonStyle(GhostButtonStyle())
            .disabled(values.count >= rows.max)
            EditorProblems(problems: problems)
        }
        .onChange(of: values.count) { newCount in
            guard externalIDs == nil else { return }
            syncLocalIDs(to: newCount)
        }
    }

    private func syncLocalIDs(to count: Int) {
        if localIDs.count < count {
            localIDs.append(contentsOf: (localIDs.count..<count).map { _ in UUID() })
        } else if localIDs.count > count {
            localIDs.removeLast(localIDs.count - count)
        }
    }

    private func appendRow() {
        let blank = Array(repeating: "", count: rows.columns.count)
        var updated = ids.wrappedValue
        if updated.count < values.count { updated.append(contentsOf: (updated.count..<values.count).map { _ in UUID() }) }
        updated.append(UUID())
        ids.wrappedValue = updated
        values.append(blank)
    }

    private func removeRow(id rowID: UUID, fallbackIndex: Int) {
        var updated = ids.wrappedValue
        let idx = updated.firstIndex(of: rowID) ?? fallbackIndex
        guard idx < values.count else { return }
        if idx < updated.count { updated.remove(at: idx) }
        ids.wrappedValue = updated
        values.remove(at: idx)
    }

    private func cell(_ rowID: UUID, _ fallbackIndex: Int, _ column: Int) -> Binding<String> {
        Binding(get: {
            let idx = ids.wrappedValue.firstIndex(of: rowID) ?? fallbackIndex
            return idx < values.count && column < values[idx].count ? values[idx][column] : ""
        }, set: { text in
            let idx = ids.wrappedValue.firstIndex(of: rowID) ?? fallbackIndex
            guard idx < values.count else { return }
            var updated = values[idx]
            while updated.count <= column { updated.append("") }
            updated[column] = text
            values[idx] = updated
        })
    }
}

/// The hub's problems, word for word, one line each.
/// A section's facts as the hub words them, in a well.
struct EditorFacts: View {
    let facts: [JobEditorFact]

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(facts, id: \.label) { fact in
                KeyValueRow(key: fact.label, value: fact.value, mono: false)
            }
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
    }
}

struct EditorProblems: View {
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
