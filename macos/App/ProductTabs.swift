import AppKit
import SwiftUI
import UniformTypeIdentifiers

extension WorkspaceStore {
    /// The refusal of the command that just returned, for a sheet that stays open after it.
    var failureBanner: Banner? { commandFailure }
}

/// The refusal that kept a sheet open, shown inside the sheet.
struct SheetFailure: View {
    let banner: Banner?

    var body: some View {
        if let banner {
            AlertRow(text: banner.title, tone: .critical, detail: banner.detail)
        }
    }
}

/// The foot of a sheet that runs a command: the refusal that kept it open, Cancel, and the action. The action is
/// off while the command runs; the sheet closes only when the command succeeds, else the refusal is shown here.
/// `enabled` is the sheet's own condition, without the running state. `showsFindings` shows the refusal in full,
/// each of the hub's findings on its own line, as the job sheets do.
struct SheetActions: View {
    let title: String
    let systemImage: String
    var enabled = true
    var showsFindings = false
    let submit: () async -> Bool
    @EnvironmentObject private var store: WorkspaceStore
    @Environment(\.dismiss) private var dismiss
    @State private var sending = false
    @State private var failure: Banner?

    var body: some View {
        if showsFindings {
            if let failure { JobRefusal(banner: failure) }
        } else {
            SheetFailure(banner: failure)
        }
        HStack {
            Spacer()
            Button("Cancel") { dismiss() }.buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction)
            Button {
                Task {
                    sending = true
                    failure = nil
                    let done = await submit()
                    sending = false
                    if done { dismiss() } else { failure = store.failureBanner }
                }
            } label: {
                BusyLabel(title: title, systemImage: systemImage, busy: sending)
            }
            .buttonStyle(AccentButtonStyle())
            .keyboardShortcut(.defaultAction)
            .disabled(!enabled || sending)
        }
    }
}

/// Asks for one line of text, such as a reason. It stays open, with what was
/// typed, until the command succeeds.
struct TextPromptSheet: View {
    let title: String
    let message: String
    let placeholder: String
    let action: String
    let onSubmit: (String) async -> Bool
    @State private var text = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title).font(Typeface.title).foregroundStyle(Palette.text)
            Text(message).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            TextField(placeholder, text: $text).textFieldStyle(.plain).fieldStyle()
            SheetActions(title: action, systemImage: "checkmark",
                         enabled: !text.trimmingCharacters(in: .whitespaces).isEmpty) {
                await onSubmit(text.trimmingCharacters(in: .whitespaces))
            }
        }
        .padding(24)
        .frame(width: 460)
        .background(Palette.card)
    }
}

private func money(_ amount: JSON?, _ field: String) -> String {
    amount?[field]?.int.map(Amount.dollars) ?? "—"
}

// MARK: - Cost

struct CostTab: View {
    let revision: ProductRevisionRecord
    let openSourcing: () -> Void
    @EnvironmentObject private var store: WorkspaceStore
    @State private var quantity = 1

    private var answer: JSON? {
        let id = revision.id
        let count = quantity
        return store.hubInfo("cost:\(id):\(count)") { try $0.productCost(id, quantity: count) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            HStack(spacing: 10) {
                MonoLabel("Build quantity")
                Segmented(options: [(1, "1"), (10, "10"), (100, "100")], selection: $quantity)
                Spacer()
                if store.state.products.policy == nil {
                    Button("Set up sourcing", action: openSourcing).buttonStyle(GhostButtonStyle())
                }
            }
            HubAnswer(answer: answer) { cost in
                let build = cost["builds"]?.array?.first ?? .null
                summary(build)
                completeness(build)
                HStack(alignment: .top, spacing: Metric.gutter) {
                    lines(build["lines"]?.array ?? []).frame(maxWidth: .infinity)
                    VStack(spacing: Metric.gutter) {
                        subtotals(build)
                        suppliers(build["by_supplier"]?.array ?? [])
                    }
                    .frame(width: 340)
                }
            }
        }
    }

    private func summary(_ build: JSON) -> some View {
        let complete = build["complete"]?.bool ?? false
        let toBuy = build["priced_to_buy"]
        let used = build["priced_consumed"]
        let lead = LeadTimeSummary(build: build)
        return HStack(spacing: Metric.gutter) {
            StatTile(label: complete ? "Cost to buy" : "Priced so far", value: money(toBuy, "ex_gst_cents"), unit: "ex GST",
                     caption: "\(money(toBuy, "incl_gst_cents")) incl GST · whole packs", tone: complete ? .positive : .warning, icon: "cart")
            StatTile(label: "Used by the build", value: money(used, "ex_gst_cents"), unit: "ex GST",
                     caption: "\(money(used, "incl_gst_cents")) incl GST", icon: "shippingbox")
            StatTile(label: "Lines without a price", value: build["unpriced_lines"]?.int.map(String.init) ?? "—",
                     caption: "\(build["estimated_lines"]?.int.map(String.init) ?? "—") estimated · \(build["stale_lines"]?.int.map(String.init) ?? "—") stale",
                     tone: (build["unpriced_lines"]?.int ?? 0) > 0 ? .critical : .neutral, icon: "questionmark.circle")
            StatTile(label: "Longest lead time", value: lead.days.map { "\($0)" } ?? "—", unit: lead.days == nil ? nil : "days",
                     caption: lead.caption, tone: lead.certain ? .neutral : .warning, icon: "clock")
        }
    }

