import AppKit
import SwiftUI

// MARK: - Labels

/// Small uppercase monospaced label used for section names and data keys.
struct MonoLabel: View {
    let text: String
    var color: Color = Palette.tertiary
    var lines = 1

    init(_ text: String, color: Color = Palette.tertiary, lines: Int = 1) {
        self.text = text
        self.color = color
        self.lines = lines
    }

    var body: some View {
        Text(text.uppercased())
            .font(Typeface.mono(10, .medium))
            .tracking(0.9)
            .foregroundStyle(color)
            .lineLimit(lines)
            .fixedSize(horizontal: false, vertical: lines > 1)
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
                .font(Typeface.ui(size, .medium))
                .tracking(-0.6)
                .foregroundStyle(Palette.text)
                .monospacedDigit()
                .rollingDigits()
            if let unit {
                Text(unit)
                    .font(Typeface.ui(size * 0.42, .medium))
                    .foregroundStyle(Palette.secondary)
            }
        }
        .lineLimit(1)
        .minimumScaleFactor(0.6)
        .animation(.easeOut(duration: 0.35), value: value)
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

    /// The well and hairline of a list or table set into a card.
    func wellCard() -> some View {
        background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
            .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).strokeBorder(Palette.hairline))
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

/// A stored check's verdict, or that it must be run again because something it rested on has changed.
struct CheckPill: View {
    let passed: Bool
    let stale: String?
    let pass: String
    let fail: String

    var body: some View {
        if let stale {
            StatusPill(text: "CHECK AGAIN", tone: .warning).help(stale)
        } else {
            StatusPill(text: passed ? pass : fail, tone: passed ? .positive : .warning)
        }
    }
}

/// A thin horizontal meter with a label and value, used for envelope and reach checks.
struct Meter: View {
    let label: String
    let fraction: Double
    let value: String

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

/// Shared chrome for the app's buttons: hover, press and disabled states with
/// short easing. Motion is dropped when Reduce Motion is on.
private struct ButtonChrome<Label: View>: View {
    enum Kind { case primary, ghost }

    let label: Label
    let kind: Kind
    let compact: Bool
    let isPressed: Bool
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var hovering = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: min(8, Metric.smallRadius + 1), style: .continuous)
        let live = isEnabled && hovering
        label
            .font(Typeface.ui(12.5, kind == .primary ? .semibold : .medium))
            .padding(.horizontal, compact ? 8 : (kind == .primary ? 13 : 12))
            .padding(.vertical, compact ? 5 : 7)
            .foregroundStyle(kind == .primary ? Palette.onPrimary : Palette.text)
            .background(shape.fill(fill(live: live)))
            .overlay {
                if kind == .primary {
                    // A wash of the label colour lightens a dark button and darkens a light one.
                    shape.fill(Palette.onPrimary.opacity(isPressed ? 0.16 : (live ? 0.09 : 0)))
                }
            }
            .overlay(shape.strokeBorder(border(live: live), lineWidth: 1))
            .shadow(color: .black.opacity(kind == .primary && live && !isPressed ? 0.14 : 0), radius: 3, y: 1)
            .scaleEffect(isPressed && !reduceMotion ? 0.98 : 1)
            .opacity(isEnabled ? 1 : 0.42)
            .contentShape(shape)
            .onHover { hovering = $0 }
            .animation(.easeOut(duration: 0.12), value: live)
            .animation(.easeOut(duration: 0.08), value: isPressed)
    }

    private func fill(live: Bool) -> Color {
        switch kind {
        case .primary: return Palette.primary
        case .ghost: return isPressed ? Palette.hairlineStrong : (live ? Palette.raised : Palette.card)
        }
    }

    private func border(live: Bool) -> Color {
        switch kind {
        case .primary: return .clear
        case .ghost:
            if ThemeSpec.current.cardStyle == .outlined { return Palette.text }
            return live ? Palette.text.opacity(0.32) : Palette.hairlineStrong
        }
    }
}

