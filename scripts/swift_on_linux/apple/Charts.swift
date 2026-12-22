// Stands in for Apple's Charts on Linux, to check types only. Nothing here runs. See README.md.
@_exported import SwiftUI

public protocol ChartContent {}
public struct ChartStandIn: ChartContent {}
@resultBuilder public struct ChartContentBuilder {
    public static func buildBlock<Content: ChartContent>(_ content: Content) -> Content { content }
}
public struct Chart: Primitive {
    public nonisolated init<Data: RandomAccessCollection, Content: ChartContent>(
        _ data: Data, @ChartContentBuilder content: @escaping (Data.Element) -> Content
    ) where Data.Element: Identifiable {}
}

public struct PlottableValue<Value> {
    public static func value(_ label: LocalizedStringKey, _ value: Value) -> Self { .init() }
    public static func value(_ label: LocalizedStringKey, _ value: Date, unit: Calendar.Component) -> Self where Value == Date { .init() }
}
public struct MarkDimension: Sendable { public static func ratio(_ ratio: CGFloat) -> Self { .init() } }
public struct BarMark: ChartContent {
    public init<X, Y>(x: PlottableValue<X>, y: PlottableValue<Y>, width: MarkDimension) {}
}
extension ChartContent {
    public func foregroundStyle<Value>(by value: PlottableValue<Value>) -> some ChartContent { ChartStandIn() }
    public func cornerRadius(_ radius: CGFloat) -> some ChartContent { ChartStandIn() }
}

public protocol AxisContent {}
public struct AxisValue {}
public struct AxisMarkPosition: Sendable { public static let leading = Self() }
public struct AxisMarkValues: Sendable {
    public static func stride(by component: Calendar.Component, count: Int = 1) -> Self { .init() }
}
public struct AxisMarks: AxisContent {
    public init(values: AxisMarkValues, @ViewBuilder content: @escaping (AxisValue) -> some View) {}
    public init(position: AxisMarkPosition, @ViewBuilder content: @escaping (AxisValue) -> some View) {}
}
public struct AxisGridLine: Primitive { public nonisolated init(stroke: StrokeStyle? = nil) {} }
public struct AxisValueLabel: Primitive {
    public nonisolated init() {}
    public nonisolated init(format: Date.FormatStyle) {}
}

public enum AnnotationPosition: Sendable { case top, bottom, leading, trailing }
extension View {
    public nonisolated func chartXAxis<Content: AxisContent>(content: () -> Content) -> some View { EmptyView() }
    public nonisolated func chartYAxis<Content: AxisContent>(content: () -> Content) -> some View { EmptyView() }
    public nonisolated func chartXScale(domain: ClosedRange<Date>) -> some View { EmptyView() }
    public nonisolated func chartForegroundStyleScale(domain: [String], range: [Color]) -> some View { EmptyView() }
    public nonisolated func chartLegend(position: AnnotationPosition, alignment: Alignment? = nil, spacing: CGFloat? = nil) -> some View { EmptyView() }
}
