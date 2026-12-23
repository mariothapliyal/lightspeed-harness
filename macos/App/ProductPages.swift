import AppKit
import SwiftUI
import UniformTypeIdentifiers

// Products: a product is a list of exact items. These screens show what the
// hub holds and computes. They decide nothing themselves.

extension Tone {
    static func forRoute(_ route: String) -> Tone { route == "make" ? .neutral : .accent }

    static func forBasis(_ basis: String) -> Tone {
        switch basis {
        case "quoted", "offered": .positive
        case "estimated": .warning
        default: .critical
        }
    }

    static func forBuildStatus(_ status: String) -> Tone {
        switch status {
        case "received", "made": .positive
        case "ordered", "in_work": .accent
        default: .neutral
        }
    }

    static func forRequirement(_ state: String) -> Tone {
        if state.hasPrefix("verified") { return .positive }
        return state == "failed" ? .critical : .warning
    }
}

/// A hub quantity, such as "8 each", from its value and unit.
func quantityText(_ quantity: JSON?) -> String {
    "\(quantity?["value"]?.string ?? "") \(quantity?["unit"]?.string ?? "")"
}

func readable(_ code: String) -> String {
    code.replacingOccurrences(of: "_", with: " ")
}

/// A column heading row and its rows share these widths.
struct Column {
    let title: String
    var width: CGFloat?
    var alignment: Alignment = .leading
}

struct TableHeader: View {
    let columns: [Column]

    var body: some View {
        HStack(spacing: 12) {
            ForEach(columns.indices, id: \.self) { index in
                let column = columns[index]
                MonoLabel(column.title).frame(maxWidth: column.width ?? .infinity, alignment: column.alignment)
                    .frame(width: column.width, alignment: column.alignment)
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
    }
}

// MARK: - Products list

struct ProductsPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var creating = false

    private var model: ProductsModel { store.state.products }

    var body: some View {
        PageScaffold(title: "Products", subtitle: "A product is a list of exact items: made parts, bought items and sub-assemblies.") {
            Button { creating = true } label: { Label("New product", systemImage: "plus") }
                .buttonStyle(AccentButtonStyle())
        } content: {
            summary
            if model.products.isEmpty {
                Panel("No products yet") {
                    EmptyState(icon: "shippingbox", title: "Start a product",
                               message: "Name it, then add a parts list: a cad-to-bom bom.toml, a CSV or a Markdown table. Made parts come from the Parts screen.") {
                        Button("New product") { creating = true }.buttonStyle(PrimaryButtonStyle())
                    }
                }
            } else {
                table
            }
        }
        .sheet(isPresented: $creating) { NewProductSheet().environmentObject(store) }
    }

    private var summary: some View {
        let open = model.builds.filter { !$0.finished }.count
        let lines = model.products.compactMap { model.latestRevision(of: $0)?.lines.count }.reduce(0, +)
        return HStack(spacing: Metric.gutter) {
            StatTile(label: "Products", value: "\(model.products.count)", caption: "\(lines) lines in their latest revisions", icon: "shippingbox")
            StatTile(label: "Catalogue items", value: "\(model.catalogue.count)", caption: "Bought-in specifications", icon: "list.bullet.rectangle")
            StatTile(label: "Open builds", value: "\(open)", caption: "\(model.builds.count - open) finished", tone: open > 0 ? .accent : .neutral, icon: "hammer")
            StatTile(label: "Sourcing policy", value: model.policy == nil ? "Not set" : "Declared",
                     caption: model.policy == nil ? "Needed before offers and costs" : "Offers and costs can be recorded",
                     tone: model.policy == nil ? .warning : .positive, icon: "checkmark.seal")
        }
    }

    private var columns: [Column] {
        [Column(title: "Product"), Column(title: "Lines", width: 70, alignment: .trailing),
         Column(title: "Revision", width: 150, alignment: .trailing), Column(title: "Builds", width: 130, alignment: .trailing)]
    }

    private var table: some View {
        VStack(spacing: 0) {
            TableHeader(columns: columns)
            Divided()
            ForEach(model.products) { product in
                row(product)
                if product.id != model.products.last?.id { Divided() }
            }
        }
        .card(padding: 0)
    }

    private func row(_ product: ProductRecord) -> some View {
        let latest = model.latestRevision(of: product)
        let builds = model.builds(of: product)
        let open = builds.filter { !$0.finished }.count
        return Button { store.route = .product(product.id) } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(product.name).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                    MonoLabel(product.id)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(latest.map { "\($0.lines.count)" } ?? "—").frame(width: 70, alignment: .trailing)
                Text(latest.map { "R\(product.revisions.count) · \(Format.short($0.id))" } ?? "No revision")
                    .foregroundStyle(Palette.secondary).frame(width: 150, alignment: .trailing)
                Text(builds.isEmpty ? "—" : "\(open) open · \(builds.count - open) done")
                    .foregroundStyle(Palette.secondary).frame(width: 130, alignment: .trailing)
            }
            .font(Typeface.mono(11.5))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .rowHover(radius: 0)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open product \(product.name)")
    }
}