struct PrimaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        ButtonChrome(label: configuration.label, kind: .primary, compact: false, isPressed: configuration.isPressed)
    }
}

/// The emphasised action of a screen. Uses the theme's primary colour, as the primary style does.
typealias AccentButtonStyle = PrimaryButtonStyle

struct GhostButtonStyle: ButtonStyle {
    var compact = false

    func makeBody(configuration: Configuration) -> some View {
        ButtonChrome(label: configuration.label, kind: .ghost, compact: compact, isPressed: configuration.isPressed)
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

/// A button label that swaps its icon for a spinner while its work runs.
struct BusyLabel: View {
    let title: String
    let systemImage: String
    var busy = false

    var body: some View {
        HStack(spacing: 6) {
            ZStack {
                Image(systemName: systemImage).opacity(busy ? 0 : 1)
                if busy { Spinner(size: 11) }
            }
            .frame(width: 14)
            Text(title)
        }
        .animation(.easeOut(duration: 0.15), value: busy)
    }
}

/// A button for one hub command. The key names the command in `WorkspaceStore.perform`: while it runs the
/// icon is a spinner and the button is off. `enabled` is the caller's own condition; each caller keeps its
/// own `.buttonStyle` and `.help`.
struct CommandButton: View {
    @EnvironmentObject private var store: WorkspaceStore
    let title: String
    let systemImage: String
    let key: String
    var enabled = true
    let action: () -> Void

    init(_ title: String, systemImage: String, key: String, enabled: Bool = true, action: @escaping () -> Void) {
        self.title = title
        self.systemImage = systemImage
        self.key = key
        self.enabled = enabled
        self.action = action
    }

    var body: some View {
        let busy = store.isBusy(key)
        Button(action: action) { BusyLabel(title: title, systemImage: systemImage, busy: busy) }
            .disabled(!enabled || busy)
    }
}

/// The picker for which revision of a part or product is shown. The callers add their own help and label.
struct RevisionMenu: View {
    let revisions: [String]
    let shown: String
    let number: Int
    let isLatest: Bool
    let pick: (String) -> Void

    var body: some View {
        Menu {
            ForEach(Array(revisions.enumerated().reversed()), id: \.element) { index, id in
                Button {
                    pick(id)
                } label: {
                    Text("Rev \(index + 1) · \(Format.short(id))\(id == revisions.last ? " · latest" : "")")
                }
            }
        } label: {
            HStack(spacing: 6) {
                Circle().fill(isLatest ? Palette.positive : Palette.warning).frame(width: 6, height: 6)
                Text("REV \(number) · \(Format.short(shown))").font(Typeface.mono(11, .medium))
            }
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Palette.raised))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.hairline))
        .hoverWash()
    }
}

// MARK: - Segmented controls

/// Pill-shaped segmented control. The selection slides between options.
struct Segmented<Value: Hashable>: View {
    let options: [(Value, String)]
    @Binding var selection: Value
    @Namespace private var namespace
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 2) {
            ForEach(options.indices, id: \.self) { index in
                SegmentButton(
                    title: options[index].1,
                    selected: options[index].0 == selection,
                    namespace: namespace
                ) {
                    let value = options[index].0
                    if reduceMotion {
                        selection = value
                    } else {
                        withAnimation(.spring(response: 0.26, dampingFraction: 0.86)) { selection = value }
                    }
                }
            }
        }
        .padding(3)
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius + 2, style: .continuous).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius + 2, style: .continuous).strokeBorder(Palette.hairline))
        .fixedSize()
    }
}