    @ViewBuilder private func completeness(_ build: JSON) -> some View {
        let missing = build["missing"]?.strings ?? []
        if build["complete"]?.bool == true {
            AlertRow(text: "This cost is complete: every line has a quote or a current offer.", tone: .positive,
                     detail: "From supplier offers and shop quotes, not money paid").card(padding: 12)
        } else {
            VStack(alignment: .leading, spacing: 8) {
                AlertRow(text: "This cost is incomplete. The total counts only the lines that have a price.", tone: .warning)
                ForEach(missing, id: \.self) { line in
                    Text("· \(line)").font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
            .card(padding: 12)
        }
    }

    private func lines(_ lines: [JSON]) -> some View {
        VStack(spacing: 0) {
            TableHeader(columns: [
                Column(title: "Item"), Column(title: "Need", width: 64, alignment: .trailing),
                Column(title: "Basis", width: 90, alignment: .trailing), Column(title: "Buy ex GST", width: 82, alignment: .trailing),
                Column(title: "Incl GST", width: 82, alignment: .trailing), Column(title: "Used ex GST", width: 82, alignment: .trailing),
                Column(title: "Used incl", width: 82, alignment: .trailing)
            ])
            Divided()
            LazyVStack(spacing: 0) {
                ForEach(lines.indices, id: \.self) { index in
                    let line = lines[index]
                    let basis = line["basis"]?.string ?? "none"
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(line["name"]?.string ?? ItemRef(line["item"])?.reference ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                            MonoLabel(line["missing"]?.string ?? line["source"]?["supplier"]?.string ?? line["source"]?["profile"]?.string ?? readable(line["route"]?.string ?? ""),
                                      color: line["missing"] == nil ? Palette.tertiary : Palette.warning, lines: 2)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        Text(quantityText(line["need"])).frame(width: 64, alignment: .trailing)
                        HStack { Spacer(); StatusPill(text: (line["stale"]?.bool == true ? "stale" : basis).uppercased(), tone: line["stale"]?.bool == true ? .warning : .forBasis(basis)) }.frame(width: 90)
                        Text(money(line["to_buy"], "ex_gst_cents")).frame(width: 82, alignment: .trailing)
                        Text(money(line["to_buy"], "incl_gst_cents")).foregroundStyle(Palette.secondary).frame(width: 82, alignment: .trailing)
                        Text(money(line["consumed"], "ex_gst_cents")).foregroundStyle(Palette.secondary).frame(width: 82, alignment: .trailing)
                        Text(money(line["consumed"], "incl_gst_cents")).foregroundStyle(Palette.tertiary).frame(width: 82, alignment: .trailing)
                    }
                    .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                    .padding(.horizontal, 14).padding(.vertical, 10)
                    if index != lines.count - 1 { Divided() }
                }
            }
        }
        .card(padding: 0)
    }

    private func subtotals(_ build: JSON) -> some View {
        Panel("By basis", subtitle: "Kinds of price are never added silently.") {
            VStack(alignment: .leading, spacing: 10) {
                let totals = build["subtotals_to_buy"]?.object ?? [:]
                ForEach(totals.keys.sorted(), id: \.self) { basis in
                    HStack {
                        StatusPill(text: basis.uppercased(), tone: .forBasis(basis))
                        Spacer()
                        Text(money(totals[basis], "ex_gst_cents")).font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                        Text(money(totals[basis], "incl_gst_cents")).font(Typeface.mono(11.5)).foregroundStyle(Palette.secondary)
                    }
                }
                if totals.isEmpty {
                    Text("No line has a price yet.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                }
                Divided()
                MonoLabel("ex GST · incl GST")
            }
        }
    }

    private func suppliers(_ suppliers: [JSON]) -> some View {
        Panel("By supplier", subtitle: "To buy, in whole packs.") {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(suppliers.indices, id: \.self) { index in
                    let supplier = suppliers[index]
                    let lines = supplier["lines"]?.int
                    HStack {
                        Text("\(supplier["supplier"]?.string ?? "") · \(lines.map(String.init) ?? "—") line\(lines == 1 ? "" : "s")")
                            .font(Typeface.caption).foregroundStyle(Palette.text).lineLimit(1)
                        Spacer()
                        Text(money(supplier["to_buy"], "ex_gst_cents")).font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                        Text(money(supplier["to_buy"], "incl_gst_cents")).font(Typeface.mono(11.5)).foregroundStyle(Palette.secondary)
                    }
                }
                if suppliers.isEmpty {
                    Text("No line is priced from an offer.").font(Typeface.caption).foregroundStyle(Palette.tertiary)
                }
                Divided()
                MonoLabel("ex GST · incl GST")
            }
        }
    }
}

// MARK: - Sourcing

struct SourcingTab: View {
    let revision: ProductRevisionRecord
    @EnvironmentObject private var store: WorkspaceStore
    @State private var drafting: OfferDraft?
    @State private var rejecting: String?

    private var bought: [ProductLine] {
        revision.lines.filter { $0.item.kind != "product_revision" && ($0.route != "make" || $0.item.kind == "catalogue") }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            PolicyPanel()
            if bought.isEmpty {
                Panel("Nothing to buy") {
                    Text("Every line of this revision is made in house or is a sub-assembly.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
            }
            LazyVStack(alignment: .leading, spacing: Metric.gutter) {
                ForEach(bought) { line in
                    offers(for: line)
                }
            }
        }
        .sheet(item: Binding(get: { drafting.map(DraftBox.init) }, set: { drafting = $0?.draft })) { box in
            OfferSheet(draft: box.draft).environmentObject(store)
        }
        .sheet(item: Binding(get: { rejecting.map(IdentifiedText.init) }, set: { rejecting = $0?.text })) { offer in
            TextPromptSheet(title: "Reject this offer", message: "The reason is recorded with your name. A rejected offer cannot be approved later.",
                            placeholder: "Too long for the blind hole", action: "Reject") { reason in
                await store.rejectOffer(offer.text, reason: reason)
            }
            .environmentObject(store)
        }
    }

    private func name(of item: ItemRef) -> String {
        switch item.kind {
        case "catalogue": store.state.products.catalogue[item.reference]?.name ?? item.reference
        case "part_revision": store.state.partID(forRevision: item.reference).flatMap { store.state.part($0)?.name } ?? "Part"
        default: store.state.artifacts[item.reference]?.name ?? "Stored file"
        }
    }

    private func offers(for line: ProductLine) -> some View {
        let item = line.item
        let answer = store.hubInfo("offers:\(item.key)") { try $0.offers(for: item) }
        return Panel("\(line.designator) · \(name(of: item))", subtitle: "\(line.quantity) \(line.unit) per unit · \(item.kindTitle.lowercased())", accessory: {
            Button { drafting = OfferDraft(item: item, packUnit: line.unit) } label: { Label("Record offer", systemImage: "plus") }
                .buttonStyle(GhostButtonStyle(compact: true))
                .disabled(store.state.products.policy == nil || store.isBusy("sourcing"))
        }) {
            HubAnswer(answer: answer) { result in
                let listed = result["offers"]?.array ?? []
                VStack(alignment: .leading, spacing: 0) {
                    if listed.isEmpty {
                        Text("No offer is recorded. An agent or a person can record what a supplier's listing states, with a saved copy of the page.")
                            .font(Typeface.caption).foregroundStyle(Palette.tertiary).fixedSize(horizontal: false, vertical: true)
                    }
                    ForEach(listed.indices, id: \.self) { index in
                        offerRow(listed[index])
                        if index != listed.count - 1 { Divided().padding(.vertical, 10) }
                    }
                }
            }
        }
    }

    private func standing(_ offer: JSON) -> (String, Tone) {
        if offer["stale"]?.bool == true, offer["standing"]?.string != "rejected" { return ("STALE", .warning) }
        switch offer["standing"]?.string {
        case "match": return ("MATCH", .positive)
        case "approved_alternate": return ("APPROVED ALTERNATE", .positive)
        case "alternate_needs_approval": return ("NEEDS APPROVAL", .warning)
        case "rejected": return ("REJECTED", .critical)
        default: return ("UNKNOWN", .neutral)
        }
    }

    private func offerRow(_ offer: JSON) -> some View {
        let spec = offer["content"]?["spec"] ?? .null
        let price = spec["price"]
        let (label, tone) = standing(offer)
        let id = offer["offer"]?.string ?? ""
        let stated = price.map { !$0.isNull } ?? false
        let priceText = price?["minor_units"]?.int.map { "\(price?["currency"]?.string ?? "") \(Format.money(cents: $0)) \(price?["gst"]?.string == "included" ? "incl GST" : "ex GST")" }
            ?? (stated ? "—" : "Price not stated")
        let pack = spec["pack"].flatMap { $0.isNull ? nil : "pack of \(quantityText($0))" } ?? "pack size not stated"
        let lead = spec["lead_time_days"]?.int.map { "\($0) days" } ?? "lead time not stated"
        let comparison = (offer["comparison"]?.object ?? [:]).sorted { $0.key < $1.key }
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .firstTextBaseline) {
                Text(spec["supplier"]?.string ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                StatusPill(text: label, tone: tone)
                Spacer()
                Text(priceText).font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
            }
            MonoLabel("\(pack) · \(lead) · seen by \(offer["recorded_by"]?.string ?? "")")
            if !comparison.isEmpty {
                HStack(spacing: 6) {
                    ForEach(comparison, id: \.key) { entry in
                        let verdict = entry.value.string ?? ""
                        StatusPill(text: "\(readable(entry.key)) \(readable(verdict))".uppercased(),
                                   tone: verdict == "match" ? .neutral : (verdict == "mismatch" ? .critical : .warning))
                    }
                }
            }
            if let reason = offer["rejected"]?["reason"]?.string {
                Text("Rejected: \(reason)").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            HStack(spacing: 8) {
                if let link = spec["url"]?.string, let url = URL(string: link) {
                    Button("Open listing") { NSWorkspace.shared.open(url) }.buttonStyle(GhostButtonStyle(compact: true)).help(link)
                }
                Button("Copy identifier") { copyToPasteboard(id) }.buttonStyle(GhostButtonStyle(compact: true))
                Spacer()
                if offer["standing"]?.string == "alternate_needs_approval", !store.state.products.isSettled(id) {
                    Button("Reject…") { rejecting = id }.buttonStyle(GhostButtonStyle(compact: true))
                        .disabled(store.isBusy("sourcing"))
                    CommandButton("Approve alternate", systemImage: "checkmark", key: "sourcing") { Task { await store.approveOffer(id) } }
                    .buttonStyle(PrimaryButtonStyle())
                    .help("Only a person named in the sourcing policy, who did not record this offer")
                }
            }
        }
    }
}

private struct DraftBox: Identifiable {
    let draft: OfferDraft
    var id: String { draft.item.key }
}

struct IdentifiedText: Identifiable {
    let text: String
    var id: String { text }
}

/// Shows the declared sourcing policy, or the form to declare one.
private struct PolicyPanel: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var changing = false

    var body: some View {
        if let policy = store.state.products.policy, !changing {
            let named = policy["approvers"]?.strings ?? []
            Panel("Sourcing policy", subtitle: "Nothing here has a default.") {
                VStack(alignment: .leading, spacing: 12) {
                    HStack(spacing: 28) {
                        fact("Offers stay valid", policy["offer_validity_days"]?.int.map { "\($0) days" } ?? "—")
                        fact("GST", policy["gst_basis_points"]?.int.map { "\(Format.percentText(basisPoints: $0))%" } ?? "—")
                        fact("May approve", named.joined(separator: ", "))
                        Spacer()
                        Button("Change…") { changing = true }
                            .buttonStyle(GhostButtonStyle())
                            .disabled(store.isBusy("sourcing"))
                    }
                    if !named.contains(store.actor) {
                        AlertRow(text: PolicyForm.notApproverText(store.actor), tone: .warning, detail: "Change the policy, or your actor name in Settings")
                    }
                }
            }
        } else {
            Panel(
                changing ? "Change the sourcing policy" : "Declare a sourcing policy",
                subtitle: changing ? "The new policy replaces the old one from now on." : "Offers and costs are refused until this is declared."
            ) {
                PolicyForm(policy: changing ? store.state.products.policy : nil,
                           cancel: changing ? { changing = false } : nil,
                           declared: { changing = false })
            }
        }
    }

    private func fact(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            MonoLabel(label)
            Text(value).font(Typeface.mono(12.5, .medium)).foregroundStyle(Palette.text)
        }
    }
}

/// The form that declares the sourcing policy, or changes it starting from `policy`. Used by the
/// Sourcing tab and by the job page's Declare approvers sheet; it sends one hub command.
struct PolicyForm: View {
    let cancel: (() -> Void)?
    let declared: () -> Void
    /// In a sheet, which covers the banner: the hub's refusal is shown in the form.
    let showsRefusal: Bool
    @EnvironmentObject private var store: WorkspaceStore
    @State private var failure: Banner?
    @State private var days: String
    @State private var gst: String
    @State private var approvers: String
    /// The policy as it was when the form opened, not as it is when the view is drawn again.
    @State private var started: JSON?
    @State private var sending = false

    /// Starts from the declared `policy` when changing it; empty when declaring the first one.
    init(policy: JSON?, cancel: (() -> Void)?, declared: @escaping () -> Void, showsRefusal: Bool = false) {
        self.cancel = cancel
        self.declared = declared
        self.showsRefusal = showsRefusal
        _started = State(initialValue: policy)
        _days = State(initialValue: policy?["offer_validity_days"]?.int.map(String.init) ?? "")
        _gst = State(initialValue: policy?["gst_basis_points"]?.int.map { Format.percentText(basisPoints: $0) } ?? "")
        _approvers = State(initialValue: (policy?["approvers"]?.strings ?? []).joined(separator: ", "))
    }

    static func notApproverText(_ actor: String) -> String {
        "You act as \(actor), who is not named here. The hub will refuse your approvals, receipts, confirmations and finished builds."
    }

    /// The approvers as typed, or nil when one is not a valid actor name. Names are checked, never rewritten.
    private var people: [String]? {
        let named = approvers.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard named.allSatisfy(Format.isIdentifier) else { return nil }
        return named.isEmpty ? [store.actor] : named
    }

    private var validity: Int? {
        OfferDraft.leadDays(days).flatMap { $0 > 0 ? $0 : nil }
    }

    private var gstPoints: Int? { Format.basisPoints(fromPercent: gst) }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .bottom, spacing: 12) {
                LabeledField(label: "Offers valid · days") { TextField("30", text: $days).textFieldStyle(.plain).fieldStyle().frame(width: 190) }
                LabeledField(label: "GST · percent") { TextField("15", text: $gst).textFieldStyle(.plain).fieldStyle().frame(width: 110) }
                LabeledField(label: "People who may approve · comma separated") {
                    TextField(store.actor, text: $approvers).textFieldStyle(.plain).fieldStyle()
                }
                if let cancel { Button("Cancel", action: cancel).buttonStyle(GhostButtonStyle()).keyboardShortcut(.cancelAction) }
                Button { declare() } label: { BusyLabel(title: "Declare", systemImage: "checkmark.seal", busy: sending) }
                    .buttonStyle(AccentButtonStyle())
                    .disabled(validity == nil || gstPoints == nil || people == nil || sending || store.isBusy("sourcing"))
            }
            if people == nil {
                Text("A name may use only a to z, 0 to 9, - and _, up to 64 characters. It must be exactly the name the person acts under.")
                    .font(Typeface.caption).foregroundStyle(Palette.warning).fixedSize(horizontal: false, vertical: true)
            } else if let people, !people.contains(store.actor) {
                Text(Self.notApproverText(store.actor)).font(Typeface.caption).foregroundStyle(Palette.warning).fixedSize(horizontal: false, vertical: true)
            }
            if !days.isEmpty && validity == nil {
                Text("Offers stay valid for a whole number of days above zero.").font(Typeface.caption).foregroundStyle(Palette.warning)
            }
            if !gst.isEmpty && gstPoints == nil {
                Text("GST is a percentage from 0 to 100 with up to two decimals, such as 15 or 12.5.").font(Typeface.caption).foregroundStyle(Palette.warning)
            }
            if showsRefusal, let failure { JobRefusal(banner: failure) }
            Text("The people named here are the only ones who can approve a substitute, mark items received, confirm requirements, finish a build, accept a machining finding, approve a job for release or record a qualification step. The 30 and 15 shown are examples; type your own.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func declare() {
        guard let validity, let gstPoints, let people else { return }
        Task {
            sending = true
            failure = nil
            let done = await store.declareSourcingPolicy(validityDays: validity, gstBasisPoints: gstPoints, approvers: people,
                                                         startedFrom: started)
            sending = false
            if done { declared() } else { failure = store.failureBanner }
        }
    }
}

private struct OfferSheet: View {
    @State var draft: OfferDraft
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Record an offer").font(Typeface.title).foregroundStyle(Palette.text)
            Text("Enter only what the listing states. Leave a field empty if the listing does not state it; the harness records it as not stated.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 12) {
                LabeledField(label: "Supplier") { TextField("fastener-co", text: $draft.supplier).textFieldStyle(.plain).fieldStyle() }
                LabeledField(label: "Lead time · days") { TextField("", text: $draft.leadDays).textFieldStyle(.plain).fieldStyle().frame(width: 120) }
            }
            LabeledField(label: "Link to the listing") { TextField("https://", text: $draft.url).textFieldStyle(.plain).fieldStyle() }
            HStack(alignment: .bottom, spacing: 12) {
                LabeledField(label: "Price of one pack") { TextField("11.50", text: $draft.price).textFieldStyle(.plain).fieldStyle().frame(width: 110) }
                LabeledField(label: "Currency") { TextField("NZD", text: $draft.currency).textFieldStyle(.plain).fieldStyle().frame(width: 70) }
                LabeledField(label: "Price") { Segmented(options: [(Bool?.some(true), "INCL GST"), (Bool?.some(false), "EX GST")], selection: $draft.gstIncluded) }
                LabeledField(label: "Pack holds · \(draft.packUnit)") { TextField("50", text: $draft.packSize).textFieldStyle(.plain).fieldStyle().frame(width: 100) }
            }
            LabeledField(label: "Saved copy of the listing · required") {
                HStack {
                    Text(draft.capture?.lastPathComponent ?? "None chosen").font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                    Spacer()
                    Button("Choose…", action: choose).buttonStyle(GhostButtonStyle())
                }
                .card(padding: 12, fill: Palette.well)
            }
            Text("The saved copy (a page saved as HTML or PDF, or a screenshot) is the evidence for the price. Specification attributes are compared by the hub; record those with the command line for now.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            ForEach(draft.problems, id: \.self) { problem in
                Text(problem).font(Typeface.caption).foregroundStyle(Palette.warning).fixedSize(horizontal: false, vertical: true)
            }
            SheetActions(title: "Record offer", systemImage: "plus", enabled: draft.isReady) {
                await store.recordOffer(draft)
            }
        }
        .padding(24)
        .frame(width: 600)
        .background(Palette.card)
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.message = "Choose the saved copy of the listing: a page saved from the browser, a PDF, a text file or a screenshot."
        if panel.runModal() == .OK { draft.capture = panel.url }
    }
}