private struct NewProductSheet: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var name = ""
    @State private var identifier = ""
    @State private var identifierEdited = false
    @State private var file: URL?

    private var trimmed: String { name.trimmingCharacters(in: .whitespaces) }
    private var validIdentifier: Bool { Format.isIdentifier(identifier) }
    private var taken: Bool { store.state.products.product(identifier) != nil }

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            Text("New product").font(Typeface.title).foregroundStyle(Palette.text)
            LabeledField(label: "Name") {
                TextField("Bench stand", text: $name).textFieldStyle(.plain).fieldStyle()
                    .onChange(of: name) { value in
                        if !identifierEdited { identifier = Format.slug(value.trimmingCharacters(in: .whitespaces), fallback: "") }
                    }
            }
            LabeledField(label: "Identifier") {
                TextField("bench-stand", text: Binding(get: { identifier }, set: { identifier = $0; identifierEdited = true }))
                    .textFieldStyle(.plain).fieldStyle().font(Typeface.mono(12))
            }
            if !identifier.isEmpty && !validIdentifier {
                MonoLabel("Use 1 to 64 characters from a to z, 0 to 9, - and _", color: Palette.critical)
            } else if taken {
                MonoLabel("A product with this identifier exists", color: Palette.critical)
            } else if !trimmed.isEmpty && identifier.isEmpty {
                MonoLabel("Type an identifier: this name has no letters a to z to make one from", color: Palette.tertiary)
            }
            LabeledField(label: "Parts list · optional") {
                HStack {
                    Text(file?.lastPathComponent ?? "None chosen").font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                    Spacer()
                    Button("Choose…", action: choose).buttonStyle(GhostButtonStyle())
                }
                .card(padding: 12, fill: Palette.well)
            }
            Text("A parts list is a cad-to-bom bom.toml, a CSV or a Markdown table with Name and Qty columns. Rows it cannot read exactly are refused and listed; nothing is guessed.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            SheetActions(title: "Create", systemImage: "plus",
                         enabled: !trimmed.isEmpty && validIdentifier && !taken && !store.isBusy("product")) {
                await store.createProduct(id: identifier, name: trimmed, partsList: file)
            }
        }
        .padding(24)
        .frame(width: 480)
        .background(Palette.card)
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = ["toml", "csv", "md"].compactMap { UTType(filenameExtension: $0) }
        if panel.runModal() == .OK { file = panel.url }
    }
}

// MARK: - One product

enum ProductTab: String, Hashable {
    case bom, cost, sourcing, build, requirements
}

/// A product command that records a revision and waits for the reason the hub asks for.
struct ChangeRequest: Identifiable {
    enum Kind { case importList(URL), update }
    let id = UUID()
    let product: ProductRecord
    let kind: Kind
}

struct ProductPage: View {
    let productID: String
    @EnvironmentObject private var store: WorkspaceStore
    @State private var tab = ProductTab.bom
    @State private var change: ChangeRequest?

    private var model: ProductsModel { store.state.products }
    private var product: ProductRecord? { model.product(productID) }

    private func revision(of product: ProductRecord) -> ProductRevisionRecord? {
        let chosen = store.selectedRevision["product:\(product.id)"].flatMap { model.revisions[$0] }
        return chosen ?? model.latestRevision(of: product)
    }

    var body: some View {
        Group { content }
            .onAppear {
                // Opened by the launch option: its tab, once.
                if let launched = store.takeLaunchTab(for: .product(productID)).flatMap(ProductTab.init(rawValue:)) { tab = launched }
            }
    }

