import SwiftUI

/// One measured characteristic, numbered to match the balloons on the drawing.
struct Characteristic: Identifiable {
    enum Status { case met, notMet, unconfirmed, reference }

    let id: String
    let balloon: String
    let title: String
    let detail: String?
    let featureID: String?
    let nominal: Double?
    let upper: Double?
    let lower: Double?
    let measured: Double?
    let status: Status

    var toleranceText: String {
        guard let upper, let lower else { return "—" }
        return "+\(Format.mm(upper)) / −\(Format.mm(abs(lower)))"
    }

    /// Where the measurement sits in its tolerance band, 0 at the lower limit and 1 at the upper.
    var bandPosition: Double? {
        guard let nominal, let upper, let lower, let measured, upper - lower > 1e-12 else { return nil }
        return (measured - (nominal + lower)) / (upper - lower)
    }

    /// Builds the rows from the inspection, the part's requirements and the latest check outcomes.
    static func rows(inspection: InspectionReport, requirements: [RequirementRecord], outcomes: [JSON]) -> [Characteristic] {
        var rows: [Characteristic] = []
        for (index, feature) in inspection.features.enumerated() {
            let number = "\(index + 1)"
            let diameterRequirement = requirements.first {
                $0.feature == feature.id && $0.kind == "dimension" && ($0.detail["measure"]?.string ?? "diameter") == "diameter"
            }
            rows.append(row(number, "\(feature.title) ⌀", feature, measured: feature.diameter, requirement: diameterRequirement, outcomes: outcomes))
            if let length = feature.length {
                let depthRequirement = requirements.first {
                    $0.feature == feature.id && $0.kind == "dimension" && $0.detail["measure"]?.string == "length"
                }
                rows.append(row(number, feature.through == true ? "Bore length · through" : "Depth", feature,
                                measured: length, requirement: depthRequirement, outcomes: outcomes, suffix: "-depth"))
            }
        }
        let size = inspection.size
        let names = ["Length X", "Width Y", "Thickness Z"]
        if size.count == 3 {
            for axis in 0..<3 {
                rows.append(Characteristic(
                    id: "envelope-\(axis)", balloon: "\(inspection.features.count + axis + 1)", title: names[axis],
                    detail: "Bounding box", featureID: nil, nominal: nil, upper: nil, lower: nil, measured: size[axis],
                    status: .reference
                ))
            }
        }
        return rows
    }

    private static func row(
        _ balloon: String, _ title: String, _ feature: InspectionReport.Feature, measured: Double,
        requirement: RequirementRecord?, outcomes: [JSON], suffix: String = ""
    ) -> Characteristic {
        var status = Status.reference
        var detail: String? = feature.id
        if let requirement {
            detail = "“\(requirement.sourceText)” · \(requirement.isConfirmed ? "confirmed by \(requirement.confirmedBy ?? "")" : "not confirmed")"
            if !requirement.isConfirmed {
                status = .unconfirmed
            } else if let outcome = outcomes.first(where: { $0["requirement"]?.string == requirement.id })?["status"]?.string {
                status = outcome == "met" ? .met : .notMet
            } else {
                status = .unconfirmed
            }
        }
        return Characteristic(
            id: feature.id + suffix, balloon: balloon, title: title, detail: detail, featureID: feature.id,
            nominal: Tolerance(requirement?.detail["nominal"])?.value,
            upper: Tolerance(requirement?.detail["upper"])?.value,
            lower: Tolerance(requirement?.detail["lower"])?.value,
            measured: measured, status: status
        )
    }
}

struct CharacteristicsTable: View {
    let rows: [Characteristic]
    @Binding var selectedFeature: String?
    @Binding var hoveredFeature: String?

    var body: some View {
        VStack(spacing: 0) {
            header
            ForEach(rows) { row in
                CharacteristicRow(row: row, selected: row.featureID != nil && row.featureID == selectedFeature) {
                    guard let feature = row.featureID else { return }
                    selectedFeature = selectedFeature == feature ? nil : feature
                }
                .onHover { inside in
                    if inside { hoveredFeature = row.featureID } else if hoveredFeature == row.featureID { hoveredFeature = nil }
                }
                if row.id != rows.last?.id { Divided() }
            }
        }
    }

