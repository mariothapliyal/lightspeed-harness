import AppKit
import SwiftUI

// MARK: - Colour helpers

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

// MARK: - Interface themes

/// The six interface designs. Studio is the primary theme and the default;
/// the others share its screens and differ in tokens, navigation and drawing style.
enum InterfaceTheme: String, CaseIterable, Identifiable {
    case studio, drawing, workstation, report, field, watch

    var id: Self { self }

    var title: String {
        switch self {
        case .studio: "Studio"
        case .drawing: "Drawing sheet"
        case .workstation: "Workstation"
        case .report: "Inspection report"
        case .field: "Field console"
        case .watch: "Watch station"
        }
    }

    var summary: String {
        switch self {
        case .studio: "Primary. Clean drafting views with balloons, light or dark."
        case .drawing: "Engineering drawing sheet with a title block. Light."
        case .workstation: "Graphite CAD workstation with a model tree. Dark."
        case .report: "Metrology report with an icon rail. Light."
        case .field: "Floating glass panels. Dark."
        case .watch: "Monospaced console with a point-cloud view. Dark."
        }
    }

    var isPrimary: Bool { self == .studio }
}

enum NavStyle { case sidebar, topTabs, ribbon, rail, glass, bracket }
enum ViewportStyle { case drawing, cad, field, stipple }
enum StepStyle { case rail, strip, tabs, pipeline }
enum CardStyle { case flat, outlined, glass, square }

enum Appearance: String, CaseIterable, Identifiable {
    case system, light, dark

    var id: Self { self }
    var title: String { rawValue.capitalized }
}

/// Every visual decision a theme makes. Views read the active one through
/// `Palette`, `Typeface` and `Metric`, so most screens need no theme code.
struct ThemeSpec {
    let theme: InterfaceTheme
    let colorScheme: ColorScheme?

    let canvas, sidebar, card, raised, well: Color
    let hairline, hairlineStrong: Color
    let text, secondary, tertiary: Color
    let inverse, onInverse: Color
    let positive, warning, critical: Color
    let grid: Color
    let accent, onAccent: Color
    let primary, onPrimary: Color
    /// One colour per Activity chart category, distinct from each other in every theme.
    let series: [Color]

    /// Drawing surface and ink for the part viewport.
    let paper, viewportTop, viewportBottom, ink, dimension: Color

    let sansDesign: Font.Design
    let monoEverywhere: Bool
    let uppercaseTitles: Bool
    let density: CGFloat

    let radius: CGFloat
    let smallRadius: CGFloat
    let cardBorder: Color

    let nav: NavStyle
    let viewport: ViewportStyle
    let steps: StepStyle
    let cardStyle: CardStyle
    let statusBar: Bool

    /// The theme the app is drawing with. Set on the main thread before the
    /// window's views are built; the root view is rebuilt when it changes.
    nonisolated(unsafe) static var current = ThemeSpec.make(.studio, appearance: .system)

    var nsAppearance: NSAppearance? {
        switch colorScheme {
        case .some(.dark): NSAppearance(named: .darkAqua)
        case .some(.light): NSAppearance(named: .aqua)
        default: nil
        }
    }

