import Charts
import SwiftUI

// MARK: - Overview

struct OverviewPage: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        PageScaffold(title: greeting, subtitle: subtitle) {
            HStack(spacing: 8) {
                Button { store.importSample() } label: { Label("Try the sample", systemImage: "sparkles") }
                    .buttonStyle(GhostButtonStyle())
                Button { store.importRequest = ImportRequest() } label: { Label("Import part", systemImage: "plus") }
                    .buttonStyle(AccentButtonStyle())
            }
        } content: {
            if store.loaded && store.state.parts.isEmpty {
                WelcomeHero()
            }
            kpis
            HStack(alignment: .top, spacing: Metric.gutter) {
                ActivityChart(events: store.events).frame(maxWidth: .infinity)
                ShopReadiness().frame(width: Metric.railWidth + 40)
            }
            HStack(alignment: .top, spacing: Metric.gutter) {
                RecentParts().frame(maxWidth: .infinity)
                RecentActivity(events: Array(store.events.suffix(8).reversed())).frame(width: Metric.railWidth + 40)
            }
        }
    }

    private var greeting: String {
        let hour = Calendar.current.component(.hour, from: Date())
        switch hour {
        case 5..<12: return "Good morning"
        case 12..<18: return "Good afternoon"
        default: return "Good evening"
        }
    }

    private var subtitle: String {
        "\(Date().formatted(date: .complete, time: .omitted)) · \(Format.counted(store.state.parts.count, "part")) in \(store.tenant)"
    }

    private var kpis: some View {
        let state = store.state
        let evidence = Array(state.evidence.values)
        let passed = evidence.filter(\.passed).count
        let valid = state.quotes.filter { store.quoteAnswers[$0.id]?.standing == .valid }
        let validEx = valid.compactMap { $0.price?.total?.exGST }.reduce(0, +)
        let validIncl = valid.compactMap { $0.price?.total?.inclGST }.reduce(0, +)
        return HStack(spacing: Metric.gutter) {
            StatTile(label: "Parts", value: "\(state.parts.count)", caption: Format.counted(state.revisions.count, "revision"), icon: "cube")
            StatTile(label: "Checks passed", value: evidence.isEmpty ? "—" : "\(passed)", unit: evidence.isEmpty ? nil : "/ \(evidence.count)",
                     caption: evidence.isEmpty ? "No checks yet" : "\(Int((Double(passed) / Double(evidence.count) * 100).rounded()))% pass rate",
                     tone: evidence.isEmpty ? .neutral : (passed == evidence.count ? .positive : .warning), icon: "checkmark.seal")
            StatTile(label: "Valid quotes", value: valid.isEmpty ? "—" : Amount.dollars(validEx), unit: valid.isEmpty ? nil : "ex GST",
                     caption: valid.isEmpty ? "\(state.quotes.count) recorded" : "\(Amount.dollars(validIncl)) incl GST · \(valid.count) quotes",
                     tone: valid.isEmpty ? .neutral : .positive, icon: "doc.text")
            StatTile(label: "Ledger", value: "\(state.seq)", unit: "events",
                     caption: store.verifyResult.map {
                         $0.ok ? ($0.isCurrent(seq: state.seq) ? "Verified this session" : "Verified at event \($0.eventCount)") : "Verification failed"
                     } ?? "Not verified this session",
                     tone: store.verifyResult.map { $0.ok ? ($0.isCurrent(seq: state.seq) ? .positive : .neutral) : .critical } ?? .neutral,
                     icon: "link")
        }
    }
}

