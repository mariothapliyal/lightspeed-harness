import AppKit
import SwiftUI

// MARK: - Labels

/// Small uppercase monospaced label used for section names and data keys.
struct MonoLabel: View {
    let text: String
    var color: Color = Palette.tertiary

    init(_ text: String, color: Color = Palette.tertiary) {
        self.text = text
        self.color = color
    }

    var body: some View {
        Text(text.uppercased())
            .font(Typeface.mono(10, .medium))
            .tracking(0.9)
            .foregroundStyle(color)
            .lineLimit(1)
    }
}

/// A large figure with a small unit, as on an instrument panel.
struct Figure: View {
    let value: String
    var unit: String?
    var size: CGFloat = 28

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(value)
                .font(.system(size: size, weight: .medium))
                .tracking(-0.6)
                .foregroundStyle(Palette.text)
                .monospacedDigit()
            if let unit {
                Text(unit)
                    .font(Typeface.ui(size * 0.42, .medium))
                    .foregroundStyle(Palette.secondary)
            }
        }
        .lineLimit(1)
        .minimumScaleFactor(0.6)
    }
}

// MARK: - Surfaces

struct CardBackground: ViewModifier {
    var padding: CGFloat = Metric.gutter
    var fill: Color = Palette.card

    func body(content: Content) -> some View {
        let spec = ThemeSpec.current
        let shape = RoundedRectangle(cornerRadius: Metric.radius, style: .continuous)
        content
            .padding(padding)
            .background {
                if spec.cardStyle == .glass {
                    ZStack { shape.fill(.ultraThinMaterial); shape.fill(fill) }
                } else {
                    shape.fill(fill)
                }
            }
            .overlay(shape.strokeBorder(spec.cardBorder, lineWidth: 1))
    }
}

extension View {
    func card(padding: CGFloat = Metric.gutter, fill: Color = Palette.card) -> some View {
        modifier(CardBackground(padding: padding, fill: fill))
    }

    func hairlineBorder(radius: CGFloat = Metric.smallRadius) -> some View {
        overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).strokeBorder(Palette.hairline))
    }
}

/// A titled card with an optional control on the right of its header.
struct Panel<Content: View, Accessory: View>: View {
    let title: String
    var subtitle: String?
    @ViewBuilder var accessory: () -> Accessory
    @ViewBuilder var content: () -> Content

    init(
        _ title: String, subtitle: String? = nil,
        @ViewBuilder accessory: @escaping () -> Accessory,
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.title = title
        self.subtitle = subtitle
        self.accessory = accessory
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .center, spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(ThemeSpec.current.uppercaseTitles ? title.uppercased() : title)
                        .font(Typeface.headline).foregroundStyle(Palette.text)
                    if let subtitle {
                        Text(subtitle).font(Typeface.caption).foregroundStyle(Palette.secondary)
                    }
                }
                Spacer(minLength: 8)
                accessory()
            }
            content()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .card()
    }
}

extension Panel where Accessory == EmptyView {
    init(_ title: String, subtitle: String? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.init(title, subtitle: subtitle, accessory: { EmptyView() }, content: content)
    }
}

// MARK: - Stats

struct StatTile: View {
    let label: String
    let value: String
    var unit: String?
    var caption: String?
    var tone: Tone = .neutral
    var icon: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                if let icon {
                    Image(systemName: icon).font(.system(size: 10, weight: .semibold)).foregroundStyle(Palette.tertiary)
                }
                MonoLabel(label)
                Spacer(minLength: 0)
            }
            Figure(value: value, unit: unit)
            if let caption {
                HStack(spacing: 5) {
                    if tone != .neutral { Circle().fill(tone.color).frame(width: 5, height: 5) }
                    Text(caption)
                        .font(Typeface.caption)
                        .foregroundStyle(tone == .neutral ? Palette.secondary : tone.color)
                        .lineLimit(1)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .card()
    }
}

enum Tone: Equatable {
    case neutral, positive, warning, critical, accent

