import SwiftUI

/// The latest quote on this revision, ex GST first, with the hub's status.
struct QuoteSummaryCard: View {
    let revision: RevisionRecord
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let quote = store.state.quotes.first(where: { $0.revision == revision.id }), let price = quote.price, let total = price.total {
            Panel("Quote", accessory: { QuoteStatusPill(answer: store.quoteAnswers[quote.id]) }) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(Amount.dollars(total.exGST)).font(Typeface.ui(28, .semibold)).tracking(-0.5).foregroundStyle(Palette.text)
                            .monospacedDigit()
                        Text("ex GST").font(Typeface.caption).foregroundStyle(Palette.secondary)
                    }
                    Text("\(Amount.dollars(total.inclGST)) incl GST · GST \(Amount.dollars(total.gst))")
                        .font(Typeface.mono(11.5)).foregroundStyle(Palette.secondary)
                }
                VStack(spacing: 0) {
                    row("Setup", price.setup)
                    row("Material\(revision.material.map { " · \($0)" } ?? "")", price.material)
                    row("Machining\(price.machiningMinutesPerPart.map { " · \($0.formatted(.number.precision(.fractionLength(1)))) min/part" } ?? "")", price.machining)
                    row("Per part · \(price.quantity) off", price.perPart)
                }
                .padding(.top, 2)
                if let lead = quote.leadTime {
                    Text("\(lead.text)\(store.quoteAnswers[quote.id]?.shipText.map { " · ships about \($0)" } ?? "")")
                        .font(Typeface.mono(10.5)).foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Text("\(quote.profileName)\(quote.expiresAt.map { " · to \($0.formatted(date: .abbreviated, time: .omitted))" } ?? "") · void on a new revision")
                    .font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
            }
        }
    }

    /// One cost line: ex GST first, incl GST beneath it.
    private func row(_ label: String, _ amount: Amount?) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(label).font(Typeface.caption).foregroundStyle(Palette.secondary).lineLimit(1)
            Spacer()
            VStack(alignment: .trailing, spacing: 1) {
                Text(amount.map { Amount.dollars($0.exGST) } ?? "—").font(Typeface.mono(12)).foregroundStyle(Palette.text)
                if let amount {
                    Text("\(Amount.dollars(amount.inclGST)) incl").font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary)
                }
            }
        }
        .padding(.vertical, 5)
        .overlay(alignment: .top) { Divided() }
    }
}

/// How the part fits the capable machine: travel and tool reach. The bars are
/// computed for display; the verdict comes from the recorded DFM evidence.
struct MachineFitCard: View {
    let revision: RevisionRecord
    let inspection: InspectionReport?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let report = store.dfm(for: revision.id), let evidence = store.state.latestEvidence("dfm.check", for: revision.id) {
            let result = report.profiles.first(where: \.capable) ?? report.profiles.first
            let profile = store.profiles.first { $0.name == result?.id }
            Panel("Machine fit\(result.map { " · \($0.id)" } ?? "")", accessory: {
                CheckPill(passed: evidence.passed, stale: store.staleManufacturability(revision), pass: "CAPABLE", fail: "BLOCKED")
            }) {
                if let profile, let size = inspection?.size, size.count == 3, profile.travel_mm.count == 3 {
                    let allowance = store.priceBook?.stock_allowance_mm_per_side ?? 0
                    VStack(spacing: 9) {
                        ForEach(0..<3, id: \.self) { axis in
                            let needed = size[axis] + 2 * allowance
                            Meter(label: "Travel \(["X", "Y", "Z"][axis])",
                                  fraction: profile.travel_mm[axis] > 0 ? needed / profile.travel_mm[axis] : 2,
                                  value: "\(Format.mm(needed)) / \(Format.mm(profile.travel_mm[axis]))")
                        }
                        if let reach = reachNeeded, let tool = profile.tools.max(by: { $0.reach_mm < $1.reach_mm }) {
                            Meter(label: "Reach · ⌀\(Format.mm(tool.diameter_mm)) tool", fraction: reach / max(tool.reach_mm, 0.001),
                                  value: "\(Format.mm(reach)) / \(Format.mm(tool.reach_mm))")
                        }
                    }
                }
                ForEach(result?.findings ?? []) { finding in
                    AlertRow(text: finding.reason, tone: finding.severity == "blocking" ? .critical : .warning)
                }
                Text("Bars drawn for display · verdict \(Format.short(evidence.id))").font(Typeface.mono(10.5)).foregroundStyle(Palette.tertiary)
            }
        }
    }

    /// Through holes are reached from both faces, so half their length; blind holes need their full depth.
    private var reachNeeded: Double? {
        inspection?.features.compactMap { feature in
            feature.length.map { feature.through == true ? $0 / 2 : $0 }
        }.max()
    }
}