private struct WelcomeHero: View {
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.accent) private var accent

    var body: some View {
        HStack(spacing: 28) {
            VStack(alignment: .leading, spacing: 14) {
                MonoLabel("Get started", color: accent)
                Text("From a 3D file to a quote you can trace.")
                    .font(.system(size: 26, weight: .semibold)).tracking(-0.5).foregroundStyle(Palette.text)
                Text("Import a STEP or STL file. The harness measures it exactly, records each requirement you confirm, checks it against your declared machines and prices it, keeping every result tied to evidence in an append-only log.")
                    .font(Typeface.body).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 8) {
                    Button { store.importSample() } label: { Label("Import the sample plate", systemImage: "sparkles") }
                        .buttonStyle(AccentButtonStyle())
                    Button("Choose your own file…") { store.importRequest = ImportRequest() }
                        .buttonStyle(GhostButtonStyle())
                }
                .padding(.top, 4)
            }
            .frame(maxWidth: 520, alignment: .leading)
            Spacer()
            HStack(spacing: 10) {
                stepCard("01", "Inspect", "Closed solid, exact volume, holes and bosses.", "viewfinder")
                stepCard("02", "Require", "Dimensions and material you confirm.", "checklist")
                stepCard("03", "Make", "Travel, material and tool reach.", "gearshape.2")
                stepCard("04", "Quote", "NZD, ex and incl GST, bound to the revision.", "doc.text")
            }
        }
        .padding(24)
        .background(
            ZStack {
                RoundedRectangle(cornerRadius: Metric.radius, style: .continuous).fill(Palette.card)
                BlueprintGrid().clipShape(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous))
            }
        )
        .overlay(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous).strokeBorder(Palette.hairline))
    }

    private func stepCard(_ number: String, _ title: String, _ text: String, _ icon: String) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                MonoLabel(number, color: accent)
                Spacer()
                Image(systemName: icon).font(.system(size: 12)).foregroundStyle(Palette.secondary)
            }
            Spacer()
            Text(title).font(Typeface.headline).foregroundStyle(Palette.text)
            Text(text).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
        }
        .padding(14)
        .frame(width: 138, height: 156)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Palette.raised))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.hairline))
    }
}

private struct ActivityChart: View {
    let events: [LedgerEvent]
    @State private var range = 14

    private struct Bucket: Identifiable {
        let day: Date
        let category: String
        let count: Int
        var id: String { "\(day.timeIntervalSince1970)-\(category)" }
    }

    private var buckets: [Bucket] {
        let calendar = Calendar.current
        let start = calendar.date(byAdding: .day, value: -(range - 1), to: calendar.startOfDay(for: Date())) ?? Date()
        var counts: [Date: [String: Int]] = [:]
        for event in events where event.date >= start {
            let day = calendar.startOfDay(for: event.date)
            counts[day, default: [:]][event.category.rawValue, default: 0] += 1
        }
        return counts.flatMap { day, categories in
            categories.map { Bucket(day: day, category: $0.key, count: $0.value) }
        }
    }

    var body: some View {
        let data = buckets
        Panel("Activity", subtitle: "Events written to the log, by day.", accessory: {
            Segmented(options: [(7, "7D"), (14, "14D"), (30, "30D")], selection: $range)
        }) {
            if data.isEmpty {
                ZStack {
                    BlueprintGrid().clipShape(RoundedRectangle(cornerRadius: 10))
                    VStack(spacing: 6) {
                        Image(systemName: "chart.bar.xaxis").font(.system(size: 20, weight: .light)).foregroundStyle(Palette.tertiary)
                        MonoLabel("No activity in this period")
                    }
                }
                .frame(height: 220)
            } else {
                Chart(data) { bucket in
                    BarMark(
                        x: .value("Day", bucket.day, unit: .day),
                        y: .value("Events", bucket.count),
                        width: .ratio(0.55)
                    )
                    .foregroundStyle(by: .value("Kind", bucket.category))
                    .cornerRadius(3)
                }
                .chartForegroundStyleScale(domain: LedgerEvent.Category.allCases.map(\.rawValue), range: palette)
                .chartXScale(domain: domain)
                .chartLegend(position: .top, alignment: .leading, spacing: 12)
                .chartXAxis {
                    AxisMarks(values: .stride(by: .day, count: range > 14 ? 5 : 2)) { _ in
                        AxisGridLine().foregroundStyle(Palette.hairline)
                        AxisValueLabel(format: .dateTime.day().month(.abbreviated)).font(Typeface.mono(9.5)).foregroundStyle(Palette.tertiary)
                    }
                }
                .chartYAxis {
                    AxisMarks(position: .leading) { _ in
                        AxisGridLine(stroke: StrokeStyle(lineWidth: 0.5, dash: [2, 3])).foregroundStyle(Palette.hairline)
                        AxisValueLabel().font(Typeface.mono(9.5)).foregroundStyle(Palette.tertiary)
                    }
                }
                .frame(height: 220)
            }
        }
    }