    var color: Color {
        switch self {
        case .neutral: Palette.secondary
        case .positive: Palette.positive
        case .warning: Palette.warning
        case .critical: Palette.critical
        case .accent: Palette.accent
        }
    }
}

struct StatusPill: View {
    let text: String
    var tone: Tone = .neutral
    @Environment(\.accent) private var accent

    var body: some View {
        let color = tone == .accent ? accent : tone.color
        HStack(spacing: 5) {
            Circle().fill(color).frame(width: 6, height: 6)
            Text(text).font(Typeface.mono(10.5, .medium)).tracking(0.3)
        }
        .foregroundStyle(tone == .neutral ? Palette.secondary : color)
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(Capsule().fill(color.opacity(0.12)))
        .overlay(Capsule().strokeBorder(color.opacity(0.22)))
        .fixedSize()
    }
}

/// A thin horizontal meter with a label and value, used for envelope and reach checks.
struct Meter: View {
    let label: String
    let fraction: Double
    let value: String
    @Environment(\.accent) private var accent

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                MonoLabel(label)
                Spacer()
                Text(value).font(Typeface.mono(10.5)).foregroundStyle(Palette.secondary)
            }
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule().fill(Palette.well)
                    Capsule()
                        .fill(fraction > 1 ? Palette.critical : (fraction > 0.85 ? Palette.warning : Palette.text.opacity(0.85)))
                        .frame(width: max(3, proxy.size.width * min(fraction, 1)))
                }
            }
            .frame(height: 5)
        }
    }
}

// MARK: - Buttons

struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(Typeface.ui(12.5, .semibold))
            .padding(.horizontal, 13)
            .padding(.vertical, 7)
            .foregroundStyle(Palette.onPrimary)
            .background(RoundedRectangle(cornerRadius: min(8, Metric.smallRadius + 1), style: .continuous).fill(Palette.primary))
            .opacity(isEnabled ? (configuration.isPressed ? 0.8 : 1) : 0.35)
            .contentShape(Rectangle())
    }
}

struct AccentButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accent) private var accent

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(Typeface.ui(12.5, .semibold))
            .padding(.horizontal, 13)
            .padding(.vertical, 7)
            .foregroundStyle(Palette.onPrimary)
            .background(RoundedRectangle(cornerRadius: min(8, Metric.smallRadius + 1), style: .continuous).fill(Palette.primary))
            .opacity(isEnabled ? (configuration.isPressed ? 0.8 : 1) : 0.35)
            .contentShape(Rectangle())
    }
}

struct GhostButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    var compact = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(Typeface.ui(12.5, .medium))
            .padding(.horizontal, compact ? 8 : 12)
            .padding(.vertical, compact ? 5 : 7)
            .foregroundStyle(Palette.text)
            .background(
                RoundedRectangle(cornerRadius: min(8, Metric.smallRadius + 1), style: .continuous)
                    .fill(configuration.isPressed ? Palette.hairlineStrong : Palette.card)
            )
            .overlay(RoundedRectangle(cornerRadius: min(8, Metric.smallRadius + 1), style: .continuous)
                .strokeBorder(ThemeSpec.current.cardStyle == .outlined ? Palette.text : Palette.hairlineStrong))
            .opacity(isEnabled ? 1 : 0.4)
            .contentShape(Rectangle())
    }
}

struct IconButton: View {
    let systemImage: String
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 12, weight: .medium))
                .frame(width: 28, height: 26)
        }
        .buttonStyle(GhostButtonStyle(compact: true))
        .help(label)
        .accessibilityLabel(label)
    }
}

// MARK: - Segmented controls

/// Pill-shaped segmented control in the style of the dashboard references.
struct Segmented<Value: Hashable>: View {
    let options: [(Value, String)]
    @Binding var selection: Value

