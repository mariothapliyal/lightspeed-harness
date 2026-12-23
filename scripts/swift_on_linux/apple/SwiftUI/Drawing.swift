// Stands in for Apple's SwiftUI on Linux: colours, shapes, the canvas, gestures and animation.

public protocol ShapeStyle: Sendable {}

public struct Color: ShapeStyle, Hashable, Sendable {
    init() {}
    public init(nsColor: NSColor) {}
    public init(white: Double, opacity: Double = 1) {}
    public init(red: Double, green: Double, blue: Double, opacity: Double = 1) {}
    public func opacity(_ opacity: Double) -> Color { self }
    public static let clear = Self(), black = Self(), white = Self(), primary = Self(), secondary = Self()
    public static let accentColor = Self()
}
extension Color: View { public var body: Never { fatalError() } }
extension ShapeStyle where Self == Color {
    public static var clear: Color { Color() }
    public static var black: Color { Color() }
    public static var white: Color { Color() }
}
public struct HierarchicalShapeStyle: ShapeStyle {}
extension ShapeStyle where Self == HierarchicalShapeStyle {
    public static var primary: Self { .init() }
    public static var secondary: Self { .init() }
    public static var tertiary: Self { .init() }
}
public struct Material: ShapeStyle {}
extension ShapeStyle where Self == Material {
    public static var ultraThinMaterial: Self { .init() }
    public static var bar: Self { .init() }
}

public struct UnitPoint: Hashable, Sendable {
    public init(x: CGFloat, y: CGFloat) {}
    public static let center = Self(x: 0.5, y: 0.5), top = center, bottom = center, leading = center, trailing = center
    public static let topLeading = center, topTrailing = center, bottomLeading = center, bottomTrailing = center
}
public struct LinearGradient: ShapeStyle, Primitive {
    public nonisolated init(colors: [Color], startPoint: UnitPoint, endPoint: UnitPoint) {}
}
public struct RadialGradient: ShapeStyle, Primitive {
    public nonisolated init(colors: [Color], center: UnitPoint, startRadius: CGFloat, endRadius: CGFloat) {}
}

// MARK: Shapes

public enum CGLineCap: Sendable { case butt, round, square }
public enum CGLineJoin: Sendable { case miter, round, bevel }
public struct StrokeStyle: Sendable {
    public init(lineWidth: CGFloat = 1, lineCap: CGLineCap = .butt, lineJoin: CGLineJoin = .miter, miterLimit: CGFloat = 10,
                dash: [CGFloat] = [], dashPhase: CGFloat = 0) {}
}

public protocol Shape: Sendable, View { nonisolated func path(in rect: CGRect) -> Path }
extension Shape {
    public var body: StandIn { StandIn() }
    public nonisolated func fill<Style: ShapeStyle>(_ style: Style = Color.black) -> some View { StandIn() }
    public nonisolated func stroke<Style: ShapeStyle>(_ style: Style, lineWidth: CGFloat = 1) -> some View { StandIn() }
    public nonisolated func stroke<Style: ShapeStyle>(_ style: Style, style stroke: StrokeStyle) -> some View { StandIn() }
}
public protocol InsettableShape: Shape {}
extension InsettableShape {
    public nonisolated func strokeBorder<Style: ShapeStyle>(_ style: Style = Color.black, lineWidth: CGFloat = 1) -> some View {
        StandIn()
    }
    public nonisolated func strokeBorder<Style: ShapeStyle>(_ style: Style, style stroke: StrokeStyle) -> some View { StandIn() }
}
public enum RoundedCornerStyle: Sendable { case circular, continuous }
public struct Rectangle: InsettableShape {
    public nonisolated init() {}
    public nonisolated func path(in rect: CGRect) -> Path { Path() }
}
public struct Circle: InsettableShape {
    public nonisolated init() {}
    public nonisolated func path(in rect: CGRect) -> Path { Path() }
}
public struct Capsule: InsettableShape {
    public nonisolated init(style: RoundedCornerStyle = .continuous) {}
    public nonisolated func path(in rect: CGRect) -> Path { Path() }
}
public struct RoundedRectangle: InsettableShape {
    public nonisolated init(cornerRadius: CGFloat, style: RoundedCornerStyle = .continuous) {}
    public nonisolated func path(in rect: CGRect) -> Path { Path() }
}