    private var domain: ClosedRange<Date> {
        let calendar = Calendar.current
        let end = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: Date())) ?? Date()
        let start = calendar.date(byAdding: .day, value: -range, to: end) ?? end
        return start...end
    }

    /// The theme's categorical series, one distinct colour per kind; status colours keep their meaning.
    private var palette: [Color] { ThemeSpec.current.series }
}

private struct ShopReadiness: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        Panel("Shop", subtitle: "Declared in the \(store.shopTenant) tenant.", accessory: {
            Button("Open") { store.route = .shop }.buttonStyle(GhostButtonStyle(compact: true))
        }) {
            VStack(alignment: .leading, spacing: 12) {
                row("Machine profiles", value: store.profiles.isEmpty ? "None" : "\(store.profiles.count)", ok: !store.profiles.isEmpty)
                row("Price book", value: store.priceBook == nil ? "Not declared" : "Declared", ok: store.priceBook != nil)
                row("Materials priced", value: store.priceBook.map { "\($0.materials.count)" } ?? "—", ok: (store.priceBook?.materials.isEmpty == false))
                if let book = store.priceBook {
                    row("GST", value: "\(Format.percentText(basisPoints: book.gst_basis_points))%", ok: true)
                    row("Quote validity", value: "\(book.validity_days) days", ok: true)
                }
                if store.profiles.isEmpty || store.priceBook == nil {
                    Text("Manufacturability and quotes need at least one machine profile and a price book.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func row(_ label: String, value: String, ok: Bool) -> some View {
        HStack {
            Circle().fill(ok ? Palette.positive : Palette.warning).frame(width: 6, height: 6)
            Text(label).font(Typeface.caption).foregroundStyle(Palette.secondary)
            Spacer()
            Text(value).font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
        }
    }
}

private struct RecentParts: View {
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        Panel("Parts", subtitle: "\(store.state.parts.count) in this workspace", accessory: {
            Button("View all") { store.route = .parts }.buttonStyle(GhostButtonStyle(compact: true))
        }) {
            if store.state.parts.isEmpty {
                Text("No parts yet.").font(Typeface.caption).foregroundStyle(Palette.tertiary).frame(maxWidth: .infinity, minHeight: 120)
            } else {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 190), spacing: 12)], spacing: 12) {
                    ForEach(store.state.parts.prefix(8)) { PartCard(part: $0) }
                }
            }
        }
    }
}

struct PartCard: View {
    let part: PartRecord
    @EnvironmentObject private var store: WorkspaceStore
    @State private var hover = false

    var body: some View {
        let revision = store.state.latestRevision(of: part)
        let status = store.status(of: part)
        Button { store.route = .part(part.id) } label: {
            VStack(alignment: .leading, spacing: 10) {
                DrawingThumbnail(drawing: revision.flatMap { store.drawing(for: $0) }).frame(height: 116)
                HStack {
                    Text(part.name).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                    Spacer()
                    StatusPill(text: status.title.uppercased(), tone: status.tone)
                }
                HStack(spacing: 6) {
                    MonoLabel(revision?.material ?? "No material")
                    MonoLabel("· R\(part.revisions.count)")
                }
            }
            .padding(10)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(hover ? Palette.raised : Palette.well))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(hover ? Palette.hairlineStrong : Palette.hairline))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .hoverLift()
        .accessibilityLabel("Open part \(part.name)")
    }
}

