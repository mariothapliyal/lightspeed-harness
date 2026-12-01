import SwiftUI

struct ShopPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var editingProfile: ProfileDraft?
    @State private var editingBook: BookDraft?

    var body: some View {
        PageScaffold(title: "Shop", subtitle: "Machines and prices are declared, never assumed. Each declaration is a permanent, hashed record in the \(store.shopTenant) tenant.") {
            HStack(spacing: 8) {
                Button { editingBook = BookDraft(book: store.priceBook, profiles: store.profiles.map(\.name)) } label: {
                    Label(store.priceBook == nil ? "Declare price book" : "Revise price book", systemImage: "dollarsign.square")
                }
                .buttonStyle(GhostButtonStyle())
                Button { editingProfile = ProfileDraft() } label: { Label("Declare machine", systemImage: "plus") }
                    .buttonStyle(AccentButtonStyle())
            }
        } content: {
            HStack(spacing: Metric.gutter) {
                StatTile(label: "Machines", value: "\(store.profiles.count)", caption: store.profiles.isEmpty ? "None declared" : "Latest declaration of each", icon: "gearshape.2")
                StatTile(label: "Materials", value: "\(Set(store.profiles.flatMap(\.materials)).count)", caption: "Declared across machines", icon: "square.stack.3d.up")
                StatTile(label: "Tools", value: "\(store.profiles.reduce(0) { $0 + $1.tools.count })", caption: "Diameter × reach pairs", icon: "wrench.and.screwdriver")
                StatTile(label: "Price book", value: store.priceBook == nil ? "—" : "Live", caption: store.priceBook.map { "\($0.validity_days)-day quote validity" } ?? "Not declared",
                         tone: store.priceBook == nil ? .warning : .positive, icon: "dollarsign.square")
            }
            if store.profiles.isEmpty {
                Panel("Machines") {
                    EmptyState(icon: "gearshape.2", title: "Declare your first machine",
                               message: "Give its X, Y and Z travel, the materials it is set up to cut, and its tools as diameter and reach. Manufacturability checks use exactly what you declare.") {
                        Button("Declare machine…") { editingProfile = ProfileDraft() }.buttonStyle(AccentButtonStyle())
                    }
                }
            } else {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 340), spacing: Metric.gutter)], spacing: Metric.gutter) {
                    ForEach(store.profiles) { profile in
                        MachineCard(profile: profile, rate: store.priceBook?.machine_rate_cents_per_hour[profile.name]) {
                            editingProfile = ProfileDraft(profile: profile)
                        }
                    }
                }
            }
            PriceBookPanel(book: store.priceBook) {
                editingBook = BookDraft(book: store.priceBook, profiles: store.profiles.map(\.name))
            }
        }
        .sheet(item: $editingProfile) { draft in
            ProfileEditor(draft: draft).environmentObject(store)
        }
        .sheet(item: $editingBook) { draft in
            PriceBookEditor(draft: draft).environmentObject(store)
        }
    }
}

private struct MachineCard: View {
    let profile: MachineProfile
    let rate: Int?
    let edit: () -> Void
    @Environment(\.accent) private var accent

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text(profile.name).font(Typeface.ui(15, .semibold)).foregroundStyle(Palette.text)
                    MonoLabel(rate.map { "\(Amount.dollars($0)) / h ex GST" } ?? "No hourly rate · cannot be quoted")
                }
                Spacer()
                Button("Revise", action: edit).buttonStyle(GhostButtonStyle(compact: true))
            }
            HStack(spacing: 18) {
                EnvelopeGlyph(travel: profile.travel_mm).frame(width: 96, height: 80)
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(0..<min(3, profile.travel_mm.count), id: \.self) { axis in
                        HStack {
                            MonoLabel(["X", "Y", "Z"][axis] + " travel")
                            Spacer()
                            Text("\(Format.mm(profile.travel_mm[axis])) mm").font(Typeface.mono(12, .medium)).foregroundStyle(Palette.text)
                        }
                    }
                }
            }
            Divided()
            VStack(alignment: .leading, spacing: 8) {
                MonoLabel("Materials")
                FlowChips(items: profile.materials)
            }
            VStack(alignment: .leading, spacing: 8) {
                MonoLabel("Tools")
                FlowChips(items: profile.tools.map { "⌀\(Format.mm($0.diameter_mm)) × \(Format.mm($0.reach_mm)) reach" })
            }
        }
        .card()
    }
}