    var body: some View {
        HStack(spacing: 2) {
            ForEach(options.indices, id: \.self) { index in
                let option = options[index]
                let selected = option.0 == selection
                Button { selection = option.0 } label: {
                    Text(option.1)
                        .font(Typeface.mono(10.5, .medium))
                        .tracking(0.6)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .foregroundStyle(selected ? Palette.text : Palette.secondary)
                        .background(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .fill(selected ? Palette.raised : Color.clear)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .strokeBorder(selected ? Palette.hairlineStrong : Color.clear)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(option.1)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .padding(3)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Palette.hairline))
        .fixedSize()
    }
}

// MARK: - Empty and loading states

struct EmptyState<Actions: View>: View {
    let icon: String
    let title: String
    let message: String
    @ViewBuilder var actions: () -> Actions
    @Environment(\.accent) private var accent

    var body: some View {
        VStack(spacing: 14) {
            ZStack {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(accent.opacity(0.1))
                    .frame(width: 46, height: 46)
                Image(systemName: icon).font(.system(size: 19, weight: .medium)).foregroundStyle(accent)
            }
            VStack(spacing: 6) {
                Text(title).font(Typeface.headline).foregroundStyle(Palette.text)
                Text(message)
                    .font(Typeface.caption)
                    .foregroundStyle(Palette.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 340)
            }
            HStack(spacing: 8) { actions() }
        }
        .padding(28)
        .frame(maxWidth: .infinity)
    }
}

extension EmptyState where Actions == EmptyView {
    init(icon: String, title: String, message: String) {
        self.init(icon: icon, title: title, message: message, actions: { EmptyView() })
    }
}

struct Spinner: View {
    var size: CGFloat = 12

    var body: some View {
        ProgressView().controlSize(.small).scaleEffect(size / 16).frame(width: size, height: size)
    }
}

// MARK: - Rows

struct KeyValueRow: View {
    let key: String
    let value: String
    var mono = true

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(key).font(Typeface.caption).foregroundStyle(Palette.secondary)
            Spacer(minLength: 12)
            Text(value)
                .font(mono ? Typeface.mono(11.5) : Typeface.caption)
                .foregroundStyle(Palette.text)
                .textSelection(.enabled)
                .multilineTextAlignment(.trailing)
        }
    }
}

/// A finding or alert line with a severity icon, like an alerts rail.
struct AlertRow: View {
    let text: String
    var tone: Tone = .warning
    var detail: String?

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: icon)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(tone.color)
                .frame(width: 22, height: 22)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(tone.color.opacity(0.12)))
            VStack(alignment: .leading, spacing: 2) {
                Text(text)
                    .font(Typeface.caption)
                    .foregroundStyle(Palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                if let detail {
                    MonoLabel(detail)
                }
            }
            Spacer(minLength: 0)
        }
    }

    private var icon: String {
        switch tone {
        case .critical: "xmark.octagon"
        case .warning: "exclamationmark.triangle"
        case .positive: "checkmark"
        default: "info"
        }
    }
}

struct Divided: View {
    var body: some View { Rectangle().fill(Palette.hairline).frame(height: 1) }
}

/// A digest shown short, with a copy-on-click affordance.
struct DigestLabel: View {
    let digest: String
    var length = 8

    var body: some View {
        Button {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(digest, forType: .string)
        } label: {
            HStack(spacing: 4) {
                Text(Format.short(digest, length)).font(Typeface.mono(10.5))
                Image(systemName: "doc.on.doc").font(.system(size: 8.5))
            }
            .foregroundStyle(Palette.secondary)
        }
        .buttonStyle(.plain)
        .help("Copy \(digest)")
        .accessibilityLabel("Copy identifier \(Format.short(digest, length))")
    }
}

/// Field styling shared by the forms.
struct FieldStyle: ViewModifier {
    func body(content: Content) -> some View {
        content
            .textFieldStyle(.plain)
            .font(Typeface.ui(12.5))
            .padding(.horizontal, 9)
            .padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 7, style: .continuous).fill(Palette.well))
            .overlay(RoundedRectangle(cornerRadius: 7, style: .continuous).strokeBorder(Palette.hairline))
    }
}

extension View {
    func fieldStyle() -> some View { modifier(FieldStyle()) }
}

struct LabeledField<Content: View>: View {
    let label: String
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            MonoLabel(label)
            content()
        }
    }
}

func copyToPasteboard(_ text: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
}
