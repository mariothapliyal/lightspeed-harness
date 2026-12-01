import AppKit
import SwiftUI

// MARK: - Colour tokens

extension Color {
    /// A colour with separate light and dark values that follows the window's appearance.
    init(light: NSColor, dark: NSColor) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark : light
        })
    }

    init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(nsColor: NSColor(hex: hex, alpha: alpha))
    }
}

extension NSColor {
    convenience init(hex: UInt32, alpha: CGFloat = 1) {
        self.init(
            srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: alpha
        )
    }
}

enum Palette {
    static let canvas = Color(light: NSColor(hex: 0xF3F3F1), dark: NSColor(hex: 0x08090A))
    static let sidebar = Color(light: NSColor(hex: 0xEDEDEA), dark: NSColor(hex: 0x0C0D0F))
    static let card = Color(light: NSColor(hex: 0xFFFFFF), dark: NSColor(hex: 0x111214))
    static let raised = Color(light: NSColor(hex: 0xF6F6F4), dark: NSColor(hex: 0x17181B))
    static let well = Color(light: NSColor(hex: 0xEFEFEC), dark: NSColor(hex: 0x0B0C0D))
    static let hairline = Color(light: NSColor(white: 0, alpha: 0.08), dark: NSColor(white: 1, alpha: 0.07))
    static let hairlineStrong = Color(light: NSColor(white: 0, alpha: 0.14), dark: NSColor(white: 1, alpha: 0.13))
    static let text = Color(light: NSColor(hex: 0x121314), dark: NSColor(hex: 0xEDEEF0))
    static let secondary = Color(light: NSColor(hex: 0x62666D), dark: NSColor(hex: 0x8B9099))
    static let tertiary = Color(light: NSColor(hex: 0x9A9EA5), dark: NSColor(hex: 0x575B63))
    static let inverse = Color(light: NSColor(hex: 0x121314), dark: NSColor(hex: 0xF4F5F6))
    static let onInverse = Color(light: NSColor(hex: 0xFFFFFF), dark: NSColor(hex: 0x0A0B0C))
    static let positive = Color(light: NSColor(hex: 0x16A34A), dark: NSColor(hex: 0x4ADE80))
    static let warning = Color(light: NSColor(hex: 0xC27803), dark: NSColor(hex: 0xF5B544))
    static let critical = Color(light: NSColor(hex: 0xDC2626), dark: NSColor(hex: 0xF87171))
    static let grid = Color(light: NSColor(white: 0, alpha: 0.06), dark: NSColor(white: 1, alpha: 0.05))
}

/// The user's highlight colour. Each has a bright value for dark surfaces and
/// a deeper value that stays readable on light ones.
enum Accent: String, CaseIterable, Identifiable {
    case lime, amber, ice, violet

    var id: Self { self }

    var title: String {
        switch self {
        case .lime: "Lime"
        case .amber: "Amber"
        case .ice: "Ice"
        case .violet: "Violet"
        }
    }

    var color: Color {
        switch self {
        case .lime: Color(light: NSColor(hex: 0x4D7C0F), dark: NSColor(hex: 0xC5F24A))
        case .amber: Color(light: NSColor(hex: 0xC2410C), dark: NSColor(hex: 0xFF8A3D))
        case .ice: Color(light: NSColor(hex: 0x0369A1), dark: NSColor(hex: 0x7DD3FC))
        case .violet: Color(light: NSColor(hex: 0x6D28D9), dark: NSColor(hex: 0xB79CFF))
        }
    }

    /// Text drawn on a filled accent surface.
    var onColor: Color {
        Color(light: NSColor(hex: 0xFFFFFF), dark: NSColor(hex: 0x0A0B0C))
    }
}

enum Appearance: String, CaseIterable, Identifiable {
    case system, dark, light

    var id: Self { self }
    var title: String { rawValue.capitalized }

    var colorScheme: ColorScheme? {
        switch self {
        case .system: nil
        case .dark: .dark
        case .light: .light
        }
    }

    var nsAppearance: NSAppearance? {
        switch self {
        case .system: nil
        case .dark: NSAppearance(named: .darkAqua)
        case .light: NSAppearance(named: .aqua)
        }
    }
}

// MARK: - Environment

private struct AccentKey: EnvironmentKey {
    static let defaultValue: Color = Accent.lime.color
}

extension EnvironmentValues {
    var accent: Color {
        get { self[AccentKey.self] }
        set { self[AccentKey.self] = newValue }
    }
}

// MARK: - Type

enum Typeface {
    static func mono(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .system(size: size, weight: weight, design: .monospaced)
    }

    static func ui(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .system(size: size, weight: weight)
    }

    static let display = Font.system(size: 30, weight: .semibold)
    static let title = Font.system(size: 20, weight: .semibold)
    static let headline = Font.system(size: 13, weight: .semibold)
    static let body = Font.system(size: 13)
    static let caption = Font.system(size: 11.5)
    static let number = Font.system(size: 30, weight: .medium)
}

enum Metric {
    static let radius: CGFloat = 14
    static let smallRadius: CGFloat = 9
    static let gutter: CGFloat = 16
    static let sidebarWidth: CGFloat = 236
    static let railWidth: CGFloat = 308
}
