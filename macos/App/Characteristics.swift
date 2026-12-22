import SwiftUI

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
            MonoLabel("Nominal").frame(width: 96, alignment: .trailing)
            MonoLabel("Tolerance").frame(width: 138, alignment: .trailing)
            MonoLabel("Measured").frame(width: 96, alignment: .trailing)
            MonoLabel("Band").frame(width: 84)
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
                        Text(detail).font(Typeface.ui(11)).foregroundStyle(Palette.secondary).lineLimit(3)
                            .fixedSize(horizontal: false, vertical: true).help(detail)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                // Long figures wrap or shrink, never lose their unit; the full text is in the help.
                Text(row.nominalText).lineLimit(2).minimumScaleFactor(0.8).multilineTextAlignment(.trailing)
                    .fixedSize(horizontal: false, vertical: true).frame(width: 96, alignment: .trailing).help(row.nominalText)
                Text(row.toleranceText).lineLimit(2).multilineTextAlignment(.trailing)
                    .fixedSize(horizontal: false, vertical: true).frame(width: 138, alignment: .trailing).help(row.toleranceText)
                VStack(alignment: .trailing, spacing: 2) {
                    Text(row.measuredText ?? "—")
                    if let stated = row.measuredAsStated {
                        Text(stated).font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary)
                    }
                }
                .lineLimit(1).minimumScaleFactor(0.8)
                .frame(width: 96, alignment: .trailing)
                .help([row.measuredText, row.measuredAsStated].compactMap { $0 }.joined(separator: " · "))
                ToleranceBand(position: row.bandPosition, status: row.status).frame(width: 84, height: 14)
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
        .accessibilityLabel("\(row.balloon), \(row.title), measured \([row.measuredText, row.measuredAsStated].compactMap { $0 }.joined(separator: ", "))")
    }

    @ViewBuilder private var statusLabel: some View {
        switch row.status {
        case .met: label("Met", Palette.positive)
        case .notMet: label("Not met", Palette.critical)
        case .notChecked: label("Not checked", Palette.secondary)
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
/// Its colour is the hub's verdict; the app never decides in or out itself.
struct ToleranceBand: View {
    let position: Double?
    let status: Characteristic.Status

    var body: some View {
        Canvas { context, size in
            guard let position else { return }
            let inset: CGFloat = 12
            let band = CGRect(x: inset, y: size.height / 2 - 3, width: size.width - inset * 2, height: 6)
            let color = status == .met ? Palette.positive : (status == .notMet ? Palette.critical : Palette.secondary)
            context.fill(Path(band), with: .color(color.opacity(0.15)))
            context.stroke(Path(band), with: .color(color), lineWidth: 0.8)
            let x = band.minX + band.width * CGFloat(min(max(position, -0.15), 1.15))
            context.fill(Path(CGRect(x: x - 1.2, y: 1, width: 2.4, height: size.height - 2)), with: .color(Palette.text))
        }
        .accessibilityHidden(true)
    }
}