    @ViewBuilder private var content: some View {
        if let product {
            if let revision = revision(of: product) {
                page(product, revision)
            } else {
                PageScaffold(title: product.name, subtitle: "This product has no lines yet.") {
                    importButton(product)
                } content: {
                    Panel("No revision yet") {
                        EmptyState(icon: "list.bullet.rectangle", title: "Add a parts list",
                                   message: "Import a cad-to-bom bom.toml, a CSV or a Markdown table with Name and Qty columns.") {
                            Button("Import parts list…") { importList(product) }
                                .buttonStyle(PrimaryButtonStyle())
                                .disabled(store.isBusy("product"))
                        }
                    }
                }
            }
        } else {
            PageScaffold(title: "Product not found", subtitle: nil) { EmptyView() } content: { EmptyView() }
        }
    }

    /// Imports onto the latest revision; the label says so when an older one is on screen.
    private func importButton(_ product: ProductRecord, isLatest: Bool = true) -> some View {
        CommandButton(isLatest ? "Import parts list…" : "Import onto rev \(product.revisions.count) (latest)…",
                      systemImage: "square.and.arrow.down", key: "product") { importList(product) }
        .buttonStyle(GhostButtonStyle())
        .help(isLatest ? "Adds the rows to this revision as a new revision"
              : "An import always adds to the latest revision, rev \(product.revisions.count), not the older one shown")
    }

    private func importList(_ product: ProductRecord) {
        guard let file = store.choosePartsList() else { return }
        if store.state.products.changeNeedsReason(product) {
            change = ChangeRequest(product: product, kind: .importList(file))
        } else {
            Task { await store.importPartsList(product: product.id, file: file) }
        }
    }

    /// Records a revision that names the latest parts, asking for the reason when the hub needs one.
    private func update(_ product: ProductRecord) {
        if store.state.products.changeNeedsReason(product) {
            change = ChangeRequest(product: product, kind: .update)
        } else {
            Task { await store.updateProduct(product.id) }
        }
    }

    private func reasonSheet(_ request: ChangeRequest) -> some View {
        let product = request.product
        let baseline = store.state.products.baseline(of: product)
        let held = baseline.flatMap { store.state.products.heldLevel(of: $0) } ?? "a gate level"
        let number = (baseline.flatMap { product.revisions.firstIndex(of: $0) } ?? product.revisions.count - 1) + 1
        return TextPromptSheet(
            title: "Why is this change made?",
            message: "Rev \(number) of \(product.name) holds \(held), so the hub records a new revision only as a change with its reason. The reason is recorded with your name.",
            placeholder: "Supplier changed the bracket", action: "Record the change"
        ) { reason in
            switch request.kind {
            case .importList(let file): await store.importPartsList(product: product.id, file: file, reason: reason)
            case .update: await store.updateProduct(product.id, reason: reason)
            }
        }
        .environmentObject(store)
    }

    private func page(_ product: ProductRecord, _ revision: ProductRevisionRecord) -> some View {
        let isLatest = product.revisions.last == revision.id
        let number = (product.revisions.firstIndex(of: revision.id) ?? 0) + 1
        return PageScaffold(title: product.name, subtitle: "\(revision.lines.count) lines · revision \(number) of \(product.revisions.count)") {
            revisionMenu(product, revision, number: number, isLatest: isLatest)
            importButton(product, isLatest: isLatest)
            exportMenu(product, revision)
        } content: {
            Segmented(options: [
                (ProductTab.bom, "BOM"), (.cost, "COST"), (.sourcing, "SOURCING"), (.build, "BUILD"), (.requirements, "REQUIREMENTS")
            ], selection: $tab)
            switch tab {
            case .bom:
                BOMTab(product: product, revision: revision, isLatest: isLatest, update: { update(product) }).id(revision.id)
                Panel("FieldCraft & product gate") {
                    ProductResultReadout(revision: revision.id,
                                         structural: model.structuralResults.filter { $0.productRevision == revision.id })
                }
            case .cost: CostTab(revision: revision, openSourcing: { tab = .sourcing })
            case .sourcing: SourcingTab(revision: revision)
            case .build: BuildTab(product: product, revision: revision)
            case .requirements: RequirementsTab(revision: revision)
            }
        }
        .sheet(item: $change) { request in reasonSheet(request) }
    }

    private func revisionMenu(_ product: ProductRecord, _ revision: ProductRevisionRecord, number: Int, isLatest: Bool) -> some View {
        RevisionMenu(revisions: product.revisions, shown: revision.id, number: number, isLatest: isLatest) {
            store.selectedRevision["product:\(product.id)"] = $0
        }
        .help(isLatest ? "Latest revision" : "An older revision")
        .accessibilityLabel("Product revision")
    }