// MARK: - Build

struct BuildTab: View {
    let product: ProductRecord
    let revision: ProductRevisionRecord
    @EnvironmentObject private var store: WorkspaceStore
    @State private var selected: String?
    @State private var quantity = "1"
    @State private var sourcing: SourceRequest?

    private var builds: [BuildRecord] { store.state.products.builds(of: product) }
    private var build: BuildRecord? { builds.first { $0.id == selected } ?? builds.first }

    var body: some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            HStack(spacing: 10) {
                if builds.count > 1 {
                    Segmented(options: builds.map { ($0.id, $0.id.uppercased()) },
                              selection: Binding(get: { build?.id ?? "" }, set: { selected = $0 }))
                }
                Spacer()
                MonoLabel("Units")
                TextField("1", text: $quantity).textFieldStyle(.plain).fieldStyle().frame(width: 60)
                CommandButton("Start a build", systemImage: "hammer", key: "build", enabled: (Format.wholeCount(quantity) ?? 0) >= 1) {
                    guard let count = Format.wholeCount(quantity), count > 0 else { return }
                    Task { selected = await store.startBuild(product: product, revision: revision.id, quantity: count) ?? selected }
                }
                .buttonStyle(builds.isEmpty ? AnyButtonStyle(AccentButtonStyle()) : AnyButtonStyle(GhostButtonStyle()))
                .help("Starts a build of the revision shown above")
            }
            if let build {
                checklist(build)
            } else {
                Panel("No builds yet") {
                    EmptyState(icon: "hammer", title: "Build one",
                               message: "Starting a build freezes the list of everything it needs. Each line is then marked as ordered, received or made, with where it came from.")
                }
            }
        }
        .sheet(item: $sourcing) { request in
            SourceSheet(request: request).environmentObject(store)
        }
    }

    private func checklist(_ build: BuildRecord) -> some View {
        let id = build.id
        let answer = store.hubInfo("asbuilt:\(id)") { try $0.asBuilt(id) }
        return HubAnswer(answer: answer) { built in
            let lines = built["lines"]?.array ?? []
            let differences = built["differences"]?.array ?? []
            VStack(alignment: .leading, spacing: Metric.gutter) {
                HStack(spacing: Metric.gutter) {
                    StatTile(label: "Build", value: build.id, caption: "\(build.quantity) unit\(build.quantity == 1 ? "" : "s") · revision \(Format.short(build.productRevision))", icon: "hammer")
                    StatTile(label: "In hand", value: "\(build.inHand)", unit: "of \(build.lines.count)", caption: build.finished ? "Finished" : "Lines received or made",
                             tone: build.inHand == build.lines.count ? .positive : .neutral, icon: "checkmark.circle")
                    StatTile(label: "Differences from design", value: "\(differences.count)", caption: "Substitutions, computed by the hub",
                             tone: differences.isEmpty ? .neutral : .warning, icon: "arrow.left.arrow.right")
                }
                VStack(spacing: 0) {
                    TableHeader(columns: [Column(title: "Item"), Column(title: "Need", width: 80, alignment: .trailing),
                                          Column(title: "Status", width: 100, alignment: .trailing), Column(title: "Next", width: 250, alignment: .trailing)])
                    Divided()
                    ForEach(lines.indices, id: \.self) { index in
                        lineRow(build, lines[index], record: build.lines.first { $0.index == index })
                        if index != lines.count - 1 { Divided() }
                    }
                }
                .card(padding: 0)
                if !differences.isEmpty {
                    Panel("Differences from the design") {
                        VStack(alignment: .leading, spacing: 10) {
                            ForEach(differences.indices, id: \.self) { index in
                                let difference = differences[index]
                                AlertRow(text: "\(difference["designed"]?["name"]?.string ?? "") was designed; \(difference["used"]?["name"]?.string ?? "another item") was used.",
                                         tone: .warning, detail: "\(difference["reason"]?.string ?? "") · \(difference["by"]?.string ?? "")")
                            }
                        }
                    }
                }
                HStack {
                    Text("Deliveries by lot, serial numbers and substitutions are recorded with the command line for now.")
                        .font(Typeface.caption).foregroundStyle(Palette.tertiary)
                    Spacer()
                    if build.finished {
                        StatusPill(text: "FINISHED", tone: .positive)
                    } else {
                        CommandButton("Finish build", systemImage: "checkmark", key: "build:\(build.id)",
                                      enabled: build.inHand == build.lines.count) { Task { await store.finishBuild(build.id) } }
                            .buttonStyle(PrimaryButtonStyle())
                    }
                }
            }
        }
    }

    private func sourceText(_ source: JSON?) -> String {
        guard let source, !source.isNull else { return "No source yet" }
        switch source["from"]?.string {
        case "offer": return "Offer \(Format.short(source["offer"]?.string ?? ""))\(source["order_reference"]?.string.map { " · \($0)" } ?? "")"
        case "run": return "Run \(source["run"]?.string ?? "")"
        case "stock": return "Stock · \(source["note"]?.string ?? "")"
        default: return "Recorded"
        }
    }

    private func lineRow(_ build: BuildRecord, _ line: JSON, record: BuildLineRecord?) -> some View {
        let status = line["status"]?.string ?? ""
        let made = line["route"]?.string == "make"
        return HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(line["used"]?["name"]?.string ?? line["name"]?.string ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                MonoLabel(line["as_designed"]?.bool == false ? "Substituted · \(sourceText(line["source"]))" : sourceText(line["source"]),
                          color: line["as_designed"]?.bool == false ? Palette.warning : Palette.tertiary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(quantityText(line["need"])).frame(width: 80, alignment: .trailing)
            HStack { Spacer(); StatusPill(text: readable(status).uppercased(), tone: .forBuildStatus(status)) }.frame(width: 100)
            HStack(spacing: 6) {
                Spacer()
                if let record, !build.finished {
                    if (status == "to_get" || status == "to_make"), record.status == "to_get" || record.status == "to_make" {
                        Button(made ? "In work" : "Ordered") {
                            Task { await store.setBuildStatus(build: build.id, line: record, status: made ? "in_work" : "ordered", source: nil) }
                        }
                        .buttonStyle(GhostButtonStyle(compact: true))
                        .disabled(store.isBusy("build:\(build.id)"))
                    }
                    if !record.inHand {
                        Button(made ? "Made…" : "Received…") {
                            sourcing = SourceRequest(build: build.id, line: record, status: made ? "made" : "received")
                        }
                        .buttonStyle(GhostButtonStyle(compact: true))
                        .disabled(store.isBusy("build:\(build.id)"))
                    }
                }
            }
            .frame(width: 250)
        }
        .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
        .padding(.horizontal, 14).padding(.vertical, 10)
    }
}