/// An isometric box scaled to the machine's travel.
private struct EnvelopeGlyph: View {
    let travel: [Double]
    @Environment(\.accent) private var accent

    var body: some View {
        Canvas { context, size in
            guard travel.count == 3, let largest = travel.max(), largest > 0 else { return }
            let unit = min(size.width, size.height) * 0.55 / CGFloat(largest)
            let x = CGFloat(travel[0]) * unit, y = CGFloat(travel[1]) * unit, z = CGFloat(travel[2]) * unit
            let c = cos(CGFloat.pi / 6), s = sin(CGFloat.pi / 6)
            func project(_ px: CGFloat, _ py: CGFloat, _ pz: CGFloat) -> CGPoint {
                CGPoint(x: size.width / 2 + (px - py) * c - (x - y) * c / 2,
                        y: size.height / 2 + (px + py) * s - pz - ((x + y) * s - z) / 2)
            }
            let corners = [
                project(0, 0, 0), project(x, 0, 0), project(x, y, 0), project(0, y, 0),
                project(0, 0, z), project(x, 0, z), project(x, y, z), project(0, y, z)
            ]
            let edges = [(0, 1), (1, 2), (2, 3), (3, 0), (4, 5), (5, 6), (6, 7), (7, 4), (0, 4), (1, 5), (2, 6), (3, 7)]
            var path = Path()
            for (a, b) in edges {
                path.move(to: corners[a])
                path.addLine(to: corners[b])
            }
            var top = Path()
            top.addLines([corners[4], corners[5], corners[6], corners[7]])
            top.closeSubpath()
            context.fill(top, with: .color(accent.opacity(0.1)))
            context.stroke(path, with: .color(accent.opacity(0.85)), lineWidth: 1)
        }
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Palette.well))
        .accessibilityHidden(true)
    }
}

struct FlowChips: View {
    let items: [String]

    var body: some View {
        if items.isEmpty {
            Text("None").font(Typeface.caption).foregroundStyle(Palette.tertiary)
        } else {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 90), spacing: 6, alignment: .leading)], alignment: .leading, spacing: 6) {
                ForEach(items, id: \.self) { item in
                    Text(item)
                        .font(Typeface.mono(10.5))
                        .foregroundStyle(Palette.text)
                        .lineLimit(1)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 3)
                        .background(Capsule().fill(Palette.raised))
                        .overlay(Capsule().strokeBorder(Palette.hairline))
                }
            }
        }
    }
}

private struct PriceBookPanel: View {
    let book: PriceBook?
    let edit: () -> Void

    var body: some View {
        Panel("Price book", subtitle: "Rates used for every quote. Amounts are NZD; quotes show ex GST first.", accessory: {
            Button(book == nil ? "Declare…" : "Revise…", action: edit).buttonStyle(GhostButtonStyle(compact: true))
        }) {
            if let book {
                HStack(alignment: .top, spacing: 28) {
                    VStack(alignment: .leading, spacing: 9) {
                        MonoLabel("Job")
                        KeyValueRow(key: "Setup per job", value: "\(Amount.dollars(book.setup_cents)) ex GST")
                        KeyValueRow(key: "Time per hole", value: "\(book.per_hole_minutes.formatted()) min")
                        KeyValueRow(key: "Stock allowance", value: "\(Format.mm(book.stock_allowance_mm_per_side)) mm per side")
                        KeyValueRow(key: "GST", value: "\((Double(book.gst_basis_points) / 100).formatted())%")
                        KeyValueRow(key: "Quote validity", value: "\(book.validity_days) days")
                    }
                    .frame(width: 300)
                    VStack(alignment: .leading, spacing: 9) {
                        MonoLabel("Materials")
                        ForEach(book.materials.keys.sorted(), id: \.self) { name in
                            if let material = book.materials[name] {
                                HStack {
                                    Text(name).font(Typeface.mono(11.5, .medium)).foregroundStyle(Palette.text).frame(width: 110, alignment: .leading)
                                    Text("\(material.density_kg_m3.formatted()) kg/m³").frame(width: 110, alignment: .trailing)
                                    Text("\(Amount.dollars(material.price_per_kg_cents)) / kg").frame(width: 100, alignment: .trailing)
                                    Text("\(material.removal_rate_mm3_min.formatted()) mm³/min").frame(width: 140, alignment: .trailing)
                                }
                                .font(Typeface.mono(11)).foregroundStyle(Palette.secondary)
                            }
                        }
                    }
                    VStack(alignment: .leading, spacing: 9) {
                        MonoLabel("Machine rates")
                        ForEach(book.machine_rate_cents_per_hour.keys.sorted(), id: \.self) { name in
                            KeyValueRow(key: name, value: "\(Amount.dollars(book.machine_rate_cents_per_hour[name] ?? 0)) / h")
                        }
                    }
                    .frame(width: 220)
                }
            } else {
                EmptyState(icon: "dollarsign.square", title: "No price book declared",
                           message: "Quotes need material densities and prices, removal rates, machine hourly rates, setup, GST and validity.") {
                    Button("Declare price book…", action: edit).buttonStyle(AccentButtonStyle())
                }
            }
        }
    }
}