private struct RecentActivity: View {
    let events: [LedgerEvent]
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        Panel("Recent activity", accessory: {
            Button("Log") { store.route = .activity }.buttonStyle(GhostButtonStyle(compact: true))
        }) {
            if events.isEmpty {
                Text("Nothing recorded yet.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
            } else {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(events) { EventLine(event: $0) }
                }
            }
        }
    }
}

struct EventLine: View {
    let event: LedgerEvent

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: icon)
                .font(.system(size: 10.5, weight: .semibold))
                .foregroundStyle(tone.color)
                .frame(width: 22, height: 22)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(tone.color.opacity(0.12)))
            VStack(alignment: .leading, spacing: 2) {
                Text(event.title).font(Typeface.caption).foregroundStyle(Palette.text).lineLimit(2)
                MonoLabel("#\(event.seq) · \(event.actor)")
            }
            Spacer(minLength: 4)
            Text(event.date.formatted(.relative(presentation: .named))).font(Typeface.mono(10)).foregroundStyle(Palette.tertiary)
        }
    }

    private var tone: Tone {
        if event.type == "evidence_recorded" {
            return event.kind["content"]?["passed"]?.bool == true ? .positive : .warning
        }
        return event.type == "quote_recorded" ? .positive : .neutral
    }

    private var icon: String {
        switch event.category {
        case .design: "cube"
        case .evidence: "checkmark.seal"
        case .requirements: "checklist"
        case .commercial: "doc.text"
        case .other: "circle"
        }
    }
}

// MARK: - Parts list

struct PartsPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var query = ""
    @State private var filter: Filter = .all
    @State private var layout: Layout = .table

    enum Filter: Hashable { case all, attention, quoted, draft }
    enum Layout: Hashable { case table, grid }

    private var parts: [PartRecord] {
        store.state.parts.filter { part in
            let matches = query.isEmpty || part.name.localizedCaseInsensitiveContains(query) || part.id.localizedCaseInsensitiveContains(query)
            let status = store.status(of: part)
            switch filter {
            case .all: return matches
            case .attention: return matches && status == .attention
            case .quoted: return matches && status == .quoted
            case .draft: return matches && status == .draft
            }
        }
    }

    var body: some View {
        PageScaffold(title: "Parts", subtitle: "Every part, its latest revision and where it stands.") {
            Button { store.importRequest = ImportRequest() } label: { Label("Import part", systemImage: "plus") }
                .buttonStyle(AccentButtonStyle())
        } content: {
            HStack(spacing: 10) {
                HStack(spacing: 7) {
                    Image(systemName: "magnifyingglass").font(.system(size: 11)).foregroundStyle(Palette.tertiary)
                    TextField("Filter by name or identifier", text: $query).textFieldStyle(.plain).font(Typeface.ui(12.5))
                }
                .fieldStyle()
                .frame(maxWidth: 320)
                Segmented(options: [(Filter.all, "ALL"), (.attention, "ATTENTION"), (.quoted, "QUOTED"), (.draft, "DRAFT")], selection: $filter)
                Spacer()
                Segmented(options: [(Layout.table, "TABLE"), (.grid, "GRID")], selection: $layout)
            }
            if store.state.parts.isEmpty {
                Panel("No parts yet") {
                    EmptyState(icon: "cube", title: "Import your first part", message: "STEP models get the full flow. STL meshes can be measured with an explicit unit.") {
                        Button("Import part…") { store.importRequest = ImportRequest() }.buttonStyle(AccentButtonStyle())
                    }
                }
            } else if layout == .grid {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 220), spacing: 14)], spacing: 14) {
                    ForEach(parts) { PartCard(part: $0) }
                }
            } else {
                table
            }
        }
    }

    private var table: some View {
        VStack(spacing: 0) {
            HStack {
                MonoLabel("Part").frame(maxWidth: .infinity, alignment: .leading)
                MonoLabel("Material").frame(width: 120, alignment: .leading)
                MonoLabel("Qty").frame(width: 60, alignment: .trailing)
                MonoLabel("Envelope mm").frame(width: 150, alignment: .trailing)
                MonoLabel("Revs").frame(width: 50, alignment: .trailing)
                MonoLabel("Latest quote").frame(width: 150, alignment: .trailing)
                MonoLabel("Status").frame(width: 140, alignment: .trailing)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            Divided()
            LazyVStack(spacing: 0) {
                ForEach(parts) { part in
                    PartTableRow(part: part)
                    if part.id != parts.last?.id { Divided() }
                }
            }
            if parts.isEmpty {
                Text("No parts match.").font(Typeface.caption).foregroundStyle(Palette.tertiary).padding(20)
            }
        }
        .card(padding: 0)
    }
}