    // swiftlint:disable:next function_body_length
    static func make(_ theme: InterfaceTheme, appearance: Appearance) -> ThemeSpec {
        switch theme {
        case .studio:
            let scheme: ColorScheme? = appearance == .system ? nil : (appearance == .dark ? .dark : .light)
            let (l, d) = (ThemeInks.studioLight, ThemeInks.studioDark)
            func c(_ light: UInt32, _ dark: UInt32) -> Color {
                Color(light: NSColor(hex: light), dark: NSColor(hex: dark))
            }
            return ThemeSpec(
                theme: theme, colorScheme: scheme,
                canvas: c(l.canvas, d.canvas), sidebar: c(l.sidebar, d.sidebar), card: c(l.card, d.card),
                raised: c(l.raised, d.raised), well: c(l.well, d.well),
                hairline: Color(light: NSColor(hex: 0xE4E4E0), dark: NSColor(white: 1, alpha: 0.08)),
                hairlineStrong: Color(light: NSColor(hex: 0xD6D6D1), dark: NSColor(white: 1, alpha: 0.15)),
                text: c(l.text, d.text), secondary: c(l.secondary, d.secondary), tertiary: c(l.tertiary, d.tertiary),
                inverse: c(l.inverse, d.inverse), onInverse: c(l.onInverse, d.onInverse),
                positive: c(l.positive, d.positive), warning: c(l.warning, d.warning), critical: c(l.critical, d.critical),
                grid: Color(light: NSColor(hex: 0xE3E3DE), dark: NSColor(white: 1, alpha: 0.06)),
                accent: c(l.accent, d.accent), onAccent: c(l.onAccent, d.onAccent),
                primary: c(l.primary, d.primary), onPrimary: c(l.onPrimary, d.onPrimary),
                series: zip(l.series, d.series).map { c($0, $1) },
                paper: c(0xFFFFFF, 0x15161A), viewportTop: c(0xFFFFFF, 0x15161A), viewportBottom: c(0xFFFFFF, 0x15161A),
                ink: c(0x16181D, 0xE4E6EA), dimension: c(0x5E636B, 0x9EA3AB),
                sansDesign: .default, monoEverywhere: false, uppercaseTitles: false, density: 1,
                radius: 10, smallRadius: 7, cardBorder: Color(light: NSColor(hex: 0xE4E4E0), dark: NSColor(white: 1, alpha: 0.08)),
                nav: .sidebar, viewport: .drawing, steps: .rail, cardStyle: .flat, statusBar: true
            )
        case .drawing:
            let black = Color(hex: 0x111111)
            let ink = ThemeInks.drawing
            return ThemeSpec(
                theme: theme, colorScheme: .light,
                canvas: Color(hex: ink.canvas), sidebar: Color(hex: ink.sidebar), card: Color(hex: ink.card),
                raised: Color(hex: ink.raised), well: Color(hex: ink.well),
                hairline: Color(hex: 0xE3E2DC), hairlineStrong: black,
                text: Color(hex: ink.text), secondary: Color(hex: ink.secondary), tertiary: Color(hex: ink.tertiary),
                inverse: Color(hex: ink.inverse), onInverse: Color(hex: ink.onInverse),
                positive: Color(hex: ink.positive), warning: Color(hex: ink.warning), critical: Color(hex: ink.critical),
                grid: Color(hex: 0xE7E6E0), accent: Color(hex: ink.accent), onAccent: Color(hex: ink.onAccent),
                primary: Color(hex: ink.primary), onPrimary: Color(hex: ink.onPrimary),
                series: ink.series.map { Color(hex: $0) },
                paper: .white, viewportTop: .white, viewportBottom: .white, ink: black, dimension: Color(hex: 0x3B3B37),
                sansDesign: .default, monoEverywhere: false, uppercaseTitles: false, density: 1,
                radius: 2, smallRadius: 2, cardBorder: black,
                nav: .topTabs, viewport: .drawing, steps: .strip, cardStyle: .outlined, statusBar: false
            )
        case .workstation:
            let ink = ThemeInks.workstation
            return ThemeSpec(
                theme: theme, colorScheme: .dark,
                canvas: Color(hex: ink.canvas), sidebar: Color(hex: ink.sidebar), card: Color(hex: ink.card),
                raised: Color(hex: ink.raised), well: Color(hex: ink.well),
                hairline: Color(hex: 0x3A3D43), hairlineStrong: Color(hex: 0x4A4D53),
                text: Color(hex: ink.text), secondary: Color(hex: ink.secondary), tertiary: Color(hex: ink.tertiary),
                inverse: Color(hex: ink.inverse), onInverse: Color(hex: ink.onInverse),
                positive: Color(hex: ink.positive), warning: Color(hex: ink.warning), critical: Color(hex: ink.critical),
                grid: Color(white: 1, opacity: 0.05), accent: Color(hex: ink.accent), onAccent: Color(hex: ink.onAccent),
                primary: Color(hex: ink.primary), onPrimary: Color(hex: ink.onPrimary),
                series: ink.series.map { Color(hex: $0) },
                paper: Color(hex: 0x35383D), viewportTop: Color(hex: 0x45484E), viewportBottom: Color(hex: 0x2A2C30),
                ink: Color(hex: 0xD4D7DC), dimension: Color(hex: 0xA3A8AF),
                sansDesign: .default, monoEverywhere: false, uppercaseTitles: false, density: 0.94,
                radius: 4, smallRadius: 4, cardBorder: Color(hex: 0x3A3D43),
                nav: .ribbon, viewport: .cad, steps: .tabs, cardStyle: .flat, statusBar: true
            )
        case .report:
            let ink = ThemeInks.report
            return ThemeSpec(
                theme: theme, colorScheme: .light,
                canvas: Color(hex: ink.canvas), sidebar: Color(hex: ink.sidebar), card: Color(hex: ink.card),
                raised: Color(hex: ink.raised), well: Color(hex: ink.well),
                hairline: Color(hex: 0xD9DEE5), hairlineStrong: Color(hex: 0xC5CCD6),
                text: Color(hex: ink.text), secondary: Color(hex: ink.secondary), tertiary: Color(hex: ink.tertiary),
                inverse: Color(hex: ink.inverse), onInverse: Color(hex: ink.onInverse),
                positive: Color(hex: ink.positive), warning: Color(hex: ink.warning), critical: Color(hex: ink.critical),
                grid: Color(hex: 0xE3E7EC), accent: Color(hex: ink.accent), onAccent: Color(hex: ink.onAccent),
                primary: Color(hex: ink.primary), onPrimary: Color(hex: ink.onPrimary),
                series: ink.series.map { Color(hex: $0) },
                paper: .white, viewportTop: .white, viewportBottom: .white, ink: Color(hex: 0x0B1220), dimension: Color(hex: 0x4B5563),
                sansDesign: .default, monoEverywhere: false, uppercaseTitles: false, density: 1,
                radius: 6, smallRadius: 5, cardBorder: Color(hex: 0xD9DEE5),
                nav: .rail, viewport: .drawing, steps: .tabs, cardStyle: .flat, statusBar: false
            )
        case .field:
            let ink = ThemeInks.field
            return ThemeSpec(
                theme: theme, colorScheme: .dark,
                canvas: Color(hex: ink.canvas), sidebar: Color(hex: ink.sidebar), card: Color(hex: ink.card, alpha: ink.cardOpacity),
                raised: Color(hex: ink.raised), well: Color(hex: ink.well),
                hairline: Color(white: 1, opacity: 0.08), hairlineStrong: Color(white: 1, opacity: 0.15),
                text: Color(hex: ink.text), secondary: Color(hex: ink.secondary), tertiary: Color(hex: ink.tertiary),
                inverse: Color(hex: ink.inverse), onInverse: Color(hex: ink.onInverse),
                positive: Color(hex: ink.positive), warning: Color(hex: ink.warning), critical: Color(hex: ink.critical),
                grid: Color(white: 1, opacity: 0.05), accent: Color(hex: ink.accent), onAccent: Color(hex: ink.onAccent),
                primary: Color(hex: ink.primary), onPrimary: Color(hex: ink.onPrimary),
                series: ink.series.map { Color(hex: $0) },
                paper: Color(hex: 0x1B1D1B), viewportTop: Color(hex: 0x2C302B), viewportBottom: Color(hex: 0x101110),
                ink: Color(hex: 0xDADDD5), dimension: Color(hex: 0xA4A9A0),
                sansDesign: .rounded, monoEverywhere: false, uppercaseTitles: false, density: 1,
                radius: 18, smallRadius: 12, cardBorder: Color(white: 1, opacity: 0.08),
                nav: .glass, viewport: .field, steps: .tabs, cardStyle: .glass, statusBar: false
            )
        case .watch:
            let ink = ThemeInks.watch
            return ThemeSpec(
                theme: theme, colorScheme: .dark,
                canvas: Color(hex: ink.canvas), sidebar: Color(hex: ink.sidebar), card: Color(hex: ink.card),
                raised: Color(hex: ink.raised), well: Color(hex: ink.well),
                hairline: Color(hex: 0x262624), hairlineStrong: Color(hex: 0x3A3A37),
                text: Color(hex: ink.text), secondary: Color(hex: ink.secondary), tertiary: Color(hex: ink.tertiary),
                inverse: Color(hex: ink.inverse), onInverse: Color(hex: ink.onInverse),
                positive: Color(hex: ink.positive), warning: Color(hex: ink.warning), critical: Color(hex: ink.critical),
                grid: Color(white: 1, opacity: 0.07), accent: Color(hex: ink.accent), onAccent: Color(hex: ink.onAccent),
                primary: Color(hex: ink.primary), onPrimary: Color(hex: ink.onPrimary),
                series: ink.series.map { Color(hex: $0) },
                paper: Color(hex: 0x050505), viewportTop: Color(hex: 0x050505), viewportBottom: Color(hex: 0x050505),
                ink: Color(hex: 0xE9E8E3), dimension: Color(hex: 0x9A9A95),
                sansDesign: .monospaced, monoEverywhere: true, uppercaseTitles: true, density: 0.96,
                radius: 0, smallRadius: 0, cardBorder: Color(hex: 0x262624),
                nav: .bracket, viewport: .stipple, steps: .pipeline, cardStyle: .square, statusBar: true
            )
        }
    }
}