// MARK: - Editors

struct ProfileDraft: Identifiable {
    struct ToolRow: Identifiable {
        let id = UUID()
        var diameter = ""
        var reach = ""
    }

    let id = UUID()
    var name = ""
    var x = "", y = "", z = ""
    var materials = ""
    var tools: [ToolRow] = [ToolRow()]
    var isRevision = false

    init() {}

    init(profile: MachineProfile) {
        name = profile.name
        if profile.travel_mm.count == 3 {
            x = Format.mm(profile.travel_mm[0]); y = Format.mm(profile.travel_mm[1]); z = Format.mm(profile.travel_mm[2])
        }
        materials = profile.materials.joined(separator: ", ")
        tools = profile.tools.map { ToolRow(diameter: Format.mm($0.diameter_mm), reach: Format.mm($0.reach_mm)) }
        isRevision = true
    }

    var profile: MachineProfile? {
        guard !name.trimmingCharacters(in: .whitespaces).isEmpty,
              let x = Double(x), let y = Double(y), let z = Double(z), x > 0, y > 0, z > 0 else { return nil }
        let materials = self.materials.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let tools = self.tools.compactMap { row -> MachineProfile.Tool? in
            guard let d = Double(row.diameter), let r = Double(row.reach), d > 0, r > 0 else { return nil }
            return MachineProfile.Tool(diameter_mm: d, reach_mm: r)
        }
        guard !materials.isEmpty, !tools.isEmpty else { return nil }
        return MachineProfile(name: Format.slug(name), travel_mm: [x, y, z], materials: materials, tools: tools)
    }
}

private struct ProfileEditor: View {
    @State var draft: ProfileDraft
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var confirming = false