private struct PartTableRow: View {
    let part: PartRecord
    @EnvironmentObject private var store: WorkspaceStore
    @State private var hover = false

    var body: some View {
        let revision = store.state.latestRevision(of: part)
        let inspection = revision.flatMap { store.inspection(for: $0.id) }
        let quote = store.state.quotes(for: part).first
        let status = store.status(of: part)
        Button { store.route = .part(part.id) } label: {
            HStack {
                HStack(spacing: 10) {
                    DrawingThumbnail(drawing: revision.flatMap { store.drawing(for: $0) }).frame(width: 44, height: 34)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(part.name).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                        MonoLabel(part.id)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(revision?.material ?? "—").font(Typeface.mono(11.5)).frame(width: 120, alignment: .leading)
                Text(revision?.quantity.map(String.init) ?? "—").font(Typeface.mono(11.5)).frame(width: 60, alignment: .trailing)
                Text(inspection.map { $0.size.map { Format.mm($0) }.joined(separator: "×") } ?? "—")
                    .font(Typeface.mono(11.5)).frame(width: 150, alignment: .trailing)
                Text("\(part.revisions.count)").font(Typeface.mono(11.5)).frame(width: 50, alignment: .trailing)
                VStack(alignment: .trailing, spacing: 1) {
                    Text(quote?.price?.total.map { "\(Amount.dollars($0.exGST)) ex GST" } ?? "—").font(Typeface.mono(11.5))
                    if let total = quote?.price?.total {
                        Text("\(Amount.dollars(total.inclGST)) incl").font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary)
                    }
                }
                .frame(width: 150, alignment: .trailing)
                HStack { Spacer(); StatusPill(text: status.title.uppercased(), tone: status.tone) }.frame(width: 140)
            }
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(hover ? Palette.raised : Color.clear)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hover = $0 }
        .accessibilityLabel("Open part \(part.name)")
    }
}

// MARK: - Quotes