    private func exportMenu(_ product: ProductRecord, _ revision: ProductRevisionRecord) -> some View {
        Menu {
            Button("Parts list as CSV…") { export(product, revision, "csv", nil) }
            Button("Parts list as Markdown…") { export(product, revision, "markdown", nil) }
            Button("Parts list as bom.toml…") { export(product, revision, "bom-toml", nil) }
            Divider()
            Button("Cost for 1 as CSV…") { export(product, revision, "csv", 1) }
            Button("Cost for 10 as CSV…") { export(product, revision, "csv", 10) }
            Divider()
            Button("Copy revision identifier") { copyToPasteboard(revision.id) }
        } label: {
            Image(systemName: "square.and.arrow.up").font(.system(size: 12, weight: .semibold)).frame(width: 26, height: 22)
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .disabled(store.isBusy("product"))
        .fixedSize()
        .padding(.horizontal, 4)
        .padding(.vertical, 3)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Palette.raised))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.hairline))
        .hoverWash()
        .help("Export")
        .accessibilityLabel("Export")
    }

    private func export(_ product: ProductRecord, _ revision: ProductRevisionRecord, _ format: String, _ quantity: Int?) {
        Task { await store.exportProduct(revision: revision.id, name: product.name, format: format, costQuantity: quantity) }
    }
}

struct ProductResultReadout: View {
    let revision: String
    let structural: [StructuralResult]
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            gate
            if structural.isEmpty {
                Text("No FieldCraft simulation recorded yet.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            ForEach(structural) { result in
                VStack(alignment: .leading, spacing: 4) {
                    StatusPill(text: "SIMULATED · ADVISORY", tone: .accent)
                    Text(store.state.partName(forRevision: result.partRevision) ?? "Unknown part")
                        .font(Typeface.ui(12, .semibold)).foregroundStyle(Palette.text)
                    DigestLabel(digest: result.partRevision)
                    Text(result.feature).font(Typeface.caption).foregroundStyle(Palette.text)
                    if !result.converged {
                        AlertRow(text: result.failure ?? "Mesh did not converge.", tone: .warning)
                    }
                    measurement(result, "deflection_mm", "Deflection", "mm")
                    measurement(result, "max_displacement_mm", "Max displacement", "mm")
                    measurement(result, "peak_von_mises_mpa", "Peak von Mises", "MPa")
                    measurement(result, "first_frequency_hz", "First frequency", "Hz")
                    measurement(result, "mesh_change_percent", "Mesh change", "%")
                }
            }
        }
    }

    /// The level that stands now, and why each that lapsed does not. A level once passed says nothing by itself.
    @ViewBuilder private var gate: some View {
        if store.state.products.heldLevel(of: revision) == nil {
            KeyValueRow(key: "Gate", value: "No level passed yet", mono: false)
        } else if let answer = store.gateAnswer(revision) {
            if let standing = GateStanding(metadata: answer["metadata"] ?? .null, revision: revision) {
                KeyValueRow(key: "Gate", value: standing.text, mono: false)
                ForEach(standing.lapsed) { lapsed in
                    AlertRow(text: "Passed \(lapsed.level), and would not pass it now.", tone: .warning,
                             detail: lapsed.reasons.joined(separator: "\n"))
                }
            } else {
                KeyValueRow(key: "Gate", value: "Not known", mono: false)
                AlertRow(text: answer["summary"]?.string ?? "No answer", tone: .warning)
            }
        } else {
            KeyValueRow(key: "Gate", value: "Asking the hub…", mono: false)
        }
    }

    @ViewBuilder
    private func measurement(_ result: StructuralResult, _ key: String, _ title: String, _ unit: String) -> some View {
        if let value = result.measurements[key]?.string {
            KeyValueRow(key: title, value: "\(value) \(unit)")
        }
    }
}

/// Shown while the hub's answer is loading, when it refused, or when lsh gave no answer.
struct HubAnswer<Content: View>: View {
    let answer: JSON?
    @ViewBuilder var content: (JSON) -> Content