    private var header: some View {
        HStack(spacing: 10) {
            MonoLabel("#").frame(width: 26, alignment: .leading)
            MonoLabel("Characteristic").frame(maxWidth: .infinity, alignment: .leading)
            MonoLabel("Nominal").frame(width: 76, alignment: .trailing)
            MonoLabel("Tolerance").frame(width: 138, alignment: .trailing)
            MonoLabel("Measured").frame(width: 84, alignment: .trailing)
            MonoLabel("Band").frame(width: 104)
            MonoLabel("Status").frame(width: 104, alignment: .leading)
        }
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
        .overlay(alignment: .bottom) { Divided() }
    }
}

private struct CharacteristicRow: View {
    let row: Characteristic
    let selected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Balloon(text: row.balloon, filled: selected).frame(width: 26, alignment: .leading)
                    .help(row.featureID.map { "Feature \($0)" } ?? "Bounding box")
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.title).font(Typeface.ui(12.5, .medium)).foregroundStyle(Palette.text)
                    if let detail = row.detail {
                        Text(detail).font(Typeface.ui(11)).foregroundStyle(Palette.secondary).lineLimit(1)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(row.nominal.map { Format.mm($0) } ?? "—").frame(width: 76, alignment: .trailing)
                Text(row.toleranceText).lineLimit(1).frame(width: 138, alignment: .trailing)
                Text(row.measured.map { Format.mm($0) } ?? "—").frame(width: 84, alignment: .trailing)
                ToleranceBand(position: row.bandPosition).frame(width: 104, height: 14)
                statusLabel.frame(width: 104, alignment: .leading)
            }
            .font(Typeface.mono(12))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(selected ? Palette.accent.opacity(0.08) : .clear)
            .overlay(alignment: .leading) { Rectangle().fill(selected ? Palette.accent : .clear).frame(width: 3) }
            .rowHover(radius: 0, enabled: !selected && row.featureID != nil)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(row.balloon), \(row.title), measured \(row.measured.map { Format.mm($0) } ?? "none")")
    }

    @ViewBuilder private var statusLabel: some View {
        switch row.status {
        case .met: label("Met", Palette.positive)
        case .notMet: label("Not met", Palette.critical)
        case .unconfirmed: label("Unconfirmed", Palette.warning)
        case .reference: Text("Reference").font(Typeface.ui(12)).foregroundStyle(Palette.secondary)
        }
    }

    private func label(_ text: String, _ color: Color) -> some View {
        HStack(spacing: 6) {
            Circle().fill(color).frame(width: 7, height: 7)
            Text(text).font(Typeface.ui(12, .semibold)).foregroundStyle(color)
        }
    }
}

struct Balloon: View {
    let text: String
    var filled = false

    var body: some View {
        Text(text)
            .font(Typeface.mono(10.5, .semibold))
            .foregroundStyle(filled ? Palette.onAccent : Palette.text)
            .frame(width: 20, height: 20)
            .background(Circle().fill(filled ? Palette.accent : Color.clear))
            .overlay(Circle().strokeBorder(filled ? Palette.accent : Palette.text, lineWidth: 1.2))
    }
}

/// The tolerance band with the measured value marked. Shown only when there is a band.
struct ToleranceBand: View {
    let position: Double?

    var body: some View {
        Canvas { context, size in
            guard let position else { return }
            let inset: CGFloat = 12
            let band = CGRect(x: inset, y: size.height / 2 - 3, width: size.width - inset * 2, height: 6)
            let ok = position >= -1e-9 && position <= 1 + 1e-9
            let color = ok ? Palette.positive : Palette.critical
            context.fill(Path(band), with: .color(color.opacity(0.15)))
            context.stroke(Path(band), with: .color(color), lineWidth: 0.8)
            let x = band.minX + band.width * CGFloat(min(max(position, -0.15), 1.15))
            context.fill(Path(CGRect(x: x - 1.2, y: 1, width: 2.4, height: size.height - 2)), with: .color(Palette.text))
        }
        .accessibilityHidden(true)
    }
}