// MARK: - Tokens read by views

enum Palette {
    static var canvas: Color { ThemeSpec.current.canvas }
    static var sidebar: Color { ThemeSpec.current.sidebar }
    static var card: Color { ThemeSpec.current.card }
    static var raised: Color { ThemeSpec.current.raised }
    static var well: Color { ThemeSpec.current.well }
    static var hairline: Color { ThemeSpec.current.hairline }
    static var hairlineStrong: Color { ThemeSpec.current.hairlineStrong }
    static var text: Color { ThemeSpec.current.text }
    static var secondary: Color { ThemeSpec.current.secondary }
    static var tertiary: Color { ThemeSpec.current.tertiary }
    static var inverse: Color { ThemeSpec.current.inverse }
    static var onInverse: Color { ThemeSpec.current.onInverse }
    static var positive: Color { ThemeSpec.current.positive }
    static var warning: Color { ThemeSpec.current.warning }
    static var critical: Color { ThemeSpec.current.critical }
    static var grid: Color { ThemeSpec.current.grid }
    static var accent: Color { ThemeSpec.current.accent }
    static var onAccent: Color { ThemeSpec.current.onAccent }
    static var primary: Color { ThemeSpec.current.primary }
    static var onPrimary: Color { ThemeSpec.current.onPrimary }
}

private struct AccentKey: EnvironmentKey {
    static let defaultValue: Color = Color(hex: 0x2459D6)
}

extension EnvironmentValues {
    var accent: Color {
        get { self[AccentKey.self] }
        set { self[AccentKey.self] = newValue }
    }
}

enum Typeface {
    private static var spec: ThemeSpec { ThemeSpec.current }

    static func mono(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .system(size: size * spec.density, weight: weight, design: .monospaced)
    }

    static func ui(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .system(size: size * spec.density, weight: weight, design: spec.monoEverywhere ? .monospaced : spec.sansDesign)
    }

    static var display: Font { ui(28, .semibold) }
    static var title: Font { ui(20, .semibold) }
    static var headline: Font { ui(13, .semibold) }
    static var body: Font { ui(13) }
    static var caption: Font { ui(11.5) }
    static var number: Font { ui(30, .medium) }
}

enum Metric {
    static var radius: CGFloat { ThemeSpec.current.radius }
    static var smallRadius: CGFloat { ThemeSpec.current.smallRadius }
    static let gutter: CGFloat = 16
    static let sidebarWidth: CGFloat = 236
    static let railWidth: CGFloat = 320
}