private struct SegmentButton: View {
    let title: String
    let selected: Bool
    let namespace: Namespace.ID
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: max(Metric.smallRadius - 1, 0), style: .continuous)
        Button(action: action) {
            Text(title)
                .font(Typeface.mono(10.5, .medium))
                .tracking(0.6)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .foregroundStyle(selected || (hovering && isEnabled) ? Palette.text : Palette.secondary)
                .background {
                    if selected {
                        shape.fill(Palette.card)
                            .overlay(shape.strokeBorder(Palette.hairlineStrong))
                            .shadow(color: .black.opacity(0.06), radius: 1.5, y: 1)
                            .matchedGeometryEffect(id: "selection", in: namespace)
                    } else if hovering && isEnabled {
                        shape.fill(Palette.hairline)
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .animation(.easeOut(duration: 0.12), value: hovering)
        .accessibilityLabel(title)
        .accessibilityAddTraits(selected ? .isSelected : [])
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
                // In full: it is often the hub's "what to do next", which one line of capitals cut short.
                if let detail {
                    Text(detail)
                        .font(Typeface.caption)
                        .foregroundStyle(Palette.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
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

/// A digest shown short. Clicking copies the full value and confirms it briefly.
struct DigestLabel: View {
    let digest: String
    var length = 8
    @State private var copied = false
    @State private var hovering = false

    var body: some View {
        Button {
            copyToPasteboard(digest)
            copied = true
            Task {
                try? await Task.sleep(nanoseconds: 1_300_000_000)
                copied = false
            }
        } label: {
            HStack(spacing: 4) {
                Text(copied ? "Copied" : Format.short(digest, length)).font(Typeface.mono(10.5))
                Image(systemName: copied ? "checkmark" : "doc.on.doc").font(.system(size: 8.5, weight: copied ? .bold : .regular))
            }
            .foregroundStyle(copied ? Palette.positive : (hovering ? Palette.text : Palette.secondary))
            .padding(.horizontal, 4)
            .padding(.vertical, 1)
            .background(RoundedRectangle(cornerRadius: 4).fill(hovering ? Palette.hairline : .clear))
            .animation(.easeOut(duration: 0.12), value: hovering)
            .animation(.easeOut(duration: 0.15), value: copied)
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .pointerCursor()
        .help("Copy \(digest)")
        .accessibilityLabel(copied ? "Copied" : "Copy identifier \(Format.short(digest, length))")
    }
}

/// Field styling shared by the forms: the border darkens on hover and a ring
/// in the accent colour shows keyboard focus.
struct FieldStyle: ViewModifier {
    @FocusState private var focused: Bool
    @State private var hovering = false

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: max(Metric.smallRadius - 1, 0), style: .continuous)
        content
            .textFieldStyle(.plain)
            .font(Typeface.ui(12.5))
            .focused($focused)
            .padding(.horizontal, 9)
            .padding(.vertical, 6)
            .background(shape.fill(focused ? Palette.card : Palette.well))
            .overlay(shape.strokeBorder(focused ? Palette.accent : (hovering ? Palette.hairlineStrong : Palette.hairline),
                                        lineWidth: focused ? 1.2 : 1))
            .background(shape.stroke(Palette.accent.opacity(focused ? 0.22 : 0), lineWidth: 4))
            .onHover { hovering = $0 }
            .animation(.easeOut(duration: 0.12), value: focused)
            .animation(.easeOut(duration: 0.12), value: hovering)
    }
}

extension View {
    func fieldStyle() -> some View { modifier(FieldStyle()) }
}

struct LabeledField<Content: View>: View {
    let label: String
    /// More than 1 lets a long label wrap, as in a row of narrow fields.
    var lines: Int = 1
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            MonoLabel(label, lines: lines)
            content()
        }
    }
}

extension VerticalAlignment {
    private enum FieldTop: AlignmentID {
        static func defaultValue(in dimensions: ViewDimensions) -> CGFloat { dimensions[.top] }
    }

    /// The top of a field's input, so a row of fields lines up its inputs when one label wraps.
    static let fieldTop = VerticalAlignment(FieldTop.self)
}

func copyToPasteboard(_ text: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(text, forType: .string)
}
