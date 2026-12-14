import SwiftUI

// The shop record sheets the hub describes: a machine setup of a shop machine, from nothing or from
// a declared one (`lsh job setup-form`), and material force data (`lsh job material-form`). The hub
// describes every section, field, fill, choice, unit and word; the app draws them with the job
// editor's views, sends what was typed back after each change, and shows each problem against its
// field. Declare sends the draft with `--declare`, which declares exactly the record the hub's
// answer names, through `job.declare_setup` or `job.declare_material_forces` and its own checks.
// Everything runs as the shop. The app checks nothing and decides nothing.

/// What a shop record sheet is opened for, and what its draft starts with.
enum ShopForm: Equatable {
    /// A machine setup; its draft starts with the machine chosen, or filled from a declared setup.
    case setup(machine: String?, from: String?)
    /// Material force data; its draft starts with the material chosen when one is named.
    case forces(material: String?)

    var kind: ShopFormKind {
        switch self {
        case .setup: .setup
        case .forces: .forces
        }
    }

    /// The draft's value the sheet presets, by the hub's field key.
    var preset: (key: String, value: String)? {
        switch self {
        case .setup(let machine?, .none): ("machine", machine)
        case .forces(let material?): ("material", material)
        default: nil
        }
    }
}

struct MachineSetupSheet: View {
    let form: ShopForm
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var draft: JobEditorDraft?
    @State private var answer: JobEditorAnswer?
    @State private var shown = JobEditorCheck()
    @State private var failure: Banner?
    @State private var checking = false
    @State private var generation = 0
    @State private var declaring = false
    @State private var declareFailure: Banner?
    @State private var actionSheet: JobEditorActionSheet?

    private struct CheckKey: Equatable {
        let draft: JobEditorDraft?
        let seqs: [Int]
    }

    /// The form reads the shop only.
    private var seqs: [Int] { [store.shopState.seq] }

    var body: some View {
        let answerShown = shown.showsAnswer(draft, seqs: seqs, failed: failure != nil)
        ToolSheetFrame(title: answer?.words.title ?? "", message: message(answerShown: answerShown), width: 760) {
            content
                .frame(height: 540)
            footer(answerShown: answerShown)
        }
        .interactiveDismissDisabled(declaring)
        .task { await load() }
        .task(id: CheckKey(draft: draft, seqs: seqs)) { await check() }
        // Declared in the shop on top of this sheet, such as the stock record force data needs: the
        // shop's log moves, so the sheet asks again.
        .sheet(item: $actionSheet) { sheet in JobEditorActionView(sheet: sheet).environmentObject(store) }
    }

    private func message(answerShown: Bool) -> String {
        guard let answer else { return "" }
        return answerShown ? answer.summary : answer.words.checking
    }

    @ViewBuilder private var content: some View {
        if let failure, answer == nil {
            VStack(alignment: .leading) {
                JobRefusal(banner: failure)
                Spacer()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        } else if let answer, draft != nil {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    ForEach(answer.notes, id: \.self) { note in
                        AlertRow(text: note, tone: .neutral)
                    }
                    ForEach(answer.sections) { section in
                        sectionView(section, answer: answer)
                    }
                }
                .padding(.vertical, 4)
                .padding(.trailing, 12)
            }
            .disabled(declaring)
        } else {
            VStack { Spacer(); Spinner(); Spacer() }.frame(maxWidth: .infinity)
        }
    }

    private func sectionView(_ section: JobEditorSection, answer: JobEditorAnswer) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(section.title).font(Typeface.headline).foregroundStyle(Palette.text)
            if let note = section.note {
                Text(note).font(Typeface.caption).foregroundStyle(Palette.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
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
                }, onAction: { actionSheet = JobEditorActionSheet($0) })
            }
            if let rows = section.rows, let key = rows.key {
                EditorRows(rows: rows, values: rowsBinding(key), problems: answer.findings(section.key, field: "rows"))
            }
            EditorProblems(problems: answer.general(section.key))
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well.opacity(0.6)))
        .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).strokeBorder(Palette.hairline))
    }

    /// The ready words are shown, and Declare offered, only for the draft the hub has answered, as it
    /// stands now.
    private func footer(answerShown: Bool) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            if let declareFailure { JobRefusal(banner: declareFailure) }
            if let failure, answer != nil { JobRefusal(banner: failure) }
            HStack(alignment: .center, spacing: 12) {
                if let answer, answerShown {
                    Image(systemName: answer.ready ? "checkmark.circle" : "exclamationmark.triangle")
                        .foregroundStyle(answer.ready ? Palette.positive : Palette.warning)
                    Text(answer.readyText).font(Typeface.caption).foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true)
                } else if let answer, failure == nil {
                    Spinner(size: 11)
                    Text(answer.words.checking).font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                Spacer(minLength: 12)
                Button("Cancel") { dismiss() }.buttonStyle(GhostButtonStyle()).disabled(declaring)
                Button {
                    Task { await declare() }
                } label: {
                    BusyLabel(title: answer?.recordTitle ?? "", systemImage: form.kind == .setup ? "gearshape.2" : "scalemass",
                              busy: declaring)
                }
                .buttonStyle(AccentButtonStyle())
                .disabled(!shown.recordable(answer, shown: answerShown, checking: checking) || declaring)
            }
        }
    }

    // MARK: Talking to the hub

    private func load() async {
        let outcome = if case .setup(_, let from?) = form {
            await store.setupFormAnswer(from: from)
        } else {
            await store.shopFormAnswer(form.kind, nil)
        }
        switch outcome {
        case .answer(let loaded):
            answer = loaded
            shown = JobEditorCheck(answered: loaded.draft, answeredSeqs: seqs)
            var start = loaded.draft
            // Opened for a machine or a material: the draft starts with it chosen, and the hub is
            // asked again.
            if let preset = form.preset { start?.values[preset.key] = preset.value }
            draft = start
        case .failed(let banner):
            failure = banner
        }
    }

    /// Asks the hub about the draft 0.35 s after the last change, as the job editor does.
    private func check(waiting: Bool = true) async {
        guard let sent = draft, !declaring else { return }
        let asked = seqs
        if shown.current(sent, seqs: asked) {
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
        let outcome = await store.shopFormAnswer(form.kind, sent)
        guard mine == generation else { return }
        checking = false
        guard !Task.isCancelled, sent == draft else { return }
        switch outcome {
        case .answer(let checked):
            answer = checked
            shown = JobEditorCheck(answered: sent, answeredSeqs: asked)
            failure = nil
            if waiting { declareFailure = nil }
        case .failed(let banner):
            failure = banner
        }
    }

    private func declare() async {
        guard let draft else { return }
        declaring = true
        declareFailure = nil
        let done = await store.declareShopForm(form.kind, draft)
        if done {
            dismiss()
        } else {
            declaring = false
            declareFailure = store.failureBanner
            // The hub refused what it had called ready: ask again, so each field shows its answer now.
            shown = JobEditorCheck()
            await check(waiting: false)
        }
    }

    // MARK: Bindings into the draft

    private func valuesBinding() -> Binding<[String: String]> {
        Binding(get: { draft?.values ?? [:] }, set: { draft?.values = $0 })
    }

    private func rowsBinding(_ key: String) -> Binding<[[String]]> {
        Binding(get: { draft?.sectionRows(key) ?? [] }, set: { draft?.rows[key] = $0 })
    }
}