    var body: some View {
        EditorFrame(title: draft.isRevision ? "Revise \(draft.name)" : "Declare a machine",
                    subtitle: "A newer declaration with the same name replaces this one for future checks. Earlier quotes stay bound to what they used.") {
            LabeledField(label: "Name") {
                TextField("e.g. vmc-1", text: $draft.name).fieldStyle().font(Typeface.mono(12)).disabled(draft.isRevision)
            }
            LabeledField(label: "Travel · mm") {
                HStack(spacing: 8) {
                    axisField("X", $draft.x)
                    axisField("Y", $draft.y)
                    axisField("Z", $draft.z)
                }
            }
            LabeledField(label: "Materials it is set up to cut · comma separated") {
                TextField("6061-T6, 7075-T6", text: $draft.materials).fieldStyle().font(Typeface.mono(12))
            }
            LabeledField(label: "Tools · diameter and reach in mm") {
                VStack(spacing: 6) {
                    ForEach($draft.tools) { $row in
                        HStack(spacing: 8) {
                            axisField("⌀", $row.diameter)
                            axisField("REACH", $row.reach)
                            IconButton(systemImage: "minus", label: "Remove tool") {
                                draft.tools.removeAll { $0.id == row.id }
                            }
                            .disabled(draft.tools.count == 1)
                        }
                    }
                    Button { draft.tools.append(.init()) } label: { Label("Add tool", systemImage: "plus") }
                        .buttonStyle(GhostButtonStyle(compact: true))
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        } footer: {
            if !draft.isRevision {
                Button("Fill example values") { fillExample() }
                    .buttonStyle(GhostButtonStyle())
                    .help("Placeholder numbers to edit. They describe no real machine.")
            }
            Spacer()
            Button("Cancel") { dismiss() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Button("Declare…") { confirming = true }
                .buttonStyle(AccentButtonStyle())
                .disabled(draft.profile == nil)
        }
        .confirmationDialog("Declare \(draft.profile?.name ?? "") to the shop?", isPresented: $confirming) {
            Button("Declare") {
                guard let profile = draft.profile else { return }
                dismiss()
                Task { await store.declare(profile: profile) }
            }
        } message: {
            Text("This is written to the shop's append-only log and cannot be removed. Check the travel, materials and tools match the real machine.")
        }
    }

    private func axisField(_ label: String, _ text: Binding<String>) -> some View {
        HStack(spacing: 6) {
            Text(label).font(Typeface.mono(10, .semibold)).foregroundStyle(Palette.tertiary)
            TextField("0", text: text).textFieldStyle(.plain).font(Typeface.mono(12))
        }
        .fieldStyle()
    }

    private func fillExample() {
        draft.name = "example-mill"
        draft.x = "300"; draft.y = "200"; draft.z = "150"
        draft.materials = "6061-T6"
        draft.tools = [.init(diameter: "6", reach: "24"), .init(diameter: "12", reach: "36")]
    }
}

struct BookDraft: Identifiable {
    struct MaterialRow: Identifiable {
        let id = UUID()
        var name = ""
        var density = ""
        var pricePerKg = ""
        var removalRate = ""
    }

    struct RateRow: Identifiable {
        let id = UUID()
        var profile = ""
        var hourly = ""
    }

    let id = UUID()
    var materials: [MaterialRow] = [MaterialRow()]
    var rates: [RateRow] = []
    var setup = ""
    var perHole = ""
    var allowance = ""
    var gstPercent = "15"
    var validity = "14"

    init(book: PriceBook?, profiles: [String]) {
        if let book {
            materials = book.materials.keys.sorted().compactMap { name in
                book.materials[name].map {
                    MaterialRow(name: name, density: $0.density_kg_m3.formatted(.number.grouping(.never)),
                                pricePerKg: dollars($0.price_per_kg_cents), removalRate: $0.removal_rate_mm3_min.formatted(.number.grouping(.never)))
                }
            }
            setup = dollars(book.setup_cents)
            perHole = book.per_hole_minutes.formatted(.number.grouping(.never))
            allowance = Format.mm(book.stock_allowance_mm_per_side)
            gstPercent = (Double(book.gst_basis_points) / 100).formatted(.number.grouping(.never))
            validity = "\(book.validity_days)"
        }
        let names = Set(profiles).union(book.map { Array($0.machine_rate_cents_per_hour.keys) } ?? [])
        rates = names.sorted().map { RateRow(profile: $0, hourly: book?.machine_rate_cents_per_hour[$0].map(dollars) ?? "") }
        if materials.isEmpty { materials = [MaterialRow()] }
    }

    var book: PriceBook? {
        var materialMap: [String: PriceBook.Material] = [:]
        for row in materials {
            let name = row.name.trimmingCharacters(in: .whitespaces)
            guard !name.isEmpty else { continue }
            guard let density = Double(row.density), let price = cents(row.pricePerKg), let rate = Double(row.removalRate),
                  density > 0, rate > 0 else { return nil }
            materialMap[name] = PriceBook.Material(density_kg_m3: density, price_per_kg_cents: price, removal_rate_mm3_min: rate)
        }
        var rateMap: [String: Int] = [:]
        for row in rates where !row.hourly.isEmpty {
            guard let value = cents(row.hourly) else { return nil }
            rateMap[row.profile] = value
        }
        guard !materialMap.isEmpty, let setup = cents(setup), let perHole = Double(perHole), let allowance = Double(allowance),
              let gst = Double(gstPercent), let validity = Int(validity), validity > 0 else { return nil }
        return PriceBook(materials: materialMap, machine_rate_cents_per_hour: rateMap, setup_cents: setup,
                         per_hole_minutes: perHole, stock_allowance_mm_per_side: allowance,
                         gst_basis_points: Int((gst * 100).rounded()), validity_days: validity)
    }

    private func cents(_ text: String) -> Int? {
        guard let value = Double(text.replacingOccurrences(of: "$", with: "").replacingOccurrences(of: ",", with: "")), value >= 0 else { return nil }
        return Int((value * 100).rounded())
    }
}

private func dollars(_ cents: Int) -> String {
    (Double(cents) / 100).formatted(.number.precision(.fractionLength(2)).grouping(.never))
}

private struct PriceBookEditor: View {
    @State var draft: BookDraft
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var confirming = false

    var body: some View {
        EditorFrame(title: "Price book", subtitle: "NZD, entered ex GST. The whole book is declared at once and replaces the previous one for new quotes.") {
            LabeledField(label: "Materials") {
                VStack(spacing: 6) {
                    HStack(spacing: 8) {
                        MonoLabel("Name").frame(maxWidth: .infinity, alignment: .leading)
                        MonoLabel("kg/m³").frame(width: 90, alignment: .leading)
                        MonoLabel("$ / kg").frame(width: 80, alignment: .leading)
                        MonoLabel("mm³/min").frame(width: 90, alignment: .leading)
                        Color.clear.frame(width: 36)
                    }
                    ForEach($draft.materials) { $row in
                        HStack(spacing: 8) {
                            TextField("6061-T6", text: $row.name).fieldStyle().font(Typeface.mono(12))
                            TextField("2700", text: $row.density).fieldStyle().font(Typeface.mono(12)).frame(width: 90)
                            TextField("12.00", text: $row.pricePerKg).fieldStyle().font(Typeface.mono(12)).frame(width: 80)
                            TextField("8000", text: $row.removalRate).fieldStyle().font(Typeface.mono(12)).frame(width: 90)
                            IconButton(systemImage: "minus", label: "Remove material") { draft.materials.removeAll { $0.id == row.id } }
                                .disabled(draft.materials.count == 1)
                        }
                    }
                    Button { draft.materials.append(.init()) } label: { Label("Add material", systemImage: "plus") }
                        .buttonStyle(GhostButtonStyle(compact: true)).frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            LabeledField(label: "Machine hourly rates · $ per hour") {
                if draft.rates.isEmpty {
                    Text("Declare a machine first; capable machines without a rate are left out of quotes.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary)
                } else {
                    VStack(spacing: 6) {
                        ForEach($draft.rates) { $row in
                            HStack(spacing: 8) {
                                Text(row.profile).font(Typeface.mono(12)).foregroundStyle(Palette.text).frame(maxWidth: .infinity, alignment: .leading)
                                TextField("95.00", text: $row.hourly).fieldStyle().font(Typeface.mono(12)).frame(width: 120)
                            }
                        }
                    }
                }
            }
            HStack(spacing: 10) {
                LabeledField(label: "Setup · $") { TextField("45.00", text: $draft.setup).fieldStyle().font(Typeface.mono(12)) }
                LabeledField(label: "Per hole · min") { TextField("0.5", text: $draft.perHole).fieldStyle().font(Typeface.mono(12)) }
                LabeledField(label: "Allowance · mm/side") { TextField("1.5", text: $draft.allowance).fieldStyle().font(Typeface.mono(12)) }
                LabeledField(label: "GST · %") { TextField("15", text: $draft.gstPercent).fieldStyle().font(Typeface.mono(12)) }
                LabeledField(label: "Valid · days") { TextField("14", text: $draft.validity).fieldStyle().font(Typeface.mono(12)) }
            }
        } footer: {
            Button("Fill example values") { fillExample() }
                .buttonStyle(GhostButtonStyle())
                .help("Placeholder numbers to edit. They are not real prices.")
            Spacer()
            Button("Cancel") { dismiss() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Button("Declare…") { confirming = true }
                .buttonStyle(AccentButtonStyle())
                .disabled(draft.book == nil)
        }
        .confirmationDialog("Declare this price book?", isPresented: $confirming) {
            Button("Declare") {
                guard let book = draft.book else { return }
                dismiss()
                Task { await store.declare(priceBook: book) }
            }
        } message: {
            Text("New quotes will use these rates. The declaration is permanent in the shop's log; existing quotes become void when the price book changes.")
        }
    }

    private func fillExample() {
        draft.materials = [.init(name: "6061-T6", density: "2700", pricePerKg: "12.00", removalRate: "8000")]
        for index in draft.rates.indices where draft.rates[index].hourly.isEmpty { draft.rates[index].hourly = "95.00" }
        draft.setup = "45.00"
        draft.perHole = "0.5"
        draft.allowance = "1.5"
        draft.gstPercent = "15"
        draft.validity = "14"
    }
}

/// Shared chrome for the declaration sheets.
private struct EditorFrame<Content: View, Footer: View>: View {
    let title: String
    let subtitle: String
    @ViewBuilder var content: () -> Content
    @ViewBuilder var footer: () -> Footer

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                Text(title).font(Typeface.title).foregroundStyle(Palette.text)
                Text(subtitle).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .padding(22)
            Divided()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) { content() }.padding(22)
            }
            Divided()
            HStack(spacing: 10) { footer() }.padding(.horizontal, 22).padding(.vertical, 14)
        }
        .frame(width: 620, height: 600)
        .background(Palette.card)
    }
}