    var body: some View {
        if let answer {
            if answer["ok"]?.bool == true {
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    if let error = answer["refresh_error"]?.string {
                        AlertRow(text: "Could not refresh this answer; it is the last one the hub gave.", tone: .warning, detail: error)
                            .card(padding: 12)
                    }
                    content(answer["metadata"] ?? .null)
                }
            } else if answer["failed"]?.bool == true {
                Panel("Could not ask the hub") {
                    AlertRow(text: answer["summary"]?.string ?? "No answer", tone: .critical,
                             detail: "Asked again in a few seconds")
                }
            } else {
                Panel("The hub refused") {
                    JobRefusal(banner: Banner(refused: answer), tone: .warning)
                }
            }
        } else {
            HStack(spacing: 8) {
                Spinner(size: 12)
                Text("Asking the hub…").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            .frame(maxWidth: .infinity, minHeight: 120)
        }
    }
}

// MARK: - Bill of materials

private struct BOMTab: View {
    let product: ProductRecord
    let revision: ProductRevisionRecord
    let isLatest: Bool
    let update: () -> Void
    @EnvironmentObject private var store: WorkspaceStore
    @State private var flat = false
    @State private var selection: String?

    private var answer: JSON? {
        let id = revision.id
        return store.hubInfo("bom:\(id)") { try $0.productBOM(id, flat: true) }
    }

    var body: some View {
        HubAnswer(answer: answer) { bom in
            let outOfDate = bom["out_of_date"]?.strings ?? []
            VStack(alignment: .leading, spacing: Metric.gutter) {
                if !outOfDate.isEmpty {
                    HStack {
                        AlertRow(text: "Line\(outOfDate.count == 1 ? "" : "s") \(outOfDate.joined(separator: ", ")) name\(outOfDate.count == 1 ? "s" : "") a part revision that is not the latest.",
                                 tone: .warning, detail: "Nothing changes by itself")
                        if isLatest {
                            CommandButton("Update to latest parts", systemImage: "arrow.triangle.2.circlepath", key: "product", action: update)
                                .buttonStyle(PrimaryButtonStyle())
                        }
                    }
                    .card(padding: 12)
                }
                HStack(alignment: .top, spacing: Metric.gutter) {
                    VStack(alignment: .leading, spacing: 10) {
                        Segmented(options: [(false, "AS DESIGNED"), (true, "FLATTENED")], selection: $flat)
                        if flat { flatTable(bom["flat"]?.array ?? []) } else { table(bom["lines"]?.array ?? []) }
                    }
                    .frame(maxWidth: .infinity)
                    detail.frame(width: 340)
                }
            }
        }
    }

    private var columns: [Column] {
        [Column(title: "Ref", width: 54), Column(title: "Item"), Column(title: "Qty", width: 70, alignment: .trailing),
         Column(title: "Route", width: 96, alignment: .trailing), Column(title: "Status", width: 96, alignment: .trailing)]
    }

    private func table(_ lines: [JSON]) -> some View {
        VStack(spacing: 0) {
            TableHeader(columns: columns)
            Divided()
            ForEach(lines.indices, id: \.self) { index in
                lineRow(lines[index])
                if index != lines.count - 1 { Divided() }
            }
        }
        .card(padding: 0)
    }