public struct Path: Shape {
    public nonisolated init() {}
    public nonisolated init(_ rect: CGRect) {}
    public nonisolated init(_ build: (inout Path) -> Void) {}
    public nonisolated init(ellipseIn rect: CGRect) {}
    public nonisolated init(roundedRect rect: CGRect, cornerRadius: CGFloat, style: RoundedCornerStyle = .continuous) {}
    public nonisolated func path(in rect: CGRect) -> Path { self }
    public nonisolated mutating func move(to point: CGPoint) {}
    public nonisolated mutating func addLine(to point: CGPoint) {}
    public nonisolated mutating func addLines(_ points: [CGPoint]) {}
    public nonisolated mutating func addQuadCurve(to point: CGPoint, control: CGPoint) {}
    public nonisolated mutating func addEllipse(in rect: CGRect) {}
    public nonisolated mutating func closeSubpath() {}
    public nonisolated func applying(_ transform: CGAffineTransform) -> Path { self }
    public nonisolated var isEmpty: Bool { true }
}

// MARK: Canvas

public struct Canvas: Primitive {
    public nonisolated init(opaque: Bool = false, rendersAsynchronously: Bool = false,
                            renderer: @escaping (inout GraphicsContext, CGSize) -> Void) {}
}
public struct GraphicsContext {
    public struct Shading: Sendable { public static func color(_ color: Color) -> Shading { Shading() } }
    public struct ResolvedText { public func measure(in size: CGSize) -> CGSize { .zero } }
    public var opacity: Double
    public func fill(_ path: Path, with shading: Shading) {}
    public func stroke(_ path: Path, with shading: Shading, lineWidth: CGFloat = 1) {}
    public func stroke(_ path: Path, with shading: Shading, style: StrokeStyle) {}
    public func draw(_ text: Text, at point: CGPoint, anchor: UnitPoint = .center) {}
    public func draw(_ text: ResolvedText, at point: CGPoint, anchor: UnitPoint = .center) {}
    public func resolve(_ text: Text) -> ResolvedText { ResolvedText() }
    public func drawLayer(content: (inout GraphicsContext) throws -> Void) rethrows {}
    public mutating func clip(to path: Path) {}
    public mutating func translateBy(x: CGFloat, y: CGFloat) {}
    public mutating func rotate(by angle: Angle) {}
}
public struct Angle: Sendable { public static func degrees(_ degrees: Double) -> Angle { Angle() } }

// MARK: Gestures and animation

@MainActor @preconcurrency public protocol Gesture<Value> { associatedtype Value }
extension Gesture {
    public nonisolated func onChanged(_ action: @escaping (Value) -> Void) -> some Gesture<Value> { HandledGesture<Value>() }
    public nonisolated func onEnded(_ action: @escaping (Value) -> Void) -> some Gesture<Value> { HandledGesture<Value>() }
}
struct HandledGesture<Value>: Gesture { nonisolated init() {} }
public struct DragGesture: Gesture {
    public struct Value { public var location: CGPoint, startLocation: CGPoint, translation: CGSize }
    public nonisolated init(minimumDistance: CGFloat = 10) {}
}
public struct MagnificationGesture: Gesture {
    public typealias Value = CGFloat
    public nonisolated init() {}
}

public struct Animation: Equatable, Sendable {
    public static let `default` = Self(), easeOut = Self(), easeInOut = Self(), linear = Self()
    public static func easeOut(duration: Double) -> Self { .init() }
    public static func easeInOut(duration: Double) -> Self { .init() }
    public static func linear(duration: Double) -> Self { .init() }
    public static func spring(response: Double = 0.5, dampingFraction: Double = 0.8) -> Self { .init() }
}
public func withAnimation<Result>(_ animation: Animation? = .default, _ body: () throws -> Result) rethrows -> Result { try body() }
public struct AnyTransition: Sendable {
    public static let opacity = Self(), scale = Self()
    public static func move(edge: Edge) -> Self { .init() }
    public static func scale(scale: CGFloat, anchor: UnitPoint = .center) -> Self { .init() }
    public func combined(with other: Self) -> Self { self }
}
public struct ContentTransition: Sendable {
    public static let identity = Self()
    public static func numericText(countsDown: Bool = false) -> Self { .init() }
}