/// Lets one view choose between two button styles.
struct AnyButtonStyle: ButtonStyle {
    private let make: (Configuration) -> AnyView

    init<S: ButtonStyle>(_ style: S) {
        make = { AnyView(style.makeBody(configuration: $0)) }
    }

    func makeBody(configuration: Configuration) -> some View {
        make(configuration)
    }
}

struct SourceRequest: Identifiable {
    let build: String
    let line: BuildLineRecord
    let status: String
    var id: String { "\(build):\(line.index):\(status)" }
}

/// A line is in hand only with a source: the sheet asks where the items came from.
private struct SourceSheet: View {
    let request: SourceRequest
    @EnvironmentObject private var store: WorkspaceStore
    @State private var kind = "stock"
    @State private var note = ""
    @State private var offer = ""
    @State private var reference = ""

    /// The hub's answer for the offers of the item actually used.
    private var answer: JSON? {
        let item = request.line.usedItem
        return store.hubInfo("offers:\(item.key)") { try $0.offers(for: item) }
    }

    private func usable(_ offers: JSON) -> [JSON] {
        (offers["offers"]?.array ?? []).filter { $0["standing"]?.string != "rejected" }
    }

    private var source: BuildSource? {
        let trimmedNote = note.trimmingCharacters(in: .whitespaces)
        let trimmedReference = reference.trimmingCharacters(in: .whitespaces)
        switch kind {
        case "offer": return offer.isEmpty ? nil : .offer(offer, orderReference: trimmedReference.isEmpty ? nil : trimmedReference)
        case "run": return trimmedNote.isEmpty ? nil : .run(trimmedNote)
        default: return trimmedNote.isEmpty ? nil : .stock(trimmedNote)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Where did these come from?").font(Typeface.title).foregroundStyle(Palette.text)
            Text("A line is marked \(readable(request.status)) only with a source. Only a person named in the sourcing policy can do this.")
                .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            Segmented(options: [("stock", "FROM STOCK"), ("offer", "FROM AN OFFER"), ("run", "FROM A RUN")], selection: $kind)
            switch kind {
            case "offer":
                HubAnswer(answer: answer) { result in
                    let offers = usable(result)
                    if offers.isEmpty {
                        Text("No offer is recorded for this item. Record one on the Sourcing tab, or choose another source.")
                            .font(Typeface.caption).foregroundStyle(Palette.warning)
                    } else {
                        LabeledField(label: "Offer") {
                            Picker("", selection: $offer) {
                                Text("Choose…").tag("")
                                ForEach(offers.indices, id: \.self) { index in
                                    let listed = offers[index]
                                    Text("\(listed["content"]?["spec"]?["supplier"]?.string ?? "") · \(Format.short(listed["offer"]?.string ?? ""))").tag(listed["offer"]?.string ?? "")
                                }
                            }
                            .labelsHidden()
                        }
                        LabeledField(label: "Order number · optional") { TextField("PO-1001", text: $reference).textFieldStyle(.plain).fieldStyle() }
                    }
                }
            case "run":
                LabeledField(label: "Run identifier") { TextField("run-1", text: $note).textFieldStyle(.plain).fieldStyle() }
            default:
                LabeledField(label: "Which stock") { TextField("Bin 12, March batch", text: $note).textFieldStyle(.plain).fieldStyle() }
            }
            SheetActions(title: "Mark \(readable(request.status))", systemImage: "checkmark", enabled: source != nil) {
                await store.setBuildStatus(build: request.build, line: request.line, status: request.status, source: source)
            }
        }
        .padding(24)
        .frame(width: 500)
        .background(Palette.card)
    }
}