    private func lineRow(_ line: JSON) -> some View {
        let designator = line["designator"]?.string ?? ""
        let item = ItemRef(line["item"])
        let selected = (selection ?? revision.lines.first?.designator) == designator
        let current = line["current"]?.bool
        return Button { selection = designator } label: {
            HStack(spacing: 12) {
                Text(designator).font(Typeface.mono(11.5, .medium)).frame(width: 54, alignment: .leading)
                VStack(alignment: .leading, spacing: 2) {
                    Text(line["name"]?.string ?? item?.reference ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                    MonoLabel(item?.kindTitle ?? "")
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(quantityText(line["quantity"])).frame(width: 70, alignment: .trailing)
                HStack { Spacer(); StatusPill(text: readable(line["route"]?.string ?? "").uppercased(), tone: .forRoute(line["route"]?.string ?? "")) }.frame(width: 96)
                HStack { Spacer(); StatusPill(text: current.map { $0 ? "CURRENT" : "OUT OF DATE" } ?? "—", tone: current == false ? .warning : .neutral) }.frame(width: 96)
            }
            .font(Typeface.mono(11.5))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .background(selected ? Palette.raised : Color.clear)
            .rowHover(radius: 0, enabled: !selected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func flatTable(_ lines: [JSON]) -> some View {
        VStack(spacing: 0) {
            TableHeader(columns: [Column(title: "Item"), Column(title: "Total", width: 110, alignment: .trailing), Column(title: "Route", width: 96, alignment: .trailing)])
            Divided()
            ForEach(lines.indices, id: \.self) { index in
                let line = lines[index]
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(line["name"]?.string ?? ItemRef(line["item"])?.reference ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                        MonoLabel(ItemRef(line["item"])?.kindTitle ?? "")
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Text(quantityText(line["quantity"])).frame(width: 110, alignment: .trailing)
                    HStack { Spacer(); StatusPill(text: readable(line["route"]?.string ?? "").uppercased(), tone: .forRoute(line["route"]?.string ?? "")) }.frame(width: 96)
                }
                .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                .padding(.horizontal, 14).padding(.vertical, 10)
                if index != lines.count - 1 { Divided() }
            }
            if lines.isEmpty {
                Text("Nothing to total.").font(Typeface.caption).foregroundStyle(Palette.tertiary).padding(20)
            }
        }
        .card(padding: 0)
    }

    @ViewBuilder private var detail: some View {
        if let line = revision.lines.first(where: { $0.designator == (selection ?? revision.lines.first?.designator) }) {
            ItemDetail(line: line)
        }
    }
}

/// The right-hand panel for one line: what the item is and where it leads.
private struct ItemDetail: View {
    let line: ProductLine
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        Panel(line.designator, subtitle: line.item.kindTitle) {
            VStack(alignment: .leading, spacing: 12) {
                switch line.item.kind {
                case "part_revision": part
                case "catalogue": catalogue
                case "product_revision": subAssembly
                default: file
                }
                Divided()
                KeyValueRow(key: "Quantity", value: "\(line.quantity) \(line.unit)")
                KeyValueRow(key: "Supplied by", value: readable(line.route))
                KeyValueRow(key: "Placed", value: line.placements == 0 ? "Not placed" : "\(line.placements) position\(line.placements == 1 ? "" : "s")")
                if let note = line.note {
                    Text(note).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    @ViewBuilder private var part: some View {
        let revision = store.state.revisions[line.item.reference]
        let partID = store.state.partID(forRevision: line.item.reference)
        DrawingThumbnail(drawing: revision.flatMap { store.drawing(for: $0) }).frame(height: 150)
        Text(store.state.partName(forRevision: line.item.reference) ?? "Unknown part").font(Typeface.headline).foregroundStyle(Palette.text)
        KeyValueRow(key: "Material", value: revision?.material ?? "Not stated")
        HStack {
            DigestLabel(digest: line.item.reference)
            Spacer()
            if let partID {
                Button("Open part") { store.route = .part(partID) }.buttonStyle(GhostButtonStyle(compact: true))
            }
        }
    }

    @ViewBuilder private var catalogue: some View {
        let entry = store.state.products.catalogue[line.item.reference]
        HStack {
            Text(entry?.name ?? line.item.reference).font(Typeface.headline).foregroundStyle(Palette.text)
            Spacer()
            if entry?.preferred == true { StatusPill(text: "PREFERRED", tone: .positive) }
        }
        MonoLabel("\(entry?.itemClass ?? "") · \(line.item.reference)")
        if let standard = entry?.standard { KeyValueRow(key: "Standard", value: standard) }
        ForEach(entry?.attributes ?? [], id: \.key) { attribute in
            KeyValueRow(key: readable(attribute.key).capitalized, value: attribute.value)
        }
        if entry?.attributes.isEmpty ?? true {
            Text("No specification is recorded, so every offer for this item needs a named person's approval.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
        }
        KeyValueRow(key: "Offers recorded", value: "\(store.state.products.offerCount[line.item.key] ?? 0)")
    }

    @ViewBuilder private var subAssembly: some View {
        let nested = store.state.products.revisions[line.item.reference]
        let owner = nested.flatMap { store.state.products.product($0.product) }
        Text(owner?.name ?? "Unknown product").font(Typeface.headline).foregroundStyle(Palette.text)
        KeyValueRow(key: "Lines", value: nested.map { "\($0.lines.count)" } ?? "—")
        HStack {
            DigestLabel(digest: line.item.reference)
            Spacer()
            if let owner {
                Button("Open product") { store.route = .product(owner.id) }.buttonStyle(GhostButtonStyle(compact: true))
            }
        }
    }

    @ViewBuilder private var file: some View {
        Text(store.state.artifacts[line.item.reference]?.name ?? "Stored file").font(Typeface.headline).foregroundStyle(Palette.text)
        Text("The harness stores this file by its hash but does not read inside it.")
            .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
        DigestLabel(digest: line.item.reference)
    }
}