struct QuotesPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var selection: String?
    @State private var filter = "all"

    private var quotes: [QuoteRecord] {
        store.state.quotes.filter { filter == "all" || store.quoteAnswers[$0.id]?.standing.rawValue == filter }
    }

    var body: some View {
        PageScaffold(title: "Quotes", subtitle: "Each quote is bound to an exact revision, machine profile and price book.") {
            Button { Task { await store.refreshQuoteStatuses() } } label: { Label("Recheck status", systemImage: "arrow.clockwise") }
                .buttonStyle(GhostButtonStyle())
        } content: {
            summary
            Segmented(options: [("all", "ALL"), ("valid", "VALID"), ("requote", "QUOTE AGAIN"), ("expired", "EXPIRED"), ("void", "VOID")], selection: $filter)
            if store.state.quotes.isEmpty {
                Panel("No quotes yet") {
                    EmptyState(icon: "doc.text", title: "Price a part",
                               message: "Open a part, confirm its requirements, pass its manufacturability check, then request a quote from the Quote step.")
                }
            } else {
                HStack(alignment: .top, spacing: Metric.gutter) {
                    table.frame(maxWidth: .infinity)
                    if let selected = quotes.first(where: { $0.id == selection }) ?? quotes.first {
                        QuoteCard(quote: selected, answer: store.quoteAnswers[selected.id]).frame(width: 520)
                    }
                }
            }
        }
    }

    private var summary: some View {
        func count(_ standing: QuoteAnswer.Standing) -> Int { store.state.quotes.filter { store.quoteAnswers[$0.id]?.standing == standing }.count }
        let valid = store.state.quotes.filter { store.quoteAnswers[$0.id]?.standing == .valid }
        let ex = valid.compactMap { $0.price?.total?.exGST }.reduce(0, +)
        let incl = valid.compactMap { $0.price?.total?.inclGST }.reduce(0, +)
        let expired = count(.expired), void = count(.void), requote = count(.requote)
        return HStack(spacing: Metric.gutter) {
            StatTile(label: "Open value", value: Amount.dollars(ex), unit: "ex GST", caption: "\(Amount.dollars(incl)) incl GST", tone: .positive, icon: "dollarsign.circle")
            StatTile(label: "Valid", value: "\(valid.count)", caption: requote == 0 ? "Can be ordered now" : "Can be ordered now · \(requote) to quote again", icon: "checkmark.circle")
            StatTile(label: "Expired", value: "\(expired)", caption: "Past their validity", tone: expired > 0 ? .warning : .neutral, icon: "clock")
            StatTile(label: "Void", value: "\(void)", caption: "Revision or shop changed", tone: void > 0 ? .critical : .neutral, icon: "xmark.circle")
        }
    }

    private var table: some View {
        VStack(spacing: 0) {
            HStack {
                MonoLabel("Part").frame(maxWidth: .infinity, alignment: .leading)
                MonoLabel("Qty").frame(width: 50, alignment: .trailing)
                MonoLabel("Ex GST").frame(width: 110, alignment: .trailing)
                MonoLabel("Incl GST").frame(width: 110, alignment: .trailing)
                MonoLabel("Status").frame(width: 100, alignment: .trailing)
            }
            .padding(.horizontal, 14).padding(.vertical, 10)
            Divided()
            LazyVStack(spacing: 0) {
                ForEach(quotes) { quote in
                    quoteRow(quote)
                    if quote.id != quotes.last?.id { Divided() }
                }
            }
        }
        .card(padding: 0)
    }

    private func quoteRow(_ quote: QuoteRecord) -> some View {
        let partID = store.state.partID(forRevision: quote.revision)
        let name = partID.flatMap { store.state.part($0)?.name } ?? "Unknown part"
        let selected = (selection ?? quotes.first?.id) == quote.id
        return Button { selection = quote.id } label: {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                    MonoLabel("\(quote.profileName) · \(quote.createdAt?.formatted(date: .abbreviated, time: .shortened) ?? "")", lines: 2)
                        .fixedSize(horizontal: false, vertical: true)
                    if let lead = quote.leadTime {
                        Text(lead.text).font(Typeface.caption).foregroundStyle(Palette.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(quote.price.map { "\($0.quantity)" } ?? "—").frame(width: 50, alignment: .trailing)
                Text(quote.price?.total.map { Amount.dollars($0.exGST) } ?? "—").frame(width: 110, alignment: .trailing)
                Text(quote.price?.total.map { Amount.dollars($0.inclGST) } ?? "—").foregroundStyle(Palette.secondary).frame(width: 110, alignment: .trailing)
                HStack { Spacer(); QuoteStatusPill(answer: store.quoteAnswers[quote.id]) }.frame(width: 100)
            }
            .font(Typeface.mono(11.5))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .background(selected ? Palette.raised : Color.clear)
            .rowHover(radius: 0, enabled: !selected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .contextMenu {
            if let partID { Button("Open part") { store.route = .part(partID) } }
            Button("Copy quote identifier") { copyToPasteboard(quote.id) }
        }
    }
}
