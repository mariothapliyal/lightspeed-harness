import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct ImportSheet: View {
    let request: ImportRequest
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accent) private var accent

    @State private var file: URL?
    @State private var name = ""
    @State private var partID = ""
    @State private var idEdited = false
    /// Fields the person has typed in. The others follow the file and the chosen part.
    @State private var nameEdited = false
    @State private var materialEdited = false
    @State private var quantityEdited = false
    @State private var target: String = ImportSheet.newPart
    @State private var material = ""
    @State private var quantity = ""
    @State private var stlUnit: STLUnit?
    @State private var dropHover = false
    /// Set when a dropped file was not STEP or STL, so the drop is not silently ignored.
    @State private var dropNotice: String?

    private static let newPart = "__new__"

    private var isSTL: Bool { file?.pathExtension.lowercased() == "stl" }
    private var existing: PartRecord? { target == Self.newPart ? nil : store.state.part(target) }
    private var idTaken: Bool { existing == nil && store.state.part(partID) != nil }

    private var problem: String? {
        guard file != nil else { return "Choose a STEP or STL file." }
        if existing == nil {
            if name.trimmingCharacters(in: .whitespaces).isEmpty { return "Give the part a name." }
            if partID.isEmpty { return "Give the part an identifier." }
            if !Format.isIdentifier(partID) { return "The identifier must be 1 to 64 characters from a to z, 0 to 9, - and _." }
            if idTaken { return "A part called \(partID) already exists. Add a revision to it instead." }
        }
        if isSTL && stlUnit == nil { return "Choose the unit the STL was exported in." }
        if !quantity.isEmpty && (Int(quantity) ?? 0) <= 0 { return "Quantity must be a whole number above zero." }
        return nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            Divided()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    dropZone
                    targetPicker
                    if existing == nil { identity }
                    details
                    if isSTL { unitPicker }
                }
                .padding(22)
            }
            Divided()
            footer
        }
        .frame(width: 560, height: 640)
        .background(Palette.card)
        .onAppear(perform: prefill)
    }

    private var header: some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Import part").font(Typeface.title).foregroundStyle(Palette.text)
                Text("The file is stored by its hash, recorded as a revision, then inspected. Your original file is not changed.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer()
            IconButton(systemImage: "xmark", label: "Close") { dismiss() }
        }
        .padding(22)
    }

    private var dropZone: some View {
        Button(action: choose) {
            HStack(spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: 10, style: .continuous).fill(accent.opacity(0.12)).frame(width: 44, height: 44)
                    Image(systemName: file == nil ? "square.and.arrow.down" : "cube")
                        .font(.system(size: 18, weight: .medium)).foregroundStyle(accent)
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text(file?.lastPathComponent ?? "Drop a STEP or STL file, or click to choose")
                        .font(Typeface.ui(13, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                    Text(fileCaption).font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary).lineLimit(1)
                }
                Spacer()
                if file != nil {
                    Text("Change").font(Typeface.ui(12, .medium)).foregroundStyle(accent)
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(dropHover ? accent.opacity(0.08) : Palette.well))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(dropHover ? accent : Palette.hairlineStrong, style: StrokeStyle(lineWidth: 1, dash: file == nil ? [5, 4] : []))
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onDrop(of: [.fileURL], isTargeted: $dropHover, perform: handleDrop)
        .accessibilityLabel(file == nil ? "Choose a part file" : "Change part file")
    }

    private var fileCaption: String {
        guard let file else { return "STEP (.step, .stp) or STL (.stl)" }
        let size = (try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize).map {
            ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file)
        } ?? ""
        let kind = isSTL ? "STL MESH" : "STEP MODEL"
        return "\(kind) · \(size)"
    }

    private var targetPicker: some View {
        LabeledField(label: "Add to") {
            Picker("Add to", selection: $target) {
                Text("A new part").tag(Self.newPart)
                if !store.state.parts.isEmpty {
                    Divider()
                    ForEach(store.state.parts) { part in
                        Text("New revision of \(part.name)").tag(part.id)
                    }
                }
            }
            .labelsHidden()
            .frame(maxWidth: .infinity, alignment: .leading)
            .onChange(of: target) { _ in prefillFromTarget() }
        }
    }

    private var identity: some View {
        HStack(alignment: .top, spacing: 12) {
            LabeledField(label: "Part name") {
                TextField("Pump bracket", text: Binding(get: { name }, set: { name = $0; nameEdited = true }))
                    .fieldStyle()
                    .onChange(of: name) { value in if !idEdited { partID = Format.slug(value) } }
            }
            LabeledField(label: "Identifier") {
                TextField("pump-bracket", text: Binding(get: { partID }, set: { partID = $0; idEdited = true }))
                    .fieldStyle()
                    .font(Typeface.mono(12))
            }
            .frame(width: 190)
        }
    }

    private var details: some View {
        HStack(alignment: .top, spacing: 12) {
            LabeledField(label: "Material (optional)") {
                HStack(spacing: 6) {
                    TextField("6061-T6", text: Binding(get: { material }, set: { material = $0; materialEdited = true })).fieldStyle()
                    if !knownMaterials.isEmpty {
                        Menu {
                            ForEach(knownMaterials, id: \.self) { value in
                                Button(value) { material = value; materialEdited = true }
                            }
                        } label: {
                            Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                        }
                        .menuStyle(.borderlessButton)
                        .fixedSize()
                        .help("Materials the shop has declared")
                    }
                }
            }
            LabeledField(label: "Quantity (optional)") {
                TextField("10", text: Binding(get: { quantity }, set: { quantity = $0; quantityEdited = true }))
                    .fieldStyle().font(Typeface.mono(12))
            }
            .frame(width: 130)
        }
    }

    private var knownMaterials: [String] {
        Set(store.profiles.flatMap(\.materials) + (store.priceBook.map { Array($0.materials.keys) } ?? [])).sorted()
    }

    private var unitPicker: some View {
        LabeledField(label: "STL export unit · required") {
            VStack(alignment: .leading, spacing: 8) {
                STLUnitPicker(selection: $stlUnit)
                Text("STL files carry no unit. Pick the one used when the file was exported; the harness never guesses it.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var footer: some View {
        HStack(spacing: 10) {
            if let dropNotice {
                Image(systemName: "exclamationmark.triangle").font(.system(size: 11)).foregroundStyle(Palette.warning)
                Text(dropNotice).font(Typeface.caption).foregroundStyle(Palette.warning).lineLimit(2)
            } else if let problem {
                Image(systemName: "info.circle").font(.system(size: 11)).foregroundStyle(Palette.tertiary)
                Text(problem).font(Typeface.caption).foregroundStyle(Palette.secondary).lineLimit(2)
            }
            Spacer()
            Button("Cancel") { dismiss() }
                .buttonStyle(GhostButtonStyle())
                .keyboardShortcut(.cancelAction)
            Button {
                submit()
            } label: {
                Label(existing == nil ? "Import and inspect" : "Add revision and inspect", systemImage: "arrow.right")
            }
            .buttonStyle(AccentButtonStyle())
            .keyboardShortcut(.defaultAction)
            .disabled(problem != nil || store.isBusy("import"))
        }
        .padding(.horizontal, 22)
        .padding(.vertical, 14)
    }

    // MARK: Actions

    private func prefill() {
        if let existingPart = request.existingPart { target = existingPart }
        if let file = request.file { select(file) }
        prefillFromTarget()
    }

    /// Material and quantity follow the chosen part's latest revision until the person types
    /// their own, and clear again for a new part.
    private func prefillFromTarget() {
        let latest = existing.flatMap { store.state.latestRevision(of: $0) }
        if !materialEdited { material = latest?.material ?? "" }
        if !quantityEdited { quantity = latest?.quantity.map(String.init) ?? "" }
        nameFromFile()
    }

    private func select(_ url: URL) {
        dropNotice = nil
        file = url
        stlUnit = nil
        nameFromFile()
    }

    /// A new part is named after its file until the person types a name.
    private func nameFromFile() {
        guard existing == nil, !nameEdited, let file else { return }
        let base = file.deletingPathExtension().lastPathComponent
            .replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: "-", with: " ")
        name = base.prefix(1).uppercased() + base.dropFirst()
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = ["step", "stp", "stl"].compactMap { UTType(filenameExtension: $0) }
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.message = "Choose a STEP or STL file to import"
        if panel.runModal() == .OK, let url = panel.url { select(url) }
    }

    private func handleDrop(_ providers: [NSItemProvider]) -> Bool {
        guard let provider = providers.first else { return false }
        _ = provider.loadObject(ofClass: URL.self) { url, _ in
            Task { @MainActor in
                guard let url, ["step", "stp", "stl"].contains(url.pathExtension.lowercased()) else {
                    dropNotice = "\(url?.lastPathComponent ?? "That file") is not a STEP or STL file, so it was not taken."
                    return
                }
                dropNotice = nil
                select(url)
            }
        }
        return true
    }

    private func submit() {
        guard let file, problem == nil else { return }
        let draft = ImportDraft(
            file: file,
            name: existing?.name ?? name.trimmingCharacters(in: .whitespaces),
            partID: existing?.id ?? partID,
            material: material.trimmingCharacters(in: .whitespaces).isEmpty ? nil : material.trimmingCharacters(in: .whitespaces),
            quantity: Int(quantity),
            stlUnit: isSTL ? stlUnit : nil,
            existingPart: existing?.id
        )
        dismiss()
        Task { await store.importPart(draft) }
    }
}

/// The unit an STL was exported in. It starts unset: the harness never guesses it.
struct STLUnitPicker: View {
    @Binding var selection: STLUnit?

    var body: some View {
        Segmented(options: [(STLUnit?.none, "—")] + STLUnit.allCases.map { (Optional($0), $0.label.uppercased()) },
                  selection: $selection)
    }
}