// MARK: - Requirements

struct RequirementsTab: View {
    let revision: ProductRevisionRecord
    @EnvironmentObject private var store: WorkspaceStore
    @State private var answering: String?

    private var answer: JSON? {
        let id = revision.id
        return store.hubInfo("matrix:\(id)") { try $0.requirementMatrix(id) }
    }

    var body: some View {
        HubAnswer(answer: answer) { matrix in
            let rows = matrix["requirements"]?.array ?? []
            let proposals = matrix["proposals"]?.array ?? []
            let open = matrix["open_assumptions"]?.array ?? []
            VStack(alignment: .leading, spacing: Metric.gutter) {
                HStack {
                    AlertRow(text: matrix["all_verified"]?.bool == true ? "Every confirmed requirement is verified for this exact revision."
                             : (rows.isEmpty ? "This product has no confirmed requirement, so nothing is verified." : "Not every requirement is verified for this exact revision."),
                             tone: matrix["all_verified"]?.bool == true ? .positive : .warning,
                             detail: "A result counts only for the revision it was recorded on")
                    CommandButton("Run the hub's checks", systemImage: "play", key: "checks:\(revision.id)",
                                  enabled: !rows.isEmpty) { Task { await store.runProductChecks(revision.id) } }
                        .buttonStyle(PrimaryButtonStyle())
                }
                .card(padding: 12)
                if !rows.isEmpty { table(rows) }
                if !proposals.isEmpty { proposalPanel(proposals) }
                if !open.isEmpty { assumptionPanel(open) }
                if rows.isEmpty && proposals.isEmpty {
                    Panel("No requirements yet") {
                        Text("A requirement says what the product must meet and how that is checked, for example \"costs at most $12 ex GST to buy\". Add them with the command line; they appear here to confirm and check.")
                            .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
        }
        .sheet(item: Binding(get: { answering.map(IdentifiedText.init) }, set: { answering = $0?.text })) { assumption in
            TextPromptSheet(title: "Give the real answer", message: "Everything that rested on this assumption is marked stale, so it is checked again.",
                            placeholder: "Concrete block", action: "Record answer") { text in
                await store.answerAssumption(assumption.text, answer: text)
            }
            .environmentObject(store)
        }
    }

    private func table(_ rows: [JSON]) -> some View {
        VStack(spacing: 0) {
            TableHeader(columns: [Column(title: "Requirement"), Column(title: "Checked by", width: 110, alignment: .trailing), Column(title: "State", width: 190, alignment: .trailing)])
            Divided()
            ForEach(rows.indices, id: \.self) { index in
                let row = rows[index]
                let state = row["state"]?.string ?? ""
                HStack(alignment: .top, spacing: 12) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(row["statement"]?.string ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).fixedSize(horizontal: false, vertical: true)
                        Text(row["reason"]?.string ?? "").font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    Text(row["method"]?.string ?? "none").font(Typeface.mono(11.5)).foregroundStyle(Palette.secondary).frame(width: 110, alignment: .trailing)
                    HStack { Spacer(); StatusPill(text: readable(state).uppercased(), tone: .forRequirement(state)) }.frame(width: 190)
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                if index != rows.count - 1 { Divided() }
            }
        }
        .card(padding: 0)
    }

    private func proposalPanel(_ proposals: [JSON]) -> some View {
        Panel("Proposed, not yet counted", subtitle: "A requirement counts only once a named person confirms it.") {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(proposals.indices, id: \.self) { index in
                    let proposal = proposals[index]
                    HStack {
                        Text(proposal["statement"]?.string ?? "").font(Typeface.caption).foregroundStyle(Palette.text).fixedSize(horizontal: false, vertical: true)
                        Spacer()
                        if !store.state.products.isSettled(proposal["requirement"]?.string ?? "") {
                            Button("Confirm") { Task { await store.confirmProductRequirement(proposal["requirement"]?.string ?? "") } }
                                .buttonStyle(GhostButtonStyle(compact: true))
                                .disabled(store.isBusy("requirement"))
                        }
                    }
                }
            }
        }
    }

    private func assumptionPanel(_ open: [JSON]) -> some View {
        Panel("Open assumptions", subtitle: "Work continued on these. Confirm each, or give the real answer.") {
            VStack(alignment: .leading, spacing: 12) {
                ForEach(open.indices, id: \.self) { index in
                    let assumption = open[index]
                    let id = assumption["assumption"]?.string ?? ""
                    HStack(alignment: .top) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(assumption["question"]?.string ?? "").font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                            Text("Assumed: \(assumption["assumed"]?.string ?? "")").font(Typeface.caption).foregroundStyle(Palette.secondary)
                        }
                        Spacer()
                        if !store.state.products.isSettled(id) {
                            Button("That's right") { Task { await store.answerAssumption(id, answer: nil) } }.buttonStyle(GhostButtonStyle(compact: true))
                                .disabled(store.isBusy("assumption"))
                            Button("Answer differently…") { answering = id }.buttonStyle(GhostButtonStyle(compact: true))
                                .disabled(store.isBusy("assumption"))
                        }
                    }
                }
            }
        }
    }
}
